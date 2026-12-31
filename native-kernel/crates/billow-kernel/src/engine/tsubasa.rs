// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Own the UDP socket only for this listener generation. A reload cancels
//! the handshake state, sessions, and application streams together.
use super::{forward_udp::Listener, ExtraInbound, InboundListeners, InboundStream, SessionContext};
use crate::{
    config::tsubasa::Listener as Options,
    outbound::{
        self,
        tsubasa::{Accepted, Server, Stream},
    },
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::{net::SocketAddr, sync::Arc};
use tokio::sync::{mpsc, watch, Notify};

type Updates = watch::Receiver<Option<Arc<InboundListeners>>>;

pub(super) async fn serve(
    listener: Listener,
    opts: Arc<Options>,
    context: Arc<SessionContext>,
    updates: Updates,
) {
    let (output, mut packets) = mpsc::channel(512);
    let (accepted, mut incoming) = mpsc::channel(64);
    let limit = context.limits.max_sessions.min(1024);
    let mut server = match Server::new(opts, limit, output, accepted).await {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(%err, "Tsubasa listener failed to initialize");
            return;
        }
    };
    let Ok(local) = listener.socket.local_addr() else {
        return;
    };
    let mut buffer = vec![0; 65536];
    let mut streams = FuturesUnordered::new();
    let mut id = 0u64;
    loop {
        tokio::select! {
            result = listener.socket.recv_from(&mut buffer) => {
                let Ok((n, peer)) = result else { break };
                server.receive(peer, &buffer[..n]);
            }
            Some((peer, data)) = packets.recv() => {
                let _ = listener.socket.send_to(&data, peer).await;
            }
            Some(stream) = incoming.recv() => {
                if streams.len() >= limit { continue; }
                id = id.wrapping_add(1);
                let route = route(stream, local, id, &listener.entry, &context, updates.clone());
                let runtime = &context.runtime;
                streams.push(Box::pin(runtime.groups.egress.scope(outbound::with_tcp_keepalive(
                    runtime.config.tcp_keepalive,
                    outbound::with_dial_ipv6(runtime.groups.ipv6.clone(),
                        outbound::with_direct_hosts(runtime.hosts.clone(), route)),
                ))));
            }
            Some(()) = streams.next(), if !streams.is_empty() => {}
        }
    }
}

async fn route(
    stream: Accepted,
    local: SocketAddr,
    id: u64,
    entry: &ExtraInbound,
    context: &SessionContext,
    updates: Updates,
) {
    let peer = super::canonical_addr(stream.peer);
    match stream.stream {
        Stream::Tcp(tcp) => {
            let mut request = super::forward_request(stream.target.host, stream.target.port);
            request.auth_user = stream.user;
            let close = Arc::new(Notify::new());
            let auth = crate::inbound::InboundAuth::none();
            tokio::select! {
                _ = close.notified() => {}
                _ = super::serve_request(
                    InboundStream::Tunnel(tcp, local), peer, id, Ok(request), context, &close,
                    &auth, entry, local, updates,
                ) => {}
            }
        }
        Stream::Udp(mut rx, tx) => {
            let (send, packets) = mpsc::channel(16);
            let (replies, mut recv) = mpsc::channel(16);
            let route = super::route_tunnel_udp(
                context,
                entry,
                id,
                local,
                peer,
                stream.user,
                packets,
                replies,
            );
            let upload = async {
                while let Ok(Some(packet)) = rx.recv().await {
                    if send.send(packet).await.is_err() {
                        break;
                    }
                }
            };
            let download = async {
                while let Some((_, data)) = recv.recv().await {
                    if tx.send(&stream.target, &data).await.is_err() {
                        break;
                    }
                }
            };
            tokio::select! { _ = route => {}, _ = upload => {}, _ = download => {} }
        }
    }
}
