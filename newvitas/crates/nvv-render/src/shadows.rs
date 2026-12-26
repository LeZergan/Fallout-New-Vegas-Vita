// SPDX-License-Identifier: GPL-3.0-or-later
//! The shadows of people and creatures, as the original has them: a few at a time
//! ([`most`]), each from a light of its own
//! [FNV decomp: `Main::DrawWorld_UpdateOffscreenBuffers` 0x00871290], seen by an orthographic
//! camera that looks from that light at the body [`ShadowSceneLight::MTSetupFrustumDepthMap`
//! 0x00b9dfc0] into a map of `iShadowMapResolution` = 256.
//!
//! The original then samples the map in the lighting of every surface in the light's view.
//! Here the cooked world is drawn as it was, and the map is laid over the surfaces behind the
//! body: the collision's and the land's triangles, cut to the map's square, multiplied into
//! the picture [the port's own: one small blended draw for each shadow instead of a second
//! texture read in every pixel of the world].

use crate::{Lighting, RenderTarget, Renderer};
use glam::{Mat4, Vec2, Vec3};
use glow::HasContext;

/// The most shadows at once: the original's high preset (`high.ini`: `iActorShadowCountInt`
/// 4, `iActorShadowCountExt` 2).
pub fn most(indoors: bool) -> usize {
    if indoors { 4 } else { 2 }
}
/// The maps made: for the most there ever are.
const MAPS: usize = 4;
/// A map's side, texels (`iShadowMapResolution`).
pub(crate) const SIZE: i32 = 256;
/// The surface is drawn this share nearer the eye than it is (same place on the screen): over
/// the world's own surface, which the collision follows only roughly.
const NEARER: f32 = 0.012;
/// Seconds a shadow takes to come and to go (`fShadowFadeTime`).
pub const FADE_TIME: f32 = 1.0;
/// How far from the eye a shadow starts to fade and over how much more: the original's very
/// high preset (`VeryHigh.ini`: `fShadowLODStartFade`) and `fShadowLODRange`.
const FADE_START: f32 = 1000.0;
const FADE_RANGE: f32 = 200.0;

/// How a body is seen from its light.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub centre: Vec3,
    /// From the light to the body.
    pub dir: Vec3,
    right: Vec3,
    up: Vec3,
    pub radius: f32,
}

impl View {
    /// `radius` about `centre` as seen from `light`.
    pub fn new(centre: Vec3, radius: f32, light: Vec3) -> View {
        let dir = (centre - light).normalize_or(Vec3::NEG_Z);
        let side = if dir.z.abs() > 0.99 { Vec3::Y } else { Vec3::Z };
        let right = dir.cross(side).normalize_or(Vec3::X);
        View { centre, dir, right, up: right.cross(dir), radius }
    }

    /// World to the map's clip space (depth is not used: a shadow is one flat colour).
    fn matrix(&self) -> Mat4 {
        let k = 1.0 / self.radius;
        let rows = [self.right * k, self.up * k, self.dir * (k * 0.1)];
        let t = Vec3::new(-rows[0].dot(self.centre), -rows[1].dot(self.centre), -rows[2].dot(self.centre));
        Mat4::from_cols(
            Vec3::new(rows[0].x, rows[1].x, rows[2].x).extend(0.0),
            Vec3::new(rows[0].y, rows[1].y, rows[2].y).extend(0.0),
            Vec3::new(rows[0].z, rows[1].z, rows[2].z).extend(0.0),
            t.extend(1.0),
        )
    }

    /// A point in the map (0 to 1 both ways) and how far behind the body's middle it is, in
    /// the body's radii.
    fn of(&self, p: Vec3) -> Vec3 {
        let d = p - self.centre;
        Vec3::new(d.dot(self.right), d.dot(self.up), d.dot(self.dir)) / self.radius * Vec3::new(0.5, 0.5, 1.0) + Vec3::new(0.5, 0.5, 0.0)
    }

    /// The box its surfaces are looked for in.
    pub fn reach(&self) -> (Vec3, Vec3) {
        let (a, b) = (self.centre, self.centre + self.dir * (self.radius * BEHIND));
        let r = Vec3::splat(self.radius);
        (a.min(b) - r, a.max(b) + r)
    }

    /// Boxes one after the other along the way it falls, that take in all [`Self::takes`] does.
    pub fn reaches(&self, slack: f32) -> [(Vec3, Vec3); PIECES] {
        // The map's square is as far from its middle as its corner.
        let r = Vec3::splat(self.radius * std::f32::consts::SQRT_2 + slack);
        let at = |k: usize| self.centre + self.dir * (self.radius * (BEFORE + (BEHIND - BEFORE) * k as f32 / PIECES as f32));
        std::array::from_fn(|k| (at(k).min(at(k + 1)) - r, at(k).max(at(k + 1)) + r))
    }

    /// Whether the shadow, moved by no more than `slack`, may fall on `t`: false for one wholly
    /// to one side of it.
    pub fn takes(&self, t: &[Vec3; 3], slack: f32) -> bool {
        let p = t.map(|p| p - self.centre);
        let past = |axis: Vec3, most: f32| p.iter().all(|p| p.dot(axis) > most);
        let r = self.radius + slack;
        !(past(self.right, r) || past(-self.right, r) || past(self.up, r) || past(-self.up, r)
            || past(self.dir, self.radius * BEHIND + slack) || past(-self.dir, slack - self.radius * BEFORE))
    }
}

/// The pieces a shadow's way is looked along in.
const PIECES: usize = 5;

/// Surfaces are shaded from a little before the body's middle (its feet, under a low sun) to
/// this many of its radii behind it, fading over the last part.
const BEFORE: f32 = -0.35;
const BEHIND: f32 = 4.0;
const FADES_FROM: f32 = 2.5;

/// How dark a shadow is at `distance` from the eye (less the body's radius), `age` seconds
/// after it was first cast [`ShadowSceneLight::TestFrustumCull` 0x00b9e970].
pub fn strength(distance: f32, age: f32) -> f32 {
    let far = 1.0 - ((distance - FADE_START) / FADE_RANGE).clamp(0.0, 1.0);
    far * (age / FADE_TIME).clamp(0.0, 1.0)
}

/// Where an actor's shadow comes from: the sun (`sun`: the direction to it; `sun_power`:
/// the mean of its light's channels, over 0.4 [`FalloutNV.exe` 0x010228a0]) 1000 units off, or with no sun the lamps that reach the body, each by its
/// strength there [`ShadowSceneNode::GetAverageLightPos` 0x00b5bca0]. `aTargetDir` is taken as
/// straight up (its caller for the actors is not in the decomp) [hypothesis].
pub fn light_at(centre: Vec3, sun: Vec3, sun_power: f32, lamps: &[crate::lamps::Lamp]) -> Vec3 {
    let from_sun = centre + sun.normalize_or(Vec3::Z) * 1000.0;
    if sun_power > 0.4 {
        return from_sun;
    }
    let mut total = 0.0;
    let mut sum = Vec3::ZERO;
    for l in lamps {
        let d = l.at - centre;
        let weight = (1.0 - d.length() / l.radius).clamp(0.0, 1.0) * d.normalize_or(Vec3::Z).z.max(0.0) * l.colour.max_element();
        if weight > 0.01 {
            total += weight;
            sum += d * weight;
        }
    }
    if total > 0.0 { centre + sum / total } else { from_sun }
}

/// What is left of a surface's light, by channel, where the shadowed light does not reach:
/// `ambient` stays, `direct` (met at `facing`, 0 to 1) goes.
pub fn left(ambient: Vec3, direct: Vec3, facing: f32) -> Vec3 {
    let (a, d) = (ambient.max(Vec3::splat(0.02)), direct.max(Vec3::ZERO) * facing.clamp(0.0, 1.0));
    a / (a + d)
}

/// [`left`] of a room's lamps, with most of its colour taken out: the lamps about a body are
/// many and each lights the floor from its own side, so that a shadow there is never as blue
/// as the room's ambient alone [the port's own].
pub fn left_indoors(ambient: Vec3, lamps: Vec3) -> Vec3 {
    let l = left(ambient, lamps, 1.0);
    Vec3::splat(l.element_sum() / 3.0).lerp(l, 0.25)
}

/// One of the surface's corners: where it is, where in the map, how far behind.
type Corner = (Vec3, Vec3);

/// `poly` with what lies outside `inside(corner) >= 0` cut away.
fn cut(poly: &mut Vec<Corner>, out: &mut Vec<Corner>, inside: impl Fn(&Corner) -> f32) {
    out.clear();
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        let (da, db) = (inside(&a), inside(&b));
        if da >= 0.0 {
            out.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let t = da / (da - db);
            out.push((a.0.lerp(b.0, t), a.1.lerp(b.1, t)));
        }
    }
    std::mem::swap(poly, out);
}

/// The triangles of `ground` a shadow falls on, cut to its map: x, y, z, u, v, darkness.
fn fall(view: &View, ground: &[[Vec3; 3]], strength: f32, eye: Vec3, out: &mut Vec<f32>) {
    let (mut poly, mut spare) = (Vec::with_capacity(9), Vec::with_capacity(9));
    for t in ground {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        // Either winding: the side that faces the eye is the one seen; it is dark when it is
        // lit by this light at all.
        let n = if n.dot(eye - t[0]) < 0.0 { -n } else { n };
        let facing = -n.dot(view.dir);
        if facing < 0.05 {
            continue;
        }
        poly.clear();
        poly.extend(t.iter().map(|&p| (p, view.of(p))));
        for side in 0..6 {
            cut(&mut poly, &mut spare, |c| match side {
                0 => c.1.x,
                1 => 1.0 - c.1.x,
                2 => c.1.y,
                3 => 1.0 - c.1.y,
                4 => c.1.z - BEFORE,
                _ => BEHIND - c.1.z,
            });
            if poly.len() < 3 {
                break;
            }
        }
        for k in 1..poly.len().saturating_sub(1) {
            for c in [poly[0], poly[k], poly[k + 1]] {
                // Surfaces nearly along the light take it as softly as they took the light.
                let dark = strength * (facing * 5.0).min(1.0) * (1.0 - (c.1.z - FADES_FROM) / (BEHIND - FADES_FROM)).clamp(0.0, 1.0);
                let p = c.0 + (eye - c.0) * NEARER;
                let col = f32::from_bits(u32::from_le_bytes([255, 255, 255, (dark * 255.0).round() as u8]));
                out.extend_from_slice(&[p.x, p.y, p.z, c.1.x, c.1.y, col]);
            }
        }
    }
}

const BODY_VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp vec4 u_pal[192];
attribute highp vec3 a_pos;
attribute highp vec2 a_uv;
attribute mediump vec4 a_bones;
attribute mediump vec4 a_weights;
varying highp vec2 v_uv;
void main() {
    highp vec4 p = vec4(a_pos, 1.0);
    int i0 = int(a_bones.x) * 3;
    int i1 = int(a_bones.y) * 3;
    int i2 = int(a_bones.z) * 3;
    int i3 = int(a_bones.w) * 3;
    highp vec3 sp = a_weights.x * vec3(dot(u_pal[i0], p), dot(u_pal[i0 + 1], p), dot(u_pal[i0 + 2], p))
                  + a_weights.y * vec3(dot(u_pal[i1], p), dot(u_pal[i1 + 1], p), dot(u_pal[i1 + 2], p))
                  + a_weights.z * vec3(dot(u_pal[i2], p), dot(u_pal[i2 + 1], p), dot(u_pal[i2 + 2], p))
                  + a_weights.w * vec3(dot(u_pal[i3], p), dot(u_pal[i3 + 1], p), dot(u_pal[i3 + 2], p));
    gl_Position = u_viewproj * vec4(sp, 1.0);
    v_uv = a_uv;
}
"#;

const BODY_FS: &str = r#"
uniform sampler2D u_tex;
uniform lowp float u_alpha_ref;
varying highp vec2 v_uv;
void main() {
    lowp float a = texture2D(u_tex, v_uv).a;
    gl_FragColor = vec4(step(u_alpha_ref, a));
}
"#;

const FALL_VS: &str = r#"
uniform highp mat4 u_viewproj;
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = u_viewproj * vec4(a_pos, 1.0);
    v_uv = a_uv;
    v_col = a_col;
}
"#;

const FALL_FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump vec3 u_left;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_FragColor = vec4(mix(vec3(1.0), u_left, texture2D(u_tex, v_uv).r * v_col.a), 1.0);
}
"#;

struct Cast {
    view: View,
    left: Vec3,
    strength: f32,
    ground: std::rc::Rc<Vec<[Vec3; 3]>>,
}

/// The maps and what is cast with them this frame.
pub struct Shadows {
    maps: Vec<RenderTarget>,
    body: glow::Program,
    body_at: [Option<glow::UniformLocation>; 4],
    fall: glow::Program,
    fall_at: [Option<glow::UniformLocation>; 3],
    vbo: glow::Buffer,
    casts: Vec<Cast>,
    verts: Vec<f32>,
}

impl Shadows {
    pub fn new(r: &Renderer) -> Result<Shadows, String> {
        let gl = &r.gl;
        let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
        let maps = (0..MAPS).map(|_| RenderTarget::new(gl, SIZE, SIZE)).collect::<Result<Vec<_>, _>>()?;
        unsafe {
            let make = |vs: &str, fs: &str| -> Result<glow::Program, String> {
                let p = gl.create_program()?;
                crate::compile(gl, p, prelude, r.vita, "", vs, fs).map_err(|e| {
                    gl.delete_program(p);
                    format!("shadow {e}")
                })?;
                Ok(p)
            };
            let (body, fall) = (make(BODY_VS, BODY_FS)?, make(FALL_VS, FALL_FS)?);
            let vbo = gl.create_buffer()?;
            Ok(Shadows {
                maps,
                body_at: [gl.get_uniform_location(body, "u_viewproj"), gl.get_uniform_location(body, "u_pal[0]").or_else(|| gl.get_uniform_location(body, "u_pal")), gl.get_uniform_location(body, "u_tex"), gl.get_uniform_location(body, "u_alpha_ref")],
                fall_at: [gl.get_uniform_location(fall, "u_viewproj"), gl.get_uniform_location(fall, "u_tex"), gl.get_uniform_location(fall, "u_left")],
                body,
                fall,
                vbo,
                casts: Vec::new(),
                verts: Vec::new(),
            })
        }
    }

    /// Whether another shadow can be cast this frame.
    pub fn room(&self) -> bool {
        self.casts.len() < self.maps.len()
    }

    /// Starts the next map, seen by `view`; the body's parts follow ([`Shadows::part`]), then
    /// [`Shadows::cast`].
    pub(crate) fn begin(&mut self, r: &Renderer, view: &View) {
        let gl = &r.gl;
        let k = self.casts.len();
        // A texel of nothing round the map's edge: its border is never smeared outwards.
        self.maps[k].begin(gl, [0.0; 4], [1, 1, SIZE - 2, SIZE - 2]);
        unsafe {
            gl.use_program(Some(self.body));
            gl.uniform_matrix_4_f32_slice(self.body_at[0].as_ref(), false, &view.matrix().to_cols_array());
            gl.uniform_1_i32(self.body_at[2].as_ref(), 0);
            gl.active_texture(glow::TEXTURE0);
            gl.disable(glow::DEPTH_TEST);
            // Added up: a hole in a part takes nothing from what is behind it.
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE);
            gl.disable(glow::CULL_FACE);
        }
    }

    /// The bones the parts that follow are posed by: 3 rows for each palette slot, to the world.
    pub(crate) unsafe fn bones(&self, r: &Renderer, pal: &[f32]) {
        r.gl.uniform_4_f32_slice(self.body_at[1].as_ref(), pal);
    }

    /// Alpha below this is a hole in the part drawn next (0: none).
    pub(crate) unsafe fn hole(&self, r: &Renderer, below: f32) {
        r.gl.uniform_1_f32(self.body_at[3].as_ref(), below);
    }

    /// The map is drawn: it falls on `ground` this frame.
    pub(crate) fn finish(&mut self, r: &Renderer) {
        let k = self.casts.len();
        self.maps[k].end(&r.gl);
        unsafe { r.gl.enable(glow::DEPTH_TEST) };
    }

    pub fn cast(&mut self, view: View, left: Vec3, strength: f32, ground: std::rc::Rc<Vec<[Vec3; 3]>>) {
        self.casts.push(Cast { view, left, strength, ground });
    }

    /// Darkens what the shadows cast this frame fall on, in the picture drawn so far (the
    /// world, before the people: the original's do not fall on people,
    /// `bActorSelfShadowing=0`).
    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, eye: Vec3, light: &Lighting) {
        let casts = std::mem::take(&mut self.casts);
        if crate::without::left_out(1) {
            return;
        }
        for (k, c) in casts.iter().enumerate() {
            self.verts.clear();
            // Fog keeps its own light.
            let d = (c.view.centre.distance(eye) - light.fog_near) / (light.fog_far - light.fog_near).max(1.0);
            fall(&c.view, &c.ground, c.strength * (1.0 - d.clamp(0.0, 1.0)), eye, &mut self.verts);
            if self.verts.is_empty() {
                continue;
            }
            let gl = &r.gl;
            unsafe {
                gl.use_program(Some(self.fall));
                gl.uniform_matrix_4_f32_slice(self.fall_at[0].as_ref(), false, &viewproj.to_cols_array());
                gl.uniform_1_i32(self.fall_at[1].as_ref(), 0);
                gl.uniform_3_f32(self.fall_at[2].as_ref(), c.left.x, c.left.y, c.left.z);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.maps[k].texture));
                gl.enable(glow::DEPTH_TEST);
                gl.depth_mask(false);
                gl.disable(glow::CULL_FACE);
                gl.enable(glow::BLEND);
                gl.blend_func(glow::DST_COLOR, glow::ZERO);
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(self.verts.as_ptr() as *const u8, self.verts.len() * 4), glow::STREAM_DRAW);
                gl.enable_vertex_attrib_array(0);
                gl.disable_vertex_attrib_array(1);
                gl.enable_vertex_attrib_array(2);
                gl.enable_vertex_attrib_array(3);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
                gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 24, 12);
                gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, 24, 20);
                gl.draw_arrays(glow::TRIANGLES, 0, (self.verts.len() / 6) as i32);
                gl.disable(glow::BLEND);
                gl.depth_mask(true);
                gl.enable_vertex_attrib_array(1);
            }
            r.stats.draws += 1;
            r.stats.triangles += (self.verts.len() / 18) as u64;
        }
        r.release_program();
    }
}

/// The land's triangles in the box `lo`..`hi`, as the land is cooked: its squares of 128
/// units, each split from its south-west corner to its north-east one.
pub fn land(height: &dyn Fn(f32, f32) -> Option<f32>, lo: Vec3, hi: Vec3, out: &mut Vec<[Vec3; 3]>) {
    const STEP: f32 = 128.0;
    let first = (Vec2::new(lo.x, lo.y) / STEP).floor().as_ivec2();
    let last = (Vec2::new(hi.x, hi.y) / STEP).floor().as_ivec2().min(first + 15);
    for gx in first.x..=last.x {
        for gy in first.y..=last.y {
            let corner = |dx: i32, dy: i32| {
                let (x, y) = ((gx + dx) as f32 * STEP, (gy + dy) as f32 * STEP);
                height(x, y).map(|z| Vec3::new(x, y, z))
            };
            let (Some(sw), Some(se), Some(ne), Some(nw)) = (corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)) else { continue };
            if [sw, se, ne, nw].iter().all(|p| p.z < lo.z) || [sw, se, ne, nw].iter().all(|p| p.z > hi.z) {
                continue;
            }
            out.push([sw, se, ne]);
            out.push([sw, ne, nw]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lamps::Lamp;

    #[test]
    fn a_shadow_falls_the_same_on_the_ground_it_may_fall_on_as_on_all_of_it() {
        let mut n = 7u32;
        let mut roll = |most: f32| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (n >> 8) as f32 / (1 << 24) as f32 * most * 2.0 - most
        };
        let all: Vec<[Vec3; 3]> = (0..6000)
            .map(|_| {
                let at = Vec3::new(roll(1500.0), roll(1500.0), roll(900.0));
                std::array::from_fn(|_| at + Vec3::new(roll(120.0), roll(120.0), roll(60.0)))
            })
            .collect();
        for light in [Vec3::new(900.0, 200.0, 250.0), Vec3::new(0.0, 0.0, 1000.0), Vec3::new(-300.0, 500.0, 400.0)] {
            let view = View::new(Vec3::ZERO, 90.0, light);
            // As the game picks them: near one of the boxes along its way, and not to one side.
            let boxes = view.reaches(24.0);
            let near = |t: &[Vec3; 3]| {
                let (a, b) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
                boxes.iter().any(|&(lo, hi)| a.cmple(hi).all() && b.cmpge(lo).all())
            };
            let some: Vec<_> = all.iter().copied().filter(|t| near(t) && view.takes(t, 24.0)).collect();
            assert!(some.len() * 5 < all.len(), "{} of {}", some.len(), all.len());
            // The same picture, and from a little way off its place too.
            for (moved, turned) in [(Vec3::ZERO, light), (Vec3::new(8.0, -6.0, 3.0), light + Vec3::new(8.0, -6.0, 3.0))] {
                let now = View::new(moved, 90.0, turned);
                let (mut a, mut b) = (Vec::new(), Vec::new());
                fall(&now, &all, 1.0, Vec3::new(0.0, -800.0, 300.0), &mut a);
                fall(&now, &some, 1.0, Vec3::new(0.0, -800.0, 300.0), &mut b);
                assert!(!a.is_empty() && a.iter().map(|v| v.to_bits()).eq(b.iter().map(|v| v.to_bits())));
            }
        }
    }

    #[test]
    fn the_map_is_centred_on_the_body() {
        let v = View::new(Vec3::new(10.0, 20.0, 60.0), 70.0, Vec3::new(510.0, 20.0, 560.0));
        assert!((v.of(v.centre) - Vec3::new(0.5, 0.5, 0.0)).length() < 1e-5);
        for p in [Vec3::new(40.0, 0.0, 10.0), Vec3::new(-30.0, 60.0, 90.0)] {
            let (c, m) = (v.of(p), v.matrix().transform_point3(p));
            assert!((c.x * 2.0 - 1.0 - m.x).abs() < 1e-4 && (c.y * 2.0 - 1.0 - m.y).abs() < 1e-4);
        }
    }

    #[test]
    fn a_floor_is_cut_to_the_map_and_a_ceiling_is_left_alone() {
        let v = View::new(Vec3::new(0.0, 0.0, 60.0), 70.0, Vec3::new(0.0, 0.0, 1060.0));
        let big = |z: f32| [Vec3::new(-5000.0, -5000.0, z), Vec3::new(5000.0, -5000.0, z), Vec3::new(0.0, 9000.0, z)];
        let eye = Vec3::new(-300.0, 0.0, 120.0);
        let mut out = Vec::new();
        fall(&v, &[big(0.0)], 1.0, eye, &mut out);
        assert!(!out.is_empty());
        for c in out.chunks(6) {
            assert!((-0.001..=1.001).contains(&c[3]) && (-0.001..=1.001).contains(&c[4]));
        }
        out.clear();
        fall(&v, &[big(200.0)], 1.0, eye, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn the_sun_comes_first_then_the_lamps_overhead() {
        let at = Vec3::new(0.0, 0.0, 60.0);
        let lamp = |x: f32, z: f32| Lamp { at: Vec3::new(x, 0.0, z), radius: 400.0, colour: Vec3::ONE };
        assert_eq!(light_at(at, Vec3::Z, 0.8, &[lamp(100.0, 200.0)]), at + Vec3::Z * 1000.0);
        assert!((light_at(at, Vec3::Z, 0.3, &[lamp(100.0, 200.0)]) - Vec3::new(100.0, 0.0, 200.0)).length() < 1e-3);
        // One under the body casts nothing on the floor; with no lamp it falls straight down.
        assert_eq!(light_at(at, Vec3::Z, 0.0, &[lamp(100.0, -20.0)]), at + Vec3::Z * 1000.0);
    }

    #[test]
    fn a_shadow_comes_in_a_second_and_goes_with_distance() {
        assert_eq!((strength(0.0, 0.0), strength(0.0, 0.5), strength(0.0, 3.0)), (0.0, 0.5, 1.0));
        assert_eq!((strength(1000.0, 9.0), strength(1100.0, 9.0), strength(1300.0, 9.0)), (1.0, 0.5, 0.0));
    }

    #[test]
    fn the_land_is_split_as_it_is_cooked() {
        let mut out = Vec::new();
        land(&|x, y| Some(x * 0.1 + y * 0.2), Vec3::new(1.0, 1.0, -100.0), Vec3::new(127.0, 127.0, 100.0), &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!((out[0][0].truncate(), out[0][2].truncate()), (Vec2::ZERO, Vec2::splat(128.0)));
    }
}
