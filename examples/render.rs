// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 illyacordoba and Foneet
// Part of ReLIVE Backstage: https://github.com/relive-studio/relive-backstage-sdk
// See LICENSE and NOTICE.
//
// Licensed under the Apache License, Version 2.0 (the "License"); you may not use this file except
// in compliance with the License. You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software distributed under the License
// is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express
// or implied. See the License for the specific language governing permissions and limitations under
// the License.

//! Render a sound through the Backstage cue chain and write the result to a WAV file.
//!
//! ```sh
//! cargo run --release --example render                     # the Westminster chime
//! cargo run --release --example render -- in.wav           # your own sound
//! cargo run --release --example render -- in.wav --out out.wav --reverb 0.5 --fade-ms 2000
//! ```
//!
//! Run with `--help` for every option. The input may be a 16-bit, 24-bit or 32-bit integer WAV
//! or a 32-bit float WAV, mono or stereo, at any sample rate. The output is a stereo 32-bit
//! float WAV at the input's rate. Without a fade, a few seconds of tail are added so the echo and
//! reverb ring out; a fade silences everything, tails included, when the sound ends.

use std::error::Error;
use std::fs;

use relive_backstage::{CueEffects, CueParams, DenormalGuard, FadeCurve, Frame, GainPan};

/// Frames per processing block, like a typical audio callback.
const BLOCK: usize = 256;
/// Seconds of silence appended, when there is no fade, so the echo and reverb tails are heard.
const TAIL_SECONDS: f32 = 3.0;
/// Sample rate of the synthesised chime.
const DEMO_RATE: u32 = 48_000;

const HELP: &str = "\
Render a sound through ReLIVE Backstage and write a WAV file.

Usage: cargo run --release --example render -- [INPUT.wav] [options]

Without INPUT, the Westminster chime (Big Ben, the Japanese school chime) is used.

Options:
  --out FILE           output file (default: backstage-render.wav)
  --low DB             low shelf gain, -18..18 (default 0)
  --mid DB             mid peak gain, -18..18 (default 0)
  --high DB            high shelf gain, -18..18 (default 0)
  --echo-ms MS         echo time, 1..2000 (default 375)
  --echo-feedback X    echo feedback, 0..0.95 (default 0.35)
  --echo-mix X         echo dry/wet, 0..1 (default 0.25)
  --reverb X           reverb dry/wet, 0..1 (default 0.3)
  --volume DB          cue volume in dB (default 0)
  --pan X              pan, -1 (left) .. 1 (right) (default 0)
  --fade-ms MS         fade everything out over the last MS of the sound, tails included
                       (default 0: no fade, the tails ring out)
  -h, --help           show this help";

/// Settings from the command line.
struct Options {
    input: Option<String>,
    output: String,
    params: CueParams,
    volume_db: f32,
    pan: f32,
    fade_ms: f32,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(options) = parse_args(std::env::args().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };

    let (sample_rate, mut frames) = match &options.input {
        Some(path) => read_wav(&fs::read(path).map_err(|e| format!("{path}: {e}"))?)?,
        None => (DEMO_RATE, westminster_chime(DEMO_RATE)),
    };
    let sound_len = frames.len();
    if options.fade_ms == 0.0 {
        frames.resize(
            sound_len + (TAIL_SECONDS * sample_rate as f32) as usize,
            [0.0; 2],
        );
    }

    let rate = sample_rate as f32;
    let mut effects = CueEffects::new(rate, &options.params);
    let volume = relive_backstage::db_to_gain(options.volume_db);
    let mut gain_pan = GainPan::new(rate, volume, options.pan);

    // The fade ends exactly where the sound ends; it may start inside any block. Gain and fade
    // come after the effects, so the fade silences the echo and reverb tails too.
    let fade_samples = (options.fade_ms * 0.001 * rate) as usize;
    let fade_start = (options.fade_ms > 0.0).then_some(sound_len.saturating_sub(fade_samples));

    let _denormals = DenormalGuard::new();
    let mut position = 0;
    for block in frames.chunks_mut(BLOCK) {
        let end = position + block.len();
        effects.process(block);
        match fade_start {
            // Split the block at the fade's first sample so it starts there exactly.
            Some(start) if (position..end).contains(&start) => {
                let (before, after) = block.split_at_mut(start - position);
                gain_pan.process(before);
                gain_pan.start_fade(0.0, options.fade_ms, FadeCurve::Decibel);
                gain_pan.process(after);
            }
            _ => gain_pan.process(block),
        }
        position = end;
    }

    let peak = frames
        .iter()
        .flatten()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    fs::write(&options.output, write_wav(sample_rate, &frames))?;

    println!(
        "Wrote {} ({:.1} s, {} Hz, peak {:.1} dBFS)",
        options.output,
        frames.len() as f32 / rate,
        sample_rate,
        relive_backstage::gain_to_db(peak)
    );
    Ok(())
}

/// Parse the command line. `Ok(None)` means help was asked for.
fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options = Options {
        input: None,
        output: "backstage-render.wav".to_string(),
        params: CueParams {
            echo_ms: 350.0,
            echo_feedback: 0.35,
            echo_mix: 0.25,
            reverb_mix: 0.3,
            ..CueParams::NEUTRAL
        },
        volume_db: 0.0,
        pan: 0.0,
        fade_ms: 0.0,
    };
    while let Some(arg) = args.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(None);
        }
        if !arg.starts_with("--") {
            options.input = Some(arg);
            continue;
        }
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        if arg == "--out" {
            options.output = value;
            continue;
        }
        let number: f32 = value
            .parse()
            .map_err(|_| format!("{arg}: '{value}' is not a number"))?;
        match arg.as_str() {
            "--low" => options.params.eq_low_db = number,
            "--mid" => options.params.eq_mid_db = number,
            "--high" => options.params.eq_high_db = number,
            "--echo-ms" => options.params.echo_ms = number,
            "--echo-feedback" => options.params.echo_feedback = number,
            "--echo-mix" => options.params.echo_mix = number,
            "--reverb" => options.params.reverb_mix = number,
            "--volume" => options.volume_db = number,
            "--pan" => options.pan = number,
            "--fade-ms" => options.fade_ms = number.max(0.0),
            _ => return Err(format!("unknown option {arg} (try --help)")),
        }
    }
    Ok(Some(options))
}

/// The Westminster Quarters (1793, public domain): the hour chime of Big Ben, also the school
/// chime heard across Japan. Four phrases on four bells in E major, struck one beat apart, each
/// bell left to ring under the next ones.
fn westminster_chime(sample_rate: u32) -> Vec<Frame> {
    const GS4: f32 = 415.30;
    const FS4: f32 = 369.99;
    const E4: f32 = 329.63;
    const B3: f32 = 246.94;
    const PHRASES: [[f32; 4]; 4] = [
        [E4, GS4, FS4, B3],
        [E4, FS4, GS4, E4],
        [GS4, E4, FS4, B3],
        [B3, FS4, GS4, E4],
    ];
    const BEAT_SECONDS: f32 = 0.7;
    const RING_SECONDS: f32 = 3.0;
    // A bell's partials: (frequency ratio, level, decay per second). The hum, prime, minor-third
    // tierce, quint and nominal give the bell its colour; the higher ones die away first.
    const PARTIALS: [(f32, f32, f32); 7] = [
        (0.5, 0.35, 0.6),
        (1.0, 1.0, 1.0),
        (1.2, 0.45, 1.6),
        (1.5, 0.25, 2.0),
        (2.0, 0.35, 2.5),
        (2.66, 0.15, 3.5),
        (3.0, 0.1, 4.5),
    ];

    let rate = sample_rate as f32;
    let beat = (BEAT_SECONDS * rate) as usize;
    let ring = (RING_SECONDS * rate) as usize;
    // Each phrase is four strikes and a one-beat rest.
    let strikes: Vec<(usize, f32)> = PHRASES
        .iter()
        .enumerate()
        .flat_map(|(phrase, notes)| {
            notes
                .iter()
                .enumerate()
                .map(move |(note, &freq)| ((phrase * 5 + note) * beat, freq))
        })
        .collect();
    let last_strike = strikes.last().map_or(0, |&(at, _)| at);
    let mut frames = vec![[0.0; 2]; last_strike + ring];
    for &(at, freq) in &strikes {
        for (n, frame) in frames[at..at + ring].iter_mut().enumerate() {
            let t = n as f32 / rate;
            let attack = (t / 0.002).min(1.0); // 2 ms, so the strike does not click
            let tone: f32 = PARTIALS
                .iter()
                .map(|&(ratio, level, decay)| {
                    level * (-decay * t).exp() * (std::f32::consts::TAU * freq * ratio * t).sin()
                })
                .sum();
            let sample = 0.12 * attack * tone;
            frame[0] += sample;
            frame[1] += sample;
        }
    }
    frames
}

/// Read a mono or stereo PCM (16, 24, 32-bit) or 32-bit float WAV file.
fn read_wav(bytes: &[u8]) -> Result<(u32, Vec<Frame>), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut format = None;
    let mut data = None;
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32_at(bytes, pos + 4) as usize;
        // Streamed recordings may claim more data than the file holds: read what is there.
        let body = &bytes[pos + 8..(pos + 8).saturating_add(size).min(bytes.len())];
        match id {
            b"fmt " if size >= 16 => format = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        pos = pos.saturating_add(8 + size + size % 2); // chunks are padded to an even length
    }
    let format = format.ok_or("the WAV file has no format chunk")?;
    let data = data.ok_or("the WAV file has no audio data")?;

    let mut tag = u16_at(format, 0);
    let channels = u16_at(format, 2) as usize;
    let sample_rate = u32_at(format, 4);
    let bits = u16_at(format, 14);
    if tag == 0xFFFE && format.len() >= 26 {
        tag = u16_at(format, 24); // WAVE_FORMAT_EXTENSIBLE: the real format is in the sub-format
    }
    if !(1..=2).contains(&channels) {
        return Err(format!(
            "{channels} channels: only mono and stereo are supported"
        ));
    }
    let decode: fn(&[u8]) -> f32 = match (tag, bits) {
        (1, 16) => |b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0,
        (1, 24) => |b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        (1, 32) => |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        (3, 32) => |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        _ => return Err(format!("unsupported WAV format {tag} with {bits} bits")),
    };
    let width = bits as usize / 8;
    let frames = data
        .chunks_exact(width * channels)
        .map(|frame| {
            let left = decode(&frame[..width]);
            let right = if channels == 2 {
                decode(&frame[width..])
            } else {
                left
            };
            [left, right]
        })
        .collect();
    Ok((sample_rate, frames))
}

/// Encode stereo frames as a 32-bit float WAV file.
fn write_wav(sample_rate: u32, frames: &[Frame]) -> Vec<u8> {
    let data_len = (frames.len() * 8) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&3_u16.to_le_bytes()); // IEEE float
    out.extend_from_slice(&2_u16.to_le_bytes()); // stereo
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 8).to_le_bytes()); // bytes per second
    out.extend_from_slice(&8_u16.to_le_bytes()); // bytes per frame
    out.extend_from_slice(&32_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in frames.iter().flatten() {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
