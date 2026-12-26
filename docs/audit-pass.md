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

## Hidden rules & limits checked

Checked via `crates/keel-core/tests/hidden_rules.rs` and `crates/keel-db/tests/hidden_rules.rs`:

- **Counter rollover (`csc.rs`)**: exhaustive over start revs `65528..=65535, 0..=4`, start times `65520..=65535, 0..=4`, deltas `0,1,2,5,10` / `0,1,1024,2457,2458,4096`. Pass.
- **Prize stock and cap (`brain.rs`, `keel-db/src/prize.rs`)**: exhaustive over stock `0..=6`, day limit `0..=5`, stocked/cap combinations; backward `day_key` awards never reopen caps via rollover. Pass.
- **Crash between writes (`keel-db`)**: `record_ride` + outbox and `start_new_event` rollback on invalid/duplicate input. Plain fault fixed: `write_atomic` in `crates/keel-db/src/export.rs` now deletes `*.tmp` when `write_all`/`sync_all`/`rename` fails (tested by renaming over a directory).
- **Leaderboard total order (`brain.rs`, `keel-db/src/lib.rs`)**: `brain.rs` uses `(time_ms, player_id)` + stable sort; `keel-db` uses `(duration_ms, player_id, ride_id)`. Pass.
- **Zone/event bounds (`brain.rs`, `world.rs`, `skin.rs`)**: `zone_index(0..=8)`, `zone_for_progress`, and empty-zone `zone_label` all stay in range. Pass.
- **NaN / zero sizes (`brain.rs`, `spline.rs`)**:
  - Plain fault fixed: `RideEngine::progress_fraction` returned `NaN` when `track_length_mm == 0` (direct field mutation or deserialization); now returns `0.0`.
  - Plain fault fixed: `SplineTrack::sample_position` returned `NaN` when `t` was `NaN`; now maps `NaN` to `0.0` and clamps finite and infinite inputs to `[0.0, 1.0]` (`+infinity` returns `1.0`).

### Reported without changing behavior

- **Prizes / odds / difficulty (updated in PR #13)**:
  - `KeelSession` in-memory mode now tracks every winnable tier in `in_memory_prizes` and shares `award_best_tier` with SQLite (disabled by default without lasting storage; tests/previews opt in via `with_in_memory_prizes`).
  - `SessionStorage::award` now selects the best qualifying tier (strictest `max_time_ms`, ties keep skin order, `max_time_ms == 0` and configured `stock == 0` skipped) via `award_best_tier`.
  - `charge_gain` truncates `dt_ms / 10` per tick (protocol rule), so sub-10 ms frames gain 0 charge.
- **Clock & edge assumptions (left unchanged)**:
  - `CadenceTracker::expire_if_stale` uses `now_ms.saturating_sub(last)`, so a backward clock prevents expiry until the clock catches up (matches `CscPacketParser.java`).
  - `utc_day_key` produces 5+ digit years past `9999-12-31`, which `require_day_key` (`YYYY-MM-DD`) rejects.
  - `KeelDb::event_stats` returns `max_player.saturating_add(1)` (`10^15 + 1` at ceiling), clamped back to `10^15` by `storage.rs`.
  - `SplineTrack::straight_corridor(length, segments)` accepts zero or non-finite lengths without validation (degenerate track).

## Cut (dead / duplicate code)

Removed (verified via repository-wide search across Rust, Java, WGSL, build scripts, examples, docs, and open PRs #10/#11):

- `MeshData::push_octahedron` (`crates/keel-core/src/mesh.rs`, 17 lines removed — zero references anywhere in the repo, tests, examples, Android, or PR #10/#11; note PR #11 modifies `mesh.rs` at different line ranges: 1–4, 202–211, 575–581).
- Duplicated `JNIEnv::get_string` conversion blocks in `nativeCreate` and `nativeOnSensorState` (`crates/keel-android/src/lib.rs`, net −12 lines by reusing the existing `read_jstring` helper).

Left in place (public library/kiosk/test API or unsure):

- `RideEngine::zone_index`, `RideEngine::live_rank`, `CscFeature::supports_wheel`, `CscFeature::supports_crank_cadence`, `MeshData::load_gltf`, `OracleContext::run_trace`, `world::zone_for_progress`, `WorldScene::build_cathedral_showcase`, `KeelDb::{list_events, rides_for_event, upsert_skin, get_skin, pending_outbox, mark_outbox_synced, prize_award_for_ride}`, `KeelSession::has_storage`.
- `mix3` (`world.rs`) and `lerp_rgb` (`renderer.rs`) overlap slightly, left untouched because PR #10/#11 modify both files.

## Speed profile

Slowest workspace crate build steps (warm dependencies, clean workspace crates, `cargo build --workspace --tests --timings -j 12`, total 5.96 s):

1. `keel-render` lib (test): 4.02 s
2. `keel-render` lib: 2.48 s
3. `keel-android` lib (test): 1.77 s
4. `keel-core` lib (test): 1.69 s
5. `keel-render` `bug_properties` (test): 1.68 s

Slowest individual tests (includes ~0.13–0.25 s `cargo test --exact` startup overhead):

| Test | Before | After | Notes |
| --- | ---: | ---: | --- |
| `keel-core::hundred_thousand_command_trace_matches_js_reference` | 1.521 s | 1.521 s | Runs 3 Node processes + 100k trace (not weakened) |
| `keel-render::renderer::tests::headless_renderer_produces_non_blank_portrait_frame` | 0.832 s | 0.832 s | GPU init + offscreen render + PNG encode |
| `keel-db::journal_mirrors_keel_core_prize_slot_over_a_long_random_run` | 0.615 s | 0.615 s | 600 steps + 12 file reopens |
| `keel-db::csv_formula_lead_and_safe_file_id_property` | 0.566 s | 0.517 s | Reused single in-memory `KeelDb` instead of 120 opens (`keel-db::bug_properties` suite: 0.54 s → 0.41 s) |
| `keel-render::prize_max_time_limit_property` | 0.330 s | 0.330 s | 80 generated rides |

No rendering behavior or shader code was changed.

## After score

| Metric | Before | After | Delta |
| --- | ---: | ---: | ---: |
| Rust product lines | 6,973 | 6,952 | −21 |
| Rust test lines | 2,688 | 3,811 | +1,123 |
| Rust tests passing | 86 | 104 | +18 |
| `cargo test --workspace -j 12` (warm) | 3.22 s | 4.19 s | +0.97 s |
| `cargo clippy --workspace --all-targets -j 12 -- -D warnings` | 13.09 s | 1.51 s | warm cache |

Per-crate Rust lines after:

- `keel-core`: 2,020 prod / 1,638 test
- `keel-db`: 1,517 prod / 1,515 test
- `keel-render`: 2,901 prod / 613 test
- `keel-android`: 441 prod / 45 test
- `demo-rider`: 73 prod / 0 test

## Open PR overlap check

Only `crates/keel-core/src/mesh.rs` is shared with open PR #11 (PR #10 shares no modified files). Our edit removes `push_octahedron` at lines 170–186; PR #11 edits lines 1–4, 202–211, and 575–581. Zero line overlaps.
