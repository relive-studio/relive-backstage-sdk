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

//! Realtime rule C4 (`docs/design/effects-chain.md`): no allocation on the audio path.
//!
//! A counting global allocator records allocations made on a thread while that
//! thread has "armed" it. Only the processing calls are armed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use relive_backstage::{
    CueEffects, CueParams, DenormalGuard, FadeCurve, Frame, GainPan, SharedCueParams,
};

struct CountingAlloc;

static ARMED_ALLOCS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
}

fn armed() -> bool {
    ARMED.try_with(Cell::get).unwrap_or(false)
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if armed() {
            ARMED_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if armed() {
            ARMED_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.dealloc(ptr, layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if armed() {
            ARMED_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

#[test]
fn audio_path_never_allocates() {
    let fs = 48_000.0;
    let shared = SharedCueParams::default();
    let mut fx = CueEffects::new(fs, &CueParams::NEUTRAL);
    let mut gp = GainPan::new(fs, 1.0, 0.0);
    let mut block: Vec<Frame> = vec![[0.0; 2]; 256];
    let mut seed = 12345u32;

    // 10 s of audio with every parameter moving.
    for b in 0..(10 * 48_000 / 256) {
        let t = b as f32 * 0.01;
        shared.store(&CueParams {
            eq_low_db: 18.0 * t.sin(),
            eq_mid_db: 18.0 * (1.3 * t).cos(),
            eq_high_db: 18.0 * (0.7 * t).sin(),
            echo_ms: 1.0 + 999.0 * (0.5 + 0.5 * (0.2 * t).sin()),
            echo_feedback: 0.5 + 0.45 * (0.9 * t).sin(),
            echo_mix: 0.5 + 0.5 * (1.1 * t).sin(),
            reverb_mix: 0.5 + 0.5 * (0.4 * t).cos(),
        });
        for f in block.iter_mut() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            *f = [v, -v];
        }

        ARMED.with(|a| a.set(true));
        {
            let _guard = DenormalGuard::new();
            fx.update_from(&shared);
            gp.set_volume_gain(0.5 + 0.5 * t.sin().abs());
            gp.set_pan(t.cos());
            if b % 400 == 0 {
                gp.start_fade(
                    if b % 800 == 0 { 0.2 } else { 1.0 },
                    300.0,
                    FadeCurve::Decibel,
                );
            }
            fx.process(&mut block);
            gp.process(&mut block);
        }
        ARMED.with(|a| a.set(false));
    }

    assert_eq!(
        ARMED_ALLOCS.load(Ordering::Relaxed),
        0,
        "allocation on the audio path"
    );
}
