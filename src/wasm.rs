//! Zero-dependency C-ABI WebAssembly real-time bridge for Klank's 8-slot
//! AudioWorklet (`klank-worklet.js`) and offline WAV/SFZ renderer.

use core::cell::UnsafeCell;

use crate::instrument::PmsInstrument;
use crate::klank::{Klank, KlankPreset};
use crate::wear::Wear;

const MAX_BLOCK: usize = 128;
const KLANK_SLOTS: usize = 8;
const KLANK_MAX_EXCITER_SAMPLES: usize = 48_000;
const KLANK_TELEMETRY_LEN: usize = 40; // 8 mode energies + 8 * 4 strike telemetry floats

struct WasmCell<T>(UnsafeCell<T>);

// SAFETY: `wasm32-unknown-unknown` without atomics is strictly single-threaded
// inside each `AudioWorkletGlobalScope` or offline WebAssembly instance.
unsafe impl<T> Sync for WasmCell<T> {}

impl<T> WasmCell<T> {
    const fn new(val: T) -> Self {
        Self(UnsafeCell::new(val))
    }

    #[inline]
    #[allow(clippy::mut_from_ref)]
    unsafe fn get_mut(&self) -> &mut T {
        &mut *self.0.get()
    }

    #[inline]
    fn as_ptr(&self) -> *const T {
        self.0.get()
    }
}

struct KlankSlotState {
    engine: Option<Klank>,
    preset_idx: usize,
    gain: f32,
    pan: f32,
    mute: bool,
    choke_group: u8,
}

impl KlankSlotState {
    const fn new(preset_idx: usize) -> Self {
        Self {
            engine: None,
            preset_idx,
            gain: 1.0,
            pan: 0.0,
            mute: false,
            choke_group: 0,
        }
    }
}

struct KlankKitState {
    sample_rate: f64,
    active_slot: usize,
    kit_mode: bool,
    slots: [KlankSlotState; KLANK_SLOTS],
}

impl KlankKitState {
    const fn new() -> Self {
        Self {
            sample_rate: 48_000.0,
            active_slot: 0,
            kit_mode: false,
            slots: [
                KlankSlotState::new(0),  // Maple Snare
                KlankSlotState::new(2),  // Sub Kick 808
                KlankSlotState::new(11), // Tight Hi-Hat
                KlankSlotState::new(12), // Bronze Crash
                KlankSlotState::new(5),  // Studio Conga
                KlankSlotState::new(4),  // High Bongo
                KlankSlotState::new(14), // Cathedral Bell
                KlankSlotState::new(23), // Kettle Timpani
            ],
        }
    }

    fn ensure_slot(&mut self, slot: usize) -> Option<&mut Klank> {
        if slot >= KLANK_SLOTS {
            return None;
        }
        let fs = self.sample_rate;
        let st = &mut self.slots[slot];
        if st.engine.is_none() {
            let preset = KlankPreset::ALL
                .get(st.preset_idx)
                .copied()
                .unwrap_or(KlankPreset::MapleSnare);
            let seed = 0x4B4C_4E4B_u64.wrapping_add((slot as u64).wrapping_mul(0x9E37_79B9));
            st.engine = Some(Klank::new(preset, fs, seed));
        }
        st.engine.as_mut()
    }
}

static OUT_L: WasmCell<[f32; MAX_BLOCK]> = WasmCell::new([0.0; MAX_BLOCK]);
static OUT_R: WasmCell<[f32; MAX_BLOCK]> = WasmCell::new([0.0; MAX_BLOCK]);
static KLANK_KIT: WasmCell<KlankKitState> = WasmCell::new(KlankKitState::new());
static KLANK_TMP_L: WasmCell<[f32; MAX_BLOCK]> = WasmCell::new([0.0; MAX_BLOCK]);
static KLANK_TMP_R: WasmCell<[f32; MAX_BLOCK]> = WasmCell::new([0.0; MAX_BLOCK]);
static KLANK_TELEMETRY: WasmCell<[f32; KLANK_TELEMETRY_LEN]> =
    WasmCell::new([0.0; KLANK_TELEMETRY_LEN]);
static KLANK_EXCITER_STAGING: WasmCell<Vec<f32>> = WasmCell::new(Vec::new());

/// Initialize the 8-slot Klank engine at `sample_rate` Hz (allocates Slot 0 lazily; Slots 1..7 on demand).
#[no_mangle]
pub extern "C" fn klank_init(sample_rate: f64) {
    let fs = if sample_rate.is_finite() && sample_rate >= 8_000.0 && sample_rate <= 384_000.0 {
        sample_rate
    } else {
        48_000.0
    };
    unsafe {
        let kit = KLANK_KIT.get_mut();
        *kit = KlankKitState::new();
        kit.sample_rate = fs;
        kit.ensure_slot(0);
        OUT_L.get_mut().fill(0.0);
        OUT_R.get_mut().fill(0.0);
        KLANK_TMP_L.get_mut().fill(0.0);
        KLANK_TMP_R.get_mut().fill(0.0);
        KLANK_TELEMETRY.get_mut().fill(0.0);
    }
}

#[no_mangle]
pub extern "C" fn klank_set_active_slot(slot: u32) {
    let idx = (slot as usize).min(KLANK_SLOTS - 1);
    unsafe {
        let kit = KLANK_KIT.get_mut();
        kit.active_slot = idx;
        kit.ensure_slot(idx);
    }
}

#[no_mangle]
pub extern "C" fn klank_load_preset(slot: u32, preset_idx: u32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    let p_idx = (preset_idx as usize).min(KlankPreset::ALL.len() - 1);
    unsafe {
        let kit = KLANK_KIT.get_mut();
        kit.slots[idx].preset_idx = p_idx;
        if let Some(eng) = kit.ensure_slot(idx) {
            eng.set_preset_index(p_idx);
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_note_on(slot: u32, note: u8, vel: u8, strike_pos: f32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    let n = note & 127;
    let v = vel & 127;
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if v > 0 {
            let cg = kit.slots[idx].choke_group;
            if cg > 0 {
                for j in 0..KLANK_SLOTS {
                    if j != idx && kit.slots[j].choke_group == cg {
                        if let Some(other) = kit.slots[j].engine.as_mut() {
                            other.choke();
                        }
                    }
                }
            }
        }
        if let Some(eng) = kit.ensure_slot(idx) {
            let pos = if strike_pos.is_finite() && strike_pos >= 0.0 {
                Some((strike_pos as f64).clamp(0.0, 1.0))
            } else {
                None
            };
            eng.trigger_note_at(n, v, pos);
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_note_off(slot: u32, note: u8) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.slots[idx].engine.as_mut() {
            eng.note_off(note & 127);
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_choke(slot: u32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.slots[idx].engine.as_mut() {
            eng.choke();
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_set_control(slot: u32, ctrl_idx: u32, norm: f32) -> i32 {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS || !norm.is_finite() {
        return 0;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.ensure_slot(idx) {
            if eng.set_control_by_index(ctrl_idx as usize, norm as f64) {
                if ctrl_idx == 39 {
                    kit.slots[idx].preset_idx = eng.preset_index();
                }
                return 1;
            }
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn klank_get_control(slot: u32, ctrl_idx: u32) -> f32 {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return -1.0;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.ensure_slot(idx) {
            if let Some(v) = eng.get_control_by_index(ctrl_idx as usize) {
                return v as f32;
            }
        }
    }
    -1.0
}

#[no_mangle]
pub extern "C" fn klank_control_count() -> u32 {
    Klank::control_count() as u32
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn klank_set_macro_curve(
    slot: u32,
    macro_idx: u32,
    shape: f32,
    sym: f32,
    in_min: f32,
    in_max: f32,
    out_min: f32,
    out_max: f32,
    invert: u32,
    lfo_on: u32,
    lfo_rate: f32,
    lfo_depth: f32,
) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.ensure_slot(idx) {
            eng.set_macro_shaper(
                macro_idx as usize,
                shape as f64,
                sym as f64,
                in_min as f64,
                in_max as f64,
                out_min as f64,
                out_max as f64,
                invert != 0,
                lfo_on != 0,
                lfo_rate as f64,
                lfo_depth as f64,
            );
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_set_wear(slot: u32, amount: f32, seed: u32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS || !amount.is_finite() {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.ensure_slot(idx) {
            let a = (amount as f64).clamp(0.0, 1.0);
            let s = if seed == 0 { 42 } else { seed as u64 };
            eng.set_wear(Wear::new(a, s));
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_pitch_bend(slot: u32, val14: u16) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.ensure_slot(idx) {
            eng.pitch_bend(val14.min(16383));
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_poly_pressure(slot: u32, note: u8, v: f32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS || !v.is_finite() {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.slots[idx].engine.as_mut() {
            eng.poly_pressure(note & 127, (v as f64).clamp(0.0, 1.0));
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_note_timbre(slot: u32, note: u8, v: f32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS || !v.is_finite() {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.slots[idx].engine.as_mut() {
            eng.note_timbre(note & 127, (v as f64).clamp(0.0, 1.0));
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_set_slot_mix(slot: u32, gain: f32, pan: f32, mute: u32, choke_group: u32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        let st = &mut kit.slots[idx];
        st.gain = if gain.is_finite() { gain.clamp(0.0, 2.0) } else { 1.0 };
        st.pan = if pan.is_finite() { pan.clamp(-1.0, 1.0) } else { 0.0 };
        st.mute = mute != 0;
        st.choke_group = (choke_group as u8).min(8);
    }
}

#[no_mangle]
pub extern "C" fn klank_set_kit_mode(enabled: u32) {
    unsafe {
        let kit = KLANK_KIT.get_mut();
        kit.kit_mode = enabled != 0;
        if kit.kit_mode {
            let active = kit.active_slot;
            kit.ensure_slot(active);
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_load_exciter_begin(slot: u32, len: u32, _gain: f32) -> *mut f32 {
    if (slot as usize) >= KLANK_SLOTS || len == 0 {
        return core::ptr::null_mut();
    }
    let count = (len as usize).min(KLANK_MAX_EXCITER_SAMPLES);
    unsafe {
        let buf = KLANK_EXCITER_STAGING.get_mut();
        buf.clear();
        buf.resize(count, 0.0);
        buf.as_mut_ptr()
    }
}

#[no_mangle]
pub extern "C" fn klank_load_exciter_commit(slot: u32, len: u32, gain: f32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    let g = if gain.is_finite() { (gain as f64).clamp(0.0, 2.0) } else { 0.75 };
    unsafe {
        let buf = KLANK_EXCITER_STAGING.get_mut();
        let count = (len as usize).min(buf.len()).min(KLANK_MAX_EXCITER_SAMPLES);
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.ensure_slot(idx) {
            if count > 0 {
                eng.load_external_exciter(&buf[..count], g);
            } else {
                eng.clear_external_exciter();
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_clear_exciter(slot: u32) {
    let idx = slot as usize;
    if idx >= KLANK_SLOTS {
        return;
    }
    unsafe {
        let kit = KLANK_KIT.get_mut();
        if let Some(eng) = kit.slots[idx].engine.as_mut() {
            eng.clear_external_exciter();
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_panic() {
    unsafe {
        let kit = KLANK_KIT.get_mut();
        for st in &mut kit.slots {
            if let Some(eng) = st.engine.as_mut() {
                eng.panic();
            }
        }
        KLANK_TELEMETRY.get_mut().fill(0.0);
    }
}

#[no_mangle]
pub extern "C" fn klank_render(n: usize) {
    let len = n.min(MAX_BLOCK);
    if len == 0 {
        return;
    }
    unsafe {
        let out_l = &mut OUT_L.get_mut()[..len];
        let out_r = &mut OUT_R.get_mut()[..len];
        let kit = KLANK_KIT.get_mut();
        let active = kit.active_slot.min(KLANK_SLOTS - 1);

        if !kit.kit_mode {
            if let Some(eng) = kit.ensure_slot(active) {
                eng.render_stereo(out_l, out_r);
            } else {
                out_l.fill(0.0);
                out_r.fill(0.0);
            }
        } else {
            out_l.fill(0.0);
            out_r.fill(0.0);
            let tmp_l = &mut KLANK_TMP_L.get_mut()[..len];
            let tmp_r = &mut KLANK_TMP_R.get_mut()[..len];
            for st in &mut kit.slots {
                if st.mute || st.gain <= 1e-5 {
                    continue;
                }
                if let Some(eng) = st.engine.as_mut() {
                    eng.render_stereo(tmp_l, tmp_r);
                    let ang = (st.pan * 0.5 + 0.5) * core::f32::consts::FRAC_PI_2;
                    let gl = st.gain * ang.cos() * 1.4142135;
                    let gr = st.gain * ang.sin() * 1.4142135;
                    for i in 0..len {
                        out_l[i] += tmp_l[i] * gl;
                        out_r[i] += tmp_r[i] * gr;
                    }
                }
            }
            for i in 0..len {
                out_l[i] = out_l[i].clamp(-0.995, 0.995);
                out_r[i] = out_r[i].clamp(-0.995, 0.995);
            }
        }

        let tel = KLANK_TELEMETRY.get_mut();
        if let Some(eng) = kit.slots[active].engine.as_ref() {
            let modes = eng.mode_energies();
            tel[0..8].copy_from_slice(&modes);
            let strikes = eng.voice_strikes();
            for (k, s) in strikes.iter().enumerate() {
                let base = 8 + k * 4;
                tel[base] = s.x;
                tel[base + 1] = s.y;
                tel[base + 2] = s.energy;
                tel[base + 3] = s.phase;
            }
        } else {
            tel.fill(0.0);
        }
    }
}

#[no_mangle]
pub extern "C" fn klank_telemetry_ptr() -> *const f32 {
    KLANK_TELEMETRY.as_ptr() as *const f32
}

#[no_mangle]
pub extern "C" fn klank_out_l_ptr() -> *const f32 {
    OUT_L.as_ptr() as *const f32
}

#[no_mangle]
pub extern "C" fn klank_out_r_ptr() -> *const f32 {
    OUT_R.as_ptr() as *const f32
}

// Compatibility aliases shared with PMS Studio's multi-instrument WASM host.
#[no_mangle]
pub extern "C" fn pms_out_l_ptr() -> *const f32 {
    OUT_L.as_ptr() as *const f32
}

#[no_mangle]
pub extern "C" fn pms_out_r_ptr() -> *const f32 {
    OUT_R.as_ptr() as *const f32
}
