//! Tests for custom-skin prize safety: best-tier priority regardless of skin
//! order, zero-stock refusal in both stores, and seeded property checks.

use keel_core::{PrizeTierConfig, RideState, SkinPack};
use keel_render::KeelSession;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const SEED: u64 = 0x5052_495a_4553_2026;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "keel-prize-safety-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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
    fn bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }
}

fn tier(id: &str, max_time_ms: u64, stock: u64, has_cap: bool, day_limit: u64) -> PrizeTierConfig {
    PrizeTierConfig {
        id: id.into(),
        label_en: id.into(),
        label_ar: id.into(),
        max_time_ms,
        stock,
        has_cap,
        day_limit,
    }
}

fn finish_ride(session: &mut KeelSession, clock: &mut u64, track_mm: u64, rpm_x10: u64) -> u64 {
    session.engine.track_length_mm = track_mm;
    session.autopedal_rpm_x10 = rpm_x10;
    session.engine.start(true);
    session.engine.begin_ride();
    for _ in 0..500 {
        *clock += 100;
        session.tick(*clock);
        if session.engine.state == RideState::Finish {
            let elapsed = session.engine.elapsed_ms;
            session.autopedal_rpm_x10 = 0;
            session.engine.reset();
            return elapsed;
        }
    }
    panic!("ride did not finish");
}

#[test]
fn bronze_listed_before_gold_still_awards_gold_when_earned() {
    let dir = TempDir::new("tier-order");
    let skin = SkinPack {
        // Intentionally list the easiest tier first.
        prize_tiers: vec![
            tier("bronze", 60_000, 2, false, 0),
            tier("gold", 15_000, 1, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut clock = 0u64;
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();

    // Fast ride qualifies for both -> gold must win.
    let elapsed = finish_ride(&mut session, &mut clock, 30_000, 1_100);
    assert!(elapsed <= 15_000);
    assert_eq!(
        session.last_prize_tier.as_deref(),
        Some("gold"),
        "best earned tier (gold) must beat bronze listed first"
    );

    // Gold is now out of stock -> next fast ride falls back to bronze.
    let elapsed2 = finish_ride(&mut session, &mut clock, 30_000, 1_100);
    assert!(elapsed2 <= 15_000);
    assert_eq!(session.last_prize_tier.as_deref(), Some("bronze"));
}

#[test]
fn in_memory_bronze_before_gold_awards_gold_then_falls_through_to_bronze() {
    let skin = SkinPack {
        prize_tiers: vec![
            tier("bronze", 60_000, 2, false, 0),
            tier("gold", 15_000, 1, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut clock = 0u64;
    let mut session = KeelSession::new(skin).with_in_memory_prizes();

    let elapsed = finish_ride(&mut session, &mut clock, 30_000, 1_100);
    assert!(elapsed <= 15_000);
    assert_eq!(session.last_prize_tier.as_deref(), Some("gold"));

    let elapsed2 = finish_ride(&mut session, &mut clock, 30_000, 1_100);
    assert!(elapsed2 <= 15_000);
    assert_eq!(session.last_prize_tier.as_deref(), Some("bronze"));
}

#[test]
fn zero_stock_with_daily_cap_never_awards_in_memory_or_storage() {
    let skin = SkinPack {
        prize_tiers: vec![tier("capped-empty", 60_000, 0, true, 5)],
        ..SkinPack::default()
    };

    // In-memory store
    let mut mem = KeelSession::new(skin.clone()).with_in_memory_prizes();
    let mut clock = 0u64;
    let elapsed = finish_ride(&mut mem, &mut clock, 30_000, 1_100);
    assert!(elapsed <= 60_000);
    assert!(
        mem.last_prize_tier.is_none(),
        "stock=0 with daily cap must never award in memory, got {:?}",
        mem.last_prize_tier
    );
    assert_eq!(mem.engine.prize.won_today, 0);

    // SQLite store
    let dir = TempDir::new("zero-stock-db");
    let mut db_session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    let elapsed_db = finish_ride(&mut db_session, &mut clock, 30_000, 1_100);
    assert!(elapsed_db <= 60_000);
    assert!(
        db_session.last_prize_tier.is_none(),
        "stock=0 with daily cap must never award in SQLite, got {:?}",
        db_session.last_prize_tier
    );
    assert_eq!(db_session.engine.prize.won_today, 0);
}

#[test]
fn skin_stock_dropped_to_zero_on_restart_never_awards_db_leftover_and_warns_staff() {
    let dir = TempDir::new("stock-dropped-zero");
    let mut clock = 0u64;

    // Boot 1: gold starts with stock 3, win 1 (DB now holds stock 2).
    let skin_v1 = SkinPack {
        prize_tiers: vec![tier("gold", 60_000, 3, false, 0)],
        ..SkinPack::default()
    };
    let mut s1 = KeelSession::with_storage(skin_v1, None, &dir.0).unwrap();
    finish_ride(&mut s1, &mut clock, 20_000, 1_100);
    assert_eq!(s1.last_prize_tier.as_deref(), Some("gold"));
    drop(s1);

    // Boot 2: operator sets skin stock to 0 -> must NEVER award despite DB stock 2.
    let skin_v2 = SkinPack {
        prize_tiers: vec![tier("gold", 60_000, 0, false, 0)],
        ..SkinPack::default()
    };
    let mut s2 = KeelSession::with_storage(skin_v2, None, &dir.0).unwrap();
    finish_ride(&mut s2, &mut clock, 20_000, 1_100);
    assert!(
        s2.last_prize_tier.is_none(),
        "configured stock 0 must never award even if DB retains old stock, got {:?}",
        s2.last_prize_tier
    );
    assert!(
        s2.storage_warnings
            .iter()
            .any(|w| w == "PRIZE TIER 1 HAS NO STOCK"),
        "staff warnings must use tier number instead of skin id: {:?}",
        s2.storage_warnings
    );
    assert!(
        !s2.staff_status.contains("gold"),
        "staff_status must never echo skin tier id: {:?}",
        s2.staff_status
    );
}

#[test]
fn zero_max_time_tier_is_skipped_and_does_not_block_or_take_staff_slot() {
    let dir = TempDir::new("zero-max-time");
    let skin = SkinPack {
        prize_tiers: vec![
            tier("impossible", 0, 5, false, 0),
            tier("real", 60_000, 2, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut clock = 0u64;
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    // Staff HUD slot must show the real tier (stock 2), not the impossible 0 ms tier (stock 5).
    assert_eq!(session.engine.prize.start_stock, 2);
    assert_eq!(
        session.engine.prize.left_for_slot(session.engine.stocked),
        2
    );
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(session.last_prize_tier.as_deref(), Some("real"));
}

#[test]
fn primary_staff_slot_follows_best_tier_when_bronze_listed_before_gold() {
    let dir = TempDir::new("staff-slot-order");
    let skin = SkinPack {
        prize_tiers: vec![
            tier("bronze", 60_000, 9, false, 0),
            tier("gold", 15_000, 2, false, 0),
        ],
        ..SkinPack::default()
    };
    let session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    assert_eq!(
        session.engine.prize.start_stock, 2,
        "staff slot must track best tier (gold, stock 2), not bronze (stock 9)"
    );
    assert_eq!(
        session.engine.prize.left_for_slot(session.engine.stocked),
        2
    );
}

#[test]
fn session_without_data_dir_disables_prizes_and_refuses_restock() {
    let skin = SkinPack {
        prize_tiers: vec![tier("gold", 60_000, 2, true, 2)],
        ..SkinPack::default()
    };
    let mut session = KeelSession::with_assets(skin, None);
    let mut clock = 0u64;
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert!(
        session.last_prize_tier.is_none(),
        "desktop/no-data-dir session must not award prizes without lasting storage, got {:?}",
        session.last_prize_tier
    );
    assert!(session.staff_status.contains("storage disabled"));

    // Opening staff menu keeps the reason visible.
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    assert!(
        session.staff_status.contains("storage disabled"),
        "menu must keep reason visible: {:?}",
        session.staff_status
    );

    // Restock must report prizes are off and why instead of "PRIZES RESTOCKED".
    session.on_button(keel_render::renderer::BUTTON_LEFT, true);
    assert!(
        session.staff_status != "PRIZES RESTOCKED"
            && session
                .staff_status
                .to_ascii_lowercase()
                .contains("disabled"),
        "restock while prizes disabled gave misleading status: {:?}",
        session.staff_status
    );

    // Starting a new event must keep prizes disabled.
    session.staff_new_event("Retry Event").unwrap();
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert!(
        session.last_prize_tier.is_none(),
        "new event must not re-enable prizes without lasting storage"
    );
    assert_eq!(
        session.engine.prize.left_for_slot(session.engine.stocked),
        0
    );
}

#[test]
fn in_memory_and_sqlite_stores_match_on_random_tiers_order_stock_and_caps() {
    let mut rng = Rng::new(SEED ^ 0x99);
    for run in 0..10u64 {
        let dir = TempDir::new(&format!("parity-{run}"));
        let mut tiers = vec![
            tier("zero-time", 0, 3, false, 0),
            tier("gold", 2_500, rng.range(4), rng.bool(), rng.range(3)),
            tier("silver", 5_000, rng.range(4), rng.bool(), rng.range(3)),
            tier("bronze", 60_000, rng.range(4), rng.bool(), rng.range(3)),
        ];
        for i in (1..tiers.len()).rev() {
            let j = rng.range(i as u64 + 1) as usize;
            tiers.swap(i, j);
        }
        let skin = SkinPack {
            prize_tiers: tiers,
            ..SkinPack::default()
        };
        let mut clock_db = 0u64;
        let mut clock_mem = 0u64;
        let mut db_s = KeelSession::with_storage(skin.clone(), None, &dir.0).unwrap();
        let mut mem_s = KeelSession::new(skin.clone()).with_in_memory_prizes();

        for ride_idx in 0..12u64 {
            let (track_mm, rpm_x10) = match rng.range(3) {
                0 => (20_000, 1_100),
                1 => (70_000, 1_100),
                _ => (90_000, 600),
            };
            let e_db = finish_ride(&mut db_s, &mut clock_db, track_mm, rpm_x10);
            let e_mem = finish_ride(&mut mem_s, &mut clock_mem, track_mm, rpm_x10);
            assert_eq!(e_db, e_mem);
            assert_eq!(
                mem_s.last_prize_tier, db_s.last_prize_tier,
                "seed={SEED:#x} run={run} ride={ride_idx} elapsed={e_db} mem={:?} db={:?}",
                mem_s.last_prize_tier, db_s.last_prize_tier
            );
        }
    }
}

#[test]
fn staff_menu_overlay_shows_stock_zero_warning_after_opening() {
    let dir = TempDir::new("menu-stock-zero-overlay");
    let mut clock = 0u64;

    let skin_v1 = SkinPack {
        prize_tiers: vec![
            tier("silver", 60_000, 3, false, 0),
            tier("SECRET_TIER_ID", 60_000, 3, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut s1 = KeelSession::with_storage(skin_v1, None, &dir.0).unwrap();
    finish_ride(&mut s1, &mut clock, 20_000, 1_100);
    drop(s1);

    let skin_v2 = SkinPack {
        prize_tiers: vec![
            tier("silver", 60_000, 3, false, 0),
            tier("SECRET_TIER_ID", 60_000, 0, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut s2 = KeelSession::with_storage(skin_v2, None, &dir.0).unwrap();
    // Open the menu the way staff do and assert on the actual drawn overlay text.
    s2.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    let overlay = s2.overlay_commands(2160, 3840);
    assert!(
        overlay.contains("PRIZE TIER 2 HAS NO STOCK"),
        "opened staff menu overlay must show tier-number stock-0 warning: {overlay}"
    );
    assert!(
        !overlay.contains("SECRET_TIER_ID"),
        "opened staff menu overlay must never draw the skin tier id: {overlay}"
    );
}

#[test]
fn staff_menu_overlay_shows_all_boot_warnings_not_only_last() {
    let dir = TempDir::new("menu-all-warnings");
    let skin = SkinPack {
        prize_tiers: vec![
            tier("gold", 60_000, 0, false, 0),
            tier("silver", 60_000, 0, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    let overlay = session.overlay_commands(2160, 3840);
    assert!(
        overlay.contains("PRIZE TIER 1 HAS NO STOCK") && overlay.contains("(+1 MORE)"),
        "staff menu overlay must show first warning plus (+1 MORE), got: {overlay}"
    );
}

#[test]
fn in_memory_restock_refills_all_depleted_tiers() {
    let skin = SkinPack {
        prize_tiers: vec![
            tier("gold", 15_000, 1, false, 0),
            tier("bronze", 60_000, 1, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut clock = 0u64;
    let mut session = KeelSession::new(skin).with_in_memory_prizes();

    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(session.last_prize_tier.as_deref(), Some("gold"));
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(session.last_prize_tier.as_deref(), Some("bronze"));
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(session.last_prize_tier, None);

    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    session.on_button(keel_render::renderer::BUTTON_LEFT, true);
    assert_eq!(session.staff_status, "PRIZES RESTOCKED");

    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(
        session.last_prize_tier.as_deref(),
        Some("gold"),
        "restock must refill gold in memory"
    );
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(
        session.last_prize_tier.as_deref(),
        Some("bronze"),
        "restock must refill bronze in memory"
    );
}

#[test]
fn restock_when_every_tier_stock_is_zero_says_nothing_to_restock() {
    let dir = TempDir::new("restock-all-zero");
    let skin = SkinPack {
        prize_tiers: vec![tier("gold", 60_000, 0, false, 0)],
        ..SkinPack::default()
    };
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    session.on_button(keel_render::renderer::BUTTON_LEFT, true);
    assert_eq!(
        session.staff_status, "NOTHING TO RESTOCK",
        "restocking with every tier at stock 0 must not claim PRIZES RESTOCKED"
    );
}

#[test]
fn warnings_are_deduplicated_across_new_events() {
    let dir = TempDir::new("dedup-warnings");
    let skin = SkinPack {
        prize_tiers: vec![tier("gold", 60_000, 0, false, 0)],
        ..SkinPack::default()
    };
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    assert_eq!(session.storage_warnings.len(), 1);
    for i in 0..5 {
        session.staff_new_event(&format!("Event {i}")).unwrap();
    }
    assert_eq!(
        session.storage_warnings.len(),
        1,
        "repeated identical warnings must not pile up: {:?}",
        session.storage_warnings
    );
}

#[test]
fn format_staff_warnings_bounds_length_and_counts_property() {
    assert_eq!(keel_render::renderer::format_staff_warnings(&[]), "");
    let cap = keel_render::renderer::STAFF_STATUS_MAX_CHARS;
    for n in 1..=200usize {
        let first = format!("WARN-{n}-{}", "X".repeat((n * 3) % 140));
        let mut warnings = vec![first.clone()];
        for i in 1..n {
            warnings.push(format!("extra warning {i}"));
        }
        let line = keel_render::renderer::format_staff_warnings(&warnings);
        let len = line.chars().count();
        assert!(!line.is_empty(), "n={n}: status line must not be empty");
        assert!(
            len <= cap,
            "n={n}: line len {len} exceeded cap {cap}: {line:?}"
        );
        let prefix = format!("WARN-{n}-");
        assert!(
            line.starts_with(&prefix),
            "n={n}: first warning prefix {prefix:?} lost in {line:?}"
        );
        if n > 1 {
            let suffix = format!("(+{} MORE)", n - 1);
            assert!(
                line.ends_with(&suffix),
                "n={n}: expected suffix {suffix:?} in {line:?}"
            );
        }
    }
}

#[test]
fn lone_zero_time_tier_says_nothing_to_restock() {
    let dir = TempDir::new("zero-time-restock");
    let skin = SkinPack {
        prize_tiers: vec![tier("impossible", 0, 5, false, 0)],
        ..SkinPack::default()
    };
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    session.on_button(keel_render::renderer::BUTTON_LEFT, true);
    assert_eq!(
        session.staff_status, "NOTHING TO RESTOCK",
        "lone zero-time tier cannot be refilled so must report NOTHING TO RESTOCK"
    );
}

#[test]
fn one_empty_tier_does_not_block_restock_of_other_tiers() {
    let dir = TempDir::new("one-empty-restock");
    let skin = SkinPack {
        prize_tiers: vec![
            tier("gold", 15_000, 0, false, 0),
            tier("bronze", 60_000, 1, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut clock = 0u64;
    let mut session = KeelSession::with_storage(skin, None, &dir.0).unwrap();
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(session.last_prize_tier.as_deref(), Some("bronze"));
    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(session.last_prize_tier, None);

    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    session.on_button(keel_render::renderer::BUTTON_LEFT, true);
    assert_eq!(session.staff_status, "PRIZES RESTOCKED");

    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert_eq!(
        session.last_prize_tier.as_deref(),
        Some("bronze"),
        "restock must refill bronze even though gold has stock 0"
    );
}

#[test]
fn clamp_staff_line_and_warnings_handle_multibyte_arabic_and_emoji_by_chars() {
    let cap = keel_render::renderer::STAFF_STATUS_MAX_CHARS;
    let long_ar = "تحذير-".repeat(40);
    let long_emoji = "🚨".repeat(120);
    for input in [long_ar.as_str(), long_emoji.as_str()] {
        let clamped = keel_render::renderer::clamp_staff_line(input);
        assert!(
            clamped.chars().count() <= cap,
            "clamped exceeded cap: {}",
            clamped.chars().count()
        );
        assert!(!clamped.is_empty());
        let warnings = vec![input.to_string(), "second".to_string()];
        let line = keel_render::renderer::format_staff_warnings(&warnings);
        assert!(
            line.chars().count() <= cap,
            "formatted exceeded cap: {}",
            line.chars().count()
        );
        assert!(line.ends_with("(+1 MORE)"));
    }

    // "ride not saved" must always come first, even after a refused skin warning.
    let warnings = vec![
        "SKIN REFUSED: duplicate prize tier id".to_string(),
        "ride not saved: disk full".to_string(),
    ];
    let line = keel_render::renderer::format_staff_warnings(&warnings);
    assert!(
        line.starts_with("ride not saved:") && line.ends_with("(+1 MORE)"),
        "ride not saved must come first: {line:?}"
    );
    for urgent in [
        "abandoned ride not saved: disk full",
        "storage disabled: db locked",
    ] {
        let ws = vec![
            "SKIN REFUSED: duplicate prize tier id".to_string(),
            urgent.to_string(),
        ];
        let got = keel_render::renderer::format_staff_warnings(&ws);
        assert!(
            got.starts_with(urgent) && got.ends_with("(+1 MORE)"),
            "{urgent:?} must come before refused skin: {got:?}"
        );
    }
}

#[test]
fn ride_not_saved_warning_clears_after_later_successful_save() {
    let dir = TempDir::new("clear-ride-not-saved");
    let mut clock = 0u64;
    let mut session = KeelSession::with_storage(SkinPack::default(), None, &dir.0).unwrap();
    session
        .storage_warnings
        .push("ride not saved: temporary io error".into());
    session
        .storage_warnings
        .push("abandoned ride not saved: temporary io error".into());
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    assert!(session.staff_status.contains("ride not saved"));
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);

    finish_ride(&mut session, &mut clock, 20_000, 1_100);
    assert!(
        !session
            .storage_warnings
            .iter()
            .any(|w| w.starts_with("ride not saved") || w.starts_with("abandoned ride not saved")),
        "save warnings must clear after successful save: {:?}",
        session.storage_warnings
    );
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    assert!(
        !session.staff_status.contains("not saved"),
        "menu must stop showing stale save error: {:?}",
        session.staff_status
    );
}

#[test]
fn default_staff_status_shows_ride_not_saved_before_refusal_and_caps_restock_line() {
    let cap = keel_render::renderer::STAFF_STATUS_MAX_CHARS;
    let mut session = KeelSession::new(SkinPack::default());
    session.disable_prizes("SKIN REFUSED: duplicate prize tier id".into());
    session
        .storage_warnings
        .push("ride not saved: disk full".into());
    session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    assert!(
        session.staff_status.starts_with("ride not saved:")
            && session.staff_status.ends_with("(+1 MORE)"),
        "ride not saved must beat refused-skin status in open menu: {:?}",
        session.staff_status
    );

    // Restock error line must stay within STAFF_STATUS_MAX_CHARS (even with long reason).
    let long_reason = format!("storage disabled: {}", "E".repeat(200));
    let mut s2 = KeelSession::new(SkinPack::default());
    s2.disable_prizes(long_reason);
    s2.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    s2.on_button(keel_render::renderer::BUTTON_LEFT, true);
    assert!(
        s2.staff_status.chars().count() <= cap,
        "restock staff_status exceeded {cap} chars: {} ({:?})",
        s2.staff_status.chars().count(),
        s2.staff_status
    );
}

#[test]
fn prize_safety_property_random_order_stock_caps_and_restarts() {
    let mut rng = Rng::new(SEED ^ 0x42);

    for run in 0..12u64 {
        let dir = TempDir::new(&format!("prop-{run}"));
        let mut tiers = vec![
            tier("gold", 2_500, rng.range(4), rng.bool(), rng.range(3)),
            tier("silver", 5_000, rng.range(4), rng.bool(), rng.range(3)),
            tier("bronze", 60_000, rng.range(4), rng.bool(), rng.range(3)),
        ];
        // Shuffle tier order with Fisher-Yates.
        for i in (1..tiers.len()).rev() {
            let j = rng.range(i as u64 + 1) as usize;
            tiers.swap(i, j);
        }

        // Independent shadow tracker keyed by tier id.
        let mut remaining_stock = std::collections::HashMap::<String, u64>::new();
        let mut won_today = std::collections::HashMap::<String, u64>::new();
        let mut max_time = std::collections::HashMap::<String, u64>::new();
        let mut caps = std::collections::HashMap::<String, (bool, u64)>::new();
        for t in &tiers {
            remaining_stock.insert(t.id.clone(), t.stock);
            won_today.insert(t.id.clone(), 0);
            max_time.insert(t.id.clone(), t.max_time_ms);
            caps.insert(t.id.clone(), (t.has_cap, t.day_limit));
        }

        let skin = SkinPack {
            prize_tiers: tiers,
            ..SkinPack::default()
        };
        let mut clock = 0u64;
        let mut session = KeelSession::with_storage(skin.clone(), None, &dir.0).unwrap();

        for ride_idx in 0..10u64 {
            if ride_idx > 0 && rng.range(3) == 0 {
                // Simulate a kiosk restart reopening keel.db.
                drop(session);
                session = KeelSession::with_storage(skin.clone(), None, &dir.0).unwrap();
            }
            let (track_mm, rpm_x10) = match rng.range(3) {
                0 => (20_000, 1_100), // fast (gold-eligible)
                1 => (70_000, 1_100), // medium (silver-eligible)
                _ => (90_000, 600),   // slow (bronze-eligible)
            };
            let elapsed = finish_ride(&mut session, &mut clock, track_mm, rpm_x10);

            // Compute best available qualifying tier (strictest max_time_ms).
            let mut candidates: Vec<&PrizeTierConfig> = skin
                .prize_tiers
                .iter()
                .filter(|t| {
                    let stock = remaining_stock[&t.id];
                    let wins = won_today[&t.id];
                    let (has_cap, day_limit) = caps[&t.id];
                    elapsed <= t.max_time_ms && stock > 0 && (!has_cap || wins < day_limit)
                })
                .collect();
            candidates.sort_by_key(|t| t.max_time_ms);
            let expected = candidates.first().map(|t| t.id.as_str());

            assert_eq!(
                session.last_prize_tier.as_deref(),
                expected,
                "seed={SEED:#x} run={run} ride={ride_idx} elapsed={elapsed} order={:?}",
                skin.prize_tiers
                    .iter()
                    .map(|t| (&t.id, t.max_time_ms))
                    .collect::<Vec<_>>()
            );
            if let Some(id) = expected {
                *remaining_stock.get_mut(id).unwrap() -= 1;
                *won_today.get_mut(id).unwrap() += 1;
            }
        }
    }
}

#[test]
fn restock_skips_journal_row_for_zero_stock_tier() {
    let dir = TempDir::new("restock-skip-zero-journal");
    let skin_v1 = SkinPack {
        prize_tiers: vec![
            tier("silver", 60_000, 3, false, 0),
            tier("EMPTY_TIER", 60_000, 3, false, 0),
        ],
        ..SkinPack::default()
    };
    let s1 = KeelSession::with_storage(skin_v1, None, &dir.0).unwrap();
    let event_id = s1.event_id().unwrap().to_string();
    drop(s1);

    // Restart with EMPTY_TIER dropped to stock 0 while it still exists in prize_tiers.
    let skin_v2 = SkinPack {
        prize_tiers: vec![
            tier("silver", 60_000, 3, false, 0),
            tier("EMPTY_TIER", 60_000, 0, false, 0),
        ],
        ..SkinPack::default()
    };
    let mut s2 = KeelSession::with_storage(skin_v2, None, &dir.0).unwrap();
    s2.staff_restock_prizes().unwrap();
    drop(s2);

    let db = keel_db::KeelDb::open(&dir.0.join("keel.db")).unwrap();
    let empty_restocks = db
        .prize_journal(&event_id, "EMPTY_TIER")
        .unwrap()
        .into_iter()
        .filter(|e| e.action == keel_db::JournalAction::Restock)
        .count();
    let silver_restocks = db
        .prize_journal(&event_id, "silver")
        .unwrap()
        .into_iter()
        .filter(|e| e.action == keel_db::JournalAction::Restock)
        .count();
    assert_eq!(
        empty_restocks, 0,
        "restock must not write a journal row for a tier with configured stock 0"
    );
    assert_eq!(silver_restocks, 1, "active tier must still be restocked");
}

#[test]
fn storage_errors_never_leak_ids_paths_or_raw_errors_to_staff() {
    let dir = TempDir::new("sanitize-storage-errors");
    let secret_id = "SECRET_UPSERT_TIER";
    let dir_str = dir.0.to_string_lossy().into_owned();

    // 1. Seed a tier with start_stock 5, then reopen with start_stock 2 so upsert fails.
    let skin_v1 = SkinPack {
        prize_tiers: vec![tier(secret_id, 60_000, 5, false, 0)],
        ..SkinPack::default()
    };
    let s1 = KeelSession::with_storage(skin_v1, None, &dir.0).unwrap();
    drop(s1);

    // 2. Also use a clock past year 9999 so day rollover rejects the 5-digit year.
    fn far_future_ms() -> u64 {
        253_402_300_800_000
    }
    let skin_v2 = SkinPack {
        prize_tiers: vec![tier(secret_id, 60_000, 2, false, 0)],
        ..SkinPack::default()
    };
    let mut s2 = KeelSession::with_storage_clock(skin_v2, None, &dir.0, far_future_ms).unwrap();
    assert!(
        s2.storage_warnings
            .iter()
            .any(|w| w == "PRIZE TIER 1 KEPT AS STORED"),
        "expected plain upsert warning, got: {:?}",
        s2.storage_warnings
    );
    assert!(
        s2.storage_warnings
            .iter()
            .any(|w| w == "PRIZE TIER 1: NEW DAY NOT OPENED"),
        "expected plain day-rollover warning, got: {:?}",
        s2.storage_warnings
    );
    for w in &s2.storage_warnings {
        assert!(!w.contains(secret_id), "tier id leaked in warning: {w:?}");
        assert!(
            !w.contains("start_stock") && !w.contains("day key") && !w.contains(&dir_str),
            "raw storage error leaked in warning: {w:?}"
        );
    }

    s2.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    let overlay = s2.overlay_commands(2160, 3840);
    assert!(
        overlay.contains("PRIZE TIER 1 KEPT AS STORED"),
        "overlay must show plain upsert warning: {overlay}"
    );
    assert!(
        !overlay.contains(secret_id)
            && !overlay.contains("start_stock")
            && !overlay.contains(&dir_str),
        "overlay leaked tier id, path, or raw error: {overlay}"
    );

    // 3. Block <dir>/reports with a regular file so export fails with a path error.
    let reports_blocker = dir.0.join("reports");
    std::fs::write(&reports_blocker, "blocker").unwrap();
    s2.on_button(keel_render::renderer::BUTTON_OK_BOOST, true);
    let export_overlay = s2.overlay_commands(2160, 3840);
    assert_eq!(
        s2.staff_status, "EXPORT FAILED",
        "export error must keep only plain words, got: {:?}",
        s2.staff_status
    );
    assert!(
        export_overlay.contains("EXPORT FAILED")
            && !export_overlay.contains(&dir_str)
            && !export_overlay.contains("reports"),
        "export overlay leaked path or raw error: {export_overlay}"
    );

    // 4. Read-only keel.db forces ride save, restock, and new-event failures.
    let db_path = dir.0.join("keel.db");
    let mut perms = std::fs::metadata(&db_path).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&db_path, perms).unwrap();
    let mut ro = KeelSession::with_storage(
        SkinPack {
            prize_tiers: vec![tier(secret_id, 60_000, 5, false, 0)],
            ..SkinPack::default()
        },
        None,
        &dir.0,
    )
    .unwrap();
    let mut clock = 0u64;
    finish_ride(&mut ro, &mut clock, 20_000, 1_100);
    let save_err = ro
        .storage_warnings
        .iter()
        .find(|w| w.starts_with("ride not saved"))
        .cloned();
    if let Some(msg) = save_err {
        assert_eq!(msg, "ride not saved", "raw save error leaked: {msg:?}");
    }
    ro.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
    ro.on_button(keel_render::renderer::BUTTON_LEFT, true);
    let ro_restock = ro.staff_status.clone();
    assert!(
        !ro_restock.contains(&dir_str)
            && !ro_restock.contains("keel.db")
            && !ro_restock.contains("readonly"),
        "restock error leaked raw error/path: {ro_restock:?}"
    );
    ro.on_button(keel_render::renderer::BUTTON_RIGHT, true);
    let ro_new_event = ro.staff_status.clone();
    assert!(
        !ro_new_event.contains(&dir_str)
            && !ro_new_event.contains("keel.db")
            && !ro_new_event.contains("readonly"),
        "new event error leaked raw error/path: {ro_new_event:?}"
    );
    drop(ro);
    drop(s2);
    // Restore writable permission so TempDir cleanup succeeds on Windows.
    let mut perms = std::fs::metadata(&db_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    let _ = std::fs::set_permissions(&db_path, perms);
}
