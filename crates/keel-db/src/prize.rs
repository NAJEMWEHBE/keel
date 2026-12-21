//! Prize tiers and the append-only prize journal.
//!
//! The journal is the source of truth for prize state. Each row stores the
//! slot state *after* the action (`stock_after`, `won_today_after`), so the
//! current [`PrizeSlot`] is the tier's configuration plus its latest row.
//! Every transition runs through [`PrizeSlot`] itself (`try_award`,
//! `day_rollover`, `refill_stock`), so the stored state follows the proved
//! keel brain rules. Journal tiers are always stocked: `start_stock` is the
//! number of physical prizes on hand.

use keel_core::PrizeSlot;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{DbError, KeelDb, Result, RideOutcome, require_text};

/// One prize tier of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrizeTier {
    pub event_id: String,
    pub id: String,
    pub label_en: String,
    pub label_ar: String,
    /// A completed ride qualifies when `duration_ms <= max_time_ms`.
    pub max_time_ms: u64,
    pub start_stock: u64,
    pub has_cap: bool,
    pub day_limit: u64,
}

/// What a journal row records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalAction {
    Award,
    Rollover,
    Restock,
}

impl JournalAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Award => "award",
            Self::Rollover => "rollover",
            Self::Restock => "restock",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        match s {
            "award" => Ok(Self::Award),
            "rollover" => Ok(Self::Rollover),
            "restock" => Ok(Self::Restock),
            other => Err(DbError::Invalid(format!(
                "unknown journal action {other:?}"
            ))),
        }
    }
}

/// One row of `prize_journal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub seq: i64,
    pub event_id: String,
    pub tier_id: String,
    pub ride_id: Option<i64>,
    pub action: JournalAction,
    pub delta_stock: i64,
    pub stock_after: u64,
    pub won_today_after: u64,
    pub day_key: String,
    pub created_at_ms: u64,
}

/// The award recorded for a ride.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrizeAward {
    pub seq: i64,
    pub event_id: String,
    pub tier_id: String,
    pub ride_id: i64,
    pub day_key: String,
    pub created_at_ms: u64,
}

fn load_tier(conn: &Connection, event_id: &str, tier_id: &str) -> Result<PrizeTier> {
    conn.query_row(
        "SELECT event_id, id, label_en, label_ar, max_time_ms, start_stock, has_cap, day_limit
         FROM prize_tiers WHERE event_id = ?1 AND id = ?2",
        params![event_id, tier_id],
        tier_from_row,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound(format!("prize tier {tier_id:?} of event {event_id:?}")))
}

fn tier_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PrizeTier> {
    Ok(PrizeTier {
        event_id: r.get(0)?,
        id: r.get(1)?,
        label_en: r.get(2)?,
        label_ar: r.get(3)?,
        max_time_ms: r.get(4)?,
        start_stock: r.get(5)?,
        has_cap: r.get::<_, i64>(6)? != 0,
        day_limit: r.get(7)?,
    })
}

/// `(stock_after, won_today_after)` of the tier's latest journal row.
fn latest_state(conn: &Connection, event_id: &str, tier_id: &str) -> Result<Option<(u64, u64)>> {
    Ok(conn
        .query_row(
            "SELECT stock_after, won_today_after FROM prize_journal
             WHERE event_id = ?1 AND tier_id = ?2 ORDER BY seq DESC LIMIT 1",
            params![event_id, tier_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Rebuilds the slot from the tier and its latest journal row, and checks
/// the proved invariants still hold on what was read.
pub(crate) fn load_slot(
    conn: &Connection,
    event_id: &str,
    tier_id: &str,
) -> Result<(PrizeTier, PrizeSlot)> {
    let tier = load_tier(conn, event_id, tier_id)?;
    let mut slot = PrizeSlot::new(tier.start_stock, tier.has_cap, tier.day_limit);
    if let Some((stock, won_today)) = latest_state(conn, event_id, tier_id)? {
        slot.stock = stock;
        slot.won_today = won_today;
    }
    if slot.stock > slot.start_stock || (slot.has_cap && slot.won_today > slot.day_limit) {
        return Err(DbError::Invalid(format!(
            "prize journal for tier {tier_id:?} breaks its invariants: {slot:?}"
        )));
    }
    Ok((tier, slot))
}

#[allow(clippy::too_many_arguments)]
fn append(
    conn: &Connection,
    event_id: &str,
    tier_id: &str,
    ride_id: Option<i64>,
    action: JournalAction,
    delta_stock: i64,
    slot: &PrizeSlot,
    day_key: &str,
    now_ms: u64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO prize_journal(event_id, tier_id, ride_id, action, delta_stock,
             stock_after, won_today_after, day_key, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            event_id,
            tier_id,
            ride_id,
            action.as_str(),
            delta_stock,
            slot.stock,
            slot.won_today,
            day_key,
            now_ms
        ],
    )?;
    Ok(())
}

/// Checks that `day_key` is a real calendar date written `YYYY-MM-DD`
/// (ASCII digits, zero-padded). That fixed form makes text order equal date
/// order, which [`KeelDb::record_day_rollover`] relies on.
fn require_day_key(day_key: &str) -> Result<()> {
    let invalid = || {
        DbError::Invalid(format!(
            "day key {day_key:?} must be a calendar date written YYYY-MM-DD"
        ))
    };
    let b = day_key.as_bytes();
    let shape_ok = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape_ok {
        return Err(invalid());
    }
    let num = |range: std::ops::Range<usize>| {
        b[range]
            .iter()
            .fold(0u32, |acc, c| acc * 10 + u32::from(c - b'0'))
    };
    let (year, month, day) = (num(0..4), num(5..7), num(8..10));
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return Err(invalid()),
    };
    if day == 0 || day > days_in_month {
        return Err(invalid());
    }
    Ok(())
}

fn stock_delta(before: u64, after: u64) -> Result<i64> {
    let to_i64 = |v: u64| {
        i64::try_from(v).map_err(|_| DbError::Invalid(format!("stock {v} is out of range")))
    };
    Ok(to_i64(after)? - to_i64(before)?)
}

impl KeelDb {
    /// Inserts or updates a tier. Once a tier has journal rows, a change is
    /// refused if it would leave `stock > start_stock` or, with a cap,
    /// `won_today > day_limit` (the proved slot invariants).
    pub fn upsert_prize_tier(&mut self, tier: &PrizeTier) -> Result<()> {
        require_text(&tier.event_id, "event id")?;
        require_text(&tier.id, "tier id")?;
        let cap = keel_core::brain::MAX_PRIZE_COUNT;
        if tier.start_stock > cap || tier.day_limit > cap {
            return Err(DbError::Invalid(format!(
                "start_stock and day_limit must be at most {cap} (got {} and {})",
                tier.start_stock, tier.day_limit
            )));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((stock, won_today)) = latest_state(&tx, &tier.event_id, &tier.id)? {
            if stock > tier.start_stock {
                return Err(DbError::Invalid(format!(
                    "start_stock {} is below the current stock {stock}",
                    tier.start_stock
                )));
            }
            if tier.has_cap && won_today > tier.day_limit {
                return Err(DbError::Invalid(format!(
                    "day_limit {} is below today's wins {won_today}",
                    tier.day_limit
                )));
            }
        }
        tx.execute(
            "INSERT INTO prize_tiers(id, event_id, label_en, label_ar, max_time_ms,
                 start_stock, has_cap, day_limit)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(event_id, id) DO UPDATE SET
                 label_en = excluded.label_en,
                 label_ar = excluded.label_ar,
                 max_time_ms = excluded.max_time_ms,
                 start_stock = excluded.start_stock,
                 has_cap = excluded.has_cap,
                 day_limit = excluded.day_limit",
            params![
                tier.id,
                tier.event_id,
                tier.label_en,
                tier.label_ar,
                tier.max_time_ms,
                tier.start_stock,
                i64::from(tier.has_cap),
                tier.day_limit
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every tier of an event, sorted by id.
    pub fn prize_tiers(&self, event_id: &str) -> Result<Vec<PrizeTier>> {
        prize_tiers_in(&self.conn, event_id)
    }

    /// The current slot of a tier, rebuilt from the journal. This is the
    /// state to load into the ride engine after a crash or reboot.
    pub fn replay_prize_slot(&self, event_id: &str, tier_id: &str) -> Result<PrizeSlot> {
        Ok(load_slot(&self.conn, event_id, tier_id)?.1)
    }

    /// Tries to award `tier_id` to ride `ride_id` in one transaction.
    ///
    /// Returns `Ok(true)` only when a new award row was written. Returns
    /// `Ok(false)` when the ride already holds an award (any tier), is
    /// abandoned, is slower than `max_time_ms`, or the slot refuses
    /// (out of stock or daily cap reached). A ride of another event is
    /// [`DbError::Invalid`]; a missing ride or tier is [`DbError::NotFound`].
    pub fn record_prize_award(
        &mut self,
        event_id: &str,
        tier_id: &str,
        ride_id: i64,
        day_key: &str,
        now_ms: u64,
    ) -> Result<bool> {
        require_day_key(day_key)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (tier, mut slot) = load_slot(&tx, event_id, tier_id)?;
        let (ride_event, outcome, duration_ms): (String, String, u64) = tx
            .query_row(
                "SELECT event_id, outcome, duration_ms FROM rides WHERE id = ?1",
                params![ride_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("ride {ride_id}")))?;
        if ride_event != event_id {
            return Err(DbError::Invalid(format!(
                "ride {ride_id} belongs to event {ride_event:?}, not {event_id:?}"
            )));
        }
        let already: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM prize_journal WHERE ride_id = ?1)",
            params![ride_id],
            |r| r.get(0),
        )?;
        if already
            || RideOutcome::parse(&outcome)? != RideOutcome::Completed
            || duration_ms > tier.max_time_ms
        {
            return Ok(false);
        }
        let before = slot.stock;
        if !slot.try_award(true) {
            return Ok(false);
        }
        let delta = stock_delta(before, slot.stock)?;
        append(
            &tx,
            event_id,
            tier_id,
            Some(ride_id),
            JournalAction::Award,
            delta,
            &slot,
            day_key,
            now_ms,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The award held by a ride, if any. Use it after a crash to learn
    /// whether an award committed before the process died.
    pub fn prize_award_for_ride(&self, ride_id: i64) -> Result<Option<PrizeAward>> {
        Ok(self
            .conn
            .query_row(
                "SELECT seq, event_id, tier_id, ride_id, day_key, created_at_ms
                 FROM prize_journal WHERE ride_id = ?1 AND action = 'award'",
                params![ride_id],
                |r| {
                    Ok(PrizeAward {
                        seq: r.get(0)?,
                        event_id: r.get(1)?,
                        tier_id: r.get(2)?,
                        ride_id: r.get(3)?,
                        day_key: r.get(4)?,
                        created_at_ms: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Starts prize day `day_key` for a tier: clears today's wins
    /// ([`PrizeSlot::day_rollover`]) and journals it.
    ///
    /// `day_key` must be a `YYYY-MM-DD` date. Prize days only move forward:
    /// this returns `false` and writes nothing when the tier already has an
    /// award or a rollover for `day_key` or any later day. So calling it on
    /// every boot can never reset a cap that is already counting today, and a
    /// kiosk clock that jumps back to an earlier day cannot reopen it either.
    pub fn record_day_rollover(
        &mut self,
        event_id: &str,
        tier_id: &str,
        day_key: &str,
        now_ms: u64,
    ) -> Result<bool> {
        require_day_key(day_key)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (_, mut slot) = load_slot(&tx, event_id, tier_id)?;
        let latest_day: Option<String> = tx.query_row(
            "SELECT MAX(day_key) FROM prize_journal
             WHERE event_id = ?1 AND tier_id = ?2 AND action IN ('award', 'rollover')",
            params![event_id, tier_id],
            |r| r.get(0),
        )?;
        if latest_day.is_some_and(|latest| day_key <= latest.as_str()) {
            return Ok(false);
        }
        slot.day_rollover();
        append(
            &tx,
            event_id,
            tier_id,
            None,
            JournalAction::Rollover,
            0,
            &slot,
            day_key,
            now_ms,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Refills a tier to its start stock ([`PrizeSlot::refill_stock`]),
    /// journals it and returns the new slot. Today's wins are kept.
    pub fn record_restock(
        &mut self,
        event_id: &str,
        tier_id: &str,
        day_key: &str,
        now_ms: u64,
    ) -> Result<PrizeSlot> {
        require_day_key(day_key)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (_, mut slot) = load_slot(&tx, event_id, tier_id)?;
        let before = slot.stock;
        slot.refill_stock();
        let delta = stock_delta(before, slot.stock)?;
        append(
            &tx,
            event_id,
            tier_id,
            None,
            JournalAction::Restock,
            delta,
            &slot,
            day_key,
            now_ms,
        )?;
        tx.commit()?;
        Ok(slot)
    }

    /// Every journal row of a tier, oldest first.
    pub fn prize_journal(&self, event_id: &str, tier_id: &str) -> Result<Vec<JournalEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, event_id, tier_id, ride_id, action, delta_stock, stock_after,
                    won_today_after, day_key, created_at_ms
             FROM prize_journal WHERE event_id = ?1 AND tier_id = ?2 ORDER BY seq",
        )?;
        let raw = stmt
            .query_map(params![event_id, tier_id], |r| {
                Ok((
                    r.get::<_, String>(4)?,
                    JournalEntry {
                        seq: r.get(0)?,
                        event_id: r.get(1)?,
                        tier_id: r.get(2)?,
                        ride_id: r.get(3)?,
                        action: JournalAction::Award,
                        delta_stock: r.get(5)?,
                        stock_after: r.get(6)?,
                        won_today_after: r.get(7)?,
                        day_key: r.get(8)?,
                        created_at_ms: r.get(9)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        raw.into_iter()
            .map(|(action, mut entry)| {
                entry.action = JournalAction::parse(&action)?;
                Ok(entry)
            })
            .collect()
    }
}

pub(crate) fn prize_tiers_in(conn: &Connection, event_id: &str) -> Result<Vec<PrizeTier>> {
    let mut stmt = conn.prepare(
        "SELECT event_id, id, label_en, label_ar, max_time_ms, start_stock, has_cap, day_limit
         FROM prize_tiers WHERE event_id = ?1 ORDER BY id",
    )?;
    let rows = stmt
        .query_map(params![event_id], tier_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
