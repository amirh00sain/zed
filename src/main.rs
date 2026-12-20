// zed - local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback.
//
//   zed                 open the window (Home / Log / About)
//   zed -p 9090 -s ...  run headless from the terminal (see `zed --help`)
//
// Build-time version: the release workflow sets ZED_VERSION; otherwise Cargo's version is used.

mod app;
mod ca;
mod cli;
mod config;
mod engine;
mod help;
mod sysproxy;
mod trust;
mod update;

pub const VERSION: &str = match option_env!("ZED_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

fn main() {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("crypto provider");
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        if let Err(e) = app::run_gui() {
            eprintln!("zed: {e}");
            std::process::exit(1);
        }
    } else {
        cli::run(args);
    }
}
