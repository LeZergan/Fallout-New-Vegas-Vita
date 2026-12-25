use glam::{Mat3, Mat4, Vec3};
use nvv_cooked::blastfx::{Catalog, PlacedCatalog, PlacedSystems, FILE, PLACED_FILE, TEXTURES};
use nvv_cooked::interiors::Place;
use nvv_game::blastfx::Player;
use nvv_render::{blastfx::{Billboards, Sprite, BLAST_PIXELS, PLACED_PIXELS}, Lighting, Renderer};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

pub struct BlastFx {
    sim: Player,
    draw: Option<Billboards>,
    textures: HashMap<String, usize>,
}

impl BlastFx {
    /// The cooked effects; no GPU work, so any thread's.
    pub fn read(dir: &Path) -> Catalog {
        match nvv_cooked::files::open(dir.join(FILE)).map(Catalog::read) {
            Ok(Ok(defs)) => defs,
            Ok(Err(e)) => { crate::warn!("Explosion particles data: {e}"); Catalog::default() }
            Err(_) => Catalog::default(),
        }
    }

    pub fn load(r: &mut Renderer, dir: &Path, mut defs: Catalog) -> Self {
        let mut textures = HashMap::new();
        let names: BTreeSet<_> = defs.models.iter().flatten().map(|s| s.texture.as_str()).collect();
        const TEXTURE_BUDGET: usize = 3 * 1024 * 1024;
        let mut bytes_on_gpu = 0usize;
        for name in names {
            // The cooker writes only hashed DDS file names.
            if name.len() != 20 || !name.ends_with(".dds") || !name[..16].bytes().all(|b| b.is_ascii_hexdigit()) { continue; }
            let Ok(data) = nvv_cooked::files::read(dir.join(TEXTURES).join(name)) else { continue };
            if bytes_on_gpu + data.len() > TEXTURE_BUDGET { continue; }
            if let Some(id) = r.textures.load_dds(&r.gl, name, &data, 0) {
                bytes_on_gpu += data.len();
                textures.insert(name.to_string(), id);
            }
        }
        for systems in &mut defs.models {
            systems.retain(|s| textures.contains_key(&s.texture) && !s.frames.is_empty() && s.max > 0);
        }
        let visible = defs.explosions.values().filter(|index| index.and_then(|i| defs.models.get(i)).is_some_and(|s| !s.is_empty())).count();
        let draw = if visible == 0 { None } else {
            match Billboards::new(r) {
                Ok(draw) => Some(draw),
                Err(e) => { crate::warn!("Explosion particles: {e}"); None }
            }
        };
        crate::info!("Explosion particles: {} effects, {} textures ({} KiB), {} sprite limit",
            if draw.is_some() { visible } else { 0 }, textures.len(), bytes_on_gpu/1024, nvv_game::blastfx::MAX_PARTICLES);
        Self { sim: Player::new(defs), draw, textures }
    }

    pub fn play(&mut self, effect: u32, at: Vec3) -> bool {
        if self.sim.defs.explosions.get(&effect) == Some(&None) { return false; }
        self.draw.is_some() && self.sim.play(effect, at)
    }

    pub fn step(&mut self, dt: f32) {
        self.sim.step(dt);
    }

    pub fn clear(&mut self) {
        self.sim.clear();
    }

    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, focal: f32) {
        if let Some(draw) = &mut self.draw {
            let textures = &self.textures;
            draw.draw(r, viewproj, focal, BLAST_PIXELS, self.sim.sprites().filter_map(|s|
                Some(Sprite { at: s.at, size: s.size, tall: 1.0, angle: s.angle, color: s.color, uv: s.uv, texture: *textures.get(s.texture)?, blend: s.blend })));
        }
    }

    pub fn totals(&self) -> (usize, usize) {
        (self.sim.peak, self.sim.dropped)
    }
}

/// The particles of placed objects (fires, smoke, steam, dust) around the player.
/// The placed particles' sprites summed over frames (for the log, taken by the world).
pub static PFX_SPRITES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub struct PlacedFx {
    sim: Player,
    places: Vec<PlacedSystems>,
    by_place: HashMap<Place, Vec<usize>>,
    /// The glow cards of a place's lamps and torches, and those near now, made ready.
    cards: Vec<Vec<nvv_cooked::blastfx::Card>>,
    card_places: Vec<PlacedSystems>,
    cards_in: HashMap<Place, Vec<usize>>,
    near_cards: Vec<(Sprite, bool)>,
    draw: Option<Billboards>,
    textures: HashMap<String, usize>,
    /// Seconds to the next look at what stands near.
    next: f32,
    /// Objects near at the last look, and sprites drawn since (for the log).
    near: usize,
    drawn: usize,
}

impl PlacedFx {
    /// Effects begin within `NEAR` units of the player and end past `FAR`; at most `MOST`.
    const NEAR: f32 = 5000.0;
    const FAR: f32 = 6000.0;
    const MOST: usize = 10;
    /// Objects whose glow cards are drawn, at most.
    const MOST_CARDS: usize = 48;

    /// The cooked placed systems; no GPU work, so any thread's.
    pub fn read(dir: &Path) -> PlacedCatalog {
        match nvv_cooked::files::open(dir.join(PLACED_FILE)).map(PlacedCatalog::read) {
            Ok(Ok(set)) => set,
            Ok(Err(e)) => { crate::warn!("Placed particles data: {e}"); PlacedCatalog::default() }
            Err(_) => PlacedCatalog::default(),
        }
    }

    pub fn load(r: &mut Renderer, dir: &Path, set: PlacedCatalog) -> Self {
        // The textures most used first, within the budget.
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for p in &set.places {
            set.models.get(p.model).into_iter().flatten().for_each(|e| *uses.entry(&e.texture).or_default() += 1);
        }
        for p in &set.card_places {
            set.cards.get(p.model).into_iter().flatten().for_each(|c| *uses.entry(&c.texture).or_default() += 1);
        }
        let mut names: Vec<_> = uses.into_iter().collect();
        names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        const TEXTURE_BUDGET: usize = 2 * 1024 * 1024;
        let (mut bytes_on_gpu, mut textures) = (0usize, HashMap::new());
        for (name, _) in names {
            if name.len() != 20 || !name.ends_with(".dds") || !name[..16].bytes().all(|b| b.is_ascii_hexdigit()) { continue; }
            let Ok(data) = nvv_cooked::files::read(dir.join(TEXTURES).join(name)) else { continue };
            if bytes_on_gpu + data.len() > TEXTURE_BUDGET { continue; }
            if let Some(id) = r.textures.load_dds(&r.gl, name, &data, 0) {
                bytes_on_gpu += data.len();
                textures.insert(name.to_string(), id);
            }
        }
        let sorted = |places: &[PlacedSystems]| {
            let mut by: HashMap<Place, Vec<usize>> = HashMap::new();
            for (i, p) in places.iter().enumerate() {
                by.entry(if p.interior { Place::Interior(p.place) } else { Place::Exterior(p.place) }).or_default().push(i);
            }
            by
        };
        let (by_place, cards_in) = (sorted(&set.places), sorted(&set.card_places));
        let draw = if set.places.is_empty() && set.card_places.is_empty() { None } else {
            Billboards::new(r).map_err(|e| crate::warn!("Placed particles: {e}")).ok()
        };
        crate::info!("Placed particles: {} objects, {} models, {} textures ({} KiB)", set.places.len(), set.models.len(), textures.len(), bytes_on_gpu / 1024);
        let defs = Catalog { explosions: Default::default(), models: set.models };
        Self { sim: Player::new(defs), places: set.places, by_place, cards: set.cards, card_places: set.card_places, cards_in, near_cards: Vec::new(), draw, textures, next: 0.0, near: 0, drawn: 0 }
    }

    /// `enabled`: as [`PlacedSystems::shown`] has it.
    pub fn step(&mut self, dt: f32, here: Place, eye: Vec3, enabled: impl Fn(u32) -> Option<bool>) {
        if self.draw.is_none() { return; }
        self.next -= dt;
        if self.next <= 0.0 {
            self.next = 0.5;
            // The glow cards near, the nearest first.
            let gone = |i: usize| Vec3::from(self.card_places[i].at).distance(eye);
            let mut glows: Vec<usize> = self.cards_in.get(&here).into_iter().flatten().copied().filter(|&i| gone(i) < Self::FAR && self.card_places[i].shown(&enabled)).collect();
            glows.sort_by(|&a, &b| gone(a).total_cmp(&gone(b)));
            glows.truncate(Self::MOST_CARDS);
            self.near_cards.clear();
            for i in glows {
                let p = &self.card_places[i];
                let turn = Mat3::from_cols_array_2d(&p.axis);
                self.near_cards.extend(self.cards[p.model].iter().filter_map(|c| {
                    let texture = *self.textures.get(&c.texture)?;
                    let at = Vec3::from(p.at) + turn * (Vec3::from(c.at) * p.scale);
                    Some((Sprite { at, size: c.size[0] * p.scale, tall: c.size[1] / c.size[0], angle: 0.0, color: c.color, uv: c.uv, texture, blend: c.blend }, c.lit))
                }));
            }
            let away = |i: usize| Vec3::from(self.places[i].at).distance(eye);
            let mut near: Vec<usize> = self.by_place.get(&here).into_iter().flatten().copied().filter(|&i| away(i) < Self::FAR && self.places[i].shown(&enabled)).collect();
            near.sort_by(|&a, &b| away(a).total_cmp(&away(b)));
            near.truncate(Self::MOST);
            self.sim.keep(&near);
            if near.len() != self.near {
                self.near = near.len();
                crate::info!("Placed particles: {} objects near, {} sprites, {} drawn", near.len(), self.sim.sprites().count(), self.drawn);
            }
            for i in near {
                let p = &self.places[i];
                if away(i) < Self::NEAR {
                    self.sim.start(i, p.model, Vec3::from(p.at), Mat3::from_cols_array_2d(&p.axis), p.scale);
                }
            }
        }
        let mut t = crate::now_us();
        self.sim.step(dt);
        crate::world::probe("pfx.step", &mut t);
    }

    pub fn clear(&mut self) {
        self.sim.clear();
        self.near_cards.clear();
        self.next = 0.0;
    }

    /// In the light, fog and grade of the place [design: one colour a particle, the fog taking
    /// its opacity].
    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, focal: f32, eye: Vec3, light: &Lighting) {
        let Some(draw) = &mut self.draw else { return };
        let g = &light.grade;
        let graded: [f32; 3] = std::array::from_fn(|k| (g[k * 3] + g[k * 3 + 1] + g[k * 3 + 2] + g[9 + k]).max(0.0));
        let lit = (light.ambient + light.sun_col * 0.5).min(Vec3::ONE).to_array();
        let textures = &self.textures;
        let before = r.stats.triangles;
        let mut t = crate::now_us();
        let particles = self.sim.particle_count();
        let count = particles + self.near_cards.len();
        PFX_SPRITES.fetch_add(count as u32, std::sync::atomic::Ordering::Relaxed);
        // On the frame's helpers (`nvv_render::par`): the same sprites, the same order.
        let (sim, cards) = (&self.sim, &self.near_cards);
        draw.draw_par(r, viewproj, focal, PLACED_PIXELS, count, |k| {
            if k >= particles {
                let (s, takes) = cards[k - particles];
                let seen = 1.0 - light.fog_share(s.at.distance(eye));
                let c: [f32; 3] = std::array::from_fn(|k| s.color[k] * graded[k] * if takes { lit[k] } else { 1.0 });
                return Some(Sprite { color: [c[0], c[1], c[2], s.color[3] * seen], ..s });
            }
            let s = sim.sprite(k)?;
            let seen = 1.0 - light.fog_share(s.at.distance(eye));
            let c: [f32; 3] = std::array::from_fn(|k| s.color[k] * graded[k] * if s.lit { lit[k] } else { 1.0 });
            Some(Sprite { at: s.at, size: s.size, tall: 1.0, angle: s.angle, color: [c[0], c[1], c[2], s.color[3] * seen], uv: s.uv, texture: *textures.get(s.texture)?, blend: s.blend })
        });
        crate::world::probe("pfx.draw", &mut t);
        self.drawn = ((r.stats.triangles - before) / 2) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitterless_explosion_falls_back_to_billboard() {
        let defs = Catalog { explosions: [(0x0010_9A0F, None)].into(), models: Vec::new() };
        let mut fx = BlastFx { sim: Player::new(defs), draw: None, textures: HashMap::new() };
        assert!(!fx.play(0x0010_9A0F, Vec3::ZERO));
    }
}
