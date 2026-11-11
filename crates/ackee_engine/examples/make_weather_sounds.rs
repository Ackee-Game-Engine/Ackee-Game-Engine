//! Renders the weather's sleet, hail, dust and ash beds (Phase 53c) from their synth graphs
//! into `content/weather/sounds/*.wav`.
//!
//!     cargo run -p ackee_engine --example make_weather_sounds
//!
//! The same bytes every run; `tests/weather_sounds.rs` checks the committed files are them.

fn main() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    if let Err(error) = ackee_engine::weather_sounds::write_beds(&root) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    for (name, _) in ackee_engine::weather_sounds::BEDS {
        println!("wrote {}", ackee_engine::weather_sounds::bed_path(name));
    }
}
