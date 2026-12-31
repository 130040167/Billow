//! Naive CONNECT listener. Authenticate every stream before selecting a
//! destination and keep the CONNECT response separate from the tunnel bytes.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{stream::FuturesUnordered, StreamExt};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch, Notify, Semaphore, SemaphorePermit};
use tokio::time::{timeout, timeout_at, Instant};

use super::{
    forward_request, route_tunnel_udp, ExtraInbound, InboundListeners, InboundStream,
    SessionContext, SessionOutcome,
};
use crate::inbound::{self, InboundAuth};
use crate::outbound::{
    naive::{accept_h2_stream, padding_header, wrap_padding},
    udp, BoxStream, Target,
};

mod quic;
pub(super) use quic::serve_quic;

const MAX_HEAD: usize = 64 * 1024;
const IDLE: Duration = Duration::from_secs(180);
const MAX_STREAMS: usize = 100;

type Updates = watch::Receiver<Option<Arc<InboundListeners>>>;
type Outcome = Result<(), SessionOutcome>;

struct Session<'a> {
    context: &'a SessionContext,
    entry: Arc<ExtraInbound>,
    listeners: Updates,
    id: u64,
    peer: SocketAddr,
    local: SocketAddr,
}

struct Connect {
    target: Destination,
    user: String,
    padded: bool,
    reply: Option<&'static str>,
}

enum Destination {
    Preamble,
    Tcp(String, u16),
    Uot { v2: bool },
}

fn authenticate(headers: &HeaderMap, auth: &InboundAuth) -> Option<String> {
    let mut entries = headers.get_all(http::header::PROXY_AUTHORIZATION).iter();
    let (scheme, value) = entries.next()?.to_str().ok()?.split_once(' ')?;
    if entries.next().is_some() || !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let credentials = STANDARD.decode(value).ok()?;
    let (user, password) = std::str::from_utf8(&credentials).ok()?.split_once(':')?;
    let (_, expected) = auth.users.iter().find(|(name, _)| name == user)?;
    bool::from(password.as_bytes().ct_eq(expected.as_bytes())).then(|| user.to_owned())
}

fn negotiate(
    method: &str,
    authority: &str,
    headers: &HeaderMap,
    auth: &InboundAuth,
    http1: bool,
) -> Result<Connect, StatusCode> {
    const BAD: StatusCode = StatusCode::BAD_REQUEST;
    let mut lengths = headers.get_all(http::header::CONTENT_LENGTH).iter();
    if headers.contains_key(http::header::TRANSFER_ENCODING)
        || lengths.next().is_some_and(|len| len != "0")
        || lengths.next().is_some()
    {
        return Err(BAD);
    }
    if method != "CONNECT" {
        return Err(StatusCode::NOT_FOUND);
    }
    let user = authenticate(headers, auth).ok_or(StatusCode::PROXY_AUTHENTICATION_REQUIRED)?;
    let target = match authority {
        "preamble:0" if http1 => Destination::Preamble,
        "sp.udp-over-tcp.arpa:0" => Destination::Uot { v2: false },
        "sp.v2.udp-over-tcp.arpa:0" => Destination::Uot { v2: true },
        _ => {
            let (host, port) = inbound::parse_authority(authority).map_err(|_| BAD)?;
            if host.contains(['[', ']', '\\', '?', '#', '@'])
                || authority.starts_with('[') && host.parse::<std::net::Ipv6Addr>().is_err()
                || authority
                    .rsplit_once(':')
                    .is_none_or(|(_, port)| !port.bytes().all(|c| c.is_ascii_digit()))
            {
                return Err(BAD);
            }
            Destination::Tcp(host, port)
        }
    };
    let (padded, reply) = match headers.get("padding-type-request") {
        Some(value) => match value
            .to_str()
            .map_err(|_| BAD)?
            .split(',')
            .next()
            .map(str::trim)
        {
            Some("1") => (true, Some("1")),
            Some("0") => (false, Some("0")),
            _ => return Err(BAD),
        },
        None => (headers.contains_key("padding"), None),
    };
    Ok(Connect {
        target,
        user,
        padded,
        reply,
    })
}

fn response(result: &Result<Connect, StatusCode>) -> http::Response<()> {
    let mut builder = http::Response::builder();
    match result {
        Ok(connect) => {
            if let Some(reply) = connect.reply {
                builder = builder.header("padding-type-reply", reply);
            }
            if connect.padded {
                builder = builder.header("padding", padding_header());
            }
        }
        Err(status) => {
            builder = builder.status(*status);
            if *status == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                builder = builder.header("proxy-authenticate", "Basic realm=\"Naive\"");
            }
        }
    }
    builder.body(()).expect("fixed response headers")
}

fn parse_h1(head: &[u8], auth: &InboundAuth) -> Result<Connect, StatusCode> {
    const BAD: StatusCode = StatusCode::BAD_REQUEST;
    let mut lines = std::str::from_utf8(head).map_err(|_| BAD)?.split("\r\n");
    let mut words = lines.next().ok_or(BAD)?.split(' ');
    let method = words.next().ok_or(BAD)?;
    let authority = words.next().ok_or(BAD)?;
    if !matches!(words.next(), Some("HTTP/1.0" | "HTTP/1.1")) || words.next().is_some() {
        return Err(BAD);
    }
    let mut headers = HeaderMap::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (key, value) = line.split_once(':').ok_or(BAD)?;
        let key = HeaderName::from_bytes(key.as_bytes()).map_err(|_| BAD)?;
        let value = HeaderValue::from_str(value.trim_matches([' ', '\t'])).map_err(|_| BAD)?;
        headers.try_append(key, value).map_err(|_| BAD)?;
    }
    negotiate(method, authority, &headers, auth, true)
}

async fn accept_h1<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    auth: &InboundAuth,
) -> io::Result<Result<Connect, StatusCode>> {
    let mut head = Vec::new();
    let mut input = (&mut *stream).take(MAX_HEAD as u64);
    let result = loop {
        if input.read_until(b'\n', &mut head).await? == 0 {
            break Err(StatusCode::BAD_REQUEST);
        }
        if head.ends_with(b"\r\n\r\n") {
            break parse_h1(&head, auth);
        }
    };
    let reply = response(&result);
    let mut output = format!("HTTP/1.1 {}\r\n", reply.status());
    for (key, value) in reply.headers() {
        output.push_str(key.as_str());
        output.push_str(": ");
        output.push_str(value.to_str().expect("ASCII response"));
        output.push_str("\r\n");
    }
    if result.is_err()
        || matches!(
            result,
            Ok(Connect {
                target: Destination::Preamble,
                ..
            })
        )
    {
        output.push_str("Connection: close\r\nContent-Length: 0\r\n");
    }
    output.push_str("\r\n");
    stream.write_all(output.as_bytes()).await?;
    stream.flush().await?;
    Ok(result)
}

pub(super) async fn serve_tcp(
    client: InboundStream,
    peer: SocketAddr,
    id: u64,
    context: &SessionContext,
    entry: Arc<ExtraInbound>,
    listeners: Updates,
    deadline: Instant,
) -> Outcome {
    let local = client.local_addr().map_err(|_| SessionOutcome::Failed)?;
    let session = Session {
        context,
        entry,
        listeners,
        id,
        peer,
        local,
    };
    if matches!(&client, InboundStream::Tls(stream) if stream.get_ref().1.alpn_protocol() == Some(b"h2"))
    {
        return session.http2(client, deadline).await;
    }
    // Buffered bytes may contain fast-open application data.
    let mut stream = BufReader::new(client);
    let result = timeout_at(deadline, accept_h1(&mut stream, session.auth()))
        .await
        .map_err(|_| SessionOutcome::Failed)?
        .map_err(|_| SessionOutcome::Failed)?;
    let connect = result.map_err(|_| SessionOutcome::Rejected)?;
    session.route(connect, Box::new(stream)).await
}

impl Session<'_> {
    fn auth(&self) -> &InboundAuth {
        self.entry.auth.as_deref().expect("Naive requires users")
    }

    // A single connection can carry many requests. Share the stream limit
    // across all Naive listeners and both multiplexed transports.
    fn stream_permit(&self) -> Option<SemaphorePermit<'_>> {
        self.context
            .counters
            .naive_stream_slots
            .get_or_init(|| Semaphore::new(self.context.limits.max_sessions))
            .try_acquire()
            .ok()
    }

    async fn http2(&self, client: InboundStream, deadline: Instant) -> Outcome {
        let limit = self.context.limits.max_sessions.clamp(1, MAX_STREAMS);
        let mut builder = h2::server::Builder::new();
        builder
            .max_header_list_size(MAX_HEAD as u32)
            .max_concurrent_streams(limit as u32);
        let mut connection = timeout_at(deadline, builder.handshake(client))
            .await
            .map_err(|_| SessionOutcome::Failed)?
            .map_err(|_| SessionOutcome::Failed)?;
        let mut streams = FuturesUnordered::new();
        let mut updates = self.listeners.clone();
        loop {
            tokio::select! {
                _ = updates.changed() => return Ok(()),
                Some(_) = streams.next(), if !streams.is_empty() => (),
                _ = tokio::time::sleep(IDLE), if streams.is_empty() => return Ok(()),
                incoming = connection.accept() => {
                    let Some(result) = incoming else { return Ok(()) };
                    let (request, mut respond) = result.map_err(|_| SessionOutcome::Failed)?;
                    let authority = request.uri().authority().map_or("", |value| value.as_str());
                    let permit = self.stream_permit();
                    let result = if streams.len() >= limit || permit.is_none() {
                        Err(StatusCode::SERVICE_UNAVAILABLE)
                    } else if request.method() == http::Method::CONNECT
                        && (request.uri().scheme().is_some() || request.uri().path_and_query().is_some())
                    {
                        Err(StatusCode::BAD_REQUEST)
                    } else {
                        negotiate(request.method().as_str(), authority, request.headers(), self.auth(), false)
                    };
                    let Ok(send) = respond.send_response(response(&result), result.is_err()) else { continue };
                    if let Ok(connect) = result {
                        let stream = accept_h2_stream(request.into_body(), send);
                        streams.push(Box::pin(async move {
                            let _permit = permit;
                            self.route(connect, stream).await
                        }));
                    }
                }
            }
        }
    }

    async fn route(&self, connect: Connect, stream: BoxStream) -> Outcome {
        let stream = wrap_padding(stream, connect.padded);
        match connect.target {
            Destination::Preamble => Ok(()),
            Destination::Tcp(host, port) => {
                let mut request = forward_request(host, port);
                request.auth_user = Some(connect.user);
                let close = Arc::new(Notify::new());
                tokio::select! {
                    _ = close.notified() => Ok(()),
                    result = super::serve_request(
                        InboundStream::Tunnel(stream, self.local),
                        self.peer, self.id, Ok(request), self.context, &close, self.auth(), &self.entry,
                        self.local, self.listeners.clone(),
                    ) => result,
                }
            }
            Destination::Uot { v2 } => self.uot(stream, connect.user, v2).await,
        }
    }

    async fn uot(&self, mut stream: BoxStream, user: String, v2: bool) -> Outcome {
        let connected = if v2 {
            timeout(
                self.context.limits.handshake_timeout,
                read_v2_request(&mut stream),
            )
            .await
            .map_err(|_| SessionOutcome::Failed)?
            .map_err(|_| SessionOutcome::Failed)?
        } else {
            None
        };
        let (send, packets) = mpsc::channel(16);
        let (replies, mut recv) = mpsc::channel(16);
        let route = route_tunnel_udp(
            self.context,
            &self.entry,
            self.id,
            self.local,
            self.peer,
            Some(user),
            packets,
            replies,
        );
        let transfer = async {
            if let Some(target) = connected {
                let (mut reader, mut writer) = tokio::io::split(stream);
                let upload = async {
                    loop {
                        let size = reader.read_u16().await?;
                        let mut packet = vec![0; size as usize];
                        reader.read_exact(&mut packet).await?;
                        if send.send((target.clone(), packet)).await.is_err() {
                            return Ok(());
                        }
                    }
                };
                let download = async {
                    while let Some((_, packet)) = recv.recv().await {
                        writer.write_u16(packet.len() as u16).await?;
                        writer.write_all(&packet).await?;
                        writer.flush().await?;
                    }
                    Ok(())
                };
                tokio::select! { result = upload => result, result = download => result }
            } else {
                let (mut reader, mut writer) = udp::split_addressed_uot(stream);
                let upload = async {
                    let mut buf = vec![0; udp::MAX_DATAGRAM];
                    while let Some((target, size)) = reader.recv(&mut buf).await? {
                        if send.send((target, buf[..size].to_vec())).await.is_err() {
                            break;
                        }
                    }
                    Ok(())
                };
                let download = async {
                    while let Some((target, packet)) = recv.recv().await {
                        writer.send(&target, &packet).await?;
                    }
                    Ok(())
                };
                tokio::select! { result = upload => result, result = download => result }
            }
        };
        tokio::select! {
            result = route => result,
            result = transfer => result.map_err(|_: io::Error| SessionOutcome::Failed),
        }
    }
}

async fn read_v2_request(stream: &mut BoxStream) -> io::Result<Option<Target>> {
    let connected = stream.read_u8().await?;
    if connected > 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid UoT connection mode",
        ));
    }
    let kind = stream.read_u8().await?;
    let host = inbound::read_socks_address(stream, kind)
        .await
        .map_err(io::Error::other)?;
    let port = stream.read_u16().await?;
    if connected == 1 && port == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((connected != 0).then_some(Target { host, port }))
}
