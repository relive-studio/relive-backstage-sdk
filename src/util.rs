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

//! Small shared helpers (not part of the public API).

/// Software denormal flush threshold (`effects-chain.md` C7.2): −400 dB.
pub(crate) const FLUSH_THRESHOLD: f32 = 1e-20;

/// Lowest and highest sample rates the engine accepts; others are clamped.
pub(crate) const MIN_SAMPLE_RATE: f64 = 8_000.0;
pub(crate) const MAX_SAMPLE_RATE: f64 = 384_000.0;
const FALLBACK_SAMPLE_RATE: f64 = 48_000.0;

/// Flush a tiny `f32` to exactly zero (NaN passes through unchanged).
#[inline]
pub(crate) fn flush32(v: f32) -> f32 {
    if v.abs() < FLUSH_THRESHOLD {
        0.0
    } else {
        v
    }
}

/// Flush a tiny `f64` to exactly zero (NaN passes through unchanged).
#[inline]
pub(crate) fn flush64(v: f64) -> f64 {
    if v.abs() < FLUSH_THRESHOLD as f64 {
        0.0
    } else {
        v
    }
}

/// Clamp a host-supplied sample rate into the supported range.
pub(crate) fn clean_sample_rate(fs: f32) -> f64 {
    if fs.is_finite() && fs > 0.0 {
        (fs as f64).clamp(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
    } else {
        FALLBACK_SAMPLE_RATE
    }
}

/// Milliseconds to a whole number of samples, at least 1 (`gain-ramp.md` definitions).
pub(crate) fn ms_to_samples(ms: f32, sample_rate: f64) -> u32 {
    let n = (ms as f64 * 0.001 * sample_rate).round();
    if n.is_nan() || n < 1.0 {
        1
    } else if n > u32::MAX as f64 {
        u32::MAX
    } else {
        n as u32
    }
}
