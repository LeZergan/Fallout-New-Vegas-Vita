//! The marks of shots and blasts on the world, all in one buffer, a draw for each texture: lit
//! like what they lie on, tested against its depth, a little nearer the eye than it.
use crate::{Lighting, Renderer};
use glam::{Mat4, Vec3};
use glow::HasContext;

const VS: &str = r#"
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
/// The light comes at half its strength in the colour, so that a lamp's can pass 1.
const FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump vec3 c = t.rgb * v_col.rgb * 2.0;
    gl_FragColor = vec4(vec3(dot(u_grade_r, c), dot(u_grade_g, c), dot(u_grade_b, c)) + u_grade_off, t.a * v_col.a);
}
"#;

/// A piece of a mark.
pub struct Quad<'a> {
    pub at: &'a [Vec3; 4],
    pub uv: &'a [[f32; 2]; 4],
    /// Its colour lit ([`light_on`]), and how much of it shows.
    pub color: [f32; 4],
    pub texture: usize,
}

/// The light on a surface at `at` facing `normal`.
pub fn light_on(light: &Lighting, lamps: &[crate::lamps::Lamp], at: Vec3, normal: Vec3) -> Vec3 {
    let l = crate::lamps::lit(light, lamps, at);
    let to = Vec3::new(l.point[0], l.point[1], l.point[2]) - at;
    let far = to.length();
    // As the world's shader has its point light.
    let point = if l.point[3] >= 1.0 { (0.5 + 0.5 * normal.dot(to / far.max(1.0))) * (1.0 - far / l.point[3]).clamp(0.0, 1.0) } else { 0.0 };
    l.ambient + l.sun_col * normal.dot(l.sun_dir).max(0.0) + l.point_col * point
}

pub struct Marks {
    program: glow::Program,
    tex: Option<glow::UniformLocation>,
    viewproj: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
    vbo: glow::Buffer,
    verts: Vec<f32>,
    batches: Vec<(usize, i32, i32)>,
}

impl Marks {
    pub fn new(r: &Renderer) -> Result<Self, String> {
        unsafe {
            let gl = &r.gl;
            let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
            let program = gl.create_program()?;
            if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", VS, FS) {
                gl.delete_program(program);
                return Err(e);
            }
            let vbo = match gl.create_buffer() {
                Ok(vbo) => vbo,
                Err(e) => {
                    gl.delete_program(program);
                    return Err(e);
                }
            };
            let at = |n: &str| gl.get_uniform_location(program, n);
            Ok(Self { program, tex: at("u_tex"), viewproj: at("u_viewproj"), grade: [at("u_grade_r"), at("u_grade_g"), at("u_grade_b"), at("u_grade_off")], vbo, verts: Vec::new(), batches: Vec::new() })
        }
    }

    /// Draws `quads` (those of one texture next to each other) after the opaque world.
    pub fn draw<'a>(&mut self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, quads: impl Iterator<Item = Quad<'a>>) {
        if crate::without::left_out(2) {
            return;
        }
        self.verts.clear();
        self.batches.clear();
        for q in quads {
            let first = (self.verts.len() / 6) as i32;
            match self.batches.last_mut().filter(|b| b.0 == q.texture) {
                Some(b) => b.2 += 6,
                None => self.batches.push((q.texture, first, 6)),
            }
            let away = q.at[0].distance(camera);
            let c = [q.color[0] * 0.5, q.color[1] * 0.5, q.color[2] * 0.5, q.color[3] * (1.0 - light.fog_share(away)).clamp(0.0, 1.0)];
            let color = f32::from_bits(u32::from_le_bytes(c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8)));
            for k in [0, 1, 2, 0, 2, 3] {
                let p = (q.at[k] - camera) * 0.997;
                self.verts.extend([p.x, p.y, p.z, q.uv[k][0], q.uv[k][1], color]);
            }
        }
        if self.verts.is_empty() {
            return;
        }
        let gl = &r.gl;
        unsafe {
            gl.use_program(Some(self.program));
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.uniform_matrix_4_f32_slice(self.viewproj.as_ref(), false, &crate::about_origin(viewproj, camera).to_cols_array());
            crate::set_grade(gl, &self.grade, &light.grade);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let data = std::slice::from_raw_parts(self.verts.as_ptr() as *const u8, self.verts.len() * 4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, data, glow::STREAM_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.enable_vertex_attrib_array(2);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 24, 12);
            gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, 24, 20);
            for &(texture, start, count) in &self.batches {
                gl.bind_texture(glow::TEXTURE_2D, Some(r.textures.get(texture)));
                gl.draw_arrays(glow::TRIANGLES, start, count);
                r.stats.draws += 1;
                r.stats.triangles += count as u64 / 3;
            }
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        r.release_program();
    }
}
