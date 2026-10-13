//! What a store puts on the player's command line: Steam starts a game with `-language <name>`
//! when the player picked a language for it, and a launcher may pass `--locale <tag>`. The
//! player lets both through to the string tables rather than refusing to start.
//!
//! `--build-features` makes the player print its features and exit once the line is parsed, so
//! nothing opens.

use std::process::Command;

fn player(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ackee_player"))
        .args(args)
        .output()
        .expect("the player runs")
}

#[test]
fn steams_language_and_a_locale_tag_are_accepted() {
    for args in [
        &["-language", "german", "--build-features"][..],
        &["--build-features", "--locale", "pt-BR"],
        &[
            "--locale",
            "fr",
            "-language",
            "schinese",
            "--build-features",
        ],
    ] {
        let output = player(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn a_language_steam_does_not_name_is_warned_about_not_refused() {
    let output = player(&["-language", "klingon", "--build-features"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("klingon"));
}

#[test]
fn the_language_needs_its_value() {
    let output = player(&["--build-features", "-language"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("-language needs a value"));
}
