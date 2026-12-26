//! The cooked sky (`cooked/sky`): the game's sky dome and cloud dome coloured by the climate's
//! weather at the time of day, the sun disc, and the light, fog and colour grade the world is
//! drawn with. Data and rules: `nvv_cooked::sky`.

use crate::{GpuPart, Lighting, Renderer, SkyPaint};
use glam::{Mat4, Quat, Vec3};
use nvv_cooked::sky::{self as model, SkyData};
use nvv_cooked::CookedCell;
use nvv_mesh::{Alpha, Part};
use std::path::Path;

/// Keep NVForever's angular path for the moon and stars (world.md §6).
const SUN_SOUTH_DEG: f32 = 9.0;
/// The moon's half-size and the glare's, as fractions of their distance [hypothesis, NVForever
/// `sky.rs`: 33.6 at 400; a half-angle of 65 degrees].
const MOON_HALF_SIZE: f32 = 0.084;
const GLARE_HALF_SIZE: f32 = 2.14;
/// How bright stars and glare are, in display values [NVForever has a quarter and an eighth in
/// linear light].
const STAR_LIGHT: f32 = 0.53;
const GLARE_LIGHT: f32 = 0.38;
/// The sun quad's half-size as a fraction of its distance (the texture has a soft rim).
const SUN_HALF_SIZE: f32 = 0.06;

#[derive(Clone, Copy, Debug)]
struct Sun {
    disc: Vec3,
    to_light: Vec3,
    alpha: f32,
}

// Sun::Update (@fnv 0x00641830, decomp fallout_shared/sky/sun.cpp). The disc rises
// and falls while the directional light aims along a separate, continuous path.
// FalloutNV.esm fSun{X,Y,Z}Extreme and the executable's fSunAlphaTransTime
// (decomp generated/setting_float_initializers.cpp @fnv 0x00f590a0, default 2 h).
fn sun_at(d: &SkyData, hour: f32) -> Sun {
    const X: f32 = 800.0;
    const Y: f32 = -100.0;
    const Z: f32 = -100.0;
    const TRANSITION: f32 = 2.0;
    let begin = (d.sunrise.0 + d.sunrise.1 - TRANSITION) * 0.5;
    let end = (d.sunset.0 + d.sunset.1 + TRANSITION) * 0.5;
    let h = hour.rem_euclid(24.0);
    let day = (end - begin).clamp(0.001, 23.999);
    let x = if begin < h && h < end {
        (1.0 - 2.0 * ((h - begin) / day)) * X
    } else {
        let elapsed = if h >= end { h - end } else { 24.0 - end + h };
        (2.0 * (elapsed / (24.0 - day)) - 1.0) * X
    };
    // Both original ramps are open intervals. The exact endpoints keep the
    // original initial alpha of 1, outside the interval the disc is culled.
    let alpha = if h < begin || h > end {
        0.0
    } else if begin < h && h < begin + TRANSITION {
        (h - begin) / TRANSITION
    } else if end - TRANSITION < h && h < end {
        1.0 - (h - (end - TRANSITION)) / TRANSITION
    } else {
        1.0
    };
    Sun {
        disc: Vec3::new(x, Y, X - x.abs()).normalize(),
        // NiDirectionalLight::UpdateWorldData (@fnv 0x00a75cb0, decomp
        // gamebryo2.2/corelibs/nimain/nidirectionallight.cpp) reads column 0,
        // (-x, Y, Z). The shader needs the vector back towards the light.
        to_light: Vec3::new(x, -Y, -Z).normalize(),
        alpha,
    }
}

pub struct Sky {
    pub data: SkyData,
    /// Dome (cell 0) and cloud layers 0-3 (cells 1-4).
    parts: Vec<(u8, GpuPart)>,
    /// The night's, with their texture.
    stars: Vec<(usize, GpuPart)>,
    glare_texture: Option<usize>,
    moon_textures: [Option<usize>; 8],
    /// Per weather, the texture of each cloud layer.
    cloud_textures: Vec<[Option<usize>; 4]>,
    sun_texture: Option<usize>,
    sun_quad: Option<GpuPart>,
    /// Dome radius in model units (scaled to the far distance when drawn).
    radius: f32,
}

/// Turns a quad's +z towards the eye, its top up, seen in direction `dir`.
fn facing(dir: Vec3) -> Quat {
    let right = dir.cross(Vec3::Z).try_normalize().unwrap_or(Vec3::X);
    Quat::from_mat3(&glam::Mat3::from_cols(right, right.cross(dir), -dir))
}

/// What the sky gives a frame.
#[derive(Clone, Debug)]
pub struct SkyFrame {
    pub weather: usize,
    /// The weather fading out and how far the change is (0 to 1): its clouds are drawn
    /// fading out under the new ones'.
    pub previous: Option<(usize, f32)>,
    pub hour: f32,
    /// Game days passed, for the moon's phase.
    pub days: f32,
    pub light: Lighting,
    pub clear: [f32; 4],
    horizon: [f32; 3],
    lower: [f32; 3],
    upper: [f32; 3],
    sun_color: [f32; 3],
    sun: Sun,
    moon_dir: Vec3,
    /// Height on the angular path used for stars and moon, degrees over the horizon.
    sun_height: f32,
    stars: [f32; 3],
    glare: f32,
    clouds: [[f32; 3]; 4],
}

/// A sky batch's positions (in the file's steps) and colours; the sky shader reads no more.
fn dome_part(cooked: &CookedCell, b: &nvv_cooked::Batch) -> Part {
    let page = &cooked.pages[b.page as usize];
    let short = |v: &[u8], at: usize| i16::from_le_bytes([v[at], v[at + 1]]) as f32;
    let mut part = Part { alpha: Some(Alpha::Blend), ..Default::default() };
    let mut place = std::collections::HashMap::new();
    for &i in &page.indices[b.lods[0].first as usize..(b.lods[0].first + b.lods[0].count) as usize] {
        let at = *place.entry(i).or_insert_with(|| {
            let v = &page.vertices[i as usize * nvv_cooked::VERTEX_BYTES..][..nvv_cooked::VERTEX_BYTES];
            part.positions.push([short(v, 0), short(v, 2), short(v, 4)]);
            part.uvs.push([0, 2].map(|k| short(v, nvv_cooked::UV_AT + k) * b.uv_scale()));
            part.colors.push(v[nvv_cooked::COLOR_AT..].try_into().unwrap());
            part.positions.len() as u32 - 1
        });
        part.indices.push(at);
    }
    part
}

impl Sky {
    /// Loads `dir/sky/sky.txt` and `sky.nvc` and uploads the domes and textures; None when
    /// the folder has no sky.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<Sky, String>> {
        let text = nvv_cooked::files::read_to_string(dir.join("sky").join("sky.txt")).ok()?;
        Some(Self::load_from(r, dir, &text))
    }

    fn load_from(r: &mut Renderer, dir: &Path, text: &str) -> Result<Sky, String> {
        let data = SkyData::read(text).map_err(|e| e.to_string())?;
        let sources = nvv_cooked::files::read_to_string(dir.join(nvv_cooked::emittance::FILE)).unwrap_or_default();
        r.emittance = nvv_cooked::emittance::Emittance::new(nvv_cooked::emittance::read(&sources));
        let bytes = nvv_cooked::files::read(dir.join("sky").join("sky.nvc")).map_err(|e| format!("sky.nvc: {e}"))?;
        let cooked = CookedCell::from_bytes(&bytes).map_err(|e| format!("sky.nvc: {e}"))?;
        let mut parts = Vec::new();
        let mut radius: f32 = 1.0;
        let load_tex = |r: &mut Renderer, name: &Option<String>| -> Option<usize> {
            let name = name.as_ref()?;
            if let Some(known) = r.textures.lookup(name) {
                return known;
            }
            let bytes = nvv_cooked::read_texture(dir, name)?;
            let gl = &r.gl;
            r.textures.load_dds(gl, name, &bytes, 0)
        };
        let mut stars = Vec::new();
        for b in &cooked.batches {
            if b.cell == model::STARS_CELL {
                if let Some(tex) = load_tex(r, &cooked.textures.get(b.texture as usize).cloned()) {
                    stars.push((tex, r.upload_part(&dome_part(&cooked, b), None)?));
                }
                continue;
            }
            let part = r.upload_part(&dome_part(&cooked, b), None)?;
            if b.cell == 0 {
                radius = radius.max(b.radius);
            }
            parts.push((b.cell, part));
        }
        let cloud_textures = data.weathers.iter().map(|w| std::array::from_fn(|l| load_tex(r, &w.cloud_textures[l]))).collect();
        let sun_texture = load_tex(r, &data.sun_texture);
        let glare_texture = load_tex(r, &data.glare_texture);
        let moon_textures = std::array::from_fn(|i| load_tex(r, &data.moon_textures[i]));
        let sun_quad = sun_texture.or(glare_texture).or(moon_textures[0]).map(|_| {
            let part = Part {
                positions: vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 4],
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                colors: vec![[255; 4]; 4],
                indices: vec![0, 1, 2, 0, 2, 3],
                ..Default::default()
            };
            r.upload_part(&part, None)
        });
        let sun_quad = sun_quad.transpose()?;
        Ok(Sky { data, parts, stars, glare_texture, moon_textures, cloud_textures, sun_texture, sun_quad, radius })
    }

    /// Triangles drawn per frame (dome, clouds, sun).
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|(_, p)| p.triangles()).sum::<usize>() + self.stars.iter().map(|(_, p)| p.triangles()).sum::<usize>() + self.sun_quad.as_ref().map_or(0, |p| p.triangles())
    }

    /// Light, fog, sky colours and grade at `hour` (0..24). `base` gives the fog distances.
    pub fn frame(&self, hour: f32, base: &Lighting) -> Option<SkyFrame> {
        let d = &self.data;
        let w = d.weather_at(hour)?;
        let index = d.weathers.iter().position(|x| std::ptr::eq(x, w))?;
        Some(self.frame_of(hour, base, index, None))
    }

    /// [`Sky::frame`] for weather `index` (the weather system's), during a change from
    /// `previous` (its index and how far the change is, 0 to 1): every colour, the light,
    /// the fog and the grade crossfade.
    pub fn frame_of(&self, hour: f32, base: &Lighting, index: usize, previous: Option<(usize, f32)>) -> SkyFrame {
        let d = &self.data;
        let w = &d.weathers[index.min(d.weathers.len() - 1)];
        let from = previous.and_then(|(p, k)| Some((d.weathers.get(p)?, k.clamp(0.0, 1.0))));
        let mix3 = |now: [f32; 3], was: Option<[f32; 3]>, k: f32| match was {
            Some(a) => [a[0] + (now[0] - a[0]) * k, a[1] + (now[1] - a[1]) * k, a[2] + (now[2] - a[2]) * k],
            None => now,
        };
        let k = from.map_or(1.0, |f| f.1);
        let col = |ty: usize| mix3(w.color(d, ty, hour), from.map(|f| f.0.color(d, ty, hour)), k);
        let sun = sun_at(d, hour);
        let orbit = Vec3::from(d.sun_direction(hour, SUN_SOUTH_DEG.to_radians()));
        let fog = col(model::FOG);
        // The weather's fog distances, crossfaded from the last weather's as its colours.
        let base_fog = (base.fog_near, base.fog_far);
        let dist = |x: &model::SkyWeather| SkyData::edge_of(d.haze_at(x, hour), base_fog);
        // A weather without fog: its curve begins where the other's does and never rises.
        let haze = |x: &model::SkyWeather| d.haze_at(x, hour).unwrap_or(crate::NO_HAZE);
        let haze = match from {
            Some((f, k)) => {
                let (a, b) = (haze(f), haze(w));
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
            }
            None => haze(w),
        };
        let (fog_near, fog_far) = match from {
            Some((f, k)) => {
                let (a, b) = (dist(f), dist(w));
                (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
            }
            None => dist(w),
        };
        // The sky's own brightness, and the sun's against the Mojave's clear weather.
        let level = {
            let now = w.grade(d, hour);
            let was = from.map_or((now, 1.0), |(f, k)| (f.grade(d, hour), k));
            let mix = |a: f32, b: f32| a + (b - a) * was.1;
            (mix(was.0.sky, now.sky), mix(was.0.sun, now.sun))
        };
        let lit = |c: [f32; 3]| c.map(|v| v * level.0);
        let light = Lighting {
            sun_dir: sun.to_light,
            sun_col: Vec3::from(col(model::SUNLIGHT)) * level.1,
            ambient: Vec3::from(col(model::AMBIENT)),
            fog_col: Vec3::from(fog),
            fog_near,
            fog_far,
            haze,
            grade: {
                let now = w.grade(d, hour).affine();
                match from {
                    Some((f, k)) => {
                        let was = f.grade(d, hour).affine();
                        std::array::from_fn(|i| was[i] + (now[i] - was[i]) * k)
                    }
                    None => now,
                }
            },
            ..Lighting::default()
        };
        SkyFrame {
            weather: index,
            previous: previous.filter(|_| from.is_some()),
            hour,
            days: 0.0,
            light,
            clear: [fog[0], fog[1], fog[2], 1.0],
            horizon: lit(col(model::HORIZON)),
            lower: lit(col(model::SKY_LOWER)),
            upper: lit(col(model::SKY_UPPER)),
            sun_color: col(model::SUN),
            sun,
            moon_dir: -orbit,
            sun_height: orbit.z.clamp(-1.0, 1.0).asin().to_degrees(),
            stars: col(model::STARS),
            glare: from.map_or(w.glare as f32, |(f, k)| f.glare as f32 + (w.glare as f32 - f.glare as f32) * k) / 54.0,
            clouds: std::array::from_fn(|l| w.cloud_color(d, l, hour).map(|v| v * w.grade(d, hour).sky)),
        }
    }

    /// The horizon colour at this frame's hour (what reflective water mirrors).
    pub fn horizon(f: &SkyFrame) -> [f32; 3] {
        f.horizon
    }

    pub fn weather_name(&self, f: &SkyFrame) -> &str {
        &self.data.weathers[f.weather].name
    }

    /// Draws the dome, the sun and the cloud layers around `camera`, inside `far`, on the far
    /// plane. Call after the opaque world (`cooked::draw_world` does). `seconds` real ones move
    /// the clouds.
    pub fn draw(&self, r: &mut Renderer, f: &SkyFrame, camera: Vec3, far: f32, seconds: f32) {
        if crate::without::left_out(3) {
            return;
        }
        let scale = far * 0.5 / self.radius;
        let model = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::IDENTITY, camera);
        for (cell, part) in &self.parts {
            if *cell == 0 {
                r.draw_sky(part, &model, SkyPaint::Dome { horizon: f.horizon, lower: f.lower, upper: f.upper, color: [1.0; 4] });
            }
        }
        let billboard = |dir: Vec3, half: f32| {
            let dist = far * 0.45;
            Mat4::from_scale_rotation_translation(Vec3::splat(dist * half), facing(dir), camera + dir * dist)
        };
        // Stars and moon as NVForever's sky has them (engine/nvforever/src/sky.rs): the stars
        // come out as the sun goes 12 degrees under, the moon stands across from it.
        let night = model::smoothstep(0.0, -12.0, f.sun_height);
        if night > 0.0 {
            let c = f.stars.map(|v| v * night * STAR_LIGHT);
            for (tex, part) in &self.stars {
                r.draw_sky(part, &model, SkyPaint::Textured { texture: *tex, color: [c[0], c[1], c[2], 1.0], scroll: 0.0, add: true });
            }
        }
        let moonlight = model::smoothstep(5.0, -6.0, f.sun_height);
        if let (Some(q), Some(tex), true) = (&self.sun_quad, self.moon_textures[self.data.moon_phase(f.days)], moonlight > 0.0 && f.moon_dir.z > -0.1) {
            r.draw_sky(q, &billboard(f.moon_dir, MOON_HALF_SIZE), SkyPaint::Textured { texture: tex, color: [1.0, 1.0, 1.0, moonlight], scroll: 0.0, add: false });
        }
        if let Some(tex) = self.sun_texture.filter(|_| f.sun.alpha > 0.0) {
            if let Some(q) = &self.sun_quad {
                let c = f.sun_color;
                r.draw_sky(q, &billboard(f.sun.disc, SUN_HALF_SIZE), SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], f.sun.alpha], scroll: 0.0, add: false });
            }
        }
        // The clouds: during a change the old weather's fading out under the new one's
        // coming in.
        let (now, was) = match f.previous {
            Some((p, k)) => (k, Some((p, 1.0 - k))),
            None => (1.0, None),
        };
        for (cell, part) in &self.parts {
            let layer = (*cell as usize).wrapping_sub(1);
            if layer < 4 {
                if let Some((p, a)) = was {
                    if let Some(tex) = self.cloud_textures.get(p).and_then(|t| t[layer]) {
                        let w = &self.data.weathers[p];
                        let c = w.cloud_color(&self.data, layer, f.hour).map(|v| v * w.grade(&self.data, f.hour).sky);
                        r.draw_sky(part, &model, SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], a], scroll: w.cloud_offset(layer, seconds), add: false });
                    }
                }
                if let Some(tex) = self.cloud_textures[f.weather][layer] {
                    let c = f.clouds[layer];
                    let scroll = self.data.weathers[f.weather].cloud_offset(layer, seconds);
                    r.draw_sky(part, &model, SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], now], scroll, add: false });
                }
            }
        }
        // The glare over them all.
        if let (Some(q), Some(tex), true) = (&self.sun_quad, self.glare_texture, f.sun.alpha > 0.0 && f.glare > 0.0) {
            let c = f.sun_color.map(|v| v * GLARE_LIGHT * f.glare);
            r.draw_sky(q, &billboard(f.sun.disc, GLARE_HALF_SIZE), SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], f.sun.alpha], scroll: 0.0, add: true });
        }
    }
}

/// The light of an interior cell (XCLL): ambient and directional colours, the directional
/// light's rotation (xy about the vertical, z up from the horizontal, degrees [hypothesis:
/// xEdit names only]), and its fog's colour behind all. No grade.
pub fn interior_light(i: &nvv_cooked::interiors::Interior) -> (Lighting, [f32; 4]) {
    cell_light(i, i.baked)
}

/// A room's fog as [`Lighting::haze`]: near, far and power, none where its ends are not apart.
fn room_haze(near: f32, far: f32, power: f32) -> [f32; 3] {
    if far > near + 1.0 { [near, far, if power > 0.0 { power } else { 1.0 }] } else { crate::NO_HAZE }
}

fn cell_light(i: &nvv_cooked::interiors::Interior, baked: bool) -> (Lighting, [f32; 4]) {
    let c = |v: [u8; 3]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32) / 255.0;
    let (yaw, pitch) = ((i.rotation_xy as f32).to_radians(), (i.rotation_z as f32).to_radians());
    let dir = Vec3::new(pitch.cos() * yaw.sin(), pitch.cos() * yaw.cos(), pitch.sin().abs().max(0.2)).normalize();
    let fog = c(i.fog);
    // The room's own faint fog (XCLL under its template), as the original draws it: back in on
    // the user's word of 2026-12-25 ("look as close to pc as possible").
    let haze = room_haze(i.fog_near, i.fog_far, i.fog_power);
    let (near, far) = (1.0e6, 2.0e6);
    let grade = i.grade.map_or(crate::NO_GRADE, |g| g.affine());
    let light = if baked {
        let s = nvv_cooked::interiors::LIGHT_BAKE_SCALE;
        Lighting { sun_dir: dir, sun_col: Vec3::ZERO, ambient: Vec3::splat(s), fog_col: fog, fog_near: near, fog_far: far, haze, grade, ..Lighting::default() }
    } else {
        Lighting { sun_dir: dir, sun_col: c(i.directional), ambient: c(i.ambient), fog_col: fog, fog_near: near, fog_far: far, haze, grade, ..Lighting::default() }
    };
    (light, [fog.x, fog.y, fog.z, 1.0])
}

/// The light actors take in an interior: the cell's own XCLL ambient and directional light
/// (the baked vertex light is the static geometry's only), and its grade.
pub fn interior_actor_light(i: &nvv_cooked::interiors::Interior) -> Lighting {
    cell_light(i, false).0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn climate() -> SkyData {
        SkyData { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..SkyData::default() }
    }

    #[test]
    fn disc_and_light_have_separate_paths() {
        let d = climate();
        let noon = sun_at(&d, 13.0);
        assert_eq!(noon.disc, Vec3::new(0.0, -100.0, 800.0).normalize());
        assert_eq!(noon.to_light, Vec3::new(0.0, 100.0, 100.0).normalize());
        assert_eq!(sun_at(&d, 9.5).disc, Vec3::new(400.0, -100.0, 400.0).normalize());
        for h in [6.0, 20.0, 24.0] {
            let before = sun_at(&d, h - 0.001).to_light;
            let after = sun_at(&d, h + 0.001).to_light;
            assert!(before.dot(after) > 0.99999, "light flipped at {h}");
        }
    }

    #[test]
    fn disc_and_glare_alpha_follow_the_climate_midpoints() {
        let mut d = climate();
        for (h, alpha) in [(5.9, 0.0), (6.5, 0.25), (7.0, 0.5), (8.0, 1.0), (18.0, 1.0), (19.5, 0.25), (20.1, 0.0)] {
            assert_eq!(sun_at(&d, h).alpha, alpha);
        }
        d.sunrise = (4.0, 7.0);
        d.sunset = (20.0, 21.0);
        assert_eq!(sun_at(&d, 5.5).alpha, 0.5);
        assert_eq!(sun_at(&d, 20.5).alpha, 0.5);
    }

    #[test]
    fn actors_keep_cell_light_when_static_geometry_is_baked() {
        let i = nvv_cooked::interiors::Interior {
            baked: true, ambient: [0, 255, 0], directional: [255, 0, 0], ..Default::default()
        };
        let actor = interior_actor_light(&i);
        assert_eq!((actor.ambient, actor.sun_col), (Vec3::Y, Vec3::X));
        let world = interior_light(&i).0;
        assert_eq!((world.ambient, world.sun_col), (Vec3::splat(2.0), Vec3::ZERO));
    }

    #[test]
    fn a_room_has_its_own_fog_for_places_and_people() {
        // The Goodsprings store's (its template's far end): faint, and never whole.
        let i = nvv_cooked::interiors::Interior { baked: true, fog_near: 128.0, fog_far: 10000.0, fog_power: 0.6, ..Default::default() };
        for l in [interior_light(&i).0, interior_actor_light(&i)] {
            assert_eq!(l.fog_share(100.0), l.fog_share(128.0));
            assert!(l.fog_share(128.0) < 0.01);
            assert!((l.fog_share(1000.0) - 0.233).abs() < 0.01, "{}", l.fog_share(1000.0));
        }
        let none = nvv_cooked::interiors::Interior::default();
        assert!(interior_light(&none).0.fog_share(3000.0) < 0.01);
    }
}
