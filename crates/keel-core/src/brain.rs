//! The keel ride brain: a bit-for-bit mirror of the proved Rattle engine.
//!
//! Every rule here follows `rattle-brain/PROTOCOL.md` (the exact integer
//! specification shared by `rattle-brain/rattle/src/lib.rt` and
//! `rattle-brain/reference.mjs`). The leaderboard and `last_finish_rank` are
//! host-side extras that never feed back into the protocol fields.

use serde::{Deserialize, Serialize};

pub const DEFAULT_TRACK_LENGTH_MM: u64 = 1_200_000;
pub const DEFAULT_MAX_BOOSTS: u64 = 2;
pub const MIN_PEDAL_SPEED_MMS: u64 = 4_000;
pub const MAX_PEDAL_SPEED_MMS: u64 = 22_222;
pub const MAX_RPM_X10: u64 = 1_100;
pub const BOOST_CHARGE_RPM_X10: u64 = 700;
pub const BOOST_CHARGE_MAX: u64 = 1_000;
pub const BOOST_DURATION_MS: u64 = 3_000;
pub const ABANDON_IDLE_MS: u64 = 10_000;
pub const MAX_DT_MS: u64 = 500;
pub const LEADERBOARD_LIMIT: usize = 10;

/// Saturation ceiling of every growing counter (`10^15`). It is below `2^53`,
/// so the JavaScript reference holds every value exactly.
pub const MAX_COUNTER: u64 = 1_000_000_000_000_000;
/// `valid_init` caps from the protocol.
pub const MAX_TRACK_LENGTH_MM: u64 = 100_000_000;
pub const MAX_BOOSTS_CAP: u64 = 1_000;
pub const MAX_PRIZE_COUNT: u64 = 1_000_000_000;

/// Result codes of [`RideEngine::step_tick`].
pub const TICK_REJECTED: u64 = 0;
pub const TICK_RIDING: u64 = 1;
pub const TICK_FINISHED: u64 = 2;
pub const TICK_ABANDONED: u64 = 3;

/// `min(a + b, 10^15)`: the protocol's add for counters that only grow.
pub fn sat_add(a: u64, b: u64) -> u64 {
    if a >= MAX_COUNTER || b >= MAX_COUNTER - a {
        return MAX_COUNTER;
    }
    a + b
}

/// The protocol's `INIT` check: track `1..=100_000_000` mm, at most 1000
/// boosts, `stocked`/`has_cap` 0 or 1, prize stock and day limit at most
/// `1_000_000_000`.
pub fn valid_init(
    track_mm: u64,
    max_boosts: u64,
    stocked: u64,
    prize_stock: u64,
    has_cap: u64,
    day_limit: u64,
) -> bool {
    (1..=MAX_TRACK_LENGTH_MM).contains(&track_mm)
        && max_boosts <= MAX_BOOSTS_CAP
        && stocked <= 1
        && has_cap <= 1
        && prize_stock <= MAX_PRIZE_COUNT
        && day_limit <= MAX_PRIZE_COUNT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u64)]
pub enum RideState {
    Attract = 0,
    WakeWait = 1,
    Countdown = 2,
    Ride = 3,
    Finish = 4,
}

impl RideState {
    pub fn as_u64(self) -> u64 {
        self as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum SensorState {
    Off = 0,
    Searching = 1,
    Connecting = 2,
    Connected = 3,
    Sleeping = 4,
}

impl SensorState {
    pub fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Searching,
            2 => Self::Connecting,
            3 => Self::Connected,
            4 => Self::Sleeping,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaderboardEntry {
    pub player_id: u64,
    pub time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrizeSlot {
    pub stock: u64,
    pub start_stock: u64,
    pub has_cap: bool,
    pub day_limit: u64,
    pub won_today: u64,
}

impl PrizeSlot {
    pub fn new(stock: u64, has_cap: bool, day_limit: u64) -> Self {
        Self {
            stock,
            start_stock: stock,
            has_cap,
            day_limit,
            won_today: 0,
        }
    }

    /// Prizes this slot can still hand out today (`u64::MAX` when unlimited).
    pub fn left_for_slot(&self, stocked: bool) -> u64 {
        let mut cap = u64::MAX;
        if self.has_cap {
            if self.won_today >= self.day_limit {
                return 0;
            }
            cap = self.day_limit - self.won_today;
        }
        if stocked && self.stock < cap {
            return self.stock;
        }
        cap
    }

    /// Fails when stocked and out of stock, when capped and
    /// `won_today >= day_limit`, or when `won_today` reached [`MAX_COUNTER`].
    /// On failure nothing changes.
    pub fn try_award(&mut self, stocked: bool) -> bool {
        if stocked && self.stock == 0 {
            return false;
        }
        if self.has_cap && self.won_today >= self.day_limit {
            return false;
        }
        if self.won_today >= MAX_COUNTER {
            return false;
        }
        if stocked {
            self.stock -= 1;
        }
        self.won_today += 1;
        true
    }

    pub fn day_rollover(&mut self) {
        self.won_today = 0;
    }

    pub fn refill_stock(&mut self) {
        self.stock = self.start_stock;
    }
}

/// Pure integer cadence-to-speed curve matching the proved Rattle brain.
/// Returns speed in millimeters per second (`mm/s`).
pub fn target_speed_mms(rpm_x10: u64) -> u64 {
    if rpm_x10 == 0 {
        return 0;
    }
    if rpm_x10 >= MAX_RPM_X10 {
        return MAX_PEDAL_SPEED_MMS;
    }
    MIN_PEDAL_SPEED_MMS + (rpm_x10 * (MAX_PEDAL_SPEED_MMS - MIN_PEDAL_SPEED_MMS)) / MAX_RPM_X10
}

/// `(base * 140) / 100`: the +40 % boost.
pub fn boosted_speed(base: u64) -> u64 {
    (base * 140) / 100
}

/// Boost charge gained in one tick: `dt_ms / 10`, never past 1000.
pub fn charge_gain(charge: u64, dt_ms: u64) -> u64 {
    if charge >= BOOST_CHARGE_MAX {
        return 0;
    }
    let room = BOOST_CHARGE_MAX - charge;
    let add = (dt_ms * 100) / 1000;
    add.min(room)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RideEngine {
    pub state: RideState,
    pub track_length_mm: u64,
    pub distance_mm: u64,
    pub elapsed_ms: u64,
    pub speed_mms: u64,
    pub boost_charge: u64,
    pub boost_active_ms: u64,
    pub boosts_used: u64,
    pub max_boosts: u64,
    pub idle_ms: u64,
    pub next_player_id: u64,
    pub best_time_ms: u64,
    pub completed_rides: u64,
    pub stocked: bool,
    pub prize: PrizeSlot,
    pub leaderboard: Vec<LeaderboardEntry>,
    pub last_finish_rank: Option<usize>,
}

impl Default for RideEngine {
    fn default() -> Self {
        Self::new(
            DEFAULT_TRACK_LENGTH_MM,
            DEFAULT_MAX_BOOSTS,
            false,
            PrizeSlot::new(0, false, 0),
        )
    }
}

impl RideEngine {
    /// Builds an engine, clamping every argument into the protocol's
    /// `valid_init` range (track `1..=100_000_000` mm, at most 1000 boosts,
    /// prize stock and day limit at most `1_000_000_000`).
    pub fn new(track_length_mm: u64, max_boosts: u64, stocked: bool, prize: PrizeSlot) -> Self {
        let start_stock = prize.start_stock.min(MAX_PRIZE_COUNT);
        let prize = PrizeSlot {
            stock: prize.stock.min(start_stock),
            start_stock,
            has_cap: prize.has_cap,
            day_limit: prize.day_limit.min(MAX_PRIZE_COUNT),
            won_today: prize.won_today.min(MAX_COUNTER),
        };
        Self {
            state: RideState::Attract,
            track_length_mm: track_length_mm.clamp(1, MAX_TRACK_LENGTH_MM),
            distance_mm: 0,
            elapsed_ms: 0,
            speed_mms: 0,
            boost_charge: 0,
            boost_active_ms: 0,
            boosts_used: 0,
            max_boosts: max_boosts.min(MAX_BOOSTS_CAP),
            idle_ms: 0,
            next_player_id: 1,
            best_time_ms: 0,
            completed_rides: 0,
            stocked,
            prize,
            leaderboard: Vec::new(),
            last_finish_rank: None,
        }
    }

    /// The protocol's `INIT`: `None` (and no engine) when the arguments fail
    /// [`valid_init`].
    pub fn try_new(
        track_length_mm: u64,
        max_boosts: u64,
        stocked: u64,
        prize_stock: u64,
        has_cap: u64,
        day_limit: u64,
    ) -> Option<Self> {
        if !valid_init(track_length_mm, max_boosts, stocked, prize_stock, has_cap, day_limit) {
            return None;
        }
        Some(Self::new(
            track_length_mm,
            max_boosts,
            stocked == 1,
            PrizeSlot::new(prize_stock, has_cap == 1, day_limit),
        ))
    }

    /// `START`: accepted in Attract, WakeWait or Finish; moves to Countdown
    /// when the sensor is awake, else to WakeWait. Changes only `state`.
    pub fn start(&mut self, has_sensor_awake: bool) -> bool {
        if !matches!(
            self.state,
            RideState::Attract | RideState::WakeWait | RideState::Finish
        ) {
            return false;
        }
        self.state = if has_sensor_awake {
            RideState::Countdown
        } else {
            RideState::WakeWait
        };
        true
    }

    fn clear_ride_fields(&mut self) {
        self.distance_mm = 0;
        self.elapsed_ms = 0;
        self.speed_mms = 0;
        self.boosts_used = 0;
        self.boost_charge = 0;
        self.boost_active_ms = 0;
        self.idle_ms = 0;
    }

    /// `BEGIN_RIDE`: accepted only in Countdown; starts a clean ride.
    pub fn begin_ride(&mut self) -> bool {
        if self.state != RideState::Countdown {
            return false;
        }
        self.state = RideState::Ride;
        self.clear_ride_fields();
        self.last_finish_rank = None;
        true
    }

    /// `RESET`: back to Attract from anywhere with the ride fields zeroed.
    /// Track length, max boosts, player ids, best time and ride count stay.
    pub fn reset(&mut self) {
        self.state = RideState::Attract;
        self.clear_ride_fields();
    }

    /// `BOOST`: only in Ride, with a full charge, no boost running and
    /// `boosts_used < max_boosts`. On failure nothing changes.
    pub fn try_boost(&mut self) -> bool {
        if self.state != RideState::Ride
            || self.boost_charge < BOOST_CHARGE_MAX
            || self.boost_active_ms != 0
            || self.boosts_used >= self.max_boosts
        {
            return false;
        }
        self.boost_charge = 0;
        self.boost_active_ms = BOOST_DURATION_MS;
        self.boosts_used += 1;
        true
    }

    /// `TICK`: one bounded step (`dt_ms` in `1..=500`), Ride only. Returns
    /// [`TICK_REJECTED`] (nothing changed), [`TICK_RIDING`],
    /// [`TICK_FINISHED`] or [`TICK_ABANDONED`].
    pub fn step_tick(&mut self, dt_ms: u64, rpm_x10: u64) -> u64 {
        if dt_ms == 0 || dt_ms > MAX_DT_MS {
            return TICK_REJECTED;
        }
        if self.state != RideState::Ride {
            return TICK_REJECTED;
        }

        let base = target_speed_mms(rpm_x10);
        let effective = if self.boost_active_ms > 0 {
            self.boost_active_ms -= self.boost_active_ms.min(dt_ms);
            boosted_speed(base)
        } else {
            // Charging continues after the last boost is spent; try_boost
            // alone enforces max_boosts.
            if rpm_x10 >= BOOST_CHARGE_RPM_X10 {
                self.boost_charge += charge_gain(self.boost_charge, dt_ms);
            }
            base
        };

        self.speed_mms = effective;
        self.distance_mm = sat_add(self.distance_mm, (effective * dt_ms) / 1000);
        self.elapsed_ms = sat_add(self.elapsed_ms, dt_ms);
        if rpm_x10 == 0 {
            self.idle_ms = sat_add(self.idle_ms, dt_ms);
        } else {
            self.idle_ms = 0;
        }

        if self.idle_ms >= ABANDON_IDLE_MS {
            self.state = RideState::Attract;
            self.speed_mms = 0;
            return TICK_ABANDONED;
        }

        if self.distance_mm >= self.track_length_mm {
            self.state = RideState::Finish;
            self.distance_mm = self.track_length_mm;
            self.completed_rides = sat_add(self.completed_rides, 1);
            let player_id = self.next_player_id;
            self.next_player_id = sat_add(self.next_player_id, 1);
            if self.best_time_ms == 0 || self.elapsed_ms < self.best_time_ms {
                self.best_time_ms = self.elapsed_ms;
            }
            self.record_leaderboard(player_id, self.elapsed_ms);
            return TICK_FINISHED;
        }
        TICK_RIDING
    }

    fn record_leaderboard(&mut self, player_id: u64, time_ms: u64) {
        self.leaderboard.push(LeaderboardEntry { player_id, time_ms });
        self.leaderboard
            .sort_by(|a, b| a.time_ms.cmp(&b.time_ms).then_with(|| a.player_id.cmp(&b.player_id)));
        self.leaderboard.truncate(LEADERBOARD_LIMIT);
        self.last_finish_rank = self.rank_of(player_id, time_ms);
    }

    /// 1-based position of `(player_id, time_ms)` on the leaderboard.
    pub fn rank_of(&self, player_id: u64, time_ms: u64) -> Option<usize> {
        self.leaderboard
            .iter()
            .position(|e| e.player_id == player_id && e.time_ms == time_ms)
            .map(|idx| idx + 1)
    }

    pub fn try_award_prize(&mut self) -> bool {
        self.prize.try_award(self.stocked)
    }

    pub fn day_rollover(&mut self) {
        self.prize.day_rollover();
    }

    pub fn refill_stock(&mut self) {
        self.prize.refill_stock();
    }

    pub fn new_event(&mut self) {
        self.leaderboard.clear();
        self.next_player_id = 1;
        self.best_time_ms = 0;
        self.completed_rides = 0;
        self.last_finish_rank = None;
        self.reset();
    }

    pub fn progress_fraction(&self) -> f32 {
        if self.track_length_mm == 0 {
            return 0.0;
        }
        (self.distance_mm as f32 / self.track_length_mm as f32).clamp(0.0, 1.0)
    }

    pub fn speed_kmh(&self) -> f32 {
        (self.speed_mms as f32) * 0.0036
    }

    pub fn zone_index(&self, zone_count: usize) -> usize {
        if zone_count == 0 {
            return 0;
        }
        let idx = (self.progress_fraction() * zone_count as f32).floor() as usize;
        idx.min(zone_count - 1)
    }

    pub fn live_rank(&self) -> usize {
        if self.leaderboard.is_empty() {
            return 1;
        }
        let projected_ms = self
            .elapsed_ms
            .saturating_mul(self.track_length_mm)
            .checked_div(self.distance_mm)
            .unwrap_or(u64::MAX);
        1 + self
            .leaderboard
            .iter()
            .filter(|e| e.time_ms <= projected_ms)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn riding(track_mm: u64, max_boosts: u64) -> RideEngine {
        let mut engine = RideEngine::new(track_mm, max_boosts, false, PrizeSlot::new(0, false, 0));
        assert!(engine.start(true));
        assert!(engine.begin_ride());
        engine
    }

    #[test]
    fn cadence_curve_bounds_and_floor() {
        assert_eq!(target_speed_mms(0), 0);
        assert!(target_speed_mms(1) >= MIN_PEDAL_SPEED_MMS);
        assert_eq!(target_speed_mms(1_100), MAX_PEDAL_SPEED_MMS);
        assert_eq!(target_speed_mms(2_500), MAX_PEDAL_SPEED_MMS);
        assert!(target_speed_mms(600) < target_speed_mms(900));
    }

    #[test]
    fn boost_enforces_charge_state_and_max_count() {
        let mut engine = RideEngine::default();
        assert!(!engine.try_boost());
        engine.start(true);
        engine.begin_ride();
        assert!(!engine.try_boost());

        // 10 seconds at 80 RPM (800 rpm_x10) fills boost to 1000
        for _ in 0..100 {
            engine.step_tick(100, 800);
        }
        assert_eq!(engine.boost_charge, BOOST_CHARGE_MAX);
        assert!(engine.try_boost());
        assert_eq!(engine.boosts_used, 1);
        assert_eq!(engine.boost_active_ms, BOOST_DURATION_MS);
        // Cannot activate while active
        assert!(!engine.try_boost());

        // Drain boost (3s) + recharge (10s)
        for _ in 0..130 {
            engine.step_tick(100, 800);
        }
        assert!(engine.try_boost());
        assert_eq!(engine.boosts_used, 2);

        // Drain boost (3s) + pedal 15s -> the charge refills, the 3rd boost is refused
        for _ in 0..180 {
            engine.step_tick(100, 800);
        }
        assert!(!engine.try_boost());
        assert_eq!(engine.boosts_used, 2);
    }

    #[test]
    fn charge_keeps_filling_after_max_boosts_but_boost_is_refused() {
        let mut engine = riding(DEFAULT_TRACK_LENGTH_MM, 1);
        for _ in 0..20 {
            assert_eq!(engine.step_tick(500, 800), TICK_RIDING);
        }
        assert!(engine.try_boost());
        for _ in 0..6 {
            engine.step_tick(500, 800);
        }
        assert_eq!(engine.boost_active_ms, 0);
        assert_eq!(engine.boost_charge, 0);
        for _ in 0..20 {
            engine.step_tick(500, 800);
        }
        assert_eq!(engine.boost_charge, BOOST_CHARGE_MAX, "charge must keep filling to 1000");
        assert!(!engine.try_boost(), "max_boosts still refuses the boost");
        assert_eq!(engine.boosts_used, 1);
        assert_eq!(engine.boost_charge, BOOST_CHARGE_MAX, "a refused boost changes nothing");
    }

    #[test]
    fn wake_wait_rejects_begin_and_tick_and_wakes_through_start() {
        let mut engine = RideEngine::default();
        assert!(engine.start(false));
        assert_eq!(engine.state, RideState::WakeWait);
        let before = engine.clone();
        assert!(!engine.begin_ride(), "BEGIN_RIDE is accepted only in Countdown");
        assert_eq!(engine.step_tick(100, 900), TICK_REJECTED, "TICK is a no-op in WakeWait");
        assert_eq!(engine, before);
        assert!(engine.start(true), "START 1 wakes WakeWait into Countdown");
        assert_eq!(engine.state, RideState::Countdown);
        assert!(!engine.start(true), "START is rejected in Countdown");
        assert!(engine.begin_ride());
        assert!(!engine.start(true), "START is rejected in Ride");
    }

    #[test]
    fn reset_zeroes_every_ride_field_and_keeps_the_board() {
        let mut engine = riding(DEFAULT_TRACK_LENGTH_MM, 2);
        for _ in 0..25 {
            engine.step_tick(500, 900);
        }
        assert!(engine.try_boost());
        engine.step_tick(500, 0);
        engine.next_player_id = 7;
        engine.best_time_ms = 4_321;
        engine.completed_rides = 6;
        engine.reset();
        assert_eq!(engine.state, RideState::Attract);
        assert_eq!(
            (
                engine.distance_mm,
                engine.elapsed_ms,
                engine.speed_mms,
                engine.boosts_used,
                engine.boost_charge,
                engine.boost_active_ms,
                engine.idle_ms
            ),
            (0, 0, 0, 0, 0, 0, 0)
        );
        assert_eq!(
            (engine.next_player_id, engine.best_time_ms, engine.completed_rides),
            (7, 4_321, 6)
        );
        assert_eq!(engine.max_boosts, 2);
        assert_eq!(engine.track_length_mm, DEFAULT_TRACK_LENGTH_MM);
    }

    #[test]
    fn start_changes_only_state_and_begin_ride_clears_the_slate() {
        let mut engine = riding(50_000, 2);
        while engine.state == RideState::Ride {
            engine.step_tick(500, 1_100);
        }
        assert_eq!(engine.state, RideState::Finish);
        let mut expected = engine.clone();
        assert!(engine.start(true));
        expected.state = RideState::Countdown;
        assert_eq!(engine, expected, "START from Finish changes only state");
        assert_eq!(engine.distance_mm, 50_000);
        assert!(engine.begin_ride());
        assert_eq!((engine.distance_mm, engine.elapsed_ms, engine.speed_mms), (0, 0, 0));
    }

    #[test]
    fn abandon_keeps_boost_timer_as_the_protocol_does() {
        let mut engine = riding(DEFAULT_TRACK_LENGTH_MM, 2);
        engine.boost_active_ms = 2_000;
        engine.idle_ms = 9_900;
        assert_eq!(engine.step_tick(100, 0), TICK_ABANDONED);
        assert_eq!(engine.state, RideState::Attract);
        assert_eq!(engine.speed_mms, 0);
        assert_eq!(engine.boost_active_ms, 1_900);
    }

    #[test]
    fn counters_saturate_at_ten_to_the_fifteenth() {
        assert_eq!(MAX_COUNTER, 1_000_000_000_000_000, "the protocol ceiling is exactly 10^15");
        assert_eq!(sat_add(999_999_999_999_999, 5), 1_000_000_000_000_000);
        assert_eq!(sat_add(MAX_COUNTER - 1, 5), MAX_COUNTER);
        assert_eq!(sat_add(MAX_COUNTER, 0), MAX_COUNTER);
        assert_eq!(sat_add(u64::MAX, u64::MAX), MAX_COUNTER);
        assert_eq!(sat_add(2, 3), 5);

        let mut engine = riding(MAX_TRACK_LENGTH_MM, 2);
        engine.elapsed_ms = MAX_COUNTER - 100;
        engine.idle_ms = 0;
        engine.step_tick(500, 900);
        assert_eq!(engine.elapsed_ms, MAX_COUNTER);

        let mut engine = riding(1, 2);
        engine.completed_rides = MAX_COUNTER;
        engine.next_player_id = MAX_COUNTER;
        assert_eq!(engine.step_tick(500, 900), TICK_FINISHED);
        assert_eq!(engine.completed_rides, MAX_COUNTER);
        assert_eq!(engine.next_player_id, MAX_COUNTER);

        let mut slot = PrizeSlot::new(0, false, 0);
        slot.won_today = MAX_COUNTER - 1;
        assert!(slot.try_award(false));
        assert_eq!(slot.won_today, MAX_COUNTER);
        assert!(!slot.try_award(false), "won_today stops at 10^15");
        assert_eq!(slot.won_today, MAX_COUNTER);
    }

    #[test]
    fn valid_init_caps_match_the_protocol() {
        assert!(valid_init(1, 0, 0, 0, 0, 0));
        assert!(valid_init(MAX_TRACK_LENGTH_MM, 1_000, 1, MAX_PRIZE_COUNT, 1, MAX_PRIZE_COUNT));
        assert!(!valid_init(0, 2, 1, 3, 1, 2));
        assert!(!valid_init(MAX_TRACK_LENGTH_MM + 1, 2, 0, 0, 0, 0));
        assert!(!valid_init(50_000, 1_001, 1, 3, 1, 2));
        assert!(!valid_init(50_000, 2, 2, 3, 1, 2));
        assert!(!valid_init(50_000, 2, 1, 3, 7, 2));
        assert!(!valid_init(50_000, 2, 1, MAX_PRIZE_COUNT + 1, 1, 2));
        assert!(!valid_init(50_000, 2, 1, 3, 1, MAX_PRIZE_COUNT + 1));
        assert!(RideEngine::try_new(0, 2, 1, 3, 1, 2).is_none());
        let e = RideEngine::try_new(50_000, 3, 1, 4, 1, 2).unwrap();
        assert_eq!((e.track_length_mm, e.max_boosts, e.stocked), (50_000, 3, true));
        assert_eq!(e.prize, PrizeSlot::new(4, true, 2));

        let clamped = RideEngine::new(
            u64::MAX,
            u64::MAX,
            true,
            PrizeSlot::new(u64::MAX, true, u64::MAX),
        );
        assert_eq!(clamped.track_length_mm, MAX_TRACK_LENGTH_MM);
        assert_eq!(clamped.max_boosts, MAX_BOOSTS_CAP);
        assert_eq!(clamped.prize.start_stock, MAX_PRIZE_COUNT);
        assert_eq!(clamped.prize.stock, MAX_PRIZE_COUNT);
        assert_eq!(clamped.prize.day_limit, MAX_PRIZE_COUNT);
        assert_eq!(RideEngine::new(0, 2, false, PrizeSlot::new(0, false, 0)).track_length_mm, 1);
    }

    #[test]
    fn idle_for_ten_seconds_abandons_ride_without_counting() {
        let mut engine = RideEngine::default();
        engine.start(true);
        engine.begin_ride();
        engine.step_tick(100, 900);
        for _ in 0..100 {
            engine.step_tick(100, 0);
        }
        assert_eq!(engine.state, RideState::Attract);
        assert_eq!(engine.completed_rides, 0);
        assert_eq!(engine.next_player_id, 1);
    }

    #[test]
    fn ride_finishes_and_ranks_top_ten() {
        let mut engine = RideEngine::new(100_000, 2, false, PrizeSlot::new(0, false, 0));
        for rpm in [900u64, 1100, 600] {
            engine.start(true);
            engine.begin_ride();
            for _ in 0..200 {
                if engine.state == RideState::Finish {
                    break;
                }
                engine.step_tick(100, rpm);
            }
            assert_eq!(engine.state, RideState::Finish);
        }
        assert_eq!(engine.completed_rides, 3);
        assert_eq!(engine.leaderboard.len(), 3);
        // Fastest rider was player #2 (1100 rpm)
        assert_eq!(engine.leaderboard[0].player_id, 2);
        assert_eq!(engine.best_time_ms, engine.leaderboard[0].time_ms);
    }

    #[test]
    fn prize_stock_and_daily_cap_never_over_award() {
        let mut engine = RideEngine::new(100_000, 2, true, PrizeSlot::new(3, true, 2));
        assert!(engine.try_award_prize());
        assert!(engine.try_award_prize());
        // Daily cap hit (2 of 2) even though 1 stock remains
        assert!(!engine.try_award_prize());
        assert_eq!(engine.prize.stock, 1);
        assert_eq!(engine.prize.won_today, 2);

        engine.day_rollover();
        assert!(engine.try_award_prize());
        // Stock now 0
        assert!(!engine.try_award_prize());
        assert_eq!(engine.prize.stock, 0);

        engine.refill_stock();
        assert_eq!(engine.prize.stock, 3);
    }
}
