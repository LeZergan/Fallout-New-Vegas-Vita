//! Packing and writing on the cores that are free, while the cook goes on.
//!
//! Packing is most of what the weapons, the loose things, the animated objects and the race
//! menu cost (42 to 73% of their time, on one core, 2026-12-26), and nothing waits for what it
//! makes. A file is handed over ([`later`]) and written by one of the workers; who reads files
//! of this cook back, and the end of the cook, waits for all of them ([`done`]).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    running: usize,
    failed: bool,
}

struct Workers {
    state: Mutex<State>,
    /// There is work, or room for more; and all is done.
    more: Condvar,
    less: Condvar,
    most: usize,
}

/// Counts a job off, also when it panicked.
struct Off<'a>(&'a Workers);

impl Drop for Off<'_> {
    fn drop(&mut self) {
        let mut s = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        s.running -= 1;
        s.failed |= std::thread::panicking();
        self.0.less.notify_all();
    }
}

fn workers() -> &'static Workers {
    static WORKERS: OnceLock<&'static Workers> = OnceLock::new();
    WORKERS.get_or_init(|| {
        let n = nvv_cook::shared::threads();
        let w: &'static Workers = Box::leak(Box::new(Workers { state: Default::default(), more: Condvar::new(), less: Condvar::new(), most: n * 2 }));
        for _ in 0..n {
            std::thread::spawn(move || loop {
                let job = {
                    let mut s = w.state.lock().unwrap_or_else(|p| p.into_inner());
                    while s.waiting.is_empty() {
                        s = w.more.wait(s).unwrap_or_else(|p| p.into_inner());
                    }
                    s.running += 1;
                    s.waiting.pop_front()
                };
                w.less.notify_all();
                let off = Off(w);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _off = off;
                    if let Some(job) = job {
                        job()
                    }
                }));
            });
        }
        w
    })
}

/// Has `job` done by a worker; waits only while many are waiting already.
pub fn later(job: impl FnOnce() + Send + 'static) {
    let w = workers();
    let mut s = w.state.lock().unwrap_or_else(|p| p.into_inner());
    while s.waiting.len() >= w.most {
        s = w.less.wait(s).unwrap_or_else(|p| p.into_inner());
    }
    s.waiting.push_back(Box::new(job));
    w.more.notify_one();
}

/// Waits until all that was handed over is done; panics when any of it failed (the worker
/// said why).
pub fn done() {
    let w = workers();
    let mut s = w.state.lock().unwrap_or_else(|p| p.into_inner());
    while !s.waiting.is_empty() || s.running > 0 {
        s = w.less.wait(s).unwrap_or_else(|p| p.into_inner());
    }
    let failed = s.failed;
    drop(s);
    assert!(!failed, "a cooked file could not be packed or written");
}

/// How often each file was handed over: one clip is cooked for several skeletons under one name, and the last
/// word stands, whichever worker ends first.
type Turn = Arc<Mutex<u64>>;
static TURNS: Mutex<Option<HashMap<PathBuf, Turn>>> = Mutex::new(None);

/// Has `to` written by a worker with what `make` gives. None: it is as the plain game's, and what an earlier turn
/// wrote there goes.
pub fn write(to: PathBuf, make: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) {
    let turn = TURNS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_default().entry(to.clone()).or_default().clone();
    let mine = {
        let mut t = turn.lock().unwrap_or_else(|p| p.into_inner());
        *t += 1;
        *t
    };
    later(move || {
        let made = make();
        let t = turn.lock().unwrap_or_else(|p| p.into_inner());
        if *t == mine {
            put(&to, made.as_deref()).expect("actor file");
        }
    });
}

fn put(to: &Path, made: Option<&[u8]>) -> std::io::Result<()> {
    match made {
        Some(bytes) => nvv_cook::over::write_whole(to, bytes),
        None => std::fs::remove_file(to).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    }
}

/// A file of an actor folder that is packed as it is written.
pub trait Packed: Send + 'static {
    fn packed(&self) -> Vec<u8>;

    /// It packed; None when `was`, the plain game's file of its name, holds the same.
    fn over(&self, was: &[u8]) -> Option<Vec<u8>> {
        nvv_cooked::codec::unless_same(was, || self.packed())
    }
}

impl Packed for nvv_cooked::actors::AnimFile {
    fn packed(&self) -> Vec<u8> {
        self.to_packed()
    }
}

impl Packed for nvv_cooked::actors::PartsFile {
    fn packed(&self) -> Vec<u8> {
        self.to_packed()
    }
}

impl Packed for nvv_cooked::actors::SkeletonFile {
    fn packed(&self) -> Vec<u8> {
        self.to_packed()
    }
}

impl Packed for nvv_cooked::actors::ModelFile {
    fn packed(&self) -> Vec<u8> {
        self.to_packed()
    }

    /// (The game's has its levels of detail already, which follow from the rest: `nvv_cook::people`.)
    fn over(&self, was: &[u8]) -> Option<Vec<u8>> {
        let same = nvv_cooked::actors::ModelFile::from_bytes(was).is_ok_and(|mut w| {
            w.levels.clone_from(&self.levels);
            let ends = |m: &Self| [m.min, m.max].map(|p| p.map(f32::to_bits));
            w == *self && ends(&w) == ends(self)
        });
        (!same).then(|| self.packed())
    }
}

#[cfg(test)]
mod tests {
    use nvv_cooked::actors::ModelFile;
    use super::Packed;

    #[test]
    fn all_is_written_when_done_says_so() {
        let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..500 {
            let n = n.clone();
            super::later(move || {
                std::thread::yield_now();
                n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
        }
        super::done();
        assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 500);
    }

    #[test]
    fn the_last_turn_of_a_file_stands_and_leaves_none_that_is_the_games() {
        let dir = std::env::temp_dir().join(format!("nvv-packing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        for i in 0..40u8 {
            // (The earlier the turn, the longer it takes.)
            let wait = move || std::thread::sleep(std::time::Duration::from_millis(u64::from(40 - i) / 4));
            super::write(a.clone(), move || {
                wait();
                Some(vec![i])
            });
            super::write(b.clone(), move || {
                wait();
                (i < 39).then(|| vec![i])
            });
        }
        super::done();
        assert_eq!(std::fs::read(&a).unwrap(), [39]);
        assert!(!b.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_model_the_game_has_is_not_made_again_whatever_its_levels() {
        let batch = nvv_cooked::actors::ActorBatch { texture: 0, alpha: 0, alpha_ref: 0, vertices: vec![1; nvv_cooked::actors::VERTEX_BYTES * 3], indices: vec![0, 1, 2] };
        let m = ModelFile { palette: vec![0], textures: vec!["a".into()], batches: vec![batch], ..Default::default() };
        let game = ModelFile { levels: vec![[vec![0, 1, 2], Vec::new(), Vec::new()]], ..m.clone() };
        assert!(m.over(&game.to_packed()).is_none());
        let other = ModelFile { max: [1.0; 3], ..m.clone() };
        assert_eq!(other.over(&game.to_packed()), Some(other.to_packed()));
    }
}
