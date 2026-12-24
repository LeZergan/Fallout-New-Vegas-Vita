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
//! instead of the first of the next.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

type Game = Box<fnv_game::Game<'static>>;

/// What is handed over with the game.
pub enum Step {
    /// A step of the rules, that many seconds, and the settling of a detection round
    /// after it when one is due.
    Rules(f32, Option<Box<Settle>>),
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
}

/// What comes back with the game.
pub struct Done {
    pub game: Game,
    /// The people, and what their step has for the log.
    pub people: Option<(Box<crate::gameai::GameAi>, Vec<String>)>,
    pub settled: Option<Box<Settle>>,
    /// How long the step took, µs.
    pub us: u64,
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
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let mut settled = None;
                    let people = match step {
                        Step::Rules(seconds, settle) => {
                            crate::gamequestevents::frame(&mut game, true, false, seconds, &mut None);
                            settled = settle;
                            if let Some(s) = settled.as_mut() {
                                s.found = crate::gamecombat::settle(&mut game, &s.people, &s.hits, &mut s.checks, &mut s.log);
                            }
                            None
                        }
                        Step::People(mut people, seconds) => {
                            let lines = people.step(&mut game, seconds);
                            Some((people, lines))
                        }
                    };
                    Done { game, people, settled, us: crate::now_us() - t }
                }));
                crate::jobs::add_busy(crate::now_us() - t);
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
