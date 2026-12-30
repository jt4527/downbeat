//! A small client for the mpd protocol: only what a player needs.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// Cover art larger than this is ignored rather than read into memory.
const MAX_BINARY: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    /// The connection is gone and must be reopened.
    Io(io::Error),
    /// mpd refused the command. The connection is still good.
    Refused(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Refused(m) => write!(f, "{m}"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
pub type Pairs = Vec<(String, String)>;

#[derive(Clone, Debug, PartialEq)]
pub enum Endpoint {
    Tcp(String, u16),
    Unix(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Addr {
    pub endpoint: Endpoint,
    pub password: Option<String>,
}

impl Addr {
    /// Accepts the forms MPD_HOST does: `host`, `password@host`, `/path/to/socket`,
    /// and `@name` for an abstract socket.
    pub fn parse(host: &str, port: u16) -> Addr {
        let (password, host) = match host.split_once('@') {
            Some((pw, h)) if !pw.is_empty() => (Some(pw.to_string()), h),
            _ => (None, host),
        };
        let endpoint = if host.starts_with(['/', '@']) {
            Endpoint::Unix(host.to_string())
        } else {
            Endpoint::Tcp(host.to_string(), port)
        };
        Addr { endpoint, password }
    }

    pub fn is_local(&self) -> bool {
        match &self.endpoint {
            Endpoint::Unix(_) => true,
            Endpoint::Tcp(h, _) => matches!(h.as_str(), "localhost" | "127.0.0.1" | "::1"),
        }
    }
}

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match &self.endpoint {
            Endpoint::Tcp(h, p) => write!(f, "{h}:{p}"),
            Endpoint::Unix(p) => write!(f, "{p}"),
        }
    }
}

enum Stream {
    Tcp(TcpStream),
    Unix(UnixStream),
}

impl Stream {
    fn set_timeout(&self, t: Duration) -> io::Result<()> {
        match self {
            Stream::Tcp(s) => s.set_read_timeout(Some(t)),
            Stream::Unix(s) => s.set_read_timeout(Some(t)),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Tcp(s) => s.read(b),
            Stream::Unix(s) => s.read(b),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Tcp(s) => s.write(b),
            Stream::Unix(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Client {
    io: BufReader<Stream>,
}

/// Quote one argument for the mpd protocol.
pub fn quote(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for c in arg.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            // A newline would end the command and start another.
            '\n' | '\r' => out.push(' '),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Client {
    pub fn connect(addr: &Addr) -> Result<Client> {
        let stream = match &addr.endpoint {
            Endpoint::Tcp(host, port) => {
                let mut last = io::Error::new(io::ErrorKind::NotFound, "host not found");
                let mut found = None;
                for a in (host.as_str(), *port).to_socket_addrs()? {
                    match TcpStream::connect_timeout(&a, Duration::from_secs(3)) {
                        Ok(s) => {
                            found = Some(s);
                            break;
                        }
                        Err(e) => last = e,
                    }
                }
                let s = found.ok_or(last)?;
                s.set_nodelay(true)?;
                s.set_write_timeout(Some(COMMAND_TIMEOUT))?;
                Stream::Tcp(s)
            }
            Endpoint::Unix(path) => {
                let s = if let Some(name) = path.strip_prefix('@') {
                    use std::os::linux::net::SocketAddrExt;
                    let a = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
                    UnixStream::connect_addr(&a)?
                } else {
                    UnixStream::connect(path)?
                };
                s.set_write_timeout(Some(COMMAND_TIMEOUT))?;
                Stream::Unix(s)
            }
        };
        stream.set_timeout(COMMAND_TIMEOUT)?;
        let mut c = Client { io: BufReader::new(stream) };
        let hello = c.line()?;
        if !hello.starts_with("OK MPD") {
            return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidData, "that isn't an mpd server")));
        }
        if let Some(pw) = &addr.password {
            c.run(&format!("password {}", quote(pw)))?;
        }
        Ok(c)
    }

    fn send(&mut self, cmd: &str) -> Result<()> {
        self.io.get_mut().write_all(format!("{cmd}\n").as_bytes())?;
        Ok(())
    }

    fn line(&mut self) -> Result<String> {
        let mut buf = Vec::new();
        self.line_into(&mut buf)?;
        Ok(take_line(&mut buf))
    }

    /// Appends to `buf`, so a read that times out halfway can be resumed.
    fn line_into(&mut self, buf: &mut Vec<u8>) -> Result<()> {
        self.io.read_until(b'\n', buf)?;
        if buf.last() != Some(&b'\n') {
            return Err(Error::Io(io::Error::new(io::ErrorKind::UnexpectedEof, "mpd closed the connection")));
        }
        Ok(())
    }

    fn reply(&mut self) -> Result<Pairs> {
        let mut out = Vec::new();
        loop {
            let line = self.line()?;
            if line == "OK" {
                return Ok(out);
            }
            if let Some(e) = refusal(&line) {
                return Err(e);
            }
            if let Some((k, v)) = line.split_once(": ") {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }

    pub fn run(&mut self, cmd: &str) -> Result<Pairs> {
        self.send(cmd)?;
        self.reply()
    }

    /// Run several commands as one. Nothing after a failing command is run.
    pub fn batch(&mut self, cmds: &[String]) -> Result<Pairs> {
        if cmds.is_empty() {
            return Ok(vec![]);
        }
        self.send(&format!("command_list_begin\n{}\ncommand_list_end", cmds.join("\n")))?;
        self.reply()
    }

    /// Fetch a whole binary object with `readpicture` or `albumart`.
    pub fn binary(&mut self, cmd: &str, uri: &str) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        loop {
            self.send(&format!("{cmd} {} {}", quote(uri), data.len()))?;
            let (mut size, mut got) = (0usize, 0usize);
            loop {
                let line = self.line()?;
                if line == "OK" {
                    break;
                }
                if let Some(e) = refusal(&line) {
                    return Err(e);
                }
                if let Some(v) = line.strip_prefix("size: ") {
                    size = v.parse().unwrap_or(0);
                } else if let Some(v) = line.strip_prefix("binary: ") {
                    got = v.parse().unwrap_or(0);
                    if got > MAX_BINARY {
                        return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidData, "picture too large")));
                    }
                    let start = data.len();
                    data.resize(start + got, 0);
                    self.io.read_exact(&mut data[start..])?;
                    self.line()?;
                }
            }
            if got == 0 || data.len() >= size || size > MAX_BINARY {
                return Ok(data);
            }
        }
    }

    /// Wait for something to change, for at most `wait`. Returns what changed.
    pub fn idle(&mut self, wait: Duration) -> Result<Vec<String>> {
        self.io.get_ref().set_timeout(wait)?;
        self.send("idle")?;
        let mut changed = Vec::new();
        let mut buf = Vec::new();
        let mut cancelled = false;
        let result = loop {
            match self.line_into(&mut buf) {
                Ok(()) => {
                    let line = take_line(&mut buf);
                    if line == "OK" {
                        break Ok(changed);
                    }
                    if let Some(e) = refusal(&line) {
                        break Err(e);
                    }
                    if let Some(s) = line.strip_prefix("changed: ") {
                        changed.push(s.to_string());
                    }
                }
                Err(Error::Io(e))
                    if !cancelled && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
                {
                    cancelled = true;
                    self.io.get_ref().set_timeout(COMMAND_TIMEOUT)?;
                    self.send("noidle")?;
                }
                Err(e) => break Err(e),
            }
        };
        self.io.get_ref().set_timeout(COMMAND_TIMEOUT)?;
        result
    }

    pub fn status(&mut self) -> Result<Status> {
        Ok(Status::from_pairs(&self.run("status")?))
    }

    pub fn current(&mut self) -> Result<Option<Song>> {
        Ok(songs(&self.run("currentsong")?).pop())
    }

    pub fn songs(&mut self, cmd: &str) -> Result<Vec<Song>> {
        Ok(songs(&self.run(cmd)?))
    }
}

fn take_line(buf: &mut Vec<u8>) -> String {
    while matches!(buf.last(), Some(b'\n')) {
        buf.pop();
    }
    String::from_utf8_lossy(&std::mem::take(buf)).into_owned()
}

/// `ACK [50@0] {play} No such song` becomes `No such song`.
fn refusal(line: &str) -> Option<Error> {
    let rest = line.strip_prefix("ACK ")?;
    let msg = rest.split_once("} ").map_or(rest, |(_, m)| m);
    Some(Error::Refused(msg.to_string()))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub file: String,
    pub title: String,
    /// The station, for an internet stream.
    pub name: String,
    pub artists: Vec<String>,
    pub album_artist: String,
    pub album: String,
    pub track: String,
    pub disc: String,
    pub date: String,
    pub duration: Option<f64>,
    pub id: Option<u32>,
    pub pos: Option<usize>,
}

impl Song {
    pub fn title_or_file(&self) -> &str {
        if !self.title.is_empty() {
            return &self.title;
        }
        if !self.name.is_empty() {
            return &self.name;
        }
        let name = self.file.rsplit('/').find(|s| !s.is_empty()).unwrap_or(&self.file);
        match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && ext.len() <= 4 && !self.file.contains("://") => stem,
            _ => name,
        }
    }

    pub fn artist(&self) -> String {
        if self.artists.is_empty() { self.first_artist().to_string() } else { self.artists.join(", ") }
    }

    /// One artist, or for radio the station: what belongs beside the title.
    pub fn first_artist(&self) -> &str {
        match self.artists.first() {
            Some(a) => a,
            None if self.album_artist.is_empty() && !self.title.is_empty() => &self.name,
            None => &self.album_artist,
        }
    }

    pub fn is_stream(&self) -> bool {
        self.file.contains("://")
    }

    /// Artist and title as last.fm knows them. Radio sends both in one line.
    pub fn credits(&self) -> Option<(String, String)> {
        let (a, t) = match self.artists.first() {
            Some(a) => (a.as_str(), self.title.as_str()),
            None if self.is_stream() => self.title.split_once(" - ")?,
            None => return None,
        };
        let (a, t) = (a.trim(), t.trim());
        (!a.is_empty() && !t.is_empty()).then(|| (a.to_string(), t.to_string()))
    }

    pub fn matches(&self, words: &[String]) -> bool {
        if words.is_empty() {
            return true;
        }
        let hay = format!("{} {} {}", self.title_or_file(), self.artist(), self.album).to_lowercase();
        words.iter().all(|w| hay.contains(w.as_str()))
    }
}

pub fn songs(pairs: &Pairs) -> Vec<Song> {
    let mut out: Vec<Song> = Vec::new();
    for (k, v) in pairs {
        if k == "file" {
            out.push(Song { file: v.clone(), ..Default::default() });
            continue;
        }
        let Some(s) = out.last_mut() else { continue };
        match k.as_str() {
            "Title" if s.title.is_empty() => s.title = v.clone(),
            "Name" if s.name.is_empty() => s.name = v.clone(),
            "Artist" => s.artists.push(v.clone()),
            "AlbumArtist" if s.album_artist.is_empty() => s.album_artist = v.clone(),
            "Album" if s.album.is_empty() => s.album = v.clone(),
            "Track" if s.track.is_empty() => s.track = v.split('/').next().unwrap_or("").to_string(),
            "Date" if s.date.is_empty() => s.date = v.clone(),
            "Disc" if s.disc.is_empty() => s.disc = v.clone(),
            "duration" => s.duration = v.parse().ok(),
            "Time" if s.duration.is_none() => s.duration = v.parse().ok(),
            "Id" => s.id = v.parse().ok(),
            "Pos" => s.pos = v.parse().ok(),
            _ => {}
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Playing {
    Play,
    Pause,
    #[default]
    Stop,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub state: Playing,
    pub volume: Option<i32>,
    pub repeat: bool,
    pub random: bool,
    pub single: bool,
    pub consume: bool,
    pub queue_version: u32,
    pub queue_len: usize,
    pub song_id: Option<u32>,
    pub song_pos: Option<usize>,
    pub next_pos: Option<usize>,
    pub elapsed: f64,
    pub duration: Option<f64>,
    pub updating: bool,
    pub error: Option<String>,
}

impl Status {
    pub fn from_pairs(pairs: &Pairs) -> Status {
        let mut s = Status::default();
        for (k, v) in pairs {
            match k.as_str() {
                "state" => {
                    s.state = match v.as_str() {
                        "play" => Playing::Play,
                        "pause" => Playing::Pause,
                        _ => Playing::Stop,
                    }
                }
                "volume" => s.volume = v.parse().ok().filter(|v| *v >= 0),
                "repeat" => s.repeat = v == "1",
                "random" => s.random = v == "1",
                "single" => s.single = v != "0",
                "consume" => s.consume = v != "0",
                "playlist" => s.queue_version = v.parse().unwrap_or(0),
                "playlistlength" => s.queue_len = v.parse().unwrap_or(0),
                "songid" => s.song_id = v.parse().ok(),
                "nextsong" => s.next_pos = v.parse().ok(),
                "song" => s.song_pos = v.parse().ok(),
                "elapsed" => s.elapsed = v.parse().unwrap_or(0.0),
                "duration" => s.duration = v.parse().ok(),
                "updating_db" => s.updating = true,
                "error" => s.error = Some(v.clone()),
                _ => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(t: &str) -> Pairs {
        t.lines().filter_map(|l| l.split_once(": ")).map(|(a, b)| (a.into(), b.into())).collect()
    }

    #[test]
    fn quoting_escapes_and_cannot_start_a_second_command() {
        assert_eq!(quote(r#"12" \ mix"#), r#""12\" \\ mix""#);
        assert_eq!(quote("a\nclear"), "\"a clear\"");
    }

    #[test]
    fn address_forms() {
        assert_eq!(Addr::parse("box", 6600).endpoint, Endpoint::Tcp("box".into(), 6600));
        let a = Addr::parse("pw@box", 1);
        assert_eq!((a.password.as_deref(), a.to_string().as_str()), (Some("pw"), "box:1"));
        assert_eq!(Addr::parse("/run/mpd", 1).endpoint, Endpoint::Unix("/run/mpd".into()));
        assert_eq!(Addr::parse("@mpd", 1), Addr { endpoint: Endpoint::Unix("@mpd".into()), password: None });
    }

    #[test]
    fn parses_songs_with_missing_and_repeated_tags() {
        let s = songs(&pairs(
            "file: a/b.flac\nArtist: One\nArtist: Two\nTitle: T\nTrack: 3/10\nduration: 61.5\nTime: 62\nPos: 0\nId: 7\nfile: x/no tags.mp3",
        ));
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].artist().as_str(), s[0].track.as_str(), s[0].duration), ("One, Two", "3", Some(61.5)));
        assert_eq!((s[1].title_or_file(), s[1].duration), ("no tags", None));
    }

    #[test]
    fn stream_titles_are_left_alone() {
        let s = Song { file: "http://radio.example/live.ogg".into(), ..Default::default() };
        assert_eq!(s.title_or_file(), "live.ogg");
    }

    #[test]
    fn radio_shows_the_track_and_the_station() {
        let mut s = songs(&pairs("file: http://r/x\nTitle: Some Band - A Song - Live\nName: Radio X")).remove(0);
        assert_eq!((s.title_or_file(), s.artist().as_str()), ("Some Band - A Song - Live", "Radio X"));
        assert_eq!(s.credits(), Some(("Some Band".into(), "A Song - Live".into())));
        s.title.clear();
        assert_eq!((s.title_or_file(), s.artist().as_str(), s.credits()), ("Radio X", "", None));
    }

    #[test]
    fn parses_status() {
        let s = Status::from_pairs(&pairs("volume: -1\nstate: play\nsingle: oneshot\nsong: 2\nelapsed: 1.5\nplaylist: 9"));
        assert_eq!((s.state, s.volume, s.single, s.song_pos, s.queue_version), (Playing::Play, None, true, Some(2), 9));
    }

    #[test]
    fn refusals_read_like_english() {
        assert_eq!(refusal("ACK [50@0] {play} No such song").unwrap().to_string(), "No such song");
        assert!(refusal("OK").is_none());
    }
}
