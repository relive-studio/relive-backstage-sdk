<p align="center"><img src="docs/logo.png" alt="ReLIVE logo" width="320"></p>

# ReLIVE Backstage

[![CI](https://github.com/relive-studio/relive-backstage-sdk/actions/workflows/ci.yml/badge.svg)](https://github.com/relive-studio/relive-backstage-sdk/actions/workflows/ci.yml)

Per-cue audio DSP for live playback, in Rust. Backstage is the effects engine of
[ReLIVE Stage](https://github.com/relive-studio/relive-stage), and you can use it in any player that
mixes cues or clips in real time.

- **Gain, fade and pan that change every sample**, so fades and slider moves never "zipper". Fades
  can start on an exact sample inside a block.
- **Three-band EQ** (low shelf, mid peak, high shelf), built from the Audio EQ Cookbook formulas.
- **Echo** with a fractional delay line, so changing the delay time doesn't click.
- **Reverb** in the Schroeder/Moorer style with the public-domain Freeverb tuning.
- **Real-time safe:** nothing on the audio path allocates, locks or blocks. Denormals are flushed in
  hardware where the CPU supports it, and in software everywhere.
- **Same output at any block size**, from 1 to 8192 frames.
- No dependencies. Tested on Linux, Windows and macOS.

Status: 0.1, not yet on crates.io. The API may change before 1.0.

## Use it

```toml
[dependencies]
relive-backstage = { git = "https://github.com/relive-studio/relive-backstage-sdk", tag = "v0.1.0" }
```

```rust
use relive_backstage::{CueEffects, CueParams, DenormalGuard, FadeCurve, Frame, GainPan};

// When the cue is prepared (allocates).
let params = CueParams { reverb_mix: 0.25, ..CueParams::NEUTRAL };
let mut effects = CueEffects::new(48_000.0, &params);
let mut gain_pan = GainPan::new(48_000.0, 1.0, 0.0);
let mut block: Vec<Frame> = vec![[0.0, 0.0]; 256]; // filled by your decoder

// In the audio callback (no allocation, locks or blocking).
let _denormals = DenormalGuard::new();
effects.process(&mut block);
gain_pan.process(&mut block);

// Fade out over two seconds; the echo and reverb tails fade with it.
gain_pan.start_fade(0.0, 2000.0, FadeCurve::Decibel);
```

The crate documentation (`cargo doc --open`) covers the rest of the API.

## Try it

Backstage is a library, so it has no program of its own to run. To hear what it does, run the
example: it renders a sound through the effects chain and writes a WAV file. You only need Rust
(see [Build from source](#build-from-source)).

```sh
git clone https://github.com/relive-studio/relive-backstage-sdk
cd relive-backstage-sdk
cargo run --release --example render
```

That writes `backstage-render.wav`: the Westminster chime (Big Ben's bells, also the school chime
heard across Japan) with echo and reverb. Try your own sound and settings:

```sh
cargo run --release --example render -- my-sound.wav --out processed.wav --reverb 0.5 --high -6
cargo run --release --example render -- my-sound.wav --fade-ms 2000
cargo run --release --example render -- --help
```

The input can be a 16, 24 or 32-bit integer WAV or a 32-bit float WAV, mono or stereo, at any
sample rate. The code is in [`examples/render.rs`](examples/render.rs) and shows the whole host
side: preparing a cue, processing it block by block, and starting a fade on an exact sample.

## How it is built

Every behaviour is written down first, in the design notes in [`docs/design/`](docs/design), and
each rule there has an ID (`E1`, `R8`, `C9`...). The code cites those IDs next to the lines that
implement them, so you can go from a line of code to the reason for it, and back.

| Design note | Module |
|---|---|
| [decibels.md](docs/design/decibels.md) | `decibels`: gain ↔ dB, silence floor |
| [gain-ramp.md](docs/design/gain-ramp.md) | `gain_ramp`: per-sample ramps |
| [eq.md](docs/design/eq.md) | `eq`: three-band EQ |
| [delay-echo.md](docs/design/delay-echo.md) | `delay_echo`: delay line and echo |
| [reverb.md](docs/design/reverb.md) | `reverb`: reverb |
| [effects-chain.md](docs/design/effects-chain.md) | `effects_chain`: the chain, gain/fade/pan, real-time rules |

Every rule cites public sources: papers, books, standards and public-domain code, listed in
[sources.md](docs/design/sources.md). Backstage is a clean-room implementation; see
[docs/provenance.md](docs/provenance.md).

## Build from source

Backstage is a library: building it produces a Rust crate, not a program to run. To use it in
your project, add the dependency shown in [Use it](#use-it) and Cargo builds it for you. To build
and test it on its own:

1. Install Rust (stable) with [rustup](https://rustup.rs). Nothing else is needed: no system
   libraries, no C compiler, no other tools.
2. Get the code and build it:

   ```sh
   git clone https://github.com/relive-studio/relive-backstage-sdk
   cd relive-backstage-sdk
   cargo build --release
   ```

3. Run the tests and build the API documentation:

   ```sh
   cargo test
   cargo doc --no-deps --open
   ```

CI builds and tests every change on Linux and Windows (x86-64) and on macOS (Apple silicon).

`tests/chain.rs` checks the whole chain (clicks, block-size independence, silence), and
`tests/realtime.rs` checks the real-time rules. Before sending a change, also run
`cargo fmt --check` and `cargo clippy --all-targets`. Contributors and coding agents: read
[AGENTS.md](AGENTS.md) first. It says where to look for each task, the rules for changes, and how
to integrate Backstage into a player. Claude Code reads it through [CLAUDE.md](CLAUDE.md).

## Contributors

- [illyacordoba](https://github.com/illyacordoba)
- [Foneet](https://github.com/Foneet)

## Licence

Copyright 2026 illyacordoba and Foneet.

Apache-2.0, see [LICENSE](LICENSE). If you redistribute Backstage or a product that includes it, pass
on the [NOTICE](NOTICE) file as section 4(d) of the licence asks: in your own NOTICE file, your
documentation, or your credits.

Backstage is provided "as is", without warranty of any kind, and the authors are not liable for
any damages from its use; see sections 7 and 8 of the licence. Test it with your own setup before
relying on it in a live show.

Outside contributions will open once a contributor agreement is in place.
