//! Checks that an OGG Vorbis encode of a loop decodes, through the engine's own decoder (kira),
//! to the same length as its source WAV, lined up with it and with a seam as continuous as the
//! source's.
//!
//! ```text
//! cargo run -p ackee_audio --release --example ogg_loop_check -- <wav dir> <ogg dir> [name ...]
//! ```
//!
//! Every `<name>.ogg` in the OGG directory (or only the names given) is compared with
//! `<name>.wav` in the WAV directory. Per file it prints the frames of each, the best lag in
//! frames (0 when the codec added no priming), the signal-to-noise ratio of the encode, and the
//! step across the loop point (last frame to first) against the largest step inside the file;
//! exits non-zero when a length differs, the lag is not 0, the SNR is under 15 dB or the loop
//! point is a bigger step than the source's own bigger steps allow.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kira::sound::static_sound::StaticSoundData;

fn decode(path: &Path) -> Vec<f32> {
    let data =
        StaticSoundData::from_file(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    data.frames.iter().map(|f| f.left).collect()
}

/// The largest absolute difference between neighbouring samples.
fn max_step(x: &[f32]) -> f32 {
    x.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

/// The SNR in dB of `b` against `a` when `b` is shifted by `lag` frames.
fn snr(a: &[f32], b: &[f32], lag: i64) -> f64 {
    let (mut sig, mut err) = (0.0f64, 0.0f64);
    for (i, &s) in a.iter().enumerate() {
        let j = i as i64 + lag;
        if j < 0 || j as usize >= b.len() {
            continue;
        }
        let d = f64::from(s) - f64::from(b[j as usize]);
        sig += f64::from(s) * f64::from(s);
        err += d * d;
    }
    10.0 * (sig / err.max(1e-30)).log10()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [wav_dir, ogg_dir, names @ ..] = args.as_slice() else {
        eprintln!("usage: ogg_loop_check <wav dir> <ogg dir> [name ...]");
        return ExitCode::from(2);
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(ogg_dir)
        .expect("the OGG directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "ogg"))
        .filter(|p| {
            names.is_empty()
                || names
                    .iter()
                    .any(|n| p.file_stem().is_some_and(|s| s == n.as_str()))
        })
        .collect();
    files.sort();
    println!(
        "{:<38} {:>9} {:>9} {:>4} {:>7} {:>10} {:>10}",
        "track", "wav", "ogg", "lag", "snr dB", "seam step", "max step"
    );
    let mut bad = 0;
    for ogg_path in &files {
        let name = ogg_path.file_stem().unwrap().to_string_lossy().into_owned();
        let wav = decode(&Path::new(wav_dir).join(format!("{name}.wav")));
        let ogg = decode(ogg_path);
        // The best lag in a small window: 0 when the encode is aligned.
        let (lag, best) = (-2048i64..=2048)
            .map(|l| (l, snr(&wav[..wav.len().min(96_000)], &ogg, l)))
            .fold((0, f64::MIN), |a, b| if b.1 > a.1 { b } else { a });
        let snr_db = snr(&wav, &ogg, 0);
        let seam = if ogg.len() > 1 {
            (ogg[0] - ogg[ogg.len() - 1]).abs()
        } else {
            0.0
        };
        let step = max_step(&ogg);
        let wav_seam = (wav[0] - wav[wav.len() - 1]).abs();
        let mut problems = Vec::new();
        if wav.len() != ogg.len() {
            problems.push(format!("length {} != {}", ogg.len(), wav.len()));
        }
        if lag != 0 {
            problems.push(format!("lag {lag} (snr {best:.1})"));
        }
        if snr_db < 15.0 {
            problems.push(format!("snr {snr_db:.1}"));
        }
        // A seam is continuous when it is no bigger a step than the music makes anywhere else
        // (the WAV's own seam is the reference: the encode may add what the codec's noise adds).
        if seam > step.max(wav_seam) {
            problems.push(format!("seam step {seam:.4} > max step {step:.4}"));
        }
        println!(
            "{name:<38} {:>9} {:>9} {lag:>4} {snr_db:>7.1} {seam:>10.5} {step:>10.5}{}",
            wav.len(),
            ogg.len(),
            if problems.is_empty() {
                String::new()
            } else {
                format!("   PROBLEM {}", problems.join("; "))
            }
        );
        bad += usize::from(!problems.is_empty());
    }
    println!("{} files, {bad} with problems", files.len());
    if bad == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
