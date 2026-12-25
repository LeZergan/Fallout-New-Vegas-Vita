//! The RobCo Reflectron, the machine the race menu is shown on: its own model
//! (`actors/reflectron.bin`, `nvv-actors --creator`) in front of a camera of its own, the
//! face seen on its left screen and the menu on its right one, its four buttons lit by
//! their lamps [FORenderedMenuRaceSex::LightButton; the user's newvegas-vita port,
//! `creator_menu.rs`].
//!
//! The original draws both into one texture that the model's `Screen:0` shows. Here they
//! are drawn onto the screen where that shape shows them, and the machine over them: the
//! same picture, in the screen's own resolution and without a second render target.

use crate::{GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4Swizzles};
use nvv_mesh::{Alpha, Part};
use std::path::Path;

/// The camera in front of the machine and its field of view [the user's port's
/// `device_camera`: 35 units in front, 0.6 down; the game's 75° across 4:3].
const CAMERA: Vec3 = Vec3::new(0.0, -35.0, -0.6);
const FOV_Y: f32 = 1.044_412_7;
/// Seen this much larger than that: a hand-held screen is small, and at the original's size
/// the list's letters were 8 pixels high on it. The whole machine is still in view.
const CLOSER: f32 = 1.3;

/// A rectangle on the 960 × 544 screen: x, y, width, height.
pub type Rect = [f32; 4];

pub struct Reflectron {
    /// The two screens' shape: their pictures are there already, only its depth is drawn, so
    /// that what is behind it stays hidden.
    screen: GpuPart,
    /// The machine without its screens, buttons' labels and lamps.
    body: Vec<GpuPart>,
    /// The glare over the screens and what else is blended.
    glass: Vec<GpuPart>,
    lamps: [Option<GpuPart>; 4],
    pub face: Rect,
    pub menu: Rect,
    pub buttons: [Rect; 4],
    /// The menu's background picture.
    pub background: Option<usize>,
}

fn view_proj() -> Mat4 {
    Mat4::perspective_rh_gl(2.0 * ((FOV_Y * 0.5).tan() / CLOSER).atan(), 960.0 / 544.0, 1.0, 1000.0) * Mat4::look_at_rh(CAMERA, CAMERA + Vec3::Y, Vec3::Z)
}

/// The rectangle points of the model cover on the screen.
fn covered(points: impl Iterator<Item = [f32; 3]>) -> Rect {
    let vp = view_proj();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in points {
        let c = vp * Vec3::from(p).extend(1.0);
        let n = c.xy() / c.w;
        let (x, y) = ((n.x + 1.0) * 480.0, (1.0 - n.y) * 272.0);
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    [x0, y0, x1 - x0, y1 - y0]
}

struct Read<'a>(&'a [u8], usize);

impl Read<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let s = self.0.get(self.1..self.1 + n).ok_or("reflectron.bin ends early")?;
        self.1 += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<usize, String> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
    fn name(&mut self) -> Result<String, String> {
        let n = self.take(1)?[0] as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

/// The file's parts: name, cooked texture, shape.
fn parse(bytes: &[u8]) -> Result<Vec<(String, String, Part)>, String> {
    let mut r = Read(bytes, 0);
    if r.take(4)? != b"NVRF" {
        return Err("not a reflectron.bin".into());
    }
    let n = r.u32()?;
    let mut out = Vec::new();
    for _ in 0..n.min(64) {
        let name = r.name()?;
        let a = r.take(2)?;
        let alpha = match (a[0], a[1]) {
            (1, t) => Alpha::Test(t),
            (2, _) => Alpha::Blend,
            (3, _) => Alpha::Add,
            _ => Alpha::Opaque,
        };
        let texture = r.name()?;
        let count = r.u32()?;
        if count > 16384 {
            return Err("reflectron.bin: too many vertices".into());
        }
        let mut p = Part { positions: Vec::with_capacity(count), normals: Vec::new(), uvs: Vec::with_capacity(count), colors: Vec::with_capacity(count), indices: Vec::new(), texture: None, alpha: Some(alpha), two_sided: true, unlit: true, external_emittance: false, falloff: None, glow: None, segments: None };
        for _ in 0..count {
            let v = r.take(24)?;
            let f = |k: usize| f32::from_le_bytes([v[k * 4], v[k * 4 + 1], v[k * 4 + 2], v[k * 4 + 3]]);
            p.positions.push([f(0), f(1), f(2)]);
            p.uvs.push([f(3), f(4)]);
            p.colors.push([v[20], v[21], v[22], v[23]]);
        }
        let n = r.u32()?;
        if n > 65536 {
            return Err("reflectron.bin: too many indices".into());
        }
        p.indices = r.take(n * 2)?.chunks_exact(2).map(|c| u32::from(u16::from_le_bytes([c[0], c[1]]))).filter(|&i| (i as usize) < count).collect();
        out.push((name, texture, p));
    }
    Ok(out)
}

/// The machine's files read into memory ([`Reflectron::read_files`], on any thread), to be
/// given to the GPU by [`Reflectron::from_files`].
pub struct ReflectronFiles {
    parts: Vec<(String, String, Part)>,
    textures: Vec<(String, Option<Vec<u8>>)>,
}

impl ReflectronFiles {
    /// The bytes held (for the log).
    pub fn bytes(&self) -> usize {
        self.textures.iter().map(|t| t.1.as_ref().map_or(0, Vec::len)).sum::<usize>() + self.parts.iter().map(|p| p.2.positions.len() * 24 + p.2.indices.len() * 4).sum::<usize>()
    }
}

impl Reflectron {
    /// Reads `actors/reflectron.bin` and its textures under the cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &Path) -> Result<Reflectron, String> {
        Self::from_files(r, Self::read_files(dir)?)
    }

    /// The card's part of [`Reflectron::load`]: reading took the Vita's main thread 470 ms
    /// as the face menu opened (2026-12-16), so the game reads them ahead on a worker.
    pub fn read_files(dir: &Path) -> Result<ReflectronFiles, String> {
        let bytes = nvv_cooked::files::read(dir.join("actors").join("reflectron.bin")).map_err(|e| format!("actors/reflectron.bin (nvv-actors --creator): {e}"))?;
        let parts = parse(&bytes)?;
        let mut textures: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        for (_, texture, _) in &parts {
            if !texture.is_empty() && !textures.iter().any(|t| t.0 == *texture) {
                textures.push((texture.clone(), nvv_cooked::read_texture(dir, texture)));
            }
        }
        Ok(ReflectronFiles { parts, textures })
    }

    /// The GPU's part of [`Reflectron::load`].
    pub fn from_files(r: &mut Renderer, files: ReflectronFiles) -> Result<Reflectron, String> {
        let ReflectronFiles { parts, textures } = files;
        let find = |n: &str| parts.iter().find(|p| p.0.eq_ignore_ascii_case(n)).map(|p| &p.2);
        let screen = find("Screen:0").ok_or("reflectron: no screen")?;
        // The glare lies over the right screen only: its left edge parts the two.
        let edge = find("Object03:1").map_or(0.0, |g| g.positions.iter().map(|p| p[0]).fold(f32::MAX, f32::min)) - 0.01;
        let face = covered(screen.positions.iter().copied().filter(|p| p[0] < edge));
        let menu = covered(screen.positions.iter().copied().filter(|p| p[0] >= edge));
        let mut buttons = [[0.0; 4]; 4];
        for (b, n) in buttons.iter_mut().zip(["SexBtn:0", "RaceBtn:0", "FaceBtn:0", "BodyBtn:0"]) {
            *b = covered(find(n).ok_or("reflectron: no button")?.positions.iter().copied());
        }
        let shape = r.upload_part(screen, None)?;
        let mut out = Reflectron { screen: shape, body: Vec::new(), glass: Vec::new(), lamps: Default::default(), face, menu, buttons, background: None };
        for (name, texture, part) in &parts {
            let texture = if texture.is_empty() {
                None
            } else {
                textures.iter().find(|t| t.0 == *texture).and_then(|t| t.1.as_ref()).and_then(|b| {
                    let gl = &r.gl;
                    r.textures.load_dds(gl, texture, b, 0)
                })
            };
            if name == "background" {
                out.background = texture;
                continue;
            }
            if name == "Screen:0" || name.contains("Btn") {
                continue;
            }
            let lamp = ["SexGlow:0", "RaceGlow:0", "FaceGlow:0", "BodyGlow:0"].iter().position(|g| g == name);
            let gpu = r.upload_part(part, texture)?;
            match (lamp, part.alpha) {
                (Some(k), _) => out.lamps[k] = Some(gpu),
                (None, Some(Alpha::Blend | Alpha::Add | Alpha::Multiply)) => out.glass.push(gpu),
                _ => out.body.push(gpu),
            }
        }
        Ok(out)
    }

    /// Draws the machine over the two screens' pictures, the lamp of `section` lit.
    pub fn draw(&self, r: &mut Renderer, section: usize) {
        // The textures and vertex colours as they are: the light is in them.
        let light = Lighting { sun_col: Vec3::ZERO, ambient: Vec3::ONE, fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        r.begin_over(&view_proj(), CAMERA, &light);
        unsafe {
            use glow::HasContext;
            r.gl.color_mask(false, false, false, false);
            r.draw(&self.screen, &Mat4::IDENTITY, false);
            r.gl.color_mask(true, true, true, true);
        }
        for p in self.body.iter().chain(&self.glass).chain(self.lamps.get(section).into_iter().flatten()) {
            r.draw(p, &Mat4::IDENTITY, false);
        }
        r.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_puts_the_machine_the_right_way_up() {
        // A quad right of the middle and above it.
        let r = covered([[4.0, 0.0, 2.0], [8.0, 0.0, 6.0]].into_iter());
        assert!(r[0] > 480.0 && r[1] + r[3] < 272.0, "{r:?}");
    }

    #[test]
    fn a_short_file_is_refused() {
        assert!(parse(b"NVRF\x01\0\0\0\x05ab").is_err());
        assert!(parse(b"NVRF\0\0\0\0").unwrap().is_empty());
    }
}
