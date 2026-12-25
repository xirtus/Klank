//! Zero-dependency C-ABI WebAssembly real-time bridge for Klank's 8-slot
//! AudioWorklet (`klank-worklet.js`) and offline WAV/SFZ renderer.

use core::cell::UnsafeCell;

use crate::instrument::PmsInstrument;
use crate::kit::{Kit, SLOTS as KLANK_SLOTS};
use crate::klank::Klank;
use crate::solo::{solos, SoloPlayer};
use crate::wear::Wear;

const MAX_BLOCK: usize = 128;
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

static OUT_L: WasmCell<[f32; MAX_BLOCK]> = WasmCell::new([0.0; MAX_BLOCK]);
static OUT_R: WasmCell<[f32; MAX_BLOCK]> = WasmCell::new([0.0; MAX_BLOCK]);
static KLANK_KIT: WasmCell<Kit> = WasmCell::new(Kit::new(48_000.0));
static KLANK_SOLO: WasmCell<Option<SoloPlayer>> = WasmCell::new(None);
static KLANK_SCORE: WasmCell<String> = WasmCell::new(String::new());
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
        *kit = Kit::new(fs);
        kit.engine(0);
        OUT_L.get_mut().fill(0.0);
        OUT_R.get_mut().fill(0.0);
        KLANK_TELEMETRY.get_mut().fill(0.0);
    }
}

#[no_mangle]
pub extern "C" fn klank_set_active_slot(slot: u32) {
    let idx = (slot as usize).min(KLANK_SLOTS - 1);
    unsafe {
        let kit = KLANK_KIT.get_mut();
        kit.active_slot = idx;
        kit.engine(idx);
    }
}

#[no_mangle]
pub extern "C" fn klank_load_preset(slot: u32, preset_idx: u32) {
    unsafe { KLANK_KIT.get_mut() }.load_preset(slot as usize, preset_idx as usize);
}

#[no_mangle]
pub extern "C" fn klank_note_on(slot: u32, note: u8, vel: u8, strike_pos: f32) {
    klank_surface_on(slot, note, vel, strike_pos, 0.5, 0.5, 0.0);
}

/// A hit with contact brightness and length (0 to 1, 0.5 = the sound's own) and skin stretch in semitones.
#[no_mangle]
pub extern "C" fn klank_surface_on(slot: u32, note: u8, vel: u8, strike_pos: f32, color: f32, length: f32, stretch: f32) {
    let pos = (strike_pos.is_finite() && strike_pos >= 0.0).then(|| (strike_pos as f64).min(1.0));
    unsafe { KLANK_KIT.get_mut() }.surface_on(
        slot as usize,
        note & 127,
        vel & 127,
        pos,
        [color.into(), length.into(), stretch.into()],
    );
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
        if let Some(eng) = kit.engine(idx) {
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
        if let Some(eng) = kit.engine(idx) {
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
        if let Some(eng) = kit.engine(idx) {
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
        if let Some(eng) = kit.engine(idx) {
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
        if let Some(eng) = kit.engine(idx) {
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
            kit.engine(active);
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
        if let Some(eng) = kit.engine(idx) {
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
        KLANK_SOLO.get_mut().take();
        KLANK_KIT.get_mut().panic();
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
        match KLANK_SOLO.get_mut() {
            Some(player) => player.render(kit, out_l, out_r),
            None => kit.render(out_l, out_r),
        }
        let active = kit.active_slot.min(KLANK_SLOTS - 1);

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

#[no_mangle]
pub extern "C" fn klank_solo_count() -> u32 {
    solos().len() as u32
}

/// Write solo `idx` as JSON (names, kit, hits, setting moves, captions) and return its length;
/// read it from [`klank_solo_json_ptr`].
#[no_mangle]
pub extern "C" fn klank_solo_json(idx: u32) -> u32 {
    let Some((_, _, make)) = solos().get(idx as usize) else { return 0 };
    let text = unsafe { KLANK_SCORE.get_mut() };
    *text = make().json();
    text.len() as u32
}

#[no_mangle]
pub extern "C" fn klank_solo_json_ptr() -> *const u8 {
    unsafe { KLANK_SCORE.get_mut() }.as_ptr()
}

/// Load the solo's kit into the eight slots and play it from the next block on.
#[no_mangle]
pub extern "C" fn klank_solo_start(idx: u32) {
    let Some((_, _, make)) = solos().get(idx as usize) else { return };
    unsafe {
        let kit = KLANK_KIT.get_mut();
        *KLANK_SOLO.get_mut() = Some(SoloPlayer::start(make(), kit));
    }
}

/// Stop the solo; what is ringing rings out. The kit stays loaded.
#[no_mangle]
pub extern "C" fn klank_solo_stop() {
    unsafe {
        KLANK_SOLO.get_mut().take();
    }
}

/// Seconds into the running solo, or -1.
#[no_mangle]
pub extern "C" fn klank_solo_position() -> f64 {
    unsafe { KLANK_SOLO.get_mut() }.as_ref().map_or(-1.0, |p| if p.done() { -1.0 } else { p.seconds() })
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
