//! Phase 4: NPCs and creatures driven by NVForever. Its AI (`fnv_ai`: packages chosen by
//! the game, then carried out: travel, sandbox, patrols, sitting, eating, sleeping, hellos)
//! walks the actors of the loaded area over NVForever's navmeshes. The whole nav graph does
//! not fit in the Vita's memory (77 MiB on the PC), so the PC cuts it into pieces
//! (`nvv-navpieces`: `cooked/nav/nvf.idx` and `nvf.bin`, one piece per exterior cell and
//! one per interior) and the graph of the loaded area (the 5 x 5 cells around the player,
//! or the interior) is assembled from them on each change of area, with the places behind
//! its doors: the interiors whose doors open into the 5 x 5 cells, or the cells (3 x 3)
//! around where an interior's doors lead. Their actors walk too, at NVForever's low
//! process level (`fnv_ai::process`: their package taken up now and then, doors as if
//! open), and every frame once their walk leads into the loaded area: Sunny Smiles goes
//! out of the Prospector Saloon to meet the player behind it, and comes round the corner
//! (she stood in the saloon for good: nothing walked an actor outside the loaded area,
//! 2026-11-30).

use fnv_nav::{NavGraph, NavMeshRecord, Space};
use fnv_sim::FormId;
use fnv_game::package::{LocationKind, PackageType};
use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use nvv_gamedata::{Index, Key, Piece};

/// The loaded area: the 5 x 5 exterior cells around a cell of a world, or an interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Ext(u32, i32, i32),
    Int(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NavRequest {
    area: Area,
    route: BTreeSet<Key>,
}

#[cfg(test)]
mod streaming_tests {
    use super::*;

    fn idle() -> GameAi {
        GameAi {
            pieces: std::sync::Arc::new(Pieces {
                bin: PathBuf::new(), index: HashMap::new(), teleports: HashMap::new(),
                positions: HashMap::new(), locks: Vec::new(), disabled: Vec::new(), how: Default::default(),
            }),
            area: None, pending: None, ready: None, nav: NavGraph::default(), away: None,
            route: BTreeSet::new(), wanted_route: BTreeSet::new(), waiting: BTreeSet::new(),
            linked: BTreeSet::new(), arrivals: Default::default(), entered: false, turns: Default::default(), owed: 0.0, notes: Vec::new(), markers: Vec::new(), viewer: None, level_check: 0.0, #[cfg(feature = "devscript")] costs_in: 2.0,
            ai: fnv_ai::Ai::new(fnv_ai::AiConfig::default()), cannot_walk: Default::default(), leaves: Default::default(), held: Default::default(),
        }
    }

    /// Whom a script moves as they walk is where it put them after the people's next step, and
    /// the engine still hears of the move.
    #[test]
    #[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
    fn one_a_script_moves_does_not_walk_back() {
        let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
        use nvv_gamedata::State;
        let s: State = nvv_gamedata::read_game(path.as_ref()).unwrap();
        let s: &'static State = Box::leak(Box::new(s));
        let mut g = fnv_game::Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
        g.new_game();
        let (r, other) = (s.1.by_edid("RexREF").unwrap(), s.1.by_edid("LilyREF").unwrap());
        let mut ai = idle();
        for who in [r, other] {
            g.world.set_enabled(who, true).unwrap();
            ai.ai.add(&g, who).unwrap();
        }
        ai.held.insert(r.0, ([0.0; 3], 0.0));
        let to = g.world.placed.world_cell_at(FormId(0x000D_A726), [-68000.0, 3000.0, 8400.0]);
        g.set_actor_place(r, to, [-68000.0, 3000.0, 8400.0], 0.0).unwrap();
        g.teleported.insert(r);
        ai.step(&mut g, 0.1);
        assert!(!ai.ai.agents.contains_key(&r) && !ai.held.contains_key(&r.0), "its old walk goes on");
        assert!(ai.ai.agents.contains_key(&other), "nobody else is let go");
        assert_eq!(fnv_ai::goal::place_of_ref(&g, r).unwrap().pos, [-68000.0, 3000.0, 8400.0]);
        assert!(g.teleported.contains(&r));
    }

    /// Every actor with a way home (Rex's and Lily's "GoingHome" packages) is there once the
    /// walk's time is over, not before it, and not in front of the player.
    #[test]
    #[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
    fn one_sent_home_gets_there_out_of_sight() {
        let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
        use nvv_gamedata::State;
        let s: State = nvv_gamedata::read_game(path.as_ref()).unwrap();
        let s: &'static State = Box::leak(Box::new(s));
        let mut g = fnv_game::Game::new(&s.2, fnv_sim::World::new(&s.0, &s.1, Default::default()), Default::default());
        g.new_game();
        let mut seen = 0;
        for name in ["RexREF", "LilyREF"] {
            let r = s.1.by_edid(name).unwrap();
            g.world.set_enabled(r, true).unwrap();
            let base = g.world.peek(r).unwrap().base;
            let home = s.2.actors[&base].packages.iter().copied().find(|p| g.data.name(*p).contains("GoingHome") && leads_to(&g, r, p).is_some());
            let Some(home) = home else { continue };
            let to = leads_to(&g, r, &home).unwrap();
            let start = g.world.placed.world_cell_at(FormId(0x000D_A726), [-68000.0, 3000.0, 8400.0]);
            g.set_actor_place(r, start, [-68000.0, 3000.0, 8400.0], 0.0).unwrap();
            let e = g.extra.entry(r).or_default();
            (e.current_package, e.package_goal_met) = (Some(home), false);
            let mut ai = idle();
            ai.viewer = Some((nvv_cooked::interiors::Place::Interior(1), [0.0; 3]));
            ai.sent_off(&g, &[r], &[]);
            assert!(ai.away.as_ref().unwrap().contains_key(&r), "{name}: present {}, with the player {}, from {:?} to {to:?}", g.present(r), g.is_teammate(r), fnv_ai::goal::place_of_ref(&g, r));
            assert!(!ai.arrivals(&mut g).contains(&r), "{name} is home at once");
            g.world.advance_hours(24.0).unwrap();
            // Not where the player looks on.
            ai.viewer = Some((match to.space { Space::Interior(c) => nvv_cooked::interiors::Place::Interior(c), Space::World(w) => nvv_cooked::interiors::Place::Exterior(w) }, to.pos));
            assert!(!ai.arrivals(&mut g).contains(&r));
            ai.viewer = Some((nvv_cooked::interiors::Place::Interior(1), [0.0; 3]));
            let (due, now) = (ai.away.as_ref().unwrap().get(&r).map(|a| a.due), g.world.calendar().unwrap().days_passed);
            assert!(ai.arrivals(&mut g).contains(&r), "{name}: due {due:?}, now {now}, to {to:?}");
            assert_eq!(fnv_ai::goal::place_of_ref(&g, r).unwrap().pos, to.pos);
            seen += 1;
        }
        assert!(seen > 0, "neither has a way home");
    }

    #[test]
    fn neighbouring_pieces_are_read_together() {
        // Asked for out of order: two neighbours, one a little farther, one far off, one too big to join.
        let wanted = [(1000, 10), (0, 900), (60_000, 100), (10 << 20, 5), ((10 << 20) + 5, 600 << 10)];
        assert_eq!(super::runs(&wanted), vec![vec![1, 0, 2], vec![3], vec![4]]);
        assert!(super::runs(&[]).is_empty());
    }

    #[test]
    fn cell_changes_keep_the_inflight_worker() {
        let mut ai = idle();
        let (tx, rx) = std::sync::mpsc::channel();
        let first = Area::Ext(1, 0, 0);
        ai.pending = Some((NavRequest { area: first, route: BTreeSet::new() }, rx));
        for x in 1..20 {
            assert!(!ai.want(Area::Ext(1, x, 0), false));
            assert_eq!(ai.pending.as_ref().unwrap().0.area, first);
        }
        // The requested result becomes usable without launching a duplicate worker.
        tx.send((NavGraph::default(), 0, 0.0)).unwrap();
        assert!(ai.want(first, false));
        assert!(ai.pending.is_none());
        assert!(ai.want(first, false));
        assert!(ai.pending.is_none());
    }

    #[test]
    fn returning_to_loaded_area_discards_the_old_result() {
        let mut ai = idle();
        let home = Area::Int(1);
        ai.area = Some(home);
        let (tx, rx) = std::sync::mpsc::channel();
        ai.pending = Some((NavRequest { area: Area::Int(2), route: BTreeSet::new() }, rx));
        tx.send((NavGraph::default(), 0, 0.0)).unwrap();
        assert!(!ai.want(home, false));
        assert!(ai.ready.is_none());
        assert!(ai.pending.is_none());
        assert_eq!(ai.area, Some(home));
    }

    #[test]
    fn stale_ready_graph_cannot_be_entered() {
        let mut ai = idle();
        ai.ready = Some((NavRequest { area: Area::Int(2), route: BTreeSet::new() }, (NavGraph::default(), 0, 0.0)));
        let (_tx, rx) = std::sync::mpsc::channel();
        ai.pending = Some((NavRequest { area: Area::Int(3), route: BTreeSet::new() }, rx));
        assert!(!ai.want(Area::Int(3), false));
        assert!(ai.ready.is_none());
        assert_eq!(ai.pending.as_ref().unwrap().0.area, Area::Int(3));
    }
}

/// Cells loaded around the player's: uGridsToLoad 5 (two on each side).
const GRID_REACH: i32 = 2;
/// How long a frame puts people at their package's place, microseconds [design].
const ARRIVE_US: u64 = 8_000;
/// Extra pieces for short Travel packages that leave the loaded area.
/// Sunny Smiles's way home from the last well takes 17.
const ROUTE_PIECES: usize = 24;
const ROUTE_REACH: i32 = 6;

/// The cooked pieces and door facts, shared with the thread that assembles an area.
struct Pieces {
    bin: PathBuf,
    index: HashMap<Key, (u64, u32)>,
    teleports: HashMap<u32, (u32, [f32; 3], f32, Space)>,
    positions: HashMap<u32, [f32; 3]>,
    locks: Vec<(u32, fnv_nav::graph::DoorLock)>,
    disabled: Vec<u32>,
    how: nvv_gamedata::Pieces,
}

/// What is read with its neighbours though nobody asked for it, at most, and one read at most.
const READ_GAP: u64 = 64 << 10;
const READ_MOST: u64 = 512 << 10;

/// Pieces (offset, length) in the file's order, those near one another together: which to read
/// in one go.
fn runs(wanted: &[(u64, u32)]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by_key(|&i| wanted[i].0);
    let mut out: Vec<Vec<usize>> = Vec::new();
    let (mut from, mut end) = (0, 0);
    for i in order {
        let (at, len) = (wanted[i].0, u64::from(wanted[i].1));
        match out.last_mut() {
            Some(run) if at <= end + READ_GAP && at + len - from <= READ_MOST => run.push(i),
            _ => {
                out.push(vec![i]);
                (from, end) = (at, at);
            }
        }
        end = end.max(at + len);
    }
    out
}

/// The most interiors taken in behind an area's doors (memory on the Vita) [design].
const LINKED_INTERIORS: usize = 16;

fn cell_of(p: [f32; 3]) -> (i32, i32) {
    ((p[0] / 4096.0).floor() as i32, (p[1] / 4096.0).floor() as i32)
}

impl Pieces {
    /// Where one coming from worldspace `world` stands before a door into interior `c`.
    fn door_into(&self, world: u32, c: u32) -> Option<[f32; 3]> {
        // (A door's partner says where the door itself stands: the one inside leads out here.)
        self.teleports.values().find(|(to, _, _, space)| *space == Space::World(world) && self.teleports.get(to).is_some_and(|t| t.3 == Space::Interior(c))).map(|t| t.1)
    }

    /// The places behind an area's doors, as piece keys: for the 5 x 5 cells, the
    /// interiors whose doors open into them; for an interior, the cells (3 x 3) around
    /// where its doors lead outside and the interiors they lead into. A door's partner
    /// says where the door itself stands (it leads into the door's own place).
    fn linked(&self, area: Area) -> BTreeSet<Key> {
        let mut out = BTreeSet::new();
        let own = |d: &u32| self.teleports.get(d).map(|t| t.3);
        match area {
            Area::Ext(w, x, y) => {
                for (to, pos, _, space) in self.teleports.values() {
                    let (cx, cy) = cell_of(*pos);
                    if *space != Space::World(w) || (cx - x).abs() > GRID_REACH || (cy - y).abs() > GRID_REACH {
                        continue;
                    }
                    // This door leads out here: it stands in the interior its partner leads into.
                    if let Some(Space::Interior(c)) = own(to) {
                        out.insert((0, 0, 0, c));
                    }
                }
                while out.len() > LINKED_INTERIORS {
                    let last = *out.iter().next_back().unwrap();
                    out.remove(&last);
                }
            }
            Area::Int(c) => {
                for (to, pos, _, space) in self.teleports.values() {
                    // A door of this interior: its partner leads in here. Where it leads:
                    if own(to) != Some(Space::Interior(c)) {
                        continue;
                    }
                    match space {
                        Space::World(w) => {
                            let (cx, cy) = cell_of(*pos);
                            for dy in -1..=1 {
                                for dx in -1..=1 {
                                    out.insert((*w, cx + dx, cy + dy, 0));
                                }
                            }
                        }
                        Space::Interior(o) if *o != c => {
                            out.insert((0, 0, 0, *o));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    /// The pieces of an area and of the places behind its doors, read from `nvf.bin`.
    fn read(&self, request: &NavRequest) -> Vec<Piece> {
        let area = request.area;
        let mut keys: Vec<Key> = match area {
            Area::Int(c) => vec![(0, 0, 0, c)],
            Area::Ext(w, x, y) => (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (w, x + dx, y + dy, 0))).collect(),
        };
        for k in self.linked(area) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys.extend(request.route.iter().copied());
        let Ok(mut f) = nvv_cooked::files::open(&self.bin) else { return Vec::new() };
        // In the file's order, neighbours in one read: each piece on its own waited for the card
        // behind the loaders, 160 ms apiece, 4.5 s for 28 of them (the Vita, 2026-12-25).
        let wanted: Vec<(u64, u32)> = keys.iter().filter_map(|k| self.index.get(k).copied()).collect();
        let mut out: Vec<Option<Piece>> = wanted.iter().map(|_| None).collect();
        let mut buf = Vec::new();
        let (mut reads, mut card) = (0, 0);
        for run in runs(&wanted) {
            let from = wanted[run[0]].0;
            let to = run.iter().map(|&i| wanted[i].0 + u64::from(wanted[i].1)).max().unwrap_or(from);
            buf.clear();
            buf.resize((to - from) as usize, 0u8);
            let t = crate::now_us();
            let bad = f.seek(SeekFrom::Start(from)).is_err() || f.read_exact(&mut buf).is_err();
            (reads, card) = (reads + 1, card + crate::now_us() - t);
            if bad {
                continue;
            }
            for i in run {
                let at = (wanted[i].0 - from) as usize;
                out[i] = self.how.read(&buf[at..at + wanted[i].1 as usize]).ok();
            }
        }
        crate::info!("NPC AI: {reads} reads, {:.0} ms of the card", card as f32 / 1000.0);
        // As asked for: the graph numbers its meshes by it.
        out.into_iter().flatten().collect()
    }

    /// The nav graph of an area: its pieces assembled, doors joined and placed, locks.
    fn assemble(&self, request: &NavRequest) -> (NavGraph, usize) {
        let t = crate::now_us();
        let pieces = self.read(request);
        let read = crate::now_us() - t;
        let input: Vec<(&NavMeshRecord, Option<u32>, Option<Space>)> = pieces.iter().flatten().map(|(r, c, s)| (r, *c, *s)).collect();
        let mut nav = NavGraph::assemble(&input);
        nav.join_doors(&input, |d| self.teleports.get(&d).copied());
        nav.place_doors(|d| self.positions.get(&d).copied());
        for &(d, l) in &self.locks {
            nav.door_locks.insert(d, l);
        }
        nav.disabled_doors = self.disabled.iter().copied().collect();
        crate::info!("NPC AI: {} pieces read in {:.0} ms, joined in {:.0} ms", pieces.len(), read as f32 / 1000.0, (crate::now_us() - t - read) as f32 / 1000.0);
        (nav, pieces.len())
    }
}

/// Seconds walked at a time of a passed hour, and how many before the clock is looked at.
const PASS_STEP: f32 = 0.25;
const PASS_CHUNK: f32 = 2.0;
/// Farther than this an actor is taken to be out of the player's sight.
const UNSEEN: f32 = 6000.0;

/// The actors that stand still this step, whatever their package asks, and the doors
/// that open in place where the player is: by reference, whether each stands fully open.
struct Standing<'a> {
    held: std::collections::HashSet<FormId>,
    leaves: &'a HashMap<u32, bool>,
    /// The closed ones walked up to, to be opened after the step.
    asked: Vec<u32>,
}

impl fnv_ai::Mover for Standing<'_> {
    /// A walker opens the door in its way and waits until it stands open, as NVForever's
    /// engine has it (residents.rs `open_door`). One not drawn is gone through as before.
    fn open(&mut self, _: FormId, door: u32) -> bool {
        match self.leaves.get(&door) {
            Some(false) => {
                self.asked.push(door);
                false
            }
            _ => true,
        }
    }

    fn walk(&mut self, actor: FormId, walker: &mut fnv_nav::follow::Walker, _: &fnv_nav::NavGraph, _: f32) -> Option<fnv_nav::follow::WalkEvent> {
        self.held.contains(&actor).then(|| {
            walker.moving = false;
            fnv_nav::follow::WalkEvent::Moved
        })
    }
}

/// Within this of its package's place an actor is about it already.
const ABOUT: f32 = 4096.0;

/// One on its way out of the player's surroundings: where to, and when it is there (days
/// of the game's calendar).
struct Away {
    to: fnv_nav::Place,
    due: f64,
}

/// The days a walk from `from` to `to` takes: 86.8 units a second at TimeScale 30, the way
/// a third longer than the straight line; an hour between places with no line between them.
fn walk_days(from: &fnv_nav::Place, to: &fnv_nav::Place) -> f64 {
    if from.space != to.space {
        return 1.0 / 24.0;
    }
    f64::from(fnv_ai::goal::dist(from.pos, to.pos)) * 1.33 / 86.8 * 30.0 / 86400.0
}

/// The fixed place `actor`'s Travel package `package` ends at.
fn travels_to(g: &fnv_game::Game<'static>, actor: FormId, package: &FormId) -> Option<fnv_nav::Place> {
    g.package_def(package).filter(|d| d.ty == PackageType::Travel)?;
    leads_to(g, actor, package)
}

/// The fixed place `actor`'s package `package` is about, whatever is done there; not
/// beside somebody.
fn leads_to(g: &fnv_game::Game<'static>, actor: FormId, package: &FormId) -> Option<fnv_nav::Place> {
    let def = g.package_def(package)?;
    // Home, where the editor put him: most fall back to such a package when a quest is done
    // with them (`DefaultStayAtEditorLocation`), and nobody went.
    if matches!(def.location.map(|l| l.kind), Some(LocationKind::NearEditor)) {
        return fnv_ai::goal::editor_place_of(g, actor);
    }
    let dest = match def.location.map(|l| l.kind) {
        Some(LocationKind::NearReference(r)) => r,
        Some(LocationKind::NearLinked) => g.world.placed.get(actor).and_then(|r| r.linked),
        _ => None,
    };
    let someone = |r: FormId| r == FormId::PLAYER_REF || g.world.placed.get(r).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE"));
    dest.filter(|&r| !someone(r)).and_then(|r| fnv_ai::goal::place_of_ref(g, r))
}

pub struct GameAi {
    pieces: std::sync::Arc<Pieces>,
    pub area: Option<Area>,
    /// An area being assembled on its thread (it took 0.1-1.5 s on the Vita's main thread,
    /// 2026-11-28): the graph, its piece count and the milliseconds it took.
    pending: Option<(NavRequest, std::sync::mpsc::Receiver<(NavGraph, usize, f32)>)>,
    /// An assembled graph waiting to go in use.
    ready: Option<(NavRequest, (NavGraph, usize, f32))>,
    nav: NavGraph,
    /// Those let go on their way somewhere ([`GameAi::sent_off`]); none looked for yet.
    away: Option<HashMap<FormId, Away>>,
    route: BTreeSet<Key>,
    wanted_route: BTreeSet<Key>,
    /// Whose ways are among what is wanted and not in the graph yet: they alone wait for it
    /// (everyone in the area stood still for the seconds the graph takes).
    waiting: BTreeSet<FormId>,
    /// The places behind the area's doors (piece keys, [`Pieces::linked`]).
    linked: BTreeSet<Key>,
    /// Those new here on a trip of the player's, still to be put where their package's walk
    /// ends, the nearest first ([`GameAi::place_arrivals`]).
    arrivals: std::collections::VecDeque<FormId>,
    /// Those here whose turn to take up their package on the graph in use is still to come, the
    /// nearest first; for those who were on the one before, where the game had them as the
    /// graph changed ([`GameAi::step`]).
    turns: std::collections::VecDeque<(FormId, Option<[f32; 3]>)>,
    /// An area was taken up since the last step ([`GameAi::enter`]).
    entered: bool,
    /// Seconds to the next look at who is where (process levels).
    level_check: f32,
    /// Until the walks' costs are logged again (test builds).
    #[cfg(feature = "devscript")]
    costs_in: f32,
    /// Seconds of walking owed for hours waited or slept.
    owed: f32,
    /// Lines for the log, handed over by the next step.
    notes: Vec<String>,
    /// The cooked furniture's markers by reference, until the first area hands them to
    /// the AI ([`Markers`]).
    markers: Vec<(u32, u8)>,
    /// Where the player sees from.
    pub viewer: Option<(nvv_cooked::interiors::Place, [f32; 3])>,
    pub ai: fnv_ai::Ai,
    /// Actors with no walk or run clip (the ravens, the turrets, the spore plants, Mr.
    /// House): handed to the AI rooted, so no package, sandbox or push moves them; their
    /// scripts still run [NVForever actor-behaviour.md: the ravens slid about their sandbox
    /// in the idle pose; the owner saw them sit still in the game, `Ai::root`].
    pub cannot_walk: std::collections::HashSet<u32>,
    /// The doors that open in place near the player, by reference: whether each stands
    /// fully open (`crate::gameobjects::ObjectDriver::leaves`).
    pub leaves: HashMap<u32, bool>,
    /// Actors held where they are while the port plays a clip that moves them (getting
    /// off furniture): their feet and heading, put back after each AI step.
    pub held: std::collections::HashMap<u32, ([f32; 3], f32)>,
}

/// The marker IDs of each furniture base, from the cooked pieces of it: nobody picks a
/// crucifix (marker 10) for a seat of its own accord [NVForever fnv_ai::furniture].
struct Markers(std::collections::HashMap<FormId, Vec<u8>>);

impl Markers {
    fn of(g: &fnv_game::Game, refs: Vec<(u32, u8)>) -> Markers {
        let mut by: std::collections::HashMap<FormId, Vec<u8>> = Default::default();
        for (r, marker) in refs {
            let Some(p) = g.world.placed.get(FormId(r)) else { continue };
            let list = by.entry(p.base).or_default();
            if !list.contains(&marker) {
                list.push(marker);
            }
        }
        Markers(by)
    }
}

impl fnv_sim::furniture_facts::FurnitureFacts for Markers {
    fn marker_ids(&self, base: FormId) -> Option<&[u8]> {
        self.0.get(&base).map(Vec::as_slice)
    }

    // Which skeletons have clips for which piece is not cooked: everyone stays eligible.
    fn fit(&self, _: fnv_sim::furniture_facts::ActorKind, _: &str, _: FormId) -> fnv_sim::furniture_facts::Fit {
        fnv_sim::furniture_facts::Fit::Unknown
    }
}

/// The reference and marker of each cooked piece of furniture (`actors/furniture.txt`).
fn read_markers(cooked: &Path) -> Vec<(u32, u8)> {
    parse_markers(nvv_cooked::files::lines(cooked.join("actors").join("furniture.txt")).unwrap_or_default().lines())
}

fn parse_markers(lines: nvv_cooked::table::Lines) -> Vec<(u32, u8)> {
    lines.filter_map(|l| Some((l.hex(0)?, l.int(6)?))).collect()
}

#[cfg(test)]
mod marker_tests {
    #[test]
    fn a_furniture_line_gives_its_reference_and_marker() {
        let text = "0007F69E I0007EA61 -575 -4060 8258 4.712 12 s Chair\nbad\n0007F6A0 W000DA726 1 2 3 0.5 10 s Cross\n";
        assert_eq!(super::parse_markers(nvv_cooked::table::lines(text)), vec![(0x7F69E, 12), (0x7F6A0, 10)]);
    }
}

/// Where the people's AI spends its time, in microseconds (`world.rs` `AI_NPC_PARTS` names the parts).
pub static AI_NPC_US: [std::sync::atomic::AtomicU64; 7] = [const { std::sync::atomic::AtomicU64::new(0) }; 7];

/// Where a step's time went, for a slow one's line (the lab's log).
#[cfg(feature = "devscript")]
static STEP_PARTS: std::sync::Mutex<Vec<(&'static str, u64)>> = std::sync::Mutex::new(Vec::new());

/// `name` took from `from` (µs) until now.
#[allow(unused_variables)]
fn step_part(name: &'static str, from: u64) {
    #[cfg(feature = "devscript")]
    STEP_PARTS.lock().unwrap_or_else(|p| p.into_inner()).push((name, crate::now_us().saturating_sub(from)));
}

impl GameAi {
    /// Reads the pieces' index and the door facts (100 KiB); None without them.
    pub fn load(cooked: &Path) -> Option<GameAi> {
        // Whose way takes long is said in the log (`World::people_back`).
        fnv_nav::path::probe::enable();
        let dir = cooked.join("nav");
        let bytes = nvv_cooked::files::read(dir.join("nvf.idx")).ok()?;
        let (index, how) = nvv_gamedata::read_nav(&bytes).inspect_err(|e| crate::warn!("NPC AI: nav/nvf.idx: {e}")).ok()?;
        let (entries, (tele, pos, locks, disabled)): Index = index;
        let pieces = Pieces {
            bin: dir.join("nvf.bin"),
            index: entries.into_iter().map(|(k, o, n)| (k, (o, n))).collect(),
            teleports: tele.into_iter().map(|(d, to, a, h, s)| (d, (to, a, h, s))).collect(),
            positions: pos.into_iter().collect(),
            locks,
            disabled,
            how,
        };
        Some(GameAi { pieces: std::sync::Arc::new(pieces), area: None, pending: None, ready: None, nav: NavGraph::default(), arrivals: Default::default(), entered: false, turns: Default::default(), away: None, route: BTreeSet::new(), wanted_route: BTreeSet::new(), waiting: BTreeSet::new(), linked: BTreeSet::new(), owed: 0.0, notes: Vec::new(), markers: read_markers(cooked), viewer: None, level_check: 0.0, #[cfg(feature = "devscript")] costs_in: 2.0, ai: fnv_ai::Ai::new(fnv_ai::AiConfig::default()), cannot_walk: Default::default(), leaves: Default::default(), held: Default::default() })
    }

    /// The graph's doors as the game has them now: a lock a script or a pick changed or one
    /// only the door's other half holds, a door enabled or disabled. The pieces were cooked
    /// with the authored ones. Nothing is looked at while no such thing changed.
    fn doors_in_line(&mut self, g: &mut fnv_game::Game<'static>) {
        let locks = self.ai.apply_door_locks(g, &mut self.nav);
        let there = self.ai.apply_door_presence(g, &mut self.nav);
        if let (Some(a), b) | (b, Some(a)) = (locks, there) {
            let n = a.len() + b.map_or(0, |b| b.len());
            self.notes.push(format!("NPC AI: doors changed: {} locked, {} not there; {n} actors plan again", self.nav.door_locks.len(), self.nav.disabled_doors.len()));
        }
        // Navmeshes scripts switch, objects that bar the way and come and go, and a closed
        // door in a refused way that has opened (NVForever residents.rs `switch_navmeshes`).
        if let Some(a) = self.ai.apply_navmesh_switches(g, &mut self.nav) {
            self.notes.push(format!("NPC AI: scripts switched navmeshes; {} actors plan again", a.len()));
        }
        if let Some(a) = self.ai.apply_doors_opened(g) {
            self.notes.push(format!("NPC AI: a door that barred a way is open; {} actors choose again", a.len()));
        }
        if let Some((which, a)) = self.ai.apply_obstacles(g, &mut self.nav) {
            self.notes.push(format!("NPC AI: {} obstacles come or gone; {} actors plan again", which.len(), a.len()));
        }
    }

    /// The way from `from` to `to` over the navmesh in use, for a chase through a load door (and the test script's `walk`): the
    /// corners to walk to in this place, and the load door that ends them.
    pub fn way_between(&self, from: (nvv_cooked::interiors::Place, [f32; 3]), to: (nvv_cooked::interiors::Place, [f32; 3])) -> Result<(Vec<[f32; 3]>, Option<u32>), String> {
        let at = |(p, pos): (nvv_cooked::interiors::Place, [f32; 3])| fnv_nav::Place {
            space: match p {
                nvv_cooked::interiors::Place::Exterior(w) => Space::World(w),
                nvv_cooked::interiors::Place::Interior(c) => Space::Interior(c),
            },
            pos,
        };
        let (from, to) = (at(from), at(to));
        let path = match self.nav.find_path(from, to, &fnv_nav::PathParams::default()) {
            Ok(path) => path,
            // Beyond the loaded cells: to the place nearest it that can be walked to from here;
            // the way is asked again as the player goes, and more cells are in by then.
            Err(e) if from.space == to.space => {
                let start = self.nav.locate(from.space, from.pos, 200.0).ok_or_else(|| e.to_string())?;
                let area = self.nav.area[start as usize];
                let away = |p: [f32; 3]| (p[0] - to.pos[0]).hypot(p[1] - to.pos[1]);
                let near = (0..self.nav.area.len() as u32)
                    .filter(|&t| self.nav.area[t as usize] == area)
                    .map(|t| self.nav.centre(t))
                    .min_by(|a, b| away(*a).total_cmp(&away(*b)))
                    .filter(|&p| away(p) + 100.0 < away(from.pos))
                    .ok_or_else(|| e.to_string())?;
                self.nav.find_path(from, fnv_nav::Place { space: from.space, pos: near }, &fnv_nav::PathParams::default()).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };
        let leg = path.legs.into_iter().next().ok_or("no leg")?;
        Ok((leg.points, leg.door.map(|d| d.door)))
    }

    pub fn pieces(&self) -> usize {
        self.pieces.index.len()
    }

    /// The places behind `area`'s doors (for whoever lists the actors to walk).
    pub fn linked_for(&self, area: Area) -> BTreeSet<(u32, i32, i32, u32)> {
        self.pieces.linked(area)
    }

    /// Whether an actor drawn in `place` at `pos` stands in one of `linked`.
    pub fn in_linked(linked: &BTreeSet<(u32, i32, i32, u32)>, place: nvv_cooked::interiors::Place, pos: [f32; 3]) -> bool {
        use nvv_cooked::interiors::Place;
        match place {
            Place::Interior(c) => linked.contains(&(0, 0, 0, c)),
            Place::Exterior(w) => {
                let (x, y) = cell_of(pos);
                linked.contains(&(w, x, y, 0))
            }
        }
    }

    /// Where the AI has an actor now: an interior, or a worldspace.
    pub fn place_of(&self, r: u32) -> Option<nvv_cooked::interiors::Place> {
        use nvv_cooked::interiors::Place;
        match self.ai.agents.get(&FormId(r))?.walker.space {
            Space::Interior(c) => Some(Place::Interior(c)),
            Space::World(w) => Some(Place::Exterior(w)),
        }
    }

    /// Each walker's process level by where it is (`fnv_ai::process`): high in the loaded
    /// area, every frame when its walk leads into it, else the low process (now and then)
    /// [after NVForever's engine, residents.rs `process_levels`]. Lines for the log (only
    /// the first few changes).
    fn levels(&mut self, g: &fnv_game::Game<'static>) -> Vec<String> {
        let Some(loaded) = self.ai.loaded().cloned() else { return Vec::new() };
        let mut out = Vec::new();
        let ids: Vec<FormId> = self.ai.agents.keys().copied().collect();
        for id in ids {
            let Some(a) = self.ai.agents.get(&id) else { continue };
            let high = loaded.holds(a.walker.space, a.walker.feet);
            let coming = !high
                && a.activity == fnv_ai::Activity::Travelling
                && a.walker.follower.as_ref().is_some_and(|f| f.path.legs.iter().skip(f.leg).any(|l| l.points.iter().any(|p| loaded.holds(l.space, *p))));
            let level = if high {
                fnv_ai::ProcessLevel::High
            } else if coming {
                fnv_ai::ProcessLevel::Coming
            } else {
                fnv_ai::ProcessLevel::MidHigh
            };
            if self.ai.set_level(g, id, level) && out.len() < 4 {
                let what = match level {
                    fnv_ai::ProcessLevel::High => "is in the loaded area",
                    fnv_ai::ProcessLevel::Coming => "is on its way into the loaded area",
                    _ => "walks behind a door (low process)",
                };
                out.push(format!("NPC AI: {} {what}", g.data.name(id)));
            }
        }
        out
    }

    /// The player is in `area`: its graph is assembled on a thread of its own when it is
    /// not the one in use or on its way. Returns whether one is ready to put in use
    /// ([`GameAi::enter`]). `behind_picture`: a loading picture is up, so the thread goes ahead of
    /// the loaders: behind them it took 2 to 7 s, and everyone stood still that long after an
    /// arrival (the Vita, 2026-12-25).
    pub fn want(&mut self, area: Area, behind_picture: bool) -> bool {
        // Drain the current worker before starting another. Dropping its receiver
        // does not stop it: rapid cell changes used to build several graphs at once.
        self.take_ready();
        let route = if self.area == Some(area) { &self.wanted_route } else { &BTreeSet::new() };
        if self.ready.as_ref().is_some_and(|r| r.0.area != area || &r.0.route != route) {
            self.ready = None;
        }
        if self.area == Some(area) && &self.route == route {
            self.ready = None;
            return false;
        }
        if self.pending.is_none() && self.ready.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let pieces = self.pieces.clone();
            let request = NavRequest { area, route: route.clone() };
            let worker_request = request.clone();
            let spawned = std::thread::Builder::new().name("nv_navarea".into()).stack_size(512 * 1024).spawn(move || {
                #[cfg(target_os = "vita")]
                if behind_picture {
                    crate::cpu::ahead_of_loaders();
                } else {
                    crate::cpu::background();
                }
                let t = crate::now_us();
                let (nav, n) = pieces.assemble(&worker_request);
                let _ = tx.send((nav, n, (crate::now_us() - t) as f32 / 1000.0));
            });
            if spawned.is_ok() {
                self.pending = Some((request, rx));
            } else if self.area == Some(area) {
                self.wanted_route.clone_from(&self.route);
            }
        }
        self.ready.is_some()
    }

    /// Whether the pending area's graph has arrived (kept for [`GameAi::enter`]).
    fn take_ready(&mut self) -> bool {
        if self.ready.is_some() {
            return true;
        }
        let Some((_, rx)) = &self.pending else { return false };
        match rx.try_recv() {
            Ok(r) => {
                let (request, _) = self.pending.take().unwrap();
                self.ready = Some((request, r));
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.pending = None;
                false
            }
        }
    }

    /// The graph assembled for the player's area goes in use, and the AI is given the
    /// actors there that NVForever has present and alive (`actors`: reference, where New
    /// Vitas has it). An actor already walking keeps on from where it is; one gone from the
    /// area is let go. A line for the log.
    ///
    /// `arriving`: the player came by a load door or a fast travel: the actors new to the
    /// AI near the destination are put where their package's walk ends, as the original
    /// shows them (`Ai::arrive`, NVForever fnv-ai arrive.rs: Sunny already behind the
    /// saloon, Boone at his post).
    pub fn enter(&mut self, g: &mut fnv_game::Game<'static>, actors: &[(u32, [f32; 3], bool)], arriving: bool) -> Option<String> {
        let t = crate::now_us();
        // Where its time goes, for the log's line: the graph and its doors, those let go, those
        // kept or taken on, those put at their package's place, the rest.
        let (mut parts, mut last) = ([0u64; 5], t);
        let mut part = |k: usize| {
            let now = crate::now_us();
            parts[k] = now.saturating_sub(last);
            last = now;
        };
        let (NavRequest { area, route }, (nav, pieces, ms_nav)) = self.ready.take()?;
        let tris = nav.tris.len();
        self.nav = nav;
        self.furniture_facts(g);
        self.ai.graph_replaced();
        self.doors_in_line(g);
        self.area = Some(area);
        self.wanted_route = route.clone();
        self.route = route;
        let (space, cells) = match area {
            Area::Int(c) => (Space::Interior(c), Default::default()),
            Area::Ext(w, x, y) => (Space::World(w), (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (x + dx, y + dy))).collect()),
        };
        let loaded = fnv_ai::LoadedArea { space, cells };
        self.linked = self.pieces.linked(area);
        part(0);
        // Who walks here: those in the area and behind its doors, present and alive.
        let here: Vec<u32> = actors
            .iter()
            .filter(|(r, p, behind)| {
                let id = FormId(*r);
                (*behind || loaded.holds(space, *p)) && g.present(id) && !g.is_dead(id)
            })
            .map(|(r, ..)| *r)
            .collect();
        let gone: Vec<FormId> = self.ai.agents.keys().filter(|a| !here.contains(&a.0)).copied().collect();
        self.sent_off(g, &gone, &here);
        for a in &gone {
            self.ai.agents.remove(a);
        }
        self.ai.set_loaded(Some(loaded));
        part(1);
        let mut added = 0;
        let mut new_ones = Vec::new();
        let mut turns: Vec<(FormId, Option<[f32; 3]>)> = Vec::new();
        for &r in &here {
            let id = FormId(r);
            if self.ai.agents.contains_key(&id) {
                // The graph changed under it: its way is planned again in its turn
                // ([`GameAi::plan_again`]); what it does, its seat too, it goes on with till
                // then. One behind a door plans nothing until it is updated there: at once.
                let a = self.ai.agents.get_mut(&id).expect("listed");
                (a.walker.tri, a.walker.follower, a.walker.turning, a.walker.moving) = (fnv_nav::graph::NONE, None, false, false);
                if self.ai.loaded().is_some_and(|l| l.holds(self.ai.agents[&id].walker.space, self.ai.agents[&id].walker.feet)) {
                    self.write_walk(g, id);
                    turns.push((id, g.world.peek(id).map(|s| s.pos)));
                } else {
                    self.write_walk(g, id);
                    self.ai.relocate(g, id);
                }
            } else if self.ai.add(g, id).is_ok() {
                added += 1;
                if self.cannot_walk.contains(&r) {
                    self.root(g, id);
                } else {
                    new_ones.push(id);
                }
            }
        }
        part(2);
        // The nearest first.
        if let Some((_, eye)) = self.viewer {
            let far = |id: &FormId| actors.iter().find(|a| a.0 == id.0).map_or(f32::INFINITY, |a| (0..3).map(|k| (a.1[k] - eye[k]).powi(2)).sum());
            new_ones.sort_by(|a, b| far(a).total_cmp(&far(b)));
            turns.extend(new_ones.iter().map(|id| (*id, None)));
            turns.sort_by(|a, b| far(&a.0).total_cmp(&far(&b.0)));
        } else {
            turns.extend(new_ones.iter().map(|id| (*id, None)));
        }
        // Already where their package has them, on a trip of the player's: from the next frame
        // on, as many as each has time for ([`GameAi::place_arrivals`]). This one has the
        // graph and the list of people to pay for (41 ms in one frame at Nipton, then the
        // step on top of it: 81 ms on the Vita, 2026-12-24).
        self.arrivals = if arriving { new_ones.iter().copied().collect() } else { Default::default() };
        let arrived = self.arrivals.len();
        self.entered = true;
        part(3);
        // Their packages and ways, one a frame ([`GameAi::step`]).
        self.turns = turns.into();
        let _ = self.levels(g);
        self.level_check = 0.5;
        part(4);
        let split = parts.map(|p| format!("{:.1}", p as f32 / 1000.0)).join(" ");
        Some(format!(
            "NPC AI: area {area:?}: {pieces} navmesh pieces ({} behind its doors, {} for travel), {tris} triangles, {} doors (assembled on a thread in {ms_nav:.0} ms); {} actors walk ({added} new, {arrived} to be put at their package's place, {} let go), in {:.0} ms on the main thread ({split}: graph, let go, taken on, placed, levels)",
            self.linked.len(),
            self.route.len(),
            self.nav.stats.doors,
            self.ai.agents.len(),
            gone.len(),
            (crate::now_us() - t) as f32 / 1000.0
        ))
    }

    /// `id`, who walked on the graph before this one, takes up its package on this one from
    /// where it stands; `was`: where the game had it as the graph changed. Put somewhere else
    /// in the game since (a script's MoveTo), it goes on from there.
    fn plan_again(&mut self, g: &mut fnv_game::Game<'static>, id: FormId, was: [f32; 3]) {
        if !self.ai.agents.contains_key(&id) {
            return;
        }
        if g.world.peek(id).is_some_and(|s| s.pos == was) {
            self.write_walk(g, id);
        }
        self.ai.relocate(g, id);
    }

    /// `id`'s walk so far written into the world: `Ai::relocate` starts from the world's place,
    /// which the AI does not write every step (the NPCs jumped back a few steps at each new
    /// area, 2026-11-28).
    fn write_walk(&self, g: &mut fnv_game::Game<'static>, id: FormId) {
        let Some(a) = self.ai.agents.get(&id) else { return };
        let (feet, heading) = (a.walker.feet, a.walker.heading);
        // In the place it walks in (the actors behind the area's doors walk too: all of them
        // were put in the new area's cell, Easy Pete in the saloon at his porch's coordinates,
        // device log 2026-11-30).
        let cell = match a.walker.space {
            Space::Interior(c) => Some(FormId(c)),
            Space::World(w) => g.world.placed.world_cell_at(FormId(w), feet).or_else(|| g.world.peek(id).and_then(|s| s.cell)),
        };
        let _ = g.set_actor_place(id, cell, feet, heading);
    }

    /// The markers of the furniture bases, worked out once from the cooked list.
    fn furniture_facts(&mut self, g: &fnv_game::Game<'static>) {
        if !self.markers.is_empty() {
            let facts = Markers::of(g, std::mem::take(&mut self.markers));
            self.ai.set_furniture_facts(std::sync::Arc::new(facts));
        }
    }

    /// Puts those who wait for it where their package's walk ends, until [`ARRIVE_US`] of the
    /// frame are gone (22 people of Primm in one frame: 78 ms on the Vita, the user's play of
    /// 2026-12-24). Returns how many were put somewhere.
    fn place_arrivals(&mut self, g: &mut fnv_game::Game<'static>) -> usize {
        let Some(area) = self.area.filter(|_| !self.arrivals.is_empty()) else { return 0 };
        let t = crate::now_us();
        let linked = &self.linked;
        let near = |p: fnv_nav::Place| match (p.space, area) {
            (Space::Interior(c), Area::Int(a)) if c == a => true,
            (Space::Interior(c), _) => linked.contains(&(0, 0, 0, c)),
            (Space::World(w), _) => {
                let (x, y) = cell_of(p.pos);
                matches!(area, Area::Ext(aw, ax, ay) if aw == w && (x - ax).abs() <= GRID_REACH && (y - ay).abs() <= GRID_REACH) || linked.contains(&(w, x, y, 0))
            }
        };
        let mut put = 0;
        while let Some(id) = self.arrivals.pop_front() {
            put += usize::from(self.ai.arrive(g, &self.nav, id, &near).is_some());
            if crate::now_us().saturating_sub(t) >= ARRIVE_US {
                break;
            }
        }
        put
    }

    /// Those out of the player's surroundings with a way still to go (one sent home, a
    /// messenger): they are at its end once a walk there would have taken them. The
    /// original's low process walks them on [observed by NVForever, fnv-ai process.rs: a
    /// walk's pace, 86.8 units a second at TimeScale 30]; here nobody is walked without the
    /// navmesh under him, so only the end of the way is kept.
    fn sent_off(&mut self, g: &fnv_game::Game<'static>, gone: &[FormId], here: &[u32]) {
        let Ok(now) = g.world.calendar().map(|c| f64::from(c.days_passed)) else { return };
        // A saved game says who was under way, not since when.
        let first = self.away.is_none();
        let away = self.away.get_or_insert_with(HashMap::new);
        away.retain(|a, _| !here.contains(&a.0));
        let all: Vec<FormId> = if first { g.extra.keys().copied().filter(|a| *a != FormId::PLAYER_REF && !here.contains(&a.0)).collect() } else { gone.to_vec() };
        for a in all {
            let Some(extra) = g.extra.get(&a).filter(|e| !e.dead && !e.package_goal_met) else { continue };
            if !g.present(a) || g.is_teammate(a) {
                continue;
            }
            let Some(package) = extra.current_package else { continue };
            let Some(to) = leads_to(g, a, &package) else { continue };
            let Some(from) = fnv_ai::goal::place_of_ref(g, a) else { continue };
            // One about his place already, no traveller, stays where he is.
            if from.space == to.space && fnv_ai::goal::dist(from.pos, to.pos) < ABOUT && travels_to(g, a, &package).is_none() {
                continue;
            }
            away.insert(a, Away { to, due: now + walk_days(&from, &to) });
        }
    }

    /// Those of [`GameAi::sent_off`] now at the end of their way, out of the player's sight:
    /// put there in the game.
    pub fn arrivals(&mut self, g: &mut fnv_game::Game<'static>) -> Vec<FormId> {
        let Some(away) = self.away.as_mut().filter(|a| !a.is_empty()) else { return Vec::new() };
        let Ok(now) = g.world.calendar().map(|c| f64::from(c.days_passed)) else { return Vec::new() };
        let Some((place, eye)) = self.viewer else { return Vec::new() };
        let unseen = |p: &fnv_nav::Place| match (place, p.space) {
            (nvv_cooked::interiors::Place::Interior(c), Space::Interior(d)) => c != d,
            (nvv_cooked::interiors::Place::Exterior(w), Space::World(v)) => w != v || fnv_ai::goal::dist(p.pos, eye) > UNSEEN,
            _ => true,
        };
        let due: Vec<(FormId, fnv_nav::Place)> = away.iter().filter(|(_, a)| a.due <= now && unseen(&a.to)).map(|(r, a)| (*r, a.to)).collect();
        let mut put = Vec::new();
        for (r, to) in due {
            away.remove(&r);
            // Dead, gone or taken along meanwhile, or somewhere the player has it walking.
            if g.is_dead(r) || !g.present(r) || g.is_teammate(r) || self.ai.agents.contains_key(&r) {
                continue;
            }
            let cell = match to.space {
                Space::Interior(c) => Some(FormId(c)),
                Space::World(w) => g.world.placed.world_cell_at(FormId(w), to.pos),
            };
            if cell.is_some() && g.set_actor_place(r, cell, to.pos, 0.0).is_ok() {
                put.push(r);
            }
        }
        put
    }

    /// Extend the graph towards fixed travel markers just outside the loaded grid.
    /// A missing piece would otherwise make the rules block the package for an hour.
    fn plan_travel(&mut self, g: &fnv_game::Game<'static>) {
        let Some(Area::Ext(world, cx, cy)) = self.area else { return };
        if self.wanted_route.len() == ROUTE_PIECES && self.wanted_route == self.route {
            return;
        }
        let space = Space::World(world);
        let in_grid = |x: i32, y: i32| (x - cx).abs() <= GRID_REACH && (y - cy).abs() <= GRID_REACH;
        for (&id, actor) in &self.ai.agents {
            let Some(extra) = g.extra.get(&id) else { continue };
            if actor.walker.space != space || actor.rooted {
                continue;
            }
            let (fx, fy) = cell_of(actor.walker.feet);
            // Include packages left blocked by an older save with the smaller graph.
            let current = extra.current_package.filter(|_| !extra.package_goal_met);
            for package in current.iter().chain(extra.package_blocked.keys()) {
                // Anywhere in a cell, or a fixed place; one indoors is walked to through its door.
                let (to, pos) = match g.package_def(package).and_then(|d| d.location).map(|l| l.kind) {
                    Some(LocationKind::InCell(Some(c))) => (fnv_ai::goal::space_of_cell(g.world.placed, c), None),
                    _ => {
                        let Some(p) = leads_to(g, id, package) else { continue };
                        // About his place already, no traveller: nothing to walk to.
                        if p.space == space && fnv_ai::goal::dist(p.pos, actor.walker.feet) < ABOUT && travels_to(g, id, package).is_none() {
                            continue;
                        }
                        (p.space, Some(p.pos))
                    }
                };
                let (at, room) = match (to, pos) {
                    (Space::Interior(c), _) => match self.pieces.door_into(world, c) {
                        Some(p) => (p, Some((0, 0, 0, c)).filter(|k| !self.linked.contains(k) && self.pieces.index.contains_key(k))),
                        None => continue,
                    },
                    (Space::World(w), Some(p)) if w == world => (p, None),
                    _ => continue,
                };
                let (tx, ty) = cell_of(at);
                let goal = (world, tx, ty, 0);
                if self.wanted_route.contains(&goal) && !self.route.contains(&goal) {
                    self.waiting.insert(id);
                }
                if in_grid(tx, ty) || self.wanted_route.contains(&goal) || !self.pieces.index.contains_key(&goal) {
                    continue;
                }
                if (tx - cx).abs().max((ty - cy).abs()) > ROUTE_REACH || (tx - fx).abs().max((ty - fy).abs()) > ROUTE_REACH {
                    continue;
                }
                let mut added: Vec<Key> = room.into_iter().filter(|k| !self.wanted_route.contains(k)).collect();
                for x in (fx.min(tx) - 1)..=(fx.max(tx) + 1) {
                    for y in (fy.min(ty) - 1)..=(fy.max(ty) + 1) {
                        let k = (world, x, y, 0);
                        if !in_grid(x, y) && self.pieces.index.contains_key(&k) && !self.wanted_route.contains(&k) {
                            added.push(k);
                        }
                    }
                }
                if self.wanted_route.len() + added.len() <= ROUTE_PIECES {
                    self.wanted_route.extend(added);
                    self.waiting.insert(id);
                }
            }
        }
    }

    /// An hour of a wait or a sleep passed: everyone's walks for it are owed.
    pub fn owe_hour(&mut self, g: &fnv_game::Game<'static>) {
        let scale = g.world.forms.global_by_edid(fnv_sim::clock::TIME_SCALE).map(|(id, v)| g.world.global(id).unwrap_or(v)).filter(|s| *s > 0.0).unwrap_or(30.0);
        let hour = (3600.0 / f64::from(scale)) as f32;
        self.owed = (self.owed + hour).min(hour * 2.0);
    }

    /// Whether walks of passed hours are owed ([`GameAi::owe_hour`]).
    pub fn owes(&self) -> bool {
        self.owed > 0.0
    }

    /// Walks what is owed for at most `ms`; it ends when nobody is on the way (`Ai::
    /// pass_time`; NVForever residents.rs `pass_hours`). True once nothing is owed.
    pub fn pass_owed(&mut self, g: &mut fnv_game::Game<'static>, ms: u64) -> bool {
        // Everyone has a way on this graph first.
        if self.owed > 0.0 {
            while let Some((id, kept)) = self.turns.pop_front() {
                if let Some(was) = kept {
                    self.plan_again(g, id, was);
                }
            }
        }
        let until = crate::now_us() + ms * 1000;
        while self.owed > 0.0 && crate::now_us() < until {
            self.owed -= PASS_CHUNK;
            if self.ai.pass_time(g, &self.nav, PASS_CHUNK, PASS_STEP) == 0 {
                self.owed = 0.0;
            }
        }
        self.owed <= 0.0
    }

    /// The hours owed but not walked are let go.
    pub fn forget_owed(&mut self) {
        self.owed = 0.0;
    }

    /// A script moved the clock by more than an hour: those the player cannot see (another
    /// place, or [`UNSEEN`] from [`GameAi::viewer`]) go where their package has them now
    /// (`Ai::hour_jumped`, NVForever residents.rs `after_hour_jump`).
    fn after_hour_jump(&mut self, g: &mut fnv_game::Game<'static>) {
        let Some(j) = g.take_hour_jump() else { return };
        let Some(eye) = self.viewer else { return };
        let here = match eye.0 {
            nvv_cooked::interiors::Place::Interior(c) => Space::Interior(c),
            nvv_cooked::interiors::Place::Exterior(w) => Space::World(w),
        };
        let unseen = |p: fnv_nav::Place| p.space != here || (0..3).map(|k| (p.pos[k] - eye.1[k]).powi(2)).sum::<f32>() > UNSEEN * UNSEEN;
        let put = self.ai.hour_jumped(g, &self.nav, &unseen);
        self.notes.push(format!("NPC AI: a script set the clock from {:.1} to {:.1}: {} of {} actors put at their package's place", j.from, j.to, put.len(), self.ai.agents.len()));
    }

    /// Whom a script put somewhere else this frame (MoveTo) has no walk to go on with: one step
    /// more of the old one wrote its place back over the new, before `World::follow_script_moves`
    /// read it. Gloria, sent on foot as birds-of-a-feather moves her to the warehouse, stayed in
    /// the Silver Rush for good (device run r26q6). They are taken up again there, so the game's
    /// list of them is left as it is. What else hung on the old place goes by `Ai::relocate`: the
    /// seat, the packages out of reach from there, and for ten seconds nobody puts them at their
    /// package's place.
    fn let_go_of_moved(&mut self, g: &mut fnv_game::Game<'static>) {
        let moved: Vec<FormId> = g.teleported.iter().copied().collect();
        for r in moved {
            self.held.remove(&r.0);
            if self.ai.agents.contains_key(&r) {
                self.ai.relocate(g, r);
                self.ai.agents.remove(&r);
            }
        }
    }

    /// One update of the AI (its packages carried out, the walks taken a step).
    pub fn step(&mut self, g: &mut fnv_game::Game<'static>, dt: f32) -> Vec<String> {
        g.greet_budget_us = 4_000;
        #[cfg(feature = "devscript")]
        STEP_PARTS.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let from = crate::now_us();
        self.let_go_of_moved(g);
        // The frame before the first area is in has time for this.
        self.furniture_facts(g);
        let Some(area) = self.area else { return Vec::new() };
        // The people go on in the frame after the one that took up a new area.
        if std::mem::take(&mut self.entered) {
            return Vec::new();
        }
        // Where the step's time goes (`World::npc_ai`, the frame's parts 3 on).
        let t = crate::now_us();
        step_part("before", from);
        self.plan_travel(g);
        step_part("travel", t);
        if self.wanted_route != self.route && self.pending.is_none() && self.ready.is_none() {
            self.want(area, false);
        }
        // Let the worker finish before asking the AI to run a package outside the graph: those
        // whose way it is sit this step out.
        let mut out = Vec::new();
        if self.wanted_route == self.route {
            let t = crate::now_us();
            self.place_arrivals(g);
            step_part("arrivals", t);
            let t = crate::now_us();
            self.after_hour_jump(g);
            step_part("hour", t);
            // One a frame takes up its package on this graph, the others stand meanwhile. All
            // those of an area that stayed did in one step, at each cell the player walked into
            // and each door: 40 to 90 ms (the user's play, 2026-12-24).
            if let Some((id, Some(was))) = self.turns.pop_front() {
                let t = crate::now_us();
                self.plan_again(g, id, was);
                step_part("package again", t);
            }
        }
        out.extend(self.turns.iter().filter_map(|(id, _)| self.ai.agents.remove_entry(id)));
        if self.wanted_route != self.route {
            out.extend(self.waiting.iter().filter_map(|id| self.ai.agents.remove_entry(id)));
        } else {
            self.waiting.clear();
        }
        #[allow(unused_mut)]
        let mut lines = self.step_ready(g, dt, t);
        self.ai.agents.extend(out);
        #[cfg(feature = "devscript")]
        if crate::now_us().saturating_sub(from) > 11_000 {
            let parts = STEP_PARTS.lock().unwrap_or_else(|p| p.into_inner());
            let each: Vec<String> = parts.iter().filter(|p| p.1 >= 500).map(|p| format!("{} {:.1}", p.0, p.1 as f32 / 1000.0)).collect();
            lines.push(format!("People's step took {:.1} ms: {}", crate::now_us().saturating_sub(from) as f32 / 1000.0, each.join(", ")));
        }
        lines
    }

    /// [`GameAi::step`] for everyone whose way is in the graph.
    fn step_ready(&mut self, g: &mut fnv_game::Game<'static>, dt: f32, mut t: u64) -> Vec<String> {
        let mut mark = |k: usize| {
            let now = crate::now_us();
            AI_NPC_US[k].fetch_add(now.saturating_sub(t), std::sync::atomic::Ordering::Relaxed);
            step_part(["places, held", "walks", "talk", "seats, rest"][k - 3], t);
            t = now;
        };
        self.level_check -= dt;
        let mut lines = if self.level_check <= 0.0 {
            self.level_check = 0.5;
            self.levels(g)
        } else {
            Vec::new()
        };
        self.doors_in_line(g);
        // One talking, greeted or waiting to be talked to stands where it is (NVForever
        // residents.rs `held_by_talk`).
        let held = self.ai.agents.keys().copied().filter(|&id| {
            (g.in_actor_conversation(id) && !g.conversation_moves(id)) || self.ai.holds_for_chat(id) || g.greets_player(id) || g.using_stimpak(id)
        }).collect();
        let mut mover = Standing { held, leaves: &self.leaves, asked: Vec::new() };
        mark(3);
        self.ai.update_moved(g, &self.nav, dt, &mut mover);
        mark(4);
        #[cfg(feature = "devscript")]
        {
            self.costs_in -= dt;
            if self.costs_in <= 0.0 {
                self.costs_in = 2.0;
                let own = &self.held;
                let costs: Vec<String> = self.ai.take_costs(5).into_iter().filter(|c| c.1.us > 4000).map(|(id, c, doing)| {
                    format!("{} {:.0} ms ({:.0} at once), {} searches ({} failed){} {doing}", g.data.name(id), c.us as f32 / 1000.0, c.most_us as f32 / 1000.0, c.searches, c.failed,
                        if own.contains_key(&id.0) { ", moved by the fight," } else { "" })
                }).collect();
                let mut scripts: Vec<_> = g.ref_script_times.replace(Default::default()).into_iter().flatten().collect();
                scripts.sort_by_key(|s| std::cmp::Reverse(s.1.0));
                if scripts.iter().map(|s| s.1.0).sum::<u32>() > 60_000 {
                    let dear: Vec<String> = scripts.iter().take(8).map(|(id, (us, runs))| format!("{} {:.0} ms in {runs}", g.data.name(*id), *us as f32 / 1000.0)).collect();
                    lines.push(format!("Object scripts of 2 s: {} of them, {}", scripts.len(), dear.join("; ")));
                }
                if !costs.is_empty() {
                    lines.push(format!("Walk costs of 2 s: {}", costs.join("; ")));
                }
            }
        }
        for d in mover.asked {
            if g.set_ref_open(FormId(d), true) == Ok(true) {
                lines.push(format!("A walker opens door {d:08X}"));
            }
        }
        // Hellos to the player, talks between actors, idle chatter, words on what the
        // player does and on a fight near by, a script's Look (`fnv_ai::social`; the
        // original's Actor::StartGreetingPlayer @fnv 0x008bc3d0, fallout/ai/actor.cpp).
        self.ai.social(g, &self.nav, dt);
        mark(5);
        for (r, (feet, heading)) in &self.held {
            if let Some(a) = self.ai.agents.get_mut(&FormId(*r)) {
                a.walker.feet = *feet;
                a.walker.heading = *heading;
            }
        }
        // The furniture each actor's package has it on, told to the game (GetSitting,
        // IsCurrentFurnitureRef): Doc Mitchell in his chair for the opening's psych test
        // (VCG01DocMitchellChairTriggerSCRIPT). NVForever's engine does this as it seats
        // the body (nvf_play::furniture::set_use) [design: seated at once, no clips].
        let seats: Vec<(FormId, Option<FormId>)> = self.ai.agents.iter().map(|(id, a)| (*id, a.using)).collect();
        for (id, using) in seats {
            // The port tells the game the getting on and off (GetSitting 2 and 4).
            if self.held.contains_key(&id.0) || (using.is_some() && g.furniture_use(id).is_some_and(|u| Some(u.reference) == using)) {
                continue;
            }
            if g.furniture_use(id).map(|u| u.reference) != using {
                g.set_furniture_use(id, using.map(|f| fnv_game::game::FurnitureUse { reference: f, marker_id: 0, state: 3 }));
            }
        }
        // Why somebody stays where he is instead of going where his package says.
        for e in self.ai.events.iter() {
            if let fnv_ai::AiEvent::Unreachable { package, why } = &e.event {
                if lines.len() < 6 {
                    lines.push(format!("NPC AI: {} cannot get to the place of {package:?}: {why}", g.data.name(e.actor)));
                }
            }
        }
        self.ai.events.clear();
        lines.append(&mut self.notes);
        mark(6);
        lines
    }

    /// How `r`'s walk stands, and what holds it (tests).
    #[cfg(feature = "devscript")]
    pub fn describe(&self, g: &fnv_game::Game<'static>, r: u32) -> String {
        let id = FormId(r);
        let Some(a) = self.ai.agents.get(&id) else { return "not the AI's".to_string() };
        let holds: Vec<&str> = [
            ("talk", g.in_actor_conversation(id) && !g.conversation_moves(id)),
            ("chat", self.ai.holds_for_chat(id)),
            ("greeting", g.greets_player(id)),
            ("stimpak", g.using_stimpak(id)),
            ("clip", self.held.contains_key(&r)),
            ("way", self.waiting.contains(&id)),
            ("turn", self.turns.iter().any(|t| t.0 == id)),
        ].into_iter().filter(|h| h.1).map(|h| h.0).collect();
        let w = &a.walker;
        let way = w.follower.as_ref().map(|f| {
            let leg = f.path.legs.get(f.leg);
            format!("leg {} of {}, point {} of {}: {:?}, door stop {} {} of {:?}", f.leg, f.path.legs.len(), f.next, leg.map_or(0, |l| l.points.len()),
                leg.and_then(|l| l.points.get(f.next)).map(|p| p.map(|x| x.round())), f.stop, f.holding, leg.map(|l| &l.door_stops))
        });
        let said: Vec<String> = g.speech.iter().filter(|s| s.speaker == id).map(|s| format!("{:08X} {:.1} s left", s.info.0, s.remaining)).collect();
        format!("{:?}, held by {holds:?}, at {:?} speed {:.0} moving {} turning {} air {}, says {said:?}, way {way:?}", a.activity, w.feet.map(|x| x.round()), w.moving_speed(), w.moving, w.turning, w.air.is_some())
    }

    /// Where the AI has an actor: its feet and heading (the records' z rotation).
    pub fn feet(&self, r: u32) -> Option<([f32; 3], f32)> {
        self.ai.agents.get(&FormId(r)).map(|a| (a.walker.feet, a.walker.heading))
    }

    /// The actor stands at `feet` facing `heading` (got off furniture): its walk goes on
    /// from there.
    pub fn release_at(&mut self, r: u32, feet: [f32; 3], heading: f32) {
        self.held.remove(&r);
        if let Some(a) = self.ai.agents.get_mut(&FormId(r)) {
            a.walker.feet = feet;
            a.walker.heading = heading;
        }
    }

    /// The actor's walk goes on from `feet` (kept out of the player).
    pub fn set_feet(&mut self, r: u32, feet: [f32; 3]) {
        if let Some(a) = self.ai.agents.get_mut(&FormId(r)) {
            a.walker.feet = feet;
        }
    }

    /// The port took the actor over (a fight): it goes on from where the port leaves it.
    pub fn hand_back(&mut self, g: &mut fnv_game::Game<'static>, r: u32, feet: [f32; 3], heading: f32) {
        let id = FormId(r);
        let cell = g.world.peek(id).and_then(|s| s.cell);
        let _ = g.set_actor_place(id, cell, feet, heading);
        // Actor::StopCombat (ai/actor.cpp @fnv 0x008a06c0) ends a combat
        // procedure. Ordinary combat motion is not a scripted teleport.
        // Keep the walker in sync without clearing its package or starting
        // SCRIPT_MOVE_HOLD again every frame.
        if let Some(agent) = self.ai.agents.get_mut(&id) {
            if agent.walker.feet != feet {
                agent.walker.tri = fnv_nav::graph::NONE;
                agent.walker.feet = feet;
            }
            agent.walker.heading = heading;
        }
    }

    /// An actor that appeared while the area is up (the game created it): it walks as the
    /// others do from now on. False when there is no area yet (the next area entry takes it).
    pub fn add_actor(&mut self, g: &mut fnv_game::Game<'static>, r: u32) -> bool {
        let id = FormId(r);
        if self.area.is_none() || self.ai.agents.contains_key(&id) {
            return false;
        }
        if self.ai.add(g, id).is_err() {
            return false;
        }
        if self.cannot_walk.contains(&r) {
            self.root(g, id);
        }
        true
    }

    /// One that cannot walk stays where it is. A screen never turns either: one flagged
    /// Immobile whose Turning Speed is 0 (Mr. House's and Yes Man's), or a fixture that never
    /// fights (Mr. House's chamber, 30): as NVForever's own game has it (`residents.rs`
    /// `Residents::join`). Without it Mr. House went round after the player (2026-12-26).
    fn root(&mut self, g: &fnv_game::Game<'static>, id: FormId) {
        self.ai.root(g, id);
        let still = g.is_fixture(id)
            || g.world.peek(id).map(|s| s.base).is_some_and(|base| g.creature_turning_speed(base, id) == Some(0.0));
        if still {
            self.ai.fix_heading(id);
        }
    }

    /// Whether a place lies in the area the AI walks now.
    pub fn loaded_holds(&self, place: nvv_cooked::interiors::Place, pos: [f32; 3]) -> bool {
        use nvv_cooked::interiors::Place;
        let space = match place {
            Place::Interior(c) => Space::Interior(c),
            Place::Exterior(w) => Space::World(w),
        };
        self.ai.loaded().is_some_and(|l| l.holds(space, pos))
    }

    /// The actor died or was disabled: the AI lets it go.
    /// Pushes a standing actor `by` (x, y) over the navmesh (NVForever `Ai::push`: one in
    /// the world, alive, not on its way, on furniture, talking or fighting); how far it moved.
    pub fn push_actor(&mut self, g: &mut fnv_game::Game<'static>, r: u32, by: [f32; 2]) -> f32 {
        if self.held.contains_key(&r) || self.cannot_walk.contains(&r) {
            return 0.0;
        }
        self.ai.push(g, &self.nav, fnv_sim::FormId(r), by)
    }

    pub fn drop_actor(&mut self, r: u32) {
        self.ai.agents.remove(&FormId(r));
    }

    /// Actor `r` was moved at once to `feet` in `place` (a follower brought through a load
    /// door with the player, a script's MoveTo): its old walk is dropped and, when the
    /// loaded area holds where it is now, it walks on from there at once. True when it does.
    ///
    /// Actor::MoveActorAndFollowers (@fnv 0x008ad1c0, decomp src/fallout/ai/actor.cpp):
    /// each follower moved with its leader is set at its spot in the new space and then
    /// `Actor_ForceStopMoving`, `Actor_EndInterruptPackage` and its process's reset: it
    /// carries on with its package from there in the same frame, not once the next area
    /// loads (the port let it stand until the player's area changed again).
    pub fn rejoin(&mut self, g: &mut fnv_game::Game<'static>, r: u32, place: nvv_cooked::interiors::Place, feet: [f32; 3]) -> bool {
        self.held.remove(&r);
        self.drop_actor(r);
        if !self.loaded_holds(place, feet) || !g.present(FormId(r)) || g.is_dead(FormId(r)) {
            return false;
        }
        self.add_actor(g, r)
    }
}
