//! Depth-tested particle billboards. Alpha particles draw from far to near.
use crate::Renderer;
use glam::{Mat4, Vec3};
use glow::HasContext;

const VS: &str = r#"
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = vec4(a_pos, 1.0);
    v_uv = a_uv;
    v_col = a_col;
}
"#;
const FS: &str = r#"
uniform sampler2D u_tex;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv) * v_col;
}
"#;
/// A picture drawn whole or not at all (NiAlphaProperty's ONE, ZERO with a test over 2 of 255: the
/// blood's thick drops and splash, the only effects of the game's files with it), its edge a
/// little soft. Without the cut each was a solid dark red square (2026-12-25).
const CUT_FS: &str = r#"
uniform sampler2D u_tex;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    mediump vec4 c = texture2D(u_tex, v_uv) * v_col;
    gl_FragColor = vec4(c.rgb, clamp(c.a * 128.0 - 1.0, 0.0, 1.0));
}
"#;
/// The factors that ask for [`CUT_FS`].
const WHOLE: [u8; 2] = [0, 1];

/// The most an explosion's particles, and the placed effects', may cover.
pub const BLAST_PIXELS: f32 = 1_500_000.0;
/// The same of what shots strike alone.
pub const HIT_PIXELS: f32 = 700_000.0;
pub const PLACED_PIXELS: f32 = 500_000.0;

#[derive(Clone, Copy)]
pub struct Sprite {
    pub at: Vec3,
    pub size: f32,
    /// Its height over its width.
    pub tall: f32,
    pub angle: f32,
    pub color: [f32; 4],
    pub uv: [f32; 4],
    pub texture: usize,
    pub blend: [u8; 2],
}

#[derive(Clone, Copy)]
struct Projected {
    sprite: Sprite,
    depth: f32,
    x: f32,
    y: f32,
    size: f32,
}

pub struct Billboards {
    program: glow::Program,
    tex: Option<glow::UniformLocation>,
    cut: (glow::Program, Option<glow::UniformLocation>),
    vbo: glow::Buffer,
    projected: Vec<Projected>,
    verts: Vec<f32>,
    batches: Vec<((usize, [u8; 2]), i32, i32)>,
    /// [`Billboards::draw_par`]'s slots, one a sprite asked for (sized on the caller's thread).
    slots: Vec<Option<Projected>>,
    /// Shapes for the next draw ([`Billboards::shape`]): their corners, and each one's
    /// picture, blending and corner count.
    shapes: Vec<f32>,
    shape_runs: Vec<((usize, [u8; 2]), i32)>,
}

/// Where `sprite` falls on the screen, None when it does not show (behind, off the screen,
/// under a pixel).
fn project(viewproj: &Mat4, focal: f32, sprite: Sprite) -> Option<Projected> {
    let p = *viewproj * sprite.at.extend(1.0);
    if !p.is_finite() || p.w <= 1.0 || p.z < -p.w || p.z > p.w { return None; }
    let x = (p.x / p.w * 0.5 + 0.5) * 960.0;
    let y = (0.5 - p.y / p.w * 0.5) * 544.0;
    let size = (sprite.size * focal / p.w).min(480.0);
    let reach = size * sprite.tall.max(1.0);
    if size < 1.0 || x + reach < 0.0 || x - reach > 960.0 || y + reach < 0.0 || y - reach > 544.0 { return None; }
    Some(Projected { sprite, depth: p.z / p.w, x, y, size })
}

/// The six corners of `p` (two triangles), six floats each: screen x, y, depth, u, v, colour.
fn corners(p: &Projected, out: &mut [f32]) {
    let s = &p.sprite;
    let (sin, cos) = s.angle.sin_cos();
    let [u0, v0, u1, v1] = s.uv;
    let color = f32::from_bits(u32::from_le_bytes(s.color.map(|x| (x.clamp(0.0,1.0)*255.0).round() as u8)));
    for (k, (x,y,u,v)) in [(-1.0,-1.0,u0,v0),(1.0,-1.0,u1,v0),(1.0,1.0,u1,v1),(-1.0,-1.0,u0,v0),(1.0,1.0,u1,v1),(-1.0,1.0,u0,v1)].into_iter().enumerate() {
        let y = y * s.tall;
        let px = p.x + (x*cos-y*sin)*p.size*0.5;
        let py = p.y + (x*sin+y*cos)*p.size*0.5;
        out[k * 6..k * 6 + 6].copy_from_slice(&[px/480.0-1.0,1.0-py/272.0,p.depth,u,v,color]);
    }
}

impl Billboards {
    pub fn new(r: &Renderer) -> Result<Self, String> {
        unsafe {
            let gl = &r.gl;
            let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
            let program = gl.create_program()?;
            if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", VS, FS) {
                gl.delete_program(program);
                return Err(e);
            }
            let cut = gl.create_program()?;
            if let Err(e) = crate::compile(gl, cut, prelude, r.vita, "", VS, CUT_FS) {
                gl.delete_program(program);
                gl.delete_program(cut);
                return Err(e);
            }
            let vbo = match gl.create_buffer() {
                Ok(vbo) => vbo,
                Err(e) => { gl.delete_program(program); gl.delete_program(cut); return Err(e); }
            };
            Ok(Self { program, tex: gl.get_uniform_location(program, "u_tex"), cut: (cut, gl.get_uniform_location(cut, "u_tex")), vbo,
                projected: Vec::new(), verts: Vec::new(), batches: Vec::new(), slots: Vec::new(), shapes: Vec::new(), shape_runs: Vec::new() })
        }
    }

    /// A shape drawn over the sprites of the next draw: three corners a triangle, each its
    /// place in the world, in the picture, and its colour. A triangle reaching behind the
    /// camera is left out.
    pub fn shape(&mut self, viewproj: &Mat4, texture: usize, blend: [u8; 2], corners: impl Iterator<Item = (Vec3, [f32; 2], [f32; 4])>) {
        let from = self.shapes.len();
        let (mut whole, mut of) = (true, 0);
        for (at, uv, color) in corners {
            let p = *viewproj * at.extend(1.0);
            whole &= p.is_finite() && p.w > 1.0;
            let color = f32::from_bits(u32::from_le_bytes(color.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8)));
            self.shapes.extend_from_slice(&[p.x / p.w, p.y / p.w, p.z / p.w, uv[0], uv[1], color]);
            of += 1;
            if of == 3 {
                if !whole { self.shapes.truncate(self.shapes.len() - 18); }
                (whole, of) = (true, 0);
            }
        }
        self.shapes.truncate(self.shapes.len() - of * 6);
        let count = (self.shapes.len() - from) / 6;
        if count > 0 { self.shape_runs.push(((texture, blend), count as i32)); }
    }

    /// [`Billboards::draw`] of the sprites `make(0..count)` gives (None: not drawn), worked
    /// out on the frame's helpers (`crate::par`; `make` must not allocate): the same sprites in
    /// the same order, so the same picture. The placed effects' 380 sprites cost the Vita's
    /// main thread 2.3 ms a frame worked out on it alone (2026-12-16).
    pub fn draw_par(&mut self, r: &mut Renderer, viewproj: &Mat4, focal: f32, most_pixels: f32, count: usize, make: impl Fn(usize) -> Option<Sprite> + Sync) {
        const PIECE: usize = 32;
        // Each live slot is overwritten by its worker, including culled sprites.
        self.slots.resize(count, None);
        crate::par::chunks_mut(&mut self.slots, PIECE, |k, part| {
            for (j, slot) in part.iter_mut().enumerate() {
                *slot = make(k * PIECE + j).and_then(|s| project(viewproj, focal, s));
            }
        });
        self.projected.clear();
        self.projected.extend(self.slots.iter().flatten().copied());
        self.finish(r, most_pixels, true);
    }

    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, focal: f32, most_pixels: f32, sprites: impl Iterator<Item = Sprite>) {
        self.projected.clear();
        self.projected.extend(sprites.filter_map(|s| project(viewproj, focal, s)));
        self.finish(r, most_pixels, false);
    }

    /// Sorts what was projected far to near, keeps it within `most_pixels`, makes the corners
    /// (on the helpers when `par`) and draws them.
    fn finish(&mut self, r: &mut Renderer, most_pixels: f32, par: bool) {
        if self.projected.is_empty() && self.shapes.is_empty() || crate::without::left_out(0) {
            self.shapes.clear();
            self.shape_runs.clear();
            return;
        }
        self.projected.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        let mut cost = 0.0;
        self.projected.retain(|p| {
            let pixels = p.size * p.size * p.sprite.tall;
            if cost + pixels > most_pixels { return false; }
            cost += pixels;
            true
        });
        self.projected.reverse();
        self.batches.clear();
        for (k, p) in self.projected.iter().enumerate() {
            let key = (p.sprite.texture, p.sprite.blend);
            if let Some((_, _, length)) = self.batches.last_mut().filter(|b| b.0 == key) {
                *length += 6;
            } else {
                self.batches.push((key, (k * 6) as i32, 6));
            }
        }
        const FLOATS: usize = 36;
        self.verts.resize(self.projected.len() * FLOATS, 0.0);
        if par {
            let projected = &self.projected;
            crate::par::chunks_mut(&mut self.verts, 32 * FLOATS, |k, part| {
                for (j, out) in part.chunks_exact_mut(FLOATS).enumerate() {
                    corners(&projected[k * 32 + j], out);
                }
            });
        } else {
            for (p, out) in self.projected.iter().zip(self.verts.chunks_exact_mut(FLOATS)) {
                corners(p, out);
            }
        }
        let mut start = (self.verts.len() / 6) as i32;
        self.verts.append(&mut self.shapes);
        for (key, count) in self.shape_runs.drain(..) {
            self.batches.push((key, start, count));
            start += count;
        }
        if self.verts.is_empty() { return; }
        let gl = &r.gl;
        unsafe {
            gl.use_program(Some(self.program));
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let data = std::slice::from_raw_parts(self.verts.as_ptr() as *const u8, self.verts.len()*4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, data, glow::STREAM_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.enable_vertex_attrib_array(2);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 24, 12);
            gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, 24, 20);
            let mut cutting = false;
            for &((texture, factors), start, count) in &self.batches {
                if (factors == WHOLE) != cutting {
                    cutting = !cutting;
                    let (program, tex) = if cutting { (self.cut.0, &self.cut.1) } else { (self.program, &self.tex) };
                    gl.use_program(Some(program));
                    gl.uniform_1_i32(tex.as_ref(), 0);
                }
                let [src, dst] = if cutting { [6, 7] } else { factors };
                gl.blend_func(blend(src, true), blend(dst, false));
                gl.bind_texture(glow::TEXTURE_2D, Some(r.textures.get(texture)));
                gl.draw_arrays(glow::TRIANGLES, start, count);
                r.stats.draws += 1;
                r.stats.triangles += count as u64 / 3;
            }
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        r.release_program();
    }
}

fn blend(factor: u8, source: bool) -> u32 {
    match factor {
        0 => glow::ONE,
        1 => glow::ZERO,
        2 if !source => glow::SRC_COLOR,
        3 if !source => glow::ONE_MINUS_SRC_COLOR,
        4 if source => glow::DST_COLOR,
        5 if source => glow::ONE_MINUS_DST_COLOR,
        6 => glow::SRC_ALPHA,
        7 => glow::ONE_MINUS_SRC_ALPHA,
        8 => glow::DST_ALPHA,
        9 => glow::ONE_MINUS_DST_ALPHA,
        10 if source => glow::SRC_ALPHA_SATURATE,
        _ if source => glow::SRC_ALPHA,
        _ => glow::ONE_MINUS_SRC_ALPHA,
    }
}
