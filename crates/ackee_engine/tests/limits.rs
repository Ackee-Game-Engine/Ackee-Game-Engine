//! The book's Limits page is generated from the engine's constants, so it cannot state a limit
//! the engine does not enforce; and the rows the import report links to are rows of it.

use ackee_engine::limits::{self, Value};

/// Line endings differ between a checkout on Windows and one elsewhere, so the comparison is
/// about the text, not the bytes.
fn lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim_end).collect()
}

#[test]
fn the_books_limits_page_is_what_the_table_would_write() {
    let path = limits::book_page_path();
    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", path.display()));
    assert_eq!(
        lines(&on_disk),
        lines(&limits::book_page()),
        "`{}` is out of date: run `cargo run -p ackee_engine --example limits_reference`",
        path.display()
    );
}

/// The rows Phase 25 moved are the constants they say, on the tier they say it for.
#[test]
fn the_table_is_the_constants() {
    use ackee_engine::asset::animation::{
        JOINT_BUDGET, MAX_INFLUENCES, MAX_INFLUENCES_DOWNLEVEL, MAX_JOINTS, MAX_JOINTS_DOWNLEVEL,
    };
    let count = |value: usize| Value::Count(value as u64);
    assert_eq!(limits::limit("joints").full, count(MAX_JOINTS));
    assert_eq!(limits::limit("joints").full, Value::Count(65_536));
    assert_eq!(
        limits::limit("joints-per-draw").downlevel,
        count(MAX_JOINTS_DOWNLEVEL)
    );
    assert_eq!(limits::limit("joint-budget").full, count(JOINT_BUDGET));
    assert_eq!(limits::limit("influences").full, count(MAX_INFLUENCES));
    assert_eq!(
        limits::limit("influences").downlevel,
        count(MAX_INFLUENCES_DOWNLEVEL)
    );
    assert_eq!(
        limits::limit("decals").full,
        count(ackee_engine::render::decals::MAX_DECALS)
    );
    assert_eq!(
        limits::limit("fog-volumes").full,
        count(ackee_engine::render::fog::MAX_FOG_VOLUMES)
    );
    assert_eq!(
        limits::limit("reflection-probes").full,
        count(ackee_engine::render::MAX_REFLECTION_PROBES)
    );
    assert_eq!(
        limits::limit("photometric-profiles").full,
        count(ackee_engine::render::MAX_PHOTOMETRIC_PROFILES)
    );
    assert!(matches!(
        limits::limit("ray-instances").full,
        Value::Device(_)
    ));
    assert!(matches!(
        limits::limit("bindless-textures").full,
        Value::Device(_)
    ));
}

/// Every link a warning makes lands on a row the page has.
#[test]
fn the_import_reports_links_land_on_rows() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
    use ackee_engine::import_report::ImportReport;
    let model = test_human(TestHumanOptions {
        joints: 1500,
        segments: 3,
        helper_harness: true,
        influences: 12,
    });
    let report = ImportReport::of_model(std::path::Path::new("big.glb"), None, &model);
    let page = limits::book_page();
    assert_eq!(
        report.limits,
        ["joint-budget", "influences", "joints-per-draw"],
        "{:?}",
        report.warnings
    );
    for id in &report.limits {
        assert!(page.contains(&format!("<a id=\"{id}\"></a>")), "{id}");
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains(&limits::link(id))),
            "a warning links {id}"
        );
    }
}
