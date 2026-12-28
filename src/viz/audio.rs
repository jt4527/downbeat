//! Listening to mpd's FIFO, and finding the beat.

use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sample {
    S16,
    /// mpd packs 24-bit samples in 32 bits.
    S24,
    S32,
    F32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub rate: u32,
    sample: Sample,
    channels: usize,
}

impl Format {
    /// mpd's own notation: `44100:16:2`. A `*` means unspecified.
    pub fn parse(s: &str) -> Option<Format> {
        let mut p = s.split(':');
        let mut part = |default: &'static str| p.next().map(|v| if v == "*" { default } else { v });
        let rate: u32 = part("44100")?.parse().ok()?;
        let sample = match part("16")? {
            "16" => Sample::S16,
            "24" => Sample::S24,
            "32" => Sample::S32,
            "f" => Sample::F32,
            _ => return None,
        };
        let channels: usize = part("2")?.parse().ok()?;
        ((8000..=768_000).contains(&rate) && (1..=8).contains(&channels)).then_some(Format { rate, sample, channels })
    }

    fn frame_bytes(&self) -> usize {
        self.channels * if self.sample == Sample::S16 { 2 } else { 4 }
    }

    /// Mix every whole frame down to one channel. Leftover bytes stay in `raw`.
    fn decode(&self, raw: &mut Vec<u8>, out: &mut VecDeque<f32>) {
        let whole = raw.len() / self.frame_bytes() * self.frame_bytes();
        let width = self.frame_bytes() / self.channels;
        for frame in raw[..whole].chunks_exact(self.frame_bytes()) {
            let sum: f32 = frame
                .chunks_exact(width)
                .map(|b| match self.sample {
                    Sample::S16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
                    Sample::S24 => ((i32::from_le_bytes([b[0], b[1], b[2], b[3]]) << 8) >> 8) as f32 / 8_388_608.0,
                    Sample::S32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
                    Sample::F32 => Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]])).filter(|v| v.is_finite()).unwrap_or(0.0),
                })
                .sum();
            out.push_back(sum / self.channels as f32);
        }
        raw.drain(..whole);
    }
}

#[derive(Default)]
struct Shared {
    samples: VecDeque<f32>,
    last: Option<Instant>,
    problem: Option<String>,
}

/// Reads the FIFO only while it exists, so other visualisers can use it otherwise.
pub struct Capture {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    started: Instant,
    pub path: PathBuf,
    pub format: Format,
}

impl Capture {
    pub fn start(path: &Path, format: Format) -> Capture {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, q, p) = (shared.clone(), stop.clone(), path.to_path_buf());
        thread::spawn(move || {
            while !q.load(Ordering::Relaxed) {
                if let Err(e) = read(&p, format, &s, &q) {
                    s.lock().unwrap().problem = Some(e);
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        Capture { shared, stop, started: Instant::now(), path: path.to_path_buf(), format }
    }

    /// Take what has arrived, holding back the newest `delay` samples.
    pub fn take(&self, delay: usize) -> Vec<f32> {
        let mut s = self.shared.lock().unwrap();
        // Nothing more is coming, so there's nothing to hold back for.
        let quiet = s.last.is_none_or(|t| t.elapsed() > Duration::from_millis(300));
        let n = if quiet { s.samples.len() } else { s.samples.len().saturating_sub(delay) };
        s.samples.drain(..n).collect()
    }

    pub fn problem(&self) -> Option<String> {
        self.shared.lock().unwrap().problem.clone()
    }

    pub fn silent_for(&self) -> Duration {
        self.shared.lock().unwrap().last.unwrap_or(self.started).elapsed()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn read(path: &Path, format: Format, shared: &Mutex<Shared>, stop: &AtomicBool) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| if e.kind() == ErrorKind::NotFound { "it doesn't exist".into() } else { e.to_string() })?;
    if !f.metadata().is_ok_and(|m| m.file_type().is_fifo()) {
        return Err("it isn't a FIFO".into());
    }
    shared.lock().unwrap().problem = None;
    let mut chunk = [0u8; 16384];
    // Whatever is already waiting was played a while ago.
    while matches!(f.read(&mut chunk), Ok(n) if n == chunk.len()) {}
    let mut raw = Vec::new();
    let mut checked = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        match f.read(&mut chunk) {
            Ok(n) if n > 0 => {
                raw.extend_from_slice(&chunk[..n]);
                let mut s = shared.lock().unwrap();
                format.decode(&mut raw, &mut s.samples);
                s.last = Some(Instant::now());
                let extra = s.samples.len().saturating_sub(format.rate as usize * 3);
                s.samples.drain(..extra);
            }
            Ok(_) => thread::sleep(Duration::from_millis(30)),
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(4)),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
        // mpd makes a new FIFO when it restarts; the old one would stay silent for ever.
        if checked.elapsed() > Duration::from_secs(2) {
            checked = Instant::now();
            use std::os::unix::fs::MetadataExt;
            let same = matches!((f.metadata(), path.metadata()), (Ok(a), Ok(b)) if a.ino() == b.ino() && a.dev() == b.dev());
            if !same {
                return Ok(());
            }
        }
    }
    Ok(())
}

pub const BANDS: usize = 48;
const WINDOW: usize = 2048;
const HOP: usize = 512;

/// What the scenes react to. Everything runs from 0 to 1 unless noted.
#[derive(Clone, Debug)]
pub struct Sound {
    pub bands: [f32; BANDS],
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub level: f32,
    /// Jumps to 1 on a beat, then fades in about a third of a second.
    pub beat: f32,
    /// Set for the one frame in which a beat lands.
    pub hit: bool,
    pub beats: u64,
    /// The latest stretch of waveform, scaled to fill -1 to 1.
    pub wave: Vec<f32>,
}

impl Default for Sound {
    fn default() -> Self {
        Sound {
            bands: [0.0; BANDS],
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            level: 0.0,
            beat: 0.0,
            hit: false,
            beats: 0,
            wave: vec![0.0; 512],
        }
    }
}

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    history: VecDeque<f32>,
    since_hop: usize,
    /// High sample rates are averaged down, so the numbers below hold for all.
    squeeze: usize,
    squeezing: (f32, usize),
    rate: f32,
    previous: Vec<f32>,
    flux: VecDeque<f32>,
    since_beat: usize,
    target: [f32; BANDS],
    peak_db: f32,
    wave_peak: f32,
    fresh: bool,
    idle: f32,
    new_beats: u32,
    pub sound: Sound,
}

impl Analyzer {
    pub fn new(rate: u32) -> Analyzer {
        let squeeze = ((rate as f32 / 48_000.0).round() as usize).max(1);
        Analyzer {
            fft: FftPlanner::new().plan_fft_forward(WINDOW),
            window: (0..WINDOW).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()).collect(),
            history: VecDeque::from(vec![0.0; WINDOW]),
            since_hop: 0,
            squeeze,
            squeezing: (0.0, 0),
            rate: rate as f32 / squeeze as f32,
            previous: vec![0.0; WINDOW / 2],
            flux: VecDeque::new(),
            since_beat: 1000,
            target: [0.0; BANDS],
            peak_db: -30.0,
            wave_peak: 0.05,
            fresh: false,
            idle: 1.0,
            new_beats: 0,
            sound: Sound::default(),
        }
    }

    pub fn feed(&mut self, samples: &[f32]) {
        for s in samples {
            self.squeezing.0 += s;
            self.squeezing.1 += 1;
            if self.squeezing.1 < self.squeeze {
                continue;
            }
            self.history.pop_front();
            self.history.push_back(self.squeezing.0 / self.squeeze as f32);
            self.squeezing = (0.0, 0);
            self.since_hop += 1;
            if self.since_hop == HOP {
                self.since_hop = 0;
                self.hop();
            }
        }
    }

    fn hop(&mut self) {
        let mut buf: Vec<Complex<f32>> =
            self.history.iter().zip(&self.window).map(|(s, w)| Complex::new(s * w, 0.0)).collect();
        self.fft.process(&mut buf);
        let mags: Vec<f32> = buf[..WINDOW / 2].iter().map(|c| c.norm() * 4.0 / WINDOW as f32).collect();
        self.find_beat(&mags);
        self.find_bands(&mags);
    }

    /// A beat is a sudden rise, mostly in the bass, that stands out from the last second and a half.
    fn find_beat(&mut self, mags: &[f32]) {
        let bin = self.rate / WINDOW as f32;
        let mut low = 0.0;
        let mut rest = 0.0;
        for (i, m) in mags.iter().enumerate().skip(1) {
            let loud = (1.0 + 300.0 * m).ln();
            let rise = (loud - self.previous[i]).max(0.0);
            self.previous[i] = loud;
            let hz = i as f32 * bin;
            if hz < 160.0 {
                low += rise;
            } else if hz < 6000.0 {
                rest += rise;
            }
        }
        let flux = low * bin / 160.0 + 0.35 * rest * bin / 6000.0;
        // Judge the previous hop: it is a beat only if it was the top of the rise.
        let hops_per_s = self.rate / HOP as f32;
        self.since_beat += 1;
        let n = self.flux.len();
        if n >= 8 {
            let (before, here) = (self.flux[n - 2], self.flux[n - 1]);
            let mean = self.flux.iter().sum::<f32>() / n as f32;
            let sd = (self.flux.iter().map(|f| (f - mean).powi(2)).sum::<f32>() / n as f32).sqrt();
            let gap = self.since_beat as f32 / hops_per_s;
            if here > before && here >= flux && here > mean + 1.4 * sd && here > 0.16 && gap > 0.23 {
                self.since_beat = 0;
                self.new_beats += 1;
            }
        }
        self.flux.push_back(flux);
        if self.flux.len() > (hops_per_s * 1.5) as usize {
            self.flux.pop_front();
        }
    }

    fn find_bands(&mut self, mags: &[f32]) {
        let bin = self.rate / WINDOW as f32;
        let edge = |i: usize| 40.0 * (14_000.0f32 / 40.0).powf(i as f32 / BANDS as f32) / bin;
        let mut db = [0.0; BANDS];
        for (i, d) in db.iter_mut().enumerate() {
            let (a, b) = (edge(i), edge(i + 1));
            // Low bands are narrower than one bin, so read between the bins.
            let m = if b - a < 1.5 {
                let x = (a + b) / 2.0;
                let k = x as usize;
                let f = x.fract();
                mags[k] * (1.0 - f) + mags[(k + 1).min(mags.len() - 1)] * f
            } else {
                mags[a as usize..(b as usize + 1).min(mags.len())].iter().fold(0.0f32, |p, v| p.max(*v))
            };
            // Music gets quieter as it goes up; lean the other way to fill the picture.
            *d = 20.0 * (m + 1e-7).log10() + 16.0 * i as f32 / BANDS as f32;
        }
        let top = db.iter().copied().fold(f32::MIN, f32::max);
        // Follow the loudness of the track, but never blow up near-silence.
        self.peak_db = top.max(self.peak_db - 0.03).max(-42.0);
        for (t, d) in self.target.iter_mut().zip(db) {
            let v = ((d - self.peak_db + 38.0) / 38.0).clamp(0.0, 1.0).powf(1.4);
            *t = if self.fresh { t.max(v) } else { v };
        }
        self.fresh = true;
    }

    /// Move on by one frame of the picture.
    pub fn advance(&mut self, dt: f32) {
        self.idle = if self.fresh { 0.0 } else { self.idle + dt };
        self.fresh = false;
        if self.idle > 0.15 {
            self.target = [0.0; BANDS];
        }
        let (rise, fall) = (1.0 - (-dt / 0.018).exp(), 1.0 - (-dt / 0.16).exp());
        let s = &mut self.sound;
        for (b, t) in s.bands.iter_mut().zip(self.target) {
            *b += (t - *b) * if t > *b { rise } else { fall };
        }
        let mean = |r: std::ops::Range<usize>, b: &[f32]| b[r.clone()].iter().sum::<f32>() / r.len() as f32;
        s.bass = mean(0..12, &s.bands);
        s.mid = mean(12..32, &s.bands);
        s.treble = mean(32..BANDS, &s.bands);
        s.level = mean(0..BANDS, &s.bands);
        s.hit = self.new_beats > 0;
        s.beats += self.new_beats as u64;
        self.new_beats = 0;
        s.beat = if s.hit { 1.0 } else { s.beat * (-dt / 0.14).exp() };

        let n = s.wave.len();
        if self.idle > 0.15 {
            s.wave.iter_mut().for_each(|w| *w *= (-dt / 0.1).exp());
        } else {
            // Start where the wave crosses zero, so it doesn't jitter.
            let h = self.history.make_contiguous();
            let from = h.len() - 2 * n;
            let start = (from..from + n).find(|&i| h[i] <= 0.0 && h[i + 1] > 0.0).unwrap_or(from);
            let piece = &h[start..start + n];
            let peak = piece.iter().fold(0.0f32, |p, v| p.max(v.abs()));
            self.wave_peak = peak.max(self.wave_peak * (-dt / 1.5).exp()).max(0.02);
            for (w, v) in s.wave.iter_mut().zip(piece) {
                *w = v / self.wave_peak;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 44_100;

    /// Kicks over hiss and a held chord.
    fn track(bpm: f32, seconds: usize, kick: f32, chord: f32) -> Vec<f32> {
        let mut noise = 1u32;
        (0..RATE * seconds)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let since = t % (60.0 / bpm);
                let k = (std::f32::consts::TAU * (50.0 * since + 6.0 * (1.0 - (-since * 30.0).exp()))).sin() * (-since * 14.0).exp();
                let c: f32 = [220.0, 277.2, 329.6].iter().map(|f| (std::f32::consts::TAU * f * t).sin()).sum();
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = noise as f32 / u32::MAX as f32 - 0.5;
                kick * k + chord * c / 3.0 + 0.01 * hiss
            })
            .collect()
    }

    fn beats(samples: &[f32], rate: u32) -> u64 {
        let mut a = Analyzer::new(rate);
        for frame in samples.chunks(rate as usize / 40) {
            a.feed(frame);
            a.advance(1.0 / 40.0);
        }
        a.sound.beats
    }

    #[test]
    fn counts_the_beats() {
        for bpm in [80.0, 120.0, 174.0] {
            let n = beats(&track(bpm, 20, 0.7, 0.2), 44_100) as f32;
            let want = 20.0 * bpm / 60.0;
            assert!((n - want).abs() <= 3.0, "{bpm} bpm: {n} beats, expected about {want}");
        }
    }

    #[test]
    fn hears_them_in_quiet_tracks_too() {
        let n = beats(&track(120.0, 20, 0.08, 0.03), 44_100);
        assert!((36..=43).contains(&n), "{n}");
    }

    #[test]
    fn a_held_note_or_silence_is_not_a_beat() {
        assert!(beats(&track(120.0, 20, 0.0, 0.6), 44_100) <= 1);
        assert_eq!(beats(&vec![0.0; RATE * 5], 44_100), 0);
    }

    #[test]
    fn works_at_high_sample_rates() {
        let high: Vec<f32> = track(120.0, 10, 0.7, 0.2).iter().flat_map(|s| [*s; 4]).collect();
        let n = beats(&high, 176_400);
        assert!((17..=22).contains(&n), "{n}");
    }

    #[test]
    fn settles_when_the_music_stops() {
        let mut a = Analyzer::new(44_100);
        for frame in track(120.0, 3, 0.7, 0.4).chunks(1102) {
            a.feed(frame);
            a.advance(0.025);
        }
        assert!(a.sound.level > 0.1);
        (0..120).for_each(|_| a.advance(0.025));
        assert!(a.sound.level < 0.001 && a.sound.beat < 0.001);
    }

    #[test]
    fn a_low_note_lights_the_low_bands() {
        let mut a = Analyzer::new(44_100);
        for f in [60.0, 5000.0] {
            let s: Vec<f32> = (0..RATE).map(|i| 0.5 * (std::f32::consts::TAU * f * i as f32 / RATE as f32).sin()).collect();
            for c in s.chunks(1102) {
                a.feed(c);
                a.advance(0.025);
            }
            let s = &a.sound;
            assert!(if f < 100.0 { s.bass > s.treble } else { s.treble > s.bass }, "{f}: {} {}", s.bass, s.treble);
        }
    }

    #[test]
    fn formats() {
        assert_eq!(Format::parse("44100:16:2").unwrap().frame_bytes(), 4);
        assert_eq!(Format::parse("48000:f:1").unwrap().sample, Sample::F32);
        assert_eq!(Format::parse("*:*:*"), Format::parse("44100:16:2"));
        for bad in ["", "44100", "44100:12:2", "0:16:2", "44100:16:0"] {
            assert!(Format::parse(bad).is_none(), "{bad}");
        }
        let (mut raw, mut out) = (vec![0, 0x40, 0, 0x40, 1], VecDeque::new());
        Format::parse("44100:16:2").unwrap().decode(&mut raw, &mut out);
        assert_eq!((out.make_contiguous().to_vec(), raw), (vec![0.5], vec![1]));
        let (mut raw, mut out) = (vec![0, 0, 0xC0, 0], VecDeque::new());
        Format::parse("44100:24:1").unwrap().decode(&mut raw, &mut out);
        assert_eq!(out[0], -0.5);
    }

    #[test]
    fn a_missing_or_ordinary_file_is_reported() {
        let f = Format::parse("44100:16:2").unwrap();
        let c = Capture::start(Path::new("/nonexistent/fifo"), f);
        let d = Capture::start(Path::new("/etc/passwd"), f);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(c.problem().as_deref(), Some("it doesn't exist"));
        assert_eq!(d.problem().as_deref(), Some("it isn't a FIFO"));
    }
}
