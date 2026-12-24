// The web studio must play what the engine is tuned to play.
// Run after building docs/klank.wasm: node tests/studio.mjs
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';

const tools = createRequire(import.meta.url)('../docs/klank_tools.js');
const wasm = await WebAssembly.compile(readFileSync(new URL('../docs/klank.wasm', import.meta.url)));
const FS = 48000;
const problems = [];

const { snapshots: snaps, solos } = await tools.readFactory(readFileSync(new URL('../docs/klank.wasm', import.meta.url)));
const rmsDb = (x) => 10 * Math.log10(x.reduce((a, v) => a + v * v, 0) / x.length + 1e-20);

for (const [idx, preset] of tools.KLANK_PRESETS.entries()) {
  // A sound that goes through the page's own patch format comes back unchanged...
  const patch = tools.applySnapshotToPatch({ presetIndex: idx }, snaps[idx]);
  for (const [c, v] of tools.patchToControlPairs(patch)) {
    if (Math.abs(v - snaps[idx][c]) > 0.002) {
      problems.push(`${preset.name}: ${tools.KLANK_CONTROLS[c].id} is ${snaps[idx][c].toFixed(4)} in the engine, ${v.toFixed(4)} on the page`);
    }
  }
  // ...sounds as loud as the engine's own, and falls silent with the key still held down.
  const opts = { sampleRate: FS, durationSec: 8, note: preset.defaultNote, vel: 100, strikePos: 0.45, presetIndex: idx };
  const own = await tools.OfflineExporter.renderOfflineWasm(wasm, null, opts);
  const page = await tools.OfflineExporter.renderOfflineWasm(wasm, patch, opts);
  const [a, b] = [own, page].map((r) => rmsDb(r.left.subarray(0, FS)));
  if (Math.abs(a - b) > 0.5) problems.push(`${preset.name}: ${a.toFixed(1)} dB from the engine, ${b.toFixed(1)} dB from the page`);
  const tail = rmsDb(page.left.subarray(-4800));
  if (tail > -70) problems.push(`${preset.name}: still ringing after 8 s (${tail.toFixed(0)} dB)`);
}

for (const solo of solos) {
  if (!(solo.hits.length > 5 && solo.cues.length > 0 && solo.seconds > 10)) problems.push(`${solo.name}: the score is nearly empty`);
  if (solo.moves.some((m) => tools.KLANK_CONTROLS[m.control].id !== m.id)) problems.push(`${solo.name}: a move names the wrong control`);
}

console.log(problems.join('\n') || `ok: ${tools.KLANK_PRESETS.length} sounds, same on the page as in the engine, and all end; ${solos.length} solos`);
process.exit(problems.length ? 1 : 0);
