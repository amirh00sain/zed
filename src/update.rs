// Self-update from GitHub releases.
//   - fetch_latest(): reads the newest release of REPO.
//   - Downloader: downloads the platform binary into zed-update.part next to the program,
//     with HTTP Range so a paused or interrupted download resumes where it stopped.
//     The SHA-256 published by GitHub is checked before the file is accepted.
//   - apply(): replaces the running program (Windows renames the old one aside first).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub const REPO: &str = "amirh00sain/zed";

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub assets: Vec<Asset>,
}

pub fn fetch_latest() -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let v: serde_json::Value = ureq::get(&url)
        .set("User-Agent", "zed-updater")
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(15))
        .call()
        .map_err(|e| format!("update check failed: {e}"))?
        .into_json()
        .map_err(|e| format!("bad response: {e}"))?;
    let tag = v["tag_name"].as_str().unwrap_or("").to_string();
    let assets = v["assets"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|x| {
                    Some(Asset {
                        name: x["name"].as_str()?.to_string(),
                        url: x["browser_download_url"].as_str()?.to_string(),
                        size: x["size"].as_u64().unwrap_or(0),
                        sha256: x["digest"]
                            .as_str()
                            .and_then(|d| d.strip_prefix("sha256:"))
                            .map(|s| s.to_string()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release { tag, assets })
}

fn parse_ver(s: &str) -> Vec<u64> {
    s.trim_start_matches(['v', 'V'])
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|p| p.parse().ok())
        .collect()
}

pub fn is_newer(remote: &str, local: &str) -> bool {
    parse_ver(remote) > parse_ver(local)
}

/// The binary for this OS, as published by build.yml (zed-linux-x86_64, zed-windows-x86_64.exe).
pub fn platform_asset(rel: &Release) -> Option<&Asset> {
    let prefix = if cfg!(windows) {
        "zed-windows"
    } else if cfg!(target_os = "linux") {
        "zed-linux"
    } else {
        return None;
    };
    rel.assets.iter().find(|a| a.name.starts_with(prefix))
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Downloading,
    Paused,
    Verifying,
    Ready,
    Failed(String),
}

#[derive(Default)]
struct Shared {
    phase: Phase,
    done: u64,
    total: u64,
}

pub struct Downloader {
    pub asset: Asset,
    part: PathBuf,
    shared: Arc<Mutex<Shared>>,
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

enum Outcome {
    Done,
    Paused,
    Cancelled,
}

impl Downloader {
    pub fn new(asset: Asset) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("no program directory")?.to_path_buf();
        let part = dir.join("zed-update.part");
        // A partial file from an earlier session can be resumed.
        let have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let shared = Shared {
            phase: Phase::Idle,
            done: have,
            total: asset.size,
        };
        Ok(Self {
            asset,
            part,
            shared: Arc::new(Mutex::new(shared)),
            pause: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn snapshot(&self) -> (Phase, u64, u64) {
        let s = self.shared.lock().unwrap();
        (s.phase.clone(), s.done, s.total)
    }

    /// Start, or resume from the bytes already on disk.
    pub fn start(&self) {
        if matches!(self.snapshot().0, Phase::Downloading | Phase::Verifying) {
            return;
        }
        self.pause.store(false, Ordering::SeqCst);
        self.cancel.store(false, Ordering::SeqCst);
        self.shared.lock().unwrap().phase = Phase::Downloading;
        let url = self.asset.url.clone();
        let total = self.asset.size;
        let sha = self.asset.sha256.clone();
        let part = self.part.clone();
        let shared = self.shared.clone();
        let pause = self.pause.clone();
        let cancel = self.cancel.clone();
        std::thread::spawn(move || run(url, total, sha, part, shared, pause, cancel));
    }

    /// Stops after the current chunk. The partial file is kept for Resume.
    pub fn pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
    }

    /// Stops and deletes the partial file.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        let mut s = self.shared.lock().unwrap();
        if !matches!(s.phase, Phase::Downloading | Phase::Verifying) {
            let _ = fs::remove_file(&self.part);
            s.phase = Phase::Idle;
            s.done = 0;
        }
    }

    /// Replace the running program with the downloaded one. Returns the path that was replaced.
    pub fn apply(&self) -> Result<PathBuf, String> {
        if self.snapshot().0 != Phase::Ready {
            return Err("the update is not downloaded and verified yet".into());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.part, fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
            fs::rename(&self.part, &exe)
                .map_err(|e| format!("cannot replace {}: {e}", exe.display()))?;
        }
        #[cfg(windows)]
        {
            let old = exe.with_extension("old.exe");
            let _ = fs::remove_file(&old);
            fs::rename(&exe, &old)
                .map_err(|e| format!("cannot move the running program aside: {e}"))?;
            if let Err(e) = fs::rename(&self.part, &exe) {
                let _ = fs::rename(&old, &exe);
                return Err(format!("update failed: {e}"));
            }
        }
        Ok(exe)
    }
}

/// Remove the leftover from a previous Windows update.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = fs::remove_file(exe.with_extension("old.exe"));
    }
}

fn run(
    url: String,
    total: u64,
    sha: Option<String>,
    part: PathBuf,
    shared: Arc<Mutex<Shared>>,
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) {
    let result = download(&url, total, &part, &shared, &pause, &cancel);
    let next = match result {
        Ok(Outcome::Paused) => Phase::Paused,
        Ok(Outcome::Cancelled) => {
            let _ = fs::remove_file(&part);
            Phase::Idle
        }
        Ok(Outcome::Done) => {
            shared.lock().unwrap().phase = Phase::Verifying;
            match verify(&part, sha.as_deref()) {
                Ok(()) => Phase::Ready,
                Err(e) => {
                    let _ = fs::remove_file(&part);
                    Phase::Failed(e)
                }
            }
        }
        Err(e) => Phase::Failed(e),
    };
    let mut s = shared.lock().unwrap();
    s.done = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    s.phase = next;
}

fn download(
    url: &str,
    total: u64,
    part: &Path,
    shared: &Mutex<Shared>,
    pause: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if total > 0 && have >= total {
        return Ok(Outcome::Done);
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let mut req = agent.get(url).set("User-Agent", "zed-updater");
    if have > 0 {
        req = req.set("Range", &format!("bytes={have}-"));
    }
    let resp = req.call().map_err(|e| format!("download failed: {e}"))?;
    let resumed = resp.status() == 206;
    let mut file = (if resumed {
        OpenOptions::new().append(true).open(part)
    } else {
        File::create(part)
    })
    .map_err(|e| format!("cannot write {}: {e}", part.display()))?;

    let mut done = if resumed { have } else { 0 };
    shared.lock().unwrap().done = done;
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(Outcome::Cancelled);
        }
        if pause.load(Ordering::SeqCst) {
            return Ok(Outcome::Paused);
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("network error, press Resume: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("disk error: {e}"))?;
        done += n as u64;
        shared.lock().unwrap().done = done;
    }
    let _ = file.flush();
    if total > 0 && done < total {
        return Err(format!(
            "download incomplete ({done} of {total} bytes), press Resume"
        ));
    }
    Ok(Outcome::Done)
}

fn verify(part: &Path, expected: Option<&str>) -> Result<(), String> {
    // Refuse anything we cannot check against GitHub's published digest.
    let expected =
        expected.ok_or("this release has no published checksum, so the update was refused")?;
    let mut f = File::open(part).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch (expected {expected}, got {got}); update discarded"
        ))
    }
}
