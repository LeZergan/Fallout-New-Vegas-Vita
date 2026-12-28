//! What lies over the world's picture before the interface: the image space modifiers' blur,
//! radial blur and double vision, and the glow of what is bright (the original's bloom).
//!
//! All of it comes from one small copy of the picture. The graphics chip makes that copy itself
//! (`glBlitFramebuffer`, a quarter of each side); a second small pass softens it and keeps in its
//! alpha how bright each spot is; one quad lays it over the picture, a single texture read a
//! pixel for the blur and the glow together. The copy is of the frame before, made before this
//! one's drawing begins ([`Glass::before`]): made in the middle of it, the chip put away the
//! whole picture and its depth and took them up again, and firing a gun in Goodsprings was
//! 12 late frames a second (1.5 without; device run t-f5, 2026-12-25). Only a strong blur or
//! double vision, over a frame that must not carry the interface into it, still does that. The copy by `glCopyTexSubImage2D` took 40-90 ms a
//! frame on the Vita (device log 2026-12-02), which is why there was none.

use crate::{RenderTarget, Renderer};
use glow::HasContext;

const WIDTH: i32 = 240;
const HEIGHT: i32 = 136;

const VS: &str = r#"
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
varying highp vec2 v_uv;
void main() {
    gl_Position = vec4(a_pos.xy, 0.0, 1.0);
    v_uv = a_uv;
}
"#;

/// Five reads about each spot; the alpha is how far it is over the threshold. The picture read
/// has the last frame's own glow in it, which is taken off first ([`own`], `u_own`): glowing for
/// its own glow, a bright sky went on to plain white (the user, 2026-12-26). It is worked out
/// from what is seen alone: with the last glow itself taken off, its errors grew from frame to
/// frame into stripes all over the dam's sky (device run r6d1).
const SOFT: &str = r#"
uniform sampler2D u_tex;
uniform highp vec4 u_own;
uniform highp vec2 u_reach;
uniform mediump float u_over;
varying highp vec2 v_uv;
void main() {
    lowp vec3 a = texture2D(u_tex, v_uv + u_reach).rgb;
    lowp vec3 b = texture2D(u_tex, v_uv - u_reach).rgb;
    lowp vec3 c = texture2D(u_tex, v_uv + vec2(u_reach.x, -u_reach.y)).rgb;
    lowp vec3 d = texture2D(u_tex, v_uv + vec2(-u_reach.x, u_reach.y)).rgb;
    lowp vec3 m = texture2D(u_tex, v_uv).rgb;
    mediump vec3 s = (a + b + c + d + m) * 0.2;
    highp float y = max(s.r, max(s.g, s.b));
    highp float own = min(y, max((sqrt(u_own.x * u_own.x + u_own.y * y) - u_own.x) * u_own.z, y * u_own.w));
    gl_FragColor = vec4(s * (own / max(y, 0.004)), clamp((own - u_over) * 2.5, 0.0, 1.0));
}
"#;

/// What the soft copy holds where the interface lay: what is round that box, drawn in from its
/// four sides, the nearer the more. Left without its glow there, the box was seen as a duller
/// one round the health and the crosshair over anything bright (the user, 2026-12-26).
/// The sides at the screen's own edge have nothing beyond them (`u_sides` 0). Never brighter than
/// what is seen in the box itself: a dark tower behind a message has no sky's glow over it.
const FILL: &str = r#"
uniform sampler2D u_tex;
uniform highp vec4 u_own;
uniform highp vec4 u_box;
uniform mediump vec4 u_sides;
uniform highp vec2 u_reach;
uniform mediump float u_over;
varying highp vec2 v_uv;
mediump vec4 soft(highp vec2 p) {
    mediump vec3 s = texture2D(u_tex, p).rgb + texture2D(u_tex, p + u_reach).rgb + texture2D(u_tex, p - u_reach).rgb;
    s = (s + texture2D(u_tex, p + vec2(u_reach.x, -u_reach.y)).rgb + texture2D(u_tex, p + vec2(-u_reach.x, u_reach.y)).rgb) * 0.2;
    highp float y = max(s.r, max(s.g, s.b));
    highp float own = min(y, max((sqrt(u_own.x * u_own.x + u_own.y * y) - u_own.x) * u_own.z, y * u_own.w));
    return vec4(s * (own / max(y, 0.004)), clamp((own - u_over) * 2.5, 0.0, 1.0));
}
void main() {
    highp vec2 low = (v_uv - u_box.xy) * vec2(1.76, 1.0);
    highp vec2 high = (u_box.zw - v_uv) * vec2(1.76, 1.0);
    mediump vec4 w = u_sides / (vec4(low.x, low.y, high.x, high.y) + 0.004);
    mediump vec4 all = soft(vec2(u_box.x, v_uv.y)) * w.x + soft(vec2(v_uv.x, u_box.y)) * w.y;
    all += soft(vec2(u_box.z, v_uv.y)) * w.z + soft(vec2(v_uv.x, u_box.w)) * w.w;
    gl_FragColor = min(all / max(w.x + w.y + w.z + w.w, 0.001), soft(v_uv));
}
"#;

/// What the lakes mirror where the interface lay: the same, of the soft copy with its glow laid on
/// it again. Mirroring nothing there, the water had hard-edged boxes of its plain colour as wide
/// as the lines of a quest's text (device run r12m6, 2026-12-26).
const MEND: &str = r#"
uniform sampler2D u_tex;
uniform highp vec4 u_box;
uniform mediump vec4 u_sides;
uniform mediump float u_laid;
varying highp vec2 v_uv;
mediump vec3 seen(highp vec2 p) {
    mediump vec4 s = texture2D(u_tex, p);
    return s.rgb * (1.0 + s.a * u_laid);
}
void main() {
    highp vec2 low = (v_uv - u_box.xy) * vec2(1.76, 1.0);
    highp vec2 high = (u_box.zw - v_uv) * vec2(1.76, 1.0);
    mediump vec4 w = u_sides / (vec4(low.x, low.y, high.x, high.y) + 0.004);
    mediump vec3 all = seen(vec2(u_box.x, v_uv.y)) * w.x + seen(vec2(v_uv.x, u_box.y)) * w.y;
    all += seen(vec2(u_box.z, v_uv.y)) * w.z + seen(vec2(v_uv.x, u_box.w)) * w.w;
    gl_FragColor = vec4(all / max(w.x + w.y + w.z + w.w, 0.001), 1.0);
}
"#;

/// Where the interface lay over the last frame's picture, in cells of the screen: the picture's
/// copy has it in it, and it glowed and was mirrored in the lakes (2026-12-25).
#[derive(Clone, Debug, PartialEq)]
pub struct Covered {
    rows: [u64; Covered::DOWN],
}

impl Default for Covered {
    fn default() -> Self {
        Covered { rows: [0; Self::DOWN] }
    }
}

impl Covered {
    /// Screen units (960 by 544) a cell.
    const CELL: f32 = 16.0;
    const ACROSS: usize = 60;
    const DOWN: usize = 34;
    /// How far round it the soft copy still has some of it.
    const ROUND: f32 = 12.0;

    pub fn clear(&mut self) {
        self.rows = [0; Self::DOWN];
    }

    /// One piece of the interface from `x0`, `y0` to `x1`, `y1`. What covers most of the screen (a
    /// fade, a hit's red) leaves the picture under it to be seen.
    pub fn add(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        if !((x1 - x0) * (y1 - y0) < 960.0 * 544.0 * 0.4) {
            return;
        }
        let cell = |v: f32, most: usize| ((v / Self::CELL).max(0.0) as usize).min(most);
        if x1 < 0.0 || y1 < 0.0 || x0 >= 960.0 || y0 >= 544.0 {
            return;
        }
        let (a, b) = (cell(x0 - Self::ROUND, Self::ACROSS - 1), cell(x1 + Self::ROUND, Self::ACROSS - 1));
        let bits = (u64::MAX >> (63 - (b - a))) << a;
        for row in &mut self.rows[cell(y0 - Self::ROUND, Self::DOWN - 1)..=cell(y1 + Self::ROUND, Self::DOWN - 1)] {
            *row |= bits;
        }
    }

    /// Whether any of it lies between `x0`, `y0` and `x1`, `y1` (screen units).
    pub fn any(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
        let cell = |v: f32, most: usize| ((v / Self::CELL).max(0.0) as usize).min(most - 1);
        let (a, b) = (cell(x0, Self::ACROSS), cell(x1 - 0.01, Self::ACROSS));
        let bits = (u64::MAX >> (63 - (b - a))) << a;
        self.rows[cell(y0, Self::DOWN)..=cell(y1 - 0.01, Self::DOWN)].iter().any(|r| r & bits != 0)
    }

    /// Its cells as few boxes: column and row of the first, and of the one past the last. Rows
    /// alike below one another are one.
    fn boxes(&self, mut each: impl FnMut([usize; 4])) {
        let mut y = 0;
        while y < Self::DOWN {
            let row = self.rows[y];
            let end = (y + 1..Self::DOWN).find(|&k| self.rows[k] != row).unwrap_or(Self::DOWN);
            let mut left = row;
            while left != 0 {
                let a = left.trailing_zeros() as usize;
                let n = (left >> a).trailing_ones() as usize;
                each([a, y, a + n, end]);
                left &= !((u64::MAX >> (64 - n)) << a);
            }
            y = end;
        }
    }

    /// Its boxes, those that touch taken as the one round them, so that beyond each side of each
    /// lies the picture alone.
    fn apart(&self, out: &mut Vec<[usize; 4]>) {
        out.clear();
        self.boxes(|mut b| {
            while let Some(k) = out.iter().position(|o| o[0] <= b[2] && b[0] <= o[2] && o[1] <= b[3] && b[1] <= o[3]) {
                let o = out.swap_remove(k);
                b = [b[0].min(o[0]), b[1].min(o[1]), b[2].max(o[2]), b[3].max(o[3])];
            }
            out.push(b);
        });
    }
}

/// The blur's share and the glow's.
const LAY: &str = r#"
uniform sampler2D u_tex;
uniform mediump vec2 u_share;
varying highp vec2 v_uv;
void main() {
    mediump vec4 s = texture2D(u_tex, v_uv);
    gl_FragColor = vec4(s.rgb * (u_share.x + s.a * u_share.y), u_share.x);
}
"#;

/// The same with the radial blur (centre, start, over how much it grows, strength) and the double
/// vision (how far apart, how strong).
const LAY_ALL: &str = r#"
uniform sampler2D u_tex;
uniform mediump vec2 u_share;
uniform highp vec2 u_centre;
uniform mediump vec3 u_radial;
uniform highp vec2 u_double;
varying highp vec2 v_uv;
void main() {
    highp vec2 out_from = v_uv - u_centre;
    mediump float far = clamp((length(out_from) - u_radial.x) * u_radial.y, 0.0, 1.0) * u_radial.z;
    highp vec2 step = out_from * (0.06 * min(far, 2.0));
    mediump vec4 s = texture2D(u_tex, v_uv + vec2(u_double.x, 0.0)) + texture2D(u_tex, v_uv - vec2(u_double.x, 0.0));
    s += texture2D(u_tex, v_uv - step) + texture2D(u_tex, v_uv - step * 2.0);
    s *= 0.25;
    mediump float a = clamp(max(max(u_share.x, u_double.y), far * 2.0), 0.0, 1.0);
    gl_FragColor = vec4(s.rgb * (a + s.a * u_share.y), a);
}
"#;

/// What to lay over the picture this frame. Nothing is done, and nothing costs, when all are 0.
/// [NVForever image-modifiers.md §5: blur radius 0-7, a radius of 1 reaching 1/270 of the
/// screen's height to each side; double vision 0-1 of the screen's width, the copies swinging
/// between 0.2 and 1 of it over about 4 s].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenFx {
    pub blur: f32,
    pub double: f32,
    /// Seconds, for the double vision's swing.
    pub time: f32,
    /// Strength, where it starts (0 the centre, 1 the edge) and over how much it grows, centre.
    pub radial: [f32; 5],
    /// The glow's strength.
    pub glow: f32,
    /// How bright (0-1) a spot must be to glow.
    pub over: f32,
}

impl ScreenFx {
    /// The brightness that glows under a `light` (its sun and ambient light together, 0 dark):
    /// eyes used to the night find a neon sign bright that the day drowns [design, for the
    /// original's eye adaptation and bright pass].
    pub fn over_under(light: f32) -> f32 {
        0.34 + 0.42 * light.clamp(0.0, 1.0)
    }
}

impl ScreenFx {
    pub fn is_none(&self) -> bool {
        self.blur <= 0.05 && self.double <= 0.002 && self.radial[0] <= 0.01 && self.glow <= 0.0
    }

    /// Whether it must be made of this frame's own picture, and not the one before.
    fn heavy(&self) -> bool {
        self.blur > 0.05 || self.double > 0.002
    }

    /// The blur's share of the picture, and how far the soft pass reaches, in the small copy's
    /// texels.
    fn blur_of(&self) -> (f32, f32) {
        let radius = self.blur.clamp(0.0, 7.0) * 544.0 / 270.0 * WIDTH as f32 / 960.0;
        ((self.blur / 1.5).clamp(0.0, 1.0), radius.max(if self.glow > 0.0 && self.blur <= 0.05 { 3.0 } else { 1.5 }))
    }
}

/// How bright a spot was before the glow was laid `laid` strong over it, for the shaders'
/// `u_own`: a brightness `s` was seen as `y = s + laid * s * clamp((s - over) * 2.5, 0, 1)`.
/// The lesser of `y` and the greater of that curve's middle part turned about
/// (`(sqrt(x*x + y*seen) - x) * z`) and its upper part (`w * seen`).
fn own(laid: f32, over: f32) -> [f32; 4] {
    if laid < 0.01 {
        return [-1.0, 0.0, 1.0, 1.0];
    }
    [1.0 - 2.5 * laid * over, 10.0 * laid, 0.2 / laid, 1.0 / (1.0 + laid)]
}

pub struct Glass {
    small: RenderTarget,
    soft: RenderTarget,
    /// How strong the glow was laid over the last frame.
    laid: f32,
    soften: (glow::Program, [Option<glow::UniformLocation>; 4]),
    lay: (glow::Program, [Option<glow::UniformLocation>; 2]),
    lay_all: (glow::Program, [Option<glow::UniformLocation>; 5]),
    quad: glow::Buffer,
    /// The corners of what the interface covers.
    corners: glow::Buffer,
    /// The small copy under it ([`MEND`]), for the water.
    mend: (glow::Program, [Option<glow::UniformLocation>; 4]),
    /// The soft copy under the interface ([`FILL`]) and its boxes ([`Covered::apart`]).
    fill: (glow::Program, [Option<glow::UniformLocation>; 6], Vec<[usize; 4]>),
    /// The last frame showed the world as it is played, so its picture can be copied.
    played: bool,
    /// The soft copy is of the frame before this one.
    ready: bool,
    /// How much of the glow shows (0-1): it comes up again after a menu.
    up: f32,
}

impl Glass {
    pub fn new(r: &Renderer) -> Result<Glass, String> {
        let gl = &r.gl;
        let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
        let program = |fs: &str| unsafe {
            let p = gl.create_program()?;
            match crate::compile(gl, p, prelude, r.vita, "", VS, fs) {
                Ok(()) => Ok(p),
                Err(e) => {
                    gl.delete_program(p);
                    Err(format!("glass {e}"))
                }
            }
        };
        let (soften, lay, lay_all, mend, fill) = (program(SOFT)?, program(LAY)?, program(LAY_ALL)?, program(MEND)?, program(FILL)?);
        let quad = unsafe {
            let quad = gl.create_buffer()?;
            let mut v: Vec<f32> = Vec::new();
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                v.extend_from_slice(&[x, y, 0.0, x * 0.5 + 0.5, y * 0.5 + 0.5]);
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(quad));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4), glow::STATIC_DRAW);
            quad
        };
        let at = |p, n: &str| unsafe { gl.get_uniform_location(p, n) };
        Ok(Glass {
            small: RenderTarget::new(gl, WIDTH, HEIGHT)?,
            soft: RenderTarget::new(gl, WIDTH, HEIGHT)?,
            laid: 0.0,
            soften: (soften, ["u_tex", "u_reach", "u_over", "u_own"].map(|n| at(soften, n))),
            lay: (lay, ["u_tex", "u_share"].map(|n| at(lay, n))),
            lay_all: (lay_all, ["u_share", "u_centre", "u_radial", "u_double", "u_tex"].map(|n| at(lay_all, n))),
            quad,
            corners: unsafe { gl.create_buffer()? },
            mend: (mend, ["u_tex", "u_box", "u_sides", "u_laid"].map(|n| at(mend, n))),
            fill: (fill, ["u_tex", "u_box", "u_sides", "u_reach", "u_over", "u_own"].map(|n| at(fill, n)), Vec::new()),
            played: false,
            ready: false,
            up: 0.0,
        })
    }

    /// Makes the soft copy of the frame before, for `fx` to be laid over this one: to be called
    /// before anything of this frame's world is drawn, `r.seen_from` still the last one's view.
    /// `covered`: where the interface lay over that frame.
    pub fn before(&mut self, r: &mut Renderer, fx: &ScreenFx, covered: &Covered) {
        self.ready = false;
        r.behind = None;
        let played = std::mem::replace(&mut self.played, false);
        // What this frame's copy is cleared of.
        let laid = std::mem::replace(&mut self.laid, 0.0);
        if fx.is_none() || fx.heavy() || !played || crate::without::left_out(8) {
            self.up = if fx.is_none() || !played { 0.0 } else { self.up };
            return;
        }
        self.up = (self.up + 0.1).min(1.0);
        let mirrors = r.mirrors.take();
        covered.apart(&mut self.fill.2);
        let gl = &r.gl;
        unsafe {
            let (screen, view) = RenderTarget::current(gl);
            self.soften(gl, screen, view, fx, laid, true);
            // No glow of the interface, and no mirror of it.
            if !self.fill.2.is_empty() {
                self.filled(gl, fx, laid, mirrors);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(view[0], view[1], view[2], view[3]);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
        }
        r.behind = mirrors.then_some((self.small.texture, r.seen_from));
        r.stats.draws += 2;
        self.ready = true;
        r.release_program();
    }

    /// Draws over the soft copy, left bound by [`Self::soften`], where the interface lay, and with
    /// `mirrors` over the small one, left bound then.
    unsafe fn filled(&self, gl: &glow::Context, fx: &ScreenFx, laid: f32, mirrors: bool) {
        let (program, at, boxes) = &self.fill;
        let reach = fx.blur_of().1 * 0.7;
        let mut v: Vec<f32> = Vec::with_capacity(boxes.len() * 30);
        let place = |b: &[usize; 4]| {
            let (w, h) = (1.0 / Covered::ACROSS as f32, 1.0 / Covered::DOWN as f32);
            [b[0] as f32 * w, 1.0 - b[3] as f32 * h, b[2] as f32 * w, 1.0 - b[1] as f32 * h]
        };
        for b in boxes {
            let [x0, y0, x1, y1] = place(b);
            for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y0), (x1, y1), (x0, y1)] {
                v.extend_from_slice(&[x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, x, y]);
            }
        }
        gl.use_program(Some(*program));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.corners));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4), glow::STREAM_DRAW);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 20, 0);
        gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 20, 12);
        gl.uniform_1_i32(at[0].as_ref(), 0);
        gl.uniform_2_f32(at[3].as_ref(), reach / WIDTH as f32, reach / HEIGHT as f32);
        gl.uniform_1_f32(at[4].as_ref(), fx.over);
        let [x, y, z, w] = own(laid, fx.over);
        gl.uniform_4_f32(at[5].as_ref(), x, y, z, w);
        let each = |of: &Option<glow::UniformLocation>, beside: &Option<glow::UniformLocation>| {
            for (k, b) in boxes.iter().enumerate() {
                let [x0, y0, x1, y1] = place(b);
                let sides = [b[0] > 0, b[3] < Covered::DOWN, b[2] < Covered::ACROSS, b[1] > 0].map(|s| if s { 1.0 } else { 0.0 });
                if sides == [0.0; 4] {
                    continue;
                }
                gl.uniform_4_f32(of.as_ref(), x0, y0, x1, y1);
                gl.uniform_4_f32(beside.as_ref(), sides[0], sides[1], sides[2], sides[3]);
                gl.draw_arrays(glow::TRIANGLES, k as i32 * 6, 6);
            }
        };
        each(&at[1], &at[2]);
        if mirrors {
            let (program, at) = &self.mend;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.small.fbo));
            gl.bind_texture(glow::TEXTURE_2D, Some(self.soft.texture));
            gl.use_program(Some(*program));
            gl.uniform_1_i32(at[0].as_ref(), 0);
            gl.uniform_1_f32(at[3].as_ref(), laid);
            each(&at[1], &at[2]);
        }
    }

    /// The small copy of `screen`'s picture and the soft one of that; the soft one's
    /// framebuffer, without depth or blending, is left bound. `last`: the picture shown now, and
    /// not the one being drawn. Said each time, with the screen bound: said after the copy, with
    /// the small one bound, "the one being drawn" never took, and every blur was made of the frame
    /// before, its own blur and the interface in it, smearing on and on (a scorpion's sting,
    /// device run r26t2).
    unsafe fn soften(&self, gl: &glow::Context, screen: Option<glow::Framebuffer>, view: [i32; 4], fx: &ScreenFx, laid: f32, last: bool) {
        let reach = fx.blur_of().1;
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, screen);
        if screen.is_none() {
            gl.read_buffer(if last { glow::FRONT } else { glow::BACK });
        }
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.small.fbo));
        gl.blit_framebuffer(view[0], view[1], view[0] + view[2], view[1] + view[3], 0, 0, WIDTH, HEIGHT, glow::COLOR_BUFFER_BIT, glow::LINEAR);
        if screen.is_none() {
            gl.read_buffer(glow::BACK);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.soft.fbo));
        gl.viewport(0, 0, WIDTH, HEIGHT);
        self.flat(gl);
        gl.use_program(Some(self.soften.0));
        gl.uniform_1_i32(self.soften.1[0].as_ref(), 0);
        gl.uniform_2_f32(self.soften.1[1].as_ref(), reach * 0.7 / WIDTH as f32, reach * 0.7 / HEIGHT as f32);
        gl.uniform_1_f32(self.soften.1[2].as_ref(), fx.over);
        let [x, y, z, w] = own(laid, fx.over);
        gl.uniform_4_f32(self.soften.1[3].as_ref(), x, y, z, w);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.small.texture));
        gl.draw_arrays(glow::TRIANGLES, 0, 6);
    }

    /// The quad's corners, no depth, no blending.
    unsafe fn flat(&self, gl: &glow::Context) {
        gl.disable(glow::DEPTH_TEST);
        gl.depth_mask(false);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::BLEND);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.quad));
        gl.enable_vertex_attrib_array(0);
        gl.disable_vertex_attrib_array(1);
        gl.enable_vertex_attrib_array(2);
        gl.disable_vertex_attrib_array(3);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 20, 0);
        gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 20, 12);
    }

    /// Lays `fx` over what is drawn so far. The depth is not to be used after it in the frame.
    pub fn draw(&mut self, r: &mut Renderer, fx: ScreenFx) {
        let ready = std::mem::replace(&mut self.ready, false);
        self.played = !fx.is_none();
        if fx.is_none() || crate::without::left_out(8) || !(ready || fx.heavy()) {
            return;
        }
        let gl = &r.gl;
        let share = fx.blur_of().0;
        let glow = if ready { fx.glow * self.up } else { fx.glow };
        self.laid = glow;
        unsafe {
            if ready {
                self.flat(gl);
            } else {
                let (screen, view) = RenderTarget::current(gl);
                self.soften(gl, screen, view, &fx, 0.0, false);
                gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
                gl.viewport(view[0], view[1], view[2], view[3]);
            }
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.soft.texture));
            if fx.double > 0.002 || fx.radial[0] > 0.01 {
                let (p, u) = &self.lay_all;
                let swing = 0.6 + 0.4 * (fx.time * std::f32::consts::TAU / 4.0).sin();
                let [strength, start, grows, x, y] = fx.radial;
                gl.use_program(Some(*p));
                gl.uniform_1_i32(u[4].as_ref(), 0);
                gl.uniform_2_f32(u[0].as_ref(), share, glow);
                gl.uniform_2_f32(u[1].as_ref(), x, 1.0 - y);
                gl.uniform_3_f32(u[2].as_ref(), start * 0.7, 1.0 / (grows * 0.7).max(0.02), strength);
                gl.uniform_2_f32(u[3].as_ref(), fx.double.min(1.0) * swing * 0.5, if fx.double > 0.002 { (fx.double * 25.0).min(0.6) } else { 0.0 });
            } else {
                let (p, u) = &self.lay;
                gl.use_program(Some(*p));
                gl.uniform_1_i32(u[0].as_ref(), 0);
                gl.uniform_2_f32(u[1].as_ref(), share, glow);
            }
            if !crate::without::left_out(13) {
                gl.draw_arrays(glow::TRIANGLES, 0, 6);
            }
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.disable(glow::BLEND);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
            r.stats.draws += if ready { 1 } else { 3 };
        }
        r.release_program();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_interface_covers_is_a_few_boxes_and_a_fade_covers_nothing() {
        let boxes = |c: &Covered| { let mut v = Vec::new(); c.boxes(|b| v.push(b)); v };
        let mut c = Covered::default();
        c.add(0.0, 0.0, 960.0, 544.0);
        assert!(boxes(&c).is_empty());
        // Two letters beside one another in the corner, and one at the screen's far end.
        c.add(30.0, 30.0, 40.0, 50.0);
        c.add(41.0, 30.0, 52.0, 50.0);
        c.add(950.0, 530.0, 970.0, 560.0);
        assert_eq!(boxes(&c), [[1, 1, 5, 4], [58, 32, 60, 34]]);
        c.add(-50.0, 10.0, -5.0, 20.0);
        assert_eq!(boxes(&c).len(), 2);
        let mut row = Covered::default();
        row.add(0.0, 200.0, 959.0, 210.0);
        assert_eq!(boxes(&row), [[0, 11, 60, 14]]);
        row.clear();
        assert_eq!(row, Covered::default());
    }

    #[test]
    fn boxes_that_touch_are_one_and_the_picture_lies_beyond_every_side() {
        let mut c = Covered::default();
        // A meter in the corner with its label over its left end, and a crosshair.
        c.add(30.0, 470.0, 250.0, 490.0);
        c.add(30.0, 440.0, 60.0, 460.0);
        c.add(470.0, 262.0, 490.0, 282.0);
        let mut v = Vec::new();
        c.apart(&mut v);
        assert_eq!(v.len(), 2);
        let on = |x: usize, y: usize| c.rows[y] >> x & 1 == 1;
        for b in &v {
            for y in b[1]..b[3] {
                assert!((b[0] == 0 || !on(b[0] - 1, y)) && (b[2] == Covered::ACROSS || !on(b[2], y)));
            }
            for x in b[0]..b[2] {
                assert!((b[1] == 0 || !on(x, b[1] - 1)) && (b[3] == Covered::DOWN || !on(x, b[3])));
            }
        }
        // Every covered cell is in one of them.
        assert!((0..Covered::DOWN).all(|y| (0..Covered::ACROSS).all(|x| !on(x, y) || v.iter().any(|b| (b[0]..b[2]).contains(&x) && (b[1]..b[3]).contains(&y)))));
    }

    #[test]
    fn a_glow_laid_is_taken_off_again_and_never_feeds_itself() {
        let off = |o: [f32; 4], y: f32| y.min((((o[0] * o[0] + o[1] * y).sqrt() - o[0]) * o[2]).max(y * o[3]));
        for laid in [0.0, 0.05, 0.3, 0.6, 1.0] {
            for over in [0.34, 0.5, 0.76] {
                let o = own(laid, over);
                let glow = |s: f32| laid * s * ((s - over) * 2.5).clamp(0.0, 1.0);
                for k in 0..=100 {
                    let s = k as f32 / 100.0;
                    assert!((off(o, s + glow(s)) - s).abs() < 2e-3 || laid < 0.01, "{laid} {over} {s}");
                }
                // Frame after frame over the last one's: it settles, whatever sign an error comes with.
                for sign in [1.0f32, -0.6] {
                    let (mut g, mut last) = (0.0f32, 1.0f32);
                    for _ in 0..200 {
                        let seen = (0.8 + sign * g).clamp(0.0, 1.0);
                        let now = glow(off(o, seen));
                        (last, g) = ((now - g).abs(), now);
                    }
                    assert!(last < 1e-3, "{laid} {over} {sign}: {last}");
                }
            }
        }
    }

    #[test]
    fn nothing_asked_for_is_nothing_done_and_a_wide_blur_reaches_farther() {
        assert!(ScreenFx::default().is_none());
        assert!(!ScreenFx { glow: 0.2, ..Default::default() }.is_none());
        assert!(!ScreenFx { radial: [0.3, 0.0, 0.5, 0.5, 0.5], ..Default::default() }.is_none());
        let of = |blur| ScreenFx { blur, ..Default::default() }.blur_of();
        // The glow and the hit's radial blur never break the frame's drawing in two.
        assert!(!ScreenFx { glow: 0.3, radial: [0.3, 0.0, 0.5, 0.5, 0.5], ..Default::default() }.heavy());
        assert!(ScreenFx { double: 0.1, ..Default::default() }.heavy() && ScreenFx { blur: 1.0, ..Default::default() }.heavy());
        assert_eq!(of(0.0), (0.0, 1.5));
        assert_eq!(ScreenFx { glow: 0.3, ..Default::default() }.blur_of(), (0.0, 3.0));
        assert!(ScreenFx::over_under(0.1) < 0.4 && ScreenFx::over_under(1.5) > 0.75);
        assert!(of(0.5).0 < of(1.0).0 && of(3.0).0 == 1.0 && of(5.0).1 > of(3.0).1);
    }
}
