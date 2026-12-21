// Pure JavaScript reference of the keel brain (rattle/src/lib.rt).
// Same integer rules, same order of steps, same line protocol as the Rattle
// oracle (rattle/oracle/main.rt). Every value stays below 2^53, so a Number
// holds it exactly; integer division is done with idiv().
//
// `bugs` (a Set of names) plants a known fault, used only by
// mirror-check.mjs --verify-bug-detection to prove the check catches it.

export const CAP = 1_000_000_000_000_000;

const idiv = (a, b) => (a - (a % b)) / b;

export function satAdd(a, b) {
  if (a >= CAP) return CAP;
  if (b >= CAP - a) return CAP;
  return a + b;
}

export function targetSpeedMms(rpmX10) {
  if (rpmX10 === 0) return 0;
  if (rpmX10 >= 1100) return 22222;
  return 4000 + idiv(rpmX10 * 18222, 1100);
}

export function boostedSpeed(base, bugs = NO_BUGS) {
  return idiv(base * (bugs.has('boost-150') ? 150 : 140), 100);
}

export function chargeGain(charge, dtMs, bugs = NO_BUGS) {
  if (charge >= 1000 && !bugs.has('charge-no-cap')) return 0;
  const room = 1000 - charge;
  const add = idiv(dtMs * 100, 1000);
  if (bugs.has('charge-no-cap')) return add;
  if (add < room) return add;
  return room;
}

export function validInit(trackMm, maxBoosts, stocked, prizeStock, hasCap, dayLimit) {
  if (trackMm === 0 || trackMm > 100000000) return false;
  if (maxBoosts > 1000) return false;
  if (stocked > 1 || hasCap > 1) return false;
  if (prizeStock > 1000000000 || dayLimit > 1000000000) return false;
  return true;
}

const NO_BUGS = new Set();

export class RideEngine {
  constructor(trackLengthMm, maxBoosts, bugs = NO_BUGS) {
    this.state = 0;
    this.trackLengthMm = trackLengthMm;
    this.distanceMm = 0;
    this.elapsedMs = 0;
    this.speedMms = 0;
    this.boostCharge = 0;
    this.boostActiveMs = 0;
    this.boostsUsed = 0;
    this.maxBoosts = maxBoosts;
    this.idleMs = 0;
    this.nextPlayerId = 1;
    this.bestTimeMs = 0;
    this.completedRides = 0;
    Object.defineProperty(this, 'bugs', { value: bugs, enumerable: false });
  }

  start(awake) {
    if (this.state !== 0 && this.state !== 1 && this.state !== 4 && !(this.bugs.has('start-mid-ride') && this.state === 3)) return false;
    this.state = awake ? 2 : 1;
    return true;
  }

  beginRide() {
    if (this.state !== 2) return false;
    this.state = 3;
    this.distanceMm = 0;
    this.elapsedMs = 0;
    this.speedMms = 0;
    this.boostsUsed = 0;
    this.boostCharge = 0;
    this.boostActiveMs = 0;
    this.idleMs = 0;
    return true;
  }

  reset() {
    this.state = 0;
    this.distanceMm = 0;
    this.elapsedMs = 0;
    this.speedMms = 0;
    this.boostsUsed = 0;
    this.boostCharge = 0;
    this.boostActiveMs = 0;
    this.idleMs = 0;
  }

  tryBoost() {
    const b = this.bugs;
    if (this.state !== 3) return false;
    if (this.boostCharge < 1000) return false;
    if (this.boostActiveMs !== 0) return false;
    if (this.boostsUsed >= this.maxBoosts && !b.has('no-boost-cap')) return false;
    this.boostCharge = 0;
    this.boostActiveMs = b.has('boost-3500ms') ? 3500 : 3000;
    this.boostsUsed += 1;
    return true;
  }

  stepTick(dtMs, rpmX10) {
    const b = this.bugs;
    if (dtMs === 0 || dtMs > 500) return 0;
    if (this.state !== 3) return 0;
    const base = targetSpeedMms(rpmX10);
    const boosting = this.boostActiveMs > 0;
    const effective = boosting ? boostedSpeed(base, b) : base;
    if (boosting) {
      if (this.boostActiveMs > dtMs) this.boostActiveMs -= dtMs;
      else this.boostActiveMs = 0;
    } else if (rpmX10 >= (b.has('charge-at-60rpm') ? 600 : 700)) {
      this.boostCharge += chargeGain(this.boostCharge, dtMs, b);
    }
    this.speedMms = effective;
    this.distanceMm = satAdd(this.distanceMm, idiv(effective * dtMs, 1000));
    this.elapsedMs = satAdd(this.elapsedMs, dtMs);
    if (rpmX10 === 0) this.idleMs = satAdd(this.idleMs, dtMs);
    else this.idleMs = 0;
    if (this.idleMs >= (b.has('idle-11s') ? 11000 : 10000)) {
      this.state = 0;
      this.speedMms = 0;
      return 3;
    }
    if (this.distanceMm >= this.trackLengthMm) {
      this.state = 4;
      if (!b.has('finish-no-clamp')) this.distanceMm = this.trackLengthMm;
      this.completedRides = satAdd(this.completedRides, 1);
      this.nextPlayerId = satAdd(this.nextPlayerId, 1);
      if (b.has('best-time-slowest')) {
        if (this.bestTimeMs === 0 || this.elapsedMs > this.bestTimeMs) this.bestTimeMs = this.elapsedMs;
      } else if (this.bestTimeMs === 0 || this.elapsedMs < this.bestTimeMs) {
        this.bestTimeMs = this.elapsedMs;
      }
      return 2;
    }
    return 1;
  }
}

export class PrizeSlot {
  constructor(startStock, hasCap, dayLimit, bugs = NO_BUGS) {
    this.stock = startStock;
    this.startStock = startStock;
    this.hasCap = hasCap;
    this.dayLimit = dayLimit;
    this.wonToday = 0;
    Object.defineProperty(this, 'bugs', { value: bugs, enumerable: false });
  }

  tryAward(stocked) {
    const b = this.bugs;
    if (stocked && this.stock === 0 && !b.has('no-stock-guard')) return false;
    if (this.hasCap && this.wonToday >= this.dayLimit && !b.has('no-day-cap')) return false;
    if (this.wonToday >= CAP) return false;
    // The planted no-stock-guard bug lets stock go negative, as an unguarded
    // signed counter would.
    if (stocked) this.stock -= 1;
    this.wonToday += 1;
    return true;
  }

  dayRollover() {
    this.wonToday = 0;
  }

  refillStock() {
    this.stock = this.startStock;
  }
}

export const newRide = (trackMm, maxBoosts, bugs) => new RideEngine(trackMm, maxBoosts, bugs);
export const newPrize = (startStock, hasCap, dayLimit, bugs) => new PrizeSlot(startStock, hasCap, dayLimit, bugs);

// ---------------------------------------------------------------------------
// Line protocol (see PROTOCOL.md)

export function newContext(bugs = NO_BUGS) {
  return { bugs, e: newRide(1200000, 2, bugs), p: newPrize(0, false, 0, bugs), stocked: false };
}

function num(s) {
  if (!/^[0-9]+$/.test(s)) throw new Error(`not a u64: ${s}`);
  const v = Number(s);
  if (!Number.isSafeInteger(v)) throw new Error(`value too large for the reference: ${s}`);
  return v;
}

const bit = (x) => (x ? 1 : 0);

export function show(tag, r, { e, p, stocked }) {
  return [
    tag, r, e.state, e.trackLengthMm, e.distanceMm, e.elapsedMs, e.speedMms, e.boostCharge,
    e.boostActiveMs, e.boostsUsed, e.maxBoosts, e.idleMs, e.nextPlayerId, e.bestTimeMs,
    e.completedRides, bit(stocked), p.stock, p.startStock, bit(p.hasCap), p.dayLimit, p.wonToday,
  ].join(' ');
}

// Returns the reply line, or null for a blank line (the oracle prints nothing).
export function runCommand(ctx, line) {
  const a = line.split(/\s+/).filter((w) => w.length > 0);
  if (a.length === 0) return null;
  const cmd = a[0];
  if (cmd === 'INIT' && a.length === 7) {
    const [track, boosts, st, stock, cap, limit] = a.slice(1).map(num);
    const ok = validInit(track, boosts, st, stock, cap, limit);
    if (ok) {
      ctx.e = newRide(track, boosts, ctx.bugs);
      ctx.p = newPrize(stock, cap === 1, limit, ctx.bugs);
      ctx.stocked = st === 1;
    }
    return show('INIT', bit(ok), ctx);
  }
  if (cmd === 'START' && a.length === 2) return show('START', bit(ctx.e.start(num(a[1]) !== 0)), ctx);
  if (cmd === 'BEGIN_RIDE' && a.length === 1) return show('BEGIN', bit(ctx.e.beginRide()), ctx);
  if (cmd === 'TICK' && a.length === 3) return show('TICK', ctx.e.stepTick(num(a[1]), num(a[2])), ctx);
  if (cmd === 'BOOST' && a.length === 1) return show('BOOST', bit(ctx.e.tryBoost()), ctx);
  if (cmd === 'RESET' && a.length === 1) { ctx.e.reset(); return show('RESET', 1, ctx); }
  if (cmd === 'AWARD' && a.length === 1) return show('AWARD', bit(ctx.p.tryAward(ctx.stocked)), ctx);
  if (cmd === 'ROLLOVER' && a.length === 1) { ctx.p.dayRollover(); return show('ROLLOVER', 1, ctx); }
  if (cmd === 'REFILL' && a.length === 1) { ctx.p.refillStock(); return show('REFILL', 1, ctx); }
  if (cmd === 'STATE' && a.length === 1) return show('STATE', 1, ctx);
  return 'ERR';
}

// Run a whole trace (array of lines) and return the reply lines.
export function runTrace(lines, bugs = NO_BUGS) {
  const ctx = newContext(bugs);
  const out = [];
  for (const line of lines) {
    const r = runCommand(ctx, line);
    if (r !== null) out.push(r);
  }
  return out;
}
