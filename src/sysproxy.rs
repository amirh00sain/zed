// Point the operating system's proxy setting at zed while connected.
//   Windows : HKCU Internet Settings (ProxyEnable / ProxyServer) + WinINet refresh.
//   Linux   : GNOME (gsettings) or KDE (kwriteconfig5/6). The previous GNOME mode is restored.
// Other systems: not supported yet (set the proxy by hand).

#[cfg(target_os = "linux")]
mod imp {
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    /// Which desktop we changed, so disable() only touches that one.
    static BACKEND: Mutex<Option<&'static str>> = Mutex::new(None);
    /// GNOME proxy mode before we changed it.
    static SAVED_GNOME_MODE: Mutex<Option<String>> = Mutex::new(None);

    fn out(prog: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Option<String> {
        let o = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    fn gnome_enable(port: &str) -> bool {
        let Some(prev) = out("gsettings", &["get", "org.gnome.system.proxy", "mode"]) else {
            return false;
        };
        *SAVED_GNOME_MODE.lock().unwrap() = Some(prev.trim_matches('\'').to_string());
        let steps: [&[&str]; 5] = [
            &["set", "org.gnome.system.proxy", "mode", "manual"],
            &["set", "org.gnome.system.proxy.http", "host", "127.0.0.1"],
            &["set", "org.gnome.system.proxy.http", "port", port],
            &["set", "org.gnome.system.proxy.https", "host", "127.0.0.1"],
            &["set", "org.gnome.system.proxy.https", "port", port],
        ];
        steps.iter().all(|a| out("gsettings", a).is_some())
    }

    fn gnome_disable() {
        let mode = SAVED_GNOME_MODE
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| "none".to_string());
        let _ = out(
            "gsettings",
            &["set", "org.gnome.system.proxy", "mode", mode.as_str()],
        );
    }

    fn kwriter() -> Option<PathBuf> {
        crate::trust::which("kwriteconfig6").or_else(|| crate::trust::which("kwriteconfig5"))
    }

    fn kde(kw: &PathBuf, enable: bool, port: &str) -> bool {
        let t = if enable { "1" } else { "0" };
        let url = format!("http://127.0.0.1:{port}");
        let mut ok = out(
            kw,
            &[
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                "ProxyType",
                t,
            ],
        )
        .is_some();
        if enable {
            ok &= out(
                kw,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "httpProxy",
                    &url,
                ],
            )
            .is_some();
            ok &= out(
                kw,
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    "httpsProxy",
                    &url,
                ],
            )
            .is_some();
        }
        // Tell KIO to re-read the proxy settings now.
        let _ = out(
            "dbus-send",
            &[
                "--type=signal",
                "/KIO/Scheduler",
                "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                "string:",
            ],
        );
        ok
    }

    pub fn enable(port: u16) -> Result<(), String> {
        let p = port.to_string();
        if gnome_enable(&p) {
            *BACKEND.lock().unwrap() = Some("gnome");
            return Ok(());
        }
        if let Some(kw) = kwriter() {
            if kde(&kw, true, &p) {
                *BACKEND.lock().unwrap() = Some("kde");
                return Ok(());
            }
        }
        Err("no supported desktop proxy setting found (GNOME or KDE); set the proxy by hand to 127.0.0.1:PORT".into())
    }

    pub fn disable() {
        match BACKEND.lock().unwrap().take() {
            Some("gnome") => gnome_disable(),
            Some("kde") => {
                if let Some(kw) = kwriter() {
                    kde(&kw, false, "0");
                }
            }
            _ => {}
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    use windows_sys::Win32::Networking::WinInet::InternetSetOptionW;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const NO_WINDOW: u32 = 0x0800_0000;
    /// ProxyEnable value before we changed it.
    static SAVED_ENABLE: Mutex<Option<u32>> = Mutex::new(None);

    fn reg(args: &[&str]) -> Result<String, String> {
        let o = Command::new("reg")
            .args(args)
            .stdin(Stdio::null())
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if o.status.success() {
            Ok(String::from_utf8_lossy(&o.stdout).to_string())
        } else {
            Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
    }

    fn refresh() {
        // INTERNET_OPTION_SETTINGS_CHANGED (39) and INTERNET_OPTION_REFRESH (37)
        unsafe {
            InternetSetOptionW(std::ptr::null(), 39, std::ptr::null(), 0);
            InternetSetOptionW(std::ptr::null(), 37, std::ptr::null(), 0);
        }
    }

    fn parse_dword(out: &str) -> Option<u32> {
        out.split_whitespace()
            .last()
            .and_then(|v| v.strip_prefix("0x"))
            .and_then(|v| u32::from_str_radix(v, 16).ok())
    }

    pub fn enable(port: u16) -> Result<(), String> {
        let prev = reg(&["query", KEY, "/v", "ProxyEnable"])
            .ok()
            .and_then(|o| parse_dword(&o))
            .unwrap_or(0);
        *SAVED_ENABLE.lock().unwrap() = Some(prev);
        reg(&[
            "add",
            KEY,
            "/v",
            "ProxyServer",
            "/t",
            "REG_SZ",
            "/d",
            &format!("127.0.0.1:{port}"),
            "/f",
        ])?;
        reg(&[
            "add",
            KEY,
            "/v",
            "ProxyEnable",
            "/t",
            "REG_DWORD",
            "/d",
            "1",
            "/f",
        ])?;
        refresh();
        Ok(())
    }

    pub fn disable() {
        let prev = SAVED_ENABLE.lock().unwrap().take().unwrap_or(0);
        let _ = reg(&[
            "add",
            KEY,
            "/v",
            "ProxyEnable",
            "/t",
            "REG_DWORD",
            "/d",
            &prev.to_string(),
            "/f",
        ]);
        refresh();
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    pub fn enable(_port: u16) -> Result<(), String> {
        Err("system proxy is not supported on this OS yet".into())
    }
    pub fn disable() {}
}

pub fn enable(port: u16) -> Result<(), String> {
    imp::enable(port)
}

pub fn disable() {
    imp::disable()
}
