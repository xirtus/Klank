//! Eight Klank engines side by side: slot mix, choke groups and one bus limiter. The WASM build,
//! the command line and the solo player all play through this.

use crate::instrument::PmsInstrument;
use crate::klank::{soft_ceiling, Klank, KlankPreset};

pub const SLOTS: usize = 8;
const BLOCK: usize = 128;

pub struct Slot {
    pub engine: Option<Klank>,
    pub preset_idx: usize,
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    /// Hits silence the other slots with the same number (0 = none), like a closing hi-hat.
    pub choke_group: u8,
}

impl Slot {
    const fn new(preset_idx: usize) -> Self {
        Self { engine: None, preset_idx, gain: 1.0, pan: 0.0, mute: false, choke_group: 0 }
    }
}

pub struct Kit {
    pub sample_rate: f64,
    pub active_slot: usize,
    /// Play all slots; otherwise only the active one.
    pub kit_mode: bool,
    pub slots: [Slot; SLOTS],
    /// Bus limiter gain.
    limit: f32,
}

impl Kit {
    pub const fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate,
            active_slot: 0,
            kit_mode: false,
            slots: [
                Slot::new(29), // Natural Snare
                Slot::new(24), // Studio Kick
                Slot::new(30), // Natural Hi-Hat
                Slot::new(32), // Natural Crash
                Slot::new(5),  // Studio Conga
                Slot::new(4),  // High Bongo
                Slot::new(14), // Cathedral Bell
                Slot::new(23), // Kettle Timpani
            ],
            limit: 1.0,
        }
    }

    /// The slot's engine, created on first use.
    pub fn engine(&mut self, slot: usize) -> Option<&mut Klank> {
        let fs = self.sample_rate;
        let st = self.slots.get_mut(slot)?;
        Some(st.engine.get_or_insert_with(|| {
            let preset = KlankPreset::ALL.get(st.preset_idx).copied().unwrap_or(KlankPreset::MapleSnare);
            let seed = 0x4B4C_4E4B_u64.wrapping_add((slot as u64).wrapping_mul(0x9E37_79B9));
            Klank::new(preset, fs, seed)
        }))
    }

    pub fn load_preset(&mut self, slot: usize, preset_idx: usize) {
        if let Some(st) = self.slots.get_mut(slot) {
            st.preset_idx = preset_idx.min(KlankPreset::ALL.len() - 1);
            let idx = st.preset_idx;
            if let Some(eng) = self.engine(slot) {
                eng.set_preset_index(idx);
            }
        }
    }

    pub fn note_on(&mut self, slot: usize, note: u8, vel: u8, strike_pos: Option<f64>) {
        self.surface_on(slot, note, vel, strike_pos, [0.5, 0.5, 0.0]);
    }

    /// A hit that also says how bright and how long the contact is, and how far the skin is
    /// stretched in semitones.
    pub fn surface_on(&mut self, slot: usize, note: u8, vel: u8, strike_pos: Option<f64>, contact: [f64; 3]) {
        let Some(group) = self.slots.get(slot).map(|s| s.choke_group) else { return };
        if vel > 0 && group > 0 {
            for (j, other) in self.slots.iter_mut().enumerate() {
                if j != slot && other.choke_group == group {
                    if let Some(eng) = other.engine.as_mut() {
                        eng.choke();
                    }
                }
            }
        }
        if let Some(eng) = self.engine(slot) {
            let [color, length, stretch] = contact;
            eng.trigger_surface(note, vel, strike_pos, color, length, stretch);
        }
    }

    pub fn panic(&mut self) {
        for eng in self.slots.iter_mut().filter_map(|s| s.engine.as_mut()) {
            eng.panic();
        }
        self.limit = 1.0;
    }

    pub fn render(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        for (l, r) in out_l.chunks_mut(BLOCK).zip(out_r.chunks_mut(BLOCK)) {
            self.render_block(l, r);
        }
    }

    fn render_block(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        if !self.kit_mode {
            if let Some(eng) = self.engine(self.active_slot) {
                eng.render_stereo(out_l, out_r);
            }
            return;
        }
        out_l.fill(0.0);
        out_r.fill(0.0);
        let (mut tmp_l, mut tmp_r) = ([0.0_f32; BLOCK], [0.0_f32; BLOCK]);
        for st in &mut self.slots {
            let Some(eng) = st.engine.as_mut() else { continue };
            // A muted slot keeps running, so unmuting never plays a stale tail.
            eng.render_stereo(&mut tmp_l[..n], &mut tmp_r[..n]);
            if st.mute || st.gain <= 1e-5 {
                continue;
            }
            let ang = (st.pan * 0.5 + 0.5) * core::f32::consts::FRAC_PI_2;
            let gl = st.gain * ang.cos() * core::f32::consts::SQRT_2;
            let gr = st.gain * ang.sin() * core::f32::consts::SQRT_2;
            for i in 0..n {
                out_l[i] += tmp_l[i] * gl;
                out_r[i] += tmp_r[i] * gr;
            }
        }
        // Fast down, 90 ms up: eight drums landing together dip instead of distorting.
        let up = 1.0 - (-1.0 / (0.09 * self.sample_rate as f32)).exp();
        let down = 1.0 - (-1.0 / (0.0004 * self.sample_rate as f32)).exp();
        for (l, r) in out_l.iter_mut().zip(out_r.iter_mut()) {
            let want = (0.8 / l.abs().max(r.abs()).max(1e-6)).min(1.0);
            self.limit += (want - self.limit) * if want < self.limit { down } else { up };
            *l = soft_ceiling((*l * self.limit) as f64) as f32;
            *r = soft_ceiling((*r * self.limit) as f64) as f32;
        }
    }
}
