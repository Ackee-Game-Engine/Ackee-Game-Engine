//! The checked-in C header must match what cbindgen generates from the Rust ABI.

use std::path::PathBuf;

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
    let generated = String::from_utf8(generated).unwrap();

    let header = crate_dir.join("../../sdk/cpp/include/ackee/ackee_api.h");
    if std::env::var_os("ACKEE_BLESS").is_some() {
        std::fs::write(&header, &generated).unwrap();
        return;
    }
    let checked_in = std::fs::read_to_string(&header)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        checked_in == generated,
        "{} is out of date; run `ACKEE_BLESS=1 cargo test -p ackee_script_api`",
        header.display()
    );
}
