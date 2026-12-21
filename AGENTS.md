# AGENTS.md — keel

`keel` is a public, open-source cross-platform Rust 3D game engine paired with a Rattle proved-logic brain and pluggable hardware inputs (BLE cadence sensors, USB/keyboard buttons, touch).

## Hard Rules
- **Public repository hygiene:** Never commit private host names, internal machine specs, personal paths, client names, or secrets. Keep every doc, test, and comment clean and generic.
- **Test-first & deterministic core:** All ride physics, boost rules, cadence decoding, skin parsing, and leaderboard/prize state machines must have deterministic unit tests and match the Rattle specification bit-for-bit.
- **Zero-Gradle Android host:** Keep `android/keel-android` buildable directly via Android SDK CLI tools (`aapt2`, `javac`, `d8`, `zipalign`, `apksigner`) with pure-JVM unit tests runnable on every build.
- **Mobile GPU budget:** Keep shaders and draw calls lean for mobile OpenGL ES 3.2 / Vulkan 1.1 GPUs at portrait 4K (minimal draw calls, baked/unlit-friendly lighting, no heavy desktop-only post-processing required).
- **License:** Dual-licensed `MIT OR Apache-2.0`. Only add permissive dependencies (`MIT`, `Apache-2.0`, `BSD`, `Zlib`, `ISC`, `CC0`).
