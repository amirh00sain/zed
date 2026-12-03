// browserproxy - local HTTP/HTTPS proxy with DoH resolution and an
// SNI-shielding fallback. Runs as a normal user, no root, no kernel changes.
//
// Browser setup: HTTP/HTTPS proxy = 127.0.0.1:8080
// Then import ~/.config/browserproxy/ca.crt.pem as a trusted CA in the browser
// (HTTPS is intercepted locally so the SNI can be swapped on the upstream leg).
//
// Why the SNI swap: on this network TLS to a Google IP is reset only when the
// ClientHello says "youtube.com". Saying "google.com" while the HTTP Host
// header still says "youtube.com" serves the real YouTube page (verified).

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rcgen::{BasicConstraints, DistinguishedName, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::server::ClientHello;
use rustls::server::ResolvesServerCert;
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError,
             SignatureScheme, sign::CertifiedKey};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const DOH: &str = "https://1.1.1.1/dns-query";
fn alpn() -> Vec<Vec<u8>> { vec![b"http/1.1".to_vec()] }

#[derive(Debug)]
struct NoVerify;
impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self, _end: &CertificateDer<'_>, _inter: &[CertificateDer<'_>], _name: &ServerName<'_>,
        _ocsp: &[u8], _now: rustls::pki_types::UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self, _msg: &[u8], _cert: &CertificateDer<'_>, _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self, _msg: &[u8], _cert: &CertificateDer<'_>, _dss: &DigitallySignedStruct,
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

fn ca_paths() -> (PathBuf, PathBuf) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    let dir = PathBuf::from(home).join(".config").join("browserproxy");
    fs::create_dir_all(&dir).expect("cannot create config dir");
    (dir.join("ca.crt.pem"), dir.join("ca.key.pem"))
}

fn load_ca() -> (Issuer<'static, KeyPair>, String) {
    let (cert_path, key_path) = ca_paths();
    if let (Ok(cert_pem), Ok(key_pem)) = (fs::read_to_string(&cert_path), fs::read_to_string(&key_path)) {
        let key = KeyPair::from_pem(&key_pem).expect("bad saved CA key");
        let issuer = Issuer::from_ca_cert_pem(&cert_pem, key).expect("bad saved CA cert");
        return (issuer, cert_path.display().to_string());
    }
    let key = KeyPair::generate().expect("keygen");
    let mut params = rcgen::CertificateParams::new(vec!["BrowserProxy Local CA".to_string()])
        .expect("ca params");
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "BrowserProxy Local CA");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let cert = params.self_signed(&key).expect("self sign");
    fs::write(&cert_path, cert.pem()).expect("write ca cert");
    fs::write(&key_path, key.serialize_pem()).expect("write ca key");
    let issuer = Issuer::new(params, key);
    (issuer, cert_path.display().to_string())
}

#[derive(Debug)]
struct LeafCerts {
    issuer: Arc<Issuer<'static, KeyPair>>,
    cache: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl ResolvesServerCert for LeafCerts {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?.to_string();
        if let Some(c) = self.cache.lock().unwrap().get(&name) {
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
            &rustls::pki_types::PrivateKeyDer::Pkcs8(pkcs8)
        ).ok()?;
        let leaf = Arc::new(CertifiedKey::new(vec![cert.der().clone()], sk));
        self.cache.lock().unwrap().insert(name, leaf.clone());
        Some(leaf)
    }
}

fn doh_a(name: &str) -> Option<IpAddr> {
    let url = format!("{DOH}?name={name}&type=A");
    let v: serde_json::Value = ureq::get(&url)
        .set("accept", "application/dns-json")
        .timeout(std::time::Duration::from_secs(8))
        .call().ok()?
        .into_json().ok()?;
    v.get("Answer").and_then(|a| a.as_array())?.iter()
        .filter(|x| x.get("type").and_then(|t| t.as_u64()) == Some(1))
        .filter_map(|x| x.get("data")?.as_str()?.parse().ok())
        .next()
}

fn verified_config() -> Arc<ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut cfg = ClientConfig::builder()
        .with_root_certificates(roots).with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

fn noverify_config() -> Arc<ClientConfig> {
    let mut cfg = ClientConfig::builder()
        .dangerous().with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

async fn tls_to(ip: IpAddr, port: u16, sni: &str, cfg: Arc<ClientConfig>)
    -> Option<tokio_rustls::client::TlsStream<TcpStream>>
{
    let sock = tokio::time::timeout(
        std::time::Duration::from_secs(8), TcpStream::connect(SocketAddr::new(ip, port))
    ).await.ok()?.ok()?;
    let name = ServerName::try_from(sni.to_string()).ok()?;
    tokio::time::timeout(
        std::time::Duration::from_secs(8),
        TlsConnector::from(cfg).connect(name, sock),
    ).await.ok()?.ok()
}

#[tokio::main]
async fn main() {
    rustls::crypto::ring::default_provider().install_default().expect("crypto provider");
    let args: Vec<String> = std::env::args().collect();
    let port: u16 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8080);
    let benign: String = args.get(2).cloned().unwrap_or_else(|| "google.com".to_string());

    let (issuer, ca_path) = load_ca();
    println!("browserproxy: listening on 127.0.0.1:{port}");
    println!("CA certificate to import in the browser: {ca_path}");
    println!("benign fallback SNI: {benign}");
    println!("set browser HTTP+HTTPS proxy to 127.0.0.1:{port}\n");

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

    let listener = TcpListener::bind(("127.0.0.1", port)).await.expect("bind failed");
    loop {
        let (mut client, _) = match listener.accept().await { Ok(x) => x, Err(_) => continue };
        let acc = acceptor.clone();
        let n = normal.clone();
        let f = fallback.clone();
        let b = benign.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(&mut client, acc, n, f, &b).await {
                eprintln!("conn: {e}");
            }
        });
    }
}

async fn handle(
    client: &mut TcpStream,
    acceptor: TlsAcceptor,
    normal: Arc<ClientConfig>,
    fallback: Arc<ClientConfig>,
    benign: &str,
) -> Result<(), String> {
    let mut buf = vec![0u8; 16384];
    let n = client.read(&mut buf).await.map_err(|e| e.to_string())?;
    if n == 0 { return Ok(()); }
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
            let h = host.clone(); move || doh_a(&h)
        }).await.ok().flatten().ok_or("DoH resolution failed")?;
        println!("CONNECT {host} -> {ip}");

        // 1st attempt: honest SNI, real certificate validation.
        let upstream = match tls_to(ip, port, &host, normal).await {
            Some(s) => s,
            None => {
                // 2nd attempt: hide SNI from DPI; HTTP Host still selects the site.
                println!("  direct SNI blocked, retrying with SNI={benign}");
                tls_to(ip, port, benign, fallback).await.ok_or("upstream TLS failed")?
            }
        };
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await.map_err(|e| e.to_string())?;
        let mut browser = acceptor.accept(client).await.map_err(|e| format!("client tls: {e}"))?;
        let mut upstream = upstream;
        tokio::io::copy_bidirectional(&mut browser, &mut upstream)
            .await.map_err(|e| e.to_string())?;
    } else if target.starts_with("http://") {
        let rest = &target[7..];
        let authority = rest.split('/').next().unwrap_or("");
        let path = rest.get(authority.len()..).unwrap_or("/");
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap()),
            _ => (authority.to_string(), 80),
        };
        let ip = tokio::task::spawn_blocking({
            let h = host.clone(); move || doh_a(&h)
        }).await.ok().flatten().ok_or("DoH resolution failed")?;
        println!("HTTP {host}{path} -> {ip}");
        let mut upstream = TcpStream::connect(SocketAddr::new(ip, port))
            .await.map_err(|e| e.to_string())?;
        upstream.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
        tokio::io::copy_bidirectional(client, &mut upstream)
            .await.map_err(|e| e.to_string())?;
    } else {
        client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .await.map_err(|e| e.to_string())?;
    }
    Ok(())
}
