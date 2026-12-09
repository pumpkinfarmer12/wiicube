//! Sound: a thread of its own takes what is to be heard, reads and decodes the files of `sounds.pack`
//! when they are first needed, and plays them on the console's mixer (AX), on the TV and the GamePad.
//! Loudness falls off and turns left and right as Java's sound engine has it.
//!
//! The mixer belongs to one core: its own thread stays on the one it was started on, and its interrupts come
//! to the main core. Started or spoken to from another, a real console stays silent, and stops dead when the
//! system wants the screens. So all of AX is used on the main core ([`crate::sys::Core::Draw`]); only reading
//! and decoding go on elsewhere.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cafe_sys::sndcore2 as ax;
use cafe_sys::sndcore2::device::DeviceType;
use cafe_sys::sndcore2::voice::{self, DeviceMixData, Format, Loop, Offsets, Priority, SrcType, State, VeData, Voice};

use crate::math::Random;
use crate::queue::{self, Receiver, RecvTimeoutError, Sender};

/// Which sound.
#[derive(Clone, Debug)]
pub enum What {
    /// `minecraft:sound_event`'s number.
    Number(u16),
    Named(String),
}

/// Something to be heard: at a place, or (none) right at the ear.
#[derive(Clone, Debug)]
pub struct Cue {
    pub what: What,
    pub at: Option<[f64; 3]>,
    pub volume: f32,
    pub pitch: f32,
    /// Which kind of sound it is ([`crate::sys::SOUNDS`]).
    pub source: u8,
}

/// What music there is: an event, how long to wait between two songs in seconds, and whether it
/// doesn't wait for the last to end.
#[derive(Clone, PartialEq, Debug)]
pub struct Tune {
    pub name: String,
    pub waits: (f32, f32),
    pub now: bool,
}

impl Tune {
    pub fn menu() -> Tune {
        Tune { name: "music.menu".into(), waits: (1.0, 30.0), now: true }
    }

    pub fn game(name: &str) -> Tune {
        Tune { name: name.into(), waits: (600.0, 1200.0), now: false }
    }
}

enum Say {
    Cue(Cue),
    Ear([f32; 3], [f32; 3]),
    /// Music and everything else, 0 to 1.
    Loud(f32, f32),
    Tune(Tune),
    /// What is heard all the time, if anything.
    Hum(String),
    /// A jukebox gets a record, or none, and how loud records are.
    Disc([i32; 3], Option<String>, f32),
    /// The server ends sounds: of a kind, of a name, or all.
    Quiet(Option<u8>, Option<String>),
    /// The world is gone: quiet.
    Hush,
    /// The game is ending: let go of the mixer, then answer.
    End(Sender<()>),
    /// The system takes the console: be quiet, answer, and wait for the next word.
    Rest(Sender<()>),
}

/// A file to read and decode, away from the mixer's thread: the card and the decoder take a while.
struct Job {
    file: u16,
    at: (u64, u32),
    stereo: bool,
}

/// The way to the sound thread; does nothing where there are no sounds.
pub struct Sound(Option<Sender<Say>>);

/// Whether the mixer is there to be spoken to.
static MIXER: AtomicBool = AtomicBool::new(false);

/// Starts the mixer. On the main thread only, like its end.
fn mixer_on() {
    if MIXER.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        let mut result = ax::InitError::SUCCESS;
        if ax::is_init() == 0 {
            let params = ax::InitParams { renderer: ax::InitRenderer::KHZ_48, frame_size: 0, pipeline: ax::InitPipeline::SINGLE };
            result = ax::init_with_params(&params);
        }
        crate::say!("mixer on (core {}): {}, {} Hz", cafe_sys::coreinit::core::get_core_id(), result.0, ax::get_input_samples_per_sec());
    }
    MIXER.store(true, Ordering::Relaxed);
}

fn mixer_off() {
    if MIXER.swap(false, Ordering::Relaxed) {
        unsafe { ax::quit() };
        crate::say!("mixer off");
    }
}

struct Choice {
    file: u16,
    weight: u32,
    volume: f32,
    pitch: f32,
    far: f32,
}

/// Samples as the mixer takes them, a channel after the other.
struct Pcm {
    channels: Vec<Vec<i16>>,
    rate: f32,
}

struct Playing {
    voices: Vec<*mut Voice>,
    pcm: Arc<Pcm>,
    at: Option<[f32; 3]>,
    volume: f32,
    far: f32,
    music: bool,
    /// A biome's loop, by name; it comes and goes slowly.
    hum: Option<String>,
    /// Which event, and which kind of sound.
    what: (u16, u8),
    /// Where the jukebox is, if it is a record.
    disc: Option<[i32; 3]>,
    pitch: f32,
    begun: Instant,
}

impl Playing {
    fn new(pcm: Arc<Pcm>, volume: f32, what: (u16, u8)) -> Playing {
        Playing { voices: Vec::new(), pcm, at: None, volume, far: 16.0, music: false, hum: None, what, disc: None, pitch: 1.0, begun: Instant::now() }
    }
}

impl Sound {
    /// Opens `sounds.pack` and starts the thread.
    pub fn start() -> Sound {
        let path = format!("{}/sounds.pack", crate::sys::FOLDER);
        // Tried here first, so it is known early whether there is any.
        if let Err(e) = Engine::open(&path) {
            crate::say!("no sound: {path}: {e}");
            return Sound(None);
        }
        mixer_on();
        let (tx, rx) = queue::channel();
        let ok = crate::sys::thread("sound").spawn(move || Engine::open(&path).map(|e| e.run(&rx)));
        Sound(ok.is_ok().then_some(tx))
    }

    fn say(&self, s: Say) {
        if let Some(tx) = &self.0 {
            let _ = tx.send(s);
        }
    }

    pub fn play(&self, cue: Cue) {
        self.say(Say::Cue(cue));
    }

    /// Where the ears are, and which way is right.
    pub fn ear(&self, at: [f32; 3], right: [f32; 3]) {
        self.say(Say::Ear(at, right));
    }

    pub fn loud(&self, music: f32, sounds: f32) {
        self.say(Say::Loud(music, sounds));
    }

    /// What music goes with where the player is.
    pub fn tune(&self, t: Tune) {
        self.say(Say::Tune(t));
    }

    pub fn disc(&self, at: [i32; 3], song: Option<String>, loud: f32) {
        self.say(Say::Disc(at, song, loud));
    }

    pub fn quiet(&self, (source, name): (Option<u8>, Option<String>)) {
        self.say(Say::Quiet(source, name));
    }

    pub fn hum(&self, name: &str) {
        self.say(Say::Hum(name.into()));
    }

    /// The sounds are over for good, and the mixer with them.
    pub fn end(&self) {
        if self.still(Say::End) {
            mixer_off();
        }
    }

    /// Silence until [`Sound::wake`]. The mixer stays on, as WHB and SDL leave it: the system mutes a
    /// game in the background by itself, and quitting it then is what nobody else does.
    pub fn rest(&self) {
        self.still(Say::Rest);
    }

    pub fn wake(&self) {
        if self.0.is_some() {
            mixer_on();
        }
    }

    /// Has the sound thread let go of the mixer; false if it is still in the middle of something with it.
    fn still(&self, word: impl FnOnce(Sender<()>) -> Say) -> bool {
        let (tx, rx) = queue::channel();
        self.say(word(tx));
        match rx.recv_timeout(Duration::from_secs(1)) {
            // Taking the mixer away then would be worse.
            Err(RecvTimeoutError::Timeout) => {
                crate::say!("the sound thread doesn't answer");
                false
            }
            // Done; or there is no such thread any more.
            _ => true,
        }
    }

    pub fn hush(&self) {
        self.say(Say::Hush);
    }
}

/// Something to be heard once its file is decoded.
struct Start {
    at: Option<[f32; 3]>,
    volume: f32,
    far: f32,
    pitch: f32,
    hum: Option<String>,
    what: (u16, u8),
    asked: Instant,
}

struct Engine {
    path: String,
    /// Where the files start, and each one's place and length.
    base: u64,
    files: Vec<(u32, u32)>,
    events: Vec<Vec<Choice>>,
    by_name: HashMap<String, u16>,
    /// Decoded sounds, with when each was last used.
    kept: HashMap<u16, (Arc<Pcm>, Instant)>,
    playing: Vec<Playing>,
    ear: [f32; 3],
    right: [f32; 3],
    loud: (f32, f32),
    random: Random,
    tune: Tune,
    hum: String,
    /// When the next song starts; none while one plays or is being read.
    next_song: Option<Instant>,
    /// Songs with the tune they are for.
    songs: (Sender<(String, Option<Pcm>)>, Receiver<(String, Option<Pcm>)>),
    jobs: Option<Sender<Job>>,
    done: (Sender<(u16, Option<Pcm>)>, Receiver<(u16, Option<Pcm>)>),
    /// What waits for each file.
    waiting: HashMap<u16, Vec<Start>>,
    /// Samples the mixer may be in the middle of for another moment.
    gone: Vec<(Arc<Pcm>, Instant)>,
    rate: f32,
    /// The log says once whether the mixer really plays: a console without sound can't be looked into otherwise.
    checked: bool,
    had_song: bool,
    /// The records that are to play, and those that have been read: where, which, how loud.
    discs: HashMap<[i32; 3], String>,
    records: (Sender<(Record, Arc<Pcm>)>, Receiver<(Record, Arc<Pcm>)>),
}

struct Record {
    at: [i32; 3],
    name: String,
    loud: f32,
}

/// The most that sound at once, and how much decoded sound to keep.
const MOST: usize = 40;
const KEEP: usize = 48 << 20;

impl Engine {
    fn open(path: &str) -> Result<Engine, String> {
        let words = |e: std::io::Error| e.to_string();
        let mut file = File::open(path).map_err(words)?;
        let mut b = vec![0u8; 12];
        file.read_exact(&mut b).map_err(words)?;
        if &b[..4] != b"HZWS" || b[7] != 1 {
            return Err("not a sound pack this app reads".into());
        }
        // The tables are well under a megabyte.
        let mut t = Vec::new();
        file.by_ref().take(2 << 20).read_to_end(&mut t).map_err(words)?;
        let mut at = 0usize;
        let mut take = |n: usize| -> Result<&[u8], String> {
            at += n;
            t.get(at - n..at).ok_or_else(|| "cut short".to_string())
        };
        let u16_at = |b: &[u8], i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        let u32_at = |b: &[u8], i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let (mut events, mut by_name) = (Vec::new(), HashMap::new());
        for i in 0..u32::from_be_bytes([b[8], b[9], b[10], b[11]]) {
            let n = take(1)?[0] as usize;
            by_name.insert(String::from_utf8_lossy(take(n)?).into_owned(), i as u16);
            let n = take(1)?[0] as usize;
            events.push(
                take(n * 12)?
                    .chunks_exact(12)
                    .map(|c| Choice { file: u16_at(c, 0), weight: u32::from(c[2]), volume: f32::from_bits(u32_at(c, 3)), pitch: f32::from_bits(u32_at(c, 7)), far: f32::from(c[11]) })
                    .collect(),
            );
        }
        let n = u32_at(take(4)?, 0) as usize;
        let files = take(n * 8)?.chunks_exact(8).map(|c| (u32_at(c, 0), u32_at(c, 4))).collect();
        Ok(Engine {
            path: path.into(),
            base: 12 + at as u64,
            files,
            events,
            by_name,
            kept: HashMap::new(),
            playing: Vec::new(),
            ear: [0.0; 3],
            right: [1.0, 0.0, 0.0],
            loud: (0.5, 1.0),
            random: Random::new(17),
            tune: Tune::menu(),
            hum: String::new(),
            next_song: Some(Instant::now() + Duration::from_secs(1)),
            songs: queue::channel(),
            jobs: None,
            done: queue::channel(),
            waiting: HashMap::new(),
            gone: Vec::new(),
            rate: 48000.0,
            checked: false,
            had_song: false,
            discs: HashMap::new(),
            records: queue::channel(),
        })
    }

    fn run(mut self, rx: &Receiver<Say>) {
        // Before the drawing, which is on the same core: it is little work, every now and then.
        crate::sys::place(crate::sys::Core::Draw, 15);
        self.rate = unsafe { ax::get_input_samples_per_sec() } as f32;
        let (tx, jobs) = queue::channel::<Job>();
        let (out, path) = (self.done.0.clone(), self.path.clone());
        let _ = crate::sys::thread("decoder").spawn(move || {
            crate::sys::place(crate::sys::Core::Workers, 19);
            let Ok(mut file) = File::open(&path) else { return };
            for j in jobs {
                let _work = crate::sys::work();
                let pcm = read(&mut file, j.at).and_then(|b| decode(b, j.stereo));
                if out.send((j.file, pcm)).is_err() {
                    return;
                }
            }
        });
        self.jobs = Some(tx);
        crate::say!("{} sounds", self.events.len());
        let mut told = Instant::now();
        loop {
            let mut next = match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(s) => Some(s),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            while let Some(s) = next.take() {
                match s {
                    Say::End(tx) => {
                        self.stop(|_| true);
                        let _ = tx.send(());
                        return;
                    }
                    Say::Rest(tx) => {
                        let cut = self.cut();
                        let _ = tx.send(());
                        // The next word ends the rest; everything goes on from where it was.
                        next = rx.recv().ok();
                        self.checked = false;
                        if !matches!(next, Some(Say::End(_) | Say::Rest(_))) {
                            for (p, from) in cut {
                                self.begin(p, from);
                            }
                        }
                        continue;
                    }
                    s => self.take(s),
                }
                next = rx.try_recv().ok();
            }
            self.tidy();
            if option_env!("WIICUBE_DEMO").is_some() && told.elapsed().as_secs() >= 10 {
                told = Instant::now();
                self.tell();
            }
        }
    }

    /// For the log: what plays, and whether the mixer is getting on with it.
    fn tell(&self) {
        let at = |v: &*mut Voice| {
            let mut o: Offsets = unsafe { core::mem::zeroed() };
            unsafe { voice::get_offsets(*v, &mut o) };
            format!("{}/{}", o.current_offset, o.end_offset)
        };
        let list: Vec<String> = self.playing.iter().take(6).map(|p| format!("{}{:.1} s at {}", if p.music { "music " } else { "" }, p.pcm.channels[0].len() as f32 / p.pcm.rate, p.voices.iter().map(at).collect::<Vec<_>>().join(" "))).collect();
        crate::say!("sound: {} kept, playing {list:?}", self.kept.len());
    }

    fn take(&mut self, s: Say) {
        match s {
            Say::Cue(c) => self.start(&c),
            Say::Ear(at, right) => (self.ear, self.right) = (at, right),
            Say::Loud(m, s) => {
                // Music turned down to nothing stops; turned up again, it starts soon.
                if m == 0.0 {
                    self.stop(|p| p.music);
                    self.next_song = None;
                } else if self.loud.0 == 0.0 {
                    self.next_song = Some(Instant::now() + Duration::from_secs(3));
                }
                self.loud = (m, s);
                self.mix();
            }
            Say::Tune(t) if t != self.tune => {
                // Java lets a song play on in the game, but the menu's ends with the menu.
                if t.now || self.tune.now {
                    self.had_song = false;
                    self.stop(|p| p.music);
                    self.next_song = Some(Instant::now() + Duration::from_secs(if t.now { 1 } else { 5 }));
                }
                self.tune = t;
            }
            Say::Tune(_) => {}
            Say::Hum(name) if name != self.hum => {
                self.hum = name;
                let known = self.playing.iter().any(|p| p.hum.as_ref() == Some(&self.hum));
                if !known && let Some((file, (volume, pitch, _))) = self.by_name.get(&self.hum).copied().and_then(|e| self.choose(e)) {
                    let hum = Some(self.hum.clone());
                    self.fetch(file, Start { at: None, volume, far: 16.0, pitch, hum, what: (0xFFFF, 8), asked: Instant::now() });
                }
            }
            Say::Hum(_) => {}
            Say::Disc(at, song, loud) => {
                self.discs.remove(&at);
                self.stop(|p| p.disc == Some(at));
                let Some(name) = song else { return };
                let Some(place) = self.by_name.get(&name).copied().and_then(|e| self.choose(e)).and_then(|(file, _)| self.place_of(file)) else { return };
                self.discs.insert(at, name.clone());
                let (tx, path) = (self.records.0.clone(), self.path.clone());
                let _ = crate::sys::thread("record").spawn(move || {
                    crate::sys::place(crate::sys::Core::Workers, 24);
                    let _work = crate::sys::work();
                    if let Some(bytes) = File::open(&path).ok().and_then(|mut f| read(&mut f, place)) {
                        stream(bytes, |pcm| {
                            let _ = tx.send((Record { at, name, loud }, pcm));
                        });
                    }
                });
            }
            Say::Quiet(source, name) => {
                let event = name.as_ref().map(|n| self.by_name.get(n).copied().unwrap_or(0xFFFE));
                let meant = |w: (u16, u8)| source.is_none_or(|s| s == w.1) && event.is_none_or(|e| e == w.0);
                for list in self.waiting.values_mut() {
                    list.retain(|s| s.hum.is_some() || !meant(s.what));
                }
                let music = source.is_none_or(|s| s == 1) && name.as_ref().is_none_or(|n| n.starts_with("music"));
                self.stop(|p| if p.music { music } else { p.hum.is_none() && meant(p.what) });
            }
            Say::Hush => {
                self.discs.clear();
                self.stop(|p| !p.music);
            }
            Say::End(_) | Say::Rest(_) => {}
        }
    }

    fn stop(&mut self, which: impl Fn(&Playing) -> bool) {
        let gone = &mut self.gone;
        self.playing.retain(|p| {
            if which(p) {
                for v in &p.voices {
                    unsafe {
                        voice::begin(*v);
                        voice::set_state(*v, State::STOPPED);
                        voice::end(*v);
                        voice::free(*v);
                    }
                }
                gone.push((p.pcm.clone(), Instant::now()));
                return false;
            }
            true
        });
    }

    /// Stops everything, and says where each was.
    fn cut(&mut self) -> Vec<(Playing, u32)> {
        let list = self.playing.iter().map(|p| {
            let mut o: Offsets = unsafe { core::mem::zeroed() };
            unsafe { voice::get_offsets(p.voices[0], &mut o) };
            let again = Playing { at: p.at, far: p.far, music: p.music, hum: p.hum.clone(), disc: p.disc, pitch: p.pitch, ..Playing::new(p.pcm.clone(), p.volume, p.what) };
            (again, o.current_offset)
        });
        let list = list.collect();
        self.stop(|_| true);
        list
    }

    /// Lets go of what has ended, follows what is far or near, and sees to the music.
    fn tidy(&mut self) {
        if !self.checked
            && let Some(p) = self.playing.iter().find(|p| p.begun.elapsed().as_millis() > 300)
        {
            let mut o: Offsets = unsafe { core::mem::zeroed() };
            unsafe { voice::get_offsets(p.voices[0], &mut o) };
            let over = unsafe { voice::is_running(p.voices[0]) } == 0;
            crate::say!("{}", if over || o.current_offset > 0 { "the mixer plays" } else { "the mixer stands still: no sound" });
            self.checked = true;
        }
        self.playing.retain(|p| {
            let on = p.voices.iter().any(|v| unsafe { voice::is_running(*v) } != 0);
            if !on {
                for v in &p.voices {
                    unsafe { voice::free(*v) };
                }
            }
            on
        });
        self.gone.retain(|g| g.1.elapsed().as_millis() < 50);
        while let Ok((file, pcm)) = self.done.1.try_recv() {
            let Some(pcm) = pcm.map(Arc::new) else {
                self.waiting.remove(&file);
                continue;
            };
            for s in self.waiting.remove(&file).into_iter().flatten() {
                if s.hum.is_none() {
                    self.keep(file, pcm.clone());
                }
                self.now(pcm.clone(), s);
            }
        }
        // Loops come up to full in two seconds, and go as slowly.
        for p in &mut self.playing {
            if let Some(h) = &p.hum {
                p.volume = (p.volume + if *h == self.hum { 0.01 } else { -0.01 }).min(1.0);
            }
        }
        self.stop(|p| p.hum.is_some() && p.volume < 0.0);
        self.mix();
        if let Ok((name, song)) = self.songs.1.try_recv() {
            match song {
                // The menu's song may be ready only once the game has begun.
                Some(_) if name != self.tune.name && (self.tune.now || name == Tune::menu().name) => {}
                Some(pcm) if self.loud.0 > 0.0 => self.begin(Playing { music: true, ..Playing::new(Arc::new(pcm), 1.0, (0xFFFF, 1)) }, 0),
                // Turned off meanwhile: turned up again, a song is asked for then.
                Some(_) => {}
                None => self.next_song = Some(Instant::now() + Duration::from_secs(60)),
            }
        }
        if let Ok((r, pcm)) = self.records.1.try_recv()
            && self.discs.get(&r.at) == Some(&r.name)
        {
            let event = self.by_name.get(&r.name).copied().unwrap_or(0xFFFF);
            self.begin(Playing { at: Some(r.at.map(|v| v as f32 + 0.5)), far: 64.0, disc: Some(r.at), ..Playing::new(pcm, r.loud, (event, 2)) }, 0);
        }
        let (name, (least, most)) = (self.tune.name.clone(), self.tune.waits);
        if self.next_song.is_some_and(|t| t <= Instant::now()) {
            self.next_song = None;
            // With the music off, no song is read: a whole one decoded is some 60 MiB.
            if self.loud.0 > 0.0
                && let Some(at) = self.by_name.get(&name).copied().and_then(|e| self.choose(e)).and_then(|(file, _)| self.place_of(file)) {
                // A song takes a while to read and decode, behind everything else.
                let (tx, path) = (self.songs.0.clone(), self.path.clone());
                let _ = crate::sys::thread("song").spawn(move || {
                    crate::sys::place(crate::sys::Core::Workers, 25);
                    let _work = crate::sys::work();
                    let pcm = File::open(&path).ok().and_then(|mut f| read(&mut f, at)).and_then(|b| decode(b, true));
                    let _ = tx.send((name, pcm));
                });
            }
        } else if self.next_song.is_none() && self.loud.0 > 0.0 && self.waiting_over() {
            self.next_song = Some(Instant::now() + Duration::from_secs_f32(self.random.between(least, most)));
        }
    }

    /// A song that played has ended.
    fn waiting_over(&mut self) -> bool {
        let playing = self.playing.iter().any(|p| p.music);
        std::mem::replace(&mut self.had_song, playing) && !playing
    }

    fn place_of(&self, file: u16) -> Option<(u64, u32)> {
        let (at, len) = *self.files.get(file as usize)?;
        Some((self.base + u64::from(at), len))
    }

    /// Plays a file that isn't decoded yet as soon as it is.
    fn fetch(&mut self, file: u16, start: Start) {
        let stereo = start.hum.is_some();
        let (Some(at), Some(jobs)) = (self.place_of(file), &self.jobs) else { return };
        let list = self.waiting.entry(file).or_default();
        if list.is_empty() {
            let _ = jobs.send(Job { file, at, stereo });
        }
        list.push(start);
    }

    fn now(&mut self, pcm: Arc<Pcm>, s: Start) {
        // What comes much too late is better not heard.
        if s.hum.is_none() && s.asked.elapsed().as_millis() > 700 || s.hum.as_ref().is_some_and(|h| *h != self.hum) {
            return;
        }
        let volume = if s.hum.is_some() { 0.0 } else { s.volume };
        self.begin(Playing { at: s.at, far: s.far, pitch: s.pitch, hum: s.hum, ..Playing::new(pcm, volume, s.what) }, 0);
    }

    /// One of an event's files, by weight, with its loudness, pitch and reach.
    fn choose(&mut self, event: u16) -> Option<(u16, (f32, f32, f32))> {
        let list = self.events.get(event as usize)?;
        let all: u32 = list.iter().map(|c| c.weight).sum();
        if all == 0 {
            return None;
        }
        let mut n = self.random.below(all as i32) as u32;
        let c = list.iter().find(|c| {
            let here = n < c.weight;
            n = n.saturating_sub(c.weight);
            here
        })?;
        Some((c.file, (c.volume, c.pitch, c.far)))
    }

    fn start(&mut self, c: &Cue) {
        if self.loud.1 <= 0.0 {
            return;
        }
        let event = match &c.what {
            What::Number(n) => *n,
            What::Named(n) => match self.by_name.get(n) {
                Some(e) => *e,
                None => return,
            },
        };
        if option_env!("WIICUBE_DEMO").is_some() {
            crate::say!("heard {:?} {:.2} {:.2}", self.by_name.iter().find(|n| *n.1 == event).map(|n| n.0), c.volume, c.pitch);
        }
        let Some((file, (volume, pitch, far))) = self.choose(event) else { return };
        let volume = volume * c.volume;
        let reach = far * volume.max(1.0);
        let at = c.at.map(|p| p.map(|v| v as f32));
        if volume <= 0.0 || at.is_some_and(|p| self.distance(p) > reach) || self.playing.len() >= MOST {
            return;
        }
        let pcm = match self.kept.get_mut(&file) {
            Some((p, used)) => {
                *used = Instant::now();
                p.clone()
            }
            None => {
                self.fetch(file, Start { at, volume, far: reach, pitch: (pitch * c.pitch).clamp(0.5, 2.0), hum: None, what: (event, c.source), asked: Instant::now() });
                return;
            }
        };
        self.begin(Playing { at, far: reach, pitch: (pitch * c.pitch).clamp(0.5, 2.0), ..Playing::new(pcm, volume, (event, c.source)) }, 0);
    }

    /// Remembers a decoded sound, and forgets those not heard for longest.
    fn keep(&mut self, file: u16, pcm: Arc<Pcm>) {
        self.kept.insert(file, (pcm, Instant::now()));
        let size = |p: &Pcm| p.channels.iter().map(|c| c.len() * 2).sum::<usize>();
        while self.kept.values().map(|(p, _)| size(p)).sum::<usize>() > KEEP {
            let Some(oldest) = self.kept.iter().min_by_key(|(_, (_, used))| *used).map(|(f, _)| *f) else { return };
            self.kept.remove(&oldest);
        }
    }

    fn distance(&self, p: [f32; 3]) -> f32 {
        (0..3).map(|i| (p[i] - self.ear[i]).powi(2)).sum::<f32>().sqrt()
    }

    /// Plays it, from a sample on.
    fn begin(&mut self, mut p: Playing, from: u32) {
        for samples in &p.pcm.channels {
            unsafe {
                let v = voice::acquire(Priority::NODROP, None, std::ptr::null_mut());
                if v.is_null() {
                    break;
                }
                voice::begin(v);
                voice::set_type(v, voice::Type::Normal);
                voice::set_ve(v, &VeData { volume: 0x8000, delta: 0 });
                voice::set_src_type(v, SrcType::Linear);
                voice::set_src_ratio(v, p.pcm.rate * p.pitch / self.rate);
                let offsets = Offsets {
                    format: Format::PCM16,
                    loop_flag: if p.hum.is_some() { Loop::ENABLED } else { Loop::DISABLED },
                    loop_offset: 0,
                    end_offset: samples.len() as u32 - 1,
                    current_offset: from.min(samples.len() as u32 - 1),
                    data: samples.as_ptr().cast(),
                };
                voice::set_offsets(v, &offsets);
                voice::end(v);
                p.voices.push(v);
            }
        }
        if p.voices.is_empty() {
            return;
        }
        self.set_mix(&p);
        for v in &p.voices {
            unsafe {
                voice::begin(*v);
                voice::set_state(*v, State::PLAYING);
                voice::end(*v);
            }
        }
        self.playing.push(p);
    }

    fn mix(&self) {
        for p in &self.playing {
            self.set_mix(p);
        }
    }

    /// How loud left and right: linear to nothing at its reach, turned by where it is.
    fn set_mix(&self, p: &Playing) {
        let mut gain = p.volume.min(1.0) * if p.music { self.loud.0 } else { self.loud.1 };
        let mut side = 0.0;
        if let Some(at) = p.at {
            let d = self.distance(at);
            gain *= (1.0 - d / p.far).clamp(0.0, 1.0);
            if d > 0.5 {
                side = (0..3).map(|i| (at[i] - self.ear[i]) * self.right[i]).sum::<f32>() / d;
            }
        }
        for (i, v) in p.voices.iter().enumerate() {
            let (l, r) = match (p.voices.len(), i) {
                (2, 0) => (1.0, 0.0),
                (2, _) => (0.0, 1.0),
                _ => {
                    let a = (side * 0.8 + 1.0) * core::f32::consts::FRAC_PI_4;
                    (a.cos(), a.sin())
                }
            };
            let volume = |g: f32| ((gain * g).clamp(0.0, 1.0) * 32767.0) as u16;
            unsafe {
                voice::begin(*v);
                for device in [DeviceType::Tv, DeviceType::Drc] {
                    let mut mix = [DeviceMixData::default(); 6];
                    mix[0].bus[0].volume = volume(l);
                    mix[1].bus[0].volume = volume(r);
                    let _ = voice::set_device_mix(*v, device, 0, mix.as_mut_ptr());
                }
                voice::end(*v);
            }
        }
    }
}

fn read(file: &mut File, (at, len): (u64, u32)) -> Option<Vec<u8>> {
    let mut b = vec![0u8; len as usize];
    file.seek(SeekFrom::Start(at)).ok()?;
    for part in b.chunks_mut(256 << 10) {
        crate::sys::breathe();
        file.read_exact(part).ok()?;
    }
    Some(b)
}

/// The mixer can't play samples that lie across a 512 MiB line of the console's memory. One that does
/// is copied: the copy, made while the first is still there, is elsewhere.
fn in_reach(c: Vec<i16>) -> Vec<i16> {
    let phys = |p: *const i16| unsafe { cafe_sys::coreinit::memory_map::effective_to_physical(p as _) } >> 29;
    let whole = |c: &Vec<i16>| phys(c.as_ptr()) == phys(unsafe { c.as_ptr().add(c.len().max(1) - 1) });
    if whole(&c) {
        return c;
    }
    let copy = c.clone();
    if whole(&copy) { copy } else { Vec::new() }
}

/// A record, heard while it is still being decoded, for that takes a while: it is handed on once there
/// are some seconds of it, and the rest is written ahead of the mixer.
fn stream(bytes: Vec<u8>, start: impl FnOnce(Arc<Pcm>)) -> Option<()> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::{FormatOptions, FormatReader};
    use symphonia::core::io::MediaSourceStream;
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut reader = symphonia::default::formats::OggReader::try_new(stream, &FormatOptions::default()).ok()?;
    let track = reader.default_track()?;
    let (id, params) = (track.id, track.codec_params.clone());
    let mut decoder = symphonia::default::get_codecs().make(&params, &DecoderOptions::default()).ok()?;
    let rate = params.sample_rate? as f32;
    let all = params.n_frames? as usize;
    let pcm = Arc::new(Pcm { channels: vec![in_reach(vec![0i16; all])], rate });
    if all < 2 || pcm.channels[0].len() != all {
        return None;
    }
    let flush = |from: usize, to: usize| unsafe { cafe_sys::coreinit::cache::dc_flush_range(pcm.channels[0].as_ptr().add(from).cast(), ((to - from) * 2) as u32) };
    flush(0, all);
    // Written here alone, always ahead of where the mixer (another processor) reads.
    let out = pcm.channels[0].as_ptr().cast_mut();
    let mut start = Some(start);
    let (mut at, mut flushed) = (0, 0);
    let mut buffer: Option<SampleBuffer<i16>> = None;
    while let Ok(packet) = reader.next_packet() {
        crate::sys::breathe();
        if packet.track_id() != id {
            continue;
        }
        let Ok(audio) = decoder.decode(&packet) else { continue };
        let (spec, frames) = (*audio.spec(), audio.frames());
        if frames == 0 {
            continue;
        }
        let (n, space) = (spec.channels.count().max(1), audio.capacity() as u64);
        let b = buffer.get_or_insert_with(|| SampleBuffer::new(space, spec));
        b.copy_planar_ref(audio);
        let s = b.samples();
        for i in 0..frames.min(all - at) {
            let v = if n >= 2 { ((i32::from(s[i]) + i32::from(s[frames + i])) / 2) as i16 } else { s[i] };
            unsafe { out.add(at + i).write_volatile(v) };
        }
        at += frames.min(all - at);
        if at - flushed > 8192 || at == all {
            flush(flushed, at);
            flushed = at;
        }
        if at as f32 > rate * 2.0 || at == all {
            match start.take() {
                Some(s) => s(pcm.clone()),
                // Taken out of the jukebox: nobody hears the rest.
                None if Arc::strong_count(&pcm) == 1 => return None,
                None => {}
            }
        }
    }
    flush(flushed, at);
    if let Some(s) = start {
        s(pcm.clone());
    }
    Some(())
}

/// An Ogg Vorbis file's samples, with the cache written back so the mixer sees them.
fn decode(bytes: Vec<u8>, stereo: bool) -> Option<Pcm> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::{FormatOptions, FormatReader};
    use symphonia::core::io::MediaSourceStream;
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut reader = symphonia::default::formats::OggReader::try_new(stream, &FormatOptions::default()).ok()?;
    let track = reader.default_track()?;
    let (id, params) = (track.id, track.codec_params.clone());
    let mut decoder = symphonia::default::get_codecs().make(&params, &DecoderOptions::default()).ok()?;
    let mut channels: Vec<Vec<i16>> = Vec::new();
    let mut rate = params.sample_rate.unwrap_or(44100) as f32;
    let mut buffer: Option<SampleBuffer<i16>> = None;
    while let Ok(packet) = reader.next_packet() {
        crate::sys::breathe();
        if packet.track_id() != id {
            continue;
        }
        let Ok(audio) = decoder.decode(&packet) else { continue };
        let (spec, frames) = (*audio.spec(), audio.frames());
        rate = spec.rate as f32;
        if frames == 0 {
            continue;
        }
        let n = spec.channels.count();
        // All of it at once: a song is tens of megabytes, and growing would take twice that.
        let all = params.n_frames.unwrap_or(0) as usize;
        channels.resize_with(n.min(2), || Vec::with_capacity(all));
        let space = audio.capacity() as u64;
        let b = buffer.get_or_insert_with(|| SampleBuffer::new(space, spec));
        b.copy_planar_ref(audio);
        for (c, to) in channels.iter_mut().enumerate() {
            to.extend_from_slice(&b.samples()[c * frames..][..frames]);
        }
    }
    // What has a place is heard from there, whole; only music keeps its two sides.
    if !stereo && channels.len() == 2 {
        let right = channels.pop()?;
        for (l, r) in channels[0].iter_mut().zip(right) {
            *l = ((i32::from(*l) + i32::from(r)) / 2) as i16;
        }
    }
    let channels: Vec<Vec<i16>> = channels.into_iter().map(in_reach).collect();
    if channels.is_empty() || channels.iter().any(|c| c.len() < 2) {
        return None;
    }
    for c in &channels {
        unsafe { cafe_sys::coreinit::cache::dc_flush_range(c.as_ptr().cast(), (c.len() * 2) as u32) };
    }
    Some(Pcm { channels, rate })
}
