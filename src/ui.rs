//! Drawing. Also notes where things are, so the mouse can find them.

use crate::app::{App, Sure, Hit, Overlay, Screen, SCREENS};
use crate::config;
use crate::keys::{self, Action};
use crate::list::List;
use crate::mpd::{Playing, Song};
use crate::random::KINDS;
use crate::theme::{self, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn time(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Cut to a width in columns, ending in … if anything was lost.
pub fn cut(s: &str, width: usize) -> String {
    let clean: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if clean.width() <= width {
        return clean;
    }
    let mut out = String::new();
    let mut used = 0;
    for c in clean.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        used += w;
        out.push(c);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

/// Write text in at most `width` columns. Returns how many it took.
pub fn put(buf: &mut Buffer, x: u16, y: u16, width: usize, text: &str, style: Style) -> u16 {
    let a = buf.area;
    if y < a.y || y >= a.bottom() || x < a.x || x >= a.right() {
        return 0;
    }
    let width = width.min((a.right() - x) as usize);
    let t = cut(text, width);
    buf.set_stringn(x, y, &t, width, style);
    t.width() as u16
}

pub fn put_right(buf: &mut Buffer, area: Rect, text: &str, style: Style) -> u16 {
    let w = (text.width() as u16).min(area.width);
    put(buf, area.right() - w, area.y, w as usize, text, style)
}

pub fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

pub fn row(area: Rect, i: u16) -> Rect {
    Rect { y: area.y + i, height: 1, ..area }
}

/// Draw everything. Returns where the text cursor belongs, if anywhere.
pub fn draw(app: &mut App, area: Rect, buf: &mut Buffer) -> Option<Position> {
    app.hits.clear();
    let t = app.theme.clone();
    buf.set_style(area, Style::new().fg(t.text).bg(t.background));
    if area.width < 20 || area.height < 6 {
        put(buf, area.x, area.y, area.width as usize, "Too small", fg(t.dim));
        return None;
    }
    if app.bare() {
        visualiser(app, area, buf, &t);
        return None;
    }
    tabs(app, row(area, 0), buf, &t);
    let foot = 3;
    let mut main = Rect { y: area.y + 1, height: area.height - 1 - foot, ..area };
    if app.strip && app.screen != Screen::Visualiser && main.height >= 12 {
        let h = (main.height / 3).clamp(4, 12);
        let strip = Rect { y: main.bottom() - h, height: h, ..main };
        main.height -= h;
        visualiser(app, strip, buf, &t);
    }
    let mut cursor = None;
    if app.down.is_some() && app.screen != Screen::Visualiser {
        offline(app, main, buf, &t);
    } else {
        match app.screen {
            Screen::Queue => cursor = queue(app, main, buf, &t),
            Screen::Library => cursor = library(app, main, buf, &t),
            Screen::Search => cursor = search(app, main, buf, &t),
            Screen::Playlists => cursor = playlists(app, main, buf, &t),
            Screen::Visualiser => visualiser(app, main, buf, &t),
            Screen::Radio => cursor = radio(app, main, buf, &t),
        }
    }
    let y = area.height - foot;
    now_playing(app, row(area, y), buf, &t);
    progress(app, row(area, y + 1), buf, &t);
    hints(app, row(area, y + 2), buf, &t);
    if app.overlay.is_some() {
        cursor = overlay(app, area, buf, &t);
    }
    cursor
}

fn tabs(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) {
    let mut x = area.x + 1;
    let s = &app.status;
    let mut flags: Vec<String> = [(s.repeat, "repeat"), (s.random, "shuffle"), (s.single, "single"), (s.consume, "consume")]
        .iter()
        .filter(|f| f.0)
        .map(|f| f.1.to_string())
        .collect();
    if let Some(g) = &app.gain {
        flags.insert(0, g.label());
    }
    if let Some(v) = s.volume {
        flags.push(format!("{v}%"));
    }
    let full: usize = SCREENS.iter().map(|s| s.1.len() + 5).sum();
    let short = full > area.width as usize;
    for (i, (screen, name, _)) in SCREENS.iter().enumerate() {
        let on = app.screen == *screen;
        let key = app.keys.keys([Action::ToQueue, Action::ToLibrary, Action::ToSearch, Action::ToPlaylists, Action::ToVisualiser, Action::ToRadio][i]);
        let key = key.first().map(|k| k.to_string()).unwrap_or_default();
        // On a narrow screen only the current tab keeps its name.
        let text = if short && !on { format!(" {key} ") } else { format!(" {key} {name} ") };
        let style = if on { fg(t.selection_text).bg(t.selection).add_modifier(Modifier::BOLD) } else { fg(t.dim) };
        let w = put(buf, x, area.y, area.right().saturating_sub(x) as usize, &text, style);
        if !on && w > 0 {
            put(buf, x + 1, area.y, key.width(), &key, fg(t.accent));
        }
        app.hits.push((Rect { x, y: area.y, width: w, height: 1 }, Hit::Tab(*screen)));
        x += w + 1;
    }
    let text = format!("{} ", flags.join(" · "));
    if x + text.width() as u16 <= area.right() {
        let w = put_right(buf, area, &text, fg(t.dim));
        app.hits.push((Rect { x: area.right() - w, width: w, ..area }, Hit::Sound));
    }
}

fn now_playing(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) {
    app.hits.push((area, Hit::Sound));
    let (label, attention) = app.lastfm_label();
    let mut right = area.right().saturating_sub(1);
    if (label.width() + 14) * 2 < area.width as usize || attention {
        let w = (label.width() as u16).min(area.width / 2);
        right -= w;
        put(buf, right, area.y, w as usize, &label, fg(if attention { t.warning } else { t.dim }));
    }
    if app.loved == Some(true) {
        right -= 2;
        put(buf, right, area.y, 1, "♥", fg(t.love));
    }
    let mut x = area.x + 1;
    let (mark, color) = match app.status.state {
        Playing::Play => ("▶", t.playing),
        Playing::Pause => ("⏸", t.warning),
        Playing::Stop => ("■", t.dim),
    };
    put(buf, x, area.y, 1, mark, fg(color));
    x += 2;
    let mut room = |text: &str, style: Style, x: &mut u16| {
        *x += put(buf, *x, area.y, right.saturating_sub(*x + 1) as usize, text, style);
    };
    let Some(s) = &app.song else {
        let text = if app.down.is_some() { "Not connected to mpd" } else { "Nothing playing" };
        return room(text, fg(t.dim), &mut x);
    };
    room(s.title_or_file(), fg(t.text).add_modifier(Modifier::BOLD), &mut x);
    for (sep, part) in [("  ", s.artist()), (" · ", s.album.clone())] {
        if !part.is_empty() {
            room(sep, fg(t.dim), &mut x);
            room(&part, fg(t.dim), &mut x);
        }
    }
}

fn progress(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) {
    let e = app.elapsed();
    let text = match (app.status.duration, app.status.state) {
        (_, Playing::Stop) => String::new(),
        (Some(d), _) => format!("{} / {}", time(e), time(d)),
        (None, _) => time(e),
    };
    let w = put_right(buf, Rect { width: area.width - 1, ..area }, &text, fg(t.dim));
    let bar = Rect { x: area.x + 1, width: area.width.saturating_sub(w + 2 + (w > 0) as u16), ..area };
    let part = app.status.duration.filter(|d| *d > 0.0).map_or(0.0, |d| e / d);
    let halves = (part * bar.width as f64 * 2.0) as u16;
    for i in 0..bar.width {
        let (ch, c) = match halves.saturating_sub(i * 2) {
            0 => ('─', t.border),
            1 => ('╸', t.progress),
            _ => ('━', t.progress),
        };
        buf[(bar.x + i, bar.y)].set_char(ch).set_fg(c);
    }
    if app.status.duration.is_some() {
        app.hits.push((bar, Hit::Seek));
    }
}

fn hints(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) {
    if let Some(f) = &app.flash {
        put(buf, area.x + 1, area.y, area.width as usize - 2, &f.text, fg(if f.warning { t.warning } else { t.accent }));
        return;
    }
    let mut items: Vec<(String, &str, Option<Action>)> = Vec::new();
    let fixed: &[(&str, &str)] = if let Some(o) = &app.overlay {
        match o {
            Overlay::Menu { .. } => &[("Type", "to search"), ("↑↓", "choose"), ("Enter", "do it"), ("Esc", "close")],
            Overlay::Themes { .. } => &[("↑↓", "try"), ("Enter", "keep"), ("e", "make your own copy"), ("Esc", "go back")],
            Overlay::Tagger(g) => g.hints(),
            Overlay::Prompt { .. } => &[("Enter", "save"), ("Esc", "cancel")],
            Overlay::Confirm { sure: Sure::Measure(_), .. } => {
                &[("y", "yes"), ("r", "yes, and redo any that have levels"), ("n", "no")]
            }
            Overlay::Confirm { .. } => &[("y", "yes"), ("n", "no")],
            Overlay::Random { .. } => &[("↑↓", "choose"), ("0-9", "how many"), ("Enter", "add to the queue"), ("Esc", "cancel")],
        }
    } else if app.screen == Screen::Search && app.search.typing {
        &[("Type", "to search"), ("↓", "go to the results"), ("Tab", "next screen")]
    } else if app.filter.typing {
        &[("Type", "to filter"), ("↑↓", "choose"), ("Enter", "open"), ("Esc", "clear")]
    } else {
        &[]
    };
    items.extend(fixed.iter().map(|(k, w)| (k.to_string(), *w, None)));
    if items.is_empty() {
        for a in keys::hints(app.screen.bit()) {
            let Some(k) = app.keys.keys(*a).first() else { continue };
            let word = match a {
                Action::PlayPause if app.status.state != Playing::Play => "play",
                Action::Open if opens(app) => "open",
                Action::Filter if app.screen == Screen::Search => "search",
                _ => a.short(),
            };
            items.push((k.to_string(), word, Some(*a)));
        }
    }
    let mut x = area.x + 1;
    for (key, word, action) in items {
        let w = (key.width() + 1 + word.width()) as u16;
        // Show whole hints only: half a hint is no help.
        if x + w >= area.right() {
            break;
        }
        let k = put(buf, x, area.y, w as usize, &key, fg(t.accent).add_modifier(Modifier::BOLD));
        put(buf, x + k + 1, area.y, w as usize, word, fg(t.dim));
        if let Some(a) = action {
            app.hits.push((Rect { x, y: area.y, width: w, height: 1 }, Hit::Hint(a)));
        }
        x += w + 3;
    }
}

/// Whether Enter opens something here rather than playing it.
fn opens(app: &App) -> bool {
    match app.screen {
        Screen::Library => app.library.column < 2,
        Screen::Playlists => app.playlists.column == 0,
        _ => false,
    }
}

/// A line saying why the list is empty and what to do.
fn empty(buf: &mut Buffer, area: Rect, lines: &[&str], t: &Theme) {
    let top = area.y + (area.height.saturating_sub(lines.len() as u16)) / 3;
    for (i, l) in lines.iter().enumerate() {
        let w = (l.width() as u16).min(area.width);
        let style = if i == 0 { fg(t.text) } else { fg(t.dim) };
        if top + (i as u16) < area.bottom() {
            put(buf, area.x + (area.width - w) / 2, top + i as u16, w as usize, l, style);
        }
    }
}

fn offline(app: &App, area: Rect, buf: &mut Buffer, t: &Theme) {
    let line = format!("Can't reach mpd at {}", app.addr);
    let why = app.down.clone().unwrap_or_default();
    empty(buf, area, &[&line, &why, "", "To start it: systemctl --user start mpd", "I'll connect as soon as it answers."], t);
}

pub struct Row<'a> {
    /// Drawn from the left; widths are chosen by the caller.
    pub cells: Vec<(&'a str, usize, Color)>,
    pub right: String,
    pub bold: bool,
}

/// The common list: selection, scrolling, mouse.
pub fn list<'a>(
    app_hits: &mut Vec<(Rect, Hit)>,
    l: &mut List,
    area: Rect,
    buf: &mut Buffer,
    t: &Theme,
    column: usize,
    focused: bool,
    make: impl Fn(usize) -> Row<'a>,
) {
    l.fit(area.height as usize);
    for y in 0..area.height {
        let at = l.top + y as usize;
        let Some(i) = l.index(at) else { break };
        let r = row(area, y);
        let item = make(i);
        let here = at == l.row();
        if here {
            buf.set_style(r, Style::new().bg(t.selection));
        }
        let paint = |c: Color| {
            let c = if here && focused { t.selection_text } else { c };
            let s = fg(c);
            if item.bold || (here && focused) { s.add_modifier(Modifier::BOLD) } else { s }
        };
        let rw = item.right.width() as u16;
        let end = if rw > 0 && rw + 8 < r.width {
            put(buf, r.right() - rw - 1, r.y, rw as usize, &item.right, paint(t.dim));
            r.right() - rw - 2
        } else {
            r.right()
        };
        let mut x = r.x + 1;
        for (text, w, c) in &item.cells {
            let w = (*w).min(end.saturating_sub(x) as usize);
            put(buf, x, r.y, w, text, paint(*c));
            x += w as u16 + 2;
            if x >= end {
                break;
            }
        }
        app_hits.push((r, Hit::Row(column, at)));
    }
    // Where you are in a long list.
    if l.count() > area.height as usize && area.height > 2 {
        let h = area.height as usize;
        let size = (h * h / l.count()).max(1);
        let from = l.top * (h - size) / (l.count() - h).max(1);
        for y in 0..size {
            let p = (area.right() - 1, area.y + (from + y) as u16);
            buf[p].set_char('▐').set_fg(t.border);
        }
    }
}

/// Title, artist and album, sharing the width; less important ones go first when it's narrow.
fn columns(width: usize) -> (usize, usize, usize) {
    let w = width.saturating_sub(12);
    if width >= 90 {
        (w * 4 / 10, w * 3 / 10, w * 3 / 10 - 4)
    } else if width >= 50 {
        (w * 6 / 10, w * 4 / 10 - 2, 0)
    } else {
        (w, 0, 0)
    }
}

fn song_row<'a>(s: &'a Song, artist: &'a str, playing: bool, width: usize, t: &Theme) -> Row<'a> {
    let (a, b, c) = columns(width);
    let main = if playing { t.playing } else { t.text };
    let mut cells = vec![(if playing { "▶" } else { " " }, 1, t.playing), (s.title_or_file(), a, main)];
    if b > 0 {
        cells.push((artist, b, if playing { t.playing } else { t.dim }));
    }
    if c > 0 {
        cells.push((&s.album, c, t.dim));
    }
    Row { cells, right: s.duration.map(time).unwrap_or_default(), bold: playing }
}

/// The filter box, when there is one. Returns what's left for the list, and the cursor.
fn filter_line(app: &App, area: Rect, buf: &mut Buffer, t: &Theme, count: usize) -> (Rect, Option<Position>) {
    if !app.filter.typing && app.filter.text.is_empty() {
        return (area, None);
    }
    let cursor = input(buf, row(area, 0), "Filter: ", &app.filter.text, t);
    put_right(buf, Rect { width: area.width - 1, ..row(area, 0) }, &format!("{count} found"), fg(t.dim));
    (Rect { y: area.y + 1, height: area.height - 1, ..area }, app.filter.typing.then_some(cursor))
}

/// A one-line text box showing the end of long text.
pub fn input(buf: &mut Buffer, area: Rect, label: &str, text: &str, t: &Theme) -> Position {
    let w = put(buf, area.x + 1, area.y, area.width as usize, label, fg(t.accent));
    let room = (area.width as usize).saturating_sub(w as usize + 14).max(4);
    let mut shown = text;
    while shown.width() > room {
        let mut c = shown.chars();
        c.next();
        shown = c.as_str();
    }
    let x = area.x + 1 + w;
    let n = put(buf, x, area.y, room, shown, fg(t.text));
    Position { x: (x + n).min(area.right() - 1), y: area.y }
}

fn queue(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Option<Position> {
    if app.queue.is_empty() {
        let go = format!("Press {} for the library or {} to search.", app.keys.key_text(Action::ToLibrary), app.keys.key_text(Action::ToSearch));
        let lucky = format!("Or press {} to add something random.", app.keys.key_text(Action::Random));
        empty(buf, area, &["The queue is empty", &go, &lucky], t);
        return None;
    }
    let area = cover(app, area, buf, t);
    let (area, cursor) = filter_line(app, area, buf, t, app.queue_list.count());
    let playing = app.status.song_id;
    let q = &app.queue;
    list(&mut app.hits, &mut app.queue_list, area, buf, t, 0, true, |i| {
        let on = playing.is_some() && q[i].id == playing;
        song_row(&q[i], artist_of(&q[i]), on, area.width as usize, t)
    });
    cursor
}

/// The playing album's cover down the right-hand side. Returns the room left for the list.
fn cover(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Rect {
    let Some(s) = app.song.as_ref().filter(|_| app.show_cover) else { return area };
    // The list matters more: below this there isn't room for both.
    if area.width < 76 || area.height < 11 {
        return area;
    }
    let shape = crate::cover::cell_shape();
    // As big as fits in two fifths of the width, leaving three lines for the caption.
    let most = area.width * 2 / 5 - 3;
    let h = (area.height - 4).min((most as f32 / shape) as u16);
    let w = ((h as f32 * shape).round() as u16).min(most);
    let pane = Rect { x: area.right() - w - 3, width: w + 3, ..area };
    for y in pane.y..pane.bottom() {
        buf[(pane.x, y)].set_char('│').set_fg(t.border);
    }
    let square = Rect { x: pane.x + 2, y: pane.y + 1, width: w, height: h };
    if s.is_stream() || !app.cover.draw(square, buf) {
        buf.set_style(square, Style::new().bg(t.selection));
        let text = if s.is_stream() { "♪  radio" } else { "♪ no cover" };
        put(buf, square.x + w.saturating_sub(10) / 2, square.y + h / 2, w as usize, text, fg(t.dim).bg(t.selection));
    }
    let year: String = s.date.chars().take(4).collect();
    let mut album = if s.is_stream() { s.name.clone() } else { s.album.clone() };
    if !album.is_empty() && !year.is_empty() {
        album += &format!(" · {year}");
    }
    let artist = if s.is_stream() { s.title.clone() } else if s.album_artist.is_empty() { s.artist() } else { s.album_artist.clone() };
    for (i, (text, c)) in [(album, t.text), (artist, t.dim)].iter().enumerate() {
        let y = square.bottom() + 1 + i as u16;
        if y < pane.bottom() {
            put(buf, square.x, y, w as usize, text, fg(*c));
        }
    }
    Rect { width: area.width - pane.width, ..area }
}

fn artist_of(s: &Song) -> &str {
    s.first_artist()
}

fn split(area: Rect, shares: &[u16]) -> Vec<Rect> {
    let total: u16 = shares.iter().sum();
    let mut x = area.x;
    let mut out = Vec::new();
    for (i, s) in shares.iter().enumerate() {
        let end = if i + 1 == shares.len() { area.right() } else { x + (area.width as u32 * *s as u32 / total as u32) as u16 };
        out.push(Rect { x, width: end - x, ..area });
        x = end;
    }
    out
}

/// Side-by-side columns, or just the current one where there's no room.
fn panes(area: Rect, shares: &[u16], focus: usize, buf: &mut Buffer, t: &Theme) -> Vec<Option<Rect>> {
    if area.width < 26 * shares.len() as u16 {
        return (0..shares.len()).map(|i| (i == focus).then_some(area)).collect();
    }
    let mut out = split(area, shares);
    for r in out.iter_mut().skip(1) {
        for y in r.y..r.bottom() {
            buf[(r.x, y)].set_char('│').set_fg(t.border);
        }
        r.x += 1;
        r.width -= 1;
    }
    out.into_iter().map(Some).collect()
}

fn plain_row<'a>(s: &'a str, width: u16, t: &Theme) -> Row<'a> {
    Row { cells: vec![(s, width as usize, t.text)], right: String::new(), bold: false }
}

fn track_row<'a>(s: &'a Song, playing: bool, width: u16, t: &Theme) -> Row<'a> {
    let c = if playing { t.playing } else { t.text };
    Row { cells: vec![(&s.track, 2, t.dim), (s.title_or_file(), width as usize, c)], right: s.duration.map(time).unwrap_or_default(), bold: playing }
}

fn library(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Option<Position> {
    if app.library.artists.is_empty() {
        let look = format!("If you've just added some, press {} to look for it.", app.keys.key_text(Action::Update));
        empty(buf, area, &["mpd hasn't found any music yet", &look], t);
        return None;
    }
    let focus = app.library.column;
    let count = app.library.lists[focus].count();
    let (area, cursor) = filter_line(app, area, buf, t, count);
    let r = panes(area, &[3, 3, 4], focus, buf, t);
    let current = app.song.as_ref().map(|s| s.file.clone());
    let l = &mut app.library;
    let [a, b, c] = &mut l.lists;
    if let Some(r) = r[0] {
        let names = &l.artists;
        list(&mut app.hits, a, r, buf, t, 0, focus == 0, |i| plain_row(if names[i].is_empty() { "(no artist)" } else { &names[i] }, r.width, t));
    }
    if let Some(r) = r[1] {
        let names = &l.albums;
        list(&mut app.hits, b, r, buf, t, 1, focus == 1, |i| plain_row(if names[i].is_empty() { "(no album)" } else { &names[i] }, r.width, t));
    }
    if let Some(r) = r[2] {
        let songs = &l.tracks;
        list(&mut app.hits, c, r, buf, t, 2, focus == 2, |i| track_row(&songs[i], current.as_ref() == Some(&songs[i].file), r.width, t));
    }
    cursor
}

fn playlists(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Option<Position> {
    if app.playlists.names.is_empty() {
        let how = format!("In the queue, press {} to save it as one.", app.keys.key_text(Action::SaveQueue));
        empty(buf, area, &["No playlists yet", &how], t);
        return None;
    }
    let focus = app.playlists.column;
    let count = app.playlists.lists[focus].count();
    let (area, cursor) = filter_line(app, area, buf, t, count);
    let r = panes(area, &[3, 7], focus, buf, t);
    let current = app.song.as_ref().map(|s| s.file.clone());
    let l = &mut app.playlists;
    let [a, b] = &mut l.lists;
    if let Some(r) = r[0] {
        let names = &l.names;
        list(&mut app.hits, a, r, buf, t, 0, focus == 0, |i| plain_row(&names[i], r.width, t));
    }
    if let Some(r) = r[1] {
        let songs = &l.tracks;
        list(&mut app.hits, b, r, buf, t, 1, focus == 1, |i| {
            song_row(&songs[i], artist_of(&songs[i]), current.as_ref() == Some(&songs[i].file), r.width as usize, t)
        });
    }
    cursor
}

fn radio(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Option<Position> {
    let place = format!("Add or change stations in {}", config::tilde(&crate::radio::file()));
    if app.radio.stations.is_empty() {
        empty(buf, area, &["There are no stations in your list", &place], t);
        return None;
    }
    let (mut area, cursor) = filter_line(app, area, buf, t, app.radio.list.count());
    if area.height > 6 {
        area.height -= 2;
        put(buf, area.x + 4, area.bottom() + 1, area.width as usize - 4, &place, fg(t.dim));
    }
    let on = app.song.as_ref().filter(|s| s.is_stream() && app.status.state != Playing::Stop).map(|s| s.name.clone());
    let stations = &app.radio.stations;
    let half = (area.width as usize).saturating_sub(8) / 2;
    list(&mut app.hits, &mut app.radio.list, area, buf, t, 0, true, |i| {
        let s = &stations[i];
        let playing = on.as_ref() == Some(&s.name);
        let c = if playing { t.playing } else { t.text };
        let cells = vec![(if playing { "▶" } else { " " }, 1, t.playing), (s.name.as_str(), half, c), (s.group.as_str(), half, t.dim)];
        Row { cells, right: String::new(), bold: playing }
    });
    cursor
}

fn search(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Option<Position> {
    let cursor = input(buf, row(area, 0), "Search: ", &app.search.text, t);
    app.hits.push((row(area, 0), Hit::Input));
    let rest = Rect { y: area.y + 1, height: area.height - 1, ..area };
    if app.search.results.is_empty() {
        if app.search.text.trim().is_empty() {
            empty(buf, rest, &["Search your whole library", "Any words from the title, artist or album, in any order."], t);
        } else {
            empty(buf, rest, &["Nothing found"], t);
        }
    } else {
        let n = app.search.results.len();
        let text = if n >= 500 { "first 500".into() } else { format!("{n} found") };
        put_right(buf, Rect { width: area.width - 1, ..row(area, 0) }, &text, fg(t.dim));
        let current = app.song.as_ref().map(|s| s.file.clone());
        let songs = &app.search.results;
        let focused = !app.search.typing;
        list(&mut app.hits, &mut app.search.list, rest, buf, t, 0, focused, |i| {
            song_row(&songs[i], artist_of(&songs[i]), current.as_ref() == Some(&songs[i].file), area.width as usize, t)
        });
    }
    app.search.typing.then_some(cursor)
}

fn visualiser(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) {
    app.viz.draw(area, buf, t);
    if app.status.state != Playing::Play {
        if app.screen == Screen::Visualiser && app.status.state == Playing::Stop {
            empty(buf, area, &["Play something and I'll dance to it"], t);
        }
        return;
    }
    let Some(trouble) = app.viz.trouble() else { return };
    if trouble.is_empty() {
        if app.addr.is_local() {
            empty(
                buf,
                area,
                &[
                    "The visualiser needs mpd to share its audio",
                    "Add this to your mpd.conf, then restart mpd:",
                    "",
                    "audio_output {             ",
                    "    type   \"fifo\"          ",
                    "    name   \"Visualiser\"    ",
                    "    path   \"/tmp/mpd.fifo\" ",
                    "    format \"44100:16:2\"    ",
                    "}                          ",
                ],
                t,
            );
        } else {
            empty(buf, area, &["The visualiser only works when mpd is on this computer"], t);
        }
    } else {
        empty(buf, area, &["I can't hear the music", &trouble], t);
    }
}

fn overlay(app: &mut App, area: Rect, buf: &mut Buffer, t: &Theme) -> Option<Position> {
    // Taken out while drawing, so the rest of the app can be read freely.
    let mut o = app.overlay.take()?;
    let space = Rect { y: area.y + 1, height: area.height - 2, ..area };
    if let Overlay::Tagger(g) = &mut o {
        frame(buf, space, "Tag from MusicBrainz", t);
        app.hits.push((space, Hit::Overlay));
        let inner = Rect { x: space.x + 1, y: space.y + 1, width: space.width.saturating_sub(2), height: space.height.saturating_sub(2) };
        let cursor = g.draw(inner, buf, t, &mut app.hits);
        app.overlay = Some(o);
        return cursor;
    }
    let (title, want_w, want_h) = match &o {
        Overlay::Tagger(_) => return None,
        Overlay::Menu { list, .. } => ("What would you like to do?", 62, list.count().max(1) as u16 + 4),
        Overlay::Themes { list, .. } => ("Theme", 40, list.count() as u16 + 2),
        Overlay::Prompt { title, .. } => (*title, 50, 3),
        Overlay::Confirm { question, .. } => ("Are you sure?", question.width() as u16 + 6, 3),
        Overlay::Random { .. } => ("Add something random", 44, KINDS.len() as u16 + 4),
    };
    let (w, h) = (want_w.min(space.width), want_h.min(space.height));
    // The theme picker sits at the side, so the preview isn't hidden behind it.
    let x = if matches!(o, Overlay::Themes { .. }) { space.right() - w } else { space.x + (space.width - w) / 2 };
    let y = if matches!(o, Overlay::Themes { .. }) { space.y } else { space.y + (space.height - h) / 3 };
    let b = Rect { x, y, width: w, height: h };
    frame(buf, b, title, t);
    app.hits.push((b, Hit::Overlay));
    let inner = Rect { x: b.x + 1, y: b.y + 1, width: b.width.saturating_sub(2), height: b.height.saturating_sub(2) };
    let mut cursor = None;
    if inner.height > 0 {
        match &mut o {
            Overlay::Menu { text, list: l } => {
                cursor = Some(input(buf, row(inner, 0), "› ", text, t));
                let items = app.menu_items(text);
                let r = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };
                if items.is_empty() && r.height > 0 {
                    put(buf, r.x + 1, r.y, r.width as usize, "Nothing by that name", fg(t.dim));
                }
                let keys = &app.keys;
                let labels: Vec<String> = items.iter().map(|a| app.menu_label(*a)).collect();
                let mut hits = Vec::new();
                list(&mut hits, l, r, buf, t, 0, true, |i| {
                    Row { cells: vec![(labels[i].as_str(), r.width as usize, t.text)], right: keys.key_text(items[i]), bold: false }
                });
                app.hits.extend(overlay_rows(hits));
            }
            Overlay::Themes { entries, list: l, .. } => {
                let mut hits = Vec::new();
                list(&mut hits, l, inner, buf, t, 0, true, |i| {
                    let e = &entries[i];
                    let own = if e.yours { "yours".to_string() } else { String::new() };
                    Row { cells: vec![(&e.label, inner.width as usize, t.text)], right: own, bold: e.id == theme::ALBUM_ART }
                });
                app.hits.extend(overlay_rows(hits));
            }
            Overlay::Prompt { text, .. } => cursor = Some(input(buf, row(inner, 0), "› ", text, t)),
            Overlay::Random { list: l, count, .. } => {
                let mut hits = Vec::new();
                let r = Rect { height: inner.height.min(KINDS.len() as u16), ..inner };
                list(&mut hits, l, r, buf, t, 0, true, |i| {
                    let cells = vec![(KINDS[i].label, inner.width as usize, t.text)];
                    Row { cells, right: KINDS[i].key.to_string(), bold: false }
                });
                app.hits.extend(overlay_rows(hits));
                let y = KINDS.len() as u16 + 1;
                if y < inner.height {
                    cursor = Some(input(buf, row(inner, y), "How many: ", count, t));
                    let kind = &KINDS[l.row()];
                    let word = if count == "1" { kind.one } else { kind.many };
                    let x = cursor.map_or(inner.x, |c| c.x) + 1;
                    put(buf, x, inner.y + y, inner.right().saturating_sub(x) as usize, word, fg(t.dim));
                }
            }
            Overlay::Tagger(_) => {}
            Overlay::Confirm { question, .. } => {
                put(buf, inner.x + 1, inner.y, inner.width as usize - 1, question, fg(t.text));
            }
        }
    }
    app.overlay = Some(o);
    cursor
}

fn overlay_rows(hits: Vec<(Rect, Hit)>) -> impl Iterator<Item = (Rect, Hit)> {
    hits.into_iter().map(|(r, h)| (r, if let Hit::Row(_, n) = h { Hit::OverlayRow(n) } else { h }))
}

fn frame(buf: &mut Buffer, r: Rect, title: &str, t: &Theme) {
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let (l, rt, tp, bt) = (x == r.x, x == r.right() - 1, y == r.y, y == r.bottom() - 1);
            let ch = match (l, rt, tp, bt) {
                (true, _, true, _) => '╭',
                (_, true, true, _) => '╮',
                (true, _, _, true) => '╰',
                (_, true, _, true) => '╯',
                (true, ..) | (_, true, ..) => '│',
                (_, _, true, _) | (_, _, _, true) => '─',
                _ => ' ',
            };
            let c = &mut buf[(x, y)];
            c.reset();
            c.set_char(ch).set_fg(t.accent).set_bg(t.background);
        }
    }
    if r.width > 6 {
        put(buf, r.x + 2, r.y, r.width as usize - 4, &format!(" {title} "), fg(t.accent).add_modifier(Modifier::BOLD));
    }
}

/// For `downbeat keys`.
pub fn key_table(keys: &keys::KeyMap) -> String {
    let mut s = format!("Change these in the [keys] section of {}\n\n", config::tilde(&config::file()));
    for a in Action::all() {
        s += &format!("{:<18} {:<14} {}\n", a.name(), keys.key_text(a), a.label());
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Msg;
    use crate::config::Config;
    use crate::mpd::Status;
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    fn app() -> App {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut cfg = Config::default();
        cfg.mpd.host = Some("/nonexistent/mpd".into());
        cfg.lastfm.enabled = false;
        let mut a = App::new(&cfg, None, tx);
        a.queue = (0..40)
            .map(|i| Song {
                file: format!("f{i}.flac"),
                title: ["Plain", "日本語のとても長い曲名です", "Cafe\u{301} \u{1F3B8} naïve", "tab\there", ""][i % 5].into(),
                artists: vec![["Someone", "Ünïcode Ensemble"][i % 2].into()],
                album: "An Album".into(),
                duration: Some(100.0 + i as f64),
                id: Some(i as u32),
                pos: Some(i),
                ..Song::default()
            })
            .collect();
        a.queue_list.set_len(40);
        a.song = Some(a.queue[1].clone());
        a.status = Status { state: Playing::Pause, song_id: Some(1), song_pos: Some(1), elapsed: 50.0, duration: Some(101.0), volume: Some(80), queue_len: 40, ..Status::default() };
        a.library.artists = vec!["A".into(), "".into()];
        a.library.lists[0].set_len(2);
        a.search.results = a.queue.clone();
        a.search.list.set_len(40);
        a.radio.stations = vec![crate::radio::Station { name: "Radio X".into(), url: "http://x/".into(), group: "Best".into() }];
        a.radio.list.set_len(1);
        a.playlists.names = vec!["Mix".into()];
        a.playlists.lists[0].set_len(1);
        a
    }

    fn screen(a: &mut App, w: u16, h: u16) -> Vec<String> {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        draw(a, area, &mut buf);
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect()).collect()
    }

    fn press(a: &mut App, code: KeyCode) {
        a.handle(Msg::Input(Event::Key(KeyEvent::new(code, KeyModifiers::NONE))));
    }

    #[test]
    fn draws_every_screen_at_every_size() {
        for down in [false, true] {
            for (s, _, _) in SCREENS {
                for overlay in ["", "menu", "themes", "clear", "random"] {
                    let mut a = app();
                    a.screen = s;
                    a.strip = true;
                    a.down = down.then(|| "refused".to_string());
                    match overlay {
                        "menu" => a.act(Action::Menu),
                        "themes" => a.act(Action::Themes),
                        "random" => a.act(Action::Random),
                        "clear" => a.act(Action::Clear),
                        _ => a.filter.text = "a".into(),
                    }
                    for w in [1, 5, 19, 20, 21, 30, 52, 80, 133, 250] {
                        for h in [1, 2, 5, 6, 7, 8, 12, 24, 70] {
                            screen(&mut a, w, h);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_queue_shows_what_is_playing_and_what_to_press() {
        let s = screen(&mut app(), 100, 20);
        assert!(s[0].contains("1 Queue") && s[0].contains("80%"), "{}", s[0]);
        assert!(s[2].contains('▶') && s[2].contains("1:41"), "{}", s[2]);
        assert!(s[18].contains("0:50 / 1:41") && s[18].contains('━'), "{}", s[18]);
        assert!(s[19].contains("Space more") && s[19].contains("p play") && s[19].contains("d remove"), "{}", s[19]);
    }

    #[test]
    fn the_menu_finds_actions_by_what_they_do() {
        let mut a = app();
        press(&mut a, KeyCode::Char(' '));
        for c in "shuf".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        let s = screen(&mut a, 90, 24).join("\n");
        assert!(s.contains("Shuffle: on or off") && !s.contains("Volume up"), "{s}");
        assert_eq!(a.menu_items("volume up"), vec![Action::Louder]);
        assert!(a.menu_items("").contains(&Action::Consume));
        press(&mut a, KeyCode::Esc);
        assert!(a.overlay.is_none());
    }

    #[test]
    fn the_cover_sits_beside_the_queue_when_there_is_room() {
        let mut a = app();
        a.cover.set(Some(image::RgbImage::from_pixel(300, 300, image::Rgb([200, 30, 30]))));
        let wide = screen(&mut a, 120, 30);
        assert!(wide.iter().any(|l| l.contains("An Album")), "caption");
        assert!(wide[1].contains('│') && wide[2].contains("1:41"));
        let is_red = |a: &mut App, w, h| {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            draw(a, area, &mut buf);
            buf.content.iter().filter(|c| c.bg == Color::Rgb(200, 30, 30)).count()
        };
        assert!(is_red(&mut a, 120, 30) > 300);
        assert_eq!(is_red(&mut a, 70, 30), 0);
        press(&mut a, KeyCode::Char('c'));
        assert_eq!(is_red(&mut a, 120, 30), 0);
    }

    #[test]
    fn asks_what_and_how_many_when_adding_at_random() {
        let mut a = app();
        let line = |a: &mut App| screen(a, 90, 24).into_iter().find(|l| l.contains("How many")).unwrap();
        press(&mut a, KeyCode::Char('`'));
        assert!(line(&mut a).contains("How many: 10 songs"));
        press(&mut a, KeyCode::Char('b'));
        assert!(line(&mut a).contains("How many: 1 album"));
        for c in "2x5".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        // A number you typed stays when you change your mind about the kind.
        press(&mut a, KeyCode::Down);
        assert!(line(&mut a).contains("How many: 25 artists"), "{}", line(&mut a));
        press(&mut a, KeyCode::Backspace);
        press(&mut a, KeyCode::Backspace);
        press(&mut a, KeyCode::Enter);
        assert!(a.overlay.is_some(), "nothing to add yet");
        press(&mut a, KeyCode::Esc);
        assert!(a.overlay.is_none() && !a.quit);
    }

    #[test]
    fn typing_in_a_filter_never_triggers_keys() {
        let mut a = app();
        press(&mut a, KeyCode::Char('/'));
        for c in "ünï q".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        assert!(!a.quit);
        press(&mut a, KeyCode::Backspace);
        assert_eq!((a.filter.text.as_str(), a.queue_list.count()), ("ünï ", 20));
        press(&mut a, KeyCode::Esc);
        assert_eq!((a.filter.typing, a.queue_list.count()), (false, 40));
    }

    #[test]
    fn leaving_the_theme_picker_puts_the_theme_back() {
        let mut a = app();
        let before = a.theme.clone();
        press(&mut a, KeyCode::Char('t'));
        press(&mut a, KeyCode::Down);
        assert_ne!(a.theme, before);
        press(&mut a, KeyCode::Esc);
        assert_eq!((a.theme.clone(), a.theme_id.as_str()), (before, "midnight"));
    }

    #[test]
    fn the_mouse_finds_things_where_they_were_drawn() {
        let mut a = app();
        let s = screen(&mut a, 100, 20);
        let click = |a: &mut App, x: usize, y: u16| {
            a.handle(Msg::Input(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x as u16, row: y, modifiers: KeyModifiers::NONE })))
        };
        click(&mut a, 10, 5);
        assert_eq!(a.queue_list.selected(), Some(4));
        let column = |s: &str, what: &str| s[..s.find(what).unwrap()].chars().count();
        click(&mut a, column(&s[19], "themes"), 19);
        assert!(matches!(a.overlay, Some(Overlay::Themes { .. })));
        press(&mut a, KeyCode::Esc);
        click(&mut a, column(&s[0], "Library"), 0);
        assert_eq!(a.screen, Screen::Library);
    }

    #[test]
    fn cuts_to_the_width_on_screen() {
        assert_eq!(cut("hello", 5), "hello");
        assert_eq!(cut("hello", 4), "hel…");
        assert_eq!(cut("日本語", 4), "日…");
        assert_eq!(cut("x", 0), "");
        assert_eq!((time(59.9), time(3661.0)), ("0:59".into(), "1:01:01".into()));
    }
}
