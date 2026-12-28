// SPDX-License-Identifier: GPL-3.0-or-later
//! Test builds only (feature `plan-trace`): the picture without some of its parts, to see
//! what each costs the graphics chip. A player's build has none of it.

#[cfg(feature = "plan-trace")]
static LEFT_OUT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The parts, by name. `pixels`: all of it drawn, but only a small window of it kept, so what
/// is left is the cost of the corners. `lay`: the glow made, but not laid over the picture; `coarse`: the cut-outs
/// by distance in fine steps; `farlayers`: the ground's layers near the player only.
pub const PARTS: [&str; 17] = ["sprites", "shadows", "marks", "sky", "water", "blended", "cutout", "pixels", "glass", "layers", "far", "ground", "objects", "lay", "coarse", "farlayers", "fades"];

/// Leaves the parts named out from now on, all others drawn.
#[cfg(feature = "plan-trace")]
pub fn leave_out(names: &[&str]) {
    let bits = PARTS.iter().enumerate().filter(|(_, p)| names.contains(p)).fold(0, |b, (k, _)| b | 1 << k);
    LEFT_OUT.store(bits, std::sync::atomic::Ordering::Relaxed);
}

/// Whether part `k` of [`PARTS`] is left out.
#[inline(always)]
pub(crate) fn left_out(k: u32) -> bool {
    #[cfg(feature = "plan-trace")]
    return LEFT_OUT.load(std::sync::atomic::Ordering::Relaxed) & 1 << k != 0;
    #[cfg(not(feature = "plan-trace"))]
    {
        let _ = k;
        false
    }
}
