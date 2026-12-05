# per-sample parameter ramps

Source IDs such as `[S11]` refer to [sources.md](sources.md). Rule IDs such as the ones below are
cited in the code next to the lines that follow them.

## Purpose

A player that changes a cue's gain once per audio block (say every 256 frames) makes a step at
each block boundary, and the steps are heard as "zipper" noise during fades and slider moves.
Backstage uses a ramp instead, which gives a new value for **every sample**. Volume, pan, fades and every effect
parameter in `effects-chain.md` use it.

There are two kinds:

- **Linear ramp.** Equal additive steps. For pan, mix amounts, feedback and other parameters
  whose units are already perceptual, or naturally linear. Also for EQ gains held in dB.
- **Multiplicative ramp.** Equal ratio steps (linear in dB). For linear gain factors such
  as cue volume and dB-shaped fades.

## Definitions

- `Fs`: sample rate in Hz.
- `N`: ramp length in samples, `N = max(1, round(duration_s · Fs))`.
- `v`: current value, `t`: target value, `n_left`: samples remaining in the current ramp.

## Rules

### R1. Linear ramp

On retarget to `t` over `N` samples: `step = (t − v) / N`, `n_left = N`.
Each sample: if `n_left > 0` then `v = v + step`, `n_left = n_left − 1`; when `n_left` reaches 0,
set `v = t` exactly. The value used for sample *k* (k = 1..N) after the retarget is
`v0 + k · (t − v0)/N`. So the first sample after a retarget has already moved, and sample N equals
the target.

Source: linear interpolation between two values over a time interval, the same form as the
Web Audio API "linearRampToValueAtTime" formula `v(t) = V0 + (V1 − V0)·(t − T0)/(T1 − T0)`
[S11]; snapping to the exact target at the end is a design choice to remove accumulated
rounding error [S17].

### R2. Multiplicative ramp

On retarget from `v > 0` to `t > 0` over `N` samples: `ratio = (t / v)^(1/N)`, `n_left = N`.
Each sample: `v = v · ratio`, count down as in R1, snap `v = t` when `n_left` reaches 0.
Sample *k* gets `v0 · (t/v0)^(k/N)`, which is a straight line in dB.

Compute `ratio` once per retarget as `exp((ln t − ln v) / N)`. Never call `pow` per sample.

Source: the Web Audio API "exponentialRampToValueAtTime" formula
`v(t) = V0 · (V1/V0)^((t − T0)/(T1 − T0))` [S11]; the per-sample constant ratio follows from
the law of exponents (standard formula) [S1].

### R3. Multiplicative ramps to and from zero

A ratio ramp cannot start or end at 0. Backstage uses a ramp floor:

- `RAMP_FLOOR_DB = -80.0` dB, `RAMP_FLOOR_GAIN = 1e-4`.
- Ramp towards 0: ramp to `RAMP_FLOOR_GAIN`. On the last sample set `v = 0` exactly.
- Ramp up from 0: start from `v = RAMP_FLOOR_GAIN`, then ramp up as in R2.
- A ramp whose target equals its start value (both 0, or both the same gain) uses `ratio = 1`
  (no movement). It still counts down so that "ramp finished" timing stays predictable.

Why −80 dB and not the −100 dB silence floor (`decibels.md` D2): a dB-linear fade spends equal time
in each dB. Going down to −100 dB would use the last fifth of the fade on inaudible levels and make
fades sound short. The final jump from −80 dB to 0 is a step of 0.0001 of full scale, which cannot be
heard.
Source: an exponential ramp needs non-zero end values of the same sign [S11]; the −80 dB floor
and the snap to 0 are design choices [S17].

### R4. Retargeting mid-ramp

A new target that arrives while a ramp is running starts a fresh ramp **from the current value
`v`** with the full new duration. The value never jumps. Source: design choice; it keeps the output
continuous (C0), which a parameter must be to avoid an audible step [S17].

### R5. Steady state fast path

When `n_left == 0` the ramp is "settled". Code that processes a block must be able to ask
`is_settled()` and, if so, use one constant value for the whole block (for example multiply the
block by one gain). Source: design choice for CPU cost [S17].

### R6. Skipping samples

`advance(m)` moves the ramp forward by `m` samples without producing values:
linear `v += step · min(m, n_left)`; multiplicative `v *= ratio^min(m, n_left)` (one `pow`),
then snap if finished. Use this when a cue is paused but its ramp clock must keep running.
Source: closed forms of R1/R2 [S1].

### R7. Reset

`reset(value)` sets `v = t = value` and `n_left = 0` with no ramp. Use it only when no audio
is playing through the parameter (cue start, after a seek while muted). Source: design choice [S17].

### R8. Default durations

| Parameter | Kind | Duration |
|---|---|---|
| Cue volume (UI slider, master changes) | multiplicative | 20 ms |
| Pan | linear | 20 ms |
| Fade in / fade out / fade to level | multiplicative by default; linear if the cue's fade curve asks for linear amplitude | cue's fade time |
| EQ band gain (in dB) | linear (in dB, so multiplicative in gain) | 50 ms |
| Echo feedback, echo mix, reverb mix | linear | 20 ms |
| Echo time | crossfade, see `delay-echo.md` | 50 ms |

20 ms is longer than one period of the lowest audible frequencies that matter for zipper noise
(about 50 Hz), so the change is spread across a full cycle. The EQ uses a longer time because
changes to a recursive filter must be slow (`eq.md` E7).
Source: design choices [S17]; the slow-change requirement for recursive filters is [S16].

### R9. Fade start and end must be sample-exact

A fade starts on the sample where the transport schedules it, not at the next block boundary.
If a fade starts at offset `o` inside a block, samples `0..o−1` use the old value and samples
`o..` follow the new ramp. Then the cue's fade length is exact to one sample at any block size.
Source: design choice; see Purpose [S17].

### R10. Numeric type

Ramp state is `f32` for linear ramps over values of order 1 (pan, mixes). Multiplicative
ramps and long fades (more than 2^16 samples) keep `v` in `f64`, because 2^24 steps of rounding
in `f32` would drift. Because of the snap in R1/R2 the end value is exact either way.
Source: IEEE 754 binary32 has a 24-bit significand [S2]; the type choice is a design choice [S17].

## Test expectations

- Linear 0 → 1 over N=4: values `0.25, 0.5, 0.75, 1.0`, then settled.
- Multiplicative 1.0 → 0.01 over N=2: values `0.1, 0.01`.
- Multiplicative 1.0 → 0 over N=100: sample 99 ≈ `RAMP_FLOOR_GAIN^(99/100)`, sample 100 is `0.0`
  exactly.
- Retarget at half-way: the first new value differs from the last old value by no more than one
  new step.
- Each step in dB of a multiplicative ramp is constant within 1e-6 dB.
- A fade of 1 s at 48 kHz lasts 48000 samples whatever the block size (64, 256, 1024, 4096 and
  odd sizes such as 441).
