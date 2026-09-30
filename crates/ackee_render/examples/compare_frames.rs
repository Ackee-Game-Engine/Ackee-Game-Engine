//! Compares two directories of screenshots and run reports, as `scripts/ci-local.sh d3d12` does
//! between a D3D12 parity run and the Vulkan one (Phase 28a), and between two D3D12 runs.
//!
//! ```text
//! cargo run -p ackee_render --example compare_frames -- <dir a> <dir b>
//!     [--identical]          every PNG byte for byte the same (a backend against itself)
//!     [--min-ssim 0.97]      otherwise, each PNG's SSIM at least this (default 0.97)
//!     [--max-mean-error 3]   and its mean error at most this many 8-bit levels (default 3)
//! ```
//!
//! Two backends are two shader compilers and two drivers, so their frames are compared within a
//! tolerance — the mean SSIM over 8×8 luminance windows the villa's tiers are held to, and the
//! mean absolute error `tests/meshlets_d3d12.rs` uses — never byte for byte. The run reports
//! (`*.json`) hold what the game computed, which no backend should change, so they are always
//! compared byte for byte. A file in one directory and not the other is a failure; a sample
//! that did not run on one backend should say so, not vanish.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ackee_render::testing::{mean_error, ssim};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut dirs = Vec::new();
    let mut identical = false;
    let mut min_ssim = 0.97;
    let mut max_error = 3.0;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--identical" => identical = true,
            "--min-ssim" => match iter.next().and_then(|v| v.parse().ok()) {
                Some(value) => min_ssim = value,
                None => return usage("--min-ssim needs a number"),
            },
            "--max-mean-error" => match iter.next().and_then(|v| v.parse().ok()) {
                Some(value) => max_error = value,
                None => return usage("--max-mean-error needs a number"),
            },
            other => dirs.push(PathBuf::from(other)),
        }
    }
    let [a, b] = dirs.as_slice() else {
        return usage("two directories");
    };
    let names = |dir: &Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.ends_with(".png") || name.ends_with(".json"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };
    let (in_a, in_b) = (names(a), names(b));
    let mut failed = false;
    for name in in_a.iter().filter(|name| !in_b.contains(name)) {
        println!("FAIL  {name}: only in {}", a.display());
        failed = true;
    }
    for name in in_b.iter().filter(|name| !in_a.contains(name)) {
        println!("FAIL  {name}: only in {}", b.display());
        failed = true;
    }
    let (mut worst_ssim, mut worst_error) = (1.0f64, 0.0f64);
    for name in in_a.iter().filter(|name| in_b.contains(name)) {
        let (pa, pb) = (a.join(name), b.join(name));
        let (bytes_a, bytes_b) = match (std::fs::read(&pa), std::fs::read(&pb)) {
            (Ok(x), Ok(y)) => (x, y),
            _ => {
                println!("FAIL  {name}: unreadable");
                failed = true;
                continue;
            }
        };
        if name.ends_with(".json") || identical {
            let same = bytes_a == bytes_b;
            println!(
                "{}  {name}: {}",
                if same { "ok  " } else { "FAIL" },
                if same { "identical" } else { "differs" }
            );
            failed |= !same;
            continue;
        }
        let (image_a, image_b) = match (ackee_asset::load_image(&pa), ackee_asset::load_image(&pb))
        {
            (Ok(x), Ok(y)) => (x, y),
            (Err(error), _) | (_, Err(error)) => {
                println!("FAIL  {name}: {error}");
                failed = true;
                continue;
            }
        };
        if (image_a.width, image_a.height) != (image_b.width, image_b.height) {
            println!("FAIL  {name}: the frames are different sizes");
            failed = true;
            continue;
        }
        let similarity = ssim(&image_a, &image_b);
        let error = mean_error(&image_a, &image_b);
        worst_ssim = worst_ssim.min(similarity);
        worst_error = worst_error.max(error);
        let ok = similarity >= min_ssim && error <= max_error;
        println!(
            "{}  {name}: SSIM {similarity:.4}, mean error {error:.3} levels{}",
            if ok { "ok  " } else { "FAIL" },
            if bytes_a == bytes_b {
                " (identical)"
            } else {
                ""
            }
        );
        failed |= !ok;
    }
    if !identical {
        println!(
            "worst SSIM {worst_ssim:.4} (at least {min_ssim}), worst mean error {worst_error:.3} \
             (at most {max_error})"
        );
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn usage(why: &str) -> ExitCode {
    eprintln!(
        "{why}\nusage: compare_frames <dir a> <dir b> [--identical] [--min-ssim S] \
         [--max-mean-error E]"
    );
    ExitCode::from(2)
}
