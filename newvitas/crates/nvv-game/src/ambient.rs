//! The world's own sounds (NVForever engine/nvf-play/src/ambient.rs; audio.md §5, §6),
//! from `sound/ambient.txt` (`nvv-actors --ambient`):
//!
//! - **Sound markers**: a reference whose sound loops plays round and round while the
//!   listener is within the sound's maximum distance, at the loudness of that distance,
//!   followed as the listener moves; one whose sound plays at random is rolled once a
//!   second, when it is not already sounding, against its Random Chance [NVForever:
//!   hypothesis, the chance is per second]. Either only between the sound's start and
//!   stop hours and while the reference is enabled.
//! - **The background loop** of the cell the listener is in: its acoustic space's loop
//!   for the time of day ([`loop_at`]), at the listener, giving way to the next over
//!   [`BED_FADE`] seconds.
//!
//! Budget [design]: at most [`MOST_LOOPS`] placed loops at once (the nearest), the markers
//! looked over once a second.

use crate::sound::GameSound;
use glam::Vec3;
use nvv_cooked::interiors::Place;
use std::collections::HashMap;

/// SNDD flag bits [documented: xEdit wbDefinitionsFNV.pas SOUN].
pub const PLAY_AT_RANDOM: u32 = 1 << 1;
pub const LOOP: u32 = 1 << 4;
pub const TWO_D: u32 = 1 << 6;
/// Placed loops heard at once [design: the Vita's mixer].
pub const MOST_LOOPS: usize = 8;
/// … of the single calls (creaks, drips, flies) …
pub const MOST_RANDOM: usize = 6;
/// … and of the creatures' own.
pub const MOST_LIVING: usize = 6;
/// Seconds a background loop takes to give way [design, NVForever `BED_FADE`].
pub const BED_FADE: f32 = 2.0;
/// The background loop's loudness [hypothesis: to taste].
pub const BED_GAIN: f32 = 0.5;
/// The markers' loudness at their inner radius [hypothesis: to taste].
pub const MARKER_GAIN: f32 = 0.8;
/// Exterior cell size, game units.
const CELL: f32 = 4096.0;

/// Seconds between two tries of the regions' sounds [NVForever, design].
pub const REGION_ROLL: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundData {
    pub flags: u32,
    pub chance: f32,
    pub start: f32,
    pub stop: f32,
}

impl SoundData {
    /// Whether it sounds at `hour`: start = stop means all day [documented: GECK wiki
    /// Sound, "if both are 0 the sound plays all the time"].
    pub fn at_hour(&self, hour: f32) -> bool {
        if (self.start - self.stop).abs() < 0.01 {
            return true;
        }
        if self.start < self.stop {
            (self.start..self.stop).contains(&hour)
        } else {
            hour >= self.start || hour < self.stop
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marker {
    pub reference: u32,
    pub place: Place,
    pub pos: Vec3,
    pub sound: u32,
    pub disabled: bool,
}

/// The loop of an acoustic space at `hour` [NVForever fnv_world::audio::AcousticSpace::loop_at]:
/// dawn 5–9, afternoon 9–17, dusk 17–21, night otherwise; the first when the time's is none.
pub fn loop_at(loops: &[Option<u32>; 4], hour: f32) -> Option<u32> {
    let k = match hour {
        h if (5.0..9.0).contains(&h) => 0,
        h if (9.0..17.0).contains(&h) => 1,
        h if (17.0..21.0).contains(&h) => 2,
        _ => 3,
    };
    loops[k].or(loops[0])
}

#[derive(Default)]
pub struct Ambient {
    pub markers: Vec<Marker>,
    /// The markers by place and square of [`CELL`] units (tens of thousands of trees, signs
    /// and fences sound; about a hundred stand round the listener).
    squares: HashMap<(Place, i32, i32), Vec<u32>>,
    /// How far the farthest heard of them reaches (once, as the first look finds it).
    farthest: Option<f32>,
    /// The markers that sound once as they are shown, and whether each was last seen shown.
    once: Vec<(Marker, Option<bool>)>,
    pub data: HashMap<u32, SoundData>,
    spaces: HashMap<u32, [Option<u32>; 4]>,
    icells: HashMap<u32, u32>,
    xcells: HashMap<(u32, i32, i32), u32>,
    /// The regions' sounds (SOUN, the weathers it plays in, its chance in percent), the
    /// cells' regions with sounds, and the weathers' classifications.
    regions: HashMap<u32, Vec<(u32, u8, f32)>>,
    iregs: HashMap<u32, Vec<u32>>,
    xregs: HashMap<(u32, i32, i32), Vec<u32>>,
    weathers: HashMap<u32, u8>,
    region_in: f32,
    /// The waters' sounds: a worldspace's, a cell's own, an interior's.
    seas: HashMap<u32, u32>,
    xwaters: HashMap<(u32, i32, i32), u32>,
    iwaters: HashMap<u32, u32>,
    /// The water heard: (SOUN, mixer id, the nearest of it).
    water: Option<(u32, u32, Vec3)>,
    water_in: f32,
    /// The creatures' loops, awake and moving (SOUN), by reference; those sounding, by
    /// reference and which of the two: (mixer id, where, seconds since it was wanted).
    creatures: HashMap<u32, [Option<u32>; 2]>,
    living: HashMap<(u32, usize), (u32, Vec3, f32)>,
    /// Placed loops sounding: marker index -> mixer id.
    loops: HashMap<usize, u32>,
    /// Random markers sounding: marker index -> mixer id.
    random: HashMap<usize, u32>,
    /// The background loop: (SOUN, mixer id, gain now).
    bed: Option<(u32, u32, f32)>,
    fading: Vec<(u32, f32)>,
    look_in: f32,
    rng: u32,
    pub heard: usize,
}

fn square(at: Vec3) -> (i32, i32) {
    ((at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32)
}

fn hex(w: Option<&&str>) -> Option<u32> {
    w.and_then(|w| u32::from_str_radix(w, 16).ok())
}

impl Ambient {
    pub fn read(text: &str) -> Ambient {
        let mut a = Ambient { rng: 0x9E37_79B9, ..Default::default() };
        for l in text.lines() {
            let f: Vec<&str> = l.split(' ').collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok());
            match f.first() {
                Some(&"flags") => {
                    if let (Some(s), Some(flags), Some(chance), Some(start), Some(stop)) = (hex(f.get(1)), f.get(2).and_then(|v| v.parse().ok()), num(3), num(4), num(5)) {
                        a.data.insert(s, SoundData { flags, chance, start, stop });
                    }
                }
                Some(&kind @ ("mark" | "once")) => {
                    let place = match f.get(2).map(|p| p.split_at(1)) {
                        Some(("W", id)) => u32::from_str_radix(id, 16).ok().map(Place::Exterior),
                        Some(("I", id)) => u32::from_str_radix(id, 16).ok().map(Place::Interior),
                        _ => None,
                    };
                    if let (Some(reference), Some(place), Some(x), Some(y), Some(z), Some(sound)) = (hex(f.get(1)), place, num(3), num(4), num(5), hex(f.get(6))) {
                        let m = Marker { reference, place, pos: Vec3::new(x, y, z), sound, disabled: f.get(7) == Some(&"1") };
                        if kind == "once" {
                            a.once.push((m, None));
                        } else {
                            a.markers.push(m);
                        }
                    }
                }
                Some(&"space") => {
                    if let Some(s) = hex(f.get(1)) {
                        a.spaces.insert(s, [hex(f.get(2)), hex(f.get(3)), hex(f.get(4)), hex(f.get(5))]);
                    }
                }
                Some(&"icell") => {
                    if let (Some(c), Some(s)) = (hex(f.get(1)), hex(f.get(2))) {
                        a.icells.insert(c, s);
                    }
                }
                Some(&"xcell") => {
                    if let (Some(w), Some(x), Some(y), Some(s)) = (hex(f.get(1)), f.get(2).and_then(|v| v.parse().ok()), f.get(3).and_then(|v| v.parse().ok()), hex(f.get(4))) {
                        a.xcells.insert((w, x, y), s);
                    }
                }
                Some(&"region") => {
                    if let (Some(r), Some(s), Some(w), Some(chance)) = (hex(f.get(1)), hex(f.get(2)), num(3), num(4)) {
                        a.regions.entry(r).or_default().push((s, w as u8, chance));
                    }
                }
                Some(&"wwater") => {
                    if let (Some(w), Some(s)) = (hex(f.get(1)), hex(f.get(2))) {
                        a.seas.insert(w, s);
                    }
                }
                Some(&"iwater") => {
                    if let (Some(c), Some(s)) = (hex(f.get(1)), hex(f.get(2))) {
                        a.iwaters.insert(c, s);
                    }
                }
                Some(&"xwater") => {
                    if let (Some(w), Some(x), Some(y), Some(s)) = (hex(f.get(1)), f.get(2).and_then(|v| v.parse().ok()), f.get(3).and_then(|v| v.parse().ok()), hex(f.get(4))) {
                        a.xwaters.insert((w, x, y), s);
                    }
                }
                Some(&"creature") => {
                    if let Some(r) = hex(f.get(1)) {
                        a.creatures.insert(r, [hex(f.get(2)), hex(f.get(3))]);
                    }
                }
                Some(&"iregs") => {
                    if let Some(c) = hex(f.get(1)) {
                        a.iregs.insert(c, f[2..].iter().filter_map(|r| hex(Some(r))).collect());
                    }
                }
                Some(&"xregs") => {
                    if let (Some(w), Some(x), Some(y)) = (hex(f.get(1)), f.get(2).and_then(|v| v.parse().ok()), f.get(3).and_then(|v| v.parse().ok())) {
                        a.xregs.insert((w, x, y), f[4..].iter().filter_map(|r| hex(Some(r))).collect());
                    }
                }
                Some(&"wclass") => {
                    if let (Some(w), Some(c)) = (hex(f.get(1)), num(2)) {
                        a.weathers.insert(w, c as u8);
                    }
                }
                _ => {}
            }
        }
        for (k, m) in a.markers.iter().enumerate() {
            let (x, y) = square(m.pos);
            a.squares.entry((m.place, x, y)).or_default().push(k as u32);
        }
        a
    }

    /// The sound a region of the cell at `ear` plays now, if any: tried every
    /// [`REGION_ROLL`] seconds, the regions' sounds of the `weather` shown in a random order,
    /// each by its chance, the first that comes up played [NVForever nvf-play ambient.rs
    /// `region_sounds`; docs/spec-notes/audio.md §6]. With where it is heard from (None: at
    /// the listener), `range` giving a sound's distances.
    pub fn region_sound(&mut self, place: Place, ear: Vec3, weather: Option<u32>, dt: f32, range: impl Fn(u32) -> Option<(f32, f32)>) -> Option<(u32, Option<Vec3>)> {
        self.region_in -= dt;
        if self.region_in > 0.0 {
            return None;
        }
        self.region_in = REGION_ROLL;
        let regions = match place {
            Place::Interior(c) => self.iregs.get(&c),
            Place::Exterior(w) => self.xregs.get(&(w, (ear.x / CELL).floor() as i32, (ear.y / CELL).floor() as i32)),
        }?;
        let class = weather.and_then(|w| self.weathers.get(&w)).copied().unwrap_or(0xF);
        let mut tries: Vec<(u32, f32)> = regions.iter().filter_map(|r| self.regions.get(r)).flatten().filter(|s| s.1 == 0 || s.1 & class != 0).map(|s| (s.0, s.2)).collect();
        for i in (1..tries.len()).rev() {
            let j = ((self.roll() * (i + 1) as f32) as usize).min(i);
            tries.swap(i, j);
        }
        let (sound, _) = tries.into_iter().find(|t| self.roll() * 100.0 < t.1)?;
        if self.data.get(&sound).is_some_and(|d| d.flags & TWO_D != 0) {
            return Some((sound, None));
        }
        let (min, max) = range(sound)?;
        let (turn, far) = (self.roll() * std::f32::consts::TAU, self.roll());
        let away = min.max(100.0) + far * (max * 0.5 - min).max(0.0);
        Some((sound, Some(ear + Vec3::new(turn.cos(), turn.sin(), 0.0) * away)))
    }

    /// Gives reference `new` the loops cooked for `like` (a spawn's template).
    pub fn alias_creature(&mut self, new: u32, like: u32) {
        if let Some(l) = self.creatures.get(&like).copied() {
            self.creatures.insert(new, l);
        }
    }

    pub fn has_loop(&self, r: u32) -> bool {
        self.creatures.contains_key(&r)
    }

    /// The loops creatures `near` (reference, where, whether it moves; alive and awake only)
    /// sound, the nearest [`MOST_LIVING`] of them [NVForever nvforever anim_sounds.rs: the
    /// Conscious Loop while it lives and is awake, the Movement Loop while it moves].
    pub fn creature_loops(&mut self, snd: &mut GameSound, ear: Vec3, forward: Vec3, near: &[(u32, Vec3, bool)], dt: f32) {
        let mut want: Vec<(f32, (u32, usize), u32, Vec3)> = Vec::new();
        for &(r, at, moves) in near {
            let Some(l) = self.creatures.get(&r) else { continue };
            for (k, s) in l.iter().enumerate().filter(|(k, _)| *k == 0 || moves) {
                let Some(s) = *s else { continue };
                // Only the looping ones: the others are single calls.
                let reach = snd.sound_range(s).map_or(0.0, |x| x.1);
                let d = at.distance(ear);
                if d < reach && self.data.get(&s).is_some_and(|x| x.flags & LOOP != 0) {
                    want.push((d, (r, k), s, at));
                }
            }
        }
        want.sort_by(|a, b| a.0.total_cmp(&b.0));
        want.truncate(MOST_LIVING);
        for (_, key, s, at) in &want {
            match self.living.get_mut(key) {
                Some(l) => (l.1, l.2) = (*at, 0.0),
                None => {
                    if let Some(id) = snd.loop_handle(*s, 0.0, 0.0) {
                        self.living.insert(*key, (id, *at, 0.0));
                    }
                }
            }
        }
        let creatures = &self.creatures;
        self.living.retain(|(r, k), (id, at, unwanted)| {
            // A step's pause does not cut the movement's loop.
            *unwanted += dt;
            let range = creatures.get(r).and_then(|l| l[*k]).and_then(|s| snd.sound_range(s));
            let (Some((min, max)), true) = (range, *unwanted < 0.35) else {
                snd.stop_handle(*id);
                return false;
            };
            let (g, pan) = nvv_audio::spatial(ear, forward, *at, min, max.max(min + 1.0));
            snd.set_handle(*id, g * MARKER_GAIN, pan);
            true
        });
    }

    /// The sound of the water at `at` in `place`.
    fn water_of(&self, place: Place, at: Vec3) -> Option<u32> {
        match place {
            Place::Interior(c) => self.iwaters.get(&c).copied(),
            Place::Exterior(w) => {
                let (x, y) = square(at);
                self.xwaters.get(&(w, x, y)).or_else(|| self.seas.get(&w)).copied()
            }
        }
    }

    /// The water nearest the listener sounds from where it is [NVForever nvf-play
    /// world_sounds.rs]. `surface` gives the open water's height at a point (None: none there,
    /// or land over it), asked round the listener twice a second [design].
    pub fn water(&mut self, snd: &mut GameSound, place: Place, ear: Vec3, forward: Vec3, dt: f32, surface: impl Fn(Vec3) -> Option<f32>) {
        self.water_in -= dt;
        if self.water_in <= 0.0 {
            self.water_in = 0.5;
            let mut best: Option<(f32, Vec3)> = None;
            for far in [0.0f32, 150.0, 400.0, 800.0, 1500.0] {
                for k in 0..if far == 0.0 { 1 } else { 8 } {
                    let turn = k as f32 * std::f32::consts::FRAC_PI_4;
                    let p = ear + Vec3::new(turn.cos(), turn.sin(), 0.0) * far;
                    let Some(z) = surface(p) else { continue };
                    let at = Vec3::new(p.x, p.y, z);
                    let d = at.distance(ear);
                    if best.is_none_or(|b| d < b.0) {
                        best = Some((d, at));
                    }
                }
                // Farther rings are farther water.
                if best.is_some_and(|b| b.0 < far + 150.0) {
                    break;
                }
            }
            let want = best.and_then(|(d, at)| {
                let s = self.water_of(place, at)?;
                (d < snd.sound_range(s)?.1).then_some((s, at))
            });
            if self.water.map(|w| w.0) != want.map(|w| w.0) {
                if let Some((_, id, _)) = self.water.take() {
                    snd.stop_handle(id);
                }
                if let Some((s, at)) = want {
                    if let Some(id) = snd.loop_handle(s, 0.0, 0.0) {
                        self.water = Some((s, id, at));
                    }
                }
            } else if let (Some(w), Some((_, at))) = (self.water.as_mut(), want) {
                w.2 = at;
            }
        }
        if let Some((s, id, at)) = self.water {
            let (min, max) = snd.sound_range(s).unwrap_or((100.0, 2000.0));
            let (g, pan) = nvv_audio::spatial(ear, forward, at, min, max.max(min + 1.0));
            let two_d = self.data.get(&s).is_some_and(|d| d.flags & TWO_D != 0);
            snd.set_handle(id, g * MARKER_GAIN, if two_d { 0.0 } else { pan });
        }
    }

    /// The acoustic space at `at` in `place`.
    pub fn space_at(&self, place: Place, at: Vec3) -> Option<u32> {
        match place {
            Place::Interior(c) => self.icells.get(&c).copied(),
            Place::Exterior(w) => self.xcells.get(&(w, (at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32)).copied(),
        }
    }

    /// The background loop wanted at `at` and `hour`.
    pub fn bed_at(&self, place: Place, at: Vec3, hour: f32) -> Option<u32> {
        self.space_at(place, at).and_then(|s| self.spaces.get(&s)).and_then(|l| loop_at(l, hour))
    }

    fn roll(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Stops everything (a menu that holds the world, a new game).
    pub fn stop(&mut self, snd: &mut GameSound) {
        for (_, id) in self.loops.drain().chain(self.random.drain()) {
            snd.stop_handle(id);
        }
        if let Some((_, id, _)) = self.water.take() {
            snd.stop_handle(id);
        }
        for (_, (id, ..)) in self.living.drain() {
            snd.stop_handle(id);
        }
        if let Some((_, id, _)) = self.bed.take() {
            snd.stop_handle(id);
        }
        for (id, _) in self.fading.drain(..) {
            snd.stop_handle(id);
        }
        self.heard = 0;
    }

    /// One frame. `enabled` says whether the game has a reference enabled (None: as cooked).
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, snd: &mut GameSound, place: Place, ear: Vec3, forward: Vec3, hour: f32, dt: f32, enabled: impl Fn(u32) -> Option<bool>) {
        // The background loop.
        let want = self.bed_at(place, ear, hour);
        if self.bed.map(|b| b.0) != want {
            if let Some((_, id, g)) = self.bed.take() {
                self.fading.push((id, g));
            }
            if let Some(s) = want {
                if let Some(id) = snd.loop_handle(s, 0.0, 0.0) {
                    self.bed = Some((s, id, 0.0));
                }
            }
        }
        if let Some((_, id, g)) = self.bed.as_mut() {
            *g = (*g + dt / BED_FADE * BED_GAIN).min(BED_GAIN);
            snd.set_handle(*id, *g, 0.0);
        }
        self.fading.retain_mut(|(id, g)| {
            *g -= dt / BED_FADE * BED_GAIN;
            if *g <= 0.0 {
                snd.stop_handle(*id);
                false
            } else {
                snd.set_handle(*id, *g, 0.0);
                true
            }
        });
        // The placed loops follow the listener.
        for (&k, &id) in &self.loops {
            let m = &self.markers[k];
            let (min, max) = snd.sound_range(m.sound).unwrap_or((100.0, 2000.0));
            let two_d = self.data.get(&m.sound).is_some_and(|d| d.flags & TWO_D != 0);
            let (g, pan) = nvv_audio::spatial(ear, forward, m.pos, min, max.max(min + 1.0));
            snd.set_handle(id, g * MARKER_GAIN, if two_d { 0.0 } else { pan });
        }
        self.random.retain(|_, id| snd.handle_playing(*id));
        self.look_in -= dt;
        if self.look_in > 0.0 {
            return;
        }
        self.look_in = 1.0;
        // One already shown when the player comes to it has played.
        for (m, was) in self.once.iter_mut() {
            if m.place != place {
                *was = None;
                continue;
            }
            let shown = enabled(m.reference).unwrap_or(!m.disabled);
            if was.replace(shown) == Some(false) && shown {
                let two_d = self.data.get(&m.sound).is_some_and(|d| d.flags & TWO_D != 0);
                snd.scripted(m.sound, (!two_d).then_some(m.pos), ear, forward);
            }
        }
        // Which markers sound now: in this place, within reach, in their hours, enabled.
        let mut near: Vec<(f32, usize)> = Vec::new();
        let farthest = *self.farthest.get_or_insert_with(|| self.data.keys().filter_map(|&s| snd.sound_range(s)).fold(2000.0, |f, r| f.max(r.1)));
        // Most sounds end within a square: the wide search is for the few that go on.
        let reach = (farthest / CELL).ceil().clamp(1.0, 7.0) as i32;
        let (sx, sy) = square(ear);
        let squares = (-reach..=reach).flat_map(|y| (-reach..=reach).map(move |x| (place, sx + x, sy + y)));
        for k in squares.filter_map(|s| self.squares.get(&s)).flatten().map(|&k| k as usize) {
            let m = &self.markers[k];
            let Some(d) = self.data.get(&m.sound) else { continue };
            let (_, max) = snd.sound_range(m.sound).unwrap_or((100.0, 2000.0));
            let dist = m.pos.distance(ear);
            if dist > max || !d.at_hour(hour) || !enabled(m.reference).unwrap_or(!m.disabled) {
                continue;
            }
            near.push((dist, k));
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let loops: Vec<usize> = near.iter().filter(|(_, k)| self.data[&self.markers[*k].sound].flags & LOOP != 0).take(MOST_LOOPS).map(|&(_, k)| k).collect();
        let gone: Vec<usize> = self.loops.keys().copied().filter(|k| !loops.contains(k)).collect();
        for k in gone {
            if let Some(id) = self.loops.remove(&k) {
                snd.stop_handle(id);
            }
        }
        for k in loops {
            if !self.loops.contains_key(&k) {
                if let Some(id) = snd.loop_handle(self.markers[k].sound, 0.0, 0.0) {
                    self.loops.insert(k, id);
                }
            }
        }
        for &(_, k) in &near {
            let m = self.markers[k];
            let d = self.data[&m.sound];
            if d.flags & LOOP != 0 || d.flags & PLAY_AT_RANDOM == 0 || self.random.contains_key(&k) {
                continue;
            }
            if self.random.len() >= MOST_RANDOM {
                break;
            }
            if self.roll() * 100.0 < d.chance {
                let (min, max) = snd.sound_range(m.sound).unwrap_or((100.0, 2000.0));
                let (g, pan) = nvv_audio::spatial(ear, forward, m.pos, min, max.max(min + 1.0));
                if let Some(id) = snd.once_handle(m.sound, g * MARKER_GAIN, if d.flags & TWO_D != 0 { 0.0 } else { pan }) {
                    self.random.insert(k, id);
                }
            }
        }
        self.heard = self.loops.len() + self.random.len() + usize::from(self.bed.is_some());
    }

    pub fn bed_sound(&self) -> Option<u32> {
        self.bed.map(|b| b.0)
    }
    pub fn loops_playing(&self) -> usize {
        self.loops.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "flags 00000A01 16 0 0.00 0.00\nflags 00000A02 2 50 20.00 6.00\nmark 00001001 W0000003C 100 200 300 00000A01 0\nmark 00001002 I00001234 0 0 0 00000A02 1\nspace 00005000 00000B01 - - 00000B04\nicell 00001234 00005000\nxcell 0000003C -1 2 00005000\n";

    #[test]
    fn the_cooked_list_reads_back() {
        let a = Ambient::read(TEXT);
        assert_eq!(a.markers.len(), 2);
        assert_eq!(a.markers[0].place, Place::Exterior(0x3C));
        assert_eq!(a.markers[1].place, Place::Interior(0x1234));
        assert!(a.markers[1].disabled);
        assert_eq!(a.data[&0xA01].flags & LOOP, LOOP);
        // The exterior cell under the listener, and an interior's own.
        assert_eq!(a.space_at(Place::Exterior(0x3C), Vec3::new(-10.0, 8200.0, 0.0)), Some(0x5000));
        assert_eq!(a.space_at(Place::Exterior(0x3C), Vec3::new(10.0, 8200.0, 0.0)), None);
        assert_eq!(a.bed_at(Place::Interior(0x1234), Vec3::ZERO, 12.0), Some(0xB01), "no afternoon loop: the first");
        assert_eq!(a.bed_at(Place::Interior(0x1234), Vec3::ZERO, 23.0), Some(0xB04));
    }

    #[test]
    fn a_region_plays_only_in_its_weather_and_now_and_then() {
        let text = format!("{TEXT}region 00007000 00000A01 4 100\niregs 00001234 00007000\nwclass 00008001 1\nwclass 00008004 4\n");
        let mut a = Ambient::read(&text);
        let mut at = |place, weather, dt| a.region_sound(place, Vec3::ZERO, weather, dt, |_| Some((100.0, 2000.0)));
        let here = Place::Interior(0x1234);
        assert!(at(here, Some(0x8001), 1.0).is_none(), "a rainy sound in the sun");
        assert!(at(here, Some(0x8004), 9.0).is_none(), "too soon");
        let (sound, from) = at(here, Some(0x8004), 1.0).expect("its weather, its chance certain");
        assert_eq!(sound, 0xA01);
        assert!((100.0..=1050.0).contains(&from.unwrap().length()));
        assert!(at(Place::Interior(1), Some(0x8004), 10.0).is_none());
    }

    #[test]
    fn a_sound_keeps_its_hours_across_midnight() {
        let a = Ambient::read(TEXT);
        let night = a.data[&0xA02];
        assert!(night.at_hour(22.0) && night.at_hour(3.0) && !night.at_hour(12.0));
        assert!(a.data[&0xA01].at_hour(12.0), "no hours: all day");
    }
}
