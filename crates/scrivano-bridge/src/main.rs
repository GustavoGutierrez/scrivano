//! Native messaging host of Scrivano (see the library documentation).
//!
//! Chrome starts it with the extension origin as the first argument; the manifest's
//! `allowed_origins` already limits which extension may do so.

fn main() {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let stdin = std::io::stdin().lock();
    let stdout = std::io::stdout();
    // Logs go to stderr: Chrome forwards it to its own log, stdout is the protocol.
    if let Err(e) = scrivano_bridge::run(stdin, stdout, scrivano_bridge::Config::from_env()) {
        eprintln!("[scrivano-bridge] {e}");
        std::process::exit(1);
    }
}
