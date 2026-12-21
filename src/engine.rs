// The proxy engine. Runs until the `stop` channel receives `true` (or its sender is dropped).
// Log lines go through a callback so both the GUI log tab and the terminal can show them.
//
// What a client connection turns into:
//   CONNECT host:443   TLS is decrypted locally with zed's CA; upstream is reached by DoH-resolved IP
//                      with the real SNI first and a harmless SNI if that is blocked.
//   CONNECT host:other raw tunnel (no TLS handling), so SSH, mail, DNS-over-TCP, plain HTTP in a
//                      VPN all keep working.
//   CONNECT <ip>:port  raw tunnel to that IP.
//   GET http://...     plain HTTP request, forwarded to the origin (one request per connection).
//
// A TLS client that refuses zed's certificate (an Android app that ignores user CAs, a pinned app)
// is remembered: its next connections to that host are tunnelled untouched instead of failing.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use rcgen::{DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{
    AlertDescription, ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::ca::CaIssuer;
use crate::config::Settings;

pub type Log = Arc<dyn Fn(String) + Send + Sync>;
/// Host name -> IPv4/IPv6 address. Blocking; called from a blocking thread.
pub type Resolver = Arc<dyn Fn(&str) -> Option<IpAddr> + Send + Sync>;

const DOH_ENDPOINTS: [&str; 3] = [
    "https://1.1.1.1/dns-query",
    "https://1.0.0.1/dns-query",
    "https://8.8.8.8/resolve",
];
const DNS_TTL: Duration = Duration::from_secs(300);
const HEAD_TIMEOUT: Duration = Duration::from_secs(15);
const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_LEAF_CACHE: usize = 2048;

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn alpn() -> Vec<Vec<u8>> {
    vec![b"http/1.1".to_vec()]
}

// ------------------------------------------------------------------ settings of one run

pub struct Options {
    /// SNI sent upstream when the real one is blocked.
    pub sni: String,
    /// CONNECT ports whose traffic is decrypted (TLS expected). Everything else is tunnelled raw.
    pub mitm_ports: Vec<u16>,
    pub resolver: Resolver,
    /// Destinations that are refused at once instead of timing out (the VPN's own addresses).
    pub refuse_ips: Vec<IpAddr>,
}

impl Options {
    pub fn new(sni: String) -> Self {
        Self {
            sni,
            mitm_ports: vec![443],
            resolver: doh_resolver(),
            refuse_ips: Vec::new(),
        }
    }
}

// ------------------------------------------------------------------ DNS over HTTPS

fn doh_a(agent: &ureq::Agent, endpoint: &str, name: &str) -> Option<IpAddr> {
    let url = format!("{endpoint}?name={name}&type=A");
    let v: serde_json::Value = agent
        .get(&url)
        .set("accept", "application/dns-json")
        .call()
        .ok()?
        .into_json()
        .ok()?;
    v.get("Answer")
        .and_then(|a| a.as_array())?
        .iter()
        .filter(|x| x.get("type").and_then(|t| t.as_u64()) == Some(1))
        .filter_map(|x| x.get("data")?.as_str()?.parse().ok())
        .next()
}

/// DoH over the public resolvers (reached by IP, so no DNS is needed to bootstrap), with a cache.
pub fn doh_resolver() -> Resolver {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(6))
        .build();
    let cache: Arc<Mutex<HashMap<String, (IpAddr, Instant)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    Arc::new(move |name: &str| {
        let key = name.trim_end_matches('.').to_ascii_lowercase();
        if let Ok(c) = cache.lock() {
            if let Some((ip, at)) = c.get(&key) {
                if at.elapsed() < DNS_TTL {
                    return Some(*ip);
                }
            }
        }
        for ep in DOH_ENDPOINTS {
            if let Some(ip) = doh_a(&agent, ep, &key) {
                if let Ok(mut c) = cache.lock() {
                    if c.len() > 4096 {
                        c.clear();
                    }
                    c.insert(key, (ip, Instant::now()));
                }
                return Some(ip);
            }
        }
        None
    })
}

// ------------------------------------------------------------------ TLS pieces

#[derive(Debug)]
struct NoVerify;

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end: &CertificateDer<'_>,
        _inter: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _msg: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _msg: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ED25519,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
        ]
    }
}

/// Issues a leaf certificate for whatever host the client asks for, signed by the local CA.
#[derive(Debug)]
struct LeafCerts {
    issuer: Arc<CaIssuer>,
    cache: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl LeafCerts {
    fn issue(&self, name: &str) -> Option<Arc<CertifiedKey>> {
        let key = KeyPair::generate().ok()?;
        let mut params = rcgen::CertificateParams::new(vec![name.to_string()]).ok()?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, name);
        params.distinguished_name = dn;
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = params.signed_by(&key, &self.issuer).ok()?;
        let pkcs8 = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
        let sk = rustls::crypto::ring::sign::any_supported_type(
            &rustls::pki_types::PrivateKeyDer::Pkcs8(pkcs8),
        )
        .ok()?;
        Some(Arc::new(CertifiedKey::new(vec![cert.der().clone()], sk)))
    }
}

impl ResolvesServerCert for LeafCerts {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?.to_ascii_lowercase();
        if let Some(c) = self.cache.lock().ok()?.get(&name) {
            return Some(c.clone());
        }
        let leaf = self.issue(&name)?;
        let mut cache = self.cache.lock().ok()?;
        if cache.len() >= MAX_LEAF_CACHE {
            cache.clear();
        }
        cache.insert(name, leaf.clone());
        Some(leaf)
    }
}

fn verified_config() -> Arc<ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("tls versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

fn noverify_config() -> Arc<ClientConfig> {
    let mut cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("tls versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

/// Did the TLS client refuse our certificate? (It sent an alert such as unknown_ca.)
fn is_trust_rejection(e: &io::Error) -> bool {
    let Some(inner) = e.get_ref() else {
        return false;
    };
    match inner.downcast_ref::<TlsError>() {
        Some(TlsError::AlertReceived(a)) => matches!(
            a,
            AlertDescription::UnknownCA
                | AlertDescription::BadCertificate
                | AlertDescription::CertificateUnknown
                | AlertDescription::UnsupportedCertificate
                | AlertDescription::CertificateExpired
                | AlertDescription::CertificateRevoked
        ),
        _ => false,
    }
}

// ------------------------------------------------------------------ small I/O helpers

/// A stream that first yields bytes we already read, then the inner stream.
struct Prefixed<S> {
    prefix: Vec<u8>,
    pos: usize,
    inner: S,
}

impl<S> Prefixed<S> {
    fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
    /// Put bytes back in front of whatever is still unread.
    fn unread(&mut self, bytes: &[u8]) {
        let mut v = bytes.to_vec();
        v.extend_from_slice(&self.prefix[self.pos..]);
        self.prefix = v;
        self.pos = 0;
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.pos < this.prefix.len() {
            let n = buf.remaining().min(this.prefix.len() - this.pos);
            buf.put_slice(&this.prefix[this.pos..this.pos + n]);
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn tcp_to(ip: IpAddr, port: u16) -> Option<TcpStream> {
    let s = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect(SocketAddr::new(ip, port)),
    )
    .await
    .ok()?
    .ok()?;
    let _ = s.set_nodelay(true);
    Some(s)
}

async fn tls_to(
    ip: IpAddr,
    port: u16,
    sni: &str,
    cfg: Arc<ClientConfig>,
) -> Option<tokio_rustls::client::TlsStream<TcpStream>> {
    let sock = tcp_to(ip, port).await?;
    let name = ServerName::try_from(sni.to_string()).ok()?;
    tokio::time::timeout(CONNECT_TIMEOUT, TlsConnector::from(cfg).connect(name, sock))
        .await
        .ok()?
        .ok()
}

async fn reply(client: &mut TcpStream, status: &str) {
    let body = format!("zed: {status}\n");
    let msg = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = client.write_all(msg.as_bytes()).await;
    let _ = client.shutdown().await;
}

/// Read until the end of the request head. Returns (head including CRLFCRLF, bytes after it),
/// or None when the client closed without sending anything.
async fn read_head(client: &mut TcpStream) -> Result<Option<(Vec<u8>, Vec<u8>)>, String> {
    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut tmp = [0u8; 4096];
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(i + 4);
            return Ok(Some((buf, rest)));
        }
        if buf.len() > 64 * 1024 {
            return Err("request head too large".into());
        }
        let n = tokio::time::timeout(HEAD_TIMEOUT, client.read(&mut tmp))
            .await
            .map_err(|_| "timed out waiting for the request".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return if buf.is_empty() {
                Ok(None)
            } else {
                Err("client closed mid-request".into())
            };
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

fn split_hostport(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if tail.is_empty() => default_port,
            None => return None,
        };
        (h.to_string(), port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().ok()?),
            _ => (authority.to_string(), default_port),
        }
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || port == 0 {
        return None;
    }
    Some((host, port))
}

// ------------------------------------------------------------------ server

/// Bind the listening socket synchronously so the caller can report errors (port in use, bad address).
pub fn bind(s: &Settings) -> Result<std::net::TcpListener, String> {
    let addr = SocketAddr::new(s.bind, s.port);
    let l =
        std::net::TcpListener::bind(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(l)
}

struct Ctx {
    acceptor: TlsAcceptor,
    normal: Arc<ClientConfig>,
    fallback: Arc<ClientConfig>,
    benign: String,
    resolver: Resolver,
    mitm_ports: Vec<u16>,
    refuse_ips: Vec<IpAddr>,
    /// Hosts whose clients refused our certificate: tunnelled untouched from now on.
    no_mitm: Mutex<HashSet<String>>,
    log: Log,
}

/// Serve until `stop` becomes true, with the default options (DoH resolver, TLS on port 443).
pub async fn serve(
    listener: std::net::TcpListener,
    sni: String,
    issuer: CaIssuer,
    log: Log,
    stop: watch::Receiver<bool>,
) -> Result<(), String> {
    serve_with(listener, Options::new(sni), issuer, log, stop).await
}

/// Serve until `stop` becomes true. Does not need a process-wide rustls crypto provider.
pub async fn serve_with(
    listener: std::net::TcpListener,
    opts: Options,
    issuer: CaIssuer,
    log: Log,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let listener = TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    let mut server_cfg = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(LeafCerts {
            issuer: Arc::new(issuer),
            cache: Mutex::new(HashMap::new()),
        }));
    server_cfg.alpn_protocols = alpn();
    let ctx = Arc::new(Ctx {
        acceptor: TlsAcceptor::from(Arc::new(server_cfg)),
        normal: verified_config(),
        fallback: noverify_config(),
        benign: opts.sni,
        resolver: opts.resolver,
        mitm_ports: opts.mitm_ports,
        refuse_ips: opts.refuse_ips,
        no_mitm: Mutex::new(HashSet::new()),
        log,
    });

    // Every client connection is a task in this set, so stopping can abort them all at once.
    let mut conns = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            // Reap finished connections so the set does not grow forever.
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
            accepted = listener.accept() => {
                let client = match accepted {
                    Ok((c, _)) => c,
                    Err(_) => {
                        // e.g. out of file descriptors: do not spin.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let _ = client.set_nodelay(true);
                let ctx = ctx.clone();
                conns.spawn(async move {
                    if let Err(e) = handle(client, &ctx).await {
                        (ctx.log)(format!("conn: {e}"));
                    }
                });
            }
        }
    }
    // Drop the listener first (no new clients), then abort the open tunnels immediately.
    drop(listener);
    conns.shutdown().await;
    Ok(())
}

async fn handle(mut client: TcpStream, ctx: &Ctx) -> Result<(), String> {
    let Some((head, rest)) = read_head(&mut client).await? else {
        return Ok(());
    };
    let text = String::from_utf8_lossy(&head).into_owned();
    let first = text.lines().next().unwrap_or("").trim().to_string();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = split_hostport(&target, 443) else {
            reply(&mut client, "400 Bad Request").await;
            return Err(format!("bad CONNECT target: {target}"));
        };
        connect(ctx, client, host, port, rest).await
    } else if let Some(url) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
    {
        plain_http(ctx, client, &text, &method, url, &version, rest).await
    } else {
        reply(&mut client, "400 Bad Request (zed is an HTTP proxy)").await;
        Ok(())
    }
}

async fn resolve(ctx: &Ctx, host: &str) -> Option<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip);
    }
    let r = ctx.resolver.clone();
    let h = host.to_string();
    tokio::task::spawn_blocking(move || r(&h))
        .await
        .ok()
        .flatten()
}

async fn raw_tunnel(client: &mut Prefixed<TcpStream>, mut upstream: TcpStream) {
    // Errors after the tunnel is up are just connections ending.
    let _ = tokio::io::copy_bidirectional(client, &mut upstream).await;
}

async fn connect(
    ctx: &Ctx,
    mut client: TcpStream,
    host: String,
    port: u16,
    early: Vec<u8>,
) -> Result<(), String> {
    let log = &ctx.log;
    let is_ip = host.parse::<IpAddr>().is_ok();
    let Some(ip) = resolve(ctx, &host).await else {
        reply(&mut client, "502 Bad Gateway (DNS)").await;
        return Err(format!("DoH resolution failed for {host}"));
    };

    if ctx.refuse_ips.contains(&ip) {
        // e.g. Android's Private DNS probing the VPN's DNS address: fail fast so it falls back.
        reply(&mut client, "502 Bad Gateway").await;
        return Ok(());
    }

    let skip_mitm = ctx
        .no_mitm
        .lock()
        .map(|s| s.contains(&host))
        .unwrap_or(false);
    let want_tls = !is_ip && ctx.mitm_ports.contains(&port) && !skip_mitm;

    if !want_tls {
        let Some(upstream) = tcp_to(ip, port).await else {
            reply(&mut client, "502 Bad Gateway").await;
            return Err(format!("cannot reach {host}:{port} ({ip})"));
        };
        log(format!(
            "TUNNEL {host}:{port} -> {ip}{}",
            if skip_mitm {
                " (client does not trust zed's CA)"
            } else {
                ""
            }
        ));
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|e| e.to_string())?;
        let mut c = Prefixed::new(early, client);
        raw_tunnel(&mut c, upstream).await;
        return Ok(());
    }

    log(format!("CONNECT {host} -> {ip}"));
    // 1st attempt: honest SNI, real certificate validation.
    let upstream = match tls_to(ip, port, &host, ctx.normal.clone()).await {
        Some(s) => s,
        None => {
            // 2nd attempt: hide the SNI from DPI; the HTTP Host header still selects the site.
            log(format!(
                "  direct SNI blocked, retrying with SNI={}",
                ctx.benign
            ));
            match tls_to(ip, port, &ctx.benign, ctx.fallback.clone()).await {
                Some(s) => s,
                None => {
                    reply(&mut client, "502 Bad Gateway").await;
                    return Err(format!("upstream TLS to {host} ({ip}) failed"));
                }
            }
        }
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .map_err(|e| e.to_string())?;

    let mut c = Prefixed::new(early, client);
    // The client's first byte tells TLS (0x16 = handshake) from something else on port 443.
    let mut first = [0u8; 1];
    let n = tokio::time::timeout(FIRST_BYTE_TIMEOUT, c.read(&mut first))
        .await
        .map_err(|_| format!("{host}: client sent nothing"))?
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(());
    }
    c.unread(&first[..n]);
    if first[0] != 0x16 {
        drop(upstream);
        let Some(raw) = tcp_to(ip, port).await else {
            return Err(format!("cannot reach {host}:{port} ({ip})"));
        };
        log(format!("TUNNEL {host}:{port} -> {ip} (not TLS)"));
        raw_tunnel(&mut c, raw).await;
        return Ok(());
    }

    let mut browser = match ctx.acceptor.accept(c).await {
        Ok(b) => b,
        Err(e) => {
            if is_trust_rejection(&e) {
                if let Ok(mut s) = ctx.no_mitm.lock() {
                    s.insert(host.clone());
                }
                log(format!(
                    "{host}: the app does not trust zed's CA; its next connections will pass through untouched"
                ));
                return Ok(());
            }
            return Err(format!("client tls ({host}): {e}"));
        }
    };
    let mut upstream = upstream;
    let _ = tokio::io::copy_bidirectional(&mut browser, &mut upstream).await;
    Ok(())
}

/// `GET http://host/path` sent to us as a proxy. Rewritten to origin form with `Connection: close`,
/// so one connection is always one origin even when the browser reuses it for other sites.
async fn plain_http(
    ctx: &Ctx,
    mut client: TcpStream,
    head: &str,
    method: &str,
    url: &str,
    version: &str,
    rest: Vec<u8>,
) -> Result<(), String> {
    let authority_end = url.find(['/', '?']).unwrap_or(url.len());
    let authority = &url[..authority_end];
    let path = match &url[authority_end..] {
        "" => "/".to_string(),
        p if p.starts_with('?') => format!("/{p}"),
        p => p.to_string(),
    };
    let Some((host, port)) = split_hostport(authority.rsplit('@').next().unwrap_or(authority), 80)
    else {
        reply(&mut client, "400 Bad Request").await;
        return Err(format!("bad URL: http://{url}"));
    };
    let Some(ip) = resolve(ctx, &host).await else {
        reply(&mut client, "502 Bad Gateway (DNS)").await;
        return Err(format!("DoH resolution failed for {host}"));
    };
    let Some(mut upstream) = tcp_to(ip, port).await else {
        reply(&mut client, "502 Bad Gateway").await;
        return Err(format!("cannot reach {host}:{port} ({ip})"));
    };
    (ctx.log)(format!("HTTP {host}{path} -> {ip}"));

    let mut out = format!("{method} {path} {version}\r\n");
    for line in head.split("\r\n").skip(1) {
        if line.is_empty() {
            continue;
        }
        let name = line
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "proxy-connection" | "connection" | "keep-alive" | "proxy-authorization"
        ) {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    upstream
        .write_all(out.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    if !rest.is_empty() {
        upstream.write_all(&rest).await.map_err(|e| e.to_string())?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

#[cfg(test)]
mod tests;
