//! The visualiser: listens, finds the beat, draws a scene.

pub mod audio;
pub mod canvas;
pub mod scenes;

use crate::theme::{to_rgb, Theme};
use audio::{Analyzer, Capture, Format};
use canvas::{Canvas, Palette};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use scenes::{Frame, Scene, SCENES};
use std::path::PathBuf;
use std::time::Instant;

pub struct Visualiser {
    source: Option<(PathBuf, Format)>,
    delay_ms: u32,
    capture: Option<Capture>,
    analyzer: Analyzer,
    canvas: Canvas,
    scene: Box<dyn Scene>,
    index: usize,
    last: Instant,
    dt: f32,
}

impl Visualiser {
    pub fn new(source: Option<(PathBuf, Format)>, delay_ms: u32, scene: &str) -> Visualiser {
        let index = SCENES.iter().position(|s| s.0 == scene).unwrap_or(0);
        Visualiser {
            analyzer: Analyzer::new(source.as_ref().map_or(44_100, |s| s.1.rate)),
            source,
            delay_ms: delay_ms.min(2500),
            capture: None,
            canvas: Canvas::default(),
            scene: scenes::make(SCENES[index].0),
            index,
            last: Instant::now(),
            dt: 0.0,
        }
    }

    pub fn next_scene(&mut self) -> &'static str {
        self.index = (self.index + 1) % SCENES.len();
        self.scene = scenes::make(SCENES[self.index].0);
        self.canvas.clear();
        SCENES[self.index].1
    }

    pub fn scene_id(&self) -> &'static str {
        SCENES[self.index].0
    }

    /// Listen only while there's something to show.
    pub fn listen(&mut self, on: bool) {
        match (&self.source, on, self.capture.is_some()) {
            (Some((path, format)), true, false) => {
                self.capture = Some(Capture::start(path, *format));
                self.last = Instant::now();
            }
            (_, false, true) => self.capture = None,
            _ => {}
        }
    }

    /// Why nothing is moving, if music is playing and it should be.
    pub fn trouble(&self) -> Option<String> {
        let Some(c) = &self.capture else { return Some(String::new()) };
        if let Some(p) = c.problem() {
            return Some(format!("mpd's audio feed, {}: {p}.", c.path.display()));
        }
        (c.silent_for().as_secs() >= 3).then(|| {
            format!("No audio is arriving at {}. Is that output turned on, and is another visualiser reading it?", c.path.display())
        })
    }

    pub fn step(&mut self) {
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        if let Some(c) = &self.capture {
            let samples = c.take((c.format.rate as u64 * self.delay_ms as u64 / 1000) as usize);
            self.analyzer.feed(&samples);
        }
        self.analyzer.advance(dt);
        self.dt = dt;
    }

    pub fn draw(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.canvas.resize(area.width as usize, area.height as usize * 2);
        if self.canvas.w == 0 || self.canvas.h == 0 {
            return;
        }
        let palette = Palette::new(&theme.visualiser);
        self.scene.draw(&mut self.canvas, &Frame { sound: &self.analyzer.sound, palette: &palette, dt: self.dt });
        self.canvas.render(area, buf, to_rgb(theme.background), &palette);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audio::Sound;

    fn loud(hit: bool) -> Sound {
        let mut s = Sound { bass: 0.7, mid: 0.5, treble: 0.4, level: 0.5, beat: if hit { 1.0 } else { 0.2 }, hit, ..Sound::default() };
        s.bands.iter_mut().enumerate().for_each(|(i, b)| *b = 0.8 - i as f32 / 80.0);
        s.wave.iter_mut().enumerate().for_each(|(i, w)| *w = (i as f32 / 20.0).sin());
        s
    }

    #[test]
    fn every_scene_draws_at_every_size() {
        let palette = Palette::new(&Theme::default().visualiser);
        for (id, _) in SCENES {
            let mut scene = scenes::make(id);
            let mut c = Canvas::default();
            for (w, h) in [(1, 2), (2, 2), (3, 16), (80, 48), (400, 2), (7, 200), (240, 130)] {
                c.resize(w, h);
                for i in 0..60 {
                    scene.draw(&mut c, &Frame { sound: &loud(i % 20 == 0), palette: &palette, dt: 0.025 });
                }
                assert!(c.finite(), "{id} at {w}x{h}");
                if w >= 80 && h >= 48 {
                    assert!(c.brightness() > 0.01, "{id} is blank at {w}x{h}");
                }
            }
        }
    }

    /// The point of the thing: a beat has to change the picture.
    #[test]
    fn every_scene_jumps_on_the_beat() {
        let palette = Palette::new(&Theme::default().visualiser);
        for (id, _) in SCENES {
            let run = |with_beat: bool| {
                let mut scene = scenes::make(id);
                let mut c = Canvas::default();
                c.resize(120, 80);
                let mut calm = loud(false);
                calm.beat = 0.0;
                for _ in 0..40 {
                    scene.draw(&mut c, &Frame { sound: &calm, palette: &palette, dt: 0.025 });
                }
                for i in 0..5 {
                    let s = if with_beat { Sound { hit: i == 0, beat: 0.85f32.powi(i), ..calm.clone() } } else { calm.clone() };
                    scene.draw(&mut c, &Frame { sound: &s, palette: &palette, dt: 0.025 });
                }
                c.brightness()
            };
            let (with, without) = (run(true), run(false));
            assert!(with > without * 1.05, "{id}: {with} against {without}");
        }
    }

    #[test]
    fn gives_up_politely_without_a_source() {
        let mut v = Visualiser::new(None, 0, "nonsense");
        v.listen(true);
        v.step();
        v.draw(Rect::new(0, 0, 10, 4), &mut Buffer::empty(Rect::new(0, 0, 10, 4)), &Theme::default());
        assert!(v.trouble().is_some());
        assert_eq!(v.scene_id(), "mirror");
    }

    /// `SHEET=/tmp/x.png cargo test contact_sheet -- --ignored` to look at the scenes.
    #[test]
    #[ignore]
    fn contact_sheet() {
        let id = std::env::var("THEME").unwrap_or("midnight".into());
        let theme = crate::theme::load(&id).unwrap();
        let (w, h, zoom) = (120u16, 34u16, 4u32);
        let mut sheet = image::RgbImage::new(w as u32 * zoom * 3, h as u32 * 2 * zoom * SCENES.len() as u32);
        for (row, (id, _)) in SCENES.iter().enumerate() {
            let mut v = Visualiser::new(None, 0, id);
            let mut shots = 0;
            for frame in 0..260 {
                // A kick, a bass line and a tune, at 120 beats a minute.
                let samples: Vec<f32> = (0..1102).map(|i| {
                    let t = (frame * 1102 + i) as f32 / 44_100.0;
                    let since = t % 0.5;
                    let tau = std::f32::consts::TAU;
                    let saw = |f: f32| ((t * f).fract() - 0.5) * 2.0;
                    let note = [220.0, 261.6, 329.6, 392.0, 523.2][(t * 4.0) as usize * 7 % 5];
                    0.6 * (tau * (50.0 * since + 6.0 * (1.0 - (-since * 30.0).exp()))).sin() * (-since * 12.0).exp()
                        + 0.12 * saw([55.0, 65.4, 49.0][(t / 2.0) as usize % 3])
                        + 0.12 * saw(note) * (-(t % 0.25) * 6.0).exp()
                        + 0.1 * (saw(9173.0) * saw(6121.0)) * (-(t % 0.25) * 25.0).exp()
                }).collect();
                v.analyzer.feed(&samples);
                v.analyzer.advance(0.025);
                v.dt = 0.025;
                let area = Rect::new(0, 0, w, h);
                let mut buf = Buffer::empty(area);
                v.draw(area, &mut buf, &theme);
                if frame > 200 && shots < 3 && (shots > 0 || v.analyzer.sound.hit) && [0, 4, 9][shots] <= frame % 100 {
                    if shots == 0 || frame % 5 == 0 {
                        for y in 0..h as u32 * 2 * zoom {
                            for x in 0..w as u32 * zoom {
                                let cell = &buf[((x / zoom) as u16, (y / zoom / 2) as u16)];
                                let upper = y / zoom % 2 == 0;
                                let on = match cell.symbol() { "▀" => upper, "▄" => !upper, _ => false };
                                let c = to_rgb(if on { cell.fg } else { cell.bg }).unwrap_or([0; 3]);
                                sheet.put_pixel(x + shots as u32 * w as u32 * zoom, y + row as u32 * h as u32 * 2 * zoom, image::Rgb(c));
                            }
                        }
                        shots += 1;
                    }
                }
            }
        }
        sheet.save(std::env::var("SHEET").unwrap()).unwrap();
    }
}
