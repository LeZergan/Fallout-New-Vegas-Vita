//! What a gunman does between its shots, as the original's combat procedures do it: it keeps
//! the weapon's optimal range, dodges left and right, and fires from behind cover. Ported
//! from the decompiled game (`@fnv` addresses; fnv_decomp `src/fallout/ai/combat/`). The
//! constants marked 0x010… are the values the original's code reads.
//!
//! `Fighter::step` says where to go and whether to hold fire; `crate::combat` walks it there
//! and shoots. Not ported: the planner that weighs procedures against each other
//! (CombatPlanner), combat groups, the threat map; where they decided, the choice here is
//! marked [engine choice].

use glam::{Vec2, Vec3};

/// CombatProcedureEngageTarget::Update (@fnv 0x009d3b80): the first dodge comes after
/// RandRange(0.1, 0.5) s and each later one after RandRange(2.0, 5.0) s, to the left or the
/// right, unless RandChance(0.25); it is RandRange(64, 192) long, at least 24.
const DODGE_FIRST: (f32, f32) = (0.1, 0.5);
const DODGE_EVERY: (f32, f32) = (2.0, 5.0);
const DODGE_STAY_CHANCE: f32 = 0.25;
const DODGE_LENGTH: (f32, f32) = (64.0, 192.0);
const DODGE_MIN: f32 = 24.0;
/// CombatState::FindBestDodgeLocation (@fnv 0x0099e190): the last direction is kept while it
/// is valid and under 10 s old; a way is clear with the attacker's radius plus 8 to spare.
const DODGE_KEEP: f32 = 10.0;
const CLEARANCE: f32 = 22.0 + 8.0;
/// A spot counts as reached this near: the path's goal radius (16) and the walker's own.
pub const ARRIVED: f32 = 32.0;
/// Standing on the spot itself.
const THERE: f32 = 8.0;
/// Walks that take longer than this are given up [engine choice].
const DODGE_GIVE_UP: f32 = 5.0;
const COVER_GIVE_UP: f32 = 12.0;

/// CombatUtilities::ComputeOptimalWeaponRanges (@fnv 0x009a9180): fCombatAbsoluteMaxRangeMult
/// (4.0 in FalloutNV.esm), and the minimum kept 256 under the maximum.
const ABSOLUTE_MULT: f32 = 4.0;
const CLOSE_GAP: f32 = 256.0;
/// EngageTarget (@fnv 0x009d3b80): too close for 2.0 s, the fighter heads for the optimal
/// spot; without one it backs straight off by RandRange(128, 256).
const RANGE_REACT: f32 = 2.0;
const BACK_LENGTH: (f32, f32) = (128.0, 256.0);

/// CombatState::IsLocationUnreachable (@fnv 0x009a0f40): a place a path failed to stays out
/// for 10 s. Four are remembered [budget].
const UNREACHABLE_FOR: f32 = 10.0;
const UNREACHABLE_KEPT: usize = 4;

/// CombatState::FindBestCoverLocation (@fnv 0x0099b8e0): within 2048 units unless the style
/// names a radius.
const COVER_RADIUS: f32 = 2048.0;
/// How far in from its edge a fighter in cover stands [engine choice: the dodge's clearance],
/// and how much farther past the edge's end it may step to see its target.
const COVER_BACK: f32 = CLEARANCE;
const COVER_FARTHER: f32 = 64.0;
/// Candidates tested per search, one a frame (up to five sight lines each) [budget].
const COVER_CHECKS: usize = 8;
/// CombatProcedureBeInCover::Update (@fnv 0x009d25b0): cover is checked again every second.
const COVER_RECHECK: f32 = 1.0;
/// The heights cover hides and shots aim at: a standing fighter's eyes, the target's chest.
const EYE: Vec3 = Vec3::new(0.0, 0.0, 128.0);
const CHEST: Vec3 = Vec3::new(0.0, 0.0, 96.0);

/// A fighter's combat style (CSTY), as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Multipliers of the weapon's minimum and maximum range.
    pub range_mult: (f32, f32),
    pub cover_radius: f32,
    /// The chance to take cover, 0 to 100.
    pub cover_chance: f32,
    /// Seconds (from, to): behind cover, out of it waiting for a shot, and firing
    /// (TESCombatStyle::GetRandomCoverWaitTimer @fnv 0x009d32e0, …WaitToFireTimer
    /// @fnv 0x009d3310, …FireTimer @fnv 0x009d3340).
    pub wait: (f32, f32),
    pub wait_to_fire: (f32, f32),
    pub fire: (f32, f32),
}

impl Default for Style {
    /// FalloutNV.esm's DefaultCombatstyle.
    fn default() -> Style {
        Style { range_mult: (1.0, 1.0), cover_radius: COVER_RADIUS, cover_chance: 100.0, wait: (2.0, 2.0), wait_to_fire: (10.0, 10.0), fire: (2.0, 2.0) }
    }
}

/// The distances a weapon is fought with: the optimal range's ends, and the farthest it is
/// fired from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub min: f32,
    pub max: f32,
    pub absolute: f32,
}

/// What a weapon's records say of its range; `projectile` is the projectile's own (0: none),
/// `blast` its explosion's radius. `fixed`: the style does not scale it ("Range - Fixed").
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reach {
    pub min: f32,
    pub max: f32,
    pub projectile: f32,
    pub blast: f32,
    pub fixed: bool,
}

impl Reach {
    /// CombatUtilities::ComputeOptimalWeaponRanges (@fnv 0x009a9180). None for a weapon
    /// without a usable range. (fCombatProjectileMaxRangeOptimalMult is not in
    /// FalloutNV.esm: the projectile caps the maximum at its own range.)
    pub fn band(&self, style: &Style) -> Option<Band> {
        let mult = |m: f32| if self.fixed || m <= 0.0 { 1.0 } else { m };
        let (mut min, mut max) = (self.min * mult(style.range_mult.0), self.max * mult(style.range_mult.1));
        let mut absolute = max * ABSOLUTE_MULT;
        if self.projectile > 0.0 {
            max = max.min(self.projectile);
            absolute = absolute.min(self.projectile);
            min = min.max(self.blast).min(max - CLOSE_GAP).max(0.0);
        }
        (max > 0.0 && min < max).then_some(Band { min, max, absolute })
    }
}

/// An edge of the navmesh with something to hide behind beyond it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Side {
    pub a: Vec3,
    pub b: Vec3,
    /// Unit vector across the edge, out of the navmesh.
    pub out: Vec2,
}

impl Side {
    fn middle(&self) -> Vec3 {
        (self.a + self.b) * 0.5
    }

    /// Whether the edge stands between `spot` and `threat`, seen from above
    /// (NavMeshMath::Find2DIntersection, as GetCoverPoints uses it).
    fn shields(&self, spot: Vec3, threat: Vec3) -> bool {
        let (p, q, a, b) = (spot.truncate(), threat.truncate(), self.a.truncate(), self.b.truncate());
        let side = |o: Vec2, d: Vec2, x: Vec2| (d - o).perp_dot(x - o) > 0.0;
        side(a, b, p) != side(a, b, q) && side(p, q, a) != side(p, q, b)
    }

    /// Where to step out and fire from: past each end. (The original picks the end by the
    /// edge's left and right flags; those are not ported, so the first with a sight line.)
    fn fire_spots(&self, beyond: f32) -> [Vec3; 2] {
        let along = (self.b - self.a).truncate().normalize_or_zero() * beyond;
        let back = self.out * COVER_BACK;
        [self.a - (along + back).extend(0.0), self.b + (along - back).extend(0.0)]
    }
}

/// Pathing::GetCoverPoints (@fnv 0x006d62e0): behind each edge on the searcher's side of the
/// threat that stands between the two; the nearest first.
fn cover_spots(searcher: Vec3, threat: Vec3, sides: &[Side], radius: f32) -> Vec<(Vec3, Side)> {
    let mut found: Vec<(f32, Vec3, Side)> = sides
        .iter()
        .filter_map(|s| {
            let mid = s.middle();
            if mid.distance(searcher) > radius || (mid - threat).truncate().dot((searcher - threat).truncate()) <= 0.0 {
                return None;
            }
            let spot = mid - (s.out * COVER_BACK).extend(0.0);
            s.shields(spot, threat).then(|| ((spot - searcher).truncate().length_squared(), spot, *s))
        })
        .collect();
    found.sort_by(|x, y| x.0.total_cmp(&y.0));
    found.truncate(COVER_CHECKS);
    found.into_iter().map(|(_, p, s)| (p, s)).collect()
}

/// What a fighter asks of the world.
pub trait Field {
    /// The walkable place nearest `at`, within `within` horizontally.
    fn footing(&mut self, at: Vec3, within: f32) -> Option<Vec3>;
    /// Whether nothing solid stands between two points.
    fn sight(&mut self, from: Vec3, to: Vec3) -> bool;
    /// The cover edges within `radius` of `at`.
    fn cover(&mut self, at: Vec3, radius: f32) -> Vec<Side>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Left or right, or straight back.
    Dodge,
    /// To the middle of the optimal range, from too near.
    BackOff,
    /// Into cover, out of it to fire, and back.
    Hide,
    StepOut,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Post {
    pub at: Vec3,
    pub why: Why,
    /// At a run, facing the way (it holds fire); else facing its target.
    pub run: bool,
    age: f32,
}

/// CombatProcedureBeInCover's states (DebugText @fnv 0x009d3470).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    MovingIn,
    Waiting,
    MovingOut,
    WaitingOut,
    Firing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cover {
    side: Side,
    spot: Vec3,
    fire: Vec3,
    phase: Phase,
    timer: f32,
    recheck: f32,
    shots: u32,
}

/// What to do this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Order {
    /// Walk here; else stand, or close in as `close` says.
    pub go: Option<Post>,
    /// Beyond the optimal range: close in on the target.
    pub close: bool,
    pub hold_fire: bool,
}

/// What a fighter knows this frame.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub feet: Vec3,
    pub target: Vec3,
    /// It has its target in sight.
    pub sees: bool,
    pub band: Band,
    /// The path to the place last ordered failed.
    pub lost_way: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Fighter {
    pub style: Style,
    /// Shots fired so far (the fight counts them).
    pub shots: u32,
    post: Option<Post>,
    cover: Option<Cover>,
    /// Cover places still to look at, the last first.
    search: Vec<(Vec3, Side)>,
    dodge_in: Option<f32>,
    hold: f32,
    last_dodge: Option<(usize, f32)>,
    unreachable: [Option<(Vec3, f32)>; UNREACHABLE_KEPT],
    closing: bool,
}

/// How a fighter's combat style strikes hand to hand: the chance to attack (0 to 100, the
/// skill and the hands counted in: CombatFormulas @fnv 0x00644680), by whether its target is
/// attacking and whether it is blocking, and how long it holds back otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeleeStyle {
    pub attack: [[f32; 2]; 2],
    pub hold: (f32, f32),
    /// The chance to block (0 to 100, the block skill modifier counted in), by whether its
    /// target is attacking.
    pub block: [f32; 2],
    /// The share of its blows with a weapon that are power attacks, 0 to 1.
    pub power: f32,
}

impl Default for MeleeStyle {
    /// Strikes whenever it can: no combat style is known.
    fn default() -> MeleeStyle {
        MeleeStyle { attack: [[100.0; 2]; 2], hold: (0.0, 0.0), block: [0.0; 2], power: 0.0 }
    }
}

/// Held back this long, it attacks (CombatProcedureAttackMelee::MeleeDecision adds 100 to the
/// chance once the combat state's first timer is past 5.0 s) [hypothesis: that timer runs from
/// the last attack].
const HELD_LONG: f32 = 5.0;

/// What a hand to hand fighter's target is doing as the next blow is decided.
#[derive(Clone, Copy, Debug, Default)]
pub struct Foe {
    pub attacking: bool,
    pub blocking: bool,
    /// There is no blow of its to block: it is down, its weapon is away, or it holds a gun.
    pub harmless: bool,
    /// Not the player, and not in a fight itself.
    pub unaware: bool,
}

/// A fighter hand to hand, between its blows.
#[derive(Clone, Debug, Default)]
pub struct Striker {
    pub style: MeleeStyle,
    hold: f32,
    since: f32,
    /// Seconds of its block left.
    block: f32,
}

/// The shortest block [NVForever combat_stance BLOCK_MIN].
const BLOCK_MIN: f32 = 0.3;

impl Striker {
    pub fn new(style: MeleeStyle) -> Striker {
        Striker { style, ..Default::default() }
    }

    /// CombatProcedureAttackMelee::MeleeDecision (@fnv 0x009cc510) and HandleHold (@fnv
    /// 0x009cd3d0, fallout/ai/combat/combatprocedureattackmelee.cpp), for a fighter whose
    /// target is within reach and which is not in a blow: whether it begins one now. One
    /// roll over the chances to attack, to block and to hold; a hold lasts a random time of
    /// the style's, and then it rolls again. It blocks only when it `can_block` (its weapon
    /// type has the block clip; the original too leaves the block out for a body without the
    /// block animation) and only against one that fights hand to hand ([`Foe::harmless`]).
    pub fn strikes(&mut self, foe: Foe, can_block: bool, rng: &mut u32, dt: f32) -> bool {
        self.since += dt;
        self.hold -= dt;
        self.block = (self.block - dt).max(0.0);
        if self.hold > 0.0 {
            return false;
        }
        let mut attack = self.style.attack[foe.attacking as usize][foe.blocking as usize].max(0.0);
        if self.since > HELD_LONG && attack != 0.0 {
            attack += 100.0;
        }
        if foe.unaware {
            attack += 100.0;
        }
        let block = if can_block && !foe.harmless { self.style.block[foe.attacking as usize].max(0.0) } else { 0.0 };
        let hold = (100.0 - (attack + block)).max(0.0);
        let roll = unit(rng) * (attack + block + hold);
        if roll < attack {
            (self.since, self.hold) = (0.0, 0.0);
            return true;
        }
        self.hold = between(rng, self.style.hold);
        if roll < attack + block {
            self.hold = self.hold.max(BLOCK_MIN);
            self.block = self.hold;
        }
        false
    }

    /// Whether it holds a block now.
    pub fn blocking(&self) -> bool {
        self.block > 0.0
    }

    /// Its block ends (it moved off, or swings).
    pub fn end_block(&mut self) {
        self.block = 0.0;
    }
}

/// A number in [0, 1) (xorshift, as the fight's own).
pub(crate) fn unit(rng: &mut u32) -> f32 {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 17;
    *rng ^= *rng << 5;
    (*rng >> 8) as f32 / (1u32 << 24) as f32
}

fn between(rng: &mut u32, (lo, hi): (f32, f32)) -> f32 {
    lo + (hi - lo) * unit(rng)
}

fn flat(a: Vec3, b: Vec3) -> f32 {
    a.truncate().distance(b.truncate())
}

impl Fighter {
    pub fn new(style: Style) -> Fighter {
        Fighter { style, ..Default::default() }
    }

    pub fn in_cover(&self) -> bool {
        self.cover.is_some()
    }

    /// One frame.
    pub fn step(&mut self, now: Now, field: &mut dyn Field, rng: &mut u32, dt: f32) -> Order {
        for p in &mut self.unreachable {
            if let Some((_, age)) = p {
                *age += dt;
                if *age > UNREACHABLE_FOR {
                    *p = None;
                }
            }
        }
        if let Some((_, age)) = &mut self.last_dodge {
            *age += dt;
        }
        self.hold += dt;
        if let Some(p) = &mut self.post {
            p.age += dt;
        }
        let failed = match self.post {
            Some(p) if now.lost_way || p.age > if self.cover.is_some() { COVER_GIVE_UP } else { DODGE_GIVE_UP } => {
                if now.lost_way {
                    self.forbid(p.at);
                }
                true
            }
            _ => false,
        };
        if self.cover.is_some() {
            return self.be_in_cover(now, failed, rng, dt);
        }
        if let Some(p) = self.post {
            if !failed && flat(now.feet, p.at) > ARRIVED {
                return Order { go: Some(p), hold_fire: p.run, ..Default::default() };
            }
            self.rest(rng);
        }
        self.engage(now, field, rng, dt)
    }

    /// CombatProcedureEngageTarget::Update (@fnv 0x009d3b80), standing.
    fn engage(&mut self, now: Now, field: &mut dyn Field, rng: &mut u32, dt: f32) -> Order {
        let away = flat(now.feet, now.target);
        // Beyond the maximum it closes in to the middle of the band (FindOptimalLocation
        // @fnv 0x0099e840).
        let middle = (now.band.min + now.band.max) * 0.5;
        self.closing = away > if self.closing { middle } else { now.band.max };
        let due = *self.dodge_in.get_or_insert_with(|| between(rng, DODGE_FIRST)) - dt;
        self.dodge_in = Some(due);
        if self.closing || !now.sees {
            self.search.clear();
            return Order { close: true, hold_fire: self.closing, ..Default::default() };
        }
        if away < now.band.min {
            if due > 0.0 && self.hold <= RANGE_REACT {
                return Order::default();
            }
            return self.back_off(now, middle, field, rng);
        }
        // A cover search under way: one place a frame.
        if let Some((spot, side)) = self.search.pop() {
            if let Some(order) = self.try_cover(now, spot, side, field, rng) {
                return order;
            }
            if self.search.is_empty() {
                return self.dodge(now, field, rng);
            }
            return Order::default();
        }
        if due > 0.0 {
            return Order::default();
        }
        // The planner prefers firing from cover whenever there is some (its action costs,
        // 0x011a4280: from cover 1.0, in the open 1.5); here cover is looked for when the
        // dodge is due, with the style's chance [engine choice].
        if unit(rng) * 100.0 < self.style.cover_chance {
            let radius = if self.style.cover_radius > 0.0 { self.style.cover_radius } else { COVER_RADIUS };
            let sides = field.cover(now.feet, radius);
            self.search = cover_spots(now.feet, now.target, &sides, radius);
            self.search.reverse();
            if !self.search.is_empty() {
                return Order::default();
            }
        }
        self.dodge(now, field, rng)
    }

    /// CombatState::CheckCoverLocation (@fnv 0x0099c230): walkable, in range, out of the
    /// target's sight, with a place beside it to fire from.
    fn try_cover(&mut self, now: Now, spot: Vec3, side: Side, field: &mut dyn Field, rng: &mut u32) -> Option<Order> {
        let chest = now.target + CHEST;
        let spot = field.footing(spot, ARRIVED)?;
        let away = flat(spot, now.target);
        if self.forbidden(spot) || away < now.band.min || away > now.band.absolute || field.sight(spot + EYE, chest) {
            return None;
        }
        let outs = side.fire_spots(COVER_BACK).into_iter().chain(side.fire_spots(COVER_BACK + COVER_FARTHER));
        let fire = outs.filter_map(|p| field.footing(p, ARRIVED).filter(|p| !self.forbidden(*p))).collect::<Vec<_>>();
        let fire = fire.into_iter().find(|p| field.sight(*p + EYE, chest))?;
        self.search.clear();
        self.cover = Some(Cover { side, spot, fire, phase: Phase::MovingIn, timer: 0.0, recheck: COVER_RECHECK, shots: 0 });
        self.dodge_in = Some(between(rng, DODGE_EVERY));
        Some(self.send(spot, Why::Hide, true))
    }

    /// CombatProcedureBeInCover::Update (@fnv 0x009d25b0).
    fn be_in_cover(&mut self, now: Now, failed: bool, rng: &mut u32, dt: f32) -> Order {
        let Some(mut c) = self.cover else { return Order::default() };
        c.timer -= dt;
        c.recheck -= dt;
        if c.recheck <= 0.0 {
            c.recheck = COVER_RECHECK;
            let away = flat(c.spot, now.target);
            if !c.side.shields(c.spot, now.target) || away < now.band.min || away > now.band.absolute {
                return self.leave_cover(rng);
            }
        }
        if failed {
            return self.leave_cover(rng);
        }
        // Stepping out it goes on until it sees its target: `ARRIVED` short of the spot may
        // still be behind the cover.
        let arrived = self.post.is_none_or(|p| flat(now.feet, p.at) <= if p.why == Why::StepOut && !now.sees { THERE } else { ARRIVED });
        match c.phase {
            Phase::MovingIn if arrived => (c.phase, c.timer) = (Phase::Waiting, between(rng, self.style.wait)),
            Phase::Waiting if c.timer <= 0.0 => {
                c.phase = Phase::MovingOut;
                self.cover = Some(c);
                return self.send(c.fire, Why::StepOut, false);
            }
            Phase::MovingOut if arrived => {
                (c.phase, c.timer, c.shots) = (Phase::WaitingOut, between(rng, self.style.wait_to_fire), self.shots);
            }
            // A shot starts the time to fire; none while it waited ends it.
            Phase::WaitingOut if self.shots != c.shots => (c.phase, c.timer) = (Phase::Firing, between(rng, self.style.fire)),
            Phase::WaitingOut if c.timer <= 0.0 => return self.leave_cover(rng),
            Phase::Firing if c.timer <= 0.0 => {
                c.phase = Phase::MovingIn;
                self.cover = Some(c);
                return self.send(c.spot, Why::Hide, false);
            }
            _ => {}
        }
        self.cover = Some(c);
        if arrived {
            self.post = None;
        }
        Order { go: self.post, close: false, hold_fire: matches!(c.phase, Phase::MovingIn | Phase::Waiting) }
    }

    fn leave_cover(&mut self, rng: &mut u32) -> Order {
        self.cover = None;
        self.rest(rng);
        Order::default()
    }

    /// CombatState::FindOptimalLocation (@fnv 0x0099e840): the middle of the band on its own
    /// side of the target, walkable within its error and in sight of the target; else it
    /// backs straight off.
    fn back_off(&mut self, now: Now, middle: f32, field: &mut dyn Field, rng: &mut u32) -> Order {
        let off = (now.feet - now.target).truncate();
        let away = off.length();
        if away > 1e-3 {
            let ideal = now.target.truncate() + off / away * middle;
            let spot = field.footing(ideal.extend(now.feet.z), (middle - away).abs().min(256.0));
            if let Some(at) = spot.filter(|p| !self.forbidden(*p)) {
                if field.sight(at + EYE, now.target + CHEST) {
                    return self.send(at, Why::BackOff, false);
                }
            }
        }
        let length = between(rng, BACK_LENGTH);
        self.dodge_along(now, &[3], length, field, rng)
    }

    fn dodge(&mut self, now: Now, field: &mut dyn Field, rng: &mut u32) -> Order {
        if unit(rng) < DODGE_STAY_CHANCE {
            self.rest(rng);
            return Order::default();
        }
        let length = between(rng, DODGE_LENGTH);
        self.dodge_along(now, &[0, 1], length, field, rng)
    }

    /// CombatState::FindBestDodgeLocation (@fnv 0x0099e190). Directions: 0 and 1 to the
    /// sides, 2 towards the target, 3 away from it.
    fn dodge_along(&mut self, now: Now, directions: &[usize], length: f32, field: &mut dyn Field, rng: &mut u32) -> Order {
        let d = (now.feet - now.target).truncate().normalize_or(Vec2::X);
        let ways = [Vec2::new(d.y, -d.x), Vec2::new(-d.y, d.x), -d, d];
        let knee = Vec3::Z * 48.0;
        let mut valid: Vec<(usize, Vec3)> = Vec::new();
        for &i in directions {
            // The free length, to a third of it [engine choice: the world answers sight lines].
            let free = [1.0, 2.0 / 3.0, 1.0 / 3.0].into_iter().map(|part| length * part).find(|l| {
                *l >= DODGE_MIN && field.sight(now.feet + knee, now.feet + knee + (ways[i] * (l + CLEARANCE)).extend(0.0))
            });
            let Some(l) = free else { continue };
            if let Some(at) = field.footing(now.feet + (ways[i] * l).extend(0.0), ARRIVED * 0.5).filter(|p| !self.forbidden(*p)) {
                valid.push((i, at));
            }
        }
        if valid.is_empty() {
            self.rest(rng);
            return Order::default();
        }
        let kept = self.last_dodge.filter(|(_, age)| *age < DODGE_KEEP).and_then(|(i, _)| valid.iter().find(|v| v.0 == i));
        let (i, at) = match kept {
            Some(v) => *v,
            None => {
                let v = valid[((unit(rng) * valid.len() as f32) as usize).min(valid.len() - 1)];
                self.last_dodge = Some((v.0, 0.0));
                v
            }
        };
        debug_assert!(directions.contains(&i));
        self.send(at, Why::Dodge, false)
    }

    fn send(&mut self, at: Vec3, why: Why, run: bool) -> Order {
        let post = Post { at, why, run, age: 0.0 };
        self.post = Some(post);
        Order { go: Some(post), close: false, hold_fire: why == Why::Hide }
    }

    /// Nothing under way: the next dodge is drawn.
    fn rest(&mut self, rng: &mut u32) {
        self.post = None;
        self.hold = 0.0;
        self.dodge_in = Some(between(rng, DODGE_EVERY));
    }

    /// CombatState::AddUnreachableLocation (@fnv 0x009a0ec0).
    fn forbid(&mut self, at: Vec3) {
        let age = |p: &Option<(Vec3, f32)>| p.map_or(f32::MAX, |(_, t)| t);
        if let Some(oldest) = self.unreachable.iter_mut().max_by(|a, b| age(a).total_cmp(&age(b))) {
            *oldest = Some((at, 0.0));
        }
    }

    fn forbidden(&self, at: Vec3) -> bool {
        self.unreachable.iter().flatten().any(|(p, _)| p.distance(at) < ARRIVED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Open ground, with walls (from, to) that stop sight.
    #[derive(Default)]
    struct Ground {
        walls: Vec<(Vec2, Vec2)>,
        sides: Vec<Side>,
        no_footing: bool,
    }

    impl Field for Ground {
        fn footing(&mut self, at: Vec3, _: f32) -> Option<Vec3> {
            (!self.no_footing).then_some(at)
        }
        fn sight(&mut self, from: Vec3, to: Vec3) -> bool {
            !self.walls.iter().any(|(a, b)| Side { a: a.extend(0.0), b: b.extend(0.0), out: Vec2::ZERO }.shields(from, to))
        }
        fn cover(&mut self, _: Vec3, _: f32) -> Vec<Side> {
            self.sides.clone()
        }
    }

    const BAND: Band = Band { min: 200.0, max: 1000.0, absolute: 4000.0 };

    fn now(feet: Vec3) -> Now {
        Now { feet, target: Vec3::ZERO, sees: true, band: BAND, lost_way: false }
    }

    fn open() -> Style {
        Style { cover_chance: 0.0, ..Default::default() }
    }

    #[test]
    fn the_band_is_the_originals() {
        let gun = Reach { min: 100.0, max: 2000.0, ..Default::default() };
        assert_eq!(gun.band(&Style::default()), Some(Band { min: 100.0, max: 2000.0, absolute: 8000.0 }));
        let style = Style { range_mult: (2.0, 0.5), ..Default::default() };
        assert_eq!(gun.band(&style), Some(Band { min: 200.0, max: 1000.0, absolute: 4000.0 }));
        assert_eq!(Reach { fixed: true, ..gun }.band(&style), Some(Band { min: 100.0, max: 2000.0, absolute: 8000.0 }));
        // A launcher: its blast keeps the fighter off, 256 under the maximum at most.
        let launcher = Reach { max: 2000.0, projectile: 1500.0, blast: 450.0, ..Default::default() };
        assert_eq!(launcher.band(&Style::default()), Some(Band { min: 450.0, max: 1500.0, absolute: 1500.0 }));
        assert_eq!(Reach { blast: 5000.0, ..launcher }.band(&Style::default()).unwrap().min, 1244.0);
        assert_eq!(Reach::default().band(&Style::default()), None);
    }

    #[test]
    fn a_fighter_in_range_dodges_to_the_side_and_fires_on() {
        let mut f = Fighter::new(open());
        let (mut rng, mut feet, mut moves) = (0x1234_5678, Vec3::new(0.0, 600.0, 0.0), 0);
        for _ in 0..30 * 60 {
            let o = f.step(now(feet), &mut Ground::default(), &mut rng, 1.0 / 30.0);
            assert!(!o.hold_fire && !o.close);
            if let Some(p) = o.go {
                assert_eq!(p.why, Why::Dodge);
                assert!(p.at.distance(feet) <= DODGE_LENGTH.1 + 1.0);
                moves += usize::from(p.age == 0.0);
                feet += (p.at - feet).clamp_length_max(5.0);
            }
        }
        // Every 2 to 5 s, a quarter of them skipped.
        assert!((8..=30).contains(&moves), "{moves} dodges in a minute");
    }

    #[test]
    fn it_closes_in_to_the_middle_and_backs_off_when_crowded() {
        let mut f = Fighter::new(open());
        let mut rng = 99;
        let mut step = |y: f32| f.step(now(Vec3::new(0.0, y, 0.0)), &mut Ground::default(), &mut rng, 0.01);
        assert!(step(1100.0).close);
        assert!(step(900.0).close, "past the maximum it goes on to the middle");
        assert!(!step(590.0).close);
        assert!(!step(900.0).close, "and stays inside the range");
        let mut f = Fighter::new(open());
        let go = (0..300).find_map(|_| f.step(now(Vec3::new(0.0, 50.0, 0.0)), &mut Ground::default(), &mut rng, 0.02).go).expect("it backs off");
        assert_eq!(go.why, Why::BackOff);
        assert!((go.at.y - 600.0).abs() < 1.0, "{go:?}");
    }

    #[test]
    fn a_wall_and_a_failed_path_turn_it_to_the_other_side() {
        // Facing north from the target: a wall close on the east side.
        let mut g = Ground { walls: vec![(Vec2::new(20.0, 500.0), Vec2::new(20.0, 700.0))], ..Default::default() };
        let mut rng = 7;
        for _ in 0..20 {
            let mut f = Fighter::new(open());
            let feet = Vec3::new(0.0, 600.0, 0.0);
            let go = (0..2000).find_map(|_| f.step(now(feet), &mut g, &mut rng, 0.05).go).unwrap();
            assert!(go.at.x < 0.0, "{go:?}");
            f.step(Now { lost_way: true, ..now(feet) }, &mut g, &mut rng, 0.05);
            assert!(f.forbidden(go.at) && f.post.is_none());
        }
    }

    #[test]
    fn it_hides_steps_out_fires_and_hides_again() {
        // A wall south of the fighter, between it and the target.
        let (a, b) = (Vec3::new(-100.0, 500.0, 0.0), Vec3::new(100.0, 500.0, 0.0));
        let mut g = Ground { walls: vec![(a.truncate(), b.truncate())], sides: vec![Side { a, b, out: Vec2::new(0.0, -1.0) }], no_footing: false };
        let mut f = Fighter::new(Style::default());
        let (mut rng, mut feet) = (5, Vec3::new(300.0, 600.0, 0.0));
        let (mut hid, mut out, mut back) = (false, false, false);
        for _ in 0..30 * 30 {
            let sees = g.sight(feet + EYE, CHEST);
            let o = f.step(Now { sees, ..now(feet) }, &mut g, &mut rng, 1.0 / 30.0);
            if let Some(p) = o.go {
                feet += (p.at - feet).clamp_length_max(8.0);
            }
            if f.in_cover() && o.go.is_none() {
                let seen = g.sight(feet + EYE, CHEST);
                assert_eq!(o.hold_fire, !seen, "it fires only from where it sees");
                if !seen {
                    back |= out;
                    hid = true;
                } else {
                    out |= hid;
                    f.shots += 1;
                }
            }
        }
        assert!(hid && out && back, "{hid} {out} {back}");
    }

    #[test]
    fn a_striker_holds_back_as_its_style_says() {
        let blows = |style: MeleeStyle, attacked: bool, blocked: bool| {
            let (mut s, mut rng, mut n) = (Striker::new(style), 11, 0);
            for _ in 0..30 * 600 {
                n += s.strikes(Foe { attacking: attacked, blocking: blocked, ..Default::default() }, false, &mut rng, 1.0 / 30.0) as u32;
            }
            n
        };
        let style = MeleeStyle { attack: [[40.0, 20.0], [30.0, 0.0]], hold: (0.5, 1.5), block: [0.0; 2], power: 0.0 };
        let (free, blocked, attacked) = (blows(style, false, false), blows(style, false, true), blows(style, true, false));
        // 1 s a hold on average, 1.5 holds before a blow: some 400 in ten minutes.
        assert!((300..500).contains(&free), "{free}");
        assert!(blocked < attacked && attacked < free, "{blocked} {attacked} {free}");
        // One that never attacks such a target does not after 5 s either.
        assert_eq!(blows(style, true, true), 0);
        // Without a style it strikes at once, every time.
        assert_eq!(blows(MeleeStyle::default(), false, false), 30 * 600);
    }

    #[test]
    fn a_striker_blocks_as_its_style_says() {
        // Share of the time it holds a block, and blows, over ten minutes.
        let run_on = |style: MeleeStyle, attacked: bool, can: bool, harmless: bool| {
            let (mut s, mut rng, mut held, mut n) = (Striker::new(style), 7, 0u32, 0u32);
            for _ in 0..30 * 600 {
                n += s.strikes(Foe { attacking: attacked, harmless, ..Default::default() }, can, &mut rng, 1.0 / 30.0) as u32;
                held += s.blocking() as u32;
            }
            (held as f32 / (30.0 * 600.0), n)
        };
        let run = |style, attacked, can| run_on(style, attacked, can, false);
        let style = MeleeStyle { attack: [[40.0, 40.0], [40.0, 40.0]], hold: (0.5, 1.5), block: [10.0, 60.0], power: 0.0 };
        let (calm, n_calm) = run(style, false, true);
        let (pressed, n_pressed) = run(style, true, true);
        assert!(calm > 0.02 && pressed > calm * 2.0, "{calm} {pressed}");
        assert!(n_pressed < n_calm, "{n_pressed} {n_calm}");
        // Without the block clip it never blocks.
        assert_eq!(run(style, true, false).0, 0.0);
        // Nor against a gun, and it strikes more for it.
        let (held, n) = run_on(style, true, true, true);
        assert!(held == 0.0 && n > n_pressed, "{held} {n} {n_pressed}");
    }

    #[test]
    fn nowhere_to_stand_it_stays() {
        let mut g = Ground { no_footing: true, ..Default::default() };
        let (mut f, mut rng) = (Fighter::new(Style::default()), 3);
        for _ in 0..1000 {
            assert_eq!(f.step(now(Vec3::new(0.0, 600.0, 0.0)), &mut g, &mut rng, 0.05).go, None);
        }
    }
}
