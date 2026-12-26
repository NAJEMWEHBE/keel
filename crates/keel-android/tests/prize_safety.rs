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
        let blocker_str = blocker.to_string_lossy().into_owned();
        assert_eq!(
            handle.session.staff_status, "storage disabled",
            "storage disabled must not leak raw error or path to staff_status: {:?}",
            handle.session.staff_status
        );
        let overlay = handle.session.overlay_commands(1080, 1920);
        assert!(
            overlay.contains("storage disabled")
                && !overlay.contains(&blocker_str)
                && !overlay.contains("keel-android-db-blocker")
                && !overlay.contains("cannot create"),
            "storage disabled leaked path or raw error to overlay: {overlay}"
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
fn refused_skin_uses_default_warns_staff_and_disables_prizes() {
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir =
        std::env::temp_dir().join(format!("keel-android-refused-skin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = Cleanup(dir.clone());

    // 1. Duplicate tier ids -> default skin + warning in drawn overlay + prizes off.
    let dup_json = r#"{
  "id": "client-skin",
  "brand_en": "CLIENT",
  "brand_ar": "عميل",
  "title_en": "CLIENT RUN",
  "title_ar": "سباق",
  "subtitle_en": "GO",
  "subtitle_ar": "انطلق",
  "default_language": "en",
  "hull_color": [1.0, 0.0, 0.0],
  "accent_color": [0.0, 1.0, 0.0],
  "glow_color": [0.0, 0.0, 1.0],
  "surface_water_color": [0.0, 0.3, 0.5],
  "abyss_water_color": [0.0, 0.0, 0.1],
  "logo_path": null,
  "zones": [{"en": "Z1", "ar": "ز١"}],
  "prize_tiers": [
    {"id": "SECRET_DUP_ID", "label_en": "A", "label_ar": "أ", "max_time_ms": 60000, "stock": 2, "has_cap": false, "day_limit": 0},
    {"id": "SECRET_DUP_ID", "label_en": "B", "label_ar": "ب", "max_time_ms": 15000, "stock": 1, "has_cap": false, "day_limit": 0}
  ]
}"#;
    let (dup_skin, dup_warn) = keel_android::parse_skin_with_warning(Some(dup_json));
    assert_eq!(dup_skin.id, keel_core::SkinPack::default().id);
    assert!(
        dup_warn
            .as_deref()
            .is_some_and(|w| w == "SKIN REFUSED: duplicate prize tier id"),
        "expected safe SKIN REFUSED warning for dup ids, got {dup_warn:?}"
    );
    {
        let mut handle = AndroidAppHandle::with_storage(1080, 1920, Some(dup_json), &dir, None);
        assert_eq!(handle.session.skin.id, keel_core::SkinPack::default().id);
        handle.session.on_button(4, true);
        let overlay = handle.session.overlay_commands(1080, 1920);
        assert!(
            overlay.contains("SKIN REFUSED: duplicate prize tier id"),
            "staff menu overlay must show safe SKIN REFUSED for dup ids: {overlay}"
        );
        assert!(
            !overlay.contains("SECRET_DUP_ID"),
            "staff overlay must never echo skin values: {overlay}"
        );
        finish_ride(&mut handle);
        assert!(handle.session.last_prize_tier.is_none());
    }

    // 2. nativeCreate path (AndroidAppHandle::new) must NOT swallow refused skin.
    {
        let mut mem_handle = AndroidAppHandle::new(1080, 1920, Some(dup_json));
        assert_eq!(
            mem_handle.session.skin.id,
            keel_core::SkinPack::default().id
        );
        mem_handle.session.on_button(4, true);
        let overlay = mem_handle.session.overlay_commands(1080, 1920);
        assert!(
            overlay.contains("SKIN REFUSED: duplicate prize tier id"),
            "nativeCreate/new must surface SKIN REFUSED: {overlay}"
        );
        finish_ride(&mut mem_handle);
        assert!(mem_handle.session.last_prize_tier.is_none());
    }

    // 3. Broken JSON & present empty object "{}" -> refused.
    for raw in ["{not-json", "{}"] {
        let (bad_skin, bad_warn) = keel_android::parse_skin_with_warning(Some(raw));
        assert_eq!(bad_skin.id, keel_core::SkinPack::default().id);
        assert!(
            bad_warn
                .as_deref()
                .is_some_and(|w| w.starts_with("SKIN REFUSED:"))
        );
        let mut bad_handle = AndroidAppHandle::with_storage(1080, 1920, Some(raw), &dir, None);
        bad_handle.session.on_button(4, true);
        let bad_overlay = bad_handle.session.overlay_commands(1080, 1920);
        assert!(
            bad_overlay.contains("SKIN REFUSED:"),
            "staff menu overlay must show SKIN REFUSED for {raw:?}: {bad_overlay}"
        );
    }

    // 4. Absent skin.json (None) -> default skin, NO warning.
    let (absent_skin, absent_warn) = keel_android::parse_skin_with_warning(None);
    assert_eq!(absent_skin.id, keel_core::SkinPack::default().id);
    assert!(
        absent_warn.is_none(),
        "missing skin.json must not warn: {absent_warn:?}"
    );

    // 5. Valid skin -> no warning.
    let good_json = custom_skin_json(2, false, 0);
    let (good_skin, good_warn) = keel_android::parse_skin_with_warning(Some(&good_json));
    assert_eq!(good_skin.id, "custom-prize");
    assert!(
        good_warn.is_none(),
        "valid skin must not warn: {good_warn:?}"
    );

    // Explicitly verify temp folder cleanup succeeds on Windows after handles drop.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!dir.exists(), "temp folder leaked on disk");
}

#[test]
fn refused_skin_values_never_leak_into_staff_line_property() {
    let cap = keel_render::renderer::STAFF_STATUS_MAX_CHARS;
    let long_val = "SECRET_LONG_".to_string() + &"Q".repeat(4_000);
    let path_val = "C:/private/secret/folder/file.json";
    let ar_val = "قيمة-سرية-".repeat(20);
    let emoji_val = "🔑".repeat(60);

    for (case, secret) in [
        ("long", long_val.as_str()),
        ("path", path_val),
        ("arabic", ar_val.as_str()),
        ("emoji", emoji_val.as_str()),
    ] {
        // Put secret in stock field (wrong type), in duplicate tier id, and in invalid root field.
        let bad_stock = format!(
            r#"{{
  "id": "s-{case}",
  "brand_en": "B", "brand_ar": "ب",
  "title_en": "T", "title_ar": "ت",
  "subtitle_en": "S", "subtitle_ar": "س",
  "default_language": "en",
  "hull_color": [1.0, 0.5, 0.0],
  "accent_color": [0.0, 1.0, 1.0],
  "glow_color": [0.0, 1.0, 1.0],
  "surface_water_color": [0.0, 0.3, 0.5],
  "abyss_water_color": [0.0, 0.0, 0.1],
  "logo_path": null,
  "zones": [{{"en": "Z1", "ar": "ز١"}}],
  "prize_tiers": [{{"id": "t1", "label_en": "P", "label_ar": "ج", "max_time_ms": 60000, "stock": "{secret}", "has_cap": false, "day_limit": 0}}]
}}"#
        );
        let (_, warn) = keel_android::parse_skin_with_warning(Some(&bad_stock));
        let warn = warn.expect("bad stock type must be refused");
        assert!(
            warn.chars().count() <= cap,
            "case={case} warn exceeded {cap} chars: {}",
            warn.chars().count()
        );
        assert!(
            warn.contains("stock"),
            "case={case} warn should name field stock: {warn:?}"
        );
        assert!(
            !warn.contains(secret)
                && !warn.contains("SECRET_LONG")
                && !warn.contains("private/secret"),
            "case={case} warn leaked skin value: {warn:?}"
        );

        let mut handle = AndroidAppHandle::new(1080, 1920, Some(&bad_stock));
        handle.session.on_button(4, true);
        assert!(
            handle.session.staff_status.chars().count() <= cap,
            "case={case} staff_status exceeded {cap} chars"
        );
        let overlay = handle.session.overlay_commands(1080, 1920);
        assert!(
            !overlay.contains(secret)
                && !overlay.contains("SECRET_LONG")
                && !overlay.contains("private/secret"),
            "case={case} overlay leaked skin value"
        );
    }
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

/// The way the kiosk starts: a folder of models, one of them damaged.
#[test]
fn a_damaged_model_gives_the_ocean_and_a_readable_reason() {
    let n = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("keel-android-damaged-{}-{n}", std::process::id()));
    let models = dir.join("models");
    std::fs::create_dir_all(&models).unwrap();
    // One node that is its own child. Reading it used to overflow the stack.
    std::fs::write(
        models.join("rock.glb"),
        r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{"children":[0]}]}"#,
    )
    .unwrap();
    std::fs::write(
        models.join("scene.json"),
        r#"{"track":{"straight":200},"models":[{"file":"rock.glb","at":[0,0,20]}],
            "moods":[{"at":0,"fog":[0,0,0],"sky":[0,0,0]}]}"#,
    )
    .unwrap();
    // Alone, and together with a skin that is refused.
    for skin in [None, Some("{}")] {
        let mut handle = AndroidAppHandle::with_storage(1080, 1920, skin, &dir, Some(&models));
        assert_eq!(handle.session.world.scene, keel_core::Scene::deep_sea());
        handle.session.on_button(keel_render::renderer::BUTTON_STAFF_MENU, true);
        let menu = handle.session.overlay_commands(2160, 3840);
        assert!(menu.contains("rock.glb") && menu.contains("inside itself"), "skin {skin:?}: {menu}");
        assert_eq!(skin.is_some(), menu.contains("SKIN REFUSED"), "skin {skin:?}: {menu}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
