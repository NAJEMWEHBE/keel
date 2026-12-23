//! Seeded property tests covering historical bugs in `keel-db`.

mod common;

use common::{T0, TempDir, completed, db_with_event, ride, tier};
use keel_db::{DbError, KeelDb, RideOutcome};

const SEED: u64 = 0x4b45_454c_db00_2026;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn range(&mut self, upper: u64) -> u64 {
        self.next_u64() % upper
    }
}

fn is_leap(year: u32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn fmt_day(y: u32, m: u32, d: u32) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

#[test]
fn prize_day_key_and_backward_clock_property() {
    let mut rng = Rng::new(SEED ^ 0x11);
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 1_000, true, 1)).unwrap();

    let mut valid_hits = 0usize;
    let mut invalid_hits = 0usize;
    let mut backward_noop_hits = 0usize;
    let mut forward_reset_hits = 0usize;
    let mut latest_day: Option<String> = None;
    let mut player = 1u64;

    for case in 0..400u64 {
        let key = if case % 3 == 0 {
            // Deliberately generate invalid dates (month 0/13, day 0/32, Feb 29 on non-leap, bad separators).
            let kind = rng.range(5);
            match kind {
                0 => format!("{:04}-{:02}-{:02}", 2026, [0, 13, 99][rng.range(3) as usize], 1),
                1 => format!("{:04}-{:02}-{:02}", 2026, 4, [0, 31, 32][rng.range(3) as usize]),
                2 => format!("{:04}-02-29", [1900, 2025, 2026, 2100][rng.range(4) as usize]),
                3 => "2026-12-21 ".into(),
                _ => "2026/12/21".into(),
            }
        } else {
            let y = 2000 + rng.range(101) as u32;
            let m = 1 + rng.range(12) as u32;
            let dim = match m {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                _ => if is_leap(y) { 29 } else { 28 },
            };
            let d = 1 + rng.range(dim as u64) as u32;
            fmt_day(y, m, d)
        };

        let is_valid = key.len() == 10
            && key.as_bytes()[4] == b'-'
            && key.as_bytes()[7] == b'-'
            && key.bytes().enumerate().all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
            && {
                let y: u32 = key[0..4].parse().unwrap();
                let m: u32 = key[5..7].parse().unwrap();
                let d: u32 = key[8..10].parse().unwrap();
                let dim = match m {
                    1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                    4 | 6 | 9 | 11 => 30,
                    2 if is_leap(y) => 29,
                    2 => 28,
                    _ => 0,
                };
                d >= 1 && d <= dim
            };

        let res = db.record_day_rollover("evt", "gold", &key, T0 + case);
        if !is_valid {
            invalid_hits += 1;
            assert!(
                matches!(res, Err(DbError::Invalid(_))),
                "seed={SEED:#x} case={case} invalid day_key={key:?} accepted: {res:?}"
            );
            continue;
        }
        valid_hits += 1;
        let rolled = res.unwrap();
        let should_roll = latest_day.as_deref().is_none_or(|prev| key.as_str() > prev);
        assert_eq!(
            rolled, should_roll,
            "seed={SEED:#x} case={case} key={key:?} latest={latest_day:?} rolled={rolled}"
        );
        if should_roll {
            forward_reset_hits += 1;
            latest_day = Some(key.clone());
            // Fill the daily cap of 1 right away so any future backward jump is proven not to reset it.
            let rid = completed(&mut db, "evt", player, 30_000);
            player += 1;
            assert!(db.record_prize_award("evt", "gold", rid, &key, T0 + case).unwrap());
        } else {
            backward_noop_hits += 1;
            let rid = completed(&mut db, "evt", player, 30_000);
            player += 1;
            assert!(
                !db.record_prize_award("evt", "gold", rid, &key, T0 + case).unwrap(),
                "seed={SEED:#x} case={case} backward key={key:?} reopened cap after {latest_day:?}"
            );
        }
    }

    assert!(invalid_hits > 80, "invalid_hits={invalid_hits}");
    assert!(valid_hits > 200, "valid_hits={valid_hits}");
    assert!(forward_reset_hits > 3, "forward_reset_hits={forward_reset_hits}");
    assert!(backward_noop_hits > 100, "backward_noop_hits={backward_noop_hits}");
}

#[test]
fn csv_formula_lead_and_safe_file_id_property() {
    let mut rng = Rng::new(SEED ^ 0x12);
    let leads = ['=', '+', '-', '@', '\t', '\r', '\n', '\u{FF1D}', '\u{FF0B}', '\u{FF0D}', '\u{FF20}'];
    let mut formula_hits = 0usize;
    let mut case_diff_hits = 0usize;
    let out_dir = TempDir::new("prop-export");

    for case in 0..80u64 {
        let lead = leads[rng.range(leads.len() as u64) as usize];
        let payload = format!("{lead}SUM(A{case}),\"x\"");
        let eid = format!("evt-{case}");
        let mut db = KeelDb::open_in_memory().unwrap();
        db.start_new_event(&eid, "Test", "skin", 1_000, T0).unwrap();
        let mut r = ride(&eid, 1, 50_000, RideOutcome::Completed);
        r.skin_id = payload.clone();
        db.record_ride(&r).unwrap();
        let paths = db.export_event_reports(&eid, out_dir.path()).unwrap();
        let csv = std::fs::read_to_string(&paths.rides_csv).unwrap();
        formula_hits += 1;
        // Every exported skin_id cell starts with an RFC 4180 quote (when special) and a neutralizing apostrophe.
        assert!(
            csv.contains(&format!("\"'{}", payload.replace('"', "\"\""))),
            "seed={SEED:#x} case={case} lead={lead:?} not neutralized in csv: {csv}"
        );
    }

    // Distinct IDs differing only in case must map to distinct lowercased file names.
    for case in 0..40u64 {
        let lower = format!("ev{case}ab");
        let upper = format!("ev{case}Ab");
        let mut db = KeelDb::open_in_memory().unwrap();
        db.start_new_event(&lower, "L", "skin", 1_000, T0).unwrap();
        db.start_new_event(&upper, "U", "skin", 1_000, T0 + 1).unwrap();
        let pl = db.export_event_reports(&lower, out_dir.path()).unwrap();
        let pu = db.export_event_reports(&upper, out_dir.path()).unwrap();
        case_diff_hits += 1;
        assert_ne!(
            pl.summary_json.to_string_lossy().to_ascii_lowercase(),
            pu.summary_json.to_string_lossy().to_ascii_lowercase(),
            "seed={SEED:#x} case={case} case collision for {lower:?} vs {upper:?}"
        );
    }

    assert_eq!(formula_hits, 80);
    assert_eq!(case_diff_hits, 40);
}

#[test]
fn journal_constraint_property() {
    let mut rng = Rng::new(SEED ^ 0x13);
    let dir = TempDir::new("prop-journal-chk");
    let valid_ride;
    {
        let mut db = KeelDb::open(&dir.db_path()).unwrap();
        db.start_new_event("evt", "E", "skin", 1_000, T0).unwrap();
        db.upsert_prize_tier(&tier("evt", "gold", 10, true, 5)).unwrap();
        valid_ride = completed(&mut db, "evt", 1, 50_000);
    }
    let raw = rusqlite::Connection::open(dir.db_path()).unwrap();
    raw.pragma_update(None, "foreign_keys", "ON").unwrap();
    let mut bad_fk_hits = 0usize;
    let mut bad_pair_hits = 0usize;
    let mut neg_stock_hits = 0usize;
    let mut neg_won_hits = 0usize;

    for case in 0..100u64 {
        let (action, ride_id, stock_after, won_after) = match case % 4 {
            0 => {
                bad_fk_hits += 1;
                ("award", Some(90_000 + rng.range(1_000) as i64), 9, 1)
            }
            1 => {
                bad_pair_hits += 1;
                if rng.range(2) == 0 {
                    ("award", None, 9, 1)
                } else {
                    ("rollover", Some(valid_ride), 10, 0)
                }
            }
            2 => {
                neg_stock_hits += 1;
                ("restock", None, -(1 + rng.range(100) as i64), 0)
            }
            _ => {
                neg_won_hits += 1;
                ("rollover", None, 10, -(1 + rng.range(100) as i64))
            }
        };
        let res = raw.execute(
            "INSERT INTO prize_journal(event_id, tier_id, ride_id, action, delta_stock,
                 stock_after, won_today_after, day_key, created_at_ms)
             VALUES ('evt', 'gold', ?1, ?2, 0, ?3, ?4, '2026-12-21', 0)",
            rusqlite::params![ride_id, action, stock_after, won_after],
        );
        assert!(
            res.is_err(),
            "seed={SEED:#x} case={case} illegal journal row accepted: action={action} ride={ride_id:?} stock={stock_after} won={won_after}"
        );
    }

    assert_eq!(bad_fk_hits, 25);
    assert_eq!(bad_pair_hits, 25);
    assert_eq!(neg_stock_hits, 25);
    assert_eq!(neg_won_hits, 25);
}
