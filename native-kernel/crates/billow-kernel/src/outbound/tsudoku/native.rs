// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! QUIC carried inside authenticated Sudoku packet sessions.
use super::{
    handshake::Hello,
    invalid,
    packets::{Packets, MAX_WIRE},
    BoxStream, Key, TsudokuOutbound,
};
use crate::outbound::{
    quic::{QuicStream, RelayedSocket},
    udp::PacketTransport,
    warp::spki_of_certificate,
};
use quinn::{crypto::rustls::QuicClientConfig, Connection, Endpoint};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::ring,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{timeout, timeout_at, Instant};
use tokio_util::sync::CancellationToken;

/// The QUIC proof of possession must use the Ed25519 public key derived
/// from this specific authenticated exchange. There is no public CA or SNI.
#[derive(Debug)]
struct SessionPin(Vec<u8>);

impl SessionPin {
    fn new(export: &Key) -> Self {
        let key = ed25519_dalek::SigningKey::from_bytes(export).verifying_key();
        // RFC 8410 SubjectPublicKeyInfo for an Ed25519 public key.
        let mut spki = vec![
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
        ];
        spki.extend_from_slice(key.as_bytes());
        Self(spki)
    }
}

impl ServerCertVerifier for SessionPin {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if chain.is_empty() && spki_of_certificate(cert).as_ref() == Some(&self.0) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "Sudoku QUIC certificate does not match the session".into(),
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General(
            "Sudoku QUIC requires TLS 1.3".into(),
        ))
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            sig,
            &ring::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

fn client_config(export: &Key) -> io::Result<quinn::ClientConfig> {
    let mut provider = ring::default_provider();
    provider.kx_groups = vec![ring::kx_group::X25519];
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(SessionPin::new(export)))
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"tsudoku".to_vec()];
    tls.enable_sni = false;
    tls.resumption = rustls::client::Resumption::disabled();
    let crypto = QuicClientConfig::try_from(tls).map_err(io::Error::other)?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(Duration::from_secs(30).try_into().unwrap()))
        .initial_mtu(1452)
        .mtu_discovery_config(None)
        .max_concurrent_uni_streams(0u32.into())
        .max_concurrent_bidi_streams(0u32.into())
        .congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
    cfg.transport_config(Arc::new(transport));
    Ok(cfg)
}

async fn negotiate(
    socket: &mut PacketTransport,
    option: &TsudokuOutbound,
) -> io::Result<(Packets, Key)> {
    let (hello, wire) = Hello::start(option, true)?;
    if wire.len() > MAX_WIRE {
        return Err(invalid("Sudoku UDP hello exceeds packet limit"));
    }
    let mut buf = vec![0; MAX_WIRE + 1];
    loop {
        socket.send(&wire).await?;
        let next = Instant::now() + Duration::from_millis(400);
        while let Ok(n) = timeout_at(next, socket.recv(&mut buf)).await {
            let n = n?;
            if n > MAX_WIRE {
                continue;
            }
            if let Ok(reply) = hello.finish(&mut &buf[..n]).await {
                return Ok((
                    Packets::new(&hello.up, &reply.down, option.entropy, option.rate),
                    reply.export,
                ));
            }
        }
    }
}

pub(super) struct Session {
    connection: Connection,
    endpoint: Endpoint,
    active: Arc<AtomicUsize>,
}

impl Session {
    pub async fn start(
        mut socket: PacketTransport,
        peer: SocketAddr,
        option: &TsudokuOutbound,
        limit: Duration,
    ) -> io::Result<Self> {
        let (mut packets, export) = negotiate(&mut socket, option).await?;
        let config = client_config(&export)?;
        let shutdown = CancellationToken::new();
        let closed = shutdown.clone();
        let bridge = RelayedSocket::spawn(peer, false, move |mut outgoing, incoming| async move {
            let mut buf = vec![0; MAX_WIRE + 1];
            let error = 'run: loop {
                tokio::select! {
                    _ = closed.cancelled() => return,
                    send = outgoing.recv() => {
                        let Some((_, data, _)) = send else { return };
                        for packet in packets.encode(&data) {
                            match timeout(limit, socket.send(&packet)).await {
                                Ok(Ok(())) => {},
                                Ok(Err(e)) => break 'run e,
                                Err(e) => break 'run io::Error::new(io::ErrorKind::TimedOut, e),
                            }
                        }
                    }
                    recv = socket.recv(&mut buf) => match recv {
                        Ok(n) => if let Some(data) = packets.decode(&buf[..n]) {
                            if !data.is_empty() {
                                let _ = incoming.try_send(Ok((peer, data)));
                            }
                        },
                        Err(e) => break e,
                    }
                }
            };
            let _ = incoming.send(Err(error)).await;
        });
        let runtime =
            quinn::default_runtime().ok_or_else(|| io::Error::other("no Quinn async runtime"))?;
        let endpoint = Endpoint::new_with_abstract_socket(
            Default::default(),
            None,
            Arc::new(bridge),
            runtime,
        )?;
        let connection = endpoint
            .connect_with(config, peer, "tsudoku")
            .map_err(io::Error::other)?
            .await?;
        let active = Arc::new(AtomicUsize::new(0));
        let streams = Arc::downgrade(&active);
        let conn = connection.clone();
        // Keep live streams through NAT expiry. With no open streams let
        // Quinn idle out and release the packet association, even if a
        // stale handle remains in the per-node cache.
        tokio::spawn(async move {
            let _guard = shutdown.drop_guard();
            loop {
                let delay = Duration::from_millis(10000 + u64::from(rand::random::<u16>()) % 10000);
                tokio::select! {
                    _ = conn.closed() => return,
                    _ = tokio::time::sleep(delay) => {
                        let Some(streams) = streams.upgrade() else { return };
                        if streams.load(Ordering::Relaxed)>0 {
                            let _ = conn.send_datagram(bytes::Bytes::new());
                        }
                    }
                }
            }
        });
        Ok(Self {
            connection,
            endpoint,
            active,
        })
    }

    pub async fn open(&self, request: &[u8]) -> io::Result<BoxStream> {
        let (mut send, recv) = self.connection.open_bi().await?;
        send.write_all(request).await.map_err(io::Error::other)?;
        let inner = QuicStream::new(send, recv, self.connection.clone(), self.endpoint.clone());
        self.active.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(Stream {
            inner,
            active: self.active.clone(),
        }))
    }
}

struct Stream {
    inner: QuicStream,
    active: Arc<AtomicUsize>,
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
}
impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
