//! Per-node HTTPS/QUIC network partitions. A rotated partition stops issuing
//! new CONNECTs. Existing requests retain the old transport until they finish.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{self, Instant, Sleep};

use super::{
    h3, handshake, quic::DialRoute, BoxStream, ClientTls, DialError, DialSetup, NaiveOutbound,
    NaiveProtocol, Proxy,
};
use crate::outbound::h2_stream::Driver;

// Lazily allocate partitions even when a subscription supplies a very large
// insecure-concurrency value. Eviction only releases the cache's reference.
const MAX_CACHED: usize = 64;
const IDLE_CARRIER: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct Pool {
    state: Mutex<State>,
    opening: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NaivePool").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct State {
    slots: VecDeque<Slot>,
    generation: u64,
    next: u32,
    sweeping: bool,
}

struct Slot {
    index: u32,
    route: DialRoute,
    peer: SocketAddr,
    carrier: Arc<Carrier>,
}

impl Slot {
    fn usable(&self) -> bool {
        Instant::now() < self.carrier.expires
            && self.carrier.session.live()
            && (Arc::strong_count(&self.carrier) > 1
                || self.carrier.last_used.lock().unwrap().elapsed() < IDLE_CARRIER)
    }
}

pub(super) enum Transport {
    Http1(BoxStream),
    Shared(Arc<Carrier>),
}

pub(super) struct Carrier {
    pub session: Session,
    expires: Instant,
    last_used: Mutex<Instant>,
}

pub(super) enum Session {
    Http2(h2::client::SendRequest<bytes::Bytes>, Driver),
    Http3(h3::Session),
}

impl Session {
    pub fn transport(self, option: &NaiveOutbound) -> Transport {
        let lifetime = match option.tunnel_timeout {
            0 if cfg!(target_os = "android") => 600,
            0 => 1800,
            seconds => seconds,
        };

        Transport::Shared(Arc::new(Carrier {
            session: self,
            expires: Instant::now() + Duration::from_secs(lifetime.into()),
            last_used: Mutex::new(Instant::now()),
        }))
    }

    fn live(&self) -> bool {
        match self {
            Self::Http2(_, driver) => !driver.is_finished(),
            Self::Http3(session) => session.connection().close_reason().is_none(),
        }
    }
}

impl Pool {
    pub(crate) fn invalidate(&self) {
        let mut state = self.state.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        state.slots.clear();
    }

    pub(super) async fn acquire(
        self: &Arc<Self>,
        option: &NaiveOutbound,
        via: &[&Proxy],
        timeout: Duration,
        tls: &ClientTls,
    ) -> Result<(Transport, SocketAddr, DialSetup), DialError> {
        let fresh = if via.is_empty() {
            DialSetup::Fresh
        } else {
            DialSetup::Unknown
        };
        if option.protocol == NaiveProtocol::Http {
            let (transport, peer) = super::open_transport(option, via, timeout, tls).await?;
            return Ok((transport, peer, fresh));
        }

        let route = DialRoute::current(via, tls);
        let (index, generation) = {
            let mut state = self.state.lock().unwrap();
            let index = state.next;
            state.next = (index + 1) % option.insecure_concurrency.max(1);
            (index, state.generation)
        };
        let stale = || {
            handshake(
                "naive",
                io::Error::new(io::ErrorKind::Interrupted, "network changed"),
            )
        };
        let _opening = self.opening.lock().await;
        {
            let state = self.state.lock().unwrap();
            if generation != state.generation {
                return Err(stale());
            }
            if let Some(slot) = state
                .slots
                .iter()
                .find(|slot| slot.index == index && slot.route.matches(&route) && slot.usable())
            {
                return Ok((
                    Transport::Shared(slot.carrier.clone()),
                    slot.peer,
                    DialSetup::Reused,
                ));
            }
        }

        let (transport, peer) = super::open_transport(option, via, timeout, tls).await?;
        let mut state = self.state.lock().unwrap();
        if generation != state.generation {
            return Err(stale());
        }
        if let Transport::Shared(carrier) = &transport {
            state
                .slots
                .retain(|slot| slot.index != index && slot.usable());
            if state.slots.len() == MAX_CACHED {
                state.slots.pop_front();
            }
            state.slots.push_back(Slot {
                index,
                route,
                peer,
                carrier: carrier.clone(),
            });
            if !state.sweeping {
                state.sweeping = true;
                let weak = Arc::downgrade(self);
                tokio::spawn(async move {
                    loop {
                        time::sleep(Duration::from_secs(15)).await;
                        let Some(pool) = weak.upgrade() else { break };
                        let mut state = pool.state.lock().unwrap();
                        state.slots.retain(Slot::usable);
                        if state.slots.is_empty() {
                            state.sweeping = false;
                            break;
                        }
                    }
                });
            }
        }
        Ok((transport, peer, fresh))
    }
}

pub(super) fn idle_timeout(option: &NaiveOutbound) -> Duration {
    Duration::from_secs(match option.idle_timeout {
        0 if cfg!(target_os = "android") => 300,
        0 => 600,
        seconds => seconds.into(),
    })
}

/// Read and write halves can belong to different tasks (e.g. UoT). Give
/// each waiter its own waker, updating a single shared activity deadline.
pub(super) struct Tunnel {
    inner: BoxStream,
    carrier: Option<Arc<Carrier>>,
    limit: Duration,
    last_activity: Instant,
    read: Option<Pin<Box<Sleep>>>,
    write: Option<Pin<Box<Sleep>>>,
}

impl Tunnel {
    pub fn wrap(
        inner: BoxStream,
        carrier: Option<Arc<Carrier>>,
        option: &NaiveOutbound,
    ) -> BoxStream {
        let limit = idle_timeout(option);
        Box::new(Self {
            inner,
            carrier,
            limit,
            last_activity: Instant::now(),
            read: None,
            write: None,
        })
    }

    // After partition rotation, upstream uses a tenth of the normal
    // inactivity allowance for the old requests.
    fn deadline(&self) -> Instant {
        let expires = self.last_activity + self.limit;
        match &self.carrier {
            Some(carrier) => expires.min(carrier.expires.max(self.last_activity + self.limit / 10)),
            None => expires,
        }
    }

    fn wait(
        timer: &mut Option<Pin<Box<Sleep>>>,
        expires: Instant,
        cx: &mut Context<'_>,
    ) -> io::Result<()> {
        if Instant::now() >= expires {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Naive tunnel idle timeout",
            ));
        }
        let timer = timer.get_or_insert_with(|| Box::pin(time::sleep_until(expires)));
        if timer.as_mut().poll(cx).is_ready() {
            timer.as_mut().reset(expires);
            if timer.as_mut().poll(cx).is_ready() {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        Ok(())
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        if let Some(carrier) = &self.carrier {
            *carrier.last_used.lock().unwrap() = Instant::now();
        }
    }
}

impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let deadline = this.deadline();
        Self::wait(&mut this.read, deadline, cx)?;
        let before = buf.filled().len();
        let result = Pin::new(&mut this.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            this.last_activity = Instant::now();
        }
        result
    }
}

impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let deadline = this.deadline();
        Self::wait(&mut this.write, deadline, cx)?;
        let result = Pin::new(&mut this.inner).poll_write(cx, data);
        if matches!(result, Poll::Ready(Ok(1..))) {
            this.last_activity = Instant::now();
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let deadline = this.deadline();
        Self::wait(&mut this.write, deadline, cx)?;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let deadline = this.deadline();
        Self::wait(&mut this.write, deadline, cx)?;
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(start_paused = true)]
    async fn activity_on_either_half_extends_the_idle_deadline() {
        let (transport, mut peer) = tokio::io::duplex(128);
        let mut tunnel = Tunnel {
            inner: Box::new(transport),
            carrier: None,
            limit: Duration::from_secs(10),
            last_activity: Instant::now(),
            read: None,
            write: None,
        };
        peer.write_u8(1).await.unwrap();
        assert_eq!(tunnel.read_u8().await.unwrap(), 1);
        time::advance(Duration::from_secs(8)).await;
        tunnel.write_u8(2).await.unwrap();
        assert_eq!(peer.read_u8().await.unwrap(), 2);
        time::advance(Duration::from_secs(8)).await;
        peer.write_u8(3).await.unwrap();
        assert_eq!(tunnel.read_u8().await.unwrap(), 3);
        let start = Instant::now();
        let err = tunnel.read_u8().await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= Duration::from_secs(10));
        assert!(start.elapsed() < Duration::from_secs(11));
        assert_eq!(
            tunnel.write_u8(4).await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }
}
