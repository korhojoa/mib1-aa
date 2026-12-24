//! RFC 5288 AES-128-GCM record adapter. `RustCrypto` performs authenticated
//! encryption; rustls supplies sequence numbers and the TLS associated data.

use aes_gcm::{
    aead::{AeadInPlace, KeyInit},
    Aes128Gcm as Cipher,
};
use rustls::crypto::cipher::{
    self, AeadKey, InboundOpaqueMessage, InboundPlainMessage, KeyBlockShape, MessageDecrypter,
    MessageEncrypter, OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload,
    Tls12AeadAlgorithm,
};
use rustls::Error;

pub(super) struct Aes128Gcm;
struct Encrypt(Cipher, [u8; 12]);
struct Decrypt(Cipher, [u8; 4]);
impl Tls12AeadAlgorithm for Aes128Gcm {
    fn encrypter(&self, key: AeadKey, iv: &[u8], extra: &[u8]) -> Box<dyn MessageEncrypter> {
        let mut nonce = [0; 12];
        nonce[..4].copy_from_slice(iv);
        nonce[4..].copy_from_slice(extra);
        Box::new(Encrypt(
            Cipher::new_from_slice(key.as_ref()).expect("AES-128 key length"),
            nonce,
        ))
    }
    fn decrypter(&self, key: AeadKey, iv: &[u8]) -> Box<dyn MessageDecrypter> {
        Box::new(Decrypt(
            Cipher::new_from_slice(key.as_ref()).expect("AES-128 key length"),
            iv.try_into().expect("GCM fixed IV length"),
        ))
    }
    fn key_block_shape(&self) -> KeyBlockShape {
        KeyBlockShape {
            enc_key_len: 16,
            fixed_iv_len: 4,
            explicit_nonce_len: 8,
        }
    }
    fn extract_keys(
        &self,
        _key: AeadKey,
        _iv: &[u8],
        _explicit: &[u8],
    ) -> Result<rustls::ConnectionTrafficSecrets, cipher::UnsupportedOperationError> {
        // This receiver does not export traffic keys.
        Err(cipher::UnsupportedOperationError)
    }
}
impl MessageEncrypter for Encrypt {
    fn encrypt(
        &mut self,
        message: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, Error> {
        let mut payload =
            PrefixedPayload::with_capacity(self.encrypted_payload_len(message.payload.len()));
        let nonce = cipher::Nonce::new(&self.1.into(), seq).0;
        let aad = cipher::make_tls12_aad(seq, message.typ, message.version, message.payload.len());
        payload.extend_from_slice(&nonce[4..]);
        payload.extend_from_chunks(&message.payload);
        let tag = self
            .0
            .encrypt_in_place_detached((&nonce).into(), &aad, &mut payload.as_mut()[8..])
            .map_err(|_| Error::EncryptError)?;
        payload.extend_from_slice(&tag);
        Ok(OutboundOpaqueMessage::new(
            message.typ,
            message.version,
            payload,
        ))
    }
    fn encrypted_payload_len(&self, len: usize) -> usize {
        len + 24
    }
}
impl MessageDecrypter for Decrypt {
    fn decrypt<'a>(
        &mut self,
        mut message: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, Error> {
        let len = message.payload.len();
        if len < 24 {
            return Err(Error::DecryptError);
        }
        let mut nonce = [0; 12];
        nonce[..4].copy_from_slice(&self.1);
        nonce[4..].copy_from_slice(&message.payload[..8]);
        let aad = cipher::make_tls12_aad(seq, message.typ, message.version, len - 24);
        let (encrypted, tag) = message.payload[8..].split_at_mut(len - 24);
        self.0
            .decrypt_in_place_detached((&nonce).into(), &aad, encrypted, (&*tag).into())
            .map_err(|_| Error::DecryptError)?;
        message.payload.rotate_left(8);
        message.payload.truncate(len - 24);
        Ok(message.into_plain_message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aes_gcm_matches_the_nist_empty_message_vector() {
        let cipher = Cipher::new_from_slice(&[0; 16]).unwrap();
        let tag = cipher
            .encrypt_in_place_detached((&[0; 12]).into(), &[], &mut [])
            .unwrap();
        assert_eq!(
            tag.as_slice(),
            [
                0x58, 0xe2, 0xfc, 0xce, 0xfa, 0x7e, 0x30, 0x61, 0x36, 0x7f, 0x1d, 0x57, 0xa4, 0xe7,
                0x45, 0x5a
            ]
        );
    }
    #[test]
    fn tls_record_matches_independent_vector_and_refuses_tampering() {
        use rustls::{ContentType, ProtocolVersion};
        // Generated independently with Python cryptography 46.0.5 AESGCM:
        // zero key/nonce, sequence 7, type 23, version 0303, payload version-ok.
        let expected: Vec<u8> =
            "000000000000000075eda8bd09d9cdbf9c43a00478d421c2b0c5991ae00d5ae0f75f"
                .as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
        let mut iv = [0; 12];
        iv[11] = 7;
        let mut encrypt = Encrypt(Cipher::new_from_slice(&[0; 16]).unwrap(), iv);
        let message = OutboundPlainMessage {
            typ: ContentType::ApplicationData,
            version: ProtocolVersion::TLSv1_2,
            payload: b"version-ok".as_slice().into(),
        };
        assert_eq!(
            encrypt.encrypt(message, 7).unwrap().payload.as_ref(),
            expected
        );
        let mut decrypt = Decrypt(Cipher::new_from_slice(&[0; 16]).unwrap(), [0; 4]);
        let mut bytes = expected.clone();
        let message = InboundOpaqueMessage::new(
            ContentType::ApplicationData,
            ProtocolVersion::TLSv1_2,
            &mut bytes,
        );
        assert_eq!(decrypt.decrypt(message, 7).unwrap().payload, b"version-ok");
        for case in 0..5 {
            let mut bytes = expected.clone();
            let seq = if case == 0 { 8 } else { 7 };
            let typ = if case == 1 {
                ContentType::Handshake
            } else {
                ContentType::ApplicationData
            };
            let version = if case == 2 {
                ProtocolVersion::TLSv1_1
            } else {
                ProtocolVersion::TLSv1_2
            };
            if case == 3 {
                bytes[0] ^= 1;
            }
            if case == 4 {
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
            }
            assert!(decrypt
                .decrypt(InboundOpaqueMessage::new(typ, version, &mut bytes), seq)
                .is_err());
        }
        for len in 0..24 {
            let mut bytes = vec![0; len];
            assert!(decrypt
                .decrypt(
                    InboundOpaqueMessage::new(
                        ContentType::ApplicationData,
                        ProtocolVersion::TLSv1_2,
                        &mut bytes
                    ),
                    7
                )
                .is_err());
        }
    }
}
