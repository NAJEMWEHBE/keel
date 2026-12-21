# keel

**keel** is a lightweight, cross-platform Rust 3D game engine paired with a mathematically proved [Rattle](https://github.com/anthropics/rattle) logic brain and pluggable hardware inputs (Bluetooth LE bike cadence sensors, USB arcade buttons, keyboard, and touch).

Built to run at smooth 60 fps on Android 14 kiosk/mobile GPUs (OpenGL ES 3.2 / Vulkan) as well as Windows, macOS, and Linux from one shared Rust codebase.

## Architecture

- **`crates/keel-core`**: Deterministic fixed-timestep simulation, 3D spline and camera math, glTF 2.0 (`.glb`) asset loading, zero-code JSON Theme/Skin packs (logos, colors, bilingual English/Arabic copy, optional prize tiers), and standard Bluetooth Cycling Speed & Cadence (`0x1816` / `0x2A5B`) packet decoding.
- **`crates/keel-render`**: Cross-platform `wgpu` 3D renderer supporting both portrait (9:16) and landscape (16:9) viewports, bioluminescent/PBR-lite shaders tuned for mobile GPUs, depth fog, particles, and crisp bilingual HUD overlays.
- **`crates/keel-db`**: Crash-safe embedded SQLite (WAL, `synchronous=FULL`) store for events, rides, the top-10 leaderboard, an append-only prize journal (`UNIQUE(ride_id)`: never a double award), skins and a sync outbox, plus staff CSV/JSON reports. `KeelSession::with_storage(skin, models_dir, data_dir)` persists a kiosk in `<data_dir>/keel.db` and restores it after a reboot; in the staff menu OK exports reports to `<data_dir>/reports/`, LEFT restocks prizes and RIGHT starts a new event.
- **Five-zone dive**: put `surface.glb`, `kelp.glb`, `cathedral.glb`, `leviathan.glb` and `vault.glb` (each covering local `z = -15..115` m) in the models folder and the world lays them end to end along a 575 m corridor (progress 0.0–0.2 Surface ... 0.8–1.0 Vault) with matching fog and light per zone. Missing zones repeat `cathedral.glb`; with no zone models the procedural canyon is used.
- **`crates/keel-rattle`**: Rattle proved-logic brain specification, AnTT proofs, deterministic 100,000-case mirror checker, and runtime bridge ensuring game rules (speed curves, boost limits, timers, leaderboards, and prize caps) match the mathematically proved oracle bit-for-bit. `cargo test -p keel-core --test rattle_parity` replays the 100,000-command trace from `rattle-brain/generate-trace.mjs` through the Rust brain and requires 0 mismatches against `rattle-brain/reference.mjs` on all 21 fields (needs Node.js 18+; `KEEL_SKIP_NODE_PARITY=1` skips it explicitly).
- **`android/keel-android`**: Zero-Gradle Android SDK host (`aapt2` + `javac` + `d8` + `zipalign` + `apksigner`) providing fullscreen portrait kiosk mode, native Bluetooth LE GATT cadence scanning, USB/wireless button forwarding, JNI bridge into Rust, and optional offline on-device Rattle oracle verification.

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
