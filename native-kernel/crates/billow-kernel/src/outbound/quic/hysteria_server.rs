//! Inbound Hysteria2 packet codecs for a staged single-datagram socket.
//! The obfuscator owns state for the entire UDP listener, keyed by client.

use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use super::webrtc::server::{Input, Server};
use super::{salamander_frame, salamander_unframe, Gecko, Obfs, Salamander};

enum Codec {
    Salamander(Salamander),
    Gecko(Gecko),
    WebRtc(Mutex<Server>),
}

struct Socket {
    inner: Arc<dyn AsyncUdpSocket>,
    codec: Codec,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hysteria2Socket").finish_non_exhaustive()
    }
}

pub(crate) fn wrap(
    inner: Arc<dyn AsyncUdpSocket>,
    obfs: Option<Obfs>,
    limit: usize,
) -> io::Result<Arc<dyn AsyncUdpSocket>> {
    let codec = match obfs {
        None => return Ok(inner),
        Some(Obfs::Salamander(v)) => Codec::Salamander(v),
        Some(Obfs::Gecko(v)) => Codec::Gecko(v),
        Some(Obfs::WebRtc(v)) => {
            Codec::WebRtc(Mutex::new(Server::new(v.expose().as_bytes(), limit)))
        }
        _ => return Err(io::ErrorKind::Unsupported.into()),
    };
    Ok(Arc::new(Socket { inner, codec }))
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn try_send(&self, packet: &Transmit<'_>) -> io::Result<()> {
        let frames = match &self.codec {
            Codec::Salamander(v) => vec![salamander_frame(&v.password, packet.contents)],
            Codec::Gecko(v) => v.frames(packet.contents),
            Codec::WebRtc(v) => v
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .frames(packet.destination, packet.contents)?,
        };
        for frame in frames {
            self.inner.try_send(&Transmit {
                contents: &frame,
                segment_size: None,
                ..*packet
            })?;
        }
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        if bufs.is_empty() || meta.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut wire = [0; 4096];
        for _ in 0..64 {
            let n = ready!(self.inner.poll_recv(
                cx,
                &mut [IoSliceMut::new(&mut wire)],
                &mut meta[..1]
            ))?;
            if n == 0 {
                continue;
            }
            let peer = meta[0].addr;
            let packet = &mut wire[..meta[0].len];
            let decoded;
            let data = match &self.codec {
                Codec::Salamander(v) => {
                    let len = salamander_unframe(&v.password, packet);
                    &packet[..len]
                }
                Codec::Gecko(v) => {
                    let len = salamander_unframe(&v.password, packet);
                    let Some(payload) = v.accept(peer, &packet[..len]) else {
                        continue;
                    };
                    decoded = payload;
                    &decoded[..]
                }
                Codec::WebRtc(v) => {
                    let input = v
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .accept(peer, packet);
                    match input {
                        Some(Input::Payload(payload)) => {
                            decoded = payload;
                            &decoded[..]
                        }
                        Some(Input::Reply(reply)) => {
                            // Both STUN and DTLS retransmit dropped handshake flights.
                            let _ = self.inner.try_send(&Transmit {
                                destination: peer,
                                contents: &reply,
                                segment_size: None,
                                ecn: None,
                                src_ip: None,
                            });
                            continue;
                        }
                        None => continue,
                    }
                }
            };
            if data.is_empty() || data.len() > bufs[0].len() {
                continue;
            }
            bufs[0][..data.len()].copy_from_slice(data);
            meta[0].len = data.len();
            meta[0].stride = data.len();
            return Poll::Ready(Ok(1));
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
