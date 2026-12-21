//! The Rattle oracle line protocol (`rattle-brain/PROTOCOL.md`) on top of
//! [`RideEngine`], so the Rust brain can be replayed against the proved
//! oracle and the JavaScript reference line for line.

use crate::brain::{PrizeSlot, RideEngine, RideState};

/// One oracle session: the engine (which carries the prize slot and the
/// `stocked` flag) as `INIT` last set it.
#[derive(Debug, Clone, Default)]
pub struct OracleContext {
    pub engine: RideEngine,
}

impl OracleContext {
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs one command line. Returns `None` for a blank line (no reply),
    /// otherwise the exact reply line (21 fields, or `ERR`).
    pub fn run_line(&mut self, line: &str) -> Option<String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (&cmd, args) = words.split_first()?;
        Some(self.run(cmd, args).unwrap_or_else(|| "ERR".to_string()))
    }

    fn run(&mut self, cmd: &str, args: &[&str]) -> Option<String> {
        let nums = args.iter().map(|a| parse_u64(a)).collect::<Option<Vec<u64>>>()?;
        let e = &mut self.engine;
        let (tag, result) = match (cmd, nums.as_slice()) {
            ("INIT", &[track, boosts, stocked, stock, cap, limit]) => {
                match RideEngine::try_new(track, boosts, stocked, stock, cap, limit) {
                    Some(engine) => {
                        *e = engine;
                        ("INIT", 1)
                    }
                    None => ("INIT", 0),
                }
            }
            ("START", &[awake]) => ("START", u64::from(e.start(awake != 0))),
            ("BEGIN_RIDE", &[]) => ("BEGIN", u64::from(e.begin_ride())),
            ("TICK", &[dt, rpm]) => ("TICK", e.step_tick(dt, rpm)),
            ("BOOST", &[]) => ("BOOST", u64::from(e.try_boost())),
            ("RESET", &[]) => {
                e.reset();
                ("RESET", 1)
            }
            ("AWARD", &[]) => ("AWARD", u64::from(e.try_award_prize())),
            ("ROLLOVER", &[]) => {
                e.day_rollover();
                ("ROLLOVER", 1)
            }
            ("REFILL", &[]) => {
                e.refill_stock();
                ("REFILL", 1)
            }
            ("STATE", &[]) => ("STATE", 1),
            _ => return None,
        };
        Some(format_reply(tag, result, &self.engine))
    }

    /// Runs a whole trace and returns the reply lines.
    pub fn run_trace<'a>(&mut self, lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        lines.into_iter().filter_map(|l| self.run_line(l)).collect()
    }
}

/// Decimal `u64` with digits only (no sign, no spaces), as the oracle reads it.
fn parse_u64(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// The 21-field reply line of the protocol.
pub fn format_reply(tag: &str, result: u64, e: &RideEngine) -> String {
    let p: &PrizeSlot = &e.prize;
    let state: u64 = match e.state {
        RideState::Attract => 0,
        RideState::WakeWait => 1,
        RideState::Countdown => 2,
        RideState::Ride => 3,
        RideState::Finish => 4,
    };
    format!(
        "{tag} {result} {state} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
        e.track_length_mm,
        e.distance_mm,
        e.elapsed_ms,
        e.speed_mms,
        e.boost_charge,
        e.boost_active_ms,
        e.boosts_used,
        e.max_boosts,
        e.idle_ms,
        e.next_player_id,
        e.best_time_ms,
        e.completed_rides,
        u64::from(e.stocked),
        p.stock,
        p.start_stock,
        u64::from(p.has_cap),
        p.day_limit,
        p.won_today,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_context_matches_protocol_start_values() {
        let mut ctx = OracleContext::new();
        assert_eq!(
            ctx.run_line("STATE").unwrap(),
            "STATE 1 0 1200000 0 0 0 0 0 0 2 0 1 0 0 0 0 0 0 0 0"
        );
        assert_eq!(ctx.run_line("   "), None);
    }

    #[test]
    fn malformed_lines_reply_err_and_change_nothing() {
        let mut ctx = OracleContext::new();
        for bad in ["JUMP", "TICK 5", "INIT 1 2", "START", "BOOST 1", "STATE now", "RESET 0", "AWARD 2", "TICK +5 9", "TICK -1 9"] {
            assert_eq!(ctx.run_line(bad).unwrap(), "ERR", "{bad}");
        }
        assert_eq!(ctx.engine, RideEngine::default());
    }
}
