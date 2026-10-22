//! The checked-in C header for editor extensions must match what cbindgen generates from the
//! Rust ABI (Phase 47e).

use std::path::PathBuf;

/// Line endings depend on the checkout (Windows runners convert text files to CRLF, and
/// cbindgen copies the config's multi-line header comment verbatim), so compare without them.
fn normalize(text: &str) -> String {
    text.replace('\r', "")
}

#[test]
fn c_header_is_up_to_date() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let config =
        cbindgen::Config::from_file(crate_dir.join("cbindgen.toml")).expect("valid cbindgen.toml");
    let bindings = cbindgen::Builder::new()
        .with_crate(&crate_dir)
        .with_config(config)
        .generate()
        .expect("cbindgen generates the header");
    let mut generated = Vec::new();
    bindings.write(&mut generated);
    let generated = normalize(&String::from_utf8(generated).unwrap());

    let header = crate_dir.join("../../sdk/cpp/include/ackee/editor_api.h");
    if std::env::var_os("ACKEE_BLESS").is_some() {
        std::fs::write(&header, &generated).unwrap();
        return;
    }
    let checked_in = normalize(&std::fs::read_to_string(&header).unwrap_or_default());
    if checked_in != generated {
        let first_difference = checked_in
            .lines()
            .zip(generated.lines())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(i, (a, b))| format!("line {}:\n  checked in: {a:?}\n  generated:  {b:?}", i + 1))
            .unwrap_or_else(|| "one file is a prefix of the other".into());
        panic!(
            "{} is out of date ({first_difference}); run `ACKEE_BLESS=1 cargo test -p ackee_editor_api`",
            header.display()
        );
    }
}
