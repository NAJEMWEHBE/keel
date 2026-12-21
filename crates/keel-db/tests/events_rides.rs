mod common;

use common::{T0, TempDir, completed, db_with_event, ride};
use keel_db::{DbError, EventStats, KeelDb, RideOutcome};

#[test]
fn file_db_opens_with_crash_safe_pragmas() {
    let dir = TempDir::new("pragmas");
    let db = KeelDb::open(&dir.db_path()).unwrap();
    let p = db.pragmas().unwrap();
    assert_eq!(p.journal_mode, "wal");
    assert_eq!(p.synchronous, 2, "synchronous must be FULL (2)");
    assert!(p.foreign_keys);
    assert_eq!(p.busy_timeout_ms, 5_000);
    assert_eq!(p.wal_autocheckpoint, 100);
    assert_eq!(p.user_version, keel_db::SCHEMA_VERSION);
}

#[test]
fn reopening_an_existing_file_keeps_schema_and_data() {
    let dir = TempDir::new("reopen");
    {
        let mut db = KeelDb::open(&dir.db_path()).unwrap();
        db.start_new_event("evt-1", "Night One", "default-abyss", 900_000, T0)
            .unwrap();
    }
    let db = KeelDb::open(&dir.db_path()).unwrap();
    let active = db
        .active_event()
        .unwrap()
        .expect("active event survives reopen");
    assert_eq!(active.id, "evt-1");
    assert_eq!(active.track_length_mm, 900_000);
}

#[test]
fn start_new_event_archives_previous_and_keeps_single_active() {
    let mut db = db_with_event("evt-a");
    db.start_new_event("evt-b", "Night Two", "default-abyss", 1_200_000, T0 + 50)
        .unwrap();
    db.start_new_event("evt-c", "Night Three", "default-abyss", 1_200_000, T0 + 90)
        .unwrap();

    let events = db.list_events().unwrap();
    assert_eq!(events.len(), 3, "past events are never deleted");
    let active: Vec<_> = events.iter().filter(|e| e.is_active).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, "evt-c");
    assert_eq!(active[0].archived_at_ms, None);

    let a = db.get_event("evt-a").unwrap().unwrap();
    assert!(!a.is_active);
    assert_eq!(a.archived_at_ms, Some(T0 + 50));
    let b = db.get_event("evt-b").unwrap().unwrap();
    assert_eq!(b.archived_at_ms, Some(T0 + 90));
}

#[test]
fn partial_unique_index_rejects_a_second_active_event_at_the_sql_level() {
    let dir = TempDir::new("single-active");
    {
        let mut db = KeelDb::open(&dir.db_path()).unwrap();
        db.start_new_event("evt-a", "A", "default-abyss", 1_000, T0)
            .unwrap();
    }
    let raw = rusqlite::Connection::open(dir.db_path()).unwrap();
    let err = raw
        .execute(
            "INSERT INTO events(id, name, skin_id, track_length_mm, is_active, created_at_ms)
             VALUES ('evt-rogue', 'Rogue', 'x', 1, 1, 0)",
            [],
        )
        .unwrap_err();
    assert!(err.to_string().contains("UNIQUE"), "got: {err}");
}

#[test]
fn duplicate_event_id_rolls_back_and_keeps_current_event_active() {
    let mut db = db_with_event("evt-a");
    db.start_new_event("evt-b", "B", "default-abyss", 1_000, T0 + 1)
        .unwrap();
    // Re-using an old id must fail without archiving the current event.
    assert!(
        db.start_new_event("evt-a", "A again", "default-abyss", 1_000, T0 + 2)
            .is_err()
    );
    let active = db.active_event().unwrap().unwrap();
    assert_eq!(active.id, "evt-b");
    assert_eq!(active.archived_at_ms, None);
}

#[test]
fn archiving_preserves_old_rides_and_leaderboard_history() {
    let mut db = db_with_event("evt-old");
    completed(&mut db, "evt-old", 1, 61_000);
    completed(&mut db, "evt-old", 2, 59_000);
    db.start_new_event("evt-new", "New", "default-abyss", 1_200_000, T0 + 10)
        .unwrap();
    completed(&mut db, "evt-new", 1, 70_000);

    let old = db.top_leaderboard("evt-old", 10).unwrap();
    assert_eq!(old.len(), 2);
    assert_eq!(old[0].player_id, 2);
    assert_eq!(db.rides_for_event("evt-old").unwrap().len(), 2);
    let new = db.top_leaderboard("evt-new", 10).unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].duration_ms, 70_000);
}

#[test]
fn leaderboard_sorts_by_time_breaks_ties_by_player_and_skips_abandoned() {
    let mut db = db_with_event("evt");
    completed(&mut db, "evt", 5, 62_000);
    completed(&mut db, "evt", 3, 58_000);
    completed(&mut db, "evt", 9, 58_000);
    completed(&mut db, "evt", 2, 58_000);
    // Abandoned rides never rank, even with the fastest time.
    db.record_ride(&ride("evt", 7, 1_000, RideOutcome::Abandoned))
        .unwrap();

    let rows = db.top_leaderboard("evt", 10).unwrap();
    let order: Vec<(u64, u64)> = rows.iter().map(|r| (r.player_id, r.duration_ms)).collect();
    assert_eq!(
        order,
        vec![(2, 58_000), (3, 58_000), (9, 58_000), (5, 62_000)]
    );
    let ranks: Vec<u32> = rows.iter().map(|r| r.rank).collect();
    assert_eq!(ranks, vec![1, 2, 3, 4]);
    assert!(rows.iter().all(|r| r.player_id != 7));
}

#[test]
fn leaderboard_respects_limit_and_matches_keel_core_ordering() {
    let mut db = db_with_event("evt");
    let mut engine_board = Vec::new();
    for p in 1..=25u64 {
        let t = 50_000 + (p * 7_919) % 13 * 1_000;
        completed(&mut db, "evt", p, t);
        engine_board.push(keel_core::LeaderboardEntry {
            player_id: p,
            time_ms: t,
        });
    }
    engine_board.sort_by(|a, b| {
        a.time_ms
            .cmp(&b.time_ms)
            .then(a.player_id.cmp(&b.player_id))
    });
    engine_board.truncate(keel_core::brain::LEADERBOARD_LIMIT);

    let rows = db
        .top_leaderboard("evt", keel_core::brain::LEADERBOARD_LIMIT)
        .unwrap();
    let got: Vec<_> = rows
        .iter()
        .map(|r| keel_core::LeaderboardEntry {
            player_id: r.player_id,
            time_ms: r.duration_ms,
        })
        .collect();
    assert_eq!(got, engine_board);
    assert!(db.top_leaderboard("evt", 0).unwrap().is_empty());
}

#[test]
fn record_ride_rejects_bad_input_without_writing() {
    let mut db = db_with_event("evt");
    let mut bad = ride("evt", 1, 60_000, RideOutcome::Completed);
    bad.finished_at_ms = bad.started_at_ms - 1;
    assert!(matches!(db.record_ride(&bad), Err(DbError::Invalid(_))));

    let missing_event = ride("no-such-event", 1, 60_000, RideOutcome::Completed);
    assert!(db.record_ride(&missing_event).is_err());

    let mut huge = ride("evt", 1, 60_000, RideOutcome::Completed);
    huge.player_id = u64::MAX;
    assert!(db.record_ride(&huge).is_err());

    assert!(db.rides_for_event("evt").unwrap().is_empty());
    assert!(db.pending_outbox(100).unwrap().is_empty());
}

#[test]
fn event_stats_count_completed_rides_best_time_and_next_player() {
    let mut db = db_with_event("evt");
    assert_eq!(
        db.event_stats("evt").unwrap(),
        EventStats { completed_rides: 0, abandoned_rides: 0, best_time_ms: 0, next_player_id: 1 }
    );
    completed(&mut db, "evt", 1, 70_000);
    completed(&mut db, "evt", 2, 55_000);
    db.record_ride(&ride("evt", 3, 9_000, RideOutcome::Abandoned)).unwrap();
    completed(&mut db, "evt", 3, 61_000);
    db.start_new_event("evt-2", "Night Two", "default-abyss", 1_200_000, T0 + 5).unwrap();
    completed(&mut db, "evt-2", 1, 40_000);

    assert_eq!(
        db.event_stats("evt").unwrap(),
        EventStats { completed_rides: 3, abandoned_rides: 1, best_time_ms: 55_000, next_player_id: 4 }
    );
    assert_eq!(db.event_stats("evt-2").unwrap().best_time_ms, 40_000);
    assert!(matches!(db.event_stats("missing"), Err(DbError::NotFound(_))));
}
