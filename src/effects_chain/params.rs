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

//! The seven cue effect fields and their lock-free hand-over (`effects-chain.md` C2, C6).

use std::sync::atomic::{AtomicU32, Ordering};

/// Echo time used when a cue has no valid `echo_ms` (inactive while the mix is 0).
pub const DEFAULT_ECHO_MS: f32 = 250.0;

/// A cue's effect settings, named after ReLIVE Stage's cue fields (C2).
///
/// Out-of-range values are clamped by the engine and non-finite values replaced
/// by the neutral value; the host does not need to pre-clean them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CueParams {
    /// Low shelf gain, dB, −18..+18.
    pub eq_low_db: f32,
    /// Mid peak gain, dB, −18..+18.
    pub eq_mid_db: f32,
    /// High shelf gain, dB, −18..+18.
    pub eq_high_db: f32,
    /// Echo time, ms, 1..2000.
    pub echo_ms: f32,
    /// Echo feedback, 0..0.95 (higher values are capped at 0.95).
    pub echo_feedback: f32,
    /// Echo dry/wet, 0..1.
    pub echo_mix: f32,
    /// Reverb dry/wet, 0..1.
    pub reverb_mix: f32,
}

impl CueParams {
    /// Every effect neutral: flat EQ, echo and reverb off.
    pub const NEUTRAL: CueParams = CueParams {
        eq_low_db: 0.0,
        eq_mid_db: 0.0,
        eq_high_db: 0.0,
        echo_ms: DEFAULT_ECHO_MS,
        echo_feedback: 0.0,
        echo_mix: 0.0,
        reverb_mix: 0.0,
    };

    /// `true` when the settings leave the audio untouched (echo time ignored).
    pub fn is_neutral(&self) -> bool {
        self.eq_low_db == 0.0
            && self.eq_mid_db == 0.0
            && self.eq_high_db == 0.0
            && self.echo_mix == 0.0
            && self.reverb_mix == 0.0
    }
}

impl Default for CueParams {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// [`CueParams`] shared between the UI thread (writer) and the audio thread
/// (reader) without locks: one atomic per field holding the `f32` bits, relaxed
/// ordering (C6). Each field is independent, so a reader may see some fields
/// from a newer store than others; every field is still a whole, valid value.
#[derive(Debug)]
pub struct SharedCueParams {
    fields: [AtomicU32; 7],
}

impl SharedCueParams {
    /// Shared storage holding `params`.
    pub fn new(params: &CueParams) -> Self {
        let s = SharedCueParams {
            fields: Default::default(),
        };
        s.store(params);
        s
    }

    /// Publish new settings (UI thread). Lock-free, never blocks.
    pub fn store(&self, p: &CueParams) {
        let values = [
            p.eq_low_db,
            p.eq_mid_db,
            p.eq_high_db,
            p.echo_ms,
            p.echo_feedback,
            p.echo_mix,
            p.reverb_mix,
        ];
        for (slot, v) in self.fields.iter().zip(values) {
            slot.store(v.to_bits(), Ordering::Relaxed);
        }
    }

    /// Read the latest settings (audio thread). Lock-free, never blocks.
    pub fn load(&self) -> CueParams {
        let f = |i: usize| f32::from_bits(self.fields[i].load(Ordering::Relaxed));
        CueParams {
            eq_low_db: f(0),
            eq_mid_db: f(1),
            eq_high_db: f(2),
            echo_ms: f(3),
            echo_feedback: f(4),
            echo_mix: f(5),
            reverb_mix: f(6),
        }
    }
}

impl Default for SharedCueParams {
    fn default() -> Self {
        Self::new(&CueParams::NEUTRAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_load_round_trip() {
        let p = CueParams {
            eq_low_db: -3.5,
            eq_mid_db: 2.0,
            eq_high_db: 18.0,
            echo_ms: 375.0,
            echo_feedback: 0.4,
            echo_mix: 0.25,
            reverb_mix: 0.6,
        };
        let s = SharedCueParams::default();
        assert_eq!(s.load(), CueParams::NEUTRAL);
        s.store(&p);
        assert_eq!(s.load(), p);
        assert!(!p.is_neutral());
        assert!(CueParams::default().is_neutral());
    }
}
