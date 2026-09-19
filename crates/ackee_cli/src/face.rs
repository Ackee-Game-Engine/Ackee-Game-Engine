//! `ackee facecap` and `ackee lipsync`: the two ways a face gets a performance without an
//! artist keying one.
//!
//! **facecap** converts a capture CSV -- Live Link Face's, `tools/face_capture/face_capture.py`'s from
//! MediaPipe, or anything else with ARKit column names -- into a `*.facecap.ron`.
//!
//! **lipsync** turns speech into mouth shapes with [Rhubarb Lip Sync][rhubarb], which is MIT
//! licensed and **not bundled and not downloaded**: the phase's rule is that everything is
//! free, not that everything is ours to redistribute. The command looks for the executable
//! where `--rhubarb` says, then in `RHUBARB`, then on `PATH`, and says where to get it when it
//! finds none. `--cues` reads a TSV somebody else produced instead, which needs no executable
//! at all and is what the tests use.
//!
//! [rhubarb]: https://github.com/DanielSWolf/rhubarb-lip-sync

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_anim::face::{
    FACECAP_SUFFIX, FacePerformance, MouthCue, parse_rhubarb, visemes_to_performance,
};
use ackee_engine::asset::face::ARKIT_SHAPES;

/// Where to get Rhubarb, which is what an error about it has to say.
const RHUBARB_HELP: &str = "Rhubarb Lip Sync (MIT licence) is not bundled with Ackee. Install it \
     from github.com/DanielSWolf/rhubarb-lip-sync and put it on PATH, or pass --rhubarb <path>, \
     or set RHUBARB. Without it, `--cues <file.tsv>` converts cues somebody else produced.";

/// The default cross-fade into a mouth shape, seconds. Rhubarb's cues are instants; a shape
/// that arrives over sixty milliseconds reads as speech, and one that arrives at once pops.
pub const DEFAULT_BLEND: f32 = 0.06;

/// `ackee facecap <capture.csv> [--rate N] [--out file.facecap.ron]`
pub fn cmd_facecap(args: &[String], usage: &str) -> Result<(), String> {
    let parsed = super::parse(args, &[], &["--rate", "--out"])?;
    let [input] = parsed.positional.as_slice() else {
        return Err(format!("`ackee facecap` needs one capture CSV\n\n{usage}"));
    };
    let input = PathBuf::from(input);
    let rate = match parsed.value("--rate") {
        Some(text) => Some(
            text.parse::<f32>()
                .map_err(|_| format!("--rate takes a number of frames per second, not `{text}`"))?,
        ),
        None => None,
    };
    let text = std::fs::read_to_string(&input)
        .map_err(|e| format!("cannot read `{}`: {e}", input.display()))?;
    let performance = FacePerformance::from_csv(&text, rate)
        .map_err(|e| format!("`{}`: {e}", input.display()))?;
    let out = output_path(parsed.value("--out"), &input);
    write_performance(&performance, &out)?;
    report(&performance, &out);
    Ok(())
}

/// `ackee lipsync <audio.wav> [--rhubarb <path>] [--cues <file.tsv>] [--blend 0.06]
/// [--out file.facecap.ron]`
pub fn cmd_lipsync(args: &[String], usage: &str) -> Result<(), String> {
    let parsed = super::parse(args, &[], &["--rhubarb", "--cues", "--blend", "--out"])?;
    let [input] = parsed.positional.as_slice() else {
        return Err(format!("`ackee lipsync` needs one WAV file\n\n{usage}"));
    };
    let input = PathBuf::from(input);
    let blend = match parsed.value("--blend") {
        Some(text) => text
            .parse::<f32>()
            .map_err(|_| format!("--blend takes seconds, not `{text}`"))?,
        None => DEFAULT_BLEND,
    };
    let cues = match parsed.value("--cues") {
        Some(file) => {
            let path = PathBuf::from(file);
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
            parse_rhubarb(&text).map_err(|e| format!("`{}`: {e}", path.display()))?
        }
        None => run_rhubarb(parsed.value("--rhubarb").map(Path::new), &input)?,
    };
    if cues.is_empty() {
        return Err("no mouth cues: nothing to convert".into());
    }
    // The WAV header says how long the recording is; a cue file on its own says only when the
    // last shape started, which is the best that can be done without the audio.
    let duration = wav_duration(&input)
        .unwrap_or_else(|| cues.last().map_or(0.0, |cue| cue.start))
        .max(cues.last().map_or(0.0, |cue| cue.start));
    let performance = visemes_to_performance(&cues, duration, blend);
    let out = output_path(parsed.value("--out"), &input);
    write_performance(&performance, &out)?;
    println!("{} mouth cue(s) over {duration:.2}s", cues.len());
    report(&performance, &out);
    Ok(())
}

/// Runs `rhubarb -f tsv -q <wav>` and parses what it printed.
fn run_rhubarb(given: Option<&Path>, wav: &Path) -> Result<Vec<MouthCue>, String> {
    let executable = find_rhubarb(given)?;
    let output = Command::new(&executable)
        .arg("-f")
        .arg("tsv")
        .arg("-q")
        .arg(wav)
        .output()
        .map_err(|e| {
            format!(
                "cannot run `{}`: {e}\n\n{RHUBARB_HELP}",
                executable.display()
            )
        })?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`{}` failed: {}",
            executable.display(),
            message.trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_rhubarb(&text).map_err(|e| {
        format!(
            "`{}` printed something unexpected: {e}",
            executable.display()
        )
    })
}

/// Where Rhubarb is: `--rhubarb`, then `RHUBARB`, then `PATH`.
fn find_rhubarb(given: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = given {
        if path.is_file() {
            return Ok(path.to_owned());
        }
        return Err(format!(
            "no Rhubarb at `{}`\n\n{RHUBARB_HELP}",
            path.display()
        ));
    }
    if let Some(from_env) = std::env::var_os("RHUBARB") {
        let path = PathBuf::from(from_env);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "RHUBARB names `{}`, which is not a file\n\n{RHUBARB_HELP}",
            path.display()
        ));
    }
    // Left to the operating system to find on PATH; a name that is not there fails when it is
    // run, with the same help.
    let name = if cfg!(windows) {
        "rhubarb.exe"
    } else {
        "rhubarb"
    };
    match Command::new(name).arg("--version").output() {
        Ok(_) => Ok(PathBuf::from(name)),
        Err(_) => Err(format!("no `rhubarb` on PATH\n\n{RHUBARB_HELP}")),
    }
}

/// How long a RIFF/WAVE recording is, from its header alone: the `fmt ` chunk's byte rate and
/// the `data` chunk's length. `None` for anything that is not a WAV, which falls back to the
/// last cue.
pub fn wav_duration(path: &Path) -> Option<f32> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let u32_at = |at: usize| -> Option<u32> {
        let slice = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let mut at = 12;
    let mut byte_rate = 0u32;
    while at + 8 <= bytes.len() {
        let id = bytes.get(at..at + 4)?;
        let size = u32_at(at + 4)? as usize;
        match id {
            // Inside `fmt `: format, channels, sample rate, then the byte rate, which is the
            // one number that turns a length in bytes into a length in seconds whatever the
            // sample size is.
            b"fmt " => byte_rate = u32_at(at + 16)?,
            b"data" if byte_rate > 0 => {
                let length = size.min(bytes.len().saturating_sub(at + 8));
                return Some(length as f32 / byte_rate as f32);
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        at += 8 + size + (size % 2);
    }
    None
}

/// `--out`, else the input with its suffix replaced.
fn output_path(given: Option<&str>, input: &Path) -> PathBuf {
    match given {
        Some(path) => PathBuf::from(path),
        None => {
            let stem = input.file_stem().unwrap_or_default().to_string_lossy();
            input
                .parent()
                .unwrap_or(Path::new("."))
                .join(format!("{stem}{FACECAP_SUFFIX}"))
        }
    }
}

fn write_performance(performance: &FacePerformance, out: &Path) -> Result<(), String> {
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    }
    std::fs::write(out, performance.to_ron())
        .map_err(|e| format!("cannot write `{}`: {e}", out.display()))
}

/// What the command says it did: how much face there is, and which of it moves.
fn report(performance: &FacePerformance, out: &Path) {
    let moving: Vec<&str> = ARKIT_SHAPES
        .iter()
        .enumerate()
        .filter(|(shape, _)| {
            performance
                .frames
                .iter()
                .any(|frame| frame.weights[*shape] > 0.0)
        })
        .map(|(_, name)| *name)
        .collect();
    let rotated = performance.frames.iter().any(|frame| {
        !frame.head.abs_diff_eq(glam_identity(), 1e-4)
            || !frame.left_eye.abs_diff_eq(glam_identity(), 1e-4)
            || !frame.right_eye.abs_diff_eq(glam_identity(), 1e-4)
    });
    println!(
        "{} frames at {} fps ({:.2}s)",
        performance.frames.len(),
        performance.rate,
        performance.duration()
    );
    println!(
        "{} of the 52 ARKit shapes move: {}",
        moving.len(),
        if moving.is_empty() {
            "none".to_owned()
        } else {
            moving.join(", ")
        }
    );
    println!(
        "head and eye rotation: {}",
        if rotated { "present" } else { "none" }
    );
    println!("wrote {}", out.display());
}

/// The identity rotation, without the CLI taking a dependency on glam for one constant.
fn glam_identity() -> ackee_engine::core::math::Quat {
    ackee_engine::core::math::Quat::IDENTITY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_header_says_how_long_the_recording_is() {
        let dir = std::env::temp_dir().join("ackee-cli-wav");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.wav");
        // 4000 frames of 16-bit mono at 8 kHz: half a second.
        std::fs::write(&path, wav_bytes(8000, 2, 4000)).unwrap();
        let duration = wav_duration(&path).expect("a WAV");
        assert!((duration - 0.5).abs() < 1e-3, "{duration}");
        std::fs::write(&path, b"not a wav at all").unwrap();
        assert_eq!(wav_duration(&path), None);
    }

    /// A minimal 16-bit mono RIFF/WAVE of `samples` frames at `rate`.
    fn wav_bytes(rate: u32, block_align: u32, samples: u32) -> Vec<u8> {
        let byte_rate = rate * block_align;
        let data_len = samples * block_align;
        let mut out = Vec::new();
        out.extend(b"RIFF");
        out.extend((36 + data_len).to_le_bytes());
        out.extend(b"WAVE");
        out.extend(b"fmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend(byte_rate.to_le_bytes());
        out.extend((block_align as u16).to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend(data_len.to_le_bytes());
        out.extend(std::iter::repeat_n(0u8, data_len as usize));
        out
    }
}
