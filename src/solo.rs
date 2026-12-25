//! Drum solos written as scores: hits, chokes and setting moves on an eight-slot [`Kit`].
//!
//! The first five play Klank as drums. The last three do what no drum can: change what the drum is
//! made of while it is being rolled, roll so fast that the roll becomes a note, and play a phrase
//! on a single strike that is never repeated.

use crate::dsp::Rng;
use crate::instrument::PmsInstrument;
use crate::kit::{Kit, SLOTS};
use crate::klank::{Klank, KlankPreset, KLANK_CONTROLS};
use KlankPreset::*;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Hit { note: u8, vel: u8, pos: f64 },
    Choke,
    /// Normalized value of a control, by index in [`KLANK_CONTROLS`].
    Set { control: usize, value: f64 },
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub at: f64,
    pub slot: usize,
    pub action: Action,
}

#[derive(Clone, Debug)]
pub struct SlotSetup {
    pub preset: KlankPreset,
    pub gain: f32,
    pub pan: f32,
    pub choke_group: u8,
    pub controls: Vec<(usize, f64)>,
}

/// One setting being turned from `t0` to `t1` (seconds).
#[derive(Clone, Copy, Debug)]
pub struct Move {
    pub slot: usize,
    pub control: usize,
    pub t0: f64,
    pub t1: f64,
    pub from: f64,
    pub to: f64,
}

#[derive(Clone, Debug)]
pub struct Solo {
    pub name: &'static str,
    pub about: &'static str,
    pub slots: Vec<SlotSetup>,
    /// Sorted by time.
    pub events: Vec<Event>,
    pub moves: Vec<Move>,
    pub cues: Vec<(f64, &'static str)>,
    pub seconds: f64,
}

type Entry = (&'static str, &'static str, fn() -> Solo);

/// Every solo: name, one line about it, and the function that writes the score.
pub fn solos() -> &'static [Entry] {
    &[
        ("Around the Kit", "Rock kit: groove, linear sextuplets, buzz roll, toms that dive", around_the_kit),
        ("Trading Fours", "Swinging ride, brushes and rim clicks, trading four bars at a time", trading_fours),
        ("Thunder Row", "Big barrel drums: an accelerating call, stick clicks, one last roll", thunder_row),
        ("Tihai", "Hand drums in sixteen beats: bass drum bends, fast rolls, a phrase told three times", tihai),
        ("Corner Rumba", "Congas, bongos, bell and clave with a bongo solo on top", corner_rumba),
        ("Shapeshifter", "One roll that never stops while the drum turns from skin to steel to wood", shapeshifter),
        ("The Roll That Sings", "A click roll speeds up until it is a note, then plays a tune", roll_that_sings),
        ("One Strike", "Four strikes, no more: every other note is played by turning settings", one_strike),
    ]
}

fn control(id: &str) -> usize {
    KLANK_CONTROLS.iter().position(|c| c.id == id).unwrap_or_else(|| panic!("no control named {id}"))
}

/// Writes a [`Solo`] in beats.
struct Score {
    beat: f64,
    /// Timing scatter in seconds; hands are never on the grid.
    loose: f64,
    rng: Rng,
    solo: Solo,
}

impl Score {
    fn new(bpm: f64, loose_ms: f64, kit: &[(KlankPreset, f32, f32)]) -> Self {
        let slots = kit
            .iter()
            .map(|&(preset, gain, pan)| SlotSetup { preset, gain, pan, choke_group: 0, controls: Vec::new() })
            .collect();
        Self {
            beat: 60.0 / bpm,
            loose: loose_ms * 0.001,
            rng: Rng::new(0x5010),
            solo: Solo {
                name: "",
                about: "",
                slots,
                events: Vec::new(),
                moves: Vec::new(),
                cues: Vec::new(),
                seconds: 0.0,
            },
        }
    }

    /// A setting the kit starts with.
    fn setup(&mut self, slot: usize, id: &str, value: f64) {
        self.solo.slots[slot].controls.push((control(id), value));
    }

    /// Where a setting stands before anything moves it.
    fn base(&self, slot: usize, id: &str) -> f64 {
        let s = &self.solo.slots[slot];
        let idx = control(id);
        let own = s.controls.iter().rev().find(|c| c.0 == idx).map(|c| c.1);
        own.unwrap_or_else(|| Klank::new(s.preset, 48_000.0, 1).get_control(id).unwrap_or(0.0))
    }

    fn push(&mut self, beat: f64, slot: usize, action: Action) {
        self.solo.events.push(Event { at: (beat * self.beat).max(0.0), slot, action });
    }

    fn hit(&mut self, beat: f64, slot: usize, note: u8, vel: f64, pos: f64) {
        let late = self.rng.next_bipolar() * self.loose / self.beat;
        let vel = (vel + self.rng.next_bipolar() * 4.0).clamp(8.0, 127.0) as u8;
        let pos = (pos + self.rng.next_bipolar() * 0.05).clamp(0.0, 0.95);
        self.push(beat + late, slot, Action::Hit { note, vel, pos });
    }

    /// `text` is one character per step, `div` steps per beat; `who` names each character's drums.
    /// `.` rests, blanks and bar lines are only for the eye.
    fn line(&mut self, beat: f64, div: f64, text: &str, who: &dyn Fn(char) -> &'static [Stroke]) {
        for (i, c) in text.chars().filter(|c| !matches!(c, ' ' | '|')).enumerate() {
            for &(slot, note, vel, pos) in who(c) {
                self.hit(beat + i as f64 / div, slot, note, vel, pos);
            }
        }
    }

    /// Even roll from beat `a` to `b`, velocity and strike place moving in a straight line.
    #[allow(clippy::too_many_arguments)]
    fn roll(&mut self, slot: usize, note: u8, (a, b): (f64, f64), div: f64, vel: (f64, f64), pos: (f64, f64)) {
        let n = ((b - a) * div).round() as usize;
        for i in 0..n {
            let t = i as f64 / n.max(1) as f64;
            self.hit(a + i as f64 / div, slot, note, vel.0 + t * (vel.1 - vel.0), pos.0 + t * (pos.1 - pos.0));
        }
    }

    fn set(&mut self, beat: f64, slot: usize, id: &str, value: f64) {
        self.turn(slot, id, (beat, beat), value, value);
    }

    /// Turn a setting from `from` to `to` between two beats.
    fn turn(&mut self, slot: usize, id: &str, (a, b): (f64, f64), from: f64, to: f64) {
        self.turn_idx(slot, control(id), (a, b), from, to);
    }

    fn turn_idx(&mut self, slot: usize, control: usize, (a, b): (f64, f64), from: f64, to: f64) {
        const STEP_S: f64 = 0.012;
        let n = ((b - a) * self.beat / STEP_S).ceil().max(0.0) as usize;
        for i in 0..=n {
            let t = if n == 0 { 1.0 } else { i as f64 / n as f64 };
            self.push(a + t * (b - a), slot, Action::Set { control, value: from + t * (to - from) });
        }
        self.solo.moves.push(Move { slot, control, t0: a * self.beat, t1: b * self.beat, from, to });
    }

    /// Turn every knob of the drum at once, from one preset's place to another's.
    fn morph(&mut self, slot: usize, span: (f64, f64), from: KlankPreset, to: KlankPreset) {
        // Choices, rooms and stage places stay; everything that is a dial moves.
        const STAY: &[&str] = &[
            "preset", "muffler", "multi_bypass", "character_timbre", "kb_track", "kb_track_res_modal", "voices",
            "room_size", "ambience", "stage_x", "stage_y", "main_level", "imp_mode", "imp_fm_seed", "room_enabled",
            "absorption", "reverb_mod", "source_delay_mode", "mic_position", "mic_spread", "direct_mono",
            "note_release", "note_release_amount", "release_mode", "random_velocity", "legato_velocity",
            "legato_mode", "ring_limit", "auto_level", "kb_pitch_offset", "wear_amount",
        ];
        let (a, b) = (Klank::new(from, 48_000.0, 1), Klank::new(to, 48_000.0, 1));
        for (i, c) in KLANK_CONTROLS.iter().enumerate() {
            let (Some(x), Some(y)) = (a.get_control(c.id), b.get_control(c.id)) else { continue };
            if STAY.contains(&c.id) || (x - y).abs() < 1e-3 {
                continue;
            }
            if c.id == "modal_geometry" {
                self.push(0.5 * (span.0 + span.1), slot, Action::Set { control: i, value: y });
            } else {
                self.turn_idx(slot, i, span, x, y);
            }
        }
    }

    fn cue(&mut self, beat: f64, text: &'static str) {
        self.solo.cues.push((beat * self.beat, text));
    }

    fn finish(mut self, entry: usize, tail_s: f64) -> Solo {
        let (name, about, _) = solos()[entry];
        self.solo.events.sort_by(|a, b| a.at.total_cmp(&b.at));
        let last = self.solo.events.last().map_or(0.0, |e| e.at);
        Solo { name, about, seconds: last + tail_s, ..self.solo }
    }
}

/// Slot, note, velocity, strike place.
type Stroke = (usize, u8, f64, f64);

fn around_the_kit() -> Solo {
    let mut s = Score::new(
        122.0,
        3.0,
        &[
            (StudioKick, 1.0, 0.0),
            (MapleSnare, 0.95, -0.05),
            (StudioTom, 1.0, 0.0),
            (TightHiHat, 0.42, -0.35),
            (OpenHiHat, 0.40, -0.35),
            (BronzeCrash, 0.62, 0.35),
            (StickRide, 0.45, 0.4),
        ],
    );
    s.solo.slots[3].choke_group = 1;
    s.solo.slots[4].choke_group = 1;
    let kit = |c: char| -> &'static [Stroke] {
        match c {
            'K' => &[(0, 36, 118.0, 0.1)],
            'k' => &[(0, 36, 92.0, 0.1)],
            'S' => &[(1, 60, 118.0, 0.3)],
            's' => &[(1, 60, 82.0, 0.35)],
            'g' => &[(1, 60, 44.0, 0.45)],
            'H' => &[(2, 51, 116.0, 0.2)],
            'h' => &[(2, 51, 84.0, 0.25)],
            'M' => &[(2, 46, 118.0, 0.2)],
            'm' => &[(2, 46, 86.0, 0.25)],
            'L' => &[(2, 40, 122.0, 0.2)],
            'l' => &[(2, 40, 92.0, 0.25)],
            'x' => &[(3, 60, 98.0, 0.5)],
            '-' => &[(3, 60, 62.0, 0.3)],
            'o' => &[(4, 60, 104.0, 0.6)],
            'C' => &[(5, 60, 112.0, 0.7), (0, 36, 118.0, 0.1)],
            'R' => &[(6, 60, 100.0, 0.5)],
            'U' => &[(1, 60, 122.0, 0.3), (2, 40, 118.0, 0.2)],
            _ => &[],
        }
    };
    s.cue(0.0, "Groove");
    s.line(0.0, 4.0, "C-x- x-x- x-x- x-o- | x-x- x-x- x-x- x-o-", &kit);
    s.line(0.0, 4.0, "..k. ...K K.k. .... | K.k. ...K K.K. ....", &kit);
    s.line(0.0, 4.0, ".... S..g .g.. S..g | .... S..g .g.. SsSS", &kit);
    s.cue(8.0, "Accents on the snare");
    s.line(8.0, 4.0, "Cggs ggSg gSgg SgSg | gSgg Sggs gHhM mLlL", &kit);
    s.line(8.0, 4.0, ".... k... k... k... | k... k... k... k...", &kit);
    s.cue(16.0, "Round the toms");
    s.line(16.0, 4.0, "CsHh MmLl SsHh MmLl | SHsh MLml HhMm LlKk", &kit);
    s.cue(24.0, "Hands and feet, six to the beat");
    s.line(24.0, 6.0, "CgHhKk SgMmKk SgLlKk HhMmKk | SgHhKk MmLlKk SsHhMm LlLlKk", &kit);
    s.cue(32.0, "Buzz roll, brighter and tighter");
    s.roll(1, 60, (32.0, 39.5), 12.0, (26.0, 118.0), (0.7, 0.15));
    let wires = s.base(1, "snare_wire_tension");
    s.turn(1, "snare_wire_tension", (32.0, 39.5), 0.1, 1.0);
    s.turn(1, "m5_tune", (32.0, 39.5), 0.5, 0.62);
    s.line(32.0, 1.0, "KkKkKkKk", &kit);
    s.line(39.5, 4.0, "SS", &kit);
    s.set(40.0, 1, "snare_wire_tension", wires);
    s.set(40.0, 1, "m5_tune", 0.5);
    s.cue(40.0, "Toms that dive");
    s.line(40.0, 4.0, "C.H. H.M. M.L. L.kk | HhHh MmMm LlLl LlLl", &kit);
    s.turn(2, "m5_tune", (44.0, 48.0), 0.62, 0.36);
    s.cue(48.0, "Out");
    s.line(48.0, 4.0, "C..C ..C. UUUU C...", &kit);
    s.finish(0, 3.4)
}

fn trading_fours() -> Solo {
    let mut s = Score::new(
        168.0,
        5.0,
        &[
            (StickRide, 0.62, 0.35),
            (WireBrushSnare, 0.85, -0.1),
            (StudioKick, 0.62, 0.0),
            (TightHiHat, 0.34, -0.35),
            (SideStick, 0.85, -0.12),
            (StudioTom, 0.85, 0.1),
            (BronzeCrash, 0.42, -0.3),
            (MapleSnare, 0.72, -0.05),
        ],
    );
    // A small wooden kit, tuned up
    s.setup(2, "m5_tune", 0.66);
    s.setup(5, "m5_tune", 0.70);
    s.setup(7, "m5_tune", 0.62);
    let kit = |c: char| -> &'static [Stroke] {
        match c {
            'R' => &[(0, 60, 98.0, 0.45)],
            'r' => &[(0, 60, 66.0, 0.55)],
            'B' => &[(1, 60, 98.0, 0.5)],
            'b' => &[(1, 60, 56.0, 0.6)],
            'K' => &[(2, 36, 100.0, 0.15)],
            'k' => &[(2, 36, 44.0, 0.15)],
            'f' => &[(3, 60, 74.0, 0.2)],
            '!' => &[(4, 60, 100.0, 0.5)],
            'i' => &[(4, 60, 64.0, 0.5)],
            'H' => &[(5, 51, 108.0, 0.25)],
            'h' => &[(5, 51, 74.0, 0.3)],
            'L' => &[(5, 42, 110.0, 0.25)],
            'l' => &[(5, 42, 78.0, 0.3)],
            'C' => &[(6, 60, 104.0, 0.7), (2, 36, 104.0, 0.1)],
            'S' => &[(7, 60, 108.0, 0.35)],
            's' => &[(7, 60, 70.0, 0.4)],
            'g' => &[(7, 60, 36.0, 0.5)],
            _ => &[],
        }
    };
    let time = |s: &mut Score, bar: f64, comp: &str| {
        for b in 0..4 {
            let at = (bar + b as f64) * 4.0;
            s.line(at, 3.0, "R..R.rR..R.r", &kit);
            s.line(at, 3.0, "...f.....f..", &kit);
            s.line(at, 1.0, "kkkk", &kit);
        }
        s.line(bar * 4.0, 3.0, comp, &kit);
    };
    let feet = |s: &mut Score, bar: f64| {
        for b in 0..4 {
            s.line((bar + b as f64) * 4.0, 1.0, ".f.f", &kit);
        }
    };
    s.cue(0.0, "Time on the ride, brushes underneath");
    time(&mut s, 0.0, "......B..... ..b...B....b ......B..b.. ..B..K..B.bB");
    s.cue(16.0, "Four bars of snare and toms");
    feet(&mut s, 4.0);
    s.line(16.0, 3.0, "C.sS.ss.Sg.s S.gs.SgsS.gg H.hL.lH.hL.l SsSHhHLlLK.K", &kit);
    s.cue(32.0, "Rim clicks over the ride");
    time(&mut s, 8.0, "!.....!....i ...!.....!.. !.....!....i ...!..!..B.B");
    s.cue(48.0, "The kit is tuned by hand while it plays");
    feet(&mut s, 12.0);
    s.line(48.0, 3.0, "C.HhHhL.hHhH LlLHhHLlLHhH S.sS.sH.hL.l SssSssHhhLll", &kit);
    s.turn(5, "m5_tune", (49.0, 52.0), 0.70, 0.90);
    s.turn(5, "m5_tune", (52.0, 56.0), 0.90, 0.52);
    s.turn(5, "m5_tune", (58.0, 63.0), 0.52, 0.78);
    s.line(64.0, 3.0, "C..C.....!.. C...........", &kit);
    s.finish(1, 3.2)
}

fn thunder_row() -> Solo {
    let mut s = Score::new(
        104.0,
        4.0,
        &[
            (OdaikoTaiko, 1.0, 0.0),
            (OdaikoTaiko, 0.80, -0.3),
            (HighBongo, 0.62, 0.35),
            (TempleBlock, 0.55, 0.25),
            (ConcertBassDrum, 0.95, 0.0),
            (KettleTimpani, 0.7, 0.2),
            (BronzeCrash, 0.45, -0.3),
        ],
    );
    for slot in [0, 1, 2, 3] {
        s.setup(slot, "kb_track", 1.0);
    }
    let row = |c: char| -> &'static [Stroke] {
        match c {
            'D' => &[(0, 56, 122.0, 0.1), (4, 48, 104.0, 0.2)],
            'd' => &[(0, 56, 92.0, 0.2)],
            'O' => &[(1, 63, 116.0, 0.2)],
            'o' => &[(1, 63, 82.0, 0.3)],
            'T' => &[(2, 66, 110.0, 0.4)],
            't' => &[(2, 66, 72.0, 0.5)],
            'k' => &[(3, 58, 92.0, 0.6)],
            'K' => &[(3, 58, 116.0, 0.6)],
            'P' => &[(5, 43, 112.0, 0.6)],
            'C' => &[(6, 60, 112.0, 0.7), (0, 56, 124.0, 0.1), (4, 48, 118.0, 0.2)],
            _ => &[],
        }
    };
    s.cue(0.0, "A call that speeds up");
    // The old opening: each gap a little shorter than the one before, softer as it blurs
    let (mut beat, mut gap, mut i) = (0.0, 1.5, 0);
    while beat < 11.5 {
        let t = beat / 11.5;
        s.hit(beat, 0, 56, 122.0 - 66.0 * t, 0.1 + 0.5 * t);
        if i % 2 == 1 {
            s.hit(beat, 1, 63, 104.0 - 58.0 * t, 0.2 + 0.5 * t);
        }
        gap = (gap * 0.87_f64).max(0.11);
        beat += gap;
        i += 1;
    }
    s.turn(0, "ambience", (0.0, 11.5), 0.62, 0.28);
    s.cue(12.0, "The row answers");
    s.line(12.0, 4.0, "D.d.D.dd D.d.Oooo | D.d.D.dd O.oOK.kk", &row);
    s.line(12.0, 4.0, "T.ttT.tt T.ttT.tt | T.ttT.tt T.ttT.tt", &row);
    s.cue(20.0, "Sticks on the rim");
    s.line(20.0, 4.0, "D..D..D. KkkKkkKk | D..D..D. OooOooOo", &row);
    s.line(20.0, 4.0, "ttTttTtt ........ | ttTttTtt TttTttTt", &row);
    s.cue(28.0, "Skins slacken and tighten under the hands");
    s.line(28.0, 4.0, "DdddDddd DdddDddd | OoooOooo DdDdOoOo", &row);
    s.line(28.0, 1.0, "PPPPPPPP", &row);
    s.turn(0, "m5_tune", (28.0, 32.0), 0.5, 0.74);
    s.turn(0, "m5_tune", (32.0, 36.0), 0.74, 0.5);
    s.turn(1, "m5_tune", (32.0, 36.0), 0.5, 0.78);
    s.cue(36.0, "Everyone");
    s.line(36.0, 4.0, "D.OoD.Oo DdOoDdOo", &row);
    s.line(36.0, 4.0, "T.tkT.tk TtTtTtTt", &row);
    s.roll(0, 56, (40.0, 43.5), 8.0, (44.0, 124.0), (0.6, 0.1));
    s.roll(1, 63, (40.0, 43.5), 8.0, (36.0, 118.0), (0.6, 0.1));
    s.set(39.9, 1, "m5_tune", 0.5);
    s.line(44.0, 2.0, "C.C...C", &row);
    s.finish(2, 4.0)
}

fn tihai() -> Solo {
    let mut s = Score::new(
        96.0,
        2.5,
        &[
            (DayanTabla, 0.85, 0.22),
            (DayanTabla, 0.70, 0.22),
            (BayanTabla, 1.0, -0.22),
            (MidTabla, 0.62, 0.15),
            (BayanTabla, 0.75, -0.22),
        ],
    );
    // Closed strokes are the same drums with the ring stopped by the hand
    s.setup(1, "ring_limit", 0.12);
    s.setup(1, "imp_pitch", 0.85);
    s.setup(3, "ring_limit", 0.16);
    s.setup(4, "ring_limit", 0.10);
    let bol = |c: char| -> &'static [Stroke] {
        match c {
            'D' => &[(0, 60, 112.0, 0.8), (2, 48, 112.0, 0.4)],
            'N' => &[(0, 60, 104.0, 0.85)],
            'n' => &[(0, 60, 80.0, 0.85)],
            'I' => &[(0, 60, 92.0, 0.3), (2, 48, 98.0, 0.4)],
            't' => &[(1, 60, 86.0, 0.3)],
            'r' => &[(3, 60, 78.0, 0.4)],
            'k' => &[(4, 48, 84.0, 0.6)],
            'g' => &[(2, 48, 96.0, 0.45)],
            _ => &[],
        }
    };
    // The heel of the hand pressing into the bass drum: pitch up, then let go
    let press = |s: &mut Score, beat: f64, len: f64, up: f64| {
        s.turn(2, "m5_tune", (beat, beat + 0.45 * len), 0.5, 0.5 + up);
        s.turn(2, "m5_tune", (beat + 0.45 * len, beat + len), 0.5 + up, 0.5);
    };
    s.cue(0.0, "Sixteen slow beats, the bass drum bends");
    s.line(0.0, 2.0, "D.I. I.D. | D.I. I.Dg | D.N. N.nt | trI. I.Dg", &bol);
    for b in [0.0, 2.0, 4.0, 6.0, 12.0, 14.0] {
        press(&mut s, b + 0.08, 0.9, 0.17);
    }
    s.cue(16.0, "Four to the beat");
    s.line(16.0, 4.0, "Dtrk Dtrk DtDt rkNn | Dtrk Dtrk DtDt rkNn", &bol);
    press(&mut s, 18.0, 1.0, 0.2);
    press(&mut s, 22.0, 1.0, 0.2);
    s.cue(24.0, "Eight to the beat");
    s.line(24.0, 8.0, "DtrktrkDtrktrkNn DtrktrkDtrktrkNn | DtrkDtrkDtrkNtrk DtrktrktDtrkgntr", &bol);
    s.cue(32.0, "The phrase, three times, landing on one");
    for i in 0..3 {
        let at = 32.0 + i as f64 * 2.75;
        s.line(at, 8.0, "DtrkgnDtrkgnD.D.D", &bol);
        press(&mut s, at + 1.55, 0.8, 0.24);
    }
    s.line(40.25, 1.0, "D", &bol);
    s.turn(2, "m5_tune", (40.35, 41.6), 0.5, 0.72);
    s.turn(2, "m5_tune", (41.6, 42.6), 0.72, 0.40);
    s.finish(3, 2.0)
}

fn corner_rumba() -> Solo {
    let mut s = Score::new(
        108.0,
        4.0,
        &[
            (StudioConga, 0.95, -0.2),
            (HighBongo, 0.85, 0.3),
            (IronCowbell, 0.42, 0.15),
            (BeadCabasa, 0.9, -0.4),
            (TempleBlock, 0.55, 0.45),
            (StudioConga, 0.72, -0.2),
            (StudioKick, 0.7, 0.0),
            (DoubleAgogo, 0.4, 0.5),
        ],
    );
    for slot in [0, 1, 5, 7] {
        s.setup(slot, "kb_track", 1.0);
    }
    s.setup(5, "ring_limit", 0.16);
    let hands = |c: char| -> &'static [Stroke] {
        match c {
            'O' => &[(0, 60, 112.0, 0.7)],
            'o' => &[(0, 60, 82.0, 0.7)],
            'U' => &[(0, 55, 114.0, 0.6)],
            'S' => &[(5, 64, 118.0, 0.9)],
            's' => &[(5, 62, 64.0, 0.4)],
            'B' => &[(1, 60, 108.0, 0.6)],
            'b' => &[(1, 60, 68.0, 0.6)],
            'G' => &[(1, 53, 112.0, 0.5)],
            'g' => &[(1, 53, 76.0, 0.5)],
            'c' => &[(2, 60, 96.0, 0.6)],
            '-' => &[(2, 60, 56.0, 0.3)],
            'x' => &[(3, 60, 96.0, 0.5)],
            '.' => &[],
            'v' => &[(3, 60, 62.0, 0.5)],
            '!' => &[(4, 62, 104.0, 0.6)],
            'K' => &[(6, 36, 92.0, 0.15)],
            'A' => &[(7, 60, 96.0, 0.5)],
            'a' => &[(7, 65, 88.0, 0.5)],
            _ => &[],
        }
    };
    s.cue(0.0, "Clave and shaker, then the congas");
    for bar in 0..12 {
        let at = bar as f64 * 4.0;
        s.line(at, 4.0, if bar % 2 == 0 { "!..!..!. ........" } else { "....!... !......." }, &hands);
        s.line(at, 4.0, "xvxv xvxv xvxv xvxv", &hands);
        if bar >= 1 {
            s.line(at, 4.0, if bar % 2 == 0 { "s.sS .ss. s.sS OO" } else { "s.sS .sU. s.sS OO" }, &hands);
        }
        if bar >= 2 {
            s.line(at, 4.0, "c.-c c.-c c.c- c.-c", &hands);
            s.line(at, 4.0, "...K ..K. ...K ..K.", &hands);
        }
        if (2..4).contains(&bar) {
            s.line(at, 4.0, "Bbbb Gbbb Bbbb Gbgg", &hands);
        }
    }
    s.cue(16.0, "Bongo solo");
    s.line(16.0, 4.0, "B.bB .bGg B..b BbGg | BbBb .GgG .bB. GGgg", &hands);
    s.line(24.0, 6.0, "BbbGgg BbbGgg BbBbGg GgGgBb | BbBbBb GgGgGg BGbgBG BbGgBb", &hands);
    s.cue(32.0, "Thumb on the skin: the bongos talk");
    s.line(32.0, 4.0, "B.B. bB.B .B.B b.B. | G.G. gG.G BbGg BbGg", &hands);
    s.turn(1, "m5_tune", (32.0, 34.0), 0.5, 0.76);
    s.turn(1, "m5_tune", (34.0, 36.0), 0.76, 0.42);
    s.turn(1, "m5_tune", (36.0, 38.0), 0.42, 0.80);
    s.turn(1, "m5_tune", (38.0, 40.0), 0.80, 0.5);
    s.cue(40.0, "All in");
    s.line(40.0, 4.0, "A.aA .a.A a.A. aAaa | A.aA .a.A a.A. aAaa", &hands);
    s.roll(1, 60, (40.0, 44.0), 8.0, (54.0, 112.0), (0.8, 0.4));
    s.roll(1, 53, (44.0, 47.5), 8.0, (70.0, 118.0), (0.8, 0.4));
    s.line(48.0, 4.0, "O..O ..O. .... O...", &hands);
    s.line(48.0, 4.0, "G..G ..G. BbGg G...", &hands);
    s.line(48.0, 4.0, "c..c ..c. .... c...", &hands);
    s.finish(4, 1.8)
}

fn shapeshifter() -> Solo {
    let mut s = Score::new(
        124.0,
        2.0,
        &[(MapleSnare, 1.0, 0.0), (StudioKick, 0.9, 0.0), (TightHiHat, 0.34, 0.35), (BronzeCrash, 0.4, -0.35)],
    );
    let kit = |c: char| -> &'static [Stroke] {
        match c {
            'X' => &[(0, 60, 120.0, 0.25)],
            'x' => &[(0, 60, 84.0, 0.35)],
            '-' => &[(0, 60, 56.0, 0.45)],
            'K' => &[(1, 36, 116.0, 0.1)],
            'h' => &[(2, 60, 80.0, 0.5)],
            'C' => &[(3, 60, 108.0, 0.7), (1, 36, 120.0, 0.1)],
            _ => &[],
        }
    };
    for bar in 0..12 {
        let at = bar as f64 * 4.0;
        s.line(at, 4.0, if bar % 2 == 0 { "X--x --X- -x-- X-x-" } else { "X--X --x- X--x -XxX" }, &kit);
        s.line(at, 1.0, if bar == 0 { "CKKK" } else { "KKKK" }, &kit);
        s.line(at, 4.0, "..h. ..h. ..h. ..h.", &kit);
    }
    let stops = [
        (0.0, "Snare", MapleSnare),
        (4.0, "The skin turns to a bronze bell", CathedralBell),
        (12.0, "Bronze swells into a barrel drum", OdaikoTaiko),
        (20.0, "Barrel shrinks to a wood block", TempleBlock),
        (28.0, "Wood becomes a rusty can", ResonantCan),
        (36.0, "And back to a snare", MapleSnare),
    ];
    for w in stops.windows(2) {
        s.cue(w[1].0, w[1].1);
        s.morph(0, (w[1].0, w[1].0 + 6.0), w[0].2, w[1].2);
    }
    s.cue(42.0, "The room is cut off, tighter and tighter");
    let open = s.base(0, "ring_limit");
    s.turn(0, "ring_limit", (42.0, 47.0), open, 0.02);
    s.set(48.0, 0, "ring_limit", open);
    s.line(48.0, 4.0, "C..C ..C. .... C...", &kit);
    s.line(48.0, 4.0, "X..X ..X. xxXX X...", &kit);
    s.finish(5, 2.6)
}

fn roll_that_sings() -> Solo {
    let mut s = Score::new(
        112.0,
        1.0,
        &[(SideStick, 0.95, 0.0), (StudioKick, 0.95, 0.0), (MapleSnare, 0.7, 0.0), (TightHiHat, 0.32, 0.35), (SubKick808, 0.7, 0.0)],
    );
    s.setup(0, "ring_limit", 0.10);
    s.setup(0, "random_velocity", 0.0);
    let kit = |c: char| -> &'static [Stroke] {
        match c {
            'K' => &[(1, 36, 116.0, 0.1)],
            'S' => &[(2, 60, 108.0, 0.3)],
            'h' => &[(3, 60, 84.0, 0.4)],
            '-' => &[(3, 60, 54.0, 0.4)],
            _ => &[],
        }
    };
    // Strikes per second, held or gliding over a stretch of beats
    let stream = |s: &mut Score, (a, b): (f64, f64), (r0, r1): (f64, f64), vel: f64| {
        let mut beat = a;
        while beat < b - 1e-6 {
            let t = (beat - a) / (b - a);
            let rate = r0 * (r1 / r0).powf(t);
            s.push(beat, 0, Action::Hit { note: 60, vel: vel as u8, pos: 0.5 });
            beat += 1.0 / (rate * s.beat);
        }
    };
    // The more strikes a second, the more energy: ride the level down so the note is not a siren.
    // A lower, fatter click gives the note its body.
    let level = s.base(0, "main_level");
    s.setup(0, "body_cutoff", 0.35);
    s.setup(0, "body_gain", 1.0);
    s.setup(0, "band0_imp", 1.0);
    s.turn(0, "main_level", (8.0, 15.0), level, level - 0.36);
    s.turn(0, "main_level", (32.0, 38.5), level - 0.36, level);
    s.cue(0.0, "A slow click");
    stream(&mut s, (0.0, 4.0), (3.733, 3.733), 104.0);
    s.cue(4.0, "Faster");
    stream(&mut s, (4.0, 14.0), (3.733, 110.0), 104.0);
    s.cue(12.0, "Now it is a note: 110 strikes a second");
    stream(&mut s, (14.0, 16.0), (110.0, 110.0), 104.0);
    s.cue(16.0, "A tune made only of strikes");
    // (beats, strikes per second)
    let tune: &[(f64, f64)] = &[
        (1.0, 110.0), (0.5, 130.81), (0.5, 146.83), (1.0, 164.81), (0.5, 146.83), (0.5, 130.81),
        (1.0, 146.83), (0.5, 196.0), (0.5, 164.81), (2.0, 110.0),
        (1.0, 164.81), (0.5, 196.0), (0.5, 220.0), (1.0, 261.63), (0.5, 220.0), (0.5, 196.0),
        (1.0, 220.0), (0.5, 164.81), (0.5, 146.83), (1.5, 110.0),
    ];
    let mut beat = 16.0;
    for &(len, rate) in tune {
        stream(&mut s, (beat, beat + len * 0.92), (rate, rate), 108.0);
        beat += len;
    }
    for bar in 4..8 {
        s.line(bar as f64 * 4.0, 4.0, "K... S... K.K. S...", &kit);
        s.line(bar as f64 * 4.0, 4.0, "h-h- h-h- h-h- h-h-", &kit);
    }
    for (at, note) in [(16.0, 33), (20.0, 31), (24.0, 29), (28.0, 31)] {
        s.hit(at, 4, note, 104.0, 0.2);
        s.hit(at + 2.5, 4, note, 92.0, 0.2);
    }
    // The strikes themselves change colour while the tune stays
    let wood = s.base(0, "band1_freq");
    s.turn(0, "band1_freq", (24.0, 28.0), wood, wood + 0.13);
    s.turn(0, "band1_freq", (28.0, 32.0), wood + 0.13, wood - 0.08);
    s.cue(32.0, "And slowly back to single clicks");
    stream(&mut s, (32.0, 41.0), (110.0, 3.0), 106.0);
    s.line(42.0, 1.0, "K", &kit);
    s.finish(6, 1.8)
}

fn one_strike() -> Solo {
    let mut s = Score::new(
        100.0,
        0.0,
        &[(KettleTimpani, 0.95, 0.0), (StudioKick, 0.8, 0.0), (TightHiHat, 0.26, 0.3), (SubKick808, 0.62, 0.0)],
    );
    // Loop gain just past one: the skin feeds itself. Ring limit at its longest still ends it.
    s.setup(0, "res_feedback", 1.0);
    s.setup(0, "ring_limit", 1.0);
    s.setup(0, "res_modal_blend", 0.18);
    s.setup(0, "m5_tune", 0.5);
    let kit = |c: char| -> &'static [Stroke] {
        match c {
            'K' => &[(1, 36, 110.0, 0.1)],
            'h' => &[(2, 60, 82.0, 0.5)],
            '-' => &[(2, 60, 50.0, 0.4)],
            _ => &[],
        }
    };
    let level = s.base(0, "main_level");
    let bright = s.base(0, "res_lp_cutoff");
    // Semitones on the tuning knob: 0.5 is home, the ends are an octave away
    let st = |n: f64| 0.5 + n / 24.0;
    let glide = |s: &mut Score, at: f64, from: f64, to: f64, len: f64| s.turn(0, "m5_tune", (at, at + len), st(from), st(to));
    s.cue(0.0, "One strike. Nothing else will touch this drum for eight beats");
    s.hit(0.0, 0, 48, 118.0, 0.4);
    s.turn(0, "res_lp_cutoff", (0.0, 7.0), bright, (bright + 0.45).min(1.0));
    let tune_a: &[(f64, f64)] = &[(2.0, 3.0), (3.0, 5.0), (4.0, 7.0), (5.5, 5.0), (6.0, 3.0), (7.0, 0.0)];
    let mut now = 0.0;
    for &(at, to) in tune_a {
        glide(&mut s, at, now, to, 0.18);
        now = to;
    }
    s.cue(8.0, "Second strike: the level knob chops it into a rhythm");
    s.hit(8.0, 0, 48, 118.0, 0.4);
    for step in 0..32 {
        let at = 8.0 + step as f64 * 0.25;
        let on = !matches!(step % 8, 1 | 4 | 6);
        s.turn(0, "main_level", (at, at + 0.03), if on { 0.0 } else { level }, if on { level } else { 0.0 });
    }
    for (at, to) in [(10.0, 3.0), (12.0, -2.0), (14.0, 5.0), (15.0, 7.0)] {
        glide(&mut s, at, now, to, 0.1);
        now = to;
    }
    s.set(16.0, 0, "main_level", level);
    s.cue(16.0, "Third strike: its overtones are pulled apart");
    glide(&mut s, 15.95, now, 0.0, 0.05);
    now = 0.0;
    s.hit(16.0, 0, 48, 118.0, 0.4);
    let (m1, rot) = (s.base(0, "m1_pitch_ratio"), s.base(0, "m1_rotation"));
    s.turn(0, "m1_pitch_ratio", (16.5, 20.0), m1, (m1 + 0.25).min(1.0));
    s.turn(0, "m1_pitch_ratio", (20.0, 23.5), (m1 + 0.25).min(1.0), m1);
    s.turn(0, "m1_rotation", (17.0, 23.5), rot, (rot + 0.35).min(1.0));
    for (at, to) in [(18.0, 7.0), (20.0, 10.0), (21.0, 7.0), (22.0, 5.0), (23.0, 3.0)] {
        glide(&mut s, at, now, to, 0.25);
        now = to;
    }
    s.cue(24.0, "Last strike: up an octave, down two, gone");
    s.set(23.95, 0, "m1_rotation", rot);
    glide(&mut s, 23.95, now, 0.0, 0.05);
    s.hit(24.0, 0, 48, 122.0, 0.4);
    glide(&mut s, 25.0, 0.0, 12.0, 2.0);
    glide(&mut s, 28.0, 12.0, -12.0, 3.0);
    s.turn(0, "ring_limit", (30.0, 31.5), 1.0, 0.0);
    for bar in 1..7 {
        s.line(bar as f64 * 4.0, 4.0, "K... h-.- K.K. h-.h", &kit);
    }
    for (at, note) in [(8.0, 36), (10.0, 39), (12.0, 34), (14.0, 41), (16.0, 36), (20.0, 34), (24.0, 36)] {
        s.hit(at, 3, note, 96.0, 0.2);
    }
    s.line(32.0, 1.0, "K", &kit);
    s.finish(7, 1.8)
}

impl Solo {
    /// Everything a player's screen needs: kit, hits, setting moves and captions.
    pub fn json(&self) -> String {
        use std::fmt::Write;
        fn list<T>(out: &mut String, items: &[T], mut each: impl FnMut(&mut String, &T)) {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                each(out, x);
            }
            out.push(']');
        }
        // Names and captions are our own plain text: no quotes or backslashes to escape.
        let mut o = String::new();
        let _ = write!(o, "{{\"name\":\"{}\",\"about\":\"{}\",\"seconds\":{:.3},\"slots\":", self.name, self.about, self.seconds);
        list(&mut o, &self.slots, |o, s| {
            let _ = write!(
                o,
                "{{\"preset\":{},\"name\":\"{}\",\"pan\":{:.2},\"gain\":{:.2},\"choke\":{}}}",
                s.preset as usize,
                s.preset.name(),
                s.pan,
                s.gain,
                s.choke_group
            );
        });
        o.push_str(",\"hits\":");
        let hits: Vec<_> = self
            .events
            .iter()
            .filter_map(|e| match e.action {
                Action::Hit { note, vel, pos } => Some((e.at, e.slot, note, vel, pos)),
                _ => None,
            })
            .collect();
        list(&mut o, &hits, |o, h| {
            let _ = write!(o, "[{:.3},{},{},{},{:.2}]", h.0, h.1, h.2, h.3, h.4);
        });
        o.push_str(",\"moves\":");
        list(&mut o, &self.moves, |o, m| {
            let c = &KLANK_CONTROLS[m.control];
            let _ = write!(
                o,
                "{{\"slot\":{},\"control\":{},\"id\":\"{}\",\"label\":\"{}\",\"t0\":{:.3},\"t1\":{:.3},\"from\":{:.4},\"to\":{:.4}}}",
                m.slot, m.control, c.id, c.name, m.t0, m.t1, m.from, m.to
            );
        });
        o.push_str(",\"cues\":");
        list(&mut o, &self.cues, |o, c| {
            let _ = write!(o, "[{:.3},\"{}\"]", c.0, c.1);
        });
        o.push('}');
        o
    }
}

/// Plays a [`Solo`] on a [`Kit`], every event on its own sample.
pub struct SoloPlayer {
    solo: Solo,
    next: usize,
    frame: u64,
    fs: f64,
}

impl SoloPlayer {
    /// Load the solo's drums into the kit's slots (the rest are muted) and stand at the start.
    pub fn start(solo: Solo, kit: &mut Kit) -> Self {
        kit.panic();
        kit.kit_mode = true;
        for i in 0..SLOTS {
            kit.slots[i].mute = i >= solo.slots.len();
        }
        for (i, s) in solo.slots.iter().enumerate() {
            kit.load_preset(i, s.preset as usize);
            let slot = &mut kit.slots[i];
            (slot.gain, slot.pan, slot.choke_group) = (s.gain, s.pan, s.choke_group);
            if let Some(eng) = slot.engine.as_mut() {
                for &(c, v) in &s.controls {
                    eng.set_control_by_index(c, v);
                }
            }
        }
        Self { solo, next: 0, frame: 0, fs: kit.sample_rate }
    }

    pub fn solo(&self) -> &Solo {
        &self.solo
    }

    pub fn seconds(&self) -> f64 {
        self.frame as f64 / self.fs
    }

    pub fn done(&self) -> bool {
        self.seconds() >= self.solo.seconds
    }

    pub fn render(&mut self, kit: &mut Kit, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        let mut pos = 0;
        while pos < n {
            while let Some(e) = self.solo.events.get(self.next) {
                if (e.at * self.fs).round() as u64 > self.frame {
                    break;
                }
                match e.action {
                    Action::Hit { note, vel, pos } => kit.note_on(e.slot, note, vel, Some(pos)),
                    Action::Choke => {
                        if let Some(eng) = kit.engine(e.slot) {
                            eng.choke();
                        }
                    }
                    Action::Set { control, value } => {
                        if let Some(eng) = kit.engine(e.slot) {
                            eng.set_control_by_index(control, value);
                        }
                    }
                }
                self.next += 1;
            }
            let wait = self.solo.events.get(self.next).map_or(u64::MAX, |e| (e.at * self.fs).round() as u64 - self.frame);
            let end = (pos as u64).saturating_add(wait).min(n as u64) as usize;
            kit.render(&mut out_l[pos..end], &mut out_r[pos..end]);
            self.frame += (end - pos) as u64;
            pos = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_solo_plays_loud_enough_without_clipping_and_ends() {
        std::thread::scope(|sc| {
            for (name, _, make) in solos() {
                sc.spawn(move || {
                    let fs = 48_000.0;
                    let mut kit = Kit::new(fs);
                    let mut p = SoloPlayer::start(make(), &mut kit);
                    let len = p.solo().seconds;
                    assert!((15.0..45.0).contains(&len), "{name}: {len} s");
                    let (mut l, mut r) = ([0.0_f32; 128], [0.0_f32; 128]);
                    let (mut peak, mut power, mut blocks) = (0.0_f32, 0.0_f64, 0u32);
                    while !p.done() {
                        p.render(&mut kit, &mut l, &mut r);
                        for x in l.iter().chain(&r) {
                            assert!(x.is_finite(), "{name} is not finite");
                            peak = peak.max(x.abs());
                            power += (*x as f64).powi(2) / 256.0;
                        }
                        blocks += 1;
                    }
                    let rms = 10.0 * (power / blocks as f64).log10();
                    assert!(peak < 0.99 && rms > -26.0, "{name}: peak {peak:.2}, rms {rms:.1} dB");
                    // Whatever the settings did, it is silent seven seconds later (ring limit 6 s + fade).
                    let mut late = 0.0_f32;
                    for i in 0..(16.0 * fs / 128.0) as usize {
                        kit.render(&mut l, &mut r);
                        if i > (14.0 * fs / 128.0) as usize {
                            late = l.iter().chain(&r).fold(late, |a, x| a.max(x.abs()));
                        }
                    }
                    assert!(late < 1e-4, "{name} still rings: {late}");
                });
            }
        });
    }
}
