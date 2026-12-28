// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Smooth edges without samples: the world is drawn into a picture of its own, and laid on the
//! screen by one quad that softens what is jagged in it. Where a pixel and what is round it are
//! alike (nearly everywhere) it is copied as it is; where they differ, the way the edge runs is
//! found from the four corners' brightness, and the pixel is taken from along it (the idea of
//! Lottes' FXAA, NVIDIA 2009, worked out for the Vita: every read but the edges' own at a place
//! the vertices give, which its GPU fetches ahead). The interface is drawn after it and stays
//! sharp. Twice the samples cost 8 ms a frame at Goodsprings (2026-12-16) and smooth only the
//! outlines of models; this also takes the leaves, the wires and what is drawn by alpha.

use crate::{RenderTarget, Renderer};
use glam::{Mat4, Vec2, Vec3};
use glow::HasContext;

/// What of the picture is softened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Smooth {
    /// Nothing: the world is drawn on the screen itself.
    #[default]
    Off,
    /// What lies about the horizon ([`band`]): far edges are the smallest and the most, and the
    /// rest of the picture, copied as it is, costs a fifth of the reads.
    Distance,
    Full,
}

/// How far under the horizon and over it is softened with [`Smooth::Distance`], as slopes: land
/// from some 1,500 units off, and what stands on it.
const UNDER: f32 = -0.09;
const OVER: f32 = 0.26;

/// The part of the picture about the horizon, from its bottom (0) to its top (1): all heights
/// that the slopes [`UNDER`] to [`OVER`] reach anywhere across it, `viewproj` being the eye's.
fn band(viewproj: &Mat4) -> (f32, f32) {
    // (Directions alone: where the eye stands does not matter to them.)
    let back = viewproj.inverse();
    let at = |x: f32, y: f32| {
        let (a, b) = (back.project_point3(Vec3::new(x, y, -0.9)), back.project_point3(Vec3::new(x, y, 0.9)));
        let d = b - a;
        d.z / Vec2::new(d.x, d.y).length().max(1e-6)
    };
    const ROWS: usize = 34;
    let (mut low, mut high) = (1.0f32, 0.0f32);
    for k in 0..=ROWS {
        let y = k as f32 / ROWS as f32;
        if [-1.0, 0.0, 1.0].iter().any(|&x| (UNDER..=OVER).contains(&at(x, y * 2.0 - 1.0))) {
            (low, high) = (low.min(y), high.max(y));
        }
    }
    // Half a row more, down and up: between the rows looked at.
    if low > high { (0.0, 0.0) } else { ((low - 0.5 / ROWS as f32).max(0.0), (high + 0.5 / ROWS as f32).min(1.0)) }
}

/// How much brighter one side must be, of the brightest there; and at least, of white.
const SHARE: f32 = 0.125;
const LEAST: f32 = 0.022;
/// How far along the edge the pixel is taken from at the most, in pixels.
const ALONG: f32 = 4.0;

const VS: &str = r#"
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
uniform highp vec2 u_pixel;
varying highp vec2 v_uv;
varying highp vec2 v_a;
varying highp vec2 v_b;
varying highp vec2 v_c;
varying highp vec2 v_d;
void main() {
    gl_Position = vec4(a_pos.xy, 0.0, 1.0);
    v_uv = a_uv;
    v_a = a_uv + u_pixel * vec2(-0.5, 0.5);
    v_b = a_uv + u_pixel * vec2(0.5, 0.5);
    v_c = a_uv + u_pixel * vec2(-0.5, -0.5);
    v_d = a_uv + u_pixel * vec2(0.5, -0.5);
}
"#;

const FS: &str = r#"
uniform sampler2D u_tex;
uniform highp vec2 u_pixel;
uniform mediump vec3 u_edge;
varying highp vec2 v_uv;
varying highp vec2 v_a;
varying highp vec2 v_b;
varying highp vec2 v_c;
varying highp vec2 v_d;
void main() {
    mediump vec3 light = vec3(0.299, 0.587, 0.114);
    mediump vec3 c = texture2D(u_tex, v_uv).rgb;
    mediump vec4 l = vec4(dot(texture2D(u_tex, v_a).rgb, light), dot(texture2D(u_tex, v_b).rgb, light), dot(texture2D(u_tex, v_c).rgb, light), dot(texture2D(u_tex, v_d).rgb, light));
    mediump float m = dot(c, light);
    mediump float low = min(m, min(min(l.x, l.y), min(l.z, l.w)));
    mediump float high = max(m, max(max(l.x, l.y), max(l.z, l.w)));
    if (high - low > max(u_edge.y, high * u_edge.x)) {
        mediump vec2 way = vec2((l.z + l.w) - (l.x + l.y), (l.y + l.w) - (l.x + l.z));
        way /= max(length(way), 0.0001);
        highp vec2 near = way * u_pixel * 0.5;
        highp vec2 far = clamp(way / (max(min(abs(way.x), abs(way.y)), 0.0001) * 2.0), -u_edge.z, u_edge.z) * u_pixel * 0.5;
        mediump vec3 a = (texture2D(u_tex, v_uv + near).rgb + texture2D(u_tex, v_uv - near).rgb) * 0.5;
        mediump vec3 b = a * 0.5 + (texture2D(u_tex, v_uv + far).rgb + texture2D(u_tex, v_uv - far).rgb) * 0.25;
        mediump float lb = dot(b, light);
        c = (lb < low || lb > high) ? a : b;
    }
    gl_FragColor = vec4(c, 1.0);
}
"#;

/// The picture as it is.
const COPY_VS: &str = r#"
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
varying highp vec2 v_uv;
void main() {
    gl_Position = vec4(a_pos.xy, 0.0, 1.0);
    v_uv = a_uv;
}
"#;

const COPY_FS: &str = r#"
uniform sampler2D u_tex;
varying highp vec2 v_uv;
void main() {
    gl_FragColor = vec4(texture2D(u_tex, v_uv).rgb, 1.0);
}
"#;

pub(crate) struct Edges {
    picture: RenderTarget,
    program: glow::Program,
    at: [Option<glow::UniformLocation>; 3],
    copy: glow::Program,
    copy_at: Option<glow::UniformLocation>,
    /// What the quads were last cut to, and the part of the picture they showed.
    cut: ((f32, f32), [f32; 2]),
    quad: glow::Buffer,
    /// The world is being drawn into the picture: the screen's framebuffer and viewport.
    open: Option<(Option<glow::Framebuffer>, [i32; 4])>,
    /// How much of the picture it is drawn into, from its lower left ([`Renderer::share`]).
    part: [i32; 2],
}

impl Edges {
    fn new(r: &Renderer, width: i32, height: i32) -> Result<Edges, String> {
        let gl = &r.gl;
        let picture = RenderTarget::new(gl, width, height)?;
        #[cfg(target_os = "vita")]
        if picture.data(gl).is_none() {
            return Err("no room on the GPU".into());
        }
        let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
        unsafe {
            // (vitaGL gives a framebuffer a depth of its own.)
            if !r.vita {
                let screen = RenderTarget::current(gl).0;
                let depth = gl.create_renderbuffer()?;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, width, height);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(picture.fbo));
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
                gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            }
            let program = gl.create_program()?;
            crate::compile(gl, program, prelude, r.vita, "", VS, FS).map_err(|e| format!("edges {e}"))?;
            let copy = gl.create_program()?;
            crate::compile(gl, copy, prelude, r.vita, "", COPY_VS, COPY_FS).map_err(|e| format!("edges {e}"))?;
            let copy_at = gl.get_uniform_location(copy, "u_tex");
            let quad = gl.create_buffer()?;
            let at = ["u_tex", "u_pixel", "u_edge"].map(|n| gl.get_uniform_location(program, n));
            Ok(Edges { picture, program, at, copy, copy_at, cut: ((f32::NAN, f32::NAN), [1.0; 2]), quad, open: None, part: [width, height] })
        }
    }
}

/// The part of a picture as large as `view` that `share` of the screen each way takes up: whole
/// blocks of the graphics chip's across, whole pairs of lines up.
fn part_of(view: [i32; 4], share: f32) -> [i32; 2] {
    let of = |n: i32, step: i32| ((n as f32 * share.clamp(0.5, 1.0) / step as f32).round() as i32 * step).clamp(1, n);
    if share >= 1.0 { [view[2], view[3]] } else { [of(view[2], 32), of(view[3], 2)] }
}

/// The screen's rows in three: softened from `cut.0` to `cut.1`, and what is under and over it;
/// all of it from the `part` of the picture drawn into.
fn rows(cut: (f32, f32), part: [f32; 2]) -> Vec<f32> {
    let mut v = Vec::with_capacity(3 * 30);
    for (a, b) in [cut, (0.0, cut.0), (cut.1, 1.0)] {
        for (x, y) in [(0.0, a), (1.0, a), (1.0, b), (0.0, a), (1.0, b), (0.0, b)] {
            v.extend_from_slice(&[x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, x * part[0], y * part[1]]);
        }
    }
    v
}

impl Renderer {
    /// The world's draws go into its own picture from here, when edges are to be smooth and it is
    /// the screen that is drawn to.
    pub(crate) fn open_edges(&mut self) {
        let wanted = self.smooth != Smooth::Off || self.share < 1.0;
        if !(wanted || self.may_shrink && self.edges.is_none()) || self.edges.as_ref().is_some_and(|e| e.as_ref().map_or(true, |e| e.open.is_some())) {
            return;
        }
        let (screen, view) = unsafe { RenderTarget::current(&self.gl) };
        if view[2] < 1 || view[3] < 1 || (self.vita && screen.is_some()) {
            return;
        }
        if self.edges.is_none() {
            self.edges = Some(Edges::new(self, view[2], view[3]));
        }
        if !wanted {
            return;
        }
        if let Some(Ok(e)) = &mut self.edges {
            if (e.picture.width, e.picture.height) != (view[2], view[3]) {
                return;
            }
            e.open = Some((screen, view));
            e.part = part_of(view, self.share);
            unsafe {
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(e.picture.fbo));
                self.gl.viewport(0, 0, e.part[0], e.part[1]);
            }
        }
    }

    /// Lays the world's picture on the screen, its edges smooth: before the interface, after all
    /// that is the world. Nothing where it was drawn on the screen itself, or is there already.
    pub fn show_edges(&mut self) {
        let cut = match self.smooth {
            Smooth::Off => (0.0, 0.0),
            Smooth::Distance => band(&self.seen_from),
            Smooth::Full => (0.0, 1.0),
        };
        let Some(Ok(e)) = &mut self.edges else { return };
        let Some((screen, view)) = e.open else { return };
        let gl = &self.gl;
        unsafe {
            // (A menu's own screen is drawn into a texture before the world is laid.)
            if RenderTarget::current(gl).0 != Some(e.picture.fbo) {
                return;
            }
            e.open = None;
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(view[0], view[1], view[2], view[3]);
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(e.picture.texture));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(e.quad));
            let part = [e.part[0] as f32 / view[2] as f32, e.part[1] as f32 / view[3] as f32];
            if e.cut != (cut, part) {
                e.cut = (cut, part);
                let v = rows(cut, part);
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4), glow::STREAM_DRAW);
            }
            gl.enable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.enable_vertex_attrib_array(2);
            gl.disable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 20, 0);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 20, 12);
            if cut.1 > cut.0 {
                gl.use_program(Some(e.program));
                gl.uniform_1_i32(e.at[0].as_ref(), 0);
                gl.uniform_2_f32(e.at[1].as_ref(), 1.0 / view[2] as f32, 1.0 / view[3] as f32);
                gl.uniform_3_f32(e.at[2].as_ref(), SHARE, LEAST, ALONG);
                gl.draw_arrays(glow::TRIANGLES, 0, 6);
            }
            if cut != (0.0, 1.0) {
                gl.use_program(Some(e.copy));
                gl.uniform_1_i32(e.copy_at.as_ref(), 0);
                gl.draw_arrays(glow::TRIANGLES, 6, 12);
            }
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
        }
        self.stats.draws += 1;
        self.release_program();
    }

    /// Why edges cannot be made smooth, told once.
    pub fn edges_trouble(&mut self) -> Option<String> {
        self.edges.as_mut().and_then(|e| e.as_mut().err()).filter(|e| !e.is_empty()).map(std::mem::take)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`FS`] of a picture of brightnesses, at one pixel.
    fn shown(at: &dyn Fn(i32, i32) -> f32, x: i32, y: i32) -> f32 {
        // As the GPU reads between pixels; +y up, as the picture is stored.
        let read = |u: f32, v: f32| {
            let (fx, fy) = (u.floor(), v.floor());
            let (kx, ky) = (u - fx, v - fy);
            let p = |i: i32, j: i32| at(fx as i32 + i, fy as i32 + j);
            (p(0, 0) * (1.0 - kx) + p(1, 0) * kx) * (1.0 - ky) + (p(0, 1) * (1.0 - kx) + p(1, 1) * kx) * ky
        };
        let (u, v) = (x as f32, y as f32);
        let m = read(u, v);
        let l = [read(u - 0.5, v + 0.5), read(u + 0.5, v + 0.5), read(u - 0.5, v - 0.5), read(u + 0.5, v - 0.5)];
        let (low, high) = l.iter().fold((m, m), |(a, b), &k| (a.min(k), b.max(k)));
        if high - low <= LEAST.max(high * SHARE) {
            return m;
        }
        let way = [l[2] + l[3] - l[0] - l[1], l[1] + l[3] - l[0] - l[2]];
        let n = way[0].hypot(way[1]).max(1e-4);
        let way = way.map(|w| w / n);
        let least = way[0].abs().min(way[1].abs()).max(1e-4) * 2.0;
        let far = way.map(|w| (w / least).clamp(-ALONG, ALONG) * 0.5);
        let near = way.map(|w| w * 0.5);
        let a = (read(u + near[0], v + near[1]) + read(u - near[0], v - near[1])) * 0.5;
        let b = a * 0.5 + (read(u + far[0], v + far[1]) + read(u - far[0], v - far[1])) * 0.25;
        if b < low || b > high { a } else { b }
    }

    #[test]
    fn what_is_softened_for_the_distance_lies_about_the_horizon() {
        let fov = 47.0f32.to_radians();
        let seen = |pitch: f32, at: Vec3| Mat4::perspective_rh_gl(fov, 960.0 / 544.0, 5.0, 100_000.0) * Mat4::look_to_rh(at, Vec3::new(0.0, pitch.cos(), pitch.sin()), Vec3::Z);
        // Level: from 1,500 units off on flat land (the eye 130 up) to a hill's top, about half the picture.
        let (low, high) = band(&seen(0.0, Vec3::new(-68_000.0, 4_000.0, 8_400.0)));
        let row = |slope: f32| 0.5 + 0.5 * slope / (fov * 0.5).tan();
        assert!((0.0..0.06).contains(&(row(-130.0 / 1500.0) - low)), "{low} {high}");
        // (In the picture's corners the same slope stands higher: they look further aside.)
        let corner = (1.0 + ((fov * 0.5).tan() * 960.0 / 544.0).powi(2)).sqrt();
        assert!(high > row(0.25) && high < row(OVER * corner) + 0.03, "{low} {high}");
        assert!(high - low < 0.52, "{}", high - low);
        // Looked down at the feet or up at the sky: nothing of it is there.
        assert_eq!(band(&seen(-1.2, Vec3::ZERO)), (0.0, 0.0));
        // It moves with the view, and all three parts are the whole picture, once.
        let up = band(&seen(0.2, Vec3::ZERO));
        assert!(up.0 < low && up.1 < high);
        let v = rows(up, [1.0; 2]);
        let area: f32 = v.chunks(30).map(|q| (q[11] - q[1]) * (q[5] - q[0])).sum();
        assert!((area - 4.0).abs() < 1e-5, "{area}");
    }

    #[test]
    fn a_smaller_picture_is_shown_whole_on_the_screen() {
        let screen = [0, 0, 960, 544];
        assert_eq!([1.0, 0.9, 0.8].map(|s| part_of(screen, s)), [[960, 544], [864, 490], [768, 436]]);
        let part = part_of(screen, 0.9);
        let v = rows((0.0, 0.0), [part[0] as f32 / 960.0, part[1] as f32 / 544.0]);
        // The screen's corners show the corners of what was drawn.
        for p in v.chunks(5).filter(|p| p[3] > 0.0 && p[4] > 0.0) {
            assert_eq!((p[0], p[1], p[3] * 960.0, (p[4] * 544.0).round()), (1.0, 1.0, 864.0, 490.0));
        }
    }

    #[test]
    fn steps_of_an_edge_are_softened_and_all_else_is_as_it_was() {
        // A roof's edge that falls one pixel in six, light over dark.
        let roof = |x: i32, y: i32| if y >= x.div_euclid(6) { 0.8 } else { 0.1 };
        // The line through the middles of its steps, and how much of a pixel is over it.
        let truth = |x: i32, y: i32| 0.1 + 0.7 * (y as f32 + 1.5 - (x as f32 + 0.5) / 6.0).clamp(0.0, 1.0);
        let (mut was, mut is) = (0.0, 0.0);
        for x in 0..60 {
            for y in -2..13 {
                let s = shown(&roof, x, y);
                was += (roof(x, y) - truth(x, y)).powi(2);
                is += (s - truth(x, y)).powi(2);
                // Away from the edge nothing is touched.
                if !(-2..=2).contains(&(y - x.div_euclid(6))) {
                    assert_eq!(s, roof(x, y), "{x}, {y}");
                }
            }
        }
        assert!(is < was * 0.25, "{is} against {was}");
        // A straight wall keeps its line, a faint pattern its grain.
        let wall = |x: i32, _: i32| if x < 5 { 0.2 } else { 0.9 };
        assert!((3..8).all(|x| (shown(&wall, x, 0) - wall(x, 0)).abs() < 0.02));
        let grain = |x: i32, y: i32| 0.5 + 0.02 * ((x * 7 + y * 13) % 3) as f32;
        assert!((0..9).all(|k| shown(&grain, k, k / 3) == grain(k, k / 3)));
    }
}
