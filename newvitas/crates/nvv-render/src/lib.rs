//! Renderer on an OpenGL ES 2-style subset through `glow`: vitaGL on the Vita (functions from
//! `vglGetProcAddress`), desktop GL 3.3 compatibility for the PC preview. One shader, written in
//! GLSL 1.x with explicit precisions (highp for world positions, mediump for lighting, lowp for
//! colours), which vitaGL's GLSL translator accepts. It is built twice: without `discard` for
//! opaque and blended parts, with it for alpha-tested ones. On the Vita's PowerVR GPU a shader
//! that can discard turns off hidden-surface removal for its draws, so opaque terrain and
//! buildings must not go through it.

pub mod cooked;
pub mod packed;
pub mod par;
pub mod gxm_tex;
pub mod scene;
pub mod shadows;
pub mod sky;
pub mod water;
pub mod without;
pub mod actors;
pub mod lamps;
#[cfg(any(test, feature = "plan-trace"))]
pub mod motion;
pub mod pipboy;
pub mod reflectron;
pub mod firstperson;
pub mod thirdperson;
pub mod pad;
pub mod ui;
pub mod glass;
pub mod edges;
pub mod blastfx;
pub mod marks;
pub mod sharper;
pub mod texture;

use glam::{Mat4, Vec3};
use glow::HasContext;
use nvv_mesh::{Alpha, Part};

pub use glow;

pub(crate) const PRELUDE_DESKTOP: &str = "#version 120\n#define highp\n#define mediump\n#define lowp\n";
pub(crate) const PRELUDE_VITA: &str = "";

/// The vertex shaders' fog, put in place of their `//FOG` line: the share of fog colour at a
/// distance is the weather's own, ((distance - near) / (far - near)) ^ power [NVForever
/// `fog.rs` GAME_FOG, fitted to the original's frames], and never less than what hides the
/// end of the drawn world (`u_fog_near` to `u_fog_far`).
const FOG: &str = r#"
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp vec3 u_haze;
mediump float fog_share(highp float d) {
    highp float haze = pow(clamp((d - u_haze.x) * u_haze.y, 0.00001, 1.0), u_haze.z);
    return max(haze, clamp((d - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0));
}
"#;

const VS: &str = r#"
uniform highp mat4 u_viewproj;
#ifdef PLAIN
// Where it stands about the camera, and its size: cooked geometry is not turned.
uniform highp vec4 u_place;
#else
uniform highp mat4 u_model;
uniform highp vec3 u_origin;
uniform highp vec3 u_camera;
#endif
uniform mediump vec3 u_sun_dir;
//FOG
#ifndef PLAIN
uniform highp vec4 u_sink_rect;
uniform highp float u_sink;
uniform highp vec4 u_point;
uniform mediump vec3 u_point_col;
#endif
uniform mediump vec3 u_ambient;
uniform mediump vec3 u_sun_col;
// The fog's colour through the grade, but for its offset ([`fog_through`]).
uniform mediump vec3 u_fog_col;
uniform mediump vec3 u_grade_off;
attribute highp vec3 a_pos;
#ifdef PACKED
// Cooked vertices: the normal on an unfolded octahedron, texture coordinates in steps.
attribute mediump vec2 a_nrm;
uniform highp float u_uv_scale;
#else
attribute mediump vec3 a_nrm;
#endif
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
varying highp vec2 v_uv;
// All the light that falls here, what the fog leaves of it, and the opacity; what the fog adds
// (graded), and the share that shows or the alpha it is cut at. The pixels only have the texture
// left to do: a forest's leaves and ground are each drawn some times over, and light, fog and
// grade for every pixel of them took the Vita 41 ms a frame at Jacobstown (2026-12-28).
varying mediump vec4 v_lit;
varying mediump vec4 v_add;
#ifdef FADE
// What comes or goes: (how far it is drawn, 1 / the band it fades over, the share of a
// cell just loaded that shows, 1 for a cutout: lifted as below).
uniform highp vec4 u_fade;
#ifdef CUTOUT
uniform mediump float u_alpha_ref;
#endif
#endif
#ifdef LIES
// What lies on another surface: (0, 0, 0, the steps it is lifted off it).
uniform highp vec4 u_fade;
#endif
#ifdef FALL
// A view-angle falloff: (the first angle's cosine, 1 / the way to the last's, the opacity
// at the first, what the last's adds).
uniform highp vec4 u_fade;
// (how far it is drawn, 1 / the band it fades over, the share that shows, below 0 for what
// multiplies the picture, the steps it is lifted).
uniform highp vec4 u_lies;
#endif
void main() {
    // About the origin (`about_origin`): small numbers, so near surfaces keep their order
    // in depth; `wp` is the world place for the light and fog.
    // PLAIN: without lamp, sinking and turning, half the work a corner; most of what is drawn needs none
    // (Jacobstown's 400,000 triangles, 2026-12-28). The camera is the origin of cooked geometry, so `rp`
    // is the way from it.
#ifdef PLAIN
    highp vec4 rp = vec4(a_pos * u_place.w + u_place.xyz, 1.0);
    highp float off = length(rp.xyz);
#else
    highp vec4 rp = u_model * vec4(a_pos, 1.0);
#endif
#ifdef PACKED
    mediump vec3 nrm = vec3(a_nrm, 1.0 - abs(a_nrm.x) - abs(a_nrm.y));
    mediump float under = max(-nrm.z, 0.0);
    nrm.xy -= under * (step(0.0, a_nrm) * 2.0 - 1.0);
#else
    mediump vec3 nrm = a_nrm;
#endif
#ifdef PLAIN
    mediump vec3 n = normalize(nrm);
#else
    mediump vec3 n = normalize((u_model * vec4(nrm, 0.0)).xyz);
    highp vec4 wp = rp + vec4(u_origin, 0.0);
    highp float off = length(rp.xyz);
#endif
#ifdef LIFT
    // What lies on a floor or a wall (stains, signs, cut-outs) is modelled 0.05 to 0.3 units
    // off it (NVForever nif.md, "Decal flags"), and a cooked place is a whole number of half
    // units: many came to lie in the wall or behind it, and flashed as the view moved
    // (the user's play, 2026-12-24). Off the surface by more than that rounding, to the side
    // it is seen from, and nearer in depth by some steps of the depth buffer.
#if defined(FADE) || defined(LIES)
    highp float lift = u_fade.w;
#else
    highp float lift = u_lies.w;
#endif
    // From afar the floor and what is on it are each drawn off by up to a pixel or so
    // (`cooked::LOD_PIXELS`), 2 units at 854: stains sank into the floor and came up as one
    // walked (user's playtest, 2026-12-26). As much more, never past the farthest level's.
    highp float far = min(off * 0.0025, 8.0);
#ifdef LIES
    // A solid or cut-out piece goes to that same height straight towards the eye, and stays where
    // it is on the screen: moved along its normals, a wall that lies on another came off its own
    // trims, and the room's background shone through the seams (the Ultra-Luxe; a tent's canvas,
    // cooked as a solid and a cut-out half that share their edges, 2026-12-27). Not as far
    // as it takes where it is seen edge on: a round thing's side has such normals as well.
    rp.xyz *= 1.0 - min(max(0.75, far) * lift / max(abs(dot(n, rp.xyz)), 0.03 * off), 0.5);
#else
    rp.xyz -= n * (sign(dot(n, rp.xyz)) * max(0.75, far) * lift);
#endif
#endif
#ifndef PLAIN
    // Distant terrain under the loaded cells sinks out of sight (u_sink is 0 for the rest).
    highp float inside = step(u_sink_rect.x, wp.x) * step(wp.x, u_sink_rect.z) * step(u_sink_rect.y, wp.y) * step(wp.y, u_sink_rect.w);
    wp.z -= u_sink * inside;
    rp.z -= u_sink * inside;
#endif
    gl_Position = u_viewproj * rp;
#ifdef LIFT
    gl_Position.z -= (0.001 + 0.0000015 * gl_Position.w) * lift;
#endif
    mediump float sun = max(dot(n, u_sun_dir), 0.0);
#ifndef PLAIN
    // The point light: half-Lambert (so a face turned a little away still catches it) by
    // a fall-off to its radius; none at radius 0.
    highp vec3 pd = u_point.xyz - wp.xyz;
    highp float pl = length(pd);
    mediump float lamp = (0.5 + 0.5 * dot(n, pd / max(pl, 1.0))) * clamp(1.0 - pl / max(u_point.w, 1.0), 0.0, 1.0) * step(1.0, u_point.w);
#endif
#ifdef PACKED
    v_uv = a_uv * u_uv_scale;
#else
    v_uv = a_uv;
#endif
    v_lit = vec4(a_col.rgb * (u_ambient + u_sun_col * sun), a_col.a);
#ifdef PLAIN
    highp vec3 way = rp.xyz;
    highp float away = off;
#else
    // The point light is added after the vertex colour (baked interiors keep their light
    // there, dark where the Pip-Boy's is wanted).
    v_lit.rgb += u_point_col * lamp;
    highp vec3 way = wp.xyz - u_camera;
    highp float away = length(way);
#endif
    mediump float fog = fog_share(away);
#ifdef FALL
#ifndef LAYER
    // [NOLIGHT006.vso] (`nvv_cooked::falloff::opacity`).
    highp float side = clamp((abs(dot(n, way / max(away, 0.001))) - u_fade.x) * u_fade.y, 0.0, 1.0);
    v_lit.a *= u_fade.z + u_fade.w * side * side * (3.0 - 2.0 * side);
#endif
    // It goes at the end of its reach, and comes with its cell, bit by bit: a light's glow on a
    // floor came and went at once as one walked. What multiplies the picture goes to white, as in fog.
    mediump float keep = clamp((u_lies.x - away) * u_lies.y, 0.0, abs(u_lies.z));
    v_lit.a *= keep;
    fog = mix(fog, 1.0, (1.0 - keep) * step(u_lies.z, 0.0));
#endif
    v_lit.rgb *= 1.0 - fog;
    v_add = vec4(u_fog_col * fog + u_grade_off, 1.0);
#ifdef FADE
    v_add.w = clamp((u_fade.x - away) * u_fade.y, 0.0, u_fade.z);
#ifdef CUTOUT
    // A cut-out (grass, twigs) shrinks away by its picture's own alpha: the grain of what is
    // solid left single dots standing over the tops of the grass.
    v_add.w = mix(1.01, u_alpha_ref, min(v_add.w * 1.5, 1.0));
#endif
#endif
}
"#;

/// The world's pixels: the texture in the light its corners were given (`VS`), through the grade.
const FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump float u_tex_alpha;
uniform mediump vec3 u_grade_a;
uniform mediump vec3 u_grade_b;
varying highp vec2 v_uv;
varying mediump vec4 v_lit;
varying mediump vec4 v_add;
#if defined(CUTOUT) && !defined(FADE)
uniform mediump float u_alpha_ref;
#endif
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    // How solid it is, where that matters: a forest's leaves are many layers deep, and each step counts for each
    // (Jacobstown, the Vita, 2026-12-28). What is packed and not blended covers what is behind it.
#if defined(LAYER)
    mediump float a = v_lit.a;
#elif defined(PACKED) && defined(CUTOUT)
    mediump float a = v_lit.a * t.a;
#elif defined(PACKED) && !defined(FALL)
    mediump float a = 1.0;
#else
    mediump float a = v_lit.a * mix(1.0, t.a, u_tex_alpha);
#endif
#ifdef CUTOUT
#ifdef FADE
    if (a < v_add.w) discard;
#else
    if (a < u_alpha_ref) discard;
#endif
#else
#ifdef FADE
    // Dissolved over the screen's pixels, as no order of drawing is needed so (the
    // original's BSFadeNode fades objects in and out by their distance).
    highp float grain = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
    if (v_add.w <= grain) discard;
#endif
#endif
    // The grade ([`grade_parts`]).
    mediump vec3 own = u_grade_a;
    mediump vec3 grey = u_grade_b;
    mediump vec3 eye = vec3(0.299, 0.587, 0.114);
    mediump vec3 c = t.rgb * v_lit.rgb;
    mediump float l = dot(c, eye);
    mediump vec4 o;
    o.rgb = c * own + v_add.rgb + grey * l;
    o.a = a;
    gl_FragColor = o;
}
"#;

/// The pixels of people and what they hold (`actors`): as the world's, with the shine of what they
/// wear (the original's specular and environment light, `actors::shine`).
pub(crate) const PEOPLE_FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump vec3 u_grade_a;
uniform mediump vec3 u_grade_b;
varying highp vec2 v_uv;
varying mediump vec4 v_lit;
varying mediump vec4 v_add;
#ifdef CUTOUT
uniform mediump float u_alpha_ref;
#endif
#ifdef SHINE
// The highlight's glossiness and colour, and the light of the sky and ground that metal mirrors.
uniform mediump float u_gloss;
uniform mediump vec3 u_high;
uniform mediump vec3 u_mirror;
// The normal and the way half between the sun and the eye; how strong the mirrored light and the
// highlight are here.
varying mediump vec4 v_nrm;
varying mediump vec4 v_half;
#endif
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump float a = v_lit.a * t.a;
#ifdef CUTOUT
    if (a < u_alpha_ref) discard;
#endif
    mediump vec3 c = t.rgb * v_lit.rgb;
#ifdef SHINE
    // Blinn's highlight.
    c += u_mirror * v_nrm.w + u_high * (v_half.w * pow(max(dot(normalize(v_nrm.xyz), v_half.xyz), 0.0), u_gloss));
#endif
    mediump vec3 own = u_grade_a;
    mediump vec3 grey = u_grade_b;
    mediump vec3 eye = vec3(0.299, 0.587, 0.114);
    mediump float l = dot(c, eye);
    mediump vec4 o;
    o.rgb = c * own + v_add.rgb + grey * l;
    o.a = a;
    gl_FragColor = o;
}
"#;

const SKY_VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
uniform mediump float u_scroll;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = u_viewproj * (u_model * vec4(a_pos, 1.0));
    // On the far plane: drawn after the opaque world, it shows only where nothing is.
    gl_Position.z = gl_Position.w * 0.99999;
    v_uv = vec2(a_uv.x, a_uv.y + u_scroll);
    v_col = a_col;
}
"#;

/// Sky parts: the dome mixes the horizon, lower and upper sky colours by its vertex colour's
/// red, green and blue (u_textured 0); clouds and the sun are their texture times a colour
/// (u_textured 1). Graded like the world.
const SKY_FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump float u_textured;
uniform lowp vec3 u_horizon;
uniform lowp vec3 u_lower;
uniform lowp vec3 u_upper;
uniform mediump vec4 u_color;
uniform mediump vec3 u_grade_a;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump vec3 dome = v_col.r * u_horizon + v_col.g * u_lower + v_col.b * u_upper;
    mediump vec3 c = mix(dome, t.rgb, u_textured) * u_color.rgb;
    mediump float a = mix(1.0, t.a, u_textured) * v_col.a * u_color.a;
    gl_FragColor = vec4(c * u_grade_a + u_grade_off + u_grade_b * dot(c, vec3(0.299, 0.587, 0.114)), a);
}
"#;

/// Which buffers go to main memory first, a test's: 1 vertices, 2 indices, 3 both. vitaGL gives
/// `STATIC_DRAW` video memory while there is some.
pub static ASIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn place(what: u8) -> u32 {
    if ASIDE.load(std::sync::atomic::Ordering::Relaxed) & what != 0 { glow::DYNAMIC_DRAW } else { glow::STATIC_DRAW }
}

/// Bytes per interleaved vertex: position 3f, normal 3f, uv 2f, colour 4ub.
pub const VERTEX_BYTES: i32 = 36;

/// Vertex layout of a GPU part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// 36 B: position 3f, normal 3f, uv 2f, colour 4ub (parts built at run time).
    Full,
    /// 36 B actor vertex (`nvv_cooked::actors`): position 3f, normal 3 × i8, uv 2f, colour 4ub,
    /// palette slots 4ub, weights 4ub normalized.
    Actor,
}

pub struct GpuPart {
    pub layout: Layout,
    vbo: glow::Buffer,
    ibo: glow::Buffer,
    index_count: i32,
    index_type: u32,
    pub texture: Option<usize>,
    pub alpha: Alpha,
}

impl GpuPart {
    pub fn triangles(&self) -> usize {
        (self.index_count / 3) as usize
    }
}

#[derive(Default)]
pub struct GpuModel {
    pub parts: Vec<GpuPart>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Lighting {
    pub sun_dir: Vec3,
    pub sun_col: Vec3,
    pub ambient: Vec3,
    pub fog_col: Vec3,
    /// From where to where the fog hides the end of what is drawn; nothing is drawn past it.
    pub fog_near: f32,
    pub fog_far: f32,
    /// The place's own fog: near, far and power (`nvv_cooked::sky::SkyData::haze_at`).
    pub haze: [f32; 3],
    /// Colour grade as an affine map, row-major 3×3 then the offset
    /// (`nvv_cooked::sky::Grade::affine`); identity by default.
    pub grade: [f32; 12],
    /// A point light: position and radius (radius 0: none), its colour (the Pip-Boy's).
    pub point: [f32; 4],
    pub point_col: Vec3,
}

impl Lighting {
    /// All its numbers but the ambient and the point light's, to tell whether it is the one a program was given
    /// last (lamps change those two for each person, the rest is the place's).
    pub(crate) fn numbers(&self) -> [f32; 26] {
        let mut n = [0.0; 26];
        let vectors = [self.sun_dir, self.sun_col, self.fog_col];
        for (to, v) in n.chunks_exact_mut(3).zip(vectors) {
            to.copy_from_slice(&v.to_array());
        }
        n[9..12].copy_from_slice(&self.haze);
        n[12..24].copy_from_slice(&self.grade);
        n[24] = self.fog_near;
        n[25] = self.fog_far;
        n
    }

    /// The share of fog colour at distance `d`, as the shaders have it ([`FOG`]).
    pub fn fog_share(&self, d: f32) -> f32 {
        let [near, far, power] = self.haze;
        let haze = ((d - near) / (far - near).max(1.0)).clamp(1e-5, 1.0).powf(power);
        haze.max(((d - self.fog_near) / (self.fog_far - self.fog_near)).clamp(0.0, 1.0))
    }
}

/// A fog that is nowhere ([`Lighting::haze`]).
pub const NO_HAZE: [f32; 3] = [1.0e7, 2.0e7, 1.0];

/// Sets a program's own fog from `light`.
pub(crate) unsafe fn set_haze(gl: &glow::Context, haze: &Option<glow::UniformLocation>, light: &Lighting) {
    let [near, far, power] = light.haze;
    gl.uniform_3_f32(haze.as_ref(), near, 1.0 / (far - near).max(1.0), power);
}

/// Sets a program's point light from `light`.
pub(crate) unsafe fn set_point(gl: &glow::Context, point: &Option<glow::UniformLocation>, col: &Option<glow::UniformLocation>, light: &Lighting) {
    let p = light.point;
    gl.uniform_4_f32(point.as_ref(), p[0], p[1], p[2], p[3]);
    gl.uniform_3_f32(col.as_ref(), light.point_col.x, light.point_col.y, light.point_col.z);
}

/// The identity grade.
pub const NO_GRADE: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

impl Default for Lighting {
    fn default() -> Self {
        Lighting {
            sun_dir: Vec3::new(-0.4, -0.5, 0.75).normalize(),
            sun_col: Vec3::new(0.85, 0.78, 0.66),
            ambient: Vec3::new(0.42, 0.42, 0.46),
            fog_col: Vec3::new(0.78, 0.71, 0.60),
            fog_near: 6000.0,
            fog_far: 30000.0,
            haze: NO_HAZE,
            grade: NO_GRADE,
            point: [0.0; 4],
            point_col: Vec3::ZERO,
        }
    }
}

struct Uniforms {
    haze: Option<glow::UniformLocation>,
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    /// `PLAIN`'s, for the model.
    place: Option<glow::UniformLocation>,
    origin: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    sink_rect: Option<glow::UniformLocation>,
    sink: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha_ref: Option<glow::UniformLocation>,
    tex_alpha: Option<glow::UniformLocation>,
    /// Packed vertices only.
    uv_scale: Option<glow::UniformLocation>,
    /// The fading program only.
    fade: Option<glow::UniformLocation>,
    lies: Option<glow::UniformLocation>,
    ambient: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 3],
    point: Option<glow::UniformLocation>,
    point_col: Option<glow::UniformLocation>,
}

struct SkyUniforms {
    scroll: Option<glow::UniformLocation>,
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    textured: Option<glow::UniformLocation>,
    horizon: Option<glow::UniformLocation>,
    lower: Option<glow::UniformLocation>,
    upper: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 3],
}

/// How a sky part is coloured ([`Renderer::draw_sky`]).
#[derive(Clone, Copy, Debug)]
pub enum SkyPaint {
    /// The dome: horizon, lower and upper colours weighted by the vertex colour, times `color`.
    Dome { horizon: [f32; 3], lower: [f32; 3], upper: [f32; 3], color: [f32; 4] },
    /// A texture, moved by `scroll` along its height, times a colour (alpha included); `add`
    /// to what is behind it (stars, glare) or over it.
    Textured { texture: usize, color: [f32; 4], scroll: f32, add: bool },
}

#[derive(Default, Clone, Copy, Debug)]
pub struct FrameStats {
    pub draws: u32,
    pub triangles: u64,
}

pub struct Renderer {
    pub gl: glow::Context,
    /// The world's edges are made smooth on its way to the screen ([`edges`]).
    pub smooth: edges::Smooth,
    /// The world is drawn at this share of the screen's size each way, and made larger on its way
    /// to the screen; the interface is as sharp as ever. 1: on the screen itself.
    pub share: f32,
    edges: Option<Result<edges::Edges, String>>,
    /// [plain, cutout]: without and with `discard`.
    programs: [(glow::Program, Uniforms); 2],
    /// The same two for cooked pages ([`packed`]), and those for what fades in or out.
    packed_programs: Vec<(glow::Program, Uniforms)>,
    packed: packed::State,
    /// How far off cooked geometry may be drawn from afar, in pixels (`cooked::LOD_PIXELS`).
    pub lod_pixels: f32,
    /// The same for people and what they hold (`actors::LOD_PIXELS`).
    pub people_pixels: f32,
    /// The lamps that light the world outdoors this frame, at most [`lamps::MOST_OUTDOORS`].
    pub lamps: Vec<lamps::Lamp>,
    /// Index into `programs` of the program in use this frame.
    current: usize,
    /// false sends every part through the cutout program (the old single shader), to compare.
    pub split_alpha: bool,
    /// What lights and regions make of the glows that name them, at the hour.
    pub emittance: nvv_cooked::emittance::Emittance,
    sky: (glow::Program, SkyUniforms),
    /// The frame's.
    sky_grade: [f32; 12],
    /// Shared compiled skinning shader programs (plain, cutout) reused by actor rigs/models.
    pub(crate) actor_programs: Option<[(glow::Program, actors::Uniforms); actors::PROGRAMS]>,
    /// What those programs were last given, from model to model.
    pub(crate) actor_given: Option<Box<actors::Given>>,
    /// The actors' shadows (None: not drawn).
    pub shadows: Option<Box<shadows::Shadows>>,
    /// Built for vitaGL (shader prelude, texture path).
    pub(crate) vita: bool,
    pub textures: texture::TextureCache,
    pub stats: FrameStats,
    /// The frame's origin for the world programs (`about_origin`): the camera.
    origin: Vec3,
    /// The last frame's small picture ([`glass`]) and the view it was seen from; None without.
    pub behind: Option<(glow::Texture, Mat4)>,
    /// The view this frame's world is drawn from, for the next one's `behind`.
    pub seen_from: Mat4,
    /// Water was drawn since the last frame's small picture was made: `behind` is wanted.
    pub mirrors: std::cell::Cell<bool>,
}

const ATTR_POS: u32 = 0;
const ATTR_NRM: u32 = 1;
const ATTR_UV: u32 = 2;
const ATTR_COL: u32 = 3;
pub(crate) const ATTR_BONES: u32 = 4;
pub(crate) const ATTR_WEIGHTS: u32 = 5;

/// Whether the buffer bound to `target`, just made `bytes` long, has its memory.
unsafe fn stored(gl: &glow::Context, target: u32, bytes: usize) -> bool {
    if bytes == 0 {
        return true;
    }
    if cfg!(target_os = "vita") {
        // vitaGL built for speed reports no errors: its buffer's address tells (0: no room).
        let there = !gl.map_buffer_range(target, 0, bytes as i32, glow::MAP_WRITE_BIT).is_null();
        gl.unmap_buffer(target);
        there
    } else {
        gl.get_error() != glow::OUT_OF_MEMORY
    }
}

impl Renderer {
    /// `gl` must be current. `vita` picks the shader prelude.
    pub fn new(gl: glow::Context, vita: bool) -> Result<Renderer, String> {
        unsafe {
            let prelude = if vita { PRELUDE_VITA } else { PRELUDE_DESKTOP };
            let plain = build_program(&gl, prelude, vita, "")?;
            let cutout = build_program(&gl, prelude, vita, "#define CUTOUT\n")?;
            // [`packed`]'s: each without lamp and sinking first, then all of them with.
            let packed_programs = ["#define PLAIN\n", ""].iter().flat_map(|all| packed::PROGRAMS.iter().map(move |d| format!("#define PACKED\n{all}{d}"))).map(|d| build_program(&gl, prelude, vita, &d)).collect::<Result<Vec<_>, _>>()?;
            let sky = build_sky_program(&gl, prelude, vita)?;
            let mut textures = texture::TextureCache::new(&gl);
            if vita {
                textures.max_levels = 1; // see TextureCache::max_levels
                textures.gxm_direct = true; // full DXT mip chains through gxm_tex
                textures.budget_bytes = 38 * 1024 * 1024;
            }
            Ok(Renderer { gl, smooth: Default::default(), share: 1.0, edges: None, programs: [plain, cutout], packed_programs, packed: Default::default(), current: 0,lod_pixels: cooked::LOD_PIXELS, people_pixels: actors::LOD_PIXELS, lamps: Vec::new(), split_alpha: true, emittance: Default::default(), sky, sky_grade: NO_GRADE, actor_programs: None, actor_given: None, shadows: None, vita, textures, stats: FrameStats::default(), origin: Vec3::ZERO, behind: None, seen_from: Mat4::IDENTITY, mirrors: Default::default() })
        }
    }

    /// Two new buffers this many bytes long, the vertices' and the indices', bound. An error, and
    /// neither kept, when the GPU has no room: vitaGL then leaves a buffer without memory, and
    /// what was written to it went to address 0 (the Securitron vault after the casinos, the
    /// user's Vita, 2026-12-25).
    fn buffers(&mut self, vertex_bytes: usize, index_bytes: usize) -> Result<(glow::Buffer, glow::Buffer), String> {
        if self.textures.no_room {
            // Told so already and nothing given back since: vitaGL would wait seconds again.
            return Err("no room on the GPU".into());
        }
        let gl = &self.gl;
        unsafe {
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_size(glow::ARRAY_BUFFER, vertex_bytes as i32, place(1));
            if !stored(gl, glow::ARRAY_BUFFER, vertex_bytes) {
                gl.delete_buffer(vbo);
                self.textures.no_room = true;
                return Err("no room on the GPU".into());
            }
            let ibo = match gl.create_buffer() {
                Ok(b) => b,
                Err(e) => {
                    gl.delete_buffer(vbo);
                    return Err(e);
                }
            };
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            gl.buffer_data_size(glow::ELEMENT_ARRAY_BUFFER, index_bytes as i32, place(2));
            if !stored(gl, glow::ELEMENT_ARRAY_BUFFER, index_bytes) {
                gl.delete_buffer(vbo);
                gl.delete_buffer(ibo);
                self.textures.no_room = true;
                return Err("no room on the GPU".into());
            }
            Ok((vbo, ibo))
        }
    }

    /// [`Self::buffers`] with these bytes in them.
    fn buffers_of(&mut self, vertices: &[u8], indices: &[u8]) -> Result<(glow::Buffer, glow::Buffer), String> {
        let made = self.buffers(vertices.len(), indices.len())?;
        unsafe {
            if !vertices.is_empty() {
                self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, vertices);
            }
            if !indices.is_empty() {
                self.gl.buffer_sub_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, 0, indices);
            }
        }
        Ok(made)
    }

    /// Uploads one part. Indices go as u16 when the part allows it.
    pub fn upload_part(&mut self, part: &Part, texture: Option<usize>) -> Result<GpuPart, String> {
        self.leave_packed();
        let n = part.positions.len();
        let mut bytes = Vec::with_capacity(n * VERTEX_BYTES as usize);
        for i in 0..n {
            for f in part.positions[i] {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in part.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]) {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in part.uvs.get(i).copied().unwrap_or([0.0, 0.0]) {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            bytes.extend_from_slice(&part.colors.get(i).copied().unwrap_or([255; 4]));
        }
        let (idx, index_type): (Vec<u8>, u32) = if n <= u16::MAX as usize {
            (part.indices.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect(), glow::UNSIGNED_SHORT)
        } else {
            (part.indices.iter().flat_map(|&i| i.to_le_bytes()).collect(), glow::UNSIGNED_INT)
        };
        let (vbo, ibo) = self.buffers_of(&bytes, &idx)?;
        Ok(GpuPart {
            layout: Layout::Full,
            vbo,
            ibo,
            index_count: part.indices.len() as i32,
            index_type,
            texture,
            alpha: part.alpha.unwrap_or(Alpha::Opaque),
        })
    }

    /// Uploads an actor batch (36-byte actor vertices, u16 indices).
    pub fn upload_actor(&mut self, vertices: &[u8], indices: &[u16], texture: Option<usize>, alpha: Alpha) -> Result<GpuPart, String> {
        self.leave_packed();
        let (vbo, ibo) = self.buffers_of(vertices, index_bytes(indices))?;
        Ok(GpuPart { layout: Layout::Actor, vbo, ibo, index_count: indices.len() as i32, index_type: glow::UNSIGNED_SHORT, texture, alpha })
    }

    pub fn begin(&mut self, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4]) {
        self.stats = FrameStats::default();
        self.open_edges();
        self.origin = camera;
        self.begin_packed(viewproj, camera, light);
        let gl = &self.gl;
        unsafe {
            // The colour behind everything is the fog's (Sky::Update, `sky.cpp`), and goes through
            // the grade with the rest of the picture: it is seen in the seams of the game's own
            // tents and trims, which shone out of a dark room without it.
            let behind = graded(&light.grade, [clear[0], clear[1], clear[2]]);
            gl.clear_color(behind[0], behind[1], behind[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            if without::left_out(7) {
                gl.enable(glow::SCISSOR_TEST);
                gl.scissor(448, 256, 64, 32);
            } else if cfg!(feature = "plan-trace") {
                gl.disable(glow::SCISSOR_TEST);
            }
            for (program, u) in &self.programs {
                set_frame(gl, *program, u, viewproj, camera, light);
            }
            {
                let (program, u) = &self.sky;
                gl.use_program(Some(*program));
                gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
                gl.uniform_1_i32(u.tex.as_ref(), 0);
                set_grade(gl, &u.grade, &light.grade);
                self.sky_grade = light.grade;
            }
            gl.use_program(Some(self.programs[0].0));
            self.current = 0;
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE); // foliage and many kit pieces are double-sided
            gl.enable_vertex_attrib_array(ATTR_POS);
            gl.enable_vertex_attrib_array(ATTR_NRM);
            gl.enable_vertex_attrib_array(ATTR_UV);
            gl.enable_vertex_attrib_array(ATTR_COL);
        }
    }

    /// Draws models over what is on the screen with a camera of their own (the race menu's
    /// machine): their own depth, the colours kept. Then [`Renderer::draw`] and
    /// [`Renderer::end`].
    pub fn begin_over(&mut self, viewproj: &Mat4, camera: Vec3, light: &Lighting) {
        self.begin_overlay();
        self.origin = camera;
        let gl = &self.gl;
        unsafe {
            for (program, u) in &self.programs {
                set_frame(gl, *program, u, viewproj, camera, light);
            }
            gl.use_program(Some(self.programs[0].0));
        }
        self.current = 0;
    }

    /// Draws from here cover only `rect` of a `canvas` (a screen's units), as if it were the
    /// whole picture; returns the viewport to give [`Renderer::end_window`]. What is drawn may
    /// still run over the edges, and has to be covered.
    pub fn begin_window(&mut self, rect: [f32; 4], canvas: [f32; 2]) -> [i32; 4] {
        self.leave_packed();
        let gl = &self.gl;
        unsafe {
            let mut v = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut v);
            let (kx, ky) = (v[2] as f32 / canvas[0], v[3] as f32 / canvas[1]);
            gl.viewport(v[0] + (rect[0] * kx).round() as i32, v[1] + ((canvas[1] - rect[1] - rect[3]) * ky).round() as i32, (rect[2] * kx).round() as i32, (rect[3] * ky).round() as i32);
            v
        }
    }

    pub fn end_window(&mut self, whole: [i32; 4]) {
        self.leave_packed();
        unsafe { self.gl.viewport(whole[0], whole[1], whole[2], whole[3]) };
    }

    /// Draws one part with a model matrix. `terrain_layer` uses only the vertex alpha.
    pub fn draw(&mut self, part: &GpuPart, model: &Mat4, terrain_layer: bool) {
        self.leave_packed();
        let (alpha_ref, blend) = match part.alpha {
            Alpha::Opaque => (-1.0, false),
            Alpha::Test(t) => (t as f32 / 255.0, false),
            Alpha::Blend | Alpha::Add | Alpha::Multiply => (0.004, true),
        };
        let (from, onto) = blend_factors(part.alpha);
        let wanted = if !self.split_alpha || matches!(part.alpha, Alpha::Test(_)) { 1 } else { 0 };
        let gl = &self.gl;
        unsafe {
            if wanted != self.current {
                gl.use_program(Some(self.programs[wanted].0));
                self.current = wanted;
            }
            let u = &self.programs[wanted].1;
            gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &model_about(model, self.origin).to_cols_array());
            gl.uniform_1_f32(u.alpha_ref.as_ref(), alpha_ref);
            gl.uniform_1_f32(u.tex_alpha.as_ref(), if terrain_layer { 0.0 } else { 1.0 });
            if blend {
                gl.enable(glow::BLEND);
                gl.blend_func(from, onto);
                gl.depth_mask(false);
            } else {
                gl.disable(glow::BLEND);
                gl.depth_mask(true);
            }
            let tex = part.texture.map_or(self.textures.white(), |i| self.textures.get(i));
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            bind_part(gl, part);
            gl.draw_elements(glow::TRIANGLES, part.index_count, part.index_type, 0);
        }
        self.stats.draws += 1;
        self.stats.triangles += (part.index_count / 3) as u64;
    }

    /// Draws one sky part on the far plane (depth tested, no depth writes, blended) with its
    /// model matrix, usually the camera's position and a scale. Call after the opaque world,
    /// so the GPU shades only the sky that shows.
    /// Makes the next `draw` switch back to the world programs (after a module used its own).
    pub(crate) fn release_program(&mut self) {
        self.leave_packed();
        self.current = usize::MAX;
    }

    pub fn draw_sky(&mut self, part: &GpuPart, model: &Mat4, paint: SkyPaint) {
        self.leave_packed();
        let gl = &self.gl;
        let (program, u) = &self.sky;
        unsafe {
            gl.use_program(Some(*program));
            self.current = usize::MAX;
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &model.to_cols_array());
            let tex = match paint {
                SkyPaint::Dome { horizon, lower, upper, color } => {
                    gl.uniform_1_f32(u.textured.as_ref(), 0.0);
                    gl.uniform_3_f32(u.horizon.as_ref(), horizon[0], horizon[1], horizon[2]);
                    gl.uniform_3_f32(u.lower.as_ref(), lower[0], lower[1], lower[2]);
                    gl.uniform_3_f32(u.upper.as_ref(), upper[0], upper[1], upper[2]);
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], color[3]);
                    self.textures.white()
                }
                SkyPaint::Textured { texture, color, scroll, add } => {
                    gl.uniform_1_f32(u.scroll.as_ref(), scroll);
                    if add {
                        gl.blend_func(glow::SRC_ALPHA, glow::ONE);
                        crate::set_grade(gl, &u.grade, &grade_of_added(&self.sky_grade));
                    }
                    gl.uniform_1_f32(u.textured.as_ref(), 1.0);
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], color[3]);
                    self.textures.get(texture)
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            bind_part(gl, part);
            gl.draw_elements(glow::TRIANGLES, part.index_count, part.index_type, 0);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
            if matches!(paint, SkyPaint::Textured { add: true, .. }) {
                crate::set_grade(gl, &u.grade, &self.sky_grade);
            }
        }
        self.stats.draws += 1;
        self.stats.triangles += (part.index_count / 3) as u64;
    }

    /// Lowers every vertex inside `rect` (min x, min y, max x, max y, world units) by `amount`
    /// for the draws that follow; amount 0 turns it off.
    pub fn set_sink(&mut self, rect: [f32; 4], amount: f32) {
        self.leave_packed();
        let gl = &self.gl;
        unsafe {
            for (program, u) in &self.programs {
                gl.use_program(Some(*program));
                give_sink(gl, u, rect, amount);
            }
            self.packed.sinks(rect, amount);
            if let Some((program, _)) = self.programs.get(self.current) {
                gl.use_program(Some(*program));
            }
        }
    }

    /// Frees a part's buffers (vitaGL releases them once the GPU is done with them).
    /// Rewrites a part's vertices from the start (the same layout and count or fewer):
    /// a speaking face's moved vertices.
    pub fn update_vertices(&mut self, part: &GpuPart, bytes: &[u8]) {
        self.leave_packed();
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(part.vbo));
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        }
    }

    pub fn delete_part(&mut self, part: GpuPart) {
        unsafe {
            self.gl.delete_buffer(part.vbo);
            self.gl.delete_buffer(part.ibo);
        }
    }

    /// Draws over the frame with its own depth (the Pip-Boy): the depth cleared, the 3D
    /// state set as [`Renderer::begin`] sets it, the colour kept.
    pub fn begin_overlay(&mut self) {
        self.leave_packed();
        let gl = &self.gl;
        unsafe {
            gl.depth_mask(true);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.enable_vertex_attrib_array(ATTR_POS);
            gl.enable_vertex_attrib_array(ATTR_NRM);
            gl.enable_vertex_attrib_array(ATTR_UV);
            gl.enable_vertex_attrib_array(ATTR_COL);
        }
    }

    pub fn end(&mut self) {
        self.leave_packed();
        unsafe {
            self.gl.depth_mask(true);
            self.gl.disable(glow::BLEND);
        }
    }
}

/// A texture drawn into (the Pip-Boy's screen): a framebuffer with one colour texture.
pub struct RenderTarget {
    fbo: glow::Framebuffer,
    pub texture: glow::Texture,
    pub width: i32,
    pub height: i32,
    prev: (Option<glow::Framebuffer>, [i32; 4]),
}

impl RenderTarget {
    pub fn new(gl: &glow::Context, width: i32, height: i32) -> Result<RenderTarget, String> {
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA as i32, width, height, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            let prev = Self::current(gl);
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev.0);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("render target {width}x{height} incomplete ({status:#x})"));
            }
            Ok(RenderTarget { fbo, texture, width, height, prev })
        }
    }

    pub(crate) unsafe fn current(gl: &glow::Context) -> (Option<glow::Framebuffer>, [i32; 4]) {
        let id = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32;
        let mut vp = [0i32; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut vp);
        (std::num::NonZeroU32::new(id).map(glow::NativeFramebuffer), vp)
    }

    /// Draws go into the texture from here (cleared to `clear`), the viewport set to its
    /// `region` (x, y, width, height in texels).
    pub fn begin(&mut self, gl: &glow::Context, clear: [f32; 4], region: [i32; 4]) {
        unsafe {
            self.prev = Self::current(gl);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.width, self.height);
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.viewport(region[0], region[1], region[2], region[3]);
        }
    }

    /// The picture on the screen, the last frame's, made as small as this one: before anything of
    /// a frame is drawn.
    pub fn copy_shown(&self, gl: &glow::Context) {
        unsafe {
            let (screen, v) = Self::current(gl);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, screen);
            if screen.is_none() {
                gl.read_buffer(glow::FRONT);
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.fbo));
            gl.blit_framebuffer(v[0], v[1], v[0] + v[2], v[1] + v[3], 0, 0, self.width, self.height, glow::COLOR_BUFFER_BIT, glow::LINEAR);
            if screen.is_none() {
                gl.read_buffer(glow::BACK);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(v[0], v[1], v[2], v[3]);
        }
    }

    /// Where vitaGL keeps the texture's texels: rows of `width` rounded up to 8, RGBA. Nothing is
    /// waited for, what is there may still be a frame before what was drawn last.
    #[cfg(target_os = "vita")]
    pub fn data(&self, gl: &glow::Context) -> Option<*const u8> {
        extern "C" {
            fn vglGetTexDataPointer(target: u32) -> *mut core::ffi::c_void;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            let at = vglGetTexDataPointer(glow::TEXTURE_2D) as *const u8;
            (!at.is_null()).then_some(at)
        }
    }

    /// Back to the framebuffer and viewport drawn to before `begin`.
    pub fn end(&mut self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.prev.0);
            let v = self.prev.1;
            gl.viewport(v[0], v[1], v[2], v[3]);
        }
    }
}

/// Binds a part's buffers and its vertex layout to the four attributes.
pub(crate) unsafe fn bind_part(gl: &glow::Context, part: &GpuPart) {
    gl.enable_vertex_attrib_array(ATTR_POS);
    gl.enable_vertex_attrib_array(ATTR_NRM);
    gl.enable_vertex_attrib_array(ATTR_UV);
    gl.enable_vertex_attrib_array(ATTR_COL);
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(part.vbo));
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(part.ibo));
    match part.layout {
        Layout::Full => {
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, VERTEX_BYTES, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::FLOAT, false, VERTEX_BYTES, 12);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, VERTEX_BYTES, 24);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, VERTEX_BYTES, 32);
        }
        Layout::Actor => {
            let stride = nvv_cooked::actors::VERTEX_BYTES as i32;
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, stride, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::BYTE, true, stride, 12);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, stride, 16);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, stride, 24);
            gl.vertex_attrib_pointer_f32(ATTR_BONES, 4, glow::UNSIGNED_BYTE, false, stride, 28);
            gl.vertex_attrib_pointer_f32(ATTR_WEIGHTS, 4, glow::UNSIGNED_BYTE, true, stride, 32);
        }
    }
}

/// u16 indices as the bytes GL takes (both targets are little endian).
pub(crate) fn index_bytes(indices: &[u16]) -> &[u8] {
    // SAFETY: any u16 is two valid bytes, and bytes need no alignment.
    unsafe { std::slice::from_raw_parts(indices.as_ptr().cast(), std::mem::size_of_val(indices)) }
}

/// `viewproj` (its near plane at 10) with everything some 0.35% of its distance nearer in depth and at the same
/// place on the screen: for what lies loose on the cooked floors and shelves. Those are up to a quarter
/// of a unit off by the cook's rounding, and up to a pixel at the far levels: papers and books sank into them and
/// came up again as the view moved (the user's play, 2026-12-28).
pub(crate) fn nearer(viewproj: &Mat4) -> Mat4 {
    let mut vp = *viewproj;
    vp.w_axis.z -= 0.07;
    vp
}

/// `viewproj` for points given about `origin` (`viewproj` × a move by `origin`), worked
/// in f64. The world is drawn about the camera: at absolute coordinates (Goodsprings
/// lies near x = -67000, where an f32 step is 0.008 units) each vertex's product with
/// the view-projection loses about 0.01 units of depth, and surfaces closer than about
/// 0.05 units (a rug or paper on a floor, kit walls laid over each other) took turns in
/// front from frame to frame (`depth_precision_tests`). The original draws each object
/// through its world-view matrix made on the CPU, so its vertices stay small too.
pub(crate) fn about_origin(viewproj: &Mat4, origin: Vec3) -> Mat4 {
    (viewproj.as_dmat4() * glam::DMat4::from_translation(origin.as_dvec3())).as_mat4()
}

/// A model matrix whose result is about `origin`: its move less the origin (an f32
/// subtraction of near numbers, so exact or close to it).
pub(crate) fn model_about(model: &Mat4, origin: Vec3) -> Mat4 {
    let mut m = *model;
    m.w_axis -= origin.extend(0.0);
    m
}

/// Gives a world program the frame's camera and light, and no sinking. The program
/// draws about the camera ([`about_origin`]): models through [`model_about`].
pub(crate) unsafe fn set_frame(gl: &glow::Context, program: glow::Program, u: &Uniforms, viewproj: &Mat4, camera: Vec3, light: &Lighting) {
    gl.use_program(Some(program));
    gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &about_origin(viewproj, camera).to_cols_array());
    gl.uniform_3_f32(u.origin.as_ref(), camera.x, camera.y, camera.z);
    gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
    gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
    gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
    gl.uniform_3_f32(u.ambient.as_ref(), light.ambient.x, light.ambient.y, light.ambient.z);
    let fog = fog_through(&light.grade, light.fog_col);
    gl.uniform_3_f32(u.fog_col.as_ref(), fog.x, fog.y, fog.z);
    gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
    gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
    set_haze(gl, &u.haze, light);
    gl.uniform_4_f32(u.sink_rect.as_ref(), 0.0, 0.0, 0.0, 0.0);
    gl.uniform_1_f32(u.sink.as_ref(), 0.0);
    gl.uniform_1_i32(u.tex.as_ref(), 0);
    set_grade(gl, &u.grade, &light.grade);
    set_point(gl, &u.point, &u.point_col, light);
}

/// How far what stands in `rect` sinks, for the program in use.
pub(crate) unsafe fn give_sink(gl: &glow::Context, u: &Uniforms, rect: [f32; 4], amount: f32) {
    gl.uniform_4_f32(u.sink_rect.as_ref(), rect[0], rect[1], rect[2], rect[3]);
    gl.uniform_1_f32(u.sink.as_ref(), amount);
}

/// The blend equation's factors, of what is drawn and of the picture.
pub(crate) fn blend_factors(alpha: Alpha) -> (u32, u32) {
    match alpha {
        Alpha::Add => (glow::SRC_ALPHA, glow::ONE),
        Alpha::Multiply => (glow::ZERO, glow::SRC_COLOR),
        _ => (glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA),
    }
}

/// The fog's colour and the grade for a blended part: what is added fades to nothing in the
/// fog, and the picture under it has the grade's offset already; what multiplies the picture
/// fades to white and is not graded, being no light.
pub(crate) fn blended_look(alpha: Alpha, fog: Vec3, grade: &[f32; 12]) -> (Vec3, [f32; 12]) {
    match alpha {
        Alpha::Add => (Vec3::ZERO, grade_of_added(grade)),
        Alpha::Multiply => (Vec3::ONE, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
        _ => (fog, *grade),
    }
}

/// `grade` for what is added to a picture that has the grade's offset already.
pub(crate) fn grade_of_added(grade: &[f32; 12]) -> [f32; 12] {
    std::array::from_fn(|i| if i < 9 { grade[i] } else { 0.0 })
}

/// The fog's colour through `grade`, but for its offset: the world's corners add that.
pub(crate) fn fog_through(g: &[f32; 12], fog: Vec3) -> Vec3 {
    Vec3::new(Vec3::from_slice(&g[0..3]).dot(fog), Vec3::from_slice(&g[3..6]).dot(fog), Vec3::from_slice(&g[6..9]).dot(fog))
}

/// `c` through `grade`, as the shaders do it.
fn graded(grade: &[f32; 12], c: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| ((0..3).map(|k| grade[r * 3 + k] * c[k]).sum::<f32>() + grade[9 + r]).clamp(0.0, 1.0))
}

/// The eye's share of each colour in a grey, as the shaders have it (`nvv_cooked::sky::Grade::affine`).
const EYE: [f32; 3] = [0.299, 0.587, 0.114];

/// A grade's 3 x 3 as the shaders take it: a factor of each colour, and what each gets of the grey of all three.
/// Every grade of the game is of that kind (saturation, a tint by the grey, contrast and brightness), and so are
/// two of them one after the other: half the work a pixel of three whole rows. What is not comes as near as it can.
fn grade_parts(g: &[f32; 12]) -> [[f32; 3]; 2] {
    let grey: [f32; 3] = std::array::from_fn(|r| {
        let others = (0..3).filter(|&k| k != r);
        others.clone().map(|k| g[r * 3 + k] * EYE[k]).sum::<f32>() / others.map(|k| EYE[k] * EYE[k]).sum::<f32>()
    });
    [std::array::from_fn(|r| g[r * 4] - grey[r] * EYE[r]), grey]
}

/// The names of a grade's uniforms ([`set_grade`]).
pub(crate) const GRADE: [&str; 3] = ["u_grade_a", "u_grade_b", "u_grade_off"];

/// Sets the three grade uniforms: [`grade_parts`], then the offset.
pub(crate) unsafe fn set_grade(gl: &glow::Context, u: &[Option<glow::UniformLocation>; 3], g: &[f32; 12]) {
    let [own, grey] = grade_parts(g);
    for (loc, v) in u.iter().zip([own, grey, [g[9], g[10], g[11]]]) {
        gl.uniform_3_f32(loc.as_ref(), v[0], v[1], v[2]);
    }
}

/// A shader's text with the Vita's own half-size numbers where it asks for medium precision. vitaGL
/// drops the word and makes them all full ones; what a corner hands to the pixels is kept in the
/// graphics chip's memory for triangles, and with too much of it there a frame is drawn in parts:
/// the Securitron vault 15 frames a second instead of 29, Jacobstown 21 (the Vita, 2026-12-28).
/// Texture places stay whole: a half has too few steps for them. The world and the people alone, whose
/// texts are written for it: the Vita's compiler refuses a mix of halves by a whole number (the sky's),
/// not knowing which of its functions is meant.
fn halves(src: &str, pixels: bool) -> String {
    if !src.contains("varying mediump vec4 v_lit;") {
        return src.to_string();
    }
    let src = src.replace("varying mediump vec4 ", "varying half4 ").replace("varying lowp vec4 ", "varying half4 ");
    if !pixels {
        return src;
    }
    // The pixels' own sums as well: inside `main` alone, what the program is given stays as vitaGL sets it.
    ["\n    mediump ", "\n    lowp "].iter().fold(src, |s, word| s.replace(&format!("{word}vec4 "), "\n    half4 ").replace(&format!("{word}vec3 "), "\n    half3 ").replace(&format!("{word}float "), "\n    half "))
}


/// Compiles both stages with `defines` after the prelude and links them.
pub(crate) unsafe fn compile(gl: &glow::Context, program: glow::Program, prelude: &str, vita: bool, defines: &str, vs: &str, fs: &str) -> Result<(), String> {
    let compile_stage = |kind: u32, src: &str| -> Result<glow::Shader, String> {
        let s = gl.create_shader(kind)?;
        let fs_precision = if vita && kind == glow::FRAGMENT_SHADER { "precision mediump float;\n" } else { "" };
        let src = if vita { halves(src, kind == glow::FRAGMENT_SHADER) } else { src.to_string() };
        gl.shader_source(s, &format!("{prelude}{defines}{fs_precision}{src}"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            let log = gl.get_shader_info_log(s);
            gl.delete_shader(s);
            return Err(format!("shader: {log}"));
        }
        Ok(s)
    };
    let vs_s = compile_stage(glow::VERTEX_SHADER, &vs.replace("//FOG\n", FOG))?;
    let fs_s = match compile_stage(glow::FRAGMENT_SHADER, fs) {
        Ok(s) => s,
        Err(e) => {
            gl.delete_shader(vs_s);
            return Err(e);
        }
    };
    gl.attach_shader(program, vs_s);
    gl.attach_shader(program, fs_s);
    gl.bind_attrib_location(program, ATTR_POS, "a_pos");
    gl.bind_attrib_location(program, ATTR_NRM, "a_nrm");
    gl.bind_attrib_location(program, ATTR_UV, "a_uv");
    gl.bind_attrib_location(program, ATTR_COL, "a_col");
    gl.bind_attrib_location(program, ATTR_BONES, "a_bones");
    gl.bind_attrib_location(program, ATTR_WEIGHTS, "a_weights");
    gl.link_program(program);
    // On the Vita both are compiled by now, and what the compiler had to say is with them.
    let linked = gl.get_program_link_status(program);
    let why = if linked { String::new() } else { [vs_s, fs_s].map(|s| gl.get_shader_info_log(s)).join(" / ") };
    // Mark shaders for deletion WITHOUT calling `glDetachShader`: in vitaGL the compiled
    // `SceGxmProgram` lives inside the shader struct and is freed immediately if
    // `attached_prog_cnt` drops to 0. Leaving them attached keeps them alive for `program`
    // and frees both shaders automatically when `glDeleteProgram(program)` is called.
    gl.delete_shader(vs_s);
    gl.delete_shader(fs_s);
    if !linked {
        return Err(format!("link: {} {why}", gl.get_program_info_log(program)));
    }
    Ok(())
}

unsafe fn grade_locations(gl: &glow::Context, program: glow::Program) -> [Option<glow::UniformLocation>; 3] {
    GRADE.map(|n| gl.get_uniform_location(program, n))
}

/// The world shader with `defines` after the prelude, and its uniforms.
unsafe fn build_program(gl: &glow::Context, prelude: &str, vita: bool, defines: &str) -> Result<(glow::Program, Uniforms), String> {
    let program = gl.create_program()?;
    if let Err(e) = compile(gl, program, prelude, vita, defines, VS, FS) {
        gl.delete_program(program);
        return Err(e);
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    let u = Uniforms {
        haze: loc("u_haze"),
        viewproj: loc("u_viewproj"),
        model: loc("u_model"),
        place: loc("u_place"),
        origin: loc("u_origin"),
        camera: loc("u_camera"),
        sun_dir: loc("u_sun_dir"),
        fog_near: loc("u_fog_near"),
        fog_far: loc("u_fog_far"),
        sink_rect: loc("u_sink_rect"),
        sink: loc("u_sink"),
        tex: loc("u_tex"),
        alpha_ref: loc("u_alpha_ref"),
        tex_alpha: loc("u_tex_alpha"),
        uv_scale: loc("u_uv_scale"),
        fade: loc("u_fade"),
        lies: loc("u_lies"),
        ambient: loc("u_ambient"),
        sun_col: loc("u_sun_col"),
        fog_col: loc("u_fog_col"),
        grade: grade_locations(gl, program),
        point: loc("u_point"),
        point_col: loc("u_point_col"),
    };
    Ok((program, u))
}

/// The sky shader and its uniforms.
unsafe fn build_sky_program(gl: &glow::Context, prelude: &str, vita: bool) -> Result<(glow::Program, SkyUniforms), String> {
    let program = gl.create_program()?;
    if let Err(e) = compile(gl, program, prelude, vita, "", SKY_VS, SKY_FS) {
        gl.delete_program(program);
        return Err(e);
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    let u = SkyUniforms {
        scroll: loc("u_scroll"),
        viewproj: loc("u_viewproj"),
        model: loc("u_model"),
        tex: loc("u_tex"),
        textured: loc("u_textured"),
        horizon: loc("u_horizon"),
        lower: loc("u_lower"),
        upper: loc("u_upper"),
        color: loc("u_color"),
        grade: grade_locations(gl, program),
    };
    Ok((program, u))
}

/// World matrix of a placed reference: translation, rotation `Rx(−x)·Ry(−y)·Rz(−z)`, uniform scale.
pub fn placement_matrix(p: &nvv_esm::typed::Placement) -> Mat4 {
    let r = p.rotation();
    let s = p.scale;
    Mat4::from_cols_array(&[
        r[0][0] * s, r[1][0] * s, r[2][0] * s, 0.0,
        r[0][1] * s, r[1][1] * s, r[2][1] * s, 0.0,
        r[0][2] * s, r[1][2] * s, r[2][2] * s, 0.0,
        p.pos[0], p.pos[1], p.pos[2], 1.0,
    ])
}

#[cfg(test)]
mod depth_precision_tests {
    use glam::{DVec3, Mat4, Vec3, Vec4};

    /// The world vertex shader's arithmetic (`VS`: `wp = u_model * vec4(a_pos, 1.0)`,
    /// `gl_Position = u_viewproj * wp`) in f32, as the GPU does it, to the 24-bit depth the
    /// framebuffer keeps.
    fn depth(viewproj: Mat4, model: Mat4, a_pos: Vec3) -> Option<u32> {
        let wp = model * Vec4::new(a_pos.x, a_pos.y, a_pos.z, 1.0);
        let c = viewproj * wp;
        if c.w <= 0.0 {
            return None;
        }
        let z = (c.z / c.w) * 0.5 + 0.5;
        (0.0..=1.0).contains(&z).then(|| (z as f64 * ((1u32 << 24) - 1) as f64).round() as u32)
    }

    /// How many of the floor points a surface `gap` units over the floor fails to cover
    /// (its depth not nearer: LEQUAL lets the floor through or ties), for cameras walking
    /// through Goodsprings, with the world drawn at its absolute coordinates (as before) or
    /// about the camera as the renderer now draws it (`about_origin`, `model_about`).
    fn misses(gap: f32, relative: bool) -> (u32, u32) {
        // The world's projection (World::new: 65 degrees, near 10, far FOG_FAR + 2000).
        let proj = Mat4::perspective_rh_gl(65f32.to_radians(), 960.0 / 544.0, 10.0, 302_000.0);
        let floor = 8302.37f64;
        let (mut miss, mut all) = (0, 0);
        for step in 0..64 {
            // A walk: the eye 60 units over the floor, a third of a unit a frame.
            let eye = DVec3::new(-67162.4 + step as f64 * 0.31, 2165.7 + step as f64 * 0.17, floor + 60.0);
            // Looking about, 20 to 35 degrees down.
            let (yaw, down) = (step as f64 * 0.37, 0.35 + (step % 7) as f64 * 0.04);
            let look = DVec3::new(yaw.cos() * down.cos(), yaw.sin() * down.cos(), -down.sin()).as_vec3();
            // The game's view-projection, made in f32 at absolute coordinates (World::frame).
            let cam = eye.as_vec3();
            let vp_abs = proj * Mat4::look_to_rh(cam, look, Vec3::Z);
            let (vp, model) = if relative {
                (super::about_origin(&vp_abs, cam), super::model_about(&Mat4::IDENTITY, cam))
            } else {
                (vp_abs, Mat4::IDENTITY)
            };
            for i in 0..24 {
                for j in 0..24 {
                    // Floor points 100 to 400 units ahead, the vertices as the cook stores
                    // them (f32 world coordinates).
                    let (ahead, across) = (100.0 + i as f64 * 12.5, -150.0 + j as f64 * 12.7);
                    let p = DVec3::new(eye.x + ahead * yaw.cos() - across * yaw.sin(), eye.y + ahead * yaw.sin() + across * yaw.cos(), floor);
                    let under = p.as_vec3();
                    let over = (p + DVec3::Z * gap as f64).as_vec3();
                    let (Some(a), Some(b)) = (depth(vp, model, under), depth(vp, model, over)) else { continue };
                    all += 1;
                    if b >= a {
                        miss += 1;
                    }
                }
            }
        }
        (miss, all)
    }

    #[test]
    fn what_the_corners_hand_on_is_in_halves_on_the_vita() {
        let (corners, pixels) = (super::halves(super::VS, false), super::halves(super::FS, true));
        for text in [&corners, &pixels] {
            assert!(text.contains("varying half4 v_lit;") && text.contains("varying half4 v_add;"));
            assert!(text.contains("varying highp vec2 v_uv;"));
        }
        assert!(pixels.contains("    half3 c = ") && pixels.contains("uniform mediump vec3 u_grade_a;"));
        assert!(corners.contains("    mediump vec3 n = "));
        // A mix by a whole number is a text the Vita's compiler does not take in halves.
        assert_eq!(super::halves(super::SKY_FS, true), super::SKY_FS);
        for text in [super::FS, super::PEOPLE_FS] {
            assert!(!super::halves(text, true).split(';').any(|l| l.contains("mix(") && l.contains(".rgb")), "a mix of halves");
        }
    }

    /// `LIFT` in the vertex shader: a piece lying on a floor covers it, near and far, also
    /// where the cook's rounding put it in the floor or half a unit under it.
    #[test]
    fn what_lies_on_a_floor_covers_it_near_and_far() {
        let proj = Mat4::perspective_rh_gl(65f32.to_radians(), 960.0 / 544.0, 10.0, 302_000.0);
        let eye = Vec3::new(0.0, 0.0, 60.0);
        let up = |p: Vec3| (p.length() * 0.0025).clamp(0.75, 8.0);
        for away in [100.0f32, 400.0, 1_000.0, 3_000.0, 5_000.0] {
            let look = (Vec3::new(away, 0.0, 0.0) - eye).normalize();
            let vp = super::about_origin(&(proj * Mat4::look_to_rh(eye, look, Vec3::Z)), eye);
            for across in -40..40 {
                let floor = Vec3::new(away, across as f32 * away * 0.01, 0.0) - eye;
                let under = depth(vp, Mat4::IDENTITY, floor).unwrap();
                let lies = |gap: f32, lifted: bool| {
                    let mut p = floor + Vec3::Z * gap;
                    if lifted {
                        p -= Vec3::Z * (Vec3::Z.dot(p).signum() * up(p));
                    }
                    let mut c = vp * p.extend(1.0);
                    if lifted {
                        c.z -= 0.001 + 0.0000015 * c.w;
                    }
                    ((c.z / c.w * 0.5 + 0.5) as f64 * ((1u32 << 24) - 1) as f64).round() as u32
                };
                assert!(lies(-0.5, false) >= under, "without the lift the floor wins");
                // The floor and the stain each at a level a pixel off (544 lines, 65 degrees).
                let pixel = away * (65f32.to_radians() * 0.5).tan() * 2.0 / 544.0;
                if away >= 854.0 {
                    assert!(lies(-pixel, true) < under, "a pixel under it at {away}, {across}");
                }
                for gap in [-0.5, 0.0, 0.05, 0.3] {
                    assert!(lies(gap, true) < under, "{gap} at {away}, {across}");
                }
                // A road one step over the ground covers the ground's layers, half a step over it,
                // and a stain two steps over it the road, also where the cook's rounding is against it.
                let at = |gap: f32, lift: f32| {
                    let mut p = floor + Vec3::Z * gap;
                    p -= Vec3::Z * (Vec3::Z.dot(p).signum() * up(p) * lift);
                    let c = vp * p.extend(1.0);
                    (((c.z - (0.001 + 0.0000015 * c.w) * lift) / c.w * 0.5 + 0.5) as f64 * ((1u32 << 24) - 1) as f64).round() as u32
                };
                assert!(at(0.0, 0.5) < under && at(-0.25, 1.0) < at(0.0, 0.5) && at(-0.25, 2.0) < at(0.0, 1.0), "{away}, {across}");
                // A solid piece goes towards the eye: over the floor as well, a step over what
                // lies a step lower, and at the very place on the screen it had.
                let solid = |gap: f32, lift: f32| {
                    let p = floor + Vec3::Z * gap;
                    let p = p * (1.0 - (up(p) * lift / Vec3::Z.dot(p).abs().max(0.03 * p.length())).min(0.5));
                    vp * p.extend(1.0)
                };
                let deep = |c: glam::Vec4, lift: f32| (((c.z - (0.001 + 0.0000015 * c.w) * lift) / c.w * 0.5 + 0.5) as f64 * ((1u32 << 24) - 1) as f64).round() as u32;
                for gap in [-0.5, 0.0, 0.05, 0.3] {
                    let (one, two) = (solid(gap, 1.0), solid(gap, 2.0));
                    assert!(deep(one, 1.0) < under && deep(two, 2.0) < deep(one, 1.0), "{gap} at {away}, {across}");
                    let was = vp * (floor + Vec3::Z * gap).extend(1.0);
                    let moved = |c: glam::Vec4| ((c.x / c.w - was.x / was.w) * 480.0).hypot((c.y / c.w - was.y / was.w) * 272.0);
                    assert!(moved(one) < 0.05 && moved(two) < 0.05, "{gap} at {away}, {across}: {} pixels", moved(two));
                }
            }
        }
    }

    /// A paper on a floor the cook rounded up over it is seen, as far as loose things are drawn,
    /// and what stands a hand's breadth behind something is not.
    #[test]
    fn what_lies_loose_on_a_floor_covers_it() {
        let proj = Mat4::perspective_rh_gl(65f32.to_radians(), 960.0 / 544.0, 10.0, 302_000.0);
        let eye = Vec3::new(0.0, 0.0, 110.0);
        for away in [80.0f32, 200.0, 800.0, 2_000.0, crate::actors::LOOSE_DISTANCE] {
            let to = Vec3::new(away, away * 0.1, 0.0) - eye;
            let vp = super::about_origin(&(proj * Mat4::look_to_rh(eye, to.normalize(), Vec3::Z)), eye);
            let near = super::nearer(&vp);
            let floor = depth(vp, Mat4::IDENTITY, to).unwrap();
            // The paper a quarter of a unit under the floor, where the same line of sight meets it.
            let paper = to * (110.25 / 110.0);
            assert!(depth(vp, Mat4::IDENTITY, paper).unwrap() > floor, "without it the floor wins at {away}");
            assert!(depth(near, Mat4::IDENTITY, paper).unwrap() < floor, "at {away}");
            assert!(depth(near, Mat4::IDENTITY, to * (1.0 + 16.0 / away.min(2_000.0))).unwrap() > floor, "through it at {away}");
            let (a, b) = (vp * to.extend(1.0), near * to.extend(1.0));
            assert_eq!((a.x, a.y, a.w), (b.x, b.y, b.w));
        }
    }

    #[test]
    fn near_surfaces_keep_their_order_when_drawn_about_the_camera() {
        for gap in [0.005f32, 0.01, 0.02, 0.05, 0.1, 0.5] {
            let (ma, n) = misses(gap, false);
            let (mr, _) = misses(gap, true);
            eprintln!("gap {gap}: absolute {ma}/{n} misordered, about the camera {mr}/{n}");
            assert!(n > 30_000);
            // About the camera, a surface 0.01 units over the floor covers it everywhere
            // (at 0.005 the 24-bit depth itself runs out at 400 units, on a few points).
            if gap >= 0.01 {
                assert_eq!(mr, 0, "gap {gap}");
            } else {
                assert!(mr * 1000 < n, "gap {gap}: {mr}/{n}");
            }
            // At Goodsprings' absolute coordinates, surfaces 0.02 or less apart lose often.
            if gap <= 0.02 {
                assert!(ma > n / 10, "gap {gap}: {ma}/{n}");
            }
        }
    }

    #[test]
    fn the_view_looks_along_its_direction_at_goodsprings() {
        // A unit direction added to an eye at Goodsprings rounds to the f32 grid there
        // (0.0078 units across x): looking at that point turns the view.
        let worst = |to: bool| {
            let mut worst = 0.0f32;
            for k in 0..200 {
                let cam = Vec3::new(-67162.4 + k as f32 * 0.137, 2165.7 + k as f32 * 0.051, 8362.4);
                let a = k as f32 * 0.031;
                let dir = Vec3::new(a.cos() * 0.9, a.sin() * 0.9, -0.2).normalize();
                let m = if to { Mat4::look_to_rh(cam, dir, Vec3::Z) } else { Mat4::look_at_rh(cam, cam + dir, Vec3::Z) };
                let forward = -Vec3::new(m.x_axis.z, m.y_axis.z, m.z_axis.z);
                worst = worst.max(forward.angle_between(dir).to_degrees());
            }
            worst
        };
        let (at, to) = (worst(false), worst(true));
        eprintln!("view turned by up to {at:.3} degrees looking at cam + dir, {to:.5} looking along dir");
        assert!(at > 0.1, "{at}");
        assert!(to < 0.001, "{to}");
    }

    #[test]
    fn drawing_about_the_camera_puts_everything_where_it_was() {
        let proj = Mat4::perspective_rh_gl(65f32.to_radians(), 960.0 / 544.0, 10.0, 302_000.0);
        let cam = Vec3::new(-67162.4, 2165.7, 8362.4);
        let look = Vec3::new(0.8, 0.3, -0.2);
        let vp = proj * Mat4::look_to_rh(cam, look, Vec3::Z);
        // The view as the CPU made it, worked in f64: the truth both are measured against.
        let truth = vp.as_dmat4();
        let model = Mat4::from_scale_rotation_translation(Vec3::splat(1.5), glam::Quat::from_rotation_z(0.7), Vec3::new(-66900.0, 2300.0, 8300.0));
        let (rvp, rm) = (super::about_origin(&vp, cam), super::model_about(&model, cam));
        for p in [Vec3::ZERO, Vec3::new(30.0, -12.0, 4.0), Vec3::new(-100.0, 50.0, 80.0), Vec3::new(150.0, 40.0, -5.0)] {
            let t = truth * model.as_dmat4() * p.as_dvec3().extend(1.0);
            let t = t.truncate() / t.w;
            let b = rvp * (rm * p.extend(1.0));
            let b = (b.truncate() / b.w).as_dvec3();
            // Where it is on the screen and how deep, as the f64 view has it.
            assert!((t.x - b.x).abs() < 1e-5 && (t.y - b.y).abs() < 1e-5, "{t} {b}");
            assert!((t.z - b.z).abs() < 2e-7, "{t} {b}");
            // The world place the light and fog use (`wp = rp + u_origin`).
            let w = (rm * p.extend(1.0)).truncate() + cam;
            assert!(w.distance((model * p.extend(1.0)).truncate()) < 0.02);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colour behind a room is as dark as the room's fog comes out of the shaders.
    #[test]
    fn a_grade_is_a_factor_and_a_share_of_the_grey() {
        use nvv_cooked::sky::Grade;
        let some = [
            Grade::default(),
            Grade { saturation: 1.1, contrast_avg_lum: 0.2, contrast: 1.1, brightness: 1.3, tint: [0.99, 0.66, 0.03], tint_amount: 0.39, ..Grade::default() },
            Grade { saturation: 0.0, contrast: 0.9, tint: [0.2, 1.0, 0.3], tint_amount: 1.0, ..Grade::default() },
            Grade { saturation: 0.7, brightness: 0.8, tint: [0.5, 0.6, 1.0], tint_amount: 0.2, ..Grade::default() },
        ].map(|g| g.affine());
        // One after the other, as a script's over the weather's.
        let both = |a: &[f32; 12], b: &[f32; 12]| -> [f32; 12] {
            std::array::from_fn(|i| if i < 9 { (0..3).map(|k| a[i / 3 * 3 + k] * b[k * 3 + i % 3]).sum() } else { 0.0 })
        };
        for (a, b) in some.iter().flat_map(|a| some.iter().map(move |b| (a, b))) {
            let g = both(a, b);
            let [own, grey] = grade_parts(&g);
            for r in 0..3 {
                for k in 0..3 {
                    let made = grey[r] * EYE[k] + if r == k { own[r] } else { 0.0 };
                    assert!((made - g[r * 3 + k]).abs() < 1e-5, "{r} {k}: {made} for {}", g[r * 3 + k]);
                }
            }
        }
    }

    #[test]
    fn what_is_behind_a_room_goes_through_its_grade() {
        assert_eq!(graded(&NO_GRADE, [0.2, 0.4, 0.6]), [0.2, 0.4, 0.6]);
        // A teal fog in the image space of the Ultra-Luxe's dining room.
        let g = nvv_cooked::sky::Grade { saturation: 0.9, contrast_avg_lum: 0.11, contrast: 1.55, brightness: 1.0, tint: [0.643, 0.569, 0.451], tint_amount: 0.65, ..Default::default() }.affine();
        let c = graded(&g, [69.0 / 255.0, 120.0 / 255.0, 128.0 / 255.0]);
        assert!(c.iter().all(|v| (0.3..0.55).contains(v)), "{c:?}");
        assert_eq!(graded(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, -0.5, -0.5, -0.5], [0.2, 0.4, 0.6]), [0.0, 0.0, 0.6 - 0.5]);
    }
}
