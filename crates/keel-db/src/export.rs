//! Staff reports: a rides CSV and a summary JSON per event.
//!
//! Both files are read from one SQLite snapshot and written atomically
//! (temporary file, `fsync`, rename), so a crash never leaves half a report.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde::Serialize;

use crate::prize::{load_slot, prize_tiers_in};
use crate::{DbError, KeelDb, Result, RideOutcome, get_event_in, rides_for_event_in};

const HOUR_MS: u64 = 3_600_000;
const MAX_SAFE_ID_LEN: usize = 64;

/// Where [`KeelDb::export_event_reports`] wrote its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPaths {
    pub rides_csv: PathBuf,
    pub summary_json: PathBuf,
}

#[derive(Serialize)]
struct Summary {
    format: &'static str,
    event_id: String,
    event_name: String,
    skin_id: String,
    track_length_mm: u64,
    is_active: bool,
    created_at_ms: u64,
    archived_at_ms: Option<u64>,
    total_riders: u64,
    completed: u64,
    abandoned: u64,
    /// Completed share of all rides, in percent, rounded to 2 decimals.
    completion_rate_pct: f64,
    best_time_ms: Option<u64>,
    /// Mean duration of completed rides, truncated to whole ms.
    avg_time_ms: Option<u64>,
    peak_rpm_x10: Option<u64>,
    /// Rides per UTC hour of `started_at_ms`.
    hourly: Vec<HourBucket>,
    prize_tiers: Vec<TierSummary>,
}

#[derive(Serialize)]
struct HourBucket {
    hour_start_ms: u64,
    riders: u64,
    completed: u64,
}

#[derive(Serialize)]
struct TierSummary {
    tier_id: String,
    label_en: String,
    label_ar: String,
    max_time_ms: u64,
    start_stock: u64,
    has_cap: bool,
    day_limit: u64,
    awarded: u64,
    remaining: u64,
    won_today: u64,
}

/// Characters that make a spreadsheet treat a cell as a formula, including
/// the full-width forms some spreadsheet apps also accept.
const FORMULA_LEADS: [char; 11] = [
    '=', '+', '-', '@', '\t', '\r', '\n', '\u{FF1D}', '\u{FF0B}', '\u{FF0D}', '\u{FF20}',
];

/// One RFC 4180 text field, with formula leads neutralised by a `'` prefix.
pub(crate) fn csv_text(value: &str) -> String {
    let mut cell = String::with_capacity(value.len() + 3);
    if value.starts_with(FORMULA_LEADS) {
        cell.push('\'');
    }
    cell.push_str(value);
    if cell.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell
    }
}

/// A file-name-safe form of an event id: `[a-z0-9_-]`, at most 64 characters
/// before the suffix. Letters are lowercased so case-insensitive file systems
/// (Windows, macOS) cannot fold two ids into one file. When anything had to
/// change, including case, a short hash of the original id is appended so two
/// different ids never share a report file.
pub(crate) fn safe_file_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(MAX_SAFE_ID_LEN)
        .collect();
    if cleaned == id && !cleaned.is_empty() {
        return cleaned;
    }
    // FNV-1a: stable across builds and platforms.
    let mut hash: u32 = 0x811c_9dc5;
    for byte in id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let base = if cleaned.is_empty() {
        "event"
    } else {
        cleaned.as_str()
    };
    format!("{base}-{hash:08x}")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp_name = path
        .file_name()
        .ok_or_else(|| DbError::Invalid("report path has no file name".into()))?
        .to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = (|| -> Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

impl KeelDb {
    /// Writes `event_<safe_id>_rides.csv` and `event_<safe_id>_summary.json`
    /// into `out_dir` (created if missing) and returns their paths.
    pub fn export_event_reports(&self, event_id: &str, out_dir: &Path) -> Result<ExportPaths> {
        // One read transaction: both files come from the same snapshot.
        let tx = self.conn.unchecked_transaction()?;
        let event = get_event_in(&tx, event_id)?
            .ok_or_else(|| DbError::NotFound(format!("event {event_id:?}")))?;
        let rides = rides_for_event_in(&tx, event_id)?;

        let mut award_by_ride: HashMap<i64, String> = HashMap::new();
        let mut awarded_by_tier: HashMap<String, u64> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT ride_id, tier_id FROM prize_journal
                 WHERE event_id = ?1 AND action = 'award' AND ride_id IS NOT NULL",
            )?;
            let rows = stmt.query_map(params![event_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (ride_id, tier_id) = row?;
                *awarded_by_tier.entry(tier_id.clone()).or_default() += 1;
                award_by_ride.insert(ride_id, tier_id);
            }
        }

        let mut tiers = Vec::new();
        for tier in prize_tiers_in(&tx, event_id)? {
            let (_, slot) = load_slot(&tx, event_id, &tier.id)?;
            tiers.push(TierSummary {
                awarded: awarded_by_tier.get(&tier.id).copied().unwrap_or(0),
                remaining: slot.stock,
                won_today: slot.won_today,
                tier_id: tier.id,
                label_en: tier.label_en,
                label_ar: tier.label_ar,
                max_time_ms: tier.max_time_ms,
                start_stock: tier.start_stock,
                has_cap: tier.has_cap,
                day_limit: tier.day_limit,
            });
        }
        drop(tx);

        let mut csv = String::from(
            "ride_id,event_id,player_id,skin_id,outcome,duration_ms,avg_rpm_x10,peak_rpm_x10,\
             peak_kmh_x10,boosts_used,started_at_ms,finished_at_ms,prize_tier_id\r\n",
        );
        let mut completed = 0u64;
        let mut completed_ms_sum = 0u128;
        let mut best_time_ms: Option<u64> = None;
        let mut peak_rpm_x10: Option<u64> = None;
        let mut hours: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        for row in &rides {
            let r = &row.ride;
            let tier = award_by_ride
                .get(&row.ride_id)
                .map(String::as_str)
                .unwrap_or("");
            csv.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{}\r\n",
                row.ride_id,
                csv_text(&r.event_id),
                r.player_id,
                csv_text(&r.skin_id),
                r.outcome.as_str(),
                r.duration_ms,
                r.avg_rpm_x10,
                r.peak_rpm_x10,
                r.peak_kmh_x10,
                r.boosts_used,
                r.started_at_ms,
                r.finished_at_ms,
                csv_text(tier),
            ));
            let bucket = hours
                .entry((r.started_at_ms / HOUR_MS) * HOUR_MS)
                .or_default();
            bucket.0 += 1;
            peak_rpm_x10 = Some(peak_rpm_x10.map_or(r.peak_rpm_x10, |p| p.max(r.peak_rpm_x10)));
            if r.outcome == RideOutcome::Completed {
                completed += 1;
                bucket.1 += 1;
                completed_ms_sum += u128::from(r.duration_ms);
                best_time_ms = Some(best_time_ms.map_or(r.duration_ms, |b| b.min(r.duration_ms)));
            }
        }

        let total = rides.len() as u64;
        let completion_rate_pct = if total == 0 {
            0.0
        } else {
            // Basis points, rounded half up, then shown as a percentage.
            let bp = (u128::from(completed) * 10_000 + u128::from(total) / 2) / u128::from(total);
            bp as f64 / 100.0
        };
        let avg_time_ms = (completed > 0)
            .then(|| u64::try_from(completed_ms_sum / u128::from(completed)).unwrap_or(u64::MAX));

        let summary = Summary {
            format: "keel.event_summary.v1",
            event_id: event.id,
            event_name: event.name,
            skin_id: event.skin_id,
            track_length_mm: event.track_length_mm,
            is_active: event.is_active,
            created_at_ms: event.created_at_ms,
            archived_at_ms: event.archived_at_ms,
            total_riders: total,
            completed,
            abandoned: total - completed,
            completion_rate_pct,
            best_time_ms,
            avg_time_ms,
            peak_rpm_x10,
            hourly: hours
                .into_iter()
                .map(|(hour_start_ms, (riders, completed))| HourBucket {
                    hour_start_ms,
                    riders,
                    completed,
                })
                .collect(),
            prize_tiers: tiers,
        };

        fs::create_dir_all(out_dir)?;
        let stem = format!("event_{}", safe_file_id(event_id));
        let paths = ExportPaths {
            rides_csv: out_dir.join(format!("{stem}_rides.csv")),
            summary_json: out_dir.join(format!("{stem}_summary.json")),
        };
        write_atomic(&paths.rides_csv, csv.as_bytes())?;
        let mut json = serde_json::to_vec_pretty(&summary)?;
        json.push(b'\n');
        write_atomic(&paths.summary_json, &json)?;
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_text_quotes_rfc4180_specials_and_neutralises_formulas() {
        let cases = [
            ("plain", "plain"),
            ("", ""),
            ("a,b", "\"a,b\""),
            ("say \"hi\"", "\"say \"\"hi\"\"\""),
            ("line\nbreak", "\"line\nbreak\""),
            ("=1+1", "'=1+1"),
            ("+44", "'+44"),
            ("-2", "'-2"),
            ("@cmd", "'@cmd"),
            ("\tlead", "'\tlead"),
            ("\rlead", "\"'\rlead\""),
            ("\n=1+1", "\"'\n=1+1\""),
            ("\u{FF1D}1+1", "'\u{FF1D}1+1"),
            ("=A1,\"x\"", "\"'=A1,\"\"x\"\"\""),
            ("mid=dle", "mid=dle"),
            ("بطل", "بطل"),
        ];
        for (input, want) in cases {
            assert_eq!(csv_text(input), want, "input {input:?}");
        }
    }

    #[test]
    fn safe_file_id_is_stable_filesystem_safe_and_collision_resistant() {
        assert_eq!(safe_file_id("evt-2026_a"), "evt-2026_a");
        let a = safe_file_id("a/b");
        let b = safe_file_id("a_b");
        assert_ne!(a, b, "lossy ids get a hash suffix");
        assert!(a.starts_with("a_b-"));
        assert_eq!(a, safe_file_id("a/b"), "deterministic");
        assert!(
            safe_file_id("..\\..\\x")
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
        assert!(safe_file_id("").starts_with("event-"));
        assert!(safe_file_id("حدث").starts_with("___-"));
        // Case-insensitive file systems (Windows, macOS) must still get two files.
        let upper = safe_file_id("evt-A");
        let lower = safe_file_id("evt-a");
        assert_eq!(lower, "evt-a");
        assert!(upper.starts_with("evt-a-"), "got {upper}");
        assert_ne!(
            upper.to_ascii_lowercase(),
            lower.to_ascii_lowercase(),
            "ids that differ only in case collide on case-insensitive disks"
        );
        for id in [
            "evt-A",
            "Evt-2026_A",
            "a/B",
            "",
            "\u{062d}\u{062f}\u{062b}",
            "MiXeD",
        ] {
            let safe = safe_file_id(id);
            assert_eq!(safe, safe.to_ascii_lowercase(), "{id:?} -> {safe}");
        }
        let long = "x".repeat(200);
        assert!(safe_file_id(&long).len() <= MAX_SAFE_ID_LEN + 9);
        assert_ne!(
            safe_file_id(&long),
            "x".repeat(MAX_SAFE_ID_LEN),
            "truncation is hashed"
        );
    }
}
