//! WebRTC DTLS responder for the Alpha peer (GPL-3.0, 4629332).
//! An address is admitted by authenticated STUN before a cookie is issued.
//! No certificate or key is generated until that address returns the cookie.

use super::*;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use x25519_dalek::StaticSecret;

pub(in super::super) struct Acceptor {
    cookie: [u8; 16],
    pending: Option<Pending>,
}

struct Pending {
    flight: Vec<u8>,
    randoms: [u8; 64],
    hello_hash: [u8; 32],
    secret: StaticSecret,
    transcript: Sha256,
}

impl Acceptor {
    pub(in super::super) fn new() -> Self {
        Self {
            cookie: rand::random(),
            pending: None,
        }
    }

    pub(in super::super) fn hello(&mut self, mut request: &[u8]) -> io::Result<Vec<u8>> {
        // The initial record uses legacy DTLS 1.0, the message itself DTLS 1.2.
        let header = take(&mut request, 13)?;
        if header[0] != HANDSHAKE
            || (header[1..3] != DTLS_12 && header[1..3] != [0xfe, 0xff])
            || header[3..5] != [0, 0]
            || u16be(&header[11..]) != request.len()
        {
            return Err(invalid());
        }
        let mut body = parse_handshake(request, CLIENT_HELLO)?;
        let fixed = take(&mut body, 35)?;
        if fixed[..2] != DTLS_12 || fixed[34] != 0 {
            return Err(invalid());
        }
        let size = usize::from(take(&mut body, 1)?[0]);
        let cookie = take(&mut body, size)?;
        if cookie.is_empty() {
            let mut verify = DTLS_12.to_vec();
            verify.push(self.cookie.len() as u8);
            verify.extend_from_slice(&self.cookie);
            return Ok(record(HANDSHAKE, 0, &handshake(HELLO_VERIFY, 0, &verify)));
        }
        if !bool::from(cookie.ct_eq(&self.cookie)) || header[1..3] != DTLS_12 {
            return Err(invalid());
        }
        if let Some(p) = &self.pending {
            return (p.hello_hash[..] == Sha256::digest(request)[..])
                .then(|| p.flight.clone())
                .ok_or_else(invalid);
        }
        let suites = u16be(take(&mut body, 2)?);
        if suites % 2 != 0
            || !take(&mut body, suites)?
                .chunks_exact(2)
                .any(|s| s == [0xc0, 0x2b])
            || take(&mut body, 2)? != [1, 0]
        {
            return Err(invalid());
        }
        let length = u16be(take(&mut body, 2)?);
        if length != body.len() {
            return Err(invalid());
        }
        require_extensions(body)?;
        let p = Pending::new(request, &fixed[2..34])?;
        let flight = p.flight.clone();
        self.pending = Some(p);
        Ok(flight)
    }

    pub(in super::super) fn finish(
        &self,
        mut request: &[u8],
    ) -> io::Result<(Vec<u8>, Zeroizing<[u8; 56]>)> {
        let pending = self.pending.as_ref().ok_or_else(invalid)?;
        let mut transcript = pending.transcript.clone();
        let key = next_handshake(&mut request, CLIENT_KEY_EXCHANGE, &mut transcript)?;
        if key.len() != 33 || key[0] != 32 {
            return Err(invalid());
        }
        let point: [u8; 32] = key[1..].try_into().unwrap();
        let shared = pending.secret.diffie_hellman(&PublicKey::from(point));
        if !shared.was_contributory() {
            return Err(invalid());
        }
        let hash = transcript.clone().finalize();
        let master = prf::<48>(shared.as_bytes(), b"extended master secret", &hash);
        let randoms = &pending.randoms;
        let keys = prf::<40>(
            &master[..],
            b"key expansion",
            &[&randoms[32..], &randoms[..32]].concat(),
        );
        let expected = prf::<12>(&master[..], b"client finished", &hash);
        let finished = open_finished(&keys[..16], &keys[32..36], request, &expected)?;
        transcript.update(&finished);
        let verify = prf::<12>(&master[..], b"server finished", &transcript.finalize());
        let mut reply = record(CHANGE_CIPHER_SPEC, 5, &[1]);
        reply.extend(seal_finished(
            &keys[16..32],
            &keys[36..40],
            &handshake(FINISHED, 5, &verify[..]),
        )?);
        let mut material = prf::<56>(&master[..], b"EXTRACTOR-dtls_srtp", randoms);
        // The media codec uses tx || rx keys followed by tx || rx salts.
        material[..32].rotate_left(16);
        material[32..].rotate_left(12);
        Ok((reply, material))
    }
}

impl Pending {
    fn new(hello: &[u8], client_random: &[u8]) -> io::Result<Self> {
        let mut randoms = [0; 64];
        randoms[..32].copy_from_slice(client_random);
        randoms[32..].copy_from_slice(&rand::random::<[u8; 32]>());
        let mut body = DTLS_12.to_vec();
        body.extend_from_slice(&randoms[32..]);
        body.extend_from_slice(&[0, 0xc0, 0x2b, 0]);
        let mut extensions = vec![0xff, 1, 0, 1, 0, 0, 11, 0, 2, 1, 0, 0, 14];
        put_vector(&mut extensions, USE_SRTP);
        extensions.extend_from_slice(&[0, 23, 0, 0]);
        put_vector(&mut body, &extensions);

        let rng = SystemRandom::new();
        let algorithm = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let signing = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).map_err(|_| invalid())?;
        let signing =
            EcdsaKeyPair::from_pkcs8(algorithm, signing.as_ref(), &rng).map_err(|_| invalid())?;
        let der = crate::outbound::warp::p256_certificate(&signing).map_err(io::Error::other)?;
        let mut chain = ((der.len() + 3) as u32).to_be_bytes()[1..].to_vec();
        chain.extend_from_slice(&(der.len() as u32).to_be_bytes()[1..]);
        chain.extend_from_slice(&der);

        let secret = StaticSecret::random_from_rng(rand::rngs::OsRng);
        let mut exchange = vec![3, 0, 29, 32];
        exchange.extend_from_slice(PublicKey::from(&secret).as_bytes());
        let signature = signing
            .sign(&rng, &[&randoms[..], &exchange].concat())
            .map_err(|_| invalid())?;
        exchange.extend_from_slice(&[4, 3]);
        put_vector(&mut exchange, signature.as_ref());

        let mut transcript = Sha256::new();
        transcript.update(hello);
        let mut flight = Vec::new();
        for (seq, kind, value) in [
            (1, SERVER_HELLO, &body[..]),
            (2, CERTIFICATE, &chain),
            (3, SERVER_KEY_EXCHANGE, &exchange),
            (4, SERVER_HELLO_DONE, &[]),
        ] {
            let message = handshake(kind, seq, value);
            transcript.update(&message);
            flight.extend(record(HANDSHAKE, u64::from(seq), &message));
        }
        Ok(Self {
            flight,
            randoms,
            hello_hash: Sha256::digest(hello).into(),
            secret,
            transcript,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtls_server_checks_cookie_signature_and_both_finished_messages() {
        let mut server = Acceptor::new();
        let random = rand::random();
        let challenge = server.hello(&initial(&random)).unwrap();
        let hello = Hello::retry(random, &challenge).unwrap();
        let mut wrong = hello.flight.clone();
        wrong[13 + 12 + 36] ^= 1;
        assert!(server.hello(&wrong).is_err());
        let reply = server.hello(&hello.flight).unwrap();
        assert_eq!(server.hello(&hello.flight).unwrap(), reply);
        let mut tampered = reply.clone();
        let index = tampered.len() - 26;
        tampered[index] ^= 1;
        assert!(hello.accept(&tampered).is_err());
        let finish = hello.accept(&reply).unwrap();
        let mut tampered = finish.flight.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(server.finish(&tampered).is_err());
        let (mut response, keys) = server.finish(&finish.flight).unwrap();
        finish.accept(&response).unwrap();
        *response.last_mut().unwrap() ^= 1;
        assert!(finish.accept(&response).is_err());
        assert_eq!(finish.material()[..16], keys[16..32]);
    }
}
