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

//! The per-cue effects chain and its realtime rules (`docs/design/effects-chain.md`).
//!
//! Chain order (C1): EQ → echo → reverb → gain (volume × fade) → pan.
//! [`CueEffects`] runs the first three stages, [`GainPan`] the last two; the host
//! runs them in that order and mixes the result into its output.
//!
//! Realtime rules: [`CueEffects::new`] and [`GainPan::new`] allocate and belong
//! off the audio thread; every other method is allocation-free, lock-free and
//! never blocks (C4–C6). Hardware denormal flushing is per callback through
//! [`DenormalGuard`] (C7.1); every recursive stage also flushes in software (C7.2).

mod denormal;
mod gain_pan;
mod params;

pub use denormal::DenormalGuard;
pub use gain_pan::{pan_frame, FadeCurve, GainPan, PAN_RAMP_MS, VOLUME_RAMP_MS};
pub use params::{CueParams, SharedCueParams, DEFAULT_ECHO_MS};

use crate::delay_echo::Echo;
use crate::eq::ThreeBandEq;
use crate::reverb::Reverb;
use crate::util::clean_sample_rate;
use crate::Frame;

/// The per-cue effects processor: EQ → echo → reverb on a stereo block, in place.
///
/// Build it off the audio thread with [`new`](Self::new) (this allocates the delay
/// and reverb buffers for the device sample rate). When the device rate changes,
/// build a new one off the audio thread and swap it in (C12).
#[derive(Clone, Debug)]
pub struct CueEffects {
    sample_rate: f32,
    params: CueParams,
    eq: ThreeBandEq,
    echo: Echo,
    reverb: Reverb,
}

impl CueEffects {
    /// Prepare the effects of one cue for `sample_rate` with `params` applied at
    /// once, without ramps (cue start, `gain-ramp.md` R7). Allocates.
    ///
    /// Sample rates are clamped to 8 kHz..384 kHz; a non-finite or non-positive
    /// rate means 48 kHz.
    pub fn new(sample_rate: f32, params: &CueParams) -> Self {
        let fs = clean_sample_rate(sample_rate) as f32;
        CueEffects {
            sample_rate: fs,
            params: *params,
            eq: ThreeBandEq::new(fs, [params.eq_low_db, params.eq_mid_db, params.eq_high_db]),
            echo: Echo::new(fs, params.echo_ms, params.echo_feedback, params.echo_mix),
            reverb: Reverb::new(fs, params.reverb_mix),
        }
    }

    /// The sample rate this processor was prepared for.
    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// The parameters most recently given (unclamped, as passed in).
    pub fn params(&self) -> CueParams {
        self.params
    }

    /// Apply new cue settings (C2). Every value is clamped and ramped by its
    /// stage; unchanged values leave running ramps alone, so calling this every
    /// block is fine. Never allocates; may zero an effect's buffers when it wakes.
    pub fn set_params(&mut self, p: &CueParams) {
        self.params = *p;
        self.eq.set_gains([p.eq_low_db, p.eq_mid_db, p.eq_high_db]);
        self.echo.set_params(p.echo_ms, p.echo_feedback, p.echo_mix);
        self.reverb.set_mix(p.reverb_mix);
    }

    /// [`set_params`](Self::set_params) from lock-free shared storage (C6).
    pub fn update_from(&mut self, shared: &SharedCueParams) {
        let p = shared.load();
        if p != self.params {
            self.set_params(&p);
        }
    }

    /// Process one interleaved stereo block in place (any length, C10, C11).
    pub fn process(&mut self, block: &mut [Frame]) {
        self.eq.process(block);
        self.echo.process(block);
        self.reverb.process(block);
    }

    /// Zero all effect state and settle every ramp at its target. Use only while
    /// no audio flows (cue restart, seek while muted).
    pub fn reset(&mut self) {
        self.eq.reset();
        self.echo.reset();
        self.reverb.reset();
    }

    /// The EQ stage.
    pub fn eq(&self) -> &ThreeBandEq {
        &self.eq
    }

    /// The echo stage.
    pub fn echo(&self) -> &Echo {
        &self.echo
    }

    /// The reverb stage.
    pub fn reverb(&self) -> &Reverb {
        &self.reverb
    }

    /// `true` when every filter history, delay line and reverb buffer is exactly
    /// zero (used by tests of the denormal rules, C7).
    pub fn state_is_zero(&self) -> bool {
        self.eq.state_is_zero() && self.echo.state_is_zero() && self.reverb.state_is_zero()
    }
}
