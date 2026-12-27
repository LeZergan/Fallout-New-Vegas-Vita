//! Phase 3: conversations run by NVForever. CROSS on an NPC starts its greeting
//! (`Game::start_dialogue`, the game's own topics, conditions and result scripts: they give
//! items, set quest stages, change factions); the line shown is NVForever's, its voice the
//! game's own file cooked for the Vita (`nvv-voices`: `cooked/voice/xx/<hash>.ogg`, named by
//! the FNV-1a of the file's path in the game's archives), and the choices are the ones it
//! offers. Lines said outside a conversation (hellos, Goodbye greetings, actors talking to
//! each other) are shown as subtitles.

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use std::collections::HashMap;

/// A greeting check under way ([`GameLayer::can_talk_step`]).
pub struct TalkScan {
    pub actor: u32,
    lines: Option<Vec<FormId>>,
    next: usize,
}

impl TalkScan {
    pub fn new(actor: u32) -> TalkScan {
        TalkScan { actor, lines: None, next: 0 }
    }
}
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;

/// What the conversation box shows.
pub enum TalkView {
    /// The actor says a line: its text, its cooked voice file (relative to the cooked
    /// folder) and a number that changes with each response said.
    Line { text: String, voice: Option<String>, key: u64 },
    /// The player chooses.
    Choices(Vec<ChoiceView>),
    /// Neither (a result script is running).
    Waiting,
}

pub struct ChoiceView {
    pub text: String,
    /// Chosen before: shown dimmer.
    pub darkened: bool,
}

/// A line said outside a conversation, near enough to hear: who, what, its voice.
pub struct Subtitle {
    pub speaker: FormId,
    pub text: String,
    pub voice: Option<String>,
    pub key: u64,
}

/// The line being said that a face shows (`crate::gamelips`): who says it, its voice's
/// key in the lip pack (the hash of its archive path), and the response's emotion (INFO
/// `TRDT`: 0 Neutral, 1 Anger … 7 Pained) and value.
pub struct LipLine {
    pub speaker: FormId,
    pub key: u64,
    pub emotion: u8,
    pub value: i32,
}

/// FNV-1a of a path, as `nvv-dialogue` and `nvv-voices` name the cooked voice files.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn head(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// The game's name for a response's voice file (`fnv_voice::path::voice_path`, voice.md §2):
/// `sound\voice\<plugin>\<voice type>\<quest>_<topic>_<form id>_<response>.<ext>`, the
/// quest and topic cut to 26 characters together.
fn voice_path(plugin: &str, voice_type: &str, quest: &str, topic: &str, form_id: u32, response: u8, ext: &str) -> String {
    let (q, t) = if quest.chars().count() + 1 + topic.chars().count() <= 26 {
        (quest, topic)
    } else {
        let q = head(quest, 10);
        (q, head(topic, 26 - 1 - q.chars().count()))
    };
    format!("sound\\voice\\{plugin}\\{voice_type}\\{q}_{t}_{:08x}_{response}.{ext}", form_id & 0x00FF_FFFF).to_ascii_lowercase()
}

/// The cooked voice files: where a response's file is, and how long it lasts (read from the
/// end of the Ogg file: its last granule position over its sample rate). NVForever times
/// each response by it (`fnv_game::voice::VoiceLengths`), so a line lasts as long as its
/// voice.
pub struct Voices {
    data: &'static fnv_game::GameData,
    dir: PathBuf,
    lengths: Mutex<HashMap<u64, Option<f64>>>,
    /// Lookups made: (line, response, voice type) to the voice found (each is a read of the
    /// card: asked several times a frame, 2026-11-28).
    found: Mutex<HashMap<(u32, usize, u32), Option<String>>>,
    /// `voice/voices.idx` (`nvv-voicepak`): its 257 bucket starts, when it is there.
    pak: Option<Vec<u32>>,
    times: Option<&'static nvv_cooked::voice_times::Prepared>,
    /// The voices of the mods played, asked before the pack above.
    own: Option<&'static nvv_cooked::voice_times::Prepared>,
    /// The index kept open, and which parts are on the card: opening and looking for files
    /// on the card at each new line held the frame 34-53 ms (device log 2026-11-30).
    idx: Mutex<Option<nvv_cooked::files::Cooked>>,
    parts_here: Mutex<HashMap<u16, bool>>,
    /// The folders of loose voice files there are; None: ask the card for each file. A line
    /// without a voice asked the card for up to four files that no pack has, on the frame:
    /// the radio's next line took 8-53 ms (Vita3K, 2026-12-23).
    loose: Option<[bool; 256]>,
}

/// The pack index's header: magic, version, count, 257 bucket starts; then 20-byte entries
/// (hash, part, padding, offset in the part, length).
const PAK_HEAD: u64 = 12 + 257 * 4;

/// One active cook per process (config::cooked_dir). On the Vita the first
/// read and validation took ~840 ms during Continue. Share the result with
/// the menu worker, including a failed lookup for older packs.
pub fn prepared_times() -> Option<&'static nvv_cooked::voice_times::Prepared> {
    static TIMES: std::sync::OnceLock<Option<nvv_cooked::voice_times::Prepared>> = std::sync::OnceLock::new();
    TIMES.get_or_init(|| {
        let dir = std::path::Path::new(crate::config::cooked_dir()).join("voice");
        nvv_cooked::voice_times::Prepared::open(&dir)
    }).as_ref()
}

/// The voices the mods played bring, change or take away ([`nvv_cooked::files`]); None without.
pub fn own_times() -> Option<&'static nvv_cooked::voice_times::Prepared> {
    static TIMES: std::sync::OnceLock<Option<nvv_cooked::voice_times::Prepared>> = std::sync::OnceLock::new();
    TIMES.get_or_init(|| nvv_cooked::voice_times::Prepared::open_layer(&std::path::Path::new(crate::config::cooked_dir()).join("voice"))).as_ref()
}

/// The pack parts on the card. Listing the folder took 2.8 s of Continue on the main
/// thread (device log 2026-12-22), so the menu's loader job asks first.
pub fn parts_present() -> &'static [u16] {
    &voice_folder().0
}

/// The voice folder listed once: the pack's parts, and which of the 256 folders of loose
/// files (`voice/3f/`) there are.
fn voice_folder() -> &'static (Vec<u16>, [bool; 256]) {
    static LISTED: std::sync::OnceLock<(Vec<u16>, [bool; 256])> = std::sync::OnceLock::new();
    LISTED.get_or_init(|| {
        let names = nvv_cooked::files::list(std::path::Path::new(crate::config::cooked_dir()).join("voice"))
            .map(|files| files.iter().take(1024).map(|p| nvv_cooked::files::name(p)).collect::<Vec<_>>())
            .unwrap_or_default();
        voice_names(&names)
    })
}

/// [`voice_folder`] from the names in it.
fn voice_names(names: &[String]) -> (Vec<u16>, [bool; 256]) {
    let mut loose = [false; 256];
    let mut parts = Vec::new();
    for name in names {
        if let Some(part) = name.strip_prefix("voices.").and_then(|p| p.parse::<u16>().ok()).filter(|p| *name == format!("voices.{p:03}")) {
            parts.push(part);
        } else if let Some(b) = u8::from_str_radix(name, 16).ok().filter(|b| *name == format!("{b:02x}")) {
            loose[b as usize] = true;
        }
    }
    (parts, loose)
}

#[cfg(test)]
#[test]
fn the_voice_folder_names_its_parts_and_loose_folders() {
    let names: Vec<String> = ["voices.idx", "voices.000", "voices.012", "voices.1", "0a", "ff", "0A", "100", "words"].map(String::from).to_vec();
    let (parts, loose) = voice_names(&names);
    assert_eq!(parts, [0, 12]);
    assert_eq!((0..256).filter(|&b| loose[b]).collect::<Vec<_>>(), [0x0a, 0xff]);
}

/// [`pak_starts`] of the cooked folder, read once: the menu's loader job asks first (it
/// took 280-420 ms of Continue on the main thread, device log 2026-12-22).
pub fn prepared_starts() -> &'static Option<Vec<u32>> {
    static STARTS: std::sync::OnceLock<Option<Vec<u32>>> = std::sync::OnceLock::new();
    STARTS.get_or_init(|| pak_starts(std::path::Path::new(crate::config::cooked_dir())))
}

/// The voice pack index's bucket starts; None without a pack.
fn pak_starts(cooked: &std::path::Path) -> Option<Vec<u32>> {
    let mut f = nvv_cooked::files::open(nvv_cooked::files::below(&cooked.join("voice").join("voices.idx"))).ok()?;
    let mut head = vec![0u8; PAK_HEAD as usize];
    f.read_exact(&mut head).ok()?;
    if &head[0..4] != b"NVVP" || u32::from_le_bytes(head[4..8].try_into().unwrap()) != 2 {
        return None;
    }
    Some(head[12..].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<u32>>())
}

impl Voices {
    pub fn new(data: &'static fnv_game::GameData, cooked: &std::path::Path) -> Voices {
        let ours = cooked == std::path::Path::new(crate::config::cooked_dir());
        let pak = if ours { prepared_starts().clone() } else { pak_starts(cooked) };
        crate::info!("Voices: {}", match &pak {
            Some(b) => format!("the voice pack indexes {} files", b[256]),
            None => "no voice pack, voices.idx (loose files only)".into(),
        });
        let times = pak.as_ref().and_then(|_| prepared_times());
        let own = if ours { own_times() } else { None };
        let mut parts = HashMap::new();
        let loose = (ours && times.is_some()).then(|| voice_folder().1);
        if times.is_some() {
            // One directory listing at load replaces a synchronous stat on each first use.
            parts.extend(parts_present().iter().map(|&part| (part, true)));
            crate::info!("Voices: prepared timings, {} parts present", parts.len());
        }
        Voices { data, times, own, dir: cooked.to_path_buf(), lengths: Mutex::new(HashMap::new()), found: Mutex::new(HashMap::new()), pak, idx: Mutex::new(None), parts_here: Mutex::new(parts), loose }
    }

    /// Where a voice (by its name's hash) is in the pack: part, offset and length.
    fn in_pak(&self, h: u64) -> Option<(u16, u32, u32, Option<f64>)> {
        let row = if let Some(own) = self.own.and_then(|o| o.find(h)) {
            own
        } else if let Some(times) = &self.times {
            times.find(h)?
        } else {
            let (part, off, len) = self.disk_row(h)?;
            (part, off, len, None)
        };
        let mut here = self.parts_here.lock().ok()?;
        let present = *here.entry(row.0).or_insert_with(|| nvv_cooked::files::exists(self.dir.join("voice").join(format!("voices.{:03}", row.0))));
        present.then_some(row)
    }

    fn disk_row(&self, h: u64) -> Option<(u16, u32, u32)> {
        let starts = self.pak.as_ref()?;
        let b = (h & 0xFF) as usize;
        let (a, z) = (starts[b] as u64, starts[b + 1] as u64);
        if z <= a || z - a > 65536 {
            return None;
        }
        let mut buf = vec![0u8; ((z - a) * 20) as usize];
        {
            let mut g = self.idx.lock().ok()?;
            if g.is_none() {
                *g = nvv_cooked::files::open(nvv_cooked::files::below(&self.dir.join("voice").join("voices.idx"))).ok();
            }
            let f = g.as_mut()?;
            if f.seek(SeekFrom::Start(PAK_HEAD + a * 20)).is_err() || f.read_exact(&mut buf).is_err() {
                *g = None;
                return None;
            }
        }
        buf.chunks_exact(20)
            .find(|e| u64::from_le_bytes(e[0..8].try_into().unwrap()) == h)
            .map(|e| (u16::from_le_bytes(e[8..10].try_into().unwrap()), u32::from_le_bytes(e[12..16].try_into().unwrap()), u32::from_le_bytes(e[16..20].try_into().unwrap())))
    }

    /// The cooked file (relative to the cooked folder) of response `response` (index in
    /// record order) of line `info` in voice type `voice_type`, when it was cooked.
    pub fn file(&self, info: FormId, response: usize, voice_type: FormId) -> Option<String> {
        let key = (info.0, response, voice_type.0);
        if let Some(f) = self.found.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return f;
        }
        let f = self.look_up(info, response, voice_type);
        if let Ok(mut m) = self.found.lock() {
            if m.len() > 2048 {
                m.clear();
            }
            m.insert(key, f.clone());
        }
        f
    }

    fn look_up(&self, info: FormId, response: usize, voice_type: FormId) -> Option<String> {
        let d = self.data;
        let def = d.infos.get(&info)?;
        let number = def.responses.get(response)?.number;
        let plugin = d.load_order.get((info.0 >> 24) as usize)?;
        let quest = d.edid_of.get(&def.quest?)?;
        let topic = d.edid_of.get(&def.topic?)?;
        let voice = d.edid_of.get(&voice_type)?;
        for ext in ["ogg", "wav"] {
            let h = hash(&voice_path(plugin, voice, quest, topic, info.0, number, ext));
            if self.own.and_then(|o| o.find(h)).is_some_and(|r| r.2 == 0) {
                continue;
            }
            if let Some((part, off, len, seconds)) = self.in_pak(h) {
                let rel = format!("pak:{part}:{off}:{len}");
                if let Some(seconds) = seconds {
                    self.remember_seconds(hash(&rel), Some(seconds));
                }
                return Some(rel);
            }
            let rel = format!("voice/{:02x}/{h:016x}.ogg", h & 0xFF);
            if self.loose.is_none_or(|l| l[(h & 0xFF) as usize]) && nvv_cooked::files::exists(self.dir.join(&rel)) {
                return Some(rel);
            }
        }
        None
    }

    /// The lip pack's key of a response's voice in `voice_type`: the hash of its archive
    /// path (as the cooked voice's own name; `nvv-lips`).
    pub fn key_of(&self, info: FormId, response: usize, voice_type: FormId) -> Option<u64> {
        let d = self.data;
        let def = d.infos.get(&info)?;
        let number = def.responses.get(response)?.number;
        let plugin = d.load_order.get((info.0 >> 24) as usize)?;
        let quest = d.edid_of.get(&def.quest?)?;
        let topic = d.edid_of.get(&def.topic?)?;
        let voice = d.edid_of.get(&voice_type)?;
        Some(hash(&voice_path(plugin, voice, quest, topic, info.0, number, "ogg")))
    }

    /// The voice type an actor base or talking activator speaks with.
    fn voice_of(&self, base: FormId) -> Option<FormId> {
        self.data.actors.get(&base).and_then(|a| a.voice).or_else(|| self.data.talking_voices.get(&base).copied())
    }

    /// Seconds of a cooked Ogg file (cached).
    fn seconds(&self, rel: &str) -> Option<f64> {
        let key = hash(rel);
        if let Some(s) = self.lengths.lock().ok()?.get(&key) {
            return *s;
        }
        let slice = rel.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<u64>().ok()?))
        });
        let s = match slice {
            Some((part, off, len)) => ogg_seconds(&self.dir.join("voice").join(format!("voices.{part:03}")), off, len),
            None => {
                let p = self.dir.join(rel);
                let len = nvv_cooked::files::metadata(&p).map_or(0, |m| m.len());
                ogg_seconds(&p, 0, len)
            }
        };
        self.remember_seconds(key, s);
        s
    }

    fn remember_seconds(&self, key: u64, s: Option<f64>) {
        if let Ok(mut m) = self.lengths.lock() {
            if m.len() > 4096 {
                m.clear();
            }
            m.insert(key, s);
        }
    }
}

/// The length of an Ogg Vorbis file: the granule position of its last page over the
/// sample rate of its identification header.
fn ogg_seconds(path: &std::path::Path, start: u64, len: u64) -> Option<f64> {
    let mut f = nvv_cooked::files::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut first = [0u8; 64];
    f.read_exact(&mut first).ok()?;
    if &first[0..4] != b"OggS" {
        return None;
    }
    let packet = 27 + first[26] as usize;
    if first.get(packet..packet + 7)? != b"\x01vorbis" {
        return None;
    }
    let rate = u32::from_le_bytes(first.get(packet + 12..packet + 16)?.try_into().ok()?);
    let back = len.min(16 * 1024);
    f.seek(SeekFrom::Start(start + len - back)).ok()?;
    let mut tail = vec![0u8; back as usize];
    f.read_exact(&mut tail).ok()?;
    let at = tail.windows(4).rposition(|w| w == b"OggS")?;
    let granule = i64::from_le_bytes(tail.get(at + 6..at + 14)?.try_into().ok()?);
    (rate > 0 && granule > 0).then(|| granule as f64 / rate as f64)
}

impl fnv_game::voice::VoiceLengths for Voices {
    fn response_seconds(&self, info: FormId, response: usize, speaker_base: Option<FormId>) -> Option<f64> {
        let vt = self.voice_of(speaker_base?)?;
        self.seconds(&self.file(info, response, vt)?)
    }

    fn response_seconds_in_voice(&self, info: FormId, response: usize, voice_type: FormId) -> Option<f64> {
        self.seconds(&self.file(info, response, voice_type)?)
    }
}

impl GameLayer {
    /// The cooked voice file of response `r` (record order) of `info` said by `speaker` (a
    /// reference): in its own voice, else in the line's fixed speaker's.
    fn voice_file(g: &fnv_game::Game<'static>, voices: &Voices, speaker: FormId, info: FormId, r: usize) -> Option<String> {
        let own = g.voice_type_of(speaker).and_then(|vt| voices.file(info, r, vt));
        own.or_else(|| {
            let fixed = g.data.infos.get(&info)?.speaker?;
            voices.file(info, r, voices.voice_of(fixed)?)
        })
    }

    /// The lip pack's key of response `r` of `info` said by `speaker`: in the voice type
    /// whose file `voice_file` plays.
    fn voice_key(g: &fnv_game::Game<'static>, voices: &Voices, speaker: FormId, info: FormId, r: usize) -> Option<u64> {
        let own = g.voice_type_of(speaker).filter(|&vt| voices.file(info, r, vt).is_some());
        let vt = own.or_else(|| voices.voice_of(g.data.infos.get(&info)?.speaker?))?;
        voices.key_of(info, r, vt)
    }

    /// The line a face shows now: the conversation's (its actor saying a response), else
    /// the nearest line said within `reach` of the player (SayTo, Say, hellos).
    pub fn lip_line(&self, reach: f32) -> Option<LipLine> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let line = |speaker: FormId, info: FormId, position: usize| -> Option<LipLine> {
            let view = g.dialogue_view();
            let r = *view.info(&info)?.response_order().get(position)?;
            let resp = g.data.infos.get(&info)?.responses.get(r)?;
            Some(LipLine { speaker, key: Self::voice_key(g, voices, speaker, info, r)?, emotion: resp.emotion, value: resp.emotion_value })
        };
        if let Some(c) = g.dialogue.as_ref() {
            let l = c.line.as_ref()?;
            return line(c.actor, l.info, l.response);
        }
        let me = g.world.peek(FormId::PLAYER_REF)?.pos;
        let dist = |r: FormId| g.world.peek(r).map_or(f32::MAX, |s| ((s.pos[0] - me[0]).powi(2) + (s.pos[1] - me[1]).powi(2) + (s.pos[2] - me[2]).powi(2)).sqrt());
        let s = g.speech.iter().filter(|s| dist(s.speaker) < reach).min_by(|a, b| dist(a.speaker).total_cmp(&dist(b.speaker)))?;
        line(s.speaker, s.info, s.response)
    }

    /// The text of position `position` (in the order said) of a line, its index in record
    /// order.
    fn response_text(g: &fnv_game::Game<'static>, info: FormId, position: usize) -> Option<(String, usize)> {
        let view = g.dialogue_view();
        let def = view.info(&info)?;
        let r = *def.response_order().get(position)?;
        Some((g.expand_codes(&def.responses[r].text), r))
    }

    /// Whether `actor` has a greeting for the player now (it can be talked to).
    pub fn can_talk(&mut self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.dialogue.is_none() && !g.is_dead(FormId(actor)) && g.has_greeting(FormId(actor)) && !g.is_talking(FormId(actor))
    }

    /// [`Self::can_talk`] in slices: the greeting topic's lines asked in NVForever's order
    /// (its `Game::has_greeting`: `lines_tried` of the GREETING topic, `can_say` by the
    /// actor to the player, the first that can be said answers) for at most `budget_us`
    /// a call. None while lines are left; asking one NPC ran 90-110 ms in one frame on the
    /// Vita (device log 2026-12-17 o195, Doc Mitchell every 4 s).
    pub fn can_talk_step(&mut self, scan: &mut TalkScan, budget_us: u64) -> Option<bool> {
        let GameLayer::Running(g, ..) = self else { return Some(false) };
        let actor = FormId(scan.actor);
        if g.dialogue.is_some() || g.is_dead(actor) || g.is_talking(actor) {
            return Some(false);
        }
        let Some(topic) = g.data.greeting else { return Some(false) };
        let lines = scan.lines.get_or_insert_with(|| g.data.lines_tried(topic));
        let t0 = crate::now_us();
        while scan.next < lines.len() {
            let line = lines[scan.next];
            scan.next += 1;
            if g.can_say(actor, Some(FormId::PLAYER_REF), line) {
                return Some(true);
            }
            if crate::now_us() - t0 >= budget_us {
                return None;
            }
        }
        Some(false)
    }

    /// The player starts talking to `actor`. Ok(true): a conversation opened; Ok(false): the
    /// actor just said its greeting (a Goodbye line, shown as a subtitle).
    /// Whether [`Self::talk_start`] would refuse `actor` for the line it is saying.
    #[cfg(feature = "devscript")]
    pub fn busy_talker(&self, actor: u32) -> bool {
        matches!(self, GameLayer::Running(g, ..) if busy_saying(g, FormId(actor)))
    }

    pub fn talk_start(&mut self, actor: u32) -> Result<bool, String> {
        let GameLayer::Running(g, ..) = self else { return Err("the game layer is not running".into()) };
        // Not while the actor says a line: a conversation cuts it without its end script,
        // and the opening's lines carry the next step in theirs (Doc Mitchell's line after
        // the face menu gives the player VCG01PlayerSection2, standing up: cut by a talk
        // the player started, the opening stood still, device 2026-11-29). A hello said in
        // passing carries nothing: spoken to over it, the actor turns to talk, as in the
        // original (Jeannie May would not be talked to while greeting, device 2026-12-26).
        if busy_saying(g, FormId(actor)) {
            return Err(format!("{} is saying a line", g.data.name(FormId(actor))));
        }
        // Asleep in its bed: it wakes and gets up first; the talk starts once it is up
        // (`woke_to_talk`) [NVForever nvf-play script.rs, `Game::wake`].
        if g.asleep(FormId(actor)) && g.wake_talk.is_none() {
            g.wake(FormId(actor));
            g.wake_talk = Some((FormId(actor), g.time));
            return Err(format!("{} is asleep: it wakes and gets up first", g.data.name(FormId(actor))));
        }
        g.start_dialogue(FormId(actor), None)?;
        Ok(g.dialogue.is_some())
    }

    /// The sleeper the player spoke to, once: up from its bed, or 8 seconds on whatever it
    /// did [NVForever nvf-play script.rs `talk_when_awake`, `WAKE_TALK_SECONDS`].
    pub fn woke_to_talk(&mut self) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (actor, since) = g.wake_talk?;
        if g.dialogue.is_some() || (g.furniture_use(actor).is_some() && g.time - since < 8.0) {
            return None;
        }
        // Kept while the talk opens, which ends it: spoken to again it does not lie down.
        g.wake_talk = None;
        (!g.is_dead(actor)).then_some(actor.0)
    }

    /// The actor of the conversation running (one NVForever started itself: a force
    /// greet, a Dialogue package) and its name.
    pub fn talk_actor(&self) -> Option<(u32, String)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.dialogue.as_ref()?;
        let base = g.world.peek(c.actor).map(|s| s.base);
        let name = base.and_then(|b| g.world.forms.get(b)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(c.actor));
        Some((c.actor.0, name))
    }

    /// Whether NVForever's rules have `r` attack the player (factions, crimes, grudges).
    pub fn would_attack_player(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.would_attack(FormId(r), FormId::PLAYER_REF)
    }

    pub fn talking(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.dialogue.is_some())
    }

    /// What the conversation box shows; None without a conversation.
    pub fn talk_view(&self) -> Option<TalkView> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let c = g.dialogue.as_ref()?;
        if let Some(l) = &c.line {
            let (text, r) = Self::response_text(g, l.info, l.response)?;
            let voice = Self::voice_file(g, voices, c.actor, l.info, r);
            let key = ((c.lines as u64) << 40) | ((l.info.0 as u64) << 8) | l.response as u64;
            return Some(TalkView::Line { text, voice, key });
        }
        if c.choices.is_empty() {
            return Some(TalkView::Waiting);
        }
        let choices = c
            .choices
            .iter()
            .map(|ch| {
                let mut text = g.shown_choice_text(ch);
                if let Some(x) = &ch.challenge {
                    // The skill's or the perk's shown name, the Editor ID only without one
                    // [NVForever dialogue.rs `challenge_name`].
                    let shown = g.data.actor_value_infos.get(&x.form).map(|a| a.name.clone()).or_else(|| g.data.perks.get(&x.form).map(|p| p.name.clone())).filter(|n| !n.is_empty());
                    let skill = shown.unwrap_or_else(|| g.data.name(x.form));
                    let skill = skill.strip_prefix("AV").filter(|s| s.starts_with(|c: char| c.is_ascii_uppercase())).unwrap_or(&skill).to_string();
                    match (x.needed, x.have) {
                        (Some(n), Some(h)) => text = format!("[{skill} {h:.0}/{n:.0}] {text}"),
                        (Some(n), None) => text = format!("[{skill} {n:.0}] {text}"),
                        _ => {}
                    }
                }
                ChoiceView { text, darkened: ch.darkened }
            })
            .collect();
        Some(TalkView::Choices(choices))
    }

    /// CROSS on a line: the rest of the response is skipped. True when there was one.
    pub fn talk_skip(&mut self) -> bool {
        if let GameLayer::Running(g, ..) = self { g.skip_response() } else { false }
    }

    /// CROSS on the choices: choice `i`. A line for the log.
    pub fn talk_choose(&mut self, i: usize) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let text = g.dialogue_choices().get(i).map(|c| g.shown_choice_text(c));
        match g.choose(i) {
            Ok(_) => text.map(|t| format!("Dialogue: chose \"{t}\"")),
            Err(e) => Some(format!("Dialogue: choice {i} refused ({e})")),
        }
    }

    /// CIRCLE: the player leaves.
    pub fn talk_end(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.end_dialogue();
        }
    }

    /// The line said nearest the player outside a conversation (hellos, Goodbye greetings,
    /// actors talking to each other), within `reach` units; an actor whose script asked
    /// for its subtitles always (AlwaysShowActorSubtitles: Dead Money's speakers over the
    /// Sierra Madre's intercoms) at any distance.
    pub fn subtitle(&self, reach: f32) -> Option<Subtitle> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let me = g.world.peek(FormId::PLAYER_REF)?.pos;
        let dist = |r: FormId| g.world.peek(r).map_or(f32::MAX, |s| ((s.pos[0] - me[0]).powi(2) + (s.pos[1] - me[1]).powi(2) + (s.pos[2] - me[2]).powi(2)).sqrt());
        let s = g.speech.iter().filter(|s| dist(s.speaker) < reach || g.always_subtitles(s.speaker)).min_by(|a, b| dist(a.speaker).total_cmp(&dist(b.speaker)))?;
        let (text, r) = Self::response_text(g, s.info, s.response)?;
        let voice = Self::voice_file(g, voices, s.speaker, s.info, r);
        Some(Subtitle { speaker: s.speaker, text, voice, key: ((s.speaker.0 as u64) << 32) ^ ((s.info.0 as u64) << 4) ^ s.response as u64 })
    }
}

/// Whether `actor` is saying a line a talk must not cut: any but a hello said in passing
/// that has no end script.
fn busy_saying(g: &fnv_game::Game, actor: FormId) -> bool {
    let view = g.dialogue_view();
    let passing = |s: &fnv_game::game::Speech| s.hello && view.info(&s.info).is_none_or(|d| d.end.is_none());
    let mut lines = g.speech.iter().filter(|s| s.speaker == actor || s.through == Some(actor)).peekable();
    if lines.peek().is_some() { !lines.all(passing) } else { g.is_talking(actor) }
}
