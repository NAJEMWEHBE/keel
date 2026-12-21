mod common;

use common::{HOUR, T0, TempDir, completed, db_with_event, ride, tier};
use keel_db::{KeelDb, NewRide, RideOutcome};

const DAY1: &str = "2026-12-21";

/// Minimal RFC 4180 reader used to check what the exporter wrote.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {
                assert_eq!(chars.next(), Some('\n'), "records end in CRLF");
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\n' => panic!("bare LF outside a quoted field"),
            _ => field.push(c),
        }
    }
    assert!(field.is_empty() && row.is_empty(), "file ends with CRLF");
    rows
}

fn seeded_db() -> KeelDb {
    let mut db = db_with_event("evt");
    db.upsert_prize_tier(&tier("evt", "gold", 2, true, 5))
        .unwrap();
    db.upsert_prize_tier(&tier("evt", "silver", 10, false, 0))
        .unwrap();
    let r1 = completed(&mut db, "evt", 1, 60_000);
    let r2 = completed(&mut db, "evt", 2, 80_000);
    let mut late = ride("evt", 3, 70_000, RideOutcome::Completed);
    late.started_at_ms = T0 + 2 * HOUR + 5;
    late.finished_at_ms = late.started_at_ms + 70_000;
    late.peak_rpm_x10 = 1_234;
    let r3 = db.record_ride(&late).unwrap();
    db.record_ride(&ride("evt", 4, 20_000, RideOutcome::Abandoned))
        .unwrap();
    assert!(db.record_prize_award("evt", "gold", r1, DAY1, T0).unwrap());
    assert!(db.record_prize_award("evt", "gold", r3, DAY1, T0).unwrap());
    assert!(
        db.record_prize_award("evt", "silver", r2, DAY1, T0)
            .unwrap()
    );
    db
}

#[test]
fn export_writes_rides_csv_and_summary_json() {
    let db = seeded_db();
    let out = TempDir::new("export");
    let paths = db.export_event_reports("evt", out.path()).unwrap();
    assert_eq!(paths.rides_csv.file_name().unwrap(), "event_evt_rides.csv");
    assert_eq!(
        paths.summary_json.file_name().unwrap(),
        "event_evt_summary.json"
    );

    let rows = parse_csv(&std::fs::read_to_string(&paths.rides_csv).unwrap());
    assert_eq!(rows.len(), 5, "header + 4 rides");
    assert_eq!(rows[0][0], "ride_id");
    assert!(rows[0].contains(&"prize_tier_id".to_string()));
    let tier_col = rows[0].iter().position(|h| h == "prize_tier_id").unwrap();
    let outcome_col = rows[0].iter().position(|h| h == "outcome").unwrap();
    assert_eq!(rows[1][tier_col], "gold");
    assert_eq!(rows[2][tier_col], "silver");
    assert_eq!(rows[4][tier_col], "");
    assert_eq!(rows[4][outcome_col], "abandoned");

    let s: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.summary_json).unwrap()).unwrap();
    assert_eq!(s["event_id"], "evt");
    assert_eq!(s["total_riders"], 4);
    assert_eq!(s["completed"], 3);
    assert_eq!(s["abandoned"], 1);
    assert_eq!(s["completion_rate_pct"], 75.0);
    assert_eq!(s["best_time_ms"], 60_000);
    assert_eq!(s["avg_time_ms"], 70_000);
    assert_eq!(s["peak_rpm_x10"], 1_234);

    let hourly = s["hourly"].as_array().unwrap();
    assert_eq!(hourly.len(), 2);
    let first_hour = (T0 / HOUR) * HOUR;
    assert_eq!(hourly[0]["hour_start_ms"], first_hour);
    assert_eq!(hourly[0]["riders"], 3);
    assert_eq!(hourly[0]["completed"], 2);
    assert_eq!(hourly[1]["hour_start_ms"], first_hour + 2 * HOUR);
    assert_eq!(hourly[1]["riders"], 1);

    let tiers = s["prize_tiers"].as_array().unwrap();
    let gold = tiers.iter().find(|t| t["tier_id"] == "gold").unwrap();
    assert_eq!(gold["awarded"], 2);
    assert_eq!(gold["remaining"], 0);
    assert_eq!(gold["label_ar"], "الفئة gold");
    let silver = tiers.iter().find(|t| t["tier_id"] == "silver").unwrap();
    assert_eq!(silver["awarded"], 1);
    assert_eq!(silver["remaining"], 9);
}

#[test]
fn export_escapes_csv_and_neutralizes_spreadsheet_formulas() {
    let event_id = "=HYPERLINK(\"x\")";
    let mut db = KeelDb::open_in_memory().unwrap();
    db.start_new_event(event_id, "Night, \"One\"", "skin", 1_000, T0)
        .unwrap();
    let mut r: NewRide = ride(event_id, 1, 60_000, RideOutcome::Completed);
    r.skin_id = "@SUM(A1),\"quoted\"\r\nnext".into();
    db.record_ride(&r).unwrap();
    let mut r2 = ride(event_id, 2, 61_000, RideOutcome::Completed);
    r2.skin_id = "\t-cmd|' /C calc'!A0".into();
    db.record_ride(&r2).unwrap();

    let out = TempDir::new("export-escape");
    let paths = db.export_event_reports(event_id, out.path()).unwrap();
    let name = paths
        .rides_csv
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        name.starts_with("event_") && name.ends_with("_rides.csv"),
        "got {name}"
    );
    assert!(
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'),
        "file name stays filesystem safe: {name}"
    );
    assert_eq!(paths.rides_csv.parent().unwrap(), out.path());

    let rows = parse_csv(&std::fs::read_to_string(&paths.rides_csv).unwrap());
    assert_eq!(rows.len(), 3);
    let event_col = rows[0].iter().position(|h| h == "event_id").unwrap();
    let skin_col = rows[0].iter().position(|h| h == "skin_id").unwrap();
    assert_eq!(rows[1][event_col], "'=HYPERLINK(\"x\")");
    assert_eq!(rows[1][skin_col], "'@SUM(A1),\"quoted\"\r\nnext");
    assert_eq!(rows[2][skin_col], "'\t-cmd|' /C calc'!A0");
    for row in &rows[1..] {
        for cell in row {
            let first = cell.chars().next();
            assert!(
                !matches!(first, Some('=' | '+' | '-' | '@' | '\t' | '\r')),
                "cell can run as a formula: {cell:?}"
            );
        }
    }

    let s: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.summary_json).unwrap()).unwrap();
    assert_eq!(s["event_name"], "Night, \"One\"");
    assert_eq!(s["completion_rate_pct"], 100.0);
    assert!(s["prize_tiers"].as_array().unwrap().is_empty());
}

#[test]
fn export_of_an_empty_or_missing_event() {
    let db = db_with_event("evt");
    let out = TempDir::new("export-empty");
    let paths = db.export_event_reports("evt", out.path()).unwrap();
    let rows = parse_csv(&std::fs::read_to_string(&paths.rides_csv).unwrap());
    assert_eq!(rows.len(), 1, "header only");
    let s: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&paths.summary_json).unwrap()).unwrap();
    assert_eq!(s["total_riders"], 0);
    assert_eq!(s["completion_rate_pct"], 0.0);
    assert!(s["best_time_ms"].is_null());
    assert!(s["avg_time_ms"].is_null());
    assert!(db.export_event_reports("nope", out.path()).is_err());
}

#[test]
fn ids_differing_only_in_case_export_to_distinct_files() {
    // Windows and macOS disks fold case: "evt-A" and "evt-a" must not share a file.
    let mut db = KeelDb::open_in_memory().unwrap();
    db.start_new_event("evt-A", "Upper", "skin", 1_000, T0)
        .unwrap();
    db.start_new_event("evt-a", "Lower", "skin", 1_000, T0 + 1)
        .unwrap();
    let out = TempDir::new("export-case");
    let upper = db.export_event_reports("evt-A", out.path()).unwrap();
    let lower = db.export_event_reports("evt-a", out.path()).unwrap();
    let folded = |p: &std::path::Path| p.to_string_lossy().to_ascii_lowercase();
    assert_ne!(folded(&upper.rides_csv), folded(&lower.rides_csv));
    assert_ne!(folded(&upper.summary_json), folded(&lower.summary_json));
    for (paths, id) in [(&upper, "evt-A"), (&lower, "evt-a")] {
        let s: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&paths.summary_json).unwrap()).unwrap();
        assert_eq!(
            s["event_id"], id,
            "file {:?} was overwritten",
            paths.summary_json
        );
    }
}
