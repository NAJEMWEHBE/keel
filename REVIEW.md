# REVIEW.md — keel

Cold code review checklist for pull requests in `keel`:

1. **Public repo cleanliness:** Zero private machine names, local `C:\Users\...` paths, client names, or secrets in code, tests, comments, or commit messages.
2. **Correctness & determinism:** Core simulation, BLE CSC (`0x1816`/`0x2A5B`) decoding (including uint16 crank rollover and uint16 1/1024s timestamp rollover!), boost limits, leaderboard ranking, and prize stock/cap enforcement have zero overflow panics and match the Rattle specification.
3. **Cross-platform safety:** Rust crates compile cleanly with zero warnings (`cargo test`, `cargo clippy --all-targets`) without breaking Android `arm64-v8a` or desktop targets.
4. **Android lifecycle & permissions:** BLE scanning handles Android 12+ (`BLUETOOTH_SCAN`, `BLUETOOTH_CONNECT`) and graceful degradation when Bluetooth is off or unavailable; JNI pointers/surfaces are safely lifecycle-managed without use-after-free or deadlocks.
5. **No weakened tests:** Every new behavior has real failing-first tests; no ignored or gutted assertions.
