// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Which cells mods leave as the plain game has them ([`crate::over`]): a cell is made again
//! when a mod's plugin writes into it, changes a form that stands in it, or brings a model or a
//! picture it shows.

use crate::{over, Cooker};
use nvv_esm::typed::Placement;
use nvv_esm::{Cell, Store};
use std::collections::HashSet;
use std::path::Path;

/// What mods change of the world as a whole.
#[derive(Default)]
pub struct Changes {
    /// By load index: whether the plugin is a mod's.
    mods: Vec<bool>,
    /// The game's forms that mods write out and leave as they are ([`copied`]).
    copies: HashSet<u32>,
    /// The game's forms mods change, but nothing of them that a cell shows ([`looks`]).
    same_looks: HashSet<u32>,
    /// The land's looks (its textures, its grass): every exterior cell is made again.
    land: bool,
    /// A tree's form.
    trees: bool,
    /// The exterior cells a mod moves a persistent reference into or out of.
    moved: HashSet<(u32, (i32, i32))>,
    /// What the plain cook drew apart from the cells, against now.
    animated: HashSet<u32>,
    scripted: nvv_cooked::loose::ScriptToggled,
}

/// What of a form's record shows in a cell: all but its names, and where a worldspace's cells lie in the file.
fn shown(r: &nvv_esm::RecordData) -> Vec<([u8; 4], Vec<u8>)> {
    let mut all = Vec::new();
    let read = r.visit(|sig, data| {
        if ![b"FULL", b"DESC", b"EDID", b"OFST"].contains(&sig) {
            all.push((*sig, data.to_vec()));
        }
    });
    if read.is_err() {
        all.push((*b"????", r.payload.clone()));
    }
    all
}

/// What a cell takes from the form of an object standing in it: the kind of form, its model and that model's
/// textures. None for the forms it takes more from (lights, trees, grass, water).
fn looks(r: &nvv_esm::RecordData) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let more = [b"LIGH", b"TREE", b"GRAS", b"PWAT", b"WATR", b"LTEX", b"TXST", b"SCOL"].contains(&&r.header.sig);
    (!more).then(|| shown(r).into_iter().filter(|(sig, _)| [b"MODL", b"MODS", b"????"].contains(&sig) || &r.header.sig == b"ARMO" && [b"MOD2", b"MO2S"].contains(&sig)).collect())
}

/// The forms whose last word is a mod's, and the same as the game's before it. Editors write out the record of
/// every worldspace a plugin has a cell of: taken for a change, a plugin with one object in the Mojave had all
/// of its 16,384 cells made again (2026-12-26).
/// And of the others those that look the same in a cell: a gun with other damage stands in hundreds of rooms.
fn copied(store: &Store, mods: &[bool]) -> (HashSet<u32>, HashSet<u32>) {
    let own = |l: &nvv_esm::Loc| mods[l.plugin as usize];
    // (All the same, the same to look at.)
    let same = |id: &u32| {
        let no = (false, false);
        let (Some(now), Some(was)) = (store.locate(*id), store.replaced(*id).iter().rev().find(|l| !own(l))) else { return no };
        if now.sig != was.sig || now.deleted != was.deleted {
            return no;
        }
        let (Ok(a), Ok(b)) = (store.read(&now), store.read(was)) else { return no };
        // The forms it names have to be the same ones: a number stands for a plugin by the file's own count.
        let (new, old) = (store.remapper(a.plugin), store.remapper(b.plugin));
        let elsewhere = |d: &[u8]| d.windows(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).any(|id| new(id) != old(id) && store.locate(old(id)).is_some());
        let equal = |now: Vec<([u8; 4], Vec<u8>)>, was: Vec<([u8; 4], Vec<u8>)>| now == was && !was.iter().any(|(_, d)| elsewhere(d));
        let looks = looks(&a).zip(looks(&b)).is_some_and(|(now, was)| equal(now, was));
        // (Whether it lies packed in its file says nothing.)
        (a.flags() == b.flags() && equal(shown(&a), shown(&b)), looks)
    };
    let ids: HashSet<u32> = store.all_replaced().iter().map(|l| l.form_id).collect();
    let (mut all, mut to_see) = (HashSet::new(), HashSet::new());
    for id in ids.into_iter().filter(|id| store.locate(*id).is_some_and(|l| own(&l))) {
        match same(&id) {
            (true, _) => all.insert(id),
            (_, true) => to_see.insert(id),
            _ => false,
        };
    }
    (all, to_see)
}

impl Changes {
    pub fn new(store: &Store) -> Changes {
        let Some(o) = over::over() else { return Changes::default() };
        let mods: Vec<bool> = store.plugins.iter().map(|p| o.is_mod(&p.name)).collect();
        let own = |plugin: u8| mods[plugin as usize];
        // A form only a mod has is named by what the mod changes, or by nothing.
        let first = mods.iter().position(|m| *m).unwrap_or(mods.len()) as u32;
        let (copies, same_looks) = copied(store, &mods);
        let changed = |sig: &[u8; 4]| store.of_type(sig).any(|l| own(l.plugin) && l.form_id >> 24 < first && !copies.contains(&l.form_id));
        // (Most texture sets are for models' looks: the land has those its own textures name.)
        let of_land: HashSet<u32> = store
            .of_type(b"LTEX")
            .filter_map(|l| store.get(l.form_id).ok().flatten())
            .filter_map(|r| nvv_esm::typed::ltex_texture_set(&r, &store.remapper(r.plugin)))
            .collect();
        let sets = store.of_type(b"TXST").any(|l| own(l.plugin) && of_land.contains(&l.form_id) && !copies.contains(&l.form_id));
        let land = sets || [b"LTEX", b"GRAS"].iter().any(|s| changed(s)) || o.touches_in(&["meshes\\landscape\\grass\\", "trees\\", "meshes\\landscape\\trees\\"]);
        let trees = changed(b"TREE");
        let mut moved = HashSet::new();
        for cell in store.cells.iter().filter(|c| c.world != 0 && c.grid.is_none() && c.children.iter().any(|s| own(s.plugin))) {
            let now = store.load_cell(cell).map(|c| c.records).unwrap_or_default();
            let touched: HashSet<u32> = now.iter().filter(|r| own(r.plugin)).map(|r| r.header.form_id).collect();
            let mut before = cell.clone();
            before.children.retain(|s| !own(s.plugin));
            let was = store.load_cell(&before).map(|c| c.records).unwrap_or_default();
            for r in now.iter().chain(&was).filter(|r| touched.contains(&r.header.form_id)) {
                if let Some(p) = nvv_esm::typed::placement(r, &store.remapper(r.plugin)) {
                    moved.insert((cell.world, ((p.pos[0] / 4096.0).floor() as i32, (p.pos[1] / 4096.0).floor() as i32)));
                }
            }
        }
        let animated = nvv_cooked::files::read_to_string(o.base.join(nvv_cooked::actors::ACTOR_DIR).join("objects.txt")).map(|t| nvv_cooked::objects::Objects::refs(&t)).unwrap_or_default();
        Changes { mods, copies, same_looks, land, trees, moved, animated: animated.into_iter().collect(), scripted: nvv_cooked::loose::ScriptToggled::load(&o.base) }
    }

    fn own(&self, plugin: u8) -> bool {
        self.mods.get(plugin as usize).is_some_and(|m| *m)
    }

    fn form(&self, store: &Store, id: u32) -> bool {
        id != 0 && store.locate(id).is_some_and(|l| self.own(l.plugin)) && !self.copies.contains(&id)
    }

    /// Whether the form of an object standing in a cell looks another way now.
    fn base(&self, store: &Store, id: u32) -> bool {
        self.form(store, id) && !self.same_looks.contains(&id)
    }
}

impl Cooker<'_> {
    /// Whether the plain game's `file` (as the cooked folder names it) of `cell` still stands:
    /// `placements` are all it shows, `grid` is an exterior cell's place.
    pub(crate) fn unchanged(&mut self, file: &Path, cell: &Cell, grid: Option<(i32, i32)>, placements: &[Placement]) -> bool {
        let Some(o) = over::over() else { return false };
        let store = self.store;
        let changes = self.changes.clone();
        let c = &*changes;
        if c.own(cell.record.plugin) || cell.children.iter().any(|s| c.own(s.plugin)) || c.form(store, cell.world) {
            return false;
        }
        if grid.is_some_and(|g| c.land || c.moved.contains(&(cell.world, g))) {
            return false;
        }
        if let Some(t) = store.read(&cell.record).ok().and_then(|r| nvv_esm::typed::cell_template(&r, &store.remapper(r.plugin))) {
            if c.form(store, t.0) {
                return false;
            }
        }
        if placements.iter().any(|p| p.emittance != 0) && !self.same_emittance() {
            return false;
        }
        let shapes = file.extension().is_some_and(|e| e == "nvc");
        for p in placements {
            let apart = |refs: &nvv_cooked::loose::ScriptToggled| refs.has(p.form_id, p.base) || refs.refs.contains(&p.enable_parent);
            if c.form(store, p.emittance) || self.animated.contains(&p.form_id) != c.animated.contains(&p.form_id) || apart(&self.script_toggled) != apart(&c.scripted) {
                return false;
            }
            // What can be taken is drawn on its own, whatever it looks like (`is_loose`). Its collision is the cell's.
            let taken = |l: nvv_esm::Loc| nvv_cooked::loose::ITEM_SIGS.contains(&l.sig) && store.replaced(p.base).iter().all(|was| was.sig == l.sig);
            if shapes && store.locate(p.base).is_some_and(taken) && nvv_esm::typed::ragdoll_bones(p.form_id).is_none() {
                continue;
            }
            if c.base(store, p.base) {
                return false;
            }
            if self.swap_sets(p.base).iter().any(|&t| c.form(store, t)) || store.model_of(p.base).ok().flatten().is_some_and(|m| o.touches(&m)) {
                return false;
            }
        }
        let Ok(rel) = file.strip_prefix(&self.out) else { return false };
        let Some(was) = nvv_cooked::worldpak::read(&o.base, &o.base.join(rel)) else { return false };
        match shapes {
            true => nvv_cooked::CookedCell::texture_names(&was).is_ok_and(|names| !o.touches_shapes(&names)),
            false => true,
        }
    }

    /// The same of a distant square or block: made from the game's own landscape files, and the trees of `cells`.
    pub(crate) fn distant_unchanged(&mut self, file: &Path, world: u32, mut cells: impl Iterator<Item = (i32, i32)>) -> bool {
        let Some(o) = over::over() else { return false };
        let changes = self.changes.clone();
        if o.touches_in(&["meshes\\landscape\\lod\\", "trees\\"]) || changes.trees {
            return false;
        }
        let written = |c: &Cell| c.children.iter().any(|s| changes.own(s.plugin));
        if cells.any(|(x, y)| self.store.exterior_cell(world, x, y).is_some_and(written)) {
            return false;
        }
        file.strip_prefix(&self.out).is_ok_and(|rel| nvv_cooked::worldpak::size(&o.base, &o.base.join(rel)).is_some())
    }

    /// Whether the places cells take their glow's colour from are listed as in the plain game's cook: a cell
    /// names them by their number.
    fn same_emittance(&self) -> bool {
        let common = self.common.clone();
        common.emittance_same.get((), || {
            let was = over::over().and_then(|o| nvv_cooked::files::read_to_string(o.base.join(nvv_cooked::emittance::FILE)).ok());
            was.is_some_and(|w| w == nvv_cooked::emittance::write(&self.emittance_sources().0))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [sig.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
    }

    fn record(sig: &[u8; 4], id: u32, parts: &[Vec<u8>]) -> Vec<u8> {
        let body = parts.concat();
        [sig.as_slice(), &(body.len() as u32).to_le_bytes(), &0u32.to_le_bytes(), &id.to_le_bytes(), &[0; 8], &body].concat()
    }

    fn group(sig: &[u8; 4], records: &[Vec<u8>]) -> Vec<u8> {
        let body = records.concat();
        [b"GRUP".as_slice(), &(body.len() as u32 + 24).to_le_bytes(), sig, &[0; 12], &body].concat()
    }

    #[test]
    fn what_a_mod_only_writes_out_again_is_no_change() {
        let dir = std::env::temp_dir().join(format!("nvv-copies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stat = |id: u32, name: &str, model: &str| record(b"STAT", id, &[part(b"EDID", name.as_bytes()), part(b"MODL", model.as_bytes())]);
        let gun = |id: u32, damage: u8| record(b"WEAP", id, &[part(b"MODL", b"gun.nif"), part(b"DATA", &[damage; 15])]);
        // A texture set by number: 02000005 is the mod's own there, and nothing's in the game.
        let land = |id: u32, set: u32| record(b"LTEX", id, &[part(b"TNAM", &set.to_le_bytes())]);
        let game = [record(b"TES4", 0, &[]), group(b"STAT", &[stat(0x100, "a", "a.nif"), stat(0x101, "b", "b.nif")]), group(b"WEAP", &[gun(0x102, 5)]), group(b"LTEX", &[land(0x200, 0x100)])].concat();
        let head = record(b"TES4", 0, &[part(b"MAST", b"g.esm\0"), part(b"DATA", &[0; 8])]);
        let plugin = [head, group(b"STAT", &[stat(0x100, "other name", "a.nif"), stat(0x101, "b", "c.nif"), stat(0x0100_0800, "new", "n.nif")]), group(b"WEAP", &[gun(0x102, 9)]), group(b"LTEX", &[land(0x200, 0x100)])].concat();
        std::fs::write(dir.join("g.esm"), game).unwrap();
        std::fs::write(dir.join("m.esp"), plugin).unwrap();
        let store = Store::open(&dir, &["g.esm", "m.esp"], 1 << 20).unwrap();
        assert_eq!(copied(&store, &[false, true]), (HashSet::from([0x100, 0x200]), HashSet::from([0x102])));
        // Of two mods the last word counts, against the game's.
        assert_eq!(store.replaced(0x101).len(), 1);
        assert!(store.replaced(0x0100_0800).is_empty());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
