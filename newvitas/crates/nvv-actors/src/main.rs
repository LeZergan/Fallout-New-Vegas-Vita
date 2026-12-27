//! nvv-actors: cooks the placed NPCs and creatures of the Mojave and of the cooked interiors
//! for the Vita. Each actor's appearance is resolved with NVForever's `fnv-actor` (skeleton,
//! race parts, hair, head parts, worn armour; creature NIFZ models) on the PC; its part files
//! are brought into the skeleton's bind pose (`nvv_mesh::actor`) and merged into one model per
//! appearance; the skeleton's idle clip is sampled at 15 frames a second.
//!
//! Usage: nvv-actors <Data dir> <ESM schema dir> <NIF schema dir> <cooked dir> [--near X,Y,R]
//!                   <plugin>...
//! Output under <cooked dir>/actors (`nvv_cooked::actors`) and textures in <cooked>/textures.
//! `--weapon <WEAP Editor ID>` cooks only the player's weapon (`weapon.rs`);
//! `--firstperson <WEAP Editor ID>` the first-person arms holding it (`firstperson.rs`).
//! Not yet: FaceGen face shapes and skin tones (every face is the race's), NPCs' weapons.

use fnv_actor::{ActorForms, Resolver};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormId, FormStore};
use fnv_world::WorldIndex;
use nvv_cooked::actors::{self as fmt, ActorBatch, AnimFile, ModelFile, Placed, Pose, SkeletonBone, SkeletonFile};
use nvv_cooked::interiors::Place;
use nvv_mesh::actor::{part_shapes, part_shapes_framed, skeleton, ActorShape, Skeleton};
use nvv_mesh::swaps::Swap;
use nvv_mesh::Alpha;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

mod airmeter;
mod ambient;
mod arms;
mod blastfx;
mod creator;
mod destruct;
mod firstperson;
mod ragdoll;
mod reflectron;
mod scriptsounds;
mod moresounds;
mod scopes;
mod spawns;
mod faces;
mod footsteps;
mod gore;
mod holsters;
mod idles;
mod levels;
mod loot;
mod marks;
mod looks;
mod loose;
mod objects;
mod outfits;
mod packing;
mod opening;
mod imads;
mod weapon;
mod weapon_motion;
mod props;
mod weatherfx;

const WORLD: u32 = 0x000D_A726;
const FPS: f32 = 15.0;
const SKIP_MIPS: u32 = 2;
/// Levels dropped of a face's texture and of heads, eyes and hair.
const FACE_SKIP_MIPS: u32 = 1;

/// A rotation matrix (row-major) as a unit quaternion (w, x, y, z).
pub(crate) fn quat(m: &[f32; 9]) -> [f32; 4] {
    let (m00, m01, m02, m10, m11, m12, m20, m21, m22) = (m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8]);
    let tr = m00 + m11 + m22;
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [0.25 * s, (m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [(m21 - m12) / s, 0.25 * s, (m01 + m10) / s, (m02 + m20) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m02 - m20) / s, (m01 + m10) / s, 0.25 * s, (m12 + m21) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m10 - m01) / s, (m02 + m20) / s, (m12 + m21) / s, 0.25 * s]
    };
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    q.map(|v| v / l)
}

fn pose_of(t: &fnv_nif::scene::Transform) -> Pose {
    Pose { t: t.translation, q: quat(&t.rotation), s: t.scale }
}

/// The file a model of `key` is cooked into.
fn model_name(key: &str) -> String {
    format!("{}.nvm", short_hash(key))
}

pub(crate) fn short_hash(key: &str) -> String {
    nvv_cook::hash_name(key).trim_end_matches(".dds").to_string()
}

mod creature_attacks;
mod stances;

/// `outfits.txt` with the models of `empty` as `-`, and without the people whose head is one.
fn without_models(outfits: &str, empty: &HashSet<String>) -> String {
    let mut gone = HashSet::new();
    let mut text = String::new();
    for line in outfits.lines() {
        let f: Vec<&str> = line.split(' ').map(|w| if empty.contains(w) { "-" } else { w }).collect();
        if f[0] == "npc" && f.get(2) == Some(&"-") {
            gone.insert(f[1]);
        }
        if !f.get(1).is_some_and(|r| gone.contains(r)) {
            text += &f.join(" ");
            text.push('\n');
        }
    }
    text
}

/// A cooked model in memory.
struct Model {
    file: ModelFile,
    /// The body part of each triangle of each batch.
    parts: Vec<Vec<u16>>,
    /// Head parts with face morphs: (batch, first vertex, vertex count, morph set).
    face_parts: Vec<(usize, usize, usize, String)>,
    /// The batches sequences drive the look of.
    looks: Vec<nvv_cooked::looks::Batch>,
}

/// Whether the model `j` asks for is in the plain game's cook as it would be made now: its key names all it is made
/// from (parts, textures, colours, the face's shape), so it is, but for files a mod has.
fn stands(o: &nvv_cook::over::Over, j: &Job) -> bool {
    if !j.named {
        return false;
    }
    let folders: Vec<&str> = j.parts.iter().map(|p| p.model.rsplit_once('\\').map_or(p.model.as_str(), |(f, _)| f)).collect();
    if o.touches_skeletons() || o.touches_in(&folders) {
        return false;
    }
    let was = nvv_cooked::texpak::read_actor_file(&o.base, "models", &model_name(&j.key));
    was.and_then(|b| ModelFile::from_bytes(&b).ok()).is_some()
}

/// The positions of a model's vertices, batch after batch.
pub(crate) fn positions(m: &ModelFile) -> Vec<f32> {
    let vertices = m.batches.iter().flat_map(|b| b.vertices.chunks_exact(fmt::VERTEX_BYTES));
    vertices.flat_map(|v| [0, 4, 8].map(|k| f32::from_le_bytes(v[k..k + 4].try_into().unwrap()))).collect()
}

/// A model to bake later.
struct Job {
    key: String,
    skeleton: String,
    parts: Vec<PartSpec>,
    hat: bool,
    skin: Option<Skin>,
    /// Its key names all it is made from ([`stands`]). The race menu's do not: they name whose face it is.
    named: bool,
}

struct Out {
    dir: PathBuf,
    vfs: nvv_cook::Vfs,
    schema: std::sync::Arc<fnv_nif::schema::Schema>,
    skeletons: HashMap<String, Option<(String, Skeleton)>>,
    models: HashMap<String, Option<String>>,
    anims: HashMap<String, Option<String>>,
    weapon_rigs: HashMap<String, std::sync::Arc<weapon_motion::Rig>>,
    /// What this and its helpers make once for all of them.
    made: std::sync::Arc<Made>,
    /// Clips sampled ahead ([`Out::clips_ahead`]), by path, until they are asked for.
    sampled: HashMap<String, Option<Sampled>>,
    /// Faces are painted later, all at once ([`Out::paint_faces`]).
    faces_later: bool,
    face_jobs: Vec<FaceJob>,
    /// The face pictures and their tints read so far, by path, and how each shines.
    face_bases: HashMap<String, Option<std::sync::Arc<FaceBase>>>,
    egts: HashMap<String, Option<std::sync::Arc<fnv_actor::facegen::Egt>>>,
    /// The mean colours of the skin pictures read so far, and the tones made of them.
    means: HashMap<String, Option<[f32; 3]>>,
    tones: HashMap<(String, String, Vec<u64>), Option<[f32; 3]>>,
    /// Where a cooked clip came from, by cooked name (the weapon's own parts are baked from it).
    clip_paths: HashMap<String, String>,
    /// A cooked clip's length and text keys (seconds from its start), by cooked name.
    clip_keys: HashMap<String, (f32, Vec<(f32, String)>)>,
    /// A cooked clip's own speed over the ground (units a second): how far its accumulation
    /// root (`Bip01`) goes from its start to its end, over its length. The engine moves an
    /// actor at the speed of the movement clip it plays (a gecko runs 579 units a second, a
    /// deathclaw 600, a dog 333). Added to `actors/clip_speeds.txt` when this goes.
    speeds: HashMap<String, f32>,
    /// A cooked skeleton's forward length: the half depth (y) of its `BBX` bound
    /// (BSBound), what the original's melee distances leave out between two bodies
    /// (Actor::GetForwardLength @fnv 0x008be420). Added to `actors/forward.txt` when this goes.
    forward: HashMap<String, f32>,
    /// The half sizes of that bound (side, forward, up): the body others walk into. Added to
    /// `actors/bounds.txt` when this goes.
    bounds: HashMap<String, [f32; 3]>,
    /// Each cooked texture's shine (specular, environment), `actors/shine.txt`.
    shine: HashMap<String, (f32, f32)>,
    textures: HashMap<String, Option<String>>,
    /// The size each is to be kept at (`nvv_cooked::wanted`), written when this goes.
    wanted: HashMap<String, u32>,
    stats: BTreeMap<&'static str, usize>,
    /// Shapes with these textures are left out of models (the Pip-Boy's screen glow).
    skip_textures: Vec<String>,
    /// When set, only shapes with these textures are kept.
    keep_textures: Vec<String>,
    /// A texture path rewrite (from, to): the PC Pip-Boy's textures for the Xbox ones the
    /// model names.
    texture_swap: Option<(String, String)>,
    /// Face morph sets cooked so far (`faces::morph_set`), by part model, shape and size.
    face_sets: HashMap<String, Option<String>>,
    /// `actors/faces.txt`: where the head parts lie in the cooked models.
    face_lines: Vec<String>,
    /// Set in the workers of [`Out::on_helpers`]: the files they read lately, by path.
    kept: Option<HashMap<String, Option<std::sync::Arc<Vec<u8>>>>>,
    /// Those workers, kept for the next call.
    helpers: Vec<Out>,
    /// Such a worker that only measures ([`Out::positions_of`]) and cooks no face morphs.
    measuring: bool,
    /// Set (to the skeleton's path) while models are only listed for [`Out::bake_queue`].
    defer: Option<String>,
    /// Whether the models listed so name all they are made from ([`Job::named`]).
    named: bool,
    queue: Vec<Job>,
    /// What sequences change of the cooked models' looks. Added to `actors/looks.txt` when
    /// this goes.
    looks: nvv_cooked::looks::Looks,
}

/// What the helpers of one cook share ([`Out::made`]).
#[derive(Default)]
struct Made {
    clips: nvv_cook::shared::Memo<String, Option<Sampled>>,
    /// The weapons', loose things' and effects' models ([`weapon::model_swapped`]).
    models: nvv_cook::shared::Memo<String, Result<weapon::Made, String>>,
    /// The motions of a weapon's own parts.
    motions: nvv_cook::shared::Memo<String, Option<String>>,
}

/// An animation file sampled for a skeleton.
#[derive(Clone)]
struct Sampled {
    name: String,
    /// Until it is written.
    file: Option<AnimFile>,
    len: f32,
    keys: Vec<(f32, String)>,
    speed: Option<f32>,
}

/// Tells a skeleton from the others: its bones and how they stand.
fn mark(sk: &Skeleton) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    for b in &sk.bones {
        (&b.name, b.parent).hash(&mut h);
        let p = pose_of(&b.local);
        p.t.iter().chain(&p.q).chain([&p.s]).for_each(|v| v.to_bits().hash(&mut h));
    }
    h.finish()
}

/// The clip `c` sampled for `sk`; none when it can not be read or moves none of its bones.
fn sample_clip(vfs: &nvv_cook::Vfs, schema: &fnv_nif::schema::Schema, c: &str, sk: &Skeleton) -> Option<Sampled> {
    let Some(bytes) = vfs.read(c) else { return None };
    let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(schema)) else { return None };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, schema);
    let Some(seq) = fnv_nif::anim::sequences(&file, &dec).into_iter().next() else { return None };
    let mut bones = Vec::new();
    let mut tracks = Vec::new();
    for t in &seq.tracks {
        let (Some(n), fnv_nif::anim::TrackData::Transform(tt)) = (&t.node_name, &t.data) else { continue };
        if let Some(&b) = sk.by_name.get(n) {
            if !bones.contains(&(b as u16)) {
                bones.push(b as u16);
                tracks.push(tt.clone());
            }
        }
    }
    if bones.is_empty() {
        return None;
    }
    // The accumulation root (`Bip01`) carries the actor's own motion, which the actor's
    // placement replaces: while a clip that keys its `NonAccum` child plays, the root
    // stays at the actor's origin (identity). Its `NonAccum` track holds the height the
    // bind pose gives the root, so keeping the root's bind put Easy Pete 66 units up.
    let n_tracks = tracks.len();
    if let Some(&r) = seq.accum_root_name.as_deref().and_then(|n| sk.by_name.get(n)) {
        let nonaccum = format!("{} NonAccum", sk.bones[r].name);
        if sk.by_name.get(&nonaccum).is_some_and(|&b| bones.contains(&(b as u16))) && !bones.contains(&(r as u16)) {
            bones.push(r as u16);
        }
    }
    let len = (seq.stop_time - seq.start_time).max(0.0);
    // Preserve the actual reload duration and last key. 15 Hz
    // rounding could cut the end off a 30 Hz insert or closing motion.
    let low = c.to_ascii_lowercase();
    // The player's own shots too: a kick is over in two or three frames of 30, which
    // 15 a second blunted. Under a name of its own (`|30`): people's clips keep theirs.
    let shot = low.contains(r"\_1stperson\") && low.contains("attack");
    let reload = (low.contains("reload") || shot) && len.is_finite() && len > 0.001;
    let rate = if reload { 30.0 } else { FPS };
    if !len.is_finite() || len * rate > 65534.0 { return None; }
    let n = ((len * rate).round() as usize).max(1) + 1;
    let fps = if reload { (n - 1) as f32 / len } else { FPS };
    let mut frames = Vec::with_capacity(n);
    for f in 0..n {
        let t = if reload && f + 1 == n { seq.stop_time } else { seq.start_time + (f as f32 / fps).min(len) };
        frames.push(
            bones
                .iter()
                .enumerate()
                .map(|(k, &b)| {
                    let bind = pose_of(&sk.bones[b as usize].local);
                    match tracks.get(k).filter(|_| k < n_tracks) {
                        Some(tt) => Pose { t: tt.translation.sample(t).unwrap_or(bind.t), q: tt.rotation_at(t).unwrap_or(bind.q), s: bind.s },
                        None => Pose::IDENTITY,
                    }
                })
                .collect(),
        );
    }
    let name = format!("{}.nvk", if shot { short_hash(&format!("{c}|30")) } else { short_hash(c) });
    let file = Some(AnimFile { fps, bones, frames: frames.into() });
    let root = seq.tracks.iter().find(|t| t.node_name.is_some() && t.node_name == seq.accum_root_name).and_then(|t| match &t.data {
        fnv_nif::anim::TrackData::Transform(tt) => {
            let (a, b) = (tt.translation.sample(seq.start_time)?, tt.translation.sample(seq.stop_time)?);
            Some((b[0] - a[0]).hypot(b[1] - a[1]))
        }
        _ => None,
    });
    let speed = root.filter(|d| *d > 1.0 && len > 0.01).map(|d| d / len);
    let keys = seq.text_keys.iter().map(|(t, k)| ((t - seq.start_time).clamp(0.0, len), k.clone())).collect();
    Some(Sampled { name, file, len, keys, speed })
}

impl Drop for Out {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            packing::done();
        }
        nvv_cooked::wanted::add(&self.dir, &self.wanted).expect("the textures' sizes");
        // (Clips never cooked, of a creature's folder that has more, are left out as the parts are joined.)
        use nvv_cooked::lists;
        let lines = |mut l: Vec<String>| {
            l.sort();
            l.concat()
        };
        let looks = if self.looks.is_empty() { String::new() } else { self.looks.write() };
        for (file, text) in [
            (lists::LOOKS, looks),
            ("actors/clip_speeds.txt", lines(self.speeds.iter().map(|(n, v)| format!("{n} {v:.1}\n")).collect())),
            ("actors/forward.txt", lines(self.forward.iter().map(|(n, v)| format!("{n} {v:.2}\n")).collect())),
            ("actors/bounds.txt", lines(self.bounds.iter().map(|(n, [x, y, z])| format!("{n} {x:.2} {y:.2} {z:.2}\n")).collect())),
            (lists::SHINE, lines(self.shine.iter().map(|(n, (s, e))| format!("{} {s:.3} {e:.3}\n", n.trim_end_matches(".dds"))).collect())),
        ] {
            if !text.is_empty() {
                lists::add(&self.dir, file, &text).expect("the cook's lists");
            }
        }
    }
}

impl Out {
    fn new(dir: PathBuf, vfs: nvv_cook::Vfs, schema: impl Into<std::sync::Arc<fnv_nif::schema::Schema>>) -> Out {
        Out {
            dir,
            vfs,
            schema: schema.into(),
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            weapon_rigs: HashMap::new(),
            made: Default::default(),
            sampled: HashMap::new(),
            faces_later: false,
            face_jobs: Vec::new(),
            face_bases: HashMap::new(),
            egts: HashMap::new(),
            means: HashMap::new(),
            tones: HashMap::new(),
            clip_paths: HashMap::new(),
            clip_keys: HashMap::new(),
            speeds: HashMap::new(),
            forward: HashMap::new(),
            bounds: HashMap::new(),
            shine: HashMap::new(),
            textures: HashMap::new(),
            wanted: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
            kept: None,
            helpers: Vec::new(),
            measuring: false,
            defer: None,
            named: true,
            queue: Vec::new(),
            looks: Default::default(),
        }
    }

    /// A model part's file.
    fn part_file(&mut self, path: &str) -> Option<std::sync::Arc<Vec<u8>>> {
        let Some(kept) = self.kept.as_mut() else { return self.vfs.read(path).map(std::sync::Arc::new) };
        if let Some(b) = kept.get(path) {
            return b.clone();
        }
        if kept.len() >= 128 {
            kept.clear();
        }
        let b = self.vfs.read(path).map(std::sync::Arc::new);
        kept.insert(path.to_string(), b.clone());
        b
    }

    /// Samples and writes these clips (each that [`Out::clip`] is asked for next) on many threads.
    fn clips_ahead(&mut self, clips: &[(String, Skeleton)]) {
        let made = self.on_helpers(clips, |h, (c, sk)| h.sample(c, sk));
        self.sampled.extend(clips.iter().map(|(c, _)| c.clone()).zip(made));
    }

    /// Runs `job` on every item on many threads, each with an `Out` of its own; the results
    /// in the items' order.
    fn on_helpers<T: Sync, R: Send>(&mut self, items: &[T], job: impl Fn(&mut Out, &T) -> R + Sync) -> Vec<R> {
        let n = nvv_cook::shared::threads().min(items.len());
        while self.helpers.len() < n {
            let mut h = Out::new(self.dir.clone(), self.vfs.reopen(), self.schema.clone());
            h.made = self.made.clone();
            self.helpers.push(h);
        }
        let mut helpers = std::mem::take(&mut self.helpers);
        for h in &mut helpers[..n] {
            h.textures.clone_from(&self.textures);
            h.skip_textures.clone_from(&self.skip_textures);
            h.keep_textures.clone_from(&self.keep_textures);
            h.texture_swap.clone_from(&self.texture_swap);
            h.kept = Some(HashMap::new());
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
            let running: Vec<_> = helpers[..n]
                .iter_mut()
                .map(|h| {
                    let (next, job) = (&next, &job);
                    s.spawn(move || {
                        let mut mine = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(item) = items.get(i) else { return mine };
                            mine.push((i, job(h, item)));
                        }
                    })
                })
                .collect();
            running.into_iter().flat_map(|r| r.join().expect("cook worker")).collect()
        });
        self.helpers = helpers;
        done.sort_by_key(|(i, _)| *i);
        done.into_iter().map(|(_, r)| r).collect()
    }

    /// The vertex positions (x, y, z, batch after batch) of the model [`Out::model`] would cook
    /// of these, without writing one. The creator compares hundreds of shapes of each face this
    /// way.
    pub(crate) fn positions_of(&mut self, sk: &Skeleton, hat: bool, parts: &[PartSpec], skin: &Skin) -> Option<Vec<f32>> {
        self.measuring = true;
        let shapes = self.shapes(sk, parts, hat, Some(skin));
        let at = shapes.map(|s| positions(&self.model_file(sk, &s).file));
        self.measuring = false;
        at
    }

    /// Bakes the models listed while `defer` was set. Their names were given out already;
    /// the ones that had nothing to draw come back.
    fn bake_queue(&mut self) -> HashSet<String> {
        self.defer = None;
        let jobs = std::mem::take(&mut self.queue);
        let skeletons = std::mem::take(&mut self.skeletons);
        // Cooking mods: the models the plain game's cook has already.
        let before = nvv_cook::over::over().map(|o| (o, faces::listed(&o.base)));
        let baked = self.on_helpers(&jobs, |h, j| {
            if let Some((o, faces)) = before.as_ref().filter(|(o, _)| stands(o, j)) {
                let _ = o;
                return Some(faces.get(&model_name(&j.key)).cloned().unwrap_or_default());
            }
            let sk = skeletons.get(&j.skeleton).and_then(|s| s.as_ref())?;
            let name = match h.shapes(&sk.1, &j.parts, j.hat, j.skin.as_ref()) {
                Some(shapes) => h.write_model(&j.key, &sk.1, &shapes),
                None => None,
            };
            name.map(|_| std::mem::take(&mut h.face_lines))
        });
        self.skeletons = skeletons;
        for h in &mut self.helpers {
            for (k, n) in std::mem::take(&mut h.stats) {
                *self.stats.entry(k).or_default() += n;
            }
            self.textures.extend(h.textures.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let mut empty = HashSet::new();
        for (j, lines) in jobs.iter().zip(baked) {
            match lines {
                Some(l) => self.face_lines.extend(l),
                None => {
                    self.models.insert(j.key.clone(), None);
                    empty.insert(model_name(&j.key));
                }
            }
        }
        empty
    }

    /// When the weapon reaches the hand in equip clip `clip` (its `Attach` key, else its
    /// first `prn:` key naming the right hand, else its start) or leaves it in unequip clip
    /// `clip` (its `Detach` key, else its first `prn:` key naming another bone, else its
    /// end) [observed by NVForever: docs/spec-notes/actors.md, the stance clips' keys].
    /// A melee swing clip's `Hit` key (the strike) and its `a:` key (when the next swing
    /// may cut in, and what it names: `a:L`, `a:R`, `a:7`, blank), seconds from its start
    /// [NVForever `fnv_combat::melee`: the keys of the `h2h`, `1hm`, `2hm` clips].
    fn swing_keys(&self, clip: &str) -> (Option<f32>, Option<(f32, String)>) {
        let Some((_, keys)) = self.clip_keys.get(clip) else { return (None, None) };
        let hit = keys.iter().find(|(_, k)| k.trim().eq_ignore_ascii_case("hit")).map(|(t, _)| *t);
        let chain = keys.iter().find_map(|(t, k)| {
            let k = k.trim();
            k.get(..2).filter(|p| p.eq_ignore_ascii_case("a:")).map(|_| (*t, k[2..].trim().to_string()))
        });
        (hit, chain)
    }

    /// When a throw's clip lets go of what is thrown (its `Release` key).
    fn release_key(&self, clip: &str) -> Option<f32> {
        self.clip_keys.get(clip)?.1.iter().find(|(_, k)| k.lines().any(|s| s.trim().eq_ignore_ascii_case("release"))).map(|(t, _)| *t)
    }

    fn spin_up_key(&self, clip: &str) -> Option<f32> {
        let (_, keys) = self.clip_keys.get(clip)?;
        let has_loop = keys.iter().any(|(_, k)| k.trim().eq_ignore_ascii_case("loop"));
        if !has_loop {
            return None;
        }
        keys.iter().find(|(_, k)| k.trim().eq_ignore_ascii_case("fire")).map(|(t, _)| *t)
    }

    fn reload_hit_key(&self, clip: &str) -> Option<f32> {
        let (len, keys) = self.clip_keys.get(clip)?;
        keys.iter().find(|(_, k)| k.trim().eq_ignore_ascii_case("hit")).map(|(t, _)| *t).filter(|t| *t > 0.01 && *t < *len)
    }

    fn clip_sound_keys(&self, clip: &str) -> Vec<(f32, String)> {
        let Some((_, keys)) = self.clip_keys.get(clip) else { return Vec::new() };
        keys.iter()
            .filter_map(|(t, k)| {
                let s = k.trim();
                let name = s.get(..6).filter(|p| p.eq_ignore_ascii_case("sound:")).map(|_| s[6..].trim())?;
                (!name.is_empty()).then(|| (*t, name.to_string()))
            })
            .collect()
    }

    fn weapon_key(&self, clip: &str, equip: bool) -> Option<f32> {
        let (len, keys) = self.clip_keys.get(clip)?;
        let key = |k: &str| k.trim().to_ascii_lowercase();
        let named = keys.iter().find(|(_, k)| key(k) == if equip { "attach" } else { "detach" }).map(|(t, _)| *t);
        let prn = keys
            .iter()
            .find(|(_, k)| {
                let k = key(k);
                k.strip_prefix("prn:").is_some_and(|b| b.trim().starts_with("bip01 r hand") == equip)
            })
            .map(|(t, _)| *t);
        Some(named.or(prn).unwrap_or(if equip { 0.0 } else { *len }))
    }

    pub(crate) fn bump(&mut self, k: &'static str) {
        *self.stats.entry(k).or_default() += 1;
    }

    pub(crate) fn write(&self, sub: &str, name: &str, bytes: &[u8]) {
        let p = self.dir.join(fmt::ACTOR_DIR).join(sub);
        std::fs::create_dir_all(&p).expect("actor folder");
        nvv_cook::over::write_whole(&p.join(name), bytes).expect("actor file");
    }

    /// Has a file packed and written by a worker (`packing`): not at all when mods are cooked
    /// and it is as the plain game's.
    pub(crate) fn write_packed(&self, sub: &'static str, name: &str, file: impl packing::Packed) {
        let name = name.to_string();
        packing::write(self.dir.join(fmt::ACTOR_DIR).join(sub).join(&name), move || {
            let was = nvv_cook::over::over().and_then(|o| nvv_cooked::texpak::read_actor_file(&o.base, sub, &name));
            match was {
                Some(was) => file.over(&was),
                None => Some(file.packed()),
            }
        });
    }

    /// The clip `c` sampled for `sk`, and written.
    fn sample(&self, c: &str, sk: &Skeleton) -> Option<Sampled> {
        self.made.clips.get(format!("{c}|{}", mark(sk)), || {
            let mut m = sample_clip(&self.vfs, &self.schema, c, sk)?;
            if let Some(file) = m.file.take() {
                self.write_packed("anims", &m.name, file);
            }
            Some(m)
        })
    }

    fn texture(&mut self, path: &str) -> Option<String> {
        if let Some(k) = self.textures.get(path) {
            return k.clone();
        }
        // The Pip-Boy's own textures whole: the STATS, ITEMS and DATA printed by its buttons
        // could not be read with two levels dropped (2026-11-28).
        let lower = path.to_ascii_lowercase();
        let bytes = self.vfs.read(path);
        // A Securitron's screen faces (256 px, `creatures\securitron\victor_neutral.dds` …)
        // whole: two levels dropped left a 64 px smudge of Victor's face (the player's
        // report, 2026-11-29); the body's 1024 px textures still drop theirs.
        let width = bytes.as_ref().filter(|b| b.len() >= 20).map_or(0, |b| u32::from_le_bytes([b[16], b[17], b[18], b[19]]));
        let screen = lower.contains("securitron") && width > 0 && width <= 256;
        // The ending's slides (`textures\interface\...`) fill the screen: whole too.
        let slide = lower.contains("\\interface\\");
        // The hands in view all the time: 512 px.
        // The Reflectron fills the screen: 1024 px.
        let machine = lower.contains("\\terminals\\nv_reflectron");
        // Weapons whole: the gun in hand fills a quarter of the
        // screen, and its 256 px texture dropped to 64 px read as a dark smudge (the
        // player's report, 2026-12-15). Heads, eyes and hair one level more than the rest of
        // a body: a face is looked at from a step away in talks.
        let weapon = lower.contains("\\weapons\\");
        // A decal's picture holds four marks, each looked at from a step away.
        let decal = lower.contains("\\decals\\");
        let face = ["\\characters\\head", "\\characters\\eyes", "\\characters\\hair", "\\facemods\\"].iter().any(|d| lower.contains(d));
        let skip = if lower.contains("pipboy3000") || screen || slide || weapon || machine && width <= 1024 {
            0
        } else if face || decal {
            FACE_SKIP_MIPS
        } else if machine || lower.ends_with("_1st.dds") {
            1
        } else {
            SKIP_MIPS
        };
        let name = bytes.and_then(|b| nvv_cook::keep_texture(&mut self.vfs, &self.dir, path, b)).map(|(name, side)| {
            // 1024 px at most: the gun in hand (`1stperson*.dds`), as the PC game shows it.
            self.wanted.insert(name.clone(), (side >> skip).min(1024));
            name
        });
        if name.is_none() {
            self.bump("textures missing");
        }
        if let Some(n) = &name {
            self.note_shine(n, path);
        }
        self.textures.insert(path.to_string(), name.clone());
        name
    }

    /// Cooked skeleton file name and the skeleton.
    fn skeleton(&mut self, path: &str) -> Option<(String, Skeleton)> {
        if let Some(s) = self.skeletons.get(path) {
            return s.clone();
        }
        let bytes = self.vfs.read(path);
        let r = bytes.as_ref().and_then(|b| skeleton(b, &self.schema).ok()).map(|sk| {
            let name = format!("{}.nvb", short_hash(path));
            let file = SkeletonFile {
                bones: sk.bones.iter().map(|b| SkeletonBone { name: b.name.clone(), parent: b.parent.map(|p| p as u16), bind: pose_of(&b.local) }).collect(),
            };
            self.write_packed("skeletons", &name, file);
            (name, sk)
        });
        if let (Some(b), Some((name, _))) = (&bytes, &r) {
            if let Some(half) = bbx(b, &self.schema) {
                self.forward.insert(name.clone(), half[1]);
                self.bounds.insert(name.clone(), half);
            }
        }
        // Its ragdoll beside it (the bodies and joints the dead fall with).
        if let (Some(b), Some((name, sk))) = (&bytes, &r) {
            match ragdoll::cook(b, &self.schema, sk) {
                Some((text, bodies, joints)) => {
                    self.write("ragdolls", &name.replace(".nvb", ".txt"), text.as_bytes());
                    self.bump("ragdolls");
                    if std::env::var("NVV_DEBUG_RAGDOLL").is_ok() {
                        eprintln!("ragdoll {path}: {bodies} bodies, {joints} joints");
                    }
                }
                None => self.bump("skeletons without a ragdoll"),
            }
        }
        if r.is_none() {
            self.bump("skeletons missing");
        }
        self.skeletons.insert(path.to_string(), r.clone());
        r
    }

    /// Notes how much cooked texture `name` shines, from the maps beside `diffuse`.
    fn note_shine(&mut self, name: &str, diffuse: &str) {
        let normal = nvv_cook::relief::normal_paths(diffuse).find_map(|p| self.vfs.read(&p));
        let mask = nvv_cook::relief::mask_path(diffuse).and_then(|p| self.vfs.read(&p));
        if let Some(s) = nvv_cook::relief::shine(normal.as_deref(), mask.as_deref()) {
            self.shine.insert(name.to_string(), s);
        }
    }

    /// The idle clip of a skeleton folder, sampled (cooked file name).
    fn idle(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        self.clip(&folder, "idle", &[format!("{folder}\\locomotion\\mtidle.kf"), format!("{folder}\\mtidle.kf")], sk)
    }

    /// The clip a skeleton's creatures die with, when it changes how they look
    /// (`looks::of_folder`): the original plays its `Death` group as they fall, and the
    /// ragdoll takes the bones. The weapon types' clips say the same; the plain one first.
    fn death(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        if !folder.contains("\\creatures\\") {
            return None;
        }
        let known = looks::of_folder(self, &folder);
        let start = format!("{folder}\\");
        let mut files: Vec<String> = self.vfs.list(&start).into_iter().filter(|p| p.ends_with(looks::DEATH) && !p[start.len()..].contains('\\') && known.iter().any(|(n, _)| *n == format!("{}.nvk", short_hash(p)))).collect();
        files.sort_by_key(|p| (!matches!(&p[start.len()..], "mtdeath.kf" | "death.kf"), p.clone()));
        if files.is_empty() { None } else { self.clip(&folder, "death", &files, sk) }
    }

    /// Running: the fast forward clip, else the forward one.
    fn run(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        if let Some(known) = self.anims.get(&format!("{folder}|run")) {
            return known.clone();
        }
        let c = [
            "locomotion\\male\\mtfastforward.kf",
            "locomotion\\mtfastforward.kf",
            "mtfastforward.kf",
            "locomotion\\male\\mtforward.kf",
            "locomotion\\mtforward.kf",
            "mtforward.kf",
        ]
        .map(|f| format!("{folder}\\{f}"));
        let mut c = c.to_vec();
        c.extend(self.by_sequence(&folder, &["fastforward", "forward"]));
        self.clip(&folder, "run", &c, sk)
    }

    /// Walking: the forward clip (what an actor's AI package walks it with).
    fn walk(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        if let Some(known) = self.anims.get(&format!("{folder}|walk")) {
            return known.clone();
        }
        let c = ["locomotion\\male\\mtforward.kf", "locomotion\\mtforward.kf", "mtforward.kf", "locomotion\\forward.kf", "forward.kf"].map(|f| format!("{folder}\\{f}"));
        let mut c = c.to_vec();
        c.extend(self.by_sequence(&folder, &["forward"]));
        self.clip(&folder, "walk", &c, sk)
    }

    /// The limping clips of a skeleton's folder, `<folder>\locomotion\hurt\`: its walk
    /// (`Forward`) and run (`FastForward`), sampled. A file's move is read from its stem,
    /// else its sequence's name, by NVForever's rule (`fnv_actor::locomotion::hurt_move`;
    /// docs/spec-notes/actors.md §8.11: `mtforward_hurt.kf`, the brahmin's
    /// `mt forwardforward_hurt.kf` by its sequence `Forward_Hurt`); the first file in name
    /// order wins. None for a move the folder has no clip for (the actor keeps its usual
    /// clip).
    fn hurt(&mut self, skeleton_path: &str, sk: &Skeleton) -> fmt::HurtClips {
        use fnv_actor::locomotion::{hurt_move, Move, HURT_FOLDER};
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        let memo = |kind: &str| format!("{folder}|{kind}");
        if let (Some(walk), Some(run)) = (self.anims.get(&memo("hurt walk")), self.anims.get(&memo("hurt run"))) {
            return fmt::HurtClips { walk: walk.clone(), run: run.clone() };
        }
        let dir = format!("{folder}\\{HURT_FOLDER}\\");
        let mut files: Vec<String> = self.vfs.list(&dir).into_iter().filter(|p| p.len() > dir.len() && !p[dir.len()..].contains('\\') && p.ends_with(".kf")).collect();
        files.sort();
        let mut moves: Vec<(Move, String)> = Vec::new();
        for p in files {
            let stem = &p[dir.len()..p.len() - 3];
            let mv = match hurt_move(stem, None) {
                Some(m) => Some(m),
                None => {
                    let seq = self.vfs.read(&p).and_then(|bytes| {
                        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)).ok()?;
                        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
                        let name = fnv_nif::anim::sequences(&file, &dec).into_iter().next().and_then(|q| q.name);
                        name
                    });
                    hurt_move(stem, seq.as_deref())
                }
            };
            if let Some(m) = mv {
                moves.push((m, p.clone()));
            }
        }
        let of = |m: Move| moves.iter().filter(|(k, _)| *k == m).map(|(_, p)| p.clone()).collect::<Vec<String>>();
        let (walks, runs) = (of(Move::Forward), of(Move::FastForward));
        let walk = self.clip(&folder, "hurt walk", &walks, sk);
        let run = self.clip(&folder, "hurt run", &runs, sk);
        fmt::HurtClips { walk, run }
    }

    /// The movement clips of a skeleton's folder (and its `locomotion` folder) known by the
    /// name of the sequence inside, `names` in order, when none has the usual file name: the
    /// engine finds an animation group by its sequence's name, not the file's, and the
    /// nightstalker's files are `mtfoward.kf` and `mtfastfoward.kf` (so all 93 stood still),
    /// the Wild Wasteland aliens' `forwardwalk.kf` and `fastforward.kf`.
    fn by_sequence(&mut self, folder: &str, names: &[&str]) -> Vec<String> {
        // (`Forward` in `mtforward.kf`: the file adds the "mt" of its movement type.)
        let usual = names.iter().any(|n| ["", "locomotion\\", "locomotion\\male\\"].iter().any(|d| self.vfs.read(&format!("{folder}\\{d}mt{n}.kf")).is_some()));
        if usual {
            return Vec::new();
        }
        let mut found: Vec<(usize, String)> = Vec::new();
        for dir in [format!("{folder}\\"), format!("{folder}\\locomotion\\")] {
            for p in self.vfs.list(&dir) {
                let rest = &p[dir.len()..];
                if rest.contains('\\') || !rest.ends_with(".kf") {
                    continue;
                }
                let Some(bytes) = self.vfs.read(&p) else { continue };
                let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)) else { continue };
                let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
                let Some(seq) = fnv_nif::anim::sequences(&file, &dec).into_iter().next().and_then(|q| q.name) else { continue };
                if let Some(k) = names.iter().position(|n| seq.eq_ignore_ascii_case(n)) {
                    found.push((k, p));
                }
            }
        }
        found.sort();
        found.into_iter().map(|(_, p)| p).collect()
    }

    /// Attacking: the first `attack*.kf` (or `h2hattack*.kf`) directly in the folder.
    fn attack(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        if let Some(known) = self.anims.get(&format!("{folder}|attack")) {
            return known.clone();
        }
        let prefix = format!("{folder}\\");
        let found: Vec<String> = self
            .vfs
            .list(&prefix)
            .into_iter()
            .filter(|p| {
                let rest = &p[prefix.len()..];
                !rest.contains('\\') && rest.ends_with(".kf") && (rest.starts_with("attack") || rest.starts_with("h2hattack"))
            })
            .collect();
        self.clip(&folder, "attack", &found, sk)
    }

    /// The first readable clip of `candidates` that moves the skeleton, sampled (cooked file
    /// name); remembered per folder and kind.
    fn clip(&mut self, folder: &str, kind: &str, candidates: &[String], sk: &Skeleton) -> Option<String> {
        let memo = format!("{folder}|{kind}");
        if let Some(a) = self.anims.get(&memo) {
            return a.clone();
        }
        let mut result = None;
        for c in candidates {
            let made = match self.sampled.remove(c) {
                Some(ahead) => ahead,
                None => self.sample(c, sk),
            };
            let Some(m) = made else { continue };
            self.clip_paths.insert(m.name.clone(), c.clone());
            if let Some(v) = m.speed {
                self.speeds.insert(m.name.clone(), v);
            }
            self.clip_keys.insert(m.name.clone(), (m.len, m.keys));
            result = Some(m.name);
            break;
        }
        if result.is_none() {
            self.bump(match kind {
                "idle" => "idle clips missing",
                "run" => "run clips missing",
                "walk" => "walk clips missing",
                k if k.starts_with("idle:") => "idle tree clips missing",
                k if k.starts_with("hurt") => "limping clips missing (the usual ones kept)",
                _ => "attack clips missing",
            });
        }
        self.anims.insert(memo, result.clone());
        result
    }

    /// Cooks one appearance's model (once per distinct set of parts).
    fn model(&mut self, key: &str, sk: &Skeleton, parts: &[PartSpec], hat: bool, skin: Option<&Skin>) -> Option<String> {
        if let Some(m) = self.models.get(key) {
            return m.clone();
        }
        if let Some(skeleton) = &self.defer {
            let name = model_name(key);
            self.queue.push(Job { key: key.to_string(), skeleton: skeleton.clone(), parts: parts.to_vec(), hat, skin: skin.cloned(), named: self.named });
            self.models.insert(key.to_string(), Some(name.clone()));
            return Some(name);
        }
        match self.shapes(sk, parts, hat, skin) {
            Some(shapes) => self.write_model(key, sk, &shapes),
            None => {
                self.models.insert(key.to_string(), None);
                None
            }
        }
    }

    /// The shapes of one appearance in the skeleton's bind pose; None when nothing is left.
    fn shapes(&mut self, sk: &Skeleton, parts: &[PartSpec], hat: bool, skin: Option<&Skin>) -> Option<Vec<ActorShape>> {
        let mut shapes: Vec<ActorShape> = Vec::new();
        let face = skin.and_then(|s| s.shape.clone());
        for PartSpec { model, texture, tint, skin_mul, filter, swaps } in parts {
            let Some(bytes) = self.part_file(model) else {
                self.bump("part models missing");
                continue;
            };
            // The NPC's FaceGen shape on every part with an `.egm` (the head, eyes, mouth,
            // teeth, beards, brows, hats; the hair models one per shape), as NVForever's
            // `FaceGenCache::morph`: the model's `.egm` fits a shape it covers (all of it
            // when the model has more than one), else the shape's own.
            let shaped = face.as_ref().map(|f| {
                let whole = self.egm(&sibling(model, "egm"));
                (f.clone(), whole)
            });
            let mut fitted = 0usize;
            let mut morph = |name: &str, shapes_in_file: usize, pos: &mut [[f32; 3]]| {
                let Some((f, whole)) = shaped.as_ref() else { return };
                let n = pos.len();
                let egm = match whole {
                    Some(e) if n <= e.vertices && (shapes_in_file == 1 || n == e.vertices) => Some(e.clone()),
                    Some(_) => None,
                    None => egm_cached(&mut self.vfs, &shape_sibling(model, name, "egm")).filter(|e| e.vertices == n),
                };
                if let Some(e) = egm {
                    e.apply(pos, &f.fggs, &f.fgga);
                    fitted += 1;
                }
            };
            // Only an NPC has a skin (race, FaceGen): without one the parts are a creature's
            // (and the Pip-Boy's, whose rigid parts name their own bone).
            let read = part_shapes_framed(&bytes, &self.schema, sk, hat, texture.as_deref(), swaps, skin.is_none(), &mut morph);
            for _ in 0..fitted {
                self.bump("FaceGen shapes morphed");
            }
            match read {
                Ok((mut s, dropped)) => {
                    for _ in 0..dropped {
                        self.bump("shapes with bones the skeleton lacks");
                    }
                    if let Some(keep) = filter {
                        s.retain(|sh| keep(&sh.name));
                    }
                    for sh in s.iter_mut() {
                        sh.source = model.clone();
                    }
                    if let Some(c) = tint {
                        // Only the hair-shader shapes (NVForever: the hair model's, the
                        // head parts' beards and brows).
                        for sh in s.iter_mut().filter(|sh| sh.hair) {
                            for v in sh.colors.iter_mut() {
                                // Hair colour: texture × 2 × HCLR [hypothesis: NVForever actors.md §3].
                                for k in 0..3 {
                                    v[k] = ((v[k] as u32 * c[k] as u32 * 2) / 255).min(255) as u8;
                                }
                            }
                        }
                    }
                    // The part's skin tone goes on its skin shapes when it has any (the race
                    // upper body's underwear keeps its own colour), else on every shape.
                    let any_skin = s.iter().any(|x| x.skin_shader);
                    for sh in s.iter_mut() {
                        // Skin shapes of worn models take the race's skin textures (NVForever
                        // `worn_skin`), and the actor's skin tone with them.
                        let mut mul = if sh.skin_shader || !any_skin { *skin_mul } else { None };
                        if let (Some(sk_info), Some(t)) = (skin, sh.texture.clone()) {
                            match skin_on(texture.as_deref(), &t) {
                                Some(fnv_actor::resolve::WornSkin::Body) if sk_info.body_texture.is_some() => {
                                    sh.skin = 1;
                                    sh.texture = sk_info.body_texture.clone();
                                    mul = sk_info.body_mul;
                                }
                                Some(fnv_actor::resolve::WornSkin::Hand) if sk_info.hand_texture.is_some() => {
                                    sh.skin = 2;
                                    // The first-person hands name a picture made for the view
                                    // (`handmale_1st.dds`, 16 times the texels of
                                    // `handmale.dds`): the race's own such, where it has one.
                                    let near = t.to_ascii_lowercase().ends_with("_1st.dds").then(|| {
                                        let hand = sk_info.hand_texture.as_ref()?;
                                        let own = format!("{}_1st.dds", hand.get(..hand.len().checked_sub(4)?)?);
                                        self.vfs.read(&own).is_some().then_some(own)
                                    }).flatten();
                                    sh.texture = near.or_else(|| sk_info.hand_texture.clone());
                                    mul = sk_info.hand_mul;
                                }
                                _ => {}
                            }
                        }
                        if let Some(m) = mul {
                            for v in sh.colors.iter_mut() {
                                for k in 0..3 {
                                    v[k] = (v[k] as f32 * m[k]).round().clamp(0.0, 255.0) as u8;
                                }
                            }
                        }
                    }
                    shapes.extend(s);
                }
                Err(_) => self.bump("part models unreadable"),
            }
        }
        // A creature's own clips change the look of its shapes (the faces on Mr House's screen).
        if let (None, Some(folder)) = (skin, parts.first().and_then(|p| p.model.rsplit_once('\\')).map(|(f, _)| f.to_string()).filter(|f| f.contains("\\creatures\\"))) {
            let seqs = looks::of_folder(self, &folder);
            if !seqs.is_empty() {
                let clips = looks::assign(&mut shapes, &seqs, true);
                self.add_looks(clips);
            }
        }
        // The open Pip-Boy's arm: the left arm alone (its outfit's sleeves came as a pair, the
        // right one ending where its hand is left out).
        if LEFT_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            let right = |b: u16| sk.bones.get(b as usize).is_some_and(|x| {
                let n = x.name.replace('_', " ");
                n.contains(" R ") || n.contains("RUpArm")
            });
            for sh in shapes.iter_mut() {
                let side: Vec<bool> = sh.bones.iter().zip(&sh.weights).map(|(b, w)| {
                    let k = (0..4).max_by(|&i, &j| w[i].total_cmp(&w[j])).unwrap_or(0);
                    right(b[k])
                }).collect();
                let tris: Vec<u32> = sh.indices.chunks_exact(3).filter(|t| !t.iter().any(|&i| side.get(i as usize).copied().unwrap_or(false))).flatten().copied().collect();
                sh.indices = tris;
            }
            shapes.retain(|s| !s.indices.is_empty());
        }
        shapes.retain(|s| !s.texture.as_deref().is_some_and(|t| self.skip_textures.iter().any(|k| t.contains(k.as_str()))));
        if !self.keep_textures.is_empty() {
            shapes.retain(|s| s.texture.as_deref().is_some_and(|t| self.keep_textures.iter().any(|k| t.ends_with(k.as_str()))));
        }
        (!shapes.is_empty()).then_some(shapes)
    }

    /// Writes the model of `shapes` (bound to `sk`'s bones) as `actors/models/<hash of key>.nvm`.
    pub(crate) fn write_model(&mut self, key: &str, sk: &Skeleton, shapes: &[ActorShape]) -> Option<String> {
        let Model { file, parts, face_parts, looks } = self.model_file(sk, shapes);
        let name = model_name(key);
        if !looks.is_empty() {
            self.looks.models.insert(name.clone(), looks);
        }
        for (b, first, n, set) in face_parts {
            self.face_lines.push(format!("{name} {b} {first} {n} {set}"));
        }
        self.write_packed("models", &name, file);
        // The sidecar: only where something can go (a skinned body: partitions seen).
        if parts.iter().any(|b| b.iter().any(|&p| p != fmt::NO_PART)) {
            let stem = name.trim_end_matches(".nvm");
            self.write_packed("parts", &format!("{stem}.nvp"), nvv_cooked::actors::PartsFile { batches: parts });
            self.bump("models with body parts");
        }
        self.bump("models");
        self.models.insert(key.to_string(), Some(name.clone()));
        Some(name)
    }

    /// The shapes that give off light once more as that light, to be added to them (a lit
    /// window, a lamp, a plasma weapon's coils), as the cells have it (`nvv_cook`).
    fn with_glow(&mut self, shapes: &[ActorShape]) -> Vec<ActorShape> {
        let mut out = shapes.to_vec();
        if self.texture_swap.is_some() {
            return out;
        }
        for s in shapes {
            // Lit by a sequence: at full white, coloured as it is drawn.
            if let (Some(path), Some(glow), Some(look)) = (&s.texture, &s.whole_glow, &s.look_glow) {
                let cut = match s.alpha {
                    Some(Alpha::Test(t)) => Some(t),
                    Some(Alpha::Blend) => Some(60),
                    _ => None,
                };
                let key = format!("{path}|glow|{:?}|{:.3?}|{cut:?}", glow.map, glow.color);
                if !self.textures.contains_key(&key) {
                    let name = self.glow_texture(&key, path, glow, cut);
                    self.textures.insert(key.clone(), name);
                }
                if self.textures[&key].is_some() {
                    self.bump("shapes that sequences light");
                    out.push(ActorShape { texture: Some(key), alpha: Some(Alpha::Add), unlit: true, glow: None, look: Some(look.clone()), look_glow: None, ..s.clone() });
                }
                continue;
            }
            let (Some(path), Some(glow), false) = (&s.texture, &s.glow, s.unlit || s.cap || s.skin != 0 || s.alpha.is_some_and(|a| a.blended())) else { continue };
            let cut = if let Some(Alpha::Test(t)) = s.alpha { Some(t) } else { None };
            let key = format!("{path}|glow|{:?}|{:.3?}|{cut:?}", glow.map, glow.color);
            if !self.textures.contains_key(&key) {
                let name = self.glow_texture(&key, path, glow, cut);
                self.textures.insert(key.clone(), name);
            }
            if self.textures[&key].is_some() {
                self.bump("shapes that glow");
                out.push(ActorShape { texture: Some(key), alpha: Some(Alpha::Add), unlit: true, glow: None, ..s.clone() });
            }
        }
        out
    }

    fn glow_texture(&mut self, key: &str, path: &str, glow: &nvv_mesh::Glow, cut: Option<u8>) -> Option<String> {
        let surface = self.vfs.read(path)?;
        // A glow map that is named but missing: none of it glows.
        let map = match &glow.map {
            Some(m) => Some(self.vfs.read(m)?),
            None => None,
        };
        let bytes = nvv_cook::relief::glow(&surface, map.as_deref(), glow.color, cut)?;
        let h = fnv_dds::DdsHeader::parse(&bytes).ok()?;
        let name = nvv_cook::hash_name(key);
        let p = nvv_cooked::texture_path(&self.dir, &name);
        std::fs::create_dir_all(p.parent()?).ok()?;
        std::fs::write(p, bytes).ok()?;
        self.wanted.insert(name.clone(), h.width.max(h.height).min(128));
        Some(name)
    }

    /// The sequences' tracks of what they show, kept with the rest (`actors/looks.txt`).
    pub(crate) fn add_looks(&mut self, clips: HashMap<String, nvv_cooked::looks::Clip>) {
        for (name, c) in clips {
            let to = self.looks.clips.entry(name).or_insert_with(|| nvv_cooked::looks::Clip { length: c.length, tracks: Vec::new() });
            for (shape, t) in c.tracks {
                to.tracks.retain(|x| x.0 != shape);
                to.tracks.push((shape, t));
            }
        }
    }

    /// The model of `shapes`, in memory.
    fn model_file(&mut self, sk: &Skeleton, shapes: &[ActorShape]) -> Model {
        let shapes = &self.with_glow(shapes)[..];
        // Palette: the skeleton bones the shapes use.
        let mut palette: Vec<u16> = Vec::new();
        let mut slot: HashMap<u16, u8> = HashMap::new();
        for s in shapes {
            for (bs, ws) in s.bones.iter().zip(&s.weights) {
                for k in 0..4 {
                    if ws[k] > 0.0 && !slot.contains_key(&bs[k]) && palette.len() < fmt::MAX_PALETTE {
                        slot.insert(bs[k], palette.len() as u8);
                        palette.push(bs[k]);
                    }
                }
            }
        }
        let mut file = ModelFile { palette, min: [f32::MAX; 3], max: [f32::MIN; 3], ..Default::default() };
        // The body part of each triangle of each batch, for the sidecar.
        let mut parts: Vec<Vec<u16>> = Vec::new();
        let mut overflow = 0usize;
        let mut tex_index: HashMap<String, u16> = HashMap::new();
        let mut batch_of: HashMap<(u16, u8, u8, Option<String>), usize> = HashMap::new();
        let mut looks: Vec<nvv_cooked::looks::Batch> = Vec::new();
        // Head parts with face morphs: (batch, first vertex, vertex count, morph set).
        let mut face_parts: Vec<(usize, usize, usize, String)> = Vec::new();
        for s in shapes {
            let swapped = s.texture.as_deref().map(|t| match &self.texture_swap {
                Some((from, to)) => t.replace(from.as_str(), to.as_str()),
                None => t.to_string(),
            });
            let tex = match swapped.as_deref().and_then(|t| self.texture(t)) {
                Some(name) => *tex_index.entry(name.clone()).or_insert_with(|| {
                    file.textures.push(name);
                    (file.textures.len() - 1) as u16
                }),
                None => u16::MAX,
            };
            let (alpha, aref) = match s.alpha.unwrap_or(Alpha::Opaque) {
                Alpha::Opaque => (0, 0),
                Alpha::Test(t) => (1, t),
                Alpha::Blend => (2, 0),
                Alpha::Add => (4, 0),
                Alpha::Multiply => (5, 0),
            };
            // A blended shape's view-angle falloff, where the cut-outs keep their edge.
            let aref = if alpha >= 2 { s.falloff.and_then(nvv_cooked::falloff::mark).unwrap_or(0) } else { aref };
            // Unlit shapes keep bit 0x10 (a Securitron's face shows with no light on it); a
            // worn model's skin shapes 0x20 (the body's) or 0x40 (the hands'): drawn in layers,
            // they take the wearer's own skin (`outfits.rs`).
            let alpha = if s.unlit { alpha | 0x10 } else { alpha };
            let alpha = match s.skin {
                1 => alpha | 0x20,
                2 => alpha | 0x40,
                _ => alpha,
            };
            // A dismemberment cap: a batch of its own, not drawn until its part is gone.
            let alpha = if s.cap { alpha | fmt::ALPHA_CAP } else { alpha };
            let n = s.positions.len();
            let key = (tex, alpha, aref, s.look.as_ref().map(|l| l.0.clone()));
            let i = match batch_of.get(&key) {
                Some(&i) if file.batches[i].vertices.len() / fmt::VERTEX_BYTES + n <= u16::MAX as usize => i,
                _ => {
                    file.batches.push(ActorBatch { texture: tex, alpha, alpha_ref: aref, vertices: Vec::new(), indices: Vec::new() });
                    parts.push(Vec::new());
                    if let Some((name, rest)) = &s.look {
                        looks.push((file.batches.len() - 1, name.clone(), *rest));
                    }
                    batch_of.insert(key, file.batches.len() - 1);
                    file.batches.len() - 1
                }
            };
            if !s.source.is_empty() && !s.cap && !self.measuring {
                let first = file.batches[i].vertices.len() / fmt::VERTEX_BYTES;
                if let Some(set) = faces::morph_set(self, &s.source, &s.name, n, sk) {
                    face_parts.push((i, first, n, set));
                }
            }
            let b = &mut file.batches[i];
            let base = (b.vertices.len() / fmt::VERTEX_BYTES) as u16;
            for v in 0..n {
                // A bone past the palette's 64 (the shader's limit) goes with its nearest
                // ancestor in the palette: slot 0 (whatever bone came first) stretched those
                // vertices across the body.
                let weights = s.weights[v];
                let mut k_in = 0usize;
                let slots = s.bones[v].map(|bn| match slot.get(&bn) {
                    Some(&k) => {
                        k_in += 1;
                        k
                    }
                    None => {
                        if weights[k_in.min(3)] > 0.0 {
                            overflow += 1;
                        }
                        k_in += 1;
                        let mut x = sk.bones.get(bn as usize).and_then(|b| b.parent);
                        let mut found = 0;
                        for _ in 0..64 {
                            match x {
                                Some(p) => {
                                    if let Some(&k) = slot.get(&(p as u16)) {
                                        found = k;
                                        break;
                                    }
                                    x = sk.bones[p].parent;
                                }
                                None => break,
                            }
                        }
                        found
                    }
                });
                fmt::pack_vertex(&mut b.vertices, s.positions[v], s.normals[v], s.uvs[v], s.colors[v], slots, s.weights[v]);
                for k in 0..3 {
                    file.min[k] = file.min[k].min(s.positions[v][k]);
                    file.max[k] = file.max[k].max(s.positions[v][k]);
                }
            }
            b.indices.extend(s.indices.iter().map(|&i| base + i as u16));
            let tris = s.indices.len() / 3;
            if s.tri_part.len() == tris {
                parts[i].extend_from_slice(&s.tri_part);
            } else {
                parts[i].extend(std::iter::repeat_n(fmt::NO_PART, tris));
            }
        }
        if overflow > 0 {
            self.bump("models past the 64-bone palette (weights moved to an ancestor)");
        }
        Model { file, parts, face_parts, looks }
    }
}

/// Models cooked now keep only the left arm's triangles (the open Pip-Boy's arm).
static LEFT_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Out {
    /// The `.egm` at `path` (parsed once).
    fn egm(&mut self, path: &str) -> Option<std::sync::Arc<fnv_actor::facegen::Egm>> {
        egm_cached(&mut self.vfs, path)
    }
}

/// FaceGen files read so far (`None`: not there).
static EGMS: std::sync::Mutex<Option<HashMap<String, Option<std::sync::Arc<fnv_actor::facegen::Egm>>>>> = std::sync::Mutex::new(None);

fn egm_cached(vfs: &mut nvv_cook::Vfs, path: &str) -> Option<std::sync::Arc<fnv_actor::facegen::Egm>> {
    let mut g = EGMS.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    map.entry(path.to_ascii_lowercase()).or_insert_with(|| vfs.read(path).and_then(|b| fnv_actor::facegen::Egm::parse(&b).ok()).map(std::sync::Arc::new)).clone()
}

/// `meshes\a\b.nif` -> `meshes\a\b.<ext>`.
pub(crate) fn sibling(model: &str, ext: &str) -> String {
    match model.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.{ext}"),
        None => format!("{model}.{ext}"),
    }
}

/// The FaceGen file of one shape of a model: `meshes\a\hairbun.nif`, shape `NoHat` ->
/// `meshes\a\hairbunnohat.<ext>` [observed by NVForever: the hair models].
fn shape_sibling(model: &str, shape: &str, ext: &str) -> String {
    let stem = model.rsplit_once('.').map_or(model, |(stem, _)| stem);
    format!("{stem}{}.{ext}", shape.to_ascii_lowercase())
}

/// An NPC's own face texture: the race's face texture (the level the cooker keeps) with
/// the FaceGen texture offset of the `.egt` beside the head model added texel by texel
/// for `fgts` (NVForever `facegen::add_offset`, which its shader adds), as a DXT1 DDS with
/// its mips in the cooked textures; returns the name the part's texture takes (a path the
/// cooker's texture table knows). The same face for the same inputs is made once.
pub(crate) fn face_texture(out: &mut Out, head_model: &str, base: &str, fgts: &[f64]) -> Option<String> {
    let mut key = format!("facegen|{head_model}|{base}");
    for v in fgts {
        key += &format!("|{:.4}", v);
    }
    // A path as the shapes' textures are written (`nvv_mesh::normalize_texture`).
    let path = format!("textures\\facegen\\{}.dds", short_hash(&key));
    if out.textures.contains_key(&path) {
        return out.textures[&path].as_ref().map(|_| path.clone());
    }
    let made = (|| {
        let egt = out.egt(&sibling(head_model, "egt"))?;
        let base_path = base;
        let base = out.face_base(base_path)?;
        let name = nvv_cook::hash_name(&key);
        if let Some(shine) = base.shine {
            out.shine.insert(name.clone(), shine);
        }
        // (The key names the head, its picture and the person's tint.)
        if nvv_cook::over::as_before(&[&sibling(head_model, "egt"), base_path]) && nvv_cook::over::has_picture(&name) {
            return Some(name);
        }
        let job = FaceJob { to: nvv_cooked::texture_path(&out.dir, &name), egt, base, fgts: fgts.to_vec() };
        if out.faces_later {
            out.face_jobs.push(job);
        } else {
            job.paint()?;
        }
        Some(name)
    })();
    if made.is_some() {
        out.bump("FaceGen face textures");
    } else {
        out.bump("FaceGen face textures not made");
    }
    out.textures.insert(path.clone(), made.clone());
    made.map(|_| path)
}

/// A head's picture at the size it is cooked, and its shine.
struct FaceBase {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    shine: Option<(f32, f32)>,
}

/// A person's face to paint: the head's picture with their own tint, written to `to`.
struct FaceJob {
    to: PathBuf,
    egt: std::sync::Arc<fnv_actor::facegen::Egt>,
    base: std::sync::Arc<FaceBase>,
    fgts: Vec<f64>,
}

impl FaceJob {
    fn paint(&self) -> Option<()> {
        let (w, h) = (self.base.width, self.base.height);
        let mut rgba = self.base.rgba.clone();
        let off = self.egt.offset(&self.fgts, &[]);
        fnv_actor::facegen::add_offset(&mut rgba, w, h, &off, self.egt.rows, self.egt.columns);
        std::fs::create_dir_all(self.to.parent()?).ok()?;
        std::fs::write(&self.to, nvv_cook::dxt::dds_dxt1(&rgba, w, h)).ok()
    }
}

impl Out {
    fn egt(&mut self, path: &str) -> Option<std::sync::Arc<fnv_actor::facegen::Egt>> {
        if let Some(e) = self.egts.get(path) {
            return e.clone();
        }
        let e = self.vfs.read(path).and_then(|b| fnv_actor::facegen::Egt::parse(&b).ok()).map(std::sync::Arc::new);
        self.egts.insert(path.to_string(), e.clone());
        e
    }

    fn face_base(&mut self, path: &str) -> Option<std::sync::Arc<FaceBase>> {
        if let Some(b) = self.face_bases.get(path) {
            return b.clone();
        }
        let made = (|| {
            let bytes = self.vfs.read(path)?;
            let h = fnv_dds::DdsHeader::parse(&bytes).ok()?;
            let f = h.format().ok()?;
            // One level dropped (the 1024 px head at 512): faces are looked at from a step
            // away in talks, and two dropped left them blurred (the player's report, 2026-12-15).
            let level = FACE_SKIP_MIPS.min(h.levels().max(1) - 1);
            let offset = h.data_offset() + (0..level).map(|l| h.level_dims(l)).map(|(w, hh)| f.level_size(w, hh)).sum::<usize>();
            let (w, hh) = h.level_dims(level);
            let data = bytes.get(offset..offset + f.level_size(w, hh))?;
            let mut rgba = match f.block_bytes() {
                Some(_) => fnv_dds::decode_blocks(f, w, hh, data)?,
                None => fnv_dds::to_rgba8(f, data)?,
            };
            let normal = nvv_cook::relief::normal_path(path).and_then(|p| self.vfs.read(&p));
            // The skin's folds, as every other texture has them (`nvv_cook::whole_texture`).
            if let Some(n) = &normal {
                nvv_cook::relief::raise(&mut rgba, w as usize, hh as usize, n, nvv_cook::relief::strength(path));
            }
            let mask = nvv_cook::relief::mask_path(path).and_then(|p| self.vfs.read(&p));
            let shine = nvv_cook::relief::shine(normal.as_deref(), mask.as_deref());
            Some(std::sync::Arc::new(FaceBase { width: w as usize, height: hh as usize, rgba, shine }))
        })();
        self.face_bases.insert(path.to_string(), made.clone());
        made
    }

    /// Paints the faces put off since `faces_later` was set, on many threads.
    fn paint_faces(&mut self) {
        self.faces_later = false;
        let jobs = std::mem::take(&mut self.face_jobs);
        for (j, ok) in jobs.iter().zip(self.on_helpers(&jobs, |_, j| j.paint().is_some())) {
            assert!(ok, "the face picture {} could not be written", j.to.display());
        }
    }
}

/// Which of the wearer's skins a skin shape drawn with `t` takes. The head itself is no worn
/// model: given its race's picture (`own`: `head…`, where no FaceGen picture was made for it),
/// it keeps that. (The player's stand-in had the body's skin on its face; the Vita, 2026-12-27.)
fn skin_on(own: Option<&str>, t: &str) -> Option<fnv_actor::resolve::WornSkin> {
    let head = own.is_some_and(|o| o.to_ascii_lowercase().rsplit(['/', '\\']).next().is_some_and(|f| f.starts_with("head")));
    if head {
        None
    } else {
        fnv_actor::resolve::worn_skin(Some(t))
    }
}

/// One part of an appearance to cook.
#[derive(Clone)]
pub(crate) struct PartSpec {
    pub(crate) model: String,
    /// Replaces the diffuse texture of every shape (race parts, hair, eyes).
    pub(crate) texture: Option<String>,
    /// Hair colour (HCLR) for hair and head parts.
    pub(crate) tint: Option<[u8; 3]>,
    /// The actor's skin tone as a colour factor (head, upper body, hands).
    pub(crate) skin_mul: Option<[f32; 3]>,
    /// Which shapes (by name) are kept; all without one (the first-person arms keep only
    /// the sleeves of an outfit).
    pub(crate) filter: Option<fn(&str) -> bool>,
    /// The worn item's or head part's texture swaps.
    pub(crate) swaps: Vec<Swap>,
}

/// The texture swaps of an appearance part's record (`female`: the wearer is).
pub(crate) fn swaps_of(actors: &ActorForms, part: &fnv_actor::resolve::Part, female: bool) -> Vec<Swap> {
    to_swaps(actors.part_alt_textures(part, female))
}

/// A record's alternate textures as the mesh reader takes them.
pub(crate) fn to_swaps(list: &[fnv_world::alt_textures::AltTexture]) -> Vec<Swap> {
    list.iter().map(|a| Swap::new(a.index, a.textures[0].as_deref(), a.textures[2].as_deref())).collect()
}

/// An NPC's skin: the race's skin textures and the actor's skin tone per area.
#[derive(Clone, Default)]
pub(crate) struct Skin {
    /// The NPC's FaceGen shape coefficients (its own and its race's, NVForever's
    /// `shape_facegen(true)`), for every part with an `.egm`.
    pub(crate) shape: Option<fnv_actor::records::FaceGen>,
    pub(crate) body_texture: Option<String>,
    pub(crate) hand_texture: Option<String>,
    pub(crate) head_mul: Option<[f32; 3]>,
    pub(crate) body_mul: Option<[f32; 3]>,
    pub(crate) hand_mul: Option<[f32; 3]>,
}

/// Mean colour (0-255) of a DDS's top level, from its DXT colour blocks (DXT1, DXT3, DXT5).
fn dds_mean(bytes: &[u8]) -> Option<[f32; 3]> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let (h, w) = (u32_at(12) as usize, u32_at(16) as usize);
    let fourcc = &bytes[84..88];
    let block = match fourcc {
        b"DXT1" => 8,
        b"DXT3" | b"DXT5" => 16,
        _ => return None,
    };
    let blocks = w.div_ceil(4) * h.div_ceil(4);
    let data = bytes.get(128..128 + blocks * block)?;
    let rgb = |c: u16| [((c >> 11) & 31) as f32 * 255.0 / 31.0, ((c >> 5) & 63) as f32 * 255.0 / 63.0, (c & 31) as f32 * 255.0 / 31.0];
    let mut sum = [0f64; 3];
    for b in data.chunks_exact(block) {
        let cb = &b[block - 8..];
        let (c0, c1) = (u16::from_le_bytes([cb[0], cb[1]]), u16::from_le_bytes([cb[2], cb[3]]));
        let (a, z) = (rgb(c0), rgb(c1));
        let pal = if c0 > c1 || block == 16 {
            [a, z, std::array::from_fn(|k| (2.0 * a[k] + z[k]) / 3.0), std::array::from_fn(|k| (a[k] + 2.0 * z[k]) / 3.0)]
        } else {
            [a, z, std::array::from_fn(|k| (a[k] + z[k]) / 2.0), [0.0; 3]]
        };
        let idx = u32::from_le_bytes([cb[4], cb[5], cb[6], cb[7]]);
        for p in 0..16 {
            let c = pal[((idx >> (2 * p)) & 3) as usize];
            for k in 0..3 {
                sum[k] += c[k] as f64;
            }
        }
    }
    let n = (blocks * 16) as f64;
    Some(sum.map(|s| (s / n) as f32))
}

/// The colour factor a FaceGen texture morph (`egt`, with the actor's FGTS) makes of a
/// texture on average: (mean + mean offset) / mean, per channel, held to 0.05..1.6 (by 0.4
/// 449 of the game's 2,802 people were too pale; over 1 a vertex colour cannot say). An
/// approximation of adding the offset image to the texture (NVForever `facegen::add_offset`)
/// until per-actor face textures are cooked.
///
/// The game's people share a few heads and skins: each is read once (reading them again for
/// everyone was 190 of the people's 222 s, 2026-12-26).
fn tone(out: &mut Out, egt_path: &str, texture: Option<&str>, fgts: &[f64]) -> Option<[f32; 3]> {
    let texture = texture?;
    let key = (egt_path.to_string(), texture.to_string(), fgts.iter().map(|v| v.to_bits()).collect());
    if let Some(t) = out.tones.get(&key) {
        return *t;
    }
    let t = tone_of(out, egt_path, texture, fgts);
    out.tones.insert(key, t);
    t
}

fn tone_of(out: &mut Out, egt_path: &str, texture: &str, fgts: &[f64]) -> Option<[f32; 3]> {
    let egt = out.egt(egt_path)?;
    let mean = match out.means.get(texture) {
        Some(m) => *m,
        None => {
            let m = out.vfs.read(texture).and_then(|b| dds_mean(&b));
            out.means.insert(texture.to_string(), m);
            m
        }
    }?;
    let off = egt.offset(fgts, &[]);
    let n = off.len().max(1) as f32;
    let mut m = [0f32; 3];
    for o in &off {
        for k in 0..3 {
            m[k] += o[k] / n;
        }
    }
    if std::env::var("NVV_DEBUG_SKIN").is_ok() {
        eprintln!("tone {egt_path}: texture mean {mean:?}, offset mean {m:?}, {} texels, scale0 {:?}", off.len(), egt.modes.first().map(|m| m.0));
    }
    Some(std::array::from_fn(|k| ((mean[k] + m[k]) / mean[k].max(1.0)).clamp(0.05, 1.6)))
}

/// An NPC's skin textures and tones: its own FGTS and its race's, as its face's. The game's own
/// baked colours (`textures\characters\{facemods,bodymods}\falloutnv.esm`, 2,802 people, half the
/// offset about 128) are this sum within 2 of 255 for the face and the body alike; by their own
/// values alone the bodies were off by 18, light under dark faces (examples/face_tones.rs, 2026-12-24).
/// SKIN2000.pso adds the offset and multiplies by four times the detail picture, 62, 65, 62 of 255
/// unless a face has its own (BSFaceGenManager::BSFaceGenManager @fnv 0x00650ea0): by one.
pub(crate) fn skin_of(out: &mut Out, a: &fnv_actor::Appearance) -> Skin {
    let mut s = Skin { body_texture: a.body_texture.clone(), hand_texture: a.hand_texture.clone(), ..Default::default() };
    let Some(fgts) = a.skin_fgts(true) else { return s };
    if let Some(head) = a.parts.iter().find(|p| p.role == "head:head") {
        let egt = head.model.trim_end_matches(".nif").to_string() + ".egt";
        s.head_mul = tone(out, &egt, head.texture.as_deref(), &fgts);
    }
    if let Some(body_egt) = a.body_egt.as_deref() {
        let body_egt = fnv_actor::resolve::mesh_path(body_egt);
        s.body_mul = tone(out, &body_egt, a.body_texture.as_deref(), &fgts);
        if let Some(h) = fnv_actor::resolve::hand_egt(&body_egt, true) {
            s.hand_mul = tone(out, &h, a.hand_texture.as_deref(), &fgts);
        }
    }
    if s.head_mul.is_some() {
        out.bump("skin tones");
    }
    s
}

/// The half sizes (side, forward, up) of a skeleton's `BBX` bound (BSBound), as NVForever reads its
/// half width (nvf-assets `skeleton_bbx`).
fn bbx(bytes: &[u8], schema: &fnv_nif::schema::Schema) -> Option<[f32; 3]> {
    let file = fnv_nif::file::NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, bytes, schema);
    (0..dec.blocks.len()).find_map(|i| {
        let b = dec.blocks[i].as_ref().ok().filter(|_| dec.is_a(i, "BSBound"))?;
        b.text("name").filter(|n| n.eq_ignore_ascii_case("BBX"))?;
        let d = b.floats("dimensions").filter(|d| d.len() == 3)?;
        d.iter().all(|v| v.is_finite() && *v > 0.0).then_some([d[0], d[1], d[2]])
    })
}

/// A record's FULL name (in the cook's code page), following its template.
fn full_name(lo: &LoadOrder, id: u32) -> Option<String> {
    let mut id = id;
    for _ in 0..10 {
        let (pi, rec) = fnv_world::fields::winner(lo, id)?;
        let subs = rec.subrecords().ok()?;
        if let Some(f) = subs.iter().find(|x| &x.sig == b"FULL") {
            let t = nvv_cooked::text::decode_z(&f.data);
            if !t.trim().is_empty() {
                return Some(t);
            }
        }
        // A leveled list (a template's often is) has no name: its first entry's (LVLO's
        // reference at bytes 4-8), as its entries share one ("Powder Ganger" for
        // VSpawnSpecialGangerGS01, whose editor ID showed: device log 2026-11-29).
        let next = if &rec.header.sig == b"LVLN" || &rec.header.sig == b"LVLC" {
            subs.iter().find(|x| &x.sig == b"LVLO").and_then(|x| x.data.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        } else {
            subs.iter().find(|x| &x.sig == b"TPLT").and_then(|x| x.data.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        }?;
        id = fnv_world::fields::global(lo, pi, next)?;
    }
    None
}

/// What combat needs of an actor base.
#[derive(Clone, Copy, Debug)]
struct CombatStats {
    health: i32,
    damage: i32,
    aggression: u8,
    aggro_radius: u32,
}

/// Health, attack damage and aggression of an actor base, following its template (TPLT, when
/// it names an NPC_ or CREA) for what it lacks [documented: xEdit field layouts]: NPC_ DATA
/// base health (i32) and S.P.E.C.I.A.L. (bytes 4-10), CREA DATA health (i16 at 4) and damage
/// (i16 at 8), AIDT aggression (byte 0), aggro radius behaviour (byte 15) and radius (u32 at
/// 16). An NPC's health is taken as base health + Endurance × 20 [hypothesis: the game's
/// formula also adds a level term].
/// Creature sound types written to `sounds.txt` (CREA CSDT: 6 Attack, 7 Hit, 8 Death
/// [documented: xEdit's CREA definition]).
const SOUND_TYPES: [(u32, &str); 3] = [(6, "attack"), (7, "hit"), (8, "death")];

/// A creature's sounds of [`SOUND_TYPES`]: (type, SOUN) from its CSDT/CSDI pairs, or those of
/// the creature its CSCR names (and so on, a few steps).
fn creature_sounds(lo: &LoadOrder, base: u32) -> Vec<(u32, u32)> {
    creature_sounds_of(lo, base, &SOUND_TYPES.map(|t| t.0))
}

/// A creature's sounds of the CSDT types `kinds`.
pub(crate) fn creature_sounds_of(lo: &LoadOrder, base: u32, kinds: &[u32]) -> Vec<(u32, u32)> {
    let mut id = base;
    for _ in 0..4 {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { break };
        if &rec.header.sig != b"CREA" {
            break;
        }
        let Ok(subs) = rec.subrecords() else { break };
        let u32_of = |d: &[u8]| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let mut out = Vec::new();
        let mut kind: Option<u32> = None;
        for s in &subs {
            match &s.sig {
                b"CSDT" => {
                    kind = u32_of(&s.data);
                    if std::env::var("NVV_DEBUG_SOUND").is_ok() {
                        eprintln!("CREA {id:08X} CSDT {kind:?}");
                    }
                }
                b"CSDI" => {
                    if let (true, Some(k), Some(g)) = (std::env::var("NVV_DEBUG_SOUND").is_ok(), kind, u32_of(&s.data).and_then(|f| fnv_world::fields::global(lo, pi, f))) {
                        let fnam = fnv_world::fields::winner(lo, g).and_then(|(_, r)| r.subrecords().ok()?.iter().find(|x| &x.sig == b"FNAM").map(|x| String::from_utf8_lossy(&x.data).to_string()));
                        eprintln!("CREA {id:08X} kind {k} -> {fnam:?}");
                    }
                    if let (Some(k), Some(f)) = (kind, u32_of(&s.data)) {
                        if kinds.contains(&k) {
                            if let Some(g) = fnv_world::fields::global(lo, pi, f) {
                                out.push((k, g));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            return out;
        }
        let Some(next) = subs.iter().find(|s| &s.sig == b"CSCR").and_then(|s| u32_of(&s.data)).and_then(|f| fnv_world::fields::global(lo, pi, f)) else { break };
        id = next;
    }
    Vec::new()
}

/// The game's paths of a sound record's files (its FNAM under `sound\`: a file, or those
/// directly in a folder, at most the six that are cooked) and its attenuation distances.
pub(crate) fn sound_sources(lo: &LoadOrder, soun: u32, listing: &[String]) -> Option<(f32, f32, Vec<String>)> {
    let (_, rec) = fnv_world::fields::winner(lo, soun)?;
    let subs = rec.subrecords().ok()?;
    let fnam = subs.iter().find(|s| &s.sig == b"FNAM")?;
    let name: String = fnam.data.split(|&b| b == 0).next()?.iter().map(|&b| b as char).collect::<String>().to_ascii_lowercase().replace('/', "\\");
    let (min, max) = subs.iter().find(|s| &s.sig == b"SNDD").map_or((100.0, 2000.0), |s| (s.data.first().copied().unwrap_or(20) as f32 * 5.0, s.data.get(1).copied().unwrap_or(20) as f32 * 100.0));
    let path = format!("sound\\{name}");
    let files = if name.ends_with(".wav") || name.ends_with(".ogg") {
        vec![path]
    } else {
        let folder = if path.ends_with('\\') { path } else { path + "\\" };
        listing.iter().filter(|p| p.starts_with(&folder) && !p[folder.len()..].contains('\\')).take(6).cloned().collect()
    };
    Some((min, max, files))
}

/// A sound's file, and the one the engine takes in its place: a file named .wav that the
/// archives hold as .ogg, or the other way [observed: MUSDeath names fx\mus\mus_death.wav,
/// Fallout - Sound.bsa holds mus_death.ogg].
pub(crate) fn either_kind(f: &str) -> Vec<String> {
    let other = f.strip_suffix(".wav").map(|s| format!("{s}.ogg")).or_else(|| f.strip_suffix(".ogg").map(|s| format!("{s}.wav")));
    std::iter::once(f.to_string()).chain(other).collect()
}

/// What a sound's file is called under the cooked `sound/`.
pub(crate) fn sound_name(f: &str) -> String {
    format!("{}.{}", nvv_cook::hash_name(f).trim_end_matches(".dds"), if f.ends_with(".ogg") { "ogg" } else { "wav" })
}

/// A sound record's files, cooked: its FNAM under `sound\` is a file, or a folder whose
/// files the game picks from at random [documented: xEdit's SOUN; observed: the creature
/// sounds name folders]. Returns `min max file,file,...` (attenuation distances from SNDD:
/// bytes 0 and 1, × 5 and × 100 [documented: xEdit]).
pub(crate) fn sound_files(lo: &LoadOrder, out: &mut Out, soun: u32, cache: &mut HashMap<u32, Option<String>>, listing: &[String]) -> Option<String> {
    if let Some(c) = cache.get(&soun) {
        return c.clone();
    }
    if std::env::var("NVV_DEBUG_SOUND").is_ok() {
        eprintln!("SOUN {soun:08X} winner {:?}", fnv_world::fields::winner(lo, soun).map(|(p, r)| (p, String::from_utf8_lossy(&r.header.sig).to_string())));
    }
    let found = (|| {
        let (min, max, files) = sound_sources(lo, soun, listing)?;
        if std::env::var("NVV_DEBUG_SOUND").is_ok() {
            eprintln!("SOUN {soun:08X}: {files:?} ({} listed)", listing.len());
        }
        let mut cooked = Vec::new();
        for f in &files {
            let Some((f, bytes)) = either_kind(f).into_iter().find_map(|f| out.vfs.read(&f).map(|b| (f, b))) else { continue };
            let rel = sound_name(&f);
            let dir = out.dir.join("sound");
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(dir.join(&rel), bytes).ok()?;
            cooked.push(rel);
        }
        (!cooked.is_empty()).then(|| format!("{min:.0} {max:.0} {}", cooked.join(",")))
    })();
    cache.insert(soun, found.clone());
    found
}

fn combat_stats(lo: &LoadOrder, base: u32, sig: &[u8; 4]) -> CombatStats {
    let mut st = CombatStats { health: if sig == b"ACHR" { 100 } else { 50 }, damage: 5, aggression: 0, aggro_radius: 0 };
    let mut kind: Option<u8> = None;
    let (mut got_data, mut got_ai) = (false, false);
    let mut id = base;
    for _ in 0..10 {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { break };
        let Ok(subs) = rec.subrecords() else { break };
        let find = |s: &[u8; 4]| subs.iter().find(|x| &x.sig == s).map(|x| x.data.to_vec());
        let i32_at = |d: &[u8], o: usize| d.get(o..o + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let i16_at = |d: &[u8], o: usize| d.get(o..o + 2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32);
        if !got_data {
            if let Some(d) = find(b"DATA") {
                if &rec.header.sig == b"NPC_" {
                    if let Some(h) = i32_at(&d, 0) {
                        let end = d.get(6).copied().unwrap_or(5) as i32;
                        st.health = (h + end * 20).max(1);
                        got_data = true;
                    }
                } else if &rec.header.sig == b"CREA" {
                    kind = d.first().copied();
                    if let (Some(h), Some(dmg)) = (i16_at(&d, 4), i16_at(&d, 8)) {
                        st.health = h.max(1);
                        st.damage = dmg.max(1);
                        got_data = true;
                    }
                }
            }
        }
        if !got_ai {
            if let Some(d) = find(b"AIDT") {
                st.aggression = d.first().copied().unwrap_or(0);
                if d.get(15).copied().unwrap_or(0) != 0 {
                    st.aggro_radius = d.get(16..20).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                }
                got_ai = true;
            }
        }
        if got_data && got_ai {
            break;
        }
        let Some(t) = find(b"TPLT").and_then(|d| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))) else { break };
        match fnv_world::fields::global(lo, pi, t) {
            Some(g) if fnv_world::fields::winner(lo, g).is_some_and(|(_, r)| &r.header.sig == b"NPC_" || &r.header.sig == b"CREA") => id = g,
            _ => break,
        }
    }
    // Written as aggression towards the player: only creatures of the wild kinds (CREA DATA
    // type Animal 0, Mutated Animal 1, Mutated Insect 2, Abomination 3, Feral Ghoul 5, Giant 7
    // [documented: xEdit]) attack on sight when Aggressive or worse; robots, super mutants and
    // people keep to themselves until the game's factions are in [hypothesis: a stand-in for
    // the faction rules; Victor, Goodsprings' securitron, is Aggressive by AIDT].
    if sig != b"ACRE" || !matches!(kind, Some(0 | 1 | 2 | 3 | 5 | 7)) {
        st.aggression = 0;
    }
    st
}

/// Ammo records store references to AMEF. Export their definitions too, so the
/// runtime can resolve armour, damage and spread modifiers from the same load order.
fn write_ammo_effects(dir: &Path, forms: &fnv_combat::CombatForms) -> std::io::Result<()> {
    use std::io::Write;
    let mut effects: Vec<_> = forms.ammo_effects.iter().collect();
    effects.sort_unstable_by_key(|(id, _)| id.0);
    std::fs::create_dir_all(dir)?;
    let mut out = std::io::BufWriter::new(std::fs::File::create(dir.join("ammo_effects.jsonl"))?);
    for (id, effect) in effects {
        write!(out, "{:08X} ", id.0)?;
        serde_json::to_writer(&mut out, effect)?;
        writeln!(out)?;
    }
    out.flush()
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, data, cooked] = args.as_slice() {
        if flag == "--lockpick-material" {
            let mut vfs = nvv_cook::Vfs::open(Path::new(data), &["FalloutNV.esm"]);
            let source = "textures\\terminals\\lockinterface01.dds";
            let bytes = vfs.read(source).expect("lock material in the player's game archives");
            let output = Path::new(cooked).join("ui");
            std::fs::create_dir_all(&output).expect("create the cooked ui directory");
            std::fs::write(output.join("lock_material.dds"), bytes).expect("write the lock material");
            println!("Cooked {source} into {}", output.display());
            return;
        }
    }
    let near: Option<(f32, f32, f32)> = args.iter().position(|a| a == "--near").and_then(|i| {
        let v: Vec<f32> = args.get(i + 1)?.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        args.drain(i..i + 2);
        (v.len() == 3).then(|| (v[0], v[1], v[2]))
    });
    let footsteps_only = args.iter().position(|a| a == "--footsteps").map(|i| args.remove(i)).is_some();
    let loot_only = args.iter().position(|a| a == "--loot").map(|i| args.remove(i)).is_some();
    let furniture_only = args.iter().position(|a| a == "--furniture").map(|i| args.remove(i)).is_some();
    let shapes_only = args.iter().position(|a| a == "--loose-shapes").map(|i| args.remove(i)).is_some();
    let bounds_only = args.iter().position(|a| a == "--bounds").map(|i| args.remove(i)).is_some();
    let loose_only = args.iter().position(|a| a == "--loose").map(|i| args.remove(i)).is_some();
    let opening_only = args.iter().position(|a| a == "--opening").map(|i| args.remove(i)).is_some();
    let arms_only = args.iter().position(|a| a == "--arms").map(|i| args.remove(i)).is_some();
    let pipboy_only = args.iter().position(|a| a == "--pipboy").map(|i| args.remove(i)).is_some();
    let explosion_fx = args.iter().position(|a| a == "--explosion-fx").map(|i| args.remove(i)).is_some();
    let impact_fx = args.iter().position(|a| a == "--impact-fx").map(|i| args.remove(i)).is_some();
    let placed_fx = args.iter().position(|a| a == "--placed-fx").map(|i| args.remove(i)).is_some();
    let effects_only = args.iter().position(|a| a == "--ammo-effects").map(|i| args.remove(i)).is_some();
    let flashes_only = args.iter().position(|a| a == "--flashes").map(|i| args.remove(i)).is_some();
    let weapons_all = args.iter().position(|a| a == "--weapons").map(|i| args.remove(i)).is_some();
    let more_weapons = args.iter().position(|a| a == "--more-weapons").map(|i| args.remove(i)).is_some();
    let scopes_only = args.iter().position(|a| a == "--scopes").map(|i| args.remove(i)).is_some();
    let thirdperson_only = args.iter().position(|a| a == "--thirdperson-animations").map(|i| args.remove(i)).is_some();
    let creature_attacks_only = args.iter().position(|a| a == "--creature-attacks").map(|i| args.remove(i)).is_some();
    let levels_only = args.iter().position(|a| a == "--levels").map(|i| args.remove(i)).is_some();
    let imads_only = args.iter().position(|a| a == "--imads").map(|i| args.remove(i)).is_some();
    let props_only = args.iter().position(|a| a == "--props").map(|i| args.remove(i)).is_some();
    let idles_only = args.iter().position(|a| a == "--idles").map(|i| args.remove(i)).is_some();
    let more_sounds_only = args.iter().position(|a| a == "--more-sounds").map(|i| args.remove(i)).is_some();
    let soun_only = args.iter().position(|a| a == "--soun").map(|i| args.remove(i)).is_some();
    let air_only = args.iter().position(|a| a == "--air").map(|i| args.remove(i)).is_some();
    let objects_only = args.iter().position(|a| a == "--objects").map(|i| args.remove(i)).is_some();
    let ambient_only = args.iter().position(|a| a == "--ambient").map(|i| args.remove(i)).is_some();
    let lockpick_only = args.iter().position(|a| a == "--lockpick").map(|i| args.remove(i)).is_some();
    let spawns_only = args.iter().position(|a| a == "--spawns").map(|i| args.remove(i)).is_some();
    let holsters_only = args.iter().position(|a| a == "--holsters").map(|i| args.remove(i)).is_some();
    let gore_only = args.iter().position(|a| a == "--gore").map(|i| args.remove(i)).is_some();
    let marks_only = args.iter().position(|a| a == "--marks").map(|i| args.remove(i)).is_some();
    let destruct_only = args.iter().position(|a| a == "--destruct").map(|i| args.remove(i)).is_some();
    let calls_names: Option<String> = args.iter().position(|a| a == "--calls").and_then(|i| {
        let v = args.get(i + 1)?.clone();
        args.drain(i..i + 2);
        Some(v)
    });
    let wind_only = args.iter().position(|a| a == "--wind").map(|i| args.remove(i)).is_some();
    let weatherfx_only = args.iter().position(|a| a == "--weatherfx").map(|i| args.remove(i)).is_some();
    let bodies_only = args.iter().position(|a| a == "--bodies").map(|i| args.remove(i)).is_some();
    let creator_only = args.iter().position(|a| a == "--creator").map(|i| args.remove(i)).is_some();
    let weapon: Option<String> = args.iter().position(|a| a == "--weapon").and_then(|i| {
        let v = args.get(i + 1)?.clone();
        args.drain(i..i + 2);
        Some(v)
    });
    let firstperson: Option<String> = args.iter().position(|a| a == "--firstperson").and_then(|i| {
        let v = args.get(i + 1)?.clone();
        args.drain(i..i + 2);
        Some(v)
    });
    if args.len() < 5 {
        eprintln!("usage: nvv-actors <Data dir> <ESM schema dir> <NIF schema dir> <cooked dir> [--near X,Y,R | --weapon EDID | --weapons | --ammo-effects | --firstperson EDID | --footsteps | --loot | --arms | --pipboy | --creature-attacks] <plugin>...");
        std::process::exit(2);
    }
    let data = PathBuf::from(&args[0]);
    let t0 = Instant::now();
    let schema = Schema::load_dir(Path::new(&args[1])).expect("ESM schema");
    let nif_schema = fnv_nif::schema::Schema::load_dir(Path::new(&args[2])).expect("NIF schema");
    let out_dir = PathBuf::from(&args[3]);
    let names: Vec<&str> = args[4..].iter().map(|s| s.as_str()).collect();
    if holsters_only {
        let mut out = Out::new(out_dir, nvv_cook::Vfs::open(&data, &names), nif_schema);
        println!("{}", holsters::cook(&mut out).expect("holsters"));
        return;
    }
    if bodies_only {
        // What the dead need, for the skeletons a cook has: how they fall and how they look.
        nvv_cooked::datapack::mount(&out_dir);
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let kept = out_dir.join(fmt::ACTOR_DIR);
        let has = |p: &str| {
            let h = short_hash(p);
            nvv_cooked::files::exists(kept.join("ragdolls").join(format!("{h}.txt"))) || nvv_cooked::files::exists(kept.join("skeletons").join(format!("{h}.nvb")))
        };
        let mut deaths: BTreeMap<String, String> = fmt::deaths::read(&nvv_cooked::files::read_to_string(kept.join(fmt::deaths::FILE)).unwrap_or_default()).into_iter().collect();
        let paths: Vec<String> = out.vfs.list("meshes\\").into_iter().filter(|p| p.ends_with(".nif") && has(p)).collect();
        for p in &paths {
            let Some((name, sk)) = out.skeleton(p) else { continue };
            if let Some(d) = out.death(p, &sk) {
                deaths.insert(name, d);
            }
        }
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join(fmt::deaths::FILE), fmt::deaths::write(&deaths)).unwrap();
        println!("bodies: {} skeletons, {} ragdolls, {} that look different dead", paths.len(), out.stats.get("ragdolls").copied().unwrap_or(0), deaths.len());
        return;
    }
    if creature_attacks_only {
        let mut out = Out::new(out_dir, nvv_cook::Vfs::open(&data, &names), nif_schema);
        let (rigs, clips) = creature_attacks::cook(&mut out).expect("creature attack clips");
        println!("creature attacks: {clips} clips with a Hit key on {rigs} skeletons");
        let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(fnv_vfs::layers::file(&data, n)).expect("plugin")).collect();
        let lo = LoadOrder::new(&plugins).expect("load order");
        println!("{}", stances::cook(&lo, &schema, &mut out).expect("creature weapon stances"));
        println!("{}", holsters::cook(&mut out).expect("holsters"));
        return;
    }
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(fnv_vfs::layers::file(&data, n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    if effects_only {
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        write_ammo_effects(&out_dir.join("combat"), &combat).expect("write ammo effects");
        println!("{} ammunition effects", combat.ammo_effects.len());
        return;
    }
    if flashes_only {
        // The guns' muzzle flash models alone.
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let models: std::collections::BTreeSet<String> = combat.projectiles.values().filter_map(|p| p.muzzle_flash_model.as_deref()).filter(|m| !m.trim().is_empty()).map(str::to_ascii_lowercase).collect();
        for m in &models {
            match weapon::weapon_model_with(&mut out, m, true) {
                Ok(name) => println!("flash {name} {m}"),
                Err(e) => eprintln!("muzzle flash {m}: {e}"),
            }
        }
        return;
    }
    if explosion_fx {
        let forms = fnv_combat::CombatForms::build(&lo, &schema);
        let mut vfs = nvv_cook::Vfs::open(&data, &names);
        let fx = fnv_combat::fx::FxForms::build(&lo, &schema);
        blastfx::cook(&forms, blastfx::lights(&lo, &fx), &blastfx::addons(&lo), &nif_schema, &mut vfs, &out_dir).expect("cook explosion particles");
        return;
    }
    if impact_fx {
        let fx = fnv_combat::fx::FxForms::build(&lo, &schema);
        let mut vfs = nvv_cook::Vfs::open(&data, &names);
        println!("{}", blastfx::cook_impacts(&fx, &blastfx::addons(&lo), &nif_schema, &mut vfs, &out_dir).expect("cook impact particles"));
        return;
    }
    if imads_only {
        // The image space modifiers (IMAD), for the Vita's own player of them
        // (`newvitas` src/imods.rs): what the game plays when the player is hit (GetHit
        // 0x162), an explosion in the face, a concussion, and those scripts apply (the
        // opening's wake-up). Written to `ui/imads.txt`.
        let text = imads::cook(&lo);
        std::fs::create_dir_all(out_dir.join("ui")).unwrap();
        std::fs::write(out_dir.join("ui").join("imads.txt"), &text).unwrap();
        println!("imads: {} records", text.lines().filter(|l| l.starts_with("imad ")).count());
        // The blood the original puts on the screen when the player is hurt, and scripts
        // with TriggerScreenSplatter: its settings and its splats.
        let mut vfs = nvv_cook::Vfs::open(&data, &names);
        println!("{}", imads::cook_screen_blood(&lo, &mut vfs, &out_dir.join("ui")));
        return;
    }
    if wind_only {
        let mut out = Out::new(out_dir, nvv_cook::Vfs::open(&data, &names), nif_schema);
        loose::wind(&lo, &schema, &mut out);
        return;
    }
    if marks_only {
        // The marks of shots and blasts: `actors/marks.txt` and their textures (`marks`).
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let fx = fnv_combat::fx::FxForms::build(&lo, &schema);
        let text = marks::cook(&fx, &mut out);
        std::fs::create_dir_all(out_dir.join("actors")).unwrap();
        std::fs::write(out_dir.join("actors").join("marks.txt"), &text).unwrap();
        println!("marks: {} marks, {} weapons and explosions; {:?}", text.lines().filter(|l| l.starts_with("mark ")).count(), text.lines().filter(|l| !l.starts_with("mark ")).count(), out.stats);
        return;
    }
    if weatherfx_only {
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        println!("{}", weatherfx::cook(&lo, &schema, &mut out));
        return;
    }
    if air_only {
        // The HUD's breath meter: `ui/hud/air_meter.txt` and its texture (`airmeter`).
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        println!("{}", airmeter::cook(&mut out));
        return;
    }
    if levels_only {
        // How loud every sound is, and the weapons' looping ones: `sound/levels.txt`.
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let combat = fnv_combat::data::CombatForms::build(&lo, &schema);
        println!("{}", levels::cook(&lo, &combat, &mut out));
        return;
    }
    if more_sounds_only {
        // What records and clips sound besides: `sound/more_sounds.txt` and the files.
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let t = Instant::now();
        println!("{} in {:.1} s", moresounds::cook(&lo, &mut out), t.elapsed().as_secs_f32());
        return;
    }
    if soun_only {
        // The sounds scripts play: `sound/script_sounds.txt` and their files.
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let t = Instant::now();
        println!("{} in {:.1} s", scriptsounds::cook(&lo, &mut out), t.elapsed().as_secs_f32());
        println!("{}", scriptsounds::cook_items(&lo, &mut out));
        return;
    }
    if idles_only {
        // The idle tree's clips (IDLE records) for what the game asks actors to play:
        // `actors/idles.txt` and the clips in `actors/anims`.
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let t = Instant::now();
        println!("{} in {:.1} s; {:?}", idles::cook(&lo, &schema, &mut out), t.elapsed().as_secs_f32(), out.stats);
        return;
    }
    if props_only {
        // What people hold while an idle plays: `actors/held.txt`, its models and their clips.
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        println!("{}; {:?}", props::cook(&lo, &schema, &mut out), out.stats);
        return;
    }
    if pipboy_only {
        // The Pip-Boy on the player's arm, for baking the open Pip-Boy's picture: the
        // first-person skeleton, the arm model, its raising clip (`pipboy.kf`).
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let skel = "meshes\\characters\\_1stperson\\skeleton.nif";
        let Some((skel_name, sk)) = out.skeleton(skel) else {
            eprintln!("pipboy: no {skel}");
            std::process::exit(1);
        };
        let mut parts = vec![
            PartSpec { model: "meshes\\pipboy3000\\pipboyarm.nif".into(), texture: None, tint: None, skin_mul: None, filter: None, swaps: Vec::new() },
        ];
        // The player's arm under the Pip-Boy (the arm model is the Pip-Boy alone).
        {
            let actors = ActorForms::build(&lo, &schema);
            let forms = FormStore::build(&lo, &schema);
            let resolver = Resolver { actors: &actors, forms: &forms };
            // The arm itself: the outfit's sleeves and the skin under them, and the hand.
            let hand = firstperson::arm_parts(&actors, &resolver, &mut out);
            eprintln!("pipboy: {} arm part(s): {:?}", hand.len(), hand.iter().map(|h| h.model.as_str()).collect::<Vec<_>>());
            parts.extend(hand);
        }
        if std::env::var("NVV_DEBUG_PARTS").is_ok() {
            for pt in &parts {
                let bytes = out.vfs.read(&pt.model).expect("part");
                let (shapes, dropped) = part_shapes(&bytes, &out.schema, &sk, false, None).expect("shapes");
                eprintln!("{}: {} shapes, {dropped} dropped", pt.model, shapes.len());
                let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).expect("nif");
                let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
                for o in fnv_nif::scene::scene_objects(&file, &dec) {
                    if o.is_node || o.type_name.contains("Camera") {
                        eprintln!("  node {} {:?} parent {:?} at {:?}", o.type_name, o.name, o.parent, o.transform.translation);
                    }
                }
                for s in &shapes {
                    let mut used: std::collections::BTreeMap<u16, usize> = Default::default();
                    for (b, w) in s.bones.iter().zip(&s.weights) {
                        for k in 0..4 {
                            if w[k] > 0.0 {
                                *used.entry(b[k]).or_default() += 1;
                            }
                        }
                    }
                    let names: Vec<String> = used.iter().map(|(b, n)| format!("{}:{n}", sk.bones[*b as usize].name)).collect();
                    let (mut u0, mut v0, mut u1, mut v1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    for uv in &s.uvs {
                        u0 = u0.min(uv[0]); v0 = v0.min(uv[1]); u1 = u1.max(uv[0]); v1 = v1.max(uv[1]);
                    }
                    eprintln!("  {:?} {} verts, uv {u0:.3},{v0:.3} .. {u1:.3},{v1:.3}, bones {}", s.texture, s.positions.len(), names.join(" "));
                }
            }
        }
        // The screen's own glow and glare are left out: the screen shows the menu, drawn by
        // the game over a dark glass.
        out.skip_textures = vec!["pipboy3000\\screen".into(), "effects\\fxwhite".into(), "pipboybtnglow".into()];
        // The PC game shows the PC textures (the labels above the buttons) [observed: the
        // user's screenshot of the retail game].
        out.texture_swap = Some(("\\xbox\\".into(), "\\pc\\".into()));
        if let Some(b) = out.vfs.read("textures\\pipboy3000\\pipboybtnglow01.dds") {
            std::fs::create_dir_all(out_dir.join("ui")).ok();
            std::fs::write(out_dir.join("ui").join("pipboy_btnglow.dds"), b).ok();
        }
        LEFT_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
        let model = out.model("pipboy|arm|noscreen|pc|leftarm", &sk, &parts, false, None);
        LEFT_ONLY.store(false, std::sync::atomic::Ordering::Relaxed);
        // The glass alone (its outline masks the screen drawn over the picture).
        out.skip_textures.clear();
        out.keep_textures = vec!["screen.dds".into()];
        let glass = out.model("pipboy|glass", &sk, &parts, false, None);
        let folder = "meshes\\characters\\_1stperson\\locomotion\\male";
        let anim = out.clip(folder, "pipboy", &[format!("{folder}\\pipboy.kf")], &sk);
        let text = format!("skeleton {skel_name}\nmodel {}\nglass {}\nanim {}\nbones {}\n", model.clone().unwrap_or("-".into()), glass.clone().unwrap_or("-".into()), anim.clone().unwrap_or("-".into()), sk.bones.iter().map(|b| b.name.replace(' ', "_")).collect::<Vec<_>>().join(","));
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("pipboy.txt"), &text).unwrap();
        println!("pipboy: skeleton {skel_name} ({} bones), model {model:?}, clip {anim:?}; {:?}", sk.bones.len(), out.stats);
        return;
    }
    if footsteps_only {
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let listing = out.vfs.list("sound\\fx\\");
        match footsteps::cook(&lo, &mut out, &listing) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("footsteps: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(edid) = weapon {
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let listing = out.vfs.list("sound\\fx\\");
        match weapon::cook(&lo, &schema, &mut out, &edid, &listing) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("weapon: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if weapons_all || more_weapons || thirdperson_only || scopes_only {
        // Every weapon the player can hold: the 9mm pistol and the guns the hostile actors
        // carry (`actors/arms.txt`), each into `weapon/<id>.txt` (its numbers, model, sounds
        // and the player's clips for it), listed in `weapon/list.txt`.
        let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        if scopes_only {
            print!("{}", scopes::cook(&combat, &mut out));
            return;
        }
        if thirdperson_only {
            print!("{}", firstperson::cook_locomotion(&mut out).expect("cook third-person locomotion"));
            let mut updated = 0;
            for (id, w) in &combat.weapons {
                let path = out_dir.join("weapon").join(format!("{:08X}.txt", id.0));
                let Ok(old) = std::fs::read_to_string(&path) else { continue };
                let clips = firstperson::thirdperson_action_clips(&mut out, w);
                let mut text = String::new();
                for line in old.lines() {
                    let key = line.split_once(' ').map_or(line, |(k, _)| k);
                    if !firstperson::THIRD_PERSON_ACTIONS.contains(&key) {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
                text.push_str(&clips);
                if old != text {
                    std::fs::write(&path, text).expect("update weapon animation manifest");
                    updated += 1;
                }
            }
            println!("Third-person animation manifests updated: {updated}");
            return;
        }
        let listing = out.vfs.list("sound\\fx\\");
        // NVV_LIST_PROJ=1: the weapons whose shots fly (not hitscan), explode or are thrown.
        if std::env::var("NVV_LIST_PROJ").is_ok() {
            for (id, w) in &combat.weapons {
                let chain = combat.chain_with(*id, w, None);
                let p = chain.projectile.and_then(|p| combat.projectiles.get(&p));
                let hitscan = p.is_some_and(|p| p.flags.iter().any(|f| f == "Hitscan"));
                let thrown = w.anim_type.as_deref().is_some_and(|a| a.contains("Thrown") || a.contains("Grenade") || a.contains("Mine"));
                if (p.is_some() && !hitscan) || chain.explosion.is_some() || thrown {
                    println!(
                        "{:08X} {:40} {:28} anim {:?} proj {:?} {:?} speed {:.0} grav {:.2} expl {:?}",
                        id.0,
                        w.edid.clone().unwrap_or_default(),
                        w.name.clone().unwrap_or_default(),
                        w.anim_type,
                        p.and_then(|p| p.edid.clone()),
                        p.and_then(|p| p.kind.clone()),
                        p.map_or(0.0, |p| p.speed),
                        p.map_or(0.0, |p| p.gravity),
                        chain.explosion.and_then(|e| combat.explosions.get(&e)).map(|e| (e.edid.clone(), e.damage, e.radius))
                    );
                }
            }
            return;
        }
        let mut ids: Vec<FormId> = combat.by_edid("WeapNV9mmPistol").into_iter().collect();
        let arms = std::fs::read_to_string(out_dir.join(fmt::ACTOR_DIR).join("arms.txt")).unwrap_or_default();
        for l in arms.lines().filter_map(|l| l.strip_prefix("weapon ")) {
            if let Some(id) = l.split_whitespace().next().and_then(|h| u32::from_str_radix(h, 16).ok()) {
                if !ids.contains(&FormId(id)) {
                    ids.push(FormId(id));
                }
            }
        }
        // The pre-order packs' guns, which the game gives at the start (ClassicPack's
        // Weathered 10mm Pistol and its kin; observed in NVForever's new game, 2026-11-28).
        // And the weapons whose shots fly or blow up, and those thrown: grenades, dynamite,
        // the launchers, plasma and fire, spears, hatchets and knives (mines wait).
        let flying = [
            "WeapGrenadeFrag",
            "WeapGrenadePulse",
            "WeapGrenadePlasma",
            "WeapNVDynamite",
            "WeapNVLongFuseDynamite",
            "WeapMissileLauncher",
            "WeapFatman",
            "WeapNVGrenadeLauncher",
            "WeapNVGrenadeRifle",
            "WeapNVGrenadeMachinegun",
            "WeapPlasmaPistol",
            "WeapPlasmaRifle",
            "WeapNVPlasmaDefender",
            "WeapNVPlasmaCaster",
            "WeapNVIncinerator",
            "WeapNVThrowingSpear",
            "WeapNVThrowingHatchet",
            "WeapNVThrowingKnife",
        ];
        let mut packs: Vec<FormId> = ["WeapPreord10mmPistol", "WeapPreordGrenadeRifle", "WeapPreordCaravanShotgun"].iter().chain(flying.iter()).filter_map(|e| combat.by_edid(e)).collect();
        packs.sort();
        // And every other weapon the player can carry (picked up from the world with CROSS,
        // taken from containers and bodies): the playable ones with a name and a model,
        // melee and fists among them (NVV_WEAPONS_FEW=1: only the list above).
        if std::env::var("NVV_WEAPONS_FEW").is_err() {
            let mut rest: Vec<FormId> = combat.weapons.iter().filter(|(_, w)| w.playable && w.name.as_deref().is_some_and(|n| !n.trim().is_empty())).map(|(id, _)| *id).collect();
            rest.sort();
            packs.extend(rest);
        }
        for id in packs {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if more_weapons {
            // The weapons only others hold, which the records do not let the player carry: the companions' own
            // (without a file `register_npc_weapon` leaves its holder with bare hands), and those scripts give.
            // Built-in ones are `stances`'. Like those they stay out of `list.txt`.
            let list = std::fs::read_to_string(out_dir.join("weapon").join("list.txt")).expect("weapon/list.txt (--weapons comes first)");
            let there: HashSet<u32> = list.lines().filter_map(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).collect();
            ids = combat.weapons.iter().filter(|(id, w)| !w.embedded && !there.contains(&id.0)).map(|(id, _)| *id).collect();
            ids.sort();
        }
        std::fs::create_dir_all(out_dir.join("weapon")).unwrap();
        // VATS (NVForever's fnv_combat::vats rules on the game's settings): each weapon's
        // AP a shot and the cone its shots leave in for a starting character (Guns 15,
        // Strength 5, standing), and the settings for all in `weapon/vats.txt`.
        let rules = fnv_combat::tuning::Rules::from_forms(&combat);
        let tuning = fnv_combat::tuning::CombatTuning::default();
        let stance = fnv_combat::spread::Stance { skill: 15.0, strength: 5.0, ..Default::default() };
        let h = &rules.vats_hit;
        if !more_weapons {
        std::fs::write(
            out_dir.join("weapon").join("vats.txt"),
            format!("ap_restore {:.3}\nmax_chance {:.1}\nhit_mult {:.3}\nspread_mult {:.3}\n", rules.ap_restore_rate, h.max_chance, h.hit_chance_mult, h.spread_mult),
        )
        .unwrap();
        // The combat rules for the Vita (`combat/`): the game settings the damage,
        // critical, spread and VATS formulas name (NVForever's `Rules` from the load order)
        // with NVForever's own tuning, and every weapon's, armour's and ammunition's
        // numbers, a JSON line each (`<id> <json>`), for `fnv_combat::damage::hit` there.
        let cdir = out_dir.join("combat");
        std::fs::create_dir_all(&cdir).unwrap();
        std::fs::write(cdir.join("rules.json"), serde_json::json!({ "rules": rules, "tuning": tuning }).to_string()).unwrap();
        let lines = |mut m: Vec<(FormId, String)>| {
            m.sort_by_key(|(id, _)| id.0);
            m.into_iter().map(|(id, j)| format!("{:08X} {j}\n", id.0)).collect::<String>()
        };
        std::fs::write(cdir.join("weapons.jsonl"), lines(combat.weapons.iter().map(|(id, w)| (*id, serde_json::to_string(w).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("armor.jsonl"), lines(combat.armor.iter().map(|(id, a)| (*id, serde_json::to_string(a).unwrap())).collect())).unwrap();
        write_ammo_effects(&cdir, &combat).expect("write ammo effects");
        std::fs::write(cdir.join("ammo.jsonl"), lines(combat.ammo.iter().map(|(id, a)| (*id, serde_json::to_string(a).unwrap())).collect())).unwrap();
        // The projectiles and explosions (for `fnv_combat::projectile` there), and the form
        // lists (a weapon's ammunition list, the shot chain's choices).
        std::fs::write(cdir.join("projectiles.jsonl"), lines(combat.projectiles.iter().map(|(id, p)| (*id, serde_json::to_string(p).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("explosions.jsonl"), lines(combat.explosions.iter().map(|(id, e)| (*id, serde_json::to_string(e).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("form_lists.jsonl"), lines(combat.form_lists.iter().map(|(id, l)| (*id, serde_json::to_string(l).unwrap())).collect())).unwrap();
        println!(
            "combat: {} weapons, {} armour, {} ammunition, {} projectiles, {} explosions; settings defaulted: {:?}",
            combat.weapons.len(),
            combat.armor.len(),
            combat.ammo.len(),
            combat.projectiles.len(),
            combat.explosions.len(),
            rules.defaulted
        );
        }
        let fx = fnv_combat::fx::FxForms::build(&lo, &schema);
        let soun_edids = weapon::build_soun_index(&lo);
        // The fist weapons' hand models (WEAP BIPL) the first-person arms wear.
        let actor_forms = ActorForms::build(&lo, &schema);
        let form_store = FormStore::build(&lo, &schema);
        let resolver = Resolver { actors: &actor_forms, forms: &form_store };
        // Many at once; what they say is put together in their order.
        let made = out.on_helpers(&ids, |out, &id| {
            let w = combat.weapons.get(&id)?;
            match weapon::cook_weapon_with(&lo, &schema, &combat, out, id, &listing, &soun_edids) {
                Ok(t) => {
                    let ap = fnv_combat::vats::shot_ap_cost(w, &rules.ap_attack);
                    let actor = fnv_combat::spread::vats_actor_spread(&rules, &tuning, w, &stance);
                    let cone = fnv_combat::spread::cone_deg(actor, 0.0, w, &[]);
                    let modl = fnv_world::fields::winner(&lo, id.0).and_then(|(_, rec)| rec.subrecords().ok()).and_then(|s| s.iter().find(|s| &s.sig == b"MODL").map(|s| s.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>())).unwrap_or_default();
                    let (clips_text, reload_clip) = firstperson::weapon_clips_with_reload(out, w);
                    let mut reload_sounds = reload_clip.as_deref().map(|c| weapon::cook_reload_sounds_from_clip(&lo, out, c, &soun_edids, &listing)).unwrap_or_default();
                    if reload_sounds.is_empty() {
                        let edid_str = w.edid.as_deref().unwrap_or("");
                        reload_sounds = weapon::cook_reload_sounds_fallback(&lo, out, edid_str, &soun_edids, &listing);
                    }
                    // A thrown weapon with no shot sound of its own: its attack clip's.
                    let thrown = w.anim_type.as_deref().is_some_and(|a| fnv_sim::forms::THROWN_ANIM_TYPES.contains(&a));
                    if thrown && !t.lines().any(|l| l.starts_with("sound fire ")) {
                        let attack: Vec<&str> = clips_text.lines().filter_map(|l| l.strip_prefix("fp_attack ").or_else(|| l.strip_prefix("tp_attack "))).collect();
                        reload_sounds += &weapon::cook_throw_sound(&lo, out, &attack, &soun_edids, &listing);
                    }
                    let worn = firstperson::weapon_addon_layer(&actor_forms, &resolver, out, id.0).map_or(String::new(), |m| format!("fp_worn {m}\n"));
                    // The bolt, lever or pump worked after the shot (a melee swing's own sound is
                    // its `fire`).
                    if !clips_text.lines().any(|l| l.starts_with("melee ")) && !thrown {
                        if let Some(c) = clips_text.lines().find_map(|l| l.strip_prefix("fp_attack ")) {
                            reload_sounds += &weapon::cook_clip_sounds(&lo, out, c, "attack", &soun_edids, &listing);
                        }
                    }
                    let motion = weapon_motion::cook(out, &t, &clips_text);
                    let text = t + &motion + &reload_sounds + &format!("vats {ap:.1} {cone:.3}\n") + &clips_text + &worn + &weapon::weapon_fx(&lo, &combat, &fx, out, id, w, &modl, &listing);
                    let name = text.lines().find_map(|l| l.strip_prefix("name ")).unwrap_or("?").to_string();
                    // (The bare fists: the game has its own for those, `WeaponDef::fists`.)
                    if more_weapons && !text.lines().any(|l| l.starts_with("model ")) {
                        return None;
                    }
                    std::fs::write(out_dir.join("weapon").join(format!("{:08X}.txt", id.0)), &text).unwrap();
                    println!("{:08X} {name}: {} clips", id.0, text.lines().filter(|l| l.starts_with("fp_") || l.starts_with("tp_")).count());
                    Some(format!("{:08X} {name}\n", id.0))
                }
                Err(e) => {
                    eprintln!("{:08X}: {e}", id.0);
                    None
                }
            }
        });
        let list: String = made.into_iter().flatten().collect();
        if more_weapons {
            println!("more weapons: {} of {} in nobody's list", list.lines().count(), ids.len());
        } else {
            std::fs::write(out_dir.join("weapon").join("list.txt"), &list).unwrap();
        }
        println!("{:?}", out.stats);
        return;
    }
    let ix = WorldIndex::build(&lo, &schema);
    let actors = ActorForms::build(&lo, &schema);
    let forms = FormStore::build(&lo, &schema);
    let resolver = Resolver { actors: &actors, forms: &forms };
    let body_forms = fnv_combat::CombatForms::build(&lo, &schema);
    let mut parts_done: HashSet<String> = HashSet::new();
    println!("records loaded in {:.1} s", t0.elapsed().as_secs_f32());

    // Interiors that were cooked.
    // The worldspaces cooked (the Mojave and those its doors lead to: `nvv-cook --worlds`).
    let worlds: Vec<u32> = {
        let mut w: Vec<u32> = nvv_cooked::worlds::load(&out_dir).iter().map(|w| w.id).collect();
        if !w.contains(&WORLD) {
            w.insert(0, WORLD);
        }
        w
    };
    let interiors: HashSet<u32> = std::fs::read_to_string(out_dir.join("interiors").join("interiors.txt"))
        .ok()
        .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
        .map(|d| d.interiors.iter().map(|i| i.cell).collect())
        .unwrap_or_default();

    let mut out = Out::new(out_dir.clone(), nvv_cook::Vfs::open(&data, &names), nif_schema);
    if let Some(edid) = &firstperson {
        match firstperson::cook(&lo, &schema, &actors, &resolver, &mut out, edid) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("firstperson: {e}");
                std::process::exit(1);
            }
        }
        // And the body for the third-person view.
        match firstperson::cook_body(&lo, &schema, &resolver, &mut out, edid) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("player: {e}");
                std::process::exit(1);
            }
        }
        println!("{:?}", out.stats);
        return;
    }
    if arms_only {
        let listing = out.vfs.list("sound\\fx\\");
        match arms::cook(&lo, &schema, &forms, &resolver, &mut out, &listing) {
            Ok(t) => println!("{t}"),
            Err(e) => {
                eprintln!("arms: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // --creator: the RobCo Reflectron's faces, hair, beards and the player's armour layers.
    if creator_only {
        let t = Instant::now();
        println!("{} in {:.1} s", creator::cook(&actors, &forms, &resolver, &mut out), t.elapsed().as_secs_f32());
        println!("{:?}", out.stats);
        return;
    }
    // --opening: the opening's player camera, the seated loop, the swapped card (opening.rs).
    if opening_only {
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        println!("{}", opening::cook(&mut out, &lo, &schema, &ix));
        return;
    }
    // --bounds: only actors/bounds.txt, for the skeletons a cook made before it was known has.
    if bounds_only {
        let path = out_dir.join(fmt::ACTOR_DIR).join("bounds.txt");
        let _ = std::fs::remove_file(&path);
        for p in out.vfs.list("meshes\\").into_iter().filter(|p| p.ends_with(".nif") && p.contains("skeleton")) {
            let name = format!("{}.nvb", short_hash(&p));
            if !out_dir.join(fmt::ACTOR_DIR).join("skeletons").join(&name).exists() {
                continue;
            }
            if let Some(half) = out.vfs.read(&p).and_then(|b| bbx(&b, &out.schema)) {
                out.bounds.insert(name, half);
            }
        }
        println!("bounds: {} skeletons", out.bounds.len());
        return;
    }
    // --loose-shapes: only the collision of the models --loose found (loose.rs).
    if shapes_only {
        loose::shapes(&lo, &forms, &mut out);
        return;
    }
    // --loose: only actors/loose.txt (items lying about, clutter that can be held) and
    // their models.
    if loose_only {
        println!("{}", loose::cook(&lo, &schema, &ix, &forms, &interiors, &worlds, &mut out));
        loose::shapes(&lo, &forms, &mut out);
        loose::wind(&lo, &schema, &mut out);
        return;
    }
    // --objects: only actors/objects.txt (doors that open in place, objects scripts
    // animate), their models and clips; then `nvv-cook --animated` takes them out of the
    // cells' bake.
    if let Some(names) = calls_names.as_deref() {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        let table = fnv_script::FunctionTable::load(&functions).expect("functions.json");
        let names: Vec<&str> = names.split(',').collect();
        print!("{}", spawns::calls_report(&lo, &schema, &table, &names));
        return;
    }
    if placed_fx {
        println!("{}", blastfx::cook_placed(&lo, &schema, &ix, &forms, &interiors, &worlds, &out.schema, &mut out.vfs, &out_dir).expect("cook placed particles"));
        return;
    }
    if destruct_only {
        println!("{}", destruct::cook(&lo, &schema, &ix, &forms, &interiors, &worlds, &mut out));
        return;
    }
    if gore_only {
        let forms = fnv_combat::CombatForms::build(&lo, &schema);
        println!("{}", gore::cook(&lo, &forms, &mut out));
        return;
    }
    if spawns_only {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        let table = fnv_script::FunctionTable::load(&functions).expect("functions.json");
        let (mut found, unknown) = spawns::scan(&lo, &schema, &table);
        print!("{}", spawns::report(&lo, &forms, &found, unknown));
        // The mines and charges, and the weapons that are them (placed, thrown, disarmed).
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        for b in spawns::mine_bases(&combat) {
            found.entry(b).or_default();
        }
        println!("{}", spawns::cook_props(&lo, &forms, &found, &mut out));
        return;
    }
    // --lockpick: only the lockpicking screen's lock and bobby pin (actors/lockpick.txt).
    if lockpick_only {
        println!("{}", objects::cook_lockpick(&mut out));
        return;
    }
    if ambient_only {
        // The sound markers and the cells' background loops: `sound/ambient.txt`.
        let t = Instant::now();
        println!("{} in {:.1} s", ambient::cook(&lo, &schema, &ix, &interiors, &worlds, &resolver, &mut out), t.elapsed().as_secs_f32());
        return;
    }
    if objects_only {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        let table = fnv_script::FunctionTable::load(&functions).expect("functions.json");
        let t = Instant::now();
        println!("{} in {:.1} s", objects::cook(&lo, &schema, &ix, &forms, &interiors, &worlds, &mut out, &table), t.elapsed().as_secs_f32());
        println!("{:?}", out.stats);
        return;
    }
    // --furniture: only actors/furniture.txt (the seats and beds), without the loot pass.
    if furniture_only {
        let (furniture, summary) = loot::cook_furniture(&lo, &schema, &ix, &interiors, &worlds, &mut out.vfs, &out.schema);
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("furniture.txt"), furniture).expect("furniture.txt");
        println!("{summary}");
        return;
    }
    if loot_only {
        // The placed actors the cook keeps (same filters as below), their loot.
        let mut refs: Vec<(u32, u32, [u8; 4])> = Vec::new();
        for (&r, e) in ix.refs.iter().filter(|(_, e)| &e.sig == b"ACHR" || &e.sig == b"ACRE") {
            let Some(c) = ix.cells.get(&e.cell) else { continue };
            if !(c.world.is_some_and(|w| worlds.contains(&w)) || (c.world.is_none() && interiors.contains(&e.cell))) {
                continue;
            }
            let Some(p) = fnv_world::placed::placement(&lo, &schema, r) else { continue };
            if p.flags & (fnv_world::placed::ref_flags::DELETED | fnv_world::placed::ref_flags::INITIALLY_DISABLED) != 0 {
                continue;
            }
            if let Some(b) = p.base {
                refs.push((r, b, e.sig));
            }
        }
        refs.sort();
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        let ammo_names: HashMap<u32, String> = combat
            .ammo
            .iter()
            .filter_map(|(id, a)| a.abbrev.clone().or(a.short_name.clone()).map(|n| (id.0, n.trim().replace(' ', "_"))))
            .filter(|(_, n)| !n.is_empty())
            .collect();
        let listing = out.vfs.list("sound\\fx\\");
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        println!("{} actors; {}", refs.len(), loot::cook(&lo, &forms, &resolver, &ammo_names, &refs, &mut out, &listing));
        println!("{}", loot::cook_containers(&lo, &schema, &ix, &forms, &ammo_names, &interiors, &worlds, &out));
        println!("{}", loot::cook_terminals(&lo, &schema, &ix, &forms, &interiors, &worlds, &out));
        println!("{}", loot::cook_vendors(&lo, &ix, &out));
        println!("{}", loot::cook_activators(&lo, &schema, &ix, &forms, &interiors, &worlds, &out));
        println!("{}", loot::cook_triggers(&lo, &schema, &ix, &interiors, &worlds, &mut out));
        println!("{}", loot::cook_walls(&lo, &schema, &ix, &interiors, &worlds, &mut out));
        let (furniture, summary) = loot::cook_furniture(&lo, &schema, &ix, &interiors, &worlds, &mut out.vfs, &out.schema);
        std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("furniture.txt"), furniture).expect("furniture.txt");
        println!("{summary}");
        return;
    }
    let mut placed: Vec<Placed> = Vec::new();
    // Each actor base's body part data (`actors/gore_map.txt`: `<base> <BPTD>`).
    let mut gore_map: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    // Creature sounds: `sounds.txt`, a line per actor and sound type.
    let listing = out.vfs.list("sound\\fx\\");
    let mut sound_cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut sounds_txt = String::new();
    let mut walk_txt = String::new();
    // Each cooked skeleton's limping clips, by its cooked name.
    let mut hurt: BTreeMap<String, fmt::HurtClips> = BTreeMap::new();
    let mut deaths: BTreeMap<String, String> = BTreeMap::new();
    // The poses the designers left corpses in (`actors/poses.txt`), and each skeleton's
    // ragdoll bodies (their nodes, in the file's order).
    let mut poses_txt = String::new();
    let mut bodies_of: HashMap<String, Option<Vec<String>>> = HashMap::new();
    let mut disabled_txt = String::new();
    let t1 = Instant::now();
    let mut refs: Vec<(u32, [u8; 4], u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"ACHR" || &e.sig == b"ACRE").map(|(&r, e)| (r, e.sig, e.cell)).collect();
    refs.sort();
    // The actor bases scripts create while the game runs (`spawns.rs`), cooked as templates.
    let templates: HashMap<u32, [u8; 4]> = if near.is_some() || std::env::var("NVV_NO_SPAWNS").is_ok() {
        HashMap::new()
    } else {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        match fnv_script::FunctionTable::load(&functions) {
            Ok(table) => {
                let (found, _) = spawns::scan(&lo, &schema, &table);
                let t = spawns::actor_bases(&forms, &found);
                println!("spawns: {} actor bases scripts create (cooked as templates)", t.len());
                t
            }
            Err(e) => {
                eprintln!("spawns: {e}");
                HashMap::new()
            }
        }
    };
    let mut made: Vec<(u32, [u8; 4], u32)> = templates.iter().map(|(&b, &sig)| (b, sig, spawns::TEMPLATE_CELL)).collect();
    made.sort();
    refs.extend(made);
    // The people whose clothes the game changes (`outfits.rs`): cooked in layers too.
    let dressers = {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        match fnv_script::FunctionTable::load(&functions) {
            Ok(table) => {
                let d = outfits::Dressers::find(&lo, &schema, &forms, &table);
                println!("outfits: {} people or bases scripts dress, {} teammates, {} playable armours", d.armour.len(), d.teammates.len(), d.playable.len());
                if std::env::var("NVV_OUTFITS_COUNT").is_ok() {
                    let mut t: Vec<_> = d.teammates.iter().map(|x| format!("{x:08X} {}", full_name(&lo, *x).unwrap_or_default())).collect();
                    t.sort();
                    println!("teammates: {t:?}");
                    let named: usize = d.armour.values().map(|v| v.len()).sum();
                    println!("armour named by scripts: {named}");
                    std::process::exit(0);
                }
                Some(d)
            }
            Err(e) => {
                eprintln!("outfits: {e}");
                None
            }
        }
    };
    let mut outfits_txt = String::new();
    // Those a script names (a SCRO reference) whose home is a cell nobody can enter: the story
    // keeps them there until it moves them in (ED-E once repaired, Orris's thugs, the fighters
    // of the Thorn, the hit squads). Cooked as standing at home, which is never drawn.
    let mut called: HashSet<u32> = HashSet::new();
    if near.is_none() {
        for (pi, recs) in lo.records.iter().enumerate() {
            for rec in recs {
                let Ok(subs) = rec.subrecords() else { continue };
                called.extend(subs.iter().filter(|s| &s.sig == b"SCRO" && s.data.len() >= 4).filter_map(|s| lo.to_global(pi, u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]))));
            }
        }
    }
    out.faces_later = true;
    for (r, sig, cell) in refs {
        // A spawn template (`spawns.rs`): an actor base scripts create (PlaceAtMe), cooked
        // as an actor of its own in a place nobody is in, keyed by its base; New Vitas draws
        // the references the game creates from it.
        let template = templates.contains_key(&r);
        let (place, p) = if template {
            let p = fnv_world::placed::Placement { form_id: r, sig, flags: 0, base: Some(r), position: [0.0; 3], rotation: [0.0; 3], scale: 1.0, enable_parent: None, open_by_default: false, teleport: false, emittance: None, imposter: false, primitive: false };
            (Place::Interior(spawns::TEMPLATE_CELL), p)
        } else {
            let Some(c) = ix.cells.get(&cell) else { continue };
            let place = match c.world {
                Some(w) if worlds.contains(&w) => Place::Exterior(w),
                None if interiors.contains(&cell) => Place::Interior(cell),
                home if called.contains(&r) => {
                    out.bump("called in by scripts from a place not cooked");
                    home.map_or(Place::Interior(cell), Place::Exterior)
                }
                _ => continue,
            };
            let Some(p) = fnv_world::placed::placement(&lo, &schema, r) else { continue };
            if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
                out.bump("deleted");
                continue;
            }
            // Initially disabled: cooked all the same, listed in disabled.txt (hidden until the
            // game's scripts enable them: NVForever on the Vita, phase 4).
            if p.flags & fnv_world::placed::ref_flags::INITIALLY_DISABLED != 0 {
                out.bump("initially disabled (cooked, hidden)");
                disabled_txt += &format!("{r:08X}\n");
            }
            if let (Some((x, y, rad)), Place::Exterior(_)) = (near, place) {
                if ((p.position[0] - x).powi(2) + (p.position[1] - y).powi(2)).sqrt() > rad {
                    continue;
                }
            } else if near.is_some() {
                continue;
            }
            (place, p)
        };
        let Some(base) = p.base else { continue };
        // Appearance: skeleton, parts (model, texture override, tint), headgear, scale, name.
        let resolved = if &sig == b"ACHR" {
            resolver.resolve(FormId(base), FormId(r)).ok().map(|a| {
                let mut skin = skin_of(&mut out, &a);
                // FaceGen (NVForever's rules, the race's coefficients added): the face's
                // shape on the head and its parts, the face's tint in its own texture.
                skin.shape = a.shape_facegen(true);
                let face = a.parts.iter().find(|p| p.role == "head:head").and_then(|h| {
                    let fgts = a.skin_fgts(true)?;
                    face_texture(&mut out, &h.model, h.texture.as_deref()?, &fgts)
                });
                if face.is_some() {
                    skin.head_mul = None;
                }
                if std::env::var("NVV_DEBUG_NPC").is_ok_and(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok() == Some(r)) {
                    eprintln!("NPC {r:08X} {:?}: hair colour {:?}, FaceGen {:?}, face texture {face:?}", a.edid, a.hair_color, a.facegen.as_ref().map(|f| (f.fggs.len(), f.fgga.len(), f.fgts.len())));
                    for pt in &a.parts {
                        eprintln!("  {} {} {:?}", pt.role, pt.model, pt.texture);
                    }
                }
                let parts: Vec<PartSpec> = a
                    .parts
                    .iter()
                    .map(|pt| PartSpec {
                        model: pt.model.clone(),
                        texture: if pt.role == "head:head" && face.is_some() { face.clone() } else { pt.texture.clone() },
                        tint: if pt.role == "hair" || pt.role == "head_part" { a.hair_color } else { None },
                        skin_mul: match pt.role.as_str() {
                            "head:head" => skin.head_mul,
                            "body:upper_body" => skin.body_mul,
                            "body:left_hand" | "body:right_hand" => skin.hand_mul,
                            _ => None,
                        },
                        filter: None,
                        swaps: swaps_of(resolver.actors, pt, a.female),
                    })
                    .collect();
                let name = full_name(&lo, a.npc.0).or(a.edid.clone()).unwrap_or_default();
                (a.skeleton.clone(), parts, a.hat, a.height as f32, name, Some(skin), a.npc.0)
            })
        } else {
            resolver.resolve_creature(FormId(base), FormId(r)).ok().map(|a| {
                let parts = a.parts.iter().map(|pt| PartSpec { model: pt.model.clone(), texture: pt.texture.clone(), tint: None, skin_mul: None, filter: None, swaps: Vec::new() }).collect();
                let name = full_name(&lo, a.creature.0).or_else(|| full_name(&lo, a.body.0)).or(a.edid.clone()).unwrap_or_default();
                (a.skeleton.clone(), parts, false, a.base_scale as f32, name, None, a.body.0)
            })
        };
        let Some((skel_path, parts, hat, height, name, skin, resolved_base)) = resolved else {
            out.bump("appearance not resolved");
            continue;
        };
        if fnv_actor::resolve::is_editor_marker(&skel_path) {
            out.bump("editor-marker skeleton");
            continue;
        }
        let Some((skel_name, sk)) = out.skeleton(&skel_path) else { continue };
        out.defer = Some(skel_path.clone());
        if let Some(id) = body_forms.body_parts_for(FormId(resolved_base), &skel_path) {
            gore_map.insert(base, id.0);
        }
        // The skeleton's body parts (BPTD: the bone each hangs from, its damage multiplier,
        // the head), once per skeleton: `actors/bodyparts/<stem>.txt`, lines
        // `part <bone> <damage mult> <head 0|1> <name>`.
        if parts_done.insert(skel_name.clone()) {
            if let Some(bp) = body_forms.body_parts_for(FormId(resolved_base), &skel_path).and_then(|id| body_forms.body_parts.get(&id)) {
                let mut text = String::new();
                for p in &bp.parts {
                    let Some(&b) = p.node.as_deref().and_then(|n| sk.by_name.get(n)) else { continue };
                    let h = p.hit_part();
                    // Then its VATS base chance (To Hit Chance) and size against a torso
                    // (fnv_combat::vats::part_size).
                    text += &format!(
                        "part {b} {:.2} {} {} {} {:.2}\n",
                        h.damage_mult,
                        h.head as u8,
                        p.name.as_deref().unwrap_or("-").replace(' ', "_"),
                        p.to_hit_chance,
                        fnv_combat::vats::part_size(p.actor_value.as_deref().map(|s| s.replace(' ', "")).as_deref())
                    );
                }
                if !text.is_empty() {
                    out.write("bodyparts", &skel_name.replace(".nvb", ".txt"), text.as_bytes());
                    out.bump("body part sets");
                }
            }
        }
        let mut key = format!("{skel_path}|{hat}");
        for p in &parts {
            let q = |m: Option<[f32; 3]>| m.map(|m| m.map(|v| (v * 50.0).round() as i32));
            key += &format!("|{}:{}:{:?}:{:?}", p.model, p.texture.as_deref().unwrap_or(""), p.tint, q(p.skin_mul));
            key += &nvv_mesh::swaps::key(&p.swaps);
        }
        if let Some(s) = &skin {
            key += &format!("|{:?}{:?}", s.body_texture, s.hand_texture);
            // The skin shapes of what is worn take the wearer's tone: people of one look and
            // different tones shared whichever was made first (2026-12-24).
            let q = |m: Option<[f32; 3]>| m.map(|m| m.map(|v| (v * 50.0).round() as i32));
            key += &format!("|{:?}{:?}", q(s.body_mul), q(s.hand_mul));
            if let Some(f) = &s.shape {
                for v in f.fggs.iter().chain(&f.fgga) {
                    key += &format!("|{v:.3}");
                }
            }
        }
        let Some(model) = out.model(&key, &sk, &parts, hat, skin.as_ref()) else {
            out.bump("models empty");
            continue;
        };
        // Its layers, when the game may change its clothes.
        if &sig == b"ACHR" && std::env::var("NVV_NO_OUTFITS").is_err() {
            if let Some(c) = dressers.as_ref().and_then(|d| d.candidates(r, base)) {
                let worn = resolver.resolve(FormId(base), FormId(r)).map(|a| a.worn).unwrap_or_default();
                outfits_txt += &outfits::layers(&mut out, &resolver, base, r, &sk, &skel_path, &c, &worn);
            }
        }
        let anim = out.idle(&skel_path, &sk);
        let run = out.run(&skel_path, &sk);
        if let Some(w) = out.walk(&skel_path, &sk).filter(|w| Some(w) != run.as_ref()) {
            walk_txt += &format!("{r:08X} {w}\n");
        }
        // Its skeleton's limping clips (`actors/hurt.txt`), once a skeleton.
        if !hurt.contains_key(&skel_name) {
            let h = out.hurt(&skel_path, &sk);
            hurt.insert(skel_name.clone(), h);
            if let Some(d) = out.death(&skel_path, &sk) {
                deaths.insert(skel_name.clone(), d);
            }
        }
        let attack = if &sig == b"ACRE" { out.attack(&skel_path, &sk) } else { None };
        let st = combat_stats(&lo, resolved_base, &sig);
        if &sig == b"ACRE" {
            for (k, soun) in creature_sounds(&lo, resolved_base) {
                let Some(files) = sound_files(&lo, &mut out, soun, &mut sound_cache, &listing) else { continue };
                let name = SOUND_TYPES.iter().find(|t| t.0 == k).map_or("?", |t| t.1);
                if !sounds_txt.ends_with(&format!("{r:08X} {name} {files}\n")) {
                    sounds_txt += &format!("{r:08X} {name} {files}\n");
                }
            }
        }
        // A corpse's stored pose (XRGD), read as NVForever reads it for the human skeleton
        // (dead-on-spawn.md §5, engine `authored_pose`): entry k is the k-th ragdoll body;
        // entry 0, the root body `Bip01 NonAccum`, lies at the reference turned by the
        // reference's rotation then its own; the others are their bone's transform under
        // its parent node. Only where the root body is `Bip01 NonAccum` (a creature's
        // skeleton reads otherwise and is left to fall) and there is one entry a body.
        if let Some(bones) = fnv_world::xrgd::stored(&lo, r) {
            let bodies = bodies_of
                .entry(skel_path.clone())
                .or_insert_with(|| {
                    let bytes = out.vfs.read(&skel_path)?;
                    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
                    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
                    let names: Option<Vec<String>> = fnv_collide::nif::extract_collision(&file, &dec).objects.iter().map(|o| o.node_name.clone()).collect();
                    names
                })
                .clone();
            match bodies {
                Some(b) if b.len() == bones.len() && b.first().is_some_and(|n| n.eq_ignore_ascii_case("Bip01 NonAccum")) => {
                    let scale = p.scale * if height > 0.0 { height } else { 1.0 };
                    poses_txt += &format!("pose {r:08X} {} {} {} {} {} {} {scale}\n", p.position[0], p.position[1], p.position[2], p.rotation[0], p.rotation[1], p.rotation[2]);
                    for (name, bone) in b.iter().zip(&bones) {
                        poses_txt += &format!("body {} {} {} {} {} {} {name}\n", bone.position[0], bone.position[1], bone.position[2], bone.angles[0], bone.angles[1], bone.angles[2]);
                    }
                    out.bump("corpses posed");
                }
                _ => out.bump("corpses with a pose not read (creature skeletons, counts)"),
            }
        }
        placed.push(Placed {
            form_id: r,
            place,
            pos: p.position,
            rot: p.rotation,
            scale: p.scale * if height > 0.0 { height } else { 1.0 },
            skeleton: skel_name,
            model,
            anim,
            run,
            attack,
            health: st.health,
            damage: st.damage,
            aggression: st.aggression,
            aggro_radius: st.aggro_radius,
            name: name.trim().to_string(),
        });
        if &sig == b"ACHR" {
            out.bump("NPCs placed");
        } else {
            out.bump("creatures placed");
        }
    }
    println!("listed {} actors and {} models in {:.1} s", placed.len(), out.queue.len(), t1.elapsed().as_secs_f32());
    out.paint_faces();
    let empty = out.bake_queue();
    if !empty.is_empty() {
        // Nothing to draw: those actors are left out, and those layers are none.
        let before = placed.len();
        placed.retain(|p| !empty.contains(&p.model));
        *out.stats.entry("models empty").or_default() += before - placed.len();
        outfits_txt = without_models(&outfits_txt, &empty);
    }
    let text: String = placed.iter().map(|p| p.line() + "\n").collect();
    std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("actors.txt"), text).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("walk.txt"), &walk_txt).unwrap();
    let hurt_txt: String = hurt.iter().filter(|(_, h)| h.walk.is_some() || h.run.is_some()).map(|(s, h)| fmt::hurt_line(s, h)).collect();
    println!("limping clips: {} skeletons", hurt_txt.lines().count());
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("hurt.txt"), &hurt_txt).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join(fmt::deaths::FILE), fmt::deaths::write(&deaths)).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("gore_map.txt"), gore_map.iter().map(|(b, p)| format!("{b:08X} {p:08X}\n")).collect::<String>()).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("outfits.txt"), &outfits_txt).unwrap();
    println!("outfits: {} people in layers, {} armour layers", outfits_txt.lines().filter(|l| l.starts_with("npc ")).count(), outfits_txt.lines().filter(|l| l.starts_with("wear ")).count());
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("poses.txt"), &poses_txt).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("disabled.txt"), &disabled_txt).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("sounds.txt"), &sounds_txt).unwrap();
    let faces_txt: String = out.face_lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("faces.txt"), &faces_txt).unwrap();
    println!("faces: {} head parts in models", out.face_lines.len());
    println!("sounds: {} lines, {} sound records", sounds_txt.lines().count(), sound_cache.len());
    println!("cooked in {:.1} s: {:?}", t1.elapsed().as_secs_f32(), out.stats);
}

#[cfg(test)]
mod queue_tests {
    use super::without_models;

    #[test]
    fn a_head_keeps_its_own_skin() {
        use fnv_actor::resolve::WornSkin;
        let (head, body, hand) = (r"textures\characters\male\headhuman.dds", r"textures\characters\male\upperbodymale.dds", r"textures\characters\male\handmale.dds");
        assert!(super::skin_on(Some(head), head).is_none());
        assert!(super::skin_on(Some("Textures/Characters/Male/HeadHuman.dds"), head).is_none());
        // What is worn, and the race's own body and hands, as before.
        assert!(matches!(super::skin_on(None, head), Some(WornSkin::Body)));
        assert!(matches!(super::skin_on(Some(body), body), Some(WornSkin::Body)));
        assert!(matches!(super::skin_on(Some(hand), hand), Some(WornSkin::Hand)));
    }

    #[test]
    fn empty_models_leave_the_outfits() {
        let empty = ["b.nvm".to_string(), "h.nvm".to_string()].into();
        let text = "npc 1 a.nvm b.nvm - - - 5\nwear 1 5 b.nvm h\nnpc 2 h.nvm - - - - -\nwear 2 5 a.nvm -\n";
        assert_eq!(without_models(text, &empty), "npc 1 a.nvm - - - - 5\nwear 1 5 - h\n");
    }
}
