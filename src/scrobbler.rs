//! The background process that tells last.fm what you listen to.
//! It is the only thing that scrobbles, so it can carry on when the player closes.

use crate::config::{self, Config};
use crate::lastfm::{Api, Credentials, Play};
use crate::mpd::{self, Client, Playing, Song, Status};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BATCH: usize = 50;

#[derive(Debug, PartialEq)]
pub enum Event {
    NowPlaying(Play),
    Listened(Play),
}

struct Current {
    id: Option<u32>,
    file: String,
    /// None when last.fm couldn't use it: no artist or title, or too short.
    play: Option<Play>,
    listened: f64,
    announced: bool,
    counted: bool,
    playing: bool,
    elapsed: f64,
    seen: f64,
    /// On the radio, the title is all that tells one track from the next.
    title: String,
    /// Radio only: heard without a break since the moment it began.
    whole: bool,
}

/// Decides when a track has been listened to.
#[derive(Default)]
pub struct Tracker {
    current: Option<Current>,
    /// Whether to count internet radio.
    pub radio: bool,
}

/// last.fm's rule: half the track or four minutes, whichever is sooner.
/// A radio track's length isn't known, so only four minutes is sure to be enough.
fn needed(p: &Play) -> f64 {
    if p.radio { 240.0 } else { (p.duration as f64 / 2.0).min(240.0) }
}

/// What to tell last.fm about a radio track, if it is one: stations announce themselves this way too.
fn on_air(song: &Song, started: u64) -> Option<Play> {
    let (artist, title) = song.credits()?;
    let station = artist.eq_ignore_ascii_case(&song.name) || artist.eq_ignore_ascii_case("SomaFM");
    (!station).then(|| Play { artist, title, album: song.album.clone(), started, radio: true, ..Play::default() })
}

impl Tracker {
    /// `now` is any steady clock in seconds; `unix` is the time of day.
    pub fn observe(&mut self, now: f64, unix: u64, status: &Status, song: Option<&Song>) -> Vec<Event> {
        let mut events = Vec::new();
        let mut position = 0.0;
        if let Some(c) = &mut self.current {
            // Switched off partway through a track: that one doesn't count either.
            c.play = c.play.take().filter(|p| self.radio || !p.radio);
            let passed = if c.playing { (now - c.seen).max(0.0) } else { 0.0 };
            c.listened += passed;
            position = c.elapsed + passed;
            if let Some(p) = c.play.as_ref().filter(|p| !c.counted && c.listened >= needed(p)) {
                events.push(Event::Listened(p.clone()));
                c.counted = true;
            }
        }
        let Some(song) = song.filter(|_| status.state != Playing::Stop) else {
            self.current = None;
            return events;
        };
        let length = status.duration.or(song.duration).unwrap_or(0.0);
        // Back at the start after finishing, or after it already counted: a new listen.
        let again = |c: &Current| status.elapsed < 3.0 && position - status.elapsed > 3.0 && (c.counted || position >= length - 3.0);
        let stream = song.is_stream();
        let here = |c: &Current| c.id == status.song_id && c.file == song.file;
        let same = self.current.as_ref().is_some_and(|c| {
            here(c) && if stream { c.title == song.title } else { !again(c) }
        });
        if !same {
            // The same station moved on to its next track, so the last one was heard to the end.
            let next = self.current.as_ref().filter(|c| stream && here(c) && c.playing && !c.title.is_empty());
            let whole = next.is_some();
            if let Some(p) = next.filter(|c| c.whole && !c.counted && c.listened > 30.0).and_then(|c| c.play.clone()) {
                events.push(Event::Listened(p));
            }
            let artist = song.artists.first().unwrap_or(&song.album_artist);
            let usable = length > 30.0 && !artist.is_empty() && !song.title.is_empty() && !stream;
            self.current = Some(Current {
                id: status.song_id,
                file: song.file.clone(),
                title: song.title.clone(),
                whole,
                play: if stream { on_air(song, unix).filter(|_| self.radio) } else { usable.then(|| Play {
                    artist: artist.clone(),
                    title: song.title.clone(),
                    album: song.album.clone(),
                    album_artist: song.album_artist.clone(),
                    track: song.track.clone(),
                    duration: length.round() as u32,
                    started: unix.saturating_sub(status.elapsed as u64),
                    radio: false,
                }) },
                listened: 0.0,
                announced: false,
                counted: false,
                playing: false,
                elapsed: 0.0,
                seen: now,
            });
        }
        if let Some(c) = &mut self.current {
            c.playing = status.state == Playing::Play;
            // After a pause the station may have moved on, so the end proves nothing.
            c.whole &= c.playing;
            c.elapsed = status.elapsed;
            c.seen = now;
            if c.playing && !c.announced {
                c.announced = true;
                events.extend(c.play.clone().map(Event::NowPlaying));
            }
        }
        events
    }

    /// Seconds until there may be something to report.
    pub fn next_in(&self) -> Option<f64> {
        let c = self.current.as_ref().filter(|c| c.playing && !c.counted)?;
        Some((needed(c.play.as_ref()?) - c.listened).max(0.05))
    }
}

/// Listens not yet accepted by last.fm, kept on disk.
pub struct Queue {
    path: PathBuf,
    plays: Vec<Play>,
}

impl Queue {
    pub fn open(path: PathBuf) -> Queue {
        let text = fs::read_to_string(&path).unwrap_or_default();
        Queue { path, plays: text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
    }

    fn save(&self) -> io::Result<()> {
        let mut text = String::new();
        for p in &self.plays {
            text += &serde_json::to_string(p).map_err(io::Error::other)?;
            text.push('\n');
        }
        config::write_atomic(&self.path, text.as_bytes(), true)
    }

    pub fn push(&mut self, p: Play) -> io::Result<()> {
        self.plays.push(p);
        self.save()
    }

    pub fn len(&self) -> usize {
        self.plays.len()
    }

    fn first(&self, n: usize) -> Vec<Play> {
        self.plays.iter().take(n).cloned().collect()
    }

    fn done(&mut self, n: usize) -> io::Result<()> {
        self.plays.drain(..n.min(self.plays.len()));
        self.save()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Ok,
    /// Another scrobbler is running, so we keep out of its way.
    Mpdscribble,
    Offline,
    Login,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub state: State,
    pub waiting: usize,
    #[serde(default)]
    pub last: String,
    #[serde(default)]
    pub problem: String,
}

impl Report {
    fn path() -> PathBuf {
        config::state_dir().join("scrobbler.json")
    }
    pub fn read() -> Option<Report> {
        serde_json::from_str(&fs::read_to_string(Self::path()).ok()?).ok()
    }
    fn write(&self) {
        if let Ok(t) = serde_json::to_string(self) {
            let _ = config::write_atomic(&Self::path(), t.as_bytes(), false);
        }
    }
}

struct Lock(#[allow(dead_code)] File);

fn lock_path() -> PathBuf {
    config::state_dir().join("scrobbler.lock")
}

impl Lock {
    fn take() -> io::Result<Option<Lock>> {
        fs::create_dir_all(config::state_dir())?;
        let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path())?;
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(None);
        }
        f.set_len(0)?;
        write!(f, "{}", std::process::id())?;
        Ok(Some(Lock(f)))
    }
}

/// The process id of the running scrobbler, if there is one.
pub fn running() -> Option<i32> {
    let mut f = File::open(lock_path()).ok()?;
    // A shared lock, so two of these checks at once don't mistake each other for it.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        return None;
    }
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    s.trim().parse().ok().filter(|p| *p > 1)
}

/// Whether it is still the old program after an update replaced the file.
pub fn outdated(pid: i32) -> bool {
    fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
}

pub fn stop() -> bool {
    running().is_some_and(|pid| unsafe { libc::kill(pid, libc::SIGTERM) } == 0)
}

/// Start it apart from this terminal, so closing the window doesn't end it.
pub fn start_detached() -> io::Result<()> {
    let mut c = Command::new(std::env::current_exe()?);
    c.arg("scrobbler").current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = c.spawn()?;
    // Collect it if it ends first, so it doesn't linger as a zombie.
    thread::spawn(move || child.wait());
    Ok(())
}

pub fn mpdscribble_running() -> bool {
    fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())
            && fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "mpdscribble")
    })
}

enum Message {
    Now(Play),
    Queued,
}

/// Run until stopped. Err holds a sentence for the user.
pub fn run() -> Result<(), String> {
    let creds = Credentials::load().ok_or("You haven't logged in to last.fm yet. Run: downbeat login")?;
    let _lock = match Lock::take() {
        Ok(Some(l)) => l,
        Ok(None) => return Err("The scrobbler is already running.".into()),
        Err(e) => return Err(format!("Couldn't use {}: {e}", config::state_dir().display())),
    };
    let queue = Arc::new(Mutex::new(Queue::open(config::state_dir().join("waiting.jsonl"))));
    let report = Arc::new(Mutex::new(Report { waiting: queue.lock().unwrap().len(), ..Report::default() }));
    report.lock().unwrap().write();
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(Message::Queued);
    {
        let (queue, report) = (queue.clone(), report.clone());
        thread::spawn(move || deliver(creds, rx, queue, report));
    }
    let addr = Config::load().0.addr();
    let mut tracker = Tracker::default();
    let clock = Instant::now();
    loop {
        if let Ok(mut c) = Client::connect(&addr) {
            let _ = follow(&mut c, &mut tracker, clock, &tx, &queue, &report);
        }
        thread::sleep(Duration::from_secs(5));
    }
}

fn follow(
    c: &mut Client,
    tracker: &mut Tracker,
    clock: Instant,
    tx: &Sender<Message>,
    queue: &Mutex<Queue>,
    report: &Mutex<Report>,
) -> mpd::Result<()> {
    let mut settings = None;
    loop {
        // The player can switch radio on and off while this runs.
        let changed = fs::metadata(config::file()).and_then(|m| m.modified()).ok();
        if settings != Some(changed) {
            settings = Some(changed);
            tracker.radio = Config::load().0.lastfm.radio;
        }
        let status = c.status()?;
        let song = c.current()?;
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let events = tracker.observe(clock.elapsed().as_secs_f64(), unix, &status, song.as_ref());
        let blocked = mpdscribble_running();
        {
            let mut r = report.lock().unwrap();
            if blocked != (r.state == State::Mpdscribble) {
                r.state = if blocked { State::Mpdscribble } else { State::Ok };
                r.write();
            }
        }
        // While mpdscribble is running it has reported these already.
        for e in events.into_iter().filter(|_| !blocked) {
            match e {
                Event::NowPlaying(p) => {
                    let _ = tx.send(Message::Now(p));
                }
                Event::Listened(p) => {
                    let mut q = queue.lock().unwrap();
                    if let Err(e) = q.push(p) {
                        report.lock().unwrap().problem = format!("couldn't save a scrobble: {e}");
                    }
                    let mut r = report.lock().unwrap();
                    r.waiting = q.len();
                    r.write();
                    let _ = tx.send(Message::Queued);
                }
            }
        }
        let wait = tracker.next_in().unwrap_or(30.0).min(30.0);
        c.idle(Duration::from_secs_f64(wait))?;
    }
}

fn deliver(mut creds: Credentials, rx: Receiver<Message>, queue: Arc<Mutex<Queue>>, report: Arc<Mutex<Report>>) {
    let mut api = Api::new(creds.clone());
    let mut wait = Duration::from_secs(3600);
    let mut backoff = Duration::from_secs(30);
    let mut try_at = Instant::now();
    let mut one_by_one = 0;
    let mut logged_out = false;
    loop {
        let mut now = None;
        match rx.recv_timeout(wait) {
            Ok(Message::Now(p)) => now = Some(p),
            Ok(Message::Queued) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Only the newest "now playing" matters.
        while let Ok(m) = rx.try_recv() {
            if let Message::Now(p) = m {
                now = Some(p);
            }
        }
        if logged_out {
            wait = Duration::from_secs(20);
            match Credentials::load() {
                Some(c) if c.session != creds.session || c.api_key != creds.api_key => {
                    creds = c;
                    api = Api::new(creds.clone());
                    logged_out = false;
                    try_at = Instant::now();
                }
                _ => continue,
            }
        }
        if let Some(p) = now {
            if let Err(e) = api.now_playing(&p) {
                logged_out = e.needs_login();
            }
        }
        let mut problem = None;
        while !logged_out && Instant::now() >= try_at {
            let batch = queue.lock().unwrap().first(if one_by_one > 0 { 1 } else { BATCH });
            if batch.is_empty() {
                break;
            }
            match api.scrobble(&batch) {
                Ok(()) => {
                    let mut q = queue.lock().unwrap();
                    let _ = q.done(batch.len());
                    one_by_one = usize::saturating_sub(one_by_one, 1);
                    backoff = Duration::from_secs(30);
                    let mut r = report.lock().unwrap();
                    r.waiting = q.len();
                    r.problem.clear();
                    if r.state != State::Mpdscribble {
                        r.state = State::Ok;
                    }
                    if let Some(p) = batch.last() {
                        r.last = format!("{} by {}", p.title, p.artist);
                    }
                    r.write();
                }
                Err(e) if e.needs_login() => logged_out = true,
                Err(e) if e.temporary() => {
                    problem = Some(e.to_string());
                    try_at = Instant::now() + backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(1800));
                }
                // One of these is no good. Find it by sending them singly, and set it aside.
                Err(_) if batch.len() > 1 => one_by_one = batch.len(),
                Err(e) => {
                    set_aside(&batch[0], &e.to_string());
                    let _ = queue.lock().unwrap().done(1);
                    one_by_one = usize::saturating_sub(one_by_one, 1);
                }
            }
        }
        let waiting = queue.lock().unwrap().len();
        let mut r = report.lock().unwrap();
        let before = r.clone();
        r.waiting = waiting;
        if r.state != State::Mpdscribble {
            if logged_out {
                r.state = State::Login;
            } else if problem.is_some() {
                r.state = State::Offline;
            }
        }
        if let Some(p) = problem {
            r.problem = p;
        }
        if *r != before {
            r.write();
        }
        wait = if logged_out {
            Duration::from_secs(20)
        } else if waiting > 0 {
            try_at.saturating_duration_since(Instant::now()).max(Duration::from_millis(200))
        } else {
            Duration::from_secs(3600)
        };
    }
}

fn set_aside(p: &Play, why: &str) {
    let line = serde_json::json!({ "why": why, "play": p });
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(config::state_dir().join("rejected.jsonl")) {
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: u32, len: f64) -> Song {
        Song { file: format!("{id}.flac"), title: format!("T{id}"), artists: vec!["A".into(), "B".into()], duration: Some(len), id: Some(id), ..Song::default() }
    }

    /// Feed (clock, state, song, position) and count what gets scrobbled.
    fn listens(steps: &[(f64, Playing, u32, f64)], len: f64) -> Vec<Play> {
        let mut t = Tracker::default();
        let mut out = Vec::new();
        for &(now, state, id, elapsed) in steps {
            let st = Status { state, song_id: Some(id), elapsed, duration: Some(len), ..Status::default() };
            for e in t.observe(now, 1_000_000 + now as u64, &st, Some(&song(id, len))) {
                if let Event::Listened(p) = e {
                    out.push(p);
                }
            }
        }
        out
    }
    use Playing::{Pause, Play as On};

    #[test]
    fn half_a_track_counts_once() {
        assert_eq!(listens(&[(0.0, On, 1, 0.0), (99.0, On, 1, 99.0)], 200.0).len(), 0);
        let l = listens(&[(0.0, On, 1, 0.0), (100.0, On, 1, 100.0), (150.0, On, 1, 150.0), (200.0, On, 2, 0.0)], 200.0);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].started, l[0].artist.as_str()), (1_000_000, "A"));
    }

    #[test]
    fn four_minutes_is_enough_for_long_tracks_and_short_ones_never_count() {
        assert_eq!(listens(&[(0.0, On, 1, 0.0), (241.0, On, 1, 241.0)], 3000.0).len(), 1);
        assert_eq!(listens(&[(0.0, On, 1, 0.0), (29.0, On, 2, 0.0)], 30.0).len(), 0);
    }

    #[test]
    fn skipping_ahead_and_pausing_are_not_listening() {
        assert_eq!(listens(&[(0.0, On, 1, 0.0), (5.0, On, 1, 190.0), (15.0, On, 2, 0.0)], 200.0).len(), 0);
        assert_eq!(listens(&[(0.0, On, 1, 0.0), (10.0, Pause, 1, 10.0), (500.0, On, 1, 10.0), (510.0, On, 1, 20.0)], 200.0).len(), 0);
    }

    #[test]
    fn a_repeated_track_counts_each_time() {
        let l = listens(&[(0.0, On, 1, 0.0), (200.0, On, 1, 0.1), (400.0, On, 1, 0.1), (410.0, On, 1, 10.0)], 200.0);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].started, 1_000_200);
    }

    #[test]
    fn untagged_tracks_and_radio_are_skipped() {
        let mut t = Tracker::default();
        let st = Status { state: On, duration: Some(200.0), ..Status::default() };
        for s in [
            Song { file: "x.mp3".into(), title: "T".into(), ..Song::default() },
            Song { file: "http://radio/x".into(), title: "T".into(), artists: vec!["A".into()], ..Song::default() },
        ] {
            assert!(t.observe(0.0, 0, &st, Some(&s)).is_empty());
            assert!(t.observe(150.0, 150, &st, Some(&s)).is_empty());
        }
    }

    /// Feed (clock, state, title) from one station.
    fn radio(on: bool, steps: &[(f64, Playing, &str)]) -> (Vec<String>, Vec<String>) {
        let mut t = Tracker { radio: on, ..Tracker::default() };
        let (mut now, mut heard) = (vec![], vec![]);
        for &(at, state, title) in steps {
            let st = Status { state, song_id: Some(1), elapsed: at, ..Status::default() };
            let s = Song { file: "http://r/x".into(), title: title.into(), name: "Radio X".into(), id: Some(1), ..Song::default() };
            for e in t.observe(at, 1000 + at as u64, &st, Some(&s)) {
                match e {
                    Event::NowPlaying(p) => now.push(p.title),
                    Event::Listened(p) => {
                        assert!(p.radio && p.duration == 0 && p.artist == "A");
                        heard.push(format!("{}@{}", p.title, p.started));
                    }
                }
            }
        }
        (now, heard)
    }

    #[test]
    fn radio_tracks_count_when_heard_from_start_to_end() {
        let (now, heard) = radio(true, &[(0.0, On, ""), (1.0, On, "A - joined late"), (60.0, On, "A - whole"), (240.0, On, "A - left early"), (300.0, Playing::Stop, "")]);
        assert_eq!(now, ["joined late", "whole", "left early"]);
        assert_eq!(heard, ["whole@1060"]);
    }

    #[test]
    fn four_minutes_of_a_radio_track_counts_once_however_you_joined() {
        let (_, heard) = radio(true, &[(0.0, On, "A - long"), (241.0, On, "A - long"), (400.0, On, "A - next")]);
        assert_eq!(heard, ["long@1000"]);
    }

    #[test]
    fn radio_jingles_pauses_and_the_setting_are_respected() {
        let song = [(0.0, On, "A - x"), (10.0, On, "A - short"), (30.0, On, "Radio X - Your station"), (90.0, On, "somafm - Thanks"), (150.0, On, "No artist"), (200.0, On, "A - paused"), (240.0, Pause, "A - paused"), (300.0, On, "A - paused"), (310.0, On, "A - y")];
        assert_eq!(radio(true, &song).1, Vec::<String>::new());
        let (now, heard) = radio(false, &[(0.0, On, "A - x"), (10.0, On, "A - y"), (200.0, On, "A - z")]);
        assert!(now.is_empty() && heard.is_empty());
    }

    #[test]
    fn switching_radio_off_applies_to_the_track_playing() {
        let mut t = Tracker { radio: true, ..Tracker::default() };
        let hear = |t: &mut Tracker, at: f64, title: &str| {
            let st = Status { state: On, song_id: Some(1), ..Status::default() };
            t.observe(at, 0, &st, Some(&Song { file: "http://r/x".into(), title: title.into(), ..Song::default() })).len()
        };
        hear(&mut t, 0.0, "A - x");
        assert_eq!(hear(&mut t, 10.0, "A - y"), 1);
        t.radio = false;
        assert_eq!(hear(&mut t, 100.0, "A - z"), 0);
    }

    #[test]
    fn announces_each_track_once_when_it_starts() {
        let mut t = Tracker::default();
        let mut st = Status { state: Pause, song_id: Some(1), duration: Some(200.0), ..Status::default() };
        let s = song(1, 200.0);
        assert!(t.observe(0.0, 0, &st, Some(&s)).is_empty());
        st.state = On;
        assert!(matches!(t.observe(1.0, 1, &st, Some(&s))[..], [Event::NowPlaying(_)]));
        assert!(t.observe(2.0, 2, &st, Some(&s)).is_empty());
        assert!((t.next_in().unwrap() - 99.0).abs() < 0.01);
    }

    #[test]
    fn the_queue_survives_a_restart_and_a_damaged_line() {
        let p = std::env::temp_dir().join(format!("downbeat-queue-{}", std::process::id()));
        let _ = fs::remove_file(&p);
        let mut q = Queue::open(p.clone());
        for i in 0..60 {
            q.push(Play { title: format!("t{i}"), ..Play::default() }).unwrap();
        }
        assert_eq!(q.first(BATCH).len(), 50);
        q.done(50).unwrap();
        let mut text = fs::read_to_string(&p).unwrap();
        text.push_str("{half a li");
        fs::write(&p, text).unwrap();
        let q = Queue::open(p.clone());
        assert_eq!((q.len(), q.plays[0].title.as_str()), (10, "t50"));
        fs::remove_file(p).unwrap();
    }
}
