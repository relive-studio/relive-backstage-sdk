# per-cue effects chain and realtime rules

Source IDs such as `[S12]` refer to [sources.md](sources.md). Rule IDs such as the ones below are
cited in the code next to the lines that follow them.

## Purpose

How the parts in `decibels.md`, `gain-ramp.md`, `eq.md`, `delay-echo.md` and `reverb.md` fit
together for one playing cue. How a cue's settings map to them. And the rules every
part must follow on the audio thread.

## Chain

```
decoded cue audio (mono or stereo, at device Fs)
   │  C8: mono → dual mono
   ▼
EQ  (low shelf → mid peak → high shelf)         eq.md
   ▼
Echo (feedback delay, dry/wet)                   delay-echo.md
   ▼
Reverb (Freeverb-style, dry/wet)                 reverb.md
   ▼
Cue gain = volume × fade (per-sample ramp)       gain-ramp.md
   ▼
Pan (per-sample ramp, C9)
   ▼
add into the output mix bus
```

### C1. Order

1. **EQ first**, so the echoes and the reverb hear the tone the operator set, the same as an
   insert EQ on a mixing-desk channel.
2. **Echo before reverb**, so the echoes sit inside the room rather than the room being repeated.
3. **Gain and fades after the effects**, so a fade-out also fades the echo and reverb tails, and the
   cue is truly silent when its fade ends and the cue stops. A live operator expects "faded out"
   to mean silent at once.
4. **Pan last**, so the stereo image of the reverb moves together with the cue.
Source: product decisions [S17].

### C2. Field mapping

| Cue field | Engine parameter | Clamp | Neutral value | Smoothing | Rules |
|---|---|---|---|---|---|
| `eq_low_db` | low shelf gain, 100 Hz, S=1 | −18..+18 dB | 0 | linear in dB, 50 ms | `eq.md` E1–E7 |
| `eq_mid_db` | peak gain, 1 kHz, Q=0.7071 | −18..+18 dB | 0 | linear in dB, 50 ms | `eq.md` |
| `eq_high_db` | high shelf gain, 8 kHz, S=1 | −18..+18 dB | 0 | linear in dB, 50 ms | `eq.md` |
| `echo_ms` | echo delay time | 1..2000 ms | (any; inactive at mix 0) | two-tap crossfade, 50 ms | `delay-echo.md` H4 |
| `echo_feedback` | echo loop gain | 0..0.95 | 0 | linear, 20 ms | `delay-echo.md` H2 |
| `echo_mix` | echo dry/wet | 0..1 | 0 | linear, 20 ms | `delay-echo.md` H1 |
| `reverb_mix` | reverb dry/wet | 0..1 | 0 | linear, 20 ms | `reverb.md` V7 |
| (existing) cue volume | cue gain | app range | 0 dB | multiplicative, 20 ms | `gain-ramp.md` |
| (existing) fades | cue gain envelope | — | — | per-sample, sample-exact start | `gain-ramp.md` R9 |
| (existing) pan | pan position | −1..+1 | 0 | linear, 20 ms | C9 |

- A non-finite field value is replaced by the neutral value.
- A cue with every effect field at its neutral value costs only the gain and pan stage. EQ, echo and
  reverb are bypassed once settled (`eq.md` E8, `delay-echo.md` H6, `reverb.md` V10).
- `echo_ms` is limited to 2000 ms. A host that needs longer echoes can raise `MAX_DELAY_S`, which
  only changes the buffer size allocated at preparation.
Source: the field names and the ±18 dB / 0..<1 / 0..1 ranges come from ReLIVE Stage's cue
settings [S17]; the clamps follow the cited rules in each note.

### C3. Wet/dry law

Echo and reverb both use the linear crossfade `y = (1 − m)·dry + m·wet`. At `m = 0` the effect is
exactly transparent. At `m = 1` only the wet signal is heard.
Source: standard formula [S1]; the choice of crossfade over "dry always at unity" is a product
decision [S17].

## Realtime rules (audio thread)

The audio callback must finish every block within its deadline, whatever else the computer is
doing. These rules apply to every Backstage function that runs on it.

### C4. No allocation, no freeing

No heap allocation and no heap freeing on the audio thread: no growing vectors, no new boxed
values, no string formatting, no cloning of heap-owning values. Every buffer (delay lines, reverb
buffers, scratch blocks) is made when the cue is prepared, on a non-audio thread, at its maximum
size for the device sample rate. When a cue ends, its objects are handed back to a non-audio thread
to be freed.
Source: [S12].

### C5. No locks, no blocking

No mutexes, no read/write locks, no waiting on condition variables, no file or network I/O, no
logging to files or consoles, no sleeping, and no system calls that may block, on the audio thread.
A lock held by a lower-priority thread can make the audio thread wait for as long as the scheduler
likes (priority inversion).
Source: [S12].

### C6. Parameter passing

- Each cue parameter in C2 is passed from the UI thread to the audio thread as a single 32-bit
  value in an atomic (the `f32` bit pattern stored in an atomic `u32`), with relaxed ordering.
  The audio thread reads each one once per block and retargets its ramp if the value changed.
- Commands that carry more than one value (start cue, stop cue, start fade with length and curve)
  go through a single-producer single-consumer lock-free queue of fixed capacity, made in advance.
  If the queue is full the UI side retries later. The audio side never waits.
- The audio thread never reads a value that another thread can change half-way (no shared
  coefficient arrays, see `eq.md` E7).
Source: lock-free communication with the audio thread [S12]; the per-field atomic scheme is a
design choice [S17].

### C7. Denormals

Very small floating-point numbers (subnormals, below about 1.2e-38 in `f32`) can make some CPUs
run many times slower. Recursive DSP (biquads, comb filters, feedback delays) produces them while
its output decays towards silence.

1. **Hardware flush, per callback.** At the start of each audio callback, save the floating-point
   control register, enable flush-to-zero and denormals-are-zero, and restore the saved value
   at the end of the callback:
   - x86 / x86-64 (SSE): MXCSR bit 15 (FTZ) and bit 6 (DAZ). Set DAZ only if the CPU supports it.
     Writing an unsupported MXCSR bit raises a general-protection fault, and some early SSE2 CPUs
     lack DAZ. Read MXCSR_MASK from the FXSAVE image (bytes 28..31; a value of 0 means the default
     mask 0xFFBF, which excludes DAZ) and set bit 6 only if the mask has it. Check once and cache
     the result.
   - AArch64: FPCR bit 24 (FZ).
   - 32-bit x86 builds must use SSE2 for floating point. x87 instructions do not follow MXCSR.
   Rust's `_mm_setcsr` intrinsic is deprecated, so Backstage uses inline assembly, covered by a
   test.
2. **Software flush as a backstop.** Every recursive state value is flushed: `if |v| < 1e-20 { v = 0 }`
   at the points named in `eq.md` E10, `delay-echo.md` H3 and `reverb.md` V8. This works on any CPU
   and in builds where step 1 is not available.
Source: subnormal numbers [S2]; their cost in audio code and the flushing techniques [S13];
MXCSR bits [S14]; FPCR.FZ [S15]; the 1e-20 threshold (−400 dB, far below audibility and far above
the `f32` subnormal range) is a design choice [S17].

### C8. Channels and stereo

- Backstage processes every cue as two channels. A mono cue is copied to both channels before the
  EQ ("dual mono"). This costs a little CPU but keeps one code path, and the reverb needs a stereo
  output anyway.
- EQ and echo: independent state per channel, shared parameters (`eq.md` E9,
  `delay-echo.md` H5).
- Reverb: mono-sum input, decorrelated stereo output (`reverb.md`).
- Buffers are processed per block in non-interleaved form (one contiguous slice per channel) inside
  the chain. Interleaving happens only at the device boundary.
Source: design choices [S17]; the reverb input/output layout [S10].

### C9. Pan law

Pan position `p` in [−1, +1], ramped per sample (linear, 20 ms). For the two-channel cue signal
`(L, R)`:
```
if p ≤ 0:  x = p + 1;   gL = cos(x·π/2);  gR = sin(x·π/2)
           outL = L + R·gL;   outR = R·gR
if p > 0:  x = p;       gL = cos(x·π/2);  gR = sin(x·π/2)
           outL = L·gL;       outR = R + L·gR
```
At `p = 0` this passes `(L, R)` unchanged. At the extremes it folds one channel fully into the other.
The channel being moved across is split between the outputs with equal power (`gL² + gR² = 1`).
The other channel passes unchanged. So a mono cue (dual mono) at centre plays at full level in both
outputs, with no −3 dB centre dip. That is the expected behaviour for a balance-style control on
material that is stereo after the reverb. Computing `cos`/`sin` per sample is needed only
while the pan ramp is moving. Once it has settled, use constant gains for the block (`gain-ramp.md`
R5).
Source: the stereo panner algorithm of the W3C Web Audio API [S11]; the equal-power law from
`sin² + cos² = 1` (standard formula) [S1].

### C10. Block size independence

Every effect must give the same output (within floating-point rounding from different update
points) for any host block size from 1 to 8192 frames, including sizes that are not powers of two.
Ramps run per sample (`gain-ramp.md`), the EQ updates coefficients on a 16-sample clock that runs
across block boundaries (it does not restart at each block), and the echo crossfade counts in
samples.
Source: design choice: the output must not depend on how the host splits audio into blocks [S17].

### C11. Order of work per block

1. Read the atomics (C6) and retarget ramps. Wake any sleeping effect whose mix target rose above 0
   (zero its state).
2. For each sample: EQ → echo → reverb → gain → pan, using per-sample ramp values. Settled
   parameters may use per-block constant fast paths. Effects that are bypassed or asleep are
   skipped.
3. Software denormal flush points (C7.2) and non-finite checks.
4. Add into the mix bus.
An implementation may process each stage over the whole block in turn (stage-major) instead of
sample-major, as long as each stage reads its own per-sample ramp values. The output is the same.
Source: design choice [S17].

### C12. Sample-rate change

When the device sample rate changes, every playing cue is re-prepared on a non-audio thread: new
buffers sized for the new rate (`delay-echo.md` L1, `reverb.md` V1/V9), new trig values
(`eq.md` E6), new damping (`reverb.md` V6). The new set is then swapped in through the command
queue (C6), and the old set is freed off the audio thread (C4).
Source: realtime rules [S12]; design choice [S17].

## Test expectations

- All effect fields neutral: chain output equals `input × gain` with pan applied, bit-exact for
  gain 1 and pan 0.
- Same input, same parameter automation, block sizes 64 / 256 / 441 / 4096: outputs match within
  1e-6 (C10).
- A test allocator that panics on any allocation, installed only around the audio processing call,
  stays silent for 10 s of processing with every parameter moving (C4).
- After a loud input followed by 60 s of silence with every effect at maximum, all state is exactly 0
  (C7). Exception: the echo time is 20 ms. At 0.95 feedback a tail needs about
  `ln(1e-20)/ln(0.95) ≈ 900` round trips to drop below the flush threshold: 18 s at 20 ms, but
  about 30 minutes at 2 s. A maximum-length echo therefore cannot be silent within 60 s, and that is
  correct behaviour. Hardware flush-to-zero is checked separately: under the guard, a product that
  would be subnormal is exactly 0, and the previous mode is restored when the guard ends. Timing is
  not checked, because it is too noisy for a unit test.
- Echo or reverb mix raised from 0 while a tone plays: no click when the first repeat or tail
  arrives (`delay-echo.md` H6, `reverb.md` V10).
- A fade-out of 2 s on a cue with reverb mix 1: output is exactly 0 from the end of the fade (C1).
