//! The stock player: gameplay modules come from libraries (`--module` or `game.toml`).

fn main() -> std::process::ExitCode {
    ackee_player::main_with(&[])
}
