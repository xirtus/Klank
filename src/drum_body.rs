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
/// 128, the block of a web page, divides by this, so a hit between two blocks is never late.
const AHEAD: usize = 16;
const LANES: usize = 8;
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
    /// What a pair of microphones hears here: how alike the two are (1 the same, -1 opposite), and
    /// how much louder the left one is, in dB. Both belong to where the drum hangs in the kit.
    pub alike: f32,
    pub lean_db: f32,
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
    /// Seconds before the late energy starts. The stick pushes a snare's wires off the head, and
    /// they slap back about 15 ms later, sooner after a soft hit.
    pub wait_s: f32,
    /// Ring time to -60 dB of the stick's click.
    pub tick_s: f32,
    /// How much of the noise both ears share at the strike; it falls to a quarter in 20 ms.
    pub shared: f32,
    /// How fast the ringing modes trade energy, per second, at 250 Hz and at 8 kHz. Struck metal
    /// bends far enough for its modes to feed each other, so which of them stand out keeps
    /// changing; with 0 the same lines stand still until the end and it sounds like a machine.
    pub wander: [f32; 2],
    /// The fingerprint of this one piece of metal: which tones it favours, the same on every hit
    /// and in both ears. In quarter decibels, 24 to the octave from `GRAIN_FROM` up; can be empty.
    pub grain: &'static [i8],
}

/// Where a fingerprint starts, in Hz.
pub const GRAIN_FROM: f32 = 88.5;
/// Length of the filter that gives the fields the fingerprint, in seconds.
const GRAIN_S: f32 = 0.002_7;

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
    /// Mean square coming out of a delay, and how much noise per unit of it keeps the energy moving.
    power: f32,
    stir: f32,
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
    fn ring(&mut self, t60: f32, wander: f32, fs: f32) {
        for j in 0..LINES {
            self.loss[j] = (-(6.907_755 / t60.max(0.01) + wander) * self.len[j] as f32 / fs).exp();
        }
        // What `wander` takes from the lines comes back as noise. White noise here has power 1/3.
        self.stir = (3.0 * 2.0 * wander * self.mem.len() as f32 / (LINES as f32 * fs)).sqrt();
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
    fn frame(&mut self, x: f32, noise: f32) -> (f32, f32) {
        let mut y = [0.0_f32; LINES];
        for j in 0..LINES {
            y[j] = self.mem[self.from[j] + self.pos[j]] * self.loss[j];
        }
        let ears = (0.5 * (y[0] + y[1] + y[2] - y[3]), 0.5 * (y[4] + y[5] + y[6] - y[7]));
        self.power += 0.002 * (y.iter().map(|v| v * v).sum::<f32>() / LINES as f32 - self.power);
        let x = x + noise * self.stir * self.power.sqrt();
        // Every delay feeds every other one equally (a Hadamard matrix), so nothing comes back whole
        for half in [4, 2, 1] {
            for j in 0..LINES {
                if j & half == 0 {
                    (y[j], y[j | half]) = (y[j] + y[j | half], y[j] - y[j | half]);
                }
            }
        }
        for j in 0..LINES {
            self.mem[self.from[j] + self.pos[j]] = y[j] * 0.353_553 + if j % 2 == 0 { x } else { -x };
            self.pos[j] += 1;
            if self.pos[j] == self.len[j] {
                self.pos[j] = 0;
            }
        }
        ears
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
    /// What each ear hears of a mode. The left one hears its sine; the right one hears it at its
    /// own level and its own moment, so it takes a share of the cosine too.
    left: Box<[f32; MAX_MODES]>,
    right: Box<[f32; MAX_MODES]>,
    right_cos: Box<[f32; MAX_MODES]>,
    /// The bank runs `AHEAD` samples at a time, which keeps each mode in the processor's registers.
    ahead: [[f32; AHEAD]; 2],
    ahead_at: usize,
    drive: Box<[f32; MAX_MODES]>,
    hz: Box<[f32; MAX_MODES]>,
    env: [f32; BLOCKS],
    env_dec: [f32; BLOCKS],
    /// Noise that brings back what the modes lose to `wander`, and how much of it per unit of level.
    stir: [f32; BLOCKS],
    stir_gain: [f32; BLOCKS],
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
    lean: [f32; KNOTS],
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
    /// The fingerprint as a filter for the fields, and the last samples of each ear twice over.
    print: Vec<f32>,
    past: [Vec<f32>; 2],
    past_at: usize,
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
fn wander_at(v: &Voice, k: f32) -> f32 {
    // Knots 4 and 14 are 250 Hz and 8 kHz
    let w = ((k - 4.0) / 10.0).clamp(0.0, 1.0);
    v.wander[0] * (1.0 - w) + v.wander[1] * w
}
/// The fingerprint at a frequency, in decibels.
fn grain_at(v: &Voice, hz: f32) -> f32 {
    if v.grain.len() < 2 {
        return 0.0;
    }
    let x = (24.0 * (hz.max(1.0) / GRAIN_FROM).log2() - 0.5).clamp(0.0, (v.grain.len() - 1) as f32);
    let i = (x as usize).min(v.grain.len() - 2);
    let w = x - i as f32;
    0.25 * (v.grain[i] as f32 * (1.0 - w) + v.grain[i + 1] as f32 * w)
}
/// Sine of a phase from 0 to 1, to within 4e-6 and much cheaper than the library's in a browser.
fn sine(phase: f32) -> f32 {
    let x = 0.5 - phase;
    let x = core::f32::consts::TAU * if x > 0.25 { 0.5 - x } else if x < -0.25 { -0.5 - x } else { x };
    let q = x * x;
    x * (1.0 - q / 6.0 * (1.0 - q / 20.0 * (1.0 - q / 42.0 * (1.0 - q / 72.0))))
}
/// Energy a mode gives in its first 0.6 s when it shrinks by `turn` every sample.
fn given(turn: f32, fs: f32) -> f32 {
    let rate = (-2.0 * turn.ln() * fs).max(0.1);
    (1.0 - (-0.6 * rate).exp()) / rate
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
            cos: z(), sin: z(), re: z(), im: z(), left: z(), right: z(), right_cos: z(), ahead: [[0.0; AHEAD]; 2], ahead_at: AHEAD, drive: z(), hz: z(),
            env: [0.0; BLOCKS], env_dec: [0.0; BLOCKS], stir: [0.0; BLOCKS], stir_gain: [0.0; BLOCKS], live: [false; BLOCKS],
            t: Vec::with_capacity(voice.tones.len()), wait: [0; 2], due: [0.0; BLOCKS], due_air: [0.0; KNOTS], glide: 0.0, glide_dec: 0.0,
            first_air: KNOTS, bands: [Band::default(); KNOTS], air: [[0.0; 3]; KNOTS], air_dec: [[0.0; 3]; KNOTS],
            air_gain: [0.0; KNOTS], lean: [1.0; KNOTS], air_to: [0.0; KNOTS], quiver: [[1.0; 2]; KNOTS], tick_bands: [Band::default(); KNOTS], tick_env: [0.0; KNOTS], tick_dec: 0.0, ticking: false, fresh: 0.0, fresh_dec: 0.0, fields: Vec::new(), print: Vec::new(), past: [Vec::new(), Vec::new()], past_at: 0,
            rng: Lcg(seed | 1), tick: 0,
        };
        if voice.air_lines > 0.0 {
            let mut place = Lcg(0xF1E1D | 1);
            let samples = (0.5 * voice.air_lines * b.fs) as usize;
            let first = (0..KNOTS).find(|&k| hz_of(k as f32) >= voice.air_from * 0.99).unwrap_or(KNOTS);
            b.fields = (first..KNOTS).map(|_| [Field::new(samples, &mut place), Field::new(samples, &mut place)]).collect();
        }
        if voice.air_lines > 0.0 && !voice.grain.is_empty() {
            let taps = ((GRAIN_S * b.fs) as usize).div_ceil(8) * 8;
            b.print = vec![0.0; taps];
            b.past = [vec![0.0; 2 * taps], vec![0.0; 2 * taps]];
        }
        b.tune(pitch, ring);
        b
    }

    /// Power both ears together get from a mode.
    fn heard(&self, i: usize) -> f32 {
        self.left[i].powi(2) + self.right[i].powi(2) + self.right_cos[i].powi(2)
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
            let r = decay(t60 * ring * spread, fs) * (-wander_at(&v, k) / fs).exp();
            let (s, c) = (core::f32::consts::TAU * hz / fs).sin_cos();
            self.hz[i] = f;
            self.cos[i] = r * c;
            self.sin[i] = r * s;
            // energy per mode: the knot's energy shared by the modes in its half octave
            let width = f * 0.35;
            let share = at_log(&v, k, |q| q.long_share).clamp(0.0, 1.0);
            let part = if long { 2.0 * share } else { 2.0 * (1.0 - share) };
            // Rayleigh spread: some modes hardly speak at this spot of the drum, or at this ear
            let same = at(&v, k, |q| q.alike).clamp(-1.0, 1.0);
            let own = (1.0 - same * same).sqrt();
            let lean = db(0.5 * at(&v, k, |q| q.lean_db));
            let mut level = || (-(1.0 - 0.999 * place.unit()).ln()).sqrt();
            let (l, r) = (level(), level());
            let (s, c) = (core::f32::consts::TAU * place.unit()).sin_cos();
            self.left[i] = lean * l;
            self.right[i] = (same * l + own * r * c) / lean;
            self.right_cos[i] = own * r * s / lean;
            // One noise feeds all modes. If they all answered it in step, their skirts would add up
            // to a rumble, so half of them answer upside down
            let way = if place.unit() < 0.5 { 1.0 } else { -1.0 };
            self.drive[i] = if f * pitch < 0.46 * fs { way * (part * gap / width).sqrt() } else { 0.0 };
            self.n += 1;
        }
        // Chance spreads the modes, the fingerprint says how strong each narrow stretch of them is
        let mut i = 0;
        while i < self.n && !v.grain.is_empty() {
            let cell = |f: f32| (24.0 * (f / GRAIN_FROM).log2()).floor();
            let mut end = i;
            let (mut sum, mut want) = (0.0, 0.0);
            while end < self.n && cell(self.hz[end]) == cell(self.hz[i]) {
                let heard = self.heard(end);
                let power = self.drive[end] * self.drive[end];
                // The fingerprint was taken over the first part of the ring, so a mode counts for
                // what it gives in that time, not for how hard it starts
                let k = knot_of(self.hz[end]);
                let share = at_log(&v, k, |q| q.long_share).clamp(0.0, 1.0);
                let usual = (1.0 - share) * given(decay(at_log(&v, k, |q| q.short_s) * ring, fs), fs)
                    + share * given(decay(at_log(&v, k, |q| q.long_s) * ring, fs), fs);
                let turn = self.cos[end].hypot(self.sin[end]) * (wander_at(&v, k) / fs).exp();
                sum += 0.5 * heard * power * given(turn, fs);
                want += power * usual * db(grain_at(&v, self.hz[end])).powi(2);
                end += 1;
            }
            let g = (want / sum.max(1e-9)).sqrt();
            self.drive[i..end].iter_mut().for_each(|d| *d *= g);
            i = end;
        }
        // Luck must not make a whole region louder or softer than its curve says
        for k in 0..KNOTS as i32 {
            let (lo, hi) = (hz_of(k as f32 - 0.5), hz_of(k as f32 + 0.5));
            let here = |f: f32| f >= lo && f < hi;
            let mut sum = 0.0;
            for i in 0..self.n {
                if here(self.hz[i]) {
                    let heard = self.heard(i);
                    sum += self.drive[i] * self.drive[i] * 0.5 * heard;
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
            let k = knot_of(self.hz[i].max(62.5));
            self.env_dec[b] = decay(6.9 * at_log(&v, k, |q| q.feed_s), fs);
            let drive: f32 = self.drive[b * BLOCK..(b + 1) * BLOCK].iter().map(|x| x * x).sum();
            self.stir_gain[b] = (3.0 * 2.0 * wander_at(&v, k) / (fs * drive.max(1e-9))).sqrt();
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
        self.engrave(pitch);
        self.first_air = (0..KNOTS).find(|&k| hz_of(k as f32) >= v.air_from * 0.99).unwrap_or(KNOTS);
        self.tick_dec = decay(v.tick_s, fs);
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
            self.lean[k] = db(0.5 * v.knots[k].lean_db);
            if k < self.first_air {
                continue;
            }
            let q = &v.knots[k];
            if let Some([a, b]) = self.fields.get_mut(k - self.first_air) {
                a.ring(q.short_s * ring, wander_at(&v, k as f32), fs);
                b.ring(q.long_s * ring, wander_at(&v, k as f32), fs);
            }
            self.air_dec[k] = [
                decay(q.short_s * ring, fs).powi(2),
                decay(q.long_s * ring, fs).powi(2),
                decay(6.9 * q.feed_s, fs).powi(2),
            ];
        }
    }

    /// The shortest filter with the fingerprint's colour: its logarithm's cosine series, folded
    /// onto positive time, then exponentiated term by term.
    fn engrave(&mut self, pitch: f32) {
        const GRID: usize = 512;
        let taps = self.print.len();
        if taps == 0 {
            return;
        }
        let mut tone = [0.0_f32; GRID + 1];
        for (i, t) in tone.iter_mut().enumerate() {
            let hz = 0.5 * self.fs * i as f32 / GRID as f32 / pitch;
            // Nothing sounds through this filter below the fields, so it stays flat there
            let on = (4.0 * (hz / self.voice.air_from).log2() + 3.0).clamp(0.0, 1.0);
            *t = on * grain_at(&self.voice, hz) * core::f32::consts::LN_10 / 20.0;
        }
        let wave: [f32; 2 * GRID] = core::array::from_fn(|i| (core::f32::consts::PI * i as f32 / GRID as f32).cos());
        let mut series = [0.0_f32; GRID];
        for (n, c) in series.iter_mut().enumerate().take(taps.min(GRID)) {
            let mut sum = 0.5 * (tone[0] + if n % 2 == 0 { tone[GRID] } else { -tone[GRID] });
            for (i, t) in tone.iter().enumerate().take(GRID).skip(1) {
                sum += t * wave[(i * n) % (2 * GRID)];
            }
            *c = sum / GRID as f32 * if n == 0 { 1.0 } else { 2.0 };
        }
        self.print[0] = series[0].exp();
        for n in 1..taps {
            let sum: f32 = (1..=n.min(GRID - 1)).map(|k| k as f32 * series[k] * self.print[n - k]).sum();
            self.print[n] = sum / n as f32;
        }
    }

    /// Both ears of the fields through the fingerprint.
    #[inline]
    fn engraved(&mut self, x: [f32; 2]) -> [f32; 2] {
        let taps = self.print.len();
        if taps == 0 {
            return x;
        }
        // Written twice, the last `taps` samples always lie in one piece, newest first
        self.past_at = if self.past_at == 0 { taps - 1 } else { self.past_at - 1 };
        let at = self.past_at;
        let mut y = [0.0; 2];
        for ((past, x), y) in self.past.iter_mut().zip(x).zip(&mut y) {
            (past[at], past[at + taps]) = (x, x);
            let mut sum = [0.0_f32; 8];
            for (a, b) in past[at..at + taps].chunks_exact(8).zip(self.print.chunks_exact(8)) {
                for j in 0..8 {
                    sum[j] += a[j] * b[j];
                }
            }
            *y = sum.iter().sum();
        }
        y
    }

    pub fn reset(&mut self) {
        self.past.iter_mut().for_each(|p| p.fill(0.0));
        self.re.fill(0.0);
        self.im.fill(0.0);
        self.env = [0.0; BLOCKS];
        self.stir = [0.0; BLOCKS];
        self.live = [false; BLOCKS];
        self.ahead_at = AHEAD;
        (self.wait, self.due, self.due_air) = ([0; 2], [0.0; BLOCKS], [0.0; KNOTS]);
        self.air = [[0.0; 3]; KNOTS];
        self.air_to = [0.0; KNOTS];
        self.ticking = false;
        self.tick_env = [0.0; KNOTS];
        for f in self.fields.iter_mut().flatten() {
            f.mem.fill(0.0);
            f.power = 0.0;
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
        self.wait = [1, 1 + (v.wait_s * (0.6 + 0.47 * vel) * fs) as usize];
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

    fn run_modes(&mut self) {
        self.ahead_at = 0;
        let mut sum = [[[0.0_f32; LANES]; AHEAD]; 2];
        let [sum_l, sum_r] = &mut sum;
        let white: [f32; AHEAD] = core::array::from_fn(|_| self.rng.next());
        let other: [f32; AHEAD] = core::array::from_fn(|_| self.rng.next());
        let slot = self.tick / AHEAD;
        for b in 0..self.n.div_ceil(BLOCK) {
            if !self.live[b] {
                continue;
            }
            if (slot + b) % 4 == 0 && self.stir_gain[b] > 0.0 {
                let r = b * BLOCK..(b + 1) * BLOCK;
                let e: f32 = self.re[r.clone()].iter().chain(&self.im[r]).map(|x| x * x).sum();
                self.stir[b] = e.sqrt() * self.stir_gain[b];
            }
            let push: [f32; AHEAD] = core::array::from_fn(|i| {
                let x = white[i] * self.env[b] + other[i] * self.stir[b];
                self.env[b] = self.env[b] * self.env_dec[b] + 1e-20;
                x
            });
            for k in (b * BLOCK..(b + 1) * BLOCK).step_by(LANES) {
                let load = |a: &[f32; MAX_MODES]| -> [f32; LANES] { a[k..k + LANES].try_into().unwrap() };
                let (mut re, mut im) = (load(&self.re), load(&self.im));
                let (cos, sin, drive) = (load(&self.cos), load(&self.sin), load(&self.drive));
                let (left, right, right_cos) = (load(&self.left), load(&self.right), load(&self.right_cos));
                for i in 0..AHEAD {
                    let (l, r) = (&mut sum_l[i], &mut sum_r[i]);
                    for j in 0..LANES {
                        let (p, q) = (re[j], im[j]);
                        re[j] = p * cos[j] - q * sin[j] + push[i] * drive[j];
                        im[j] = p * sin[j] + q * cos[j];
                        l[j] += im[j] * left[j];
                        r[j] += im[j] * right[j] + re[j] * right_cos[j];
                    }
                }
                self.re[k..k + LANES].copy_from_slice(&re);
                self.im[k..k + LANES].copy_from_slice(&im);
            }
        }
        self.ahead = sum.map(|ear| ear.map(|x| x.iter().sum()));
    }

    #[inline]
    pub fn frame(&mut self) -> (f32, f32) {
        if self.wait[0] > 0 {
            self.wait[1] -= 1;
            if self.wait[1] == 0 {
                self.arrive();
            }
        }
        if self.ahead_at == AHEAD {
            self.run_modes();
        }
        let mut out = [self.ahead[0][self.ahead_at], self.ahead[1][self.ahead_at]];
        self.ahead_at += 1;

        self.glide *= self.glide_dec;
        for t in &mut self.t {
            // A skin takes about a millisecond to get moving
            t.to *= t.dec;
            t.amp += (t.to - t.amp) * 0.02;
            t.phase += t.hz * (1.0 + self.glide) / self.fs;
            t.phase -= t.phase.floor();
            let s = t.amp * sine(t.phase) * 1.414;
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
                    let lean = if c == 0 { self.lean[k] } else { 1.0 / self.lean[k] };
                    out[c] += self.tick_bands[k].run(c, (x * 0.8 + self.rng.next() * 0.6) * e * lean);
                }
            }
            self.ticking = loud > 1e-7;
        }

        let slow = self.tick % 32 == 0;
        self.fresh *= self.fresh_dec;
        let same = self.voice.shared * (0.25 + 0.75 * self.fresh);
        let (same, own) = (same.sqrt(), (1.0 - same).sqrt());
        let mut shimmer = [0.0_f32; 2];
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
                let (p, q) = a[0].frame(self.rng.next() * late * (1.0 - share).sqrt(), self.rng.next());
                let (u, w) = b[0].frame(self.rng.next() * late * share.sqrt(), self.rng.next());
                let lean = self.lean[k];
                for (c, x) in [(p + u) * lean, (q + w) / lean].into_iter().enumerate() {
                    shimmer[c] += g.run(c, x);
                }
                continue;
            }
            let both = same * self.rng.next();
            for c in 0..2 {
                let x = both + own * self.rng.next();
                out[c] += g.run(c, x) * self.air_to[k] * self.quiver[k][c];
            }
        }

        if !self.fields.is_empty() {
            let [l, r] = self.engraved(shimmer);
            out[0] += l;
            out[1] += r;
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
