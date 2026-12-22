<p align="center">
  <img src="assets/icon.png" width="120" alt="Grab Lab icon">
</p>

<h1 align="center">Grab Lab</h1>

<p align="center">
  Find the <b>tempo (BPM)</b> and <b>key</b> of any song, and grab songs from YouTube Music, in one small desktop app.<br>
  Made by <b>Taal Lab</b>. Written in Rust.
</p>

---

## What it does

- **Analyzes songs**: drop one or many audio files (MP3, WAV, FLAC, M4A, AAC, OGG) and get the BPM and musical key, with the Camelot code for DJ mixing.
- **Downloads from YouTube Music**: paste one or many links (or just type a song name). Downloads are queued, converted to MP3 and analyzed automatically.
- **Shows the best guesses, not just one**: tempo and key are hard to get right automatically, so every result has three clickable tempo choices and three clickable key choices. One click fixes a wrong guess, and the correction is saved.
- **Remembers everything**: every scan goes into a searchable **Library** (title, artist or movie, BPM, key, Camelot). Sort and filter by BPM, key, major or minor.
- **Drag into your DAW**: drag a song from the app straight into FL Studio, Ableton, Logic or any folder (Windows and macOS).
- **Names your files for you**: `Song.mp3` becomes `105 Em Song.mp3` after scanning (turn this off in Settings).
- **No duplicates**: download the same song twice and the app shows the saved result instead of downloading again.
- **Keeps its tools up to date**: yt-dlp, deno and ffmpeg are installed and updated automatically (can be switched off).
- **Private**: all analysis runs on your computer. Nothing is uploaded.

Built with the Indian film and devotional music scene in mind: it handles 3/4, 6/8, 7/8 and triplet feels, and shows Hindi, Tamil and other Indian-script titles.

## Install

Download the installer for your system from the **[Releases](../../releases)** page.

| System | File | Notes |
|---|---|---|
| Windows 10 / 11 | `Grab Lab_..._x64-setup.exe` | If Windows says "Windows protected your PC", click **More info → Run anyway**. The app is not code-signed yet. |
| macOS (Apple Silicon or Intel) | `Grab Lab_....dmg` | Run `brew install ffmpeg` once. First launch: right-click the app → **Open**. |
| Linux (Ubuntu / Debian) | `grab-lab_....deb` | Run `sudo apt install ffmpeg` once, then `sudo apt install ./grab-lab_*.deb`. |

On Windows, yt-dlp, deno and ffmpeg are downloaded automatically the first time you use the app, so you need an internet connection then.

## How to use

1. **Analyze a file**: drag it onto the drop zone, or click the zone to browse. Several files at once is fine.
2. **Download a song**: paste a YouTube Music link into the box at the top and press **Download** (or Enter). Paste more links while others are downloading; they wait in the queue.
3. **Fix a wrong answer**: click another tempo or key button on the result card. The file name and the Library update to match.
4. **Copy the BPM**: click the blue BPM badge. It is copied to the clipboard.
5. **Use it in your DAW**: drag the song title from a result card into your DAW's project.
6. **Browse the Library**: search, sort and filter everything you have scanned.

### Settings

| Setting | What it does |
|---|---|
| Update tools automatically | Checks yt-dlp, deno and ffmpeg every time the app opens. |
| Download folder | Where new downloads are saved (default: `Music/Grab Lab`). |
| Rename files after scanning | Adds the BPM and key to the file name, like `105 Em name.mp3`. |

## How accurate is it?

Honest numbers, measured on a personal test set of about 50 songs, mostly Indian film and devotional music, labeled with Tunebat:

| | First guess is right | Right answer is among the 3 choices |
|---|---|---|
| **Tempo (BPM)** | about 65% | about 90% |
| **Key** | about 60% | about 80% |

Music is ambiguous: the same song can be felt at 70 or 140 BPM, or sit between a major key and its minor twin. That is why the app shows three choices instead of pretending to be certain. Expect to click a button on roughly one song in three.

How it works, briefly:

- **Tempo**: a multi-band onset detector, then autocorrelation with a tempo prior, then a beat-grid refinement. The best few tempo candidates are offered as buttons.
- **Key**: the spectrum is turned into pitch peaks, weighted by how tonal each moment is, folded onto their harmonic roots, tuned to the song's own tuning, and matched against Albrecht-Shanahan key profiles.

## Where your data is stored

| System | Library, settings and tools |
|---|---|
| Windows | `%LOCALAPPDATA%\keybpm` |
| macOS | `~/Library/Application Support/keybpm` |
| Linux | `~/.local/share/keybpm` |

Downloaded songs go to `Music/Grab Lab` unless you change the folder in Settings. The library also stores the source link of each download (never shown in the app) so duplicates can be recognised.

## Build from source

You need [Rust](https://rustup.rs). Then:

```bash
cargo build --release
```

The program is `target/release/GrabLab` (`GrabLab.exe` on Windows).

**Linux** also needs: `libgtk-3-dev libasound2-dev libxkbcommon-dev libwayland-dev libx11-dev libgl1-mesa-dev`.
**macOS** needs the Xcode command line tools (`xcode-select --install`).

### Make an installer

```bash
cargo install cargo-packager --locked
cargo packager --release --formats nsis   # Windows
cargo packager --release --formats dmg    # macOS
cargo packager --release --formats deb    # Linux
```

The result is saved in `dist/`. Pushing a tag such as `v0.3.1` makes GitHub build the Windows, macOS (Intel and Apple Silicon), and Linux installers. After every build succeeds, the workflow publishes a GitHub Release with all installers and a generated `CHANGELOG.md` containing commits, changed files, and a change summary. For a manual build, use Actions → Build and publish installers; enable release publishing and provide a version tag to publish.

### Test the accuracy yourself

Make a CSV with one song per line, in the form `path,bpm,key`:

```
D:\songs\a.mp3,105,E minor
D:\songs\b.mp3,120,C major
```

Then run:

```bash
GrabLab --eval songs.csv
```

A report with per-song results and overall percentages is written to `eval_report.txt`.

## Project layout

```
src/main.rs         window, screens and interaction
src/analysis.rs     decoding, tempo and key detection, benchmark mode
src/downloader.rs   yt-dlp / deno / ffmpeg install, update and downloads
src/library.rs      saved scans and settings (JSON)
assets/             icons
build.rs, icon.rc   Windows icon and file details
```

## Responsible use

Grab Lab can download audio from YouTube Music through [yt-dlp](https://github.com/yt-dlp/yt-dlp). Downloading may break YouTube's terms of service and may infringe copyright depending on where you live and what you download. **Only download content you own, that is licensed for it, or that you have permission to use.** You are responsible for how you use this software.

## Built with

[egui / eframe](https://github.com/emilk/egui) for the interface, [symphonia](https://github.com/pdeljanov/Symphonia) for audio decoding, [rustfft](https://github.com/ejmahler/RustFFT) for the maths, [rodio](https://github.com/RustAudio/rodio) for playback, [rfd](https://github.com/PolyMeilex/rfd) for file dialogs, [drag](https://github.com/crabnebula-dev/drag-rs) for dragging files out of the window, and [ureq](https://github.com/algesten/ureq) for downloads. External tools: [yt-dlp](https://github.com/yt-dlp/yt-dlp), [deno](https://deno.com) and [FFmpeg](https://ffmpeg.org).

## License

© Taal Lab. All rights reserved.
