// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Client half of tsumux. Independent readers consume window credit, so
//! an unread stream never stalls delivery to other streams on the socket.
use super::{codec::Packed, handshake::Hello, invalid, BoxStream, TsudokuOutbound, MAX_PAYLOAD};
use bytes::{Buf, BufMut, BytesMut};
use std::{
    collections::HashMap,
    io,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    task::{ready, Context, Poll, Waker},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf},
    sync::mpsc,
    time::Instant,
};
use tokio_util::sync::PollSender;

const WINDOW: usize = 256 * 1024;
const MAX_CREDIT: usize = 16 << 20;
const IDLE: Duration = Duration::from_secs(60);
const CONTROL_QUEUE: usize = 32;

const DATA: u8 = 0;
const OPEN: u8 = 1;
const FIN: u8 = 2;
const RESET: u8 = 3;
const CREDIT: u8 = 4;
const DATAGRAM: u8 = 5;
const PING: u8 = 6;
const PONG: u8 = 7;

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, "Sudoku v2 session closed")
}

struct Frame(u8, u32, Vec<u8>);
impl Frame {
    fn append(self, out: &mut Vec<u8>) {
        out.push(self.0);
        out.put_u32(self.1);
        out.put_u16(self.2.len() as u16);
        out.extend(self.2);
    }
}

struct Flow {
    udp: bool,
    incoming: BytesMut,
    consumed: usize,
    credit: usize,
    fin: bool,
    reset: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

fn wake(w: &mut Option<Waker>) {
    if let Some(w) = w.take() {
        w.wake()
    }
}

impl Flow {
    fn new(udp: bool) -> Self {
        Self {
            udp,
            incoming: BytesMut::new(),
            consumed: 0,
            credit: WINDOW,
            fin: false,
            reset: false,
            reader: None,
            writer: None,
        }
    }
    fn abort(&mut self) {
        self.reset = true;
        wake(&mut self.reader);
        wake(&mut self.writer);
    }
    fn receive(&mut self, kind: u8, data: &[u8]) -> io::Result<()> {
        if self.reset {
            return Ok(());
        }
        match kind {
            DATA if !self.udp
                && !self.fin
                && self.incoming.len() + self.consumed + data.len() <= WINDOW =>
            {
                self.incoming.extend_from_slice(data);
                wake(&mut self.reader);
            }
            DATAGRAM if self.udp && !self.fin => {
                // Give mux datagrams the same internal length prefix as
                // native QUIC so both use one cancellation-safe parser.
                if self.incoming.len() + data.len() + 2 <= WINDOW {
                    self.incoming.put_u16(data.len() as u16);
                    self.incoming.extend_from_slice(data);
                    wake(&mut self.reader);
                }
            }
            CREDIT if data.len() == 4 => {
                let inc = u32::from_be_bytes(data.try_into().unwrap()) as usize;
                if inc > MAX_CREDIT - self.credit {
                    return Err(invalid("Sudoku v2 credit overflow"));
                }
                self.credit += inc;
                wake(&mut self.writer);
            }
            FIN => {
                self.fin = true;
                wake(&mut self.reader);
            }
            RESET => self.abort(),
            _ => return Err(invalid("invalid Sudoku v2 stream frame")),
        }
        Ok(())
    }
}

struct State {
    next: u32,
    streams: HashMap<u32, Flow>,
    last_recv: Instant,
    empty_since: Instant,
    closed: bool,
}

struct Queues {
    data: mpsc::Receiver<Frame>,
    control: mpsc::Receiver<Frame>,
}

impl Queues {
    async fn recv(&mut self) -> Option<Frame> {
        // Pick one control frame before each data batch. Even continuous
        // pings leave room for normal writes in the rest of the batch.
        tokio::select! {
            biased;
            Some(frame) = self.control.recv() => Some(frame),
            Some(frame) = self.data.recv() => Some(frame),
            else => None,
        }
    }
}

pub(super) struct Session {
    tx: mpsc::Sender<Frame>,
    control: mpsc::Sender<Frame>,
    state: Mutex<State>,
}

impl Session {
    fn new(capacity: usize) -> (Arc<Self>, Queues) {
        let (tx, data) = mpsc::channel(capacity);
        let (control, controls) = mpsc::channel(CONTROL_QUEUE);
        let session = Arc::new(Self {
            tx,
            control,
            state: Mutex::new(State {
                next: 1,
                streams: HashMap::new(),
                last_recv: Instant::now(),
                empty_since: Instant::now(),
                closed: false,
            }),
        });
        (
            session,
            Queues {
                data,
                control: controls,
            },
        )
    }

    pub fn start(stream: BoxStream, option: &TsudokuOutbound) -> io::Result<Arc<Self>> {
        let (hello, wire) = Hello::start(option, false)?;
        let (session, rx) = Self::new(128);
        let weak = Arc::downgrade(&session);
        let entropy = option.entropy;
        let encoder = Packed::new(&hello.up, None, entropy, option.rate);
        tokio::spawn(async move {
            let (input, output) = tokio::io::split(stream);
            // Keep only a weak handle. Dropping the pool and the last
            // stream closes the outbound queue, including on config reload.
            tokio::select! {
                _ = read_loop(&weak, input, hello, entropy) => {},
                _ = write_loop(output, encoder, rx, wire) => {},
                _ = monitor(&weak) => {},
            }
            if let Some(session) = weak.upgrade() {
                let mut st = session.state.lock().unwrap();
                st.closed = true;
                for flow in st.streams.values_mut() {
                    flow.abort()
                }
            }
        });
        Ok(session)
    }

    pub async fn open(self: &Arc<Self>, request: &[u8]) -> io::Result<BoxStream> {
        let permit = self.tx.reserve().await.map_err(|_| closed())?;
        let mut st = self.state.lock().unwrap();
        if st.closed
            || st.last_recv.elapsed() >= IDLE
            || (st.streams.is_empty() && st.empty_since.elapsed() >= IDLE)
        {
            return Err(closed());
        }
        let id = st.next;
        st.next = id.checked_add(2).ok_or_else(closed)?;
        st.streams.insert(id, Flow::new(request[0] == 1));
        permit.send(Frame(OPEN, id, request.to_vec()));
        Ok(Box::new(Stream {
            id,
            session: Arc::clone(self),
            writes: PollSender::new(self.tx.clone()),
            windows: PollSender::new(self.tx.clone()),
            shutdown: false,
        }))
    }

    fn handle(&self, kind: u8, id: u32, body: &[u8]) -> io::Result<()> {
        let mut st = self.state.lock().unwrap();
        st.last_recv = Instant::now();
        match kind {
            // A saturated data queue must never block the reader. Bound
            // ping floods separately and discard excess probes until the
            // writer drains the pending replies.
            PING => match self.control.try_send(Frame(PONG, 0, body.to_vec())) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
                Err(mpsc::error::TrySendError::Closed(_)) => Err(closed()),
            },
            PONG | 128..=255 => Ok(()),
            OPEN | 8..=127 => Err(invalid("unexpected Sudoku v2 frame")),
            _ => match st.streams.get_mut(&id) {
                Some(flow) => flow.receive(kind, body),
                None => Ok(()), // A frame raced local close.
            },
        }
    }
}

async fn monitor(weak: &Weak<Session>) {
    loop {
        tokio::time::sleep(Duration::from_secs(15)).await;
        let Some(session) = weak.upgrade() else {
            return;
        };
        let st = session.state.lock().unwrap();
        if st.streams.is_empty() {
            if st.empty_since.elapsed() >= IDLE {
                return;
            }
        } else if st.last_recv.elapsed() >= IDLE {
            return;
        } else if st.last_recv.elapsed() >= Duration::from_secs(15) {
            let _ = session
                .control
                .try_send(Frame(PING, 0, rand::random::<[u8; 8]>().to_vec()));
        }
    }
}

async fn write_loop(
    mut out: impl AsyncWrite + Unpin,
    mut encoder: Packed,
    mut rx: Queues,
    mut wire: Vec<u8>,
) -> io::Result<()> {
    let mut plain = Vec::new();
    while let Some(first) = rx.recv().await {
        plain.clear();
        first.append(&mut plain);
        while plain.len() < 65536 {
            let Ok(frame) = rx.data.try_recv() else { break };
            frame.append(&mut plain)
        }
        encoder.append(&mut wire, &plain);
        out.write_all(&wire).await?;
        out.flush().await?;
        wire.clear();
    }
    out.shutdown().await
}

async fn read_loop(
    weak: &Weak<Session>,
    input: impl AsyncRead + Unpin,
    hello: Hello,
    entropy: bool,
) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let reply = hello.finish(&mut input).await?;
    let mut decoder = Packed::new(&hello.up, Some(&reply.down), entropy, 0);
    drop(hello);
    let mut raw = vec![0; 32768];
    let mut plain = BytesMut::new();
    let mut partial = 0;
    loop {
        let n = input.read(&mut raw[partial..]).await?;
        if n == 0 {
            return Err(closed());
        }
        let total = partial + n;
        partial = total % 5;
        decoder.decode(&raw[..total - partial], &mut plain)?;
        raw.copy_within(total - partial..total, 0);
        let session = weak.upgrade().ok_or_else(closed)?;
        while plain.len() >= 7 {
            let size = u16::from_be_bytes([plain[5], plain[6]]) as usize;
            if size > MAX_PAYLOAD {
                return Err(invalid("oversized Sudoku v2 frame"));
            }
            if plain.len() < size + 7 {
                break;
            }
            let kind = plain.get_u8();
            let id = plain.get_u32();
            plain.advance(2);
            session.handle(kind, id, &plain[..size])?;
            plain.advance(size);
        }
    }
}

struct Stream {
    id: u32,
    session: Arc<Session>,
    writes: PollSender<Frame>,
    windows: PollSender<Frame>,
    shutdown: bool,
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let mut st = this.session.state.lock().unwrap();
        let f = st.streams.get_mut(&this.id).ok_or_else(closed)?;
        let len = buf.remaining().min(f.incoming.len());
        if len == 0 {
            if f.fin {
                return Poll::Ready(Ok(()));
            }
            if f.reset {
                return Poll::Ready(Err(closed()));
            }
            f.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if !f.udp && !f.fin && !f.reset {
            let consumed = f.consumed + len;
            if consumed >= WINDOW / 4 {
                ready!(this.windows.poll_reserve(cx)).map_err(|_| closed())?;
                this.windows
                    .send_item(Frame(
                        CREDIT,
                        this.id,
                        (consumed as u32).to_be_bytes().to_vec(),
                    ))
                    .map_err(|_| closed())?;
                f.consumed = 0;
            } else {
                f.consumed = consumed;
            }
        }
        buf.put_slice(&f.incoming[..len]);
        f.incoming.advance(len);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let mut st = this.session.state.lock().unwrap();
        let f = st.streams.get_mut(&this.id).ok_or_else(closed)?;
        if f.reset || this.shutdown {
            return Poll::Ready(Err(closed()));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if f.credit == 0 && !f.udp {
            f.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        ready!(this.writes.poll_reserve(cx)).map_err(|_| closed())?;
        let (kind, bytes, n) = if f.udp {
            if buf.len() < 2
                || buf.len() > MAX_PAYLOAD + 2
                || u16::from_be_bytes([buf[0], buf[1]]) as usize != buf.len() - 2
            {
                return Poll::Ready(Err(invalid("invalid Sudoku v2 datagram write")));
            }
            (DATAGRAM, &buf[2..], buf.len())
        } else {
            let n = f.credit.min(buf.len()).min(MAX_PAYLOAD);
            f.credit -= n;
            (DATA, &buf[..n], n)
        };
        this.writes
            .send_item(Frame(kind, this.id, bytes.to_vec()))
            .map_err(|_| closed())?;
        Poll::Ready(Ok(n))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if !this.shutdown {
            ready!(this.writes.poll_reserve(cx)).map_err(|_| closed())?;
            this.writes
                .send_item(Frame(FIN, this.id, vec![]))
                .map_err(|_| closed())?;
            this.shutdown = true;
        }
        Poll::Ready(Ok(()))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let mut st = self.session.state.lock().unwrap();
        let Some(f) = st.streams.remove(&self.id) else {
            return;
        };
        if st.streams.is_empty() {
            st.empty_since = Instant::now()
        }
        if f.reset || f.fin && self.shutdown {
            return;
        }
        let frame = Frame(if f.fin { FIN } else { RESET }, self.id, vec![]);
        if let Err(mpsc::error::TrySendError::Full(frame)) = self.session.tx.try_send(frame) {
            let tx = self.session.tx.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = tx.send(frame).await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn credit_tracks_consumption_and_fin_closes_one_direction() {
        let (session, mut rx) = Session::new(8);
        let mut stream = session.open(&[0, 1, 127, 0, 0, 1, 3, 80]).await.unwrap();
        assert!(matches!(rx.recv().await, Some(Frame(OPEN, 1, _))));
        for _ in 0..WINDOW / MAX_PAYLOAD {
            session.handle(DATA, 1, &[51; MAX_PAYLOAD]).unwrap();
        }
        assert!(session.handle(DATA, 1, &[1]).is_err());
        let mut received = vec![0; WINDOW / 4];
        stream.read_exact(&mut received).await.unwrap();
        assert!(received.iter().all(|&b| b == 51));
        let Frame(CREDIT, 1, inc) = rx.recv().await.unwrap() else {
            panic!("expected credit")
        };
        assert_eq!(inc, (WINDOW as u32 / 4).to_be_bytes());
        session.handle(FIN, 1, &[]).unwrap();
        assert!(session.handle(DATA, 1, &[1]).is_err());
        let mut remaining = vec![];
        stream.read_to_end(&mut remaining).await.unwrap();
        assert_eq!(remaining.len(), WINDOW * 3 / 4);
        stream.write_all(b"reply").await.unwrap();
        assert!(matches!(rx.recv().await, Some(Frame(DATA, 1, _))));
        stream.shutdown().await.unwrap();
        assert!(matches!(rx.recv().await, Some(Frame(FIN, 1, _))));
        drop(stream);
        assert!(session.state.lock().unwrap().streams.is_empty());
    }

    #[tokio::test]
    async fn stalled_uplink_allows_ping_and_other_streams() {
        let (session, mut rx) = Session::new(2);
        let mut first = session.open(&[0, 1, 127, 0, 0, 1, 0, 80]).await.unwrap();
        let mut second = session.open(&[0, 1, 127, 0, 0, 1, 0, 81]).await.unwrap();
        assert!(matches!(rx.recv().await, Some(Frame(OPEN, 1, _))));
        assert!(matches!(rx.recv().await, Some(Frame(OPEN, 3, _))));
        first.write_all(b"frame one").await.unwrap();
        first.write_all(b"frame two").await.unwrap();
        assert_eq!(session.tx.capacity(), 0);
        session
            .handle(PING, 0, b"12345678")
            .expect("an active peer may ping a full queue");
        session.handle(DATA, 3, b"other stream").unwrap();
        let mut bytes = [0; 12];
        second.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"other stream");
        assert!(matches!(rx.recv().await, Some(Frame(PONG, 0, b)) if b == b"12345678"));
        assert!(matches!(rx.recv().await, Some(Frame(DATA, 1, b)) if b == b"frame one"));
        assert!(matches!(rx.recv().await, Some(Frame(DATA, 1, b)) if b == b"frame two"));
        first.write_all(b"resumed").await.unwrap();
        second.write_all(b"still open").await.unwrap();
        assert!(matches!(rx.recv().await, Some(Frame(DATA, 1, b)) if b == b"resumed"));
        assert!(matches!(rx.recv().await, Some(Frame(DATA, 3, b)) if b == b"still open"));
    }

    #[tokio::test]
    async fn control_backlog_is_bounded_and_drains_on_close() {
        let (session, mut rx) = Session::new(1);
        for _ in 0..CONTROL_QUEUE * 2 {
            session.handle(PING, 0, b"probe").unwrap();
        }
        assert_eq!(rx.control.len(), CONTROL_QUEUE);
        assert_eq!(session.tx.capacity(), 1);
        drop(session);
        for _ in 0..CONTROL_QUEUE {
            assert!(matches!(rx.recv().await, Some(Frame(PONG, 0, _))));
        }
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn refuses_invalid_or_unbounded_credit() {
        let mut flow = Flow::new(false);
        assert!(flow.receive(CREDIT, &[0; 2]).is_err());
        assert!(flow.receive(CREDIT, &u32::MAX.to_be_bytes()).is_err());
        assert!(flow.receive(DATAGRAM, &[1]).is_err());
    }
}
