//! Water surfaces of the cooked worldspace (`cooked/water/water.txt`): one flat quad per cell
//! at its water height, merged per 8 × 8 cells and water type, drawn blended after the opaque
//! and alpha-tested world. The look follows the water type (WATR): the deep and shallow
//! colours, the sky's horizon colour (reflective types) or the reflection colour by a Fresnel
//! term, two layers of the noise texture scrolling with the wind for ripples, a sun highlight,
//! the scene's fog and colour grade. A simplification of NVForever's model (world.md §6 "How
//! the engine draws water"): how deep the land lies under it is cooked, a point every 256 units
//! (`nvv_cooked::water::DepthMap`), so it thins out and pales toward the shore; and it mirrors
//! what the last frame's small picture ([`crate::glass`]) shows where the mirrored view goes,
//! one texture read, in place of the original's second drawing of the world.

use crate::{GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::water::{DepthMap, WaterCell, WaterData, WaterLook};
use nvv_mesh::Part;
use std::collections::BTreeMap;
use std::path::Path;

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp vec3 u_origin;
uniform highp vec3 u_camera;
//FOG
uniform highp float u_uv_scale;
uniform highp vec4 u_scroll;
uniform highp vec2 u_uv_origin;
attribute highp vec3 a_pos;
attribute highp vec2 a_uv;
varying highp vec2 v_shore;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
void main() {
    highp vec3 wp = a_pos + u_origin;
    gl_Position = u_viewproj * vec4(wp, 1.0);
    v_view = u_camera - wp;
    v_shore = a_uv;
    // Texture coordinates continue across blocks: the block origin enters as its fraction
    // of a repeat (u_uv_origin), so they stay small for mediump-friendly sampling.
    v_uv1 = a_pos.xy * u_uv_scale + u_uv_origin + u_scroll.xy;
    v_uv2 = (a_pos.xy * u_uv_scale + u_uv_origin) * 1.73 + u_scroll.zw;
    v_fog = fog_share(length(v_view));
}
"#;

const FS: &str = r#"
uniform sampler2D u_noise;
uniform sampler2D u_depth;
uniform sampler2D u_behind;
uniform highp mat4 u_seen;
uniform highp vec3 u_camera;
uniform mediump float u_mirror;
varying highp vec2 v_shore;
uniform lowp vec3 u_deep;
uniform lowp vec3 u_shallow;
uniform lowp vec3 u_reflect;
uniform mediump vec3 u_sun_dir;
uniform lowp vec3 u_sun_col;
uniform lowp vec3 u_fog_col;
uniform mediump vec4 u_params;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
void main() {
    // Ripples fade out with distance, where the repeating noise would show as a grid.
    highp float dist = length(v_view);
    mediump float fade = clamp(1.0 - dist * (1.0 / 9000.0), 0.0, 1.0);
    mediump vec2 ripple = texture2D(u_noise, v_uv1).rg + texture2D(u_noise, v_uv2).gb - 1.0;
    mediump vec3 n = normalize(vec3(ripple * (0.3 * fade), 1.0));
    mediump vec3 v = normalize(v_view);
    mediump float c = max(dot(n, v), 0.0);
    mediump float k = 1.0 - c;
    mediump float fresnel = 0.02 + 0.98 * k * k * k * k * k;
    mediump float r = clamp(fresnel * u_params.y + u_params.x * 0.25, 0.0, 1.0);
    // The way through the water under this point, longer at a slant: how thick it looks.
    mediump float root = texture2D(u_depth, v_shore).r;
    highp float way = root * root * 1024.0 / max(c, 0.25);
    mediump float thick = way / (way + 160.0);
    mediump vec3 body = mix(u_shallow, u_deep, clamp(thick * 1.15 - 0.1, 0.0, 1.0));
    // What the mirrored view meets, taken to stand several times as far off as the water is:
    // at just as far again every point looked up the horizon's row, smeared down the lake.
    highp vec3 up = vec3(-v_view.xy / max(dist, 1.0) + n.xy * 0.35, abs(v_view.z) / max(dist, 1.0));
    highp vec4 there = u_seen * vec4(u_camera - v_view + up * (1500.0 + dist * 5.0), 1.0);
    highp vec2 at = there.xy / max(there.w, 1.0) * 0.5 + 0.5;
    // Past the picture's sides its last column stands in: a fade there showed as bright sky.
    mediump vec2 edge = clamp(vec2(0.62 - abs(at.x - 0.5), min(at.y, 1.0 - at.y)) * 8.0, 0.0, 1.0);
    // Its alpha: none where the interface lay over the picture.
    mediump vec4 seen = texture2D(u_behind, at);
    mediump float held = u_mirror * edge.x * edge.y * step(1.0, there.w) * seen.a;
    mediump vec3 mirrored = seen.rgb;
    mediump vec3 col = mix(body, u_reflect, r * (1.0 - held));
    mediump float s = max(dot(reflect(-u_sun_dir, n), v), 0.0);
    col += u_sun_col * pow(s, u_params.w) * 0.8;
    // The view ray crosses more water the farther the surface is: opaque within ~1,500
    // units (the game's lake goes opaque over its fog's near-to-far ramp, world.md §6).
    mediump float a = max(mix(u_params.z, 1.0, fresnel), clamp(u_params.z + dist * (1.0 / 1500.0), 0.0, 1.0));
    // At the shore it thins away, whatever it mirrors.
    a *= clamp(thick * 3.0, 0.0, 1.0);
    mediump vec3 f = mix(col, u_fog_col, v_fog);
    mediump vec3 graded = vec3(dot(u_grade_r, f) + u_grade_off.r, dot(u_grade_g, f) + u_grade_off.g, dot(u_grade_b, f) + u_grade_off.b);
    // The mirrored picture has its fog and grade already.
    gl_FragColor = vec4(mix(graded, mirrored, r * held * (1.0 - v_fog)), max(a, v_fog));
}
"#;

struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    origin: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    haze: Option<glow::UniformLocation>,
    uv_scale: Option<glow::UniformLocation>,
    uv_origin: Option<glow::UniformLocation>,
    scroll: Option<glow::UniformLocation>,
    noise: Option<glow::UniformLocation>,
    depth: Option<glow::UniformLocation>,
    behind: Option<glow::UniformLocation>,
    seen: Option<glow::UniformLocation>,
    mirror: Option<glow::UniformLocation>,
    deep: Option<glow::UniformLocation>,
    shallow: Option<glow::UniformLocation>,
    reflect: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    params: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
}

/// Cells per side of a merged water block.
const BLOCK: i32 = 8;

struct Block {
    look: usize,
    origin: Vec3,
    center: Vec3,
    radius: f32,
    part: GpuPart,
}

pub struct Water {
    pub data: WaterData,
    by_cell: BTreeMap<(i32, i32), WaterCell>,
    blocks: Vec<Block>,
    /// The placed waters' surfaces, by index into `data.pools`.
    pool_blocks: Vec<(usize, Block)>,
    /// The place drawn: whether the cells' water shows there, and its pools in the world.
    cells_here: bool,
    here: Vec<usize>,
    noise: Vec<Option<usize>>,
    /// The depths under the cells ([`Atlas`]).
    depths: Option<usize>,
    program: glow::Program,
    u: Uniforms,
}

/// The depth tiles side by side in one square texture, and under them a row that goes from no
/// depth to the deepest, for the placed waters.
struct Atlas {
    side: u32,
    across: usize,
}

impl Atlas {
    fn of(tiles: usize) -> Atlas {
        let mut side = 64;
        while (side as usize / DepthMap::TILE) * ((side as usize - 1) / DepthMap::TILE) < tiles {
            side *= 2;
        }
        Atlas { side, across: side as usize / DepthMap::TILE }
    }

    fn pixels(&self, map: &DepthMap) -> Vec<u8> {
        let (side, t) = (self.side as usize, DepthMap::TILE);
        let mut out = vec![255; side * side];
        for (k, tile) in map.tiles.chunks_exact(t * t).enumerate() {
            let (x, y) = (k % self.across * t, k / self.across * t);
            for (row, line) in tile.chunks_exact(t).enumerate() {
                out[(y + row) * side + x..][..t].copy_from_slice(line);
            }
        }
        for (x, p) in out[(side - 1) * side..].iter_mut().enumerate() {
            *p = (x * 255 / (side - 1)) as u8;
        }
        out
    }

    /// Where `u`, `v` (0-1) of cell `tile` is, from the middle of its first texel to its last's.
    fn at(&self, tile: usize, u: f32, v: f32) -> [f32; 2] {
        let (x, y) = (tile % self.across * DepthMap::TILE, tile / self.across * DepthMap::TILE);
        let last = (DepthMap::TILE - 1) as f32;
        [(x as f32 + 0.5 + u * last) / self.side as f32, (y as f32 + 0.5 + v * last) / self.side as f32]
    }

    fn deep(&self, depth: f32) -> [f32; 2] {
        let share = DepthMap::encode(depth) as f32 / 255.0;
        [(0.5 + share * (self.side - 1) as f32) / self.side as f32, 1.0 - 0.5 / self.side as f32]
    }
}

/// Per-frame inputs from the sky.
#[derive(Clone, Copy, Debug)]
pub struct WaterLight {
    /// The sky colour reflective water mirrors (the horizon's).
    pub sky: [f32; 3],
    /// Real seconds, for the ripples.
    pub seconds: f32,
}

impl Water {
    /// Loads `dir/water/water.txt`, builds and uploads the blocks; None when there is none.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<Water, String>> {
        let text = nvv_cooked::files::read_to_string(dir.join("water").join("water.txt")).ok()?;
        Some(Self::load_from(r, dir, &text))
    }

    fn load_from(r: &mut Renderer, dir: &Path, text: &str) -> Result<Water, String> {
        let mut data = WaterData::read(text).map_err(|e| e.to_string())?;
        // The placed waters come with looks of their own.
        if let Ok(text) = nvv_cooked::files::read_to_string(dir.join("water").join("placed.txt")) {
            let placed = WaterData::read(&text).map_err(|e| format!("placed {e}"))?;
            let first = data.types.len() as u16;
            data.types.extend(placed.types);
            data.pools = placed.pools;
            data.pools.iter_mut().for_each(|p| p.look += first);
        }
        let atlas = Atlas::of(data.cells.len());
        let map = nvv_cooked::files::read(dir.join(DepthMap::FILE)).ok().and_then(|b| DepthMap::read(&b)).filter(|m| m.tiles.len() == data.cells.len() * DepthMap::TILE * DepthMap::TILE);
        let depths = map.and_then(|m| r.textures.load_grey(&r.gl, "water depths", atlas.side, atlas.side, &atlas.pixels(&m)));
        let mut groups: BTreeMap<(i32, i32, u16), Vec<(usize, i32, i32, f32)>> = BTreeMap::new();
        for (tile, c) in data.cells.iter().enumerate() {
            let key = (c.grid.0.div_euclid(BLOCK), c.grid.1.div_euclid(BLOCK), c.look);
            groups.entry(key).or_default().push((tile, c.grid.0, c.grid.1, c.height));
        }
        let mut blocks = Vec::new();
        for ((bx, by, look), cells) in groups {
            let origin = Vec3::new((bx * BLOCK) as f32 * 4096.0, (by * BLOCK) as f32 * 4096.0, 0.0);
            let mut part = Part::default();
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for (tile, x, y, h) in cells {
                let x0 = x as f32 * 4096.0 - origin.x;
                let y0 = y as f32 * 4096.0 - origin.y;
                let base = part.positions.len() as u32;
                for (dx, dy) in [(0.0, 0.0), (4096.0, 0.0), (4096.0, 4096.0), (0.0, 4096.0)] {
                    let p = [x0 + dx, y0 + dy, h];
                    lo = lo.min(Vec3::from(p));
                    hi = hi.max(Vec3::from(p));
                    part.positions.push(p);
                    part.normals.push([0.0, 0.0, 1.0]);
                    part.uvs.push(atlas.at(tile, dx / 4096.0, dy / 4096.0));
                    part.colors.push([255; 4]);
                }
                part.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            let gpu = r.upload_part(&part, None)?;
            blocks.push(Block { look: look as usize, origin, center: origin + (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5, part: gpu });
        }
        let mut pool_blocks = Vec::new();
        for (k, p) in data.pools.iter().enumerate().filter(|(_, p)| !p.corners.is_empty()) {
            let origin = Vec3::from(p.centre);
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            let mut part = Part::default();
            for c in &p.corners {
                let at = Vec3::from(*c) - origin;
                (lo, hi) = (lo.min(at), hi.max(at));
                part.indices.push(part.positions.len() as u32);
                part.positions.push(at.to_array());
                part.normals.push([0.0, 0.0, 1.0]);
                part.uvs.push(atlas.deep(if p.half[0] > 0.0 { p.surface() - (p.centre[2] - p.half[2]) } else { 128.0 }));
                part.colors.push([255; 4]);
            }
            let gpu = r.upload_part(&part, None)?;
            pool_blocks.push((k, Block { look: p.look as usize, origin, center: origin + (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5, part: gpu }));
        }
        let mut noise = Vec::new();
        for t in &data.types {
            noise.push(t.noise_texture.as_ref().and_then(|name| {
                if let Some(known) = r.textures.lookup(name) {
                    return known;
                }
                let bytes = nvv_cooked::read_texture(dir, name)?;
                let gl = &r.gl;
                r.textures.load_dds(gl, name, &bytes, 0)
            }));
        }
        let (program, u) = unsafe { build(r)? };
        let by_cell = data.cells.iter().map(|c| (c.grid, *c)).collect();
        Ok(Water { data, by_cell, blocks, pool_blocks, cells_here: true, here: Vec::new(), noise, depths, program, u })
    }

    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// Where the player is: `cells`, whether the cooked cells' water lies there; `state`,
    /// whether a placed water is in the world now (`None`: the game does not hold it, and it
    /// stays as it was placed).
    pub fn set_here(&mut self, place: Place, cells: bool, state: impl Fn(u32) -> Option<bool>) {
        self.cells_here = cells;
        self.here.clear();
        self.here.extend(self.data.pools.iter().enumerate().filter(|(_, p)| p.place == place && state(p.form_id).unwrap_or(!p.off)).map(|(k, _)| k));
    }

    /// The water `p` is in or over: its surface and look. The highest placed water, which
    /// counts only down to its bottom, else the cell's (NVForever fnv-phys water.rs
    /// `water_surface_with_receiver`).
    fn over(&self, p: Vec3) -> Option<(f32, usize)> {
        let placed = self.here.iter().map(|&k| &self.data.pools[k]).filter(|w| w.holds_below(p.to_array())).map(|w| (w.surface(), w.look as usize)).reduce(|a, b| if b.0 > a.0 { b } else { a });
        placed.or_else(|| self.cell_at(p.x, p.y).filter(|_| self.cells_here).map(|c| (c.height, c.look as usize)))
    }

    pub fn surface_at(&self, p: Vec3) -> Option<f32> {
        self.over(p).map(|w| w.0)
    }

    /// The editor ID of the water type at `p` (its WATR record), for its rads.
    pub fn type_name_at(&self, p: Vec3) -> Option<&str> {
        self.over(p).and_then(|(_, look)| self.data.types.get(look)).map(|t| t.name.as_str())
    }

    pub fn look_under(&self, p: Vec3) -> Option<&WaterLook> {
        self.over(p).filter(|w| p.z < w.0).and_then(|(_, look)| self.data.types.get(look))
    }

    fn cell_at(&self, x: f32, y: f32) -> Option<&WaterCell> {
        let cell = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
        self.by_cell.get(&cell)
    }

    /// Draws the blocks within `light.fog_far` and the frustum `planes`. Blended, depth
    /// tested, no depth writes.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, planes: &[glam::Vec4; 6], camera: Vec3, light: &Lighting, wl: &WaterLight) {
        if crate::without::left_out(4) {
            return;
        }
        let visible = |b: &Block| {
            b.center.distance(camera) - b.radius < light.fog_far && planes.iter().all(|p| p.truncate().dot(b.center) + p.w >= -b.radius * p.truncate().length())
        };
        let shown = || {
            let cells = self.blocks.iter().filter(|_| self.cells_here);
            cells.chain(self.pool_blocks.iter().filter(|(k, _)| self.here.contains(k)).map(|(_, b)| b)).filter(|b| visible(b))
        };
        if shown().next().is_none() {
            return;
        }
        let gl = &r.gl;
        let u = &self.u;
        unsafe {
            use glow::HasContext;
            gl.use_program(Some(self.program));
            gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
            gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
            gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
            gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
            crate::set_haze(gl, &u.haze, light);
            gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
            gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
            gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
            gl.uniform_1_i32(u.noise.as_ref(), 0);
            gl.uniform_1_i32(u.depth.as_ref(), 1);
            gl.uniform_1_i32(u.behind.as_ref(), 2);
            r.mirrors.set(true);
            let (behind, seen) = r.behind.unwrap_or((r.textures.white(), Mat4::IDENTITY));
            gl.uniform_1_f32(u.mirror.as_ref(), if r.behind.is_some() { 1.0 } else { 0.0 });
            gl.uniform_matrix_4_f32_slice(u.seen.as_ref(), false, &seen.to_cols_array());
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, Some(behind));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.depths.map_or(r.textures.white(), |i| r.textures.get(i))));
            gl.active_texture(glow::TEXTURE0);
            crate::set_grade(gl, &u.grade, &light.grade);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            let mut current_look = usize::MAX;
            for b in shown() {
                if b.look != current_look {
                    current_look = b.look;
                    set_look(gl, u, &self.data.types[b.look], wl);
                    let tex = self.noise[b.look].map_or(r.textures.white(), |i| r.textures.get(i));
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                }
                gl.uniform_3_f32(u.origin.as_ref(), b.origin.x, b.origin.y, b.origin.z);
                let scale = uv_scale(&self.data.types[b.look]);
                let frac = |v: f32| ((v as f64 * scale as f64).rem_euclid(1.0)) as f32;
                gl.uniform_2_f32(u.uv_origin.as_ref(), frac(b.origin.x), frac(b.origin.y));
                crate::bind_part(gl, &b.part);
                gl.draw_elements(glow::TRIANGLES, b.part.index_count, b.part.index_type, 0);
                r.stats.draws += 1;
                r.stats.triangles += b.part.triangles() as u64;
            }
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        r.release_program();
    }
}

unsafe fn set_look(gl: &glow::Context, u: &Uniforms, t: &WaterLook, wl: &WaterLight) {
    use glow::HasContext;
    let c = |v: [u8; 3]| [v[0] as f32 / 255.0, v[1] as f32 / 255.0, v[2] as f32 / 255.0];
    let (deep, shallow) = (c(t.deep), c(t.shallow));
    let refl = if t.reflective { wl.sky } else { c(t.reflection) };
    gl.uniform_3_f32(u.deep.as_ref(), deep[0], deep[1], deep[2]);
    gl.uniform_3_f32(u.shallow.as_ref(), shallow[0], shallow[1], shallow[2]);
    gl.uniform_3_f32(u.reflect.as_ref(), refl[0], refl[1], refl[2]);
    // x reflectivity, y Fresnel amount, z opacity of the body, w highlight exponent.
    let opacity = if t.fog_amount > 0.0 { t.fog_amount } else { 0.75 };
    gl.uniform_4_f32(u.params.as_ref(), t.reflectivity, t.fresnel.max(0.3), opacity.clamp(0.3, 1.0), t.shininess.clamp(8.0, 512.0));
    gl.uniform_1_f32(u.uv_scale.as_ref(), uv_scale(t));
    // Ripples drift with the first two noise layers' wind: speed read as texture repeats per
    // second × 0.5 [hypothesis: the unit is not documented].
    let drift = |i: usize| {
        let a = t.wind_direction[i].to_radians();
        let d = t.wind_speed[i] * 0.5 * wl.seconds;
        ((a.sin() * d).rem_euclid(1.0), (a.cos() * d).rem_euclid(1.0))
    };
    let (a, b) = (drift(0), drift(1));
    gl.uniform_4_f32(u.scroll.as_ref(), a.0, a.1, b.0, b.1);
}

/// Noise texture repeats per unit.
fn uv_scale(t: &WaterLook) -> f32 {
    if t.noise_uv_scale > 1.0 {
        1.0 / t.noise_uv_scale
    } else {
        1.0 / 1000.0
    }
}

unsafe fn build(r: &Renderer) -> Result<(glow::Program, Uniforms), String> {
    use glow::HasContext;
    let gl = &r.gl;
    let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
    let program = gl.create_program()?;
    if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", VS, FS) {
        gl.delete_program(program);
        return Err(format!("water {e}"));
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    Ok((
        program,
        Uniforms {
            viewproj: loc("u_viewproj"),
            origin: loc("u_origin"),
            camera: loc("u_camera"),
            fog_near: loc("u_fog_near"),
            fog_far: loc("u_fog_far"),
            haze: loc("u_haze"),
            uv_scale: loc("u_uv_scale"),
            uv_origin: loc("u_uv_origin"),
            scroll: loc("u_scroll"),
            noise: loc("u_noise"),
            depth: loc("u_depth"),
            behind: loc("u_behind"),
            seen: loc("u_seen"),
            mirror: loc("u_mirror"),
            deep: loc("u_deep"),
            shallow: loc("u_shallow"),
            reflect: loc("u_reflect"),
            sun_dir: loc("u_sun_dir"),
            sun_col: loc("u_sun_col"),
            fog_col: loc("u_fog_col"),
            params: loc("u_params"),
            grade: ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n)),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cell_finds_its_own_depths_in_the_atlas() {
        let n = 767;
        let a = Atlas::of(n);
        assert_eq!(a.side, 512);
        let t = DepthMap::TILE;
        let map = DepthMap { tiles: (0..n).flat_map(|k| (0..t * t).map(move |i| ((k * 7 + i) % 251) as u8)).collect() };
        let px = a.pixels(&map);
        let read = |[u, v]: [f32; 2]| px[(v * a.side as f32) as usize * a.side as usize + (u * a.side as f32) as usize];
        for k in [0, 29, 30, n - 1] {
            assert_eq!(read(a.at(k, 0.0, 0.0)), map.tiles[k * t * t]);
            assert_eq!(read(a.at(k, 1.0, 1.0)), map.tiles[(k + 1) * t * t - 1]);
        }
        assert_eq!((read(a.deep(0.0)), read(a.deep(5000.0))), (0, 255));
        assert!(read(a.deep(256.0)).abs_diff(DepthMap::encode(256.0)) <= 1);
    }
}
