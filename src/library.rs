//! Saved scans + app settings as JSON in the app data folder.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Entry {
    pub title: String, pub artist: String, pub album: String,
    pub bpm: f32, pub key: String, pub camelot: String, pub meter: String, pub feel: String,
    pub added: u64, pub path: String,
    #[serde(default)] pub url: String,   // source link: kept in the database, never shown in the UI
    #[serde(default)] pub yt_id: String, // video id, used to detect duplicate downloads
    #[serde(default)] pub duration: f32,
    #[serde(default)] pub bpms: Vec<f32>,
    #[serde(default)] pub alts: Vec<(String, String)>,
}
fn file() -> PathBuf { crate::downloader::data_dir().join("library.json") }
pub fn load() -> Vec<Entry> { std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() }
pub fn save(v: &[Entry]) { if let Ok(s) = serde_json::to_string_pretty(v) { let _ = std::fs::write(file(), s); } }

fn yes() -> bool { true }
#[derive(Serialize, Deserialize, Clone)]
pub struct Settings {
    #[serde(default = "yes")] pub auto_update: bool, // update yt-dlp / deno / ffmpeg on every launch
    #[serde(default = "yes")] pub rename: bool,
    #[serde(default)] pub download_dir: String,     // empty = Music\Taal Lab      // rename files to "[BPM] [Key] name.mp3" after scanning
}
impl Default for Settings { fn default() -> Self { Settings { auto_update: true, rename: true, download_dir: String::new() } } }
fn sfile() -> PathBuf { crate::downloader::data_dir().join("settings.json") }
pub fn load_settings() -> Settings { std::fs::read_to_string(sfile()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() }
pub fn save_settings(s: &Settings) { if let Ok(j) = serde_json::to_string_pretty(s) { let _ = std::fs::write(sfile(), j); } }
