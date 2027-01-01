use super::{InitialInspection, MAX_CRYPTO_BYTES};
use crate::sniff::{read_length, take, validated_host, TLS_EXT_ECH};

pub(super) fn inspect_prefix_with_ech(data: &[u8]) -> (InitialInspection, bool) {
    match server_name_and_ech(data) {
        Ok((host, ech)) => (InitialInspection::Host(host), ech),
        Err(PrefixError::Incomplete) => (InitialInspection::Pending, false),
        Err(PrefixError::Invalid) => (InitialInspection::Stop, false),
    }
}

enum PrefixError {
    Incomplete,
    Invalid,
}

/// A TLS vector whose declared extent may exceed the contiguous bytes received.
struct Prefix<'a> {
    bytes: &'a [u8],
    remaining: usize,
}

impl<'a> Prefix<'a> {
    fn split(&mut self, length: usize) -> Result<Self, PrefixError> {
        if length > self.remaining {
            return Err(PrefixError::Invalid);
        }
        let captured = length.min(self.bytes.len());
        let (bytes, rest) = self.bytes.split_at(captured);
        self.bytes = rest;
        self.remaining -= length;
        Ok(Self {
            bytes,
            remaining: length,
        })
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], PrefixError> {
        let part = self.split(length)?;
        if part.bytes.len() == length {
            Ok(part.bytes)
        } else {
            Err(PrefixError::Incomplete)
        }
    }

    fn len8(&mut self) -> Result<usize, PrefixError> {
        Ok(usize::from(self.take(1)?[0]))
    }

    fn len16(&mut self) -> Result<usize, PrefixError> {
        let bytes = self.take(2)?;
        Ok(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
    }
}

fn server_name_and_ech(mut data: &[u8]) -> Result<(String, bool), PrefixError> {
    let kind = take(&mut data, 1).ok_or(PrefixError::Incomplete)?[0];
    if kind != 1 {
        return Err(PrefixError::Invalid);
    }
    let length = read_length(&mut data, 3).ok_or(PrefixError::Incomplete)?;
    if length > MAX_CRYPTO_BYTES - 4 {
        return Err(PrefixError::Invalid);
    }

    let mut hello = Prefix {
        bytes: data,
        remaining: length,
    };
    hello.take(34)?; // legacy_version and random
    let session_len = hello.len8()?;
    if session_len > 32 {
        return Err(PrefixError::Invalid);
    }
    hello.take(session_len)?;
    let ciphers_len = hello.len16()?;
    if ciphers_len % 2 != 0 {
        return Err(PrefixError::Invalid);
    }
    hello.take(ciphers_len)?;
    let compression_len = hello.len8()?;
    hello.take(compression_len)?;

    let extensions_len = hello.len16()?;
    if extensions_len != hello.remaining {
        return Err(PrefixError::Invalid);
    }
    let mut found_host: Option<String> = None;
    let mut ech = false;
    while hello.remaining != 0 {
        // Once SNI is found, scan only already-buffered remaining extensions
        // for ECH (0xfe0d) without blocking on trailing ClientHello padding.
        if found_host.is_some() && hello.bytes.len() < 4 {
            break;
        }
        let kind = hello.len16()?;
        let length = hello.len16()?;
        if kind == TLS_EXT_ECH {
            ech = true;
            if found_host.is_some() {
                break;
            }
            if length == hello.remaining {
                break;
            }
            hello.take(length)?;
        } else if kind == 0 && found_host.is_none() {
            // The rest of the ClientHello, including any trailing padding,
            // need not arrive before a complete server_name can be used.
            if let Some(host) = read_names(hello.split(length)?)? {
                found_host = Some(host);
                if ech {
                    break;
                }
            }
        } else if found_host.is_some() {
            if length > hello.remaining || length > hello.bytes.len() {
                break;
            }
            let _ = hello.take(length);
        } else {
            if length == hello.remaining {
                break; // The final extension cannot contain a later SNI.
            }
            hello.take(length)?;
        }
    }
    found_host.map(|host| (host, ech)).ok_or(PrefixError::Invalid)
}

fn read_names(mut names: Prefix<'_>) -> Result<Option<String>, PrefixError> {
    let names_len = names.len16()?;
    if names_len != names.remaining {
        return Err(PrefixError::Invalid);
    }
    while names.remaining != 0 {
        let kind = names.len8()?;
        let length = names.len16()?;
        let name = names.take(length)?;
        if kind == 0 {
            let name = std::str::from_utf8(name).map_err(|_| PrefixError::Invalid)?;
            if name.ends_with('.') || name.trim() != name {
                return Err(PrefixError::Invalid);
            }
            return validated_host(name).map(Some).ok_or(PrefixError::Invalid);
        }
    }
    Ok(None)
}
