/**
 * Klank Studio Utilities (`window.KlankTools`).
 *
 * Classic zero-dependency script (works over HTTP and file://) providing:
 *   1. KLANK_CONTROLS (exact 115-control mapping table 0..114 matching Rust KLANK_CONTROLS),
 *      patchToControlPairs(patch), applySnapshotToPatch(patch, values), and KLANK_PRESETS (34 presets).
 *   2. LookaheadSequencer — sample-accurate WebAudio lookahead scheduler (BPM, Swing, Flam, Prob, Kit/Solo).
 *   3. PatchHistory — 60-snapshot debounced Undo / Redo stack.
 *   4. morphPatches(patchA, patchB, t) & mutatePatch(patch, amount, locks).
 *   5. OfflineExporter — 16-bit stereo WAV encoder, isolated WASM offline renderer,
 *      multi-velocity / round-robin SFZ + pure-JS uncompressed ZIP packager, and SMF Format 0 MIDI exporter.
 */
(function (root) {
  'use strict';

  /* ========================================================================
     0. SHARED MATH & HELPERS
     ======================================================================== */
  function clamp(v, lo, hi) {
    if (!Number.isFinite(v)) return lo;
    return v < lo ? lo : (v > hi ? hi : v);
  }

  function lerp(a, b, t) {
    return a + (b - a) * t;
  }

  function logScale(norm, minHz, maxHz) {
    const n = clamp(norm, 0, 1);
    return minHz * Math.pow(maxHz / minHz, n);
  }

  function invLogScale(hz, minHz, maxHz) {
    const safe = Math.max(minHz, Number.isFinite(hz) ? hz : minHz);
    return clamp(Math.log(safe / minHz) / Math.log(maxHz / minHz), 0, 1);
  }

  function deepClone(obj) {
    return obj === undefined ? undefined : JSON.parse(JSON.stringify(obj));
  }

  function sanitizeFilename(name, fallback) {
    const raw = String(name || fallback || 'klank_patch').trim();
    const clean = raw.replace(/[^a-zA-Z0-9._-]+/g, '_').replace(/^_+|_+$/g, '');
    return clean || (fallback || 'klank_patch');
  }

  function ensurePatchShape(patch) {
    if (!patch || typeof patch !== 'object') return patch;
    if (!patch.params || typeof patch.params !== 'object') patch.params = {};
    if (!patch.room || typeof patch.room !== 'object') {
      patch.room = { on: true, index: 3, absorption: 'Med', x: 0.5, y: 0.34, level: 0.82 };
    }
    if (!patch.global || typeof patch.global !== 'object') {
      patch.global = {
        randomVelocity: 0.08,
        legatoVelocity: 0.65,
        legatoInterval: 'Poly',
        voices: 8,
        extraVoices: 4,
        noteRelease: true,
        noteReleaseAmt: 0.35,
        releaseMode: 'Noise',
        midiChannel: 'Any',
      };
    }
    if (!Array.isArray(patch.bands) || patch.bands.length < 4) {
      const defaults = [
        { freq: 196, fb: 0.87, imp: 0.82, noise: 0.38 },
        { freq: 342, fb: 0.84, imp: 0.65, noise: 0.52 },
        { freq: 620, fb: 0.80, imp: 0.42, noise: 0.64 },
        { freq: 1480, fb: 0.76, imp: 0.30, noise: 0.78 },
      ];
      patch.bands = Array.isArray(patch.bands) ? patch.bands : [];
      for (let i = patch.bands.length; i < 4; i++) {
        patch.bands.push({ ...defaults[i] });
      }
    }
    if (!Array.isArray(patch.macros) || patch.macros.length < 4) {
      patch.macros = Array.isArray(patch.macros) ? patch.macros : [];
      for (let i = patch.macros.length; i < 4; i++) {
        patch.macros.push({
          val: 0.5, cc: 'CC ' + (i + 1), ch: 'Any', mode: 'CURVE', invert: false,
          shape: 0, sym: 0, inMin: 0, inMax: 1, outMin: 0, outMax: 1,
          takeover: 'DIRECT', enabled: true, lfoRate: 1.5, lfoShape: 'Sine', lfoDepth: 0.35, lfoPhase: 0,
        });
      }
    }
    return patch;
  }

  function getParam(patch, key, fallback) {
    if (patch && patch.params && Number.isFinite(patch.params[key])) {
      return patch.params[key];
    }
    if (patch && Number.isFinite(patch[key])) {
      return patch[key];
    }
    return fallback;
  }

  /* ========================================================================
     1. KLANK_CONTROLS (115 EXACT RUST KLANK_CONTROLS INDICES 0..114)
     ======================================================================== */
  function ctrl(index, id, name, group, uiKey, opts, toNorm, fromNorm) {
    return {
      index,
      id,
      name,
      group,
      uiKey: uiKey || null,
      bipolar: !!(opts && opts.bipolar),
      log: !!(opts && opts.log),
      min: opts && opts.min !== undefined ? opts.min : 0,
      max: opts && opts.max !== undefined ? opts.max : 1,
      unit: (opts && opts.unit) || '',
      isPresetSelector: !!(opts && opts.isPresetSelector),
      toNorm,
      fromNorm,
    };
  }

  function makeModalBandControls(bandIdx, baseIdx) {
    const label = 'Band ' + (bandIdx + 1);
    const freqKey = 'band' + bandIdx + '_freq';
    const fbKey = 'band' + bandIdx + '_fb';
    const impKey = 'band' + bandIdx + '_imp';
    const noiseKey = 'band' + bandIdx + '_noise';
    return [
      ctrl(
        baseIdx, freqKey, label + ' Freq', 'modal', 'bands.' + bandIdx + '.freq',
        { min: 35, max: 12000, log: true, unit: 'Hz' },
        (p) => invLogScale(p.bands && p.bands[bandIdx] ? p.bands[bandIdx].freq : 220, 35, 12000),
        (p, n) => { ensurePatchShape(p); p.bands[bandIdx].freq = logScale(n, 35, 12000); }
      ),
      ctrl(
        baseIdx + 1, fbKey, label + ' Feedback', 'modal', 'bands.' + bandIdx + '.fb',
        { min: 0.64, max: 0.995 },
        (p) => clamp(((p.bands && p.bands[bandIdx] ? p.bands[bandIdx].fb : 0.85) - 0.64) / 0.355, 0, 1),
        (p, n) => { ensurePatchShape(p); p.bands[bandIdx].fb = 0.64 + clamp(n, 0, 1) * 0.355; }
      ),
      ctrl(
        baseIdx + 2, impKey, label + ' Impulse Send', 'modal', 'bands.' + bandIdx + '.imp',
        { min: 0, max: 1 },
        (p) => clamp(p.bands && p.bands[bandIdx] ? p.bands[bandIdx].imp : 0.5, 0, 1),
        (p, n) => { ensurePatchShape(p); p.bands[bandIdx].imp = clamp(n, 0, 1); }
      ),
      ctrl(
        baseIdx + 3, noiseKey, label + ' Noise Send', 'modal', 'bands.' + bandIdx + '.noise',
        { min: 0, max: 1 },
        (p) => clamp(p.bands && p.bands[bandIdx] ? p.bands[bandIdx].noise : 0.5, 0, 1),
        (p, n) => { ensurePatchShape(p); p.bands[bandIdx].noise = clamp(n, 0, 1); }
      ),
    ];
  }

  const KLANK_CONTROLS = [
    // --- 0..6: Macros M1-M7 ---
    ctrl(0, 'm1', 'Macro 1', 'macro', 'macros.0.val', { min: 0, max: 1 },
      (p) => clamp(p.macros && p.macros[0] ? p.macros[0].val : 0.78, 0, 1),
      (p, n) => { ensurePatchShape(p); p.macros[0].val = clamp(n, 0, 1); }
    ),
    ctrl(1, 'm2', 'Macro 2', 'macro', 'macros.1.val', { min: 0, max: 1 },
      (p) => clamp(p.macros && p.macros[1] ? p.macros[1].val : 0.32, 0, 1),
      (p, n) => { ensurePatchShape(p); p.macros[1].val = clamp(n, 0, 1); }
    ),
    ctrl(2, 'm3', 'Macro 3', 'macro', 'macros.2.val', { min: 0, max: 1 },
      (p) => clamp(p.macros && p.macros[2] ? p.macros[2].val : 0.58, 0, 1),
      (p, n) => { ensurePatchShape(p); p.macros[2].val = clamp(n, 0, 1); }
    ),
    ctrl(3, 'm4', 'Macro 4', 'macro', 'macros.3.val', { min: 0, max: 1 },
      (p) => clamp(p.macros && p.macros[3] ? p.macros[3].val : 0.38, 0, 1),
      (p, n) => { ensurePatchShape(p); p.macros[3].val = clamp(n, 0, 1); }
    ),
    ctrl(4, 'm5_tune', 'Macro 5 Tune', 'macro', 'm5Tune', { min: -24, max: 24, bipolar: true, unit: 'st' },
      (p) => clamp((getParam(p, 'm5Tune', 0) + 24) / 48, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.m5Tune = clamp(n, 0, 1) * 48 - 24; }
    ),
    ctrl(5, 'm6_resonance', 'Macro 6 Resonance', 'macro', 'm6Resonance', { min: 0, max: 1, bipolar: true },
      (p) => clamp(getParam(p, 'm6Resonance', 0.5), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.m6Resonance = clamp(n, 0, 1); }
    ),
    ctrl(6, 'm7_timbre', 'Macro 7 Timbre', 'macro', 'm7Timbre', { min: 0, max: 1, bipolar: true },
      (p) => clamp(getParam(p, 'm7Timbre', 0.5), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.m7Timbre = clamp(n, 0, 1); }
    ),

    // --- 7..13: Exciter Core ---
    ctrl(7, 'imp_level', 'Impulse Level', 'exciter', 'excImpulse', { min: 0.01, max: 1 },
      (p) => clamp((getParam(p, 'excImpulse', 0.88) - 0.01) / 0.99, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.excImpulse = 0.01 + clamp(n, 0, 1) * 0.99; }
    ),
    ctrl(8, 'noise_level', 'Noise Level', 'exciter', 'excNoise', { min: 0.01, max: 1 },
      (p) => clamp((getParam(p, 'excNoise', 0.42) - 0.01) / 0.99, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.excNoise = 0.01 + clamp(n, 0, 1) * 0.99; }
    ),
    ctrl(9, 'imp_decay', 'Impulse Decay', 'exciter', 'impDecay', { min: 0.0005, max: 0.32, unit: 's' },
      (p) => clamp((getParam(p, 'impDecay', 0.045) * 1000 - 0.5) / 319.5, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impDecay = (0.5 + clamp(n, 0, 1) * 319.5) / 1000; }
    ),
    ctrl(10, 'noise_decay', 'Noise Decay', 'exciter', 'noiseDecay', { min: 0.008, max: 5.0, log: true, unit: 's' },
      (p) => invLogScale(getParam(p, 'noiseDecay', 0.24) * 1000, 8.0, 5000.0),
      (p, n) => { ensurePatchShape(p); p.params.noiseDecay = logScale(n, 8.0, 5000.0) / 1000; }
    ),
    ctrl(11, 'noise_density', 'Noise Density', 'exciter', 'noiseDensity', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'noiseDensity', 0.85), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseDensity = clamp(n, 0, 1); }
    ),
    ctrl(12, 'noise_cutoff', 'Noise LPF Cutoff', 'exciter', 'noiseCutoff', { min: 900, max: 20000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'noiseCutoff', 5200), 900, 20000),
      (p, n) => { ensurePatchShape(p); p.params.noiseCutoff = logScale(n, 900, 20000); }
    ),
    ctrl(13, 'time_align', 'Time Align Delay', 'exciter', 'excDelay', { min: -20, max: 20, bipolar: true, unit: 'ms' },
      (p) => clamp((getParam(p, 'excDelay', 0) / 20 + 1) * 0.5, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.excDelay = (clamp(n, 0, 1) * 2 - 1) * 20; }
    ),

    // --- 14..24: Resonator & Modal Core ---
    ctrl(14, 'res_pitch', 'Resonator Pitch', 'resonator', 'resMainPitch', { min: 30, max: 1000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'resMainPitch', 210), 30, 1000),
      (p, n) => { ensurePatchShape(p); p.params.resMainPitch = logScale(n, 30, 1000); }
    ),
    ctrl(15, 'res_feedback', 'Resonator Feedback', 'resonator', 'resMainFb', { min: -1.1, max: 1.1, bipolar: true },
      (p) => clamp((getParam(p, 'resMainFb', 0.64) / 1.1 + 1) * 0.5, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resMainFb = clamp((clamp(n, 0, 1) * 2 - 1) * 1.1, -1.1, 1.1); }
    ),
    ctrl(16, 'res_lp_cutoff', 'Resonator LP Cutoff', 'resonator', 'resMainLp', { min: 900, max: 24000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'resMainLp', 7800), 900, 24000),
      (p, n) => { ensurePatchShape(p); p.params.resMainLp = logScale(n, 900, 24000); }
    ),
    ctrl(17, 'res_hp_cutoff', 'Resonator HP Cutoff', 'resonator', 'resMainHp', { min: 10, max: 400, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'resMainHp', 65), 10, 400),
      (p, n) => { ensurePatchShape(p); p.params.resMainHp = logScale(n, 10, 400); }
    ),
    ctrl(18, 'res_modal_blend', 'Res / Modal Blend', 'resonator', 'resResModal', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resResModal', 0.48), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resResModal = clamp(n, 0, 1); }
    ),
    ctrl(19, 'm1_rotation', 'Matrix 1 Rotation', 'resonator', 'resMat1Rot', { min: 0, max: Math.PI, unit: 'rad' },
      (p) => clamp(getParam(p, 'resMat1Rot', 0.95) / Math.PI, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resMat1Rot = clamp(n, 0, 1) * Math.PI; }
    ),
    ctrl(20, 'm2_rotation', 'Matrix 2 Rotation', 'resonator', 'resMat2Rot', { min: 0, max: Math.PI, unit: 'rad' },
      (p) => clamp(getParam(p, 'resMat2Rot', 1.45) / Math.PI, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resMat2Rot = clamp(n, 0, 1) * Math.PI; }
    ),
    ctrl(21, 'diff_decay', 'Diffuser Decay', 'resonator', 'resDiffDecay', { min: 0.10, max: 0.99 },
      (p) => clamp((getParam(p, 'resDiffDecay', 0.42) - 0.10) / 0.89, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resDiffDecay = 0.10 + clamp(n, 0, 1) * 0.89; }
    ),
    ctrl(22, 'diff_detuning', 'Diffuser Detuning', 'resonator', 'resDiffDetune', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resDiffDetune', 0.28), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resDiffDetune = clamp(n, 0, 1); }
    ),
    ctrl(23, 'muffler', 'Muffler', 'resonator', 'muffler', { min: 0, max: 1 },
      (p) => {
        const m = p.muffler !== undefined ? p.muffler : 0;
        return m >= 0.75 ? 1 : (m >= 0.25 ? 0.5 : 0);
      },
      (p, n) => {
        p.muffler = n < 0.33 ? 0 : (n < 0.67 ? 0.5 : 1);
      }
    ),
    ctrl(24, 'multi_bypass', 'Multi Bypass', 'resonator', 'multiBypass', { min: 0, max: 3 },
      (p) => clamp((p.multiBypass || 0) / 3, 0, 1),
      (p, n) => {
        p.multiBypass = n < 0.25 ? 0 : (n < 0.50 ? 1 : (n < 0.75 ? 2 : 3));
      }
    ),

    // --- 25..38: Final Processing, Expression & Room Core ---
    ctrl(25, 'body_gain', 'Body Gain', 'final', 'fpBodyGain', { min: 0, max: 12, unit: 'dB' },
      (p) => clamp(getParam(p, 'fpBodyGain', 3.0) / 12, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.fpBodyGain = clamp(n, 0, 1) * 12; }
    ),
    ctrl(26, 'high_boost_gain', 'High Boost Gain', 'final', 'fpHighGain', { min: 0, max: 12, unit: 'dB' },
      (p) => clamp(getParam(p, 'fpHighGain', 2.5) / 12, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.fpHighGain = clamp(n, 0, 1) * 12; }
    ),
    ctrl(27, 'character_timbre', 'Character Timbre', 'final', 'fpTimbre', { min: 1, max: 12 },
      (p) => clamp((getParam(p, 'fpTimbre', 3) - 1) / 11, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.fpTimbre = clamp(Math.round(clamp(n, 0, 1) * 11) + 1, 1, 12); }
    ),
    ctrl(28, 'compression', 'Compression', 'final', 'fpComp', { min: 0.15, max: 0.95 },
      (p) => clamp((getParam(p, 'fpComp', 0.32) - 0.15) / 0.80, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.fpComp = 0.15 + clamp(n, 0, 1) * 0.80; }
    ),
    ctrl(29, 'kb_track', 'Keyboard Tracking', 'final', 'keyTrackAmt', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'keyTrackAmt', 0.35), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.keyTrackAmt = clamp(n, 0, 1); }
    ),
    ctrl(30, 'kb_track_res_modal', 'KB Track Res/Modal', 'final', 'keyTrackResModal', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'keyTrackResModal', 0.5), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.keyTrackResModal = clamp(n, 0, 1); }
    ),
    ctrl(31, 'note_release_amount', 'Note Release Amount', 'global', 'noteReleaseAmt', { min: 0, max: 1 },
      (p) => clamp(p.global && Number.isFinite(p.global.noteReleaseAmt) ? p.global.noteReleaseAmt : getParam(p, 'noteReleaseAmt', 0.35), 0, 1),
      (p, n) => {
        ensurePatchShape(p);
        const v = clamp(n, 0, 1);
        p.global.noteReleaseAmt = v;
        p.params.noteReleaseAmt = v;
      }
    ),
    ctrl(32, 'strike_position', 'Strike Position', 'exciter', 'strikePosition', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'strikePosition', 0.35), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.strikePosition = clamp(n, 0, 1); }
    ),
    ctrl(33, 'voices', 'Voices', 'global', 'global.voices', { min: 4, max: 32 },
      (p) => {
        const v = p.global && p.global.voices ? p.global.voices : 8;
        if (v <= 4) return 0;
        if (v <= 8) return 0.33;
        if (v <= 16) return 0.66;
        return 1.0;
      },
      (p, n) => {
        ensurePatchShape(p);
        p.global.voices = n < 0.25 ? 4 : (n < 0.50 ? 8 : (n < 0.75 ? 16 : 32));
      }
    ),
    ctrl(34, 'room_size', 'Room Size', 'room', 'room.index', { min: 0, max: 11 },
      (p) => clamp((p.room && Number.isFinite(p.room.index) ? p.room.index : 3) / 11, 0, 1),
      (p, n) => { ensurePatchShape(p); p.room.index = clamp(Math.round(clamp(n, 0, 1) * 11), 0, 11); }
    ),
    ctrl(35, 'ambience', 'Ambience Amount', 'room', 'room.ambience', { min: 0, max: 1 },
      (p) => {
        if (p.room && Number.isFinite(p.room.ambience)) return clamp(p.room.ambience, 0, 1);
        return clamp(p.room && Number.isFinite(p.room.y) ? p.room.y : 0.34, 0, 1);
      },
      (p, n) => { ensurePatchShape(p); p.room.ambience = clamp(n, 0, 1); }
    ),
    ctrl(36, 'stage_x', 'Stage X', 'room', 'room.x', { min: 0, max: 1, bipolar: true },
      (p) => clamp(p.room && Number.isFinite(p.room.x) ? p.room.x : 0.5, 0, 1),
      (p, n) => { ensurePatchShape(p); p.room.x = clamp(n, 0, 1); }
    ),
    ctrl(37, 'stage_y', 'Stage Y', 'room', 'room.y', { min: 0, max: 1 },
      (p) => clamp(p.room && Number.isFinite(p.room.y) ? p.room.y : 0.34, 0, 1),
      (p, n) => { ensurePatchShape(p); p.room.y = clamp(n, 0, 1); }
    ),
    ctrl(38, 'main_level', 'Main Level', 'room', 'room.level', { min: 0, max: 1 },
      (p) => clamp(p.room && Number.isFinite(p.room.level) ? p.room.level : 0.82, 0, 1),
      (p, n) => { ensurePatchShape(p); p.room.level = clamp(n, 0, 1); }
    ),

    // --- 39..44: Preset & Physical Mechanics ---
    ctrl(39, 'preset', 'Preset Index', 'global', 'presetIndex', { min: 0, max: 28, isPresetSelector: true },
      (p) => clamp((Number.isFinite(p.presetIndex) ? p.presetIndex : 0) / 28, 0, 1),
      (p, n) => { p.presetIndex = clamp(Math.round(clamp(n, 0, 1) * 28), 0, 28); }
    ),
    ctrl(40, 'modal_geometry', 'Modal Geometry', 'modal', 'modalGeometry', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'modalGeometry', 0), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.modalGeometry = clamp(n, 0, 1); }
    ),
    ctrl(41, 'overtone_amount', 'Overtone Amount', 'modal', 'overtoneAmount', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'overtoneAmount', 0), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.overtoneAmount = clamp(n, 0, 1); }
    ),
    ctrl(42, 'snare_wire_amount', 'Snare Wire Amount', 'exciter', 'snareWireAmount', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'snareWireAmount', 0), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.snareWireAmount = clamp(n, 0, 1); }
    ),
    ctrl(43, 'snare_wire_tension', 'Snare Wire Tension', 'exciter', 'snareWireTension', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'snareWireTension', 0.5), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.snareWireTension = clamp(n, 0, 1); }
    ),
    ctrl(44, 'wear_amount', 'Wear Amount', 'global', 'wearAmount', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'wearAmount', 0), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.wearAmount = clamp(n, 0, 1); }
    ),

    // --- 45..56: Extended Exciter Impulse ---
    ctrl(45, 'imp_mix', 'Impulse Dry Mix', 'exciter', 'excImpMix', { min: 0, max: 1, bipolar: true },
      (p) => clamp(getParam(p, 'excImpMix', 0.62), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.excImpMix = clamp(n, 0, 1); }
    ),
    ctrl(46, 'noise_mix', 'Noise Dry Mix', 'exciter', 'excNoiseMix', { min: 0, max: 1, bipolar: true },
      (p) => clamp(getParam(p, 'excNoiseMix', 0.48), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.excNoiseMix = clamp(n, 0, 1); }
    ),
    ctrl(47, 'imp_mode', 'Impulse Mode', 'exciter', 'impulseMode', { min: 0, max: 1 },
      (p) => (p.impulseMode === 'MultiImp' ? 1 : 0),
      (p, n) => { p.impulseMode = n >= 0.5 ? 'MultiImp' : 'SineImp'; }
    ),
    ctrl(48, 'imp_attack', 'Impulse Attack', 'exciter', 'impAttack', { min: 0.0005, max: 0.04, unit: 's' },
      (p) => clamp((getParam(p, 'impAttack', 0.0012) - 0.0005) / (0.04 - 0.0005), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impAttack = 0.0005 + clamp(n, 0, 1) * (0.04 - 0.0005); }
    ),
    ctrl(49, 'imp_pitch', 'Impulse Pitch', 'exciter', 'impPitch', { min: 30, max: 1000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'impPitch', 185), 30, 1000),
      (p, n) => { ensurePatchShape(p); p.params.impPitch = logScale(n, 30, 1000); }
    ),
    ctrl(50, 'imp_pitch_env', 'Impulse Pitch Env', 'exciter', 'impPitchEnv', { min: 30, max: 1000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'impPitchEnv', 260), 30, 1000),
      (p, n) => { ensurePatchShape(p); p.params.impPitchEnv = logScale(n, 30, 1000); }
    ),
    ctrl(51, 'imp_fm_amount', 'Impulse FM Amount', 'exciter', 'impFmAmount', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'impFmAmount', 0.18), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impFmAmount = clamp(n, 0, 1); }
    ),
    ctrl(52, 'imp_fm_seed', 'Impulse FM Seed', 'exciter', 'impFmSeed', { min: 101, max: 120 },
      (p) => clamp((getParam(p, 'impFmSeed', 104) - 101) / 19, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impFmSeed = clamp(Math.round(101 + clamp(n, 0, 1) * 19), 101, 120); }
    ),
    ctrl(53, 'imp_taps_gain', 'Impulse Taps Gain', 'exciter', 'impTapsGain', { min: -1, max: 1, bipolar: true },
      (p) => clamp(0.5 + 0.5 * clamp(getParam(p, 'impTapsGain', 0.35), -1, 1), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impTapsGain = clamp(n, 0, 1) * 2 - 1; }
    ),
    ctrl(54, 'imp_taps_spread', 'Impulse Taps Spread', 'exciter', 'impTapsSpread', { min: -1, max: 1, bipolar: true },
      (p) => clamp(0.5 + 0.5 * clamp(getParam(p, 'impTapsSpread', 0.28), -1, 1), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impTapsSpread = clamp(n, 0, 1) * 2 - 1; }
    ),
    ctrl(55, 'imp_mid_lows', 'Impulse Mid-Lows', 'exciter', 'impMidLows', { min: 0, max: 16, unit: 'dB' },
      (p) => clamp(getParam(p, 'impMidLows', 3.5) / 16, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impMidLows = clamp(n, 0, 1) * 16; }
    ),
    ctrl(56, 'imp_shape', 'Impulse Shape', 'exciter', 'impShape', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'impShape', 0.32), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.impShape = clamp(n, 0, 1); }
    ),

    // --- 57..64: Extended Exciter Noise ---
    ctrl(57, 'noise_attack', 'Noise Attack', 'exciter', 'noiseAttack', { min: 0.0012, max: 0.5, log: true, unit: 's' },
      (p) => invLogScale(getParam(p, 'noiseAttack', 0.003) * 1000, 1.2, 500.0),
      (p, n) => { ensurePatchShape(p); p.params.noiseAttack = logScale(n, 1.2, 500.0) / 1000; }
    ),
    ctrl(58, 'noise_sustain', 'Noise Sustain', 'exciter', 'noiseSustain', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'noiseSustain', 0.08), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseSustain = clamp(n, 0, 1); }
    ),
    ctrl(59, 'noise_lpf_energy', 'Noise LPF Energy', 'exciter', 'noiseLpfEnergy', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'noiseLpfEnergy', 0.55), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseLpfEnergy = clamp(n, 0, 1); }
    ),
    ctrl(60, 'noise_lpf_env_amt', 'Noise LPF Env Amt', 'exciter', 'noiseEnvAmt', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'noiseEnvAmt', 0.42), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseEnvAmt = clamp(n, 0, 1); }
    ),
    ctrl(61, 'noise_lpf_reso', 'Noise LPF Reso', 'exciter', 'noiseReso', { min: 0.5, max: 12 },
      (p) => clamp((getParam(p, 'noiseReso', 1.6) - 0.5) / 11.5, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseReso = 0.5 + clamp(n, 0, 1) * 11.5; }
    ),
    ctrl(62, 'noise_mid_lows', 'Noise Mid-Lows', 'exciter', 'noiseMidLows', { min: 0, max: 16, unit: 'dB' },
      (p) => clamp(getParam(p, 'noiseMidLows', 2.0) / 16, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseMidLows = clamp(n, 0, 1) * 16; }
    ),
    ctrl(63, 'noise_shape', 'Noise Shape', 'exciter', 'noiseShape', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'noiseShape', 0.25), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.noiseShape = clamp(n, 0, 1); }
    ),
    ctrl(64, 'noise_hpf_hz', 'Noise HPF Cutoff', 'exciter', 'noiseHpfHz', { min: 20, max: 8000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'noiseHpfHz', 120), 20, 8000),
      (p, n) => { ensurePatchShape(p); p.params.noiseHpfHz = logScale(n, 20, 8000); }
    ),

    // --- 65..80: Extended Modal & Resonator ---
    ctrl(65, 'energy_pitch_mod_12', 'Energy Pitch Mod 1-2', 'modal', 'energyPitch12', { min: 0.01, max: 0.85 },
      (p) => clamp((getParam(p, 'energyPitch12', 0.16) - 0.01) / 0.84, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.energyPitch12 = 0.01 + clamp(n, 0, 1) * 0.84; }
    ),
    ctrl(66, 'energy_pitch_mod_34', 'Energy Pitch Mod 3-4', 'modal', 'energyPitch34', { min: 0.01, max: 0.85 },
      (p) => clamp((getParam(p, 'energyPitch34', 0.08) - 0.01) / 0.84, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.energyPitch34 = 0.01 + clamp(n, 0, 1) * 0.84; }
    ),
    ctrl(67, 'dry_adjust', 'Dry Adjust', 'resonator', 'resDryAdjust', { min: 0.5, max: 1.8 },
      (p) => clamp((getParam(p, 'resDryAdjust', 1.12) - 0.5) / 1.3, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resDryAdjust = 0.5 + clamp(n, 0, 1) * 1.3; }
    ),
    ctrl(68, 'modal_sends', 'Modal Sends', 'resonator', 'resModalSends', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resModalSends', 0.65), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resModalSends = clamp(n, 0, 1); }
    ),
    ctrl(69, 'res_sat_limit', 'Resonator Sat Limit', 'resonator', 'resSatLimit', { min: 0.2, max: 2.0 },
      (p) => clamp((getParam(p, 'resSatLimit', 0.85) - 0.2) / 1.8, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resSatLimit = 0.2 + clamp(n, 0, 1) * 1.8; }
    ),
    ctrl(70, 'harm_pitch_ratio', 'Harmonic Pitch Ratio', 'resonator', 'resHarmRatio', { min: 0.3, max: 3.0 },
      (p) => clamp((getParam(p, 'resHarmRatio', 1.5) - 0.3) / 2.7, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resHarmRatio = 0.3 + clamp(n, 0, 1) * 2.7; }
    ),
    ctrl(71, 'harm_mix', 'Harmonic Mix', 'resonator', 'resHarmMix', { min: -1, max: 1, bipolar: true },
      (p) => clamp(0.5 + 0.5 * clamp(getParam(p, 'resHarmMix', 0.34), -1, 1), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resHarmMix = clamp(n, 0, 1) * 2 - 1; }
    ),
    ctrl(72, 'm1_pitch_ratio', 'Matrix 1 Pitch Ratio', 'resonator', 'resMat1Ratio', { min: 0.3, max: 3.0 },
      (p) => clamp((getParam(p, 'resMat1Ratio', 1.24) - 0.3) / 2.7, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resMat1Ratio = 0.3 + clamp(n, 0, 1) * 2.7; }
    ),
    ctrl(73, 'm2_pitch_ratio', 'Matrix 2 Pitch Ratio', 'resonator', 'resMat2Ratio', { min: 0.3, max: 3.0 },
      (p) => clamp((getParam(p, 'resMat2Ratio', 1.82) - 0.3) / 2.7, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resMat2Ratio = 0.3 + clamp(n, 0, 1) * 2.7; }
    ),
    ctrl(74, 'mod_pitch', 'Res Mod Pitch', 'resonator', 'resModPitch', { min: 0, max: 0.85 },
      (p) => clamp(Math.abs(getParam(p, 'resModPitch', 0.14)) / 0.85, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resModPitch = clamp(n, 0, 1) * 0.85; }
    ),
    ctrl(75, 'mod_energy', 'Res Mod Energy', 'resonator', 'resModEnergy', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resModEnergy', 0.25), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resModEnergy = clamp(n, 0, 1); }
    ),
    ctrl(76, 'mod_m1_rot', 'Res Mod M1 Rot', 'resonator', 'resModM1Rot', { min: 0, max: 0.65 },
      (p) => clamp(getParam(p, 'resModM1Rot', 0.18) / 0.65, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resModM1Rot = clamp(n, 0, 1) * 0.65; }
    ),
    ctrl(77, 'mod_noise', 'Res Mod Noise', 'resonator', 'resModNoise', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resModNoise', 0.15), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resModNoise = clamp(n, 0, 1); }
    ),
    ctrl(78, 'diff_timbre', 'Diffuser Timbre', 'resonator', 'resDiffTimbre', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resDiffTimbre', 0.5), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resDiffTimbre = clamp(n, 0, 1); }
    ),
    ctrl(79, 'comb_pitch_ratio', 'Comb Pitch Ratio', 'resonator', 'resCombRatio', { min: 0.25, max: 4.0 },
      (p) => clamp((getParam(p, 'resCombRatio', 1.33) - 0.25) / 3.75, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resCombRatio = 0.25 + clamp(n, 0, 1) * 3.75; }
    ),
    ctrl(80, 'comb_amount', 'Comb Amount', 'resonator', 'resCombAmt', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'resCombAmt', 0.24), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.resCombAmt = clamp(n, 0, 1); }
    ),

    // --- 81..95: Final EQ, Room Details & Global Playing ---
    ctrl(81, 'body_cutoff', 'Body EQ Cutoff', 'final', 'fpBodyCut', { min: 55, max: 900, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'fpBodyCut', 160), 55, 900),
      (p, n) => { ensurePatchShape(p); p.params.fpBodyCut = logScale(n, 55, 900); }
    ),
    ctrl(82, 'high_boost_freq', 'High Boost Freq', 'final', 'fpHighFreq', { min: 1000, max: 11000, log: true, unit: 'Hz' },
      (p) => invLogScale(getParam(p, 'fpHighFreq', 5400), 1000, 11000),
      (p, n) => { ensurePatchShape(p); p.params.fpHighFreq = logScale(n, 1000, 11000); }
    ),
    ctrl(83, 'kb_pitch_offset', 'KB Pitch Offset', 'final', 'keyTrackOffset', { min: -24, max: 24, bipolar: true, unit: 'st' },
      (p) => clamp((getParam(p, 'keyTrackOffset', 0) + 24) / 48, 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.keyTrackOffset = Math.round(clamp(n, 0, 1) * 48 - 24); }
    ),
    ctrl(84, 'room_enabled', 'Room Enabled', 'room', 'room.on', { min: 0, max: 1 },
      (p) => (p.room && p.room.on === false ? 0 : 1),
      (p, n) => { ensurePatchShape(p); p.room.on = n >= 0.5; }
    ),
    ctrl(85, 'absorption', 'Room Absorption', 'room', 'room.absorption', { min: 0, max: 1 },
      (p) => {
        const a = p.room && p.room.absorption ? p.room.absorption : 'Med';
        if (a === 'High') return 0;
        if (a === 'Low') return 1;
        return 0.5;
      },
      (p, n) => {
        ensurePatchShape(p);
        p.room.absorption = n < 0.33 ? 'High' : (n < 0.67 ? 'Med' : 'Low');
      }
    ),
    ctrl(86, 'reverb_mod', 'Reverb Mod', 'room', 'room.reverbMod', { min: 0, max: 1 },
      (p) => {
        const m = p.room && p.room.reverbMod ? p.room.reverbMod : 'Med';
        if (m === 'Off') return 0;
        if (m === 'High') return 1;
        return 0.5;
      },
      (p, n) => {
        ensurePatchShape(p);
        p.room.reverbMod = n < 0.33 ? 'Off' : (n < 0.67 ? 'Med' : 'High');
      }
    ),
    ctrl(87, 'source_delay_mode', 'Source Delay Mode', 'room', 'room.sourceDelayMode', { min: 0, max: 1 },
      (p) => {
        const d = p.room && p.room.sourceDelayMode ? p.room.sourceDelayMode : 'NoDelay';
        if (d === 'RealDelay') return 0.5;
        if (d === 'Nearest') return 1;
        return 0;
      },
      (p, n) => {
        ensurePatchShape(p);
        p.room.sourceDelayMode = n < 0.33 ? 'NoDelay' : (n < 0.67 ? 'RealDelay' : 'Nearest');
      }
    ),
    ctrl(88, 'mic_position', 'Mic Position', 'room', 'room.micPosition', { min: 0, max: 1 },
      (p) => clamp(p.room && Number.isFinite(p.room.micPosition) ? p.room.micPosition : 0.36, 0, 1),
      (p, n) => { ensurePatchShape(p); p.room.micPosition = clamp(n, 0, 1); }
    ),
    ctrl(89, 'mic_spread', 'Mic Spread', 'room', 'room.micSpread', { min: 0, max: 1 },
      (p) => clamp(p.room && Number.isFinite(p.room.micSpread) ? p.room.micSpread : 0.45, 0, 1),
      (p, n) => { ensurePatchShape(p); p.room.micSpread = clamp(n, 0, 1); }
    ),
    ctrl(90, 'direct_mono', 'Direct Mono', 'room', 'room.directMono', { min: 0, max: 1 },
      (p) => (p.room && p.room.directMono ? 1 : 0),
      (p, n) => { ensurePatchShape(p); p.room.directMono = n >= 0.5; }
    ),
    ctrl(91, 'note_release', 'Note Release', 'global', 'global.noteRelease', { min: 0, max: 1 },
      (p) => (p.global && p.global.noteRelease ? 1 : 0),
      (p, n) => { ensurePatchShape(p); p.global.noteRelease = n >= 0.5; }
    ),
    ctrl(92, 'release_mode', 'Release Mode', 'global', 'global.releaseMode', { min: 0, max: 1 },
      (p) => {
        const rm = p.global && p.global.releaseMode ? p.global.releaseMode : 'Noise';
        return (rm === 'NoiseAndResonator' || rm === 'Noise+Res') ? 1 : 0;
      },
      (p, n) => {
        ensurePatchShape(p);
        p.global.releaseMode = n >= 0.5 ? 'NoiseAndResonator' : 'Noise';
      }
    ),
    ctrl(93, 'random_velocity', 'Random Velocity', 'global', 'randomVelocity', { min: 0, max: 1 },
      (p) => clamp(p.global && Number.isFinite(p.global.randomVelocity) ? p.global.randomVelocity : getParam(p, 'randomVelocity', 0.08), 0, 1),
      (p, n) => {
        ensurePatchShape(p);
        const v = clamp(n, 0, 1);
        p.global.randomVelocity = v;
        p.params.randomVelocity = v;
      }
    ),
    ctrl(94, 'legato_velocity', 'Legato Velocity', 'global', 'legatoVelocity', { min: 0, max: 1 },
      (p) => clamp(p.global && Number.isFinite(p.global.legatoVelocity) ? p.global.legatoVelocity : getParam(p, 'legatoVelocity', 0.65), 0, 1),
      (p, n) => {
        ensurePatchShape(p);
        const v = clamp(n, 0, 1);
        p.global.legatoVelocity = v;
        p.params.legatoVelocity = v;
      }
    ),
    ctrl(95, 'legato_mode', 'Legato Mode', 'global', 'global.legatoInterval', { min: 0, max: 1 },
      (p) => {
        const m = p.global && p.global.legatoInterval ? String(p.global.legatoInterval) : 'Poly';
        if (m === 'Poly') return 0;
        if (m === 'Mono' || m === 'MonoLegato') return 1;
        return 0.5;
      },
      (p, n) => {
        ensurePatchShape(p);
        p.global.legatoInterval = n < 0.33 ? 'Poly' : (n < 0.67 ? '2st' : 'Mono');
      }
    ),

    // --- 96..111: 4 Modal Bands (freq, fb, imp, noise x 4) ---
    ...makeModalBandControls(0, 96),
    ...makeModalBandControls(1, 100),
    ...makeModalBandControls(2, 104),
    ...makeModalBandControls(3, 108),

    // --- 112..114: How long, how loud, how much shimmer ---
    ctrl(112, 'ring_limit', 'Ring Limit', 'mechanics', 'ringLimit', { min: 0.05, max: 12, log: true, unit: 's' },
      (p) => invLogScale(getParam(p, 'ringLimit', 6), 0.05, 12),
      (p, n) => { ensurePatchShape(p); p.params.ringLimit = logScale(n, 0.05, 12); }
    ),
    ctrl(113, 'auto_level', 'Auto Level', 'performance', 'autoLevel', { min: 0, max: 1 },
      (p) => (getParam(p, 'autoLevel', 1) >= 0.5 ? 1 : 0),
      (p, n) => { ensurePatchShape(p); p.params.autoLevel = n >= 0.5 ? 1 : 0; }
    ),
    ctrl(114, 'plate_amount', 'Plate Shimmer', 'resonator', 'plateAmount', { min: 0, max: 1 },
      (p) => clamp(getParam(p, 'plateAmount', 0), 0, 1),
      (p, n) => { ensurePatchShape(p); p.params.plateAmount = clamp(n, 0, 1); }
    ),
  ];

  const KLANK_CONTROL_BY_ID = Object.create(null);
  const KLANK_CONTROL_BY_UI_KEY = Object.create(null);
  for (let i = 0; i < KLANK_CONTROLS.length; i++) {
    const c = KLANK_CONTROLS[i];
    KLANK_CONTROL_BY_ID[c.id] = c;
    if (c.uiKey) {
      KLANK_CONTROL_BY_UI_KEY[c.uiKey] = c;
    }
  }

  /**
   * Convert a UI patch object to an array of `[controlIndex, normValue]` pairs
   * matching Rust `KLANK_CONTROLS` (0..114).
   * Skips index 39 (`preset`) by default so batch updates don't reset engine state.
   */
  function patchToControlPairs(patch, opts) {
    const includePreset = !!(opts && opts.includePreset);
    const pairs = [];
    if (!patch || typeof patch !== 'object') return pairs;

    if (includePreset) {
      const presetCtrl = KLANK_CONTROLS[39];
      pairs.push([39, clamp(presetCtrl.toNorm(patch), 0, 1)]);
    }

    for (let i = 0; i < KLANK_CONTROLS.length; i++) {
      const c = KLANK_CONTROLS[i];
      if (c.isPresetSelector) continue;
      const norm = clamp(c.toNorm(patch), 0, 1);
      pairs.push([c.index, norm]);
    }
    return pairs;
  }

  /**
   * Apply a Rust control snapshot (`Float32Array` or `number[]` of length up to 115)
   * onto a UI patch object. Returns the updated patch (or a clone if `opts.clone`).
   */
  function applySnapshotToPatch(patch, values, opts) {
    const target = (opts && opts.clone) ? deepClone(patch || {}) : (patch || {});
    ensurePatchShape(target);
    if (!values || typeof values.length !== 'number') return target;
    const count = Math.min(values.length, KLANK_CONTROLS.length);
    for (let i = 0; i < count; i++) {
      const v = values[i];
      if (!Number.isFinite(v)) continue;
      KLANK_CONTROLS[i].fromNorm(target, clamp(v, 0, 1));
    }
    return target;
  }

  /**
   * Exact 34 Rust presets in `KlankPreset::ALL` order, with tags,
   * default audition MIDI note (matching Rust `KlankPreset::default_note()`),
   * and per-preset M1–M4 macro labels.
   */
  const KLANK_PRESETS = [
    { index: 0,  name: 'Maple Snare',       tags: ['Snare', 'Drum', 'Skin'],            defaultNote: 60, macroNames: ['Dynamics', 'Rim / Center', 'Snare Wire', 'Shell Ring'] },
    { index: 1,  name: 'Wire Brush Snare',  tags: ['Snare', 'Drum', 'Skin', 'Brush'],   defaultNote: 60, macroNames: ['Brush Pressure', 'Sweep Pos', 'Wire Air', 'Head Damp'] },
    { index: 2,  name: 'Sub Kick 808',      tags: ['Kick', 'Drum', 'Electronic'],       defaultNote: 36, macroNames: ['Punch', 'Sub Decay', 'Click', 'Drive'] },
    { index: 3,  name: 'Concert Bass Drum', tags: ['Drum', 'Skin', 'Orchestral'],       defaultNote: 48, macroNames: ['Strike Force', 'Rim / Center', 'Skin Buzz', 'Hall Bloom'] },
    { index: 4,  name: 'High Bongo',        tags: ['Skin', 'Hand drum', 'Latin'],       defaultNote: 60, macroNames: ['Hand Vel', 'Open / Slap', 'Palm Mute', 'Shell Tone'] },
    { index: 5,  name: 'Studio Conga',      tags: ['Skin', 'Hand drum', 'Latin'],       defaultNote: 60, macroNames: ['Hand Vel', 'Open / Slap', 'Palm Damp', 'Skin Tension'] },
    { index: 6,  name: 'Dayan Tabla',       tags: ['Skin', 'Hand drum', 'World'],       defaultNote: 60, macroNames: ['Stroke Force', 'Syahi Pos', 'Ring / Na', 'Rim Snap'] },
    { index: 7,  name: 'Mid Tabla',         tags: ['Skin', 'Hand drum', 'World'],       defaultNote: 60, macroNames: ['Stroke Force', 'Syahi Pos', 'Pitch Glide', 'Body Warmth'] },
    { index: 8,  name: 'Bayan Tabla',       tags: ['Skin', 'Hand drum', 'World'],       defaultNote: 48, macroNames: ['Bayan Force', 'Heel Press', 'Pitch Bend', 'Sub Bloom'] },
    { index: 9,  name: 'Goblet Darbuka',    tags: ['Skin', 'Hand drum', 'World'],       defaultNote: 60, macroNames: ['Doum / Tek', 'Edge Strike', 'Finger Snap', 'Metal Shell'] },
    { index: 10, name: 'Odaiko Taiko',      tags: ['Drum', 'Skin', 'World'],            defaultNote: 48, macroNames: ['Bachi Force', 'Fuchi / Center', 'Skin Roar', 'Room Depth'] },
    { index: 11, name: 'Tight Hi-Hat',      tags: ['Metal', 'Cymbal', 'Electronic'],    defaultNote: 60, macroNames: ['Tip / Chick', 'Pedal Open', 'Air Sizzle', 'Alloy Bright'] },
    { index: 12, name: 'Bronze Crash',      tags: ['Metal', 'Cymbal'],                  defaultNote: 60, macroNames: ['Stick Vel', 'Bell / Edge', 'Wash Sustain', 'Bronze Shimmer'] },
    { index: 13, name: 'Mallet Ride',       tags: ['Metal', 'Cymbal'],                  defaultNote: 60, macroNames: ['Mallet Swell', 'Bow / Bell', 'Dark Wash', 'Alloy Bloom'] },
    { index: 14, name: 'Cathedral Bell',    tags: ['Metal', 'Chromatic'],               defaultNote: 60, macroNames: ['Clapper Force', 'Strike Partial', 'Bronze Ring', 'Hall Tail'] },
    { index: 15, name: 'Iron Cowbell',      tags: ['Metal', 'Latin'],                   defaultNote: 60, macroNames: ['Stick Hit', 'Mouth / Top', 'Damping', 'Metal Ring'] },
    { index: 16, name: 'Double Agogo',      tags: ['Metal', 'Latin', 'Chromatic'],      defaultNote: 60, macroNames: ['Strike Force', 'Bell Pitch', 'Overtones', 'Brightness'] },
    { index: 17, name: 'Studio Clap',       tags: ['Electronic', 'Hand'],               defaultNote: 60, macroNames: ['Clap Force', 'Flam Spread', 'Room Tail', 'Snap EQ'] },
    { index: 18, name: 'Bead Cabasa',       tags: ['Metal', 'Shaker'],                  defaultNote: 60, macroNames: ['Shake Force', 'Bead Tightness', 'Grain Density', 'Air Shelf'] },
    { index: 19, name: 'Temple Block',      tags: ['Wood', 'Block'],                    defaultNote: 60, macroNames: ['Stick Force', 'Cavity Pitch', 'Hollow Body', 'Click'] },
    { index: 20, name: 'Resonant Can',      tags: ['Metal', 'World', 'Experimental'],   defaultNote: 60, macroNames: ['Hit Force', 'Rim / Wall', 'Tin Rattles', 'Cavity Ring'] },
    { index: 21, name: 'Pluck Synth Bass',  tags: ['Electronic', 'Chromatic', 'Hybrid'],defaultNote: 48, macroNames: ['Pluck Vel', 'Filter Sweep', 'Sub Punch', 'Drive'] },
    { index: 22, name: 'Modal Synth Lead',  tags: ['Electronic', 'Chromatic', 'Hybrid'],defaultNote: 60, macroNames: ['Expressive', 'Reso Sweep', 'Matrix Morph', 'Shimmer'] },
    { index: 23, name: 'Kettle Timpani',    tags: ['Drum', 'Skin', 'Chromatic'],        defaultNote: 48, macroNames: ['Mallet Hard', 'Strike Zone', 'Kettle Ring', 'Hall Depth'] },
    { index: 24, name: 'Studio Kick',       tags: ['Kick', 'Drum', 'Skin'],             defaultNote: 36, macroNames: ['Pedal Force', 'Beater Spot', 'Shell Air', 'Beater Click'] },
    { index: 25, name: 'Studio Tom',        tags: ['Drum', 'Skin'],                     defaultNote: 45, macroNames: ['Dynamics', 'Rim / Center', 'Head Air', 'Shell Ring'] },
    { index: 26, name: 'Open Hi-Hat',       tags: ['Metal', 'Cymbal'],                  defaultNote: 60, macroNames: ['Stick Force', 'Bow / Edge', 'Sizzle', 'Alloy Bright'] },
    { index: 27, name: 'Side Stick',        tags: ['Snare', 'Wood'],                    defaultNote: 60, macroNames: ['Stick Force', 'Rim Spot', 'Wire Buzz', 'Wood Tone'] },
    { index: 28, name: 'Stick Ride',        tags: ['Metal', 'Cymbal'],                  defaultNote: 60, macroNames: ['Stick Force', 'Bow / Bell', 'Wash', 'Ping'] },
    { index: 29, name: 'Natural Snare',     tags: ['Snare', 'Drum', 'Skin'], defaultNote: 60, macroNames: ['Stick Force', 'Rim / Center', 'Snare Wire', 'Shell Ring'] },
    { index: 30, name: 'Natural Hi-Hat',    tags: ['Metal', 'Cymbal'], defaultNote: 60, macroNames: ['Stick Force', 'Bow / Edge', 'Sizzle', 'Alloy Bright'] },
    { index: 31, name: 'Natural Open Hat',  tags: ['Metal', 'Cymbal'], defaultNote: 60, macroNames: ['Stick Force', 'Bow / Edge', 'Sizzle', 'Alloy Bright'] },
    { index: 32, name: 'Natural Crash',     tags: ['Metal', 'Cymbal'], defaultNote: 60, macroNames: ['Stick Force', 'Bell / Edge', 'Wash Sustain', 'Bronze Shimmer'] },
    { index: 33, name: 'Natural Ride',      tags: ['Metal', 'Cymbal'], defaultNote: 60, macroNames: ['Stick Force', 'Bow / Bell', 'Wash', 'Ping'] },
  ];

  const KLANK_PRESET_STRINGS = KLANK_PRESETS.map((p) => p.name);

  /* ========================================================================
     2. LOOKAHEAD SEQUENCER (Sample-Accurate WebAudio Scheduler)
     ======================================================================== */
  class LookaheadSequencer {
    constructor(opts) {
      const cfg = opts || {};
      this.scheduleAheadTime = typeof cfg.scheduleAheadTime === 'number' ? cfg.scheduleAheadTime : 0.10;
      this.lookaheadMs = typeof cfg.lookaheadMs === 'number' ? cfg.lookaheadMs : 25;
      this.bpm = clamp(typeof cfg.bpm === 'number' ? cfg.bpm : 116, 40, 240);
      this.swing = clamp(typeof cfg.swing === 'number' ? cfg.swing : 0, 0, 0.45);
      this.kitMode = !!cfg.kitMode;
      this.activeSlot = (cfg.activeSlot || 0) >>> 0;
      this.steps = Array.isArray(cfg.steps) && cfg.steps.length > 0
        ? cfg.steps
        : LookaheadSequencer.createDefaultSteps(16);

      this.onTrigger = typeof cfg.onTrigger === 'function' ? cfg.onTrigger : null;
      this.onNoteOff = typeof cfg.onNoteOff === 'function' ? cfg.onNoteOff : null;
      this.onStepHighlight = typeof cfg.onStepHighlight === 'function' ? cfg.onStepHighlight : null;
      this._clockFn = typeof cfg.clockFn === 'function' ? cfg.clockFn : null;
      this._rng = typeof cfg.rng === 'function' ? cfg.rng : Math.random;

      this._audioCtx = null;
      this._timerId = null;
      this._uiTimers = new Set();
      this._running = false;
      this._currentStep = 0;
      this._nextStepTime = 0;
    }

    static createDefaultSteps(count) {
      const n = count || 16;
      const steps = new Array(n);
      for (let i = 0; i < n; i++) {
        const hit = (i % 4 === 0);
        steps[i] = {
          vel: hit ? (i === 0 ? 1.0 : 0.78) : 0,
          pos: i % 8 === 4 ? 0.55 : 0.30,
          noteOff: false,
          flam: false,
          prob: 1.0,
          slot: 0,
        };
      }
      return steps;
    }

    _now() {
      if (this._clockFn) return this._clockFn();
      if (this._audioCtx) return this._audioCtx.currentTime;
      return Date.now() / 1000;
    }

    _sixteenthDuration() {
      return 60.0 / this.bpm / 4.0;
    }

    setBpm(bpm) {
      this.bpm = clamp(Number(bpm) || 116, 40, 240);
    }

    setSwing(swing) {
      this.swing = clamp(Number(swing) || 0, 0, 0.45);
    }

    setSteps(steps) {
      if (Array.isArray(steps) && steps.length > 0) {
        this.steps = steps;
        if (this._currentStep >= this.steps.length) {
          this._currentStep = 0;
        }
      }
    }

    setKitMode(enabled) {
      this.kitMode = !!enabled;
    }

    setActiveSlot(slot) {
      this.activeSlot = (slot || 0) >>> 0;
    }

    isRunning() {
      return this._running;
    }

    getCurrentStep() {
      return this._currentStep;
    }

    start(audioCtx) {
      if (audioCtx) this._audioCtx = audioCtx;
      if (this._running) return;
      this._running = true;
      this._currentStep = 0;
      this._nextStepTime = this._now() + 0.015;
      this._schedulerTick();
      this._timerId = setInterval(() => this._schedulerTick(), this.lookaheadMs);
    }

    stop() {
      this._running = false;
      if (this._timerId !== null) {
        clearInterval(this._timerId);
        this._timerId = null;
      }
      for (const id of this._uiTimers) {
        clearTimeout(id);
      }
      this._uiTimers.clear();
      if (this.onStepHighlight) {
        this.onStepHighlight(-1);
      }
    }

    /**
     * Advance scheduling window up to `now + scheduleAheadTime`.
     * Exposed so tests can also drive it synchronously with a mock clock.
     */
    _schedulerTick() {
      if (!this._running) return;
      const now = this._now();
      const horizon = now + this.scheduleAheadTime;

      let safety = 0;
      while (this._nextStepTime < horizon && safety < 64) {
        safety++;
        const stepIdx = this._currentStep;
        const stepDur = this._sixteenthDuration();
        const swingOffset = (stepIdx % 2 === 1) ? this.swing * stepDur : 0;
        const audioTime = this._nextStepTime + swingOffset;

        this._scheduleStep(stepIdx, audioTime, stepDur, now);

        this._nextStepTime += stepDur;
        this._currentStep = (this._currentStep + 1) % this.steps.length;
      }
    }

    _scheduleStep(stepIdx, audioTime, stepDur, now) {
      // Visual highlight synced to audioTime
      if (this.onStepHighlight) {
        const delayMs = Math.max(0, Math.round((audioTime - now) * 1000));
        if (delayMs === 0) {
          this.onStepHighlight(stepIdx);
        } else {
          const id = setTimeout(() => {
            this._uiTimers.delete(id);
            if (this._running && this.onStepHighlight) {
              this.onStepHighlight(stepIdx);
            }
          }, delayMs);
          this._uiTimers.add(id);
        }
      }

      const rawStep = this.steps[stepIdx];
      if (!rawStep) return;

      // Support either a single step object or an array of simultaneous kit-lane step objects
      const lanes = Array.isArray(rawStep) ? rawStep : [rawStep];
      for (let i = 0; i < lanes.length; i++) {
        const step = lanes[i];
        if (!step) continue;
        const vel = typeof step.vel === 'number' ? step.vel : 0;
        if (vel <= 0) continue;

        const prob = typeof step.prob === 'number' ? clamp(step.prob, 0, 1) : 1.0;
        if (prob < 1.0 && this._rng() > prob) continue;

        const resolvedSlot = this.kitMode
          ? ((typeof step.slot === 'number' ? step.slot : this.activeSlot) >>> 0)
          : this.activeSlot;

        const effStep = {
          vel,
          pos: typeof step.pos === 'number' ? clamp(step.pos, 0, 1) : 0.35,
          noteOff: !!step.noteOff,
          flam: !!step.flam,
          prob,
          slot: resolvedSlot,
          note: step.note,
        };

        if (this.onTrigger) {
          if (effStep.flam) {
            const flamTime = Math.max(now, audioTime - 0.022);
            const flamDelay = Math.max(0, flamTime - now);
            const flamStep = {
              ...effStep,
              vel: vel > 1 ? Math.max(1, Math.round(vel * 0.55)) : clamp(vel * 0.55, 0.05, 1),
              pos: clamp(effStep.pos + 0.08, 0, 1),
            };
            this.onTrigger(stepIdx, flamStep, flamTime, flamDelay, { isFlam: true, slot: resolvedSlot });
          }

          const delaySec = Math.max(0, audioTime - now);
          this.onTrigger(stepIdx, effStep, audioTime, delaySec, { isFlam: false, slot: resolvedSlot });
        }

        if (effStep.noteOff && this.onNoteOff) {
          const offTime = audioTime + stepDur * 0.72;
          const offDelay = Math.max(0, offTime - now);
          this.onNoteOff(stepIdx, effStep, offTime, offDelay);
        }
      }
    }
  }

  /* ========================================================================
     3. PATCH HISTORY (60-Snapshot Debounced Undo / Redo Stack)
     ======================================================================== */
  class PatchHistory {
    constructor(opts) {
      const cfg = opts || {};
      this.maxSize = typeof cfg.maxSize === 'number' ? Math.max(2, cfg.maxSize) : 60;
      this.debounceMs = typeof cfg.debounceMs === 'number' ? Math.max(0, cfg.debounceMs) : 220;
      this._undoStack = [];
      this._redoStack = [];
      this._timer = null;
      this._pendingJson = null;
    }

    _serialize(patch) {
      return JSON.stringify(patch);
    }

    _commitJson(json) {
      if (!json) return;
      const top = this._undoStack.length > 0 ? this._undoStack[this._undoStack.length - 1] : null;
      if (top === json) return;
      this._undoStack.push(json);
      if (this._undoStack.length > this.maxSize) {
        this._undoStack.shift();
      }
      this._redoStack.length = 0;
    }

    /**
     * Debounced snapshot push. Pass `{ immediate: true }` for discrete edits (load/morph/mutate).
     */
    push(patch, opts) {
      if (!patch || typeof patch !== 'object') return;
      const json = this._serialize(patch);
      const immediate = !!(opts && opts.immediate) || this.debounceMs === 0;

      if (immediate) {
        this.flush();
        this._commitJson(json);
        return;
      }

      // If starting a new edit burst, commit immediately if stack is empty so the pre-edit state isn't lost
      if (this._undoStack.length === 0 && this._pendingJson === null) {
        this._commitJson(json);
        return;
      }

      this._pendingJson = json;
      if (this._timer !== null) {
        clearTimeout(this._timer);
      }
      this._timer = setTimeout(() => {
        this._timer = null;
        const p = this._pendingJson;
        this._pendingJson = null;
        this._commitJson(p);
      }, this.debounceMs);
    }

    pushImmediate(patch) {
      this.push(patch, { immediate: true });
    }

    flush() {
      if (this._timer !== null) {
        clearTimeout(this._timer);
        this._timer = null;
      }
      if (this._pendingJson !== null) {
        const p = this._pendingJson;
        this._pendingJson = null;
        this._commitJson(p);
      }
    }

    canUndo() {
      return this._undoStack.length > 0 || this._pendingJson !== null;
    }

    canRedo() {
      return this._redoStack.length > 0;
    }

    undo(currentPatch) {
      this.flush();
      if (this._undoStack.length === 0) return null;

      const curJson = currentPatch ? this._serialize(currentPatch) : null;
      let prevJson = this._undoStack.pop();

      // If the top of undoStack is identical to currentPatch, step one further back
      if (curJson !== null && prevJson === curJson) {
        if (this._undoStack.length === 0) {
          this._undoStack.push(prevJson);
          return null;
        }
        this._redoStack.push(curJson);
        prevJson = this._undoStack.pop();
      } else if (curJson !== null) {
        this._redoStack.push(curJson);
      }

      if (this._redoStack.length > this.maxSize) {
        this._redoStack.shift();
      }
      return JSON.parse(prevJson);
    }

    redo(currentPatch) {
      this.flush();
      if (this._redoStack.length === 0) return null;

      const curJson = currentPatch ? this._serialize(currentPatch) : null;
      const nextJson = this._redoStack.pop();
      if (curJson !== null) {
        const top = this._undoStack.length > 0 ? this._undoStack[this._undoStack.length - 1] : null;
        if (top !== curJson) {
          this._undoStack.push(curJson);
          if (this._undoStack.length > this.maxSize) {
            this._undoStack.shift();
          }
        }
      }
      return JSON.parse(nextJson);
    }

    clear() {
      if (this._timer !== null) {
        clearTimeout(this._timer);
        this._timer = null;
      }
      this._pendingJson = null;
      this._undoStack.length = 0;
      this._redoStack.length = 0;
    }

    reset(initialPatch) {
      this.clear();
      if (initialPatch) {
        this._commitJson(this._serialize(initialPatch));
      }
    }

    size() {
      return { undo: this._undoStack.length, redo: this._redoStack.length };
    }
  }

  /* ========================================================================
     4. PATCH MORPHING & CONSTRAINED MUSICAL MUTATION
     ======================================================================== */
  const LOG_PARAM_KEYS = new Set([
    'noiseCutoff', 'selBandFreq', 'resMainPitch', 'resMainLp', 'resMainHp',
    'fpBodyCut', 'fpHighFreq', 'impPitch', 'impPitchEnv', 'noiseHpfHz',
    'impDecay', 'impAttack', 'noiseAttack', 'noiseDecay',
  ]);

  const INT_PARAM_KEYS = new Set(['impFmSeed', 'fpTimbre', 'keyTrackOffset']);

  function interpValue(key, a, b, t) {
    if (!Number.isFinite(a) || !Number.isFinite(b)) {
      return t < 0.5 ? a : b;
    }
    let val;
    if (LOG_PARAM_KEYS.has(key) && a > 0 && b > 0) {
      val = a * Math.pow(b / a, t);
    } else {
      val = lerp(a, b, t);
    }
    return INT_PARAM_KEYS.has(key) ? Math.round(val) : val;
  }

  /**
   * Smoothly interpolate between two UI patches (`t` in `0..1`),
   * using log-frequency interpolation for Hz/time parameters, modal bands,
   * room parameters, and macro curves.
   */
  function morphPatches(patchA, patchB, t) {
    const k = clamp(Number(t), 0, 1);
    if (!patchA) return deepClone(patchB);
    if (!patchB) return deepClone(patchA);

    const out = deepClone(k < 0.5 ? patchA : patchB);
    ensurePatchShape(out);

    // 1. Params
    const pA = patchA.params || {};
    const pB = patchB.params || {};
    const keys = new Set([...Object.keys(pA), ...Object.keys(pB)]);
    for (const key of keys) {
      const a = pA[key];
      const b = pB[key];
      if (typeof a === 'number' && typeof b === 'number') {
        out.params[key] = interpValue(key, a, b, k);
      } else {
        out.params[key] = k < 0.5 ? (a !== undefined ? a : b) : (b !== undefined ? b : a);
      }
    }

    // 2. Modal Bands (log-frequency + linear fb/imp/noise)
    const bA = Array.isArray(patchA.bands) ? patchA.bands : [];
    const bB = Array.isArray(patchB.bands) ? patchB.bands : [];
    for (let i = 0; i < 4; i++) {
      const ba = bA[i] || out.bands[i];
      const bb = bB[i] || out.bands[i];
      const freqA = Math.max(20, ba.freq || 200);
      const freqB = Math.max(20, bb.freq || 200);
      out.bands[i] = {
        freq: clamp(freqA * Math.pow(freqB / freqA, k), 35, 12000),
        fb: clamp(lerp(ba.fb ?? 0.85, bb.fb ?? 0.85, k), 0.64, 0.995),
        imp: clamp(lerp(ba.imp ?? 0.5, bb.imp ?? 0.5, k), 0, 1),
        noise: clamp(lerp(ba.noise ?? 0.5, bb.noise ?? 0.5, k), 0, 1),
      };
    }

    // 3. Room
    const rA = patchA.room || out.room;
    const rB = patchB.room || out.room;
    out.room.index = clamp(Math.round(lerp(rA.index ?? 3, rB.index ?? 3, k)), 0, 11);
    out.room.x = clamp(lerp(rA.x ?? 0.5, rB.x ?? 0.5, k), 0, 1);
    out.room.y = clamp(lerp(rA.y ?? 0.34, rB.y ?? 0.34, k), 0, 1);
    out.room.level = clamp(lerp(rA.level ?? 0.82, rB.level ?? 0.82, k), 0, 1);
    if (Number.isFinite(rA.ambience) || Number.isFinite(rB.ambience)) {
      out.room.ambience = clamp(lerp(rA.ambience ?? rA.y ?? 0.34, rB.ambience ?? rB.y ?? 0.34, k), 0, 1);
    }
    if (Number.isFinite(rA.micPosition) || Number.isFinite(rB.micPosition)) {
      out.room.micPosition = clamp(lerp(rA.micPosition ?? 0.36, rB.micPosition ?? 0.36, k), 0, 1);
    }
    if (Number.isFinite(rA.micSpread) || Number.isFinite(rB.micSpread)) {
      out.room.micSpread = clamp(lerp(rA.micSpread ?? 0.45, rB.micSpread ?? 0.45, k), 0, 1);
    }
    out.room.on = k < 0.5 ? rA.on !== false : rB.on !== false;
    out.room.absorption = k < 0.5 ? (rA.absorption || 'Med') : (rB.absorption || 'Med');

    // 4. Global numeric fields
    const gA = patchA.global || out.global;
    const gB = patchB.global || out.global;
    out.global.randomVelocity = clamp(lerp(gA.randomVelocity ?? 0.08, gB.randomVelocity ?? 0.08, k), 0, 1);
    out.global.legatoVelocity = clamp(lerp(gA.legatoVelocity ?? 0.65, gB.legatoVelocity ?? 0.65, k), 0, 1);
    out.global.noteReleaseAmt = clamp(lerp(gA.noteReleaseAmt ?? 0.35, gB.noteReleaseAmt ?? 0.35, k), 0, 1);

    // 5. Macros & macro curves
    const mA = Array.isArray(patchA.macros) ? patchA.macros : [];
    const mB = Array.isArray(patchB.macros) ? patchB.macros : [];
    for (let i = 0; i < 4; i++) {
      const ma = mA[i] || out.macros[i];
      const mb = mB[i] || out.macros[i];
      const om = out.macros[i];
      om.val = clamp(lerp(ma.val ?? 0.5, mb.val ?? 0.5, k), 0, 1);
      om.shape = clamp(lerp(ma.shape ?? 0, mb.shape ?? 0, k), -1, 1);
      om.sym = clamp(lerp(ma.sym ?? 0, mb.sym ?? 0, k), -1, 1);
      om.inMin = clamp(lerp(ma.inMin ?? 0, mb.inMin ?? 0, k), 0, 1);
      om.inMax = clamp(lerp(ma.inMax ?? 1, mb.inMax ?? 1, k), 0, 1);
      om.outMin = clamp(lerp(ma.outMin ?? 0, mb.outMin ?? 0, k), 0, 1);
      om.outMax = clamp(lerp(ma.outMax ?? 1, mb.outMax ?? 1, k), 0, 1);
      om.lfoDepth = clamp(lerp(ma.lfoDepth ?? 0.35, mb.lfoDepth ?? 0.35, k), 0, 1);
      om.lfoPhase = lerp(ma.lfoPhase ?? 0, mb.lfoPhase ?? 0, k);
      const rateA = Math.max(0.05, ma.lfoRate ?? 1.5);
      const rateB = Math.max(0.05, mb.lfoRate ?? 1.5);
      om.lfoRate = rateA * Math.pow(rateB / rateA, k);
      om.invert = k < 0.5 ? !!ma.invert : !!mb.invert;
      om.mode = k < 0.5 ? (ma.mode || 'CURVE') : (mb.mode || 'CURVE');
      om.enabled = k < 0.5 ? ma.enabled !== false : mb.enabled !== false;
    }

    // 6. Discrete muffler snap
    const muf = lerp(patchA.muffler ?? 0, patchB.muffler ?? 0, k);
    out.muffler = muf < 0.25 ? 0 : (muf < 0.75 ? 0.5 : 1);

    const nameA = patchA.name || 'A';
    const nameB = patchB.name || 'B';
    out.name = `${nameA} ↔ ${nameB} (${Math.round(k * 100)}%)`;
    return out;
  }

  // Constrained musical parameter ranges for mutatePatch
  const MUTATE_SPECS = {
    exciter: [
      { key: 'excImpulse', min: 0.15, max: 1.0 },
      { key: 'excNoise', min: 0.02, max: 1.0 },
      { key: 'excImpMix', min: 0.1, max: 0.95 },
      { key: 'excNoiseMix', min: 0.05, max: 0.95 },
      { key: 'excDelay', min: -12, max: 12 },
      { key: 'impDecay', min: 0.008, max: 0.38, log: true },
      { key: 'impAttack', min: 0.0005, max: 0.025, log: true },
      { key: 'impPitch', min: 40, max: 1200, log: true },
      { key: 'impPitchEnv', min: 40, max: 950, log: true },
      { key: 'impFmAmount', min: 0, max: 0.92 },
      { key: 'impFmSeed', min: 101, max: 120, int: true },
      { key: 'impTapsGain', min: 0, max: 0.95 },
      { key: 'impTapsSpread', min: 0, max: 0.9 },
      { key: 'impMidLows', min: 0, max: 12 },
      { key: 'impShape', min: 0.05, max: 0.9 },
      { key: 'noiseDensity', min: 0.15, max: 1.0 },
      { key: 'noiseAttack', min: 0.001, max: 0.09, log: true },
      { key: 'noiseDecay', min: 0.02, max: 1.25, log: true },
      { key: 'noiseSustain', min: 0, max: 0.45 },
      { key: 'noiseLpfEnergy', min: 0, max: 1 },
      { key: 'noiseEnvAmt', min: 0, max: 1 },
      { key: 'noiseCutoff', min: 450, max: 15000, log: true },
      { key: 'noiseReso', min: 0.5, max: 6.5 },
      { key: 'noiseMidLows', min: 0, max: 12 },
      { key: 'noiseShape', min: 0.05, max: 0.9 },
      { key: 'strikePosition', min: 0.05, max: 0.95, optional: true },
      { key: 'snareWireAmount', min: 0, max: 1, optional: true },
      { key: 'snareWireTension', min: 0.1, max: 0.95, optional: true },
    ],
    modals: [
      { key: 'energyPitch12', min: -0.6, max: 0.65 },
      { key: 'energyPitch34', min: -0.5, max: 0.55 },
      { key: 'modalGeometry', min: 0, max: 1, optional: true },
      { key: 'overtoneAmount', min: 0, max: 1, optional: true },
    ],
    resonators: [
      { key: 'resDryAdjust', min: 0.65, max: 1.55 },
      { key: 'resModalSends', min: 0.1, max: 1.0 },
      { key: 'resResModal', min: 0.05, max: 0.95 },
      { key: 'resMainPitch', min: 42, max: 1800, log: true },
      { key: 'resMainFb', min: 0.2, max: 0.95 },
      { key: 'resMainLp', min: 800, max: 16500, log: true },
      { key: 'resMainHp', min: 25, max: 1200, log: true },
      { key: 'resHarmRatio', min: 0.4, max: 2.8 },
      { key: 'resHarmMix', min: 0, max: 0.88 },
      { key: 'resMat1Ratio', min: 0.4, max: 2.8 },
      { key: 'resMat1Rot', min: 0, max: Math.PI },
      { key: 'resMat2Ratio', min: 0.4, max: 2.8 },
      { key: 'resMat2Rot', min: 0, max: Math.PI },
      { key: 'resModPitch', min: -0.6, max: 0.6 },
      { key: 'resModEnergy', min: 0, max: 0.85 },
      { key: 'resModM1Rot', min: 0, max: 0.55 },
      { key: 'resModNoise', min: 0, max: 0.8 },
      { key: 'resDiffDetune', min: 0, max: 0.92 },
      { key: 'resDiffDecay', min: 0.12, max: 0.94 },
      { key: 'resDiffTimbre', min: 0.05, max: 0.95 },
      { key: 'resCombRatio', min: 0.35, max: 3.5 },
      { key: 'resCombAmt', min: 0, max: 0.82 },
      { key: 'm6Resonance', min: 0.15, max: 0.88 },
      { key: 'm7Timbre', min: 0.15, max: 0.88 },
    ],
    finalProc: [
      { key: 'fpBodyCut', min: 55, max: 650, log: true },
      { key: 'fpBodyGain', min: -6, max: 9 },
      { key: 'fpHighFreq', min: 2000, max: 11500, log: true },
      { key: 'fpHighGain', min: -5, max: 8 },
      { key: 'fpTimbre', min: 1, max: 12, int: true },
      { key: 'fpComp', min: 0.1, max: 0.82 },
    ],
  };

  function perturbSpec(val, spec, amt, rng) {
    // Triangular distribution in [-1, 1] for musical centered drift
    const delta = (rng() + rng() - 1) * amt;
    if (spec.log) {
      const n = invLogScale(val, spec.min, spec.max);
      const next = logScale(clamp(n + delta * 0.65, 0, 1), spec.min, spec.max);
      return spec.int ? Math.round(next) : next;
    }
    const span = spec.max - spec.min;
    const next = clamp(val + delta * span, spec.min, spec.max);
    return spec.int ? Math.round(next) : next;
  }

  /**
   * Constrained musical mutation (`amount` clamped to `0.05..0.50`) respecting
   * section locks `{ exciter, modals, resonators, finalProc, room }`.
   */
  function mutatePatch(patch, amount, locks, rng) {
    const amt = clamp(typeof amount === 'number' ? amount : 0.20, 0.05, 0.50);
    const lk = locks || {};
    const rand = typeof rng === 'function' ? rng : Math.random;

    const out = deepClone(patch || {});
    ensurePatchShape(out);

    const sections = ['exciter', 'modals', 'resonators', 'finalProc'];
    for (let s = 0; s < sections.length; s++) {
      const sec = sections[s];
      if (lk[sec]) continue;
      const specs = MUTATE_SPECS[sec];
      for (let i = 0; i < specs.length; i++) {
        const sp = specs[i];
        if (sp.optional && !Number.isFinite(out.params[sp.key])) continue;
        const cur = Number.isFinite(out.params[sp.key])
          ? out.params[sp.key]
          : (sp.min + sp.max) * 0.5;
        out.params[sp.key] = perturbSpec(cur, sp, amt, rand);
      }
    }

    if (!lk.modals) {
      for (let i = 0; i < out.bands.length; i++) {
        const b = out.bands[i];
        const freqDrift = (rand() + rand() - 1) * amt * 0.45;
        b.freq = clamp(b.freq * Math.pow(2, freqDrift), 35, 11500);
        b.fb = clamp(b.fb + (rand() + rand() - 1) * amt * 0.14, 0.66, 0.985);
        b.imp = clamp(b.imp + (rand() + rand() - 1) * amt * 0.65, 0.05, 1.0);
        b.noise = clamp(b.noise + (rand() + rand() - 1) * amt * 0.65, 0.02, 1.0);
      }
    }

    if (!lk.room) {
      const idxStep = Math.round((rand() + rand() - 1) * amt * 6);
      out.room.index = clamp((out.room.index ?? 3) + idxStep, 0, 11);
      out.room.x = clamp((out.room.x ?? 0.5) + (rand() + rand() - 1) * amt * 0.5, 0.08, 0.92);
      out.room.y = clamp((out.room.y ?? 0.34) + (rand() + rand() - 1) * amt * 0.5, 0.08, 0.86);
      if (Number.isFinite(out.room.ambience)) {
        out.room.ambience = clamp(out.room.ambience + (rand() + rand() - 1) * amt * 0.5, 0, 1);
      }
    }

    const baseName = String(patch && patch.name ? patch.name : 'Patch').replace(/\s*\*mut$/i, '');
    out.name = `${baseName} *mut`;
    return out;
  }

  /* ========================================================================
     5. OFFLINE EXPORTER (WAV, WASM Render, Pure-JS ZIP + SFZ, SMF MIDI)
     ======================================================================== */
  // Standard IEEE 802.3 CRC-32 lookup table
  const CRC32_TABLE = (function () {
    const tbl = new Uint32Array(256);
    for (let i = 0; i < 256; i++) {
      let c = i;
      for (let k = 0; k < 8; k++) {
        c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
      }
      tbl[i] = c >>> 0;
    }
    return tbl;
  })();

  function crc32(bytes) {
    let c = 0xffffffff;
    for (let i = 0; i < bytes.length; i++) {
      c = CRC32_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
    }
    return (c ^ 0xffffffff) >>> 0;
  }

  function encodeUtf8(str) {
    if (typeof TextEncoder !== 'undefined') {
      return new TextEncoder().encode(str);
    }
    const out = [];
    for (let i = 0; i < str.length; i++) {
      let code = str.charCodeAt(i);
      if (code < 0x80) {
        out.push(code);
      } else if (code < 0x800) {
        out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else {
        out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
      }
    }
    return new Uint8Array(out);
  }

  /**
   * Pure-JS uncompressed (Store, method 0) ZIP archive writer with valid IEEE CRC-32.
   * entries: Array<{ name: string, data: Uint8Array | string }>
   * Returns Uint8Array.
   */
  function buildZipStore(entries) {
    const now = new Date();
    const dosTime = ((now.getHours() & 0x1f) << 11) |
      ((now.getMinutes() & 0x3f) << 5) |
      ((now.getSeconds() >> 1) & 0x1f);
    const dosDate = (((Math.max(1980, now.getFullYear()) - 1980) & 0x7f) << 9) |
      (((now.getMonth() + 1) & 0x0f) << 5) |
      (now.getDate() & 0x1f);

    const prepared = [];
    let localTotal = 0;
    let cdTotal = 0;

    for (let i = 0; i < entries.length; i++) {
      const e = entries[i];
      const nameBytes = encodeUtf8(String(e.name));
      const dataBytes = e.data instanceof Uint8Array
        ? e.data
        : (typeof e.data === 'string' ? encodeUtf8(e.data) : new Uint8Array(e.data));
      const crc = crc32(dataBytes);
      const offset = localTotal;
      localTotal += 30 + nameBytes.length + dataBytes.length;
      cdTotal += 46 + nameBytes.length;
      prepared.push({ nameBytes, dataBytes, crc, offset });
    }

    const totalLen = localTotal + cdTotal + 22;
    const out = new Uint8Array(totalLen);
    const view = new DataView(out.buffer);
    let pos = 0;

    // 1. Local file headers + raw file data
    for (let i = 0; i < prepared.length; i++) {
      const p = prepared[i];
      view.setUint32(pos, 0x04034b50, true);      // Local file header signature
      view.setUint16(pos + 4, 20, true);          // Version needed (2.0)
      view.setUint16(pos + 6, 0x0800, true);      // UTF-8 filename flag
      view.setUint16(pos + 8, 0, true);           // Compression method 0 (Store)
      view.setUint16(pos + 10, dosTime, true);
      view.setUint16(pos + 12, dosDate, true);
      view.setUint32(pos + 14, p.crc, true);
      view.setUint32(pos + 18, p.dataBytes.length, true);
      view.setUint32(pos + 22, p.dataBytes.length, true);
      view.setUint16(pos + 26, p.nameBytes.length, true);
      view.setUint16(pos + 28, 0, true);          // Extra field length
      pos += 30;
      out.set(p.nameBytes, pos);
      pos += p.nameBytes.length;
      out.set(p.dataBytes, pos);
      pos += p.dataBytes.length;
    }

    const cdOffset = pos;

    // 2. Central directory headers
    for (let i = 0; i < prepared.length; i++) {
      const p = prepared[i];
      view.setUint32(pos, 0x02014b50, true);      // Central directory signature
      view.setUint16(pos + 4, 20, true);          // Version made by
      view.setUint16(pos + 6, 20, true);          // Version needed
      view.setUint16(pos + 8, 0x0800, true);      // UTF-8 filename flag
      view.setUint16(pos + 10, 0, true);          // Compression method 0 (Store)
      view.setUint16(pos + 12, dosTime, true);
      view.setUint16(pos + 14, dosDate, true);
      view.setUint32(pos + 16, p.crc, true);
      view.setUint32(pos + 20, p.dataBytes.length, true);
      view.setUint32(pos + 24, p.dataBytes.length, true);
      view.setUint16(pos + 28, p.nameBytes.length, true);
      view.setUint16(pos + 30, 0, true);          // Extra length
      view.setUint16(pos + 32, 0, true);          // Comment length
      view.setUint16(pos + 34, 0, true);          // Disk number start
      view.setUint16(pos + 36, 0, true);          // Internal file attrs
      view.setUint32(pos + 38, 0, true);          // External file attrs
      view.setUint32(pos + 42, p.offset, true);   // Relative offset of local header
      pos += 46;
      out.set(p.nameBytes, pos);
      pos += p.nameBytes.length;
    }

    // 3. End of Central Directory record
    view.setUint32(pos, 0x06054b50, true);
    view.setUint16(pos + 4, 0, true);
    view.setUint16(pos + 6, 0, true);
    view.setUint16(pos + 8, prepared.length, true);
    view.setUint16(pos + 10, prepared.length, true);
    view.setUint32(pos + 12, cdTotal, true);
    view.setUint32(pos + 16, cdOffset, true);
    view.setUint16(pos + 20, 0, true);

    return out;
  }

  function triggerDownload(blob, filename) {
    if (typeof document === 'undefined' || typeof URL === 'undefined' || !URL.createObjectURL) {
      return false;
    }
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.style.display = 'none';
    document.body.appendChild(a);
    a.click();
    setTimeout(() => {
      try {
        document.body.removeChild(a);
        URL.revokeObjectURL(url);
      } catch (_) {}
    }, 1000);
    return true;
  }

  function encodeWav16StereoBytes(leftF32, rightF32, sampleRate) {
    const sr = Math.round(sampleRate || 48000);
    const left = leftF32 || new Float32Array(0);
    const right = rightF32 || left;
    const frames = Math.min(left.length, right.length);
    const dataBytes = frames * 4; // 2 channels * 2 bytes
    const buf = new ArrayBuffer(44 + dataBytes);
    const view = new DataView(buf);

    // RIFF header
    view.setUint32(0, 0x52494646, false); // "RIFF"
    view.setUint32(4, 36 + dataBytes, true);
    view.setUint32(8, 0x57415645, false); // "WAVE"

    // fmt chunk
    view.setUint32(12, 0x666d7420, false); // "fmt "
    view.setUint32(16, 16, true);          // PCM chunk size
    view.setUint16(20, 1, true);           // AudioFormat = 1 (PCM)
    view.setUint16(22, 2, true);           // NumChannels = 2
    view.setUint32(24, sr, true);          // SampleRate
    view.setUint32(28, sr * 4, true);      // ByteRate
    view.setUint16(32, 4, true);           // BlockAlign
    view.setUint16(34, 16, true);          // BitsPerSample

    // data chunk
    view.setUint32(36, 0x64617461, false); // "data"
    view.setUint32(40, dataBytes, true);

    let offset = 44;
    for (let i = 0; i < frames; i++) {
      const sL = clamp(left[i], -1, 1);
      const sR = clamp(right[i], -1, 1);
      const iL = sL < 0 ? Math.max(-32768, Math.round(sL * 32768)) : Math.min(32767, Math.round(sL * 32767));
      const iR = sR < 0 ? Math.max(-32768, Math.round(sR * 32768)) : Math.min(32767, Math.round(sR * 32767));
      view.setInt16(offset, iL, true);
      view.setInt16(offset + 2, iR, true);
      offset += 4;
    }

    return new Uint8Array(buf);
  }

  function encodeWav16Stereo(leftF32, rightF32, sampleRate) {
    const bytes = encodeWav16StereoBytes(leftF32, rightF32, sampleRate);
    return new Blob([bytes], { type: 'audio/wav' });
  }

  /**
   * Instantiate an isolated WebAssembly.Instance of `klank.wasm`, apply all controls
   * from `patch`, trigger `klank_note_on`, and render stereo PCM offline at 48 kHz.
   */
  async function renderOfflineWasm(wasmBytes, patch, opts) {
    const cfg = opts || {};
    const sampleRate = cfg.sampleRate || 48000;
    const durationSec = clamp(cfg.durationSec || 2.0, 0.05, 30.0);
    const note = (cfg.note !== undefined ? cfg.note : 60) & 127;
    const vel = clamp(cfg.vel !== undefined ? cfg.vel : 110, 1, 127) | 0;
    const strikePos = (typeof cfg.strikePos === 'number' && Number.isFinite(cfg.strikePos))
      ? Math.fround(cfg.strikePos)
      : -1.0;
    const slot = (cfg.slot || 0) >>> 0;

    let instance;
    if (wasmBytes instanceof WebAssembly.Module) {
      instance = await WebAssembly.instantiate(wasmBytes, {});
    } else if (wasmBytes) {
      const res = await WebAssembly.instantiate(wasmBytes, {});
      instance = res.instance;
    } else {
      throw new Error('renderOfflineWasm requires wasmBytes or WebAssembly.Module');
    }

    const exp = instance.exports;
    if (typeof exp.klank_init !== 'function' || typeof exp.klank_render !== 'function') {
      throw new Error('WASM binary missing klank_init / klank_render exports');
    }

    exp.klank_init(sampleRate);
    if (typeof exp.klank_set_kit_mode === 'function') exp.klank_set_kit_mode(0);
    if (typeof exp.klank_set_active_slot === 'function') exp.klank_set_active_slot(slot);

    const presetIdx = Number.isFinite(cfg.presetIndex)
      ? cfg.presetIndex
      : (patch && Number.isFinite(patch.presetIndex) ? patch.presetIndex : null);
    if (presetIdx !== null && typeof exp.klank_load_preset === 'function') {
      exp.klank_load_preset(slot, presetIdx >>> 0);
    }

    if (patch && typeof exp.klank_set_control === 'function') {
      const pairs = patchToControlPairs(patch);
      for (let i = 0; i < pairs.length; i++) {
        exp.klank_set_control(slot, pairs[i][0], Math.fround(pairs[i][1]));
      }
    }

    if (patch && Array.isArray(patch.macros) && typeof exp.klank_set_macro_curve === 'function') {
      for (let m = 0; m < Math.min(4, patch.macros.length); m++) {
        const mc = patch.macros[m];
        if (!mc) continue;
        exp.klank_set_macro_curve(
          slot, m,
          Math.fround(mc.shape || 0),
          Math.fround(clamp(0.5 + (mc.sym || 0) * 0.5, 0, 1)),
          Math.fround(mc.inMin !== undefined ? mc.inMin : 0),
          Math.fround(mc.inMax !== undefined ? mc.inMax : 1),
          Math.fround(mc.outMin !== undefined ? mc.outMin : 0),
          Math.fround(mc.outMax !== undefined ? mc.outMax : 1),
          mc.invert ? 1 : 0,
          mc.mode === 'LFO' && mc.enabled ? 1 : 0,
          Math.fround(mc.lfoRate !== undefined ? mc.lfoRate : 1.5),
          Math.fround(mc.lfoDepth !== undefined ? mc.lfoDepth : 0)
        );
      }
    }

    if (cfg.wear && typeof exp.klank_set_wear === 'function') {
      exp.klank_set_wear(slot, Math.fround(cfg.wear.amount || 0), (cfg.wear.seed || 0) >>> 0);
    }

    const totalSamples = Math.max(128, Math.round(durationSec * sampleRate));
    const releaseSample = (typeof cfg.releaseAtSec === 'number' && cfg.releaseAtSec > 0)
      ? Math.round(cfg.releaseAtSec * sampleRate)
      : -1;
    let released = false;

    const left = new Float32Array(totalSamples);
    const right = new Float32Array(totalSamples);
    const ptrL = exp.klank_out_l_ptr() >>> 0;
    const ptrR = exp.klank_out_r_ptr() >>> 0;

    exp.klank_note_on(slot, note, vel, strikePos);

    let offset = 0;
    let peak = 0;
    let memBuf = null;
    let outL = null;
    let outR = null;

    while (offset < totalSamples) {
      let chunk = Math.min(128, totalSamples - offset);
      if (releaseSample >= 0 && !released && offset + chunk > releaseSample) {
        if (releaseSample > offset) {
          chunk = releaseSample - offset;
        } else {
          if (typeof exp.klank_note_off === 'function') {
            exp.klank_note_off(slot, note);
          }
          released = true;
        }
      }

      exp.klank_render(chunk);
      if (exp.memory.buffer !== memBuf) {
        memBuf = exp.memory.buffer;
        outL = new Float32Array(memBuf, ptrL, 128);
        outR = new Float32Array(memBuf, ptrR, 128);
      }

      for (let i = 0; i < chunk; i++) {
        const l = outL[i];
        const r = outR[i];
        left[offset + i] = l;
        right[offset + i] = r;
        const aL = Math.abs(l);
        const aR = Math.abs(r);
        if (aL > peak) peak = aL;
        if (aR > peak) peak = aR;
      }

      offset += chunk;
      if (releaseSample >= 0 && !released && offset >= releaseSample) {
        if (typeof exp.klank_note_off === 'function') {
          exp.klank_note_off(slot, note);
        }
        released = true;
      }
    }

    return { left, right, sampleRate, peak };
  }

  async function renderSamplePair(opts) {
    if (opts.wasmBytes) {
      return await renderOfflineWasm(opts.wasmBytes, opts.patch, opts);
    }
    if (typeof opts.fallbackRenderFn === 'function') {
      const res = await opts.fallbackRenderFn(opts);
      if (res && typeof res.getChannelData === 'function') {
        const l = res.getChannelData(0);
        const r = res.numberOfChannels > 1 ? res.getChannelData(1) : l;
        return { left: l, right: r, sampleRate: res.sampleRate || (opts.sampleRate || 48000), peak: 1 };
      }
      if (res && res.left) {
        return {
          left: res.left,
          right: res.right || res.left,
          sampleRate: res.sampleRate || (opts.sampleRate || 48000),
          peak: res.peak || 1,
        };
      }
    }
    throw new Error('Provide wasmBytes or fallbackRenderFn to render offline audio');
  }

  async function exportWavOneShot(opts) {
    const cfg = opts || {};
    const rendered = await renderSamplePair(cfg);
    const bytes = encodeWav16StereoBytes(rendered.left, rendered.right, rendered.sampleRate);
    const blob = new Blob([bytes], { type: 'audio/wav' });
    const rawBase = cfg.filename
      ? sanitizeFilename(cfg.filename)
      : `klank_${sanitizeFilename((cfg.patch && cfg.patch.name) || 'oneshot').toLowerCase()}`;
    const filename = rawBase.toLowerCase().endsWith('.wav') ? rawBase : (rawBase + '.wav');
    if (cfg.download !== false) {
      triggerDownload(blob, filename);
    }
    return { blob, bytes, filename, sampleRate: rendered.sampleRate, peak: rendered.peak };
  }

  /**
   * Generate a multi-velocity / round-robin SFZ instrument pack and package
   * all WAV files + `<name>.sfz` into a downloadable uncompressed `.zip` archive.
   */
  async function exportSfzPack(opts) {
    const cfg = opts || {};
    const slug = sanitizeFilename(cfg.name || (cfg.patch && cfg.patch.name) || 'instrument').toLowerCase();
    const safeName = slug.startsWith('klank_') ? slug : `klank_${slug}`;
    const velocities = Array.isArray(cfg.velocities) && cfg.velocities.length > 0
      ? cfg.velocities.map((v) => clamp(Math.round(v), 1, 127)).sort((a, b) => a - b)
      : [45, 78, 105, 127];
    const roundRobins = clamp(Math.round(cfg.roundRobins || 2), 1, 8);
    const durationSec = clamp(cfg.durationSec || 2.0, 0.1, 20.0);
    const sampleRate = cfg.sampleRate || 48000;
    const note = (cfg.note !== undefined ? cfg.note : 60) & 127;
    const baseStrikePos = typeof cfg.strikePos === 'number' ? cfg.strikePos : -1;

    const sfzLines = [
      `// Klank SFZ Pack`,
      `// Instrument: ${cfg.name || (cfg.patch && cfg.patch.name) || safeName}`,
      `// Sample Rate: ${sampleRate} Hz | Velocities: ${velocities.join(', ')} | Round-Robins: ${roundRobins}`,
      '',
      '<control>',
      'default_path=samples/',
      '',
      '<global>',
      'loop_mode=one_shot',
      'ampeg_release=0.35',
      `pitch_keycenter=${note}`,
      '',
    ];

    const zipEntries = [];
    let prevHi = 0;

    for (let vIdx = 0; vIdx < velocities.length; vIdx++) {
      const vel = velocities[vIdx];
      const lovel = prevHi + 1;
      const hivel = (vIdx === velocities.length - 1) ? 127 : vel;
      prevHi = hivel;

      sfzLines.push(`<group> lovel=${lovel} hivel=${hivel}`);

      for (let rr = 1; rr <= roundRobins; rr++) {
        const rrPos = baseStrikePos >= 0
          ? clamp(baseStrikePos + ((rr - 1) - (roundRobins - 1) * 0.5) * 0.035, 0, 1)
          : -1;
        const rendered = await renderSamplePair({
          wasmBytes: cfg.wasmBytes,
          fallbackRenderFn: cfg.fallbackRenderFn,
          patch: cfg.patch,
          note,
          vel,
          strikePos: rrPos,
          durationSec,
          sampleRate,
          presetIndex: cfg.presetIndex,
          wear: {
            amount: Math.max(0.08, getParam(cfg.patch, 'wearAmount', 0)),
            seed: (1000 + vIdx * 31 + rr * 97) >>> 0,
          },
        });

        const wavRel = `${safeName}_v${String(vel).padStart(3, '0')}_rr${rr}.wav`;
        const wavBytes = encodeWav16StereoBytes(rendered.left, rendered.right, rendered.sampleRate);
        zipEntries.push({ name: `samples/${wavRel}`, data: wavBytes });

        const seqClause = roundRobins > 1 ? ` seq_length=${roundRobins} seq_position=${rr}` : '';
        sfzLines.push(`<region>${seqClause} sample=${wavRel}`);
      }
      sfzLines.push('');
    }

    const sfzText = sfzLines.join('\n');
    zipEntries.unshift({ name: `${safeName}.sfz`, data: sfzText });

    const bytes = buildZipStore(zipEntries);
    const blob = new Blob([bytes], { type: 'application/zip' });
    const filename = `${safeName}.zip`;
    if (cfg.download !== false) {
      triggerDownload(blob, filename);
    }
    return {
      blob,
      bytes,
      sfzText,
      filename,
      sampleCount: velocities.length * roundRobins,
    };
  }

  /* --- Pure-JS SMF Format 0 MIDI Encoder --- */
  function writeVlq(out, value) {
    let v = Math.max(0, value >>> 0);
    const stack = [v & 0x7f];
    v >>>= 7;
    while (v > 0) {
      stack.push((v & 0x7f) | 0x80);
      v >>>= 7;
    }
    for (let i = stack.length - 1; i >= 0; i--) {
      out.push(stack[i]);
    }
  }

  function encodeMidiPatternBytes(steps, bpm, swing, baseNote, name, opts) {
    const cfg = opts || {};
    const ppq = 480;
    const stepTicks = ppq / 4; // 120 ticks per 16th note
    const safeBpm = clamp(Number(bpm) || 116, 40, 240);
    const safeSwing = clamp(Number(swing) || 0, 0, 0.45);
    const rootNote = (baseNote !== undefined ? baseNote : 60) & 127;
    const channel = (cfg.channel || 0) & 0x0f;
    const bars = clamp(Math.round(cfg.bars || 1), 1, 16);
    const trackName = String(name || 'Klank Pattern');
    const stepList = Array.isArray(steps) ? steps : [];

    const events = [];
    let order = 0;
    function pushEvt(tick, bytes) {
      events.push({ tick: Math.max(0, Math.round(tick)), order: order++, bytes });
    }

    // Track Name Meta Event (0xFF 0x03)
    const nameBytes = encodeUtf8(trackName);
    pushEvt(0, [0xff, 0x03, nameBytes.length, ...nameBytes]);

    // Tempo Meta Event (0xFF 0x51 0x03 tt tt tt)
    const usPerQuarter = Math.round(60000000 / safeBpm);
    pushEvt(0, [
      0xff, 0x51, 0x03,
      (usPerQuarter >>> 16) & 0xff,
      (usPerQuarter >>> 8) & 0xff,
      usPerQuarter & 0xff,
    ]);

    // Time Signature 4/4 (0xFF 0x58 0x04 nn dd cc bb)
    pushEvt(0, [0xff, 0x58, 0x04, 0x04, 0x02, 0x18, 0x08]);

    const kitOffsets = [0, 2, 4, 5, 7, 9, 11, 12];
    const barTicks = Math.max(1, stepList.length) * stepTicks;

    for (let bar = 0; bar < bars; bar++) {
      const barBase = bar * barTicks;
      for (let i = 0; i < stepList.length; i++) {
        const raw = stepList[i];
        if (!raw) continue;
        const lanes = Array.isArray(raw) ? raw : [raw];
        const swingTicks = (i % 2 === 1) ? Math.round(safeSwing * stepTicks) : 0;
        const tickOn = barBase + i * stepTicks + swingTicks;

        for (let l = 0; l < lanes.length; l++) {
          const st = lanes[l];
          if (!st || !st.vel || st.vel <= 0) continue;

          const vel7 = st.vel <= 1
            ? clamp(Math.round(st.vel * 127), 1, 127)
            : clamp(Math.round(st.vel), 1, 127);

          let note = rootNote;
          if (typeof st.note === 'number') {
            note = st.note & 127;
          } else if (cfg.kitMode && typeof st.slot === 'number') {
            note = clamp(rootNote + (kitOffsets[st.slot % kitOffsets.length] || st.slot), 0, 127);
          }

          // Emit CC 88 (Strike Position) when present
          if (typeof st.pos === 'number') {
            const pos7 = clamp(Math.round(clamp(st.pos, 0, 1) * 127), 0, 127);
            pushEvt(tickOn, [0xb0 | channel, 88, pos7]);
          }

          // Optional flam grace hit 22 ticks before main hit
          if (st.flam) {
            const flamTick = Math.max(0, tickOn - 22);
            const flamVel = clamp(Math.round(vel7 * 0.55), 1, 127);
            pushEvt(flamTick, [0x90 | channel, note, flamVel]);
            pushEvt(flamTick + 18, [0x80 | channel, note, 64]);
          }

          const gateTicks = st.noteOff ? Math.round(stepTicks * 0.55) : Math.round(stepTicks * 0.85);
          pushEvt(tickOn, [0x90 | channel, note, vel7]);
          pushEvt(tickOn + gateTicks, [0x80 | channel, note, 64]);
        }
      }
    }

    events.sort((a, b) => (a.tick - b.tick) || (a.order - b.order));

    const track = [];
    let lastTick = 0;
    for (let i = 0; i < events.length; i++) {
      const ev = events[i];
      const delta = Math.max(0, ev.tick - lastTick);
      lastTick = ev.tick;
      writeVlq(track, delta);
      for (let b = 0; b < ev.bytes.length; b++) {
        track.push(ev.bytes[b]);
      }
    }

    // End of Track (0xFF 0x2F 0x00)
    writeVlq(track, 0);
    track.push(0xff, 0x2f, 0x00);

    // Header (14 bytes) + MTrk header (8 bytes) + track bytes
    const totalBytes = 14 + 8 + track.length;
    const smf = new Uint8Array(totalBytes);
    const view = new DataView(smf.buffer);

    // "MThd"
    view.setUint32(0, 0x4d546864, false);
    view.setUint32(4, 6, false);
    view.setUint16(8, 0, false);   // Format 0
    view.setUint16(10, 1, false);  // 1 track
    view.setUint16(12, ppq, false);// Division (480 PPQ)

    // "MTrk"
    view.setUint32(14, 0x4d54726b, false);
    view.setUint32(18, track.length, false);
    for (let i = 0; i < track.length; i++) {
      smf[22 + i] = track[i];
    }

    return smf;
  }

  function exportMidiPattern(steps, bpm, swing, baseNote, name, opts) {
    const cfg = opts || {};
    const bytes = encodeMidiPatternBytes(steps, bpm, swing, baseNote, name, cfg);
    const blob = new Blob([bytes], { type: 'audio/midi' });
    const rawSlug = sanitizeFilename(name || 'pattern').toLowerCase();
    const base = rawSlug.startsWith('klank_') ? rawSlug : `klank_${rawSlug}`;
    const filename = base.toLowerCase().endsWith('.mid') ? base : (base + '.mid');
    if (cfg.download !== false) {
      triggerDownload(blob, filename);
    }
    return { blob, bytes, filename };
  }

  const OfflineExporter = {
    crc32,
    buildZipStore,
    encodeWav16StereoBytes,
    encodeWav16Stereo,
    renderOfflineWasm,
    exportWavOneShot,
    exportSfzPack,
    encodeMidiPatternBytes,
    exportMidiPattern,
  };

  /**
   * Read every factory sound and drum solo out of `klank.wasm`: the engine is the one place where
   * they are tuned and written, so the page shows and plays the same numbers.
   * Returns `{ snapshots, solos }`: one `Float32Array` of controls per preset, one score per solo.
   */
  async function readFactory(wasmBytes) {
    const { instance } = await WebAssembly.instantiate(wasmBytes, {});
    const exp = instance.exports;
    exp.klank_init(48000);
    const count = exp.klank_control_count() >>> 0;
    if (count !== KLANK_CONTROLS.length) {
      throw new Error('klank.wasm has ' + count + ' controls, the page expects ' + KLANK_CONTROLS.length);
    }
    const snapshots = KLANK_PRESETS.map((_, idx) => {
      exp.klank_load_preset(0, idx);
      return Float32Array.from({ length: count }, (_, i) => exp.klank_get_control(0, i));
    });
    const solos = Array.from({ length: exp.klank_solo_count() }, (_, idx) => {
      const len = exp.klank_solo_json(idx);
      return JSON.parse(new TextDecoder().decode(new Uint8Array(exp.memory.buffer, exp.klank_solo_json_ptr(), len)));
    });
    return { snapshots, solos };
  }

  /* ========================================================================
     PUBLIC API EXPORT
     ======================================================================== */
  const KlankTools = {
    KLANK_CONTROLS,
    KLANK_CONTROL_BY_ID,
    KLANK_CONTROL_BY_UI_KEY,
    KLANK_PRESETS,
    KLANK_PRESET_STRINGS,
    patchToControlPairs,
    applySnapshotToPatch,
    readFactory,
    LookaheadSequencer,
    PatchHistory,
    morphPatches,
    mutatePatch,
    OfflineExporter,
  };

  if (typeof root !== 'undefined') {
    root.KlankTools = KlankTools;
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = KlankTools;
  }
})(typeof window !== 'undefined' ? window : globalThis);
