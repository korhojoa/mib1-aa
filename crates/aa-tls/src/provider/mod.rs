//! Narrow TLS 1.2 adapter over `RustCrypto` primitives. Protocol processing and
//! certificate parsing remain in the current rustls release. See PROVIDER.md.

mod records;
mod signatures;

use hmac::Mac;
use p256::elliptic_curve::{rand_core as curve_rand, Generate};
use rand_core::RngCore;
use rustls::crypto::{self, hash, hmac as tls_hmac, ActiveKeyExchange, SharedSecret};
use rustls::{CipherSuite, Error, NamedGroup, SupportedCipherSuite};
use sha2::{Digest, Sha256};

pub(super) fn provider() -> crypto::CryptoProvider {
    crypto::CryptoProvider {
        cipher_suites: vec![SupportedCipherSuite::Tls12(&rustls::Tls12CipherSuite {
            common: crypto::CipherSuiteCommon {
                suite: CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
                hash_provider: &Sha256Hash,
                confidentiality_limit: 1 << 24,
            },
            kx: crypto::KeyExchangeAlgorithm::ECDHE,
            sign: signatures::SCHEMES,
            aead_alg: &records::Aes128Gcm,
            prf_provider: &crypto::tls12::PrfUsingHmac(&Sha256Hmac),
        })],
        kx_groups: vec![&X25519, &P256, &P384],
        signature_verification_algorithms: signatures::ALGORITHMS,
        secure_random: &SystemRandom,
        key_provider: &signatures::RsaKeys,
    }
}

#[derive(Debug)]
struct SystemRandom;
impl crypto::SecureRandom for SystemRandom {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), crypto::GetRandomFailed> {
        rand_core::OsRng
            .try_fill_bytes(bytes)
            .map_err(|_| crypto::GetRandomFailed)
    }
}

struct Sha256Hash;
impl hash::Hash for Sha256Hash {
    fn start(&self) -> Box<dyn hash::Context> {
        Box::new(Sha256Context(Sha256::new()))
    }
    fn hash(&self, data: &[u8]) -> hash::Output {
        hash::Output::new(&Sha256::digest(data))
    }
    fn output_len(&self) -> usize {
        32
    }
    fn algorithm(&self) -> hash::HashAlgorithm {
        hash::HashAlgorithm::SHA256
    }
}
struct Sha256Context(Sha256);
impl hash::Context for Sha256Context {
    fn fork_finish(&self) -> hash::Output {
        hash::Output::new(&self.0.clone().finalize())
    }
    fn fork(&self) -> Box<dyn hash::Context> {
        Box::new(Self(self.0.clone()))
    }
    fn finish(self: Box<Self>) -> hash::Output {
        hash::Output::new(&self.0.finalize())
    }
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}
struct Sha256Hmac;
struct HmacKey(hmac::Hmac<Sha256>);
impl tls_hmac::Hmac for Sha256Hmac {
    fn with_key(&self, key: &[u8]) -> Box<dyn tls_hmac::Key> {
        // HMAC accepts every key length.
        Box::new(HmacKey(
            hmac::Hmac::<Sha256>::new_from_slice(key).expect("HMAC key length"),
        ))
    }
    fn hash_output_len(&self) -> usize {
        32
    }
}
impl tls_hmac::Key for HmacKey {
    fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> tls_hmac::Tag {
        let mut mac = self.0.clone();
        mac.update(first);
        for part in middle {
            mac.update(part);
        }
        mac.update(last);
        tls_hmac::Tag::new(&mac.finalize().into_bytes())
    }
    fn tag_len(&self) -> usize {
        32
    }
}

fn invalid_share() -> Error {
    rustls::PeerMisbehaved::InvalidKeyShare.into()
}

// RSA and X25519 keep rand_core 0.6. The curves use 0.10, forwarding all
// entropy to the same existing source and preserving failure propagation.
struct CurveRandom<R>(R);
impl<R: rand_core::RngCore> curve_rand::TryRng for CurveRandom<R> {
    type Error = rand_core::Error;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = [0; 4];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = [0; 8];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }
    fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.0.try_fill_bytes(bytes)
    }
}
impl<R: rand_core::RngCore + rand_core::CryptoRng> curve_rand::TryCryptoRng for CurveRandom<R> {}
#[derive(Debug)]
struct X25519;
struct X25519Exchange {
    secret: x25519_dalek::EphemeralSecret,
    public: x25519_dalek::PublicKey,
}
impl crypto::SupportedKxGroup for X25519 {
    fn name(&self) -> NamedGroup {
        NamedGroup::X25519
    }
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let secret = x25519_dalek::EphemeralSecret::random_from_rng(rand_core::OsRng);
        let public = x25519_dalek::PublicKey::from(&secret);
        Ok(Box::new(X25519Exchange { secret, public }))
    }
}
impl ActiveKeyExchange for X25519Exchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        let bytes: [u8; 32] = peer.try_into().map_err(|_| invalid_share())?;
        let secret = self.secret.diffie_hellman(&bytes.into());
        if !secret.was_contributory() {
            return Err(invalid_share());
        }
        Ok(secret.as_bytes().as_slice().into())
    }
    fn pub_key(&self) -> &[u8] {
        self.public.as_bytes()
    }
    fn group(&self) -> NamedGroup {
        NamedGroup::X25519
    }
}

macro_rules! curve {
    ($group:ident, $exchange:ident, $lib:ident, $name:ident) => {
        #[derive(Debug)]
        struct $group;
        struct $exchange {
            secret: $lib::ecdh::EphemeralSecret,
            public: Box<[u8]>,
        }
        impl $group {
            fn start_with_rng(
                rng: &mut impl curve_rand::TryCryptoRng,
            ) -> Result<Box<dyn ActiveKeyExchange>, Error> {
                let secret = $lib::ecdh::EphemeralSecret::try_generate_from_rng(rng)
                    .map_err(|_| Error::FailedToGetRandomBytes)?;
                let public = $lib::PublicKey::from(&secret).to_sec1_bytes();
                Ok(Box::new($exchange { secret, public }))
            }
        }
        impl crypto::SupportedKxGroup for $group {
            fn name(&self) -> NamedGroup {
                NamedGroup::$name
            }
            fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
                Self::start_with_rng(&mut CurveRandom(rand_core::OsRng))
            }
        }
        impl ActiveKeyExchange for $exchange {
            fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
                let public = $lib::PublicKey::from_sec1_bytes(peer).map_err(|_| invalid_share())?;
                Ok(self
                    .secret
                    .diffie_hellman(&public)
                    .raw_secret_bytes()
                    .as_slice()
                    .into())
            }
            fn pub_key(&self) -> &[u8] {
                &self.public
            }
            fn group(&self) -> NamedGroup {
                NamedGroup::$name
            }
        }
    };
}
curve!(P256, P256Exchange, p256, secp256r1);
curve!(P384, P384Exchange, p384, secp384r1);

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::crypto::{hash::Hash, hmac::Hmac};
    use std::sync::Arc;

    struct FixedRandom;
    impl rand_core::RngCore for FixedRandom {
        fn next_u32(&mut self) -> u32 {
            panic!("curve adapter must use fallible entropy");
        }
        fn next_u64(&mut self) -> u64 {
            panic!("curve adapter must use fallible entropy");
        }
        fn fill_bytes(&mut self, _: &mut [u8]) {
            panic!("curve adapter must use fallible entropy");
        }
        fn try_fill_bytes(&mut self, bytes: &mut [u8]) -> Result<(), rand_core::Error> {
            bytes.fill(1);
            Ok(())
        }
    }
    impl rand_core::CryptoRng for FixedRandom {}

    struct FailedRandom;
    impl rand_core::RngCore for FailedRandom {
        fn next_u32(&mut self) -> u32 {
            panic!("curve adapter must use fallible entropy");
        }
        fn next_u64(&mut self) -> u64 {
            panic!("curve adapter must use fallible entropy");
        }
        fn fill_bytes(&mut self, _: &mut [u8]) {
            panic!("curve adapter must use fallible entropy");
        }
        fn try_fill_bytes(&mut self, _: &mut [u8]) -> Result<(), rand_core::Error> {
            Err(core::num::NonZeroU32::new(rand_core::Error::CUSTOM_START)
                .unwrap()
                .into())
        }
    }
    impl rand_core::CryptoRng for FailedRandom {}

    fn unhex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn curve_random_generations_forward_bytes_and_fail_closed() {
        use curve_rand::TryRng;
        let mut rng = CurveRandom(FixedRandom);
        assert_eq!(rng.try_next_u32().unwrap(), 0x0101_0101);
        assert_eq!(rng.try_next_u64().unwrap(), 0x0101_0101_0101_0101);
        let mut bytes = [0; 13];
        rng.try_fill_bytes(&mut bytes).unwrap();
        assert_eq!(bytes, [1; 13]);
        let mut rng = CurveRandom(FailedRandom);
        assert!(rng.try_next_u32().is_err());
        assert!(rng.try_next_u64().is_err());
        assert!(rng.try_fill_bytes(&mut bytes).is_err());
        assert!(matches!(
            P256::start_with_rng(&mut rng),
            Err(Error::FailedToGetRandomBytes)
        ));
        assert!(matches!(
            P384::start_with_rng(&mut rng),
            Err(Error::FailedToGetRandomBytes)
        ));
    }

    #[test]
    fn curve_exchange_matches_independent_vectors_across_random_generations() {
        // Python cryptography/OpenSSL reference: derive_private_key from
        // scalars 0x01 repeated and 0x02 repeated, encode X962 uncompressed,
        // then exchange(ec.ECDH(), peer). Repeated bytes do not depend on
        // the scalar sampler's byte order.
        let cases = [
            (
                P256::start_with_rng(&mut CurveRandom(FixedRandom)).unwrap(),
                "046ff03b949241ce1dadd43519e6960e0a85b41a69a05c328103aa2bce1594ca163c4f753a55bf01dc53f6c0b0c7eee78b40c6ff7d25a96e2282b989cef71c144a",
                "04550f471003f3df97c3df506ac797f6721fb1a1fb7b8f6f83d224498a65c88e24136093d7012e509a73715cbd0b00a3cc0ff4b5c01b3ffa196ab1fb327036b8e6",
                "eb459a6b30d70eb4c0ddcd34ea96ed59e8f8d1843c22dd895ab603aa13d9a81d",
            ),
            (
                P384::start_with_rng(&mut CurveRandom(FixedRandom)).unwrap(),
                "0443e3af2a0db9086750976877650f426d2157a45e10de646ff857198b226df0d4b2243408e03ba711d9c34c51cb344413dd12e3cea20d5112f06b0831d2ea139ba34061f8310e9744fd18d915ef34f6f2c670e34c63eeb80bcc613ecb91f2c196",
                "04316140c268c8841cddd1dcbb51a11d516d285cdda6979f1db9230b9a9436f07ea3bacb8f4200e382634338484d19cdf494a1a457df42b3e7e22a255300495305b5d6f0208f2aada1741af1a9baaa73c39db971ef06d180d9524e1a2a4d33dfa0",
                "49ca5424673f106fc1968da5deb509bb51af15f9a4ffda8f0a41dd2528a086e7a9f0f24b9b2ac7f90577c5363ce9a445",
            ),
        ];
        for (exchange, public, peer, shared) in cases {
            assert_eq!(exchange.pub_key(), unhex(public));
            assert_eq!(
                exchange.complete(&unhex(peer)).unwrap().secret_bytes(),
                unhex(shared)
            );
        }
    }

    #[test]
    fn primitive_known_answers_and_hash_forks() {
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(Sha256Hash.hash(b"abc").as_ref(), expected);
        let mut context = Sha256Hash.start();
        context.update(b"a");
        let mut fork = context.fork();
        fork.update(b"bc");
        assert_eq!(fork.finish().as_ref(), expected);
        assert_eq!(
            context.fork_finish().as_ref(),
            Sha256Hash.hash(b"a").as_ref()
        );
        let mac = Sha256Hmac.with_key(&[0x0b; 20]);
        let expected = [
            0xb0, 0x34, 0x4c, 0x61, 0xd8, 0xdb, 0x38, 0x53, 0x5c, 0xa8, 0xaf, 0xce, 0xaf, 0x0b,
            0xf1, 0x2b, 0x88, 0x1d, 0xc2, 0x00, 0xc9, 0x83, 0x3d, 0xa7, 0x26, 0xe9, 0x37, 0x6c,
            0x2e, 0x32, 0xcf, 0xf7,
        ];
        assert_eq!(mac.sign_concat(b"Hi", &[b" "], b"There").as_ref(), expected);
    }
    #[test]
    fn supported_groups_agree_and_refuse_invalid_shares() {
        for group in provider().kx_groups {
            let a = group.start().unwrap();
            let b = group.start().unwrap();
            let ap = a.pub_key().to_vec();
            let bp = b.pub_key().to_vec();
            assert_eq!(
                a.complete(&bp).unwrap().secret_bytes(),
                b.complete(&ap).unwrap().secret_bytes()
            );
            assert!(group.start().unwrap().complete(&[]).is_err());
            assert!(group.start().unwrap().complete(&[0; 32]).is_err());
        }
    }
    #[test]
    fn provider_offers_only_the_recorded_tls12_suite() {
        let provider = Arc::new(provider());
        assert_eq!(provider.cipher_suites.len(), 1);
        assert_eq!(
            provider.cipher_suites[0].suite(),
            CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
        );
        assert!(rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .is_err());
    }
}
