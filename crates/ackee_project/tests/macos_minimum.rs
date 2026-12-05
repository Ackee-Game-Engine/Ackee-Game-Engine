//! The oldest macOS Ackee supports is written in places a Rust constant cannot reach (cargo's
//! configuration, the C++ SDK's CMake file); they must all say the same.

use std::path::Path;

#[test]
fn every_mac_build_targets_the_same_minimum() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let minimum = ackee_project::MACOS_MINIMUM;
    let cargo = std::fs::read_to_string(root.join(".cargo/config.toml")).unwrap();
    assert!(
        cargo.contains(&format!("MACOSX_DEPLOYMENT_TARGET = \"{minimum}\"")),
        ".cargo/config.toml builds the engine for macOS {minimum}"
    );
    let cmake = std::fs::read_to_string(root.join("sdk/cpp/CMakeLists.txt")).unwrap();
    assert!(
        cmake.contains(&format!("set(CMAKE_OSX_DEPLOYMENT_TARGET \"{minimum}\"")),
        "the C++ SDK builds for macOS {minimum}"
    );
}
