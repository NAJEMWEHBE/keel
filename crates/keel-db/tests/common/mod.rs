#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use keel_db::{KeelDb, NewRide, PrizeTier, RideOutcome};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A unique scratch directory under the system temp folder, removed on drop.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "keel-db-test-{tag}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn db_path(&self) -> PathBuf {
        self.path.join("keel.sqlite3")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub const T0: u64 = 1_766_300_400_000;
pub const HOUR: u64 = 3_600_000;

pub fn ride(event_id: &str, player_id: u64, duration_ms: u64, outcome: RideOutcome) -> NewRide {
    NewRide {
        event_id: event_id.to_string(),
        player_id,
        skin_id: "default-abyss".to_string(),
        duration_ms,
        avg_rpm_x10: 750,
        peak_rpm_x10: 980,
        peak_kmh_x10: 612,
        boosts_used: 1,
        outcome,
        started_at_ms: T0 + player_id * 1_000,
        finished_at_ms: T0 + player_id * 1_000 + duration_ms,
    }
}

pub fn tier(
    event_id: &str,
    id: &str,
    start_stock: u64,
    has_cap: bool,
    day_limit: u64,
) -> PrizeTier {
    PrizeTier {
        event_id: event_id.to_string(),
        id: id.to_string(),
        label_en: format!("Tier {id}"),
        label_ar: format!("الفئة {id}"),
        max_time_ms: 90_000,
        start_stock,
        has_cap,
        day_limit,
    }
}

pub fn db_with_event(event_id: &str) -> KeelDb {
    let mut db = KeelDb::open_in_memory().expect("open in memory");
    db.start_new_event(event_id, "Launch Night", "default-abyss", 1_200_000, T0)
        .expect("start event");
    db
}

/// Records a completed ride and returns its id.
pub fn completed(db: &mut KeelDb, event_id: &str, player_id: u64, duration_ms: u64) -> i64 {
    db.record_ride(&ride(
        event_id,
        player_id,
        duration_ms,
        RideOutcome::Completed,
    ))
    .expect("record ride")
}
