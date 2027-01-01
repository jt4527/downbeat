//! Every action, its default keys, and the user's changes to them.
//! The hint line, the menu and `downbeat keys` are all built from this table.

use crate::config::KeySetting;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

pub const QUEUE: u8 = 1;
pub const LIBRARY: u8 = 2;
pub const SEARCH: u8 = 4;
pub const PLAYLISTS: u8 = 8;
pub const VISUALISER: u8 = 16;
pub const RADIO: u8 = 32;
const LISTS: u8 = QUEUE | LIBRARY | SEARCH | PLAYLISTS | RADIO;
const ALL: u8 = LISTS | VISUALISER;

macro_rules! actions {
    ($($id:ident $name:literal $label:literal $short:literal $screens:expr, [$($key:literal),*];)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Action { $($id),* }
        /// (action, name in config, label in the menu, short hint, screens, default keys)
        const TABLE: &[(Action, &str, &str, &str, u8, &[&str])] =
            &[$((Action::$id, $name, $label, $short, $screens, &[$($key),*])),*];
    };
}

actions! {
    Menu          "menu"           "Show everything I can do"            "more"     ALL, ["space", "?"];
    Quit          "quit"           "Quit (the music keeps playing)"      "quit"     ALL, ["q", "ctrl+c"];
    PlayPause     "play_pause"     "Play or pause"                       "pause"    ALL, ["p"];
    Stop          "stop"           "Stop"                                "stop"     ALL, ["s"];
    Next          "next"           "Next track"                          "next"     ALL, ["n", ">"];
    Previous      "previous"       "Previous track"                      "previous" ALL, ["b", "<"];
    Forward       "seek_forward"   "Skip forward 5 seconds"              "forward"  ALL, [".", "shift+right"];
    Back          "seek_back"      "Skip back 5 seconds"                 "back"     ALL, [",", "shift+left"];
    Louder        "volume_up"      "Volume up"                           "louder"   ALL, ["+", "="];
    Quieter       "volume_down"    "Volume down"                         "quieter"  ALL, ["-"];
    Repeat        "repeat"         "Repeat: on or off"                   "repeat"   ALL, ["r"];
    Shuffle       "shuffle"        "Shuffle: on or off"                  "shuffle"  ALL, ["z"];
    Single        "single"         "Stop after each track: on or off"    "single"   ALL, [];
    Consume       "consume"        "Remove tracks once played: on or off" "consume" ALL, [];
    Random        "random"         "Add random songs, albums or artists" "random"   ALL, ["`"];
    ReplayGain    "replaygain"     "ReplayGain: level out the volume"    "replaygain" ALL, [];
    Measure       "measure_gain"   "Measure ReplayGain for this artist, album or track" "measure" LIBRARY, ["m"];
    MeasureAll    "measure_all_gain" "Measure ReplayGain for the whole library" "measure all" ALL, [];
    Tag           "tag"            "Tag this album from MusicBrainz"     "tag"      LIBRARY, ["T"];
    UndoTags      "undo_tags"      "Undo the last tagging"               "undo tags" ALL, [];
    Love          "love"           "Love this track on last.fm (or undo)" "love"    ALL, ["f"];
    ScrobbleRadio "scrobble_radio" "Scrobble radio tracks: on or off"    "scrobble radio" ALL, [];
    Themes        "themes"         "Choose a theme"                      "themes"   ALL, ["t"];
    Scene         "scene"          "Next visualiser scene"               "scene"    ALL, ["v"];
    Strip         "strip"          "Show the visualiser under the lists" "strip"    LISTS, ["V"];
    ToQueue       "screen_queue"   "Go to the queue"                     "queue"    ALL, ["1"];
    ToLibrary     "screen_library" "Go to the library"                   "library"  ALL, ["2"];
    ToSearch      "screen_search"  "Go to search"                        "search"   ALL, ["3"];
    ToPlaylists   "screen_playlists" "Go to playlists"                   "playlists" ALL, ["4"];
    ToVisualiser  "screen_visualiser" "Go to the visualiser"             "visualiser" ALL, ["5"];
    ToRadio       "screen_radio"   "Go to the radio"                     "radio"    ALL, ["6"];
    NextScreen    "next_screen"    "Next screen"                         "screen"   ALL, ["tab"];
    PrevScreen    "previous_screen" "Previous screen"                    "screen"   ALL, ["shift+tab"];
    Up            "up"             "Move up"                             "up"       LISTS, ["up", "k"];
    Down          "down"           "Move down"                           "down"     LISTS, ["down", "j"];
    Left          "left"           "Column to the left"                  "left"     LIBRARY | PLAYLISTS, ["left", "h"];
    Right         "right"          "Column to the right"                 "right"    LIBRARY | PLAYLISTS, ["right", "l"];
    PageUp        "page_up"        "Page up"                             "page up"  LISTS, ["pageup"];
    PageDown      "page_down"      "Page down"                           "page down" LISTS, ["pagedown"];
    Top           "top"            "Go to the top"                       "top"      LISTS, ["home", "g"];
    Bottom        "bottom"         "Go to the bottom"                    "bottom"   LISTS, ["end", "G"];
    Open          "open"           "Play the track, or open the item"    "play"     LISTS, ["enter"];
    Add           "add"            "Add to the queue"                    "add"      LIBRARY | SEARCH | PLAYLISTS, ["a"];
    Replace       "replace"        "Play now, replacing the queue"       "play now" LIBRARY | SEARCH | PLAYLISTS, ["R"];
    Filter        "filter"         "Filter this list as you type"        "filter"   LISTS, ["/"];
    Remove        "remove"         "Remove from the queue"               "remove"   QUEUE, ["d", "delete"];
    MoveUp        "move_up"        "Move the track up"                   "move up"  QUEUE, ["K", "ctrl+up"];
    MoveDown      "move_down"      "Move the track down"                 "move down" QUEUE, ["J", "ctrl+down"];
    ToPlaying     "go_to_playing"  "Go to the playing track"             "find playing" QUEUE, ["o"];
    Clear         "clear"          "Clear the queue"                     "clear"    QUEUE, ["C"];
    SaveQueue     "save_queue"     "Save the queue as a playlist"        "save"     QUEUE, ["w"];
    Cover         "cover"          "Show the album cover by the queue"   "cover"    QUEUE, ["c"];
    DeletePlaylist "delete_playlist" "Delete this playlist"              "delete"   PLAYLISTS, ["d", "delete"];
    Update        "update"         "Look for new music"                  "update"   ALL, ["u"];
}

impl Action {
    fn row(self) -> &'static (Action, &'static str, &'static str, &'static str, u8, &'static [&'static str]) {
        &TABLE[self as usize]
    }
    pub fn all() -> impl Iterator<Item = Action> {
        TABLE.iter().map(|r| r.0)
    }
    pub fn name(self) -> &'static str {
        self.row().1
    }
    pub fn label(self) -> &'static str {
        self.row().2
    }
    pub fn short(self) -> &'static str {
        self.row().3
    }
    pub fn screens(self) -> u8 {
        self.row().4
    }
}

/// What the hint line offers on each screen, most useful first.
pub fn hints(screen: u8) -> &'static [Action] {
    use Action::*;
    match screen {
        QUEUE => &[Menu, Open, PlayPause, Remove, Filter, Next, Love, Themes, Quit],
        LIBRARY => &[Menu, Open, Add, Replace, Filter, PlayPause, Tag, Measure, Themes, Quit],
        SEARCH => &[Menu, Open, Add, Replace, Filter, PlayPause, Quit],
        RADIO => &[Menu, Open, PlayPause, Stop, Filter, Louder, Quieter, Love, Quit],
        PLAYLISTS => &[Menu, Open, Add, Replace, DeletePlaylist, PlayPause, Quit],
        _ => &[Menu, Scene, PlayPause, Next, Love, Themes, ToQueue, Quit],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Combo {
    code: KeyCode,
    mods: KeyModifiers,
}

impl Combo {
    /// Terminals disagree on whether a capital also reports shift, so settle on one form.
    fn new(code: KeyCode, mods: KeyModifiers) -> Combo {
        let mut mods = mods & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        if matches!(code, KeyCode::Char(_) | KeyCode::BackTab) {
            mods -= KeyModifiers::SHIFT;
        }
        Combo { code, mods }
    }

    pub fn parse(s: &str) -> Option<Combo> {
        let mut mods = KeyModifiers::NONE;
        let mut rest = s.trim();
        // The key itself may be a plus sign.
        while let Some((m, tail)) = rest.split_once('+').filter(|(m, t)| !m.is_empty() && !t.is_empty()) {
            mods |= match m.to_lowercase().as_str() {
                "ctrl" => KeyModifiers::CONTROL,
                "alt" => KeyModifiers::ALT,
                "shift" => KeyModifiers::SHIFT,
                _ => return None,
            };
            rest = tail;
        }
        let mut chars = rest.chars();
        let code = match (chars.next()?, chars.next()) {
            (c, None) if mods.contains(KeyModifiers::SHIFT) => KeyCode::Char(c.to_ascii_uppercase()),
            (c, None) => KeyCode::Char(c),
            _ => match rest.to_lowercase().as_str() {
                "space" => KeyCode::Char(' '),
                "enter" => KeyCode::Enter,
                "tab" if mods.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
                "tab" => KeyCode::Tab,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                "pageup" => KeyCode::PageUp,
                "pagedown" => KeyCode::PageDown,
                "home" => KeyCode::Home,
                "end" => KeyCode::End,
                "delete" => KeyCode::Delete,
                "insert" => KeyCode::Insert,
                "backspace" => KeyCode::Backspace,
                f => KeyCode::F(f.strip_prefix('f')?.parse().ok().filter(|n| (1..=24).contains(n))?),
            },
        };
        Some(Combo::new(code, mods))
    }
}

impl From<KeyEvent> for Combo {
    fn from(k: KeyEvent) -> Combo {
        Combo::new(k.code, k.modifiers)
    }
}

impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (m, n) in [(KeyModifiers::CONTROL, "Ctrl+"), (KeyModifiers::ALT, "Alt+"), (KeyModifiers::SHIFT, "Shift+")] {
            if self.mods.contains(m) {
                f.write_str(n)?;
            }
        }
        match self.code {
            KeyCode::Char(' ') => f.write_str("Space"),
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::Up => f.write_str("↑"),
            KeyCode::Down => f.write_str("↓"),
            KeyCode::Left => f.write_str("←"),
            KeyCode::Right => f.write_str("→"),
            KeyCode::BackTab => f.write_str("Shift+Tab"),
            KeyCode::PageUp => f.write_str("PgUp"),
            KeyCode::PageDown => f.write_str("PgDn"),
            KeyCode::Delete => f.write_str("Del"),
            KeyCode::F(n) => write!(f, "F{n}"),
            other => write!(f, "{other:?}"),
        }
    }
}

pub struct KeyMap {
    by_key: HashMap<Combo, Vec<Action>>,
    by_action: HashMap<Action, Vec<Combo>>,
}

impl KeyMap {
    /// Also returns a sentence for each setting that couldn't be used.
    pub fn build(custom: &BTreeMap<String, KeySetting>) -> (KeyMap, Vec<String>) {
        let mut warnings = Vec::new();
        let mut chosen: Vec<(Action, Vec<Combo>, bool)> = Vec::new();
        for name in custom.keys() {
            if !Action::all().any(|a| a.name() == name) {
                warnings.push(format!("Keys: there's no action called {name}. `downbeat keys` lists them"));
            }
        }
        for (a, name, _, _, _, defaults) in TABLE {
            match custom.get(*name) {
                Some(set) => {
                    let mut combos = Vec::new();
                    for k in set.list() {
                        match Combo::parse(&k) {
                            Some(c) => combos.push(c),
                            None => warnings.push(format!("Keys: {name} has a key I don't know, \"{k}\"")),
                        }
                    }
                    chosen.push((*a, combos, true));
                }
                None => chosen.push((*a, defaults.iter().filter_map(|k| Combo::parse(k)).collect(), false)),
            }
        }
        let mut map = KeyMap { by_key: HashMap::new(), by_action: HashMap::new() };
        // The user's own keys go first, and take a key from any default that had it.
        chosen.sort_by_key(|c| !c.2);
        for (action, combos, custom) in chosen {
            for c in combos {
                let holders = map.by_key.entry(c).or_default();
                match holders.iter().find(|h| h.screens() & action.screens() != 0) {
                    Some(h) if custom && *h != action => {
                        warnings.push(format!("Keys: {c} is set for both {} and {}", h.name(), action.name()))
                    }
                    Some(_) => {}
                    None => {
                        holders.push(action);
                        map.by_action.entry(action).or_default().push(c);
                    }
                }
            }
        }
        // Without these two there'd be no way to find or leave anything.
        for (a, key) in [(Action::Quit, "ctrl+c"), (Action::Menu, "f1")] {
            if !map.by_action.contains_key(&a) {
                if let Some(c) = Combo::parse(key) {
                    map.by_key.insert(c, vec![a]);
                    map.by_action.insert(a, vec![c]);
                }
            }
        }
        (map, warnings)
    }

    pub fn find(&self, key: KeyEvent, screen: u8) -> Option<Action> {
        self.by_key.get(&key.into())?.iter().copied().find(|a| a.screens() & screen != 0)
    }

    pub fn keys(&self, a: Action) -> &[Combo] {
        self.by_action.get(&a).map_or(&[], |v| v)
    }

    pub fn key_text(&self, a: Action) -> String {
        self.keys(a).iter().map(|c| c.to_string()).collect::<Vec<_>>().join("  ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(s: &str) -> KeyEvent {
        let c = Combo::parse(s).unwrap();
        KeyEvent::new(c.code, c.mods)
    }

    #[test]
    fn default_keys_never_clash() {
        for screen in [QUEUE, LIBRARY, SEARCH, PLAYLISTS, VISUALISER, RADIO] {
            let mut seen = HashMap::new();
            for (a, _, _, _, s, keys) in TABLE.iter().filter(|r| r.4 & screen != 0) {
                assert!(s & screen != 0);
                for k in *keys {
                    let c = Combo::parse(k).unwrap_or_else(|| panic!("{k}"));
                    if let Some(old) = seen.insert(c, a) {
                        panic!("{k} is both {old:?} and {a:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_hint_works_on_its_screen_and_has_a_key() {
        let (map, _) = KeyMap::build(&BTreeMap::new());
        for screen in [QUEUE, LIBRARY, SEARCH, PLAYLISTS, VISUALISER, RADIO] {
            for a in hints(screen) {
                assert!(a.screens() & screen != 0, "{a:?}");
                assert!(!map.keys(*a).is_empty(), "{a:?}");
            }
        }
    }

    #[test]
    fn your_keys_win_over_defaults() {
        let mut c = BTreeMap::new();
        c.insert("next".into(), KeySetting::Many(vec!["p".into(), "ctrl+n".into()]));
        c.insert("stop".into(), KeySetting::One("".into()));
        let (map, w) = KeyMap::build(&c);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(map.find(press("p"), QUEUE), Some(Action::Next));
        assert_eq!(map.find(press("n"), QUEUE), None);
        assert_eq!(map.find(press("s"), QUEUE), None);
        assert!(map.keys(Action::PlayPause).is_empty());
    }

    #[test]
    fn mistakes_are_explained_not_fatal() {
        let mut c = BTreeMap::new();
        c.insert("nxt".into(), KeySetting::One("n".into()));
        c.insert("stop".into(), KeySetting::One("ctrl+blah".into()));
        c.insert("love".into(), KeySetting::One("x".into()));
        c.insert("update".into(), KeySetting::One("x".into()));
        let (map, w) = KeyMap::build(&c);
        assert_eq!(w.len(), 3, "{w:?}");
        assert_eq!(map.find(press("n"), QUEUE), Some(Action::Next));
    }

    #[test]
    fn same_key_can_differ_by_screen() {
        let (map, _) = KeyMap::build(&BTreeMap::new());
        assert_eq!(map.find(press("d"), QUEUE), Some(Action::Remove));
        assert_eq!(map.find(press("d"), PLAYLISTS), Some(Action::DeletePlaylist));
        assert_eq!(map.find(press("d"), LIBRARY), None);
    }

    #[test]
    fn key_names() {
        for (t, shown) in [("+", "+"), ("ctrl++", "Ctrl++"), ("shift+a", "A"), ("SPACE", "Space"), ("shift+tab", "Shift+Tab"), ("f5", "F5")] {
            assert_eq!(Combo::parse(t).unwrap().to_string(), shown);
        }
        for bad in ["", "f99", "nope", "hyper+x"] {
            assert!(Combo::parse(bad).is_none(), "{bad}");
        }
        let shifted = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(Combo::from(shifted), Combo::parse("G").unwrap());
    }

    #[test]
    fn you_can_always_get_out() {
        let mut c = BTreeMap::new();
        c.insert("quit".into(), KeySetting::One("".into()));
        let (map, _) = KeyMap::build(&c);
        assert_eq!(map.find(press("ctrl+c"), VISUALISER), Some(Action::Quit));
    }
}
