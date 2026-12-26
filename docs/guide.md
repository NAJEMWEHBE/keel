# Build your own ride

[← Try Lumen Run](../README.md#try-the-ride)

## Make it yours

Copy [examples/lumen](../examples/lumen/) to `examples/my-ride`. Open the copy of [skin.json](../examples/lumen/skin.json) and change `title_en` to a name you’ll recognize. Run this from the repository root to see the title screen before pedaling.

```sh
cargo run -p demo-rider -- --models examples/my-ride --skin examples/my-ride/skin.json
```

Press **L** to check the Arabic title. Tap **Space** or **W** to ride. Use **R** to reset.

| To change | Edit |
| --- | --- |
| The opening screen | `title_en`, `title_ar`, `subtitle_en` and `subtitle_ar` |
| Starting language | Set `default_language` to `"en"` or `"ar"` |
| Course labels | Keep five entries in `zones`, each with `en` and `ar` |
| Water tint | Set `surface_water_color` and `abyss_water_color` to red, green and blue values from 0 to 1 |
| Vehicle | Replace `sub.glb` and `rotors.glb`. The sample hull uses its own materials. `hull_color` tints the built-in fallback hull. |

### Change the scenery

Lumen Run uses one original reef model across five lighting zones. Replace one stretch at a time by adding files to your copy of the sample folder, in course order.

```text
surface.glb → kelp.glb → cathedral.glb → leviathan.glb → vault.glb
```

Use binary glTF 2.0 with Y up and the course along positive Z. Each section covers local Z from −15 to 115 meters. Keep the center clear for the camera and sub. The engine places sections 115 meters apart and reuses `cathedral.glb` for missing sections. Omit `--models` to see the built-in canyon and vehicle.

### Build a different world

Put a `scene.json` beside your models and keel builds that world instead of the ocean. This one is complete: a curved course through black space with two asteroids made from one model.

```json
{
  "track": { "points": [[0, 0, 0], [14, 5, 120], [-14, -5, 240], [0, 0, 360]] },
  "models": [
    { "file": "asteroid.glb", "at": [6, 2, 40] },
    { "file": "asteroid.glb", "at": [-9, 0, 130], "turn": 70, "scale": 2.5 }
  ],
  "moods": [
    { "at": 0, "fog": [0, 0, 0.004], "sky": [0.004, 0.002, 0.012] },
    { "at": 1, "fog": [0.06, 0.015, 0.002], "sky": [0.02, 0.004, 0.02] }
  ]
}
```

| Field | What it does |
| --- | --- |
| `track` | `"straight": 575` for a straight course in meters, or `points` for a curve through at least four `[x, y, z]` points |
| `models` | Each `file` stands `at` a point, with an optional `turn` in degrees and `scale` |
| `moods` | Background colors at points along the course, 0 to 1. `fog` is level and down, `sky` is up. Optional: `glow` from below and `shafts` of light from above, up to 1.2. Leave `shafts` out or at 0 for none |
| `hero`, `rotors` | The vehicle model and the parts that spin. Only the first six meshes in `rotors` are drawn. Without `hero` you get `sub.glb` or the built-in submarine |
| `haze` | How fast distance fades, at the start and the end. Water is about `[0.0085, 0.014]`. Leave it out for clear space |
| `caustics` | Moving water light at the start and the end, 0 to 1 |
| `light` | `from` is the direction to the sun. `sun`, `sky` and `ground` are its colors |
| `stand_in` | A model to use when another one is missing |
| `skin_tint` | How much of the skin’s water colors to mix in, 0 to 1 |

Colors are linear red, green and blue. The demo stops and names the problem if a field is misspelled, or a model is missing or damaged. An unattended kiosk shows the ocean instead and gives the full reason in its staff menu, below the last result. If one of the ocean’s own models is damaged, rock or the built-in part takes its place and the staff menu says so.

A model may keep its data and pictures in separate `.bin`, `.png`, `.jpg` or `.jpeg` files. Put them beside it in the same folder, on a kiosk too. keel refuses a model that reaches outside its folder, has more than 4 million corners or carries a picture with a side over 16,384 pixels. A picture too large for the kiosk’s GPU is shrunk to fit.

A vehicle of your own still gets the built-in submarine’s boost rings. They sit 1.05 meters left and right of its center, 0.1 below it and about 2 meters behind it, so shape yours around those spots.

Try the empty sample, then read [the ocean’s own scene](../crates/keel-core/scenes/deep-sea.json).

```sh
cargo run -p demo-rider -- --autopedal 90 --models examples/space --skin examples/space/skin.json
```

## Run a kiosk

### Connect a bicycle on Android

Use a Bluetooth LE sensor that reports **crank revolutions** through the Cycling Speed and Cadence service. A wheel-only reading won’t tell keel how fast the rider pedals.

1. Follow the [Android build guide](../android/keel-android/README.md) for the SDK, native library and APK. To include Lumen Run, put `skin.json` at the root of the Android asset folder and the three GLBs in its `models/` subfolder.
2. Mount the sensor in cadence mode as directed by its maker. Keep other cadence sensors asleep for the first pairing.
3. Open the app, grant Bluetooth permissions and turn the crank. The host remembers the first compatible sensor that completes setup. Check that pedaling starts the countdown and changes the speed.

The desktop demo simulates cadence. Its sensor status can still say **Searching** while simulated pedals are active.

### Save results on a computer

Run from the repository root. Pick a writable folder outside your checkout for the results.

```sh
cargo run -p demo-rider -- --models examples/lumen --skin examples/lumen/skin.json --data-dir ../ride-data
```

Finish a ride, press **M** for the staff menu, then **Enter** to export CSV and JSON reports to `../ride-data/reports/`. Press **M** again to close the menu. In that menu, **Left** restocks prizes and **Right** starts a new event.

With `--data-dir`, keel stores rides, the leaderboard and the prize journal in `keel.db`. Without it, desktop results last only for the current session and prizes stay off. Android uses the app’s private files directory.

## Inside the engine

| Start here | What it handles |
| --- | --- |
| [Desktop demo](../examples/demo-rider/src/main.rs) | Command-line options, demo window and headless screenshots |
| [keel-core](../crates/keel-core/src/) | Ride rules, Bluetooth cadence decoding, skin parsing and 3D models |
| [keel-render](../crates/keel-render/src/) | Session input, the wgpu renderer and English and Arabic overlays |
| [keel-db](../crates/keel-db/src/) | SQLite storage, leaderboard, prize journal and staff reports |
| [Android bridge](../crates/keel-android/src/) | Calls between the Android host and Rust |
| [Rattle rules](../rattle-brain/RULES.md) and [protocol](../rattle-brain/PROTOCOL.md) | The logic specification and command format |

To capture the sample without opening a window, append `--shot ride.png` to the [quick start](../README.md#try-the-ride) command. This renders a 540 × 960 portrait frame in memory without saving a ride.

Add `--kiosk` to see the Android picture at its 972 × 1728 scene size, and `--at 0.5` to jump to any point on the course from 0 to 1.

```sh
cargo run -p demo-rider -- --models examples/lumen --skin examples/lumen/skin.json --kiosk --at 0.5 --shot kiosk.png
```

### Keep surfaces sharp

Rough, non-metal materials with a color texture get fine stone grain up close, sized in real meters, so a small texture can cover a long course. Set roughness below 0.6 or metalness above 0.1 to leave a material smooth.

keel has one light and no live shadows. Bake scenery shadows into the color texture. The light comes from `(0.22, 0.96, 0.16)` with Y up unless the scene says otherwise.

### Check the ride rules

Run `cargo test --workspace` with Node.js 18 or newer on your path. To run just the [parity tests](../crates/keel-core/tests/rattle_parity.rs), use `cargo test -p keel-core --test rattle_parity`. The long test compares 21 fields per reply across 100,000 commands against the [JavaScript reference](../rattle-brain/reference.mjs).

The sample models and screenshots were created for keel and share the repository’s [MIT](../LICENSE-MIT) or [Apache 2.0](../LICENSE-APACHE) license.
