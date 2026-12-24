use std::env;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::process;

use klank::kit::Kit;
use klank::solo::{solos, SoloPlayer};
use klank::{preset_by_name, Klank, KlankPreset, PmsInstrument, Wear};

fn write_wav_stereo_16(path: &str, left: &[f32], right: &[f32], sample_rate: u32) -> std::io::Result<()> {
    let n = left.len().min(right.len());
    let data_bytes = (n * 4) as u32;
    let riff_size = 36 + data_bytes;
    let mut w = BufWriter::new(File::create(path)?);
    w.write_all(b"RIFF")?;
    w.write_all(&riff_size.to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // PCM
    w.write_all(&2u16.to_le_bytes())?; // stereo
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&(sample_rate * 4).to_le_bytes())?;
    w.write_all(&4u16.to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    for i in 0..n {
        let l = (left[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        let r = (right[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        w.write_all(&l.to_le_bytes())?;
        w.write_all(&r.to_le_bytes())?;
    }
    w.flush()
}

fn usage() {
    eprintln!(
        "klank — Pure-Rust Modal & Waveguide Percussion Synthesizer\n\n\
         USAGE:\n  \
           klank list\n  \
           klank render <preset> [out.wav] [--note N] [--vel 1..127] [--dur SEC] [--strike 0..1] [--wear 0..1] [--roll] [--sr HZ]\n  \
           klank solos\n  \
           klank solo <number|name|all> [out.wav|folder] [--sr HZ]"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        usage();
        return;
    }

    match args[0].as_str() {
        "list" => {
            for (i, p) in KlankPreset::ALL.iter().enumerate() {
                println!("{:02}  {:<20} (default note {})", i, p.name(), p.default_note());
            }
        }
        "solos" => {
            for (i, (name, about, _)) in solos().iter().enumerate() {
                println!("{}  {name:<20} {about}", i + 1);
            }
        }
        "solo" => render_solos(&args[1..]),
        "render" => {
            if args.len() < 2 {
                usage();
                process::exit(1);
            }
            let preset_arg = &args[1];
            let preset = preset_arg
                .parse::<usize>()
                .ok()
                .and_then(|i| KlankPreset::ALL.get(i).copied())
                .or_else(|| preset_by_name(preset_arg))
                .unwrap_or_else(|| {
                    eprintln!("Unknown preset '{preset_arg}'. Run `klank list` to inspect all presets.");
                    process::exit(1);
                });

            let mut out_path = format!(
                "{}.wav",
                preset.name().to_ascii_lowercase().replace(' ', "_")
            );
            let mut note: Option<u8> = None;
            let mut vel: u8 = 108;
            let mut dur_s: f64 = 2.0;
            let mut strike: Option<f64> = None;
            let mut wear_amt: f64 = 0.0;
            let mut roll8 = false;
            let mut sr: u32 = 48_000;

            let mut idx = 2;
            if idx < args.len() && !args[idx].starts_with("--") {
                out_path = args[idx].clone();
                idx += 1;
            }
            while idx < args.len() {
                match args[idx].as_str() {
                    "--note" if idx + 1 < args.len() => {
                        note = args[idx + 1].parse().ok();
                        idx += 2;
                    }
                    "--vel" if idx + 1 < args.len() => {
                        vel = args[idx + 1].parse().unwrap_or(108).clamp(1, 127);
                        idx += 2;
                    }
                    "--dur" if idx + 1 < args.len() => {
                        dur_s = args[idx + 1].parse::<f64>().unwrap_or(2.0).clamp(0.1, 15.0);
                        idx += 2;
                    }
                    "--strike" if idx + 1 < args.len() => {
                        strike = args[idx + 1].parse().ok();
                        idx += 2;
                    }
                    "--wear" if idx + 1 < args.len() => {
                        wear_amt = args[idx + 1].parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0);
                        idx += 2;
                    }
                    "--sr" if idx + 1 < args.len() => {
                        sr = args[idx + 1].parse().unwrap_or(48_000).clamp(8_000, 192_000);
                        idx += 2;
                    }
                    "--roll" => {
                        roll8 = true;
                        idx += 1;
                    }
                    other => {
                        eprintln!("Unrecognized option: {other}");
                        process::exit(1);
                    }
                }
            }

            let midi_note = note.unwrap_or_else(|| preset.default_note());
            let fs = sr as f64;
            let mut engine = Klank::new(preset, fs, 2026);
            if wear_amt > 0.0 {
                engine.set_wear(Wear::new(wear_amt, 42));
            }
            let total = (fs * dur_s).round() as usize;
            let mut out_l = vec![0.0_f32; total];
            let mut out_r = vec![0.0_f32; total];

            if roll8 {
                let spacing = (fs * 0.095).round() as usize;
                let mut pos = 0;
                for h in 0..8 {
                    let hv = (36.0 + (h as f64 / 7.0) * (vel as f64 - 36.0)).round() as u8;
                    let hr = strike.unwrap_or(0.18 + (h as f64 / 7.0) * 0.52);
                    engine.trigger_note_at(midi_note, hv.clamp(1, 127), Some(hr));
                    let end = (pos + spacing).min(total);
                    render_chunked(&mut engine, &mut out_l[pos..end], &mut out_r[pos..end]);
                    pos = end;
                }
                if pos < total {
                    render_chunked(&mut engine, &mut out_l[pos..], &mut out_r[pos..]);
                }
            } else {
                engine.trigger_note_at(midi_note, vel, strike);
                render_chunked(&mut engine, &mut out_l, &mut out_r);
            }

            if let Err(e) = write_wav_stereo_16(&out_path, &out_l, &out_r, sr) {
                eprintln!("Failed to write '{out_path}': {e}");
                process::exit(1);
            }
            let pk = out_l
                .iter()
                .chain(out_r.iter())
                .map(|x| x.abs())
                .fold(0.0_f32, f32::max);
            let pk_db = 20.0 * pk.max(1e-9).log10();
            println!(
                "Rendered '{}' (note {}, vel {}, {:.2}s @ {} Hz, peak {:.2} dBFS) -> {}",
                preset.name(),
                midi_note,
                vel,
                dur_s,
                sr,
                pk_db,
                out_path
            );
        }
        _ => {
            usage();
            process::exit(1);
        }
    }
}

fn render_chunked(engine: &mut Klank, l: &mut [f32], r: &mut [f32]) {
    let mut pos = 0;
    while pos < l.len() {
        let end = (pos + 128).min(l.len());
        engine.render_stereo(&mut l[pos..end], &mut r[pos..end]);
        pos = end;
    }
}

fn render_solos(args: &[String]) {
    let die = |msg: String| -> ! {
        eprintln!("{msg}");
        process::exit(1);
    };
    let Some(which) = args.first() else { return usage() };
    let mut sr = 48_000_u32;
    let mut out = None;
    let mut rest = args[1..].iter();
    while let Some(a) = rest.next() {
        if a == "--sr" {
            sr = rest.next().and_then(|v| v.parse().ok()).unwrap_or(sr).clamp(8_000, 192_000);
        } else {
            out = Some(a.clone());
        }
    }
    let slug = |name: &str| name.to_ascii_lowercase().replace(' ', "-");
    let all = which == "all";
    let mut found = false;
    for (i, (name, _, make)) in solos().iter().enumerate() {
        if !(all || which.parse() == Ok(i + 1) || slug(which) == slug(name)) {
            continue;
        }
        found = true;
        let file = format!("{}-{}.wav", i + 1, slug(name));
        let path = match &out {
            Some(dir) if all => format!("{dir}/{file}"),
            Some(path) => path.clone(),
            None => file,
        };
        let mut kit = Kit::new(sr as f64);
        let mut player = SoloPlayer::start(make(), &mut kit);
        let n = (player.solo().seconds * sr as f64) as usize;
        let (mut l, mut r) = (vec![0.0_f32; n], vec![0.0_f32; n]);
        for (a, b) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            player.render(&mut kit, a, b);
        }
        if let Err(e) = write_wav_stereo_16(&path, &l, &r, sr) {
            die(format!("Failed to write '{path}': {e}"));
        }
        println!("{name}: {:.1} s -> {path}", n as f64 / sr as f64);
    }
    if !found {
        die(format!("No solo '{which}'. Run `klank solos` to see them."));
    }
}
