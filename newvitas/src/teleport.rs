// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Test travel: with Settings > Gameplay > Test Mode on, TRIANGLE in the pause menu lists the
//! main places in the story's order, every place on the maps, and the active quest's target,
//! and puts the player there at once, found or not. For going round the game quickly to look
//! at it. Once used, the game saves nothing by itself until another save is loaded.

use nvv_cooked::interiors::{InteriorData, Place};
use nvv_game::pipboy::MapMarker;

/// What a row does.
#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    /// To the active quest's target.
    Quest,
    God,
    Supplies,
    /// To map marker `k` of the Pip-Boy's.
    Marker(usize),
    /// To where door `k` of the cooked doors leads.
    Door(usize),
}

pub struct Tester {
    pub rows: Vec<(String, Does)>,
    pub sel: usize,
    pub scroll: std::cell::Cell<f32>,
}

const MOJAVE: u32 = 0x000D_A726;
const STRIP: u32 = 0x0010_BEEA;

/// A main place: an interior cell, or where its map marker stands in its worldspace.
enum Main {
    Room(u32),
    Spot(u32, f32, f32),
}

/// The main places in the order the story comes to them.
const MAIN: [Main; 36] = [
    Main::Room(0x0010_3DF9),                // Doc Mitchell's house
    Main::Spot(MOJAVE, -70992.0, 2560.0),   // Goodsprings
    Main::Room(0x0010_6185),                // Prospector Saloon
    Main::Spot(MOJAVE, -56752.0, -52992.0), // Primm
    Main::Room(0x000D_6FAF),                // Bison Steve
    Main::Spot(MOJAVE, -83001.0, -101871.0), // Mojave Outpost
    Main::Spot(MOJAVE, -32672.0, -93824.0), // Nipton
    Main::Spot(MOJAVE, 22205.0, -32624.0),  // Novac
    Main::Spot(MOJAVE, -8472.0, -29784.0),  // REPCONN test site
    Main::Spot(MOJAVE, 21998.0, -9950.0),   // HELIOS One
    Main::Spot(MOJAVE, 51202.0, 22127.0),   // Boulder City
    Main::Spot(MOJAVE, 29675.0, 31778.0),   // 188 Trading Post
    Main::Room(0x000D_7506),                // Hidden Valley, L1
    Main::Spot(MOJAVE, -9670.0, 111810.0),  // Freeside's north gate
    Main::Room(0x0010_E029),                // Silver Rush
    Main::Spot(STRIP, -4802.0, -7925.0),    // The Strip
    Main::Room(0x0010_D2D4),                // The Tops
    Main::Room(0x0010_E429),                // Benny's floor
    Main::Room(0x0010_CC8F),                // Gomorrah
    Main::Room(0x0010_FDEB),                // Vault 21
    Main::Room(0x0010_D512),                // Lucky 38
    Main::Room(0x0010_F23C),                // Lucky 38, the suite
    Main::Spot(MOJAVE, -19736.0, 75896.0),  // Camp McCarran
    Main::Spot(MOJAVE, 34322.0, 125976.0),  // Nellis
    Main::Spot(MOJAVE, -108427.0, 96470.0), // Jacobstown
    Main::Spot(MOJAVE, -76022.0, 67091.0),  // Red Rock Canyon
    Main::Room(0x000E_60FD),                // Vault 22
    Main::Room(0x000E_C3A2),                // Vault 3
    Main::Room(0x000E_5F5F),                // Vault 11
    Main::Room(0x0012_9E5B),                // Vault 34
    Main::Spot(MOJAVE, 73323.0, 88910.0),   // Bitter Springs
    Main::Spot(MOJAVE, 59452.0, -11007.0),  // Camp Forlorn Hope
    Main::Spot(MOJAVE, 63127.0, -89233.0),  // Cottonwood Cove
    Main::Spot(MOJAVE, 90975.0, 45082.0),   // The Fort
    Main::Spot(MOJAVE, 74712.0, 24848.0),   // Hoover Dam
    Main::Room(0x0013_3172),                // General Oliver's compound
];

/// The door to arrive by in `cell`: one from outdoors, else any.
pub fn door_into(rooms: &InteriorData, cell: u32) -> Option<usize> {
    let into = |outdoors: bool| rooms.doors.iter().position(|d| d.to == Place::Interior(cell) && (!outdoors || matches!(d.at, Place::Exterior(_))));
    into(true).or_else(|| into(false))
}

impl Tester {
    /// `quest` the active quest's name, `god` whether god mode is on.
    pub fn new(markers: &[MapMarker], rooms: Option<&InteriorData>, quest: Option<&str>, god: bool) -> Tester {
        let mut rows = Vec::new();
        if let Some(q) = quest {
            rows.push((format!("> {q}"), Does::Quest));
        }
        rows.push((god_label(god), Does::God));
        rows.push(("+ Health, ammo, stimpaks, caps".to_string(), Does::Supplies));
        let mut taken = Vec::new();
        for m in &MAIN {
            match *m {
                Main::Room(cell) => {
                    let Some(rooms) = rooms else { continue };
                    let Some(d) = door_into(rooms, cell) else { continue };
                    let name = rooms.interiors.iter().find(|i| i.cell == cell).map_or("", |i| if i.full.is_empty() { &i.name } else { &i.full });
                    rows.push((name.to_string(), Does::Door(d)));
                }
                Main::Spot(world, x, y) => {
                    let near = |m: &MapMarker| (m.pos.x - x).hypot(m.pos.y - y);
                    let found = markers.iter().enumerate().filter(|(_, m)| m.world == world && near(m) < 600.0).min_by(|a, b| near(a.1).total_cmp(&near(b.1)));
                    if let Some((k, m)) = found {
                        rows.push((m.name.clone(), Does::Marker(k)));
                        taken.push(k);
                    }
                }
            }
        }
        let mut rest: Vec<(String, Does)> = markers.iter().enumerate().filter(|(k, _)| !taken.contains(k)).map(|(k, m)| (m.name.clone(), Does::Marker(k))).collect();
        rest.sort_by(|a, b| a.0.cmp(&b.0));
        rows.extend(rest);
        Tester { rows, sel: 0, scroll: Default::default() }
    }

    /// The chosen row moved by `by`: round the ends for one, stopping there for a page.
    pub fn step(&mut self, by: isize) {
        let n = self.rows.len().max(1) as isize;
        let to = self.sel as isize + by;
        self.sel = if by.abs() == 1 { to.rem_euclid(n) } else { to.clamp(0, n - 1) } as usize;
    }

    pub fn show_god(&mut self, god: bool) {
        if let Some(r) = self.rows.iter_mut().find(|r| r.1 == Does::God) {
            r.0 = god_label(god);
        }
    }
}

fn god_label(on: bool) -> String {
    format!("+ God mode: {}", if on { "ON" } else { "OFF" })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the private cooked data (`NVV_COOKED`): every main place is found.
    #[test]
    fn every_main_place_is_there() {
        let Some(dir) = std::env::var_os("NVV_COOKED").map(std::path::PathBuf::from) else { return };
        let rooms = InteriorData::read(&std::fs::read_to_string(dir.join("interiors/interiors.txt")).unwrap()).unwrap();
        let mut markers = Vec::new();
        for (file, own) in [("places.txt", true), ("places_worlds.txt", false)] {
            for l in std::fs::read_to_string(dir.join(file)).unwrap().lines() {
                let (world, l) = if own { (MOJAVE, l) } else { (u32::from_str_radix(&l[1..9], 16).unwrap(), &l[10..]) };
                let f: Vec<&str> = l.splitn(4, ' ').collect();
                let pos = glam::Vec3::new(f[0].parse().unwrap(), f[1].parse().unwrap(), f[2].parse().unwrap());
                markers.push(MapMarker { name: f[3].into(), pos, world, map: pos, root: MOJAVE, kind: 1 });
            }
        }
        let mut t = Tester::new(&markers, Some(&rooms), Some("quest"), false);
        assert_eq!(t.rows.len(), 3 + MAIN.len() + markers.len() - MAIN.iter().filter(|m| matches!(m, Main::Spot(..))).count());
        assert!(t.rows.iter().all(|r| !r.0.is_empty()));
        t.step(-1);
        assert_eq!(t.sel, t.rows.len() - 1);
        t.step(10);
        assert_eq!(t.sel, t.rows.len() - 1);
    }
}
