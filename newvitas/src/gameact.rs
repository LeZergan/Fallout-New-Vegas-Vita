//! What NVForever's game tells the layer that draws it, and that New Vitas used to drop: cell
//! resets (the dead that respawn), race and sex changes by scripts, the choices the player's
//! perks add to activating something (Devour, Murder, Deactivate), the activation idle
//! (drinking from water), notes given to the player, and the notices meant for the log.
//!
//! The rules are NVForever's (`respawn`, `appearance`, `activate_choices`, `idles`); this takes
//! what they ask for and hands it to `World`.

use crate::gamelayer::GameLayer;
use fnv_game::activate_choices::Picked;
use fnv_game::game::menus;
use fnv_sim::FormId;
use glam::Vec3;
use nvv_cooked::interiors::Place;

/// A cell reset: which cell, how long it was left, the actors that came back, and how many
/// containers went back to their authored contents.
pub struct CellResetView {
    pub cell: u32,
    pub hours: f64,
    pub respawned: Vec<u32>,
    pub containers: usize,
}

/// What the player picked in the perks' choice list.
pub enum ActPick {
    /// A perk's choice (its label): its script ran.
    Choice(String),
    /// The default action of `target` (Talk, Search): the activation goes on as E does it.
    Default(u32),
    /// The list of a target with no default action was closed.
    Closed,
}

impl GameLayer {
    /// The cell resets since the last call.
    pub fn take_cell_resets(&mut self) -> Vec<CellResetView> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_cell_resets().into_iter().map(|r| CellResetView { cell: r.cell.0, hours: r.hours_away, respawned: r.respawned.iter().map(|x| x.0).collect(), containers: r.containers.len() }).collect()
    }

    /// Where NVForever's world has reference `r` now: its place, position and heading.
    pub fn ref_now(&self, r: u32) -> Option<(Place, Vec3, f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let s = g.world.peek(FormId(r))?;
        let c = s.cell?;
        let place = match g.world.placed.world_of(c) {
            Some(w) => Place::Exterior(w.0),
            None => Place::Interior(c.0),
        };
        Some((place, Vec3::from(s.pos), s.rot[2]))
    }

    /// The race and sex changes scripts made since the last call: the actor, and whether the
    /// player's face is to become the race's first starting face (SexChange's reset).
    pub fn take_appearance_changes(&mut self) -> Vec<(u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_appearance_changes().into_iter().map(|c| (c.actor.0, c.reset)).collect()
    }

    /// Whether the player looks young (SetPCYoung: the race's own hair, no beard).
    pub fn player_young(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.player.young
    }

    /// The corner lines for the notes the player was given since the last call.
    pub fn take_note_notices(&mut self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let notes = g.take_note_notices();
        notes.into_iter().map(|n| g.note_notice_text(n)).collect()
    }

    /// What magic and the packages did that is only worth a line of the log (a Paralysis took
    /// hold, a cure ended effects, doors locked by a package).
    pub fn take_world_news(&mut self) -> Vec<String> {
        use fnv_game::magic_archetypes::MagicNews;
        let (magic, doors) = {
            let GameLayer::Running(g, ..) = self else { return Vec::new() };
            (g.take_magic_news(), std::mem::take(&mut g.package_door_notes))
        };
        let mut out = Vec::new();
        for m in magic {
            out.push(match m {
                MagicNews::Paralyzed { actor, seconds, .. } => format!("Magic: {} is paralysed for {seconds:.0} s", self.ref_name(actor.0)),
                MagicNews::Cured { actor, what, count } => format!("Magic: {what} ended {count} effects on {}", self.ref_name(actor.0)),
                MagicNews::Concussed { actor, seconds } => format!("Magic: {} is concussed for {seconds:.0} s", self.ref_name(actor.0)),
                MagicNews::Palm { target } => format!("Magic: the player's palm strike paralysed {}", self.ref_name(target.0)),
            });
        }
        for (actor, _package, locks, n) in doors {
            out.push(format!("Door: {} {} {n} doors for its package", self.ref_name(actor.0), if locks { "locks" } else { "unlocks" }));
        }
        out
    }

    /// The actors (the player) whose activation asks the idle tree for an animation.
    pub fn take_activate_idles(&mut self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.activate_idles).into_iter().map(|a| a.0).collect()
    }

    /// The player activates `target` by hand: when perks offer choices, their labels (the
    /// list is open in the game; `pick_activate` or `cancel_activate` closes it).
    pub fn open_activate_choices(&mut self, target: u32, no_default: bool) -> Option<Vec<String>> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(target);
        let opened = if no_default { g.open_activate_menu_only(id) } else { g.open_activate_menu(id) };
        if !opened {
            return None;
        }
        g.activate_menu.as_ref().map(|m| m.choices.iter().map(|c| c.label.clone()).collect())
    }

    /// The player picks button `index` of the list (the choices, then the default action).
    pub fn pick_activate(&mut self, index: usize) -> Option<ActPick> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(match g.pick_activate_choice(index)? {
            Picked::Choice(c) => ActPick::Choice(c.label),
            Picked::Default(t) => ActPick::Default(t.0),
            Picked::Closed(_) => ActPick::Closed,
        })
    }

    /// The list is put away with nothing done.
    pub fn cancel_activate(&mut self) {
        let GameLayer::Running(g, ..) = self else { return };
        g.activate_menu = None;
        if g.menu == Some(menus::MESSAGE) && g.boxes.is_empty() {
            g.close_menu();
        }
    }
}

/// A file the player's look reads when it changes (`World::refresh_player_layers`).
#[derive(Clone, Debug, PartialEq)]
pub enum LookFile {
    /// A layer model of the third-person body, read with its textures.
    Model(String),
    /// The first-person arms model, read with its textures.
    Arms(String),
    /// Raw bytes kept by `key`: an actor folder's file (folder, name) or a plain path.
    Raw { key: String, actor: Option<(&'static str, String)>, path: Option<std::path::PathBuf> },
}

/// What a look's worker read: the models (with textures), the arms, the raw files (None for
/// one that is missing, read as missing).
#[derive(Default)]
pub struct LookRead {
    pub models: Vec<(String, nvv_render::actors::ModelRead)>,
    pub arms: Option<(String, nvv_render::actors::ModelRead)>,
    pub raw: std::collections::HashMap<String, Option<Vec<u8>>>,
}

/// Whether the look can be made now.
pub enum LookState {
    /// Make it now: with what was read ahead, or (None) reading anything left in place.
    Go(Option<LookRead>),
    /// Its files are being read on a worker: the old look stays meanwhile.
    Wait,
}

/// The player's look's files read on a worker before the look is made. After a load the
/// look read its arms, morph targets, face models and layer models on the main thread, or
/// waited there for the workers: `ai.knockouts` held a frame 1194 ms (device,
/// reports/local/cx-room-1221/duel-device.log 44.489 s). The bytes are the same files the
/// main thread would read; only when the look appears changes (the old one stays drawn
/// until they are in, at most [`LookAhead::WAIT_US`]).
pub struct LookAhead<K> {
    asked: Option<(K, std::sync::Arc<std::sync::Mutex<Option<LookRead>>>, u64)>,
}

impl<K> Default for LookAhead<K> {
    fn default() -> Self {
        LookAhead { asked: None }
    }
}

impl<K: PartialEq> LookAhead<K> {
    /// How long a look waits for its worker before reading in place [design]. After a load
    /// the workers are busy past 3 s, and reading in place held a frame 1662 ms (device
    /// log 2026-12-22): this only covers a job that was lost.
    pub const WAIT_US: u64 = 30_000_000;

    /// The look for inputs `key` needing `needs`: go now (nothing to read, or read), or
    /// wait. `spawn` runs the reads on a worker; `dir` is the cooked folder.
    pub fn poll(&mut self, key: K, needs: Vec<LookFile>, now_us: u64, dir: &std::path::Path, spawn: impl FnOnce(Box<dyn FnOnce() + Send>)) -> LookState {
        if needs.is_empty() {
            self.asked = None;
            return LookState::Go(None);
        }
        if let Some((k, slot, since)) = &self.asked {
            if *k == key {
                let done = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
                if let Some(read) = done {
                    self.asked = None;
                    return LookState::Go(Some(read));
                }
                if now_us.saturating_sub(*since) > Self::WAIT_US {
                    self.asked = None;
                    return LookState::Go(None);
                }
                return LookState::Wait;
            }
        }
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (out, dir) = (slot.clone(), dir.to_path_buf());
        spawn(Box::new(move || {
            let read = read_look(&dir, needs);
            *out.lock().unwrap_or_else(|p| p.into_inner()) = Some(read);
        }));
        self.asked = Some((key, slot, now_us));
        LookState::Wait
    }

    /// The reads under way are not wanted (a menu makes the look at once).
    pub fn cancel(&mut self) {
        self.asked = None;
    }
}

/// Reads `needs` (any thread).
pub fn read_look(dir: &std::path::Path, needs: Vec<LookFile>) -> LookRead {
    let mut out = LookRead::default();
    for n in needs {
        match n {
            LookFile::Model(m) => {
                let load = nvv_render::actors::ActorSet::read_model_file(dir, &m);
                out.models.push((m, load));
            }
            LookFile::Arms(m) => {
                let load = nvv_render::actors::ActorSet::read_model_file(dir, &m);
                out.arms = Some((m, load));
            }
            LookFile::Raw { key, actor, path } => {
                let b = match (actor, path) {
                    (Some((sub, name)), _) => nvv_cooked::texpak::read_actor_file(dir, sub, &name),
                    (None, Some(p)) => nvv_cooked::files::read(p).ok(),
                    (None, None) => None,
                };
                out.raw.insert(key, b);
            }
        }
    }
    out
}

/// Files read on a worker by name: asked each frame, their bytes handed over once in (None
/// inside: the file is missing). The slide board's list (`actors/swaps.txt`) and its slides
/// were read on the main thread the first frame they were needed: `ai.looks` held a frame
/// 337 ms on the Vita (reports/local/cx-room-1221/duel-device.log 40.460 s).
#[derive(Default)]
pub struct FilesAhead {
    pending: std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<Option<Option<Vec<u8>>>>>>,
}

impl FilesAhead {
    /// File `name`: Some once read (its bytes, or None when missing), None while it is read
    /// (`read` runs on a worker through `spawn` the first time it is asked).
    pub fn get(&mut self, name: &str, spawn: impl FnOnce(Box<dyn FnOnce() + Send>), read: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Option<Option<Vec<u8>>> {
        if let Some(slot) = self.pending.get(name) {
            let done = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
            if done.is_some() {
                self.pending.remove(name);
            }
            return done;
        }
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let out = slot.clone();
        spawn(Box::new(move || {
            let b = read();
            *out.lock().unwrap_or_else(|p| p.into_inner()) = Some(b);
        }));
        self.pending.insert(name.to_string(), slot);
        None
    }

    /// Whether `name` is being read.
    pub fn reading(&self, name: &str) -> bool {
        self.pending.contains_key(name)
    }
}

#[cfg(test)]
mod files_tests {
    use super::*;

    #[test]
    fn a_file_is_read_once_on_a_worker_and_handed_over_once() {
        let mut ahead = FilesAhead::default();
        let mut job: Option<Box<dyn FnOnce() + Send>> = None;
        assert_eq!(ahead.get("swaps.txt", |j| job = Some(j), || Some(b"tex a b".to_vec())), None);
        assert!(ahead.reading("swaps.txt"));
        assert_eq!(ahead.get("swaps.txt", |_| panic!("read twice"), || None), None);
        job.take().unwrap()();
        assert_eq!(ahead.get("swaps.txt", |_| panic!("read twice"), || None), Some(Some(b"tex a b".to_vec())));
        assert!(!ahead.reading("swaps.txt"));
        // A missing file is handed over as missing.
        assert_eq!(ahead.get("gone.dds", |j| j(), || None), None);
        assert_eq!(ahead.get("gone.dds", |_| panic!("read twice"), || None), Some(None));
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;

    #[test]
    fn a_look_waits_for_its_files_then_goes_with_them() {
        let dir = std::env::temp_dir().join(format!("nvv-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("skin.bin");
        std::fs::write(&file, b"skin").unwrap();
        let needs = || vec![
            LookFile::Raw { key: "skin".into(), actor: None, path: Some(file.clone()) },
            LookFile::Raw { key: "gone".into(), actor: None, path: Some(dir.join("missing.fgm")) },
        ];
        let mut ahead: LookAhead<u32> = LookAhead::default();
        assert!(matches!(ahead.poll(1, Vec::new(), 0, &dir, |_| panic!("nothing to read")), LookState::Go(None)));
        let mut job: Option<Box<dyn FnOnce() + Send>> = None;
        assert!(matches!(ahead.poll(1, needs(), 0, &dir, |j| job = Some(j)), LookState::Wait));
        assert!(matches!(ahead.poll(1, needs(), 10, &dir, |_| panic!("read twice")), LookState::Wait));
        job.take().unwrap()();
        match ahead.poll(1, needs(), 20, &dir, |_| panic!("read twice")) {
            LookState::Go(Some(r)) => {
                assert_eq!(r.raw.get("skin"), Some(&Some(b"skin".to_vec())));
                assert_eq!(r.raw.get("gone"), Some(&None));
            }
            _ => panic!("read"),
        }
        // Other inputs: read again; a worker past its time: in place.
        assert!(matches!(ahead.poll(2, needs(), 30, &dir, |_| {}), LookState::Wait));
        assert!(matches!(ahead.poll(2, needs(), 30 + LookAhead::<u32>::WAIT_US + 1, &dir, |_| {}), LookState::Go(None)));
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }
}
