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

//! Three-band cue EQ (`docs/design/eq.md`): low shelf, mid peak, high shelf.
//!
//! Second-order sections designed with the Audio EQ Cookbook formulas (E2, E3),
//! run in Direct Form I with `f64` coefficients and state (E4, E5). Gains are
//! ramped in dB and the coefficients are recomputed on a 16-sample clock while a
//! ramp runs (E7). The EQ is bypassed when flat (E8).

use std::f64::consts::{LN_10, PI};

use crate::gain_ramp::Ramp;
use crate::util::{clean_sample_rate, flush64, ms_to_samples};
use crate::Frame;

/// Lowest band gain in dB (E1).
pub const EQ_MIN_DB: f32 = -18.0;
/// Highest band gain in dB (E1).
pub const EQ_MAX_DB: f32 = 18.0;
/// Low shelf corner frequency in Hz (band layout).
pub const LOW_SHELF_HZ: f64 = 100.0;
/// Mid peak centre frequency in Hz (band layout).
pub const MID_PEAK_HZ: f64 = 1000.0;
/// Mid peak Q (band layout).
pub const MID_PEAK_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// High shelf corner frequency in Hz (band layout).
pub const HIGH_SHELF_HZ: f64 = 8000.0;
/// Shelf slope `S` of both shelves (band layout).
pub const SHELF_SLOPE: f64 = 1.0;
/// Band gain ramp time in ms (E7, gain-ramp R8).
pub const EQ_RAMP_MS: f32 = 50.0;
/// Coefficient update interval in samples while a gain ramp runs (E7).
pub const EQ_UPDATE_INTERVAL: u32 = 16;

/// Highest corner frequency as a fraction of the sample rate (E6).
const MAX_F0_RATIO: f64 = 0.45;
/// How closely output history must match input history before bypass (E8).
const BYPASS_MATCH: f64 = 1e-9;

/// Clamp a band gain to the EQ range; non-finite → 0 dB (E1).
pub fn clamp_eq_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(EQ_MIN_DB, EQ_MAX_DB)
    } else {
        0.0
    }
}

/// Cookbook filter type of a band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandKind {
    /// Low shelf; parameter is the shelf slope `S`.
    LowShelf,
    /// Peaking EQ; parameter is `Q`.
    Peaking,
    /// High shelf; parameter is the shelf slope `S`.
    HighShelf,
}

/// Normalised biquad coefficients (`a0` divided out, E3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiquadCoeffs {
    /// Feed-forward coefficient for `x[n]`.
    pub b0: f64,
    /// Feed-forward coefficient for `x[n−1]`.
    pub b1: f64,
    /// Feed-forward coefficient for `x[n−2]`.
    pub b2: f64,
    /// Feedback coefficient for `y[n−1]`.
    pub a1: f64,
    /// Feedback coefficient for `y[n−2]`.
    pub a2: f64,
}

impl BiquadCoeffs {
    /// The pass-through filter.
    pub const IDENTITY: Self = BiquadCoeffs {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// Design one cookbook band (E2, E3). `param` is `S` for shelves and `Q` for
    /// the peak. `f0` is clamped to `0.45·Fs` (E6).
    pub fn design(kind: BandKind, sample_rate: f64, f0: f64, param: f64, gain_db: f64) -> Self {
        BandDesign::new(kind, sample_rate, f0, param).coeffs(gain_db)
    }

    /// Magnitude response in dB at `freq_hz`, from `|H(e^{jω})|`.
    pub fn gain_db_at(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        let w = 2.0 * PI * freq_hz / sample_rate;
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        // H(e^{jw}) = (b0 + b1·e^{-jw} + b2·e^{-2jw}) / (1 + a1·e^{-jw} + a2·e^{-2jw})
        let num_re = self.b0 + self.b1 * c1 + self.b2 * c2;
        let num_im = -(self.b1 * s1 + self.b2 * s2);
        let den_re = 1.0 + self.a1 * c1 + self.a2 * c2;
        let den_im = -(self.a1 * s1 + self.a2 * s2);
        let num_power = num_re * num_re + num_im * num_im;
        let den_power = den_re * den_re + den_im * den_im;
        let mag = (num_power / den_power).sqrt();
        20.0 * mag.log10()
    }
}

/// The parts of a band design that depend only on `f0` and `Fs` (E6).
#[derive(Clone, Copy, Debug)]
struct BandDesign {
    kind: BandKind,
    cosw: f64,
    sinw: f64,
    param: f64,
}

impl BandDesign {
    fn new(kind: BandKind, sample_rate: f64, f0: f64, param: f64) -> Self {
        let f0 = f0.min(MAX_F0_RATIO * sample_rate).max(1.0);
        let w0 = 2.0 * PI * f0 / sample_rate;
        BandDesign {
            kind,
            cosw: w0.cos(),
            sinw: w0.sin(),
            param,
        }
    }

    /// Coefficients for a gain in dB (E2, E3). Sub-expressions are shared between
    /// the numerator and denominator so that 0 dB gives `b = a` exactly (E8).
    fn coeffs(&self, gain_db: f64) -> BiquadCoeffs {
        let a = (gain_db * (LN_10 / 40.0)).exp(); // A = 10^(dB/40)
        let (cosw, sinw) = (self.cosw, self.sinw);
        let (b0, b1, b2, a0, a1, a2);
        match self.kind {
            BandKind::Peaking => {
                let alpha = sinw / (2.0 * self.param);
                b0 = 1.0 + alpha * a;
                b1 = -2.0 * cosw;
                b2 = 1.0 - alpha * a;
                a0 = 1.0 + alpha / a;
                a1 = -2.0 * cosw;
                a2 = 1.0 - alpha / a;
            }
            BandKind::LowShelf | BandKind::HighShelf => {
                let alpha = sinw / 2.0 * ((a + 1.0 / a) * (1.0 / self.param - 1.0) + 2.0).sqrt();
                let k = 2.0 * a.sqrt() * alpha;
                let ap1 = a + 1.0;
                let am1 = a - 1.0;
                let am1c = am1 * cosw;
                let ap1c = ap1 * cosw;
                if self.kind == BandKind::LowShelf {
                    b0 = a * (ap1 - am1c + k);
                    b1 = 2.0 * a * (am1 - ap1c);
                    b2 = a * (ap1 - am1c - k);
                    a0 = ap1 + am1c + k;
                    a1 = -2.0 * (am1 + ap1c);
                    a2 = ap1 + am1c - k;
                } else {
                    b0 = a * (ap1 + am1c + k);
                    b1 = -2.0 * a * (am1 + ap1c);
                    b2 = a * (ap1 + am1c - k);
                    a0 = ap1 - am1c + k;
                    a1 = 2.0 * (am1 - ap1c);
                    a2 = ap1 - am1c - k;
                }
            }
        }
        BiquadCoeffs {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }
}

/// Direct Form I history for one channel of one band (E4).
#[derive(Clone, Copy, Debug, Default)]
struct Df1 {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Df1 {
    #[inline]
    fn process(&mut self, c: &BiquadCoeffs, x: f64) -> f64 {
        // Grouped so that b = a with matching history yields exactly x (E8).
        let y = c.b0 * x + (c.b1 * self.x1 - c.a1 * self.y1) + (c.b2 * self.x2 - c.a2 * self.y2);
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }

    fn is_finite(&self) -> bool {
        self.x1.is_finite() && self.x2.is_finite() && self.y1.is_finite() && self.y2.is_finite()
    }

    fn flush(&mut self) {
        self.x1 = flush64(self.x1);
        self.x2 = flush64(self.x2);
        self.y1 = flush64(self.y1);
        self.y2 = flush64(self.y2);
    }

    fn matches_input(&self) -> bool {
        (self.x1 - self.y1).abs() <= BYPASS_MATCH && (self.x2 - self.y2).abs() <= BYPASS_MATCH
    }
}

#[derive(Clone, Debug)]
struct Band {
    design: BandDesign,
    gain: Ramp,
    coeffs: BiquadCoeffs,
    state: [Df1; 2],
}

impl Band {
    fn new(design: BandDesign, gain_db: f32) -> Self {
        let g = clamp_eq_db(gain_db);
        Band {
            design,
            gain: Ramp::linear(g),
            coeffs: design.coeffs(g as f64),
            state: [Df1::default(); 2],
        }
    }

    fn is_flat(&self) -> bool {
        self.gain.is_settled() && self.gain.target() == 0.0
    }
}

/// The per-cue three-band EQ, stereo (E9).
#[derive(Clone, Debug)]
pub struct ThreeBandEq {
    ramp_samples: u32,
    bands: [Band; 3],
    /// Coefficient update clock, runs across block boundaries (effects-chain C10).
    clock: u32,
    bypassed: bool,
    /// Last two inputs per channel while bypassed: `[x[n−1], x[n−2]]` (E8).
    history: [[f64; 2]; 2],
}

impl ThreeBandEq {
    /// Prepare an EQ for `sample_rate` with initial band gains `[low, mid, high]` in
    /// dB, applied without a ramp (gain-ramp R7).
    pub fn new(sample_rate: f32, gains_db: [f32; 3]) -> Self {
        let fs = clean_sample_rate(sample_rate);
        let designs = [
            BandDesign::new(BandKind::LowShelf, fs, LOW_SHELF_HZ, SHELF_SLOPE),
            BandDesign::new(BandKind::Peaking, fs, MID_PEAK_HZ, MID_PEAK_Q),
            BandDesign::new(BandKind::HighShelf, fs, HIGH_SHELF_HZ, SHELF_SLOPE),
        ];
        let bands = [
            Band::new(designs[0], gains_db[0]),
            Band::new(designs[1], gains_db[1]),
            Band::new(designs[2], gains_db[2]),
        ];
        let bypassed = bands.iter().all(Band::is_flat);
        ThreeBandEq {
            ramp_samples: ms_to_samples(EQ_RAMP_MS, fs),
            bands,
            clock: 0,
            bypassed,
            history: [[0.0; 2]; 2],
        }
    }

    /// Set new target gains `[low, mid, high]` in dB (clamped, E1). They are
    /// reached over [`EQ_RAMP_MS`] (E7). Never allocates.
    pub fn set_gains(&mut self, gains_db: [f32; 3]) {
        for (band, g) in self.bands.iter_mut().zip(gains_db) {
            band.gain.set_target(clamp_eq_db(g), self.ramp_samples);
        }
        if self.bypassed && !self.bands.iter().all(Band::is_flat) {
            self.leave_bypass();
        }
    }

    /// Current (ramped) band gains in dB.
    pub fn gains_db(&self) -> [f32; 3] {
        [
            self.bands[0].gain.value(),
            self.bands[1].gain.value(),
            self.bands[2].gain.value(),
        ]
    }

    /// Coefficients currently in use, `[low, mid, high]`.
    pub fn coefficients(&self) -> [BiquadCoeffs; 3] {
        [
            self.bands[0].coeffs,
            self.bands[1].coeffs,
            self.bands[2].coeffs,
        ]
    }

    /// `true` while the EQ is skipped because it is flat (E8).
    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    /// Clear all history and settle the gains at their targets (E10). Use only while
    /// no audio flows (cue start, seek while muted).
    pub fn reset(&mut self) {
        for band in &mut self.bands {
            let t = band.gain.target();
            band.gain.reset(t);
            band.coeffs = band.design.coeffs(t as f64);
            band.state = [Df1::default(); 2];
        }
        self.history = [[0.0; 2]; 2];
        self.bypassed = self.bands.iter().all(Band::is_flat);
    }

    /// `true` when every history value is exactly zero.
    pub fn state_is_zero(&self) -> bool {
        let bands_zero = self.bands.iter().all(|b| {
            b.state
                .iter()
                .all(|s| s.x1 == 0.0 && s.x2 == 0.0 && s.y1 == 0.0 && s.y2 == 0.0)
        });
        bands_zero && self.history.iter().flatten().all(|v| *v == 0.0)
    }

    fn leave_bypass(&mut self) {
        for band in &mut self.bands {
            for (ch, st) in band.state.iter_mut().enumerate() {
                let [h1, h2] = self.history[ch];
                *st = Df1 {
                    x1: h1,
                    x2: h2,
                    y1: h1,
                    y2: h2,
                };
            }
        }
        self.bypassed = false;
    }

    fn try_enter_bypass(&mut self) {
        let flat = self.bands.iter().all(Band::is_flat);
        let settled_tail = self
            .bands
            .iter()
            .all(|b| b.state.iter().all(Df1::matches_input));
        if flat && settled_tail {
            for ch in 0..2 {
                let s = self.bands[0].state[ch];
                self.history[ch] = [s.x1, s.x2];
            }
            self.bypassed = true;
        }
    }

    /// Process a stereo block in place.
    pub fn process(&mut self, block: &mut [Frame]) {
        if block.is_empty() {
            return;
        }
        if !self.bypassed {
            self.try_enter_bypass();
        }
        if self.bypassed {
            let n = block.len();
            for ch in 0..2 {
                self.history[ch] = if n >= 2 {
                    [block[n - 1][ch] as f64, block[n - 2][ch] as f64]
                } else {
                    [block[0][ch] as f64, self.history[ch][0]]
                };
            }
            self.clock =
                (self.clock + (n % EQ_UPDATE_INTERVAL as usize) as u32) % EQ_UPDATE_INTERVAL;
            return;
        }

        for frame in block.iter_mut() {
            let tick = self.clock == 0;
            for band in &mut self.bands {
                if !band.gain.is_settled() {
                    let g = band.gain.next_f64();
                    if tick || band.gain.is_settled() {
                        band.coeffs = band.design.coeffs(g);
                    }
                }
            }
            self.clock = (self.clock + 1) % EQ_UPDATE_INTERVAL;
            for (ch, sample) in frame.iter_mut().enumerate() {
                let mut s = *sample as f64;
                for band in &mut self.bands {
                    s = band.state[ch].process(&band.coeffs, s);
                }
                *sample = s as f32;
            }
        }

        // End of block: software denormal flush and non-finite recovery (E10).
        for band in &mut self.bands {
            if band.state.iter().all(Df1::is_finite) {
                band.state.iter_mut().for_each(Df1::flush);
            } else {
                band.state = [Df1::default(); 2];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f64 = 48_000.0;

    fn design(kind: BandKind, gain: f64) -> BiquadCoeffs {
        let (f0, p) = match kind {
            BandKind::LowShelf => (LOW_SHELF_HZ, SHELF_SLOPE),
            BandKind::Peaking => (MID_PEAK_HZ, MID_PEAK_Q),
            BandKind::HighShelf => (HIGH_SHELF_HZ, SHELF_SLOPE),
        };
        BiquadCoeffs::design(kind, FS, f0, p, gain)
    }

    #[test]
    fn zero_db_is_identity_coefficients() {
        for kind in [BandKind::LowShelf, BandKind::Peaking, BandKind::HighShelf] {
            let c = design(kind, 0.0);
            assert_eq!(c.b0, 1.0, "{kind:?}");
            assert_eq!(c.b1, c.a1, "{kind:?}");
            assert_eq!(c.b2, c.a2, "{kind:?}");
        }
    }

    #[test]
    fn zero_db_is_bit_exact_when_filtering() {
        // Force the filtering path (not bypass) by stepping DF1 directly.
        for kind in [BandKind::LowShelf, BandKind::Peaking, BandKind::HighShelf] {
            let c = design(kind, 0.0);
            let mut st = Df1::default();
            let mut seed = 1u32;
            for _ in 0..10_000 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let x = ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) as f64;
                assert_eq!(st.process(&c, x), x);
            }
        }
    }

    #[test]
    fn low_shelf_plus_12() {
        let c = design(BandKind::LowShelf, 12.0);
        assert!((c.gain_db_at(0.0, FS) - 12.0).abs() < 0.01);
        assert!(c.gain_db_at(10_000.0, FS).abs() < 0.1);
        // Shelf midpoint: half the dB gain at f0.
        assert!((c.gain_db_at(LOW_SHELF_HZ, FS) - 6.0).abs() < 0.05);
    }

    #[test]
    fn high_shelf_minus_18() {
        let c = design(BandKind::HighShelf, -18.0);
        assert!((c.gain_db_at(FS / 2.0, FS) - -18.0).abs() < 0.01);
        assert!(c.gain_db_at(100.0, FS).abs() < 0.1);
        assert!((c.gain_db_at(HIGH_SHELF_HZ, FS) - -9.0).abs() < 0.05);
    }

    #[test]
    fn peak_plus_6_at_centre() {
        let c = design(BandKind::Peaking, 6.0);
        assert!((c.gain_db_at(MID_PEAK_HZ, FS) - 6.0).abs() < 0.01);
    }

    #[test]
    fn f0_is_clamped_at_low_rates() {
        let c = BiquadCoeffs::design(BandKind::HighShelf, 8_000.0, HIGH_SHELF_HZ, 1.0, 6.0);
        assert!(c.b0.is_finite() && c.a1.is_finite() && c.a2.is_finite());
    }

    #[test]
    fn flat_eq_is_bypassed_and_transparent() {
        let mut eq = ThreeBandEq::new(48_000.0, [0.0; 3]);
        assert!(eq.is_bypassed());
        let mut block: Vec<Frame> = (0..256)
            .map(|i| [(i as f32).sin(), (i as f32).cos()])
            .collect();
        let orig = block.clone();
        eq.process(&mut block);
        assert_eq!(block, orig);
    }

    #[test]
    fn gains_are_clamped_and_sanitised() {
        let mut eq = ThreeBandEq::new(48_000.0, [40.0, -40.0, f32::NAN]);
        assert_eq!(eq.gains_db(), [18.0, -18.0, 0.0]);
        eq.set_gains([f32::INFINITY, 3.0, -3.0]);
        assert_eq!(eq.bands[0].gain.target(), 0.0);
    }

    #[test]
    fn leaving_and_reentering_bypass_is_seamless() {
        let fs = 48_000.0;
        let mut eq = ThreeBandEq::new(fs, [0.0; 3]);
        let sig = |n: usize| (2.0 * std::f32::consts::PI * 440.0 * n as f32 / fs).sin() * 0.5;
        let mut prev = 0.0f32;
        let mut n = 0usize;
        let mut max_step = 0.0f32;
        for block_idx in 0..200 {
            if block_idx == 10 {
                eq.set_gains([6.0, -6.0, 6.0]);
            }
            if block_idx == 60 {
                eq.set_gains([0.0; 3]);
            }
            let mut block: Vec<Frame> = (0..256).map(|i| [sig(n + i); 2]).collect();
            eq.process(&mut block);
            for f in &block {
                max_step = max_step.max((f[0] - prev).abs());
                prev = f[0];
            }
            n += 256;
        }
        assert!(eq.is_bypassed(), "EQ should be bypassed again once flat");
        // 440 Hz at 0.5 amplitude steps ≤ 0.029 per sample; +6 dB can double it.
        assert!(max_step < 0.07, "max step {max_step}");
    }

    #[test]
    fn full_range_sweep_has_no_clicks() {
        let fs = 48_000.0f32;
        let sig = |n: usize| (2.0 * std::f32::consts::PI * 100.0 * n as f32 / fs).sin();
        let render = |moving: bool| {
            let mut eq = ThreeBandEq::new(fs, [if moving { -18.0 } else { 18.0 }; 3]);
            let mut out = Vec::new();
            let mut n = 0;
            for b in 0..60 {
                if moving && b == 10 {
                    eq.set_gains([18.0; 3]);
                }
                let mut block: Vec<Frame> = (0..256).map(|i| [sig(n + i); 2]).collect();
                eq.process(&mut block);
                out.extend(block.iter().map(|f| f[0]));
                n += 256;
            }
            out
        };
        let max_step = |v: &[f32]| {
            v.windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max)
        };
        let steady = render(false);
        let moving = render(true);
        assert!(moving.iter().all(|v| v.is_finite()));
        let s_ref = max_step(&steady[5000..]);
        let s_mov = max_step(&moving);
        assert!(s_mov <= 1.25 * s_ref, "moving {s_mov} vs steady {s_ref}");
    }
}
