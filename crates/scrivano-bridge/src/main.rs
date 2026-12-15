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
    // After a snap refresh this process still runs the old revision: leave so the
    // extension reconnects to the new one (see `superseded`).
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        if scrivano_bridge::superseded_now() {
            eprintln!("[scrivano-bridge] a newer revision is installed; exiting");
            std::process::exit(0);
        }
    });
    let stdin = std::io::stdin().lock();
    let stdout = std::io::stdout();
    // Logs go to stderr: Chrome forwards it to its own log, stdout is the protocol.
    if let Err(e) = scrivano_bridge::run(stdin, stdout, scrivano_bridge::Config::from_env()) {
        eprintln!("[scrivano-bridge] {e}");
        std::process::exit(1);
    }
}
