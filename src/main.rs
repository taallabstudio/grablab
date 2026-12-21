#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod analysis;
mod downloader;
mod library;
use analysis::Analysis;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke};
use std::{path::PathBuf, sync::{mpsc, Arc, Mutex}, time::Duration};

const BG: Color32 = Color32::from_rgb(255, 255, 255);
const INK: Color32 = Color32::from_rgb(29, 29, 31);
const MUTED: Color32 = Color32::from_rgb(110, 110, 115);
const ACCENT: Color32 = Color32::from_rgb(0, 113, 227);
const CARD: Color32 = Color32::from_rgb(245, 245, 247);
const LINE: Color32 = Color32::from_rgb(210, 210, 215);
const CHIP: Color32 = Color32::from_rgb(255, 255, 255);

enum RowState { Busy, Err(String), Done(Box<Analysis>, f32) }
struct Row { id: usize, key_sel: usize, name: String, path: String, meta: Option<(String, String, String)>, src: Option<(String, String)>, st: RowState } // meta = (artist, title, album)
type Msg = (usize, Result<Analysis, String>);
#[derive(Default)]
struct Act { play: Option<usize>, sel: Option<(usize, f32)>, copy: Option<(usize, i32)>, drag: Option<String>, keysel: Option<(usize, usize)> }

#[derive(PartialEq, Clone, Copy)]
enum JobState { Queued, Active, Done, Dup, Failed }
/// One link in the download queue (several can be queued while others download).
struct DlJob { label: String, input: String, vid: Option<String>, is_pl: bool, count: usize, state: JobState, prog: f32, status: String, rx: Option<mpsc::Receiver<downloader::Msg>> }
const MAX_PARALLEL: usize = 2;

struct App {
    rows: Vec<Row>,
    next_id: usize,
    jobs: mpsc::Sender<(usize, PathBuf)>,
    rx: mpsc::Receiver<Msg>,
    audio: Option<(rodio::OutputStream, rodio::OutputStreamHandle)>,
    sink: Option<rodio::Sink>,
    playing: Option<usize>,
    copied: Option<(usize, f64, i32)>, // (row id, time, bpm)
    tab: usize, // 0 = Studio (0/1), 2 = Library, 3 = Settings
    dl_url: String, dl_jobs: Vec<DlJob>, session_ids: std::collections::HashSet<String>,
    drag_latch: bool, own_drag: Option<(PathBuf, f64)>,
    lib: Vec<library::Entry>, q: String, sort: usize, desc: bool, key_f: String, bmin: f32, bmax: f32,
    settings: library::Settings, up_status: String, updating: bool, up_rx: Option<mpsc::Receiver<String>>,
    mode_f: usize, lib_drag: Option<String>,
}

impl App {
    fn new(ctx: egui::Context) -> Self {
        let (jtx, jrx) = mpsc::channel::<(usize, PathBuf)>();
        let (rtx, rrx) = mpsc::channel::<Msg>();
        let jrx = Arc::new(Mutex::new(jrx));
        for _ in 0..3 {
            let (jrx, rtx, ctx) = (jrx.clone(), rtx.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                let job = jrx.lock().unwrap().recv();
                let Ok((id, p)) = job else { break };
                let _ = rtx.send((id, analysis::analyze(&p.to_string_lossy())));
                ctx.request_repaint();
            });
        }
        App { rows: vec![], next_id: 0, jobs: jtx, rx: rrx, audio: None, sink: None, playing: None, copied: None, tab: 0, dl_url: String::new(), dl_jobs: vec![], session_ids: Default::default(), drag_latch: false, own_drag: None, lib: library::load(), q: String::new(), sort: 0, desc: false, key_f: String::new(), bmin: 0.0, bmax: 300.0, settings: library::load_settings(), up_status: String::new(), updating: false, up_rx: None, mode_f: 0, lib_drag: None }
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        let mut new = Vec::new();
        for p in paths {
            let id = self.next_id;
            self.next_id += 1;
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            new.push(Row { id, key_sel: 0, name: strip_tags(&name).to_string(), path: p.to_string_lossy().to_string(), meta: None, src: None, st: RowState::Busy });
            let _ = self.jobs.send((id, p));
        }
        self.rows.splice(0..0, new);
    }

    fn toggle(&mut self, id: usize) {
        if self.playing == Some(id) {
            if let Some(s) = &self.sink {
                if s.is_paused() { s.play() } else { s.pause() }
                return;
            }
        }
        self.sink = None;
        self.playing = None;
        let Some(Row { st: RowState::Done(a, _), path, .. }) = self.rows.iter().find(|r| r.id == id) else { return };
        let data: (Vec<f32>, u32) = if a.samples.is_empty() { match analysis::decode(path) { Ok(d) => d, Err(_) => return } } else { (a.samples.as_ref().clone(), a.sr) };
        if self.audio.is_none() {
            self.audio = rodio::OutputStream::try_default().ok();
        }
        if let Some((_, h)) = &self.audio {
            if let Ok(s) = rodio::Sink::try_new(h) {
                s.append(rodio::buffer::SamplesBuffer::new(1, data.1, data.0));
                self.sink = Some(s);
                self.playing = Some(id);
            }
        }
    }

    /// Where new downloads go (Settings > Download folder, default Music\Taal Lab).
    fn out_dir(&self) -> PathBuf {
        let d = self.settings.download_dir.trim();
        if d.is_empty() { downloader::music_dir() } else { PathBuf::from(d) }
    }

    /// Adds every link in the input box to the queue (several links can be pasted at once).
    fn enqueue(&mut self, ctx: &egui::Context) {
        let items = split_inputs(&self.dl_url);
        self.dl_url.clear();
        for input in items {
            if self.dl_jobs.iter().any(|j| j.input == input && matches!(j.state, JobState::Queued | JobState::Active)) { continue; }
            let is_pl = downloader::is_playlist(&input);
            let vid = if is_pl { None } else { downloader::video_id(&input) };
            self.dl_jobs.push(DlJob { label: trunc(&input, 60), input, vid, is_pl, count: 0, state: JobState::Queued, prog: 0.0, status: "Waiting in queue…".into(), rx: None });
        }
        self.pump(ctx);
    }

    /// Starts queued downloads (at most MAX_PARALLEL at a time).
    fn pump(&mut self, ctx: &egui::Context) {
        let mut slots = MAX_PARALLEL.saturating_sub(self.dl_jobs.iter().filter(|j| j.state == JobState::Active).count());
        let out = self.out_dir();
        for k in 0..self.dl_jobs.len() {
            if slots == 0 { break; }
            if self.dl_jobs[k].state != JobState::Queued { continue; }
            if let Some(v) = &self.dl_jobs[k].vid { // same song already downloading: wait, it will then show as a duplicate
                if self.dl_jobs.iter().any(|o| o.state == JobState::Active && o.vid.as_ref() == Some(v)) { continue; }
            }
            // video ids already in the library (and still on disk) or downloaded earlier in this session
            let mut known: std::collections::HashSet<String> = self.lib.iter().filter(|e| !e.yt_id.is_empty() && std::path::Path::new(&e.path).exists()).map(|e| e.yt_id.clone()).collect();
            known.extend(self.session_ids.iter().cloned());
            let (tx, rx) = mpsc::channel();
            let (input, ctx2, out2) = (self.dl_jobs[k].input.clone(), ctx.clone(), out.clone());
            let job = &mut self.dl_jobs[k];
            (job.rx, job.state, job.status) = (Some(rx), JobState::Active, "Starting…".into());
            std::thread::spawn(move || {
                let emit = move |m: downloader::Msg| { let _ = tx.send(m); ctx2.request_repaint(); };
                downloader::download(&input, &emit, &known, &out2);
            });
            slots -= 1;
        }
    }

    fn start_update(&mut self, ctx: egui::Context) {
        if self.updating { return; }
        let (tx, rx) = mpsc::channel::<String>();
        (self.up_rx, self.updating, self.up_status) = (Some(rx), true, "Checking for tool updates…".into());
        std::thread::spawn(move || {
            let emit = move |s: String| { let _ = tx.send(s); ctx.request_repaint(); };
            downloader::update_tools(&emit);
            emit("\u{0}done".into());
        });
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let dir = self.out_dir();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let cw = ui.available_width().min(680.0);
            let pad = ((ui.available_width() - cw) / 2.0).max(0.0);
            ui.horizontal_top(|ui| { ui.add_space(pad); ui.vertical(|ui| { ui.set_width(cw);
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Settings").size(30.0).strong().color(INK));
                ui.label(RichText::new("Tools, downloads and file naming").size(14.0).color(MUTED));
            });
            ui.add_space(10.0);
            let (mut changed, mut check_now, mut new_dir) = (false, false, None::<String>);
            card(ui, "UPDATES", |ui| {
                setting_row(ui, "Update tools automatically", "Checks yt-dlp, deno and ffmpeg every time the app opens.", |ui| { changed |= switch(ui, &mut self.settings.auto_update); });
                ui.horizontal(|ui| {
                    if pill(ui, if self.updating { "Checking…" } else { "Check now" }, true, !self.updating) { check_now = true; }
                    if pill(ui, "Open tools folder", false, true) { open_folder(&downloader::tools_dir()); }
                });
                if !self.up_status.is_empty() { ui.label(RichText::new(&self.up_status).size(13.0).line_height(Some(18.0)).color(MUTED)); }
            });
            card(ui, "DOWNLOADS", |ui| {
                ui.label(RichText::new("Download folder").size(15.0).color(INK));
                ui.label(RichText::new("New downloads are saved here. Songs you already downloaded stay where they are.").size(13.0).line_height(Some(18.0)).color(MUTED));
                egui::Frame::none().fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, LINE)).rounding(10.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(dir.display().to_string()).size(13.0).color(INK));
                });
                ui.horizontal_wrapped(|ui| {
                    if pill(ui, "Change folder…", true, true) {
                        if let Some(d) = rfd::FileDialog::new().set_directory(&dir).pick_folder() { new_dir = Some(d.to_string_lossy().to_string()); }
                    }
                    if pill(ui, "Open", false, true) { open_folder(&dir); }
                    if !self.settings.download_dir.is_empty() && pill(ui, "Reset to default", false, true) { new_dir = Some(String::new()); }
                });
            });
            card(ui, "FILE NAMING", |ui| {
                setting_row(ui, "Rename files after scanning", "Adds the tempo and key to the file name.", |ui| { changed |= switch(ui, &mut self.settings.rename); });
                egui::Frame::none().fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, LINE)).rounding(10.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("name.mp3   →   105 Em name.mp3").size(13.0).color(INK));
                });
            });
            ui.label(RichText::new("Grab Lab  ·  by Taal Lab").size(12.0).color(MUTED));
            if let Some(d) = new_dir { self.settings.download_dir = d; changed = true; }
            if changed { library::save_settings(&self.settings); }
            if check_now { self.start_update(ui.ctx().clone()); }
            }); });
        });
    }

    fn download_bar(&mut self, ui: &mut egui::Ui, w: f32) {
        let ctx = ui.ctx().clone();
        let mut submit = false;
        ui.allocate_ui_with_layout(vec2(w, 44.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let resp = ui.add(egui::TextEdit::multiline(&mut self.dl_url).hint_text("Paste a YouTube Music song or album link, or type a song name").desired_rows(1).desired_width(w - 142.0).margin(vec2(12.0, 10.0)));
            if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift) { submit = true; }
            // a pasted link starts downloading right away
            if resp.has_focus() && self.dl_url.contains("http") && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))) { submit = true; }
            ui.add_space(6.0);
            if pill(ui, "Download", true, !self.dl_url.trim().is_empty()) { submit = true; }
        });
        if submit && !self.dl_url.trim().is_empty() { self.enqueue(&ctx); }
        // queue: waiting / downloading jobs plus the last few finished ones
        let waiting: Vec<usize> = (0..self.dl_jobs.len()).filter(|&i| matches!(self.dl_jobs[i].state, JobState::Queued | JobState::Active)).collect();
        let mut vis = waiting;
        let done: Vec<usize> = (0..self.dl_jobs.len()).filter(|&i| !matches!(self.dl_jobs[i].state, JobState::Queued | JobState::Active)).rev().take(3).collect();
        vis.extend(done.into_iter().rev());
        let mut rm = None;
        for &i in &vis {
            let j = &self.dl_jobs[i];
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, 46.0), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(r, 12.0, CARD);
            p.rect_stroke(r, 12.0, Stroke::new(1.0_f32, LINE));
            let col = if j.state == JobState::Failed { Color32::from_rgb(255, 59, 48) } else { MUTED };
            p.text(pos2(r.left() + 16.0, r.center().y - 9.0), Align2::LEFT_CENTER, trunc(&j.label, ((w - 90.0) / 8.0) as usize), FontId::proportional(14.0), INK);
            p.text(pos2(r.left() + 16.0, r.center().y + 10.0), Align2::LEFT_CENTER, trunc(&j.status, ((w - 90.0) / 6.6) as usize), FontId::proportional(12.0), col);
            if j.state == JobState::Active {
                let bar = Rect::from_min_size(pos2(r.left() + 14.0, r.bottom() - 5.0), vec2(w - 28.0, 3.0));
                p.rect_filled(bar, 1.5, LINE);
                p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * j.prog.clamp(0.03, 1.0), 3.0)), 1.5, ACCENT);
            } else {
                let xc = pos2(r.right() - 22.0, r.center().y);
                let xi = ui.interact(Rect::from_center_size(xc, vec2(26.0, 26.0)), ui.id().with(("jx", i)), Sense::click());
                let st = Stroke::new(2.0_f32, if xi.hovered() { INK } else { MUTED });
                p.line_segment([xc + vec2(-4.5, -4.5), xc + vec2(4.5, 4.5)], st);
                p.line_segment([xc + vec2(-4.5, 4.5), xc + vec2(4.5, -4.5)], st);
                if xi.clicked() { rm = Some(i); }
            }
        }
        if let Some(i) = rm { self.dl_jobs.remove(i); }
        ui.add_space(8.0);
        ui.label(RichText::new(format!("Saves to {}  ·  only download content you have the rights to", self.out_dir().display())).size(12.0).color(MUTED));
        if self.updating { ui.label(RichText::new("Updating tools in the background…").size(12.0).color(MUTED)); }
    }

    fn library_ui(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        let total = self.lib.len();
        ui.add_space(6.0);
        ui.label(RichText::new("Library").size(30.0).strong().color(INK));
        let names = ["Recently added", "Title", "Artist / movie", "BPM", "Key"];
        let mut keys: Vec<String> = self.lib.iter().map(|e| e.key.clone()).collect();
        keys.sort();
        keys.dedup();
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            ui.add(egui::TextEdit::singleline(&mut self.q).hint_text("Search title, artist or movie").desired_width(250.0).margin(vec2(12.0, 8.0)));
            egui::ComboBox::from_id_salt("sort").selected_text(format!("Sort: {}", names[self.sort])).show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() { ui.selectable_value(&mut self.sort, i, *n); }
            });
            if pill(ui, "Reverse", self.desc, true) { self.desc = !self.desc; }
            for (i, l) in ["All", "Major", "Minor"].iter().enumerate() { if pill(ui, l, self.mode_f == i, true) { self.mode_f = i; } }
            egui::ComboBox::from_id_salt("keyf").selected_text(if self.key_f.is_empty() { "All keys".to_string() } else { self.key_f.clone() }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.key_f, String::new(), "All keys");
                for k in &keys { ui.selectable_value(&mut self.key_f, k.clone(), k); }
            });
            ui.add(egui::DragValue::new(&mut self.bmin).range(0.0..=300.0).prefix("BPM from ").speed(1.0));
            ui.add(egui::DragValue::new(&mut self.bmax).range(0.0..=300.0).prefix("to ").speed(1.0));
            let active = !self.q.is_empty() || !self.key_f.is_empty() || self.mode_f != 0 || self.bmin > 0.0 || self.bmax < 300.0;
            if active && pill(ui, "Reset filters", false, true) { self.q.clear(); self.key_f.clear(); (self.mode_f, self.bmin, self.bmax) = (0, 0.0, 300.0); }
        });
        let ql = self.q.to_lowercase();
        let mut idx: Vec<usize> = (0..total).filter(|&i| {
            let e = &self.lib[i];
            let b = e.bpm.round();
            (ql.is_empty() || format!("{} {} {}", e.title, e.artist, e.album).to_lowercase().contains(&ql))
                && (self.key_f.is_empty() || e.key == self.key_f) && b >= self.bmin && b <= self.bmax
                && (self.mode_f == 0 || (self.mode_f == 1 && e.key.ends_with("major")) || (self.mode_f == 2 && e.key.ends_with("minor")))
        }).collect();
        idx.sort_by(|&a, &b| {
            let (x, y) = (&self.lib[a], &self.lib[b]);
            match self.sort {
                0 => x.added.cmp(&y.added),
                1 => x.title.to_lowercase().cmp(&y.title.to_lowercase()),
                2 => x.artist.to_lowercase().cmp(&y.artist.to_lowercase()),
                3 => x.bpm.total_cmp(&y.bpm),
                _ => x.key.cmp(&y.key),
            }
        });
        if (self.sort == 0) != self.desc { idx.reverse(); } // newest first by default
        ui.label(RichText::new(if idx.len() == total { format!("{} saved songs", total) } else { format!("{} of {} songs", idx.len(), total) }).size(14.0).color(MUTED));
        ui.add_space(4.0);
        let (mut del, mut copy, mut show, mut drag) = (None::<usize>, None::<i32>, None::<String>, None::<String>);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let w = ui.available_width();
            if idx.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(if total == 0 { "No saved songs yet" } else { "No songs match your filters" }).size(18.0).color(INK));
                    ui.label(RichText::new(if total == 0 { "Download or drop a song and its tempo and key are saved here automatically." } else { "Try a different search or reset the filters." }).size(14.0).color(MUTED));
                });
            }
            for &i in &idx {
                let e = &self.lib[i];
                let (r, _) = ui.allocate_exact_size(vec2((w - 6.0).max(300.0), 66.0), Sense::hover());
                let hov = ui.rect_contains_pointer(r);
                let p = ui.painter().clone();
                p.rect_filled(r, 14.0, if hov { Color32::from_rgb(236, 236, 240) } else { CARD });
                p.rect_stroke(r, 14.0, Stroke::new(1.0_f32, LINE));
                let (l, rr, cy) = (r.left(), r.right(), r.center().y);
                let narrow = r.width() < 720.0;
                let tw = (r.width() - 40.0 - if narrow { 170.0 } else { 430.0 }).max(110.0);
                let who = if e.album.is_empty() { e.artist.clone() } else { format!("{} · {}", e.artist, e.album) };
                let sub = if narrow { format!("{} · {}", e.key, who) } else { who };
                p.text(pos2(l + 18.0, cy - 11.0), Align2::LEFT_CENTER, trunc(&e.title, (tw / 8.4) as usize), FontId::proportional(16.0), INK);
                p.text(pos2(l + 18.0, cy + 12.0), Align2::LEFT_CENTER, trunc(&sub, (tw / 7.4) as usize), FontId::proportional(13.0), MUTED);
                let dr = ui.interact(Rect::from_min_size(pos2(l + 8.0, r.top()), vec2(tw + 10.0, r.height())), ui.id().with(("ld", i)), Sense::click_and_drag());
                if dr.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::Grab); }
                if drag_trigger(ui, &dr) { drag = Some(e.path.clone()); }
                dr.on_hover_text("Drag into your DAW");
                // BPM badge (click = copy)
                let g = p.layout_no_wrap(format!("{}", e.bpm.round() as i32), FontId::proportional(17.0), Color32::WHITE);
                let bw = (g.size().x + 24.0).max(52.0);
                let bx = if narrow { rr - 92.0 - bw / 2.0 } else { rr - 318.0 - bw / 2.0 };
                let br = Rect::from_center_size(pos2(bx, cy), vec2(bw, 30.0));
                let bi = ui.interact(br, ui.id().with(("lb", i)), Sense::click());
                p.rect_filled(br.expand(if bi.hovered() { 2.0 } else { 0.0 }), 10.0, if bi.hovered() { Color32::from_rgb(0, 92, 190) } else { ACCENT });
                p.galley(pos2(br.center().x - g.size().x / 2.0, br.center().y - g.size().y / 2.0), g, Color32::WHITE);
                if bi.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                if bi.clicked() { copy = Some(e.bpm.round() as i32); }
                if !narrow {
                    p.text(pos2(rr - 288.0, cy), Align2::LEFT_CENTER, &e.key, FontId::proportional(16.0), INK);
                    let cr = Rect::from_center_size(pos2(rr - 106.0, cy), vec2(46.0, 24.0));
                    p.rect_filled(cr, 12.0, CHIP);
                    p.rect_stroke(cr, 12.0, Stroke::new(1.0_f32, LINE));
                    p.text(cr.center(), Align2::CENTER_CENTER, &e.camelot, FontId::proportional(12.0), INK);
                }
                // hover actions: show in folder, remove
                let fc = pos2(rr - 58.0, cy);
                let fi = ui.interact(Rect::from_center_size(fc, vec2(28.0, 28.0)), ui.id().with(("lf", i)), Sense::click());
                let xc = pos2(rr - 26.0, cy);
                let xi = ui.interact(Rect::from_center_size(xc, vec2(28.0, 28.0)), ui.id().with(("lx", i)), Sense::click());
                if hov {
                    let col = if fi.hovered() { INK } else { MUTED };
                    p.rect_filled(Rect::from_center_size(fc + vec2(0.0, 2.0), vec2(16.0, 11.0)), 2.0, col);
                    p.rect_filled(Rect::from_min_size(pos2(fc.x - 8.0, fc.y - 6.0), vec2(7.0, 4.0)), 1.0, col);
                    let xcol = if xi.hovered() { Color32::from_rgb(255, 59, 48) } else { MUTED };
                    let st = Stroke::new(2.0_f32, xcol);
                    p.line_segment([xc + vec2(-5.0, -5.0), xc + vec2(5.0, 5.0)], st);
                    p.line_segment([xc + vec2(-5.0, 5.0), xc + vec2(5.0, -5.0)], st);
                    fi.clone().on_hover_text("Show in folder");
                    xi.clone().on_hover_text("Remove from library (keeps the file)");
                    if fi.clicked() { show = Some(e.path.clone()); }
                    if xi.clicked() { del = Some(i); }
                }
                ui.add_space(6.0);
            }
        });
        if let Some(i) = del { self.lib.remove(i); library::save(&self.lib); }
        if let Some(v) = copy { ui.ctx().copy_text(v.to_string()); self.copied = Some((usize::MAX, now, v)); }
        if let Some(p) = show { show_in_folder(&p); }
        if let Some(p) = drag { self.lib_drag = Some(p); }
    }

    fn csv(&self) -> String {
        let mut s = String::from("file,bpm,key,camelot,meter,feel\n");
        for r in &self.rows {
            if let RowState::Done(a, bpm) = &r.st {
                s += &format!("\"{}\",{},{},{},{},{}\n", r.name, bpm.round() as i32, a.alts[r.key_sel].0, a.alts[r.key_sel].1, a.meter, a.feel);
            }
        }
        s
    }
}

/// Is the left mouse button physically held down? (egui's own state can be stale after an OS drag)
#[cfg(windows)]
fn left_down(_ctx: &egui::Context) -> bool {
    #[link(name = "user32")]
    extern "system" { fn GetAsyncKeyState(v: i32) -> i16; }
    unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 }
}
#[cfg(not(windows))]
fn left_down(ctx: &egui::Context) -> bool { ctx.input(|i| i.pointer.primary_down()) }
#[cfg(windows)]
fn release_mouse_capture() {
    #[link(name = "user32")]
    extern "system" { fn ReleaseCapture() -> i32; }
    unsafe { ReleaseCapture(); }
}

/// Links to download: every http(s) link in the text, or the whole text as one song-name search.
fn split_inputs(s: &str) -> Vec<String> {
    let links: Vec<String> = s.split_whitespace().filter(|t| t.starts_with("http")).map(|t| t.to_string()).collect();
    if !links.is_empty() {
        let mut seen = std::collections::HashSet::new();
        return links.into_iter().filter(|l| seen.insert(l.clone())).collect();
    }
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() { vec![] } else { vec![t] }
}
/// True as soon as the mouse is pressed on the widget and moved a few pixels. Starting the OS drag this early
/// (instead of waiting for egui's drag detection) also works when the window was not active before the click.
fn drag_trigger(ui: &egui::Ui, r: &egui::Response) -> bool {
    if r.drag_started() { return true; }
    r.is_pointer_button_down_on() && ui.input(|i| match (i.pointer.press_origin(), i.pointer.latest_pos()) { (Some(o), Some(c)) => o.distance(c) > 3.0, _ => false })
}
/// "E minor" -> "Em", "C major" -> "C", "D# minor" -> "D#m"
fn short_key(k: &str) -> String {
    let mut it = k.split_whitespace();
    let tonic = it.next().unwrap_or("");
    if it.next() == Some("minor") { format!("{tonic}m") } else { tonic.to_string() }
}

/// Rounded button with a centered label. `primary` = filled blue.
fn pill(ui: &mut egui::Ui, label: &str, primary: bool, enabled: bool) -> bool {
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(14.0), INK);
    let (rect, rs) = ui.allocate_exact_size(vec2(g.size().x + 32.0, 34.0), Sense::click());
    let fill = if primary { if !enabled { ACCENT.gamma_multiply(0.45) } else if rs.hovered() { Color32::from_rgb(0, 92, 190) } else { ACCENT } }
               else if enabled && rs.hovered() { LINE } else { CHIP };
    ui.painter().rect_filled(rect, 17.0, fill);
    if !primary { ui.painter().rect_stroke(rect, 17.0, Stroke::new(1.0_f32, LINE)); }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(14.0), if primary { Color32::WHITE } else { INK });
    if enabled && rs.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    enabled && rs.clicked()
}
/// iOS-style on/off switch. Returns true when toggled.
fn switch(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let (rect, rs) = ui.allocate_exact_size(vec2(46.0, 26.0), Sense::click());
    let mut changed = false;
    if rs.clicked() { *on = !*on; changed = true; }
    let t = ui.ctx().animate_bool_with_time(rs.id, *on, 0.15);
    ui.painter().rect_filled(rect, 13.0, LINE.lerp_to_gamma(ACCENT, t));
    ui.painter().circle_filled(pos2(rect.left() + 13.0 + t * 20.0, rect.center().y), 10.0, Color32::WHITE);
    if rs.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    changed
}
/// Titled settings card.
fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(RichText::new(title).size(12.0).color(MUTED));
    egui::Frame::none().fill(CARD).stroke(Stroke::new(1.0_f32, LINE)).rounding(16.0).inner_margin(18.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        add(ui);
    });
    ui.add_space(14.0);
}
fn setting_row(ui: &mut egui::Ui, title: &str, desc: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 70.0).max(120.0));
            ui.label(RichText::new(title).size(15.0).color(INK));
            ui.label(RichText::new(desc).size(13.0).line_height(Some(18.0)).color(MUTED));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}
fn open_folder(p: &std::path::Path) {
    let _ = std::fs::create_dir_all(p);
    #[cfg(windows)]
    { let _ = std::process::Command::new("explorer").arg(p).spawn(); }
    #[cfg(target_os = "macos")]
    { let _ = std::process::Command::new("open").arg(p).spawn(); }
    #[cfg(all(unix, not(target_os = "macos")))]
    { let _ = std::process::Command::new("xdg-open").arg(p).spawn(); }
}
fn show_in_folder(file: &str) {
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", file)).spawn(); }
    #[cfg(target_os = "macos")]
    { let _ = std::process::Command::new("open").arg("-R").arg(file).spawn(); }
    #[cfg(all(unix, not(target_os = "macos")))]
    { if let Some(d) = std::path::Path::new(file).parent() { let _ = std::process::Command::new("xdg-open").arg(d).spawn(); } }
}

/// "105 Em name.mp3" (or the old "[105] [E major] name.mp3") -> "name.mp3"
fn strip_tags(n: &str) -> &str {
    if let Some(r) = n.strip_prefix('[') {
        if let Some((a, rest)) = r.split_once("] [") {
            if !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()) {
                if let Some((_, tail)) = rest.split_once("] ") { return tail; }
            }
        }
    }
    let mut it = n.splitn(3, ' ');
    if let (Some(a), Some(b), Some(rest)) = (it.next(), it.next(), it.next()) {
        let mut c = b.chars();
        let key_ok = matches!(c.next(), Some('A'..='G')) && matches!(c.as_str(), "" | "m" | "#" | "#m" | "b" | "bm");
        if !a.is_empty() && a.len() <= 3 && a.chars().all(|c| c.is_ascii_digit()) && key_ok && !rest.is_empty() { return rest; }
    }
    n
}
/// Renames "name.mp3" to "105 Em name.mp3". Returns the new path (None if unchanged or it failed).
fn retag(path: &str, bpm: i32, key: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    let fname = p.file_name()?.to_str()?;
    let new = format!("{} {} {}", bpm, short_key(key), strip_tags(fname));
    if new == fname { return None; }
    let np = p.with_file_name(new);
    if np.exists() { return None; }
    std::fs::rename(p, &np).ok()?;
    Some(np.to_string_lossy().to_string())
}
/// Rebuilds an analyzer row from a saved database entry (no re-scan).
fn row_from_entry(id: usize, e: &library::Entry) -> Row {
    let meter: &'static str = match e.meter.as_str() { "3/4" => "3/4", "5/4" => "5/4", "6/8" => "6/8", "7/8" => "7/8", _ => "4/4" };
    let feel: &'static str = if e.feel == "triplet" { "triplet" } else { "straight" };
    let alts = if e.alts.is_empty() { vec![(e.key.clone(), e.camelot.clone())] } else { e.alts.clone() };
    let key_sel = alts.iter().position(|a| a.0 == e.key).unwrap_or(0);
    let mut bpms = if e.bpms.is_empty() { vec![e.bpm] } else { e.bpms.clone() };
    if !bpms.iter().any(|b| (b - e.bpm).abs() < 0.01) { bpms.insert(0, e.bpm); }
    let a = Analysis { bpm: e.bpm, bpms, meter, feel, key: e.key.clone(), camelot: e.camelot.clone(), alts, duration: e.duration, samples: std::sync::Arc::new(Vec::new()), sr: 44100 };
    Row { id, key_sel, name: e.title.clone(), path: e.path.clone(), meta: Some((e.artist.clone(), e.title.clone(), e.album.clone())),
          src: Some((e.yt_id.clone(), e.url.clone())), st: RowState::Done(Box::new(a), e.bpm) }
}

fn make_entry(row: &Row, a: &Analysis) -> library::Entry {
    let stem = row.name.rsplit_once('.').map_or(row.name.as_str(), |s| s.0);
    let (artist, title, album) = match &row.meta {
        Some((ar, ti, al)) => (ar.clone(), ti.clone(), al.clone()),
        None => match stem.split_once(" - ") {
            Some((ar, ti)) => (ar.to_string(), ti.to_string(), String::new()),
            None => (String::new(), stem.to_string(), String::new()),
        },
    };
    let added = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (yt_id, url) = row.src.clone().unwrap_or_default();
    library::Entry { title, artist, album, bpm: a.bpm, key: a.key.clone(), camelot: a.camelot.clone(), meter: a.meter.to_string(), feel: a.feel.to_string(), added, path: row.path.clone(),
        url, yt_id, duration: a.duration, bpms: a.bpms.clone(), alts: a.alts.clone() }
}

fn dashed_rrect(p: &egui::Painter, r: Rect, rad: f32, stroke: Stroke) {
    let mut pts: Vec<Pos2> = vec![];
    let corners = [
        (r.right_top() + vec2(-rad, rad), -90.0f32),
        (r.right_bottom() + vec2(-rad, -rad), 0.0),
        (r.left_bottom() + vec2(rad, -rad), 90.0),
        (r.left_top() + vec2(rad, rad), 180.0),
    ];
    for (c, a0) in corners {
        for i in 0..=8 {
            let a = (a0 + 90.0 * i as f32 / 8.0).to_radians();
            pts.push(c + vec2(a.cos(), a.sin()) * rad);
        }
    }
    pts.push(pts[0]);
    p.extend(Shape::dashed_line(&pts, stroke, 6.0, 5.0));
}

fn mmss(s: f32) -> String { format!("{}:{:02}", s as u32 / 60, s as u32 % 60) }
fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() > n { s.chars().take(n - 1).collect::<String>() + "…" } else { s.to_string() }
}

fn draw_row(ui: &mut egui::Ui, row: &Row, w: f32, on: bool, act: &mut Act, copied: Option<(usize, f64, i32)>, now: f64) {
    let (r, _) = ui.allocate_exact_size(vec2(w, 124.0), Sense::hover());
    let p = ui.painter().clone();
    let (cy, l) = (r.center().y, r.left());
    p.rect_filled(r, 22.0, CARD);
    p.rect_stroke(r, 22.0, Stroke::new(1.0_f32, LINE));
    let name = |dy: f32| p.text(pos2(l + 116.0, cy + dy), Align2::LEFT_CENTER, trunc(&row.name, 18), FontId::proportional(17.0), INK);
    match &row.st {
        RowState::Busy => {
            ui.put(Rect::from_center_size(pos2(l + 56.0, cy), vec2(28.0, 28.0)), egui::Spinner::new().color(ACCENT));
            name(-10.0);
            p.text(pos2(l + 116.0, cy + 14.0), Align2::LEFT_CENTER, "Analyzing…", FontId::proportional(14.0), MUTED);
        }
        RowState::Err(e) => {
            name(-10.0);
            p.text(pos2(l + 116.0, cy + 14.0), Align2::LEFT_CENTER, trunc(e, 70), FontId::proportional(14.0), Color32::from_rgb(255, 59, 48));
        }
        RowState::Done(a, sel) if w < 520.0 => { // compact card (phone / narrow window)
            let br = Rect::from_center_size(pos2(l + 40.0, cy), vec2(48.0, 48.0));
            let pr = ui.interact(br, ui.id().with(("play", row.id)), Sense::click());
            p.rect_filled(br, 14.0, if pr.hovered() { LINE } else { CHIP });
            let bc = br.center();
            if on { for dx in [-5.0, 5.0] { p.rect_filled(Rect::from_center_size(bc + vec2(dx, 0.0), vec2(4.0, 16.0)), 1.0, INK); } }
            else { p.add(Shape::convex_polygon(vec![bc + vec2(-6.0, -9.0), bc + vec2(-6.0, 9.0), bc + vec2(9.0, 0.0)], INK, Stroke::NONE)); }
            if pr.clicked() { act.play = Some(row.id); }
            p.text(pos2(l + 76.0, cy - 30.0), Align2::LEFT_CENTER, trunc(&row.name, 16), FontId::proportional(16.0), INK);
            p.text(pos2(l + 76.0, cy - 8.0), Align2::LEFT_CENTER, mmss(a.duration), FontId::proportional(13.0), MUTED);
            let dr = ui.interact(Rect::from_min_max(pos2(l + 72.0, cy - 40.0), pos2(l + 200.0, cy + 48.0)), ui.id().with(("drag", row.id)), Sense::click_and_drag());
            if dr.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::Grab); }
            if drag_trigger(ui, &dr) { act.drag = Some(row.path.clone()); }
            p.text(pos2(l + 76.0, cy + 16.0), Align2::LEFT_CENTER, format!("{} · {}", a.alts[row.key_sel].0, a.alts[row.key_sel].1), FontId::proportional(15.0), INK);
            for (i, (kname, _)) in a.alts.iter().enumerate() {
                let short = kname.replace(" major", "").replace(" minor", "m");
                let cr = Rect::from_center_size(pos2(l + 94.0 + i as f32 * 42.0, cy + 42.0), vec2(38.0, 20.0));
                let rs = ui.interact(cr, ui.id().with(("key", row.id, i)), Sense::click());
                p.rect_filled(cr, 10.0, if i == row.key_sel { ACCENT } else if rs.hovered() { LINE } else { CHIP });
                p.text(cr.center(), Align2::CENTER_CENTER, short, FontId::proportional(12.0), if i == row.key_sel { Color32::WHITE } else { INK });
                if rs.clicked() { act.keysel = Some((row.id, i)); }
            }
            let g = p.layout_no_wrap(format!("{}", sel.round() as i32), FontId::proportional(30.0), Color32::WHITE);
            let gp = pos2(r.right() - 34.0 - g.size().x, cy - 16.0);
            p.text(pos2(gp.x, cy - 38.0), Align2::LEFT_CENTER, "BPM", FontId::proportional(12.0), INK);
            let bb = Rect::from_min_size(gp, g.size()).expand2(vec2(10.0, 3.0));
            let rs = ui.interact(bb, ui.id().with(("bpm", row.id)), Sense::click());
            let pulse = copied.filter(|c| c.0 == row.id).map_or(0.0, |c| { let t = ((now - c.1) / 0.3) as f32; if t < 1.0 { (std::f32::consts::PI * t).sin() } else { 0.0 } });
            if pulse > 0.0 { ui.ctx().request_repaint(); }
            p.rect_filled(bb.expand(-3.0 * (rs.is_pointer_button_down_on() as u8 as f32) - 4.0 * pulse), 10.0, ACCENT);
            p.galley(gp, g, Color32::WHITE);
            if rs.clicked() { act.copy = Some((row.id, sel.round() as i32)); }
            let mut vals: Vec<f32> = a.bpms.clone();
            vals.sort_by(|x, y| x.total_cmp(y));
            for (i, v) in vals.iter().enumerate() {
                let cr = Rect::from_center_size(pos2(r.right() - 50.0 - (vals.len() - 1 - i) as f32 * 38.0, cy + 40.0), vec2(34.0, 20.0));
                let chosen = (v - sel).abs() < 0.01;
                let rs = ui.interact(cr, ui.id().with(("chip", row.id, i)), Sense::click());
                p.rect_filled(cr, 10.0, if chosen { ACCENT } else if rs.hovered() { LINE } else { CHIP });
                p.text(cr.center(), Align2::CENTER_CENTER, format!("{}", v.round() as i32), FontId::proportional(12.0), if chosen { Color32::WHITE } else { INK });
                if rs.clicked() { act.sel = Some((row.id, *v)); }
            }
        }
        RowState::Done(a, sel) => {
            let br = Rect::from_center_size(pos2(l + 56.0, cy), vec2(56.0, 56.0));
            let pr = ui.interact(br, ui.id().with(("play", row.id)), Sense::click());
            p.rect_filled(br, 16.0, if pr.hovered() { LINE } else { CHIP });
            let bc = br.center();
            if on {
                for dx in [-6.0, 6.0] { p.rect_filled(Rect::from_center_size(bc + vec2(dx, 0.0), vec2(5.0, 18.0)), 1.0, INK); }
            } else {
                p.add(Shape::convex_polygon(vec![bc + vec2(-7.0, -11.0), bc + vec2(-7.0, 11.0), bc + vec2(11.0, 0.0)], INK, Stroke::NONE));
            }
            if pr.clicked() { act.play = Some(row.id); }

            // Layout: [play] | title + duration | BPM block | KEY block. The two blocks are anchored to the right edge,
            // so the key always sits right beside the BPM and the title gets whatever space is left.
            let (key_name, key_cam) = &a.alts[row.key_sel];
            let kg = p.layout_no_wrap(key_name.clone(), FontId::proportional(24.0), Color32::WHITE);
            let key_badge_w = kg.size().x + 28.0;
            let key_w = key_badge_w.max(3.0 * 42.0);
            let key_l = r.right() - 22.0 - key_w;
            let bpm_l = key_l - 26.0 - 120.0;
            let tw = (bpm_l - 22.0 - (l + 116.0)).max(60.0);
            for x in [l + 100.0, bpm_l - 13.0, key_l - 13.0] {
                p.line_segment([pos2(x, cy - 34.0), pos2(x, cy + 34.0)], Stroke::new(1.0_f32, LINE));
            }
            p.text(pos2(l + 116.0, cy - 10.0), Align2::LEFT_CENTER, trunc(&row.name, ((tw / 8.4) as usize).max(6)), FontId::proportional(17.0), INK);
            p.text(pos2(l + 116.0, cy + 14.0), Align2::LEFT_CENTER, mmss(a.duration), FontId::proportional(14.0), MUTED);
            let dr = ui.interact(Rect::from_min_size(pos2(l + 108.0, cy - 30.0), vec2(tw + 8.0, 60.0)), ui.id().with(("drag", row.id)), Sense::click_and_drag());
            if dr.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::Grab); }
            if drag_trigger(ui, &dr) { act.drag = Some(row.path.clone()); }
            dr.on_hover_text("Drag into your DAW");

            // BPM badge (click = copy) + tempo choices
            p.text(pos2(bpm_l, cy - 44.0), Align2::LEFT_CENTER, "BPM", FontId::proportional(13.0), INK);
            let g = p.layout_no_wrap(format!("{}", sel.round() as i32), FontId::proportional(34.0), Color32::WHITE);
            let gp = pos2(bpm_l + 10.0, cy - 32.0);
            let bb = Rect::from_min_size(gp, g.size()).expand2(vec2(10.0, 3.0));
            let rs = ui.interact(bb, ui.id().with(("bpm", row.id)), Sense::click());
            let hv = ui.ctx().animate_bool_with_time(ui.id().with(("hv", row.id)), rs.hovered(), 0.12);
            let pulse = copied.filter(|c| c.0 == row.id).map_or(0.0, |c| {
                let t = ((now - c.1) / 0.3) as f32;
                if t < 1.0 { (std::f32::consts::PI * t).sin() } else { 0.0 }
            });
            if pulse > 0.0 { ui.ctx().request_repaint(); }
            if rs.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
            let grow = 2.5 * hv - 3.0 * (rs.is_pointer_button_down_on() as u8 as f32) - 4.0 * pulse;
            p.rect_filled(bb.expand(grow), 10.0, ACCENT.lerp_to_gamma(Color32::from_rgb(0, 92, 190), hv));
            p.galley(gp, g, Color32::WHITE);
            if rs.clicked() { act.copy = Some((row.id, sel.round() as i32)); }
            let mut vals: Vec<f32> = a.bpms.clone();
            vals.sort_by(|x, y| x.total_cmp(y));
            for (i, v) in vals.iter().enumerate() {
                let cr = Rect::from_center_size(pos2(bpm_l + 17.0 + i as f32 * 36.0, cy + 36.0), vec2(33.0, 20.0));
                let chosen = (v - sel).abs() < 0.01;
                let rs = ui.interact(cr, ui.id().with(("chip", row.id, i)), Sense::click());
                p.rect_filled(cr, 10.0, if chosen { ACCENT } else if rs.hovered() { LINE } else { CHIP });
                p.text(cr.center(), Align2::CENTER_CENTER, format!("{}", v.round() as i32), FontId::proportional(12.0), if chosen { Color32::WHITE } else { INK });
                if rs.clicked() { act.sel = Some((row.id, *v)); }
            }

            // KEY badge, styled like the BPM badge + key choices
            p.text(pos2(key_l, cy - 44.0), Align2::LEFT_CENTER, "KEY", FontId::proportional(13.0), INK);
            p.text(pos2(key_l + 36.0, cy - 44.0), Align2::LEFT_CENTER, key_cam, FontId::proportional(13.0), MUTED);
            let kbr = Rect::from_min_size(pos2(key_l, bb.top()), vec2(key_badge_w, bb.height()));
            p.rect_filled(kbr, 10.0, ACCENT);
            p.galley(kbr.center() - kg.size() / 2.0, kg, Color32::WHITE);
            for (i, (kname, _)) in a.alts.iter().enumerate() {
                let short = kname.replace(" major", "").replace(" minor", "m");
                let cr = Rect::from_center_size(pos2(key_l + 19.0 + i as f32 * 42.0, cy + 36.0), vec2(38.0, 20.0));
                let rs = ui.interact(cr, ui.id().with(("key", row.id, i)), Sense::click());
                p.rect_filled(cr, 10.0, if i == row.key_sel { ACCENT } else if rs.hovered() { LINE } else { CHIP });
                p.text(cr.center(), Align2::CENTER_CENTER, short, FontId::proportional(12.0), if i == row.key_sel { Color32::WHITE } else { INK });
                if rs.clicked() { act.keysel = Some((row.id, i)); }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let rename_on = self.settings.rename;
        let mut fresh: Vec<library::Entry> = vec![];
        while let Ok((id, r)) = self.rx.try_recv() {
            if let Some(row) = self.rows.iter_mut().find(|x| x.id == id) {
                row.st = match r { Ok(a) => { let b = a.bpm; RowState::Done(Box::new(a), b) } Err(e) => RowState::Err(e) };
                if let RowState::Done(a, _) = &row.st {
                    if rename_on { if let Some(np) = retag(&row.path, a.bpm.round() as i32, &a.alts[0].0) { row.path = np; } } // "105 Em name.mp3"
                    fresh.push(make_entry(row, a)); // auto-save every scan
                }
            }
        }
        if !fresh.is_empty() {
            for e in fresh { self.lib.retain(|x| x.path != e.path); self.lib.insert(0, e); }
            library::save(&self.lib);
        }
        let mut got: Vec<downloader::Track> = vec![];
        let mut dups: Vec<String> = vec![];
        let mut finished = false;
        if let Some(rx) = &self.up_rx { while let Ok(m) = rx.try_recv() { if m == "\u{0}done" { self.updating = false; } else { self.up_status = m; } } }
        for j in self.dl_jobs.iter_mut() {
            let Some(rx) = &j.rx else { continue };
            loop {
                match rx.try_recv() {
                    Ok(downloader::Msg::Status(st)) => j.status = st,
                    Ok(downloader::Msg::Progress(p)) => { j.prog = p; if !j.is_pl { j.status = format!("Downloading… {}%", (p * 100.0) as i32); } }
                    Ok(downloader::Msg::Done(t)) => {
                        j.count += 1;
                        j.status = format!("Downloaded {}: {}", j.count, t.title);
                        j.label = trunc(&(if j.is_pl && !t.album.is_empty() { t.album.clone() } else { t.title.clone() }), 60);
                        got.push(t);
                    }
                    Ok(downloader::Msg::Duplicate(id)) => { j.state = JobState::Dup; dups.push(id); }
                    Ok(downloader::Msg::Err(e)) => { j.state = JobState::Failed; j.status = format!("Error: {e}"); }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => { if j.state == JobState::Active { j.state = JobState::Done; } break; }
                }
            }
            if j.state != JobState::Active { j.rx = None; finished = true; }
        }
        for id in dups { // same song again: show the saved scan instead of downloading
            if let Some(e) = self.lib.iter().find(|e| e.yt_id == id).cloned() {
                if !self.rows.iter().any(|r| r.path == e.path) { let row = row_from_entry(self.next_id, &e); self.next_id += 1; self.rows.insert(0, row); }
            }
        }
        for t in got {
            self.session_ids.insert(t.id.clone());
            self.add(vec![t.path.clone()]);
            self.rows[0].name = t.title.clone();
            self.rows[0].src = Some((t.id.clone(), t.url.clone()));
            self.rows[0].meta = Some((t.artist, t.title, t.album));
        }
        if finished { self.pump(ctx); }
        self.dl_jobs.retain(|j| !matches!(j.state, JobState::Done | JobState::Dup)); // finished jobs disappear; failed ones stay so the error is visible
        match self.sink.as_ref().map(|s| s.empty()) {
            Some(true) => { self.sink = None; self.playing = None; }
            Some(false) => ctx.request_repaint_after(Duration::from_millis(250)),
            None => {}
        }
        let hover = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let now = ctx.input(|i| i.time);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        let own = self.own_drag.clone(); // a song we dragged out must not be re-added if it lands back on our window
        let dropped: Vec<PathBuf> = dropped.into_iter().filter(|p| own.as_ref().map_or(true, |(o, t)| !(o == p && now - *t < 60.0))).collect();
        if !dropped.is_empty() { self.add(dropped); }
        let (playing, paused) = (self.playing, self.sink.as_ref().map_or(true, |s| s.is_paused()));
        let (mut act, mut clear, mut export, mut pick) = (Act::default(), false, false, None::<Vec<PathBuf>>);
        egui::TopBottomPanel::top("tabs").frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(24.0, 8.0))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let tabs: &[(&str, usize)] = &[("Studio", 0), ("Library", 2), ("Settings", 3)];
                for (l, t) in tabs {
                    let on = if *t == 0 { self.tab <= 1 } else { self.tab == *t };
                    let btn = egui::Button::new(RichText::new(*l).size(15.0).color(if on { Color32::WHITE } else { INK })).fill(if on { ACCENT } else { CARD }).rounding(16.0).min_size(vec2(88.0, 30.0));
                    if ui.add(btn).clicked() { self.tab = *t; }
                }
            });
        });
        let studio = self.tab <= 1;
        if self.tab == 2 {
            egui::CentralPanel::default().frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::same(24.0))).show(ctx, |ui| self.library_ui(ui));
        }
        if self.tab == 3 {
            egui::CentralPanel::default().frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::same(24.0))).show(ctx, |ui| self.settings_ui(ui));
        }
        if studio {
        egui::CentralPanel::default().frame(egui::Frame::none().fill(BG)).show(ctx, |ui| {
            let (h, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
            let p = ui.painter().clone();
            let tg = p.layout_no_wrap("GRAB LAB".to_string(), FontId::proportional(24.0), INK);
            let tw = tg.size().x;
            p.galley(pos2(h.left() + 32.0, h.center().y - tg.size().y / 2.0), tg, INK);
            p.text(pos2(h.left() + 32.0 + tw + 10.0, h.center().y + 5.0), Align2::LEFT_CENTER, "by Taal Lab", FontId::proportional(12.0), MUTED);
            if !self.rows.is_empty() {
                for (i, lbl) in ["Export CSV", "Clear"].iter().enumerate() {
                    let br = Rect::from_center_size(pos2(h.right() - 150.0 + i as f32 * 100.0, h.center().y), vec2(if i == 0 { 100.0 } else { 70.0 }, 28.0));
                    let rs = ui.interact(br, ui.id().with(("hdr", i)), Sense::click());
                    p.rect_filled(br, 14.0, if rs.hovered() { LINE } else { CARD });
                    p.text(br.center(), Align2::CENTER_CENTER, *lbl, FontId::proportional(13.0), INK);
                    if rs.clicked() { if i == 0 { export = true } else { clear = true } }
                }
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(14.0);
                    let w = 760.0f32.min(ui.available_width() - 48.0);
                    self.download_bar(ui, w);
                    ui.add_space(14.0);
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 214.0), Sense::click());
                    let p = ui.painter().clone();
                    p.rect_filled(r, 22.0, if hover { Color32::from_rgb(232, 232, 237) } else { CARD });
                    dashed_rrect(&p, r.shrink(1.0), 22.0, Stroke::new(1.3_f32, if hover { ACCENT } else { LINE }));
                    let c = r.center_top() + vec2(0.0, 50.0);
                    p.rect_filled(Rect::from_center_size(c, vec2(52.0, 52.0)), 15.0, ACCENT);
                    let s = Stroke::new(2.5_f32, Color32::WHITE);
                    p.line_segment([c + vec2(0.0, 6.0), c + vec2(0.0, -11.0)], s);
                    p.add(Shape::line(vec![c + vec2(-7.0, -4.0), c + vec2(0.0, -11.0), c + vec2(7.0, -4.0)], s));
                    p.add(Shape::line(vec![c + vec2(-11.0, 6.0), c + vec2(-11.0, 12.0), c + vec2(11.0, 12.0), c + vec2(11.0, 6.0)], s));
                    p.text(r.center() + vec2(0.0, 32.0), Align2::CENTER_CENTER, "Drop your files here", FontId::proportional(22.0), INK);
                    p.text(r.center() + vec2(0.0, 58.0), Align2::CENTER_CENTER, "or click to browse", FontId::proportional(15.0), MUTED);
                    let chip = Rect::from_center_size(r.center() + vec2(0.0, 84.0), vec2(250.0, 26.0));
                    p.rect_filled(chip, 13.0, CHIP);
                    p.text(chip.center(), Align2::CENTER_CENTER, "MP3 · WAV · FLAC · M4A · OGG", FontId::proportional(13.0), INK);
                    if resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                    if resp.clicked() {
                        pick = rfd::FileDialog::new().add_filter("Audio", &["mp3", "wav", "flac", "m4a", "aac", "ogg"]).pick_files();
                    }
                    ui.add_space(14.0);
                    for row in &self.rows {
                        draw_row(ui, row, w, playing == Some(row.id) && !paused, &mut act, self.copied, now);
                        ui.add_space(10.0);
                    }
                    ui.add_space(24.0);
                });
            });
        });
        }

        if let Some((id, v)) = act.sel {
            let mut upd = None;
            if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) {
                if let RowState::Done(a, s) = &mut row.st {
                    *s = v;
                    let old = row.path.clone();
                    if rename_on { if let Some(np) = retag(&row.path, v.round() as i32, &a.alts[row.key_sel].0) { row.path = np; } }
                    upd = Some((old, row.path.clone()));
                }
            }
            if let Some((old, new)) = upd { // a corrected tempo is saved to the library too
                if let Some(e) = self.lib.iter_mut().find(|e| e.path == old) { e.bpm = v; e.path = new; }
                library::save(&self.lib);
            }
        }
        if let Some((id, i)) = act.keysel {
            let mut upd = None;
            if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) {
                row.key_sel = i;
                let old = row.path.clone();
                if let RowState::Done(a, s) = &row.st {
                    if rename_on { if let Some(np) = retag(&row.path, s.round() as i32, &a.alts[i].0) { row.path = np; } }
                    upd = Some((old, row.path.clone(), a.alts[i].clone()));
                }
            }
            if let Some((old, new, (k, c))) = upd {
                if let Some(e) = self.lib.iter_mut().find(|e| e.path == old) { e.key = k; e.camelot = c; e.path = new; }
                library::save(&self.lib);
            }
        }
        if let Some(id) = act.play { self.toggle(id); }
        let mouse_down = left_down(ctx);
        if !mouse_down { self.drag_latch = false; }
        if act.drag.is_none() { act.drag = self.lib_drag.take(); } // drag from the Library tab
        #[cfg(any(windows, target_os = "macos"))]
        {
            // drag the audio file out of the window into a DAW / Explorer / Finder.
            // Only ONE OS drag per physical mouse press: egui can keep a stale "button down" state after an OS drag,
            // which used to start the drag again and again and left the mouse stuck.
            if let Some(path) = act.drag.take() {
                if mouse_down && !self.drag_latch {
                    self.drag_latch = true;
                    self.own_drag = Some((PathBuf::from(&path), now));
                    let _ = drag::start_drag(&*frame, drag::DragItem::Files(vec![PathBuf::from(path)]), drag::Image::Raw(include_bytes!("../assets/icon.png").to_vec()), |_, _| {}, drag::Options::default());
                    #[cfg(windows)]
                    release_mouse_capture();
                }
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = &frame;
        if let Some((id, v)) = act.copy { ctx.copy_text(v.to_string()); self.copied = Some((id, now, v)); }
        if clear { self.rows.clear(); self.sink = None; self.playing = None; }
        if export {
            if let Some(p) = rfd::FileDialog::new().set_file_name("keybpm_results.csv").save_file() { let _ = std::fs::write(p, self.csv()); }
        }
        if let Some(p) = pick { self.add(p); }
        // "Copied" toast at the bottom: slides up, holds, fades out
        if let Some((_, t0, _)) = self.copied {
            let age = (now - t0) as f32;
            if age < 1.8 {
                let fade = 1.0 - ((age - 1.3) / 0.5).clamp(0.0, 1.0);
                let rise = (age / 0.2).min(1.0);
                let al = (fade * 255.0) as u8;
                let sr = ctx.screen_rect();
                let rect = Rect::from_center_size(pos2(sr.center().x, sr.bottom() - 34.0 + 10.0 * (1.0 - rise)), vec2(84.0, 28.0));
                let lp = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("toast")));
                lp.rect_filled(rect, 14.0, Color32::from_rgba_unmultiplied(29, 29, 31, (al as f32 * 0.92) as u8));
                lp.text(rect.center(), Align2::CENTER_CENTER, "Copied", FontId::proportional(14.0), Color32::from_rgba_unmultiplied(255, 255, 255, al));
                ctx.request_repaint();
            } else {
                self.copied = None;
            }
        }
    }
}

fn main() -> eframe::Result {
    let a: Vec<String> = std::env::args().collect();
    if a.get(1).map_or(false, |s| s == "--eval") {
        analysis::eval(a.get(2).map(|s| s.as_str()).unwrap_or("tests.csv"));
        return Ok(());
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 860.0]).with_min_inner_size([360.0, 600.0])
            .with_icon(std::sync::Arc::new(egui::IconData { rgba: include_bytes!("../assets/icon.rgba").to_vec(), width: 256, height: 256 })),
        ..Default::default()
    };
    eframe::run_native("Grab Lab", opts, Box::new(move |cc| {
        let mut v = egui::Visuals::light();
        v.selection.bg_fill = ACCENT;
        v.extreme_bg_color = Color32::WHITE;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] { w.rounding = egui::Rounding::same(10.0); }
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
        cc.egui_ctx.set_visuals(v);
        // Fallback font so Hindi / Marathi / Tamil... song titles show glyphs instead of boxes
        let mut fonts = egui::FontDefinitions::default();
        for p in [r"C:\Windows\Fonts\Nirmala.ttf", r"C:\Windows\Fonts\Nirmala.ttc", "/System/Library/Fonts/Supplemental/Devanagari Sangam MN.ttc", "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf"] {
            if let Ok(bytes) = std::fs::read(p) {
                fonts.font_data.insert("indic".into(), egui::FontData::from_owned(bytes));
                fonts.families.entry(egui::FontFamily::Proportional).or_default().push("indic".into());
                break;
            }
        }
        cc.egui_ctx.set_fonts(fonts);
        let mut app = App::new(cc.egui_ctx.clone());
        if app.settings.auto_update { app.start_update(cc.egui_ctx.clone()); }
        app.add(a.iter().skip(1).map(PathBuf::from).collect()); // files dragged onto the exe
        Ok(Box::new(app))
    }))
}
