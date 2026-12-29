//! The client's connection to the room: reliable binary messages,
//! in order, both ways. The lobby's messages (`glasnost_net::lobby::wire`,
//! magic `GL`) and the lockstep's (`glasnost_net::wire`, magic `GN`) share
//! one link; the client tells them apart by the magic.
//!
//! A link never blocks the caller: [`Link::send`] queues, [`Link::recv`]
//! takes what has arrived. Natively ([`native`]) a tungstenite socket runs
//! on its own thread. The web platform offers a WebSocket through
//! [`Connect`] and WebRTC browser rooms through [`BrowserConnect`]. The
//! client moves bytes between a link and its `glasnost_net::Session`,
//! which has no I/O of its own. Our own netcode.

/// Where a link is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// Opening a socket or exchanging an invitation.
    Connecting,
    /// The player dismissed the connection dialog before joining.
    Cancelled,
    /// Messages flow.
    Open,
    /// Closed, and why (the relay's close reason, or the error).
    Closed(String),
}

/// A message connection to a relay or browser host.
pub trait Link {
    /// Queues one message. Messages queued while connecting leave once the
    /// link is open; on a closed link they are lost.
    fn send(&mut self, bytes: Vec<u8>);
    /// The next message that arrived, oldest first.
    fn recv(&mut self) -> Option<Vec<u8>>;
    /// Where the link is.
    fn state(&self) -> LinkState;
    /// Closes the link (the relay then sees the connection go).
    fn close(&mut self);
    /// Reopen the host's invitation dialog, if this link owns one.
    fn invite(&mut self) {}
}

/// A browser room runs a single hub in the host tab. Guests need only
/// the host's data channel, even in a game with several players.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserRole {
    /// Create a room and accept guests.
    Host,
    /// Wait for a WebRTC invitation and the host's room information.
    Guest,
}

/// Opens the platform's browser-room transport, using the player's ICE settings.
pub type BrowserConnect = fn(BrowserRole, &super::direct::Ice) -> Result<Box<dyn Link>, String>;

/// Browser facilities passed to the game window. Following an invite
/// opens the multiplayer menu but never initiates a connection on its own.
#[derive(Clone, Copy, Debug)]
pub struct BrowserRooms {
    /// Opens a browser room.
    pub connect: BrowserConnect,
    /// A one-time hint that the player opened an invitation link.
    pub invited: bool,
}

/// Opens a link to a relay address such as `ws://127.0.0.1:8787/`.
pub type Connect = fn(&str) -> Box<dyn Link>;

/// The relay address the multiplayer screen starts with.
// nocite: our own netcode (the relay binary's default listening address)
pub const DEFAULT_RELAY: &str = "ws://127.0.0.1:8787/";

/// The platform's own way to open a link, where it has one built in: the
/// native socket thread. The web shell passes its own.
pub fn platform_connect() -> Option<Connect> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(native::connect)
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// A link over a tungstenite socket on its own thread (native only).
#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    use std::io::ErrorKind;
    use std::net::{TcpStream, ToSocketAddrs};
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use tungstenite::HandshakeError;
    use tungstenite::client::IntoClientRequest;
    use tungstenite::handshake::client::Request;
    use tungstenite::protocol::CloseFrame;
    use tungstenite::protocol::frame::coding::CloseCode;
    use tungstenite::stream::MaybeTlsStream;
    use tungstenite::{Connector, Error, Message, WebSocket};

    use super::{Link, LinkState};

    /// How long the socket thread waits for a message while active before it
    /// looks at what the client queued.
    // nocite: our own netcode (short against the 16 ms frame, long enough not to spin)
    const POLL: Duration = Duration::from_millis(2);

    /// Idle thresholds for stepping down the read-timeout polling rate when
    /// the link is quiet (such as waiting in a lobby).
    // nocite: our own netcode (well past any active lockstep tick period)
    const IDLE_BACKOFF_1: Duration = Duration::from_millis(250);
    // nocite: our own netcode
    const IDLE_BACKOFF_2: Duration = Duration::from_millis(500);
    // nocite: our own netcode
    const IDLE_BACKOFF_3: Duration = Duration::from_millis(1_000);

    /// Backed-off read timeouts while idle (~31 Hz at maximum backoff vs
    /// 500 Hz active; inbound packets still wake `read()` immediately).
    // nocite: our own netcode
    const POLL_IDLE_1: Duration = Duration::from_millis(8);
    // nocite: our own netcode
    const POLL_IDLE_2: Duration = Duration::from_millis(16);
    // nocite: our own netcode
    const POLL_IDLE_MAX: Duration = Duration::from_millis(32);

    /// Adaptive read timeout given how long the link has seen no traffic.
    pub(super) fn poll_timeout(idle: Duration) -> Duration {
        if idle >= IDLE_BACKOFF_3 {
            POLL_IDLE_MAX
        } else if idle >= IDLE_BACKOFF_2 {
            POLL_IDLE_2
        } else if idle >= IDLE_BACKOFF_1 {
            POLL_IDLE_1
        } else {
            POLL
        }
    }

    /// I/O seam for an open WebSocket so [`run_open`] can be tested
    /// deterministically without real sockets or wall-clock sleeps.
    pub(super) trait LinkIo {
        fn set_read_timeout(&mut self, timeout: Duration) -> std::io::Result<()>;
        fn read(&mut self) -> Result<Message, Error>;
        fn send(&mut self, msg: Message) -> Result<(), Error>;
        fn flush(&mut self) -> Result<(), Error>;
        fn close(&mut self, frame: Option<CloseFrame>) -> Result<(), Error>;
    }

    impl LinkIo for Socket {
        fn set_read_timeout(&mut self, timeout: Duration) -> std::io::Result<()> {
            let tcp = match self.get_mut() {
                MaybeTlsStream::Plain(s) => Some(s),
                MaybeTlsStream::Rustls(s) => Some(&mut s.sock),
                _ => None,
            };
            if let Some(s) = tcp {
                s.set_read_timeout(Some(timeout))?;
            }
            Ok(())
        }

        fn read(&mut self) -> Result<Message, Error> {
            WebSocket::read(self)
        }

        fn send(&mut self, msg: Message) -> Result<(), Error> {
            WebSocket::send(self, msg)
        }

        fn flush(&mut self) -> Result<(), Error> {
            WebSocket::flush(self)
        }

        fn close(&mut self, frame: Option<CloseFrame>) -> Result<(), Error> {
            WebSocket::close(self, frame)
        }
    }

    /// The largest message the client accepts (the relay's own limit).
    // nocite: our own netcode (the relay's 64 KiB limit)
    const MAX_MESSAGE: usize = 64 * 1024;

    /// How long opening may take: the TCP connection, TLS and the
    /// WebSocket handshake (#501; a relay that drops the connection or
    /// stalls mid-handshake no longer holds the link).
    // design: net (#501) (the direct links' own connect timeout)
    const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

    /// How long one write may block before the link is given up: a relay
    /// that stops reading no longer holds the socket thread (#501).
    // design: net (#501)
    const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

    type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

    /// Commands sent from [`NativeLink`] to the socket thread.
    pub(super) enum Command {
        Send(Vec<u8>),
        Close,
    }

    /// The client's end of a socket thread.
    pub struct NativeLink {
        to: Sender<Command>,
        from: Receiver<Vec<u8>>,
        state: Arc<Mutex<LinkState>>,
    }

    /// Opens a link to `url` (`ws://host:port/` or `wss://host:port/`) on a
    /// new thread. `wss://` checks the relay's certificate against the
    /// system's trusted roots (M9 N8b).
    pub fn connect(url: &str) -> Box<dyn Link> {
        connect_with(url, None)
    }

    /// [`connect`] with a TLS configuration of its own, for `wss://` to a
    /// relay the system does not trust (tests).
    pub fn connect_with(url: &str, tls: Option<Arc<rustls::ClientConfig>>) -> Box<dyn Link> {
        connect_within(url, tls, OPEN_TIMEOUT)
    }

    /// [`connect_with`] that gives up opening after `limit` (tests take a
    /// short one).
    pub(super) fn connect_within(
        url: &str,
        tls: Option<Arc<rustls::ClientConfig>>,
        limit: Duration,
    ) -> Box<dyn Link> {
        let (to, commands) = mpsc::channel();
        let (deliver, from) = mpsc::channel();
        let state = Arc::new(Mutex::new(LinkState::Connecting));
        let shared = Arc::clone(&state);
        let url = url.to_owned();
        let spawned = std::thread::Builder::new()
            .name("glasnost-link".into())
            .spawn(move || {
                let end = run(&url, tls, limit, &commands, &deliver, &shared);
                set(&shared, LinkState::Closed(end));
            });
        if let Err(e) = spawned {
            set(
                &state,
                LinkState::Closed(format!("no thread for the link: {e}")),
            );
        }
        Box::new(NativeLink { to, from, state })
    }

    fn set(state: &Mutex<LinkState>, s: LinkState) {
        if let Ok(mut g) = state.lock() {
            *g = s;
        }
    }

    /// The socket thread: connects, then moves messages until either end
    /// closes. Returns why it ended.
    fn run(
        url: &str,
        tls: Option<Arc<rustls::ClientConfig>>,
        limit: Duration,
        commands: &Receiver<Command>,
        deliver: &Sender<Vec<u8>>,
        state: &Mutex<LinkState>,
    ) -> String {
        let mut queued = Vec::new();
        let mut socket = match open(url, tls, limit, commands, &mut queued) {
            Ok(Some(s)) => s,
            Ok(None) => return "closed".into(),
            Err(e) => return format!("cannot reach the relay at {url}: {e}"),
        };
        // Blocking again, with the poll timeout on reads and a limit on
        // writes; on the TCP socket under the TLS, too.
        let tcp = match socket.get_mut() {
            MaybeTlsStream::Plain(s) => Some(s),
            MaybeTlsStream::Rustls(s) => Some(&mut s.sock),
            _ => None,
        };
        if let Some(s) = tcp
            && let Err(e) = s
                .set_nonblocking(false)
                .and_then(|()| s.set_read_timeout(Some(POLL)))
                .and_then(|()| s.set_write_timeout(Some(WRITE_TIMEOUT)))
        {
            return format!("the socket refused a timeout: {e}");
        }
        set(state, LinkState::Open);
        run_open(&mut socket, queued, commands, deliver, &mut Instant::now)
    }

    /// Runs the open-socket loop until either end closes or an error occurs.
    /// Extracted over [`LinkIo`] and an injected clock for deterministic tests.
    pub(super) fn run_open<S: LinkIo>(
        socket: &mut S,
        queued: Vec<Vec<u8>>,
        commands: &Receiver<Command>,
        deliver: &Sender<Vec<u8>>,
        now: &mut impl FnMut() -> Instant,
    ) -> String {
        let mut current_timeout = POLL;
        let mut last_activity = now();
        let mut needs_flush = false;
        for bytes in queued {
            match send(socket, bytes) {
                Ok(pending) => {
                    needs_flush = pending;
                    last_activity = now();
                }
                Err(why) => return why,
            }
        }
        loop {
            loop {
                match commands.try_recv() {
                    Ok(Command::Send(bytes)) => match send(socket, bytes) {
                        Ok(pending) => {
                            needs_flush = pending;
                            last_activity = now();
                        }
                        Err(why) => return why,
                    },
                    Ok(Command::Close) | Err(TryRecvError::Disconnected) => {
                        return close(socket);
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            if needs_flush {
                match flush(socket) {
                    Ok(pending) => {
                        needs_flush = pending;
                        if !pending {
                            last_activity = now();
                        }
                    }
                    Err(why) => return why,
                }
            }
            let want_timeout = if needs_flush {
                POLL
            } else {
                poll_timeout(now().saturating_duration_since(last_activity))
            };
            if want_timeout != current_timeout {
                if let Err(e) = socket.set_read_timeout(want_timeout) {
                    return format!("the socket refused a timeout: {e}");
                }
                current_timeout = want_timeout;
            }
            match socket.read() {
                Ok(Message::Binary(b)) if b.len() <= MAX_MESSAGE => {
                    last_activity = now();
                    if deliver.send(b.to_vec()).is_err() {
                        return close(socket);
                    }
                }
                Ok(Message::Close(frame)) => {
                    let _ = socket.flush();
                    return close_reason(frame);
                }
                // Pings are answered by tungstenite on the next flush; text
                // and oversized messages are not ours.
                Ok(_) => {
                    last_activity = now();
                    match flush(socket) {
                        Ok(pending) => needs_flush = pending,
                        Err(why) => return why,
                    }
                }
                // The next iteration retries pending writes before any
                // read, even when the previous read delivered a message.
                Err(Error::Io(e)) if retryable(e.kind()) => {}
                Err(e) => return ended(&e),
            }
        }
    }

    /// Sends one message; returns `Ok(true)` if an `EINTR` interrupted the
    /// write and left bytes queued in tungstenite for a later flush. A write
    /// that blocks past [`WRITE_TIMEOUT`] ends the link.
    fn send<S: LinkIo>(socket: &mut S, bytes: Vec<u8>) -> Result<bool, String> {
        match socket.send(Message::Binary(bytes.into())) {
            Ok(()) => Ok(false),
            Err(Error::Io(e)) if e.kind() == ErrorKind::Interrupted => Ok(true),
            Err(e) => Err(ended(&e)),
        }
    }

    /// Flushes queued writes; returns `Ok(true)` if an `EINTR` interrupted the
    /// flush and left bytes pending for a later retry.
    fn flush<S: LinkIo>(socket: &mut S) -> Result<bool, String> {
        match socket.flush() {
            Ok(()) => Ok(false),
            Err(Error::Io(e)) if e.kind() == ErrorKind::Interrupted => Ok(true),
            Err(e) => Err(ended(&e)),
        }
    }

    /// What the client asked while the link opens: messages are kept for
    /// when it is open; whether it asked to close (or went).
    fn closing(commands: &Receiver<Command>, queued: &mut Vec<Vec<u8>>) -> bool {
        loop {
            match commands.try_recv() {
                Ok(Command::Send(bytes)) => queued.push(bytes),
                Ok(Command::Close) | Err(TryRecvError::Disconnected) => return true,
                Err(TryRecvError::Empty) => return false,
            }
        }
    }

    fn too_late(what: &str) -> Error {
        Error::Io(std::io::Error::new(
            ErrorKind::TimedOut,
            format!("the relay did not {what} in time"),
        ))
    }

    /// Connects and does the WebSocket handshake (over TLS for `wss://`),
    /// within `limit` (#501): the TCP connection has what is left of it,
    /// and the handshake runs without blocking, looking at the client's
    /// commands every [`POLL`], so a close ends it at once. `None`: the
    /// client closed the link first. (The host name's lookup blocks, with
    /// the system's own timeout.)
    fn open(
        url: &str,
        tls: Option<Arc<rustls::ClientConfig>>,
        limit: Duration,
        commands: &Receiver<Command>,
        queued: &mut Vec<Vec<u8>>,
    ) -> Result<Option<Socket>, Error> {
        let deadline = Instant::now() + limit;
        let request = url.into_client_request()?;
        let (host, port) = host_port(&request)?;
        let addrs = (host.as_str(), port).to_socket_addrs().map_err(Error::Io)?;
        let mut stream = None;
        let mut failed = None;
        for addr in addrs {
            if closing(commands, queued) {
                return Ok(None);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match TcpStream::connect_timeout(&addr, left) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => failed = Some(e),
            }
        }
        let stream = match (stream, failed) {
            (Some(s), _) => s,
            (None, Some(e)) => return Err(Error::Io(e)),
            (None, None) => return Err(too_late("take the connection")),
        };
        let _ = stream.set_nodelay(true);
        stream.set_nonblocking(true).map_err(Error::Io)?;
        let mut shake =
            tungstenite::client_tls_with_config(request, stream, None, tls.map(Connector::Rustls));
        loop {
            match shake {
                Ok((socket, _)) => return Ok(Some(socket)),
                Err(HandshakeError::Failure(e)) => return Err(e),
                Err(HandshakeError::Interrupted(mid)) => {
                    if closing(commands, queued) {
                        return Ok(None);
                    }
                    if Instant::now() >= deadline {
                        return Err(too_late("answer the handshake"));
                    }
                    std::thread::sleep(POLL);
                    shake = mid.handshake();
                }
            }
        }
    }

    /// The host and port a request connects to.
    pub(super) fn host_port(request: &Request) -> Result<(String, u16), Error> {
        let host = request
            .uri()
            .host()
            .ok_or(Error::Url(tungstenite::error::UrlError::NoHostName))?;
        // nocite: the standard ports of ws and wss
        let port =
            request
                .uri()
                .port_u16()
                .unwrap_or(if request.uri().scheme_str() == Some("wss") {
                    443
                } else {
                    80
                });
        // An IPv6 literal comes in brackets ("[::1]"), which name no host.
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        Ok((host.to_owned(), port))
    }

    /// An I/O error the socket thread waits out and tries again: the poll
    /// timeout, and a signal that interrupted the read (EINTR: a read
    /// timeout on the socket keeps the system from restarting it; #501).
    pub(super) fn retryable(kind: ErrorKind) -> bool {
        matches!(
            kind,
            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
        )
    }

    /// Why the relay closed the link, from its close frame; an empty
    /// reason says no more than no frame (#501).
    pub(super) fn close_reason(frame: Option<CloseFrame>) -> String {
        match frame {
            Some(f) if !f.reason.is_empty() => f.reason.to_string(),
            _ => "the relay closed the connection".to_owned(),
        }
    }

    fn ended(e: &Error) -> String {
        match e {
            Error::ConnectionClosed | Error::AlreadyClosed => "the connection closed".into(),
            e => format!("the connection failed: {e}"),
        }
    }

    fn close<S: LinkIo>(socket: &mut S) -> String {
        // Restore the short read timeout so draining the peer's close answer
        // never waits for a backed-off idle interval.
        let _ = socket.set_read_timeout(POLL);
        let _ = socket.close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "left".into(),
        }));
        // Let the close frame leave and the relay's answer come, briefly.
        for _ in 0..50 {
            match socket.read() {
                Err(Error::Io(e)) if retryable(e.kind()) => {}
                Err(_) => break,
                Ok(_) => {}
            }
        }
        "closed".into()
    }

    impl Link for NativeLink {
        fn send(&mut self, bytes: Vec<u8>) {
            let _ = self.to.send(Command::Send(bytes));
        }

        fn recv(&mut self) -> Option<Vec<u8>> {
            self.from.try_recv().ok()
        }

        fn state(&self) -> LinkState {
            self.state
                .lock()
                .map_or(LinkState::Closed("the link failed".into()), |s| s.clone())
        }

        fn close(&mut self) {
            let _ = self.to.send(Command::Close);
        }
    }

    impl Drop for NativeLink {
        fn drop(&mut self) {
            let _ = self.to.send(Command::Close);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "link_tests.rs"]
mod tests;
