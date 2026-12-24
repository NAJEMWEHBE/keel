//! Property tests for `SkinPack::from_json_str` prize tier validation.

use keel_core::{PrizeTierConfig, SkinPack};

const SEED: u64 = 0x534b_494e_5449_4552;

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

fn tier(id: String, max_time_ms: u64, stock: u64) -> PrizeTierConfig {
    PrizeTierConfig {
        id,
        label_en: "Prize".into(),
        label_ar: "جائزة".into(),
        max_time_ms,
        stock,
        has_cap: false,
        day_limit: 0,
    }
}

#[test]
fn skin_rejects_duplicate_prize_tier_ids_and_accepts_unique() {
    let mut rng = Rng::new(SEED);
    let mut valid_hits = 0usize;
    let mut dup_hits = 0usize;

    for case in 0..200u64 {
        let count = 2 + rng.range(5) as usize;
        let mut tiers: Vec<PrizeTierConfig> = (0..count)
            .map(|i| {
                tier(
                    format!("tier-{case}-{i}"),
                    1_000 + rng.range(60_000),
                    rng.range(10),
                )
            })
            .collect();
        let make_dup = case % 2 == 1;
        let dup_id = if make_dup {
            let src = rng.range(count as u64) as usize;
            let mut dst = rng.range(count as u64) as usize;
            if dst == src {
                dst = (dst + 1) % count;
            }
            let id = tiers[src].id.clone();
            tiers[dst].id = id.clone();
            Some(id)
        } else {
            None
        };

        let skin = SkinPack {
            prize_tiers: tiers,
            ..SkinPack::default()
        };
        let json = serde_json::to_string(&skin).unwrap();
        let parsed = SkinPack::from_json_str(&json);

        if let Some(expected_id) = dup_id {
            dup_hits += 1;
            let err = parsed
                .expect_err(&format!(
                    "seed={SEED:#x} case={case} duplicate tier id {expected_id:?} must be rejected"
                ))
                .to_string();
            assert!(
                err.contains("duplicate prize tier id") && err.contains(&expected_id),
                "seed={SEED:#x} case={case} unexpected error for {expected_id:?}: {err}"
            );
        } else {
            valid_hits += 1;
            let ok = parsed.unwrap_or_else(|e| {
                panic!("seed={SEED:#x} case={case} valid unique skin failed to load: {e}")
            });
            assert_eq!(ok.prize_tiers.len(), count);
        }
    }

    assert_eq!(valid_hits, 100);
    assert_eq!(dup_hits, 100);
}

#[test]
fn skin_rejects_blank_prize_tier_id() {
    for bad_id in ["", "   ", "\t\n"] {
        let skin = SkinPack {
            prize_tiers: vec![tier(bad_id.into(), 60_000, 3)],
            ..SkinPack::default()
        };
        let json = serde_json::to_string(&skin).unwrap();
        let err = SkinPack::from_json_str(&json)
            .expect_err(&format!("blank tier id {bad_id:?} must be rejected"))
            .to_string();
        assert!(
            err.to_ascii_lowercase().contains("empty"),
            "unexpected error for blank tier id {bad_id:?}: {err}"
        );
    }
}
