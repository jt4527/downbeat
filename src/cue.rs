//! Albums kept as one long file, with a cue sheet saying where each track starts.
//! mpd shows the tracks as `Album.cue/track0001`; what it knows of them is in the sheet.

use crate::tags::Change;
use std::path::PathBuf;

/// The sheet and track number behind one of mpd's made-up file names.
pub fn split(uri: &str) -> Option<(&str, usize)> {
    let (sheet, name) = uri.rsplit_once('/')?;
    let n = name.strip_prefix("track")?.parse().ok().filter(|n| *n > 0)?;
    sheet.to_lowercase().ends_with(".cue").then_some((sheet, n))
}

/// Where a tag goes in a sheet.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// One of the sheet's own commands, for the album or for a track.
    Album(&'static str),
    Track(&'static str),
    /// A remark. mpd takes any tag it knows from these, and other programs skip them.
    AlbumRem(&'static str),
    TrackRem(&'static str),
}

/// What's missing here follows from the sheet itself, such as track numbers.
fn place(name: &str) -> Option<Place> {
    use Place::*;
    Some(match name {
        "Title" => Track("TITLE"),
        "Artist" => Track("PERFORMER"),
        "Album" => Album("TITLE"),
        "Album artist" => Album("PERFORMER"),
        "Date" => AlbumRem("DATE"),
        "First released" => AlbumRem("ORIGINALDATE"),
        "Disc" => AlbumRem("DISC"),
        "Discs" => AlbumRem("TOTALDISCS"),
        "Format" => AlbumRem("MEDIA"),
        "Label" => AlbumRem("LABEL"),
        "Catalogue no." => AlbumRem("CATALOGNUMBER"),
        "Barcode" => AlbumRem("BARCODE"),
        "Country" => AlbumRem("RELEASECOUNTRY"),
        "Type" => AlbumRem("RELEASETYPE"),
        "Artists" => TrackRem("ARTISTS"),
        "Artist sort" => TrackRem("ARTISTSORT"),
        "Album artist sort" => AlbumRem("ALBUMARTISTSORT"),
        "Recording ID" => TrackRem("MUSICBRAINZ_TRACKID"),
        "Track ID" => TrackRem("MUSICBRAINZ_RELEASETRACKID"),
        "Release ID" => AlbumRem("MUSICBRAINZ_ALBUMID"),
        "Group ID" => AlbumRem("MUSICBRAINZ_RELEASEGROUPID"),
        "Artist ID" => TrackRem("MUSICBRAINZ_ARTISTID"),
        "Album artist ID" => AlbumRem("MUSICBRAINZ_ALBUMARTISTID"),
        _ => return None,
    })
}

pub fn holds(name: &str) -> bool {
    place(name).is_some()
}

/// Sheets have no way to write a straight double quote inside a value.
pub fn clean(s: &str) -> String {
    s.replace('"', "”").replace(['\n', '\r'], " ")
}

/// One word, or one quoted value, and the rest of the line.
fn token(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    if let Some(q) = s.strip_prefix('"') {
        return q.split_once('"').unwrap_or((q, ""));
    }
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

/// A line's command, or for a remark its subject, in capitals; and its value.
fn command(line: &str) -> (bool, String, &str) {
    let (first, rest) = token(line.trim_start_matches('\u{feff}'));
    if first.eq_ignore_ascii_case("REM") {
        let (subject, rest) = token(rest);
        return (true, subject.to_uppercase(), token(rest).0);
    }
    (false, first.to_uppercase(), token(rest).0)
}

/// The lines of the album's part, and of each audio track's, as ranges.
fn sections(lines: &[&str]) -> (usize, Vec<(usize, usize)>) {
    let (mut head, mut tracks, mut open) = (None, Vec::new(), None);
    for (i, l) in lines.iter().enumerate() {
        let (rem, name, _) = command(l);
        if rem {
            continue;
        }
        if name == "FILE" || name == "TRACK" {
            head.get_or_insert(i);
        }
        if name == "TRACK" {
            if let Some(from) = open.take() {
                tracks.push((from, i));
            }
            let kind = token(token(token(l).1).1).0;
            if kind.eq_ignore_ascii_case("AUDIO") {
                open = Some(i);
            }
        }
    }
    if let Some(from) = open {
        tracks.push((from, lines.len()));
    }
    (head.unwrap_or(lines.len()), tracks)
}

/// Everything the tagger wants to know about one track.
pub fn values(text: &str, n: usize, names: impl Iterator<Item = &'static str>) -> Option<Vec<(&'static str, Vec<String>)>> {
    let lines: Vec<&str> = text.lines().collect();
    let (head, tracks) = sections(&lines);
    let &(from, to) = tracks.get(n.checked_sub(1)?)?;
    let find = |lines: &[&str], rem: bool, name: &str| -> Vec<String> {
        let all = lines.iter().map(|l| command(l)).filter(|c| c.0 == rem && c.1 == name && !c.2.is_empty());
        all.map(|c| c.2.to_string()).collect()
    };
    let get = |name| match place(name) {
        Some(Place::Album(c)) => find(&lines[..head], false, c),
        Some(Place::Track(c)) => find(&lines[from..to], false, c),
        Some(Place::AlbumRem(c)) => find(&lines[..head], true, c),
        Some(Place::TrackRem(c)) => find(&lines[from..to], true, c),
        None if name == "Track" => vec![token(token(lines[from]).1).0.to_string()],
        None => vec![],
    };
    Some(names.map(|n| (n, get(n))).collect())
}

/// The audio files a sheet describes, as written in it.
pub fn audio(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        let (rem, name, value) = command(l);
        if !rem && name == "FILE" && !value.is_empty() && !out.iter().any(|f| f == value) {
            out.push(value.to_string());
        }
    }
    out
}

/// Make the changes to each track, leaving every other line exactly as it was.
pub fn edit(text: &str, changes: &[(usize, &[Change])]) -> Result<String, String> {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let (head, tracks) = sections(&lines);
    let mut drop = vec![false; lines.len()];
    // New lines to go in before line n.
    let mut add: Vec<(usize, String)> = Vec::new();
    let mut album_done: Vec<&str> = Vec::new();
    for (n, list) in changes {
        let &(from, to) = n.checked_sub(1).and_then(|i| tracks.get(i)).ok_or("has fewer tracks than mpd thinks, so I left it")?;
        for c in list.iter() {
            let (rem, name, range, indent) = match place(c.name) {
                Some(Place::Album(s)) => (false, s, 0..head, ""),
                Some(Place::AlbumRem(s)) => (true, s, 0..head, ""),
                Some(Place::Track(s)) => (false, s, from + 1..to, "    "),
                Some(Place::TrackRem(s)) => (true, s, from + 1..to, "    "),
                None => continue,
            };
            let album = range.start == 0;
            // The same for every track, so once is enough.
            if album && album_done.contains(&c.name) {
                continue;
            }
            if album {
                album_done.push(c.name);
            }
            let old: Vec<usize> = range.clone().filter(|i| command(lines[*i]).0 == rem && command(lines[*i]).1 == name).collect();
            let at = old.first().copied().unwrap_or(if album { head } else { from + 1 });
            old.iter().for_each(|i| drop[*i] = true);
            for v in &c.new {
                let plain = rem && !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                let v = if plain { v.clone() } else { format!("\"{}\"", clean(v)) };
                add.push((at, format!("{indent}{}{name} {v}{end}", if rem { "REM " } else { "" })));
            }
        }
    }
    add.sort_by_key(|a| a.0);
    let mut out = String::with_capacity(text.len() + 1000);
    if text.starts_with('\u{feff}') {
        out.push('\u{feff}');
    }
    let mut add = add.into_iter().peekable();
    for i in 0..=lines.len() {
        while let Some((_, l)) = add.next_if(|a| a.0 == i) {
            if !out.is_empty() && !out.ends_with(['\n', '\u{feff}']) {
                out += end;
            }
            out += &l;
        }
        if i < lines.len() && !drop[i] {
            out += lines[i].trim_start_matches('\u{feff}');
        }
    }
    check(text, &out, changes)?;
    Ok(out)
}

/// The timings must be untouched, and the new values must read back.
fn check(before: &str, after: &str, changes: &[(usize, &[Change])]) -> Result<(), String> {
    let bones = |t: &str| -> Vec<String> {
        let keep = |l: &&str| matches!(command(l), (false, n, _) if ["FILE", "TRACK", "INDEX", "PREGAP", "POSTGAP"].contains(&n.as_str()));
        t.lines().filter(keep).map(|l| l.trim().to_string()).collect()
    };
    let right = changes.iter().all(|(n, list)| {
        list.iter().filter(|c| holds(c.name)).all(|c| {
            let want: Vec<String> = c.new.iter().map(|v| clean(v)).collect();
            values(after, *n, std::iter::once(c.name)).is_some_and(|v| v[0].1 == want)
        })
    });
    if right && bones(before) == bones(after) { Ok(()) } else { Err("didn't come out right, so I left it".into()) }
}

/// The audio files behind a list of mpd's names, each once. Ordinary files stand for themselves.
pub fn real_files(root: &std::path::Path, uris: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for u in uris {
        let found = match split(u) {
            Some((sheet, _)) => {
                let text = std::fs::read(root.join(sheet)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                let folder = PathBuf::from(sheet).parent().map(PathBuf::from).unwrap_or_default();
                audio(&text).iter().map(|f| folder.join(f).to_string_lossy().into_owned()).collect()
            }
            None => vec![u.clone()],
        };
        for f in found {
            if !out.contains(&f) {
                out.push(f);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = "\u{feff}REM GENRE Jazz\r\nREM DATE 1999\r\nREM COMMENT \"ExactAudioCopy v1.0\"\r\nPERFORMER \"Old Artist\"\r\nTITLE \"Old Album\"\r\nFILE \"Side A.flac\" WAVE\r\n  TRACK 01 AUDIO\r\n    TITLE \"First\"\r\n    PERFORMER \"Old Artist\"\r\n    ISRC GBAAA0000001\r\n    INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    TITLE \"Second\"\r\n    INDEX 00 01:00:00\r\n    INDEX 01 01:02:00\r\n";

    fn change(name: &'static str, new: &[&str]) -> Change {
        Change { name, old: vec![], new: new.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn knows_mpds_names_for_tracks() {
        assert_eq!(split("a/b c/Side.CUE/track0012"), Some(("a/b c/Side.CUE", 12)));
        for no in ["a/track0001.flac", "a/b.flac/track0001", "x.cue/track", "x.cue/track0000", "track0001"] {
            assert_eq!(split(no), None, "{no}");
        }
    }

    #[test]
    fn reads_both_parts_of_the_sheet() {
        let get = |n, name| values(SHEET, n, std::iter::once(name)).unwrap()[0].1.join("|");
        assert_eq!((get(1, "Title"), get(2, "Title"), get(2, "Artist")), ("First".into(), "Second".into(), "".into()));
        assert_eq!((get(2, "Album"), get(2, "Date"), get(2, "Track")), ("Old Album".into(), "1999".into(), "02".into()));
        assert!(values(SHEET, 3, std::iter::once("Title")).is_none());
        assert_eq!(audio(SHEET), ["Side A.flac"]);
    }

    #[test]
    fn changes_only_what_it_should() {
        let a = [change("Album", &["New Album"]), change("Date", &["1973-03-24"]), change("Title", &["1st \"Mix\""]), change("Artist ID", &["id-a", "id-b"])];
        let b = [change("Album", &["New Album"]), change("Artist", &["Ünï"]), change("Label", &["A Label"])];
        let out = edit(SHEET, &[(1, &a), (2, &b)]).unwrap();
        let want = "\u{feff}REM GENRE Jazz\r\nREM DATE 1973-03-24\r\nREM COMMENT \"ExactAudioCopy v1.0\"\r\nPERFORMER \"Old Artist\"\r\nTITLE \"New Album\"\r\nREM LABEL \"A Label\"\r\nFILE \"Side A.flac\" WAVE\r\n  TRACK 01 AUDIO\r\n    TITLE \"1st ”Mix”\"\r\n    REM MUSICBRAINZ_ARTISTID id-a\r\n    REM MUSICBRAINZ_ARTISTID id-b\r\n    PERFORMER \"Old Artist\"\r\n    ISRC GBAAA0000001\r\n    INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    PERFORMER \"Ünï\"\r\n    TITLE \"Second\"\r\n    INDEX 00 01:00:00\r\n    INDEX 01 01:02:00\r\n";
        assert_eq!(out, want);
        // Doing it again changes nothing.
        assert_eq!(edit(&out, &[(1, &a), (2, &b)]).unwrap(), want);
        assert!(edit(SHEET, &[(9, &a)]).is_err());
    }

    #[test]
    fn copes_with_untidy_sheets() {
        // No album details, no final newline, a data track, and a file for each track.
        let t = "FILE a.wav WAVE\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:00\nFILE \"b.wav\" WAVE\ntrack 03 audio\nindex 01 00:00:00";
        let out = edit(t, &[(1, &[change("Title", &["Two"]), change("Album", &["X"])]), (2, &[change("Title", &["Three"])])]).unwrap();
        assert!(out.starts_with("TITLE \"X\"\nFILE a.wav"));
        assert!(out.contains("TRACK 02 AUDIO\n    TITLE \"Two\"\n") && out.contains("track 03 audio\n    TITLE \"Three\"\n"));
        assert_eq!(audio(t), ["a.wav", "b.wav"]);
    }
}
