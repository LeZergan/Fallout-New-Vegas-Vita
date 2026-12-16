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
/// Seconds a background loop takes to give way [design, NVForever `BED_FADE`].
pub const BED_FADE: f32 = 2.0;
/// The background loop's loudness [hypothesis: to taste].
pub const BED_GAIN: f32 = 0.5;
/// The markers' loudness at their inner radius [hypothesis: to taste].
pub const MARKER_GAIN: f32 = 0.8;
/// Exterior cell size, game units.
const CELL: f32 = 4096.0;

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
    pub data: HashMap<u32, SoundData>,
    spaces: HashMap<u32, [Option<u32>; 4]>,
    icells: HashMap<u32, u32>,
    xcells: HashMap<(u32, i32, i32), u32>,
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
                Some(&"mark") => {
                    let place = match f.get(2).map(|p| p.split_at(1)) {
                        Some(("W", id)) => u32::from_str_radix(id, 16).ok().map(Place::Exterior),
                        Some(("I", id)) => u32::from_str_radix(id, 16).ok().map(Place::Interior),
                        _ => None,
                    };
                    if let (Some(reference), Some(place), Some(x), Some(y), Some(z), Some(sound)) = (hex(f.get(1)), place, num(3), num(4), num(5), hex(f.get(6))) {
                        a.markers.push(Marker { reference, place, pos: Vec3::new(x, y, z), sound, disabled: f.get(7) == Some(&"1") });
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
                _ => {}
            }
        }
        a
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
        // Which markers sound now: in this place, within reach, in their hours, enabled.
        let mut near: Vec<(f32, usize)> = Vec::new();
        for (k, m) in self.markers.iter().enumerate() {
            if m.place != place {
                continue;
            }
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
    fn a_sound_keeps_its_hours_across_midnight() {
        let a = Ambient::read(TEXT);
        let night = a.data[&0xA02];
        assert!(night.at_hour(22.0) && night.at_hour(3.0) && !night.at_hour(12.0));
        assert!(a.data[&0xA01].at_hour(12.0), "no hours: all day");
    }
}
