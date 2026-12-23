# Audit pass baseline

Base commit: `9badca8` (`origin/main`).

## Open PR file lists (avoided lines)

- **PR #10 (`feat/sharper-scene`)**: `KeelActivity.java`, `keel3d.wgsl`, `keel-render/src/lib.rs`, `renderer.rs`, `text.rs`, `texture.rs` (new), `water_fx.wgsl`, `docs/guide.md`, `demo-rider/src/main.rs`.
- **PR #11 (`feat/scene-file`)**: `android/keel-android/README.md`, `ModelAssetExtractor.java`, `ModelAssetExtractorTest.java`, `deep-sea.json` (new), `keel-core/src/lib.rs`, `mesh.rs`, `scene.rs` (new), `world.rs`, `desktop.rs`, `keel3d.wgsl`, `renderer.rs`, `water_fx.wgsl`, `docs/guide.md`, `demo-rider/src/main.rs`, `examples/space/*` (new).

## Before score

| Metric | Before |
| --- | ---: |
| Rust product lines | 6,973 |
| Rust test lines | 2,688 |
| Rust tests passing | 86 |
| Java product lines (reference) | 967 |
| Java test lines (reference) | 308 |
| WGSL lines (reference) | 322 |
| `cargo test --workspace -j 12` (cold) | 71.29 s |
| `cargo test --workspace -j 12` (warm) | 3.22 s |
| `cargo clippy --workspace --all-targets -j 12 -- -D warnings` | 13.09 s |

Per-crate Rust lines before:

- `keel-core`: 2,034 prod / 934 test
- `keel-db`: 1,512 prod / 1,201 test
- `keel-render`: 2,901 prod / 508 test
- `keel-android`: 453 prod / 45 test
- `demo-rider`: 73 prod / 0 test
