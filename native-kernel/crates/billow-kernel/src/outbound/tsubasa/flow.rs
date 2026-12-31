// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! One TCP byte stream or one destination-bound UDP association.
//! The application never owns the session lock. Credits follow application
//! reads so a blocked stream cannot absorb the whole connection window.
use super::{codec::Frame, Target};
use bytes::{Buf, Bytes};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    task::{ready, Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{futures::OwnedNotified, mpsc, Notify, OwnedSemaphorePermit, Semaphore},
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
const MIN_SEND_BYTES: usize = 32 << 10;
const SHARED_SEND_BYTES: usize = 8 << 20;

/// Active TCP writers share the default allowance (Mihomo 341c0dd, credit.go).
/// Keep the per-stream slot cap as well. No memory is reserved for idle streams.
#[derive(Clone)]
pub(super) enum SendBudget {
    Fixed(usize),
    Shared(Arc<SharedBudget>),
}

pub(super) struct SharedBudget {
    bytes: AtomicUsize,
    growth: Arc<Notify>,
}

impl SendBudget {
    pub fn new(bytes: usize) -> Self {
        if bytes == 0 {
            Self::Shared(Arc::new(SharedBudget {
                bytes: AtomicUsize::new(SHARED_SEND_BYTES),
                growth: Arc::default(),
            }))
        } else {
            Self::Fixed(bytes)
        }
    }

    pub fn update(&self, writers: usize) {
        if let Self::Shared(limit) = self {
            let bytes = (SHARED_SEND_BYTES / writers.max(1)).max(MIN_SEND_BYTES);
            let old = limit.bytes.load(Ordering::Relaxed);
            if old != bytes {
                limit.bytes.store(bytes, Ordering::Release);
                if old < bytes {
                    limit.growth.notify_waiters();
                }
            }
        }
    }
}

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
    shared: Option<Arc<SharedBudget>>,
    growth: Option<Pin<Box<OwnedNotified>>>,
    permit: Option<OwnedSemaphorePermit>,
    rx: mpsc::Receiver<Received>,
    consumed: Arc<AtomicU64>,
    buffer: Bytes,
    max: usize,
    eof: bool,
    shutdown: bool,
}

impl Tcp {
    fn slot(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<OwnedSemaphorePermit>> {
        let Some(limit) = &self.shared else {
            return self.budget.poll_acquire(cx).map(|p| p.ok_or_else(closed));
        };
        loop {
            // Wait for enough free slots to fit under the current share. Only
            // one permit travels with the record. A smaller share never revokes
            // accepted writes or takes slots away from another stream.
            let slots = (limit.bytes.load(Ordering::Acquire) / self.max).clamp(1, SEND_SLOTS);
            let required = 1 + SEND_SLOTS - slots;
            match self.budget.poll_acquire_many(cx, required as u32) {
                Poll::Ready(result) => {
                    self.growth = None;
                    let mut permit = result.ok_or_else(closed)?;
                    return Poll::Ready(Ok(if required == 1 {
                        permit
                    } else {
                        permit.split(1).expect("at least one slot reserved")
                    }));
                }
                Poll::Pending if required == 1 => {
                    self.growth = None;
                    return Poll::Pending;
                }
                Poll::Pending => {
                    // Another flow may drain before this one. Arm the signal
                    // only on contention and recheck the allowance after arming.
                    if let Some(wait) = self.growth.as_mut() {
                        ready!(wait.as_mut().poll(cx));
                        self.growth = None;
                    } else {
                        self.growth = Some(Box::pin(limit.growth.clone().notified_owned()));
                    }
                }
            }
        }
    }

    fn reserve(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<OwnedSemaphorePermit>> {
        if self.permit.is_none() {
            self.permit = Some(ready!(self.slot(cx))?);
        }
        ready!(self.tx.poll_reserve(cx)).map_err(|_| closed())?;
        Poll::Ready(Ok(self.permit.take().expect("reserved above")))
    }

    pub fn pair(id: u64, tx: mpsc::Sender<Input>, max: usize, buffer: &SendBudget) -> (Self, Pipe) {
        let (sender, rx) = mpsc::channel(8192);
        let consumed = Arc::new(AtomicU64::new(0));
        let (max, available, shared) = match buffer {
            SendBudget::Fixed(bytes) => {
                let max = max.min(*bytes);
                (max, (bytes / max).clamp(1, SEND_SLOTS), None)
            }
            SendBudget::Shared(limit) => {
                let max = max.min(MIN_SEND_BYTES);
                (
                    max,
                    SEND_SLOTS,
                    (max * SEND_SLOTS > MIN_SEND_BYTES).then(|| limit.clone()),
                )
            }
        };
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
                shared,
                growth: None,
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

    #[tokio::test(start_paused = true)]
    async fn shrinking_and_growing_the_default_budget_wakes_only_pending_writers() {
        use std::time::Duration;
        let budget = SendBudget::new(0);
        let (tx, mut rx) = mpsc::channel(128);
        let (mut stream, pipe) = Tcp::pair(1, tx.clone(), 8192, &budget);
        let (mut other, _other_pipe) = Tcp::pair(3, tx, 8192, &budget);
        // A quiet session still uses the bounded queue. With 256 writers
        // each stream gets four of these 8 KiB records.
        budget.update(256);
        stream.write_all(&[1; 32768]).await.unwrap();
        let write = tokio::spawn(async move {
            stream.write_all(&[2; 8192]).await.unwrap();
            stream
        });
        tokio::task::yield_now().await;
        assert!(!write.is_finished());
        other.write_all(b"ready").await.unwrap();
        assert_eq!(rx.len(), 5);
        budget.update(128);
        let mut stream = tokio::time::timeout(Duration::from_secs(1), write)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rx.len(), 6, "growth alone must wake the writer");
        budget.update(1024);
        let write = tokio::spawn(async move {
            stream.write_all(&[3; 8192]).await.unwrap();
            stream
        });
        tokio::task::yield_now().await;
        assert!(!write.is_finished());
        drop(rx.recv().await.unwrap());
        tokio::task::yield_now().await;
        assert!(!write.is_finished(), "four slots still in use");
        drop(rx.recv().await.unwrap());
        let stream = tokio::time::timeout(Duration::from_secs(1), write)
            .await
            .unwrap()
            .unwrap();
        drop(stream);
        drop(rx);
        assert_eq!(pipe.budget.available_permits(), SEND_SLOTS);
    }

    #[tokio::test]
    async fn explicit_buffer_and_cancelled_default_writer_release_their_slots() {
        use futures_util::FutureExt;
        for (bytes, slots) in [(0, 4), (64 << 10, 8)] {
            let budget = SendBudget::new(bytes);
            budget.update(512);
            let (tx, rx) = mpsc::channel(64);
            let (mut stream, pipe) = Tcp::pair(1, tx, 8192, &budget);
            stream.write_all(&vec![0; slots * 8192]).await.unwrap();
            assert!(stream.write(&[1]).now_or_never().is_none());
            assert_eq!(rx.len(), slots);
            drop(stream);
            drop(rx);
            assert_eq!(pipe.budget.available_permits(), pipe.slots);
        }
    }

    #[tokio::test]
    async fn cancelled_writer_releases_a_zero_credit_stream() {
        let (tx, mut rx) = mpsc::channel(4);
        let (mut tcp, pipe) = Tcp::pair(1, tx, 1024, &SendBudget::new(1024));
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
        let (mut tcp, pipe) = Tcp::pair(1, tx, 1024, &SendBudget::new(1024));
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
