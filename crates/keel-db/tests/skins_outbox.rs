mod common;

use common::{T0, completed, db_with_event};
use keel_db::{DbError, KeelDb};

const SHA: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

#[test]
fn skin_upsert_then_fetch_returns_latest_manifest() {
    let mut db = KeelDb::open_in_memory().unwrap();
    assert!(db.get_skin("default-abyss").unwrap().is_none());
    let pack = keel_core::SkinPack::default();
    let manifest = serde_json::to_string(&pack).unwrap();
    db.upsert_skin("default-abyss", &manifest, SHA, T0).unwrap();
    let mut changed = pack.clone();
    changed.title_en = "DEEP RUN".into();
    let manifest2 = serde_json::to_string(&changed).unwrap();
    db.upsert_skin("default-abyss", &manifest2, SHA, T0 + 5)
        .unwrap();

    let skin = db.get_skin("default-abyss").unwrap().unwrap();
    assert_eq!(skin.updated_at_ms, T0 + 5);
    assert_eq!(skin.asset_sha256, SHA);
    let parsed = keel_core::SkinPack::from_json_str(&skin.manifest_json).unwrap();
    assert_eq!(parsed.title_en, "DEEP RUN");
}

#[test]
fn skin_upsert_rejects_bad_hash_or_manifest() {
    let mut db = KeelDb::open_in_memory().unwrap();
    assert!(matches!(
        db.upsert_skin("s", "{}", "not-a-hash", T0),
        Err(DbError::Invalid(_))
    ));
    assert!(matches!(
        db.upsert_skin("s", "{}", &SHA.to_uppercase(), T0),
        Err(DbError::Invalid(_))
    ));
    assert!(matches!(
        db.upsert_skin("s", "{not json", SHA, T0),
        Err(DbError::Invalid(_))
    ));
    assert!(matches!(
        db.upsert_skin("s", "[1,2]", SHA, T0),
        Err(DbError::Invalid(_))
    ));
    assert!(db.get_skin("s").unwrap().is_none());
}

#[test]
fn every_recorded_ride_lands_in_the_sync_outbox_until_marked_synced() {
    let mut db = db_with_event("evt");
    let r1 = completed(&mut db, "evt", 1, 61_000);
    let r2 = completed(&mut db, "evt", 2, 62_000);

    let pending = db.pending_outbox(10).unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].entity, "ride");
    assert_eq!(pending[0].row_id, r1.to_string());
    assert_eq!(pending[1].row_id, r2.to_string());
    let payload: serde_json::Value = serde_json::from_str(&pending[0].payload_json).unwrap();
    assert_eq!(payload["ride_id"], r1);
    assert_eq!(payload["event_id"], "evt");
    assert_eq!(payload["duration_ms"], 61_000);
    assert_eq!(payload["outcome"], "completed");

    assert!(db.mark_outbox_synced(pending[0].id, T0 + 99).unwrap());
    assert!(
        !db.mark_outbox_synced(pending[0].id, T0 + 100).unwrap(),
        "already synced"
    );
    let left = db.pending_outbox(10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].row_id, r2.to_string());
    assert_eq!(db.pending_outbox(0).unwrap().len(), 0);
}
