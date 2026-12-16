#include "platform.h"
#include "foretias_core.h"
#include <oqs/oqs.h>

#ifdef OQS_ENABLE_SIG_sphincs_sha2_128s_simple

_Static_assert(FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES == OQS_SIG_sphincs_sha2_128s_simple_length_public_key,
               "FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES must match liboqs");
_Static_assert(FORETIAS_SPHINCS_SHA2_128S_SECRET_BYTES == OQS_SIG_sphincs_sha2_128s_simple_length_secret_key,
               "FORETIAS_SPHINCS_SHA2_128S_SECRET_BYTES must match liboqs");
_Static_assert(FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES == OQS_SIG_sphincs_sha2_128s_simple_length_signature,
               "FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES must match liboqs");
_Static_assert(FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES <= FORETIAS_SIG_MAX_PUBKEY_BYTES, "pubkey fits buffer");
_Static_assert(FORETIAS_SPHINCS_SHA2_128S_SECRET_BYTES <= FORETIAS_SIG_MAX_SECRET_BYTES, "secret fits buffer");
_Static_assert(FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES <= FORETIAS_SIG_MAX_SIG_BYTES, "signature fits buffer");

ForetiasResult foretias_sphincs_sha2_128s_keypair(ForetiasSecretKeyVar* secret_out, ForetiasPubKeyVar* public_out) {
    if (secret_out == NULL || public_out == NULL) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (secret_out->plaintext_len < OQS_SIG_sphincs_sha2_128s_simple_length_secret_key ||
        public_out->len < OQS_SIG_sphincs_sha2_128s_simple_length_public_key) {
        return FORETIAS_ERR_BAD_INPUT;
    }

    uint8_t plaintext_sk[OQS_SIG_sphincs_sha2_128s_simple_length_secret_key];
    uint8_t plaintext_pk[OQS_SIG_sphincs_sha2_128s_simple_length_public_key];
    OQS_STATUS st = OQS_SIG_sphincs_sha2_128s_simple_keypair(plaintext_pk, plaintext_sk);
    if (st != OQS_SUCCESS) {
        sodium_memzero(plaintext_sk, sizeof(plaintext_sk));
        return FORETIAS_ERR_INTERNAL;
    }

    ForetiasResult rc = foretias_privkey_encrypt(plaintext_sk, OQS_SIG_sphincs_sha2_128s_simple_length_secret_key,
                                                 secret_out->encrypted_bytes, secret_out->nonce);
    sodium_memzero(plaintext_sk, sizeof(plaintext_sk));
    if (rc != FORETIAS_OK) {
        return rc;
    }
    secret_out->plaintext_len = OQS_SIG_sphincs_sha2_128s_simple_length_secret_key;

    memcpy(public_out->bytes, plaintext_pk, OQS_SIG_sphincs_sha2_128s_simple_length_public_key);
    public_out->len = OQS_SIG_sphincs_sha2_128s_simple_length_public_key;

    return FORETIAS_OK;
}

ForetiasResult foretias_sphincs_sha2_128s_sign(const ForetiasSecretKeyVar* secret, const uint8_t* msg, size_t msg_len, ForetiasSigVar* sig_out) {
    if (secret == NULL || msg == NULL || sig_out == NULL) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (sig_out->len > FORETIAS_SIG_MAX_SIG_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (sig_out->len < OQS_SIG_sphincs_sha2_128s_simple_length_signature) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    /* plaintext_len is caller-controlled and sizes the decrypt into a fixed
     * stack buffer: anything but the exact secret size is rejected. */
    if (secret->plaintext_len != FORETIAS_SPHINCS_SHA2_128S_SECRET_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }

    uint8_t plaintext_sk[OQS_SIG_sphincs_sha2_128s_simple_length_secret_key];
    ForetiasResult rc = foretias_privkey_decrypt(secret->encrypted_bytes, secret->plaintext_len + 16,
                                                 secret->nonce, plaintext_sk);
    if (rc < 0) {
        return FORETIAS_ERR_INTERNAL;
    }

    size_t sig_len = OQS_SIG_sphincs_sha2_128s_simple_length_signature;
    OQS_STATUS st = OQS_SIG_sphincs_sha2_128s_simple_sign(sig_out->bytes, &sig_len, msg, msg_len, plaintext_sk);
    sodium_memzero(plaintext_sk, sizeof(plaintext_sk));
    if (st != OQS_SUCCESS) {
        OQS_MEM_cleanse(sig_out->bytes, sig_out->len);
        return FORETIAS_ERR_INTERNAL;
    }

    sig_out->len = sig_len;

    return FORETIAS_OK;
}

ForetiasResult foretias_sphincs_sha2_128s_verify(const ForetiasPubKeyVar* public_key, const uint8_t* msg, size_t msg_len, const ForetiasSigVar* sig) {
    if (public_key == NULL || msg == NULL || sig == NULL) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    /* Both lengths are caller-controlled (wire-derived): validate against the
     * algorithm's exact sizes, which also bounds them by the buffer capacity. */
    if (public_key->len != FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (sig->len != FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }

    OQS_STATUS st = OQS_SIG_sphincs_sha2_128s_simple_verify(msg, msg_len, sig->bytes, sig->len, public_key->bytes);
    if (st == OQS_SUCCESS) {
        return FORETIAS_OK;
    }

    return FORETIAS_ERR_BAD_SIG;
}

#endif

#ifdef OQS_ENABLE_SIG_sphincs_sha2_256f_simple

_Static_assert(FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES == OQS_SIG_sphincs_sha2_256f_simple_length_public_key,
               "FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES must match liboqs");
_Static_assert(FORETIAS_SPHINCS_SHA2_256F_SECRET_BYTES == OQS_SIG_sphincs_sha2_256f_simple_length_secret_key,
               "FORETIAS_SPHINCS_SHA2_256F_SECRET_BYTES must match liboqs");
_Static_assert(FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES == OQS_SIG_sphincs_sha2_256f_simple_length_signature,
               "FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES must match liboqs");
_Static_assert(FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES <= FORETIAS_SIG_MAX_PUBKEY_BYTES, "pubkey fits buffer");
_Static_assert(FORETIAS_SPHINCS_SHA2_256F_SECRET_BYTES <= FORETIAS_SIG_MAX_SECRET_BYTES, "secret fits buffer");
_Static_assert(FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES <= FORETIAS_SIG_MAX_SIG_BYTES, "signature fits buffer");

ForetiasResult foretias_sphincs_sha2_256f_keypair(ForetiasSecretKeyVar* secret_out, ForetiasPubKeyVar* public_out) {
    if (secret_out == NULL || public_out == NULL) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (secret_out->plaintext_len < OQS_SIG_sphincs_sha2_256f_simple_length_secret_key ||
        public_out->len < OQS_SIG_sphincs_sha2_256f_simple_length_public_key) {
        return FORETIAS_ERR_BAD_INPUT;
    }

    uint8_t plaintext_sk[OQS_SIG_sphincs_sha2_256f_simple_length_secret_key];
    uint8_t plaintext_pk[OQS_SIG_sphincs_sha2_256f_simple_length_public_key];
    OQS_STATUS st = OQS_SIG_sphincs_sha2_256f_simple_keypair(plaintext_pk, plaintext_sk);
    if (st != OQS_SUCCESS) {
        sodium_memzero(plaintext_sk, sizeof(plaintext_sk));
        return FORETIAS_ERR_INTERNAL;
    }

    ForetiasResult rc = foretias_privkey_encrypt(plaintext_sk, OQS_SIG_sphincs_sha2_256f_simple_length_secret_key,
                                                 secret_out->encrypted_bytes, secret_out->nonce);
    sodium_memzero(plaintext_sk, sizeof(plaintext_sk));
    if (rc != FORETIAS_OK) {
        return rc;
    }
    secret_out->plaintext_len = OQS_SIG_sphincs_sha2_256f_simple_length_secret_key;

    memcpy(public_out->bytes, plaintext_pk, OQS_SIG_sphincs_sha2_256f_simple_length_public_key);
    public_out->len = OQS_SIG_sphincs_sha2_256f_simple_length_public_key;

    return FORETIAS_OK;
}

ForetiasResult foretias_sphincs_sha2_256f_sign(const ForetiasSecretKeyVar* secret, const uint8_t* msg, size_t msg_len, ForetiasSigVar* sig_out) {
    if (secret == NULL || msg == NULL || sig_out == NULL) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (sig_out->len > FORETIAS_SIG_MAX_SIG_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (sig_out->len < OQS_SIG_sphincs_sha2_256f_simple_length_signature) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    /* plaintext_len is caller-controlled and sizes the decrypt into a fixed
     * stack buffer: anything but the exact secret size is rejected. */
    if (secret->plaintext_len != FORETIAS_SPHINCS_SHA2_256F_SECRET_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }

    uint8_t plaintext_sk[OQS_SIG_sphincs_sha2_256f_simple_length_secret_key];
    ForetiasResult rc = foretias_privkey_decrypt(secret->encrypted_bytes, secret->plaintext_len + 16,
                                                 secret->nonce, plaintext_sk);
    if (rc < 0) {
        return FORETIAS_ERR_INTERNAL;
    }

    size_t sig_len = OQS_SIG_sphincs_sha2_256f_simple_length_signature;
    OQS_STATUS st = OQS_SIG_sphincs_sha2_256f_simple_sign(sig_out->bytes, &sig_len, msg, msg_len, plaintext_sk);
    sodium_memzero(plaintext_sk, sizeof(plaintext_sk));
    if (st != OQS_SUCCESS) {
        OQS_MEM_cleanse(sig_out->bytes, sig_out->len);
        return FORETIAS_ERR_INTERNAL;
    }

    sig_out->len = sig_len;

    return FORETIAS_OK;
}

ForetiasResult foretias_sphincs_sha2_256f_verify(const ForetiasPubKeyVar* public_key, const uint8_t* msg, size_t msg_len, const ForetiasSigVar* sig) {
    if (public_key == NULL || msg == NULL || sig == NULL) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    /* Both lengths are caller-controlled (wire-derived): validate against the
     * algorithm's exact sizes, which also bounds them by the buffer capacity. */
    if (public_key->len != FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }
    if (sig->len != FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES) {
        return FORETIAS_ERR_BAD_INPUT;
    }

    OQS_STATUS st = OQS_SIG_sphincs_sha2_256f_simple_verify(msg, msg_len, sig->bytes, sig->len, public_key->bytes);
    if (st == OQS_SUCCESS) {
        return FORETIAS_OK;
    }

    return FORETIAS_ERR_BAD_SIG;
}

#endif
