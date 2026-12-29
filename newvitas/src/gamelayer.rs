//! NVForever's game layer, resident on the Vita: its game data built on the PC
//! (`nvv-gamesnap`, `cooked/game.snap`) streamed in on a thread of its own while the world
//! loads (14 s on the Vita, observed 2026-11-28), then kept for the app's life (leaked: the
//! game borrows it) and NVForever's game run one frame per frame (2.6 ms on the Vita).
//!
//! What the game layer decides is brought into the port a system at a time; the quests
//! (the Pip-Boy's Quests page) first.

use nvv_game::hud::Face;
use fnv_sim::FormId;
use std::sync::mpsc::{channel, Receiver};

use nvv_gamedata::State;

/// The game's data once read (leaked, kept for the app's life): read-only, so the main
/// menu's IMPORT converts over it on a thread of its own even with a game running on it.
static STATE: std::sync::OnceLock<&'static State> = std::sync::OnceLock::new();

pub enum GameLayer {
    /// Not started yet: it reads beside the boot with a core of its own, else once the main
    /// menu is up (beside the boot it slowed both, 2026-11-28; that was the heap's one lock,
    /// which it no longer takes for its small blocks: `crate::snap_pool`).
    NotStarted,
    /// Being read on its thread.
    Loading { rx: Receiver<Result<State, String>>, since: u64 },
    /// Read, waiting for the main menu's choice (a new game, or the saved one).
    Ready(&'static State, f32),
    Running(Box<fnv_game::Game<'static>>, Sync, std::sync::Arc<crate::gametalk::Voices>),
    /// No game.snap, or it did not read.
    Off,
}

/// What stays here of a game lent to its thread ([`GameLayer::lend`]).
pub struct Lent(Sync, std::sync::Arc<crate::gametalk::Voices>);

/// What the game layer was last told of the player.
#[derive(Default)]
pub struct Sync {
    cell: Option<u32>,
    /// Where the port last put the player in NVForever's world (feet, cell): a script that
    /// moves the player (MoveTo, the opening's start) shows as a change from it.
    written: Option<([f32; 3], Option<u32>)>,
    /// Follow NVForever's place for the player at the next sync (a new game: the opening
    /// put the player in Doc Mitchell's house).
    follow: bool,
    /// What the HUD shows in its corner (phase 8): quests added and completed, new
    /// objectives, items added or removed, XP, reputation, a script's notification.
    /// With each its sound (`nvv_game::uisounds`; 0 none) and its picture.
    /// The line, its sound, its picture and the seconds it stays (0: the usual ones).
    pub notices: Vec<(String, u32, Face, f32)>,
    /// What is said of the quests, at the left of the view (`nvv_game::questlines`).
    quest_lines: Vec<nvv_game::questlines::Said>,
    /// What the player's activations open ([`Open`]), a script's `Activate` among them.
    opens: Vec<Open>,
    /// The Meltdown perk's blasts to set off (explosion, where, killer, weapon), and the
    /// bodies that gave one off.
    pub meltdowns: Vec<(u32, [f32; 3], u32, u32)>,
    /// What a script gave the player, for its pick-up sound (a plant harvested).
    pub item_sounds: Vec<u32>,
    melted: std::collections::HashSet<u32>,
    achievements: crate::gameachievements::Achievements,
    menu_answer: Option<crate::gamequestevents::MenuAnswer>,
    achievement_notices: Vec<crate::gameachievements::UnlockNotice>,
    markers: std::collections::HashMap<u32, Vec<(glam::Vec2, FormId)>>,
    reputation: crate::gamecrime::Reputation,
    /// The player's XP when last looked at.
    /// Quests announced (their first objective shown).
    announced: std::collections::HashSet<u32>,
    script_issues: std::collections::HashMap<String, std::collections::HashSet<String>>,
}

/// The default action of an activation by the player that the front end carries out: the
/// rules only report it [NVForever nvf-play script_events.rs `effects`, script.rs
/// `player_talks`; TESObjectREFR::Activate @fnv 0x00573170].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Open {
    Talk(u32),
    Container(u32),
    Terminal(u32),
    Furniture(u32),
    Lock(u32),
}

/// What the player's activation of a reference whose base is a `sig` opens, by its outcome.
fn opened(reference: FormId, sig: Option<[u8; 4]>, outcome: &serde_json::Value) -> Option<Open> {
    let id = |k: &str| outcome[k].as_str().and_then(|s| s.parse::<FormId>().ok()).map(|f| f.0);
    match outcome["result"].as_str()? {
        "talk" => id("actor").map(Open::Talk),
        "opened_container" => id("container").map(Open::Container),
        "locked" => Some(Open::Lock(reference.0)),
        "activated" => match &sig? {
            b"TERM" => Some(Open::Terminal(reference.0)),
            b"FURN" => Some(Open::Furniture(reference.0)),
            _ => None,
        },
        _ => None,
    }
}

/// Why the game layer is off, said on screen (2026-12-03: with game.snap unread nothing
/// of the game's works: no trade, nothing taken, scripted actors missing).
static OFF_WHY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn off(why: String) -> GameLayer {
    crate::warn!("Game layer: {why}: off");
    if let Ok(mut w) = OFF_WHY.lock() {
        *w = why;
    }
    GameLayer::Off
}

/// The Mojave (WastelandNV).
const WASTELAND_NV: u32 = 0x000D_A726;

/// Where a script moved the player: an interior (or the Mojave), the feet, the turn
/// (radians clockwise from north, as placements).
pub struct Moved {
    pub interior: Option<u32>,
    /// The worldspace when outside (the Mojave, Freeside, The Strip, ...).
    pub world: u32,
    pub feet: glam::Vec3,
    pub rot_z: f32,
}

/// A quest as the Pip-Boy shows it: its name, its objectives shown (text, done).
pub struct QuestView {
    pub name: String,
    pub objectives: Vec<(String, bool)>,
    pub completed: bool,
}

/// game.snap's reading logged every this many bytes (where its time goes on the device).
const PROGRESS_STEP: u64 = 8 << 20;

/// The card read ahead of the decoding in pieces this big, at most `AHEAD_PIECES` waiting.
const AHEAD_PIECE: usize = 1 << 20;
const AHEAD_PIECES: usize = 3;

/// The file read ahead on a thread of its own in big pieces while the snapshot decodes,
/// timed and logged as it goes. Read 64 KiB at a time beside the decoding, 24 of its 39 s
/// were spent waiting on the card (device log 2026-12-16).
struct Progress {
    pieces: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    piece: Vec<u8>,
    at: usize,
    read: u64,
    size: u64,
    next: u64,
    t0: u64,
    /// Microseconds the decoding waited for the card (the rest is decoding).
    io_us: u64,
}

impl Progress {
    fn new(mut file: nvv_cooked::files::Cooked, size: u64) -> Progress {
        let (tx, pieces) = std::sync::mpsc::sync_channel(AHEAD_PIECES);
        let spawned = std::thread::Builder::new().name("nv_gamesnap_read".into()).stack_size(64 * 1024).spawn(move || {
            crate::cpu::background();
            use std::io::Read;
            loop {
                let mut v = vec![0u8; AHEAD_PIECE];
                let mut n = 0;
                let r = loop {
                    match file.read(&mut v[n..]) {
                        Ok(0) => break Ok(()),
                        Ok(k) => {
                            n += k;
                            if n == v.len() {
                                break Ok(());
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => break Err(e),
                    }
                };
                v.truncate(n);
                let end = n == 0 || r.is_err();
                if tx.send(r.map(|_| v)).is_err() || end {
                    return;
                }
            }
        });
        if let Err(e) = spawned {
            crate::warn!("Game layer: no thread to read game.snap ahead ({e})");
        }
        Progress { pieces, piece: Vec::new(), at: 0, read: 0, size, next: PROGRESS_STEP, t0: crate::now_us(), io_us: 0 }
    }
}

impl std::io::Read for Progress {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.piece.len() {
            let t = crate::now_us();
            match self.pieces.recv() {
                Ok(Ok(v)) => {
                    self.piece = v;
                    self.at = 0;
                }
                Ok(Err(e)) => return Err(e),
                Err(_) => {
                    self.piece.clear();
                    self.at = 0;
                }
            }
            self.io_us += crate::now_us() - t;
        }
        let n = buf.len().min(self.piece.len() - self.at);
        buf[..n].copy_from_slice(&self.piece[self.at..self.at + n]);
        self.at += n;
        self.read += n as u64;
        if self.read >= self.next || (n == 0 && self.read > 0) {
            self.next += PROGRESS_STEP;
            crate::info!(
                "Game layer: game.snap {:.0} of {:.0} MiB after {:.1} s ({:.1} s of it waiting for the card), core {}",
                self.read as f32 / 1048576.0,
                self.size as f32 / 1048576.0,
                (crate::now_us() - self.t0) as f32 / 1e6,
                self.io_us as f32 / 1e6,
                crate::cpu::current_core()
            );
        }
        Ok(n)
    }
}

/// What of the last game is kept outside of it, gone before another begins in this process.
pub fn forget() {
    AHEAD_TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *AHEAD.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *ACHIEVEMENTS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    crate::gamedisarm::forget();
}

/// Says in the log what this version's cooker makes and the data here lacks. It is played all the same.
fn cook_parts() {
    let Some(parts) = nvv_cooked::parts::read(std::path::Path::new(crate::config::cooked_dir())) else {
        return crate::info!("Cooked data: by a cooker that did not say what it is made of");
    };
    match nvv_cooked::parts::lacking(&parts, include_str!("../crates/nvv-cooker/src/steps.txt")) {
        l if l.is_empty() => crate::info!("Cooked data: {} parts, none older than this version's", parts.len()),
        l => crate::info!("Cooked data: older than this version's in {} of its parts ({}); the cooker's update adds them", l.len(), l.join(", ")),
    }
}

impl GameLayer {
    /// Starts reading `cooked/game.snap` on a thread of its own (it would hold a worker for
    /// 14 s).
    pub fn start(dir: &std::path::Path) -> GameLayer {
        // Begun again in the same process: the records are still here.
        if let Some(&state) = STATE.get() {
            crate::jobs::spawn(|| {
                let awards = crate::gameachievements::Achievements::load();
                *ACHIEVEMENTS.lock().unwrap_or_else(|p| p.into_inner()) = Some(awards);
            });
            return GameLayer::Ready(state, 0.0);
        }
        let path = dir.join("game.snap");
        let Ok(file) = nvv_cooked::files::open(&path) else {
            return off("no cooked/game.snap".into());
        };
        crate::jobs::spawn(cook_parts);
        let (tx, rx) = channel();
        const STACK: usize = 1024 * 1024;
        let spawned = std::thread::Builder::new().name("nv_gamelayer".into()).stack_size(STACK).spawn(move || {
            // On a core of its own: left where the kernel put it, it shared core 0 with the boot
            // and each took as long as both together (device log 2026-11-30 18:40: 45 s for 13.5).
            if !crate::cpu::pin_current_thread(3) {
                crate::cpu::pin_current_thread(1);
            }
            crate::info!("Game layer: reading on core {}", crate::cpu::current_core());
            let size = file.metadata().map(|m| m.len()).unwrap_or(0);
            let reader = Progress::new(file, size);
            // Data another version of the game was made for is read too (`nvv_gamedata`).
            let values = nvv_gamedata::open_game(reader).map_err(|e| e.to_string());
            if values.as_ref().is_ok_and(|v| v.turned()) {
                crate::info!("Game layer: game.snap is from another version of the cooker: turned into this one's as it is read");
            }
            let pool = crate::snap_pool::open(crate::config::SNAP_POOL, STACK, crate::snap_pool::mark());
            let r = values.and_then(|v| v.read::<State>().map_err(|e| e.to_string()));
            match crate::snap_pool::close() {
                Some((used, full)) => crate::info!("Game layer: its small blocks take {:.1} MiB of their own{}", used as f32 / 1048576.0, if full { ": the pool was too small, the rest is on the heap" } else { "" }),
                None => crate::warn!("Game layer: no pool for its small blocks (open {pool})"),
            }
            if let Ok(state) = &r {
                let _ = MARKERS.set(map_markers(state));
            }
            let _ = tx.send(r);
        });
        match spawned {
            Ok(_) => {
                crate::info!("Game layer: reading game.snap on its own thread");
                crate::jobs::spawn(|| {
                    crate::gametalk::prepared_starts();
                    crate::gametalk::own_times();
                    if crate::gametalk::prepared_times().is_some() {
                        let parts = crate::gametalk::parts_present().len();
                        crate::info!("Voices: timing table and {parts} parts ready on loader");
                    }
                    let awards = crate::gameachievements::Achievements::load();
                    *ACHIEVEMENTS.lock().unwrap_or_else(|p| p.into_inner()) = Some(awards);
                });
                GameLayer::Loading { rx, since: crate::now_us() }
            }
            Err(e) => {
                off(format!("no thread ({e})"))
            }
        }
    }

    /// Poll the snapshot reader, or advance the running game and collect its events.
    /// When paused, collect events from input and AI without advancing the clock.
    pub fn frame(&mut self, tick: bool, loading: bool, seconds: f32) -> Option<String> {
        match self {
            GameLayer::Loading { rx, since } => {
                let r = rx.try_recv().ok()?;
                let read_ms = (crate::now_us() - *since) as f32 / 1000.0;
                match r {
                    Ok(state) => {
                        // Kept for the app's life: the game borrows it.
                        let state: &'static State = Box::leak(Box::new(state));
                        let _ = STATE.set(state);
                        *self = GameLayer::Ready(state, read_ms);
                        Some(format!("Game layer: game.snap read in {read_ms:.0} ms on its thread"))
                    }
                    Err(e) => {
                        *self = off(format!("game.snap did not read ({e})"));
                        None
                    }
                }
            }
            GameLayer::Running(g, sync, _) => {
                crate::gamequestevents::frame(g, tick, loading, seconds, &mut sync.menu_answer);
                notices_from_events(g, sync);
                sync.achievements.collect(&g.player.achievements, true, &mut sync.achievement_notices);
                None
            }
            GameLayer::Off | GameLayer::NotStarted | GameLayer::Ready(..) => None,
        }
    }

    /// None while loading. A failed restore must never enter New Game
    /// on top of the selected slot's already restored world.
    pub fn begin(&mut self, save: Option<&nvv_game::saves::Slot>) -> Result<Option<String>, String> {
        let GameLayer::Ready(state, _) = *self else { return Ok(None) };
        // A saved game is made on its own thread; the loading screen goes on until it is in.
        let restored = match save {
            Some(s) => match poll_ahead(s.game_file(), s.game_checksum(), &s.meta.plugins) {
                Some(r) => Some(r?),
                None => return Ok(None),
            },
            None => None,
        };
        let t = crate::now_us();
        let world = || fnv_sim::World::new(&state.0, &state.1, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
        // The lines last as long as their cooked voices (`crate::gametalk::Voices`).
        let voices = std::sync::Arc::new(crate::gametalk::Voices::new(&state.2, std::path::Path::new(crate::config::cooked_dir())));
        let t_voices = crate::now_us();
        let ahead = ACHIEVEMENTS.lock().unwrap_or_else(|p| p.into_inner()).take();
        let achievements = ahead.unwrap_or_else(crate::gameachievements::Achievements::load);
        let markers = MARKERS.get().cloned().unwrap_or_else(|| map_markers(state));
        let t_markers = crate::now_us();
        if let Some((mut g, times)) = restored {
            g.voice = Some(voices.clone());
            let line = format!("Game layer: NVForever's saved game restored on its thread ({times}); here {:.0} ms (voices {:.0}, achievements and markers {:.0}); {} quests running", (crate::now_us() - t) as f32 / 1000.0, (t_voices - t) as f32 / 1000.0, (t_markers - t_voices) as f32 / 1000.0, g.quests.values().filter(|q| q.running).count());
            let mut sync = Sync { achievements, markers, reputation: crate::gamecrime::Reputation::new(&g), ..Sync::default() };
            sync.achievements.collect(&g.player.achievements, false, &mut sync.achievement_notices);
            *self = GameLayer::Running(g, sync, voices);
            return Ok(Some(line));
        }
        {
            {
                {
                        let mut g = fnv_game::Game::new(&state.2, world(), cfg());
                        g.voice = Some(voices.clone());
                        g.new_game();
                        g.prepare_lines();
                        g.list_faction_people();
                        // The game's own opening: the player in Doc Mitchell's house at the
                        // start marker (VCG00 stage 0 moves the player there [observed by
                        // NVForever, runner.rs NEW_GAME_START]), and the character-
                        // generation quest started as the New Game menu does
                        // (`Game::start_chargen_quest`, VCG00 by the original's defaults):
                        // Doc Mitchell wakes the player, then the name, the Vigor Tester,
                        // the tag skills and the traits (`crate::gamechargen`).
                        let ctx = fnv_game::game::RunCtx { self_ref: Some(fnv_sim::FormId::PLAYER_REF), action_ref: None, quest: None };
                        if let Err(e) = g.run_source("player.moveto VCG01PlayerStartMarkerREF", ctx) {
                            crate::warn!("Game layer: the opening's start marker: {e}");
                        }
                        let vcg00 = state.2.quests.iter().find(|(_, d)| d.edid.as_deref() == Some("VCG00")).map(|(id, _)| *id);
                        let started = vcg00.is_some_and(|q| g.start_chargen_quest(q));
                        for _ in 0..10 {
                            g.tick();
                        }
                        let at = g.world.peek(fnv_sim::FormId::PLAYER_REF).map(|p| (p.cell, p.pos));
                        crate::info!("Game layer: the opening (VCG00 started: {started}); the player at {at:?}");
                        let line = format!(
                            "Game layer: NVForever's new game running (in {:.0} ms); {} quests, {} running",
                            (crate::now_us() - t) as f32 / 1000.0,
                            state.2.quests.len(),
                            g.quests.values().filter(|q| q.running).count()
                        );
                        let sync = Sync { follow: true, achievements, markers, reputation: crate::gamecrime::Reputation::new(&g), ..Sync::default() };
                        *self = GameLayer::Running(Box::new(g), sync, voices);
                        Ok(Some(line))
                }
            }
        }
    }

    /// Writes NVForever's game (its own save, `Game::snapshot`, as JSON: 0.1 MiB after a new
    /// game on the PC) to `path` on a thread of its own (through a temporary file).
    pub fn save(&self, path: &std::path::Path) {
        let GameLayer::Running(g, ..) = self else { return };
        let snap = g.snapshot();
        let (path, tmp) = (path.to_path_buf(), path.with_extension("tmp"));
        let _ = std::thread::Builder::new().name("nv_gamesave".into()).stack_size(256 * 1024).spawn(move || {
            crate::cpu::background();
            let t = crate::now_us();
            let ok = serde_json::to_vec(&snap).ok().and_then(|b| std::fs::write(&tmp, &b).ok().map(|_| b.len())).and_then(|n| std::fs::rename(&tmp, &path).ok().map(|_| n));
            match ok {
                Some(n) => crate::info!("Game layer: saved ({:.0} KiB) in {:.0} ms", n as f32 / 1024.0, (crate::now_us() - t) as f32 / 1000.0),
                None => crate::warn!("Game layer: the save was not written"),
            }
        });
    }

    /// NVForever's game as it is now, for a save (serialised off the main thread).
    pub fn snapshot(&self) -> Option<fnv_game::game::GameSnapshot> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(g.snapshot())
    }

    /// The placed reference of a cooked Pip-Boy marker.
    fn marker_at(&self, world: u32, pos: glam::Vec3) -> Option<FormId> {
        let Self::Running(_, sync, _) = self else { return None };
        sync.markers.get(&world)?.iter()
            .map(|(at, id)| (at.distance_squared(pos.truncate()), *id))
            .filter(|(distance, _)| *distance < 4.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, marker)| marker)
    }

    /// A cooked Pip-Boy marker found before this run: its challenges, no experience.
    pub fn discover_marker(&mut self, world: u32, pos: glam::Vec3) {
        let Some(marker) = self.marker_at(world, pos) else { return };
        let Self::Running(g, ..) = self else { return };
        if g.player.found_markers.insert(marker) {
            g.challenge_marker_found(marker);
        }
    }

    /// How near a cooked Pip-Boy marker is found from (`gameplaces::reach`), 0 while it is
    /// disabled; `unknown` for one the game does not hold.
    pub fn marker_reach(&self, world: u32, pos: glam::Vec3, unknown: f32) -> f32 {
        match (self, self.marker_at(world, pos)) {
            (Self::Running(g, ..), Some(marker)) => crate::gameplaces::reach(g, marker).unwrap_or(0.0),
            _ => unknown,
        }
    }

    /// How the map shows a cooked Pip-Boy marker not found yet (`gameplaces::shown`).
    pub fn marker_shown(&self, world: u32, pos: glam::Vec3) -> nvv_game::pipboy::Shown {
        match (self, self.marker_at(world, pos)) {
            (Self::Running(g, ..), Some(marker)) => crate::gameplaces::shown(g, marker),
            _ => nvv_game::pipboy::Shown::No,
        }
    }

    /// The saves scripts asked for since the last call: the autosave (`Autosave`) and the
    /// story's own (`SystemSave`) [NVForever nvf-play save.rs `autosaves`].
    pub fn script_saves(&mut self) -> (bool, bool) {
        let Self::Running(g, ..) = self else { return (false, false) };
        // ForceSave is an autosave that no setting holds back; ours has none.
        let forced = std::mem::take(&mut g.ui.force_saves) > 0;
        (std::mem::take(&mut g.ui.autosaves) > 0 || forced, std::mem::take(&mut g.ui.system_saves) > 0)
    }

    /// The player found a cooked Pip-Boy marker (`gameplaces::found`): the experience.
    pub fn find_marker(&mut self, world: u32, pos: glam::Vec3) -> Option<i64> {
        let marker = self.marker_at(world, pos)?;
        let Self::Running(g, ..) = self else { return None };
        crate::gameplaces::found(g, marker)
    }

    /// `gamewords::said`, or `english` without a game.
    pub fn said(&self, key: &str, english: &str) -> String {
        match self {
            Self::Running(g, ..) => crate::gamewords::said(g, key, english),
            _ => english.to_string(),
        }
    }

    /// The player's name, once character creation gave one.
    pub fn player_name(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.player.name.clone().filter(|n| !n.trim().is_empty())
    }

    /// NVForever's game while it runs.
    /// The sounds scripts asked for since the last call (`PlaySound`, `PlaySound3D`): the
    /// SOUN and where it is (its node's point, else its reference's place; none for one
    /// not placed).
    pub fn take_sound_requests(&mut self) -> Vec<(u32, Option<[f32; 3]>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let reqs = std::mem::take(&mut g.sound_requests);
        reqs.into_iter().map(|r| (r.sound.0, r.point.or_else(|| r.at.and_then(|a| g.world.peek(a)).map(|s| s.pos)))).collect()
    }

    /// The explosions scripts set off since the last call (PlaceAtMe of an EXPL): the
    /// explosion, where, and the reference that set it off. The other requests the rules
    /// leave for whoever draws the world (FireWeapon, dismembering, destruction stages, the
    /// console, the repair and caravan menus asked by scripts...) are counted into `unseen`
    /// and dropped: nothing reads them here yet, and they grew for the whole run.
    pub fn take_explosions(&mut self, unseen: &mut std::collections::BTreeMap<&'static str, usize>, fires: &mut Vec<(u32, u32, Option<[f32; 3]>)>, dismembers: &mut Vec<(u32, i32, Option<bool>)>, detonators: &mut Vec<u32>) -> Vec<(u32, [f32; 3], Option<u32>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        use fnv_game::combat::CombatRequest;
        let mut out = Vec::new();
        for r in std::mem::take(&mut g.combat_requests) {
            match r {
                CombatRequest::Explode { explosion, at, source } => out.push((explosion.0, at, source.map(|s| s.0))),
                CombatRequest::Fire { from, weapon, muzzle } => fires.push((from.0, weapon.0, muzzle)),
                CombatRequest::Detonate(a) => detonators.push(a.0),
                CombatRequest::Dismember { actor, location, explode, .. } => dismembers.push((actor.0, location, explode)),
                #[allow(unreachable_patterns)]
                _ => *unseen.entry("other combat requests").or_default() += 1,
            }
        }
        let mut drop_all = |name: &'static str, n: usize| {
            if n > 0 {
                *unseen.entry(name).or_default() += n;
            }
        };
        drop_all("console commands", std::mem::take(&mut g.console_requests).len());
        drop_all("console lines", std::mem::take(&mut g.console_out).len());
        drop_all("menu taps", std::mem::take(&mut g.ui_taps).len());
        // Knockouts are followed by their state (`World::knockouts_frame`).
        g.knockout_news.clear();
        out
    }

    /// The animation groups scripts asked of objects since the last call (`PlayGroup`, an
    /// activator's Open and Close: NVForever `ObjectAnims::requests`): (reference, group
    /// code, sequence name, start flag), and the references a script reset
    /// (`Reset3DState`). From the first call on, the game counts a group as playing until
    /// The port says otherwise (`ObjectAnims::driven`).
    pub fn take_anim_requests(&mut self) -> (Vec<(u32, u16, Option<String>, i32)>, Vec<u32>) {
        let GameLayer::Running(g, ..) = self else { return (Vec::new(), Vec::new()) };
        g.anims.driven = true;
        let reqs = std::mem::take(&mut g.anims.requests).into_iter().map(|r| (r.on.0, r.group, r.name, r.start.flag())).collect();
        let resets = std::mem::take(&mut g.anims.resets).into_iter().map(|r| r.0).collect();
        (reqs, resets)
    }

    /// What object `r` plays now (`None`: nothing, or a group played once has ended).
    pub fn set_anim_playing(&mut self, r: u32, group: Option<u16>) {
        if let GameLayer::Running(g, ..) = self {
            g.anims.set_playing(FormId(r), group);
        }
    }

    /// Object `r`'s model has no sequence `name`: not what it shows when drawn again.
    pub fn anim_not_in_model(&mut self, r: u32, name: &str) {
        if let GameLayer::Running(g, ..) = self {
            g.anims.not_in_model(FormId(r), name);
        }
    }

    /// The last group the game asked of object `r` (code, sequence name), until a reset.
    pub fn anim_asked(&self, r: u32) -> Option<(u16, String)> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.anims.asked(FormId(r)).map(|(c, n)| (c, n.to_string()))
    }

    /// Runs the script of `r`, a thing far off that the player's region shows.
    pub fn run_shown_far(&mut self, r: u32) {
        if let GameLayer::Running(g, ..) = self {
            g.run_shown_far(FormId(r));
        }
    }

    /// Whether the game has door `r` open (GetOpenState); `default` when the game is not
    /// running or does not know it.
    pub fn ref_open(&self, r: u32, default: bool) -> bool {
        let GameLayer::Running(g, ..) = self else { return default };
        g.world.peek(FormId(r)).map_or(default, |s| s.open)
    }

    /// Whether reference `r` is a door.
    pub fn is_door(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        self.base_or_placed(r).and_then(|b| g.data.sig(FormId(b))).as_ref() == Some(b"DOOR")
    }

    /// What `r` is of: a reference nothing has touched yet has no state in the simulation
    /// (`ref_base` knows nothing of it), and is as it was placed.
    fn base_or_placed(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        self.ref_base(r).or_else(|| g.world.placed.get(FormId(r)).map(|p| p.base.0))
    }

    /// Whether the player may use `r`, if it is a door [NVForever nvf-play activate.rs
    /// `describe`; docs/spec-notes/cells-refs.md §2]: one without a name that leads nowhere
    /// and has no prompt of its own is for scripts and other people alone (the Lucky 38's
    /// outer door, opened by Victor's), one marked Inaccessible (header bit 8) shows it.
    pub fn door_use(&self, r: u32) -> DoorUse {
        let GameLayer::Running(g, ..) = self else { return DoorUse::Free };
        if !self.is_door(r) {
            return DoorUse::Free;
        }
        let placed = g.world.placed.get(FormId(r));
        let base = self.base_or_placed(r).and_then(|b| g.world.forms.get(FormId(b)));
        door_use(
            placed.map_or(0, |p| p.flags),
            base.and_then(|b| b.name.as_deref()),
            placed.is_some_and(|p| p.teleport.is_some() || p.prompt.is_some()) || base.is_some_and(|b| b.prompt.is_some()),
        )
    }

    /// An actor opens door `r`, unless it is locked. Whether it was closed.
    pub fn actor_opens(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let r = FormId(r);
        !g.world.peek(r).is_some_and(|s| s.lock.is_some_and(|l| l.locked)) && g.set_ref_open(r, true) == Ok(true)
    }

    /// What the player's body does, for GetAnimAction, IsMoving, IsPlayerActionActive and
    /// what onlookers say of a shot, a throw or a mine (NVForever nvf-play combat.rs
    /// `bridge_player_anim_state`; PlayerCharacter::UpdatePlayerActions @fnv 0x00963bf0,
    /// fallout/ai/playercharacter.cpp).
    pub fn tell_player_body(&mut self, s: fnv_game::anim_state::AnimState) {
        if let GameLayer::Running(g, ..) = self {
            g.set_anim_state(FormId::PLAYER_REF, s);
        }
    }

    /// The actors' alpha set by their scripts (`SetActorAlpha`, below 1 only) when it has
    /// changed since `generation` (NVForever counts the changes): the new count and the
    /// (reference, alpha) pairs.
    pub fn script_alpha(&self, generation: u64) -> Option<(u64, Vec<(u32, f32)>)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let looks = &g.script_looks;
        (looks.generation != generation).then(|| (looks.generation, looks.alpha.iter().map(|(r, &a)| (r.0, a)).collect()))
    }

    /// What the scripts' fades (`Disable 1`, MoveToMarkerWithFade) take out of view now, with
    /// how much of each is still seen, and those they bring back since the last call
    /// (NVForever `ScriptLooks::fading_out`, `fade_moves`, `fades`).
    pub fn script_fades(&mut self) -> (Vec<(u32, f32)>, Vec<u32>) {
        let GameLayer::Running(g, ..) = self else { return Default::default() };
        let left = |until: f64| ((until - g.time) / fnv_game::functions::FADE_OUT_HOLD).clamp(0.0, 1.0) as f32;
        let looks = &g.script_looks;
        let out = looks.fading_out.iter().map(|(r, &u)| (r.0, left(u))).chain(looks.fade_moves.iter().map(|(r, m)| (r.0, left(m.at)))).collect();
        (out, std::mem::take(&mut g.script_looks.fades).into_iter().filter(|f| f.1).map(|f| f.0 .0).collect())
    }

    /// Which of `refs` a Stealth Boy or the like hides: their Chameleon or Invisibility is 1
    /// or more (ChameleonEffect @fnv 0x0080b0c0, InvisibilityEffect::Start @fnv 0x0080e110).
    pub fn cloaked(&mut self, refs: impl Iterator<Item = u32>) -> Vec<u32> {
        use fnv_game::detection::{CHAMELEON, INVISIBILITY};
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        refs.filter(|&r| [CHAMELEON, INVISIBILITY].iter().any(|&v| g.actor_value_now(FormId(r), v) >= 1.0) && !g.is_dead(FormId(r))).collect()
    }

    /// What the face menu the game opened may change: ShowRaceMenu all, ShowBarberMenu
    /// the hair, ShowPlasticSurgeonMenu (the Auto-Doc) the face.
    pub fn race_menu_limit(&self) -> nvv_game::creator::Limit {
        use nvv_game::creator::Limit;
        let GameLayer::Running(g, ..) = self else { return Limit::All };
        match g.race_menu {
            fnv_game::game::RaceMenu::Creator => Limit::All,
            fnv_game::game::RaceMenu::Barber => Limit::Barber,
            fnv_game::game::RaceMenu::Surgeon => Limit::Surgeon,
        }
    }

    /// Whether the game's scripts moved, turned or resized an object in its latest tick
    /// (SetPos, SetAngle, Rotate, SetScale: NVForever's `Game::turned`, kept until the
    /// next tick).
    pub fn objects_placed_by_script(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        !g.turned.is_empty()
    }

    /// Where fast travel to the map marker at `pos` in worldspace `world` puts the player:
    /// the marker's linked reference (`XLKR`, an XMarkerHeading such as
    /// GoodspringsArrivalMarker), its place and heading (radians) [NVForever
    /// fast-travel.md §4: 182 of the 189 named markers have one; without one, the marker].
    pub fn travel_arrival(&self, world: u32, pos: [f32; 3]) -> Option<([f32; 3], f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let placed = &g.world.placed;
        let cell = placed.world_cell_at(fnv_sim::FormId(world), pos)?;
        let near = |p: [f32; 3]| (p[0] - pos[0]).hypot(p[1] - pos[1]);
        let marker = placed.by_cell.get(&cell)?.iter().filter_map(|r| placed.get(*r)).filter(|r| r.map_marker.is_some() && near(r.pos) < 64.0).min_by(|a, b| near(a.pos).total_cmp(&near(b.pos)))?;
        let to = placed.get(marker.linked?)?;
        Some((to.pos, to.rot[2]))
    }

    /// Lends the running game to its thread for one step (`crate::rulesaside`); until
    /// [`Self::take_back`] there is no game here. What stays of it, or the step when none
    /// may run ahead: no game, a menu of the game's open or its answer due.
    pub fn lend(&mut self, aside: &crate::rulesaside::RulesAside, step: crate::rulesaside::Step) -> Result<Lent, crate::rulesaside::Step> {
        match self {
            GameLayer::Running(g, sync, _) if sync.menu_answer.is_none() && g.top_menu().is_none() && !g.paused() => {}
            _ => return Err(step),
        }
        let GameLayer::Running(g, sync, voices) = std::mem::replace(self, GameLayer::Off) else { unreachable!() };
        match aside.lend(g, step) {
            Ok(()) => Ok(Lent(sync, voices)),
            Err((g, step)) => {
                *self = GameLayer::Running(g, sync, voices);
                Err(step)
            }
        }
    }

    /// The game back from its step: the people lent with it, the detection round it
    /// settled, and how long it took (µs).
    pub fn take_back(&mut self, aside: &crate::rulesaside::RulesAside, lent: Lent) -> crate::rulesaside::Back {
        let done = aside.take_back();
        *self = GameLayer::Running(done.game, lent.0, lent.1);
        crate::rulesaside::Back { people: done.people, settled: done.settled, us: done.us, people_us: done.people_us }
    }

    pub fn game_mut(&mut self) -> Option<&mut fnv_game::Game<'static>> {
        match self {
            GameLayer::Running(g, ..) => Some(g),
            _ => None,
        }
    }

    /// The port killed `r` (the player's shot): NVForever's death (its dead flag, OnDeath
    /// blocks, quest stages that wait on it, the dead count).
    pub fn killed(&mut self, r: u32) -> bool {
        match self {
            GameLayer::Running(g, ..) => g.kill(fnv_sim::FormId(r), Some(fnv_sim::FormId::PLAYER_REF)),
            _ => false,
        }
    }

    pub fn ready(&self) -> bool {
        matches!(self, GameLayer::Ready(..))
    }

    /// The game's data once read (the main menu's IMPORT converts an original game's save
    /// over it).
    pub fn state(&self) -> Option<&'static State> {
        STATE.get().copied()
    }

    /// While the main menu is up: the data read is taken in (the game starts) but no game
    /// frame runs.
    pub fn frame_loading_only(&mut self) -> Option<String> {
        match self {
            GameLayer::Loading { .. } => self.frame(false, false, 0.0),
            _ => None,
        }
    }

    /// Why the game layer is off, when it is.
    pub fn off_why(&self) -> Option<String> {
        matches!(self, GameLayer::Off).then(|| OFF_WHY.lock().map(|w| w.clone()).unwrap_or_default())
    }

    pub fn running(&self) -> bool {
        matches!(self, GameLayer::Running(..))
    }

    /// Tells the game layer where the player is: in interior `interior` or outside, at
    /// `feet` facing `yaw` (radians anticlockwise from east). Entering a cell loads it there
    /// (its scripts, its actors' AI). Returns a line when the player changed cell.
    pub fn sync_player(&mut self, interior: Option<u32>, world: u32, feet: glam::Vec3, yaw: f32) -> (Option<String>, Option<Moved>) {
        let GameLayer::Running(g, sync, _) = self else { return (None, None) };
        // A script moved the player since the port last wrote the place (MoveTo, the
        // opening's start): the port follows it (to an interior, or in the Mojave).
        if let Some(p) = g.world.peek(fnv_sim::FormId::PLAYER_REF) {
            let (now, cell) = (p.pos, p.cell.map(|c| c.0));
            let moved = match sync.written {
                Some((w, wc)) => wc != cell || glam::Vec3::from(w).distance_squared(glam::Vec3::from(now)) > 0.01,
                None => sync.follow,
            };
            if moved && cell.is_some() {
                sync.follow = false;
                let world = cell.and_then(|c| g.world.placed.world_of(fnv_sim::FormId(c)));
                // The port goes there when it has the place cooked (`World::enter`).
                let to = match world {
                    None => Some(Moved { interior: cell, world: WASTELAND_NV, feet: glam::Vec3::from(now), rot_z: p.rot[2] }),
                    Some(w) => Some(Moved { interior: None, world: w.0, feet: glam::Vec3::from(now), rot_z: p.rot[2] }),
                };
                sync.written = Some((now, cell));
                if let Some(to) = to {
                    return (Some(format!("Game layer: a script moved the player to {:08X} ({:.0}, {:.0}, {:.0})", cell.unwrap_or(0), now[0], now[1], now[2])), Some(to));
                }
            }
        }
        let pos = [feet.x, feet.y, feet.z];
        let cell = match interior {
            Some(c) => Some(fnv_sim::FormId(c)),
            None => g.world.placed.world_cell_at(fnv_sim::FormId(world), pos),
        };
        let id = cell.map(|c| c.0);
        let entered = id != sync.cell;
        sync.cell = id;
        sync.written = Some((pos, id));
        // Placements turn clockwise from north.
        crate::gamequestevents::player_pose(g, pos, std::f32::consts::FRAC_PI_2 - yaw, cell, entered);
        let line = entered.then(|| format!("Game layer: the player entered cell {:08X}", id.unwrap_or(0)));
        (line, None)
    }

    /// A trip's end: the player stands at `feet` in worldspace `world`, the game counts the
    /// travel, and the companions (all not told to wait) and followers come along [NVForever
    /// travel.rs: `player_entered`, `note_fast_travel`, `bring_teammates`]. How many came.
    pub fn travelled(&mut self, world: u32, feet: glam::Vec3, yaw: f32) -> usize {
        use fnv_sim::FormId;
        let GameLayer::Running(g, sync, _) = self else { return 0 };
        let pos = feet.to_array();
        let cell = g.world.placed.world_cell_at(FormId(world), pos);
        let from = g.world.peek(FormId::PLAYER_REF).map(|p| (p.cell, p.pos));
        let entered = cell.map(|c| c.0) != sync.cell;
        sync.cell = cell.map(|c| c.0);
        sync.written = Some((pos, sync.cell));
        crate::gamequestevents::player_pose(g, pos, std::f32::consts::FRAC_PI_2 - yaw, cell, entered);
        g.note_fast_travel();
        g.bring_teammates(from).len()
    }

    pub fn answer_script_menu(&mut self, menu: u16, button: usize) -> Result<(), String> {
        let Self::Running(g, sync, _) = self else { return Err("game layer is not running".into()) };
        sync.menu_answer = Some(crate::gamequestevents::MenuAnswer::queue(g, menu, button)?);
        Ok(())
    }

    pub fn script_answer_pending(&self) -> bool {
        matches!(self, Self::Running(_, sync, _) if sync.menu_answer.is_some())
    }

    pub fn take_exit_game(&mut self) -> bool {
        self.game_mut().is_some_and(crate::gamequestevents::take_exit_game)
    }

    /// The quests to show: those running, then those completed; each with its name and
    /// the objectives NVForever has shown (in the quest's order).
    pub fn quests(&self) -> Vec<QuestView> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let mut out: Vec<(bool, QuestView)> = Vec::new();
        for (id, st) in &g.quests {
            if !(st.running || st.completed) {
                continue;
            }
            let Some(def) = g.data.quests.get(id) else { continue };
            let Some(name) = def.name.clone().filter(|n| !n.trim().is_empty()) else { continue };
            let order: Vec<i32> = if def.objective_order.is_empty() { def.objectives.keys().copied().collect() } else { def.objective_order.clone() };
            let objectives: Vec<(String, bool)> = order
                .iter()
                .filter_map(|k| {
                    let s = st.objectives.get(k)?;
                    if !s.displayed {
                        return None;
                    }
                    Some((def.objectives.get(k)?.text.clone()?, s.completed))
                })
                .collect();
            // As the game's Pip-Boy: a quest shows once one of its objectives has (most
            // running quests are dialogue and background ones with none).
            if objectives.is_empty() {
                continue;
            }
            out.push((st.completed, QuestView { name, objectives, completed: st.completed }));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.name.cmp(&b.1.name)));
        out.into_iter().map(|(_, q)| q).collect()
    }

    /// Quests running and those of them with an objective shown (for the log).
    pub fn quest_counts(&self) -> (usize, usize) {
        let GameLayer::Running(g, ..) = self else { return (0, 0) };
        let running = g.quests.values().filter(|q| q.running).count();
        (running, self.quests().len())
    }
}

/// The frame's events (`Game::events`, cleared here: nothing else reads them, and they
/// grew for the whole session before) turned into the HUD's notices.
fn notices_from_events(g: &mut fnv_game::Game<'static>, sync: &mut Sync) {
    use nvv_game::questlines::Said;
    use nvv_game::uisounds;
    use fnv_game::trace::EventKind as E;
    use crate::gamewords::{counted_item, said};
    use fnv_sim::FormId;
    let quest_name = |g: &fnv_game::Game<'static>, q: FormId| g.data.quests.get(&q).and_then(|d| d.name.clone()).filter(|n| !n.trim().is_empty());
    let item_name = |g: &fnv_game::Game<'static>, i: FormId| g.world.forms.get(i).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty());
    let events = std::mem::take(&mut g.events);
    // The player's last item notice: added or not, the item, the count so far, its line.
    let mut run: Option<(bool, FormId, i32, usize)> = None;
    for e in &events {
        if let E::Activated { reference, by: FormId::PLAYER_REF, outcome: Some(o) } = &e.kind {
            let sig = g.world.peek(*reference).and_then(|s| g.data.sig(s.base));
            sync.opens.extend(opened(*reference, sig, o));
        }
        // One script line that adds a leveled list N times (Doc Mitchell's `player.additem
        // Ammo9mm75 24`) gives N events of one each: one line with the sum, not N lines.
        if let E::ItemAdded { to: FormId::PLAYER_REF, item, silent: false, .. } = &e.kind {
            sync.item_sounds.push(item.0);
        }
        let item_event = match &e.kind {
            E::ItemAdded { to, item, count, silent: false } if *to == FormId::PLAYER_REF => Some((true, *item, *count)),
            E::ItemRemoved { from, item, count, silent: false } if *from == FormId::PLAYER_REF => Some((false, *item, *count)),
            _ => None,
        };
        if let (Some((added, item, count)), Some((was_added, was_item, total, at))) = (item_event, run.as_mut()) {
            if *was_added == added && *was_item == item && *at + 1 == sync.notices.len() {
                *total += count;
                let what = if added { said(g, "sAddItemtoInventory", "added") } else { said(g, "sRemoveItemfromInventory", "removed") };
                if let Some(n) = item_name(g, item) {
                    sync.notices[*at].0 = counted_item(&n, *total, &what);
                }
                continue;
            }
        }
        let line = match &e.kind {
            // A quest is announced when its first objective shows (as the game's HUD: the
            // new game starts dozens of background quests at once, 67 announced, 2026-11-28).
            E::QuestStarted { .. } => None,
            E::StageSet { quest, stage, entries } => {
                let name = g.data.quests.get(quest).and_then(|q| q.edid.as_deref()).unwrap_or("unknown");
                crate::info!("Quest script: {name} ({quest}) stage {stage}, entries {entries:?}");
                None
            }
            E::StageIgnored { quest, stage, reason: "undefined_stage" } => {
                script_issue(sync, &quest.to_string(), format!("undefined stage {stage}"));
                None
            }
            E::ScriptError { unit, error } => {
                script_issue(sync, unit, format!("VM error: {error}"));
                None
            }
            E::Unhandled { name, opcode, unit } | E::Stub { name, opcode, unit, .. } => {
                script_issue(sync, unit, format!("unsupported {name} ({opcode})"));
                None
            }
            E::Skipped { unit, what } => {
                script_issue(sync, unit, format!("skipped: {what}"));
                None
            }
            E::CallFailed { name, unit, error, .. } => {
                script_issue(sync, unit, format!("{name} failed: {error}"));
                None
            }
            E::QuestCompleted { quest } | E::QuestFailed { quest } => {
                if let Some(name) = quest_name(g, *quest) {
                    let done = matches!(&e.kind, E::QuestCompleted { .. });
                    let label = if done { said(g, "sQuestCompletedText", "Quest completed") } else { said(g, "sQuestFailed", "Quest FAILED") };
                    sync.quest_lines.push(Said::Banner { label, name, sound: uisounds::QUEST_COMPLETE });
                }
                None
            }
            E::ObjectiveDisplayed { quest, index, on: true } => {
                let text = g.data.quests.get(quest).and_then(|d| d.objectives.get(index)).and_then(|o| o.text.clone());
                // Announced already when another of its objectives was shown before (a loaded
                // game's quests: the set starts empty, and VCG02 was "added" again on Continue).
                let shown_before = g.quests.get(quest).is_some_and(|q| q.objectives.iter().any(|(k, o)| k != index && o.displayed));
                if let (true, false, Some(n)) = (sync.announced.insert(quest.0), shown_before, quest_name(g, *quest)) {
                    sync.quest_lines.push(Said::Banner { label: said(g, "sQuestAddedText", "Quest added"), name: n, sound: uisounds::QUEST_NEW });
                }
                if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
                    sync.quest_lines.push(Said::Objective { quest: quest.0, index: *index as i32, text, done: false });
                }
                None
            }
            // [NVForever script_events.rs, `ObjectiveCompleted`.]
            E::ObjectiveCompleted { quest, index, on: true, silent: false } if quest_name(g, *quest).is_some() => {
                let text = g.data.quests.get(quest).and_then(|d| d.objectives.get(index)).and_then(|o| o.text.clone()).filter(|t| !t.trim().is_empty());
                if let Some(text) = text {
                    sync.quest_lines.push(Said::Objective { quest: quest.0, index: *index as i32, text, done: true });
                }
                None
            }
            E::ItemAdded { to, item, count, silent: false } if *to == FormId::PLAYER_REF => item_name(g, *item).map(|n| counted_item(&n, *count, &said(g, "sAddItemtoInventory", "added"))),
            E::ItemRemoved { from, item, count, silent: false } if *from == FormId::PLAYER_REF => item_name(g, *item).map(|n| counted_item(&n, *count, &said(g, "sRemoveItemfromInventory", "removed"))),
            // An ingestible's effects over, its withdrawal back, a new addiction: the item's
            // name in the setting's words (magic/magictarget.cpp, MagicTarget's update and
            // CheckAddiction; the settings' names observed in FalloutNV_lang.esp).
            E::IngestibleWoreOff { item, withdrawal } => item_name(g, *item).map(|n| {
                let words = if *withdrawal { crate::gamewords::word(g, "sChemsWithdrawal", "You are suffering from %s withdrawal.") } else { crate::gamewords::word(g, "sChemsWornOff", "%s has worn off.") };
                words.replacen("%s", &n, 1)
            }),
            E::Addicted { actor, item, .. } if *actor == FormId::PLAYER_REF => item_name(g, *item).map(|n| crate::gamewords::word(g, "sChemsAddicted", "You have become addicted to %s.").replacen("%s", &n, 1)),
            // The player cripples another's limb: its name and the part's
            // (Actor::ConditionModifiedCallback @fnv 0x008b9240, MenuGameSettings::
            // GetDamagedByPlayerBodyPartMessage @fnv 0x006495d0).
            E::LimbCrippled { actor, condition, by: Some(FormId::PLAYER_REF) } if *actor != FormId::PLAYER_REF => {
                let what = if *condition == fnv_game::actor_values::BRAIN_CONDITION {
                    crate::gamewords::word(g, "sFrenziedByPlayerMessage", "frenzied")
                } else {
                    let crippled = crate::gamewords::word(g, "sPartCrippledByPlayerMessage", "crippled");
                    crate::hitrules::limb_name(g, *actor, *condition).map_or(crippled.clone(), |n| format!("{n} {crippled}"))
                };
                Some(crate::gamewords::about(g, *actor, &what))
            }
            // [NVForever nvf-play script_events.rs; docs/spec-notes/unconscious.md §4.]
            E::KnockedOut { actor, cause: "essential" } | E::TalkedToUnconscious { actor } => Some(crate::gamewords::about(g, *actor, &crate::gamewords::word(g, "sNoTalkUnConscious", "is unconscious."))),
            E::NoteShown { text, .. } if !text.trim().is_empty() => Some(text.clone()),
            E::MessageShown { message, text: Some(t), buttons, .. } if buttons.is_empty() && !g.data.messages.get(message).is_some_and(|d| d.message_box) && !t.trim().is_empty() => Some(message_text(g, *message, t)),
            _ => None,
        };
        let pushed = line.is_some();
        if let Some(l) = line {
            let sound = match &e.kind {
                E::IngestibleWoreOff { .. } => uisounds::CHEMS_WORE_OFF,
                E::Addicted { .. } => uisounds::CHEMS_ADDICTED,
                E::LimbCrippled { .. } => uisounds::MESSAGE_GENERAL,
                E::NoteShown { icon: Some(i), .. } if i == crate::gamecombat::GEAR_ICON => uisounds::MESSAGE_GENERAL,
                _ => 0,
            };
            let face = match &e.kind {
                E::Addicted { .. } | E::LimbCrippled { .. } => Face::Glad,
                E::NoteShown { icon: Some(i), .. } => Face::of_icon(i),
                // The message's own Menu Icon (the Vault Boy in pain of the Hardcore needs).
                E::MessageShown { message, .. } => g.data.messages.get(message).and_then(|d| g.data.menu_icons.get(&d.icon?)).map_or(Face::Neutral, |i| Face::of_icon(i)),
                _ => Face::Neutral,
            };
            // Its own Display Time: 10 s for the lessons, 1 to 15 for the others [NVForever
            // corner-messages.md §3, §5; HUDMainMenu::ShowMessage @fnv 0x00775380, afShowSeconds].
            let seconds = match &e.kind {
                E::MessageShown { message, .. } => g.message_seconds(*message).map_or(0.0, |s| s as f32),
                E::NoteShown { seconds, .. } => *seconds,
                _ => 0.0,
            };
            sync.notices.push((l, sound, face, seconds));
        }
        run = item_event.filter(|_| pushed).map(|(added, item, count)| (added, item, count, sync.notices.len() - 1));
    }
    // Experience gained shows on the XP meter (nvv_game::xpmeter), not in the corner.
    crime_notices(g, &mut sync.notices);
    // The challenges' steps and completions [NVForever challenges.md §4: the corner message,
    // "<challenge> <progress>/<threshold>", "Challenge completed: <challenge>"].
    for n in g.take_challenge_notices() {
        use fnv_game::challenges::Notice;
        let title = |c: FormId| g.data.challenge_defs.get(&c).map_or_else(|| g.data.name(c), |d| d.title(g));
        let text = match n {
            Notice::Progress { challenge, progress, threshold } => format!("{} {progress}/{threshold}", title(challenge)),
            Notice::Completed { challenge } => format!("{}: {}", said(g, "sChallengeComplete", "Challenge Completed"), title(challenge)),
        };
        crate::info!("Challenge: {text}");
        sync.notices.push((text, 0, Face::Neutral, 0.0));
    }
    sync.reputation.changes(g, |id, axis, delta| {
        let name = &g.data.reputation_names[&id];
        let said = match (axis, delta > 0.0) {
            ("fame", true) => crate::gamewords::word(g, "sRepPositiveGain", "Fame Gained!"),
            ("fame", false) => crate::gamewords::word(g, "sRepPositiveLoss", "Fame Reduced"),
            (_, true) => crate::gamewords::word(g, "sRepNegativeGain", "Infamy Gained!"),
            (_, false) => crate::gamewords::word(g, "sRepNegativeLoss", "Infamy Reduced"),
        };
        crate::info!("Reputation: {name} {axis} {delta:+}");
        sync.notices.push((format!("{name}: {said}"), 0, Face::Neutral, 0.0));
    });
}

fn script_issue(sync: &mut Sync, unit: &str, detail: String) {
    let issues = sync.script_issues.entry(unit.to_string()).or_default();
    if issues.len() < 8 && !issues.contains(&detail) {
        crate::warn!("Quest/script {unit}: {detail}");
        issues.insert(detail);
    }
}

fn crime_notices(g: &mut fnv_game::Game, notices: &mut Vec<(String, u32, Face, f32)>) {
    use fnv_game::crime::Note;
    use nvv_game::uisounds;
    for note in g.crimes.take_notes() {
        match note {
            Note::Karma { change, now, why } if change != 0.0 => {
                crate::info!("Karma: {change:+} for {why}, now {now}");
                let major = change.abs() >= g.crime_settings().killing_evil.abs();
                let (setting, fallback) = match (change > 0.0, major) {
                    (true, true) => ("skarmamajorgained", "You gained Karma"),
                    (true, false) => ("skarmaminorgained", "You gained Karma"),
                    (false, true) => ("skarmamajorlost", "You lost Karma"),
                    (false, false) => ("skarmaminorlost", "You lost Karma"),
                };
                let text = match g.world.forms.settings.get(setting) {
                    Some(fnv_sim::settings::Setting::Str(text)) if !text.trim().is_empty() => text.as_str(),
                    _ => fallback,
                };
                // PlayerCharacter::RewardKarma @fnv 0x0094fd30: the sKarma…Image settings.
                let face = match (change > 0.0, major) {
                    (true, true) => Face::KarmaSaintly,
                    (true, false) => Face::KarmaGood,
                    (false, true) => Face::KarmaEvil,
                    (false, false) => Face::KarmaBad,
                };
                notices.push((text.to_string(), if change > 0.0 { uisounds::KARMA_UP } else { uisounds::KARMA_DOWN }, face, 0.0));
            }
            Note::Karma { .. } | Note::Infamy { .. } => {}
            Note::Crime { kind, victim, seen_by, hostile } => {
                crate::info!("Crime: {} against {victim:?}, witnesses {seen_by:?}, hostile {hostile:?}", kind.name());
            }
            Note::Warned { actor, level } => {
                let name = crate::gamewords::shown_name(g, actor).unwrap_or_default();
                crate::info!("Crime: {} warned the player about trespassing ({level})", g.data.name(actor));
                notices.push((if name.is_empty() { "{leave this place!}".to_string() } else { format!("{name}: {{leave this place!}}") }, 0, Face::Neutral, 0.0));
            }
            note => crate::info!("Crime: {note:?}"),
        }
    }
}

impl GameLayer {
    /// What was said of the quests since the last call.
    pub fn take_quest_lines(&mut self) -> Vec<nvv_game::questlines::Said> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.quest_lines),
            _ => Vec::new(),
        }
    }

    /// The notices gathered since the last call.
    pub fn take_notices(&mut self) -> Vec<(String, u32, Face, f32)> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.notices),
            _ => Vec::new(),
        }
    }

    /// A kill of `victim` by `by` with `weapon` (an `energy` one): with Meltdown the body
    /// gives off the default objects' Meltdown Explosion as the killer's blast with the same
    /// weapon, once [NVForever nvf-play combat.rs `meltdown`; perk-entry-points.md §9].
    pub(crate) fn meltdown(&mut self, by: u32, weapon: u32, victim: u32, energy: bool) {
        let GameLayer::Running(g, sync, _) = self else { return };
        let by_id = FormId(by);
        if !energy || (by_id != FormId::PLAYER_REF && !g.is_teammate(by_id)) || g.entry_point(by_id, fnv_game::perks::HAS_MELTDOWN, 0.0).0 == 0.0 {
            return;
        }
        let Some(explosion) = g.data.default_object(fnv_game::data::DefaultObject::MeltdownExplosion) else { return };
        let Some(at) = g.world.peek(FormId(victim)).map(|s| [s.pos[0], s.pos[1], s.pos[2] + 60.0]) else { return };
        if sync.melted.insert(victim) {
            crate::info!("Meltdown: {} gives off {}", g.data.name(FormId(victim)), g.data.name(explosion));
            sync.meltdowns.push((explosion.0, at, by, weapon));
        }
    }

    pub fn take_item_sounds(&mut self) -> Vec<u32> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.item_sounds),
            _ => Vec::new(),
        }
    }

    pub fn take_meltdowns(&mut self) -> Vec<(u32, [f32; 3], u32, u32)> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.meltdowns),
            _ => Vec::new(),
        }
    }

    /// Living Anatomy's figures of `r`: its health and damage threshold, with the perk
    /// [NVForever nvf-play hud_target.rs `anatomy_line`].
    pub fn anatomy(&mut self, r: u32) -> Option<(f32, f32)> {
        let cd = crate::gamecombat::data()?;
        let GameLayer::Running(g, ..) = self else { return None };
        if !g.player_has_entry(fnv_game::perks::SEE_ENEMY_HEALTH) {
            return None;
        }
        let (dt, _) = crate::hitrules::target_armor(g, &cd.forms, FormId(r));
        Some((g.health_now_and_full(FormId(r)).0 as f32, dt))
    }

    /// What the player's activations opened since the last call.
    pub fn take_opens(&mut self) -> Vec<Open> {
        let GameLayer::Running(g, sync, _) = self else { return Vec::new() };
        // The co-op story gate's list: this game has no gate.
        g.script_talks.clear();
        std::mem::take(&mut sync.opens)
    }

    /// Whether `r`'s script takes the player's activation (an OnActivate block): the default
    /// action then happens only when the block asks for it [`fnv_game::Game::activate`;
    /// TESObjectREFR::Activate @fnv 0x00573170, for every kind of reference].
    pub fn script_takes(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.ref_script(FormId(r)).and_then(|s| g.data.script(s)).is_some_and(|u| u.has_block(fnv_game::game::event::ON_ACTIVATE))
    }

    pub fn take_achievement_notices(&mut self) -> Vec<crate::gameachievements::UnlockNotice> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.achievement_notices),
            _ => Vec::new(),
        }
    }

    /// The perks and traits the player has, with their ranks, in the order taken (the
    /// traits picked at Doc Mitchell's among them: `nvv_game::pipboy::perk_rows`).
    pub fn perks(&self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let p = &g.player;
        // The order taken, then any the order does not hold (a script's AddPerk, an old save).
        let ids = p.perk_order.iter().filter(|id| p.perks.contains_key(id)).chain(p.perks.keys().filter(|id| !p.perk_order.contains(id)));
        let mut seen = std::collections::BTreeSet::new();
        let entries: Vec<nvv_game::pipboy::PerkEntry> = ids
            .filter(|id| seen.insert(**id))
            .filter_map(|id| {
                let d = g.perk_def(*id)?;
                Some(nvv_game::pipboy::PerkEntry { name: d.name.clone(), rank: p.perks.get(id).copied().unwrap_or(1), ranks: d.ranks, hidden: d.hidden })
            })
            .collect();
        nvv_game::pipboy::perk_rows(&entries)
    }

    /// The notes the player has (holotapes and paper): name and text.
    pub fn notes(&self) -> Vec<(String, String)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.player
            .notes
            .iter()
            .filter_map(|id| {
                let d = g.data.notes.get(id)?;
                Some((d.name.clone().unwrap_or_else(|| g.data.name(*id)), d.text.clone().map(|t| g.expand_codes(&t)).unwrap_or_default()))
            })
            .collect()
    }
}

/// The game's `text` as the port shows it: its control codes as the Vita's controls
/// (`nvv_game::control_text`), then the rest (`&PCName;`...) by the game. In this order: a
/// translated copy has the controls' names as settings, which the game would write in
/// their place ("Прыжок" for the key that jumps).
pub fn shown_text(g: &fnv_game::Game, text: &str) -> String {
    let word = |key: &str| Some(crate::gamewords::word(g, key, "")).filter(|w| !w.is_empty());
    g.expand_codes(&nvv_game::control_text::vita_controls(&nvv_game::menus::without_marks(text), &word))
}

/// A message's text as shown: from its record when that has control codes (the event's
/// has the game's words for them already), unless numbers were written into it.
fn message_text(g: &fnv_game::Game, message: FormId, event: &str) -> String {
    match g.data.messages.get(&message).and_then(|d| d.text.as_deref()) {
        Some(t) if t.contains("&s") && !t.contains('%') => shown_text(g, t),
        _ => shown_text(g, event),
    }
}

type Markers = std::collections::HashMap<u32, Vec<(glam::Vec2, FormId)>>;

/// The placed map markers by world, made by the thread that reads game.snap: walking every
/// reference took part of Continue's time on the main thread (device log 2026-12-22).
static MARKERS: std::sync::OnceLock<Markers> = std::sync::OnceLock::new();

fn map_markers(state: &State) -> Markers {
    let mut markers = Markers::new();
    for placed in state.1.refs.values().filter(|placed| placed.map_marker.is_some()) {
        if let Some(world) = placed.cell.and_then(|cell| state.1.world_of(cell)) {
            markers.entry(world.0).or_default().push((glam::Vec2::new(placed.pos[0], placed.pos[1]), placed.id));
        }
    }
    markers
}

/// The game's settings here. Packages are chosen every 20 s for the actors around the
/// player, the original's `fPackageEvalTimer` (HighProcess::CanProcessActor @fnv 0x008da670,
/// highprocess.cpp); NVForever's AI carries them out, `crate::gameai`. At 10 s Doc Mitchell
/// got up from his chair a line before the script's own EvaluatePackage.
fn cfg() -> fnv_game::GameConfig {
    fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(20.0), quest_scripts_per_frame: Some(16), ..Default::default() }
}

/// The award profile, read while the menu is up; the first game begun takes it.
static ACHIEVEMENTS: std::sync::Mutex<Option<crate::gameachievements::Achievements>> = std::sync::Mutex::new(None);

/// A saved game made again, and what its steps took.
type Restored = Result<(Box<fnv_game::Game<'static>>, String), String>;
struct Ahead {
    path: std::path::PathBuf,
    checksum: Option<u32>,
    rx: Receiver<Restored>,
}
/// The slot's game being made on a thread. Another slot asked for replaces it.
static AHEAD: std::sync::Mutex<Option<Ahead>> = std::sync::Mutex::new(None);
/// Counts the threads started: one no longer wanted stops waiting for the game's data.
static AHEAD_TURN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Starts making slot `s`'s game while the world is put back: reading and decoding it, then
/// the world and the game as saved. On the main thread that held one frame 3.5-4.3 s of
/// Continue on the Vita (2026-12-22). [`GameLayer::begin`] takes it.
pub fn read_ahead(s: &nvv_game::saves::Slot) {
    if let Err(e) = start_ahead(s.game_file(), s.game_checksum(), &s.meta.plugins) {
        crate::warn!("Game layer: the save's thread did not start ({e})");
    }
}

fn start_ahead(path: std::path::PathBuf, checksum: Option<u32>, plugins: &[String]) -> std::io::Result<()> {
    use std::sync::atomic::Ordering::Relaxed;
    let (tx, rx) = channel();
    let file = path.clone();
    let turn = AHEAD_TURN.fetch_add(1, Relaxed) + 1;
    let mut ahead = AHEAD.lock().unwrap_or_else(|p| p.into_inner());
    *ahead = None;
    // A smaller stack when 2 MiB are not to be had (seen on the Vita after a restart: the
    // save's thread did not start, "Cannot allocate physical memory from
    // [ScePhyMemPartGame]"); the game's snapshot is decoded on 1 MiB.
    let mut started = Err(std::io::Error::other("not tried"));
    for stack in [2, 1] {
        let (tx, file, plugins) = (tx.clone(), file.clone(), plugins.to_vec());
        started = std::thread::Builder::new().name("nv_saveread".into()).stack_size(stack * 1024 * 1024).spawn(move || {
            if let Some(made) = make_saved(&file, checksum, &plugins, || AHEAD_TURN.load(Relaxed) == turn) {
                let _ = tx.send(made);
            }
        });
        if started.is_ok() {
            break;
        }
    }
    started?;
    *ahead = Some(Ahead { path, checksum, rx });
    Ok(())
}

/// The game of this slot once made; None while its thread works (started here when it is
/// not the slot read ahead).
fn poll_ahead(path: std::path::PathBuf, checksum: Option<u32>, plugins: &[String]) -> Option<Restored> {
    use std::sync::mpsc::TryRecvError;
    let mut ahead = AHEAD.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(a) = ahead.as_ref().filter(|a| a.path == path && a.checksum == checksum) {
        let r = match a.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the save's thread stopped".into()),
        };
        *ahead = None;
        return Some(r);
    }
    drop(ahead);
    match start_ahead(path.clone(), checksum, plugins) {
        Ok(()) => None,
        // No thread to be had: made here, with a pause, rather than the load refused.
        Err(e) => {
            crate::warn!("Game layer: no thread for the save ({e}), made on this one");
            make_saved(&path, checksum, plugins, || false)
        }
    }
}

/// The game saved at `file`: read, decoded, its world and the game on it. None when the
/// game's data is not in and `wanted` says to stop waiting.
fn make_saved(file: &std::path::Path, checksum: Option<u32>, plugins: &[String], wanted: impl Fn() -> bool) -> Option<Restored> {
    let t = crate::now_us();
    let snap = match read_game_snapshot(file, checksum) {
        Ok(snap) => snap,
        Err(e) => return Some(Err(e)),
    };
    let t_read = crate::now_us();
    // Continue can be pressed before the game's data is in.
    let state = loop {
        if let Some(state) = STATE.get() {
            break *state;
        }
        if !wanted() {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let t_state = crate::now_us();
    let fitted = FITTED.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let snap = match fit_game(snap, (file, checksum), plugins, fitted.as_deref(), &state.2.load_order) {
        Ok(snap) => snap,
        Err(e) => return Some(Err(e)),
    };
    // The world as saved (its references, inventories, globals, the player's place),
    // then the game on it: a fresh world lost all of that on every Continue (the
    // clock back at 12:00, the inventory as new; found 2026-11-29 by the save probe).
    let made = fnv_sim::World::restore(&state.0, &state.1, &snap.sim).and_then(|w| {
        let t_world = crate::now_us();
        let mut g = fnv_game::Game::restore(&state.2, w, cfg(), &snap)?;
        g.list_faction_people();
        g.prepare_lines();
        let ms = |a: u64, b: u64| (b - a) as f32 / 1000.0;
        Ok((Box::new(g), format!("save read {:.0} ms, waited for the data {:.0}, world {:.0}, game {:.0}", ms(t, t_read), ms(t_read, t_state), ms(t_state, t_world), ms(t_world, crate::now_us()))))
    });
    Some(made.map_err(|e| format!("saved game did not restore ({e})")))
}

/// The load order the last save's world half was fitted to ([`fit_save`]); None: not known then.
static FITTED: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

/// The plugins played, in load order: the game's data's, or before that is read the cook's list
/// of them. None when neither says (a cook of before).
fn plugins_now() -> Option<Vec<String>> {
    if let Some(state) = STATE.get() {
        return Some(state.2.load_order.clone());
    }
    let (cooked, list) = (std::path::Path::new(crate::config::cooked_dir()), nvv_cooked::files::PLUGINS_FILE);
    // The plain game's list says nothing of the mods.
    if nvv_cooked::files::stamp() != 0 && !nvv_cooked::files::layer_has(&cooked.join(list)) {
        return None;
    }
    let names: Vec<String> = nvv_cooked::small::text(cooked, "", list)?.trim_start_matches('\u{feff}').lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    (!names.is_empty()).then_some(names)
}

/// Fits the world half `sv` of a save made with `plugins` to the ones played, or says to the
/// player why it cannot be loaded. NVForever's half is fitted when it is made ([`fit_game`]).
pub fn fit_save(plugins: &[String], sv: &mut nvv_game::save::SaveGame) -> Result<(), String> {
    use nvv_game::save::Fit;
    let now = if plugins.is_empty() { None } else { plugins_now() };
    if let Some(now) = &now {
        match nvv_game::save::fit(plugins, now) {
            Fit::AsIs => {}
            Fit::Missing(m) => return Err(nvv_game::save::missing_text(&m)),
            Fit::Moved(r) => {
                if !sv.remap(&r) {
                    return Err("This save does not fit the plugins it lists".into());
                }
                crate::info!("Load: the save's {} plugins are in another order now, its forms moved", plugins.len());
            }
        }
    }
    *FITTED.lock().unwrap_or_else(|p| p.into_inner()) = now;
    Ok(())
}

/// The game of a save made with `plugins`, fitted to the order `now` of the data read. The world
/// half was fitted to `fitted`: the two must agree, or neither is loaded.
fn fit_game(snap: fnv_game::game::GameSnapshot, (path, checksum): (&std::path::Path, Option<u32>), plugins: &[String], fitted: Option<&[String]>, now: &[String]) -> Result<fnv_game::game::GameSnapshot, String> {
    use nvv_game::save::Fit;
    if plugins.is_empty() {
        return Ok(snap);
    }
    let fit = nvv_game::save::fit(plugins, now);
    if fitted.is_some_and(|f| nvv_game::save::fit(plugins, f) != fit) {
        return Err(format!("{} does not list the plugins of the game's data", nvv_cooked::files::PLUGINS_FILE));
    }
    let r = match fit {
        Fit::AsIs => return Ok(snap),
        Fit::Missing(m) => return Err(nvv_game::save::missing_text(&m)),
        Fit::Moved(_) if fitted.is_none() => return Err(format!("the save's plugins are in another order now, and {} is missing", nvv_cooked::files::PLUGINS_FILE)),
        Fit::Moved(r) => r,
    };
    drop(snap);
    let bytes = nvv_game::saves::read_game_bytes(path, checksum)?;
    let mut v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| format!("cannot decode {} ({e})", path.display()))?;
    drop(bytes);
    nvv_game::save::remap_game(&mut v, &r, &fnv_game::game::SAVE_PAIR_FIELDS)?;
    let mut snap: fnv_game::game::GameSnapshot = serde_json::from_value(v).map_err(|e| format!("cannot decode {} ({e})", path.display()))?;
    let dropped = snap.drop_gone(|id| nvv_game::save::is_gone(id.0));
    if dropped > 0 {
        crate::warn!("Load: {dropped} things of the save were of no plugin it lists, left out");
    }
    Ok(snap)
}

fn read_game_snapshot(path: &std::path::Path, checksum: Option<u32>) -> Result<fnv_game::game::GameSnapshot, String> {
    let bytes = nvv_game::saves::read_game_bytes(path, checksum)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("cannot decode {} ({e})", path.display()))
}

#[cfg(test)]
#[test]
fn broken_game_snapshots_are_load_errors() {
    let dir = std::env::temp_dir().join(format!("nvv_broken_game_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("nvf.json");
    assert!(read_game_snapshot(&path, None).is_err());
    std::fs::write(&path, b"{}").unwrap();
    assert!(read_game_snapshot(&path, None).is_err());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[cfg(test)]
#[test]
fn a_slot_read_ahead_is_the_slot_begun() {
    let dir = std::env::temp_dir().join(format!("nvv_ahead_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let slot = |name: &str| dir.join(name).join("nvf.json");
    for name in ["save0001", "save0002"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(slot(name), b"{}").unwrap();
    }
    let wait = |name: &str| loop {
        if let Some(r) = poll_ahead(slot(name), None, &[]) {
            break r.err().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    start_ahead(slot("save0001"), None, &[]).unwrap();
    // Another slot never gets it, and the error names the file asked for.
    assert!(wait("save0002").contains("save0002"));
    start_ahead(slot("save0001"), None, &[]).unwrap();
    assert!(wait("save0001").contains("save0001"));
    // Taken once: a load of the same slot later reads it again.
    assert!(AHEAD.lock().unwrap().is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

impl GameLayer {
    /// The game's word for `key`, else `english`.
    pub fn word_of(&self, key: &str, english: &str) -> String {
        match self {
            GameLayer::Running(g, ..) => crate::gamewords::said(g, key, english),
            _ => english.to_string(),
        }
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    #[test]
    fn the_players_activations_open_what_the_rules_report() {
        let r = FormId(0x0012_910E);
        let j = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(opened(r, Some(*b"TERM"), &j(r#"{"result":"activated"}"#)), Some(Open::Terminal(r.0)));
        assert_eq!(opened(r, Some(*b"ACTI"), &j(r#"{"result":"activated"}"#)), None);
        assert_eq!(opened(r, None, &j(r#"{"result":"locked","level":50}"#)), Some(Open::Lock(r.0)));
        // As the rules write them.
        let talk = serde_json::to_value(fnv_sim::world::Outcome::Talk { actor: r }).unwrap();
        assert_eq!(opened(r, Some(*b"TACT"), &talk), Some(Open::Talk(r.0)));
        let body = serde_json::to_value(fnv_sim::world::Outcome::OpenedContainer { container: r }).unwrap();
        assert_eq!(opened(FormId(1), None, &body), Some(Open::Container(r.0)));
    }
}

/// What a door is to the player ([`GameLayer::door_use`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoorUse {
    Free,
    /// Shown as such; CROSS does nothing.
    Inaccessible,
    /// Passed by.
    None,
}

/// `offered`: it leads somewhere or has an Activation Prompt.
fn door_use(flags: u32, name: Option<&str>, offered: bool) -> DoorUse {
    if flags & fnv_sim::refs::INACCESSIBLE != 0 {
        DoorUse::Inaccessible
    } else if !offered && name.is_none_or(|n| n.trim().is_empty()) {
        DoorUse::None
    } else {
        DoorUse::Free
    }
}

#[cfg(test)]
mod door_use_tests {
    use super::{door_use, DoorUse};

    #[test]
    fn a_nameless_door_is_not_the_players_unless_it_leads_somewhere_or_has_a_prompt() {
        assert_eq!(door_use(0, None, false), DoorUse::None);
        assert_eq!(door_use(0, Some(" "), false), DoorUse::None);
        assert_eq!(door_use(0, None, true), DoorUse::Free);
        assert_eq!(door_use(0, Some("Door"), false), DoorUse::Free);
        assert_eq!(door_use(0x100, Some("Door"), true), DoorUse::Inaccessible);
    }
}
