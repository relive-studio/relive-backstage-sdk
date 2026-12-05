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

//! Per-sample parameter ramps (`docs/design/gain-ramp.md`).
//!
//! A [`Ramp`] produces a new value for every sample, so volume, pan, fades and
//! effect parameters move smoothly inside a block instead of stepping once per
//! block. Two kinds exist:
//!
//! * [`RampKind::Linear`]: equal additive steps (R1);
//! * [`RampKind::Multiplicative`]: equal ratio steps, i.e. linear in dB (R2),
//!   with a −80 dB floor for ramps that start or end at zero (R3).
//!
//! State is kept in `f64` for every kind (R10 allows this), and the last sample
//! of a ramp is snapped to the exact target (R1, R2).

use crate::util::ms_to_samples;

/// Floor used by multiplicative ramps to and from zero, in dB (R3).
pub const RAMP_FLOOR_DB: f32 = -80.0;

/// Floor used by multiplicative ramps to and from zero, as a gain (R3).
pub const RAMP_FLOOR_GAIN: f64 = 1e-4;

/// The shape of a [`Ramp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RampKind {
    /// Equal additive steps (R1). For pan, mix amounts, feedback, dB values.
    Linear,
    /// Equal ratio steps, linear in dB (R2, R3). For linear gain factors.
    /// Values are never negative; negative inputs are treated as 0.
    Multiplicative,
}

/// A per-sample parameter ramp. Plain data: copying or replacing one never allocates.
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    kind: RampKind,
    value: f64,
    target: f64,
    /// Added per sample (linear) or multiplied per sample (multiplicative).
    step: f64,
    remaining: u32,
}

impl Ramp {
    /// A settled ramp of the given kind sitting at `value` (non-finite → 0).
    pub fn new(kind: RampKind, value: f32) -> Self {
        let v = clean(kind, value).unwrap_or(0.0);
        Ramp {
            kind,
            value: v,
            target: v,
            step: neutral_step(kind),
            remaining: 0,
        }
    }

    /// A settled linear ramp at `value`.
    pub fn linear(value: f32) -> Self {
        Self::new(RampKind::Linear, value)
    }

    /// A settled multiplicative ramp at `value`.
    pub fn multiplicative(value: f32) -> Self {
        Self::new(RampKind::Multiplicative, value)
    }

    /// The ramp's kind.
    pub fn kind(&self) -> RampKind {
        self.kind
    }

    /// The current value (the value most recently returned by [`next_value`](Self::next_value)).
    ///
    /// Note: right after a multiplicative ramp up from 0 is started, this reports the
    /// −80 dB floor it starts from (R3) until the first sample is produced.
    pub fn value(&self) -> f32 {
        self.value as f32
    }

    /// The current value in `f64`.
    pub fn value_f64(&self) -> f64 {
        self.value
    }

    /// The value the ramp is heading to (or sits at, when settled).
    pub fn target(&self) -> f32 {
        self.target as f32
    }

    /// Samples left in the running ramp; 0 when settled.
    pub fn remaining(&self) -> u32 {
        self.remaining
    }

    /// `true` when no ramp is running (R5): the value is constant.
    pub fn is_settled(&self) -> bool {
        self.remaining == 0
    }

    /// Jump to `value` with no ramp (R7). Use only while no audio flows through
    /// the parameter. Non-finite values are ignored.
    pub fn reset(&mut self, value: f32) {
        if let Some(v) = clean(self.kind, value) {
            self.value = v;
            self.target = v;
            self.step = neutral_step(self.kind);
            self.remaining = 0;
        }
    }

    /// Ramp to `target` over `samples` samples (at least 1), starting from the
    /// current value (R4).
    ///
    /// If `target` equals the current target, the running ramp is left alone, so
    /// a host may call this every block with an unchanged value. Non-finite
    /// targets are ignored.
    pub fn set_target(&mut self, target: f32, samples: u32) {
        if let Some(t) = clean(self.kind, target) {
            if t != self.target {
                self.begin(t, samples);
            }
        }
    }

    /// Like [`set_target`](Self::set_target) with a duration in milliseconds.
    pub fn set_target_ms(&mut self, target: f32, ms: f32, sample_rate: f32) {
        self.set_target(target, ms_to_samples(ms, sample_rate as f64));
    }

    /// Always start a fresh ramp to `target` over `samples` samples from the
    /// current value, even when the target is unchanged (R3: a ramp to its own
    /// value still counts down). Non-finite targets are ignored.
    pub fn restart(&mut self, target: f32, samples: u32) {
        if let Some(t) = clean(self.kind, target) {
            self.begin(t, samples);
        }
    }

    /// Change the ramp's kind, then [`restart`](Self::restart) it. The current
    /// value is kept (a multiplicative ramp clamps a negative value to 0).
    pub fn restart_with_kind(&mut self, kind: RampKind, target: f32, samples: u32) {
        self.kind = kind;
        if kind == RampKind::Multiplicative && self.value < 0.0 {
            self.value = 0.0;
        }
        if clean(kind, target).is_some() {
            self.restart(target, samples);
        } else {
            // Keep a consistent settled state under the new kind.
            self.target = self.value;
            self.step = neutral_step(kind);
            self.remaining = 0;
        }
    }

    fn begin(&mut self, t: f64, samples: u32) {
        let n = samples.max(1);
        self.target = t;
        self.remaining = n;
        match self.kind {
            RampKind::Linear => {
                self.step = (t - self.value) / n as f64;
            }
            RampKind::Multiplicative => {
                if self.value <= 0.0 && t <= 0.0 {
                    self.value = 0.0;
                    self.step = 1.0;
                } else {
                    let from = if self.value > 0.0 {
                        self.value
                    } else {
                        RAMP_FLOOR_GAIN
                    };
                    let to = if t > 0.0 { t } else { RAMP_FLOOR_GAIN };
                    self.value = from;
                    self.step = ((to.ln() - from.ln()) / n as f64).exp();
                }
            }
        }
    }

    /// Produce the value for the next sample.
    #[inline]
    pub fn next_value(&mut self) -> f32 {
        self.next_f64() as f32
    }

    /// Produce the value for the next sample, in `f64`.
    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        if self.remaining > 0 {
            self.remaining -= 1;
            if self.remaining == 0 {
                self.value = self.target;
                self.step = neutral_step(self.kind);
            } else {
                match self.kind {
                    RampKind::Linear => self.value += self.step,
                    RampKind::Multiplicative => self.value *= self.step,
                }
            }
        }
        self.value
    }

    /// Move the ramp forward by `samples` samples without producing values (R6).
    pub fn advance(&mut self, samples: u32) {
        if samples == 0 || self.remaining == 0 {
            return;
        }
        if samples >= self.remaining {
            self.value = self.target;
            self.step = neutral_step(self.kind);
            self.remaining = 0;
            return;
        }
        match self.kind {
            RampKind::Linear => self.value += self.step * samples as f64,
            RampKind::Multiplicative => self.value *= self.step.powf(samples as f64),
        }
        self.remaining -= samples;
    }
}

fn neutral_step(kind: RampKind) -> f64 {
    match kind {
        RampKind::Linear => 0.0,
        RampKind::Multiplicative => 1.0,
    }
}

fn clean(kind: RampKind, v: f32) -> Option<f64> {
    if !v.is_finite() {
        return None;
    }
    let v = v as f64;
    Some(match kind {
        RampKind::Linear => v,
        RampKind::Multiplicative => v.max(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_quarter_steps() {
        let mut r = Ramp::linear(0.0);
        r.set_target(1.0, 4);
        let v: Vec<f32> = (0..4).map(|_| r.next_value()).collect();
        assert_eq!(v, vec![0.25, 0.5, 0.75, 1.0]);
        assert!(r.is_settled());
        assert_eq!(r.next_value(), 1.0);
    }

    #[test]
    fn multiplicative_two_steps() {
        let mut r = Ramp::multiplicative(1.0);
        r.set_target(0.01, 2);
        // The target is the f32 0.01 (≈ 0.0099999998 in f64), so allow f32 precision.
        assert!((r.next_f64() - 0.1).abs() < 1e-7);
        assert_eq!(r.next_value(), 0.01);
        assert!(r.is_settled());
    }

    #[test]
    fn multiplicative_to_zero_uses_floor_then_snaps() {
        let mut r = Ramp::multiplicative(1.0);
        r.set_target(0.0, 100);
        let mut last = 0.0;
        for _ in 0..99 {
            last = r.next_f64();
        }
        let expect = RAMP_FLOOR_GAIN.powf(99.0 / 100.0);
        assert!((last - expect).abs() < 1e-12, "{last} vs {expect}");
        assert_eq!(r.next_value(), 0.0);
        assert!(r.is_settled());
    }

    #[test]
    fn multiplicative_up_from_zero_starts_at_floor() {
        let mut r = Ramp::multiplicative(0.0);
        r.set_target(1.0, 4);
        let first = r.next_f64();
        let expect = RAMP_FLOOR_GAIN * (1.0 / RAMP_FLOOR_GAIN).powf(0.25);
        assert!((first - expect).abs() < 1e-12);
        r.next_value();
        r.next_value();
        assert_eq!(r.next_value(), 1.0);
    }

    #[test]
    fn zero_to_zero_counts_down_without_moving() {
        let mut r = Ramp::multiplicative(0.0);
        r.restart(0.0, 3);
        assert!(!r.is_settled());
        assert_eq!(r.next_value(), 0.0);
        assert_eq!(r.next_value(), 0.0);
        assert_eq!(r.next_value(), 0.0);
        assert!(r.is_settled());
    }

    #[test]
    fn retarget_midway_is_continuous() {
        let mut r = Ramp::linear(0.0);
        r.set_target(1.0, 100);
        let mut last = 0.0;
        for _ in 0..50 {
            last = r.next_value();
        }
        r.set_target(-1.0, 100);
        let new_step = (-1.0 - last) / 100.0;
        let first = r.next_value();
        assert!((first - last).abs() <= new_step.abs() + 1e-6);
    }

    #[test]
    fn same_target_does_not_restart() {
        let mut r = Ramp::linear(0.0);
        r.set_target(1.0, 10);
        r.next_value();
        r.set_target(1.0, 10);
        assert_eq!(r.remaining(), 9);
    }

    #[test]
    fn multiplicative_db_steps_are_constant() {
        let mut r = Ramp::multiplicative(1.0);
        r.set_target(0.001, 1000);
        let mut prev = r.value_f64();
        let mut first_step = None;
        for _ in 0..999 {
            let v = r.next_f64();
            let step_db = 20.0 * (v / prev).log10();
            match first_step {
                None => first_step = Some(step_db),
                Some(s) => assert!((step_db - s).abs() < 1e-6),
            }
            prev = v;
        }
    }

    #[test]
    fn advance_matches_stepping() {
        for kind in [RampKind::Linear, RampKind::Multiplicative] {
            let mut a = Ramp::new(kind, 0.5);
            let mut b = a;
            a.set_target(2.0, 1000);
            b.set_target(2.0, 1000);
            for _ in 0..300 {
                a.next_value();
            }
            b.advance(300);
            assert!((a.value_f64() - b.value_f64()).abs() < 1e-9);
            b.advance(5000);
            assert!(b.is_settled());
            assert_eq!(b.value(), 2.0);
        }
    }

    #[test]
    fn non_finite_targets_are_ignored() {
        let mut r = Ramp::linear(0.3);
        r.set_target(f32::NAN, 10);
        r.set_target(f32::INFINITY, 10);
        assert!(r.is_settled());
        assert_eq!(r.value(), 0.3);
    }
}
