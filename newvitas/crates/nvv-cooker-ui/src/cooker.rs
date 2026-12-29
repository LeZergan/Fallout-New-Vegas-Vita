// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The cooker as the window runs it (this program again, `--cook`), and what it tells (nvv-cooker's report.rs).

use nvv_cooker::GameCopy;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub enum Stage {
    /// Finding the game and the mods.
    Looking,
    Ready,
    Cooking,
    Done { copied: bool, secs: f32 },
    Stopped,
    Failed(String),
}

/// Why the player is shown copies of the game to choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The one chosen the last time.
    Before,
    /// Those a search found (none: it found nothing).
    Found,
    /// They want another than the one in use.
    Again,
}

/// A mod in the mods folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mod {
    pub on: bool,
    /// Its file or folder there.
    pub file: String,
    /// The bytes it takes on the Vita (0: not cooked yet).
    pub size: u64,
    /// The last cook left it out.
    pub left: bool,
    /// Why, or what else there is to say of it.
    pub word: String,
}

/// How the cook goes now.
#[derive(Default)]
pub struct Sample {
    pub left: f32,
    /// The part done of the time it takes, 0 to 1.
    pub part: f32,
    pub done: usize,
    pub whole: usize,
    /// The part of the PC's processors used.
    pub processor: f64,
    /// Bytes a second, read and written.
    pub speed: f64,
    pub now: Vec<String>,
}

pub struct Cooker {
    /// Where the program lies: the mods folder is beside it, and `fnv` unless another place is chosen.
    here: PathBuf,
    /// Where the choices are kept.
    settings: PathBuf,
    /// Options for every run.
    given: Vec<String>,
    pub stage: Stage,
    pub game: String,
    page: String,
    translated: bool,
    pub addons: (u32, u32),
    /// The copies of the game to choose from, while that is asked, and the one picked.
    pub choosing: Option<(Why, Vec<GameCopy>)>,
    pub pick: usize,
    /// They are being looked for.
    searching: Option<Receiver<Vec<GameCopy>>>,
    pub mods: Vec<Mod>,
    /// The mod the buttons under the list are for.
    pub picked: usize,
    /// Seconds the ticked mods not cooked yet may take.
    pub mods_guess: f32,
    pub ready: bool,
    /// This look has found the game.
    found: bool,
    /// All is known of the game shown: a look at it came to its end.
    pub looked: bool,
    /// Mods being copied into the folder, and what is to say about them.
    adding: Option<Receiver<String>>,
    pub note: String,
    /// The data in the folder is of another copy of the game.
    pub replaces: bool,
    /// And that data is a finished cook.
    pub whole: bool,
    /// The game's data on the Vita connected, that mods can be cooked over: the PC has none.
    pub base: Option<String>,
    /// A cook of the game was begun in the folder.
    pub begun: bool,
    /// The last run was of mods alone.
    pub only_mods: bool,
    /// Seconds what is missing may take.
    pub guess: f32,
    pub room: Option<u64>,
    pub free: Option<u64>,
    pub card: Option<String>,
    pub out: PathBuf,
    pub over_mods: bool,
    /// The mod being cooked: its name, which one of how many.
    pub set: (String, u32, u32),
    /// Mods this run left out.
    pub left: Vec<String>,
    /// Things this cooker can add to the game's data that an older one made without them.
    pub newer: u32,
    /// About how many seconds that takes.
    pub newer_takes: f32,
    pub sample: Option<Sample>,
    pub speeds: Vec<f32>,
    /// Its last line for anyone.
    pub said: String,
    /// A copy of the game downloaded in several .zip files: where it is, and the bytes still packed.
    pub parts: Option<(String, u64)>,
    pub unpacking: bool,
    /// `parts` is what the game shown lacks: it can be cooked without.
    pub more: bool,
    /// What this copy of the game has not or not whole, in a sentence.
    pub lacks: String,
    /// The folder just named is what is looked at, not the game known before.
    named: bool,
    /// Bytes and processor seconds told before, and when.
    before: Option<(f64, f64, f64)>,
    /// A finished cook's word, kept while the folder is looked over again.
    after: Option<Stage>,
    copied: bool,
    why: Option<String>,
    started: Instant,
    run: Option<(Child, Receiver<String>, tie::Job)>,
}

/// The folder that is copied to the Vita as it is.
const FNV: &str = "fnv";
/// What the window remembers: the data's folder, and on a line of its own [`GAMEOS`] when it is ticked.
const KEPT: &str = "cooker-window.txt";
/// The one choice (`--for gameos`), as it is kept. Off unless the player ticks it: the plain data runs everywhere.
const GAMEOS: &str = "gameos";

/// The folder and whether [`GAMEOS`] in what was kept.
fn kept(text: &str) -> (Option<PathBuf>, bool) {
    let mut lines = text.lines().map(str::trim);
    (lines.next().map(PathBuf::from).filter(|p| p.is_absolute()), lines.any(|l| l == GAMEOS))
}

impl Cooker {
    pub fn new(here: PathBuf, settings: PathBuf, given: Vec<String>) -> Cooker {
        let named = given.iter().position(|a| a == "--out").and_then(|i| given.get(i + 1)).map(PathBuf::from);
        let (folder, gameos) = kept(&std::fs::read_to_string(settings.join(KEPT)).unwrap_or_default());
        let mut given = given;
        if gameos && !given.iter().any(|a| a == "--for") {
            given.extend(["--for".to_string(), GAMEOS.to_string()]);
        }
        let out = named.or(folder).unwrap_or_else(|| here.join(FNV));
        Cooker {
            here,
            settings,
            given,
            stage: Stage::Ready,
            game: String::new(),
            page: String::new(),
            translated: false,
            addons: (0, 0),
            choosing: None,
            pick: 0,
            searching: None,
            mods: Vec::new(),
            picked: 0,
            ready: false,
            found: false,
            looked: false,
            adding: None,
            note: String::new(),
            replaces: false,
            whole: false,
            base: None,
            begun: false,
            only_mods: false,
            guess: 0.0,
            mods_guess: 0.0,
            room: None,
            free: None,
            card: None,
            out,
            over_mods: false,
            set: Default::default(),
            left: Vec::new(),
            newer: 0,
            newer_takes: 0.0,
            sample: None,
            speeds: Vec::new(),
            said: String::new(),
            parts: None,
            unpacking: false,
            more: false,
            lacks: String::new(),
            named: false,
            before: None,
            after: None,
            copied: false,
            why: None,
            started: Instant::now(),
            run: None,
        }
    }

    /// What the window says: while it looks again, what it said before.
    pub fn shown(&self) -> &Stage {
        match (&self.stage, &self.after) {
            (Stage::Looking, Some(a)) => a,
            (s, _) => s,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.stage, Stage::Cooking)
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.given.iter().position(|a| a == "--mods-folder").and_then(|i| self.given.get(i + 1)).map_or_else(|| self.here.join("mods"), PathBuf::from)
    }

    /// The game's text, as a player would name it.
    pub fn text(&self) -> &'static str {
        match self.page.as_str() {
            "1251" => "Russian text",
            "1250" => "Polish or Czech text",
            "936" => "Chinese text",
            _ if self.translated => "translated text",
            _ => "Western text",
        }
    }

    fn start(&mut self, more: &[&str]) {
        let own = std::env::current_exe().unwrap_or_else(|_| self.here.join("Fallout New Vegas Cooker.exe"));
        let mut c = Command::new(own);
        c.arg("--cook").args(&self.given).arg("--ui").args(more).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if !self.given.iter().any(|a| a == "--out") {
            c.arg("--out").arg(&self.out);
        }
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
        self.why = None;
        self.copied = false;
        self.started = Instant::now();
        match c.spawn() {
            Ok(mut child) => {
                let job = tie::Job::of(&child);
                let (tx, rx) = channel();
                let streams: [Option<Box<dyn std::io::Read + Send>>; 2] = [child.stdout.take().map(|s| Box::new(s) as _), child.stderr.take().map(|s| Box::new(s) as _)];
                for s in streams.into_iter().flatten() {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        let mut s = BufReader::new(s);
                        let mut line = Vec::new();
                        // By bytes: a line in odd letters does not end the reading.
                        while matches!(s.read_until(b'\n', &mut line), Ok(n) if n > 0) {
                            if tx.send(String::from_utf8_lossy(&line).trim_end().to_string()).is_err() {
                                return;
                            }
                            line.clear();
                        }
                    });
                }
                self.run = Some((child, rx, job));
            }
            Err(e) => self.stage = Stage::Failed(format!("The cooker did not start ({e}). An antivirus program may be holding it back.")),
        }
    }

    /// The first thing: whether the player has said where the game is. Nothing is searched before they ask for it.
    pub fn begin(&mut self) {
        if self.given.iter().any(|a| a == "--game") {
            return self.look(None);
        }
        let cooked = ["cook-id.txt", "cook-manifest.txt"].iter().any(|f| self.out.join(f).is_file());
        match nvv_cooker::chosen_before(&self.here, &self.settings) {
            // (Nothing cooked here yet: the copy of the last time may not be the one meant now.)
            Some(c) if !cooked => (self.choosing, self.pick) = (Some((Why::Before, vec![c])), 0),
            Some(_) => self.look(None),
            None => {}
        }
    }

    /// Looks for copies of the game on this PC: the player asked for it.
    pub fn find(&mut self) {
        let (tx, rx) = channel();
        self.searching = Some(rx);
        std::thread::spawn(move || tx.send(nvv_cooker::copies()));
    }

    pub fn searching(&self) -> bool {
        self.searching.is_some()
    }

    /// The question again, with the copy in use.
    pub fn choose_again(&mut self) {
        let now = GameCopy { data: PathBuf::from(&self.game), addons: self.addons.0 as usize, of: self.addons.1 as usize };
        (self.choosing, self.pick) = (Some((Why::Again, vec![now])), 0);
    }

    /// The copy picked is the one to cook.
    pub fn use_copy(&mut self) {
        let Some((why, copies)) = self.choosing.take() else { return };
        let Some(c) = copies.get(self.pick) else { return };
        if why == Why::Before || c.data != Path::new(&self.game) {
            self.look(Some(&c.data));
        }
    }

    /// Finds how things stand with the game (in `game` when given, else the one chosen).
    pub fn look(&mut self, game: Option<&Path>) {
        if game.is_some() {
            (self.choosing, self.searching) = (None, None);
            self.looked = false;
        }
        self.stage = Stage::Looking;
        self.found = false;
        self.unpacking = false;
        self.named = game.is_some();
        if self.named {
            self.parts = None;
        }
        let game = game.map(|g| g.to_string_lossy().into_owned());
        let mut more = vec!["--look"];
        if let Some(g) = &game {
            more.extend(["--game", g.as_str()]);
        }
        self.start(&more);
    }

    /// Unpacks the rest of the game named last, and looks at it.
    pub fn unpack(&mut self) {
        let Some((game, _)) = self.parts.take() else { return };
        self.stage = Stage::Looking;
        self.found = false;
        self.unpacking = true;
        self.named = true;
        self.said = "Unpacking the game ...".to_string();
        self.start(&["--look", "--unpack-game", "--game", &game]);
    }

    /// Looks again without a word: what the player did in the folders meanwhile, a Vita just connected.
    pub fn look_again(&mut self) {
        // (With no game chosen there is nothing to look over.)
        let asked = self.game.is_empty() || self.choosing.is_some() || self.searching();
        if !asked && !matches!(self.stage, Stage::Looking | Stage::Cooking) && self.started.elapsed() > Duration::from_secs(2) {
            self.after = Some(std::mem::replace(&mut self.stage, Stage::Looking));
            self.look(None);
        }
    }

    pub fn adding(&self) -> bool {
        self.adding.is_some()
    }

    /// Copies what was dropped on the window into the mods folder (what is there already is not written over).
    pub fn add_mods(&mut self, from: Vec<PathBuf>) {
        if from.is_empty() || self.adding() {
            return;
        }
        let (tx, rx) = channel();
        let to = self.mods_dir();
        self.adding = Some(rx);
        self.note = "Adding mods ...".to_string();
        std::thread::spawn(move || {
            let mut said = Vec::new();
            for f in from {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match add(&f, &to) {
                    Ok(()) => said.push(format!("Added {name}.")),
                    Err(e) => said.push(format!("Not added: {name} ({e}).")),
                }
            }
            let _ = tx.send(said.join(" "));
        });
    }

    /// What is being cooked of the mods.
    pub fn mod_line(&self) -> String {
        match &self.set {
            (name, i, n) if *n > 1 => format!("{name}  ({i} of {n})"),
            (name, _, _) if !name.is_empty() => name.clone(),
            _ => "Cooking the mods".to_string(),
        }
    }

    /// Whether a mod is ticked.
    pub fn any_mods(&self) -> bool {
        self.mods.iter().any(|m| m.on)
    }

    /// Cooks the mods alone: the game's cook, here or on the Vita, is only read. Where it is on the Vita they go there.
    pub fn cook_mods(&mut self) {
        let base = self.base.clone().filter(|_| !self.ready);
        match &base {
            Some(b) => self.cook(true, &["--mods-only", "--base", b]),
            None => self.cook(false, &["--mods-only"]),
        }
        self.only_mods = true;
    }

    /// The folder to copy to the Vita: of mods cooked later their own is enough.
    pub fn to_copy(&self) -> PathBuf {
        if self.only_mods { self.out.join("mods") } else { self.out.clone() }
    }

    /// Cooks what is missing; `more`: options of the cooker's.
    pub fn cook(&mut self, copy: bool, more: &[&str]) {
        self.note.clear();
        self.stage = Stage::Cooking;
        self.sample = None;
        self.before = None;
        self.speeds.clear();
        (self.over_mods, self.only_mods) = (false, false);
        self.left.clear();
        self.set = Default::default();
        self.said = "Getting ready ...".to_string();
        let card = self.card.clone().unwrap_or_default();
        if copy {
            self.start(&[&["--copy", "--card", &card], more].concat());
        } else {
            self.start(&[&["--no-copy"], more].concat());
        }
    }

    /// The data goes into the folder `fnv` in `dir` from now on, or into `dir` itself where that is one.
    pub fn save_to(&mut self, dir: &Path) {
        self.out = place(dir);
        if let Some(i) = self.given.iter().position(|a| a == "--out") {
            self.given.drain(i..(i + 2).min(self.given.len()));
        }
        self.keep();
        self.look(None);
    }

    fn keep(&self) {
        let _ = std::fs::write(self.settings.join(KEPT), format!("{}\n{}", self.out.display(), if self.gameos() { GAMEOS } else { "" }));
    }

    /// The player's choice: with the sharper textures for GameOS, or the plain data.
    pub fn gameos(&self) -> bool {
        self.given.windows(2).any(|a| a[0] == "--for" && a[1] == GAMEOS)
    }

    pub fn set_gameos(&mut self, on: bool) {
        if let Some(i) = self.given.iter().position(|a| a == "--for") {
            self.given.drain(i..(i + 2).min(self.given.len()));
        }
        if on {
            self.given.extend(["--for".to_string(), GAMEOS.to_string()]);
        }
        self.keep();
        self.look(None);
    }

    /// Stops the cooker and its tools.
    pub fn stop(&mut self) {
        if let Some((mut child, _, job)) = self.run.take() {
            job.end();
            let _ = child.kill();
            let _ = child.wait();
        }
        self.after = Some(Stage::Stopped);
        self.look(None);
    }

    /// Switches a mod on or off in the mods folder's order.txt (a `-` before its name).
    pub fn switch(&mut self, i: usize, on: bool) {
        let file = self.mods_dir().join("order.txt");
        let Some(m) = self.mods.get_mut(i) else { return };
        let Ok(text) = std::fs::read_to_string(&file) else { return };
        if std::fs::write(&file, switched(&text, &m.file, on)).is_ok() {
            m.on = on;
        }
    }

    /// The file with the choices of a mod's installer, when it has one.
    pub fn choices(&self, i: usize) -> Option<PathBuf> {
        self.mods.get(i).map(|m| nvv_cooker::choices_file(&self.mods_dir().join(&m.file))).filter(|p| p.is_file())
    }

    /// All there is of a mod on this PC: itself, its choices, and what was cooked of it (the folder of all mods
    /// together has it in it too).
    pub fn all_of(&self, i: usize) -> Vec<PathBuf> {
        let Some(m) = self.mods.get(i) else { return Vec::new() };
        let mut out = vec![self.mods_dir().join(&m.file)];
        out.extend(self.choices(i));
        let cooked = |name: &str| Some(self.out.join("mods").join(name)).filter(|d| d.join("layer.txt").is_file());
        if let Some(d) = cooked(&nvv_cooker::shown_name(&m.file)) {
            out.push(d);
            out.extend(cooked(nvv_cooker::TOGETHER));
        }
        out
    }

    /// Moves a mod one place up in order.txt, or down: a later one wins.
    pub fn shift(&mut self, i: usize, down: bool) -> bool {
        let file = self.mods_dir().join("order.txt");
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        let (Some(a), Some(b)) = (self.mods.get(i), self.mods.get(j)) else { return false };
        let Ok(text) = std::fs::read_to_string(&file) else { return false };
        if let Some(t) = swapped(&text, &a.file, &b.file) {
            if std::fs::write(&file, t).is_ok() {
                self.mods.swap(i, j);
                self.picked = j;
                return true;
            }
        }
        false
    }

    /// Takes in what the cooker has told since.
    pub fn listen(&mut self) {
        if let Some(said) = self.adding.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.adding = None;
            self.note = said;
            if !self.busy() && !self.game.is_empty() {
                self.look(None);
            }
        }
        if let Some(mut copies) = self.searching.as_ref().and_then(|rx| rx.try_recv().ok()) {
            // (The one in use stands there too, wherever it lies.)
            let same = |c: &GameCopy| c.data.as_os_str().eq_ignore_ascii_case(&self.game);
            if !self.game.is_empty() && !copies.iter().any(same) {
                copies.push(GameCopy { data: PathBuf::from(&self.game), addons: self.addons.0 as usize, of: self.addons.1 as usize });
            }
            (self.choosing, self.pick, self.searching) = (Some((Why::Found, copies)), 0, None);
        }
        loop {
            let Some((_, rx, _)) = &self.run else { return };
            match rx.try_recv() {
                Ok(l) => self.heard(&l),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // Its output is over: so is it.
        let ok = self.run.take().is_some_and(|(mut c, _, _)| c.wait().is_ok_and(|s| s.success()));
        let looked = matches!(self.stage, Stage::Looking);
        if looked {
            self.looked = true;
            self.unpacking = false;
            if !self.found && !self.named {
                (self.game, self.ready, self.card) = (String::new(), false, None);
                self.mods.clear();
            }
            self.stage = match (self.after.take(), ok || !self.found && !self.named) {
                (Some(a), true) => a,
                (_, true) => Stage::Ready,
                (_, false) => Stage::Failed(self.why.take().unwrap_or_else(|| "The cooker ended without a word.".to_string())),
            };
            self.free = std::iter::successors(Some(self.out.as_path()), |p| p.parent()).find(|p| p.is_dir()).and_then(tie::free);
        } else {
            self.after = Some(if ok {
                Stage::Done { copied: self.copied, secs: self.started.elapsed().as_secs_f32() }
            } else {
                Stage::Failed(self.why.take().unwrap_or_else(|| "The cooker ended without a word.".to_string()))
            });
            self.look(None);
        }
    }

    fn heard(&mut self, line: &str) {
        let Some(told) = line.strip_prefix('@') else {
            if !line.trim().is_empty() {
                self.said = line.trim().to_string();
            }
            return;
        };
        let v: Vec<&str> = told.split('\t').collect();
        let at = |i: usize| v.get(i).copied().unwrap_or_default();
        let num = |i: usize| at(i).parse::<f64>().unwrap_or(0.0);
        match v[0] {
            "game" => {
                self.game = at(1).to_string();
                self.found = true;
                if self.named || self.more {
                    self.parts = None;
                }
                self.lacks.clear();
                self.mods.clear();
                self.card = None;
                (self.base, self.begun) = (None, false);
                self.newer = 0;
            }
            "parts" => {
                self.more = self.found && at(1) == self.game;
                self.parts = Some((at(1).to_string(), at(3).parse().unwrap_or(0)));
            }
            "lacks" => self.lacks = at(1).to_string(),
            "text" => (self.page, self.translated) = (at(1).to_string(), !at(2).is_empty()),
            "addons" => self.addons = (num(1) as u32, num(2) as u32),
            "mod" => self.mods.push(Mod { on: at(1) == "1", file: at(2).to_string(), size: num(3) as u64, left: at(4) == "left", word: at(5).to_string() }),
            "mods" => self.mods_guess = num(1) as f32,
            "cooked" => (self.ready, self.guess, self.replaces, self.whole) = (at(1) == "1", num(2) as f32, ["1", "whole"].contains(&at(3)), at(3) == "whole"),
            "base" => (self.base, self.begun) = (Some(at(1).to_string()), !at(2).is_empty()),
            "newer" => (self.newer, self.newer_takes) = (num(1) as u32, num(2) as f32),
            "set" => self.set = (at(1).to_string(), num(2) as u32, num(3) as u32),
            "left" if !self.left.iter().any(|l| l == at(1)) => self.left.push(at(1).to_string()),
            "room" => self.room = at(1).parse().ok(),
            "card" if self.card.is_none() => self.card = Some(at(1).to_string()),
            "cook" => {
                self.over_mods = at(1) == "mods";
                (self.sample, self.before) = (None, None);
            }
            "copy" => (self.sample, self.before) = (None, None),
            "ready" => self.copied = !at(2).is_empty(),
            "failed" => self.why = Some(at(1).to_string()),
            "at" => {
                let (gone, left) = (num(1), num(2));
                let (bytes, processor) = (num(5) + num(6), num(7));
                let last = self.sample.take().unwrap_or_default();
                let part = if gone + left > 0.0 { (gone / (gone + left)) as f32 } else { 0.0 };
                let mut s = Sample {
                    left: left as f32,
                    // Never backwards, however the guess changes.
                    part: part.max(last.part),
                    done: num(3) as usize,
                    whole: num(4) as usize,
                    now: at(9).split(',').filter(|n| !n.is_empty()).map(str::to_string).collect(),
                    processor: last.processor,
                    speed: last.speed,
                };
                if let Some((t, b, p)) = self.before.filter(|b| gone > b.0 + 0.3) {
                    let dt = gone - t;
                    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
                    // About the last five seconds.
                    let k = if self.speeds.is_empty() { 1.0 } else { (dt / 5.0).min(1.0) };
                    s.speed += ((bytes - b).max(0.0) / dt - s.speed) * k;
                    s.processor += (((processor - p).max(0.0) / dt / threads).min(1.0) - s.processor) * k;
                    self.speeds.push(s.speed as f32);
                    if self.speeds.len() > 600 {
                        // A long cook: every two become one.
                        self.speeds = self.speeds.chunks(2).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
                    }
                }
                if self.before.is_none_or(|b| gone > b.0 + 0.3) {
                    self.before = Some((gone, bytes, processor));
                }
                self.sample = Some(s);
            }
            _ => {}
        }
    }
}

/// `dir` when it is the folder `fnv` or holds a cook, else the folder `fnv` in it.
fn place(dir: &Path) -> PathBuf {
    let cook = dir.join("cook-manifest.txt").is_file() || dir.join("cook-id.txt").is_file();
    let own = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case(FNV));
    // (One of an older cooker is named `cooked`: `fnv` beside it takes it over.)
    match dir.parent().filter(|_| cook && dir.file_name().is_some_and(|n| n == "cooked")) {
        Some(p) => p.join(FNV),
        None if cook || own => dir.to_path_buf(),
        None => dir.join(FNV),
    }
}

fn switched(text: &str, name: &str, on: bool) -> String {
    let mut out = String::new();
    let mut found = false;
    for l in text.lines() {
        let t = l.trim();
        if !found && (t == name || t.strip_prefix('-').is_some_and(|r| r.trim() == name)) {
            found = true;
            out += &if on { name.to_string() } else { format!("-{name}") };
        } else {
            out += l;
        }
        out += "\r\n";
    }
    out
}

/// The line of a mod in order.txt.
fn line_of(lines: &[&str], name: &str) -> Option<usize> {
    lines.iter().position(|l| l.trim() == name || l.trim().strip_prefix('-').is_some_and(|r| r.trim() == name))
}

fn swapped(text: &str, a: &str, b: &str) -> Option<String> {
    let mut lines: Vec<&str> = text.lines().collect();
    let (i, j) = (line_of(&lines, a)?, line_of(&lines, b)?);
    lines.swap(i, j);
    Some(lines.iter().map(|l| format!("{l}\r\n")).collect())
}

/// A file or a folder copied into `to` whole, or not at all.
fn add(from: &Path, to: &Path) -> Result<(), String> {
    let name = from.file_name().ok_or("no name")?;
    let known = from.extension().is_some_and(|e| ["zip", "7z", "rar", "esp", "esm", "bsa"].iter().any(|k| e.eq_ignore_ascii_case(k)));
    if !from.is_dir() && !known {
        return Err("not a mod: .zip, .7z, .rar, .esp, .esm, .bsa or a folder".to_string());
    }
    let whole = to.join(name);
    if whole.exists() {
        return Err("one of that name is there already: remove that one first".to_string());
    }
    if from.is_dir() && to.starts_with(from) {
        return Err("the mods folder is inside it".to_string());
    }
    // Beside the mods folder until it is whole: a half one is never taken for a mod.
    let part = to.with_file_name(format!("mods-adding-{}", std::process::id()));
    let copied = std::fs::create_dir_all(to).and_then(|()| copy(from, &part)).and_then(|()| std::fs::rename(&part, &whole));
    copied.map_err(|e| {
        let _ = if part.is_dir() { std::fs::remove_dir_all(&part) } else { std::fs::remove_file(&part) };
        e.to_string()
    })
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    std::fs::create_dir(to)?;
    for f in std::fs::read_dir(from)? {
        let f = f?;
        copy(&f.path(), &to.join(f.file_name()))?;
    }
    Ok(())
}

/// Shows the folder `p` in the one it lies in, picked: ready to be copied or dragged.
pub fn reveal(p: &Path) {
    let mut c = Command::new("explorer.exe");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::raw_arg(&mut c, format!("/select,\"{}\"", p.display()));
    let _ = c.spawn();
}

/// Opens a folder or a file as Windows would.
pub fn show(p: &Path) {
    let _ = std::fs::metadata(p).map(|_| Command::new("explorer.exe").arg(p).spawn());
}

/// The cooker and its tools end with the window (a Windows job object), and the room on a drive.
#[cfg(windows)]
mod tie {
    use std::ffi::c_void;
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, size: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn TerminateJobObject(job: *mut c_void, code: u32) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, whole: *mut u64, all: *mut u64) -> i32;
    }

    /// JOBOBJECT_EXTENDED_LIMIT_INFORMATION: 64-bit, its flags at byte 16.
    #[repr(C, align(8))]
    struct Limits([u32; 36]);

    pub struct Job(*mut c_void);

    impl Job {
        pub fn of(child: &std::process::Child) -> Job {
            let mut limits = Limits([0; 36]);
            limits.0[4] = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            // SAFETY: a new job of our own; the structure has the size told; the child's handle is alive.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                SetInformationJobObject(job, 9, (&raw const limits).cast(), std::mem::size_of::<Limits>() as u32);
                AssignProcessToJobObject(job, child.as_raw_handle().cast());
                Job(job)
            }
        }

        pub fn end(&self) {
            // SAFETY: our own job.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: our own handle, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn free(dir: &std::path::Path) -> Option<u64> {
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0;
        // SAFETY: a zero-ended name; what is not asked for may be null.
        (unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mod_is_switched_in_its_line_and_the_rest_stays() {
        let t = "# order\r\nA mod\r\n-B mod\r\n";
        assert_eq!(switched(t, "A mod", false), "# order\r\n-A mod\r\n-B mod\r\n");
        assert_eq!(swapped(t, "A mod", "B mod").unwrap(), "# order\r\n-B mod\r\nA mod\r\n");
        assert_eq!(switched(t, "B mod", true), "# order\r\nA mod\r\nB mod\r\n");
    }

    #[test]
    fn the_data_goes_into_a_folder_of_its_name() {
        let d = std::env::temp_dir().join(format!("nvv-ui-place-{}", std::process::id()));
        std::fs::create_dir_all(d.join("cooked")).unwrap();
        std::fs::write(d.join("cooked/cook-id.txt"), "1").unwrap();
        assert_eq!([place(&d), place(&d.join("fnv")), place(&d.join("cooked"))], [d.join("fnv"), d.join("fnv"), d.join("fnv")]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_window_remembers_the_folder_and_the_choice() {
        assert_eq!(kept("C:\\Data\\cooked"), (Some(PathBuf::from("C:\\Data\\cooked")), false));
        assert_eq!(kept("C:\\Data\r\ngameos"), (Some(PathBuf::from("C:\\Data")), true));
        assert_eq!(kept(""), (None, false));
    }

    #[test]
    fn dropped_mods_are_copied_and_none_is_written_over() {
        let d = std::env::temp_dir().join(format!("nvv-ui-add-{}", std::process::id()));
        std::fs::create_dir_all(d.join("from/Мод/meshes")).unwrap();
        std::fs::write(d.join("from/Мод/meshes/a.nif"), "a").unwrap();
        std::fs::write(d.join("from/note.txt"), "a").unwrap();
        assert_eq!(add(&d.join("from/Мод"), &d.join("mods")), Ok(()));
        assert!(d.join("mods/Мод/meshes/a.nif").is_file());
        assert!(add(&d.join("from/Мод"), &d.join("mods")).is_err());
        assert!(add(&d.join("from/note.txt"), &d.join("mods")).is_err());
        assert!(add(&d, &d.join("mods")).is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A copy still partly in its .zip files: the offer stays while the game known before is looked over again.
    #[test]
    fn the_rest_of_a_download_is_offered_until_a_game_is_named() {
        let mut k = Cooker::new(PathBuf::from("."), PathBuf::from("nowhere"), Vec::new());
        k.named = true;
        k.heard("@parts\tC:\\Загрузки\\Fallout New Vegas\t4\t7300000000");
        assert_eq!(k.parts, Some(("C:\\Загрузки\\Fallout New Vegas".to_string(), 7_300_000_000)));
        k.named = false;
        k.heard("@game\tD:\\Игра");
        assert!(k.parts.is_some());
        k.named = true;
        k.heard("@game\tC:\\Загрузки\\Fallout New Vegas\\Data");
        assert!(k.parts.is_none() && !k.more);
        // A game that can be cooked, and what it lacks lies packed beside it.
        k.heard("@lacks\tNot in this copy: Fallout - Sound.bsa.");
        k.heard("@parts\tC:\\Загрузки\\Fallout New Vegas\\Data\t1\t850000000");
        assert!(k.parts.is_some() && k.more && k.lacks.contains("Sound"));
        k.named = false;
        k.heard("@game\tC:\\Загрузки\\Fallout New Vegas\\Data");
        assert!(k.parts.is_none() && k.lacks.is_empty());
        (0..2).for_each(|_| k.heard("@left\tthe music"));
        assert_eq!(k.left, ["the music"]);
    }

    /// Nothing is looked for or looked at before the player says which copy it is.
    #[test]
    fn the_player_is_asked_for_the_game_first() {
        let mut k = Cooker::new(PathBuf::from("nowhere"), PathBuf::from("nowhere"), Vec::new());
        k.begin();
        assert!(k.run.is_none() && k.choosing.is_none() && !k.searching() && matches!(k.stage, Stage::Ready));
        k.look_again();
        assert!(k.run.is_none());
        let copy = |d: &str, addons| GameCopy { data: d.into(), addons, of: 9 };
        k.game = "D:\\Game\\Data".into();
        k.choosing = Some((Why::Again, vec![copy("D:\\Game\\Data", 9)]));
        k.use_copy();
        assert!(k.run.is_none() && k.choosing.is_none());
        // What a search found stands there until one is picked.
        let (tx, rx) = channel();
        k.searching = Some(rx);
        tx.send(vec![copy("C:\\A\\Data", 9), copy("D:\\Game\\Data", 0)]).unwrap();
        k.listen();
        assert!(!k.searching() && k.pick == 0 && k.choosing.as_ref().is_some_and(|c| c.0 == Why::Found && c.1.len() == 2));
    }

    #[test]
    fn a_mod_goes_with_what_was_cooked_of_it() {
        let d = std::env::temp_dir().join(format!("nvv-ui-all-{}", std::process::id()));
        for f in ["mods/Guns v1_1-39651-1-1.7z", "mods/Guns v1_1-39651-1-1.choices.txt", "fnv/mods/Guns/layer.txt", "fnv/mods/All together/layer.txt", "fnv/mods/Hats/layer.txt"] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "x").unwrap();
        }
        let mut k = Cooker::new(d.clone(), d.join("none"), Vec::new());
        k.mods = vec![Mod { on: true, file: "Guns v1_1-39651-1-1.7z".into(), ..Default::default() }, Mod { file: "New.zip".into(), ..Default::default() }];
        let of = |i: usize| k.all_of(i).iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().replace('\\', "/")).collect::<Vec<_>>();
        assert_eq!(of(0), ["mods/Guns v1_1-39651-1-1.7z", "mods/Guns v1_1-39651-1-1.choices.txt", "fnv/mods/Guns", "fnv/mods/All together"]);
        assert_eq!(of(1), ["mods/New.zip"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn speed_and_part_come_from_what_is_told() {
        let mut k = Cooker::new(PathBuf::from("."), PathBuf::from("nowhere"), Vec::new());
        k.heard("@game\tD:\\Игра");
        k.heard("@at\t10\t90\t1\t40\t0\t0\t0\t1000\tworld,actors");
        k.heard("@at\t12\t188\t1\t40\t20000000\t20000000\t2\t1000\tworld");
        k.heard("@mod\t1\tБольшие пушки.7z\t257000000");
        k.heard("@mod\t0\tb.zip");
        k.heard("@mods\t90");
        k.heard("@mod\t1\tc.zip\t0\tleft\tLeft out: it needs D.esm.");
        assert_eq!((k.mods[0].on, k.mods[0].file.as_str(), k.mods[0].size), (true, "Большие пушки.7z", 257_000_000));
        assert_eq!((k.mods[1].size, k.mods[1].left, k.mods[2].left, k.mods[2].word.as_str(), k.mods_guess), (0, false, true, "Left out: it needs D.esm.", 90.0));
        let s = k.sample.as_ref().unwrap();
        assert_eq!(k.game, "D:\\Игра");
        assert_eq!((s.part, s.speed, s.now.len()), (0.1, 2e7, 1));
    }

    #[test]
    #[cfg(windows)]
    fn a_job_ends_what_runs_in_it() {
        let mut c = Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let t = Instant::now();
        drop(tie::Job::of(&c));
        c.wait().unwrap();
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(tie::free(Path::new("C:\\")).is_some());
    }
}
