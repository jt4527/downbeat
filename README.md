# downbeat

A terminal player for mpd, in the spirit of ncmpcpp and cmus.

- **Keys you don't have to memorise.** The bottom line shows what works here.
  Space opens a searchable menu of everything, with the key beside each action.
- **Easy themes.** Press `t` and scroll: each one shows as you pass it.
- **A visualiser that hits on the beat.** Six scenes. Press `v` for the next one.
- **Album covers** beside the queue, in any terminal. Press `c` to hide them.
- **Internet radio.** Every SomaFM channel to start with, plus any station you add.
- **last.fm built in.** It keeps scrobbling after you close the player, and
  holds on to your plays when you're offline.

## Install

You need Rust and a C compiler (`sudo pacman -S --needed rust base-devel`).
Skip `rust` if you use rustup.

    cargo install --path . --locked
    downbeat

If the command isn't found, add `~/.cargo/bin` to your `PATH`.

It finds mpd by itself: `MPD_HOST` and `MPD_PORT`, then mpd's own socket, then
`localhost:6600`. To set it by hand, see `config.example.toml`.

## Visualiser

It uses the same audio feed as ncmpcpp's, and reads its location from your
`mpd.conf`. If you don't have one yet, add this and restart mpd:

    audio_output {
        type   "fifo"
        name   "Visualiser"
        path   "/tmp/mpd.fifo"
        format "44100:16:2"
    }

Only one program can read the feed at a time, so close ncmpcpp's visualiser first.
`V` shows a strip of it under the lists. If the picture runs ahead of the sound,
raise `delay_ms` in the config.

## Album covers

Covers come from inside the track, or from a picture beside it called something
like `cover`, `folder` or `front`. They hide themselves when the window is narrow.

## Radio

Press `6`, choose a station and press Enter. The track name shows as it changes.
A station takes one place in the queue, and your other music stays there.

The list is `~/.config/downbeat/stations.csv`, made the first time you open the
screen. Add a line with a name, a comma and an address, and it appears at once:

    Jazz,-
    My Station,https://example.com/stream.mp3
    Another,https://example.com/listen.pls

A line with `-` for the address starts a group. If you've used pyradio, its list
works as it is:

    cp ~/.config/pyradio/stations.csv ~/.config/downbeat/

Radio is scrobbled too. Stations don't say how long a track is, so one counts if
you hear it from start to finish, or for four minutes. The one already playing when
you tune in usually won't. To turn this off, press Space and type "radio".

SomaFM is paid for by its listeners: https://somafm.com/support/

## Tagging from MusicBrainz

In the library, press `T` on an album.

1. **Choose the release.** Each shows its date, country, format, label and catalogue
   number. Press `/` to search by other words, a catalogue number or a barcode, or
   paste a MusicBrainz link. An album tagged before goes straight to its release, so
   you can pick up edits made since.
2. **Check the changes**, file by file. `←` and `→` match a file to another track, or
   to none.
3. **Press Enter to save.** Nothing is written before that.

It fills in much the same things as Picard, including the MusicBrainz IDs. What
MusicBrainz doesn't have is left alone, along with genres, comments, covers and
ReplayGain. Files aren't renamed or moved.

Albums kept as one long file with a cue sheet work too: the details go in the sheet,
and the audio file isn't touched. mpd reads the MusicBrainz IDs from there as well.

Each file is changed in a copy, checked, and then swapped in. To put the old tags back,
press Space and type "undo".

## Something random

Press the backtick key, choose songs, albums or artists, type how many, and
press Enter. They go on the end of the queue. Songs already in it are left out.

## ReplayGain

mpd does the levelling, using the ReplayGain tags in your files. Press Space and
type "gain" to see the mode, and Enter to step through off, auto, album and track.
mpd goes back to the setting in `mpd.conf` when it restarts, so put your usual one
there: `replaygain "auto"`

### Measuring it

If your files have no ReplayGain tags, downbeat can add them. It uses rsgain, which
is in the AUR (`paru -S rsgain`). In the library, press `m` on an artist, album or
track. For everything at once, press Space and type "measure". Anything that already
has levels is skipped unless you ask for it to be redone.

Only tags are written: the sound itself isn't touched. The album you're playing is
left until you move on from it.

## last.fm

    downbeat login

You make a free API key on last.fm's site and approve the player once.

**Coming from mpdscribble?** While it is running, downbeat doesn't scrobble, so
nothing is counted twice. When you're ready to switch:

    systemctl --user disable --now mpdscribble

`downbeat status` shows how it's going, and `downbeat scrobbler --stop` ends it.
It starts again the next time you open the player. To scrobble without ever
opening the player, see `contrib/downbeat-scrobbler.service`.

## Your own theme

Press `t`, find one you like and press `e`. That makes a copy in
`~/.config/downbeat/themes`. Open it in an editor: every save shows in the player
at once. There are twelve colours, and any you leave out are filled in:

    name = "Mine"
    background = "none"        # none keeps your terminal's own background
    text = "#d5daf0"
    dim = "#6f789b"
    accent = "#82aaff"
    selection = "#26304f"
    selection_text = "#ffffff"
    playing = "#7fdbca"
    progress = "#82aaff"
    border = "#2a3150"
    love = "#ff6b8b"
    warning = "#ffcb6b"
    visualiser = ["#2b4acb", "#7c5cff", "#ff5fa2", "#ffcb6b"]

## Your own keys

`downbeat keys` lists every action. Set them in `~/.config/downbeat/config.toml`:

    [keys]
    next = ["n", "ctrl+right"]
    love = "L"

## Mouse

Click to select, double-click to play, click or drag the progress bar to seek,
scroll over the bottom to change the volume, right-click for the menu.

## Working on it

`cargo test` runs the tests. To see every scene as a picture:

    SHEET=/tmp/scenes.png THEME=neon cargo test contact_sheet -- --ignored

## Licence

MIT. See [LICENSE](LICENSE).
