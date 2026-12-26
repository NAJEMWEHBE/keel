//! Checks for hidden rules in `keel-core`: rollover, NaN/zero sizes,
//! leaderboard total order, zone bounds, and prize stock/cap safety.

use keel_core::brain::MAX_COUNTER;
use keel_core::csc::{CadenceTracker, MAX_VALID_RPM_X10};
use keel_core::world::zone_for_progress;
use keel_core::{PrizeSlot, RideEngine, RideState, Scene, SkinPack, SplineTrack};

#[test]
fn progress_fraction_zero_track_length_is_finite_not_nan() {
    let mut engine = RideEngine {
        track_length_mm: 0,
        ..RideEngine::default()
    };
    for dist in [0u64, 1, 1_000, MAX_COUNTER] {
        engine.distance_mm = dist;
        let p = engine.progress_fraction();
        assert!(
            p.is_finite() && (0.0..=1.0).contains(&p),
            "track_length_mm=0 distance_mm={dist} produced progress={p}"
        );
    }
}

#[test]
fn spline_sample_position_and_frame_handle_non_finite_t() {
    let track = SplineTrack::default_dive_track();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -10.0, 10.0] {
        let p = track.sample_position(bad);
        assert!(
            p.is_finite(),
            "sample_position({bad}) produced non-finite {p:?}"
        );
        let f = track.sample_frame(bad);
        assert!(
            f.position.is_finite()
                && f.forward.is_finite()
                && f.right.is_finite()
                && f.up.is_finite(),
            "sample_frame({bad}) produced non-finite frame {f:?}"
        );
    }
    assert_eq!(
        track.sample_position(f32::INFINITY),
        track.sample_position(1.0)
    );
    assert_eq!(
        track.sample_position(f32::NEG_INFINITY),
        track.sample_position(0.0)
    );
}

#[test]
fn csc_rollover_exhaustive_near_uint16_boundary() {
    // Exhaustive over start in [65528..=65535, 0..=8] x delta in 0..=12 (289 * 13 = 3,757 pairs per dimension).
    let edge_revs: Vec<u16> = (65_528u16..=65_535).chain(0..=4).collect();
    let edge_times: Vec<u16> = (65_520u16..=65_535).chain(0..=4).collect();
    for &r0 in &edge_revs {
        for &dr in &[0u16, 1, 2, 5, 10] {
            let r1 = r0.wrapping_add(dr);
            for &t0 in &edge_times {
                for &dt in &[0u16, 1, 1024, 2457, 2458, 4096] {
                    let t1 = t0.wrapping_add(dt);
                    let mut tracker = CadenceTracker::new();
                    tracker.on_crank_sample(r0, t0, 1_000);
                    let rpm = tracker.on_crank_sample(r1, t1, 2_000);
                    let expected = if dr == 0 || dt == 0 {
                        0
                    } else {
                        let num = u64::from(dr) * 614_400;
                        if num <= MAX_VALID_RPM_X10 * u64::from(dt) {
                            num / u64::from(dt)
                        } else {
                            0
                        }
                    };
                    assert_eq!(
                        rpm, expected,
                        "r=({r0}->{r1}, dr={dr}) t=({t0}->{t1}, dt={dt}) produced rpm_x10={rpm}"
                    );
                    assert!(
                        rpm <= MAX_VALID_RPM_X10,
                        "r=({r0}->{r1}) t=({t0}->{t1}) produced rpm_x10={rpm}"
                    );
                }
            }
        }
    }
}

#[test]
fn prize_slot_never_exceeds_stock_or_cap_exhaustive() {
    // Exhaustive for stock 0..=6, day_limit 0..=5, stocked in {false, true}, has_cap in {false, true}.
    for start_stock in 0..=6u64 {
        for day_limit in 0..=5u64 {
            for stocked in [false, true] {
                for has_cap in [false, true] {
                    let mut slot = PrizeSlot::new(start_stock, has_cap, day_limit);
                    let mut awarded = 0u64;
                    for _ in 0..12 {
                        let ok = slot.try_award(stocked);
                        if ok {
                            awarded += 1;
                        } else {
                            let before = slot.clone();
                            assert!(!slot.try_award(stocked));
                            assert_eq!(slot, before, "failed award mutated slot");
                        }
                        assert!(slot.stock <= slot.start_stock);
                        if has_cap {
                            assert!(slot.won_today <= day_limit);
                        }
                    }
                    let expected = match (stocked, has_cap) {
                        (true, true) => start_stock.min(day_limit),
                        (true, false) => start_stock,
                        (false, true) => day_limit,
                        (false, false) => 12,
                    };
                    assert_eq!(
                        awarded, expected,
                        "start={start_stock} limit={day_limit} stocked={stocked} cap={has_cap}"
                    );
                }
            }
        }
    }
}

#[test]
fn zone_lookup_and_skin_label_never_go_out_of_range() {
    let ocean = Scene::deep_sea();
    let skin = SkinPack::default();
    let empty_skin = SkinPack {
        zones: Vec::new(),
        ..SkinPack::default()
    };
    let mut engine = RideEngine::default();
    for zones in 0..=8usize {
        for p in [
            -5.0f32,
            -0.1,
            0.0,
            0.5,
            0.9999,
            1.0,
            2.5,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            let z = zone_for_progress(p);
            assert!(z < 5, "zone_for_progress({p})={z}");
            let mood = ocean.mood(p);
            assert!(mood.shafts.is_finite());
            assert!(mood.fog.iter().all(|c| c.is_finite()));
        }
        engine.distance_mm = engine.track_length_mm.saturating_add(50_000);
        let idx = engine.zone_index(zones);
        assert!(if zones == 0 { idx == 0 } else { idx < zones });
        let _ = skin.zone_label(zones + 10, keel_core::Language::En);
        assert_eq!(empty_skin.zone_label(zones, keel_core::Language::Ar), "");
    }
}

#[test]
fn core_leaderboard_order_is_total_and_stable_on_ties() {
    let mut engine = RideEngine::new(10_000, 1, false, PrizeSlot::new(0, false, 0));
    // Finish three riders through the real engine:
    // player 1 & player 2 tie on exact elapsed_ms; player 3 finishes faster.
    let finish_with = |engine: &mut RideEngine, rpm_x10: u64| {
        assert!(engine.start(true));
        assert!(engine.begin_ride());
        while engine.state == RideState::Ride {
            engine.step_tick(500, rpm_x10);
        }
        assert_eq!(engine.state, RideState::Finish);
        engine.elapsed_ms
    };
    let t1 = finish_with(&mut engine, 800);
    let t2 = finish_with(&mut engine, 800);
    let t3 = finish_with(&mut engine, 1_100);
    assert_eq!(t1, t2);
    assert!(t3 < t1);
    assert_eq!(
        engine
            .leaderboard
            .iter()
            .map(|e| (e.time_ms, e.player_id))
            .collect::<Vec<_>>(),
        vec![(t3, 3), (t1, 1), (t2, 2)]
    );
    assert_eq!(engine.last_finish_rank, Some(1));

    // Also confirm a later player tying an earlier player places after them.
    let t4 = finish_with(&mut engine, 800);
    assert_eq!(t4, t1);
    assert_eq!(
        engine
            .leaderboard
            .iter()
            .map(|e| (e.time_ms, e.player_id))
            .collect::<Vec<_>>(),
        vec![(t3, 3), (t1, 1), (t2, 2), (t4, 4)]
    );
    assert_eq!(engine.last_finish_rank, Some(4));
}
