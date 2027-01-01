//! The tagging screen: find the release, check the changes, save them.

use crate::app::Hit;
use crate::list::List;
use crate::mb::{self, Query, Release, Summary};
use crate::tags::{self, Change, Song};
use crate::theme::Theme;
use crate::ui::{cut, fg, input, list, put, put_right, row, time, Row};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::Color;
use std::path::PathBuf;

/// Work for the app to do in the background.
pub enum Do {
    Nothing,
    Close,
    Search(Query),
    Fetch(String),
    Save(Vec<(Song, Vec<Change>)>),
}

pub enum Answer {
    Read(Vec<Song>, Vec<String>),
    Found(Result<Vec<Summary>, String>),
    Got(Box<Result<Release, String>>),
    Saving(usize),
    Saved { done: Vec<PathBuf>, failed: Vec<String> },
}

#[derive(PartialEq)]
enum Step {
    Busy(&'static str),
    Choose,
    Review,
    Saving(usize, usize),
}

pub struct Tagger {
    /// Tells this tagger's answers from those to one already closed.
    pub token: u64,
    artist: String,
    album: String,
    songs: Vec<Song>,
    step: Step,
    text: String,
    typing: bool,
    last: Option<Query>,
    found: Vec<Summary>,
    found_list: List,
    release: Release,
    matched: Vec<Option<usize>>,
    song_list: List,
    problem: Option<String>,
}

impl Tagger {
    pub fn new(token: u64, artist: String, album: String) -> Tagger {
        Tagger {
            token,
            text: format!("{artist} {album}").trim().to_string(),
            artist,
            album,
            songs: vec![],
            step: Step::Busy("Reading the files"),
            typing: false,
            last: None,
            found: vec![],
            found_list: List::default(),
            release: Release::default(),
            matched: vec![],
            song_list: List::default(),
            problem: None,
        }
    }

    /// The artist and album these files will be filed under.
    pub fn result(&self) -> (String, String) {
        (self.release.credit.name.clone(), self.release.summary.title.clone())
    }

    fn search(&mut self, q: Query) -> Do {
        self.step = Step::Busy("Asking MusicBrainz");
        self.last = Some(q.clone());
        Do::Search(q)
    }

    fn search_album(&mut self) -> Do {
        if self.album.is_empty() {
            self.step = Step::Choose;
            self.typing = true;
            return Do::Nothing;
        }
        self.search(Query::Album { artist: self.artist.clone(), album: self.album.clone() })
    }

    fn fetch(&mut self, id: String) -> Do {
        self.step = Step::Busy("Getting the release");
        Do::Fetch(id)
    }

    pub fn answer(&mut self, a: Answer) -> Do {
        match a {
            Answer::Read(songs, problems) => {
                self.problem = problems.into_iter().next();
                self.songs = songs;
                self.song_list.set_len(self.songs.len());
                if self.songs.is_empty() {
                    self.step = Step::Choose;
                    return Do::Nothing;
                }
                // Tagged before: go straight to that release, which may have been edited since.
                let id = self.songs[0].first("Release ID");
                if !id.is_empty() && self.songs.iter().all(|s| s.first("Release ID") == id) {
                    return self.fetch(id);
                }
                return self.search_album();
            }
            Answer::Found(Ok(mut found)) => {
                if found.is_empty() && matches!(self.last, Some(Query::Album { .. })) {
                    // The tags may be a little off. Try the words wherever they turn up.
                    return self.search(Query::Words(self.text.clone()));
                }
                let n = self.songs.len();
                found.sort_by_key(|f| f.tracks != n);
                self.found_list.restart(found.len());
                self.typing = found.is_empty();
                self.found = found;
                self.step = Step::Choose;
            }
            Answer::Found(Err(e)) => {
                self.problem = Some(e);
                self.step = Step::Choose;
            }
            Answer::Got(r) => match *r {
                Ok(r) => {
                    let clues: Vec<_> = self.songs.iter().map(Song::clues).collect();
                    self.matched = mb::pair(&clues, &r.tracks);
                    self.release = r;
                    self.step = Step::Review;
                }
                Err(e) => {
                    self.problem = Some(e);
                    if self.found.is_empty() && self.last.is_none() {
                        return self.search_album();
                    }
                    self.step = Step::Choose;
                }
            },
            Answer::Saving(n) => {
                if let Step::Saving(at, _) = &mut self.step {
                    *at = n;
                }
            }
            Answer::Saved { .. } => return Do::Close,
        }
        Do::Nothing
    }

    fn changes(&self, i: usize) -> Vec<Change> {
        let track = self.matched.get(i).copied().flatten().and_then(|t| self.release.tracks.get(t));
        track.map_or(vec![], |t| self.songs[i].changes(&self.release, t))
    }

    pub fn paste(&mut self, s: &str) -> Do {
        if self.step != Step::Choose {
            return Do::Nothing;
        }
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        if !matches!(Query::read(&s), Query::Words(_)) {
            // A link can only mean one thing.
            self.text = s;
            return self.submit();
        }
        if !self.typing {
            self.text.clear();
            self.typing = true;
        }
        self.text += &s;
        Do::Nothing
    }

    fn submit(&mut self) -> Do {
        if self.text.trim().is_empty() {
            return Do::Nothing;
        }
        self.typing = false;
        self.problem = None;
        match Query::read(&self.text) {
            Query::Release(id) => {
                self.last = Some(Query::Release(id.clone()));
                self.fetch(id)
            }
            q => self.search(q),
        }
    }

    pub fn key(&mut self, k: KeyEvent) -> Do {
        let esc = k.code == KeyCode::Esc || (k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL));
        match self.step {
            // Files are being written. It won't be long.
            Step::Saving(..) => return Do::Nothing,
            Step::Busy(_) => return if esc { Do::Close } else { Do::Nothing },
            _ => {}
        }
        if self.typing {
            match k.code {
                KeyCode::Enter => return self.submit(),
                _ if esc && self.found.is_empty() => return Do::Close,
                _ if esc => self.typing = false,
                KeyCode::Down if !self.found.is_empty() => self.typing = false,
                _ => {
                    crate::app::edit(&mut self.text, &k);
                }
            }
            return Do::Nothing;
        }
        if esc || k.code == KeyCode::Char('q') {
            return Do::Close;
        }
        let step = match k.code {
            KeyCode::Up | KeyCode::Char('k') => -1,
            KeyCode::Down | KeyCode::Char('j') => 1,
            KeyCode::PageUp => -10,
            KeyCode::PageDown => 10,
            _ => 0,
        };
        self.scroll(step);
        match (&self.step, k.code) {
            (Step::Choose, KeyCode::Enter) => return self.choose(),
            (Step::Choose, KeyCode::Char('/')) => self.typing = true,
            (Step::Review, KeyCode::Left | KeyCode::Char('h')) => self.rematch(false),
            (Step::Review, KeyCode::Right | KeyCode::Char('l')) => self.rematch(true),
            (Step::Review, KeyCode::Char('b') | KeyCode::Backspace) => {
                self.problem = None;
                if self.found.is_empty() {
                    return self.search_album();
                }
                self.step = Step::Choose;
            }
            (Step::Review, KeyCode::Enter) => return self.save(),
            _ => {}
        }
        Do::Nothing
    }

    fn choose(&mut self) -> Do {
        self.problem = None;
        match self.found_list.selected().map(|i| self.found[i].id.clone()) {
            Some(id) => self.fetch(id),
            None => Do::Nothing,
        }
    }

    pub fn click(&mut self, at: usize, double: bool) -> Do {
        match self.step {
            Step::Choose => {
                self.typing = false;
                self.found_list.go(at);
                if double {
                    return self.choose();
                }
            }
            Step::Review => self.song_list.go(at),
            _ => {}
        }
        Do::Nothing
    }

    pub fn scroll(&mut self, by: isize) {
        match self.step {
            Step::Choose => self.found_list.step(by),
            Step::Review => self.song_list.step(by),
            _ => {}
        }
    }

    /// Say the selected file is the next track along, or the one before, or none of them.
    fn rematch(&mut self, forward: bool) {
        let (Some(i), n) = (self.song_list.selected(), self.release.tracks.len()) else { return };
        // "None" sits between the last track and the first.
        let at = self.matched[i].unwrap_or(n);
        let to = if forward { (at + 1) % (n + 1) } else { (at + n) % (n + 1) };
        let to = (to < n).then_some(to);
        // Whichever file had that track takes this one's.
        if let Some(other) = to.and_then(|_| self.matched.iter().position(|m| *m == to)) {
            self.matched[other] = self.matched[i];
        }
        self.matched[i] = to;
    }

    fn save(&mut self) -> Do {
        let plan: Vec<_> =
            (0..self.songs.len()).map(|i| (self.songs[i].clone(), self.changes(i))).filter(|p| !p.1.is_empty()).collect();
        if plan.is_empty() {
            self.problem = Some("There's nothing to change".into());
            return Do::Nothing;
        }
        self.step = Step::Saving(0, plan.len());
        Do::Save(plan)
    }

    pub fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match self.step {
            Step::Busy(_) => &[("Esc", "cancel")],
            Step::Saving(..) => &[],
            Step::Choose if self.typing => {
                &[("Type", "words, a catalogue number or a MusicBrainz link"), ("Enter", "search"), ("Esc", "stop")]
            }
            Step::Choose => &[("↑↓", "choose"), ("Enter", "see the changes"), ("/", "search again"), ("Esc", "close")],
            Step::Review => {
                &[("Enter", "save"), ("↑↓", "file"), ("←→", "match to another track"), ("b", "other releases"), ("Esc", "close")]
            }
        }
    }

    pub fn draw(&mut self, area: Rect, buf: &mut Buffer, t: &Theme, hits: &mut Vec<(Rect, Hit)>) -> Option<Position> {
        if area.height < 6 || area.width < 24 {
            return None;
        }
        if let Some(p) = &self.problem {
            put(buf, area.x + 1, area.bottom() - 1, area.width as usize - 2, p, fg(t.warning));
        }
        let area = Rect { height: area.height - 1, ..area };
        let wait = match &self.step {
            Step::Busy(s) => format!("{s}…"),
            Step::Saving(n, of) => format!("Saving {n} of {of}…"),
            Step::Choose => return self.draw_choose(area, buf, t, hits),
            Step::Review => {
                self.draw_review(area, buf, t, hits);
                return None;
            }
        };
        put(buf, area.x + 2, area.y + 1, area.width as usize - 3, &wait, fg(t.text));
        None
    }

    fn draw_choose(&mut self, area: Rect, buf: &mut Buffer, t: &Theme, hits: &mut Vec<(Rect, Hit)>) -> Option<Position> {
        let cursor = input(buf, row(area, 0), "Search: ", &self.text, t);
        let n = self.songs.len();
        let files = format!("{n} {}", if n == 1 { "file" } else { "files" });
        put_right(buf, Rect { width: area.width - 1, ..row(area, 0) }, &files, fg(t.dim));
        let body = Rect { y: area.y + 2, height: area.height.saturating_sub(5), ..area };
        if self.found.is_empty() {
            if n == 0 {
                put(buf, body.x + 2, body.y, body.width as usize - 3, "There are no files here I can tag", fg(t.dim));
            } else if self.last.is_some() && self.problem.is_none() {
                put(buf, body.x + 2, body.y, body.width as usize - 3, "Nothing found", fg(t.dim));
            }
            return self.typing.then_some(cursor);
        }
        let found = &self.found;
        let details: Vec<String> = found.iter().map(Summary::details).collect();
        let w = (area.width as usize).saturating_sub(18);
        let mut rows = Vec::new();
        list(&mut rows, &mut self.found_list, body, buf, t, 0, !self.typing, |i| {
            let f = &found[i];
            // The right number of tracks is the best sign of the right release.
            let c = if f.tracks == n { t.text } else { t.dim };
            Row {
                cells: vec![(f.title.as_str(), w * 3 / 10, c), (f.artist.as_str(), w * 2 / 10, t.dim), (details[i].as_str(), w / 2, c)],
                right: format!("{} tracks", f.tracks),
                bold: false,
            }
        });
        hits.extend(as_overlay(rows));
        // In full for the chosen one, since pressings often differ only at the end of the line.
        if let Some(f) = self.found_list.selected().map(|i| &self.found[i]) {
            let (y, wide) = (area.bottom() - 2, area.width as usize - 2);
            put(buf, area.x + 1, y, wide, &format!("{} by {}", f.title, f.artist), fg(t.accent));
            let barcode = if f.barcode.is_empty() { String::new() } else { format!(" · barcode {}", f.barcode) };
            put(buf, area.x + 1, y + 1, wide, &format!("{}{barcode}", f.details()), fg(t.text));
        }
        self.typing.then_some(cursor)
    }

    fn draw_review(&mut self, area: Rect, buf: &mut Buffer, t: &Theme, hits: &mut Vec<(Rect, Hit)>) {
        let s = &self.release.summary;
        let wide = area.width as usize - 2;
        put(buf, area.x + 1, area.y, wide, &format!("{} by {}", s.title, s.artist), fg(t.accent));
        put(buf, area.x + 1, area.y + 1, wide, &s.details(), fg(t.dim));
        let lost = self.matched.iter().filter(|m| m.is_none()).count();
        let spare = self.release.tracks.len() - (self.matched.len() - lost);
        let mut notes = Vec::new();
        match lost {
            0 => {}
            1 => notes.push("1 of your files has no match, and will be left alone".to_string()),
            n => notes.push(format!("{n} of your files have no match, and will be left alone")),
        }
        match spare {
            0 => {}
            1 => notes.push("1 track on this release has no file".to_string()),
            n => notes.push(format!("{n} tracks on this release have no file")),
        }
        put(buf, area.x + 1, area.y + 2, wide, &notes.join(" · "), fg(t.warning));
        let body = Rect { y: area.y + 4, height: area.height.saturating_sub(4), ..area };
        // Side by side if there's room, otherwise one above the other.
        let (left, right) = if area.width >= 100 {
            let w = area.width / 2;
            (Rect { width: w, ..body }, Rect { x: body.x + w + 1, width: area.width - w - 1, ..body })
        } else {
            let h = (self.songs.len() as u16).min(body.height / 2);
            (Rect { height: h, ..body }, Rect { y: body.y + h + 1, height: body.height.saturating_sub(h + 1), ..body })
        };
        let names: Vec<String> = self.songs.iter().map(Song::file_name).collect();
        let several = self.release.discs > 1;
        let track = |m: &Option<usize>| match m.and_then(|m| self.release.tracks.get(m)) {
            Some(t) if several => format!("{}-{} {}", t.disc, t.number, t.title),
            Some(t) => format!("{} {}", t.number, t.title),
            None => "no match".into(),
        };
        let tracks: Vec<String> = self.matched.iter().map(track).collect();
        let counts: Vec<usize> = (0..self.songs.len()).map(|i| self.changes(i).len()).collect();
        let matched = &self.matched;
        let half = (left.width as usize).saturating_sub(10) / 2;
        let mut rows = Vec::new();
        list(&mut rows, &mut self.song_list, left, buf, t, 0, true, |i| Row {
            cells: vec![(names[i].as_str(), half, t.dim), (tracks[i].as_str(), half, if matched[i].is_some() { t.text } else { t.warning })],
            right: if counts[i] == 0 { "–".into() } else { counts[i].to_string() },
            bold: false,
        });
        hits.extend(as_overlay(rows));
        if let Some(i) = self.song_list.selected() {
            self.draw_changes(i, right, buf, t);
        }
    }

    fn draw_changes(&self, i: usize, area: Rect, buf: &mut Buffer, t: &Theme) {
        let mut y = area.y;
        let mut line = |parts: &[(&str, Color)]| {
            if y < area.bottom() {
                let mut x = area.x + 1;
                for (s, c) in parts {
                    x += put(buf, x, y, area.right().saturating_sub(x) as usize, s, fg(*c));
                }
                y += 1;
            }
        };
        let Some(track) = self.matched[i].and_then(|m| self.release.tracks.get(m)) else {
            return line(&[("This file will be left alone", t.dim)]);
        };
        let theirs = track.seconds.map_or("unknown".into(), time);
        let apart = track.seconds.is_some_and(|s| (s - self.songs[i].seconds).abs() > 15.0);
        let lengths = format!("Length: yours {}, theirs {theirs}", time(self.songs[i].seconds));
        line(&[(&lengths, if apart { t.warning } else { t.dim })]);
        let changes = self.changes(i);
        if changes.is_empty() {
            return line(&[("Already matches MusicBrainz", t.playing)]);
        }
        let (ids, plain): (Vec<_>, Vec<_>) = changes.iter().partition(|c| tags::is_id(c.name));
        let room = (area.height as usize).saturating_sub(2);
        let over = plain.len() > room;
        let show = if over { room.saturating_sub(1) } else { plain.len() };
        for c in &plain[..show] {
            let (old, new) = (c.old.join("; "), c.new.join("; "));
            let name = format!("{:<18}", c.name);
            if old.is_empty() {
                line(&[(&name, t.dim), (&new, t.playing)]);
            } else {
                let half = (area.width as usize).saturating_sub(23) / 2;
                line(&[(&name, t.dim), (&cut(&old, half), t.text), (" → ", t.dim), (&new, t.playing)]);
            }
        }
        if over {
            line(&[(&format!("and {} more", plain.len() - show), t.dim)]);
        }
        if !ids.is_empty() {
            line(&[(&format!("{:<18}{} updated", "MusicBrainz IDs", ids.len()), t.dim)]);
        }
    }
}

fn as_overlay(rows: Vec<(Rect, Hit)>) -> impl Iterator<Item = (Rect, Hit)> {
    rows.into_iter().map(|(r, h)| (r, if let Hit::Row(_, n) = h { Hit::OverlayRow(n) } else { h }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mb::Track;

    fn press(t: &mut Tagger, c: KeyCode) -> Do {
        t.key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn reviewing() -> Tagger {
        let mut t = Tagger::new(1, "A".into(), "B".into());
        assert!(matches!(t.answer(Answer::Read(vec![Song::default(), Song::default()], vec![])), Do::Search(Query::Album { .. })));
        let track = |n: u32| Track { title: format!("Track number {n}"), position: n, disc: 1, seconds: Some(0.0), ..Track::default() };
        t.answer(Answer::Got(Box::new(Ok(Release { tracks: vec![track(1), track(2), track(3)], ..Release::default() }))));
        t.matched = vec![Some(0), Some(1)];
        t
    }

    #[test]
    fn rematching_swaps_and_can_leave_a_file_out() {
        let mut t = reviewing();
        press(&mut t, KeyCode::Right);
        assert_eq!(t.matched, [Some(1), Some(0)]);
        press(&mut t, KeyCode::Right);
        press(&mut t, KeyCode::Right);
        assert_eq!(t.matched, [None, Some(0)]);
        press(&mut t, KeyCode::Left);
        assert_eq!(t.matched, [Some(2), Some(0)]);
    }

    #[test]
    fn nothing_is_saved_without_enter_and_nothing_interrupts_saving() {
        let mut t = reviewing();
        assert!(matches!(press(&mut t, KeyCode::Char('x')), Do::Nothing));
        let Do::Save(plan) = press(&mut t, KeyCode::Enter) else { panic!() };
        assert_eq!(plan.len(), 2);
        assert!(matches!(press(&mut t, KeyCode::Esc), Do::Nothing));
        assert!(t.step == Step::Saving(0, 2));
    }

    #[test]
    fn a_pasted_link_goes_straight_to_the_release() {
        let mut t = reviewing();
        t.answer(Answer::Found(Ok(vec![Summary::default()])));
        let id = "b84ee12a-09ef-421b-82de-0441a926375b";
        assert!(matches!(t.paste(&format!("https://musicbrainz.org/release/{id}\n")), Do::Fetch(i) if i == id));
    }

    #[test]
    fn a_failed_search_by_name_tries_the_words() {
        let mut t = Tagger::new(1, "A".into(), "B".into());
        t.answer(Answer::Read(vec![Song::default()], vec![]));
        assert!(matches!(t.answer(Answer::Found(Ok(vec![]))), Do::Search(Query::Words(w)) if w == "A B"));
        assert!(matches!(t.answer(Answer::Found(Ok(vec![]))), Do::Nothing));
        assert!(t.typing);
    }

    #[test]
    fn draws_at_every_size_and_stage() {
        let theme = Theme::default();
        for stage in 0..4 {
            let mut t = reviewing();
            match stage {
                0 => t.step = Step::Busy("x"),
                1 => {
                    t.answer(Answer::Found(Ok(vec![Summary { title: "日本語 é".into(), tracks: 2, ..Summary::default() }; 30])));
                }
                2 => t.matched = vec![None, Some(0)],
                _ => {}
            }
            t.problem = Some("trouble".into());
            for w in [1, 23, 24, 40, 99, 100, 160] {
                for h in [1, 5, 6, 8, 12, 40] {
                    let area = Rect::new(0, 0, w, h);
                    t.draw(area, &mut Buffer::empty(area), &theme, &mut vec![]);
                }
            }
        }
    }
}
