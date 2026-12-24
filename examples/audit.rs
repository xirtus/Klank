//! Sound audit: measures every factory preset, then sweeps every control on every preset, and
//! lists anything quiet, tinny, clipped, broken or ringing forever.
//!
//! `cargo run --release --example audit [-- sweep]`

use klank::{Klank, KlankPreset, PmsInstrument};

const FS: f64 = 48_000.0;
/// The ring limit is set to 2 s for the sweep, so a ring that ignores it shows up in 4 s.
const SWEEP_S: f64 = 4.0;

struct Sound {
    /// Loudest 100 ms, K-weighted (LUFS).
    lufs: f64,
    peak_db: f64,
    /// Seconds until the level stays 60 dB under its loudest 20 ms.
    t60: f64,
    /// Level of the last 250 ms, relative to the loudest 20 ms.
    end_db: f64,
    /// Energy share below 200 Hz / above 5 kHz, percent.
    low: f64,
    high: f64,
    centroid: f64,
    clipped: usize,
    finite: bool,
}

/// ITU-R BS.1770 K weighting at 48 kHz.
fn k_weight(x: &[f32]) -> Vec<f64> {
    let stage = |x: Vec<f64>, b: [f64; 3], a: [f64; 2]| -> Vec<f64> {
        let (mut z1, mut z2) = (0.0, 0.0);
        x.into_iter()
            .map(|v| {
                let y = b[0] * v + z1;
                z1 = b[1] * v - a[0] * y + z2;
                z2 = b[2] * v - a[1] * y;
                y
            })
            .collect()
    };
    let x = x.iter().map(|&v| v as f64).collect();
    let x = stage(
        x,
        [1.53512485958697, -2.69169618940638, 1.19839281085285],
        [-1.69065929318241, 0.73248077421585],
    );
    stage(x, [1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621])
}

fn db(p: f64) -> f64 {
    10.0 * p.max(1e-20).log10()
}

fn measure(l: &[f32], r: &[f32], spectrum: bool) -> Sound {
    let n = l.len();
    let (kl, kr) = (k_weight(l), k_weight(r));
    let w = (FS * 0.1) as usize;
    let mut best = 0.0_f64;
    let mut i = 0;
    while i + w <= n {
        let p: f64 = (i..i + w).map(|j| kl[j] * kl[j] + kr[j] * kr[j]).sum();
        best = best.max(p / w as f64);
        i += w / 4;
    }
    let fw = (FS * 0.02) as usize;
    let frames: Vec<f64> = l
        .chunks(fw)
        .zip(r.chunks(fw))
        .map(|(a, b)| db(a.iter().chain(b).map(|&v| (v as f64).powi(2)).sum::<f64>() / (2 * fw) as f64))
        .collect();
    let top = frames.iter().cloned().fold(-200.0, f64::max);
    let last = frames.iter().rposition(|&f| f > top - 60.0).unwrap_or(0);
    let tail = &frames[frames.len().saturating_sub(12)..];
    let end = tail.iter().sum::<f64>() / tail.len() as f64;
    // Band energies with one-pole-pair splits are too soft; use a plain DFT power on a log grid.
    let m = n.min(48_000);
    let (mut tot, mut low, mut high, mut cen) = (0.0, 0.0, 0.0, 0.0);
    let steps = 180;
    for k in 0..if spectrum { steps } else { 0 } {
        let f = 30.0 * (18_000.0_f64 / 30.0).powf(k as f64 / (steps - 1) as f64);
        // Average three Goertzel probes over the log band so tones between grid lines count.
        let bw = f * 0.036;
        let mut p = 0.0;
        for o in [-0.33, 0.0, 0.33] {
            let c = 2.0 * (std::f64::consts::TAU * (f + o * bw) / FS).cos();
            // 40 ms segments keep the probe as wide as the grid step at low frequency.
            for seg in l[..m].chunks(1920) {
                let (mut s1, mut s2) = (0.0, 0.0);
                for &v in seg {
                    let s = v as f64 + c * s1 - s2;
                    s2 = s1;
                    s1 = s;
                }
                p += s1 * s1 + s2 * s2 - c * s1 * s2;
            }
        }
        let e = p * bw.max(25.0);
        tot += e;
        cen += e * f;
        if f < 200.0 {
            low += e;
        }
        if f > 5000.0 {
            high += e;
        }
    }
    let tot = tot.max(1e-30);
    Sound {
        lufs: db(best) - 0.691,
        peak_db: 20.0 * l.iter().chain(r).map(|v| v.abs() as f64).fold(1e-10, f64::max).log10(),
        t60: (last + 1) as f64 * 0.02,
        end_db: end - top,
        low: 100.0 * low / tot,
        high: 100.0 * high / tot,
        centroid: cen / tot,
        clipped: l.iter().chain(r).filter(|v| v.abs() >= 0.9899).count(),
        finite: l.iter().chain(r).all(|v| v.is_finite()),
    }
}

/// One hit, key held down the whole time: a drum must still stop by itself.
fn hit(p: KlankPreset, vel: u8, secs: f64, ctl: Option<(usize, f64)>) -> (Vec<f32>, Vec<f32>) {
    let mut k = Klank::new(p, FS, 2026);
    if secs == SWEEP_S {
        k.params.ring_limit_s = 2.0;
    }
    if let Some((i, v)) = ctl {
        k.set_control_by_index(i, v);
    }
    let n = (secs * FS) as usize;
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    k.trigger_note_at(p.default_note(), vel, None);
    for (a, b) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
        k.render_stereo(a, b);
    }
    (l, r)
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("sweep") => return sweep(),
        // One line of 112 control values per preset (-1 = leave), as the web studio sends them.
        Some("patches") => return patches(&std::env::args().nth(2).expect("patch file")),
        _ => {}
    }
    if let Some("dump") = std::env::args().nth(1).as_deref() {
        // Raw mono f32 of every preset, for outside analysis: `audit dump <folder>`
        let dir = std::env::args().nth(2).expect("folder");
        for p in KlankPreset::ALL {
            let (l, r) = hit(p, 112, 3.0, None);
            let b: Vec<u8> = l.iter().zip(&r).flat_map(|(a, b)| (0.5 * (a + b)).to_le_bytes()).collect();
            std::fs::write(format!("{dir}/{}.f32", p.name().replace(' ', "_")), b).unwrap();
        }
        return;
    }
    println!(
        "{:<18}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}{:>8}{:>6}",
        "preset", "LUFS", "v40", "peak", "t60", "end", "low%", "high%", "cen", "clip"
    );
    for p in KlankPreset::ALL {
        let (l, r) = hit(p, 112, 12.0, None);
        let s = measure(&l, &r, true);
        let (l, r) = hit(p, 40, 1.0, None);
        let q = measure(&l, &r, true);
        println!(
            "{:<18}{:>7.1}{:>7.1}{:>7.1}{:>7.2}{:>7.0}{:>7.1}{:>7.1}{:>8.0}{:>6}",
            p.name(), s.lufs, q.lufs, s.peak_db, s.t60, s.end_db, s.low, s.high, s.centroid, s.clipped
        );
    }
}

fn patches(path: &str) {
    println!("{:<18}{:>7}{:>7}{:>7}{:>7}{:>7}{:>8}", "patch", "LUFS", "t60", "end", "low%", "high%", "cen");
    for (line, p) in std::fs::read_to_string(path).unwrap().lines().zip(KlankPreset::ALL) {
        let mut k = Klank::new(p, FS, 2026);
        for (i, v) in line.split_whitespace().enumerate() {
            let v: f64 = v.parse().unwrap();
            if v >= 0.0 {
                k.set_control_by_index(i, v);
            }
        }
        let n = (8.0 * FS) as usize;
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        k.trigger_note_at(p.default_note(), 112, None);
        for (a, b) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            k.render_stereo(a, b);
        }
        let s = measure(&l, &r, true);
        println!(
            "{:<18}{:>7.1}{:>7.2}{:>7.0}{:>7.1}{:>7.1}{:>8.0}",
            p.name(), s.lufs, s.t60, s.end_db, s.low, s.high, s.centroid
        );
    }
}

fn sweep() {
    let ctl = Klank::new(KlankPreset::MapleSnare, FS, 1).controls();
    let next = std::sync::atomic::AtomicUsize::new(0);
    // `sweep 0,2,11` limits the sweep to those presets.
    let only: Vec<usize> =
        std::env::args().nth(2).map(|a| a.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    let rows = std::sync::Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| loop {
                let pi = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&p) = KlankPreset::ALL.get(pi) else { break };
                if !only.is_empty() && !only.contains(&pi) {
                    continue;
                }
                let (bl, br) = hit(p, 112, SWEEP_S, None);
                let base = measure(&bl, &br, false);
                for (ci, c) in ctl.iter().enumerate() {
                    if c.id == "preset" {
                        continue;
                    }
                    for v in [0.0, 1.0] {
                        let (l, r) = hit(p, 112, SWEEP_S, Some((ci, v)));
                        let s = measure(&l, &r, false);
                        let diff: f64 = l.iter().zip(&bl).map(|(a, b)| ((a - b) as f64).powi(2)).sum();
                        let refe: f64 = bl.iter().map(|a| (*a as f64).powi(2)).sum();
                        rows.lock().unwrap().push((
                            ci, v, pi, s.t60, s.end_db, s.lufs, s.lufs - base.lufs, s.clipped, s.finite,
                            db(diff / refe.max(1e-20)),
                        ));
                    }
                }
            });
        }
    });
    let rows = rows.into_inner().unwrap();
    println!("\nring: still within 40 dB of the hit after 4 s, ring limit 2 s | hush: 15 dB quieter | blast: 9 dB louder");
    for (ci, c) in ctl.iter().enumerate() {
        let mine: Vec<_> = rows.iter().filter(|r| r.0 == ci).collect();
        if mine.is_empty() {
            continue;
        }
        let name = |r: &&(usize, f64, usize, f64, f64, f64, f64, usize, bool, f64), x: f64| {
            format!("{}@{:.1}({:.0})", KlankPreset::ALL[r.2].name(), r.1, x)
        };
        let ring: Vec<_> = mine.iter().filter(|r| r.4 > -40.0).map(|r| name(r, r.4)).collect();
        let hush: Vec<_> = mine.iter().filter(|r| r.6 < -15.0).map(|r| name(r, r.6)).collect();
        let blast: Vec<_> = mine.iter().filter(|r| r.6 > 9.0).map(|r| name(r, r.6)).collect();
        let bad = mine.iter().filter(|r| !r.8).count();
        let effect = mine.iter().map(|r| r.9).fold(-200.0, f64::max);
        println!("{ci:>3} {:<16} effect {effect:>5.0} dB  ring {} hush {} blast {} bad {bad}", c.id, ring.len(), hush.len(), blast.len());
        for (tag, list) in [("ring", ring), ("hush", hush), ("blast", blast)] {
            if !list.is_empty() {
                println!("      {tag}: {}", list.iter().take(6).cloned().collect::<Vec<_>>().join(", "));
            }
        }
    }
}
