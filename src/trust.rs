// Installing / removing zed's CA in the operating system trust store.
//
//   Windows : certutil -user -addstore Root (current user, no admin; Windows asks to confirm).
//             Chrome, Edge and Brave use this store. Firefox needs enterprise_roots (see notes).
//   Linux   : system store of Debian/Ubuntu, Fedora/RHEL, Arch, openSUSE (via pkexec or sudo),
//             plus the NSS databases of Chrome/Chromium/Firefox when `certutil` is installed.
//   Android : the certificate is copied to Downloads so the user installs it by hand.

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::engine::Log;

const CA_NAME: &str = "Zed Local CA";

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn which(cmd: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for ext in ["", ".exe"] {
            let p = dir.join(format!("{cmd}{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Build a command that never flashes a console window on Windows.
fn command(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = command(prog, args)
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!("{prog} failed: {}", text.trim()))
    }
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

/// Run a command with root rights. In a terminal we prefer sudo (it asks in the terminal);
/// from the GUI we prefer pkexec (it shows a graphical password prompt).
fn priv_run(args: &[&str]) -> Result<(), String> {
    if is_root() {
        return run(args[0], &args[1..]).map(|_| ());
    }
    let order = if std::io::stdin().is_terminal() {
        ["sudo", "pkexec"]
    } else {
        ["pkexec", "sudo"]
    };
    for prog in order {
        if which(prog).is_some() {
            let status = Command::new(prog)
                .args(args)
                .stdout(Stdio::null())
                .status()
                .map_err(|e| format!("{prog}: {e}"))?;
            return if status.success() {
                Ok(())
            } else {
                Err(format!("`{}` was cancelled or failed", args.join(" ")))
            };
        }
    }
    Err("administrator rights are needed, but neither pkexec nor sudo is available".into())
}

// ------------------------------------------------------------------ Linux system store

struct Store {
    dir: &'static str,
    file: &'static str,
    update: &'static [&'static str],
}

const STORES: &[Store] = &[
    Store {
        dir: "/usr/local/share/ca-certificates",
        file: "zed-ca.crt",
        update: &["update-ca-certificates"],
    },
    Store {
        dir: "/etc/pki/ca-trust/source/anchors",
        file: "zed-ca.pem",
        update: &["update-ca-trust", "extract"],
    },
    Store {
        dir: "/etc/ca-certificates/trust-source/anchors",
        file: "zed-ca.crt",
        update: &["update-ca-trust"],
    },
    Store {
        dir: "/etc/pki/trust/anchors",
        file: "zed-ca.pem",
        update: &["update-ca-certificates"],
    },
];

fn linux_store() -> Option<&'static Store> {
    STORES
        .iter()
        .find(|s| Path::new(s.dir).is_dir() && which(s.update[0]).is_some())
}

fn linux_install_system(cert: &Path, log: &Log) -> Result<(), String> {
    let store = linux_store()
        .ok_or("no supported system trust store found (Debian/Ubuntu, Fedora, Arch, openSUSE)")?;
    let dest = format!("{}/{}", store.dir, store.file);
    priv_run(&["install", "-m", "644", &cert.to_string_lossy(), &dest])?;
    priv_run(store.update)?;
    log(format!("system trust store: installed ({dest})"));
    Ok(())
}

fn linux_uninstall_system(log: &Log) {
    let Some(store) = linux_store() else { return };
    let dest = format!("{}/{}", store.dir, store.file);
    if !Path::new(&dest).exists() {
        return;
    }
    match priv_run(&["rm", "-f", &dest]).and_then(|_| priv_run(store.update)) {
        Ok(()) => log(format!("system trust store: removed ({dest})")),
        Err(e) => log(format!("system trust store: could not remove: {e}")),
    }
}

// ------------------------------------------------------------------ NSS (Chrome / Firefox on Linux)

fn nss_dirs() -> Vec<PathBuf> {
    let home = home_dir();
    let mut v = Vec::new();
    for p in [
        ".pki/nssdb",
        "snap/chromium/current/.pki/nssdb",
        ".var/app/org.chromium.Chromium/.pki/nssdb",
        ".var/app/com.google.Chrome/.pki/nssdb",
    ] {
        let d = home.join(p);
        if d.join("cert9.db").is_file() {
            v.push(d);
        }
    }
    for root in [
        ".mozilla/firefox",
        ".config/mozilla/firefox",
        "snap/firefox/common/.mozilla/firefox",
        ".var/app/org.mozilla.firefox/.mozilla/firefox",
    ] {
        if let Ok(rd) = fs::read_dir(home.join(root)) {
            for e in rd.flatten() {
                let d = e.path();
                if d.is_dir() && d.join("cert9.db").is_file() {
                    v.push(d);
                }
            }
        }
    }
    v
}

fn nss_install(cert: &Path, log: &Log) {
    let dirs = nss_dirs();
    if dirs.is_empty() {
        return;
    }
    if which("certutil").is_none() {
        log("browsers: `certutil` not found, Chrome/Firefox were not updated (install libnss3-tools or nss-tools)".into());
        return;
    }
    for d in dirs {
        let db = format!("sql:{}", d.display());
        let _ = run("certutil", &["-d", &db, "-D", "-n", CA_NAME]);
        match run(
            "certutil",
            &[
                "-d",
                &db,
                "-A",
                "-t",
                "C,,",
                "-n",
                CA_NAME,
                "-i",
                &cert.to_string_lossy(),
            ],
        ) {
            Ok(_) => log(format!("browser database: installed ({})", d.display())),
            Err(e) => log(format!("browser database {}: {e}", d.display())),
        }
    }
}

fn nss_uninstall(log: &Log) {
    if which("certutil").is_none() {
        return;
    }
    for d in nss_dirs() {
        let db = format!("sql:{}", d.display());
        if run("certutil", &["-d", &db, "-D", "-n", CA_NAME]).is_ok() {
            log(format!("browser database: removed ({})", d.display()));
        }
    }
}

// ------------------------------------------------------------------ Windows

fn win_install(cert: &Path) -> Result<(), String> {
    run(
        "certutil",
        &["-user", "-addstore", "-f", "Root", &cert.to_string_lossy()],
    )
    .map(|_| ())
}

fn win_uninstall(log: &Log) {
    if run("certutil", &["-user", "-delstore", "Root", CA_NAME]).is_ok() {
        log("Windows certificate store: removed".into());
    }
}

// ------------------------------------------------------------------ public API

pub fn install(cert: &Path, log: &Log) -> Result<(), String> {
    if cfg!(windows) {
        win_install(cert)?;
        log("Windows certificate store (current user): installed".into());
        log("Firefox: about:config -> security.enterprise_roots.enabled = true".into());
    } else if cfg!(target_os = "linux") {
        linux_install_system(cert, log)?;
        nss_install(cert, log);
    } else {
        return Err("automatic installation is not supported on this OS".into());
    }
    Ok(())
}

pub fn uninstall(log: &Log) {
    if cfg!(windows) {
        win_uninstall(log);
    } else if cfg!(target_os = "linux") {
        linux_uninstall_system(log);
        nss_uninstall(log);
    }
}

fn manual_hint(cert: &Path) -> String {
    if cfg!(windows) {
        format!("certutil -user -addstore Root \"{}\"", cert.display())
    } else {
        format!(
            "add {} to your system or browser trusted CAs",
            cert.display()
        )
    }
}

/// Installs unless the same certificate was already installed by an earlier run (marker file).
/// Never fatal: on failure it logs what to do by hand.
pub fn ensure_installed(cert: &Path, force: bool, log: &Log) -> bool {
    let pem = fs::read_to_string(cert).unwrap_or_default();
    let marker = cert.with_file_name("ca.installed");
    if !force
        && fs::read_to_string(&marker)
            .map(|m| m == pem)
            .unwrap_or(false)
    {
        log("CA already installed (use Install CA to redo it)".into());
        return true;
    }
    log("installing CA certificate...".into());
    match install(cert, log) {
        Ok(()) => {
            let _ = fs::write(&marker, &pem);
            true
        }
        Err(e) => {
            log(format!("could not install the CA automatically: {e}"));
            log(format!("install it by hand: {}", manual_hint(cert)));
            false
        }
    }
}

pub fn forget_marker(cert: &Path) {
    let _ = fs::remove_file(cert.with_file_name("ca.installed"));
}

/// Android: copy the certificate to Downloads so the user can install it from Settings.
#[allow(dead_code)]
pub fn save_for_android(cert: &Path) -> Result<PathBuf, String> {
    let dir = if cfg!(target_os = "android") {
        PathBuf::from("/storage/emulated/0/Download")
    } else {
        home_dir().join("Downloads")
    };
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let dest = dir.join("zed-ca.crt");
    fs::copy(cert, &dest).map_err(|e| format!("cannot copy to {}: {e}", dest.display()))?;
    Ok(dest)
}
