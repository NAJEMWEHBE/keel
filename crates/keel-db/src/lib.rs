//! `keel-db`: crash-safe embedded SQLite store for keel kiosks.
//!
//! The database runs in WAL mode with `synchronous=FULL`, so every committed
//! transaction survives a power cut. Every write is one `BEGIN IMMEDIATE`
//! transaction: it either lands whole or not at all.
//!
//! What it stores:
//!
//! - **events**: exactly one active event at a time (enforced by a partial
//!   unique index). Starting a new event archives the old one; past events,
//!   their rides and their prize journals are never deleted.
//! - **rides**: completed and abandoned ride telemetry, with a `leaderboard`
//!   view over completed rides (fastest first, ties broken by `player_id`).
//! - **prize tiers + prize journal**: an append-only journal of awards,
//!   day rollovers and restocks. Replaying the latest journal row onto the
//!   tier rebuilds the exact [`keel_core::PrizeSlot`], so a crash or reboot
//!   restores the proved prize state. `UNIQUE(ride_id)` makes a double award
//!   for one ride impossible, even on retry.
//! - **skins** and a **sync outbox** for later upload.
//!
//! All counters are unsigned in the API and stored as SQLite `INTEGER`
//! (signed 64-bit); values above `i64::MAX` are rejected, never wrapped.

mod export;
mod prize;
mod schema;

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub use export::ExportPaths;
pub use prize::{JournalAction, JournalEntry, PrizeAward, PrizeTier};
pub use schema::SCHEMA_VERSION;

/// Errors returned by [`KeelDb`].
#[derive(Debug)]
pub enum DbError {
    /// SQLite refused the operation (constraint, I/O, busy, ...).
    Sqlite(rusqlite::Error),
    /// A JSON payload could not be encoded or decoded.
    Json(serde_json::Error),
    /// A report file could not be written.
    Io(std::io::Error),
    /// The input breaks a rule of this store; nothing was written.
    Invalid(String),
    /// The named row does not exist.
    NotFound(String),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "sqlite: {e}"),
            Self::Json(e) => write!(f, "json: {e}"),
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Invalid(msg) => write!(f, "invalid: {msg}"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
        }
    }
}

impl std::error::Error for DbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            Self::Json(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::Invalid(_) | Self::NotFound(_) => None,
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<serde_json::Error> for DbError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

impl From<std::io::Error> for DbError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, DbError>;

/// How a ride ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RideOutcome {
    Completed,
    Abandoned,
}

impl RideOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Abandoned => "abandoned",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self> {
        match s {
            "completed" => Ok(Self::Completed),
            "abandoned" => Ok(Self::Abandoned),
            other => Err(DbError::Invalid(format!("unknown ride outcome {other:?}"))),
        }
    }
}

/// One row of `events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: String,
    pub name: String,
    pub skin_id: String,
    pub track_length_mm: u64,
    pub is_active: bool,
    pub created_at_ms: u64,
    pub archived_at_ms: Option<u64>,
}

/// Ride telemetry to record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRide {
    pub event_id: String,
    pub player_id: u64,
    pub skin_id: String,
    pub duration_ms: u64,
    pub avg_rpm_x10: u64,
    pub peak_rpm_x10: u64,
    pub peak_kmh_x10: u64,
    pub boosts_used: u64,
    pub outcome: RideOutcome,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
}

/// A stored ride with its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RideRow {
    pub ride_id: i64,
    #[serde(flatten)]
    pub ride: NewRide,
}

/// One ranked row from the `leaderboard` view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaderboardRow {
    /// 1-based position.
    pub rank: u32,
    pub ride_id: i64,
    pub player_id: u64,
    pub skin_id: String,
    pub duration_ms: u64,
    pub finished_at_ms: u64,
}

/// One row of `skins`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinRecord {
    pub id: String,
    pub manifest_json: String,
    pub asset_sha256: String,
    pub updated_at_ms: u64,
}

/// One row of `sync_outbox`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRow {
    pub id: i64,
    pub entity: String,
    pub row_id: String,
    pub payload_json: String,
    pub created_at_ms: u64,
    pub synced_at_ms: Option<u64>,
}

/// Ride totals of one event, used to restore the ride engine on boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventStats {
    pub completed_rides: u64,
    pub abandoned_rides: u64,
    /// Fastest completed ride, `0` when none finished yet.
    pub best_time_ms: u64,
    /// One past the highest player id of a completed ride (`1` when none):
    /// the engine only moves to the next player when a ride finishes.
    pub next_player_id: u64,
}

/// The connection settings as SQLite reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PragmaSnapshot {
    pub journal_mode: String,
    /// `2` is `FULL`.
    pub synchronous: i64,
    pub foreign_keys: bool,
    pub busy_timeout_ms: i64,
    pub wal_autocheckpoint: i64,
    pub user_version: i64,
}

/// The keel kiosk database.
pub struct KeelDb {
    conn: Connection,
}

const RIDE_COLUMNS: &str = "id, event_id, player_id, skin_id, duration_ms, avg_rpm_x10, \
     peak_rpm_x10, peak_kmh_x10, boosts_used, outcome, started_at_ms, finished_at_ms";

const EVENT_COLUMNS: &str =
    "id, name, skin_id, track_length_mm, is_active, created_at_ms, archived_at_ms";

pub(crate) fn require_text(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(DbError::Invalid(format!("{field} must not be empty")));
    }
    Ok(())
}

fn event_from_row(row: &Row<'_>) -> rusqlite::Result<EventRecord> {
    Ok(EventRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        skin_id: row.get(2)?,
        track_length_mm: row.get(3)?,
        is_active: row.get::<_, i64>(4)? == 1,
        created_at_ms: row.get(5)?,
        archived_at_ms: row.get(6)?,
    })
}

/// Reads a ride selected with [`RIDE_COLUMNS`]; the outcome is returned raw
/// so a bad value becomes a [`DbError::Invalid`] instead of a panic.
fn ride_from_row(row: &Row<'_>) -> rusqlite::Result<(RideRow, String)> {
    let outcome: String = row.get(9)?;
    Ok((
        RideRow {
            ride_id: row.get(0)?,
            ride: NewRide {
                event_id: row.get(1)?,
                player_id: row.get(2)?,
                skin_id: row.get(3)?,
                duration_ms: row.get(4)?,
                avg_rpm_x10: row.get(5)?,
                peak_rpm_x10: row.get(6)?,
                peak_kmh_x10: row.get(7)?,
                boosts_used: row.get(8)?,
                outcome: RideOutcome::Completed,
                started_at_ms: row.get(10)?,
                finished_at_ms: row.get(11)?,
            },
        },
        outcome,
    ))
}

pub(crate) fn rides_for_event_in(conn: &Connection, event_id: &str) -> Result<Vec<RideRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RIDE_COLUMNS} FROM rides WHERE event_id = ?1 ORDER BY id"
    ))?;
    let raw = stmt
        .query_map(params![event_id], ride_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raw.into_iter()
        .map(|(mut ride, outcome)| {
            ride.ride.outcome = RideOutcome::parse(&outcome)?;
            Ok(ride)
        })
        .collect()
}

pub(crate) fn get_event_in(conn: &Connection, id: &str) -> Result<Option<EventRecord>> {
    Ok(conn
        .query_row(
            &format!("SELECT {EVENT_COLUMNS} FROM events WHERE id = ?1"),
            params![id],
            event_from_row,
        )
        .optional()?)
}

impl KeelDb {
    /// Opens (or creates) the database file at `path` in WAL mode.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn, true)
    }

    /// Opens a private in-memory database (no WAL; for tests and previews).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn, false)
    }

    fn init(mut conn: Connection, require_wal: bool) -> Result<Self> {
        schema::apply_pragmas(&conn, require_wal)?;
        schema::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// The live connection settings, read back from SQLite.
    pub fn pragmas(&self) -> Result<PragmaSnapshot> {
        let c = &self.conn;
        Ok(PragmaSnapshot {
            journal_mode: c.pragma_query_value(None, "journal_mode", |r| r.get(0))?,
            synchronous: c.pragma_query_value(None, "synchronous", |r| r.get(0))?,
            foreign_keys: c.pragma_query_value(None, "foreign_keys", |r| r.get(0))?,
            busy_timeout_ms: c.pragma_query_value(None, "busy_timeout", |r| r.get(0))?,
            wal_autocheckpoint: c.pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))?,
            user_version: c.pragma_query_value(None, "user_version", |r| r.get(0))?,
        })
    }

    // ----- events -------------------------------------------------------

    /// Archives the active event (if any) and makes `id` the active event,
    /// in one transaction. Past events are never deleted. If `id` already
    /// exists the whole call is rolled back and the current event stays active.
    pub fn start_new_event(
        &mut self,
        id: &str,
        name: &str,
        skin_id: &str,
        track_length_mm: u64,
        now_ms: u64,
    ) -> Result<()> {
        require_text(id, "event id")?;
        require_text(skin_id, "skin id")?;
        if track_length_mm == 0 {
            return Err(DbError::Invalid(
                "track_length_mm must be at least 1".into(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE events SET is_active = 0, archived_at_ms = ?1 WHERE is_active = 1",
            params![now_ms],
        )?;
        tx.execute(
            "INSERT INTO events(id, name, skin_id, track_length_mm, is_active, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            params![id, name, skin_id, track_length_mm, now_ms],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The single active event, if one exists.
    pub fn active_event(&self) -> Result<Option<EventRecord>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {EVENT_COLUMNS} FROM events WHERE is_active = 1"),
                [],
                event_from_row,
            )
            .optional()?)
    }

    pub fn get_event(&self, id: &str) -> Result<Option<EventRecord>> {
        get_event_in(&self.conn, id)
    }

    /// Every event, oldest first.
    pub fn list_events(&self) -> Result<Vec<EventRecord>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM events ORDER BY created_at_ms, id"
        ))?;
        let rows = stmt
            .query_map([], event_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ----- rides --------------------------------------------------------

    /// Records one ride and its sync-outbox row atomically; returns the ride id.
    pub fn record_ride(&mut self, ride: &NewRide) -> Result<i64> {
        require_text(&ride.event_id, "event id")?;
        if ride.finished_at_ms < ride.started_at_ms {
            return Err(DbError::Invalid(
                "finished_at_ms is before started_at_ms".into(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO rides(event_id, player_id, skin_id, duration_ms, avg_rpm_x10,
                 peak_rpm_x10, peak_kmh_x10, boosts_used, outcome, started_at_ms, finished_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                ride.event_id,
                ride.player_id,
                ride.skin_id,
                ride.duration_ms,
                ride.avg_rpm_x10,
                ride.peak_rpm_x10,
                ride.peak_kmh_x10,
                ride.boosts_used,
                ride.outcome.as_str(),
                ride.started_at_ms,
                ride.finished_at_ms,
            ],
        )?;
        let ride_id = tx.last_insert_rowid();
        let payload = serde_json::to_string(&RideRow {
            ride_id,
            ride: ride.clone(),
        })?;
        tx.execute(
            "INSERT INTO sync_outbox(entity, row_id, payload_json, created_at_ms)
             VALUES ('ride', ?1, ?2, ?3)",
            params![ride_id.to_string(), payload, ride.finished_at_ms],
        )?;
        tx.commit()?;
        Ok(ride_id)
    }

    /// Every ride of an event, in recording order.
    pub fn rides_for_event(&self, event_id: &str) -> Result<Vec<RideRow>> {
        rides_for_event_in(&self.conn, event_id)
    }

    /// Completed/abandoned counts, best time and next player id of an event.
    pub fn event_stats(&self, event_id: &str) -> Result<EventStats> {
        if get_event_in(&self.conn, event_id)?.is_none() {
            return Err(DbError::NotFound(format!("event {event_id:?}")));
        }
        let (completed, abandoned, best, max_player): (u64, u64, Option<u64>, Option<u64>) =
            self.conn.query_row(
                "SELECT
                     COALESCE(SUM(outcome = 'completed'), 0),
                     COALESCE(SUM(outcome = 'abandoned'), 0),
                     MIN(CASE WHEN outcome = 'completed' THEN duration_ms END),
                     MAX(CASE WHEN outcome = 'completed' THEN player_id END)
                 FROM rides WHERE event_id = ?1",
                params![event_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        Ok(EventStats {
            completed_rides: completed,
            abandoned_rides: abandoned,
            best_time_ms: best.unwrap_or(0),
            next_player_id: max_player.map_or(1, |p| p.saturating_add(1)),
        })
    }

    /// The fastest `limit` completed rides of an event.
    pub fn top_leaderboard(&self, event_id: &str, limit: usize) -> Result<Vec<LeaderboardRow>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT ride_id, player_id, skin_id, duration_ms, finished_at_ms
             FROM leaderboard
             WHERE event_id = ?1
             ORDER BY duration_ms ASC, player_id ASC, ride_id ASC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![event_id, limit], |r| {
                Ok(LeaderboardRow {
                    rank: 0,
                    ride_id: r.get(0)?,
                    player_id: r.get(1)?,
                    skin_id: r.get(2)?,
                    duration_ms: r.get(3)?,
                    finished_at_ms: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .enumerate()
            .map(|(i, mut row)| {
                row.rank = u32::try_from(i + 1).unwrap_or(u32::MAX);
                row
            })
            .collect())
    }

    // ----- skins --------------------------------------------------------

    /// Inserts or replaces a skin. `manifest_json` must be a JSON object and
    /// `asset_sha256` a lowercase 64-digit hex digest.
    pub fn upsert_skin(
        &mut self,
        id: &str,
        manifest_json: &str,
        asset_sha256: &str,
        now_ms: u64,
    ) -> Result<()> {
        require_text(id, "skin id")?;
        let is_hex = asset_sha256.len() == 64
            && asset_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !is_hex {
            return Err(DbError::Invalid(
                "asset_sha256 must be 64 lowercase hex digits".into(),
            ));
        }
        match serde_json::from_str::<serde_json::Value>(manifest_json) {
            Ok(serde_json::Value::Object(_)) => {}
            Ok(_) => {
                return Err(DbError::Invalid(
                    "manifest_json must be a JSON object".into(),
                ));
            }
            Err(e) => return Err(DbError::Invalid(format!("manifest_json is not JSON: {e}"))),
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO skins(id, manifest_json, asset_sha256, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                 manifest_json = excluded.manifest_json,
                 asset_sha256 = excluded.asset_sha256,
                 updated_at_ms = excluded.updated_at_ms",
            params![id, manifest_json, asset_sha256, now_ms],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_skin(&self, id: &str) -> Result<Option<SkinRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, manifest_json, asset_sha256, updated_at_ms FROM skins WHERE id = ?1",
                params![id],
                |r| {
                    Ok(SkinRecord {
                        id: r.get(0)?,
                        manifest_json: r.get(1)?,
                        asset_sha256: r.get(2)?,
                        updated_at_ms: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    // ----- sync outbox --------------------------------------------------

    /// Up to `limit` unsynced outbox rows, oldest first.
    pub fn pending_outbox(&self, limit: usize) -> Result<Vec<OutboxRow>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT id, entity, row_id, payload_json, created_at_ms, synced_at_ms
             FROM sync_outbox WHERE synced_at_ms IS NULL ORDER BY id LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok(OutboxRow {
                    id: r.get(0)?,
                    entity: r.get(1)?,
                    row_id: r.get(2)?,
                    payload_json: r.get(3)?,
                    created_at_ms: r.get(4)?,
                    synced_at_ms: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Marks one outbox row synced. Returns `false` if it was already synced
    /// or does not exist.
    pub fn mark_outbox_synced(&mut self, id: i64, now_ms: u64) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sync_outbox SET synced_at_ms = ?2 WHERE id = ?1 AND synced_at_ms IS NULL",
            params![id, now_ms],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }
}
