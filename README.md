![keel — Pedal a bike. Pilot a submarine.](docs/images/keel.png)

**keel is an open-source Rust engine for bike-powered 3D games.** In the included **Lumen Run** demo, the faster you pedal, the faster your submarine dives. Try it on a computer or connect a Bluetooth cadence sensor to an Android kiosk.

| [![Glowing gates on the underwater course](docs/images/ride.png)](#try-the-ride) | [![Lumen Run title screen in Arabic](docs/images/theme.png)](docs/guide.md#make-it-yours) | [![Finish screen with ride time and rank](docs/images/results.png)](docs/guide.md#run-a-kiosk) |
| :--- | :--- | :--- |
| **[Try the ride](#try-the-ride)**<br>Start with simulated pedals. No bike needed. | **[Make it yours](docs/guide.md#make-it-yours)**<br>Change the words, water colors and 3D models. | **[Run a kiosk](docs/guide.md#run-a-kiosk)**<br>Pair a bike, save times and export results offline. |

## Try the ride

Install [Rust and Cargo](https://rustup.rs/). On GitHub, choose **Code → Download ZIP**, unzip it and open a terminal in the folder containing `Cargo.toml`. Run this command.

```sh
cargo run -p demo-rider -- --autopedal 90 --models examples/lumen --skin examples/lumen/skin.json
```

The countdown starts automatically. You’ll dive through glowing gates at a simulated **90 RPM**. Press **Enter** to boost, **L** to switch between English and Arabic, or **Esc** to quit.

Want to set the pace? Remove `--autopedal 90` and tap **Space** to pedal.

[Explore the sample](examples/lumen/) · [Build for Android](android/keel-android/README.md) · [How the engine works](docs/guide.md#inside-the-engine)

Licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your choice.
