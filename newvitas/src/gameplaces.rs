// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Coming upon a place of the map, by the original's rule [decomp:
//! HUDMainMenu_UpdateCompass 0x00779070, src/fallout/interface/menus/hudmainmenu.cpp]: a
//! map marker that is in the world is found within its own radius (`XRDS`), and finding it
//! is worth `iXPRewardDiscoverMapMarker` experience.

use fnv_game::experience::{award, Source};
use fnv_game::Game;
use fnv_sim::FormId;

/// The radius of a marker whose record has none [NVForever pipboy.md §5.3: no marker of
/// the masters lacks one; `iMapMarkerRevealDistance`'s default].
const NO_RADIUS: f32 = 1000.0;
/// `iXPRewardDiscoverMapMarker` where the plugins lack it [NVForever compass.md].
const XP: f32 = 10.0;

/// How near the player has to come to `marker` to find it; none while it is disabled.
pub fn reach(g: &Game, marker: FormId) -> Option<f32> {
    if !g.present(marker) {
        return None;
    }
    let own = g.world.placed.get(marker).and_then(|r| r.radius).filter(|r| *r > 0.0);
    Some(own.unwrap_or_else(|| g.world.forms.setting_f32("iMapMarkerRevealDistance").unwrap_or(NO_RADIUS)))
}

/// How the map shows `marker` before the player has been there: not at all, as a known
/// place, or as one to travel to [NVForever pipboy/data.rs `known`: ShowMap, ShowAllMapMarkers,
/// the marker's own Visible and Can Travel To flags].
pub fn shown(g: &Game, marker: FormId) -> nvv_game::pipboy::Shown {
    use fnv_game::nvse_lu2::{MARKER_HIDDEN, MARKER_TRAVEL, MARKER_VISIBLE};
    use nvv_game::pipboy::Shown;
    let Some(flags) = g.marker_flags(marker) else { return Shown::No };
    let told = g.map_marker_shown(marker, flags & MARKER_HIDDEN != 0);
    let visible = match g.marker_flag_override(marker, MARKER_VISIBLE) {
        Some(false) => told,
        _ => told || flags & MARKER_VISIBLE != 0,
    };
    if !visible || !g.present(marker) {
        return Shown::No;
    }
    if g.marker_flag_override(marker, MARKER_TRAVEL) != Some(false) && g.marker_travel(marker) { Shown::Travel } else { Shown::Known }
}

/// The player found `marker`: remembered, told to the challenges, rewarded. The
/// experience gained; none when it was found before.
pub fn found(g: &mut Game, marker: FormId) -> Option<i64> {
    if !g.player.found_markers.insert(marker) {
        return None;
    }
    g.challenge_marker_found(marker);
    let xp = g.world.forms.setting_f32("iXPRewardDiscoverMapMarker").unwrap_or(XP);
    Some(award(g, Source::Discovery, f64::from(xp)) as i64)
}
