//! What the player knows, and what each action does.

use crate::config::{self, Config};
use crate::gain::{self, Scan, Scope};
use crate::keys::{self, Action, KeyMap};
use crate::lastfm::{Api, Credentials};
use crate::list::List;
use crate::mb;
use crate::mpd::{self, quote, Addr, Client, Playing, Song, Status};
use crate::radio::{self, Station};
use crate::random::{self, KINDS};
use crate::scrobbler::{self, Report, State};
use crate::tagger::{Answer, Do, Tagger};
use crate::tags;
use crate::theme::{self, Theme};
use crate::viz::{audio::Format, scenes::SCENES, Visualiser};
use crate::art::{self, Art};
use crate::cover::Cover;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

pub enum Msg {
    Input(Event),
    /// These parts of mpd changed. Empty means "just connected: everything".
    Changed(Vec<String>),
    /// The theme made from this track's cover, if it has one.
    Art(String, Option<Art>),
    /// The real address behind a station, or why there isn't one.
    Tuned { station: Station, stream: Result<String, String> },
    Loved { file: String, on: bool, asked: bool },
    Gain(gain::Progress),
    Tagger(u64, Answer),
    /// Files whose tags were put back, and what went wrong.
    Undone(Vec<PathBuf>, Vec<String>),
    Problem(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screen {
    Queue,
    Library,
    Search,
    Playlists,
    Visualiser,
    Radio,
}

pub const SCREENS: [(Screen, &str, u8); 6] = [
    (Screen::Queue, "Queue", keys::QUEUE),
    (Screen::Library, "Library", keys::LIBRARY),
    (Screen::Search, "Search", keys::SEARCH),
    (Screen::Playlists, "Playlists", keys::PLAYLISTS),
    (Screen::Visualiser, "Visualiser", keys::VISUALISER),
    (Screen::Radio, "Radio", keys::RADIO),
];

impl Screen {
    pub fn bit(self) -> u8 {
        SCREENS[self as usize].2
    }
}

#[derive(Default)]
pub struct Library {
    pub artists: Vec<String>,
    pub albums: Vec<String>,
    pub tracks: Vec<Song>,
    pub lists: [List; 3],
    pub column: usize,
    /// Which artist and album the other columns are showing.
    shown: (Option<String>, Option<String>),
    last_artist: Option<String>,
    /// Newly tagged, to be shown once mpd has caught up.
    want: Option<(String, String)>,
    loaded: bool,
}

#[derive(Default)]
pub struct Playlists {
    pub names: Vec<String>,
    pub tracks: Vec<Song>,
    pub lists: [List; 2],
    pub column: usize,
    shown: Option<String>,
    loaded: bool,
}

#[derive(Default)]
pub struct Radio {
    pub stations: Vec<Station>,
    pub list: List,
    names: radio::Names,
    time: Option<SystemTime>,
    /// The station being tuned in to, until it answers.
    tuning: Option<String>,
}

#[derive(Default)]
pub struct Search {
    pub text: String,
    pub typing: bool,
    pub results: Vec<Song>,
    pub list: List,
    done: String,
}

#[derive(Default)]
pub struct Filter {
    pub text: String,
    pub typing: bool,
}

pub enum Ask {
    SaveQueue,
}

pub enum Sure {
    Clear,
    DeletePlaylist(String),
    Overwrite(String),
    /// Everything, or only what has no levels yet.
    Measure(Scope),
    StopMeasuring,
    UndoTags(PathBuf),
    Quit,
}

pub enum Overlay {
    Menu { text: String, list: List },
    Themes { entries: Vec<theme::Entry>, list: List, before: (String, Theme) },
    Prompt { title: &'static str, text: String, ask: Ask },
    Confirm { question: String, sure: Sure },
    /// `fresh` until a digit is typed: the first one replaces the suggestion.
    Random { list: List, count: String, fresh: bool },
    Tagger(Box<Tagger>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Tab(Screen),
    Hint(Action),
    /// Column and visible row.
    Row(usize, usize),
    Seek,
    Sound,
    Input,
    OverlayRow(usize),
    Overlay,
}

pub struct Flash {
    pub text: String,
    pub warning: bool,
    until: Instant,
}

pub struct App {
    pub addr: Addr,
    pub client: Option<Client>,
    pub down: Option<String>,
    retry: Instant,
    ping: Instant,
    pub status: Status,
    status_at: Instant,
    pub queue: Vec<Song>,
    queue_version: u32,
    pub song: Option<Song>,
    song_since: Instant,
    pub screen: Screen,
    pub queue_list: List,
    pub filter: Filter,
    pub library: Library,
    pub playlists: Playlists,
    pub search: Search,
    pub radio: Radio,
    due: Option<Instant>,
    pub overlay: Option<Overlay>,
    pub flash: Option<Flash>,
    pub keys: KeyMap,
    pub theme: Theme,
    pub theme_id: String,
    theme_time: Option<SystemTime>,
    theme_check: Instant,
    art_for: Option<String>,
    art_theme: Option<Theme>,
    pub cover: Cover,
    pub show_cover: bool,
    pub viz: Visualiser,
    pub strip: bool,
    active: Instant,
    pub creds: Option<Credentials>,
    lastfm_on: bool,
    scrobble_radio: bool,
    pub report: Option<Report>,
    report_check: Instant,
    started_scrobbler: Option<Instant>,
    warned_mpdscribble: bool,
    pub loved: Option<bool>,
    /// mpd's ReplayGain mode: off, auto, album or track. Empty until known.
    pub replay_gain: String,
    scan: Option<Scan>,
    pub gain: Option<gain::Progress>,
    /// The files mpd has open, for the scanner to steer clear of.
    open_files: Arc<Mutex<Vec<String>>>,
    asked_update: bool,
    /// Where the music is, while tagging.
    root: PathBuf,
    taggers: u64,
    /// The kind of random thing added last, and how many of each.
    random: (usize, [usize; 3]),
    pub hits: Vec<(Rect, Hit)>,
    clicked: Option<(Hit, Instant)>,
    pub tx: Sender<Msg>,
    pub quit: bool,
}

/// Lower-case words to look for.
fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split_whitespace().map(str::to_string).collect()
}

fn has_all(hay: &str, words: &[String]) -> bool {
    let hay = hay.to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// Tells one playing track from another, on the radio too.
fn song_key(s: &Song) -> String {
    format!("{}\n{}", s.file, s.title)
}

fn number(s: &str) -> u32 {
    s.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
}

/// Editing shared by every text box. Returns true if the text changed.
pub fn edit(text: &mut String, k: &KeyEvent) -> bool {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    match k.code {
        KeyCode::Char('u') if ctrl => text.clear(),
        KeyCode::Char('w') if ctrl => {
            let keep = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
            text.truncate(keep);
        }
        KeyCode::Backspace => return text.pop().is_some(),
        KeyCode::Char(c) if !ctrl && !k.modifiers.contains(KeyModifiers::ALT) => text.push(c),
        _ => return false,
    }
    true
}

impl App {
    pub fn new(cfg: &Config, problem: Option<String>, tx: Sender<Msg>) -> App {
        let addr = cfg.addr();
        let (keys, mut warnings) = KeyMap::build(&cfg.keys);
        warnings.extend(problem);
        let found = config::find_fifo();
        let path = cfg.visualiser.fifo.clone().or(found.as_ref().map(|f| f.0.clone()));
        let format = cfg.visualiser.format.clone().or(found.and_then(|f| f.1)).unwrap_or("44100:16:2".into());
        let format = Format::parse(&format).unwrap_or_else(|| {
            warnings.push(format!("The visualiser can't read the audio format {format}"));
            Format::parse("44100:16:2").expect("the usual format is valid")
        });
        let source = path.filter(|_| addr.is_local()).map(|p| (p, format));
        if !SCENES.iter().any(|s| s.0 == cfg.visualiser.scene) {
            warnings.push(format!("There's no visualiser scene called {}", cfg.visualiser.scene));
        }
        let now = Instant::now();
        let mut app = App {
            addr,
            client: None,
            down: None,
            retry: now,
            ping: now,
            status: Status::default(),
            status_at: now,
            queue: vec![],
            queue_version: 0,
            song: None,
            song_since: now,
            screen: Screen::Queue,
            queue_list: List::default(),
            filter: Filter::default(),
            library: Library::default(),
            playlists: Playlists::default(),
            search: Search::default(),
            radio: Radio { names: radio::Names::load(), ..Radio::default() },
            due: None,
            overlay: None,
            flash: None,
            keys,
            theme: Theme::default(),
            theme_id: String::new(),
            theme_time: None,
            theme_check: now,
            art_for: None,
            art_theme: None,
            cover: Cover::default(),
            show_cover: cfg.cover,
            viz: Visualiser::new(source, cfg.visualiser.delay_ms, &cfg.visualiser.scene),
            strip: cfg.visualiser.strip,
            active: now,
            creds: Credentials::load(),
            lastfm_on: cfg.lastfm.enabled,
            scrobble_radio: cfg.lastfm.radio,
            report: None,
            report_check: now,
            started_scrobbler: None,
            warned_mpdscribble: false,
            loved: None,
            replay_gain: String::new(),
            scan: None,
            gain: None,
            open_files: Arc::default(),
            asked_update: false,
            root: PathBuf::new(),
            taggers: 0,
            random: (random::SONGS, [10, 1, 1]),
            hits: vec![],
            clicked: None,
            tx,
            quit: false,
        };
        app.use_theme(&cfg.theme);
        if radio::modified().is_some() {
            app.load_stations();
        }
        if let Some(w) = warnings.first() {
            app.warn(w.clone());
        }
        app
    }

    // ---- telling the user things

    pub fn say(&mut self, text: impl Into<String>) {
        self.flash = Some(Flash { text: text.into(), warning: false, until: Instant::now() + Duration::from_secs(3) });
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        let time = Duration::from_secs(5 + text.len() as u64 / 25);
        self.flash = Some(Flash { text, warning: true, until: Instant::now() + time });
    }

    // ---- mpd

    /// Run something against mpd. Failures are shown, and give None.
    fn mpd<T>(&mut self, f: impl FnOnce(&mut Client) -> mpd::Result<T>) -> Option<T> {
        let c = self.client.as_mut()?;
        match f(c) {
            Ok(v) => {
                self.ping = Instant::now();
                Some(v)
            }
            Err(mpd::Error::Refused(m)) => {
                self.warn(format!("mpd: {m}"));
                None
            }
            Err(mpd::Error::Io(_)) => {
                self.client = None;
                self.retry = Instant::now();
                None
            }
        }
    }

    fn command(&mut self, cmd: &str) -> bool {
        let ok = self.mpd(|c| c.run(cmd)).is_some();
        self.refresh_status();
        ok
    }

    fn batch(&mut self, cmds: &[String]) -> bool {
        let ok = self.mpd(|c| c.batch(cmds)).is_some();
        self.refresh_status();
        ok
    }

    fn connect(&mut self) {
        match Client::connect(&self.addr) {
            Ok(c) => {
                self.client = Some(c);
                self.down = None;
                self.ping = Instant::now();
                self.queue_version = 0;
                self.library.loaded = false;
                self.playlists.loaded = false;
                self.refresh_status();
                self.refresh_replay_gain();
                self.load_screen();
            }
            Err(e) => {
                self.down = Some(e.to_string());
                self.status = Status::default();
                self.song = None;
                self.retry = Instant::now() + Duration::from_secs(1);
            }
        }
    }

    pub fn elapsed(&self) -> f64 {
        let e = self.status.elapsed + if self.status.state == Playing::Play { self.status_at.elapsed().as_secs_f64() } else { 0.0 };
        self.status.duration.map_or(e, |d| e.min(d))
    }

    fn refresh_status(&mut self) {
        let Some(new) = self.mpd(|c| c.status()) else { return };
        let old = std::mem::replace(&mut self.status, new);
        self.status_at = Instant::now();
        if self.status.queue_version != self.queue_version || self.status.queue_len != self.queue.len() {
            self.sync_queue();
        }
        if let Some(e) = self.status.error.clone().filter(|e| old.error.as_ref() != Some(e)) {
            self.warn(format!("mpd: {e}"));
        }
        // Changing tags makes mpd look at the files again; that needs no announcement.
        if old.updating && !self.status.updating && std::mem::take(&mut self.asked_update) {
            self.say("Library updated");
        }
        if self.status.song_id != old.song_id || self.song.is_none() || self.status.queue_version != old.queue_version {
            let mut song = self.mpd(|c| c.current()).flatten();
            if let Some(s) = &mut song {
                self.name_station(s);
            }
            // On the radio the address stays the same from one track to the next.
            let changed = song.as_ref().map(song_key) != self.song.as_ref().map(song_key);
            self.song = song;
            if changed {
                self.song_since = Instant::now();
                self.loved = None;
                self.fetch_loved();
                self.fetch_art();
            }
        }
        self.note_open_files();
    }

    fn start_tagger(&mut self) {
        if self.library.column == 0 {
            return self.say("Choose an album first: press Enter to see this artist's albums");
        }
        if self.scan.is_some() {
            return self.say("ReplayGain is being measured. Tag once that's finished, so they don't touch the same file");
        }
        self.load_beside();
        let (Some(artist), Some(album)) = (self.artist().cloned(), self.album().cloned()) else { return };
        // Loose tracks aren't one record, so take just the one chosen.
        let songs: Vec<&Song> = if album.is_empty() { self.track().into_iter().collect() } else { self.library.tracks.iter().collect() };
        if songs.is_empty() {
            return self.say("These tracks have no album. Choose one of them, and I'll tag that");
        }
        let artist = if album.is_empty() { format!("{} {}", songs[0].artist(), songs[0].title_or_file()).trim().to_string() } else { artist };
        let files: Vec<String> = songs.iter().map(|s| s.file.clone()).collect();
        let Some(root) = self.find_root() else {
            return self.warn("I can only tag files when mpd and the music are on this computer");
        };
        self.taggers += 1;
        let token = self.taggers;
        self.overlay = Some(Overlay::Tagger(Box::new(Tagger::new(token, artist, album))));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let (mut songs, mut problems) = (vec![], vec![]);
            for f in files {
                match tags::read(&root.join(&f)) {
                    Ok(s) => songs.push(s),
                    Err(e) => problems.push(format!("{} {e}", f.rsplit('/').next().unwrap_or(&f))),
                }
            }
            let _ = tx.send(Msg::Tagger(token, Answer::Read(songs, problems)));
        });
    }

    fn find_root(&mut self) -> Option<PathBuf> {
        let addr = self.addr.clone();
        let root = self.mpd(|c| Ok(art::music_root(c, &addr))).flatten()?;
        self.root = root.clone();
        Some(root)
    }

    /// Let the tagging screen deal with something, then do what it asks.
    fn tagger(&mut self, f: impl FnOnce(&mut Tagger) -> Do) {
        let Some(Overlay::Tagger(g)) = &mut self.overlay else { return };
        let (todo, token, tx) = (f(g), g.token, self.tx.clone());
        match todo {
            Do::Nothing => {}
            Do::Close => self.overlay = None,
            Do::Search(q) => {
                thread::spawn(move || tx.send(Msg::Tagger(token, Answer::Found(mb::search(&q)))));
            }
            Do::Fetch(id) => {
                thread::spawn(move || tx.send(Msg::Tagger(token, Answer::Got(Box::new(mb::fetch(&id))))));
            }
            Do::Save(plan) => {
                self.library.want = Some(g.result());
                thread::spawn(move || {
                    let (mut done, mut failed) = (vec![], vec![]);
                    match tags::Journal::start() {
                        Err(e) => failed.push(format!("there's nowhere to keep the old tags ({e})")),
                        Ok(mut journal) => {
                            for (i, (song, changes)) in plan.iter().enumerate() {
                                let _ = tx.send(Msg::Tagger(token, Answer::Saving(i + 1)));
                                match journal.save(song, changes) {
                                    Ok(()) => done.push(song.path.clone()),
                                    Err(e) => failed.push(format!("{} {e}", song.file_name())),
                                }
                            }
                        }
                    }
                    let _ = tx.send(Msg::Tagger(token, Answer::Saved { done, failed }));
                });
            }
        }
    }

    /// Have mpd read these files again.
    fn reread(&mut self, files: &[PathBuf]) {
        let inside = |f: &PathBuf| Some(f.strip_prefix(&self.root).ok()?.parent()?.to_str()?.to_string());
        let mut folders: Vec<String> = files.iter().filter_map(inside).collect();
        folders.sort();
        folders.dedup();
        // mpd only queues so many of these.
        let cmds: Vec<String> = if folders.len() > 16 || folders.iter().any(String::is_empty) {
            vec!["update".into()]
        } else {
            folders.iter().map(|f| format!("update {}", quote(f))).collect()
        };
        for c in cmds {
            self.mpd(|m| m.run(&c));
        }
    }

    fn tagged(&mut self, what: &str, done: &[PathBuf], failed: &[String]) {
        self.reread(done);
        let n = done.len();
        let text = format!("{what} {n} {}", if n == 1 { "file" } else { "files" });
        match failed.first() {
            None => self.say(text),
            Some(f) => self.warn(format!("{text}. {} not changed: {f}", failed.len())),
        }
    }

    fn note_open_files(&self) {
        let mut open = Vec::new();
        if self.status.state != Playing::Stop {
            // mpd opens the next track early, so that there's no gap.
            let next = self.status.next_pos.and_then(|i| self.queue.get(i));
            open.extend(self.song.iter().chain(next).map(|s| s.file.clone()));
        }
        *self.open_files.lock().unwrap() = open;
    }

    /// Ask first: this writes to the files.
    fn ask_measure(&mut self, scope: Scope) {
        if self.scan.is_some() {
            self.overlay = Some(Overlay::Confirm {
                question: "Stop measuring? The album in progress will finish.".into(),
                sure: Sure::StopMeasuring,
            });
            return;
        }
        if !self.addr.is_local() {
            return self.warn("I can only measure ReplayGain when mpd and the music are on this computer");
        }
        if !gain::installed() {
            return self.warn("Measuring needs a program called rsgain. It's in the AUR: paru -S rsgain");
        }
        let short = |s: &str, what| crate::ui::cut(&or_unknown(s, what), 32);
        let what = match &scope {
            Scope::Track { title, .. } => format!("{} (this track only)", short(title, "title")),
            Scope::Album { album, .. } => short(album, "album"),
            Scope::Artist(a) => format!("everything by {}", short(a, "artist")),
            Scope::Library => "your whole library".into(),
        };
        let question = format!("Measure {what} and save the levels in the files' tags?");
        self.overlay = Some(Overlay::Confirm { question, sure: Sure::Measure(scope) });
    }

    fn measure(&mut self, scope: Scope, redo: bool) {
        self.gain = Some(gain::Progress::default());
        self.scan = Some(Scan::start(self.addr.clone(), scope, redo, self.open_files.clone(), self.tx.clone()));
        self.say("Measuring. You can carry on listening");
    }

    fn quit(&mut self) {
        if self.scan.is_some() {
            self.overlay = Some(Overlay::Confirm {
                question: "Quit? Measuring will stop after the album in progress.".into(),
                sure: Sure::Quit,
            });
        } else {
            self.quit = true;
        }
    }

    fn refresh_replay_gain(&mut self) {
        if let Some(p) = self.mpd(|c| c.run("replay_gain_status")) {
            self.replay_gain = p.into_iter().find(|(k, _)| k == "replay_gain_mode").map(|(_, v)| v).unwrap_or_default();
        }
    }

    fn sync_queue(&mut self) {
        let first = self.queue.is_empty();
        let keep = self.queue_list.selected().and_then(|i| self.queue[i].id);
        let from = self.queue_version;
        let Some(changes) = self.mpd(|c| c.songs(&format!("plchanges {from}"))) else { return };
        if from == 0 {
            self.queue.clear();
        }
        self.queue.truncate(self.status.queue_len);
        for s in changes {
            match s.pos {
                Some(p) if p < self.queue.len() => self.queue[p] = s,
                Some(p) if p == self.queue.len() => self.queue.push(s),
                _ => {}
            }
        }
        if self.queue.len() != self.status.queue_len {
            // Something slipped between the two replies. Fetch the lot.
            if let Some(all) = self.mpd(|c| c.songs("playlistinfo")) {
                self.queue = all;
            }
        }
        let mut queue = std::mem::take(&mut self.queue);
        queue.iter_mut().for_each(|s| self.name_station(s));
        self.queue = queue;
        self.queue_version = self.status.queue_version;
        self.queue_list.set_len(self.queue.len());
        if first {
            self.queue_list.select(self.status.song_pos.unwrap_or(0));
        } else if let Some(i) = keep.and_then(|id| self.queue.iter().position(|s| s.id == Some(id))) {
            self.queue_list.select(i);
        }
        if self.screen == Screen::Queue {
            self.refilter();
        }
    }

    // ---- themes

    pub fn use_theme(&mut self, id: &str) {
        self.theme_id = id.to_string();
        self.theme_time = theme::modified(id);
        match theme::load(id) {
            Ok(t) => self.theme = t,
            // Keep the colours we have: a half-finished edit shouldn't upend the screen.
            Err(e) => self.warn(e),
        }
        if id == theme::ALBUM_ART {
            if let Some(t) = &self.art_theme {
                self.theme = t.clone();
            }
            self.fetch_art();
        }
    }

    fn fetch_art(&mut self) {
        let Some(song) = &self.song else { return };
        let wanted = self.show_cover || self.theme_id == theme::ALBUM_ART;
        if !wanted || self.art_for.as_ref() == Some(&song.file) {
            return;
        }
        let file = song.file.clone();
        self.art_for = Some(file.clone());
        if song.is_stream() {
            // Asking for a cover would only open the stream a second time.
            let _ = self.tx.send(Msg::Art(file, None));
            return;
        }
        let (addr, tx) = (self.addr.clone(), self.tx.clone());
        thread::spawn(move || {
            let found = art::fetch(&addr, &file).and_then(|d| art::read(&d));
            let _ = tx.send(Msg::Art(file, found));
        });
    }

    // ---- last.fm

    fn fetch_loved(&mut self) {
        let (Some(creds), Some(s)) = (self.creds.clone(), &self.song) else { return };
        let file = song_key(s);
        let Some((artist, title)) = s.credits().filter(|_| self.lastfm_on) else { return };
        let tx = self.tx.clone();
        thread::spawn(move || {
            if let Ok(on) = Api::new(creds).is_loved(&artist, &title) {
                let _ = tx.send(Msg::Loved { file, on, asked: false });
            }
        });
    }

    fn love(&mut self) {
        let Some(creds) = self.creds.clone() else {
            return self.warn("To love tracks, log in to last.fm first. In a terminal, run: downbeat login");
        };
        let Some(s) = &self.song else { return self.say("Nothing is playing") };
        let file = song_key(s);
        let Some((artist, title)) = s.credits() else {
            return self.warn("This track has no artist or title, so last.fm can't tell what it is");
        };
        let on = self.loved != Some(true);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(match Api::new(creds).love(&artist, &title, on) {
                Ok(()) => Msg::Loved { file, on, asked: true },
                Err(e) => Msg::Problem(e.to_string()),
            });
        });
    }

    /// Short text for the corner, and whether it needs attention.
    pub fn lastfm_label(&self) -> (String, bool) {
        if !self.lastfm_on || self.creds.is_none() {
            return ("last.fm off".into(), false);
        }
        match &self.report {
            Some(r) if r.state == State::Mpdscribble => ("last.fm paused: mpdscribble is running".into(), true),
            Some(r) if r.state == State::Login => ("last.fm: log in again".into(), true),
            Some(r) if r.waiting > 0 => (format!("last.fm: {} waiting", r.waiting), r.state == State::Offline),
            _ => ("last.fm".into(), false),
        }
    }

    fn check_scrobbler(&mut self) {
        if !self.lastfm_on || self.creds.is_none() {
            return;
        }
        let running = scrobbler::running();
        if running.is_some_and(scrobbler::outdated) {
            // You've updated downbeat: have the new version take over.
            scrobbler::stop();
            self.started_scrobbler = None;
            return;
        }
        if running.is_none() {
            let due = self.started_scrobbler.is_none_or(|t| t.elapsed() > Duration::from_secs(20));
            if due {
                self.started_scrobbler = Some(Instant::now());
                if let Err(e) = scrobbler::start_detached() {
                    self.warn(format!("Couldn't start the scrobbler: {e}"));
                }
            }
            return;
        }
        self.report = Report::read();
        let blocked = self.report.as_ref().is_some_and(|r| r.state == State::Mpdscribble);
        if blocked && !self.warned_mpdscribble {
            self.warn("mpdscribble is running, so I'm not scrobbling: every play would count twice. Stop it and I'll take over");
        }
        self.warned_mpdscribble = blocked;
    }

    // ---- lists

    /// The list the arrow keys move in.
    pub fn list(&mut self) -> Option<&mut List> {
        Some(match self.screen {
            Screen::Queue => &mut self.queue_list,
            Screen::Library => &mut self.library.lists[self.library.column],
            Screen::Search => &mut self.search.list,
            Screen::Playlists => &mut self.playlists.lists[self.playlists.column],
            Screen::Radio => &mut self.radio.list,
            Screen::Visualiser => return None,
        })
    }

    fn refilter(&mut self) {
        let w = words(&self.filter.text);
        let pick = |n: usize, f: &dyn Fn(usize) -> bool| (!w.is_empty()).then(|| (0..n).filter(|i| f(*i)).collect());
        let keep = match (self.screen, self.library.column, self.playlists.column) {
            (Screen::Queue, ..) => pick(self.queue.len(), &|i| self.queue[i].matches(&w)),
            (Screen::Library, 0, _) => pick(self.library.artists.len(), &|i| has_all(&self.library.artists[i], &w)),
            (Screen::Library, 1, _) => pick(self.library.albums.len(), &|i| has_all(&self.library.albums[i], &w)),
            (Screen::Library, ..) => pick(self.library.tracks.len(), &|i| self.library.tracks[i].matches(&w)),
            (Screen::Radio, ..) => pick(self.radio.stations.len(), &|i| {
                let s = &self.radio.stations[i];
                has_all(&format!("{} {}", s.name, s.group), &w)
            }),
            (Screen::Playlists, _, 0) => pick(self.playlists.names.len(), &|i| has_all(&self.playlists.names[i], &w)),
            (Screen::Playlists, ..) => pick(self.playlists.tracks.len(), &|i| self.playlists.tracks[i].matches(&w)),
            _ => return,
        };
        if let Some(l) = self.list() {
            l.filter(keep);
        }
        self.moved();
    }

    fn end_filter(&mut self) {
        if self.filter.typing || !self.filter.text.is_empty() {
            self.filter = Filter::default();
            self.refilter();
        }
    }

    /// The selection moved: the columns beside it need loading, but not on every step of a held key.
    fn moved(&mut self) {
        if matches!(self.screen, Screen::Library | Screen::Playlists) {
            self.due = Some(Instant::now() + Duration::from_millis(50));
        }
    }

    fn load_screen(&mut self) {
        match self.screen {
            Screen::Library if !self.library.loaded => self.load_artists(),
            Screen::Playlists if !self.playlists.loaded => self.load_playlists(),
            Screen::Radio if radio::modified() != self.radio.time || self.radio.time.is_none() => self.load_stations(),
            _ => {}
        }
    }

    fn load_stations(&mut self) {
        let keep = self.radio.list.selected().map(|i| self.radio.stations[i].clone());
        let (stations, problem) = radio::load();
        self.radio.time = radio::modified();
        let r = &mut self.radio;
        r.list.set_len(stations.len());
        if let Some(i) = keep.and_then(|k| stations.iter().position(|s| s.url == k.url && s.name == k.name)) {
            r.list.select(i);
        }
        r.stations = stations;
        if self.screen == Screen::Radio {
            self.refilter();
        }
        if let Some(p) = problem {
            self.warn(p);
        }
    }

    /// The name a stream has in the station list, which beats what it calls itself.
    fn station_name(&self, stream: &str) -> Option<&String> {
        self.radio.names.get(stream).or_else(|| self.radio.stations.iter().find(|s| s.url == stream).map(|s| &s.name))
    }

    fn name_station(&self, s: &mut Song) {
        if s.is_stream() {
            if let Some(n) = self.station_name(&s.file) {
                s.name = n.clone();
            }
        }
    }

    fn tune(&mut self) {
        let Some(station) = self.radio.list.selected().map(|i| self.radio.stations[i].clone()) else { return };
        if self.client.is_none() {
            return;
        }
        self.say(format!("Tuning in to {}…", station.name));
        self.radio.tuning = Some(station.url.clone());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let stream = radio::resolve(&station.url);
            let _ = tx.send(Msg::Tuned { station, stream });
        });
    }

    fn tuned(&mut self, station: Station, stream: Result<String, String>) {
        // Another station may have been chosen while this one was being looked up.
        if self.radio.tuning.as_ref() != Some(&station.url) {
            return;
        }
        self.radio.tuning = None;
        let stream = match stream {
            Ok(s) => s,
            Err(e) => return self.warn(format!("Couldn't tune in to {}: {e}", station.name)),
        };
        // One station at a time: changing channel shouldn't leave a trail in the queue.
        let old: Vec<String> = self
            .queue
            .iter()
            .filter(|s| s.is_stream() && self.station_name(&s.file).is_some())
            .filter_map(|s| s.id.map(|id| format!("deleteid {id}")))
            .collect();
        self.radio.names.set(&stream, &station.name);
        let id = self
            .mpd(|c| c.run(&format!("addid {}", quote(&stream))))
            .and_then(|p| p.into_iter().find(|(k, _)| k == "Id").map(|(_, v)| v));
        if let Some(id) = id {
            let mut cmds = vec![format!("playid {id}")];
            cmds.extend(old);
            self.batch(&cmds);
        }
    }

    fn load_artists(&mut self) {
        let Some(p) = self.mpd(|c| c.run("list albumartist")) else { return };
        let keep = self.library.lists[0].selected().map(|i| self.library.artists[i].clone());
        let mut names: Vec<String> = p.into_iter().filter(|(k, _)| k == "AlbumArtist").map(|(_, v)| v).collect();
        names.sort_by_cached_key(|n| (n.is_empty(), n.to_lowercase()));
        names.dedup();
        let l = &mut self.library;
        l.lists[0].set_len(names.len());
        let keep = l.want.as_ref().map(|w| w.0.clone()).filter(|w| names.contains(w)).or(keep);
        if let Some(i) = keep.and_then(|k| names.iter().position(|n| *n == k)) {
            l.lists[0].select(i);
        }
        l.artists = names;
        l.loaded = true;
        l.shown = (None, None);
        self.load_beside();
        if self.screen == Screen::Library {
            self.refilter();
        }
    }

    fn load_playlists(&mut self) {
        let Some(p) = self.mpd(|c| c.run("listplaylists")) else { return };
        let keep = self.playlists.lists[0].selected().map(|i| self.playlists.names[i].clone());
        let mut names: Vec<String> = p.into_iter().filter(|(k, _)| k == "playlist").map(|(_, v)| v).collect();
        names.sort_by_cached_key(|n| n.to_lowercase());
        let l = &mut self.playlists;
        l.lists[0].set_len(names.len());
        if let Some(i) = keep.and_then(|k| names.iter().position(|n| *n == k)) {
            l.lists[0].select(i);
        }
        l.names = names;
        l.loaded = true;
        l.shown = None;
        self.load_beside();
        if self.screen == Screen::Playlists {
            self.refilter();
        }
    }

    pub fn artist(&self) -> Option<&String> {
        self.library.artists.get(self.library.lists[0].selected()?)
    }

    pub fn album(&self) -> Option<&String> {
        self.library.albums.get(self.library.lists[1].selected()?)
    }

    pub fn playlist(&self) -> Option<&String> {
        self.playlists.names.get(self.playlists.lists[0].selected()?)
    }

    /// Bring the right-hand columns in line with what's selected on the left.
    fn load_beside(&mut self) {
        self.due = None;
        match self.screen {
            Screen::Library => {
                let artist = self.artist().cloned();
                if self.library.shown.0 != artist || artist.is_none() {
                    let albums = match &artist {
                        Some(a) => self.mpd(|c| c.run(&format!("list album albumartist {} group date", quote(a)))),
                        None => Some(vec![]),
                    };
                    let Some(pairs) = albums else { return };
                    let mut dated: Vec<(String, String)> = Vec::new();
                    let mut date = String::new();
                    for (k, v) in pairs {
                        match k.as_str() {
                            "Date" => date = v,
                            "Album" if !dated.iter().any(|d| d.1 == v) => dated.push((date.clone(), v)),
                            _ => {}
                        }
                    }
                    dated.sort_by_cached_key(|(d, a)| (number(d), a.to_lowercase()));
                    // After a reload it may be the same artist: then keep the place.
                    let old = self.album().cloned().filter(|_| self.library.last_artist == artist);
                    self.library.albums = dated.into_iter().map(|d| d.1).collect();
                    self.library.lists[1].restart(self.library.albums.len());
                    let want = self.library.want.clone().filter(|w| Some(&w.0) == artist.as_ref() && self.library.albums.contains(&w.1));
                    if want.is_some() {
                        self.library.want = None;
                    }
                    if let Some(i) = want.map(|w| w.1).or(old).and_then(|o| self.library.albums.iter().position(|a| *a == o)) {
                        self.library.lists[1].select(i);
                    }
                    self.library.last_artist = artist.clone();
                    self.library.shown = (artist.clone(), None);
                }
                let album = self.album().cloned();
                if self.library.shown.1 != album || album.is_none() {
                    let tracks = match (&artist, &album) {
                        (Some(a), Some(b)) => {
                            self.mpd(|c| c.songs(&format!("find albumartist {} album {}", quote(a), quote(b))))
                        }
                        _ => Some(vec![]),
                    };
                    let Some(mut tracks) = tracks else { return };
                    tracks.sort_by_key(|s| (number(&s.disc), number(&s.track)));
                    let old = self.library.lists[2].selected().and_then(|i| self.library.tracks.get(i)).map(|t| t.file.clone());
                    self.library.lists[2].restart(tracks.len());
                    if let Some(i) = old.and_then(|o| tracks.iter().position(|t| t.file == o)) {
                        self.library.lists[2].select(i);
                    }
                    self.library.tracks = tracks;
                    self.library.shown.1 = album;
                }
            }
            Screen::Playlists => {
                let name = self.playlist().cloned();
                if self.playlists.shown != name || name.is_none() {
                    let tracks = match &name {
                        Some(n) => self.mpd(|c| c.songs(&format!("listplaylistinfo {}", quote(n)))),
                        None => Some(vec![]),
                    };
                    self.playlists.tracks = tracks.unwrap_or_default();
                    self.playlists.lists[1].restart(self.playlists.tracks.len());
                    self.playlists.shown = name;
                }
            }
            Screen::Search if self.search.text != self.search.done => {
                let w: Vec<String> = self.search.text.split_whitespace().map(|w| format!("any {}", quote(w))).collect();
                let results = if w.is_empty() {
                    Some(vec![])
                } else {
                    self.mpd(|c| c.songs(&format!("search {} window 0:500", w.join(" "))))
                };
                self.search.results = results.unwrap_or_default();
                self.search.list.restart(self.search.results.len());
                self.search.done = self.search.text.clone();
            }
            _ => {}
        }
    }

    // ---- actions

    fn go(&mut self, screen: Screen) {
        if screen != self.screen {
            self.end_filter();
            self.screen = screen;
            self.search.typing = screen == Screen::Search && self.search.text.is_empty();
            self.load_screen();
        }
    }

    /// The track under the selection, on whichever screen shows tracks.
    fn track(&self) -> Option<&Song> {
        match self.screen {
            Screen::Queue => self.queue.get(self.queue_list.selected()?),
            Screen::Library if self.library.column == 2 => self.library.tracks.get(self.library.lists[2].selected()?),
            Screen::Search => self.search.results.get(self.search.list.selected()?),
            Screen::Playlists if self.playlists.column == 1 => self.playlists.tracks.get(self.playlists.lists[1].selected()?),
            _ => None,
        }
    }

    /// Commands that add the selection to the queue, and what to call it.
    fn adding(&self) -> Option<(String, String)> {
        if let Some(t) = self.track() {
            return Some((format!("add {}", quote(&t.file)), t.title_or_file().to_string()));
        }
        match self.screen {
            Screen::Library => {
                let a = self.artist()?;
                if self.library.column == 0 {
                    return Some((format!("findadd albumartist {}", quote(a)), or_unknown(a, "artist")));
                }
                let b = self.album()?;
                Some((format!("findadd albumartist {} album {}", quote(a), quote(b)), or_unknown(b, "album")))
            }
            Screen::Playlists => self.playlist().map(|n| (format!("load {}", quote(n)), n.clone())),
            _ => None,
        }
    }

    fn open(&mut self) {
        if self.screen == Screen::Radio {
            return self.tune();
        }
        self.load_beside();
        let columns = match self.screen {
            Screen::Library => Some((self.library.column, 2)),
            Screen::Playlists => Some((self.playlists.column, 1)),
            _ => None,
        };
        if columns.is_some_and(|(at, last)| at < last) {
            return self.column(1);
        }
        let Some(t) = self.track().cloned() else { return };
        let id = match (self.screen, self.queue.iter().find(|s| s.file == t.file)) {
            (Screen::Queue, _) => t.id,
            (_, Some(s)) => s.id,
            _ => self
                .mpd(|c| c.run(&format!("addid {}", quote(&t.file))))
                .and_then(|p| p.iter().find(|(k, _)| k == "Id").and_then(|(_, v)| v.parse().ok())),
        };
        if let Some(id) = id {
            self.command(&format!("playid {id}"));
        }
    }

    fn column(&mut self, by: isize) {
        self.load_beside();
        let (at, last) = match self.screen {
            Screen::Library => (self.library.column, 2),
            Screen::Playlists => (self.playlists.column, 1),
            _ => return,
        };
        let to = at.saturating_add_signed(by).min(last);
        // Don't walk into an empty column.
        let empty = match self.screen {
            Screen::Library => self.library.lists[to].count() == 0,
            _ => self.playlists.lists[to].count() == 0,
        };
        if to == at || (by > 0 && empty) {
            return;
        }
        self.end_filter();
        if self.screen == Screen::Library {
            self.library.column = to;
        } else {
            self.playlists.column = to;
        }
        self.load_beside();
    }

    fn replace(&mut self) {
        self.load_beside();
        // On a track inside an album or playlist, play the whole thing from there.
        let (load, start) = match self.screen {
            Screen::Library if self.library.column == 2 => {
                let cmds: Vec<String> = self.library.tracks.iter().map(|t| format!("add {}", quote(&t.file))).collect();
                (cmds, self.library.lists[2].selected())
            }
            Screen::Playlists if self.playlists.column == 1 => {
                let Some(n) = self.playlist() else { return };
                (vec![format!("load {}", quote(n))], self.playlists.lists[1].selected())
            }
            _ => (self.adding().map(|a| a.0).into_iter().collect(), Some(0)),
        };
        let (false, Some(start)) = (load.is_empty(), start) else { return };
        let mut cmds = vec!["clear".to_string()];
        cmds.extend(load);
        cmds.push(format!("play {start}"));
        self.batch(&cmds);
    }

    fn toggle(&mut self, what: &str, now: bool, name: &str) {
        if self.command(&format!("{what} {}", !now as u8)) {
            self.say(format!("{name} {}", if now { "off" } else { "on" }));
        }
    }

    fn volume(&mut self, by: i32) {
        match self.status.volume {
            Some(v) => {
                let v = (v + by).clamp(0, 100);
                if self.command(&format!("setvol {v}")) {
                    self.say(format!("Volume {v}%"));
                }
            }
            None => self.say("This mpd output has no volume control"),
        }
    }

    fn seek(&mut self, to: f64) {
        if self.status.state != Playing::Stop {
            let end = self.status.duration.map_or(f64::MAX, |d| (d - 0.5).max(0.0));
            self.command(&format!("seekcur {:.3}", to.clamp(0.0, end)));
        }
    }

    fn remember(&mut self, table: Option<&str>, key: &str, v: toml_edit::Value) {
        if let Err(e) = config::set_value(table, key, v) {
            self.warn(format!("Changed for now, but I couldn't save it: {e}"));
        }
    }

    pub fn act(&mut self, a: Action) {
        use Action::*;
        let last = self.list().map_or(0, |l| l.count().saturating_sub(1));
        let page = self.list().map_or(0, |l| l.height.saturating_sub(2).max(1)) as isize;
        let mut step = |by: isize| {
            if let Some(l) = self.list() {
                l.step(by);
            }
            self.moved();
        };
        match a {
            Up => step(-1),
            Down => step(1),
            PageUp => step(-page),
            PageDown => step(page),
            Top => step(-(last as isize)),
            Bottom => step(last as isize),
            Menu => {
                self.overlay = Some(Overlay::Menu { text: String::new(), list: List::default() });
                self.menu_changed();
            }
            Quit => self.quit(),
            PlayPause => {
                match self.status.state {
                    Playing::Play => self.command("pause 1"),
                    Playing::Pause => self.command("pause 0"),
                    Playing::Stop if self.queue.is_empty() => {
                        return self.say("The queue is empty. Add something from the library first");
                    }
                    Playing::Stop => self.command("play"),
                };
            }
            Stop => {
                self.command("stop");
            }
            Next | Previous => {
                if self.status.state == Playing::Stop {
                    return self.say("Nothing is playing");
                }
                self.command(if a == Next { "next" } else { "previous" });
            }
            Forward => self.seek(self.elapsed() + 5.0),
            Back => self.seek(self.elapsed() - 5.0),
            Louder => self.volume(5),
            Quieter => self.volume(-5),
            Repeat => self.toggle("repeat", self.status.repeat, "Repeat"),
            Shuffle => self.toggle("random", self.status.random, "Shuffle"),
            Single => self.toggle("single", self.status.single, "Stop after each track"),
            Consume => self.toggle("consume", self.status.consume, "Remove once played"),
            Random => {
                let mut list = List::default();
                list.set_len(KINDS.len());
                list.select(self.random.0);
                self.overlay = Some(Overlay::Random { list, count: self.random.1[self.random.0].to_string(), fresh: true });
            }
            ReplayGain => {
                let next = match self.replay_gain.as_str() {
                    "off" => "auto",
                    "auto" => "album",
                    "album" => "track",
                    _ => "off",
                };
                if self.command(&format!("replay_gain_mode {next}")) {
                    self.replay_gain = next.into();
                    self.say(match next {
                        "auto" => "ReplayGain: auto (track levels when shuffling, album levels otherwise)",
                        "album" => "ReplayGain: album (keeps quiet tracks quiet within an album)",
                        "track" => "ReplayGain: track (every track equally loud)",
                        _ => "ReplayGain: off",
                    });
                }
            }
            ScrobbleRadio => {
                self.scrobble_radio = !self.scrobble_radio;
                let on = self.scrobble_radio;
                self.say(if on { "Radio tracks will be scrobbled" } else { "Radio tracks won't be scrobbled" });
                self.remember(Some("lastfm"), "radio", on.into());
            }
            Measure => {
                self.load_beside();
                let scope = match self.library.column {
                    0 => self.artist().map(|a| Scope::Artist(a.clone())),
                    1 => self.artist().zip(self.album()).map(|(a, b)| Scope::Album { artist: a.clone(), album: b.clone() }),
                    _ => self.track().map(|t| Scope::Track { file: t.file.clone(), title: t.title_or_file().into() }),
                };
                if let Some(s) = scope {
                    self.ask_measure(s);
                }
            }
            Tag => self.start_tagger(),
            UndoTags => match tags::last() {
                Some((journal, n)) if n > 0 => {
                    let files = if n == 1 { "1 file".to_string() } else { format!("{n} files") };
                    self.overlay = Some(Overlay::Confirm {
                        question: format!("Put back the tags {files} had before the last tagging?"),
                        sure: Sure::UndoTags(journal),
                    });
                }
                _ => self.say("There's no tagging to undo"),
            },
            MeasureAll => self.ask_measure(Scope::Library),
            Love => self.love(),
            Themes => {
                let entries = theme::list();
                let mut list = List::default();
                list.set_len(entries.len());
                list.select(entries.iter().position(|e| e.id == self.theme_id).unwrap_or(0));
                self.overlay = Some(Overlay::Themes { entries, list, before: (self.theme_id.clone(), self.theme.clone()) });
            }
            Scene => {
                let name = self.viz.next_scene();
                self.say(if self.viz_visible() { name.to_string() } else { format!("Visualiser scene: {name}") });
                self.remember(Some("visualiser"), "scene", self.viz.scene_id().into());
            }
            Strip => {
                self.strip = !self.strip;
                self.remember(Some("visualiser"), "strip", self.strip.into());
            }
            Cover => {
                self.show_cover = !self.show_cover;
                self.say(if self.show_cover { "Album cover on" } else { "Album cover off" });
                self.remember(None, "cover", self.show_cover.into());
                self.fetch_art();
            }
            ToQueue => self.go(Screen::Queue),
            ToLibrary => self.go(Screen::Library),
            ToSearch => self.go(Screen::Search),
            ToPlaylists => self.go(Screen::Playlists),
            ToVisualiser => self.go(Screen::Visualiser),
            ToRadio => self.go(Screen::Radio),
            NextScreen => self.go(SCREENS[(self.screen as usize + 1) % SCREENS.len()].0),
            PrevScreen => self.go(SCREENS[(self.screen as usize + SCREENS.len() - 1) % SCREENS.len()].0),
            Left => self.column(-1),
            Right => self.column(1),
            Open => self.open(),
            Add => {
                self.load_beside();
                if let Some((cmd, name)) = self.adding() {
                    let before = self.status.queue_len;
                    if self.command(&cmd) {
                        let n = self.status.queue_len.saturating_sub(before);
                        self.say(if n == 1 { format!("Added {name}") } else { format!("Added {name}: {n} tracks") });
                        if self.track().is_some() {
                            // Ready to add the one after.
                            self.act(Down);
                        }
                    }
                }
            }
            Replace => self.replace(),
            Filter if self.screen == Screen::Search => self.search.typing = true,
            Filter => self.filter.typing = true,
            Remove => {
                if let Some(id) = self.track().and_then(|t| t.id) {
                    self.command(&format!("deleteid {id}"));
                }
            }
            MoveUp | MoveDown => {
                if !self.filter.text.is_empty() {
                    return self.say("Clear the filter to move tracks");
                }
                let Some((i, id)) = self.queue_list.selected().and_then(|i| Some((i, self.queue[i].id?))) else { return };
                let to = i.saturating_add_signed(if a == MoveUp { -1 } else { 1 });
                if to != i && to < self.queue.len() {
                    self.command(&format!("moveid {id} {to}"));
                }
            }
            ToPlaying => match self.status.song_pos {
                Some(p) => {
                    self.end_filter();
                    self.queue_list.select(p);
                }
                None => self.say("Nothing is playing"),
            },
            Clear if self.queue.is_empty() => self.say("The queue is already empty"),
            Clear => {
                self.overlay = Some(Overlay::Confirm {
                    question: format!("Clear all {} tracks from the queue?", self.queue.len()),
                    sure: Sure::Clear,
                })
            }
            SaveQueue if self.queue.is_empty() => self.say("The queue is empty, so there's nothing to save"),
            SaveQueue => {
                self.overlay = Some(Overlay::Prompt { title: "Save the queue as", text: String::new(), ask: Ask::SaveQueue })
            }
            DeletePlaylist => {
                if let Some(n) = self.playlist().cloned() {
                    self.overlay = Some(Overlay::Confirm {
                        question: format!("Delete the playlist {n}? This can't be undone."),
                        sure: Sure::DeletePlaylist(n),
                    });
                }
            }
            Update => {
                if self.command("update") {
                    self.asked_update = true;
                    self.say("Looking for new music…");
                }
            }
        }
    }

    fn add_random(&mut self, kind: usize, count: usize) {
        self.random.0 = kind;
        self.random.1[kind] = count;
        let (list, tag) = match kind {
            random::SONGS => ("list file", "file"),
            random::ALBUMS => ("list album group albumartist", "Album"),
            _ => ("list albumartist", "AlbumArtist"),
        };
        let Some(pairs) = self.mpd(|c| c.run(list)) else { return };
        let queued: HashSet<&str> = self.queue.iter().map(|s| s.file.as_str()).collect();
        let empty = pairs.is_empty();
        let mut artist = String::new();
        // What to call each one, and the command that adds it.
        let mut choices: Vec<(String, String)> = Vec::new();
        for (k, v) in pairs {
            if k == tag && !v.is_empty() {
                match kind {
                    random::SONGS if queued.contains(v.as_str()) => {}
                    random::SONGS => choices.push((String::new(), format!("add {}", quote(&v)))),
                    random::ALBUMS => {
                        choices.push((v.clone(), format!("findadd albumartist {} album {}", quote(&artist), quote(&v))))
                    }
                    _ => choices.push((v.clone(), format!("findadd albumartist {}", quote(&v)))),
                }
            } else if k == "AlbumArtist" {
                artist = v;
            }
        }
        let kind = &KINDS[kind];
        if choices.is_empty() {
            return self.say(match (empty, kind.key) {
                (false, 's') => "Every song you have is already in the queue".to_string(),
                _ => format!("There are no {} to choose from", kind.many),
            });
        }
        let picked = random::pick(choices, count);
        let before = self.status.queue_len;
        if !self.batch(&picked.iter().map(|p| p.1.clone()).collect::<Vec<_>>()) {
            return;
        }
        let tracks = self.status.queue_len.saturating_sub(before);
        let tracks = format!("{tracks} {}", if tracks == 1 { "track" } else { "tracks" });
        self.say(match (&picked[..], kind.key) {
            ([_], 's') => "Added a random song".to_string(),
            (p, 's') => format!("Added {} random songs", p.len()),
            ([(name, _)], _) => format!("Added {name}: {tracks}"),
            (p, _) => format!("Added {} random {}: {tracks}", p.len(), kind.many),
        });
    }

    /// Another kind was chosen: suggest the number used for it last time.
    fn random_kind(&mut self) {
        if let Some(Overlay::Random { list, count, fresh: true }) = &mut self.overlay {
            *count = self.random.1[list.row()].to_string();
        }
    }

    fn sure(&mut self, s: Sure) {
        match s {
            Sure::Measure(scope) => self.measure(scope, false),
            Sure::StopMeasuring => {
                if let Some(s) = &self.scan {
                    s.stop();
                }
            }
            Sure::UndoTags(journal) => {
                self.find_root();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let (done, failed) = tags::undo(&journal);
                    let _ = tx.send(Msg::Undone(done, failed));
                });
            }
            Sure::Quit => self.quit = true,
            Sure::Clear => {
                self.command("clear");
            }
            Sure::DeletePlaylist(n) => {
                if self.command(&format!("rm {}", quote(&n))) {
                    self.say(format!("Deleted {n}"));
                    self.playlists.column = 0;
                    self.load_playlists();
                }
            }
            Sure::Overwrite(n) => {
                if self.batch(&[format!("rm {}", quote(&n)), format!("save {}", quote(&n))]) {
                    self.say(format!("Saved as {n}"));
                }
            }
        }
    }

    fn save_queue(&mut self, name: String) {
        // mpd keeps playlists as files, so these can't be in the name.
        if name.contains(['/', '\n', '\r']) {
            return self.warn("A playlist name can't contain a /");
        }
        self.load_playlists();
        if self.playlists.names.contains(&name) {
            self.overlay =
                Some(Overlay::Confirm { question: format!("Replace the playlist {name}?"), sure: Sure::Overwrite(name) });
        } else if self.command(&format!("save {}", quote(&name))) {
            self.playlists.loaded = false;
            self.say(format!("Saved as {name}"));
        }
    }

    // ---- the menu

    /// How an action reads in the menu, with its current setting where that helps.
    pub fn menu_label(&self, a: Action) -> String {
        match a {
            Action::ReplayGain if !self.replay_gain.is_empty() => format!("ReplayGain: {} (Enter for the next mode)", self.replay_gain),
            Action::ScrobbleRadio => format!("Scrobble radio tracks: {}", if self.scrobble_radio { "on" } else { "off" }),
            _ => a.label().to_string(),
        }
    }

    pub fn menu_items(&self, text: &str) -> Vec<Action> {
        let w = words(text);
        let here = self.screen.bit();
        let mut v: Vec<Action> = Action::all()
            .filter(|a| a.screens() & here != 0 && *a != Action::Menu)
            // Moving about is easier to do than to choose from a menu.
            .filter(|a| !w.is_empty() || !matches!(a, Action::Up | Action::Down | Action::PageUp | Action::PageDown))
            .filter(|a| has_all(&format!("{} {}", a.label(), a.name().replace('_', " ")), &w))
            .collect();
        // What only this screen can do comes first.
        v.sort_by_key(|a| a.screens().count_ones());
        v
    }

    fn menu_changed(&mut self) {
        let Some(Overlay::Menu { text, .. }) = &self.overlay else { return };
        let n = self.menu_items(text).len();
        if let Some(Overlay::Menu { list, .. }) = &mut self.overlay {
            list.restart(n);
        }
    }

    fn preview(&mut self) {
        let Some(Overlay::Themes { entries, list, .. }) = &self.overlay else { return };
        if let Some(id) = list.selected().map(|i| entries[i].id.clone()) {
            self.use_theme(&id);
        }
    }

    /// Enter, or a click, on the overlay's selected row.
    fn choose(&mut self) {
        match self.overlay.take() {
            Some(Overlay::Menu { text, list }) => {
                if let Some(a) = list.selected().and_then(|i| self.menu_items(&text).get(i).copied()) {
                    self.act(a);
                    if a == Action::ReplayGain {
                        // Stay open: there are several modes to step through.
                        self.overlay = Some(Overlay::Menu { text, list });
                    }
                }
            }
            Some(Overlay::Themes { .. }) => {
                self.say(format!("Theme: {}", self.theme.name));
                self.remember(None, "theme", self.theme_id.as_str().into());
            }
            Some(Overlay::Prompt { text, ask: Ask::SaveQueue, .. }) if !text.trim().is_empty() => {
                self.save_queue(text.trim().to_string())
            }
            Some(Overlay::Confirm { sure, .. }) => self.sure(sure),
            Some(Overlay::Random { list, count, .. }) if count.parse().is_ok_and(|n: usize| n > 0) => {
                self.add_random(list.row(), count.parse().unwrap_or(1));
            }
            other => self.overlay = other,
        }
    }

    fn cancel(&mut self) {
        if let Some(Overlay::Themes { before: (id, theme), .. }) = self.overlay.take() {
            self.theme_time = theme::modified(&id);
            self.theme_id = id;
            self.theme = theme;
        }
    }

    fn overlay_key(&mut self, k: KeyEvent) {
        if let Some(Overlay::Tagger(_)) = self.overlay {
            return self.tagger(|g| g.key(k));
        }
        let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
        if k.code == KeyCode::Esc || ctrl_c {
            return self.cancel();
        }
        if k.code == KeyCode::Enter {
            return self.choose();
        }
        let step = match k.code {
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => -8,
            KeyCode::PageDown => 8,
            _ => 0,
        };
        match &mut self.overlay {
            Some(Overlay::Menu { text, list }) => {
                if step != 0 {
                    list.step(step);
                } else if edit(text, &k) {
                    self.menu_changed();
                }
            }
            Some(Overlay::Themes { list, .. }) => match k.code {
                KeyCode::Char('e') => self.copy_theme(),
                KeyCode::Char('q') => self.cancel(),
                _ => {
                    let step = match k.code {
                        KeyCode::Char('j') => 1,
                        KeyCode::Char('k') => -1,
                        _ => step,
                    };
                    if step != 0 {
                        list.step(step);
                        self.preview();
                    }
                }
            },
            Some(Overlay::Prompt { text, .. }) => {
                edit(text, &k);
            }
            Some(Overlay::Confirm { sure: Sure::Measure(scope), .. }) if k.code == KeyCode::Char('r') => {
                let scope = scope.clone();
                self.overlay = None;
                self.measure(scope, true);
            }
            Some(Overlay::Confirm { .. }) => match k.code {
                KeyCode::Char('y') => self.choose(),
                KeyCode::Char('n' | 'q') => self.cancel(),
                _ => {}
            },
            Some(Overlay::Random { list, count, fresh }) => match k.code {
                KeyCode::Char(c) if c.is_ascii_digit() => {
                    if std::mem::take(fresh) {
                        count.clear();
                    }
                    if count.len() < 3 {
                        count.push(c);
                    }
                }
                KeyCode::Backspace => {
                    *fresh = false;
                    count.pop();
                }
                KeyCode::Char('q') => self.cancel(),
                code => {
                    let named = KINDS.iter().position(|x| code == KeyCode::Char(x.key));
                    match (named, code) {
                        (Some(i), _) => list.go(i),
                        (_, KeyCode::Char('j')) => list.step(1),
                        (_, KeyCode::Char('k')) => list.step(-1),
                        _ => list.step(step),
                    }
                    self.random_kind();
                }
            },
            Some(Overlay::Tagger(_)) | None => {}
        }
    }

    fn copy_theme(&mut self) {
        match theme::copy(&self.theme, &self.theme_id.clone()) {
            Ok((id, path)) => {
                self.overlay = None;
                self.use_theme(&id);
                self.remember(None, "theme", id.as_str().into());
                let where_ = config::tilde(&path);
                self.flash = Some(Flash {
                    text: format!("Your copy is {where_}. Open it in an editor: each save shows here"),
                    warning: false,
                    until: Instant::now() + Duration::from_secs(20),
                });
            }
            Err(e) => self.warn(format!("Couldn't save a copy: {e}")),
        }
    }

    // ---- input

    fn key(&mut self, k: KeyEvent) {
        if self.overlay.is_some() {
            return self.overlay_key(k);
        }
        let typing = if self.screen == Screen::Search { self.search.typing } else { self.filter.typing };
        if typing {
            return self.typing_key(k);
        }
        if k.code == KeyCode::Esc {
            return self.end_filter();
        }
        if let Some(a) = self.keys.find(k, self.screen.bit()) {
            self.act(a);
        }
    }

    fn typing_key(&mut self, k: KeyEvent) {
        let searching = self.screen == Screen::Search;
        match k.code {
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => self.quit(),
            KeyCode::Esc if searching => self.search.typing = false,
            KeyCode::Esc => self.end_filter(),
            KeyCode::Enter if searching => {
                self.load_beside();
                self.search.typing = false;
            }
            KeyCode::Enter => {
                self.filter.typing = false;
                self.act(Action::Open);
            }
            KeyCode::Tab => self.act(Action::NextScreen),
            KeyCode::BackTab => self.act(Action::PrevScreen),
            KeyCode::Up if searching && self.search.list.row() == 0 => {}
            KeyCode::Down if searching => {
                self.load_beside();
                self.search.typing = false;
            }
            KeyCode::Up => self.act(Action::Up),
            KeyCode::Down => self.act(Action::Down),
            KeyCode::PageUp => self.act(Action::PageUp),
            KeyCode::PageDown => self.act(Action::PageDown),
            _ if searching => {
                if edit(&mut self.search.text, &k) {
                    self.due = Some(Instant::now() + Duration::from_millis(120));
                }
            }
            _ => {
                if edit(&mut self.filter.text, &k) {
                    self.refilter();
                }
            }
        }
    }

    fn paste(&mut self, s: &str) {
        if let Some(Overlay::Tagger(_)) = self.overlay {
            return self.tagger(|g| g.paste(s));
        }
        for c in s.chars().filter(|c| !c.is_control()) {
            let k = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            // Only into a text box: pasted text must never act as keys.
            match &self.overlay {
                Some(Overlay::Menu { .. } | Overlay::Prompt { .. }) => self.overlay_key(k),
                None if self.filter.typing || (self.screen == Screen::Search && self.search.typing) => self.typing_key(k),
                _ => {}
            }
        }
    }

    fn mouse(&mut self, m: MouseEvent) {
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains((m.column, m.row).into())).map(|(r, h)| (*r, *h));
        match m.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let by = if m.kind == MouseEventKind::ScrollUp { -3 } else { 3 };
                match &mut self.overlay {
                    Some(Overlay::Menu { list, .. }) => list.step(by),
                    Some(Overlay::Themes { list, .. }) => {
                        list.step(by.signum());
                        self.preview();
                    }
                    Some(Overlay::Tagger(g)) => g.scroll(by.signum()),
                    Some(Overlay::Random { list, .. }) => {
                        list.step(by.signum());
                        self.random_kind();
                    }
                    Some(_) => {}
                    None => match hit {
                        Some((_, Hit::Sound | Hit::Seek)) => self.volume(if by < 0 { 5 } else { -5 }),
                        _ => {
                            if let Some((_, Hit::Row(col, _))) = hit {
                                self.to_column(col);
                            }
                            if let Some(l) = self.list() {
                                l.step(by);
                            }
                            self.moved();
                        }
                    },
                }
            }
            MouseEventKind::Down(MouseButton::Right) if self.overlay.is_none() => self.act(Action::Menu),
            MouseEventKind::Drag(MouseButton::Left) if self.overlay.is_none() => {
                if let Some((r, Hit::Seek)) = hit {
                    self.seek_to(r, m.column);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let double = hit.is_some_and(|(_, h)| {
                    self.clicked.as_ref().is_some_and(|(c, t)| *c == h && t.elapsed() < Duration::from_millis(450))
                });
                self.clicked = hit.filter(|_| !double).map(|h| (h.1, Instant::now()));
                self.click(hit, m.column, double);
            }
            _ => {}
        }
    }

    fn seek_to(&mut self, bar: Rect, column: u16) {
        if let Some(d) = self.status.duration {
            self.seek(d * (column - bar.x) as f64 / bar.width.max(1) as f64);
        }
    }

    fn to_column(&mut self, col: usize) {
        let at = match self.screen {
            Screen::Library => self.library.column,
            Screen::Playlists => self.playlists.column,
            _ => return,
        };
        if at != col {
            self.end_filter();
            self.load_beside();
            match self.screen {
                Screen::Library => self.library.column = col,
                _ => self.playlists.column = col,
            }
        }
    }

    fn click(&mut self, hit: Option<(Rect, Hit)>, column: u16, double: bool) {
        if let Some(Overlay::Tagger(_)) = self.overlay {
            // A stray click mustn't close this: there may be work in it.
            if let Some((_, Hit::OverlayRow(at))) = hit {
                self.tagger(|g| g.click(at, double));
            }
            return;
        }
        if self.overlay.is_some() {
            match hit {
                Some((_, Hit::OverlayRow(row))) => {
                    // These two show something for the selected row, so one click only selects.
                    let waits = match &mut self.overlay {
                        Some(Overlay::Menu { list, .. }) => {
                            list.go(row);
                            false
                        }
                        Some(Overlay::Themes { list, .. } | Overlay::Random { list, .. }) => {
                            list.go(row);
                            true
                        }
                        _ => return,
                    };
                    self.preview();
                    self.random_kind();
                    if !waits || double {
                        self.choose();
                    }
                }
                Some((_, Hit::Overlay)) => {}
                _ => self.cancel(),
            }
            return;
        }
        match hit {
            Some((_, Hit::Tab(s))) => self.go(s),
            Some((_, Hit::Hint(a))) => self.act(a),
            Some((r, Hit::Seek)) => self.seek_to(r, column),
            Some((_, Hit::Input)) => self.search.typing = true,
            Some((_, Hit::Row(col, row))) => {
                self.search.typing = false;
                self.to_column(col);
                if let Some(l) = self.list() {
                    if row < l.count() {
                        l.go(row);
                        self.moved();
                        if double {
                            self.act(Action::Open);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn handle(&mut self, m: Msg) {
        match m {
            Msg::Input(e) => {
                match e {
                    Event::Key(k) if k.kind != KeyEventKind::Release => {
                        self.active = Instant::now();
                        self.key(k);
                    }
                    Event::Mouse(m) => {
                        self.active = Instant::now();
                        self.mouse(m);
                    }
                    Event::Paste(s) => self.paste(&s),
                    _ => {}
                }
            }
            Msg::Changed(what) => {
                if self.client.is_none() {
                    return self.connect();
                }
                let what: HashSet<&str> = what.iter().map(String::as_str).collect();
                if what.contains("database") {
                    self.library.loaded = false;
                    self.search.done = "\n".into();
                }
                if what.contains("stored_playlist") || what.contains("database") {
                    self.playlists.loaded = false;
                }
                self.refresh_status();
                if what.contains("options") {
                    self.refresh_replay_gain();
                }
                self.load_screen();
                if self.screen == Screen::Search {
                    self.load_beside();
                }
            }
            Msg::Art(file, found) => {
                // The old cover stays until now, so tracks from one album don't make it blink.
                if self.song.as_ref().is_some_and(|s| s.file == file) {
                    let (theme, picture) = match found {
                        Some(a) => (a.theme, Some(a.picture)),
                        None => (Theme { name: "Album art".into(), ..Theme::default() }, None),
                    };
                    self.cover.set(picture);
                    self.art_theme = Some(theme.clone());
                    if self.theme_id == theme::ALBUM_ART {
                        self.theme = theme;
                    }
                }
            }
            Msg::Tuned { station, stream } => self.tuned(station, stream),
            Msg::Loved { file, on, asked } => {
                if self.song.as_ref().is_some_and(|s| song_key(s) == file) && (asked || self.loved.is_none()) {
                    self.loved = Some(on);
                }
                if asked {
                    self.say(if on { "Loved on last.fm" } else { "No longer loved on last.fm" });
                }
            }
            Msg::Tagger(token, a) => {
                if !matches!(&self.overlay, Some(Overlay::Tagger(g)) if g.token == token) {
                    return;
                }
                let saved = match &a {
                    Answer::Saved { done, failed } => Some((done.clone(), failed.clone())),
                    _ => None,
                };
                self.tagger(|g| g.answer(a));
                if let Some((done, failed)) = saved {
                    self.tagged("Tagged", &done, &failed);
                }
            }
            Msg::Undone(done, failed) => self.tagged("Put back the tags of", &done, &failed),
            Msg::Gain(p) if p.finished => {
                self.scan = None;
                self.gain = None;
                let mut text = p.summary();
                if p.failed.is_empty() && self.replay_gain == "off" {
                    text += ". ReplayGain is off: press Space and type gain to turn it on";
                }
                if p.failed.is_empty() {
                    self.say(text);
                    self.flash.iter_mut().for_each(|f| f.until += Duration::from_secs(5));
                } else {
                    self.warn(text);
                }
            }
            Msg::Gain(p) => self.gain = Some(p),
            Msg::Problem(p) => self.warn(p),
        }
    }

    // ---- time passing

    pub fn viz_visible(&self) -> bool {
        self.screen == Screen::Visualiser || self.strip
    }

    /// The visualiser has the whole screen to itself when nobody is touching anything.
    pub fn bare(&self) -> bool {
        self.screen == Screen::Visualiser
            && self.overlay.is_none()
            && self.flash.is_none()
            && self.down.is_none()
            && self.status.state == Playing::Play
            && self.active.elapsed() > Duration::from_secs(3)
            && self.song_since.elapsed() > Duration::from_secs(6)
    }

    pub fn animating(&self) -> bool {
        self.viz_visible() && (self.status.state == Playing::Play || self.status_at.elapsed() < Duration::from_secs(2))
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        if self.client.is_none() && now >= self.retry {
            self.connect();
        }
        if self.ping.elapsed() > Duration::from_secs(20) {
            // mpd hangs up on clients that go quiet for a minute.
            self.refresh_status();
        }
        if self.due.is_some_and(|d| now >= d) {
            self.load_beside();
        }
        if self.flash.as_ref().is_some_and(|f| now >= f.until) {
            self.flash = None;
        }
        if now >= self.theme_check {
            self.theme_check = now + Duration::from_millis(250);
            if self.radio.time.is_some() {
                let time = radio::modified();
                // Some editors take the file away for a moment while saving.
                if time.is_some() && time != self.radio.time {
                    self.load_stations();
                }
            }
            let m = theme::modified(&self.theme_id);
            if m != self.theme_time {
                let id = self.theme_id.clone();
                let warned = self.flash.as_ref().is_some_and(|f| f.warning);
                self.use_theme(&id);
                if warned && theme::load(&id).is_ok() {
                    self.flash = None;
                }
            }
        }
        if now >= self.report_check {
            self.report_check = now + Duration::from_secs(2);
            if self.creds.is_none() {
                self.creds = Credentials::load();
            }
            self.check_scrobbler();
        }
        self.viz.listen(self.viz_visible());
    }

    pub fn until_due(&self) -> Duration {
        let soon = self.due.map_or(Duration::MAX, |d| d.saturating_duration_since(Instant::now()));
        soon.min(Duration::from_millis(250))
    }
}

pub fn or_unknown(s: &str, what: &str) -> String {
    if s.is_empty() { format!("(no {what})") } else { s.to_string() }
}
