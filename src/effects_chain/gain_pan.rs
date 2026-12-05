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

//! Cue gain (volume × fade) and pan, after the effects (`effects-chain.md` C1, C9;
//! `gain-ramp.md` R8, R9).

use std::f64::consts::FRAC_PI_2;

use crate::decibels::db_to_gain;
use crate::gain_ramp::{Ramp, RampKind};
use crate::util::{clean_sample_rate, ms_to_samples};
use crate::Frame;

/// Ramp time for volume changes, in ms (R8).
pub const VOLUME_RAMP_MS: f32 = 20.0;
/// Ramp time for pan changes, in ms (R8).
pub const PAN_RAMP_MS: f32 = 20.0;

/// The curve of a fade (R8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FadeCurve {
    /// Linear in dB (multiplicative), with the −80 dB floor for fades to and from
    /// silence. The default.
    Decibel,
    /// Linear in amplitude.
    Linear,
}

impl FadeCurve {
    fn kind(self) -> RampKind {
        match self {
            FadeCurve::Decibel => RampKind::Multiplicative,
            FadeCurve::Linear => RampKind::Linear,
        }
    }
}

/// Pre-computed pan gains for one pan position (C9).
///
/// The channel moved across the image is split with equal power between the
/// outputs: `gl` stays on its own side, `gr` goes to the other one.
#[derive(Clone, Copy, Debug)]
struct PanLaw {
    centre: bool,
    left_side: bool,
    gl: f32,
    gr: f32,
}

impl PanLaw {
    fn new(p: f32) -> Self {
        if !p.is_finite() || p == 0.0 {
            return PanLaw {
                centre: true,
                left_side: true,
                gl: 0.0,
                gr: 1.0,
            };
        }
        let p = p.clamp(-1.0, 1.0);
        let left_side = p < 0.0;
        let x = if left_side { p + 1.0 } else { p } as f64 * FRAC_PI_2;
        PanLaw {
            centre: false,
            left_side,
            gl: x.cos() as f32,
            gr: x.sin() as f32,
        }
    }

    #[inline]
    fn apply(&self, [l, r]: Frame) -> Frame {
        if self.centre {
            [l, r]
        } else if self.left_side {
            [l + r * self.gl, r * self.gr]
        } else {
            [l * self.gl, r + l * self.gr]
        }
    }
}

/// Apply the C9 pan law to one stereo frame. `p` is −1 (left) .. +1 (right);
/// `p = 0` (or non-finite) passes the frame through unchanged.
#[inline]
pub fn pan_frame(frame: Frame, p: f32) -> Frame {
    PanLaw::new(p).apply(frame)
}

/// Per-sample cue gain and pan, the last stages of the cue chain (C1).
///
/// The output gain is `volume × fade`, both multiplicative ramps by default;
/// pan is a linear ramp. Everything is plain data: no allocation, ever.
#[derive(Clone, Copy, Debug)]
pub struct GainPan {
    sample_rate: f64,
    volume: Ramp,
    fade: Ramp,
    pan: Ramp,
    volume_samples: u32,
    pan_samples: u32,
}

impl GainPan {
    /// A stage at `volume_gain` (linear), fade gain 1 and pan `pan`, all settled.
    pub fn new(sample_rate: f32, volume_gain: f32, pan: f32) -> Self {
        let fs = clean_sample_rate(sample_rate);
        GainPan {
            sample_rate: fs,
            volume: Ramp::multiplicative(volume_gain),
            fade: Ramp::multiplicative(1.0),
            pan: Ramp::linear(clean_pan(pan)),
            volume_samples: ms_to_samples(VOLUME_RAMP_MS, fs),
            pan_samples: ms_to_samples(PAN_RAMP_MS, fs),
        }
    }

    /// Ramp the volume to a linear gain over 20 ms. The engine does not clamp it:
    /// the app's volume range applies.
    pub fn set_volume_gain(&mut self, gain: f32) {
        self.volume.set_target(gain, self.volume_samples);
    }

    /// Ramp the volume to a level in dB over 20 ms (`decibels.md` silence floor).
    pub fn set_volume_db(&mut self, db: f32) {
        self.set_volume_gain(db_to_gain(db));
    }

    /// Ramp the pan position (−1..+1, clamped; non-finite → 0) over 20 ms.
    pub fn set_pan(&mut self, pan: f32) {
        self.pan.set_target(clean_pan(pan), self.pan_samples);
    }

    /// Start a fade from the current fade gain to `target_gain` over `duration_ms`.
    /// The fade starts with the next processed sample (R9): to start it mid-block,
    /// split the block at that offset.
    pub fn start_fade(&mut self, target_gain: f32, duration_ms: f32, curve: FadeCurve) {
        let n = ms_to_samples(duration_ms, self.sample_rate);
        self.start_fade_samples(target_gain, n, curve);
    }

    /// Like [`start_fade`](Self::start_fade) with a length in samples.
    pub fn start_fade_samples(&mut self, target_gain: f32, samples: u32, curve: FadeCurve) {
        self.fade
            .restart_with_kind(curve.kind(), target_gain, samples);
    }

    /// Set the fade gain at once, with no ramp (cue start, R7).
    pub fn reset_fade(&mut self, gain: f32) {
        self.fade.reset(gain);
    }

    /// The volume ramp.
    pub fn volume(&self) -> &Ramp {
        &self.volume
    }

    /// The fade ramp.
    pub fn fade(&self) -> &Ramp {
        &self.fade
    }

    /// The pan ramp.
    pub fn pan(&self) -> &Ramp {
        &self.pan
    }

    /// `true` when the output is settled at exactly zero gain (volume or fade), so
    /// the host may stop the cue.
    pub fn is_silent(&self) -> bool {
        (self.fade.is_settled() && self.fade.value() == 0.0)
            || (self.volume.is_settled() && self.volume.value() == 0.0)
    }

    /// Apply gain then pan to a block in place, one value per sample.
    pub fn process(&mut self, block: &mut [Frame]) {
        if self.volume.is_settled() && self.fade.is_settled() && self.pan.is_settled() {
            // R5 fast path: constant gain and pan for the whole block.
            let g = (self.volume.value_f64() * self.fade.value_f64()) as f32;
            let law = PanLaw::new(self.pan.value());
            if g == 1.0 && law.centre {
                return;
            }
            for frame in block.iter_mut() {
                *frame = law.apply([frame[0] * g, frame[1] * g]);
            }
            return;
        }
        for frame in block.iter_mut() {
            let g = (self.volume.next_f64() * self.fade.next_f64()) as f32;
            let p = self.pan.next_value();
            *frame = pan_frame([frame[0] * g, frame[1] * g], p);
        }
    }
}

fn clean_pan(p: f32) -> f32 {
    if p.is_finite() {
        p.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_is_bit_exact_and_extremes_fold() {
        let f = [0.3, -0.7];
        assert_eq!(pan_frame(f, 0.0), f);
        let left = pan_frame(f, -1.0);
        assert!((left[0] - (0.3 + -0.7)).abs() < 1e-7);
        assert!(left[1].abs() < 1e-7);
        let right = pan_frame(f, 1.0);
        assert!(right[0].abs() < 1e-7);
        assert!((right[1] - (-0.7 + 0.3)).abs() < 1e-7);
    }

    #[test]
    fn moving_channel_keeps_power() {
        for i in -10..=10 {
            let p = i as f32 / 10.0;
            let law = PanLaw::new(p);
            if !law.centre {
                assert!((law.gl * law.gl + law.gr * law.gr - 1.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn unity_settled_is_untouched() {
        let mut gp = GainPan::new(48_000.0, 1.0, 0.0);
        let mut block = vec![[0.25f32, -0.5]; 64];
        gp.process(&mut block);
        assert!(block.iter().all(|f| *f == [0.25, -0.5]));
    }

    #[test]
    fn fade_length_is_block_size_independent() {
        for bs in [1usize, 64, 256, 441, 1024, 4096] {
            let mut gp = GainPan::new(48_000.0, 1.0, 0.0);
            gp.start_fade(0.0, 1000.0, FadeCurve::Decibel);
            let mut out = Vec::new();
            let total = 50_000;
            let mut done = 0;
            while done < total {
                let n = bs.min(total - done);
                let mut block = vec![[1.0f32; 2]; n];
                gp.process(&mut block);
                out.extend(block.iter().map(|f| f[0]));
                done += n;
            }
            let first_zero = out.iter().position(|v| *v == 0.0).unwrap();
            assert_eq!(first_zero, 47_999, "block size {bs}");
            assert!(out[47_998] > 0.0);
            assert!(gp.is_silent());
        }
    }

    #[test]
    fn volume_move_has_no_clicks() {
        let fs = 48_000.0f32;
        let w = 2.0 * std::f32::consts::PI * 440.0 / fs;
        let mut gp = GainPan::new(fs, 0.0, 0.0);
        let mut prev = 0.0f32;
        let mut max_step = 0.0f32;
        for b in 0..40 {
            if b == 5 {
                gp.set_volume_gain(1.0);
            }
            if b == 20 {
                gp.set_volume_gain(0.0);
            }
            let mut block: Vec<Frame> = (0..256)
                .map(|i| [((b * 256 + i) as f32 * w).sin(); 2])
                .collect();
            gp.process(&mut block);
            for f in &block {
                max_step = max_step.max((f[0] - prev).abs());
                prev = f[0];
            }
        }
        let sine_step = 2.0 * (w / 2.0).sin();
        assert!(max_step <= 1.2 * sine_step, "{max_step} vs {sine_step}");
    }

    #[test]
    fn pan_sweep_has_no_clicks() {
        let fs = 48_000.0f32;
        let w = 2.0 * std::f32::consts::PI * 440.0 / fs;
        let mut gp = GainPan::new(fs, 1.0, -1.0);
        let mut prev = [0.0f32; 2];
        let mut max_step = 0.0f32;
        for b in 0..40 {
            if b == 5 {
                gp.set_pan(1.0);
            }
            let mut block: Vec<Frame> = (0..256)
                .map(|i| {
                    let s = ((b * 256 + i) as f32 * w).sin() * 0.5;
                    [s, s]
                })
                .collect();
            gp.process(&mut block);
            for f in &block {
                for ch in 0..2 {
                    max_step = max_step.max((f[ch] - prev[ch]).abs());
                }
                prev = *f;
            }
        }
        // Dual-mono 0.5 sine folds to at most amplitude 1.0 at the extremes.
        let sine_step = 2.0 * (w / 2.0).sin();
        assert!(max_step <= 1.1 * sine_step, "{max_step} vs {sine_step}");
    }
}
