//! The scenes. Each draws one frame from what it hears.

use super::audio::{Sound, BANDS};
use super::canvas::{Canvas, Palette};
use std::collections::VecDeque;
use std::f32::consts::TAU;

pub struct Frame<'a> {
    pub sound: &'a Sound,
    pub palette: &'a Palette,
    pub dt: f32,
}

pub trait Scene {
    fn draw(&mut self, c: &mut Canvas, f: &Frame);
}

/// (name in the config, name on screen)
pub const SCENES: [(&str, &str); 6] = [
    ("mirror", "Mirror"),
    ("fireworks", "Fireworks"),
    ("warp", "Warp"),
    ("plasma", "Plasma"),
    ("pulse", "Pulse"),
    ("horizon", "Horizon"),
];

pub fn make(name: &str) -> Box<dyn Scene> {
    match name {
        "fireworks" => Box::new(Fireworks::default()),
        "warp" => Box::new(Warp::default()),
        "plasma" => Box::new(Plasma::default()),
        "pulse" => Box::new(Pulse::default()),
        "horizon" => Box::new(Horizon::default()),
        _ => Box::new(Mirror::default()),
    }
}

/// Small and repeatable; nothing here needs better.
struct Dice(u32);

impl Default for Dice {
    fn default() -> Self {
        Dice(0x9E37_79B9)
    }
}

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }
    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.roll()
    }
}

fn band_at(s: &Sound, t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0) * (BANDS - 1) as f32;
    let i = x as usize;
    let next = s.bands[(i + 1).min(BANDS - 1)];
    s.bands[i] + (next - s.bands[i]) * x.fract()
}

/// Bars growing from the middle in all four directions, bass at the centre.
#[derive(Default)]
struct Mirror {
    caps: Vec<(f32, f32)>,
}

impl Scene for Mirror {
    fn draw(&mut self, c: &mut Canvas, f: &Frame) {
        c.clear();
        let step = if c.w >= 90 { 3 } else { 2 };
        let half = (c.w / 2).div_ceil(step).max(1);
        self.caps.resize(half, (0.0, 0.0));
        let middle = c.h as f32 / 2.0;
        let punch = 0.82 + 0.18 * f.sound.beat;
        for i in 0..half {
            let v = band_at(f.sound, i as f32 / half as f32) * punch;
            let (cap, speed) = &mut self.caps[i];
            if v >= *cap {
                (*cap, *speed) = (v, 0.0);
            } else {
                *speed += 1.6 * f.dt;
                *cap = (*cap - *speed * f.dt).max(0.0);
            }
            let reach = v * (middle - 1.0).max(0.0);
            let cap_at = *cap * (middle - 1.0).max(0.0);
            for px in 0..step - 1 {
                let x = i * step + px;
                for (ok, x) in [(true, c.w / 2 + x), (x < c.w / 2, (c.w / 2).wrapping_sub(x + 1))] {
                    if !ok {
                        continue;
                    }
                    for y in 0..reach.ceil() as usize {
                        let h = y as f32 / middle;
                        let edge = (reach - y as f32).min(1.0);
                        let colour = f.palette.at(h * 1.1 + 0.12 * f.sound.beat);
                        let k = edge * (0.72 + 0.3 * h + 0.35 * f.sound.beat);
                        c.set(x, middle as usize + y, colour, k * 0.8);
                        if middle as usize > y {
                            c.set(x, middle as usize - 1 - y, colour, k);
                        }
                    }
                    if *cap > 0.02 {
                        let colour = f.palette.at(1.0);
                        c.add(x as i32, (middle - 1.0 - cap_at) as i32, colour, 0.75);
                        c.add(x as i32, (middle + cap_at) as i32, colour, 0.5);
                    }
                }
            }
        }
    }
}

struct Spark {
    at: (f32, f32),
    speed: (f32, f32),
    life: f32,
    fade: f32,
    colour: f32,
}

/// Every beat is a shell.
#[derive(Default)]
struct Fireworks {
    sparks: Vec<Spark>,
    dice: Dice,
}

impl Scene for Fireworks {
    fn draw(&mut self, c: &mut Canvas, f: &Frame) {
        c.fade((-f.dt / 0.11).exp());
        let (w, h) = (c.w as f32, c.h as f32);
        let size = h.min(w * 0.7);
        let d = &mut self.dice;
        if f.sound.hit && self.sparks.len() < 2500 {
            let centre = (d.between(0.15, 0.85) * w, d.between(0.18, 0.6) * h);
            let colour = d.roll();
            let force = size * (0.55 + 0.7 * f.sound.bass);
            let n = (size * 1.6) as usize + 24;
            for i in 0..n {
                let a = TAU * i as f32 / n as f32 + d.between(-0.05, 0.05);
                // Two shells in one, the inner a different colour.
                let inner = i % 3 == 0;
                let v = force * if inner { d.between(0.35, 0.5) } else { d.between(0.8, 1.0) };
                self.sparks.push(Spark {
                    at: centre,
                    speed: (a.cos() * v, a.sin() * v),
                    life: 1.0,
                    fade: d.between(0.8, 1.4),
                    colour: if inner { (colour + 0.45).fract() } else { colour },
                });
            }
            for y in -2..=2i32 {
                for x in -2..=2i32 {
                    c.add(centre.0 as i32 + x, centre.1 as i32 + y, f.palette.at(1.0), 1.2 / (1 + x * x + y * y) as f32);
                }
            }
        }
        // Embers rising with the higher notes.
        let wanted = f.sound.treble * w * f.dt * 0.9;
        if d.roll() < wanted {
            self.sparks.push(Spark {
                at: (d.roll() * w, h),
                speed: (d.between(-0.05, 0.05) * size, -d.between(0.4, 0.75) * size),
                life: 0.7,
                fade: 0.6,
                colour: d.between(0.5, 1.0),
            });
        }
        let drag = (-1.9 * f.dt).exp();
        for s in &mut self.sparks {
            let before = s.at;
            s.speed.0 *= drag;
            s.speed.1 = s.speed.1 * drag + size * 0.28 * f.dt;
            s.at.0 += s.speed.0 * f.dt;
            s.at.1 += s.speed.1 * f.dt;
            s.life -= s.fade * f.dt;
            let k = s.life.max(0.0);
            c.line(before, s.at, f.palette.at(s.colour * (0.5 + 0.5 * k)), 0.25 + 0.8 * k);
        }
        self.sparks.retain(|s| s.life > 0.0 && s.at.1 < h + 2.0);
    }
}

/// Flying through stars, thrown forward by each beat.
#[derive(Default)]
struct Warp {
    stars: Vec<(f32, f32, f32, f32)>,
    speed: f32,
    turn: f32,
    dice: Dice,
}

impl Scene for Warp {
    fn draw(&mut self, c: &mut Canvas, f: &Frame) {
        c.fade((-f.dt / 0.05).exp());
        let (w, h) = (c.w as f32, c.h as f32);
        let want = (c.w * c.h / 34).clamp(40, 900);
        let d = &mut self.dice;
        while self.stars.len() < want {
            self.stars.push((d.between(-1.0, 1.0), d.between(-1.0, 1.0), d.between(0.05, 1.0), d.roll()));
        }
        self.stars.truncate(want);
        let target = 0.06 + 0.5 * f.sound.level;
        self.speed += (target - self.speed) * (1.0 - (-f.dt / 0.3).exp());
        if f.sound.hit {
            self.speed += 0.9 + 0.8 * f.sound.bass;
        }
        self.turn += (0.05 + 0.5 * f.sound.mid) * f.dt;
        let (sin, cos) = (self.turn * 0.4).sin_cos();
        let scale = w.max(h) * 0.42;
        let place = |x: f32, y: f32, z: f32| {
            let (x, y) = (x * cos - y * sin, x * sin + y * cos);
            (w / 2.0 + x / z * scale * 0.55, h / 2.0 + y / z * scale * 0.55)
        };
        for s in &mut self.stars {
            let old = place(s.0, s.1, s.2);
            s.2 -= self.speed * f.dt;
            let gone = s.2 <= 0.03 || old.0 < -9.0 || old.1 < -9.0 || old.0 > w + 9.0 || old.1 > h + 9.0;
            if gone {
                *s = (d.between(-1.0, 1.0), d.between(-1.0, 1.0), d.between(0.75, 1.0), d.roll());
                continue;
            }
            let new = place(s.0, s.1, s.2);
            let near = 1.0 - s.2;
            // Longer streaks than the true motion: it reads as speed.
            let tail = (new.0 + (old.0 - new.0) * 2.2, new.1 + (old.1 - new.1) * 2.2);
            let colour = f.palette.at(near * 0.75 + 0.25 * s.3);
            c.line(tail, new, colour, 0.12 + 0.75 * near * near + 0.25 * f.sound.beat * near);
            c.dot(new.0, new.1, colour, 0.3 + 0.7 * near);
        }
    }
}

/// Slow liquid colour. Bass swells it, beats send a ripple through.
#[derive(Default)]
struct Plasma {
    t: f32,
    ripples: Vec<(f32, f32, f32)>,
    dice: Dice,
}

impl Scene for Plasma {
    fn draw(&mut self, c: &mut Canvas, f: &Frame) {
        let s = f.sound;
        self.t += f.dt * (0.25 + 1.5 * s.level + 1.2 * s.beat);
        if s.hit {
            self.ripples.push((self.dice.between(0.2, 0.8), self.dice.between(0.2, 0.8), 0.0));
        }
        self.ripples.iter_mut().for_each(|r| r.2 += f.dt);
        self.ripples.retain(|r| r.2 < 1.3);
        let (w, h) = (c.w as f32, c.h as f32);
        let size = w.max(h * 1.6).max(1.0);
        let t = self.t;
        let glow = 0.16 + 0.75 * s.level + 0.5 * s.bass * s.bass + 0.16 * s.beat;
        for y in 0..c.h {
            for x in 0..c.w {
                let (u, v) = ((x as f32 - w / 2.0) / size * 7.0, (y as f32 - h / 2.0) / size * 7.0);
                let mut a = (u * 1.3 + t).sin() + (v * 1.7 - t * 0.8).sin() + ((u + v) * 0.9 + t * 0.6).sin();
                let (cu, cv) = (u + 1.6 * (t * 0.31).sin(), v + 1.1 * (t * 0.43).cos());
                a += ((cu * cu + cv * cv).sqrt() * (1.9 + 1.1 * s.bass) - t * 1.4).sin();
                let mut lift = 0.0;
                for r in &self.ripples {
                    let (dx, dy) = (x as f32 - r.0 * w, y as f32 - r.1 * h);
                    let away = ((dx * dx + dy * dy).sqrt() / size - r.2 * 0.75) * 26.0;
                    if away.abs() < 3.0 {
                        lift += (-away * away).exp() * (1.0 - r.2 / 1.3);
                    }
                }
                // Dark valleys keep it from being a wall of colour.
                let ridge = 0.5 + 0.5 * (a * 1.6).sin();
                c.set(x, y, f.palette.around(a * 0.11 + t * 0.03 + lift * 0.15), glow * (0.12 + 0.88 * ridge * ridge) + 0.5 * lift);
            }
        }
    }
}

/// The waveform bent into a ring, with a shock wave on each beat.
#[derive(Default)]
struct Pulse {
    rings: Vec<(f32, f32)>,
    turn: f32,
    swell: f32,
}

impl Scene for Pulse {
    fn draw(&mut self, c: &mut Canvas, f: &Frame) {
        c.fade((-f.dt / 0.07).exp());
        let s = f.sound;
        let (cx, cy) = (c.w as f32 / 2.0, c.h as f32 / 2.0);
        let size = cx.min(cy);
        self.turn += f.dt * (0.15 + 0.6 * s.mid);
        self.swell += (s.bass * 0.18 + s.beat * 0.16 - self.swell) * (1.0 - (-f.dt / 0.04).exp());
        let base = size * (0.42 + self.swell);
        if s.hit {
            self.rings.push((base / size.max(1.0), 1.0));
        }
        for (r, k) in &mut self.rings {
            *r += f.dt * 1.5;
            *k -= f.dt * 0.95;
            let n = (TAU * *r * size) as usize + 8;
            for i in 0..n {
                let (sin, cos) = (TAU * i as f32 / n as f32).sin_cos();
                c.dot(cx + cos * *r * size, cy + sin * *r * size, f.palette.at(k.max(0.0)), 0.4 * k.max(0.0));
            }
        }
        self.rings.retain(|r| r.1 > 0.0);
        // Spikes from the spectrum, symmetrical so that the ring closes.
        let spokes = ((size * 1.7) as usize).clamp(24, 128);
        for i in 0..spokes {
            let t = i as f32 / spokes as f32;
            let v = band_at(s, 1.0 - (t * 2.0 - 1.0).abs());
            let (sin, cos) = (TAU * t + self.turn).sin_cos();
            let (a, b) = (base * 1.1, base * 1.1 + v * size * 0.5);
            c.line((cx + cos * a, cy + sin * a), (cx + cos * b, cy + sin * b), f.palette.at(0.25 + 0.75 * v), 0.4 * v + 0.15 * s.beat);
        }
        let n = s.wave.len();
        let point = |i: usize| {
            // Blend the two ends so there's no gap where they meet.
            let t = i as f32 / n as f32;
            let blend = ((t - 0.85) / 0.15).clamp(0.0, 1.0);
            let v = s.wave[i % n] * (1.0 - blend) + s.wave[0] * blend;
            let r = base * (0.9 + 0.22 * v);
            let (sin, cos) = (TAU * t - self.turn).sin_cos();
            (cx + cos * r, cy + sin * r)
        };
        let each = (n / ((size * 7.0) as usize).max(48)).max(1);
        for i in (0..n).step_by(each) {
            c.line(point(i), point(i + each), f.palette.at(0.55 + 0.45 * s.beat), 0.45 + 0.3 * s.beat);
        }
    }
}

/// The spectrum as mountains rolling towards you, under a sun that jumps.
#[derive(Default)]
struct Horizon {
    rows: VecDeque<[f32; 24]>,
    travel: f32,
}

const ROWS: usize = 22;

impl Scene for Horizon {
    fn draw(&mut self, c: &mut Canvas, f: &Frame) {
        c.clear();
        let s = f.sound;
        let (w, h) = (c.w as f32, c.h as f32);
        while self.rows.len() < ROWS {
            self.rows.push_back([0.0; 24]);
        }
        self.travel += f.dt * (2.5 + 7.0 * s.level + 5.0 * s.beat);
        while self.travel >= 1.0 {
            self.travel -= 1.0;
            let mut row = [0.0; 24];
            for (i, r) in row.iter_mut().enumerate() {
                *r = band_at(s, i as f32 / 23.0) * (0.75 + 0.45 * s.beat);
            }
            self.rows.push_front(row);
            self.rows.truncate(ROWS);
        }
        let skyline = h * 0.46;
        let radius = h * (0.27 + 0.05 * s.bass + 0.06 * s.beat);
        let sun = (w / 2.0, skyline - radius * 0.35);
        for y in 0..skyline as usize {
            for x in 0..c.w {
                let (dx, dy) = (x as f32 + 0.5 - sun.0, y as f32 + 0.5 - sun.1);
                let away = (dx * dx + dy * dy).sqrt();
                let up = 1.0 - (dy + radius) / (2.0 * radius);
                let gap = up < 0.55 && (up * 17.0).fract() < 0.55 - up;
                let edge = (radius - away).clamp(0.0, 1.0);
                if edge > 0.0 && !gap {
                    c.set(x, y, f.palette.at(0.35 + 0.65 * up), edge * (0.72 + 0.4 * s.beat));
                } else {
                    let halo = (1.0 - (away - radius) / (h * 0.5)).clamp(0.0, 1.0);
                    c.set(x, y, f.palette.at(0.3), halo * halo * (0.1 + 0.3 * s.beat));
                }
            }
        }
        // Nearest first; each row only draws above the ones in front of it.
        let mut top = vec![h; c.w];
        for i in (0..ROWS).rev() {
            let depth = (i as f32 + self.travel) / ROWS as f32;
            let near = depth * depth;
            let floor = skyline + (h - skyline) * (0.04 + 1.05 * near);
            let k = (0.15 + depth).min(1.0);
            let mut before: Option<f32> = None;
            for x in 0..c.w {
                // Bass at the edges, a flat road up the middle.
                let side = ((x as f32 + 0.5 - w / 2.0) / (w / 2.0)) / (0.45 + 0.75 * near);
                let out = side.abs();
                let row = &self.rows[i];
                let q = ((1.0 - (out - 0.12) / 1.5).clamp(0.0, 1.0)) * 22.0;
                let v = row[q as usize] + (row[(q as usize + 1).min(23)] - row[q as usize]) * q.fract();
                let rise = ((out - 0.1) / 0.3).clamp(0.0, 1.0);
                let y = floor - v * rise * h * (0.07 + 0.32 * near);
                if y < top[x] {
                    let colour = f.palette.at(0.15 + 0.85 * v * rise);
                    // Solid ground hides the sun behind it.
                    for fill in y.max(0.0) as usize..(top[x].min(h) as usize) {
                        c.set(x, fill, colour, 0.1 * k);
                    }
                    let from = before.unwrap_or(y).clamp(y - 6.0, y + 6.0);
                    let (a, b) = (from.min(y), from.max(y).min(top[x]));
                    c.dot(x as f32, y, colour, k * (0.75 + 0.35 * s.beat));
                    for step in (a.ceil() as i32)..(b as i32) {
                        c.add(x as i32, step, colour, k * 0.45);
                    }
                    top[x] = y;
                }
                before = Some(y);
            }
        }
    }
}
