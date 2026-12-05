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

//! # ReLIVE Backstage
//!
//! Per-cue audio DSP for live playback: sample-accurate gain, fade and pan
//! ramps, a three-band EQ, an echo and a reverb. No dependencies, and nothing
//! on the audio path allocates, locks or blocks.
//!
//! Each module follows one design note in `docs/design/`. Comments cite the
//! note's rule IDs (`E1`, `R8`, `C9`...) next to the code that implements them.
//!
//! | Module | Design note | What it does |
//! |---|---|---|
//! | [`decibels`] | `decibels.md` | gain ↔ dB with a −100 dB silence floor |
//! | [`gain_ramp`] | `gain-ramp.md` | per-sample linear and multiplicative ramps |
//! | [`eq`] | `eq.md` | three-band EQ (Audio EQ Cookbook biquads) |
//! | [`delay_echo`] | `delay-echo.md` | fractional delay line and echo |
//! | [`reverb`] | `reverb.md` | Schroeder/Moorer reverb with Freeverb tuning |
//! | [`effects_chain`] | `effects-chain.md` | the per-cue chain, gain/fade/pan, realtime helpers |
//!
//! ## Usage
//!
//! Build the processors off the audio thread, when a cue is prepared or the
//! device rate changes (this allocates). In the audio callback, hold a
//! [`DenormalGuard`] for the whole callback, then run each cue's block through
//! [`CueEffects::process`] and [`GainPan::process`] and mix it into the output.
//!
//! ```
//! use relive_backstage::{CueEffects, CueParams, DenormalGuard, FadeCurve, Frame, GainPan};
//!
//! // When the cue is prepared (allocates).
//! let params = CueParams { reverb_mix: 0.25, ..CueParams::NEUTRAL };
//! let mut effects = CueEffects::new(48_000.0, &params);
//! let mut gain_pan = GainPan::new(48_000.0, 1.0, 0.0);
//! let mut block: Vec<Frame> = vec![[0.0, 0.0]; 256]; // filled by your decoder
//!
//! // In the audio callback (no allocation, locks or blocking).
//! let _denormals = DenormalGuard::new();
//! effects.process(&mut block);
//! gain_pan.process(&mut block);
//!
//! // Fade out over two seconds; the echo and reverb tails fade with it.
//! gain_pan.start_fade(0.0, 2000.0, FadeCurve::Decibel);
//! ```
//!
//! To start a fade on an exact sample inside a block, split the block at that
//! offset: process the first part, call [`GainPan::start_fade`], process the
//! rest. Processing does not depend on block size, so this is sample-exact.
//!
//! To change settings from another thread, share a [`SharedCueParams`] and call
//! [`CueEffects::update_from`] at the start of each block.

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod decibels;
pub mod delay_echo;
pub mod effects_chain;
pub mod eq;
pub mod gain_ramp;
pub mod reverb;
mod util;

pub use decibels::{db_to_gain, gain_to_db, SILENCE_DB, SILENCE_GAIN};
pub use effects_chain::{
    pan_frame, CueEffects, CueParams, DenormalGuard, FadeCurve, GainPan, SharedCueParams,
};
pub use gain_ramp::{Ramp, RampKind};

/// One interleaved stereo frame `[left, right]`, the host's block element type.
pub type Frame = [f32; 2];
