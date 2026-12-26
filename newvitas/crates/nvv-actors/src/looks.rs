//! What sequences change of a shape's look, for `actors/looks.txt` (`nvv_cooked::looks`): the
//! controllers of its material (`NiMaterialColorController` SELF_ILLUM,
//! `BSMaterialEmittanceMultController`, `NiAlphaController`) and of its picture's place
//! (`NiTextureTransformController`), sampled and put together with what its file has.
//!
//! An unlit shape is its picture times its emissive colour times the multiplier, an exactly
//! black one the picture as it is, its alpha min(material alpha, 1)
//! (BSShaderNoLighting::SetupGeometryConstants_MaterialColor @fnv 0x00bc6fe0, bsshader/
//! bsshadernolighting.cpp). The multipliers run to 50 there, for the bloom; here the brightest
//! moment of a clip is full colour and the others stand to it as they would on a screen.
//! A lit shape keeps its surface; the light it gives off (its glow map) takes the colour.

use fnv_nif::anim::Sequence;
use nvv_cooked::looks::{shape_key, thinned, Clip, Track};
use nvv_mesh::actor::ActorShape;
use std::collections::HashMap;
use std::sync::Arc;

const FPS: f32 = 30.0;
/// A longer sequence is sampled more thinly.
const MAX_FRAMES: usize = 1800;
/// Smaller changes than this are not seen.
const SEEN: f32 = 0.03;

/// A shape's driven values, one a sample; `None`: not driven.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Raw {
    emissive: Option<Vec<[f32; 3]>>,
    mult: Option<Vec<f32>>,
    alpha: Option<Vec<f32>>,
    shift: [Option<Vec<f32>>; 2],
    scale: [Option<Vec<f32>>; 2],
}

/// A sequence's driven shapes by name, `times` its samples' times.
#[derive(Clone, Debug, Default)]
pub struct Raws {
    pub length: f32,
    times: Vec<f32>,
    shapes: HashMap<String, Raw>,
    /// Nodes it shows (1) and hides (0), one a sample.
    nodes: HashMap<String, Vec<f32>>,
}

/// How the clips a creature dies with end (`mtdeath.kf`, `death.kf`).
pub const DEATH: &str = "death.kf";

impl Raws {
    /// Notes the nodes `s` shows and hides (`NiVisController`): a dead Mister Gutsy's jets.
    fn hide(&mut self, s: &Sequence) {
        for t in &s.tracks {
            let (Some(name), Some(b)) = (&t.node_name, &t.bools) else { continue };
            if let Some(v) = self.times.iter().map(|&x| b.at(s.start_time + x).map(|on| if on { 1.0 } else { 0.0 })).collect::<Option<Vec<f32>>>().filter(|v| v.contains(&0.0)) {
                self.nodes.insert(name.clone(), v);
            }
        }
    }
}

pub fn raws(s: &Sequence) -> Raws {
    let length = Some(s.stop_time - s.start_time).filter(|l| l.is_finite()).unwrap_or(0.0).max(0.0);
    let n = ((length * FPS).round() as usize).clamp(1, MAX_FRAMES);
    let times: Vec<f32> = (0..=n).map(|k| length * k as f32 / n as f32).collect();
    let mut shapes: HashMap<String, Raw> = HashMap::new();
    for t in &s.tracks {
        let (Some(name), Some(v)) = (&t.node_name, &t.values) else { continue };
        let Some(all) = times.iter().map(|&x| v.at(s.start_time + x).filter(|v| v.iter().all(|x| x.is_finite()))).collect::<Option<Vec<[f32; 3]>>>() else { continue };
        let one = || all.iter().map(|v| v[0]).collect::<Vec<f32>>();
        let id = t.controller_id.as_deref().unwrap_or("");
        // The first picture's transform: `<shader map>-<slot>-<member>`.
        let member = id.strip_prefix("0-0-").unwrap_or("");
        let mut raw = Raw::default();
        match (t.controller_type.as_deref(), id, member) {
            (Some("NiMaterialColorController"), "SELF_ILLUM", _) => raw.emissive = Some(all),
            (Some("BSMaterialEmittanceMultController"), ..) => raw.mult = Some(one()),
            (Some("NiAlphaController"), ..) => raw.alpha = Some(one()),
            (Some("NiTextureTransformController"), _, "TT_TRANSLATE_U") => raw.shift[0] = Some(one()),
            (Some("NiTextureTransformController"), _, "TT_TRANSLATE_V") => raw.shift[1] = Some(one()),
            (Some("NiTextureTransformController"), _, "TT_SCALE_U") => raw.scale[0] = Some(one()),
            (Some("NiTextureTransformController"), _, "TT_SCALE_V") => raw.scale[1] = Some(one()),
            _ => continue,
        }
        let to = shapes.entry(name.clone()).or_default();
        to.emissive = raw.emissive.or(to.emissive.take());
        to.mult = raw.mult.or(to.mult.take());
        to.alpha = raw.alpha.or(to.alpha.take());
        for k in 0..2 {
            to.shift[k] = raw.shift[k].take().or(to.shift[k].take());
            to.scale[k] = raw.scale[k].take().or(to.scale[k].take());
        }
    }
    Raws { length, times, shapes, nodes: HashMap::new() }
}

/// An unlit shape's colour from its emissive colours times their multipliers.
fn unlit(colours: &[[f32; 3]]) -> Vec<[f32; 3]> {
    // Exactly black, as the original asks: a Securitron's screen that goes out as it dies ends
    // a hair above black, and is dark.
    let as_seen: Vec<[f32; 3]> = colours.iter().map(|c| if c.iter().all(|v| v.abs() < 1e-6) { [1.0; 3] } else { c.map(|v| v.max(0.0)) }).collect();
    let most = |c: &[f32; 3]| c.iter().copied().fold(0.0, f32::max);
    let brightest = as_seen.iter().map(most).fold(1.0, f32::max);
    as_seen
        .iter()
        .map(|c| {
            let m = most(c);
            if m <= 0.0 {
                return [0.0; 3];
            }
            let shown = if brightest > 1.0 { (m / brightest).powf(1.0 / 2.2) } else { m };
            c.map(|v| v / m * shown)
        })
        .collect()
}

/// A shape's track in one sequence, the surface's and its light's.
fn tracks(s: &ActorShape, raw: &Raw, times: &[f32], alpha: bool) -> (Track, Track) {
    let m = s.material.unwrap_or(nvv_mesh::Material { mult: 1.0, alpha: 1.0, ..Default::default() });
    let lights: Option<Vec<[f32; 3]>> = (raw.emissive.is_some() || raw.mult.is_some())
        .then(|| (0..times.len()).map(|k| raw.emissive.as_ref().map_or(m.emissive, |e| e[k]).map(|v| v * raw.mult.as_ref().map_or(m.mult, |x| x[k]))).collect());
    let timed3 = |v: Vec<[f32; 3]>| thinned(times.iter().copied().zip(v).collect(), 0.01);
    let pair = |p: &[Option<Vec<f32>>; 2], rest: f32| -> Vec<(f32, [f32; 2])> {
        if p.iter().all(Option::is_none) {
            return Vec::new();
        }
        thinned(times.iter().enumerate().map(|(k, &t)| (t, [0, 1].map(|c| p[c].as_ref().map_or(rest, |v| v[k])))).collect(), 0.004)
    };
    let surface = Track {
        colour: lights.clone().filter(|_| s.unlit).map(|l| timed3(unlit(&l))).unwrap_or_default(),
        alpha: raw.alpha.as_ref().filter(|_| alpha).map(|a| thinned(times.iter().zip(a).map(|(&t, v)| (t, [v.clamp(0.0, 1.0)])).collect(), 0.01)).unwrap_or_default(),
        shift: pair(&raw.shift, 0.0),
        scale: pair(&raw.scale, 1.0),
    };
    let light = Track { colour: lights.filter(|_| !s.unlit).map(|l| timed3(l.iter().map(|c| c.map(|v| v.clamp(0.0, 1.99))).collect())).unwrap_or_default(), ..surface.clone() };
    (surface, light)
}

fn rest(s: &ActorShape) -> ([f32; 4], [f32; 4]) {
    let m = s.material.unwrap_or(nvv_mesh::Material { mult: 1.0, alpha: 1.0, ..Default::default() });
    let c = m.emissive.map(|v| v * m.mult);
    let a = m.alpha.clamp(0.0, 1.0);
    let [r, g, b] = if s.unlit { unlit(&[c])[0] } else { [1.0; 3] };
    let l = c.map(|v| v.clamp(0.0, 1.99));
    ([r, g, b, a], [l[0], l[1], l[2], a])
}

/// Whether a track shows anything but the look at rest.
fn seen(t: &Track, rest: [f32; 4]) -> bool {
    let off = |a: f32, b: f32| (a - b).abs() > SEEN;
    t.colour.iter().any(|(_, c)| (0..3).any(|k| off(c[k], rest[k]))) || t.alpha.iter().any(|(_, a)| off(a[0], rest[3])) || t.shift.iter().any(|(_, v)| v.iter().any(|&x| off(x, 0.0))) || t.scale.iter().any(|(_, v)| v.iter().any(|&x| off(x, 1.0)))
}

/// Marks the shapes whose look `seqs` (a clip's name, its values) drive, and gives those
/// clips' tracks. Shapes that always look alike share one mark, so one batch. `every_alpha`:
/// a shape that is not blended fades too (a moving object's is hidden with its node,
/// `objects::fades`).
pub fn assign(shapes: &mut [ActorShape], seqs: &[(String, Raws)], every_alpha: bool) -> HashMap<String, Clip> {
    let mut out: HashMap<String, Clip> = HashMap::new();
    // What a shape is driven by: under its own name, its material also under another's that has it.
    let by_material: HashMap<(String, i32), Vec<String>> = shapes.iter().filter_map(|s| Some(((s.source.clone(), s.material?.block), s.name.clone()))).fold(HashMap::new(), |mut m, (k, n)| {
        m.entry(k).or_insert_with(Vec::new).push(n);
        m
    });
    let mut marks: HashMap<String, String> = HashMap::new();
    let mut taken: HashMap<String, usize> = HashMap::new();
    for s in shapes.iter_mut().filter(|s| !s.cap) {
        let raw_of = |r: &Raws| -> Option<Raw> {
            let mut raw = r.shapes.get(&s.name).cloned();
            for n in s.material.and_then(|m| by_material.get(&(s.source.clone(), m.block))).into_iter().flatten().filter(|n| **n != s.name) {
                let Some(other) = r.shapes.get(n) else { continue };
                let to = raw.get_or_insert_with(Raw::default);
                to.emissive = to.emissive.take().or_else(|| other.emissive.clone());
                to.mult = to.mult.take().or_else(|| other.mult.clone());
                to.alpha = to.alpha.take().or_else(|| other.alpha.clone());
            }
            // A shape goes with its node (`##JetFlames:0` is `##JetFlames`' shape).
            if let Some(v) = s.name.rsplit_once(':').and_then(|(node, _)| r.nodes.get(node)) {
                raw.get_or_insert_with(Raw::default).alpha = Some(v.clone());
            }
            raw
        };
        let alpha = every_alpha || s.alpha.is_some_and(|a| a.blended());
        let both: Vec<(usize, (Track, Track))> = seqs.iter().enumerate().filter_map(|(k, (_, r))| Some((k, tracks(s, &raw_of(r)?, &r.times, alpha)))).collect();
        let (at_rest, light_at_rest) = rest(s);
        let mut mark = |light: bool, rest: [f32; 4]| -> Option<(String, [f32; 4])> {
            let of = |b: &(Track, Track)| if light { b.1.clone() } else { b.0.clone() };
            if !both.iter().any(|(_, b)| seen(&of(b), rest)) {
                return None;
            }
            let all: Vec<(usize, Track)> = both.iter().map(|(k, b)| (*k, of(b))).filter(|(_, t)| *t != Track::default()).collect();
            let name = marks
                .entry(format!("{light}{rest:?}{all:?}"))
                .or_insert_with(|| {
                    let name = format!("{}{}", shape_key(&s.name), if light { "+glow" } else { "" });
                    let n = taken.entry(name.clone()).or_default();
                    *n += 1;
                    let name = if *n > 1 { format!("{name}+{n}") } else { name };
                    for (k, t) in all {
                        let clip = out.entry(seqs[k].0.clone()).or_insert_with(|| Clip { length: seqs[k].1.length, tracks: Vec::new() });
                        clip.tracks.push((name.clone(), t));
                    }
                    name
                })
                .clone();
            Some((name, rest))
        };
        s.look = mark(false, at_rest);
        s.look_glow = if s.unlit || s.whole_glow.is_none() { None } else { mark(true, light_at_rest) };
        // A light that is only on while a sequence lights it is no light at rest.
        if s.look_glow.is_some() {
            s.glow = None;
        }
    }
    out
}

/// What the clips of a creature's folder drive: each one's cooked name with its values.
static FOLDERS: std::sync::Mutex<Option<HashMap<String, Arc<Vec<(String, Raws)>>>>> = std::sync::Mutex::new(None);

/// The clips of a creature's folder that drive a look (read once).
pub fn of_folder(out: &mut crate::Out, folder: &str) -> Arc<Vec<(String, Raws)>> {
    let mut kept = FOLDERS.lock().unwrap_or_else(|p| p.into_inner());
    let kept = kept.get_or_insert_with(HashMap::new);
    if let Some(v) = kept.get(folder) {
        return v.clone();
    }
    let mut all = Vec::new();
    for p in out.vfs.list(&format!("{folder}\\")).into_iter().filter(|p| p.ends_with(".kf")) {
        let Some(bytes) = out.vfs.read(&p) else { continue };
        let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)) else { continue };
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
        let seqs = fnv_nif::anim::sequences(&file, &dec);
        let Some(mut r) = seqs.first().map(raws) else { continue };
        if p.ends_with(DEATH) {
            r.hide(&seqs[0]);
        }
        if r.shapes.is_empty() && r.nodes.is_empty() {
            continue;
        }
        all.push((format!("{}.nvk", crate::short_hash(&p)), r));
    }
    let all = Arc::new(all);
    kept.insert(folder.to_string(), all.clone());
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_mesh::{Alpha, Material};

    fn neon(name: &str, block: i32) -> ActorShape {
        ActorShape { name: name.into(), unlit: true, alpha: Some(Alpha::Blend), material: Some(Material { block, emissive: [1.0, 0.5, 0.0], mult: 4.0, alpha: 1.0 }), ..Default::default() }
    }

    fn seq(name: &str, shape: &str, raw: Raw) -> (String, Raws) {
        (name.into(), Raws { length: 1.0, times: vec![0.0, 1.0], shapes: HashMap::from([(shape.to_string(), raw)]), nodes: HashMap::new() })
    }

    #[test]
    fn bright_and_black_as_the_original_has_them() {
        // Black is the picture as it is; against a multiplier of 14 it is the dim moment.
        let v = unlit(&[[14.0, 14.0, 0.0], [0.0; 3]]);
        assert_eq!(v[0], [1.0, 1.0, 0.0]);
        assert!(v[1][0] > 0.2 && v[1][0] < 0.4);
        assert_eq!(unlit(&[[0.0; 3]]), vec![[1.0; 3]]);
        assert_eq!(unlit(&[[-0.2, 0.0, 0.0]]), vec![[0.0; 3]]);
    }

    #[test]
    fn a_hidden_node_takes_its_shape_with_it_and_almost_black_is_dark() {
        let mut s = [neon("##Jet:0", 1), neon("Body:0", 2)];
        let dies = Raws { length: 1.0, times: vec![0.0, 1.0], shapes: HashMap::new(), nodes: HashMap::from([("##Jet".to_string(), vec![0.0, 0.0])]) };
        let clips = assign(&mut s, &[("dies.nvk".into(), dies)], true);
        assert_eq!(clips["dies.nvk"].tracks[0].1.alpha, vec![(0.0, [0.0])]);
        assert!(s[0].look.is_some() && s[1].look.is_none());
        let v = unlit(&[[25.0; 3], [0.003; 3]]);
        assert!(v[0][0] > 0.99 && v[1][0] < 0.05, "{v:?}");
    }

    #[test]
    fn shapes_that_look_alike_share_a_mark() {
        let mut s = [neon("A:0", 1), neon("B:0", 1), neon("C:0", 2)];
        let off = Raw { alpha: Some(vec![0.0, 0.0]), ..Default::default() };
        let clips = assign(&mut s, &[seq("off.nvk", "A:0", off)], false);
        // B has A's material; C is not driven.
        assert_eq!(s[0].look, Some(("a_0".into(), [1.0, 0.5, 0.0, 1.0])));
        assert_eq!(s[1].look, s[0].look);
        assert_eq!(s[2].look, None);
        assert_eq!(clips["off.nvk"].tracks.len(), 1);
    }

    #[test]
    fn a_sequence_that_shows_the_look_at_rest_marks_nothing_alone() {
        let mut s = [neon("A:0", 1)];
        let on = Raw { alpha: Some(vec![1.0, 1.0]), ..Default::default() };
        assert!(assign(&mut s, &[seq("on.nvk", "A:0", on.clone())], false).is_empty());
        // Beside one that hides it, it is what brings it back.
        let off = Raw { alpha: Some(vec![0.0, 0.0]), ..Default::default() };
        let clips = assign(&mut s, &[seq("on.nvk", "A:0", on), seq("off.nvk", "A:0", off)], false);
        assert_eq!(clips.len(), 2);
    }
}
