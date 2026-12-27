//! The game's sounds on top of `nvv_audio`: the player's shots, creatures' attack, hit and
//! death sounds where they are (`cooked/actors/sounds.txt`, made by `nvv-actors` from the
//! CREA records), and dialogue voices (`cooked/voice`, made by `nvv-dialogue`).
//!
//! Effects are WAV files decoded once and kept: the player's at boot ([`GameSound::preload`]),
//! the others on a worker the first time they are wanted (played as soon as they are
//! decoded; reading and decoding on the main thread cost the Vita 50-160 ms frames, observed
//! 2026-11-28). A voice is Ogg Vorbis decoded on a worker and played when ready.

use glam::Vec3;
use nvv_audio::{Mixer, Shared, Sound, Volume};
use crate::levels::{Levels, EFFECTS, FOOT};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// A creature sound of one kind: attenuation distances and the files picked from at random.
#[derive(Clone)]
struct Kind {
    min: f32,
    max: f32,
    /// Shared by all that have the same: 4,900 creatures' sounds are 49 lists.
    files: Arc<[String]>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VoiceState {
    None,
    /// Being decoded (generation, to drop a voice that is no longer wanted).
    Decoding(u32),
    Playing(u32),
    /// Decoded wrong or missing.
    Failed,
}

/// Decoded effects held at most (16-bit samples), besides those asked for together at boot
/// and those playing. Every effect decoded used to stay for the whole run: the heap climbed
/// from 225 to 257 MiB of 292 in Goodsprings and a 3 MiB block was then refused after a door
/// (codex-crash-20261218/device.log 517.8 s) [our budget: about 40 s of stereo].
/// 20 MiB since 2026-12-23: with 8 a session of 27 minutes decoded 2,074 effects again (500 MiB),
/// on the workers, beside the frame; the game data's pool gave the heap 24 back.
pub const SOUND_CACHE_BYTES: usize = 20 << 20;
/// What of them may go is held within this now: less where the heap is short ([`set_room`]).
static ROOM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(SOUND_CACHE_BYTES);

/// The most the decoded effects may hold from now on (at most [`SOUND_CACHE_BYTES`]); what is
/// over goes with [`GameSound::fit`] or the next effect decoded.
pub fn set_room(bytes: usize) {
    ROOM.store(bytes.min(SOUND_CACHE_BYTES), std::sync::atomic::Ordering::Relaxed);
}

/// An effect decoded (None: being decoded, or missing), when it was last wanted, and whether
/// it was asked for with others at once (the player's own sounds: kept).
struct Slot {
    snd: Option<Arc<Sound>>,
    used: u64,
    kept: bool,
}

/// The decoded effects by file, held within [`SOUND_CACHE_BYTES`]: past it the one wanted
/// longest ago that no voice of the mixer still plays is dropped (decoded again if wanted).
#[derive(Default)]
pub struct SoundCache {
    map: HashMap<String, Slot>,
    tick: u64,
    /// Samples' bytes of the entries that may go (not `kept`).
    bytes: usize,
    pub dropped: u64,
    pub dropped_bytes: u64,
}

fn sound_bytes(s: &Option<Arc<Sound>>) -> usize {
    s.as_ref().map_or(0, |s| s.data.bytes())
}

impl SoundCache {
    /// The effect (Some(None) while it is decoded or when it is missing), as wanted now.
    pub fn get(&mut self, k: &str) -> Option<Option<Arc<Sound>>> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(k).map(|e| {
            e.used = t;
            e.snd.clone()
        })
    }

    pub fn contains_key(&self, k: &str) -> bool {
        self.map.contains_key(k)
    }

    pub fn insert(&mut self, k: String, snd: Option<Arc<Sound>>) {
        self.put(k, snd, false);
    }

    /// As [`Self::insert`], `kept` marking it as never dropped.
    pub fn put(&mut self, k: String, snd: Option<Arc<Sound>>, kept: bool) {
        self.tick += 1;
        let add = sound_bytes(&snd);
        let kept = kept || self.map.get(&k).is_some_and(|e| e.kept);
        if let Some(old) = self.map.insert(k.clone(), Slot { snd, used: self.tick, kept }) {
            if !old.kept {
                self.bytes -= sound_bytes(&old.snd);
            }
        }
        if !kept {
            self.bytes += add;
        }
        self.trim(&k);
    }

    /// Drops the effects wanted longest ago until the budget holds; never `keep`, one asked
    /// to be kept, one being decoded, or one the mixer still holds.
    fn trim(&mut self, keep: &str) {
        while self.bytes > ROOM.load(std::sync::atomic::Ordering::Relaxed) {
            let oldest = self
                .map
                .iter()
                .filter(|(k, e)| !e.kept && k.as_str() != keep && e.snd.as_ref().is_some_and(|s| Arc::strong_count(s) == 1))
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some(e) = self.map.remove(&k) {
                let b = sound_bytes(&e.snd);
                self.bytes -= b;
                self.dropped += 1;
                self.dropped_bytes += b as u64;
            }
        }
    }

    /// Bytes held by the effects that may be dropped.
    pub fn held(&self) -> usize {
        self.bytes
    }
}

/// A file a worker has decoded.
enum Decoded {
    /// An effect: its file, whether it is kept, and how it is played now if it was wanted at once.
    Effect(String, Option<Arc<Sound>>, bool, Option<(f32, f32, Volume)>),
    /// The voice of this generation.
    Voice(u32, Option<Arc<Sound>>),
}

pub struct GameSound {
    pub mixer: Shared,
    dir: PathBuf,
    cache: Mutex<SoundCache>,
    /// Runs decoding jobs on a worker; None decodes here (the PC examples).
    pub spawn: Option<fn(Box<dyn FnOnce() + Send>)>,
    /// Where sounds asked for ahead of their need are decoded (loops, a region's), when not on
    /// the workers: a minute of music there kept a place's people waiting behind it.
    pub quiet: Option<fn(Box<dyn FnOnce() + Send>)>,
    /// Writes a line to the app's log (from any thread; its time stamps it).
    pub note: Option<fn(String)>,
    creatures: HashMap<u32, HashMap<String, Kind>>,
    /// Footstep takes by (material, kind) (`sound/footsteps.txt`).
    footsteps: HashMap<(String, String), Kind>,
    /// The creatures' own steps: sets by foot (0 left, 1 right, 2 left back, 3 right back),
    /// and the set of each creature base (the same file).
    feet: HashMap<u32, HashMap<u32, Kind>>,
    creature_feet: HashMap<u32, u32>,
    /// The sounds scripts play, by SOUN (`sound/script_sounds.txt`, `nvv-actors --soun`).
    scripted: HashMap<u32, Kind>,
    /// The items' pick-up and put-down SOUNs by base form, and the generic pair
    /// (`sound/item_sounds.txt`, `nvv-actors --soun`).
    items: HashMap<u32, (Option<u32>, Option<u32>)>,
    item_generic: (Option<u32>, Option<u32>),
    /// The doors' open SOUNs by base form (the same file).
    doors: HashMap<u32, u32>,
    /// The explosions' SOUNs by EXPL (`sound/script_sounds.txt`).
    blasts: HashMap<u32, Vec<u32>>,
    voice: Mutex<VoiceState>,
    /// What the workers have decoded, filed and begun by the thread that plays ([`GameSound::frame`]).
    /// They took the locks of the effects and of the mixer themselves, were put off their core
    /// by threads ahead of them, and the frame waited: 30 and 50 ms at a ghoul's blow (2026-12-24).
    done: (Sender<Decoded>, Mutex<Receiver<Decoded>>),
    generation: u32,
    rng: u32,
    /// How loud each sound is by its record (`crate::levels`).
    pub levels: Arc<Levels>,
    /// The weapons being fired that sound on ([`Self::hold_loop`]), by who holds them.
    held: HashMap<u64, HeldLoop>,
    /// The bobby pin's strain, sounding now ([`Self::strain`]).
    strain: Option<u32>,
}

/// A weapon's looping sound while it is fired.
struct HeldLoop {
    weapon: u32,
    /// The mixer's id, once its file is decoded.
    id: Option<u32>,
    gain: f32,
    pan: f32,
    /// Seconds it goes on unless held again.
    left: f32,
}

/// Volumes of the kinds of sound for a cook without `sound/levels.txt`, and for the few files
/// that are no SOUN's.
pub const GUN_GAIN: f32 = 0.45;
pub const CREATURE_GAIN: f32 = 0.9;
pub const VOICE_GAIN: f32 = 1.0;
pub const FOOTSTEP_GAIN: f32 = 0.4;
/// Others' steps, at their nearest.
pub const STEP_GAIN: f32 = 0.6;

impl GameSound {
    /// Reads `actors/sounds.txt` under the cooked folder `dir` (missing: no creature sounds).
    pub fn load(dir: &Path, mixer: Shared) -> GameSound {
        let mut creatures: HashMap<u32, HashMap<String, Kind>> = HashMap::new();
        if let Ok(t) = nvv_cooked::files::lines(dir.join("actors").join("sounds.txt")) {
            let mut lists = nvv_cooked::table::Same::<Arc<[String]>>::default();
            for l in t.lines().filter(|l| l.len() > 4) {
                let (Some(r), Some(min), Some(max)) = (l.hex(0), l.f32(2), l.f32(3)) else { continue };
                creatures.entry(r).or_default().insert(l.str(1).into_owned(), Kind { min, max, files: lists.of(&l, 4, |w| w.split(',').map(|s| format!("sound/{s}")).collect()) });
            }
        }
        let (mut footsteps, mut feet, mut creature_feet) = (HashMap::new(), HashMap::<u32, HashMap<u32, Kind>>::new(), HashMap::new());
        if let Ok(t) = nvv_cooked::files::read_to_string(dir.join("sound").join("footsteps.txt")) {
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                let files = |w: &str| w.split(',').map(|s| format!("sound/{s}")).collect::<Arc<[String]>>();
                let far = |w: Option<&&str>, or: f32| w.and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(or);
                match f[..] {
                    ["fst", material, kind, takes, ..] => {
                        // (A cook before others' steps has no distances.)
                        let k = Kind { min: far(f.get(4), 100.0), max: far(f.get(5), 1500.0), files: files(takes) };
                        footsteps.insert((material.to_string(), kind.to_string()), k);
                    }
                    ["feet", set, foot, _, _, takes] => {
                        if let (Ok(set), Ok(foot)) = (set.parse(), foot.parse()) {
                            feet.entry(set).or_default().insert(foot, Kind { min: far(f.get(3), 100.0), max: far(f.get(4), 1500.0), files: files(takes) });
                        }
                    }
                    ["crea", base, set] => {
                        if let (Ok(base), Ok(set)) = (u32::from_str_radix(base, 16), set.parse()) {
                            creature_feet.insert(base, set);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut scripted = HashMap::new();
        // The scripts' sounds, and the doors' and moving objects' (`nvv-actors --objects`).
        let (mut items, mut item_generic) = (HashMap::new(), (None, None));
        let mut doors = HashMap::new();
        let mut blasts = HashMap::new();
        for file in ["script_sounds.txt", "object_sounds.txt", "weather_sounds.txt", "item_sounds.txt", "ambient.txt"] {
            let Ok(t) = nvv_cooked::files::lines(dir.join("sound").join(file)) else { continue };
            for l in t.lines() {
                match &*l.str(0) {
                    "item" => {
                        if let Some(base) = l.hex(1) {
                            items.insert(base, (l.hex(2), l.hex(3)));
                        }
                        continue;
                    }
                    "blast" => {
                        if let Some(expl) = l.hex(1) {
                            blasts.insert(expl, (2..l.len()).filter_map(|k| l.hex(k)).collect());
                        }
                        continue;
                    }
                    "door" => {
                        if let (Some(base), Some(s)) = (l.hex(1), l.hex(2)) {
                            doors.insert(base, s);
                        }
                        continue;
                    }
                    "generic" => {
                        item_generic = (l.hex(1), l.hex(2));
                        continue;
                    }
                    _ => {}
                }
                // (Most lines of the world's own sounds are not sounds: their first word says so.)
                let Some(id) = l.hex(0).filter(|_| l.len() > 3) else { continue };
                let (Some(min), Some(max)) = (l.f32(1), l.f32(2)) else { continue };
                scripted.insert(id, Kind { min, max, files: l.str(3).split(',').map(|s| format!("sound/{s}")).collect() });
            }
        }
        GameSound { mixer, dir: dir.to_path_buf(), cache: Default::default(), spawn: None, quiet: None, note: None, creatures, footsteps, feet, creature_feet, scripted, items, item_generic, doors, blasts, voice: Mutex::new(VoiceState::None), done: { let (tx, rx) = channel(); (tx, Mutex::new(rx)) }, generation: 0, rng: 0x1234_5678, levels: Levels::of(dir), held: HashMap::new(), strain: None }
    }

    /// Gives reference `new` the creature sounds cooked for `like` (a spawn template: the
    /// references the game creates from an actor base sound as it does).
    pub fn alias_creature(&mut self, new: u32, like: u32) {
        if let Some(k) = self.creatures.get(&like).cloned() {
            self.creatures.insert(new, k);
        }
    }

    /// The sound of item `base` picked up (`up`) or put down: its own, else the generic
    /// one [NVForever world_sounds.rs `item_sound`], at `at` or at the listener. False
    /// when none was cooked.
    pub fn item(&mut self, base: u32, up: bool, at: Option<Vec3>, ear: Vec3, forward: Vec3) -> bool {
        self.item_sound_of(base, up).is_some_and(|s| self.scripted(s, at, ear, forward))
    }

    /// The SOUNs explosion `expl` goes off with, when cooked.
    pub fn blast(&self, expl: u32) -> Vec<u32> {
        self.blasts.get(&expl).cloned().unwrap_or_default()
    }

    /// The SOUN door `base` opens with, when cooked.
    pub fn door_open(&self, base: u32) -> Option<u32> {
        self.doors.get(&base).copied()
    }

    /// The SOUN [`Self::item`] plays for `base`, and whether it is the item's own.
    pub fn item_sound_of(&self, base: u32, up: bool) -> Option<u32> {
        let own = self.items.get(&base).and_then(|&(u, d)| if up { u } else { d });
        let generic = if up { self.item_generic.0 } else { self.item_generic.1 };
        own.or(generic)
    }

    /// The attenuation distances of SOUN `id`, when cooked.
    pub fn sound_range(&self, id: u32) -> Option<(f32, f32)> {
        self.scripted.get(&id).map(|k| (k.min, k.max))
    }

    /// The gain and pan of SOUN `id` at `at` for a listener at `ear`; `old` its gain at its
    /// nearest in a cook that does not know it.
    pub fn heard(&self, id: u32, old: f32, at: Vec3, ear: Vec3, forward: Vec3) -> (f32, f32) {
        let (min, max) = self.sound_range(id).unwrap_or((100.0, 2000.0));
        match self.levels.sound(id) {
            Some(l) => {
                let (g, pan) = nvv_audio::spatial_on(ear, forward, at, min, max.max(min + 1.0), &l.curve);
                (g * l.at(EFFECTS), pan)
            }
            None => {
                let (g, pan) = nvv_audio::spatial(ear, forward, at, min, max.max(min + 1.0));
                (g * old, pan)
            }
        }
    }

    /// SOUN `id`'s gain where it is not placed, or at its nearest.
    pub fn loudness(&self, id: u32, old: f32) -> f32 {
        self.levels.sound(id).map_or(old, |l| l.at(EFFECTS))
    }

    /// The gain of a file's sound at its nearest, and its curve when it has one of its own.
    fn loud(&self, files: &[String], old: f32, volume: Volume) -> (f32, Option<[f32; 5]>) {
        let base = if volume == Volume::Footsteps { FOOT } else { EFFECTS };
        files.first().and_then(|f| self.levels.file(f)).map_or((old, None), |l| (l.at(base), Some(l.curve)))
    }

    /// Holder `who`'s weapon goes on sounding for `seconds` (NAM7, TESObjectWEAP::pAttackLoop,
    /// include/TESObjectWEAP.h +0x228): its loop starts, or goes on from where it is; let go,
    /// it plays its end ([`nvv_audio::Mixer::finish`]). False: it has no such sound.
    pub fn hold_loop(&mut self, who: u64, weapon: u32, at: Option<Vec3>, ear: Vec3, forward: Vec3, seconds: f32) -> bool {
        let levels = self.levels.clone();
        let Some(s) = levels.weapon(weapon, "loop") else { return false };
        let (g, pan) = at.map_or((1.0, 0.0), |p| nvv_audio::spatial_on(ear, forward, p, s.min, s.max, &s.loud.curve));
        let gain = g * s.loud.at(EFFECTS);
        if self.held.get(&who).is_some_and(|h| h.weapon != weapon) {
            self.let_go(who);
        }
        let known = self.held.get(&who).and_then(|h| h.id);
        // Out of hearing: nothing starts.
        if known.is_none() && gain <= 0.001 {
            return true;
        }
        let id = known.or_else(|| s.files.first().and_then(|f| self.decoded(f)).map(|snd| self.mixer().play_on(snd, gain, pan, true, Volume::Effects)));
        if let Some(id) = id {
            self.mixer().set(id, gain, pan);
        }
        self.held.insert(who, HeldLoop { weapon, id, gain, pan, left: seconds });
        true
    }

    fn let_go(&mut self, who: u64) {
        if let Some(id) = self.held.remove(&who).and_then(|h| h.id) {
            self.mixer().finish(id);
        }
    }

    /// Lets go of the weapons no longer fired; once a frame, menus too.
    pub fn loops_frame(&mut self, dt: f32) {
        for h in self.held.values_mut() {
            h.left -= dt;
        }
        let over: Vec<u64> = self.held.iter().filter(|(_, h)| h.left <= 0.0).map(|(k, _)| *k).collect();
        for who in over {
            self.let_go(who);
        }
        // Its file was still being decoded when it was held.
        let late: Vec<(u64, u32, f32, f32)> = self.held.iter().filter(|(_, h)| h.id.is_none()).map(|(k, h)| (*k, h.weapon, h.gain, h.pan)).collect();
        for (who, weapon, gain, pan) in late {
            let Some(f) = self.levels.weapon(weapon, "loop").and_then(|s| s.files.first().cloned()) else { continue };
            if let Some(snd) = self.decoded(&f) {
                let id = self.mixer().play_on(snd, gain, pan, true, Volume::Effects);
                if let Some(h) = self.held.get_mut(&who) {
                    h.id = Some(id);
                }
            }
        }
    }

    /// Somebody else's shot with `weapon` at `at`: as others hear it (SNAM), else `files` between
    /// `min` and `max`.
    #[allow(clippy::too_many_arguments)]
    pub fn gun_at(&mut self, weapon: u32, (files, min, max): (&[String], f32, f32), at: Vec3, ear: Vec3, forward: Vec3) {
        let levels = self.levels.clone();
        match levels.weapon(weapon, "fire3d").or_else(|| levels.weapon(weapon, "fire")) {
            Some(s) => {
                let (g, pan) = nvv_audio::spatial_on(ear, forward, at, s.min, s.max, &s.loud.curve);
                self.one_of(&s.files, g * s.loud.at(EFFECTS), pan, Volume::Effects);
            }
            // It sounds by its loop alone.
            None if levels.weapon(weapon, "loop").is_some() => {}
            None => self.effect_at(files, at, min, max, ear, forward, 1.0),
        }
    }

    fn one_of(&mut self, files: &[String], gain: f32, pan: f32, volume: Volume) {
        if gain > 0.001 && !files.is_empty() {
            let pick = files[self.random(files.len())].clone();
            self.play(&pick, gain, pan, volume);
        }
    }

    /// `rel` decoded; else asked for.
    fn decoded(&mut self, rel: &str) -> Option<Arc<Sound>> {
        self.frame();
        let known = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(rel);
        if known.is_none() {
            self.preload_async(&[rel.to_string()]);
        }
        known.flatten()
    }

    /// SOUN `id`'s first file looping at `gain`, `pan` (`crate::ambient`): its mixer id, or
    /// None while it is still being decoded (asked for; the next call starts it).
    pub fn loop_handle(&mut self, id: u32, gain: f32, pan: f32) -> Option<u32> {
        let h = self.scripted_loop(id, gain)?;
        self.mixer().set(h, gain, pan);
        Some(h)
    }

    /// One of SOUN `id`'s files once at `gain`, `pan`: its mixer id, or None while it is
    /// still being decoded (asked for).
    pub fn once_handle(&mut self, id: u32, gain: f32, pan: f32) -> Option<u32> {
        let n = self.scripted.get(&id)?.files.len();
        let k = self.random(n);
        let rel = self.scripted.get(&id)?.files.get(k)?.clone();
        self.frame();
        let known = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(&rel);
        match known {
            Some(Some(snd)) => Some(self.mixer().play_on(snd, gain, pan, false, Volume::Effects)),
            Some(None) => None,
            None => {
                self.preload_async(&[rel]);
                None
            }
        }
    }

    pub fn set_handle(&mut self, h: u32, gain: f32, pan: f32) {
        self.mixer().set(h, gain, pan);
    }

    pub fn stop_handle(&mut self, h: u32) {
        self.mixer().stop(h);
    }

    pub fn handle_playing(&self, h: u32) -> bool {
        self.mixer().is_playing(h)
    }

    /// How many sounds scripts can play.
    pub fn scripted_count(&self) -> usize {
        self.scripted.len()
    }

    /// A sound a script plays (`PlaySound`, `PlaySound3D`): SOUN `id`, at `at` (heard from
    /// `ear` facing `forward`, attenuated by its own distances) or, without a place, as
    /// it is. False when it was not cooked.
    pub fn scripted(&mut self, id: u32, at: Option<Vec3>, ear: Vec3, forward: Vec3) -> bool {
        let Some(k) = self.scripted.get(&id) else { return false };
        let (min, max, files) = (k.min, k.max, k.files.clone());
        let l = self.levels.sound(id);
        let (g, pan) = match at.filter(|_| !l.is_some_and(|l| l.everywhere)) {
            Some(p) => match l {
                Some(l) => nvv_audio::spatial_on(ear, forward, p, min, max.max(min + 1.0), &l.curve),
                None => nvv_audio::spatial(ear, forward, p, min, max.max(min + 1.0)),
            },
            None => (1.0, 0.0),
        };
        self.one_of(&files, g * self.loudness(id, CREATURE_GAIN), pan, Volume::Effects);
        true
    }

    /// SOUN `id` (cooked as a script's) not placed, among the music: not slowed with the
    /// world ([`nvv_audio::Mixer::set_speed`]); the death's sting, MUSDeath.
    pub fn sting(&mut self, id: u32, gain: f32) -> bool {
        let Some(k) = self.scripted.get(&id) else { return false };
        let files = k.files.clone();
        self.one_of(&files, gain, 0.0, Volume::Music);
        true
    }

    /// SOUN `id` (cooked as a script's) looping, not placed: the mixer's id for
    /// [`GameSound::set_gain`] and [`GameSound::stop_playing`]; None while its file is
    /// being decoded (asked again, it starts once it is) or when it was not cooked.
    pub fn scripted_loop(&mut self, id: u32, gain: f32) -> Option<u32> {
        let rel = self.scripted.get(&id)?.files.first()?.clone();
        self.frame();
        let known = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(&rel);
        match known {
            Some(Some(snd)) => Some(self.mixer().play_on(snd, gain, 0.0, true, Volume::Effects)),
            Some(None) => None,
            None => {
                self.preload_async(&[rel]);
                None
            }
        }
    }

    /// A playing sound's gain (ramped over the next mix).
    pub fn set_gain(&mut self, playing: u32, gain: f32) {
        self.mixer().set(playing, gain, 0.0);
    }

    pub fn stop_playing(&mut self, playing: u32) {
        self.mixer().stop(playing);
    }

    /// The world's time rate for its sounds (1 normal; music and the radio keep theirs).
    pub fn set_speed(&mut self, speed: f32) {
        self.mixer().set_speed(speed);
    }

    pub fn creature_count(&self) -> usize {
        self.creatures.len()
    }

    pub fn footstep_count(&self) -> usize {
        self.footsteps.len()
    }

    /// The files of the SOUNs `ids` cooked for scripts and the interface (to preload).
    pub fn script_files(&self, ids: &[u32]) -> Vec<String> {
        ids.iter().filter_map(|id| self.scripted.get(id)).flat_map(|k| k.files.iter().cloned()).collect()
    }

    /// The footstep takes of `materials` (to preload).
    pub fn footstep_files(&self, materials: &[&str]) -> Vec<String> {
        self.footsteps.iter().filter(|((m, _), _)| materials.contains(&m.as_str())).flat_map(|(_, f)| f.files.iter().cloned()).collect()
    }

    /// The player's footstep of the first of `kinds` `material` has (dirt's when it has none).
    pub fn footstep(&mut self, material: &str, kinds: &[&str]) {
        let has = |m: &str| kinds.iter().find_map(|k| self.footsteps.get(&(m.to_string(), k.to_string())));
        let files = has(material).or_else(|| has("Dirt")).cloned();
        if let Some(f) = files {
            self.effect_on(&f.files, FOOTSTEP_GAIN, Volume::Footsteps);
        }
    }

    /// Somebody else's footstep at `at`, as [`Self::footstep`]; heard from `ear` facing
    /// `forward` (ImpactMixer::PlayFootstep @fnv 0x00837cc0).
    pub fn footstep_at(&mut self, material: &str, kinds: &[&str], at: Vec3, ear: Vec3, forward: Vec3) {
        let has = |m: &str| kinds.iter().find_map(|k| self.footsteps.get(&(m.to_string(), k.to_string())));
        let step = has(material).or_else(|| has("Dirt")).map(|k| (k.files.clone(), k.min, k.max));
        if let Some((files, min, max)) = step {
            self.placed(&files, at, (min, max), ear, forward, STEP_GAIN, Volume::Footsteps);
        }
    }

    /// How many feet the creature `base` is heard on (0: none, or not a creature).
    pub fn creature_feet(&self, base: u32) -> u32 {
        let set = self.creature_feet.get(&base).and_then(|s| self.feet.get(s));
        set.map_or(0, |s| if s.contains_key(&2) || s.contains_key(&3) { 4 } else { 2 })
    }

    /// Creature `base` sets down its `fall`th foot of [`Self::creature_feet`]: on four feet
    /// the left, the right back, the right, the left back [design: a walk's order].
    pub fn creature_step(&mut self, base: u32, fall: u32, at: Vec3, ear: Vec3, forward: Vec3) {
        let foot = if self.creature_feet(base) == 4 { [0, 3, 1, 2][fall as usize % 4] } else { fall % 2 };
        let Some(k) = self.creature_feet.get(&base).and_then(|s| self.feet.get(s)).and_then(|s| s.get(&foot)) else { return };
        let (files, min, max) = (k.files.clone(), k.min, k.max);
        self.placed(&files, at, (min, max), ear, forward, STEP_GAIN, Volume::Footsteps);
    }

    fn random(&mut self, n: usize) -> usize {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as usize % n.max(1)
    }

    /// Files what the workers have decoded and begins what was wanted: once a frame.
    pub fn frame(&self) {
        let rx = self.done.1.lock().unwrap_or_else(|p| p.into_inner());
        while let Ok(d) = rx.try_recv() {
            match d {
                Decoded::Effect(rel, snd, kept, play) => {
                    if let (Some(x), Some((gain, pan, volume))) = (&snd, play) {
                        self.mixer().play_on(x.clone(), gain, pan, false, volume);
                    }
                    self.cache.lock().unwrap_or_else(|p| p.into_inner()).put(rel, snd, kept);
                }
                Decoded::Voice(gen, snd) => {
                    let mut st = self.voice.lock().unwrap_or_else(|p| p.into_inner());
                    // (Another line by now otherwise.)
                    if *st == VoiceState::Decoding(gen) {
                        *st = match snd {
                            Some(s) => VoiceState::Playing(self.mixer().play_on(s, VOICE_GAIN, 0.0, false, Volume::Voice)),
                            None => VoiceState::Failed,
                        };
                    }
                }
            }
        }
    }

    fn decode(dir: &Path, rel: &str) -> Option<Arc<Sound>> {
        let ext = rel.rsplit('.').next().unwrap_or("wav").to_string();
        nvv_audio::decode_file(&dir.join(rel), &ext).ok().map(Arc::new)
    }

    /// Decodes `files` now (the sounds the player makes, at boot); how many decoded.
    pub fn preload(&mut self, files: &[String]) -> usize {
        let mut n = 0;
        for f in files {
            let s = Self::decode(&self.dir, f);
            n += s.is_some() as usize;
            self.cache.lock().unwrap_or_else(|p| p.into_inner()).put(f.clone(), s, true);
        }
        n
    }

    /// Decodes `files` on workers (with `spawn` set; else here): each is ready when its job
    /// ends, and a sound wanted before plays once it is.
    pub fn preload_async(&mut self, files: &[String]) {
        let Some(spawn) = self.quiet.or(self.spawn) else {
            self.preload(files);
            return;
        };
        // The files not known yet, marked as being decoded.
        let wanted: Vec<String> = {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            let mut v = Vec::new();
            for f in files {
                if !cache.contains_key(f) {
                    cache.insert(f.clone(), None);
                    v.push(f.clone());
                }
            }
            v
        };
        if wanted.is_empty() {
            return;
        }
        let (dir, done, note, many) = (self.dir.clone(), self.done.0.clone(), self.note, wanted.len() > 4);
        let job = move || {
            for rel in &wanted {
                let snd = Self::decode(&dir, rel);
                // Asked for with others at once (the player's own, at boot): kept.
                let _ = done.send(Decoded::Effect(rel.clone(), snd, many, None));
            }
            if let Some(note) = note {
                note(format!("Sound: the {} sounds asked for together are decoded", wanted.len()));
            }
        };
        // Many files: one after another on a thread of their own. As a job each, the 119
        // the player makes held all the workers for 35 s at the main menu, waiting on the
        // card, and a new game's start waited behind them for 9 s (device log 2026-12-16).
        if !many {
            spawn(Box::new(job));
            return;
        }
        let job = Arc::new(Mutex::new(Some(job)));
        let theirs = job.clone();
        let started = std::thread::Builder::new().name("nv_sound_preload".into()).stack_size(256 * 1024).spawn(move || {
            nvv_render::par::background_thread();
            let j = theirs.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(j) = j {
                j();
            }
        });
        if started.is_err() {
            let j = job.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(j) = j {
                spawn(Box::new(j));
            }
        }
    }

    /// Plays a short sound (path relative to the cooked folder): now if it is decoded, else
    /// once a worker has decoded it.
    fn play(&mut self, rel: &str, gain: f32, pan: f32, volume: Volume) {
        self.frame();
        let known = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(rel);
        match known {
            Some(Some(snd)) => {
                self.mixer().play_on(snd, gain, pan, false, volume);
            }
            Some(None) => {} // missing, or being decoded
            None => {
                self.cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel.to_string(), None);
                let (dir, rel, done) = (self.dir.clone(), rel.to_string(), self.done.0.clone());
                let job = move || {
                    let snd = Self::decode(&dir, &rel);
                    let _ = done.send(Decoded::Effect(rel, snd, false, Some((gain, pan, volume))));
                };
                match self.spawn {
                    Some(spawn) => spawn(Box::new(job)),
                    None => {
                        job();
                        self.frame();
                    }
                }
            }
        }
    }

    /// Lets go of the decoded effects over the room there is ([`set_room`]), those wanted longest
    /// ago first. The bytes of those that may go and stay.
    pub fn fit(&self) -> usize {
        let mut c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        c.trim("");
        c.held()
    }

    /// The decoded effects held (those that may go, and all), and how many went, for the log.
    pub fn cache_report(&self) -> String {
        let c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let all: usize = c.map.values().map(|e| sound_bytes(&e.snd)).sum();
        format!(
            "sounds decoded {} ({:.1} MiB, {:.1} of {:.0} MiB may go), {} dropped ({:.1} MiB)",
            c.map.len(),
            all as f32 / 1048576.0,
            c.held() as f32 / 1048576.0,
            ROOM.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1048576.0,
            c.dropped,
            c.dropped_bytes as f32 / 1048576.0
        )
    }

    fn mixer(&self) -> std::sync::MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One of the player's sounds `sound/<base>_<1..n>.wav`, not placed.
    pub fn player(&mut self, base: &str, n: usize, gain: f32) {
        let k = self.random(n) + 1;
        self.play(&format!("sound/{base}_{k}.wav"), gain, 0.0, Volume::Effects);
    }

    /// [`Self::player`] as loud as its record, SOUN `id`, says (`old` without the levels).
    pub fn player_as(&mut self, base: &str, n: usize, id: u32, old: f32) {
        let gain = self.loudness(id, old);
        self.player(base, n, gain);
    }

    /// The bobby pin under strain sounds on (UILockpickingPickTensionLPM, a loop) while `on`,
    /// and ends with it: when the pin breaks the original lets it go in 0.1 s and plays the
    /// break (LockPickMenu::DoIdle @fnv 0x0078eb50, states 3 and 4, lockpickmenu.cpp). Played
    /// once through instead, and three times as loud as its record, it covered the break
    /// (the user, 2026-12-26).
    pub fn strain(&mut self, on: bool) {
        const TENSION: u32 = 0x0003_84AC;
        if !on {
            if let Some(id) = self.strain.take() {
                self.mixer().finish(id);
            }
        } else if self.strain.is_none() {
            let gain = self.loudness(TENSION, 0.17);
            if let Some(snd) = self.decoded("sound/lockpick_tension_1.wav") {
                let id = self.mixer().play_on(snd, gain, 0.0, true, Volume::Effects);
                self.strain = Some(id);
            }
        }
    }

    /// One of `files` (relative to the cooked folder) at random, not placed (the player's
    /// weapon).
    pub fn effect(&mut self, files: &[String], gain: f32) {
        self.effect_on(files, gain, Volume::Effects);
    }

    fn effect_on(&mut self, files: &[String], gain: f32, volume: Volume) {
        if files.is_empty() {
            return;
        }
        let gain = self.loud(files, gain, volume).0;
        self.one_of(files, gain, 0.0, volume);
    }

    /// One of `files` at `at`, heard from `ear` facing `forward`, attenuated between `min`
    /// and `max` (a gunman's shot).
    #[allow(clippy::too_many_arguments)]
    pub fn effect_at(&mut self, files: &[String], at: Vec3, min: f32, max: f32, ear: Vec3, forward: Vec3, gain: f32) {
        self.placed(files, at, (min, max), ear, forward, gain, Volume::Effects);
    }

    #[allow(clippy::too_many_arguments)]
    fn placed(&mut self, files: &[String], at: Vec3, (min, max): (f32, f32), ear: Vec3, forward: Vec3, gain: f32, volume: Volume) {
        if files.is_empty() {
            return;
        }
        let (gain, curve) = self.loud(files, gain, volume);
        let (g, pan) = match curve {
            Some(c) => nvv_audio::spatial_on(ear, forward, at, min, max, &c),
            None => nvv_audio::spatial(ear, forward, at, min, max),
        };
        self.one_of(files, g * gain, pan, volume);
    }

    /// The sounds scripts play, weapon sounds, etc.
    /// The sound of the player's weapon for `event`, from its cooked sounds (the shot falls
    /// back to `sound/gun_fire_<n>.wav`).
    pub fn gun(&mut self, def: &crate::weapon::WeaponDef, event: &crate::weapon::GunEvent) {
        self.gun_with_silence(def, event, false);
    }

    /// Plays `event` for `def`, using `fire_silenced` (or quieter `fire`) when `silenced` is true.
    pub fn gun_with_silence(&mut self, def: &crate::weapon::WeaponDef, event: &crate::weapon::GunEvent, silenced: bool) {
        use crate::weapon::GunEvent;
        let (kind, gain_mul) = match event {
            GunEvent::Shot if silenced && def.sounds.contains_key("fire_silenced") => ("fire_silenced".to_string(), 1.0),
            GunEvent::Shot if silenced => ("fire".to_string(), 0.45),
            GunEvent::Shot => ("fire".to_string(), 1.0),
            GunEvent::Dry | GunEvent::Jammed => ("dry".to_string(), 1.4),
            GunEvent::Drawn => ("equip".to_string(), 1.4),
            GunEvent::Holstering => ("unequip".to_string(), 1.4),
            GunEvent::ReloadSound(n) => (format!("reload{n}"), 1.4),
            GunEvent::ActionSound(n) => (format!("attack{n}"), 1.4),
            GunEvent::ReloadStart if def.sounds.contains_key("reload") => ("reload".to_string(), 1.4),
            GunEvent::ReloadStart | GunEvent::ReloadDone => return,
        };
        match def.sounds.get(&kind) {
            Some(files) => {
                let files = files.clone();
                // By the weapon where its record says how loud: several share a file.
                if let Some(l) = self.levels.weapon(def.id, &kind).map(|s| s.loud) {
                    self.one_of(&files, l.at(EFFECTS) * if gain_mul < 1.0 { gain_mul } else { 1.0 }, 0.0, Volume::Effects);
                    return;
                }
                let base = if kind == "fire" || kind == "fire_silenced" { GUN_GAIN } else { GUN_GAIN * 1.4 };
                self.effect(&files, base * gain_mul);
            }
            // A gun's stand-in shot; a thrown weapon without its own throw is silent.
            // (One that sounds on while fired has its loop: [`Self::hold_loop`].)
            None if kind == "fire" && !def.thrown && !def.sounds.contains_key("loop") => self.player("gun_fire", 4, GUN_GAIN * gain_mul),
            None => {}
        }
    }

    /// A creature's sound of `kind` (`attack`, `hit`, `death`) where it is.
    pub fn creature(&mut self, form_id: u32, kind: &str, at: Vec3, ear: Vec3, forward: Vec3) {
        let Some(k) = self.creatures.get(&form_id).and_then(|c| c.get(kind)) else { return };
        let (min, max, n) = (k.min, k.max, k.files.len());
        let file = k.files[0..n].to_vec();
        self.placed(&file, at, (min, max), ear, forward, CREATURE_GAIN, Volume::Effects);
    }

    /// Starts a voice file (relative to the cooked folder), stopping the one before. Decoded by
    /// `spawn` on a worker.
    pub fn voice(&mut self, rel: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.stop_voice();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        *self.voice.lock().unwrap_or_else(|p| p.into_inner()) = VoiceState::Decoding(gen);
        // "pak:<part>:<offset>:<length>": a voice in `voice/voices.<part>` (`nvv-voicepak`).
        let slice = rel.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<usize>().ok()?))
        });
        let path = match slice {
            Some((part, ..)) => self.dir.join("voice").join(format!("voices.{part:03}")),
            None => self.dir.join(rel),
        };
        let done = self.done.0.clone();
        spawn(Box::new(move || {
            let bytes = match slice {
                Some((_, off, len)) => read_slice(&path, off, len),
                None => nvv_cooked::files::read(&path).ok(),
            };
            let sound = bytes.and_then(|b| nvv_audio::decode(b, "ogg").ok());
            let _ = done.send(Decoded::Voice(gen, sound.map(Arc::new)));
        }));
    }

    /// Whether the voice started last is still being decoded (not heard yet): a face's
    /// lip sync waits for it.
    pub fn voice_decoding(&self) -> bool {
        matches!(*self.voice.lock().unwrap_or_else(|p| p.into_inner()), VoiceState::Decoding(_))
    }

    pub fn stop_voice(&mut self) {
        let mut st = self.voice.lock().unwrap_or_else(|p| p.into_inner());
        if let VoiceState::Playing(id) = *st {
            self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        *st = VoiceState::None;
    }

    /// Whether the voice started last has finished (or could not play); false while it is
    /// being decoded or playing.
    pub fn voice_done(&self) -> bool {
        match *self.voice.lock().unwrap_or_else(|p| p.into_inner()) {
            VoiceState::Decoding(_) => false,
            // Not waiting for the mixer while the audio thread mixes: asked again next frame.
            VoiceState::Playing(id) => match self.mixer.try_lock() {
                Ok(m) => !m.is_playing(id),
                Err(_) => false,
            },
            VoiceState::None | VoiceState::Failed => true,
        }
    }
}

/// `len` bytes of a file from `off` (a voice in a part of the voice pack).
pub fn read_slice(path: &std::path::Path, off: u64, len: usize) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = nvv_cooked::files::open(path).ok()?;
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut b = vec![0u8; len];
    f.read_exact(&mut b).ok()?;
    Some(b)
}

#[cfg(test)]
mod item_sound_tests {
    use super::*;

    #[test]
    fn an_item_plays_its_own_pick_up_and_drop_sounds_else_the_generic_ones() {
        let dir = std::env::temp_dir().join(format!("nvv-item-sounds-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sound")).unwrap();
        std::fs::write(dir.join("sound").join("item_sounds.txt"), "00000A01 100 2000 up.wav\n00000A02 100 2000 down.wav\n000194E5 100 2000 g.wav\nitem 00161246 00000A01 -\ngeneric 000194E5 000194E6\n").unwrap();
        let s = GameSound::load(&dir, nvv_audio::Mixer::shared());
        assert_eq!(s.item_sound_of(0x0016_1246, true), Some(0xA01));
        // No drop sound of its own: the generic one.
        assert_eq!(s.item_sound_of(0x0016_1246, false), Some(0x0001_94E6));
        assert_eq!(s.item_sound_of(0x0000_1234, true), Some(0x0001_94E5));
        // The item lines are not sounds.
        assert_eq!(s.scripted_count(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    fn snd(bytes: usize) -> Option<Arc<Sound>> {
        Some(Arc::new(Sound { rate: 22050, channels: 1, region: None, data: vec![0; bytes / 2].into() }))
    }

    #[test]
    fn drops_the_oldest_unplayed_effect_past_the_budget() {
        let mut c = SoundCache::default();
        let mb = SOUND_CACHE_BYTES / 8;
        for k in 0..8 {
            c.insert(format!("s{k}"), snd(mb));
        }
        assert_eq!(c.held(), 8 * mb);
        // Wanted again: no longer the oldest.
        assert!(c.get("s0").is_some());
        c.insert("s8".into(), snd(mb));
        assert!(c.held() <= SOUND_CACHE_BYTES);
        assert!(c.contains_key("s0") && c.contains_key("s8"));
        assert!(!c.contains_key("s1"), "s1 was wanted longest ago");
        assert_eq!(c.dropped, 1);
    }

    #[test]
    fn never_drops_kept_playing_or_decoding_effects() {
        let mut c = SoundCache::default();
        let mb = SOUND_CACHE_BYTES / 8;
        c.put("player".into(), snd(4 * mb), true);
        let playing = snd(4 * mb);
        let held_by_mixer = playing.clone();
        c.insert("loop".into(), playing);
        c.insert("decoding".into(), None);
        c.insert("big".into(), snd(6 * mb));
        // Over budget (10 MiB may go) but nothing can: the loop plays, the new one is kept.
        assert_eq!(c.held(), 10 * mb);
        assert!(c.contains_key("player") && c.contains_key("loop") && c.contains_key("decoding") && c.contains_key("big"));
        drop(held_by_mixer);
        c.insert("small".into(), snd(mb));
        assert!(!c.contains_key("loop"), "the loop stopped and is the oldest");
        assert!(c.contains_key("player") && c.contains_key("decoding"));
        assert!(c.held() <= SOUND_CACHE_BYTES);
    }

    #[test]
    fn replacing_an_entry_keeps_the_count_exact() {
        let mut c = SoundCache::default();
        c.insert("a".into(), None);
        c.insert("a".into(), snd(1000));
        c.insert("a".into(), snd(3000));
        assert_eq!(c.held(), 3000);
        c.put("b".into(), snd(500), true);
        c.insert("b".into(), snd(700));
        assert_eq!(c.held(), 3000, "a kept entry stays kept");
    }
}
