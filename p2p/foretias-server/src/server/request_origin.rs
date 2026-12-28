//! Transport-authenticated origin of an inbound JSON-RPC request.
//!
//! `COMBINED_GROUP4_SPEC.md` §5.4 requires `stamp_my_chronon` /
//! `stamp_my_chronon_block` to check the claimed `requester_tbid` against the
//! connection's authenticated TBID before anything is queued. No transport
//! authenticates a TBID directly, so this module records what each transport
//! *does* authenticate and derives the TBID binding from it:
//!
//! | Transport | Authenticated identity | TBID binding |
//! |-----------|------------------------|--------------|
//! | libp2p request-response | remote `PeerId` (libp2p-noise) | a verified DHT registration signed by the TBID's own Ed25519 key over a payload that names that `PeerId` |
//! | PtP Noise_XX TCP | remote Noise static key | none: the server's Noise static key is a fresh per-process key that no TBID owner signs |
//! | HTTP JSON-RPC | nothing | none |
//!
//! Requester-scoped requests are therefore accepted only over libp2p.

use std::net::IpAddr;

use foretias_core::foretias::types::Tbid;

use crate::communerd::Communerd;
use crate::server::rate_limit::StampSource;

/// Who sent a request, as far as its transport authenticated them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestOrigin {
    /// libp2p request-response; the `PeerId` was authenticated by libp2p-noise.
    Libp2pPeer(libp2p::PeerId),
    /// PtP Noise_XX TCP: encrypted, but the remote static key is bound to no TBID.
    /// Carries the remote IP address when the socket reported one.
    NoisePtp(Option<IpAddr>),
    /// HTTP JSON-RPC: unauthenticated. Carries the remote IP address when known.
    Http(Option<IpAddr>),
}

/// Why a requester-scoped request was refused (§5.4 step 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RequesterBindingError {
    /// The transport carries no identity that any TBID owner has bound.
    #[error(
        "requester_tbid cannot be bound over {0}: the transport carries no authenticated TBID \
         (use the libp2p transport)"
    )]
    UnauthenticatedTransport(&'static str),
    /// This node holds no verified DHT registration for the claimed TBID.
    #[error("requester_tbid has no verified DHT registration on this node")]
    UnknownRequester,
    /// The claimed TBID's verified registration names a different libp2p peer.
    #[error("requester_tbid is registered to a different libp2p peer than this connection")]
    PeerMismatch,
}

impl RequestOrigin {
    /// Short transport name for errors and logs.
    #[must_use]
    pub fn transport_name(&self) -> &'static str {
        match self {
            RequestOrigin::Libp2pPeer(_) => "libp2p",
            RequestOrigin::NoisePtp(_) => "PtP Noise",
            RequestOrigin::Http(_) => "HTTP",
        }
    }

    /// Rate-limit source of a stamp request (`rate_limit` RL-1): the libp2p
    /// `PeerId`, else the remote IP address (loopback clients share one bucket).
    #[must_use]
    pub fn stamp_source(&self) -> StampSource {
        match self {
            RequestOrigin::Libp2pPeer(peer) => StampSource::from_parts(Some(*peer), None),
            RequestOrigin::NoisePtp(ip) | RequestOrigin::Http(ip) => {
                StampSource::from_parts(None, *ip)
            }
        }
    }

    /// Check that `requester` is the TBID this origin authenticated.
    ///
    /// Over libp2p the TBID is bound to the connection's `PeerId` only by a
    /// registration record in Communerd's TBID index: such records passed
    /// `validate_peer_registration`, i.e. the claimed TBID's Ed25519 key signed
    /// a canonical payload that includes `peer_id`, so only the TBID owner can
    /// bind its TBID to a PeerId. The record must already be cached; no DHT
    /// lookup is triggered by an inbound request.
    ///
    /// # Errors
    /// [`RequesterBindingError`] when the origin is not bound to `requester`.
    pub fn bind_requester(
        &self,
        requester: &Tbid,
        communerd: Option<&Communerd>,
    ) -> Result<(), RequesterBindingError> {
        let peer = match self {
            RequestOrigin::Libp2pPeer(peer) => peer,
            RequestOrigin::NoisePtp(_) | RequestOrigin::Http(_) => {
                return Err(RequesterBindingError::UnauthenticatedTransport(
                    self.transport_name(),
                ));
            }
        };
        let record = communerd
            .and_then(|com| com.lookup_tbid_cached(&requester.to_hex()))
            .ok_or(RequesterBindingError::UnknownRequester)?;
        if record.peer_id() == peer.to_string() {
            Ok(())
        } else {
            Err(RequesterBindingError::PeerMismatch)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::communerd::PeerRegistrationRecord;
    use foretias_core::config::CommunerdConfig;

    fn tbid(byte: u8) -> Tbid {
        Tbid::from_raw([byte; 96])
    }

    fn communerd_with(tbid: &Tbid, peer: &libp2p::PeerId) -> Communerd {
        let com = Communerd::new(CommunerdConfig::default());
        com.index_verified_registration_for_test(PeerRegistrationRecord::new(
            peer.to_string(),
            tbid.to_hex(),
            "/ip4/127.0.0.1/tcp/1".into(),
            "127.0.0.1:2".into(),
            1_000_000_000,
            0,
            Vec::new(),
        ));
        com
    }

    #[test]
    fn libp2p_peer_bound_to_its_registered_tbid_is_accepted() {
        let peer = libp2p::PeerId::random();
        let com = communerd_with(&tbid(1), &peer);
        assert_eq!(
            RequestOrigin::Libp2pPeer(peer).bind_requester(&tbid(1), Some(&com)),
            Ok(())
        );
    }

    #[test]
    fn libp2p_peer_claiming_another_familys_tbid_is_rejected() {
        let owner = libp2p::PeerId::random();
        let impostor = libp2p::PeerId::random();
        let com = communerd_with(&tbid(1), &owner);
        assert_eq!(
            RequestOrigin::Libp2pPeer(impostor).bind_requester(&tbid(1), Some(&com)),
            Err(RequesterBindingError::PeerMismatch)
        );
    }

    #[test]
    fn libp2p_peer_claiming_unregistered_tbid_is_rejected() {
        let peer = libp2p::PeerId::random();
        let com = communerd_with(&tbid(1), &peer);
        assert_eq!(
            RequestOrigin::Libp2pPeer(peer).bind_requester(&tbid(2), Some(&com)),
            Err(RequesterBindingError::UnknownRequester)
        );
        assert_eq!(
            RequestOrigin::Libp2pPeer(peer).bind_requester(&tbid(1), None),
            Err(RequesterBindingError::UnknownRequester),
            "without Communerd there is no registration to bind against"
        );
    }

    #[test]
    fn transports_without_an_authenticated_tbid_are_rejected() {
        let peer = libp2p::PeerId::random();
        let com = communerd_with(&tbid(1), &peer);
        for origin in [RequestOrigin::NoisePtp(None), RequestOrigin::Http(None)] {
            assert!(matches!(
                origin.bind_requester(&tbid(1), Some(&com)),
                Err(RequesterBindingError::UnauthenticatedTransport(_))
            ));
        }
    }
}
