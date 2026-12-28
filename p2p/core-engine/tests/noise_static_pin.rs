//! Regression tests: a pinned remote static key must be enforced.
//!
//! `NoiseSession::new_*(…, their_static_pub: Some(pin))` stores the pin in
//! `ForetiasNoiseState::remote_static`. Before the fix, the handshake then
//! overwrote that field with whatever static key the peer presented
//! (`noise_xx.c` initiator step 1, responder step 2) and never compared, so a
//! pin silently authenticated nothing. Now a mismatch fails the handshake with
//! `CryptoError::BadKey` (constant-time compare in C).
//!
//! No production caller pins today (all pass `None`), so this was latent.

use foretias_core::core::identity::PrivKeyHandle;
use foretias_core::error::CryptoError;
use foretias_core::noise::NoiseSession;

const ALICE_SEED: [u8; 32] = [0xA1; 32];
const BOB_SEED: [u8; 32] = [0xB2; 32];
const MALLORY_SEED: [u8; 32] = [0x3C; 32];

/// The X25519 static public key a peer with `seed` presents in the handshake.
fn static_pub_of(seed: &[u8; 32]) -> [u8; 32] {
    PrivKeyHandle::init();
    NoiseSession::new_responder(seed, None)
        .expect("session")
        .local_static_pub()
}

/// Drive the three XX messages. Returns which side failed, if any.
fn handshake(
    alice: &mut NoiseSession,
    bob: &mut NoiseSession,
) -> Result<(), (&'static str, CryptoError)> {
    let m1 = alice.step(None).map_err(|e| ("alice m1", e))?;
    bob.step(Some(&m1)).map_err(|e| ("bob <- m1", e))?;
    let m2 = bob.step(None).map_err(|e| ("bob m2", e))?;
    alice.step(Some(&m2)).map_err(|e| ("alice <- m2", e))?;
    let m3 = alice.step(None).map_err(|e| ("alice m3", e))?;
    bob.step(Some(&m3)).map_err(|e| ("bob <- m3", e))?;
    Ok(())
}

#[test]
fn unpinned_handshake_still_completes() {
    PrivKeyHandle::init();
    let mut alice = NoiseSession::new_initiator(&ALICE_SEED, None).expect("alice");
    let mut bob = NoiseSession::new_responder(&BOB_SEED, None).expect("bob");
    handshake(&mut alice, &mut bob).expect("unpinned XX handshake");
    assert_eq!(alice.remote_static_pub(), Some(static_pub_of(&BOB_SEED)));
    assert_eq!(bob.remote_static_pub(), Some(static_pub_of(&ALICE_SEED)));
}

#[test]
fn correct_pins_on_both_sides_complete() {
    let bob_pin = static_pub_of(&BOB_SEED);
    let alice_pin = static_pub_of(&ALICE_SEED);
    let mut alice = NoiseSession::new_initiator(&ALICE_SEED, Some(&bob_pin)).expect("alice");
    let mut bob = NoiseSession::new_responder(&BOB_SEED, Some(&alice_pin)).expect("bob");
    handshake(&mut alice, &mut bob).expect("correctly pinned handshake");
    assert!(alice.is_complete() && bob.is_complete());
}

#[test]
fn initiator_pin_mismatch_fails_handshake() {
    // Alice expects Bob, but Mallory answers.
    let bob_pin = static_pub_of(&BOB_SEED);
    let mut alice = NoiseSession::new_initiator(&ALICE_SEED, Some(&bob_pin)).expect("alice");
    let mut mallory = NoiseSession::new_responder(&MALLORY_SEED, None).expect("mallory");
    let err = handshake(&mut alice, &mut mallory).expect_err("pin mismatch must fail");
    assert_eq!(
        err.0, "alice <- m2",
        "initiator must reject at the responder's static"
    );
    assert!(matches!(err.1, CryptoError::BadKey), "got {:?}", err.1);
    assert!(!alice.is_complete());
}

#[test]
fn responder_pin_mismatch_fails_handshake() {
    // Bob expects Alice, but Mallory connects.
    let alice_pin = static_pub_of(&ALICE_SEED);
    let mut mallory = NoiseSession::new_initiator(&MALLORY_SEED, None).expect("mallory");
    let mut bob = NoiseSession::new_responder(&BOB_SEED, Some(&alice_pin)).expect("bob");
    let err = handshake(&mut mallory, &mut bob).expect_err("pin mismatch must fail");
    assert_eq!(
        err.0, "bob <- m3",
        "responder must reject at the initiator's static"
    );
    assert!(matches!(err.1, CryptoError::BadKey), "got {:?}", err.1);
    assert!(!bob.is_complete());
}

#[test]
fn handle_based_sessions_enforce_pins() {
    PrivKeyHandle::init();
    let alice = PrivKeyHandle::from_seed(&ALICE_SEED).expect("alice handle");
    let bob_pin = static_pub_of(&BOB_SEED);
    let wrong_pin = static_pub_of(&MALLORY_SEED);

    let mut ok_alice = NoiseSession::new_initiator_with_handle(&alice, Some(&bob_pin)).expect("a");
    let mut bob = NoiseSession::new_responder(&BOB_SEED, None).expect("bob");
    handshake(&mut ok_alice, &mut bob).expect("handle-based pinned handshake");

    let mut bad_alice =
        NoiseSession::new_initiator_with_handle(&alice, Some(&wrong_pin)).expect("a");
    let mut bob = NoiseSession::new_responder(&BOB_SEED, None).expect("bob");
    let err = handshake(&mut bad_alice, &mut bob).expect_err("wrong pin must fail");
    assert!(matches!(err.1, CryptoError::BadKey), "got {:?}", err.1);
}

#[test]
fn all_zero_pin_is_rejected_at_init() {
    // All-zero is the "no pin" sentinel inside ForetiasNoiseState, and is not a
    // valid X25519 public key, so it cannot be used as a pin.
    PrivKeyHandle::init();
    let zero = [0u8; 32];
    assert!(matches!(
        NoiseSession::new_initiator(&ALICE_SEED, Some(&zero)),
        Err(CryptoError::BadKey)
    ));
    let alice = PrivKeyHandle::from_seed(&ALICE_SEED).expect("alice handle");
    assert!(matches!(
        NoiseSession::new_responder_with_handle(&alice, Some(&zero)),
        Err(CryptoError::BadKey)
    ));
}
