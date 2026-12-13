# KLANK

**Zero-dependency physical modeling percussion synthesizer in pure Rust, WebAssembly (`AudioWorklet`), and HTML5 Canvas.**

Klank synthesizes drums, cymbals, bells, mallets, hand percussion, and modal synths from first-principles acoustics—no samples required (with optional hybrid transient exciter injection).

## Highlights

- **Pure-Rust Real-Time DSP (`src/klank.rs`):** Zero external crates, zero heap allocation inside `render_stereo()`, sample-rate invariant across 48 kHz and 96 kHz.
- **Dual-Path Exciter:** FM multi-tap impulse + granular filtered noise with `-20..+20 ms` time-alignment delay + optional hybrid external transient sample loader.
- **Modal + Waveguide Hybrid Resonator:**
  - 4 primary ZDF/TPT resonant modal filters + 4 geometry-driven sympathetic overtone modes (`CircularMembrane`, `KettleMembrane`, `ChladniPlate`, `FreeBar`, `HollowShell`)
  - von Kármán energy-driven membrane tension pitch stiffening & per-voice Bessel radial strike weighting (`J_0..J_3`)
  - Continuous energy-accumulating waveguide with 2D Givens-rotation scattering matrices, 4-stage Schroeder allpass diffuser, parallel combs, nonlinear snare-wire sub-model, and ~25 ms smooth hand choke
- **Full Expression & Control:** 112 canonical normalized controls, 7 macro shapers (`M1–M7`) with curve/LFO modulation, MPE per-note pitch/pressure/slide, 5-domain deterministic `Wear`, and 12 acoustic stage rooms.
- **24 Calibrated Factory Presets:** *Maple Snare, Wire Brush Snare, Sub Kick 808, Concert Bass Drum, High Bongo, Studio Conga, Dayan/Mid/Bayan Tabla, Goblet Darbuka, Odaiko Taiko, Tight Hi-Hat, Bronze Crash, Mallet Ride, Cathedral Bell, Iron Cowbell, Double Agogo, Studio Clap, Bead Cabasa, Temple Block, Resonant Can, Pluck Synth Bass, Modal Synth Lead, Kettle Timpani.*
- **Browser Studio (`docs/`):** Real-time Rust/WASM `AudioWorklet` (`klank.wasm`), 8-Pad Kit Mode with choke groups, 3D standing-wave membrane pad driven by live Rust telemetry, live FFT spectrum + transient alignment scope, A↔B Morph, constrained Mutate with section locks, Undo/Redo, lookahead 16-step multi-lane sequencer, and one-click **WAV**, **multi-velocity SFZ (`.zip`)**, and **MIDI (`.mid`)** export.

## Quick Start

### Run the Web Studio locally
```bash
python3 -m http.server 8080 --directory docs
# Open http://localhost:8080
```

### Build & test the Rust engine + CLI
```bash
cargo test
cargo run -- list
cargo run -- render "Maple Snare" snare.wav --vel 112
cargo run -- render "Bronze Crash" crash_roll.wav --roll --dur 3.2
```

### Rebuild `docs/klank.wasm`
```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown --lib
cp target/wasm32-unknown-unknown/release/klank.wasm docs/klank.wasm
```

## License

Dual-licensed under **MIT** or **Apache-2.0**.
