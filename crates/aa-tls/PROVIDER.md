# TLS provider

The AA session selects TLS 1.2 in `TlsSession::new_client` and `new_server`.
`AA_PROTOCOL_NOTES.md`, Opening handshake, records the negotiated
`TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256` suite. The local provider offers only
this suite. It uses AES-128-GCM for records and SHA-256 for the transcript and
TLS pseudorandom function.

The provider retains the previous RSA signature choices and their preference:
RSA-PSS with SHA-512, SHA-384 or SHA-256, then RSA-PKCS1 with SHA-512, SHA-384 or
SHA-256. These are configured capabilities, not a claim that all six were
observed with a phone. It retains X25519, secp256r1 and secp384r1 key exchange.
It rejects malformed public shares and non-contributory X25519 shares.
It does not offer TLS 1.3, ECDSA suites, RSA key exchange or RSA decryption.

P-256 and P-384 use the published 0.14 series and repaired crypto-bigint
arithmetic. They use rand_core 0.10 through a fallible adapter to the
existing rand_core 0.6 system source. RSA and X25519 retain their 0.6
random interface. Entropy errors refuse curve generation. Neither random
interface uses a deterministic source outside tests.

RustCrypto crates supply the primitives. The adapter implements the rustls
public provider traits. There is no ring, aws-lc, C provider, second certificate
verifier version or local certificate parser. Current rustls retains its own
certificate parsing and verification implementation. The existing AA custom
certificate and handshake-signature acceptance policy is unchanged: the AA
version-one certificate is supplied by a resolver, and peer certificate and
signature callbacks accept it without PKI validation. This change does not add
peer authentication or qualify that policy for general TLS use.

The private RSA key signs TLS handshake messages only. Public RSA keys can
verify signatures. No private-key decrypt operation is present. The single
exception in `.cargo/audit.toml`, RUSTSEC-2023-0071, remains a security risk:
there is no patched RSA release. Signing-only use is not a constant-time claim
or a statement that timing attacks are impossible. No other advisory is ignored.

Tests cover SHA-256 and HMAC known answers, the NIST empty AES-GCM vector,
an independently generated TLS record, changed record metadata and tags,
invalid key shares, all configured RSA signature choices and changed messages,
P-256 and P-384 public keys and shared secrets from an independent
implementation, both random interfaces and entropy failure, and a TLS
handshake with application data in both directions. The native bench
handshake uses the receiver's existing `--selftest`; it is separate from a real
phone session and first-generation unit qualification.
