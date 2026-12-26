//! New Vitas sound: the game's sound files decoded (Ogg Vorbis voices, WAV effects, MP3
//! music; symphonia) and mixed into one 48 kHz stereo stream. The Vita app feeds the mix to
//! `sceAudioOut` from a thread of its own; the PC tools write it to a WAV file.
//!
//! Short sounds are decoded whole ([`Sound`]) and played as clips; music is decoded as it
//! plays ([`Mixer::play_stream`]). Every playing sound has a gain and a pan that the game
//! may change each frame (3D sounds: [`spatial`]); changes are ramped over one mix call so
//! they do not click.
//!
//! Streams may be decoded ahead on a thread of the app's ([`Mixer::decode_ahead`], the
//! Vita): the mix then only reads what is decoded. Three MP3 music layers decoded in the
//! audio thread took 4.7 ms of each 10.7 ms buffer on the Vita at 333 MHz, peaks at the
//! limit (device log 2026-12-16).

use std::io::{Cursor, Read, Seek, SeekFrom};
use symphonia::core::io::MediaSource;
use std::sync::{Arc, Mutex, Weak};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// A stream opened outside the mixer ([`Mixer::prepare_stream`]).
pub struct Prepared(Box<Stream>);

impl Prepared {
    /// Prime on the movie worker before starting the picture clock. Eight
    /// output buffers at 48 kHz, well inside the usual 8192-frame lead.
    pub fn prime(&mut self) {
        self.0.fill(4096, false);
    }
}

/// Output rate (the Vita's main audio port runs at 48 kHz only).
pub const RATE: u32 = 48_000;

/// A decoded sound: interleaved 16-bit samples.
pub struct Sound {
    pub rate: u32,
    pub channels: u16,
    pub data: Samples,
    /// The frames a loop goes round (first, one past the last), where the file marks them
    /// (WAV `smpl`): what is before is its start, played once, what is after its end, played
    /// when the loop is let go ([`Mixer::finish`]). A motor's spin-up and run-down.
    pub region: Option<(usize, usize)>,
}

/// The same decoded file sounding at once at most, and all the decoded sounds: one more of a
/// file fades its oldest out within a buffer [NVForever nvf-play sfx.rs `MAX_SAME`,
/// `MAX_VOICES`: 8 of a SOUN, whose takes are some three files]. An automatic's shots, each
/// longer than ten of them apart, piled up to 81 sounds (user's session 2026-12-26).
pub const MAX_SAME: usize = 4;
pub const MAX_VOICES: usize = 64;

/// Samples in a piece of [`Samples`]: 32 KiB.
const PIECE: usize = 1 << 14;

/// A decoded sound's samples in pieces of one size (the last as long as what is left). In one
/// block each, the effects decoded again and again cut the Vita's heap to pieces: after 29
/// minutes on the Strip 3.6 MB were refused with 55 MiB free (device log 2026-12-22, 1726.8 s).
#[derive(Default)]
pub struct Samples {
    pieces: Vec<Box<[i16]>>,
    len: usize,
}

impl Samples {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    pub fn at(&self, i: usize) -> i16 {
        self.pieces[i / PIECE][i % PIECE]
    }

    pub fn iter(&self) -> impl Iterator<Item = i16> + '_ {
        self.pieces.iter().flat_map(|p| p.iter().copied())
    }

    /// Bytes the pieces take.
    pub fn bytes(&self) -> usize {
        self.pieces.iter().map(|p| p.len() * 2).sum()
    }
}

/// Makes [`Samples`] out of packets.
struct Cutter {
    done: Samples,
    piece: Vec<i16>,
}

impl Cutter {
    fn new() -> Cutter {
        Cutter { done: Samples::default(), piece: Vec::with_capacity(PIECE) }
    }

    fn add(&mut self, mut s: &[i16]) {
        while !s.is_empty() {
            let n = s.len().min(PIECE - self.piece.len());
            self.piece.extend_from_slice(&s[..n]);
            s = &s[n..];
            if self.piece.len() == PIECE {
                self.cut();
            }
        }
    }

    /// The piece as it is: a block of just its length, the room to fill kept.
    fn cut(&mut self) {
        self.done.len += self.piece.len();
        self.done.pieces.push(self.piece.as_slice().into());
        self.piece.clear();
    }

    fn end(mut self) -> Samples {
        if !self.piece.is_empty() {
            self.cut();
        }
        self.done.pieces.shrink_to_fit();
        self.done
    }
}

impl From<Vec<i16>> for Samples {
    fn from(v: Vec<i16>) -> Samples {
        let mut c = Cutter::new();
        c.add(&v);
        c.end()
    }
}

impl Sound {
    pub fn frames(&self) -> usize {
        self.data.len() / self.channels.max(1) as usize
    }

    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.rate.max(1) as f32
    }
}

struct Reader {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    rate: u32,
    channels: u16,
    /// The last packet's conversion buffer, kept (its capacity, channels): one allocation
    /// per packet less.
    sb: Option<(u64, usize, SampleBuffer<i16>)>,
}

fn open(bytes: Arc<[u8]>, ext: &str) -> Result<Reader, String> {
    open_source(Box::new(Cursor::new(ArcBytes(bytes))), ext)
}

// One handle per track. Only the decoder uses its cursor. Looping resets
// it before building the replacement reader, without reopening the card.
#[derive(Clone)]
struct TrackFile(Arc<std::sync::Mutex<nvv_cooked::files::Cooked>>, u64);

impl Read for TrackFile {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).read(out)
    }
}

impl Seek for TrackFile {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).seek(pos)
    }
}

impl MediaSource for TrackFile {
    fn is_seekable(&self) -> bool { true }
    fn byte_len(&self) -> Option<u64> { Some(self.1) }
}

enum Source {
    Memory(Arc<[u8]>),
    File(TrackFile),
}

impl Source {
    fn reader(&self, ext: &str) -> Result<Reader, String> {
        match self {
            Self::Memory(bytes) => open(bytes.clone(), ext),
            Self::File(file) => {
                let mut input = file.clone();
                input.rewind().map_err(|e| e.to_string())?;
                open_source(Box::new(input), ext)
            }
        }
    }
}

fn open_source(source: Box<dyn MediaSource>, ext: &str) -> Result<Reader, String> {
    let mss = MediaSourceStream::new(source, symphonia::core::io::MediaSourceStreamOptions { buffer_len: 64 * 1024 });
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|e| e.to_string())?;
    let format = probed.format;
    let track = format.default_track().ok_or("no audio track")?;
    let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| e.to_string())?;
    let rate = track.codec_params.sample_rate.ok_or("no sample rate")?;
    let channels = track.codec_params.channels.map_or(1, |c| c.count()) as u16;
    Ok(Reader { track: track.id, format, decoder, rate, channels, sb: None })
}

impl Reader {
    /// The next decoded packet's samples (interleaved), None at the end.
    fn next(&mut self, out: &mut Vec<i16>) -> Option<()> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(_) => return None,
            };
            if packet.track_id() != self.track {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    let (cap, spec) = (buf.capacity() as u64, *buf.spec());
                    let ch = spec.channels.count();
                    if !matches!(&self.sb, Some((c, n, _)) if *c == cap && *n == ch) {
                        self.sb = Some((cap, ch, SampleBuffer::<i16>::new(cap, spec)));
                    }
                    let sb = &mut self.sb.as_mut().unwrap().2;
                    sb.copy_interleaved_ref(buf);
                    out.extend_from_slice(sb.samples());
                    return Some(());
                }
                Err(Error::DecodeError(_)) => continue,
                Err(_) => return None,
            }
        }
    }
}

/// `Arc<[u8]>` as a byte slice for a `Cursor` (symphonia wants `AsRef<[u8]> + Send + Sync`).
struct ArcBytes(Arc<[u8]>);

impl AsRef<[u8]> for ArcBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// A sound file's length in seconds, from its packets' lengths (nothing decoded).
pub fn duration(bytes: Arc<[u8]>, ext: &str) -> Option<f32> {
    let mut r = open(bytes, ext).ok()?;
    let mut frames = 0u64;
    while let Ok(p) = r.format.next_packet() {
        if p.track_id() == r.track {
            frames += p.dur;
        }
    }
    (r.rate > 0 && frames > 0).then(|| frames as f32 / r.rate as f32)
}

/// Decodes a whole sound file; `ext` (`ogg`, `wav`, `mp3`) is a hint for the format.
pub fn decode(bytes: Vec<u8>, ext: &str) -> Result<Sound, String> {
    whole(open(bytes.into(), ext)?)
}

/// As [`decode`], the file read as it is decoded: never whole in memory.
pub fn decode_file(path: &std::path::Path, ext: &str) -> Result<Sound, String> {
    let file = nvv_cooked::files::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut file = TrackFile(Arc::new(std::sync::Mutex::new(file)), len);
    let region = if ext == "wav" { loop_region(&mut file) } else { None };
    let mut s = whole(Source::File(file).reader(ext)?)?;
    s.region = region.map(|(a, b)| (a, b.min(s.frames()))).filter(|(a, b)| a < b);
    Ok(s)
}

/// The first loop of a WAV's `smpl` chunk: its first frame, and one past its last (stored as
/// played, "inclusive") [documented: the RIFF WAVE sampler chunk; NVForever sfx.rs].
fn loop_region(f: &mut (impl Read + Seek)) -> Option<(usize, usize)> {
    let mut head = [0u8; 12];
    f.seek(SeekFrom::Start(0)).ok()?;
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    for _ in 0..32 {
        let mut h = [0u8; 8];
        f.read_exact(&mut h).ok()?;
        let len = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
        if &h[..4] != b"smpl" {
            f.seek(SeekFrom::Current(i64::from(len) + i64::from(len & 1))).ok()?;
            continue;
        }
        // 36 bytes of the sampler, then 24 a loop: its id, kind, start, end, fraction, count.
        let mut d = [0u8; 52];
        if len < 60 {
            return None;
        }
        f.read_exact(&mut d).ok()?;
        let at = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) as usize;
        return (at(28) > 0 && at(44) < at(48)).then(|| (at(44), at(48) + 1));
    }
    None
}

fn whole(mut r: Reader) -> Result<Sound, String> {
    let (mut cutter, mut packet) = (Cutter::new(), Vec::new());
    while r.next(&mut packet).is_some() {
        cutter.add(&packet);
        packet.clear();
    }
    let data = cutter.end();
    if data.is_empty() {
        return Err("no samples".into());
    }
    Ok(Sound { rate: r.rate, channels: r.channels, data, region: None })
}

/// A sound decoded as it plays (music): a window of decoded samples ahead of the play point.
struct Stream {
    source: Source,
    ext: String,
    reader: Reader,
    buf: Vec<i16>,
    /// Frames of `buf` already played (the rest is ahead).
    start: usize,
}

impl Stream {
    /// Makes sure `need` frames are ahead (fewer at the end of the file).
    fn fill(&mut self, need: usize, looping: bool) {
        let ch = self.reader.channels.max(1) as usize;
        if self.start > 0 {
            self.buf.drain(..self.start * ch);
            self.start = 0;
        }
        while self.buf.len() / ch < need {
            if self.reader.next(&mut self.buf).is_none() && !self.restart(looping) {
                return;
            }
        }
    }

    fn new(source: Source, ext: &str, reader: Reader) -> Stream {
        Stream { source, ext: ext.to_string(), reader, buf: Vec::new(), start: 0 }
    }

    /// Back to the start of the file when looping; false at the end otherwise.
    fn restart(&mut self, looping: bool) -> bool {
        if !looping {
            return false;
        }
        match self.source.reader(&self.ext) {
            Ok(r) if r.channels == self.reader.channels => {
                self.reader = r;
                true
            }
            _ => false,
        }
    }

    /// Moves `n` frames on without decoding them, where it can (a silent stream keeping its
    /// place, music layers being stems of one length): whole packets are passed over by
    /// their length, the one the new place falls in is decoded after a decoder reset (its
    /// first frames may be off; the stream is silent while skipping). False at the end.
    fn skip(&mut self, mut n: usize, looping: bool) -> bool {
        let ch = self.reader.channels.max(1) as usize;
        let ahead = self.buf.len() / ch - self.start;
        if ahead >= n {
            self.start += n;
            return true;
        }
        n -= ahead;
        self.buf.clear();
        self.start = 0;
        let mut reset = true;
        loop {
            let packet = match self.reader.format.next_packet() {
                Ok(p) => p,
                Err(_) => {
                    if !self.restart(looping) {
                        return false;
                    }
                    reset = false; // a fresh decoder
                    continue;
                }
            };
            if packet.track_id() != self.reader.track {
                continue;
            }
            let dur = packet.dur as usize;
            if dur > n || dur == 0 {
                if reset {
                    self.reader.decoder.reset();
                }
                if let Ok(buf) = self.reader.decoder.decode(&packet) {
                    let mut sb = SampleBuffer::<i16>::new(buf.capacity() as u64, *buf.spec());
                    sb.copy_interleaved_ref(buf);
                    self.buf.extend_from_slice(sb.samples());
                }
                self.start = n.min(self.buf.len() / ch);
                return true;
            }
            n -= dur;
        }
    }
}

enum Body {
    Clip(Arc<Sound>),
    Inline(Box<Stream>),
    Buffered { queue: Arc<Mutex<Queue>>, rate: u32, channels: usize },
}

// Only the PCM window is shared with the mixer. A decoder takes the source
// out while it works, so even reopening a loop cannot stall playback.
struct Queue {
    source: Option<Box<Stream>>,
    channels: usize,
    looping: bool,
    ended: bool,
    pcm: Vec<i16>,
    // Played samples. Compact on the decoder, never on the output thread.
    consumed: usize,
    file_backed: bool,
}

/// The streams to decode ahead, shared with the app's decoding thread.
#[derive(Clone, Default)]
pub struct Ahead(Arc<Mutex<Vec<Weak<Mutex<Queue>>>>>);

impl Ahead {
    /// Allow a card refill to block for 300 ms without interrupting playback.
    /// 384 ms at 48 kHz (72 KiB stereo plus packet overshoot). Packed
    /// voices retain the smaller window. This does not delay stream start.
    pub fn work_for_playback(&self) -> usize {
        self.work_with_leads(8192, 18432)
    }

    /// At most two packets per stream per pass, so new voices get a turn.
    pub fn work(&self, lead: usize) -> usize {
        self.work_with_leads(lead, lead)
    }

    fn work_with_leads(&self, lead: usize, file_lead: usize) -> usize {
        let streams: Vec<_> = {
            let mut list = self.0.lock().unwrap_or_else(|p| p.into_inner());
            list.retain(|w| w.strong_count() > 0);
            list.iter().filter_map(Weak::upgrade).collect()
        };
        let mut packets = 0;
        for stream in streams {
            let (mut source, looping, need) = {
                let mut q = stream.lock().unwrap_or_else(|p| p.into_inner());
                let lead = if q.file_backed { file_lead } else { lead };
                let have = (q.pcm.len() - q.consumed) / q.channels;
                if q.ended || have >= lead {
                    continue;
                }
                let Some(source) = q.source.take() else { continue };
                (source, q.looping, lead - have)
            };
            let mut ended = false;
            for _ in 0..2 {
                packets += 1;
                if source.reader.next(&mut source.buf).is_none() && !source.restart(looping) {
                    ended = true;
                    break;
                }
                if source.buf.len() / source.reader.channels.max(1) as usize >= need {
                    break;
                }
            }
            let mut q = stream.lock().unwrap_or_else(|p| p.into_inner());
            let consumed = std::mem::take(&mut q.consumed);
            q.pcm.drain(..consumed);
            q.pcm.append(&mut source.buf);
            q.ended = ended;
            // At its end the file and the decoder are let go here, on the decoding thread: the
            // mix dropped them with the sound's lock held, and a frame that moved a sound
            // waited for it (225 ms on the Vita, crowd run 2026-12-25).
            if ended {
                drop(q);
                drop(source);
            } else {
                q.source = Some(source);
            }
        }
        packets
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Volume {
    Master,
    Effects,
    Footsteps,
    Voice,
    Music,
    Radio,
}

impl Volume {
    pub const ALL: [Self; 6] = [Self::Master, Self::Effects, Self::Footsteps, Self::Voice, Self::Music, Self::Radio];
}

/// Streams taken out of the mix by [`Mixer::take`], to be dropped off the main thread.
pub struct Stopped(Vec<Playing>);

impl Stopped {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

struct Playing {
    id: u32,
    volume: Volume,
    body: Body,
    /// Position in source frames (fractional: resampling).
    pos: f64,
    looping: bool,
    /// Left and right gain wanted, and those of the last mix (ramped between).
    target: [f32; 2],
    current: [f32; 2],
    /// On its way out: gone with the buffer that brings it to silence.
    leaving: bool,
}

impl Playing {
    /// Falls silent within the next buffer and goes.
    fn leave(&mut self) {
        (self.leaving, self.target) = (true, [0.0; 2]);
    }

    /// Goes round no more: a marked loop goes to its end at once, any other leaves. Every sound
    /// of the game with such marks is of the fast kind (SOUN flag 0x200, all 39; none has the
    /// slow kind's 0x400): its buffer is stopped and given the part after the loop
    /// (src/staging/blk_00ae0000_od.cpp UpdateStreamBuffer @fnv 0x00aee580, state 4). Played
    /// round to the mark first, a minigun was heard firing for two seconds after the trigger.
    fn let_go(&mut self) {
        let region = match &self.body {
            Body::Clip(s) => s.region,
            _ => None,
        };
        match region {
            Some((_, b)) if self.looping => {
                self.looping = false;
                self.pos = b as f64;
            }
            _ => self.leave(),
        }
    }
}

/// The sounds playing and their mix.
pub struct Mixer {
    playing: Vec<Playing>,
    next_id: u32,
    volumes: [f32; Volume::ALL.len()],
    /// Scratch for one mix call (f32 stereo).
    acc: Vec<f32>,
    /// The world's time rate (1 normal): the world's sounds play that much slower and
    /// lower, as the original's slow motion (the death camera's time ×0.5); music and the
    /// radio keep theirs.
    speed: f32,
    /// Streams started from now on are decoded ahead by the app's thread.
    ahead: Option<Ahead>,
    starved: bool,
    /// The sounds a [`Desk`] has out to mix without the lock, and what was asked of them since.
    away: Vec<Away>,
}

/// A sound out on the [`Desk`]: the gains asked for and whether it was stopped meanwhile.
struct Away {
    id: u32,
    target: Option<[f32; 2]>,
    stopped: bool,
    leave: bool,
    let_go: bool,
    /// Which decoded file (its address), not looping: for [`MAX_SAME`].
    file: usize,
}

/// Mixes a shared mixer with its lock held only at the start and the end. A mix of 40 to 50
/// sounds takes 8 ms of each 10.7 ms buffer on the Vita, and a frame that began or moved a
/// sound waited for all of it (`input` and `player` 5-9 ms in every fight, 2026-12-25). The
/// decoded sounds are taken out by [`Desk::begin`], mixed by [`Desk::mix`] and given back by
/// [`Desk::end`]; the few streams are mixed in `begin` (a stopped one goes back to whoever
/// stopped it, [`Mixer::take`]). What is asked meanwhile holds from the next buffer, as it
/// did when the asker waited.
#[derive(Default)]
pub struct Desk {
    clips: Vec<Playing>,
    streams: Vec<Playing>,
    stopped: Vec<Playing>,
    acc: Vec<f32>,
    volumes: [f32; Volume::ALL.len()],
    speed: f32,
}

impl Desk {
    /// Takes the decoded sounds out of `m` for a buffer of `frames`; mixes its streams.
    pub fn begin(&mut self, m: &mut Mixer, frames: usize) {
        self.volumes = m.volumes;
        self.speed = m.speed;
        self.acc.clear();
        self.acc.resize(frames * 2, 0.0);
        m.away.clear();
        for p in m.playing.drain(..) {
            if let Body::Clip(s) = &p.body {
                let file = if p.looping || p.leaving { 0 } else { Arc::as_ptr(s) as usize };
                m.away.push(Away { id: p.id, target: None, stopped: false, leave: false, let_go: false, file });
                self.clips.push(p);
            } else {
                self.streams.push(p);
            }
        }
        std::mem::swap(&mut m.playing, &mut self.streams);
        m.starved = mix_all(&mut m.playing, &mut self.acc, &self.volumes, self.speed);
    }

    /// Mixes the sounds taken and writes the buffer (`frames` of [`Desk::begin`], stereo).
    pub fn mix(&mut self, out: &mut [i16]) {
        mix_all(&mut self.clips, &mut self.acc, &self.volumes, self.speed);
        write_out(&self.acc, out);
    }

    /// Gives the sounds still playing back to `m`, with what was asked of them meanwhile.
    pub fn end(&mut self, m: &mut Mixer) {
        for mut p in self.clips.drain(..) {
            match m.away.iter().find(|a| a.id == p.id) {
                Some(a) if a.stopped => self.stopped.push(p),
                a => {
                    if let Some(a) = a {
                        if let Some(t) = a.target.filter(|_| !p.leaving) {
                            p.target = t;
                        }
                        if a.let_go {
                            p.let_go();
                        }
                        if a.leave {
                            p.leave();
                        }
                    }
                    m.playing.push(p);
                }
            }
        }
        m.away.clear();
    }

    /// Lets go of the sounds stopped meanwhile: after the lock is given back.
    pub fn tidy(&mut self) {
        self.stopped.clear();
    }
}

impl Default for Mixer {
    fn default() -> Self {
        Self { playing: Vec::new(), next_id: 1, volumes: [1.0; Volume::ALL.len()], acc: Vec::new(), speed: 1.0, ahead: None, starved: false, away: Vec::new() }
    }
}

/// A mixer shared between the game (which starts and moves sounds) and the output thread.
pub type Shared = Arc<Mutex<Mixer>>;

/// Gain of each side for a pan in -1 (left) .. 1 (right), constant power.
fn sides(gain: f32, pan: f32) -> [f32; 2] {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    [gain * a.cos(), gain * a.sin()]
}

impl Mixer {
    pub fn new() -> Mixer {
        Self::default()
    }

    pub fn shared() -> Shared {
        Arc::new(Mutex::new(Mixer::new()))
    }

    /// The world's time rate for its sounds ([`Mixer::speed`]), 0.1 to 1.
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.1, 1.0);
    }

    pub fn set_volume(&mut self, volume: Volume, gain: f32) {
        self.volumes[volume as usize] = gain.clamp(0.0, 1.0);
    }

    /// From now on streams are decoded ahead by the caller's thread, calling
    /// [`Ahead::work`] on the handle returned; the mix only reads what is decoded (a stream
    /// not decoded far enough is silent for the rest of that call).
    pub fn decode_ahead(&mut self) -> Ahead {
        self.ahead.get_or_insert_with(Ahead::default).clone()
    }

    /// Back to decoding streams in the mix (the decoding thread did not start).
    pub fn decode_inline(&mut self) {
        self.ahead = None;
    }

    fn add_stream(&mut self, mut st: Stream, gain: f32, looping: bool, volume: Volume) -> u32 {
        // A seek can leave a partly consumed packet, even with no worker yet.
        let channels = st.reader.channels.max(1) as usize;
        st.buf.drain(..st.start * channels);
        st.start = 0;
        let body = if let Some(a) = &self.ahead {
            let rate = st.reader.rate;
            let q = Arc::new(Mutex::new(Queue {
                channels,
                looping,
                ended: false,
                consumed: 0,
                file_backed: matches!(st.source, Source::File(_)),
                pcm: std::mem::take(&mut st.buf),
                source: Some(Box::new(st)),
            }));
            a.0.lock().unwrap_or_else(|p| p.into_inner()).push(Arc::downgrade(&q));
            Body::Buffered { queue: q, rate, channels }
        } else {
            Body::Inline(Box::new(st))
        };
        self.add(body, gain, 0.0, looping, volume)
    }

    fn add(&mut self, body: Body, gain: f32, pan: f32, looping: bool, volume: Volume) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let s = sides(gain, pan);
        let volume_gain = self.volumes[Volume::Master as usize] * self.volumes[volume as usize];
        self.playing.push(Playing { id, volume, body, pos: 0.0, looping, target: s, current: s.map(|x| x * volume_gain), leaving: false });
        id
    }

    /// Starts a decoded sound; returns its id.
    pub fn play(&mut self, sound: Arc<Sound>, gain: f32, pan: f32, looping: bool) -> u32 {
        self.play_on(sound, gain, pan, looping, Volume::Effects)
    }

    pub fn play_on(&mut self, sound: Arc<Sound>, gain: f32, pan: f32, looping: bool, volume: Volume) -> u32 {
        if !looping {
            self.make_room(Arc::as_ptr(&sound) as usize);
        }
        self.add(Body::Clip(sound), gain, pan, looping, volume)
    }

    /// Before one more of decoded `file`: the oldest of it leaves at [`MAX_SAME`], else the
    /// oldest single sound of all at [`MAX_VOICES`] [design: a shot fired now is heard].
    fn make_room(&mut self, file: usize) {
        let here = self.playing.iter().filter(|p| !p.looping && !p.leaving).filter_map(|p| match &p.body {
            Body::Clip(s) => Some((p.id, Arc::as_ptr(s) as usize)),
            _ => None,
        });
        let away = self.away.iter().filter(|a| a.file != 0 && !a.stopped && !a.leave).map(|a| (a.id, a.file));
        let (mut same, mut all) = ((0, u32::MAX), (0, u32::MAX));
        for (id, f) in here.chain(away) {
            all = (all.0 + 1, all.1.min(id));
            if f == file {
                same = (same.0 + 1, same.1.min(id));
            }
        }
        let gone = if same.0 >= MAX_SAME { same.1 } else if all.0 >= MAX_VOICES { all.1 } else { return };
        if let Some(p) = self.playing.iter_mut().find(|p| p.id == gone) {
            p.leave();
        } else if let Some(a) = self.away.iter_mut().find(|a| a.id == gone) {
            a.leave = true;
        }
    }

    /// Lets go of a looping sound: a marked loop ([`Sound::region`]) plays its end, any other
    /// fades out within a buffer.
    pub fn finish(&mut self, id: u32) {
        if let Some(p) = self.playing.iter_mut().find(|p| p.id == id) {
            p.let_go();
        } else if let Some(a) = self.away.iter_mut().find(|a| a.id == id) {
            a.let_go = true;
        }
    }

    /// Opens a stream (and passes `seconds` into it) without the mixer: the work that held the
    /// mixer's lock for 50-160 ms on the Vita, the audio thread waiting (observed 2026-11-28:
    /// a late buffer on each battle music start and radio tune). [`Mixer::add_prepared`]
    /// then starts it at once.
    pub fn prepare_stream(bytes: Arc<[u8]>, ext: &str, seconds: f32) -> Result<Prepared, String> {
        Self::prepare(Source::Memory(bytes), ext, seconds)
    }

    /// Prepare a loose track on a worker. Three whole MP3s plus the
    /// Vec-to-Arc copy exhausted the Vita heap during door autosaves.
    pub fn prepare_file(path: &std::path::Path, ext: &str, seconds: f32) -> Result<Prepared, String> {
        Self::prepare_file_bounded(path, ext, seconds, 64 * 1024 * 1024)
    }

    /// The caller can impose a smaller input limit, e.g. for movie soundtracks.
    pub fn prepare_file_bounded(path: &std::path::Path, ext: &str, seconds: f32, limit: u64) -> Result<Prepared, String> {
        let file = nvv_cooked::files::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        if !(1..=limit.min(64 * 1024 * 1024)).contains(&len) {
            return Err(format!("invalid audio file size {len}"));
        }
        let mut p = Self::prepare(Source::File(TrackFile(Arc::new(std::sync::Mutex::new(file)), len)), ext, seconds)?;
        p.prime();
        if p.0.buf.is_empty() {
            return Err("no playable samples".into());
        }
        Ok(p)
    }

    fn prepare(source: Source, ext: &str, seconds: f32) -> Result<Prepared, String> {
        let reader = source.reader(ext)?;
        let frames = (seconds.max(0.0) * reader.rate as f32) as usize;
        let mut st = Stream::new(source, ext, reader);
        if frames > 0 && !st.skip(frames, false) {
            return Err("past the end".into());
        }
        Ok(Prepared(Box::new(st)))
    }

    /// Starts a stream made by [`Mixer::prepare_stream`]; returns its id.
    pub fn add_prepared(&mut self, p: Prepared, gain: f32, looping: bool, volume: Volume) -> u32 {
        self.add_stream(*p.0, gain, looping, volume)
    }

    /// Starts a sound decoded as it plays (music); `ext` as for [`decode`].
    pub fn play_stream(&mut self, bytes: Arc<[u8]>, ext: &str, gain: f32, looping: bool) -> Result<u32, String> {
        let reader = open(bytes.clone(), ext)?;
        Ok(self.add_stream(Stream::new(Source::Memory(bytes), ext, reader), gain, looping, Volume::Effects))
    }

    /// Starts a stream `seconds` into the file (tuning in to a radio station mid-song): the
    /// packets before are passed over by their length, not decoded.
    pub fn play_stream_from(&mut self, bytes: Arc<[u8]>, ext: &str, gain: f32, seconds: f32) -> Result<u32, String> {
        let reader = open(bytes.clone(), ext)?;
        let frames = (seconds.max(0.0) * reader.rate as f32) as usize;
        let mut st = Stream::new(Source::Memory(bytes), ext, reader);
        if frames > 0 && !st.skip(frames, false) {
            return Err("past the end".into());
        }
        Ok(self.add_stream(st, gain, false, Volume::Effects))
    }

    /// Changes a playing sound's gain and pan (ramped over the next mix).
    pub fn set(&mut self, id: u32, gain: f32, pan: f32) {
        if let Some(p) = self.playing.iter_mut().find(|p| p.id == id) {
            if !p.leaving {
                p.target = sides(gain, pan);
            }
        } else if let Some(a) = self.away.iter_mut().find(|a| a.id == id) {
            a.target = Some(sides(gain, pan));
        }
    }

    pub fn stop(&mut self, id: u32) {
        self.playing.retain(|p| p.id != id);
        self.stop_away(id);
    }

    /// Marks a sound out on the [`Desk`] as stopped.
    fn stop_away(&mut self, id: u32) {
        if let Some(a) = self.away.iter_mut().find(|a| a.id == id) {
            a.stopped = true;
        }
    }

    /// As [`Mixer::stop`], handing the stream back instead of dropping it here: dropping a
    /// streamed track closes its file and frees its decoder, which made 107-265 ms frames
    /// on the Vita when the music of the place faded out (lab runs 2 and 3, 2026-12-21).
    /// Drop the result on a worker. (A decoded sound out on the [`Desk`] is only stopped: it
    /// has no file to close.)
    pub fn take(&mut self, id: u32) -> Stopped {
        let mut gone = Vec::new();
        let mut k = 0;
        while k < self.playing.len() {
            if self.playing[k].id == id {
                gone.push(self.playing.swap_remove(k));
            } else {
                k += 1;
            }
        }
        self.stop_away(id);
        Stopped(gone)
    }

    pub fn is_playing(&self, id: u32) -> bool {
        self.playing.iter().any(|p| p.id == id) || self.away.iter().any(|a| a.id == id && !a.stopped)
    }

    pub fn count(&self) -> usize {
        self.playing.len() + self.away.iter().filter(|a| !a.stopped).count()
    }

    /// True if an audible stream ran out of ready samples in the last
    /// buffer before the decoder reported EOF. Count once per output buffer.
    pub fn starved(&self) -> bool {
        self.starved
    }

    /// Mixes the next `out.len() / 2` frames (interleaved stereo at [`RATE`]).
    pub fn mix(&mut self, out: &mut [i16]) {
        self.acc.clear();
        self.acc.resize(out.len() / 2 * 2, 0.0);
        self.starved = mix_all(&mut self.playing, &mut self.acc, &self.volumes, self.speed);
        write_out(&self.acc, out);
    }
}

/// Adds the next `acc.len() / 2` frames of all `playing` to `acc` and lets go of those that
/// ended. True when an audible stream had too few samples ready.
fn mix_all(playing: &mut Vec<Playing>, acc: &mut [f32], volumes: &[f32; Volume::ALL.len()], speed: f32) -> bool {
    let mut starved = false;
    let frames = acc.len() / 2;
    let speed = speed as f64;
    let inv_frames = 1.0 / frames as f32;
    playing.retain_mut(|p| {
        let clip = matches!(p.body, Body::Clip(_));
        let mut guard;
        let (rate, channels) = match &p.body {
            Body::Clip(s) => (s.rate, s.channels as usize),
            Body::Inline(s) => (s.reader.rate, s.reader.channels as usize),
            Body::Buffered { rate, channels, .. } => (*rate, *channels),
        };
        let slowed = !matches!(p.volume, Volume::Music | Volume::Radio);
        let step = rate as f64 / RATE as f64 * if slowed { speed } else { 1.0 };
        // The source frames this call reads: from the play point to past the last.
        let need = (p.pos + step * frames as f64).ceil() as usize + 2;
        let volume = volumes[Volume::Master as usize] * volumes[p.volume as usize];
        let (g0, g1) = (p.current, p.target.map(|x| x * volume));
        let alive_after;
        let mut short = false;
        let whole = if let Body::Clip(s) = &p.body { Some(s.clone()) } else { None };
        let data: &[i16] = match &mut p.body {
            Body::Clip(_) => &[],
            Body::Inline(s) => {
                if g0 == [0.0; 2] && g1 == [0.0; 2] {
                    let to = p.pos + step * frames as f64;
                    let n = to.floor() as usize;
                    p.pos = to - n as f64;
                    let alive = s.skip(n, p.looping);
                    s.buf.drain(..s.start * channels);
                    s.start = 0;
                    return alive;
                }
                let skip = p.pos as usize;
                s.start = skip;
                p.pos -= skip as f64;
                s.fill(need - skip, p.looping);
                &s.buf
            }
            Body::Buffered { queue, .. } => {
                guard = queue.lock().unwrap_or_else(|e| e.into_inner());
                let q = &mut *guard;
                // Advance muted stems through the same window. Never seek or
                // decode on the output thread, including during a fade.
                let skip = (p.pos as usize).min((q.pcm.len() - q.consumed) / channels);
                q.consumed += skip * channels;
                p.pos -= skip as f64;
                short = !q.ended;
                if g0 == [0.0; 2] && g1 == [0.0; 2] {
                    p.pos += step * frames as f64;
                    return short || p.pos <= ((q.pcm.len() - q.consumed) / channels) as f64;
                }
                &q.pcm[q.consumed..]
            }
        };
        // Where it turns back to while it loops, and the end it plays to.
        let (again, total) = match &whole {
            Some(s) => s.region.filter(|_| p.looping).unwrap_or((0, s.data.len() / channels.max(1))),
            None => (0, data.len() / channels.max(1)),
        };
        if total == 0 {
            starved |= short && frames > 0;
            return short;
        }
        let mut pos = p.pos;
        let mut ended = false;
        let mut f = 0;
        while f < frames {
            // All but the frames at a piece's end: the same sums with fewer look-ups.
            let i = pos as usize;
            let (piece, base) = match &whole {
                Some(s) => {
                    let per = PIECE / channels.max(1);
                    let base = i / per * per;
                    let to = total.saturating_sub(base) * channels;
                    (s.data.pieces.get(i / per).map_or(&[] as &[i16], |p| &p[..p.len().min(to)]), base)
                }
                None => (data, 0),
            };
            match channels {
                1 => mix_run::<1>(piece, base, acc, &mut f, &mut pos, step, g0, g1, inv_frames),
                2 => mix_run::<2>(piece, base, acc, &mut f, &mut pos, step, g0, g1, inv_frames),
                _ => {}
            }
            if f >= frames {
                break;
            }
            // pos >= 0, so `as` is its floor (no libm call per frame on the Vita).
            let mut i = pos as usize;
            if i >= total {
                if clip && p.looping {
                    pos -= (total - again) as f64;
                    i = pos as usize;
                } else {
                    starved |= short;
                    ended = !short;
                    break;
                }
            }
            let frac = (pos - i as f64) as f32;
            let j = if i + 1 < total { i + 1 } else if clip && p.looping { again } else { i };
            let t = f as f32 * inv_frames;
            let gl = g0[0] + (g1[0] - g0[0]) * t;
            let gr = g0[1] + (g1[1] - g0[1]) * t;
            let sample = |c: usize| {
                let (i, j) = (i * channels + c, j * channels + c);
                let (a, b) = match &whole {
                    Some(s) => (s.data.at(i) as f32, s.data.at(j) as f32),
                    None => (data[i] as f32, data[j] as f32),
                };
                a + (b - a) * frac
            };
            let (l, r) = if channels >= 2 { (sample(0), sample(1)) } else { let m = sample(0); (m, m) };
            acc[f * 2] += l * gl;
            acc[f * 2 + 1] += r * gr;
            pos += step;
            f += 1;
        }
        p.pos = pos;
        p.current = g1;
        alive_after = !ended && !p.leaving;
        alive_after
    });
    starved
}

/// Adds frames `*f..` of a sound of `CH` channels to `acc` for as long as the source frame and
/// the one after it lie in `piece`, whose first is frame `base`: the sums of [`mix_all`]'s own
/// loop, without its look-up of the piece for every sample.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn mix_run<const CH: usize>(piece: &[i16], base: usize, acc: &mut [f32], f: &mut usize, pos: &mut f64, step: f64, g0: [f32; 2], g1: [f32; 2], inv_frames: f32) {
    let last = (piece.len() / CH).saturating_sub(1);
    // (A gain that stays: g0 + 0 * t.)
    let steady = g0 == g1;
    let (mut at, mut n) = (*pos, *f);
    for out in acc[n * 2..].chunks_exact_mut(2) {
        let i = at as usize;
        let k = i - base;
        if k >= last {
            break;
        }
        let frac = (at - i as f64) as f32;
        let s = &piece[k * CH..(k + 2) * CH];
        let sample = |c: usize| {
            let (a, b) = (s[c] as f32, s[c + CH] as f32);
            a + (b - a) * frac
        };
        let (l, r) = if CH == 2 { (sample(0), sample(1)) } else { let m = sample(0); (m, m) };
        let (gl, gr) = if steady {
            (g0[0], g0[1])
        } else {
            let t = n as f32 * inv_frames;
            (g0[0] + (g1[0] - g0[0]) * t, g0[1] + (g1[1] - g0[1]) * t)
        };
        out[0] += l * gl;
        out[1] += r * gr;
        at += step;
        n += 1;
    }
    (*pos, *f) = (at, n);
}

/// The mix as the port's samples.
fn write_out(acc: &[f32], out: &mut [i16]) {
    for (o, a) in out.iter_mut().zip(acc.iter()) {
        // Soft knee above 3/4 of full scale, so sounds that pile up do not clip: past it
        // the level bends smoothly toward full scale and never reaches it (a hard clip
        // is heard as crackling).
        let x = *a;
        let knee = 24_576.0;
        let room = 32_767.0 - knee;
        let y = if x.abs() <= knee { x } else { x.signum() * (knee + room * ((x.abs() - knee) / room).tanh()) };
        *o = y.clamp(-32768.0, 32767.0) as i16;
    }
}

/// Gain and pan of a sound at `at` heard from `ear` facing `forward` (z up): full volume
/// within `min` units, falling linearly to silence at `max` [hypothesis: a stand-in for the
/// game's attenuation curve].
pub fn spatial(ear: glam::Vec3, forward: glam::Vec3, at: glam::Vec3, min: f32, max: f32) -> (f32, f32) {
    let d = at.distance(ear);
    let gain = if d <= min { 1.0 } else if d >= max { 0.0 } else { 1.0 - (d - min) / (max - min) };
    (gain * gain, side(ear, forward, at))
}

/// As [`spatial`] by a sound's own curve: its five shares stand evenly between `min` and `max`,
/// straight lines between them [as NVForever nvf-play sfx.rs `distance_gain`, `curve_gain`].
pub fn spatial_on(ear: glam::Vec3, forward: glam::Vec3, at: glam::Vec3, min: f32, max: f32, curve: &[f32; 5]) -> (f32, f32) {
    let d = at.distance(ear);
    let gain = if d >= max.max(min) || !d.is_finite() {
        0.0
    } else {
        let x = ((d - min) / (max - min).max(1.0)).clamp(0.0, 1.0) * 4.0;
        let i = (x as usize).min(3);
        curve[i] + (curve[i + 1] - curve[i]) * (x - i as f32)
    };
    (gain, side(ear, forward, at))
}

/// Which side of the listener `at` is on.
fn side(ear: glam::Vec3, forward: glam::Vec3, at: glam::Vec3) -> f32 {
    let to = at - ear;
    let d = to.length();
    let right = glam::Vec3::new(forward.y, -forward.x, 0.0).normalize_or_zero();
    if d > 1.0 { (to / d).dot(right) * 0.8 } else { 0.0 }
}

/// A WAV file (16-bit stereo at [`RATE`]) of interleaved samples, for the PC tests.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 4).to_le_bytes());
    v.extend_from_slice(&4u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {

    /// A mono 16-bit PCM WAV of `n` samples.
    fn wav(n: usize) -> Vec<u8> {
        let data = n * 2;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&22050u32.to_le_bytes());
        w.extend_from_slice(&44100u32.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data as u32).to_le_bytes());
        w.extend((0..n).flat_map(|k| ((k % 300) as i16 - 150).to_le_bytes()));
        w
    }

    #[test]
    fn a_decoded_sound_holds_no_more_than_its_samples() {
        for n in [1usize, 1000, 100_003, 400_000] {
            let s = decode(wav(n), "wav").expect("decodes");
            assert_eq!(s.data.len(), n);
            assert_eq!(s.data.bytes(), n * 2, "{n}: more held than the samples");
            assert!(s.data.pieces.iter().all(|p| p.len() <= PIECE), "{n}: a piece too long");
            if n > 299 {
                assert_eq!(s.data.at(299), 149);
            }
        }
    }

    use super::*;

    fn tone(rate: u32, seconds: f32) -> Sound {
        let n = (rate as f32 * seconds) as usize;
        Sound { rate, channels: 1, region: None, data: (0..n).map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 10000.0) as i16).collect::<Vec<_>>().into() }
    }

    /// A sound of its frames' numbers, looping over 100..200 of 300.
    fn marked() -> Arc<Sound> {
        Arc::new(Sound { rate: RATE, channels: 1, region: Some((100, 200)), data: (0..300).map(|i| i as i16 * 10 + 10).collect::<Vec<_>>().into() })
    }

    fn mono(m: &mut Mixer, frames: usize) -> Vec<i32> {
        let mut b = vec![0i16; frames * 2];
        m.mix(&mut b);
        // Middle pan: cos 45 degrees each side.
        b.chunks(2).map(|f| ((f[0] as f32 / std::f32::consts::FRAC_1_SQRT_2 - 10.0) / 10.0).round() as i32).collect()
    }

    #[test]
    fn a_marked_loop_starts_once_goes_round_its_middle_and_ends_when_let_go() {
        let mut m = Mixer::new();
        let id = m.play(marked(), 1.0, 0.0, true);
        let heard = mono(&mut m, 450);
        for (f, h) in heard.iter().enumerate() {
            assert_eq!(*h, if f < 200 { f } else { 100 + (f - 100) % 100 } as i32, "frame {f}");
        }
        m.finish(id);
        // At 150: straight to what lies after the mark, then silence.
        let heard = mono(&mut m, 200);
        assert_eq!(heard[..100], (200..300).collect::<Vec<i32>>()[..]);
        assert_eq!(heard[100], -1);
        mono(&mut m, 1);
        assert!(!m.is_playing(id));
    }

    #[test]
    fn a_loop_without_marks_goes_round_whole_and_leaves_when_let_go() {
        let mut m = Mixer::new();
        let whole = Arc::new(Sound { region: None, ..Arc::into_inner(marked()).unwrap() });
        let id = m.play(whole, 1.0, 0.0, true);
        assert_eq!(mono(&mut m, 301)[299..], [299, 0]);
        m.finish(id);
        mono(&mut m, 64);
        assert!(!m.is_playing(id));
    }

    #[test]
    fn a_burst_does_not_pile_up_on_the_desk_or_off_it() {
        let shot = Arc::new(tone(RATE, 2.0));
        let mut m = Mixer::new();
        let mut desk = Desk::default();
        let mut out = vec![0i16; 1024];
        let looped = m.play(shot.clone(), 0.1, 0.0, true);
        let mut last = 0;
        for _ in 0..40 {
            last = m.play(shot.clone(), 0.1, 0.0, false);
            desk.begin(&mut m, 512);
            last = last.max(m.play(shot.clone(), 0.1, 0.0, false));
            desk.mix(&mut out);
            desk.end(&mut m);
            assert!(m.count() <= MAX_SAME + 3, "{} at once", m.count());
        }
        assert!(m.is_playing(last) && m.is_playing(looped));
    }

    #[test]
    fn a_sounds_own_curve_is_kept_between_its_distances() {
        let heard = |d: f32| spatial_on(glam::Vec3::ZERO, glam::Vec3::Y, glam::Vec3::X * d, 100.0, 500.0, &[1.0, 0.5, 0.2, 0.05, 0.0]).0;
        for (d, g) in [(0.0, 1.0), (100.0, 1.0), (150.0, 0.75), (200.0, 0.5), (300.0, 0.2), (400.0, 0.05), (500.0, 0.0), (9000.0, 0.0)] {
            assert!((heard(d) - g).abs() < 1e-5, "{d}: {}", heard(d));
        }
        assert!(spatial_on(glam::Vec3::ZERO, glam::Vec3::Y, glam::Vec3::X * 9.0, 100.0, 500.0, &[1.0; 5]).1 > 0.7);
    }

    #[test]
    fn the_marks_are_read_from_the_file() {
        let mut w = wav(1000);
        w.extend_from_slice(b"smpl");
        w.extend_from_slice(&60u32.to_le_bytes());
        for v in [0u32, 0, 0, 60, 0, 0, 0, 1, 0, 0, 0, 200, 799, 0, 0] {
            w.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(loop_region(&mut Cursor::new(w)), Some((200, 800)));
        assert_eq!(loop_region(&mut Cursor::new(wav(1000))), None);
        assert_eq!(loop_region(&mut Cursor::new(b"OggS".to_vec())), None);
    }

    #[test]
    fn a_taken_stream_leaves_the_mix_and_comes_back_to_the_caller() {
        let mut mixer = Mixer::new();
        let a = mixer.play_stream(Arc::from(wav(4000)), "wav", 1.0, true).expect("plays");
        let b = mixer.play(Arc::new(tone(RATE, 0.5)), 1.0, 0.0, true);
        let gone = mixer.take(a);
        assert!(!gone.is_empty());
        assert!(!mixer.is_playing(a));
        assert!(mixer.is_playing(b));
        assert!(mixer.take(a).is_empty());
        let mut buffer = [0; 512];
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&s| s != 0), "the other sound still plays");
        std::thread::spawn(move || drop(gone)).join().expect("dropped on another thread");
    }

    /// The frames of one sound as the mix's plain loop makes them: each sample looked up.
    fn plainly(s: &Sound, pos: &mut f64, step: f64, looping: bool, g0: [f32; 2], g1: [f32; 2], acc: &mut [f32]) {
        let (ch, frames) = (s.channels as usize, acc.len() / 2);
        let total = s.data.len() / ch;
        for f in 0..frames {
            let mut i = *pos as usize;
            if i >= total {
                if !looping {
                    break;
                }
                *pos -= total as f64;
                i = *pos as usize;
            }
            let frac = (*pos - i as f64) as f32;
            let j = if i + 1 < total { i + 1 } else if looping { 0 } else { i };
            let t = f as f32 * (1.0 / frames as f32);
            for side in 0..2 {
                let c = side.min(ch - 1);
                let (a, b) = (s.data.at(i * ch + c) as f32, s.data.at(j * ch + c) as f32);
                acc[f * 2 + side] += (a + (b - a) * frac) * (g0[side] + (g1[side] - g0[side]) * t);
            }
            *pos += step;
        }
    }

    #[test]
    fn the_quick_runs_make_the_plain_loops_samples() {
        for channels in [1u16, 2] {
            for (rate, looping) in [(22_050, false), (44_100, true), (48_000, true)] {
                // Across several pieces, over its end.
                let n = (PIECE * 2 + 700) * channels as usize;
                let sound = Arc::new(Sound { rate, channels, region: None, data: (0..n).map(|i| ((i * 7919) % 20_011) as i16 - 10_000).collect::<Vec<_>>().into() });
                let mut m = Mixer::new();
                let id = m.play(sound.clone(), 0.2, 0.3, looping);
                let (mut pos, mut g0) = (0.0, sides(0.2, 0.3));
                for call in 0..200 {
                    let target = if call % 7 < 3 { (0.2, 0.3) } else { (0.35, -0.6) };
                    m.set(id, target.0, target.1);
                    let g1 = sides(target.0, target.1);
                    let mut acc = vec![0.0; 1024];
                    plainly(&sound, &mut pos, rate as f64 / RATE as f64, looping, g0, g1, &mut acc);
                    g0 = g1;
                    let (mut want, mut got) = ([0; 1024], [0; 1024]);
                    write_out(&acc, &mut want);
                    m.mix(&mut got);
                    assert_eq!(got, want, "{channels} channels at {rate}, buffer {call}");
                }
            }
        }
    }

    #[test]
    fn a_desk_mixes_one_sound_as_the_mixer_does() {
        let sound = Arc::new(tone(22_050, 0.3));
        let (mut plain, mut shared, mut desk) = (Mixer::new(), Mixer::new(), Desk::default());
        let a = plain.play(sound.clone(), 0.5, 0.2, false);
        let b = shared.play(sound, 0.5, 0.2, false);
        for call in 0..40 {
            let (mut x, mut y) = ([0; 1024], [0; 1024]);
            plain.mix(&mut x);
            desk.begin(&mut shared, 512);
            assert_eq!(shared.count(), desk.clips.len());
            desk.mix(&mut y);
            desk.end(&mut shared);
            desk.tidy();
            assert_eq!(x, y, "buffer {call}");
            assert_eq!(plain.is_playing(a), shared.is_playing(b), "buffer {call}");
        }
        assert_eq!(shared.count(), 0);
    }

    #[test]
    fn what_is_asked_while_the_desk_mixes_holds_from_the_next_buffer() {
        let sound = Arc::new(tone(RATE, 1.0));
        let (mut m, mut desk) = (Mixer::new(), Desk::default());
        let (kept, stopped) = (m.play(sound.clone(), 0.5, 0.0, true), m.play(sound.clone(), 0.5, 0.0, true));
        let stream = m.play_stream(Arc::from(wav(4000)), "wav", 0.5, true).expect("plays");
        let mut out = [0; 1024];
        desk.begin(&mut m, 512);
        assert_eq!(m.count(), 3);
        assert!(m.is_playing(kept) && m.is_playing(stopped) && m.is_playing(stream));
        m.set(kept, 0.0, 0.0);
        m.stop(stopped);
        assert!(!m.is_playing(stopped));
        assert!(!m.take(stream).is_empty(), "a stream comes back to who stops it");
        let new = m.play(sound, 0.0, 0.0, true);
        desk.mix(&mut out);
        assert!(out.iter().any(|&s| s != 0));
        desk.end(&mut m);
        desk.tidy();
        assert_eq!(m.count(), 2);
        assert!(m.is_playing(kept) && m.is_playing(new) && !m.is_playing(stopped));
        // Fades out over the next buffer, then silent.
        m.mix(&mut out);
        assert!(out.iter().any(|&s| s != 0));
        m.mix(&mut out);
        assert!(out.iter().all(|&s| s == 0));
    }

    #[test]
    fn volume_changes_apply_to_a_playing_channel_and_master() {
        let sound = Arc::new(tone(RATE, 0.5));
        let mut mixer = Mixer::new();
        mixer.set_volume(Volume::Music, 0.0);
        let id = mixer.play_on(sound.clone(), 1.0, 0.0, true, Volume::Music);
        let mut buffer = [0; 512];
        mixer.mix(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0));

        mixer.play(sound, 0.25, 0.0, false);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&sample| sample != 0), "effects remain audible");
        mixer.set_volume(Volume::Master, 0.0);
        mixer.set_volume(Volume::Music, 1.0);
        mixer.mix(&mut buffer);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0));
        mixer.set_volume(Volume::Master, 1.0);
        mixer.set_volume(Volume::Effects, 0.0);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&sample| sample != 0));
        assert!(mixer.is_playing(id));
    }

    #[test]
    fn clips_resample_end_and_pan() {
        let mut m = Mixer::new();
        // 0.5 s at 22,050 Hz: 24,000 output frames.
        let id = m.play(Arc::new(tone(22_050, 0.5)), 1.0, -1.0, false);
        let mut out = vec![0i16; 2 * 1000];
        let mut frames = 0;
        let mut right_energy = 0i64;
        while m.is_playing(id) && frames < 100_000 {
            m.mix(&mut out);
            right_energy += out.chunks(2).map(|f| (f[1] as i64).abs()).sum::<i64>();
            frames += 1000;
        }
        assert!((24_000..=25_000).contains(&frames), "{frames}");
        assert!(right_energy < 1000, "panned hard left, right side silent: {right_energy}");
    }

    #[test]
    fn a_silent_stream_keeps_its_place() {
        // 4 s of a slow ramp at 44.1 kHz mono as a WAV stream.
        let n = 44_100 * 4;
        let mono: Vec<i16> = (0..n).map(|i| ((i % 20_000) as i32 - 10_000) as i16).collect();
        let stereo: Vec<i16> = mono.iter().flat_map(|&s| [s, s]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        let (mut heard, mut muted) = (Mixer::new(), Mixer::new());
        let a = heard.play_stream(bytes.clone(), "wav", 1.0, true).unwrap();
        let b = muted.play_stream(bytes, "wav", 0.0, true).unwrap();
        let (mut x, mut y) = (vec![0i16; 2000], vec![0i16; 2000]);
        for _ in 0..150 {
            heard.mix(&mut x);
            muted.mix(&mut y);
        }
        assert!(y.iter().all(|&s| s == 0));
        heard.set(a, 1.0, 0.0);
        muted.set(b, 1.0, 0.0);
        heard.mix(&mut x); // the unmuted one ramps up during this call
        muted.mix(&mut y);
        heard.mix(&mut x);
        muted.mix(&mut y);
        assert_eq!(x, y, "the stream that was silent plays from the same place");
    }

    #[test]
    fn a_stream_starts_part_way_in() {
        // Two seconds of a 1 kHz-ish square wave at 48 kHz.
        let samples: Vec<i16> = (0..96_000).map(|i| if (i / 24) % 2 == 0 { 8000 } else { -8000 }).collect();
        let stereo: Vec<i16> = samples.iter().flat_map(|&v| [v, v]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        assert!((duration(bytes.clone(), "wav").unwrap() - 2.0).abs() < 0.01);
        let mut m = Mixer::new();
        let id = m.play_stream_from(bytes.clone(), "wav", 1.0, 1.5).unwrap();
        let mut buf = vec![0i16; 2 * 4800];
        let mut mixed = 0;
        while m.is_playing(id) && mixed < 40 {
            m.mix(&mut buf);
            mixed += 1;
        }
        // Half a second left: about five 0.1 s buffers.
        assert!((4..=7).contains(&mixed), "{mixed}");
        assert!(m.play_stream_from(bytes, "wav", 1.0, 5.0).is_err());
    }

    #[test]
    fn a_stream_decoded_ahead_mixes_as_one_decoded_in_the_mix() {
        let mono: Vec<i16> = (0..48_000).map(|i| ((i * 37) % 16_000) as i16 - 8000).collect();
        let stereo: Vec<i16> = mono.iter().flat_map(|&s| [s, s / 2]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        let (mut inline, mut later) = (Mixer::new(), Mixer::new());
        let ahead = later.decode_ahead();
        let b = later.play_stream(bytes.clone(), "wav", 0.8, false).unwrap();
        let (mut x, mut y) = (vec![0i16; 1024], vec![0i16; 1024]);
        // Nothing decoded yet: silent, still playing, its place kept.
        later.mix(&mut y);
        assert!(y.iter().all(|&s| s == 0) && later.is_playing(b));
        assert!(later.starved());
        let a = inline.play_stream(bytes, "wav", 0.8, false).unwrap();
        let mut calls = 0;
        while inline.is_playing(a) && calls < 200 {
            inline.mix(&mut x);
            while ahead.work(4096) > 0 {}
            later.mix(&mut y);
            assert_eq!(x, y, "call {calls}");
            assert!(!later.starved());
            calls += 1;
        }
        assert!((90..=96).contains(&calls), "{calls}");
        assert!(!later.is_playing(b), "ends with the file");
    }

    #[test]
    fn primed_audio_plays_while_the_worker_owns_the_decoder() {
        let bytes: Arc<[u8]> = wav_bytes(&vec![5000; 32000]).into();
        let mut track = Mixer::prepare_stream(bytes, "wav", 0.0).unwrap();
        track.prime();
        let mut mixer = Mixer::new();
        let ahead = mixer.decode_ahead();
        mixer.add_prepared(track, 1.0, false, Volume::Music);
        let q = ahead.0.lock().unwrap()[0].upgrade().unwrap();
        let source = q.lock().unwrap().source.take().unwrap();
        let mut out = [0; 1024];
        for _ in 0..8 {
            assert_eq!(ahead.work(8192), 0);
            mixer.mix(&mut out);
            // Constant-power centre pan applies sqrt(0.5) to each side.
            assert!(out.iter().all(|&x| x == 3535));
            assert!(!mixer.starved());
        }
        q.lock().unwrap().source = Some(source);
        assert!(ahead.work(8192) > 0);
    }

    #[test]
    fn seek_loop_and_unmute_follow_the_same_samples_with_a_worker() {
        let pcm: Vec<i16> = (0..16000).map(|i| (i * 19 % 12000) as i16).collect();
        let bytes: Arc<[u8]> = wav_bytes(&pcm).into();
        let (mut reference, mut buffered) = (Mixer::new(), Mixer::new());
        let ahead = buffered.decode_ahead();
        let start = || Mixer::prepare_stream(bytes.clone(), "wav", 0.031).unwrap();
        reference.add_prepared(start(), 1.0, true, Volume::Music);
        let id = buffered.add_prepared(start(), 1.0, true, Volume::Music);
        let (mut x, mut y) = ([0; 1024], [0; 1024]);
        for i in 0..64 {
            if i == 5 || i == 24 {
                buffered.set(id, if i == 5 { 0.0 } else { 1.0 }, 0.0);
            }
            while ahead.work(4096) > 0 {}
            reference.mix(&mut x);
            buffered.mix(&mut y);
            if i < 5 || i > 24 {
                assert_eq!(x, y, "buffer {i}");
            } else if (6..24).contains(&i) {
                assert_eq!(y, [0; 1024]);
            }
        }
    }

    #[test]
    fn a_stream_that_ended_leaves_no_file_for_the_mix_to_close() {
        let pcm: Vec<i16> = (0..3000).map(|i| (i * 13 % 17000) as i16).collect();
        let path = std::env::temp_dir().join(format!("nvv-audio-ended-{}.wav", std::process::id()));
        std::fs::write(&path, wav_bytes(&pcm)).unwrap();
        let mut m = Mixer::new();
        let ahead = m.decode_ahead();
        m.add_prepared(Mixer::prepare_file(&path, "wav", 0.0).unwrap(), 1.0, false, Volume::Voice);
        while ahead.work_for_playback() > 0 {}
        let Body::Buffered { queue, .. } = &m.playing[0].body else { panic!("not decoded ahead") };
        {
            let q = queue.lock().unwrap();
            assert!(q.ended && q.source.is_none() && !q.pcm.is_empty());
        }
        // What was decoded is still heard to its end.
        let mut out = [0i16; 1024];
        m.mix(&mut out);
        assert!(m.count() == 1 && out.iter().any(|x| *x != 0));
        for _ in 0..20 {
            m.mix(&mut out);
        }
        assert_eq!(m.count(), 0);
        drop(m);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn file_stream_matches_memory_across_seek_and_multiple_loops() {
        compare_file_loop(false);
    }

    #[test]
    fn file_playback_survives_299_ms_decoder_stalls() {
        compare_file_loop(true);
    }

    fn compare_file_loop(stalls: bool) {
        let pcm: Vec<i16> = (0..100_000).map(|i| (i * 13 % 17000) as i16).collect();
        let data = wav_bytes(&pcm);
        let path = std::env::temp_dir().join(format!("nvv-audio-{stalls}-{}.wav", std::process::id()));
        let mut f = std::fs::File::create_new(&path).unwrap();
        std::io::Write::write_all(&mut f, &data).unwrap();
        drop(f);
        let track = Mixer::prepare_file(&path, "wav", 0.125).unwrap();
        assert!(matches!(track.0.source, Source::File(_)));
        assert!(track.0.buf.len() < pcm.len());
        let (mut reference, mut actual) = (Mixer::new(), Mixer::new());
        let ahead = actual.decode_ahead();
        reference.add_prepared(Mixer::prepare_stream(data.into(), "wav", 0.125).unwrap(), 1.0, true, Volume::Music);
        actual.add_prepared(track, 1.0, true, Volume::Music);
        let (mut a, mut b) = ([0; 1024], [0; 1024]);
        for i in 0..320 {
            // Periodically stop servicing the decoder for 28 callbacks
            // (299 ms at 48 kHz), including a stall across the loop point.
            if !stalls {
                while ahead.work(8192) > 0 {}
            } else if !(10..38).contains(&(i % 80)) {
                while ahead.work_for_playback() > 0 {}
            }
            actual.mix(&mut a);
            reference.mix(&mut b);
            assert_eq!(a, b, "buffer {i}");
            assert!(!actual.starved());
        }
        drop(actual);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn wav_round_trip() {
        let s: Vec<i16> = (0..48_000).map(|i| (i % 200) as i16 * 100).collect();
        let d = decode(wav_bytes(&s), "wav").unwrap();
        assert_eq!((d.rate, d.channels, d.data.len()), (RATE, 2, s.len()));
        assert!(d.data.iter().eq(s.iter().copied()));
        // Read as it goes, the same samples; as one block, the same place for each.
        let f = std::env::temp_dir().join(format!("nvv-audio-pieces-{}.wav", std::process::id()));
        std::fs::write(&f, wav_bytes(&s)).unwrap();
        let g = decode_file(&f, "wav").unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(g.data.iter().eq(s.iter().copied()));
        assert!((0..s.len()).all(|i| g.data.at(i) == s[i]));
    }
}
