// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! One TCP byte stream or one destination-bound UDP association.
//! The application never owns the session lock. Credits follow application
//! reads so a blocked stream cannot absorb the whole connection window.
use super::{codec::Frame, Target};
use bytes::{Buf, Bytes};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    task::{ready, Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{mpsc, OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::{PollSemaphore, PollSender};

pub(super) const STREAM_WINDOW: u64 = 8 << 20;
pub(super) const CONN_WINDOW: u64 = 32 << 20;

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, "tsubasa stream closed")
}

pub(super) enum Input {
    Open(u64, String, Pipe),
    Data(u64, Vec<u8>, bool, OwnedSemaphorePermit),
    Datagram(u64, Vec<u8>),
}

pub(super) enum Received {
    Data(Vec<u8>),
    End,
}

pub(super) struct Pipe {
    pub tx: mpsc::Sender<Received>,
    pub consumed: Arc<AtomicU64>,
    pub udp: bool,
    budget: Arc<Semaphore>,
    slots: usize,
}

// Limit application writes separately for each stream. A stream which
// exhausts its peer credit must not stop other streams on the same mux.
const SEND_SLOTS: usize = 32;

impl Drop for Pipe {
    fn drop(&mut self) {
        self.budget.close();
    }
}

pub(super) struct Flow {
    pub pipe: Pipe,
    pub sent: u64,
    pub send_limit: u64,
    pub send_done: bool,
    pub read_done: bool,
    pub credited: u64,
    pub accounted: u64,
    pub high: u64,
    window: u64,
    pub pending: VecDeque<(Vec<u8>, bool, OwnedSemaphorePermit)>,
    backlog: Vec<u8>,
    draining_since: Option<tokio::time::Instant>,
    contiguous: u64,
    end: Option<u64>,
    queued: BTreeMap<u64, Vec<u8>>,
}

impl Flow {
    pub fn new(pipe: Pipe, send_limit: u64, window: u64) -> Self {
        Self {
            pipe,
            sent: 0,
            send_limit,
            window,
            send_done: false,
            read_done: false,
            credited: 0,
            accounted: 0,
            high: 0,
            pending: VecDeque::new(),
            backlog: Vec::new(),
            draining_since: None,
            contiguous: 0,
            end: None,
            queued: BTreeMap::new(),
        }
    }

    pub fn abandoned(&mut self) -> bool {
        if !self.pipe.tx.is_closed() {
            return false;
        }
        // A pending DATA record owns a permit until peer credit arrives.
        // Only wait for records still in the command channel, or a graceful
        // shutdown that needs to drain its last bytes before FIN.
        if self.pipe.budget.available_permits() + self.pending.len() < self.pipe.slots {
            return false;
        }
        if self.pending.back().is_some_and(|(_, fin, _)| *fin) {
            return self
                .draining_since
                .get_or_insert_with(tokio::time::Instant::now)
                .elapsed()
                >= std::time::Duration::from_secs(30);
        }
        true
    }

    pub fn deliver(&mut self) {
        if !self.backlog.is_empty() {
            let Ok(slot) = self.pipe.tx.try_reserve() else {
                return;
            };
            slot.send(Received::Data(std::mem::take(&mut self.backlog)));
        }
        if !self.read_done
            && self.end == Some(self.contiguous)
            && self.pipe.tx.try_send(Received::End).is_ok()
        {
            self.read_done = true;
        }
    }

    pub fn consumed(&self) -> u64 {
        self.pipe.consumed.load(Ordering::Relaxed)
    }

    pub fn receive(
        &mut self,
        offset: u64,
        data: Vec<u8>,
        fin: bool,
        remaining: u64,
    ) -> io::Result<u64> {
        let end = offset.checked_add(data.len() as u64).ok_or_else(closed)?;
        let charge = end.saturating_sub(self.high);
        if charge > remaining
            || end > self.credited + self.window.max(STREAM_WINDOW)
            || self.end.is_some_and(|v| end > v)
            || fin && (self.high > end || self.end.is_some_and(|v| v != end))
        {
            return Err(closed());
        }
        if fin {
            self.end = Some(end);
        }
        if !data.is_empty() && end > self.contiguous {
            if offset < self.contiguous
                || self.queued.len() >= 8192
                || self
                    .queued
                    .range(..offset)
                    .next_back()
                    .is_some_and(|(&k, v)| k + v.len() as u64 > offset)
                || self.queued.range(offset..end).next().is_some()
            {
                return Err(closed());
            }
            self.queued.insert(offset, data);
            while let Some(chunk) = self.queued.remove(&self.contiguous) {
                self.contiguous += chunk.len() as u64;
                if self.backlog.is_empty() {
                    if let Ok(slot) = self.pipe.tx.try_reserve() {
                        slot.send(Received::Data(chunk));
                        continue;
                    }
                }
                // Flow control is byte based. Coalesce small writes when the
                // application falls behind without losing the trailing FIN.
                if self.backlog.len() + chunk.len() > 64 << 20 {
                    return Err(closed());
                }
                self.backlog.extend_from_slice(&chunk);
            }
        }
        self.deliver();
        self.high = self.high.max(end);
        Ok(charge)
    }

    pub fn send(&mut self, id: u64, remaining: u64) -> Option<Frame> {
        let (next, _, _) = self.pending.front_mut()?;
        let len = (next.len() as u64)
            .min(remaining)
            .min(self.send_limit.saturating_sub(self.sent));
        if len == 0 && !next.is_empty() {
            return None;
        }
        let (data, fin) = if len < next.len() as u64 {
            (next.drain(..len as usize).collect(), false)
        } else {
            let (data, fin, _) = self.pending.pop_front()?;
            (data, fin)
        };
        self.send_done = fin;
        self.sent += len;
        Some(Frame::Data(id, self.sent - len, data, fin))
    }
}

pub(super) struct Tcp {
    id: u64,
    tx: PollSender<Input>,
    budget: PollSemaphore,
    permit: Option<OwnedSemaphorePermit>,
    rx: mpsc::Receiver<Received>,
    consumed: Arc<AtomicU64>,
    buffer: Bytes,
    max: usize,
    eof: bool,
    shutdown: bool,
}

impl Tcp {
    fn reserve(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<OwnedSemaphorePermit>> {
        if self.permit.is_none() {
            self.permit = Some(ready!(self.budget.poll_acquire(cx)).ok_or_else(closed)?);
        }
        ready!(self.tx.poll_reserve(cx)).map_err(|_| closed())?;
        Poll::Ready(Ok(self.permit.take().expect("reserved above")))
    }

    pub fn pair(id: u64, tx: mpsc::Sender<Input>, max: usize, buffer: usize) -> (Self, Pipe) {
        let (sender, rx) = mpsc::channel(8192);
        let consumed = Arc::new(AtomicU64::new(0));
        let max = max.min(buffer);
        let available = (buffer / max).clamp(1, SEND_SLOTS);
        let slots = Arc::new(Semaphore::new(available));
        let budget = PollSemaphore::new(slots.clone());
        let pipe = Pipe {
            tx: sender,
            consumed: consumed.clone(),
            udp: false,
            slots: available,
            budget: slots,
        };
        (
            Self {
                id,
                budget,
                permit: None,
                tx: PollSender::new(tx),
                rx,
                consumed,
                max,
                eof: false,
                shutdown: false,
                buffer: Bytes::new(),
            },
            pipe,
        )
    }
}

impl AsyncRead for Tcp {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.eof || out.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        if self.buffer.is_empty() {
            match ready!(self.rx.poll_recv(cx)) {
                Some(Received::Data(data)) => self.buffer = data.into(),
                Some(Received::End) => {
                    self.eof = true;
                    return Poll::Ready(Ok(()));
                }
                None => return Poll::Ready(Err(closed())),
            }
        }
        let n = self.buffer.len().min(out.remaining());
        out.put_slice(&self.buffer[..n]);
        self.buffer.advance(n);
        self.consumed.fetch_add(n as u64, Ordering::Relaxed);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Tcp {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.shutdown || self.rx.is_closed() {
            return Poll::Ready(Err(closed()));
        }
        let n = buf.len().min(self.max);
        if n != 0 {
            let id = self.id;
            let permit = ready!(self.reserve(cx))?;
            self.tx
                .send_item(Input::Data(id, buf[..n].to_vec(), false, permit))
                .map_err(|_| closed())?;
        }
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if !self.shutdown {
            let id = self.id;
            let permit = ready!(self.reserve(cx))?;
            self.tx
                .send_item(Input::Data(id, vec![], true, permit))
                .map_err(|_| closed())?;
            self.shutdown = true;
        }
        Poll::Ready(Ok(()))
    }
}

pub struct DatagramWriter {
    id: u64,
    target: Target,
    tx: mpsc::Sender<Input>,
    max: usize,
}

pub struct DatagramReader {
    target: Target,
    rx: mpsc::Receiver<Received>,
}

pub(super) fn datagrams(
    id: u64,
    target: Target,
    tx: mpsc::Sender<Input>,
    max: usize,
) -> (DatagramReader, DatagramWriter, Pipe) {
    let (sender, rx) = mpsc::channel(128);
    (
        DatagramReader {
            target: target.clone(),
            rx,
        },
        DatagramWriter {
            id,
            target,
            tx,
            max,
        },
        Pipe {
            tx: sender,
            consumed: Default::default(),
            udp: true,
            slots: SEND_SLOTS,
            budget: Arc::new(Semaphore::new(SEND_SLOTS)),
        },
    )
}

impl DatagramWriter {
    pub async fn send(&self, target: &Target, data: &[u8]) -> io::Result<()> {
        if *target != self.target || data.len() > self.max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tsubasa destination changed or datagram exceeds MTU",
            ));
        }
        self.tx
            .send(Input::Datagram(self.id, data.to_vec()))
            .await
            .map_err(|_| closed())
    }
}

impl DatagramReader {
    pub async fn recv(&mut self) -> io::Result<Option<(Target, Vec<u8>)>> {
        match self.rx.recv().await {
            Some(Received::Data(data)) => Ok(Some((self.target.clone(), data))),
            Some(Received::End) => Ok(None),
            None => Err(closed()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn cancelled_writer_releases_a_zero_credit_stream() {
        let (tx, mut rx) = mpsc::channel(4);
        let (mut tcp, pipe) = Tcp::pair(1, tx, 1024, 1024);
        let mut flow = Flow::new(pipe, 0, STREAM_WINDOW);
        tcp.write_all(b"waiting").await.unwrap();
        drop(tcp);
        assert!(!flow.abandoned());
        let Some(Input::Data(_, data, fin, permit)) = rx.recv().await else {
            panic!()
        };
        flow.pending.push_back((data, fin, permit));
        assert!(flow.send(1, 0).is_none());
        assert!(flow.abandoned());
    }

    #[tokio::test]
    async fn small_chunks_and_fin_fit_in_a_byte_window() {
        let (tx, _) = mpsc::channel(4);
        let (mut tcp, pipe) = Tcp::pair(1, tx, 1024, 1024);
        let mut flow = Flow::new(pipe, 0, STREAM_WINDOW);
        for n in 0..8200 {
            flow.receive(n * 512, vec![n as u8; 512], n == 8199, CONN_WINDOW)
                .unwrap();
        }
        let mut buf = [0; 512];
        for n in 0..8200 {
            flow.deliver();
            tcp.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, [n as u8; 512]);
        }
        assert_eq!(tcp.read(&mut buf).await.unwrap(), 0);
    }
}
