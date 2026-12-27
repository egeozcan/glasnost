//! The relay's tokio shell: a WebSocket listener that feeds the [`Hub`].
//!
//! One task owns the hub and takes events from every connection, in the
//! order they come, plus a clock tick. Each connection has a reader, which
//! hands the hub every message, and a writer, which drains a bounded queue
//! of what the hub sends it. A connection whose queue is full (a client
//! that does not read) is closed as too slow, so one client can never hold
//! up the others.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures_util::{Sink, SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Bytes, Error as WsError, Message};

use crate::hub::{ConnId, Entropy, Hub, Limits, Out};

/// The operating system's randomness.
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, buf: &mut [u8]) {
        // The relay cannot make room codes nobody can guess without it.
        getrandom::fill(buf).expect("the operating system's randomness");
    }
}

/// How long a client may take over the WebSocket handshake.
// nocite: our own netcode
const HANDSHAKE: Duration = Duration::from_secs(10);

/// How often the hub's clock ticks.
// nocite: our own netcode
const TICK: Duration = Duration::from_millis(50);

/// Messages queued for one connection before it is closed as too slow.
// nocite: our own netcode
const QUEUE: usize = 256;

/// Events queued for the hub before the readers wait.
// nocite: our own netcode
const EVENTS: usize = 4096;

/// Handshakes and connections at once above the connection limit, so that
/// the hub, not the listener, refuses them with a reason.
// nocite: our own netcode
const SPARE: usize = 64;

/// How long a connection being closed is given to answer the close (or,
/// when it sent too large a message, to receive it).
// nocite: our own netcode
const LINGER: Duration = Duration::from_secs(1);

/// How long one message may take to leave before the connection is cut.
// nocite: our own netcode
const SEND: Duration = Duration::from_secs(5);

/// Maximum queued outgoing messages coalesced into a single WebSocket flush.
// nocite: our own netcode
const MAX_BATCH: usize = 64;

/// Only coalesce small, already queued binary messages. Snapshot parts
/// larger than this get a flush and a full send deadline of their own.
// nocite: our own netcode
const MAX_BATCH_BYTES: usize = 16 * 1024;

enum Outgoing {
    Binary(Bytes),
    Ping,
    Close(String),
}

/// How the hub ends a connection it no longer serves (#496): what is still
/// queued for it is never drained message by message.
enum Cut {
    /// At once (a client too slow for its queue).
    Now,
    /// After its close has had [`SEND`] and [`LINGER`] to go out.
    Closing,
}

/// The hub's side of one connection: its queue and its cut.
struct Conn {
    tx: mpsc::Sender<Outgoing>,
    cut: oneshot::Sender<Cut>,
}

enum Event {
    Open {
        tx: mpsc::Sender<Outgoing>,
        cut: oneshot::Sender<Cut>,
        reply: oneshot::Sender<Option<ConnId>>,
    },
    Message(ConnId, Bytes),
    Heard(ConnId),
    Text(ConnId),
    TooLarge(ConnId),
    Closed(ConnId),
}

/// A running relay.
pub struct Relay {
    /// The address it listens on.
    pub addr: SocketAddr,
    task: JoinHandle<()>,
}

impl Relay {
    /// Waits until the relay stops (it runs until the task is aborted).
    pub async fn wait(self) {
        let _ = self.task.await;
    }

    /// Stops the relay: no new connection is accepted; the open ones close
    /// as their tasks notice.
    pub fn stop(&self) {
        self.task.abort();
    }
}

/// Binds `addr` and serves the relay on the current tokio runtime with
/// host randomness from the operating system.
pub async fn bind(addr: &str, limits: Limits) -> std::io::Result<Relay> {
    bind_reporting(addr, limits, Box::new(OsEntropy), None).await
}

/// Binds `addr` and serves the relay with this randomness (tests use a
/// seeded one).
pub async fn bind_with(
    addr: &str,
    limits: Limits,
    entropy: Box<dyn Entropy>,
) -> std::io::Result<Relay> {
    bind_reporting(addr, limits, entropy, None).await
}

/// A periodic report (`--stats`): every `every`, `sink` gets one line of
/// counts ([`crate::stats_line`]).
pub struct Report {
    /// The time between lines.
    pub every: Duration,
    /// Where a line goes.
    pub sink: Box<dyn Fn(String) + Send>,
}

/// [`bind_with`] with a periodic [`Report`].
pub async fn bind_reporting(
    addr: &str,
    limits: Limits,
    entropy: Box<dyn Entropy>,
    report: Option<Report>,
) -> std::io::Result<Relay> {
    // Fails here, not in the first room, when the system has no randomness.
    let mut probe = [0u8; 1];
    getrandom::fill(&mut probe).map_err(|e| std::io::Error::other(e.to_string()))?;
    let listener = TcpListener::bind(addr).await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(serve_reporting(listener, limits, entropy, report));
    Ok(Relay { addr, task })
}

/// Serves the relay on `listener` until the task is dropped.
pub async fn serve(listener: TcpListener, limits: Limits, entropy: Box<dyn Entropy>) {
    serve_reporting(listener, limits, entropy, None).await;
}

async fn serve_reporting(
    listener: TcpListener,
    limits: Limits,
    entropy: Box<dyn Entropy>,
    report: Option<Report>,
) {
    let (events, rx) = mpsc::channel(EVENTS);
    let hub = tokio::spawn(run_hub(Hub::new(limits, entropy), rx, report));
    let permits = Arc::new(Semaphore::new(limits.max_connections + SPARE));
    let config = WebSocketConfig::default()
        .max_message_size(Some(limits.max_message))
        .max_frame_size(Some(limits.max_message));
    // The hub stops with the listener.
    let _guard = AbortOnDrop(hub);
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => {
                // Out of file descriptors, say: wait instead of spinning.
                tokio::time::sleep(TICK).await;
                continue;
            }
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let events = events.clone();
        tokio::spawn(async move {
            connection(stream, config, events).await;
            drop(permit);
        });
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Observe actual transport writes. Feeding a WebSocket frame can succeed
/// with all its bytes still buffered inside tungstenite.
struct Tracked<'a, T> {
    inner: T,
    progress: &'a AtomicBool,
}

impl<T: AsyncRead + Unpin> AsyncRead for Tracked<'_, T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Tracked<'_, T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.inner).poll_write(cx, buf);
        if matches!(written, Poll::Ready(Ok(n)) if n > 0) {
            self.progress.store(true, Ordering::Relaxed);
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn connection(stream: TcpStream, config: WebSocketConfig, events: mpsc::Sender<Event>) {
    let _ = stream.set_nodelay(true);
    let progress = AtomicBool::new(false);
    let stream = Tracked {
        inner: stream,
        progress: &progress,
    };
    let accept = tokio_tungstenite::accept_async_with_config(stream, Some(config));
    let Ok(Ok(ws)) = tokio::time::timeout(HANDSHAKE, accept).await else {
        return;
    };
    let (mut sink, mut source) = ws.split();
    let (tx, rx) = mpsc::channel(QUEUE);
    let (cut, cut_rx) = oneshot::channel();
    let (reply, id) = oneshot::channel();
    if events.send(Event::Open { tx, cut, reply }).await.is_err() {
        return;
    }
    let Ok(Some(id)) = id.await else {
        let full = sink.send(close_message("the relay is full".to_owned()));
        let _ = tokio::time::timeout(SEND, full).await;
        return;
    };
    let writer = write_messages(sink, rx, SEND, &progress);
    let reader = async {
        while let Some(msg) = source.next().await {
            let event = match msg {
                Ok(Message::Binary(b)) => Event::Message(id, b),
                // Not ours, whatever its bytes: the hub closes the
                // connection with the reason (#497).
                Ok(Message::Text(_)) => Event::Text(id),
                Ok(Message::Ping(_) | Message::Pong(_)) => Event::Heard(id),
                Ok(Message::Frame(_)) => continue,
                Ok(Message::Close(_)) => return,
                Err(WsError::Capacity(_)) => {
                    let _ = events.send(Event::TooLarge(id)).await;
                    tokio::time::sleep(LINGER).await;
                    return;
                }
                Err(_) => return,
            };
            if events.send(event).await.is_err() {
                return;
            }
        }
    };
    // The writer alone would send everything queued before it saw the end
    // of its queue, each message with a fresh SEND (#496). design: net (#496)
    let cut = async {
        match cut_rx.await {
            Ok(Cut::Now) => {}
            Ok(Cut::Closing) => tokio::time::sleep(SEND + LINGER).await,
            // The hub has stopped: the connection ends as its tasks notice.
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        () = writer => {}
        () = reader => {}
        () = cut => {}
    }
    let _ = events.send(Event::Closed(id)).await;
}

async fn write_messages(
    mut sink: impl Sink<Message> + Unpin,
    mut rx: mpsc::Receiver<Outgoing>,
    send_timeout: Duration,
    progress: &AtomicBool,
) {
    while let Some(first) = rx.recv().await {
        let mut queued = std::iter::once(first)
            .chain(std::iter::from_fn(|| rx.try_recv().ok()))
            .take(MAX_BATCH)
            .peekable();
        let mut bytes = 0;
        let mut count = 0;
        let mut started = tokio::time::Instant::now();
        while let Some(out) = queued.next() {
            let msg = match out {
                Outgoing::Binary(b) => Message::Binary(b),
                Outgoing::Ping => Message::Ping(Bytes::new()),
                Outgoing::Close(reason) => close_message(reason),
            };
            let closing = msg.is_close();
            bytes += msg.len();
            count += 1;
            // Look ahead before feeding so a large message never has to
            // flush an earlier batch as part of its own deadline.
            let coalesce = msg.is_binary()
                && bytes < MAX_BATCH_BYTES
                && matches!(queued.peek(), Some(Outgoing::Binary(b)) if b.len() <= MAX_BATCH_BYTES - bytes);
            let write = async {
                if coalesce {
                    sink.feed(msg).await
                } else {
                    sink.send(msg).await
                }
            };
            // The final send may have to drain every buffered frame. Allow
            // one deadline per frame in total, but only one without progress.
            // Keep polling the same future so a partial write never replays.
            let hard_limit = started + send_timeout * count;
            let mut deadline = std::pin::pin!(tokio::time::sleep_until(
                hard_limit.min(tokio::time::Instant::now() + send_timeout)
            ));
            let mut write = std::pin::pin!(write);
            let sent = std::future::poll_fn(|cx| {
                // Both halves run in this task. Ignore automatic replies
                // written while polling the reader between writer polls.
                progress.store(false, Ordering::Relaxed);
                if let Poll::Ready(result) = write.as_mut().poll(cx) {
                    return Poll::Ready(result.is_ok());
                }
                if count > 1 && progress.load(Ordering::Relaxed) {
                    deadline
                        .as_mut()
                        .reset(hard_limit.min(tokio::time::Instant::now() + send_timeout));
                }
                deadline.as_mut().poll(cx).map(|()| false)
            })
            .await;
            if !sent {
                return;
            }
            if !coalesce {
                bytes = 0;
                count = 0;
                started = tokio::time::Instant::now();
            }
            if closing {
                // The client answers the close (the reader then ends)
                // or is cut off after a while.
                tokio::time::sleep(LINGER).await;
                return;
            }
        }
    }
}

fn close_message(reason: String) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::Policy,
        reason: reason.into(),
    }))
}

async fn run_hub(mut hub: Hub, mut events: mpsc::Receiver<Event>, report: Option<Report>) {
    let start = Instant::now();
    let now = || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut conns: std::collections::BTreeMap<ConnId, Conn> = std::collections::BTreeMap::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The periodic line: its first one comes after one period.
    let mut lines = report.as_ref().map(|r| {
        let mut i = tokio::time::interval_at(tokio::time::Instant::now() + r.every, r.every);
        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        i
    });
    let mut last = hub.stats();
    let mut last_at = Instant::now();
    loop {
        tokio::select! {
            () = async {
                match lines.as_mut() {
                    Some(i) => { i.tick().await; }
                    None => std::future::pending::<()>().await,
                }
            } => {
                if let Some(r) = &report {
                    let now = hub.stats();
                    let seconds = u64::try_from((last_at.elapsed().as_millis() + 500) / 1000).unwrap_or(u64::MAX);
                    (r.sink)(crate::stats_line(&hub, &now.since(&last), seconds));
                    last = now;
                    last_at = Instant::now();
                }
            }
            ev = events.recv() => {
                let Some(ev) = ev else { return };
                let t = now();
                match ev {
                    Event::Open { tx, cut, reply } => {
                        let id = hub.connect(t);
                        if let Some(id) = id {
                            conns.insert(id, Conn { tx, cut });
                        }
                        let _ = reply.send(id);
                    }
                    Event::Message(id, bytes) => hub.receive_bytes(t, id, bytes),
                    Event::Heard(id) => hub.heard(t, id),
                    Event::Text(id) => hub.text(t, id),
                    Event::TooLarge(id) => hub.too_large(t, id),
                    Event::Closed(id) => {
                        conns.remove(&id);
                        hub.closed(t, id);
                    }
                }
            }
            _ = tick.tick() => hub.tick(now()),
        }
        dispatch(&mut hub, &mut conns, now());
    }
}

/// Carries out what the hub asked for. A connection whose queue is full is
/// closed as too slow and cut at once, which may ask for more.
fn dispatch(hub: &mut Hub, conns: &mut std::collections::BTreeMap<ConnId, Conn>, now: u64) {
    let mut outs = Vec::new();
    while hub.drain_out(&mut outs) {
        for out in outs.drain(..) {
            let (to, msg) = match out {
                Out::Send { to, bytes } => (to, Outgoing::Binary(bytes)),
                Out::Keepalive { to } => (to, Outgoing::Ping),
                Out::Close { to, reason } => {
                    // A full queue cuts it at once, without the reason;
                    // otherwise the close goes out after what is queued,
                    // in a bounded time (#496). design: net (#496)
                    if let Some(c) = conns.remove(&to) {
                        let how = match c.tx.try_send(Outgoing::Close(reason)) {
                            Ok(()) => Cut::Closing,
                            Err(_) => Cut::Now,
                        };
                        let _ = c.cut.send(how);
                    }
                    continue;
                }
            };
            let Some(c) = conns.get(&to) else { continue };
            if c.tx.try_send(msg).is_err() {
                if let Some(c) = conns.remove(&to) {
                    let _ = c.cut.send(Cut::Now);
                }
                hub.kick(now, to, "too slow");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};

    #[tokio::test]
    async fn coalescing_respects_count_bytes_and_control_boundaries() {
        #[derive(Default)]
        struct Writes {
            pending: Vec<usize>,
            flushed: Vec<Vec<usize>>,
        }
        impl Sink<Message> for Writes {
            type Error = std::convert::Infallible;
            fn poll_ready(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Ready(Ok(()))
            }
            fn start_send(mut self: Pin<&mut Self>, msg: Message) -> Result<(), Self::Error> {
                self.pending.push(msg.len());
                Ok(())
            }
            fn poll_flush(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                let batch = std::mem::take(&mut self.pending);
                self.flushed.push(batch);
                Poll::Ready(Ok(()))
            }
            fn poll_close(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                self.poll_flush(cx)
            }
        }

        let (tx, rx) = mpsc::channel(QUEUE);
        let half = MAX_BATCH_BYTES / 2;
        let large = MAX_BATCH_BYTES + 1;
        for len in std::iter::repeat_n(1, MAX_BATCH).chain([half, half, 1, large, 2, 3]) {
            tx.try_send(Outgoing::Binary(vec![1; len].into())).unwrap();
        }
        tx.try_send(Outgoing::Ping).unwrap();
        tx.try_send(Outgoing::Binary(Bytes::from_static(b"tail")))
            .unwrap();
        drop(tx);
        let mut writes = Writes::default();
        write_messages(&mut writes, rx, SEND, &AtomicBool::new(false)).await;
        assert!(writes.pending.is_empty());
        assert_eq!(
            writes.flushed,
            [
                vec![1; MAX_BATCH],
                vec![half, half],
                vec![1],
                vec![large],
                vec![2, 3],
                vec![0],
                vec![4],
            ]
        );
    }

    #[tokio::test]
    async fn a_slow_reader_gets_each_queued_snapshot_part_in_order() {
        slow_reader(8192, 60_000).await;
    }

    #[tokio::test]
    async fn a_slow_reader_gets_a_whole_batch_of_small_messages() {
        // All 64 payloads fit in a single flush that takes longer than SEND.
        slow_reader(200, 240).await;
    }

    async fn slow_reader(capacity: usize, len: usize) {
        // Less than one part fits in the pipe. Each part can leave well
        // inside the deadline, but the queue as a whole cannot.
        let (server, client) = tokio::io::duplex(capacity);
        let progress = AtomicBool::new(false);
        let server = Tracked {
            inner: server,
            progress: &progress,
        };
        let ws = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let (sink, _) = ws.split();
        let mut reader = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let (tx, rx) = mpsc::channel(QUEUE);
        for i in 0..64 {
            tx.try_send(Outgoing::Binary(vec![i; len].into())).unwrap();
        }
        drop(tx);
        let read = async {
            for i in 0..64 {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let Some(Ok(Message::Binary(part))) = reader.next().await else {
                    panic!("writer stopped after {i} of 64 parts");
                };
                assert_eq!(part.len(), len);
                assert!(part.iter().all(|&b| b == i));
            }
        };
        tokio::join!(write_messages(sink, rx, SEND, &progress), read);
    }

    #[tokio::test]
    async fn partial_writes_cannot_extend_the_batch_deadline() {
        use tokio::io::AsyncReadExt;

        let (server, mut reader) = tokio::io::duplex(1);
        let progress = AtomicBool::new(false);
        let server = Tracked {
            inner: server,
            progress: &progress,
        };
        let ws = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let (tx, rx) = mpsc::channel(2);
        for _ in 0..2 {
            tx.try_send(Outgoing::Binary(vec![1; 256].into())).unwrap();
        }

        let limit = Duration::from_millis(100);
        let start = Instant::now();
        let mut drained = 0;
        let trickle = async {
            loop {
                reader.read_u8().await.unwrap();
                drained += 1;
                tokio::time::sleep(limit / 4).await;
            }
        };
        // Free one byte before polling the writer, even if a busy executor
        // wakes both timers together. Only the batch deadline should expire.
        tokio::select! {
            biased;
            () = trickle => unreachable!(),
            () = write_messages(ws, rx, limit, &progress) => {}
            () = tokio::time::sleep(limit * 3) => panic!("batch deadline missed"),
        }
        assert!(start.elapsed() >= limit * 2);
        assert!((1..256).contains(&drained));
        assert!(tx.is_closed());
    }

    #[tokio::test]
    async fn a_stalled_reader_cannot_hold_the_writer() {
        let (server, _unread) = tokio::io::duplex(1);
        let progress = AtomicBool::new(false);
        let server = Tracked {
            inner: server,
            progress: &progress,
        };
        let ws = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let (tx, rx) = mpsc::channel(QUEUE);
        for _ in 0..MAX_BATCH {
            tx.try_send(Outgoing::Binary(Bytes::from_static(b"blocked")))
                .unwrap();
        }
        let limit = Duration::from_millis(250);
        let start = Instant::now();
        tokio::time::timeout(
            Duration::from_millis(450),
            write_messages(ws, rx, limit, &progress),
        )
        .await
        .expect("stalled write timed out");
        assert!(start.elapsed() >= limit);
        assert!(tx.is_closed());
    }
}
