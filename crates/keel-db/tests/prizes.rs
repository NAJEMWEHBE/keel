mod common;

use common::{T0, TempDir, completed, db_with_event, ride, tier};
use keel_core::PrizeSlot;
use keel_db::{DbError, JournalAction, KeelDb, RideOutcome};

const DAY1: &str = "2026-12-21";
const DAY2: &str = "2026-12-22";

#[test]
fn fresh_tier_replays_to_its_start_state() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 5, true, 2))
        .unwrap();
    assert_eq!(
        db.replay_prize_slot("evt", "gold").unwrap(),
        PrizeSlot::new(5, true, 2)
    );
    assert!(matches!(
        db.replay_prize_slot("evt", "missing"),
        Err(DbError::NotFound(_))
    ));
}

#[test]
fn stock_exhaustion_stops_awards() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 2, false, 0))
        .unwrap();
    let mut wins = 0;
    for p in 1..=5 {
        let ride_id = completed(&mut db, "evt", p, 60_000);
        if db
            .record_prize_award("evt", "gold", ride_id, DAY1, T0 + p)
            .unwrap()
        {
            wins += 1;
        }
    }
    assert_eq!(wins, 2);
    let slot = db.replay_prize_slot("evt", "gold").unwrap();
    assert_eq!(slot.stock, 0);
    assert_eq!(slot.won_today, 2);
    assert_eq!(db.prize_journal("evt", "gold").unwrap().len(), 2);
}

#[test]
fn daily_cap_blocks_then_rollover_reopens_awards() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "silver", 10, true, 2))
        .unwrap();
    let r1 = completed(&mut db, "evt", 1, 60_000);
    let r2 = completed(&mut db, "evt", 2, 60_000);
    let r3 = completed(&mut db, "evt", 3, 60_000);
    assert!(
        db.record_prize_award("evt", "silver", r1, DAY1, T0)
            .unwrap()
    );
    assert!(
        db.record_prize_award("evt", "silver", r2, DAY1, T0)
            .unwrap()
    );
    assert!(
        !db.record_prize_award("evt", "silver", r3, DAY1, T0)
            .unwrap(),
        "cap of 2 reached"
    );

    assert!(
        db.record_day_rollover("evt", "silver", DAY2, T0 + 86_400_000)
            .unwrap()
    );
    let slot = db.replay_prize_slot("evt", "silver").unwrap();
    assert_eq!((slot.stock, slot.won_today), (8, 0));
    assert!(
        db.record_prize_award("evt", "silver", r3, DAY2, T0 + 86_400_001)
            .unwrap()
    );

    let journal = db.prize_journal("evt", "silver").unwrap();
    let actions: Vec<_> = journal.iter().map(|j| j.action).collect();
    assert_eq!(
        actions,
        vec![
            JournalAction::Award,
            JournalAction::Award,
            JournalAction::Rollover,
            JournalAction::Award
        ]
    );
    assert_eq!(journal[2].delta_stock, 0);
    assert_eq!(journal[2].won_today_after, 0);
}

#[test]
fn rollover_for_a_day_already_counted_is_a_no_op() {
    // A kiosk that calls rollover on every boot must never reset today's cap.
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "silver", 10, true, 1))
        .unwrap();
    let r1 = completed(&mut db, "evt", 1, 60_000);
    let r2 = completed(&mut db, "evt", 2, 60_000);
    assert!(
        db.record_prize_award("evt", "silver", r1, DAY1, T0)
            .unwrap()
    );
    assert!(
        !db.record_day_rollover("evt", "silver", DAY1, T0 + 1)
            .unwrap()
    );
    assert!(
        !db.record_prize_award("evt", "silver", r2, DAY1, T0 + 2)
            .unwrap()
    );

    assert!(
        db.record_day_rollover("evt", "silver", DAY2, T0 + 3)
            .unwrap()
    );
    assert!(
        !db.record_day_rollover("evt", "silver", DAY2, T0 + 4)
            .unwrap()
    );
    assert!(
        db.record_prize_award("evt", "silver", r2, DAY2, T0 + 5)
            .unwrap()
    );
}

#[test]
fn restock_refills_to_start_stock_and_keeps_todays_wins() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 3, true, 5))
        .unwrap();
    for p in 1..=3 {
        let id = completed(&mut db, "evt", p, 60_000);
        assert!(db.record_prize_award("evt", "gold", id, DAY1, T0).unwrap());
    }
    let id = completed(&mut db, "evt", 4, 60_000);
    assert!(!db.record_prize_award("evt", "gold", id, DAY1, T0).unwrap());

    let slot = db.record_restock("evt", "gold", DAY1, T0 + 10).unwrap();
    assert_eq!((slot.stock, slot.start_stock, slot.won_today), (3, 3, 3));
    let last = db.prize_journal("evt", "gold").unwrap().pop().unwrap();
    assert_eq!(last.action, JournalAction::Restock);
    assert_eq!((last.delta_stock, last.stock_after), (3, 3));
    assert!(
        db.record_prize_award("evt", "gold", id, DAY1, T0 + 11)
            .unwrap()
    );
}

#[test]
fn replay_restores_exact_slot_after_reopening_the_file() {
    let dir = TempDir::new("replay");
    let expected;
    {
        let mut db = KeelDb::open(&dir.db_path()).unwrap();
        db.start_new_event("evt", "E", "default-abyss", 1_200_000, T0)
            .unwrap();
        db.upsert_prize_tier(&tier("evt", "gold", 4, true, 3))
            .unwrap();
        let mut model = PrizeSlot::new(4, true, 3);
        for p in 1..=4 {
            let id = completed(&mut db, "evt", p, 60_000);
            let won = db
                .record_prize_award("evt", "gold", id, DAY1, T0 + p)
                .unwrap();
            assert_eq!(won, model.try_award(true));
        }
        db.record_day_rollover("evt", "gold", DAY2, T0 + 100)
            .unwrap();
        model.day_rollover();
        let id = completed(&mut db, "evt", 5, 60_000);
        assert_eq!(
            db.record_prize_award("evt", "gold", id, DAY2, T0 + 101)
                .unwrap(),
            model.try_award(true)
        );
        expected = model;
        // Dropped without any explicit close: simulates the process dying.
    }
    let db = KeelDb::open(&dir.db_path()).unwrap();
    assert_eq!(db.replay_prize_slot("evt", "gold").unwrap(), expected);
    assert_eq!(expected.stock, 0);
    assert_eq!(expected.won_today, 1);
}

#[test]
fn duplicate_ride_id_never_double_awards() {
    let dir = TempDir::new("double-award");
    {
        let mut db = KeelDb::open(&dir.db_path()).unwrap();
        db.start_new_event("evt", "E", "default-abyss", 1_200_000, T0)
            .unwrap();
        db.upsert_prize_tier(&tier("evt", "gold", 5, false, 0))
            .unwrap();
        db.upsert_prize_tier(&tier("evt", "silver", 5, false, 0))
            .unwrap();
        let id = completed(&mut db, "evt", 1, 60_000);
        assert!(db.record_prize_award("evt", "gold", id, DAY1, T0).unwrap());
        // A retry of the same ride, on the same or another tier, awards nothing.
        assert!(
            !db.record_prize_award("evt", "gold", id, DAY1, T0 + 1)
                .unwrap()
        );
        assert!(
            !db.record_prize_award("evt", "silver", id, DAY1, T0 + 2)
                .unwrap()
        );
        assert_eq!(db.replay_prize_slot("evt", "gold").unwrap().stock, 4);
        assert_eq!(db.replay_prize_slot("evt", "silver").unwrap().stock, 5);
        let award = db
            .prize_award_for_ride(id)
            .unwrap()
            .expect("award is queryable");
        assert_eq!(award.tier_id, "gold");
    }
    // The UNIQUE(ride_id) constraint holds even for writers that bypass the API.
    let raw = rusqlite::Connection::open(dir.db_path()).unwrap();
    let err = raw
        .execute(
            "INSERT INTO prize_journal(event_id, tier_id, ride_id, action, delta_stock,
                 stock_after, won_today_after, day_key, created_at_ms)
             SELECT event_id, tier_id, ride_id, 'award', -1, 3, 2, day_key, 0
             FROM prize_journal WHERE action = 'award'",
            [],
        )
        .unwrap_err();
    assert!(err.to_string().contains("UNIQUE"), "got: {err}");
}

#[test]
fn awards_require_a_completed_qualifying_ride_of_the_same_event() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 5, false, 0))
        .unwrap(); // max 90 s
    let slow = completed(&mut db, "evt", 1, 90_001);
    let abandoned = db
        .record_ride(&ride("evt", 2, 30_000, RideOutcome::Abandoned))
        .unwrap();
    let exact = completed(&mut db, "evt", 3, 90_000);
    assert!(
        !db.record_prize_award("evt", "gold", slow, DAY1, T0)
            .unwrap()
    );
    assert!(
        !db.record_prize_award("evt", "gold", abandoned, DAY1, T0)
            .unwrap()
    );
    assert!(
        db.record_prize_award("evt", "gold", exact, DAY1, T0)
            .unwrap()
    );
    assert!(matches!(
        db.record_prize_award("evt", "gold", 9_999, DAY1, T0),
        Err(DbError::NotFound(_))
    ));

    db.start_new_event("evt-2", "Next", "default-abyss", 1_200_000, T0 + 5)
        .unwrap();
    db.upsert_prize_tier(&tier("evt-2", "gold", 5, false, 0))
        .unwrap();
    let other = completed(&mut db, "evt", 4, 10_000);
    assert!(matches!(
        db.record_prize_award("evt-2", "gold", other, DAY1, T0),
        Err(DbError::Invalid(_))
    ));
    assert_eq!(db.replay_prize_slot("evt", "gold").unwrap().stock, 4);
}

#[test]
fn upsert_tier_enforces_the_protocol_valid_init_caps() {
    let mut db = db_with_event("evt");
    let cap = keel_core::brain::MAX_PRIZE_COUNT;
    db.upsert_prize_tier(&tier("evt", "edge", cap, true, cap)).unwrap();
    assert!(matches!(
        db.upsert_prize_tier(&tier("evt", "stock", cap + 1, false, 0)),
        Err(DbError::Invalid(_))
    ));
    assert!(matches!(
        db.upsert_prize_tier(&tier("evt", "limit", 5, true, cap + 1)),
        Err(DbError::Invalid(_))
    ));
    let ids: Vec<String> = db.prize_tiers("evt").unwrap().into_iter().map(|t| t.id).collect();
    assert_eq!(ids, ["edge"], "rejected tiers write nothing");
}

#[test]
fn upsert_tier_refuses_changes_that_break_proved_invariants() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 5, true, 3))
        .unwrap();
    for p in 1..=2 {
        let id = completed(&mut db, "evt", p, 60_000);
        assert!(db.record_prize_award("evt", "gold", id, DAY1, T0).unwrap());
    }
    // stock is 3, won_today is 2.
    assert!(matches!(
        db.upsert_prize_tier(&tier("evt", "gold", 2, true, 3)),
        Err(DbError::Invalid(_))
    ));
    assert!(matches!(
        db.upsert_prize_tier(&tier("evt", "gold", 5, true, 1)),
        Err(DbError::Invalid(_))
    ));
    // Label and limit changes that keep the invariants are fine.
    let mut renamed = tier("evt", "gold", 8, true, 4);
    renamed.label_en = "Gold Medal".into();
    db.upsert_prize_tier(&renamed).unwrap();
    let slot = db.replay_prize_slot("evt", "gold").unwrap();
    assert_eq!(
        (slot.stock, slot.start_stock, slot.day_limit, slot.won_today),
        (3, 8, 4, 2)
    );
    assert_eq!(db.prize_tiers("evt").unwrap()[0].label_en, "Gold Medal");
}

#[test]
fn journal_mirrors_keel_core_prize_slot_over_a_long_random_run() {
    let dir = TempDir::new("mirror");
    let mut db = KeelDb::open(&dir.db_path()).unwrap();
    db.start_new_event("evt", "E", "default-abyss", 1_200_000, T0)
        .unwrap();
    db.upsert_prize_tier(&tier("evt", "gold", 7, true, 3))
        .unwrap();
    let mut model = PrizeSlot::new(7, true, 3);
    let mut seed: u64 = 0x5eed_cafe;
    let mut day = 0u64;
    // Valid, strictly increasing YYYY-MM-DD keys (28 days a month keeps it simple).
    let day_key_of = |d: u64| {
        assert!(
            d < 12 * 28,
            "the run needs more prize days than the key helper covers"
        );
        format!("2027-{:02}-{:02}", 1 + d / 28, 1 + d % 28)
    };
    for step in 0..600u64 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let roll = (seed >> 33) % 100;
        let now = T0 + step;
        if roll < 80 {
            let id = completed(&mut db, "evt", step + 1, 60_000);
            let day_key = day_key_of(day);
            assert_eq!(
                db.record_prize_award("evt", "gold", id, &day_key, now)
                    .unwrap(),
                model.try_award(true),
                "award mismatch at step {step}"
            );
        } else if roll < 92 {
            day += 1;
            assert!(
                db.record_day_rollover("evt", "gold", &day_key_of(day), now)
                    .unwrap()
            );
            model.day_rollover();
        } else {
            db.record_restock("evt", "gold", &day_key_of(day), now)
                .unwrap();
            model.refill_stock();
        }
        if step % 50 == 0 {
            // Periodically reopen the file, as a reboot would.
            drop(db);
            db = KeelDb::open(&dir.db_path()).unwrap();
        }
        assert_eq!(
            db.replay_prize_slot("evt", "gold").unwrap(),
            model,
            "step {step}"
        );
    }
}

#[test]
fn backward_clock_jump_never_resets_the_daily_cap() {
    // A kiosk clock that jumps back a day must not reopen a cap that is full.
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "silver", 10, true, 1))
        .unwrap();
    let r1 = completed(&mut db, "evt", 1, 60_000);
    let r2 = completed(&mut db, "evt", 2, 60_000);
    let r3 = completed(&mut db, "evt", 3, 60_000);
    assert!(db.record_day_rollover("evt", "silver", DAY2, T0).unwrap());
    assert!(
        db.record_prize_award("evt", "silver", r1, DAY2, T0 + 1)
            .unwrap()
    );
    // DAY1 was never seen, but it is earlier than DAY2: no reset.
    assert!(
        !db.record_day_rollover("evt", "silver", DAY1, T0 + 2)
            .unwrap(),
        "an earlier day key must be a no-op"
    );
    let slot = db.replay_prize_slot("evt", "silver").unwrap();
    assert_eq!((slot.stock, slot.won_today), (9, 1));
    assert!(
        !db.record_prize_award("evt", "silver", r2, DAY2, T0 + 3)
            .unwrap(),
        "cap of 1 still holds after the clock jumped back"
    );
    assert_eq!(db.prize_journal("evt", "silver").unwrap().len(), 2);

    // The same holds when today's count came only from awards, no rollover.
    db.upsert_prize_tier(&tier("evt", "bronze", 10, true, 1))
        .unwrap();
    assert!(
        db.record_prize_award("evt", "bronze", r3, DAY2, T0 + 4)
            .unwrap()
    );
    assert!(
        !db.record_day_rollover("evt", "bronze", DAY1, T0 + 5)
            .unwrap()
    );
    assert_eq!(db.replay_prize_slot("evt", "bronze").unwrap().won_today, 1);

    // Moving forward again still works.
    assert!(
        db.record_day_rollover("evt", "silver", "2026-12-23", T0 + 6)
            .unwrap()
    );
    assert!(
        db.record_prize_award("evt", "silver", r2, "2026-12-23", T0 + 7)
            .unwrap()
    );
}

#[test]
fn malformed_day_keys_are_rejected_without_writing() {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 5, true, 2))
        .unwrap();
    let id = completed(&mut db, "evt", 1, 60_000);
    let bad = [
        "",
        "   ",
        "day-1",
        "2026-1-01",
        "2026/12/21",
        "20261221",
        "2026-12-21 ",
        " 2026-12-21",
        "2026-00-10",
        "2026-13-01",
        "2026-12-00",
        "2026-12-32",
        "2026-02-29",
        "2026-04-31",
        "\u{0662}\u{0660}\u{0662}\u{0666}-12-21",
    ];
    for key in bad {
        assert!(
            matches!(
                db.record_day_rollover("evt", "gold", key, T0),
                Err(DbError::Invalid(_))
            ),
            "rollover accepted {key:?}"
        );
        assert!(
            matches!(
                db.record_prize_award("evt", "gold", id, key, T0),
                Err(DbError::Invalid(_))
            ),
            "award accepted {key:?}"
        );
        assert!(
            matches!(
                db.record_restock("evt", "gold", key, T0),
                Err(DbError::Invalid(_))
            ),
            "restock accepted {key:?}"
        );
    }
    assert!(db.prize_journal("evt", "gold").unwrap().is_empty());
    // A leap day is a real date.
    assert!(
        db.record_day_rollover("evt", "gold", "2028-02-29", T0)
            .unwrap()
    );
}

#[test]
fn journal_schema_rejects_inconsistent_rows_from_raw_writers() {
    let dir = TempDir::new("journal-checks");
    let ride_id;
    {
        let mut db = KeelDb::open(&dir.db_path()).unwrap();
        db.start_new_event("evt", "E", "default-abyss", 1_200_000, T0)
            .unwrap();
        db.upsert_prize_tier(&tier("evt", "gold", 5, true, 2))
            .unwrap();
        ride_id = completed(&mut db, "evt", 1, 60_000);
    }
    let raw = rusqlite::Connection::open(dir.db_path()).unwrap();
    raw.pragma_update(None, "foreign_keys", "ON").unwrap();
    let insert = |ride: Option<i64>, action: &str, stock_after: i64, won_after: i64| {
        raw.execute(
            "INSERT INTO prize_journal(event_id, tier_id, ride_id, action, delta_stock,
                 stock_after, won_today_after, day_key, created_at_ms)
             VALUES ('evt', 'gold', ?1, ?2, 0, ?3, ?4, '2026-12-21', 0)",
            rusqlite::params![ride, action, stock_after, won_after],
        )
    };
    let err = insert(Some(9_999), "award", 4, 1).unwrap_err();
    assert!(err.to_string().contains("FOREIGN KEY"), "bogus ride: {err}");
    let err = insert(Some(ride_id), "rollover", 5, 0).unwrap_err();
    assert!(
        err.to_string().contains("CHECK"),
        "rollover with ride: {err}"
    );
    let err = insert(Some(ride_id), "restock", 5, 0).unwrap_err();
    assert!(
        err.to_string().contains("CHECK"),
        "restock with ride: {err}"
    );
    let err = insert(None, "award", 4, 1).unwrap_err();
    assert!(
        err.to_string().contains("CHECK"),
        "award without ride: {err}"
    );
    let err = insert(None, "rollover", -1, 0).unwrap_err();
    assert!(err.to_string().contains("CHECK"), "negative stock: {err}");
    let err = insert(None, "rollover", 5, -1).unwrap_err();
    assert!(err.to_string().contains("CHECK"), "negative wins: {err}");
    // Consistent rows still go in.
    insert(None, "rollover", 5, 0).unwrap();
    insert(Some(ride_id), "award", 4, 1).unwrap();
}
