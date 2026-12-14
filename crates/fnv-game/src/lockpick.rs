//! Lockpicking (docs/spec-notes/lockpicking.md): a locked door or container is picked
//! with a bobby pin and a screwdriver. The pin is turned to an angle on a half circle,
//! from the left (0°) over the top to the right (180°); the screwdriver then puts torque
//! on the lock. The nearer the pin is to the lock's sweet spot, the further the lock
//! turns; in the sweet spot it turns all the way (90°) and opens. A lock that stops
//! short strains the pin, which loses health and breaks when it has none left; the next
//! pin from the player's inventory goes in. Forcing the lock opens it or breaks it for
//! good.
//!
//! Pure rules: the engine's menu (`nvf-play` `lockpick`) feeds [`Picking::step`] the
//! pin's angle and whether torque is held, and draws what it reports. What the original
//! does is documented only in outline (its interface file, its help message, its menu
//! code and the scripting functions about locks); every number not tagged otherwise is
//! NVForever's own [design] and listed in docs/owner-review.md.
//!
//! Vita adaptation (2026-12-09): the rules are corrected to the original's menu code,
//! FalloutNV.exe `LockPickMenu` (fnv_decomp src/fallout/interface/menus/lockpickmenu.cpp):
//! `DoIdle` @0x0078eb50 (turn and return speed, strain, pin wear, the wait after a break,
//! the one unlock path with its XP), `RotateLockpick` @0x007908f0 and `CreateSweetSpot`
//! @0x00791000 (how far the lock turns), `DoClick` @0x00790330 (Force Lock) and
//! `GamePlayFormulas::GetForceLockChance` @0x00648d30 (fnv_decomp
//! src/fallout_shared/gameplayformulas.cpp). Each changed rule cites its function; what
//! the decomp does not give as a number stays upstream's and says so.

use crate::functions::actor::actor_value_capped;
use crate::game::Game;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The Bobby Pin: MISC `Lockpick`, FULL "Bobby Pin" [observed: FalloutNV.esm 0x0000000A].
pub const BOBBY_PIN: FormId = FormId(0x0000_000A);

/// The help message the original shows the first time (MESG `HelpLockpicking`, "Message
/// Box" and "Auto Display") [observed: FalloutNV.esm 0x0000017C; the owner's screenshot
/// shows it over the menu the first time, as a tutorial box titled "Lockpicking"].
pub const HELP_MESSAGE: FormId = FormId(0x0000_017C);

/// The lock level of a door or container that only its key opens [documented: GECK wiki
/// GetLockLevel, 255 "impossible"; observed: 172 placed locks, simulation.md §5].
pub const KEY_ONLY: u8 = 255;

/// The pin's angle runs from 0 (pointing left) over 90 (up) to 180 (right) [the owner,
/// 2026-10-11: "a 180 degree from left to right"].
pub const PIN_RANGE: f32 = 180.0;

/// How far the lock turns to open [the owner: "the lock will be able to turn a full 90
/// degrees"; observed: the keyhole upright at rest and lying flat as the lock opened on
/// the owner's screenshots].
pub const FULL_TURN: f32 = 90.0;

/// A new pin's health [documented: GECK wiki SetBobbyPinHealth, "the standard health
/// initialization value of a new bobby pin will start at 1.0"].
pub const PIN_HEALTH: f32 = 1.0;

/// How far the lock turns with the pin in each of the six sweet-spot areas, the inmost
/// first: `(1 - (id - 17) / 6) * 90` for the areas' ids 17 to 22. FalloutNV.exe
/// `LockPickMenu::RotateLockpick` @0x007908f0 (fnv_decomp lockpickmenu.cpp; the constants
/// 17.0 @0x010356f8, 6.0 @0x01034208 and 90.0 @0x01066808 by their `__real@` names in
/// fnv_decomp build/units.json); the ids are set in `CreateSweetSpot` @0x00791000.
pub const RING_TURNS: [f32; 6] = [90.0, 75.0, 60.0, 45.0, 30.0, 15.0];

/// How far the lock turns with the pin just outside the six areas; from there it falls in
/// a straight line to 0 at the far end of the pin's range. `RotateLockpick` @0x007908f0
/// (15.0 @0x01015a38).
pub const OUTSIDE_TURN: f32 = 15.0;

/// `fLockSkillBase`, added to the chance to force a lock (`GetForceLockChance`
/// @0x00648d30). 10.0: the setting's default in FalloutNV.exe `.rdata` @0x01017b78
/// (`runtimeFloatSettingDefault1069`, fnv_decomp build/units.json and
/// src/generated/setting_float_initializers.cpp), read 2026-12-09; FalloutNV.esm has no
/// GMST of that name, so the default stands. It fits upstream's one observation, "Force
/// Lock [15%]" at Lockpick 30 on an Easy lock (30 - 25 + 10). `fLockSkillMult` (1.0,
/// AiFormulas) is not read by that function.
pub const LOCK_SKILL_BASE: f32 = 10.0;

/// `fLockpickBonusHealth`: a new pin's health above 1 for every point of Lockpick
/// (`LockPickMenu::LockPickMenu` @0x0078d930, `DoIdle` @0x0078eb50 state 6). 0.01: the
/// setting's default in FalloutNV.exe `.rdata` @0x01013ea4 (`runtimeFloatSettingDefault806`,
/// fnv_decomp build/units.json), read 2026-12-09; no GMST of that name in FalloutNV.esm.
pub const LOCKPICK_BONUS_HEALTH: f32 = 0.01;

/// The lock levels the menu counts with, Very Easy to Very Hard and "impossible":
/// `iLockLevelMax<class>` (defaults 0, 25, 50, 75, 100, 255, fnv_decomp
/// src/generated/global_object_initializers2.cpp @0x011c3a4c ... @0x011c3a24; no such GMST
/// in FalloutNV.esm). The menu's own table `g_aiLockLevels` @0x011da28c is filled at run
/// time, not in the file [INFERRED: that it holds these six settings; `DoClick`
/// @0x00790330 passes its entry to `GetForceLockChance` as `aiLockLevelMax`, and
/// `LockPickMenu::Create` @0x0078db00 refuses a skill below it].
pub const LOCK_LEVELS: [i32; 6] = [0, 25, 50, 75, 100, 255];

/// `iSweetSpotLengthMin<class>` and `...Max<class>`, Very Easy to Very Hard: 400, 200, 100,
/// 50, 25 for both (fnv_decomp src/generated/global_object_initializers.cpp, the settings
/// @0x011d4aa4, 43a8, 39a8, 48c4, 38c4 and @0x011d4bdc, 3378, 4c18, 4dd4, 321c; the menu's
/// tables @0x011a0328 and @0x011a033c in FalloutNV.exe `.data` point at them in that
/// order, read 2026-12-09). No such GMST in FalloutNV.esm. In units of the menu's meter.
pub const SWEET_SPOT_LENGTH: [f32; 5] = [400.0, 200.0, 100.0, 50.0, 25.0];

/// `iConcentricLengthMin<class>` and `...Max<class>`: 200 for all ten (same file; the
/// menu's tables @0x011a0350 and @0x011a0364). In units of the menu's meter.
pub const CONCENTRIC_LENGTH: f32 = 200.0;

/// The width of the menu's meter, in whose units the pin's place and the areas are
/// counted; the pin's half circle is the whole meter (`RotateLockpickModel` @0x00790df0:
/// `x / width * -180 + 90` degrees). `menus\lockpick_menu.xml`: `LPM_DetectMeter` is as
/// wide as `LPM_MainRect`, the screen's width less four times its `cropx`. The screen's
/// width is `width / height * 960` on a wide screen, else 1280 (FalloutNV.exe
/// `InterfaceManager::GetScreenWidth` @0x00715d40, 960.0 @0x0106e7f8, 1280.0 @0x0106ec38,
/// fnv_decomp src/fallout/interface/interfacemanager.cpp); `cropx` is
/// `InterfaceManager::GetScreenSafeX` @0x007177c0, the INI's `iSafeZoneX` (15 in
/// Fallout_default.ini). So the areas are fewer degrees wide on a wider screen: the
/// meter is 1220 units at 4:3 and 1646.67 at 16:9.
pub fn meter_width(screen_width: f32, screen_height: f32) -> f32 {
    let screen = if screen_width > screen_height { screen_width / screen_height * 960.0 } else { 1280.0 };
    screen - 4.0 * 15.0
}

/// [`meter_width`] of the Vita's screen, 960 x 544: 1634.12 units, the default
/// [`Settings::meter_width`] [INFERRED choice: the original has no such screen; this is
/// its rule at that shape].
pub const METER_WIDTH: f32 = 960.0 / 544.0 * 960.0 - 60.0;

/// The length of the pin model's `Left` sequence (the long piece flying off), which the
/// original plays to its end before its 1.0 s wait for the next pin (`DoIdle`
/// @0x0078eb50, states 5 and 6). The length is model data, not in the decomp: 0.47 s is
/// upstream's [observed: `bobbypin01.nif`, lockpicking.md §2.1].
pub const PIN_BREAK_CLIP_SECONDS: f32 = 0.47;

/// A lock's difficulty [documented: GECK wiki GetLockLevel and Bethsoft Tutorial
/// Non-NPC population: 0 Very Easy, 25 Easy, 50 Average, 75 Hard, 100 Very Hard, 255
/// impossible ("Requires Key")].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    VeryEasy,
    Easy,
    Average,
    Hard,
    VeryHard,
    RequiresKey,
}

impl Level {
    /// The level of an XLOC lock level. Placed locks use only the six values [observed,
    /// simulation.md §5]; a level between two is counted as the harder one, above 100 as
    /// Requires Key [hypothesis: `iLockLevelMax…` settings name such bounds, GECK wiki
    /// Settings; their values are not known].
    pub fn of(level: u8) -> Level {
        match level {
            0 => Level::VeryEasy,
            1..=25 => Level::Easy,
            26..=50 => Level::Average,
            51..=75 => Level::Hard,
            76..=100 => Level::VeryHard,
            _ => Level::RequiresKey,
        }
    }

    /// 0 Very Easy … 4 Very Hard, 5 Requires Key (the terminal numbering, GECK wiki
    /// GetLockLevel; also the XP classes' `iXPLevelPickLock…` defaults 0 to 4,
    /// GECK wiki Experience Settings).
    pub fn index(self) -> usize {
        self as usize
    }

    /// The Lockpick skill needed to try [documented: GECK wiki Bethsoft Tutorial Non-NPC
    /// population, "Skill to Pick": 0, 25, 50, 75, 100 (written for Fallout 3); the owner
    /// asks for the same in NVForever]. `None`: only the key opens it.
    pub fn required_skill(self) -> Option<f32> {
        match self {
            Level::RequiresKey => None,
            l => Some(25.0 * l.index() as f32),
        }
    }

    /// The name the menu shows: the level's name as the GECK wiki's GetLockLevel and the
    /// Bethsoft tutorial name the levels [documented: see [`Level`]], not read off a screen
    /// (#2984).
    pub fn name(self) -> &'static str {
        match self {
            Level::VeryEasy => "Very Easy",
            Level::Easy => "Easy",
            Level::Average => "Average",
            Level::Hard => "Hard",
            Level::VeryHard => "Very Hard",
            Level::RequiresKey => "Requires Key",
        }
    }

    const XP_SETTINGS: [(&'static str, f64); 5] = [
        ("iXPRewardPickLockVeryEasy", 20.0),
        ("iXPRewardPickLockEasy", 30.0),
        ("iXPRewardPickLockAverage", 40.0),
        ("iXPRewardPickLockHard", 50.0),
        ("iXPRewardPickLockVeryHard", 60.0),
    ];
}

/// The numbers of the game. The original's interface file has tuning knobs for a "Sweet
/// Spot" and a "Concentric" value (debug buttons of `menus\lockpick_menu.xml`)
/// [documented]: the sweet spot where the lock turns fully and a wider ring around it
/// where it turns part way. Their sizes and the rest are NVForever's [design].
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The sweet spot's whole width, Very Easy to Very Hard, in units of the menu's meter
    /// ([`Settings::meter_width`]; upstream: degrees, 30 to 5 [design]):
    /// `iSweetSpotLengthMin<class>` ([`SWEET_SPOT_LENGTH`]), the width at the lock's own
    /// level of skill. FalloutNV.exe `LockPickMenu::CreateSweetSpot` @0x00791000 (fnv_decomp
    /// lockpickmenu.cpp).
    pub sweet: [f32; 5],
    /// `iSweetSpotLengthMax<class>`: the width from twice the level's skill range above
    /// the lock's level on; between, a straight line from [`Settings::sweet`]
    /// (`CreateSweetSpot`: `t = clamp((skill - level) / (2 * (next level - level)), 0, 1)`,
    /// `(int)(min + (max - min) * t)`). The same as Min by default: skill widens nothing.
    pub sweet_max: [f32; 5],
    /// Every point of Lockpick above what the lock needs widens the sweet spot by this
    /// part of its width [design, upstream's knob; kept working]. 0 by default: the
    /// original has no such rule (upstream: 0.01).
    pub widen_per_point: f32,
    /// The six areas reach this many meter units beyond the sweet spot's edge on each
    /// side, in five equal whole steps (`CreateSweetSpot` @0x00791000: each area is
    /// `length / 5`, an integer division, wider on each side): `iConcentricLengthMin<class>`
    /// ([`CONCENTRIC_LENGTH`]; upstream: 45 degrees [design]). One number for the five
    /// classes: the original's ten defaults are all 200 and FalloutNV.esm changes none.
    pub concentric: f32,
    /// `iConcentricLengthMax<class>`, reached as [`Settings::sweet_max`] is.
    pub concentric_max: f32,
    /// The meter's width in its units: the pin's half circle ([`PIN_RANGE`]) is this
    /// wide, so a unit is `180 / meter_width` degrees ([`meter_width`]; default
    /// [`METER_WIDTH`]). A host with another screen shape sets it from that function.
    pub meter_width: f32,
    /// The least the lock gives, degrees. The original has no such minimum
    /// (`RotateLockpick` @0x007908f0): 0 by default (upstream: 3).
    pub play: f32,
    /// How fast the lock turns under torque and springs back without, degrees a second:
    /// 90 both (`DoIdle` @0x0078eb50, states 3 and 2: `ms * 90 / 1000`; upstream: 120 and
    /// 240). The original scales the turn by how far the stick is pushed; torque is on or
    /// off here.
    pub turn_speed: f32,
    pub return_speed: f32,
    /// `fPickBreakSecs`: a pin under strain loses `dt / pin_seconds` of health (`DoIdle`
    /// @0x0078eb50, state 4; default 1.0, fnv_decomp global_object_initializers.cpp
    /// @0x011d41c8). 0: no wear, as there.
    pub pin_seconds: f32,
    /// The seconds more a pin lasts for every point of Lockpick above what the lock
    /// needs [design, upstream's knob; kept working], given as health a new pin has
    /// above 1 ([`pin_health`]). 0 by default (upstream: 0.02): the original's bonus is
    /// [`Settings::pin_bonus_health`].
    pub pin_seconds_per_point: f32,
    /// `fLockpickBonusHealth` ([`LOCKPICK_BONUS_HEALTH`], 0.01): the health a new pin has
    /// above 1 for every whole point of the Lockpick skill itself, whatever the lock
    /// (`LockPickMenu::LockPickMenu` @0x0078d930: `1.0 + skill * fLockpickBonusHealth`).
    pub pin_bonus_health: f32,
    /// After a pin breaks, seconds until the next goes in: the pin's `Left` sequence to
    /// its end ([`PIN_BREAK_CLIP_SECONDS`]), then 1.0 s (`DoIdle` @0x0078eb50, states 5
    /// and 6: `elapsed >= 1.0`). Upstream: 1.45, the two break sequences.
    pub new_pin_seconds: f32,
    /// The chance to force the lock: this many percent a point of Lockpick above what
    /// the lock needs (1 in the original) plus [`LOCK_SKILL_BASE`], from 0 to
    /// `force_max` (100 in the original): `GetForceLockChance` @0x00648d30,
    /// `max(min(skill - level + (int)fLockSkillBase, 100), 0)`. Upstream: 3 a point, at
    /// most 95.
    pub force_per_point: f32,
    pub force_max: f32,
    /// NVForever's tweak (docs/design/tweaks.md): percent added to the force chance with
    /// the pin on the sweet spot's middle, less the further it is, none 90° away.
    pub force_near_bonus: f32,
    /// NVForever's tweak (docs/design/tweaks.md): a failed Force Lock breaks the pin, not
    /// the lock.
    pub force_spares_lock: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            sweet: SWEET_SPOT_LENGTH,
            sweet_max: SWEET_SPOT_LENGTH,
            widen_per_point: 0.0,
            concentric: CONCENTRIC_LENGTH,
            concentric_max: CONCENTRIC_LENGTH,
            meter_width: METER_WIDTH,
            play: 0.0,
            turn_speed: 90.0,
            return_speed: 90.0,
            pin_seconds: 1.0,
            pin_seconds_per_point: 0.0,
            pin_bonus_health: LOCKPICK_BONUS_HEALTH,
            new_pin_seconds: PIN_BREAK_CLIP_SECONDS + 1.0,
            force_per_point: 1.0,
            force_max: 100.0,
            force_near_bonus: 0.0,
            force_spares_lock: false,
        }
    }
}

/// Why the lockpicking menu does not open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refusal {
    /// Level 255: only its key opens it.
    RequiresKey,
    /// The lock was broken by forcing it: only its key opens it now [documented: the
    /// help message, "if you fail the lock will be permanently broken and can only be
    /// opened with a key"].
    Broken,
    /// The player's Lockpick is below what the lock needs.
    Skill { needed: f32 },
    /// No bobby pin in the inventory [the owner: "this needs bobby pins from the misc
    /// items to attempt"].
    NoPins,
}

/// Whether a player of Lockpick `skill` with `pins` bobby pins may pick a lock of `level`.
pub fn may_pick(level: Level, skill: f32, pins: i32, broken: bool) -> Result<(), Refusal> {
    if broken {
        return Err(Refusal::Broken);
    }
    let Some(needed) = level.required_skill() else { return Err(Refusal::RequiresKey) };
    if skill < needed {
        return Err(Refusal::Skill { needed });
    }
    if pins <= 0 {
        return Err(Refusal::NoPins);
    }
    Ok(())
}

/// Lockpick points above what the lock needs (0 to 100).
fn margin(level: Level, skill: f32) -> f32 {
    (skill - level.required_skill().unwrap_or(100.0)).clamp(0.0, 100.0)
}

/// Degrees a unit of the menu's meter is: the meter is the pin's half circle
/// (FalloutNV.exe `LockPickMenu::RotateLockpickModel` @0x00790df0).
fn unit_degrees(s: &Settings) -> f32 {
    PIN_RANGE / s.meter_width.max(1.0)
}

/// The sweet spot's whole length and the "concentric" length around it, in whole units
/// of the menu's meter, for a lock of `level` and a Lockpick skill of `skill`.
/// FalloutNV.exe `LockPickMenu::CreateSweetSpot` @0x00791000 (fnv_decomp
/// src/fallout/interface/menus/lockpickmenu.cpp), in its order and its number types:
/// `range = levels[class + 1] - levels[class]` ([`LOCK_LEVELS`]; 155 for Very Hard),
/// `t = max(min((float)(skill - levels[class]) / (range * 2.0f), 1), 0)` with the skill a
/// whole number, `pick = (int)(min + (max - min) * t)` and the same for the concentric
/// length (`g_iPickAngle` @0x011da208, `g_iDriverAngle` @0x011da20c). With the game's
/// settings (Min equal to Max) the skill changes nothing: 400, 200, 100, 50, 25 and 200.
pub fn lengths(level: Level, skill: f32, s: &Settings) -> (i32, i32) {
    let class = level.index().min(4);
    let range = (LOCK_LEVELS[class + 1] - LOCK_LEVELS[class]) as f32;
    let t = ((skill.trunc() - LOCK_LEVELS[class] as f32) / (range * 2.0)).clamp(0.0, 1.0);
    // Upstream's knob, 1 by default (not in the original).
    let widen = 1.0 + s.widen_per_point * margin(level, skill);
    let pick = ((s.sweet[class] + (s.sweet_max[class] - s.sweet[class]) * t) * widen) as i32;
    let driver = (s.concentric + (s.concentric_max - s.concentric) * t) as i32;
    (pick.max(0), driver.max(0))
}

/// The sweet spot's half width, degrees: half its length, an integer division
/// (`g_iPickAngle / 2` in `CreateSweetSpot` @0x00791000, so 12 units of 25 for a Very
/// Hard lock), in degrees of the pin's half circle. The area the menu makes is up to a
/// unit wider, by where its middle falls ([`Picking::new`]).
pub fn sweet_half_width(level: Level, skill: f32, s: &Settings) -> f32 {
    (lengths(level, skill, s).0 / 2) as f32 * unit_degrees(s)
}

/// The chance, 0 to 100, that forcing the lock opens it: the whole points of Lockpick
/// less what the lock's level needs, plus `fLockSkillBase`, kept in 0 to 100. FalloutNV.exe
/// `GamePlayFormulas::GetForceLockChance` @0x00648d30 (fnv_decomp gameplayformulas.cpp);
/// the menu passes the level's `iLockLevelMax<class>` (0, 25, 50, 75, 100, the values
/// [`Level::required_skill`] has), `LockPickMenu::DoClick` @0x00790330.
pub fn force_chance(level: Level, skill: f32, s: &Settings) -> f32 {
    if level == Level::RequiresKey {
        return 0.0;
    }
    let over = skill.trunc() - level.required_skill().unwrap_or(100.0);
    (s.force_per_point * over + LOCK_SKILL_BASE).clamp(0.0, s.force_max.max(0.0))
}

/// A new pin's health: 1 and a bonus for skill. FalloutNV.exe `LockPickMenu::LockPickMenu`
/// @0x0078d930 and `DoIdle` @0x0078eb50 (state 6): `1.0 + skill * fLockpickBonusHealth`
/// with the skill a whole number and the setting 0.01 ([`Settings::pin_bonus_health`]),
/// whatever the lock's level: 1.25 at Lockpick 25, 2 at 100. Upstream's own bonus
/// (`pin_seconds_per_point`, 0 by default now) is added in that shape, as health worth
/// that many seconds of the wear of `dt / pin_seconds`.
pub fn pin_health(level: Level, skill: f32, s: &Settings) -> f32 {
    let health = PIN_HEALTH + skill.trunc() * s.pin_bonus_health;
    if s.pin_seconds <= 0.0 {
        return health;
    }
    health + s.pin_seconds_per_point * margin(level, skill) / s.pin_seconds
}

/// Seconds a pin lasts against a lock that will not turn.
pub fn pin_seconds(level: Level, skill: f32, s: &Settings) -> f32 {
    pin_health(level, skill, s) * s.pin_seconds
}

/// How far the lock turns with the pin `distance` degrees from the sweet spot's middle.
/// FalloutNV.exe `LockPickMenu::RotateLockpick` @0x007908f0 with the areas of
/// `CreateSweetSpot` @0x00791000 (fnv_decomp lockpickmenu.cpp): six areas lie around the
/// middle, the inmost the sweet spot (half width `half`), each next one a fifth of
/// `concentric` wider on each side. The smallest area whose half width is more than the
/// distance (`x9 < a3`, so an area's own edge belongs to the next) gives the turn:
/// [`RING_TURNS`], 90 to 15 degrees in steps of 15. Outside all six
/// (`distance >= half + concentric`) the turn falls in a straight line from
/// [`OUTSIDE_TURN`] at the outmost area's edge to 0 at the far end of the pin's range:
/// `15 * (reach + distance - range) / (2 * reach - range)`. No least turn there
/// (upstream: a straight line across one ring and at least 3 degrees).
///
/// `half` is in degrees; the areas' step is a fifth of [`Settings::concentric`] turned
/// into degrees, without the original's whole-number steps: [`Picking::max_turn`] has
/// those.
pub fn max_turn(distance: f32, half: f32, s: &Settings) -> f32 {
    let ring = s.concentric.max(0.0) * unit_degrees(s);
    turn_in_areas(distance, half, ring / 5.0, half + ring, s.play)
}

/// [`max_turn`] with the areas as the menu made them, all in degrees: the sweet spot's
/// half width `half`, each next area `step` wider on each side, and `reach` (`m_88`), how
/// far from the middle the pin counts as inside the areas at all. FalloutNV.exe
/// `LockPickMenu::RotateLockpick` @0x007908f0: `if (x9 < m_88)` the smallest area with
/// `a3 < meter width && x9 < a3`, else the straight line.
fn turn_in_areas(distance: f32, half: f32, step: f32, reach: f32, play: f32) -> f32 {
    let d = distance.abs();
    let turn = if d < reach {
        let area = (0..RING_TURNS.len()).find(|&i| {
            let a = half + step * i as f32;
            a < PIN_RANGE && d < a
        });
        // No area found: the original leaves the allowed turn as it was; that cannot
        // happen with the game's settings (the sixth area reaches `m_88`).
        area.map_or(OUTSIDE_TURN, |i| RING_TURNS[i])
    } else {
        let span = 2.0 * reach - PIN_RANGE;
        // The areas cover the whole range: nothing lies outside them (the original
        // divides by this span).
        if span < 0.0 {
            OUTSIDE_TURN * ((reach + d - PIN_RANGE) / span).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    turn.max(play).min(FULL_TURN)
}

/// Where the game is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    /// A pin is in; the player turns it and puts torque on the lock.
    Picking,
    /// The pin broke this many seconds ago; the next goes in after
    /// [`Settings::new_pin_seconds`], if there is one.
    PinBroken { since: f32 },
    /// The last pin broke.
    OutOfPins,
    /// The lock turned all the way: it is open.
    Open,
    /// Forcing it failed: broken for good.
    LockBroken,
}

/// What a step did, for the engine's sounds and log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// The lock started turning (torque applied).
    Turning,
    /// The lock stopped short of opening, at this angle: the pin is under strain.
    Stopped { at: f32 },
    /// The pin broke; `left` pins are in the inventory now (one was taken away).
    PinBroke { left: i32 },
    /// The next pin is in.
    NewPin,
    /// The lock turned all the way.
    Opened,
}

/// One go at a lock, from the menu opening to it closing.
#[derive(Debug, Clone, PartialEq)]
pub struct Picking {
    pub level: Level,
    pub skill: f32,
    /// The sweet spot's middle and half width, degrees.
    pub sweet: f32,
    pub half: f32,
    /// Each of the five areas around the sweet spot is this much wider on each side,
    /// degrees (`g_iDriverAngle / 5` meter units, `CreateSweetSpot` @0x00791000).
    pub ring_step: f32,
    /// How far from the middle the six areas count, degrees (`m_88`).
    pub reach: f32,
    /// The pin's angle (0 left, 90 up, 180 right).
    pub pin: f32,
    /// How far the lock is turned, 0 to 90.
    pub turn: f32,
    /// The pin's health, [`pin_health`] new ([`PIN_HEALTH`] and the skill's bonus, so it
    /// may be above 1), broken at 0.
    pub health: f32,
    /// Bobby pins in the inventory, the one in the lock included.
    pub pins: i32,
    pub phase: Phase,
    /// Torque was held in the last step.
    pub torque: bool,
    /// The lock stopped short under the torque now held.
    pub stopped: bool,
    pub settings: Settings,
}

impl Picking {
    /// A new go: the sweet spot's middle is `spot` of the way along the half circle
    /// (0 to 1, chosen at random by the caller) [hypothesis: each time the menu opens;
    /// whether the original keeps it per lock is not known]. The pin starts pointing up
    /// [observed: the pin straight up as the menu opened on the owner's screenshots].
    pub fn new(level: Level, skill: f32, pins: i32, spot: f32, settings: Settings) -> Picking {
        // FalloutNV.exe `LockPickMenu::CreateSweetSpot` @0x00791000 (fnv_decomp
        // lockpickmenu.cpp), in the meter's units and the original's number types.
        let width = settings.meter_width.max(1.0);
        let (pick, driver) = lengths(level, skill, &settings);
        // `m_88 = g_iDriverAngle + g_iPickAngle / 2` (whole numbers).
        let reach = driver + pick / 2;
        // The middle is a random place on the whole meter, then moved in so that all
        // six areas lie on it: `m_84 = min(max(width * random, m_88), width - m_88)`.
        // Upstream spread it evenly and kept only the sweet spot itself on the half
        // circle.
        // Not `clamp`: on a meter narrower than the areas the upper bound wins, as there.
        #[allow(clippy::manual_clamp)]
        let middle = (width * spot.clamp(0.0, 1.0)).max(reach as f32).min(width - reach as f32);
        // The sweet spot's area starts at the whole unit `(int)(m_84 - pick / 2)` and is
        // `(m_84 - start) * 2` wide, so its half width is `pick / 2` and the fraction of
        // a unit the middle has; each next area starts `driver / 5` whole units earlier.
        let start = (middle - (pick / 2) as f32) as i32;
        let unit = unit_degrees(&settings);
        let sweet = middle * unit;
        let half = (middle - start as f32) * unit;
        let ring_step = (driver / 5) as f32 * unit;
        let reach = reach as f32 * unit;
        let health = pin_health(level, skill, &settings);
        Picking {
            level,
            skill,
            sweet,
            half,
            ring_step,
            reach,
            pin: PIN_RANGE / 2.0,
            turn: 0.0,
            health,
            pins,
            phase: Phase::Picking,
            torque: false,
            stopped: false,
            settings,
        }
    }

    /// How far the lock can turn with the pin where it is.
    pub fn max_turn(&self) -> f32 {
        turn_in_areas(self.pin - self.sweet, self.half, self.ring_step, self.reach, self.settings.play)
    }

    /// The edge itself is outside (`x9 < a3`, `RotateLockpick` @0x007908f0).
    pub fn in_sweet_spot(&self) -> bool {
        (self.pin - self.sweet).abs() < self.half
    }

    /// Move the pin to `angle`: only with a pin in, no torque held and the lock back at
    /// rest [design: the pin is held by the turned cylinder]. Whether it moved.
    pub fn set_pin(&mut self, angle: f32) -> bool {
        if self.phase != Phase::Picking || self.torque || self.turn > 0.0 {
            return false;
        }
        let a = angle.clamp(0.0, PIN_RANGE);
        let moved = a != self.pin;
        self.pin = a;
        moved
    }

    /// Advance `dt` seconds with torque held or not (full torque: ratio 1).
    pub fn step(&mut self, dt: f32, torque: bool) -> Vec<Event> {
        self.step_ratio(dt, if torque { 1.0 } else { 0.0 })
    }

    /// Advance `dt` seconds with the screwdriver at `ratio` of full torque (0 to 1; 0 is none).
    /// The lock turns at `turn_speed * ratio`: FalloutNV.exe `LockPickMenu::DoIdle` @0x0078eb50
    /// state 3, `m_8c += ms * 90 * ratio / 1000` with `ratio = -GetAxisState(0, 9) / 32767`
    /// past the 8689 dead zone, 1.0 without a stick (fnv_decomp lockpickmenu.cpp).
    pub fn step_ratio(&mut self, dt: f32, ratio: f32) -> Vec<Event> {
        let ratio = if ratio.is_finite() { ratio.clamp(0.0, 1.0) } else { 0.0 };
        let torque = ratio > 0.0;
        let mut out = Vec::new();
        let s = self.settings.clone();
        match self.phase {
            Phase::PinBroken { since } => {
                // The lock stays where it stopped while the pin breaks and is back at
                // rest as the new pin goes in, with that pin's health: FalloutNV.exe
                // `LockPickMenu::DoIdle` @0x0078eb50, states 5 and 6 (`m_8c = 0`,
                // `m_94 = 1 + skill * bonus`; only state 2 turns the lock back).
                let since = since + dt;
                if since >= s.new_pin_seconds {
                    self.turn = 0.0;
                    self.health = pin_health(self.level, self.skill, &s);
                    self.phase = Phase::Picking;
                    self.torque = false;
                    out.push(Event::NewPin);
                } else {
                    self.phase = Phase::PinBroken { since };
                }
                return out;
            }
            Phase::OutOfPins => {
                self.turn = (self.turn - s.return_speed * dt).max(0.0);
                return out;
            }
            Phase::Open | Phase::LockBroken => return out,
            Phase::Picking => {}
        }
        if torque && !self.torque {
            out.push(Event::Turning);
        }
        self.torque = torque;
        if !torque {
            self.stopped = false;
            self.turn = (self.turn - s.return_speed * dt).max(0.0);
            return out;
        }
        // FalloutNV.exe `LockPickMenu::DoIdle` @0x0078eb50 (fnv_decomp lockpickmenu.cpp).
        // State 3, turning: `m_8c += ms * 90 / 1000`, held at the allowed angle `m_90`;
        // there the lock opens at 90 degrees or stops (state 4 from the next frame on,
        // so the frame it stops in does not wear the pin).
        if !self.stopped {
            let limit = self.max_turn();
            if self.turn <= limit {
                self.turn = (self.turn + s.turn_speed * ratio * dt).min(limit);
            }
            if self.turn >= limit {
                if self.turn >= FULL_TURN {
                    self.phase = Phase::Open;
                    out.push(Event::Opened);
                    return out;
                }
                self.stopped = true;
                out.push(Event::Stopped { at: self.turn });
            }
            return out;
        }
        // State 4, against the stop: the pin strains [the owner: "applying torque while
        // not in the sweet spot, when the lock stops turning, will drain the health of
        // the pin"]: `m_94 -= seconds / fPickBreakSecs` when that setting is not 0, never
        // below 0, and the pin breaks at 0.
        if s.pin_seconds != 0.0 {
            self.health -= dt / s.pin_seconds;
        }
        self.health = self.health.max(0.0);
        if self.health <= 0.0 {
            self.health = 0.0;
            self.pins = (self.pins - 1).max(0);
            self.stopped = false;
            out.push(Event::PinBroke { left: self.pins });
            self.phase = if self.pins > 0 { Phase::PinBroken { since: 0.0 } } else { Phase::OutOfPins };
        }
        out
    }

    /// The chance to force this lock, 0 to 100.
    pub fn force_chance(&self) -> f32 {
        let base = force_chance(self.level, self.skill, &self.settings);
        // The tweak's bonus near the sweet spot [design: docs/design/tweaks.md].
        let near = (1.0 - (self.pin - self.sweet).abs() / 90.0).clamp(0.0, 1.0);
        if self.settings.force_near_bonus <= 0.0 || self.level == Level::RequiresKey {
            return base;
        }
        (base + self.settings.force_near_bonus * near).clamp(0.0, self.settings.force_max)
    }

    /// Force the lock with a roll in [0, 100): it opens when the roll is under the
    /// chance, else it breaks for good [documented: the help message]. The pin is NOT
    /// lost: FalloutNV.exe `LockPickMenu::DoClick` @0x00790330 (fnv_decomp
    /// lockpickmenu.cpp, case 9) counts the lock's break and closes the menu and takes no
    /// item (upstream took a pin). On success the original lets the lock turn to 90
    /// degrees by itself (`m_98`, `m_90 = 90`, state 3) and opens it through the one
    /// unlock path of `DoIdle`; here it is open at once, and [`opened`] is that path.
    /// Only with a pin in.
    pub fn force(&mut self, roll: f32) -> Option<bool> {
        if self.phase != Phase::Picking {
            return None;
        }
        if roll < self.force_chance() {
            self.turn = FULL_TURN;
            self.phase = Phase::Open;
            Some(true)
        } else if self.settings.force_spares_lock {
            // The tweak: only the pin breaks; the next goes in as after a snap [design: docs/design/tweaks.md].
            self.pins = (self.pins - 1).max(0);
            self.health = 0.0;
            self.turn = 0.0;
            self.phase = if self.pins > 0 { Phase::PinBroken { since: 0.0 } } else { Phase::OutOfPins };
            Some(false)
        } else {
            self.phase = Phase::LockBroken;
            Some(false)
        }
    }
}

/// Lockpicking's part of the game state, kept in the snapshot ([`crate::game::GameSnapshot`]
/// `locks`): the locks broken by forcing them, which stay broken (only their key opens them
/// [documented: the help message]), and whether the help message has been shown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Locks {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub broken: BTreeSet<FormId>,
    /// Broken locks whose Infiltrator try was spent too: broken again (§7 of
    /// perk-entry-points.md).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub retried: BTreeSet<FormId>,
    /// Locks whose XP was given: a lock gives it the first time it is opened in the menu
    /// only (the lock's own count `m_10`, FalloutNV.exe `LockPickMenu::DoIdle`
    /// @0x0078eb50). Vita adaptation; see [`opened`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rewarded: BTreeSet<FormId>,
    /// The help message ([`HELP_MESSAGE`]) has been shown: it comes the first time the menu
    /// opens only [hypothesis: "Auto Display" shows a help message once per game].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub help_shown: bool,
}

impl Locks {
    pub fn is_empty(&self) -> bool {
        self.broken.is_empty() && self.retried.is_empty() && self.rewarded.is_empty() && !self.help_shown
    }
}

/// The help message to show as the menu opens: its title and text the first time (and it
/// counts as shown from then on), else `None`. `None` too without the message record.
pub fn first_help(g: &mut Game) -> Option<(String, String)> {
    // The player's tweak: no first-time help [design: docs/design/tweaks.md].
    if g.locks.help_shown || g.tweaks.no_tutorials {
        return None;
    }
    let m = g.data.messages.get(&HELP_MESSAGE)?;
    let text = m.text.clone()?;
    g.locks.help_shown = true;
    Some((m.title.clone().unwrap_or_default(), text))
}

/// What activating a locked door or container offers the player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Opening {
    /// The menu opens.
    Pick { level: Level, skill: f32, pins: i32 },
    Refused(Refusal),
    /// Not locked (or no lock data).
    NotLocked,
}

/// The player's Lockpick skill (0 to 100).
pub fn skill(g: &mut Game) -> f32 {
    actor_value_capped(g, FormId::PLAYER_REF, crate::actor_values::LOCKPICK) as f32
}

/// The bobby pins the player carries.
pub fn pins(g: &mut Game) -> i32 {
    g.world.item_count(FormId::PLAYER_REF, BOBBY_PIN).unwrap_or(0)
}

/// What activating the locked `reference` does for a player of Lockpick `skill`. The key
/// is not looked for: activation opens a lock whose key the player carries before this
/// is asked (`fnv_sim::World::activate`, simulation.md §5).
pub fn opening(g: &mut Game, reference: FormId, skill: f32) -> Opening {
    let Some(lock) = g.world.lock_of(reference).filter(|l| l.locked) else { return Opening::NotLocked };
    let reference = g.world.lock_source(reference);
    let level = Level::of(lock.level);
    let n = pins(g);
    // Infiltrator's Ignore Broken Lock: one more try at a broken lock [documented: GECK
    // wiki Entry Point, "if the value is modified to be non-zero, another chance will be
    // granted"; observed: the perk, "can make one more attempt to pick a broken lock"].
    let broken = g.locks.broken.contains(&reference);
    let again = broken && !g.locks.retried.contains(&reference) && g.player_has_entry(crate::perks::IGNORE_BROKEN_LOCK);
    if again {
        tracing::info!("lockpick: {reference} is broken; Ignore Broken Lock (Infiltrator) gives one more try");
    }
    // The player's tweak: a lock well under the skill opens at once [design: docs/design/tweaks.md]; the door or
    // container is then used with the next press.
    if g.tweaks.skip_easy_locks && !broken && level.required_skill().is_some_and(|n| skill >= n + g.tweaks.skip_lock_margin) {
        tracing::info!("lockpick: {reference} opened without the game (Lockpick {skill}, tweak)");
        opened(g, reference, level, true);
        return Opening::NotLocked;
    }
    // The player's tweak: the skill is not asked for (the lock itself plays as before) [design: docs/design/tweaks.md].
    let asked = if g.tweaks.pick_locks_without_skill { skill.max(100.0) } else { skill };
    match may_pick(level, asked, n, broken && !again) {
        Ok(()) => Opening::Pick { level, skill, pins: n },
        Err(r) => Opening::Refused(r),
    }
}

/// Take a broken pin out of the player's inventory.
pub fn pin_broke(g: &mut Game) {
    let _ = g.world.remove_item(FormId::PLAYER_REF, BOBBY_PIN, 1);
}

/// The XP for picking a lock of `level` [documented: GECK wiki Experience Settings,
/// `iXPRewardPickLock<class>` with defaults 20 to 60; observed: FalloutNV.esm sets the
/// same five values].
pub fn xp(g: &Game, level: Level) -> f64 {
    let Some(&(name, default)) = Level::XP_SETTINGS.get(level.index()) else { return 0.0 };
    crate::combat::setting(g, name, default)
}

/// The lock opened: it is unlocked for good [observed: a lock opened with its key stays
/// unlocked, simulation.md §5; hypothesis: the same for a picked or forced lock] and the
/// player gets the XP. Returns the owner of the lock, whose lock it was a crime to pick
/// (the crime itself is not built).
///
/// A picked and a forced lock open through the same code in the original (a successful
/// Force Lock only lets the lock turn to 90 degrees by itself): FalloutNV.exe
/// `LockPickMenu::DoIdle` @0x0078eb50, state 3 at 90 degrees (fnv_decomp lockpickmenu.cpp)
/// counts the misc statistic (`IncrementMiscStat(4)`), gives the level's XP if the lock's
/// own count `m_10` is 0 and raises that count, then unlocks. So `picked` no longer
/// decides anything (upstream: statistic and XP only when picked, and XP every time),
/// and a lock gives its XP once ([`Locks::rewarded`]).
pub fn opened(g: &mut Game, reference: FormId, level: Level, picked: bool) -> Option<FormId> {
    let _ = picked;
    let _ = g.world.unlock(reference);
    g.count_stat(crate::misc_stats::LOCKS_PICKED, 1.0);
    // The count belongs to the applicable lock, as the broken state does.
    let lock = g.world.lock_source(reference);
    if g.locks.rewarded.insert(lock) {
        let x = xp(g, level);
        crate::experience::award(g, crate::experience::Source::PickLock, x);
    }
    owner(g, reference)
}

/// Forcing failed: the lock is broken for good; GetLocked reads 2 and GetIsLockBroken 1
/// [documented: GECK wiki GetLocked, GetIsLockBroken]. The pin stays: FalloutNV.exe
/// `LockPickMenu::DoClick` @0x00790330 (fnv_decomp lockpickmenu.cpp, case 9) raises the
/// lock's break count and removes no item (upstream took a bobby pin here).
pub fn broke(g: &mut Game, reference: FormId) {
    // Broken/second-try state belongs to the applicable lock [hypothesis, #2538].
    let reference = g.world.lock_source(reference);
    // Broken again on Infiltrator's try: that try is spent.
    if !g.locks.broken.insert(reference) {
        g.locks.retried.insert(reference);
    }
}

/// Who owns a door or container: its own owner (XOWN), else its cell's (its record's, or
/// SetCellOwnership's) [documented: GECK wiki ownership of references and cells;
/// `crate::crime::Game::ownership`].
pub fn owner(g: &Game, reference: FormId) -> Option<FormId> {
    g.ownership(reference).map(|o| o.owner)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape tests' settings: a meter 180 units wide, so a unit is a degree, with
    /// upstream's sizes (sweet spots of 30 to 5, widening 1% a point, areas reaching 45)
    /// in place of the game's. The tests written against upstream's defaults keep their
    /// numbers with it; the game's own sizes are tested with [`real`].
    fn s() -> Settings {
        Settings {
            sweet: [30.0, 20.0, 12.0, 8.0, 5.0],
            sweet_max: [30.0, 20.0, 12.0, 8.0, 5.0],
            widen_per_point: 0.01,
            concentric: 45.0,
            concentric_max: 45.0,
            meter_width: 180.0,
            ..Settings::default()
        }
    }

    /// The game's settings on the Vita's screen.
    fn real() -> Settings {
        Settings::default()
    }

    const LEVELS: [Level; 5] = [Level::VeryEasy, Level::Easy, Level::Average, Level::Hard, Level::VeryHard];

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// LockPickMenu::CreateSweetSpot @0x00791000 with the game's settings
    /// (iSweetSpotLengthMin/Max 400, 200, 100, 50, 25; iConcentricLengthMin/Max 200):
    /// the same lengths for every skill, as Min equals Max.
    #[test]
    fn the_games_lengths_for_every_level_and_skill() {
        let st = real();
        for (level, pick) in LEVELS.into_iter().zip([400, 200, 100, 50, 25]) {
            for skill in 0..=100 {
                assert_eq!(lengths(level, skill as f32, &st), (pick, 200), "{level:?} {skill}");
            }
        }
        // Half the length is an integer division: 12 units of 25 for a Very Hard lock.
        let unit = 180.0 / METER_WIDTH;
        for (level, half) in LEVELS.into_iter().zip([200.0, 100.0, 50.0, 25.0, 12.0]) {
            assert!(near(sweet_half_width(level, 100.0, &st), half * unit), "{level:?}");
        }
    }

    /// The meter: the screen's width (`w / h * 960`, or 1280 when not wide) less four
    /// times the safe zone of 15. InterfaceManager::GetScreenWidth @0x00715d40,
    /// lockpick_menu.xml LPM_MainRect and LPM_DetectMeter.
    #[test]
    fn the_meter_is_the_screen_less_the_safe_zones() {
        assert_eq!(meter_width(1280.0, 960.0), 1220.0);
        assert!(near(meter_width(1280.0, 720.0), 1646.6667));
        assert!(near(meter_width(960.0, 544.0), 1634.1177));
        assert_eq!(meter_width(960.0, 544.0), METER_WIDTH);
        assert_eq!(meter_width(600.0, 800.0), 1220.0);
        assert_eq!(real().meter_width, METER_WIDTH);
    }

    /// Lockpick 25 on a Very Easy lock, the random place 0.5, on the Vita's meter
    /// (1634.1177 units, 0.110151 degrees a unit). CreateSweetSpot @0x00791000:
    /// t = 25 / 50 = 0.5 (no effect), pick 400, driver 200, m_88 = 400 units = 44.0605
    /// degrees, middle 817.0588 units = 90 degrees, the sweet spot's area from unit 617:
    /// half width 200.0588 units = 22.0367 degrees, each next area 40 units = 4.4060
    /// degrees wider on each side.
    #[test]
    fn skill_25_on_a_very_easy_lock() {
        let mut p = Picking::new(Level::VeryEasy, 25.0, 3, 0.5, real());
        assert!(near(p.sweet, 90.0), "{}", p.sweet);
        assert!(near(p.half, 22.0367), "{}", p.half);
        assert!(near(p.ring_step, 4.4060), "{}", p.ring_step);
        assert!(near(p.reach, 44.0605), "{}", p.reach);
        assert!(near(sweet_half_width(Level::VeryEasy, 25.0, &real()), 22.0302));
        // RotateLockpick @0x007908f0: areas' edges at 22.037, 26.443, 30.849, 35.255,
        // 39.661 degrees; outside from 44.0605.
        for (off, want) in [(0.0, 90.0), (22.0, 90.0), (22.1, 75.0), (28.0, 60.0), (33.0, 45.0), (37.0, 30.0), (42.0, 15.0)] {
            p.pin = p.sweet - off;
            assert_eq!(p.max_turn(), want, "{off}");
        }
        // The straight line outside: 15 * (44.0605 + 70 - 180) / (2 * 44.0605 - 180).
        p.pin = p.sweet + 70.0;
        assert!(near(p.max_turn(), 15.0 * (44.0605 + 70.0 - 180.0) / (88.121 - 180.0)), "{}", p.max_turn());
        // The random place 0: the middle is moved in to m_88, a whole unit, so the
        // sweet spot is exactly 200 units to each side.
        let p = Picking::new(Level::VeryEasy, 25.0, 3, 0.0, real());
        assert!(near(p.sweet, 44.0605) && near(p.half, 22.0302), "{} {}", p.sweet, p.half);
        // On a 4:3 screen (meter 1220): 200 units are 29.5082 degrees, m_88 59.0164.
        let p = Picking::new(Level::VeryEasy, 25.0, 3, 0.5, Settings { meter_width: 1220.0, ..real() });
        assert!(near(p.sweet, 90.0) && near(p.half, 29.5082) && near(p.reach, 59.0164), "{} {} {}", p.sweet, p.half, p.reach);
    }

    /// Lockpick 50 on an Average lock. CreateSweetSpot @0x00791000: t = 0, pick 100,
    /// driver 200, m_88 = 250 units = 27.5378 degrees; with the random place 0.5 the
    /// middle is 817.0588 units and the half width 50.0588 units = 5.5140 degrees; with
    /// 0.3 the middle is 490.2353 units = 54 degrees, half width 50.2353 = 5.5335.
    #[test]
    fn skill_50_on_an_average_lock() {
        let mut p = Picking::new(Level::Average, 50.0, 3, 0.5, real());
        assert!(near(p.sweet, 90.0) && near(p.half, 5.5140) && near(p.reach, 27.5378), "{} {} {}", p.sweet, p.half, p.reach);
        assert!(near(sweet_half_width(Level::Average, 50.0, &real()), 5.5076));
        // Areas' edges at 5.514, 9.920, 14.326, 18.732, 23.138 degrees; outside from
        // 27.5378 (RotateLockpick @0x007908f0).
        for (off, want) in [(5.0, 90.0), (5.6, 75.0), (9.8, 75.0), (12.0, 60.0), (16.0, 45.0), (20.0, 30.0), (25.0, 15.0)] {
            assert!(p.set_pin(p.sweet + off));
            assert_eq!(p.max_turn(), want, "{off}");
            assert_eq!(p.in_sweet_spot(), want == 90.0);
            p.set_pin(p.sweet);
        }
        p.pin = p.sweet + 60.0;
        assert!(near(p.max_turn(), 15.0 * (27.5378 + 60.0 - 180.0) / (55.0756 - 180.0)), "{}", p.max_turn());
        let p = Picking::new(Level::Average, 50.0, 3, 0.3, real());
        assert!(near(p.sweet, 54.0) && near(p.half, 5.5335), "{} {}", p.sweet, p.half);
        // 4:3: 50 units are 7.3770 degrees, m_88 36.8852.
        let p = Picking::new(Level::Average, 50.0, 3, 0.5, Settings { meter_width: 1220.0, ..real() });
        assert!(near(p.half, 7.3770) && near(p.reach, 36.8852), "{} {}", p.half, p.reach);
        // Force Lock: 50 - 50 + 10 (GetForceLockChance @0x00648d30).
        assert_eq!(p.force_chance(), 10.0);
    }

    /// Lockpick 100 on a Very Hard lock. CreateSweetSpot @0x00791000: the range is
    /// 255 - 100, t = 0, pick 25, half of it 12 units (integer division), driver 200,
    /// m_88 = 212 units = 23.3521 degrees; with the random place 0.5 the half width is
    /// 12.0588 units = 1.3283 degrees; with 1.0 the middle is moved in to 1422.1177
    /// units = 156.6479 degrees and the half width is 12.1177 units = 1.3348 degrees.
    #[test]
    fn skill_100_on_a_very_hard_lock() {
        let mut p = Picking::new(Level::VeryHard, 100.0, 3, 0.5, real());
        assert_eq!(lengths(Level::VeryHard, 100.0, &real()), (25, 200));
        assert!(near(p.sweet, 90.0) && near(p.half, 1.3283) && near(p.reach, 23.3521), "{} {} {}", p.sweet, p.half, p.reach);
        assert!(near(sweet_half_width(Level::VeryHard, 100.0, &real()), 1.3218));
        // Areas' edges at 1.328, 5.734, 10.140, 14.546, 18.952 degrees.
        for (off, want) in [(1.3, 90.0), (1.4, 75.0), (6.0, 60.0), (11.0, 45.0), (15.0, 30.0), (20.0, 15.0)] {
            p.pin = p.sweet + off;
            assert_eq!(p.max_turn(), want, "{off}");
        }
        let p = Picking::new(Level::VeryHard, 100.0, 3, 1.0, real());
        assert!(near(p.sweet, 156.6479) && near(p.half, 1.3348), "{} {}", p.sweet, p.half);
        // 4:3: 12 units are 1.7705 degrees, m_88 31.2787.
        let p = Picking::new(Level::VeryHard, 100.0, 3, 0.5, Settings { meter_width: 1220.0, ..real() });
        assert!(near(p.half, 1.7705) && near(p.reach, 31.2787), "{} {}", p.half, p.reach);
        // Force Lock: 100 - 100 + 10; a new pin has 1 + 100 * 0.01 of health.
        assert_eq!(p.force_chance(), 10.0);
        assert_eq!(p.health, 2.0);
    }

    /// Were Max above Min, skill would widen the sweet spot over twice the level's
    /// range: `t = clamp((skill - level) / (2 * range), 0, 1)`, `(int)(min + (max - min)
    /// * t)`, CreateSweetSpot @0x00791000.
    #[test]
    fn between_min_and_max_by_skill_over_twice_the_range() {
        let st = Settings { sweet_max: [500.0, 200.0, 125.0, 50.0, 125.0], concentric_max: 300.0, ..real() };
        // Very Easy (0 to 25): t = 25 / 50.
        assert_eq!(lengths(Level::VeryEasy, 0.0, &st), (400, 200));
        assert_eq!(lengths(Level::VeryEasy, 25.0, &st), (450, 250));
        assert_eq!(lengths(Level::VeryEasy, 50.0, &st), (500, 300));
        assert_eq!(lengths(Level::VeryEasy, 100.0, &st), (500, 300));
        // Average (50 to 75): below the level t is 0; at 51 t = 0.02, 100.5 cut to 100.
        assert_eq!(lengths(Level::Average, 30.0, &st), (100, 200));
        assert_eq!(lengths(Level::Average, 51.0, &st), (100, 202));
        assert_eq!(lengths(Level::Average, 75.0, &st).0, 112);
        assert_eq!(lengths(Level::Average, 100.0, &st), (125, 300));
        // Very Hard (100 to 255): t = 0 at 100, whatever Max is.
        assert_eq!(lengths(Level::VeryHard, 100.0, &st), (25, 200));
        // Only whole points of skill count (`GetActorValueAsInteger`).
        assert_eq!(lengths(Level::VeryEasy, 25.9, &st), (450, 250));
    }

    #[test]
    fn levels_and_skills() {
        assert_eq!(Level::of(0), Level::VeryEasy);
        assert_eq!(Level::of(25), Level::Easy);
        assert_eq!(Level::of(50), Level::Average);
        assert_eq!(Level::of(75), Level::Hard);
        assert_eq!(Level::of(100), Level::VeryHard);
        assert_eq!(Level::of(255), Level::RequiresKey);
        assert_eq!(Level::Hard.required_skill(), Some(75.0));
        assert_eq!(Level::RequiresKey.required_skill(), None);
        assert_eq!(may_pick(Level::Easy, 30.0, 7, false), Ok(()));
        assert_eq!(may_pick(Level::Average, 30.0, 7, false), Err(Refusal::Skill { needed: 50.0 }));
        assert_eq!(may_pick(Level::Easy, 30.0, 0, false), Err(Refusal::NoPins));
        assert_eq!(may_pick(Level::RequiresKey, 100.0, 7, false), Err(Refusal::RequiresKey));
        assert_eq!(may_pick(Level::VeryEasy, 100.0, 7, true), Err(Refusal::Broken));
    }

    #[test]
    fn harder_locks_have_smaller_sweet_spots_and_skill_widens_them() {
        let w: Vec<f32> = [Level::VeryEasy, Level::Easy, Level::Average, Level::Hard, Level::VeryHard]
            .iter()
            .map(|&l| sweet_half_width(l, l.required_skill().unwrap(), &s()))
            .collect();
        assert!(w.windows(2).all(|p| p[0] > p[1]), "{w:?}");
        assert_eq!(sweet_half_width(Level::Easy, 25.0, &s()), 10.0);
        // 50 points above an Easy lock: one and a half times as wide.
        assert_eq!(sweet_half_width(Level::Easy, 75.0, &s()), 15.0);
    }

    #[test]
    fn the_lock_turns_further_the_nearer_the_pin() {
        let st = s();
        assert_eq!(max_turn(0.0, 10.0, &st), FULL_TURN);
        // Was FULL_TURN: an area's own edge belongs to the next area (`x9 < a3`),
        // LockPickMenu::RotateLockpick @0x007908f0; the second area gives 75 degrees.
        assert_eq!(max_turn(-10.0, 10.0, &st), 75.0);
        assert_eq!(max_turn(-9.99, 10.0, &st), FULL_TURN);
        let near = max_turn(15.0, 10.0, &st);
        let far = max_turn(40.0, 10.0, &st);
        assert!(near < FULL_TURN && far < near, "{near} {far}");
        // Was `st.play` (3 degrees) beyond the ring: the original has no least turn, and
        // outside the six areas (here from 55 degrees) the turn falls from 15 to 0 at the
        // far end, `15 * (reach + d - 180) / (2 * reach - 180)` = 15 * 25 / 70,
        // RotateLockpick @0x007908f0.
        assert_eq!(st.play, 0.0);
        assert!((max_turn(100.0, 10.0, &st) - 15.0 * 25.0 / 70.0).abs() < 1e-4);
        // Halfway across the ring: half a turn. Still 45, now as the fourth of the six
        // areas (28 to 37 degrees off), `(1 - 3/6) * 90`, RotateLockpick @0x007908f0.
        assert!((max_turn(10.0 + 22.5, 10.0, &st) - 45.0).abs() < 1e-4);
    }

    /// The six areas of LockPickMenu::CreateSweetSpot @0x00791000 (each a fifth of the
    /// concentric length wider on each side: here edges at 10, 19, 28, 37, 46 and 55
    /// degrees) and their turns `(1 - i/6) * 90`, then the ramp from 15 to 0 outside
    /// them, LockPickMenu::RotateLockpick @0x007908f0.
    #[test]
    fn six_areas_then_a_ramp_from_fifteen_degrees() {
        let st = s();
        assert_eq!(RING_TURNS, [90.0, 75.0, 60.0, 45.0, 30.0, 15.0]);
        for (d, want) in [(5.0, 90.0), (12.0, 75.0), (20.0, 60.0), (30.0, 45.0), (40.0, 30.0), (50.0, 15.0)] {
            assert_eq!(max_turn(d, 10.0, &st), want, "{d}");
            assert_eq!(max_turn(-d, 10.0, &st), want, "-{d}");
        }
        // Edges: 19 is the third area's, 54.9 still the sixth's.
        assert_eq!(max_turn(19.0, 10.0, &st), 60.0);
        assert_eq!(max_turn(54.9, 10.0, &st), 15.0);
        // Outside: 15 at the outmost edge (55), 0 at the far end (180 - 55 = 125), in a
        // straight line between (halfway, 90: 7.5), never below 0.
        assert!((max_turn(55.0, 10.0, &st) - OUTSIDE_TURN).abs() < 1e-4);
        assert!((max_turn(90.0, 10.0, &st) - 7.5).abs() < 1e-4);
        assert!(max_turn(125.0, 10.0, &st).abs() < 1e-4);
        assert_eq!(max_turn(170.0, 10.0, &st), 0.0);
    }

    /// LockPickMenu::DoIdle @0x0078eb50: the lock turns 90 degrees a second under torque
    /// (state 3) and back (state 2), `ms * 90 / 1000`; the frame the lock stops in does
    /// not wear the pin, then it loses `dt / fPickBreakSecs` (1.0) a frame (state 4).
    #[test]
    fn ninety_degrees_a_second_and_a_second_of_strain() {
        let mut p = Picking::new(Level::Easy, 25.0, 2, 0.5, s());
        assert_eq!((p.settings.turn_speed, p.settings.return_speed, p.settings.pin_seconds), (90.0, 90.0, 1.0));
        // The pin starts on the middle (90 degrees).
        assert_eq!(p.pin, p.sweet);
        p.step(0.25, true);
        assert_eq!(p.turn, 22.5);
        p.step(0.125, false);
        assert_eq!(p.turn, 11.25);
        p.step(1.0, false);
        assert_eq!(p.turn, 0.0);
        // 40 degrees off: the fifth area, 30 degrees. It stops there without wear.
        assert!(p.set_pin(p.sweet + 40.0));
        let ev = p.step(0.5, true);
        assert_eq!(ev, [Event::Turning, Event::Stopped { at: 30.0 }]);
        // Was PIN_HEALTH (1.0): a new pin has `1.0 + skill * fLockpickBonusHealth` =
        // 1 + 25 * 0.01, LockPickMenu::LockPickMenu @0x0078d930 (the setting's default
        // 0.01, FalloutNV.exe .rdata @0x01013ea4).
        assert_eq!((p.turn, p.health), (30.0, 1.25));
        // A quarter of a second of strain: a quarter of a pin's plain health.
        assert!(p.step(0.25, true).is_empty());
        assert_eq!(p.health, 1.0);
        // The rest (was 0.75 s, now the whole second that is left): it breaks, and the
        // lock stays turned while it does.
        assert!(p.step(0.75, true).is_empty());
        assert_eq!(p.step(0.25, true), [Event::PinBroke { left: 1 }]);
        assert_eq!((p.health, p.turn), (0.0, 30.0));
        // The next pin: the `Left` clip, then 1.0 s (states 5 and 6); the lock is back at
        // rest as it goes in.
        assert_eq!(p.settings.new_pin_seconds, PIN_BREAK_CLIP_SECONDS + 1.0);
        assert!(p.step(1.46, false).is_empty());
        assert_eq!(p.step(0.02, false), [Event::NewPin]);
        // Was PIN_HEALTH: the next pin has the skill's bonus too (DoIdle state 6).
        assert_eq!((p.phase, p.turn, p.health), (Phase::Picking, 0.0, 1.25));
    }

    #[test]
    fn the_tweak_adds_to_force_lock_near_the_sweet_spot() {
        // Lockpick 30 on an Easy lock: 15% plain; with a 40% bonus, 55% on the middle,
        // 35% 45 degrees off, 15% at 90 and beyond.
        let settings = Settings { force_near_bonus: 40.0, ..s() };
        let mut p = Picking::new(Level::Easy, 30.0, 3, 0.5, settings);
        let middle = p.sweet;
        for (off, want) in [(0.0, 55.0), (45.0, 35.0), (90.0, 15.0)] {
            p.pin = middle + off;
            assert!((p.force_chance() - want).abs() < 1e-3, "{off}: {}", p.force_chance());
        }
        assert_eq!(Picking::new(Level::Easy, 30.0, 3, 0.5, s()).force_chance(), 15.0);
    }

    #[test]
    fn the_tweak_keeps_the_lock_when_forcing_fails() {
        let mut p = Picking::new(Level::Easy, 30.0, 2, 0.5, Settings { force_spares_lock: true, ..s() });
        assert_eq!(p.force(99.0), Some(false));
        assert!(matches!(p.phase, Phase::PinBroken { .. }), "{:?}", p.phase);
        assert_eq!(p.pins, 1);
        let mut q = Picking::new(Level::Easy, 30.0, 2, 0.5, s());
        assert_eq!(q.force(99.0), Some(false));
        assert_eq!(q.phase, Phase::LockBroken);
        // Without the tweak the pin is kept: LockPickMenu::DoClick @0x00790330, case 9.
        assert_eq!(q.pins, 2);
    }

    #[test]
    fn force_chance_fits_the_screenshot() {
        // GamePlayFormulas::GetForceLockChance @0x00648d30:
        // max(min(skill - level + (int)fLockSkillBase, 100), 0), with fLockSkillBase 10.0
        // (the setting's default, FalloutNV.exe .rdata @0x01017b78; no GMST in
        // FalloutNV.esm). The screenshot's value: 30 - 25 + 10.
        assert_eq!(LOCK_SKILL_BASE, 10.0);
        assert_eq!(force_chance(Level::Easy, 30.0, &s()), 15.0);
        // The same with the game's settings, and the three cases of the sweet-spot
        // tests: 25 - 0 + 10, 50 - 50 + 10, 100 - 100 + 10.
        assert_eq!(force_chance(Level::Easy, 30.0, &real()), 15.0);
        assert_eq!(force_chance(Level::VeryEasy, 25.0, &real()), 35.0);
        assert_eq!(force_chance(Level::Average, 50.0, &real()), 10.0);
        assert_eq!(force_chance(Level::VeryHard, 100.0, &real()), 10.0);
        // 90 points over a Very Easy lock reach the cap; 91 stay there.
        assert_eq!(force_chance(Level::VeryEasy, 90.0, &real()), 100.0);
        assert_eq!(force_chance(Level::VeryEasy, 91.0, &real()), 100.0);
        assert_eq!(force_chance(Level::VeryEasy, 89.0, &real()), 99.0);
        // Was 0 (3% a point above the level): at the level's own skill the base is left.
        assert_eq!(force_chance(Level::Easy, 25.0, &s()), 10.0);
        // Was 95 (upstream's cap): the original's cap is 100.
        assert_eq!(force_chance(Level::VeryEasy, 100.0, &s()), 100.0);
        assert_eq!(force_chance(Level::RequiresKey, 100.0, &s()), 0.0);
        // Never below 0, and only whole points of skill count (integer arithmetic).
        assert_eq!(force_chance(Level::Hard, 60.0, &s()), 0.0);
        assert_eq!(force_chance(Level::Easy, 30.9, &s()), 15.0);
    }

    fn run(p: &mut Picking, secs: f32, torque: bool) -> Vec<Event> {
        let mut out = Vec::new();
        let dt = 1.0 / 60.0;
        let mut t = 0.0;
        while t < secs {
            out.extend(p.step(dt, torque));
            t += dt;
        }
        out
    }

    /// Run until an event `stop` says so (or `secs` are up).
    fn run_until(p: &mut Picking, secs: f32, torque: bool, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
        let mut out = Vec::new();
        let dt = 1.0 / 60.0;
        let mut t = 0.0;
        while t < secs {
            let ev = p.step(dt, torque);
            let done = ev.iter().any(&stop);
            out.extend(ev);
            if done {
                break;
            }
            t += dt;
        }
        out
    }

    #[test]
    fn in_the_sweet_spot_the_lock_opens() {
        let mut p = Picking::new(Level::Easy, 30.0, 3, 0.5, s());
        assert_eq!(p.pin, 90.0);
        assert!(p.set_pin(p.sweet + p.half * 0.5));
        assert!(p.in_sweet_spot());
        // Was 1.0 s: at 90 degrees a second (LockPickMenu::DoIdle @0x0078eb50) the full
        // turn takes the whole second, so the run is given some frames more.
        let ev = run(&mut p, 1.2, true);
        assert_eq!(ev.first(), Some(&Event::Turning));
        assert!(ev.contains(&Event::Opened));
        assert_eq!(p.phase, Phase::Open);
        assert_eq!(p.turn, FULL_TURN);
        // Was PIN_HEALTH, then 1.1 (upstream's bonus for 5 points above an Easy lock): a
        // new pin has `1 + skill * fLockpickBonusHealth` = 1 + 30 * 0.01,
        // LockPickMenu::LockPickMenu @0x0078d930 (0.01: FalloutNV.exe .rdata
        // @0x01013ea4); unworn.
        assert_eq!(p.health, pin_health(Level::Easy, 30.0, &s()));
        assert!((p.health - 1.3).abs() < 1e-6);
        assert_eq!(p.pins, 3);
    }

    #[test]
    fn off_the_spot_the_lock_stops_and_the_pin_wears_and_breaks() {
        let mut p = Picking::new(Level::Easy, 25.0, 2, 0.0, s());
        // The sweet spot lies as far left as its six areas allow (its middle at 55
        // degrees, LockPickMenu::CreateSweetSpot @0x00791000; was 10, the sweet spot
        // alone against the end); the pin goes 30 degrees past its edge: the fifth area,
        // 30 degrees of turn (LockPickMenu::RotateLockpick @0x007908f0).
        assert_eq!(p.sweet, 55.0);
        p.set_pin(p.sweet + p.half + 30.0);
        assert_eq!(p.max_turn(), 30.0);
        let limit = p.max_turn();
        assert!(limit > 0.0 && limit < FULL_TURN);
        let ev = run(&mut p, 0.6, true);
        assert!(ev.iter().any(|e| matches!(e, Event::Stopped { .. })), "{ev:?}");
        assert!((p.turn - limit).abs() < 1e-3);
        // Was `< PIN_HEALTH`: worn, from the 1.25 a pin has at Lockpick 25 (1 + 25 *
        // 0.01, LockPickMenu::LockPickMenu @0x0078d930), and by what the strain since
        // the stop took (`dt / fPickBreakSecs`, DoIdle @0x0078eb50 state 4): about 0.27.
        assert!(p.health < 1.25 - 0.2 && p.health > 1.25 - 0.3, "{}", p.health);
        // The pin cannot move while the lock is turned.
        assert!(!p.set_pin(10.0));
        // Let go: the lock springs back and the pin keeps its wear.
        let worn = p.health;
        run(&mut p, 0.5, false);
        assert_eq!(p.turn, 0.0);
        assert_eq!(p.health, worn);
        // Strain it to breaking: one pin left, a new one goes in after a while.
        let ev = run_until(&mut p, 2.0, true, |e| matches!(e, Event::PinBroke { .. }));
        assert!(ev.contains(&Event::PinBroke { left: 1 }), "{ev:?}");
        assert!(matches!(p.phase, Phase::PinBroken { .. }));
        // Not before its time, even with torque held. The time is now the `Left` clip
        // and 1.0 s (1.47 s, LockPickMenu::DoIdle @0x0078eb50 states 5 and 6; was 1.45):
        // not after 0.5 s, in after 1.5 s.
        let ev = run(&mut p, 0.5, true);
        assert!(!ev.contains(&Event::NewPin));
        let ev = run(&mut p, 1.0, false);
        assert!(ev.contains(&Event::NewPin));
        // Was PIN_HEALTH: 1 + 25 * 0.01 (DoIdle @0x0078eb50 state 6).
        assert_eq!((p.phase, p.health, p.pins), (Phase::Picking, 1.25, 1));
        // The last pin breaks: out of pins.
        p.set_pin(p.sweet + p.half + 30.0);
        let ev = run(&mut p, 3.0, true);
        assert!(ev.contains(&Event::PinBroke { left: 0 }));
        assert_eq!(p.phase, Phase::OutOfPins);
    }

    #[test]
    fn skill_makes_pins_last_longer() {
        assert!(pin_seconds(Level::Easy, 75.0, &s()) > pin_seconds(Level::Easy, 25.0, &s()));
        // Were 1.0, 2.0 and 2.0 (upstream's 0.02 s a point above the lock's skill): the
        // original's health is `1 + skill * fLockpickBonusHealth` (0.01, FalloutNV.exe
        // .rdata @0x01013ea4) for the skill itself, whatever the lock, worn at
        // 1 / fPickBreakSecs a second: LockPickMenu::LockPickMenu @0x0078d930 and
        // DoIdle @0x0078eb50 (states 4 and 6).
        assert_eq!(pin_seconds(Level::Easy, 25.0, &s()), 1.25);
        assert_eq!(pin_seconds(Level::Easy, 75.0, &s()), 1.75);
        assert_eq!(pin_health(Level::Easy, 75.0, &s()), 1.75);
        assert_eq!(pin_health(Level::VeryEasy, 75.0, &s()), 1.75);
        assert_eq!(pin_health(Level::VeryEasy, 0.0, &s()), PIN_HEALTH);
        assert_eq!(pin_health(Level::VeryHard, 100.0, &s()), 2.0);
        assert_eq!(pin_health(Level::Easy, 50.9, &s()), 1.5);
        // Upstream's own bonus still works when set: 0.02 s a point above the lock.
        assert!((pin_seconds(Level::Easy, 75.0, &Settings { pin_seconds_per_point: 0.02, ..s() }) - 2.75).abs() < 1e-6);
        // fPickBreakSecs 0: no wear there. Was PIN_HEALTH: the original gives the
        // health its bonus all the same (`m_94 = 1.0 + m_78 * bonus`).
        assert_eq!(pin_health(Level::Easy, 75.0, &Settings { pin_seconds: 0.0, ..s() }), 1.75);
    }

    #[test]
    fn the_sweet_spot_lies_on_the_half_circle() {
        for spot in [0.0, 0.3, 1.0] {
            let p = Picking::new(Level::VeryEasy, 100.0, 1, spot, s());
            assert!(p.sweet - p.half >= -1e-4 && p.sweet + p.half <= PIN_RANGE + 1e-4, "{spot}: {} ± {}", p.sweet, p.half);
            // All six areas do (`m_84` kept in `m_88 ..= width - m_88`),
            // LockPickMenu::CreateSweetSpot @0x00791000.
            let reach = p.half + p.settings.concentric;
            assert!(p.sweet - reach >= -1e-4 && p.sweet + reach <= PIN_RANGE + 1e-4, "{spot}: {} ± {reach}", p.sweet);
        }
        // The random place is taken as it is where it fits (0.3 of 180 = 54 would not:
        // moved in to 75), not spread over the allowed part.
        assert_eq!(Picking::new(Level::VeryEasy, 100.0, 1, 0.3, s()).sweet, 75.0);
        assert!((Picking::new(Level::VeryHard, 100.0, 1, 0.3, s()).sweet - 54.0).abs() < 1e-4);
    }

    #[test]
    fn broken_locks_and_the_help_are_kept_in_the_snapshot_form() {
        let mut l = Locks::default();
        assert!(l.is_empty());
        assert_eq!(serde_json::to_string(&l).unwrap(), "{}");
        l.broken.insert(FormId(0x0010_B2D4));
        // The locks whose XP was given (LockPickMenu::DoIdle @0x0078eb50, the lock's
        // count `m_10`) are kept too.
        l.rewarded.insert(FormId(0x0010_B2D5));
        l.help_shown = true;
        let back: Locks = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        assert!(!back.is_empty());
    }

    #[test]
    fn forcing_opens_or_breaks() {
        let mut p = Picking::new(Level::Easy, 30.0, 2, 0.5, s());
        assert_eq!(p.force(14.9), Some(true));
        assert_eq!(p.phase, Phase::Open);
        let mut p = Picking::new(Level::Easy, 30.0, 2, 0.5, s());
        assert_eq!(p.force(15.0), Some(false));
        // Was 1 pin left: a failed Force Lock breaks the lock and takes no bobby pin,
        // LockPickMenu::DoClick @0x00790330 (case 9: break count, message, close).
        assert_eq!((p.phase, p.pins), (Phase::LockBroken, 2));
        assert_eq!(p.force(0.0), None);
    }
}

#[cfg(test)]
mod analog_torque_tests {
    use super::*;
    /// DoIdle @0x0078eb50: the lock turns at 90 * ratio degrees a second.
    #[test]
    fn half_torque_turns_the_lock_at_half_speed() {
        let full = |ratio: f32| {
            let mut p = Picking::new(Level::Easy, 100.0, 3, 0.5, Settings::default());
            assert_eq!(p.pin, p.sweet);
            p.step_ratio(0.25, ratio);
            p.turn
        };
        let (a, b) = (full(1.0), full(0.5));
        assert!(a > 0.0 && (b * 2.0 - a).abs() < 1e-4, "full {a}, half {b}");
        assert_eq!(full(0.0), 0.0);
        assert_eq!(full(f32::NAN), 0.0);
    }
}
