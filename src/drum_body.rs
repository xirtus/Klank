//! A drum body made of many hundreds of ringing modes, in stereo.
//!
//! Real metal and real skins never repeat a hit, and no two of their modes reach both ears alike.
//! Three things follow, and this module does all three:
//! - a cymbal has a mode every few dozen hertz up to 20 kHz, each a separate fine line;
//! - the stick only starts the low modes: they pass their energy upwards, so the highs swell for a
//!   tenth of a second after the hit (`feed`);
//! - where the modes of a skin and its wires lie closer than their own width they are noise, so
//!   from `air_from` up they are drawn as noise, one independent stream per ear.

/// Curves have a knot every half octave from 62.5 Hz to 16 kHz.
pub const KNOTS: usize = 17;
pub const MAX_MODES: usize = 1024;
const BLOCK: usize = 32;
/// The stick's click starts at 350 Hz.
const TICK_FROM: usize = 5;
const BLOCKS: usize = MAX_MODES / BLOCK;

/// How the body answers at one knot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knot {
    /// Energy set ringing by the stick itself, and energy that arrives later, in dB.
    pub strike_db: f32,
    pub feed_db: f32,
    /// Seconds over which the late energy arrives.
    pub feed_s: f32,
    /// Ring times to -60 dB of the short and the long modes, and the share of the long ones.
    pub short_s: f32,
    pub long_s: f32,
    pub long_share: f32,
    /// How many dB louder this knot gets, beyond the whole drum, for each dB of a harder hit.
    pub bright: f32,
    /// The click of stick on drum, gone in a few milliseconds.
    pub tick_db: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Voice {
    pub knots: [Knot; KNOTS],
    /// Modes per hertz at 1 kHz, and how that grows with frequency (0 for metal, 1 for a skin).
    pub density: f32,
    pub growth: f32,
    pub from_hz: f32,
    /// Modes below, noise above.
    pub air_from: f32,
    /// Modes placed by hand: hertz, dB and seconds to -60 dB.
    pub tones: &'static [(f32, f32, f32)],
    /// How far the pitch of the tones starts above its resting place on a hard hit.
    pub glide: f32,
    /// 0 is one point, 1 is a pair of microphones above the kit.
    pub width: f32,
    /// How much neighbouring modes differ in ring time.
    pub scatter: f32,
    /// Lines per hertz above `air_from`; 0 is plain noise (skins and wires).
    pub air_lines: f32,
    /// Seconds before the late energy starts (wires take a moment to answer the stick).
    pub wait_s: f32,
    /// Below this the drum speaks as one body and both ears hear the same.
    pub centre_hz: f32,
    /// How much of the noise both ears share at the strike; it falls to a quarter in 20 ms.
    pub shared: f32,
}

#[derive(Clone)]
struct Lcg(u64);
impl Lcg {
    #[inline]
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32) * (2.0 / 16_777_216.0) - 1.0
    }
    fn unit(&mut self) -> f32 {
        0.5 * (self.next() + 1.0)
    }
}

/// Three band filters in a row, steep enough that a long low ring does not leak into the highs.
/// Neighbours half an octave apart cross at -3 dB.
const BAND_Q: f32 = 1.55;
#[derive(Clone, Copy, Default)]
struct Band {
    b0: f32,
    a1: f32,
    a2: f32,
    x: [[f32; 2]; 2],
    y: [[f32; 2]; 2],
    z: [[f32; 2]; 2],
    w: [[f32; 2]; 2],
}

impl Band {
    #[inline]
    fn run(&mut self, c: usize, x: f32) -> f32 {
        let y = self.b0 * (x - self.x[c][1]) - self.a1 * self.y[c][0] - self.a2 * self.y[c][1];
        let z = self.b0 * (y - self.y[c][1]) - self.a1 * self.z[c][0] - self.a2 * self.z[c][1];
        self.x[c] = [x, self.x[c][0]];
        self.y[c] = [y, self.y[c][0]];
        let w = self.b0 * (z - self.z[c][1]) - self.a1 * self.w[c][0] - self.a2 * self.w[c][1];
        self.z[c] = [z, self.z[c][0]];
        self.w[c] = [w, self.w[c][0]];
        w
    }
}

const LINES: usize = 8;

/// Thousands of ringing lines for the price of eight delays: a loss-free network of delays has as
/// many modes as it holds samples. A hit writes noise into all of it at once, which sets every
/// mode going with its own phase, so there is no echo to hear, only the dense shimmer.
#[derive(Clone, Default)]
struct Field {
    mem: Vec<f32>,
    from: [usize; LINES],
    len: [usize; LINES],
    pos: [usize; LINES],
    loss: [f32; LINES],
}

impl Field {
    fn new(samples: usize, place: &mut Lcg) -> Self {
        let mut f = Self::default();
        let mut at = 0;
        for j in 0..LINES {
            let share = (0.55 + 0.9 * (j as f32 + place.unit()) / LINES as f32) / LINES as f32;
            f.len[j] = ((samples as f32 * share) as usize).max(64) | 1;
            f.from[j] = at;
            at += f.len[j];
        }
        f.mem = vec![0.0; at];
        f
    }
    fn ring(&mut self, t60: f32, fs: f32) {
        for j in 0..LINES {
            self.loss[j] = (-6.907_755 * self.len[j] as f32 / (t60.max(0.01) * fs)).exp();
        }
    }
    fn hit(&mut self, amp: f32, rng: &mut Lcg) {
        for j in 0..LINES {
            // What sits deeper in a delay comes out later and must be as far decayed
            let step = self.loss[j].powf(1.0 / self.len[j] as f32);
            let mut g = amp;
            for i in 0..self.len[j] {
                let p = self.from[j] + (self.pos[j] + i) % self.len[j];
                self.mem[p] += g * rng.next();
                g *= step;
            }
        }
    }
    #[inline]
    fn frame(&mut self, x: f32) -> (f32, f32) {
        let mut y = [0.0_f32; LINES];
        for j in 0..LINES {
            y[j] = self.mem[self.from[j] + self.pos[j]] * self.loss[j];
        }
        let all: f32 = y.iter().sum::<f32>() * (2.0 / LINES as f32);
        for j in 0..LINES {
            // Swapping neighbours after the mirror keeps the lines from pairing up
            self.mem[self.from[j] + self.pos[j]] = y[(j + 3) % LINES] - all * 0.999_99 + if j % 2 == 0 { x } else { -x };
            self.pos[j] += 1;
            if self.pos[j] == self.len[j] {
                self.pos[j] = 0;
            }
        }
        (0.5 * (y[0] + y[1] - y[2] - y[3]), 0.5 * (y[4] - y[5] + y[6] - y[7]))
    }
}

#[derive(Clone)]
pub struct Body {
    voice: Voice,
    fs: f32,
    n: usize,
    cos: Box<[f32; MAX_MODES]>,
    sin: Box<[f32; MAX_MODES]>,
    re: Box<[f32; MAX_MODES]>,
    im: Box<[f32; MAX_MODES]>,
    left: Box<[f32; MAX_MODES]>,
    right: Box<[f32; MAX_MODES]>,
    drive: Box<[f32; MAX_MODES]>,
    hz: Box<[f32; MAX_MODES]>,
    env: [f32; BLOCKS],
    env_dec: [f32; BLOCKS],
    live: [bool; BLOCKS],
    // tones
    t: Vec<Tone>,
    wait: [usize; 2],
    due: [f32; BLOCKS],
    due_air: [f32; KNOTS],
    glide: f32,
    glide_dec: f32,
    // air
    first_air: usize,
    bands: [Band; KNOTS],
    air: [[f32; 3]; KNOTS],
    air_dec: [[f32; 3]; KNOTS],
    air_gain: [f32; KNOTS],
    air_to: [f32; KNOTS],
    quiver: [[f32; 2]; KNOTS],
    tick_bands: [Band; KNOTS],
    tick_env: [f32; KNOTS],
    tick_dec: f32,
    ticking: bool,
    /// Fresh from the strike (1) to long after it (0).
    fresh: f32,
    fresh_dec: f32,
    fields: Vec<[Field; 2]>,
    rng: Lcg,
    tick: usize,
}

#[derive(Clone, Copy)]
struct Tone {
    hz: f32,
    gain: f32,
    dec: f32,
    phase: f32,
    amp: f32,
    to: f32,
    pan: [f32; 2],
    knot: f32,
}

fn knot_of(hz: f32) -> f32 {
    (2.0 * (hz / 62.5).log2()).clamp(0.0, (KNOTS - 1) as f32)
}
fn hz_of(knot: f32) -> f32 {
    62.5 * (0.5 * knot).exp2()
}
fn db(x: f32) -> f32 {
    10.0_f32.powf(x / 20.0)
}
fn at(v: &Voice, k: f32, f: impl Fn(&Knot) -> f32) -> f32 {
    let i = (k as usize).min(KNOTS - 2);
    let w = k - i as f32;
    f(&v.knots[i]) * (1.0 - w) + f(&v.knots[i + 1]) * w
}
fn at_log(v: &Voice, k: f32, f: impl Fn(&Knot) -> f32) -> f32 {
    at(v, k, |q| f(q).max(1e-4).ln()).exp()
}
fn decay(seconds: f32, fs: f32) -> f32 {
    (-6.907_755 / (seconds.max(0.002) * fs)).exp()
}

impl Body {
    /// `pitch` moves the whole drum, `ring` stretches every ring time.
    pub fn new(voice: Voice, fs: f64, pitch: f32, ring: f32, seed: u64) -> Self {
        let z = || Box::new([0.0_f32; MAX_MODES]);
        let mut b = Self {
            voice, fs: fs as f32, n: 0,
            cos: z(), sin: z(), re: z(), im: z(), left: z(), right: z(), drive: z(), hz: z(),
            env: [0.0; BLOCKS], env_dec: [0.0; BLOCKS], live: [false; BLOCKS],
            t: Vec::with_capacity(voice.tones.len()), wait: [0; 2], due: [0.0; BLOCKS], due_air: [0.0; KNOTS], glide: 0.0, glide_dec: 0.0,
            first_air: KNOTS, bands: [Band::default(); KNOTS], air: [[0.0; 3]; KNOTS], air_dec: [[0.0; 3]; KNOTS],
            air_gain: [0.0; KNOTS], air_to: [0.0; KNOTS], quiver: [[1.0; 2]; KNOTS], tick_bands: [Band::default(); KNOTS], tick_env: [0.0; KNOTS], tick_dec: 0.0, ticking: false, fresh: 0.0, fresh_dec: 0.0, fields: Vec::new(),
            rng: Lcg(seed | 1), tick: 0,
        };
        if voice.air_lines > 0.0 {
            let mut place = Lcg(0xF1E1D | 1);
            let samples = (0.5 * voice.air_lines * b.fs) as usize;
            let first = (0..KNOTS).find(|&k| hz_of(k as f32) >= voice.air_from * 0.99).unwrap_or(KNOTS);
            b.fields = (first..KNOTS).map(|_| [Field::new(samples, &mut place), Field::new(samples, &mut place)]).collect();
        }
        b.tune(pitch, ring);
        b
    }

    /// Lay the modes out again. Allocates nothing.
    pub fn tune(&mut self, pitch: f32, ring: f32) {
        let v = self.voice;
        let fs = self.fs;
        let mut place = Lcg(0x5EED_CAFE | 1);
        let top = v.air_from.min(20_500.0);
        let mut f = v.from_hz;
        self.n = 0;
        while f < top && self.n < MAX_MODES {
            // Neighbouring modes push each other apart, so the gaps vary but none is empty
            let gap = 1.0 / (v.density * (f / 1000.0).powf(v.growth)).max(1e-4);
            f += gap * (0.35 + 1.3 * place.unit());
            let i = self.n;
            let hz = (f * pitch).min(0.47 * fs);
            let k = knot_of(f);
            let long = place.unit() < 0.5;
            let spread = (v.scatter * (place.next() + place.next())).exp();
            let t60 = if long { at_log(&v, k, |q| q.long_s) } else { at_log(&v, k, |q| q.short_s) };
            let r = decay(t60 * ring * spread, fs);
            let (s, c) = (core::f32::consts::TAU * hz / fs).sin_cos();
            self.hz[i] = f;
            self.cos[i] = r * c;
            self.sin[i] = r * s;
            // energy per mode: the knot's energy shared by the modes in its half octave
            let width = f * 0.35;
            let share = at_log(&v, k, |q| q.long_share).clamp(0.0, 1.0);
            let part = if long { 2.0 * share } else { 2.0 * (1.0 - share) };
            // Rayleigh spread: some modes hardly speak at this spot of the drum
            let luck = (-(1.0 - 0.999 * place.unit()).ln()).sqrt();
            self.drive[i] = if f * pitch < 0.46 * fs { (part * gap / width).sqrt() * luck } else { 0.0 };
            let a = core::f32::consts::TAU * place.unit();
            let (sa, ca) = a.sin_cos();
            let w = v.width * (f / v.centre_hz.max(1.0)).min(1.0);
            self.left[i] = (1.0 - w) + w * 1.414 * ca;
            self.right[i] = (1.0 - w) + w * 1.414 * sa;
            self.n += 1;
        }
        // Luck must not make a whole region louder or softer than its curve says
        for k in 0..KNOTS as i32 {
            let (lo, hi) = (hz_of(k as f32 - 0.5), hz_of(k as f32 + 0.5));
            let here = |f: f32| f >= lo && f < hi;
            let mut sum = 0.0;
            for i in 0..self.n {
                if here(self.hz[i]) {
                    sum += self.drive[i] * self.drive[i];
                }
            }
            if sum > 0.0 {
                let full = ((hi.min(top) - lo.max(v.from_hz)) / (hi - lo)).clamp(0.05, 1.0);
                let g = (full / sum).sqrt();
                for i in 0..self.n {
                    if here(self.hz[i]) {
                        self.drive[i] *= g;
                    }
                }
            }
        }
        for i in self.n..MAX_MODES {
            (self.cos[i], self.sin[i], self.re[i], self.im[i], self.drive[i]) = (0.0, 0.0, 0.0, 0.0, 0.0);
        }
        for b in 0..BLOCKS {
            let i = (b * BLOCK + BLOCK / 2).min(self.n.max(1) - 1);
            self.env_dec[b] = decay(6.9 * at_log(&v, knot_of(self.hz[i].max(62.5)), |q| q.feed_s), fs);
        }
        for (j, &(hz, level, t60)) in v.tones.iter().enumerate() {
            let a = place.next() * 0.6;
            // Retuned while it sounds, a tone goes on from where it is
            let (phase, amp, to) = self.t.get(j).map_or((0.0, 0.0, 0.0), |t| (t.phase, t.amp, t.to));
            let tone = Tone {
                hz: hz * pitch, gain: db(level), dec: decay(t60 * ring, fs), phase, amp, to,
                pan: [1.0 - v.width * 0.3 * a, 1.0 + v.width * 0.3 * a], knot: knot_of(hz),
            };
            match self.t.get_mut(j) {
                Some(t) => *t = tone,
                None => self.t.push(tone),
            }
        }
        self.glide_dec = decay(0.12, fs);
        self.first_air = (0..KNOTS).find(|&k| hz_of(k as f32) >= v.air_from * 0.99).unwrap_or(KNOTS);
        self.tick_dec = decay(0.016, fs);
        self.fresh_dec = decay(0.14, fs);
        for k in 0..KNOTS {
            let hz = (hz_of(k as f32) * pitch).min(0.42 * fs);
            let w = core::f32::consts::TAU * hz / fs;
            let alpha = w.sin() / (2.0 * BAND_Q);
            let a0 = 1.0 + alpha;
            let g = &mut self.bands[k];
            (g.b0, g.a1, g.a2) = (alpha / a0, -2.0 * w.cos() / a0, (1.0 - alpha) / a0);
            let (b0, a1, a2) = (g.b0, g.a1, g.a2);
            let t = &mut self.tick_bands[k];
            (t.b0, t.a1, t.a2) = (b0, a1, a2);
            // white noise through this band has this power
            self.air_gain[k] = 1.0 / (0.589 * hz / BAND_Q / (0.5 * fs) / 3.0).sqrt();
            if k < self.first_air {
                continue;
            }
            let q = &v.knots[k];
            if let Some([a, b]) = self.fields.get_mut(k - self.first_air) {
                a.ring(q.short_s * ring, fs);
                b.ring(q.long_s * ring, fs);
            }
            self.air_dec[k] = [
                decay(q.short_s * ring, fs).powi(2),
                decay(q.long_s * ring, fs).powi(2),
                decay(6.9 * q.feed_s, fs).powi(2),
            ];
        }
    }

    pub fn reset(&mut self) {
        self.re.fill(0.0);
        self.im.fill(0.0);
        self.env = [0.0; BLOCKS];
        self.live = [false; BLOCKS];
        (self.wait, self.due, self.due_air) = ([0; 2], [0.0; BLOCKS], [0.0; KNOTS]);
        self.air = [[0.0; 3]; KNOTS];
        self.air_to = [0.0; KNOTS];
        self.ticking = false;
        self.tick_env = [0.0; KNOTS];
        for f in self.fields.iter_mut().flatten() {
            f.mem.fill(0.0);
        }
        for t in &mut self.t {
            (t.amp, t.to) = (0.0, 0.0);
        }
    }

    /// `vel` is 0..1. What still rings goes on; the new hit adds to it.
    /// `tilt` makes this hit brighter, in dB per octave around 1 kHz.
    pub fn strike(&mut self, vel: f32, tilt: f32) {
        let v = self.voice;
        let tilt = |k: f32| tilt * 0.5 * (k - 8.0);
        // The curves were taken from a firm hit
        let harder = 20.0 * (vel.max(0.01) / 0.85).log10();
        let whole = 1.55 * harder;
        let fs = self.fs;
        let spot = 6.283 * self.rng.unit();
        if self.wait[0] > 0 {
            self.arrive();
        }
        for b in 0..self.n.div_ceil(BLOCK) {
            let (lo, hi) = (b * BLOCK, ((b + 1) * BLOCK).min(self.n));
            let k = knot_of(self.hz[(lo + hi) / 2]);
            let g = whole + at(&v, k, |q| q.bright) * harder + tilt(k);
            let feed_s = at_log(&v, k, |q| q.feed_s);
            // The feed is noise; its drive per mode is measured against the strike's
            let hit = db(at(&v, k, |q| q.strike_db) + g);
            let late = db(at(&v, k, |q| q.feed_db) + g) * (2.0 / (feed_s * fs)).sqrt() * 1.225;
            self.due[b] = self.due[b].hypot(late);
            self.live[b] = true;
            for i in lo..hi {
                // Each hit lands a little elsewhere
                let near = 0.75 + 0.5 * (spot + i as f32 * 1.7).sin() * self.rng.unit();
                let (s, c) = (core::f32::consts::PI * self.rng.next()).sin_cos();
                let a = hit * self.drive[i] * near;
                self.re[i] += a * c;
                self.im[i] += a * s;
            }
        }
        self.glide = (self.glide + v.glide * vel).min(1.5 * v.glide);
        for t in &mut self.t {
            let g = whole + at(&v, t.knot, |q| q.bright) * harder + tilt(t.knot);
            t.to = (t.amp * t.amp + (t.gain * db(g)).powi(2)).sqrt() * (0.92 + 0.16 * self.rng.unit());
            if t.amp < 1e-6 {
                t.phase = 0.0;
            }
        }
        for k in self.first_air..KNOTS {
            let q = &v.knots[k];
            let g = whole + q.bright * harder + tilt(k as f32);
            let (s, f) = (db(q.strike_db + g).powi(2), db(q.feed_db + g).powi(2));
            if let Some(pair) = self.fields.get_mut(k - self.first_air) {
                for (n, share) in [1.0 - q.long_share, q.long_share].into_iter().enumerate() {
                    pair[n].hit((s * share).sqrt() * self.air_gain[k] * 0.707, &mut self.rng);
                }
                // Here the third number is how loud the late noise comes in
                let late = (f * 2.0 / (q.feed_s * fs)).sqrt() * self.air_gain[k] * (0.5 * self.voice.air_lines * fs / 64.0).sqrt();
                self.due_air[k] = self.due_air[k].hypot(late);
                self.air[k][0] = 1.0;
                continue;
            }
            self.air[k][0] += s * (1.0 - q.long_share);
            self.air[k][1] += s * q.long_share;
            self.due_air[k] += f;
        }
        for k in TICK_FROM..KNOTS {
            let q = &v.knots[k];
            self.tick_env[k] = db(q.tick_db + whole + q.bright * harder + tilt(k as f32)) * self.air_gain[k] * 0.707;
        }
        self.ticking = true;
        self.fresh = 1.0;
        // A second hit inside the wait lets the first one's late energy out early
        self.wait = [1, 1 + (v.wait_s * fs) as usize];
    }

    fn arrive(&mut self) {
        self.wait = [0, 0];
        for b in 0..BLOCKS {
            self.env[b] = self.env[b].hypot(self.due[b]);
        }
        for k in self.first_air..KNOTS {
            let (q, f) = (&self.voice.knots[k], self.due_air[k]);
            if self.fields.is_empty() {
                self.air[k][0] += f * (1.0 - q.long_share);
                self.air[k][1] += f * q.long_share;
                self.air[k][2] += f;
            } else {
                self.air[k][2] = self.air[k][2].hypot(f);
            }
        }
        self.due = [0.0; BLOCKS];
        self.due_air = [0.0; KNOTS];
    }

    #[inline]
    pub fn frame(&mut self) -> (f32, f32) {
        if self.wait[0] > 0 {
            self.wait[1] -= 1;
            if self.wait[1] == 0 {
                self.arrive();
            }
        }
        let (mut suml, mut sumr) = ([0.0_f32; 4], [0.0_f32; 4]);
        let white = self.rng.next();
        for b in 0..self.n.div_ceil(BLOCK) {
            if !self.live[b] {
                continue;
            }
            let x = white * self.env[b];
            self.env[b] = self.env[b] * self.env_dec[b] + 1e-20;
            for k in (b * BLOCK..(b + 1) * BLOCK).step_by(4) {
                let re: &mut [f32; 4] = (&mut self.re[k..k + 4]).try_into().unwrap();
                let im: &mut [f32; 4] = (&mut self.im[k..k + 4]).try_into().unwrap();
                let cos: &[f32; 4] = (&self.cos[k..k + 4]).try_into().unwrap();
                let sin: &[f32; 4] = (&self.sin[k..k + 4]).try_into().unwrap();
                let drive: &[f32; 4] = (&self.drive[k..k + 4]).try_into().unwrap();
                let left: &[f32; 4] = (&self.left[k..k + 4]).try_into().unwrap();
                let right: &[f32; 4] = (&self.right[k..k + 4]).try_into().unwrap();
                for j in 0..4 {
                    let (p, q) = (re[j], im[j]);
                    re[j] = p * cos[j] - q * sin[j] + x * drive[j];
                    im[j] = p * sin[j] + q * cos[j];
                    suml[j] += im[j] * left[j];
                    sumr[j] += im[j] * right[j];
                }
            }
        }
        let mut out = [suml[0] + suml[1] + suml[2] + suml[3], sumr[0] + sumr[1] + sumr[2] + sumr[3]];

        self.glide *= self.glide_dec;
        for t in &mut self.t {
            // A skin takes about a millisecond to get moving
            t.to *= t.dec;
            t.amp += (t.to - t.amp) * 0.02;
            t.phase += t.hz * (1.0 + self.glide) / self.fs;
            t.phase -= t.phase.floor();
            let s = t.amp * (core::f32::consts::TAU * t.phase).sin() * 1.414;
            out[0] += s * t.pan[0] * 0.707;
            out[1] += s * t.pan[1] * 0.707;
        }

        if self.ticking {
            let mut loud = 0.0;
            for k in TICK_FROM..KNOTS {
                let e = self.tick_env[k];
                self.tick_env[k] = e * self.tick_dec;
                loud += e;
                // One stick, so both ears hear nearly the same click
                let x = self.rng.next();
                for c in 0..2 {
                    out[c] += self.tick_bands[k].run(c, (x * 0.8 + self.rng.next() * 0.6) * e);
                }
            }
            self.ticking = loud > 1e-7;
        }

        let slow = self.tick % 32 == 0;
        self.fresh *= self.fresh_dec;
        let same = self.voice.shared * (0.25 + 0.75 * self.fresh);
        let (same, own) = (same.sqrt(), (1.0 - same).sqrt());
        for k in self.first_air..KNOTS {
            let e = &mut self.air[k];
            let d = &self.air_dec[k];
            if !self.fields.is_empty() {
                e[2] = e[2] * d[2].sqrt() + 1e-20;
            } else {
                for j in 0..3 {
                    e[j] *= d[j];
                }
            }
            if e[0] + e[1] < 1e-12 && self.air_to[k] < 1e-6 {
                continue;
            }
            if slow {
                self.air_to[k] = (e[0] + e[1] - e[2]).max(0.0).sqrt() * self.air_gain[k] * 0.707;
                for q in &mut self.quiver[k] {
                    *q += (1.0 + 1.6 * self.rng.next() - *q) * 0.12;
                }
            }
            let g = &mut self.bands[k];
            if let Some(pair) = self.fields.get_mut(k - self.first_air) {
                let late = e[2];
                let share = self.voice.knots[k].long_share;
                let (a, b) = pair.split_at_mut(1);
                let (p, q) = a[0].frame(self.rng.next() * late * (1.0 - share).sqrt());
                let (u, w) = b[0].frame(self.rng.next() * late * share.sqrt());
                for (c, x) in [p + u, q + w].into_iter().enumerate() {
                    out[c] += g.run(c, x);
                }
                continue;
            }
            let both = same * self.rng.next();
            for c in 0..2 {
                let x = both + own * self.rng.next();
                out[c] += g.run(c, x) * self.air_to[k] * self.quiver[k][c];
            }
        }

        self.tick += 1;
        if self.tick % 512 == 0 {
            for b in 0..self.n.div_ceil(BLOCK) {
                if self.live[b] {
                    let r = b * BLOCK..(b + 1) * BLOCK;
                    let e: f32 = self.re[r.clone()].iter().chain(&self.im[r]).map(|x| x * x).sum();
                    if e < 1e-11 && self.env[b] < 1e-9 && self.wait[0] == 0 {
                        self.live[b] = false;
                        for i in b * BLOCK..(b + 1) * BLOCK {
                            (self.re[i], self.im[i]) = (0.0, 0.0);
                        }
                    }
                }
            }
        }
        (out[0], out[1])
    }
}
