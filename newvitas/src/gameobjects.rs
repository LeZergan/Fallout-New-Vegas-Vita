//! The objects that move in place (`actors/objects.txt`, `nvv-actors --objects`): doors
//! that open where they stand, activators that open and close, and the objects scripts
//! play animation groups on (`PlayGroup`: traps, harvestable plants, fans). NVForever's
//! rules say what to play (`Game::anims`: the groups asked, a door's open flag); this plays
//! it (`nvv_game::objanim`), draws them through the renderer (`ActorSet::animated`), plays
//! their sounds and gives the doors' leaves their collision (solid at rest, open or shut;
//! not while they swing: NVForever doors.md §2).

use crate::gamelayer::GameLayer;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::objects::{flags, Kind, Objects};
use nvv_game::objanim::{ObjAnims, Out, Start};
use nvv_render::actors::{ActorSet, AnimObject, SCENE_DISTANCE, SCENE_RADIUS};

/// How often the game's enabled state of the objects here is read again (seconds).
const ENABLED_EVERY: f32 = 0.5;
/// The objects within this of the camera are played and drawn (very big ones within
/// `SCENE_DISTANCE`), looked at again every NEAR_EVERY seconds.
const NEAR_REACH: f32 = 9000.0;
const NEAR_EVERY: f32 = 1.0;
/// Objects whose collision the player meets: within this many units of the feet (plus
/// the object's own size).
const SOLID_NEAR: f32 = 300.0;

pub struct ObjectDriver {
    pub objs: Objects,
    anims: ObjAnims,
    places: Vec<Option<Place>>,
    worlds: Vec<Mat4>,
    hidden: Vec<bool>,
    /// Each model: whether its sequences change its look (`actors/looks.txt`).
    neon: Vec<bool>,
    /// What the player's region shows from far off, at any distance and only then
    /// (`nvv_cooked::imposters`): every region's areas, and each such object's.
    areas: Vec<nvv_cooked::imposters::Area>,
    far: std::collections::HashMap<usize, Vec<usize>>,
    far_turn: usize,
    /// The place shown and the objects in it (their index in `ActorSet::animated` is
    /// their position here).
    shown: Option<Place>,
    /// The objects of the place shown, and those near the camera among them.
    in_place: Vec<usize>,
    here: Vec<usize>,
    near_in: f32,
    enabled_in: f32,
    /// Requests of objects in no cooked place, and of references that are not objects,
    /// counted for the log.
    pub elsewhere: usize,
    /// Where doors began to swing (`World::objects_frame` takes the shots' marks off them).
    pub swung: Vec<Vec3>,
    pub played: usize,
    /// The last group logged for each object (a script asking every frame is logged once).
    logged: std::collections::HashMap<u32, u16>,
}

impl ObjectDriver {
    pub fn load(dir: &std::path::Path) -> ObjectDriver {
        let objs = Objects::load(dir);
        let places = objs.objs.iter().map(|o| nvv_game::loose::parse_place(&o.place)).collect();
        let worlds = objs.objs.iter().map(|o| nvv_game::loose::placement(o.pos, o.rot, o.scale)).collect();
        let hidden = objs.objs.iter().map(|o| o.flags & flags::HIDDEN != 0).collect();
        let anims = ObjAnims::new(&objs);
        let looks = &nvv_render::actors::looks(dir).models;
        let neon = objs.models.iter().map(|m| looks.contains_key(&m.model)).collect();
        let areas = nvv_cooked::imposters::load_all(dir);
        let mut far: std::collections::HashMap<usize, Vec<usize>> = Default::default();
        for (k, a) in areas.iter().enumerate() {
            for i in a.own.iter().filter_map(|r| anims.index(*r)) {
                far.entry(i).or_default().push(k);
            }
        }
        ObjectDriver { objs, anims, places, worlds, hidden, neon, areas, far, far_turn: 0, shown: None, in_place: Vec::new(), here: Vec::new(), near_in: 0.0, enabled_in: 0.0, elsewhere: 0, swung: Vec::new(), played: 0, logged: Default::default() }
    }

    /// A game was loaded: the objects here are shown again as it has them (the doors at
    /// rest, the groups last asked at their end).
    pub fn reshow(&mut self) {
        self.shown = None;
    }

    /// Whether `r` is one of these objects (drawn here, not as a loose object).
    pub fn has(&self, r: u32) -> bool {
        self.anims.index(r).is_some()
    }

    /// The doors that open in place, for the activation pick: (reference, place, the point
    /// a look picks it by: its leaf's middle, low), and its name.
    pub fn doors(&self) -> Vec<(u32, Place, Vec3, String)> {
        self.objs
            .objs
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind == Kind::Door)
            .filter_map(|(i, o)| {
                let m = &self.objs.models[o.model];
                let c = Vec3::new((m.min[0] + m.max[0]) * 0.5, (m.min[1] + m.max[1]) * 0.5, m.min[2] + 40.0);
                let name = if o.name.is_empty() { "Door".to_string() } else { o.name.clone() };
                Some((o.form_id, self.places[i]?, self.worlds[i].transform_point3(c), name))
            })
            .collect()
    }

    /// The doors played now: (reference, the leaf's middle, whether it stands fully open).
    /// Ones the game hides are no door in anybody's way.
    pub fn leaves(&self) -> impl Iterator<Item = (u32, Vec3, bool)> + '_ {
        self.here.iter().filter(|&&i| self.objs.objs[i].kind == Kind::Door && !self.hidden[i]).map(|&i| {
            let o = &self.objs.objs[i];
            let m = &self.objs.models[o.model];
            let c = Vec3::new((m.min[0] + m.max[0]) * 0.5, (m.min[1] + m.max[1]) * 0.5, m.min[2] + 40.0);
            (o.form_id, self.worlds[i].transform_point3(c), self.anims.door_open(i))
        })
    }

    /// One frame: the game's requests, the doors' states, the clocks, the sounds, and what
    /// the renderer draws in `place`. Returns lines for the log.
    pub fn frame(&mut self, game: &mut GameLayer, place: Place, dt: f32, actors: &mut ActorSet, sound: &mut nvv_game::sound::GameSound, ear: Vec3, forward: Vec3) -> Vec<String> {
        let mut log = Vec::new();
        let mut out = Out::default();
        let entered = self.shown != Some(place);
        if entered {
            self.shown = Some(place);
            self.in_place = (0..self.objs.objs.len()).filter(|&i| self.places[i] == Some(place)).collect();
            self.here.clear();
            self.near_in = 0.0;
            self.enabled_in = 0.0;
            let doors = self.in_place.iter().filter(|&&i| self.objs.objs[i].kind == Kind::Door).count();
            if !self.in_place.is_empty() {
                log.push(format!("Objects that move here: {} ({doors} doors that open in place)", self.in_place.len()));
            }
        }
        // Those near the camera are the ones played and drawn (the Mojave holds 895: going
        // through all of them each frame cost the frame time, 2026-11-30); looked at again
        // every NEAR_EVERY.
        self.near_in -= dt;
        if self.near_in <= 0.0 {
            self.near_in = NEAR_EVERY;
            let near: Vec<usize> = self.in_place.iter().copied().filter(|&i| match self.far.get(&i) {
                Some(of) => of.iter().any(|&k| self.areas[k].holds(ear.x, ear.y)),
                None => self.worlds[i].w_axis.truncate().distance(ear) < self.reach(i),
            }).collect();
            if near != self.here {
                for &i in near.iter().filter(|i| !self.here.contains(i)) {
                    let r = self.objs.objs[i].form_id;
                    self.anims.states[i].door = None;
                    if self.objs.objs[i].kind != Kind::Door {
                        let asked = game.anim_asked(r);
                        self.anims.show_asked(&self.objs, i, asked.as_ref().map(|(g, n)| (*g, n.as_str())));
                    }
                }
                self.here = near;
                actors.animated = self
                    .here
                    .iter()
                    .map(|&i| {
                        let m = &self.objs.models[self.objs.objs[i].model];
                        AnimObject { place, world: self.worlds[i], skeleton: m.skeleton.clone(), model: m.model.clone(), clip: None, shown: !self.hidden[i], afar: self.far.contains_key(&i) }
                    })
                    .collect();
                self.enabled_in = 0.0;
            }
        }
        // Scripts of what the region shows from far off, one a frame (the frame's own runs
        // are of the loaded cells only).
        if !self.far.is_empty() && !self.here.is_empty() {
            self.far_turn = (self.far_turn + 1) % self.here.len();
            let i = self.here[self.far_turn];
            if self.far.contains_key(&i) {
                game.run_shown_far(self.objs.objs[i].form_id);
            }
        }
        // The groups scripts asked for.
        let (reqs, resets) = game.take_anim_requests();
        for r in resets {
            self.anims.reset(r);
        }
        for (r, group, name, flag) in reqs {
            let drawn = self.anims.index(r).is_some_and(|i| self.here.contains(&i));
            let known = match name.as_deref() {
                Some(n) => self.anims.request(&self.objs, r, group, n, Start::from_flag(flag), drawn, &mut out),
                None => false,
            };
            if known {
                self.played += 1;
                if drawn && self.logged.insert(r, group) != Some(group) {
                    let i = self.anims.index(r).unwrap_or(0);
                    log.push(format!("Object {} ({r:08X}) plays {}", self.label(i), name.as_deref().unwrap_or("?")));
                }
            } else {
                self.elsewhere += 1;
                out.playing.push((r, None));
            }
        }
        // The game shows and hides them.
        self.enabled_in -= dt;
        let check = self.enabled_in <= 0.0;
        if check {
            self.enabled_in = ENABLED_EVERY;
        }
        for (k, &i) in self.here.iter().enumerate() {
            let o = &self.objs.objs[i];
            if check && game.running() {
                self.hidden[i] = !game.ref_enabled(o.form_id);
            }
            if o.kind == Kind::Door {
                let open = game.ref_open(o.form_id, o.flags & flags::OPEN != 0);
                let was = self.anims.door_opens(i);
                let seen = self.anims.states[i].door.is_some();
                self.anims.door_state(&self.objs, i, open, &mut out);
                if seen && was != open {
                    self.swung.push(self.worlds[i].w_axis.truncate());
                    log.push(format!("Door {} ({:08X}) {}", self.label(i), o.form_id, if open { "opens" } else { "closes" }));
                }
            }
            self.anims.step(&self.objs, i, dt, &mut out);
            if let Some(a) = actors.animated.get_mut(k) {
                a.shown = !self.hidden[i];
                a.clip = self.anims.pose(&self.objs, i).map(|(c, t, clamp)| (c.to_string(), t, clamp));
            }
        }
        for (r, g) in out.playing {
            game.set_anim_playing(r, g);
        }
        for (r, n) in out.missing {
            game.anim_not_in_model(r, &n);
            log.push(format!("Object {r:08X} has no sequence {n}"));
        }
        for (i, s) in out.sounds {
            let at = self.worlds[i].w_axis.truncate();
            sound.scripted(s, Some(at), ear, forward);
        }
        log
    }

    /// Half the size of object `i`'s model as its file rests, and how far it is played from.
    fn size(&self, i: usize) -> f32 {
        let o = &self.objs.objs[i];
        let m = &self.objs.models[o.model];
        (Vec3::from(m.max) - Vec3::from(m.min)).length() * 0.5 * o.scale
    }

    fn reach(&self, i: usize) -> f32 {
        // Neon is seen as far as the houses it hangs on.
        // (No farther: a reference is only there while its cell is loaded, persistent or not,
        // TESWorldSpace::AssignPersistentRefsToCell @fnv 0x00588150.)
        if self.size(i) >= SCENE_RADIUS || self.neon[self.objs.objs[i].model] { SCENE_DISTANCE } else { NEAR_REACH }
    }

    fn label(&self, i: usize) -> String {
        let o = &self.objs.objs[i];
        if o.name.is_empty() {
            format!("{:08X}", o.base)
        } else {
            o.name.clone()
        }
    }

    /// The boxes of the solid parts of the door `r` as they stand now, for the activation
    /// pick: the original's looks for the collision, which goes along with the leaves
    /// (ViewCaster::FindActivateREFR @fnv 0x00631d60), so an open door is not in the way of
    /// what stands behind it (the Lucky 38's two doors). None when it is not read in yet.
    pub fn leaf_shapes(&self, actors: &mut ActorSet, r: u32) -> Option<Vec<nvv_game::pick::Shape>> {
        let k = self.here.iter().position(|&i| self.objs.objs[i].form_id == r)?;
        let m = &self.objs.models[self.objs.objs[self.here[k]].model];
        if m.colls.is_empty() {
            // No collision (the plants to harvest): the original's pick tests what is drawn of
            // it (ViewCaster::FindActivateREFR, as above: PickDistance on its nodes). Its base's
            // bounds are no measure: the broc flower stands 130 high and has none.
            let w = self.worlds[self.here[k]];
            let (lo, hi) = (Vec3::from(m.min), Vec3::from(m.max));
            if (hi - lo).max_element() < 1.0 {
                return None;
            }
            let axes = [w.x_axis.truncate(), w.y_axis.truncate(), w.z_axis.truncate()];
            let long = Vec3::new(axes[0].length(), axes[1].length(), axes[2].length());
            return Some(vec![nvv_game::pick::Shape {
                centre: w.transform_point3((lo + hi) * 0.5),
                axes: axes.map(|a| a.normalize_or_zero()),
                half: ((hi - lo) * 0.5 * long).max(Vec3::splat(1.0)),
            }]);
        }
        let bones = actors.object_bones(k)?;
        let boxes: Vec<_> = m
            .colls
            .iter()
            .filter_map(|(b, tris)| {
                let w = bones.get(*b as usize)?;
                let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
                for v in tris.iter().flatten() {
                    (lo, hi) = (lo.min(Vec3::from(*v)), hi.max(Vec3::from(*v)));
                }
                if lo.x > hi.x {
                    return None;
                }
                let axes = [w.x_axis.truncate(), w.y_axis.truncate(), w.z_axis.truncate()];
                let long = Vec3::new(axes[0].length(), axes[1].length(), axes[2].length());
                Some(nvv_game::pick::Shape {
                    centre: w.transform_point3((lo + hi) * 0.5),
                    axes: axes.map(|a| a.normalize_or_zero()),
                    half: ((hi - lo) * 0.5 * long).max(Vec3::splat(1.0)),
                })
            })
            .collect();
        (!boxes.is_empty()).then_some(boxes)
    }

    /// The collision triangles of the objects near `feet` as they stand now (a swinging
    /// door's leaf left out), added to `out`.
    pub fn walls(&self, actors: &mut ActorSet, feet: Vec3, out: &mut Vec<[Vec3; 3]>) {
        for (k, &i) in self.here.iter().enumerate() {
            if self.hidden[i] {
                continue;
            }
            let o = &self.objs.objs[i];
            let m = &self.objs.models[o.model];
            if m.colls.is_empty() {
                continue;
            }
            // One its clip carried away from where its file rests is solid where it is now.
            let (centre, size) = actors.carried_to.get(&k).copied().unwrap_or_else(|| (self.worlds[i].transform_point3((Vec3::from(m.min) + Vec3::from(m.max)) * 0.5), self.size(i)));
            if centre.distance(feet) > SOLID_NEAR + size {
                continue;
            }
            let Some(bones) = actors.object_bones(k) else { continue };
            let loose = self.anims.loose_bones(&self.objs, i);
            for (b, tris) in &m.colls {
                if loose.contains(b) {
                    continue;
                }
                let Some(w) = bones.get(*b as usize) else { continue };
                for t in tris {
                    out.push(t.map(|v| w.transform_point3(Vec3::from(v))));
                }
            }
        }
    }
}
