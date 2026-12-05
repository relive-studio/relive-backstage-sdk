# Working on ReLIVE Backstage

Guide for contributors and coding agents.

## Commands

- Test: `cargo test` (unit tests, `tests/`, and the doc examples)
- Format: `cargo fmt`
- Docs: `cargo doc --no-deps`

Run all three before sending a change.

## Layout

- `src/`: one module per design note. `effects_chain/` holds the chain, gain/fade/pan, shared
  parameters and the denormal guard.
- `docs/design/`: the design notes. Each rule has an ID (`E1`, `R8`...) and cites its sources from
  `docs/design/sources.md`.
- `tests/chain.rs`: whole-chain checks. `tests/realtime.rs`: real-time rules.

## Rules

1. **Design first.** A change in behaviour starts as a change to the design note. Give a new rule
   the next free ID, cite a public source or mark it a design choice `[S17]`, then cite the ID in
   the code.
2. **Real-time safety.** Nothing reachable from `process` may allocate, lock, block, do I/O or
   panic on any input. Prepare buffers in constructors. Non-finite input must not stick: recover to
   silence as the notes describe.
3. **Block-size independence.** Output must be the same for any block size from 1 to 8192 frames.
   Keep counters and clocks running across blocks.
4. **Clean room.** Write from the design notes and their public sources only. Don't read or copy
   the source code of other audio libraries, plugins or products while working on Backstage, and
   don't paste code from them.
5. **No dependencies** in `[dependencies]`. Dev-dependencies for tests are fine.
6. **`unsafe` only in `src/effects_chain/denormal.rs`**, each block with a `// SAFETY:` comment.
7. **Every source file starts with the Apache-2.0 header** used in the existing files.
8. **Write for the reader.** Doc comments say what a function does and cite the rule IDs it
   follows. Name things after the design notes' terms. No notes about who wrote what, no local paths,
   no to-do lists in the code: open an issue instead.
