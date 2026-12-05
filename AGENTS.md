# ReLIVE Backstage: guide for coding agents and contributors

This file is for people working on Backstage, or using it in their own project, with or without a
coding agent. Agents that read `AGENTS.md` (Codex, Cursor, GitHub Copilot and others) pick it up
directly; Claude Code reads it through [`CLAUDE.md`](CLAUDE.md).

## Start here

Read in this order; stop when you have what the task needs.

1. [`README.md`](README.md): what Backstage is, how to use it, build and try it.
2. The crate docs at the top of [`src/lib.rs`](src/lib.rs): the module map and the host usage.
3. The design note for the area you touch, in [`docs/design/`](docs/design). Every behaviour rule
   is written there with an ID (`E1`, `R8`, `C9`...), and the code cites those IDs.
4. [`docs/design/sources.md`](docs/design/sources.md) for the public sources the rules cite, and
   [`docs/provenance.md`](docs/provenance.md) for how the code was written (clean room).
5. [`examples/render.rs`](examples/render.rs): a complete host, from preparing a cue to a
   sample-exact fade.

## Where to look

| Task | Design note | Code | Tests |
|---|---|---|---|
| Decibels, silence floor | `decibels.md` | `src/decibels.rs` | unit tests in the module |
| Per-sample ramps | `gain-ramp.md` | `src/gain_ramp.rs` | unit tests in the module |
| Gain, fade, pan | `gain-ramp.md` R8–R9, `effects-chain.md` C9 | `src/effects_chain/gain_pan.rs` | `tests/chain.rs` |
| Three-band EQ | `eq.md` | `src/eq.rs` | unit tests, `tests/chain.rs` |
| Delay line, echo | `delay-echo.md` | `src/delay_echo.rs` | unit tests, `tests/chain.rs` |
| Reverb | `reverb.md` | `src/reverb.rs` | unit tests, `tests/chain.rs` |
| Chain order, work per block | `effects-chain.md` C1, C11 | `src/effects_chain/mod.rs` | `tests/chain.rs` |
| Cue settings, settings from another thread | `effects-chain.md` C2 | `src/effects_chain/params.rs` | unit tests in the module |
| Denormals, CPU flush-to-zero | `effects-chain.md` C7 | `src/effects_chain/denormal.rs` | unit tests in the module |
| No allocation on the audio path | `effects-chain.md` C4 | everything under `process` | `tests/realtime.rs` |
| Shared helpers (flush, sample-rate clamp) | — | `src/util.rs` | — |
| The example program | — | `examples/render.rs` | run by CI |
| CI | — | `.github/workflows/ci.yml` | — |

## Commands

These are exactly what CI runs, on Linux, Windows and macOS. Run them before you send a change.

```sh
cargo test --all-targets
cargo test --doc
cargo run --release --example render -- --out target/demo.wav
cargo fmt --check
cargo clippy --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps
```

Only stable Rust is needed: no system libraries and no other tools.

## Rules for changes

1. **Design first.** A change in behaviour starts as a change to the design note. Give a new rule
   the next free ID, cite a public source or mark it a design choice `[S17]`, then cite the ID in
   the code.
2. **Real-time safety.** Nothing reachable from `process` may allocate, lock, block, do I/O or
   panic on any input. Prepare buffers in constructors. Non-finite input must not stick: recover to
   silence as the notes describe. `tests/realtime.rs` fails on any allocation.
3. **Block-size independence.** Output must be the same for any block size from 1 to 8192 frames.
   Keep counters and clocks running across blocks.
4. **Clean room.** Write from the design notes and their public sources only. Don't read or copy
   the source code of other audio libraries, plugins or products while working on Backstage, and
   don't paste code from them. This applies to agents too: don't fetch or reproduce such code.
5. **No dependencies** in `[dependencies]`. Dev-dependencies for tests and examples are fine.
6. **`unsafe` only in `src/effects_chain/denormal.rs`**, each block with a `// SAFETY:` comment.
7. **Every source file starts with the Apache-2.0 header** used in the existing files.
8. **Write for the reader.** Doc comments say what a function does and cite the rule IDs it
   follows. Name things after the design notes' terms. No local paths, no to-do lists and no notes
   about who wrote what in the code: open an issue instead.

## Using Backstage in your own project

What an agent integrating Backstage into a player needs to get right:

- **Dependency:** `relive-backstage = { git = "https://github.com/relive-studio/relive-backstage-sdk", tag = "v0.1.0" }`.
- **Audio format:** blocks of `Frame` = `[f32; 2]`, interleaved stereo, any block size. For mono
  audio, put the same sample in both channels.
- **One `CueEffects` and one `GainPan` per playing cue.** Never share one between cues.
- **Build them off the audio thread** (`CueEffects::new` allocates its delay buffers). Build again
  when the device sample rate changes; to replay a cue from the start, call `reset()` instead.
- **In the audio callback:** create a `DenormalGuard` first and keep it for the whole callback.
  Then, per cue, `effects.process(block)`, then `gain_pan.process(block)`, then mix into the
  output. Order matters: gain and fade come after the effects, so a fade also fades the tails.
- **Settings from the UI thread:** share a `SharedCueParams` (lock-free atomics). The UI calls
  `store`; the audio thread calls `effects.update_from(&shared)` at the start of each block.
  Changes are smoothed per sample, so the UI can update as often as it likes.
- **Sample-exact fades:** split the block at the fade's first sample, process the first part, call
  `gain_pan.start_fade(...)`, process the rest. See `examples/render.rs`.
- **Don't** call constructors, `println!`, logging or anything that locks inside the callback.

## Commits and pull requests

- Keep changes small and focused. The commit message says what changed and why, and cites rule IDs
  where they apply.
- Work done with a coding agent is welcome. If the agent did a real share of the change, credit it
  with a `Co-Authored-By:` trailer; the human author stays responsible for the change.
- Issues are welcome now. Pull requests from outside contributors open once a contributor
  agreement is in place.
