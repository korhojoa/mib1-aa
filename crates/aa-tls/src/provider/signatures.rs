//! RSA signing and public verification only. There is no RSA decryption or
//! RSA key exchange. See the documented audit exception for the private key.

use rsa::signature::{RandomizedSigner, SignatureEncoding, Verifier};
use rsa::{
    pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey},
    pkcs8::DecodePrivateKey,
    RsaPrivateKey, RsaPublicKey,
};
use rustls::{
    crypto::{KeyProvider, WebPkiSupportedAlgorithms},
    pki_types::{
        alg_id, AlgorithmIdentifier, InvalidSignature, PrivateKeyDer,
        SignatureVerificationAlgorithm,
    },
    sign::{Signer, SigningKey},
    Error, SignatureAlgorithm, SignatureScheme,
};
use sha2::{Sha256, Sha384, Sha512};
use std::sync::Arc;

// These are the RSA choices of the previous provider, in its signing preference
// order. The TLS session still admits TLS 1.2 only.
pub(super) const SCHEMES: &[SignatureScheme] = &[
    SignatureScheme::RSA_PSS_SHA512,
    SignatureScheme::RSA_PSS_SHA384,
    SignatureScheme::RSA_PSS_SHA256,
    SignatureScheme::RSA_PKCS1_SHA512,
    SignatureScheme::RSA_PKCS1_SHA384,
    SignatureScheme::RSA_PKCS1_SHA256,
];
#[derive(Debug)]
pub(super) struct RsaKeys;
impl KeyProvider for RsaKeys {
    fn load_private_key(&self, der: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        let key = match der {
            PrivateKeyDer::Pkcs1(key) => RsaPrivateKey::from_pkcs1_der(key.secret_pkcs1_der()),
            PrivateKeyDer::Pkcs8(key) => RsaPrivateKey::from_pkcs8_der(key.secret_pkcs8_der())
                .map_err(|_| rsa::pkcs1::Error::Crypto),
            _ => return Err(Error::General("only RSA signing keys are supported".into())),
        }
        .map_err(|_| Error::General("invalid RSA signing key".into()))?;
        key.validate()
            .map_err(|_| Error::General("invalid RSA private components".into()))?;
        Ok(Arc::new(RsaKey(Arc::new(key))))
    }
}
#[derive(Debug)]
struct RsaKey(Arc<RsaPrivateKey>);
impl SigningKey for RsaKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        SCHEMES
            .iter()
            .find(|scheme| offered.contains(scheme))
            .map(|&scheme| {
                Box::new(RsaSigner {
                    key: self.0.clone(),
                    scheme,
                }) as Box<dyn Signer>
            })
    }
    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::RSA
    }
}
#[derive(Debug)]
struct RsaSigner {
    key: Arc<RsaPrivateKey>,
    scheme: SignatureScheme,
}
impl Signer for RsaSigner {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        macro_rules! sign {
            ($padding:ident, $hash:ty) => {
                rsa::$padding::SigningKey::<$hash>::new((*self.key).clone())
                    .try_sign_with_rng(&mut rand_core::OsRng, message)
                    .map(|sig| sig.to_vec())
                    .map_err(|_| Error::General("RSA signing failed".into()))
            };
        }
        match self.scheme {
            SignatureScheme::RSA_PSS_SHA256 => sign!(pss, Sha256),
            SignatureScheme::RSA_PSS_SHA384 => sign!(pss, Sha384),
            SignatureScheme::RSA_PSS_SHA512 => sign!(pss, Sha512),
            SignatureScheme::RSA_PKCS1_SHA256 => sign!(pkcs1v15, Sha256),
            SignatureScheme::RSA_PKCS1_SHA384 => sign!(pkcs1v15, Sha384),
            SignatureScheme::RSA_PKCS1_SHA512 => sign!(pkcs1v15, Sha512),
            _ => Err(Error::General("unsupported RSA signature scheme".into())),
        }
    }
    fn scheme(&self) -> SignatureScheme {
        self.scheme
    }
}
#[derive(Debug)]
struct RsaVerify(SignatureScheme);
impl SignatureVerificationAlgorithm for RsaVerify {
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::RSA_ENCRYPTION
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        match self.0 {
            SignatureScheme::RSA_PSS_SHA256 => alg_id::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384 => alg_id::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512 => alg_id::RSA_PSS_SHA512,
            SignatureScheme::RSA_PKCS1_SHA384 => alg_id::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512 => alg_id::RSA_PKCS1_SHA512,
            _ => alg_id::RSA_PKCS1_SHA256,
        }
    }
    fn verify_signature(
        &self,
        public: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        let key = RsaPublicKey::from_pkcs1_der(public).map_err(|_| InvalidSignature)?;
        macro_rules! verify {
            ($padding:ident, $hash:ty) => {
                rsa::$padding::VerifyingKey::<$hash>::new(key)
                    .verify(
                        message,
                        &rsa::$padding::Signature::try_from(signature)
                            .map_err(|_| InvalidSignature)?,
                    )
                    .map_err(|_| InvalidSignature)
            };
        }
        match self.0 {
            SignatureScheme::RSA_PSS_SHA256 => verify!(pss, Sha256),
            SignatureScheme::RSA_PSS_SHA384 => verify!(pss, Sha384),
            SignatureScheme::RSA_PSS_SHA512 => verify!(pss, Sha512),
            SignatureScheme::RSA_PKCS1_SHA256 => verify!(pkcs1v15, Sha256),
            SignatureScheme::RSA_PKCS1_SHA384 => verify!(pkcs1v15, Sha384),
            SignatureScheme::RSA_PKCS1_SHA512 => verify!(pkcs1v15, Sha512),
            _ => Err(InvalidSignature),
        }
    }
}
static PSS256: RsaVerify = RsaVerify(SignatureScheme::RSA_PSS_SHA256);
static PSS384: RsaVerify = RsaVerify(SignatureScheme::RSA_PSS_SHA384);
static PSS512: RsaVerify = RsaVerify(SignatureScheme::RSA_PSS_SHA512);
static PKCS256: RsaVerify = RsaVerify(SignatureScheme::RSA_PKCS1_SHA256);
static PKCS384: RsaVerify = RsaVerify(SignatureScheme::RSA_PKCS1_SHA384);
static PKCS512: RsaVerify = RsaVerify(SignatureScheme::RSA_PKCS1_SHA512);
pub(super) static ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[&PSS256, &PSS384, &PSS512, &PKCS256, &PKCS384, &PKCS512],
    mapping: &[
        (SignatureScheme::RSA_PSS_SHA512, &[&PSS512]),
        (SignatureScheme::RSA_PSS_SHA384, &[&PSS384]),
        (SignatureScheme::RSA_PSS_SHA256, &[&PSS256]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[&PKCS512]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[&PKCS384]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[&PKCS256]),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1::EncodeRsaPublicKey;
    use rustls::pki_types::pem::PemObject;
    #[test]
    fn every_advertised_signature_verifies_and_refuses_changed_input() {
        let der = PrivateKeyDer::from_pem_slice(crate::AA_HU_KEY_PEM.as_bytes()).unwrap();
        let raw = match &der {
            PrivateKeyDer::Pkcs1(key) => {
                RsaPrivateKey::from_pkcs1_der(key.secret_pkcs1_der()).unwrap()
            }
            PrivateKeyDer::Pkcs8(key) => {
                RsaPrivateKey::from_pkcs8_der(key.secret_pkcs8_der()).unwrap()
            }
            _ => panic!("RSA test key expected"),
        };
        let signing = RsaKeys.load_private_key(der).unwrap();
        let public = raw.to_public_key().to_pkcs1_der().unwrap();
        for &(scheme, algorithms) in ALGORITHMS.mapping {
            let signer = signing.choose_scheme(&[scheme]).unwrap();
            let signature = signer.sign(b"handshake transcript").unwrap();
            let algorithm = algorithms[0];
            assert!(algorithm
                .verify_signature(public.as_bytes(), b"handshake transcript", &signature)
                .is_ok());
            assert!(algorithm
                .verify_signature(public.as_bytes(), b"changed transcript", &signature)
                .is_err());
            assert!(algorithm
                .verify_signature(&[], b"handshake transcript", &signature)
                .is_err());
        }
        assert!(signing.choose_scheme(&[SignatureScheme::ED25519]).is_none());
    }
}
