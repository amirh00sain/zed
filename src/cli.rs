use std::net::IpAddr;
use std::sync::Arc;

use tokio::sync::watch;

use crate::ca;
use crate::config::{self, Settings};
use crate::engine::{self, Log};
use crate::{VERSION, sysproxy, trust};

const HELP: &str = "\
zed - local HTTP/HTTPS proxy with DoH resolution and an SNI-shielding fallback

USAGE:
    zed                  open the window (Home / Log / About)
    zed [OPTIONS]        run without a window, in this terminal

OPTIONS:
    -p, --port <PORT>    Port the proxy listens on. [default: saved value, 8080]
    -b, --bind <ADDR>    Address to listen on: 127.0.0.1 (this machine only) or
                         0.0.0.0 (your whole network). [default: 127.0.0.1]
    -s, --sni <HOST>     Fallback SNI, used when the real SNI is blocked. The HTTP
                         Host header still selects the site. [default: google.com]
        --system-proxy   Also set the system proxy while running (Windows, GNOME, KDE).
    --install-ca         Install zed's CA into the system now and exit.
    --uninstall-ca       Remove zed's CA from the system and exit.
    --no-install-ca      Do not touch the system trust store on this run.
    -h, --help           Show this help and exit.
    -V, --version        Show the version and exit.

Values can be given as `--port 9000` or `--port=9000`.

EXAMPLES:
    zed
    zed -p 9090 -s www.google.com
    zed --uninstall-ca

CERTIFICATE:
    On first run zed creates a local CA and installs it in the system trust store
    (Linux: sudo or pkexec; Windows: current user, Windows asks to confirm).
    Linux:   ~/.config/zed/ca.crt.pem  (private key ca.key.pem, mode 600)
    Windows: %APPDATA%\\zed\\ca.crt.pem
    Anyone with ca.key.pem can forge certificates your system trusts. Keep it private,
    and run --uninstall-ca when you stop using zed.
";

enum CaMode {
    Auto,
    Skip,
    Install,
    Uninstall,
}

fn bail(msg: String) -> ! {
    eprintln!("zed: {msg}\nTry 'zed --help' for usage.");
    std::process::exit(2);
}

fn stdout_log() -> Log {
    Arc::new(|m: String| println!("{m}"))
}

pub fn run(args: Vec<String>) {
    let mut s: Settings = config::load();
    let mut ca_mode = CaMode::Auto;
    let mut ca_flags = 0;
    let mut set_proxy = false;

    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        match key.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return;
            }
            "-V" | "--version" => {
                println!("zed {VERSION}");
                return;
            }
            "--install-ca" | "--uninstall-ca" | "--no-install-ca" => {
                if inline.is_some() {
                    bail(format!("option {key} takes no value"));
                }
                ca_flags += 1;
                ca_mode = match key.as_str() {
                    "--install-ca" => CaMode::Install,
                    "--uninstall-ca" => CaMode::Uninstall,
                    _ => CaMode::Skip,
                };
            }
            "--system-proxy" => set_proxy = true,
            "-p" | "--port" | "-b" | "--bind" | "-s" | "--sni" => {
                let val = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .unwrap_or_else(|| bail(format!("option {key} needs a value"))),
                };
                match key.as_str() {
                    "-p" | "--port" => {
                        s.port = config::validate_port(&val).unwrap_or_else(|e| bail(e))
                    }
                    "-b" | "--bind" => {
                        s.bind = val
                            .parse::<IpAddr>()
                            .unwrap_or_else(|_| bail(format!("invalid bind address: {val}")))
                    }
                    _ => s.sni = config::validate_sni(&val).unwrap_or_else(|e| bail(e)),
                }
            }
            _ => bail(format!("unknown option: {arg}")),
        }
    }
    if ca_flags > 1 {
        bail("use only one of --install-ca, --uninstall-ca, --no-install-ca".into());
    }

    let log = stdout_log();

    if let CaMode::Uninstall = ca_mode {
        let (_, path) = ca::load_ca().unwrap_or_else(|e| bail(e));
        trust::uninstall(&log);
        trust::forget_marker(&path);
        println!("(CA files in {} were kept)", config::config_dir().display());
        return;
    }

    let (issuer, ca_path) = ca::load_ca().unwrap_or_else(|e| bail(e));
    match ca_mode {
        CaMode::Install => {
            let ok = trust::ensure_installed(&ca_path, true, &log);
            std::process::exit(if ok { 0 } else { 1 });
        }
        CaMode::Auto => {
            trust::ensure_installed(&ca_path, false, &log);
        }
        CaMode::Skip | CaMode::Uninstall => {}
    }

    let listener = engine::bind(&s).unwrap_or_else(|e| bail(e));
    if set_proxy {
        match sysproxy::enable(s.port) {
            Ok(()) => log(format!("system proxy set to 127.0.0.1:{}", s.port)),
            Err(e) => log(format!("system proxy: {e}")),
        }
    }
    log(format!(
        "listening on {}:{}, fallback SNI {}",
        s.bind, s.port, s.sni
    ));
    log(format!("CA certificate: {}", ca_path.display()));
    if !s.bind.is_loopback() {
        eprintln!(
            "WARNING: listening on {} - other machines on your network can use this proxy.",
            s.bind
        );
    }

    let rt = tokio::runtime::Runtime::new().unwrap_or_else(|e| bail(e.to_string()));
    let result = rt.block_on(async {
        let (tx, rx) = watch::channel(false);
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            let _ = tx.send(true);
        });
        engine::serve(listener, s.sni.clone(), issuer, log.clone(), rx).await
    });
    if set_proxy {
        sysproxy::disable();
    }
    log("stopped".into());
    if let Err(e) = result {
        bail(e);
    }
}
