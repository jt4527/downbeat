//! Making a theme from an album cover.

use crate::mpd::{Addr, Client};
use crate::theme::{Rgb, Theme};
use ratatui::style::Color;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

pub struct Art {
    pub theme: Theme,
    pub picture: image::RgbImage,
}

/// Fetch the cover for a track: the one in the file, else the one in its folder.
pub fn fetch(addr: &Addr, uri: &str) -> Option<Vec<u8>> {
    let mut c = Client::connect(addr).ok()?;
    // Pictures come in pieces; the default piece is only 8 kB. Older mpd lacks this.
    let _ = c.run("binarylimit 262144");
    ["readpicture", "albumart"].iter().find_map(|cmd| c.binary(cmd, uri).ok().filter(|d| !d.is_empty())).or_else(|| {
        // mpd only looks for files called "cover". Others are common, so look ourselves if we can.
        beside(&music_root(&mut c, addr)?.join(uri))
    })
}

/// Where the music is, if it's on this computer.
pub fn music_root(c: &mut Client, addr: &Addr) -> Option<std::path::PathBuf> {
    let told = c.run("config").ok().and_then(|p| p.into_iter().find(|(k, _)| k == "music_directory"));
    told.map(|(_, v)| v.into()).or_else(crate::config::music_dir).filter(|_| addr.is_local())
}

/// A picture in the same folder as the track that looks like its cover.
fn beside(track: &Path) -> Option<Vec<u8>> {
    // A track from a cue sheet is "inside" the sheet, so look beside that.
    let folder = track.ancestors().skip(1).take(2).find(|p| p.is_dir())?;
    let mut found: Vec<(usize, std::path::PathBuf)> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_lowercase();
            let name = p.file_stem()?.to_str()?.to_lowercase();
            let rank = ["cover", "folder", "front", "album"].iter().position(|n| name.contains(n))?;
            matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp").then_some((rank, p))
        })
        .collect();
    found.sort();
    let (_, p) = found.into_iter().next()?;
    std::fs::metadata(&p).ok().filter(|m| m.len() < 32 * 1024 * 1024)?;
    std::fs::read(p).ok()
}

pub fn read(data: &[u8]) -> Option<Art> {
    let mut reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    // Plenty for a terminal, and quick to resize when the window changes.
    let picture = reader.decode().ok()?.thumbnail(500, 500).to_rgb8();
    let small = image::imageops::thumbnail(&picture, 80.min(picture.width()), 80.min(picture.height()));
    let theme = theme_from_pixels(&small.pixels().map(|p| p.0).collect::<Vec<_>>());
    Some(Art { theme, picture })
}

fn luminance(c: Rgb) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn to_hsl(c: Rgb) -> [f32; 3] {
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-5 {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-5);
    let h = if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    [h / 6.0, s.min(1.0), l]
}

fn from_hsl([h, s, l]: [f32; 3]) -> Rgb {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h * 12.0).rem_euclid(12.0);
        ((l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0).round() as u8
    };
    [f(0.0), f(8.0), f(4.0)]
}

/// Lighten until it can be read against `bg`.
fn readable(c: Rgb, bg: Rgb, min: f32) -> Rgb {
    let mut hsl = to_hsl(c);
    let mut out = c;
    while contrast(out, bg) < min && hsl[2] < 1.0 {
        hsl[2] = (hsl[2] + 0.02).min(1.0);
        out = from_hsl(hsl);
    }
    out
}

fn theme_from_pixels(px: &[Rgb]) -> Theme {
    // Group similar colours, then use each group's average.
    let mut groups: HashMap<[u8; 3], ([u32; 3], u32)> = HashMap::new();
    for p in px {
        let g = groups.entry(p.map(|v| v >> 5)).or_default();
        (0..3).for_each(|i| g.0[i] += p[i] as u32);
        g.1 += 1;
    }
    let mut found: Vec<(Rgb, f32)> =
        groups.values().map(|(sum, n)| (sum.map(|v| (v / n) as u8), *n as f32 / px.len() as f32)).collect();
    // The order of a hash map changes from run to run; the theme shouldn't.
    found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

    let main = found.first().map_or([20, 20, 30], |f| f.0);
    let [h, s, _] = to_hsl(main);
    let bg = from_hsl([h, s.min(0.35), 0.075]);
    let selection = from_hsl([h, s.min(0.4), 0.22]);

    // Vivid colours that cover a fair bit of the picture, each a different hue.
    let mut vivid = found.clone();
    let score = |(c, share): &(Rgb, f32)| {
        let [_, s, l] = to_hsl(*c);
        s * (1.0 - (2.0 * l - 1.1).abs()).max(0.0) * share.powf(0.3)
    };
    vivid.sort_by(|a, b| score(b).total_cmp(&score(a)).then(a.0.cmp(&b.0)));
    let mut picks: Vec<Rgb> = Vec::new();
    for (c, _) in &vivid {
        let hue = to_hsl(*c)[0];
        let fresh = picks.iter().all(|p| {
            let d = (to_hsl(*p)[0] - hue).abs();
            d.min(1.0 - d) > 0.09
        });
        if fresh && score(&(*c, 1.0)) > 0.12 {
            picks.push(*c);
        }
        if picks.len() == 3 {
            break;
        }
    }
    if picks.is_empty() {
        picks.push([200, 200, 200]);
    }
    let first = to_hsl(picks[0]);
    while picks.len() < 3 {
        // A cover in one colour: stay in it, and vary the lightness.
        let k = picks.len() as f32;
        picks.push(from_hsl([(first[0] + 0.04 * k).fract(), first[1], (0.55 + 0.12 * k).min(0.85)]));
    }
    let color = |c: Rgb| Color::Rgb(c[0], c[1], c[2]);
    let accent = readable(picks[0], bg, 4.5);
    let mut visualiser: Vec<Rgb> = picks.iter().map(|c| readable(*c, bg, 3.0)).collect();
    visualiser.sort_by(|a, b| luminance(*a).total_cmp(&luminance(*b)));
    let top = to_hsl(visualiser[2]);
    visualiser.push(from_hsl([top[0], top[1], (top[2] + 0.2).min(0.92)]));
    Theme {
        name: "Album art".into(),
        background: color(bg),
        text: color(readable(from_hsl([h, 0.2, 0.88]), bg, 7.0)),
        dim: color(readable(from_hsl([h, 0.15, 0.5]), bg, 4.0)),
        accent: color(accent),
        selection: color(selection),
        selection_text: Color::Rgb(255, 255, 255),
        playing: color(readable(picks[1], bg, 4.5)),
        progress: color(accent),
        border: color(from_hsl([h, s.min(0.3), 0.2])),
        visualiser,
        ..Theme::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::to_rgb;

    #[test]
    fn any_cover_gives_readable_text() {
        let covers: [Vec<Rgb>; 6] = [
            vec![[0, 0, 0]; 50],
            vec![[255, 255, 255]; 50],
            vec![[255, 240, 0]; 50],
            vec![[0, 0, 255]; 50],
            (0..=255).map(|i| [i, 255 - i, 128]).collect(),
            vec![],
        ];
        for px in covers {
            let t = theme_from_pixels(&px);
            let bg = to_rgb(t.background).unwrap();
            for c in [t.text, t.accent, t.playing] {
                assert!(contrast(to_rgb(c).unwrap(), bg) >= 4.5, "{t:?}");
            }
            assert!(contrast(to_rgb(t.dim).unwrap(), bg) >= 3.9);
            assert!(contrast([255; 3], to_rgb(t.selection).unwrap()) >= 4.5);
        }
    }

    #[test]
    fn picks_up_the_colours_that_stand_out() {
        let mut px = vec![[18, 24, 60]; 800];
        px.extend(vec![[230, 60, 40]; 120]);
        let t = theme_from_pixels(&px);
        let [r, g, b] = to_rgb(t.accent).unwrap();
        assert!(r > 180 && r > g && r > b, "{:?}", t.accent);
        let [r, _, b] = to_rgb(t.background).unwrap();
        assert!(b > r);
    }

    #[test]
    fn hsl_there_and_back() {
        for c in [[255, 0, 0], [12, 200, 99], [7, 7, 7], [250, 128, 255]] {
            let back = from_hsl(to_hsl(c));
            assert!((0..3).all(|i| (back[i] as i32 - c[i] as i32).abs() <= 1), "{c:?} {back:?}");
        }
    }

    #[test]
    fn finds_covers_mpd_does_not_look_for() {
        let d = std::env::temp_dir().join(format!("downbeat-art-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Back.jpg", "Folder.JPG", "AlbumArtSmall.jpg", "notes.txt"] {
            std::fs::write(d.join(f), f).unwrap();
        }
        assert_eq!(beside(&d.join("01.flac")).unwrap(), b"Folder.JPG");
        std::fs::remove_dir_all(&d).unwrap();
        assert!(beside(&d.join("01.flac")).is_none());
    }

    #[test]
    fn rubbish_is_not_a_picture() {
        assert!(read(b"not a picture").is_none());
    }
}
