//! MusicBrainz: finding a release, reading it, and matching its tracks to files.

use serde_json::Value;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Credit {
    /// As printed on the release, joining words and all.
    pub name: String,
    pub sort: String,
    pub names: Vec<String>,
    pub ids: Vec<String>,
}

/// Enough to tell one pressing from another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub date: String,
    pub country: String,
    pub format: String,
    pub label: String,
    pub catalogue: String,
    pub barcode: String,
    pub note: String,
    pub tracks: usize,
}

impl Summary {
    /// Date, country, format, label and number: what's left after the title.
    pub fn details(&self) -> String {
        let label = format!("{} {}", self.label, self.catalogue);
        [self.date.as_str(), &self.country, &self.format, label.trim(), &self.note]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub recording: String,
    pub title: String,
    pub credit: Credit,
    pub disc: u32,
    pub position: u32,
    /// As printed: A1, B2.
    pub number: String,
    pub seconds: Option<f64>,
    pub disc_tracks: u32,
    pub format: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub summary: Summary,
    pub credit: Credit,
    pub group: String,
    pub first_date: String,
    pub kinds: Vec<String>,
    pub labels: Vec<String>,
    pub catalogues: Vec<String>,
    pub discs: u32,
    pub tracks: Vec<Track>,
}

/// What the search box means.
#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    Words(String),
    Album { artist: String, album: String },
    Release(String),
    Group(String),
}

/// A MusicBrainz ID anywhere in the text, such as in a pasted link.
fn find_id(text: &str) -> Option<String> {
    let ok = |s: &str| {
        s.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
    };
    (0..text.len().saturating_sub(35)).filter_map(|i| text.get(i..i + 36)).find(|s| ok(s)).map(str::to_lowercase)
}

impl Query {
    pub fn read(text: &str) -> Query {
        match find_id(text) {
            Some(id) if text.contains("release-group/") => Query::Group(id),
            Some(id) => Query::Release(id),
            None => Query::Words(text.trim().to_string()),
        }
    }

    fn lucene(&self) -> String {
        match self {
            Query::Album { artist, album } if artist.is_empty() => format!("release:{}", phrase(album)),
            Query::Album { artist, album } => format!("release:{} AND artist:{}", phrase(album), phrase(artist)),
            Query::Words(t) => {
                let each: Vec<String> = t
                    .split_whitespace()
                    .map(|w| {
                        let w = phrase(w);
                        format!("(release:{w} OR artist:{w} OR label:{w} OR catno:{w})")
                    })
                    .collect();
                // The whole thing may be a catalogue number, or the digits off a barcode.
                let mut q = format!("({}) OR catno:{}", each.join(" AND "), phrase(t));
                let digits: String = t.chars().filter(|c| !c.is_whitespace()).collect();
                if digits.len() >= 8 && digits.bytes().all(|b| b.is_ascii_digit()) {
                    q += &format!(" OR barcode:{digits}");
                }
                q
            }
            _ => String::new(),
        }
    }
}

/// Quoted for the search language, so nothing in a title can act as syntax.
fn phrase(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// MusicBrainz asks for no more than one request a second.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

fn get(path: &str, params: &[(&str, &str)]) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .http_status_as_error(false)
        .user_agent(concat!("downbeat/", env!("CARGO_PKG_VERSION"), " ( https://github.com/jt4527/downbeat )"))
        .build()
        .into();
    let base = std::env::var("DOWNBEAT_MUSICBRAINZ_URL").unwrap_or_else(|_| "https://musicbrainz.org/ws/2".into());
    for attempt in 0..4 {
        {
            let mut last = LAST.lock().unwrap();
            if let Some(t) = *last {
                thread::sleep(Duration::from_millis(1100).saturating_sub(t.elapsed()));
            }
            *last = Some(Instant::now());
        }
        let mut r = agent
            .get(format!("{base}/{path}"))
            .query("fmt", "json")
            .query_pairs(params.iter().copied())
            .call()
            .map_err(|e| format!("Couldn't reach MusicBrainz: {e}"))?;
        match r.status().as_u16() {
            200 => {
                let body = r
                    .body_mut()
                    .with_config()
                    .limit(50 * 1024 * 1024)
                    .read_to_string()
                    .map_err(|e| format!("Couldn't read MusicBrainz's answer: {e}"))?;
                return serde_json::from_str(&body).map_err(|_| "MusicBrainz's answer didn't make sense".into());
            }
            404 => return Err("MusicBrainz has nothing with that ID".into()),
            // Busy. They ask clients to slow down rather than give up.
            429 | 503 => thread::sleep(Duration::from_secs(2 << attempt)),
            n => return Err(format!("MusicBrainz answered with an error, {n}")),
        }
    }
    Err("MusicBrainz is busy. Try again in a minute".into())
}

pub fn search(q: &Query) -> Result<Vec<Summary>, String> {
    let v = match q {
        Query::Release(id) => return fetch(id).map(|r| vec![r.summary]),
        Query::Group(id) => {
            get("release", &[("release-group", id), ("inc", "labels+media+artist-credits"), ("limit", "100")])?
        }
        _ => get("release", &[("query", &q.lucene()), ("limit", "50")])?,
    };
    Ok(v["releases"].as_array().into_iter().flatten().map(summary).collect())
}

pub fn fetch(id: &str) -> Result<Release, String> {
    // ureq would write + as %2B, and MusicBrainz reads a space the same way as a plus.
    let v = get(&format!("release/{id}"), &[("inc", "recordings artist-credits labels release-groups media")])?;
    Ok(release(&v))
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn credit(v: &Value) -> Credit {
    let mut c = Credit::default();
    for a in v.as_array().into_iter().flatten() {
        let (name, join) = (text(&a["name"]), text(&a["joinphrase"]));
        let sort = text(&a["artist"]["sort-name"]);
        c.name += &format!("{name}{join}");
        c.sort += &format!("{}{join}", if sort.is_empty() { &name } else { &sort });
        c.names.push(name);
        c.ids.push(text(&a["artist"]["id"]));
    }
    c
}

/// Each different value once, in the order found.
fn unique(items: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in items {
        if !i.is_empty() && !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

fn labels(v: &Value) -> (Vec<String>, Vec<String>) {
    let info = || v["label-info"].as_array().into_iter().flatten();
    (unique(info().map(|l| text(&l["label"]["name"]))), unique(info().map(|l| text(&l["catalog-number"]))))
}

fn summary(v: &Value) -> Summary {
    let media = || v["media"].as_array().into_iter().flatten();
    let mut formats: Vec<(String, usize)> = Vec::new();
    for m in media() {
        let f = text(&m["format"]);
        match formats.last_mut().filter(|l| l.0 == f) {
            Some(l) => l.1 += 1,
            None => formats.push((f, 1)),
        }
    }
    let format = formats
        .iter()
        .filter(|f| !f.0.is_empty())
        .map(|(f, n)| if *n > 1 { format!("{n}×{f}") } else { f.clone() })
        .collect::<Vec<_>>()
        .join(" + ");
    let (labels, catalogues) = labels(v);
    Summary {
        id: text(&v["id"]),
        title: text(&v["title"]),
        artist: credit(&v["artist-credit"]).name,
        date: text(&v["date"]),
        country: text(&v["country"]),
        format,
        label: labels.join(" / "),
        catalogue: catalogues.join(" / "),
        barcode: text(&v["barcode"]),
        note: text(&v["disambiguation"]),
        tracks: media().map(|m| m["track-count"].as_u64().unwrap_or(0) as usize).sum(),
    }
}

fn release(v: &Value) -> Release {
    let whole = credit(&v["artist-credit"]);
    let mut tracks = Vec::new();
    let media: Vec<&Value> = v["media"].as_array().into_iter().flatten().collect();
    for (i, m) in media.iter().enumerate() {
        let disc = m["position"].as_u64().unwrap_or(i as u64 + 1) as u32;
        let hidden = Some(&m["pregap"]).filter(|p| p.is_object());
        for t in hidden.into_iter().chain(m["tracks"].as_array().into_iter().flatten()) {
            let r = &t["recording"];
            let own = [&t["artist-credit"], &r["artist-credit"]].into_iter().map(credit).find(|c| !c.name.is_empty());
            let length = t["length"].as_f64().or(r["length"].as_f64());
            tracks.push(Track {
                id: text(&t["id"]),
                recording: text(&r["id"]),
                title: if t["title"].is_string() { text(&t["title"]) } else { text(&r["title"]) },
                credit: own.unwrap_or_else(|| whole.clone()),
                disc,
                position: t["position"].as_u64().unwrap_or(0) as u32,
                number: text(&t["number"]),
                seconds: length.map(|l| l / 1000.0),
                disc_tracks: m["track-count"].as_u64().unwrap_or(0) as u32,
                format: text(&m["format"]),
            });
        }
    }
    let g = &v["release-group"];
    let more = g["secondary-types"].as_array().into_iter().flatten().map(text);
    let (labels, catalogues) = labels(v);
    Release {
        summary: summary(v),
        credit: whole,
        group: text(&g["id"]),
        first_date: text(&g["first-release-date"]),
        kinds: unique(std::iter::once(text(&g["primary-type"])).chain(more).map(|k| k.to_lowercase())),
        labels,
        catalogues,
        discs: media.len() as u32,
        tracks,
    }
}

/// What's known about a file, for matching.
#[derive(Clone, Debug, Default)]
pub struct Clues {
    pub title: String,
    pub track_id: String,
    pub recording: String,
    pub disc: u32,
    pub track: u32,
    pub seconds: f64,
}

/// How alike two titles are, from 0 to 1, ignoring case and punctuation.
fn alike(a: &str, b: &str) -> f64 {
    let pairs = |s: &str| {
        let c: Vec<char> = s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
        if c.len() < 2 { vec![(c.first().copied().unwrap_or(' '), ' ')] } else { c.windows(2).map(|w| (w[0], w[1])).collect() }
    };
    let (a, mut b) = (pairs(a), pairs(b));
    let total = a.len() + b.len();
    let mut same = 0;
    for p in &a {
        if let Some(i) = b.iter().position(|q| q == p) {
            b.swap_remove(i);
            same += 1;
        }
    }
    2.0 * same as f64 / total as f64
}

fn score(f: &Clues, t: &Track) -> f64 {
    let mut s = 0.0;
    if !f.track_id.is_empty() && f.track_id == t.id {
        s += 100.0;
    }
    if !f.recording.is_empty() && f.recording == t.recording {
        s += 40.0;
    }
    if !f.title.is_empty() {
        s += 40.0 * alike(&f.title, &t.title);
    }
    if f.track > 0 && f.track == t.position && f.disc.max(1) == t.disc {
        s += 20.0;
    }
    if let Some(len) = t.seconds {
        // Needle drops run a little long or short, so be easy on small differences.
        s += match (len - f.seconds).abs() {
            d if d <= 3.0 => 15.0,
            d if d <= 10.0 => 9.0,
            d if d <= 30.0 => 0.0,
            _ => -25.0,
        };
    }
    s
}

/// For each file, which track it is. Files that fit nothing get None.
pub fn pair(files: &[Clues], tracks: &[Track]) -> Vec<Option<usize>> {
    let mut all: Vec<(f64, usize, usize)> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        all.extend(tracks.iter().enumerate().map(|(j, t)| (score(f, t), i, j)));
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let (mut out, mut used) = (vec![None; files.len()], vec![false; tracks.len()]);
    for (s, i, j) in all {
        if s >= 25.0 && out[i].is_none() && !used[j] {
            out[i] = Some(j);
            used[j] = true;
        }
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The shape MusicBrainz sends, cut down.
    pub fn sample() -> Value {
        let track = |n: &str, pos: u32, title: &str, ms: u64| {
            serde_json::json!({"id": format!("track-{n}"), "number": n, "position": pos, "title": title, "length": ms,
                "recording": {"id": format!("rec-{n}"), "title": title, "length": ms + 400}})
        };
        let mut guest = track("B1", 3, "Third Song", 200_000);
        guest["artist-credit"] = serde_json::json!([
            {"name": "The Band", "joinphrase": " feat. ", "artist": {"id": "a1", "sort-name": "Band, The"}},
            {"name": "Guest", "joinphrase": "", "artist": {"id": "a2", "sort-name": "Guest"}}]);
        serde_json::json!({
            "id": "b84ee12a-09ef-421b-82de-0441a926375b", "title": "An Album", "date": "2015-06-01", "country": "GB",
            "barcode": "", "disambiguation": "reissue",
            "artist-credit": [{"name": "The Band", "joinphrase": "", "artist": {"id": "a1", "sort-name": "Band, The"}}],
            "label-info": [{"catalog-number": "ABC 1", "label": {"name": "Label"}}, {"catalog-number": "ABC 1X", "label": {"name": "Label"}}, {"catalog-number": null, "label": null}],
            "release-group": {"id": "rg1", "first-release-date": "1973-03", "primary-type": "Album", "secondary-types": ["Live"]},
            "media": [{"position": 1, "format": "12\" Vinyl", "track-count": 3,
                "tracks": [track("A1", 1, "First Song", 180_000), track("A2", 2, "Second Song", 240_000), guest]}]
        })
    }

    #[test]
    fn reads_a_release() {
        let r = release(&sample());
        assert_eq!(r.summary.details(), "2015-06-01 · GB · 12\" Vinyl · Label ABC 1 / ABC 1X · reissue");
        assert_eq!((r.first_date.as_str(), r.kinds.join(","), r.discs), ("1973-03", "album,live".into(), 1));
        assert_eq!(r.labels, ["Label"]);
        let t = &r.tracks[2];
        assert_eq!((t.credit.name.as_str(), t.credit.sort.as_str()), ("The Band feat. Guest", "Band, The feat. Guest"));
        assert_eq!((t.position, t.number.as_str(), t.seconds, t.credit.ids.len()), (3, "B1", Some(200.0), 2));
        assert_eq!(r.tracks[0].credit.name, "The Band");
        // Nothing is guaranteed to be there.
        assert_eq!(release(&serde_json::json!({})).tracks.len(), 0);
    }

    #[test]
    fn understands_what_is_typed() {
        let id = "b84ee12a-09ef-421b-82de-0441a926375b";
        assert_eq!(Query::read(&format!("https://musicbrainz.org/release/{id}/edits")), Query::Release(id.into()));
        assert_eq!(Query::read(&id.to_uppercase()), Query::Release(id.into()));
        assert_eq!(Query::read(&format!("https://musicbrainz.org/release-group/{id}")), Query::Group(id.into()));
        assert_eq!(Query::read(" é dark side — of the moon, remastered edition "), Query::Words("é dark side — of the moon, remastered edition".into()));
        let q = Query::Album { artist: "AC/DC".into(), album: "\"Live\" OR artist:x".into() }.lucene();
        assert_eq!(q, r#"release:"\"Live\" OR artist:x" AND artist:"AC/DC""#);
        assert!(Query::Words("SHVL 804".into()).lucene().ends_with(r#"OR catno:"SHVL 804""#));
        assert!(Query::Words("5 099902 987613".into()).lucene().ends_with("OR barcode:5099902987613"));
    }

    fn file(title: &str, track: u32, seconds: f64) -> Clues {
        Clues { title: title.into(), track, seconds, ..Clues::default() }
    }

    #[test]
    fn matches_files_to_tracks() {
        let t = release(&sample()).tracks;
        // In the wrong order, one misspelt, one a loose needle drop, one not on the record.
        let files = [file("third song", 0, 207.0), file("Frist Song", 1, 182.0), file("", 2, 241.0), file("Something Else Entirely", 9, 400.0)];
        assert_eq!(pair(&files, &t), [Some(2), Some(0), Some(1), None]);
        // IDs beat misleading titles.
        let known = Clues { title: "First Song".into(), track_id: "track-A2".into(), seconds: 240.0, ..Clues::default() };
        assert_eq!(pair(&[known], &t), [Some(1)]);
        assert!(pair(&[], &t).is_empty() && pair(&files, &[]) == [None, None, None, None]);
    }

    /// `MB_SAMPLES=dir cargo test real_answers -- --ignored` with saved MusicBrainz answers.
    #[test]
    #[ignore]
    fn real_answers() {
        for f in std::fs::read_dir(std::env::var("MB_SAMPLES").unwrap()).unwrap().flatten() {
            if f.file_name().to_string_lossy().starts_with("release") {
                let v: Value = serde_json::from_str(&std::fs::read_to_string(f.path()).unwrap()).unwrap();
                let r = release(&v);
                println!("{:?}: {} / {} / {} / {} tracks / {:?}", f.file_name(), r.summary.title, r.summary.artist, r.summary.details(), r.tracks.len(), r.tracks.first().map(|t| (&t.number, &t.title, &t.credit.name)));
            }
        }
    }
}
