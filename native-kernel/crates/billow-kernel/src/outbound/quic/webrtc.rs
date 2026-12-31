//! Hysteria2 WebRTC transport, derived from Mihomo transport/webrtc-obfs
//! (GPL-3.0, 4629332). STUN, DTLS and the resulting SRTP session always use
//! the same UDP socket, including when that socket is a proxy association.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use quinn::udp::{RecvMeta, Transmit};
use quinn::AsyncUdpSocket;

use super::LayeredSocket;

mod dtls;
mod media;
pub(super) mod server;
mod stun;

pub(super) struct Session {
    tx: Mutex<media::Sender>,
    rx: Mutex<Incoming>,
}

struct Incoming {
    media: media::Receiver,
    // At most one GRO batch, drained before polling the network for more.
    packets: VecDeque<Vec<u8>>,
    meta: RecvMeta,
}

struct Peer<'a> {
    socket: &'a Arc<dyn AsyncUdpSocket>,
    addr: SocketAddr,
}

impl Peer<'_> {
    async fn send(&self, request: &[u8]) -> io::Result<()> {
        let mut poller = self.socket.clone().create_io_poller();
        loop {
            let result = self.socket.try_send(&Transmit {
                destination: self.addr,
                ecn: None,
                contents: request,
                segment_size: None,
                src_ip: None,
            });
            match result {
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    poll_fn(|cx| poller.as_mut().poll_writable(cx)).await?;
                }
                _ => return result,
            }
        }
    }

    async fn exchange<T>(
        &self,
        request: &[u8],
        accept: impl Fn(&[u8]) -> io::Result<Option<T>>,
    ) -> io::Result<T> {
        let mut buf = [0; 2048];
        let mut meta = [RecvMeta::default()];
        for _ in 0..6 {
            self.send(request).await?;
            let receive = async {
                loop {
                    let n = poll_fn(|cx| {
                        self.socket
                            .poll_recv(cx, &mut [IoSliceMut::new(&mut buf)], &mut meta)
                    })
                    .await?;
                    if n == 0 || meta[0].addr != self.addr || meta[0].len == 0 {
                        continue;
                    }
                    let stride = if meta[0].stride == 0 {
                        meta[0].len
                    } else {
                        meta[0].stride
                    };
                    for part in buf[..meta[0].len].chunks(stride) {
                        if let Some(value) = accept(part)? {
                            return Ok(value);
                        }
                    }
                }
            };
            if let Ok(result) = tokio::time::timeout(Duration::from_millis(300), receive).await {
                return result;
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "WebRTC peer did not answer",
        ))
    }
}

impl Session {
    pub(super) async fn open(
        socket: &Arc<dyn AsyncUdpSocket>,
        addr: SocketAddr,
        password: &[u8],
    ) -> io::Result<Self> {
        let peer = Peer { socket, addr };
        let binding = stun::Binding::new(password);
        peer.exchange(binding.request(), |reply| {
            Ok(binding.accepts(reply).then_some(()))
        })
        .await?;
        let random = rand::random();
        let hello = peer
            .exchange(&dtls::initial(&random), |reply| {
                if reply.first() != Some(&22) || reply.get(13) != Some(&3) {
                    return Ok(None);
                }
                dtls::Hello::retry(random, reply).map(Some)
            })
            .await?;
        let finish = peer
            .exchange(&hello.flight, |reply| {
                if reply.first() != Some(&22) || reply.get(13) != Some(&2) {
                    return Ok(None);
                }
                hello.accept(reply).map(Some)
            })
            .await?;
        peer.exchange(&finish.flight, |reply| {
            if reply.first() != Some(&20) {
                return Ok(None);
            }
            finish.accept(reply).map(Some)
        })
        .await?;
        let material = finish.material();
        Ok(Self {
            tx: Mutex::new(media::Sender::new(&material)),
            rx: Mutex::new(Incoming {
                media: media::Receiver::new(&material),
                packets: VecDeque::new(),
                meta: RecvMeta::default(),
            }),
        })
    }

    pub(super) fn start_keepalive(socket: &Arc<LayeredSocket>) {
        let weak = Arc::downgrade(socket);
        tokio::spawn(async move {
            let interval = Duration::from_millis(20);
            loop {
                tokio::time::sleep(interval).await;
                let Some(socket) = weak.upgrade() else { return };
                let Some(session) = &socket.webrtc else {
                    return;
                };
                let mut tx = session.tx.lock().unwrap_or_else(|e| e.into_inner());
                if Instant::now().duration_since(tx.last_sent) < interval {
                    continue;
                }
                let Ok(frames) = tx.frames(&[]) else { return };
                // An idle keepalive may be skipped if the socket is congested.
                let _ = socket.inner.try_send(&Transmit {
                    destination: socket.destination(socket.base),
                    ecn: None,
                    contents: &frames[0],
                    segment_size: None,
                    src_ip: None,
                });
            }
        });
    }

    pub(super) fn frames(&self, data: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        self.tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frames(data)
    }

    pub(super) fn poll_recv(
        &self,
        socket: &LayeredSocket,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        if bufs.is_empty() || meta.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        // A stream of malformed datagrams must not monopolise Quinn's executor.
        let mut budget = 64;
        loop {
            let mut delivered = 0;
            for (buf, info) in bufs.iter_mut().zip(meta.iter_mut()) {
                let Some(data) = rx.packets.pop_front() else {
                    break;
                };
                if data.len() > buf.len() {
                    // All Quinn receive buffers have the same capacity.
                    break;
                }
                buf[..data.len()].copy_from_slice(&data);
                socket.observe_receive(&data);
                *info = rx.meta;
                info.len = data.len();
                info.stride = data.len();
                delivered += 1;
            }
            if delivered > 0 {
                return Poll::Ready(Ok(delivered));
            }
            if !rx.packets.is_empty() {
                continue;
            }
            if budget == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            budget -= 1;
            let mut received = [RecvMeta::default()];
            let n = std::task::ready!(socket.inner.poll_recv(cx, &mut bufs[..1], &mut received))?;
            let info = received[0];
            if n == 0
                || info.len == 0
                || info.addr.ip() != socket.base.ip()
                || !socket.accepts(info.addr)
                || (socket.hop.is_none() && info.addr != socket.base)
            {
                continue;
            }
            rx.meta = info;
            rx.meta.addr = socket.base;
            let stride = if info.stride == 0 {
                info.len
            } else {
                info.stride
            };
            for frame in bufs[0][..info.len].chunks_mut(stride) {
                if let Some(data) = rx.media.accept(frame) {
                    rx.packets.push_back(data);
                }
            }
        }
    }
}
