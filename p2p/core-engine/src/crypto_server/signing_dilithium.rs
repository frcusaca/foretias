use crate::core::bindings::*;
use crate::error::{c_result_to_error, CryptoError};
use crate::foretias::types::SignatureBytes;

macro_rules! pq_signing_suite {
    (
        doc_prefix: $doc_prefix:expr,
        keypair_fn: $keypair_fn:ident,
        sign_fn: $sign_fn:ident,
        verify_fn: $verify_fn:ident,
        ffi_keypair: $ffi_kp:ident,
        ffi_sign: $ffi_sign:ident,
        ffi_verify: $ffi_verify:ident,
        pub_bytes: $pub_bytes:expr,
        secret_bytes: $secret_bytes:expr,
        sig_bytes: $sig_bytes:expr
    ) => {
        #[doc = concat!("Generate a ", $doc_prefix, " keypair.")]
        #[doc = "Returns (public_key, secret_key) as variable-length byte vectors."]
        #[doc = "Secret is encrypted at C11 layer; ciphertext + nonce is returned."]
        pub fn $keypair_fn() -> Result<(SignatureBytes, SignatureBytes), CryptoError> {
            let mut secret: ForetiasSecretKeyVar = unsafe { std::mem::zeroed() };
            secret.plaintext_len = FORETIAS_SIG_MAX_SECRET_BYTES as usize;
            let mut public: ForetiasPubKeyVar = unsafe { std::mem::zeroed() };
            public.len = FORETIAS_SIG_MAX_PUBKEY_BYTES as usize;
            let rc = unsafe { $ffi_kp(&mut secret, &mut public) };
            c_result_to_error(rc)?;
            let ct_len = secret.plaintext_len + 16;
            let mut secret_bytes = Vec::with_capacity(ct_len + 24);
            secret_bytes.extend_from_slice(&secret.encrypted_bytes[..ct_len]);
            secret_bytes.extend_from_slice(&secret.nonce);
            let public_bytes = public.bytes[..public.len].to_vec();
            Ok((public_bytes.into(), secret_bytes.into()))
        }

        #[doc = concat!("Sign a message with ", $doc_prefix, ". Returns the signature bytes.")]
        #[doc = "Secret is encrypted ciphertext + nonce (from keypair)."]
        #[doc = ""]
        #[doc = "# Errors"]
        #[doc = ""]
        #[doc = "`CryptoError::BadInput` if `secret_key` is not exactly"]
        #[doc = "ciphertext(secret + 16-byte MAC) || nonce(24) for this algorithm."]
        pub fn $sign_fn(
            secret_key: &SignatureBytes,
            msg: &[u8],
        ) -> Result<SignatureBytes, CryptoError> {
            // Layout from keypair: ciphertext (secret + 16-byte MAC) || nonce (24).
            const CT_LEN: usize = $secret_bytes as usize + 16;
            const _: () = assert!(CT_LEN <= FORETIAS_SIG_MAX_SECRET_BYTES as usize + 16);
            if secret_key.len() != CT_LEN + 24 {
                return Err(CryptoError::BadInput("secret key length mismatch"));
            }
            let (ciphertext, nonce) = secret_key[..].split_at(CT_LEN);
            let mut secret: ForetiasSecretKeyVar = unsafe { std::mem::zeroed() };
            secret.encrypted_bytes[..CT_LEN].copy_from_slice(ciphertext);
            secret.nonce.copy_from_slice(nonce);
            secret.plaintext_len = $secret_bytes as usize;
            let mut sig: ForetiasSigVar = unsafe { std::mem::zeroed() };
            sig.len = FORETIAS_SIG_MAX_SIG_BYTES as usize;
            let rc = unsafe { $ffi_sign(&secret, msg.as_ptr(), msg.len(), &mut sig) };
            c_result_to_error(rc)?;
            let sig_bytes = sig.bytes[..sig.len].to_vec();
            Ok(sig_bytes.into())
        }

        #[doc = concat!("Verify a ", $doc_prefix, " signature. Returns Ok(true) if valid, Ok(false) if invalid.")]
        #[doc = ""]
        #[doc = "# Errors"]
        #[doc = ""]
        #[doc = "`CryptoError::BadInput` if `public_key` or `sig` is not exactly this"]
        #[doc = "algorithm's size. Both are often peer-supplied, so they are checked"]
        #[doc = "before being copied into the fixed C buffers (and again in C)."]
        pub fn $verify_fn(
            public_key: &SignatureBytes,
            msg: &[u8],
            sig: &SignatureBytes,
        ) -> Result<bool, CryptoError> {
            const _: () = assert!($pub_bytes as usize <= FORETIAS_SIG_MAX_PUBKEY_BYTES as usize);
            const _: () = assert!($sig_bytes as usize <= FORETIAS_SIG_MAX_SIG_BYTES as usize);
            if public_key.len() != $pub_bytes as usize {
                return Err(CryptoError::BadInput("public key length mismatch"));
            }
            if sig.len() != $sig_bytes as usize {
                return Err(CryptoError::BadInput("signature length mismatch"));
            }
            let mut public_key_var: ForetiasPubKeyVar = unsafe { std::mem::zeroed() };
            public_key_var.bytes[..public_key.len()].copy_from_slice(public_key);
            public_key_var.len = public_key.len();
            let mut sig_var: ForetiasSigVar = unsafe { std::mem::zeroed() };
            sig_var.bytes[..sig.len()].copy_from_slice(sig);
            sig_var.len = sig.len();
            let rc = unsafe { $ffi_verify(&public_key_var, msg.as_ptr(), msg.len(), &sig_var) };
            if rc == 0 {
                Ok(true)
            } else if rc == -1 {
                Ok(false)
            } else {
                c_result_to_error(rc).map(|_| false)
            }
        }
    };
}

pq_signing_suite!(
    doc_prefix: "Dilithium3",
    keypair_fn: dilithium3_keypair,
    sign_fn: dilithium3_sign,
    verify_fn: dilithium3_verify,
    ffi_keypair: foretias_dilithium3_keypair,
    ffi_sign: foretias_dilithium3_sign,
    ffi_verify: foretias_dilithium3_verify,
    pub_bytes: FORETIAS_DILITHIUM3_PUB_BYTES,
    secret_bytes: FORETIAS_DILITHIUM3_SECRET_BYTES,
    sig_bytes: FORETIAS_DILITHIUM3_SIG_BYTES
);
