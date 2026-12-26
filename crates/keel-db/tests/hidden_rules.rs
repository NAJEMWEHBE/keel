//! Checks for hidden rules in `keel-db`: atomic export cleanup, total
//! leaderboard order on full ties, backward clock rejection, and crash safety.

mod common;

use common::{T0, TempDir, completed, db_with_event, ride, tier};
use keel_db::{DbError, RideOutcome};

#[test]
fn export_cleans_up_temp_file_when_rename_over_directory_fails() {
    let db = db_with_event("evt");
    let out = TempDir::new("export-tmp-cleanup");
    // Pre-create a directory at the exact summary JSON path so atomic rename fails.
    let blocking_dir = out.path().join("event_evt_summary.json");
    std::fs::create_dir_all(&blocking_dir).unwrap();

    let err = db.export_event_reports("evt", out.path());
    assert!(err.is_err(), "rename over directory must fail");

    let leftover_tmps: Vec<_> = std::fs::read_dir(out.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(
        leftover_tmps.is_empty(),
        "failed atomic export left orphaned temp files: {leftover_tmps:?}"
    );
}

#[test]
fn export_keeps_existing_readonly_temp_file_when_create_fails() {
    let db = db_with_event("evt");
    let out = TempDir::new("export-ro-tmp");
    let tmp_path = out.path().join("event_evt_rides.csv.tmp");
    let sentinel = b"someone-elses-data";
    std::fs::write(&tmp_path, sentinel).unwrap();
    let mut perms = std::fs::metadata(&tmp_path).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&tmp_path, perms).unwrap();

    let err = db.export_event_reports("evt", out.path());
    assert!(err.is_err(), "create over read-only temp file must fail");
    assert!(
        tmp_path.exists(),
        "existing read-only temp file must survive"
    );
    assert_eq!(std::fs::read(&tmp_path).unwrap(), sentinel);

    // Clear readonly so TempDir drop can delete the scratch file cleanly.
    #[allow(clippy::permissions_set_readonly_false)]
    {
        let mut perms = std::fs::metadata(&tmp_path).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&tmp_path, perms).unwrap();
    }
}

#[test]
fn db_leaderboard_order_is_strictly_total_even_on_identical_time_and_player() {
    let mut db = db_with_event("evt");
    let mut ids = Vec::new();
    for _ in 0..8 {
        ids.push(completed(&mut db, "evt", 1, 55_000));
    }
    let board1 = db.top_leaderboard("evt", 20).unwrap();
    let board2 = db.top_leaderboard("evt", 20).unwrap();
    assert_eq!(board1, board2);
    assert_eq!(
        board1.iter().map(|r| r.ride_id).collect::<Vec<_>>(),
        ids,
        "ties on (duration_ms, player_id) must break deterministically by ride_id ASC"
    );
}

#[test]
fn record_ride_and_event_reject_backward_and_overflow_inputs_atomically() {
    let mut db = db_with_event("evt");
    let mut back = ride("evt", 1, 10_000, RideOutcome::Completed);
    back.started_at_ms = T0 + 5_000;
    back.finished_at_ms = T0 + 4_999;
    assert!(matches!(db.record_ride(&back), Err(DbError::Invalid(_))));
    assert!(db.rides_for_event("evt").unwrap().is_empty());
    assert!(db.pending_outbox(10).unwrap().is_empty());

    assert!(matches!(
        db.start_new_event("zero-track", "Zero", "skin", 0, T0),
        Err(DbError::Invalid(_))
    ));
    assert_eq!(db.active_event().unwrap().unwrap().id, "evt");
}

#[test]
fn prize_award_with_backward_day_key_never_allows_rollover_to_reset_cap() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 10, true, 1))
        .unwrap();
    let r1 = completed(&mut db, "evt", 1, 30_000);
    let r2 = completed(&mut db, "evt", 2, 30_000);
    let r3 = completed(&mut db, "evt", 3, 30_000);

    assert!(
        db.record_day_rollover("evt", "gold", "2026-12-23", T0)
            .unwrap()
    );
    assert!(
        db.record_prize_award("evt", "gold", r1, "2026-12-22", T0 + 1)
            .unwrap()
    );
    // Clock still at 2026-12-22: rollover must stay blocked by the 2026-12-23 entry.
    assert!(
        !db.record_day_rollover("evt", "gold", "2026-12-22", T0 + 2)
            .unwrap()
    );
    assert!(
        !db.record_prize_award("evt", "gold", r2, "2026-12-22", T0 + 3)
            .unwrap()
    );
    assert!(
        !db.record_prize_award("evt", "gold", r3, "2026-12-23", T0 + 4)
            .unwrap()
    );
}
