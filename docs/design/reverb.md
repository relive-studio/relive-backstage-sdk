# cue reverb

Source IDs such as `[S10]` refer to [sources.md](sources.md). Rule IDs such as the ones below are
cited in the code next to the lines that follow them.

## Purpose

A stereo room reverb with one user control, `reverb_mix` (0..1). The design is the
Schroeder-type reverberator as extended by Moorer (low-pass filtering inside the comb feedback
loops), with the tuning published in Jezar's public-domain Freeverb [S8], [S9], [S10].
Julius O. Smith's *Physical Audio Signal Processing* describes the structure and its numbers
publicly [S5].

## Structure

```
                      ┌─► 8 parallel damped combs (left lengths)  ─► sum ─► 4 series allpasses ─► wetL
in = (L + R) · G_in ──┤
                      └─► 8 parallel damped combs (right lengths) ─► sum ─► 4 series allpasses ─► wetR
```
Both banks are fed the same mono sum. The left and right lengths differ slightly (the
"stereo spread"), so the two outputs are decorrelated and sound wide.
Source: parallel combs then series allpasses [S8]; low-pass in the comb loop [S9]; the mono
input, the two banks and the spread [S10], [S5].

## Rules

### V1. Delay lengths (at 44.1 kHz)

| Element | Left lengths (samples) | Right lengths |
|---|---|---|
| Combs (8) | 1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617 | left + 23 each |
| Allpasses (4, in this series order) | 556, 441, 341, 225 | left + 23 each |

At another sample rate `Fs`, every length is scaled by `Fs / 44100` and rounded to the nearest
integer, at least 1. A right-channel length is scaled as a whole: `round((L + 23) · Fs/44100)`, not
`round(L·r) + round(23·r)`. The lengths are mutually incommensurate, so the
comb resonances do not line up.
Source: Freeverb tuning [S10], [S5]; scaling with the sample rate keeps the same times in
milliseconds (standard formula: samples = seconds · Fs) [S1].

### V2. Input gain

`G_in = 0.015`. The input to both banks is `(x_L + x_R) · G_in`. For a mono cue, `x_L = x_R` (the
cue is processed as dual mono, see `effects-chain.md` C8).
Source: Freeverb's fixed input gain [S10].

### V3. Damped comb (one per length)

State: a ring buffer of the comb's length `M`, index `k`, and one low-pass memory `z`.
Per sample with input `u`:
```
out   = buf[k]
z     = out · (1 − damp) + z · damp
buf[k]= u + z · feedback
k     = (k + 1) mod M
return out
```
The comb output is the sum of the 8 combs' `out` for that channel.
Source: feedback comb with a one-pole low-pass in the loop [S9], [S5]; exact update order [S10].

### V4. Allpass (Schroeder form, series)

State: a ring buffer of length `M`, index `k`. Coefficient `g = 0.5`. Per sample with input `u`:
```
b     = buf[k]
out   = b − u
buf[k]= u + b · g
k     = (k + 1) mod M
return out
```
Source: Freeverb's allpass update and `g = 0.5` [S10], [S5]; the Schroeder allpass section [S8].
Note: with `g = 0.5` and this form, the section is only approximately allpass. That is the
published Freeverb behaviour and is kept on purpose for its sound [S5].

### V5. Fixed room settings

There is one user control, so the room is fixed:
- Room size `r = 0.5` → `feedback = r · 0.28 + 0.7 = 0.84`.
- Damping `dmp = 0.5` → `damp = dmp · 0.4 = 0.2` (at 44.1 kHz; see V6).
- Width `= 1.0` → left wet out = left bank only, right wet out = right bank only (no cross mix).
Source: Freeverb's room-size scale 0.28 and offset 0.7, damping scale 0.4, and default room 0.5,
damping 0.5, width 1 [S10], [S5]; the fixed choice is a product decision [S17].

### V6. Damping at other sample rates

The loop low-pass `z = (1 − damp)·out + damp·z` has its pole at `damp`. To keep the same cutoff
frequency at rate `Fs` as at 44.1 kHz, use `damp_Fs = 0.2^(44100 / Fs)`.
Source: a one-pole low-pass with pole `p` has its cutoff linked to `p = exp(−2π·fc/Fs)`, so
keeping `fc` constant gives `p_Fs = p_44100^(44100/Fs)` (standard formula) [S4].

### V7. Output and mix

```
wetL = allpass chain output, left        (V4)
wetR = allpass chain output, right
yL   = (1 − m) · xL + m · wetL
yR   = (1 − m) · xR + m · wetR
```
`m` is `reverb_mix` clamped to `[0, 1]` and smoothed with a 20 ms linear ramp (`gain-ramp.md`).
At `m = 1` the wet level equals Freeverb's default wet level (default wet 1/3 times its wet scale 3 =
1.0). No further wet gain is applied.
Source: Freeverb's default wet level [S10]; dry/wet crossfade, standard formula [S1].

### V8. Denormals and non-finite values

The comb memory `z` and every buffer value decay towards zero forever after the input stops.
That is a classic source of denormal slowdowns. Rules:
- Run inside the flush-to-zero region of `effects-chain.md` C7.
- Also flush in software: after computing `z`, `if |z| < 1e-20 { z = 0 }`; before writing each
  comb or allpass buffer value, the same test. This covers the CPU modes C7 cannot set.
- If any state value is not finite, zero all reverb state for this cue.
Source: denormal handling in recursive audio code [S13]; Freeverb also flushes its comb and allpass
state explicitly [S10]; non-finite recovery is a design choice [S17].

### V9. Memory

All 32 buffers (16 per channel) are allocated together when the cue is prepared for a sample
rate, on a non-audio thread, sized from V1. At 44.1 kHz the left side holds 11 024 comb + 1 563
allpass samples and the right side 276 more: about 25 500 floats per cue. At 48 kHz this is about
27 700 floats (about 110 KB). The audio thread never allocates.
Source: realtime rules [S12]; sizes from V1 [S10].

### V10. Sleep and wake

When `m` has settled at 0, the reverb may be skipped. The check is made per sample, so the
decision does not depend on block size. When `m` is next given a target above 0, zero all buffers
and comb memories first (a fill, not an allocation). Then fade the reverb input (the `(L + R)·G_in`
sum) in over 20 ms with a linear ramp 0 → 1, for the same reason as `delay-echo.md` H6: a cleared
reverb fed audio part-way through a cycle would start its tail with a hard edge.
Source: design choice [S17].

## Test expectations

- `m = 0`: output equals input bit-exactly.
- Impulse in at 44.1 kHz, `m = 1`: the first non-zero wet sample appears after the shortest
  comb, at sample 1116 on the left and 1139 on the right. The allpasses add no delay to the first
  arrival, because each has a direct path (`out = b − u`, V4). Left and right differ. The output decays and is below −60 dB of its peak
  within 10 s.
- At 48 kHz the comb lengths are `round(L · 48000/44100)`, for example 1116 → 1215.
- 60 s of silence after a loud input: no denormal slowdown (checked through the exact-zero state,
  not by timing, which is too noisy for a unit test), and all state is exactly 0 once the software flush has taken effect.
- A full-scale white-noise input for 10 s at `m = 1` stays bounded (no growth) and finite.
