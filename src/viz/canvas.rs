//! A picture made of half-block characters: two square pixels to a cell.
//! Scenes add light to it; it is laid over the theme's background at the end.

use crate::theme::Rgb;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

pub type Light = [f32; 3];

#[derive(Default)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    px: Vec<Light>,
}

impl Canvas {
    pub fn resize(&mut self, w: usize, h: usize) {
        if (w, h) != (self.w, self.h) {
            *self = Canvas { w, h, px: vec![[0.0; 3]; w * h] };
        }
    }

    pub fn clear(&mut self) {
        self.px.fill([0.0; 3]);
    }

    /// Dim what's there, to leave trails.
    pub fn fade(&mut self, keep: f32) {
        for p in &mut self.px {
            *p = p.map(|v| (v * keep - 0.002).max(0.0));
        }
    }

    pub fn set(&mut self, x: usize, y: usize, c: Light, k: f32) {
        if x < self.w && y < self.h {
            self.px[y * self.w + x] = c.map(|v| v * k);
        }
    }

    pub fn add(&mut self, x: i32, y: i32, c: Light, k: f32) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            let p = &mut self.px[y as usize * self.w + x as usize];
            (0..3).for_each(|i| p[i] = (p[i] + c[i] * k).min(1.6));
        }
    }

    /// A dot at a fractional position, shared between the pixels it touches.
    pub fn dot(&mut self, x: f32, y: f32, c: Light, k: f32) {
        // Far-off points would overflow the conversion to whole pixels.
        if !(x > -2.0 && y > -2.0 && x < self.w as f32 + 1.0 && y < self.h as f32 + 1.0) {
            return;
        }
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let (ix, iy) = (x.floor() as i32, y.floor() as i32);
        self.add(ix, iy, c, k * (1.0 - fx) * (1.0 - fy));
        self.add(ix + 1, iy, c, k * fx * (1.0 - fy));
        self.add(ix, iy + 1, c, k * (1.0 - fx) * fy);
        self.add(ix + 1, iy + 1, c, k * fx * fy);
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), c: Light, k: f32) {
        let limit = (self.w + self.h) as f32 * 2.0;
        let long = (b.0 - a.0).abs().max((b.1 - a.1).abs()).min(limit);
        let n = long.ceil().max(1.0) as usize;
        for i in 0..n {
            let t = i as f32 / n as f32;
            self.dot(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, c, k);
        }
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, background: Option<Rgb>, palette: &Palette) {
        let bg = background.unwrap_or_default().map(|v| v as f32 / 255.0);
        let light = bg.iter().sum::<f32>() > 1.5;
        let ink = palette.strength();
        // None where there is no light, so the background shows exactly.
        let mix = |x: usize, y: usize| -> Option<Color> {
            let p = self.px.get(y * self.w + x)?;
            let a = p[0].max(p[1]).max(p[2]);
            if a < 0.03 {
                return None;
            }
            if light {
                // Light added to a pale page vanishes, so there it is laid on like ink.
                let cover = (a / ink).min(1.0);
                let v = [0, 1, 2].map(|i| ((bg[i] * (1.0 - cover) + p[i] / a * ink * cover) * 255.0) as u8 & !3);
                return Some(Color::Rgb(v[0], v[1], v[2]));
            }
            // Too bright: keep the hue and drift towards white, as light does.
            let over = (a - 1.0).max(0.0);
            let v: Vec<u8> = (0..3)
                .map(|i| {
                    let lit = p[i] / a.max(1.0) + over * 0.6;
                    // Rounded a little, so barely visible changes aren't redrawn.
                    (((bg[i] * (1.0 - a.min(1.0)) + lit).min(1.0) * 255.0) as u8) & !3
                })
                .collect();
            Some(Color::Rgb(v[0], v[1], v[2]))
        };
        let empty = background.map_or(Color::Reset, |[r, g, b]| Color::Rgb(r, g, b));
        let area = area.intersection(buf.area);
        for cy in 0..(area.height as usize).min(self.h / 2) {
            for cx in 0..(area.width as usize).min(self.w) {
                let (up, down) = (mix(cx, cy * 2), mix(cx, cy * 2 + 1));
                let (ch, fg, back) = match (up, down) {
                    (None, None) => (' ', empty, empty),
                    (Some(u), Some(d)) if u == d => (' ', u, u),
                    (None, Some(d)) => ('▄', d, empty),
                    (Some(u), d) => ('▀', u, d.unwrap_or(empty)),
                };
                buf[(area.x + cx as u16, area.y + cy as u16)].set_char(ch).set_fg(fg).set_bg(back);
            }
        }
    }

    #[cfg(test)]
    pub fn brightness(&self) -> f32 {
        self.px.iter().map(|p| p[0].max(p[1]).max(p[2]).min(1.0)).sum::<f32>() / self.px.len().max(1) as f32
    }

    #[cfg(test)]
    pub fn finite(&self) -> bool {
        self.px.iter().flatten().all(|v| v.is_finite() && *v >= 0.0)
    }
}

pub struct Palette(Vec<Light>);

impl Palette {
    pub fn new(colors: &[Rgb]) -> Palette {
        Palette(colors.iter().map(|c| c.map(|v| v as f32 / 255.0)).collect())
    }

    /// How bright its colours are at full strength, on average.
    fn strength(&self) -> f32 {
        let sum: f32 = self.0.iter().map(|c| c[0].max(c[1]).max(c[2])).sum();
        (sum / self.0.len().max(1) as f32).max(0.05)
    }

    /// 0 is the theme's first visualiser colour, 1 its last.
    pub fn at(&self, t: f32) -> Light {
        let Some(last) = self.0.last() else { return [1.0; 3] };
        let x = t.clamp(0.0, 1.0) * (self.0.len() - 1) as f32;
        let i = x as usize;
        let Some(b) = self.0.get(i + 1) else { return *last };
        let (a, f) = (self.0[i], x.fract());
        [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * f)
    }

    /// Goes there and back, so it can run on without a jump.
    pub fn around(&self, t: f32) -> Light {
        self.at(1.0 - (t.rem_euclid(1.0) * 2.0 - 1.0).abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_keep_their_strength_on_a_light_page() {
        let mut c = Canvas::default();
        c.resize(1, 2);
        let palette = Palette::new(&[[40, 110, 140]]);
        c.set(0, 0, palette.at(0.0), 1.0);
        let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
        c.render(buf.area, &mut buf, Some([246, 242, 232]), &palette);
        let Color::Rgb(r, g, b) = buf[(0, 0)].fg else { panic!() };
        assert!(r.abs_diff(40) < 5 && g.abs_diff(110) < 5 && b.abs_diff(140) < 5, "{r} {g} {b}");
        assert_eq!(buf[(0, 0)].bg, Color::Rgb(246, 242, 232));
    }
}
