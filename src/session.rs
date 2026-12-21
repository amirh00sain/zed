// A proxy session: install CA, bind, set system proxy, serve until stopped.
// Shared between the UI thread and the session thread through Shared.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

use crate::config::Settings;
use crate::engine::{self, Log};
use crate::{ca, sysproxy, trust};

pub const LOG_MAX: usize = 2000;

#[derive(Clone, PartialEq, Default, Debug)]
pub enum Status {
    #[default]
    Idle,
    Starting,
    Running(Instant),
    Stopping,
    Failed(String),
}

#[derive(Default)]
pub struct Shared {
    pub status: Status,
    pub log: VecDeque<String>,
}

fn stamp() -> String {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

pub fn make_log(shared: Arc<Mutex<Shared>>) -> Log {
    Arc::new(move |msg: String| {
        if let Ok(mut s) = shared.lock() {
            s.log.push_back(format!("{}  {msg}", stamp()));
            while s.log.len() > LOG_MAX {
                s.log.pop_front();
            }
        }
    })
}

fn set_status(shared: &Mutex<Shared>, st: Status) {
    if let Ok(mut s) = shared.lock() {
        s.status = st;
    }
}

/// Blocking: runs until `stop` is signalled. Call from a dedicated thread.
pub fn run(s: Settings, stop: watch::Receiver<bool>, log: Log, shared: Arc<Mutex<Shared>>) {
    let (issuer, ca_path) = match ca::load_ca() {
        Ok(v) => v,
        Err(e) => {
            log(e.clone());
            set_status(&shared, Status::Failed(e));
            return;
        }
    };
    trust::ensure_installed(&ca_path, false, &log);

    let listener = match engine::bind(&s) {
        Ok(l) => l,
        Err(e) => {
            log(e.clone());
            set_status(&shared, Status::Failed(e));
            return;
        }
    };
    if s.sysproxy {
        match sysproxy::enable(s.port) {
            Ok(()) => log(format!("system proxy set to 127.0.0.1:{}", s.port)),
            Err(e) => log(format!("system proxy: {e}")),
        }
    }
    log(format!(
        "listening on {}:{}, fallback SNI {}",
        s.bind, s.port, s.sni
    ));
    set_status(&shared, Status::Running(Instant::now()));

    let result = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => {
            let r = rt.block_on(engine::serve(
                listener,
                s.sni.clone(),
                issuer,
                log.clone(),
                stop,
            ));
            // Do not wait for leftover blocking DNS lookups: they would delay the disconnect.
            rt.shutdown_background();
            r
        }
        Err(e) => Err(e.to_string()),
    };

    if s.sysproxy {
        sysproxy::disable();
    }
    match result {
        Ok(()) => {
            log("disconnected".into());
            set_status(&shared, Status::Idle);
        }
        Err(e) => {
            log(e.clone());
            set_status(&shared, Status::Failed(e));
        }
    }
}
