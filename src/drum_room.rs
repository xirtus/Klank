//! Drum room: stereo early reflections, then an 8-line modulated Hadamard feedback delay network.
//!
//! Two things matter more for drums than for sustained instruments. Every line gets the gain that
//! makes it lose 60 dB in the room's decay time, so a longer room is never an endless one. And the
//! input is smeared by allpass filters first, because a dry snare into eight bare delay lines is
//! heard as separate echoes.

use crate::dsp::{Biquad, DelayLine, OnePole, TWO_PI};

const N_FDN: usize = 8;

// Mutually prime base delay lengths in ms for dense, metallic-free tail
const FDN_BASE_MS: [f64; N_FDN] = [23.1, 29.7, 37.3, 43.9, 53.1, 61.7, 71.3, 83.9];

// Early reflection tap times (ms) and stereo gains modelling a wood stage
const ER_TAPS: [(f64, f64, f64); 8] = [
    (4.3, 0.42, 0.18),
    (7.1, 0.20, 0.40),
    (11.4, -0.34, 0.24),
    (15.8, 0.22, -0.32),
    (21.2, 0.26, 0.16),
    (27.5, -0.18, 0.25),
    (34.1, 0.19, -0.17),
    (41.8, -0.14, -0.18),
];

// Input smear per side (ms), allpass gain below.
const SMEAR_MS: [[f64; 4]; 2] = [[1.31, 2.87, 4.73, 8.17], [1.53, 2.63, 5.11, 7.79]];
const SMEAR_G: f64 = 0.62;

pub struct DrumRoom {
    fs: f64,
    er_l: DelayLine,
    er_r: DelayLine,
    smear: [[DelayLine; 4]; 2],
    fdn_delays: [DelayLine; N_FDN],
    fdn_gain: [f64; N_FDN],
    fdn_lps: [OnePole; N_FDN],
    fdn_hp: Biquad,
    air_lp_l: OnePole,
    air_lp_r: OnePole,
    lfo_phase: [f64; N_FDN],
    lfo_rate: [f64; N_FDN],
    /// Slow values, refreshed every 16 samples: tail line lengths, reflection delays (whole
    /// samples) and gains per side, and where the dry sound stands.
    line_d: [f64; N_FDN],
    er: [[(usize, f64); 8]; 2],
    dry_gain: (f64, f64),
    clock: u32,
    pub amount: f64,          // 0.0 (dry) .. 1.0 (lush hall)
    pub room_size: f64,       // 0.3 .. 1.5
    pub damping: f64,         // 0.0 (bright) .. 1.0 (warm/absorbed)
    pub source_angle: f64,    // -1.0 (left) .. +1.0 (right)
    pub source_distance: f64, // 0.0 (close) .. 1.0 (far)
    pub mic_spread: f64,      // 0.0 (mono) .. 1.0 (wide stereo)
}

impl DrumRoom {
    pub fn new(fs: f64) -> Self {
        let max_er = (fs * 0.08) as usize + 16;
        let max_fdn = (fs * 0.16) as usize + 32;

        let fdn_delays = std::array::from_fn(|_| DelayLine::new(max_fdn));
        let mut fdn_lps = [OnePole::new(); N_FDN];
        for lp in &mut fdn_lps {
            lp.set_cutoff(fs, 4800.0);
        }

        let mut lfo_phase = [0.0; N_FDN];
        let mut lfo_rate = [0.0; N_FDN];
        for i in 0..N_FDN {
            lfo_phase[i] = i as f64 * 0.79;
            lfo_rate[i] = 0.21 + i as f64 * 0.067;
        }

        let mut s = Self {
            fs,
            er_l: DelayLine::new(max_er),
            er_r: DelayLine::new(max_er),
            smear: std::array::from_fn(|_| std::array::from_fn(|_| DelayLine::new((fs * 0.009) as usize + 8))),
            fdn_delays,
            fdn_gain: [0.0; N_FDN],
            fdn_lps,
            fdn_hp: Biquad::highpass(fs, 110.0, 0.707),
            air_lp_l: OnePole::new(),
            air_lp_r: OnePole::new(),
            lfo_phase,
            lfo_rate,
            line_d: [4.0; N_FDN],
            er: [[(2, 0.0); 8]; 2],
            dry_gain: (0.0, 0.0),
            clock: 0,
            amount: 0.45,
            room_size: 0.85,
            damping: 0.52,
            source_angle: 0.0,
            source_distance: 0.30,
            mic_spread: 0.70,
        };
        s.update();
        s
    }

    /// Seconds for the tail to fall 60 dB. `room_size` comes from `RoomSize`, which spreads its
    /// rooms' decay times (0.54 s vocal booth to 3.5 s hall) over 0.38..1.48.
    pub fn decay_s(&self) -> f64 {
        let size = self.room_size.clamp(0.35, 1.5);
        0.543 * (3.532_f64 / 0.543).powf((size - 0.38) / 1.10)
    }

    /// Silence the room at once (new preset, panic).
    pub fn clear(&mut self) {
        self.er_l.clear();
        self.er_r.clear();
        for dl in self.fdn_delays.iter_mut().chain(self.smear.iter_mut().flatten()) {
            dl.clear();
        }
        for lp in &mut self.fdn_lps {
            lp.reset();
        }
        self.fdn_hp.reset();
        self.air_lp_l.reset();
        self.air_lp_r.reset();
    }

    pub fn update(&mut self) {
        let (size, t60) = (self.room_size.clamp(0.35, 1.5), self.decay_s());
        for (g, ms) in self.fdn_gain.iter_mut().zip(FDN_BASE_MS) {
            *g = 10.0_f64.powf(-3.0 * ms * 0.001 * size / t60);
        }
        let fc = 9000.0 * (1.0 - 0.72 * self.damping.clamp(0.0, 1.0));
        for lp in &mut self.fdn_lps {
            lp.set_cutoff(self.fs, fc);
        }
        // Distance-dependent ISO-style air absorption on direct/early field
        let dist = self.source_distance.clamp(0.0, 1.0);
        let air_fc = (18_500.0 / (1.0 + 1.8 * dist)).clamp(3800.0, 18_500.0);
        self.air_lp_l.set_cutoff(self.fs, air_fc);
        self.air_lp_r.set_cutoff(self.fs, air_fc);
    }

    fn wet(&self) -> f64 {
        (self.amount * (0.65 + 0.55 * self.source_distance.clamp(0.0, 1.0))).clamp(0.0, 1.0)
    }

    fn move_walls(&mut self) {
        let size = self.room_size.clamp(0.35, 1.5);
        let ang = self.source_angle.clamp(-1.0, 1.0);
        let dist = self.source_distance.clamp(0.0, 1.0);
        for i in 0..N_FDN {
            self.lfo_phase[i] = (self.lfo_phase[i] + 16.0 * TWO_PI * self.lfo_rate[i] / self.fs) % TWO_PI;
            self.line_d[i] = (FDN_BASE_MS[i] * 0.001 * size * self.fs + 3.5 * self.lfo_phase[i].sin()).max(4.0);
        }
        // Angle shifts the left and right walls' delays and gains; distance adds pre-delay
        for (idx, &(ms, gl, gr)) in ER_TAPS.iter().enumerate() {
            for (side, gain, to) in [(0, gl, -1.0), (1, gr, 1.0)] {
                let wall = if idx % 2 == 0 { ang * 1.8 * to } else { ang * -1.8 * to };
                let d = ((ms * size + wall + dist * 2.5) * 0.001 * self.fs).max(2.0);
                self.er[side][idx] = (d.round() as usize, gain * 0.42 * (1.0 + 0.22 * ang * to).clamp(0.55, 1.35));
            }
        }
        // The dry sound pans with the angle and fades with distance
        let dry = ((1.0 - 0.35 * self.wet()) * (1.0 - 0.30 * dist)).max(0.35) * 1.41421356;
        let pan = (ang + 1.0) * 0.25 * std::f64::consts::PI;
        self.dry_gain = (pan.cos() * dry, pan.sin() * dry);
    }

    #[inline]
    pub fn process_stereo(&mut self, in_l: f64, in_r: f64) -> (f64, f64) {
        if self.amount <= 1e-4 {
            return (in_l, in_r);
        }

        if self.clock & 15 == 0 {
            self.move_walls();
        }
        self.clock = self.clock.wrapping_add(1);
        self.er_l.write(in_l);
        self.er_r.write(in_r);

        // 1. Early reflections off the walls around the drum
        let [er_out_l, er_out_r] = [(&self.er_l, &self.er[0]), (&self.er_r, &self.er[1])]
            .map(|(line, taps)| taps.iter().map(|&(d, g)| line.read_int(d) * g).sum::<f64>());

        // 2. 8-channel modulated Hadamard FDN tail (stereo-preserving L/R injection)
        let in_l_fdn = in_l + er_out_l * 0.25;
        let in_r_fdn = in_r + er_out_r * 0.25;
        let mono_hp = self.fdn_hp.process(0.5 * (in_l_fdn + in_r_fdn));
        let side_in = 0.5 * (in_l_fdn - in_r_fdn);
        let mut feed = [mono_hp + side_in * 0.65, -(mono_hp - side_in * 0.65)];
        for ((x, lines), times) in feed.iter_mut().zip(&mut self.smear).zip(&SMEAR_MS) {
            for (dl, ms) in lines.iter_mut().zip(times) {
                let old = dl.read_linear(ms * 0.001 * self.fs);
                let v = *x - SMEAR_G * old;
                dl.write(v);
                *x = SMEAR_G * v + old;
            }
        }

        let mut x = [0.0; N_FDN];
        for i in 0..N_FDN {
            x[i] = self.fdn_lps[i].process(self.fdn_delays[i].read_cubic(self.line_d[i]));
        }

        // Fast 8-point orthonormal Hadamard mixing matrix (1 / sqrt(8))
        let mixed = hadamard8(x);
        for i in 0..N_FDN {
            // Even lines favor Left, odd lines favor Right -> natural stereo hall bloom
            self.fdn_delays[i].write(mixed[i] * self.fdn_gain[i] + feed[i % 2] * 0.28);
        }

        let tail_l = (x[0] - x[2] + x[4] - x[6]) * 0.32;
        let tail_r = (x[1] - x[3] + x[5] - x[7]) * 0.32;

        // 2D stage positioning: angle pans dry signal, distance shifts dry/wet balance and
        // applies ISO air absorption, mic_spread scales stereo width via M/S matrix.
        let air_l = self.air_lp_l.process(in_l);
        let air_r = self.air_lp_r.process(in_r);
        let wet = self.wet();
        let dry_l = air_l * self.dry_gain.0;
        let dry_r = air_r * self.dry_gain.1;

        let raw_l = dry_l + (er_out_l * 0.55 + tail_l * 0.65) * wet;
        let raw_r = dry_r + (er_out_r * 0.55 + tail_r * 0.65) * wet;

        let mid = 0.5 * (raw_l + raw_r);
        let side = 0.5 * (raw_l - raw_r) * self.mic_spread.clamp(0.0, 1.25);
        (mid + side, mid - side)
    }
}

#[inline]
fn hadamard8(mut a: [f64; 8]) -> [f64; 8] {
    // 3-stage butterfly
    for i in (0..8).step_by(2) {
        let u = a[i];
        let v = a[i + 1];
        a[i] = u + v;
        a[i + 1] = u - v;
    }
    for i in (0..8).step_by(4) {
        for j in 0..2 {
            let u = a[i + j];
            let v = a[i + j + 2];
            a[i + j] = u + v;
            a[i + j + 2] = u - v;
        }
    }
    for j in 0..4 {
        let u = a[j];
        let v = a[j + 4];
        a[j] = u + v;
        a[j + 4] = u - v;
    }
    let scale = 1.0 / (8.0_f64).sqrt();
    for v in &mut a {
        *v *= scale;
    }
    a
}
