//! Settings, and where files live.

use crate::mpd::Addr;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

fn xdg(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
}

pub fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("downbeat")
}

pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("downbeat")
}

pub fn file() -> PathBuf {
    dir().join("config.toml")
}

/// Shorten a path under the home folder for showing on screen.
pub fn tilde(p: &Path) -> String {
    match p.strip_prefix(home()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Write a file so that a crash can't leave half of it.
pub fn write_atomic(path: &Path, data: &[u8], private: bool) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // Follow links, so a config kept in a dotfiles folder stays a link.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mode = if private { 0o600 } else { 0o644 };
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: String,
    pub cover: bool,
    pub mpd: MpdConfig,
    pub visualiser: VisConfig,
    pub lastfm: LastfmConfig,
    pub keys: BTreeMap<String, KeySetting>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: "midnight".into(),
            cover: true,
            mpd: MpdConfig::default(),
            visualiser: VisConfig::default(),
            lastfm: LastfmConfig::default(),
            keys: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MpdConfig {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VisConfig {
    pub scene: String,
    pub strip: bool,
    pub fps: u32,
    pub delay_ms: u32,
    pub fifo: Option<PathBuf>,
    pub format: Option<String>,
}

impl Default for VisConfig {
    fn default() -> Self {
        VisConfig { scene: "mirror".into(), strip: false, fps: 40, delay_ms: 0, fifo: None, format: None }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LastfmConfig {
    pub enabled: bool,
    /// Scrobble internet radio too.
    pub radio: bool,
}

impl Default for LastfmConfig {
    fn default() -> Self {
        LastfmConfig { enabled: true, radio: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum KeySetting {
    One(String),
    Many(Vec<String>),
}

impl KeySetting {
    pub fn list(&self) -> Vec<String> {
        match self {
            KeySetting::One(s) if s.is_empty() => vec![],
            KeySetting::One(s) => vec![s.clone()],
            KeySetting::Many(v) => v.clone(),
        }
    }
}

impl Config {
    /// Always gives a usable config; the string says what was wrong, if anything.
    pub fn load() -> (Config, Option<String>) {
        match fs::read_to_string(file()) {
            Ok(text) => match toml::from_str(&text) {
                Ok(c) => (c, None),
                Err(e) => (Config::default(), Some(format!("config.toml: {}. Using the defaults.", one_line(&e, &text)))),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Config::default(), None),
            Err(e) => (Config::default(), Some(format!("Couldn't read config.toml: {e}"))),
        }
    }

    pub fn addr(&self) -> Addr {
        let env_host = env::var("MPD_HOST").ok().filter(|s| !s.is_empty());
        let env_port = env::var("MPD_PORT").ok().and_then(|p| p.parse().ok());
        let port = self.mpd.port.or(env_port).unwrap_or(6600);
        let mut addr = match self.mpd.host.clone().or(env_host) {
            Some(h) => Addr::parse(&h, port),
            None => {
                let sock = env::var("XDG_RUNTIME_DIR").map(|d| format!("{d}/mpd/socket")).unwrap_or_default();
                let use_socket = self.mpd.port.or(env_port).is_none() && Path::new(&sock).exists();
                Addr::parse(if use_socket { &sock } else { "localhost" }, port)
            }
        };
        if self.mpd.password.is_some() {
            addr.password = self.mpd.password.clone();
        }
        addr
    }
}

/// toml's errors span several lines; keep the line number and the reason.
pub fn one_line(e: &toml::de::Error, text: &str) -> String {
    let reason = e.message().lines().next().unwrap_or("not valid").to_string();
    match e.span() {
        Some(s) => format!("line {}: {reason}", text[..s.start.min(text.len())].matches('\n').count() + 1),
        None => reason,
    }
}

/// Change one setting in config.toml, leaving comments and everything else alone.
pub fn set_value(table: Option<&str>, key: &str, value: toml_edit::Value) -> Result<(), String> {
    let path = file();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let new = edit(&text, table, key, value)?;
    write_atomic(&path, new.as_bytes(), false).map_err(|e| e.to_string())
}

fn edit(text: &str, table: Option<&str>, key: &str, value: toml_edit::Value) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|_| "config.toml has a mistake in it".to_string())?;
    let target = match table {
        None => doc.as_table_mut() as &mut dyn toml_edit::TableLike,
        Some(t) => doc
            .entry(t)
            .or_insert(toml_edit::table())
            .as_table_like_mut()
            .ok_or_else(|| format!("{t} in config.toml isn't a section"))?,
    };
    match target.get_mut(key).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = value;
            *old.decor_mut() = decor;
        }
        None => {
            target.insert(key, toml_edit::Item::Value(value));
        }
    }
    Ok(doc.to_string())
}

fn mpd_conf() -> Option<String> {
    let candidates = [
        xdg("XDG_CONFIG_HOME", ".config").join("mpd/mpd.conf"),
        home().join(".mpdconf"),
        home().join(".mpd/mpd.conf"),
        PathBuf::from("/etc/mpd.conf"),
    ];
    // mpd reads only the first of these that exists.
    candidates.iter().find_map(|p| fs::read_to_string(p).ok())
}

/// The FIFO output from the user's mpd.conf: its path and audio format.
pub fn find_fifo() -> Option<(PathBuf, Option<String>)> {
    parse_fifo(&mpd_conf()?)
}

/// Where mpd.conf says the music is.
pub fn music_dir() -> Option<PathBuf> {
    parse_music_dir(&mpd_conf()?)
}

fn parse_music_dir(text: &str) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("music_directory"))?;
    let p = line.split('"').nth(1)?;
    Some(p.strip_prefix("~/").map_or_else(|| PathBuf::from(p), |r| home().join(r)))
}

fn parse_fifo(text: &str) -> Option<(PathBuf, Option<String>)> {
    let mut block: Option<BTreeMap<String, String>> = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with("audio_output") && !line.starts_with("audio_output_format") {
            block = Some(BTreeMap::new());
        } else if line.starts_with('}') {
            if let Some(b) = block.take() {
                if b.get("type").is_some_and(|t| t == "fifo") {
                    if let Some(p) = b.get("path") {
                        let path = p.strip_prefix("~/").map_or_else(|| PathBuf::from(p), |r| home().join(r));
                        return Some((path, b.get("format").cloned()));
                    }
                }
            }
        } else if let Some(b) = &mut block {
            let mut q = line.splitn(3, '"');
            if let (Some(k), Some(v)) = (q.next(), q.next()) {
                b.insert(k.trim().to_string(), v.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_fifo_among_other_outputs() {
        let t = r#"
audio_output {
    type "pipewire"
    name "PipeWire"
}
# audio_output { type "fifo" path "/no" }
audio_output {
    type   "fifo"  # for the visualiser
    name   "my_fifo"
    path   "/tmp/mpd.fifo"
    format "44100:16:2"
}"#;
        assert_eq!(parse_fifo(t), Some(("/tmp/mpd.fifo".into(), Some("44100:16:2".into()))));
        assert_eq!(parse_fifo("audio_output {\n type \"alsa\"\n}"), None);
    }

    #[test]
    fn finds_the_music() {
        assert_eq!(parse_music_dir("# music_directory \"/no\"\nmusic_directory  \"/srv/My Music\" # x"), Some("/srv/My Music".into()));
        assert_eq!(parse_music_dir("music_directory \"~/Music\""), Some(home().join("Music")));
    }

    #[test]
    fn editing_keeps_comments_and_other_settings() {
        let t = "# mine\ntheme = \"nord\" # nice\n\n[mpd]\nhost = \"x\"\n";
        let out = edit(t, None, "theme", "ember".into()).unwrap();
        assert_eq!(out, "# mine\ntheme = \"ember\" # nice\n\n[mpd]\nhost = \"x\"\n");
        let out = edit(&out, Some("visualiser"), "strip", true.into()).unwrap();
        let c: Config = toml::from_str(&out).unwrap();
        assert!(c.visualiser.strip && c.theme == "ember" && c.mpd.host.as_deref() == Some("x"));
    }

    #[test]
    fn mistakes_name_the_line() {
        let t = "theme = \"nord\"\nthme = 1\n";
        let e = toml::from_str::<Config>(t).unwrap_err();
        assert!(one_line(&e, t).starts_with("line 2: unknown field"), "{}", one_line(&e, t));
    }

    #[test]
    fn the_example_config_is_valid() {
        let c: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        assert_eq!(c.visualiser.fps, VisConfig::default().fps);
    }
}
