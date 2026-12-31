// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Optional HTTP mask. Pushes and the streaming pull share a session ID,
//! but have independent sequence spaces and a fresh path for every POST.
use super::{
    codec::mac, error, handshake::mask, invalid, tcp_link, BoxStream, ClientTls, DialError, Key,
    Proxy, Target, TsudokuOutbound,
};
use crate::{
    outbound::{h2_stream, h3, quic, tls, xhttp::http1},
    proxies::{
        tsudoku::{HttpMask, Mode},
        TlsSettings,
    },
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use bytes::Bytes;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio_util::task::AbortOnDropHandle;
const PROTOCOL: &str = "Sudoku v2 httpmask";
const MAX_PUSH: usize = 256 << 10;

struct Session {
    key: Key,
    id: [u8; 16],
    host: String,
    tls: bool,
}

impl Session {
    fn new(option: &TsudokuOutbound, mask: &HttpMask) -> Self {
        let host = if mask.host.is_empty() {
            Target {
                host: option.server.clone(),
                port: option.port,
            }
            .authority()
        } else {
            mask.host.clone()
        };
        let key = Sha256::new()
            .chain_update(b"tsudoku httpht")
            .chain_update(B64.encode(option.server_key))
            .finalize()
            .into();
        Self {
            key,
            id: rand::random(),
            host,
            tls: mask.tls,
        }
    }

    fn path(&self, pull: bool, seq: u32) -> String {
        let nonce = rand::random::<[u8; 12]>();
        let mut raw = nonce.to_vec();
        raw.extend(self.id);
        raw.push(u8::from(pull));
        raw.extend(seq.to_be_bytes());
        mask(&self.key, &nonce, &mut raw[12..]);
        raw.extend_from_slice(&mac(&self.key, &[&raw])[..8]);
        let pad = rand::random::<u8>() & 15;
        raw.resize(41 + pad as usize, 0);
        rand::thread_rng().fill_bytes(&mut raw[41..]);
        format!("/{}", B64.encode(raw))
    }

    fn request(&self, path: &str, len: usize) -> io::Result<http::Request<()>> {
        let scheme = if self.tls { "https" } else { "http" };
        http::Request::post(format!("{scheme}://{}{path}", self.host))
            .header("content-type", "application/octet-stream")
            .header("content-length", len)
            .body(())
            .map_err(io::Error::other)
    }
}

enum Link {
    Http1(http1::Reader<BoxStream>),
    Http2(h2::client::SendRequest<Bytes>, Arc<h2_stream::Driver>),
    Http3(Arc<h3::Session>),
}

impl Link {
    async fn post(
        &mut self,
        session: &Session,
        pull: bool,
        seq: u32,
        body: &[u8],
        dest: &mut (impl AsyncWrite + Unpin),
    ) -> io::Result<()> {
        let path = session.path(pull, seq);
        match self {
            Self::Http1(reader) => {
                reader
                    .send_fixed(session.request(&path, body.len())?, body)
                    .await?;
                tokio::io::copy(&mut *reader, dest).await?;
                if !reader.can_reuse() {
                    return Err(invalid("Sudoku v2 HTTP connection closed"));
                }
            }
            Self::Http2(sender, _driver) => {
                let request = session.request(&path, body.len())?;
                let (response, stream) =
                    h2_stream::request(sender, request, body.is_empty()).await?;
                if !body.is_empty() {
                    h2_stream::BodyWriter::new(stream, PROTOCOL)
                        .send_body(Bytes::copy_from_slice(body))
                        .await?;
                }
                let response = response.await.map_err(io::Error::other)?;
                if response.status() != http::StatusCode::OK {
                    return Err(invalid("Sudoku v2 HTTP/2 request rejected"));
                }
                let mut reader = h2_stream::BodyReader::new(response.into_body(), PROTOCOL);
                tokio::io::copy(&mut reader, dest).await?;
            }
            Self::Http3(connection) => {
                let len = body.len().to_string();
                let (mut send, mut recv) = connection
                    .open_request(&[
                        (":method", "POST"),
                        (":scheme", "https"),
                        (":authority", &session.host),
                        (":path", &path),
                        ("content-type", "application/octet-stream"),
                        ("content-length", &len),
                    ])
                    .await?;
                if !body.is_empty() {
                    let mut data = vec![0]; // DATA
                    h3::encode_varint(body.len() as u64, &mut data);
                    send.write_all(&data).await.map_err(io::Error::other)?;
                    send.write_all(body).await.map_err(io::Error::other)?;
                }
                send.finish().map_err(io::Error::other)?;
                if h3::read_response(&mut recv).await?.status != 200 {
                    return Err(invalid("Sudoku v2 HTTP/3 request rejected"));
                }
                while let Some((kind, chunk)) = h3::read_frame_limited(&mut recv, 1 << 20).await? {
                    if kind == 0 {
                        dest.write_all(&chunk).await?
                    }
                }
            }
        }
        Ok(())
    }
}

async fn links(
    option: &TsudokuOutbound,
    session: &Session,
    via: &[&Proxy],
    limit: Duration,
    roots: &ClientTls,
) -> Result<(Link, Link, SocketAddr), DialError> {
    let host = session
        .host
        .parse::<http::uri::Authority>()
        .map_err(|_| error(invalid("invalid Sudoku v2 HTTP authority")))?;
    let name = host.host().trim_matches(['[', ']']);
    let mut settings = TlsSettings {
        sni: Some(name.to_string()),
        ..Default::default()
    };
    if option.mode == Mode::Force {
        let options = quic::QuicOptions::new(vec!["h3".to_string()]);
        let (conn, endpoint) = quic::connect_via(
            name,
            &option.server,
            option.port,
            &settings,
            roots,
            &options,
            limit,
            via,
        )
        .await?;
        let peer = conn.remote_address();
        let link = Arc::new(
            h3::Session::open_with_settings(conn, endpoint, &[])
                .await
                .map_err(error)?,
        );
        return Ok((Link::Http3(link.clone()), Link::Http3(link), peer));
    }
    let (mut stream, peer) = tcp_link(option, via, limit, roots).await?;
    if session.tls {
        settings.alpn = vec!["h2".to_string(), "http/1.1".to_string()];
        let secure = tls::wrap_stream(stream, name, &settings, roots)
            .await
            .map_err(error)?;
        if secure.get_ref().1.alpn_protocol() == Some(b"h2") {
            let (sender, driver) = h2_stream::open(secure).await.map_err(error)?;
            let driver = Arc::new(driver);
            return Ok((
                Link::Http2(sender.clone(), driver.clone()),
                Link::Http2(sender, driver),
                peer,
            ));
        }
        stream = Box::new(secure);
    }
    // HTTP/1 needs a separate connection while the pull body is streaming.
    let (mut push, _) = tcp_link(option, via, limit, roots).await?;
    if session.tls {
        settings.alpn = vec!["http/1.1".into()];
        push = Box::new(
            tls::wrap_stream(push, name, &settings, roots)
                .await
                .map_err(error)?,
        );
    }
    let h1 = |stream| Link::Http1(http1::Reader::for_protocol(stream, PROTOCOL));
    Ok((h1(push), h1(stream), peer))
}

pub(super) async fn connect(
    option: &TsudokuOutbound,
    mask: &HttpMask,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<(BoxStream, SocketAddr), DialError> {
    let session = Session::new(option, mask);
    let (push, pull, peer) = links(option, &session, via, limit, tls).await?;
    Ok((bridge(session, push, pull), peer))
}

// A peer may leave both POSTs waiting for response headers. Neither
// direction then polls the duplex pipe, so closure alone cannot wake the
// bridge. Cancel its task when the mux releases the last stream half.
struct Bridge {
    stream: DuplexStream,
    _task: AbortOnDropHandle<()>,
}

impl AsyncRead for Bridge {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Bridge {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

fn bridge(session: Session, mut push: Link, mut pull: Link) -> BoxStream {
    let (stream, bridge) = tokio::io::duplex(MAX_PUSH);
    let (mut input, mut output) = tokio::io::split(bridge);
    let task = tokio::spawn(async move {
        let upload = async {
            let mut buf = vec![0; MAX_PUSH];
            for seq in 0..=u32::MAX {
                let n = input.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                push.post(&session, false, seq, &buf[..n], &mut tokio::io::sink())
                    .await?;
            }
            Ok::<(), io::Error>(())
        };
        let download = async {
            for seq in 0..=u32::MAX {
                pull.post(&session, true, seq, &[], &mut output).await?;
            }
            Ok::<(), io::Error>(())
        };
        let result = tokio::select! {
            result = upload => result,
            result = download => result,
        };
        if let Err(e) = result {
            tracing::debug!(error=%e,"Sudoku v2 HTTP mask ended")
        }
    });
    Box::new(Bridge {
        stream,
        _task: AbortOnDropHandle::new(task),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        outbound::tsudoku::mux,
        proxies::{parse_proxies, Protocol},
    };
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::{TcpListener, TcpStream},
        time::timeout,
    };

    async fn stalled_post(listener: &TcpListener) -> (BufReader<TcpStream>, usize) {
        let (socket, _) = listener.accept().await.unwrap();
        let mut peer = BufReader::new(socket);
        let mut line = String::new();
        peer.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("POST /"));
        let mut size = None;
        loop {
            line.clear();
            assert!(peer.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    size = Some(value.trim().parse::<usize>().unwrap())
                }
            }
        }
        let n = size.unwrap();
        peer.read_exact(&mut vec![0; n]).await.unwrap();
        (peer, n)
    }

    #[tokio::test]
    async fn stalled_http_posts_close_when_the_mux_is_dropped() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let key = B64.encode([1; 32]);
        let server = B64.encode([2; 32]);
        let yaml = format!(
            "- {{name: test, type: sudoku, server: 127.0.0.1, port: {port}, key: '{key}', server-key: '{server}', httpmask: {{}}}}"
        );
        let proxies = parse_proxies(&serde_yaml::from_str(&yaml).unwrap()).unwrap();
        let Protocol::Tsudoku(option) = &proxies[0].protocol else {
            panic!()
        };
        let (link, _) = connect(
            option,
            option.httpmask.as_ref().unwrap(),
            &[],
            Duration::from_secs(3),
            &ClientTls::new(&[]),
        )
        .await
        .unwrap();
        let session = mux::Session::start(link, option).unwrap();
        let stream = session.open(&[0, 1, 127, 0, 0, 1, 0, 80]).await.unwrap();
        // Read both bodies, then deliberately leave both POSTs unanswered.
        let ((mut pull, pull_bytes), (mut push, push_bytes)) =
            timeout(Duration::from_secs(3), async {
                (stalled_post(&listener).await, stalled_post(&listener).await)
            })
            .await
            .expect("expected two complete requests");
        assert_ne!(pull_bytes == 0, push_bytes == 0, "one push and one pull");
        drop(stream);
        drop(session);
        timeout(Duration::from_secs(1), async {
            assert_eq!(pull.read(&mut [0]).await.unwrap(), 0);
            assert_eq!(push.read(&mut [0]).await.unwrap(), 0);
        })
        .await
        .expect("both stalled POST connections must close");
    }

    #[tokio::test]
    async fn stalled_http2_posts_release_the_shared_driver() {
        let (client, server) = tokio::io::duplex(65536);
        let (client, server) = tokio::join!(h2_stream::open(client), h2::server::handshake(server));
        let (sender, driver) = client.unwrap();
        let driver = Arc::new(driver);
        let weak = Arc::downgrade(&driver);
        let mut server = server.unwrap();
        let session = Session {
            key: [2; 32],
            id: [1; 16],
            host: "localhost".into(),
            tls: true,
        };
        let mut stream = bridge(
            session,
            Link::Http2(sender.clone(), driver.clone()),
            Link::Http2(sender, driver),
        );
        stream.write_all(b"outgoing").await.unwrap();
        // Keep both response handles open without sending headers.
        let _pending = timeout(Duration::from_secs(3), async {
            let first = server.accept().await.unwrap().unwrap();
            let second = server.accept().await.unwrap().unwrap();
            [first, second]
        })
        .await
        .expect("expected two HTTP/2 requests");
        assert!(weak.upgrade().is_some());
        drop(stream);
        let next = timeout(Duration::from_secs(1), server.accept())
            .await
            .expect("the stalled HTTP/2 connection must close");
        assert!(!matches!(next, Some(Ok(_))));
        assert!(weak.upgrade().is_none());
    }
}
