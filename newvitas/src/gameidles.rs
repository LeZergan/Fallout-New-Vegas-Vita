//! Idle animations on the actors: what NVForever's game asks them to play (a script's
//! `PlayIdle`, a package's begin / end / change idle, a dialogue response's speaker or
//! listener idle: Doc Mitchell's `VCG01DocWhoaThere` and `VCG01DocGiveMirror`), and the
//! talking gestures the idle tree gives the one the player talks with (NVForever
//! `Game::talk_gesture`, docs/spec-notes/idles.md §12). The rules say which idle and why
//! (`Game::idle_requests`); this plays it: its cooked clip (`actors/idles.txt`, made by
//! `nvv-actors --idles`), its loops and its fades, laid over the actor's clip by the
//! renderer (`ActorSet::idle_layer`), and tells the rules what plays
//! (`Game::set_idle_playing`, for `IsIdlePlaying` and `IsLastIdlePlayed`).
//!
//! Playing one idle follows NVForever's `fnv_actor::idle_play` (idles.md §3): loop 255 / 255
//! loops until it is left, 0 / 0 plays once, any other pair a number of passes between
//! them [hypotheses there]; the stretch that repeats is the clip's `StartLoop` to `EndLoop`;
//! the fades are its `Blend` keys. Asked again while it still shows, an idle is not started
//! over (the mirror handed over once).

use fnv_game::idles::{FidgetKind, IdlePicker, IdleSource};
use fnv_sim::FormId;
use nvv_game::idleplay::{normalize, IdleClips, Run};
use std::collections::{HashMap, HashSet};

/// What the actors play and the conversation parts the gestures follow.
/// Hit reactions: torso, head, left and right arm, left and right leg, the first of each
/// list that a skeleton's folder has [NVForever engine/nvforever/src/locomotion.rs
/// `FLINCHES`, from the `_male` and creature `idleanims` names].
const FLINCHES: [&[&str]; 6] = [
    &["idleanims\\mt_hittorso.kf", "idleanims\\specialidle_hittorso.kf", "idleanims\\mtspecialidle_hittorso.kf", "idleanims\\hitreaction_torso.kf"],
    &["idleanims\\mt_hithead.kf", "idleanims\\specialidle_hithead.kf", "idleanims\\mtspecialidle_hithead.kf", "idleanims\\hitreaction_head.kf"],
    &[
        "idleanims\\mt_hitarmleft.kf",
        "idleanims\\specialidle_hitarmleft.kf",
        "idleanims\\specialidle_hitleftarm.kf",
        "idleanims\\mtspecialidle_hitarmleft.kf",
        "idleanims\\mtspecialidle_hitleftarm.kf",
        "idleanims\\hitreaction_leftarm.kf",
        "idleanims\\specialidle_hitarms.kf",
        "idleanims\\mtspecialidle_hitleft.kf",
    ],
    &[
        "idleanims\\mt_hitarmright.kf",
        "idleanims\\specialidle_hitarmright.kf",
        "idleanims\\specialidle_hitrightarm.kf",
        "idleanims\\mtspecialidle_hitarmright.kf",
        "idleanims\\mtspecialidle_hitrightarm.kf",
        "idleanims\\hitreaction_rightarm.kf",
        "idleanims\\specialidle_hitarms.kf",
        "idleanims\\mtspecialidle_hitright.kf",
    ],
    &[
        "idleanims\\mt_hitlegleft.kf",
        "idleanims\\specialidle_hitlegleft.kf",
        "idleanims\\specialidle_hitleftleg.kf",
        "idleanims\\mtspecialidle_hitlegleft.kf",
        "idleanims\\mtspecialidle_hitleftleg.kf",
        "idleanims\\hitreaction_leftleg.kf",
        "idleanims\\specialidle_hitlegs.kf",
        "idleanims\\mtspecialidle_hitleft.kf",
    ],
    &[
        "idleanims\\mt_hitlegright.kf",
        "idleanims\\specialidle_hitlegright.kf",
        "idleanims\\specialidle_hitrightleg.kf",
        "idleanims\\mtspecialidle_hitlegright.kf",
        "idleanims\\mtspecialidle_hitrightleg.kf",
        "idleanims\\hitreaction_rightleg.kf",
        "idleanims\\specialidle_hitlegs.kf",
        "idleanims\\mtspecialidle_hitright.kf",
    ],
];

pub struct IdleDriver {
    clips: IdleClips,
    /// What each actor plays, and why.
    runs: HashMap<usize, (Run, IdleSource)>,
    /// The actor's part in a conversation when last looked at: (talking, line, response).
    parts: HashMap<FormId, (bool, Option<FormId>, usize)>,
    /// When the tree is next asked for a gesture of an actor it gave none.
    retry: HashMap<FormId, f64>,
    /// Until when an idle is held back for an actor (its replay delay).
    held_until: HashMap<(FormId, FormId), f64>,
    clock: f64,
    seed: u32,
    told_missing: HashSet<String>,
    pub asked: usize,
    pub started: usize,
    pub gestures: usize,
    /// Background life (NVForever engine idles.md notes): each standing actor's package
    /// idle collection being played (its package, the picker, the next idle and its wait,
    /// the seconds before it is tried again), and when each is next looked at for a fidget.
    collections: HashMap<FormId, (FormId, IdlePicker, Option<(FormId, f32)>, f32)>,
    fidget_check: HashMap<FormId, f32>,
    /// When each creature near is next asked for its standing look (`Game::standing_idle`).
    look_check: HashMap<FormId, f32>,
    /// The actors near the camera that may idle (refreshed every [`LIFE_EVERY`]).
    life_near: Vec<usize>,
    life_in: f32,
    /// How many standing looks and idles are looked for in this frame ([`share`]).
    pub share: (usize, u32),
    /// Whether a package's idles are the crucified's.
    cross_package: HashMap<FormId, bool>,
    pub fidgets: usize,
    pub collection_idles: usize,
    /// The crucifixes (furniture whose Editor ID names one) and the hanging loop played on
    /// them (`DynamicIdle_NVCrucifiedIdle`), read once.
    cross: Option<(HashSet<FormId>, Option<FormId>)>,
    /// The clip of that loop: the pose of whoever is seated on a crucifix.
    pub hanging: Option<String>,
    /// The crucifix bases being found on a worker ([`crosses`]).
    cross_ahead: Option<std::sync::Arc<std::sync::Mutex<Option<(HashSet<FormId>, Option<FormId>)>>>>,
    /// The idle the player's own activation plays (`activation`).
    player_run: Option<Run>,
    /// When the actors near are next looked at for a stimpak, and until when one whose clip
    /// would not play is left out.
    stim_in: f32,
    no_stim: HashMap<FormId, f64>,
    /// Idles the rules asked of the player, for the player's body (`play_player`).
    pub player_asked: Vec<FormId>,
}

/// Seconds between two looks at the idle tree for a standing actor's fidget [NVForever
/// engine `FIDGET_CHECK_SECONDS`].
const FIDGET_CHECK_SECONDS: f32 = 2.0;
/// A collection none of whose idles fits is tried again after this [NVForever engine].
const RETRY_SECONDS: f32 = 5.0;
/// Actors farther than this from the camera play no background idles [design: they are
/// hardly seen, and the Vita's time is short].
const LIFE_DISTANCE: f32 = 2500.0;
/// A package's own idles (the crucified on their crosses in Nipton, a pose held for the
/// package's length) play out to this: seen from afar, an actor dropping out of them stood
/// on the ground and went back up as the player came near (device test 2026-12-01)
/// [design].
const PACKAGE_IDLE_DISTANCE: f32 = 7000.0;
const LIFE_EVERY: f32 = 1.0;
/// Standing looks picked in one frame, at most; the others' turns come in the next ones. A
/// vault of Securitrons, all come into sight at once, was asked whole every 2 s: 22 ms of that
/// frame on the Vita (2026-12-25).
const STANDING_LOOKS: usize = 2;
/// Those who look for something to do in one frame: each asks the idle tree, and several at once
/// took 10 ms on the Strip (the Vita, 2026-12-28). The others look in the next frames.
const PICKS: u32 = 1;
/// Of full frames one in so many looks: 3 to 6 ms each on the Strip, where those frames came late.
const FULL_TURN: u32 = 6;

/// Whether frame `beat` is the idles' where the frames are full.
pub fn beat(beat: u32) -> bool {
    beat % FULL_TURN == 0
}

/// What is looked for in frame `at`, [`IdleDriver::share`]: where they are full (`World::full`) the looks and the idles in turn.
pub fn share(full: bool, at: u32) -> (usize, u32) {
    match (full, beat(at), at / FULL_TURN % 2) {
        (false, ..) => (STANDING_LOOKS, PICKS),
        (true, false, _) => (0, 0),
        (true, true, 0) => (STANDING_LOOKS, 0),
        (true, true, _) => (0, PICKS),
    }
}
/// Seconds between two looks at who needs a stimpak, and before one whose idle was broken
/// off tries again [design].
const STIMPAK_EVERY: f32 = 0.25;
const STIMPAK_RETRY: f64 = 3.0;

/// The first fidget look: a period after the actor stood still, spread over its second half
/// by the reference for the weapon-away fidgets [NVForever engine `first_check`].
fn first_check(actor: u32, kind: FidgetKind) -> f32 {
    if kind != FidgetKind::WeaponAway {
        return FIDGET_CHECK_SECONDS;
    }
    let spread = (actor.wrapping_mul(0x9E37_79B1) >> 22) as f32 / 1024.0;
    FIDGET_CHECK_SECONDS * (0.5 + 0.5 * spread)
}

impl IdleDriver {
    pub fn new(clips: IdleClips) -> IdleDriver {
        IdleDriver {
            clips,
            runs: HashMap::new(),
            parts: HashMap::new(),
            retry: HashMap::new(),
            held_until: HashMap::new(),
            clock: 0.0,
            seed: 0x9E37_79B9,
            told_missing: HashSet::new(),
            asked: 0,
            started: 0,
            gestures: 0,
            collections: HashMap::new(),
            fidget_check: HashMap::new(),
            look_check: HashMap::new(),
            life_near: Vec::new(),
            life_in: 0.0,
            share: (STANDING_LOOKS, PICKS),
            cross_package: HashMap::new(),
            fidgets: 0,
            collection_idles: 0,
            cross: None,
            hanging: None,
            cross_ahead: None,
            player_run: None,
            stim_in: 0.0,
            no_stim: HashMap::new(),
            player_asked: Vec::new(),
        }
    }

    /// A hit reaction for skeleton `skeleton`: the first clip of `FLINCHES[part]` (else the
    /// torso's) its folder has, and its length.
    pub fn flinch_clip(&self, skeleton: &str, part: usize) -> Option<(String, f32)> {
        let folder = self.clips.folder(skeleton)?;
        let find = |k: usize| {
            FLINCHES[k].iter().find_map(|name| {
                let c = self.clips.by_path.get(&format!("meshes\\{folder}\\{name}"))?;
                (c.len > 0.1).then(|| (c.clip.clone(), c.len))
            })
        };
        find(part.min(5)).or_else(|| find(0))
    }

    /// The loop people play at furniture marker `marker` where the cooked seats name none: the
    /// tied-up seat's (18) and the wall's (19) [the IDLE tree's `GetFurnitureMarkerID` groups,
    /// NVForever furniture.md §2: 18 restrained sitting, 19 leaning on a wall]. Without it they
    /// sat on a chair that was not there (221 leaned so in a day's logs, 2026-12-27).
    pub fn seat_loop(&self, marker: u8) -> Option<String> {
        let name = match marker {
            18 => "dynamicidle_restrainedsit.kf",
            19 => "dynamicidle_walllean.kf",
            _ => return None,
        };
        self.clips.by_path.get(&format!("meshes\\characters\\_male\\idleanims\\{name}")).map(|c| c.clip.clone())
    }

    /// The idle tree's folder of a cooked skeleton (`characters\\_male`).
    pub fn folder_of(&self, skeleton: &str) -> Option<&str> {
        self.clips.folder(skeleton)
    }

    fn random(&mut self) -> u32 {
        // xorshift: the loop counts only (the game's own numbers are left alone).
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        x
    }

    /// One frame: the idles asked for since the last, the gestures of the conversations
    /// under way, the loops and fades; what plays goes to the renderer. Log lines back.
    pub fn frame(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, index: &HashMap<u32, usize>, place: nvv_cooked::interiors::Place, eye: glam::Vec3, dt: f32) -> Vec<String> {
        let mut log = Vec::new();
        self.clock += dt as f64;
        self.stimpaks_wanted(g, actors, dt, &mut log);
        // Asked by the rules (scripts, packages, dialogue lines). The player's own (the
        // opening) are played by the first-person rig.
        for req in std::mem::take(&mut g.idle_requests) {
            self.asked += 1;
            if req.actor == FormId::PLAYER_REF {
                // The opening's are the first-person rig's; others (the Cannibal's meal) play
                // on the player's body, when it is drawn and the clip is for its skeleton.
                self.player_asked.push(req.idle);
                continue;
            }
            let Some(&i) = index.get(&req.actor.0) else { continue };
            if let Some(l) = self.start(g, actors, i, req.actor, req.idle, req.source) {
                log.push(l);
            }
        }
        // Talking gestures: the one the player talks with, and both sides of conversations
        // between actors; picked when a part starts and whenever its gesture ends.
        let parts = g.talk_parts();
        let now: HashSet<FormId> = parts.iter().map(|p| p.actor).collect();
        for p in &parts {
            let Some(&i) = index.get(&p.actor.0) else { continue };
            let key = (p.talking, p.info, p.response);
            let changed = self.parts.get(&p.actor) != Some(&key);
            if changed {
                self.parts.insert(p.actor, key);
                self.retry.remove(&p.actor);
            }
            if !line_may_start_gesture(self.runs.get(&i).filter(|(_, why)| *why != IdleSource::Standing).map(|(r, _)| r)) {
                continue;
            }
            if self.retry.get(&p.actor).is_some_and(|&t| t > self.clock) {
                continue;
            }
            if actors.states.get(i).is_some_and(|s| s.dead || matches!(s.clip, nvv_render::actors::Clip::Walk | nvv_render::actors::Clip::Run)) {
                continue;
            }
            let Some(folder) = actors.placed.get(i).and_then(|pl| self.clips.folder(&pl.skeleton)).map(str::to_string) else { continue };
            let (clock, held) = (self.clock, &self.held_until);
            let actor = p.actor;
            let pick = g.talk_gesture(p.actor, p.partner, &folder, &|id| held.get(&(actor, id)).is_some_and(|&u| clock < u));
            match pick {
                Some((idle, _)) => {
                    self.gestures += 1;
                    if let Some(l) = self.start(g, actors, i, p.actor, idle, IdleSource::Gesture) {
                        log.push(format!("talk gesture: {} {} -> {l}", p.actor, if p.talking { "talks" } else { "listens" }));
                    }
                }
                None => {
                    self.retry.insert(p.actor, self.clock + 1.0);
                }
            }
        }
        // A script's PickIdle: the tree's pick for the actor (`Game::pick_idle`).
        for actor in std::mem::take(&mut g.idle_picks) {
            let Some(&i) = index.get(&actor.0) else { continue };
            let Some(folder) = actors.placed.get(i).and_then(|pl| self.clips.folder(&pl.skeleton)).map(str::to_string) else { continue };
            let (clock, held) = (self.clock, &self.held_until);
            if let Some(idle) = g.pick_idle(actor, &folder, &|id| held.get(&(actor, id)).is_some_and(|&u| clock < u)) {
                if let Some(l) = self.start(g, actors, i, actor, idle, IdleSource::Picked) {
                    log.push(l);
                }
            }
        }
        self.background(g, actors, &now, place, eye, dt, &mut log);
        // A conversation over: its gestures fade.
        let gone: Vec<FormId> = self.parts.keys().copied().filter(|a| !now.contains(a)).collect();
        for a in gone {
            self.parts.remove(&a);
            self.retry.remove(&a);
            if let Some((r, why)) = index.get(&a.0).and_then(|i| self.runs.get_mut(i)) {
                if *why == IdleSource::Gesture {
                    r.stop();
                }
            }
        }
        self.stimpaks_used(g, index, &mut log);
        // Loops and fades; walking off leaves an idle.
        let mut finished = Vec::new();
        for (&i, (r, source)) in self.runs.iter_mut() {
            let walking = actors.states.get(i).is_some_and(|s| s.dead || (*source != IdleSource::Stimpak && matches!(s.clip, nvv_render::actors::Clip::Walk | nvv_render::actors::Clip::Run | nvv_render::actors::Clip::Attack)));
            // A fight's clip over it (aiming, a swing, a block, a hit reaction) ends it too,
            // but the stimpak, played over what it does (`npc_stimpaks`).
            let fighting = *source != IdleSource::Stimpak && (actors.whole(i) || actors.overlay.contains_key(&i));
            if walking || fighting {
                r.stop();
            }
            r.advance(dt);
            if r.done() {
                finished.push(i);
            }
        }
        for i in finished {
            self.runs.remove(&i);
            actors.idle_layer.remove(&i);
            actors.props.remove(&i);
            if let Some(p) = actors.placed.get(i) {
                g.set_idle_playing(FormId(p.form_id), None);
            }
        }
        for (&i, (r, _)) in &self.runs {
            actors.idle_layer.insert(i, (r.clip.clip.clone(), r.t, r.weight()));
            // What it holds meanwhile, until the hand is half back from it.
            let held = self.clips.props(r.idle);
            if held.is_empty() || (r.ended() && r.weight() < 0.5) {
                actors.props.remove(&i);
            } else {
                match actors.props.get_mut(&i).filter(|(p, _)| p.as_slice() == held) {
                    Some((_, t)) => *t = r.t,
                    None => _ = actors.props.insert(i, (held.to_vec(), r.t)),
                }
            }
        }
        log
    }

    /// Those near who are hurt and carry a stimpak begin to use it (`Game::stimpak_wanted`,
    /// NVForever engine npc_stimpaks.rs; the original's CombatProcedureUseCombatItem::Update
    /// @fnv 0x009daab0, fallout/ai/combat/combatprocedureusecombatitem.cpp: its idle, then
    /// the item).
    fn stimpaks_wanted(&mut self, g: &mut fnv_game::Game<'static>, actors: &nvv_render::actors::ActorSet, dt: f32, log: &mut Vec<String>) {
        self.stim_in -= dt;
        if self.stim_in > 0.0 {
            return;
        }
        self.stim_in = STIMPAK_EVERY;
        for &i in &self.life_near {
            let (Some(p), Some(s)) = (actors.placed.get(i), actors.states.get(i)) else { continue };
            let id = FormId(p.form_id);
            if s.dead || s.fall > 0.0 || self.no_stim.get(&id).is_some_and(|t| self.clock < *t) {
                continue;
            }
            // What gives way to it.
            let free = self.runs.get(&i).is_none_or(|(r, why)| r.ended() || matches!(why, IdleSource::Fidget | IdleSource::HolsteredFidget | IdleSource::FurnitureFidget | IdleSource::CombatIdle | IdleSource::CalmIdle | IdleSource::Gesture | IdleSource::Cower | IdleSource::PackageIdles | IdleSource::MarkerIdles | IdleSource::Standing));
            let Some((item, idle)) = g.stimpak_wanted(id, free) else { continue };
            log.push(format!("Stimpak: {} uses {}", p.name, g.data.name(item)));
            g.begin_stimpak(id, item, idle);
        }
    }

    /// The stimpaks being used: in at half the clip, over when it ends or something else
    /// breaks it off (then nothing is used).
    fn stimpaks_used(&mut self, g: &mut fnv_game::Game<'static>, index: &HashMap<u32, usize>, log: &mut Vec<String>) {
        let using: Vec<(FormId, bool)> = g.npc_stimpaks.using.iter().map(|(a, u)| (*a, u.injected)).collect();
        for (id, injected) in using {
            let run = index.get(&id.0).and_then(|i| self.runs.get(i)).filter(|(r, why)| *why == IdleSource::Stimpak && !r.ended());
            match run {
                Some((r, _)) if !injected && r.t >= r.clip.len * 0.5 => match g.inject_stimpak(id) {
                    Some((before, after)) => log.push(format!("Stimpak: {}'s health {before:.0} -> {after:.0}", g.data.name(id))),
                    None => log.push(format!("Stimpak: {} could not use it", g.data.name(id))),
                },
                Some(_) => {}
                None => {
                    if !injected {
                        self.no_stim.insert(id, self.clock + STIMPAK_RETRY);
                    }
                    g.end_stimpak(id);
                }
            }
        }
    }

    /// Background life: the actors standing about near the camera play their package's idle
    /// collection (`Game::package_idles`, picked by `IdlePicker`), else now and then a
    /// fidget from the idle tree (`Game::fidget`): with the weapon away (smoking, the
    /// Pip-Boy look, biting nails, drinking while eating), on furniture, or a calm
    /// creature's look about; the tree's own conditions and random percentages decide.
    /// Not while it walks, fights, talks or plays another idle [NVForever engine
    /// idles.rs, idles.md §5, §11.4].
    #[allow(clippy::too_many_arguments)]
    fn background(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, talking: &HashSet<FormId>, place: nvv_cooked::interiors::Place, eye: glam::Vec3, dt: f32, log: &mut Vec<String>) {
        use nvv_render::actors::Clip;
        // The crucifix bases, found once on a worker: every editor ID looked at, on the main
        // thread the first frame after a load held `idles` 118 ms on the Vita (device run3,
        // reports/local/lead-1221/run3.txt 51.738 s). Background life starts once they are in.
        if self.cross.is_none() {
            let data: &'static fnv_game::GameData = g.data;
            let slot = self.cross_ahead.get_or_insert_with(|| {
                let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
                let out = slot.clone();
                crate::jobs::spawn(move || {
                    let c = crosses(data);
                    *out.lock().unwrap_or_else(|p| p.into_inner()) = Some(c);
                });
                slot
            });
            let done = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
            match done {
                Some(c) => {
                    self.hanging = c.1.and_then(|h| g.idle_animation_path(h)).and_then(|p| self.clips.by_path.get(&normalize(p))).map(|c| c.clip.clone());
                    crate::info!("Idles: {} crucifix bases, hanging clip {:?}", c.0.len(), self.hanging);
                    self.cross = Some(c);
                    self.cross_ahead = None;
                }
                None => return,
            }
        }
        self.life_in -= dt;
        if self.life_in <= 0.0 {
            self.life_in = LIFE_EVERY;
            actors.idle_candidates(place, eye, PACKAGE_IDLE_DISTANCE, &mut self.life_near);
            let keep: HashSet<FormId> = self.life_near.iter().map(|&i| FormId(actors.placed[i].form_id)).collect();
            self.collections.retain(|a, _| keep.contains(a));
            self.fidget_check.retain(|a, _| keep.contains(a));
            self.look_check.retain(|a, _| keep.contains(a));
        }
        // Where the frames are full only every [`FULL_TURN`]th looks for anything.
        let (mut looks, mut picks) = self.share;
        for k in 0..self.life_near.len() {
            let i = self.life_near[k];
            let (Some(p), Some(st)) = (actors.placed.get(i), actors.states.get(i)) else { continue };
            let id = FormId(p.form_id);
            let seated = st.clip == Clip::Sit;
            // Getting on or off furniture (GetSitting 2 or 4): its clip plays alone.
            let moving = seated && g.furniture_use(id).is_some_and(|u| u.state != 3);
            if st.dead || !(st.clip == Clip::Idle || seated) || moving || talking.contains(&id) || g.awareness.state(id).in_combat() {
                self.fidget_check.remove(&id);
                continue;
            }
            let playing = self.runs.get(&i).filter(|(r, _)| !r.ended()).map(|(r, why)| (r.idle, *why));
            // (Its standing look gives way to anything else.)
            let busy = playing.is_some_and(|(_, why)| why != IdleSource::Standing);
            let Some(folder) = self.clips.folder(&p.skeleton).map(str::to_string) else { continue };
            // A creature's standing look, in place of its base idle while its state holds: the
            // face on Mr House's screen, a robot switched off, his chamber closed
            // (`Game::standing_idle`; his screen showed "Connection lost" before a word was
            // said, 2026-12-23).
            if busy {
                self.look_check.remove(&id);
            } else if folder.split('\\').any(|s| s == "creatures") {
                let check = self.look_check.entry(id).or_insert(0.0);
                *check -= dt;
                if *check <= 0.0 && looks > 0 {
                    looks -= 1;
                    *check = FIDGET_CHECK_SECONDS;
                    match g.standing_idle(id, &folder) {
                        Some(idle) if playing.is_none_or(|(now, _)| now != idle.0) => {
                            if let Some(l) = self.start(g, actors, i, id, idle, IdleSource::Standing) {
                                log.push(format!("standing look: {l}"));
                            }
                        }
                        None if playing.is_some() => {
                            if let Some((r, _)) = self.runs.get_mut(&i) {
                                r.stop();
                            }
                        }
                        _ => {}
                    }
                }
            }
            // On a cross (its package put it on a crucifix): the hanging loop holds it there
            // whenever nothing else plays; the package's own idles (giving up, a fidget)
            // take turns with it. Without it the crucified stood on the ground between
            // those (device log 2026-12-01: only `specialidle_nvcrucified*` one-shots).
            let (cross_bases, hang_idle) = self.cross.get_or_insert_with(|| crosses(g.data));
            let hang = *hang_idle;
            let on_furniture_cross = g.furniture_use(id).and_then(|u| g.world.placed.get(u.reference)).is_some_and(|r| cross_bases.contains(&r.base));
            // (Or its package's idles are the crucified's own.)
            // (Asked of a package once: the paths of its idles were gone through for everybody in sight, each frame.)
            let cross_package = &mut self.cross_package;
            let mut cross_idles = || {
                g.package_idles(id).is_some_and(|(pkg, c)| {
                    *cross_package.entry(pkg).or_insert_with(|| {
                        c.idles.iter().any(|&x| g.idle_animation_path(x).is_some_and(|p| p.as_bytes().windows(8).any(|w| w.eq_ignore_ascii_case(b"nvcrucif"))))
                    })
                })
            };
            let on_cross = hang.is_some() && (on_furniture_cross || cross_idles());
            // (Seated on it, the loop is its seat's own pose: `hanging`.)
            if on_cross && !busy && !(seated && self.hanging.is_some()) {
                if let Some(h) = hang {
                    // The package's next idle, when one is due, goes first (below).
                    let due = self.collections.get(&id).is_some_and(|c| c.3 <= 0.0 && c.2.is_some_and(|(_, w)| w <= dt));
                    if !due {
                        let _ = self.start(g, actors, i, id, h, IdleSource::PackageIdles);
                    }
                }
            }
            let busy = busy && !on_cross;
            // Its package's collection first.
            if let Some((pkg, coll)) = g.package_idles(id) {
                let c = self.collections.entry(id).or_insert_with(|| (pkg, IdlePicker::default(), None, 0.0));
                if c.0 != pkg {
                    *c = (pkg, IdlePicker::default(), None, 0.0);
                }
                c.3 = (c.3 - dt).max(0.0);
                if busy || c.3 > 0.0 {
                    continue;
                }
                if c.2.is_none() {
                    if picks == 0 {
                        continue;
                    }
                    picks -= 1;
                    let mut seed = self.seed;
                    for _ in 0..coll.idles.len().max(1) {
                        let roll = |n: usize| {
                            seed ^= seed << 13;
                            seed ^= seed >> 17;
                            seed ^= seed << 5;
                            seed as usize % n.max(1)
                        };
                        let next = c.1.next(coll, roll);
                        c.2 = next.filter(|(idle, _)| g.idle_allowed(id, *idle));
                        if c.2.is_some() {
                            break;
                        }
                    }
                    self.seed = seed;
                    if c.2.is_none() {
                        c.3 = RETRY_SECONDS.max(coll.timer);
                        continue;
                    }
                }
                let Some((idle, wait)) = c.2.as_mut() else { continue };
                *wait -= dt;
                if *wait <= 0.0 {
                    let idle = *idle;
                    c.2 = None;
                    self.collection_idles += 1;
                    if let Some(l) = self.start(g, actors, i, id, idle, IdleSource::PackageIdles) {
                        log.push(format!("background: {l}"));
                    }
                }
                continue;
            }
            // Else a fidget now and then, near the camera only (not on a cross).
            if on_cross || st.pos.distance(eye) >= LIFE_DISTANCE {
                self.fidget_check.remove(&id);
                continue;
            }
            let creature = folder.split('\\').any(|s| s == "creatures");
            let kind = if creature {
                FidgetKind::Calm
            } else if seated {
                FidgetKind::OnFurniture
            } else {
                FidgetKind::WeaponAway
            };
            let check = self.fidget_check.entry(id).or_insert_with(|| first_check(id.0, kind));
            *check -= dt;
            if *check > 0.0 || busy || picks == 0 {
                continue;
            }
            picks -= 1;
            *check = FIDGET_CHECK_SECONDS;
            if (kind == FidgetKind::WeaponAway && (g.draws_weapon(id) || g.fidget_held_off(id))) || (kind == FidgetKind::Calm && g.draws_weapon(id)) {
                continue;
            }
            let (clock, held) = (self.clock, &self.held_until);
            let data = g.data;
            let pick = g.fidget(id, &folder, kind, &|idle| {
                // A calm creature's Idle-section leaves are its standing looks.
                if kind == FidgetKind::Calm && data.idles.get(&idle).is_some_and(|d| d.section == 0) {
                    return true;
                }
                held.get(&(id, idle)).is_some_and(|&u| clock < u)
            });
            if let Some(idle) = pick {
                self.fidgets += 1;
                if let Some(l) = self.start(g, actors, i, id, idle, kind.source()) {
                    log.push(format!("background: {l}"));
                }
            }
        }
    }

    /// The player activates something: the idle tree is asked for the animation (drinking from
    /// placeable water, NVForever `Game::activate_idle`) and it plays on the player's body,
    /// which is drawn in the third person only. A log line back.
    pub fn activation(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet) -> Option<String> {
        let player = FormId::PLAYER_REF;
        let skeleton = actors.placed.first()?.skeleton.clone();
        let folder = self.clips.folder(&skeleton)?.to_string();
        let (clock, held) = (self.clock, &self.held_until);
        let (idle, _) = g.activate_idle(player, &folder, &|id| held.get(&(player, id)).is_some_and(|&u| clock < u))?;
        self.play_player(g, actors, idle)
    }

    /// `idle` on the player's body (an activation's, a perk's: the Cannibal's meal): its cooked
    /// clip when it is for the body's skeleton. A log line back.
    pub fn play_player(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, idle: FormId) -> Option<String> {
        let player = FormId::PLAYER_REF;
        let skeleton = actors.placed.first()?.skeleton.clone();
        let def = g.idle_def(idle)?;
        let path = normalize(g.idle_animation_path(idle)?);
        let clip = self.clips.by_path.get(&path).cloned()?;
        if clip.skeleton != skeleton {
            return None;
        }
        let passes = match (def.loop_min, def.loop_max) {
            (255, 255) | (0, 0) => Some(1),
            (a, b) => Some(a.max(1) as u32 + self.random() % ((b as u32).max(a.max(1) as u32) - a.max(1) as u32 + 1)),
        };
        self.held_until.insert((player, idle), self.clock + def.replay_delay.max(0) as f64);
        let line = format!("idle: the player plays {} ({:.1} s)", path.rsplit(char::from(92)).next().unwrap_or(&path), clip.len);
        self.player_run = Some(Run::new(idle.0, clip, passes));
        g.set_idle_playing(player, Some(idle));
        Some(line)
    }

    /// The player's activation idle moves on (loops, fades); laid over the player's body.
    pub fn step_player(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, dt: f32) {
        let Some(r) = self.player_run.as_mut() else { return };
        r.advance(dt);
        if r.done() {
            self.player_run = None;
            actors.idle_layer.remove(&0);
            g.set_idle_playing(FormId::PLAYER_REF, None);
            return;
        }
        actors.idle_layer.insert(0, (r.clip.clip.clone(), r.t, r.weight()));
    }

    /// Starts `idle` on actor `i` (reference `actor`); a log line back.
    fn start(&mut self, g: &mut fnv_game::Game<'static>, actors: &nvv_render::actors::ActorSet, i: usize, actor: FormId, idle: FormId, source: IdleSource) -> Option<String> {
        let def = g.idle_def(idle)?;
        let path = normalize(g.idle_animation_path(idle)?);
        let Some(clip) = self.clips.by_path.get(&path).cloned() else {
            if self.told_missing.insert(path.clone()) {
                return Some(format!("idle: {actor} asked for {idle} ({source:?}): {path} not cooked (nvv-actors --idles)"));
            }
            return None;
        };
        if actors.placed.get(i).is_none_or(|p| p.skeleton != clip.skeleton) {
            return Some(format!("idle: {actor} asked for {idle} ({source:?}): {path} is for another skeleton"));
        }
        if let Some((r, _)) = self.runs.get_mut(&i) {
            if r.idle == idle.0 && source != IdleSource::Gesture {
                r.again();
                return Some(format!("idle: {actor} plays {idle} again: not started over ({source:?})"));
            }
        }
        let passes = match (def.loop_min, def.loop_max) {
            // The base idle's stand-in goes round until its state ends.
            _ if source == IdleSource::Standing => None,
            (255, 255) => None,
            (0, 0) => Some(1),
            (a, b) => {
                let lo = a.max(1) as u32;
                let hi = (b as u32).max(lo);
                Some(lo + self.random() % (hi - lo + 1))
            }
        };
        let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
        let line = format!("idle: {actor} plays {name} ({:.1} s, loop {}, fades {:.2} / {:.2}) ({source:?})", clip.len, passes.map_or("forever".to_string(), |n| n.to_string()), clip.fade_in, clip.fade_out);
        self.held_until.insert((actor, idle), self.clock + def.replay_delay.max(0) as f64);
        self.runs.insert(i, (Run::new(idle.0, clip, passes), source));
        self.started += 1;
        g.set_idle_playing(actor, Some(idle));
        Some(line)
    }
}

/// The idle that holds an actor on a crucifix while GetSitting is 3 (IDLE 00151B81; its file is
/// `DynamicIdle_NVCrucifiedIdle.kf`, by which it was looked for in vain until 2026-12-23: the
/// crucified of Nipton sat on the air beside their crosses).
const HANGING: &str = "NVCrucifixDynamicIdle";

/// The bases whose editor ID names a crucifix, and the crucified's hanging loop (any thread).
fn crosses(data: &fnv_game::GameData) -> (HashSet<FormId>, Option<FormId>) {
    let bases = data.edids.iter().filter(|(k, _)| k.contains("crucifix")).map(|(_, v)| *v).collect();
    (bases, data.by_edid(HANGING))
}

/// Whether a conversation's line (or a turn to listen) may start a talking gesture on an
/// actor with `running` playing on it: only when nothing plays or what played is ending.
/// HighProcess::StartIdleAnimation (@fnv 0x008dab40, decomp fallout/ai/highprocess.cpp),
/// called for the speaker and the listener of every line by MobileObject::SpeakSoundFunction
/// (@fnv 0x009344d0, decomp fallout/ai/mobileobject.cpp) with no idle of the line's own,
/// picks from the idle tree only `if (!idle && !IsSpecialIdlePlaying())`: a gesture under
/// way plays on through the next lines. Started over at every line and every turn, Doc
/// Mitchell's gestures changed up to five times a second in the psych test
/// (codex-crash-20261218/device.log 232-235 s) and the same one began again three times in
/// 1.5 s (316.7-318.1 s).
fn line_may_start_gesture(running: Option<&Run>) -> bool {
    running.is_none_or(Run::ended)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(len: f32, passes: Option<u32>) -> Run {
        let clip = nvv_game::idleplay::IdleClip { clip: "g.nvk".into(), len, loop_range: None, fade_in: 0.83, fade_out: 0.2, skeleton: "s".into() };
        Run::new(1, clip, passes)
    }

    #[test]
    fn a_gesture_under_way_plays_on_through_the_next_lines() {
        assert!(line_may_start_gesture(None));
        let mut g = run(6.7, Some(1));
        g.advance(0.2);
        // A new line 0.2 s in: the gesture is not started over.
        assert!(!line_may_start_gesture(Some(&g)));
        // Played out: the next line picks again.
        g.advance(6.6);
        assert!(g.ended());
        assert!(line_may_start_gesture(Some(&g)));
    }
}
