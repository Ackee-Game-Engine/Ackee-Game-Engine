//! The `ackee` command-line tool.

fn main() {
    let command = std::env::args().nth(1);
    match command.as_deref() {
        Some("--version") | Some("-V") => println!("ackee {}", env!("CARGO_PKG_VERSION")),
        _ => {
            println!("ackee {}", env!("CARGO_PKG_VERSION"));
            println!("usage: ackee <new|build|run|cook|package>  (commands arrive in Phase 2)");
        }
    }
}
