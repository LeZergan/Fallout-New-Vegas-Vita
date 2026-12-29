//! The player's arms in first person, as the game draws them: the first-person skeleton
//! with the sleeves, hands and Pip-Boy, the weapon at its `Weapon` node, the weapon type's
//! clips (cooked by `nvv-actors --firstperson`, `actors/firstperson.txt`). Seen from the
//! skeleton's `Camera1st` node looking ahead, over the world with its own depth and its own
//! field of view, lit by the world's light turned into the rig's space.
//!
//! The clip shown follows the weapon (`nvv_game::weapon::Gun`): drawing it plays the equip
//! clip, putting it away the unequip clip (the equip clip backwards for a weapon without
//! one), a shot the attack clip, a reload the reload clip stretched over the reload's
//! time, else the held pose (the aim clip, looped). The weapon's model is in the hand only
//! while the game says so ([`FirstPersonRig::show_weapon`]: from the equip clip's `Attach`
//! key to the unequip clip's `Detach` key).

use crate::actors::{ActorSet, ActorState, Clip};
use crate::{Lighting, Renderer};
use glam::{Mat4, Quat, Vec3, Vec4};
use nvv_cooked::actors::Placed;
use nvv_cooked::interiors::Place;
use std::path::Path;

const PLACE: Place = Place::Interior(0xFFFF_FFFD);
const HIDDEN: Place = Place::Interior(0xFFFF_FFFC);
/// `fDefault1stPersonFOV` [hypothesis: 55, horizontal at 4:3 like the Pip-Boy's 47].
const FOV_43: f32 = 55.0;
/// `fDefaultWorldFOV`, the setting a weapon's Sight FOV is measured against.
const WORLD_FOV_43: f32 = 75.0;

/// The world's field of view (its setting, horizontal at 4:3) down the sights of a weapon
/// with this Sight FOV: 5 or less is no zoom (PlayerCharacter::DoIronSightsZoom @fnv
/// 0x0095de30, decomp staging/blk_00940000_od.cpp: `weapon > 5.0`). A throwing spear's is 1.
pub fn sight_view(sight_fov: f32) -> f32 {
    if sight_fov > 5.0 { sight_fov } else { WORLD_FOV_43 }
}

/// The arms' own field of view a share `aim` of the way down the sights: it narrows by the
/// share the world's does, `weapon / fDefaultWorldFOV * fDefault1stPersonFOV` (the same
/// function).
fn arms_view(sight_fov: f32, aim: f32) -> f32 {
    FOV_43 * (1.0 + (sight_view(sight_fov) / WORLD_FOV_43 - 1.0) * aim.clamp(0.0, 1.0))
}

/// `fFirstPersonHandFollowMult`, `fFirstPersonHandChaseSeconds`,
/// `fFirstPersonHandChaseSecondsAttack`: the original's defaults (FalloutNV.exe 1.4.0.525
/// data 0x01019de0, 0x010162c0, 0x010181bc; decomp setting_float_initializers.cpp 212-214).
const HAND_FOLLOW: f32 = 0.85;
const HAND_CHASE: f32 = 2.0;
const HAND_CHASE_ATTACK: f32 = 0.05;

/// The share of the view's pitch the arms follow, moved one frame toward `target`
/// (PlayerCharacter::UpdateArmRotation @fnv 0x00952290, decomp
/// fallout/ai/playercharacter.cpp): a step of (target - now) * dt / seconds, the attack's
/// seconds when the target is whole, and never past the target.
fn chase_follow(now: f32, target: f32, dt: f32) -> f32 {
    if now == target {
        return now;
    }
    let seconds = if target == 1.0 { HAND_CHASE_ATTACK } else { HAND_CHASE };
    let step = (target - now) * (dt / seconds);
    let next = now + step;
    if (step < 0.0 && next < target) || (step > 0.0 && next > target) { target } else { next }
}

/// How far the arms turn up (radians, about the view's right axis) against a view pitched
/// `pitch` up when they follow `follow` of it (UpdateArmRotation @fnv 0x00952290): the
/// original's correction acos(forward · flat) × (1 − follow), where `flat` is the view's
/// forward with its height dropped and not made unit again (so the angle is
/// acos(cos² pitch), not the pitch), against the pitch's sign. The camera takes the
/// correction back (playercharacter.cpp, the first-person camera: Camera1st's rotation ×
/// Pitch(−correction)), so only the arms lag the view.
fn arm_turn(pitch: f32, follow: f32) -> f32 {
    let c = pitch.cos();
    let angle = (c * c).clamp(-1.0, 1.0).acos() * (1.0 - follow);
    if pitch > 0.0 { -angle } else { angle }
}

/// The view's direction and up in the world when the first-person camera node is turned
/// by `turn` in the rig's space (+x right, +y ahead, +z up) from a view along `dir`.
/// PlayerCharacter's first-person camera (decomp fallout/ai/playercharacter.cpp, the
/// camera update beside UpdateArmRotation @fnv 0x00952290, used when not in dialogue,
/// MobileObject::IsInDialogueWithPlayer @fnv 0x00933840): the camera takes Camera1st's
/// world rotate, so a clip that turns the node turns the whole view.
pub fn turned_view(dir: Vec3, turn: Quat) -> (Vec3, Vec3) {
    let f = dir.normalize_or(Vec3::Y);
    let right = f.cross(Vec3::Z).normalize_or(Vec3::X);
    let up = right.cross(f);
    let world = |v: Vec3| right * v.x + f * v.y + up * v.z;
    (world(turn * Vec3::Y), world(turn * Vec3::Z))
}

/// Smootherstep: no speed and no jolt at 0 and at 1.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// The clips, in the order of the rig's placed copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    Aim = 0,
    Attack = 1,
    Reload = 2,
    Equip = 3,
    /// Down the sights (held L): the iron-sights hold and its attack.
    AimSights = 4,
    AttackSights = 5,
    /// Putting the weapon away.
    Unequip = 6,
    /// A melee weapon's left swing (a right one chains into it) and its power attack.
    AttackLeft = 7,
    AttackPower = 8,
    /// Opening clip (`…reload*start.kf`) of a round-by-round reload.
    ReloadOpen = 9,
}

/// The rig's clips by [`Pose`] in `firstperson.txt` and a weapon's `weapon/<id>.txt`, and
/// the clip each falls back on when missing.
const CLIP_KEYS: [(&str, &str, Option<&str>); 10] = [
    ("aim ", "fp_aim", None),
    ("attack ", "fp_attack", None),
    ("reload ", "fp_reload", None),
    ("equip ", "fp_equip", None),
    ("aim ", "fp_aimis", Some("fp_aim")),
    ("attack ", "fp_attackis", Some("fp_attack")),
    ("unequip ", "fp_unequip", Some("fp_equip")),
    ("attack ", "fp_attackleft", Some("fp_attack")),
    ("attack ", "fp_attackpower", Some("fp_attack")),
    ("reload ", "fp_reloadstart", Some("fp_reload")),
];

fn weapon_clip<'a>(clips: &'a std::collections::HashMap<String, String>, i: usize, default: &'a str) -> &'a str {
    let (_, key, fallback) = CLIP_KEYS[i];
    let find = |name: &str| clips.get(name).filter(|c| !c.is_empty()).map(String::as_str);
    find(key).or_else(|| fallback.and_then(find)).or_else(|| match i {
        0 => find("fp_aimis"),
        1 | 7 | 8 => find("fp_attackis"),
        _ => None,
    }).unwrap_or(default)
}

/// The models a weapon puts on the arms besides their own: the weapon itself and the hand
/// model worn over the arms (`fp_worn`, a fist weapon's).
fn hand_models(model: Option<&str>, clips: &std::collections::HashMap<String, String>) -> Vec<String> {
    model.map(str::to_string).into_iter().chain(clips.get("fp_worn").cloned()).collect()
}

fn local_point(point: [f32; 4], camera: Vec3, eye: Vec3, right: Vec3, forward: Vec3, up: Vec3) -> [f32; 4] {
    let delta = Vec3::new(point[0], point[1], point[2]) - camera;
    let at = eye + Vec3::new(delta.dot(right), delta.dot(forward), delta.dot(up));
    [at.x, at.y, at.z, point[3]]
}

pub struct FirstPersonRig {
    defaults: [String; 10],
    reverse_default: bool,
    set: ActorSet,
    len: [f32; 10],
    /// The unequip pose plays the equip clip backwards (the weapon has no unequip clip).
    unequip_reversed: bool,
    /// Whether the active weapon has a dedicated opening clip (`fp_reloadstart`) for round reloads.
    has_reload_open: bool,
    /// The weapon's model, and whether it is in the hand now.
    weapon: Option<String>,
    weapon_shown: bool,
    /// The held weapon's hand model worn over the arms (`fp_worn`).
    worn: Option<String>,
    pose: Pose,
    t: f32,
    /// True iron sights: the weapon's `##SightingNode` in its model's space and the share of
    /// the way the eye is to it (0 to 1).
    sighting: Option<Vec3>,
    share: f32,
    /// The arms' own field of view now, horizontal at 4:3 ([`Self::set_zoom`]).
    fov: f32,
    /// The share of the view's pitch the arms follow now ([`chase_follow`]); None before
    /// the first frame.
    follow: Option<f32>,
    /// Camera1st's turn in the rig's space, held for the frame by [`Self::hold_view_turn`]
    /// so the world and the arms are seen through the same view.
    view_turn: Quat,
}

impl FirstPersonRig {
    /// How much of it shows (a Stealth Boy's cloak): 1 draws it as it is.
    pub fn textures(&mut self, out: &mut Vec<(f32, usize)>) {
        self.set.textures_near(None, 0.0, out);
    }

    pub fn set_opacity(&mut self, o: f32) {
        self.set.opacity = if o < 1.0 { (0..self.set.placed.len()).map(|i| (i, o)).collect() } else { Default::default() };
    }

    /// Reads `actors/firstperson.txt` under the cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &Path) -> Result<FirstPersonRig, String> {
        let text = nvv_cooked::files::read_to_string(dir.join("actors").join("firstperson.txt")).map_err(|e| format!("actors/firstperson.txt (nvv-actors --firstperson): {e}"))?;
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
        let skeleton = field("skeleton ").ok_or("firstperson.txt: no skeleton")?;
        let model = field("model ").ok_or("firstperson.txt: no model")?;
        let aim = field("aim ").ok_or("firstperson.txt: no aim clip")?;
        let mut set = ActorSet::empty(r, dir)?;
        let unequip_reversed = field("unequip ").is_none();
        for (k, (clip, _, _)) in CLIP_KEYS.iter().enumerate() {
            // A missing unequip clip: the equip clip, played backwards.
            let clip: &str = if *clip == "unequip " && unequip_reversed { "equip " } else { clip };
            set.placed.push(Placed {
                form_id: 0xFFFF_FFFD,
                place: if k == 0 { PLACE } else { HIDDEN },
                pos: [0.0; 3],
                rot: [0.0; 3],
                scale: 1.0,
                skeleton: skeleton.clone(),
                model: model.clone(),
                anim: Some(field(clip).unwrap_or_else(|| aim.clone())),
                run: None,
                attack: None,
                health: 1,
                damage: 0,
                aggression: 0,
                aggro_radius: 0,
                name: "Player".into(),
            });
            set.states.push(ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 1.0, max_health: 1.0, clip: Clip::Idle, anim_t: 0.0, dead: false, fall: 0.0 });
            if let Some(w) = field("weapon ") {
                set.held.insert(k, w);
            }
        }
        set.preload(r);
        let len = std::array::from_fn(|i| set.clip_length(i, Clip::Idle).unwrap_or(1.0).max(0.05));
        let weapon = field("weapon ");
        let defaults = std::array::from_fn(|i| set.placed[i].anim.clone().unwrap_or_else(|| aim.clone()));
        Ok(FirstPersonRig { defaults, reverse_default: unequip_reversed, worn: None, set, len, unequip_reversed, has_reload_open: false, weapon_shown: weapon.is_some(), weapon, pose: Pose::Aim, t: 0.0, sighting: None, share: 0.0, fov: FOV_43, follow: None, view_turn: Quat::IDENTITY })
    }

    /// Whether arms model `model` still has to be read (not in this rig's set yet).
    pub fn arms_missing(&self, model: &str) -> bool {
        !self.set.missing_models(&[model.to_string()]).1.is_empty()
    }

    /// An arms model read on a worker ([`ActorSet::read_model_file`]): uploaded and kept, so
    /// [`Self::set_arms`] finds it in place instead of reading it on the main thread.
    pub fn take_arms_model(&mut self, r: &mut Renderer, model: &str, load: crate::actors::ModelRead) {
        self.set.take_model(r, model, load);
    }

    /// The arms drawn are another model (the player's skin, a new race or sex): its file name.
    pub fn set_arms(&mut self, r: &mut Renderer, model: &str) {
        for p in self.set.placed.iter_mut() {
            p.model = model.to_string();
        }
        self.dress();
        self.set.preload(r);
    }

    /// The held weapon's hand model over the arms (`fp_worn`: the knuckles, a fist
    /// weapon's gauntlet), a layer of every placed copy; none: the arms alone.
    fn dress(&mut self) {
        self.set.layers.clear();
        if let Some(w) = &self.worn {
            for (k, p) in self.set.placed.iter().enumerate() {
                self.set.layers.insert(k, crate::actors::Layers { models: vec![p.model.clone(), w.clone()], body: None, hands: None, tints: Vec::new() });
            }
        }
    }

    /// Holds another weapon: its model at the `Weapon` node and its clips (`fp_aim`,
    /// `fp_attack`, `fp_reload`, `fp_equip` from its `weapon/<id>.txt`; missing clips use
    /// this weapon’s alternatives or the initial rig, never the previous weapon).
    pub fn set_weapon(&mut self, r: &mut Renderer, model: Option<&str>, clips: &std::collections::HashMap<String, String>, sighting: Option<[f32; 3]>) {
        self.sighting = sighting.map(Vec3::from);
        self.has_reload_open = clips.contains_key("fp_reloadstart");
        // The sights' clips fall back on the hip ones when a weapon has none, the unequip
        // clip on the equip clip (played backwards).
        self.unequip_reversed = !clips.contains_key("fp_unequip")
            && (clips.contains_key("fp_equip") || self.reverse_default);
        for (i, default) in self.defaults.iter().enumerate() {
            self.set.placed[i].anim = Some(weapon_clip(clips, i, default).to_owned());
        }
        self.set.weapon_motion(r, model, clips, "fp");
        self.weapon = model.map(str::to_string);
        self.worn = clips.get("fp_worn").cloned();
        self.dress();
        self.set.forget_poses();
        let shown = self.weapon_shown;
        self.weapon_shown = !shown;
        self.show_weapon(shown);
        self.set.preload(r);
        // The weapon goes into the hand later (the equip clip's `Attach` key): read it now,
        // while the equip's read-ahead holds its files (`World::equip_frame`), not in the
        // frame it is first shown, where it held the frame 213 ms on the Vita
        // (cx-room-1221/duel-device.log 45.415 s, `body.gun`).
        for m in hand_models(model, clips) {
            self.set.preload_model(r, &m);
        }
        self.set.set_bone_rest_from_clip(0, "Weapon", clips.get("fp_equip").map(String::as_str));
        self.len = std::array::from_fn(|i| self.set.clip_length(i, Clip::Idle).unwrap_or(1.0).max(0.05));
    }

    /// The files [`Self::set_weapon`] reads for this weapon that are not in yet, as jobs for
    /// workers ([`crate::actors::FileJob::read`]); give the results to
    /// [`Self::take_weapon_files`] before `set_weapon`, which then reads nothing. The flash's
    /// model `muzzle` ([`Self::set_muzzle`]) with them: its pictures read at the swap held the
    /// Gauss rifle's frame 116 ms on the Vita (2026-12-25).
    pub fn weapon_jobs(&self, model: Option<&str>, clips: &std::collections::HashMap<String, String>, muzzle: Option<&str>) -> Vec<crate::actors::FileJob> {
        let mut names: Vec<String> = self.defaults.iter().enumerate().map(|(i, d)| weapon_clip(clips, i, d).to_owned()).collect();
        names.extend(clips.get("fp_equip").cloned());
        let mut models = hand_models(model, clips);
        models.extend(muzzle.map(str::to_string));
        self.set.weapon_jobs(model, clips, "fp", models, names)
    }

    /// Takes in the files read for [`Self::weapon_jobs`].
    pub fn take_weapon_files(&mut self, r: &mut Renderer, model: Option<&str>, clips: &std::collections::HashMap<String, String>, files: Vec<(crate::actors::FileJob, crate::actors::FileRead)>) {
        self.set.take_weapon_files(r, model, clips, "fp", files);
    }

    pub fn has_reload_open(&self) -> bool {
        self.has_reload_open
    }

    /// Puts the weapon's model in the hand or takes it out (the draw cycle's `Attach` and
    /// `Detach` moments, `nvv_game::weapon::Gun::in_hand`).
    pub fn show_weapon(&mut self, on: bool) {
        if on == self.weapon_shown {
            return;
        }
        self.weapon_shown = on;
        for k in 0..CLIP_KEYS.len() {
            match self.weapon.as_ref().filter(|_| on) {
                Some(m) => {
                    self.set.held.insert(k, m.clone());
                }
                None => {
                    self.set.held.remove(&k);
                }
            }
        }
    }

    /// Length of a clip in seconds.
    pub fn length(&self, p: Pose) -> f32 {
        self.len[p as usize]
    }

    /// Shows clip `p` at `t` seconds (clamped inside a one-off clip; the aim clip loops).
    pub fn set(&mut self, p: Pose, t: f32) {
        if matches!(p, Pose::ReloadOpen | Pose::Reload) {
            // ReloadStart and the repeating insert are distinct clips. The
            // latter rewinds at the ammo key, before its closing frames.
            let restart = self.pose != p || t + 0.001 < self.t;
            self.set.reload_transition(self.pose as usize, p as usize, restart, t);
        }
        self.pose = p;
        let len = self.len[p as usize];
        self.t = if p == Pose::Aim || p == Pose::AimSights { t } else { t.clamp(0.0, len - 0.001) };
        // The equip clip standing in for a missing unequip clip runs backwards.
        if p == Pose::Unequip && self.unequip_reversed {
            self.t = (len - 0.001 - self.t).max(0.0);
        }
        for (i, pl) in self.set.placed.iter_mut().enumerate() {
            pl.place = if i == p as usize { PLACE } else { HIDDEN };
        }
        self.set.states[p as usize].anim_t = self.t;
    }

    /// One frame of the arms following the view's pitch (UpdateArmRotation @fnv
    /// 0x00952290): wholly while a draw, holster, shot or reload clip plays (the original's
    /// animation group types 24 to 168) or down the sights (`aiming`), else
    /// `fFirstPersonHandFollowMult`; chased over `dt` seconds. Call after [`Self::set`].
    pub fn follow_view(&mut self, dt: f32, aiming: bool) {
        let whole = aiming || self.pose != Pose::Aim;
        let target = if whole { 1.0 } else { HAND_FOLLOW };
        self.follow = Some(match self.follow {
            Some(now) => chase_follow(now, target, dt.max(0.0)),
            None => target,
        });
    }

    /// Holds Camera1st's turn in the clip shown for this frame and returns the world view's
    /// direction and up for a view along `dir` ([`turned_view`]); the arms are drawn
    /// through the same turn.
    pub fn hold_view_turn(&mut self, dir: Vec3) -> (Vec3, Vec3) {
        let i = self.pose as usize;
        self.view_turn = self.set.bone_world(i, "Camera1st").map_or(Quat::IDENTITY, |m| m.to_scale_rotation_translation().1.normalize());
        turned_view(dir, self.view_turn)
    }

    /// No turn of the view (the arms are not drawn this frame).
    pub fn clear_view_turn(&mut self) {
        self.view_turn = Quat::IDENTITY;
    }

    /// How far the gun is up on the eye down the sights (0 the clip's own pose, 1 the
    /// sights on the eye), eased here.
    pub fn set_sights(&mut self, share: f32) {
        self.share = share.clamp(0.0, 1.0);
    }

    /// The weapon's muzzle flash (model and place under its weapon node), shown while
    /// `on`; read now so the first shot does not wait for it.
    pub fn set_muzzle(&mut self, r: &mut Renderer, muzzle: Option<(String, Mat4)>) {
        self.set.attached.clear();
        if let Some((m, local)) = muzzle {
            self.set.preload_model(r, &m);
            for i in 0..self.set.placed.len() {
                self.set.attached.insert(i, vec![(m.clone(), local)]);
            }
        }
    }

    pub fn flash(&mut self, on: bool) {
        self.set.attached_on = on;
    }

    /// Whether the weapon in hand has a sighting node (true iron sights).
    pub fn has_sights(&self) -> bool {
        self.sighting.is_some()
    }

    /// True iron sights as the original has them: while the arms are drawn the camera stands
    /// at the weapon's `##SightingNode` (Main::DrawWorld_MTSetup1stPerson @fnv 0x00874c10,
    /// decomp fallout/misc/main.cpp), keeping its own turn; the gun is neither turned nor
    /// pushed away. This is that place, a share of the way there from the camera `cam`.
    fn sights_eye(&mut self, cam: Vec3) -> Vec3 {
        let Some(s) = self.sighting.filter(|_| self.share > 0.0) else { return cam };
        match self.set.bone_world(self.pose as usize, "Weapon") {
            Some(w) => cam.lerp(w.transform_point3(s), ease(self.share)),
            None => cam,
        }
    }

    /// How far the view is down the sights (0 to 1) of a weapon with this Sight FOV, for the
    /// arms' own field of view ([`arms_view`]).
    pub fn set_zoom(&mut self, sight_fov: f32, aim: f32) {
        self.fov = arms_view(sight_fov, aim);
    }

    /// Draws the arms over what is on screen (their own depth), `width` × `height` pixels,
    /// for a view looking along `dir` (z up) lit by `light`; `offset` moves them in the
    /// view's (right, up, forward) units (the walking sway).
    pub fn draw(&mut self, r: &mut Renderer, width: f32, height: f32, dir: Vec3, light: &Lighting, offset: Vec3) {
        self.draw_at(r, width, height, dir, Vec3::ZERO, light, offset);
    }

    /// The point light is in world space, the weapon is in camera space.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_at(&mut self, r: &mut Renderer, width: f32, height: f32, dir: Vec3, camera: Vec3, light: &Lighting, offset: Vec3) {
        let i = self.pose as usize;
        let Some(cam) = self.set.bone_world(i, "Camera1st").map(|m| m.transform_point3(Vec3::ZERO)) else { return };
        // Down the sights the eye goes to the gun's sighting point (the rig sits at the
        // origin: its model space is the world's). The sway moves the gun and that point
        // alike, so the less the nearer the eye is to it.
        let offset = if self.sighting.is_some() { offset * (1.0 - ease(self.share)) } else { offset };
        let cam = self.sights_eye(cam);
        let mut adjust = None;
        // The arms lag the view's pitch, turned about `Bip01 Looking` (UpdateArmRotation
        // @fnv 0x00952290 sets that node's rotation); the camera, a child of the node, is
        // carried along in place and keeps the view's own direction.
        let turn = arm_turn(dir.normalize_or(Vec3::Y).z.clamp(-1.0, 1.0).asin(), self.follow.unwrap_or(1.0));
        let mut cam = cam;
        if turn != 0.0 {
            if let Some(pivot) = self.set.bone_world(i, "Bip01 Looking").map(|m| m.transform_point3(Vec3::ZERO)) {
                let lag = Mat4::from_translation(pivot) * Mat4::from_rotation_x(turn) * Mat4::from_translation(-pivot);
                cam = lag.transform_point3(cam);
                adjust = Some(lag);
            }
        }
        self.set.adjust.clear();
        if let Some(a) = adjust {
            self.set.adjust.insert(i, a);
        }
        // The rig looks along +y with +x to its right; the camera sits the other way round
        // of the offset, which moves the arms.
        let eye = cam - Vec3::new(offset.x, offset.z, offset.y);
        let vfov = 2.0 * ((self.fov.to_radians() * 0.5).tan() * 0.75).atan();
        // Seen along Camera1st's turn, as the world is (`hold_view_turn`).
        let vp = Mat4::perspective_rh_gl(vfov, width / height, 1.0, 2000.0) * Mat4::look_at_rh(eye, eye + self.view_turn * Vec3::Y * 50.0, self.view_turn * Vec3::Z);
        // The world's sun direction in the rig's space (+x right, +y ahead, +z up).
        let f = dir.normalize_or(Vec3::Y);
        let right = f.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = right.cross(f);
        let s = light.sun_dir;
        let mut l = light.clone();
        l.sun_dir = Vec3::new(s.dot(right), s.dot(f), s.dot(up)).normalize_or(Vec3::Z);
        // Preserve the peak light on hands and weapon, with more shape in flat light.
        let relief = (l.ambient * 0.12).min(l.sun_col * 0.35);
        l.ambient -= relief;
        l.sun_col += relief;
        l.fog_near = 100000.0;
        l.fog_far = 200000.0;
        l.haze = crate::NO_HAZE;
        // Preserve lamp, muzzle and blast distance for shader attenuation.
        if l.point[3] > 0.0 {
            l.point = local_point(l.point, camera, eye, right, f, up);
        }
        r.begin_overlay();
        self.set.draw(r, PLACE, &vp, &[Vec4::ZERO; 6], eye, &l, 0.0, &|_| {});
        r.end();
    }

    /// The camera, the weapon node and the right hand in the rig's space in the clip shown
    /// (for checks on the PC).
    pub fn points(&mut self) -> Option<[Vec3; 3]> {
        let i = self.pose as usize;
        let at = |m: Mat4| m.transform_point3(Vec3::ZERO);
        Some([at(self.set.bone_world(i, "Camera1st")?), at(self.set.bone_world(i, "Weapon")?), at(self.set.bone_world(i, "Bip01 R Hand")?)])
    }

    pub fn triangles(&self) -> u64 {
        self.set.stats.triangles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guns_view_narrows_as_the_worlds_does() {
        // The 9mm Pistol's Sight FOV 65: 65 / 75 of 55. A throwing spear's 1 zooms nothing.
        assert!((arms_view(65.0, 1.0) - 55.0 * 65.0 / 75.0).abs() < 1e-4);
        assert_eq!(arms_view(65.0, 0.0), 55.0);
        assert_eq!((arms_view(1.0, 1.0), sight_view(1.0), sight_view(0.0)), (55.0, 75.0, 75.0));
    }

    #[test]
    fn gun_light_keeps_distance_direction_and_radius() {
        let eye = Vec3::new(1.0, 2.0, 3.0);
        let cam = Vec3::new(900.0, 800.0, 700.0);
        let p = local_point([1200.0, 400.0, 700.0, 450.0], cam, eye, -Vec3::Y, Vec3::X, Vec3::Z);
        assert_eq!(p, [401.0, 302.0, 3.0, 450.0]);
        assert_eq!(local_point([900.0, 800.0, 670.0, 80.0], cam, eye, Vec3::X, Vec3::Y, Vec3::Z), [1.0, 2.0, -27.0, 80.0]);
    }

    #[test]
    fn camera1st_turns_the_world_view_as_the_original_camera_does() {
        let dir = Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(turned_view(dir, Quat::IDENTITY), (Vec3::Y, Vec3::Z));
        // The Cowboy Repeater's reload (2hrreloadz.kf) holds Camera1st turned 6.62 degrees
        // about (-0.85, 0.03, -0.52) in the rig's space: the view turns by as much, the
        // same way in the world for any heading.
        let q = Quat::from_axis_angle(Vec3::new(-0.85, 0.03, -0.52).normalize(), 6.62f32.to_radians());
        for yaw in [0.0f32, 1.0, 2.5, -2.0] {
            let d = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
            let (f, up) = turned_view(d, q);
            assert!((f.angle_between(d).to_degrees() - (q * Vec3::Y).angle_between(Vec3::Y).to_degrees()).abs() < 1e-3);
            assert!(f.dot(up).abs() < 1e-5);
            // Down and to the right, as in the rig (x right, z up).
            let right = d.cross(Vec3::Z);
            assert!(f.z < 0.0 && f.dot(right) > 0.0, "{f}");
        }
        // A pitched view keeps the turn about its own axes.
        let d = Vec3::new(0.0, 30f32.to_radians().cos(), 30f32.to_radians().sin());
        let down = Quat::from_rotation_x(-0.1);
        let (f, _) = turned_view(d, down);
        assert!((f.z.asin() - (30f32.to_radians() - 0.1)).abs() < 1e-5);
    }

    #[test]
    fn the_hands_chase_the_view_as_update_arm_rotation_does() {
        let dt = 1.0 / 30.0;
        // Back to the hip: (0.85 - 1) × (dt / 2.0) a frame.
        let a = chase_follow(1.0, HAND_FOLLOW, dt);
        assert!((a - (1.0 - 0.15 * dt / 2.0)).abs() < 1e-6, "{a}");
        // A shot: (1 - 0.85) × (dt / 0.05), two thirds of the way in a frame, then a third.
        let b = chase_follow(HAND_FOLLOW, 1.0, dt);
        assert!((b - 0.95).abs() < 1e-5, "{b}");
        let c = chase_follow(b, 1.0, dt);
        assert!((c - (0.95 + 0.05 * dt / 0.05)).abs() < 1e-5, "{c}");
        // Never past the target: a long frame lands on it.
        assert_eq!(chase_follow(HAND_FOLLOW, 1.0, 0.1), 1.0);
        assert_eq!(chase_follow(1.0, HAND_FOLLOW, 5.0), HAND_FOLLOW);
        assert_eq!(chase_follow(HAND_FOLLOW, HAND_FOLLOW, dt), HAND_FOLLOW);
    }

    #[test]
    fn the_arms_lag_the_pitch_by_the_originals_correction() {
        // 30 degrees up at the hip: acos(cos² 30°) = 41.41°, × 0.15 = 6.21° down against it.
        let up = arm_turn(30f32.to_radians(), HAND_FOLLOW).to_degrees();
        assert!((up + 41.4096 * 0.15).abs() < 1e-3, "{up}");
        // Looking down the arms turn up by as much; level, wholly following: none.
        let down = arm_turn(-30f32.to_radians(), HAND_FOLLOW).to_degrees();
        assert!((down - 41.4096 * 0.15).abs() < 1e-3, "{down}");
        assert_eq!(arm_turn(0.0, HAND_FOLLOW), 0.0);
        assert_eq!(arm_turn(0.7, 1.0).abs(), 0.0);
    }

    #[test]
    fn a_weapon_change_reads_the_gun_and_the_worn_hands_before_they_are_shown() {
        let none = std::collections::HashMap::new();
        assert_eq!(hand_models(Some("gun.nvm"), &none), ["gun.nvm"]);
        let fist = std::collections::HashMap::from([("fp_worn".to_string(), "knuckles.nvm".to_string())]);
        assert_eq!(hand_models(Some("fist.nvm"), &fist), ["fist.nvm", "knuckles.nvm"]);
        assert!(hand_models(None, &none).is_empty());
    }

    #[test]
    fn sparse_weapon_uses_its_own_actions_then_rig_defaults() {
        let clips = std::collections::HashMap::from([
            ("fp_attackis".into(), "shot".into()), ("fp_equip".into(), "draw".into()),
        ]);
        assert_eq!(weapon_clip(&clips, Pose::Attack as usize, "default"), "shot");
        assert_eq!(weapon_clip(&clips, Pose::Unequip as usize, "default"), "draw");
        assert_eq!(weapon_clip(&clips, Pose::Reload as usize, "reload"), "reload");
    }
}
