//! The saved game: a small text file (`ux0:data/newvitas/save.txt`) with where the player is,
//! the time of day, health, the weapon's rounds, and every placed actor whose state changed
//! (moved, hurt or dead). Written to `save.tmp` and renamed over the old file, so a save cut
//! short leaves the last good one.
//!
//! ```text
//! newvitas save 1
//! place I0001A2B3            (W<worldspace> or I<interior cell>)
//! pos x y z
//! look yaw pitch             (radians)
//! outside x y z              (where the player last was outside)
//! hour 10.25
//! health 87
//! gun 9 107                  (magazine, carried)
//! kills 3
//! found x,y x,y ...          (map markers found, by rounded position)
//! items 3 120                (Stimpaks, caps)
//! xp 350 2                   (experience, level)
//! radio RadioNewVegasTA      (the station the Pip-Boy is tuned to)
//! ammo E_Cell 8              (rounds for other weapons)
//! taken <REF> <REF> ...      (bodies searched)
//! actor <REF> x y z rot_z health dead(0/1)
//! ```

use fnv_save::{PluginEntry, PluginRemap};
use glam::Vec3;
use nvv_cooked::interiors::Place;
use std::path::Path;

/// How the plugins a save was made with stand to the ones played now. A form's first byte is
/// its plugin's place in the load order, so another order means other forms: the original
/// keeps the list in its saves and goes by it (`fnv_save::PluginRemap`).
#[derive(Debug, PartialEq, Eq)]
pub enum Fit {
    /// The same, or some only added after them; or a save from before the list was kept.
    AsIs,
    /// All there, in another order.
    Moved(PluginRemap),
    /// Some are not there: the save is not loaded.
    Missing(Vec<String>),
}

pub fn fit(saved: &[String], now: &[String]) -> Fit {
    let entries: Vec<PluginEntry> = saved.iter().map(|n| PluginEntry { name: n.clone(), size: 0 }).collect();
    let r = PluginRemap::from_names(&entries, now);
    let missing = r.missing();
    if !missing.is_empty() {
        Fit::Missing(missing)
    } else if r.is_identity() {
        Fit::AsIs
    } else {
        Fit::Moved(r)
    }
}

/// Why a save with [`Fit::Missing`] plugins is not loaded, for the player.
pub fn missing_text(missing: &[String]) -> String {
    let first = missing.first().map_or("", |m| m.as_str());
    let more = if missing.len() > 1 { format!(" and {} more", missing.len() - 1) } else { String::new() };
    format!("This save needs {first}{more}: choose its mods in MODS")
}

/// NVForever's game of a save (`nvf.json`), its forms in the order played now. `pairs`:
/// `fnv_game::game::SAVE_PAIR_FIELDS`. What cannot be told apart from a number is refused.
pub fn remap_game(game: &mut serde_json::Value, r: &PluginRemap, pairs: &[&str]) -> Result<(), String> {
    // A script's own function kept in the save holds its code, whose forms are not marked.
    if game.get("lambdas").and_then(|l| l.as_array()).is_some_and(|l| !l.is_empty()) {
        return Err("a mod's script in the save cannot be moved to another load order".into());
    }
    fnv_save::remap_json_with(game, r, pairs);
    script_values(game, r);
    Ok(())
}

/// The forms in the script extender's values (`fnv_script::XVal::Ref`, written `{"Ref": n}`),
/// which the walk above does not know.
fn script_values(v: &mut serde_json::Value, r: &PluginRemap) {
    match v {
        serde_json::Value::Array(l) => l.iter_mut().for_each(|e| script_values(e, r)),
        serde_json::Value::Object(o) => {
            let form = if o.len() == 1 { o.get("Ref").and_then(|n| n.as_u64()).and_then(|n| u32::try_from(n).ok()) } else { None };
            if let Some(id) = form {
                let (fnv_save::Remapped::Kept(n) | fnv_save::Remapped::Gone(n)) = r.form(id);
                o.insert("Ref".into(), n.into());
            } else {
                o.values_mut().for_each(|e| script_values(e, r));
            }
        }
        _ => {}
    }
}

/// A form of a plugin the save's own list did not have.
pub fn is_gone(id: u32) -> bool {
    fnv_save::is_gone(id)
}

const HEADER: &str = "newvitas save 1";

/// A mine or charge that lies, or a shot in the air (grenade, rocket).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotSave {
    pub laid: bool,
    pub weapon: u32,
    /// Who threw it (none: the player).
    pub shooter: Option<u32>,
    pub place: Place,
    pub pos: Vec3,
    /// Its speed, or for one that lies what it lies against.
    pub way: Vec3,
    pub age: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorSave {
    pub form_id: u32,
    pub pos: Vec3,
    pub rot_z: f32,
    pub health: f32,
    pub dead: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SaveGame {
    pub place: Place,
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub outside: Vec3,
    pub hour: f32,
    pub health: f32,
    pub mag: u32,
    pub reserve: u32,
    pub kills: u32,
    pub found: Vec<(i32, i32)>,
    /// Stimpaks and caps (None in a save from before items).
    pub items: Option<(u32, u32)>,
    /// Experience and level (None in a save from before them).
    pub xp: Option<(u32, u32)>,
    pub radio: Option<String>,
    /// The quest the player made active in the Pip-Boy (its name), if one.
    pub active_quest: Option<String>,
    /// The player's own map marker: the worldspace whose map it is on, and where.
    pub marker: Option<(u32, f32, f32)>,
    /// Mines and charges laid and what is in the air (Projectile::SaveGame @fnv 0x009c4ff0,
    /// decomp src/fallout/ai/combat/projectile.cpp).
    pub shots: Vec<ShotSave>,
    /// How far the actors are in their packages (`fnv_ai::progress`, one line of JSON).
    pub ai: Option<String>,
    /// The weapon held and the weapons carried with their magazines (None in a save from
    /// before weapons could be picked up).
    pub weapons: Option<(u32, Vec<(u32, u32)>)>,
    /// Bobby pins, skill points unspent and the skills' values (None in older saves).
    pub pins: Option<u32>,
    pub skills: Option<(u32, Vec<u32>)>,
    /// Quick-select hotkey slots (`D-Pad UP` wheel): 8 optional item FormIDs.
    pub hotkeys: [Option<u32>; 8],
    pub chosen_ammo: std::collections::BTreeMap<u32, u32>,
    pub sneaking: bool,
    pub pipboy_light: bool,
    pub third_person: bool,
    pub holstered: bool,
    pub ammo: Vec<(String, u32)>,
    pub taken: Vec<u32>,
    pub actors: Vec<ActorSave>,
}

fn place_text(p: Place) -> String {
    match p {
        Place::Exterior(w) => format!("W{w:08X}"),
        Place::Interior(c) => format!("I{c:08X}"),
    }
}

fn place_of(s: &str) -> Option<Place> {
    let v = u32::from_str_radix(s.get(1..)?, 16).ok()?;
    match s.as_bytes().first()? {
        b'W' => Some(Place::Exterior(v)),
        b'I' => Some(Place::Interior(v)),
        _ => None,
    }
}

impl SaveGame {
    /// Its forms in the order played now; false (and nothing changed) when the place the
    /// player is in is of no plugin of the save's.
    pub fn remap(&mut self, r: &PluginRemap) -> bool {
        let place = |p: Place| {
            Some(match p {
                Place::Exterior(w) => Place::Exterior(r.map(w)?),
                Place::Interior(c) => Place::Interior(r.map(c)?),
            })
        };
        let Some(here) = place(self.place) else { return false };
        self.place = here;
        self.marker = self.marker.and_then(|(w, x, y)| Some((r.map(w)?, x, y)));
        self.shots = std::mem::take(&mut self.shots)
            .into_iter()
            .filter_map(|s| {
                let shooter = match s.shooter {
                    Some(id) => Some(r.map(id)?),
                    None => None,
                };
                Some(ShotSave { weapon: r.map(s.weapon)?, shooter, place: place(s.place)?, ..s })
            })
            .collect();
        self.ai = self.ai.take().and_then(|text| {
            let mut v: serde_json::Value = serde_json::from_str(&text).ok()?;
            fnv_save::remap_json(&mut v, r);
            serde_json::to_string(&v).ok()
        });
        self.weapons = self.weapons.take().and_then(|(held, carried)| Some((r.map(held)?, carried.into_iter().filter_map(|(id, mag)| Some((r.map(id)?, mag))).collect())));
        for slot in &mut self.hotkeys {
            *slot = slot.and_then(|id| r.map(id));
        }
        self.chosen_ammo = std::mem::take(&mut self.chosen_ammo).into_iter().filter_map(|(w, a)| Some((r.map(w)?, r.map(a)?))).collect();
        self.taken = self.taken.iter().filter_map(|&id| r.map(id)).collect();
        self.actors = std::mem::take(&mut self.actors).into_iter().filter_map(|a| Some(ActorSave { form_id: r.map(a.form_id)?, ..a })).collect();
        true
    }

    pub fn to_text(&self) -> String {
        let v = |p: Vec3| format!("{:.1} {:.1} {:.1}", p.x, p.y, p.z);
        let mut t = format!(
            "{HEADER}\nplace {}\npos {}\nlook {:.4} {:.4}\noutside {}\nhour {:.3}\nhealth {:.1}\ngun {} {}\nkills {}\n",
            place_text(self.place),
            v(self.pos),
            self.yaw,
            self.pitch,
            v(self.outside),
            self.hour,
            self.health,
            self.mag,
            self.reserve,
            self.kills
        );
        if !self.found.is_empty() {
            t += "found";
            for (x, y) in &self.found {
                t += &format!(" {x},{y}");
            }
            t += "\n";
        }
        if let Some((s, c)) = self.items {
            t += &format!("items {s} {c}\n");
        }
        if let Some((x, l)) = self.xp {
            t += &format!("xp {x} {l}\n");
        }
        if let Some(r) = &self.radio {
            t += &format!("radio {r}\n");
        }
        if let Some(a) = self.ai.as_deref().filter(|a| !a.contains('\n')) {
            t += &format!("ai {a}\n");
        }
        if let Some(q) = self.active_quest.as_deref().filter(|q| !q.trim().is_empty()) {
            t += &format!("active {}\n", q.trim());
        }
        if let Some((w, x, y)) = self.marker {
            t += &format!("marker {w:08X} {x:.0} {y:.0}\n");
        }
        for s in &self.shots {
            let (p, d) = (s.pos, s.way);
            t += &format!("shot {} {:08X} {:08X} {} {} {} {} {} {} {} {}\n", if s.laid { "laid" } else { "flies" }, s.weapon, s.shooter.unwrap_or(0), place_text(s.place), p.x, p.y, p.z, d.x, d.y, d.z, s.age);
        }
        if let Some(p) = self.pins {
            t += &format!("pins {p}\n");
        }
        if let Some((points, values)) = &self.skills {
            t += &format!("skills {points}");
            for v in values {
                t += &format!(" {v}");
            }
            t += "\n";
        }
        if let Some((held, carried)) = &self.weapons {
            t += &format!("weapons {held:08X}");
            for (id, mag) in carried {
                t += &format!(" {id:08X}:{mag}");
            }
            t += "\n";
        }
        for (weapon, ammo) in self.chosen_ammo.iter().take(1024) {
            t += &format!("ammotype {weapon:08X} {ammo:08X}\n");
        }
        t += &format!("playerflags {} {} {} {}\n", self.sneaking as u8, self.pipboy_light as u8, self.third_person as u8, self.holstered as u8);
        if self.hotkeys.iter().any(Option::is_some) {
            t += "hotkeys";
            for slot in &self.hotkeys {
                match slot {
                    Some(id) => t += &format!(" {id:08X}"),
                    None => t += " 0",
                }
            }
            t += "\n";
        }
        for (k, n) in &self.ammo {
            t += &format!("ammo {k} {n}\n");
        }
        for chunk in self.taken.chunks(16) {
            t += "taken";
            for r in chunk {
                t += &format!(" {r:08X}");
            }
            t += "\n";
        }
        for a in &self.actors {
            t += &format!("actor {:08X} {} {:.4} {:.1} {}\n", a.form_id, v(a.pos), a.rot_z, a.health, a.dead as u8);
        }
        t
    }

    /// None when the text is not a save of this version or misses where the player is.
    pub fn parse(text: &str) -> Option<SaveGame> {
        let mut lines = text.lines();
        if lines.next()?.trim() != HEADER {
            return None;
        }
        let (mut place, mut pos) = (None, None);
        let mut s = SaveGame { place: Place::Exterior(0), pos: Vec3::ZERO, yaw: 0.0, pitch: 0.0, outside: Vec3::ZERO, hour: 10.0, health: 100.0, mag: 0, reserve: 0, kills: 0, found: Vec::new(), items: None, xp: None, radio: None, active_quest: None, marker: None, shots: Vec::new(), ai: None, weapons: None, pins: None, skills: None, hotkeys: [None; 8], chosen_ammo: Default::default(), sneaking: false, pipboy_light: false, third_person: false, holstered: false, ammo: Vec::new(), taken: Vec::new(), actors: Vec::new() };
        let mut outside = None;
        for l in lines {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|x| x.parse::<f32>().ok());
            let v3 = |i: usize| Some(Vec3::new(n(i)?, n(i + 1)?, n(i + 2)?));
            match f.first().copied() {
                Some("place") => place = f.get(1).and_then(|p| place_of(p)),
                Some("pos") => pos = v3(1),
                Some("look") => {
                    s.yaw = n(1).unwrap_or(0.0);
                    s.pitch = n(2).unwrap_or(0.0);
                }
                Some("outside") => outside = v3(1),
                Some("hour") => s.hour = n(1).unwrap_or(10.0).rem_euclid(24.0),
                Some("health") => s.health = n(1).unwrap_or(100.0),
                Some("gun") => {
                    s.mag = f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0);
                    s.reserve = f.get(2).and_then(|x| x.parse().ok()).unwrap_or(0);
                }
                Some("found") => {
                    s.found = f[1..].iter().filter_map(|k| {
                        let (x, y) = k.split_once(',')?;
                        Some((x.parse().ok()?, y.parse().ok()?))
                    }).collect();
                }
                Some("items") => s.items = Some((f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0), f.get(2).and_then(|x| x.parse().ok()).unwrap_or(0))),
                Some("xp") => s.xp = Some((f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0), f.get(2).and_then(|x| x.parse().ok()).unwrap_or(1))),
                Some("ai") => s.ai = Some(f[1..].join(" ")).filter(|a| !a.is_empty()),
                Some("radio") => s.radio = f.get(1).map(|x| x.to_string()),
                Some("active") => s.active_quest = Some(f[1..].join(" ")).filter(|q| !q.is_empty()),
                Some("marker") => s.marker = (|| Some((u32::from_str_radix(f.get(1)?, 16).ok()?, f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?)))(),
                Some("shot") => s.shots.extend((|| {
                    let hex = |i: usize| f.get(i).and_then(|x| u32::from_str_radix(x, 16).ok());
                    Some(ShotSave {
                        laid: *f.get(1)? == "laid",
                        weapon: hex(2)?,
                        shooter: Some(hex(3)?).filter(|&r| r != 0),
                        place: place_of(f.get(4)?)?,
                        pos: v3(5)?,
                        way: v3(8)?,
                        age: n(11)?,
                    })
                })()),
                Some("pins") => s.pins = f.get(1).and_then(|x| x.parse().ok()),
                Some("skills") => {
                    let v: Vec<u32> = f[1..].iter().filter_map(|x| x.parse().ok()).collect();
                    if let Some((p, rest)) = v.split_first() {
                        s.skills = Some((*p, rest.to_vec()));
                    }
                }
                Some("weapons") => {
                    if let Some(held) = f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()) {
                        let carried = f[2..]
                            .iter()
                            .filter_map(|x| {
                                let (id, mag) = x.split_once(':')?;
                                Some((u32::from_str_radix(id, 16).ok()?, mag.parse().ok()?))
                            })
                            .collect();
                        s.weapons = Some((held, carried));
                    }
                }
                Some("ammotype") if s.chosen_ammo.len() < 1024 => {
                    let id = |k: usize| f.get(k).and_then(|v| u32::from_str_radix(v, 16).ok()).filter(|v| *v != 0);
                    if let (Some(w), Some(a)) = (id(1), id(2)) {
                        s.chosen_ammo.insert(w, a);
                    }
                }
                Some("playerflags") => {
                    s.sneaking = f.get(1) == Some(&"1");
                    s.pipboy_light = f.get(2) == Some(&"1");
                    s.third_person = f.get(3) == Some(&"1");
                    s.holstered = f.get(4) == Some(&"1");
                }
                Some("ammo") => {
                    if let (Some(k), Some(n)) = (f.get(1), f.get(2).and_then(|x| x.parse().ok())) {
                        s.ammo.push((k.to_string(), n));
                    }
                }
                Some("hotkeys") => {
                    for (slot, raw) in s.hotkeys.iter_mut().zip(f[1..].iter()) {
                        *slot = u32::from_str_radix(raw, 16).ok().filter(|&v| v != 0);
                    }
                }
                Some("taken") => s.taken.extend(f[1..].iter().filter_map(|x| u32::from_str_radix(x, 16).ok())),
                Some("kills") => s.kills = f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0),
                Some("actor") => {
                    let (Some(id), Some(p), Some(rot), Some(h)) = (f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()), v3(2), n(5), n(6)) else { continue };
                    s.actors.push(ActorSave { form_id: id, pos: p, rot_z: rot, health: h, dead: f.get(7) == Some(&"1") });
                }
                _ => {}
            }
        }
        s.place = place?;
        s.pos = pos?;
        s.outside = outside.unwrap_or(s.pos);
        Some(s)
    }

    /// Reads `file`; None when it is missing or not a save.
    pub fn read(file: &Path) -> Option<SaveGame> {
        SaveGame::parse(&std::fs::read_to_string(file).ok()?)
    }

    /// Writes `text` to `file` through a temporary file beside it.
    pub fn write_text(file: &Path, text: &str) -> std::io::Result<()> {
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        // Some file systems refuse to rename over an existing file.
        let _ = std::fs::remove_file(file);
        std::fs::rename(&tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SaveGame {
        SaveGame {
            place: Place::Interior(0x0010_4E5C),
            pos: Vec3::new(3177.0, 2268.5, 14468.0),
            yaw: 1.25,
            pitch: -0.1,
            outside: Vec3::new(-71678.0, 522.0, 8273.0),
            hour: 21.5,
            health: 63.0,
            mag: 4,
            reserve: 107,
            kills: 2,
            found: vec![(-70992, 2560), (66007, -21924)],
            items: Some((3, 120)),
            xp: Some((350, 2)),
            radio: Some("RadioNewVegasTA".into()),
            active_quest: Some("Ain't That a Kick in the Head".into()),
            marker: Some((0xDA726, -67000.0, 3500.0)),
            shots: vec![
                ShotSave { laid: true, weapon: 0x000E_3778, shooter: None, place: Place::Interior(0x0010_4E5C), pos: Vec3::new(1.5, -2.25, 3.0), way: Vec3::Z, age: 1.5 },
                ShotSave { laid: false, weapon: 0x0000_4330, shooter: Some(0x0010_A0B1), place: Place::Exterior(0xDA726), pos: Vec3::new(10.0, 20.0, 30.0), way: Vec3::new(400.0, 0.5, -90.0), age: 0.75 },
            ],
            ai: Some("[{\"actor\":1,\"package\":2,\"patrol_point\":3}]".into()),
            weapons: Some((0x000E_3778, vec![(0x000E_3778, 9), (0x0008_F21A, 7)])),
            pins: Some(7),
            skills: Some((12, vec![15, 15, 15, 15, 40, 15, 15, 15, 15, 15, 15, 15, 15])),
            hotkeys: [Some(0x000E_3778), None, Some(0x0001_5169), None, None, None, None, Some(0x0008_F21A)],
            chosen_ammo: [(0x1234, 0x5678)].into_iter().collect(),
            sneaking: true,
            pipboy_light: true,
            third_person: true,
            holstered: true,
            ammo: vec![("E_Cell".into(), 8)],
            taken: vec![0x0010_A0B1],
            actors: vec![
                ActorSave { form_id: 0x0010_A0B1, pos: Vec3::new(-70000.0, 1000.0, 8300.0), rot_z: 3.1, health: 0.0, dead: true },
                ActorSave { form_id: 0x0010_A0B2, pos: Vec3::new(-70100.0, 1100.0, 8310.0), rot_z: 0.5, health: 12.0, dead: false },
            ],
        }
    }

    #[test]
    fn a_save_reads_back() {
        let s = sample();
        let back = SaveGame::parse(&s.to_text()).expect("parses");
        assert_eq!(back, s);
    }

    #[test]
    fn legacy_save_has_no_stale_ammo_or_player_flags() {
        let old = sample().to_text().lines().filter(|l| !l.starts_with("playerflags ") && !l.starts_with("ammotype ")).collect::<Vec<_>>().join("\n");
        let s = SaveGame::parse(&format!("{old}\nammotype 0000 dead\nammotype bad-data 1234\n")).unwrap();
        assert!(!s.sneaking && !s.pipboy_light && !s.third_person && !s.holstered && s.chosen_ammo.is_empty());
    }

    #[test]
    fn other_text_is_not_a_save() {
        assert!(SaveGame::parse("hello\nplace W000DA726\n").is_none());
        assert!(SaveGame::parse("newvitas save 1\nhour 3\n").is_none(), "no place or position");
    }

    #[test]
    fn writes_through_a_temporary_file() {
        let dir = std::env::temp_dir().join(format!("nvv-save-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("save.txt");
        SaveGame::write_text(&f, "old").unwrap();
        SaveGame::write_text(&f, &sample().to_text()).unwrap();
        assert_eq!(SaveGame::read(&f), Some(sample()));
        assert!(!dir.join("save.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod load_order_tests {
    use super::*;
    use serde_json::json;

    fn names(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    fn moved(saved: &[&str], now: &[&str]) -> PluginRemap {
        match fit(&names(saved), &names(now)) {
            Fit::Moved(r) => r,
            f => panic!("{f:?}"),
        }
    }

    #[test]
    fn a_save_fits_is_moved_or_names_what_is_missing() {
        let now = names(&["FalloutNV.esm", "Some Mod.esp", "Other.esp"]);
        assert_eq!(fit(&[], &now), Fit::AsIs, "a save from before the list");
        assert_eq!(fit(&names(&["falloutnv.esm", "some mod.ESP"]), &now), Fit::AsIs, "one added after them");
        assert!(matches!(fit(&names(&["FalloutNV.esm", "Other.esp"]), &now), Fit::Moved(_)));
        let Fit::Missing(m) = fit(&names(&["FalloutNV.esm", "Gone One.esp", "Other.esp", "Gone Two.esp"]), &now) else { panic!() };
        assert_eq!(m, ["Gone One.esp", "Gone Two.esp"]);
        assert_eq!(missing_text(&m), "This save needs Gone One.esp and 1 more: choose its mods in MODS");
        assert_eq!(missing_text(&m[..1]), "This save needs Gone One.esp: choose its mods in MODS");
    }

    #[test]
    fn every_form_of_the_world_half_moves() {
        let r = moved(&["Base.esm", "A.esp", "B.esp"], &["Base.esm", "B.esp", "A.esp"]);
        let text = "newvitas save 1\nplace I01000010\npos 1 2 3\nlook 0 0\noutside 1 2 3\nhour 10\nhealth 50\ngun 1 2\nkills 0\nai {\"0x01000011\":{\"at\":\"0x00000012\"}}\nmarker 02000013 5 6\nshot laid 01000014 02000015 W01000016 1 2 3 0 0 1 0.5\nweapons 01000017 01000017:5 00000018:6\nammotype 01000019 0200001A\nhotkeys 0100001B 0 0 0 0 0 0 0\ntaken 0200001C FF000001\nactor 0100001D 1.0 2.0 3.0 0 10 0\n";
        let mut s = SaveGame::parse(text).unwrap();
        assert!(s.remap(&r));
        assert_eq!(s.place, Place::Interior(0x0200_0010));
        assert_eq!(s.ai.as_deref(), Some("{\"0x02000011\":{\"at\":\"0x00000012\"}}"));
        assert_eq!(s.marker.unwrap().0, 0x0100_0013);
        assert_eq!((s.shots[0].weapon, s.shots[0].shooter, s.shots[0].place), (0x0200_0014, Some(0x0100_0015), Place::Exterior(0x0200_0016)));
        assert_eq!(s.weapons, Some((0x0200_0017, vec![(0x0200_0017, 5), (0x18, 6)])));
        assert_eq!(s.chosen_ammo.clone().into_iter().collect::<Vec<_>>(), [(0x0200_0019, 0x0100_001A)]);
        assert_eq!(s.hotkeys[0], Some(0x0200_001B));
        assert_eq!(s.taken, [0x0100_001C, 0xFF00_0001], "a form made in play stays");
        assert_eq!(s.actors[0].form_id, 0x0200_001D);
        // A place of no plugin the save lists.
        s.place = Place::Interior(0x0900_0001);
        assert!(!s.remap(&r));
    }

    #[test]
    fn the_games_half_moves_with_the_script_values_and_refuses_script_functions() {
        let r = moved(&["Base.esm", "A.esp", "B.esp"], &["Base.esm", "B.esp", "A.esp"]);
        let mut g = json!({ "refs": { "0x01000001": { "base": "0x02000002" } }, "then": ["0x01000003", "0x00000004"], "vars": [{ "ref": 0x0100_0005u32 }, { "Ref": 0x0200_0006u32 }, { "Num": 16777223.0 }], "lambdas": [] });
        remap_game(&mut g, &r, &["then"]).unwrap();
        assert_eq!(g, json!({ "refs": { "0x02000001": { "base": "0x01000002" } }, "then": ["0x02000003", "0x00000004"], "vars": [{ "ref": 0x0200_0005u32 }, { "Ref": 0x0100_0006u32 }, { "Num": 16777223.0 }], "lambdas": [] }));
        assert!(remap_game(&mut json!({ "lambdas": [{}] }), &r, &[]).is_err());
    }
}
