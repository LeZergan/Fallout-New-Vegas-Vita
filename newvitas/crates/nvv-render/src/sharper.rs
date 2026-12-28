// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The larger levels of textures (`nvv_cooked::fine`), after everything else.
//!
//! A place, its people and what they hold come in with the plain pack's textures, as they do
//! where there are no larger ones. Only when nothing is on its way any more is one texture at a
//! time read again with its larger levels, on a worker, what is nearest the eye first; it is
//! copied to the GPU a piece a frame and takes the plain one's place under the same number.
//! What lies far off goes back to its plain size when the room is wanted.

use crate::gxm_tex::Pour;
use crate::Renderer;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

/// Copied to the GPU in a frame.
const PIECE: usize = 192 << 10;
/// How many textures are asked about in a frame, whether they have larger levels at all.
const ASKED: usize = 48;
/// Seconds between two looks at what is near.
const LOOK: f32 = 1.0;
/// Seconds before the next look when there was nothing to do.
const REST: f32 = 3.0;
/// And when one was read that there was no memory for after all.
const LONG_REST: f32 = 15.0;
/// What stays free of the GPU's memory where everything else lies in it too.
pub const MARGIN: usize = 12 << 20;

/// What the texture of a slot is, for [`Sharper`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    /// As it came in; not looked at yet.
    #[default]
    Plain,
    /// There is nothing larger of it.
    Only,
    /// With larger levels; the bytes of the plain one.
    Sharp(usize),
}

/// One texture's way: read, copied, in place.
struct Read {
    id: usize,
    name: String,
    /// Back to the plain size.
    back: bool,
    bytes: Option<Vec<u8>>,
}

/// What the frame has to say.
pub struct Now {
    /// Nothing is being loaded and the frame has time over.
    pub quiet: bool,
    /// Free of the GPU's memory when it was last asked about (0: not known).
    pub free: usize,
    /// What of it stays free for others.
    pub margin: usize,
    pub seconds: f32,
}

pub struct Sharper {
    dir: PathBuf,
    tx: Sender<Read>,
    rx: Receiver<Read>,
    reading: bool,
    read: Option<Read>,
    pour: Option<Pour>,
    /// What is near, the nearest first, and how far of it was asked about.
    near: Vec<usize>,
    at: usize,
    /// So many of them are looked at from a step away.
    close: usize,
    look: f32,
    /// The free memory last told, and what was taken of it since.
    told: usize,
    taken: usize,
    margin: usize,
    /// One could not be put in place just now: so long a rest before the next.
    failed: Option<f32>,
    /// What was wanted when the textures here were looked at; those with other levels than wanted now.
    asked: (u8, u8),
    old: Vec<usize>,
    pub made: usize,
    pub given_back: usize,
}

impl Sharper {
    pub fn new(dir: &Path) -> Sharper {
        let (tx, rx) = std::sync::mpsc::channel();
        Sharper { dir: dir.to_path_buf(), tx, rx, reading: false, read: None, pour: None, near: Vec::new(), at: 0, close: 0, look: 0.0, told: 0, taken: 0, margin: MARGIN, failed: None, asked: (0, 0), old: Vec::new(), made: 0, given_back: 0 }
    }

    /// Whether a texture is on its way.
    pub fn busy(&self) -> bool {
        self.reading || self.read.is_some()
    }

    /// Once a frame. `near`: the textures near the eye, the nearest first (asked for now and
    /// then), and how many of them are a step away; `spawn` runs a job behind everything else.
    pub fn frame(&mut self, r: &mut Renderer, now: Now, near: impl FnOnce(&mut Vec<usize>) -> usize, spawn: impl FnOnce(Box<dyn FnOnce() + Send>)) {
        self.margin = now.margin;
        if now.free != self.told {
            (self.told, self.taken) = (now.free, 0);
        }
        if let Ok(read) = self.rx.try_recv() {
            self.reading = false;
            self.read = Some(read);
        }
        if !now.quiet {
            return;
        }
        if self.read.is_some() {
            self.place(r);
            return;
        }
        if let Some(rest) = self.failed.take() {
            (self.look, self.at) = (now.seconds + rest, self.near.len());
        }
        let wanted = nvv_cooked::fine::wanted();
        if self.reading || now.seconds < self.look && self.at >= self.near.len() && wanted == self.asked {
            return;
        }
        if wanted != self.asked {
            // Another quality: all of them are looked at anew, those with larger levels from the plain one on.
            (self.asked, self.look) = (wanted, now.seconds);
            self.old = r.textures.look_again();
        }
        if wanted == (0, 0) && r.textures.sharp().0 == 0 {
            return;
        }
        if now.seconds >= self.look {
            self.look = now.seconds + LOOK;
            self.near.clear();
            self.at = 0;
            self.close = near(&mut self.near);
        }
        let Some((id, back, most, close)) = self.next(r, wanted) else {
            if self.at >= self.near.len() {
                self.look = now.seconds + REST;
            }
            return;
        };
        let Some(name) = r.textures.name(id).map(str::to_string) else { return };
        self.reading = true;
        let (dir, tx) = (self.dir.clone(), self.tx.clone());
        spawn(Box::new(move || {
            let bytes = if back { nvv_cooked::read_plain_texture(&dir, &name) } else { if close { nvv_cooked::fine::sharper_close(&dir, &name, most) } else { nvv_cooked::fine::sharper(&dir, &name, most) } };
            let _ = tx.send(Read { id, name, back, bytes });
        }));
    }

    /// The next texture to read: its number, whether it goes back, how many steps up it goes, whether
    /// it is one of those a step away.
    fn next(&mut self, r: &mut Renderer, wanted: (u8, u8)) -> Option<(usize, bool, u8, bool)> {
        let t = &mut r.textures;
        // The plain ones ran into their own share, or less is wanted than there is.
        if t.over_share() || wanted == (0, 0) {
            if let Some(id) = t.sharp_far(&self.near, true) {
                return Some((id, true, 0, false));
            }
        }
        while let Some(id) = self.old.pop() {
            if t.is_sharp(id) {
                return Some((id, true, 0, false));
            }
        }
        for _ in 0..ASKED {
            let id = *self.near.get(self.at)?;
            self.at += 1;
            // (At one step up already it may go up another; its bytes tell which it is at.)
            let close = self.at <= self.close;
            let plain = t.plain_bytes(id);
            let up = (t.bytes_of(id) / plain.max(1)).max(1).ilog2() as u8 / 2;
            let name = if close && up > 0 { t.name(id) } else { t.plain_name(id) };
            let Some(name) = name else { continue };
            let steps = if close { nvv_cooked::fine::steps_close(&self.dir, name) } else { nvv_cooked::fine::steps(&self.dir, name) };
            if steps <= up {
                if up == 0 {
                    t.set_size(id, Size::Only);
                }
                continue;
            }
            // Each step is four times the bytes; both copies are there for a moment.
            let share = t.room();
            let free = if self.told == 0 { usize::MAX } else { self.told.saturating_sub(self.taken + self.margin) };
            if let Some(most) = (up + 1..=steps).rev().find(|s| (plain << (2 * s)) - plain <= share && plain << (2 * s) <= free) {
                return Some((id, false, most, close));
            }
            // No room: one that is far off by now gives its own.
            if let Some(far) = t.sharp_far(&self.near, false) {
                self.at -= 1;
                return Some((far, true, 0, false));
            }
        }
        None
    }

    /// A piece of the one read, and in place with the last.
    fn place(&mut self, r: &mut Renderer) {
        let Some(read) = self.read.take() else { return };
        let Some(bytes) = read.bytes.as_deref().filter(|_| r.textures.name(read.id) == Some(read.name.as_str())) else {
            // Gone meanwhile, or not to be read. (One that was to go back stays the large one it is.)
            self.failed = read.back.then_some(REST);
            if read.back && r.textures.name(read.id) == Some(read.name.as_str()) {
                self.old.push(read.id);
            }
            if !read.back && r.textures.name(read.id) == Some(read.name.as_str()) {
                r.textures.set_size(read.id, Size::Only);
            }
            self.pour = None;
            return;
        };
        let chain = bytes.get(nvv_cooked::gputex::HEADER..).unwrap_or_default();
        if let Some(mut p) = self.pour.take().or_else(|| Pour::begin(chain.len())) {
            if !p.piece(chain, PIECE) {
                self.pour = Some(p);
                self.read = Some(read);
                return;
            }
            self.pour = Some(p);
        }
        let had = r.textures.bytes_of(read.id);
        let there = r.textures.resize(&r.gl, read.id, bytes, self.pour.take(), read.back);
        match (there, read.back) {
            (true, false) => {
                self.made += 1;
                self.taken += r.textures.bytes_of(read.id);
            }
            (true, true) => {
                self.given_back += 1;
                self.taken = self.taken.saturating_sub(had);
            }
            (false, true) => {
                self.failed = Some(REST);
                self.old.push(read.id);
            }
            // No room for it after all: it stays as it is, and is asked for again when memory may be free.
            (false, false) => self.failed = Some(LONG_REST),
        }
    }
}
