//! **Klank** — Zero-dependency pure-Rust modal & waveguide percussion synthesizer.
//!
//! Real-time safe (zero heap allocation in [`Klank::render_stereo`]), featuring:
//! - Dual-path Exciter (FM multi-tap impulse + granular filtered noise + time-alignment delay + hybrid external transient injection)
//! - 4-band ZDF/TPT Modal Filters + 4 sympathetic geometry overtone modes (`CircularMembrane`, `KettleMembrane`, `ChladniPlate`, `FreeBar`, `HollowShell`)
//! - von Kármán energy-driven membrane tension pitch stiffening & per-voice Bessel radial strike weighting
//! - Continuous energy-accumulating Waveguide Resonator with 2D Givens-rotation scattering matrices, 4-stage Schroeder allpass diffuser, parallel combs, nonlinear snare-wire sub-model, and hand choke
//! - 12 acoustic stage rooms, 115 canonical normalized controls, 5-domain deterministic [`Wear`], full MPE expression, and 34 calibrated factory presets: five natural drums (`natural.rs`) and the 29 of the Matrix kit.

mod drum_body;
pub mod dsp;
pub mod instrument;
pub mod kit;
pub mod klank;
mod natural;
mod tuned;
pub mod drum_room;
pub mod solo;
pub mod wear;

#[cfg(target_arch = "wasm32")]
pub mod wasm;

pub use instrument::{ControlGroup, ControlSpec, PmsInstrument};
pub use klank::{
    preset_by_name, AbsorptionSet, ImpulseMode, Klank, KlankParams, KlankPreset, LegatoMode,
    MacroRoute, MacroShaper, MacroTarget, ModalBandParams, ModalGeometry, MufflerMode, MultiBypass,
    ReleaseMode, ReverbMod, RoomSize, SourceDelayMode, VoiceStrikeTelemetry, HIT_LUFS, KLANK_CONTROLS,
};
pub use wear::{Wear, WearDomain};
