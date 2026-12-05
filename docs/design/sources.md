# Sources

Every rule in these design notes cites one or more of the IDs below. All are public: published
standards, papers, books, freely readable web texts, a public-domain program, or the project's own
design choices (S17). No other code base, its documentation or its naming was used.

| ID | Source | Used for | Used in |
|---|---|---|---|
| S1 | **Standard formulas.** Decibel definitions for field (amplitude) quantities `20·log10` and power quantities `10·log10`, as in IEC 60027-3 *Letter symbols to be used in electrical technology, Part 3: Logarithmic and related quantities, and their units*. Also elementary identities: change of logarithm base, laws of exponents, `sin²+cos²=1`, linear interpolation and crossfade `(1−m)a + m·b`, samples = seconds × Fs. | dB conversion, ramp closed forms, wet/dry mix, pan power, length scaling | all |
| S2 | **IEEE 754-2019**, *IEEE Standard for Floating-Point Arithmetic*. Binary32 format (24-bit significand), subnormal numbers, NaN and infinity semantics. | non-finite handling, precision choices, denormals | decibels, gain-ramp, effects-chain |
| S3 | **Robert Bristow-Johnson, *Audio EQ Cookbook*** ("Cookbook formulae for audio equalizer biquad filter coefficients"). First posted publicly on music-dsp; now published by the W3C Audio Working Group as a Group Note: https://www.w3.org/TR/audio-eq-cookbook/ | biquad formulas for low shelf, peaking EQ, high shelf; `A`, `w0`, `alpha`, shelf slope `S`, normalisation, difference equation | eq |
| S4 | **Julius O. Smith III, *Introduction to Digital Filters with Audio Applications***, W3K Publishing, 2007. Free online: https://ccrma.stanford.edu/~jos/filters/ | Direct Form I and other structures, stability, series filters commute, quantisation, one-pole low-pass pole/cutoff relation | eq, reverb |
| S5 | **Julius O. Smith III, *Physical Audio Signal Processing***, W3K Publishing, 2010. Free online: https://ccrma.stanford.edu/~jos/pasp/ — in particular the sections on delay lines, delay-line interpolation (linear, Lagrange, allpass), feedback comb filters, Schroeder reverberators and Freeverb (https://ccrma.stanford.edu/~jos/pasp/Freeverb.html). | delay line, fractional delay, comb filter stability and gain, Freeverb structure and numbers | delay-echo, reverb |
| S6 | **T. I. Laakso, V. Välimäki, M. Karjalainen, U. K. Laine, "Splitting the Unit Delay: Tools for Fractional Delay Filter Design,"** *IEEE Signal Processing Magazine*, vol. 13, no. 1, pp. 30–60, Jan. 1996. | Lagrange fractional-delay FIR, comparison with linear and allpass | delay-echo |
| S7 | **J. Dattorro, "Effect Design, Part 2: Delay-Line Modulation and Chorus,"** *J. Audio Eng. Soc.*, vol. 45, no. 10, pp. 764–788, Oct. 1997. | interpolation choice for time-varying delays (allpass transients) | delay-echo |
| S8 | **M. R. Schroeder, "Natural Sounding Artificial Reverberation,"** *J. Audio Eng. Soc.*, vol. 10, no. 3, pp. 219–223, July 1962. | parallel comb + series allpass reverberator | reverb |
| S9 | **J. A. Moorer, "About This Reverberation Business,"** *Computer Music Journal*, vol. 3, no. 2, pp. 13–28, 1979. | low-pass filter inside the comb feedback loop (damping) | reverb |
| S10 | **Freeverb**, by Jezar at Dreampoint, 2000. Released into the public domain by its author. Its structure and tuning numbers are also described in S5 (Freeverb section). | comb/allpass lengths, stereo spread 23, allpass coefficient 0.5, input gain 0.015, room-size scale 0.28 / offset 0.7, damping scale 0.4, default wet level, update order, state flushing | reverb, effects-chain |
| S11 | **W3C, *Web Audio API*** (W3C Recommendation, 2021; dated snapshot of 5 August 2021): https://www.w3.org/TR/2021/REC-webaudio-20210805/ (the undated https://www.w3.org/TR/webaudio/ now serves the later Web Audio API 1.1 Working Draft, which has the same formulas) — the AudioParam automation formulas (`linearRampToValueAtTime`, `exponentialRampToValueAtTime`) and the StereoPannerNode algorithm. Only the published formulas are used. | linear and exponential ramp formulas, non-zero end values for exponential ramps, stereo pan law | gain-ramp, effects-chain |
| S12 | **Ross Bencina, "Real-time audio programming 101: time waits for nothing,"** 2011: https://www.rossbencina.com/code/real-time-audio-programming-101-time-waits-for-nothing | no allocation, no locks, no blocking I/O, priority inversion, lock-free queues on the audio thread | delay-echo, reverb, effects-chain |
| S13 | **Laurent de Soras, "Denormal numbers in floating point signal processing applications,"** 2005: http://ldesoras.free.fr/doc/articles/denormal-en.pdf | denormal slowdowns in recursive filters; flushing techniques | eq, delay-echo, reverb, effects-chain |
| S14 | **Intel® 64 and IA-32 Architectures Software Developer's Manual**, Vol. 1, section "MXCSR Control and Status Register" (FTZ bit 15, DAZ bit 6): https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html | hardware flush-to-zero on x86 / x86-64 | effects-chain |
| S15 | **Arm® Architecture Reference Manual for A-profile architecture** (DDI 0487), register FPCR, field FZ (bit 24): https://developer.arm.com/documentation/ddi0487/latest | hardware flush-to-zero on AArch64 | effects-chain |
| S16 | **J. Laroche, "On the Stability of Time-Varying Recursive Filters,"** *J. Audio Eng. Soc.*, vol. 55, no. 6, pp. 460–471, June 2007. | why coefficient changes must be gradual; ramped EQ gain | gain-ramp, eq |
| S17 | **Project design choices.** Backstage was written for the cues of ReLIVE Stage, a live soundboard. The cue fields `eq_low_db`, `eq_mid_db`, `eq_high_db` (−18..+18 dB), `echo_ms`, `echo_feedback` (0..<1), `echo_mix` (0..1), `reverb_mix` (0..1); gain that changes every sample rather than once per block; targets Windows 7+ and Linux. Every choice marked [S17] (floors, ramp times, band frequencies, caps, chain order, sleep/wake) was made for these needs and is open to change. | product mapping and all marked design choices | all |
| S18 | **U. Zölzer (ed.), *DAFX: Digital Audio Effects***, 2nd ed., Wiley, 2011. | feedback delay / echo as a delay-based effect | delay-echo |
| S19 | **Lagrange interpolation polynomial** (standard numerical-analysis formula `h_k(d) = Π_{j≠k}(d−j)/(k−j)`), as applied to fractional delay in S5 and S6. | the four Lagrange weights | delay-echo |

## Licence notes

- S3's coefficient formulas, S8/S9's structures and the IEEE/IEC definitions are mathematical
  methods and facts. The design notes restate them in their own words.
- S10 is public domain. Its numbers may be used freely.
- S11 is used only for its published formulas, restated in the design notes. No text or code is copied.
- Nothing in these notes is copied text. Code written from them can carry any licence;
  Backstage is Apache-2.0.
