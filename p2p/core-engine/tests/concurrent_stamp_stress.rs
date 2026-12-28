//! Concurrent stamp stress test.
//!
//! Human definition (2026-12-28): "A Chronon has always been the smallest unit
//! of time for a time being. Between clock ticks, every single event is signed
//! to that chronon." N concurrent stamps between two clock ticks therefore all
//! share one chronon, their count is committed by the next record, and the
//! chain grows by clock ticks only (CHRONON_SYNCHRONICITY_SPEC §8.3 item 5).

use foretias_core::chronomatter::Chronomatter;
use foretias_core::crypto_server::{self, ForetiasCurve};
use foretias_core::foretias::callbacks::TickObserver;
use foretias_core::foretias::types::{Tbid, TickNumber};
use foretias_core::foretias::Calendar;
use foretias_core::foretias::ChrononRecord;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

struct StressObserver {
    last_tick: Arc<AtomicU64>,
    calendar: Arc<RwLock<Calendar>>,
}
impl TickObserver for StressObserver {
    fn on_tick_advance(
        &self,
        chronon_number: TickNumber,
        _public_key: &[u8],
        tick_record: &ChrononRecord,
    ) {
        self.last_tick.store(chronon_number.0, SeqCst);
        self.calendar.write().append(tick_record.clone()).unwrap();
    }
}

#[tokio::test]
async fn concurrent_stamps_between_two_ticks_share_one_chronon() {
    let last_tick = Arc::new(AtomicU64::new(0));
    let calendar = Arc::new(RwLock::new(Calendar::new(Tbid::from_raw([0u8; 96]), "")));
    let observer = Arc::new(StressObserver {
        last_tick: Arc::clone(&last_tick),
        calendar: Arc::clone(&calendar),
    });
    let crypto =
        Arc::from(crypto_server::new_software(ForetiasCurve::Ed25519).expect("crypto server"));
    let cm =
        Arc::new(Chronomatter::new(1_000_000_000, observer, crypto).expect("create Chronomatter"));
    calendar.write().set_tbid(cm.tbid());
    calendar.write().set_tbn(cm.tbn());

    cm.daemon_tick().expect("tick 1");

    let tasks = 16u64;
    let stamps_per_task = 100u64;

    let mut handles = Vec::new();
    for t in 0..tasks {
        let cm = Arc::clone(&cm);
        handles.push(tokio::spawn(async move {
            (0..stamps_per_task)
                .map(|i| cm.stamp(format!("msg-{t}-{i}").into_bytes(), "stress".to_string()))
                .collect::<Vec<_>>()
        }));
    }

    let mut chronons = Vec::new();
    for handle in handles {
        for r in handle.await.expect("task") {
            chronons.push(*r.expect("stamp succeeds").foretis().chronon_number());
        }
    }

    let total_stamps = tasks * stamps_per_task;
    assert_eq!(chronons.len() as u64, total_stamps);
    assert!(
        chronons.iter().all(|&c| c == 1),
        "every stamp is in chronon 1"
    );
    assert_eq!(cm.current_tick(), 1, "stamps never advance the chronon");

    cm.daemon_tick().expect("tick 2");
    let cal = calendar.read();
    assert_eq!(cal.ticks().len(), 2, "chain length = clock ticks");
    assert_eq!(
        *cal.ticks()[1].chronon_stamp_count(),
        total_stamps,
        "record 2 commits every stamp pen 1 signed"
    );
}
