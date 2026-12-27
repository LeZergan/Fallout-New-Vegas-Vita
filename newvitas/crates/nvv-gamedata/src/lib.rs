// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! NVForever's own data in the cooked folder: `game.snap` (forms, references, game data) and the navmeshes'
//! pieces (`nav/nvf.idx`, `nav/nvf.bin`). Their types are the engine's and change with it, while a player's cook
//! stays: so each file says what its types were when it was cooked, and is read by any later version of the game
//! (`fnv_snap::shape`: fields and variants by name).
//!
//! `released/` keeps the types of every data that players have. When the engine changes a type, the test
//! `every_released_data_still_reads` says whether those cooks still read. If it fails, give the new field
//! `#[snap(new)]` (or `#[snap(new = <value>)]`) in the engine: older data then has that value there. What is worked
//! out from the field is then missing until the player's cooker has run its `gamesnap` step again, whose number in
//! `nvv-cooker/src/steps.txt` goes up with it. Never edit a file of `released/`; a release whose types are new adds
//! its own (`cargo test -p nvv-gamedata -- --ignored write_the_types`).

use fnv_nav::{NavMeshRecord, Space};
use fnv_snap::shape::{self, Shapes, Turn, Values};
use fnv_snap::{Error, Snap};
use std::io::Read;
use std::path::Path;

/// What `game.snap` holds.
pub type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

/// A piece of the navmeshes: (world, grid x, grid y, interior cell); an exterior's has interior 0, an interior's
/// has world 0.
pub type Key = (u32, i32, i32, u32);
pub type Piece = Vec<(NavMeshRecord, Option<u32>, Option<Space>)>;
/// Where the doors lead, where they stand, their locks, those disabled as placed.
pub type Doors = (Vec<(u32, u32, [f32; 3], f32, Space)>, Vec<(u32, [f32; 3])>, Vec<(u32, fnv_nav::graph::DoorLock)>, Vec<u32>);
/// Each piece's place in `nvf.bin`, and the doors.
pub type Index = (Vec<(Key, u64, u32)>, Doors);

/// The types of the data players have: `game.snap`, the navmeshes' index, their pieces. The first are those of the
/// cooks that do not say them (until 2026-12-26).
pub const RELEASED: [[&str; 3]; 1] = [[include_str!("../released/1-game.txt"), include_str!("../released/1-nav-index.txt"), include_str!("../released/1-nav-piece.txt")]];
const BEFORE: [&str; 3] = RELEASED[0];

/// `game.snap`'s bytes.
pub fn write_game(state: &State) -> Vec<u8> {
    shape::write(state)
}

/// `game.snap`, its types looked at; [`Values::read`] gives the [`State`].
pub fn open_game<R: Read + Send>(src: R) -> Result<Values<R>, Error> {
    Values::open::<State>(src, BEFORE[0])
}

/// All of the `game.snap` at `path`.
pub fn read_game(path: &Path) -> Result<State, Error> {
    open_game(std::fs::File::open(path).map_err(|e| Error::new(e.to_string()))?)?.read()
}

/// Before the navmeshes' index: this, the length of the pieces' types, those.
const NAV: &[u8; 8] = b"NVNAVI1\n";

fn types<T: Snap>() -> String {
    let (shapes, root) = Shapes::of::<T>();
    shapes.text(root)
}

/// `nvf.idx`'s bytes.
pub fn write_nav(index: &Index) -> Vec<u8> {
    let text = types::<Piece>();
    let mut out = NAV.to_vec();
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    out.extend(shape::write(index));
    out
}

/// How the pieces of `nvf.bin` are read.
#[derive(Debug, Default)]
pub struct Pieces(Option<Turn>);

impl Pieces {
    pub fn read(&self, bytes: &[u8]) -> Result<Piece, Error> {
        match &self.0 {
            None => fnv_snap::from_slice(bytes),
            Some(t) => fnv_snap::from_slice(&t.slice(bytes)?),
        }
    }
}

pub fn read_nav(bytes: &[u8]) -> Result<(Index, Pieces), Error> {
    let (theirs, rest) = match bytes.strip_prefix(NAV) {
        None => (BEFORE[2].replace('\r', ""), bytes),
        Some(b) => {
            let cut = || Error::new("the navmeshes' index is cut short");
            let (len, b) = b.split_first_chunk::<4>().ok_or_else(cut)?;
            let (text, b) = b.split_at_checked(u32::from_le_bytes(*len) as usize).ok_or_else(cut)?;
            (std::str::from_utf8(text).map_err(|_| Error::new("bad UTF-8"))?.to_string(), b)
        }
    };
    let turn = if theirs == types::<Piece>() { None } else { Some(Turn::to::<Piece>(&theirs)?) };
    Ok((shape::read::<Index>(rest, BEFORE[1])?.0, Pieces(turn)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> [String; 3] {
        [types::<State>(), types::<Index>(), types::<Piece>()]
    }

    /// A player's data, cooked by any release, is read by this version of the game.
    #[test]
    fn every_released_data_still_reads() {
        for (n, [game, index, piece]) in RELEASED.iter().enumerate() {
            let what = |e: Error| panic!("data of release {} would have to be cooked again: {e}", n + 1);
            Turn::to::<State>(game).unwrap_or_else(what);
            Turn::to::<Index>(index).unwrap_or_else(what);
            Turn::to::<Piece>(piece).unwrap_or_else(what);
        }
    }

    /// This version's types are kept, so that the next one is held to them.
    #[test]
    fn the_types_of_now_are_kept() {
        let kept = RELEASED.last().unwrap();
        let (kept, now) = (kept.map(|t| t.replace('\r', "")), now());
        for (k, n) in kept.iter().zip(&now) {
            let new = n.lines().find(|l| !k.lines().any(|o| o == *l));
            assert!(k == n, "the engine's types are not those of released/ any more. If players get this version, add its own there \
                (cargo test -p nvv-gamedata -- --ignored write_the_types) and to RELEASED. First new line: {new:?}");
        }
    }

    /// Writes the types of this version beside the crate, for `released/`: `NVV_TYPES_TO` names the folder.
    #[test]
    #[ignore = "writes released/<n>-*.txt"]
    fn write_the_types() {
        let to = std::env::var_os("NVV_TYPES_TO").map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("released"), std::path::PathBuf::from);
        for (name, text) in ["game", "nav-index", "nav-piece"].iter().zip(now()) {
            let n = RELEASED.len() + 1;
            std::fs::write(to.join(format!("{n}-{name}.txt")), text).unwrap();
        }
    }

    /// The lists whose lines are JSON of the engine's types, and what one line holds. (`rules.json` and the weapons,
    /// armour, ammunition, projectiles and explosions are not here: `hitrules.rs` gives a field they lack its default.)
    fn lists() -> [(&'static str, String, fn(&str) -> bool); 3] {
        use fnv_combat::data::{BodyPart, BodyPartData, DebrisModel};
        use fnv_sim::FormId;
        let body = BodyPartData { edid: Some("A".into()), model: None, parts: vec![BodyPart::default()], ragdoll: Some(FormId(7)) };
        let debris = vec![DebrisModel { percent: 50, model: "a.nif".into(), collision: true }];
        [
            ("body_parts", serde_json::to_string(&body).unwrap(), |l| serde_json::from_str::<BodyPartData>(l).is_ok()),
            ("debris", serde_json::to_string(&debris).unwrap(), |l| serde_json::from_str::<Vec<DebrisModel>>(l).is_ok()),
            ("form_lists", serde_json::to_string(&vec![FormId(7)]).unwrap(), |l| serde_json::from_str::<Vec<FormId>>(l).is_ok()),
        ]
    }

    /// (A new field of those types needs `#[serde(default)]`.)
    #[test]
    fn every_released_list_still_reads() {
        let released = [include_str!("../released/1-lists.txt")];
        for (n, text) in released.iter().enumerate() {
            for (name, now, reads) in lists() {
                let line = text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or_else(|| panic!("{name}"));
                assert!(reads(line), "{name} of release {} would have to be cooked again", n + 1);
                assert!(n + 1 < released.len() || line == now, "{name} is not as in released/ any more: if players get this version, add {}-lists.txt with the line\n{name} {now}", n + 2);
            }
        }
    }

    #[test]
    fn the_navmeshes_index_reads_with_and_without_its_types() {
        let index: Index = (vec![((1, -2, 3, 0), 7, 9)], (vec![(1, 2, [0.5; 3], 1.0, Space::World(5))], vec![(3, [1.0; 3])], Vec::new(), vec![8]));
        let piece: Piece = Vec::new();
        let bytes = write_nav(&index);
        let (back, pieces) = read_nav(&bytes).unwrap();
        assert_eq!(fnv_snap::to_vec(&back), fnv_snap::to_vec(&index));
        assert!(pieces.0.is_none() && pieces.read(&fnv_snap::to_vec(&piece)).unwrap().is_empty());
        let bare = read_nav(&fnv_snap::to_vec(&index)).unwrap();
        assert_eq!(fnv_snap::to_vec(&bare.0), fnv_snap::to_vec(&index));
        for end in 0..bytes.len() {
            assert!(read_nav(&bytes[..end]).is_err(), "{end}");
        }
    }

    /// A real cook (`NVV_COOKED`): its game data and every piece of its navmeshes.
    #[test]
    #[ignore = "requires NVV_COOKED, a cooked folder"]
    fn a_players_cook_reads() {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("NVV_COOKED"));
        let state = read_game(&dir.join("game.snap")).unwrap();
        println!("{} references, {} bytes of game data", state.1.refs.len(), std::fs::metadata(dir.join("game.snap")).unwrap().len());
        assert!(state.1.refs.len() > 1000);
        if let (Ok(idx), Ok(bin)) = (std::fs::read(dir.join("nav/nvf.idx")), std::fs::read(dir.join("nav/nvf.bin"))) {
            let (index, pieces) = read_nav(&idx).unwrap();
            assert!(index.0.len() > 1000);
            for (k, at, len) in &index.0 {
                pieces.read(&bin[*at as usize..][..*len as usize]).unwrap_or_else(|e| panic!("{k:?}: {e}"));
            }
        }
    }

    /// The same data sent through the turning of older types, as if its own were others (one type more, that nothing
    /// uses): nothing of it may come out otherwise. Tells what that costs.
    #[test]
    #[ignore = "requires NVV_COOKED, a cooked folder"]
    fn a_players_cook_turned_is_the_same() {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("NVV_COOKED"));
        let bytes = std::fs::read(dir.join("game.snap")).unwrap();
        let mut plain = Vec::new();
        // (Data that says its types is made bare again.)
        let bare: &[u8] = match bytes.starts_with(b"NVSNAP1\n") {
            false => &bytes,
            true => {
                plain.extend(fnv_snap::to_vec(&read_game(&dir.join("game.snap")).unwrap()));
                &plain
            }
        };
        let others = BEFORE[0].replace('\r', "") + "array 77 u8\n";
        let time = |turned: bool| {
            let t = std::time::Instant::now();
            let v = Values::open::<State>(bare, if turned { &others } else { BEFORE[0] }).unwrap();
            assert_eq!(v.turned(), turned);
            (v.read::<State>().unwrap(), t.elapsed().as_secs_f32())
        };
        let ((a, direct), (b, turned)) = (time(false), time(true));
        println!("{} bytes: read in {direct:.2} s, turned and read in {turned:.2} s", bare.len());
        // (Its maps are written in no fixed order, so the bytes are compared before they are read.)
        assert!(Turn::to::<State>(&others).unwrap().slice(bare).unwrap() == bare, "turning changed the data");
        assert_eq!((a.1.refs.len(), fnv_snap::to_vec(&a).len()), (b.1.refs.len(), fnv_snap::to_vec(&b).len()));
    }
}
