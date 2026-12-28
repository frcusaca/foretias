//! Regression tests: caller-controlled lengths must never panic or over-read.
//!
//! The PQC wrappers copy caller (often wire-derived) byte slices into the fixed
//! C buffers of `ForetiasSigVar` / `ForetiasPubKeyVar` / `ForetiasTbidV1Sig` /
//! `ForetiasKem*`. Before the fix, `buf[..input.len()].copy_from_slice(input)`
//! panicked for any input longer than the buffer, and the C layer trusted the
//! `len` field (TBID verify over-read its source buffer). Both layers now
//! validate independently (rust_instructions.md: "Validate lengths at both
//! layers"); these tests cover each layer on its own.
#![expect(
    unsafe_code,
    reason = "drives the raw C11 FFI with out-of-range length fields"
)]

use foretias_core::core::bindings::{
    foretias_tbid_v1_verify, ForetiasResult_FORETIAS_ERR_BAD_INPUT, ForetiasTbidV1PubKey,
    ForetiasTbidV1Sig, FORETIAS_DILITHIUM3_PUB_BYTES, FORETIAS_DILITHIUM3_SIG_BYTES,
    FORETIAS_KEM_MAX_CIPHERTEXT, FORETIAS_KEM_MAX_PUBKEY_BYTES, FORETIAS_KEM_MAX_SECRET_BYTES,
    FORETIAS_SIG_MAX_PUBKEY_BYTES, FORETIAS_SIG_MAX_SECRET_BYTES, FORETIAS_SIG_MAX_SIG_BYTES,
    FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES, FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES,
    FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES, FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES,
    FORETIAS_TBID_V1_PUB_BYTES, FORETIAS_TBID_V1_SIG_BYTES,
};
use foretias_core::core::identity::PrivKeyHandle;
use foretias_core::crypto_server::software::SoftwareCryptoServer;
use foretias_core::crypto_server::{
    kem_mlkem, signing_dilithium, signing_sphincs, signing_tbid, ForetiasCurve, VerifyOps,
};
use foretias_core::error::CryptoError;
use foretias_core::foretias::types::SignatureBytes;

const MSG: &[u8] = b"length-bounds regression";
const SIG_CAP: usize = FORETIAS_SIG_MAX_SIG_BYTES as usize;
const PUB_CAP: usize = FORETIAS_SIG_MAX_PUBKEY_BYTES as usize;
const SECRET_CAP: usize = FORETIAS_SIG_MAX_SECRET_BYTES as usize;

type KeypairFn = fn() -> Result<(SignatureBytes, SignatureBytes), CryptoError>;
type SignFn = fn(&SignatureBytes, &[u8]) -> Result<SignatureBytes, CryptoError>;
type VerifyFn = fn(&SignatureBytes, &[u8], &SignatureBytes) -> Result<bool, CryptoError>;

struct Suite {
    name: &'static str,
    keypair: KeypairFn,
    sign: SignFn,
    verify: VerifyFn,
    pub_bytes: usize,
    sig_bytes: usize,
}

fn suites() -> [Suite; 3] {
    [
        Suite {
            name: "SPHINCS+-SHA2-128s-simple",
            keypair: signing_sphincs::sphincs_keypair,
            sign: signing_sphincs::sphincs_sign,
            verify: signing_sphincs::sphincs_verify,
            pub_bytes: FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES as usize,
            sig_bytes: FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES as usize,
        },
        Suite {
            name: "SPHINCS+-SHA2-256f-simple",
            keypair: signing_sphincs::sphincs_sha2_256f_keypair,
            sign: signing_sphincs::sphincs_sha2_256f_sign,
            verify: signing_sphincs::sphincs_sha2_256f_verify,
            pub_bytes: FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES as usize,
            sig_bytes: FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES as usize,
        },
        Suite {
            name: "Dilithium3",
            keypair: signing_dilithium::dilithium3_keypair,
            sign: signing_dilithium::dilithium3_sign,
            verify: signing_dilithium::dilithium3_verify,
            pub_bytes: FORETIAS_DILITHIUM3_PUB_BYTES as usize,
            sig_bytes: FORETIAS_DILITHIUM3_SIG_BYTES as usize,
        },
    ]
}

fn resized(bytes: &SignatureBytes, len: usize) -> SignatureBytes {
    let mut v = bytes[..].to_vec();
    v.resize(len, 0xA5);
    SignatureBytes::from(v)
}

fn assert_bad_input(result: Result<bool, CryptoError>, what: &str) {
    assert!(
        matches!(result, Err(CryptoError::BadInput(_))),
        "{what}: expected Err(BadInput), got {result:?}"
    );
}

#[test]
fn pq_verify_accepts_exact_and_rejects_every_other_signature_length() {
    PrivKeyHandle::init();
    for s in suites() {
        let (public, secret) = (s.keypair)().expect("keypair");
        let sig = (s.sign)(&secret, MSG).expect("sign");
        assert_eq!(sig.len(), s.sig_bytes, "{}: signature size", s.name);
        assert_eq!(public.len(), s.pub_bytes, "{}: public key size", s.name);

        assert!(
            (s.verify)(&public, MSG, &sig).expect("exact-size verify"),
            "{}: exact-size valid signature must verify",
            s.name
        );
        let mut tampered = sig[..].to_vec();
        tampered[0] ^= 1;
        assert!(
            !(s.verify)(&public, MSG, &SignatureBytes::from(tampered)).expect("tampered verify"),
            "{}: exact-size tampered signature must be Ok(false)",
            s.name
        );

        for len in [
            0,
            s.sig_bytes - 1,
            s.sig_bytes + 1,
            SIG_CAP,
            SIG_CAP + 1,
            2 * SIG_CAP,
        ] {
            let probe = resized(&sig, len);
            assert_bad_input(
                (s.verify)(&public, MSG, &probe),
                &format!("{} verify with sig len {len}", s.name),
            );
        }
        for len in [0, s.pub_bytes - 1, s.pub_bytes + 1, PUB_CAP + 1] {
            let probe = resized(&public, len);
            assert_bad_input(
                (s.verify)(&probe, MSG, &sig),
                &format!("{} verify with pubkey len {len}", s.name),
            );
        }
    }
}

#[test]
fn pq_sign_rejects_malformed_secret_lengths() {
    PrivKeyHandle::init();
    for s in suites() {
        let (_public, secret) = (s.keypair)().expect("keypair");
        let exact = secret.len();
        // 0 and 23 previously underflowed `len - 24`; 39 left a negative
        // plaintext length; SECRET_CAP + 41 overran `encrypted_bytes`.
        for len in [0, 23, 24, 39, exact - 1, exact + 1, SECRET_CAP + 41] {
            let probe = resized(&secret, len);
            let result = (s.sign)(&probe, MSG);
            assert!(
                matches!(result, Err(CryptoError::BadInput(_))),
                "{} sign with secret len {len}: expected Err(BadInput), got {:?}",
                s.name,
                result.map(|sig| sig.len())
            );
        }
        assert!(
            (s.sign)(&secret, MSG).is_ok(),
            "{}: exact secret signs",
            s.name
        );
    }
}

#[test]
fn tbid_verify_accepts_exact_and_rejects_every_other_length() {
    PrivKeyHandle::init();
    let exact = FORETIAS_TBID_V1_SIG_BYTES as usize;
    let (public, secret) = signing_tbid::tbid_keypair().expect("tbid keypair");
    let sig = signing_tbid::tbid_sign(&secret, MSG).expect("tbid sign");
    assert_eq!(sig.len(), exact);

    assert!(signing_tbid::tbid_verify(&public, MSG, &sig).expect("exact verify"));
    let mut tampered = sig[..].to_vec();
    tampered[exact - 1] ^= 1;
    assert!(
        !signing_tbid::tbid_verify(&public, MSG, &SignatureBytes::from(tampered))
            .expect("tampered verify")
    );

    // exact + 1 is the case that panicked (index past the 49,920-byte array).
    for len in [0, 64, exact - 1, exact + 1, SIG_CAP + 1] {
        assert_bad_input(
            signing_tbid::tbid_verify(&public, MSG, &resized(&sig, len)),
            &format!("tbid verify with sig len {len}"),
        );
    }
    let pub_exact = FORETIAS_TBID_V1_PUB_BYTES as usize;
    for len in [0, pub_exact - 1, pub_exact + 1] {
        assert_bad_input(
            signing_tbid::tbid_verify(&resized(&public, len), MSG, &sig),
            &format!("tbid verify with pubkey len {len}"),
        );
    }
    for len in [0, 95, 97] {
        assert!(
            signing_tbid::tbid_from_bytes(&resized(&public, len)).is_err(),
            "tbid_from_bytes len {len}"
        );
        assert!(signing_tbid::tbid_ed25519_pub(&resized(&public, len)).is_err());
        assert!(signing_tbid::tbid_slh_dsa_pub(&resized(&public, len)).is_err());
    }
    for len in [0, 239, 241] {
        assert!(
            signing_tbid::tbid_sign(&resized(&secret, len), MSG).is_err(),
            "tbid_sign secret len {len}"
        );
    }
}

/// The C layer must reject a bad `len` on its own, even when the Rust wrapper
/// is bypassed. Before the fix, `len = exact + 1` read one byte past `bytes`,
/// and larger values copied past the stack `ForetiasSigVar` in C.
#[test]
fn tbid_c_verify_validates_len_field_independently() {
    PrivKeyHandle::init();
    let exact = FORETIAS_TBID_V1_SIG_BYTES as usize;
    let (public, secret) = signing_tbid::tbid_keypair().expect("tbid keypair");
    let sig = signing_tbid::tbid_sign(&secret, MSG).expect("tbid sign");

    // SAFETY: zeroing plain #[repr(C)] byte-array structs from bindings.
    let mut pk: ForetiasTbidV1PubKey = unsafe { std::mem::zeroed() };
    pk.ed25519_pub.bytes.copy_from_slice(&public[..32]);
    pk.slh_dsa_pub[..64].copy_from_slice(&public[32..96]);
    // SAFETY: as above.
    let mut sig_struct: ForetiasTbidV1Sig = unsafe { std::mem::zeroed() };
    sig_struct.bytes.copy_from_slice(&sig[..]);

    for len in [0, exact - 1, exact + 1, SIG_CAP + 65, usize::MAX] {
        sig_struct.len = len;
        // SAFETY: all pointers are valid for the call; `len` is deliberately
        // wrong to prove the C function checks it before using it.
        let rc = unsafe { foretias_tbid_v1_verify(&pk, MSG.as_ptr(), MSG.len(), &sig_struct) };
        assert_eq!(
            rc, ForetiasResult_FORETIAS_ERR_BAD_INPUT,
            "C tbid verify len {len}"
        );
    }
}

#[test]
fn mlkem_rejects_bad_key_and_ciphertext_lengths() {
    PrivKeyHandle::init();
    let (public, secret) = kem_mlkem::mlkem_768_keypair().expect("keypair");
    let (ct, ss) = kem_mlkem::mlkem_768_encapsulate(&public).expect("encapsulate");
    let ss2 = kem_mlkem::mlkem_768_decapsulate(&secret, &ct).expect("decapsulate");
    assert_eq!(ss[..], ss2[..]);

    let pk_exact = FORETIAS_KEM_MAX_PUBKEY_BYTES as usize;
    for len in [0, pk_exact - 1, pk_exact + 1, 2 * pk_exact] {
        assert!(
            matches!(
                kem_mlkem::mlkem_768_encapsulate(&resized(&public, len)),
                Err(CryptoError::BadInput(_))
            ),
            "encapsulate pk len {len}"
        );
    }
    let sk_exact = FORETIAS_KEM_MAX_SECRET_BYTES as usize;
    for len in [0, sk_exact - 1, sk_exact + 1] {
        assert!(
            matches!(
                kem_mlkem::mlkem_768_decapsulate(&resized(&secret, len), &ct),
                Err(CryptoError::BadInput(_))
            ),
            "decapsulate sk len {len}"
        );
    }
    let ct_exact = FORETIAS_KEM_MAX_CIPHERTEXT as usize;
    for len in [0, ct_exact - 1, ct_exact + 1] {
        assert!(
            matches!(
                kem_mlkem::mlkem_768_decapsulate(&secret, &resized(&ct, len)),
                Err(CryptoError::BadInput(_))
            ),
            "decapsulate ct len {len}"
        );
    }
}

/// `verify_with` is the entry point used by `tick::verify` (JSON-RPC `verify`)
/// and `verify_pair` (inbound chain verification); its algorithm id, key and
/// signature can all be peer-supplied.
#[test]
fn verify_with_never_panics_on_short_or_long_inputs() {
    let crypto = SoftwareCryptoServer::generate(ForetiasCurve::Ed25519).expect("crypto");
    let key = [7u8; 32];
    let sig = [9u8; 64];

    // Short Ed25519 inputs previously panicked at `pub_key[..32]` / `sig[..64]`.
    for (pk_len, sig_len) in [(32, 0), (32, 63), (0, 64), (31, 64), (0, 0)] {
        let result = crypto.verify_with(&key[..pk_len], "Ed25519", MSG, &sig[..sig_len]);
        assert!(
            result.is_err(),
            "Ed25519 pk {pk_len} sig {sig_len}: got {result:?}"
        );
    }

    let big = vec![0u8; SIG_CAP + 1];
    let big_pk = vec![0u8; PUB_CAP + 1];
    for alg in [
        "SPHINCS+-SHA2-128s-simple",
        "SPHINCS+-SHA2-256f-simple",
        "Dilithium3",
    ] {
        assert_bad_input(
            crypto.verify_with(&key, alg, MSG, &big),
            &format!("{alg} oversized signature"),
        );
        assert_bad_input(
            crypto.verify_with(&big_pk, alg, MSG, &sig),
            &format!("{alg} oversized public key"),
        );
        assert_bad_input(
            crypto.verify_with(&key, alg, MSG, &[]),
            &format!("{alg} empty signature"),
        );
    }
}
