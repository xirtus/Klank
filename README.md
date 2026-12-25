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
- **Full Expression & Control:** 115 canonical normalized controls, 7 macro shapers (`M1–M7`) with curve/LFO modulation, MPE per-note pitch/pressure/slide, 5-domain deterministic `Wear`, and 12 acoustic stage rooms.
- **Natural kit (5 presets):** *Natural Snare, Natural Hi-Hat, Natural Open Hat, Natural Crash, Natural Ride.* A drum body of up to a thousand separately placed stereo modes plus dense delay-network shimmer, whose energy climbs from the low modes to the high ones after the hit. Each cymbal has its own measured fingerprint (which tones it favours, how each band sits between left and right, its low hum), and its tones keep trading energy while they ring. Fitted to public-domain (CC0) recordings of a real drum kit. Turn up *Impulse Level* or *Noise Level* to blend in the Matrix sound underneath; the web kit has a NATURAL / MATRIX switch.
- **Matrix kit (29 Calibrated Factory Presets):** *Maple Snare, Wire Brush Snare, Sub Kick 808, Concert Bass Drum, High Bongo, Studio Conga, Dayan/Mid/Bayan Tabla, Goblet Darbuka, Odaiko Taiko, Tight Hi-Hat, Bronze Crash, Mallet Ride, Cathedral Bell, Iron Cowbell, Double Agogo, Studio Clap, Bead Cabasa, Temple Block, Resonant Can, Pluck Synth Bass, Modal Synth Lead, Kettle Timpani, Studio Kick, Studio Tom, Open Hi-Hat, Side Stick, Stick Ride.* All sit within about 1 dB of each other in loudness except the two shortest, Bead Cabasa and Side Stick, which are held back by their peaks.
- **Nothing rings forever:** a ring limit (0.05 to 12 s) fades every voice whatever the settings, each room loses 60 dB in its own decay time, and Auto Level keeps a sound at its volume while you turn its knobs.
- **Real cymbals are crowds:** a bank of 112 plate modes gives hats, crash and rides their shimmer instead of a few whistling tones.
- **Eight drum solos:** scores for an eight-drum kit that move the settings while they play. A snare turns to bronze mid-roll, a click roll speeds up until it is a melody, one strike becomes a whole piece.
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
cargo run --release -- solos                       # list the drum solos
cargo run --release -- solo "Shapeshifter" solo.wav # or a number, or all
cargo run --release --example audit                 # loudness, decay and tone of every sound
```

### Rebuild `docs/klank.wasm`
```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown --lib
cp target/wasm32-unknown-unknown/release/klank.wasm docs/klank.wasm
node tests/studio.mjs   # the page plays exactly what the engine is tuned to
```

## License

Dual-licensed under **MIT** or **Apache-2.0**.
