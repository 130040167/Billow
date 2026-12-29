//! TrustTunnel outbound: TLS + HTTP/2 `CONNECT`.
//!
//! The pinned `transport/trusttunnel` client opens an HTTP/2 connection (ALPN
//! `h2`) and sends a `CONNECT` request whose `:authority` is the target and
//! whose `Proxy-Authorization` is `Basic base64(user:password)`. A `200`
//! response turns the stream into the tunnel: request body bytes travel as
//! DATA frames, response body bytes come back as DATA frames. The `_udp2`
//! magic authority opens the same h2 stream as a framed packet association
//! ([`TrustTunnelUdp`]); ICMP (`_icmp`) and the QUIC transport are still
//! rejected at load time instead of being ignored.

use std::io;
use std::net::IpAddr;

use bytes::BytesMut;
use tokio::io::{AsyncRead, AsyncWriteExt};

pub use super::h2_stream::H2Tunnel;
use super::tls::ClientTls;
use super::{base64, connect_tcp, handshake, tls, BoxStream, DialError, DialSetup, Dialed, Target};
use crate::proxies::TrustTunnelOutbound;

pub async fn dial(
    option: &TrustTunnelOutbound,
    target: &Target,
    tls: &ClientTls,
) -> Result<Dialed, DialError> {
    let user_agent = format!("{} billow-kernel/{}", std::env::consts::OS, env!("CARGO_PKG_VERSION"));
    let tcp = connect_tcp(&option.server, option.port).await?;
    let server = tcp.peer_addr().map_err(|e| handshake("trusttunnel", e))?;
    let stream = open(Box::new(tcp), option, &target.authority(), &user_agent, tls).await?;
    Ok(Dialed {
        setup: DialSetup::Fresh,
        stream: Box::new(stream),
        server,
    })
}

/// TCP and the `_udp2` association share TLS, HTTP/2 and authentication.
async fn open(
    stream: BoxStream,
    option: &TrustTunnelOutbound,
    authority: &str,
    user_agent: &str,
    tls: &ClientTls,
) -> Result<H2Tunnel, DialError> {
    let mut settings = option.tls_settings.as_ref().clone();
    if settings.alpn.is_empty() {
        settings.alpn = vec!["h2".to_string()];
    }
    let stream = tls::wrap_stream(stream, &option.server, &settings, tls)
        .await
        .map_err(|e| handshake("trusttunnel tls", e))?;

    let auth = format!(
        "Basic {}",
        base64(
            format!("{}:{}", option.username.expose(), option.password.expose()).as_bytes()
        )
    );
    let request = http::Request::builder()
        .method(http::Method::CONNECT)
        .uri(authority)
        .header(http::header::PROXY_AUTHORIZATION, auth)
        .header(http::header::USER_AGENT, user_agent)
        .body(())
        .map_err(|e| handshake("trusttunnel request", io::Error::other(e)))?;

    let (tunnel, status) = H2Tunnel::connect(stream, request, "trusttunnel")
        .await
        .map_err(|e| handshake("trusttunnel h2", e))?;
    if status != http::StatusCode::OK {
        return Err(handshake(
            "trusttunnel response",
            io::Error::new(
                io::ErrorKind::ConnectionRefused,
                format!(
                    "trusttunnel server answered {status} (wrong credentials or unsupported target)"
                ),
            ),
        ));
    }
    Ok(tunnel)
}

/// The `_udp2` packet stream of one TrustTunnel association.
///
/// Pinned `writePacketToServer` / `readPacketFromServer`: every datagram is a
/// length-prefixed record on the h2 stream,
/// `u32 length | source 16+2 | destination 16+2 | u8 app-name length | app name | payload`
/// in the client-to-server direction and
/// `u32 length | source 16+2 | local 16+2 | payload` back. Addresses are
/// 16-byte forms (IPv4 in the last four bytes) and the length covers
/// everything after itself. Like the pinned client, a destination must be an
/// IP: names are resolved first (that is what the pinned `ResolveUDP` does
/// before it builds the association).
pub struct TrustTunnelUdp {
    tunnel: H2Tunnel,
    read_buf: BytesMut,
}

/// The pinned `AppName` field's value (`C.Name`); the server only skips it.
const APP_NAME: &str = "mihomo";

impl TrustTunnelUdp {
    pub async fn connect(
        option: &TrustTunnelOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<TrustTunnelUdp, DialError> {
        debug_assert!(option.udp);
        let stream =
            super::udp::server_stream(&option.server, option.port, via, timeout, tls).await?;
        let user_agent = format!("{} _udp2", std::env::consts::OS);
        let tunnel = open(stream, option, "_udp2", &user_agent, tls).await?;
        Ok(TrustTunnelUdp {
            tunnel,
            read_buf: BytesMut::new(),
        })
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        // The `_udp2` record carries only 16-byte addresses, so the caller
        // resolves a name first (the pinned `Base.ResolveUDP`); an unresolved
        // name is a caller error, never a silent system-resolver dial.
        let address = target.host.parse::<IpAddr>().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "trusttunnel UDP destination must be resolved to an IP address first",
            )
        })?;
        if payload.len() > super::udp::MAX_DATAGRAM {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "trusttunnel UDP payload exceeds the datagram limit",
            ));
        }
        let frame = encode_packet(address, target.port, payload);
        self.tunnel.write_all(&frame).await?;
        self.tunnel.flush().await
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        read_frame(&mut self.tunnel, &mut self.read_buf, buffer).await
    }

    pub(crate) async fn recv_vec(&mut self, buffer: &mut Vec<u8>) -> io::Result<Option<(Target, usize)>> {
        read_frame(&mut self.tunnel, &mut self.read_buf, buffer).await
    }
}

const UDP_HEADER: usize = 16 + 2 + 16 + 2;

async fn read_frame<R: AsyncRead + Unpin, B: super::udp::DatagramBuffer + ?Sized>(
    stream: &mut R,
    pending: &mut BytesMut,
    buffer: &mut B,
) -> io::Result<Option<(Target, usize)>> {
    loop {
        if let Some(&len) = pending.first_chunk::<4>() {
            let length = u32::from_be_bytes(len) as usize;
            // Check before adding the prefix on 32-bit systems. A reply
            // contains two addresses and exactly one UDP datagram.
            if !(UDP_HEADER..=UDP_HEADER + super::udp::MAX_DATAGRAM).contains(&length) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid trusttunnel UDP length"));
            }
            let end = 4 + length;
            if let Some(body) = pending.get(4..end) {
                let (target, payload) = decode_packet(body)?;
                let result = buffer.put_payload(payload).map(|()| Some((target, payload.len())));
                super::udp::consume_frame(pending, end);
                return result;
            }
        }
        if !super::udp::read_frame_bytes(stream, pending).await? {
            return Ok(None);
        }
    }
}

/// The client-to-server record of pinned `writePacketToServer`: the length
/// covers everything after itself, the source address/port are zero (unknown)
/// and the destination is the padded 16-byte address.
fn encode_packet(address: IpAddr, port: u16, payload: &[u8]) -> Vec<u8> {
    let app = APP_NAME;
    let length = UDP_HEADER + 1 + app.len() + payload.len();
    let mut frame = Vec::with_capacity(4 + length);
    frame.extend_from_slice(&(length as u32).to_be_bytes());
    frame.extend_from_slice(&[0u8; 16]);
    frame.extend_from_slice(&0u16.to_be_bytes());
    frame.extend_from_slice(&padding_ip(address));
    frame.extend_from_slice(&port.to_be_bytes());
    frame.push(app.len() as u8);
    frame.extend_from_slice(app.as_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// The server-to-client record body of pinned `readPacketFromServer`:
/// `source 16+2 | local 16+2 | payload`.
fn decode_packet(body: &[u8]) -> io::Result<(Target, &[u8])> {
    if body.len() < UDP_HEADER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "trusttunnel UDP record is shorter than its header",
        ));
    }
    let address = parse_padding_ip(&body[..16]);
    let port = u16::from_be_bytes([body[16], body[17]]);
    Ok((
        Target {
            host: address.to_string(),
            port,
        },
        &body[UDP_HEADER..],
    ))
}

/// `buildPaddingIP`: IPv4 in the last four bytes of the 16-byte form.
fn padding_ip(addr: IpAddr) -> [u8; 16] {
    let mut buffer = [0u8; 16];
    match addr {
        IpAddr::V4(ip) => buffer[12..].copy_from_slice(&ip.octets()),
        IpAddr::V6(ip) => buffer = ip.octets(),
    }
    buffer
}

/// `parse16BytesIP`: a zero prefix (except `::1`) means IPv4 in the last four
/// bytes, as the pinned helper decodes it.
fn parse_padding_ip(bytes: &[u8]) -> IpAddr {
    let zero_prefix = bytes[..12].iter().all(|byte| *byte == 0);
    let loopback = bytes[12..16] == [0, 0, 0, 1];
    if zero_prefix && !loopback {
        IpAddr::V4(std::net::Ipv4Addr::new(
            bytes[12], bytes[13], bytes[14], bytes[15],
        ))
    } else {
        let mut octets = [0u8; 16];
        octets.copy_from_slice(&bytes[..16]);
        IpAddr::V6(octets.into())
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn udp_rejects_invalid_lengths_before_waiting_for_the_body() {
        for size in [35, (UDP_HEADER + super::super::udp::MAX_DATAGRAM + 1) as u32, u32::MAX] {
            let bytes = size.to_be_bytes();
            let mut pending = BytesMut::new();
            let mut out = Vec::new();
            let error = read_frame(&mut bytes.as_slice(), &mut pending, &mut out).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(pending.len(), 4);
            assert!(out.is_empty());
        }
    }

    #[tokio::test]
    async fn udp_keeps_boundaries_after_a_short_buffer_and_reports_partial_eof() {
        let mut frame = ((UDP_HEADER + 3) as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(&padding_ip("127.0.0.1".parse().unwrap()));
        frame.extend_from_slice(&53u16.to_be_bytes());
        frame.extend_from_slice(&[0; 18]);
        frame.extend_from_slice(b"abc");
        let bytes = [frame.as_slice(), &frame, &frame[..frame.len() - 1]].concat();
        let mut stream = bytes.as_slice();
        let mut pending = BytesMut::new();
        let mut tiny = [0xff; 2];
        let error = read_frame(&mut stream, &mut pending, &mut tiny[..]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(tiny, [0xff; 2]);
        let mut out = Vec::new();
        let from = Target { host: "127.0.0.1".into(), port: 53 };
        assert_eq!(read_frame(&mut stream, &mut pending, &mut out).await.unwrap(), Some((from, 3)));
        assert_eq!(out, b"abc");
        let error = read_frame(&mut stream, &mut pending, &mut out).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn basic_authorization_matches_rfc7617() {
        assert_eq!(
            format!(
                "Basic {}",
                base64(format!("{}:{}", "alice", "s3cret").as_bytes())
            ),
            "Basic YWxpY2U6czNjcmV0"
        );
    }

    #[test]
    fn udp_packet_framing_matches_the_pinned_layout() {
        // `packet.go::writePacketToServer`: IPv4 padded into the last four
        // bytes, zero source address/port, `mihomo` app name, payload.
        let frame = encode_packet(
            "10.0.0.7".parse().unwrap(),
            5353,
            b"payload",
        );
        assert_eq!(&frame[..4], &((16 + 2 + 16 + 2 + 1 + 6 + 7u32) as u32).to_be_bytes());
        assert!(frame[4..20].iter().all(|byte| *byte == 0), "source address");
        assert_eq!(&frame[20..22], &[0, 0], "source port");
        assert_eq!(&frame[22..38], &padding_ip("10.0.0.7".parse().unwrap()));
        assert_eq!(&frame[38..40], &5353u16.to_be_bytes());
        assert_eq!(frame[40], 6);
        assert_eq!(&frame[41..47], b"mihomo");
        assert_eq!(&frame[47..], b"payload");

        // The reply body the pinned `readPacketFromServer` parses back:
        // `source 16+2 | local 16+2 | payload`.
        let mut body = Vec::new();
        body.extend_from_slice(&padding_ip("192.0.2.9".parse().unwrap()));
        body.extend_from_slice(&443u16.to_be_bytes());
        body.extend_from_slice(&[0u8; 16]);
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(b"reply");
        let (target, payload) = decode_packet(&body).expect("reply decodes");
        assert_eq!(target.host, "192.0.2.9");
        assert_eq!(target.port, 443);
        assert_eq!(payload, b"reply");

        // IPv6 keeps the full 16 bytes; `::1` is not read as an IPv4 address.
        let ipv6 = padding_ip("2001:db8::1".parse().unwrap());
        assert_eq!(parse_padding_ip(&ipv6), "2001:db8::1".parse::<IpAddr>().unwrap());
        assert_eq!(
            parse_padding_ip(&padding_ip("::1".parse().unwrap())),
            "::1".parse::<IpAddr>().unwrap()
        );
    }
}
