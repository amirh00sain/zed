// Runs the engine and tun2proxy side by side on one Tokio runtime.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;
use tun2proxy::{ArgDns, Args, CancellationToken, ProxyParameters};
use zed_core::config::{self, Settings};
use zed_core::engine::{self, Log, Options};

use crate::tun::TunDevice;

const LOG_MAX: usize = 1000;
/// Where DNS queries that tun2proxy cannot answer itself (anything but A/AAAA/HTTPS) are sent.
pub const DNS_FORWARD_TO: &str = "1.1.1.1";
/// The addresses of the VPN interface and of its DNS server. Keep in sync with ZedVpnService.kt.
pub const VPN_ADDR: [u8; 4] = [10, 215, 173, 1];
pub const VPN_DNS: [u8; 4] = [10, 215, 173, 2];

static LOG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn stamp() -> String {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

pub fn push_log(msg: String) {
    log::info!("{msg}");
    let mut l = LOG.lock().unwrap_or_else(|e| e.into_inner());
    l.push_back(format!("{}  {msg}", stamp()));
    while l.len() > LOG_MAX {
        l.pop_front();
    }
}

pub fn drain_log() -> Vec<String> {
    LOG.lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain(..)
        .collect()
}

pub struct Config {
    /// The descriptor from VpnService.Builder.establish(); it is duplicated, not taken.
    pub tun_fd: i32,
    pub mtu: u16,
    pub sni: String,
    pub config_dir: PathBuf,
    /// Tests only: replaces the DoH resolver. The app passes None.
    pub resolver: Option<engine::Resolver>,
    /// Tests only: replaces the list of TLS ports (default [443]). The app passes None.
    pub mitm_ports: Option<Vec<u16>>,
}

pub struct Handle {
    stop: watch::Sender<bool>,
    token: CancellationToken,
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Stop everything and wait (at most a few seconds) for the worker to finish.
    pub fn stop(mut self) {
        let _ = self.stop.send(true);
        self.token.cancel();
        if let Some(t) = self.thread.take() {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = t.join();
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(Duration::from_secs(8));
        }
        push_log("disconnected".into());
    }
}

/// Point zed at `dir` (first call wins) and make sure its CA exists. Returns ca.crt.pem's path.
pub fn ensure_ca(dir: &str) -> Result<String, String> {
    if dir.is_empty() {
        return Err("no data directory".into());
    }
    config::set_config_dir(PathBuf::from(dir));
    let (_, path) = zed_core::ca::load_ca()?;
    Ok(path.to_string_lossy().into_owned())
}

fn tun2proxy_args(proxy_port: u16, tun_fd: i32, mtu: u16) -> Result<Args, String> {
    let mut a = Args::default();
    a.proxy = ProxyParameters::from_str(&format!("http://127.0.0.1:{proxy_port}"))
        .map_err(|e| format!("proxy url: {e}"))?;
    a.dns = ArgDns::Virtual;
    a.dns_addr = IpAddr::V4(DNS_FORWARD_TO.parse::<Ipv4Addr>().expect("literal"));
    a.ipv6_enabled = false;
    a.setup = false;
    a.tun_fd = Some(tun_fd);
    a.close_fd_on_drop = Some(false);
    a.mtu = mtu;
    // Without an MSS option the app's kernel falls back to 536-byte segments.
    a.tcp_mss = Some(mtu.saturating_sub(40));
    a.max_sessions = 800;
    a.udp_timeout = 10;
    a.verbosity = log::LevelFilter::Warn;
    Ok(a)
}

pub fn start(cfg: Config) -> Result<Handle, String> {
    let dir = cfg.config_dir.to_string_lossy().into_owned();
    let ca_path = ensure_ca(&dir)?;
    let (issuer, _) = zed_core::ca::load_ca()?;
    let sni = config::validate_sni(&cfg.sni)?;
    // The engine listens on an ephemeral loopback port: only tun2proxy talks to it.
    let listener = engine::bind(&Settings {
        port: 0,
        ..Settings::default()
    })?;
    let proxy_port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let owned = TunDevice::dup_from(cfg.tun_fd).map_err(|e| format!("tun fd: {e}"))?;
    let args = tun2proxy_args(proxy_port, owned_raw(&owned), cfg.mtu)?;

    let mut opts = Options::new(sni);
    opts.refuse_ips = vec![IpAddr::from(VPN_ADDR), IpAddr::from(VPN_DNS)];
    if let Some(r) = cfg.resolver {
        opts.resolver = r;
    }
    if let Some(p) = cfg.mitm_ports {
        opts.mitm_ports = p;
    }
    let (stop_tx, stop_rx) = watch::channel(false);
    let token = CancellationToken::new();
    let running = Arc::new(AtomicBool::new(true));
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    let thread = {
        let token = token.clone();
        let running = running.clone();
        let mtu = cfg.mtu;
        std::thread::Builder::new()
            .name("zed-vpn".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(4)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("runtime: {e}")));
                        running.store(false, Ordering::SeqCst);
                        return;
                    }
                };
                rt.block_on(async move {
                    let device = match TunDevice::from_owned(owned) {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("tun device: {e}")));
                            return;
                        }
                    };
                    let log: Log = Arc::new(push_log);
                    let engine_task = tokio::spawn(engine::serve_with(
                        listener,
                        opts,
                        issuer,
                        log.clone(),
                        stop_rx,
                    ));
                    let _ = ready_tx.send(Ok(()));
                    let res = tun2proxy::run(device, mtu, args, token.clone()).await;
                    if let Err(e) = res {
                        push_log(format!("tunnel stopped: {e}"));
                    }
                    // tun2proxy ended (stop, or the VPN was revoked): bring the engine down too.
                    token.cancel();
                    engine_task.abort();
                    let _ = engine_task.await;
                });
                rt.shutdown_timeout(Duration::from_secs(2));
                running.store(false, Ordering::SeqCst);
            })
            .map_err(|e| format!("thread: {e}"))?
    };

    match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = thread.join();
            return Err(e);
        }
        Err(_) => return Err("startup timed out".into()),
    }
    push_log(format!(
        "tunnel up (proxy 127.0.0.1:{proxy_port}, CA {ca_path})"
    ));
    Ok(Handle {
        stop: stop_tx,
        token,
        running,
        thread: Some(thread),
    })
}

fn owned_raw(fd: &std::os::fd::OwnedFd) -> i32 {
    use std::os::fd::AsRawFd;
    fd.as_raw_fd()
}
