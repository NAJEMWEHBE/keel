// Unit tests for the JS reference of the keel brain (node --test rattle-brain/).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { targetSpeedMms, boostedSpeed, chargeGain, satAdd, CAP, newRide, newPrize, newContext, runCommand } from './reference.mjs';

test('target speed: stop, floor, cap and the line between', () => {
  assert.equal(targetSpeedMms(0), 0);
  assert.equal(targetSpeedMms(1), 4000 + Math.floor(18222 / 1100));
  assert.equal(targetSpeedMms(550), 4000 + 9111);
  assert.equal(targetSpeedMms(1099), 22205);
  assert.equal(targetSpeedMms(1100), 22222);
  assert.equal(targetSpeedMms(5000), 22222);
});

test('boosted speed and charge gain', () => {
  assert.equal(boostedSpeed(22222), 31110);
  assert.equal(boostedSpeed(0), 0);
  assert.equal(chargeGain(0, 500), 50);
  assert.equal(chargeGain(990, 500), 10);
  assert.equal(chargeGain(1000, 500), 0);
  assert.equal(chargeGain(0, 9), 0);
});

test('sat_add stops at 10^15', () => {
  assert.equal(satAdd(1, 2), 3);
  assert.equal(satAdd(CAP - 1, 5), CAP);
  assert.equal(satAdd(CAP, 0), CAP);
});

function rideToFullCharge(e) {
  assert.equal(e.start(true), true);
  assert.equal(e.beginRide(), true);
  // 20 ticks of 500 ms at 80.0 rpm = 10 s above 70 rpm -> charge 1000.
  for (let i = 0; i < 20; i++) e.stepTick(500, 800);
  assert.equal(e.boostCharge, 1000);
}

test('boost: only in Ride, full charge, none running, under max_boosts', () => {
  const e = newRide(100000000, 2);
  assert.equal(e.tryBoost(), false, 'Attract');
  rideToFullCharge(e);
  assert.equal(e.tryBoost(), true);
  assert.deepEqual([e.boostCharge, e.boostActiveMs, e.boostsUsed], [0, 3000, 1]);
  assert.equal(e.tryBoost(), false, 'charge empty and boost running');
  for (let i = 0; i < 20; i++) e.stepTick(500, 800);
  assert.equal(e.boostActiveMs, 0);
  for (let i = 0; i < 20; i++) e.stepTick(500, 800);
  assert.equal(e.tryBoost(), true);
  for (let i = 0; i < 40; i++) e.stepTick(500, 800);
  assert.equal(e.boostCharge, 1000);
  const before = JSON.stringify(e);
  assert.equal(e.tryBoost(), false, 'max_boosts reached');
  assert.equal(JSON.stringify(e), before, 'failed boost changes nothing');
  assert.equal(e.boostsUsed, 2);
});

test('tick: 10 s idle abandons, finish clamps and records best time', () => {
  const e = newRide(50000, 2);
  e.start(true); e.beginRide();
  e.stepTick(500, 800);
  for (let i = 0; i < 19; i++) assert.equal(e.stepTick(500, 0), 1);
  assert.equal(e.stepTick(500, 0), 3);
  assert.deepEqual([e.state, e.speedMms, e.completedRides], [0, 0, 0]);
  e.start(true); e.beginRide();
  let code = 1;
  while (code === 1) code = e.stepTick(500, 1200);
  assert.equal(code, 2);
  assert.deepEqual([e.state, e.distanceMm, e.completedRides, e.nextPlayerId], [4, 50000, 1, 2]);
  assert.equal(e.bestTimeMs, e.elapsedMs);
  assert.equal(e.stepTick(0, 800), 0);
  assert.equal(e.stepTick(501, 800), 0);
});

test('prize: stock guard, day cap, rollover and refill', () => {
  const p = newPrize(1, true, 5);
  assert.equal(p.tryAward(true), true);
  assert.equal(p.tryAward(true), false, 'stock is 0');
  assert.equal(p.tryAward(false), true, 'unstocked prize ignores stock');
  p.refillStock();
  assert.equal(p.stock, 1);
  const c = newPrize(10, true, 2);
  assert.equal(c.tryAward(true), true);
  assert.equal(c.tryAward(true), true);
  assert.equal(c.tryAward(true), false, 'day cap');
  c.dayRollover();
  assert.equal(c.tryAward(true), true);
  assert.equal(c.stock, 7);
});

test('line protocol', () => {
  const ctx = newContext();
  assert.equal(runCommand(ctx, 'INIT 0 2 1 3 1 2'), 'INIT 0 0 1200000 0 0 0 0 0 0 2 0 1 0 0 0 0 0 0 0 0');
  assert.equal(runCommand(ctx, 'INIT 5000 1 1 3 1 2'), 'INIT 1 0 5000 0 0 0 0 0 0 1 0 1 0 0 1 3 3 1 2 0');
  assert.equal(runCommand(ctx, 'START 0').split(' ').slice(0, 3).join(' '), 'START 1 1');
  assert.equal(runCommand(ctx, 'BEGIN_RIDE').split(' ').slice(0, 3).join(' '), 'BEGIN 0 1');
  assert.equal(runCommand(ctx, 'JUMP'), 'ERR');
  assert.equal(runCommand(ctx, 'TICK 5'), 'ERR');
  assert.equal(runCommand(ctx, 'STATE').split(' ')[0], 'STATE');
});
