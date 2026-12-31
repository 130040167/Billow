//! Naive HTTP/3 on a staged kernel listener.
use std::io;
use std::sync::Arc;

use futures_util::{stream::FuturesUnordered, StreamExt};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use quinn::{crypto::rustls::QuicServerConfig, Connection, Endpoint, ServerConfig};
use tokio::time::timeout;

use super::{
    negotiate, response, Connect, Session, SessionContext, Updates, IDLE, MAX_HEAD, MAX_STREAMS,
};
use crate::config::extra_inbound::InboundKind;
use crate::engine::{
    canonical_addr,
    forward_udp::{Listener, StagedSocket},
};
use crate::outbound::quic::CongestionController;
use crate::outbound::{self, h3, naive::H3ConnectStream};

fn endpoint(listener: &Arc<Listener>) -> io::Result<Endpoint> {
    let mut tls = listener
        .entry
        .tls
        .as_ref()
        .expect("Naive QUIC requires TLS")
        .config
        .as_ref()
        .clone();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let crypto = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    transport.max_idle_timeout(Some(IDLE.try_into().expect("idle timeout")));
    transport.max_concurrent_uni_streams(8u32.into());
    if let InboundKind::Naive {
        congestion,
        initial_window,
    } = listener.entry.kind
    {
        match congestion {
            CongestionController::NewReno => {
                transport.congestion_controller_factory(Arc::new(
                    quinn::congestion::NewRenoConfig::default(),
                ));
            }
            CongestionController::Bbr => {
                let mut bbr = quinn::congestion::BbrConfig::default();
                bbr.initial_window(initial_window);
                transport.congestion_controller_factory(Arc::new(bbr));
            }
            CongestionController::Default | CongestionController::Cubic => {}
        }
    }
    config.transport_config(Arc::new(transport));
    Endpoint::new_with_abstract_socket(
        Default::default(),
        Some(config),
        Arc::new(StagedSocket(Arc::downgrade(listener))),
        Arc::new(quinn::TokioRuntime),
    )
}

pub(in crate::engine) async fn serve_quic(
    listener: Listener,
    context: Arc<SessionContext>,
    updates: Updates,
) {
    if let Err(error) = run(Arc::new(listener), &context, updates).await {
        tracing::warn!(%error, "Naive QUIC listener stopped");
    }
}

async fn run(
    listener: Arc<Listener>,
    context: &SessionContext,
    updates: Updates,
) -> io::Result<()> {
    let endpoint = endpoint(&listener)?;
    let slots = context
        .counters
        .naive_quic_slots
        .get_or_init(|| tokio::sync::Semaphore::new(context.limits.max_sessions));
    let local = listener.socket.local_addr()?;
    let mut connections = FuturesUnordered::new();
    let mut id = 0_u64;
    loop {
        tokio::select! {
            Some(_) = connections.next(), if !connections.is_empty() => (),
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { return Ok(()) };
                let Ok(permit) = slots.try_acquire() else {
                    incoming.refuse();
                    continue;
                };
                id = id.wrapping_add(1);
                let session = Session {
                    context, local, id,
                    entry: listener.entry.clone(),
                    listeners: updates.clone(),
                    peer: canonical_addr(incoming.remote_address()),
                };
                let drive = async move {
                    let _permit = permit;
                    if let Ok(Ok(connection)) = timeout(context.limits.handshake_timeout, incoming).await {
                        let _ = session.http3(connection).await;
                    }
                };
                let runtime = &context.runtime;
                connections.push(Box::pin(runtime.groups.egress.scope(outbound::with_tcp_keepalive(
                    runtime.config.tcp_keepalive,
                    outbound::with_dial_ipv6(runtime.groups.ipv6.clone(),
                        outbound::with_direct_hosts(runtime.hosts.clone(), drive)),
                ))));
            }
        }
    }
}

impl Session<'_> {
    async fn http3(&self, connection: Connection) -> io::Result<()> {
        let _controls = timeout(
            self.context.limits.handshake_timeout,
            h3::control_streams(&connection, &[(6, MAX_HEAD as u64)]),
        )
        .await
        .map_err(io::Error::other)??;
        let limit = self.context.limits.max_sessions.clamp(1, MAX_STREAMS);
        let mut streams = FuturesUnordered::new();
        loop {
            tokio::select! {
                Some(_) = streams.next(), if !streams.is_empty() => (),
                incoming = connection.accept_bi() => {
                    let Ok((send, recv)) = incoming else { return Ok(()) };
                    let permit = self.stream_permit();
                    if streams.len() >= limit || permit.is_none() {
                        let mut send = send;
                        let _ = send.reset(0x10bu32.into());
                        continue;
                    }
                    streams.push(Box::pin(async move {
                        let _permit = permit;
                        self.http3_request(send, recv).await
                    }));
                }
            }
        }
    }

    async fn http3_request(
        &self,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) -> io::Result<()> {
        let handshake = async {
            let Some((1, data)) = h3::read_frame_limited(&mut recv, MAX_HEAD as u64).await? else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            let result = self.parse_h3(&data);
            let response = response(&result);
            let status = response.status();
            let mut headers = vec![(":status", status.as_str())];
            headers.extend(
                response
                    .headers()
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.to_str().expect("ASCII response"))),
            );
            let payload = h3::encode_field_section(&headers);
            let mut head = vec![1];
            h3::encode_varint(payload.len() as u64, &mut head);
            head.extend_from_slice(&payload);
            send.write_all(&head).await.map_err(io::Error::other)?;
            Ok::<_, io::Error>(result)
        };
        let connect = timeout(self.context.limits.handshake_timeout, handshake)
            .await
            .map_err(io::Error::other)??;
        if let Ok(connect) = connect {
            let stream = H3ConnectStream::new(send, recv);
            let _ = self.route(connect, Box::new(stream)).await;
        } else {
            let _ = send.finish();
        }
        Ok(())
    }

    fn parse_h3(&self, data: &[u8]) -> Result<Connect, StatusCode> {
        const BAD: StatusCode = StatusCode::BAD_REQUEST;
        let mut headers = HeaderMap::new();
        let (mut method, mut authority) = (None, None);
        let mut extra = false;
        for (key, value) in h3::decode_field_section_limited(data, MAX_HEAD).map_err(|_| BAD)? {
            match key.as_str() {
                ":method" if method.is_none() && headers.is_empty() => method = Some(value),
                ":authority" if authority.is_none() && headers.is_empty() => {
                    authority = Some(value)
                }
                ":path" | ":scheme" if headers.is_empty() => extra = true,
                _ => {
                    let key = HeaderName::from_lowercase(key.as_bytes()).map_err(|_| BAD)?;
                    let value = HeaderValue::from_str(&value).map_err(|_| BAD)?;
                    headers.try_append(key, value).map_err(|_| BAD)?;
                }
            }
        }
        let method = method.ok_or(BAD)?;
        if method == "CONNECT" && extra {
            return Err(BAD);
        }
        negotiate(
            &method,
            authority.as_deref().unwrap_or_default(),
            &headers,
            self.auth(),
            false,
        )
    }
}
