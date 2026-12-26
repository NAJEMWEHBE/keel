//! Optional SQLite persistence for [`crate::KeelSession`] through `keel-db`.
//!
//! One `<data_dir>/keel.db` file holds the active event, the rides, the
//! leaderboard and the append-only prize journal. On boot the session takes
//! its prize slot, leaderboard, ride count, best time and next player id from
//! the database, so a reboot or a crash restores the exact kiosk state.

use keel_core::{LeaderboardEntry, PrizeSlot, PrizeTierConfig, RideEngine, SkinPack};
use keel_db::{EventStats, KeelDb, NewRide, PrizeTier, RideOutcome};
use std::path::{Path, PathBuf};

/// Where a staff export wrote its files.
pub type ExportedReports = keel_db::ExportPaths;

/// File name of the kiosk database inside the data directory.
pub const DB_FILE_NAME: &str = "keel.db";
/// Folder (inside the data directory) that staff reports are written to.
pub const REPORTS_DIR_NAME: &str = "reports";

/// Milliseconds since the Unix epoch from the system clock.
pub fn system_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The UTC calendar day of `epoch_ms`, written `YYYY-MM-DD`.
pub fn utc_day_key(epoch_ms: u64) -> String {
    // Howard Hinnant's days-to-civil algorithm (proleptic Gregorian).
    let days = (epoch_ms / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Ride telemetry gathered tick by tick for the `rides` table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RideTelemetry {
    /// Wall-clock start of the ride (epoch ms).
    pub started_at_ms: u64,
    /// `sum(rpm_x10 * dt_ms)` over accepted ticks.
    pub rpm_time_sum: u128,
    /// Ride time covered by the samples.
    pub sampled_ms: u64,
    pub peak_rpm_x10: u64,
    pub peak_kmh_x10: u64,
}

impl RideTelemetry {
    pub fn begin(started_at_ms: u64) -> Self {
        Self {
            started_at_ms,
            ..Self::default()
        }
    }

    /// Records one accepted ride tick.
    pub fn sample(&mut self, dt_ms: u64, rpm_x10: u64, speed_mms: u64) {
        self.rpm_time_sum = self
            .rpm_time_sum
            .saturating_add(u128::from(rpm_x10) * u128::from(dt_ms));
        self.sampled_ms = self.sampled_ms.saturating_add(dt_ms);
        self.peak_rpm_x10 = self.peak_rpm_x10.max(rpm_x10);
        // mm/s -> tenths of km/h: * 3.6 * 10 / 1000.
        self.peak_kmh_x10 = self.peak_kmh_x10.max(speed_mms.saturating_mul(36) / 1000);
    }

    /// Time-weighted average cadence.
    pub fn avg_rpm_x10(&self) -> u64 {
        if self.sampled_ms == 0 {
            return 0;
        }
        u64::try_from(self.rpm_time_sum / u128::from(self.sampled_ms)).unwrap_or(u64::MAX)
    }
}

/// The open database and the active event of a session.
pub(crate) struct SessionStorage {
    pub db: KeelDb,
    pub data_dir: PathBuf,
    pub event_id: String,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Appends `warning` only if an identical line is not already present.
pub(crate) fn push_warning_once(warnings: &mut Vec<String>, warning: String) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

/// Logs the full error detail to stderr and returns only the plain `label`
/// for staff display, so paths, tier ids, and raw storage errors never appear
/// on screen.
pub fn staff_error_label(label: &str, detail: impl std::fmt::Display) -> String {
    eprintln!("{label}: {detail}");
    label.to_string()
}

/// Picks and awards the best (strictest `max_time_ms`) qualifying tier
/// configured with `stock > 0` that `try_award` accepts. Both the SQLite
/// store and the in-memory store share this function so they always make the
/// same decision for the same input.
pub(crate) fn award_best_tier(
    skin: &SkinPack,
    elapsed_ms: u64,
    mut try_award: impl FnMut(&PrizeTierConfig) -> Result<bool, String>,
) -> Result<Option<String>, String> {
    for cfg in skin.prize_tiers_best_first() {
        if cfg.stock == 0 || elapsed_ms > cfg.max_time_ms {
            continue;
        }
        if try_award(cfg)? {
            return Ok(Some(cfg.id.clone()));
        }
    }
    Ok(None)
}

impl SessionStorage {
    /// Opens `<data_dir>/keel.db`, makes sure an event is active, and syncs
    /// the skin's prize tiers and today's prize day into it. Problems that do
    /// not stop the kiosk (a tier the journal refuses) go to `warnings`.
    pub fn open(
        data_dir: &Path,
        skin: &SkinPack,
        track_length_mm: u64,
        now_ms: u64,
        warnings: &mut Vec<String>,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("cannot create data dir {}: {e}", data_dir.display()))?;
        let mut db = KeelDb::open(&data_dir.join(DB_FILE_NAME)).map_err(err)?;
        let event_id = match db.active_event().map_err(err)? {
            Some(event) => event.id,
            None => {
                let id = unique_event_id(&db, now_ms)?;
                db.start_new_event(&id, &skin.title_en, &skin.id, track_length_mm, now_ms)
                    .map_err(err)?;
                id
            }
        };
        let mut storage = Self {
            db,
            data_dir: data_dir.to_path_buf(),
            event_id,
        };
        storage.sync_tiers(skin, now_ms, warnings);
        Ok(storage)
    }

    /// Upserts the skin's prize tiers into the active event and opens
    /// today's prize day for each of them.
    pub fn sync_tiers(&mut self, skin: &SkinPack, now_ms: u64, warnings: &mut Vec<String>) {
        for (idx, cfg) in skin.prize_tiers.iter().enumerate() {
            let num = idx + 1;
            if cfg.max_time_ms == 0 {
                push_warning_once(
                    warnings,
                    staff_error_label(
                        &format!("PRIZE TIER {num} HAS ZERO TIME"),
                        format_args!("tier {:?} skipped", cfg.id),
                    ),
                );
                continue;
            }
            if cfg.stock == 0 {
                push_warning_once(
                    warnings,
                    staff_error_label(
                        &format!("PRIZE TIER {num} HAS NO STOCK"),
                        format_args!("tier {:?} awards disabled", cfg.id),
                    ),
                );
                continue;
            }
            let tier = PrizeTier {
                event_id: self.event_id.clone(),
                id: cfg.id.clone(),
                label_en: cfg.label_en.clone(),
                label_ar: cfg.label_ar.clone(),
                max_time_ms: cfg.max_time_ms,
                start_stock: cfg.stock,
                has_cap: cfg.has_cap,
                day_limit: cfg.day_limit,
            };
            if let Err(e) = self.db.upsert_prize_tier(&tier) {
                push_warning_once(
                    warnings,
                    staff_error_label(
                        &format!("PRIZE TIER {num} KEPT AS STORED"),
                        format_args!("tier {:?}: {e}", cfg.id),
                    ),
                );
            }
        }
        self.roll_day(skin, now_ms, warnings);
    }

    /// Starts prize day `utc_day_key(now_ms)` for every known tier. A day
    /// already counting (or a clock that went back) is left untouched.
    pub fn roll_day(&mut self, skin: &SkinPack, now_ms: u64, warnings: &mut Vec<String>) {
        let day = utc_day_key(now_ms);
        for (idx, cfg) in skin.prize_tiers.iter().enumerate() {
            if cfg.max_time_ms == 0 || cfg.stock == 0 {
                continue;
            }
            let num = idx + 1;
            if let Err(e) = self.db.record_day_rollover(&self.event_id, &cfg.id, &day, now_ms)
                && !matches!(e, keel_db::DbError::NotFound(_))
            {
                push_warning_once(
                    warnings,
                    staff_error_label(
                        &format!("PRIZE TIER {num}: NEW DAY NOT OPENED"),
                        format_args!("tier {:?}: {e}", cfg.id),
                    ),
                );
            }
        }
    }

    /// The best active skin tier (strictest `max_time_ms`, configured `stock > 0`)
    /// that exists in this event.
    fn primary_tier<'a>(&self, skin: &'a SkinPack) -> Option<&'a str> {
        let stored = self.db.prize_tiers(&self.event_id).ok()?;
        skin.prize_tiers_best_first()
            .into_iter()
            .filter(|t| t.stock > 0)
            .map(|t| t.id.as_str())
            .find(|id| stored.iter().any(|s| s.id == *id))
    }

    /// Loads the persisted prize slot, leaderboard and ride counters into
    /// the engine.
    pub fn load_into(&self, engine: &mut RideEngine, skin: &SkinPack) -> Result<(), String> {
        let EventStats {
            completed_rides,
            best_time_ms,
            next_player_id,
            ..
        } = self.db.event_stats(&self.event_id).map_err(err)?;
        engine.completed_rides = completed_rides.min(keel_core::brain::MAX_COUNTER);
        engine.best_time_ms = best_time_ms;
        engine.next_player_id = next_player_id.clamp(1, keel_core::brain::MAX_COUNTER);
        engine.leaderboard = self.leaderboard()?;
        self.load_prize(engine, skin)
    }

    pub fn load_prize(&self, engine: &mut RideEngine, skin: &SkinPack) -> Result<(), String> {
        match self.primary_tier(skin) {
            Some(tier_id) => {
                engine.prize = self.db.replay_prize_slot(&self.event_id, tier_id).map_err(err)?;
                // Journal tiers always count physical stock.
                engine.stocked = true;
            }
            None => {
                engine.prize = PrizeSlot::new(0, false, 0);
                engine.stocked = !skin.prize_tiers.is_empty();
            }
        }
        Ok(())
    }

    pub fn leaderboard(&self) -> Result<Vec<LeaderboardEntry>, String> {
        Ok(self
            .db
            .top_leaderboard(&self.event_id, keel_core::brain::LEADERBOARD_LIMIT)
            .map_err(err)?
            .into_iter()
            .map(|row| LeaderboardEntry {
                player_id: row.player_id,
                time_ms: row.duration_ms,
            })
            .collect())
    }

    /// Persists a finished or abandoned ride; returns its row id.
    #[allow(clippy::too_many_arguments)]
    pub fn record_ride(
        &mut self,
        skin_id: &str,
        player_id: u64,
        duration_ms: u64,
        boosts_used: u64,
        telemetry: &RideTelemetry,
        outcome: RideOutcome,
        now_ms: u64,
    ) -> Result<i64, String> {
        let ride = NewRide {
            event_id: self.event_id.clone(),
            player_id,
            skin_id: skin_id.to_string(),
            duration_ms,
            avg_rpm_x10: telemetry.avg_rpm_x10(),
            peak_rpm_x10: telemetry.peak_rpm_x10,
            peak_kmh_x10: telemetry.peak_kmh_x10,
            boosts_used,
            outcome,
            started_at_ms: telemetry.started_at_ms,
            // A wall clock that stepped back must not make the row invalid.
            finished_at_ms: now_ms.max(telemetry.started_at_ms),
        };
        self.db.record_ride(&ride).map_err(err)
    }

    /// Tries each qualifying tier from best (strictest `max_time_ms`) to
    /// easiest; the first available award wins. `UNIQUE(ride_id)` in the
    /// journal makes a second award impossible.
    pub fn award(
        &mut self,
        skin: &SkinPack,
        ride_id: i64,
        elapsed_ms: u64,
        now_ms: u64,
    ) -> Result<Option<String>, String> {
        let day = utc_day_key(now_ms);
        award_best_tier(skin, elapsed_ms, |cfg| {
            match self
                .db
                .record_prize_award(&self.event_id, &cfg.id, ride_id, &day, now_ms)
            {
                Ok(awarded) => Ok(awarded),
                Err(keel_db::DbError::NotFound(_)) => Ok(false),
                Err(e) => Err(err(e)),
            }
        })
    }

    pub fn restock(&mut self, skin: &SkinPack, now_ms: u64) -> Result<(), String> {
        let day = utc_day_key(now_ms);
        for cfg in &skin.prize_tiers {
            if cfg.stock == 0 || cfg.max_time_ms == 0 {
                continue;
            }
            match self.db.record_restock(&self.event_id, &cfg.id, &day, now_ms) {
                Ok(_) | Err(keel_db::DbError::NotFound(_)) => {}
                Err(e) => return Err(err(e)),
            }
        }
        Ok(())
    }

    /// Archives the active event and starts `name` as the new one.
    pub fn new_event(
        &mut self,
        name: &str,
        skin: &SkinPack,
        track_length_mm: u64,
        now_ms: u64,
        warnings: &mut Vec<String>,
    ) -> Result<(), String> {
        let id = unique_event_id(&self.db, now_ms)?;
        self.db
            .start_new_event(&id, name, &skin.id, track_length_mm, now_ms)
            .map_err(err)?;
        self.event_id = id;
        self.sync_tiers(skin, now_ms, warnings);
        Ok(())
    }

    pub fn export(&self) -> Result<ExportedReports, String> {
        self.db
            .export_event_reports(&self.event_id, &self.data_dir.join(REPORTS_DIR_NAME))
            .map_err(err)
    }
}

fn unique_event_id(db: &KeelDb, now_ms: u64) -> Result<String, String> {
    let base = format!("evt-{now_ms}");
    if db.get_event(&base).map_err(err)?.is_none() {
        return Ok(base);
    }
    for n in 2..10_000u32 {
        let id = format!("{base}-{n}");
        if db.get_event(&id).map_err(err)?.is_none() {
            return Ok(id);
        }
    }
    Err("no free event id".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_day_keys_follow_the_gregorian_calendar() {
        assert_eq!(utc_day_key(0), "1970-01-01");
        assert_eq!(utc_day_key(86_399_999), "1970-01-01");
        assert_eq!(utc_day_key(86_400_000), "1970-01-02");
        assert_eq!(utc_day_key(951_782_400_000), "2000-02-29");
        assert_eq!(utc_day_key(1_798_243_200_000), "2026-12-26");
        assert_eq!(utc_day_key(1_798_243_199_999), "2026-12-25");
        assert_eq!(utc_day_key(4_107_542_400_000), "2100-03-01");
    }

    #[test]
    fn telemetry_averages_cadence_by_time_and_tracks_peaks() {
        let mut t = RideTelemetry::begin(1_000);
        t.sample(500, 800, 20_000);
        t.sample(100, 1_400, 22_222);
        assert_eq!(t.avg_rpm_x10(), (800 * 500 + 1_400 * 100) / 600);
        assert_eq!(t.peak_rpm_x10, 1_400);
        assert_eq!(t.peak_kmh_x10, 799, "22222 mm/s is 79.99 km/h");
        assert_eq!(RideTelemetry::default().avg_rpm_x10(), 0);
    }
}
