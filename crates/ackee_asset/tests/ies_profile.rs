//! The villa's downlight: a profile in the repository, read by the parser that will read it
//! at load time.

#[test]
fn the_villa_downlight_parses_and_peaks_off_its_axis() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/villa_assets/downlight.ies");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let profile = ackee_asset::ies::parse_ies(&text).unwrap_or_else(|e| panic!("{e}"));
    let peak = profile.peak_angle().to_degrees();
    assert!(
        (peak - 28.0).abs() < 6.0,
        "the ring peaks near 28 degrees, not {peak}"
    );
    let on_axis = profile.sample(0.0, 0.0);
    let on_ring = profile.sample(28f32.to_radians(), 0.0);
    assert!(
        on_ring > on_axis * 3.0,
        "and the core is dark: {on_axis} against {on_ring}"
    );
}
