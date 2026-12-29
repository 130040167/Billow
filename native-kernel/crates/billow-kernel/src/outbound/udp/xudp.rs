//! XUDP multiplexes datagrams over both VLESS streams and VMess records.
//! A record can end in the middle of a frame or contain several frames.

use super::{DatagramBuffer, Target};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const NEW: u8 = 1;
const KEEP: u8 = 2;
const END: u8 = 3;
const KEEPALIVE: u8 = 4;
const DATA: u8 = 1;
const ERROR: u8 = 2;
const UDP: u8 = 2;

pub(super) fn encode(
    frame: &mut Vec<u8>,
    first: bool,
    target: &Target,
    payload: &[u8],
) -> io::Result<()> {
    let length = u16::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "XUDP datagram too long"))?;
    frame.clear();
    frame.reserve((13 + target.host.len().min(255)).max(28) + payload.len());
    frame.extend_from_slice(&[0, 0, 0, 1, if first { NEW } else { KEEP }, DATA, UDP]);
    frame.extend_from_slice(&target.port.to_be_bytes());
    match target.host.parse::<IpAddr>() {
        Ok(IpAddr::V4(addr)) => {
            frame.push(1);
            frame.extend_from_slice(&addr.octets());
        }
        Ok(IpAddr::V6(addr)) => {
            frame.push(3);
            frame.extend_from_slice(&addr.octets());
        }
        Err(_) => {
            let len = u8::try_from(target.host.len())
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid XUDP host length")
                })?;
            frame.extend_from_slice(&[2, len]);
            frame.extend_from_slice(target.host.as_bytes());
        }
    }
    let header_len = (frame.len() - 2) as u16;
    frame[..2].copy_from_slice(&header_len.to_be_bytes());
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(())
}

fn address(bytes: &[u8]) -> Option<Target> {
    let [UDP, high, low, family, rest @ ..] = bytes else {
        return None;
    };
    let port = u16::from_be_bytes([*high, *low]);
    let host = match family {
        1 => Ipv4Addr::from(<[u8; 4]>::try_from(rest.get(..4)?).ok()?).to_string(),
        3 => Ipv6Addr::from(<[u8; 16]>::try_from(rest.get(..16)?).ok()?).to_string(),
        2 => {
            let (&len, name) = rest.split_first()?;
            let name = name.get(..usize::from(len))?;
            if name.is_empty() {
                return None;
            }
            std::str::from_utf8(name).ok()?.to_owned()
        }
        _ => return None,
    };
    Some(Target { host, port })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Frame {
    Incomplete,
    End,
    Datagram(Target, usize),
}

#[derive(Default)]
pub(super) struct Reader {
    bytes: Vec<u8>,
    cursor: usize,
}

impl Reader {
    /// Compact only a partial frame when more input is needed. Draining the
    /// front after every small datagram repeatedly copies the rest of a record.
    pub(super) fn pending(&mut self) -> &mut Vec<u8> {
        if self.cursor > 0 {
            self.bytes.copy_within(self.cursor.., 0);
            self.bytes.truncate(self.bytes.len() - self.cursor);
            self.cursor = 0;
        }
        &mut self.bytes
    }

    pub(super) fn push_record(&mut self, record: Vec<u8>) {
        if self.cursor == self.bytes.len() {
            self.bytes = record;
            self.cursor = 0;
        } else {
            self.pending().extend_from_slice(&record);
        }
    }

    pub(super) fn eof(&self) -> io::Result<Option<(Target, usize)>> {
        if self.cursor == self.bytes.len() {
            Ok(None)
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete XUDP frame",
            ))
        }
    }

    pub(super) fn next<B: DatagramBuffer + ?Sized>(
        &mut self,
        bound: Option<&Target>,
        output: &mut B,
    ) -> io::Result<Frame> {
        loop {
            let bytes = &self.bytes[self.cursor..];
            if bytes.len() < 6 {
                return Ok(Frame::Incomplete);
            }
            let header = 2 + usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
            let status = bytes[4];
            let option = bytes[5];
            if header < 6 || !matches!(status, KEEP | END | KEEPALIVE) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid XUDP reply header",
                ));
            }
            if bytes.len() < header {
                return Ok(Frame::Incomplete);
            }
            if option & ERROR != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "XUDP peer reported an error",
                ));
            }
            if status == END {
                return Ok(Frame::End);
            }
            // Only DATA frames include a length field. In particular, the
            // next two bytes after a keepalive can start a new header.
            if option & DATA == 0 {
                self.cursor += header;
                continue;
            }
            let Some(length) = bytes.get(header..header + 2) else {
                return Ok(Frame::Incomplete);
            };
            let len = usize::from(u16::from_be_bytes([length[0], length[1]]));
            let end = header + 2 + len;
            let Some(payload) = bytes.get(header + 2..end) else {
                return Ok(Frame::Incomplete);
            };
            self.cursor += end;
            if status == KEEPALIVE {
                continue;
            }
            let target = if header == 6 {
                bound.cloned()
            } else {
                address(&bytes[6..header])
            }
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid XUDP reply address")
            })?;
            output.put_payload(payload)?;
            return Ok(Frame::Datagram(target, len));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(host: &str) -> Target {
        Target {
            host: host.into(),
            port: 5353,
        }
    }

    #[test]
    fn every_record_boundary_preserves_keepalives_datagrams_and_end() {
        let original = target("192.0.2.1");
        for host in ["192.0.2.2", "2001:db8::1", "echo.test"] {
            let mut bytes = vec![0, 4, 0, 0, KEEPALIVE, 0, 0, 4, 0, 1, KEEP, 0];
            let mut reply = Vec::new();
            encode(&mut reply, false, &target(host), b"other").unwrap();
            bytes.extend(reply);
            bytes.extend([0, 4, 0, 0, KEEPALIVE, DATA, 0, 1, 9]);
            bytes.extend([0, 4, 0, 1, KEEP, DATA, 0, 3, 1, 2, 3]);
            bytes.extend([0, 4, 0, 1, END, 0]);
            for split in 0..=bytes.len() {
                let mut reader = Reader::default();
                let mut out = Vec::new();
                let mut replies = Vec::new();
                let mut ended = false;
                for part in [&bytes[..split], &bytes[split..]] {
                    if part.is_empty() {
                        continue;
                    }
                    reader.push_record(part.to_vec());
                    loop {
                        match reader.next(Some(&original), &mut out).unwrap() {
                            Frame::Incomplete => break,
                            Frame::End => {
                                ended = true;
                                break;
                            }
                            Frame::Datagram(from, len) => replies.push((from, out[..len].to_vec())),
                        }
                    }
                }
                assert!(ended, "split at {split}");
                assert_eq!(
                    replies,
                    [
                        (target(host), b"other".to_vec()),
                        (original.clone(), vec![1, 2, 3])
                    ]
                );
            }
        }
    }

    #[test]
    fn malformed_explicit_addresses_never_fall_back_to_the_bound_target() {
        for bytes in [
            vec![0, 3, 0, 1, KEEP, DATA, 0, 0],
            vec![0, 4, 0, 1, NEW, DATA, 0, 0],
            vec![0, 6, 0, 1, KEEP, DATA, UDP, 0, 0, 0],
            vec![0, 8, 0, 1, KEEP, DATA, UDP, 0, 53, 1, 0, 0],
            vec![0, 9, 0, 1, KEEP, DATA, UDP, 0, 53, 2, 5, 0, 0],
            vec![0, 12, 0, 1, KEEP, DATA, 1, 0, 53, 1, 127, 0, 0, 1, 0, 0],
        ] {
            let mut reader = Reader::default();
            reader.push_record(bytes);
            let result = reader.next(Some(&target("192.0.2.1")), &mut Vec::new());
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn peer_error_partial_eof_and_small_buffers_do_not_return_partial_datagrams() {
        let mut reader = Reader::default();
        let mut out = [0; 2];
        let bound = target("echo.test");
        reader.push_record(vec![0, 4, 0, 1, KEEP, DATA, 0, 3, 1, 2]);
        assert_eq!(
            reader.next(Some(&bound), &mut out[..]).unwrap(),
            Frame::Incomplete
        );
        assert_eq!(
            reader.eof().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        reader.push_record(vec![3]);
        let result = reader.next(Some(&bound), &mut out[..]);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(out, [0, 0]);
        reader.push_record(vec![0, 4, 0, 1, KEEP, ERROR | DATA]);
        let result = reader.next(Some(&bound), &mut out[..]);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionReset);
    }

    #[test]
    fn wire_lengths_are_checked_before_encoding() {
        let mut frame = Vec::new();
        let payload = vec![0xab; usize::from(u16::MAX) + 1];
        let long = target(&"a".repeat(256));
        let to = target("192.0.2.1");
        assert!(encode(&mut frame, true, &long, &[]).is_err());
        assert!(encode(&mut frame, true, &to, &payload).is_err());
        encode(&mut frame, true, &to, &payload[1..]).unwrap();
        assert_eq!(
            &frame[..16],
            &[0, 12, 0, 1, 1, 1, 2, 20, 233, 1, 192, 0, 2, 1, 255, 255]
        );
        assert_eq!(&frame[16..], &payload[1..]);
    }
}
