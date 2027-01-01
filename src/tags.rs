//! Reading and writing tags, as carefully as someone's music deserves.
//! Every change is made to a copy, checked, and only then put in the file's place.

use crate::config;
use crate::cue;
use crate::mb::{Clues, Release, Track};
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::id3::v2::{Frame, FrameId, Id3v2Tag};
use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Everything the tagger can write: (name, where it goes). The names are also used in undo files.
const FIELDS: [(&str, ItemKey); 25] = [
    ("Title", ItemKey::TrackTitle),
    ("Artist", ItemKey::TrackArtist),
    ("Album", ItemKey::AlbumTitle),
    ("Album artist", ItemKey::AlbumArtist),
    ("Date", ItemKey::RecordingDate),
    ("First released", ItemKey::OriginalReleaseDate),
    ("Track", ItemKey::TrackNumber),
    ("Tracks", ItemKey::TrackTotal),
    ("Disc", ItemKey::DiscNumber),
    ("Discs", ItemKey::DiscTotal),
    ("Format", ItemKey::OriginalMediaType),
    ("Label", ItemKey::Label),
    ("Catalogue no.", ItemKey::CatalogNumber),
    ("Barcode", ItemKey::Barcode),
    ("Country", ItemKey::ReleaseCountry),
    ("Type", ItemKey::MusicBrainzReleaseType),
    ("Artists", ItemKey::TrackArtists),
    ("Artist sort", ItemKey::TrackArtistSortOrder),
    ("Album artist sort", ItemKey::AlbumArtistSortOrder),
    ("Recording ID", ItemKey::MusicBrainzRecordingId),
    ("Track ID", ItemKey::MusicBrainzTrackId),
    ("Release ID", ItemKey::MusicBrainzReleaseId),
    ("Group ID", ItemKey::MusicBrainzReleaseGroupId),
    ("Artist ID", ItemKey::MusicBrainzArtistId),
    ("Album artist ID", ItemKey::MusicBrainzReleaseArtistId),
];

fn key(name: &str) -> Option<ItemKey> {
    FIELDS.iter().find(|f| f.0 == name).map(|f| f.1)
}

pub fn is_id(name: &str) -> bool {
    name.ends_with(" ID")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub name: &'static str,
    pub old: Vec<String>,
    pub new: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Song {
    pub path: PathBuf,
    values: Vec<(&'static str, Vec<String>)>,
    pub seconds: f64,
    /// An MP3 with the older kind of tag, which has no room for some things.
    old_id3: bool,
    /// Which track of a cue sheet this is. `path` is then the sheet.
    sheet_track: Option<usize>,
}

impl Song {
    pub fn get(&self, name: &str) -> &[String] {
        self.values.iter().find(|v| v.0 == name).map_or(&[], |v| &v.1)
    }

    pub fn first(&self, name: &str) -> String {
        self.get(name).first().cloned().unwrap_or_default()
    }

    pub fn file_name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        match self.sheet_track {
            Some(n) => format!("{n:02} in {name}"),
            None => name.into_owned(),
        }
    }

    pub fn clues(&self) -> Clues {
        let number = |n| self.first(n).split('/').next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        Clues {
            title: self.first("Title"),
            track_id: self.first("Track ID"),
            recording: self.first("Recording ID"),
            disc: number("Disc"),
            track: number("Track"),
            seconds: self.seconds,
        }
    }

    /// What would change if this file is that track. Values MusicBrainz lacks are left alone.
    pub fn changes(&self, r: &Release, t: &Track) -> Vec<Change> {
        wanted(r, t)
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .filter(|(name, _)| self.sheet_track.is_none() || cue::holds(name))
            .map(|(name, v)| (name, if self.sheet_track.is_some() { v.iter().map(|v| cue::clean(v)).collect() } else { v }))
            .map(|(name, new)| Change { name, old: self.get(name).to_vec(), new })
            .filter(|c| !same(&c.old, &c.new))
            .filter(|c| {
                let year = |v: &[String]| v.first().and_then(|d| d.get(..4)).unwrap_or("").to_string();
                !(self.old_id3 && (c.name.ends_with("sort") || (c.name == "First released" && year(&c.old) == year(&c.new))))
            })
            .collect()
    }
}

/// 01 and 1 are the same track number.
fn same(a: &[String], b: &[String]) -> bool {
    let tidy = |s: &String| s.trim().parse::<u32>().map_or_else(|_| s.clone(), |n| n.to_string());
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || tidy(a) == tidy(b))
}

fn wanted(r: &Release, t: &Track) -> Vec<(&'static str, Vec<String>)> {
    let one = |s: &str| if s.is_empty() { vec![] } else { vec![s.to_string()] };
    let num = |n: u32| if n == 0 { vec![] } else { vec![n.to_string()] };
    let s = &r.summary;
    vec![
        ("Title", one(&t.title)),
        ("Artist", one(&t.credit.name)),
        ("Album", one(&s.title)),
        ("Album artist", one(&r.credit.name)),
        ("Date", one(&s.date)),
        ("First released", one(&r.first_date)),
        // A hidden track before the first really is number 0.
        ("Track", vec![t.position.to_string()]),
        ("Tracks", num(t.disc_tracks)),
        ("Disc", num(t.disc)),
        ("Discs", num(r.discs)),
        ("Format", one(&t.format)),
        ("Label", r.labels.clone()),
        ("Catalogue no.", r.catalogues.clone()),
        ("Barcode", one(&s.barcode)),
        ("Country", one(&s.country)),
        ("Type", r.kinds.clone()),
        ("Artists", t.credit.names.clone()),
        ("Artist sort", one(&t.credit.sort)),
        ("Album artist sort", one(&r.credit.sort)),
        ("Recording ID", one(&t.recording)),
        ("Track ID", one(&t.id)),
        ("Release ID", one(&s.id)),
        ("Group ID", one(&r.group)),
        ("Artist ID", t.credit.ids.clone()),
        ("Album artist ID", r.credit.ids.clone()),
    ]
}

fn open(path: &Path, kind: Option<FileType>) -> Result<TaggedFile, String> {
    let fail = |e: &dyn std::fmt::Display| format!("couldn't be read: {e}");
    let p = Probe::open(path).map_err(|e| fail(&e))?.options(ParseOptions::new());
    let p = match kind {
        Some(k) => p.set_file_type(k),
        None => p.guess_file_type().map_err(|e| fail(&e))?,
    };
    if p.file_type().is_none() {
        return Err("isn't a kind of file I can tag".into());
    }
    p.read().map_err(|e| fail(&e))
}

fn strings(t: &Tag, k: ItemKey) -> Vec<String> {
    let found: Vec<String> = t.get_strings(k).map(str::to_string).collect();
    if found.is_empty() && k == ItemKey::Label {
        // MP3s have one field for both, and it's read as this one.
        return t.get_strings(ItemKey::Publisher).map(str::to_string).collect();
    }
    found
}

/// The tag that counts when a file has several.
fn main_tag(f: &TaggedFile) -> Option<&Tag> {
    f.primary_tag().or_else(|| f.first_tag())
}

/// Read a track by mpd's name for it, which may be a part of a longer file.
pub fn read_track(root: &Path, uri: &str, seconds: f64) -> Result<Song, String> {
    let Some((sheet, n)) = cue::split(uri) else {
        let path = root.join(uri);
        if path.parent().is_some_and(Path::is_file) {
            return Err("is part of one long file. I can tag those only when they have a .cue sheet".into());
        }
        return read(&path);
    };
    let path = root.join(sheet);
    let values = cue::values(&sheet_text(&path)?, n, FIELDS.iter().map(|f| f.0)).ok_or("has fewer tracks than mpd thinks. Press u to have mpd look again")?;
    Ok(Song { path, values, seconds, old_id3: false, sheet_track: Some(n) })
}

fn sheet_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("couldn't be read: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "is in an old text encoding. Save it as UTF-8 in an editor, then try again".into())
}

pub fn read(path: &Path) -> Result<Song, String> {
    let f = open(path, None)?;
    let values = main_tag(&f).map_or(vec![], |t| FIELDS.iter().map(|(n, k)| (*n, strings(t, *k))).collect());
    let old_id3 = id3_version(path) == Some(3);
    Ok(Song { path: path.to_path_buf(), values, seconds: f.properties().duration().as_secs_f64(), old_id3, sheet_track: None })
}

fn set(tag: &mut Tag, k: ItemKey, values: &[String]) {
    tag.remove_key(k);
    for v in values {
        // Says no where this kind of tag has no such field; there's nothing to do about that.
        tag.push(TagItem::new(k, ItemValue::Text(v.clone())));
    }
}

/// Write these values to a file. If anything at all goes wrong, the file is as it was.
fn write(path: &Path, values: &[(ItemKey, Vec<String>)]) -> Result<(), String> {
    // Through a link, to the real file: otherwise the link would be replaced.
    let path = &fs::canonicalize(path).map_err(|e| e.to_string())?;
    let before = fs::metadata(path).map_err(|e| e.to_string())?;
    if before.permissions().readonly() {
        return Err("is read-only".into());
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // Not named like music, or mpd might pick it up halfway.
    let copy = path.with_file_name(format!(".{name}.downbeat-{}", std::process::id()));
    let result = change_copy(path, &copy, values).and_then(|_| {
        let now = fs::metadata(path).map_err(|e| e.to_string())?;
        if now.len() != before.len() || now.modified().ok() != before.modified().ok() {
            return Err("was changed by something else just now, so I left it".into());
        }
        fs::rename(&copy, path).map_err(|e| e.to_string())
    });
    if result.is_err() {
        let _ = fs::remove_file(&copy);
    }
    result
}

fn change_copy(path: &Path, copy: &Path, values: &[(ItemKey, Vec<String>)]) -> Result<(), String> {
    let text = |e: io::Error| format!("couldn't be copied: {e}");
    fs::copy(path, copy).map_err(text)?;
    let mut f = open(path, None)?;
    let kind = f.file_type();
    if f.primary_tag().is_none() {
        f.insert_tag(Tag::new(f.primary_tag_type()));
    }
    let pictures = main_tag(&f).map_or(0, |t| t.pictures().len());
    // Some kinds of tag keep a number and its total in one place, so never send one without the other.
    let mut values = values.to_vec();
    for (a, b) in [(ItemKey::TrackNumber, ItemKey::TrackTotal), (ItemKey::DiscNumber, ItemKey::DiscTotal)] {
        for (have, lack) in [(a, b), (b, a)] {
            if values.iter().any(|v| v.0 == have) && !values.iter().any(|v| v.0 == lack) {
                values.push((lack, main_tag(&f).map_or(vec![], |t| strings(t, lack))));
            }
        }
    }
    let values = &values[..];
    let mut options = WriteOptions::new();
    if id3_version(path) == Some(3) {
        // Keep the version the file has: some players only know this one.
        options.use_id3v23(true);
    }
    // Some files carry an older tag as well. Players differ on which they read, so keep them in step.
    for t in f.tags() {
        if t.tag_type() == TagType::Id3v2 {
            let mut native = native_id3(path, kind)?;
            set_id3(&mut native, values)?;
            native.save_to_path(copy, options).map_err(|e| format!("couldn't be written: {e}"))?;
        } else {
            let mut t = t.clone();
            values.iter().for_each(|(k, v)| set(&mut t, *k, v));
            t.save_to_path(copy, options).map_err(|e| format!("couldn't be written: {e}"))?;
        }
    }
    File::open(copy).and_then(|f| f.sync_all()).map_err(text)?;

    // Read it all back before trusting it.
    let check = open(copy, Some(kind)).map_err(|e| format!("didn't read back properly ({e}), so I left it"))?;
    let gap = check.properties().duration().abs_diff(f.properties().duration());
    let bare = Tag::new(check.primary_tag_type());
    let tag = main_tag(&check).unwrap_or(&bare);
    let right = values.iter().all(|(k, v)| {
        let got = strings(tag, *k);
        // Formats without this field can't hold it, and dates may be shortened to what fits.
        got.is_empty() || same(&got, v) || got.join("").starts_with(&v.join("")) || v.join("").starts_with(&got.join(""))
    });
    if !right || tag.pictures().len() != pictures || gap.as_millis() > 100 {
        return Err("didn't come out right, so I left it".into());
    }
    Ok(())
}

/// The ID3 tag as it really is. The library's general form of it drops web links, among other things.
fn native_id3(path: &Path, kind: FileType) -> Result<Id3v2Tag, String> {
    let mut r = io::BufReader::new(File::open(path).map_err(|e| e.to_string())?);
    let o = ParseOptions::new();
    let tag = match kind {
        FileType::Mpeg => lofty::mpeg::MpegFile::read_from(&mut r, o).map(|mut f| f.remove_id3v2()),
        FileType::Wav => lofty::iff::wav::WavFile::read_from(&mut r, o).map(|mut f| f.remove_id3v2()),
        FileType::Aiff => lofty::iff::aiff::AiffFile::read_from(&mut r, o).map(|mut f| f.remove_id3v2()),
        FileType::Aac => lofty::aac::AacFile::read_from(&mut r, o).map(|mut f| f.remove_id3v2()),
        _ => return Err("has an unusual mix of tags, so I left it".into()),
    };
    Ok(tag.map_err(|e| format!("couldn't be read: {e}"))?.unwrap_or_default())
}

/// Replace just the entries for these values. Every other entry stays exactly as it was.
fn set_id3(tag: &mut Id3v2Tag, values: &[(ItemKey, Vec<String>)]) -> Result<(), String> {
    if (&*tag).into_iter().any(|f| matches!(f.id(), FrameId::Outdated(_))) {
        return Err("has a very old kind of tag that I can't change safely".into());
    }
    let mut new = Tag::new(TagType::Id3v2);
    values.iter().for_each(|(k, v)| set(&mut new, *k, v));
    let places: Vec<&str> = values.iter().filter_map(|(k, _)| k.map_key(TagType::Id3v2)).collect();
    tag.retain(|f| match f {
        // Others may keep their own identifiers here too.
        Frame::UniqueFileIdentifier(u) => !(places.contains(&"UFID") && u.owner.contains("musicbrainz")),
        Frame::UserText(t) => !places.iter().any(|p| p.eq_ignore_ascii_case(&t.description)),
        f => !places.contains(&f.id().as_str()),
    });
    for f in Id3v2Tag::from(new) {
        tag.insert(f);
    }
    Ok(())
}

fn id3_version(path: &Path) -> Option<u8> {
    let mut b = [0; 4];
    File::open(path).ok()?.read_exact(&mut b).ok()?;
    (&b[..3] == b"ID3").then_some(b[3])
}

// ---- undo

#[derive(Serialize, Deserialize)]
struct Before {
    path: PathBuf,
    values: Vec<(String, Vec<String>)>,
    /// For a cue sheet: all of it, before and after.
    #[serde(default)]
    sheet: Option<(String, String)>,
}

/// Swap in a new cue sheet, whole or not at all.
fn write_sheet(path: &Path, text: &str) -> Result<(), String> {
    let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
    let permissions = fs::metadata(&path).map_err(|e| e.to_string())?.permissions();
    if permissions.readonly() {
        return Err("is read-only".into());
    }
    config::write_atomic(&path, text.as_bytes(), false).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&path, permissions);
    Ok(())
}

fn undo_dir() -> PathBuf {
    config::state_dir().join("tagging")
}

/// Keeps each file's old values, written down before the file is touched.
pub struct Journal(File);

impl Journal {
    pub fn start() -> io::Result<Journal> {
        fs::create_dir_all(undo_dir())?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
        File::create(undo_dir().join(format!("{now:015}.jsonl"))).map(Journal)
    }

    fn note(&mut self, before: &Before) -> Result<(), String> {
        let line = serde_json::to_string(before).map_err(|e| e.to_string())?;
        writeln!(self.0, "{line}")
            .and_then(|_| self.0.sync_data())
            .map_err(|e| format!("couldn't be made undoable ({e}), so I left it"))
    }

    /// Save everything, telling `progress` how many are done. Returns what was written and what went wrong.
    pub fn save_all(&mut self, plan: &[(Song, Vec<Change>)], progress: impl Fn(usize)) -> (Vec<PathBuf>, Vec<String>) {
        let (mut done, mut failed): (Vec<PathBuf>, Vec<String>) = (vec![], vec![]);
        for (i, (song, changes)) in plan.iter().enumerate() {
            progress(i + 1);
            let result = if song.sheet_track.is_none() {
                self.save(song, changes)
            } else if plan[..i].iter().any(|(s, _)| s.path == song.path) {
                // Its sheet was written along with an earlier track's.
                continue;
            } else {
                self.save_sheet(&song.path, plan)
            };
            match result {
                Ok(()) => done.push(song.path.clone()),
                Err(e) => failed.push(format!("{} {e}", song.path.file_name().unwrap_or_default().to_string_lossy())),
            }
        }
        (done, failed)
    }

    /// All of a sheet's tracks at once.
    fn save_sheet(&mut self, path: &Path, plan: &[(Song, Vec<Change>)]) -> Result<(), String> {
        let here = plan.iter().filter(|(s, _)| s.path == path);
        let changes: Vec<(usize, &[Change])> = here.filter_map(|(s, c)| Some((s.sheet_track?, &c[..]))).collect();
        let before = sheet_text(path)?;
        let after = cue::edit(&before, &changes)?;
        self.note(&Before { path: path.to_path_buf(), values: vec![], sheet: Some((before, after.clone())) })?;
        write_sheet(path, &after)
    }

    pub fn save(&mut self, song: &Song, changes: &[Change]) -> Result<(), String> {
        let before = Before {
            path: song.path.clone(),
            values: changes.iter().map(|c| (c.name.to_string(), c.old.clone())).collect(),
            sheet: None,
        };
        self.note(&before)?;
        let values: Vec<_> = changes.iter().filter_map(|c| key(c.name).map(|k| (k, c.new.clone()))).collect();
        write(&song.path, &values)
    }
}

/// The latest tagging that can be undone, and how many files it touched.
pub fn last() -> Option<(PathBuf, usize)> {
    let newest = fs::read_dir(undo_dir()).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "jsonl")).max()?;
    let n = fs::read_to_string(&newest).ok()?.lines().count();
    Some((newest, n))
}

/// Put back the old values. Returns the files done and what went wrong.
pub fn undo(journal: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (mut done, mut failed) = (vec![], vec![]);
    for line in fs::read_to_string(journal).unwrap_or_default().lines() {
        let Ok(b) = serde_json::from_str::<Before>(line) else { continue };
        let values: Vec<_> = b.values.into_iter().filter_map(|(n, v)| key(&n).map(|k| (k, v))).collect();
        let result = match b.sheet {
            None => write(&b.path, &values),
            Some((before, after)) => sheet_text(&b.path).and_then(|now| match now {
                // It may never have been written, if something went wrong.
                _ if now == before => Ok(()),
                _ if now == after => write_sheet(&b.path, &before),
                _ => Err("has been edited since, so I left it".into()),
            }),
        };
        match result {
            Ok(()) => done.push(b.path),
            Err(e) => failed.push(format!("{} {e}", b.path.file_name().unwrap_or_default().to_string_lossy())),
        }
    }
    if failed.is_empty() {
        let _ = fs::rename(journal, journal.with_extension("undone"));
    }
    (done, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_names_are_unique_and_all_are_used() {
        let used = wanted(&Release::default(), &Track::default());
        assert_eq!(used.iter().map(|u| u.0).collect::<Vec<_>>(), FIELDS.map(|f| f.0));
    }

    #[test]
    fn only_real_changes_count() {
        let song = Song { values: vec![("Track", vec!["01".into()]), ("Barcode", vec!["123".into()]), ("Title", vec!["x".into()])], ..Song::default() };
        let t = Track { title: "X".into(), position: 1, ..Track::default() };
        let c = song.changes(&Release::default(), &t);
        assert_eq!(c, [Change { name: "Title", old: vec!["x".into()], new: vec!["X".into()] }]);
    }

    /// `TAG_FILES=dir cargo test real_files -- --ignored` writes to every file there, for checking with other tools.
    #[test]
    #[ignore]
    fn real_files() {
        let undoing = std::env::var("TAG_UNDO").is_ok();
        if undoing {
            println!("undo {:?}", undo(&last().unwrap().0));
            return;
        }
        let t = Track { id: "tid".into(), recording: "rid".into(), title: "Ny Titel ひかり".into(), position: 3, disc: 1, disc_tracks: 9, number: "B1".into(), format: "12\" Vinyl".into(), seconds: None,
            credit: crate::mb::Credit { name: "A feat. B".into(), sort: "A, feat. B".into(), names: vec!["A".into(), "B".into()], ids: vec!["ida".into(), "idb".into()] } };
        let mut r = Release { first_date: "1973-03".into(), kinds: vec!["album".into(), "live".into()], labels: vec!["L1".into(), "L2".into()], catalogues: vec!["CAT 1".into()], discs: 2, group: "gid".into(), credit: t.credit.clone(), ..Release::default() };
        r.summary.title = "Ett Album".into();
        r.summary.date = "2015-06-01".into();
        r.summary.country = "GB".into();
        r.summary.id = "relid".into();
        let mut j = Journal::start().unwrap();
        let mut files: Vec<_> = fs::read_dir(std::env::var("TAG_FILES").unwrap()).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            let result = read(&p).and_then(|s| {
                let c = s.changes(&r, &t);
                j.save(&s, &c)?;
                let again = read(&p)?.changes(&r, &t);
                Ok((c.len(), again))
            });
            println!("{}: {result:?}", p.file_name().unwrap().to_string_lossy());
        }
    }
}
