//! Draws cooked geometry: pages of packed vertices that many batches share.
//!
//! Going from one batch to the next sets only what differs. On the Vita every state change,
//! uniform or buffer costs the one thread that may call GL, and vitaGL builds the vertex
//! layout and uploads the uniforms anew after each.

use crate::{Lighting, Renderer, ATTR_COL, ATTR_NRM, ATTR_POS, ATTR_UV};
use glam::Mat4;
use glow::HasContext;
use nvv_cooked::{COLOR_AT, NORMAL_AT, UV_AT, VERTEX_BYTES};
use nvv_mesh::Alpha;

/// Microseconds spent in the GL calls of [`Renderer::draw_packed`] (the state, the uniforms
/// and the draw itself), for the world draw's parts (`cooked::take_draw_gl`): where the
/// horizon's 2.5 ms for 20 draws went on the Vita, 2026-12-16.
pub static GL_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A cooked page on the GPU ([`nvv_cooked::Page`]).
pub struct Page {
    vbo: glow::Buffer,
    ibo: glow::Buffer,
}

/// How a batch is drawn. Batches of one look may go in one draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub texture: Option<usize>,
    pub alpha: Alpha,
    pub two_sided: bool,
    /// Terrain layers: only the vertex alpha counts.
    pub layer: bool,
    /// Its texture as it is, no light on it.
    pub unlit: bool,
    /// What its colour comes from (`nvv_cooked::Batch::emit`).
    pub emit: u16,
    /// Lying on another surface (`nvv_cooked::lying`): the steps it is lifted off it, 0 for what
    /// is not in its list.
    pub lies: u8,
    /// How its opacity follows the angle it is seen at (`nvv_cooked::falloff`), 0: not.
    pub falloff: u8,
    pub uv_scale: f32,
}

/// The programs, by what they do beside the plain; [`Renderer::draw_packed`] picks one.
pub(crate) const PROGRAMS: [&str; 7] = [
    "",
    "#define CUTOUT\n#define LIES\n#define LIFT\n",
    "#define FADE\n#define LIFT\n",
    "#define FALL\n#define LIFT\n",
    "#define LIES\n#define LIFT\n",
    "#define CUTOUT\n#define FADE\n#define LIFT\n",
    // The ground's layers: blended by their corners alone, over most of the picture.
    "#define FALL\n#define LAYER\n#define LIFT\n",
];
/// All of them `PLAIN`, and all with lamp and sinking.
const ALL: usize = 2 * PROGRAMS.len();

/// The values one of the programs was last given.
#[derive(Clone, Copy, Default, PartialEq)]
struct Given {
    model: [f32; 16],
    alpha_ref: f32,
    tex_alpha: f32,
    uv_scale: f32,
    /// The fade of what comes and goes, or a view-angle falloff.
    fade: [f32; 4],
    /// What is blended: how far it is drawn, 1 / the band it fades over, the share that shows
    /// (below 0: it multiplies the picture), its lift.
    lies: [f32; 4],
    /// Unlit, how it is put on the picture, its emittance source, and the lamp that lights it.
    mood: (bool, Onto, u16, u8),
}

/// Over the picture, added to it or multiplying it: the fog and the grade follow it.
#[derive(Clone, Copy, Default, PartialEq)]
enum Onto {
    #[default]
    Over,
    Added,
    Times,
}

impl Onto {
    fn of(alpha: Alpha) -> Onto {
        match alpha {
            Alpha::Add => Onto::Added,
            Alpha::Multiply => Onto::Times,
            _ => Onto::Over,
        }
    }
}

/// The mood a frame's camera and light leave a program in ([`crate::set_frame`]).
const FRAMES_OWN: (bool, Onto, u16, u8) = (false, Onto::Over, 0, crate::lamps::NONE);

/// What is set while packed batches are drawn one after the other.
#[derive(Clone, Copy)]
struct Set {
    program: usize,
    page: glow::Buffer,
    texture: glow::Texture,
    two_sided: bool,
    /// Blended, and then how.
    blend: Option<Onto>,
}

pub(crate) struct State {
    given: [Option<Given>; ALL],
    /// Not given this frame's camera and light yet: most frames need half of the programs.
    stale: [bool; ALL],
    viewproj: Mat4,
    /// What sinks, and how far ([`Renderer::set_sink`]).
    sink: ([f32; 4], f32),
    set: Option<Set>,
    /// The frame's.
    light: Lighting,
    /// Which of [`Renderer::lamps`] lights what is drawn next ([`crate::lamps::NONE`]: the
    /// frame's own point light).
    pub(crate) lamp: u8,
    /// What is drawn next fades: how far it is drawn, and the share of it that shows.
    pub(crate) fade: Option<(f32, f32)>,
}

/// What is drawn this near the end of its reach fades, units.
pub(crate) const FADE_BAND: f32 = 500.0;

impl Default for State {
    fn default() -> State {
        State { given: Default::default(), stale: [true; ALL], viewproj: Mat4::IDENTITY, sink: Default::default(), set: None, light: Default::default(), lamp: crate::lamps::NONE, fade: None }
    }
}

impl State {
    /// The programs were given other values elsewhere.
    pub(crate) fn forget(&mut self) {
        self.set = None;
    }

    pub(crate) fn sinks(&mut self, rect: [f32; 4], amount: f32) {
        self.sink = (rect, amount);
        self.stale[PROGRAMS.len()..].fill(true);
    }
}

impl Renderer {
    /// Room on the GPU for a page, to be filled with [`Self::fill_page`].
    pub fn create_page(&mut self, vertex_bytes: usize, index_bytes: usize) -> Result<Page, String> {
        self.leave_packed();
        let (vbo, ibo) = self.buffers(vertex_bytes, index_bytes)?;
        Ok(Page { vbo, ibo })
    }

    /// Writes a part of a page not drawn yet: its vertices' or its indices' bytes from `at` on.
    pub fn fill_page(&mut self, page: &Page, indices: bool, at: usize, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.leave_packed();
        let (target, buffer) = if indices { (glow::ELEMENT_ARRAY_BUFFER, page.ibo) } else { (glow::ARRAY_BUFFER, page.vbo) };
        unsafe {
            self.gl.bind_buffer(target, Some(buffer));
            self.gl.buffer_sub_data_u8_slice(target, at as i32, bytes);
        }
    }

    pub fn delete_page(&mut self, page: Page) {
        self.leave_packed();
        unsafe {
            self.gl.delete_buffer(page.vbo);
            self.gl.delete_buffer(page.ibo);
        }
    }

    /// Draws `count` indices of a page from `first` on.
    pub fn draw_packed(&mut self, page: &Page, look: &Look, model: &Mat4, first: u32, count: u32) {
        // A glow that is black everywhere is cooked without its triangles.
        if count == 0 {
            return;
        }
        // A light that is out at this hour adds nothing: a porch lamp's beam by day.
        let shines = self.emittance.color(look.emit).map(glam::Vec3::from);
        if look.alpha == Alpha::Add && shines.is_some_and(|c| c.max_element() < 1.0 / 255.0) {
            return;
        }
        let tested = matches!(look.alpha, Alpha::Test(_));
        // A cut-out without its texture (leaves, branches) has no shape to cut: it drew as
        // solid white cards (a distant tree's before its cell came in, 2026-12-15).
        if tested && look.texture.is_none() {
            return;
        }
        if (look.alpha.blended() && crate::without::left_out(5)) || (tested && crate::without::left_out(6)) || (look.layer && crate::without::left_out(9)) {
            return;
        }
        let blend = look.alpha.blended().then_some(Onto::of(look.alpha));
        let fade = self.packed.fade;
        let falloff = nvv_cooked::falloff::of(look.falloff).filter(|_| blend.is_some());
        // What is blended lies on something as a cut-out does (`LIFT` in the shader): the falloff's
        // program with none.
        let program = if blend.is_some() { if look.layer { 6 } else { 3 } } else if fade.is_some() { if tested || !self.split_alpha { 5 } else { 2 } } else if look.lies > 0 && !tested { 4 } else { usize::from(tested || !self.split_alpha) };
        let lamp = if look.unlit { crate::lamps::NONE } else { self.packed.lamp };
        // (What is unlit has no lamp's colour either.)
        let lamp_on = !look.unlit && self.lamps.get(lamp as usize).map_or(self.packed.light.point[3], |l| l.radius) >= 1.0;
        let program = if lamp_on || self.packed.sink.1 != 0.0 { program + PROGRAMS.len() } else { program };
        let kind = program % PROGRAMS.len();
        // How far it is lifted: the ground's layers half a step, so that a road on the ground (one)
        // is over them; a cut-out or a stain one, or more on what is lifted itself.
        let lift = if look.layer { 0.5 } else { look.lies.max(u8::from(tested || blend.is_some())) as f32 };
        let texture = look.texture.map_or(self.textures.white(), |i| self.textures.get(i));
        let give = Given {
            model: crate::model_about(model, self.origin).to_cols_array(),
            alpha_ref: match look.alpha {
                Alpha::Opaque => -1.0,
                Alpha::Test(t) => t as f32 / 255.0,
                Alpha::Blend | Alpha::Add | Alpha::Multiply => 0.004,
            },
            tex_alpha: if look.layer { 0.0 } else { 1.0 },
            uv_scale: look.uv_scale,
            fade: match falloff {
                Some([first, last, from, to]) => [first, 1.0 / (last - first), from, to - from],
                None if blend.is_some() => [0.0, 0.0, 1.0, 0.0],
                None => fade.map_or([0.0, 0.0, 0.0, lift], |(reach, share)| [reach, 1.0 / FADE_BAND, share, lift]),
            },
            lies: match blend {
                Some(onto) => {
                    let (reach, share) = fade.unwrap_or((1e6, 1.0));
                    [reach, 1.0 / FADE_BAND, if onto == Onto::Times { -share.max(1e-3) } else { share }, lift]
                }
                None => [0.0; 4],
            },
            mood: (look.unlit, Onto::of(look.alpha), look.emit, lamp),
        };
        let t_gl = std::time::Instant::now();
        let gl = &self.gl;
        let was = self.packed.set;
        let same = |f: &dyn Fn(&Set) -> bool| was.as_ref().is_some_and(f);
        unsafe {
            let u = &self.packed_programs[program].1;
            if std::mem::take(&mut self.packed.stale[program]) {
                crate::set_frame(gl, self.packed_programs[program].0, u, &self.packed.viewproj, self.origin, &self.packed.light);
                if program >= PROGRAMS.len() {
                    let (rect, amount) = self.packed.sink;
                    crate::give_sink(gl, u, rect, amount);
                }
                if let Some(given) = &mut self.packed.given[program] {
                    given.mood = FRAMES_OWN;
                }
            } else if !same(&|s| s.program == program) {
                gl.use_program(Some(self.packed_programs[program].0));
            }
            let had = self.packed.given[program];
            let differs = |f: &dyn Fn(&Given) -> bool| had.as_ref().is_none_or(f);
            if differs(&|g| g.model != give.model) {
                if program < PROGRAMS.len() {
                    let m = &give.model;
                    debug_assert!(m[0] == m[5] && m[5] == m[10] && [1, 2, 4, 6, 8, 9].iter().all(|&k| m[k] == 0.0), "turned: {m:?}");
                    gl.uniform_4_f32(u.place.as_ref(), m[12], m[13], m[14], m[0]);
                } else {
                    gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &give.model);
                }
            }
            let cuts = matches!(kind, 1 | 5);
            if kind >= 1 && differs(&|g| g.fade != give.fade) {
                gl.uniform_4_f32(u.fade.as_ref(), give.fade[0], give.fade[1], give.fade[2], give.fade[3]);
            }
            if matches!(kind, 3 | 6) && differs(&|g| g.lies != give.lies) {
                gl.uniform_4_f32(u.lies.as_ref(), give.lies[0], give.lies[1], give.lies[2], give.lies[3]);
            }
            if cuts && differs(&|g| g.alpha_ref != give.alpha_ref) {
                gl.uniform_1_f32(u.alpha_ref.as_ref(), give.alpha_ref);
            }
            if differs(&|g| g.tex_alpha != give.tex_alpha) {
                gl.uniform_1_f32(u.tex_alpha.as_ref(), give.tex_alpha);
            }
            if differs(&|g| g.uv_scale != give.uv_scale) {
                gl.uniform_1_f32(u.uv_scale.as_ref(), give.uv_scale);
            }
            // The last given, so the frame's own light where none was yet (`begin_packed`).
            if had.map_or(FRAMES_OWN, |g| g.mood) != give.mood {
                let (light, (unlit, _, _, lamp)) = (&self.packed.light, give.mood);
                let three = |at: &Option<glow::UniformLocation>, v: glam::Vec3| gl.uniform_3_f32(at.as_ref(), v.x, v.y, v.z);
                let lit = |v: glam::Vec3, without: f32| if unlit { glam::Vec3::splat(without) } else { v };
                three(&u.ambient, shines.filter(|_| unlit).unwrap_or(lit(light.ambient, 1.0)));
                three(&u.sun_col, lit(light.sun_col, 0.0));
                match self.lamps.get(lamp as usize) {
                    Some(l) => {
                        gl.uniform_4_f32(u.point.as_ref(), l.at.x, l.at.y, l.at.z, l.radius);
                        three(&u.point_col, l.colour);
                    }
                    None => {
                        let p = light.point;
                        gl.uniform_4_f32(u.point.as_ref(), p[0], p[1], p[2], p[3]);
                        three(&u.point_col, lit(light.point_col, 0.0));
                    }
                }
                let (fog, grade) = crate::blended_look(look.alpha, light.fog_col, &light.grade);
                three(&u.fog_col, crate::fog_through(&grade, fog));
                crate::set_grade(gl, &u.grade, &grade);
            }
            // The reference is only set where it is read.
            let alpha_ref = if cuts { give.alpha_ref } else { had.map_or(f32::NAN, |g| g.alpha_ref) };
            self.packed.given[program] = Some(Given { alpha_ref, ..give });

            if !same(&|s| s.blend == blend) {
                match blend {
                    Some(_) => {
                        gl.enable(glow::BLEND);
                        let (from, onto) = crate::blend_factors(look.alpha);
                        gl.blend_func(from, onto);
                        gl.depth_mask(false);
                    }
                    None => {
                        gl.disable(glow::BLEND);
                        gl.depth_mask(true);
                    }
                }
            }
            if !same(&|s| s.two_sided == look.two_sided) {
                if look.two_sided {
                    gl.disable(glow::CULL_FACE);
                } else {
                    gl.enable(glow::CULL_FACE);
                    gl.cull_face(glow::BACK);
                    gl.front_face(glow::CCW);
                }
            }
            if !same(&|s| s.texture == texture) {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            }
            if !same(&|s| s.page == page.vbo) {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(page.vbo));
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(page.ibo));
                let stride = VERTEX_BYTES as i32;
                gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::SHORT, false, stride, 0);
                gl.vertex_attrib_pointer_f32(ATTR_NRM, 2, glow::BYTE, true, stride, NORMAL_AT as i32);
                gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::SHORT, false, stride, UV_AT as i32);
                gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, stride, COLOR_AT as i32);
                if was.is_none() {
                    for a in [ATTR_POS, ATTR_NRM, ATTR_UV, ATTR_COL] {
                        gl.enable_vertex_attrib_array(a);
                    }
                }
            }
            gl.draw_elements(glow::TRIANGLES, count as i32, glow::UNSIGNED_SHORT, first as i32 * 2);
        }
        GL_US.fetch_add(t_gl.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        self.packed.set = Some(Set { program, page: page.vbo, texture, two_sided: look.two_sided, blend });
        self.stats.draws += 1;
        self.stats.triangles += (count / 3) as u64;
    }

    /// Ends a row of packed draws: the state as the other parts of the renderer expect it.
    /// Cheap when none is under way.
    pub fn leave_packed(&mut self) {
        if self.packed.set.take().is_some() {
            unsafe {
                self.gl.disable(glow::CULL_FACE);
                self.gl.disable(glow::BLEND);
                self.gl.depth_mask(true);
            }
            self.current = usize::MAX;
        }
    }

    /// The programs get the frame's camera and light, each where it is first drawn with.
    pub(crate) fn begin_packed(&mut self, viewproj: &Mat4, camera: glam::Vec3, light: &Lighting) {
        self.origin = camera;
        self.packed.forget();
        self.packed.light = *light;
        self.packed.viewproj = *viewproj;
        self.packed.stale.fill(true);
    }
}
