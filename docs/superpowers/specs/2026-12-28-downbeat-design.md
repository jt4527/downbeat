# downbeat: design

**Status:** approach and design approved in conversation, 28 December 2026.

## Why
The user likes ncmpcpp but finds theming awkward, the hotkeys hard to remember
and the visualiser dull. rmpc is close, but they want to build their own.
For one person's daily use on Arch Linux.

## Goals
- **Keys you needn't memorise.** Bottom line shows what works on this screen.
  Space opens a menu of every action, searchable by name, with its key.
  Arrows and mouse work everywhere. Every key can be changed.
- **Easy themes.** One file, twelve named colours. A picker previews live;
  saved edits show at once. Built-ins, plus one made from the album art.
- **A visualiser that hits on the beat.** Full-screen scenes in theme colours,
  one key to switch, and a strip under the other screens.
- **last.fm.** Now playing, love, offline queue, and scrobbling that carries on
  after the player closes.

## Non-goals
Tag editing, lyrics, drawing cover art, replacing mpd, Windows or macOS.

## Anti-goals
Counting a play twice. A visualiser that fakes movement with no audio.

## Approaches
1. **Rust, one program (picked).** Networking and live drawing are easier to get right.
2. C, like the user's editor. More hand-written plumbing for TLS and Unicode.
3. Fork or configure rmpc. Least work, but not the point: they want their own.

## Builder's calls
- Name: `downbeat`.
- One separate background process does *all* scrobbling. The player starts it.
  A lock file guarantees there is only ever one, so nothing is handed over.
- If mpdscribble is running, downbeat does not scrobble and says so.
- The user supplies their own last.fm API key; `downbeat login` walks through it.
- The FIFO path and format are read from mpd.conf where possible.
- Visualiser pixels are half blocks: true colour and square.
- A play counts by last.fm's rule: longer than 30 s, and half played or 4 minutes.
  Time is measured by listening, so seeking doesn't count.
- Enter opens an artist or album and plays a track. `R` replaces the queue.
