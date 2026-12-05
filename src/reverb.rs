// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 illyacordoba and Foneet
// Part of ReLIVE Backstage: https://github.com/relive-studio/relive-backstage-sdk
// See LICENSE and NOTICE.
//
// Licensed under the Apache License, Version 2.0 (the "License"); you may not use this file except
// in compliance with the License. You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software distributed under the License
// is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express
// or implied. See the License for the specific language governing permissions and limitations under
// the License.

//! Cue reverb (`docs/design/reverb.md`).
//!
//! Parallel damped comb filters feeding series allpass sections (Schroeder,
//! with Moorer's low-pass in the comb loops), tuned with the public-domain
//! Freeverb numbers. One user control: the wet mix.

use crate::gain_ramp::Ramp;
use crate::util::{clean_sample_rate, flush32, ms_to_samples};
use crate::Frame;

/// Comb lengths in samples at 44.1 kHz, left channel (V1).
pub const COMB_LENGTHS_44K: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
/// Allpass lengths in samples at 44.1 kHz, left channel, in series order (V1).
pub const ALLPASS_LENGTHS_44K: [usize; 4] = [556, 441, 341, 225];
/// Extra length of every right-channel element at 44.1 kHz (V1).
pub const STEREO_SPREAD_44K: usize = 23;
/// Input gain applied to `L + R` (V2).
pub const INPUT_GAIN: f32 = 0.015;
/// Allpass coefficient (V4).
pub const ALLPASS_GAIN: f32 = 0.5;
/// Ramp time of the wet mix, in ms (V7).
pub const REVERB_MIX_RAMP_MS: f32 = 20.0;

const TUNING_RATE: f64 = 44_100.0;
const ROOM_SIZE: f32 = 0.5;
const ROOM_SCALE: f32 = 0.28;
const ROOM_OFFSET: f32 = 0.7;
const DAMPING: f64 = 0.5;
const DAMP_SCALE: f64 = 0.4;

/// Comb feedback for the fixed room: `0.5 · 0.28 + 0.7 = 0.84` (V5).
pub const COMB_FEEDBACK: f32 = ROOM_SIZE * ROOM_SCALE + ROOM_OFFSET;

/// Scale a 44.1 kHz length to `fs`, rounding to nearest, at least 1 (V1).
fn scaled(len: usize, fs: f64) -> usize {
    ((len as f64 * fs / TUNING_RATE).round() as usize).max(1)
}

#[derive(Clone, Debug)]
struct Comb {
    buf: Box<[f32]>,
    idx: usize,
    z: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Comb {
            buf: vec![0.0; len].into_boxed_slice(),
            idx: 0,
            z: 0.0,
        }
    }

    /// V3, with the software flush of V8.
    #[inline]
    fn process(&mut self, u: f32, feedback: f32, damp: f32, damp_inv: f32) -> f32 {
        let out = self.buf[self.idx];
        self.z = flush32(out * damp_inv + self.z * damp);
        self.buf[self.idx] = flush32(u + self.z * feedback);
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.z = 0.0;
    }

    fn is_zero(&self) -> bool {
        self.z == 0.0 && self.buf.iter().all(|v| *v == 0.0)
    }
}

#[derive(Clone, Debug)]
struct Allpass {
    buf: Box<[f32]>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Allpass {
            buf: vec![0.0; len].into_boxed_slice(),
            idx: 0,
        }
    }

    /// V4, with the software flush of V8.
    #[inline]
    fn process(&mut self, u: f32) -> f32 {
        let b = self.buf[self.idx];
        let out = b - u;
        self.buf[self.idx] = flush32(u + b * ALLPASS_GAIN);
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    fn is_zero(&self) -> bool {
        self.buf.iter().all(|v| *v == 0.0)
    }
}

/// The per-cue stereo reverb.
#[derive(Clone, Debug)]
pub struct Reverb {
    combs: [[Comb; 8]; 2],
    allpasses: [[Allpass; 4]; 2],
    damp: f32,
    mix: Ramp,
    mix_samples: u32,
    /// Input fade-in after waking (V10); settled at 1 otherwise.
    input_gain: Ramp,
    asleep: bool,
    needs_clear: bool,
}

impl Reverb {
    /// Prepare a reverb for `sample_rate` (allocates every buffer, V9) with an
    /// initial wet mix applied without a ramp.
    pub fn new(sample_rate: f32, mix: f32) -> Self {
        let fs = clean_sample_rate(sample_rate);
        let side = |spread: usize| {
            (
                std::array::from_fn(|i| Comb::new(scaled(COMB_LENGTHS_44K[i] + spread, fs))),
                std::array::from_fn(|i| Allpass::new(scaled(ALLPASS_LENGTHS_44K[i] + spread, fs))),
            )
        };
        let (cl, al) = side(0);
        let (cr, ar) = side(STEREO_SPREAD_44K);
        // Keep the loop low-pass cutoff of 44.1 kHz at any rate (V6).
        let damp = (DAMPING * DAMP_SCALE).powf(TUNING_RATE / fs) as f32;
        let mut r = Reverb {
            combs: [cl, cr],
            allpasses: [al, ar],
            damp,
            mix: Ramp::linear(clean_mix(mix)),
            mix_samples: ms_to_samples(REVERB_MIX_RAMP_MS, fs),
            input_gain: Ramp::linear(1.0),
            asleep: false,
            needs_clear: false,
        };
        r.asleep = r.mix_is_off();
        r
    }

    /// Comb lengths in use, `[left, right]`.
    pub fn comb_lengths(&self) -> [[usize; 8]; 2] {
        [0, 1].map(|ch| std::array::from_fn(|i| self.combs[ch][i].buf.len()))
    }

    /// Allpass lengths in use, `[left, right]`.
    pub fn allpass_lengths(&self) -> [[usize; 4]; 2] {
        [0, 1].map(|ch| std::array::from_fn(|i| self.allpasses[ch][i].buf.len()))
    }

    /// The comb loop damping coefficient in use (V5, V6).
    pub fn damping(&self) -> f32 {
        self.damp
    }

    fn mix_is_off(&self) -> bool {
        self.mix.is_settled() && self.mix.target() == 0.0
    }

    /// Set the wet mix target (0..1, non-finite → 0), reached over 20 ms (V7).
    /// Waking from sleep zeroes the state first (V10). Never allocates.
    pub fn set_mix(&mut self, mix: f32) {
        self.mix.set_target(clean_mix(mix), self.mix_samples);
        if self.asleep && !self.mix_is_off() {
            self.clear();
            self.asleep = false;
            self.input_gain.reset(0.0);
            self.input_gain.set_target(1.0, self.mix_samples);
        }
    }

    /// `true` while the reverb is skipped because its mix has settled at 0 (V10).
    pub fn is_asleep(&self) -> bool {
        self.asleep
    }

    fn clear(&mut self) {
        self.combs.iter_mut().flatten().for_each(Comb::clear);
        self.allpasses.iter_mut().flatten().for_each(Allpass::clear);
    }

    /// Zero all state and settle the mix at its target. Use only while no audio flows.
    pub fn reset(&mut self) {
        self.clear();
        let m = self.mix.target();
        self.mix.reset(m);
        self.input_gain.reset(1.0);
        self.needs_clear = false;
        self.asleep = self.mix_is_off();
    }

    /// `true` when every buffer and comb memory is exactly zero.
    pub fn state_is_zero(&self) -> bool {
        self.combs.iter().flatten().all(Comb::is_zero)
            && self.allpasses.iter().flatten().all(Allpass::is_zero)
    }

    /// Process a stereo block in place (V2–V8, V10).
    pub fn process(&mut self, block: &mut [Frame]) {
        if self.needs_clear {
            self.clear();
            self.needs_clear = false;
        }
        if self.asleep {
            return;
        }
        let damp = self.damp;
        let damp_inv = 1.0 - damp;
        for frame in block.iter_mut() {
            let m = self.mix.next_value();
            let input = (frame[0] + frame[1]) * INPUT_GAIN * self.input_gain.next_value();
            for ch in 0..2 {
                let mut acc = 0.0f32;
                for comb in &mut self.combs[ch] {
                    acc += comb.process(input, COMB_FEEDBACK, damp, damp_inv);
                }
                for ap in &mut self.allpasses[ch] {
                    acc = ap.process(acc);
                }
                if !acc.is_finite() {
                    acc = 0.0;
                    self.needs_clear = true;
                }
                frame[ch] = (1.0 - m) * frame[ch] + m * acc;
            }
            if self.mix_is_off() {
                self.asleep = true;
                break;
            }
        }
    }
}

fn clean_mix(m: f32) -> f32 {
    if m.is_finite() {
        m.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }

    #[test]
    fn feedback_and_damping_constants() {
        assert!((COMB_FEEDBACK - 0.84).abs() < 1e-6);
        let r = Reverb::new(44_100.0, 0.5);
        assert!((r.damping() - 0.2).abs() < 1e-6);
        let r = Reverb::new(88_200.0, 0.5);
        assert!((r.damping() as f64 - 0.2f64.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn mix_zero_is_bit_exact() {
        let mut r = Reverb::new(48_000.0, 0.0);
        let mut seed = 11;
        let mut block: Vec<Frame> = (0..2048)
            .map(|_| [noise(&mut seed), noise(&mut seed)])
            .collect();
        let orig = block.clone();
        r.process(&mut block);
        assert_eq!(block, orig);
    }

    #[test]
    fn lengths_scale_with_rate() {
        let r = Reverb::new(44_100.0, 1.0);
        assert_eq!(r.comb_lengths()[0], COMB_LENGTHS_44K);
        assert_eq!(r.comb_lengths()[1][0], 1116 + 23);
        assert_eq!(r.allpass_lengths()[0], ALLPASS_LENGTHS_44K);
        let r = Reverb::new(48_000.0, 1.0);
        assert_eq!(r.comb_lengths()[0][0], 1215);
        assert_eq!(
            r.comb_lengths()[1][0],
            ((1139.0f64 * 48_000.0 / 44_100.0).round()) as usize
        );
    }

    #[test]
    fn impulse_onset_and_decay() {
        let fs = 44_100usize;
        let mut r = Reverb::new(fs as f32, 1.0);
        let mut out: Vec<Frame> = vec![[0.0; 2]; 10 * fs];
        out[0] = [1.0, 1.0];
        r.process(&mut out);
        let first = |ch: usize| out.iter().position(|f| f[ch] != 0.0).unwrap();
        assert_eq!(first(0), 1116);
        assert_eq!(first(1), 1139);
        assert!(
            out.iter().any(|f| f[0] != f[1]),
            "left and right must differ"
        );
        let peak = out
            .iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0, f32::max);
        let tail = out[9 * fs..]
            .iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0, f32::max);
        assert!(tail < peak * 1e-3, "tail {tail} vs peak {peak}");
    }

    #[test]
    fn noise_stays_bounded() {
        let mut r = Reverb::new(48_000.0, 1.0);
        let mut seed = 5;
        let mut peak = 0.0f32;
        for _ in 0..(10 * 48_000 / 512) {
            let mut block: Vec<Frame> = (0..512)
                .map(|_| [noise(&mut seed), noise(&mut seed)])
                .collect();
            r.process(&mut block);
            for f in &block {
                assert!(f[0].is_finite() && f[1].is_finite());
                peak = peak.max(f[0].abs()).max(f[1].abs());
            }
        }
        assert!(peak < 10.0, "peak {peak}");
    }

    #[test]
    fn silence_drains_to_exact_zero() {
        let mut r = Reverb::new(48_000.0, 1.0);
        let mut seed = 9;
        let mut loud: Vec<Frame> = (0..48_000).map(|_| [noise(&mut seed); 2]).collect();
        r.process(&mut loud);
        let mut silent = vec![[0.0f32; 2]; 48_000];
        for _ in 0..60 {
            silent.fill([0.0; 2]);
            r.process(&mut silent);
        }
        assert!(r.state_is_zero());
        assert!(silent.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    }

    #[test]
    fn sleep_then_wake_starts_clean() {
        let mut r = Reverb::new(48_000.0, 1.0);
        let mut loud = vec![[0.8f32; 2]; 4800];
        r.process(&mut loud);
        r.set_mix(0.0);
        let mut block = vec![[0.0f32; 2]; 4800];
        r.process(&mut block);
        assert!(r.is_asleep());
        r.set_mix(1.0);
        assert!(r.state_is_zero());
    }
}
