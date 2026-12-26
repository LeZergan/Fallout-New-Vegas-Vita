//! How loud each sound is (`sound/levels.txt`, `nvv-actors --levels`): its record's static
//! attenuation and its curve between the nearest and farthest distance [as NVForever nvf-play
//! sfx.rs `static_gain`, `distance_gain`]. A cook without the file plays as before it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What the game's effects are played at against the voices, New Vitas playing a voice as it
/// is: the original has its effects at 1 and its voices at 0.6 (`fDefaultEffectsVolume`,
/// `fDefaultVoiceVolume`) [observed by NVForever audio_out.rs `DEFAULT_VOLUMES`].
pub const EFFECTS: f32 = 1.0 / 0.6;
/// The same for footsteps (`fDefaultFootVolume` 0.5).
pub const FOOT: f32 = 0.5 / 0.6;

/// The curve of most sounds.
pub const USUAL: [f32; 5] = [1.0, 0.5, 0.2, 0.05, 0.0];
/// SOUN flags: 2D.
const TWO_D: u32 = 0x40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loud {
    /// The share of its volume the static attenuation leaves.
    pub gain: f32,
    pub curve: [f32; 5],
    /// As loud anywhere (no radii).
    pub everywhere: bool,
}

impl Loud {
    /// Its gain among effects (`base` [`EFFECTS`] or [`FOOT`]), its file at most as it is.
    pub fn at(&self, base: f32) -> f32 {
        (base * self.gain).min(1.0)
    }
}

#[derive(Clone, Debug)]
pub struct WeaponSound {
    pub files: Vec<String>,
    pub min: f32,
    pub max: f32,
    pub loud: Loud,
}

#[derive(Default)]
pub struct Levels {
    sounds: HashMap<u32, Loud>,
    /// By the file's name, which is a hash.
    files: HashMap<u64, Loud>,
    weapons: HashMap<u32, Vec<(Box<str>, WeaponSound)>>,
    spins: HashMap<u32, (f32, f32)>,
}

/// The hash a cooked sound file is named by (`sound/<16 hex digits>.wav`).
fn key(file: &str) -> Option<u64> {
    let name = file.rsplit('/').next()?.split('.').next()?;
    (name.len() == 16).then(|| u64::from_str_radix(name, 16).ok())?
}

fn loud(db: &str, curve: Option<&str>) -> Option<Loud> {
    let db = db.parse::<f32>().ok().filter(|d| d.is_finite())?;
    let mut c = USUAL;
    if let Some(t) = curve {
        for (to, v) in c.iter_mut().zip(t.split(',')) {
            *to = v.parse::<f32>().ok().filter(|v| v.is_finite())?.clamp(0.0, 100.0) / 100.0;
        }
    }
    Some(Loud { gain: 10f32.powf(-db.max(0.0) / 20.0), curve: c, everywhere: false })
}

impl Levels {
    pub fn parse(text: &str) -> Levels {
        let mut l = Levels::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let id = |k: usize| f.get(k).and_then(|h| u32::from_str_radix(h, 16).ok());
            let num = |k: usize| f.get(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
            match f[0] {
                "S" if f.len() > 3 => {
                    if let (Some(s), Some(flags), Some(v)) = (id(1), id(2), loud(f[3], f.get(4).copied())) {
                        l.sounds.insert(s, Loud { everywhere: flags & TWO_D != 0, ..v });
                    }
                }
                "F" if f.len() > 2 => {
                    if let (Some(k), Some(v)) = (key(f[1]), loud(f[2], f.get(3).copied())) {
                        l.files.insert(k, v);
                    }
                }
                "W" if f.len() > 6 => {
                    if let (Some(w), Some(v), Some(min), Some(max)) = (id(1), loud(f[3], f.get(7).copied()), num(4), num(5)) {
                        let files = f[6].split(',').map(|s| format!("sound/{s}")).collect();
                        l.weapons.entry(w).or_default().push((f[2].into(), WeaponSound { files, min, max: max.max(min + 1.0), loud: v }));
                    }
                }
                "spin" => {
                    if let (Some(w), Some(fire), Some(again)) = (id(1), num(2), num(3)) {
                        if fire >= 0.0 && again > fire {
                            l.spins.insert(w, (fire, again));
                        }
                    }
                }
                _ => {}
            }
        }
        l
    }

    /// Those of the cooked folder `dir`, read once.
    pub fn of(dir: &Path) -> Arc<Levels> {
        static READ: Mutex<Option<(PathBuf, Arc<Levels>)>> = Mutex::new(None);
        let mut read = READ.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, l)) = read.as_ref().filter(|(d, _)| d == dir) {
            return l.clone();
        }
        let l = Arc::new(Levels::parse(&nvv_cooked::files::read_to_string(dir.join("sound").join("levels.txt")).unwrap_or_default()));
        *read = Some((dir.to_path_buf(), l.clone()));
        l
    }

    /// SOUN `id`'s.
    pub fn sound(&self, id: u32) -> Option<Loud> {
        self.sounds.get(&id).copied()
    }

    /// A cooked sound file's, by its name.
    pub fn file(&self, file: &str) -> Option<Loud> {
        self.files.get(&key(file)?).copied()
    }

    /// Weapon `id`'s sound of `kind` (the cook's words, crate nvv-actors levels.rs).
    pub fn weapon(&self, id: u32, kind: &str) -> Option<&WeaponSound> {
        self.weapons.get(&id)?.iter().find(|(k, _)| &**k == kind).map(|(_, s)| s)
    }

    /// Between which times weapon `id`'s attack clip goes round while it is fired.
    pub fn spin(&self, id: u32) -> Option<(f32, f32)> {
        self.spins.get(&id).copied()
    }

    pub fn count(&self) -> usize {
        self.sounds.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_is_as_loud_as_its_record_says() {
        let l = Levels::parse("levels 1\nS 00012345 50 43.61\nS 00000002 10 0.00 100,60,30,10,0\nF 00112233445566aa.wav 20.00\nW 0000433F loop 3.96 125 3500 00112233445566ab.wav\nspin 0000433F 0.9670 1.6330\nW 1 fire x 1 2 a\nrubbish\n");
        let neon = l.sound(0x12345).unwrap();
        assert!(neon.everywhere && (neon.gain - 0.0066).abs() < 0.0001 && neon.curve == USUAL);
        assert_eq!(l.sound(2).unwrap().curve, [1.0, 0.6, 0.3, 0.1, 0.0]);
        // Never above the file's own volume.
        assert_eq!(l.sound(2).unwrap().at(EFFECTS), 1.0);
        assert!((l.file("sound/00112233445566aa.wav").unwrap().gain - 0.1).abs() < 1e-6);
        assert!(l.file("sound/gun_fire_1.wav").is_none());
        let spin = l.weapon(0x433F, "loop").unwrap();
        assert_eq!((spin.files.as_slice(), spin.min, spin.max), (&["sound/00112233445566ab.wav".to_string()][..], 125.0, 3500.0));
        assert_eq!((l.spin(0x433F), l.weapon(1, "fire").is_none()), (Some((0.967, 1.633)), true));
    }
}
