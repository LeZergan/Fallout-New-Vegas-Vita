//! What the game side of dismemberment and gore needs (`nvv_game::gore` has the rules and
//! the meshes; `World` the events, the pieces' physics and drawing): the facts of NVForever's
//! game about parts gone (`RefExtra::limbs_gone`, saved with the game), the weapon's On Hit,
//! Bloody Mess, and what is thrown about.

use crate::gamelayer::GameLayer;
use fnv_combat::dismember::OnHit;
use fnv_sim::FormId;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;

/// The most gore pieces (severed limbs, bits of an exploded part) kept in the world; the
/// oldest goes first [NVForever dismemberment.md §6: 64].
pub const MAX_BITS: usize = 48;

/// A hit or a kill that may take a part: whose body, which part, how.
#[derive(Clone, Debug)]
pub struct GoreEvent {
    pub actor: usize,
    /// The name of the part struck (the cooked body part files'), if known.
    pub part: Option<String>,
    /// Else the skeleton bone struck.
    pub bone: Option<usize>,
    /// The body was already dead (a shot corpse).
    pub corpse: bool,
    pub on_hit: OnHit,
    /// The way the blow went.
    pub dir: Vec3,
    /// A script's KillActor / DismemberLimb: the location and whether to explode (None: the
    /// part's own way).
    pub scripted: Option<(i32, Option<bool>)>,
    pub by_player: bool,
}

/// A gore piece in the world: moving (`World::gore_phys`) or lying where it came to rest.
pub struct GoreBit {
    pub id: u32,
    pub model: String,
    pub place: Place,
    pub scale: f32,
    pub rest: Option<Mat4>,
    /// A model made for it (a severed limb): let go when the piece goes.
    pub made: bool,
    /// The actor it came off: the crosshair on it names that body, and X searches it.
    pub owner: Option<usize>,
    /// How far from its middle the crosshair counts as on it.
    pub reach: f32,
}

/// What an actor is made of, for the hits on it: a weapon's impact goes by the struck one's
/// material (NAM4, the Impact Material Type) and an actor may be marked No Blood Spray or No
/// Blood Decal (ACBS bits 11, 12) [NVForever actor-flags.md §2]. All 246 creatures of type Robot
/// but one in FalloutNV.esm are of metal, those of type Mutated Insect are Organic Bug: read by
/// the type. Robots bled as people do before (the Vita, 2026-12-25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flesh {
    /// The weapon's impact shown; "" for none.
    pub material: &'static str,
    /// It leaves blood on the floor and the walls.
    pub bleeds: bool,
}

impl Default for Flesh {
    fn default() -> Self {
        Flesh { material: "organic", bleeds: true }
    }
}

impl Flesh {
    /// Of a creature type (CREA DATA: 2 Mutated Insect, 6 Robot; none: a person) and the flags
    /// (no spray, no decal).
    fn new(kind: Option<i64>, (no_spray, no_decal): (bool, bool)) -> Self {
        let material = match kind {
            Some(6) => "metal",
            Some(2) => "organic_bug",
            _ => "organic",
        };
        Flesh { material: if no_spray { "" } else { material }, bleeds: material != "metal" && !no_decal }
    }
}

/// What a shot met, its impact yet to be shown.
#[derive(Clone, Copy, Debug)]
pub enum Struck {
    /// An actor, at the point, of this material, by a shot of this weapon going this way.
    Actor(&'static str, u32, Vec3),
    /// The world, along this way from the point, so far at most.
    World(Vec3, f32),
}

impl GameLayer {
    /// The base of reference `r` in NVForever's world.
    pub fn ref_base(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).map(|s| s.base.0)
    }

    /// The step sound of the armour actor `r` wears beside the ground's: power armour's, else
    /// heavy armour's (HasPowerArmorFootsteps, Actor_IsHeavyBodyArmorWorn).
    pub fn armour_step(&self, r: u32) -> Option<&'static str> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        if g.wears_power_armor(id) {
            return Some("ArmorPower");
        }
        matches!(fnv_game::combat::worn_armor_class(&g.world, id), fnv_sim::forms::ArmorClass::Heavy).then_some("Armor")
    }

    /// The box reference `r` fills in the world: its base's bounds where the game has it.
    pub fn ref_shape(&self, r: u32) -> Option<nvv_game::pick::Shape> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        let placed = g.world.placed.get(id);
        let (base, pos, rot) = match g.world.peek(id) {
            Some(s) => (s.base, s.pos, s.rot),
            None => placed.map(|p| (p.base, p.pos, p.rot))?,
        };
        nvv_game::pick::Shape::placed(pos, rot, placed.and_then(|p| p.scale).unwrap_or(1.0), *g.data.object_bounds.get(&base)?)
    }

    /// Whether the limb condition `av` (a body part's actor value) of `r` is at or below 0.
    pub fn part_crippled(&mut self, r: u32, av: Option<&str>) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        av.and_then(fnv_game::combat::limb_condition).is_some_and(|c| g.actor_value_now(FormId(r), c) <= 0.0)
    }

    /// The parts of `r` that are gone (location, exploded).
    pub fn limbs_gone(&self, r: u32) -> Vec<(i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.limbs_gone(FormId(r))
    }

    /// The last hit `r` took (its weapon, 0 for none, and GetHitLocation's location, -1
    /// for none) and whether the player dealt it [NVForever combat.rs, `LastHit`].
    pub fn last_hit(&self, r: u32) -> Option<(u32, i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let h = g.extra.get(&FormId(r))?.last_hit?;
        Some((h.weapon.map_or(0, |w| w.0), h.location, h.attacker == Some(FormId::PLAYER_REF)))
    }

    /// `parts` (location, exploded) of `r` go, by the player's hit or not; those newly gone.
    pub fn dismember(&mut self, r: u32, parts: &[(i32, bool)], by_player: bool) -> Vec<(i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.dismember(FormId(r), parts, by_player.then_some(FormId::PLAYER_REF))
    }

    /// What a hit on actor `r` shows and leaves ([`Flesh`]).
    pub fn flesh_of(&self, r: u32) -> Flesh {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else { return Flesh::default() };
        let r = FormId(r);
        // What cannot be hurt loses no blood: Actor::CreateBlood shows a hit only when it did
        // damage (actor.cpp @fnv 0x0088e8d0), and one that is Invulnerable or a ghost takes none
        // (Actor::IsInvulnerable @fnv 0x008bd700). Mr House's screen bled (2026-12-26).
        if g.is_immune(r) {
            return Flesh { material: "", bleeds: false };
        }
        Flesh::new(g.creature_type(r), g.no_blood(r))
    }

    /// Whether the player has Bloody Mess.
    pub fn player_bloody_mess(&mut self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.has_bloody_mess(FormId::PLAYER_REF)
    }
}

/// A weapon's On Hit choice (WEAP DNAM) from the cooked combat data.
pub fn weapon_on_hit(id: u32) -> OnHit {
    let w = crate::gamecombat::data().and_then(|d| d.forms.weapons.get(&FormId(id)));
    OnHit::from_label(w.and_then(|w| w.on_hit.as_deref()))
}

/// The cooked files of one body's cut, by (folder, name): None for one the cook does not
/// have (read as missing, not again).
pub type CutFileSet = std::collections::HashMap<(String, String), Option<Vec<u8>>>;

/// Where a body's cut files are.
pub enum CutFiles {
    /// Read ahead: cut from these.
    Ready(CutFileSet),
    /// Still being read on a worker: cut it later.
    Waiting,
    /// Read them in place (too many reads at once, or the worker took too long): the cut
    /// as it always was.
    InPlace,
}

/// A cut asked for whose files are being read: actor `actor` (reference `rf`) loses `new`
/// (location, exploded), struck along `dir`.
pub struct CutWait {
    pub actor: usize,
    pub rf: u32,
    pub data: fnv_combat::data::BodyPartData,
    pub new: Vec<(i32, bool)>,
    pub dir: Vec3,
}

struct CutRead {
    names: Vec<(&'static str, String)>,
    slot: std::sync::Arc<std::sync::Mutex<Option<CutFileSet>>>,
    since_us: u64,
}

/// The bodies' cut files read on a worker. Cutting a body read its models and body part
/// files on the main thread: a gecko's leg held the frame 163 ms, two bodies cut after a
/// load 958 ms (device, reports/local/cx-room-1221/room-end.log). The game's side of the
/// dismemberment (`GameLayer::dismember`) is unchanged and immediate; only the drawn cut
/// waits for its files, at most [`CutReads::WAIT_US`].
#[derive(Default)]
pub struct CutReads {
    reads: std::collections::HashMap<usize, CutRead>,
}

impl CutReads {
    /// Bodies' files read at once (a person's layers are about 1 MiB of models; the budget
    /// keeps the bytes held to a few MiB) [design].
    pub const MAX_READS: usize = 3;
    /// How long a cut waits for its worker before it reads in place (Vita workers starve
    /// behind the main thread) [design]. After a load they are busy past 2 s, and reading
    /// in place held a frame 907 ms (device log 2026-12-22): this only covers a lost job.
    pub const WAIT_US: u64 = 30_000_000;

    /// The files `names` of body `i`: ready, still being read, or to be read in place.
    /// `spawn` runs the read on a worker, `read` reads one file (folder, name).
    pub fn files(
        &mut self,
        i: usize,
        names: &[(&'static str, String)],
        now_us: u64,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>),
        read: impl Fn(&str, &str) -> Option<Vec<u8>> + Send + 'static,
    ) -> CutFiles {
        if let Some(r) = self.reads.get(&i) {
            if r.names == names {
                let done = r.slot.lock().unwrap_or_else(|p| p.into_inner()).take();
                if let Some(files) = done {
                    self.reads.remove(&i);
                    return CutFiles::Ready(files);
                }
                if now_us.saturating_sub(r.since_us) > Self::WAIT_US {
                    self.reads.remove(&i);
                    return CutFiles::InPlace;
                }
                return CutFiles::Waiting;
            }
            // It wears something else now: what was read is not its.
            self.reads.remove(&i);
        }
        if self.reads.len() >= Self::MAX_READS {
            return CutFiles::InPlace;
        }
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (out, list) = (slot.clone(), names.to_vec());
        spawn(Box::new(move || {
            let files: CutFileSet = list.into_iter().map(|(sub, name)| {
                let b = read(sub, &name);
                ((sub.to_string(), name), b)
            }).collect();
            *out.lock().unwrap_or_else(|p| p.into_inner()) = Some(files);
        }));
        self.reads.insert(i, CutRead { names: names.to_vec(), slot, since_us: now_us });
        CutFiles::Waiting
    }

    /// Body `i`'s read is not wanted any more (it stood up again, its slot went to another).
    pub fn forget(&mut self, i: usize) {
        self.reads.remove(&i);
    }

    /// Whether body `i` has a read under way.
    pub fn reading(&self, i: usize) -> bool {
        self.reads.contains_key(&i)
    }
}

/// One file of a body's cut: from those read ahead (a missing one stays missing), else read
/// in place.
pub fn cut_file(files: Option<&CutFileSet>, cooked: &std::path::Path, sub: &str, name: &str) -> Option<Vec<u8>> {
    match files.and_then(|f| f.get(&(sub.to_string(), name.to_string()))) {
        Some(b) => b.clone(),
        None => nvv_cooked::texpak::read_actor_file(cooked, sub, name),
    }
}

/// A body's cut being made on a worker: for these groups and this piece, from these
/// models, skinning and files (kept to cut in place if the worker is late).
struct CutPlan {
    groups: Vec<nvv_game::gore::Group>,
    spawn: Option<usize>,
    models: Vec<String>,
    skin: Vec<glam::Mat4>,
    files: Option<std::sync::Arc<CutFileSet>>,
    slot: std::sync::Arc<std::sync::Mutex<Option<Vec<nvv_game::gore::ModelCut>>>>,
    since_us: u64,
}

/// Whether a body's cut is made.
pub enum PlanState {
    Ready(Vec<nvv_game::gore::ModelCut>),
    Waiting,
}

/// Bodies' cuts made on a worker (the models parsed, the triangles sorted, a severed
/// piece skinned): after a load two cut bodies held the frame 178.7 ms in `gore` with
/// their files already read (device, reports/local/lead-1221/run3.txt). The main thread
/// only uploads what the worker made (`nvv_game::gore::apply_cut`): the same cut.
#[derive(Default)]
pub struct CutPlans {
    plans: std::collections::HashMap<usize, CutPlan>,
}

impl CutPlans {
    /// How long a cut waits for its worker before it is made in place [design, as
    /// `CutReads::WAIT_US`].
    pub const WAIT_US: u64 = CutReads::WAIT_US;

    /// Body `i`'s cut of `groups` (with group `spawn`'s piece): made, or being made. `make`
    /// gives what it is cut from (`cut_inputs` and the files read ahead), asked only when a
    /// new cut starts; None from it: the body is not up (None back).
    #[allow(clippy::too_many_arguments)]
    pub fn cut(
        &mut self,
        i: usize,
        groups: &[nvv_game::gore::Group],
        spawn: Option<usize>,
        now_us: u64,
        cooked: &std::path::Path,
        make: impl FnOnce() -> Option<(Vec<String>, Vec<glam::Mat4>, Option<CutFileSet>)>,
        run: impl FnOnce(Box<dyn FnOnce() + Send>),
    ) -> Option<PlanState> {
        if let Some(p) = self.plans.get(&i) {
            if p.groups == groups && p.spawn == spawn {
                let done = p.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(cuts) = done {
                    self.plans.remove(&i);
                    return Some(PlanState::Ready(cuts));
                }
                if now_us.saturating_sub(p.since_us) > Self::WAIT_US {
                    let p = self.plans.remove(&i)?;
                    let files = p.files.clone();
                    let mut read = |sub: &str, name: &str| cut_file(files.as_deref(), cooked, sub, name);
                    return Some(PlanState::Ready(nvv_game::gore::plan_cut(&p.models, &p.groups, p.spawn, &p.skin, &mut read)));
                }
                return Some(PlanState::Waiting);
            }
            // Another cut is asked now (more parts went): the old one is not wanted.
            self.plans.remove(&i);
        }
        let (models, skin, files) = make()?;
        let files = files.map(std::sync::Arc::new);
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (out, job_models, job_groups, job_skin, job_files, dir) = (slot.clone(), models.clone(), groups.to_vec(), skin.clone(), files.clone(), cooked.to_path_buf());
        run(Box::new(move || {
            let mut read = |sub: &str, name: &str| cut_file(job_files.as_deref(), &dir, sub, name);
            let cuts = nvv_game::gore::plan_cut(&job_models, &job_groups, spawn, &job_skin, &mut read);
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(cuts);
        }));
        self.plans.insert(i, CutPlan { groups: groups.to_vec(), spawn, models, skin, files, slot, since_us: now_us });
        Some(PlanState::Waiting)
    }

    /// Whether body `i`'s cut is still on its worker, and in time: nothing to ask it for yet.
    pub fn busy(&self, i: usize, now_us: u64) -> bool {
        self.plans.get(&i).is_some_and(|p| now_us.saturating_sub(p.since_us) <= Self::WAIT_US && p.slot.lock().unwrap_or_else(|e| e.into_inner()).is_none())
    }

    /// Whether body `i` has a cut being made.
    pub fn making(&self, i: usize) -> bool {
        self.plans.contains_key(&i)
    }

    /// Body `i`'s cut is not wanted any more.
    pub fn forget(&mut self, i: usize) {
        self.plans.remove(&i);
    }
}

#[cfg(test)]
mod cut_plan_tests {
    use super::*;

    #[test]
    fn a_cut_is_made_once_on_a_worker_then_handed_over() {
        let g = vec![nvv_game::gore::Group { parts: vec![(7, false)], bones: vec![false, true] }];
        let dir = std::path::Path::new("no-such-cooked-folder");
        let mut plans = CutPlans::default();
        let mut job: Option<Box<dyn FnOnce() + Send>> = None;
        let make = || Some((vec!["gone.nvm".to_string()], Vec::new(), Some(CutFileSet::new())));
        assert!(matches!(plans.cut(4, &g, None, 0, dir, make, |j| job = Some(j)), Some(PlanState::Waiting)));
        assert!(plans.making(4));
        assert!(matches!(plans.cut(4, &g, None, 10, dir, || panic!("asked again"), |_| panic!("made twice")), Some(PlanState::Waiting)));
        job.take().unwrap()();
        // The model is missing from the files read: nothing to cut, as in place.
        assert!(matches!(plans.cut(4, &g, None, 20, dir, || panic!("asked again"), |_| panic!("made twice")), Some(PlanState::Ready(c)) if c.is_empty()));
        assert!(!plans.making(4));
        // A worker past its time: made in place.
        assert!(matches!(plans.cut(5, &g, Some(0), 0, dir, make, |_| {}), Some(PlanState::Waiting)));
        assert!(plans.busy(5, CutPlans::WAIT_US) && !plans.busy(5, CutPlans::WAIT_US + 1) && !plans.busy(4, 0));
        assert!(matches!(plans.cut(5, &g, Some(0), CutPlans::WAIT_US + 1, dir, || panic!("asked again"), |_| panic!("made twice")), Some(PlanState::Ready(_))));
        // No pose: nothing started.
        assert!(plans.cut(6, &g, None, 0, dir, || None, |_| panic!("made")).is_none());
    }
}

#[cfg(test)]
mod cut_read_tests {
    use super::*;

    fn names() -> Vec<(&'static str, String)> {
        vec![("models", "gecko.nvm".to_string()), ("parts", "gecko.nvp".to_string())]
    }

    #[test]
    fn a_cut_waits_for_its_worker_then_has_its_files() {
        let mut r = CutReads::default();
        let mut job: Option<Box<dyn FnOnce() + Send>> = None;
        let got = r.files(7, &names(), 0, |f| job = Some(f), |sub, name| (sub == "models").then(|| name.as_bytes().to_vec()));
        assert!(matches!(got, CutFiles::Waiting));
        // Not run yet: still waiting, and no second read is started.
        assert!(matches!(r.files(7, &names(), 10, |_| panic!("read twice"), |_, _| None), CutFiles::Waiting));
        job.take().unwrap()();
        match r.files(7, &names(), 20, |_| panic!("read twice"), |_, _| None) {
            CutFiles::Ready(f) => {
                assert_eq!(f.get(&("models".into(), "gecko.nvm".into())), Some(&Some(b"gecko.nvm".to_vec())));
                // A file the cook lacks stays missing: not read again in place.
                assert_eq!(f.get(&("parts".into(), "gecko.nvp".into())), Some(&None));
                assert_eq!(cut_file(Some(&f), std::path::Path::new("/nonexistent"), "parts", "gecko.nvp"), None);
            }
            _ => panic!("files read"),
        }
        assert!(!r.reading(7));
    }

    #[test]
    fn a_slow_worker_or_too_many_reads_fall_back_to_reading_in_place() {
        let mut r = CutReads::default();
        for i in 0..CutReads::MAX_READS {
            assert!(matches!(r.files(i, &names(), 0, |_| {}, |_, _| None), CutFiles::Waiting));
        }
        assert!(matches!(r.files(99, &names(), 0, |_| panic!("over budget"), |_, _| None), CutFiles::InPlace));
        assert!(matches!(r.files(0, &names(), CutReads::WAIT_US + 1, |_| {}, |_, _| None), CutFiles::InPlace));
        assert!(!r.reading(0));
    }

    #[test]
    fn a_body_that_changed_clothes_is_read_again() {
        let mut r = CutReads::default();
        let mut job: Option<Box<dyn FnOnce() + Send>> = None;
        let _ = r.files(3, &names(), 0, |f| job = Some(f), |_, _| Some(vec![1]));
        job.take().unwrap()();
        let other = vec![("models", "armour.nvm".to_string())];
        let mut again = false;
        assert!(matches!(r.files(3, &other, 5, |_| again = true, |_, _| None), CutFiles::Waiting));
        assert!(again);
    }
}

#[cfg(test)]
mod flesh_tests {
    use super::Flesh;

    #[test]
    fn robots_do_not_bleed_and_marked_ones_leave_nothing() {
        assert_eq!(Flesh::new(None, (false, false)), Flesh::default());
        assert_eq!(Flesh::new(Some(0), (false, false)), Flesh::default());
        assert_eq!(Flesh::new(Some(6), (false, false)), Flesh { material: "metal", bleeds: false });
        assert_eq!(Flesh::new(Some(2), (false, false)), Flesh { material: "organic_bug", bleeds: true });
        assert_eq!(Flesh::new(Some(2), (true, true)), Flesh { material: "", bleeds: false });
        assert_eq!(Flesh::new(Some(0), (false, true)), Flesh { material: "organic", bleeds: false });
    }
}
