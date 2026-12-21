#!/usr/bin/env node
// Bit-for-bit mirror check: JS reference vs the proved Rattle oracle.
//
//   node rattle-brain/mirror-check.mjs [--trace <file>] [--write <file>]
//                                      [--compare <rattle-out-file>] [--verify-bug-detection]
//
// --trace     the command trace (default: trace-100k.txt next to this script)
// --write     also save the reference replies to a file
// --compare   compare the oracle's replies with the reference; exits 0 only when
//             the trace has 100,000 commands and all 100,000 reply lines match
//             byte for byte (same line count, same bytes, LF line ends)
// --verify-bug-detection
//             replay the trace with each planted bug in the reference and
//             require every one to produce at least one differing line
//             (against the clean reference, and against the oracle output
//             too when --compare is given); the clean control must differ 0
import { readFileSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runTrace } from './reference.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 && i + 1 < args.length ? args[i + 1] : null;
};
const TRACE = opt('--trace') || join(here, 'trace-100k.txt');
const WRITE = opt('--write');
const COMPARE = opt('--compare');
const VERIFY = args.includes('--verify-bug-detection');
const EXPECTED_LINES = 100000;

export const PLANTED_BUGS = [
  'no-boost-cap',          // boosts_used < max_boosts guard removed
  'boost-3500ms',          // boost lasts 3.5 s instead of 3 s
  'start-mid-ride',        // START accepted during a ride
  'no-stock-guard',        // stocked && stock == 0 guard removed
  'no-day-cap',            // has_cap && won_today >= day_limit guard removed
  'charge-no-cap',         // boost charge can pass 1000
  'charge-at-60rpm',       // charge threshold 60.0 rpm instead of 70.0
  'boost-150',             // +50 % boost instead of +40 %
  'idle-11s',              // abandon after 11 s instead of 10 s
  'finish-no-clamp',       // distance not clamped to the track at Finish
  'best-time-slowest',     // best time keeps the slowest ride
];

const sha = (s) => createHash('sha256').update(s).digest('hex');
const toText = (lines) => lines.join('\n') + '\n';

function diffCount(a, b) {
  let n = Math.abs(a.length - b.length);
  const m = Math.min(a.length, b.length);
  for (let i = 0; i < m; i++) if (a[i] !== b[i]) n += 1;
  return n;
}

const traceText = readFileSync(TRACE, 'utf8');
const trace = traceText.split('\n');
if (trace[trace.length - 1] === '') trace.pop();
const expected = runTrace(trace);
const expectedText = toText(expected);
console.log(`trace: ${TRACE}`);
console.log(`trace commands: ${trace.length}  sha256: ${sha(traceText)}`);
console.log(`reference replies: ${expected.length}  sha256: ${sha(expectedText)}`);
if (WRITE) { writeFileSync(WRITE, expectedText); console.log(`reference replies written: ${WRITE}`); }

let ok = true;
let rattle = null;

if (COMPARE) {
  const rattleText = readFileSync(COMPARE, 'utf8');
  rattle = rattleText.split('\n');
  if (rattle[rattle.length - 1] === '') rattle.pop();
  console.log(`rattle replies: ${rattle.length}  sha256: ${sha(rattleText)}`);
  const mismatches = diffCount(expected, rattle);
  const shown = [];
  for (let i = 0; i < Math.min(expected.length, rattle.length) && shown.length < 5; i++) {
    if (expected[i] !== rattle[i]) shown.push(i);
  }
  for (const i of shown) {
    console.log(`  mismatch at line ${i + 1}: command "${trace[i]}"\n    reference: ${expected[i]}\n    rattle:    ${rattle[i]}`);
  }
  const bytesEqual = rattleText === expectedText;
  const pass = trace.length === EXPECTED_LINES && expected.length === EXPECTED_LINES && mismatches === 0 && bytesEqual;
  console.log(`compare: ${mismatches} mismatches across ${expected.length} lines; bytes equal: ${bytesEqual}`);
  if (trace.length !== EXPECTED_LINES) console.log(`compare: trace has ${trace.length} commands, need ${EXPECTED_LINES}`);
  console.log(`compare: ${pass ? 'PASS' : 'FAIL'}`);
  ok = ok && pass;
}

if (VERIFY) {
  const control = diffCount(expected, runTrace(trace));
  console.log(`bug detection: clean control differs on ${control} lines (must be 0)`);
  let caught = 0;
  for (const bug of PLANTED_BUGS) {
    const out = runTrace(trace, new Set([bug]));
    const vsRef = diffCount(expected, out);
    const vsRattle = rattle ? diffCount(rattle, out) : null;
    const isCaught = vsRef > 0 && (vsRattle === null || vsRattle > 0);
    if (isCaught) caught += 1;
    console.log(`  ${bug.padEnd(22)} differs on ${String(vsRef).padStart(6)} lines vs reference${vsRattle === null ? '' : `, ${String(vsRattle).padStart(6)} vs rattle`}  ${isCaught ? 'CAUGHT' : 'MISSED'}`);
  }
  const pass = control === 0 && caught === PLANTED_BUGS.length;
  console.log(`bug detection: ${caught}/${PLANTED_BUGS.length} planted bugs caught: ${pass ? 'PASS' : 'FAIL'}`);
  ok = ok && pass;
}

process.exit(ok ? 0 : 1);
