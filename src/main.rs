// zed - local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback.
//
//   zed                 open the window (Tunnel / Connection / Log / Help / About)
//   zed -p 9090 -s ...  run headless from the terminal (see `zed --help`)
//
// The proxy itself lives in the zed_core library (src/lib.rs), which the Android app shares.

mod cli;
mod gui;
mod help;
mod session;
mod update;

// Re-exported here so the modules above keep using `crate::engine`, `crate::VERSION`, ...
use zed_core::{VERSION, ca, config, engine, sysproxy, trust};

fn main() {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("crypto provider");
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        gui::run();
    } else {
        cli::run(args);
    }
}
