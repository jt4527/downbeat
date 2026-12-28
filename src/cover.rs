//! The album cover, drawn with quarter-block characters so it works in any terminal.
//! Each cell holds four dots but only two colours, so choosing them well is the work.

use image::{imageops, RgbImage};
use ratatui::buffer::Buffer;
use ratatui::crossterm::terminal::window_size;
use ratatui::layout::Rect;
use ratatui::style::Color;

/// Indexed by which dots are lit: 1 top left, 2 top right, 4 bottom left, 8 bottom right.
const DOTS: [char; 16] = [' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█'];

type Cell = (char, [u8; 3], [u8; 3]);

#[derive(Default)]
pub struct Cover {
    picture: Option<RgbImage>,
    drawn: Option<((u16, u16), Rect, Vec<Cell>)>,
}

/// How many times taller than wide a character is, so that covers come out square.
pub fn cell_shape() -> f32 {
    match window_size() {
        Ok(s) if s.width > 0 && s.height > 0 && s.columns > 0 && s.rows > 0 => {
            let shape = (s.height as f32 / s.rows as f32) / (s.width as f32 / s.columns as f32);
            shape.clamp(1.5, 3.0)
        }
        _ => 2.0,
    }
}

/// The best character and two colours for four dots.
fn cell(dots: [[f32; 3]; 4]) -> Cell {
    let mut best = (f32::MAX, 0, [[0.0; 3]; 2]);
    // The other eight are these with the colours swapped.
    for mask in 0..8usize {
        let mut mean = [[0.0f32; 3]; 2];
        let mut count = [0.0f32; 2];
        for (i, d) in dots.iter().enumerate() {
            let side = mask >> i & 1;
            count[side] += 1.0;
            (0..3).for_each(|k| mean[side][k] += d[k]);
        }
        for side in 0..2 {
            mean[side] = mean[side].map(|v| v / count[side].max(1.0));
        }
        let error: f32 = dots
            .iter()
            .enumerate()
            .map(|(i, d)| (0..3).map(|k| (d[k] - mean[mask >> i & 1][k]).powi(2)).sum::<f32>())
            .sum();
        // Only a real improvement is worth a busier character.
        if error + 0.5 < best.0 {
            best = (error, mask, mean);
        }
    }
    let [back, front] = best.2.map(|c| c.map(|v| v.round() as u8));
    (DOTS[best.1], front, back)
}

impl Cover {
    pub fn set(&mut self, picture: Option<RgbImage>) {
        self.picture = picture.filter(|p| p.width() > 0 && p.height() > 0);
        self.drawn = None;
    }

    /// Returns false if there is no cover.
    pub fn draw(&mut self, area: Rect, buf: &mut Buffer) -> bool {
        let Some(p) = &self.picture else { return false };
        if area.is_empty() {
            return true;
        }
        let size = (area.width, area.height);
        if self.drawn.as_ref().is_none_or(|d| d.0 != size) {
            // Covers that aren't square are centred rather than stretched.
            let (pw, ph) = (p.width() as f32, p.height() as f32);
            let fit = |a: f32, whole: u16| ((whole as f32 * a.min(1.0)).round() as u16).clamp(1, whole);
            let (w, h) = (fit(pw / ph, area.width), fit(ph / pw, area.height));
            let small = imageops::resize(p, w as u32 * 2, h as u32 * 2, imageops::FilterType::Lanczos3);
            let dot = |x: u16, y: u16| small.get_pixel(x as u32, y as u32).0.map(f32::from);
            let cells = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x * 2, y * 2)))
                .map(|(x, y)| cell([dot(x, y), dot(x + 1, y), dot(x, y + 1), dot(x + 1, y + 1)]))
                .collect();
            self.drawn = Some((size, Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h), cells));
        }
        if let Some((_, r, cells)) = &self.drawn {
            for (i, (ch, front, back)) in cells.iter().enumerate() {
                let (x, y) = (i as u16 % r.width, i as u16 / r.width);
                let colour = |c: &[u8; 3]| Color::Rgb(c[0], c[1], c[2]);
                if let Some(c) = buf.cell_mut((area.x + r.x + x, area.y + r.y + y)) {
                    c.set_char(*ch).set_fg(colour(front)).set_bg(colour(back));
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_character_that_matches() {
        let (w, b) = ([255.0; 3], [0.0; 3]);
        // The same picture can be drawn two ways round, so compare the dots themselves.
        for mask in 0..16usize {
            let want: [[f32; 3]; 4] = std::array::from_fn(|i| if mask >> i & 1 == 1 { w } else { b });
            let (ch, front, back) = cell(want);
            let lit = DOTS.iter().position(|d| *d == ch).unwrap();
            for (i, d) in want.iter().enumerate() {
                let got = if lit >> i & 1 == 1 { front } else { back };
                assert_eq!(got.map(f32::from), *d, "mask {mask}");
            }
        }
        assert_eq!(cell([[10.0, 20.0, 30.0]; 4]), (' ', [0; 3], [10, 20, 30]));
    }

    #[test]
    fn any_picture_fits_any_space() {
        for (pw, ph) in [(1, 1), (500, 500), (500, 3), (3, 500)] {
            let mut c = Cover::default();
            c.set(Some(RgbImage::from_pixel(pw, ph, image::Rgb([9, 9, 9]))));
            for (w, h) in [(0, 0), (1, 1), (40, 20), (7, 30)] {
                let mut buf = Buffer::empty(Rect::new(0, 0, 50, 40));
                assert!(c.draw(Rect::new(2, 2, w, h), &mut buf));
            }
        }
        assert!(!Cover::default().draw(Rect::new(0, 0, 4, 4), &mut Buffer::empty(Rect::new(0, 0, 4, 4))));
    }
}
