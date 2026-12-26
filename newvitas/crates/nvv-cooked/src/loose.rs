//! Loose objects: the placed references the player can take (items lying in the world) or
//! hold (a reference whose collision is one dynamic body: clutter, the brahmin skull in Doc
//! Mitchell's house). The cell cook (`nvv-cook`) leaves them out of its baked batches and
//! the actor cook (`nvv-actors --loose`) writes them to `actors/loose.txt` with their own
//! models, so they can be taken, moved and thrown.
//!
//! What can be held follows NVForever (docs/spec-notes/grab.md §3): a reference whose
//! collision became one dynamic body, not on the non-collidable layer; not a reference with
//! several dynamic bodies, nor static or keyframed collision. Items are the base types the
//! player picks up with Activate [NVForever `fnv_sim` activation: `Outcome::PickedUp`].
//!
//! `actors/loose.txt`, a line a reference:
//! `<REF> <BASE> <W|I><space> <x> <y> <z> <rx> <ry> <rz> <scale> <model|-> <mass> <cx> <cy>
//! <cz> <hx> <hy> <hz> <flags> <name>`: the placement, the cooked model (`actors/models`),
//! the dynamic body's mass (kg, 0 without one), the model's box (centre and half sizes,
//! model units), flags `t` (taken with Activate), `h` (held: one dynamic body), `d`
//! (hidden at the start: initially disabled, or its enable parent's state says so), `f`
//! (fixed: an object whose being shown is the game's to decide, [`toggled`], drawn here so
//! scripts' Enable and Disable show and hide it; never taken, held or pushed), `-` for
//! none, and the name (spaces as `_`).

use crate::table::Line;
use std::borrow::Cow;

/// The base types picked up into the inventory by Activate.
pub const ITEM_SIGS: [[u8; 4]; 12] = [*b"ALCH", *b"AMMO", *b"ARMO", *b"BOOK", *b"CCRD", *b"CHIP", *b"CMNY", *b"IMOD", *b"KEYM", *b"MISC", *b"NOTE", *b"WEAP"];

/// Base types never loose though their model has a dynamic body: they are used in place
/// (searched, opened, sat on, read) or are actors, light or plants.
pub const NEVER_LOOSE: [[u8; 4]; 10] = [*b"PWAT", *b"CONT", *b"DOOR", *b"FURN", *b"TERM", *b"NPC_", *b"CREA", *b"LIGH", *b"TREE", *b"GRAS"];

/// Whether a placed reference's being shown is the game's to decide, so it is drawn on
/// its own rather than baked into its cell: initially disabled, or enabled with a parent
/// (XESP) [documented: GECK wiki "Enable Parent": the reference follows its parent's state,
/// or the opposite of it]. Not the base types used in place or drawn otherwise
/// ([`NEVER_LOOSE`]), which stay as they were (baked, or left out when disabled), but a
/// door hidden at the start: the barge at Cottonwood Cove a script puts in the place of
/// the still one (VMQ02).
pub fn toggled(sig: [u8; 4], initially_disabled: bool, has_enable_parent: bool) -> bool {
    if &sig == b"DOOR" {
        return initially_disabled;
    }
    !NEVER_LOOSE.contains(&sig) && (initially_disabled || has_enable_parent)
}

/// The non-collidable layer: a body on it is passed through, never held.
pub const LAYER_NONCOLLIDABLE: i64 = 15;

/// The references scripts disable or enable (`actors/script_toggled.txt`, `nvv-actors
/// --objects`): `r <ref>` named by a script (`Ref.Disable`), `b <base>` for every reference
/// of a base whose own script does it. Drawn on their own like the references that follow
/// an enable parent ([`toggled`]), so the game can take them away.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptToggled {
    pub refs: std::collections::HashSet<u32>,
    pub bases: std::collections::HashSet<u32>,
}

impl ScriptToggled {
    pub fn write(&self) -> String {
        let mut r: Vec<_> = self.refs.iter().collect();
        r.sort();
        let mut b: Vec<_> = self.bases.iter().collect();
        b.sort();
        r.iter().map(|x| format!("r {x:08X}\n")).chain(b.iter().map(|x| format!("b {x:08X}\n"))).collect()
    }

    pub fn read(text: &str) -> ScriptToggled {
        let mut s = ScriptToggled::default();
        for l in text.lines() {
            let Some((k, v)) = l.split_once(' ') else { continue };
            let Ok(id) = u32::from_str_radix(v.trim(), 16) else { continue };
            match k {
                "r" => {
                    s.refs.insert(id);
                }
                "b" => {
                    s.bases.insert(id);
                }
                _ => {}
            }
        }
        s
    }

    /// Reads `actors/script_toggled.txt` under the cooked folder (empty without it).
    pub fn load(dir: &std::path::Path) -> ScriptToggled {
        crate::files::read_to_string(dir.join(crate::actors::ACTOR_DIR).join("script_toggled.txt")).map(|t| ScriptToggled::read(&t)).unwrap_or_default()
    }

    pub fn has(&self, reference: u32, base: u32) -> bool {
        self.refs.contains(&reference) || self.bases.contains(&base)
    }
}

/// How a placed reference's model's collision counts for this: its dynamic bodies (not on
/// the non-collidable layer) and its other bodies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bodies {
    pub dynamic: usize,
    pub other: usize,
}

/// What a placed reference is here: `None` when it stays baked in its cell, else whether it
/// is taken with Activate and whether it can be held. `posed`: it lies in a stored ragdoll
/// pose (`XRGD`), which only the bake draws.
pub fn kind(sig: [u8; 4], bodies: Bodies, posed: bool) -> Option<(bool, bool)> {
    if posed || NEVER_LOOSE.contains(&sig) {
        return None;
    }
    let holdable = bodies.dynamic == 1 && bodies.other == 0;
    if ITEM_SIGS.contains(&sig) {
        return Some((true, holdable));
    }
    holdable.then_some((false, true))
}

/// One line of `actors/loose.txt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Loose {
    pub form_id: u32,
    pub base: u32,
    /// `W<world>` or `I<cell>` as written.
    pub place: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    pub model: Option<String>,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub item: bool,
    pub holdable: bool,
    pub disabled: bool,
    /// Shown and hidden by the game, never moved ([`toggled`]).
    pub fixed: bool,
    pub name: String,
}

/// `actors/item_looks.txt`: how an item lies in the world, for the ones the game makes in
/// play (dropped, disarmed, left by a script): base, cooked model, mass, its box.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemLook {
    pub base: u32,
    pub model: String,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
}

impl ItemLook {
    pub const FILE: &'static str = "item_looks.txt";

    pub fn line(&self) -> String {
        let v: Vec<String> = [self.mass].iter().chain(&self.centre).chain(&self.half).map(|v| format!("{:.2}", if v.is_finite() { *v } else { 0.0 })).collect();
        format!("{:08X} {} {}", self.base, v.join(" "), self.model)
    }

    pub fn parse(l: &str) -> Option<ItemLook> {
        ItemLook::of(&crate::table::line(l))
    }

    pub fn of(l: &Line) -> Option<ItemLook> {
        let n = |k: usize| l.f32(k).filter(|v| v.is_finite());
        Some(ItemLook { base: l.hex(0)?, model: Some(l.rest(8)).filter(|m| !m.is_empty())?, mass: n(1)?, centre: [n(2)?, n(3)?, n(4)?], half: [n(5)?, n(6)?, n(7)?] })
    }
}

/// One convex piece of a loose object's collision, in its model's frame and units.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Ball { at: [f32; 3], radius: f32 },
    Capsule { a: [f32; 3], b: [f32; 3], radius: f32 },
    /// The convex hull of the points (a box: its corners).
    Hull(Vec<[f32; 3]>),
}

/// `actors/loose_shapes.txt`: the collision of a loose object's model as its file has it
/// (the dynamic bhkRigidBody's shape, friction and restitution), a line a model:
/// `<model> <layer> <friction> <restitution> <shell>[ <material>]|b x y z r|c ax ay az bx by bz r|h x y z ...`.
/// `shell`: how far outside its surface the original keeps contacts; `layer`: its collision
/// layer (4 clutter, 5 weapon, 10 props, 14 trap), which decides how a walker pushes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyShape {
    pub layer: u8,
    pub friction: f32,
    pub restitution: f32,
    pub shell: f32,
    /// The Havok material it is made of (none in an older cook).
    pub material: Option<u8>,
    pub parts: Vec<Part>,
}

impl BodyShape {
    pub const FILE: &'static str = "loose_shapes.txt";
    /// The most pieces and the most points of a piece a line may have.
    pub const PARTS: usize = 16;
    pub const POINTS: usize = 64;

    pub fn line(&self, model: &str) -> String {
        let nums = |v: &[f32]| v.iter().map(|v| format!("{:.3}", if v.is_finite() { *v } else { 0.0 })).collect::<Vec<_>>().join(" ");
        let mut out = format!("{model} {} {}", self.layer, nums(&[self.friction, self.restitution, self.shell]));
        if let Some(m) = self.material {
            out += &format!(" {m}");
        }
        for p in &self.parts {
            out += "|";
            out += &match p {
                Part::Ball { at, radius } => format!("b {}", nums(&[at[0], at[1], at[2], *radius])),
                Part::Capsule { a, b, radius } => format!("c {}", nums(&[a[0], a[1], a[2], b[0], b[1], b[2], *radius])),
                Part::Hull(points) => format!("h {}", nums(&points.iter().flatten().copied().collect::<Vec<_>>())),
            };
        }
        out
    }

    pub fn parse(l: &str) -> Option<(String, BodyShape)> {
        let mut pieces = l.trim_end().split('|');
        let mut head = pieces.next()?.split(' ');
        let model = head.next().filter(|m| !m.is_empty())?.to_string();
        let layer = head.next()?.parse().ok()?;
        let mut n = || head.next()?.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0);
        let mut s = BodyShape { layer, friction: n()?, restitution: n()?, shell: n()?, material: None, parts: Vec::new() };
        s.material = head.next().map(|m| m.parse()).transpose().ok()?;
        for piece in pieces {
            let (kind, rest) = piece.split_once(' ')?;
            let v: Vec<f32> = rest.split(' ').map(|v| v.parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Option<_>>()?;
            s.parts.push(match (kind, v.len()) {
                ("b", 4) if v[3] > 0.0 => Part::Ball { at: [v[0], v[1], v[2]], radius: v[3] },
                ("c", 7) if v[6] > 0.0 => Part::Capsule { a: [v[0], v[1], v[2]], b: [v[3], v[4], v[5]], radius: v[6] },
                ("h", k) if k % 3 == 0 && (12..=3 * Self::POINTS).contains(&k) => Part::Hull(v.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect()),
                _ => return None,
            });
        }
        (!s.parts.is_empty() && s.parts.len() <= Self::PARTS).then_some((model, s))
    }
}

impl Loose {
    pub fn line(&self) -> String {
        let flags: String = [(self.item, 't'), (self.holdable, 'h'), (self.disabled, 'd'), (self.fixed, 'f')].iter().filter(|f| f.0).map(|f| f.1).collect();
        let f = |v: f32| if v.is_finite() { v } else { 0.0 };
        format!(
            "{:08X} {:08X} {} {:.2} {:.2} {:.2} {:.5} {:.5} {:.5} {:.4} {} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {} {}",
            self.form_id,
            self.base,
            self.place,
            f(self.pos[0]),
            f(self.pos[1]),
            f(self.pos[2]),
            f(self.rot[0]),
            f(self.rot[1]),
            f(self.rot[2]),
            f(self.scale),
            self.model.as_deref().unwrap_or("-"),
            f(self.mass),
            f(self.centre[0]),
            f(self.centre[1]),
            f(self.centre[2]),
            f(self.half[0]),
            f(self.half[1]),
            f(self.half[2]),
            if flags.is_empty() { "-".to_string() } else { flags },
            self.name.replace(' ', "_"),
        )
    }

    pub fn parse(l: &str) -> Option<Loose> {
        let l = crate::table::line(l);
        let r = Row::of(&l)?;
        Some(Loose {
            form_id: r.form_id,
            base: r.base,
            place: l.str(2).into_owned(),
            pos: r.pos,
            rot: r.rot,
            scale: r.scale,
            model: r.model.map(|m| m.into_owned()),
            mass: r.mass,
            centre: r.centre,
            half: r.half,
            item: r.item,
            holdable: r.holdable,
            disabled: r.disabled,
            fixed: r.fixed,
            name: r.name.replace('_', " "),
        })
    }
}

/// A line of `actors/loose.txt` as it lies in its table: nothing copied (the game reads 32,000).
pub struct Row<'a> {
    pub form_id: u32,
    pub base: u32,
    /// None for one written wrongly.
    pub place: Option<crate::interiors::Place>,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    pub model: Option<Cow<'a, str>>,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub item: bool,
    pub holdable: bool,
    pub disabled: bool,
    pub fixed: bool,
    /// Its spaces as `_`.
    pub name: Cow<'a, str>,
}

impl<'a> Row<'a> {
    pub fn of(l: &Line<'a>) -> Option<Row<'a>> {
        if l.len() < 20 {
            return None;
        }
        let n = |k: usize| l.f32(k).filter(|v| v.is_finite());
        let flags = l.str(18);
        Some(Row {
            form_id: l.hex(0)?,
            base: l.hex(1)?,
            place: l.place(2),
            pos: [n(3)?, n(4)?, n(5)?],
            rot: [n(6)?, n(7)?, n(8)?],
            scale: n(9)?,
            model: l.some(10),
            mass: n(11)?,
            centre: [n(12)?, n(13)?, n(14)?],
            half: [n(15)?, n(16)?, n(17)?],
            item: flags.contains('t'),
            holdable: flags.contains('h'),
            disabled: flags.contains('d'),
            fixed: flags.contains('f'),
            name: if l.len() == 20 { l.str(19) } else { Cow::Owned(l.rest(19)) },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_look_reads_back() {
        let l = ItemLook { base: 0x15169, model: "a b".into(), mass: 2.5, centre: [1.0, -2.0, 0.25], half: [3.0, 4.0, 5.0] };
        assert_eq!(ItemLook::parse(&l.line()), Some(l));
        assert_eq!(ItemLook::parse("00015169 1 2 3"), None);
    }

    #[test]
    fn a_shape_reads_back() {
        let s = BodyShape {
            layer: 10,
            friction: 0.5,
            restitution: 0.25,
            shell: 0.7,
            material: Some(9),
            parts: vec![
                Part::Ball { at: [1.0, 2.0, 3.0], radius: 3.5 },
                Part::Capsule { a: [0.0; 3], b: [0.0, 0.0, -8.0], radius: 2.0 },
                Part::Hull(vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.5]]),
            ],
        };
        assert_eq!(BodyShape::parse(&s.line("ab.nvm")), Some(("ab.nvm".into(), s)));
        assert_eq!(BodyShape::parse("ab.nvm 4 0.5 0.2 0.0|b 0 0 0 1").map(|s| s.1.material), Some(None), "an older cook");
        assert_eq!(BodyShape::parse("ab.nvm 4 0.5 0.2 0.0"), None, "no pieces");
        assert_eq!(BodyShape::parse("ab.nvm 4 0.5 0.2 0.0|h 1 2 3"), None, "no volume");
    }

    #[test]
    fn items_are_taken_and_held_with_one_dynamic_body() {
        let one = Bodies { dynamic: 1, other: 0 };
        assert_eq!(kind(*b"MISC", one, false), Some((true, true)));
        assert_eq!(kind(*b"WEAP", Bodies::default(), false), Some((true, false)));
        assert_eq!(kind(*b"ACTI", one, false), Some((false, true)), "the brahmin skull");
        assert_eq!(kind(*b"STAT", Bodies { dynamic: 0, other: 1 }, false), None);
        assert_eq!(kind(*b"MISC", Bodies { dynamic: 2, other: 0 }, false), Some((true, false)));
        assert_eq!(kind(*b"MISC", one, true), None, "posed skeletons stay baked");
        assert_eq!(kind(*b"CONT", one, false), None);
    }

    #[test]
    fn a_line_reads_back() {
        let l = Loose {
            form_id: 0x00104C10,
            base: 0x00104C0F,
            place: "I00103DF9".into(),
            pos: [1.5, -2.0, 3.25],
            rot: [0.0, 0.1, -3.0],
            scale: 1.0,
            model: Some("ab12.nvm".into()),
            mass: 5.0,
            centre: [0.0, 1.0, 2.0],
            half: [4.0, 5.0, 6.0],
            item: false,
            holdable: true,
            disabled: false,
            fixed: false,
            name: "Brahmin Skull".into(),
        };
        assert_eq!(Loose::parse(&l.line()), Some(l.clone()));
        let f = Loose { item: false, holdable: false, disabled: true, fixed: true, mass: 0.0, ..l };
        assert_eq!(Loose::parse(&f.line()), Some(f));
    }

    #[test]
    fn toggled_references() {
        assert!(toggled(*b"STAT", true, false));
        assert!(toggled(*b"SCOL", false, true));
        assert!(!toggled(*b"STAT", false, false));
        assert!(!toggled(*b"DOOR", false, true), "doors stay as they are");
        assert!(toggled(*b"DOOR", true, false), "but one hidden at the start");
    }
}
