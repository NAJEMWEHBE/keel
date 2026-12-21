//! Connection pragmas and the version-1 schema.

use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};

use crate::{DbError, Result};

/// Schema version stored in `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS events (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    skin_id         TEXT NOT NULL,
    track_length_mm INTEGER NOT NULL,
    is_active       INTEGER NOT NULL CHECK (is_active IN (0, 1)),
    created_at_ms   INTEGER NOT NULL,
    archived_at_ms  INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_events_single_active
    ON events(is_active) WHERE is_active = 1;

CREATE TABLE IF NOT EXISTS rides (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id       TEXT NOT NULL REFERENCES events(id),
    player_id      INTEGER NOT NULL,
    skin_id        TEXT NOT NULL,
    duration_ms    INTEGER NOT NULL,
    avg_rpm_x10    INTEGER NOT NULL,
    peak_rpm_x10   INTEGER NOT NULL,
    peak_kmh_x10   INTEGER NOT NULL,
    boosts_used    INTEGER NOT NULL,
    outcome        TEXT NOT NULL CHECK (outcome IN ('completed', 'abandoned')),
    started_at_ms  INTEGER NOT NULL,
    finished_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_rides_leaderboard
    ON rides(event_id, outcome, duration_ms, player_id);

CREATE VIEW IF NOT EXISTS leaderboard AS
    SELECT id AS ride_id, event_id, player_id, skin_id, duration_ms, finished_at_ms
    FROM rides
    WHERE outcome = 'completed'
    ORDER BY duration_ms ASC, player_id ASC;

CREATE TABLE IF NOT EXISTS prize_tiers (
    id          TEXT NOT NULL,
    event_id    TEXT NOT NULL REFERENCES events(id),
    label_en    TEXT NOT NULL,
    label_ar    TEXT NOT NULL,
    max_time_ms INTEGER NOT NULL,
    start_stock INTEGER NOT NULL,
    has_cap     INTEGER NOT NULL,
    day_limit   INTEGER NOT NULL,
    PRIMARY KEY (event_id, id)
);

CREATE TABLE IF NOT EXISTS prize_journal (
    seq             INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id        TEXT NOT NULL,
    tier_id         TEXT NOT NULL,
    ride_id         INTEGER UNIQUE REFERENCES rides(id),
    action          TEXT NOT NULL CHECK (action IN ('award', 'rollover', 'restock')),
    delta_stock     INTEGER NOT NULL,
    stock_after     INTEGER NOT NULL,
    won_today_after INTEGER NOT NULL,
    day_key         TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    FOREIGN KEY (event_id, tier_id) REFERENCES prize_tiers(event_id, id),
    CHECK ((action = 'award' AND ride_id IS NOT NULL)
        OR (action != 'award' AND ride_id IS NULL)),
    CHECK (stock_after >= 0 AND won_today_after >= 0)
);
CREATE INDEX IF NOT EXISTS idx_prize_journal_tier
    ON prize_journal(event_id, tier_id, seq);
CREATE INDEX IF NOT EXISTS idx_prize_journal_day
    ON prize_journal(event_id, tier_id, day_key, action);

CREATE TABLE IF NOT EXISTS skins (
    id            TEXT PRIMARY KEY,
    manifest_json TEXT NOT NULL,
    asset_sha256  TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_outbox (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    entity        TEXT NOT NULL,
    row_id        TEXT NOT NULL,
    payload_json  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    synced_at_ms  INTEGER
);
CREATE INDEX IF NOT EXISTS idx_sync_outbox_pending
    ON sync_outbox(synced_at_ms, id);
"#;

/// Applies the crash-safety pragmas. `require_wal` is false only for
/// in-memory databases, which cannot use a write-ahead log.
pub(crate) fn apply_pragmas(conn: &Connection, require_wal: bool) -> Result<()> {
    let mode: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    if require_wal && !mode.eq_ignore_ascii_case("wal") {
        return Err(DbError::Invalid(format!(
            "journal_mode WAL refused by SQLite (got {mode})"
        )));
    }
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    let _: i64 = conn.pragma_update_and_check(None, "wal_autocheckpoint", 100, |r| r.get(0))?;
    let fk: bool = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
    if !fk {
        return Err(DbError::Invalid("foreign_keys could not be enabled".into()));
    }
    Ok(())
}

/// Creates or verifies the schema inside one immediate transaction.
pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match version {
        0 => {
            tx.execute_batch(SCHEMA_V1)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        SCHEMA_VERSION => {}
        newer => {
            return Err(DbError::Invalid(format!(
                "database schema version {newer} is newer than this build ({SCHEMA_VERSION})"
            )));
        }
    }
    tx.commit()?;
    Ok(())
}
