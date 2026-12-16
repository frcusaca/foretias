#include "test_runner.h"
#include <oqs/oqs.h>
#include <string.h>

/* Length-bounds tests for the liboqs-backed wrappers.
 *
 * Every wrapper takes a struct whose `len` (or `plaintext_len`) field is
 * caller-controlled. The C layer must validate it against both the fixed
 * buffer capacity and the algorithm's exact size before any memcpy or liboqs
 * call (rust_instructions.md: "Validate lengths at both layers"). These tests
 * drive the C functions directly so they hold even if the Rust wrappers'
 * checks are bypassed.
 *
 * <oqs/oqs.h> is included so the OQS_ENABLE_* guards below are defined; before
 * it was included every case silently printed SKIP. */

static const uint8_t MSG[] = "pqc-bounds";

/* ── Signature suites ─────────────────────────────────────────────────── */

typedef ForetiasResult (*keypair_fn)(ForetiasSecretKeyVar *, ForetiasPubKeyVar *);
typedef ForetiasResult (*sign_fn)(const ForetiasSecretKeyVar *, const uint8_t *, size_t,
                                  ForetiasSigVar *);
typedef ForetiasResult (*verify_fn)(const ForetiasPubKeyVar *, const uint8_t *, size_t,
                                    const ForetiasSigVar *);

typedef struct {
    const char *name;
    keypair_fn  keypair;
    sign_fn     sign;
    verify_fn   verify;
    size_t      pub_bytes;
    size_t      secret_bytes;
    size_t      sig_bytes;
} SigSuite;

/* Large structs live in static storage: ForetiasSigVar alone is 64 KiB. */
static ForetiasSecretKeyVar g_secret;
static ForetiasPubKeyVar    g_pub;
static ForetiasSigVar       g_sig;
static ForetiasSigVar       g_probe;

static void run_sig_suite(const SigSuite *s) {
    char msg[160];
    printf("  -- %s --\n", s->name);

    memset(&g_secret, 0, sizeof g_secret);
    memset(&g_pub, 0, sizeof g_pub);
    g_secret.plaintext_len = FORETIAS_SIG_MAX_SECRET_BYTES;
    g_pub.len = FORETIAS_SIG_MAX_PUBKEY_BYTES;
    ForetiasResult rc = s->keypair(&g_secret, &g_pub);
    snprintf(msg, sizeof msg, "%s keypair succeeds", s->name);
    ASSERT_EQ(rc, FORETIAS_OK, msg);
    if (rc != FORETIAS_OK) return;
    ASSERT_EQ(g_pub.len, s->pub_bytes, "keypair reports exact public key length");
    ASSERT_EQ(g_secret.plaintext_len, s->secret_bytes, "keypair reports exact secret length");

    /* sign: oversized output buffer claim is rejected (pre-existing check). */
    memset(&g_sig, 0, sizeof g_sig);
    g_sig.len = FORETIAS_SIG_MAX_SIG_BYTES + 1;
    ASSERT_EQ(s->sign(&g_secret, MSG, sizeof MSG, &g_sig), FORETIAS_ERR_BAD_INPUT,
              "sign rejects sig_out->len > MAX");

    /* sign: a plaintext_len that would overflow the stack plaintext buffer. */
    {
        ForetiasSecretKeyVar bad = g_secret;
        bad.plaintext_len = s->secret_bytes + 1;
        g_sig.len = FORETIAS_SIG_MAX_SIG_BYTES;
        ASSERT_EQ(s->sign(&bad, MSG, sizeof MSG, &g_sig), FORETIAS_ERR_BAD_INPUT,
                  "sign rejects plaintext_len = exact + 1");
        bad.plaintext_len = FORETIAS_SIG_MAX_SECRET_BYTES + 1;
        ASSERT_EQ(s->sign(&bad, MSG, sizeof MSG, &g_sig), FORETIAS_ERR_BAD_INPUT,
                  "sign rejects plaintext_len > MAX");
        bad.plaintext_len = (size_t)-1;
        ASSERT_EQ(s->sign(&bad, MSG, sizeof MSG, &g_sig), FORETIAS_ERR_BAD_INPUT,
                  "sign rejects plaintext_len = SIZE_MAX (no +16 wraparound)");
    }

    /* sign: real signature at the exact size. */
    g_sig.len = FORETIAS_SIG_MAX_SIG_BYTES;
    rc = s->sign(&g_secret, MSG, sizeof MSG, &g_sig);
    ASSERT_EQ(rc, FORETIAS_OK, "sign succeeds");
    if (rc != FORETIAS_OK) return;
    ASSERT_EQ(g_sig.len, s->sig_bytes, "sign produces exact signature length");

    ASSERT_EQ(s->verify(&g_pub, MSG, sizeof MSG, &g_sig), FORETIAS_OK,
              "verify accepts exact-size valid signature");

    /* verify: signature length validation. */
    const size_t sig_lens[] = {
        0, s->sig_bytes - 1, s->sig_bytes + 1, FORETIAS_SIG_MAX_SIG_BYTES,
        FORETIAS_SIG_MAX_SIG_BYTES + 1, (size_t)-1,
    };
    const char *sig_names[] = {
        "empty", "exact - 1", "exact + 1", "MAX (capacity)", "MAX + 1", "SIZE_MAX",
    };
    for (size_t i = 0; i < sizeof sig_lens / sizeof sig_lens[0]; i++) {
        g_probe = g_sig;
        g_probe.len = sig_lens[i];
        snprintf(msg, sizeof msg, "verify rejects sig len %s with BAD_INPUT", sig_names[i]);
        ASSERT_EQ(s->verify(&g_pub, MSG, sizeof MSG, &g_probe), FORETIAS_ERR_BAD_INPUT, msg);
    }

    /* verify: public-key length validation. */
    const size_t pub_lens[] = {
        0, s->pub_bytes - 1, s->pub_bytes + 1, FORETIAS_SIG_MAX_PUBKEY_BYTES + 1,
    };
    const char *pub_names[] = { "empty", "exact - 1", "exact + 1", "MAX + 1" };
    for (size_t i = 0; i < sizeof pub_lens / sizeof pub_lens[0]; i++) {
        ForetiasPubKeyVar bad_pub = g_pub;
        bad_pub.len = pub_lens[i];
        snprintf(msg, sizeof msg, "verify rejects pubkey len %s with BAD_INPUT", pub_names[i]);
        ASSERT_EQ(s->verify(&bad_pub, MSG, sizeof MSG, &g_sig), FORETIAS_ERR_BAD_INPUT, msg);
    }

    /* verify: tampered exact-size signature is a signature failure, not input error. */
    g_probe = g_sig;
    g_probe.bytes[0] ^= 0x01;
    ASSERT_EQ(s->verify(&g_pub, MSG, sizeof MSG, &g_probe), FORETIAS_ERR_BAD_SIG,
              "verify reports BAD_SIG for tampered exact-size signature");
}

/* ── ML-KEM-768 ───────────────────────────────────────────────────────── */

static void run_mlkem_768(void) {
#ifdef OQS_ENABLE_KEM_ml_kem_768
    printf("  -- ML-KEM-768 --\n");
    ForetiasKemSecretKey sk;
    ForetiasKemPubKey pk;
    ForetiasKemCiphertext ct;
    uint8_t ss_a[FORETIAS_KEM_SHARED_SECRET];
    uint8_t ss_b[FORETIAS_KEM_SHARED_SECRET];
    memset(&sk, 0, sizeof sk);
    memset(&pk, 0, sizeof pk);
    memset(&ct, 0, sizeof ct);

    ForetiasResult rc = foretias_mlkem_768_keypair(&sk, &pk);
    ASSERT_EQ(rc, FORETIAS_OK, "ML-KEM-768 keypair succeeds");
    if (rc != FORETIAS_OK) return;

    rc = foretias_mlkem_768_encapsulate(&pk, &ct, ss_a);
    ASSERT_EQ(rc, FORETIAS_OK, "encapsulate accepts exact-size public key");
    rc = foretias_mlkem_768_decapsulate(&sk, &ct, ss_b);
    ASSERT_EQ(rc, FORETIAS_OK, "decapsulate accepts exact-size inputs");
    ASSERT_EQ(memcmp(ss_a, ss_b, sizeof ss_a), 0, "shared secrets agree");

    const size_t deltas[] = { 0, 1 };
    for (size_t i = 0; i < 2; i++) {
        ForetiasKemPubKey bad_pk = pk;
        bad_pk.len = deltas[i] == 0 ? 0 : pk.len - 1;
        ASSERT_EQ(foretias_mlkem_768_encapsulate(&bad_pk, &ct, ss_a), FORETIAS_ERR_BAD_INPUT,
                  i == 0 ? "encapsulate rejects empty public key"
                         : "encapsulate rejects public key exact - 1");
    }
    {
        ForetiasKemPubKey bad_pk = pk;
        bad_pk.len = FORETIAS_KEM_MAX_PUBKEY_BYTES + 1;
        ASSERT_EQ(foretias_mlkem_768_encapsulate(&bad_pk, &ct, ss_a), FORETIAS_ERR_BAD_INPUT,
                  "encapsulate rejects public key > capacity");
    }
    {
        ForetiasKemCiphertext bad_ct = ct;
        bad_ct.len = ct.len - 1;
        ASSERT_EQ(foretias_mlkem_768_decapsulate(&sk, &bad_ct, ss_b), FORETIAS_ERR_BAD_INPUT,
                  "decapsulate rejects ciphertext exact - 1");
        bad_ct.len = FORETIAS_KEM_MAX_CIPHERTEXT + 1;
        ASSERT_EQ(foretias_mlkem_768_decapsulate(&sk, &bad_ct, ss_b), FORETIAS_ERR_BAD_INPUT,
                  "decapsulate rejects ciphertext > capacity");
    }
    {
        ForetiasKemSecretKey bad_sk = sk;
        bad_sk.len = sk.len - 1;
        ASSERT_EQ(foretias_mlkem_768_decapsulate(&bad_sk, &ct, ss_b), FORETIAS_ERR_BAD_INPUT,
                  "decapsulate rejects secret key exact - 1");
        bad_sk.len = FORETIAS_KEM_MAX_SECRET_BYTES + 1;
        ASSERT_EQ(foretias_mlkem_768_decapsulate(&bad_sk, &ct, ss_b), FORETIAS_ERR_BAD_INPUT,
                  "decapsulate rejects secret key > capacity");
        sodium_memzero(&bad_sk, sizeof bad_sk);
    }
    sodium_memzero(&sk, sizeof sk);
    sodium_memzero(ss_a, sizeof ss_a);
    sodium_memzero(ss_b, sizeof ss_b);
#else
    printf("  SKIP: OQS_ENABLE_KEM_ml_kem_768 not defined\n");
#endif
}

int test_pqc_bounds_main(void) {
    printf("=== PQC bounds ===\n");

#ifdef OQS_ENABLE_SIG_sphincs_sha2_128s_simple
    const SigSuite sphincs_128s = {
        "SPHINCS+-SHA2-128s-simple",
        foretias_sphincs_sha2_128s_keypair, foretias_sphincs_sha2_128s_sign,
        foretias_sphincs_sha2_128s_verify,
        FORETIAS_SPHINCS_SHA2_128S_PUB_BYTES, FORETIAS_SPHINCS_SHA2_128S_SECRET_BYTES,
        FORETIAS_SPHINCS_SHA2_128S_SIG_BYTES,
    };
    run_sig_suite(&sphincs_128s);
#else
    printf("  SKIP: OQS_ENABLE_SIG_sphincs_sha2_128s_simple not defined\n");
#endif

#ifdef OQS_ENABLE_SIG_sphincs_sha2_256f_simple
    const SigSuite sphincs_256f = {
        "SPHINCS+-SHA2-256f-simple",
        foretias_sphincs_sha2_256f_keypair, foretias_sphincs_sha2_256f_sign,
        foretias_sphincs_sha2_256f_verify,
        FORETIAS_SPHINCS_SHA2_256F_PUB_BYTES, FORETIAS_SPHINCS_SHA2_256F_SECRET_BYTES,
        FORETIAS_SPHINCS_SHA2_256F_SIG_BYTES,
    };
    run_sig_suite(&sphincs_256f);
#else
    printf("  SKIP: OQS_ENABLE_SIG_sphincs_sha2_256f_simple not defined\n");
#endif

#ifdef OQS_ENABLE_SIG_dilithium_3
    const SigSuite dilithium3 = {
        "Dilithium3",
        foretias_dilithium3_keypair, foretias_dilithium3_sign, foretias_dilithium3_verify,
        FORETIAS_DILITHIUM3_PUB_BYTES, FORETIAS_DILITHIUM3_SECRET_BYTES,
        FORETIAS_DILITHIUM3_SIG_BYTES,
    };
    run_sig_suite(&dilithium3);
#else
    printf("  SKIP: OQS_ENABLE_SIG_dilithium_3 not defined\n");
#endif

    run_mlkem_768();

    TEST_REPORT("pqc_bounds");
    return test_suite_finish();
}
