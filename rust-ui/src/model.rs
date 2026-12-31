//! Pure Rust logic for the ZED UI: settings, SNI validation, log buffer,
//! uptime formatting. No Android types here, so everything is unit-tested
//! on the host. The real tunnel is the upstream `zed` core + `zed-android`
//! crate (see ../android/rust); this crate only drives it.

/// Settings the Android app actually has (upstream v2.0.0):
/// - `sni`: fallback SNI hostname (persisted, default "google.com")
/// - `dark`: theme toggle added upstream in v2.0.0 (persisted)
/// - `accent`: v6 accent colour, exactly two choices (persisted):
///   Coral (the original HyperSpring accent) or Icon Blue (sampled
///   from the model-33 app icon). Default Coral.
/// Desktop-only settings (bind/port/sysproxy in src/config.rs) do not exist
/// on Android: the engine binds an ephemeral loopback port and the TUN is
/// the capture path, so they are deliberately not shown.
/// The only two accent colours (v6). No other choices exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    /// Original HyperSpring coral, #FF5F45.
    Coral,
    /// Blue sampled from the model-33 icon artwork, #0B50CE
    /// (most frequent exact saturated-blue pixel; see HANDOVER v6).
    IconBlue,
}

impl Accent {
    pub fn as_str(&self) -> &'static str {
        match self {
            Accent::Coral => "coral",
            Accent::IconBlue => "blue",
        }
    }
    pub fn parse(s: &str) -> Accent {
        match s.trim() {
            "blue" => Accent::IconBlue,
            _ => Accent::Coral,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub sni: String,
    pub dark: bool,
    pub accent: Accent,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { sni: "google.com".to_string(), dark: true, accent: Accent::Coral }
    }
}

impl Settings {
    /// Tiny line format, easy for the next person to read/edit by hand.
    pub fn serialize(&self) -> String {
        format!(
            "sni={}\ndark={}\naccent={}\n",
            self.sni,
            if self.dark { 1 } else { 0 },
            self.accent.as_str()
        )
    }

    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("sni=") {
                let v = v.trim().to_lowercase();
                if validate_sni(&v).is_ok() {
                    s.sni = v;
                }
            } else if let Some(v) = line.strip_prefix("dark=") {
                s.dark = v.trim() != "0";
            } else if let Some(v) = line.strip_prefix("accent=") {
                s.accent = Accent::parse(v);
            }
        }
        s
    }
}

/// Same rule as upstream: `^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$`
/// (the core re-validates with rustls ServerName in `vpn::start`).
pub fn validate_sni(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_lowercase();
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let parts: Vec<&str> = s.split('.').collect();
    if s.len() > 253 || parts.len() < 2 || !parts.iter().all(|p| label_ok(p)) {
        return Err("Invalid host name".to_string());
    }
    Ok(s)
}

pub fn format_uptime(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// Log lines kept for the Log tab + the recent-activity card (upstream
/// v2.0.0 shows the last 6 lines as "Activity" on the main page).
#[derive(Clone, Debug, Default)]
pub struct LogBuffer {
    lines: Vec<String>,
}

impl LogBuffer {
    pub const MAX: usize = 400;

    pub fn push_block(&mut self, block: &str) {
        for line in block.lines() {
            let line = line.trim_end();
            if !line.is_empty() {
                self.lines.push(line.to_string());
            }
        }
        if self.lines.len() > Self::MAX {
            let drop = self.lines.len() - Self::MAX;
            self.lines.drain(..drop);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn all(&self) -> &[String] {
        &self.lines
    }

    pub fn recent(&self, n: usize) -> &[String] {
        let start = self.lines.len().saturating_sub(n);
        &self.lines[start..]
    }

    pub fn as_text(&self) -> String {
        self.lines.join("\n")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conn {
    Idle,
    Starting,
    Running,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sni_accepts_hostnames() {
        assert_eq!(validate_sni("google.com").unwrap(), "google.com");
        assert_eq!(validate_sni("  WWW.Example-Site.CO.uk ").unwrap(), "www.example-site.co.uk");
        assert_eq!(validate_sni("a.b").unwrap(), "a.b");
    }

    #[test]
    fn sni_rejects_bad_hostnames() {
        for bad in ["", "localhost", "-bad.com", "bad-.com", "bad..com", "bad .com", "bad_com.com", ".com", "com."] {
            assert!(validate_sni(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn settings_round_trip() {
        let s = Settings { sni: "example.org".into(), dark: false, accent: Accent::IconBlue };
        assert_eq!(Settings::parse(&s.serialize()), s);
        assert_eq!(Settings::parse(""), Settings::default());
        // A corrupt SNI in the file falls back to the default, theme still loads.
        let s2 = Settings::parse("sni=not a host\ndark=0\n");
        assert_eq!(s2.sni, "google.com");
        assert!(!s2.dark);
        // Pre-v6 settings files have no accent line: default Coral.
        assert_eq!(s2.accent, Accent::Coral);
        // Unknown accent values fall back to Coral, never a third colour.
        assert_eq!(Settings::parse("accent=green\n").accent, Accent::Coral);
        assert_eq!(Settings::parse("accent=blue\n").accent, Accent::IconBlue);
        assert_eq!(Settings::default().accent, Accent::Coral);
    }

    #[test]
    fn uptime_formats() {
        assert_eq!(format_uptime(0), "00:00:00");
        assert_eq!(format_uptime(65), "00:01:05");
        assert_eq!(format_uptime(3661), "01:01:01");
        assert_eq!(format_uptime(360_000), "100:00:00");
    }

    #[test]
    fn log_buffer_caps_and_recents() {
        let mut log = LogBuffer::default();
        log.push_block("one\n\ntwo\nthree\n");
        assert_eq!(log.all().len(), 3);
        assert_eq!(log.recent(2), ["two", "three"]);
        for i in 0..500 {
            log.push_block(&format!("line {i}"));
        }
        assert_eq!(log.all().len(), LogBuffer::MAX);
        assert_eq!(log.recent(1), ["line 499"]);
        log.clear();
        assert!(log.is_empty());
    }
}
