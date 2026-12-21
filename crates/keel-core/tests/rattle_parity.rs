//! Rust brain vs the Rattle protocol, line for line.
//!
//! * `protocol_trace_matches_reference_replies`: a fixed trace that runs all
//!   10 protocol commands (plus malformed lines) against golden replies made
//!   by `rattle-brain/reference.mjs`. Pure Rust, always runs.
//! * `hundred_thousand_command_trace_matches_js_reference`: generates the
//!   100,000-command trace with `rattle-brain/generate-trace.mjs`, replays it
//!   through [`OracleContext`] and compares every one of the 21 fields of
//!   every reply with the JavaScript reference (and through
//!   `mirror-check.mjs --compare`, byte for byte). It needs Node.js 18+ on
//!   `PATH` (or `KEEL_NODE`); set `KEEL_SKIP_NODE_PARITY=1` to skip it
//!   explicitly on a machine without Node.

use keel_core::OracleContext;
use std::path::{Path, PathBuf};
use std::process::Command;

const FIELDS: usize = 21;
const TRACE_COMMANDS: usize = 100_000;

fn lines_of(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// Compares two reply streams field by field; returns the mismatch count and
/// a description of the first few.
fn compare_replies(trace: &[&str], expected: &[&str], actual: &[String]) -> (usize, Vec<String>) {
    let mut mismatches = expected.len().abs_diff(actual.len());
    let mut shown = Vec::new();
    for (i, (exp, act)) in expected.iter().zip(actual).enumerate() {
        let ef: Vec<&str> = exp.split(' ').collect();
        let af: Vec<&str> = act.split(' ').collect();
        let fields_ok = ef == ["ERR"] || ef.len() == FIELDS;
        if !fields_ok || ef != af {
            mismatches += 1;
            if shown.len() < 5 {
                shown.push(format!(
                    "line {}: command {:?}\n  reference: {exp}\n  rust:      {act}",
                    i + 1,
                    trace.get(i).copied().unwrap_or("?")
                ));
            }
        }
    }
    (mismatches, shown)
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn protocol_trace_matches_reference_replies() {
    let trace_text = fixture("protocol-trace.txt");
    let expected_text = fixture("protocol-expected.txt");
    let trace = lines_of(&trace_text);
    let expected = lines_of(&expected_text);

    for cmd in ["INIT", "START", "BEGIN_RIDE", "TICK", "BOOST", "RESET", "AWARD", "ROLLOVER", "REFILL", "STATE"] {
        assert!(
            trace.iter().any(|l| l.split_whitespace().next() == Some(cmd)),
            "trace must exercise {cmd}"
        );
    }

    let actual = OracleContext::new().run_trace(trace.iter().copied());
    let (mismatches, shown) = compare_replies(&trace, &expected, &actual);
    assert_eq!(mismatches, 0, "{}", shown.join("\n"));
    assert_eq!(actual.len(), expected.len());
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn node(args: &[&str]) -> Option<std::process::Output> {
    let exe = std::env::var("KEEL_NODE").unwrap_or_else(|_| "node".into());
    match Command::new(&exe).args(args).output() {
        Ok(out) => Some(out),
        Err(e) => {
            if std::env::var("KEEL_SKIP_NODE_PARITY").as_deref() == Ok("1") {
                eprintln!("skipping the 100k Node parity check (KEEL_SKIP_NODE_PARITY=1): {e}");
                None
            } else {
                panic!(
                    "the 100k Rattle parity check needs Node.js 18+ ({exe:?} failed: {e}); \
                     install Node or set KEEL_SKIP_NODE_PARITY=1 to skip it explicitly"
                );
            }
        }
    }
}

fn require_ok(what: &str, out: &std::process::Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{what} failed ({}):\n{stdout}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

#[test]
fn hundred_thousand_command_trace_matches_js_reference() {
    let brain = repo_root().join("rattle-brain");
    let work = std::env::temp_dir().join(format!("keel-parity-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let trace_path = work.join("trace-100k.txt");
    let ref_path = work.join("reference-out-100k.txt");
    let rust_path = work.join("rust-out-100k.txt");
    let s = |p: &Path| p.to_string_lossy().into_owned();

    let Some(gen_out) = node(&[&s(&brain.join("generate-trace.mjs")), "--out", &s(&trace_path)]) else {
        return;
    };
    let gen_log = require_ok("generate-trace.mjs", &gen_out);
    assert!(gen_log.contains("coverage: PASS"), "{gen_log}");

    let Some(ref_out) = node(&[
        &s(&brain.join("mirror-check.mjs")),
        "--trace",
        &s(&trace_path),
        "--write",
        &s(&ref_path),
        "--verify-bug-detection",
    ]) else {
        return;
    };
    let ref_log = require_ok("mirror-check.mjs --verify-bug-detection", &ref_out);
    assert!(ref_log.contains("11/11 planted bugs caught: PASS"), "{ref_log}");

    let trace_text = std::fs::read_to_string(&trace_path).unwrap();
    let ref_text = std::fs::read_to_string(&ref_path).unwrap();
    let trace = lines_of(&trace_text);
    let expected = lines_of(&ref_text);
    assert_eq!(trace.len(), TRACE_COMMANDS);
    assert_eq!(expected.len(), TRACE_COMMANDS);

    let actual = OracleContext::new().run_trace(trace.iter().copied());
    assert_eq!(actual.len(), TRACE_COMMANDS);
    let (mismatches, shown) = compare_replies(&trace, &expected, &actual);
    assert_eq!(
        mismatches, 0,
        "Rust brain differs from reference.mjs on {mismatches} of {TRACE_COMMANDS} lines:\n{}",
        shown.join("\n")
    );

    // Byte-for-byte through the repo's own mirror check, like the oracle.
    std::fs::write(&rust_path, actual.join("\n") + "\n").unwrap();
    let Some(cmp_out) = node(&[
        &s(&brain.join("mirror-check.mjs")),
        "--trace",
        &s(&trace_path),
        "--compare",
        &s(&rust_path),
    ]) else {
        return;
    };
    let cmp_log = require_ok("mirror-check.mjs --compare", &cmp_out);
    assert!(cmp_log.contains("compare: 0 mismatches across 100000 lines; bytes equal: true"), "{cmp_log}");
    assert!(cmp_log.contains("compare: PASS"), "{cmp_log}");
    println!("{gen_log}\n{ref_log}\n{cmp_log}");

    let _ = std::fs::remove_dir_all(&work);
}
