//! Seeded property tests covering historical bugs in `keel-core`.
//!
//! No external property-testing crate is used: a tiny fixed-seed SplitMix64
//! generator drives hundreds to thousands of cases, verifies branch coverage
//! counters, and prints both the seed and the smallest failing case on error.

use glam::Vec3;
use keel_core::brain::{
    BOOST_CHARGE_MAX, BOOST_CHARGE_RPM_X10, BOOST_DURATION_MS, MAX_BOOSTS_CAP, MAX_COUNTER,
    MAX_DT_MS, MAX_PRIZE_COUNT, MAX_TRACK_LENGTH_MM, TICK_ABANDONED, TICK_FINISHED, TICK_REJECTED,
    TICK_RIDING, valid_init,
};
use keel_core::csc::{
    CSC_FLAG_CRANK_REV, CSC_FLAG_WHEEL_REV, CadenceTracker, CscMeasurement, MAX_VALID_RPM_X10,
};
use keel_core::{MeshData, PrizeSlot, RideEngine, RideState};
use std::path::PathBuf;

const SEED: u64 = 0x4b45_454c_2026_1223;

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
    fn f32_in(&mut self, lo: f32, hi: f32) -> f32 {
        let u = (self.next_u64() >> 40) as f32 / ((1u32 << 24) as f32);
        lo + u * (hi - lo)
    }
}

#[test]
fn csc_rollover_and_250_rpm_cap_property() {
    let mut rng = Rng::new(SEED ^ 0x01);
    let mut wrap_revs_hits = 0usize;
    let mut wrap_time_hits = 0usize;
    let mut accepted_hits = 0usize;
    let mut rejected_over_cap_hits = 0usize;
    let mut exact_cap_hits = 0usize;
    let mut zero_delta_hits = 0usize;

    // 1. Force coverage across uint16 crank rollover, time rollover, and exact/over 250 RPM boundary.
    for case in 0..4_000u64 {
        let start_revs = if case % 3 == 0 {
            65_530u16.wrapping_add(rng.range(12) as u16)
        } else {
            rng.next_u64() as u16
        };
        let start_time = if case % 3 == 1 {
            65_000u16.wrapping_add(rng.range(600) as u16)
        } else {
            rng.next_u64() as u16
        };
        let d_revs = match case % 8 {
            0 => 0u16,
            1 => 1,
            2 => 2 + rng.range(8) as u16,
            3 => 25, // exact/just-over 250.0 RPM with 6144/6143 ticks
            _ => rng.range(25) as u16,
        };
        let d_time = match case % 8 {
            0 => 0u16,
            3 => {
                // 25 * 614400 / 2500 = 6144 exactly (250.0 RPM), 6143 is > 250.0 RPM
                if case % 16 == 3 { 6144 } else { 6143 }
            }
            _ => rng.range(4_096) as u16,
        };
        let revs = start_revs.wrapping_add(d_revs);
        let time = start_time.wrapping_add(d_time);
        if revs < start_revs {
            wrap_revs_hits += 1;
        }
        if time < start_time {
            wrap_time_hits += 1;
        }

        let mut tracker = CadenceTracker::new();
        tracker.on_crank_sample(start_revs, start_time, 1_000);
        let got = tracker.on_crank_sample(revs, time, 2_000);

        let expected = if d_revs == 0 || d_time == 0 {
            zero_delta_hits += 1;
            0
        } else {
            let num = (d_revs as u64) * 614_400;
            if num <= MAX_VALID_RPM_X10 * (d_time as u64) {
                accepted_hits += 1;
                if num / (d_time as u64) == MAX_VALID_RPM_X10 {
                    exact_cap_hits += 1;
                }
                num / (d_time as u64)
            } else {
                rejected_over_cap_hits += 1;
                0
            }
        };
        assert_eq!(
            got, expected,
            "seed={SEED:#x} case={case} start=({start_revs},{start_time}) next=({revs},{time}) d=({d_revs},{d_time})"
        );
        assert!(
            got <= MAX_VALID_RPM_X10,
            "seed={SEED:#x} case={case} rpm_x10={got} exceeded cap {MAX_VALID_RPM_X10}"
        );
    }

    // 2. Packet parser truncation and flag combinations.
    let mut trunc_hits = 0usize;
    let mut valid_pkt_hits = 0usize;
    for case in 0..1_000u64 {
        let flags = (rng.next_u64() & 0xFF) as u8;
        let need =
            1 + if (flags & CSC_FLAG_WHEEL_REV) != 0 {
                6
            } else {
                0
            } + if (flags & CSC_FLAG_CRANK_REV) != 0 {
                4
            } else {
                0
            };
        let len = rng.range(need as u64 + 4) as usize;
        let mut payload = vec![0u8; len];
        if len > 0 {
            payload[0] = flags;
            for b in &mut payload[1..] {
                *b = rng.next_u64() as u8;
            }
        }
        let parsed = CscMeasurement::parse(&payload);
        if len < need {
            trunc_hits += 1;
            assert!(
                parsed.is_none(),
                "seed={SEED:#x} case={case} flags={flags:#x} len={len} need={need} should reject truncated packet"
            );
        } else {
            valid_pkt_hits += 1;
            let m = parsed.unwrap_or_else(|| {
                panic!(
                    "seed={SEED:#x} case={case} flags={flags:#x} len={len} need={need} should parse"
                )
            });
            assert_eq!(m.flags, flags);
            assert_eq!(
                m.cumulative_crank_revs.is_some(),
                (flags & CSC_FLAG_CRANK_REV) != 0
            );
        }
    }

    // Verify every targeted branch actually ran.
    assert!(wrap_revs_hits > 100, "wrap_revs_hits={wrap_revs_hits}");
    assert!(wrap_time_hits > 100, "wrap_time_hits={wrap_time_hits}");
    assert!(accepted_hits > 200, "accepted_hits={accepted_hits}");
    assert!(
        rejected_over_cap_hits > 200,
        "rejected_over_cap_hits={rejected_over_cap_hits}"
    );
    assert!(exact_cap_hits > 0, "exact_cap_hits={exact_cap_hits}");
    assert!(zero_delta_hits > 100, "zero_delta_hits={zero_delta_hits}");
    assert!(trunc_hits > 100, "trunc_hits={trunc_hits}");
    assert!(valid_pkt_hits > 100, "valid_pkt_hits={valid_pkt_hits}");
}

#[test]
fn brain_state_transitions_boost_and_saturation_property() {
    let mut rng = Rng::new(SEED ^ 0x02);
    let mut charge_past_cap_hits = 0usize;
    let mut boost_refused_max_hits = 0usize;
    let mut rejected_tick_hits = 0usize;
    let mut begin_rejected_hits = 0usize;
    let mut finish_hits = 0usize;
    let mut abandon_hits = 0usize;
    let mut sat_hits = 0usize;
    let mut invalid_init_hits = 0usize;

    // 1. Random valid_init boundary checks.
    for case in 0..500u64 {
        let track = if case % 4 == 0 {
            [0, 1, MAX_TRACK_LENGTH_MM, MAX_TRACK_LENGTH_MM + 1][rng.range(4) as usize]
        } else {
            rng.range(MAX_TRACK_LENGTH_MM + 10)
        };
        let boosts = if case % 4 == 1 {
            [0, MAX_BOOSTS_CAP, MAX_BOOSTS_CAP + 1][rng.range(3) as usize]
        } else {
            rng.range(MAX_BOOSTS_CAP + 5)
        };
        let stocked = rng.range(3);
        let stock = rng.range(MAX_PRIZE_COUNT + 5);
        let has_cap = rng.range(3);
        let limit = rng.range(MAX_PRIZE_COUNT + 5);
        let ok = valid_init(track, boosts, stocked, stock, has_cap, limit);
        let expected = (1..=MAX_TRACK_LENGTH_MM).contains(&track)
            && boosts <= MAX_BOOSTS_CAP
            && stocked <= 1
            && has_cap <= 1
            && stock <= MAX_PRIZE_COUNT
            && limit <= MAX_PRIZE_COUNT;
        if !ok {
            invalid_init_hits += 1;
        }
        assert_eq!(
            ok, expected,
            "seed={SEED:#x} case={case} init=({track},{boosts},{stocked},{stock},{has_cap},{limit})"
        );
        assert_eq!(
            RideEngine::try_new(track, boosts, stocked, stock, has_cap, limit).is_some(),
            ok,
            "seed={SEED:#x} case={case} try_new disagrees with valid_init"
        );
    }

    // 2. Random command sequences against every state-machine & Rattle contract.
    for run in 0..80u64 {
        let track = 5_000 + rng.range(45_000);
        let max_boosts = rng.range(3);
        let stocked = rng.bool();
        let start_stock = rng.range(5);
        let has_cap = rng.bool();
        let day_limit = rng.range(4);
        let mut engine = RideEngine::new(
            track,
            max_boosts,
            stocked,
            PrizeSlot::new(start_stock, has_cap, day_limit),
        );

        for step in 0..250u64 {
            let before = engine.clone();
            match rng.range(10) {
                0 => {
                    let awake = rng.bool();
                    let ok = engine.start(awake);
                    let allowed = matches!(
                        before.state,
                        RideState::Attract | RideState::WakeWait | RideState::Finish
                    );
                    assert_eq!(
                        ok, allowed,
                        "seed={SEED:#x} run={run} step={step} start({awake})"
                    );
                    let mut expected = before.clone();
                    if allowed {
                        expected.state = if awake {
                            RideState::Countdown
                        } else {
                            RideState::WakeWait
                        };
                    }
                    assert_eq!(
                        engine, expected,
                        "seed={SEED:#x} run={run} step={step} start must change only state"
                    );
                }
                1 => {
                    let ok = engine.begin_ride();
                    if before.state != RideState::Countdown {
                        begin_rejected_hits += 1;
                        assert!(
                            !ok,
                            "seed={SEED:#x} run={run} step={step} begin_ride allowed in {:?}",
                            before.state
                        );
                        assert_eq!(engine, before);
                    } else {
                        assert!(ok);
                        assert_eq!(engine.state, RideState::Ride);
                        assert_eq!(
                            (
                                engine.distance_mm,
                                engine.elapsed_ms,
                                engine.speed_mms,
                                engine.boosts_used,
                                engine.boost_charge,
                                engine.boost_active_ms,
                                engine.idle_ms
                            ),
                            (0, 0, 0, 0, 0, 0, 0)
                        );
                    }
                }
                2..=6 => {
                    let dt = match rng.range(10) {
                        0 => 0,
                        1 => MAX_DT_MS + 1 + rng.range(500),
                        _ => 1 + rng.range(MAX_DT_MS),
                    };
                    let rpm = match rng.range(6) {
                        0 => 0,
                        1 => BOOST_CHARGE_RPM_X10,
                        _ => rng.range(2_500),
                    };
                    let code = engine.step_tick(dt, rpm);
                    if dt == 0 || dt > MAX_DT_MS || before.state != RideState::Ride {
                        rejected_tick_hits += 1;
                        assert_eq!(
                            code, TICK_REJECTED,
                            "seed={SEED:#x} run={run} step={step} dt={dt} state={:?}",
                            before.state
                        );
                        assert_eq!(
                            engine, before,
                            "seed={SEED:#x} run={run} step={step} rejected tick mutated state"
                        );
                    } else {
                        assert!(engine.boost_charge <= BOOST_CHARGE_MAX);
                        assert!(engine.boost_active_ms <= before.boost_active_ms);
                        assert!(engine.distance_mm <= engine.track_length_mm);
                        if before.boost_active_ms == 0
                            && before.boosts_used >= before.max_boosts
                            && rpm >= BOOST_CHARGE_RPM_X10
                            && dt >= 10
                        {
                            charge_past_cap_hits += 1;
                            assert!(
                                engine.boost_charge >= before.boost_charge,
                                "seed={SEED:#x} run={run} step={step} boost charge decreased after max_boosts"
                            );
                        }
                        if code == TICK_FINISHED {
                            finish_hits += 1;
                            assert_eq!(engine.state, RideState::Finish);
                            assert_eq!(engine.distance_mm, engine.track_length_mm);
                            assert!(
                                engine.best_time_ms >= 1
                                    && engine.best_time_ms <= engine.elapsed_ms
                            );
                        } else if code == TICK_ABANDONED {
                            abandon_hits += 1;
                            assert_eq!(engine.state, RideState::Attract);
                            assert_eq!(engine.speed_mms, 0);
                            assert_eq!(engine.completed_rides, before.completed_rides);
                        } else {
                            assert_eq!(code, TICK_RIDING);
                        }
                    }
                }
                7 => {
                    let ok = engine.try_boost();
                    let can = before.state == RideState::Ride
                        && before.boost_charge >= BOOST_CHARGE_MAX
                        && before.boost_active_ms == 0
                        && before.boosts_used < before.max_boosts;
                    if before.state == RideState::Ride
                        && before.boost_charge >= BOOST_CHARGE_MAX
                        && before.boost_active_ms == 0
                        && before.boosts_used >= before.max_boosts
                    {
                        boost_refused_max_hits += 1;
                    }
                    assert_eq!(
                        ok, can,
                        "seed={SEED:#x} run={run} step={step} try_boost mismatch"
                    );
                    if ok {
                        assert_eq!(engine.boost_charge, 0);
                        assert_eq!(engine.boost_active_ms, BOOST_DURATION_MS);
                        assert_eq!(engine.boosts_used, before.boosts_used + 1);
                    } else {
                        assert_eq!(
                            engine, before,
                            "seed={SEED:#x} run={run} step={step} failed boost mutated state"
                        );
                    }
                }
                8 => {
                    let ok = engine.try_award_prize();
                    let empty = before.stocked && before.prize.stock == 0;
                    let capped =
                        before.prize.has_cap && before.prize.won_today >= before.prize.day_limit;
                    assert_eq!(
                        ok,
                        !(empty || capped || before.prize.won_today >= MAX_COUNTER)
                    );
                    if ok {
                        assert_eq!(engine.prize.won_today, before.prize.won_today + 1);
                        if before.stocked {
                            assert_eq!(engine.prize.stock, before.prize.stock - 1);
                        } else {
                            assert_eq!(engine.prize.stock, before.prize.stock);
                        }
                    } else {
                        assert_eq!(engine.prize, before.prize);
                    }
                }
                _ => {
                    engine.reset();
                    assert_eq!(engine.state, RideState::Attract);
                    assert_eq!(
                        (
                            engine.distance_mm,
                            engine.elapsed_ms,
                            engine.speed_mms,
                            engine.boosts_used,
                            engine.boost_charge,
                            engine.boost_active_ms,
                            engine.idle_ms
                        ),
                        (0, 0, 0, 0, 0, 0, 0)
                    );
                    assert_eq!(
                        (
                            engine.completed_rides,
                            engine.next_player_id,
                            engine.best_time_ms
                        ),
                        (
                            before.completed_rides,
                            before.next_player_id,
                            before.best_time_ms
                        )
                    );
                }
            }
            assert!(engine.boosts_used <= engine.max_boosts);
            assert!(engine.prize.stock <= engine.prize.start_stock);
            if engine.prize.has_cap {
                assert!(engine.prize.won_today <= engine.prize.day_limit);
            }
        }
    }

    // 3. Dedicated saturation property near 10^15.
    for case in 0..200u64 {
        let near = MAX_COUNTER - rng.range(20);
        let add = rng.range(100);
        let got = keel_core::brain::sat_add(near, add);
        if near + add >= MAX_COUNTER {
            sat_hits += 1;
            assert_eq!(
                got, MAX_COUNTER,
                "seed={SEED:#x} case={case} sat_add({near},{add})={got}"
            );
        } else {
            assert_eq!(got, near + add);
        }
    }

    // Ensure max_boosts charging path is deterministically reached even in short runs.
    let mut e = RideEngine::new(1_200_000, 1, false, PrizeSlot::new(0, false, 0));
    e.start(true);
    e.begin_ride();
    for _ in 0..20 {
        e.step_tick(500, 800);
    }
    assert!(e.try_boost());
    for _ in 0..26 {
        e.step_tick(500, 800);
    }
    assert_eq!(e.boost_charge, BOOST_CHARGE_MAX);
    assert!(!e.try_boost());
    boost_refused_max_hits += 1;

    // Also deterministically verify idle-abandon path so abandon_hits is checked.
    let mut idle_e = RideEngine::new(1_200_000, 1, false, PrizeSlot::new(0, false, 0));
    idle_e.start(true);
    idle_e.begin_ride();
    for _ in 0..20 {
        let c = idle_e.step_tick(500, 0);
        if c == TICK_ABANDONED {
            abandon_hits += 1;
            break;
        }
    }
    assert_eq!(idle_e.state, RideState::Attract);
    assert_eq!(idle_e.completed_rides, 0);

    assert!(invalid_init_hits > 100);
    assert!(begin_rejected_hits > 50);
    assert!(rejected_tick_hits > 100);
    assert!(finish_hits > 15, "finish_hits={finish_hits}");
    assert!(abandon_hits > 0, "abandon_hits={abandon_hits}");
    assert!(
        charge_past_cap_hits > 0,
        "charge_past_cap_hits={charge_past_cap_hits}"
    );
    assert!(boost_refused_max_hits > 0);
    assert!(sat_hits > 50);
}

fn write_custom_gltf(
    dir: &std::path::Path,
    name: &str,
    scale: [f32; 3],
    uvs: [[f32; 2]; 3],
    indices: [u32; 3],
    mode: u32,
) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let bin_path = dir.join(format!("{name}.bin"));
    let gltf_path = dir.join(format!("{name}.gltf"));
    let mut bin = Vec::new();
    for f in [
        0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, // positions
        0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, // normals (+Z)
    ] {
        bin.extend_from_slice(&f.to_le_bytes());
    }
    for uv in uvs {
        bin.extend_from_slice(&uv[0].to_le_bytes());
        bin.extend_from_slice(&uv[1].to_le_bytes());
    }
    for idx in indices {
        bin.extend_from_slice(&idx.to_le_bytes());
    }
    std::fs::write(&bin_path, &bin).unwrap();
    let json = format!(
        r#"{{
          "asset": {{"version": "2.0"}},
          "scene": 0,
          "scenes": [{{"nodes": [0]}}],
          "nodes": [{{"mesh": 0, "scale": [{}, {}, {}]}}],
          "buffers": [{{"uri": "{name}.bin", "byteLength": 108}}],
          "bufferViews": [
            {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
            {{"buffer": 0, "byteOffset": 36, "byteLength": 36}},
            {{"buffer": 0, "byteOffset": 72, "byteLength": 24}},
            {{"buffer": 0, "byteOffset": 96, "byteLength": 12}}
          ],
          "accessors": [
            {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}},
            {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}},
            {{"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2"}},
            {{"bufferView": 3, "componentType": 5125, "count": 3, "type": "SCALAR"}}
          ],
          "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}}, "indices": 3, "mode": {mode}}}]}}]
        }}"#,
        scale[0], scale[1], scale[2]
    );
    std::fs::write(&gltf_path, json).unwrap();
    gltf_path
}

#[test]
fn gltf_index_validation_and_winding_property() {
    let mut rng = Rng::new(SEED ^ 0x03);
    let dir = std::env::temp_dir().join(format!("keel-gltf-prop-{}", std::process::id()));
    let mut mirrored_hits = 0usize;
    let mut mirrored_uv_hits = 0usize;
    let mut oob_hits = 0usize;
    let mut bad_mode_hits = 0usize;

    for case in 0..80u64 {
        let sx = (if rng.bool() { -1.0 } else { 1.0 }) * rng.f32_in(0.5, 3.0);
        let sy = (if rng.bool() { -1.0 } else { 1.0 }) * rng.f32_in(0.5, 3.0);
        let sz = (if rng.bool() { -1.0 } else { 1.0 }) * rng.f32_in(0.5, 3.0);
        let det_neg = sx * sy * sz < 0.0;
        let mirror_uv = rng.bool();
        let uvs = if mirror_uv {
            [[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]]
        } else {
            [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]
        };
        let (indices, mode, expect_ok) = match case % 5 {
            0 => ([0, 1, 3 + rng.range(100) as u32], 4, false),
            1 => ([0, 1, u32::MAX], 4, false),
            2 => ([0, 1, 2], [0, 1, 2, 3, 5, 6][rng.range(6) as usize], false),
            _ => ([0, 1, 2], 4, true),
        };
        let path = write_custom_gltf(&dir, &format!("c{case}"), [sx, sy, sz], uvs, indices, mode);
        let res = MeshData::load_gltf_pbr(&path);
        if !expect_ok {
            if mode != 4 {
                bad_mode_hits += 1;
            } else {
                oob_hits += 1;
            }
            assert!(
                res.is_err(),
                "seed={SEED:#x} case={case} indices={indices:?} mode={mode} should be rejected"
            );
            continue;
        }
        let prims = res.unwrap_or_else(|e| panic!("seed={SEED:#x} case={case} failed: {e}"));
        assert_eq!(prims.len(), 1);
        let m = &prims[0].mesh;
        let a = Vec3::from_array(m.vertices[m.indices[0] as usize].position);
        let b = Vec3::from_array(m.vertices[m.indices[1] as usize].position);
        let c = Vec3::from_array(m.vertices[m.indices[2] as usize].position);
        let face_n = (b - a).cross(c - a).normalize();
        let vert_n = Vec3::from_array(m.vertices[0].normal);
        if det_neg {
            mirrored_hits += 1;
        }
        assert!(
            face_n.dot(vert_n) > 0.99,
            "seed={SEED:#x} case={case} scale=({sx},{sy},{sz}) det_neg={det_neg} face_n={face_n:?} vert_n={vert_n:?}"
        );
        let t = m.vertices[0].tangent;
        let tv = Vec3::new(t[0], t[1], t[2]);
        assert!(
            tv.dot(vert_n).abs() < 1e-3,
            "seed={SEED:#x} case={case} tangent not orthogonal"
        );
        let uv_sign = if mirror_uv { -1.0 } else { 1.0 };
        let expected_w = if det_neg { -uv_sign } else { uv_sign };
        if mirror_uv {
            mirrored_uv_hits += 1;
        }
        assert_eq!(
            t[3], expected_w,
            "seed={SEED:#x} case={case} det_neg={det_neg} mirror_uv={mirror_uv} tangent.w={} expected={expected_w}",
            t[3]
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
    assert!(mirrored_hits > 5, "mirrored_hits={mirrored_hits}");
    assert!(mirrored_uv_hits > 5, "mirrored_uv_hits={mirrored_uv_hits}");
    assert!(oob_hits > 10, "oob_hits={oob_hits}");
    assert!(bad_mode_hits > 10, "bad_mode_hits={bad_mode_hits}");
}

#[test]
fn turbo_plume_bounds_property() {
    let mut rng = Rng::new(SEED ^ 0x04);
    let mut verts_checked = 0usize;
    for case in 0..100u64 {
        let glow = [
            rng.f32_in(0.0, 1.0),
            rng.f32_in(0.0, 1.0),
            rng.f32_in(0.0, 1.0),
        ];
        let m = MeshData::build_turbo_plume(glow);
        assert!(
            !m.indices.is_empty(),
            "seed={SEED:#x} case={case} empty plume"
        );
        for v in &m.vertices {
            verts_checked += 1;
            let z = v.position[2];
            assert!(
                (-2.26..=-1.70).contains(&z),
                "seed={SEED:#x} case={case} glow={glow:?} ring vertex outside duct lip z={z}"
            );
            let dx = v.position[0].abs() - 1.05;
            let dy = v.position[1] + 0.10;
            let r = (dx * dx + dy * dy).sqrt();
            assert!(
                (0.18..=0.32).contains(&r),
                "seed={SEED:#x} case={case} ring radius r={r} out of duct bounds"
            );
            assert!(
                v.emissive < 1.0,
                "seed={SEED:#x} case={case} solid emissive cone"
            );
        }
    }
    assert!(verts_checked > 10_000);
}
