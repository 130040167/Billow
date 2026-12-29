//! Length-prefixed UDP replies on a byte stream. The relay can cancel a read
//! on every send, so only consume bytes once the entire frame has arrived.

use super::{parse_address, parse_datagram, parse_packet_address, DatagramBuffer, Target};
use bytes::BytesMut;
use std::io;
use tokio::io::AsyncRead;

#[derive(Clone, Copy)]
pub(super) enum Format {
    Trojan,
    Uot,
    PacketAddr,
    Mieru,
    Sudoku,
}

struct Reply<'a> {
    from: Target,
    payload: &'a [u8],
    consumed: usize,
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

impl Format {
    pub(super) async fn recv<R, B>(
        self,
        stream: &mut R,
        pending: &mut BytesMut,
        out: &mut B,
    ) -> io::Result<Option<(Target, usize)>>
    where
        R: AsyncRead + Unpin + ?Sized,
        B: DatagramBuffer + ?Sized,
    {
        loop {
            if let Some(Reply {
                from,
                payload,
                consumed,
            }) = self.decode(pending)?
            {
                let result = out
                    .put_payload(payload)
                    .map(|()| Some((from, payload.len())));
                // A small caller buffer drops just this datagram. Leave the
                // next reply aligned, even if both arrived in one read.
                super::consume_frame(pending, consumed);
                return result;
            }
            // Decoders bound every pending frame by at most two u16 lengths
            // plus a fixed header. A bad address family fails immediately.
            if !super::read_frame_bytes(stream, pending).await? {
                return Ok(None);
            }
        }
    }

    fn decode(self, bytes: &[u8]) -> io::Result<Option<Reply<'_>>> {
        let (from, payload, consumed) = match self {
            Self::Trojan | Self::Uot => return self.addressed(bytes),
            Self::PacketAddr => {
                let Some(&len) = bytes.first_chunk::<2>() else {
                    return Ok(None);
                };
                let end = 2 + usize::from(u16::from_be_bytes(len));
                let Some(packet) = bytes.get(2..end) else {
                    return Ok(None);
                };
                let (from, offset) = parse_packet_address(packet, 0)
                    .ok_or_else(|| invalid("invalid VLESS packet-addr reply"))?;
                (from, &packet[offset..], end)
            }
            Self::Mieru => {
                if bytes.first().is_some_and(|&byte| byte != 0) {
                    return Err(invalid("invalid Mieru UDP frame prefix"));
                }
                let Some(&[_, hi, lo]) = bytes.first_chunk::<3>() else {
                    return Ok(None);
                };
                let end = 3 + usize::from(u16::from_be_bytes([hi, lo]));
                let Some(&suffix) = bytes.get(end) else {
                    return Ok(None);
                };
                if suffix != 0xff {
                    return Err(invalid("invalid Mieru UDP frame suffix"));
                }
                let packet = &bytes[3..end];
                let reply = parse_datagram(packet)
                    .ok_or_else(|| invalid("invalid Mieru SOCKS5 UDP header"))?;
                (reply.target, &packet[reply.offset..], end + 1)
            }
            Self::Sudoku => {
                let Some(&[a, b, c, d]) = bytes.first_chunk::<4>() else {
                    return Ok(None);
                };
                let start = 4 + usize::from(u16::from_be_bytes([a, b]));
                if start == 4 {
                    return Err(invalid("empty Sudoku UoT address"));
                }
                let end = start + usize::from(u16::from_be_bytes([c, d]));
                let Some(payload) = bytes.get(start..end) else {
                    return Ok(None);
                };
                // The peer may pad the address after its SOCKS5 encoding.
                let (from, _) = parse_address(&bytes[4..start], 0)
                    .ok_or_else(|| invalid("invalid Sudoku UoT address"))?;
                (from, payload, end)
            }
        };
        Ok(Some(Reply {
            from,
            payload,
            consumed,
        }))
    }

    fn addressed(self, bytes: &[u8]) -> io::Result<Option<Reply<'_>>> {
        let Some(&family) = bytes.first() else {
            return Ok(None);
        };
        // Wait for the whole frame before allocating the address string.
        // Both encodings end in a two-byte port, followed by payload length.
        let addr_len = match (self, family) {
            (Self::Trojan, 1) | (Self::Uot, 0) => 7,
            (Self::Trojan, 4) | (Self::Uot, 1) => 19,
            (Self::Trojan, 3) | (Self::Uot, 2) => match bytes.get(1) {
                Some(0) => return Err(invalid("empty UDP hostname")),
                Some(&len) => 4 + usize::from(len),
                None => return Ok(None),
            },
            _ => return Err(invalid("invalid UDP address family")),
        };
        let mut start = addr_len + 2;
        let Some([hi, lo]) = bytes.get(addr_len..start) else {
            return Ok(None);
        };
        if matches!(self, Self::Trojan) {
            let Some(delimiter) = bytes.get(start..start + 2) else {
                return Ok(None);
            };
            if delimiter != b"\r\n" {
                return Err(invalid("invalid Trojan UDP frame delimiter"));
            }
            start += 2;
        }
        let end = start + usize::from(u16::from_be_bytes([*hi, *lo]));
        let Some(payload) = bytes.get(start..end) else {
            return Ok(None);
        };
        let address = &bytes[..addr_len];
        let (from, _) = if matches!(self, Self::Trojan) {
            parse_address(address, 0)
        } else {
            super::super::tuic::parse_uot_address(address, 0)
        }
        .ok_or_else(|| invalid("invalid UDP reply address"))?;
        Ok(Some(Reply {
            from,
            payload,
            consumed: end,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_frames_need_every_byte_and_leave_the_next_frame_untouched() {
        let cases: &[(Format, &[u8])] = &[
            (Format::Uot, b"\0\x7f\0\0\x01\0\x35\0\x02ok"),
            (Format::Trojan, b"\x01\x7f\0\0\x01\0\x35\0\x02\r\nok"),
            (Format::PacketAddr, b"\0\x09\x01\x7f\0\0\x01\0\x35ok"),
            (Format::Mieru, b"\0\0\x0c\0\0\0\x01\x7f\0\0\x01\0\x35ok\xff"),
            (Format::Sudoku, b"\0\x09\0\x02\x01\x7f\0\0\x01\0\x35\0\0ok"),
        ];
        for &(format, bytes) in cases {
            for split in 0..bytes.len() {
                assert!(format.decode(&bytes[..split]).unwrap().is_none());
            }
            let two = [bytes, bytes].concat();
            let reply = format.decode(&two).unwrap().unwrap();
            assert_eq!(
                reply.from,
                Target {
                    host: "127.0.0.1".into(),
                    port: 53
                }
            );
            assert_eq!(reply.payload, b"ok");
            assert_eq!(&two[reply.consumed..], bytes);
        }
    }

    #[test]
    fn invalid_headers_are_distinct_from_partial_frames() {
        let cases: &[(Format, &[u8])] = &[
            (Format::Uot, &[3]),
            (Format::Trojan, &[3, 0]),
            (Format::PacketAddr, b"\0\x03\x02\0\0"),
            (Format::Mieru, &[1]),
            (Format::Mieru, b"\0\0\x0c\0\0\0\x01\x7f\0\0\x01\0\x35ok\0"),
            (Format::Mieru, b"\0\0\0\xff"),
            (Format::Sudoku, &[0, 0, 0, 1]),
        ];
        for &(format, bytes) in cases {
            assert!(
                matches!(format.decode(bytes), Err(e) if e.kind() == io::ErrorKind::InvalidData)
            );
        }
    }
}
