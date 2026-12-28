//! Placed actors (`cooked/actors`): their models skinned on the GPU with up to 64 palette bones
//! and four influences per vertex, posed by their idle clip sampled on the CPU (rotations
//! slerped and translations blended between the cooked frames, then composed down the
//! skeleton). Lit, fogged and graded like the world (the world's fragment shader).

use crate::{GpuPart, Lighting, Renderer, ATTR_BONES, ATTR_WEIGHTS};
use glam::{Affine3A, Mat4, Quat, Vec3, Vec4};
#[path = "darkglow.rs"]
mod darkglow;
#[path = "sockets.rs"]
mod sockets;
use nvv_cooked::actors::{self as fmt, AnimFile, ModelFile, Placed, Pose, SkeletonFile};
use nvv_cooked::interiors::Place;
use nvv_cooked::looks::State;
use nvv_mesh::Alpha;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

/// Model files read at once on the workers, at most.
const MAX_MODEL_READS: usize = 2;
/// Times a worker asks again for textures of a model that came back empty.
const READS_AGAIN: u8 = 3;
/// How often a model, clip or skeleton the card refused is asked for again.
const READS_REFUSED: u8 = 20;
/// As many at once, and that long on uploads a frame, behind a loading picture.
const LOADING_MODEL_READS: usize = 6;
const LOADING_UPLOAD_MS: f32 = 16.0;
/// Main-thread time per frame for uploading read models.
const UPLOAD_BUDGET_MS: f32 = 4.0;

/// A model read and parsed on a worker, with the texture files it names that were not
/// uploaded yet.
type ModelLoad = (String, Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>);

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
uniform highp vec3 u_origin;
uniform mediump vec3 u_sun_dir;
//FOG
uniform highp vec4 u_pal[192];
#ifdef MARKED
uniform highp vec4 u_hl;
uniform lowp vec4 u_hlcol;
#endif
uniform lowp vec4 u_skin_tint;
uniform lowp float u_opacity;
#ifdef LAMP
uniform highp vec4 u_point;
uniform mediump vec3 u_point_col;
#endif
uniform mediump vec3 u_ambient;
uniform mediump vec3 u_sun_col;
// The fog's colour through the grade, but for its offset (`crate::fog_through`).
uniform mediump vec3 u_fog_col;
uniform mediump vec3 u_grade_off;
#ifdef FALL
// A view-angle falloff, as the world's shader has it (`crate::VS`).
uniform highp vec4 u_fall;
#endif
#ifdef LOOK
uniform mediump vec4 u_look;
uniform highp vec4 u_look_uv;
#endif
attribute highp vec3 a_pos;
attribute mediump vec3 a_nrm;
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
attribute mediump vec4 a_bones;
attribute mediump vec4 a_weights;
varying highp vec2 v_uv;
// The light and what the fog adds, worked out here as the world's are (`crate::VS`): robots that
// fill the view in the Securitron vault took the Vita 30 ms a frame pixel by pixel (2026-12-28).
varying mediump vec4 v_lit;
varying mediump vec4 v_add;
#ifdef SHINE
// (specular strength, environment strength).
uniform mediump vec2 u_shine;
varying mediump vec4 v_nrm;
varying mediump vec4 v_half;
#endif
#ifdef MARKED
mediump float hl_at(highp float b) {
    highp float g = floor(b * 0.0625);
    highp float m = g < 1.5 ? (g < 0.5 ? u_hl.x : u_hl.y) : (g < 2.5 ? u_hl.z : u_hl.w);
    highp float bit = b - g * 16.0;
    m *= (bit >= 8.0) ? 0.00390625 : 1.0;
    bit -= (bit >= 8.0) ? 8.0 : 0.0;
    m *= (bit >= 4.0) ? 0.0625 : 1.0;
    bit -= (bit >= 4.0) ? 4.0 : 0.0;
    m *= (bit >= 2.0) ? 0.25 : 1.0;
    bit -= (bit >= 2.0) ? 2.0 : 0.0;
    m *= (bit >= 1.0) ? 0.5 : 1.0;
    highp float q = floor(m);
    return q - 2.0 * floor(q * 0.5);
}
#endif
void main() {
    highp vec4 p = vec4(a_pos, 1.0);
    int i0 = int(a_bones.x) * 3;
    int i1 = int(a_bones.y) * 3;
    int i2 = int(a_bones.z) * 3;
    int i3 = int(a_bones.w) * 3;
    // The four bones' rows are put together first, for the place and the normal alike.
    highp vec4 r0 = a_weights.x * u_pal[i0] + a_weights.y * u_pal[i1] + a_weights.z * u_pal[i2] + a_weights.w * u_pal[i3];
    highp vec4 r1 = a_weights.x * u_pal[i0 + 1] + a_weights.y * u_pal[i1 + 1] + a_weights.z * u_pal[i2 + 1] + a_weights.w * u_pal[i3 + 1];
    highp vec4 r2 = a_weights.x * u_pal[i0 + 2] + a_weights.y * u_pal[i1 + 2] + a_weights.z * u_pal[i2 + 2] + a_weights.w * u_pal[i3 + 2];
    highp vec3 sp = vec3(dot(r0, p), dot(r1, p), dot(r2, p));
    mediump vec3 sn = vec3(dot(r0.xyz, a_nrm), dot(r1.xyz, a_nrm), dot(r2.xyz, a_nrm));
    // About the origin, as the world is drawn (`crate::about_origin`): the camera, so `rp` is the way from it.
    highp vec4 rp = u_model * vec4(sp, 1.0);
    highp float away = length(rp.xyz);
    gl_Position = u_viewproj * rp;
    mediump vec3 n = normalize((u_model * vec4(sn, 0.0)).xyz);
    mediump float sun = max(dot(n, u_sun_dir), 0.0);
    mediump vec3 light = u_ambient + u_sun_col * sun;
#ifdef LAMP
    highp vec3 pd = (u_point.xyz - u_origin) - rp.xyz;
    highp float pl = length(pd);
    light += u_point_col * ((0.5 + 0.5 * dot(n, pd / max(pl, 1.0))) * clamp(1.0 - pl / max(u_point.w, 1.0), 0.0, 1.0) * step(1.0, u_point.w));
#endif
    v_uv = a_uv;
    lowp vec3 skin = mix(a_col.rgb, u_skin_tint.rgb, u_skin_tint.a);
    mediump vec4 col = vec4(skin, a_col.a * u_opacity);
#if defined(MARKED) || defined(FALL) || defined(SHINE)
    mediump vec3 to_eye = rp.xyz / -max(away, 0.001);
#endif
#if defined(MARKED) || defined(SHINE)
    // A Fresnel rim (the edges turned from the eye glow).
    mediump float rim = pow(1.0 - max(dot(n, to_eye), 0.0), 2.2);
#endif
#ifdef MARKED
    // V.A.T.S.: the picked part (the vertices carried mostly by its bones, u_hl per palette
    // slot) filled in the HUD's colour u_hlcol; the rest of the body as it is (the original
    // neither tints nor darkens the target). All in this shader, folded into the vertex
    // colour: a varying of its own for it, read by the shared fragment shader, stretched
    // the lit part's models on the Vita (vitaGL, device 2026-12-01).
    mediump float h = u_hlcol.a > 0.0
        ? dot(a_weights, vec4(hl_at(a_bones.x), hl_at(a_bones.y), hl_at(a_bones.z), hl_at(a_bones.w)))
        : 0.0;
    // The picked part filled and its
    // rim brighter, the rest of the target only a faint rim so its outline reads in the
    // dark (u_hlcol.a: the pulse; 0 for every other actor).
    mediump float sel = step(0.5, h) * u_hlcol.a;
    mediump float edge = step(0.001, u_hlcol.a) * (1.0 - step(0.5, h)) * 0.4 * rim;
    lowp vec3 lit = u_hlcol.rgb * (1.5 + 0.9 * rim);
    col.rgb = mix(skin, lit, clamp(sel * (0.65 + 0.35 * rim) + edge, 0.0, 1.0));
#endif
#ifdef FALL
    // [NOLIGHT006.vso] (`nvv_cooked::falloff::opacity`).
    highp float side = clamp((abs(dot(n, to_eye)) - u_fall.x) * u_fall.y, 0.0, 1.0);
    col.a *= u_fall.z + u_fall.w * side * side * (3.0 - 2.0 * side);
#endif
#ifdef LOOK
    // What a sequence makes of this batch (`nvv_cooked::looks`).
    col *= u_look;
    v_uv = (a_uv - 0.5) * u_look_uv.zw + 0.5 + u_look_uv.xy;
#endif
    mediump float fog = fog_share(away);
    // People and what they carry have no light baked in: their vertex colour is their own, the
    // tone of the skin on bodies and hands. Lit by a lamp without it, hands and necks went pale
    // beside the face, whose tone is in its picture.
    v_lit = vec4(col.rgb * light * (1.0 - fog), col.a);
    v_add = vec4(u_fog_col * fog + u_grade_off, 1.0);
#ifdef SHINE
    // The highlight comes in with the light: cut off at the shadow's edge, it went on and off all
    // over a shirt the sun only grazed. What metal mirrors is stronger at grazing angles.
    v_nrm = vec4(n, u_shine.y * (0.25 + 0.75 * rim) * (1.0 - fog));
    v_half = vec4(normalize(u_sun_dir + to_eye), u_shine.x * clamp(sun * 5.0, 0.0, 1.0) * (1.0 - fog));
#endif
}
"#;

/// Actors are drawn within this distance of the camera.
pub const ACTOR_DISTANCE: f32 = 9000.0;

#[derive(Clone, Copy, Default)]
pub(crate) struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    origin: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    haze: Option<glow::UniformLocation>,
    pal: Option<glow::UniformLocation>,
    hl: Option<glow::UniformLocation>,
    hlcol: Option<glow::UniformLocation>,
    skin_tint: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha_ref: Option<glow::UniformLocation>,
    ambient: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 3],
    point: Option<glow::UniformLocation>,
    point_col: Option<glow::UniformLocation>,
    shine: Option<glow::UniformLocation>,
    gloss: Option<glow::UniformLocation>,
    high: Option<glow::UniformLocation>,
    mirror: Option<glow::UniformLocation>,
    fall: Option<glow::UniformLocation>,
    look: Option<glow::UniformLocation>,
    look_uv: Option<glow::UniformLocation>,
}

/// What the actor shader's programs were last given ([`draw_model_skin`], which alone sets
/// their uniforms): the camera and the light are one for a whole crowd, given to each program
/// once and not with every model.
#[derive(Default)]
pub(crate) struct Given {
    /// The view, the camera and the place's light ([`Lighting::numbers`]).
    frame: Option<(Mat4, Vec3, [f32; 26])>,
    programs: [GivenOne; PROGRAMS],
}

#[derive(Clone, Copy)]
struct GivenOne {
    /// It has `Given::frame`.
    frame: bool,
    /// Unlit, and how it is put on the picture.
    put: Option<(bool, Alpha)>,
    shine: [f32; 3],
    edge: f32,
    fall: u8,
    ambient: Option<Vec3>,
    /// The light the shine is of: the ambient and the sun's.
    sky: Option<(Vec3, Vec3)>,
    /// The point light and its colour.
    point: Option<([f32; 4], Vec3)>,
    /// The marked bones, their colour, the skin's tint, the opacity.
    body: [f32; 13],
}

impl Default for GivenOne {
    fn default() -> Self {
        GivenOne { frame: false, put: None, ambient: None, sky: None, point: None, shine: [f32::NAN; 3], edge: f32::NAN, fall: 0, body: [f32::NAN; 13] }
    }
}

/// The actor shader's variants: plain, cut out, with a view-angle falloff, with a look a
/// sequence drives (all of these at once).
pub(crate) const PROGRAMS: usize = 3 * KINDS;
/// What they do; each as it is, then each with a lamp's light, then each marked in V.A.T.S. as well: that alone is
/// more work for a corner than all the rest (the Vita, 2026-12-28).
const KINDS: usize = 5;

#[derive(Clone)]
struct SkelRt {
    parents: Vec<Option<usize>>,
    bind_local: Vec<Affine3A>,
    orig_bind_local: Vec<Affine3A>,
    inv_bind_world: Vec<Affine3A>,
    /// The node a held weapon hangs from (`Weapon`, else the right hand).
    weapon_bone: Option<usize>,
    names: Vec<String>,
    /// The upper body: `Bip01 Spine` and the bones under it (a clip laid over another
    /// moves only these: aiming over walking).
    upper: Vec<bool>,
    /// The accumulation root (`Bip01`): the bone a walk or run clip moves forward. The game
    /// takes that travel out of the clip and moves the actor itself; drawn with it, actors
    /// slid forward through each cycle and snapped back at its end (2026-11-28).
    accum: Option<usize>,
}

/// Backport of worker-prepared rigs (vita/nvv-game/src/cell_loader.rs,
/// take_rig, and actor_anim.rs). Only the CPU data crosses threads. A cache miss
/// in a streamed draw used to open, inflate and compose a skeleton on the GL thread.
/// Two jobs including completed but uncollected results, shared across the world.
struct RigReads {
    pending: HashSet<String>,
    tx: Sender<(String, Option<SkelRt>)>,
    rx: Receiver<(String, Option<SkelRt>)>,
}

impl RigReads {
    fn new() -> Self {
        let (tx, rx) = channel();
        Self { pending: HashSet::new(), tx, rx }
    }

    fn request(&mut self, dir: &Path, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.request_up_to(dir, name, spawn, 2);
    }

    /// As `request`, with up to `most` reads in flight.
    fn request_up_to(&mut self, dir: &Path, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>), most: usize) {
        if self.pending.len() >= most || self.pending.contains(name) {
            return;
        }
        self.pending.insert(name.to_owned());
        let (dir, name, tx) = (dir.to_owned(), name.to_owned(), self.tx.clone());
        spawn(Box::new(move || {
            let rig = nvv_cooked::again::tried(|| read_rig(&dir, &name)).flatten();
            let _ = tx.send((name, rig));
        }));
    }

    fn collect(&mut self, cache: &mut HashMap<String, Option<Rc<SkelRt>>>, mut refused: impl FnMut(&str) -> bool) {
        while let Ok((name, rig)) = self.rx.try_recv() {
            self.pending.remove(&name);
            if rig.is_none() && refused(&name) {
                continue;
            }
            // Gameplay may already have loaded and adjusted the bind pose.
            cache.entry(name).or_insert_with(|| rig.map(Rc::new));
        }
    }
}

/// Whether a file that was not read is to be asked for again: the cook has it, and the card
/// refused it now (it does now and then on the Vita). Kept as missing after one refusal, whoever
/// needed it was invisible until the game was started again.
fn refused(dir: &Path, counts: &mut HashMap<(&'static str, String), u8>, sub: &'static str, name: &str) -> bool {
    let n = counts.entry((sub, name.to_string())).or_default();
    *n = n.saturating_add(1);
    *n <= READS_REFUSED && nvv_cooked::texpak::has_actor_file(dir, sub, name)
}

fn read_rig(dir: &Path, name: &str) -> Option<SkelRt> {
    let bytes = nvv_cooked::texpak::read_actor_file(dir, "skeletons", name)?;
    Some(skel_rt(&SkeletonFile::from_bytes(&bytes).ok()?))
}

struct ModelRt {
    palette: Vec<usize>,
    batches: Vec<GpuPart>,
    /// Unique texture slots retained by this model (non-empty for streamed world models).
    tex_ids: Vec<usize>,
    /// True for runtime-synthesized models (`add_model`: decals, custom faces, gore pieces),
    /// which are never dropped by `trim_away`.
    custom: bool,
    /// Per batch: the cooked model's batch it came from (they are drawn in another order).
    file_index: Vec<usize>,
    /// Per batch: the first index and the count of each level of detail.
    levels: Vec<[(u32, i32); 4]>,
    /// Per batch: drawn with no light on it (cooked alpha bit 0x10, a Securitron's face).
    unlit: Vec<bool>,
    /// Per batch: a worn model's skin (cooked bits 0x20 body, 0x40 hands): 0 none, 1 body,
    /// 2 hands.
    skin: Vec<u8>,
    /// Per batch: its shine (`shine_of`).
    shine: Vec<[f32; 3]>,
    /// Per batch: how its opacity follows the angle it is seen at (`nvv_cooked::falloff`), 0: not.
    falloff: Vec<u8>,
    /// Per batch: the shape whose look sequences drive, and its look at rest
    /// (`nvv_cooked::looks`); empty: none is.
    looks: Vec<Option<(String, [f32; 4])>>,
    center: Vec3,
    radius: f32,
    body_size: (f32, f32),
    /// Half its size along its own axes.
    half: Vec3,
    /// Its blended batches add their light (a muzzle flash; cooked alpha 3).
    additive: bool,
    /// Every cooked batch's texture and alpha (the dismemberment caps, not uploaded, too).
    file_batches: Vec<(Option<usize>, Alpha)>,
}

/// An actor's own copies of some batches of a model, drawn instead of the shared ones: its
/// body without the parts that are gone, the caps of the parts that are (`cut_begin`).
#[derive(Default)]
pub struct CutSet {
    /// Cooked batches replaced (or, past the model's uploaded ones, a cap added).
    parts: Vec<(usize, GpuPart)>,
    /// Cooked batches not drawn at all.
    hide: Vec<usize>,
}

/// An actor's skeleton and pose as it is drawn now, for what is cut from it.
pub struct SkinPose {
    pub names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    /// Each bone's matrix in the world.
    pub bone_world: Vec<Mat4>,
    /// Each bone's skinning matrix in the world (the bone's x the inverse of its bind).
    pub skin: Vec<Mat4>,
}

struct AnimRt {
    fps: f32,
    bones: Vec<usize>,
    frames: nvv_cooked::actors::Frames,
}

fn affine(p: &Pose) -> Affine3A {
    Affine3A::from_scale_rotation_translation(Vec3::splat(p.s), Quat::from_xyzw(p.q[1], p.q[2], p.q[3], p.q[0]).normalize(), Vec3::from(p.t))
}

/// What an actor is doing, for its clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clip {
    Idle,
    Walk,
    Run,
    Attack,
    /// On a seat: the seated loop of its skeleton (`ActorSet::sit`), else its idle.
    Sit,
}

/// The clip file an actor plays for `clip`: its walk (`walk.txt`, or its limping walk),
/// else its run; its run (`run`: its limping run, else its own), else its idle; its
/// attack, else its idle.
fn clip_file<'a>(p: &'a Placed, walk: Option<&'a String>, run: Option<&'a String>, clip: Clip) -> Option<&'a str> {
    match clip {
        Clip::Walk => walk.map(String::as_str).or(run.map(String::as_str)).or(p.run.as_deref()).or(p.anim.as_deref()),
        Clip::Run => run.map(String::as_str).or(p.run.as_deref()).or(p.anim.as_deref()),
        Clip::Attack => p.attack.as_deref().or(p.anim.as_deref()),
        Clip::Idle | Clip::Sit => p.anim.as_deref(),
    }
}

/// `IgnoreCrippledLimbs`, the actor value that keeps crippled limbs from slowing an actor
/// (ActorValue::Index 72, fnv_decomp include/ActorValue.h).
pub const IGNORE_CRIPPLED_LIMBS: u16 = 72;

/// The share of its speed an actor keeps on `crippled_legs` crippled legs (Left and Right
/// Mobility Condition, actor values 29 and 30, at 0 or below): 1, then
/// `fMoveOneCrippledLegSpeedMult` (0.85) with one, `fMoveTwoCrippledLegsSpeedMult` (0.75)
/// with both; 1 whatever the legs with `IgnoreCrippledLimbs`. Ported from
/// GamePlayFormulas::GetActorWalkSpeed @fnv 0x00647d10 (src/fallout_shared/
/// gameplayformulas.cpp: the two legs' GetBodyPartCondition @fnv 0x00646800, 0 when
/// crippled, summed; AV 0x48 sets the share back to 1 unless over-encumbered); values
/// from FalloutNV.esm (NVForever docs/spec-notes/crippled-limbs.md §1, §4).
pub fn leg_speed_mult(crippled_legs: usize, ignore_crippled: bool) -> f32 {
    if ignore_crippled {
        return 1.0;
    }
    match crippled_legs {
        0 => 1.0,
        1 => 0.85,
        _ => 0.75,
    }
}

/// Whether an actor's legs keep it from running: both crippled, unless it has
/// `IgnoreCrippledLimbs`. Ported from Actor::CalculateCachedConditionPreventsRun
/// @fnv 0x008847c0 (src/fallout/ai/actor.cpp: both legs' GetBodyPartCondition
/// @fnv 0x00646800 at 0). The decomp reads AV 0x48 there as also preventing the run;
/// Actor::MobilityConditionModifiedCallback @fnv 0x008b9830 and GetActorWalkSpeed
/// @fnv 0x00647d10 both read 0x48 as "the legs do not count", so it is read so here.
pub fn legs_prevent_run(crippled_legs: usize, ignore_crippled: bool) -> bool {
    !ignore_crippled && crippled_legs >= 2
}

/// Seconds a clip change takes to blend from the pose shown into the new clip [design: the
/// game crosses between clips; the length is a guess].
const BLEND: f32 = 0.25;
/// The Rust port's body LOD (`vita/nvv-game/src/actor_anim.rs`): farther, the last pose kept.
/// Its distances (3000, 1200, 2200) are widened: people 17 m off moved their legs every
/// second frame while they walked on every frame, and past 43 m slid without moving them
/// (the user's Vita session, 2026-12-22: "stuttery"); 4.6 people are drawn on average there
/// and 12 at most, 0.5 ms of poses.
const ANIMATE_WITHIN: f32 = ACTOR_DISTANCE;
/// Within this, posed every frame (the Rust port: Vita only; this renderer is the Vita's).
const SKIN_EVERY_FRAME_WITHIN: f32 = 3000.0;
/// Beyond this (and within `ANIMATE_WITHIN`) posed every third frame, else every second.
const SKIN_EVERY_THIRD_BEYOND: f32 = 5000.0;
/// The furthest a head turns to look at something, radians (neck and head together)
/// [design].
const LOOK_LIMIT: f32 = 1.05;

/// An object drawn with a texture the game's scripts swapped onto it (SwapTexture: the
/// psych test's card), while the game has it in the world.
#[derive(Clone, Debug)]
pub struct SwapObject {
    pub place: Place,
    pub world: Mat4,
    /// One-bone model in `actors/models`.
    pub model: String,
    /// Its number: what lies under it may change its size before it is drawn.
    pub texture: Option<usize>,
    pub shown: bool,
}

/// An object that moves in place (`nvv_cooked::objects`: a door that opens where it
/// stands, an object scripts animate): drawn from its own nodes with the clip it plays.
#[derive(Clone, Debug)]
pub struct AnimObject {
    pub place: Place,
    pub world: Mat4,
    /// Its nodes (`actors/skeletons`) and its model bound to them (`actors/models`).
    pub skeleton: String,
    pub model: String,
    /// The clip it plays, seconds into it and whether it holds at its end (a clamped
    /// sequence); none: its stored pose.
    pub clip: Option<(String, f32, bool)>,
    pub shown: bool,
    /// Shown from far off by the player's region (`nvv_cooked::imposters`): at any distance.
    pub afar: bool,
}

/// The models an actor is drawn from when its clothes changed in play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub models: Vec<String>,
    pub body: Option<String>,
    pub hands: Option<String>,
    /// A colour each layer is drawn in instead of its own (hair and beards cooked white,
    /// HCLR × 2), by position in `models`; empty: none.
    pub tints: Vec<Option<[f32; 3]>>,
}

/// Packs the 64-bone V.A.T.S. highlight mask into 4 × 16-bit integer bitmasks (`0..=65535.0`)
/// stored in a single `highp vec4 u_hl` uniform instead of `float u_hl[64]`.
fn pack_part_mask(palette: &[usize], parents: &[Option<usize>], part: Option<usize>) -> [f32; 4] {
    let Some(part) = part else { return [0.0; 4] };
    let mut bits = [0u16; 4];
    for (slot, &bone) in palette.iter().take(64).enumerate() {
        let mut b = bone;
        for _ in 0..parents.len() {
            if b == part {
                bits[slot >> 4] |= 1u16 << (slot & 15);
                break;
            }
            let Some(parent) = parents.get(b).copied().flatten() else { break };
            b = parent;
        }
    }
    bits.map(|w| w as f32)
}

/// A placed actor as the game moves it: where it is, how it faces, its health and clip.
#[derive(Clone, Copy, Debug)]
pub struct ActorState {
    pub pos: Vec3,
    /// The z rotation as the records store it (radians, clockwise from north).
    pub rot_z: f32,
    pub health: f32,
    pub max_health: f32,
    pub clip: Clip,
    /// Seconds into the current clip.
    pub anim_t: f32,
    pub dead: bool,
    /// 0 standing .. 1 lying (the fall after death).
    pub fall: f32,
}

/// Statistics for the log.
#[derive(Default, Clone, Copy, Debug)]
pub struct ActorStats {
    pub placed: usize,
    pub drawn: usize,
    pub models_loaded: usize,
    pub triangles: u64,
}

/// How fast an actor goes, units a second over the ground (legs whole).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    pub walk: f32,
    pub run: f32,
    /// What it keeps of its run clip's own speed in a fight.
    pub fight: f32,
    /// How much faster its walk and run clips play than they were made.
    pub clip: f32,
    /// Its clips' own speeds are its walk and run (a creature's), not the people's.
    pub creature: bool,
}

/// A thing an actor holds while an idle plays: its model, the clip of its parts (by palette
/// slot; None: they rest) and the bone it hangs from.
#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    pub model: String,
    pub parts: Option<String>,
    pub bone: String,
}

pub struct ActorSet {
    /// The world's set (`load`), whose draw is timed by part; the player's rigs (`empty`) are not.
    timed: bool,
    /// The near scan's list, kept between frames (sized on the main thread, `par`).
    near_buf: Vec<usize>,
    /// The last pose of bodies beyond `SKIN_EVERY_FRAME_WITHIN`, for the frames they keep it.
    pose_kept: HashMap<usize, Rc<Vec<Affine3A>>>,
    /// The bone palettes made from that kept pose, by model (its address): a frame that keeps
    /// the pose draws with them as they were, instead of building them again (the user's
    /// port: vita/nvv-game/src/gfx.rs `present_actor`/`retain_actor` and
    /// src/actor_draw_cache.rs, an unchanged pose re-presented without new positions).
    pal_kept: HashMap<usize, (Vec<usize>, Rc<Vec<Vec<f32>>>)>,
    /// Frames drawn (the LOD's stagger).
    lod_frame: u32,
    /// The level each was last drawn at (`cooked::steady`): people, loose things, moving ones.
    levels: [HashMap<usize, u8>; 3],
    dir: PathBuf,
    /// The interiors' lamps by cell: what moves in a room is lit by them ([`crate::lamps`]).
    pub lamps: HashMap<u32, Vec<crate::lamps::Lamp>>,
    /// Each actor's walk clip (`actors/walk.txt`), when cooked.
    pub walk: Vec<Option<String>>,
    /// The limping walk and run by skeleton (`actors/hurt.txt`), when cooked.
    pub hurt: HashMap<String, fmt::HurtClips>,
    /// The clip whose look the dead of a skeleton have (`actors/deaths.txt`), and when each
    /// living actor with one was last drawn (its set's clock).
    deaths: HashMap<String, String>,
    lived: HashMap<usize, f32>,
    /// Actors on a crippled leg (set by the game, `World::npc_ai`): the share of
    /// their speed the legs leave them ([`leg_speed_mult`]). They move on their skeleton's
    /// limping clips where it has them, else on their usual ones (NVForever
    /// docs/spec-notes/actors.md §8.11).
    pub limping: HashMap<usize, f32>,
    /// Actors whose legs keep them from running ([`legs_prevent_run`]): they walk where
    /// they would run ([`ActorSet::run_speed`] is their walk's).
    pub no_run: HashSet<usize>,
    /// How fast each actor read so far goes (Speed Mult, armour, a creature's own clips);
    /// one not here goes at its clips' own pace.
    pub pace: HashMap<usize, Pace>,
    /// Actors not in the world now (disabled by the game's scripts): not drawn, shot or
    /// talked to.
    pub hidden: std::collections::HashSet<usize>,
    /// Actors drawn see-through by their scripts (`SetActorAlpha`: Dead Money's holograms,
    /// Lonesome Road's Marked Men): their opacity, below 1; at 0 not drawn (still in the
    /// world: shot and talked to as before).
    pub opacity: HashMap<usize, f32>,
    /// V.A.T.S.'s highlight: the actor, the skeleton bone of the part picked, its strength
    /// (0 to 1, pulsing) and its colour (New Vegas's HUD amber).
    pub highlight: Option<(usize, Option<usize>, f32, [f32; 3])>,
    /// The enemies a companion's Spotter perk marks while the player aims, and the glow's
    /// strength now and colour.
    pub spotted: std::collections::HashSet<usize>,
    pub spot_glow: (f32, [f32; 3]),
    pub placed: Vec<Placed>,
    pub states: Vec<ActorState>,
    skeletons: HashMap<String, Option<Rc<SkelRt>>>,
    /// A loading picture is up: more is read at once.
    pub loading: bool,
    /// The last [`Self::draw`]: where, and how many models, skeletons and people's clips it
    /// wanted that were not in yet.
    wanting: (Option<Place>, usize),
    rigs: RigReads,
    /// Skeletons asked for and not in memory, for the workers to read ([`Self::skeleton`]).
    rigs_wanted: Vec<String>,
    models: HashMap<String, Option<Rc<ModelRt>>>,
    anims: HashMap<String, Option<Rc<AnimRt>>>,
    programs: [(glow::Program, Uniforms); PROGRAMS],
    pub stats: ActorStats,
    /// Load models on the calling thread (the PC examples); else on workers.
    pub sync: bool,
    /// Models held in the hand (actor index → one-bone model in `actors/models`).
    pub held: HashMap<usize, String>,
    /// Weapons not in the hand but put away: the bone each hangs from and its place there;
    /// None: not shown (its package has it unequipped). [`Self::put_away`] sets one.
    pub away: HashMap<usize, Option<(usize, Affine3A)>>,
    /// Those with their weapon out: their weapon's own walk and run.
    pub armed: HashMap<usize, (Option<String>, Option<String>)>,
    // Player rigs only, keyed by their selected arm clip.
    weapon_motion: HashMap<String, (Rc<ModelRt>, Rc<AnimRt>)>,
    /// A change laid over an actor's whole pose (model space), its weapon included: the
    /// first-person arms brought up onto the eye down the sights (true iron sights), and
    /// people and creatures brought onto the ground under their feet.
    pub adjust: HashMap<usize, Mat4>,
    /// Models drawn at an actor's weapon node, each with its place under the node (the
    /// muzzle flash), while `attached_on`.
    pub attached: HashMap<usize, Vec<(String, Mat4)>>,
    pub attached_on: bool,
    /// A texture drawn on an actor instead of its own (the Pip-Boy's glass shows the menu).
    pub texture_override: HashMap<usize, glow::Texture>,
    /// The face a script put on an actor's screen (SetSecuritronExpression): this texture
    /// where its model draws one of `screen_faces`.
    pub screen_face: HashMap<usize, usize>,
    /// Every face a Securitron's screen can show (texture indices).
    pub screen_faces: Vec<usize>,
    /// A clip laid over an actor's upper body and its time (the player aiming while walking).
    pub overlay: HashMap<usize, (String, f32)>,
    pub(crate) overlay_whole: HashSet<usize>,
    /// An idle the game asks an actor to play (a speaker idle, a script's PlayIdle, a
    /// talking gesture): its clip, its time and its weight (0 to 1, its fades), laid over
    /// the bones the clip moves (the game's `crate::gameidles` drives it).
    pub idle_layer: HashMap<usize, (String, f32, f32)>,
    /// What an actor holds while its idle plays (ANIO), with the idle clip's time.
    pub props: HashMap<usize, (Vec<Prop>, f32)>,
    /// An actor standing (`Clip::Idle`) that turns on the spot: the turn clip played as its
    /// base clip instead of its idle, and how far in.
    pub turning: HashMap<usize, (String, f32)>,
    /// A speaking actor's own copies of its head parts' batches (by the cooked model's
    /// batch), their vertices moved by its lip sync (`face_begin`, `face_update`).
    face: HashMap<usize, (String, Vec<(usize, GpuPart)>)>,
    /// Bones a ragdoll moves, in the world (bone, matrix): they replace the clip's, and the
    /// bones under them follow (`nvv_ragdoll`).
    pub ragdoll: HashMap<usize, Vec<(usize, Mat4)>>,
    /// The seated loop by skeleton (`actors/sit.txt`): what an actor on a seat plays.
    pub sit: HashMap<String, String>,
    /// Each movement clip's speed over the ground, units a second (`actors/clip_speeds.txt`).
    pub speeds: HashMap<String, f32>,
    /// Each skeleton's forward length (`actors/forward.txt`, its BBX half depth).
    pub forward: HashMap<String, f32>,
    /// Each skeleton's bound, half sizes to the side, forward and up (`actors/bounds.txt`).
    pub bounds: HashMap<String, [f32; 3]>,
    /// An actor's own clip on furniture (getting on, the marker's loop, getting off),
    /// played for `Clip::Sit` instead of its skeleton's seated loop.
    pub seat_clip: HashMap<usize, String>,
    /// Actors whose next clip change is a cut, not a blend (furniture clips play in
    /// different frames, NVForever furniture.md §7).
    no_fade: std::collections::HashSet<usize>,
    /// Where an actor looks (a point in the world): its neck and head turn toward it within
    /// [`LOOK_LIMIT`], easing there and back.
    pub look_at: HashMap<usize, Vec3>,
    /// An actor drawn in layers (its clothes changed in play, `actors/outfits.txt`): the
    /// models drawn (the head first), and its bare body's and hands' models, whose skins its
    /// worn layers take.
    pub layers: HashMap<usize, Layers>,
    /// A speaking actor's head turn from its voice's lip file (pitch up, roll right, yaw to
    /// its right; radians), on top of its pose and its look (NVForever lipsync.md §5.1).
    pub nod: HashMap<usize, [f32; 3]>,
    /// What was cut from an actor (dismemberment): by actor, then by cooked model's name.
    cut: HashMap<usize, HashMap<String, CutSet>>,
    look_now: HashMap<usize, glam::Quat>,
    /// The clip each actor was last drawn with and that pose's bones (its parents' space),
    /// and a pose being blended out of after a change (bones, seconds since).
    shown: HashMap<usize, (Option<String>, Vec<Affine3A>)>,
    fading: HashMap<usize, (Vec<Affine3A>, f32)>,
    last_seconds: f32,
    /// Objects drawn with a swapped texture (`SwapObject`).
    pub objects: Vec<SwapObject>,
    /// The loose objects near the player (items, clutter that can be held), drawn on
    /// their own within [`LOOSE_DISTANCE`] and the view.
    pub loose: Vec<SwapObject>,
    pub loose_foliage: Vec<bool>,
    /// The loose objects a companion's Search and Mark perk marks while the player aims
    /// (by their place in [`Self::loose`]), and the glow's strength and colour now.
    pub loose_marked: Vec<bool>,
    pub mark_glow: (f32, [f32; 3]),
    /// How far a clip carries a model from where its file rests ([`Self::carried`]), by model
    /// and clip.
    carries: HashMap<String, HashMap<String, f32>>,
    /// The middle and radius, as last drawn, of the objects of [`Self::animated`] that their
    /// clip carries away from where their file rests (a vertibird flying in).
    pub carried_to: HashMap<usize, (Vec3, f32)>,
    /// The objects that move in place in the place shown (`AnimObject`).
    pub animated: Vec<AnimObject>,
    /// The palettes they were last drawn with, by their place in [`Self::animated`]: most
    /// stand still (a shut door, a clip held at its end) and are not posed again.
    object_kept: HashMap<usize, ObjectKept>,
    pending: std::collections::HashSet<String>,
    tx: Sender<ModelLoad>,
    rx: Receiver<ModelLoad>,
    /// Clips read on the workers (the streamed set: a clip read on the main thread on first
    /// use, run or attack when a fight starts, cost frames of 170 ms on the Vita, observed
    /// 2026-11-28).
    clip_tx: Sender<(String, Option<AnimFile>)>,
    clip_rx: Receiver<(String, Option<AnimFile>)>,
    clips_pending: std::collections::HashSet<String>,
    /// How often a model's empty textures were asked for again ([`READS_AGAIN`] at most).
    read_again: HashMap<String, u8>,
    /// How often a file the cook has was not read ([`refused`]).
    reads_refused: HashMap<(&'static str, String), u8>,
    /// Longest main-thread upload in one frame since the last `take_upload_ms`.
    upload_ms_max: f32,
}

/// Distance first on the compact state array, then the much larger placement and
/// hidden set. Drawing, background idles and eviction each query the current frame
/// with different rules. Share scratch space only, never stale indices or opacity.
/// The helpers never allocate. Input order matters for idle rolls and blending.
#[allow(clippy::too_many_arguments)]
fn scan_near(
    placed: &[Placed], states: &[ActorState], hidden: &HashSet<usize>, place: Place,
    eye: Vec3, distance: f32, scratch: &mut Vec<usize>, result: &mut Vec<usize>,
    accept: impl Fn(usize) -> bool + Sync, caller: impl FnOnce(),
) {
    // Store one count beside each worker's indices. No temporary partition
    // allocations or shared counters, and merge in original placement order.
    scratch.resize(placed.len() + placed.len().div_ceil(NEAR_PIECE), 0);
    crate::par::chunks_mut_with(scratch, NEAR_PIECE + 1, |k, chunk| {
        let (count, out) = chunk.split_first_mut().unwrap();
        let mut n = 0;
        let start = k * NEAR_PIECE;
        for i in start..start + out.len() {
            prefetch(states.get(i + PREFETCH_AHEAD));
            if states[i].pos.distance(eye) < distance && placed[i].place == place && !hidden.contains(&i) && accept(i) {
                out[n] = i;
                n += 1;
            }
        }
        *count = n;
    }, caller);
    result.clear();
    for chunk in scratch.chunks(NEAR_PIECE + 1) {
        result.extend_from_slice(&chunk[1..1 + chunk[0]]);
    }
}

/// `also` added to `list`, which rises; it still rises, with each number in it once.
fn with_also(list: &mut Vec<usize>, also: impl Iterator<Item = usize>) {
    let n = list.len();
    for i in also {
        if list[..n].binary_search(&i).is_err() {
            list.push(i);
        }
    }
    if list.len() > n {
        list.sort_unstable();
        list.dedup();
    }
}

impl ActorSet {
    /// Package idles include transparent actors but exclude the dead.
    pub fn idle_candidates(&mut self, place: Place, eye: Vec3, distance: f32, result: &mut Vec<usize>) {
        let states = &self.states;
        scan_near(&self.placed, states, &self.hidden, place, eye, distance,
            &mut self.near_buf, result, |i| !states[i].dead, || {});
    }

    /// Every actor of `place` nearer to `at` than `distance`, hidden and dead ones too, and
    /// those of `also` that are in the place at any distance, in the order they are placed (the
    /// fight's near list: gone through one after another it took 6 ms of a frame twice a
    /// second, the Vita, 2026-12-25).
    pub fn near_of(&mut self, place: Place, at: Vec3, distance: f32, also: impl Iterator<Item = usize>, result: &mut Vec<usize>) {
        scan_near(&self.placed, &self.states, &HashSet::new(), place, at, distance, &mut self.near_buf, result, |_| true, || {});
        with_also(result, also.filter(|&i| self.placed.get(i).is_some_and(|p| p.place == place)));
    }

    /// Set a committed attack that animates the whole skeleton.
    /// Whether actor `actor` plays a whole-body clip over its own (`full_attack`).
    pub fn whole(&self, actor: usize) -> bool {
        self.overlay_whole.contains(&actor)
    }

    pub fn full_attack(&mut self, actor: usize, clip: Option<(&str, f32)>) {
        if let Some((file, elapsed)) = clip {
            self.overlay.insert(actor, (file.to_string(), elapsed));
            self.overlay_whole.insert(actor);
        } else if self.overlay_whole.remove(&actor) {
            self.overlay.remove(&actor);
        }
    }

    /// Reads `dir/actors/actors.txt` and builds the skinning shaders; None without actors.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<ActorSet, String>> {
        Self::load_with(dir, || shared_programs(r))
    }

    /// A set without a renderer, for host tests of the fight (`nvv_game::combat`): the
    /// cooked actors, clips and skeletons as [`Self::load`] reads them. Nothing is uploaded
    /// or drawn; [`Self::headless_model`] gives a model its bounds and body size.
    #[doc(hidden)]
    pub fn headless(dir: &Path) -> Option<ActorSet> {
        let none = glow::NativeProgram(std::num::NonZeroU32::MIN);
        Self::load_with(dir, || Ok([(none, Uniforms::default()); PROGRAMS]))?.ok()
    }

    /// For a [`Self::headless`] set: model `name`'s bounds and body size, read from the
    /// cooked file with no upload (as [`upload_model`] works them out). False without it.
    #[doc(hidden)]
    pub fn headless_model(&mut self, name: &str) -> bool {
        let Some((f, _)) = Self::read_model(&self.dir, name, None) else { return false };
        let (lo, hi) = (Vec3::from(f.min), Vec3::from(f.max));
        let m = ModelRt { palette: Vec::new(), batches: Vec::new(), tex_ids: Vec::new(), custom: false, file_index: Vec::new(), levels: Vec::new(),
            unlit: Vec::new(), skin: Vec::new(), shine: Vec::new(), falloff: Vec::new(), looks: Vec::new(), center: (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5,
            body_size: body_size(hi - lo), half: (hi - lo) * 0.5, additive: false, file_batches: Vec::new() };
        self.models.insert(name.to_string(), Some(Rc::new(m)));
        true
    }

    fn load_with(dir: &Path, programs: impl FnOnce() -> Result<[(glow::Program, Uniforms); PROGRAMS], String>) -> Option<Result<ActorSet, String>> {
        let placed = fmt::placed(nvv_cooked::files::lines(dir.join(fmt::ACTOR_DIR).join("actors.txt")).ok()?.lines());
        // Walk clips by reference (`nvv-actors`: `actors/walk.txt`, "REF clip" a line).
        let walks: HashMap<u32, String> = nvv_cooked::files::lines(dir.join(fmt::ACTOR_DIR).join("walk.txt"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.len() > 1)
            .filter_map(|l| Some((l.hex(0)?, l.rest(1))))
            .collect();
        let walk: Vec<Option<String>> = placed.iter().map(|p| walks.get(&p.form_id).cloned()).collect();
        // Limping clips by skeleton (`nvv-actors`: `actors/hurt.txt`; none in older cooks).
        let hurt = fmt::read_hurt(&nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join("hurt.txt")).unwrap_or_default());
        let deaths = fmt::deaths::read(&nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join(fmt::deaths::FILE)).unwrap_or_default());
        // Initially disabled (`actors/disabled.txt`): hidden until the game enables them.
        let disabled: std::collections::HashSet<u32> = nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join("disabled.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| u32::from_str_radix(l.trim(), 16).ok())
            .collect();
        let hidden: std::collections::HashSet<usize> = placed.iter().enumerate().filter(|(_, p)| disabled.contains(&p.form_id)).map(|(i, _)| i).collect();
        let programs = match programs() {
            Ok(p) => p,
            Err(e) => return Some(Err(e)),
        };
        let stats = ActorStats { placed: placed.len(), ..Default::default() };
        let states = placed
            .iter()
            .map(|p| ActorState {
                pos: Vec3::from(p.pos),
                rot_z: p.rot[2],
                health: p.health.max(1) as f32,
                max_health: p.health.max(1) as f32,
                clip: Clip::Idle,
                anim_t: (p.form_id % 997) as f32 * 0.37,
                dead: false,
                fall: 0.0,
            })
            .collect();
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        // The seated loop by skeleton (`nvv-actors --opening`): "<skeleton> <clip> ...".
        let sit_text = nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join("sit.txt")).unwrap_or_default();
        let sit: HashMap<String, String> = sit_text
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                Some((f.next()?.to_string(), f.next()?.to_string()))
            })
            .collect();
        // Movement clips' speeds ("<clip> <units a second>"; a later line wins).
        let speeds: HashMap<String, f32> = nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join("clip_speeds.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (n, v) = l.split_once(' ')?;
                Some((n.to_string(), v.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)?))
            })
            .collect();
        let bounds: HashMap<String, [f32; 3]> = nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join("bounds.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                let n = w.next()?.to_string();
                let mut half = || w.next()?.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
                Some((n, [half()?, half()?, half()?]))
            })
            .collect();
        let forward: HashMap<String, f32> = nvv_cooked::files::read_to_string(dir.join(fmt::ACTOR_DIR).join("forward.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (n, v) = l.split_once(' ')?;
                Some((n.to_string(), v.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)?))
            })
            .collect();
        Some(Ok(ActorSet {
            loading: false,
            wanting: (None, 0),
            timed: true,
            near_buf: Vec::new(),
            pose_kept: HashMap::new(),
            pal_kept: HashMap::new(),
            lod_frame: 0,
            levels: Default::default(),
            dir: dir.to_path_buf(),
            lamps: crate::lamps::read(dir),
            placed,
            walk,
            hurt,
            deaths,
            lived: HashMap::new(),
            limping: HashMap::new(),
            no_run: HashSet::new(),
            pace: HashMap::new(),
            hidden,
            opacity: HashMap::new(),
            highlight: None,
            spotted: Default::default(),
            spot_glow: (0.0, [0.0; 3]),
            states,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            programs,
            stats,
            sync: false,
            held: HashMap::new(),
            away: HashMap::new(),
            armed: HashMap::new(),
            weapon_motion: HashMap::new(),
            adjust: HashMap::new(),
            attached: HashMap::new(),
            attached_on: false,
            texture_override: HashMap::new(),
            screen_face: HashMap::new(),
            screen_faces: Vec::new(),
            overlay: HashMap::new(),
            overlay_whole: HashSet::new(),
            idle_layer: HashMap::new(),
            props: HashMap::new(),
            turning: HashMap::new(),
            face: HashMap::new(),
            ragdoll: HashMap::new(),
            cut: HashMap::new(),
            sit,
            speeds,
            bounds,
            forward,
            look_at: HashMap::new(),
            layers: HashMap::new(),
            nod: HashMap::new(),
            look_now: HashMap::new(),
            shown: HashMap::new(),
            fading: HashMap::new(),
            seat_clip: HashMap::new(),
            no_fade: Default::default(),
            last_seconds: 0.0,
            objects: Vec::new(),
            loose: Vec::new(),
            loose_foliage: Vec::new(),
            loose_marked: Vec::new(),
            mark_glow: (0.0, [0.0; 3]),
            carries: HashMap::new(),
            carried_to: HashMap::new(),
            animated: Vec::new(),
            object_kept: HashMap::new(),
            pending: Default::default(),
            tx,
            rx,
            clip_tx,
            clip_rx,
            clips_pending: Default::default(),
            read_again: Default::default(),
            reads_refused: Default::default(),
            rigs: RigReads::new(), rigs_wanted: Vec::new(),
            upload_ms_max: 0.0,
        }))
    }

    /// A set with no placed actors (actors are pushed by the caller: the Pip-Boy rig).
    pub fn empty(r: &mut Renderer, dir: &Path) -> Result<ActorSet, String> {
        let programs = shared_programs(r)?;
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        Ok(ActorSet {
            timed: false,
            near_buf: Vec::new(),
            pose_kept: HashMap::new(),
            pal_kept: HashMap::new(),
            lod_frame: 0,
            levels: Default::default(),
            dir: dir.to_path_buf(),
            lamps: HashMap::new(),
            placed: Vec::new(),
            walk: Vec::new(),
            hurt: HashMap::new(),
            deaths: HashMap::new(),
            lived: HashMap::new(),
            limping: HashMap::new(),
            no_run: HashSet::new(),
            pace: HashMap::new(),
            hidden: Default::default(),
            opacity: HashMap::new(),
            highlight: None,
            spotted: Default::default(),
            spot_glow: (0.0, [0.0; 3]),
            states: Vec::new(),
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            programs,
            stats: ActorStats::default(),
            loading: false,
            wanting: (None, 0),
            sync: true,
            held: HashMap::new(),
            away: HashMap::new(),
            armed: HashMap::new(),
            weapon_motion: HashMap::new(),
            adjust: HashMap::new(),
            attached: HashMap::new(),
            attached_on: false,
            texture_override: HashMap::new(),
            screen_face: HashMap::new(),
            screen_faces: Vec::new(),
            overlay: HashMap::new(),
            overlay_whole: HashSet::new(),
            idle_layer: HashMap::new(),
            props: HashMap::new(),
            turning: HashMap::new(),
            face: HashMap::new(),
            ragdoll: HashMap::new(),
            sit: HashMap::new(),
            speeds: HashMap::new(),
            forward: HashMap::new(),
            bounds: HashMap::new(),
            look_at: HashMap::new(),
            layers: HashMap::new(),
            cut: HashMap::new(),
            nod: HashMap::new(),
            look_now: HashMap::new(),
            shown: HashMap::new(),
            fading: HashMap::new(),
            seat_clip: HashMap::new(),
            no_fade: Default::default(),
            last_seconds: 0.0,
            objects: Vec::new(),
            loose: Vec::new(),
            loose_foliage: Vec::new(),
            loose_marked: Vec::new(),
            mark_glow: (0.0, [0.0; 3]),
            carries: HashMap::new(),
            carried_to: HashMap::new(),
            animated: Vec::new(),
            object_kept: HashMap::new(),
            pending: Default::default(),
            tx,
            rx,
            clip_tx,
            clip_rx,
            clips_pending: Default::default(),
            read_again: Default::default(),
            reads_refused: Default::default(),
            rigs: RigReads::new(), rigs_wanted: Vec::new(),
            upload_ms_max: 0.0,
        })
    }

    /// Reads and uploads every placed actor's skeleton, model and idle clip now (a small set
    /// drawn all at once later: the Pip-Boy rig).
    pub fn preload(&mut self, r: &mut Renderer) {
        for i in 0..self.placed.len() {
            let p = self.placed[i].clone();
            let _ = self.skeleton_now(&p.skeleton);
            let _ = self.model(r, &p.model, &|_| {});
            if let Some(a) = p.anim.as_deref() {
                let _ = self.anim(a);
            }
        }
    }

    /// Lays corpse `i` out in the pose its reference stores (`XRGD`, cooked as
    /// `actors/poses.txt`), as NVForever does for a corpse placed by the designers
    /// (dead-on-spawn.md §5, engine `authored_pose`): `bodies` are its skeleton's ragdoll
    /// bodies in order, each (position, angles, node name); the first, the root body, lies
    /// at the reference (`at`, its `angles` and drawn `scale`) turned by its own angles; the
    /// others are their bone's transform under its parent node; the nodes without a body
    /// keep their bind pose. Drawn as a ragdoll at rest (its bones' world matrices), it does
    /// not fall. False when the skeleton or the root body's node is missing.
    pub fn publish_body(&mut self, i: usize, bones: Vec<(usize, Mat4)>) {
        self.pose_kept.remove(&i);
        self.pal_kept.remove(&i);
        self.ragdoll.insert(i, bones);
    }

    /// Whether actor `i`'s skeleton is in memory; if not, it is read on a worker (with up
    /// to 6 reads in flight) and this is asked again later. A corpse laid out with
    /// [`Self::set_stored_pose`] read its skeleton on the main thread: 87 corpses after a
    /// load made a 1.6 s frame on the Vita (lab run 3, 2026-12-21).
    pub fn rig_ready(&mut self, i: usize, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> bool {
        let Some(name) = self.placed.get(i).map(|p| p.skeleton.clone()) else { return false };
        if self.sync || self.skeletons.contains_key(&name) {
            return true;
        }
        self.rigs.collect(&mut self.skeletons, |name| refused(&self.dir, &mut self.reads_refused, "skeletons", name));
        if self.skeletons.contains_key(&name) {
            return true;
        }
        self.rigs.request_up_to(&self.dir, &name, spawn, 6);
        false
    }

    pub fn set_stored_pose(&mut self, i: usize, at: Vec3, angles: [f32; 3], scale: f32, bodies: &[([f32; 3], [f32; 3], String)]) -> bool {
        let Some(p) = self.placed.get(i).cloned() else { return false };
        let Some(sk) = self.skeleton_now(&p.skeleton) else { return false };
        let find = |n: &str| sk.names.iter().position(|m| m.eq_ignore_ascii_case(n));
        let Some((first, rest)) = bodies.split_first() else { return false };
        let Some(root) = find(&first.2) else { return false };
        // A reference's rotation: Rx(-x) Ry(-y) Rz(-z) (`nvv_esm::typed::Placement::rotation`).
        let turn = |a: [f32; 3]| glam::Mat3::from_rotation_x(-a[0]) * glam::Mat3::from_rotation_y(-a[1]) * glam::Mat3::from_rotation_z(-a[2]);
        let mut local = sk.bind_local.clone();
        for (pos, ang, name) in rest {
            let Some(b) = find(name) else { continue };
            let (sc, _, _) = local[b].to_scale_rotation_translation();
            local[b] = Affine3A::from_mat3_translation(turn(*ang) * glam::Mat3::from_diagonal(sc), Vec3::from(*pos));
        }
        let reference = turn(angles);
        let root_world = Affine3A::from_mat3_translation(reference * turn(first.1) * glam::Mat3::from_diagonal(Vec3::splat(scale)), at + reference * (Vec3::from(first.0) * scale));
        let mut world: Vec<Option<Affine3A>> = vec![None; sk.parents.len()];
        world[root] = Some(root_world);
        // Parents come before their children in the cooked skeleton.
        for b in 0..world.len() {
            if b == root {
                continue;
            }
            if let Some(pw) = sk.parents[b].filter(|&p| p < b).and_then(|p| world[p]) {
                world[b] = Some(pw * local[b]);
            }
        }
        let rag: Vec<(usize, Mat4)> = world.iter().enumerate().filter_map(|(b, w)| Some((b, Mat4::from(*w.as_ref()?)))).collect();
        self.publish_body(i, rag);
        true
    }

    fn draw_rig(&mut self, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<SkelRt>> {
        if self.sync {
            return self.skeleton(name);
        }
        if let Some(rig) = self.skeletons.get(name) {
            return rig.clone();
        }
        self.wanting.1 += 1;
        self.rigs.request_up_to(&self.dir, name, spawn, if self.loading { 4 } else { 2 });
        None
    }

    /// Whether everything the last draw of `place` wanted was in (people, loose and moving
    /// objects: they came in one by one after the loading picture had gone).
    pub fn all_in(&self, place: Place) -> bool {
        self.wanting == (Some(place), 0)
    }

    /// The textures of those within `reach` of `eye` in `place`, each with how far it is, into `out`; of all
    /// this set has without a place (the player's own).
    pub fn textures_near(&mut self, place: Option<(Place, Vec3)>, reach: f32, out: &mut Vec<(f32, usize)>) {
        let Some((place, eye)) = place else {
            out.extend(self.models.values().flatten().flat_map(|m| &m.tex_ids).map(|&t| (0.0, t)));
            return;
        };
        let mut near = Vec::new();
        scan_near(&self.placed, &self.states, &self.hidden, place, eye, reach, &mut self.near_buf, &mut near, |_| true, || {});
        for i in near {
            let (far, layers) = (self.states[i].pos.distance(eye), self.layers.get(&i));
            let worn = layers.into_iter().flat_map(|l| l.models.iter().chain(&l.body).chain(&l.hands));
            let names = std::iter::once(&self.placed[i].model).chain(worn).chain(self.held.get(&i));
            out.extend(names.filter_map(|n| self.models.get(n)?.as_ref()).flat_map(|m| &m.tex_ids).map(|&t| (far, t)));
        }
    }

    /// How many the last draw of `place` still wanted; None when it was not drawn.
    pub fn still_out(&self, place: Place) -> Option<usize> {
        (self.wanting.0 == Some(place)).then_some(self.wanting.1)
    }

    /// The camera went elsewhere at once, maybe in the same place: what the last draw found
    /// in says nothing about there.
    pub fn moved(&mut self) {
        self.wanting = (None, 0);
    }

    /// The skeleton `name` when it is in memory. In the streamed world one that is not is
    /// asked of a worker by the next draw, and what wanted it (a shadow, a hit's bones) does
    /// without this frame: read here, one held the frame for 340 to 920 ms while cells were
    /// streaming in (runs 29 to 33 on the Vita, 2026-12-22).
    fn skeleton(&mut self, name: &str) -> Option<Rc<SkelRt>> {
        if let Some(s) = self.skeletons.get(name) {
            return s.clone();
        }
        if self.sync {
            return self.skeleton_now(name);
        }
        if !self.rigs_wanted.iter().any(|n| n == name) {
            self.rigs_wanted.push(name.to_string());
        }
        None
    }

    /// As [`Self::skeleton`], read on this thread when it is not in memory.
    fn skeleton_now(&mut self, name: &str) -> Option<Rc<SkelRt>> {
        if let Some(s) = self.skeletons.get(name) {
            return s.clone();
        }
        let s = read_rig(&self.dir, name).map(Rc::new);
        self.skeletons.insert(name.to_string(), s.clone());
        s
    }

    /// Sets `bone_name`'s rest local transform on `actor`'s skeleton from the last frame of
    /// `clip_name` when that clip keys it, or restores the skeleton bind pose when absent
    /// [NVForever weapons.rs `WeaponHold::rest`].
    // First-person rigs use explicit clip time, not the scene animation clock.
    // Seed a short transition from the actual pose displayed at the insert key.
    pub(crate) fn reload_transition(&mut self, from: usize, to: usize, restart: bool, time: f32) {
        if restart {
            self.fading.remove(&to);
            if let Some((_, local)) = self.shown.get(&from) {
                self.fading.insert(to, (local.clone(), 0.0));
            }
        }
        if let Some((_, age)) = self.fading.get_mut(&to) {
            *age = BLEND * (time / 0.10).clamp(0.0, 1.0);
        }
    }

    pub fn set_bone_rest_from_clip(&mut self, actor: usize, bone_name: &str, clip_name: Option<&str>) {
        let Some(skel_name) = self.placed.get(actor).map(|p| p.skeleton.clone()) else { return };
        let _ = self.skeleton_now(&skel_name);
        let anim = clip_name.and_then(|c| self.anim(c));
        let Some(Some(rc)) = self.skeletons.get_mut(&skel_name) else { return };
        let sk = Rc::make_mut(rc);
        let Some(b) = sk.names.iter().position(|n| n.eq_ignore_ascii_case(bone_name)) else { return };
        sk.bind_local[b] = anim
            .as_ref()
            .and_then(|a| {
                let k = a.bones.iter().position(|&ab| ab == b)?;
                a.frames.last()?.get(k).map(affine)
            })
            .unwrap_or(sk.orig_bind_local[b]);
    }

    fn anim(&mut self, name: &str) -> Option<Rc<AnimRt>> {
        if let Some(a) = self.anims.get(name) {
            return a.clone();
        }
        let t = std::time::Instant::now();
        let a = clip_rt(read_clip(&self.dir, name));
        SYNC_LOAD_US[2].fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        SYNC_LOAD_US[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.anims.insert(name.to_string(), a.clone());
        a
    }

    /// Draws actor `i`, as it was last shown, into the next shadow map: seen from
    /// `light_at(its middle)`. The view it was drawn with; None when there is nothing to cast
    /// (not shown yet, see-through, nothing loaded, no map left).
    pub fn cast_shadow(&mut self, r: &mut Renderer, i: usize, light_at: &dyn Fn(Vec3) -> Vec3) -> Option<crate::shadows::View> {
        if !r.shadows.as_ref()?.room() || self.hidden.contains(&i) || self.opacity.get(&i).is_some_and(|&o| o < 1.0) {
            return None;
        }
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let local = self.shown.get(&i).map(|(_, l)| l).filter(|l| l.len() == sk.parents.len())?;
        let mut world = compose(&sk, local);
        let rag = self.ragdoll.get(&i);
        let world_m = state_matrix(&p, &if rag.is_some() { ActorState { fall: 0.0, ..st } } else { st });
        let world_m = self.adjust.get(&i).map_or(world_m, |a| world_m * *a);
        if let Some(rag) = rag {
            apply_ragdoll(&sk, &mut world, rag, &world_m);
        }
        let names = self.layers.get(&i).map_or_else(|| vec![p.model.clone()], |l| l.models.clone());
        let models: Vec<Rc<ModelRt>> = names.iter().filter_map(|n| self.models.get(n).cloned().flatten()).collect();
        let held = self.held.get(&i).filter(|_| !st.dead).and_then(|n| Some((self.models.get(n).cloned().flatten()?, self.weapon_place(i, &sk, &world)?)));
        // The body's middle and reach, from where its bones are.
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        for m in &models {
            for &b in &m.palette {
                if let Some(w) = world.get(b) {
                    let at = world_m.transform_point3(w.translation.into());
                    (lo, hi) = (lo.min(at), hi.max(at));
                }
            }
        }
        if lo.x > hi.x {
            return None;
        }
        let own = models.iter().map(|m| m.radius).fold(0.0, f32::max) * p.scale.abs();
        // A one-bone model (a robot's turret) is no bigger than its own bound.
        let reach = ((hi - lo).length() * 0.5 + 14.0 * p.scale.abs()).max(if models.iter().all(|m| m.palette.len() < 4) { own } else { 0.0 });
        let centre = (lo + hi) * 0.5;
        let view = crate::shadows::View::new(centre, reach.clamp(10.0, 256.0), light_at(centre));
        // Two of the map's points off at most.
        let level = (1..4).rev().find(|&l| fmt::ACTOR_LOD_ERRORS[l] * p.scale.abs() <= 4.0 * view.radius / crate::shadows::SIZE as f32).unwrap_or(0);
        let mut sh = r.shadows.take()?;
        sh.begin(r, &view);
        unsafe {
            begin(r);
            let rows = |m: &[Mat4]| -> Vec<f32> { m.iter().flat_map(|m| (0..3).flat_map(move |k| m.row(k).to_array())).collect() };
            for m in &models {
                let pal: Vec<Mat4> = m.palette.iter().map(|&b| world_m * Mat4::from(world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY))).collect();
                sh.bones(r, &rows(&pal));
                let cuts = self.cut.get(&i).and_then(|c| c.get(names.first()?));
                shadow_model(r, &sh, m, cuts, level);
            }
            if let Some((m, bone)) = &held {
                sh.bones(r, &rows(&[world_m * Mat4::from(*bone)]));
                shadow_model(r, &sh, m, None, level);
            }
            finish(r);
        }
        sh.finish(r);
        r.shadows = Some(sh);
        Some(view)
    }

    /// Every bone of actor `i` in the world as it is drawn now (where a ragdoll starts) and
    /// its skeleton's file name.
    pub fn bones_world(&mut self, i: usize) -> Option<(String, Vec<Mat4>)> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let (walk, run) = self.moves(i);
        // Seated: the seated loop, as drawn (the idle put a sitting actor's head where a
        // standing one's is).
        let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
        let clip = sit.as_deref().or(clip_file(&p, walk.as_ref(), run.as_ref(), st.clip));
        let anim = clip.and_then(|a| self.anims.get(a).cloned().flatten());
        let world_m = state_matrix(&p, &ActorState { fall: 0.0, ..st });
        let w = pose(&sk, anim.as_deref(), st.anim_t);
        Some((p.skeleton.clone(), w.iter().map(|b| world_m * Mat4::from(*b)).collect()))
    }

    /// The bones of skeleton `name`, if it is in, as it stands of itself (its own space).
    pub fn bind_world(&self, name: &str) -> Option<Vec<Mat4>> {
        let sk = self.skeletons.get(name)?.as_ref()?;
        Some(sk.inv_bind_world.iter().map(|m| Mat4::from(m.inverse())).collect())
    }

    /// Actor `i`'s weapon hangs from `bone` at `place` and `turn` (w, x, y, z).
    pub fn put_away(&mut self, i: usize, bone: &str, place: [f32; 3], turn: [f32; 4]) {
        let Some(sk) = self.placed.get(i).map(|p| p.skeleton.clone()).and_then(|s| self.skeleton(&s)) else { return };
        if let Some(b) = sk.names.iter().position(|n| n.eq_ignore_ascii_case(bone)) {
            self.away.insert(i, Some((b, affine(&Pose { t: place, q: turn, s: 1.0 }))));
        }
    }

    /// Where actor `i`'s weapon is, in the actor's space: in its hand, or where it is put
    /// away; None when it is not shown.
    fn weapon_place(&self, i: usize, sk: &SkelRt, world: &[Affine3A]) -> Option<Affine3A> {
        match self.away.get(&i) {
            Some(None) => None,
            Some(Some((b, at))) => world.get(*b).map(|w| *w * *at),
            None => world.get(sk.weapon_bone?).copied(),
        }
    }

    /// Where actor `i` has its weapon now (its skeleton's `Weapon` node, or its holster).
    pub fn held_world(&mut self, i: usize) -> Option<Mat4> {
        let (skel, bones) = self.bones_drawn(i)?;
        match self.away.get(&i) {
            Some(None) => None,
            Some(Some((b, at))) => bones.get(*b).map(|w| *w * Mat4::from(*at)),
            None => bones.get(self.skeleton(&skel)?.weapon_bone?).copied(),
        }
    }

    /// The node called `name` of a skeleton that is in.
    pub fn bone_of(&self, skeleton: &str, name: &str) -> Option<usize> {
        bone(self.skeletons.get(skeleton)?.as_ref()?, name)
    }

    /// As [`Self::bones_world`], from the pose last drawn (its overlays, idles and blends
    /// in); the base clip's when it has not been drawn yet. The head turned to look is not in.
    pub fn bones_drawn(&mut self, i: usize) -> Option<(String, Vec<Mat4>)> {
        let Some(local) = self.shown.get(&i).map(|(_, l)| l.clone()) else { return self.bones_world(i) };
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        if local.len() != sk.names.len() {
            return self.bones_world(i);
        }
        let world_m = state_matrix(&p, &ActorState { fall: 0.0, ..st });
        let w = compose(&sk, &local);
        Some((p.skeleton.clone(), w.iter().map(|b| world_m * Mat4::from(*b)).collect()))
    }

    /// Reads clip `name` now (a clip laid over later); its length in seconds.
    /// Reads model `name` now (a weapon's attached model).
    /// Gives actor `i` its own copies of batches of its model (cooked batch, vertices,
    /// indices), drawn instead of the shared ones until [`Self::face_end`]: a speaking
    /// face. False when its model is not in.
    pub fn face_begin(&mut self, r: &mut Renderer, i: usize, batches: &[(usize, &[u8], &[u16])]) -> bool {
        self.face_end(r, i);
        let Some(name) = self.model_of(i).map(|(n, _)| n.to_string()) else { return false };
        let Some(m) = self.models.get(&name).cloned().flatten() else { return false };
        let mut own = Vec::new();
        for (fb, verts, idx) in batches {
            let Some(k) = m.file_index.iter().position(|x| x == fb) else { continue };
            let shared = &m.batches[k];
            if let Ok(p) = r.upload_actor(verts, idx, shared.texture, shared.alpha) {
                own.push((*fb, p));
            }
        }
        let any = !own.is_empty();
        if any {
            self.face.insert(i, (name, own));
        }
        any
    }

    /// New vertices for actor `i`'s own copy of cooked batch `fb`.
    pub fn face_update(&mut self, r: &mut Renderer, i: usize, fb: usize, verts: &[u8]) {
        if let Some(p) = self.face.get(&i).and_then(|(_, f)| f.iter().find(|(b, _)| *b == fb)) {
            r.update_vertices(&p.1, verts);
        }
    }

    /// Whether actor `i`'s own head batches are of the model it is drawn from now: not once it
    /// has put on or taken off something that changes its model.
    pub fn face_stands(&self, i: usize) -> bool {
        self.model_of(i).is_some_and(|(model, _)| face_of(&self.face, i, model).is_some())
    }

    /// Actor `i` back on its model's shared batches.
    pub fn face_end(&mut self, r: &mut Renderer, i: usize) {
        if let Some((_, own)) = self.face.remove(&i) {
            for (_, p) in own {
                r.delete_part(p);
            }
        }
    }

    /// Actor `i`'s skeleton and pose as it is drawn now (a ragdoll included), for the parts
    /// cut from it: the names and parents of its bones, the bones' matrices and their
    /// skinning matrices in the world.
    pub fn skin_pose(&mut self, i: usize) -> Option<SkinPose> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let (walk, run) = self.moves(i);
        let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
        let clip = sit.as_deref().or(clip_file(&p, walk.as_ref(), run.as_ref(), st.clip));
        let anim = clip.and_then(|a| self.anims.get(a).cloned().flatten());
        let ragdolled = self.ragdoll.contains_key(&i);
        let world_m = if ragdolled { state_matrix(&p, &ActorState { fall: 0.0, ..st }) } else { state_matrix(&p, &st) };
        let mut world = pose(&sk, anim.as_deref(), st.anim_t);
        if let Some(rag) = self.ragdoll.get(&i) {
            apply_ragdoll(&sk, &mut world, rag, &world_m);
        }
        let bone_world: Vec<Mat4> = world.iter().map(|b| world_m * Mat4::from(*b)).collect();
        let skin: Vec<Mat4> = world.iter().enumerate().map(|(b, w)| world_m * Mat4::from(*w * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY))).collect();
        Some(SkinPose { names: sk.names.clone(), parents: sk.parents.clone(), bone_world, skin })
    }

    /// The cooked model `name` of an actor, as the renderer holds it: how many of its cooked
    /// batches there are (the caps included) and which it uploaded, for a cut to be made.
    pub fn model_batches(&mut self, r: &mut Renderer, name: &str) -> Option<usize> {
        let m = self.model(r, name, &|_| {})?;
        Some(m.file_batches.len())
    }

    /// Gives actor `i` its own copies of batches of its model `model` (cooked batch,
    /// vertices, indices), drawn instead of the shared ones, and leaves `hide` out: what is
    /// left of it with parts gone, and the caps of those. A batch past the model's uploaded
    /// ones is a cap, drawn too. False when the model is not in.
    pub fn cut_begin(&mut self, r: &mut Renderer, i: usize, model: &str, batches: &[(usize, &[u8], &[u16])], hide: &[usize]) -> bool {
        let Some(m) = self.models.get(model).cloned().flatten() else { return false };
        let mut set = CutSet { hide: hide.to_vec(), ..Default::default() };
        for (fb, verts, idx) in batches {
            let Some((tex, alpha)) = m.file_batches.get(*fb).copied() else { continue };
            if idx.is_empty() {
                set.hide.push(*fb);
                continue;
            }
            if let Ok(p) = r.upload_actor(verts, idx, tex, alpha) {
                set.parts.push((*fb, p));
            }
        }
        // What was cut before is replaced.
        if let Some(old) = self.cut.entry(i).or_default().insert(model.to_string(), set) {
            for (_, p) in old.parts {
                r.delete_part(p);
            }
        }
        true
    }

    /// Takes back what was cut from actor `i` (it is whole again).
    pub fn cut_end(&mut self, r: &mut Renderer, i: usize) {
        if let Some(all) = self.cut.remove(&i) {
            for (_, set) in all {
                for (_, p) in set.parts {
                    r.delete_part(p);
                }
            }
        }
    }

    /// Whether actor `i` has had parts cut.
    pub fn is_cut(&self, i: usize) -> bool {
        self.cut.contains_key(&i)
    }

    /// Makes model `name` from a cooked model made now (a severed limb: its triangles skinned
    /// where they were), drawn like any one-bone model (`SwapObject`). The textures it names
    /// are those of models already up.
    pub fn add_model(&mut self, r: &mut Renderer, name: &str, f: &ModelFile) {
        let m = upload_model(r, Some(&self.dir), f, &[], false, true);
        if let Some(Some(old)) = self.models.insert(name.to_string(), Some(Rc::new(m))) {
            if let Ok(old) = Rc::try_unwrap(old) {
                free_model_rt(r, old);
            }
        }
    }

    /// Forgets a model made by [`ActorSet::add_model`] (its parts' memory is let go).
    pub fn drop_model(&mut self, r: &mut Renderer, name: &str) {
        if let Some(Some(m)) = self.models.remove(name) {
            if let Ok(m) = Rc::try_unwrap(m) {
                free_model_rt(r, m);
            }
        }
    }

    /// Evicts cached disk-backed actor models and distant clips not needed near `(here, camera)`
    /// (called on interior/exterior transitions and worldspace switches). Custom models created
    /// by [`Self::add_model`] and models referenced by active `face`/`cut` overrides are kept.
    pub fn trim_away(&mut self, r: &mut Renderer, here: Place, camera: Vec3) {
        if self.sync {
            return;
        }
        // The old trim looked up face and cut twice per placed actor, even in a
        // different world. Overrides are sparse and must survive at any distance.
        let mut near = Vec::new();
        scan_near(&self.placed, &self.states, &self.hidden, here, camera, 12_000.0,
            &mut self.near_buf, &mut near, |_| true, || {});
        let mut keep_models: HashSet<&str> = HashSet::new();
        let mut keep_anims: HashSet<&str> = HashSet::new();
        // (Their number says little: 49 clips read in seven rooms were 6 MiB.)
        let trim_anims = self.anims.len() > 96 || nvv_cooked::keep::short();
        for i in near.into_iter().chain(self.face.keys().chain(self.cut.keys()).copied()) {
            let Some(p) = self.placed.get(i) else { continue };
            keep_models.insert(p.model.as_str());
            if let Some(l) = self.layers.get(&i) {
                for m in &l.models {
                    keep_models.insert(m.as_str());
                }
                if let Some(b) = &l.body {
                    keep_models.insert(b.as_str());
                }
                if let Some(h) = &l.hands {
                    keep_models.insert(h.as_str());
                }
            }
            if let Some(h) = self.held.get(&i) {
                keep_models.insert(h.as_str());
            }
            if let Some(att) = self.attached.get(&i) {
                for (m, _) in att {
                    keep_models.insert(m.as_str());
                }
            }
            if let Some(cuts) = self.cut.get(&i) {
                for m in cuts.keys() {
                    keep_models.insert(m.as_str());
                }
            }
            if !trim_anims { continue; }
            if let Some(a) = &p.anim {
                keep_anims.insert(a.as_str());
            }
            if let Some(a) = &p.run {
                keep_anims.insert(a.as_str());
            }
            if let Some(a) = &p.attack {
                keep_anims.insert(a.as_str());
            }
            if let Some(Some(w)) = self.walk.get(i) {
                keep_anims.insert(w.as_str());
            }
            if let Some((w, r)) = self.armed.get(&i) {
                keep_anims.extend(w.as_deref());
                keep_anims.extend(r.as_deref());
            }
            if self.limping.contains_key(&i) {
                // The fallback walk was kept just above.
                if let Some(hurt) = self.hurt.get(&p.skeleton) {
                    keep_anims.extend(hurt.walk.as_deref());
                    keep_anims.extend(hurt.run.as_deref());
                }
            }
            if let Some(s) = self.sit.get(&p.skeleton) {
                keep_anims.insert(s.as_str());
            }
            if let Some((c, _)) = self.overlay.get(&i) {
                keep_anims.insert(c.as_str());
            }
            if let Some((c, _, _)) = self.idle_layer.get(&i) {
                keep_anims.insert(c.as_str());
            }
            if let Some((props, _)) = self.props.get(&i) {
                keep_models.extend(props.iter().map(|p| p.model.as_str()));
                keep_anims.extend(props.iter().filter_map(|p| p.parts.as_deref()));
            }
        }
        for o in self.objects.iter().chain(&self.loose) {
            if o.shown && o.place == here {
                keep_models.insert(o.model.as_str());
            }
        }
        for o in &self.animated {
            if o.shown && o.place == here {
                keep_models.insert(o.model.as_str());
                if !trim_anims { continue; }
                if let Some((c, _, _)) = &o.clip {
                    keep_anims.insert(c.as_str());
                }
            }
        }
        let drop_names: Vec<String> = self
            .models
            .iter()
            .filter_map(|(name, opt)| {
                let rc = opt.as_ref()?;
                if rc.custom || keep_models.contains(name.as_str()) || Rc::strong_count(rc) > 1 {
                    return None;
                }
                Some(name.clone())
            })
            .collect();
        for name in drop_names {
            if let Some(Some(rc)) = self.models.remove(&name) {
                if let Ok(m) = Rc::try_unwrap(rc) {
                    free_model_rt(r, m);
                }
            }
        }
        if trim_anims {
            self.anims.retain(|name, opt| opt.is_none() || keep_anims.contains(name.as_str()));
        }
    }

    /// Forgets the poses shown (no blend from them into the next clips): a weapon change on
    /// the player's rigs.
    pub fn forget_poses(&mut self) {
        self.shown.clear();
        self.fading.clear();
    }

    /// The cooked model file name of actor `i`, and whether it is uploaded.
    pub fn model_of(&self, i: usize) -> Option<(&str, bool)> {
        let p = self.placed.get(i)?;
        let name = self.layers.get(&i).and_then(|l| l.models.first()).unwrap_or(&p.model);
        Some((name.as_str(), self.models.get(name).is_some_and(|m| m.is_some())))
    }

    /// The jobs for the files a player rig's weapon change reads (`models` and `clips`
    /// besides the moving parts of [`Self::weapon_motion`] for `view`).
    pub(crate) fn weapon_jobs(&self, model: Option<&str>, clips: &HashMap<String, String>, view: &str, mut models: Vec<String>, mut names: Vec<String>) -> Vec<FileJob> {
        let (rig, parts) = Self::weapon_motion_files(model, clips, view);
        models.extend(rig);
        names.extend(parts);
        self.file_jobs(&models, &names)
    }

    /// Takes in files read for a weapon change ([`Self::weapon_jobs`]). The moving model is
    /// left out when none of its parts' clips could be read: [`Self::weapon_motion`] does
    /// not read it then either.
    pub(crate) fn take_weapon_files(&mut self, r: &mut Renderer, model: Option<&str>, clips: &HashMap<String, String>, view: &str, files: Vec<(FileJob, FileRead)>) {
        let (rig, parts) = Self::weapon_motion_files(model, clips, view);
        let read: Vec<String> = files.iter().filter(|(j, f)| j.clip && matches!(f, FileRead::Clip(Some(_)))).map(|(j, _)| j.name.clone()).collect();
        let no_parts = !parts.iter().any(|c| read.contains(c) || self.anims.get(c).is_some_and(Option::is_some));
        self.take_files(r, files.into_iter().filter(|(j, _)| !(no_parts && !j.clip && rig.contains(&j.name))).collect());
    }

    /// The files [`Self::weapon_motion`] reads: the moving model and its parts' clips.
    pub(crate) fn weapon_motion_files(model: Option<&str>, clips: &HashMap<String, String>, view: &str) -> (Vec<String>, Vec<String>) {
        let Some(model) = model else { return (Vec::new(), Vec::new()) };
        let Some(rig_file) = clips.get(&format!("fp_rig_{model}")) else { return (Vec::new(), Vec::new()) };
        let mut parts: Vec<String> = nvv_cooked::actors::WEAPON_MOTIONS
            .iter()
            .filter_map(|action| clips.get(&format!("{view}_parts_{model}_{}", clips.get(&format!("{view}_{action}"))?)).cloned())
            .collect();
        parts.sort_unstable();
        parts.dedup();
        (if parts.is_empty() { Vec::new() } else { vec![rig_file.clone()] }, parts)
    }

    pub(crate) fn weapon_motion(&mut self, r: &mut Renderer, model: Option<&str>, clips: &HashMap<String, String>, view: &str) {
        // The player rigs live through every weapon change. Release the
        // previous moving model before uploading another one. Ordinary
        // actor trim does not run on the first-person set.
        let next = model.and_then(|m| clips.get(&format!("fp_rig_{m}")));
        if let Some((old, _)) = self.weapon_motion.values().next() {
            let previous = self.models.iter().find_map(|(name, m)|
                m.as_ref().filter(|v| Rc::ptr_eq(v, old)).map(|_| name.clone()));
            self.anims.retain(|_, a| !a.as_ref().is_some_and(|a|
                self.weapon_motion.values().any(|(_, v)| Rc::ptr_eq(v, a))));
            self.weapon_motion.clear();
            if let Some(name) = previous.filter(|n| Some(n) != next) {
                if self.models.get(&name).and_then(Option::as_ref).is_some_and(|m| Rc::strong_count(m) == 1) {
                    if let Some(Some(m)) = self.models.remove(&name) {
                        if let Ok(model) = Rc::try_unwrap(m) { free_model_rt(r, model); }
                    }
                }
            }
        }
        let Some(model) = model else { return };
        let Some(rig_file) = clips.get(&format!("fp_rig_{model}")) else { return };
        for action in nvv_cooked::actors::WEAPON_MOTIONS {
            let Some(clip) = clips.get(&format!("{view}_{action}")) else { continue };
            let Some(file) = clips.get(&format!("{view}_parts_{model}_{clip}")) else { continue };
            let Some(anim) = self.anim(file) else { continue };
            let Some(rig) = self.model(r, rig_file, &|_| {}) else { continue };
            if rig.palette.len() <= 32 && anim.frames.len() >= 2 &&
                anim.bones.iter().all(|&b| b > 0 && b < rig.palette.len()) {
                self.weapon_motion.insert(clip.clone(), (rig, anim));
            }
        }
    }

    pub fn preload_model(&mut self, r: &mut Renderer, name: &str) {
        let _ = self.model(r, name, &|_| {});
    }

    /// Actor `i`'s clip on furniture (None: its skeleton's seated loop), changed with a
    /// cut. Whether it is this actor's skeleton's clip to play is the caller's to know.
    /// Where clip `clip` (loaded) holds actor `i`'s root bone (`Bip01`) across, as drawn:
    /// its first key's x and y (`sample_into` keeps them). None while it is not in.
    pub fn root_start(&mut self, i: usize, clip: &str) -> Option<[f32; 2]> {
        let skel = self.placed.get(i)?.skeleton.clone();
        let accum = self.skeleton(&skel)?.accum?;
        let a = self.anims.get(clip).cloned().flatten()?;
        let k = a.bones.iter().position(|&b| b == accum)?;
        let t = a.frames.first()?.get(k)?.t;
        Some([t[0], t[1]])
    }

    pub fn set_seat_clip(&mut self, i: usize, clip: Option<&str>) {
        if self.seat_clip.get(&i).map(String::as_str) == clip {
            return;
        }
        match clip {
            Some(c) => {
                self.seat_clip.insert(i, c.to_string());
            }
            None => {
                self.seat_clip.remove(&i);
            }
        }
        self.no_fade.insert(i);
    }

    /// The index of bone `name` in actor `i`'s skeleton (as [`Self::bones_world`] orders them).
    /// Actor `i`'s skeleton: each bone's parent and name, in the order `bones_world` poses them.
    pub fn bone_tree(&mut self, i: usize) -> Option<(Vec<Option<usize>>, Vec<String>)> {
        let skeleton = self.placed.get(i)?.skeleton.clone();
        let sk = self.skeleton(&skeleton)?;
        Some((sk.parents.clone(), sk.names.clone()))
    }

    pub fn bone_index(&mut self, i: usize, name: &str) -> Option<usize> {
        let skeleton = self.placed.get(i)?.skeleton.clone();
        let sk = self.skeleton(&skeleton)?;
        sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// Actor `i`'s next clip change is a cut, not a blend.
    pub fn cut(&mut self, i: usize) {
        self.no_fade.insert(i);
    }

    /// Clip `name` will be wanted ([`Self::preload_clip`]): a worker reads it unless it is in.
    pub fn read_clip_ahead(&mut self, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        if !self.sync && !self.anims.contains_key(name) && !self.clips_pending.contains(name) {
            let _ = self.anim_async(name, spawn);
        }
    }

    pub fn preload_clip(&mut self, name: &str) -> Option<f32> {
        let a = self.anim(name)?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// An actor's bounding sphere in the world (once its model is in).
    pub fn bounds(&self, i: usize) -> Option<(Vec3, f32)> {
        let p = &self.placed[i];
        let m = self.models.get(&p.model)?.as_ref()?;
        let w = state_matrix(p, &self.states[i]);
        Some((w.transform_point3(m.center), m.radius * p.scale.abs()))
    }

    /// How far a round body of `radius`, its feet at `feet` and so `tall`, is to go along the floor
    /// to be out of the box round actor `i`'s model: None when it is not in it. For the ones that
    /// stand like furniture (Mr House's screens are wider than any circle at their middle).
    pub fn out_of_box(&self, i: usize, feet: Vec3, radius: f32, tall: f32) -> Option<glam::Vec2> {
        let p = self.placed.get(i)?;
        let m = self.models.get(&p.model)?.as_ref()?;
        let w = state_matrix(p, &self.states[i]);
        let (c, h) = (w.transform_point3(m.center), m.half * p.scale.abs());
        let axis = |v: Vec3| w.transform_vector3(v).normalize_or_zero();
        let (x, y, z) = (axis(Vec3::X), axis(Vec3::Y), axis(Vec3::Z));
        out_of_box(c, [x * h.x, y * h.y, z * h.z], feet, radius, tall)
    }

    /// Horizontal radius and height for movement around actors, separate from hit volumes.
    pub fn movement_body_size(&self, i: usize) -> (f32, f32) {
        let p = &self.placed[i];
        let (radius, height) = self.models.get(&p.model).and_then(Option::as_ref).map_or((22.0, 128.0), |m| m.body_size);
        let scale = p.scale.abs();
        ((radius * scale).clamp(10.0, 64.0), (height * scale).clamp(24.0, 240.0))
    }

    /// Actor `i`'s bound from its skeleton, half sizes to the side, forward and up at its scale.
    pub fn movement_bound(&self, i: usize) -> Option<[f32; 3]> {
        let p = &self.placed[i];
        self.bounds.get(&p.skeleton).map(|h| h.map(|v| v * p.scale.abs()))
    }

    /// Actor `i`'s walk clip and the run clip it plays instead of its own: on a crippled
    /// leg its skeleton's limping ones where cooked (the walk falls back to its usual
    /// walk), else its walk and none.
    fn moves(&self, i: usize) -> (Option<String>, Option<String>) {
        self.placed.get(i).map_or_else(Default::default, |p| self.moves_of(i, p))
    }

    /// [`Self::moves`] of actor `i`, whose record is `p`.
    fn moves_of(&self, i: usize, p: &Placed) -> (Option<String>, Option<String>) {
        let walk = self.walk.get(i).cloned().flatten();
        let hurt = if self.limping.contains_key(&i) { self.hurt.get(&p.skeleton) } else { None };
        match (hurt, self.armed.get(&i)) {
            (Some(h), _) => (h.walk.clone().or(walk), h.run.clone()),
            // Its weapon out: that weapon's walk and run (actors.md §9.4).
            (None, Some((w, r))) => (w.clone().or(walk), r.clone()),
            (None, None) => (walk, None),
        }
    }

    /// How fast actor `i` runs over the ground (units a second): its run clip's own speed
    /// at its scale (`speeds`), as the engine moves an actor by its movement clip, times
    /// the share its crippled legs leave it ([`leg_speed_mult`]; the usual run's speed,
    /// not the limping clip's, as GetActorWalkSpeed @fnv 0x00647d10 scales the speed).
    /// The clip actor `i` runs on: its walk when its legs keep it from running
    /// ([`legs_prevent_run`]), else its run.
    pub fn gait(&self, i: usize) -> Clip {
        if self.no_run.contains(&i) {
            Clip::Walk
        } else {
            Clip::Run
        }
    }

    /// One whose legs keep it from running ([`legs_prevent_run`]) goes at its walk's speed.
    pub fn run_speed(&self, i: usize) -> Option<f32> {
        let p = self.placed.get(i)?;
        let gait = if self.no_run.contains(&i) { Clip::Walk } else { Clip::Run };
        let name = clip_file(p, self.walk.get(i).and_then(|w| w.as_ref()), None, gait)?;
        Some(self.speeds.get(name)? * p.scale.abs().max(0.1) * self.limping.get(&i).copied().unwrap_or(1.0) * self.pace.get(&i).map_or(1.0, |p| p.fight))
    }

    /// The own speed over the ground (units a second, at its scale) of the clip actor `i`
    /// plays for `clip` (its limping clip on a crippled leg), when known.
    pub fn clip_speed(&self, i: usize, clip: Clip) -> Option<f32> {
        let p = self.placed.get(i)?;
        let (walk, run) = self.moves(i);
        let name = clip_file(p, walk.as_ref(), run.as_ref(), clip)?;
        Some(self.speeds.get(name)? * p.scale.abs().max(0.1))
    }

    /// The own speed (units a second, at its scale) of actor `i`'s usual walk or run clip,
    /// whatever its legs.
    pub fn own_speed(&self, i: usize, clip: Clip) -> Option<f32> {
        let p = self.placed.get(i)?;
        let name = clip_file(p, self.walk.get(i).and_then(|w| w.as_ref()), None, clip)?;
        Some(self.speeds.get(name)? * p.scale.abs().max(0.1))
    }

    /// The length (seconds) of an actor's clip, once it is in.
    pub fn clip_length(&self, i: usize, clip: Clip) -> Option<f32> {
        let p = &self.placed[i];
        let (walk, run) = self.moves(i);
        let name = clip_file(p, walk.as_ref(), run.as_ref(), clip)?;
        let a = self.anims.get(name)?.as_ref()?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// The nearest living actor of `place` a ray from `o` along unit `d` hits within `max`,
    /// tested against a sphere of 0.6 × its bounding radius around its bounds' centre.
    pub fn hit(&self, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32)> {
        self.hit_in(0..self.placed.len(), place, o, d, max)
    }

    /// [`ActorSet::hit`] among the actors `ids` only (the fight's near list).
    pub fn hit_in(&self, ids: impl IntoIterator<Item = usize>, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for i in ids {
            if self.placed[i].place != place || self.states[i].dead || self.hidden.contains(&i) || self.states[i].pos.distance(o) > max + 500.0 {
                continue;
            }
            let Some((c, r)) = self.bounds(i) else { continue };
            let r = r * 0.6;
            let oc = c - o;
            let t = oc.dot(d);
            if t < 0.0 || t > max {
                continue;
            }
            if (oc - d * t).length_squared() <= r * r && best.is_none_or(|b| t < b.1) {
                best = Some((i, t));
            }
        }
        best
    }

    /// The corpse among `ids` a line from `o` along `d` (a unit vector) strikes first within
    /// `max`: its index, how far along, and the bone nearest the line (within 22 units of
    /// it; a head's 14). Bodies lying as ragdolls are read by their bones as they lie.
    pub fn corpse_in(&mut self, ids: impl IntoIterator<Item = usize>, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32, usize)> {
        let mut best: Option<(usize, f32, usize)> = None;
        for i in ids {
            if i >= self.placed.len() || self.placed[i].place != place || !self.states[i].dead || self.hidden.contains(&i) || self.states[i].pos.distance(o) > max + 500.0 {
                continue;
            }
            // Far from the line: no need to read its bones (a body's reach is about 200).
            let c = self.states[i].pos + Vec3::Z * 40.0;
            let oc = c - o;
            let t = oc.dot(d);
            if t < -150.0 || t > max + 150.0 || (oc - d * t).length() > 230.0 {
                continue;
            }
            let bones: Vec<(usize, Vec3)> = match self.ragdoll.get(&i) {
                Some(r) => r.iter().map(|(b, m)| (*b, m.w_axis.truncate())).collect(),
                None => match self.bones_world(i) {
                    Some((_, ws)) => ws.iter().enumerate().map(|(b, m)| (b, m.w_axis.truncate())).collect(),
                    None => continue,
                },
            };
            let skel = self.placed[i].skeleton.clone();
            let names = self.skeleton(&skel).map(|s| s.names.clone());
            for (b, p) in bones {
                let along = (p - o).dot(d);
                if along <= 0.0 || along > max {
                    continue;
                }
                let off = (p - (o + d * along)).length();
                let head = names.as_ref().and_then(|n| n.get(b)).is_some_and(|n| n.to_ascii_lowercase().contains("head"));
                if off < if head { 14.0 } else { 22.0 } && best.is_none_or(|x| along < x.1) {
                    best = Some((i, along, b));
                }
            }
        }
        best
    }

    /// Where bone `name` of actor `i` is in the world, posed by its idle clip at its clip
    /// time (`None` without the skeleton or the bone). For placing a camera (the Pip-Boy bake).
    pub fn bone_world(&mut self, i: usize, name: &str) -> Option<Mat4> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let b = sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))?;
        let anim = p.anim.as_deref().and_then(|a| self.anim(a));
        // Camera1st, sights and muzzle must sample exactly the pose shown
        // during ReloadStart and every insert rewind (playercharacter.cpp
        // PlayerCharacter::ReloadLoop @fnv 0x0095d450).
        let mut local = pose_locals(&sk, anim.as_deref(), st.anim_t, None);
        if let Some((from, age)) = self.fading.get(&i) {
            blend_locals(&mut local, from, *age);
        }
        let world = compose(&sk, &local);
        Some(state_matrix(&p, &st) * Mat4::from(world[b]))
    }

    /// Longest main-thread upload in one frame since the last call (for the log).
    pub fn take_upload_ms(&mut self) -> f32 {
        std::mem::take(&mut self.upload_ms_max)
    }

    /// Reads a model and its textures (on a worker).
    /// The models among `names` that are not in yet, with the folder to read them from: the
    /// caller reads them on its workers ([`ActorSet::read_model_file`]) and hands them back
    /// ([`ActorSet::take_model`]), so several are read at once instead of one after another in
    /// the frame (a new look in the Reflectron held it for 5 s on the device).
    pub fn missing_models(&self, names: &[String]) -> (std::path::PathBuf, Vec<String>) {
        (self.dir.clone(), names.iter().filter(|n| !self.models.contains_key(*n)).cloned().collect())
    }

    /// A model's file and textures read (any thread).
    pub fn read_model_file(dir: &Path, name: &str) -> ModelRead {
        Self::read_model(dir, name, None)
    }

    /// A model read by [`ActorSet::read_model_file`] is uploaded and kept.
    pub fn take_model(&mut self, r: &mut Renderer, name: &str, load: ModelRead) {
        if !self.models.contains_key(name) {
            let _ = self.upload(r, name, load);
        }
    }

    /// The files among `models` and `clips` this set has not read yet, as jobs for workers
    /// ([`FileJob::read`]); hand the results back with [`ActorSet::take_files`]. The
    /// player's rigs read a weapon's files this way, all at once, instead of one after
    /// another in the frame of the swap.
    pub fn file_jobs(&self, models: &[String], clips: &[String]) -> Vec<FileJob> {
        let mut jobs: Vec<FileJob> = Vec::new();
        let named = models.iter().map(|n| (n, false)).chain(clips.iter().map(|n| (n, true)));
        for (name, clip) in named {
            let missing = if clip { !self.anims.contains_key(name) } else { !self.models.contains_key(name) };
            let job = FileJob { dir: self.dir.clone(), name: name.clone(), clip };
            if missing && !jobs.contains(&job) {
                jobs.push(job);
            }
        }
        jobs
    }

    /// Files read by [`FileJob::read`] taken in: clips kept, models uploaded and kept, as
    /// reading them here would have (a file already in stays as it is).
    pub fn take_files(&mut self, r: &mut Renderer, files: Vec<(FileJob, FileRead)>) {
        for (job, read) in files {
            match read {
                FileRead::Clip(a) => {
                    if !self.anims.contains_key(&job.name) {
                        self.anims.insert(job.name, clip_rt(a));
                    }
                }
                FileRead::Model(m) => self.take_model(r, &job.name, m),
            }
        }
    }

    /// `known`: the textures on the GPU already, left out (None beside their names).
    fn read_model(dir: &Path, name: &str, known: Option<&std::sync::Mutex<HashSet<String>>>) -> Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)> {
        use std::sync::atomic::Ordering::Relaxed;
        let t = std::time::Instant::now();
        let bytes = nvv_cooked::texpak::read_actor_file(dir, "models", name)?;
        let t1 = t.elapsed().as_micros() as u64;
        let mut f = match ModelFile::from_bytes(&bytes) {
            Ok(f) => f,
            Err(e) => {
                MODELS_BROKEN.fetch_add(1, Relaxed);
                let mut said = BROKEN_MODEL.lock().unwrap_or_else(|p| p.into_inner());
                said.get_or_insert_with(|| format!("{name}: {e}"));
                return None;
            }
        };
        sockets::fit(&mut f);
        let t2 = t.elapsed().as_micros() as u64;
        let wanted: Vec<String> = {
            let known = known.map(|k| k.lock().unwrap_or_else(|e| e.into_inner()));
            f.textures.iter().filter(|n| !known.as_ref().is_some_and(|k| k.contains(*n))).cloned().collect()
        };
        let mut read: HashMap<String, Option<Vec<u8>>> = wanted.iter().cloned().zip(nvv_cooked::read_textures(dir, &wanted)).collect();
        let tex: Vec<(String, Option<Vec<u8>>)> = f.textures.iter().map(|n| (n.clone(), read.remove(n).flatten())).collect();
        let driven = looks(dir).models.get(name);
        darkglow::share_levels(&mut f);
        darkglow::leave_out(
            &mut f,
            |k| driven.is_some_and(|d| d.iter().any(|b| b.0 as usize == k)),
            |n| tex.iter().find(|(t, _)| t == n).and_then(|(_, b)| b.clone()).or_else(|| nvv_cooked::read_texture(dir, n)),
        );
        let t3 = t.elapsed().as_micros() as u64;
        MODEL_READ_US[0].fetch_add(t1, Relaxed);
        MODEL_READ_US[1].fetch_add(t2 - t1, Relaxed);
        MODEL_READ_US[2].fetch_add(t3 - t2, Relaxed);
        MODELS_READ.fetch_add(1, Relaxed);
        MODEL_READ_US[3].fetch_add((bytes.len() + tex.iter().map(|x| x.1.as_ref().map_or(0, |b| b.len())).sum::<usize>()) as u64 / 1024, Relaxed);
        Some((f, tex))
    }

    /// The model if it is in; otherwise asks for it (read on a worker, or here when `sync`).
    fn model(&mut self, r: &mut Renderer, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<ModelRt>> {
        if let Some(m) = self.models.get(name) {
            return m.clone();
        }
        if self.sync {
            let t = std::time::Instant::now();
            let load = Self::read_model(&self.dir, name, None);
            let read = t.elapsed().as_micros() as u64;
            let out = self.upload(r, name, load);
            SYNC_LOAD_US[0].fetch_add(read, std::sync::atomic::Ordering::Relaxed);
            SYNC_LOAD_US[1].fetch_add((t.elapsed().as_micros() as u64).saturating_sub(read), std::sync::atomic::Ordering::Relaxed);
            SYNC_LOAD_US[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return out;
        }
        self.wanting.1 += 1;
        if !self.pending.contains(name) && self.pending.len() < if self.loading { LOADING_MODEL_READS } else { MAX_MODEL_READS } {
            self.pending.insert(name.to_string());
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.tx.clone());
            let known = r.textures.resident_set();
            spawn(Box::new(move || {
                let load = nvv_cooked::again::tried(|| Self::read_model(&dir, &n, Some(&known))).flatten();
                let _ = tx.send((n, load));
            }));
        }
        None
    }

    /// A clip for drawing: at once in a set read in place (`sync`), else once a worker has
    /// read it (None until then).
    /// What lies over actor `i`'s clip (the arms with a weapon, an idle) and whether each is
    /// read yet, for the test script's `where`.
    #[doc(hidden)]
    pub fn describe_layers(&self, i: usize) -> String {
        let state = |n: &str| match self.anims.get(n) {
            Some(Some(_)) => "read",
            Some(None) => "MISSING",
            None if self.clips_pending.contains(n) => "pending",
            None => "not asked for",
        };
        let over = self.overlay.get(&i).map(|(n, t)| format!("{n} at {t:.2} ({})", state(n)));
        let idle = self.idle_layer.get(&i).map(|(n, t, w)| format!("{n} at {t:.2} by {w:.2} ({})", state(n)));
        format!("arms {over:?} whole {} idle {idle:?} held {:?} fading {}", self.overlay_whole.contains(&i), self.held.get(&i), self.fading.contains_key(&i))
    }

    fn anim_async(&mut self, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<AnimRt>> {
        if self.sync {
            return self.anim(name);
        }
        if let Some(a) = self.anims.get(name) {
            return a.clone();
        }
        if self.clips_pending.insert(name.to_string()) {
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.clip_tx.clone());
            spawn(Box::new(move || {
                let read = || nvv_cooked::texpak::read_actor_file(&dir, "anims", &n).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty());
                let a = nvv_cooked::again::tried(read).flatten();
                let _ = tx.send((n, a));
            }));
        }
        None
    }

    /// See [`refused`].
    fn refused(&mut self, sub: &'static str, name: &str) -> bool {
        refused(&self.dir, &mut self.reads_refused, sub, name)
    }

    /// Uploads models the workers read, within the frame budget.
    fn collect(&mut self, r: &mut Renderer, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.rigs.collect(&mut self.skeletons, |name| refused(&self.dir, &mut self.reads_refused, "skeletons", name));
        while let Ok((name, a)) = self.clip_rx.try_recv() {
            self.clips_pending.remove(&name);
            if a.is_none() && self.refused("anims", &name) {
                continue; // asked for again by the next draw
            }
            let a = a.map(|a| Rc::new(AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }));
            self.anims.insert(name, a);
        }
        let t = Instant::now();
        while t.elapsed().as_secs_f32() * 1000.0 < if self.loading { LOADING_UPLOAD_MS } else { UPLOAD_BUDGET_MS } {
            let Ok((name, load)) = self.rx.try_recv() else { break };
            // A texture the worker could not read (the card refuses a file now and then on the
            // Vita): asked for again on a worker. The upload below would read it here, 77-276 ms
            // of a frame (2026-12-24).
            let missing = |load: &ModelRead| load.as_ref().is_some_and(|(_, tex)| tex.iter().any(|(n, b)| b.is_none() && r.textures.lookup_shared(n).is_none()));
            if !self.sync && missing(&load) {
                let again = self.read_again.entry(name.clone()).or_default();
                if *again < READS_AGAIN {
                    *again += 1;
                    let (dir, tx) = (self.dir.clone(), self.tx.clone());
                    spawn(Box::new(move || {
                        let load = load.map(|(f, mut tex)| {
                            for (n, b) in tex.iter_mut().filter(|t| t.1.is_none()) {
                                *b = nvv_cooked::read_texture(&dir, n);
                            }
                            (f, tex)
                        });
                        let _ = tx.send((name, load));
                    }));
                    continue;
                }
            }
            self.read_again.remove(&name);
            self.pending.remove(&name);
            if load.is_none() && self.refused("models", &name) {
                continue;
            }
            self.upload(r, &name, load);
        }
        self.upload_ms_max = self.upload_ms_max.max(t.elapsed().as_secs_f32() * 1000.0);
    }

    fn upload(&mut self, r: &mut Renderer, name: &str, load: Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>) -> Option<Rc<ModelRt>> {
        let streamed = !self.sync;
        let dir = &self.dir;
        let driven = looks(dir).models.get(name);
        let m = load.map(|(f, tex)| {
            let mut m = upload_model(r, Some(dir), &f, &tex, streamed, false);
            if let Some(d) = driven {
                m.looks = m.file_index.iter().map(|fi| d.iter().find(|b| b.0 == *fi).map(|b| (b.1.clone(), b.2))).collect();
            }
            Rc::new(m)
        });
        if m.is_some() {
            self.stats.models_loaded += 1;
        }
        if let Some(Some(old)) = self.models.insert(name.to_string(), m.clone()) {
            if let Ok(old) = Rc::try_unwrap(old) {
                free_model_rt(r, old);
            }
        }
        m
    }

    /// The people's draw by part ([`ACTOR_PARTS`]): average milliseconds a frame since the
    /// last call (where 11.5 ms of the Vita's frame went outdoors, 2026-12-16).
    pub fn take_parts() -> Option<[f32; ACTOR_PARTS.len()]> {
        use std::sync::atomic::Ordering::Relaxed;
        let n = ACTOR_FRAMES.swap(0, Relaxed);
        let us: Vec<u64> = ACTOR_US.iter().map(|a| a.swap(0, Relaxed)).collect();
        (n > 0).then(|| std::array::from_fn(|k| us[k] as f32 / n as f32 / 1000.0))
    }

    /// Draws the actors of `place` near `camera`. `seconds` drives their idle clips; models
    /// not in yet are read with `spawn` (a worker) and drawn once uploaded.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        r: &mut Renderer,
        place: Place,
        viewproj: &Mat4,
        planes: &[Vec4; 6],
        camera: Vec3,
        light: &Lighting,
        seconds: f32,
        spawn: &dyn Fn(Box<dyn FnOnce() + Send>),
    ) {
        self.draw_after(r, place, viewproj, planes, camera, light, seconds, spawn, |_, _| {});
    }

    /// The world gives its static passes in two halves: the solid ones while helpers scan this
    /// frame's actors, the cut-outs, sky and ground layers once the solid parts of whoever
    /// stands right before the camera are drawn, so that what they cover is not painted (a
    /// Securitron at arm's length on the Strip: 23 fps with the palms behind it painted first,
    /// 30 without them; the Vita, 2026-12-26).
    ///
    /// The world can submit its static passes while helpers scan this frame's
    /// actor positions. The prefix only accesses the renderer. Shadow drawing
    /// and collecting uploaded models leave all the scan inputs unchanged.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_after(
        &mut self,
        r: &mut Renderer,
        place: Place,
        viewproj: &Mat4,
        planes: &[Vec4; 6],
        camera: Vec3,
        light: &Lighting,
        seconds: f32,
        spawn: &dyn Fn(Box<dyn FnOnce() + Send>),
        mut before: impl FnMut(&mut Renderer, Half),
    ) {
        let mut tail = Instant::now();
        let mut near = Vec::new();
        let opacity = &self.opacity;
        scan_near(&self.placed, &self.states, &self.hidden, place, camera, ACTOR_DISTANCE,
            &mut self.near_buf, &mut near, |i| opacity.get(&i).is_none_or(|&o| o > 0.0), || {
                before(r, Half::Solid);
                tail = Instant::now();
            });
        let mut t = tail;
        // Timed for the world's set only (the player's rigs are drawn apart).
        let timed = self.timed;
        let mark = |k: usize, t: &mut std::time::Instant| {
            let now = std::time::Instant::now();
            if timed {
                ACTOR_US[k].fetch_add((now - *t).as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
                FRAME_ACTOR_US[k].fetch_add((now - *t).as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
            }
            *t = now;
        };
        if timed {
            ACTOR_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // Of the people: the lookups and clips before the pose, and the pose itself.
        let (mut prep_us, mut pose_us) = (0u64, 0u64);
        // Count only the exposed end of the scan in the actor timings.
        mark(2, &mut t);
        // The rest of the world, then the shadows on all of it, before the people (but for the
        // solid parts of the closest, which are in front of what is shaded).
        let mut world_rest = |r: &mut Renderer| {
            before(r, Half::Rest);
            let t = Instant::now();
            if let Some(mut sh) = r.shadows.take() {
                sh.draw(r, viewproj, camera, light);
                r.shadows = Some(sh);
            }
            if timed {
                let us = t.elapsed().as_micros() as u64;
                ACTOR_US[0].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
                FRAME_ACTOR_US[0].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
            }
        };
        self.collect(r, spawn);
        // The skeletons something asked for since the last draw.
        let mut wanted = std::mem::take(&mut self.rigs_wanted);
        wanted.retain(|n| !self.skeletons.contains_key(n));
        for n in &wanted {
            self.rigs.request_up_to(&self.dir, n, spawn, 4);
        }
        mark(1, &mut t);
        self.stats.drawn = 0;
        self.stats.triangles = 0;
        self.wanting = (Some(place), 0);
        let dt = (seconds - self.last_seconds).clamp(0.0, 0.1);
        self.last_seconds = seconds;
        let objects: Vec<SwapObject> = self.objects.iter().filter(|o| o.shown && o.place == place && o.world.w_axis.truncate().distance(camera) < ACTOR_DISTANCE).cloned().collect();
        if near.is_empty() && objects.is_empty() && self.loose.is_empty() && self.animated.is_empty() {
            world_rest(r);
            return;
        }
        let mut drew_any = false;
        let lamps = match place {
            Place::Interior(cell) => self.lamps.remove(&cell).unwrap_or_default(),
            _ => r.lamps.clone(),
        };
        let room_light = light;
        mark(3, &mut t);
        self.lod_frame = self.lod_frame.wrapping_add(1);
        // Poses kept only for those still near (in order: `near` rises).
        self.pose_kept.retain(|k, _| near.binary_search(k).is_ok());
        self.pal_kept.retain(|k, _| near.binary_search(k).is_ok());
        self.levels[0].retain(|k, _| near.binary_search(k).is_ok());
        // Behind a loading picture the nearest are asked for first.
        if self.loading {
            near.sort_by(|a, b| self.states[*a].pos.distance_squared(camera).total_cmp(&self.states[*b].pos.distance_squared(camera)));
        }
        // Three steps, so that a crowd's poses are made on every core (24 people in the Tops:
        // 10.3 ms of the main thread, 2026-12-24): who is drawn and from what; the poses and
        // the palettes, on the frame's helpers; the draws. No step of one actor reads another's.
        // Borrowed for the loop, not copied: a record is five to eight strings.
        let placed = std::mem::take(&mut self.placed);
        let layers = std::mem::take(&mut self.layers);
        let mut shown: Vec<Shown> = Vec::with_capacity(near.len());
        let t_prep = std::time::Instant::now();
        for i in near {
            let p = &placed[i];
            let st = self.states[i];
            let (Some(sk), Some(m)) = (self.draw_rig(&p.skeleton, spawn), self.model(r, &p.model, spawn)) else { continue };
            // In layers: each layer's model (all in before it is drawn so), and the skins.
            let layered: Option<(Vec<Rc<ModelRt>>, [Option<usize>; 2], Vec<Option<[f32; 3]>>)> = layers.get(&i).and_then(|l| {
                let ms: Vec<Option<Rc<ModelRt>>> = l.models.iter().map(|n| self.model(r, n, spawn)).collect();
                // The skin texture of the body (hands) layer: its batch marked as skin (the
                // race upper body's underwear is a batch of its own), else its first.
                let mut skin_of = |this: &mut Self, n: &Option<String>, kind: u8| {
                    n.as_ref().and_then(|n| this.model(r, n, spawn)).and_then(|m| {
                        let k = m.skin.iter().position(|&s| s == kind).unwrap_or(0);
                        m.batches.get(k).and_then(|b| b.texture)
                    })
                };
                let skins = [skin_of(self, &l.body, 1), skin_of(self, &l.hands, 2)];
                ms.into_iter().collect::<Option<Vec<_>>>().map(|v| (v, skins, l.tints.clone()))
            });
            let (walk, run) = self.moves_of(i, p);
            let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
            let turn = self.turning.get(&i).filter(|_| st.clip == Clip::Idle).cloned();
            let clip_name = match &turn {
                Some((c, _)) => Some(c.as_str()),
                None => sit.as_deref().or(clip_file(p, walk.as_ref(), run.as_ref(), st.clip)),
            };
            let base_t = turn.as_ref().map_or(st.anim_t, |t| t.1);
            // A clip still being read: the idle one meanwhile. The walk and fight clips are
            // asked for as soon as the actor is drawn, before it needs them.
            for c in [walk.as_deref(), run.as_deref(), p.run.as_deref(), p.attack.as_deref()].into_iter().flatten() {
                let _ = self.anim_async(c, spawn);
            }
            let anim = clip_name.and_then(|a| self.anim_async(a, spawn)).or_else(|| p.anim.as_deref().and_then(|a| self.anim_async(a, spawn)));
            // Not drawn until a clip is in: in its bind pose it stood a frame or more with
            // its arms out (a T-pose) as it came into view.
            if anim.is_none() && p.anim.is_some() && !self.ragdoll.contains_key(&i) {
                self.wanting.1 += usize::from(clip_name.or(p.anim.as_deref()).is_some_and(|c| !self.anims.contains_key(c)));
                continue;
            }
            let drawn_clip = if anim.is_some() { clip_name.map(str::to_string) } else { None };
            // A ragdoll lies where its bodies are: no falling over on top.
            let ragdolled = self.ragdoll.contains_key(&i);
            let world_m = if ragdolled { state_matrix(p, &ActorState { fall: 0.0, ..st }) } else { state_matrix(p, &st) };
            let world_m = self.adjust.get(&i).map_or(world_m, |a| world_m * *a);
            let c = world_m.transform_point3(m.center);
            let rad = m.radius * p.scale.abs();
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad * pl.truncate().length()) {
                continue;
            }
            #[cfg(feature = "plan-trace")]
            if timed && !st.dead && !ragdolled && st.fall == 0.0 && st.pos.distance(camera) < SKIN_EVERY_FRAME_WITHIN {
                crate::motion::WORLD.with_borrow_mut(|m| m.drawn(p.form_id as usize, seconds, st.pos, st.rot_z));
            }
            // Lit at the chest.
            let light = crate::lamps::lit(room_light, &lamps, st.pos + Vec3::Z * 80.0 * p.scale);
            let level = level(&mut self.levels[0], i, r.people_pixels, viewproj, camera, c, rad, p.scale.abs());
            let over = self.overlay.get(&i).cloned().and_then(|(c, t)| Some((self.anim_async(&c, spawn)?, c, t)));
            let whole = self.overlay_whole.contains(&i);
            let whole_clip = drawn_clip;
            let drawn_clip = if whole || p.form_id == crate::thirdperson::PLAYER_BODY_REF {
                over.as_ref().map(|(_, n, _)| format!("{}|{n}", whole_clip.as_deref().unwrap_or(""))).or(whole_clip)
            } else if over.is_some() {
                // The arms' clip coming or going (a weapon raised or lowered) blends; its
                // change between aim and shot does not, so the shot's kick is not dulled.
                // Before, the arms snapped into and out of the aim.
                Some(format!("{}|arms", whole_clip.as_deref().unwrap_or("")))
            } else {
                whole_clip
            };
            // The idle the game asks for, over the bones its clip moves; a clip that is not
            // in yet is asked for and left out this frame.
            let idle = self.idle_layer.get(&i).cloned().and_then(|(c, t, w)| Some((self.anim_async(&c, spawn)?, c, t, w)));
            // Not over a whole-body clip (a swing, a block, a hit reaction): the idle bent
            // those out of shape.
            let idle = idle.filter(|_| !whole);
            // The clip and the idle shown: a change of either blends in from the pose shown
            // before it (two idles in a row cross-fade).
            let drawn_clip = match (&drawn_clip, &idle) {
                (Some(c), Some((_, n, ..))) => Some(format!("{c}|{n}")),
                _ => drawn_clip,
            };
            let changed = self.shown.get(&i).is_some_and(|(c, _)| *c != drawn_clip);
            // The Rust port's visual LOD for bodies (`vita/nvv-game/src/actor_anim.rs`:
            // ANIMATE_WITHIN, SKIN_EVERY_FRAME_WITHIN, SKIN_EVERY_THIRD_BEYOND; the user
            // allowed reduced visual fidelity, 2026-11-12): beyond 3000 units a body keeps
            // its last pose every other frame, beyond 5000 two frames of three (staggered by
            // actor); never while its clip or idle changes, a blend
            // runs, an arms' clip plays, or it falls, dies or lies in a ragdoll. Clocks run
            // on; where it stands follows it every frame.
            let away = st.pos.distance(camera);
            let still = !changed && over.is_none() && !ragdolled && !self.fading.contains_key(&i) && !(st.dead && st.fall < 1.0);
            let skip = away > ANIMATE_WITHIN || self.lod_frame.wrapping_add(i as u32) % if away > SKIN_EVERY_THIRD_BEYOND { 3 } else { 2 } != 0;
            let keep_pose = seconds > 0.0 && still && away > SKIN_EVERY_FRAME_WITHIN && skip;
            let kept = if keep_pose || (ragdolled && st.dead) { self.pose_kept.get(&i).cloned() } else { None };
            let reused = kept.is_some();
            if !reused {
                // A new clip blends in from the pose shown before it, when this set's clock runs:
                // the player's rigs draw with no time (`seconds` 0), and a blend that never moved
                // on held the old weapon's pose on the new one (the 9mm drawn in the Varmint
                // Rifle's hands, 2026-11-30).
                if changed && self.no_fade.remove(&i) {
                    self.fading.remove(&i);
                } else if changed && !ragdolled && seconds > 0.0 {
                    if let Some((_, before)) = self.shown.get(&i) {
                        self.fading.insert(i, (before.clone(), 0.0));
                    }
                }
                if let Some((_, age)) = self.fading.get_mut(&i) {
                    *age += dt;
                }
            }
            // The palettes of the models drawn (the layers', else the one model's): those made
            // from this same kept pose for these same models when the pose is kept, else made
            // now (and kept with the pose).
            let drawn_models: Vec<usize> = match &layered {
                Some((ms, ..)) => ms.iter().map(|lm| Rc::as_ptr(lm) as usize).collect(),
                None => vec![Rc::as_ptr(&m) as usize],
            };
            let pals = self.pal_kept.get(&i).filter(|(ids, _)| reused && *ids == drawn_models).map(|(_, pals)| pals.clone());
            shown.push(Shown {
                i,
                st,
                sk,
                m,
                layered,
                clip_name: clip_name.map(str::to_string),
                base_t,
                world_m,
                light,
                level,
                anim,
                over: over.map(|(a, _, t)| (a, t, whole)),
                idle,
                drawn_clip,
                keep: (ragdolled && st.dead) || (away > SKIN_EVERY_FRAME_WITHIN && seconds > 0.0),
                drawn_models,
                close: close(c.distance(camera), rad),
                world: kept,
                pals,
            });
        }
        prep_us += t_prep.elapsed().as_micros() as u64;
        let t_pose = std::time::Instant::now();
        let made = {
            let mut jobs: Vec<PoseJob> = Vec::with_capacity(shown.len());
            let mut fallen: Vec<PoseJob> = Vec::new();
            for (k, a) in shown.iter().enumerate().filter(|(_, a)| a.pals.is_none()) {
                let rag = self.ragdoll.get(&a.i).map(Vec::as_slice);
                let palettes: Vec<&[usize]> = match &a.layered {
                    Some((ms, ..)) => ms.iter().map(|lm| lm.palette.as_slice()).collect(),
                    None => vec![a.m.palette.as_slice()],
                };
                let job = PoseJob {
                    k,
                    sk: &a.sk,
                    kept: a.world.as_deref().map(Vec::as_slice),
                    anim: a.anim.as_deref(),
                    base_t: a.base_t,
                    over: a.over.as_ref().map(|(o, t, whole)| (o.as_ref(), *t, *whole)),
                    idle: a.idle.as_ref().filter(|_| !a.st.dead).map(|(o, _, t, w)| (o.as_ref(), *t, *w)),
                    from: self.fading.get(&a.i).map(|(from, age)| (from.as_slice(), *age)),
                    rag,
                    world_m: &a.world_m,
                    head: (rag.is_none() && !a.st.dead).then(|| Head {
                        want: self.look_at.get(&a.i).copied(),
                        now: self.look_now.get(&a.i).copied().unwrap_or(glam::Quat::IDENTITY),
                        nod: self.nod.get(&a.i).copied(),
                    }),
                    dt,
                    // The room for all of it, from this thread: the helpers take no memory (the
                    // heap has one lock, and three threads at it were slower than one alone).
                    local: Vec::with_capacity(a.sk.bind_local.len()),
                    world: Vec::with_capacity(a.sk.bind_local.len()),
                    pals: palettes.iter().map(|p| Vec::with_capacity(p.len() * 12)).collect(),
                    palettes,
                    faded: false,
                    eased: None,
                };
                // A ragdoll's pose takes memory as it is made: here.
                if rag.is_some() { fallen.push(job) } else { jobs.push(job) }
            }
            crate::par::chunks_mut_with(&mut jobs, 1, |_, js| js.iter_mut().for_each(PoseJob::run), || fallen.iter_mut().for_each(PoseJob::run));
            jobs.into_iter().chain(fallen).map(|j| PoseMade { k: j.k, local: j.local, world: j.world, pals: j.pals, faded: j.faded, eased: j.eased, headed: j.head.is_some() }).collect::<Vec<_>>()
        };
        for j in made {
            let a = &mut shown[j.k];
            if a.world.is_none() {
                if j.faded {
                    self.fading.remove(&a.i);
                }
                self.shown.insert(a.i, (a.drawn_clip.take(), j.local));
                if j.headed {
                    match j.eased {
                        Some(q) => self.look_now.insert(a.i, q),
                        None => self.look_now.remove(&a.i),
                    };
                }
                let world = Rc::new(j.world);
                if a.keep {
                    self.pose_kept.insert(a.i, world.clone());
                } else {
                    self.pose_kept.remove(&a.i);
                }
                // A new pose: the palettes made from the old one are of no use.
                self.pal_kept.remove(&a.i);
                a.world = Some(world);
            }
            let pals = Rc::new(j.pals);
            if self.pose_kept.get(&a.i).zip(a.world.as_ref()).is_some_and(|(k, w)| Rc::ptr_eq(k, w)) {
                self.pal_kept.insert(a.i, (std::mem::take(&mut a.drawn_models), pals.clone()));
            }
            a.pals = Some(pals);
        }
        pose_us += t_pose.elapsed().as_micros() as u64;
        // The closest ones' solid parts, the rest of the world, then everyone (without those).
        for (solid, a) in shown.iter().filter(|a| a.close).map(|a| (true, Some(a))).chain([(false, None)]).chain(shown.iter().map(|a| (false, Some(a)))) {
            let Some(Shown { i, st, sk, m, layered, clip_name, base_t, world_m, light, level, idle, world, pals, close, .. }) = a else {
                if drew_any {
                    unsafe { finish(r) };
                    drew_any = false;
                }
                mark(4, &mut t);
                world_rest(r);
                t = Instant::now();
                continue;
            };
            let (Some(world), Some(pals)) = (world, pals) else { continue };
            let (i, st, base_t, world_m, level) = (*i, *st, *base_t, *world_m, *level);
            let (p, clip_name) = (&placed[i], clip_name.as_deref());
            let half = if solid { Some(Half::Solid) } else { close.then_some(Half::Rest) };
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let over = self.texture_override.get(&i).copied();
            let highlight = self.highlight.filter(|h| h.0 == i).or_else(|| self.spotted.contains(&i).then_some((i, Some(0), self.spot_glow.0, self.spot_glow.1)));
            // Gone by the end of the reach bit by bit, not at one step.
            let fade = 1.0 - self.opacity.get(&i).copied().unwrap_or(1.0) * nearness(st.pos.distance(camera), ACTOR_DISTANCE);
            let screen = self.screen_face.get(&i).map(|&to| (self.screen_faces.as_slice(), to));
            // The clips that show, the one on top first.
            // The dead: only what their skeleton's death clip leaves (the original plays its
            // `Death` group and no idle), so a Securitron's screen goes out and a Mister
            // Gutsy's jets with it. Found dead: as the clip ends.
            let death = self.deaths.get(&p.skeleton);
            let died = death.filter(|_| st.dead).map(|c| (c.as_str(), self.lived.get(&i).map_or(f32::MAX, |t| (seconds - t).max(0.0)), true));
            if death.is_some() && !st.dead {
                self.lived.insert(i, seconds);
            }
            let playing: Vec<(&str, f32, bool)> = if let Some(d) = died { vec![d] } else { idle.iter().map(|(_, c, t, _)| (c.as_str(), *t, false)).chain(clip_name.map(|c| (c, base_t, st.dead))).collect() };
            let look = |model: &ModelRt, tint: Option<[f32; 3]>| {
                let glow = highlight.map(|(_, part, strength, colour)| {
                    (pack_part_mask(&model.palette, &sk.parents, part), [colour[0], colour[1], colour[2], strength])
                });
                SkinLook { tint, glow, fade, foliage: false, screen, states: look_states(model, &playing), half }
            };
            let worn = layered.as_ref().and_then(|_| layers.get(&i)?.models.first()).unwrap_or(&p.model);
            let face = face_of(&self.face, i, worn);
            let cuts = self.cut.get(&i);
            match layered {
                Some((ms, skins, tints)) => {
                    let names = layers.get(&i).map(|l| l.models.as_slice()).unwrap_or_default();
                    for (k, lm) in ms.iter().enumerate() {
                        let lpal = &pals[k];
                        let f = if k == 0 { face } else { None };
                        let tint = tints.get(k).copied().flatten();
                        let cut_k = names.get(k).and_then(|n| cuts.and_then(|c| c.get(n)));
                        self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, lm, lpal, viewproj, &world_m, camera, light, over, &look(lm, tint), f, *skins, cut_k, level) };
                    }
                }
                None => {
                    let cut_m = cuts.and_then(|c| c.get(&p.model));
                    self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, m, &pals[0], viewproj, &world_m, camera, light, over, &look(m, None), face, [None; 2], cut_m, level) }
                }
            }
            if solid {
                continue;
            }
            // A weapon in hand, at the skeleton's weapon node (not on the dead).
            if let (Some(name), Some(bw), false) = (self.held.get(&i).cloned(), self.weapon_place(i, sk, world), st.dead) {
                if let Some(hm) = self.model(r, &name, spawn) {
                    let hand = world_m * Mat4::from(bw);
                    if self.attached_on {
                        for (an, local) in self.attached.get(&i).cloned().unwrap_or_default() {
                            if let Some(am) = self.model(r, &an, spawn) {
                                let at = hand * local;
                                self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &am, &ONE_BONE, viewproj, &at, camera, light, None, &SkinLook { fade, ..Default::default() }, None, [None; 2], None, level) };
                            }
                        }
                    }
                    let (key, time) = self.overlay.get(&i).map_or((clip_name, base_t), |(n, t)| (Some(n.as_str()), *t));
                    if let Some((rig, motion)) = key.and_then(|key| self.weapon_motion.get(key)) {
                        let mut palette = [0.0; 32 * 12];
                        let palette = &mut palette[..rig.palette.len() * 12];
                        weapon_palette(palette, motion, time);
                        self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, rig, palette, viewproj, &hand, camera, light, None, &SkinLook { fade, ..Default::default() }, None, [None; 2], None, level) };
                    } else {
                        self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &hm, &ONE_BONE, viewproj, &hand, camera, light, None, &SkinLook { fade, ..Default::default() }, None, [None; 2], None, level) };
                    }
                }
            }
            // What it holds while its idle plays, on the bone the model names; one hung from
            // the root was made against where that rests, which clips hold at the actor's
            // place [NVForever anim_objects.rs, held_root_bind].
            if let Some((props, t)) = self.props.get(&i).filter(|_| !st.dead).cloned() {
                for prop in &props {
                    let Some(b) = sk.names.iter().position(|n| n.eq_ignore_ascii_case(&prop.bone)) else { continue };
                    let Some(pm) = self.model(r, &prop.model, spawn) else { continue };
                    let on = if prop.bone.eq_ignore_ascii_case("Bip01") { sk.inv_bind_world.get(b).map(|m| m.inverse()) } else { world.get(b).copied() };
                    let Some(on) = on else { continue };
                    let at = world_m * Mat4::from(on);
                    let motion = match prop.parts.as_deref() {
                        // Not shown before its clip is in: its parts rest elsewhere.
                        Some(c) => match self.anim_async(c, spawn).filter(|a| a.frames.len() >= 2 && pm.palette.len() <= 32 && a.bones.iter().all(|&b| b < pm.palette.len())) {
                            Some(a) => Some(a),
                            None => continue,
                        },
                        None => None,
                    };
                    let mut palette = [0.0; 32 * 12];
                    let palette = match &motion {
                        Some(a) => {
                            let palette = &mut palette[..pm.palette.len() * 12];
                            weapon_palette(palette, a, t);
                            &*palette
                        }
                        None => &ONE_BONE[..],
                    };
                    self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &pm, palette, viewproj, &at, camera, light, None, &SkinLook { fade, ..Default::default() }, None, [None; 2], None, level) };
                }
            }
            self.stats.drawn += 1;
        }
        self.placed = placed;
        self.layers = layers;
        if timed {
            ACTOR_US[8].fetch_add(prep_us, std::sync::atomic::Ordering::Relaxed);
            ACTOR_US[9].fetch_add(pose_us, std::sync::atomic::Ordering::Relaxed);
            FRAME_ACTOR_US[8].fetch_add(prep_us, std::sync::atomic::Ordering::Relaxed);
            FRAME_ACTOR_US[9].fetch_add(pose_us, std::sync::atomic::Ordering::Relaxed);
        }
        mark(4, &mut t);
        let off = r.people_pixels;
        let level_of = |kept: &mut HashMap<usize, u8>, i: usize, m: &ModelRt, at: &Mat4| {
            let scale = at.x_axis.truncate().length();
            level(kept, i, off, viewproj, camera, at.transform_point3(m.center), m.radius * scale, scale)
        };
        // Small ones hang on a wall or lie on something as the loose ones do (posters, notes, mines).
        let near_vp = crate::nearer(viewproj);
        for o in objects {
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            let vp = if m.radius * o.world.x_axis.truncate().length() < LYING_RADIUS { &near_vp } else { viewproj };
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let light = &crate::lamps::lit(room_light, &lamps, o.world.transform_point3(m.center));
            self.stats.triangles += unsafe { draw_model(r, &self.programs, &m, &ONE_BONE, vp, &o.world, camera, light, o.texture.map(|t| r.textures.get(t)), level_of(&mut HashMap::new(), 0, &m, &o.world)) };
        }
        mark(5, &mut t);
        // The loose objects: within their distance (a small one nearer) and the view.
        let loose = std::mem::take(&mut self.loose);
        // Over the floors and shelves they lie on; the order between them stays.
        let loose_vp = crate::nearer(viewproj);
        for (index, o) in loose.iter().enumerate() {
            if !o.shown || o.place != place {
                continue;
            }
            let d = o.world.w_axis.truncate().distance(camera);
            if d > LOOSE_DISTANCE {
                continue;
            }
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            let rad = m.radius * o.world.x_axis.truncate().length();
            if rad < SMALL_RADIUS && d > SMALL_DISTANCE {
                continue;
            }
            let c = o.world.transform_point3(m.center);
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad * pl.truncate().length()) {
                continue;
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let mut light = crate::lamps::lit(room_light, &lamps, c);
            let glow = self.loose_marked.get(index).copied().unwrap_or(false).then(|| {
                let (k, c) = self.mark_glow;
                light.ambient += Vec3::from(c) * k * 0.8;
                ([65535.0; 4], [c[0], c[1], c[2], k])
            });
            let light = &light;
            let fade = 1.0 - nearness(d, if rad < SMALL_RADIUS { SMALL_DISTANCE } else { LOOSE_DISTANCE });
            let look = SkinLook { foliage: self.loose_foliage.get(index).copied().unwrap_or(false), glow, fade, ..Default::default() };
            let level = level_of(&mut self.levels[1], index, &m, &o.world);
            self.stats.triangles += unsafe {
                draw_model_skin(r, &self.programs, &m, &ONE_BONE, &loose_vp, &o.world, camera, light, o.texture.map(|t| r.textures.get(t)), &look, None, [None; 2], None, level)
            };
        }
        self.loose = loose;
        mark(6, &mut t);
        // The objects that move in place: posed by their clip, within their distance. (Posing
        // them on the frame's helpers saved nothing: 1.07 against 1.12 ms a frame, and
        // 4.1 ms with the helpers allocating, device 2026-12-17 b197/b198.)
        let animated = std::mem::take(&mut self.animated);
        let mut kept = std::mem::take(&mut self.object_kept);
        kept.retain(|k, _| *k < animated.len());
        self.carried_to.clear();
        for (k, o) in animated.iter().enumerate().filter(|(_, o)| o.shown && o.place == place) {
            let d = o.world.w_axis.truncate().distance(camera);
            if d > SCENE_DISTANCE && !o.afar {
                continue;
            }
            let (Some(sk), Some(m)) = (self.draw_rig(&o.skeleton, spawn), self.model(r, &o.model, spawn)) else { continue };
            let scale = o.world.x_axis.truncate().length();
            let mut rad = m.radius * scale;
            if !o.afar && ((rad < SMALL_RADIUS && d > SMALL_DISTANCE) || (rad < BIG_RADIUS && d > LOOSE_DISTANCE) || (rad < SCENE_RADIUS && m.looks.is_empty() && d > ACTOR_DISTANCE)) {
                continue;
            }
            let carried = self.carried(&sk, &m, o, spawn) * scale;
            let mut c = o.world.transform_point3(m.center);
            // Its pose now, made again only when what makes it changed.
            let far = carried > rad;
            let pose = |this: &mut Self, kept: &mut HashMap<usize, ObjectKept>| {
                let clip = o.clip.as_ref().and_then(|(c, t, hold)| Some((this.anim_async(c, spawn)?, *t, *hold)));
                if !kept.get(&k).is_some_and(|p| p.holds(&sk, &m, clip.as_ref(), far)) {
                    kept.insert(k, ObjectKept::new(&sk, &m, clip.as_ref(), far));
                }
            };
            if far {
                pose(self, &mut kept);
                if let Some((lo, hi)) = kept.get(&k).and_then(|p| p.span).filter(|(lo, hi)| lo.x <= hi.x) {
                    c = o.world.transform_point3((lo + hi) * 0.5);
                    rad += (hi - lo).length() * 0.5 * scale;
                }
                self.carried_to.insert(k, (c, rad));
            } else {
                rad += carried;
            }
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad * pl.truncate().length()) {
                continue;
            }
            if !far {
                pose(self, &mut kept);
            }
            let Some(pal) = kept.get(&k).map(|p| p.pal.as_slice()) else { continue };
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let light = &crate::lamps::lit(room_light, &lamps, c);
            let playing: Vec<(&str, f32, bool)> = o.clip.iter().map(|(c, t, hold)| (c.as_str(), *t, *hold)).collect();
            let reach = if o.afar || rad >= SCENE_RADIUS || (rad >= BIG_RADIUS && !m.looks.is_empty()) { SCENE_DISTANCE } else if rad >= BIG_RADIUS { ACTOR_DISTANCE } else if rad >= SMALL_RADIUS { LOOSE_DISTANCE } else { SMALL_DISTANCE };
            let fade = if o.afar { 0.0 } else { 1.0 - nearness(d, reach) };
            let look = SkinLook { states: look_states(&m, &playing), fade, ..Default::default() };
            let level = level_of(&mut self.levels[2], k, &m, &o.world);
            self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &m, pal, viewproj, &o.world, camera, light, None, &look, None, [None; 2], None, level) };
        }
        if let (Place::Interior(cell), false) = (place, lamps.is_empty()) {
            self.lamps.insert(cell, lamps);
        }
        self.animated = animated;
        self.object_kept = kept;
        if drew_any {
            unsafe { finish(r) };
        }
        mark(7, &mut t);
    }

    /// How far, in the model's space, the clip `o` plays carries its model from where the file
    /// rests: a vertibird's rests at the start of its flight, 16 600 units from its reference,
    /// and its clip brings it there. 0 while the clip is not in. Measured once a clip, at
    /// CARRY_SAMPLES places and what it may do between two of them.
    fn carried(&mut self, sk: &SkelRt, m: &ModelRt, o: &AnimObject, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> f32 {
        const CARRY_SAMPLES: usize = 24;
        let Some((clip, ..)) = &o.clip else { return 0.0 };
        if let Some(&v) = self.carries.get(&o.model).and_then(|c| c.get(clip)) {
            return v;
        }
        let Some(a) = self.anim_async(clip, spawn) else { return 0.0 };
        let long = (a.frames.len().max(2) - 1) as f32 / a.fps;
        let (mut far, mut step) = (0.0f32, 0.0f32);
        let mut before: Vec<Vec3> = Vec::new();
        for s in 0..=CARRY_SAMPLES {
            let mut local = sk.bind_local.clone();
            layer_idle(&mut local, &a, long * s as f32 / CARRY_SAMPLES as f32, 1.0, None);
            let at = middles(sk, m, &compose(sk, &local));
            far = at.iter().fold(far, |f, p| f.max(p.distance(m.center)));
            step = at.iter().zip(&before).fold(step, |f, (p, q)| f.max(p.distance(*q)));
            before = at;
        }
        self.carries.entry(o.model.clone()).or_default().insert(clip.clone(), far + step);
        far + step
    }

    /// An animated object's bones in its model's space, posed by its clip: None while the
    /// clip is not in.
    fn object_pose(&self, sk: &SkelRt, o: &AnimObject) -> Option<Vec<Affine3A>> {
        let clip = match &o.clip {
            Some((c, t, hold)) => Some((self.anims.get(c).cloned().flatten()?, *t, *hold)),
            None => None,
        };
        Some(object_world(sk, clip.as_ref()))
    }

    /// Animated object `k`'s bones in the world as it is drawn now (its collision follows
    /// them), None while its skeleton or clip is not in.
    pub fn object_bones(&mut self, k: usize) -> Option<Vec<Mat4>> {
        let o = self.animated.get(k)?.clone();
        // Only once the draw has read it (no read here).
        let sk = self.skeletons.get(&o.skeleton).cloned().flatten()?;
        let world = self.object_pose(&sk, &o)?;
        Some(world.iter().map(|b| o.world * Mat4::from(*b)).collect())
    }
}

/// The clip an animated object plays, once it is in: seconds into it, held at its end.
type ObjectClip = (Rc<AnimRt>, f32, bool);

/// An animated object's bones in its model's space (its stored pose without a clip).
fn object_world(sk: &SkelRt, clip: Option<&ObjectClip>) -> Vec<Affine3A> {
    let mut local = sk.bind_local.clone();
    match clip {
        Some((a, t, true)) => layer_idle(&mut local, a, *t, 1.0, None),
        Some((a, t, false)) => sample_into(&mut local, a, *t, None, None),
        None => {}
    }
    compose(sk, &local)
}

/// An animated object's palette and what it was made from. The pose is a function of the
/// skeleton, the model's palette and the clip's frame alone, so while those are the same it
/// is the same to the bit. Weak: nothing is kept in memory for this, and an address held
/// weakly is never given to another.
struct ObjectKept {
    sk: Weak<SkelRt>,
    m: Weak<ModelRt>,
    /// The clip, held at its end or not, and where between two of its frames.
    clip: Option<(Weak<AnimRt>, bool, (usize, u32))>,
    pal: Vec<f32>,
    /// The corners of [`middles`], for one its clip carries away.
    span: Option<(Vec3, Vec3)>,
}

impl ObjectKept {
    fn new(sk: &Rc<SkelRt>, m: &Rc<ModelRt>, clip: Option<&ObjectClip>, span: bool) -> Self {
        let world = object_world(sk, clip);
        let pal = bone_palette(&world, sk, m);
        let span = span.then(|| middles(sk, m, &world).iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), &p| (lo.min(p), hi.max(p))));
        ObjectKept { sk: Rc::downgrade(sk), m: Rc::downgrade(m), clip: clip.map(|(a, t, hold)| (Rc::downgrade(a), *hold, clip_place(a, *t, *hold))), pal, span }
    }

    /// Whether it is what [`ObjectKept::new`] would make of these.
    fn holds(&self, sk: &Rc<SkelRt>, m: &Rc<ModelRt>, clip: Option<&ObjectClip>, span: bool) -> bool {
        std::ptr::eq(self.sk.as_ptr(), Rc::as_ptr(sk))
            && std::ptr::eq(self.m.as_ptr(), Rc::as_ptr(m))
            && (!span || self.span.is_some())
            && match (&self.clip, clip) {
                (None, None) => true,
                (Some((a, h, at)), Some((b, t, hold))) => std::ptr::eq(a.as_ptr(), Rc::as_ptr(b)) && h == hold && *at == clip_place(b, *t, *hold),
                _ => false,
            }
    }
}

/// The frame of `a` at `t` seconds and how far on to the next (its bits), as [`layer_idle`]
/// (`hold`) and [`sample_into`] take them.
fn clip_place(a: &AnimRt, t: f32, hold: bool) -> (usize, u32) {
    let n = a.frames.len();
    let f = if hold { (t * a.fps).clamp(0.0, (n.max(1) - 1) as f32) } else { (t * a.fps).rem_euclid((n.max(2) - 1) as f32) };
    (f.floor() as usize, f.fract().to_bits())
}

/// Where each bone of a model's palette puts the model's middle, in the model's space: the
/// model lies within its radius of these.
fn middles(sk: &SkelRt, m: &ModelRt, world: &[Affine3A]) -> Vec<Vec3> {
    m.palette
        .iter()
        .map(|&b| (world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY)).transform_point3(m.center))
        .collect()
}

/// Animated objects this big (REPCONN's rockets under their dome, vertibirds) are played and
/// drawn as far as the original keeps the cells around the player: two cells on each side
/// (uGridsToLoad 5), which is how far the platform is that one watches the launch from.
pub const SCENE_RADIUS: f32 = 700.0;
pub const SCENE_DISTANCE: f32 = 12288.0;

/// Animated objects smaller than this radius are drawn within [`LOOSE_DISTANCE`], bigger
/// ones (gates, reflectors) within [`ACTOR_DISTANCE`] [design].
const BIG_RADIUS: f32 = 250.0;

/// Loose objects are drawn within this many units of the camera, and those smaller than
/// [`SMALL_RADIUS`] within [`SMALL_DISTANCE`] [design: a cup is a few pixels beyond it].
pub const LOOSE_DISTANCE: f32 = 3500.0;
const SMALL_RADIUS: f32 = 12.0;
/// What is no larger may lie or hang on something ([`crate::nearer`]); larger is a thing of its own.
const LYING_RADIUS: f32 = 100.0;
const SMALL_DISTANCE: f32 = 1800.0;

/// Crossfade the displayed pose and any queried bones on the same clock.
fn blend_locals(local: &mut [Affine3A], from: &[Affine3A], age: f32) -> bool {
    let k = (age / BLEND).clamp(0.0, 1.0);
    if k >= 1.0 || from.len() != local.len() { return false; }
    let k = k * k * (3.0 - 2.0 * k);
    for (l, f) in local.iter_mut().zip(from) {
        *l = blend_affine(f, l, k);
    }
    true
}

fn blend_affine(a: &Affine3A, b: &Affine3A, k: f32) -> Affine3A {
    let (sa, ra, ta) = a.to_scale_rotation_translation();
    let (sb, rb, tb) = b.to_scale_rotation_translation();
    Affine3A::from_scale_rotation_translation(sa.lerp(sb, k), ra.slerp(rb, k), ta.lerp(tb, k))
}

/// The bone named `name`, if the skeleton has it.
fn bone(sk: &SkelRt, name: &str) -> Option<usize> {
    sk.names.iter().position(|n| n == name)
}

/// The turn (in the actor's space) that brings the head's ahead toward `target` (a point
/// in the actor's space), None past [`LOOK_LIMIT`] (behind it) or without a head.
fn look_rotation(sk: &SkelRt, world: &[Affine3A], target: Vec3) -> Option<glam::Quat> {
    let head = bone(sk, "Bip01 Head")?;
    let w = world.get(head)?;
    // The head's ahead in its own space, from the bind pose (where the body faces +Y).
    let ahead_local = sk.inv_bind_world.get(head)?.transform_vector3(Vec3::Y).normalize_or_zero();
    let ahead = w.transform_vector3(ahead_local).normalize_or_zero();
    let to = (target - Vec3::from(w.translation)).normalize_or_zero();
    if ahead == Vec3::ZERO || to == Vec3::ZERO {
        return None;
    }
    let q = glam::Quat::from_rotation_arc(ahead, to);
    (q.angle_between(glam::Quat::IDENTITY) <= LOOK_LIMIT).then_some(q)
}

/// Turns the neck (two fifths) and the head (the rest) by `q`, the bones under each with
/// them.
fn turn_head(sk: &SkelRt, world: &mut [Affine3A], q: glam::Quat) {
    let under = |b: usize, root: usize| {
        let mut x = Some(b);
        for _ in 0..64 {
            match x {
                Some(y) if y == root => return true,
                Some(y) => x = sk.parents.get(y).copied().flatten(),
                None => return false,
            }
        }
        false
    };
    let parts = [("Bip01 Neck1", 0.4), ("Bip01 Head", 1.0)];
    let mut done = glam::Quat::IDENTITY;
    for (name, share) in parts {
        let Some(root) = bone(sk, name) else { continue };
        // What is left of the turn for this bone after the ones above it.
        let step = done.inverse() * glam::Quat::IDENTITY.slerp(q, share);
        done *= step;
        let pivot: Vec3 = world[root].translation.into();
        let m = Affine3A::from_translation(pivot) * Affine3A::from_quat(step) * Affine3A::from_translation(-pivot);
        for b in 0..world.len() {
            if under(b, root) {
                world[b] = m * world[b];
            }
        }
    }
}

/// Turns the head (and the bones under it) by `[pitch, roll, yaw]` in its own frame as it
/// faces now: pitch tips it up, roll tips its top to its right, yaw turns it to its right
/// (NVForever lipsync.md §3.3, §5.1).
fn nod_head(sk: &SkelRt, world: &mut [Affine3A], [pitch, roll, yaw]: [f32; 3]) {
    let Some(head) = bone(sk, "Bip01 Head") else { return };
    let (Some(w), Some(inv)) = (world.get(head).copied(), sk.inv_bind_world.get(head)) else { return };
    let ahead = w.transform_vector3(inv.transform_vector3(Vec3::Y)).normalize_or_zero();
    let up0 = w.transform_vector3(inv.transform_vector3(Vec3::Z)).normalize_or_zero();
    let right = ahead.cross(up0).normalize_or_zero();
    if right == Vec3::ZERO {
        return;
    }
    let up = right.cross(ahead);
    let frame = glam::Quat::from_mat3(&glam::Mat3::from_cols(right, ahead, up));
    let local = glam::Quat::from_rotation_z(-yaw) * glam::Quat::from_rotation_x(pitch) * glam::Quat::from_rotation_y(roll);
    let q = frame * local * frame.inverse();
    let pivot: Vec3 = w.translation.into();
    let m = Affine3A::from_translation(pivot) * Affine3A::from_quat(q) * Affine3A::from_translation(-pivot);
    for b in 0..world.len() {
        let mut x = Some(b);
        let mut under = false;
        for _ in 0..64 {
            match x {
                Some(y) if y == head => {
                    under = true;
                    break;
                }
                Some(y) => x = sk.parents.get(y).copied().flatten(),
                None => break,
            }
        }
        if under {
            world[b] = m * world[b];
        }
    }
}

/// Puts a ragdoll's bones (world matrices) into a pose in the actor's space: those bones
/// turned as their bodies are, the others kept where they hang from their parents.
///
/// Each joint of a cooked ragdoll holds its child body's bone origin (`pivot_a` 0) at a
/// point of its parent body (`pivot_b`) that is where the skeleton's bind pose puts that
/// bone (actors/ragdolls/*.txt, read against the skeletons: within 1.3 units). The bones
/// between two bodies (pelvis, neck, clavicles) are not simulated: hung from the parent
/// body with the clip's pose, they put the child up to 19 units from its joint (a raised
/// clavicle) while the physics held the child at the joint, and the skin between them
/// stretched over the gap. So those bones hang in their bind pose, and each simulated bone
/// starts exactly where its parent chain ends: the solver's gap at a joint (about 1.5
/// units) is not drawn, the limbs keep their length and the bodies' turns are kept.
fn apply_ragdoll(sk: &SkelRt, world: &mut [Affine3A], rag: &[(usize, Mat4)], world_m: &Mat4) {
    let inv = Affine3A::from_mat4(world_m.inverse());
    let mut set: Vec<Option<Affine3A>> = vec![None; world.len()];
    for (b, m) in rag { if *b < set.len() { set[*b] = Some(inv * Affine3A::from_mat4(*m)); } }
    // The bones with a simulated bone below them.
    let mut feeds = vec![false; world.len()];
    for b in (0..world.len()).rev() {
        if set[b].is_some() || feeds[b] {
            if let Some(p) = sk.parents[b].filter(|&p| p < b) { feeds[p] = true; }
        }
    }
    let bind = |b: usize| sk.bind_local.get(b).copied().unwrap_or(Affine3A::IDENTITY);
    let before = world.to_vec();
    for b in 0..world.len() {
        let parent = sk.parents[b].filter(|&p| p < b);
        if let Some(mut m) = set[b] {
            if let Some(p) = parent.filter(|&p| set[p].is_some()) {
                m.translation = world[p].transform_point3a(bind(b).translation);
            }
            world[b] = m;
        } else if let Some(p) = parent {
            let local = if set[p].is_some() && feeds[b] { bind(b) } else { before[p].inverse() * before[b] };
            set[b] = set[p];
            world[b] = world[p] * local;
        }
    }
}

/// A skeleton's bones in the actor's space (bind locals, the clip's bones replaced at `t`
/// seconds, composed down the skeleton).
fn pose(sk: &SkelRt, anim: Option<&AnimRt>, t: f32) -> Vec<Affine3A> {
    pose_over(sk, anim, t, None)
}

/// A skeleton file as the draw uses it.
fn skel_rt(f: &SkeletonFile) -> SkelRt {
    let parents: Vec<Option<usize>> = f.bones.iter().map(|b| b.parent.map(|p| p as usize)).collect();
    let bind_local: Vec<Affine3A> = f.bones.iter().map(|b| affine(&b.bind)).collect();
    let mut world: Vec<Affine3A> = Vec::with_capacity(bind_local.len());
    for (i, l) in bind_local.iter().enumerate() {
        let w = match parents[i] {
            Some(p) if p < i => world[p] * *l,
            _ => *l,
        };
        world.push(w);
    }
    let find = |n: &str| f.bones.iter().position(|b| b.name.eq_ignore_ascii_case(n));
    let weapon_bone = find("Weapon").or_else(|| find("Bip01 R Hand"));
    let mut upper = vec![false; parents.len()];
    for b in 0..parents.len() {
        upper[b] = f.bones[b].name == "Bip01 Spine" || parents[b].is_some_and(|p| p < b && upper[p]);
    }
    let orig_bind_local = bind_local.clone();
    SkelRt { parents, bind_local, orig_bind_local, inv_bind_world: world.iter().map(|w| w.inverse()).collect(), weapon_bone, names: f.bones.iter().map(|b| b.name.clone()).collect(), upper, accum: find("Bip01") }
}

/// Sets the bones clip `a` keys at `t` seconds (looping) in `local`; with `mask`, only the
/// bones it marks.
fn sample_into(local: &mut [Affine3A], a: &AnimRt, t: f32, mask: Option<&[bool]>, accum: Option<usize>) {
    let n = a.frames.len();
    let f = (t * a.fps).rem_euclid((n.max(2) - 1) as f32);
    let (f0, u) = (f.floor() as usize, f.fract());
    let f1 = (f0 + 1).min(n - 1);
    for (k, &b) in a.bones.iter().enumerate() {
        if b >= local.len() || mask.is_some_and(|m| !m.get(b).copied().unwrap_or(false)) {
            continue;
        }
        let (p0, p1) = (&a.frames[f0][k], &a.frames[f1][k]);
        let q0 = Quat::from_xyzw(p0.q[1], p0.q[2], p0.q[3], p0.q[0]);
        let q1 = Quat::from_xyzw(p1.q[1], p1.q[2], p1.q[3], p1.q[0]);
        let mut tr = Vec3::from(p0.t).lerp(Vec3::from(p1.t), u);
        if Some(b) == accum {
            // The clip's travel taken out (its first key's place kept), its rise and fall kept.
            let first = Vec3::from(a.frames[0][k].t);
            tr.x = first.x;
            tr.y = first.y;
        }
        local[b] = Affine3A::from_scale_rotation_translation(Vec3::splat(p0.s), q0.slerp(q1, u).normalize(), tr);
    }
}

/// An idle clip at `t` laid over the bones it moves with weight `w`; held at its last
/// frame past its end (a one-shot idle holds its last pose while it fades out).
fn layer_idle(local: &mut [Affine3A], a: &AnimRt, t: f32, w: f32, accum: Option<usize>) {
    let n = a.frames.len();
    if w <= 0.001 || n == 0 {
        return;
    }
    let f = (t * a.fps).clamp(0.0, (n - 1) as f32);
    let (f0, u) = (f.floor() as usize, f.fract());
    let f1 = (f0 + 1).min(n - 1);
    for (k, &b) in a.bones.iter().enumerate() {
        if b >= local.len() {
            continue;
        }
        let (p0, p1) = (&a.frames[f0][k], &a.frames[f1][k]);
        let q0 = Quat::from_xyzw(p0.q[1], p0.q[2], p0.q[3], p0.q[0]);
        let q1 = Quat::from_xyzw(p1.q[1], p1.q[2], p1.q[3], p1.q[0]);
        let mut tr = Vec3::from(p0.t).lerp(Vec3::from(p1.t), u);
        if Some(b) == accum {
            let first = Vec3::from(a.frames[0][k].t);
            tr.x = first.x;
            tr.y = first.y;
        }
        let pose = Affine3A::from_scale_rotation_translation(Vec3::splat(p0.s), q0.slerp(q1, u).normalize(), tr);
        local[b] = if w >= 0.999 { pose } else { blend_affine(&local[b], &pose, w) };
    }
}

/// [`pose`] with a second clip laid over the first's upper body (`over`: the clip and its
/// time).
fn pose_over(sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) -> Vec<Affine3A> {
    compose(sk, &pose_locals(sk, anim, t, over))
}

/// The bones of a clip at `t` (with `over` laid over the upper body) in their parents' space.
fn pose_locals(sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) -> Vec<Affine3A> {
    let mut local = Vec::with_capacity(sk.bind_local.len());
    pose_locals_into(&mut local, sk, anim, t, over);
    local
}

fn pose_locals_into(local: &mut Vec<Affine3A>, sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) {
    local.extend_from_slice(&sk.bind_local);
    if let Some(a) = anim {
        sample_into(local, a, t, None, sk.accum);
    }
    if let Some((a, t2, whole)) = over {
        sample_into(local, a, t2, (!whole).then_some(sk.upper.as_slice()), sk.accum);
    }
}

/// Bones in their parents' space composed down the skeleton into the actor's space.
fn compose(sk: &SkelRt, local: &[Affine3A]) -> Vec<Affine3A> {
    let mut world: Vec<Affine3A> = Vec::with_capacity(local.len());
    compose_into(&mut world, sk, local);
    world
}

fn compose_into(world: &mut Vec<Affine3A>, sk: &SkelRt, local: &[Affine3A]) {
    for (b, l) in local.iter().enumerate() {
        let w = match sk.parents[b] {
            Some(par) if par < b => world[par] * *l,
            _ => *l,
        };
        world.push(w);
    }
}

/// An actor this frame draws, between the steps of [`ActorSet::draw_after`].
struct Shown {
    /// Right before the camera ([`close`]).
    close: bool,
    i: usize,
    st: ActorState,
    sk: Rc<SkelRt>,
    m: Rc<ModelRt>,
    layered: Option<(Vec<Rc<ModelRt>>, [Option<usize>; 2], Vec<Option<[f32; 3]>>)>,
    clip_name: Option<String>,
    base_t: f32,
    world_m: Mat4,
    light: Lighting,
    level: usize,
    anim: Option<Rc<AnimRt>>,
    over: Option<(Rc<AnimRt>, f32, bool)>,
    idle: Option<(Rc<AnimRt>, String, f32, f32)>,
    drawn_clip: Option<String>,
    /// Its pose is kept for the frames that do not make a new one.
    keep: bool,
    drawn_models: Vec<usize>,
    /// Its pose and palettes: kept ones, else made in the second step.
    world: Option<Rc<Vec<Affine3A>>>,
    pals: Option<Rc<Vec<Vec<f32>>>>,
}

/// Where a living actor's head goes: what it looks at, its turn so far, its nod.
struct Head {
    want: Option<Vec3>,
    now: glam::Quat,
    nod: Option<[f32; 3]>,
}

/// One actor's pose and palettes to make, on any thread. Everything it writes has its room
/// already; with no ragdoll it takes no memory.
struct PoseJob<'a> {
    k: usize,
    sk: &'a SkelRt,
    /// The pose as it was, when only the palettes are to be made.
    kept: Option<&'a [Affine3A]>,
    anim: Option<&'a AnimRt>,
    base_t: f32,
    over: Option<(&'a AnimRt, f32, bool)>,
    idle: Option<(&'a AnimRt, f32, f32)>,
    /// The pose it blends from, and for how long it has.
    from: Option<(&'a [Affine3A], f32)>,
    rag: Option<&'a [(usize, Mat4)]>,
    world_m: &'a Mat4,
    head: Option<Head>,
    dt: f32,
    palettes: Vec<&'a [usize]>,
    local: Vec<Affine3A>,
    world: Vec<Affine3A>,
    pals: Vec<Vec<f32>>,
    /// The blend is over.
    faded: bool,
    /// The head's turn now, while it is turned.
    eased: Option<glam::Quat>,
}

/// What a [`PoseJob`] made.
struct PoseMade {
    k: usize,
    local: Vec<Affine3A>,
    world: Vec<Affine3A>,
    pals: Vec<Vec<f32>>,
    faded: bool,
    eased: Option<glam::Quat>,
    headed: bool,
}

impl PoseJob<'_> {
    fn run(&mut self) {
        let sk = self.sk;
        if self.kept.is_none() {
            pose_locals_into(&mut self.local, sk, self.anim, self.base_t, self.over);
            if let Some((a, t, w)) = self.idle {
                layer_idle(&mut self.local, a, t, w, sk.accum);
            }
            if let Some((from, age)) = self.from {
                self.faded = !blend_locals(&mut self.local, from, age);
            }
            compose_into(&mut self.world, sk, &self.local);
            if let Some(rag) = self.rag {
                apply_ragdoll(sk, &mut self.world, rag, self.world_m);
            } else if let Some(h) = &self.head {
                // The head turned toward what it looks at, eased.
                let want = h.want.map(|t| Affine3A::from_mat4(self.world_m.inverse()).transform_point3(t));
                let goal = want.and_then(|t| look_rotation(sk, &self.world, t)).unwrap_or(glam::Quat::IDENTITY);
                let eased = h.now.slerp(goal, 1.0 - (-self.dt * 5.0).exp());
                if eased.angle_between(glam::Quat::IDENTITY) > 0.002 {
                    turn_head(sk, &mut self.world, eased);
                    self.eased = Some(eased);
                }
                if let Some(n) = h.nod {
                    nod_head(sk, &mut self.world, n);
                }
            }
        }
        let world = self.kept.unwrap_or(&self.world);
        for (pal, palette) in self.pals.iter_mut().zip(&self.palettes) {
            bone_palette_into(pal, world, sk, palette);
        }
    }
}

/// Uploads a cooked model and the textures it names that are not up yet.
/// Models whose bytes were read and are no model, since the start, and the first of them not
/// told yet: a pack older than its index gives such, and nothing but a person not drawn, or
/// the player's stand-in, told of it (the Vita, 2026-12-27).
pub static MODELS_BROKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static BROKEN_MODEL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Models read since the last stats line.
pub static MODELS_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Where reading models went since the start, microseconds: the file read, its unpacking and
/// parsing, its textures' reads; and the KiB read.
pub static MODEL_READ_US: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// A model's file and its textures' bytes, as read from the cooked folder.
pub type ModelRead = Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>;

/// A clip's file read and parsed (any thread): None when it is missing, unreadable or
/// empty, as [`ActorSet`] keeps such a clip.
pub type ClipRead = Option<AnimFile>;

/// Clip `name` read and parsed, as every reader of the sets reads one.
fn read_clip(dir: &Path, name: &str) -> ClipRead {
    nvv_cooked::texpak::read_actor_file(dir, "anims", name).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty())
}

/// A clip read, as the sets keep it.
fn clip_rt(a: ClipRead) -> Option<Rc<AnimRt>> {
    a.map(|a| Rc::new(AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }))
}

/// One file an [`ActorSet`] is to read: a model (and its textures) or a clip.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileJob {
    dir: PathBuf,
    name: String,
    clip: bool,
}

/// A file read by [`FileJob::read`].
#[derive(Clone)]
pub enum FileRead {
    Model(ModelRead),
    Clip(ClipRead),
}

impl FileJob {
    /// Reads and unpacks the file (any thread).
    pub fn read(&self) -> FileRead {
        if self.clip {
            FileRead::Clip(read_clip(&self.dir, &self.name))
        } else {
            FileRead::Model(ActorSet::read_model(&self.dir, &self.name, None))
        }
    }
}

/// Time spent loading in place (the player's rigs at boot), microseconds: models read and
/// unpacked, models uploaded, clips read and parsed; and how many files.
pub static SYNC_LOAD_US: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn free_model_rt(r: &mut Renderer, m: ModelRt) {
    for p in m.batches {
        r.delete_part(p);
    }
    for id in m.tex_ids {
        r.textures.release(id);
    }
}

fn upload_model(r: &mut Renderer, dir: Option<&Path>, f: &ModelFile, tex: &[(String, Option<Vec<u8>>)], streamed: bool, custom: bool) -> ModelRt {
    let tex_ids: Vec<Option<usize>> = f
        .textures
        .iter()
        .map(|n| {
            let known = if streamed { r.textures.lookup_shared(n) } else { r.textures.lookup(n) };
            if let Some(k) = known {
                return k;
            }
            let from_slice = tex.iter().find(|(t, _)| t == n).and_then(|(_, b)| b.as_deref());
            let fallback = if from_slice.is_none() { dir.and_then(|d| nvv_cooked::read_texture(d, n)) } else { None };
            let bytes = from_slice.or(fallback.as_deref())?;
            let gl = &r.gl;
            if streamed {
                r.textures.load_dds_streamed(gl, n, bytes, 0)
            } else {
                r.textures.load_dds(gl, n, bytes, 0)
            }
        })
        .collect();
    let retained_tex: Vec<usize> = if streamed {
        let mut ids: Vec<usize> = tex_ids.iter().flatten().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        for &id in &ids {
            r.textures.retain(id);
        }
        ids
    } else {
        Vec::new()
    };
    let mut batches = Vec::new();
    // Opaque and tested batches first, then blended, then additive: a see-through batch
    // drawn before what is behind it in the same model hid it (Victor's face under its
    // screen's noise).
    let mut order: Vec<_> = f.batches.iter().enumerate().collect();
    order.sort_by_key(|(_, b)| match b.alpha & 0x0F {
        0 | 1 => 0,
        4 => 2,
        _ => 1,
    });
    let mut unlit = Vec::new();
    let mut skin = Vec::new();
    let mut shine = Vec::new();
    let mut falloff = Vec::new();
    let mut file_index = Vec::new();
    let mut levels = Vec::new();
    let mut file_batches: Vec<(Option<usize>, Alpha)> = Vec::new();
    for b in &f.batches {
        let alpha = match b.alpha & 0x0F {
            1 => Alpha::Test(b.alpha_ref),
            2 | 3 => Alpha::Blend,
            4 => Alpha::Add,
            5 => Alpha::Multiply,
            _ => Alpha::Opaque,
        };
        file_batches.push((tex_ids.get(b.texture as usize).copied().flatten(), alpha));
    }
    for (fi, b) in order {
        // A dismemberment cap is drawn only where its part is gone (`cut_begin`).
        if b.alpha & fmt::ALPHA_CAP != 0 {
            continue;
        }
        let alpha = match b.alpha & 0x0F {
            1 => Alpha::Test(b.alpha_ref),
            2 | 3 => Alpha::Blend,
            4 => Alpha::Add,
            5 => Alpha::Multiply,
            _ => Alpha::Opaque,
        };
        let tex = tex_ids.get(b.texture as usize).copied().flatten();
        // The levels' indices behind the whole batch's own; one that is empty repeats the last.
        let mut spans = [(0, b.indices.len() as i32); 4];
        let mut all = std::borrow::Cow::Borrowed(&b.indices);
        for (l, less) in f.levels.get(fi).into_iter().flatten().enumerate() {
            spans[l + 1] = if less.is_empty() { spans[l] } else { (all.len() as u32, less.len() as i32) };
            if !less.is_empty() {
                all.to_mut().extend_from_slice(less);
            }
        }
        if let Ok(mut p) = r.upload_actor(&b.vertices, &all, tex, alpha) {
            p.index_count = b.indices.len() as i32;
            batches.push(p);
            levels.push(spans);
            unlit.push(b.alpha & 0x10 != 0);
            skin.push(if b.alpha & 0x20 != 0 { 1 } else if b.alpha & 0x40 != 0 { 2 } else { 0 });
            shine.push(shine_of(dir, f.textures.get(b.texture as usize).map(String::as_str)));
            falloff.push(if alpha.blended() { b.alpha_ref } else { 0 });
            file_index.push(fi);
        }
    }
    let (lo, hi) = (Vec3::from(f.min), Vec3::from(f.max));
    let size = hi - lo;
    let body_size = body_size(size);
    ModelRt { palette: f.palette.iter().map(|&p| p as usize).collect(), batches, tex_ids: retained_tex, custom, file_index, levels, unlit, skin, shine, falloff, looks: Vec::new(), center: (lo + hi) * 0.5, radius: size.length() * 0.5, body_size, half: size * 0.5, additive: f.batches.iter().any(|b| b.alpha & 0x0F == 3), file_batches }
}

/// How solid what is drawn within `reach` is at distance `d`: whole, then see-through over the
/// last tenth of the way [the original's BSFadeNode fades objects by their distance; the
/// tenth is design].
fn nearness(d: f32, reach: f32) -> f32 {
    ((reach - d) / (reach * 0.1)).clamp(0.0, 1.0)
}

/// How far off a person or a thing may look for its distance, in pixels.
pub const LOD_PIXELS: f32 = 1.5;
/// Half the Vita's screen height, pixels.
const SCREEN_HALF: f32 = 272.0;
/// From this level on a face that moves is drawn by the model's own: its lips are a pixel.
const STILL_FACE: usize = 2;

/// The level of detail of a model around `center`, `radius` large and drawn `scale` times its
/// size; `kept`: what number `i` was last drawn at (`cooked::steady`).
#[allow(clippy::too_many_arguments)]
fn level(kept: &mut HashMap<usize, u8>, i: usize, off: f32, viewproj: &Mat4, camera: Vec3, center: Vec3, radius: f32, scale: f32) -> usize {
    // Pixels a unit takes up at distance 1: the projection's vertical scale (a scope's is larger).
    let up = Vec3::new(viewproj.x_axis.y, viewproj.y_axis.y, viewproj.z_axis.y).length() * SCREEN_HALF;
    let was = kept.entry(i).or_insert(crate::cooked::NO_LEVEL);
    let l = crate::cooked::steady(*was, center.distance(camera) - radius, |away| level_at(off, away, up * scale));
    *was = l as u8;
    l
}

fn level_at(off: f32, away: f32, up: f32) -> usize {
    (1..4).rev().find(|&l| away * off >= fmt::ACTOR_LOD_ERRORS[l] * up).unwrap_or(0)
}

/// Turns on the skinning attributes before the first skinned model of a pass.
unsafe fn begin(r: &Renderer) {
    use glow::HasContext;
    r.gl.enable_vertex_attrib_array(ATTR_BONES);
    r.gl.enable_vertex_attrib_array(ATTR_WEIGHTS);
    r.gl.depth_mask(true);
}

unsafe fn finish(r: &mut Renderer) {
    use glow::HasContext;
    r.gl.disable_vertex_attrib_array(ATTR_BONES);
    r.gl.disable_vertex_attrib_array(ATTR_WEIGHTS);
    r.gl.disable(glow::BLEND);
    r.release_program();
}

/// Draws one model with its palette (3 rows of 4 floats per slot); returns its triangles.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
unsafe fn draw_model(r: &mut Renderer, programs: &[(glow::Program, Uniforms); PROGRAMS], m: &ModelRt, pal: &[f32], viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, tex_override: Option<glow::Texture>, level: usize) -> u64 {
    draw_model_skin(r, programs, m, pal, viewproj, world_m, camera, light, tex_override, &SkinLook::default(), None, [None; 2], None, level)
}

/// The solid parts of a model into a shadow map (glass, glows and the like cast none).
unsafe fn shadow_model(r: &mut Renderer, sh: &crate::shadows::Shadows, m: &ModelRt, cuts: Option<&CutSet>, level: usize) {
    use glow::HasContext;
    if m.additive {
        return;
    }
    for (k, part) in m.batches.iter().enumerate() {
        if part.alpha.blended() || cuts.is_some_and(|c| m.file_index.get(k).is_some_and(|f| c.hide.contains(f))) {
            continue;
        }
        sh.hole(r, if let Alpha::Test(t) = part.alpha { t as f32 / 255.0 } else { 0.0 });
        let tex = part.texture.map_or(r.textures.white(), |i| r.textures.get(i));
        r.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        crate::bind_part(&r.gl, part);
        let (first, count) = m.levels[k][level];
        r.gl.draw_elements(glow::TRIANGLES, count, part.index_type, first as i32 * 2);
        r.stats.draws += 1;
        r.stats.triangles += count as u64 / 3;
    }
}

/// The two halves the world and the closest people are drawn in ([`ActorSet::draw_after`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Half {
    /// What hides all that is behind it.
    Solid,
    /// Cut-outs, the see-through, the sky.
    Rest,
}

/// Actor `i`'s own head batches when they are of `model`, the one it is drawn from. They go by
/// the numbers of that model's batches and of its bones: of a person who has since put on other
/// clothes they would hang from the wrong bones (Boone's face beside his body as he came up in
/// layers and then as cooked; the Vita, 2026-12-27).
fn face_of<'a>(faces: &'a HashMap<usize, (String, Vec<(usize, GpuPart)>)>, i: usize, model: &str) -> Option<&'a [(usize, GpuPart)]> {
    faces.get(&i).filter(|(of, _)| of == model).map(|(_, own)| own.as_slice())
}

/// Whether a body of this radius at this distance covers so much of the picture that its solid
/// parts are drawn before the world's cut-outs: a person within about 4 metres.
fn close(distance: f32, radius: f32) -> bool {
    distance < 4.0 * radius
}

#[derive(Default)]
struct SkinLook<'a> {
    /// Only this half of its batches; all of them without.
    half: Option<Half>,
    foliage: bool,
    tint: Option<[f32; 3]>,
    glow: Option<([f32; 4], [f32; 4])>,
    /// How see-through (1 - the script's actor alpha): 0 draws it as it is.
    fade: f32,
    /// The looks its sequences give its batches (`look_states`); empty: at rest.
    states: Vec<Option<State>>,
    /// The faces of a Securitron's screen and the one drawn instead of them.
    screen: Option<(&'a [usize], usize)>,
}

/// [`draw_model`] with the wearer's skins (body, hands: texture ids) on a worn model's skin
/// batches.
#[allow(clippy::too_many_arguments)]
/// A model's bone palette for a pose: three rows of each of its bones' skinning matrix (the
/// pose's world transform times the bone's inverse bind), in the model's palette order.
fn weapon_palette(palette: &mut [f32], motion: &AnimRt, time: f32) {
    let mut local = [Affine3A::IDENTITY; 32];
    let end = (motion.frames.len() - 1) as f32 / motion.fps;
    sample_into(&mut local, motion, time.clamp(0., (end - 0.0001).max(0.)), None, None);
    for (dst, bone) in palette.chunks_exact_mut(12).zip(local.iter()) {
        let m = Mat4::from(*bone);
        for row in 0..3 {
            dst[row * 4..row * 4 + 4].copy_from_slice(&m.row(row).to_array());
        }
    }
}

fn bone_palette(world: &[Affine3A], sk: &SkelRt, m: &ModelRt) -> Vec<f32> {
    let mut pal = Vec::with_capacity(m.palette.len() * 12);
    bone_palette_into(&mut pal, world, sk, &m.palette);
    pal
}

fn bone_palette_into(pal: &mut Vec<f32>, world: &[Affine3A], sk: &SkelRt, palette: &[usize]) {
    for &b in palette {
        let k = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
        let mm = Mat4::from(k);
        for row in 0..3 {
            let r4 = mm.row(row);
            pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
        }
    }
}

unsafe fn draw_model_skin(r: &mut Renderer, programs: &[(glow::Program, Uniforms); PROGRAMS], m: &ModelRt, pal: &[f32], viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, tex_override: Option<glow::Texture>, look: &SkinLook, face: Option<&[(usize, GpuPart)]>, skins: [Option<usize>; 2], cut_set: Option<&CutSet>, level: usize) -> u64 {
    use glow::HasContext;
    let mut tris = 0;
    let gl = &r.gl;
    // The batches to draw: the model's (with an actor's own copies where it has them, and
    // some left out), then the caps of what is gone.
    let face = face.filter(|_| level < STILL_FACE);
    let mut items: Vec<(&GpuPart, bool, u8, (u32, i32), [f32; 3], u8, Option<State>)> = Vec::with_capacity(m.batches.len() + 2);
    for (k, part) in m.batches.iter().enumerate() {
        let fbi = m.file_index.get(k).copied();
        if cut_set.is_some_and(|c| fbi.is_some_and(|f| c.hide.contains(&f))) {
            continue;
        }
        let state = look.states.get(k).copied().flatten().or_else(|| m.looks.get(k)?.as_ref().map(|l| State::rest(l.1)));
        if state.is_some_and(|s| s.alpha < 0.004) {
            continue;
        }
        let solid = part.alpha == Alpha::Opaque && state.is_none() && look.fade <= 0.0;
        if look.half.is_some_and(|h| (h == Half::Solid) != solid) {
            continue;
        }
        // A speaking face's own copy of this batch, when it has one.
        let shared = part;
        let part = face.and_then(|f| f.iter().find(|(fb, _)| Some(fb) == m.file_index.get(k))).map_or(part, |(_, p)| p);
        let part = cut_set.and_then(|c| c.parts.iter().find(|(fb, _)| Some(*fb) == fbi)).map_or(part, |(_, p)| p);
        // A copy of its own has the whole batch only.
        let span = if std::ptr::eq(part, shared) { m.levels[k][level] } else { (0, part.index_count) };
        items.push((part, m.unlit.get(k).copied().unwrap_or(false), m.skin.get(k).copied().unwrap_or(0), span, m.shine.get(k).copied().unwrap_or([0.0, 0.0, 18.0]), m.falloff.get(k).copied().unwrap_or(0), state));
    }
    if let Some(c) = cut_set.filter(|_| look.half != Some(Half::Solid)) {
        for (fb, p) in &c.parts {
            if !m.file_index.contains(fb) {
                items.push((p, false, 0, (0, p.index_count), [0.0, 0.0, 18.0], 0, None));
            }
        }
    }
    // The solid parts first, then the cut-out ones, then the see-through in their own order: each
    // change of program has vitaGL copy all the bones again.
    items.sort_by_key(|i| match i.0.alpha {
        Alpha::Opaque | Alpha::Test(_) if i.6.is_some() => 2,
        Alpha::Opaque => 0,
        Alpha::Test(_) => 1,
        _ => 3,
    });
    // What is the same for every batch is given to each program once (a vitaGL draw copies all
    // the uniforms of a stage anew when one of them was set: the bones alone are 3 KiB).
    let mut known = r.actor_given.take().unwrap_or_default();
    let gl = &r.gl;
    let frame = (*viewproj, camera, light.numbers());
    if known.frame != Some(frame) {
        *known = Given { frame: Some(frame), ..Default::default() };
    }
    // The model's place and bones, given to these programs already.
    let mut placed = [false; PROGRAMS];
    let mut current = None;
    // Set only when it changes, per program (each keeps its own uniforms), and the blend
    // and depth state likewise: as the user's Rust port's draw loop keeps the last mode, cut,
    // texture and matrices (native/nvv_render.c `nvv_render_frame`, `bound_cut`,
    // `nvv_texture_cache_bind`). The opacity is a vertex uniform: set per batch, it had vitaGL
    // copy the 3 KiB of bones again for every batch. The same state at every draw.
    let opacity = (1.0 - look.fade).clamp(0.0, 1.0);
    let (mask, c) = look.glow.unwrap_or_default();
    let tint = look.tint.map_or([0.0; 4], |c| [c[0], c[1], c[2], 1.0]);
    let body = [mask[0], mask[1], mask[2], mask[3], c[0], c[1], c[2], c[3], tint[0], tint[1], tint[2], tint[3], opacity];
    let mut given_blend: Option<(bool, (u32, u32), bool)> = None;
    let mut given_tex: Option<glow::Texture> = None;
    for (part, unlit, skin_kind, (first, count), shine, mark, state) in items {
        // Blended branch cards otherwise write depth even in transparent texels.
        let branches = look.foliage && part.alpha == Alpha::Blend;
        let cut = branches || matches!(part.alpha, Alpha::Test(_));
        let fall = nvv_cooked::falloff::of(mark).filter(|_| !cut);
        // A muzzle flash is light added, a third of the screen several times over: without the
        // shine's sums, which are nothing for it, the picture is the same.
        let p = if state.is_some() { 3 } else if fall.is_some() { 2 } else if m.additive && !cut { 4 } else { cut as usize };
        let p = p + KINDS * if look.glow.is_some() { 2 } else { usize::from(light.point[3] >= 1.0) };
        let (program, u) = &programs[p];
        let given = &mut known.programs[p];
        if current != Some(p) {
            gl.use_program(Some(*program));
            current = Some(p);
        }
        if let Some(s) = state {
            gl.uniform_4_f32(u.look.as_ref(), s.colour[0], s.colour[1], s.colour[2], s.alpha);
            gl.uniform_4_f32(u.look_uv.as_ref(), s.shift[0], s.shift[1], s.scale[0], s.scale[1]);
            let [a, b, c, d] = fall.map_or([0.0, 0.0, 1.0, 0.0], |[first, last, from, to]| [first, 1.0 / (last - first), from, to - from]);
            gl.uniform_4_f32(u.fall.as_ref(), a, b, c, d);
        } else if let Some([first, last, from, to]) = fall.filter(|_| given.fall != mark) {
            gl.uniform_4_f32(u.fall.as_ref(), first, 1.0 / (last - first), from, to - from);
            given.fall = mark;
        }
        // How it is put on the picture: the whole model added (a muzzle flash) or this batch's own.
        let onto = if m.additive { Alpha::Add } else if part.alpha.blended() { part.alpha } else { Alpha::Opaque };
        let adds = matches!(onto, Alpha::Add | Alpha::Multiply);
        if given.put != Some((unlit, onto)) {
            given.put = Some((unlit, onto));
            // An unlit batch shows its texture as it is: no sun, full ambient.
            let sun = if unlit { Vec3::ZERO } else { light.sun_col };
            gl.uniform_3_f32(u.sun_col.as_ref(), sun.x, sun.y, sun.z);
            let (fog, grade) = crate::blended_look(onto, light.fog_col, &light.grade);
            let fog = crate::fog_through(&grade, fog);
            gl.uniform_3_f32(u.fog_col.as_ref(), fog.x, fog.y, fog.z);
            crate::set_grade(gl, &u.grade, &grade);
        }
        if !given.frame {
            given.frame = true;
            gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &crate::about_origin(viewproj, camera).to_cols_array());
            gl.uniform_3_f32(u.origin.as_ref(), camera.x, camera.y, camera.z);
            gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
            gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
            gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
            gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
            crate::set_haze(gl, &u.haze, light);
            gl.uniform_1_i32(u.tex.as_ref(), 0);
        }
        let ambient = if unlit { Vec3::ONE } else { light.ambient };
        if given.ambient != Some(ambient) {
            given.ambient = Some(ambient);
            gl.uniform_3_f32(u.ambient.as_ref(), ambient.x, ambient.y, ambient.z);
        }
        // What has no light on it has no shine either (below): the frame's own light will do.
        if given.sky != Some((light.ambient, light.sun_col)) {
            given.sky = Some((light.ambient, light.sun_col));
            let (high, mirror) = (light.sun_col, light.ambient + light.sun_col * 0.35);
            gl.uniform_3_f32(u.high.as_ref(), high.x, high.y, high.z);
            gl.uniform_3_f32(u.mirror.as_ref(), mirror.x, mirror.y, mirror.z);
        }
        if given.point != Some((light.point, light.point_col)) {
            given.point = Some((light.point, light.point_col));
            crate::set_point(gl, &u.point, &u.point_col, light);
        }
        if !placed[p] {
            placed[p] = true;
            gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &crate::model_about(&world_m, camera).to_cols_array());
            gl.uniform_4_f32_slice(u.pal.as_ref(), pal);
        }
        if given.body != body {
            given.body = body;
            gl.uniform_4_f32(u.hl.as_ref(), mask[0], mask[1], mask[2], mask[3]);
            gl.uniform_4_f32(u.hlcol.as_ref(), c[0], c[1], c[2], c[3]);
            gl.uniform_1_f32(u.opacity.as_ref(), opacity);
            gl.uniform_4_f32(u.skin_tint.as_ref(), tint[0], tint[1], tint[2], tint[3]);
        }
        let alpha_ref = match part.alpha {
            Alpha::Test(t) => t as f32 / 255.0,
            _ if branches => 0.12,
            _ => -1.0,
        };
        // No shine on what has no light on it or is added light.
        // The wearer's skin on a worn model: the skin's own faint sheen.
        let shine = if unlit || adds { [0.0, 0.0, 18.0] } else if skin_kind != 0 { [0.12, 0.0, 14.0] } else { shine };
        if given.shine != shine {
            gl.uniform_2_f32(u.shine.as_ref(), shine[0], shine[1]);
            gl.uniform_1_f32(u.gloss.as_ref(), shine[2]);
            given.shine = shine;
        }
        // A cut-out's edge where it was, the alpha being lowered with the rest.
        let edge = if alpha_ref > 0.0 { alpha_ref * opacity } else { alpha_ref };
        if given.edge != edge {
            gl.uniform_1_f32(u.alpha_ref.as_ref(), edge);
            given.edge = edge;
        }
        // (blend on, its destination factor, depth written)
        let blend = if (opacity < 1.0 || state.is_some_and(|s| s.alpha < 0.996)) && !part.alpha.blended() {
            // See-through by script: blended over what is behind, leaving the depth as it
            // was (its own far side shows through, as a hologram's does).
            (true, crate::blend_factors(Alpha::Blend), false)
        } else if part.alpha.blended() {
            // Additive: the whole model (a muzzle flash, code 3) or this batch (code 4: a
            // Securitron's screen noise and glass).
            (true, crate::blend_factors(onto), !adds)
        } else {
            (false, (0, 0), true)
        };
        if given_blend != Some(blend) {
            if blend.0 {
                gl.enable(glow::BLEND);
                gl.blend_func(blend.1 .0, blend.1 .1);
            } else {
                gl.disable(glow::BLEND);
            }
            gl.depth_mask(blend.2);
            given_blend = Some(blend);
        }
        let own = match skin_kind {
            1 => skins[0],
            2 => skins[1].or(skins[0]),
            _ => None,
        };
        let tex = tex_override.unwrap_or_else(|| own.or(part.texture).map(|t| look.screen.filter(|(from, _)| from.contains(&t)).map_or(t, |s| s.1)).map_or(r.textures.white(), |i| r.textures.get(i)));
        if given_tex != Some(tex) {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            given_tex = Some(tex);
        }
        crate::bind_part(gl, part);
        gl.draw_elements(glow::TRIANGLES, count, part.index_type, first as i32 * 2);
        r.stats.draws += 1;
        r.stats.triangles += count as u64 / 3;
        tris += count as u64 / 3;
    }
    r.actor_given = Some(known);
    tris
}

/// A model held in front of the camera (the player's weapon): one bone at identity, drawn
/// last over a cleared depth buffer with its own projection, so it never sinks into walls.
pub struct ViewModel {
    model: ModelRt,
    programs: [(glow::Program, Uniforms); PROGRAMS],
    pub triangles: u64,
}

/// Identity palette for one slot.
const ONE_BONE: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

impl ViewModel {
    /// Reads `actors/models/<name>` under the cooked folder `dir` and uploads it.
    pub fn load(r: &mut Renderer, dir: &Path, name: &str) -> Result<ViewModel, String> {
        let (f, tex) = ActorSet::read_model(dir, name, None).ok_or_else(|| format!("cannot read model {name}"))?;
        let programs = shared_programs(r)?;
        let model = upload_model(r, Some(dir), &f, &tex, false, false);
        let triangles = model.batches.iter().map(|b| b.triangles() as u64).sum();
        Ok(ViewModel { model, programs, triangles })
    }

    /// Replaces the held weapon model while reusing the compiled shader programs and freeing
    /// the previous model's vertex/index buffers.
    pub fn set_model(&mut self, r: &mut Renderer, dir: &Path, name: &str) -> Result<(), String> {
        let (f, tex) = ActorSet::read_model(dir, name, None).ok_or_else(|| format!("cannot read model {name}"))?;
        let next = upload_model(r, Some(dir), &f, &tex, false, false);
        let triangles = next.batches.iter().map(|b| b.triangles() as u64).sum();
        let old = std::mem::replace(&mut self.model, next);
        free_model_rt(r, old);
        self.triangles = triangles;
        Ok(())
    }

    /// Frees the model's GPU buffers (shader programs are shared on [`Renderer`]).
    pub fn free(self, r: &mut Renderer) {
        free_model_rt(r, self.model);
    }

    /// Draws the model at `world_m` (model to world), seen from `camera` with `viewproj`.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting) {
        unsafe {
            use glow::HasContext;
            r.gl.depth_mask(true);
            r.gl.clear(glow::DEPTH_BUFFER_BIT);
            begin(r);
            draw_model(r, &self.programs, &self.model, &ONE_BONE, viewproj, world_m, camera, light, None, 0);
            finish(r);
        }
    }
}

/// A model drawn on its own by its own nodes and their sequences' clips, with a camera of
/// its own: the lockpicking screen's lock and bobby pin (`actors/lockpick.txt`, nvv-actors
/// --lockpick) [NVForever lockpicking.md §2.1].
pub struct PosedView {
    sk: SkelRt,
    model: ModelRt,
    programs: [(glow::Program, Uniforms); PROGRAMS],
    /// Its sequences' clips by name, and each one's length (seconds).
    clips: Vec<(String, AnimRt, f32)>,
}

impl PosedView {
    /// Reads the skeleton, the model and the clips (`(sequence, clip file, length)`) under
    /// the cooked folder `dir` and uploads the model.
    pub fn load(r: &mut Renderer, dir: &Path, skeleton: &str, model: &str, clips: &[(String, String, f32)]) -> Result<PosedView, String> {
        let sk = nvv_cooked::texpak::read_actor_file(dir, "skeletons", skeleton).and_then(|b| SkeletonFile::from_bytes(&b).ok()).ok_or_else(|| format!("cannot read skeleton {skeleton}"))?;
        let (f, tex) = ActorSet::read_model(dir, model, None).ok_or_else(|| format!("cannot read model {model}"))?;
        let programs = shared_programs(r)?;
        let model = upload_model(r, Some(dir), &f, &tex, false, false);
        let clips = clips
            .iter()
            .filter_map(|(name, file, len)| {
                let a = nvv_cooked::texpak::read_actor_file(dir, "anims", file).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty())?;
                Some((name.clone(), AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }, *len))
            })
            .collect();
        Ok(PosedView { sk: skel_rt(&sk), model, programs, clips })
    }

    /// Its node called `name` (either case).
    pub fn bone(&self, name: &str) -> Option<usize> {
        self.sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// A sequence's length, seconds (0 without it).
    pub fn length(&self, clip: &str) -> f32 {
        self.clips.iter().find(|c| c.0.eq_ignore_ascii_case(clip)).map_or(0.0, |c| c.2)
    }

    /// Every node in the model's space (the root's own transform left out: the model is
    /// placed by the caller), posed by the sequence `clip` at `t` seconds (played once,
    /// held at its end; none or unknown: the stored pose); then each of `moves` (a node,
    /// a matrix in the model's space) put on that node and every node under it.
    pub fn pose(&self, clip: Option<&str>, t: f32, moves: &[(usize, Mat4)]) -> Vec<Mat4> {
        let mut local = self.sk.bind_local.clone();
        for (b, l) in local.iter_mut().enumerate() {
            if self.sk.parents[b].is_none() {
                *l = Affine3A::IDENTITY;
            }
        }
        if let Some(a) = clip.and_then(|c| self.clips.iter().find(|x| x.0.eq_ignore_ascii_case(c))) {
            layer_idle(&mut local, &a.1, t.max(0.0), 1.0, None);
        }
        let mut world: Vec<Mat4> = Vec::with_capacity(local.len());
        for (b, l) in local.iter().enumerate() {
            let parent = self.sk.parents[b].filter(|&p| p < b).map(|p| world[p]);
            let mut w = parent.unwrap_or(Mat4::IDENTITY) * Mat4::from(*l);
            // A moved node's: put on its world once, those under it get it from it.
            if let Some((_, m)) = moves.iter().find(|(n, _)| *n == b) {
                w = *m * w;
            }
            world.push(w);
        }
        world
    }

    /// Draws the model posed as `bones` (from [`PosedView::pose`]) at `world_m`, seen from
    /// `camera` with `viewproj`; `clear_depth`: the depth buffer cleared first (the first
    /// model drawn over the frame).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, bones: &[Mat4], clear_depth: bool) {
        let mut pal = Vec::with_capacity(self.model.palette.len() * 12);
        for &b in &self.model.palette {
            let k = bones.get(b).copied().unwrap_or(Mat4::IDENTITY) * Mat4::from(self.sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY));
            for row in 0..3 {
                let r4 = k.row(row);
                pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
            }
        }
        unsafe {
            use glow::HasContext;
            r.gl.enable(glow::DEPTH_TEST);
            r.gl.depth_mask(true);
            if clear_depth {
                r.gl.clear(glow::DEPTH_BUFFER_BIT);
            }
            begin(r);
            draw_model(r, &self.programs, &self.model, &pal, viewproj, world_m, camera, light, None, 0);
            finish(r);
        }
    }

    /// Frees the model's GPU buffers.
    pub fn free(self, r: &mut Renderer) {
        free_model_rt(r, self.model);
    }
}

/// World matrix of an actor where the game has it: its placement's x and y rotation, its
/// current z rotation and position, tipped over sideways as it falls dead.
fn state_matrix(p: &Placed, st: &ActorState) -> Mat4 {
    let m = placement_at(st.pos.to_array(), [p.rot[0], p.rot[1], st.rot_z], p.scale);
    if st.fall > 0.0 {
        let a = st.fall * std::f32::consts::FRAC_PI_2;
        Mat4::from_translation(st.pos) * Mat4::from_rotation_z(-st.rot_z) * Mat4::from_rotation_y(a) * Mat4::from_rotation_z(st.rot_z) * Mat4::from_translation(-st.pos) * m
    } else {
        m
    }
}

/// World matrix of a placed actor: translation, rotation `Rx(−x)·Ry(−y)·Rz(−z)`, uniform scale
/// (as `crate::placement_matrix`).
fn placement(p: &Placed) -> Mat4 {
    placement_at(p.pos, p.rot, p.scale)
}

fn placement_at(pos: [f32; 3], rot: [f32; 3], scale: f32) -> Mat4 {
    let (sx, cx) = (-rot[0]).sin_cos();
    let (sy, cy) = (-rot[1]).sin_cos();
    let (sz, cz) = (-rot[2]).sin_cos();
    let rx = glam::Mat3::from_cols(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, cx, sx), Vec3::new(0.0, -sx, cx));
    let ry = glam::Mat3::from_cols(Vec3::new(cy, 0.0, -sy), Vec3::new(0.0, 1.0, 0.0), Vec3::new(sy, 0.0, cy));
    let rz = glam::Mat3::from_cols(Vec3::new(cz, sz, 0.0), Vec3::new(-sz, cz, 0.0), Vec3::new(0.0, 0.0, 1.0));
    let r = rx * ry * rz * scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(pos).extend(1.0))
}

/// Compiles the pair of actor skinning shaders once per [`Renderer`] and reuses it across
/// `ActorSet`, `FirstPersonRig`, `PlayerBody`, `PipBoyRig`, and `ViewModel`.
/// A model's movement body (radius, height) from its bounds' size. The narrower horizontal
/// dimension avoids counting arms or tails as body width.
/// The shortest way out along the floor for an upright round body from the box about `c` with these
/// half axes, one of them upright or nearly (`ActorSet::out_of_box`).
fn out_of_box(c: Vec3, half: [Vec3; 3], feet: Vec3, radius: f32, tall: f32) -> Option<glam::Vec2> {
    let up = half.iter().map(|a| a.z.abs()).sum::<f32>();
    if feet.z >= c.z + up || feet.z + tall <= c.z - up {
        return None;
    }
    // The two axes that lie flattest make its outline on the floor.
    let mut flat = half.map(|a| a.truncate());
    flat.sort_by(|a, b| b.length_squared().total_cmp(&a.length_squared()));
    let off = (feet - c).truncate();
    [flat[0], flat[1]]
        .into_iter()
        .map(|a| {
            let (n, h) = (a.normalize_or_zero(), a.length() + radius);
            let along = off.dot(n);
            n * (h - along.abs()) * if along < 0.0 { -1.0 } else { 1.0 }
        })
        .zip([flat[0], flat[1]].map(|a| (off.dot(a.normalize_or_zero())).abs() < a.length() + radius))
        .try_fold(None::<glam::Vec2>, |best, (way, inside)| inside.then(|| Some(best.filter(|b| b.length_squared() <= way.length_squared()).unwrap_or(way))))
        .flatten()
}

fn body_size(size: Vec3) -> (f32, f32) {
    ((size.z * 0.17).max(size.x.min(size.y) * 0.375), size.z)
}

/// `actors/looks.txt`, read once.
static LOOKS: std::sync::OnceLock<nvv_cooked::looks::Looks> = std::sync::OnceLock::new();

/// What sequences change of the look of shapes, of the prepared folder `dir`.
pub fn looks(dir: &Path) -> &'static nvv_cooked::looks::Looks {
    LOOKS.get_or_init(|| nvv_cooked::looks::Looks::load(dir))
}

/// The look each of `m`'s batches has while `playing` play (clip, seconds into it, held at its
/// end), the first that drives a shape deciding it.
fn look_states(m: &ModelRt, playing: &[(&str, f32, bool)]) -> Vec<Option<State>> {
    let Some(all) = LOOKS.get().filter(|_| !m.looks.is_empty()) else { return Vec::new() };
    let of = |shape: &str, rest: [f32; 4]| playing.iter().find_map(|(c, t, hold)| all.clips.get(*c)?.state(shape, *t, *hold, State::rest(rest)));
    m.looks.iter().map(|l| l.as_ref().and_then(|(shape, rest)| of(shape, *rest))).collect()
}

pub(crate) fn shared_programs(r: &mut Renderer) -> Result<[(glow::Program, Uniforms); PROGRAMS], String> {
    if let Some(cached) = r.actor_programs {
        return Ok(cached);
    }
    const DO: [&str; KINDS] = ["#define SHINE\n", "#define SHINE\n#define CUTOUT\n", "#define SHINE\n#define FALL\n", "#define SHINE\n#define CUTOUT\n#define FALL\n#define LOOK\n", ""];
    const LIT: [&str; 3] = ["", "#define LAMP\n", "#define LAMP\n#define MARKED\n"];
    let mut all = Vec::with_capacity(PROGRAMS);
    for (lit, kind) in LIT.iter().flat_map(|l| DO.iter().map(move |d| (l, d))) {
        all.push(unsafe { build(r, &format!("{lit}{kind}"))? });
    }
    let programs: [(glow::Program, Uniforms); PROGRAMS] = std::array::from_fn(|k| all[k]);
    r.actor_programs = Some(programs);
    Ok(programs)
}

unsafe fn build(r: &Renderer, defines: &str) -> Result<(glow::Program, Uniforms), String> {
    use glow::HasContext;
    let gl = &r.gl;
    let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
    let program = gl.create_program()?;
    if let Err(e) = crate::compile(gl, program, prelude, r.vita, defines, VS, crate::PEOPLE_FS) {
        gl.delete_program(program);
        return Err(format!("actor {e}"));
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    Ok((
        program,
        Uniforms {
            viewproj: loc("u_viewproj"),
            model: loc("u_model"),
            origin: loc("u_origin"),
            camera: loc("u_camera"),
            sun_dir: loc("u_sun_dir"),
            fog_near: loc("u_fog_near"),
            fog_far: loc("u_fog_far"),
            haze: loc("u_haze"),
            pal: loc("u_pal[0]").or_else(|| loc("u_pal")),
            hl: loc("u_hl"),
            hlcol: loc("u_hlcol"),
            skin_tint: loc("u_skin_tint"),
            opacity: loc("u_opacity"),
            tex: loc("u_tex"),
            alpha_ref: loc("u_alpha_ref"),
            ambient: loc("u_ambient"),
            sun_col: loc("u_sun_col"),
            fog_col: loc("u_fog_col"),
            grade: crate::GRADE.map(|n| gl.get_uniform_location(program, n)),
            point: loc("u_point"),
            point_col: loc("u_point_col"),
            shine: loc("u_shine"),
            gloss: loc("u_gloss"),
            high: loc("u_high"),
            mirror: loc("u_mirror"),
            fall: loc("u_fall"),
            look: loc("u_look"),
            look_uv: loc("u_look_uv"),
        },
    ))
}

/// Each cooked texture's shine (specular, environment) from `actors/shine.txt`, read once.
static SHINE: std::sync::OnceLock<HashMap<String, (f32, f32)>> = std::sync::OnceLock::new();

/// The shine uniform of a batch whose texture is `name`: (specular, environment, glossiness)
/// [design: the original's specular strength is its normal map's alpha texel by texel, its
/// mean over the texture here; the glossiness its material's, one value here; the
/// environment map a mirror of the ambient and sun light].
fn shine_of(dir: Option<&Path>, name: Option<&str>) -> [f32; 3] {
    let table = SHINE.get_or_init(|| {
        dir.and_then(|d| nvv_cooked::files::read_to_string(d.join(fmt::ACTOR_DIR).join("shine.txt")).ok())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                let (n, s, e) = (w.next()?, w.next()?.parse::<f32>().ok()?, w.next()?.parse::<f32>().ok()?);
                Some((n.to_string(), (s.clamp(0.0, 1.0), e.clamp(0.0, 1.0))))
            })
            .collect()
    });
    match name.and_then(|n| table.get(n.trim_end_matches(".dds"))) {
        // The mean of a mask that is bright only where it shines: twice it, at most 0.6.
        Some(&(s, e)) => [(s * 2.0).min(0.6), (e * 1.5).min(0.5), if e > 0.05 { 40.0 } else { 18.0 }],
        None => [0.0, 0.0, 18.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_of_a_wide_screen_stands_in_the_way() {
        // 400 wide, 40 deep, 300 high, turned by a quarter of a half turn.
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let half = [Vec3::new(q, q, 0.0) * 200.0, Vec3::new(-q, q, 0.0) * 20.0, Vec3::Z * 150.0];
        let c = Vec3::new(1000.0, 0.0, 150.0);
        // Before its far end, 10 units into it: straight out of its front, no more than needed.
        let feet = Vec3::new(1000.0, 0.0, 0.0) + Vec3::new(q, q, 0.0) * 180.0 + Vec3::new(-q, q, 0.0) * 28.0;
        let way = out_of_box(c, half, feet, 18.0, 100.0).expect("in it");
        assert!((way - glam::Vec2::new(-q, q) * 10.0).length() < 0.01, "{way}");
        assert_eq!(out_of_box(c, half, feet + (way * 1.001).extend(0.0), 18.0, 100.0), None);
        // Under it, over it, past its end.
        for off in [Vec3::Z * -101.0, Vec3::Z * 301.0, Vec3::new(q, q, 0.0) * 45.0] {
            assert_eq!(out_of_box(c, half, feet + off, 18.0, 100.0), None);
        }
    }

    #[test]
    fn a_face_is_drawn_only_on_the_model_it_was_made_of() {
        let faces = HashMap::from([(50, ("body.nvm".to_string(), Vec::new()))]);
        assert!(face_of(&faces, 50, "body.nvm").is_some());
        assert!(face_of(&faces, 50, "cooked.nvm").is_none(), "dressed otherwise since");
        assert!(face_of(&faces, 51, "body.nvm").is_none(), "somebody else");
    }

    #[test]
    fn rig_reads_deduplicate_and_preserve_a_live_pose() {
        let mut reads = RigReads::new();
        let jobs = std::cell::RefCell::new(Vec::new());
        for name in ["a", "a", "b", "c"] {
            reads.request(Path::new("."), name, &|job| jobs.borrow_mut().push(job));
        }
        assert_eq!(jobs.borrow().len(), 2);
        let live = Rc::new(skel_rt(&SkeletonFile::default()));
        let mut cache = HashMap::from([("a".to_owned(), Some(live.clone()))]);
        reads.tx.send(("b".to_owned(), None)).unwrap();
        reads.tx.send(("a".to_owned(), Some(skel_rt(&SkeletonFile::default())))).unwrap();
        reads.collect(&mut cache, |_| false);
        assert!(reads.pending.is_empty());
        assert!(cache["b"].is_none());
        assert!(Rc::ptr_eq(cache["a"].as_ref().unwrap(), &live));
    }

    #[test]
    fn near_scan_matches_serial_filters_across_pieces_and_world_changes() {
        let mut placed = fmt::read_placed("00000001 W00000001 0 0 0 0 0 0 1 s m - - - 30 6 0 0 Test");
        placed.resize(NEAR_PIECE * 3 + 9, placed[0].clone());
        let mut states = Vec::new();
        let mut hidden = HashSet::new();
        for (i, p) in placed.iter_mut().enumerate() {
            if i % 7 == 0 { p.place = Place::Interior(7); }
            if i % 11 == 0 { hidden.insert(i); }
            states.push(ActorState { pos: Vec3::X * (i % 16) as f32, rot_z: 0.0, health: 1.0,
                max_health: 1.0, clip: Clip::Idle, anim_t: 0.0, dead: i % 3 == 0, fall: 0.0 });
        }
        let (mut scratch, mut out) = (Vec::new(), vec![usize::MAX]);
        for place in [Place::Exterior(1), Place::Interior(7), Place::Interior(99)] {
            for idle in [true, false] {
                scan_near(&placed, &states, &hidden, place, Vec3::ZERO, 10.0, &mut scratch, &mut out,
                    |i| !idle || !states[i].dead, || {});
                let serial: Vec<_> = (0..placed.len()).filter(|&i| placed[i].place == place && !hidden.contains(&i)
                    && (!idle || !states[i].dead) && states[i].pos.distance(Vec3::ZERO) < 10.0).collect();
                assert_eq!(out, serial);
            }
        }
    }

    #[test]
    fn those_asked_for_join_the_near_ones_in_their_order() {
        let near = vec![2usize, 5, 9, 40];
        for also in [vec![], vec![5], vec![9, 2], vec![41, 3, 3, 0, 40], vec![7, 7]] {
            let mut list = near.clone();
            with_also(&mut list, also.iter().copied());
            let walked: Vec<usize> = (0..50).filter(|i| near.contains(i) || also.contains(i)).collect();
            assert_eq!(list, walked);
        }
    }

    #[test]
    fn a_kept_object_palette_is_the_one_made_afresh() {
        let pose = |x: f32, turn: f32| {
            let q = Quat::from_rotation_z(turn);
            Pose { t: [x, 0.0, 1.0], q: [q.w, q.x, q.y, q.z], s: 1.0 }
        };
        let bind = vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::X * 10.0)];
        let sk = Rc::new(SkelRt {
            parents: vec![None, Some(0)],
            orig_bind_local: bind.clone(),
            inv_bind_world: bind.iter().map(|b| b.inverse()).collect(),
            bind_local: bind,
            weapon_bone: None,
            names: vec!["root".into(), "door".into()],
            upper: vec![false; 2],
            accum: None,
        });
        let model = || Rc::new(ModelRt { palette: vec![1, 0], batches: Vec::new(), tex_ids: Vec::new(), custom: false, file_index: Vec::new(), levels: Vec::new(),
            unlit: Vec::new(), skin: Vec::new(), shine: Vec::new(), falloff: Vec::new(), looks: Vec::new(), center: Vec3::X, radius: 1.0,
            body_size: (1.0, 1.0), half: Vec3::ONE, additive: false, file_batches: Vec::new() });
        let m = model();
        let anim = || Rc::new(AnimRt { fps: 10.0, bones: vec![1], frames: vec![vec![pose(10.0, 0.0)], vec![pose(12.0, 0.4)], vec![pose(15.0, 1.1)]].into() });
        let (a, b) = (anim(), anim());
        let bits = |k: &ObjectKept| (k.pal.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), k.span);
        let mut clips: Vec<Option<ObjectClip>> = vec![None];
        for hold in [true, false] {
            for t in [0.0, 0.05, 0.1, 0.15, 0.2, 0.25, 0.4, 7.0] {
                clips.push(Some((a.clone(), t, hold)));
                clips.push(Some((b.clone(), t, hold)));
            }
        }
        for from in &clips {
            for to in &clips {
                let kept = ObjectKept::new(&sk, &m, from.as_ref(), true);
                if kept.holds(&sk, &m, to.as_ref(), true) {
                    assert_eq!(bits(&kept), bits(&ObjectKept::new(&sk, &m, to.as_ref(), true)));
                }
            }
        }
        // A clip held past its end is not posed again; a looping one and another model are.
        let at = |t: f32, hold: bool| Some((a.clone(), t, hold));
        let held = ObjectKept::new(&sk, &m, at(0.4, true).as_ref(), false);
        assert!(held.holds(&sk, &m, at(7.0, true).as_ref(), false));
        assert!(!held.holds(&sk, &m, at(0.05, true).as_ref(), false));
        assert!(!held.holds(&sk, &m, at(0.4, false).as_ref(), false));
        assert!(!held.holds(&sk, &m, None, false));
        assert!(!held.holds(&sk, &model(), at(0.4, true).as_ref(), false));
        // Its middle's reach was not worked out: made again when it is wanted.
        assert!(!held.holds(&sk, &m, at(0.4, true).as_ref(), true));
    }

    #[test]
    fn crippled_legs_slow_an_actor() {
        // GamePlayFormulas::GetActorWalkSpeed @fnv 0x00647d10.
        assert_eq!(leg_speed_mult(0, false), 1.0);
        assert_eq!(leg_speed_mult(1, false), 0.85);
        assert_eq!(leg_speed_mult(2, false), 0.75);
        assert_eq!(leg_speed_mult(2, true), 1.0);
        assert!(!legs_prevent_run(0, false));
        assert!(!legs_prevent_run(1, false));
        assert!(legs_prevent_run(2, false));
        assert!(!legs_prevent_run(2, true));
    }

    #[test]
    fn limping_clips_fall_back_to_the_usual_ones() {
        let p = Placed::parse("00000001 W0000003C 0 0 0 0 0 0 1 s.nvb m.nvm idle.nvk run.nvk - 100 5 0 500 Feral ghoul").unwrap();
        let (walk, hurt_walk, hurt_run) = (Some("walk.nvk".to_string()), Some("hwalk.nvk".to_string()), Some("hrun.nvk".to_string()));
        // Whole legs: the usual clips.
        assert_eq!(clip_file(&p, walk.as_ref(), None, Clip::Walk), Some("walk.nvk"));
        assert_eq!(clip_file(&p, walk.as_ref(), None, Clip::Run), Some("run.nvk"));
        // Limping: the limping walk and run.
        assert_eq!(clip_file(&p, hurt_walk.as_ref(), hurt_run.as_ref(), Clip::Walk), Some("hwalk.nvk"));
        assert_eq!(clip_file(&p, hurt_walk.as_ref(), hurt_run.as_ref(), Clip::Run), Some("hrun.nvk"));
        // A skeleton with no limping run keeps its run; the idle stays the idle.
        assert_eq!(clip_file(&p, hurt_walk.as_ref(), None, Clip::Run), Some("run.nvk"));
        assert_eq!(clip_file(&p, hurt_walk.as_ref(), hurt_run.as_ref(), Clip::Idle), Some("idle.nvk"));
    }

    /// Exact CPU replica of the GLSL `hl_at` helper in `VS` using IEEE-754 `f32`.
    fn hl_at_cpu(u_hl: [f32; 4], b: f32) -> f32 {
        let g = (b * 0.0625_f32).floor();
        let mut m = if g < 1.5 { if g < 0.5 { u_hl[0] } else { u_hl[1] } } else if g < 2.5 { u_hl[2] } else { u_hl[3] };
        let mut bit = b - g * 16.0;
        if bit >= 8.0 {
            m *= 0.00390625_f32;
            bit -= 8.0;
        }
        if bit >= 4.0 {
            m *= 0.0625_f32;
            bit -= 4.0;
        }
        if bit >= 2.0 {
            m *= 0.25_f32;
            bit -= 2.0;
        }
        if bit >= 1.0 {
            m *= 0.5_f32;
        }
        let q = m.floor();
        q - 2.0 * (q * 0.5_f32).floor()
    }

    #[test]
    fn people_lose_detail_with_distance_and_not_in_a_scope() {
        // As the game sees: 75 degrees across, about 0.5 pixel a unit at 1300 units.
        let up = 272.0 / (75f32.to_radians() * 0.5).tan() * (960.0 / 544.0);
        let at = |d: f32, zoom: f32| level_at(LOD_PIXELS, d, up * zoom);
        assert_eq!([at(-20.0, 1.0), at(90.0, 1.0), at(200.0, 1.0), at(600.0, 1.0), at(2000.0, 1.0)], [0, 0, 1, 2, 3]);
        assert_eq!(at(600.0, 8.0), 0);
        // About where a level begins it does not come and go with every step.
        let begins = (0..4000).map(|d| d as f32).find(|&d| at(d, 1.0) == 2).unwrap();
        let mut kept = crate::cooked::NO_LEVEL;
        let seen: Vec<usize> = [-3.0, 3.0, -3.0, 3.0, 40.0, -3.0].iter().map(|o| { kept = crate::cooked::steady(kept, begins + o, |d| at(d, 1.0)) as u8; kept as usize }).collect();
        assert_eq!(seen, [1, 1, 1, 1, 1, 1]);
        assert_eq!(crate::cooked::steady(1, begins * 1.2, |d| at(d, 1.0)), 2);
        assert_eq!(crate::cooked::steady(2, begins - 3.0, |d| at(d, 1.0)), 1);
        // In step: a nearer one never has less.
        assert!((0..3000).map(|d| at(d as f32, 1.0)).is_sorted());
    }

    #[test]
    fn packed_highlight_mask_round_trips_all_64_bones() {
        // Chain of 64 bones: root 0 -> 1 -> ... -> 63; highlight subtree rooted at bone 23.
        let parents: Vec<Option<usize>> = (0..64usize).map(|i| i.checked_sub(1)).collect();
        let palette: Vec<usize> = (0..64).collect();
        let packed = pack_part_mask(&palette, &parents, Some(23));
        for slot in 0..64 {
            let expected = if slot >= 23 { 1.0 } else { 0.0 };
            assert_eq!(hl_at_cpu(packed, slot as f32), expected, "slot {slot}");
        }
        // Arbitrary alternating / edge-bit pattern (bits 0, 15, 16, 31, 32, 47, 48, 63).
        let u_hl = [0x8001u16 as f32, 0x8001u16 as f32, 0x8001u16 as f32, 0x8001u16 as f32];
        for slot in 0..64 {
            let expected = if slot % 16 == 0 || slot % 16 == 15 { 1.0 } else { 0.0 };
            assert_eq!(hl_at_cpu(u_hl, slot as f32), expected, "edge slot {slot}");
        }
        // All-ones mask (worst case for mantissa bits).
        let all = [65535.0_f32; 4];
        for slot in 0..64 {
            assert_eq!(hl_at_cpu(all, slot as f32), 1.0, "all-ones slot {slot}");
        }
    }

    /// Every model of the cooked folder as a worker reads it: a texture that comes back empty
    /// is asked for again on the main thread, on the frame the model goes up.
    #[test]
    #[ignore = "needs the cooked data (NVV_COOKED)"]
    fn workers_bring_every_texture_of_a_model() {
        let dir = std::path::PathBuf::from(std::env::var("NVV_COOKED").unwrap());
        let mut names: Vec<String> = std::fs::read_dir(dir.join(fmt::ACTOR_DIR).join("models")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        for sub in ["actors.txt", "loose.txt"] {
            let text = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join(sub)).unwrap_or_default();
            names.extend(text.split(|c: char| c.is_whitespace() || ",;|=".contains(c)).filter(|w| w.ends_with(".nvm")).map(str::to_string));
        }
        names.sort_unstable();
        names.dedup();
        let (mut models, mut empty) = (0, std::collections::BTreeMap::<String, usize>::new());
        for n in &names {
            let Some((_, tex)) = ActorSet::read_model(&dir, n, None) else { continue };
            models += 1;
            for (t, _) in tex.iter().filter(|t| t.1.is_none()) {
                *empty.entry(t.clone()).or_default() += 1;
            }
        }
        println!("{models} models of {} names; textures that came back empty: {} {:?}", names.len(), empty.len(), empty.iter().take(12).collect::<Vec<_>>());
        assert!(models > 0 && empty.is_empty());
    }

    #[test]
    #[ignore = "requires NVV_WEAPON_FIXTURES pointing to cooked weapons with moving parts"]
    fn cooked_reload_parts_drive_vertices_on_the_arm_clock() {
        let root = std::path::PathBuf::from(std::env::var_os("NVV_WEAPON_FIXTURES").expect("weapon data"));
        let mut checked = 0;
        let mut moving = std::collections::HashSet::new();
        for entry in std::fs::read_dir(root.join("weapon")).unwrap() {
            let entry = entry.unwrap();
            let text = std::fs::read_to_string(entry.path()).unwrap();
            for line in text.lines().filter(|l| l.starts_with("fp_parts_") || l.starts_with("tp_parts_")) {
                let (key, file) = line.split_once(' ').unwrap();
                let (model, clip) = key[9..].split_once('_').unwrap();
                let read = |folder: &str, name: &str| std::fs::read(root.join("actors").join(folder).join(name)).unwrap();
                let rig_file = text.lines().find_map(|s| s.strip_prefix(&format!("fp_rig_{model} "))).unwrap();
                assert!(nvv_cooked::texpak::key_of_any(rig_file).is_some());
                let rig = ModelFile::from_bytes(&read("models", rig_file)).unwrap();
                let arm = AnimFile::from_bytes(&read("anims", clip)).unwrap();
                let part = AnimFile::from_bytes(&read("anims", file)).unwrap();
                assert_eq!((arm.fps, arm.frames.len()), (part.fps, part.frames.len()));
                assert!(rig.palette.len() <= 32);
                for &slot in &part.bones {
                    assert!(slot > 0 && (slot as usize) < rig.palette.len());
                    assert!(rig.batches.iter().any(|b| b.vertices.chunks_exact(nvv_cooked::actors::VERTEX_BYTES).any(|v| v[28] == slot as u8)));
                }
                let anim = AnimRt { fps: part.fps, bones: part.bones.iter().map(|&b| b as usize).collect(), frames: part.frames };
                let mut palette = vec![0.; rig.palette.len() * 12];
                let mut initial = Vec::new();
                let mut motion = false;
                for frame in 0..anim.frames.len() {
                    weapon_palette(&mut palette, &anim, frame as f32 / anim.fps);
                    assert_eq!(&palette[..12], &ONE_BONE);
                    assert!(palette.iter().all(|v| v.is_finite()));
                    if frame == 0 { initial.clone_from(&palette); }
                    motion |= palette.iter().zip(&initial).any(|(a, b)| (a - b).abs() > 0.001);
                }
                if motion && text.lines().any(|l| l == format!("model {model}")) &&
                    text.lines().any(|l| l == format!("fp_reload {clip}")) {
                    moving.insert(entry.path().file_stem().unwrap().to_string_lossy().to_string());
                }
                checked += 1;
            }
        }
        assert!(checked > 0);
        eprintln!("checked {checked} weapon model / reload clip pairs, {} base guns move in first person", moving.len());
        for form in ["0008F216", "0008F21A", "0007EA24", "00004333", "0008ED0B", "000E3778"] {
            assert!(moving.contains(form), "missing moving first-person parts for {form}");
        }
    }

    /// Evidence, not a gate (reads the private cooked data, `NVV_COOKED`): each cooked
    /// ragdoll's bodies on its skeleton, and how far apply_ragdoll stretches the drawn bones
    /// when the bodies turn about their joints with a 1.5 unit gap at each.
    #[test]
    #[ignore]
    fn probe_ragdoll_stretch() {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked"));
        let only = std::env::var("PROBE_RAG").ok();
        for e in std::fs::read_dir(dir.join("actors").join("ragdolls")).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.trim_end_matches(".txt").to_string();
            if only.as_ref().is_some_and(|o| *o != stem) { continue; }
            let Some(sk) = read_rig(&dir, &format!("{stem}.nvb")) else { eprintln!("{stem}: no skeleton"); continue };
            let text = std::fs::read_to_string(e.path()).unwrap();
            let bodies: Vec<usize> = text.lines().filter_map(|l| l.strip_prefix("body ")?.split_whitespace().next()?.parse().ok()).collect();
            let sim: Vec<bool> = (0..sk.names.len()).map(|b| bodies.contains(&b)).collect();
            eprintln!("== {stem}: {} bones, {} bodies", sk.names.len(), bodies.len());
            for &b in &bodies {
                let mut chain = Vec::new();
                let mut q = sk.parents[b];
                while let Some(p) = q { if sim[p] { break; } chain.push(sk.names[p].clone()); q = sk.parents[p]; }
                eprintln!("  body {b} {:?} <- sim parent {:?} via {:?} order_ok={}", sk.names[b], q.map(|p| &sk.names[p]), chain, q.is_none_or(|p| p < b));
            }
            // Where each joint holds its child (`pivot_b`, the parent body's frame) against
            // where the skeleton puts the child under that body: bound, and in the clips
            // named in `PROBE_CLIPS` at their middle.
            let joints: Vec<(usize, usize, Vec3)> = text.lines().filter_map(|l| {
                let f: Vec<f32> = l.strip_prefix("joint ")?.split_whitespace().take(8).filter_map(|x| x.parse().ok()).collect();
                Some((f[0] as usize, f[1] as usize, Vec3::new(f[5], f[6], f[7])))
            }).collect();
            let mut poses = vec![("bind".to_string(), compose(&sk, &sk.bind_local))];
            for clip in std::env::var("PROBE_CLIPS").unwrap_or_default().split(',').filter(|c| !c.is_empty()) {
                let Some(bytes) = nvv_cooked::texpak::read_actor_file(&dir, "anims", clip) else { continue };
                let a = AnimFile::from_bytes(&bytes).unwrap();
                let a = AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames };
                let t = (a.frames.len() as f32 / a.fps) * 0.5;
                poses.push((clip.to_string(), pose(&sk, Some(&a), t)));
            }
            for (label, w) in &poses {
                for &(c, pb, pivot) in &joints {
                    let (cb, pbn) = (bodies[c], bodies[pb]);
                    let at = w[pbn].inverse().transform_point3(w[cb].translation.into());
                    let off = (at - pivot).length();
                    if off > 0.5 { eprintln!("  {label}: joint {} under {}: skeleton puts it {off:.2} from the pivot", sk.names[cb], sk.names[pbn]); }
                }
            }
            let rest = compose(&sk, &sk.bind_local);
            // Turn each body about its own origin (the joint), every sim bone below too.
            let mut world = rest.clone();
            let mut turn: Vec<Affine3A> = vec![Affine3A::IDENTITY; world.len()];
            for b in 0..world.len() {
                let up = sk.parents[b].map_or(Affine3A::IDENTITY, |p| turn[p]);
                turn[b] = if sim[b] {
                    let o = (up * rest[b]).translation;
                    let ang = 0.6 * (((b * 37) % 11) as f32 / 11.0 - 0.5);
                    Affine3A::from_translation(o.into()) * Affine3A::from_axis_angle(Vec3::new(0.3, 1.0, 0.2).normalize(), ang) * Affine3A::from_translation((-o).into()) * up
                } else { up };
                world[b] = turn[b] * rest[b];
            }
            let rag: Vec<(usize, Mat4)> = bodies.iter().map(|&b| {
                let gap = Vec3::new(((b * 13) % 7) as f32 - 3.0, ((b * 7) % 5) as f32 - 2.0, 1.0).normalize() * 1.5;
                (b, Mat4::from(Affine3A::from_translation(gap) * world[b]))
            }).collect();
            let mut drawn = rest.clone();
            apply_ragdoll(&sk, &mut drawn, &rag, &Mat4::IDENTITY);
            let mut worst: Vec<(f32, String)> = Vec::new();
            for b in 0..drawn.len() {
                let Some(p) = sk.parents[b] else { continue };
                let l0 = (rest[b].translation - rest[p].translation).length();
                if l0 < 0.5 { continue; }
                let l = (drawn[b].translation - drawn[p].translation).length();
                worst.push(((l / l0 - 1.0).abs(), format!("{} -> {} {l0:.2} -> {l:.2}", sk.names[p], sk.names[b])));
            }
            worst.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (r, w) in worst.iter().take(6) { eprintln!("  stretch {:.1}% {w}", r * 100.0); }
        }
    }

    /// The files a player rig's weapon change reads ahead are the moving parts'
    /// [`ActorSet::weapon_motion`] reads: the rig only with a parts clip of its view.
    #[test]
    fn weapon_motion_files_are_the_ones_weapon_motion_reads() {
        let clips: HashMap<String, String> = [
            ("fp_rig_gun.nvm", "rig.nvm"), ("fp_reload", "fpr.nvk"), ("fp_reloadstart", "fps.nvk"),
            ("fp_parts_gun.nvm_fpr.nvk", "fpparts.nvk"), ("tp_reload", "tpr.nvk"), ("tp_parts_gun.nvm_tpr.nvk", "tpparts.nvk"),
        ].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(ActorSet::weapon_motion_files(Some("gun.nvm"), &clips, "fp"), (vec!["rig.nvm".to_string()], vec!["fpparts.nvk".to_string()]));
        assert_eq!(ActorSet::weapon_motion_files(Some("gun.nvm"), &clips, "tp"), (vec!["rig.nvm".to_string()], vec!["tpparts.nvk".to_string()]));
        assert_eq!(ActorSet::weapon_motion_files(Some("other.nvm"), &clips, "fp"), (vec![], vec![]));
        assert_eq!(ActorSet::weapon_motion_files(None, &clips, "fp"), (vec![], vec![]));
        let mut no_parts = clips.clone();
        no_parts.retain(|k, _| !k.contains("_parts_"));
        assert_eq!(ActorSet::weapon_motion_files(Some("gun.nvm"), &no_parts, "fp"), (vec![], vec![]));
    }

    /// A clip read ahead on a worker is the clip the set reads itself; an empty or missing
    /// one is kept as missing either way.
    #[test]
    fn clips_read_ahead_are_the_clips_read_in_place() {
        let root = std::env::temp_dir().join(format!("nvv-clip-read-{}", std::process::id()));
        let anims = root.join(fmt::ACTOR_DIR).join("anims");
        std::fs::create_dir_all(&anims).unwrap();
        let clip = AnimFile { fps: 30.0, bones: vec![1, 3], frames: vec![vec![Pose { t: [1.0, 2.0, 3.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 }; 2]; 3].into() };
        std::fs::write(anims.join("a.nvk"), clip.to_packed()).unwrap();
        std::fs::write(anims.join("empty.nvk"), AnimFile { fps: 30.0, bones: vec![1], frames: Vec::new().into() }.to_packed()).unwrap();
        let job = |name: &str| FileJob { dir: root.clone(), name: name.into(), clip: true };
        let FileRead::Clip(Some(read)) = job("a.nvk").read() else { panic!("a.nvk not read") };
        assert_eq!(read, clip);
        let kept = clip_rt(Some(read)).unwrap();
        let direct = clip_rt(read_clip(&root, "a.nvk")).unwrap();
        assert_eq!((kept.fps, &kept.bones, &kept.frames), (direct.fps, &direct.bones, &direct.frames));
        assert!(matches!(job("empty.nvk").read(), FileRead::Clip(None)));
        assert!(matches!(job("none.nvk").read(), FileRead::Clip(None)));
        let _ = std::fs::remove_file(anims.join("a.nvk"));
        let _ = std::fs::remove_file(anims.join("empty.nvk"));
    }

    /// A clavicle raised by the clip between the spine's body and the upper arm's: the arm
    /// is drawn at its joint (where the bind pose puts it, as the ragdoll's joint holds it)
    /// and the clavicle ends where the arm starts, with the solver's gap at the joint not
    /// drawn and the bodies' turns kept.
    #[test]
    fn ragdoll_limbs_start_where_their_parent_bones_end() {
        let bind_local = vec![
            Affine3A::IDENTITY,
            Affine3A::from_translation(Vec3::Z * 10.),
            Affine3A::from_translation(Vec3::X * 10.),
            Affine3A::from_translation(Vec3::X * 5.),
        ];
        let sk = SkelRt {
            parents: vec![None, Some(0), Some(1), Some(2)],
            bind_local: bind_local.clone(),
            orig_bind_local: bind_local.clone(),
            inv_bind_world: vec![Affine3A::IDENTITY; 4],
            weapon_bone: None,
            names: vec!["spine".into(), "clavicle".into(), "upperarm".into(), "twist".into()],
            upper: vec![false; 4],
            accum: None,
        };
        // The clip raises the clavicle 60 degrees and twists the twist bone.
        let mut local = bind_local.clone();
        local[1] = local[1] * Affine3A::from_rotation_y(-60f32.to_radians());
        local[3] = local[3] * Affine3A::from_rotation_x(0.4);
        let animated = compose(&sk, &local);
        // The physics: the spine where it was, the arm turned down at its joint plus a gap.
        let arm_turn = glam::Quat::from_rotation_y(1.0);
        let joint = Vec3::new(10., 0., 10.);
        for gap in [Vec3::ZERO, Vec3::new(1.5, 0., 0.), Vec3::new(-0.9, 1.1, 0.5)] {
            let mut world = animated.clone();
            let rag = [(0, Mat4::IDENTITY), (2, Mat4::from_rotation_translation(arm_turn, joint + gap))];
            apply_ragdoll(&sk, &mut world, &rag, &Mat4::IDENTITY);
            assert!(world[2].translation.distance(joint.into()) < 1e-4, "arm at {:?}", world[2].translation);
            assert!(world[2].translation.distance(world[1].transform_point3a(bind_local[2].translation)) < 1e-4);
            assert!((world[2].translation - world[1].translation).length() - 10. < 1e-4);
            assert!(glam::Quat::from_mat3a(&world[2].matrix3).angle_between(arm_turn) < 1e-4);
            // The twist bone keeps its clip pose under the arm.
            let twist = world[2].inverse() * world[3];
            assert!(twist.abs_diff_eq(local[3], 1e-4));
        }
    }

    #[test]
    fn ragdoll_preserves_length_across_unmapped_twist_joint() {
        let sk = SkelRt {
            parents: vec![None, Some(0), Some(1)],
            bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::X * 10.), Affine3A::from_translation(Vec3::X * 10.)],
            orig_bind_local: vec![Affine3A::IDENTITY; 3],
            inv_bind_world: vec![Affine3A::IDENTITY; 3],
            weapon_bone: None,
            names: vec!["upper".into(), "twist".into(), "lower".into()],
            upper: vec![false; 3],
            accum: None,
        };
        for x in [10., 200.] {
            let mut world = [Affine3A::IDENTITY, Affine3A::from_translation(Vec3::X * 10.), Affine3A::from_translation(Vec3::X * 20.)];
            apply_ragdoll(&sk, &mut world, &[(0, Mat4::IDENTITY), (2, Mat4::from_translation(Vec3::X * x))], &Mat4::IDENTITY);
            let d = world[1].translation.distance(world[2].translation);
            assert!((9.19..=10.81).contains(&d));
        }
    }

    /// Evidence, not a gate (it reads the private cooked data, `NVV_COOKED`): how the weapon
    /// moves on screen at 30 fps through the first-person clips in `PROBE_CLIPS`, seen from
    /// Camera1st's position only (this port's overlay) and from its position and rotation
    /// (playercharacter.cpp, the first-person camera takes the node's world rotate).
    /// Evidence (`NVV_COOKED`): Camera1st's view (pitch, yaw, roll in degrees, as
    /// `hold_view_turn` takes it) at 30 fps through the first-person clips in `PROBE_CLIPS`.
    #[test]
    #[ignore]
    fn probe_camera1st_turn() {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked"));
        let sk = read_rig(&dir, "b4d220a7a73e28f2.nvb").unwrap();
        let cam = sk.names.iter().position(|n| n == "Camera1st").unwrap();
        let mut c = Some(cam);
        let mut chain = String::new();
        while let Some(b) = c { chain += &format!("{} <- ", sk.names[b]); c = sk.parents[b]; }
        eprintln!("chain: {chain}");
        for clip in std::env::var("PROBE_CLIPS").unwrap().split(',') {
            let bytes = nvv_cooked::texpak::read_actor_file(&dir, "anims", clip).unwrap();
            let a = AnimFile::from_bytes(&bytes).unwrap();
            let a = AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames };
            let len = (a.frames.len().max(2) - 1) as f32 / a.fps;
            eprintln!("== {clip}: {} keys at {} Hz, {len:.2} s, Camera1st keyed {}", a.frames.len(), a.fps, a.bones.contains(&cam));
            let n = (len * 30.0) as usize;
            let mut last: Option<Vec3> = None;
            for f in 0..=n {
                let t = (f as f32 / 30.0).min(len - 0.001);
                let w = compose(&sk, &pose_locals(&sk, Some(&a), t, None));
                let q = glam::Quat::from_affine3(&w[cam]).normalize();
                let fwd = q * Vec3::Y;
                let up = q * Vec3::Z;
                let step = last.map_or(0.0, |l: Vec3| l.angle_between(fwd).to_degrees());
                last = Some(fwd);
                eprintln!("  {f:3} pitch {:7.2} yaw {:7.2} up.x {:6.3} step {step:.3}", fwd.z.asin().to_degrees(), fwd.x.atan2(fwd.y).to_degrees(), up.x);
            }
        }
    }

    #[test]
    #[ignore]
    fn probe_fp_screen_motion() {
        let dir = std::path::PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked"));
        let sk = read_rig(&dir, "b4d220a7a73e28f2.nvb").unwrap();
        let cam = sk.names.iter().position(|n| n == "Camera1st").unwrap();
        let wpn = sk.names.iter().position(|n| n == "Weapon").unwrap();
        let vfov = 2.0f32 * ((55f32.to_radians() * 0.5).tan() * 0.75).atan();
        let proj = Mat4::perspective_rh_gl(vfov, 960.0 / 544.0, 1.0, 2000.0);
        let screen = |vp: Mat4, p: Vec3| {
            let c = vp * p.extend(1.0);
            glam::Vec2::new((c.x / c.w + 1.0) * 480.0, (1.0 - c.y / c.w) * 272.0)
        };
        for clip in std::env::var("PROBE_CLIPS").unwrap().split(',') {
            let bytes = nvv_cooked::texpak::read_actor_file(&dir, "anims", clip).unwrap();
            let a = AnimFile::from_bytes(&bytes).unwrap();
            let a = AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames };
            let len = (a.frames.len().max(2) - 1) as f32 / a.fps;
            let n = (len * 30.0) as usize;
            // [position only, position and rotation]: points per frame (weapon node, 30 units
            // down the barrel).
            let mut tracks: [Vec<[glam::Vec2; 2]>; 2] = [Vec::new(), Vec::new()];
            for s in 0..=n {
                let t = (s as f32 / 30.0).min(len - 0.001);
                let w = compose(&sk, &pose_locals(&sk, Some(&a), t, None));
                let (_, cr, eye) = w[cam].to_scale_rotation_translation();
                let wp = w[wpn].transform_point3(Vec3::ZERO);
                let muzzle = w[wpn].transform_point3(Vec3::X * 30.0);
                let only = proj * Mat4::look_at_rh(eye, eye + Vec3::Y * 50.0, Vec3::Z);
                let full = proj * Mat4::look_at_rh(eye, eye + cr * Vec3::Y * 50.0, cr * Vec3::Z);
                tracks[0].push([screen(only, wp), screen(only, muzzle)]);
                tracks[1].push([screen(full, wp), screen(full, muzzle)]);
            }
            if clip == std::env::var("PROBE_CLIPS").unwrap().split(',').next().unwrap() {
                let mut c = Some(wpn);
                let mut chain = String::new();
                while let Some(b) = c {
                    chain += &format!("{} <- ", sk.names[b]);
                    c = sk.parents[b];
                }
                eprintln!("chain: {chain}");
                eprintln!("keyed: {}", a.bones.iter().map(|&b| sk.names[b].as_str()).collect::<Vec<_>>().join(", "));
            }
            if let Ok(names) = std::env::var("PROBE_BONES") {
                for f in 0..=n {
                    let t = (f as f32 / 30.0).min(len - 0.001);
                    let local = pose_locals(&sk, Some(&a), t, None);
                    let w = compose(&sk, &local);
                    let mut line = format!("  b {f:3}");
                    for name in names.split(',') {
                        let Some(b) = sk.names.iter().position(|x| x == name) else { continue };
                        let p = w[b].translation;
                        let (ax, ang) = glam::Quat::from_affine3(&local[b]).to_axis_angle();
                        let lt = local[b].translation;
                        line += &format!(" | {name}: w({:.1} {:.1} {:.1}) lt({:.2} {:.2} {:.2}) lr {:.2}@({:.2} {:.2} {:.2})", p.x, p.y, p.z, lt.x, lt.y, lt.z, ang.to_degrees(), ax.x, ax.y, ax.z);
                    }
                    eprintln!("{line}");
                }
            }
            if std::env::var_os("PROBE_DUMP").is_some() {
                for (f, p) in tracks[0].iter().enumerate() {
                    eprintln!("  f {f:3} t {:.3} weapon ({:.1} {:.1}) muzzle ({:.1} {:.1})", f as f32 / 30.0, p[0].x, p[0].y, p[1].x, p[1].y);
                }
            }
            for (k, name) in ["position only", "with rotation"].iter().enumerate() {
                let tr = &tracks[k];
                let (mut path, mut maxstep, mut jerk, mut reversals) = (0.0f32, 0.0f32, 0.0f32, 0);
                for j in 0..2 {
                    for f in 1..tr.len() {
                        let d = tr[f][j] - tr[f - 1][j];
                        path += d.length();
                        maxstep = maxstep.max(d.length());
                        if f >= 2 {
                            let e = tr[f - 1][j] - tr[f - 2][j];
                            jerk += (d - e).length();
                            if d.length() > 0.5 && e.length() > 0.5 && d.dot(e) < 0.0 {
                                reversals += 1;
                            }
                        }
                    }
                }
                eprintln!("clip {clip} len {len:.2} {name}: path {path:.0} px, largest frame step {maxstep:.1} px, summed change of step {jerk:.0} px, reversals {reversals}");
            }
            // Where a round-by-round insert rewinds (PROBE_AT seconds back to 0): the jump.
            if let Some(at) = std::env::var("PROBE_AT").ok().and_then(|v| v.parse::<f32>().ok()).filter(|&t| t < len) {
                let at_pose = |t: f32| {
                    let w = compose(&sk, &pose_locals(&sk, Some(&a), t, None));
                    let (_, _, eye) = w[cam].to_scale_rotation_translation();
                    let only = proj * Mat4::look_at_rh(eye, eye + Vec3::Y * 50.0, Vec3::Z);
                    (screen(only, w[wpn].transform_point3(Vec3::ZERO)), screen(only, w[wpn].transform_point3(Vec3::X * 30.0)))
                };
                let (z0, z1) = at_pose(0.0);
                for k in 0..=12 {
                    let t = at * k as f32 / 8.0;
                    if t >= len { break; }
                    let (p0, p1) = at_pose(t);
                    eprintln!("  t {t:.3}: weapon from t0 {:.1} px, muzzle {:.1} px", (p0 - z0).length(), (p1 - z1).length());
                }
                let (e0, e1) = at_pose(len - 0.001);
                eprintln!("  end: weapon from t0 {:.1} px, muzzle {:.1} px", (e0 - z0).length(), (e1 - z1).length());
            }
        }
    }

    #[test]
    fn reload_camera_and_grip_share_the_same_blend() {
        let start = [Affine3A::IDENTITY, Affine3A::from_translation(Vec3::X)];
        for step in 0..=10 {
            let mut end = [Affine3A::from_translation(Vec3::X * 20.), Affine3A::from_translation(Vec3::X * 21.)];
            blend_locals(&mut end, &start, step as f32 * BLEND / 10.);
            assert!((end[1].translation.x - end[0].translation.x - 1.).abs() < 1e-5);
        }
    }

    /// A crowd's poses made on the frame's helpers are, to the bit, those made one after
    /// another by the steps the draw took before (2026-12-24), and take no memory there.
    #[test]
    fn poses_made_apart_are_the_ones_made_in_a_row() {
        let names = ["Bip01", "Bip01 Pelvis", "Bip01 Spine", "Bip01 Neck1", "Bip01 Head", "Hat", "Bip01 R Hand", "Weapon"];
        let parents = vec![None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(2), Some(6)];
        let turn = |k: f32| Quat::from_euler(glam::EulerRot::XYZ, 0.13 * k, -0.07 * k, 0.21 * k).normalize();
        let bind: Vec<Affine3A> = (0..8).map(|k| Affine3A::from_rotation_translation(turn(k as f32), Vec3::new(1.0, 0.5 * k as f32, 9.0))).collect();
        let world = |sk: &SkelRt| compose(sk, &sk.bind_local);
        let mut sk = SkelRt {
            parents, bind_local: bind.clone(), orig_bind_local: bind, inv_bind_world: Vec::new(), weapon_bone: Some(7),
            names: names.map(str::to_string).to_vec(), upper: vec![false, false, true, true, true, true, true, true], accum: Some(0),
        };
        sk.inv_bind_world = world(&sk).iter().map(|w| w.inverse()).collect();
        let clip = |seed: f32, bones: Vec<usize>| AnimRt {
            fps: 15.0,
            frames: (0..9).map(|f| bones.iter().map(|&b| {
                let q = turn(seed + b as f32 + 0.3 * f as f32);
                Pose { t: [seed + f as f32, b as f32, 8.0 + 0.1 * f as f32], q: [q.w, q.x, q.y, q.z], s: 1.0 }
            }).collect()).collect::<Vec<Vec<Pose>>>().into(),
            bones,
        };
        let (walk, arms, idle) = (clip(0.4, (0..7).collect()), clip(1.7, vec![2, 3, 6, 7]), clip(2.9, vec![3, 4]));
        let from = pose_locals(&sk, Some(&idle), 0.2, None);
        let palettes: [&[usize]; 2] = [&[4, 2, 0, 7], &[5, 1, 3]];
        let world_m = Mat4::from_translation(Vec3::new(50.0, -20.0, 3.0));
        let dt = 1.0 / 30.0;
        // Every mix of the layers, each at its own time.
        let mixes: Vec<(f32, bool, bool, bool, bool, bool)> = (0..64u32).map(|n| (0.037 * n as f32, n & 1 != 0, n & 2 != 0, n & 4 != 0, n & 8 != 0, n & 16 != 0)).collect();
        let in_a_row: Vec<(Vec<Affine3A>, Vec<Affine3A>, Vec<Vec<f32>>, bool, Option<Quat>)> = mixes.iter().map(|&(t, o, whole, l, b, h)| {
            let mut local = pose_locals(&sk, Some(&walk), t, o.then_some((&arms, t * 1.3, whole)));
            if l { layer_idle(&mut local, &idle, t, 0.6, sk.accum); }
            let faded = b && !blend_locals(&mut local, &from, t * 0.2);
            let mut world = compose(&sk, &local);
            let mut kept = None;
            if h {
                let want = Affine3A::from_mat4(world_m.inverse()).transform_point3(Vec3::new(60.0, 90.0, 40.0));
                let goal = look_rotation(&sk, &world, want).unwrap_or(Quat::IDENTITY);
                let eased = Quat::from_rotation_z(0.2).slerp(goal, 1.0 - (-dt * 5.0f32).exp());
                if eased.angle_between(Quat::IDENTITY) > 0.002 { turn_head(&sk, &mut world, eased); kept = Some(eased); }
                nod_head(&sk, &mut world, [0.1, 0.05, -0.08]);
            }
            let pals = palettes.iter().map(|p| p.iter().flat_map(|&b| {
                let m = Mat4::from(world[b] * sk.inv_bind_world[b]);
                (0..3).flat_map(move |r| m.row(r).to_array())
            }).collect()).collect();
            (local, world, pals, faded, kept)
        }).collect();
        std::thread::spawn(|| crate::par::helper_main());
        while crate::par::helpers() == 0 { std::thread::yield_now(); }
        let mut jobs: Vec<PoseJob> = mixes.iter().enumerate().map(|(k, &(t, o, whole, l, b, h))| PoseJob {
            k, sk: &sk, kept: None, anim: Some(&walk), base_t: t, over: o.then_some((&arms, t * 1.3, whole)), idle: l.then_some((&idle, t, 0.6)),
            from: b.then_some((from.as_slice(), t * 0.2)), rag: None, world_m: &world_m,
            head: h.then(|| Head { want: Some(Vec3::new(60.0, 90.0, 40.0)), now: Quat::from_rotation_z(0.2), nod: Some([0.1, 0.05, -0.08]) }),
            dt, palettes: palettes.to_vec(), local: Vec::with_capacity(8), world: Vec::with_capacity(8),
            pals: palettes.iter().map(|p| Vec::with_capacity(p.len() * 12)).collect(), faded: false, eased: None,
        }).collect();
        let rooms: Vec<_> = jobs.iter().map(|j| (j.local.as_ptr(), j.world.as_ptr(), j.pals[0].as_ptr())).collect();
        crate::par::chunks_mut_with(&mut jobs, 1, |_, js| js.iter_mut().for_each(PoseJob::run), || {});
        for ((j, want), room) in jobs.iter().zip(&in_a_row).zip(rooms) {
            assert_eq!((&j.local, &j.world, &j.pals, j.faded, j.eased), (&want.0, &want.1, &want.2, want.3, want.4), "mix {}", j.k);
            assert_eq!((j.local.as_ptr(), j.world.as_ptr(), j.pals[0].as_ptr()), room, "mix {} took more memory", j.k);
        }
        // Palettes alone, of a kept pose.
        let (_, world, pals, ..) = &in_a_row[21];
        let mut j = PoseJob { kept: Some(world), pals: vec![Vec::new(), Vec::new()], local: Vec::new(), world: Vec::new(), ..jobs.swap_remove(21) };
        j.run();
        assert!(j.local.is_empty() && j.world.is_empty() && j.pals == *pals);
    }

    #[test]
    fn pose_locals_keeps_weapon_rest_when_aim_clip_omits_weapon_bone() {
        let mut sk = SkelRt {
            parents: vec![None, Some(0)],
            bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::new(1.0, 2.0, 3.0))],
            orig_bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::new(1.0, 2.0, 3.0))],
            inv_bind_world: vec![Affine3A::IDENTITY; 2],
            weapon_bone: Some(1),
            names: vec!["Bip01 R Hand".into(), "Weapon".into()],
            upper: vec![true, true],
            accum: None,
        };
        let equip = AnimRt {
            fps: 15.0,
            bones: vec![0, 1],
            frames: vec![
                vec![
                    Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                    Pose { t: [10.0, 20.0, 30.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                ],
                vec![
                    Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                    Pose { t: [4.0, 5.0, 6.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                ],
            ].into(),
        };
        // Simulate set_bone_rest_from_clip loading the equip clip's last Weapon pose into bind_local[1].
        if let Some(p) = equip.frames.last().and_then(|f| f.get(1)) {
            sk.bind_local[1] = affine(p);
        }
        // Aim clip only keys bone 0 ("Bip01 R Hand"), leaving bone 1 ("Weapon") unkeyed.
        let aim = AnimRt {
            fps: 15.0,
            bones: vec![0],
            frames: vec![vec![Pose { t: [2.0, 0.0, 0.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 }]].into(),
        };
        let local = pose_locals(&sk, Some(&aim), 0.0, None);
        assert_eq!(Vec3::from(local[1].translation), Vec3::new(4.0, 5.0, 6.0));
        // Resetting back to orig_bind_local restores the skeleton's own bind pose.
        sk.bind_local[1] = sk.orig_bind_local[1];
        let local_reset = pose_locals(&sk, Some(&aim), 0.0, None);
        assert_eq!(Vec3::from(local_reset[1].translation), Vec3::new(1.0, 2.0, 3.0));
    }
}

/// The parts of [`ActorSet::draw`] timed: the shadows on the world, the setup, the people,
/// the objects that swap in, the loose objects, the animated objects.
/// How many states ahead the near scan asks the memory for (12 states, about 480 bytes: the
/// Vita's Cortex-A9 waited out each line of the 6213 states otherwise, 3.2 ms a frame).
const PREFETCH_AHEAD: usize = 12;

/// Placed actors a piece of the near scan (about 12 pieces for the game's 6213).
const NEAR_PIECE: usize = 512;

/// Asks the memory for `at`'s line ahead of its use (ARM's `pld`, a hint: nothing is read
/// into a register and nothing can fault); nothing elsewhere.
#[inline(always)]
pub fn prefetch<T>(at: Option<&T>) {
    #[cfg(target_arch = "arm")]
    if let Some(at) = at {
        // SAFETY: `pld` only hints the cache about a valid reference's address.
        unsafe { core::arch::asm!("pld [{0}]", in(reg) at as *const T, options(nostack, readonly, preserves_flags)) };
    }
    #[cfg(not(target_arch = "arm"))]
    let _ = at;
}

pub const ACTOR_PARTS: [&str; 10] = ["shadows", "uploads", "near", "objects", "people", "swapped", "loose", "animated", "of the people: lookups and clips", "poses"];
static ACTOR_US: [std::sync::atomic::AtomicU64; 10] = [const { std::sync::atomic::AtomicU64::new(0) }; 10];
/// The same parts for the last frame alone, to name what made one late frame late (the app's
/// `SPIKE` line).
pub const FRAME_ACTOR_PARTS: [&str; 10] = ["ac.shadows", "ac.uploads", "ac.near", "ac.objects", "ac.people", "ac.swapped", "ac.loose", "ac.animated", "ac.lookups", "ac.poses"];
static FRAME_ACTOR_US: [std::sync::atomic::AtomicU64; 10] = [const { std::sync::atomic::AtomicU64::new(0) }; 10];

/// The last frame's people draw by part, microseconds ([`FRAME_ACTOR_PARTS`]), reset.
pub fn take_frame_actor_parts() -> [u64; 10] {
    std::array::from_fn(|k| FRAME_ACTOR_US[k].swap(0, std::sync::atomic::Ordering::Relaxed))
}
static ACTOR_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(test)]
mod close_tests {
    #[test]
    fn only_who_fills_the_picture_is_drawn_before_the_cut_outs() {
        assert!(super::close(130.0, 100.0));
        assert!(!super::close(700.0, 100.0));
        assert!(!super::close(400.0, 70.0));
    }
}
