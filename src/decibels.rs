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

//! Gain ↔ decibel conversion with a silence floor (`docs/design/decibels.md`).
//!
//! Amplitude decibels: `dB = 20·log10(g)`, `g = 10^(dB/20)` (D1).

/// Silence floor in dB (D2). At or below it a level is treated as exactly silent.
pub const SILENCE_DB: f32 = -100.0;

/// Gain matching [`SILENCE_DB`]: `10^(-100/20) = 1e-5` (D2).
pub const SILENCE_GAIN: f32 = 1e-5;

/// `ln(10)/20`, so that `10^(dB/20) = exp(dB · K)` (D5).
const DB_TO_LN: f32 = 0.115_129_255;

/// `20/ln(10)`, so that `20·log10(g) = ln(g) · K` (D5).
const LN_TO_DB: f32 = 8.685_889;

/// Decibels to linear gain (D1–D3).
///
/// Returns `0.0` at or below [`SILENCE_DB`] and for NaN or −∞. Large values are
/// not clamped: each caller clamps its own range (D4).
#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    if db.is_nan() || db <= SILENCE_DB {
        0.0
    } else {
        (db * DB_TO_LN).exp()
    }
}

/// Linear gain to decibels (D1–D3).
///
/// Uses `|g|`. Returns [`SILENCE_DB`] at or below [`SILENCE_GAIN`] and for NaN.
#[inline]
pub fn gain_to_db(gain: f32) -> f32 {
    let g = gain.abs();
    if g.is_nan() || g <= SILENCE_GAIN {
        SILENCE_DB
    } else {
        g.ln() * LN_TO_DB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_is_zero_db() {
        assert_eq!(db_to_gain(0.0), 1.0);
        assert_eq!(gain_to_db(1.0), 0.0);
    }

    #[test]
    fn known_values() {
        assert!((db_to_gain(-6.0206) - 0.5).abs() <= 1e-5);
        assert!((db_to_gain(20.0) - 10.0).abs() <= 1e-4);
        assert!((gain_to_db(-0.5) - -6.0206).abs() <= 1e-4);
    }

    #[test]
    fn silence_floor() {
        assert_eq!(db_to_gain(-100.0), 0.0);
        assert_eq!(db_to_gain(-120.0), 0.0);
        assert_eq!(db_to_gain(f32::NEG_INFINITY), 0.0);
        assert_eq!(db_to_gain(f32::NAN), 0.0);
        assert_eq!(gain_to_db(0.0), SILENCE_DB);
        assert_eq!(gain_to_db(1e-6), SILENCE_DB);
        assert_eq!(gain_to_db(f32::NAN), SILENCE_DB);
    }

    #[test]
    fn round_trip() {
        let mut i = -990;
        while i <= 240 {
            let x = i as f32 / 10.0;
            let back = gain_to_db(db_to_gain(x));
            assert!((back - x).abs() <= 1e-3, "{x} -> {back}");
            i += 1;
        }
    }
}
