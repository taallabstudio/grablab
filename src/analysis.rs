use rustfft::{num_complex::Complex, FftPlanner};
use std::{sync::Arc, error::Error, f32::consts::PI, fs::File, path::Path};
use symphonia::core::{
    audio::SampleBuffer, codecs::DecoderOptions, formats::FormatOptions, io::MediaSourceStream,
    meta::MetadataOptions, probe::Hint,
};

type R<T> = Result<T, Box<dyn Error>>;
const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const CAMELOT_MAJ: [u8; 12] = [8, 3, 10, 5, 12, 7, 2, 9, 4, 11, 6, 1];
// Krumhansl-Kessler key profiles


pub fn decode(path: &str) -> R<(Vec<f32>, u32)> {
    let mss = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = Path::new(path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let probed = symphonia::default::get_probe().format(
        &hint, mss, &FormatOptions::default(), &MetadataOptions::default(),
    )?;
    let mut fmt = probed.format;
    let track = fmt.default_track().ok_or("no audio track")?;
    let (id, params) = (track.id, track.codec_params.clone());
    let sr = params.sample_rate.ok_or("unknown sample rate")?;
    let mut dec = symphonia::default::get_codecs().make(&params, &DecoderOptions::default())?;
    let mut out = Vec::new();
    while let Ok(pkt) = fmt.next_packet() {
        if pkt.track_id() != id {
            continue;
        }
        if let Ok(buf) = dec.decode(&pkt) {
            let spec = *buf.spec();
            let ch = spec.channels.count().max(1);
            let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
            sb.copy_interleaved_ref(buf);
            out.extend(sb.samples().chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32));
        }
    }
    Ok((out, sr))
}

/// Hann-windowed STFT; calls `f` with the magnitude spectrum (n/2 bins) of each frame.
fn stft(x: &[f32], n: usize, hop: usize, mut f: impl FnMut(&[f32])) {
    let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos()).collect();
    let mut buf = vec![Complex::new(0.0, 0.0); n];
    let mut mag = vec![0.0; n / 2];
    let mut pos = 0;
    while pos + n <= x.len() {
        for i in 0..n {
            buf[i] = Complex::new(x[pos + i] * win[i], 0.0);
        }
        fft.process(&mut buf);
        for k in 0..n / 2 {
            mag[k] = buf[k].norm();
        }
        f(&mag);
        pos += hop;
    }
}

const BAND_HZ: [f32; 7] = [30.0, 150.0, 400.0, 1000.0, 2500.0, 6000.0, 12000.0];

/// Multi-band onset envelope: each of 6 bands is flux-computed and normalised, so
/// tabla/dholak, vocals and strings all contribute to the beat evidence.
fn onset_env(x: &[f32], sr: u32) -> (Vec<f32>, f32) {
    let (n, hop) = (1024, 512);
    let fps = sr as f32 / hop as f32;
    let eb: Vec<usize> = BAND_HZ.iter().map(|h| ((h * n as f32 / sr as f32) as usize).clamp(1, n / 2)).collect();
    let mut prev = vec![0.0f32; n / 2];
    let mut rows: Vec<[f32; 6]> = Vec::new();
    stft(x, n, hop, |m| {
        let mut r = [0.0f32; 6];
        for b in 0..6 {
            for k in eb[b]..eb[b + 1] {
                let c = (1.0 + 100.0 * m[k]).ln();
                r[b] += (c - prev[k]).max(0.0);
                prev[k] = c;
            }
        }
        rows.push(r);
    });
    let mut mean = [1e-6f32; 6];
    for r in &rows {
        for b in 0..6 {
            mean[b] += r[b] / rows.len() as f32;
        }
    }
    let env: Vec<f32> = rows.iter().map(|r| (0..6).map(|b| r[b] / mean[b]).sum()).collect();
    let w = (fps * 0.5) as usize;
    let env2 = (0..env.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(w), (i + w).min(env.len()));
            (env[i] - env[a..b].iter().sum::<f32>() / (b - a) as f32).max(0.0)
        })
        .collect();
    (env2, fps)
}

fn at(e: &[f32], t: f32) -> f32 {
    if t < 0.0 || t >= (e.len() - 1) as f32 {
        return 0.0;
    }
    let (i, f) = (t as usize, t - t.floor());
    e[i] * (1.0 - f) + e[i + 1] * f
}
fn pk(e: &[f32], t: f32) -> f32 {
    (-1..=1).map(|d| at(e, t + d as f32)).fold(0.0, f32::max)
}
/// Comb-filter score of period `p` (frames): mean onset strength on the best-phase beat grid.
fn comb(e: &[f32], p: f32) -> (f32, f32) {
    let mut best = (0.0, 0.0);
    for s in 0..(p * 2.0).ceil() as usize {
        let ph = s as f32 * 0.5;
        let (mut sum, mut c, mut t) = (0.0f32, 0.0f32, ph);
        while t < (e.len() - 1) as f32 {
            sum += at(e, t);
            c += 1.0;
            t += p;
        }
        let sc = sum / c.max(1.0);
        if sc > best.0 {
            best = (sc, ph);
        }
    }
    best
}

/// Local comb-filter search around `c0` BPM (x lo .. x hi, 0.1 BPM steps). Returns (best score, best BPM).
fn refine(e: &[f32], fps: f32, c0: f32, lo: f32, hi: f32) -> (f32, f32) {
    let (mut bs, mut bb, mut b) = (-1.0f32, c0, c0 * lo);
    while b <= c0 * hi {
        let s = comb(e, 60.0 * fps / b).0;
        if s > bs { bs = s; bb = b; }
        b += 0.1;
    }
    (bs, bb)
}

/// Accent autocorrelation of beat strengths at lags 0..=7 beats (bar-length evidence).
fn accent_r(e: &[f32], fps: f32, bpm: f32) -> Vec<f32> {
    let p = 60.0 * fps / bpm;
    let ph = comb(e, p).1;
    let nb = ((e.len() as f32 - ph) / p) as usize;
    if nb < 16 { return vec![0.0; 8]; }
    let bt: Vec<f32> = (0..nb).map(|i| pk(e, ph + i as f32 * p)).collect();
    let mu = bt.iter().sum::<f32>() / nb as f32;
    let d: Vec<f32> = bt.iter().map(|v| v - mu).collect();
    let var = d.iter().map(|v| v * v).sum::<f32>() / nb as f32 + 1e-9;
    (0..=7).map(|m| if m == 0 { 1.0 } else { (0..nb - m).map(|i| d[i] * d[i + m]).sum::<f32>() / (nb - m) as f32 / var }).collect()
}

/// Returns (beat BPM, meter, feel).
fn tempo(e: &[f32], fps: f32) -> (f32, &'static str, &'static str, Vec<f32>) {
    let (lmin, lmax) = ((60.0 * fps / 220.0) as usize, (60.0 * fps / 50.0) as usize);
    let (n, nl) = (e.len(), 4 * lmax + 1);
    let ac: Vec<f32> = (0..=nl)
        .map(|l| if l >= n { 0.0 } else { (0..n - l).map(|i| e[i] * e[i + l]).sum::<f32>() / (n - l) as f32 })
        .collect();
    let a0 = ac[0].max(1e-9);
    // beat period is reinforced by its bar-level multiples (2x,3x,4x) - key for 3/4, 7/8 etc.
    let score = |l: usize| {
        let bpm = 60.0 * fps / l as f32;
        let prior = (-0.5 * (bpm / 100.0).log2().powi(2) / 0.64).exp();
        [1.0f32, 0.6, 0.4, 0.3].iter().enumerate().map(|(k, w)| w * ac[(k + 1) * l]).sum::<f32>() / a0 * prior
    };
    let best = (lmin.max(2)..=lmax).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
    // refine with a comb-filter search of +-3% in 0.1 BPM steps
    let b0 = 60.0 * fps / best as f32;
    let (mut bb, mut bs, mut b) = (b0, f32::MIN, b0 * 0.97);
    while b <= b0 * 1.03 {
        let (s, _) = comb(e, 60.0 * fps / b);
        if s > bs {
            bs = s;
            bb = b;
        }
        b += 0.1;
    }
    // 3:4 / 2:3 re-check: pulses locked on a 3-grouping (tresillo / dotted feel) are a common error.
    let mu = e.iter().sum::<f32>() / e.len() as f32;
    let base = (comb(e, 60.0 * fps / bb).0 - mu).max(1e-9);
    let mut pick = (base, bb); // (threshold-scaled contrast, bpm): best candidate wins, base keeps ties
    for (r, thr) in [(0.75f32, 0.92f32), (1.5, 0.9)] {
        let c0 = bb * r;
        if !(50.0..=220.0).contains(&c0) { continue; }
        let (mut cs, mut cb, mut x) = (0.0f32, c0, c0 * 0.98);
        while x <= c0 * 1.02 {
            let sc = comb(e, 60.0 * fps / x).0;
            if sc > cs { cs = sc; cb = x; }
            x += 0.1;
        }
        let scaled = (cs - mu) / thr;
        if scaled > pick.0 { pick = (scaled, cb); }
    }
    bb = pick.1;
    // 5:4 fix: a 5-beat "bar" at the picked pulse is usually a 4-beat bar at a 1.25x faster pulse (e.g. 84 -> 105)
    let r0 = accent_r(e, fps, bb);
    let m0 = *[3usize, 4, 5, 6, 7].iter().max_by(|a, b| r0[**a].total_cmp(&r0[**b])).unwrap();
    if m0 == 5 && bb * 1.25 <= 220.0 {
        let (_, cb) = refine(e, fps, bb * 1.25, 0.98, 1.02);
        if accent_r(e, fps, cb)[4] >= 0.7 * r0[5] { bb = cb; }
    }
    let p = 60.0 * fps / bb;
    let (_, ph) = comb(e, p);
    let nbts = ((e.len() as f32 - ph) / p) as usize;
    let (mut meter, mut feel) = ("4/4", "straight");
    if nbts >= 16 {
        let bts: Vec<f32> = (0..nbts).map(|i| pk(e, ph + i as f32 * p)).collect();
        let mu = bts.iter().sum::<f32>() / nbts as f32;
        let d: Vec<f32> = bts.iter().map(|v| v - mu).collect();
        let var = d.iter().map(|v| v * v).sum::<f32>() / nbts as f32 + 1e-9;
        let r: Vec<f32> = (0..=7)
            .map(|m| if m == 0 { 1.0 } else { (0..nbts - m).map(|i| d[i] * d[i + m]).sum::<f32>() / (nbts - m) as f32 / var })
            .collect();
        let mut m = *[3usize, 4, 5, 6, 7].iter().max_by(|a, b| r[**a].total_cmp(&r[**b])).unwrap();
        if m == 6 && r[3] >= 0.85 * r[6] {
            m = 3;
        }
        meter = ["", "", "", "3/4", "4/4", "5/4", "6/8", "7/8"][m];
        let (mut du, mut tr) = (0.0f32, 0.0f32);
        for i in 0..nbts {
            let t = ph + i as f32 * p;
            du += pk(e, t + p / 2.0);
            tr += (pk(e, t + p / 3.0) + pk(e, t + 2.0 * p / 3.0)) / 2.0;
        }
        if tr > 1.2 * du {
            feel = "triplet";
        }
    }
    // Candidate tempos for the UI chips. Picking ONE tempo is ambiguous (2x, 3:2, 4:3...), but the right one is
    // almost always among the best autocorrelation peaks (35-38 of 42 test songs) under a broader tempo prior.
    let sc2: Vec<f32> = (0..=lmax).map(|l| {
        if l < lmin { return 0.0; }
        let pr = (-0.5 * (60.0 * fps / l as f32 / 115.0).log2().powi(2)).exp();
        let s: f32 = [1.0f32, 0.25, 0.15, 0.1].iter().enumerate().map(|(k, w)| w * ac[(k + 1) * l]).sum();
        (s + 0.5 * ac[(l / 2).max(1)]) / a0 * pr
    }).collect();
    let mut pk: Vec<usize> = (lmin + 1..lmax).filter(|&l| sc2[l] >= sc2[l - 1] && sc2[l] > sc2[l + 1]).collect();
    pk.sort_by(|&x, &y| sc2[y].total_cmp(&sc2[x]));
    let mut chips = vec![bb];
    for l in pk {
        let b = 60.0 * fps / l as f32;
        if chips.iter().all(|o| (b - o).abs() > 0.04 * o) { chips.push(refine(e, fps, b, 0.98, 1.02).1); }
        if chips.len() == 3 { break; }
    }
    (bb, meter, feel, chips)
}

const AMAJ: [f32; 12] = [0.238, 0.006, 0.111, 0.006, 0.137, 0.094, 0.016, 0.214, 0.009, 0.080, 0.008, 0.081];
const AMIN: [f32; 12] = [0.220, 0.006, 0.104, 0.123, 0.019, 0.103, 0.012, 0.214, 0.062, 0.022, 0.061, 0.052];

/// Key detection (tuned on 42 labeled songs, see README): time-median spectral peaks -> tuning estimate ->
/// harmonic folding (each peak also votes for the pitch classes of its subharmonics 1/2, 1/3, 1/4) ->
/// Albrecht-Shanahan key profiles. Returns the 3 best keys as (tonic, is_major, correlation), best first.
pub fn analyze_key(x: &[f32], sr: u32) -> Vec<(usize, bool, f32)> {
    let n = 16384;
    let (k0, k1) = (((80.0 * n as f32 / sr as f32) as usize).max(2), (2000.0 * n as f32 / sr as f32) as usize);
    let mut fr: Vec<Vec<f32>> = Vec::new();
    stft(x, n, n / 2, |m| fr.push(m[k0 - 1..=k1].iter().map(|v| (1.0 + 10.0 * v).ln()).collect()));
    let (nb, t) = (k1 - k0 + 2, fr.len());
    let mut peaks: Vec<(f32, f32)> = Vec::new(); // (midi pitch, weight)
    for i in 0..t {
        let h: Vec<f32> = (0..nb)
            .map(|j| {
                let mut w: Vec<f32> = (i.saturating_sub(3)..(i + 4).min(t)).map(|q| fr[q][j]).collect();
                let mid = w.len() / 2;
                *w.select_nth_unstable_by(mid, |p, q| p.total_cmp(q)).1
            })
            .collect();
        let mx = h.iter().cloned().fold(0.0, f32::max);
        // frames that are mostly drums/noise have flat spectra: weight each frame by how tonal it is
        let tonal = (mx / (h.iter().sum::<f32>() / nb as f32).max(1e-6) - 1.0).max(0.0);
        for j in 1..nb - 1 {
            if h[j] > h[j - 1] && h[j] >= h[j + 1] && h[j] > 0.45 * mx {
                let d = h[j - 1] - 2.0 * h[j] + h[j + 1];
                let off = if d < -1e-6 { 0.5 * (h[j - 1] - h[j + 1]) / d } else { 0.0 };
                let f = ((k0 - 1 + j) as f32 + off) * sr as f32 / n as f32;
                peaks.push((69.0 + 12.0 * (f / 440.0).log2(), h[j] * h[j] * tonal * (200.0 / f).clamp(0.35, 1.0)));
            }
        }
    }
    let (mut s, mut c) = (0.0f32, 0.0f32);
    for &(m, w) in &peaks {
        let a = 2.0 * PI * (m - m.floor());
        s += w * a.sin();
        c += w * a.cos();
    }
    let tune = s.atan2(c) / (2.0 * PI); // detuning from A=440 in semitones
    let mut chroma = [0.0f32; 12];
    for &(m, w) in &peaks {
        for k in 1..=4i32 {
            let x = m - 12.0 * (k as f32).log2() - tune;
            let (lo, fr) = (x.floor(), x - x.floor());
            let wk = w * 0.8f32.powi(k - 1);
            chroma[(lo as i32).rem_euclid(12) as usize] += wk * (1.0 - fr); // soft-bin between neighbours
            chroma[(lo as i32 + 1).rem_euclid(12) as usize] += wk * fr;
        }
    }
    let corr = |p: &[f32; 12], shift: usize| {
        let v: Vec<f32> = (0..12).map(|i| chroma[(i + shift) % 12]).collect();
        let (mv, mp) = (v.iter().sum::<f32>() / 12.0, p.iter().sum::<f32>() / 12.0);
        let (mut num, mut dv, mut dp) = (0.0f32, 0.0f32, 0.0f32);
        for i in 0..12 {
            num += (v[i] - mv) * (p[i] - mp);
            dv += (v[i] - mv).powi(2);
            dp += (p[i] - mp).powi(2);
        }
        num / (dv * dp).sqrt().max(1e-9)
    };
    let mut all: Vec<(usize, bool, f32)> = Vec::new();
    for t in 0..12 {
        all.push((t, true, corr(&AMAJ, t)));
        all.push((t, false, corr(&AMIN, t)));
    }
    all.sort_by(|a, b| b.2.total_cmp(&a.2));
    all.truncate(3);
    all
}

pub struct Analysis {
    pub bpm: f32,
    pub bpms: Vec<f32>, // candidate tempos (first = chosen)
    pub meter: &'static str,
    pub feel: &'static str,
    pub key: String,
    pub camelot: String,
    pub alts: Vec<(String, String)>, // top-3 candidate keys (name, Camelot), best first
    pub duration: f32,
    pub samples: Arc<Vec<f32>>,
    pub sr: u32,
}

pub fn analyze(path: &str) -> Result<Analysis, String> {
    let (x, sr) = decode(path).map_err(|e| e.to_string())?;
    if x.len() < sr as usize * 8 {
        return Err("Audio is too short (need at least 8 seconds)".into());
    }
    let duration = x.len() as f32 / sr as f32;
    let max = sr as usize * 150; // analyse up to 150 s from the middle
    let seg: &[f32] = if x.len() > max { let s = (x.len() - max) / 2; &x[s..s + max] } else { &x };
    let (e, fps) = onset_env(seg, sr);
    let (bpm, meter, feel, bpms) = tempo(&e, fps);
    // key uses up to 6 minutes (not just the middle 150 s) so sparse/drum-only sections don't decide it
    let kmax = sr as usize * 360;
    let kseg: &[f32] = if x.len() > kmax { let s = (x.len() - kmax) / 2; &x[s..s + kmax] } else { &x };
    let keys = analyze_key(kseg, sr);
    let (t, major, _) = keys[0];
    let camelot = if major { format!("{}B", CAMELOT_MAJ[t]) } else { format!("{}A", CAMELOT_MAJ[(t + 3) % 12]) };
    let key = format!("{} {}", NOTES[t], if major { "major" } else { "minor" });
    let alts = keys.iter().map(|&(t, mj, _)| (
        format!("{} {}", NOTES[t], if mj { "major" } else { "minor" }),
        if mj { format!("{}B", CAMELOT_MAJ[t]) } else { format!("{}A", CAMELOT_MAJ[(t + 3) % 12]) },
    )).collect();
    Ok(Analysis { bpm, bpms, meter, feel, key, camelot, alts, duration, samples: Arc::new(x), sr })
}

fn parse_key(s: &str) -> Option<(usize, bool)> {
    let s = s.trim();
    let mut ch = s.chars();
    let base = match ch.next()?.to_ascii_uppercase() { 'C' => 0, 'D' => 2, 'E' => 4, 'F' => 5, 'G' => 7, 'A' => 9, 'B' => 11, _ => return None };
    let rest: String = ch.collect();
    let (acc, rest) = if let Some(r) = rest.strip_prefix('#') { (1, r.to_string()) } else if let Some(r) = rest.strip_prefix('b') { (11, r.to_string()) } else { (0, rest) };
    let rest = rest.trim().to_lowercase();
    Some(((base + acc) % 12, rest.starts_with('m') && !rest.starts_with("maj")))
}

/// Benchmark: CSV lines `path,bpm,key` (e.g. `D:\songs\a.mp3,80,E minor`). Writes eval_report.txt.
pub fn eval(csv: &str) {
    let txt = std::fs::read_to_string(csv).unwrap_or_default();
    let (mut n, mut t1, mut t2, mut k1, mut k2) = (0i32, 0i32, 0i32, 0i32, 0i32);
    let (mut k3, mut t3) = (0i32, 0i32);
    let mut out = String::new();
    for line in txt.lines().filter(|l| l.contains(',')) {
        let c: Vec<&str> = line.split(',').map(|s| s.trim_matches(|ch: char| ch == '"' || ch == '\u{feff}' || ch.is_whitespace())).collect();
        let (Ok(gt), Some((gt_t, gt_m))) = (c.get(1).unwrap_or(&"").parse::<f32>(), parse_key(c.get(2).unwrap_or(&""))) else { continue };
        n += 1;
        let a = match analyze(c[0]) { Ok(a) => a, Err(e) => { out += &format!("{}: FAILED ({e})\n", c[0]); continue } };
        let ok1 = (a.bpm - gt).abs() <= 0.04 * gt;
        let ok2 = [1.0, 0.5, 2.0, 1.5, 2.0 / 3.0, 3.0, 1.0 / 3.0].iter().any(|r| (a.bpm * r - gt).abs() <= 0.04 * gt);
        let (kt, km) = parse_key(&a.key).unwrap();
        let kok = kt == gt_t && km == gt_m;
        let t3hit = a.bpms.iter().any(|&b| (b - gt).abs() <= 0.04 * gt);
        let k3hit = a.alts.iter().any(|(k, _)| parse_key(k) == Some((gt_t, gt_m)));
        let rel = kok || (gt_m != km && ((gt_m && kt == (gt_t + 3) % 12) || (!gt_m && kt == (gt_t + 9) % 12)));
        (t1 += ok1 as i32, t2 += ok2 as i32, k1 += kok as i32, k2 += rel as i32, k3 += k3hit as i32, t3 += t3hit as i32);
        out += &format!("{} | want {gt:.1} {} | got {:.1} {} {} {} | bpm {} key {}\n", c[0], c[2], a.bpm, a.key, a.meter, a.feel, if ok1 { "OK" } else if ok2 { "octave/ratio" } else { "WRONG" }, if kok { "OK" } else if rel { "relative" } else { "WRONG" });
    }
    let pc = |v: i32| 100.0 * v as f32 / n.max(1) as f32;
    out += &format!("\n{n} files | BPM within 4%: {:.0}% | BPM in top-3 chips: {:.0}% | BPM incl. 2x/1.5x/3x: {:.0}% | key exact: {:.0}% | key exact or relative: {:.0}% | key in top 3: {:.0}%\n", pc(t1), pc(t3), pc(t2), pc(k1), pc(k2), pc(k3));
    println!("{out}");
    let _ = std::fs::write("eval_report.txt", out);
}
