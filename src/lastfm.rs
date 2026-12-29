//! Talking to last.fm.

use crate::config;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// A listen, as last.fm wants to hear about it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Play {
    pub artist: String,
    pub title: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub album_artist: String,
    #[serde(default)]
    pub track: String,
    /// Zero for radio, which doesn't say.
    pub duration: u32,
    /// When it began, in Unix time.
    pub started: u64,
    #[serde(default)]
    pub radio: bool,
}

impl Play {
    /// Empty when unknown, and empty values aren't sent.
    fn duration_text(&self) -> String {
        if self.duration == 0 { String::new() } else { self.duration.to_string() }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Credentials {
    pub api_key: String,
    pub secret: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub username: String,
}

impl Credentials {
    pub fn path() -> PathBuf {
        config::dir().join("lastfm.toml")
    }

    /// Only a finished login counts.
    pub fn load() -> Option<Credentials> {
        let c: Credentials = toml::from_str(&std::fs::read_to_string(Self::path()).ok()?).ok()?;
        (!c.api_key.is_empty() && !c.secret.is_empty() && !c.session.is_empty()).then_some(c)
    }

    pub fn save(&self) -> std::io::Result<()> {
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        config::write_atomic(&Self::path(), text.as_bytes(), true)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    Network(String),
    Api(i64, String),
}

impl Error {
    /// Worth sending the same thing again later.
    pub fn temporary(&self) -> bool {
        matches!(self, Error::Network(_) | Error::Api(8 | 11 | 16 | 29, _))
    }
    pub fn needs_login(&self) -> bool {
        matches!(self, Error::Api(4 | 9 | 10 | 13 | 14 | 26, _))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Network(m) => write!(f, "couldn't reach last.fm ({m})"),
            Error::Api(_, m) => write!(f, "last.fm said: {m}"),
        }
    }
}

type Params = Vec<(String, String)>;

/// last.fm's signature: every parameter in order of name, then the secret, hashed.
fn sign(params: &Params, secret: &str) -> String {
    let mut sorted: Vec<_> = params.iter().collect();
    sorted.sort();
    let mut h = Md5::new();
    for (k, v) in sorted {
        h.update(k.as_bytes());
        h.update(v.as_bytes());
    }
    h.update(secret.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub struct Api {
    agent: ureq::Agent,
    url: String,
    creds: Credentials,
}

impl Api {
    pub fn new(creds: Credentials) -> Api {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            // Errors arrive as JSON with an error status; read them ourselves.
            .http_status_as_error(false)
            .user_agent(concat!("downbeat/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let url = std::env::var("DOWNBEAT_LASTFM_URL").unwrap_or_else(|_| "https://ws.audioscrobbler.com/2.0/".into());
        Api { agent, url, creds }
    }

    fn call(&self, method: &str, params: &[(&str, &str)], session: bool) -> Result<Value, Error> {
        let mut p: Params = params.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        p.push(("method".into(), method.into()));
        p.push(("api_key".into(), self.creds.api_key.clone()));
        if session {
            p.push(("sk".into(), self.creds.session.clone()));
        }
        p.push(("api_sig".into(), sign(&p, &self.creds.secret)));
        p.push(("format".into(), "json".into()));
        let mut r = self
            .agent
            .post(&self.url)
            .send_form(p.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .map_err(|e| Error::Network(e.to_string()))?;
        let status = r.status();
        let body = r.body_mut().read_to_string().map_err(|e| Error::Network(e.to_string()))?;
        let v: Value = serde_json::from_str(&body).map_err(|_| Error::Network(format!("unexpected answer, status {}", status.as_u16())))?;
        if let Some(code) = v["error"].as_i64() {
            return Err(Error::Api(code, v["message"].as_str().unwrap_or("unknown error").to_string()));
        }
        if !status.is_success() {
            return Err(Error::Network(format!("status {}", status.as_u16())));
        }
        Ok(v)
    }

    pub fn token(&self) -> Result<String, Error> {
        let v = self.call("auth.getToken", &[], false)?;
        v["token"].as_str().map(str::to_string).ok_or_else(|| Error::Network("no token in the answer".into()))
    }

    pub fn approve_url(&self, token: &str) -> String {
        format!("https://www.last.fm/api/auth/?api_key={}&token={token}", self.creds.api_key)
    }

    /// Finish logging in, once the user has approved the token in a browser.
    pub fn session(&self, token: &str) -> Result<Credentials, Error> {
        let v = self.call("auth.getSession", &[("token", token)], false)?;
        let get = |k: &str| v["session"][k].as_str().unwrap_or("").to_string();
        let c = Credentials { session: get("key"), username: get("name"), ..self.creds.clone() };
        if c.session.is_empty() { Err(Error::Network("no session in the answer".into())) } else { Ok(c) }
    }

    pub fn now_playing(&self, p: &Play) -> Result<(), Error> {
        let d = p.duration_text();
        self.call(
            "track.updateNowPlaying",
            &[
                ("artist", &p.artist),
                ("track", &p.title),
                ("album", &p.album),
                ("albumArtist", &p.album_artist),
                ("trackNumber", &p.track),
                ("duration", &d),
            ],
            true,
        )
        .map(|_| ())
    }

    /// At most fifty at a time: last.fm's limit.
    pub fn scrobble(&self, plays: &[Play]) -> Result<(), Error> {
        let mut p: Vec<(String, String)> = Vec::new();
        for (i, s) in plays.iter().enumerate() {
            for (k, v) in [
                ("artist", s.artist.clone()),
                ("track", s.title.clone()),
                ("album", s.album.clone()),
                ("albumArtist", s.album_artist.clone()),
                ("trackNumber", s.track.clone()),
                ("duration", s.duration_text()),
                // last.fm asks to be told when a station chose the track, not the listener.
                ("chosenByUser", if s.radio { "0".into() } else { String::new() }),
                ("timestamp", s.started.to_string()),
            ] {
                p.push((format!("{k}[{i}]"), v));
            }
        }
        let p: Vec<(&str, &str)> = p.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        self.call("track.scrobble", &p, true).map(|_| ())
    }

    pub fn is_loved(&self, artist: &str, title: &str) -> Result<bool, Error> {
        let user = self.creds.username.clone();
        let v = self.call("track.getInfo", &[("artist", artist), ("track", title), ("username", &user)], false)?;
        let l = &v["track"]["userloved"];
        Ok(l.as_str() == Some("1") || l.as_i64() == Some(1))
    }

    pub fn love(&self, artist: &str, title: &str, on: bool) -> Result<(), Error> {
        self.call(if on { "track.love" } else { "track.unlove" }, &[("artist", artist), ("track", title)], true).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_is_in_name_order_with_the_secret_last() {
        let p = vec![("method".into(), "auth.getSession".into()), ("api_key".into(), "xxx".into()), ("token".into(), "yyé".into())];
        // printf 'api_keyxxxmethodauth.getSessiontokenyyésecret' | md5sum
        assert_eq!(sign(&p, "secret"), "4f0c319ba967487513c5f31fb9dcd90d");
    }

    #[test]
    fn knows_what_to_retry() {
        assert!(Error::Network("x".into()).temporary());
        assert!(Error::Api(16, "x".into()).temporary());
        assert!(Error::Api(9, "x".into()).needs_login() && !Error::Api(9, "x".into()).temporary());
        assert!(!Error::Api(6, "x".into()).temporary());
    }
}
