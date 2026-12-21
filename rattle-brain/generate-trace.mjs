#!/usr/bin/env node
// Deterministic 100,000-command trace for the keel brain mirror check.
//
//   node rattle-brain/generate-trace.mjs [--out <file>] [--count <n>] [--seed <n>]
//
// Default output: trace-100k.txt next to this script (git-ignored).
// The generator steers itself with the JS reference so rides really finish,
// abandon, boost and hit prize caps; then it checks that every behaviour it
// must cover happened at least once and exits 1 if one is missing.
import { writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { newContext, runCommand } from './reference.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const opt = (name, dflt) => {
  const i = args.indexOf(name);
  return i >= 0 && i + 1 < args.length ? args[i + 1] : dflt;
};
const OUT = opt('--out', join(here, 'trace-100k.txt'));
const COUNT = Number(opt('--count', '100000'));
const SEED = Number(opt('--seed', '20261221'));

// mulberry32
let seed = SEED >>> 0;
function rand() {
  seed = (seed + 0x6d2b79f5) >>> 0;
  let t = seed;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
const int = (lo, hi) => lo + Math.floor(rand() * (hi - lo + 1));
const pick = (xs) => xs[Math.floor(rand() * xs.length)];
const chance = (p) => rand() < p;

const lines = [];
const ctx = newContext();
const cov = {};
const hit = (k) => { cov[k] = (cov[k] || 0) + 1; };
const full = () => lines.length >= COUNT;

// Emit one command, run it through the reference, record what it covered.
function emit(cmd) {
  if (full()) return null;
  const e = ctx.e;
  const p = ctx.p;
  const pre = {
    state: e.state, charge: e.boostCharge, active: e.boostActiveMs, used: e.boostsUsed, max: e.maxBoosts,
    best: e.bestTimeMs, stock: p.stock, cap: p.hasCap, won: p.wonToday, limit: p.dayLimit, stocked: ctx.stocked,
  };
  lines.push(cmd);
  const out = runCommand(ctx, cmd);
  const f = out.split(' ');
  const tag = f[0];
  const r = Number(f[1]);
  hit(`state-${ctx.e.state}`);
  if (tag === 'ERR') hit('err-line');
  else if (tag === 'INIT') hit(r ? 'init-ok' : 'init-rejected');
  else if (tag === 'START') hit(r ? (ctx.e.state === 1 ? 'start-wakewait' : 'start-countdown') : 'start-rejected');
  else if (tag === 'BEGIN') hit(r ? 'begin-ok' : 'begin-rejected');
  else if (tag === 'TICK') {
    hit(['tick-rejected', 'tick-riding', 'tick-finish', 'tick-abandon'][r]);
    if (r === 0 && pre.state === 3) hit('tick-bad-dt');
    if (r >= 1 && pre.active > 0) hit('tick-boosted');
    if (r >= 1 && pre.charge < 1000 && ctx.e.boostCharge === 1000) hit('charge-filled');
    if (r === 2 && ctx.e.bestTimeMs !== pre.best && pre.best !== 0) hit('best-improved');
    if (r === 2 && ctx.e.bestTimeMs === pre.best) hit('best-kept');
  } else if (tag === 'BOOST') {
    if (r) { hit('boost-ok'); if (ctx.e.boostsUsed === ctx.e.maxBoosts) hit('boost-reached-max'); }
    else if (pre.state !== 3) hit('boost-fail-not-ride');
    else if (pre.charge < 1000) hit('boost-fail-low-charge');
    else if (pre.active > 0) hit('boost-fail-running');
    else if (pre.used >= pre.max) hit('boost-fail-max');
  } else if (tag === 'RESET') hit(pre.state === 3 ? 'reset-mid-ride' : 'reset');
  else if (tag === 'AWARD') {
    if (r) hit(pre.stocked ? 'award-ok-stocked' : 'award-ok-unstocked');
    else if (pre.stocked && pre.stock === 0) hit('award-fail-stock');
    else if (pre.cap && pre.won >= pre.limit) hit('award-fail-cap');
  } else if (tag === 'ROLLOVER') hit('rollover');
  else if (tag === 'REFILL') hit('refill');
  else if (tag === 'STATE') hit('state-query');
  return r;
}

function init() {
  if (chance(0.08)) {
    // Invalid: zero track, oversize track, bad flags, too many boosts.
    emit(pick([
      `INIT 0 2 1 3 1 2`,
      `INIT ${int(100000001, 900000000)} 2 0 0 0 0`,
      `INIT 50000 2 2 3 1 2`,
      `INIT 50000 2 1 3 7 2`,
      `INIT 50000 ${int(1001, 5000)} 1 3 1 2`,
      `INIT 50000 2 1 ${int(1000000001, 3000000000)} 1 2`,
    ]));
    return;
  }
  const roll = rand();
  const track = roll < 0.3 ? 1200000 : roll < 0.8 ? int(3000, 60000) : int(60001, 400000);
  const boosts = pick([0, 1, 2, 2, 2, 3, 5]);
  const stocked = chance(0.7) ? 1 : 0;
  const stock = pick([0, 1, 2, 3, 5, 8]);
  const cap = chance(0.6) ? 1 : 0;
  const limit = pick([0, 1, 2, 3, 5]);
  emit(`INIT ${track} ${boosts} ${stocked} ${stock} ${cap} ${limit}`);
}

function dt() {
  const r = rand();
  if (r < 0.02) return pick([0, int(501, 2000)]); // rejected
  if (r < 0.40) return pick([16, 17, 33, 50]);
  if (r < 0.75) return pick([100, 125, 250]);
  if (r < 0.95) return 500;
  return int(1, 500);
}

function noise() {
  emit(pick(['BOOST', 'TICK 100 800', 'BEGIN_RIDE', 'AWARD', 'STATE', 'ROLLOVER', 'REFILL', 'START 0']));
}

function malformed() {
  emit(pick(['JUMP', 'TICK 5', 'INIT 1 2', 'START', 'BOOST 1', 'STATE now', 'RESET 0', 'AWARD 2']));
}

function ride() {
  const profile = pick(['racer', 'racer', 'cruiser', 'sprinter', 'quitter', 'stopstart', 'resetter', 'lazy']);
  const resetAt = profile === 'resetter' ? int(5, 200) : -1;
  const quitAt = profile === 'quitter' ? int(5, 300) : -1;
  let n = 0;
  let stopRun = 0;
  while (ctx.e.state === 3 && !full()) {
    n += 1;
    if (n === resetAt) { emit('RESET'); return; }
    if (n > 8000) { emit('RESET'); return; } // safety: never ride forever
    let rpm;
    if (quitAt >= 0 && n >= quitAt) rpm = 0;
    else if (profile === 'racer') rpm = int(700, 1300);
    else if (profile === 'cruiser') rpm = int(150, 900);
    else if (profile === 'sprinter') rpm = chance(0.1) ? int(1100, 100000) : int(1000, 1500);
    else if (profile === 'lazy') rpm = chance(0.3) ? 0 : int(1, 699);
    else if (profile === 'stopstart') {
      if (stopRun > 0) { stopRun -= 1; rpm = 0; } else if (chance(0.05)) { stopRun = int(1, 25); rpm = 0; } else rpm = int(500, 1200);
    } else rpm = int(700, 1300);
    emit(`TICK ${dt()} ${rpm}`);
    if (ctx.e.state !== 3) break;
    if (ctx.e.boostCharge >= 1000 && ctx.e.boostActiveMs === 0 && chance(0.6)) emit('BOOST');
    else if (chance(0.02)) emit('BOOST');
    if (chance(0.01)) emit('STATE');
    if (chance(0.003)) noise();
  }
}

function afterRide() {
  const finished = ctx.e.state === 4;
  if (finished) {
    const awards = pick([1, 1, 1, 2, 3]);
    for (let i = 0; i < awards; i++) emit('AWARD');
  }
  if (chance(0.15)) emit('TICK 100 800'); // rejected outside Ride
  if (chance(0.15)) emit('BOOST');
  if (chance(0.12)) emit('ROLLOVER');
  if (chance(0.10)) emit('REFILL');
  if (chance(0.10)) emit('STATE');
  if (chance(0.05)) emit('RESET');
}

while (!full()) {
  if (lines.length === 0 || chance(0.04)) init();
  if (chance(0.01)) malformed();
  if (chance(0.03)) noise();
  // Wake: sometimes no sensor yet, sometimes poke BEGIN_RIDE too early.
  if (chance(0.3)) {
    emit('START 0');
    if (chance(0.4)) emit('BEGIN_RIDE');
    if (chance(0.3)) emit('TICK 100 900');
  }
  emit('START 1');
  if (chance(0.05)) emit('START 1'); // rejected in Countdown
  if (chance(0.05)) emit('BOOST');
  emit('BEGIN_RIDE');
  if (chance(0.02)) emit('START 1'); // rejected in Ride
  ride();
  afterRide();
}

const REQUIRED = [
  'state-0', 'state-1', 'state-2', 'state-3', 'state-4',
  'init-ok', 'init-rejected', 'err-line',
  'start-wakewait', 'start-countdown', 'start-rejected', 'begin-ok', 'begin-rejected',
  'tick-rejected', 'tick-bad-dt', 'tick-riding', 'tick-finish', 'tick-abandon', 'tick-boosted', 'charge-filled',
  'best-improved', 'best-kept',
  'boost-ok', 'boost-reached-max', 'boost-fail-not-ride', 'boost-fail-low-charge', 'boost-fail-max',
  'reset', 'reset-mid-ride',
  'award-ok-stocked', 'award-ok-unstocked', 'award-fail-stock', 'award-fail-cap',
  'rollover', 'refill', 'state-query',
];

const text = lines.join('\n') + '\n';
writeFileSync(OUT, text);
const sha = createHash('sha256').update(text).digest('hex');
console.log(`trace: ${OUT}`);
console.log(`commands: ${lines.length}  seed: ${SEED}  sha256: ${sha}`);
const missing = REQUIRED.filter((k) => !cov[k]);
for (const k of REQUIRED) console.log(`  ${k.padEnd(24)} ${cov[k] || 0}`);
if (lines.length !== COUNT) { console.error(`FAIL: wrote ${lines.length} commands, wanted ${COUNT}`); process.exit(1); }
if (missing.length) { console.error(`FAIL: trace does not cover: ${missing.join(', ')}`); process.exit(1); }
// A boost refused only because one is running needs a full charge while a
// boost runs, which the proved invariant (boost running -> charge 0) rules out.
console.log(`  ${'boost-fail-running'.padEnd(24)} ${cov['boost-fail-running'] || 0} (proved unreachable, must be 0)`);
if (cov['boost-fail-running']) { console.error('FAIL: reference reached a state the proof rules out'); process.exit(1); }
console.log('coverage: PASS (every required behaviour appears at least once)');
