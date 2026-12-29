//! Internet radio stations: a file anyone can edit, in the same form as pyradio's.

use crate::config;
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use std::fs;

const STARTER: &str = include_str!("../stations.csv");

#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub name: String,
    pub url: String,
    pub group: String,
}

pub fn file() -> PathBuf {
    config::dir().join("stations.csv")
}

pub fn modified() -> Option<SystemTime> {
    fs::metadata(file()).ok()?.modified().ok()
}

/// The first two fields of a CSV line. Any others are pyradio's and don't matter here.
fn fields(line: &str) -> Option<(String, String)> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let at = out.len() - 1;
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                out[at].push('"');
                chars.next();
            }
            '"' if quoted => quoted = false,
            '"' if out[at].trim().is_empty() => {
                out[at].clear();
                quoted = true;
            }
            ',' if !quoted => out.push(String::new()),
            c => out[at].push(c),
        }
    }
    let mut out = out.into_iter().map(|s| s.trim().to_string());
    Some((out.next()?, out.next()?)).filter(|(a, b)| !a.is_empty() && !b.is_empty())
}

/// Every good line, and what was wrong with the first bad one.
fn parse(text: &str) -> (Vec<Station>, Option<String>) {
    let (mut out, mut problem, mut group) = (Vec::new(), None, String::new());
    for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match fields(line) {
            Some((name, url)) if url == "-" => group = name,
            Some((name, url)) if url.contains("://") => out.push(Station { name, url, group: group.clone() }),
            _ => {
                problem.get_or_insert(format!("stations.csv line {}: this should be a name, a comma, then an address", i + 1));
            }
        }
    }
    (out, problem)
}

/// Makes the file the first time, so there's something to listen to and to edit.
pub fn load() -> (Vec<Station>, Option<String>) {
    match fs::read_to_string(file()) {
        Ok(t) => parse(&t),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let problem = config::write_atomic(&file(), STARTER.as_bytes(), false).err();
            (parse(STARTER).0, problem.map(|e| format!("Couldn't make stations.csv: {e}")))
        }
        Err(e) => (vec![], Some(format!("Couldn't read stations.csv: {e}"))),
    }
}

/// Many stations publish a small file that holds the real address. Follow it if so.
pub fn resolve(url: &str) -> Result<String, String> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    if !path.ends_with(".pls") && !path.ends_with(".m3u") {
        return Ok(url.to_string());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .user_agent(concat!("downbeat/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut r = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    r.body_mut().as_reader().take(64 * 1024).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    first_stream(&String::from_utf8_lossy(&bytes)).ok_or_else(|| "its playlist has no address in it".into())
}

/// The first address in a .pls or .m3u file.
fn first_stream(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .map(|l| match l.split_once('=') {
            Some((k, v)) if k.trim().to_lowercase().starts_with("file") => v.trim(),
            _ => l,
        })
        .find(|l| l.starts_with("http://") || l.starts_with("https://"))
        .map(str::to_string)
}

/// Which station each stream address belongs to, so its name survives a restart.
#[derive(Default)]
pub struct Names(HashMap<String, String>);

impl Names {
    fn path() -> PathBuf {
        config::state_dir().join("radio.json")
    }

    pub fn load() -> Names {
        Names(fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    }

    pub fn get(&self, stream: &str) -> Option<&String> {
        self.0.get(stream)
    }

    pub fn set(&mut self, stream: &str, name: &str) {
        if self.0.insert(stream.into(), name.into()).as_deref() != Some(name) {
            if let Ok(t) = serde_json::to_string(&self.0) {
                let _ = config::write_atomic(&Self::path(), t.as_bytes(), false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pyradio_files() {
        let (s, p) = parse(
            "\u{feff}# name,url,encoding\r\nFirst,http://a/1.pls\r\nJazz,-\n\n\"Blues, \"\"live\"\"\", https://b/x?y=1,utf-8,,\nCafé , http://c/ü\n",
        );
        assert_eq!(p, None);
        let got: Vec<_> = s.iter().map(|s| (s.name.as_str(), s.url.as_str(), s.group.as_str())).collect();
        assert_eq!(
            got,
            [("First", "http://a/1.pls", ""), ("Blues, \"live\"", "https://b/x?y=1", "Jazz"), ("Café", "http://c/ü", "Jazz")]
        );
    }

    #[test]
    fn a_bad_line_is_named_and_the_rest_still_work() {
        let (s, p) = parse("# x\nhttp://only.an/address\nGood,http://a/b\nNo address,\nWords,not a link\n");
        assert_eq!(s.len(), 1);
        assert!(p.unwrap().starts_with("stations.csv line 2"));
    }

    #[test]
    fn the_starter_list_is_sound() {
        let (s, p) = parse(STARTER);
        assert_eq!((s.len(), p), (51, None));
        let mut urls: Vec<_> = s.iter().map(|s| &s.url).collect();
        urls.sort();
        urls.dedup();
        assert_eq!(urls.len(), 51);
    }

    #[test]
    fn finds_the_stream_in_a_playlist() {
        let pls = "[playlist]\r\nnumberofentries=2\r\nFile1=https://ice.example/gs-128\r\nTitle1=GS\r\nFile2=https://b/\r\n";
        assert_eq!(first_stream(pls).as_deref(), Some("https://ice.example/gs-128"));
        assert_eq!(first_stream("#EXTM3U\n#EXTINF:-1,x\nhttp://h/s?a=b\n").as_deref(), Some("http://h/s?a=b"));
        assert_eq!(first_stream("<html>Not found</html>"), None);
        assert_eq!(resolve("http://h/live.mp3?x=.pls").as_deref(), Ok("http://h/live.mp3?x=.pls"));
    }
}
