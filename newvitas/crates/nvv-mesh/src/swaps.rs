//! Texture swaps: a record's MODS/MO2S/MO3S/MO4S list gives shapes of its model another
//! texture set (a casino's name on a shared billboard, the number on a vault suit).
//!
//! As `TESModelTextureSwap::SwapTextures` [@fnv 0x0048afe0] and `SwapTexturesRecurse`
//! [@fnv 0x0048b130], fnv_decomp tesmodeltextureswap.cpp: the model's geometry is counted depth
//! first, an entry goes to the shape at its 3D index whatever either is named, index -1 is
//! refused, the empty texture set hides the shape, and only a lit shape (shader property types 8
//! to 12) takes the set, all of it. Particle systems are geometry too (NiParticles is a
//! NiGeometry), so they are counted: the vault gear doors' numbers lie two past their place
//! among the shapes, behind the doors' two puffs of dust.

use fnv_nif::scene::{Decoded, SceneObject};
use fnv_nif::value::Struct;
use std::collections::HashMap;

/// One entry, its texture set resolved.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Swap {
    pub index: i32,
    /// The set's textures as archive paths; none of both for the empty set.
    pub diffuse: Option<String>,
    pub glow: Option<String>,
}

impl Swap {
    /// `diffuse` and `glow` as the record writes them (TX00, TX03).
    pub fn new(index: i32, diffuse: Option<&str>, glow: Option<&str>) -> Swap {
        Swap { index, diffuse: diffuse.and_then(crate::normalize_texture), glow: glow.and_then(crate::normalize_texture) }
    }
}

/// A list in few characters, for the names of what is cooked with it; empty without one.
pub fn key(swaps: &[Swap]) -> String {
    swaps.iter().map(|s| format!("|{}={}+{}", s.index, s.diffuse.as_deref().unwrap_or(""), s.glow.as_deref().unwrap_or(""))).collect()
}

/// The geometry blocks of a model depth first from its root, children as stored; `geometry`
/// tells one among the blocks that are not in `objects`.
pub fn order(objects: &[SceneObject], geometry: &dyn Fn(usize) -> bool) -> Vec<usize> {
    let of: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut stack: Vec<usize> = objects.iter().filter(|o| o.parent.is_none()).map(|o| o.block).rev().collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    while let Some(b) = stack.pop() {
        if !seen.insert(b) {
            continue;
        }
        match of.get(&b) {
            Some(o) if o.is_node => stack.extend(o.children.iter().rev().copied()),
            Some(_) => out.push(b),
            None if geometry(b) => out.push(b),
            None => {}
        }
    }
    out
}

/// The entries by the block they apply to.
pub(crate) fn by_block<'a>(swaps: &'a [Swap], objects: &[SceneObject], geometry: &dyn Fn(usize) -> bool) -> HashMap<usize, &'a Swap> {
    if swaps.is_empty() {
        return HashMap::new();
    }
    // A later entry of an index replaces the one before it, as `SetAt` on the original's map.
    let at: HashMap<i32, &Swap> = swaps.iter().filter(|s| s.index >= 0).map(|s| (s.index, s)).collect();
    order(objects, geometry).into_iter().enumerate().filter_map(|(i, block)| Some((block, *at.get(&(i as i32))?))).collect()
}

/// Puts `swap` on a shape's material; false when it hides the shape.
pub(crate) fn apply(swap: Option<&&Swap>, dec: &Decoded, shape: &Struct, texture: &mut Option<String>, glow: &mut Option<crate::Glow>) -> bool {
    let Some(swap) = swap else { return true };
    if swap.diffuse.is_none() && swap.glow.is_none() {
        return false;
    }
    let lit = shape.refs("properties").unwrap_or(&[]).iter().any(|&p| dec.is_a(p as usize, "BSShaderPPLightingProperty"));
    if lit && swap.diffuse.is_some() {
        texture.clone_from(&swap.diffuse);
        if let Some(g) = glow {
            g.map.clone_from(&swap.glow);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_nif::scene::Transform;

    fn object(block: usize, parent: Option<usize>, children: &[usize]) -> SceneObject {
        SceneObject { block, name: Some("same".into()), parent, transform: Transform::IDENTITY, is_node: !children.is_empty(), type_name: String::new(), children: children.to_vec() }
    }

    #[test]
    fn the_index_alone_decides_counted_depth_first() {
        // 0 -> (1 -> (5), 2), 3: the shapes in order are 5, 2, 3.
        let objects = [object(0, None, &[1, 3]), object(1, Some(0), &[5, 2]), object(2, Some(1), &[]), object(3, Some(0), &[]), object(5, Some(1), &[])];
        let s = |i| Swap::new(i, Some("a.dds"), None);
        let list = [s(2), s(-1), s(9), s(0)];
        let mut got: Vec<usize> = by_block(&list, &objects, &|_| false).into_keys().collect();
        got.sort_unstable();
        assert_eq!(got, vec![3, 5]);
        assert!(by_block(&[], &objects, &|_| false).is_empty());
        // Block 5 a puff of dust, not a shape: it keeps its number.
        let got: Vec<usize> = by_block(&[s(1)], &objects[..4], &|b| b == 5).into_keys().collect();
        assert_eq!(got, vec![2]);
        assert_eq!(key(&[]), "");
        assert_eq!(s(1).diffuse.as_deref(), Some(r"textures\a.dds"));
    }
}
