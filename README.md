# keel

**keel** is a lightweight, cross-platform Rust 3D game engine paired with a mathematically proved [Rattle](https://github.com/anthropics/rattle) logic brain and pluggable hardware inputs (Bluetooth LE bike cadence sensors, USB arcade buttons, keyboard, and touch).

Built to run at smooth 60 fps on Android 14 kiosk/mobile GPUs (OpenGL ES 3.2 / Vulkan) as well as Windows, macOS, and Linux from one shared Rust codebase.

## Architecture

- **`crates/keel-core`**: Deterministic fixed-timestep simulation, 3D spline and camera math, glTF 2.0 (`.glb`) asset loading, zero-code JSON Theme/Skin packs (logos, colors, bilingual English/Arabic copy, optional prize tiers), and standard Bluetooth Cycling Speed & Cadence (`0x1816` / `0x2A5B`) packet decoding.
- **`crates/keel-render`**: Cross-platform `wgpu` 3D renderer supporting both portrait (9:16) and landscape (16:9) viewports, bioluminescent/PBR-lite shaders tuned for mobile GPUs, depth fog, particles, and crisp bilingual HUD overlays.
- **`crates/keel-rattle`**: Rattle proved-logic brain specification, AnTT proofs, deterministic 100,000-case mirror checker, and runtime bridge ensuring game rules (speed curves, boost limits, timers, leaderboards, and prize caps) match the mathematically proved oracle bit-for-bit.
- **`android/keel-android`**: Zero-Gradle Android SDK host (`aapt2` + `javac` + `d8` + `zipalign` + `apksigner`) providing fullscreen portrait kiosk mode, native Bluetooth LE GATT cadence scanning, USB/wireless button forwarding, JNI bridge into Rust, and optional offline on-device Rattle oracle verification.

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
