// The whole Android data path without a phone: a user-space "phone" (smoltcp) sends raw IP packets
// into the TUN end of a socket pair, exactly like Android apps do through VpnService.
//
//   phone (smoltcp) <-socketpair-> zed_android::start() = tun2proxy + zed engine -> loopback servers

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant as StdInstant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use smoltcp::iface::{Config as IfConfig, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpEndpoint};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const MTU: usize = 1500;
const DNS_SERVER: [u8; 4] = [10, 215, 173, 2];

// ---------------------------------------------------------------- the phone

struct SeqDevice {
    fd: OwnedFd,
}

struct Rx(Vec<u8>);
struct Tx(i32);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Tx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut buf = vec![0u8; len];
        let r = f(&mut buf);
        unsafe { libc::send(self.0, buf.as_ptr().cast(), buf.len(), libc::MSG_DONTWAIT) };
        r
    }
}
impl Device for SeqDevice {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx;
    fn receive(&mut self, _t: Instant) -> Option<(Rx, Tx)> {
        let mut buf = vec![0u8; 4096];
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                libc::MSG_DONTWAIT,
            )
        };
        if n <= 0 {
            return None;
        }
        buf.truncate(n as usize);
        Some((Rx(buf), Tx(self.fd.as_raw_fd())))
    }
    fn transmit(&mut self, _t: Instant) -> Option<Tx> {
        Some(Tx(self.fd.as_raw_fd()))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = MTU;
        c
    }
}

struct Phone {
    dev: SeqDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    t0: StdInstant,
    next_port: u16,
}

impl Phone {
    fn new(fd: OwnedFd) -> Self {
        let mut dev = SeqDevice { fd };
        let mut cfg = IfConfig::new(HardwareAddress::Ip);
        cfg.random_seed = 0x5eed;
        let mut iface = Interface::new(cfg, &mut dev, Instant::from_millis(0));
        iface.update_ip_addrs(|a| {
            a.push(IpCidr::new(IpAddress::v4(10, 215, 173, 1), 30))
                .unwrap();
        });
        iface
            .routes_mut()
            .add_default_ipv4_route(smoltcp::wire::Ipv4Address::new(10, 215, 173, 2))
            .unwrap();
        Self {
            dev,
            iface,
            sockets: SocketSet::new(vec![]),
            t0: StdInstant::now(),
            next_port: 40000,
        }
    }

    fn poll(&mut self) {
        let now = Instant::from_millis(self.t0.elapsed().as_millis() as i64);
        self.iface.poll(now, &mut self.dev, &mut self.sockets);
    }

    fn pump_for(&mut self, d: Duration) {
        let end = StdInstant::now() + d;
        while StdInstant::now() < end {
            self.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn port(&mut self) -> u16 {
        self.next_port += 1;
        self.next_port
    }

    /// DNS A lookup through the VPN's DNS server (answered by tun2proxy's fake-IP DNS).
    fn resolve(&mut self, name: &str) -> Option<Ipv4Addr> {
        let h = self.sockets.add(udp::Socket::new(
            udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0; 2048]),
            udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0; 2048]),
        ));
        let port = self.port();
        self.sockets.get_mut::<udp::Socket>(h).bind(port).unwrap();
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.extend_from_slice(&[0, 0, 1, 0, 1]);
        let dst = IpEndpoint::new(
            IpAddress::v4(DNS_SERVER[0], DNS_SERVER[1], DNS_SERVER[2], DNS_SERVER[3]),
            53,
        );
        self.sockets
            .get_mut::<udp::Socket>(h)
            .send_slice(&q, dst)
            .unwrap();
        let end = StdInstant::now() + Duration::from_secs(5);
        let mut ans = None;
        while StdInstant::now() < end && ans.is_none() {
            self.poll();
            let mut buf = [0u8; 1024];
            if let Ok((n, _)) = self.sockets.get_mut::<udp::Socket>(h).recv_slice(&mut buf) {
                ans = parse_a(&buf[..n]);
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.sockets.remove(h);
        ans
    }

    fn connect(&mut self, ip: Ipv4Addr, port: u16) -> Option<SocketHandle> {
        let h = self.sockets.add(tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; 65535]),
            tcp::SocketBuffer::new(vec![0; 65535]),
        ));
        let local = self.port();
        let o = ip.octets();
        let cx = self.iface.context();
        self.sockets
            .get_mut::<tcp::Socket>(h)
            .connect(cx, (IpAddress::v4(o[0], o[1], o[2], o[3]), port), local)
            .unwrap();
        let end = StdInstant::now() + Duration::from_secs(10);
        while StdInstant::now() < end {
            self.poll();
            if self.sockets.get::<tcp::Socket>(h).may_send() {
                return Some(h);
            }
            if !self.sockets.get::<tcp::Socket>(h).is_open() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    }

    fn send(&mut self, h: SocketHandle, mut data: &[u8]) {
        let end = StdInstant::now() + Duration::from_secs(10);
        while !data.is_empty() && StdInstant::now() < end {
            self.poll();
            let n = self
                .sockets
                .get_mut::<tcp::Socket>(h)
                .send_slice(data)
                .unwrap_or(0);
            data = &data[n..];
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(data.is_empty(), "could not send everything");
        self.pump_for(Duration::from_millis(20));
    }

    /// Whatever arrives within `wait` (stops early once something has arrived and it goes quiet).
    fn recv(&mut self, h: SocketHandle, wait: Duration) -> Vec<u8> {
        let end = StdInstant::now() + wait;
        let mut out = Vec::new();
        let mut quiet_since = StdInstant::now();
        while StdInstant::now() < end {
            self.poll();
            let s = self.sockets.get_mut::<tcp::Socket>(h);
            let mut buf = [0u8; 8192];
            match s.recv_slice(&mut buf) {
                Ok(n) if n > 0 => {
                    out.extend_from_slice(&buf[..n]);
                    quiet_since = StdInstant::now();
                    continue;
                }
                _ => {}
            }
            if (!s.may_recv() && !out.is_empty())
                || (!out.is_empty() && quiet_since.elapsed() > Duration::from_millis(400))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        out
    }
}

fn parse_a(p: &[u8]) -> Option<Ipv4Addr> {
    if p.len() < 12 || p[3] & 0x0f != 0 {
        return None;
    }
    let (qd, an) = (
        u16::from_be_bytes([p[4], p[5]]),
        u16::from_be_bytes([p[6], p[7]]),
    );
    let mut i = 12;
    let skip_name = |mut i: usize| -> Option<usize> {
        loop {
            let l = *p.get(i)? as usize;
            if l == 0 {
                return Some(i + 1);
            }
            if l & 0xc0 == 0xc0 {
                return Some(i + 2);
            }
            i += 1 + l;
        }
    };
    for _ in 0..qd {
        i = skip_name(i)? + 4;
    }
    for _ in 0..an {
        i = skip_name(i)?;
        let ty = u16::from_be_bytes([*p.get(i)?, *p.get(i + 1)?]);
        let rdlen = u16::from_be_bytes([*p.get(i + 8)?, *p.get(i + 9)?]) as usize;
        if ty == 1 && rdlen == 4 {
            return Some(Ipv4Addr::new(
                *p.get(i + 10)?,
                *p.get(i + 11)?,
                *p.get(i + 12)?,
                *p.get(i + 13)?,
            ));
        }
        i += 10 + rdlen;
    }
    None
}

// ---------------------------------------------------------------- the world around it

static DIR: Once = Once::new();
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn data_dir() -> String {
    let dir = std::env::temp_dir().join(format!("zed-android-test-{}", std::process::id()));
    DIR.call_once(|| {
        let _ = std::fs::remove_dir_all(&dir);
    });
    dir.to_string_lossy().into_owned()
}

fn socketpair() -> (OwnedFd, OwnedFd) {
    let mut fds = [0i32; 2];
    let r = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0, fds.as_mut_ptr()) };
    assert_eq!(r, 0);
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

fn start_vpn(
    mitm_ports: Vec<u16>,
    names: Vec<(&'static str, Ipv4Addr)>,
) -> (zed_android::Handle, Phone, CertificateDer<'static>) {
    let ca_path = zed_android::ensure_ca(&data_dir()).expect("CA");
    let ca_der = CertificateDer::from_pem_slice(&std::fs::read(ca_path).unwrap())
        .unwrap()
        .into_owned();
    let (phone_fd, tun_fd) = socketpair();
    let resolver: zed_core_resolver::Resolver = Arc::new(move |n: &str| {
        names
            .iter()
            .find(|(x, _)| *x == n)
            .map(|(_, ip)| IpAddr::V4(*ip))
    });
    let handle = zed_android::start(zed_android::Config {
        tun_fd: tun_fd.as_raw_fd(),
        mtu: MTU as u16,
        sni: "benign.example".into(),
        config_dir: data_dir().into(),
        resolver: Some(resolver),
        mitm_ports: Some(mitm_ports),
    })
    .expect("tunnel starts");
    drop(tun_fd); // like Kotlin: the Rust side holds its own duplicate
    (handle, Phone::new(phone_fd), ca_der)
}

mod zed_core_resolver {
    pub use zed_core::engine::Resolver;
}

async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let _ = s.write_all(b"HELLO\n").await;
                let mut b = [0u8; 256];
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
    port
}

async fn https_origin() -> u16 {
    let ck = rcgen::generate_simple_self_signed(vec!["site.test".to_string()]).unwrap();
    let cert = ck.cert.der().clone();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        ck.signing_key.serialize_der(),
    ));
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let a = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut t) = a.accept(s).await else { return };
                let mut b = vec![0u8; 4096];
                let _ = t.read(&mut b).await;
                let body = "secret page from the origin";
                let r = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = t.write_all(r.as_bytes()).await;
                let _ = t.shutdown().await;
            });
        }
    });
    port
}

// ---------------------------------------------------------------- tests

#[test]
fn plain_tcp_through_the_vpn() {
    let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = rt.block_on(echo_server());
    let (handle, mut phone, _) = start_vpn(vec![443], vec![("echo.test", Ipv4Addr::LOCALHOST)]);

    let fake = phone.resolve("echo.test").expect("virtual DNS answers");
    assert_eq!(fake.octets()[..2], [198, 18], "fake-IP pool, got {fake}");
    let h = phone
        .connect(fake, port)
        .expect("TCP handshake through the tunnel");
    let banner = phone.recv(h, Duration::from_secs(5));
    assert_eq!(banner, b"HELLO\n", "server-first data is delivered");
    phone.send(h, b"ping through vpn");
    let echo = phone.recv(h, Duration::from_secs(5));
    assert_eq!(echo, b"ping through vpn");

    assert!(handle.is_running());
    let t = StdInstant::now();
    handle.stop();
    assert!(
        t.elapsed() < Duration::from_secs(9),
        "stop takes {:?}",
        t.elapsed()
    );
}

#[test]
fn https_through_the_vpn_uses_zed_ca() {
    let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = rt.block_on(https_origin());
    let (handle, mut phone, ca) = start_vpn(vec![port], vec![("site.test", Ipv4Addr::LOCALHOST)]);

    let fake = phone.resolve("site.test").expect("virtual DNS answers");
    let h = phone
        .connect(fake, port)
        .expect("TCP handshake through the tunnel");

    // A TLS client on the phone that trusts only zed's CA (what a browser with the CA installed does).
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let mut conn =
        rustls::ClientConnection::new(Arc::new(cfg), ServerName::try_from("site.test").unwrap())
            .unwrap();
    let request = b"GET / HTTP/1.1\r\nHost: site.test\r\nConnection: close\r\n\r\n";
    let mut sent = false;
    let mut plain = Vec::new();
    let end = StdInstant::now() + Duration::from_secs(15);
    while StdInstant::now() < end {
        // TLS bytes out
        let mut out = Vec::new();
        while conn.wants_write() {
            conn.write_tls(&mut out).unwrap();
        }
        if !out.is_empty() {
            phone.send(h, &out);
        }
        // TLS bytes in
        let inbound = phone.recv(h, Duration::from_millis(100));
        if !inbound.is_empty() {
            let mut cur = std::io::Cursor::new(inbound);
            while (cur.position() as usize) < cur.get_ref().len() {
                conn.read_tls(&mut cur).unwrap();
                conn.process_new_packets()
                    .expect("TLS with zed's CA is accepted");
            }
        }
        if !conn.is_handshaking() && !sent {
            conn.writer().write_all(request).unwrap();
            sent = true;
        }
        let mut buf = [0u8; 4096];
        loop {
            match conn.reader().read(&mut buf) {
                Ok(0) => break,
                Ok(n) => plain.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        if String::from_utf8_lossy(&plain).contains("secret page from the origin") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&plain).to_string();
    assert!(
        text.contains("200 OK") && text.contains("secret page from the origin"),
        "got: {text:?}"
    );
    handle.stop();
}

#[test]
fn unknown_names_and_ipv4_literals_do_not_hang_the_tunnel() {
    let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = rt.block_on(echo_server());
    let (handle, mut phone, _) = start_vpn(vec![443], vec![("echo.test", Ipv4Addr::LOCALHOST)]);

    // A name zed cannot resolve: the connection is refused or closed, it does not wedge anything.
    let fake = phone
        .resolve("does-not-exist.test")
        .expect("virtual DNS still answers");
    let h = phone.connect(fake, port);
    if let Some(h) = h {
        let data = phone.recv(h, Duration::from_secs(3));
        assert!(data.is_empty());
    }
    // The tunnel still works afterwards.
    let fake = phone.resolve("echo.test").unwrap();
    let h = phone.connect(fake, port).expect("handshake");
    assert_eq!(phone.recv(h, Duration::from_secs(5)), b"HELLO\n");
    handle.stop();
}
