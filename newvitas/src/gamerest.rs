// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Time passing in the game: the day running on, an hour of a wait or a sleep, the hours
//! of a fast travel. NVForever's calendar (`World::advance_hours`) carries the day, the
//! date and the merchants' restocking; `Game::pass_hours` passes the hours for the
//! player's body (running effects, Hardcore's needs, a sleep's healing).

use fnv_sim::clock::Calendar;
use fnv_game::Game;

/// The day runs on by `hours`: the hour of day it comes to. Midnight moves the date and
/// GameDaysPassed on (writing GameHour alone never did).
pub fn run_clock(g: &mut Game, hours: f32) -> Option<f32> {
    g.world.advance_hours(f64::from(hours)).ok().map(|c| c.hour)
}

/// One hour of a wait or a sleep: the calendar, the player's body and everyone's package.
/// `last`: the last of the hours asked. A sleep outside Hardcore restores Health and the
/// limbs then and only then, so one broken off heals nothing [decomp:
/// PlayerCharacter::PlayerSleep 0x0094df80, src/fallout/ai/playercharacter.cpp: each hour
/// updates the calendar, the process lists and the player's effects; the full restore at
/// sleepWaitHours <= 0 while isSleeping and not Hardcore].
pub fn pass_hour(g: &mut Game, sleeping: bool, last: bool) -> Option<Calendar> {
    let c = g.world.advance_hours(1.0).ok()?;
    g.pass_hours_healing(1.0, sleeping, last);
    g.choose_packages_now();
    Some(c)
}

/// The game hours a trip of `distance` units takes at `speed` units a second: whole hours
/// once there is one, the rest dropped; a shorter trip its part of an hour [decomp:
/// PlayerCharacter::FastTravel 0x0093cdf0, src/fallout/ai/playercharacter.cpp: distance /
/// speed / 3600 * TimeScale, `hours = (int)duration`, the fraction only when that is 0].
pub fn travel_hours(distance: f32, speed: f32, time_scale: f64) -> f64 {
    let hours = f64::from(distance.max(0.0)) / f64::from(speed) / 3600.0 * time_scale;
    if hours >= 1.0 { hours.trunc() } else { hours }
}

/// The hours of a trip pass, for the calendar and the player's body alike (the same
/// function of the decomp steps both an hour at a time).
pub fn pass_trip(g: &mut Game, hours: f64) -> Option<Calendar> {
    let c = g.world.advance_hours(hours).ok()?;
    g.pass_hours(hours, false);
    g.choose_packages_now();
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trip_takes_whole_hours_once_there_is_one() {
        // 100 units a second at TimeScale 36: 10,000 units are an hour.
        assert_eq!(travel_hours(10_000.0, 100.0, 36.0), 1.0);
        assert_eq!(travel_hours(57_900.0, 100.0, 36.0), 5.0);
        assert!((travel_hours(2_500.0, 100.0, 36.0) - 0.25).abs() < 1e-9);
        assert_eq!(travel_hours(0.0, 100.0, 36.0), 0.0);
    }
}
