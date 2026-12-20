// The proxy engine. Runs until the `stop` channel receives `true` (or its sender is dropped).
// Log lines go through a callback so both the GUI log tab and the terminal can show them.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rcgen::{DistinguishedName, DnType, IsCa, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::ca::CaIssuer;
use crate::config::Settings;

pub type Log = Arc<dyn Fn(String) + Send + Sync>;

const DOH: &str = "https://1.1.1.1/dns-query";

fn alpn() -> Vec<Vec<u8>> {
    vec![b"http/1.1".to_vec()]
}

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
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
        ]
    }
}

/// Issues a leaf certificate for whatever host the browser asks for, signed by the local CA.
#[derive(Debug)]
struct LeafCerts {
    issuer: Arc<CaIssuer>,
    cache: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl ResolvesServerCert for LeafCerts {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?.to_string();
        if let Some(c) = self.cache.lock().ok()?.get(&name) {
            return Some(c.clone());
        }
        let key = KeyPair::generate().ok()?;
        let mut params = rcgen::CertificateParams::new(vec![name.clone()]).ok()?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, &name);
        params.distinguished_name = dn;
        params.is_ca = IsCa::NoCa;
        let cert = params.signed_by(&key, &self.issuer).ok()?;
        let pkcs8 = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
        let sk = rustls::crypto::ring::sign::any_supported_type(
            &rustls::pki_types::PrivateKeyDer::Pkcs8(pkcs8),
        )
        .ok()?;
        let leaf = Arc::new(CertifiedKey::new(vec![cert.der().clone()], sk));
        self.cache.lock().ok()?.insert(name, leaf.clone());
        Some(leaf)
    }
}

fn doh_a(name: &str) -> Option<IpAddr> {
    let url = format!("{DOH}?name={name}&type=A");
    let v: serde_json::Value = ureq::get(&url)
        .set("accept", "application/dns-json")
        .timeout(Duration::from_secs(8))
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

fn verified_config() -> Arc<ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut cfg = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

fn noverify_config() -> Arc<ClientConfig> {
    let mut cfg = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

async fn tls_to(
    ip: IpAddr,
    port: u16,
    sni: &str,
    cfg: Arc<ClientConfig>,
) -> Option<tokio_rustls::client::TlsStream<TcpStream>> {
    let sock = tokio::time::timeout(
        Duration::from_secs(8),
        TcpStream::connect(SocketAddr::new(ip, port)),
    )
    .await
    .ok()?
    .ok()?;
    let name = ServerName::try_from(sni.to_string()).ok()?;
    tokio::time::timeout(Duration::from_secs(8), TlsConnector::from(cfg).connect(name, sock))
        .await
        .ok()?
        .ok()
}

/// Bind the listening socket synchronously so the caller can report errors (port in use, bad address).
pub fn bind(s: &Settings) -> Result<std::net::TcpListener, String> {
    let addr = SocketAddr::new(s.bind, s.port);
    let l = std::net::TcpListener::bind(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(l)
}

/// Serve until `stop` becomes true. The rustls crypto provider must already be installed.
pub async fn serve(
    listener: std::net::TcpListener,
    sni: String,
    issuer: CaIssuer,
    log: Log,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let listener = TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    let mut server_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(LeafCerts {
            issuer: Arc::new(issuer),
            cache: Mutex::new(HashMap::new()),
        }));
    server_cfg.alpn_protocols = alpn();
    let acceptor = TlsAcceptor::from(Arc::new(server_cfg));
    let normal = verified_config();
    let fallback = noverify_config();

    loop {
        tokio::select! {
            _ = stop.changed() => break,
            accepted = listener.accept() => {
                let (mut client, _) = match accepted {
                    Ok(x) => x,
                    Err(_) => continue,
                };
                let acc = acceptor.clone();
                let n = normal.clone();
                let f = fallback.clone();
                let b = sni.clone();
                let l = log.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle(&mut client, acc, n, f, &b, &l).await {
                        l(format!("conn: {e}"));
                    }
                });
            }
        }
    }
    Ok(())
}

async fn handle(
    client: &mut TcpStream,
    acceptor: TlsAcceptor,
    normal: Arc<ClientConfig>,
    fallback: Arc<ClientConfig>,
    benign: &str,
    log: &Log,
) -> Result<(), String> {
    let mut buf = vec![0u8; 16384];
    let n = client.read(&mut buf).await.map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(());
    }
    let head = String::from_utf8_lossy(&buf[..n]);
    let first = head.lines().next().unwrap_or("").trim();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("").to_string();

    if method == "CONNECT" {
        let authority = target.clone();
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap()),
            _ => (authority, 443),
        };
        let ip = tokio::task::spawn_blocking({
            let h = host.clone();
            move || doh_a(&h)
        })
        .await
        .ok()
        .flatten()
        .ok_or("DoH resolution failed")?;
        log(format!("CONNECT {host} -> {ip}"));

        // 1st attempt: honest SNI, real certificate validation.
        let upstream = match tls_to(ip, port, &host, normal).await {
            Some(s) => s,
            None => {
                // 2nd attempt: hide the SNI from DPI; the HTTP Host header still selects the site.
                log(format!("  direct SNI blocked, retrying with SNI={benign}"));
                tls_to(ip, port, benign, fallback)
                    .await
                    .ok_or("upstream TLS failed")?
            }
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|e| e.to_string())?;
        let mut browser = acceptor
            .accept(client)
            .await
            .map_err(|e| format!("client tls: {e}"))?;
        let mut upstream = upstream;
        tokio::io::copy_bidirectional(&mut browser, &mut upstream)
            .await
            .map_err(|e| e.to_string())?;
    } else if let Some(rest) = target.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        let path = rest.get(authority.len()..).unwrap_or("/");
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap()),
            _ => (authority.to_string(), 80),
        };
        let ip = tokio::task::spawn_blocking({
            let h = host.clone();
            move || doh_a(&h)
        })
        .await
        .ok()
        .flatten()
        .ok_or("DoH resolution failed")?;
        log(format!("HTTP {host}{path} -> {ip}"));
        let mut upstream = TcpStream::connect(SocketAddr::new(ip, port))
            .await
            .map_err(|e| e.to_string())?;
        upstream
            .write_all(&buf[..n])
            .await
            .map_err(|e| e.to_string())?;
        tokio::io::copy_bidirectional(client, &mut upstream)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        client
            .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
