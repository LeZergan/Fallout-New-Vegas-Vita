//! The player's body for the third-person view (cooked by `nvv-actors --firstperson`,
//! `actors/player.txt`): the player's appearance with the weapon at its `Weapon` node,
//! standing or moving in one of four directions walking or running, the weapon type's aim
//! laid over the upper body (or its attack or reload while they play).

use crate::actors::{ActorSet, ActorState, Clip};
use crate::{Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::actors::Placed;
use nvv_cooked::interiors::Place;
use std::collections::HashMap;
use std::path::Path;

const PLACE: Place = Place::Interior(0xFFFF_FFFB);
pub(crate) const PLAYER_BODY_REF: u32 = 0xFFFF_FFFB;
const BASES: [&str; 21] = [
    "idle", "forward", "fastforward", "backward", "left", "right", "sneakidle",
    "sneakforward", "sneakbackward", "sneakleft", "sneakright", "fastbackward", "fastleft",
    "fastright", "jump", "land", "swimidle", "swimforward", "swimbackward", "swimleft", "swimright",
];

/// What the legs do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Legs {
    Idle = 0,
    Forward = 1,
    FastForward = 2,
    Backward = 3,
    Left = 4,
    Right = 5,
    /// Crouched (sneaking).
    SneakIdle = 6,
    SneakForward = 7,
    SneakBackward = 8,
    SneakLeft = 9,
    SneakRight = 10,
    FastBackward,
    FastLeft,
    FastRight,
    Jump,
    Land,
    SwimIdle,
    SwimForward,
    SwimBackward,
    SwimLeft,
    SwimRight,
    Furniture,
}

#[derive(Default)]
pub struct Locomotion {
    air: f32,
    landing: f32,
}

impl Locomotion {
    /// Forward and right are actual body movement in units per second, including VATS runs.
    pub fn step(&mut self, movement: [f32; 2], grounded: bool, swimming: bool, sneak: bool, running_speed: f32, seconds: f32) -> Legs {
        use Legs::*;
        let [forward, right] = movement;
        let speed = forward.hypot(right);
        let direction = if forward.abs() >= right.abs() { usize::from(forward < 0.0) } else { 2 + usize::from(right > 0.0) };
        if swimming {
            self.air = 0.0;
            self.landing = 0.0;
            return if speed < 15.0 { SwimIdle } else { [SwimForward, SwimBackward, SwimLeft, SwimRight][direction] };
        }
        if !grounded {
            self.air += seconds;
            self.landing = 0.0;
            return Jump;
        }
        if std::mem::take(&mut self.air) >= 0.35 {
            self.landing = 0.35;
        }
        if self.landing > 0.0 {
            self.landing -= seconds;
            return Land;
        }
        if speed < 20.0 {
            if sneak { SneakIdle } else { Idle }
        } else if sneak {
            [SneakForward, SneakBackward, SneakLeft, SneakRight][direction]
        } else if speed >= running_speed {
            [FastForward, FastBackward, FastLeft, FastRight][direction]
        } else {
            [Forward, Backward, Left, Right][direction]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attack {
    Standard,
    Left,
    Power,
}

impl Legs {
    pub fn sneaking(self) -> bool {
        (6..=10).contains(&(self as usize))
    }
}

/// The view's pitch (radians) the up and down aim clips stand for [design: the clips aim
/// about this far up and down].
const AIM_PITCH_FULL: f32 = 1.0;

/// What the arms do over them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arms {
    /// Holding the weapon out, with the camera's pitch in radians.
    Aim(f32),
    Attack(Attack, f32),
    Melee(Attack, f32),
    Throw(f32, bool),
    Equip(f32, bool),
    Holster(f32, bool),
    ReloadOpen(f32),
    /// The reload's progress (`0..1`).
    Reload(f32),
    /// Nothing over the legs (the weapon away).
    None,
}

pub struct PlayerBody {
    set: ActorSet,
    base: Vec<Option<String>>,
    armed: Vec<Option<String>>,
    furniture: Option<String>,
    /// The furniture clip's time when set from outside (getting on or off).
    held_t: Option<f32>,
    defaults: HashMap<&'static str, TimedClip>,
    actions: HashMap<&'static str, TimedClip>,
    weapon: Option<String>,
    /// The skeleton's limping walk and run (`actors/hurt.txt`), when cooked.
    hurt: nvv_cooked::actors::HurtClips,
    /// On a crippled leg ([`PlayerBody::set_limping`]).
    limping: bool,
    legs: Legs,
    sights: bool,
    t: f32,
    /// The weapon type and where it hangs while put away.
    holster: (String, Option<(String, [f32; 3], [f32; 4])>),
    clock: f32,
}

#[derive(Clone)]
struct TimedClip {
    name: String,
    length: f32,
}

const ACTIONS: &[&str] = &[
    "aim", "aimup", "aimdown", "sneakaim", "attack", "attackleft", "attackpower",
    "reload", "reloadstart", "equip", "unequip", "aimis", "aimisup", "aimisdown", "attackis",
];

impl PlayerBody {
    /// Whether it holds its gun up to the eye (aiming down the sights: the `AimIS` clips).
    pub fn set_sights(&mut self, on: bool) {
        self.sights = on;
    }

    /// How much of it shows (a Stealth Boy's cloak): 1 draws it as it is.
    pub fn textures(&mut self, out: &mut Vec<(f32, usize)>) {
        self.set.textures_near(None, 0.0, out);
    }

    pub fn set_opacity(&mut self, o: f32) {
        self.set.opacity = if o < 1.0 { HashMap::from([(0, o)]) } else { HashMap::new() };
    }

    /// Reads `actors/player.txt` under the cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &Path) -> Result<PlayerBody, String> {
        let text = nvv_cooked::files::read_to_string(dir.join("actors").join("player.txt")).map_err(|e| format!("actors/player.txt (nvv-actors --firstperson): {e}"))?;
        let extra = nvv_cooked::files::read_to_string(dir.join("actors/player_locomotion.txt")).unwrap_or_default();
        let field = |k: &str| extra.lines().chain(text.lines()).filter_map(|l| l.split_once(' '))
            .find_map(|(key, value)| (key == k).then(|| value.trim().to_string()));
        let skeleton = field("skeleton").ok_or("player.txt: no skeleton")?;
        let model = field("model").ok_or("player.txt: no model")?;
        let idle = field("idle").ok_or("player.txt: no idle clip")?;
        let scale = field("scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
        let mut set = ActorSet::empty(r, dir)?;
        set.placed.push(Placed {
            form_id: PLAYER_BODY_REF, place: PLACE, pos: [0.0; 3], rot: [0.0; 3], scale, skeleton, model,
            anim: Some(idle), run: None, attack: None, health: 1, damage: 0, aggression: 0,
            aggro_radius: 0, name: "Player".into(),
        });
        set.states.push(ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 1.0, max_health: 1.0, clip: Clip::Idle, anim_t: 0.0, dead: false, fall: 0.0 });
        let base: Vec<_> = BASES.iter().map(|key| field(key).filter(|name| set.preload_clip(name).is_some())).collect();
        set.preload(r);
        let defaults: HashMap<_, _> = ACTIONS.iter().filter_map(|&key| {
            let name = field(key)?;
            let length = set.preload_clip(&name)?;
            Some((key, TimedClip { name, length }))
        }).collect();
        let weapon = field("weapon");
        // The limping clips of the player's skeleton (NVForever docs/spec-notes/actors.md
        // §8.11: one crippled leg is enough, for the player as for NPCs).
        let hurt = nvv_cooked::actors::read_hurt(&nvv_cooked::files::read_to_string(dir.join("actors/hurt.txt")).unwrap_or_default())
            .remove(&set.placed[0].skeleton)
            .map(|h| nvv_cooked::actors::HurtClips { walk: h.walk.filter(|c| set.preload_clip(c).is_some()), run: h.run.filter(|c| set.preload_clip(c).is_some()) })
            .unwrap_or(nvv_cooked::actors::HurtClips { walk: None, run: None });
        set.preload(r);
        Ok(Self { set, base, armed: vec![None; BASES.len()], furniture: None, held_t: None, actions: defaults.clone(), defaults, weapon, hurt, limping: false, legs: Legs::Idle, sights: false, t: 0.0, clock: 0.0, holster: (String::new(), None) })
    }

    /// Where a weapon of type `prefix` hangs on the body while it is put away (the bone, the
    /// place and the turn there; `nvv_game::carry`). Without one it is not shown then.
    pub fn set_holster(&mut self, prefix: &str, place: Option<(&str, [f32; 3], [f32; 4])>) {
        if self.holster.0 != prefix {
            self.holster = (prefix.to_string(), place.map(|(b, p, q)| (b.to_string(), p, q)));
        }
    }

    /// Holds another weapon: its model and its body clips (`tp_forward` … `tp_right` for
    /// the legs, `tp_aim`, `tp_attack`, `tp_reload` laid over; a missing one keeps the one
    /// before). Reads them now.
    pub fn set_weapon(&mut self, r: &mut Renderer, model: Option<&str>, clips: &std::collections::HashMap<String, String>) {
        self.armed = BASES.iter().map(|key| clips.get(&format!("tp_{key}")).filter(|name| self.set.preload_clip(name).is_some()).cloned()).collect();
        self.actions = ACTIONS.iter().filter_map(|&key| {
            let name = clips.get(&format!("tp_{key}"))?.clone();
            let length = self.set.preload_clip(&name)?;
            Some((key, TimedClip { name, length }))
        }).collect();
        if self.actions.is_empty() && model.is_some() && clips.is_empty() {
            self.actions.clone_from(&self.defaults);
        }
        self.set.weapon_motion(r, model, clips, "tp");
        self.weapon = model.map(str::to_string);
        self.set.held.remove(&0);
        if let Some(model) = &self.weapon {
            self.set.held.insert(0, model.clone());
        }
        self.set.forget_poses();
        self.set.preload(r);
        let equip = clips.get("tp_equip").or_else(|| clips.get("fp_equip")).map(String::as_str);
        self.set.set_bone_rest_from_clip(0, "Weapon", equip);
    }

    /// The files [`Self::set_weapon`] reads for this weapon that are not in yet (its clips,
    /// the weapon held), as jobs for workers ([`crate::actors::FileJob::read`]); give the
    /// results to [`Self::take_weapon_files`] before `set_weapon`, which then reads nothing.
    pub fn weapon_jobs(&self, model: Option<&str>, clips: &HashMap<String, String>) -> Vec<crate::actors::FileJob> {
        let mut names: Vec<String> = BASES.iter().chain(ACTIONS).filter_map(|key| clips.get(&format!("tp_{key}")).cloned()).collect();
        names.extend(clips.get("tp_equip").or_else(|| clips.get("fp_equip")).cloned());
        self.set.weapon_jobs(model, clips, "tp", model.map(str::to_string).into_iter().collect(), names)
    }

    /// Takes in the files read for [`Self::weapon_jobs`].
    pub fn take_weapon_files(&mut self, r: &mut Renderer, model: Option<&str>, clips: &HashMap<String, String>, files: Vec<(crate::actors::FileJob, crate::actors::FileRead)>) {
        self.set.take_weapon_files(r, model, clips, "tp", files);
    }

    /// The body's skeleton (cooked file name).
    pub fn skeleton(&self) -> &str {
        &self.set.placed[0].skeleton
    }

    pub fn attack_duration(&self) -> f32 {
        self.actions.get("attack").map_or(1.0, |c| c.length.max(0.05))
    }

    /// The set the body is drawn from (an idle laid over it, what is cut from it).
    pub fn set_mut(&mut self) -> &mut ActorSet {
        &mut self.set
    }

    /// Draws the body from these layers (the player's own look, the Reflectron's pick, the
    /// armour worn), or from its cooked model with None.
    pub fn set_layers(&mut self, layers: Option<crate::actors::Layers>) {
        for i in 0..self.set.placed.len() {
            match &layers {
                Some(l) => {
                    self.set.layers.insert(i, l.clone());
                }
                None => {
                    self.set.layers.remove(&i);
                }
            }
        }
    }

    /// Whether it is drawn from layers.
    pub fn layered(&self) -> bool {
        !self.set.layers.is_empty()
    }

    /// The loop the body plays on furniture (`Legs::Furniture`), read now; None when it gets
    /// up.
    pub fn set_furniture(&mut self, clip: Option<&str>) {
        let clip = clip.filter(|c| self.set.preload_clip(c).is_some()).map(str::to_string);
        if clip != self.furniture {
            self.t = 0.0;
            // Getting on, the loop and getting off play in frames of their own: cut, not
            // blended (NVForever furniture.md §7); from standing it blends in.
            if clip.is_some() && self.furniture.is_some() {
                self.set.cut(0);
            }
        }
        self.furniture = clip;
    }

    /// Holds the furniture clip at time `t` (getting on or off plays once, timed by the
    /// world); None lets it run (the loop).
    pub fn hold_time(&mut self, t: Option<f32>) {
        self.held_t = t;
    }

    /// Moves the body to `feet` facing `yaw` (radians from +x, counter-clockwise), the legs
    /// doing `legs` (their clip moved on by `dt`), the arms `arms`.
    /// On a crippled leg: forward it walks and runs on the skeleton's limping clips.
    pub fn set_limping(&mut self, on: bool) {
        self.limping = on;
    }

    pub fn update(&mut self, feet: Vec3, yaw: f32, legs: Legs, arms: Arms, dt: f32) {
        if legs != self.legs {
            // Off furniture: the body stands turned another way than the clip's frame, so
            // a blend would swing it round.
            if self.legs == Legs::Furniture {
                self.set.cut(0);
            }
            self.legs = legs;
            self.t = 0.0;
        }
        self.t += dt;
        if let Some(t) = self.held_t.filter(|_| legs == Legs::Furniture) {
            self.t = t;
        }
        self.clock += dt;
        let i = legs as usize;
        // Placements turn clockwise from north (+y).
        let rot_z = std::f32::consts::FRAC_PI_2 - yaw;
        let in_hand = match arms {
            Arms::None => false,
            Arms::Equip(_, hand) | Arms::Holster(_, hand) | Arms::Throw(_, hand) => hand,
            _ => true,
        };
        let limp = match legs {
            _ if !self.limping => None,
            Legs::Forward => self.hurt.walk.as_ref(),
            Legs::FastForward => self.hurt.run.as_ref().or(self.hurt.walk.as_ref()),
            _ => None,
        };
        let base = if legs == Legs::Furniture {
            self.furniture.as_ref()
        } else if limp.is_some() {
            limp
        } else {
            self.armed[i].as_ref().filter(|_| in_hand).or(self.base[i].as_ref()).or_else(|| self.base[match legs {
                Legs::FastBackward => Legs::Backward,
                Legs::FastLeft => Legs::Left,
                Legs::FastRight => Legs::Right,
                _ => Legs::Idle,
            } as usize].as_ref())
        };
        let placement = &mut self.set.placed[0];
        placement.pos = feet.to_array();
        if placement.anim.as_ref() != base {
            placement.anim = base.cloned();
        }
        let st = &mut self.set.states[0];
        st.pos = feet;
        st.rot_z = rot_z;
        st.anim_t = self.t;
        let (key, time, relative) = match arms {
            Arms::Aim(_) if legs.sneaking() => ("sneakaim", self.t, false),
            Arms::Aim(_) if self.sights => ("aimis", self.t, false),
            Arms::Aim(_) => ("aim", self.t, false),
            Arms::Attack(Attack::Standard, t) if self.sights && !legs.sneaking() => ("attackis", t, false),
            Arms::Attack(attack, t) | Arms::Melee(attack, t) => (match attack { Attack::Standard => "attack", Attack::Left => "attackleft", Attack::Power => "attackpower" }, t, false),
            Arms::Throw(t, _) => ("attack", t, false),
            Arms::Reload(k) => ("reload", k, true),
            Arms::ReloadOpen(k) => ("reloadstart", k, true),
            Arms::Equip(k, _) => ("equip", k, true),
            Arms::Holster(k, _) => ("unequip", k, true),
            Arms::None => ("", 0.0, false),
        };
        let fallback = match key {
            "attackleft" | "attackpower" | "attackis" => "attack",
            "reloadstart" => "reload",
            "" => "",
            _ if in_hand => "aim",
            _ => "",
        };
        let over = self.actions.get(key).or_else(|| self.actions.get(fallback)).map(|c| {
            let t = if relative { time * c.length } else { time };
            let t = if key.ends_with("aim") || key.starts_with("aim") { t } else { t.min((c.length - 0.001).max(0.0)) };
            (c.name.clone(), t)
        });
        // Put away, it hangs from its holster (as people's do); a gauntlet sits on the
        // forearm either way [NVForever docs/spec-notes/actors.md §9.2].
        self.set.away.remove(&0);
        if !in_hand || self.holster.0 == "h2h" {
            if let Some((bone, place, turn)) = &self.holster.1 {
                self.set.put_away(0, bone, *place, *turn);
            }
        }
        if in_hand || self.set.away.contains_key(&0) {
            if let Some(model) = &self.weapon {
                self.set.held.entry(0).or_insert_with(|| model.clone());
            }
        } else {
            self.set.held.remove(&0);
        }
        if let Some(o) = over {
            self.set.overlay.insert(0, o);
        } else {
            self.set.overlay.remove(&0);
        }
        // Aiming up or down: the up or down aim laid over the level one as far as the view
        // is pitched, so the gun follows the view smoothly. Picking one of the three clips
        // at ±0.22 rad snapped the rifle between them frame after frame with the camera
        // near that pitch (the player's "gun shaking in hands", 2026-12-15).
        let tilt = match arms {
            Arms::Aim(pitch) if !legs.sneaking() && pitch.abs() > 0.01 => {
                let key = match (self.sights && self.actions.contains_key("aimis"), pitch > 0.0) {
                    (true, true) => "aimisup",
                    (true, false) => "aimisdown",
                    (false, true) => "aimup",
                    (false, false) => "aimdown",
                };
                self.actions.get(key).map(|c| (c.name.clone(), self.t.rem_euclid(c.length.max(0.001)), (pitch.abs() / AIM_PITCH_FULL).min(1.0)))
            }
            _ => None,
        };
        // The layer is the player's activation idle's too (`gameidles`): only an aim's own
        // is replaced or taken off.
        let aims: Vec<&str> = ["aimup", "aimdown", "aimisup", "aimisdown"].iter().filter_map(|k| self.actions.get(*k).map(|c| c.name.as_str())).collect();
        let free = self.set.idle_layer.get(&0).is_none_or(|(c, ..)| aims.contains(&c.as_str()));
        match tilt {
            Some(l) if free => {
                self.set.idle_layer.insert(0, l);
            }
            None if free => {
                self.set.idle_layer.remove(&0);
            }
            _ => {}
        }
        if matches!(arms, Arms::Throw(..) | Arms::Melee(..)) {
            self.set.overlay_whole.insert(0);
        } else {
            self.set.overlay_whole.remove(&0);
        }
    }

    /// The body's shadow (`ActorSet::cast_shadow`).
    pub fn cast_shadow(&mut self, r: &mut Renderer, light_at: &dyn Fn(Vec3) -> Vec3) -> Option<crate::shadows::View> {
        self.set.cast_shadow(r, 0, light_at)
    }

    /// Draws the body for the face menu: standing, without what the world has it do. The game
    /// waits while the menu is open, and an idle under way (the opening's waking up in bed)
    /// held the body lying out of the menu's window for as long.
    pub fn draw_portrait(&mut self, r: &mut Renderer, viewproj: &Mat4, planes: &[Vec4; 6], camera: Vec3, light: &Lighting) {
        let s = &mut self.set;
        let kept = (s.idle_layer.remove(&0), s.adjust.remove(&0), s.look_at.remove(&0), s.nod.remove(&0), s.ragdoll.remove(&0), s.opacity.remove(&0));
        // No blend into it or out of it.
        s.cut(0);
        self.draw(r, viewproj, planes, camera, light);
        let s = &mut self.set;
        fn back<T>(m: &mut HashMap<usize, T>, v: Option<T>) {
            if let Some(v) = v {
                m.insert(0, v);
            }
        }
        back(&mut s.idle_layer, kept.0);
        back(&mut s.adjust, kept.1);
        back(&mut s.look_at, kept.2);
        back(&mut s.nod, kept.3);
        back(&mut s.ragdoll, kept.4);
        back(&mut s.opacity, kept.5);
        s.cut(0);
    }

    /// Draws the body in the world.
    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, planes: &[Vec4; 6], camera: Vec3, light: &Lighting) {
        self.set.draw(r, PLACE, viewproj, planes, camera, light, self.clock, &|_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_selects_jump_landing_swim_and_real_movement() {
        let mut m = Locomotion::default();
        assert_eq!(m.step([220.0, 0.0], true, false, false, 180.0, 0.03), Legs::FastForward);
        assert_eq!(m.step([0.0, -210.0], true, false, false, 180.0, 0.03), Legs::FastLeft);
        for _ in 0..4 {
            assert_eq!(m.step([0.0; 2], false, false, false, 180.0, 0.1), Legs::Jump);
        }
        assert_eq!(m.step([60.0, 0.0], true, false, false, 180.0, 0.03), Legs::Land);
        assert_eq!(m.step([-50.0, 0.0], false, true, false, 180.0, 0.03), Legs::SwimBackward);
        assert_eq!(m.step([0.0; 2], true, false, true, 180.0, 0.03), Legs::SneakIdle);
    }
}
