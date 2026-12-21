# keel brain — fixed-point protocol

This is the exact integer specification shared by the proved Rattle engine
crate `keelproof` (`rattle/src/lib.rt`), its line oracle `keeloracle`
(`rattle/oracle/main.rt`) and the JavaScript reference (`reference.mjs`).
Every implementation of the ride brain (Rust, Android, JS) must reproduce it
bit for bit. The rules in prose, with the proved invariants, are in
[RULES.md](RULES.md).

## Units

All values are unsigned 64-bit integers (`u64`). There are no floats.

| quantity | unit |
|---|---|
| distance | millimetres (mm) |
| time | milliseconds (ms) |
| speed | millimetres per second (mm/s) |
| cadence | tenths of a crank RPM (`rpm_x10`: 80.0 rpm = `800`) |
| boost charge | `0..=1000` (1000 = full) |

Division always truncates toward zero (`a / b` on non-negative integers).
`sat_add(a, b) = min(a + b, 10^15)`: the counters that only grow (elapsed,
idle, distance, completed rides, player ids) add through it. `10^15` is below
`2^53`, so every value stays exact in a JavaScript `Number`.

## Ride engine state

| field | meaning | start value |
|---|---|---|
| `state` | `0` Attract, `1` WakeWait, `2` Countdown, `3` Ride, `4` Finish | `0` |
| `track_length_mm` | track length | `1200000` (1200 m) |
| `distance_mm` | distance ridden this ride | `0` |
| `elapsed_ms` | ride time this ride | `0` |
| `speed_mms` | current speed | `0` |
| `boost_charge` | `0..=1000` | `0` |
| `boost_active_ms` | boost time left | `0` |
| `boosts_used` | boosts used this ride | `0` |
| `max_boosts` | boosts allowed per ride | `2` |
| `idle_ms` | time since the last pedal stroke | `0` |
| `next_player_id` | id of the next rider | `1` |
| `best_time_ms` | best finish time, `0` if none yet | `0` |
| `completed_rides` | finished rides | `0` |

## Formulas

**Target speed** `target_speed_mms(rpm_x10)`:

- `rpm_x10 == 0` → `0`
- `rpm_x10 >= 1100` → `22222` (80 km/h cap)
- otherwise → `4000 + (rpm_x10 * 18222) / 1100` (4000 mm/s floor while pedalling; at most `22205`)

**Boosted speed** `boosted_speed(base) = (base * 140) / 100` (at most `31110`).

**Charge gain** `charge_gain(charge, dt_ms)`: `0` when `charge >= 1000`,
otherwise `min(1000 - charge, (dt_ms * 100) / 1000)`. With 500 ms ticks, 10 s
above 70.0 rpm fills the charge from 0 to 1000. A tick shorter than 10 ms adds
nothing, because `dt_ms / 10` truncates.

## Commands

### `start(awake)`
Accepted in Attract, WakeWait or Finish. Sets `state = 2` (Countdown) when
`awake`, else `state = 1` (WakeWait). Rejected (state unchanged) in Countdown
and Ride.

### `begin_ride()`
Accepted only in Countdown. Sets `state = 3` and zeroes `distance_mm`,
`elapsed_ms`, `speed_mms`, `boosts_used`, `boost_charge`, `boost_active_ms`
and `idle_ms`.

### `step_tick(dt_ms, rpm_x10)` → code
Rejected with code `0` (state unchanged) unless `1 <= dt_ms <= 500` and
`state == 3`. Otherwise, in this order:

1. `base = target_speed_mms(rpm_x10)`
2. If `boost_active_ms > 0`: `effective = boosted_speed(base)` and
   `boost_active_ms -= min(boost_active_ms, dt_ms)`.
   Else: `effective = base`, and if `rpm_x10 >= 700`,
   `boost_charge += charge_gain(boost_charge, dt_ms)`.
3. `speed_mms = effective`
4. `distance_mm = sat_add(distance_mm, (effective * dt_ms) / 1000)`
5. `elapsed_ms = sat_add(elapsed_ms, dt_ms)`
6. `idle_ms = sat_add(idle_ms, dt_ms)` when `rpm_x10 == 0`, else `idle_ms = 0`
7. If `idle_ms >= 10000` → **abandon**: `state = 0`, `speed_mms = 0`, the
   ride is not counted, code `3`.
8. Else if `distance_mm >= track_length_mm` → **finish**: `state = 4`,
   `distance_mm = track_length_mm`, `completed_rides = sat_add(completed_rides, 1)`,
   `next_player_id = sat_add(next_player_id, 1)`, and
   `best_time_ms = elapsed_ms` when `best_time_ms == 0 || elapsed_ms < best_time_ms`; code `2`.
9. Else code `1` (still riding).

### `try_boost()` → bool
Succeeds only when `state == 3`, `boost_charge >= 1000`,
`boost_active_ms == 0` and `boosts_used < max_boosts`. On success:
`boost_charge = 0`, `boost_active_ms = 3000`, `boosts_used += 1`. On failure
nothing changes.

### `reset()`
Always succeeds: `state = 0` and the ride fields are zeroed as in
`begin_ride`. `track_length_mm`, `max_boosts`, `next_player_id`,
`best_time_ms` and `completed_rides` are kept.

## Prize slot (optional)

| field | meaning |
|---|---|
| `stock` | prizes left |
| `start_stock` | stock after a refill |
| `has_cap` | a daily win cap applies |
| `day_limit` | wins allowed per day when capped |
| `won_today` | wins since the last rollover |

- `try_award(stocked)` → bool: fails when `stocked && stock == 0`, when
  `has_cap && won_today >= day_limit`, or when `won_today >= 10^15`. On success
  `stock -= 1` if `stocked`, and `won_today += 1`. On failure nothing changes.
- `day_rollover()`: `won_today = 0`.
- `refill_stock()`: `stock = start_stock`.

## Oracle line protocol

The oracle reads one command per line on stdin and writes exactly one reply
line per command on stdout (LF line ends). Blank lines are skipped with no
reply. Arguments are decimal `u64`.

| command | action |
|---|---|
| `INIT <track_mm> <max_boosts> <stocked> <prize_stock> <has_cap> <day_limit>` | new engine and prize slot, if the arguments are valid |
| `START <has_sensor_awake>` | `start(awake != 0)`: `0` → WakeWait, nonzero → Countdown |
| `BEGIN_RIDE` | `begin_ride()` |
| `TICK <dt_ms> <rpm_x10>` | `step_tick(dt_ms, rpm_x10)` |
| `BOOST` | `try_boost()` |
| `RESET` | `reset()` (back to Attract) |
| `AWARD` | `try_award(stocked)` |
| `ROLLOVER` | `day_rollover()` |
| `REFILL` | `refill_stock()` |
| `STATE` | no change; reports the state |

`INIT` is valid when `1 <= track_mm <= 100000000`, `max_boosts <= 1000`,
`stocked` and `has_cap` are `0` or `1`, and `prize_stock` and `day_limit` are
at most `1000000000`. An invalid `INIT` keeps the current engine and slot.
Before the first valid `INIT` the oracle runs a default engine (1200 m track,
2 boosts) and an empty, unstocked, uncapped slot.

Every well-formed command replies with 21 space-separated fields:

```
<TAG> <result> <state> <track_length_mm> <distance_mm> <elapsed_ms> <speed_mms>
<boost_charge> <boost_active_ms> <boosts_used> <max_boosts> <idle_ms>
<next_player_id> <best_time_ms> <completed_rides> <stocked> <stock>
<start_stock> <has_cap> <day_limit> <won_today>
```

(on one line). `TAG` is `INIT`, `START`, `BEGIN`, `TICK`, `BOOST`, `RESET`,
`AWARD`, `ROLLOVER`, `REFILL` or `STATE`. `result` is `1`/`0` for
success/failure, the tick code for `TICK`, and `1` for `RESET`, `ROLLOVER`,
`REFILL` and `STATE`. Booleans print as `1`/`0`. An unknown command or a
wrong argument count replies `ERR`.

## Mirror check

```sh
node rattle-brain/generate-trace.mjs                 # writes rattle-brain/trace-100k.txt
verdict-keeloracle < rattle-brain/trace-100k.txt > rattle-out-100k.txt
node rattle-brain/mirror-check.mjs --compare rattle-out-100k.txt
node rattle-brain/mirror-check.mjs --verify-bug-detection
node --test rattle-brain/reference.test.mjs
```

`--compare` exits 0 only when all 100,000 reply lines match byte for byte.
`--verify-bug-detection` replays the trace with each planted bug in the
reference and requires every one to change at least one reply line. The trace,
the oracle output and the oracle binary are build products and are not
committed.
