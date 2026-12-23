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

## Historical bug property tests

All 8 new seeded property tests live in standalone integration test files (`crates/*/tests/bug_properties.rs`, no new crate, fixed seed, branch counts asserted, planted-bug verified on a temporary copy):

1. **PR #1/#2 `csc.rs`**: `csc_rollover_and_250_rpm_cap_property` (uint16 crank/time rollover, strict `<= 250.0` RPM cap, truncated packets) — planted bug `MAX_VALID_RPM_X10 + 500` caught (`left: 2500`).
2. **PR #6 `brain.rs`**: `brain_state_transitions_boost_and_saturation_property` (`valid_init`, `start` mutates only `state`, `begin_ride` Countdown-only, `step_tick` rejection, charge past `max_boosts`, `sat_add` at `10^15`, prize caps) — planted bug dropping `boosts_used >= max_boosts` caught (`assertion failed: !e.try_boost()`).
3. **PR #2/#4 `mesh.rs`**: `gltf_index_validation_and_winding_property` (OOB/u32::MAX indices, non-triangle modes, mirrored winding, non-uniform scale, UV handedness) — planted bug disabling mirrored swap caught (`face_n=Vec3(0,0,-1) vert_n=Vec3(0,0,1)`).
4. **PR #7 `mesh.rs`**: `turbo_plume_bounds_property` (halo rings seated inside rear duct lip `z = -2.26..=-1.70`) — planted bug restoring `z = -2.72` caught (`ring vertex outside duct lip z=-2.72`).
5. **PR #5 `prize.rs`**: `prize_day_key_and_backward_clock_property` (real `YYYY-MM-DD`, leap years, backward clock rollover no-op) — planted bug disabling `day_key <= latest` caught (`key="2014-11-14" latest=Some("2090-06-21") rolled=true`).
6. **PR #5 `export.rs`**: `csv_formula_lead_and_safe_file_id_property` (all 11 formula leads including `\n`, RFC 4180 quoting, case-safe distinct file names) — planted bug dropping `'\n'` caught (`lead='\n' not neutralized in csv`).
7. **PR #5 `schema.rs`**: `journal_constraint_property` (FK on `ride_id`, action/ride coupling, non-negative stock/wins) — planted bug allowing negative `stock_after` caught (`illegal journal row accepted: action=restock ride=None stock=-88 won=0`).
8. **PR #2 `renderer.rs`**: `prize_max_time_limit_property` (`max_time_ms` boundary check on finish) — planted bug dropping `elapsed_ms <= tier.max_time_ms` caught (`elapsed=1616 > max=1154 must NOT award`).

Not covered by standalone Rust property tests: Java-only `ModelAssetExtractor` list-failure/per-file isolation (PR #6), JNI handle mutex contention (PR #2), and private `renderer.rs` `visible()`/`section_indices()` frustum culling (PR #9, avoided editing `renderer.rs` near open PR #10/#11).
