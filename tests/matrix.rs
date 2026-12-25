//! The first 29 sounds are the "Matrix" kit. They are finished: this pins how they sound, so work on
//! the engine or on other kits can't change them by accident.
//! To print the table anew: PRINT=1 cargo test --release --test matrix -- --nocapture

use klank::{Klank, KlankPreset, PmsInstrument};

/// Level in dB of the hit's first 60 ms, of the next 440 ms, and of the brightest part (the
/// sample-to-sample difference) over both.
fn picture(preset: KlankPreset) -> [f64; 3] {
    let mut k = Klank::new(preset, 48_000.0, 42);
    k.params.random_velocity = 0.0;
    k.note_on(preset.default_note(), 100);
    let (mut l, mut r) = (vec![0.0_f32; 24_000], vec![0.0_f32; 24_000]);
    for (l, r) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
        k.render_stereo(l, r);
    }
    let db = |x: &mut dyn Iterator<Item = f32>| {
        let (sum, n) = x.fold((0.0, 0), |(s, n), v| (s + (v as f64).powi(2), n + 1));
        10.0 * (sum / n as f64 + 1e-20).log10()
    };
    let both = |a: usize, b: usize| l[a..b].iter().chain(r[a..b].iter()).copied().collect::<Vec<_>>();
    [
        db(&mut both(0, 2880).into_iter()),
        db(&mut both(2880, 24_000).into_iter()),
        db(&mut l.windows(2).chain(r.windows(2)).map(|w| w[1] - w[0])),
    ]
}

#[test]
fn matrix_kit_sounds_as_it_did() {
    let mut moved = Vec::new();
    for (i, &preset) in KlankPreset::ALL[..29].iter().enumerate() {
        let now = picture(preset);
        if std::env::var("PRINT").is_ok() {
            println!("    [{:.2}, {:.2}, {:.2}], // {}", now[0], now[1], now[2], preset.name());
        } else if now.iter().zip(PICTURES[i]).any(|(a, b)| (a - b).abs() > 0.2) {
            moved.push(format!("{}: {now:.2?}, was {:.2?}", preset.name(), PICTURES[i]));
        }
    }
    assert!(moved.is_empty(), "{moved:#?}");
}

#[rustfmt::skip]
const PICTURES: [[f64; 3]; 29] = [
    [-16.24, -29.18, -42.56], // Maple Snare
    [-17.33, -26.84, -36.12], // Wire Brush Snare
    [-15.41, -21.75, -51.97], // Sub Kick 808
    [-14.32, -18.84, -56.57], // Concert Bass Drum
    [-14.90, -32.48, -44.77], // High Bongo
    [-17.29, -35.04, -48.08], // Studio Conga
    [-16.07, -23.01, -44.79], // Dayan Tabla
    [-16.55, -29.70, -50.47], // Mid Tabla
    [-16.98, -25.16, -49.95], // Bayan Tabla
    [-17.44, -28.47, -51.67], // Goblet Darbuka
    [-15.33, -20.60, -50.46], // Odaiko Taiko
    [-20.47, -34.33, -26.95], // Tight Hi-Hat
    [-20.25, -24.72, -26.67], // Bronze Crash
    [-20.31, -25.42, -34.09], // Mallet Ride
    [-18.45, -23.18, -44.30], // Cathedral Bell
    [-16.63, -32.96, -48.05], // Iron Cowbell
    [-17.62, -30.96, -37.86], // Double Agogo
    [-19.11, -31.41, -36.38], // Studio Clap
    [-22.40, -36.76, -28.61], // Bead Cabasa
    [-17.19, -24.89, -40.57], // Temple Block
    [-17.47, -22.94, -45.36], // Resonant Can
    [-17.29, -22.83, -56.94], // Pluck Synth Bass
    [-16.27, -20.12, -45.16], // Modal Synth Lead
    [-15.67, -20.98, -50.73], // Kettle Timpani
    [-13.38, -28.66, -50.75], // Studio Kick
    [-16.19, -18.66, -51.38], // Studio Tom
    [-20.45, -26.33, -26.21], // Open Hi-Hat
    [-22.70, -45.68, -41.89], // Side Stick
    [-20.61, -24.34, -25.05], // Stick Ride
];
