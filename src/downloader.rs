//! yt-dlp + deno + ffmpeg wrapper. Tools live in <data dir>/tools and are installed/updated automatically.
//! Windows: yt-dlp, deno, ffmpeg+ffprobe all auto-install. macOS/Linux: yt-dlp + deno auto-install; ffmpeg from brew/apt.
use std::{collections::HashSet, ffi::OsString, fs, io::{BufRead, BufReader, Read}, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Mutex};

pub enum Msg { Status(String), Progress(f32), Done(Track), Duplicate(String), Err(String) }
pub struct Track { pub path: PathBuf, pub title: String, pub artist: String, pub album: String, pub id: String, pub url: String }

static TOOLS_LOCK: Mutex<()> = Mutex::new(());
fn lock() -> std::sync::MutexGuard<'static, ()> { TOOLS_LOCK.lock().unwrap_or_else(|e| e.into_inner()) }

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_DATA_HOME")).map(PathBuf::from)
        .or_else(|| if cfg!(target_os = "macos") { std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support")) } else { None })
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))).unwrap_or_default();
    let d = base.join("keybpm");
    let _ = fs::create_dir_all(&d);
    d
}
pub fn tools_dir() -> PathBuf { data_dir().join("tools") }
pub fn music_dir() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default().join("Music").join("Grab Lab")
}
fn exe(n: &str) -> String { if cfg!(windows) { format!("{n}.exe") } else { n.to_string() } }
fn hidden(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    c
}
fn make_exec(p: &Path) {
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755)); }
    #[cfg(not(unix))]
    { let _ = p; }
}
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let mut b = Vec::new();
    ureq::get(url).call().map_err(|e| e.to_string())?.into_reader().read_to_end(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}
fn unzip_one(zip: &[u8], name_end: &str, dest: &Path) -> Result<(), String> {
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    for i in 0..ar.len() {
        let mut f = ar.by_index(i).map_err(|e| e.to_string())?;
        if f.name().ends_with(name_end) {
            let mut o = fs::File::create(dest).map_err(|e| e.to_string())?;
            std::io::copy(&mut f, &mut o).map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    Err(format!("{name_end} not found in archive"))
}
/// PATH with the tools folder first, so yt-dlp finds deno and ffmpeg.
fn tool_path_env(td: &Path) -> OsString {
    let mut p = OsString::from(td);
    p.push(if cfg!(windows) { ";" } else { ":" });
    p.push(std::env::var_os("PATH").unwrap_or_default());
    if cfg!(unix) { p.push(":/opt/homebrew/bin:/usr/local/bin"); } // Homebrew locations (Finder-launched apps get a minimal PATH)
    p
}
fn now_days() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| (d.as_secs() / 86400) as i64).unwrap_or(0) }
fn day_of_iso(s: &str) -> Option<i64> { // "2026-11-28T05:12:33Z" -> days since 1970-01-01
    let (y, m, d): (i64, i64, i64) = (s.get(0..4)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(8..10)?.parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    Some(era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468)
}

fn install_ytdlp(td: &Path, emit: &dyn Fn(Msg)) -> Result<(), String> {
    emit(Msg::Status("Installing yt-dlp…".into()));
    let name = if cfg!(windows) { "yt-dlp.exe" } else if cfg!(target_os = "macos") { "yt-dlp_macos" } else { "yt-dlp_linux" };
    let dest = td.join(exe("yt-dlp"));
    fs::write(&dest, fetch(&format!("https://github.com/yt-dlp/yt-dlp/releases/latest/download/{name}"))?).map_err(|e| e.to_string())?;
    make_exec(&dest);
    Ok(())
}
fn install_deno(td: &Path, emit: &dyn Fn(Msg)) -> Result<(), String> {
    emit(Msg::Status("Installing deno (JavaScript runtime for YouTube)…".into()));
    let asset = if cfg!(windows) { "deno-x86_64-pc-windows-msvc.zip" }
        else if cfg!(target_os = "macos") { if cfg!(target_arch = "aarch64") { "deno-aarch64-apple-darwin.zip" } else { "deno-x86_64-apple-darwin.zip" } }
        else if cfg!(target_arch = "aarch64") { "deno-aarch64-unknown-linux-gnu.zip" } else { "deno-x86_64-unknown-linux-gnu.zip" };
    let zip = fetch(&format!("https://github.com/denoland/deno/releases/latest/download/{asset}"))?;
    let dest = td.join(exe("deno"));
    unzip_one(&zip, &exe("deno"), &dest)?;
    make_exec(&dest);
    Ok(())
}
fn install_ffmpeg(td: &Path, emit: &dyn Fn(Msg)) -> Result<(), String> {
    emit(Msg::Status("Installing ffmpeg (about 150 MB)…".into()));
    let zip = fetch("https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download/ffmpeg-master-latest-win64-gpl.zip")?;
    for t in ["ffmpeg.exe", "ffprobe.exe"] { unzip_one(&zip, &format!("bin/{t}"), &td.join(t))?; }
    let _ = fs::write(td.join("ffmpeg.stamp"), now_days().to_string());
    Ok(())
}
/// Installs whatever is missing. Returns the tools folder.
fn ensure_tools(emit: &dyn Fn(Msg)) -> Result<PathBuf, String> {
    let _g = lock();
    let td = tools_dir();
    fs::create_dir_all(&td).map_err(|e| e.to_string())?;
    if !td.join(exe("yt-dlp")).exists() { install_ytdlp(&td, emit)?; }
    if !td.join(exe("deno")).exists() {
        if let Err(e) = install_deno(&td, emit) { emit(Msg::Status(format!("Could not install deno ({e}); continuing"))); }
    }
    if !td.join(exe("ffmpeg")).exists() {
        if cfg!(windows) { install_ffmpeg(&td, emit)?; }
        else if Command::new("ffmpeg").arg("-version").env("PATH", tool_path_env(&td)).output().is_err() {
            return Err("ffmpeg not found. Install it (macOS: brew install ffmpeg, Linux: sudo apt install ffmpeg) and try again".into());
        }
    }
    Ok(td)
}
/// ffmpeg builds are published daily; only replace ours when the newest build is 14+ days newer.
fn ffmpeg_update(td: &Path, emit: &dyn Fn(Msg)) -> Result<bool, String> {
    if !cfg!(windows) { return Ok(false); }
    let v: serde_json::Value = serde_json::from_slice(&fetch("https://api.github.com/repos/yt-dlp/FFmpeg-Builds/releases/latest")?).map_err(|e| e.to_string())?;
    let upd = v["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"] == "ffmpeg-master-latest-win64-gpl.zip")).and_then(|x| x["updated_at"].as_str()).ok_or("no release info")?;
    let rel = day_of_iso(upd).ok_or("bad date")?;
    let stamp = td.join("ffmpeg.stamp");
    match fs::read_to_string(&stamp).ok().and_then(|s| s.trim().parse::<i64>().ok()) {
        None => { let _ = fs::write(&stamp, rel.to_string()); Ok(false) }
        Some(c) if rel - c >= 14 => { install_ffmpeg(td, emit)?; Ok(true) }
        _ => Ok(false),
    }
}
/// Runs on every app start (unless disabled in Settings): installs missing tools, then updates yt-dlp, deno, ffmpeg.
pub fn update_tools(emit: &dyn Fn(String)) {
    let relay = |m: Msg| if let Msg::Status(s) = m { emit(s) };
    let td = match ensure_tools(&relay) { Ok(t) => t, Err(e) => return emit(format!("Update skipped: {e}")) };
    let _g = lock();
    let path = tool_path_env(&td);
    let mut parts: Vec<String> = vec![];
    emit("Checking yt-dlp…".into());
    parts.push(match hidden(Command::new(td.join(exe("yt-dlp"))).arg("-U").env("PATH", &path)).output() {
        Ok(o) => {
            let t = String::from_utf8_lossy(&o.stdout).to_lowercase() + &String::from_utf8_lossy(&o.stderr).to_lowercase();
            (if t.contains("updated yt-dlp") { "yt-dlp updated" } else if t.contains("up to date") { "yt-dlp up to date" } else { "yt-dlp checked" }).to_string()
        }
        Err(_) => "yt-dlp check failed".to_string(),
    });
    let dn = td.join(exe("deno"));
    if dn.exists() {
        emit("Checking deno…".into());
        parts.push(match hidden(Command::new(&dn).arg("upgrade")).output() { Ok(o) if o.status.success() => "deno checked".to_string(), _ => "deno check failed".to_string() });
    }
    emit("Checking ffmpeg…".into());
    parts.push(match ffmpeg_update(&td, &relay) { Ok(true) => "ffmpeg updated".to_string(), Ok(false) => "ffmpeg up to date".to_string(), Err(e) => format!("ffmpeg check skipped ({e})") });
    emit(format!("Tools: {}", parts.join(" · ")));
}

/// Video id from a YouTube / YouTube Music link (None for plain search text).
pub fn video_id(input: &str) -> Option<String> {
    let s = input.trim();
    let take = |rest: &str| -> Option<String> {
        let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if id.len() == 11 { Some(id) } else { None }
    };
    for k in ["?v=", "&v=", "youtu.be/", "/shorts/", "/embed/", "/live/"] {
        if let Some(p) = s.find(k) { if let Some(id) = take(&s[p + k.len()..]) { return Some(id); } }
    }
    None
}
/// The playlist id in a link (`list=...`), if any.
fn list_id(s: &str) -> Option<String> {
    let p = s.find("list=")?;
    let id: String = s[p + 5..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    if id.is_empty() { None } else { Some(id) }
}
/// A playlist / album link: it contains `list=` (a normal song link has none). YouTube's auto-generated "Mix"
/// lists (list=RD...) are endless, so a song link carrying one is still treated as a single song.
pub fn is_playlist(input: &str) -> bool {
    let s = input.trim();
    if !s.starts_with("http") { return false; }
    match list_id(s) { Some(id) => !id.starts_with("RD"), None => s.contains("/browse/MPRE") }
}
/// "Album - Jailer 2 (Original Motion Picture Soundtrack)" -> "Jailer 2 (Original Motion Picture Soundtrack)"
fn clean_title(t: &str) -> String {
    let t = t.trim();
    for p in ["album - ", "single - ", "ep - "] {
        if t.len() > p.len() && t.is_char_boundary(p.len()) && t[..p.len()].to_lowercase() == p { return t[p.len()..].trim().to_string(); }
    }
    t.to_string()
}
/// A folder name that is valid on Windows, macOS and Linux.
fn safe_dir(t: &str) -> String {
    let s: String = t.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let s = s.trim().trim_end_matches('.').trim().to_string();
    if s.is_empty() { "Playlist".to_string() } else { s.chars().take(120).collect() }
}
/// (playlist title, number of tracks) without downloading anything.
fn playlist_info(td: &Path, target: &str) -> Option<(String, usize)> {
    let o = hidden(Command::new(td.join(exe("yt-dlp"))).args(["--flat-playlist", "--playlist-items", "1", "--encoding", "utf-8", "--print", "%(playlist_title|)s|||%(playlist_count,n_entries|0)s"]).arg(target).env("PATH", tool_path_env(td))).output().ok()?;
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let (t, n) = out.lines().next()?.split_once("|||")?;
    if t.trim().is_empty() { return None; }
    Some((t.trim().to_string(), n.trim().parse().unwrap_or(0)))
}
fn lookup_id(td: &Path, target: &str) -> Option<String> {
    let o = hidden(Command::new(td.join(exe("yt-dlp"))).args(["--no-playlist", "--skip-download", "--encoding", "utf-8", "--print", "id"]).arg(target).env("PATH", tool_path_env(td))).output().ok()?;
    String::from_utf8_lossy(&o.stdout).lines().next().map(|l| l.trim().to_string()).filter(|l| l.len() == 11)
}
/// yt-dlp prints the final path; if odd characters broke it, fall back to the newest mp3 in the folder.
fn resolve(p: &str, dir: &Path) -> PathBuf {
    let pb = PathBuf::from(p);
    if pb.exists() { return pb; }
    let mut dirs = vec![dir.to_path_buf()]; // newest mp3 in the folder or in its album sub-folders
    if let Ok(rd) = fs::read_dir(dir) { dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir())); }
    let mut files: Vec<PathBuf> = vec![];
    for d in dirs { if let Ok(rd) = fs::read_dir(d) { files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "mp3"))); } }
    files.into_iter().max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok()).unwrap_or(pb)
}

/// `input` = a YouTube / YouTube Music link, or plain text (searches, takes the first hit).
/// `known` = video ids already in the library: those are not downloaded again (Msg::Duplicate).
pub fn download(input: &str, emit: &dyn Fn(Msg), known: &HashSet<String>, out_dir: &Path) {
    let playlist = is_playlist(input);
    let mut id = if playlist { None } else { video_id(input) };
    if let Some(i) = &id { if known.contains(i) { return emit(Msg::Duplicate(i.clone())); } }
    let td = match ensure_tools(emit) { Ok(t) => t, Err(e) => return emit(Msg::Err(e)) };
    let out = out_dir.to_path_buf();
    let _ = fs::create_dir_all(&out);
    let target = if playlist {
        match list_id(input) { Some(l) => format!("https://www.youtube.com/playlist?list={l}"), None => input.trim().to_string() }
    } else if input.starts_with("http") { input.to_string() } else { format!("ytsearch1:{input}") };
    if id.is_none() && !playlist {
        emit(Msg::Status("Looking up the song…".into()));
        id = lookup_id(&td, &target);
        if let Some(i) = &id { if known.contains(i) { return emit(Msg::Duplicate(i.clone())); } }
    }
    let mut folder: Option<PathBuf> = None; // playlists / albums get their own folder, named after the playlist
    if playlist {
        emit(Msg::Status("Reading the playlist…".into()));
        if let Some((title, n)) = playlist_info(&td, &target) {
            let name = safe_dir(&clean_title(&title));
            emit(Msg::Status(if n > 0 { format!("{name} ({n} tracks)") } else { name.clone() }));
            let dir = out.join(&name);
            let _ = fs::create_dir_all(&dir);
            folder = Some(dir);
        }
    }
    emit(Msg::Status("Downloading…".into()));
    let mut cmd = Command::new(td.join(exe("yt-dlp")));
    cmd.args(["-x", "--audio-format", "mp3", "--audio-quality", "0", "--embed-metadata", "--encoding", "utf-8", "--windows-filenames", "--newline", "--progress",
        "--progress-template", "download:PROG %(progress._percent_str)s",
        "--print", "before_dl:ITEM%(playlist_index|)s|||%(n_entries|)s|||%(title|)s",
        "--print", "after_move:META%(artist,uploader|)s|||%(track,title|)s|||%(album,playlist_title|)s|||%(filepath)s|||%(id)s|||%(webpage_url)s"]);
    if td.join(exe("ffmpeg")).exists() { cmd.arg("--ffmpeg-location").arg(&td); }
    // albums: every track of the playlist, skipping songs that are already in the library
    let archive = if playlist {
        let p = data_dir().join(format!("archive_{}.txt", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
        let _ = fs::write(&p, known.iter().map(|i| format!("youtube {i}\n")).collect::<String>());
        cmd.arg("--download-archive").arg(&p);
        Some(p)
    } else { None };
    cmd.arg(if playlist { "--yes-playlist" } else { "--no-playlist" });
    cmd.env("PATH", tool_path_env(&td)).env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1");
    let tpl = match &folder {
        Some(dir) => format!("{}/%(title)s.%(ext)s", dir.to_string_lossy().replace('%', "%%")),
        None if playlist => format!("{}/%(playlist_title|Playlist)s/%(title)s.%(ext)s", out.to_string_lossy().replace('%', "%%")),
        None => format!("{}/%(title)s.%(ext)s", out.to_string_lossy().replace('%', "%%")),
    };
    cmd.arg("-o").arg(tpl).arg(&target).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match hidden(&mut cmd).spawn() { Ok(c) => c, Err(e) => return emit(Msg::Err(e.to_string())) };
    let err = child.stderr.take().map(|s| std::thread::spawn(move || BufReader::new(s).lines().flatten().last().unwrap_or_default()));
    let (mut done, mut cur) = (false, (1usize, 1usize));
    if let Some(so) = child.stdout.take() {
        for line in BufReader::new(so).lines().flatten() {
            if let Some(p) = line.strip_prefix("PROG ") {
                if let Ok(v) = p.trim().trim_end_matches('%').trim().parse::<f32>() {
                    let (i, n) = cur;
                    emit(Msg::Progress(if n > 1 { ((i.max(1) - 1) as f32 + v / 100.0) / n as f32 } else { v / 100.0 }));
                }
            } else if let Some(m) = line.strip_prefix("ITEM") {
                let f: Vec<&str> = m.split("|||").collect();
                if f.len() == 3 {
                    if let (Ok(i), Ok(n)) = (f[0].trim().parse::<usize>(), f[1].trim().parse::<usize>()) {
                        cur = (i, n);
                        emit(Msg::Status(format!("Track {i} of {n}: {}", f[2].trim())));
                    }
                }
            } else if let Some(m) = line.strip_prefix("META") {
                let f: Vec<&str> = m.split("|||").collect();
                if f.len() == 6 {
                    done = true;
                    emit(Msg::Done(Track { artist: f[0].into(), title: f[1].into(), album: clean_title(f[2]), path: resolve(f[3].trim(), &out), id: f[4].trim().into(), url: f[5].trim().into() }));
                }
            }
        }
    }
    let _ = child.wait();
    if let Some(a) = &archive { let _ = fs::remove_file(a); }
    if !done {
        let e = err.and_then(|h| h.join().ok()).unwrap_or_default();
        emit(Msg::Err(if e.is_empty() { if playlist { "Nothing new to download: every track is already in your library".into() } else { "yt-dlp failed".into() } } else { e }));
    }
}
