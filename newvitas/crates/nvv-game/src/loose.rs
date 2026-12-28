//! The loose objects of the world (`actors/loose.txt`, `nvv_cooked::loose`): where each
//! is now, which are near the player, and which one a ray from the eye meets first.

use glam::{Mat3, Mat4, Quat, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::loose::{BodyShape, Row};
use nvv_ragdoll::loose::Form;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// How far from the eye a loose object can be taken or held, game units [NVForever
/// grab.md §3: the activation reach, 150].
pub const REACH: f32 = 150.0;
/// A held object is kept at least this far ahead of the eye [NVForever grab.md §3: 50].
pub const MIN_HOLD: f32 = 50.0;
/// Heaviest object picked up, and the weight from which the player walks while holding,
/// kg [NVForever grab.md §3: 100 and 25, for the plugins set neither setting].
pub const MAX_WEIGHT: f32 = 100.0;
pub const WALK_WEIGHT: f32 = 25.0;
/// Touches this near the screen's edges are thumbs holding the Vita, not gestures,
/// points [design].
pub const BEZEL: f32 = 24.0;
/// Width and height of an exterior grid cell, game units.
const CELL: f32 = 4096.0;

/// One loose object and where it is now (kept small: there are some 22,000).
#[derive(Clone, Debug)]
pub struct LooseObj {
    pub form_id: u32,
    pub base: u32,
    pub place: Place,
    /// Where it is now and how it is turned (moved by physics or scripts since it was
    /// cooked), and its scale.
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: f32,
    /// Indices into [`LooseSet::models`] and [`LooseSet::names`].
    pub model: u16,
    pub name: u16,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub item: bool,
    pub holdable: bool,
    pub disabled: bool,
    /// Shown and hidden by the game's Enable and Disable, never moved
    /// (`nvv_cooked::loose::toggled`).
    pub fixed: bool,
    /// Taken by the player (gone from the world).
    pub taken: bool,
}

impl LooseObj {
    /// Its world matrix now.
    pub fn pose(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(Vec3::splat(self.scale), self.rot, self.pos)
    }

    /// Puts it at world matrix `m` (uniform scale kept).
    pub fn set_pose(&mut self, m: &Mat4) {
        let (_, q, t) = m.to_scale_rotation_translation();
        if q.is_finite() && t.is_finite() {
            self.pos = t;
            self.rot = q.normalize();
        }
    }

    /// Its reference angles now (as the records and NVForever keep them).
    pub fn angles(&self) -> [f32; 3] {
        angles(Mat3::from_quat(self.rot))
    }

    /// Its box under `m`: the centre and the three half axes.
    fn box_at(&self, m: &Mat4) -> [Vec3; 4] {
        let h = self.half;
        [m.transform_point3(Vec3::from(self.centre)), m.transform_vector3(Vec3::X * h[0]), m.transform_vector3(Vec3::Y * h[1]), m.transform_vector3(Vec3::Z * h[2])]
    }

    /// Radius of its box at its scale.
    pub fn radius(&self) -> f32 {
        Vec3::from(self.half).length() * self.scale
    }

    /// Its box where it lies.
    pub fn shape(&self) -> crate::pick::Shape {
        crate::pick::Shape {
            centre: self.pos + self.rot * (Vec3::from(self.centre) * self.scale),
            axes: [self.rot * Vec3::X, self.rot * Vec3::Y, self.rot * Vec3::Z],
            half: Vec3::from(self.half) * self.scale,
        }
    }
}

/// Loose objects nearer the player's feet than this (across) are walked against
/// ([`LooseSet::solids_near`]), game units: the player moves at most 34 a frame.
pub const SOLID_NEAR: f32 = 160.0;
/// A fixed object (shown and hidden by the game) bigger than this across (half size, game
/// units) is not walked against: one box would not be its shape (a building's piece, a
/// wall with a gap) [design].
pub const FIXED_SOLID_MAX: f32 = 150.0;
/// A loose object whose box is at least this big across and up (half sizes, game units)
/// stands in the player's way; smaller ones (cans, books, tools) are kicked aside instead
/// [design: the original's character controller pushes every Havok object it meets; what
/// it walks against is the game's, unmeasured].
pub const SOLID_HALF: f32 = 8.0;
/// A loose object near the player as a box: its index, world centre and axes (each
/// scaled by its half size), mass, and whether it stands in the way.
#[derive(Clone, Copy, Debug)]
pub struct Solid {
    pub k: usize,
    pub centre: Vec3,
    pub axes: [Vec3; 3],
    pub mass: f32,
    pub solid: bool,
}

impl Solid {
    /// The box's nearest gap to the player's capsule at `feet` (its spheres' centres at
    /// `spheres` above the feet), and from which sphere.
    pub fn gap(&self, feet: Vec3, spheres: &[f32]) -> f32 {
        spheres
            .iter()
            .map(|&z| {
                let c = feet + Vec3::Z * z;
                c.distance(nvv_phys::box_closest(c, self.centre, self.axes))
            })
            .fold(f32::MAX, f32::min)
    }

    /// Where the player's capsule at `feet` meets the box, and the level way into it.
    pub fn contact(&self, feet: Vec3, spheres: &[f32]) -> Option<(Vec3, Vec3)> {
        let near = |z: &f32| {
            let c = feet + Vec3::Z * *z;
            (c, nvv_phys::box_closest(c, self.centre, self.axes))
        };
        let (c, at) = spheres.iter().map(near).min_by(|a, b| a.0.distance_squared(a.1).total_cmp(&b.0.distance_squared(b.1)))?;
        let into = [at - c, self.centre - c].into_iter().map(|d| Vec3::new(d.x, d.y, 0.0)).find(|d| d.length() > 0.5)?;
        Some((at, into.normalize()))
    }
}

/// What the player leans on: an object pushed for [`Leaning::PATIENCE`] seconds that got less
/// than [`Leaning::PROGRESS`] of the walker's own way is wedged, and stands fast until the
/// player lets off it or pushes another way. Without this a barrel between the player and the
/// bar is thrown against the wood every frame and trembles [design: the original's player
/// keeps pushing].
#[derive(Default)]
pub struct Leaning {
    on: HashMap<u32, Lean>,
}

struct Lean {
    from: Vec3,
    into: Vec3,
    /// Seconds since `from`, and since the last touch.
    t: f32,
    off: f32,
    wedged: bool,
}

impl Leaning {
    pub const PATIENCE: f32 = 0.4;
    pub const PROGRESS: f32 = 0.25;
    const LET_OFF: f32 = 0.5;
    /// The push has turned: the cosine of 30 degrees.
    const TURNED: f32 = 0.866;

    /// A frame of `dt` seconds.
    pub fn frame(&mut self, dt: f32) {
        self.on.retain(|_, l| {
            l.t += dt;
            l.off += dt;
            l.off < Self::LET_OFF
        });
    }

    /// The player walking at `pace` touches object `id`, now at `at`, leading `into` it:
    /// whether it is to be pushed.
    pub fn push(&mut self, id: u32, at: Vec3, into: Vec3, pace: f32) -> bool {
        let new = Lean { from: at, into, t: 0.0, off: 0.0, wedged: false };
        let l = self.on.entry(id).or_insert(Lean { ..new });
        l.off = 0.0;
        if l.into.dot(into) < Self::TURNED {
            *l = new;
        } else if !l.wedged && l.t >= Self::PATIENCE {
            if at.distance(l.from) < Self::PROGRESS * pace * l.t {
                l.wedged = true;
            } else {
                *l = new;
            }
        }
        !l.wedged
    }
}

/// Whether an object that lay at `from` and is at `at` now fell out of its place and is to be
/// put back: under the land (`land`: its height there), or far down inside, or some way down
/// with none of the room under it (`under`; asked only then).
pub fn fell_out(from: Vec3, at: Vec3, land: Option<f32>, under: impl FnOnce() -> bool) -> bool {
    let down = from.z - at.z;
    match land {
        Some(h) => down > 300.0 && at.z < h - 100.0,
        None => down > 2000.0 || (down > 150.0 && !under()),
    }
}

/// Where loose objects are grouped: an interior, or an exterior grid cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bucket {
    Interior(u32),
    Cell(u32, i32, i32),
}

fn bucket(place: Place, at: Vec3) -> Bucket {
    match place {
        Place::Interior(c) => Bucket::Interior(c),
        Place::Exterior(w) => Bucket::Cell(w, (at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32),
    }
}

/// Whether two boxes (centre and half axes) come within `gap` of each other: no axis of
/// either, nor across a pair of them, parts them by more.
pub fn boxes_meet(a: &[Vec3; 4], b: &[Vec3; 4], gap: f32) -> bool {
    let d = b[0] - a[0];
    let parted = |axis: Vec3| {
        let n = axis.length();
        if n < 1e-4 {
            return false;
        }
        let u = axis / n;
        let reach = |m: &[Vec3; 4]| m[1..].iter().map(|h| h.dot(u).abs()).sum::<f32>();
        d.dot(u).abs() > reach(a) + reach(b) + gap
    };
    let unit = |m: &[Vec3; 4], i: usize| m[i].normalize_or_zero();
    !(1..4).any(|i| parted(a[i]) || parted(b[i]) || (1..4).any(|j| parted(unit(a, i).cross(unit(b, j)))))
}

/// Every loose object, grouped by place, and the models and names they share.
#[derive(Default)]
pub struct LooseSet {
    pub wind: WindData,
    pub objs: Vec<LooseObj>,
    pub models: Vec<String>,
    pub names: Vec<String>,
    by: HashMap<Bucket, Vec<usize>>,
    /// The models' own collision, by their index in [`Self::models`].
    shapes: HashMap<u16, Arc<BodyShape>>,
    /// How an item the game makes lies in the world, by its base (`ItemLook`).
    looks: HashMap<u32, nvv_cooked::loose::ItemLook>,
    /// The collision of models nothing placed has ([`Self::looks`]'), by model.
    item_shapes: HashMap<String, Arc<BodyShape>>,
    /// The first object the game made during play (the ones before are cooked).
    made_from: usize,
}

impl LooseSet {
    /// Room kept beyond the cooked objects for those the game makes in play: a list left to
    /// grow by itself takes up to twice what it holds, and is copied whole when it does
    /// [design].
    const ROOM: usize = 1024;

    /// The loose objects among `near` within [`SOLID_NEAR`] of `feet` as boxes, at the pose
    /// `pose_of` gives (a moving one's, else its own); `skip` (the one held) is left out.
    pub fn solids_near(&self, near: &[usize], feet: Vec3, pose_of: &dyn Fn(&LooseObj) -> Mat4, skip: Option<u32>, out: &mut Vec<Solid>) {
        out.clear();
        for &k in near {
            let Some(o) = self.objs.get(k) else { continue };
            if o.taken || o.disabled || Some(o.form_id) == skip {
                continue;
            }
            let m = pose_of(o);
            let centre = m.transform_point3(Vec3::from(o.centre));
            let reach = SOLID_NEAR + o.radius();
            if (centre - feet).truncate().length() > reach || (centre.z - feet.z).abs() > reach + 200.0 {
                continue;
            }
            let h = Vec3::from(o.half);
            let axes = [m.transform_vector3(Vec3::X * h.x), m.transform_vector3(Vec3::Y * h.y), m.transform_vector3(Vec3::Z * h.z)];
            let across = axes[0].truncate().length().max(axes[1].truncate().length()).max(axes[2].truncate().length());
            let up = axes.iter().map(|a| a.z.abs()).fold(0.0, f32::max);
            let solid = across >= SOLID_HALF && up >= SOLID_HALF * 0.5 && !(o.fixed && across > FIXED_SOLID_MAX);
            // A fixed one never moves: it weighs as much as anything can.
            let mass = if o.fixed { f32::MAX } else { o.mass };
            out.push(Solid { k, centre, axes, mass, solid });
        }
    }

    /// The objects among `near` that somebody walking with their feet at one of `walkers` may
    /// touch, before any is looked at closely; those in motion (`moving`) always.
    pub fn at_feet(&self, near: &[usize], walkers: &[Vec3], moving: &[u32], out: &mut Vec<usize>) {
        out.clear();
        if walkers.is_empty() {
            return;
        }
        out.extend(near.iter().copied().filter(|&k| {
            let Some(o) = self.objs.get(k).filter(|o| !o.fixed && !o.taken && !o.disabled) else { return false };
            let reach = nvv_phys::RADIUS + 10.0 + o.radius() + Vec3::from(o.centre).length() * o.scale;
            let touched = |w: &Vec3| {
                let d = o.pos - *w;
                d.truncate().length_squared() < reach * reach && d.z > -reach && d.z < nvv_phys::HEIGHT + reach
            };
            walkers.iter().any(touched) || moving.contains(&o.form_id)
        }));
    }

    /// Whether somebody walking into object `k` moves it ([`nvv_ragdoll::loose::push_factor`]).
    pub fn gives_way(&self, k: usize) -> bool {
        let o = &self.objs[k];
        let layer = self.shapes.get(&o.model).map_or(4, |s| s.layer);
        !o.fixed && nvv_ragdoll::loose::push_factor(layer, o.mass) > 0.0
    }

    /// The Havok material object `k` is made of, if the cook knows it.
    pub fn material(&self, k: usize) -> Option<u32> {
        self.shapes.get(&self.objs[k].model)?.material.map(u32::from)
    }

    /// Object `k` as the physics takes it, where it lies now.
    pub fn form(&self, k: usize) -> Form {
        let o = &self.objs[k];
        let radius = self.wind.bodies.get(&o.base).copied();
        let shape = self.shapes.get(&o.model).map(|s| (o.model as u32, s.clone()));
        Form { id: o.form_id, pose: o.pose(), centre: Vec3::from(o.centre), half: Vec3::from(o.half), mass: o.mass, radius, shape }
    }

    /// The objects among `near` lying about those in motion (`moving_of`: a moving one's
    /// matrix and speed): the ones now knocked along, and the ones that stand fast. `held`:
    /// the one in the player's hand.
    ///
    /// One is knocked by a thing that moves and whose box meets its own, as the original
    /// brings two islands together once their bodies' broad-phase boxes meet
    /// (hkpWorldAgentUtil::addAgent @fnv 0x00cc0f40, hkpworldagentutil). Woken by nearness
    /// alone, things side by side started one another in turn: each rested and moved again
    /// every half second for as long as the player looked on.
    pub fn neighbours(&self, near: &[usize], held: Option<usize>, moving_of: &dyn Fn(u32) -> Option<(Mat4, f32)>) -> (Vec<usize>, Vec<usize>) {
        /// Objects up to this heavy are knocked along, kg [design: barrels 45-50 kg].
        const KNOCK_MAX: f32 = 200.0;
        /// Boxes this near each other meet, game units [design: the broad phase's margin].
        const MEET: f32 = 2.0;
        /// Slower than this nothing is knocked along, game units a second [design].
        const KNOCK_SPEED: f32 = 15.0;
        /// Neighbours are kept this far from the moving ones, game units [design: the way
        /// of the fastest throw in one frame's six steps, 60, and a margin].
        const STATIC_GAP: f32 = 90.0;
        let mut moving: Vec<(Vec3, f32, [Vec3; 4], bool)> = Vec::new();
        for &k in near {
            let o = &self.objs[k];
            if let Some((m, speed)) = moving_of(o.form_id) {
                let b = o.box_at(&m);
                moving.push((b[0], o.radius(), b, speed > KNOCK_SPEED));
            }
        }
        let (mut wake, mut fast) = (Vec::new(), Vec::new());
        if moving.is_empty() {
            return (wake, fast);
        }
        for &k in near {
            let o = &self.objs[k];
            if o.taken || o.disabled || Some(k) == held || moving_of(o.form_id).is_some() {
                continue;
            }
            // Most lie too far off, whatever their turn.
            let far = STATIC_GAP + o.radius() + Vec3::from(o.centre).length() * o.scale;
            if !moving.iter().any(|m| m.0.distance_squared(o.pos) < (far + m.1) * (far + m.1)) {
                continue;
            }
            let b = o.box_at(&o.pose());
            let light = !o.fixed && o.mass <= KNOCK_MAX && (o.holdable || o.item);
            if light && moving.iter().any(|m| m.3 && boxes_meet(&m.2, &b, MEET)) {
                wake.push(k);
            } else {
                fast.push(k);
            }
        }
        (wake, fast)
    }

    /// The objects among `near` that lie against object `k` (what rested on it falls once it
    /// is taken away).
    pub fn touching(&self, near: &[usize], k: usize) -> Vec<usize> {
        let b = self.objs[k].box_at(&self.objs[k].pose());
        let of = |j: usize| (&self.objs[j], self.objs[j].box_at(&self.objs[j].pose()));
        near.iter().copied().filter(|&j| j != k).map(|j| (j, of(j))).filter(|(_, (o, m))| !o.taken && !o.disabled && !o.fixed && (o.holdable || o.item) && boxes_meet(&b, m, 1.0)).map(|(j, _)| j).collect()
    }

    /// Reads `actors/loose.txt` under the cooked folder `dir` (empty without it).
    pub fn read(dir: &Path) -> LooseSet {
        let list = nvv_cooked::files::lines(dir.join("actors").join("loose.txt")).unwrap_or_default();
        let mut set = LooseSet::default();
        set.wind = WindData::load(dir);
        let (mut models, mut names) = (nvv_cooked::table::Same::<u16>::default(), nvv_cooked::table::Same::<u16>::default());
        let index = |table: &mut Vec<String>, v: String| {
            table.push(v);
            (table.len() - 1) as u16
        };
        // Those of a place come together: its list is looked up once.
        let mut here: Option<(Bucket, Vec<usize>)> = None;
        let lines = list.lines();
        set.objs.reserve_exact(lines.size_hint().0 + Self::ROOM);
        for l in lines {
            let Some(d) = Row::of(&l) else { continue };
            let Some(place) = d.place else { continue };
            if d.model.is_none() {
                continue;
            }
            if set.models.len() >= u16::MAX as usize || set.names.len() >= u16::MAX as usize {
                break;
            }
            let model = models.of(&l, 10, |m| index(&mut set.models, m.to_string()));
            let name = if l.len() == 20 { names.of(&l, 19, |n| index(&mut set.names, n.replace('_', " "))) } else { index(&mut set.names, d.name.replace('_', " ")) };
            let scale = if d.scale.is_finite() && d.scale > 0.0 { d.scale } else { 1.0 };
            let rot = Quat::from_mat3(&rotation(d.rot)).normalize();
            let k = set.objs.len();
            let at = bucket(place, Vec3::from(d.pos));
            match &mut here {
                Some((b, list)) if *b == at => list.push(k),
                _ => {
                    if let Some((b, list)) = here.replace((at, vec![k])) {
                        set.by.entry(b).or_default().extend(list);
                    }
                }
            }
            set.objs.push(LooseObj {
                form_id: d.form_id,
                base: d.base,
                place,
                pos: Vec3::from(d.pos),
                rot,
                scale,
                model,
                name,
                mass: d.mass,
                centre: d.centre,
                half: d.half,
                item: d.item,
                holdable: d.holdable,
                disabled: d.disabled,
                fixed: d.fixed,
                taken: false,
            });
        }
        if let Some((b, list)) = here {
            set.by.entry(b).or_default().extend(list);
        }
        set.made_from = set.objs.len();
        set.objs.shrink_to(set.made_from + Self::ROOM);
        let shapes = nvv_cooked::files::read_to_string(dir.join("actors").join(BodyShape::FILE)).unwrap_or_default();
        let mut own: HashMap<String, Arc<BodyShape>> = shapes.lines().filter_map(BodyShape::parse).map(|(m, s)| (m, Arc::new(s))).collect();
        set.shapes = set.models.iter().enumerate().filter_map(|(i, m)| Some((i as u16, own.remove(m)?))).collect();
        set.item_shapes = own;
        let looks = nvv_cooked::files::lines(dir.join("actors").join(nvv_cooked::loose::ItemLook::FILE)).unwrap_or_default();
        set.looks = looks.lines().filter_map(|l| nvv_cooked::loose::ItemLook::of(&l)).map(|l| (l.base, l)).collect();
        set
    }

    /// The objects the game made that are drawn: every (index, reference) not taken.
    pub fn made(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        self.objs.iter().enumerate().skip(self.made_from).filter(|(_, o)| !o.taken).map(|(k, o)| (k, o.form_id))
    }

    /// Puts an item the game made in play (dropped, disarmed, left by a script) among the
    /// loose ones: with its own look (`actors/item_looks.txt`), else as a cooked one of the
    /// same base, else as `model`. Its index; None without a model to draw.
    #[allow(clippy::too_many_arguments)]
    pub fn add_made(&mut self, form_id: u32, base: u32, place: Place, pos: Vec3, rot: [f32; 3], name: &str, model: Option<&str>) -> Option<usize> {
        let known = self.made().find(|&(_, r)| r == form_id).map(|(k, _)| k);
        if let Some(k) = known {
            if self.objs[k].base == base && self.objs[k].place == place {
                return Some(k);
            }
            // Another game's: a loaded save counts its made references anew.
            self.objs[k].taken = true;
        }
        let look = self.looks.get(&base).cloned();
        let like = if look.is_some() { None } else { self.objs.iter().position(|o| o.base == base) };
        let model = look.as_ref().map(|l| l.model.clone()).or_else(|| like.map(|k| self.model(k).to_string())).or_else(|| model.map(str::to_string))?;
        let k = self.add(form_id, base, place, pos, rot, &model, name, like)?;
        if let Some(l) = look {
            let o = &mut self.objs[k];
            (o.mass, o.centre, o.half) = (l.mass, l.centre, l.half);
        }
        Some(k)
    }

    /// Adds an object the game made during play (a weapon fallen from a hand), drawn and
    /// taken as the cooked ones are; its box and weight from `like` (a cooked object of the
    /// same base) when there is one. Its index.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, form_id: u32, base: u32, place: Place, pos: Vec3, rot: [f32; 3], model: &str, name: &str, like: Option<usize>) -> Option<usize> {
        let model_ix = match self.models.iter().position(|m| m == model) {
            Some(i) => i,
            None if self.models.len() < u16::MAX as usize => {
                self.models.push(model.to_string());
                if let Some(s) = self.item_shapes.get(model) {
                    self.shapes.insert((self.models.len() - 1) as u16, s.clone());
                }
                self.models.len() - 1
            }
            None => return None,
        };
        let name_ix = match self.names.iter().position(|n| n == name) {
            Some(i) => i,
            None if self.names.len() < u16::MAX as usize => {
                self.names.push(name.to_string());
                self.names.len() - 1
            }
            None => return None,
        };
        // Without a cooked one alike: a gun's size [design].
        let (mass, centre, half) = like.and_then(|k| self.objs.get(k)).map_or((5.0, [0.0; 3], [24.0, 4.0, 8.0]), |o| (o.mass, o.centre, o.half));
        let k = self.objs.len();
        self.by.entry(bucket(place, pos)).or_default().push(k);
        // (A full list would be copied whole into one twice its size.)
        if self.objs.len() == self.objs.capacity() {
            self.objs.reserve_exact(Self::ROOM);
        }
        self.objs.push(LooseObj {
            form_id,
            base,
            place,
            pos,
            rot: Quat::from_mat3(&rotation(rot)).normalize(),
            scale: 1.0,
            model: model_ix as u16,
            name: name_ix as u16,
            mass,
            centre,
            half,
            item: true,
            holdable: true,
            disabled: false,
            fixed: false,
            taken: false,
        });
        Some(k)
    }

    /// Gives object `k` another cooked model (a destroyed object's hulk).
    pub fn set_model(&mut self, k: usize, model: &str) {
        let ix = match self.models.iter().position(|m| m == model) {
            Some(i) => i,
            None if self.models.len() < u16::MAX as usize => {
                self.models.push(model.to_string());
                if let Some(s) = self.item_shapes.get(model) {
                    self.shapes.insert((self.models.len() - 1) as u16, s.clone());
                }
                self.models.len() - 1
            }
            None => return,
        };
        self.objs[k].model = ix as u16;
    }

    /// The sphere a shot or a blast tests object `k` against: where its box's centre is now and
    /// the most of its half sizes at its scale (a little under, so a graze misses).
    pub fn hit_sphere(&self, k: usize) -> (Vec3, f32) {
        let o = &self.objs[k];
        let centre = o.pos + o.rot * (Vec3::from(o.centre) * o.scale);
        (centre, (Vec3::from(o.half).max_element() * o.scale * 0.9).max(8.0))
    }

    /// The object's model (`actors/models`) and name.
    pub fn model(&self, k: usize) -> &str {
        &self.models[self.objs[k].model as usize]
    }

    pub fn name(&self, k: usize) -> &str {
        &self.names[self.objs[k].name as usize]
    }

    /// The objects of `place` within `radius` of `at` (all of an interior's), not taken.
    pub fn near(&self, place: Place, at: Vec3, radius: f32, out: &mut Vec<usize>) {
        out.clear();
        let mut add = |list: Option<&Vec<usize>>| {
            for &k in list.into_iter().flatten() {
                let o = &self.objs[k];
                if !o.taken && o.pos.distance(at) <= radius {
                    out.push(k);
                }
            }
        };
        match place {
            Place::Interior(c) => add(self.by.get(&Bucket::Interior(c))),
            Place::Exterior(w) => {
                let n = (radius / CELL).ceil() as i32;
                let (cx, cy) = ((at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32);
                for x in cx - n..=cx + n {
                    for y in cy - n..=cy + n {
                        add(self.by.get(&Bucket::Cell(w, x, y)));
                    }
                }
            }
        }
    }

    /// The first of `among` a ray from `origin` along unit `dir` meets within `max`
    /// units (its box, `which` deciding which count): the object, the distance and the
    /// point.
    pub fn pick(&self, among: &[usize], origin: Vec3, dir: Vec3, max: f32, which: impl Fn(&LooseObj) -> bool) -> Option<(usize, f32, Vec3)> {
        self.pick_wide(among, origin, dir, max, 0.0, which)
    }

    /// [`Self::pick`] with a sphere of `radius` swept along the ray (each box grown by it):
    /// the activation pick is a sphere cast of `fActivatePickSphereRadius`, 16 units
    /// ([`ACTIVATE_PICK_RADIUS`]), so a thin knife on the ground is still taken when the
    /// crosshair is a little off it.
    pub fn pick_wide(&self, among: &[usize], origin: Vec3, dir: Vec3, max: f32, radius: f32, which: impl Fn(&LooseObj) -> bool) -> Option<(usize, f32, Vec3)> {
        let mut best: Option<(usize, f32)> = None;
        for &k in among {
            let o = &self.objs[k];
            // Out of reach whatever its turn: not tested.
            if o.taken || o.pos.distance(origin) > max + radius + o.radius() + Vec3::from(o.centre).length() * o.scale || !which(o) {
                continue;
            }
            let half = Vec3::from(o.half) + Vec3::splat(radius / o.scale.max(1e-3));
            if let Some(t) = ray_box(&o.pose(), Vec3::from(o.centre), half, origin, dir).filter(|t| *t <= max) {
                if best.is_none_or(|b| t < b.1) {
                    best = Some((k, t));
                }
            }
        }
        best.map(|(k, t)| (k, t, origin + dir * t))
    }
}

impl LooseSet {
    /// Of `among`, the object that lies least aside of the view within `radius` of it and `reach`, with nothing
    /// between it and the eye (`clear` of its point), as the original's sphere cast picks it
    /// ([`crate::pick::choose`]): what is asked is whether the thing is in sight, not whether the view goes past
    /// it freely. (A bottle on a table looked at over its foot was behind the table's edge, 2026-12-28.)
    pub fn pick_beside(&self, among: &[usize], eye: Vec3, dir: Vec3, reach: f32, radius: f32, which: impl Fn(&LooseObj) -> bool, clear: &mut dyn FnMut(Vec3) -> bool) -> Option<(usize, f32, Vec3)> {
        let near = among.iter().copied().filter(|&k| {
            let o = &self.objs[k];
            !o.taken && o.pos.distance(eye) <= reach + radius + o.radius() + Vec3::from(o.centre).length() * o.scale && which(o)
        });
        crate::pick::beside(eye, dir, reach, radius, near.map(|k| (k, self.objs[k].shape())), clear)
    }
}

/// The activation pick's sphere: `fActivatePickSphereRadius=16.0000` with
/// `bActivatePickUseGamebryoPick=0` (a Havok sphere cast, not a Gamebryo ray) [documented:
/// the game's Fallout_default.ini; the settings are InterfaceManager's, decomp
/// src/generated/global_object_initializers.cpp @fnv 0x00f8cc40].
pub const ACTIVATE_PICK_RADIUS: f32 = 16.0;

/// `W<world>` or `I<cell>` as the cooked files write a place.
pub fn parse_place(s: &str) -> Option<Place> {
    let (kind, hex) = s.split_at_checked(1)?;
    let id = u32::from_str_radix(hex, 16).ok()?;
    match kind {
        "W" => Some(Place::Exterior(id)),
        "I" => Some(Place::Interior(id)),
        _ => None,
    }
}

/// Where a ray from `origin` along unit `dir` enters the box of `half` sizes about
/// `centre` (model units) of an object at `pose`, as a distance along the ray (0 when it
/// starts inside).
pub fn ray_box(pose: &Mat4, centre: Vec3, half: Vec3, origin: Vec3, dir: Vec3) -> Option<f32> {
    let inv = pose.inverse();
    if !inv.is_finite() {
        return None;
    }
    // The pose is affine: a point at distance t along the ray maps to o + d t locally.
    let o = inv.transform_point3(origin) - centre;
    let d = inv.transform_vector3(dir);
    let (mut lo, mut hi) = (0.0f32, f32::INFINITY);
    for i in 0..3 {
        if d[i].abs() < 1e-9 {
            if o[i].abs() > half[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((-half[i] - o[i]) / d[i], (half[i] - o[i]) / d[i]);
        lo = lo.max(a.min(b));
        hi = hi.min(a.max(b));
        if lo > hi {
            return None;
        }
    }
    lo.is_finite().then_some(lo)
}

/// A placed reference's world matrix: translation, rotation Rx(-x)·Ry(-y)·Rz(-z), uniform
/// scale (as the cells' and the actors' placements).
pub fn placement(pos: [f32; 3], rot: [f32; 3], scale: f32) -> Mat4 {
    let r = rotation(rot) * scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(pos).extend(1.0))
}

/// The rotation a reference's angles stand for: Rx(-x)·Ry(-y)·Rz(-z).
pub fn rotation(rot: [f32; 3]) -> Mat3 {
    Mat3::from_rotation_x(-rot[0]) * Mat3::from_rotation_y(-rot[1]) * Mat3::from_rotation_z(-rot[2])
}

/// The reference angles of a rotation (the inverse of [`rotation`]).
pub fn angles(m: Mat3) -> [f32; 3] {
    // R = Rx(a)·Ry(b)·Rz(c) with a = -x, b = -y, c = -z: R[0][2] = sin b,
    // R[1][2] = -sin a cos b, R[2][2] = cos a cos b, R[0][1] = -cos b sin c,
    // R[0][0] = cos b cos c (rows, columns).
    let b = m.z_axis.x.clamp(-1.0, 1.0).asin();
    let a = (-m.z_axis.y).atan2(m.z_axis.z);
    let c = (-m.y_axis.x).atan2(m.x_axis.x);
    [-a, -b, -c]
}

/// The ray from the eye through screen point (`x`, `y`) of a `w` × `h` view whose
/// view-projection is `viewproj`: its origin (on the near plane) and unit direction.
pub fn screen_ray(viewproj: &Mat4, x: f32, y: f32, w: f32, h: f32) -> Option<(Vec3, Vec3)> {
    let inv = viewproj.inverse();
    let (nx, ny) = (x / w * 2.0 - 1.0, 1.0 - y / h * 2.0);
    let near = inv.project_point3(Vec3::new(nx, ny, -1.0));
    let far = inv.project_point3(Vec3::new(nx, ny, 1.0));
    let d = (far - near).normalize_or_zero();
    (near.is_finite() && d != Vec3::ZERO).then_some((near, d))
}

/// Whether a touch at (`x`, `y`) on the 960 × 544 screen is away from its edges.
pub fn in_play_area(x: f32, y: f32) -> bool {
    (BEZEL..=960.0 - BEZEL).contains(&x) && (BEZEL..=544.0 - BEZEL).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_read_back_from_their_rotation() {
        for rot in [[0.0, 0.0, 0.0], [0.3, -0.4, 2.0], [-1.2, 0.7, -2.9], [1.50169, -0.98579, 3.45811]] {
            let m = rotation(rot);
            let back = rotation(angles(m));
            assert!((m - back).abs_diff_eq(Mat3::ZERO, 1e-4), "{rot:?}");
        }
    }

    #[test]
    fn a_ray_meets_the_box_of_a_turned_scaled_object() {
        let pose = placement([100.0, 0.0, 0.0], [0.0, 0.0, 0.8], 2.0);
        let t = ray_box(&pose, Vec3::ZERO, Vec3::splat(5.0), Vec3::ZERO, Vec3::X).unwrap();
        // The box is 10 wide at scale 2 about x = 100, turned: entered before 95.
        assert!(t > 80.0 && t < 95.0, "{t}");
        assert!(ray_box(&pose, Vec3::ZERO, Vec3::splat(5.0), Vec3::ZERO, Vec3::Y).is_none());
    }

    #[test]
    fn the_screen_centre_looks_ahead() {
        let eye = Vec3::new(10.0, 20.0, 30.0);
        let vp = Mat4::perspective_rh_gl(1.0, 960.0 / 544.0, 10.0, 1000.0) * Mat4::look_at_rh(eye, eye + Vec3::Y, Vec3::Z);
        let (o, d) = screen_ray(&vp, 480.0, 272.0, 960.0, 544.0).unwrap();
        assert!((d - Vec3::Y).length() < 1e-3, "{d}");
        assert!((o - eye).length() < 11.0);
        // Right of centre turns right (-x looking along +y with z up is left).
        let (_, r) = screen_ray(&vp, 900.0, 272.0, 960.0, 544.0).unwrap();
        assert!(r.x > 0.0);
    }

    #[test]
    fn the_edges_are_not_gestures() {
        assert!(in_play_area(480.0, 272.0));
        assert!(!in_play_area(10.0, 272.0) && !in_play_area(480.0, 540.0));
    }
}

#[cfg(test)]
mod set_tests {
    use super::*;

    /// A thrown knife lying flat (a thin box) is missed by a ray passing 6 units above it,
    /// and taken by the activation pick's sphere (fActivatePickSphereRadius 16).
    #[test]
    fn the_activation_sphere_takes_a_thin_knife_a_little_off() {
        let mut set = LooseSet::default();
        let k = set.add(0xFF00_0001, 0x0016_1246, Place::Exterior(0xDA726), Vec3::new(100.0, 0.0, 0.0), [0.0; 3], "knife.nif", "knife", None).unwrap();
        set.objs[k].half = [12.0, 1.0, 0.5];
        let near = [k];
        let eye = Vec3::new(0.0, 0.0, 6.5);
        assert!(set.pick(&near, eye, Vec3::X, REACH, |_| true).is_none());
        let hit = set.pick_wide(&near, eye, Vec3::X, REACH, ACTIVATE_PICK_RADIUS, |_| true);
        assert_eq!(hit.map(|h| h.0), Some(k));
        // Beyond the sphere: still missed.
        assert!(set.pick_wide(&near, Vec3::new(0.0, 0.0, 20.0), Vec3::X, REACH, ACTIVATE_PICK_RADIUS, |_| true).is_none());
    }

    #[test]
    fn a_walker_touches_what_lies_at_its_feet() {
        let mut set = LooseSet::default();
        let mut put = |id: u32, at: Vec3| {
            let k = set.add(id, 1, Place::Interior(1), at, [0.0; 3], "can.nif", "can", None).unwrap();
            set.objs[k].half = [4.0; 3];
            k
        };
        let near = [put(1, Vec3::new(20.0, 0.0, 4.0)), put(2, Vec3::new(500.0, 0.0, 4.0)), put(3, Vec3::new(0.0, 20.0, 400.0)), put(4, Vec3::new(20.0, 5.0, 4.0))];
        set.objs[near[3]].fixed = true;
        let mut out = vec![9];
        set.at_feet(&near, &[], &[2], &mut out);
        assert!(out.is_empty());
        // The one at its feet; one in motion wherever it started; none fixed, far or overhead.
        set.at_feet(&near, &[Vec3::ZERO], &[], &mut out);
        assert_eq!(out, [near[0]]);
        set.at_feet(&near, &[Vec3::ZERO], &[2], &mut out);
        assert_eq!(out, [near[0], near[1]]);
        let mut solids = Vec::new();
        set.solids_near(&out, Vec3::ZERO, &|o| o.pose(), None, &mut solids);
        let (_, into) = solids[0].contact(Vec3::ZERO, &nvv_phys::SPHERES).unwrap();
        assert!(solids.len() == 1 && into.x > 0.9);
    }

    #[test]
    fn the_cooked_list_reads_and_picks() {
        let dir = std::path::Path::new("cooked");
        if !dir.join("actors").join("loose.txt").exists() {
            return; // no cooked data on this machine
        }
        let t = std::time::Instant::now();
        let set = LooseSet::read(dir);
        eprintln!("{} loose objects, {} models, {} names in {:?}", set.objs.len(), set.models.len(), set.names.len(), t.elapsed());
        assert!(set.objs.len() > 10_000);
        // Doc Mitchell's house: the brahmin skull of the tutorial can be held.
        let skull = set.objs.iter().position(|o| o.form_id == 0x0010_4C10);
        if let Some(k) = skull {
            let o = &set.objs[k];
            eprintln!("skull: {} at {:?}, {} kg, holdable {}", set.name(k), o.pos, o.mass, o.holdable);
            assert!(o.holdable);
            let mut near = Vec::new();
            set.near(o.place, o.pos, 300.0, &mut near);
            assert!(near.contains(&k));
            let eye = o.pos + Vec3::new(0.0, -100.0, 0.0);
            let c = o.pose().transform_point3(Vec3::from(o.centre));
            let hit = set.pick(&near, eye, (c - eye).normalize(), REACH, |o| o.holdable);
            assert_eq!(hit.map(|h| h.0), Some(k));
        }
    }
}

#[cfg(test)]
mod solid_tests {
    use super::*;

    fn obj(form_id: u32, pos: Vec3, half: [f32; 3], mass: f32) -> LooseObj {
        LooseObj { form_id, base: 0, place: Place::Interior(1), pos, rot: Quat::IDENTITY, scale: 1.0, model: 0, name: 0, mass, centre: [0.0, 0.0, half[2]], half, item: false, holdable: true, disabled: false, fixed: false, taken: false }
    }

    #[test]
    fn barrels_stand_in_the_way_and_cans_do_not() {
        let mut set = LooseSet::default();
        set.objs.push(obj(1, Vec3::new(50.0, 0.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // a barrel
        set.objs.push(obj(2, Vec3::new(-40.0, 0.0, 0.0), [3.0, 3.0, 5.0], 0.5)); // a can
        set.objs.push(obj(3, Vec3::new(900.0, 0.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // far off
        set.objs.push(obj(4, Vec3::new(0.0, 50.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // held
        let mut out = Vec::new();
        set.solids_near(&[0, 1, 2, 3], Vec3::ZERO, &|o| o.pose(), Some(4), &mut out);
        assert_eq!(out.iter().map(|s| (s.k, s.solid)).collect::<Vec<_>>(), vec![(0, true), (1, false)]);
        // The barrel's near face is 20 away from the capsule's axis (its side at x = 20).
        assert!((out[0].gap(Vec3::ZERO, &nvv_phys::SPHERES) - 20.0).abs() < 1e-3);
        assert!((out[0].centre - Vec3::new(50.0, 0.0, 45.0)).length() < 1e-4);
    }
}


#[derive(Default)]
pub struct WindData {
    pub bodies: HashMap<u32, f32>,
    weather: HashMap<u32, u8>,
}

impl WindData {
    fn load(dir: &Path) -> Self {
        use std::io::Read;
        let mut text = String::new();
        let Ok(file) = nvv_cooked::files::open(dir.join("actors/wind.txt")) else {
            // Private code-only updates for a pre-wind base cook. Never use
            // another profile's FormIDs. A current cook always takes priority.
            if dir == Path::new("ux0:data/fnv") || dir == Path::new("ux0:data/fnv/cooked") {
                if let Some(raw) = option_env!("NVV_BASE_WIND").filter(|s| s.len() <= 65536) {
                    return Self::parse(raw);
                }
            }
            return Self::default();
        };
        if file.take(65537).read_to_string(&mut text).is_err() || text.len() > 65536 {
            return Self::default();
        }
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut data = Self::default();
        for line in text.lines().take(4096) {
            let mut fields = line.split_whitespace();
            let kind = fields.next();
            let Some(id) = fields.next().and_then(|v| u32::from_str_radix(v, 16).ok()) else { continue };
            let Some(value) = fields.next() else { continue };
            match kind {
                Some("w") => if let Ok(v) = value.parse() { data.weather.insert(id, v); },
                Some("b") => if let Ok(r) = value.parse::<f32>() {
                    if (0.0..=512.0).contains(&r) { data.bodies.insert(id, r); }
                },
                _ => {}
            }
        }
        data
    }

    // sky/sky.cpp Sky::UpdateWind @fnv 0x0063c490. TES::UpdateCellAnimations
    // fallout_shared/tes.cpp @fnv 0x00453550 clears wind inside.
    pub fn speed(&self, outside: bool, current: u32, previous: Option<u32>, fade: f32) -> f32 {
        if !outside { return 0.0; }
        let speed = |id| f32::from(self.weather.get(&id).copied().unwrap_or(0)) / 255.0;
        previous.map_or_else(|| speed(current), |old| speed(old) * (1.0 - fade) + speed(current) * fade)
    }
}

#[test]
fn wind_tracks_weather_and_rejects_bad_radii() {
    let wind = WindData::parse("w 1 51\nw 2 255\nb 3 48.1\nb 4 NaN\nb 5 -1");
    assert_eq!(wind.bodies.len(), 1);
    assert_eq!(wind.speed(false, 2, None, 1.0), 0.0);
    assert_eq!(wind.speed(true, 2, Some(1), 0.5), 0.6);
    assert_eq!(wind.speed(true, 3, None, 1.0), 0.0);
}
