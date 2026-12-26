// New Vitas. SPDX-License-Identifier: GPL-3.0-or-later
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

impl Changes {
    pub fn new(store: &Store) -> Changes {
        let Some(o) = over::over() else { return Changes::default() };
        let mods: Vec<bool> = store.plugins.iter().map(|p| o.is_mod(&p.name)).collect();
        let own = |plugin: u8| mods[plugin as usize];
        // A form only a mod has is named by what the mod changes, or by nothing.
        let first = mods.iter().position(|m| *m).unwrap_or(mods.len()) as u32;
        let changed = |sig: &[u8; 4]| store.of_type(sig).any(|l| own(l.plugin) && l.form_id >> 24 < first);
        let land = [b"LTEX", b"GRAS", b"TXST"].iter().any(|s| changed(s)) || o.touches_in(&["meshes\\landscape\\grass\\", "trees\\", "meshes\\landscape\\trees\\"]);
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
        Changes { mods, land, trees, moved, animated: animated.into_iter().collect(), scripted: nvv_cooked::loose::ScriptToggled::load(&o.base) }
    }

    fn own(&self, plugin: u8) -> bool {
        self.mods.get(plugin as usize).is_some_and(|m| *m)
    }

    fn form(&self, store: &Store, id: u32) -> bool {
        id != 0 && store.locate(id).is_some_and(|l| self.own(l.plugin))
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
        for p in placements {
            let apart = |refs: &nvv_cooked::loose::ScriptToggled| refs.has(p.form_id, p.base) || refs.refs.contains(&p.enable_parent);
            if c.form(store, p.base) || c.form(store, p.emittance) || self.animated.contains(&p.form_id) != c.animated.contains(&p.form_id) || apart(&self.script_toggled) != apart(&c.scripted) {
                return false;
            }
            if self.swap_sets(p.base).iter().any(|&t| c.form(store, t)) || store.model_of(p.base).ok().flatten().is_some_and(|m| o.touches(&m)) {
                return false;
            }
        }
        let Ok(rel) = file.strip_prefix(&self.out) else { return false };
        let Some(was) = nvv_cooked::worldpak::read(&o.base, &o.base.join(rel)) else { return false };
        match file.extension().is_some_and(|e| e == "nvc") {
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
