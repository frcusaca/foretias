//! Regression test: KEK nonces stay unique under concurrent key encryption.
//!
//! Every long-lived secret is sealed under the one per-process KEK with a nonce
//! derived from a process-wide counter (`privkey.c`). `PrivKeyHandle` is
//! `Send + Sync` and PQC/TBID key generation runs on arbitrary threads, so the
//! counter is shared across threads. When it was a plain `uint64_t`
//! incremented with `counter++` and then read again, two threads could derive
//! the same nonce: XSalsa20-Poly1305 nonce reuse under the KEK.
//!
//! The nonce is observed through `foretias_privkey_encrypt`'s existing
//! `nonce_out` parameter; no test-only production API is needed.
#![expect(unsafe_code, reason = "exercises the raw C11 privkey FFI directly")]

use std::collections::HashSet;
use std::sync::{Arc, Barrier};

use foretias_core::core::bindings::{
    foretias_privkey_encrypt, foretias_privkey_init, ForetiasResult_FORETIAS_OK,
};

const THREADS: usize = 16;
const PER_THREAD: usize = 20_000;

#[test]
fn concurrent_kek_encryptions_never_share_a_nonce() {
    // SAFETY: idempotent C11 initialiser; safe to race with other tests' init.
    unsafe { foretias_privkey_init() };

    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let plaintext = [0x42u8; 32];
                let mut ciphertext = [0u8; 48];
                let mut nonces = Vec::with_capacity(PER_THREAD);
                barrier.wait();
                for _ in 0..PER_THREAD {
                    let mut nonce = [0u8; 24];
                    // SAFETY: plaintext is 32 readable bytes, ciphertext has room
                    // for 32 + 16 MAC bytes, nonce has room for 24 bytes.
                    let rc = unsafe {
                        foretias_privkey_encrypt(
                            plaintext.as_ptr(),
                            plaintext.len(),
                            ciphertext.as_mut_ptr(),
                            nonce.as_mut_ptr(),
                        )
                    };
                    assert_eq!(rc, ForetiasResult_FORETIAS_OK);
                    nonces.push(nonce);
                }
                nonces
            })
        })
        .collect();

    let mut seen = HashSet::with_capacity(THREADS * PER_THREAD);
    let mut duplicates = 0usize;
    for handle in handles {
        for nonce in handle.join().expect("encrypt thread") {
            if !seen.insert(nonce) {
                duplicates += 1;
            }
        }
    }
    assert_eq!(
        duplicates, 0,
        "{duplicates} duplicate KEK nonces across {THREADS} threads x {PER_THREAD} encryptions"
    );
}
