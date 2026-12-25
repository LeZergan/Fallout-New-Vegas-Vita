//! A [`LooseWorld`] whose step runs on another thread while the frame is drawn. The step took
//! 3 ms of the main thread on average and up to 13 for the loose objects, up to 28 for the
//! pieces of the blown up (the Vita, 2026-12-25), with the other cores nearly idle.
//!
//! Nothing is shared: the world is handed over whole and comes back at its first use, which
//! waits for the step to end. A step no thread has begun by then is done here and now, so
//! busy threads never hold a frame longer than the step itself.

use crate::loose::LooseWorld;
use std::cell::{Cell, OnceCell, RefCell};
use std::ops::{Deref, DerefMut};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// What a step gives: those come to rest, and the held one if it was let go
/// ([`LooseWorld::step`]).
pub type Stepped = (Vec<u32>, Option<u32>);

/// The world, what its step gave and how long that took, ms.
type Back = (Box<LooseWorld>, Stepped, f32);

fn step(mut world: Box<LooseWorld>, dt: f32, wind: f32) -> Back {
    let t = Instant::now();
    let stepped = world.step_wind(dt, wind);
    (world, stepped, t.elapsed().as_secs_f32() * 1000.0)
}

struct Loan {
    /// The world until a thread takes it up.
    waiting: Arc<Mutex<Option<Box<LooseWorld>>>>,
    back: Receiver<Back>,
    dt: f32,
    wind: f32,
}

pub struct Lent {
    /// Empty while it is away.
    home: OnceCell<Box<LooseWorld>>,
    away: RefCell<Option<Loan>>,
    done: RefCell<Option<Stepped>>,
    times: Cell<(f32, f32)>,
}

impl Lent {
    pub fn new(world: LooseWorld) -> Lent {
        Lent { home: OnceCell::from(Box::new(world)), away: RefCell::new(None), done: RefCell::new(None), times: Cell::default() }
    }

    /// Hands the world to `spawn`'s thread for a step of `dt` seconds in a wind of `wind`
    /// ([`LooseWorld::step_wind`]).
    pub fn step_ahead(&mut self, dt: f32, wind: f32, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.here();
        let Some(world) = self.home.take() else { return };
        let waiting = Arc::new(Mutex::new(Some(world)));
        let (tx, back) = channel();
        let theirs = waiting.clone();
        *self.away.borrow_mut() = Some(Loan { waiting, back, dt, wind });
        spawn(Box::new(move || {
            let taken = theirs.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(world) = taken {
                let _ = tx.send(step(world, dt, wind));
            }
        }));
    }

    /// What the steps since the last call gave, once they are over; None without one.
    pub fn take_stepped(&mut self) -> Option<Stepped> {
        self.here();
        self.done.get_mut().take()
    }

    /// How long the last step took and how long it was waited for, ms.
    pub fn times(&self) -> (f32, f32) {
        self.here();
        self.times.get()
    }

    /// The world, brought back if it is away.
    fn here(&self) -> &LooseWorld {
        self.home.get_or_init(|| self.fetch())
    }

    fn fetch(&self) -> Box<LooseWorld> {
        let Some(loan) = self.away.borrow_mut().take() else { return Default::default() };
        let waiting = loan.waiting.lock().unwrap_or_else(PoisonError::into_inner).take();
        let t = Instant::now();
        let (world, (rested, dropped), took) = match waiting {
            Some(world) => step(world, loan.dt, loan.wind),
            // (Gone only with a thread that panicked in the step.)
            None => loan.back.recv().expect("the loose objects' step failed on its thread"),
        };
        self.times.set((took, t.elapsed().as_secs_f32() * 1000.0));
        let mut done = self.done.borrow_mut();
        let all = done.get_or_insert_with(Default::default);
        all.0.extend(rested);
        all.1 = all.1.or(dropped);
        world
    }
}

impl Deref for Lent {
    type Target = LooseWorld;
    fn deref(&self) -> &LooseWorld {
        self.here()
    }
}

impl DerefMut for Lent {
    fn deref_mut(&mut self) -> &mut LooseWorld {
        self.here();
        self.home.get_mut().expect("brought back just now")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Vec3};

    fn falling() -> LooseWorld {
        let mut w = LooseWorld::new();
        let (a, b, c, d) = (Vec3::new(-500.0, -500.0, 0.0), Vec3::new(500.0, -500.0, 0.0), Vec3::new(500.0, 500.0, 0.0), Vec3::new(-500.0, 500.0, 0.0));
        w.set_ground(&[[a, b, c], [a, c, d]], Vec3::ZERO);
        for id in 1..4 {
            assert!(w.wake(id, Mat4::from_translation(Vec3::new(id as f32 * 60.0, 0.0, 60.0)), Vec3::ZERO, Vec3::splat(8.0), 3.0));
            w.shove(id, Vec3::new(0.0, 90.0, 0.0));
        }
        w
    }

    /// On a thread, on one that never gets to it and in place: the same way and the same rest.
    #[test]
    fn a_step_aside_is_the_step_in_place() {
        let thread = |job: Box<dyn FnOnce() + Send>| {
            std::thread::spawn(job);
        };
        let never = |job: Box<dyn FnOnce() + Send>| drop(job);
        let ways: [&dyn Fn(Box<dyn FnOnce() + Send>); 2] = [&thread, &never];
        for spawn in ways {
            let mut plain = falling();
            let mut lent = Lent::new(falling());
            assert!(lent.take_stepped().is_none());
            let mut rests = 0;
            for _ in 0..450 {
                let (mut rested, dropped) = plain.step_wind(1.0 / 60.0, 0.0);
                lent.step_ahead(1.0 / 60.0, 0.0, spawn);
                let (mut theirs, let_go) = lent.take_stepped().unwrap();
                rested.sort_unstable();
                theirs.sort_unstable();
                assert_eq!((&rested, dropped), (&theirs, let_go));
                for id in 1..4 {
                    assert_eq!(plain.pose(id), lent.pose(id));
                }
                for id in rested {
                    plain.remove(id);
                    lent.remove(id);
                    rests += 1;
                }
            }
            assert_eq!(rests, 3);
            assert!(lent.is_empty() && lent.take_stepped().is_none());
        }
    }

    #[test]
    fn two_steps_in_a_row_keep_what_both_gave() {
        let mut lent = Lent::new(falling());
        let never = |job: Box<dyn FnOnce() + Send>| drop(job);
        let mut rested = 0;
        for _ in 0..450 {
            lent.step_ahead(1.0 / 60.0, 0.0, &never);
            lent.step_ahead(1.0 / 60.0, 0.0, &never);
            let mut ids = lent.take_stepped().unwrap().0;
            ids.sort_unstable();
            ids.dedup();
            for id in ids {
                lent.remove(id);
                rested += 1;
            }
        }
        assert_eq!(rested, 3);
    }
}
