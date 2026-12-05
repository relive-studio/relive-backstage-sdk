# delay line and echo

Source IDs such as `[S5]` refer to [sources.md](sources.md). Rule IDs such as the ones below are
cited in the code next to the lines that follow them.

## Purpose

A fractional delay line (a ring buffer read at a non-integer delay) and, built on it, the cue
echo: a feedback delay controlled by `echo_ms`, `echo_feedback` and `echo_mix`.

## Part 1: delay line

### L1. Storage

- One ring buffer per channel, length `L` a power of two with
  `L ≥ ceil(MAX_DELAY_S · Fs) + 4`. The `+4` gives room for the interpolator taps (L4).
- Index wrapping uses `index & (L − 1)`. No modulo and no bounds-check panic on the audio thread.
- The buffer is allocated and zeroed when the cue is prepared for a sample rate, on a non-audio
  thread. The audio thread never resizes it.
Source: the circular-buffer delay line [S5]; power-of-two masking and preparation off the
audio thread are design choices that follow the realtime rules [S12], [S17].

### L2. Order of read and write

- A plain delay (no feedback) writes `x[n]` first, then reads, then advances the write index by
  one. A delay of 0 samples then returns `x[n]`.
- A delay with feedback (the echo, H1) must **read first**, because the sample it writes depends
  on what it reads. That needs every tap read in L4 to be older than the slot about to be
  written: `D ≥ 4` samples. The echo's minimum of 1 ms is at least 22 samples at 22.05 kHz, so it
  always meets this.
Source: delay-line definition `y[n] = x[n − D]` [S5]; the order is a design choice [S17].

### L3. Integer delays

For integer `D`, `y[n] = buf[(w − D) & (L − 1)]`, where `w` is the index just written.
Source: [S5].

### L4. Fractional delays: 3rd-order Lagrange interpolation

For a delay `D ≥ 1` samples (not necessarily an integer):
```
i = floor(D) − 1            (integer, ≥ 0)
d = D − i                   (so 1 ≤ d < 2, the well-centred range)
h0 = −(d−1)(d−2)(d−3) / 6
h1 =   d (d−2)(d−3) / 2
h2 =  −d (d−1)(d−3) / 2
h3 =   d (d−1)(d−2) / 6
y[n] = h0·x[n−i] + h1·x[n−i−1] + h2·x[n−i−2] + h3·x[n−i−3]
```
Here `x[n−k]` means `buf[(w − k) & (L − 1)]`. For integer `D`, `d = 1`, so
`h1 = 1` and the others are 0: the result equals L3 exactly.

The weights are the Lagrange interpolation polynomial `h_k(d) = Π_{j≠k} (d − j)/(k − j)` for
`N = 3`. They are maximally flat at DC. Keeping `d` in `[1, 2)` keeps the interpolation point
between the middle two taps, where the error is smallest.

Why Lagrange and not linear or allpass:
- Linear interpolation (`N = 1`) is a low-pass filter that changes with the fractional part. Halfway between samples
  its response is `|H| = cos(ω/2)`, which is −3 dB at `Fs/4` (12 kHz at 48 kHz), and moving the delay changes the tone audibly.
- First-order allpass interpolation has a flat magnitude but is recursive. When the delay
  changes, its state produces transients, so it is unsuitable for a delay that moves.
- 3rd-order Lagrange is FIR (no state), cheap (4 taps) and much flatter than linear.
Source: fractional delay filter design and Lagrange interpolation [S6], [S5]; allpass
interpolation's problem with time-varying delay [S5], [S7]; Lagrange weights are the standard
polynomial interpolation formula [S19].

### L5. Delay range

`MAX_DELAY_S = 2.0` s. The delay asked for is clamped to `[1 ms, MAX_DELAY_S]`, then converted:
`D = delay_ms · Fs / 1000`.
Source: design choice; a host can raise the upper limit (see `effects-chain.md` C2) [S17].

## Part 2: echo

### H1. Signal flow (per channel)

```
d[n]   = delay_read(D)                     (L4)
write  = x[n] + fb · d[n]                  (written into the delay line)
wet[n] = d[n]
y[n]   = (1 − mix) · x[n] + mix · wet[n]
```
This is a feedback comb filter used as an echo. The first echo arrives after `D` samples at level
`mix`, the k-th echo at `mix · fb^(k−1)`.
Source: the feedback comb filter / feedback delay [S5], [S18]; the dry/wet crossfade is a
standard linear mix (standard formula) [S1].

Order (L2): read `d[n]` **before** writing the new sample, because the new sample depends
on `d[n]`. With at least 1 ms of delay the taps read are never the slot being written.

### H2. Parameters

| Parameter | Range | Smoothing |
|---|---|---|
| time `echo_ms` | clamp to `[1, 2000]` ms | two-tap crossfade, H4 |
| feedback `echo_feedback` | clamp to `[0, 0.95]` | linear ramp, 20 ms |
| mix `echo_mix` | clamp to `[0, 1]` | linear ramp, 20 ms |

Feedback is capped at 0.95 even though the UI allows values up to (not including) 1. The loop
gain must stay below 1 for the loop to be stable. At 0.95 a steady input can build up to
`1/(1 − 0.95) = 20` times (+26 dB) in the loop, so a higher cap would only add risk.
Source: a feedback comb filter is stable for `|fb| < 1`, and its steady-state gain at its
resonances is `1/(1 − |fb|)` [S5]; the 0.95 cap is a design choice [S17].

### H3. Feedback loop safety

- After each block, flush any delay-line sample written with `|v| < 1e-20` to 0, or (cheaper)
  flush the value **before** writing it: `if |write| < 1e-20 { write = 0 }`.
- If `write` is ever not finite, write 0 and set a flag so the engine can clear this cue's echo
  buffer at the next block.
Source: denormal handling [S13]; non-finite recovery is a design choice [S17].

### H4. Changing echo time while playing

Moving the read position quickly would pitch-shift the echo (tape-style) and, for large jumps, read
backwards through the buffer. A ReLIVE operator moving the slider expects the echo to move to the
new time, not to warble. So:

- Keep two read taps, A and B, each with its own delay `D_A`, `D_B` and a crossfade gain.
- When the target time changes: the inactive tap is set to the new delay, and the output crossfades
  from the active to the inactive tap over 50 ms using the linear ramp (`gain-ramp.md` R1):
  `d[n] = (1 − c)·tap_old + c·tap_new`, with `c` going 0 → 1.
- If another change arrives during a crossfade, store it as "pending". When the running crossfade
  ends, start a new crossfade to the latest pending value. Intermediate values are dropped.
- When no crossfade is running, only one tap is read (no extra cost).
- The feedback path uses the crossfaded `d[n]`, so the repeats move with the output.
Source: crossfading between two read positions uses the linear ramp and the standard linear
crossfade formula [S1]; the scheme (two taps, pending target) is a design choice [S17].

A linear crossfade between two different signals can dip by up to 3 dB in the middle when the
signals are not correlated. For 50 ms this is not noticeable and keeps the sum exact for correlated
material. Source: design choice [S17].

### H5. Stereo

Each channel has its own delay line and runs H1 alone, with the same parameter values (no
ping-pong, no cross-feed). Source: design choice [S17].

### H6. Sleep and wake

When `mix` has settled at 0 the echo may be skipped. The check is made per sample, so the
decision does not depend on block size. Its buffer then goes stale. When `mix` is next given a
target above 0, zero the ring buffer (a fill, not an allocation) before processing, so that old
audio does not reappear.

After waking, the input written into the delay line fades in over 20 ms (linear ramp 0 → 1,
`gain-ramp.md` R1): `write = g_in·x[n] + fb·d[n]`. Without it, the audio already playing enters
the cleared buffer part-way through a cycle, and the first repeat starts with a hard edge (an
audible click `D` samples after the mix is raised). Once settled, `g_in = 1` exactly.
Source: design choice [S17]; `tests/chain.rs` checks for the click.

## Test expectations

- Integer delay 10 at `Fs = 48000`: impulse in → impulse out at sample 10 exactly, gain 1.
- Fractional delay 10.5 on a 1 kHz sine: output is the sine shifted by 10.5 samples, amplitude
  within 0.01 dB (Lagrange flatness at low frequency), phase error < 0.001 rad.
- Weights for `d = 1.5`: `h = (−1/16, 9/16, 9/16, −1/16)`, sum 1.
- Echo with `D = 100`, `fb = 0.5`, `mix = 1.0`, impulse in: outputs `1.0` at n=100, `0.5` at
  n=200, `0.25` at n=300, 0 elsewhere (within 1e-6).
- `mix = 0`: output equals input bit-exactly.
- Echo time change 200 ms → 600 ms during a steady tone: no sample with a step larger than the
  tone's own largest step + 0.01; completes in 50 ms.
- `fb` set to 0.999 or 1.5 by the caller: the engine uses 0.95; output stays bounded.
