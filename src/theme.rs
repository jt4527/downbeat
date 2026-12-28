//! Themes: one small file of twelve named colours.

use crate::config;
use ratatui::style::Color;
use std::path::PathBuf;
use std::time::SystemTime;
use std::{fs, io};

pub type Rgb = [u8; 3];

/// The theme whose colours come from the cover of the playing album.
pub const ALBUM_ART: &str = "album-art";

const BUILT_IN: [(&str, &str); 10] = [
    ("midnight", include_str!("../themes/midnight.toml")),
    ("ember", include_str!("../themes/ember.toml")),
    ("moss", include_str!("../themes/moss.toml")),
    ("neon", include_str!("../themes/neon.toml")),
    ("paper", include_str!("../themes/paper.toml")),
    ("mono", include_str!("../themes/mono.toml")),
    ("gruvbox", include_str!("../themes/gruvbox.toml")),
    ("nord", include_str!("../themes/nord.toml")),
    ("catppuccin", include_str!("../themes/catppuccin.toml")),
    ("terminal", include_str!("../themes/terminal.toml")),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub background: Color,
    pub text: Color,
    pub dim: Color,
    pub accent: Color,
    pub selection: Color,
    pub selection_text: Color,
    pub playing: Color,
    pub progress: Color,
    pub border: Color,
    pub love: Color,
    pub warning: Color,
    pub visualiser: Vec<Rgb>,
}

impl Default for Theme {
    fn default() -> Self {
        // The one theme that must stand on its own: others fall back to it.
        let c = |r, g, b| Color::Rgb(r, g, b);
        Theme {
            name: "Midnight".into(),
            background: c(0x0f, 0x11, 0x1a),
            text: c(0xd5, 0xda, 0xf0),
            dim: c(0x6f, 0x78, 0x9b),
            accent: c(0x82, 0xaa, 0xff),
            selection: c(0x26, 0x30, 0x4f),
            selection_text: c(0xff, 0xff, 0xff),
            playing: c(0x7f, 0xdb, 0xca),
            progress: c(0x82, 0xaa, 0xff),
            border: c(0x2a, 0x31, 0x50),
            love: c(0xff, 0x6b, 0x8b),
            warning: c(0xff, 0xcb, 0x6b),
            visualiser: vec![[0x2b, 0x4a, 0xcb], [0x7c, 0x5c, 0xff], [0xff, 0x5f, 0xa2], [0xff, 0xcb, 0x6b]],
        }
    }
}

pub fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim().to_lowercase();
    if let Some(h) = s.strip_prefix('#') {
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let full = match h.len() {
            3 => h.chars().flat_map(|c| [c, c]).collect(),
            6 => h.to_string(),
            _ => return None,
        };
        let n = u32::from_str_radix(&full, 16).ok()?;
        return Some(Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8));
    }
    if let Ok(n) = s.parse::<u8>() {
        return Some(Color::Indexed(n));
    }
    Some(match s.replace('_', "-").as_str() {
        "none" => Color::Reset,
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "white" => Color::Gray,
        "bright-black" => Color::DarkGray,
        "bright-red" => Color::LightRed,
        "bright-green" => Color::LightGreen,
        "bright-yellow" => Color::LightYellow,
        "bright-blue" => Color::LightBlue,
        "bright-magenta" => Color::LightMagenta,
        "bright-cyan" => Color::LightCyan,
        "bright-white" => Color::White,
        _ => return None,
    })
}

/// The visualiser mixes colours, so it needs real numbers even for named ones.
pub fn to_rgb(c: Color) -> Option<Rgb> {
    const BASE: [Rgb; 16] = [
        [0, 0, 0], [205, 49, 49], [13, 188, 121], [229, 229, 16], [36, 114, 200], [188, 63, 188], [17, 168, 205], [229, 229, 229],
        [102, 102, 102], [241, 76, 76], [35, 209, 139], [245, 245, 67], [59, 142, 234], [214, 112, 214], [41, 184, 219], [255, 255, 255],
    ];
    let i = match c {
        Color::Rgb(r, g, b) => return Some([r, g, b]),
        Color::Reset => return None,
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
        Color::Indexed(n) => n,
    };
    Some(match i {
        0..=15 => BASE[i as usize],
        16..=231 => {
            let n = i - 16;
            let f = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            [f(n / 36), f(n / 6 % 6), f(n % 6)]
        }
        _ => [8 + (i - 232) * 10; 3],
    })
}

/// Nearest of the 256 colours, for terminals without full colour.
pub fn to_256(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    let level = |v: u8| if v < 48 { 0 } else if v < 115 { 1 } else { (v - 35) / 40 };
    let cube = 16 + 36 * level(r) + 6 * level(g) + level(b);
    let avg = (r as u16 + g as u16 + b as u16) / 3;
    let grey = 232 + (avg.saturating_sub(3) / 10).min(23) as u8;
    let dist = |i: u8| {
        let [x, y, z] = to_rgb(Color::Indexed(i)).unwrap_or_default();
        [(x, r), (y, g), (z, b)].iter().map(|(p, q)| (*p as i32 - *q as i32).pow(2)).sum::<i32>()
    };
    Color::Indexed(if dist(grey) < dist(cube) { grey } else { cube })
}

impl Theme {
    pub fn parse(text: &str) -> Result<Theme, String> {
        let table: toml::Table = toml::from_str(text).map_err(|e| config::one_line(&e, text))?;
        let mut t = Theme::default();
        let color = |k: &str, v: &toml::Value| {
            v.as_str()
                .and_then(parse_color)
                .ok_or_else(|| format!("{k}: {v} isn't a colour. Use \"#rrggbb\", a name like \"blue\", or \"none\""))
        };
        for (k, v) in &table {
            let slot = match k.as_str() {
                "name" => {
                    t.name = v.as_str().ok_or("name should be text in quotes")?.to_string();
                    continue;
                }
                "visualiser" | "visualizer" => {
                    let list = v.as_array().filter(|a| !a.is_empty()).ok_or("visualiser should be a list of colours")?;
                    let mut out = Vec::new();
                    for c in list {
                        out.push(to_rgb(color(k, c)?).ok_or("visualiser: \"none\" can't be used here")?);
                    }
                    t.visualiser = out;
                    continue;
                }
                "background" => &mut t.background,
                "text" => &mut t.text,
                "dim" => &mut t.dim,
                "accent" => &mut t.accent,
                "selection" => &mut t.selection,
                "selection_text" => &mut t.selection_text,
                "playing" => &mut t.playing,
                "progress" => &mut t.progress,
                "border" => &mut t.border,
                "love" => &mut t.love,
                "warning" => &mut t.warning,
                _ => return Err(format!("{k} isn't one of the theme colours")),
            };
            *slot = color(k, v)?;
        }
        Ok(t)
    }

    pub fn to_toml(&self) -> String {
        let hex = |c: Color| match c {
            Color::Reset => "none".to_string(),
            c => {
                let [r, g, b] = to_rgb(c).unwrap_or_default();
                format!("#{r:02x}{g:02x}{b:02x}")
            }
        };
        let mut s = format!("name = {}\n", toml::Value::from(self.name.as_str()));
        for (k, c) in [
            ("background", self.background),
            ("text", self.text),
            ("dim", self.dim),
            ("accent", self.accent),
            ("selection", self.selection),
            ("selection_text", self.selection_text),
            ("playing", self.playing),
            ("progress", self.progress),
            ("border", self.border),
            ("love", self.love),
            ("warning", self.warning),
        ] {
            s += &format!("{k} = \"{}\"\n", hex(c));
        }
        let v: Vec<String> = self.visualiser.iter().map(|[r, g, b]| format!("\"#{r:02x}{g:02x}{b:02x}\"")).collect();
        s + &format!("visualiser = [{}]\n", v.join(", "))
    }
}

pub struct Entry {
    pub id: String,
    pub label: String,
    pub yours: bool,
}

pub fn themes_dir() -> PathBuf {
    config::dir().join("themes")
}

fn path_of(id: &str) -> PathBuf {
    themes_dir().join(format!("{id}.toml"))
}

/// When the user's own file for this theme last changed.
pub fn modified(id: &str) -> Option<SystemTime> {
    fs::metadata(path_of(id)).ok()?.modified().ok()
}

/// Your own themes first, then the built-in ones. Yours win on a shared name.
pub fn list() -> Vec<Entry> {
    let mut mine: Vec<Entry> = fs::read_dir(themes_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()? != "toml" {
                return None;
            }
            let id = p.file_stem()?.to_str()?.to_string();
            let label = load(&id).map(|t| t.name).unwrap_or_else(|_| id.clone());
            Some(Entry { id, label, yours: true })
        })
        .collect();
    mine.sort_by_key(|e| e.label.to_lowercase());
    let mut out = vec![Entry { id: ALBUM_ART.into(), label: "Album art (follows the cover)".into(), yours: false }];
    let built_in: Vec<Entry> = BUILT_IN
        .iter()
        .filter(|(id, _)| !mine.iter().any(|m| m.id == *id))
        .map(|(id, t)| Entry { id: id.to_string(), label: Theme::parse(t).map(|t| t.name).unwrap_or_default(), yours: false })
        .collect();
    out.extend(mine);
    out.extend(built_in);
    out
}

pub fn load(id: &str) -> Result<Theme, String> {
    if id == ALBUM_ART {
        return Ok(Theme { name: "Album art".into(), ..Theme::default() });
    }
    match fs::read_to_string(path_of(id)) {
        Ok(text) => Theme::parse(&text).map_err(|e| format!("{id}.toml: {e}")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => BUILT_IN
            .iter()
            .find(|(n, _)| *n == id)
            .map(|(_, t)| Theme::parse(t))
            .unwrap_or_else(|| Err(format!("There's no theme called {id}"))),
        Err(e) => Err(format!("{id}.toml: {e}")),
    }
}

/// Save an editable copy under a new name. Returns its id and file.
pub fn copy(theme: &Theme, from: &str) -> io::Result<(String, PathBuf)> {
    let mut n = 1;
    let id = loop {
        let id = if n == 1 { format!("my-{from}") } else { format!("my-{from}-{n}") };
        if !path_of(&id).exists() {
            break id;
        }
        n += 1;
    };
    let text = format!(
        "# Save this file and the player updates straight away.\n# Colours are \"#rrggbb\", a name like \"blue\" or \"bright-red\", or \"none\".\n{}",
        Theme { name: format!("My {}", theme.name), ..theme.clone() }.to_toml()
    );
    let p = path_of(&id);
    config::write_atomic(&p, text.as_bytes(), false)?;
    Ok((id, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::contrast;

    #[test]
    fn built_in_themes_are_complete_and_readable() {
        for (id, text) in BUILT_IN {
            let t = Theme::parse(text).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(toml::from_str::<toml::Table>(text).unwrap().len(), 13, "{id} should set a name and all twelve colours");
            let Some(bg) = to_rgb(t.background) else { continue };
            for (what, c, min) in [("text", t.text, 7.0), ("dim", t.dim, 3.5), ("accent", t.accent, 3.0), ("playing", t.playing, 3.0), ("love", t.love, 3.0), ("warning", t.warning, 3.0)] {
                let got = contrast(to_rgb(c).unwrap(), bg);
                assert!(got >= min, "{id} {what}: {got:.1}");
            }
            assert!(contrast(to_rgb(t.selection_text).unwrap(), to_rgb(t.selection).unwrap()) >= 4.5, "{id} selection");
        }
        assert_eq!(Theme::parse(BUILT_IN[0].1).unwrap(), Theme::default());
    }

    #[test]
    fn a_theme_can_set_just_one_colour() {
        let t = Theme::parse("accent = \"#f00\"").unwrap();
        assert_eq!((t.accent, t.text), (Color::Rgb(255, 0, 0), Theme::default().text));
    }

    #[test]
    fn mistakes_name_the_colour() {
        assert!(Theme::parse("accent = \"blurple\"").unwrap_err().starts_with("accent: \"blurple\" isn't a colour"));
        assert!(Theme::parse("acent = \"red\"").unwrap_err().contains("acent"));
        assert!(Theme::parse("accent = \"#é12\"").is_err());
        assert!(Theme::parse("\naccent = ").unwrap_err().starts_with("line 2"));
    }

    #[test]
    fn copies_read_back_the_same() {
        for (_, text) in BUILT_IN {
            let t = Theme::parse(text).unwrap();
            let again = Theme::parse(&t.to_toml()).unwrap();
            assert_eq!(to_rgb(t.accent), to_rgb(again.accent));
            assert_eq!(t.visualiser, again.visualiser);
        }
    }

    #[test]
    fn falls_back_to_256_colours() {
        assert_eq!(to_256(Color::Rgb(255, 0, 0)), Color::Indexed(196));
        assert_eq!(to_256(Color::Rgb(18, 18, 18)), Color::Indexed(233));
        assert_eq!(to_256(Color::Blue), Color::Blue);
    }
}
