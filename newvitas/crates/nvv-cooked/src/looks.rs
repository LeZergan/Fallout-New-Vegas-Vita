//! `actors/looks.txt`: what sequences change of a shape's look rather than its place: colour
//! and brightness, see-through, where its picture lies (neon that comes on at night, chasing
//! bulbs, the faces on Mr House's screen). A shape a sequence drives is a batch of its own in
//! its cooked model, listed here with its look at rest; each clip holds its tracks by shape.
//! What makes the values: `nvv-actors/src/looks.rs`. Lines (a later one replaces an earlier):
//! - `M <model> <batch>:<shape>:<r>,<g>,<b>,<a> ...`
//! - `C <clip> <length>`, then its `T <shape> <what> <time> <values> <time> <values> ...`
//!   (what: `C` colour, 3 values; `A` alpha, 1; `U` the picture's shift, 2; `S` its scale, 2).

use std::collections::HashMap;
use std::path::Path;

pub const FILE: &str = "looks.txt";
/// A bigger file is not read.
const MAX_BYTES: u64 = 8 << 20;

type Keys<const N: usize> = Vec<(f32, [f32; N])>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub colour: Keys<3>,
    pub alpha: Keys<1>,
    pub shift: Keys<2>,
    pub scale: Keys<2>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
    pub length: f32,
    pub tracks: Vec<(String, Track)>,
}

/// A batch's look: what its colour and alpha are multiplied by, its picture's shift and scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub colour: [f32; 3],
    pub alpha: f32,
    pub shift: [f32; 2],
    pub scale: [f32; 2],
}

impl State {
    pub fn rest([r, g, b, a]: [f32; 4]) -> State {
        State { colour: [r, g, b], alpha: a, shift: [0.0; 2], scale: [1.0; 2] }
    }
}

/// A driven batch of a model: its number in the file, its shape, its look at rest.
pub type Batch = (usize, String, [f32; 4]);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looks {
    pub models: HashMap<String, Vec<Batch>>,
    pub clips: HashMap<String, Clip>,
}

/// A shape's name as the file has it.
pub fn shape_key(name: &str) -> String {
    name.chars().map(|c| if c.is_whitespace() || matches!(c, ':' | ',') { '_' } else { c.to_ascii_lowercase() }).collect()
}

/// Leaves out the keys that lie on the line between their neighbours (within `within`).
pub fn thinned<const N: usize>(keys: Keys<N>, within: f32) -> Keys<N> {
    let mut out: Keys<N> = Vec::new();
    let mut from = 0;
    let mut k = 0;
    while k < keys.len() {
        if k == 0 {
            out.push(keys[0]);
            k = 1;
            continue;
        }
        // As far as one line from the last kept key covers all between.
        let mut far = k;
        while far + 1 < keys.len() {
            let (a, b) = (keys[from], keys[far + 1]);
            let fits = (from + 1..=far).all(|m| {
                let s = (keys[m].0 - a.0) / (b.0 - a.0).max(1e-6);
                (0..N).all(|c| (a.1[c] + (b.1[c] - a.1[c]) * s - keys[m].1[c]).abs() <= within)
            });
            if !fits {
                break;
            }
            far += 1;
        }
        out.push(keys[far]);
        from = far;
        k = far + 1;
    }
    if out.iter().all(|x| x.1.iter().zip(out[0].1).all(|(a, b)| (a - b).abs() <= within)) {
        out.truncate(1);
    }
    out
}

fn at<const N: usize>(keys: &Keys<N>, t: f32) -> Option<[f32; N]> {
    let (first, last) = (keys.first()?, keys.last()?);
    if t <= first.0 {
        return Some(first.1);
    }
    if t >= last.0 {
        return Some(last.1);
    }
    let k = keys.partition_point(|x| x.0 <= t).max(1);
    let (a, b) = (&keys[k - 1], &keys[k.min(keys.len() - 1)]);
    let s = ((t - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
    Some(std::array::from_fn(|c| a.1[c] + (b.1[c] - a.1[c]) * s))
}

impl Clip {
    /// The look of `shape` `t` seconds into the clip (held at its end, else round again);
    /// what it does not drive stays as `state` has it. `None`: it does not drive the shape.
    pub fn state(&self, shape: &str, t: f32, hold: bool, state: State) -> Option<State> {
        let track = &self.tracks.iter().find(|x| x.0 == shape)?.1;
        let t = if hold || self.length <= 0.0 { t.clamp(0.0, self.length.max(0.0)) } else { t.rem_euclid(self.length) };
        Some(State {
            colour: at(&track.colour, t).unwrap_or(state.colour),
            alpha: at(&track.alpha, t).map_or(state.alpha, |v| v[0]),
            shift: at(&track.shift, t).unwrap_or(state.shift),
            scale: at(&track.scale, t).unwrap_or(state.scale),
        })
    }
}

fn number(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn keys_line<const N: usize>(out: &mut String, shape: &str, what: char, keys: &Keys<N>) {
    if keys.is_empty() {
        return;
    }
    out.push_str(&format!("T {shape} {what}"));
    for (t, v) in keys {
        out.push(' ');
        out.push_str(&number(*t));
        for x in v {
            out.push(' ');
            out.push_str(&number(*x));
        }
    }
    out.push('\n');
}

fn keys_of<const N: usize>(words: &[&str]) -> Option<Keys<N>> {
    let v: Vec<f32> = words.iter().map(|w| w.parse().ok().filter(|x: &f32| x.is_finite())).collect::<Option<_>>()?;
    (!v.is_empty() && v.len() % (N + 1) == 0).then(|| v.chunks_exact(N + 1).map(|c| (c[0], std::array::from_fn(|k| c[k + 1]))).collect())
}

impl Looks {
    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.clips.is_empty()
    }

    pub fn write(&self) -> String {
        let mut out = String::new();
        let mut models: Vec<_> = self.models.iter().collect();
        models.sort_by_key(|m| m.0);
        for (name, batches) in models {
            out.push_str(&format!("M {name}"));
            for (b, shape, v) in batches {
                out.push_str(&format!(" {b}:{shape}:{}", v.map(number).join(",")));
            }
            out.push('\n');
        }
        let mut clips: Vec<_> = self.clips.iter().collect();
        clips.sort_by_key(|c| c.0);
        for (name, c) in clips {
            out.push_str(&format!("C {name} {}\n", number(c.length)));
            for (shape, t) in &c.tracks {
                keys_line(&mut out, shape, 'C', &t.colour);
                keys_line(&mut out, shape, 'A', &t.alpha);
                keys_line(&mut out, shape, 'U', &t.shift);
                keys_line(&mut out, shape, 'S', &t.scale);
            }
        }
        out
    }

    /// Reads the lines; one that makes no sense is left out.
    pub fn parse(text: &str) -> Looks {
        let mut out = Looks::default();
        let mut clip: Option<String> = None;
        for line in text.lines() {
            let w: Vec<&str> = line.split_ascii_whitespace().collect();
            match w[..] {
                ["M", name, ref rest @ ..] => {
                    let batches = rest
                        .iter()
                        .filter_map(|x| {
                            let mut p = x.split(':');
                            let (b, shape, v) = (p.next()?.parse().ok()?, p.next()?.to_string(), p.next()?);
                            let v: Vec<f32> = v.split(',').filter_map(|v| v.parse().ok()).collect();
                            Some((b, shape, v.try_into().ok()?))
                        })
                        .collect();
                    out.models.insert(name.to_string(), batches);
                }
                ["C", name, length] => {
                    clip = Some(name.to_string());
                    out.clips.insert(name.to_string(), Clip { length: length.parse().unwrap_or(0.0), tracks: Vec::new() });
                }
                ["T", shape, what, ref rest @ ..] => {
                    let Some(c) = clip.as_ref().and_then(|c| out.clips.get_mut(c)) else { continue };
                    if c.tracks.last().is_none_or(|t| t.0 != shape) {
                        c.tracks.push((shape.to_string(), Track::default()));
                    }
                    let t = &mut c.tracks.last_mut().expect("a track").1;
                    match what {
                        "C" => t.colour = keys_of(rest).unwrap_or_default(),
                        "A" => t.alpha = keys_of(rest).unwrap_or_default(),
                        "U" => t.shift = keys_of(rest).unwrap_or_default(),
                        "S" => t.scale = keys_of(rest).unwrap_or_default(),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The prepared folder's file; empty without one.
    pub fn load(dir: &Path) -> Looks {
        let path = dir.join(crate::actors::ACTOR_DIR).join(FILE);
        if crate::files::metadata(&path).map_or(true, |m| m.len() > MAX_BYTES) {
            return Looks::default();
        }
        crate::files::read_to_string(&path).map(|t| Looks::parse(&t)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_and_read_back() {
        let mut l = Looks::default();
        l.models.insert("a.nvm".into(), vec![(2, shape_key("Neon Sign:1"), [1.0, 0.5, 0.0, 1.0])]);
        let track = Track { colour: vec![(0.0, [0.0; 3]), (1.0, [1.0, 0.5, 0.25])], alpha: vec![(0.0, [1.0])], shift: vec![(0.0, [0.0, 0.0]), (2.0, [3.0, 0.0])], ..Default::default() };
        l.clips.insert("b.nvk".into(), Clip { length: 2.0, tracks: vec![("neon_sign_1".into(), track)] });
        assert_eq!(Looks::parse(&l.write()), l);
        // A clip that comes again replaces the first one whole.
        let again = format!("{}C b.nvk 1\n", l.write());
        assert!(Looks::parse(&again).clips["b.nvk"].tracks.is_empty());
        assert!(Looks::parse("T x C 0 1\nC\nM\nnonsense").is_empty());
    }

    #[test]
    fn a_look_at_a_time() {
        let track = Track { colour: vec![(0.0, [0.0; 3]), (1.0, [1.0, 0.5, 0.0])], ..Default::default() };
        let c = Clip { length: 2.0, tracks: vec![("n".into(), track)] };
        let rest = State::rest([0.2, 0.2, 0.2, 0.7]);
        let s = c.state("n", 0.5, true, rest).unwrap();
        assert_eq!((s.colour, s.alpha, s.scale), ([0.5, 0.25, 0.0], 0.7, [1.0, 1.0]));
        assert_eq!(c.state("n", 9.0, true, rest).unwrap().colour, [1.0, 0.5, 0.0]);
        assert_eq!(c.state("n", 2.5, false, rest).unwrap().colour, [0.5, 0.25, 0.0]);
        assert!(c.state("other", 0.0, true, rest).is_none());
    }

    #[test]
    fn keys_on_a_line_go() {
        let keys: Keys<1> = (0..=10).map(|k| (k as f32, [if k < 5 { 0.0 } else { (k - 5) as f32 }])).collect();
        assert_eq!(thinned(keys, 0.01), vec![(0.0, [0.0]), (5.0, [0.0]), (10.0, [5.0])]);
        assert_eq!(thinned(vec![(0.0, [1.0]), (1.0, [1.0]), (2.0, [1.0])], 0.01), vec![(0.0, [1.0])]);
        // On and off.
        let blink: Keys<1> = vec![(0.0, [1.0]), (0.1, [1.0]), (0.2, [0.0]), (0.3, [0.0])];
        assert_eq!(thinned(blink.clone(), 0.01), blink);
    }
}
