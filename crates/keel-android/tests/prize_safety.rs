//! Tests verifying that when `keel.db` cannot open, `AndroidAppHandle`
//! keeps the ride playable and records the score, never awards stocked or
//! capped prizes across restarts, and surfaces why to staff.

use keel_android::AndroidAppHandle;
use keel_core::RideState;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn blocker_path(tag: &str) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "keel-android-prize-{tag}-{}-{n}",
        std::process::id()
    ));
    std::fs::write(&path, b"not-a-directory").unwrap();
    path
}

fn custom_skin_json(stock: u64, has_cap: bool, day_limit: u64) -> String {
    format!(
        r#"{{
  "id": "custom-prize",
  "brand_en": "B",
  "brand_ar": "ب",
  "title_en": "T",
  "title_ar": "ت",
  "subtitle_en": "S",
  "subtitle_ar": "س",
  "default_language": "en",
  "hull_color": [1.0, 0.5, 0.0],
  "accent_color": [0.0, 1.0, 1.0],
  "glow_color": [0.0, 1.0, 1.0],
  "surface_water_color": [0.0, 0.3, 0.5],
  "abyss_water_color": [0.0, 0.0, 0.1],
  "logo_path": null,
  "zones": [{{"en": "Z1", "ar": "ز١"}}],
  "prize_tiers": [{{
    "id": "prize",
    "label_en": "Prize",
    "label_ar": "جائزة",
    "max_time_ms": 60000,
    "stock": {stock},
    "has_cap": {has_cap},
    "day_limit": {day_limit}
  }}]
}}"#
    )
}

fn finish_ride(handle: &mut AndroidAppHandle) {
    handle.session.engine.track_length_mm = 20_000;
    handle.session.autopedal_rpm_x10 = 1_100;
    handle.session.engine.start(true);
    handle.session.engine.begin_ride();
    for step in 1..=200 {
        handle.session.tick(step * 100);
        if handle.session.engine.state == RideState::Finish {
            return;
        }
    }
    panic!("ride did not finish");
}

#[test]
fn failed_db_open_disables_stocked_and_capped_prizes_across_restarts() {
    let blocker = blocker_path("stock1");
    let files_dir = blocker.join("files");
    let skin_json = custom_skin_json(1, true, 1);

    for restart in 0..3 {
        let mut handle =
            AndroidAppHandle::with_storage(1080, 1920, Some(&skin_json), &files_dir, None);
        assert!(!handle.session.has_storage());
        finish_ride(&mut handle);

        assert_eq!(handle.session.engine.state, RideState::Finish);
        assert_eq!(handle.session.engine.completed_rides, 1);
        assert!(handle.session.engine.best_time_ms > 0);
        assert!(
            handle.session.last_prize_tier.is_none(),
            "restart {restart}: must NOT award stocked/capped prize without lasting storage, got {:?}",
            handle.session.last_prize_tier
        );
        assert!(
            handle
                .session
                .storage_warnings
                .iter()
                .any(|w| w.contains("storage disabled")),
            "storage_warnings must explain why prizes are disabled: {:?}",
            handle.session.storage_warnings
        );
        assert!(
            handle.session.staff_status.contains("storage disabled")
                || handle.session.staff_status.contains("PRIZES DISABLED"),
            "staff_status must explain why prizes are disabled, got {:?}",
            handle.session.staff_status
        );
        // Opening staff menu must keep the reason visible.
        handle.session.on_button(4, true);
        assert!(
            handle.session.staff_status.contains("storage disabled"),
            "opening staff menu cleared the reason: {:?}",
            handle.session.staff_status
        );
        // Starting a new event must not re-enable prizes.
        handle.session.staff_new_event("After Failure").unwrap();
        assert_eq!(
            handle
                .session
                .engine
                .prize
                .left_for_slot(handle.session.engine.stocked),
            0
        );
        handle.session.on_button(4, true);
        finish_ride(&mut handle);
        assert!(handle.session.last_prize_tier.is_none());
    }

    let _ = std::fs::remove_file(&blocker);
}

#[test]
fn missing_files_dir_disables_prizes_and_reports_reason() {
    let skin_json = custom_skin_json(2, true, 2);
    let mut handle = AndroidAppHandle::with_storage_opt(1080, 1920, Some(&skin_json), None, None);
    assert!(!handle.session.has_storage());
    finish_ride(&mut handle);
    assert!(
        handle.session.last_prize_tier.is_none(),
        "missing files_dir must disable prizes, got {:?}",
        handle.session.last_prize_tier
    );
    assert!(handle.session.staff_status.contains("storage disabled"));
    assert_eq!(
        handle
            .session
            .engine
            .prize
            .left_for_slot(handle.session.engine.stocked),
        0
    );
}

#[test]
fn failed_db_open_with_zero_stock_and_cap_never_awards() {
    let blocker = blocker_path("stock0");
    let files_dir = blocker.join("files");
    let skin_json = custom_skin_json(0, true, 5);

    let mut handle = AndroidAppHandle::with_storage(1080, 1920, Some(&skin_json), &files_dir, None);
    assert!(!handle.session.has_storage());
    finish_ride(&mut handle);

    assert_eq!(handle.session.engine.state, RideState::Finish);
    assert_eq!(handle.session.engine.completed_rides, 1);
    assert!(
        handle.session.last_prize_tier.is_none(),
        "stock=0 with daily cap must never award, got {:?}",
        handle.session.last_prize_tier
    );

    let _ = std::fs::remove_file(&blocker);
}
