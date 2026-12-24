//! The Android Auto head-unit TLS session (pure-Rust, rustls + `RustCrypto`).
//!
//! After the version exchange, the head unit and phone run a TLS 1.2 handshake
//! whose records are carried inside `SSL_HANDSHAKE` control messages rather than
//! over a socket. The head unit is the TLS client and presents the Android Auto
//! head-unit certificate (aasdk `Cryptor.cpp`).
//!
//! [`TlsSession`] drives that handshake over an in-memory ferry: feed it the
//! bytes received from the peer and it returns the bytes to send back. Once
//! [`TlsSession::is_handshake_complete`] is true, [`TlsSession::encrypt`] and
//! [`TlsSession::decrypt`] wrap and unwrap channel payloads.
//!
//! The engine is current rustls with the local pure-Rust provider described
//! in PROVIDER.md. It offers only the recorded TLS 1.2 RSA/AES-128-GCM suite. The
//! AA certificate is X.509 v1, which rustls rejects in its normal cert paths,
//! so the cert is supplied through a resolver (bypassing rustls parsing) and
//! peer certificates are accepted by custom verifiers -- the same workarounds
//! aa-proxy-rs uses.

mod provider;

use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::version::TLS12;
use rustls::{
    ClientConfig, ClientConnection, ConnectionCommon, DigitallySignedStruct, DistinguishedName,
    ServerConfig, ServerConnection, SignatureScheme,
};

/// The Android Auto head-unit leaf certificate (PEM): subject
/// `Android-Auto-Internal`, issued by the Google Automotive Link galroot. This
/// is the cert aa-proxy-rs presents and that this phone has accepted from DHU.
pub const AA_HU_CERT_PEM: &str = include_str!("aa_hu_cert.pem");

/// The Google Automotive Link root (galroot) that signed the leaf. The head
/// unit is the TLS client in Android Auto, so it must present its full chain
/// (leaf + galroot) for the phone to anchor the leaf to the root it trusts;
/// sending the leaf alone leaves the head unit unauthenticated.
pub const AA_GALROOT_CERT_PEM: &str = include_str!("aa_galroot_cert.pem");

/// The matching RSA private key (PEM), from the same source.
pub const AA_HU_KEY_PEM: &str = include_str!("aa_hu_key.pem");

/// A TLS session error (a rustls or certificate/key failure, as a message).
#[derive(Debug)]
pub struct TlsError(String);

impl fmt::Display for TlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tls: {}", self.0)
    }
}

impl std::error::Error for TlsError {}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(provider::provider())
}

fn certified_key() -> Result<Arc<CertifiedKey>, TlsError> {
    let cert = CertificateDer::from_pem_slice(AA_HU_CERT_PEM.as_bytes())
        .map_err(|e| TlsError(format!("certificate: {e}")))?;
    let galroot = CertificateDer::from_pem_slice(AA_GALROOT_CERT_PEM.as_bytes())
        .map_err(|e| TlsError(format!("galroot certificate: {e}")))?;
    let key = PrivateKeyDer::from_pem_slice(AA_HU_KEY_PEM.as_bytes())
        .map_err(|e| TlsError(format!("private key: {e}")))?;
    let signing_key = provider()
        .key_provider
        .load_private_key(key)
        .map_err(|e| TlsError(format!("load key: {e}")))?;
    // Present the full chain (leaf then galroot) so the phone can anchor the
    // head-unit leaf to the root it trusts.
    Ok(Arc::new(CertifiedKey::new(
        vec![cert, galroot],
        signing_key,
    )))
}

/// An in-memory ferry: the caller writes peer bytes into `incoming` (rustls
/// reads them via `read_tls`), and rustls writes generated records into
/// `outgoing` (the caller drains them to send).
struct MemBuf {
    incoming: Vec<u8>,
    incoming_pos: usize,
    outgoing: Vec<u8>,
}

impl MemBuf {
    fn new() -> Self {
        MemBuf {
            incoming: Vec::new(),
            incoming_pos: 0,
            outgoing: Vec::new(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        if self.incoming_pos > 0 {
            self.incoming.drain(..self.incoming_pos);
            self.incoming_pos = 0;
        }
        self.incoming.extend_from_slice(bytes);
    }

    fn take_outgoing(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.outgoing)
    }

    /// Peer bytes fed in but not yet read by rustls.
    fn pending(&self) -> usize {
        self.incoming.len() - self.incoming_pos
    }
}

impl Read for MemBuf {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let available = &self.incoming[self.incoming_pos..];
        if available.is_empty() {
            return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
        }
        let n = buf.len().min(available.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.incoming_pos += n;
        Ok(n)
    }
}

impl Write for MemBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.outgoing.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Accepts any server certificate: the phone presents an X.509 v1 cert that
/// would not pass normal validation, and the AA session is authenticated by
/// the handshake, not a PKI chain.
#[derive(Debug)]
struct AcceptAnyServerCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Accepts any client certificate (used by the in-process bench/test phone peer).
#[derive(Debug)]
struct AcceptAnyClientCert(Arc<CryptoProvider>);

impl ClientCertVerifier for AcceptAnyClientCert {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Supplies the embedded AA certificate without rustls validating its version.
#[derive(Debug)]
struct AaCertResolver(Arc<CertifiedKey>);

impl rustls::client::ResolvesClientCert for AaCertResolver {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }

    fn has_certs(&self) -> bool {
        true
    }
}

impl rustls::server::ResolvesServerCert for AaCertResolver {
    fn resolve(&self, _client_hello: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

enum Conn {
    Client(ClientConnection),
    Server(ServerConnection),
}

/// A head-unit-side (or, for a bench peer, phone-side) TLS session over a ferry.
pub struct TlsSession {
    conn: Conn,
    mem: MemBuf,
}

impl TlsSession {
    /// A head-unit TLS session: the TLS client, presenting the AA certificate.
    ///
    /// # Errors
    ///
    /// Returns [`TlsError`] if the certificate, key or TLS config cannot be built.
    pub fn new_client() -> Result<Self, TlsError> {
        let resolver = Arc::new(AaCertResolver(certified_key()?));
        let verifier = Arc::new(AcceptAnyServerCert(provider()));
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS12])
            .map_err(|e| TlsError(format!("client config: {e}")))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_cert_resolver(resolver);
        config.resumption = rustls::client::Resumption::disabled();
        let server_name = ServerName::try_from("android.auto")
            .map_err(|e| TlsError(format!("server name: {e}")))?;
        let conn = ClientConnection::new(Arc::new(config), server_name)
            .map_err(|e| TlsError(format!("client connection: {e}")))?;
        Ok(TlsSession {
            conn: Conn::Client(conn),
            mem: MemBuf::new(),
        })
    }

    /// A phone-side (TLS server) session, for an in-process bench or test peer.
    /// It presents the same embedded certificate and accepts any client cert.
    ///
    /// # Errors
    ///
    /// Returns [`TlsError`] if the certificate, key or TLS config cannot be built.
    pub fn new_server() -> Result<Self, TlsError> {
        let resolver = Arc::new(AaCertResolver(certified_key()?));
        let verifier = Arc::new(AcceptAnyClientCert(provider()));
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS12])
            .map_err(|e| TlsError(format!("server config: {e}")))?
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(resolver);
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        let conn = ServerConnection::new(Arc::new(config))
            .map_err(|e| TlsError(format!("server connection: {e}")))?;
        Ok(TlsSession {
            conn: Conn::Server(conn),
            mem: MemBuf::new(),
        })
    }

    /// Whether the handshake has finished and payloads may be encrypted.
    #[must_use]
    pub fn is_handshake_complete(&self) -> bool {
        let handshaking = match &self.conn {
            Conn::Client(c) => c.is_handshaking(),
            Conn::Server(c) => c.is_handshaking(),
        };
        !handshaking
    }

    /// The negotiated TLS version and cipher suite, for comparison with a
    /// working head unit (DHU uses TLS1.2 / ECDHE-RSA-AES128-GCM-SHA256).
    #[must_use]
    pub fn negotiated(&self) -> String {
        let (ver, suite) = match &self.conn {
            Conn::Client(c) => (c.protocol_version(), c.negotiated_cipher_suite()),
            Conn::Server(c) => (c.protocol_version(), c.negotiated_cipher_suite()),
        };
        format!("version={ver:?} cipher={suite:?}")
    }

    /// Advance the handshake: feed bytes received from the peer (empty on the
    /// first call) and return the bytes to send to the peer (may be empty).
    ///
    /// # Errors
    ///
    /// Returns [`TlsError`] if rustls rejects the peer's handshake records.
    pub fn pump_handshake(&mut self, incoming: &[u8]) -> Result<Vec<u8>, TlsError> {
        self.mem.feed(incoming);
        self.drive()?;
        Ok(self.mem.take_outgoing())
    }

    /// Encrypt a channel payload, returning the TLS records to send.
    ///
    /// # Errors
    ///
    /// Returns [`TlsError`] if the plaintext cannot be written to the session.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, TlsError> {
        let mem = &mut self.mem;
        let result = match &mut self.conn {
            Conn::Client(c) => write_common(c, plaintext, mem),
            Conn::Server(c) => write_common(c, plaintext, mem),
        };
        result.map_err(TlsError)?;
        Ok(self.mem.take_outgoing())
    }

    /// Decrypt received TLS records into channel payload bytes.
    ///
    /// Call this once per received frame, in wire order: the record sequence
    /// number is part of the AEAD nonce, so records decrypted out of order
    /// fail. All of `ciphertext` is consumed: rustls takes in at most about
    /// one record's worth per pass and stops reading while it holds
    /// undelivered plaintext, so the read/process/drain cycle repeats until
    /// the input is empty or a pass makes no progress (a trailing partial
    /// record, which then waits for its remaining bytes).
    ///
    /// # Errors
    ///
    /// Returns [`TlsError`] if the records are malformed or decryption fails.
    pub fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, TlsError> {
        self.mem.feed(ciphertext);
        let mut plaintext = Vec::new();
        loop {
            let before = (self.mem.pending(), plaintext.len());
            self.drive()?;
            let result = match &mut self.conn {
                Conn::Client(c) => read_plaintext(c, &mut plaintext),
                Conn::Server(c) => read_plaintext(c, &mut plaintext),
            };
            result.map_err(TlsError)?;
            let after = (self.mem.pending(), plaintext.len());
            if after.0 == 0 || after == before {
                return Ok(plaintext);
            }
        }
    }

    fn drive(&mut self) -> Result<(), TlsError> {
        let mem = &mut self.mem;
        let result = match &mut self.conn {
            Conn::Client(c) => drive_common(c, mem),
            Conn::Server(c) => drive_common(c, mem),
        };
        result.map_err(TlsError)
    }
}

fn drive_common<Data>(conn: &mut ConnectionCommon<Data>, mem: &mut MemBuf) -> Result<(), String> {
    loop {
        match conn.read_tls(mem) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    conn.process_new_packets().map_err(|e| e.to_string())?;
    while conn.wants_write() {
        conn.write_tls(&mut mem.outgoing)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_common<Data>(
    conn: &mut ConnectionCommon<Data>,
    plaintext: &[u8],
    mem: &mut MemBuf,
) -> Result<(), String> {
    conn.writer()
        .write_all(plaintext)
        .map_err(|e| e.to_string())?;
    while conn.wants_write() {
        conn.write_tls(&mut mem.outgoing)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_plaintext<Data>(
    conn: &mut ConnectionCommon<Data>,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    match conn.reader().read_to_end(out) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cert_and_key_load() {
        assert!(TlsSession::new_client().is_ok());
    }

    #[test]
    fn handshake_completes_and_app_data_round_trips() {
        let mut client = TlsSession::new_client().unwrap();
        let mut server = TlsSession::new_server().unwrap();

        let mut to_server = client.pump_handshake(&[]).unwrap();
        for _ in 0..16 {
            if client.is_handshake_complete() && server.is_handshake_complete() {
                break;
            }
            let to_client = server.pump_handshake(&to_server).unwrap();
            to_server = client.pump_handshake(&to_client).unwrap();
        }
        assert!(client.is_handshake_complete(), "client handshake stalled");
        assert!(server.is_handshake_complete(), "server handshake stalled");

        let records = client.encrypt(b"version-ok").unwrap();
        assert_eq!(server.decrypt(&records).unwrap(), b"version-ok");

        let back = server.encrypt(b"auth-complete").unwrap();
        assert_eq!(client.decrypt(&back).unwrap(), b"auth-complete");
    }
}
