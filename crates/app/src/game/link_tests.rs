//! The native link over TLS (M9 N8b): `wss://` to a local TLS WebSocket
//! echo that uses a self-signed certificate made for these tests.

use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use super::{Link, LinkState, native};

// A synthetic certificate for 127.0.0.1 and localhost, valid for a hundred
// years, with its key. It signs nothing real and is trusted only by these
// tests (made with `openssl req -x509`, EC P-256).
const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBmDCCAT6gAwIBAgIUJ6B46nWoGHrm1oTkxrsl9FWlDKEwCgYIKoZIzj0EAwIw
FDESMBAGA1UEAwwJbG9jYWxob3N0MCAXDTI2MTAyMjEyMzkxNloYDzIxMjYwOTI4
MTIzOTE2WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggqhkjO
PQMBBwNCAARJTDXB7n3rtu3kojNUlIlsguA+iJTCiqVnFwm4FwElVVpI79Gza9Gd
rruueU8sjdvaXIOcQ+gFhawzSHSvBIAko2wwajAdBgNVHQ4EFgQU+649eOdgX6wM
3yu0fHQtJWAwFW4wHwYDVR0jBBgwFoAU+649eOdgX6wM3yu0fHQtJWAwFW4wGgYD
VR0RBBMwEYIJbG9jYWxob3N0hwR/AAABMAwGA1UdEwEB/wQCMAAwCgYIKoZIzj0E
AwIDSAAwRQIhAP0KxnyepIHUVqB5yAEt0G5oMACVsaRuhZrHsJcmU/l1AiBHUii4
MwJQP8+bWUcEuWjCTfZwA24AwNeEntqLH8Wi/w==
-----END CERTIFICATE-----
";
const KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgmz1Dt2gZziL8Y/Lr
7fAKwan6ffR3uCKlYgo9YOOvqhehRANCAARJTDXB7n3rtu3kojNUlIlsguA+iJTC
iqVnFwm4FwElVVpI79Gza9GdrruueU8sjdvaXIOcQ+gFhawzSHSvBIAk
-----END PRIVATE KEY-----
";

/// A TLS WebSocket server on a free port that echoes one binary message,
/// then closes. Returns its port and thread.
fn echo_server(ping_after_idle: bool) -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().expect("an address").port();
    let cert = CertificateDer::from_pem_slice(CERT.as_bytes()).expect("a certificate");
    let key = PrivateKeyDer::from_pem_slice(KEY.as_bytes()).expect("a key");
    let config = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("a server configuration"),
    );
    let thread = std::thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("a client");
        if ping_after_idle {
            tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        }
        let tls = rustls::StreamOwned::new(
            rustls::ServerConnection::new(config).expect("a connection"),
            tcp,
        );
        // A client that does not trust the certificate fails the handshake.
        let Ok(mut ws) = tungstenite::accept(tls) else {
            return;
        };
        if ping_after_idle {
            use tungstenite::{Bytes, Message};
            // Exceed the final idle threshold. Only the ping can wake
            // this link until its pong has reached the server over TLS.
            std::thread::sleep(Duration::from_millis(1100));
            let payload = Bytes::from_static(b"idle ping");
            ws.send(Message::Ping(payload.clone())).unwrap();
            assert_eq!(ws.read().unwrap(), Message::Pong(payload));
            ws.send(Message::Binary(Bytes::from_static(b"awake")))
                .unwrap();
        }
        if let Ok(msg) = ws.read() {
            let _ = ws.send(msg);
        }
        let _ = ws.close(None);
        let _ = ws.flush();
    });
    (port, thread)
}

fn wait_for(link: &mut Box<dyn Link>) -> Result<Vec<u8>, LinkState> {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Some(m) = link.recv() {
            return Ok(m);
        }
        if let LinkState::Closed(why) = link.state() {
            return Err(LinkState::Closed(why));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(link.state())
}

fn trusted_link(port: u16) -> Box<dyn Link> {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(CERT.as_bytes()).expect("a certificate"))
        .expect("a trusted certificate");
    let config = Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    native::connect_with(&format!("wss://localhost:{port}/"), Some(config))
}

#[test]
fn an_idle_tls_link_answers_ping_before_the_next_binary_message() {
    let (port, server) = echo_server(true);
    let mut link = trusted_link(port);
    assert_eq!(wait_for(&mut link), Ok(b"awake".to_vec()));
    link.send(b"after idle".to_vec());
    assert_eq!(wait_for(&mut link), Ok(b"after idle".to_vec()));
    link.close();
    server.join().expect("the server ends");
}

#[test]
fn a_wss_link_to_a_server_it_trusts_carries_messages_both_ways() {
    let (port, server) = echo_server(false);
    let mut link = trusted_link(port);
    link.send(b"GL over tls".to_vec());
    assert_eq!(wait_for(&mut link), Ok(b"GL over tls".to_vec()));
    link.close();
    server.join().expect("the server ends");
}

/// #501: a signal that interrupts a read (EINTR) is waited out like the
/// poll timeout, never the end of the link.
#[test]
fn an_interrupted_read_is_tried_again() {
    use std::io::ErrorKind;
    assert!(native::retryable(ErrorKind::WouldBlock));
    assert!(native::retryable(ErrorKind::TimedOut));
    assert!(native::retryable(ErrorKind::Interrupted));
    assert!(!native::retryable(ErrorKind::ConnectionReset));
}

/// #501: an IPv6 literal connects without its brackets.
#[test]
fn an_ipv6_relay_address_loses_its_brackets() {
    use tungstenite::client::IntoClientRequest;
    let at = |url: &str| native::host_port(&url.into_client_request().expect("a request"));
    assert_eq!(at("wss://[::1]:8787/").ok(), Some(("::1".to_owned(), 8787)));
    assert_eq!(at("ws://[::1]/").ok(), Some(("::1".to_owned(), 80)));
    assert_eq!(
        at("wss://relay.example/").ok(),
        Some(("relay.example".to_owned(), 443))
    );
}

/// #501: a close frame with no reason still says why.
#[test]
fn a_close_with_no_reason_says_the_relay_closed() {
    use tungstenite::protocol::CloseFrame;
    use tungstenite::protocol::frame::coding::CloseCode;
    let empty = Some(CloseFrame {
        code: CloseCode::Normal,
        reason: "".into(),
    });
    assert_eq!(
        native::close_reason(empty),
        "the relay closed the connection"
    );
    assert_eq!(
        native::close_reason(None),
        "the relay closed the connection"
    );
    let full = Some(CloseFrame {
        code: CloseCode::Normal,
        reason: "full".into(),
    });
    assert_eq!(native::close_reason(full), "full");
}

/// #501: a relay that takes the connection and never answers the
/// handshake cannot hold the link: closing it ends it.
#[test]
fn closing_a_link_whose_handshake_stalls_ends_it() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().expect("an address").port();
    let (accepted, took) = std::sync::mpsc::channel();
    let (done, finish) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        // Takes the connection, says nothing until the test ends.
        let held = listener.accept().expect("a client");
        let _ = accepted.send(());
        let _ = finish.recv();
        drop(held);
    });
    let mut link = native::connect(&format!("ws://127.0.0.1:{port}/"));
    took.recv_timeout(Duration::from_secs(10))
        .expect("the link connects");
    assert_eq!(link.state(), LinkState::Connecting);
    link.close();
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end && link.state() == LinkState::Connecting {
        std::thread::sleep(Duration::from_millis(5));
    }
    let state = link.state();
    let _ = done.send(());
    server.join().expect("the server ends");
    assert!(
        matches!(state, LinkState::Closed(_)),
        "still {state:?} after the close"
    );
}

/// #501: a relay that never answers the handshake is given up when the
/// time to open runs out, without a close.
#[test]
fn a_handshake_that_never_comes_runs_out_of_time() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().expect("an address").port();
    let (done, finish) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let held = listener.accept().expect("a client");
        let _ = finish.recv();
        drop(held);
    });
    let mut link = native::connect_within(
        &format!("ws://127.0.0.1:{port}/"),
        None,
        Duration::from_millis(200),
    );
    let got = wait_for(&mut link);
    let _ = done.send(());
    server.join().expect("the server ends");
    match got {
        Err(LinkState::Closed(why)) => assert!(why.contains("in time"), "{why}"),
        other => panic!("expected the time to run out, got {other:?}"),
    }
}

#[test]
fn a_wss_link_refuses_a_certificate_the_system_does_not_trust() {
    let (port, server) = echo_server(false);
    // The ordinary link checks against the system's roots, which do not
    // hold the test certificate.
    let mut link = native::connect(&format!("wss://localhost:{port}/"));
    link.send(b"never arrives".to_vec());
    match wait_for(&mut link) {
        Err(LinkState::Closed(why)) => {
            assert!(why.contains("cannot reach the relay"), "{why}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    server.join().expect("the server ends");
}

#[test]
fn poll_timeout_backs_off_when_idle_and_stays_fast_when_active() {
    assert_eq!(
        native::poll_timeout(Duration::ZERO),
        Duration::from_millis(2)
    );
    assert_eq!(
        native::poll_timeout(Duration::from_millis(249)),
        Duration::from_millis(2)
    );
    assert_eq!(
        native::poll_timeout(Duration::from_millis(250)),
        Duration::from_millis(8)
    );
    assert_eq!(
        native::poll_timeout(Duration::from_millis(500)),
        Duration::from_millis(16)
    );
    assert_eq!(
        native::poll_timeout(Duration::from_millis(1_000)),
        Duration::from_millis(32)
    );
    assert_eq!(
        native::poll_timeout(Duration::from_secs(60)),
        Duration::from_millis(32)
    );
}

#[test]
fn an_idle_link_recovers_when_traffic_resumes() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().expect("an address").port();
    let server = std::thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("a client");
        let mut ws = tungstenite::accept(tcp).expect("ws accept");
        for _ in 0..2 {
            if let Ok(msg) = ws.read() {
                let _ = ws.send(msg);
            }
        }
        let _ = ws.close(None);
        let _ = ws.flush();
    });
    let mut link = native::connect(&format!("ws://127.0.0.1:{port}/"));
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end && link.state() == LinkState::Connecting {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(link.state(), LinkState::Open);
    // Stay idle long enough to enter backoff (> 250 ms), then send and receive.
    std::thread::sleep(Duration::from_millis(300));
    link.send(b"after-idle-1".to_vec());
    assert_eq!(wait_for(&mut link), Ok(b"after-idle-1".to_vec()));
    link.send(b"after-idle-2".to_vec());
    assert_eq!(wait_for(&mut link), Ok(b"after-idle-2".to_vec()));
    link.close();
    server.join().expect("the server ends");
}

mod open_loop {
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::io::ErrorKind;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use tungstenite::protocol::CloseFrame;
    use tungstenite::{Error, Message};

    use super::native::{Command, LinkIo, run_open};

    const MS_2: Duration = Duration::from_millis(2);
    const MS_8: Duration = Duration::from_millis(8);
    const MS_16: Duration = Duration::from_millis(16);
    const MS_32: Duration = Duration::from_millis(32);

    type ReadStep = Box<dyn FnOnce(&Cell<Instant>, Duration) -> Result<Message, Error>>;

    #[derive(Debug, PartialEq, Eq)]
    enum IoEvent {
        SetReadTimeout(Duration),
        Read { timeout: Duration },
        Send(Vec<u8>),
        Flush,
        Close,
    }

    struct FakeIo {
        clock: Rc<Cell<Instant>>,
        current_timeout: Duration,
        reads: VecDeque<ReadStep>,
        sends: VecDeque<Result<(), Error>>,
        flushes: VecDeque<Result<(), Error>>,
        events: Vec<IoEvent>,
    }

    impl FakeIo {
        fn new(clock: Rc<Cell<Instant>>) -> Self {
            Self {
                clock,
                current_timeout: MS_2,
                reads: VecDeque::new(),
                sends: VecDeque::new(),
                flushes: VecDeque::new(),
                events: Vec::new(),
            }
        }

        fn push_read(
            &mut self,
            step: impl FnOnce(&Cell<Instant>, Duration) -> Result<Message, Error> + 'static,
        ) {
            self.reads.push_back(Box::new(step));
        }

        fn push_idle_wait(&mut self, kind: ErrorKind) {
            self.push_read(move |clock, timeout| {
                clock.set(clock.get() + timeout);
                Err(io_err(kind))
            });
        }

        fn push_advance(&mut self, delta: Duration, result: Result<Message, Error>) {
            self.push_read(move |clock, _| {
                clock.set(clock.get() + delta);
                result
            });
        }

        fn timeout_changes(&self) -> Vec<Duration> {
            self.events
                .iter()
                .filter_map(|e| match *e {
                    IoEvent::SetReadTimeout(d) => Some(d),
                    _ => None,
                })
                .collect()
        }

        fn read_timeouts(&self) -> Vec<Duration> {
            self.events
                .iter()
                .filter_map(|e| match *e {
                    IoEvent::Read { timeout } => Some(timeout),
                    _ => None,
                })
                .collect()
        }

        fn flush_count(&self) -> usize {
            self.events
                .iter()
                .filter(|e| matches!(e, IoEvent::Flush))
                .count()
        }

        fn sent_payloads(&self) -> Vec<Vec<u8>> {
            self.events
                .iter()
                .filter_map(|e| match e {
                    IoEvent::Send(bytes) => Some(bytes.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    impl LinkIo for FakeIo {
        fn set_read_timeout(&mut self, timeout: Duration) -> std::io::Result<()> {
            self.current_timeout = timeout;
            self.events.push(IoEvent::SetReadTimeout(timeout));
            Ok(())
        }

        fn read(&mut self) -> Result<Message, Error> {
            self.events.push(IoEvent::Read {
                timeout: self.current_timeout,
            });
            let step = self
                .reads
                .pop_front()
                .expect("fake socket ran out of scripted reads");
            step(&self.clock, self.current_timeout)
        }

        fn send(&mut self, msg: Message) -> Result<(), Error> {
            self.events.push(IoEvent::Send(msg.into_data().to_vec()));
            self.sends.pop_front().unwrap_or(Ok(()))
        }

        fn flush(&mut self) -> Result<(), Error> {
            self.events.push(IoEvent::Flush);
            self.flushes.pop_front().unwrap_or(Ok(()))
        }

        fn close(&mut self, _frame: Option<CloseFrame>) -> Result<(), Error> {
            self.events.push(IoEvent::Close);
            Ok(())
        }
    }

    fn io_err(kind: ErrorKind) -> Error {
        Error::Io(std::io::Error::new(kind, "synthetic"))
    }

    fn binary(bytes: &[u8]) -> Result<Message, Error> {
        Ok(Message::Binary(bytes.to_vec().into()))
    }

    #[test]
    fn backoff_transitions_exact_tiers_without_redundant_sets_and_resets_on_traffic() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (to_cmd, commands) = mpsc::channel();
        let (deliver, from_deliver) = mpsc::channel();

        // Walk every boundary: 0 -> 249 (2ms), 250 -> 499 (8ms), 500 -> 999 (16ms),
        // 1000 -> 6000 (32ms), then reset via inbound Binary.
        io.push_advance(
            Duration::from_millis(249),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::from_millis(1), Err(io_err(ErrorKind::WouldBlock)));
        io.push_advance(
            Duration::from_millis(249),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::from_millis(1), Err(io_err(ErrorKind::WouldBlock)));
        io.push_advance(
            Duration::from_millis(499),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::from_millis(1), Err(io_err(ErrorKind::WouldBlock)));
        io.push_advance(
            Duration::from_millis(5_000),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::ZERO, binary(b"inbound-wake"));

        // Stay active (2ms, no redundant set), then back off through all tiers again.
        io.push_advance(
            Duration::from_millis(100),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(
            Duration::from_millis(150),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(
            Duration::from_millis(250),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(
            Duration::from_millis(500),
            Err(io_err(ErrorKind::WouldBlock)),
        );

        // At 32ms backoff, queue outbound Command::Send so the next iteration resets to 2ms.
        let tx = to_cmd.clone();
        io.push_read(move |_, _| {
            tx.send(Command::Send(b"outbound-wake".to_vec()))
                .expect("command channel open");
            Err(io_err(ErrorKind::WouldBlock))
        });
        io.push_advance(
            Duration::from_millis(50),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "the connection closed");
        assert_eq!(
            io.timeout_changes(),
            vec![MS_8, MS_16, MS_32, MS_2, MS_8, MS_16, MS_32, MS_2]
        );
        assert_eq!(
            io.read_timeouts(),
            vec![
                MS_2, MS_2, MS_8, MS_8, MS_16, MS_16, MS_32, MS_32, MS_2, MS_2, MS_8, MS_16, MS_32,
                MS_2, MS_2,
            ]
        );
        assert_eq!(io.flush_count(), 0);
        assert_eq!(io.sent_payloads(), vec![b"outbound-wake".to_vec()]);
        assert_eq!(from_deliver.try_recv(), Ok(b"inbound-wake".to_vec()));
        assert!(from_deliver.try_recv().is_err());
    }

    #[test]
    fn repeated_idle_timeouts_never_flush_when_nothing_is_pending() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (_to_cmd, commands) = mpsc::channel();
        let (deliver, _from_deliver) = mpsc::channel();

        // Advance using the socket's actual read timeout across 250 idle polls
        // mixing WouldBlock and TimedOut so we traverse every tier and stay at 32ms.
        for i in 0..250 {
            let kind = if i % 2 == 0 {
                ErrorKind::WouldBlock
            } else {
                ErrorKind::TimedOut
            };
            io.push_idle_wait(kind);
        }
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "the connection closed");
        assert_eq!(io.timeout_changes(), vec![MS_8, MS_16, MS_32]);
        assert_eq!(io.flush_count(), 0);
    }

    #[test]
    fn interrupted_write_flushes_immediately_before_uninterrupted_inbound_reads() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (to_cmd, commands) = mpsc::channel();
        let (deliver, from_deliver) = mpsc::channel();

        to_cmd
            .send(Command::Send(b"ninebytes".to_vec()))
            .expect("command queued");
        io.sends.push_back(Err(io_err(ErrorKind::Interrupted)));
        io.flushes.push_back(Ok(()));

        for i in 0u16..500 {
            io.push_advance(Duration::ZERO, binary(&i.to_le_bytes()));
        }
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "the connection closed");
        // Pending write is flushed immediately after send, before the very first read.
        assert_eq!(
            &io.events[..3],
            &[
                IoEvent::Send(b"ninebytes".to_vec()),
                IoEvent::Flush,
                IoEvent::Read { timeout: MS_2 },
            ]
        );
        assert_eq!(io.flush_count(), 1);
        assert!(io.timeout_changes().is_empty());

        let delivered: Vec<Vec<u8>> = from_deliver.try_iter().collect();
        assert_eq!(delivered.len(), 500);
        for (i, payload) in delivered.iter().enumerate() {
            assert_eq!(payload, &(i as u16).to_le_bytes());
        }
    }

    #[test]
    fn interrupted_flush_retries_on_next_iteration_under_uninterrupted_inbound_reads() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (to_cmd, commands) = mpsc::channel();
        let (deliver, from_deliver) = mpsc::channel();

        // Enter 32ms backoff first, then trigger an interrupted write whose first
        // flush retry also returns Interrupted before succeeding on the next iteration.
        io.push_advance(
            Duration::from_millis(1_000),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        let tx = to_cmd.clone();
        io.push_read(move |_, _| {
            tx.send(Command::Send(b"retry-999".to_vec()))
                .expect("command channel open");
            Err(io_err(ErrorKind::WouldBlock))
        });

        io.sends.push_back(Err(io_err(ErrorKind::Interrupted)));
        io.flushes.push_back(Err(io_err(ErrorKind::Interrupted)));
        io.flushes.push_back(Ok(()));

        for i in 0u16..500 {
            io.push_advance(Duration::ZERO, binary(&i.to_le_bytes()));
        }
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "the connection closed");
        assert_eq!(
            &io.events[..8],
            &[
                IoEvent::Read { timeout: MS_2 },
                IoEvent::SetReadTimeout(MS_32),
                IoEvent::Read { timeout: MS_32 },
                IoEvent::Send(b"retry-999".to_vec()),
                IoEvent::Flush, // Interrupted -> stays pending
                IoEvent::SetReadTimeout(MS_2),
                IoEvent::Read { timeout: MS_2 }, // inbound msg 0
                IoEvent::Flush,                  // Retried before inbound msg 1 -> Ok(())
            ]
        );
        assert_eq!(io.events[8], IoEvent::Read { timeout: MS_2 });
        assert_eq!(io.flush_count(), 2);

        let delivered: Vec<Vec<u8>> = from_deliver.try_iter().collect();
        assert_eq!(delivered.len(), 500);
        for (i, payload) in delivered.iter().enumerate() {
            assert_eq!(payload, &(i as u16).to_le_bytes());
        }
    }

    #[test]
    fn ping_flushes_and_resets_idle_backoff() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (_to_cmd, commands) = mpsc::channel();
        let (deliver, _from_deliver) = mpsc::channel();

        io.push_advance(
            Duration::from_millis(1_000),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::ZERO, Ok(Message::Ping(b"ping".to_vec().into())));
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "the connection closed");
        assert_eq!(
            io.events,
            vec![
                IoEvent::Read { timeout: MS_2 },
                IoEvent::SetReadTimeout(MS_32),
                IoEvent::Read { timeout: MS_32 },
                IoEvent::Flush,
                IoEvent::SetReadTimeout(MS_2),
                IoEvent::Read { timeout: MS_2 },
            ]
        );
    }

    #[test]
    fn ping_whose_flush_is_interrupted_retries_before_next_read() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (_to_cmd, commands) = mpsc::channel();
        let (deliver, from_deliver) = mpsc::channel();

        io.flushes.push_back(Err(io_err(ErrorKind::Interrupted)));
        io.flushes.push_back(Ok(()));

        io.push_advance(
            Duration::from_millis(1_000),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::ZERO, Ok(Message::Ping(b"ping".to_vec().into())));
        io.push_advance(Duration::ZERO, binary(b"after-ping"));
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "the connection closed");
        assert_eq!(
            io.events,
            vec![
                IoEvent::Read { timeout: MS_2 },
                IoEvent::SetReadTimeout(MS_32),
                IoEvent::Read { timeout: MS_32 },
                IoEvent::Flush, // Ping flush interrupted -> needs_flush = true
                IoEvent::Flush, // Pre-read retry succeeds before next read
                IoEvent::SetReadTimeout(MS_2),
                IoEvent::Read { timeout: MS_2 },
                IoEvent::Read { timeout: MS_2 },
            ]
        );
        assert_eq!(from_deliver.try_recv(), Ok(b"after-ping".to_vec()));
    }

    #[test]
    fn command_close_restores_short_timeout_before_draining_close_frames() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (to_cmd, commands) = mpsc::channel();
        let (deliver, _from_deliver) = mpsc::channel();

        io.push_advance(
            Duration::from_millis(1_000),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        let tx = to_cmd.clone();
        io.push_read(move |_, _| {
            tx.send(Command::Close).expect("command channel open");
            Err(io_err(ErrorKind::WouldBlock))
        });
        // Close drain reads: two retryable timeouts then ConnectionClosed.
        io.push_advance(Duration::ZERO, Err(io_err(ErrorKind::WouldBlock)));
        io.push_advance(Duration::ZERO, Err(io_err(ErrorKind::TimedOut)));
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "closed");
        assert_eq!(
            io.events,
            vec![
                IoEvent::Read { timeout: MS_2 },
                IoEvent::SetReadTimeout(MS_32),
                IoEvent::Read { timeout: MS_32 },
                IoEvent::SetReadTimeout(MS_2),
                IoEvent::Close,
                IoEvent::Read { timeout: MS_2 },
                IoEvent::Read { timeout: MS_2 },
                IoEvent::Read { timeout: MS_2 },
            ]
        );
    }

    #[test]
    fn deliver_disconnect_restores_short_timeout_before_draining_close_frames() {
        let clock = Rc::new(Cell::new(Instant::now()));
        let mut io = FakeIo::new(Rc::clone(&clock));
        let (_to_cmd, commands) = mpsc::channel();
        let (deliver, from_deliver) = mpsc::channel();
        drop(from_deliver);

        io.push_advance(
            Duration::from_millis(1_000),
            Err(io_err(ErrorKind::WouldBlock)),
        );
        io.push_advance(Duration::ZERO, binary(b"nobody-listening"));
        io.push_advance(Duration::ZERO, Err(io_err(ErrorKind::WouldBlock)));
        io.push_advance(Duration::ZERO, Err(Error::ConnectionClosed));

        let mut now = || clock.get();
        let end = run_open(&mut io, Vec::new(), &commands, &deliver, &mut now);

        assert_eq!(end, "closed");
        assert_eq!(
            io.events,
            vec![
                IoEvent::Read { timeout: MS_2 },
                IoEvent::SetReadTimeout(MS_32),
                IoEvent::Read { timeout: MS_32 },
                IoEvent::SetReadTimeout(MS_2),
                IoEvent::Close,
                IoEvent::Read { timeout: MS_2 },
                IoEvent::Read { timeout: MS_2 },
            ]
        );
    }
}
