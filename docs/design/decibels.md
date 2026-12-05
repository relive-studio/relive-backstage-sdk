# decibels

Source IDs such as `[S1]` refer to [sources.md](sources.md). Rule IDs such as the ones below are
cited in the code next to the lines that follow them.

## Purpose

Every level in Backstage is stored and smoothed as a linear amplitude factor ("gain") but shown to
the user and stored in cues in decibels. This note defines the conversion both ways and the
"silence floor": the level below which a gain is treated as exactly zero.

## Rules

### D1. Amplitude decibels

The decibel value of an amplitude (field) ratio `g` is `dB = 20 · log10(g)`.
The gain for a decibel value is `g = 10^(dB / 20)`.
Source: standard formula for field quantities [S1].

Do not use `10 · log10` here. That form is for power quantities (energy, RMS²). Backstage
has no power quantities in its parameter path. Source: [S1].

### D2. Silence floor

- `SILENCE_DB = -100.0` dB. The matching gain is `SILENCE_GAIN = 10^(-100/20) = 1e-5`.
- `db_to_gain(dB)`: returns `0.0` when `dB <= SILENCE_DB`; otherwise `10^(dB/20)`.
- `gain_to_db(g)`: uses `|g|`. Returns `SILENCE_DB` when `|g| <= SILENCE_GAIN`; otherwise
  `20 · log10(|g|)`.

Why: `log10(0)` is −∞, and float formatting, comparisons and ramps cannot handle that safely.
A −100 dB amplitude is below the noise floor of 16-bit audio (about −96 dBFS for a full-scale
sine, from 6.02 dB per bit), so treating it as silent cannot be heard.
Source: design choice [S17]; the dB-per-bit figure is the standard formula
`20·log10(2) ≈ 6.0206 dB` per bit [S1].

### D3. Non-finite inputs

- `db_to_gain(NaN)` → `0.0`. `db_to_gain(+∞)` → caller's clamp applies (see D4). `db_to_gain(−∞)` → `0.0`.
- `gain_to_db(NaN)` → `SILENCE_DB`. `gain_to_db(±∞)` → `+∞` is never produced to the UI;
  callers clamp to their range.

Source: IEEE 754 defines NaN and infinity and says comparisons with NaN are false, so the
`<=` tests in D2 must be written to fail safe (check `is_nan` first) [S2]. The mapping itself is a
design choice [S17].

### D4. Range clamping belongs to the caller

The conversion functions do not clamp large values. Each parameter clamps its own dB range
(for example the EQ clamps to −18..+18 dB in `eq.md`, and cue volume uses the app's range).
Source: design choice [S17].

### D5. Precision and fast form

- Compute in `f32` for per-block parameter work. `f64` is allowed but not required.
- Equivalent forms that avoid `powf`/`log10`:
  `10^(dB/20) = exp(dB · K1)` with `K1 = ln(10)/20 = 0.115129254649702…`;
  `20·log10(g) = ln(g) · K2` with `K2 = 20/ln(10) = 8.685889638065035…`.
- Never call these once per sample on the audio thread when a ramp can do the same job
  (see `gain-ramp.md`). They are cheap enough once per block or once per retarget.

Source: change-of-base identity, standard formula [S1].

### D6. Decibels relative to full scale

Inside the engine, 0 dB means gain 1.0 (unity). Sample value ±1.0 is full scale (0 dBFS). No other
reference level is used. Source: standard convention [S1], design choice [S17].

## Test expectations

| Input | Expected |
|---|---|
| `db_to_gain(0)` | `1.0` exactly |
| `db_to_gain(-6.0206)` | `0.5 ± 1e-5` |
| `db_to_gain(20)` | `10.0 ± 1e-4` |
| `db_to_gain(-100)` and `db_to_gain(-120)` | `0.0` |
| `gain_to_db(1.0)` | `0.0` |
| `gain_to_db(0.0)`, `gain_to_db(1e-6)`, `gain_to_db(NaN)` | `-100.0` |
| `gain_to_db(-0.5)` | `-6.0206 ± 1e-4` |
| round trip `gain_to_db(db_to_gain(x))` for x in −99..+24 step 0.1 | `x ± 1e-3` |
