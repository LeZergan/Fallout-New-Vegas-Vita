//! The game's rules beside the drawing: once a frame has decided what to draw, its next
//! step of NVForever's game (`Game::tick`: scripts, effects, needs, packages) runs on a
//! thread of its own on another core while the main thread draws. The main thread was full
//! at 33 ms a frame with the other cores nearly idle (the user, 2026-12-22).
//!
//! Nothing is shared: the game itself is handed over and handed back, and the frame waits
//! for it before anything asks the game again. The order of things is the one it had: the
//! step follows everything its frame did and comes before anything the next one does.
//!
//! The people's step (`GameAi::step`: packages, ways, walking, talk) goes the same way while
//! the main thread waits for the screen ([`Step::People`]): the last thing of a frame
//! instead of the first of the next. When the last frame waited too little for that (a fight
//! of twenty: 5 to 13 ms of every frame went by on it), it follows the rules' step instead,
//! while the frame draws.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

type Game = Box<fnv_game::Game<'static>>;

/// What is handed over with the game.
pub enum Step {
    /// A step of the rules, that many seconds, and the settling of a detection round
    /// after it when one is due; then the people's step, unless a talk or a menu came up.
    Rules(f32, Option<Box<Settle>>, Option<(Box<crate::gameai::GameAi>, f32)>),
    /// A step of the people of the area.
    People(Box<crate::gameai::GameAi>, f32),
}

/// The settling of a detection round, or of hits between two (`npcsense::settle_round`): 6 to 8 ms
/// of the main thread every 0.4 s before. The world takes up what it `found` in its next
/// frame.
pub struct Settle {
    pub people: Vec<crate::gamecombat::Seen>,
    /// Who was hit, by whom, and where that one stood.
    pub hits: Vec<(u32, u32, [f32; 3])>,
    pub checks: crate::gamecombat::FleeChecks,
    pub log: Vec<String>,
    pub found: Vec<(u32, u32, bool)>,
    /// How far it has come: a big fight's takes a few frames.
    pub at: crate::gamecombat::npcsense::Settling,
    pub done: bool,
}

/// What comes back with the game.
pub struct Done {
    pub game: Game,
    /// The people, and what their step has for the log (None: they were not stepped).
    pub people: Option<(Box<crate::gameai::GameAi>, Option<Vec<String>>)>,
    /// How long the people's step took, µs (part of `us`).
    pub people_us: u64,
    pub settled: Option<Box<Settle>>,
    /// How long the step took, µs.
    pub us: u64,
}

/// Test builds: how long the last step ran on a core, µs (its time less what it waited for one).
#[cfg(feature = "devscript")]
pub static RAN_US: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What a step brought back beside the game ([`Done`]).
pub struct Back {
    pub people: Option<(Box<crate::gameai::GameAi>, Option<Vec<String>>)>,
    pub settled: Option<Box<Settle>>,
    pub us: u64,
    pub people_us: u64,
}

pub struct RulesAside {
    to: SyncSender<(Game, Step)>,
    back: Receiver<std::thread::Result<Done>>,
}

/// Ahead of the loading workers and the main thread, behind the frame's helpers and the
/// sound: a helper's piece of the drawing is never kept waiting by a slow script.
const PRIORITY: i32 = 128;
/// The main thread, where the rules ran before, has 2 MiB; how much of it they use is
/// logged as it grows (`deepest`).
const STACK: usize = 1024 * 1024;

/// The calling thread's stack: its low end and size. None when the kernel does not tell.
#[cfg(feature = "devscript")]
fn stack_place() -> Option<(*mut u32, usize)> {
    let mut info = [0u32; 0x7C / 4];
    info[0] = 0x7C;
    // SceKernelThreadInfo: `stack` at 0x34, `stackSize` at 0x38.
    let ok = unsafe { crate::sys::sceKernelGetThreadInfo(crate::sys::sceKernelGetThreadId(), info.as_mut_ptr().cast()) } >= 0;
    (ok && info[13] != 0 && info[13] % 4 == 0 && info[14] > 65536).then_some((info[13] as usize as *mut u32, info[14] as usize))
}

#[cfg(feature = "devscript")]
const PAINT: u32 = 0x5AC3_96E1;

/// Marks the stack the thread has not used yet, but for the last 4 KiB (a guard there is
/// not ours) and the 16 KiB below here ([`stack_used`]; `sceKernelGetThreadStackFreeSize`
/// said 0).
#[cfg(feature = "devscript")]
fn paint_stack() {
    let Some((base, _)) = stack_place() else { return };
    let here = std::ptr::addr_of!(base) as usize;
    let words = (here - base as usize).saturating_sub(16 * 1024) / 4;
    for i in 1024..words {
        // SAFETY: the calling thread's own stack, well below where it stands.
        unsafe { std::ptr::write_volatile(base.add(i), PAINT) };
    }
}

/// The most of the calling thread's stack that was ever used since [`paint_stack`], bytes.
#[cfg(feature = "devscript")]
fn stack_used() -> usize {
    let Some((base, size)) = stack_place() else { return 0 };
    // SAFETY: as in `paint_stack`; the words are only read.
    let clean = (1024..size / 4).take_while(|&i| unsafe { std::ptr::read_volatile(base.add(i)) } == PAINT).count();
    size - 4096 - clean * 4
}

impl RulesAside {
    /// None: no such thread; the rules stay on the main one.
    pub fn start() -> Option<Self> {
        let (to, jobs) = sync_channel::<(Game, Step)>(1);
        let (done, back) = sync_channel(1);
        let spawned = std::thread::Builder::new().name("nv_rules".into()).stack_size(STACK).spawn(move || {
            crate::cpu::allow_cores();
            unsafe {
                crate::sys::sceKernelChangeThreadPriority(0, PRIORITY);
            }
            #[cfg(feature = "devscript")]
            paint_stack();
            #[cfg(feature = "devscript")]
            let (mut deepest, mut steps) = (0, 0u32);
            for (mut game, step) in jobs {
                let t = crate::now_us();
                #[cfg(all(feature = "devscript", target_os = "vita"))]
                let clock = || crate::cpu::RunSample::read(unsafe { crate::sys::sceKernelGetThreadId() }).map_or(0, |r| r.ran());
                #[cfg(all(feature = "devscript", target_os = "vita"))]
                let before = clock();
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let mut settled = None;
                    let mut people_from = t;
                    let people = match step {
                        Step::Rules(seconds, settle, people) => {
                            crate::gamequestevents::frame(&mut game, true, false, seconds, &mut None);
                            settled = settle;
                            if let Some(s) = settled.as_mut() {
                                s.done = crate::gamecombat::settle_some(&mut game, s);
                            }
                            people_from = crate::now_us();
                            people.map(|(mut people, seconds)| {
                                let free = game.dialogue.is_none() && game.top_menu().is_none() && !game.paused();
                                let lines = free.then(|| people.step(&mut game, seconds));
                                (people, lines)
                            })
                        }
                        Step::People(mut people, seconds) => {
                            let lines = people.step(&mut game, seconds);
                            Some((people, Some(lines)))
                        }
                    };
                    let now = crate::now_us();
                    Done { game, people, settled, us: now - t, people_us: now - people_from }
                }));
                crate::jobs::add_busy(crate::now_us() - t);
                #[cfg(all(feature = "devscript", target_os = "vita"))]
                RAN_US.store((clock() - before) as u32, std::sync::atomic::Ordering::Relaxed);
                if done.send(ran).is_err() {
                    return;
                }
                #[cfg(feature = "devscript")]
                {
                    // Now and then, and once the frame has its game.
                    steps += 1;
                    if steps % 1000 == 20 {
                        let used = stack_used();
                        if used > deepest + 16 * 1024 {
                            deepest = used;
                            crate::info!("Rules: {} KiB of their thread's {} KiB of stack used", used / 1024, STACK / 1024);
                        }
                    }
                }
            }
        });
        match spawned {
            Ok(_) => Some(Self { to, back }),
            Err(e) => {
                crate::warn!("Rules: no thread of their own ({e})");
                None
            }
        }
    }

    /// Hands `game` over for one step; both come back at once if the thread is gone.
    pub fn lend(&self, game: Game, step: Step) -> Result<(), (Game, Step)> {
        self.to.send((game, step)).map_err(|e| e.0)
    }

    /// The game again. Waits for the step to end.
    pub fn take_back(&self) -> Done {
        match self.back.recv().expect("the rules' thread answers") {
            Ok(done) => done,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
