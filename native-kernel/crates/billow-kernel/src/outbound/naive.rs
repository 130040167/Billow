//! NaiveProxy outbound (`adapter/outbound/naive.go`, Mihomo v1.19.36):
//! HTTP/2 (`https`), HTTP/3 (`quic`), or cleartext HTTP/1.1 (`http`) CONNECT
//! with NaiveProxy padding negotiation (`Padding-Type-Request` /
//! `Padding-Type-Reply` / `Padding`) and 8-frame per-direction padding framing,
//! plus optional sing UoT v1/v2 over the CONNECT stream.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use bytes::{Buf, BytesMut};
use rand::Rng;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
    ReadBuf,
};

mod pool;
use super::h2_stream;
use super::tls::ClientTls;
use super::{
    base64, connect_tcp, h3, handshake, quic, tls, BoxStream, DialError, DialSetup, Dialed, Target,
};
use crate::proxies::{NaiveOutbound, NaiveProtocol, Proxy};
pub(crate) use pool::Pool;
use pool::{Session, Transport, Tunnel};

const MAX_HEAD: usize = 16 * 1024;
const PADDED_FRAMES: usize = 8;
const MAX_FRAME_SIZE: usize = 64 << 10;
const MAX_H3_FIELD_SECTION_SIZE: u64 = 64 * 1024;

/// Generate a NaiveProxy `Padding` header value matching
/// `listener/naive/padding.go`: 16 non-Huffman symbols (64 random bits)
/// followed by 14..=46 `~` characters (total length 30..=62).
pub(crate) fn padding_header() -> String {
    const SYMBOLS: &[u8; 16] = b"!#$()+<>?@[]^`{}";
    let mut rng = rand::thread_rng();
    let mut bits: u64 = rng.gen();
    let len = 30 + rng.gen_range(0..33usize);
    let mut out = vec![b'~'; len];
    for slot in out.iter_mut().take(16) {
        *slot = SYMBOLS[(bits & 15) as usize];
        bits >>= 4;
    }
    String::from_utf8(out).expect("ASCII padding header")
}

/// Inspect CONNECT response headers for NaiveProxy padding negotiation.
/// Variant 1 (`Padding-Type-Reply: 1` or legacy `Padding` header) enables the
/// 8-frame per-direction padding codec.
fn response_uses_padding<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> io::Result<bool> {
    let mut legacy = false;
    let mut reply = None;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("padding-type-reply") {
            reply = Some(match (reply, value.trim_ascii()) {
                (None, b"1") => true,
                (None, b"0") => false,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid or duplicate Naive padding-type-reply",
                    ))
                }
            });
        } else if name.eq_ignore_ascii_case("padding") {
            legacy = true;
        }
    }
    Ok(reply.unwrap_or(legacy))
}

fn basic_auth_header(option: &NaiveOutbound) -> Option<String> {
    let user = option
        .username
        .as_ref()
        .map(|s| s.expose())
        .unwrap_or_default();
    let pass = option
        .password
        .as_ref()
        .map(|s| s.expose())
        .unwrap_or_default();
    if user.is_empty() && pass.is_empty() {
        return None;
    }
    Some(format!(
        "Basic {}",
        base64(format!("{user}:{pass}").as_bytes())
    ))
}

/// Parse `extra-headers` (`Key: Value\r\nKey2: Value2`) into header pairs.
pub fn parse_extra_headers(raw: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for line in raw.split('\n') {
        let trimmed = line.trim_end_matches('\r').trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err("invalid naive extra-headers line".into());
        };
        let name = name.trim();
        let value = value.trim();
        if http::HeaderName::from_bytes(name.as_bytes()).is_err()
            || http::HeaderValue::from_str(value).is_err()
        {
            return Err("invalid naive extra-headers entry".into());
        }
        out.push((name.to_string(), value.to_string()));
    }
    Ok(out)
}

fn effective_tls<'a>(option: &'a NaiveOutbound, kernel_tls: &'a ClientTls) -> &'a ClientTls {
    option.custom_tls.as_deref().unwrap_or(kernel_tls)
}

pub async fn dial(
    option: &NaiveOutbound,
    target: &Target,
    via: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<Dialed, DialError> {
    let (transport, server, setup) = option.pool.acquire(option, via, timeout, tls).await?;
    let stream = tokio::time::timeout(timeout, tunnel(transport, option, target))
        .await
        .map_err(|_| DialError::Timeout(timeout))??;
    Ok(Dialed {
        stream,
        server,
        setup,
    })
}

async fn open_transport(
    option: &NaiveOutbound,
    via: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<(Transport, SocketAddr), DialError> {
    if option.protocol == NaiveProtocol::Quic {
        return open_quic(option, via, timeout, effective_tls(option, tls)).await;
    }
    let (stream, peer): (BoxStream, SocketAddr) = if via.is_empty() {
        let tcp = connect_tcp(&option.server, option.port).await?;
        let peer = tcp.peer_addr().map_err(|e| handshake("naive", e))?;
        (Box::new(tcp), peer)
    } else {
        let server_target = Target {
            host: option.server.clone(),
            port: option.port,
        };
        let underlay = super::connect_via_hops(via, &server_target, timeout, tls).await?;
        let peer = SocketAddr::new(
            option
                .server
                .parse()
                .unwrap_or_else(|_| [0, 0, 0, 0].into()),
            option.port,
        );
        (underlay, peer)
    };
    Ok((prepare_stream(stream, option, tls).await?, peer))
}

pub(super) async fn connect_stream(
    stream: BoxStream,
    option: &NaiveOutbound,
    target: &Target,
    tls: &ClientTls,
) -> Result<BoxStream, DialError> {
    tunnel(prepare_stream(stream, option, tls).await?, option, target).await
}

async fn prepare_stream(
    stream: BoxStream,
    option: &NaiveOutbound,
    tls: &ClientTls,
) -> Result<Transport, DialError> {
    match option.protocol {
        NaiveProtocol::Http => Ok(Transport::Http1(stream)),
        NaiveProtocol::Https => {
            let mut settings = option.tls_settings.as_ref().clone();
            if settings.alpn.is_empty() {
                settings.alpn = vec!["h2".to_string(), "http/1.1".to_string()];
            }
            let tls_stream = tls::wrap_stream(
                stream,
                &option.server,
                &settings,
                effective_tls(option, tls),
            )
            .await
            .map_err(|e| handshake("naive tls", e))?;
            if tls_stream.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Ok(Transport::Http1(Box::new(tls_stream)));
            }
            let (sender, driver) = h2_stream::open(tls_stream)
                .await
                .map_err(|e| handshake("naive h2", e))?;
            Ok(Session::Http2(sender, driver).transport(option))
        }
        NaiveProtocol::Quic => Err(handshake(
            "naive",
            io::Error::new(
                io::ErrorKind::Unsupported,
                "naive quic uses UDP transport, not a stream carrier",
            ),
        )),
    }
}

async fn tunnel(
    transport: Transport,
    option: &NaiveOutbound,
    target: &Target,
) -> Result<BoxStream, DialError> {
    let authority = target.authority();
    if authority.parse::<http::uri::Authority>().is_err() || authority.contains('@') {
        return Err(handshake(
            "naive",
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Naive CONNECT authority",
            ),
        ));
    }
    let (result, carrier) = match transport {
        Transport::Http1(stream) => (connect_h1(stream, option, target).await, None),
        Transport::Shared(carrier) => {
            let result = match &carrier.session {
                Session::Http2(sender, _) => connect_h2(sender, option, target).await,
                Session::Http3(session) => connect_h3(session, option, target).await,
            };
            (result, Some(carrier))
        }
    };
    let (stream, padded) = result.map_err(|e| handshake("naive connect", e))?;
    Ok(Tunnel::wrap(wrap_padding(stream, padded), carrier, option))
}

pub(crate) fn wrap_padding(stream: BoxStream, padded: bool) -> BoxStream {
    if padded {
        Box::new(PaddingStream::new(stream))
    } else {
        stream
    }
}

async fn connect_h1(
    stream: BoxStream,
    option: &NaiveOutbound,
    target: &Target,
) -> io::Result<(BoxStream, bool)> {
    let mut buffered = BufReader::with_capacity(1024, stream);
    let padded = connect_h1_request(&mut buffered, option, target).await?;
    let conn: BoxStream = if buffered.buffer().is_empty() {
        buffered.into_inner()
    } else {
        Box::new(buffered)
    };
    Ok((conn, padded))
}

async fn connect_h1_request<S: AsyncBufRead + AsyncWrite + Unpin>(
    stream: &mut S,
    option: &NaiveOutbound,
    target: &Target,
) -> io::Result<bool> {
    let authority = target.authority();
    let pad = padding_header();
    let mut request = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: Keep-Alive\r\n"
    );
    if let Some(auth) = basic_auth_header(option) {
        request.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    request.push_str("Padding-Type-Request: 1, 0\r\n");
    request.push_str(&format!("Padding: {pad}\r\n"));
    for (name, value) in &option.extra_headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;

    let mut head = Vec::new();
    let mut limited = stream.take(MAX_HEAD as u64);
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Naive HTTP CONNECT response head too large",
            ));
        }
        if limited.read_until(b'\n', &mut head).await? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Naive proxy closed without a CONNECT response",
            ));
        }
    }
    parse_h1_response(&head)
}

fn parse_h1_response(head: &[u8]) -> io::Result<bool> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let mut words = status.split_ascii_whitespace();
    let code = words
        .next()
        .filter(|version| matches!(*version, "HTTP/1.0" | "HTTP/1.1"))
        .and_then(|_| words.next())
        .filter(|code| code.len() == 3 && code.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|c| c.parse::<u16>().ok());
    match code {
        Some(200..=299) => {}
        Some(407) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Naive CONNECT authentication failed: {status}"),
            ));
        }
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                format!("Naive CONNECT refused: {status}"),
            ));
        }
        None => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("not an HTTP response: {status}"),
            ));
        }
    }
    let mut headers = Vec::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (k, v) = line.split_once(':').ok_or(io::ErrorKind::InvalidData)?;
        if http::HeaderName::from_bytes(k.as_bytes()).is_err()
            || http::HeaderValue::from_str(v).is_err()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        headers.push((k, v.as_bytes()));
    }
    response_uses_padding(headers)
}

pub(crate) fn accept_h2_stream(
    recv: h2::RecvStream,
    send: h2::SendStream<bytes::Bytes>,
) -> BoxStream {
    use super::h2_stream::{BodyReader, BodyWriter};
    Box::new(tokio::io::join(
        BodyReader::new(recv, "naive"),
        BodyWriter::new(send, "naive"),
    ))
}

async fn connect_h2(
    sender: &h2::client::SendRequest<bytes::Bytes>,
    option: &NaiveOutbound,
    target: &Target,
) -> io::Result<(BoxStream, bool)> {
    let authority = target.authority();
    let pad = padding_header();
    let mut builder = http::Request::builder()
        .method(http::Method::CONNECT)
        .uri(authority)
        .header("padding-type-request", "1, 0")
        .header("padding", pad);
    if let Some(auth) = basic_auth_header(option) {
        builder = builder.header(http::header::PROXY_AUTHORIZATION, auth);
    }
    for (name, value) in &option.extra_headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let request = builder.body(()).map_err(io::Error::other)?;
    let (response, send) = h2_stream::request(sender, request, false).await?;
    let response = response.await.map_err(io::Error::other)?;
    let status = response.status();
    if !status.is_success() {
        let kind = if status == http::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::ConnectionRefused
        };
        return Err(io::Error::new(
            kind,
            format!("Naive HTTP/2 CONNECT failed with status {status}"),
        ));
    }
    let padded = response_uses_padding(
        response
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_bytes())),
    )?;
    Ok((accept_h2_stream(response.into_body(), send), padded))
}

async fn open_quic(
    option: &NaiveOutbound,
    via: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<(Transport, SocketAddr), DialError> {
    let mut quic_opts = quic::QuicOptions::new(vec!["h3".to_string()]);
    quic_opts.max_concurrent_uni_streams = Some(8);
    quic_opts.max_concurrent_bidi_streams = Some(0);
    quic_opts.max_idle_timeout = Some(pool::idle_timeout(option));
    let sni = option.tls_settings.sni.as_deref().unwrap_or(&option.server);
    let (connection, endpoint) = quic::connect_via(
        &option.server,
        sni,
        option.port,
        &option.tls_settings,
        tls,
        &quic_opts,
        timeout,
        via,
    )
    .await?;
    let peer = connection.remote_address();
    let session = tokio::time::timeout(timeout, h3::Session::open(connection, endpoint))
        .await
        .map_err(|_| DialError::Timeout(timeout))?
        .map_err(|e| handshake("naive h3", e))?;
    Ok((Session::Http3(session).transport(option), peer))
}

async fn connect_h3(
    session: &h3::Session,
    option: &NaiveOutbound,
    target: &Target,
) -> io::Result<(BoxStream, bool)> {
    let authority = target.authority();
    let pad = padding_header();
    let auth = basic_auth_header(option);
    let mut fields: Vec<(&str, &str)> = vec![
        (":method", "CONNECT"),
        (":authority", &authority),
        ("padding-type-request", "1, 0"),
        ("padding", &pad),
    ];
    if let Some(auth) = auth.as_deref() {
        fields.push(("proxy-authorization", auth));
    }
    let extra: Vec<_> = option
        .extra_headers
        .iter()
        .map(|(key, value)| (key.to_ascii_lowercase(), value))
        .collect();
    for (key, value) in &extra {
        fields.push((key.as_str(), value.as_str()));
    }
    let (send, mut recv) = session.open_request(&fields).await?;
    let response = h3::read_response_limited(
        &mut recv,
        MAX_H3_FIELD_SECTION_SIZE,
        MAX_H3_FIELD_SECTION_SIZE as usize,
    )
    .await?;
    if !(200..300).contains(&response.status) {
        let kind = if response.status == 407 {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::ConnectionRefused
        };
        return Err(io::Error::new(
            kind,
            format!(
                "Naive HTTP/3 CONNECT failed with status {}",
                response.status
            ),
        ));
    }
    let padded = response_uses_padding(
        response
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_bytes())),
    )?;
    Ok((Box::new(H3ConnectStream::new(send, recv)), padded))
}

/// Bidirectional HTTP/3 DATA-frame stream on a CONNECT request stream.
pub(crate) struct H3ConnectStream {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    read_buf: BytesMut,
    data_remaining: u64,
    write_buf: BytesMut,
}

impl H3ConnectStream {
    pub(crate) fn new(send: quinn::SendStream, recv: quinn::RecvStream) -> Self {
        Self {
            send,
            recv,
            read_buf: BytesMut::new(),
            data_remaining: 0,
            write_buf: BytesMut::new(),
        }
    }

    fn poll_drain_write(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while !self.write_buf.is_empty() {
            let n = ready!(Pin::new(&mut self.send).poll_write(cx, &self.write_buf))?;
            if n == 0 {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "naive h3 stream write zero",
                )));
            }
            self.write_buf.advance(n);
        }
        Poll::Ready(Ok(()))
    }
}

fn decode_h3_varint_prefix(buf: &[u8]) -> Option<(u64, usize)> {
    let first = *buf.first()?;
    let len = 1usize << (first >> 6);
    if buf.len() < len {
        return None;
    }
    let mut val = u64::from(first & 0x3f);
    for &b in &buf[1..len] {
        val = (val << 8) | u64::from(b);
    }
    Some((val, len))
}

fn encode_h3_varint(value: u64, out: &mut BytesMut) {
    if value < (1 << 6) {
        out.extend_from_slice(&[value as u8]);
    } else if value < (1 << 14) {
        let bytes = ((value as u16) | 0x4000).to_be_bytes();
        out.extend_from_slice(&bytes);
    } else if value < (1 << 30) {
        let bytes = ((value as u32) | 0x8000_0000).to_be_bytes();
        out.extend_from_slice(&bytes);
    } else {
        let bytes = (value | 0xc000_0000_0000_0000).to_be_bytes();
        out.extend_from_slice(&bytes);
    }
}

impl AsyncRead for H3ConnectStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let this = self.get_mut();
        loop {
            if this.data_remaining > 0 && !this.read_buf.is_empty() {
                let take = this
                    .data_remaining
                    .min(this.read_buf.len() as u64)
                    .min(buf.remaining() as u64) as usize;
                buf.put_slice(&this.read_buf.split_to(take));
                this.data_remaining -= take as u64;
                return Poll::Ready(Ok(()));
            }
            if this.data_remaining == 0 {
                // Try to parse next HTTP/3 frame header from read_buf.
                while let Some((frame_type, type_len)) = decode_h3_varint_prefix(&this.read_buf) {
                    let Some((frame_len, len_len)) =
                        decode_h3_varint_prefix(&this.read_buf[type_len..])
                    else {
                        break;
                    };
                    let header_len = type_len + len_len;
                    if frame_type == 0x00 {
                        // DATA frame
                        this.read_buf.advance(header_len);
                        this.data_remaining = frame_len;
                        if frame_len != 0 {
                            break;
                        }
                    } else {
                        // Skip non-DATA frames (e.g. GREASE / unknown) when buffered.
                        if frame_len > MAX_H3_FIELD_SECTION_SIZE {
                            return Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Naive HTTP/3 extension frame too large",
                            )));
                        }
                        let total = header_len + frame_len as usize;
                        if this.read_buf.len() < total {
                            break;
                        }
                        this.read_buf.advance(total);
                    }
                }
                if this.data_remaining > 0 && !this.read_buf.is_empty() {
                    continue;
                }
            }
            let mut tmp = [0u8; 8192];
            let mut rb = ReadBuf::new(&mut tmp);
            ready!(Pin::new(&mut this.recv).poll_read(cx, &mut rb))?;
            let n = rb.filled().len();
            if n == 0 {
                if this.data_remaining > 0 || !this.read_buf.is_empty() {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated HTTP/3 frame",
                    )));
                }
                return Poll::Ready(Ok(()));
            }
            this.read_buf.extend_from_slice(&tmp[..n]);
        }
    }
}

impl AsyncWrite for H3ConnectStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        ready!(this.poll_drain_write(cx))?;
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let chunk_len = buf.len().min(MAX_FRAME_SIZE);
        encode_h3_varint(0x00, &mut this.write_buf); // DATA frame type
        encode_h3_varint(chunk_len as u64, &mut this.write_buf);
        this.write_buf.extend_from_slice(&buf[..chunk_len]);
        let _ = this.poll_drain_write(cx)?;
        Poll::Ready(Ok(chunk_len))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_drain_write(cx))?;
        Pin::new(&mut this.send).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_drain_write(cx))?;
        Pin::new(&mut this.send).poll_shutdown(cx)
    }
}

/// NaiveProxy padding stream matching `listener/naive/padding.go`:
/// Each direction independently frames the first 8 reads/writes as
/// `[u16 BE payload_len][u8 pad_len][payload][pad zeros]`, then switches to
/// raw pass-through.
pub struct PaddingStream<S> {
    inner: S,
    read_frames: usize,
    header: [u8; 3],
    header_len: usize,
    payload_rem: usize,
    skip_rem: usize,

    written_frames: usize,
    write_buf: BytesMut,
}

impl<S> PaddingStream<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            read_frames: 0,
            header: [0; 3],
            header_len: 0,
            payload_rem: 0,
            skip_rem: 0,
            written_frames: 0,
            write_buf: BytesMut::new(),
        }
    }

    fn unpad_in_place(&mut self, data: &mut [u8]) -> usize {
        let mut r = 0usize;
        let mut w = 0usize;
        let len = data.len();
        while r < len {
            if self.payload_rem > 0 {
                let n = (len - r).min(self.payload_rem);
                if w != r {
                    data.copy_within(r..r + n, w);
                }
                w += n;
                r += n;
                self.payload_rem -= n;
            } else if self.skip_rem > 0 {
                let n = (len - r).min(self.skip_rem);
                r += n;
                self.skip_rem -= n;
            } else if self.read_frames >= PADDED_FRAMES {
                let n = len - r;
                if w != r {
                    data.copy_within(r..len, w);
                }
                w += n;
                break;
            } else {
                let need = 3 - self.header_len;
                let n = (len - r).min(need);
                self.header[self.header_len..self.header_len + n].copy_from_slice(&data[r..r + n]);
                self.header_len += n;
                r += n;
                if self.header_len == 3 {
                    self.payload_rem =
                        usize::from(u16::from_be_bytes([self.header[0], self.header[1]]));
                    self.skip_rem = usize::from(self.header[2]);
                    self.read_frames += 1;
                    self.header_len = 0;
                }
            }
        }
        w
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PaddingStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let this = self.get_mut();
        if this.read_frames >= PADDED_FRAMES && this.payload_rem == 0 && this.skip_rem == 0 {
            return Pin::new(&mut this.inner).poll_read(cx, buf);
        }
        loop {
            let before = buf.filled().len();
            ready!(Pin::new(&mut this.inner).poll_read(cx, buf))?;
            let after = buf.filled().len();
            let read_n = after - before;
            if read_n == 0 {
                if this.header_len != 0 || this.payload_rem != 0 || this.skip_rem != 0 {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated NaiveProxy padding frame",
                    )));
                }
                return Poll::Ready(Ok(()));
            }
            let decoded = this.unpad_in_place(&mut buf.filled_mut()[before..after]);
            buf.set_filled(before + decoded);
            if decoded > 0 {
                return Poll::Ready(Ok(()));
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PaddingStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        while !this.write_buf.is_empty() {
            let n = ready!(Pin::new(&mut this.inner).poll_write(cx, &this.write_buf))?;
            if n == 0 {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "NaiveProxy padding write zero",
                )));
            }
            this.write_buf.advance(n);
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if this.written_frames >= PADDED_FRAMES {
            return Pin::new(&mut this.inner).poll_write(cx, buf);
        }
        let padding = rand::thread_rng().gen_range(0..=255usize);
        let size = buf.len().min(MAX_FRAME_SIZE - 3 - padding);
        this.write_buf.reserve(3 + size + padding);
        this.write_buf
            .extend_from_slice(&(size as u16).to_be_bytes());
        this.write_buf.extend_from_slice(&[padding as u8]);
        this.write_buf.extend_from_slice(&buf[..size]);
        this.write_buf.resize(this.write_buf.len() + padding, 0u8);
        this.written_frames += 1;
        while !this.write_buf.is_empty() {
            match Pin::new(&mut this.inner).poll_write(cx, &this.write_buf) {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "NaiveProxy padding write zero",
                    )));
                }
                Poll::Ready(Ok(n)) => this.write_buf.advance(n),
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => break,
            }
        }
        Poll::Ready(Ok(size))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        while !this.write_buf.is_empty() {
            let n = ready!(Pin::new(&mut this.inner).poll_write(cx, &this.write_buf))?;
            if n == 0 {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "NaiveProxy padding flush write zero",
                )));
            }
            this.write_buf.advance(n);
        }
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Dial a Naive UoT stream (`sp.udp-over-tcp.arpa:0` for v1 or
/// `sp.v2.udp-over-tcp.arpa:0` + v2 request header for v2).
pub async fn dial_uot(
    option: &NaiveOutbound,
    target: &Target,
    via: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<BoxStream, DialError> {
    let magic = Target {
        host: if option.udp_over_tcp_version == 2 {
            "sp.v2.udp-over-tcp.arpa".to_string()
        } else {
            "sp.udp-over-tcp.arpa".to_string()
        },
        port: 0,
    };
    let mut stream = dial(option, &magic, via, timeout, tls).await?.stream;
    if option.udp_over_tcp_version == 2 {
        stream
            .write_all(&super::udp::uot_v2_request(target)?)
            .await
            .map_err(|e| handshake("naive uot", e))?;
        stream
            .flush()
            .await
            .map_err(|e| handshake("naive uot", e))?;
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Secret;

    #[test]
    fn rejects_invalid_http1_connect_responses() {
        for response in [
            "proxy 200 OK\r\n\r\n",
            "HTTP/1.1 +200 OK\r\n\r\n",
            "HTTP/1.1 200 OK\r\nPadding-Type-Reply 1\r\n\r\n",
            "HTTP/1.1 200 OK\r\nPadding-Type-Reply: 2\r\n\r\n",
            "HTTP/1.1 200 OK\r\nPadding-Type-Reply: 0\r\npadding-type-reply: 1\r\n\r\n",
        ] {
            assert_eq!(
                parse_h1_response(response.as_bytes()).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn rejects_invalid_and_duplicate_padding_replies() {
        let reply = "Padding-Type-Reply";
        let legacy = ("Padding", b"legacy".as_slice());
        let off = (reply, b"0".as_slice());
        let on = (reply, b" 1 ".as_slice());
        assert!(response_uses_padding([legacy]).unwrap());
        assert!(response_uses_padding([on]).unwrap());
        assert!(!response_uses_padding([legacy, off]).unwrap());
        assert!(response_uses_padding([off, on]).is_err());
        for value in ["2", "1, 0", "", "01"] {
            assert!(response_uses_padding([legacy, (reply, value.as_bytes())]).is_err());
        }
    }

    #[test]
    fn padding_header_matches_mihomo_format() {
        const SYMBOLS: &str = "!#$()+<>?@[]^`{}";
        for _ in 0..32 {
            let value = padding_header();
            assert!((30..=62).contains(&value.len()), "len={}", value.len());
            for ch in value[..16].chars() {
                assert!(SYMBOLS.contains(ch), "unexpected symbol {ch:?}");
            }
            assert!(value[16..].bytes().all(|b| b == b'~'));
        }
    }

    #[tokio::test]
    async fn padding_stream_roundtrips_more_than_eight_frames_and_raw_tail() {
        let (a, b) = tokio::io::duplex(256);
        let mut client = PaddingStream::new(a);
        let mut server = PaddingStream::new(b);

        let writer = tokio::spawn(async move {
            for i in 0..12u8 {
                let msg = vec![b'A' + i; 17 + usize::from(i) * 5];
                client.write_all(&msg).await.unwrap();
                client.flush().await.unwrap();
            }
            client.shutdown().await.unwrap();
        });

        let mut received = Vec::new();
        let mut chunk = [0u8; 7]; // tiny reads to exercise split headers & padding
        loop {
            let n = server.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            received.extend_from_slice(&chunk[..n]);
        }
        writer.await.unwrap();

        let mut expected = Vec::new();
        for i in 0..12u8 {
            expected.extend(std::iter::repeat_n(b'A' + i, 17 + usize::from(i) * 5));
        }
        assert_eq!(received, expected);
    }

    #[tokio::test]
    async fn h1_connect_negotiates_padding_auth_and_extra_headers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut byte = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).await.unwrap();
                req.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&req);
            assert!(text.starts_with("CONNECT example.com:443 HTTP/1.1\r\n"));
            assert!(text.contains("Proxy-Authorization: Basic YWxpY2U6c2VjcmV0\r\n"));
            assert!(text.contains("Padding-Type-Request: 1, 0\r\n"));
            assert!(text.contains("Padding: "));
            assert!(text.contains("X-Custom: ok\r\n"));

            socket
                .write_all(b"HTTP/1.1 200 Connection Established\r\nPadding-Type-Reply: 1\r\n\r\n")
                .await
                .unwrap();
            socket.flush().await.unwrap();

            let mut padded = PaddingStream::new(socket);
            let mut buf = [0u8; 5];
            padded.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"hello");
            padded.write_all(b"world").await.unwrap();
            padded.flush().await.unwrap();
            padded.shutdown().await.unwrap();
            let mut drain = [0u8; 64];
            let _ = padded.read(&mut drain).await;
        });

        let option = NaiveOutbound {
            pool: Default::default(),
            server: addr.ip().to_string(),
            port: addr.port(),
            username: Some(Secret::new("alice")),
            password: Some(Secret::new("secret")),
            protocol: NaiveProtocol::Http,
            tls_settings: Default::default(),
            custom_tls: None,
            insecure_concurrency: 0,
            extra_headers: vec![("X-Custom".into(), "ok".into())],
            idle_timeout: 0,
            tunnel_timeout: 0,
            udp: false,
            udp_over_tcp: false,
            udp_over_tcp_version: 1,
            dialer_proxy: None,
        };
        let target = Target {
            host: "example.com".into(),
            port: 443,
        };
        let mut dialed = dial(
            &option,
            &target,
            &[],
            Duration::from_secs(5),
            &ClientTls::new(&[]),
        )
        .await
        .unwrap();
        dialed.stream.write_all(b"hello").await.unwrap();
        dialed.stream.flush().await.unwrap();
        dialed.stream.shutdown().await.unwrap();
        let mut reply = [0u8; 5];
        dialed.stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"world");
        server.await.unwrap();
    }

    #[test]
    fn parses_mihomo_v1_19_35_36_proxy_and_dns_configs() {
        let yaml = r#"
dns:
  enable: true
  enhanced-mode: fake-ip
  fake-ip-disable-mapping: true
  nameserver:
    - 1.1.1.1
proxies:
  - name: naive-https
    type: naive
    server: proxy.example.com
    port: 443
    username: alice
    password: secret
    protocol: https
    sni: edge.example.com
    udp: true
    udp-over-tcp: true
    udp-over-tcp-version: 2
    insecure-concurrency: 2
    extra-headers: "X-One: 1\r\nX-Two: 2"
    idle-timeout: 300
    tunnel-timeout: 600
  - name: naive-quic
    type: naive
    server: quic.example.com
    port: 443
    protocol: quic
  - name: ts-oauth
    type: tailscale
    auth-key: tskey-client-example
    advertise-tags:
      - tag:mihomo
      - tag:edge-node
  - name: snell-v6
    type: snell
    server: snell.example.com
    port: 44046
    psk: super-secret-psk-1234
    version: 6
    userkey: alice-device-1
    udp: true
  - name: gost-ws
    type: gost-relay
    server: gost.example.com
    port: 443
    tls: true
    ws: true
    ws-opts:
      path: /relay
      headers:
        Host: cdn.example.com
  - name: vless-xhttp
    type: vless
    server: xhttp.example.com
    port: 443
    uuid: 00000000-0000-4000-8000-000000000001
    tls: true
    network: xhttp
    xhttp-opts:
      mode: stream-up
      max-receive-buffer-per-stream: 8388608
      download-settings:
        max-receive-buffer-per-stream: 16777216
  - name: sudoku-rate
    type: sudoku
    server: sudoku.example.com
    port: 443
    key: 00000000-0000-4000-8000-000000000001
    padding-rate: 0.25
"#;
        let cfg = crate::config::load_config(yaml, "test.yaml")
            .expect("v1.19.35-36 config parses")
            .config;
        assert!(cfg.dns.fake_ip_disable_mapping);
        assert!(cfg
            .dns
            .fake_ip_filter
            .iter()
            .any(|d| d == "dns.msftncsi.com"));
        assert!(cfg
            .dns
            .fake_ip_filter
            .iter()
            .any(|d| d == "www.msftncsi.com"));
        assert!(!cfg
            .dns
            .fake_ip_filter
            .iter()
            .any(|d| d.contains("msftnsci")));

        let naive = cfg
            .proxies
            .iter()
            .find(|p| p.name == "naive-https")
            .unwrap();
        assert_eq!(naive.type_name(), "naive");
        assert_eq!(naive.adapter_type_name(), "Naive");
        assert!(naive.udp_enabled());

        let naive_q = cfg.proxies.iter().find(|p| p.name == "naive-quic").unwrap();
        assert!(!naive_q.udp_enabled());

        let ts = cfg.proxies.iter().find(|p| p.name == "ts-oauth").unwrap();
        match &ts.protocol {
            crate::proxies::Protocol::Tailscale(o) => {
                assert_eq!(o.advertise_tags, vec!["tag:mihomo", "tag:edge-node"]);
            }
            _ => panic!("expected tailscale"),
        }

        let snell = cfg.proxies.iter().find(|p| p.name == "snell-v6").unwrap();
        match &snell.protocol {
            crate::proxies::Protocol::Snell(o) => {
                assert_eq!(
                    o.userkey.as_ref().map(|k| k.expose()),
                    Some("alice-device-1")
                );
            }
            _ => panic!("expected snell"),
        }

        let gost = cfg.proxies.iter().find(|p| p.name == "gost-ws").unwrap();
        match &gost.protocol {
            crate::proxies::Protocol::GostRelay(o) => {
                assert!(o.ws);
                assert_eq!(o.ws_path, "/relay");
                assert_eq!(
                    o.ws_headers,
                    vec![("Host".into(), "cdn.example.com".into())]
                );
            }
            _ => panic!("expected gost-relay"),
        }

        let vless = cfg
            .proxies
            .iter()
            .find(|p| p.name == "vless-xhttp")
            .unwrap();
        match &vless.protocol {
            crate::proxies::Protocol::Vless(o) => match &o.network {
                crate::proxies::VlessNetwork::Xhttp(opts) => {
                    assert_eq!(opts.request.max_receive_buffer_per_stream, 8_388_608);
                    assert_eq!(
                        opts.download
                            .as_ref()
                            .unwrap()
                            .request
                            .max_receive_buffer_per_stream,
                        16_777_216
                    );
                }
                _ => panic!("expected xhttp"),
            },
            _ => panic!("expected vless"),
        }

        let sudoku = cfg
            .proxies
            .iter()
            .find(|p| p.name == "sudoku-rate")
            .unwrap();
        match &sudoku.protocol {
            crate::proxies::Protocol::Sudoku(o) => {
                assert_eq!((o.padding_min, o.padding_max), (0, 25));
            }
            _ => panic!("expected sudoku"),
        }
    }
}
