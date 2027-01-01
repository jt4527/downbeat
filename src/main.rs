mod app;
mod art;
mod config;
mod cover;
mod cue;
mod gain;
mod keys;
mod lastfm;
mod list;
mod mb;
mod mpd;
mod radio;
mod random;
mod scrobbler;
mod tagger;
mod tags;
mod theme;
mod ui;
mod viz;

use app::{App, Msg};
use config::Config;
use ratatui::crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture};
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::crossterm::execute;
use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

const HELP: &str = "\
downbeat: a terminal player for mpd

  downbeat                    open the player
  downbeat login              connect your last.fm account
  downbeat logout             forget it again
  downbeat status             see how scrobbling is going
  downbeat scrobbler          scrobble without the player (it normally starts by itself)
  downbeat scrobbler --stop   stop scrobbling in the background
  downbeat keys               list every action and its key
  downbeat themes             list the themes

In the player, press Space to see everything you can do.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        [] => player().map_err(|e| e.to_string()),
        ["login"] => login(),
        ["logout"] => logout(),
        ["status"] => status(),
        ["scrobbler"] => scrobbler::run(),
        ["scrobbler", "--stop"] => {
            println!("{}", if scrobbler::stop() { "Stopped." } else { "It wasn't running." });
            Ok(())
        }
        ["keys"] => {
            let (cfg, problem) = Config::load();
            let (keys, warnings) = keys::KeyMap::build(&cfg.keys);
            print!("{}", ui::key_table(&keys));
            problem.iter().chain(&warnings).for_each(|w| eprintln!("\n{w}"));
            Ok(())
        }
        ["themes"] => {
            for e in theme::list() {
                println!("{:<14} {}{}", e.id, e.label, if e.yours { "  (yours)" } else { "" });
            }
            println!("\nYour own go in {}", config::tilde(&theme::themes_dir()));
            Ok(())
        }
        ["--version" | "-V"] => {
            println!("downbeat {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["--help" | "-h" | "help"] => {
            print!("{HELP}");
            Ok(())
        }
        _ => Err(format!("I don't know that command.\n\n{HELP}")),
    };
    if let Err(e) = result {
        eprintln!("{}", e.trim_end());
        std::process::exit(1);
    }
}

/// Some terminals can only show 256 colours, and turn true colour into nonsense.
fn full_colour() -> bool {
    let var = |v: &str| std::env::var(v).unwrap_or_default().to_lowercase();
    let term = var("TERM");
    matches!(var("COLORTERM").as_str(), "truecolor" | "24bit")
        || ["kitty", "alacritty", "foot", "ghostty", "wezterm", "direct"].iter().any(|t| term.contains(t))
}

fn player() -> io::Result<()> {
    if !io::stdout().is_terminal() {
        return Err(io::Error::other("The player needs a terminal to draw in."));
    }
    let (cfg, problem) = Config::load();
    let (tx, rx) = mpsc::channel();
    let mut terminal = ratatui::init();
    // ratatui's own panic hook doesn't know about these two.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        hook(p);
    }));
    execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    let mut app = App::new(&cfg, problem, tx.clone());
    watch_mpd(app.addr.clone(), tx.clone());
    thread::spawn(move || {
        while let Ok(e) = event::read() {
            if tx.send(Msg::Input(e)).is_err() {
                return;
            }
        }
    });

    let full = full_colour();
    let frame = Duration::from_secs_f64(1.0 / cfg.visualiser.fps.clamp(5, 120) as f64);
    let mut next = Instant::now();
    let result = loop {
        app.tick();
        if app.quit {
            break Ok(());
        }
        let animating = app.animating();
        if animating {
            app.viz.step();
        }
        // The terminal shows the frame all at once, so nothing tears.
        let _ = execute!(io::stdout(), BeginSynchronizedUpdate);
        let drawn = terminal.draw(|f| {
            let area = f.area();
            let cursor = ui::draw(&mut app, area, f.buffer_mut());
            if !full {
                for c in &mut f.buffer_mut().content {
                    c.fg = theme::to_256(c.fg);
                    c.bg = theme::to_256(c.bg);
                }
            }
            if let Some(p) = cursor {
                f.set_cursor_position(p);
            }
        });
        let _ = execute!(io::stdout(), EndSynchronizedUpdate);
        if let Err(e) = drawn {
            break Err(e);
        }
        let mut wait = app.until_due();
        if animating {
            let now = Instant::now();
            next = (next + frame).max(now);
            wait = wait.min(next - now);
        }
        if let Ok(m) = rx.recv_timeout(wait) {
            app.handle(m);
            // Catch up before drawing again, so a held key can't fall behind.
            while let Ok(m) = rx.try_recv() {
                app.handle(m);
            }
        }
    };
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    result
}

/// A second connection that waits for mpd to say something changed.
fn watch_mpd(addr: mpd::Addr, tx: Sender<Msg>) {
    thread::spawn(move || loop {
        if let Ok(mut c) = mpd::Client::connect(&addr) {
            if tx.send(Msg::Changed(vec![])).is_err() {
                return;
            }
            while let Ok(what) = c.idle(Duration::from_secs(60)) {
                if !what.is_empty() && tx.send(Msg::Changed(what)).is_err() {
                    return;
                }
            }
            // mpd has gone. Using the other connection now finds that out at once.
            if tx.send(Msg::Changed(vec!["connection".into()])).is_err() {
                return;
            }
        }
        thread::sleep(Duration::from_secs(1));
    });
}

fn ask(question: &str, hidden: bool) -> Result<String, String> {
    print!("{question}");
    let _ = io::stdout().flush();
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    let hide = hidden && unsafe { libc::tcgetattr(0, &mut old) } == 0;
    if hide {
        let mut new = old;
        new.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &new) };
    }
    let mut s = String::new();
    let read = io::stdin().read_line(&mut s);
    if hide {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
        println!();
    }
    match read {
        Ok(0) | Err(_) => Err("Stopped. Nothing was saved.".into()),
        Ok(_) => Ok(s.trim().to_string()),
    }
}

fn login() -> Result<(), String> {
    println!(
        "Connecting downbeat to last.fm takes two steps, once.

1. Get a free API key from https://www.last.fm/api/account/create
   Any application name will do. Leave the callback URL empty.
"
    );
    let api_key = ask("   API key: ", false)?;
    let secret = ask("   Shared secret (it won't show as you type): ", true)?;
    if api_key.is_empty() || secret.is_empty() {
        return Err("I need both of those. Nothing was saved.".into());
    }
    let api = lastfm::Api::new(lastfm::Credentials { api_key, secret, ..Default::default() });
    let token = api.token().map_err(|e| format!("That didn't work: {e}"))?;
    println!("\n2. Open this page and allow access:\n\n   {}\n", api.approve_url(&token));
    let creds = loop {
        ask("   Press Enter when you've done it. ", false)?;
        match api.session(&token) {
            Ok(c) => break c,
            // 14: not approved yet.
            Err(lastfm::Error::Api(14, _)) => println!("   last.fm hasn't seen your approval yet."),
            Err(e) => return Err(format!("That didn't work: {e}")),
        }
    };
    creds.save().map_err(|e| format!("Couldn't save the login: {e}"))?;
    println!("\nLogged in as {}. Scrobbling starts when you next open downbeat.", creds.username);
    if scrobbler::mpdscribble_running() {
        println!(
            "\nmpdscribble is running. downbeat won't scrobble until you stop it, so nothing counts twice.
If it runs as your own service: systemctl --user disable --now mpdscribble"
        );
    }
    Ok(())
}

fn logout() -> Result<(), String> {
    scrobbler::stop();
    match std::fs::remove_file(lastfm::Credentials::path()) {
        Ok(()) => println!("Logged out."),
        Err(e) if e.kind() == io::ErrorKind::NotFound => println!("You weren't logged in."),
        Err(e) => return Err(e.to_string()),
    }
    Ok(())
}

fn status() -> Result<(), String> {
    match lastfm::Credentials::load() {
        Some(c) => println!("last.fm:     logged in as {}", c.username),
        None => println!("last.fm:     not logged in (run: downbeat login)"),
    }
    let on = scrobbler::running();
    println!("Scrobbler:   {}", if on.is_some() { "running" } else { "not running" });
    if scrobbler::mpdscribble_running() {
        println!("mpdscribble: running, so downbeat leaves the scrobbling to it");
    }
    if let Some(r) = scrobbler::Report::read() {
        println!("Waiting:     {}", r.waiting);
        if !r.last.is_empty() {
            println!("Last sent:   {}", r.last);
        }
        if !r.problem.is_empty() {
            println!("Problem:     {}", r.problem);
        }
    }
    Ok(())
}
