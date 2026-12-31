use std::io;
use std::net::SocketAddr;
use std::pin::Pin;

use crate::outbound::BoxStream;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio_rustls::server::TlsStream;

type Tls = Box<TlsStream<TcpStream>>;

pub(super) enum InboundStream {
    Tcp(TcpStream),
    Tls(Tls),
    Tunnel(BoxStream, SocketAddr),
}

impl InboundStream {
    pub fn socket(&self) -> Option<&TcpStream> {
        match self {
            Self::Tcp(stream) => Some(stream),
            Self::Tls(stream) => Some(stream.get_ref().0),
            Self::Tunnel(..) => None,
        }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        match self {
            Self::Tcp(stream) => stream.local_addr(),
            Self::Tls(stream) => stream.get_ref().0.local_addr(),
            Self::Tunnel(_, local) => Ok(*local),
        }
    }

    pub fn into_split(self) -> (InboundRead, InboundWrite) {
        match self {
            Self::Tcp(stream) => {
                let (rx, tx) = stream.into_split();
                (InboundRead::Tcp(rx), InboundWrite::Tcp(tx))
            }
            Self::Tunnel(stream, _) => {
                let (rx, tx) = tokio::io::split(stream);
                (InboundRead::Tunnel(rx), InboundWrite::Tunnel(tx))
            }
            Self::Tls(stream) => {
                let (rx, tx) = tokio::io::split(stream);
                (InboundRead::Tls(rx), InboundWrite::Tls(tx))
            }
        }
    }
}

pub(super) enum InboundRead {
    Tcp(OwnedReadHalf),
    Tls(ReadHalf<Tls>),
    Tunnel(ReadHalf<BoxStream>),
}

pub(super) enum InboundWrite {
    Tcp(OwnedWriteHalf),
    Tls(WriteHalf<Tls>),
    Tunnel(WriteHalf<BoxStream>),
}

macro_rules! dispatch {
    ($self:expr, $method:ident, $($args:expr),+ $(,)?) => {
        match $self.get_mut() {
            Self::Tcp(stream) => Pin::new(stream).$method($($args),+),
            Self::Tls(stream) => Pin::new(stream).$method($($args),+),
            Self::Tunnel(stream, ..) => Pin::new(stream).$method($($args),+),
        }
    };
}

macro_rules! impl_read {
    ($ty:ty) => {
        impl AsyncRead for $ty {
            fn poll_read(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                dispatch!(self, poll_read, cx, buf)
            }
        }
    };
}

macro_rules! impl_write {
    ($ty:ty) => {
        impl AsyncWrite for $ty {
            fn poll_write(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                data: &[u8],
            ) -> Poll<io::Result<usize>> {
                dispatch!(self, poll_write, cx, data)
            }

            fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                dispatch!(self, poll_flush, cx)
            }

            fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                dispatch!(self, poll_shutdown, cx)
            }
        }
    };
}

impl_read!(InboundStream);
impl_read!(InboundRead);
impl_write!(InboundStream);
impl_write!(InboundWrite);
