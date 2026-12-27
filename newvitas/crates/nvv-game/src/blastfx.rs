//! Bounded playback of cooked NIF emitters at a fixed sample rate.
use glam::{Mat3, Vec3};
use nvv_cooked::blastfx::{Catalog, Emitter, Frame, SAMPLE_HZ};

pub const MAX_PARTICLES: usize = 512;
const MAX_EMITTERS: usize = 96;
/// Of these at most the emitters of what shots strike: a shotgun's pellets on a wall leave the
/// fires their share.
const MAX_HIT_EMITTERS: usize = 40;
/// The impacts' particles alive at which new ones begin to be fewer, and at which only
/// [`FEWEST`] of them come: one shot is whole, ten a second on one wall do not pile up the dust of
/// each over the others' (it lives above a second; every layer is the graphics chip's work)
/// [design].
const HITS_WHOLE: usize = 60;
const HITS_FULL: usize = 160;
const FEWEST: f32 = 0.2;
const STEP: f32 = 1.0 / SAMPLE_HZ;

struct Active {
    origin: Vec3,
    /// How the model stands there (turn and scale).
    frame: Mat3,
    scale: f32,
    /// Goes round for the placed object of this number, until it is stopped.
    place: Option<usize>,
    /// A shot's impact.
    hit: bool,
    model: usize,
    emitter: usize,
    serial: u32,
    sample: usize,
    remainder: f32,
}

struct Particle {
    /// Of a shot's impact.
    hit: bool,
    model: usize,
    emitter: usize,
    serial: u32,
    at: Vec3,
    velocity: Vec3,
    gravity: Vec3,
    life: f32,
    age: f32,
    radius: f32,
    angle: f32,
    spin: f32,
}

pub struct Sprite<'a> {
    pub at: Vec3,
    pub size: f32,
    pub angle: f32,
    pub color: [f32; 4],
    pub uv: [f32; 4],
    pub texture: &'a str,
    /// Its model and emitter in the catalog.
    pub of: (usize, usize),
    pub blend: [u8; 2],
    pub lit: bool,
}

/// A shape on show ([`nvv_cooked::blastfx::Shape`]).
struct Flash {
    model: usize,
    emitter: usize,
    origin: Vec3,
    frame: Mat3,
    age: f32,
    life: f32,
}

/// The most shapes on show at once.
const MAX_FLASHES: usize = 24;

/// A shape as drawn now: a point of it goes to `place * p`.
pub struct Shown<'a> {
    pub shape: &'a nvv_cooked::blastfx::Shape,
    pub place: glam::Affine3A,
    pub color: [f32; 4],
    pub texture: &'a str,
    pub blend: [u8; 2],
}

pub struct Player {
    pub defs: Catalog,
    active: Vec<Active>,
    particles: Vec<Particle>,
    flashes: Vec<Flash>,
    seed: u32,
    serial: u32,
    clock: f32,
    pub dropped: usize,
    pub peak: usize,
    /// Each active emitter's living particles, counted once a step (sized on the caller's
    /// thread; the active list holds at most `MAX_EMITTERS`).
    living: Vec<u16>,
}

impl Player {
    pub fn new(defs: Catalog) -> Self {
        Self { defs, active: Vec::with_capacity(MAX_EMITTERS), particles: Vec::with_capacity(MAX_PARTICLES), flashes: Vec::with_capacity(MAX_FLASHES), seed: 0xb8af73f1, serial: 0, clock: 0.0, dropped: 0, peak: 0, living: Vec::with_capacity(MAX_EMITTERS) }
    }

    pub fn play(&mut self, effect: u32, origin: Vec3) -> bool {
        self.play_as(effect, origin, 1.0)
    }

    /// [`Self::play`] at `scale` times its size.
    pub fn play_as(&mut self, effect: u32, origin: Vec3, scale: f32) -> bool {
        let Some(model) = self.defs.explosions.get(&effect) else { return false };
        let Some(model) = *model else { return true };
        let Some(systems) = self.defs.models.get(model).filter(|s| !s.is_empty()) else { return false };
        // Budget pressure drops new emitters and births rather than drawing an unbounded fallback.
        let count = systems.len();
        self.emit(model, count, origin, Mat3::from_diagonal(Vec3::splat(scale)), scale, None, false);
        true
    }

    /// Whether explosion `effect` shows nothing in the original.
    pub fn invisible(&self, effect: u32) -> bool {
        self.defs.explosions.get(&effect) == Some(&None)
    }

    /// The light explosion `effect` sets, `reach` its blast's: radius and colour. A cook without
    /// the lights: the one nearly all have (LIGH Explosion768: 243, 226, 156 at a fade of 2),
    /// none for one that shows nothing.
    pub fn light(&self, effect: u32, reach: f32) -> Option<[f32; 4]> {
        if self.defs.lights.is_empty() {
            return (!self.invisible(effect)).then(|| [(reach * 2.0).clamp(200.0, 768.0), 1.906, 1.773, 1.224]);
        }
        self.defs.lights.get(&effect).copied()
    }

    /// The colour the picture can show of an explosion's light. The original adds up its lights
    /// beyond white and only then fits the picture to the screen; here each surface ends at white:
    /// the blast's own 1.9 left hard white blots on every light patch of a wall (the Vita, shots
    /// b21 and b41, 2026-12-27). Its hue is kept, its strongest part at most this [design].
    pub fn shown_light(colour: Vec3) -> Vec3 {
        const MOST: f32 = 1.2;
        colour * (MOST / colour.max_element().max(MOST))
    }

    /// Plays `model` once at `origin`, its Z axis along `axis` and turned about it at random
    /// (BSTempEffectParticle::Spawn @fnv 0x006890b0, bstempeffectparticle.cpp): what a shot
    /// struck. False when nothing plays: no such model, or as many impacts as may be.
    pub fn strike(&mut self, model: usize, origin: Vec3, axis: Vec3) -> bool {
        let count = self.defs.models.get(model).map_or(0, Vec::len);
        let playing = self.active.iter().filter(|a| a.hit).count();
        if count == 0 { return false; }
        if playing + count > MAX_HIT_EMITTERS {
            self.dropped += count;
            return false;
        }
        let z = axis.normalize_or(Vec3::Z);
        let (x, y) = z.any_orthonormal_pair();
        let turn = Mat3::from_cols(x, y, z) * Mat3::from_rotation_z(random(&mut self.seed) * std::f32::consts::TAU);
        self.emit(model, count, origin, turn, 1.0, None, true);
        true
    }

    fn emit(&mut self, model: usize, count: usize, origin: Vec3, frame: Mat3, scale: f32, place: Option<usize>, hit: bool) {
        let fit = count.min(MAX_EMITTERS - self.active.len());
        self.dropped += count - fit;
        for emitter in 0..fit {
            if let Some(d) = self.defs.models[model].get(emitter).filter(|d| d.mesh.is_some()) {
                if let Some(f) = d.frames.first().filter(|_| self.flashes.len() < MAX_FLASHES) {
                    self.flashes.push(Flash { model, emitter, origin, frame, age: 0.0, life: f.life.max(STEP) });
                }
                continue;
            }
            self.serial = self.serial.wrapping_add(1);
            self.active.push(Active { origin, frame, scale, place, hit, model, emitter, serial: self.serial, sample: 0, remainder: 0.0 });
        }
    }

    /// Plays `model` round and round for placed object `place`, unless it already does.
    pub fn start(&mut self, place: usize, model: usize, origin: Vec3, turn: Mat3, scale: f32) {
        if self.active.iter().any(|a| a.place == Some(place)) { return; }
        let count = self.defs.models.get(model).map_or(0, Vec::len);
        self.emit(model, count, origin, turn * scale, scale, Some(place), false);
    }

    /// Ends the placed objects not `wanted`; their last particles live out.
    pub fn keep(&mut self, wanted: &[usize]) {
        self.active.retain(|a| a.place.is_none_or(|p| wanted.contains(&p)));
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.particles.clear();
        self.flashes.clear();
        self.clock = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() || (self.particles.is_empty() && self.active.is_empty() && self.flashes.is_empty()) { return; }
        self.clock += dt.min(0.1);
        while self.clock + 1.0e-6 >= STEP {
            self.clock = (self.clock - STEP).max(0.0);
            let defs = &self.defs;
            // Each particle moves on its own: on the frame's helpers (`nvv_render::par`, which
            // allocates nothing there), those whose life ended then dropped here in order. The
            // same arithmetic for every particle kept (1.4 ms a frame for Goodsprings' smoke on
            // the Vita's main thread, 2026-12-16).
            nvv_render::par::chunks_mut(&mut self.particles, 48, |_, part| {
                for p in part.iter_mut() {
                    p.age += STEP;
                    if p.age >= p.life { continue; }
                    let d = &defs.models[p.model][p.emitter];
                    p.velocity = (p.velocity + p.gravity * STEP) * (1.0 - d.drag * STEP);
                    p.at += p.velocity * STEP;
                    p.angle += p.spin * STEP;
                }
            });
            self.particles.retain(|p| p.age < p.life);
            self.flashes.retain_mut(|f| {
                f.age += STEP;
                f.age < f.life
            });
            // Each emitter's living particles, in one pass over them (it was a pass for every
            // emitter: 1.2 ms a frame for Goodsprings' smoke on the Vita, 2026-12-16). The
            // emitters' serials rise in the list (given in order, the list kept in order), so
            // a particle finds its emitter by halving; another emitter's births leave an
            // emitter's count as it was, so the counts are the ones the old pass gave.
            let sorted = self.active.windows(2).all(|w| w[0].serial < w[1].serial);
            self.living.clear();
            self.living.resize(self.active.len(), 0);
            if sorted {
                for p in &self.particles {
                    if let Ok(k) = self.active.binary_search_by_key(&p.serial, |a| a.serial) {
                        self.living[k] = self.living[k].saturating_add(1);
                    }
                }
            }
            let share = hit_share(self.particles.iter().filter(|p| p.hit).count());
            for (k, a) in self.active.iter_mut().enumerate() {
                let d = &defs.models[a.model][a.emitter];
                let Some(frame) = d.frames.get(a.sample) else { continue };
                a.sample += 1;
                if a.place.is_some() && a.sample >= d.frames.len() { a.sample = 0; }
                a.remainder += frame.rate * STEP * if a.hit { share } else { 1.0 };
                let births = (a.remainder + 1e-5).floor() as usize;
                a.remainder = (a.remainder - births as f32).max(0.0);
                if births == 0 { continue; }
                let living = if sorted { self.living[k] as usize } else { self.particles.iter().filter(|p| p.serial == a.serial).count() };
                let accept = births.min(d.max as usize - living.min(d.max as usize)).min(MAX_PARTICLES - self.particles.len());
                self.dropped += births - accept;
                for _ in 0..accept {
                    self.particles.push(birth(a, d, frame, &mut self.seed));
                }
            }
            self.active.retain(|a| a.sample < defs.models[a.model][a.emitter].frames.len());
            self.peak = self.peak.max(self.particles.len());
        }
    }

    pub fn sprites(&self) -> impl Iterator<Item = Sprite<'_>> {
        (0..self.particles.len()).filter_map(move |k| self.sprite(k))
    }

    /// The shapes on show, seen from `eye`.
    pub fn shown(&self, eye: Vec3) -> impl Iterator<Item = Shown<'_>> {
        self.flashes.iter().filter_map(move |f| {
            let d = self.defs.models.get(f.model)?.get(f.emitter)?;
            let shape = d.mesh.as_ref()?;
            let life = f.age / f.life;
            let color = colour(&d.color, life);
            if color[3] <= 0.0 { return None; }
            let own = glam::Affine3A::from_cols_array(&shape.pose(life));
            let place = match shape.faces {
                Some(at) => {
                    let at = f.origin + f.frame * Vec3::from(at);
                    let z = (eye - at).normalize_or(Vec3::Z);
                    let turn = match shape.up.map(|u| (f.frame * Vec3::from(u)).normalize_or(Vec3::Z)) {
                        Some(y) => {
                            let x = y.cross(z).try_normalize().unwrap_or_else(|| y.any_orthonormal_vector());
                            Mat3::from_cols(x, y, x.cross(y))
                        }
                        None => {
                            let x = Vec3::Z.cross(z).normalize_or(Vec3::X);
                            Mat3::from_cols(x, z.cross(x), z)
                        }
                    };
                    glam::Affine3A::from_mat3_translation(turn, at)
                }
                None => glam::Affine3A::from_mat3_translation(f.frame, f.origin),
            };
            Some(Shown { shape, place: place * own, color, texture: &d.texture, blend: d.blend })
        })
    }

    /// Nothing but shots' impacts is on show.
    pub fn only_hits(&self) -> bool {
        self.active.iter().all(|a| a.hit) && self.particles.iter().all(|p| p.hit)
    }

    pub fn flash_count(&self) -> usize {
        self.flashes.len()
    }

    /// How many particles live ([`Self::sprite`] takes `0..` this).
    pub fn particle_count(&self) -> usize {
        self.particles.len()
    }

    /// Particle `k` as drawn, None when it shows nothing now ([`Self::sprites`] in order).
    pub fn sprite(&self, k: usize) -> Option<Sprite<'_>> {
        let p = self.particles.get(k)?;
        {
            let d = &self.defs.models[p.model][p.emitter];
            let life = (p.age / p.life).clamp(0.0, 1.0);
            let color = colour(&d.color, life);
            let [grow, fade, scale] = d.grow_fade;
            let growth = if grow > 0.0 { (p.age / grow).min(1.0) } else { 1.0 };
            let shrink = if fade > 0.0 { ((p.life - p.age) / fade).min(1.0) } else { 1.0 };
            let size = p.radius * 2.0 * (scale + (1.0 - scale) * growth.min(shrink));
            if size <= 0.0 || color[3] <= 0.0 { return None; }
            let uv = d.uv.get((life * d.uv.len() as f32) as usize).copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
            Some(Sprite { at: p.at, size, angle: p.angle, color, uv, texture: &d.texture, of: (p.model, p.emitter), blend: d.blend, lit: d.lit })
        }
    }
}

/// The share of their particles new impacts get while `living` of earlier ones live.
fn hit_share(living: usize) -> f32 {
    let over = living.saturating_sub(HITS_WHOLE) as f32 / (HITS_FULL - HITS_WHOLE) as f32;
    (1.0 - over).max(FEWEST)
}

/// The colour of `keys` at `life` (0..1).
fn colour(keys: &[[f32; 4]], life: f32) -> [f32; 4] {
    let age = life * keys.len().saturating_sub(1) as f32;
    let i = age as usize;
    let Some(a) = keys.get(i) else { return [1.0; 4] };
    let b = keys.get(i + 1).unwrap_or(a);
    std::array::from_fn(|j| a[j] + (b[j] - a[j]) * age.fract())
}

fn random(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    (*seed >> 8) as f32 / 16_777_216.0
}

fn birth(a: &Active, d: &Emitter, f: &Frame, seed: &mut u32) -> Particle {
    let [x, y, z] = f.axis.map(Vec3::from);
    let mut rand = || random(seed);
    let mesh = d.shape == 4 && !d.points.is_empty();
    let point = if mesh {
        Vec3::from(d.points[(rand() * d.points.len() as f32) as usize])
    } else {
        let turn = rand() * std::f32::consts::TAU;
        let (s, c) = turn.sin_cos();
        let height = rand() * 2.0 - 1.0;
        let q = match d.shape {
            1 => Vec3::new(rand()-0.5, rand()-0.5, height*0.5),
            2 => Vec3::new(s * (1.0-height*height).sqrt(), c * (1.0-height*height).sqrt(), height) * rand().cbrt(),
            3 => { let radius = rand().sqrt(); Vec3::new(s*radius, c*radius, height*0.5) }
            _ => Vec3::ZERO,
        };
        let v = q * Vec3::from(d.volume);
        x*v.x + y*v.y + z*v.z
    };
    let mut vary = |value: f32, spread: f32| value + spread * (rand() * 2.0 - 1.0);
    let speed = vary(f.speed, d.variation[0]);
    let radius = (vary(f.radius, d.variation[1]) * a.scale).clamp(0.01, 10000.0);
    let life = vary(f.life, d.variation[2]).clamp(STEP, 12.0);
    let (ds, dc) = vary(f.declination, d.variation[3]).sin_cos();
    let (ps, pc) = vary(f.planar_angle, d.variation[4]).sin_cos();
    let angle = vary(d.spin[0], d.spin[1]);
    let spin = vary(d.spin[2], d.spin[3]) * if d.spin_random_sign && rand() < 0.5 { -1.0 } else { 1.0 };
    Particle { hit: a.hit, model: a.model, emitter: a.emitter, serial: a.serial, at: a.origin + a.frame * (Vec3::from(f.offset) + point), gravity: if d.upright { Vec3::from(d.gravity) } else { a.frame * Vec3::from(d.gravity) },
        velocity: a.frame * (x * (ds * pc) + y * (ds * ps) + z * dc) * speed, life, age: 0.0, radius, angle, spin }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blast_lights_as_its_record_says_and_one_that_shows_nothing_not_at_all() {
        let old = Player::new(Catalog { explosions: [(1, Some(0)), (2, None)].into(), ..Default::default() });
        assert!(old.light(2, 500.0).is_none() && old.invisible(2) && !old.invisible(1));
        assert_eq!(old.light(1, 212.0).unwrap()[0], 424.0);
        assert_eq!(old.light(3, 1000.0).unwrap()[0], 768.0);
        let new = Player::new(Catalog { lights: [(1, [420.0, 0.7, 0.4, 0.0])].into(), ..Default::default() });
        assert_eq!(new.light(1, 9.0), Some([420.0, 0.7, 0.4, 0.0]));
        assert!(new.light(3, 1000.0).is_none());
        // What is shown of a strong one keeps its hue; a weak one is as it is.
        let strong = Vec3::new(1.906, 1.773, 1.224);
        let shown = Player::shown_light(strong);
        assert!((shown.max_element() - 1.2).abs() < 1e-5 && (shown / shown.x - strong / strong.x).length() < 1e-5);
        assert_eq!(Player::shown_light(Vec3::new(0.7, 0.4, 0.0)), Vec3::new(0.7, 0.4, 0.0));
    }

    #[test]
    fn burst_waits_for_the_authored_frame_and_keeps_a_fixed_budget() {
        let frames = vec![
            Frame { rate: 0.0, offset: [1.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 },
            Frame { rate: 6000.0, offset: [1.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 },
        ];
        let d = Emitter { texture: "smoke.dds".into(), blend: [6,7], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0;5], spin: [0.0;4], spin_random_sign: false, gravity: [0.0;3], drag: 0.0, grow_fade: [0.0,0.0,1.0],
            color: vec![[1.0;4], [1.0,1.0,1.0,0.0]], uv: vec![[0.0,0.0,0.5,1.0],[0.5,0.0,1.0,1.0]], frames, lit: false, upright: false, mesh: None };
        let mut fx = Player::new(Catalog { explosions: [(1, Some(0)), (2, None)].into(), models: vec![vec![d; 20]], ..Default::default() });
        assert!(fx.play(2, Vec3::ZERO));
        assert!(!fx.play(3, Vec3::ZERO));
        assert!(fx.play(1, Vec3::ZERO));
        fx.step(STEP);
        assert_eq!(fx.sprites().count(), 0);
        fx.step(STEP);
        assert_eq!(fx.sprites().count(), MAX_PARTICLES);
        for _ in 0..14 { fx.step(STEP); }
        let s = fx.sprites().next().unwrap();
        assert!(s.at.z > 0.0 && s.color[3] < 0.5 && s.uv[0] == 0.5);
        for _ in 0..10 { fx.step(STEP); }
        assert_eq!(fx.sprites().count(), 0);
        assert!(fx.dropped > 0);
    }

    #[test]
    fn an_impact_sprays_off_the_wall_and_leaves_the_fires_their_share() {
        let frames = vec![Frame { rate: 60.0, offset: [0.0; 3], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 60.0, radius: 1.0, life: 0.5, declination: 0.0, planar_angle: 0.0 }];
        let d = Emitter { texture: "dust.dds".into(), blend: [6,7], max: 8, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0;5], spin: [0.0;4], spin_random_sign: false, gravity: [0.0;3], drag: 0.0, grow_fade: [0.0,0.0,1.0],
            color: vec![[1.0;4]], uv: Vec::new(), frames, lit: true, upright: false, mesh: None };
        let mut fx = Player::new(Catalog { explosions: Default::default(), models: vec![vec![d; 4], Vec::new()], ..Default::default() });
        assert!(!fx.strike(1, Vec3::ZERO, Vec3::X) && !fx.strike(9, Vec3::ZERO, Vec3::X));
        assert!(fx.strike(0, Vec3::ZERO, Vec3::NEG_X));
        for _ in 0..10 { fx.step(STEP); }
        assert!(fx.sprites().count() == 4 && fx.sprites().all(|s| s.at.x < -8.0 && s.at.y.abs() < 0.01 && s.at.z.abs() < 0.01));
        fx.clear();
        assert_eq!((0..20).filter(|_| fx.strike(0, Vec3::ZERO, Vec3::Z)).count(), MAX_HIT_EMITTERS / 4);
    }

    #[test]
    fn one_shot_is_whole_and_rapid_fire_does_not_pile_up() {
        let frame = Frame { rate: 300.0, offset: [0.0; 3], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 1.3, declination: 0.0, planar_angle: 0.0 };
        let d = Emitter { texture: "dust.dds".into(), blend: [6,7], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0;5], spin: [0.0;4], spin_random_sign: false, gravity: [0.0;3], drag: 0.0, grow_fade: [0.0,0.0,1.0],
            color: vec![[1.0;4]], uv: Vec::new(), frames: vec![frame; 6], lit: true, upright: false, mesh: None };
        let mut fx = Player::new(Catalog { explosions: [(1, Some(0))].into(), models: vec![vec![d]], ..Default::default() });
        let whole = (300.0 * STEP * 6.0).round() as usize;
        assert!(fx.strike(0, Vec3::ZERO, Vec3::Z) && fx.only_hits());
        for _ in 0..8 { fx.step(STEP); }
        assert!(fx.particle_count().abs_diff(whole) <= 1, "{} of {whole}", fx.particle_count());
        // Ten shots a second for four seconds: no pile, yet each still shows something.
        let mut most = 0;
        for k in 0..(4.0 / STEP) as usize {
            if k % ((0.1 / STEP) as usize).max(1) == 0 { fx.strike(0, Vec3::ZERO, Vec3::Z); }
            fx.step(STEP);
            most = most.max(fx.particle_count());
        }
        assert!(most <= HITS_FULL + 40, "{most}");
        assert!(hit_share(0) == 1.0 && hit_share(HITS_WHOLE) == 1.0 && hit_share(1000) == FEWEST);
        // An explosion's own are not thinned.
        fx.play(1, Vec3::ZERO);
        assert!(!fx.only_hits());
    }

    #[test]
    fn a_placed_effect_goes_round_where_it_stands_until_stopped() {
        let frames = vec![Frame { rate: 30.0, offset: [10.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 0.0, radius: 4.0, life: 0.5, declination: 0.0, planar_angle: 0.0 }];
        let d = Emitter { texture: "fire.dds".into(), blend: [6,0], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0;5], spin: [0.0;4], spin_random_sign: false, gravity: [0.0;3], drag: 0.0, grow_fade: [0.0,0.0,1.0],
            color: vec![[1.0;4]], uv: Vec::new(), frames, lit: false, upright: false, mesh: None };
        let mut fx = Player::new(Catalog { explosions: Default::default(), models: vec![vec![d]], ..Default::default() });
        let turn = Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2);
        for _ in 0..2 { fx.start(7, 0, Vec3::new(100.0, 0.0, 0.0), turn, 2.0); }
        for _ in 0..300 { fx.step(STEP); }
        let n = fx.sprites().count();
        assert!((13..=16).contains(&n), "{n}");
        let s = fx.sprites().next().unwrap();
        assert!(s.at.distance(Vec3::new(100.0, 20.0, 0.0)) < 0.01 && s.size == 16.0, "{:?} {}", s.at, s.size);
        fx.keep(&[]);
        for _ in 0..40 { fx.step(STEP); }
        assert_eq!(fx.sprites().count(), 0);
    }

    #[test]
    #[ignore = "requires NVV_EXPLOSION_CATALOG pointing to the user's cooked explosion_fx.json.gz"]
    fn spawn_and_age_every_cooked_explosion_model() {
        let path = std::env::var_os("NVV_EXPLOSION_CATALOG").expect("cooked catalog path");
        let defs = Catalog::read(std::fs::File::open(path).unwrap()).unwrap();
        // These two records use the original short flash/smoke pulse and a grenade launcher.
        for id in [17516, 1409813] {
            let model = defs.explosions.get(&id).copied().flatten().expect("vanilla grenade model");
            assert!(defs.models[model].len() >= 4);
        }
        let mut model_ids = std::collections::BTreeMap::new();
        for (&effect, &index) in &defs.explosions {
            if let Some(index) = index { model_ids.entry(index).or_insert(effect); }
        }
        assert_eq!(model_ids.len(), defs.models.len());
        let mut fx = Player::new(defs);
        for (model, effect) in model_ids {
            let mut drawn = 0;
            fx.clear();
            assert!(fx.play(effect, Vec3::ZERO));
            for _ in 0..(SAMPLE_HZ as usize * 25) {
                fx.step(STEP);
                assert!(fx.particles.len() <= MAX_PARTICLES);
                for s in fx.sprites() {
                    assert!(s.at.is_finite() && s.size.is_finite() && s.angle.is_finite());
                    drawn += 1;
                }
            }
            assert!(drawn > 0, "model {model}, explosion {effect:08X} never became visible");
            assert!(fx.active.is_empty() && fx.particles.is_empty());
        }
    }

    #[test]
    fn an_impacts_shape_shows_once_and_follows_its_poses() {
        use nvv_cooked::blastfx::Shape;
        let pose = |z: f32| [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., z];
        let frames = vec![Frame { rate: 60.0, offset: [0.0; 3], axis: [[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]], speed: 0.0, radius: 1.0, life: 0.5, declination: 0.0, planar_angle: 0.0 }];
        let d = Emitter { texture: "jet.dds".into(), blend: [6,7], max: 1, shape: 0, volume: [0.0; 3], points: Vec::new(), variation: [0.0; 5], spin: [0.0; 4], spin_random_sign: false,
            gravity: [0.0; 3], drag: 0.0, grow_fade: [0.0,0.0,1.0], color: vec![[1.,1.,1.,1.],[1.,1.,1.,0.5]], uv: Vec::new(), frames, lit: false, upright: false,
            mesh: Some(Shape { corners: vec![([0.0; 3], [0.0; 2], [1.0; 4]); 3], poses: vec![pose(0.0), pose(10.0)], faces: None, up: None }) };
        // A jet that turns about its own axis stands off a wall, its face to the eye.
        let mut jet = d.clone();
        jet.mesh = Some(Shape { corners: Vec::new(), poses: vec![pose(0.0)], faces: Some([0.0; 3]), up: Some([0.0, 0.0, 1.0]) });
        let mut p = Player::new(Catalog { explosions: Default::default(), models: vec![vec![jet]], ..Default::default() });
        p.strike(0, Vec3::ZERO, Vec3::X);
        let place = p.shown(Vec3::new(40.0, -100.0, 0.0)).next().unwrap().place;
        assert!((place.transform_vector3(Vec3::Y) - Vec3::X).length() < 1e-4 && (place.transform_vector3(Vec3::Z) + Vec3::Y).length() < 1e-4, "{place:?}");
        let mut p = Player::new(Catalog { explosions: Default::default(), models: vec![vec![d]], ..Default::default() });
        assert!(p.strike(0, Vec3::new(5.0, 0.0, 0.0), Vec3::X));
        for _ in 0..15 { p.step(STEP); }
        let s: Vec<_> = p.shown(Vec3::Y * 100.0).collect();
        assert_eq!((s.len(), p.particle_count()), (1, 0));
        // Half its life on, it is halfway along what it struck's normal and half faded.
        assert!((s[0].place.transform_point3(Vec3::ZERO) - Vec3::new(10.0, 0.0, 0.0)).length() < 0.2, "{:?}", s[0].place);
        assert!((s[0].color[3] - 0.75).abs() < 0.02);
        drop(s);
        for _ in 0..20 { p.step(STEP); }
        assert_eq!(p.flash_count(), 0);
    }
}
