// SPDX-License-Identifier: GPL-3.0-or-later
//! NPC furniture use. A cooked entry index identifies one position.
//! Multiple entries can share a marker ID (animation kind).
use glam::Vec3;

/// Adapted from vita/nvv-game/src/furniture_runtime.rs, closest_free_entry.
/// TESObjectREFR::GetClosestFreeMarker @fnv 0x005686b0, decomp
/// src/fallout_shared/tesobjectrefr.cpp. The input lists enabled entries in
/// source order. Skip occupied indices and compare full 3D lengths strictly.
pub fn closest_free_entry(
    entries: &[usize],
    from: Vec3,
    position: impl Fn(usize) -> Vec3,
    occupied: impl Fn(usize) -> bool,
) -> Option<usize> {
    let mut distance = f32::MAX;
    let mut best = None;
    for &k in entries {
        if occupied(k) {
            continue;
        }
        let d = position(k).distance(from);
        if d < distance {
            best = Some(k);
            distance = d;
        }
    }
    best
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatPhase {
    Approach,
    On,
    Loop,
    Off,
}

impl SeatPhase {
    /// MiddleHighProcess::SitOrSleep @fnv 0x009213e0, decomp src/fallout/ai/middlehighprocess.cpp
    /// starts the action after stopping movement. Script::GetSittingConditionFunction
    /// @fnv 0x0059dd90 and GetSleepingConditionFunction @fnv 0x0059dc90,
    /// src/fallout_shared/tesconditionfunctions.cpp. Walking reserves a position
    /// but has no active sitting or sleeping animation yet.
    pub fn script_state(self) -> Option<u8> {
        match self {
            Self::Approach => None,
            Self::On => Some(2),
            Self::Loop => Some(3),
            Self::Off => Some(4),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occupied_positions_are_skipped_even_when_animation_ids_match() {
        let positions = [Vec3::X, Vec3::X * 4.0, Vec3::X * 2.0];
        let choose = |taken: &[usize]| {
            closest_free_entry(&[0, 1, 2], Vec3::ZERO, |k| positions[k], |k| taken.contains(&k))
        };
        assert_eq!(choose(&[]), Some(0));
        assert_eq!(choose(&[0]), Some(2));
        assert_eq!(choose(&[0, 2]), Some(1));
        assert_eq!(choose(&[0, 1, 2]), None);
        assert_eq!(choose(&[2]), Some(0));
    }

    #[test]
    fn stacked_bunks_and_ties_use_height_then_source_order() {
        let p = [Vec3::Z * 80.0, Vec3::X * 3.0, Vec3::NEG_X * 3.0];
        let choose = |from| closest_free_entry(&[0, 2, 1], from, |i| p[i], |_| false);
        assert_eq!(choose(Vec3::ZERO), Some(2));
        assert_eq!(choose(Vec3::Z * 79.0), Some(0));
        assert_eq!(closest_free_entry(&[], Vec3::ZERO, |_| unreachable!(), |_| false), None);
    }

    #[test]
    fn approach_does_not_report_seated_and_entry_precedes_loop() {
        use SeatPhase::*;
        assert_eq!([Approach, On, Loop, Off].map(SeatPhase::script_state), [None, Some(2), Some(3), Some(4)]);
    }
}
