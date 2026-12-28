//! Known-answer test for the Noise X25519 static key derived from an Ed25519 seed.
//!
//! The derivation is HKDF-SHA256 (RFC 5869) with
//!   salt = "Noise_XX_static_key_ed25519" (27 ASCII bytes),
//!   IKM  = the 32-byte Ed25519 seed, info = "" and L = 32,
//! and the output is used as the X25519 private scalar (clamped by X25519).
//! HMAC zero-pads short keys, so in libsodium terms the HKDF-Extract step is
//! `crypto_auth_hmacsha256` with the salt zero-padded to 32 bytes.
//!
//! Before the fix, `noise_xx.c` passed the 28-byte string literal as the
//! 32-byte HMAC key: libsodium read 4 bytes past it (undefined behaviour), so
//! the key depended on whatever the linker placed next in .rodata, and
//! differed between builds of the same source.
//!
//! The expected values were computed independently in Python (hmac/hashlib
//! plus an RFC 7748 X25519 ladder checked against the RFC 7748 §6.1 vector).

use foretias_core::core::identity::PrivKeyHandle;
use foretias_core::noise::NoiseSession;

const KAT: [([u8; 32], &str); 3] = [
    (
        [0xA1; 32],
        "7579926f299943c408a11ab67f1c1be415e28659c5b5fb20a9a441010434ec22",
    ),
    (
        [0xB2; 32],
        "de436d3dca1859f76319a83d5e14b226154be0b25e9a75d26e72098a2e492242",
    ),
    (
        [
            0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
            24, 25, 26, 27, 28, 29, 30, 31,
        ],
        "d81b8baa7e855f108186e65b0c98d2fed5368c20a30cfbb15567bf25a1af0979",
    ),
];

#[test]
fn raw_seed_static_key_matches_rfc5869_kat() {
    PrivKeyHandle::init();
    for (seed, expected) in KAT {
        for initiator in [true, false] {
            let session = if initiator {
                NoiseSession::new_initiator(&seed, None)
            } else {
                NoiseSession::new_responder(&seed, None)
            }
            .expect("session");
            assert_eq!(
                hex::encode(session.local_static_pub()),
                expected,
                "seed {:02x}.. initiator={initiator}",
                seed[0]
            );
        }
    }
}

#[test]
fn handle_static_key_matches_rfc5869_kat() {
    PrivKeyHandle::init();
    for (seed, expected) in KAT {
        let handle = PrivKeyHandle::from_seed(&seed).expect("handle");
        let session = NoiseSession::new_initiator_with_handle(&handle, None).expect("session");
        assert_eq!(
            hex::encode(session.local_static_pub()),
            expected,
            "seed {:02x}..",
            seed[0]
        );
    }
}
