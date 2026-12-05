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

//! Fractional delay line and cue echo (`docs/design/delay-echo.md`).
//!
//! [`DelayLine`] is a power-of-two ring buffer read with 3rd-order Lagrange
//! interpolation (L1–L4). [`Echo`] is a feedback delay with dry/wet mix built on
//! it (H1–H6), with a two-tap crossfade when the echo time changes (H4).

use crate::gain_ramp::Ramp;
use crate::util::{clean_sample_rate, flush32, ms_to_samples};
use crate::Frame;

/// Shortest echo time in ms (L5, H2).
pub const ECHO_MIN_MS: f32 = 1.0;
/// Longest echo time in ms (`MAX_DELAY_S`, L5, H2).
pub const ECHO_MAX_MS: f32 = 2000.0;
/// Highest echo feedback (H2).
pub const ECHO_MAX_FEEDBACK: f32 = 0.95;
/// Ramp time for feedback and mix, in ms (H2).
pub const ECHO_PARAM_RAMP_MS: f32 = 20.0;
/// Crossfade time when the echo time changes, in ms (H4).
pub const ECHO_CROSSFADE_MS: f32 = 50.0;

/// 3rd-order Lagrange weights for a fractional position `d` in `[1, 2)` (L4).
///
/// `h_k(d) = Π_{j≠k} (d − j)/(k − j)` for `k = 0..3`.
#[inline]
pub fn lagrange3_weights(d: f64) -> [f64; 4] {
    let dm1 = d - 1.0;
    let dm2 = d - 2.0;
    let dm3 = d - 3.0;
    [
        -dm1 * dm2 * dm3 / 6.0,
        d * dm2 * dm3 / 2.0,
        -d * dm1 * dm3 / 2.0,
        d * dm1 * dm2 / 6.0,
    ]
}

/// A mono ring-buffer delay line (L1–L4).
///
/// Positions are counted in "taps": `tap(0)` is the most recently pushed sample,
/// `tap(k)` the one pushed `k` pushes earlier. A plain delay of `D` samples pushes
/// `x[n]` first and then reads `tap(D)`; a feedback user reads first, at `D − 1`
/// (L2).
#[derive(Clone, Debug)]
pub struct DelayLine {
    buf: Box<[f32]>,
    mask: usize,
    write: usize,
}

impl DelayLine {
    /// Allocate a zeroed line able to read up to `max_delay_samples` taps back,
    /// with room for the interpolator (L1). Call off the audio thread.
    pub fn new(max_delay_samples: usize) -> Self {
        let len = (max_delay_samples + 4).next_power_of_two();
        DelayLine {
            buf: vec![0.0; len].into_boxed_slice(),
            mask: len - 1,
            write: 0,
        }
    }

    /// Largest fractional tap position [`read`](Self::read) accepts.
    pub fn max_taps(&self) -> f64 {
        (self.buf.len() - 4) as f64
    }

    /// Append one sample.
    #[inline]
    pub fn push(&mut self, x: f32) {
        self.buf[self.write] = x;
        self.write = (self.write + 1) & self.mask;
    }

    /// The sample pushed `k` pushes ago (L3); `k` is wrapped to the buffer.
    #[inline]
    pub fn tap(&self, k: usize) -> f32 {
        self.buf[self.write.wrapping_sub(1).wrapping_sub(k) & self.mask]
    }

    /// Read at a fractional tap position `t` with Lagrange interpolation (L4).
    /// `t` is clamped to `[1, max_taps]`; integer `t` returns `tap(t)` exactly.
    #[inline]
    pub fn read(&self, t: f64) -> f32 {
        let t = t.clamp(1.0, self.max_taps());
        let i = t.floor() as usize - 1;
        let h = lagrange3_weights(t - i as f64);
        let y = h[0] * self.tap(i) as f64
            + h[1] * self.tap(i + 1) as f64
            + h[2] * self.tap(i + 2) as f64
            + h[3] * self.tap(i + 3) as f64;
        y as f32
    }

    /// Zero the whole buffer (a fill, never an allocation).
    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// `true` when every stored sample is exactly zero.
    pub fn is_zero(&self) -> bool {
        self.buf.iter().all(|v| *v == 0.0)
    }
}

fn clean_feedback(fb: f32) -> f32 {
    if fb.is_finite() {
        fb.clamp(0.0, ECHO_MAX_FEEDBACK)
    } else {
        0.0
    }
}

fn clean_mix(m: f32) -> f32 {
    if m.is_finite() {
        m.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn clean_time(ms: f32) -> Option<f32> {
    ms.is_finite().then(|| ms.clamp(ECHO_MIN_MS, ECHO_MAX_MS))
}

/// The cue echo: stereo feedback delay with dry/wet mix (H1–H6).
#[derive(Clone, Debug)]
pub struct Echo {
    sample_rate: f64,
    lines: [DelayLine; 2],
    feedback: Ramp,
    mix: Ramp,
    param_samples: u32,
    xfade_samples: u32,
    /// Last echo time asked for, in ms.
    requested_ms: f32,
    /// Read position (taps, read-before-write) of the active tap.
    active: f64,
    /// Read position of the tap being faded in.
    incoming: f64,
    xfade: Ramp,
    xfading: bool,
    /// Input fade-in after waking (H6); settled at 1 otherwise.
    input_gain: Ramp,
    pending_ms: Option<f32>,
    asleep: bool,
    needs_clear: bool,
}

impl Echo {
    /// Prepare an echo for `sample_rate` (allocates both delay lines, L1). Initial
    /// parameters are applied without ramps.
    pub fn new(sample_rate: f32, time_ms: f32, feedback: f32, mix: f32) -> Self {
        let fs = clean_sample_rate(sample_rate);
        let max_d = (ECHO_MAX_MS as f64 * 0.001 * fs).ceil() as usize;
        let time = clean_time(time_ms).unwrap_or(250.0);
        let mut e = Echo {
            sample_rate: fs,
            lines: [DelayLine::new(max_d), DelayLine::new(max_d)],
            feedback: Ramp::linear(clean_feedback(feedback)),
            mix: Ramp::linear(clean_mix(mix)),
            param_samples: ms_to_samples(ECHO_PARAM_RAMP_MS, fs),
            xfade_samples: ms_to_samples(ECHO_CROSSFADE_MS, fs),
            requested_ms: time,
            active: 0.0,
            incoming: 0.0,
            xfade: Ramp::linear(0.0),
            xfading: false,
            input_gain: Ramp::linear(1.0),
            pending_ms: None,
            asleep: false,
            needs_clear: false,
        };
        e.active = e.ms_to_taps(time);
        e.asleep = e.mix_is_off();
        e
    }

    /// Read position for an echo time: `D − 1` taps, because the echo reads
    /// before it writes (L2, H1).
    fn ms_to_taps(&self, ms: f32) -> f64 {
        (ms as f64 * self.sample_rate / 1000.0 - 1.0).max(3.0)
    }

    fn mix_is_off(&self) -> bool {
        self.mix.is_settled() && self.mix.target() == 0.0
    }

    /// Set new targets: time in ms (1..2000), feedback (0..0.95), mix (0..1)
    /// (H2). Non-finite feedback/mix → 0; non-finite time is ignored. Never
    /// allocates; may zero the delay lines when waking from sleep (H6).
    pub fn set_params(&mut self, time_ms: f32, feedback: f32, mix: f32) {
        self.feedback
            .set_target(clean_feedback(feedback), self.param_samples);
        self.mix.set_target(clean_mix(mix), self.param_samples);
        if let Some(ms) = clean_time(time_ms) {
            if ms != self.requested_ms {
                self.requested_ms = ms;
                if self.asleep {
                    self.active = self.ms_to_taps(ms);
                    self.pending_ms = None;
                } else if self.xfading {
                    self.pending_ms = Some(ms);
                } else {
                    self.begin_crossfade(ms);
                }
            }
        }
        if self.asleep && !self.mix_is_off() {
            // Wake (H6): forget stale audio before the first wet sample.
            self.lines.iter_mut().for_each(DelayLine::clear);
            self.asleep = false;
            self.xfading = false;
            self.pending_ms = None;
            self.active = self.ms_to_taps(self.requested_ms);
            self.input_gain.reset(0.0);
            self.input_gain.set_target(1.0, self.param_samples);
        }
    }

    fn begin_crossfade(&mut self, ms: f32) {
        let t = self.ms_to_taps(ms);
        if t == self.active {
            return;
        }
        self.incoming = t;
        self.xfade.reset(0.0);
        self.xfade.set_target(1.0, self.xfade_samples);
        self.xfading = true;
    }

    /// `true` while the echo is skipped because its mix has settled at 0 (H6).
    pub fn is_asleep(&self) -> bool {
        self.asleep
    }

    /// `true` while an echo-time crossfade is running (H4).
    pub fn is_crossfading(&self) -> bool {
        self.xfading
    }

    /// The active echo delay in samples (`D`).
    pub fn delay_samples(&self) -> f64 {
        self.active + 1.0
    }

    /// The current feedback target after clamping.
    pub fn feedback_target(&self) -> f32 {
        self.feedback.target()
    }

    /// Zero the delay lines and settle every ramp at its target. Use only while no
    /// audio flows.
    pub fn reset(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::clear);
        let (f, m) = (self.feedback.target(), self.mix.target());
        self.feedback.reset(f);
        self.mix.reset(m);
        self.xfading = false;
        self.pending_ms = None;
        self.input_gain.reset(1.0);
        self.active = self.ms_to_taps(self.requested_ms);
        self.needs_clear = false;
        self.asleep = self.mix_is_off();
    }

    /// `true` when both delay lines hold only zeros.
    pub fn state_is_zero(&self) -> bool {
        self.lines.iter().all(DelayLine::is_zero)
    }

    /// Process a stereo block in place (H1, H3–H6).
    pub fn process(&mut self, block: &mut [Frame]) {
        if self.needs_clear {
            self.lines.iter_mut().for_each(DelayLine::clear);
            self.needs_clear = false;
        }
        if self.asleep {
            return;
        }
        for frame in block.iter_mut() {
            let fb = self.feedback.next_value();
            let m = self.mix.next_value();
            let c = if self.xfading {
                self.xfade.next_value()
            } else {
                0.0
            };
            let g_in = self.input_gain.next_value();
            for (ch, sample) in frame.iter_mut().enumerate() {
                let line = &mut self.lines[ch];
                let mut d = if self.xfading {
                    (1.0 - c) * line.read(self.active) + c * line.read(self.incoming)
                } else {
                    line.read(self.active)
                };
                if !d.is_finite() {
                    d = 0.0;
                    self.needs_clear = true;
                }
                let x = *sample;
                let mut w = x * g_in + fb * d;
                if w.is_finite() {
                    w = flush32(w);
                } else {
                    w = 0.0;
                    self.needs_clear = true;
                }
                line.push(w);
                *sample = (1.0 - m) * x + m * d;
            }
            if self.xfading && self.xfade.is_settled() {
                self.active = self.incoming;
                self.xfading = false;
                if let Some(ms) = self.pending_ms.take() {
                    self.begin_crossfade(ms);
                }
            }
            if self.mix_is_off() {
                // The rest of the block stays dry, exactly as mix 0 would leave it.
                self.asleep = true;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }

    #[test]
    fn integer_delay_is_exact() {
        let mut dl = DelayLine::new(100);
        for n in 0..40 {
            dl.push(if n == 0 { 1.0 } else { 0.0 });
            let y = dl.read(10.0);
            assert_eq!(y, if n == 10 { 1.0 } else { 0.0 }, "n={n}");
        }
    }

    #[test]
    fn weights_at_half() {
        let h = lagrange3_weights(1.5);
        let expect = [-1.0 / 16.0, 9.0 / 16.0, 9.0 / 16.0, -1.0 / 16.0];
        for k in 0..4 {
            assert!((h[k] - expect[k]).abs() < 1e-15);
        }
        assert!((h.iter().sum::<f64>() - 1.0).abs() < 1e-15);
        assert_eq!(lagrange3_weights(1.0), [-0.0, 1.0, -0.0, 0.0]);
    }

    #[test]
    fn fractional_delay_sine() {
        let fs = 48_000.0;
        let w = 2.0 * PI * 1000.0 / fs;
        let mut dl = DelayLine::new(100);
        let mut max_err = 0.0f64;
        for n in 0..4000 {
            dl.push((w * n as f64).sin() as f32);
            let y = dl.read(10.5) as f64;
            if n > 20 {
                let reference = (w * (n as f64 - 10.5)).sin();
                max_err = max_err.max((y - reference).abs());
            }
        }
        // 0.01 dB amplitude ≈ 1.2e-3 and 0.001 rad phase ≈ 1e-3: well inside 2e-3.
        assert!(max_err < 2e-3, "max error {max_err}");
    }

    #[test]
    fn echo_impulse_response() {
        let fs = 40_000.0;
        let mut e = Echo::new(fs, 2.5, 0.5, 1.0); // D = 100 samples exactly
        assert_eq!(e.delay_samples(), 100.0);
        let mut block: Vec<Frame> = vec![[0.0; 2]; 400];
        block[0] = [1.0, 1.0];
        e.process(&mut block);
        for (n, f) in block.iter().enumerate() {
            let expect = match n {
                100 => 1.0,
                200 => 0.5,
                300 => 0.25,
                _ => 0.0,
            };
            assert!((f[0] - expect).abs() < 1e-6, "n={n}: {}", f[0]);
            assert!((f[1] - expect).abs() < 1e-6);
        }
    }

    #[test]
    fn mix_zero_is_bit_exact() {
        let mut e = Echo::new(48_000.0, 300.0, 0.7, 0.0);
        assert!(e.is_asleep());
        let mut seed = 7;
        let mut block: Vec<Frame> = (0..1024)
            .map(|_| [noise(&mut seed), noise(&mut seed)])
            .collect();
        let orig = block.clone();
        e.process(&mut block);
        assert_eq!(block, orig);
    }

    #[test]
    fn feedback_is_capped_and_output_bounded() {
        let mut e = Echo::new(48_000.0, 50.0, 1.5, 1.0);
        assert_eq!(e.feedback_target(), ECHO_MAX_FEEDBACK);
        e.set_params(50.0, 0.999, 1.0);
        assert_eq!(e.feedback_target(), ECHO_MAX_FEEDBACK);
        let mut seed = 3;
        let mut peak = 0.0f32;
        for _ in 0..(5 * 48_000 / 256) {
            let mut block: Vec<Frame> = (0..256).map(|_| [noise(&mut seed); 2]).collect();
            e.process(&mut block);
            for f in &block {
                assert!(f[0].is_finite());
                peak = peak.max(f[0].abs());
            }
        }
        assert!(peak < 1.0 / (1.0 - ECHO_MAX_FEEDBACK) + 1.0, "peak {peak}");
    }

    #[test]
    fn time_change_crossfades_without_clicks() {
        let fs = 48_000.0f32;
        let w = 2.0 * std::f32::consts::PI * 440.0 / fs;
        let mut e = Echo::new(fs, 200.0, 0.0, 0.5);
        let mut n = 0usize;
        let mut out = Vec::new();
        let mut run = |e: &mut Echo, len: usize, out: &mut Vec<f32>| {
            let mut block: Vec<Frame> = (0..len).map(|i| [((n + i) as f32 * w).sin(); 2]).collect();
            e.process(&mut block);
            out.extend(block.iter().map(|f| f[0]));
            n += len;
        };
        run(&mut e, 48_000, &mut out);
        e.set_params(600.0, 0.0, 0.5);
        assert!(e.is_crossfading());
        run(&mut e, 2400, &mut out);
        assert!(!e.is_crossfading(), "crossfade must finish within 50 ms");
        assert!((e.delay_samples() - 28_800.0).abs() < 1e-9);
        run(&mut e, 48_000, &mut out);
        let input_step = (w / 2.0).sin() * 2.0; // largest step of a unit sine
        let max_step = out[9600..]
            .windows(2)
            .map(|v| (v[1] - v[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_step <= input_step + 0.01, "{max_step} vs {input_step}");
    }

    #[test]
    fn pending_time_change_runs_after_current_crossfade() {
        let mut e = Echo::new(48_000.0, 100.0, 0.0, 1.0);
        e.set_params(200.0, 0.0, 1.0);
        e.set_params(300.0, 0.0, 1.0);
        e.set_params(400.0, 0.0, 1.0);
        let mut block = vec![[0.0f32; 2]; 2400];
        e.process(&mut block);
        // First crossfade (to 200 ms) is done; the latest pending value (400 ms) runs now.
        assert!(e.is_crossfading());
        e.process(&mut block);
        assert!(!e.is_crossfading());
        assert!((e.delay_samples() - 19_200.0).abs() < 1e-9);
    }

    #[test]
    fn sleep_and_wake_clears_stale_audio() {
        let mut e = Echo::new(48_000.0, 10.0, 0.9, 1.0);
        let mut block: Vec<Frame> = vec![[0.5; 2]; 4800];
        e.process(&mut block);
        e.set_params(10.0, 0.9, 0.0);
        let mut silent = vec![[0.0f32; 2]; 4800];
        e.process(&mut silent);
        assert!(e.is_asleep());
        e.set_params(10.0, 0.9, 1.0);
        assert!(e.state_is_zero());
        let mut silent = vec![[0.0f32; 2]; 4800];
        e.process(&mut silent);
        assert!(silent.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
    }
}
