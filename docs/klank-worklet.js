/**
 * Klank Real-Time Rust/WASM AudioWorkletProcessor.
 *
 * Zero-dependency audio-thread bridge for `klank.wasm` (`klank_*` exports).
 * Drives multi-slot / kit-mode physical percussion synthesis in 128-sample
 * stereo blocks with sample-accurate event scheduling (`delayFrames`),
 * custom exciter sample upload, macro curves, wear, MPE expression, and
 * periodic modal/strike telemetry streaming back to the main thread. Plays the
 * engine's own drum solos (`soloStart` / `soloStop`), reporting the position.
 *
 * Registration name: 'klank-processor'
 */

const MAX_BLOCK = 128;
const TELEMETRY_FLOATS = 40; // [0..8] mode energies, [8..40] 8 x { x, y, energy, phase }
const TELEMETRY_INTERVAL_BLOCKS = 16; // ~42.7 ms at 48 kHz / 128-sample quantum
const MAX_QUEUED_EVENTS = 512;

class KlankProcessor extends AudioWorkletProcessor {
  constructor(options) {
    super();
    this._exports = null;
    this._ready = false;
    this._memBuf = null;
    this._ptrL = 0;
    this._ptrR = 0;
    this._ptrTel = 0;
    this._outL = null;
    this._outR = null;
    this._tel = null;
    this._activeSlot = 0;
    this._pending = [];
    this._eventQueue = [];
    this._blockCount = 0;
    this._soloOn = false;

    this.port.onmessage = (event) => {
      const msg = event.data;
      if (!msg || typeof msg !== 'object') return;
      if (msg.type === 'init') {
        this._initWasm(msg);
        return;
      }
      if (!this._ready) {
        this._pending.push(msg);
        return;
      }
      this._handleMessage(msg);
    };

    const opts = options && options.processorOptions;
    if (opts && (opts.wasmBytes || opts.wasmModule)) {
      this._initWasm(opts);
    }
  }

  async _initWasm(opts) {
    try {
      let instance;
      if (opts.wasmModule instanceof WebAssembly.Module) {
        instance = await WebAssembly.instantiate(opts.wasmModule, {});
      } else if (opts.wasmBytes) {
        const res = await WebAssembly.instantiate(opts.wasmBytes, {});
        instance = res.instance;
      } else {
        throw new Error('Missing wasmBytes or wasmModule');
      }

      const exp = instance.exports;
      if (
        typeof exp.klank_init !== 'function' ||
        typeof exp.klank_render !== 'function' ||
        typeof exp.klank_out_l_ptr !== 'function' ||
        typeof exp.klank_out_r_ptr !== 'function'
      ) {
        throw new Error('WASM binary does not export required klank_* / pms_out_* symbols');
      }

      this._exports = exp;
      exp.klank_init(sampleRate);

      this._ptrL = exp.klank_out_l_ptr() >>> 0;
      this._ptrR = exp.klank_out_r_ptr() >>> 0;
      this._ptrTel = typeof exp.klank_telemetry_ptr === 'function' ? (exp.klank_telemetry_ptr() >>> 0) : 0;
      this._memBuf = null;
      this._refreshViews();

      if (typeof opts.slot === 'number') {
        this._activeSlot = opts.slot >>> 0;
        if (typeof exp.klank_set_active_slot === 'function') {
          exp.klank_set_active_slot(this._activeSlot);
        }
      }
      if (typeof opts.kitMode === 'boolean' && typeof exp.klank_set_kit_mode === 'function') {
        exp.klank_set_kit_mode(opts.kitMode ? 1 : 0);
      }
      if (typeof opts.presetIndex === 'number' && typeof exp.klank_load_preset === 'function') {
        exp.klank_load_preset(this._activeSlot, opts.presetIndex >>> 0);
      }

      this._ready = true;
      for (let i = 0; i < this._pending.length; i++) {
        this._handleMessage(this._pending[i]);
      }
      this._pending.length = 0;

      const controlCount = typeof exp.klank_control_count === 'function' ? (exp.klank_control_count() >>> 0) : 0;
      this.port.postMessage({ type: 'ready', sampleRate, controlCount });
    } catch (err) {
      this.port.postMessage({
        type: 'error',
        message: err && err.message ? err.message : String(err),
      });
    }
  }

  _refreshViews() {
    const exp = this._exports;
    if (!exp || !exp.memory) return;
    const buf = exp.memory.buffer;
    if (this._memBuf !== buf) {
      this._memBuf = buf;
      this._outL = new Float32Array(buf, this._ptrL, MAX_BLOCK);
      this._outR = new Float32Array(buf, this._ptrR, MAX_BLOCK);
      this._tel = this._ptrTel ? new Float32Array(buf, this._ptrTel, TELEMETRY_FLOATS) : null;
    }
  }

  _slotOf(msg) {
    return (typeof msg.slot === 'number' ? msg.slot : this._activeSlot) >>> 0;
  }

  _enqueueEvent(ev) {
    if (this._eventQueue.length >= MAX_QUEUED_EVENTS) {
      this._eventQueue.shift();
    }
    this._eventQueue.push(ev);
  }

  _executeEvent(ev) {
    const exp = this._exports;
    if (!exp) return;
    if (ev.kind === 'noteOn') {
      if (typeof exp.klank_note_on === 'function') {
        exp.klank_note_on(ev.slot, ev.note, ev.vel, ev.strikePos);
      }
    } else if (ev.kind === 'noteOff') {
      if (typeof exp.klank_note_off === 'function') {
        exp.klank_note_off(ev.slot, ev.note);
      }
    } else if (ev.kind === 'choke') {
      if (typeof exp.klank_choke === 'function') {
        exp.klank_choke(ev.slot);
      }
    }
  }

  _postSnapshot(slot, presetIndex) {
    const exp = this._exports;
    if (!exp || typeof exp.klank_control_count !== 'function' || typeof exp.klank_get_control !== 'function') {
      return;
    }
    const count = exp.klank_control_count() >>> 0;
    const values = new Float32Array(count);
    for (let i = 0; i < count; i++) {
      values[i] = exp.klank_get_control(slot, i);
    }
    this.port.postMessage(
      { type: 'presetSnapshot', slot, presetIndex, values },
      [values.buffer]
    );
  }

  _handleMessage(msg) {
    const exp = this._exports;
    if (!exp) return;

    switch (msg.type) {
      case 'activeSlot': {
        this._activeSlot = (msg.slot >>> 0);
        if (typeof exp.klank_set_active_slot === 'function') {
          exp.klank_set_active_slot(this._activeSlot);
        }
        break;
      }

      case 'loadPreset': {
        const slot = this._slotOf(msg);
        const presetIdx = (msg.presetIndex !== undefined ? msg.presetIndex : msg.index) >>> 0;
        if (typeof exp.klank_load_preset === 'function') {
          exp.klank_load_preset(slot, presetIdx);
        }
        if (msg.requestSnapshot) {
          this._postSnapshot(slot, presetIdx);
        }
        break;
      }

      case 'getSnapshot': {
        const slot = this._slotOf(msg);
        const presetIdx = typeof msg.presetIndex === 'number' ? (msg.presetIndex >>> 0) : 0;
        this._postSnapshot(slot, presetIdx);
        break;
      }

      case 'noteOn': {
        const slot = this._slotOf(msg);
        const note = (msg.note | 0) & 127;
        const rawVel = msg.velocity !== undefined ? msg.velocity : (msg.vel !== undefined ? msg.vel : 100);
        const vel = Math.max(0, Math.min(127, rawVel | 0));
        const strikePos = (typeof msg.strikePos === 'number' && Number.isFinite(msg.strikePos))
          ? Math.fround(msg.strikePos)
          : -1.0;
        const delayFrames = (typeof msg.delayFrames === 'number' && msg.delayFrames > 0)
          ? Math.round(msg.delayFrames)
          : 0;

        if (delayFrames > 0) {
          this._enqueueEvent({ kind: 'noteOn', framesLeft: delayFrames, slot, note, vel, strikePos });
        } else if (typeof exp.klank_note_on === 'function') {
          exp.klank_note_on(slot, note, vel, strikePos);
        }
        break;
      }

      case 'noteOff': {
        const slot = this._slotOf(msg);
        const note = (msg.note | 0) & 127;
        const delayFrames = (typeof msg.delayFrames === 'number' && msg.delayFrames > 0)
          ? Math.round(msg.delayFrames)
          : 0;

        if (delayFrames > 0) {
          this._enqueueEvent({ kind: 'noteOff', framesLeft: delayFrames, slot, note });
        } else if (typeof exp.klank_note_off === 'function') {
          exp.klank_note_off(slot, note);
        }
        break;
      }

      case 'choke': {
        const slot = this._slotOf(msg);
        const delayFrames = (typeof msg.delayFrames === 'number' && msg.delayFrames > 0)
          ? Math.round(msg.delayFrames)
          : 0;
        if (delayFrames > 0) {
          this._enqueueEvent({ kind: 'choke', framesLeft: delayFrames, slot });
        } else if (typeof exp.klank_choke === 'function') {
          exp.klank_choke(slot);
        }
        break;
      }

      case 'setControl': {
        if (typeof exp.klank_set_control === 'function') {
          const slot = this._slotOf(msg);
          const idx = (msg.index >>> 0);
          const norm = Math.fround(Number.isFinite(msg.norm) ? msg.norm : 0);
          exp.klank_set_control(slot, idx, norm);
        }
        break;
      }

      case 'setControlsBatch': {
        if (typeof exp.klank_set_control === 'function' && Array.isArray(msg.pairs)) {
          const slot = this._slotOf(msg);
          for (let i = 0; i < msg.pairs.length; i++) {
            const pair = msg.pairs[i];
            if (!pair) continue;
            const idx = Array.isArray(pair) ? (pair[0] >>> 0) : (pair.index >>> 0);
            const raw = Array.isArray(pair) ? pair[1] : pair.norm;
            if (Number.isFinite(raw)) {
              exp.klank_set_control(slot, idx, Math.fround(raw));
            }
          }
        }
        break;
      }

      case 'setMacroCurve': {
        if (typeof exp.klank_set_macro_curve === 'function') {
          const slot = this._slotOf(msg);
          const macroIdx = (msg.macroIdx >>> 0);
          const shape = Math.fround(Number.isFinite(msg.shape) ? msg.shape : 0);
          const sym = Math.fround(Number.isFinite(msg.sym) ? msg.sym : 0.5);
          const inMin = Math.fround(Number.isFinite(msg.inMin) ? msg.inMin : 0);
          const inMax = Math.fround(Number.isFinite(msg.inMax) ? msg.inMax : 1);
          const outMin = Math.fround(Number.isFinite(msg.outMin) ? msg.outMin : 0);
          const outMax = Math.fround(Number.isFinite(msg.outMax) ? msg.outMax : 1);
          const invert = msg.invert ? 1 : 0;
          const lfoOn = msg.lfoOn ? 1 : 0;
          const lfoRate = Math.fround(Number.isFinite(msg.lfoRate) ? msg.lfoRate : 2.0);
          const lfoDepth = Math.fround(Number.isFinite(msg.lfoDepth) ? msg.lfoDepth : 0);
          exp.klank_set_macro_curve(
            slot, macroIdx, shape, sym, inMin, inMax, outMin, outMax,
            invert, lfoOn, lfoRate, lfoDepth
          );
        }
        break;
      }

      case 'setWear': {
        if (typeof exp.klank_set_wear === 'function') {
          const slot = this._slotOf(msg);
          const amount = Math.fround(Number.isFinite(msg.amount) ? msg.amount : 0);
          const seed = (msg.seed >>> 0);
          exp.klank_set_wear(slot, amount, seed);
        }
        break;
      }

      case 'pitchBend': {
        if (typeof exp.klank_pitch_bend === 'function') {
          const slot = this._slotOf(msg);
          const raw = msg.value !== undefined ? msg.value : (msg.val14 !== undefined ? msg.val14 : 8192);
          const clamped = Math.max(0, Math.min(16383, raw | 0));
          exp.klank_pitch_bend(slot, clamped);
        }
        break;
      }

      case 'polyPressure': {
        if (typeof exp.klank_poly_pressure === 'function') {
          const slot = this._slotOf(msg);
          const note = (msg.note | 0) & 127;
          const v = Math.fround(Number.isFinite(msg.value) ? msg.value : 0);
          exp.klank_poly_pressure(slot, note, v);
        }
        break;
      }

      case 'noteTimbre': {
        if (typeof exp.klank_note_timbre === 'function') {
          const slot = this._slotOf(msg);
          const note = (msg.note | 0) & 127;
          const v = Math.fround(Number.isFinite(msg.value) ? msg.value : 0.5);
          exp.klank_note_timbre(slot, note, v);
        }
        break;
      }

      case 'setSlotMix': {
        if (typeof exp.klank_set_slot_mix === 'function') {
          const slot = this._slotOf(msg);
          const gain = Math.fround(Number.isFinite(msg.gain) ? msg.gain : 1.0);
          const pan = Math.fround(Number.isFinite(msg.pan) ? msg.pan : 0.0);
          const mute = msg.mute ? 1 : 0;
          const chokeGroup = (msg.chokeGroup >>> 0);
          exp.klank_set_slot_mix(slot, gain, pan, mute, chokeGroup);
        }
        break;
      }

      case 'setKitMode': {
        if (typeof exp.klank_set_kit_mode === 'function') {
          exp.klank_set_kit_mode(msg.enabled ? 1 : 0);
        }
        break;
      }

      case 'loadExciter': {
        const slot = this._slotOf(msg);
        const samples = msg.samples instanceof Float32Array
          ? msg.samples
          : (msg.samples ? new Float32Array(msg.samples) : null);
        const gain = Math.fround(Number.isFinite(msg.gain) ? msg.gain : 1.0);

        if (!samples || samples.length === 0) {
          if (typeof exp.klank_clear_exciter === 'function') {
            exp.klank_clear_exciter(slot);
          }
          break;
        }
        if (
          typeof exp.klank_load_exciter_begin === 'function' &&
          typeof exp.klank_load_exciter_commit === 'function'
        ) {
          const len = samples.length >>> 0;
          const ptr = exp.klank_load_exciter_begin(slot, len, gain) >>> 0;
          // Allocation inside WASM may have grown linear memory; refresh views first.
          this._refreshViews();
          if (ptr !== 0) {
            const dst = new Float32Array(exp.memory.buffer, ptr, len);
            dst.set(samples);
            exp.klank_load_exciter_commit(slot, len, gain);
            this.port.postMessage({ type: 'exciterLoaded', slot, len, ok: true });
          } else {
            this.port.postMessage({ type: 'exciterLoaded', slot, len: 0, ok: false });
          }
        }
        break;
      }

      case 'clearExciter': {
        const slot = this._slotOf(msg);
        if (typeof exp.klank_clear_exciter === 'function') {
          exp.klank_clear_exciter(slot);
        }
        break;
      }

      case 'soloStart': {
        this._eventQueue.length = 0;
        exp.klank_solo_start(msg.index >>> 0);
        this._soloOn = true;
        // The solo loaded its own drums: show them on the page.
        for (let slot = 0; slot < (msg.slots >>> 0); slot++) this._postSnapshot(slot, undefined);
        break;
      }

      case 'soloStop': {
        if (this._soloOn) {
          exp.klank_solo_stop();
          this._soloOn = false;
          this.port.postMessage({ type: 'soloPosition', seconds: -1 });
        }
        break;
      }

      case 'panic': {
        this._eventQueue.length = 0;
        this._soloOn = false;
        if (typeof exp.klank_panic === 'function') {
          exp.klank_panic();
        }
        break;
      }

      default:
        break;
    }
  }

  _postTelemetry() {
    if (!this._ptrTel) return;
    this._refreshViews();
    const tel = this._tel;
    if (!tel) return;

    const modeEnergies = [
      tel[0], tel[1], tel[2], tel[3],
      tel[4], tel[5], tel[6], tel[7],
    ];
    const strikes = new Array(8);
    for (let i = 0; i < 8; i++) {
      const base = 8 + i * 4;
      strikes[i] = {
        x: tel[base],
        y: tel[base + 1],
        energy: tel[base + 2],
        phase: tel[base + 3],
      };
    }
    const activeVoices = strikes.filter((s) => s.energy > 0).length;
    this.port.postMessage({ type: 'telemetry', modeEnergies, strikes, activeVoices });
  }

  _postSoloPosition() {
    const seconds = this._exports.klank_solo_position();
    this._soloOn = seconds >= 0;
    this.port.postMessage({ type: 'soloPosition', seconds });
  }

  process(_inputs, outputs) {
    const output = outputs[0];
    if (!output || output.length === 0) return true;

    const chL = output[0];
    const chR = output[1];
    const total = chL.length;

    if (!this._ready) {
      chL.fill(0);
      if (chR) chR.fill(0);
      return true;
    }

    const exp = this._exports;
    const queue = this._eventQueue;
    let offset = 0;

    while (offset < total) {
      // Fire all events due at the current sample offset
      let nextFrames = total - offset;
      if (queue.length > 0) {
        let write = 0;
        for (let i = 0; i < queue.length; i++) {
          const ev = queue[i];
          if (ev.framesLeft <= 0) {
            this._executeEvent(ev);
          } else {
            if (ev.framesLeft < nextFrames) {
              nextFrames = ev.framesLeft;
            }
            queue[write++] = ev;
          }
        }
        queue.length = write;
      }

      const n = Math.min(MAX_BLOCK, total - offset, nextFrames);
      exp.klank_render(n);
      this._refreshViews();

      if (chR) {
        chL.set(this._outL.subarray(0, n), offset);
        chR.set(this._outR.subarray(0, n), offset);
      } else {
        for (let i = 0; i < n; i++) {
          chL[offset + i] = 0.5 * (this._outL[i] + this._outR[i]);
        }
      }

      if (queue.length > 0) {
        for (let i = 0; i < queue.length; i++) {
          queue[i].framesLeft -= n;
        }
      }
      offset += n;
    }

    this._blockCount++;
    if (this._blockCount >= TELEMETRY_INTERVAL_BLOCKS) {
      this._blockCount = 0;
      this._postTelemetry();
      if (this._soloOn) this._postSoloPosition();
    }

    return true;
  }
}

registerProcessor('klank-processor', KlankProcessor);
