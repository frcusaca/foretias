#include "platform.h"
#include "foretias_core.h"
#include <sodium.h>
#include <stdlib.h>
#include <stdatomic.h>

/* ── Instance KEK (Key Encryption Key) ──────────────────────────────────
 *
 * A 32-byte random key generated once per process. Used as the secret
 * for libsodium crypto_secretbox (XSalsa20-Poly1305) to encrypt each
 * private key's seed at rest. The KEK never leaves this translation unit.
 *
 * Even if an attacker dumps the encrypted key handle from memory, they
 * cannot recover the seed without this KEK — which is process-local and
 * zeroized on cleanup.
 *
 * Thread safety: PrivKeyHandle is Send + Sync and PQC/TBID key generation
 * runs on arbitrary threads, so every piece of shared state here is atomic.
 *
 *   instance_kek_state  UNINIT -> INITIALIZING -> READY (-> INITIALIZING
 *                       -> UNINIT on cleanup). The KEK bytes are written only
 *                       by the thread that wins the UNINIT->INITIALIZING
 *                       compare-exchange and are published by a release
 *                       store of READY; readers acquire-load READY before
 *                       touching them. call_once() is not used because the
 *                       API (and test_privkey.c) supports init -> cleanup ->
 *                       init, which a once_flag cannot re-arm. The CAS here
 *                       branches on the previous state (one-time init), it
 *                       is not used as a counter.
 *
 *   key_gen_counter     nonce counter, advanced only with atomic_fetch_add so
 *                       every encryption gets a distinct value. It is never
 *                       reset (not even by cleanup), so nonces never repeat
 *                       within the process, whichever KEK is current.
 *
 * Contract unchanged: foretias_privkey_cleanup() must not race with key
 * operations (call it at shutdown).
 * ─────────────────────────────────────────────────────────────────────── */

enum { KEK_UNINIT = 0, KEK_INITIALIZING = 1, KEK_READY = 2 };

static uint8_t          instance_kek[32];
static _Atomic int      instance_kek_state = KEK_UNINIT;
static _Atomic uint64_t key_gen_counter = 0;

static bool kek_ready(void) {
    return atomic_load_explicit(&instance_kek_state, memory_order_acquire) == KEK_READY;
}

/* Claim the next nonce counter value. fetch_add returns the previous value;
 * +1 keeps the first nonce at counter 1, as before. The returned local is
 * the only read: re-reading the shared counter would reintroduce the race. */
static uint64_t next_nonce_counter(void) {
    return atomic_fetch_add_explicit(&key_gen_counter, 1, memory_order_relaxed) + 1;
}

/* ── Helper: derive nonce from counter via SHA-256 ───────────────────── */
static void derive_nonce(uint8_t nonce[24], uint64_t counter) {
    uint8_t hash[crypto_hash_sha256_BYTES];
    crypto_hash_sha256(hash, (const unsigned char *)&counter, sizeof counter);
    memcpy(nonce, hash, 24);
    sodium_memzero(hash, sizeof hash);
}

/* ── Helper: encrypt seed → encrypted_key (32 ciphertext + 16 MAC) ──── */
static bool encrypt_seed(uint8_t encrypted_key[48], uint8_t nonce[24],
                         const uint8_t seed[32]) {
    if (!kek_ready()) return false;

    /* crypto_secretbox_easy writes msg_len + MACBYTES to `encrypted_key` */
    int rc = crypto_secretbox_easy(encrypted_key, seed, 32, nonce, instance_kek);
    return rc == 0;
}

/* ── Helper: decrypt encrypted_key → tmp (32 bytes) ─────────────────── */
static bool decrypt_seed(uint8_t tmp[32], const uint8_t encrypted_key[48],
                         const uint8_t nonce[24]) {
    if (!kek_ready()) return false;

    /* cipher_len is 32 (ciphertext) + 16 (MAC) = 48 */
    int rc = crypto_secretbox_open_easy(tmp, encrypted_key, 48, nonce, instance_kek);
    return rc == 0;
}

/* ── Opaque private key structure ──────────────────────────────────────
 *
 * The seed is stored encrypted with the instance KEK using
 * XSalsa20-Poly1305 (crypto_secretbox). The public key is cached since it's
 * public information.
 * ─────────────────────────────────────────────────────────────────────── */
struct ForetiasPrivKey {
    uint8_t       encrypted_key[48];  /* 32 bytes ciphertext + 16 bytes MAC */
    uint8_t       nonce[24];          /* XSalsa20 nonce (24 bytes)          */
    uint8_t       public_key[32];     /* Cached public key (public info)     */
    ForetiasCurve  curve;              /* Curve identifier                    */
};

/* ── Public API ──────────────────────────────────────────────────────── */

void foretias_privkey_init(void) {
    for (;;) {
        int expected = KEK_UNINIT;
        if (atomic_compare_exchange_strong_explicit(&instance_kek_state, &expected,
                                                    KEK_INITIALIZING,
                                                    memory_order_acq_rel,
                                                    memory_order_acquire)) {
            randombytes_buf(instance_kek, sizeof instance_kek);
            atomic_store_explicit(&instance_kek_state, KEK_READY, memory_order_release);
            return;
        }
        if (expected == KEK_READY) return;
        /* KEK_INITIALIZING: another thread is mid init (or mid cleanup). Wait
         * for it to finish, then re-check, so that init only ever returns
         * with a published KEK. The window is one randombytes_buf(32) or
         * sodium_memzero(32) call. */
    }
}

void foretias_privkey_cleanup(void) {
    int expected = KEK_READY;
    if (!atomic_compare_exchange_strong_explicit(&instance_kek_state, &expected,
                                                 KEK_INITIALIZING,
                                                 memory_order_acq_rel,
                                                 memory_order_acquire)) {
        return; /* not initialised (or init/cleanup already in progress) */
    }
    sodium_memzero(instance_kek, sizeof instance_kek);
    atomic_store_explicit(&instance_kek_state, KEK_UNINIT, memory_order_release);
}

ForetiasPrivKey* foretias_privkey_ed25519_generate(void) {
    if (!kek_ready()) return NULL;

    ForetiasPrivKey *key = (ForetiasPrivKey *)calloc(1, sizeof(ForetiasPrivKey));
    if (!key) return NULL;

    key->curve = FORETIAS_CURVE_ED25519;

    /* 1. Generate raw 32-byte seed */
    uint8_t seed[crypto_sign_SEEDBYTES];
    randombytes_buf(seed, sizeof seed);

    /* 2. Derive public key */
    unsigned char pub[crypto_sign_PUBLICKEYBYTES];
    unsigned char sec[crypto_sign_SECRETKEYBYTES];
    if (crypto_sign_seed_keypair(pub, sec, seed) != 0) {
        sodium_memzero(seed, sizeof seed);
        sodium_memzero(key, sizeof(ForetiasPrivKey));
        free(key);
        return NULL;
    }

    /* 3. Create nonce from monotonic counter */
    derive_nonce(key->nonce, next_nonce_counter());

    /* 4. Encrypt seed with instance KEK */
    if (!encrypt_seed(key->encrypted_key, key->nonce, seed)) {
        sodium_memzero(seed, sizeof seed);
        sodium_memzero(key, sizeof(ForetiasPrivKey));
        free(key);
        return NULL;
    }

    /* 5. Store public key, zero everything else */
    memcpy(key->public_key, pub, sizeof key->public_key);
    sodium_memzero(sec, sizeof sec);
    sodium_memzero(seed, sizeof seed);

    return key;
}

ForetiasPrivKey* foretias_privkey_ed25519_from_seed(const uint8_t seed[32]) {
    if (!seed || !kek_ready()) return NULL;

    ForetiasPrivKey *key = (ForetiasPrivKey *)calloc(1, sizeof(ForetiasPrivKey));
    if (!key) return NULL;

    key->curve = FORETIAS_CURVE_ED25519;

    /* Derive public key from the provided seed */
    unsigned char pub[crypto_sign_PUBLICKEYBYTES];
    unsigned char sec[crypto_sign_SECRETKEYBYTES];
    if (crypto_sign_seed_keypair(pub, sec, seed) != 0) {
        sodium_memzero(key, sizeof(ForetiasPrivKey));
        free(key);
        return NULL;
    }

    /* Create nonce from monotonic counter */
    derive_nonce(key->nonce, next_nonce_counter());

    /* Encrypt the seed */
    if (!encrypt_seed(key->encrypted_key, key->nonce, seed)) {
        sodium_memzero(sec, sizeof sec);
        sodium_memzero(key, sizeof(ForetiasPrivKey));
        free(key);
        return NULL;
    }

    /* Store public key, zero everything else */
    memcpy(key->public_key, pub, sizeof key->public_key);
    sodium_memzero(sec, sizeof sec);

    return key;
}

uint8_t* foretias_privkey_ed25519_public(const ForetiasPrivKey *key, uint8_t out[32]) {
    if (!key || !out) return NULL;
    memcpy(out, key->public_key, 32);
    return out;
}

int foretias_privkey_ed25519_sign(const ForetiasPrivKey *key, const uint8_t *msg, size_t msg_len, uint8_t sig[64]) {
    if (!key || !msg || !sig) return FORETIAS_ERR_BAD_INPUT;

    /* 1. Decrypt seed */
    uint8_t tmp[32];
    if (!decrypt_seed(tmp, key->encrypted_key, key->nonce)) {
        return FORETIAS_ERR_INTERNAL;
    }

    /* 2. Derive keypair and sign */
    unsigned char pub[crypto_sign_PUBLICKEYBYTES];
    unsigned char sec[crypto_sign_SECRETKEYBYTES];
    if (crypto_sign_seed_keypair(pub, sec, tmp) != 0) {
        sodium_memzero(tmp, sizeof tmp);
        return FORETIAS_ERR_INTERNAL;
    }

    unsigned char raw_sig[crypto_sign_BYTES];
    if (crypto_sign_detached(raw_sig, NULL, msg, (unsigned long long)msg_len, sec) != 0) {
        sodium_memzero(sec, sizeof sec);
        sodium_memzero(tmp, sizeof tmp);
        return FORETIAS_ERR_INTERNAL;
    }

    memcpy(sig, raw_sig, 64);
    sodium_memzero(sec, sizeof sec);
    sodium_memzero(raw_sig, sizeof raw_sig);
    sodium_memzero(tmp, sizeof tmp);

    return FORETIAS_OK;
}

ForetiasResult foretias_privkey_ed25519_get_seed(const ForetiasPrivKey *key, uint8_t seed_out[32]) {
    if (!key || !seed_out) return FORETIAS_ERR_BAD_INPUT;

    uint8_t tmp[32];
    if (!decrypt_seed(tmp, key->encrypted_key, key->nonce)) {
        return FORETIAS_ERR_INTERNAL;
    }

    memcpy(seed_out, tmp, 32);
    sodium_memzero(tmp, sizeof tmp);

    return FORETIAS_OK;
}

ForetiasResult foretias_nullifier_derive_handle(const ForetiasPrivKey *key, const uint8_t *context, size_t context_len, ForetiasNullifier *out) {
    if (!key || !context || !out) return FORETIAS_ERR_BAD_INPUT;

    /* Decrypt seed for HMAC */
    uint8_t tmp[32];
    if (!decrypt_seed(tmp, key->encrypted_key, key->nonce)) {
        return FORETIAS_ERR_INTERNAL;
    }

    unsigned char hmac[crypto_auth_hmacsha256_BYTES];
    crypto_auth_hmacsha256(hmac, context, (unsigned long long)context_len, tmp);
    memcpy(out->bytes, hmac, 32);
    sodium_memzero(hmac, sizeof hmac);
    sodium_memzero(tmp, sizeof tmp);

    return FORETIAS_OK;
}

ForetiasResult foretias_privkey_derive_seal_key(
    const ForetiasPrivKey *key,
    const uint8_t *info,
    size_t info_len,
    uint8_t seal_key[32]
) {
    if (!key || !info || !seal_key) return FORETIAS_ERR_BAD_INPUT;
    if (info_len > 63) return FORETIAS_ERR_BAD_INPUT;

    /* 1. Decrypt seed */
    uint8_t tmp[32];
    if (!decrypt_seed(tmp, key->encrypted_key, key->nonce)) {
        return FORETIAS_ERR_INTERNAL;
    }

    /* 2. HKDF-SHA256 per RFC 5869:
       Extract: LMK = HMAC-SHA256(salt=0x00..0x00, seed)
       Expand:  OKM = HMAC-SHA256(LMK, info || 0x01) truncated to 32 bytes */
    uint8_t lmk[32];
    uint8_t salt[32] = {0};
    crypto_auth_hmacsha256(lmk, tmp, 32, salt);

    /* Expand: okm = HMAC(LMK, info || 0x01) */
    uint8_t expand_input[64];
    memcpy(expand_input, info, info_len);
    expand_input[info_len] = 0x01;
    unsigned char okm[32];
    crypto_auth_hmacsha256(okm, expand_input, info_len + 1, lmk);
    memcpy(seal_key, okm, 32);

    /* 3. Zeroize all temporary buffers */
    sodium_memzero(lmk, sizeof lmk);
    sodium_memzero(expand_input, sizeof expand_input);
    sodium_memzero(okm, sizeof okm);
    sodium_memzero(tmp, sizeof tmp);

    return FORETIAS_OK;
}

void foretias_privkey_free(ForetiasPrivKey *key) {
    if (key) {
        sodium_memzero(key, sizeof(ForetiasPrivKey));
        free(key);
    }
}

ForetiasResult foretias_privkey_encrypt(
    const uint8_t *plaintext,
    size_t         pt_len,
    uint8_t       *ciphertext_out,
    uint8_t       *nonce_out
) {
    if (!plaintext || !ciphertext_out || !nonce_out) return FORETIAS_ERR_BAD_INPUT;
    if (!kek_ready()) return FORETIAS_ERR_INTERNAL;

    derive_nonce(nonce_out, next_nonce_counter());

    int rc = crypto_secretbox_easy(ciphertext_out, plaintext, pt_len, nonce_out, instance_kek);
    if (rc != 0) return FORETIAS_ERR_INTERNAL;

    return FORETIAS_OK;
}

ForetiasResult foretias_privkey_decrypt(
    const uint8_t *ciphertext,
    size_t         ct_len,
    const uint8_t *nonce,
    uint8_t       *plaintext_out
) {
    if (!ciphertext || !nonce || !plaintext_out) return FORETIAS_ERR_BAD_INPUT;
    if (!kek_ready()) return FORETIAS_ERR_INTERNAL;
    if (ct_len < 16) return FORETIAS_ERR_BAD_INPUT;

    int rc = crypto_secretbox_open_easy(plaintext_out, ciphertext, ct_len, nonce, instance_kek);
    if (rc != 0) return FORETIAS_ERR_BAD_SIG;

    return FORETIAS_OK;
}
