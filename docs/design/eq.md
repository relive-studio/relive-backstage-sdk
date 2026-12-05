# three-band cue EQ

Source IDs such as `[S3]` refer to [sources.md](sources.md). Rule IDs such as the ones below are
cited in the code next to the lines that follow them.

## Purpose

Each cue has a three-band EQ: a low shelf, a mid peak and a high shelf, each with a gain of
−18..+18 dB set from the cue fields `eq_low_db`, `eq_mid_db` and `eq_high_db`. The three
filters are second-order IIR sections ("biquads") designed with Robert Bristow-Johnson's Audio
EQ Cookbook formulas [S3].

## Band layout

| Band | Cookbook type | Centre / corner `f0` | Shape | Cue field |
|---|---|---|---|---|
| Low | low shelf | 100 Hz | shelf slope `S = 1` | `eq_low_db` |
| Mid | peaking EQ | 1000 Hz | `Q = 1/√2 ≈ 0.7071` (about 1.9 octaves) | `eq_mid_db` |
| High | high shelf | 8000 Hz | shelf slope `S = 1` | `eq_high_db` |

The frequencies and shapes are fixed. The user sets only the gains.
Source: product choice for a simple "bass / mid / treble" cue EQ [S17]; `S = 1` is the steepest
shelf slope that stays monotonic, as the cookbook says [S3].

## Rules

### E1. Gain range

Each band gain is clamped to `[-18.0, +18.0]` dB. A non-finite value is treated as 0 dB.
Source: the cue EQ range of ReLIVE Stage [S17].

### E2. Intermediate variables (all three bands)

```
A     = 10^(gain_dB / 40)          (square root of the linear gain)
w0    = 2·π·f0 / Fs
cosw  = cos(w0)
sinw  = sin(w0)
```
Peaking band: `alpha = sinw / (2·Q)`.
Shelf bands: `alpha = (sinw / 2) · sqrt( (A + 1/A) · (1/S − 1) + 2 )`. With `S = 1` this
reduces to `alpha = sinw / sqrt(2)`, which is independent of `A`.
Source: [S3].

### E3. Coefficients

Peaking EQ:
```
b0 = 1 + alpha·A      b1 = −2·cosw      b2 = 1 − alpha·A
a0 = 1 + alpha/A      a1 = −2·cosw      a2 = 1 − alpha/A
```
Low shelf (write `sA = sqrt(A)`):
```
b0 =    A·( (A+1) − (A−1)·cosw + 2·sA·alpha )
b1 =  2·A·( (A−1) − (A+1)·cosw )
b2 =    A·( (A+1) − (A−1)·cosw − 2·sA·alpha )
a0 =        (A+1) + (A−1)·cosw + 2·sA·alpha
a1 =   −2·( (A−1) + (A+1)·cosw )
a2 =        (A+1) + (A−1)·cosw − 2·sA·alpha
```
High shelf:
```
b0 =    A·( (A+1) + (A−1)·cosw + 2·sA·alpha )
b1 = −2·A·( (A−1) + (A+1)·cosw )
b2 =    A·( (A+1) + (A−1)·cosw − 2·sA·alpha )
a0 =        (A+1) − (A−1)·cosw + 2·sA·alpha
a1 =    2·( (A−1) − (A+1)·cosw )
a2 =        (A+1) − (A−1)·cosw − 2·sA·alpha
```
Normalise: divide `b0, b1, b2, a1, a2` by `a0` and store those five values.
Source: [S3].

### E4. Difference equation and structure

Each band computes, per channel:
```
y[n] = b0·x[n] + b1·x[n−1] + b2·x[n−2] − a1·y[n−1] − a2·y[n−2]
```
using normalised coefficients, in **Direct Form I** (state: the last two inputs and the last two
outputs). Direct Form I is chosen because its state holds real signal values: when coefficients
change, the state stays meaningful and cannot overflow inside the filter, which suits filters
whose gain is being moved.
Source: difference equation [S3]; filter structures and their behaviour [S4].

### E5. Precision

Coefficients and state are `f64`. Audio in and out is `f32`. The 100 Hz shelf at 48 kHz and above
has poles very close to the unit circle. In `f32` the coefficient rounding moves the response
and the recursion adds audible noise at low frequencies. `f64` makes both negligible at small CPU
cost (six multiplies per sample per band).
Source: coefficient quantisation and round-off noise in recursive filters [S4]; the type choice is
a design choice [S17].

### E6. Sample-rate preparation

`w0`, `cosw` and `sinw` (and so the shelf `alpha`) depend only on `f0` and `Fs`. Compute them when the
cue is prepared for a sample rate, never per sample. If `f0 ≥ 0.45·Fs` (possible only for the
8 kHz band at sample rates below 17.8 kHz), clamp `f0` to `0.45·Fs`.
Source: `w0` must stay below π (Nyquist) [S3]; the 0.45 margin is a design choice [S17].

### E7. Changing gain while playing

1. Smooth each band's **dB value** with a linear ramp of 50 ms (`gain-ramp.md` R1, R8). A ramp that
   is linear in dB gives equal loudness steps.
2. While a band's ramp is running, recompute that band's coefficients every
   `EQ_UPDATE_INTERVAL = 16` samples from the current ramped dB. Only `A`, `sqrt(A)` and the
   coefficients change; the trig values from E6 are reused. Cost: one `exp` and one `sqrt` per
   band per 16 samples.
3. When the ramp settles, compute the coefficients once more from the exact target, and stop
   updating.
4. Never swap coefficients on a non-audio thread while the audio thread reads them. The UI
   sends only the target dB (as an atomic value, see `effects-chain.md` C10). The audio
   thread computes every coefficient itself.

Why: a sudden coefficient jump in a recursive filter can cause a transient and, in theory,
instability while it changes. Slow, small coefficient changes keep the time-varying filter well
behaved. Within the RBJ family every fixed coefficient set for `A > 0` is stable.
Source: stability of time-varying recursive filters [S16]; filter stability conditions [S4];
the update interval and ramp time are design choices [S17].

### E8. Bypass when flat

With `A = 1` (0 dB) every band's coefficients reduce to `b = a`, so the filter passes the signal
unchanged. When all three bands have settled at exactly 0 dB, the EQ may be skipped
("bypassed") to save CPU, under these rules:
- While bypassed, keep writing the last two input samples into **both** the `x` and `y`
  history of every band, so that the history matches what an identity filter would hold.
- Leaving bypass (any band gets a non-zero target) then needs no reset and causes no click.
- Enter bypass only when, in every band and channel, the output history also matches the input
  history: `|x1 − y1| ≤ 1e-9` and `|x2 − y2| ≤ 1e-9`. Right after a ramp back to 0 dB, the filter
  still carries the decaying transient of its earlier shape. With `b = a` the gap `e = y − x` follows
  `e[n] = −a1·e[n−1] − a2·e[n−2]` and dies out. Cutting it off early would be a small step, and the
  output would then depend on where block boundaries fall.
- Order the difference equation as `b0·x + (b1·x1 − a1·y1) + (b2·x2 − a2·y2)`. With `b = a` and
  matching history, each bracket is then exactly 0 and the output is bit-exact.
Source: identity at 0 dB follows from E3 [S3]; the transient follows from the difference
equation [S4]; history handling and the 1e-9 threshold are design choices [S17].

### E9. Stereo

Left and right channels have separate state but share coefficients. Order per channel:
low shelf → mid peak → high shelf. The order does not change the result of linear
time-invariant filters in exact arithmetic. It is fixed for reproducible tests.
Source: series connection of LTI filters commutes [S4]; order fixed by design [S17].

### E10. Reset and denormals

- Cue start (or a reset after a seek while muted): all histories set to 0.
- Flush any history value with `|v| < 1e-20` to 0 once per block (see `effects-chain.md`
  C7). If a history value is ever not finite, reset that band's history to 0.
Source: denormal handling [S13]; non-finite recovery is a design choice [S17].

## Test expectations

At `Fs = 48000`, in `f64`, measured from the coefficients (evaluate `|H(e^{jw})|`):

- Each band at 0 dB: `b0=1, b1=a1, b2=a2` (normalised), output equals input bit-exactly in
  `f64`.
- Low shelf +12 dB: gain at DC = `+12.0 dB ± 0.01`; gain at 10 kHz within `0.1 dB` of 0.
- High shelf −18 dB: gain at Nyquist = `−18.0 dB ± 0.01`; gain at 100 Hz within `0.1 dB` of 0.
- Peak +6 dB: gain at exactly 1000 Hz = `+6.0 dB ± 0.01`.
- Shelf mid-point: low shelf at `f0` = half the dB gain (`±0.05 dB`) (cookbook definition of the
  shelf `f0` [S3]).
- Moving a band from −18 to +18 dB over 50 ms with a full-scale 100 Hz sine in: no sample-to-sample
  jump larger than a small bound above the sine's own largest step (no clicks). No non-finite
  output.
