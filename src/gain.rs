//! Measuring ReplayGain. rsgain does the listening and writes the tags; this
//! decides what needs doing, and keeps it away from the track being played.

use crate::app::Msg;
use crate::art::music_root;
use crate::cue;
use crate::mpd::{self, quote, Addr, Client};
use std::collections::VecDeque;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    /// One file. Its album levels are left alone.
    Track { file: String, title: String },
    Album { artist: String, album: String },
    Artist(String),
    Library,
}

/// Files measured together. An album's loudness needs all of its tracks.
#[derive(Clone, Debug, PartialEq)]
struct Job {
    name: String,
    files: Vec<String>,
    album: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub total: usize,
    pub done: usize,
    /// Already had their levels.
    pub skipped: usize,
    /// What went wrong, one line each.
    pub failed: Vec<String>,
    /// Everything left includes the track being played.
    pub waiting: bool,
    pub stopped: bool,
    pub finished: bool,
}

impl Progress {
    pub fn label(&self) -> String {
        if self.waiting {
            return "ReplayGain: waiting for this track".into();
        }
        if self.total == 0 {
            return "ReplayGain: looking".into();
        }
        format!("ReplayGain: {}/{}", self.done, self.total)
    }

    pub fn summary(&self) -> String {
        let measured = self.done - self.skipped - self.failed.len();
        let mut s = match (measured, self.skipped) {
            (0, 0) if self.failed.is_empty() => "ReplayGain: nothing to measure".to_string(),
            (0, 0) => "ReplayGain: nothing measured".to_string(),
            (0, _) => "ReplayGain: these already have their levels".to_string(),
            (n, 0) => format!("ReplayGain: measured {n}"),
            (n, k) => format!("ReplayGain: measured {n}, and {k} already had levels"),
        };
        if self.stopped {
            s += ". Stopped early";
        }
        match &self.failed[..] {
            [] => {}
            [one] => s += &format!(". Couldn't do {one}"),
            [one, rest @ ..] => s += &format!(". Couldn't do {}, including {one}", rest.len() + 1),
        }
        s
    }
}

pub fn installed() -> bool {
    Command::new("rsgain").arg("--version").stdin(Stdio::null()).output().is_ok()
}

#[derive(Clone)]
pub struct Scan {
    stop: Arc<AtomicBool>,
}

impl Scan {
    /// What's being measured now still finishes, so no file is left half written.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// `playing` holds the files mpd has open or is about to open, kept up to date by the player.
    pub fn start(addr: Addr, scope: Scope, redo: bool, playing: Arc<Mutex<Vec<String>>>, tx: Sender<Msg>) -> Scan {
        let scan = Scan { stop: Arc::new(AtomicBool::new(false)) };
        let stop = scan.stop.clone();
        thread::spawn(move || {
            let result = Client::connect(&addr).and_then(|mut c| {
                let root = music_root(&mut c, &addr);
                Ok((root, jobs(&mut c, &scope)?))
            });
            let (root, jobs) = match result {
                Ok((Some(root), jobs)) => (root, jobs),
                other => {
                    let why = match other {
                        Err(e) => e.to_string(),
                        _ => "your music folder isn't set in mpd.conf".into(),
                    };
                    let _ = tx.send(Msg::Gain(Progress { finished: true, ..Progress::default() }));
                    let _ = tx.send(Msg::Problem(format!("Couldn't start measuring: {why}")));
                    return;
                }
            };
            let progress = Arc::new(Mutex::new(Progress { total: jobs.len(), ..Progress::default() }));
            let _ = tx.send(Msg::Gain(progress.lock().unwrap().clone()));
            let jobs = Arc::new(Mutex::new(VecDeque::from(jobs)));
            // Leave the computer room to breathe.
            let workers = (thread::available_parallelism().map_or(2, |n| n.get()) / 2).clamp(1, 4);
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let (jobs, progress, playing, stop) = (jobs.clone(), progress.clone(), playing.clone(), stop.clone());
                    let (tx, root, addr) = (tx.clone(), root.clone(), addr.clone());
                    thread::spawn(move || work(&jobs, &progress, &playing, &stop, &tx, &root, &addr, redo))
                })
                .collect();
            for h in handles {
                let _ = h.join();
            }
            let mut p = progress.lock().unwrap();
            p.finished = true;
            p.waiting = false;
            p.stopped = p.done < p.total;
            let _ = tx.send(Msg::Gain(p.clone()));
        });
        scan
    }
}

/// The next job that doesn't touch the file being played: rewriting a file
/// while mpd reads it could make it skip.
fn take(jobs: &mut VecDeque<Job>, playing: &[String]) -> Option<Job> {
    let i = jobs.iter().position(|j| !playing.iter().any(|p| j.files.contains(p)))?;
    jobs.remove(i)
}

#[allow(clippy::too_many_arguments)]
fn work(
    jobs: &Mutex<VecDeque<Job>>,
    progress: &Mutex<Progress>,
    playing: &Mutex<Vec<String>>,
    stop: &AtomicBool,
    tx: &Sender<Msg>,
    root: &Path,
    addr: &Addr,
    redo: bool,
) {
    while !stop.load(Ordering::Relaxed) {
        let now = playing.lock().unwrap().clone();
        let (job, left) = {
            let mut q = jobs.lock().unwrap();
            (take(&mut q, &now), q.len())
        };
        let Some(job) = job else {
            if left == 0 {
                return;
            }
            let mut p = progress.lock().unwrap();
            // Others may still be measuring; only say so once waiting is all that's left.
            if !p.waiting && p.done + left == p.total {
                p.waiting = true;
                let _ = tx.send(Msg::Gain(p.clone()));
            }
            drop(p);
            thread::sleep(Duration::from_millis(400));
            continue;
        };
        let skip = !redo && Client::connect(addr).is_ok_and(|mut c| has_levels(&mut c, &job, root));
        let result = if skip { Ok(()) } else { measure(&job, root) };
        let mut p = progress.lock().unwrap();
        p.done += 1;
        p.waiting = false;
        p.skipped += skip as usize;
        if let Err(e) = result {
            p.failed.push(format!("{} ({e})", job.name));
        }
        let _ = tx.send(Msg::Gain(p.clone()));
    }
}

/// Whether every file already has the levels this job would write.
fn has_levels(c: &mut Client, job: &Job, root: &Path) -> bool {
    let wanted = if job.album { ["replaygain_album_gain", "r128_album_gain"] } else { ["replaygain_track_gain", "r128_track_gain"] };
    cue::real_files(root, &job.files).iter().all(|f| {
        c.run(&format!("readcomments {}", quote(f)))
            .is_ok_and(|p| p.iter().any(|(k, _)| wanted.contains(&k.to_lowercase().as_str())))
    })
}

fn measure(job: &Job, root: &Path) -> Result<(), String> {
    // Tracks from a cue sheet share one long file, and mpd takes their levels from that.
    let paths: Vec<PathBuf> = cue::real_files(root, &job.files).iter().map(|f| root.join(f)).collect();
    if let Some(p) = paths.iter().find(|p| !p.is_file()) {
        return Err(format!("{} isn't a file I can find", p.file_name().unwrap_or_default().to_string_lossy()));
    }
    let mut c = Command::new("rsgain");
    // Write tags; turn quiet music up only as far as it won't clip; Opus in the
    // form its standard gives, which is the one mpd expects.
    c.args(["custom", "-q", "-s", "i", "-c", "p", "-o", "s"]);
    if job.album || job.files.iter().any(|f| cue::split(f).is_some()) {
        c.arg("-a");
    }
    c.args(&paths).stdin(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            // Closing the terminal mustn't interrupt it in the middle of a file.
            libc::setsid();
            libc::nice(10);
            Ok(())
        });
    }
    let out = c.output().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => "rsgain isn't installed".to_string(),
        _ => e.to_string(),
    })?;
    if out.status.success() {
        return Ok(());
    }
    let why = |o: std::process::Output| reason(&String::from_utf8_lossy(&[o.stderr, o.stdout].concat()));
    if paths.len() > 1 {
        // rsgain doesn't say which file it was, so try them singly, without writing.
        for p in &paths {
            let test = Command::new("rsgain").args(["custom", "-q", "-s", "s"]).arg(p).stdin(Stdio::null()).output();
            if let Some(o) = test.ok().filter(|o| !o.status.success()) {
                return Err(format!("{}: {}", p.file_name().unwrap_or_default().to_string_lossy(), why(o)));
            }
        }
    }
    Err(why(out))
}

/// rsgain's own words, without the colours and the cross.
fn reason(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            plain.push(c);
        }
    }
    let line = plain.lines().map(|l| l.trim().trim_start_matches("[✘]").trim()).find(|l| !l.is_empty());
    line.unwrap_or("rsgain couldn't say why").to_string()
}

fn jobs(c: &mut Client, scope: &Scope) -> mpd::Result<Vec<Job>> {
    let artists = match scope {
        Scope::Track { file, title } => {
            return Ok(vec![Job { name: title.clone(), files: vec![file.clone()], album: false }]);
        }
        Scope::Album { artist, .. } | Scope::Artist(artist) => vec![artist.clone()],
        Scope::Library => {
            c.run("list albumartist")?.into_iter().filter(|(k, _)| k == "AlbumArtist").map(|(_, v)| v).collect()
        }
    };
    let mut out: Vec<Job> = Vec::new();
    for a in artists {
        let mut cmd = format!("find albumartist {}", quote(&a));
        if let Scope::Album { album, .. } = scope {
            cmd += &format!(" album {}", quote(album));
        }
        let from = out.len();
        for s in c.songs(&cmd)? {
            let album = !s.album.is_empty();
            match out[from..].iter_mut().find(|j| album && j.album && j.name == s.album) {
                Some(j) => j.files.push(s.file),
                // Loose tracks with no album have nothing to be level with.
                None => {
                    let name = if album { s.album.clone() } else { s.title_or_file().to_string() };
                    out.push(Job { name, files: vec![s.file], album });
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(files: &[&str]) -> Job {
        Job { name: files[0].into(), files: files.iter().map(|f| f.to_string()).collect(), album: true }
    }

    #[test]
    fn leaves_the_playing_album_until_last() {
        let mut q = VecDeque::from(vec![job(&["a1", "a2"]), job(&["b1"])]);
        let playing = ["a2".to_string()];
        assert_eq!(take(&mut q, &playing).unwrap().name, "b1");
        assert_eq!(take(&mut q, &playing), None);
        assert_eq!(q.len(), 1);
        assert_eq!(take(&mut q, &[]).unwrap().name, "a1");
    }

    #[test]
    fn explains_failures_plainly() {
        assert_eq!(reason("[\u{1b}[1;31m✘\u{1b}[0m] Could not find audio stream\nmore"), "Could not find audio stream");
        assert_eq!(reason(""), "rsgain couldn't say why");
    }

    #[test]
    fn sums_up() {
        let p = |done, skipped, failed: &[&str]| {
            Progress { total: 9, done, skipped, failed: failed.iter().map(|s| s.to_string()).collect(), ..Progress::default() }.summary()
        };
        assert_eq!(p(3, 0, &[]), "ReplayGain: measured 3");
        assert_eq!(p(3, 1, &["X (bad)"]), "ReplayGain: measured 1, and 1 already had levels. Couldn't do X (bad)");
        assert_eq!(p(2, 2, &[]), "ReplayGain: these already have their levels");
        assert_eq!(p(2, 0, &["X", "Y"]), "ReplayGain: nothing measured. Couldn't do 2, including X");
    }
}
