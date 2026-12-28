//! Inbound stamp rate limit (`CHRONON_SYNCHRONICITY_SPEC.md` §8.6, RL-1..RL-7).
//!
//! Every inbound `stamp` request is checked here, in the server handler,
//! before Chronomatter is called (RL-6), so refusing a stamp never blocks tick
//! recording or local verification. Calendar's own attestation stamps call
//! Chronomatter directly and never pass through this limiter (RL-5); stamp
//! requests from peers, including those made for mutual attestation, do.
//!
//! - **RL-1** one token bucket per stamp source: the libp2p `PeerId`
//!   (authenticated by libp2p-noise; one per registered family), else the
//!   remote IP address. Loopback application clients share one bucket with
//!   `loopback_multiplier` times the rate and burst.
//! - **RL-2** for a [`ChrononSource::Serialized`] family (whose stamps mint
//!   chronons) a global cap of `max_minted_per_window` stamp-minted chronons
//!   per `minted_window_ns`. Such a family has no clock chronon, so the window
//!   is wall-clock time (default 1 s), which makes the cap the family's
//!   `max_rate_per_s` (spec §4.2). Oscillator families are exempt: under B1
//!   their stamps cannot grow the chain.
//! - **RL-3** the bucket table holds at most `max_sources` entries; the least
//!   recently used source is evicted to admit a new one.
//! - **RL-4** a refusal is [`StampRefusal::RateLimited`] with `retry_after_ms`;
//!   the handler maps it to JSON-RPC `-32005` and increments
//!   `stamps_rate_limited`. Refusals log at DEBUG; per-source summaries at
//!   most once per report interval (one chronon) at INFO.
//! - Q5 default: a serialized family refuses stamps from non-loopback sources
//!   unless `serialized_accept_remote` is set.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use foretias_core::chronomatter::ChrononSource;
use foretias_core::clock::Clock;
use parking_lot::Mutex;
use tracing::{debug, info};

/// Default sustained stamps per second per source (RL-1).
pub const DEFAULT_STAMP_RATE_PER_S: u32 = 20;
/// Default burst per source (RL-1).
pub const DEFAULT_STAMP_BURST: u32 = 40;
/// Loopback clients get this multiple of the rate and burst (RL-1).
pub const LOOPBACK_MULTIPLIER: u32 = 10;
/// Default bucket table capacity (RL-3).
pub const DEFAULT_MAX_SOURCES: usize = 4_096;
/// Default stamp-minted chronons per window for a serialized family (RL-2).
pub const DEFAULT_MAX_MINTED_PER_WINDOW: u32 = 16;
/// Default RL-2 window: one second, the unit of `max_rate_per_s`.
pub const DEFAULT_MINTED_WINDOW_NS: u64 = 1_000_000_000;

const MILLI: u128 = 1_000;
const NS_PER_S: u128 = 1_000_000_000;

/// Who a stamp request came from, as far as the transport tells (RL-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StampSource {
    /// libp2p peer, authenticated by libp2p-noise.
    Libp2pPeer(libp2p::PeerId),
    /// A remote IP address (PtP Noise or HTTP).
    RemoteIp(IpAddr),
    /// A loopback application client (shared bucket, multiplied limits).
    Loopback,
    /// The transport reported no address (one shared bucket at default limits).
    Unknown,
}

impl StampSource {
    /// Classify a request by its authenticated libp2p peer or its IP address.
    #[must_use]
    pub fn from_parts(peer: Option<libp2p::PeerId>, ip: Option<IpAddr>) -> Self {
        match (peer, ip) {
            (Some(peer), _) => Self::Libp2pPeer(peer),
            (None, Some(ip)) if ip.is_loopback() => Self::Loopback,
            (None, Some(ip)) => Self::RemoteIp(ip),
            (None, None) => Self::Unknown,
        }
    }

    /// Whether the source is a local application client (Q5).
    #[must_use]
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Loopback)
    }
}

/// Why a stamp request was refused before reaching Chronomatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StampRefusal {
    /// RL-1 / RL-2: over the limit; a retry after `retry_after_ms` may succeed.
    #[error("rate limited")]
    RateLimited { retry_after_ms: u64 },
    /// Q5: a serialized family accepts stamps from local clients only.
    #[error("this family's chronons are serialized; it accepts stamps from local clients only")]
    RemoteRefused,
}

/// Limits applied to inbound stamp requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StampRateLimitConfig {
    /// Sustained stamps per second per source.
    pub rate_per_s: u32,
    /// Bucket capacity per source.
    pub burst: u32,
    /// Bucket table capacity (RL-3).
    pub max_sources: usize,
    /// RL-2 cap for serialized families.
    pub max_minted_per_window: u32,
    /// RL-2 window length in nanoseconds.
    pub minted_window_ns: u64,
    /// Q5: let a serialized family accept stamps from remote sources.
    pub serialized_accept_remote: bool,
}

impl Default for StampRateLimitConfig {
    fn default() -> Self {
        Self {
            rate_per_s: DEFAULT_STAMP_RATE_PER_S,
            burst: DEFAULT_STAMP_BURST,
            max_sources: DEFAULT_MAX_SOURCES,
            max_minted_per_window: DEFAULT_MAX_MINTED_PER_WINDOW,
            minted_window_ns: DEFAULT_MINTED_WINDOW_NS,
            serialized_accept_remote: false,
        }
    }
}

/// Inbound stamp limiter shared by every transport of one server.
pub struct StampRateLimiter {
    config: StampRateLimitConfig,
    source: ChrononSource,
    /// INFO summaries at most once per this many nanoseconds per source.
    report_interval_ns: u64,
    clock: Arc<dyn Clock>,
    state: Mutex<LimiterState>,
}

#[derive(Default)]
struct LimiterState {
    buckets: HashMap<StampSource, Bucket>,
    minted: MintedWindow,
}

#[derive(Default)]
struct MintedWindow {
    start_ns: u64,
    count: u32,
}

impl StampRateLimiter {
    /// Create a limiter for a family whose chronons advance by `source`.
    ///
    /// `chronon_ns` sets the INFO summary interval (one chronon; 1 s when 0).
    #[must_use]
    pub fn new(
        config: StampRateLimitConfig,
        source: ChrononSource,
        chronon_ns: u64,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            config,
            source,
            report_interval_ns: if chronon_ns == 0 {
                DEFAULT_MINTED_WINDOW_NS
            } else {
                chronon_ns
            },
            clock,
            state: Mutex::new(LimiterState::default()),
        }
    }

    /// The limits in force.
    #[must_use]
    pub fn config(&self) -> &StampRateLimitConfig {
        &self.config
    }

    /// Admit one stamp from `source`, or say why not.
    ///
    /// # Errors
    /// [`StampRefusal`] when the stamp must be refused.
    pub fn check(&self, source: StampSource) -> Result<(), StampRefusal> {
        if self.source == ChrononSource::Serialized
            && !self.config.serialized_accept_remote
            && !source.is_local()
        {
            debug!(
                ?source,
                "stamp refused: serialized family accepts local stamps only"
            );
            return Err(StampRefusal::RemoteRefused);
        }
        // Without a time reading no bucket can be refilled: refuse (fail closed).
        let Ok(now) = self.clock.now_ns() else {
            return Err(StampRefusal::RateLimited {
                retry_after_ms: 1_000,
            });
        };
        let (rate, burst) = self.limits_for(source);

        let mut state = self.state.lock();
        let LimiterState { buckets, minted } = &mut *state;
        if !buckets.contains_key(&source) && buckets.len() >= self.config.max_sources.max(1) {
            evict_least_recently_used(buckets);
        }
        let bucket = buckets
            .entry(source)
            .or_insert_with(|| Bucket::full(burst, now));
        bucket.last_used_ns = now;
        bucket.refill(rate, burst, now);
        if let Err(retry_after_ms) = bucket.take(rate) {
            self.note_refusal(source, bucket, now);
            return Err(StampRefusal::RateLimited { retry_after_ms });
        }
        if self.source == ChrononSource::Serialized {
            if let Err(retry_after_ms) = minted.admit(
                now,
                self.config.minted_window_ns.max(1),
                self.config.max_minted_per_window,
            ) {
                self.note_refusal(source, bucket, now);
                return Err(StampRefusal::RateLimited { retry_after_ms });
            }
        }
        Ok(())
    }

    /// `(rate_per_s, burst)` for `source`; loopback clients get the multiple.
    fn limits_for(&self, source: StampSource) -> (u32, u32) {
        let (rate, burst) = (self.config.rate_per_s.max(1), self.config.burst.max(1));
        if source.is_local() {
            (
                rate.saturating_mul(LOOPBACK_MULTIPLIER),
                burst.saturating_mul(LOOPBACK_MULTIPLIER),
            )
        } else {
            (rate, burst)
        }
    }

    /// DEBUG per refusal; INFO summary per source at most once per interval.
    fn note_refusal(&self, source: StampSource, bucket: &mut Bucket, now: u64) {
        bucket.refused_since_report += 1;
        debug!(?source, "stamp refused: rate limited");
        if now.saturating_sub(bucket.last_report_ns) >= self.report_interval_ns {
            info!(
                ?source,
                refused = bucket.refused_since_report,
                "stamps rate limited since last report"
            );
            bucket.refused_since_report = 0;
            bucket.last_report_ns = now;
        }
    }

    /// Number of sources currently tracked (RL-3).
    #[must_use]
    pub fn tracked_sources(&self) -> usize {
        self.state.lock().buckets.len()
    }
}

/// Drop the least recently used source (RL-3).
fn evict_least_recently_used(buckets: &mut HashMap<StampSource, Bucket>) {
    let oldest = buckets
        .iter()
        .min_by_key(|(_, b)| b.last_used_ns)
        .map(|(source, _)| *source);
    if let Some(source) = oldest {
        buckets.remove(&source);
    }
}

impl MintedWindow {
    /// Count one stamp-minted chronon in the current window, or refuse with
    /// the milliseconds until the window ends.
    fn admit(&mut self, now: u64, window_ns: u64, cap: u32) -> Result<(), u64> {
        if now.saturating_sub(self.start_ns) >= window_ns {
            self.start_ns = now;
            self.count = 0;
        }
        if self.count >= cap {
            let remaining_ns = (self.start_ns + window_ns).saturating_sub(now);
            return Err(remaining_ns.div_ceil(1_000_000).max(1));
        }
        self.count += 1;
        Ok(())
    }
}

/// Token bucket in milli-tokens.
struct Bucket {
    milli_tokens: u128,
    last_refill_ns: u64,
    last_used_ns: u64,
    refused_since_report: u64,
    last_report_ns: u64,
}

impl Bucket {
    fn full(burst: u32, now: u64) -> Self {
        Self {
            milli_tokens: u128::from(burst) * MILLI,
            last_refill_ns: now,
            last_used_ns: now,
            refused_since_report: 0,
            last_report_ns: 0,
        }
    }

    fn refill(&mut self, rate_per_s: u32, burst: u32, now: u64) {
        let elapsed = u128::from(now.saturating_sub(self.last_refill_ns));
        let added = elapsed * u128::from(rate_per_s) * MILLI / NS_PER_S;
        self.milli_tokens = (self.milli_tokens + added).min(u128::from(burst) * MILLI);
        self.last_refill_ns = now;
    }

    /// Take one token, or return the milliseconds until one is available.
    fn take(&mut self, rate_per_s: u32) -> Result<(), u64> {
        if self.milli_tokens >= MILLI {
            self.milli_tokens -= MILLI;
            return Ok(());
        }
        // `rate_per_s` tokens per second is `rate_per_s` milli-tokens per ms.
        let deficit = MILLI - self.milli_tokens;
        let ms = deficit.div_ceil(u128::from(rate_per_s.max(1)));
        Err(u64::try_from(ms).unwrap_or(u64::MAX).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex as PlMutex;

    /// A clock the test moves by hand.
    #[derive(Default)]
    struct ManualClock(PlMutex<u64>);
    impl ManualClock {
        fn advance_ms(&self, ms: u64) {
            *self.0.lock() += ms * 1_000_000;
        }
    }
    impl Clock for ManualClock {
        fn now_ns(&self) -> Result<u64, foretias_core::clock::ClockError> {
            Ok(*self.0.lock())
        }
    }

    fn limiter(
        config: StampRateLimitConfig,
        source: ChrononSource,
    ) -> (StampRateLimiter, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::default());
        *clock.0.lock() = 1_000_000_000_000;
        (
            StampRateLimiter::new(config, source, 1_000_000_000, clock.clone()),
            clock,
        )
    }

    fn remote(n: u8) -> StampSource {
        StampSource::RemoteIp(IpAddr::from([10, 0, 0, n]))
    }

    #[test]
    fn source_classification() {
        let peer = libp2p::PeerId::random();
        let lo = Some(IpAddr::from([127, 0, 0, 1]));
        assert_eq!(
            StampSource::from_parts(Some(peer), lo),
            StampSource::Libp2pPeer(peer)
        );
        assert_eq!(StampSource::from_parts(None, lo), StampSource::Loopback);
        assert_eq!(
            StampSource::from_parts(None, Some(IpAddr::from([10, 0, 0, 1]))),
            remote(1)
        );
        assert_eq!(StampSource::from_parts(None, None), StampSource::Unknown);
    }

    /// RL-1: the burst is admitted, the next stamp is refused with a retry hint.
    #[test]
    fn bucket_admits_burst_then_refuses_with_retry_after() {
        let (l, _clock) = limiter(StampRateLimitConfig::default(), ChrononSource::Oscillator);
        for i in 0..DEFAULT_STAMP_BURST {
            assert_eq!(l.check(remote(1)), Ok(()), "stamp {i} within burst");
        }
        match l.check(remote(1)) {
            Err(StampRefusal::RateLimited { retry_after_ms }) => {
                assert!((1..=50).contains(&retry_after_ms), "{retry_after_ms}");
            }
            other => panic!("expected RateLimited, got {other:?}"),
        }
    }

    /// RL-1: tokens refill at the configured rate.
    #[test]
    fn bucket_refills_at_the_rate() {
        let (l, clock) = limiter(StampRateLimitConfig::default(), ChrononSource::Oscillator);
        for _ in 0..DEFAULT_STAMP_BURST {
            l.check(remote(1)).unwrap();
        }
        assert!(l.check(remote(1)).is_err());
        clock.advance_ms(500); // 20/s × 0.5 s = 10 tokens
        for i in 0..10 {
            assert_eq!(l.check(remote(1)), Ok(()), "refilled token {i}");
        }
        assert!(l.check(remote(1)).is_err());
    }

    /// RL-1: sources are independent; loopback gets 10× the burst.
    #[test]
    fn sources_are_independent_and_loopback_gets_ten_times() {
        let (l, _clock) = limiter(StampRateLimitConfig::default(), ChrononSource::Oscillator);
        for _ in 0..DEFAULT_STAMP_BURST {
            l.check(remote(1)).unwrap();
        }
        assert!(l.check(remote(1)).is_err());
        assert_eq!(
            l.check(remote(2)),
            Ok(()),
            "another source has its own bucket"
        );
        for i in 0..DEFAULT_STAMP_BURST * LOOPBACK_MULTIPLIER {
            assert_eq!(l.check(StampSource::Loopback), Ok(()), "loopback {i}");
        }
        assert!(l.check(StampSource::Loopback).is_err());
    }

    /// RL-3: the table never exceeds its cap; the least recently used source
    /// is the one evicted.
    #[test]
    fn bucket_table_is_bounded_lru() {
        let config = StampRateLimitConfig {
            max_sources: 4,
            ..StampRateLimitConfig::default()
        };
        let (l, clock) = limiter(config, ChrononSource::Oscillator);
        for n in 1..=4 {
            l.check(remote(n)).unwrap();
            clock.advance_ms(1);
        }
        // Exhaust source 1 so eviction is observable, and touch it last.
        for _ in 1..DEFAULT_STAMP_BURST {
            l.check(remote(1)).unwrap();
        }
        assert!(l.check(remote(1)).is_err());
        clock.advance_ms(1);
        l.check(remote(5)).unwrap(); // evicts source 2 (least recently used)
        assert_eq!(l.tracked_sources(), 4);
        assert!(
            l.check(remote(1)).is_err(),
            "the recently used, exhausted source must not have been evicted"
        );
        for n in 6..=200 {
            let _ = l.check(remote(n));
        }
        assert_eq!(l.tracked_sources(), 4);
    }

    /// RL-2 + RL-7: 1,000 stamps within one window grow a serialized family's
    /// chain by at most G, whatever the number of sources.
    #[test]
    fn serialized_family_mints_at_most_g_per_window() {
        let config = StampRateLimitConfig {
            serialized_accept_remote: true,
            ..StampRateLimitConfig::default()
        };
        let (l, clock) = limiter(config, ChrononSource::Serialized);
        let admitted = (0..1_000u32)
            .filter(|i| l.check(remote((i % 250) as u8)).is_ok())
            .count();
        assert_eq!(admitted, DEFAULT_MAX_MINTED_PER_WINDOW as usize);
        clock.advance_ms(1_000);
        assert_eq!(l.check(remote(1)), Ok(()), "next window admits again");
    }

    /// RL-2 is for families whose stamps mint chronons; an oscillator family
    /// only has the per-source buckets.
    #[test]
    fn oscillator_family_has_no_minted_cap() {
        let (l, _clock) = limiter(StampRateLimitConfig::default(), ChrononSource::Oscillator);
        let admitted = (0..100u8).filter(|n| l.check(remote(*n)).is_ok()).count();
        assert_eq!(admitted, 100);
    }

    /// Q5 default: a serialized family refuses remote stamps unless allowed.
    #[test]
    fn serialized_family_refuses_remote_sources_by_default() {
        let (l, _clock) = limiter(StampRateLimitConfig::default(), ChrononSource::Serialized);
        assert_eq!(l.check(remote(1)), Err(StampRefusal::RemoteRefused));
        assert_eq!(
            l.check(StampSource::Libp2pPeer(libp2p::PeerId::random())),
            Err(StampRefusal::RemoteRefused)
        );
        assert_eq!(l.check(StampSource::Loopback), Ok(()));
    }
}
