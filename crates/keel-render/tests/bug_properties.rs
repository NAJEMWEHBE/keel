//! Seeded property tests covering historical bugs in `keel-render`.

use keel_core::{PrizeTierConfig, RideState, SkinPack};
use keel_render::KeelSession;

const SEED: u64 = 0x4b45_454c_1000_2026;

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

#[test]
fn prize_max_time_limit_property() {
    let mut rng = Rng::new(SEED ^ 0x21);
    let mut won_hits = 0usize;
    let mut too_slow_hits = 0usize;
    let mut exact_hits = 0usize;

    for case in 0..80u64 {
        let track_mm = 15_000 + rng.range(60_000);
        let rpm_x10 = 400 + rng.range(900);
        // Compute rough finish time first using a dry-run session so half of cases test below/above/exact.
        let mut probe = KeelSession::new(SkinPack::default());
        probe.engine.track_length_mm = track_mm;
        probe.autopedal_rpm_x10 = rpm_x10;
        probe.engine.start(true);
        probe.engine.begin_ride();
        for i in 1..=500 {
            if probe.engine.state == RideState::Finish {
                break;
            }
            probe.tick(i * 100);
        }
        assert_eq!(probe.engine.state, RideState::Finish, "seed={SEED:#x} case={case} probe did not finish");
        let elapsed = probe.engine.elapsed_ms;
        let max_time_ms = match case % 3 {
            0 => elapsed.saturating_sub(1 + rng.range(500)),
            1 => elapsed,
            _ => elapsed.saturating_add(1 + rng.range(500)),
        };

        let mut skin = SkinPack::default();
        skin.prize_tiers.push(PrizeTierConfig {
            id: "timed".into(),
            label_en: "Timed".into(),
            label_ar: "مؤقت".into(),
            max_time_ms,
            stock: 5,
            has_cap: true,
            day_limit: 5,
        });
        let mut session = KeelSession::new(skin).with_in_memory_prizes();
        session.engine.track_length_mm = track_mm;
        session.autopedal_rpm_x10 = rpm_x10;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=500 {
            if session.engine.state == RideState::Finish {
                break;
            }
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::Finish);
        assert_eq!(session.engine.elapsed_ms, elapsed);

        if elapsed <= max_time_ms {
            if elapsed == max_time_ms {
                exact_hits += 1;
            } else {
                won_hits += 1;
            }
            assert_eq!(
                session.last_prize_tier.as_deref(),
                Some("timed"),
                "seed={SEED:#x} case={case} elapsed={elapsed} <= max={max_time_ms} should award"
            );
            assert_eq!(session.engine.prize.stock, 4);
        } else {
            too_slow_hits += 1;
            assert!(
                session.last_prize_tier.is_none(),
                "seed={SEED:#x} case={case} elapsed={elapsed} > max={max_time_ms} must NOT award"
            );
            assert_eq!(session.engine.prize.stock, 5);
        }
    }

    assert!(won_hits > 15, "won_hits={won_hits}");
    assert!(exact_hits > 15, "exact_hits={exact_hits}");
    assert!(too_slow_hits > 15, "too_slow_hits={too_slow_hits}");
}
