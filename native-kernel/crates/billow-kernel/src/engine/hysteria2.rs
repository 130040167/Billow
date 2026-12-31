//! Authenticated Hysteria2 listener. A QUIC connection accepts one HTTP/3
//! authentication request, then multiplexes TCP streams and UDP sessions.
//! The listener generation owns all work, including in-flight authentication.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use futures_util::{stream::FuturesUnordered, StreamExt};
use quinn::{
    crypto::rustls::QuicServerConfig, Connection, Endpoint, RecvStream, SendStream, ServerConfig,
};
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, watch, Notify, Semaphore};
use tokio::time::timeout;

use super::{
    canonical_addr, forward_request,
    forward_udp::{Listener, StagedSocket},
    route_tunnel_udp, ExtraInbound, InboundListeners, InboundStream, SessionContext,
    TunnelDatagram,
};
use crate::config::hysteria2::Listener as Options;
use crate::inbound::{self, InboundAuth, Protocol};
use crate::keys::Secret;
use crate::outbound::{self, h3, quic, udp, Target};

const MAX_HEAD: usize = 16 * 1024;
const MAX_STREAMS: usize = 100;
const MAX_ADDRESS: usize = 2048;
const MAX_PADDING: usize = 4096;

type Updates = watch::Receiver<Option<Arc<InboundListeners>>>;

struct Session<'a> {
    context: &'a SessionContext,
    opts: &'a Options,
    entry: Arc<ExtraInbound>,
    listeners: Updates,
    id: u64,
    peer: SocketAddr,
    local: SocketAddr,
}

fn endpoint(
    listener: &Arc<Listener>,
    opts: &Options,
    limit: usize,
    socket: Arc<dyn quinn::AsyncUdpSocket>,
) -> io::Result<Endpoint> {
    let mut tls = listener
        .entry
        .tls
        .as_ref()
        .expect("Hysteria2 requires TLS")
        .config
        .as_ref()
        .clone();
    tls.alpn_protocols.clone_from(&opts.alpn);
    let crypto = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    let mut bbr = quinn::congestion::BbrConfig::default();
    bbr.initial_window(opts.initial_window);
    transport
        .congestion_controller_factory(Arc::new(bbr))
        .stream_receive_window(opts.stream_window.into())
        .receive_window(opts.connection_window.into())
        .keep_alive_interval(Some(std::time::Duration::from_secs(10)))
        .max_idle_timeout(Some(opts.idle.try_into().map_err(io::Error::other)?))
        .max_concurrent_uni_streams(8u32.into())
        .max_concurrent_bidi_streams((limit.clamp(1, MAX_STREAMS) as u32).into())
        .datagram_receive_buffer_size(Some(256 * 1024))
        .datagram_send_buffer_size(256 * 1024);
    config.transport_config(Arc::new(transport));
    Endpoint::new_with_abstract_socket(
        Default::default(),
        Some(config),
        socket,
        Arc::new(quinn::TokioRuntime),
    )
}

pub(super) async fn serve(
    listener: Listener,
    opts: Arc<Options>,
    context: Arc<SessionContext>,
    updates: Updates,
) {
    if let Err(error) = run(Arc::new(listener), &opts, &context, updates).await {
        tracing::warn!(%error, "Hysteria2 listener stopped");
    }
}

async fn run(
    listener: Arc<Listener>,
    opts: &Options,
    context: &SessionContext,
    updates: Updates,
) -> io::Result<()> {
    let limit = context.limits.max_sessions;
    let (socket, sessions) = quic::hysteria_server_socket(
        Arc::new(StagedSocket(Arc::downgrade(&listener))),
        opts.obfs(),
        limit,
    )?;
    let endpoint = endpoint(&listener, opts, limit, socket)?;
    let slots = context
        .counters
        .hysteria2_quic_slots
        .get_or_init(|| Semaphore::new(context.limits.max_sessions));
    let local = listener.socket.local_addr()?;
    let mut connections = FuturesUnordered::new();
    let mut id = 0_u64;
    loop {
        tokio::select! {
            // Release finished and superseded sessions before admitting new ones.
            biased;
            Some(_) = connections.next(), if !connections.is_empty() => (),
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { return Ok(()) };
                // Claim before authentication so failures and timeouts also
                // discard their media keys. Ignore stale queued Initials.
                let Some(lease) = sessions.claim(&incoming) else {
                    incoming.ignore();
                    continue;
                };
                let Ok(permit) = slots.try_acquire() else {
                    incoming.refuse();
                    continue;
                };
                id = id.wrapping_add(1);
                let session = Session {
                    context, opts,local, id,
                    entry: listener.entry.clone(),
                    listeners: updates.clone(),
                    peer: canonical_addr(incoming.remote_address()),
                };
                let drive = lease.hold(async move {
                    let _permit = permit;
                    let handshake = async {
                        let connection = incoming.await.map_err(io::Error::other)?;
                        let (user, controls) = authenticate(&connection,opts).await?;
                        Ok::<_,io::Error>((connection,user,controls))
                    };
                    if let Ok(Ok((connection,user,_controls))) = timeout(context.limits.handshake_timeout, handshake).await {
                        session.accept(&connection, &user).await;
                    }
                });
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

fn validate_authentication(users: &[(String, Secret)], head: &[u8]) -> Option<String> {
    let mut credential = None;
    let mut pseudo = [false; 4];
    let mut regular = false;
    for (key, value) in h3::decode_field_section_limited(head, MAX_HEAD).ok()? {
        if key.starts_with(':') {
            let index = match (key.as_str(), value.as_str()) {
                (":method", "POST") => 0,
                (":scheme", "https") => 1,
                (":authority", "hysteria") => 2,
                (":path", "/auth") => 3,
                _ => return None,
            };
            if regular || pseudo[index] {
                return None;
            }
            pseudo[index] = true;
        } else {
            regular = true;
            http::HeaderName::from_lowercase(key.as_bytes()).ok()?;
            http::HeaderValue::from_str(&value).ok()?;
            if key == "hysteria-auth" && credential.replace(value).is_some() {
                return None;
            }
        }
    }
    if !pseudo.iter().all(|v| *v) {
        return None;
    }
    let credential = credential?;
    let mut user = None;
    for (name, password) in users {
        if bool::from(credential.as_bytes().ct_eq(password.expose().as_bytes())) {
            user = Some(name.clone());
        }
    }
    user
}

async fn authenticate(
    connection: &Connection,
    opts: &Options,
) -> io::Result<(String, Vec<SendStream>)> {
    // Hysteria2 carries raw QUIC DATAGRAMs. Advertising SETTINGS_H3_DATAGRAM
    // makes quic-go's HTTP/3 reader consume the proxy replies as HTTP data.
    let controls = h3::control_streams(connection, &[(6, MAX_HEAD as u64)]).await?;
    let (mut send, mut recv) = connection.accept_bi().await.map_err(io::Error::other)?;
    let Some((1, head)) = h3::read_frame_limited(&mut recv, MAX_HEAD as u64).await? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let user = validate_authentication(&opts.users, &head);
    let rx = if opts.ignore_client_bandwidth {
        "auto"
    } else {
        "0"
    };
    let payload = if user.is_some() {
        h3::encode_field_section(&[
            (":status", "233"),
            ("hysteria-udp", "true"),
            ("hysteria-cc-rx", rx),
        ])
    } else {
        h3::encode_field_section(&[(":status", "404")])
    };
    let mut reply = vec![1];
    h3::encode_varint(payload.len() as u64, &mut reply);
    reply.extend(payload);
    send.write_all(&reply).await.map_err(io::Error::other)?;
    send.finish().map_err(io::Error::other)?;
    let Some(user) = user else {
        // Keep the connection alive until the 404 is acknowledged or the
        // outer handshake deadline expires.
        let _ = send.stopped().await;
        return Err(io::ErrorKind::PermissionDenied.into());
    };
    Ok((user, controls))
}

impl Session<'_> {
    async fn accept(&self, connection: &Connection, user: &str) {
        let slots = self
            .context
            .counters
            .hysteria2_stream_slots
            .get_or_init(|| Semaphore::new(self.context.limits.max_sessions));
        let mut streams = FuturesUnordered::new();
        let mut routes = FuturesUnordered::new();
        let mut uploads = HashMap::new();
        let mut fragments = udp::Hysteria2ListenerFragments::default();
        loop {
            tokio::select! {
                Some(_) = streams.next(), if !streams.is_empty() => (),
                Some(session) = routes.next(), if !routes.is_empty() => { uploads.remove(&session); },
                incoming = connection.accept_bi() => {
                    let Ok((mut send,recv)) = incoming else { return };
                    let Ok(permit) = slots.try_acquire() else {
                        let _ = send.reset(0x10bu32.into());
                        continue;
                    };
                    streams.push(Box::pin(async move {
                        let _permit = permit;
                        self.tcp(send, recv, user).await
                    }));
                }
                incoming = connection.read_datagram() => {
                    let Ok(datagram) = incoming else {return};
                    let Some((session,packet)) = udp_packet(&mut fragments,&datagram) else {continue};
                    if let std::collections::hash_map::Entry::Vacant(entry) = uploads.entry(session) {
                        if routes.len() >= MAX_STREAMS {continue}
                        let Ok(permit) = slots.try_acquire() else {continue};
                        let (tx,rx) = mpsc::channel(16);
                        entry.insert(tx);
                        routes.push(Box::pin(async move {
                            let _permit = permit;
                            self.route_udp(connection,session,user,rx).await;
                            session
                        }));
                    }
                    let _ = uploads[&session].try_send(packet);
                }
            }
        }
    }

    async fn tcp(&self, send: SendStream, mut recv: RecvStream, user: &str) -> io::Result<()> {
        let (host, port) = timeout(
            self.context.limits.handshake_timeout,
            tcp_request(&mut recv),
        )
        .await
        .map_err(io::Error::other)??;
        let mut request = forward_request(host, port);
        request.protocol = Protocol::Hysteria2;
        request.auth_user = Some(user.to_owned());
        let stream = Box::new(tokio::io::join(recv, send));
        let close = Arc::new(Notify::new());
        let auth = InboundAuth::none();
        tokio::select! {
            _ = close.notified() => (),
            _ = super::serve_request(
                InboundStream::Tunnel(stream, self.local),
                self.peer, self.id, Ok(request), self.context, &close, &auth, &self.entry,
                self.local, self.listeners.clone(),
            ) => (),
        }
        Ok(())
    }

    async fn route_udp(
        &self,
        connection: &Connection,
        session: u32,
        user: &str,
        packets: mpsc::Receiver<TunnelDatagram>,
    ) {
        let (replies, mut recv) = mpsc::channel(16);
        let route = route_tunnel_udp(
            self.context,
            &self.entry,
            self.id,
            self.local,
            self.peer,
            Some(user.to_owned()),
            packets,
            replies,
        );
        tokio::pin!(route);
        let mut packet_id = 0;
        loop {
            tokio::select! {
                _ = &mut route => return,
                datagram = recv.recv() => {
                    let Some((target,payload)) = datagram else {return};
                    if let Err(error) = udp::send_hysteria2_datagram(connection,session,&mut packet_id,self.opts.udp_mtu,&target,&payload,||{}) {
                        tracing::debug!(%error,"Hysteria2 UDP reply dropped");
                    }
                }
            }
        }
    }
}

fn udp_packet(
    fragments: &mut udp::Hysteria2ListenerFragments,
    datagram: &[u8],
) -> Option<(u32, TunnelDatagram)> {
    let msg = udp::decode_hysteria2_datagram(datagram)?;
    if msg.fragment >= msg.total || msg.address.len() > MAX_ADDRESS {
        return None;
    }
    let (address, payload) = fragments.feed(
        (msg.session, msg.packet),
        msg.fragment,
        msg.total,
        msg.address,
        msg.data,
    )?;
    let (host, port) = inbound::parse_authority(&address).ok()?;
    Some((msg.session, (Target { host, port }, payload)))
}

async fn tcp_request(recv: &mut RecvStream) -> io::Result<(String, u16)> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if h3::read_varint_async(recv).await? != Some(0x401) {
        return Err(invalid());
    }
    let len = h3::read_varint_async(recv).await?.ok_or_else(invalid)?;
    if !(1..=MAX_ADDRESS as u64).contains(&len) {
        return Err(invalid());
    }
    let mut address = vec![0; len as usize];
    recv.read_exact(&mut address)
        .await
        .map_err(io::Error::other)?;
    let target = inbound::parse_authority(std::str::from_utf8(&address).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    let padding = h3::read_varint_async(recv).await?.ok_or_else(invalid)?;
    if padding > MAX_PADDING as u64 {
        return Err(invalid());
    }
    if padding > 0 {
        address.resize(padding as usize, 0);
        recv.read_exact(&mut address)
            .await
            .map_err(io::Error::other)?;
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_auth_post_accepts_a_single_matching_password() {
        let users = vec![("alice".to_string(), Secret::new("secret"))];
        let fields = [
            (":method", "POST"),
            (":scheme", "https"),
            (":authority", "hysteria"),
            (":path", "/auth"),
            ("hysteria-auth", "secret"),
        ];
        let check = |headers: &[(&str, &str)]| {
            validate_authentication(&users, &h3::encode_field_section(headers))
        };
        assert_eq!(check(&fields).as_deref(), Some("alice"));
        for index in 0..fields.len() {
            let mut partial = fields.to_vec();
            partial.remove(index);
            assert!(check(&partial).is_none());
            let mut wrong = fields;
            wrong[index].1 = "other";
            assert!(check(&wrong).is_none());
            let mut duplicate = fields.to_vec();
            duplicate.insert(index, fields[index]);
            assert!(check(&duplicate).is_none());
        }
        let mut misordered = fields;
        misordered.swap(1, 4);
        assert!(check(&misordered).is_none());
        let encoded = h3::encode_field_section(&fields);
        for n in 0..encoded.len() {
            assert!(validate_authentication(&users, &encoded[..n]).is_none())
        }
    }

    #[test]
    fn fragments_are_bounded_and_scoped_to_the_udp_session() {
        let mut state = udp::Hysteria2ListenerFragments::default();
        let mut feed = |session: u32, fragment: u8, total: u8, data: &[u8]| {
            let mut frame = session.to_be_bytes().to_vec();
            frame.extend([0, 42, fragment, total, 12]);
            frame.extend_from_slice(b"127.0.0.1:80");
            frame.extend_from_slice(data);
            udp_packet(&mut state, &frame).map(|(session, (_, payload))| (session, payload))
        };
        assert!(feed(1, 0, 2, b"a").is_none());
        assert!(feed(2, 1, 2, b"z").is_none());
        assert_eq!(feed(2, 0, 2, b"y"), Some((2, b"yz".to_vec())));
        assert_eq!(feed(1, 1, 2, b"b"), Some((1, b"ab".to_vec())));
        assert!(feed(1, 0, 0, b"").is_none());
        assert!(feed(1, 1, 1, b"").is_none());
        assert!(feed(1, 0, 2, &[0; 4096]).is_none());
        assert!(feed(1, 1, 2, b"x").is_none());
    }
}
