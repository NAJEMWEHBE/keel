# keel brain — rules and proved invariants

The ride and prize rules of keel, as proved by the Rattle compiler. Formulas
and the oracle protocol are in [PROTOCOL.md](PROTOCOL.md).

## Layout

| path | what it is |
|---|---|
| `rattle/src/lib.rt` | engine crate `keelproof`: plain Rattle, every function `#[total]` with `requires`/`ensures` contracts |
| `rattle/specs/Lib.antt` | AnTT records `RideEngine` and `PrizeSlot` that the contracts talk about |
| `rattle/proofs/Lib.antt` | the default proof tactic (`with_lists`) that discharges every goal |
| `rattle/oracle/main.rt` | oracle crate `keeloracle` (`#![dialect(Rust)]`): stdin/stdout line protocol |
| `reference.mjs` | pure JavaScript reference with the same rules, used by the mirror check |
| `reference.test.mjs` | unit tests for the reference (`node --test rattle-brain/reference.test.mjs`) |
| `generate-trace.mjs` | deterministic 100,000-command trace with a coverage gate |
| `mirror-check.mjs` | bit-for-bit comparison and planted-bug detection |

`#[total]` means the compiler proves the function always returns: no panic,
no overflow, no out-of-range subtraction. The public engine functions take no
preconditions, so any caller may call them in any state. Each invariant is
proved as "holds before → holds after" on every mutating call, and the
constructors (`new_ride`, `new_prize`) start in a state where it holds.
`requires` appear on the inner helpers (`boosted_speed`, `charge_gain`), whose
callers prove them.

## Ride rules

1. **States.** `0` Attract → `START` → `1` WakeWait or `2` Countdown →
   `BEGIN_RIDE` → `3` Ride → finish `4` or abandon `0`. `RESET` returns to
   Attract from anywhere.
2. **Cadence to speed.** 0 rpm stops; 110.0 rpm and up is the 22222 mm/s
   (80 km/h) cap; anything pedalled in between is at least 4000 mm/s.
3. **Boost.** A boost needs Ride, a full charge (1000), no boost running and
   `boosts_used < max_boosts`. It adds 40 % for 3000 ms and empties the charge.
4. **Charge.** It fills only while no boost runs and cadence is at least
   70.0 rpm, by `dt_ms / 10` per tick, and never past 1000.
5. **Idle.** 10 s with no pedalling during a ride abandons it: back to Attract,
   speed 0, not counted.
6. **Finish.** Reaching the track length ends the ride: distance clamped to
   the track, rides and player id up by one, best time kept as the fastest.
7. **Bounded ticks.** A tick outside `1..=500` ms, or outside Ride, changes
   nothing.

## Prize rules

8. A stocked prize never awards with `stock == 0`.
9. A capped slot never awards once `won_today >= day_limit`.
10. A failed award changes nothing; a successful one takes exactly one from
    stock (stocked prizes only) and adds exactly one win.
11. A rollover clears today's wins; a refill restores the start stock.

## Proved invariants (contracts in `rattle/src/lib.rt`)

| invariant | proved on |
|---|---|
| `boosts_used ≤ max_boosts` is kept | `try_boost`, `step_tick`, `begin_ride`; `reset` re-establishes it |
| `try_boost` never succeeds when `boosts_used ≥ max_boosts`, `¬ (state ≡ 3)`, `boost_charge < 1000` or a boost is running | `try_boost` |
| `try_boost` succeeds whenever all four conditions hold, and a failed boost changes nothing | `try_boost` |
| a boost running implies `boost_charge ≡ 0` (so "boost refused because one is running" is unreachable) | `try_boost`, `step_tick`, `start`; `begin_ride` and `reset` zero both |
| `boost_charge ≤ 1000` is kept | `try_boost`, `step_tick`, `begin_ride` |
| `boost_active_ms` never grows during a tick, and stays `≤ 3000` | `step_tick`, `try_boost` |
| `distance_mm ≤ track_length_mm` is kept | `step_tick`, `begin_ride` |
| `state ≤ 4` is kept | `start`, `step_tick`, `begin_ride` |
| a rejected tick (bad `dt_ms` or not in Ride) changes nothing | `step_tick` |
| speed while riding or at finish is `≤ 31110` mm/s | `step_tick` |
| a finish sets state 4, clamps the distance, counts the ride once and keeps `1 ≤ best_time_ms ≤ elapsed_ms` | `step_tick` |
| an abandon sets state 0 and speed 0 and leaves the ride count, best time and player id alone | `step_tick` |
| `try_award` never awards when `stocked ∧ stock ≡ 0` or `has_cap ∧ day_limit ≤ won_today` | `try_award` |
| `stock ≤ start_stock` is kept, and stock never grows on an award | `try_award`; `refill_stock` sets it equal |
| `has_cap → won_today ≤ day_limit` is kept | `try_award`; `day_rollover` sets wins to 0 |
| target speed is `0` at 0 rpm, `≥ 4000` when pedalling, `22222` from 110.0 rpm, never `> 22222` | `target_speed_mms` |

Contracts use AnTT syntax: `≡` for equality, `¬ (a ≡ b)` for inequality, `×`
for "and", `→` for "implies".

## Planted-bug checks

Two kinds of planted bug guard the guards:

- **Proof side.** Removing a guard from `lib.rt` must make the Rattle
  compiler refuse the crate before any binary is built. Checked with the
  `boosts_used < max_boosts` guard in `try_boost` and the `stock == 0` guard in
  `try_award`.
- **Mirror side.** `mirror-check.mjs --verify-bug-detection` replays the trace
  through the reference with each of 11 planted bugs and requires every one to
  change at least one reply line.
