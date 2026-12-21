// End-to-end tests of the proxy engine on loopback: a fake HTTPS origin, a fake plain TCP server,
// and clients that speak to zed exactly like a browser or tun2proxy would.

use std::sync::atomic::{AtomicUsize, Ordering};

use rustls::pki_types::pem::PemObject;
use tokio::net::TcpListener as TokioListener;

use super::*;

static INIT: std::sync::Once = std::sync::Once::new();
static CA_DIR_ID: AtomicUsize = AtomicUsize::new(0);
/// Tests run in parallel; two of them creating the CA at the same moment would make two different CAs.
static CA_LOCK: Mutex<()> = Mutex::new(());

fn setup_dir() {
    INIT.call_once(|| {
        let id = CA_DIR_ID.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("zed-test-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(crate::config::set_config_dir(dir));
    });
}

fn quiet_log() -> Log {
    Arc::new(|m: String| eprintln!("[zed] {m}"))
}

struct Running {
    addr: SocketAddr,
    stop: watch::Sender<bool>,
    ca_der: CertificateDer<'static>,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

/// Start zed on a free loopback port. `mitm_ports` replaces the default [443].
async fn start_zed(
    mitm_ports: Vec<u16>,
    map: Vec<(&'static str, IpAddr)>,
    benign: &str,
) -> Running {
    setup_dir();
    let (issuer, ca_path) = {
        let _g = CA_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::ca::load_ca().unwrap()
    };
    let pem = std::fs::read(ca_path).unwrap();
    let ca_der = CertificateDer::from_pem_slice(&pem).unwrap().into_owned();
    let listener = bind(&Settings {
        port: 0,
        ..Settings::default()
    })
    .unwrap();
    let addr = listener.local_addr().unwrap();
    let resolver: Resolver =
        Arc::new(move |name: &str| map.iter().find(|(n, _)| *n == name).map(|(_, ip)| *ip));
    let opts = Options {
        sni: benign.to_string(),
        mitm_ports,
        resolver,
        refuse_ips: vec![IpAddr::V4(std::net::Ipv4Addr::new(10, 215, 173, 2))],
    };
    let (tx, rx) = watch::channel(false);
    let task = tokio::spawn(serve_with(listener, opts, issuer, quiet_log(), rx));
    Running {
        addr,
        stop: tx,
        ca_der,
        task,
    }
}

impl Running {
    async fn shutdown(self) {
        self.stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("serve stops")
            .unwrap()
            .unwrap();
    }
}

/// Fake HTTPS origin with a self-signed certificate for `site.test` (so zed's verified attempt
/// fails and its fallback-SNI attempt is exercised). Records every SNI it sees.
#[derive(Debug)]
struct Recorder {
    key: Arc<CertifiedKey>,
    seen: Arc<Mutex<Vec<Option<String>>>>,
}
impl ResolvesServerCert for Recorder {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.seen
            .lock()
            .unwrap()
            .push(hello.server_name().map(|s| s.to_string()));
        Some(self.key.clone())
    }
}

struct Origin {
    port: u16,
    cert: CertificateDer<'static>,
    seen: Arc<Mutex<Vec<Option<String>>>>,
}

async fn start_origin() -> Origin {
    let ck = rcgen::generate_simple_self_signed(vec!["site.test".to_string()]).unwrap();
    let cert = ck.cert.der().clone();
    let sk =
        rustls::crypto::ring::sign::any_supported_type(&rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()),
        ))
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let resolver = Recorder {
        key: Arc::new(CertifiedKey::new(vec![cert.clone()], sk)),
        seen: seen.clone(),
    };
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
    cfg.alpn_protocols = alpn();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let l = TokioListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let a = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut t) = a.accept(s).await else { return };
                let mut buf = vec![0u8; 4096];
                let n = t.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = format!(
                    "hello from origin; you asked: {}",
                    req.lines().next().unwrap_or("")
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = t.write_all(resp.as_bytes()).await;
                let _ = t.shutdown().await;
            });
        }
    });
    Origin { port, cert, seen }
}

async fn send_connect(proxy: SocketAddr, target: &str) -> (TcpStream, String) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut got = Vec::new();
    let mut b = [0u8; 1];
    while !got.ends_with(b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut b))
            .await
            .expect("proxy answers")
            .unwrap();
        assert!(n > 0, "proxy closed before answering");
        got.push(b[0]);
    }
    (
        s,
        String::from_utf8_lossy(&got)
            .lines()
            .next()
            .unwrap_or("")
            .to_string(),
    )
}

fn client_cfg(trusted: &CertificateDer<'static>) -> Arc<ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(trusted.clone()).unwrap();
    let mut cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = alpn();
    Arc::new(cfg)
}

async fn https_get(
    stream: TcpStream,
    trusted: &CertificateDer<'static>,
    sni: &str,
) -> Result<String, String> {
    let mut t = TlsConnector::from(client_cfg(trusted))
        .connect(ServerName::try_from(sni.to_string()).unwrap(), stream)
        .await
        .map_err(|e| e.to_string())?;
    t.write_all(format!("GET /x HTTP/1.1\r\nHost: {sni}\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), t.read_to_end(&mut out)).await;
    Ok(String::from_utf8_lossy(&out).to_string())
}

const LO: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

#[tokio::test(flavor = "multi_thread")]
async fn https_is_decrypted_locally_and_falls_back_to_the_benign_sni() {
    let origin = start_origin().await;
    let zed = start_zed(vec![origin.port], vec![("site.test", LO)], "benign.example").await;

    let (s, status) = send_connect(zed.addr, &format!("site.test:{}", origin.port)).await;
    assert!(status.contains("200"), "status was {status}");
    let body = https_get(s, &zed.ca_der, "site.test")
        .await
        .expect("TLS with zed's CA works");
    assert!(body.contains("hello from origin"), "body: {body}");
    assert!(
        body.contains("GET /x"),
        "request reached the origin: {body}"
    );

    // The origin has a self-signed cert, so the honest attempt failed and zed retried with the benign SNI.
    let seen = origin.seen.lock().unwrap().clone();
    assert!(
        seen.contains(&Some("site.test".to_string())),
        "honest attempt: {seen:?}"
    );
    assert!(
        seen.contains(&Some("benign.example".to_string())),
        "fallback attempt: {seen:?}"
    );
    zed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn non_tls_ports_and_ip_literals_are_tunnelled_raw() {
    // A server that talks first (like SSH or SMTP) and then echoes.
    let l = TokioListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let _ = s.write_all(b"BANNER\n").await;
                let mut b = [0u8; 64];
                loop {
                    match s.read(&mut b).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            let _ = s.write_all(&b[..n]).await;
                        }
                    }
                }
            });
        }
    });
    let zed = start_zed(vec![443], vec![("echo.test", LO)], "benign.example").await;

    for target in [format!("127.0.0.1:{port}"), format!("echo.test:{port}")] {
        let (mut s, status) = send_connect(zed.addr, &target).await;
        assert!(status.contains("200"), "{target}: {status}");
        let mut banner = [0u8; 7];
        tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut banner))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            &banner, b"BANNER\n",
            "server-first protocols work through the tunnel"
        );
        s.write_all(b"ping").await.unwrap();
        let mut echo = [0u8; 4];
        tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut echo))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&echo, b"ping");
    }
    zed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn early_client_bytes_after_connect_are_not_lost() {
    // tun2proxy-style clients may send data right behind the CONNECT head.
    let l = TokioListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut s, _)) = l.accept().await else {
            return;
        };
        let mut b = [0u8; 5];
        if s.read_exact(&mut b).await.is_ok() {
            let _ = s.write_all(&b).await;
        }
    });
    let zed = start_zed(vec![443], vec![], "benign.example").await;
    let mut s = TcpStream::connect(zed.addr).await.unwrap();
    s.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\nhello").as_bytes())
        .await
        .unwrap();
    let mut got = vec![0u8; 256];
    let mut len = 0;
    let want = b"HTTP/1.1 200 Connection Established\r\n\r\nhello".len();
    while len < want {
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut got[len..]))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0);
        len += n;
    }
    assert!(String::from_utf8_lossy(&got[..len]).ends_with("\r\n\r\nhello"));
    zed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clients_that_reject_the_ca_are_passed_through_next_time() {
    let origin = start_origin().await;
    let zed = start_zed(vec![origin.port], vec![("site.test", LO)], "benign.example").await;
    let target = format!("site.test:{}", origin.port);

    // 1st connection: the client trusts only the origin's own cert, so it refuses zed's leaf.
    let (s, status) = send_connect(zed.addr, &target).await;
    assert!(status.contains("200"));
    assert!(
        https_get(s, &origin.cert, "site.test").await.is_err(),
        "zed's certificate must be refused"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    // 2nd connection: zed no longer interferes, the client talks to the real origin directly.
    let (s, status) = send_connect(zed.addr, &target).await;
    assert!(status.contains("200"));
    let body = https_get(s, &origin.cert, "site.test")
        .await
        .expect("direct TLS to the origin works");
    assert!(body.contains("hello from origin"), "body: {body}");
    zed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_http_is_rewritten_per_connection() {
    let l = TokioListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        let Ok((mut s, _)) = l.accept().await else {
            return;
        };
        let mut buf = vec![0u8; 4096];
        let n = s.read(&mut buf).await.unwrap_or(0);
        *seen2.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
        let _ = s
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await;
    });
    let zed = start_zed(vec![443], vec![("plain.test", LO)], "benign.example").await;
    let mut s = TcpStream::connect(zed.addr).await.unwrap();
    s.write_all(
        format!("GET http://plain.test:{port}/a/b?q=1 HTTP/1.1\r\nHost: plain.test:{port}\r\nProxy-Connection: keep-alive\r\nX-Keep: yes\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&out).ends_with("ok"));
    let req = seen.lock().unwrap().clone();
    assert!(
        req.starts_with("GET /a/b?q=1 HTTP/1.1\r\n"),
        "origin form: {req}"
    );
    assert!(
        req.contains("X-Keep: yes") && req.contains("Connection: close"),
        "{req}"
    );
    assert!(
        !req.to_ascii_lowercase().contains("proxy-connection"),
        "{req}"
    );
    zed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_addresses_fail_fast() {
    let zed = start_zed(vec![443], vec![], "benign.example").await;
    let t = Instant::now();
    let (_s, status) = send_connect(zed.addr, "10.215.173.2:853").await;
    assert!(status.contains("502"), "{status}");
    assert!(t.elapsed() < Duration::from_secs(2));
    zed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unresolvable_host_gets_502_and_stop_is_prompt() {
    let zed = start_zed(vec![443], vec![], "benign.example").await;
    let mut s = TcpStream::connect(zed.addr).await.unwrap();
    s.write_all(b"CONNECT nowhere.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out).starts_with("HTTP/1.1 502"),
        "{}",
        String::from_utf8_lossy(&out)
    );
    let t = Instant::now();
    zed.shutdown().await;
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn hostport_parsing() {
    assert_eq!(
        split_hostport("Example.COM:8443", 443),
        Some(("example.com".into(), 8443))
    );
    assert_eq!(
        split_hostport("example.com", 443),
        Some(("example.com".into(), 443))
    );
    assert_eq!(split_hostport("[::1]:80", 443), Some(("::1".into(), 80)));
    assert_eq!(split_hostport("[::1]", 443), Some(("::1".into(), 443)));
    assert_eq!(
        split_hostport("example.com.:443", 443),
        Some(("example.com".into(), 443))
    );
    assert_eq!(split_hostport("example.com:0", 443), None);
    assert_eq!(split_hostport("example.com:notaport", 443), None);
    assert_eq!(split_hostport("", 443), None);
}
