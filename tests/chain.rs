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

//! Chain-level tests from `docs/design/effects-chain.md` ("Test expectations") and the
//! click checks (no sample-to-sample jump larger than the signal itself).

use relive_backstage::{CueEffects, CueParams, FadeCurve, Frame, GainPan, SharedCueParams};

const FS: f32 = 48_000.0;

fn noise(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
}

/// Deterministic stereo test signal: two sines plus a little noise.
fn signal(len: usize) -> Vec<Frame> {
    let mut seed = 42;
    (0..len)
        .map(|n| {
            let t = n as f32 / FS;
            let l = 0.4 * (2.0 * std::f32::consts::PI * 220.0 * t).sin() + 0.05 * noise(&mut seed);
            let r = 0.4 * (2.0 * std::f32::consts::PI * 330.0 * t).sin() + 0.05 * noise(&mut seed);
            [l, r]
        })
        .collect()
}

fn max_step(v: &[f32]) -> f32 {
    v.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

/// Run `input` through a cue in blocks of `bs`, applying parameter changes at
/// fixed sample positions (blocks are split there, as a host would for an
/// event inside a block).
fn render(
    input: &[Frame],
    bs: usize,
    events: &[(usize, CueParams)],
    start: &CueParams,
) -> Vec<Frame> {
    let mut fx = CueEffects::new(FS, start);
    let mut gp = GainPan::new(FS, 1.0, 0.0);
    let mut out = input.to_vec();
    let mut pos = 0;
    let mut ev = 0;
    while pos < out.len() {
        while ev < events.len() && events[ev].0 == pos {
            fx.set_params(&events[ev].1);
            gp.set_pan(if ev % 2 == 0 { 0.5 } else { -0.25 });
            gp.set_volume_gain(if ev % 2 == 0 { 0.7 } else { 1.0 });
            ev += 1;
        }
        let next_event = events.get(ev).map_or(out.len(), |e| e.0);
        let end = (pos + bs).min(next_event).min(out.len());
        fx.process(&mut out[pos..end]);
        gp.process(&mut out[pos..end]);
        pos = end;
    }
    out
}

fn busy_params() -> (CueParams, Vec<(usize, CueParams)>) {
    let start = CueParams {
        eq_low_db: -6.0,
        eq_mid_db: 3.0,
        eq_high_db: 0.0,
        echo_ms: 120.0,
        echo_feedback: 0.4,
        echo_mix: 0.3,
        reverb_mix: 0.2,
    };
    let a = CueParams {
        eq_low_db: 9.0,
        eq_mid_db: -12.0,
        eq_high_db: 6.0,
        echo_ms: 333.3,
        echo_feedback: 0.7,
        echo_mix: 0.5,
        reverb_mix: 0.6,
    };
    let b = CueParams {
        eq_low_db: 0.0,
        eq_mid_db: 0.0,
        eq_high_db: -18.0,
        echo_ms: 75.5,
        echo_feedback: 0.2,
        echo_mix: 0.1,
        reverb_mix: 0.9,
    };
    (start, vec![(0, a), (30_011, b), (61_000, a)])
}

#[test]
fn neutral_chain_is_bit_exact() {
    let input = signal(20_000);
    let mut out = input.clone();
    let mut fx = CueEffects::new(FS, &CueParams::NEUTRAL);
    let mut gp = GainPan::new(FS, 1.0, 0.0);
    for chunk in out.chunks_mut(256) {
        fx.process(chunk);
        gp.process(chunk);
    }
    assert_eq!(out, input);
}

#[test]
fn neutral_chain_with_gain_is_exact_multiply() {
    let input = signal(4096);
    let mut out = input.clone();
    let mut fx = CueEffects::new(FS, &CueParams::NEUTRAL);
    let mut gp = GainPan::new(FS, 0.5, 0.0);
    fx.process(&mut out);
    gp.process(&mut out);
    for (o, i) in out.iter().zip(&input) {
        assert_eq!(*o, [i[0] * 0.5, i[1] * 0.5]);
    }
}

#[test]
fn block_size_independence() {
    let input = signal(96_000);
    let (start, events) = busy_params();
    let reference = render(&input, 256, &events, &start);
    for bs in [1usize, 64, 441, 4096, 8192] {
        let out = render(&input, bs, &events, &start);
        let max_diff = out
            .iter()
            .zip(&reference)
            .map(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()))
            .fold(0.0, f32::max);
        assert!(max_diff <= 1e-6, "block size {bs}: max diff {max_diff}");
    }
}

#[test]
fn shared_params_drive_the_chain() {
    let shared = SharedCueParams::default();
    let mut fx = CueEffects::new(FS, &CueParams::NEUTRAL);
    let p = CueParams {
        reverb_mix: 0.5,
        ..CueParams::NEUTRAL
    };
    shared.store(&p);
    fx.update_from(&shared);
    assert_eq!(fx.params(), p);
    assert!(!fx.reverb().is_asleep());
}

#[test]
fn hostile_values_are_sanitised() {
    let bad = CueParams {
        eq_low_db: f32::NAN,
        eq_mid_db: 1e9,
        eq_high_db: f32::NEG_INFINITY,
        echo_ms: f32::NAN,
        echo_feedback: 7.0,
        echo_mix: f32::INFINITY,
        reverb_mix: -3.0,
    };
    let mut fx = CueEffects::new(f32::NAN, &bad);
    assert_eq!(fx.sample_rate(), 48_000.0);
    fx.set_params(&bad);
    let mut block = signal(48_000);
    fx.process(&mut block);
    assert!(block.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
}

#[test]
fn fade_out_silences_effect_tails() {
    let p = CueParams {
        echo_ms: 300.0,
        echo_feedback: 0.8,
        echo_mix: 0.5,
        reverb_mix: 1.0,
        ..CueParams::NEUTRAL
    };
    let mut fx = CueEffects::new(FS, &p);
    let mut gp = GainPan::new(FS, 1.0, 0.0);
    let mut block = signal(48_000);
    fx.process(&mut block);
    gp.process(&mut block);
    gp.start_fade(0.0, 2000.0, FadeCurve::Decibel);
    let mut out = Vec::new();
    for _ in 0..4 {
        let mut b = signal(48_000);
        fx.process(&mut b);
        gp.process(&mut b);
        out.extend(b);
    }
    let fade_len = 96_000;
    assert!(out[fade_len - 2][0] != 0.0 || out[fade_len - 2][1] != 0.0);
    assert!(out[fade_len - 1..]
        .iter()
        .all(|f| f[0] == 0.0 && f[1] == 0.0));
    assert!(gp.is_silent());
}

#[test]
fn silence_drains_every_state_to_zero() {
    // Every effect at maximum, but the echo at 20 ms: at 0.95 feedback a tail needs
    // about 900 round trips to fall below the 1e-20 flush (see delay-echo.md H3).
    let p = CueParams {
        eq_low_db: 18.0,
        eq_mid_db: 18.0,
        eq_high_db: 18.0,
        echo_ms: 20.0,
        echo_feedback: 0.95,
        echo_mix: 1.0,
        reverb_mix: 1.0,
    };
    let mut fx = CueEffects::new(FS, &p);
    let mut seed = 1;
    let mut loud: Vec<Frame> = (0..48_000)
        .map(|_| [noise(&mut seed), noise(&mut seed)])
        .collect();
    fx.process(&mut loud);
    let mut block = vec![[0.0f32; 2]; 480];
    for _ in 0..(60 * 100) {
        block.fill([0.0; 2]);
        fx.process(&mut block);
    }
    assert!(fx.state_is_zero());
    assert!(block.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
}

/// Shared click-check: move one set of parameters while a tone plays and compare
/// the largest step with the largest step of the steady result at either end.
fn click_check(from: CueParams, to: CueParams) {
    let w = 2.0 * std::f32::consts::PI * 440.0 / FS;
    let tone = |n: usize| (n as f32 * w).sin() * 0.5;
    let run = |start: CueParams, change: Option<CueParams>| {
        let mut fx = CueEffects::new(FS, &start);
        let mut out = Vec::new();
        for b in 0..200 {
            if b == 100 {
                if let Some(c) = change {
                    fx.set_params(&c);
                }
            }
            let mut block: Vec<Frame> = (0..256).map(|i| [tone(b * 256 + i); 2]).collect();
            fx.process(&mut block);
            out.extend(block.iter().map(|f| f[0]));
        }
        out
    };
    let steady_a = max_step(&run(from, None)[25_600..]);
    let steady_b = max_step(&run(to, None)[25_600..]);
    let moving = run(from, Some(to));
    let s = max_step(&moving[25_600..]);
    let bound = 1.25 * steady_a.max(steady_b) + 1e-3;
    assert!(
        s <= bound,
        "moving step {s} > bound {bound} ({from:?} -> {to:?})"
    );
}

#[test]
fn eq_move_has_no_clicks() {
    let a = CueParams {
        eq_low_db: -18.0,
        eq_mid_db: -18.0,
        eq_high_db: -18.0,
        ..CueParams::NEUTRAL
    };
    let b = CueParams {
        eq_low_db: 18.0,
        eq_mid_db: 18.0,
        eq_high_db: 18.0,
        ..CueParams::NEUTRAL
    };
    click_check(a, b);
    click_check(b, CueParams::NEUTRAL);
}

#[test]
fn echo_moves_have_no_clicks() {
    let a = CueParams {
        echo_ms: 150.0,
        echo_feedback: 0.0,
        echo_mix: 0.0,
        ..CueParams::NEUTRAL
    };
    let b = CueParams {
        echo_ms: 150.0,
        echo_feedback: 0.0,
        echo_mix: 1.0,
        ..CueParams::NEUTRAL
    };
    click_check(a, b);
    click_check(b, a);
    let c = CueParams {
        echo_ms: 900.0,
        ..b
    };
    click_check(b, c);
}

#[test]
fn reverb_moves_have_no_clicks() {
    let a = CueParams::NEUTRAL;
    let b = CueParams {
        reverb_mix: 1.0,
        ..CueParams::NEUTRAL
    };
    click_check(a, b);
    click_check(b, a);
}
