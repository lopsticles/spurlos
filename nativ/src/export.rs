//! Export: Timeline -> ein ffmpeg-Aufruf mit Filtergraph, gerendert direkt aus den
//! Originalen in die Zieldatei. Keine Zwischendateien, kein Zwei-Pass-Log.
//! Bricht der Export ab oder scheitert, wird die unfertige Zieldatei geloescht -
//! sonst laege ein Schnipsel herum.
//!
//! Filtergraph unveraendert aus Stufe 2 (WebView-Version): Einpassen mit Rand,
//! feste Bildrate (Android-VFR), HDR -> SDR per zscale + Hable, keine Metadaten
//! der Quellen (GPS!).
//!
//! Neu (N4):
//!  - Dekodierung erst schnell mit d3d11va. FFmpegs d3d11va scheitert an sehr
//!    grossen Bildern (z. B. 4K HEVC 100 Mbit/s: kaputte Bilder). Meldet ffmpeg
//!    das, startet der Export automatisch neu mit d3d12va (langsamer, korrekt).
//!  - Kodierer: Intel QSV, sonst NVIDIA NVENC, AMD AMF, sonst Software - damit
//!    der Export auch auf anderen PCs geht. Welcher klappt, wird kurz geprueft.

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::dekoder::{sperren, Weck};
use crate::medien::{Art, MedienInfo};
use crate::ff::atempo_kette;
use crate::projekt::{BildEinst, Lage, TonEinst, UeArt, Uebergang, HELL_MAX, TEMPO_MAX, TEMPO_MIN};

/// Kein Konsolenfenster fuer ffmpeg
const OHNE_FENSTER: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Qualitaet {
    Hoch,
    Mittel,
    Klein,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dekodierung {
    /// d3d11va: schnell, scheitert an sehr grossen Bildern
    Schnell,
    /// d3d12va: korrekt, langsamer
    Sicher,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kodierer {
    Qsv,
    Nvenc,
    Amf,
    Software,
}

impl Kodierer {
    pub fn name(self) -> &'static str {
        match self {
            Kodierer::Qsv => "Intel Quick Sync",
            Kodierer::Nvenc => "NVIDIA NVENC",
            Kodierer::Amf => "AMD AMF",
            Kodierer::Software => "Software (CPU)",
        }
    }
    fn encoder(self, c: Codec) -> &'static str {
        match (self, c) {
            (Kodierer::Qsv, Codec::H264) => "h264_qsv",
            (Kodierer::Qsv, Codec::Hevc) => "hevc_qsv",
            (Kodierer::Qsv, Codec::Av1) => "av1_qsv",
            (Kodierer::Nvenc, Codec::H264) => "h264_nvenc",
            (Kodierer::Nvenc, Codec::Hevc) => "hevc_nvenc",
            (Kodierer::Nvenc, Codec::Av1) => "av1_nvenc",
            (Kodierer::Amf, Codec::H264) => "h264_amf",
            (Kodierer::Amf, Codec::Hevc) => "hevc_amf",
            (Kodierer::Amf, Codec::Av1) => "av1_amf",
            (Kodierer::Software, Codec::H264) => "libx264",
            (Kodierer::Software, Codec::Hevc) => "libx265",
            (Kodierer::Software, Codec::Av1) => "libsvtav1",
        }
    }
}

#[derive(Clone)]
pub struct ExportClip {
    pub info: MedienInfo,
    pub ein: f64,
    pub aus: f64,
    pub ton: TonEinst,
    pub bild: BildEinst,
    /// Tempo (1 = normal)
    pub tempo: f64,
    /// Uebergang vom vorigen Clip, mit der wirksamen Dauer (`Projekt::ueberlappung`)
    pub uebergang: Uebergang,
}

impl ExportClip {
    /// Dauer auf der Timeline (Fotos haben kein Tempo)
    pub fn dauer(&self) -> f64 {
        (self.aus - self.ein) / self.tempo_wirksam()
    }
    pub fn tempo_wirksam(&self) -> f64 {
        if self.info.art == Art::Bild { 1.0 } else { self.tempo }
    }
}

/// Clip auf einer Tonspur
#[derive(Clone)]
pub struct ExportTonClip {
    pub info: MedienInfo,
    pub ein: f64,
    pub aus: f64,
    /// Beginn auf der Timeline
    pub start: f64,
    pub ton: TonEinst,
    pub tempo: f64,
}

/// Text (Stufe 6), schon fertig gerendert (BGRA, gerades Alpha) in Ausgabepixeln
#[derive(Clone)]
pub struct ExportText {
    pub pixel: std::sync::Arc<Vec<u8>>,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub start: f64,
    pub dauer: f64,
    pub deckkraft: f32,
    pub einblenden: f64,
    pub ausblenden: f64,
}

/// Gemeinsame Bildgroesse aller Texte in der Rohvideo-Eingabe (gerade Zahlen)
fn text_leinwand(a: &Auftrag) -> Option<(u32, u32)> {
    let w = a.texte.iter().map(|t| t.w).max()?;
    let h = a.texte.iter().map(|t| t.h).max()?;
    Some(((w + 1) & !1, (h + 1) & !1))
}

/// Die Rohvideo-Daten fuer stdin: je Text ein Bild, der Text oben links
fn text_daten(a: &Auftrag) -> Vec<u8> {
    let Some((lw, lh)) = text_leinwand(a) else { return Vec::new() };
    let bild = lw as usize * lh as usize * 4;
    let mut d = vec![0u8; bild * a.texte.len()];
    for (i, t) in a.texte.iter().enumerate() {
        let zeile = t.w as usize * 4;
        for y in 0..t.h as usize {
            let ziel = i * bild + y * lw as usize * 4;
            if let Some(q) = t.pixel.get(y * zeile..(y + 1) * zeile) {
                d[ziel..ziel + zeile].copy_from_slice(q);
            }
        }
    }
    d
}

/// Clip auf einer Bild-in-Bild-Spur (Stufe 5)
#[derive(Clone)]
pub struct ExportUeberClip {
    pub info: MedienInfo,
    pub ein: f64,
    pub aus: f64,
    pub start: f64,
    /// 0 = erste Spur ueber der Hauptspur; hoehere Spuren liegen obenauf
    pub spur: usize,
    pub ton: TonEinst,
    pub bild: BildEinst,
    pub tempo: f64,
    pub lage: Lage,
}

impl ExportUeberClip {
    pub fn tempo_wirksam(&self) -> f64 {
        if self.info.art == Art::Bild { 1.0 } else { self.tempo }
    }
    /// Seitenverhaeltnis des Bildes nach Drehen und Zuschnitt (wie die Vorschau-Ebene)
    pub fn verhaeltnis(&self) -> f32 {
        let (w, h) = self.info.video.as_ref().map_or((16.0, 9.0), |v| (v.anzeige_breite as f32, v.anzeige_hoehe as f32));
        let (w, h) = if self.bild.drehung % 2 == 1 { (h, w) } else { (w, h) };
        let a = self.bild.ausschnitt();
        (w * a[2]) / (h * a[3]).max(1e-3)
    }
    /// Lage im Projektbild in ganzen Pixeln: x, y, Breite, Hoehe (gerade, mind. 2)
    pub fn pixel(&self, pw: u32, ph: u32) -> (i64, i64, u32, u32) {
        let [x, y, w, h] = self.lage.rechteck(self.verhaeltnis(), pw as f32, ph as f32);
        let ow = ((w / 2.0).round() as u32 * 2).max(2);
        let oh = ((h / 2.0).round() as u32 * 2).max(2);
        // Mitte bleibt, wo sie ist
        let ox = (x + w / 2.0 - ow as f32 / 2.0).round() as i64;
        let oy = (y + h / 2.0 - oh as f32 / 2.0).round() as i64;
        (ox, oy, ow, oh)
    }
}

#[derive(Clone)]
pub struct Auftrag {
    pub clips: Vec<ExportClip>,
    pub ton_clips: Vec<ExportTonClip>,
    pub ueber_clips: Vec<ExportUeberClip>,
    pub texte: Vec<ExportText>,
    pub breite: u32,
    pub hoehe: u32,
    pub fps: f64,
    pub codec: Codec,
    pub qualitaet: Qualitaet,
    pub hdr_behalten: bool,
    pub ziel: PathBuf,
}

impl Auftrag {
    /// Laenge der Hauptspur (Uebergaenge ueberlappen)
    pub fn haupt_dauer(&self) -> f64 {
        self.clips.iter().map(ExportClip::dauer).sum::<f64>() - (1..self.clips.len()).map(|i| self.ueberlappung(i)).sum::<f64>()
    }
    /// Wirksame Ueberlappung am Anfang von Clip `i` (0 = harter Schnitt)
    pub fn ueberlappung(&self, i: usize) -> f64 {
        match self.clips.get(i) {
            Some(c) if i > 0 && c.uebergang.art != UeArt::Keiner && c.uebergang.dauer >= 0.01 => c.uebergang.dauer,
            _ => 0.0,
        }
    }
    /// Laenge des Videos: bis zum Ende des spaetesten Clips auf irgendeiner Spur
    pub fn gesamt(&self) -> f64 {
        let ton = self.ton_clips.iter().map(|c| c.start + (c.aus - c.ein) / c.tempo);
        let ueber = self.ueber_clips.iter().map(|c| c.start + (c.aus - c.ein) / c.tempo_wirksam());
        let texte = self.texte.iter().map(|t| t.start + t.dauer);
        ton.chain(ueber).chain(texte).fold(self.haupt_dauer(), f64::max)
    }
}

// ---------------------------------------------------------------- Pruefen + Befehl bauen

pub fn pruefen(a: &Auftrag) -> Result<(), String> {
    if a.gesamt() < 0.01 {
        return Err("Die Timeline ist leer.".into());
    }
    if a.breite < 16 || a.hoehe < 16 || a.breite > 7680 || a.hoehe > 4320 || a.breite % 2 != 0 || a.hoehe % 2 != 0 {
        return Err(format!("Ungültige Auflösung {} × {}", a.breite, a.hoehe));
    }
    if !(1.0..=120.0).contains(&a.fps) {
        return Err(format!("Ungültige Bildrate {}", a.fps));
    }
    if a.hdr_behalten && a.codec == Codec::H264 {
        return Err("HDR behalten geht nur mit HEVC oder AV1.".into());
    }
    let alle_hdr = a.clips.iter().map(|c| &c.info).chain(a.ueber_clips.iter().map(|c| &c.info)).all(|i| i.video.as_ref().and_then(|v| v.hdr).is_some());
    if a.hdr_behalten && !alle_hdr {
        return Err("HDR behalten geht nur, wenn alle Clips HDR sind.".into());
    }
    for c in &a.ueber_clips {
        if !(c.ein.is_finite() && c.aus.is_finite() && c.start.is_finite()) || c.ein < 0.0 || c.start < 0.0 || c.aus - c.ein < 0.001 {
            return Err("Ungültige Clip-Zeiten (Bild-in-Bild)".into());
        }
        if !(TEMPO_MIN - 1e-9..=TEMPO_MAX + 1e-9).contains(&c.tempo) {
            return Err(format!("Ungültiges Tempo {}", c.tempo));
        }
        if c.info.art == Art::Audio || c.info.video.is_none() {
            return Err(format!("{} hat kein Bild", c.info.name));
        }
        if c.info.art != Art::Bild && c.aus > c.info.dauer + 0.5 {
            return Err(format!("Clip reicht über das Ende von {}", c.info.name));
        }
    }
    for c in &a.clips {
        if !(c.ein.is_finite() && c.aus.is_finite()) || c.ein < 0.0 || c.aus - c.ein < 0.001 {
            return Err("Ungültige Clip-Zeiten".into());
        }
        if !(TEMPO_MIN - 1e-9..=TEMPO_MAX + 1e-9).contains(&c.tempo) {
            return Err(format!("Ungültiges Tempo {}", c.tempo));
        }
        if c.info.art != Art::Bild && c.aus > c.info.dauer + 0.5 {
            return Err(format!("Clip reicht über das Ende von {}", c.info.name));
        }
    }
    Ok(())
}

fn zeit(s: f64) -> String {
    format!("{s:.6}")
}

/// Baut die ffmpeg-Argumente. Reine Funktion, damit sie testbar ist.
pub fn argumente(a: &Auftrag, dek: Dekodierung, kod: Kodierer) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    let mut s = |x: &str| args.push(x.into());
    for x in ["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-progress", "pipe:1", "-nostats"] {
        s(x);
    }

    let (w, h) = (a.breite, a.hoehe);
    let fps = a.fps;
    let pix = if a.hdr_behalten { "p010le" } else { "nv12" };
    let mut graph: Vec<String> = Vec::new();

    for (i, clip) in a.clips.iter().enumerate() {
        // dauer = auf der Timeline, quelle = gelesener Bereich der Datei
        let bild = clip.info.art == Art::Bild;
        let tempo = clip.tempo_wirksam();
        let quelle = clip.aus - clip.ein;
        let dauer = quelle / tempo;

        args.push("-protocol_whitelist".into());
        args.push("file".into());
        if bild {
            for x in ["-loop".to_string(), "1".into(), "-framerate".into(), format!("{fps}"), "-t".into(), zeit(dauer)] {
                args.push(x.into());
            }
        } else {
            // GPU-Dekodierung; nicht unterstuetzte Codecs dekodiert ffmpeg selbst auf der CPU.
            if clip.info.art == Art::Video {
                args.push("-hwaccel".into());
                args.push(if dek == Dekodierung::Schnell { "d3d11va" } else { "d3d12va" }.into());
            }
            for x in ["-ss".to_string(), zeit(clip.ein), "-t".into(), zeit(quelle)] {
                args.push(x.into());
            }
        }
        args.push("-i".into());
        args.push(clip.info.pfad.clone().into_os_string());

        // --- Bild: auf Projektgroesse einpassen, feste Bildrate (Android-VFR!)
        let mut v = format!("[{i}:v:0]setpts={},", pts_tempo(tempo));
        // Transparentes wird auf der Hauptspur schwarz (wie die Vorschau). Ohne
        // Vormultiplizieren kaeme die Farbe unter dem Alpha zum Vorschein (oft weiss).
        if bild && clip.info.video.as_ref().is_some_and(|vi| vi.hat_alpha()) {
            v.push_str("format=gbrap,premultiply=inplace=1,");
        }
        v.push_str(&farbe_vorne(&clip.info, a.hdr_behalten));
        v.push_str(&bild_filter(&clip.bild, a.hdr_behalten, false));
        v.push_str(&format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,\
             fps={fps},trim=duration={d},setpts=PTS-STARTPTS,format={pix}[v{i}]",
            d = zeit(dauer)
        ));
        graph.push(v);

        // --- Ton: eigener Ton (mit Lautstaerke/Blenden) oder Stille gleicher Laenge
        if clip.info.audio.is_some() && !bild && !clip.ton.stumm {
            graph.push(format!(
                "[{i}:a:0]aresample=48000:async=1:first_pts=0,\
                 {m}aformat=sample_fmts=fltp:channel_layouts=stereo,{tp}\
                 apad=whole_dur={d},atrim=duration={d},asetpts=PTS-STARTPTS{t}[a{i}]",
                m = mono_zu_stereo(&clip.info),
                tp = tempo_filter(tempo),
                d = zeit(dauer),
                t = ton_filter(&clip.ton, dauer)
            ));
        } else {
            graph.push(format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={d},\
                 aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}]",
                d = zeit(dauer)
            ));
        }
    }
    // Hauptspur zusammensetzen: Clips ohne Uebergang dazwischen per concat zu Laeufen,
    // die Laeufe per xfade (Bild) und acrossfade (Ton, linear) ineinander.
    // Reicht eine andere Spur weiter als die Hauptspur, laeuft dahinter Schwarz und Stille.
    let haupt = a.haupt_dauer();
    let gesamt = a.gesamt();
    let (ziel_v, ziel_a) = if gesamt > haupt + 1e-3 { ("[vh]", "[ah]") } else { ("[v]", "[a]") };
    let mut laeufe: Vec<Vec<usize>> = Vec::new();
    for i in 0..a.clips.len() {
        match laeufe.last_mut() {
            Some(l) if a.ueberlappung(i) == 0.0 => l.push(i),
            _ => laeufe.push(vec![i]),
        }
    }
    let n_laeufe = laeufe.len();
    let mut bisher: Option<(String, String)> = None;
    let mut laenge = 0.0;
    for (r, lauf) in laeufe.iter().enumerate() {
        let letzter = r + 1 == n_laeufe;
        // Lauf zusammenhaengen (ein Clip: direkt seine Ausgaenge)
        let (lv, la) = if lauf.len() == 1 && (r > 0 || !letzter) {
            (format!("[v{}]", lauf[0]), format!("[a{}]", lauf[0]))
        } else {
            let (lv, la) = if r == 0 && letzter { (ziel_v.to_string(), ziel_a.to_string()) } else { (format!("[lv{r}]"), format!("[la{r}]")) };
            let ein: String = lauf.iter().map(|i| format!("[v{i}][a{i}]")).collect();
            graph.push(format!("{ein}concat=n={}:v=1:a=1{lv}{la}", lauf.len()));
            (lv, la)
        };
        let lauf_dauer: f64 = lauf.iter().map(|&i| a.clips[i].dauer()).sum();
        bisher = Some(match bisher {
            None => {
                laenge = lauf_dauer;
                (lv, la)
            }
            Some((bv, ba)) => {
                let i = lauf[0];
                let d = a.ueberlappung(i);
                let (xv, xa) = if letzter { (ziel_v.to_string(), ziel_a.to_string()) } else { (format!("[xv{r}]"), format!("[xa{r}]")) };
                graph.push(format!(
                    "{bv}{lv}xfade=transition={}:duration={}:offset={}{xv}",
                    a.clips[i].uebergang.art.xfade(),
                    zeit(d),
                    zeit(laenge - d)
                ));
                graph.push(format!("{ba}{la}acrossfade=d={}:c1=tri:c2=tri{xa}", zeit(d)));
                laenge += lauf_dauer - d;
                (xv, xa)
            }
        });
    }
    if a.clips.is_empty() {
        // Hauptspur leer: Bild-in-Bild, Texte und Ton liegen auf Schwarz und Stille
        graph.push(format!("color=c=black:s={w}x{h}:r={fps}:d={d},setsar=1,format={pix}[v]", d = zeit(gesamt)));
        graph.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={d},aformat=sample_fmts=fltp:channel_layouts=stereo[a]", d = zeit(gesamt)));
    } else if gesamt > haupt + 1e-3 {
        graph.push(format!("[vh]tpad=stop_mode=add:stop_duration={}:color=black[v]", zeit(gesamt - haupt)));
        graph.push(format!("[ah]apad=whole_dur={}[a]", zeit(gesamt)));
    }

    // --- Tonspuren: eigene Eingaben (nur Ton), an ihre Stelle versetzt, dazugemischt
    let mut ton_marken = String::new();
    let n = a.clips.len();
    let mut j = 0;
    for tc in &a.ton_clips {
        let dauer = ((tc.aus - tc.ein) / tc.tempo).min(gesamt - tc.start);
        if tc.ton.stumm || tc.info.audio.is_none() || dauer < 0.01 {
            continue;
        }
        for x in ["-protocol_whitelist".to_string(), "file".into(), "-vn".into(), "-ss".into(), zeit(tc.ein), "-t".into(), zeit(dauer * tc.tempo), "-i".into()] {
            args.push(x.into());
        }
        args.push(tc.info.pfad.clone().into_os_string());
        let ms = (tc.start * 1000.0).round() as u64;
        graph.push(format!(
            "[{k}:a:0]aresample=48000:async=1:first_pts=0,\
             {m}aformat=sample_fmts=fltp:channel_layouts=stereo,{tp}\
             atrim=duration={d},asetpts=PTS-STARTPTS{t},adelay=delays={ms}:all=1[t{j}]",
            k = n + j,
            m = mono_zu_stereo(&tc.info),
            tp = tempo_filter(tc.tempo),
            d = zeit(dauer),
            t = ton_filter(&tc.ton, dauer)
        ));
        ton_marken.push_str(&format!("[t{j}]"));
        j += 1;
    }
    let mut eingang = n + j;

    // --- Bild-in-Bild (Stufe 5): eigene Eingaben, eingepasst, an ihre Lage gesetzt und
    // nacheinander ueber das Bild der Hauptspur gelegt (hoehere Spur = obenauf).
    // Ihr Ton kommt aus derselben Eingabe und wird wie eine Tonspur dazugemischt.
    let mut ueber: Vec<&ExportUeberClip> = a.ueber_clips.iter().collect();
    ueber.sort_by(|x, y| x.spur.cmp(&y.spur).then(x.start.total_cmp(&y.start)));
    let mut bild_ausgang = "[v]".to_string();
    let (yuva, ueber_format) = if a.hdr_behalten { ("yuva420p10le", "yuv420p10") } else { ("yuva420p", "yuv420") };
    for (o, uc) in ueber.into_iter().enumerate() {
        let tempo = uc.tempo_wirksam();
        let dauer = ((uc.aus - uc.ein) / tempo).min(gesamt - uc.start);
        if dauer < 0.01 {
            continue;
        }
        let k = eingang;
        eingang += 1;
        args.push("-protocol_whitelist".into());
        args.push("file".into());
        let bild = uc.info.art == Art::Bild;
        if bild {
            for x in ["-loop".to_string(), "1".into(), "-framerate".into(), format!("{fps}"), "-t".into(), zeit(dauer)] {
                args.push(x.into());
            }
        } else {
            args.push("-hwaccel".into());
            args.push(if dek == Dekodierung::Schnell { "d3d11va" } else { "d3d12va" }.into());
            for x in ["-ss".to_string(), zeit(uc.ein), "-t".into(), zeit(dauer * tempo)] {
                args.push(x.into());
            }
        }
        args.push("-i".into());
        args.push(uc.info.pfad.clone().into_os_string());

        let (ox, oy, ow, oh) = uc.pixel(w, h);
        // Fotos (RGB): wie die Vorschau nach BT.709, begrenzter Bereich
        let matrix = if bild { ":out_color_matrix=bt709:out_range=tv" } else { "" };
        let deck = if uc.lage.deckkraft < 0.999 { format!(",lut=a='val*{:.4}'", uc.lage.deckkraft.max(0.0)) } else { String::new() };
        graph.push(format!(
            "[{k}:v:0]setpts={pt},{fv}{bf}scale={ow}:{oh}:flags=bicubic{matrix},format={yuva},setsar=1,\
             fps={fps},trim=duration={d},setpts=PTS-STARTPTS+{st}/TB{deck}[u{o}]",
            pt = pts_tempo(tempo),
            fv = farbe_vorne(&uc.info, a.hdr_behalten),
            bf = bild_filter(&uc.bild, a.hdr_behalten, true),
            d = zeit(dauer),
            st = zeit(uc.start),
        ));
        graph.push(format!("{bild_ausgang}[u{o}]overlay=x={ox}:y={oy}:eof_action=pass:format={ueber_format}[vu{o}]"));
        bild_ausgang = format!("[vu{o}]");

        if uc.info.audio.is_some() && !bild && !uc.ton.stumm {
            let ms = (uc.start * 1000.0).round() as u64;
            graph.push(format!(
                "[{k}:a:0]aresample=48000:async=1:first_pts=0,\
                 {m}aformat=sample_fmts=fltp:channel_layouts=stereo,{tp}\
                 atrim=duration={d},asetpts=PTS-STARTPTS{t},adelay=delays={ms}:all=1[t{j}]",
                m = mono_zu_stereo(&uc.info),
                tp = tempo_filter(tempo),
                d = zeit(dauer),
                t = ton_filter(&uc.ton, dauer)
            ));
            ton_marken.push_str(&format!("[t{j}]"));
            j += 1;
        }
    }
    // --- Texte (Stufe 6): alle als Einzelbilder einer Rohvideo-Eingabe ueber stdin
    // (gleich gross, Text oben links); je Text ein Bild herausgreifen, wiederholen,
    // an seine Zeit und Stelle setzen und obenauf legen.
    if let Some((lw, lh)) = text_leinwand(a) {
        for x in ["-f".to_string(), "rawvideo".into(), "-pix_fmt".into(), "bgra".into(), "-s".into(), format!("{lw}x{lh}"), "-framerate".into(), format!("{fps}"), "-i".into(), "pipe:0".into()] {
            args.push(x.into());
        }
        let n_t = a.texte.len();
        let marken: String = (0..n_t).map(|i| format!("[ts{i}]")).collect();
        graph.push(format!("[{eingang}:v:0]split={n_t}{marken}"));
        for (i, t) in a.texte.iter().enumerate() {
            let dauer = t.dauer.min(gesamt - t.start);
            if dauer < 0.01 {
                graph.push(format!("[ts{i}]nullsink"));
                continue;
            }
            let mut f = format!(
                "[ts{i}]select='eq(n,{i})',loop=loop=-1:size=1,trim=duration={d},setpts=PTS-STARTPTS+{st}/TB",
                d = zeit(dauer),
                st = zeit(t.start)
            );
            if t.deckkraft < 0.999 {
                f.push_str(&format!(",colorchannelmixer=aa={:.4}", t.deckkraft.max(0.0)));
            }
            let (e, aus) = (t.einblenden.min(dauer), t.ausblenden.min(dauer));
            if e > 0.0 {
                f.push_str(&format!(",fade=t=in:st={}:d={}:alpha=1", zeit(t.start), zeit(e)));
            }
            if aus > 0.0 {
                f.push_str(&format!(",fade=t=out:st={}:d={}:alpha=1", zeit(t.start + dauer - aus), zeit(aus)));
            }
            if a.hdr_behalten {
                // Textfarben sind SDR (sRGB): Weiss auf 203 cd/m2 (HDR-Referenzweiss),
                // sonst laege es auf dem Hoechstwert (PQ: 10 000 cd/m2)
                f.push_str(&format!(
                    ",format=gbrapf32le,zscale=tin=iec61966-2-1:pin=bt709:min=gbr:rin=full:t={}:p=bt2020:m=bt2020nc:r=tv:npl=203,format=yuva420p10le",
                    hdr_trc(a)
                ));
            }
            graph.push(format!("{f}[tx{i}]"));
            graph.push(format!("{bild_ausgang}[tx{i}]overlay=x={}:y={}:eof_action=pass:format={ueber_format}[vt{i}]", t.x, t.y));
            bild_ausgang = format!("[vt{i}]");
        }
    }
    if bild_ausgang != "[v]" {
        graph.push(format!("{bild_ausgang}format={pix}[vo]"));
        bild_ausgang = "[vo]".into();
    }

    let ton_ausgang = if j > 0 {
        // normalize=0: jede Spur behaelt ihre Lautstaerke (kein Herunterteilen)
        graph.push(format!("[a]{ton_marken}amix=inputs={}:duration=first:normalize=0:dropout_transition=0[am]", j + 1));
        "[am]"
    } else {
        "[a]"
    };

    let mut s = |x: &str| args.push(x.into());
    s("-filter_complex");
    s(&graph.join(";"));
    for x in ["-map", &bild_ausgang, "-map", ton_ausgang] {
        s(x);
    }
    // Keine Metadaten der Quellen uebernehmen (Handy-Videos enthalten oft GPS-Ort).
    for x in ["-map_metadata", "-1", "-map_chapters", "-1"] {
        s(x);
    }

    // Qualitaet je Kodierer (gleiche Stufen wie bisher: 20 / 24 / 29)
    let q = match a.qualitaet {
        Qualitaet::Hoch => 20,
        Qualitaet::Mittel => 24,
        Qualitaet::Klein => 29,
    };
    let enc = kod.encoder(a.codec);
    s("-c:v");
    s(enc);
    let qs = q.to_string();
    match kod {
        Kodierer::Qsv => {
            for x in ["-preset", "slow", "-global_quality", &qs] {
                s(x);
            }
        }
        Kodierer::Nvenc => {
            for x in ["-preset", "p6", "-rc", "vbr", "-cq", &qs, "-b:v", "0"] {
                s(x);
            }
        }
        Kodierer::Amf => {
            for x in ["-quality", "quality", "-rc", "cqp", "-qp_i", &qs, "-qp_p", &qs, "-qp_b", &qs] {
                s(x);
            }
        }
        Kodierer::Software => {
            // CRF-Skalen: x264/x265 wie oben, SVT-AV1 etwas hoeher
            let crf = if a.codec == Codec::Av1 { (q + 8).to_string() } else { qs.clone() };
            let preset = if a.codec == Codec::Av1 { "8" } else { "medium" };
            for x in ["-preset", preset, "-crf", &crf] {
                s(x);
            }
        }
    }
    if a.codec == Codec::Hevc {
        for x in ["-tag:v", "hvc1"] {
            s(x);
        }
        if a.hdr_behalten && kod != Kodierer::Software {
            for x in ["-profile:v", "main10"] {
                s(x);
            }
        }
    }

    if a.hdr_behalten {
        for x in ["-color_primaries", "bt2020", "-color_trc", hdr_trc(a), "-colorspace", "bt2020nc"] {
            s(x);
        }
    } else {
        for x in ["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709"] {
            s(x);
        }
    }
    for x in ["-color_range", "tv", "-c:a", "aac", "-b:a", "192k", "-f", "mp4"] {
        s(x);
    }
    args.push(a.ziel.as_os_str().to_owned());
    args
}

/// Uebertragungskurve beim Behalten von HDR: wie der erste HDR-Clip (Hauptspur,
/// sonst Bild-in-Bild), HLG oder PQ
fn hdr_trc(a: &Auftrag) -> &'static str {
    a.clips
        .iter()
        .map(|c| &c.info)
        .chain(a.ueber_clips.iter().map(|c| &c.info))
        .find_map(|i| i.video.as_ref()?.hdr)
        .map_or("smpte2084", |h| if h == "HLG" { "arib-std-b67" } else { "smpte2084" })
}

/// Farbangaben vor allem anderen: Matrix raten (Datei ohne Angabe), HDR -> SDR
fn farbe_vorne(info: &MedienInfo, hdr_behalten: bool) -> String {
    let mut v = String::new();
    let clip_hdr = info.video.as_ref().and_then(|v| v.hdr);
    // Ohne Farbmatrix in der Datei nimmt ffmpeg immer BT.601 an. Wie die Vorschau
    // (und uebliche Player) raten: ab HD BT.709, darunter BT.601.
    if let (Some(vi), Art::Video, None) = (&info.video, info.art, clip_hdr) {
        if vi.matrix_unbekannt {
            let m = if vi.hoehe >= 720 || vi.breite >= 1280 { "bt709" } else { "smpte170m" };
            v.push_str(&format!("setparams=colorspace={m},"));
        }
    }
    if let (Some(art), false) = (clip_hdr, hdr_behalten) {
        // zscale braucht die Farbangaben am Bild selbst, sonst "no path between
        // colorspaces" (tin=/pin= reichen nicht). Handy-HDR ist immer BT.2020.
        let trc = if art == "HLG" { "arib-std-b67" } else { "smpte2084" };
        v.push_str(&format!(
            "setparams=color_primaries=bt2020:color_trc={trc}:colorspace=bt2020nc:range=tv,\
             zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
             tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,"
        ));
    }
    v
}

/// Eigene Drehung, Zuschnitt und Farbe eines Clips (leer, wenn nichts zu tun ist).
/// Laeuft nach der automatischen Drehung (Datei) und dem HDR-Abbilden, vor dem
/// Einpassen - Ränder bleiben schwarz. Farbe: dieselbe Formel wie der Shader.
fn bild_filter(b: &BildEinst, hdr_behalten: bool, alpha: bool) -> String {
    let mut f = String::new();
    match b.drehung % 4 {
        1 => f.push_str("transpose=clock,"),
        2 => f.push_str("hflip,vflip,"),
        3 => f.push_str("transpose=cclock,"),
        _ => {}
    }
    if b.zuschnitt_aktiv() {
        let [x, y, bw, bh] = b.ausschnitt();
        f.push_str(&format!(
            "crop=w=trunc(iw*{bw:.5}/2)*2:h=trunc(ih*{bh:.5}/2)*2:x=trunc(iw*{x:.5}/2)*2:y=trunc(ih*{y:.5}/2)*2,"
        ));
    }
    if b.farbe_aktiv() {
        // lutyuv kann 10 Bit (eq nur 8 Bit) - "HDR behalten" bleibt verlustfrei
        // Bild-in-Bild: Alpha (transparente PNGs) bleibt erhalten
        let fmt = match (hdr_behalten, alpha) {
            (true, false) => "yuv420p10le",
            (true, true) => "yuva420p10le",
            (false, false) => "yuv420p",
            (false, true) => "yuva420p",
        };
        // Feste Mitte/Umfang je Bittiefe: lutyuv setzt `maxval` bei TV-Bereich auf 235,
        // geklemmt wird nur auf 0..255 bzw. 0..1023 (der Shader ebenso).
        let (m, voll) = if hdr_behalten { (512, 1024) } else { (128, 256) };
        f.push_str(&format!(
            "format={fmt},lutyuv=y='(val-{m})*{k:.4}+{m}+{o:.3}':u='(val-{m})*{s:.4}+{m}':v='(val-{m})*{s:.4}+{m}',",
            k = b.kontrast,
            s = b.saettigung,
            o = b.helligkeit * HELL_MAX * voll as f32
        ));
    }
    f
}

/// Zeitstempel fuer das Bild bei Tempo != 1 (schneller = kuerzere Abstaende)
fn pts_tempo(tempo: f64) -> String {
    if (tempo - 1.0).abs() < 1e-6 { "PTS-STARTPTS".into() } else { format!("(PTS-STARTPTS)/{tempo:.6}") }
}

/// atempo-Kette mit Komma dahinter (leer bei Tempo 1) - dieselbe wie in der Vorschau
fn tempo_filter(tempo: f64) -> String {
    if (tempo - 1.0).abs() < 1e-6 { String::new() } else { format!("{},", atempo_kette(tempo)) }
}

/// Mono auf beide Kanaele in voller Lautstaerke (der Standard-Hochmischer nimmt -3 dB)
fn mono_zu_stereo(m: &MedienInfo) -> &'static str {
    if m.audio.as_ref().is_some_and(|a| a.kanaele == 1) { "pan=stereo|c0=c0|c1=c0," } else { "" }
}

/// Lautstaerke und Blenden als Filter (leer, wenn nichts zu tun ist)
fn ton_filter(t: &TonEinst, dauer: f64) -> String {
    let mut f = String::new();
    if (t.lautstaerke - 1.0).abs() > 0.001 {
        f.push_str(&format!(",volume={:.3}", t.lautstaerke));
    }
    let ein = t.einblenden.min(dauer);
    if ein > 0.0 {
        f.push_str(&format!(",afade=t=in:st=0:d={}", zeit(ein)));
    }
    let aus = t.ausblenden.min(dauer);
    if aus > 0.0 {
        f.push_str(&format!(",afade=t=out:st={}:d={}", zeit((dauer - aus).max(0.0)), zeit(aus)));
    }
    f
}

/// Meldet ffmpeg, dass d3d11va ein Bild nicht dekodieren konnte?
fn hw_fehler(zeile: &str) -> bool {
    zeile.contains("hardware accelerator failed") || zeile.contains("Failed to add bitstream")
}

// ---------------------------------------------------------------- Lauf

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Kodierer wird geprueft
    Vorbereiten,
    Laeuft,
    Fertig,
    Abgebrochen,
    Fehler(String),
}

#[derive(Clone)]
pub struct Stand {
    pub phase: Phase,
    pub anteil: f64,
    pub sekunden: f64,
    pub tempo: Option<f64>,
    pub kodierer: Option<Kodierer>,
    /// Neustart mit d3d12va (sehr grosse Bilder)
    pub sicher: bool,
    pub gestartet: Instant,
}

pub struct Export {
    stand: Arc<Mutex<Stand>>,
    abbruch: Arc<AtomicBool>,
    kind: Arc<Mutex<Option<Child>>>,
    pub ziel: PathBuf,
    pub gesamt: f64,
}

impl Export {
    pub fn starten(a: Auftrag, ffmpeg: PathBuf, weck: Weck) -> Export {
        let gesamt = a.gesamt();
        let stand = Arc::new(Mutex::new(Stand {
            phase: Phase::Vorbereiten,
            anteil: 0.0,
            sekunden: 0.0,
            tempo: None,
            kodierer: None,
            sicher: false,
            gestartet: Instant::now(),
        }));
        let abbruch = Arc::new(AtomicBool::new(false));
        let kind = Arc::new(Mutex::new(None));
        let ziel = a.ziel.clone();
        let (s2, ab2, k2) = (stand.clone(), abbruch.clone(), kind.clone());
        std::thread::Builder::new()
            .name("export".into())
            .spawn(move || {
                let ergebnis = laufen(&a, &ffmpeg, gesamt, &s2, &ab2, &k2, &weck);
                if !matches!(ergebnis, Phase::Fertig) {
                    // Nie einen Schnipsel liegen lassen
                    let _ = std::fs::remove_file(&a.ziel);
                }
                sperren(&s2).phase = ergebnis;
                weck();
            })
            .ok();
        Export { stand, abbruch, kind, ziel, gesamt }
    }

    pub fn stand(&self) -> Stand {
        sperren(&self.stand).clone()
    }

    pub fn laeuft(&self) -> bool {
        matches!(self.stand().phase, Phase::Vorbereiten | Phase::Laeuft)
    }

    pub fn abbrechen(&self) {
        self.abbruch.store(true, SeqCst);
        if let Some(k) = sperren(&self.kind).as_mut() {
            let _ = k.kill();
        }
    }
}

impl Drop for Export {
    /// Programmende waehrend des Exports: ffmpeg beenden, unfertige Datei loeschen
    fn drop(&mut self) {
        if self.laeuft() {
            self.abbrechen();
            if let Some(k) = sperren(&self.kind).as_mut() {
                let _ = k.wait();
            }
            let _ = std::fs::remove_file(&self.ziel);
        }
    }
}

fn laufen(
    a: &Auftrag,
    ffmpeg: &Path,
    gesamt: f64,
    stand: &Mutex<Stand>,
    abbruch: &AtomicBool,
    kind_platz: &Arc<Mutex<Option<Child>>>,
    weck: &Weck,
) -> Phase {
    let Some(kod) = kodierer_finden(ffmpeg, a.codec, a.hdr_behalten) else {
        return Phase::Fehler("Kein Kodierer für diesen Codec gefunden.".into());
    };
    sperren(stand).kodierer = Some(kod);
    // Texte gehen als Rohbilder ueber stdin (nur RAM, keine Datei)
    let text_daten = Arc::new(text_daten(a));
    for dek in [Dekodierung::Schnell, Dekodierung::Sicher] {
        if abbruch.load(SeqCst) {
            return Phase::Abgebrochen;
        }
        {
            let mut s = sperren(stand);
            s.phase = Phase::Laeuft;
            s.sicher = dek == Dekodierung::Sicher;
            s.anteil = 0.0;
            s.sekunden = 0.0;
            s.tempo = None;
            s.gestartet = Instant::now();
        }
        weck();
        let args = argumente(a, dek, kod);
        if args.iter().map(|x| x.len() + 3).sum::<usize>() > 30_000 {
            return Phase::Fehler("Zu viele Clips für einen Export-Aufruf (Grenze der Windows-Befehlszeile).".into());
        }
        let mut cmd = Command::new(ffmpeg);
        cmd.args(&args).stdin(if text_daten.is_empty() { Stdio::null() } else { Stdio::piped() }).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(OHNE_FENSTER);
        let mut k = match cmd.spawn() {
            Ok(k) => k,
            Err(e) => return Phase::Fehler(format!("ffmpeg nicht startbar: {e}")),
        };
        let stdout = k.stdout.take().unwrap();
        let stderr = k.stderr.take().unwrap();
        if let Some(mut ein) = k.stdin.take() {
            let d = text_daten.clone();
            std::thread::spawn(move || {
                use std::io::Write;
                // scheitert, wenn ffmpeg vorher endet: dann meldet ffmpeg selbst den Fehler
                let _ = ein.write_all(&d);
            });
        }
        *sperren(kind_platz) = Some(k);
        if abbruch.load(SeqCst) {
            if let Some(k) = sperren(kind_platz).as_mut() {
                let _ = k.kill();
            }
        }

        // stderr: letzte Zeilen fuer die Fehlermeldung; d3d11va-Fehler -> sicher neu
        let fehlerzeilen = Arc::new(Mutex::new(Vec::<String>::new()));
        let hw_kaputt = Arc::new(AtomicBool::new(false));
        let leser = {
            let (fz, hk) = (fehlerzeilen.clone(), hw_kaputt.clone());
            let kp = kind_platz.clone();
            let schnell = dek == Dekodierung::Schnell;
            std::thread::spawn(move || {
                for z in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if cfg!(debug_assertions) {
                        eprintln!("FFMPEG {z}");
                    }
                    if schnell && hw_fehler(&z) && !hk.swap(true, SeqCst) {
                        // Sicherer Neustart: diesen Lauf sofort beenden
                        if let Some(k) = sperren(&kp).as_mut() {
                            let _ = k.kill();
                        }
                    }
                    let mut g = sperren(&fz);
                    g.push(z);
                    if g.len() > 12 {
                        g.remove(0);
                    }
                }
            })
        };
        for zeile in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(v) = zeile.strip_prefix("speed=") {
                sperren(stand).tempo = v.trim().trim_end_matches('x').parse::<f64>().ok();
            } else if let Some(v) = zeile.strip_prefix("out_time_us=") {
                if let Ok(us) = v.trim().parse::<f64>() {
                    let sek = (us / 1e6).max(0.0);
                    let mut s = sperren(stand);
                    s.sekunden = sek;
                    s.anteil = (sek / gesamt.max(1e-3)).clamp(0.0, 1.0);
                    drop(s);
                    weck();
                }
            }
        }
        let status = sperren(kind_platz).as_mut().map(|k| k.wait());
        let _ = leser.join();
        *sperren(kind_platz) = None;
        let ok = matches!(status, Some(Ok(s)) if s.success());
        if abbruch.load(SeqCst) {
            return Phase::Abgebrochen;
        }
        if hw_kaputt.load(SeqCst) && dek == Dekodierung::Schnell {
            continue; // nochmal, sicher
        }
        if ok {
            return Phase::Fertig;
        }
        let z = sperren(&fehlerzeilen).join("\n");
        return Phase::Fehler(if z.is_empty() { "ffmpeg ist ohne Meldung gescheitert".into() } else { z });
    }
    Phase::Fehler("Export gescheitert".into())
}

/// Ersten Kodierer finden, der auf diesem PC funktioniert (kurzer Probelauf).
fn kodierer_finden(ffmpeg: &Path, codec: Codec, zehn_bit: bool) -> Option<Kodierer> {
    [Kodierer::Qsv, Kodierer::Nvenc, Kodierer::Amf, Kodierer::Software].into_iter().find(|k| {
        let pix = if zehn_bit { "p010le" } else { "nv12" };
        Command::new(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=c=black:s=256x256:r=30:d=0.2,format={pix}"))
            .args(["-frames:v", "3", "-c:v", k.encoder(codec), "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(OHNE_FENSTER)
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// Dateiname ohne verbotene Zeichen, immer .mp4
pub fn bereinigter_name(n: &str) -> String {
    let n: String = n.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let n = n.trim();
    let n = n.strip_suffix(".mp4").unwrap_or(n).trim();
    if n.is_empty() { "Video.mp4".into() } else { format!("{n}.mp4") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medien::{AudioInfo, VideoInfo};

    fn info(art: Art, audio: bool, hdr: Option<&'static str>) -> MedienInfo {
        MedienInfo {
            id: 1,
            name: "x.mp4".into(),
            pfad: PathBuf::from("a.mp4"),
            groesse: 0,
            dauer: 60.0,
            art,
            container: String::new(),
            video: Some(VideoInfo {
                codec: "hevc".into(),
                profil: String::new(),
                breite: 1920,
                hoehe: 1080,
                anzeige_breite: 1920,
                anzeige_hoehe: 1080,
                drehung: 0,
                fps: 30.0,
                fps_nominal: 30.0,
                vfr: false,
                pix_fmt: "yuv420p".into(),
                bit_tiefe: 8,
                hdr,
                bt2020: hdr.is_some(),
                matrix_unbekannt: false,
                bitrate: None,
            }),
            audio: audio.then(|| AudioInfo { codec: "aac".into(), kanaele: 2, abtastrate: 48000 }),
        }
    }

    fn auftrag(clips: Vec<MedienInfo>) -> Auftrag {
        Auftrag {
            clips: clips.into_iter().enumerate().map(|(i, info)| ExportClip { info, ein: i as f64, aus: i as f64 + 2.5, ton: TonEinst::default(), bild: BildEinst::default(), tempo: 1.0, uebergang: Uebergang::default() }).collect(),
            ton_clips: Vec::new(),
            ueber_clips: Vec::new(),
            texte: Vec::new(),
            breite: 1920,
            hoehe: 1080,
            fps: 30.0,
            codec: Codec::H264,
            qualitaet: Qualitaet::Mittel,
            hdr_behalten: false,
            ziel: PathBuf::from("z.mp4"),
        }
    }

    fn texte(a: &Auftrag, d: Dekodierung, k: Kodierer) -> Vec<String> {
        argumente(a, d, k).iter().map(|s| s.to_string_lossy().into()).collect()
    }

    #[test]
    fn graph_hat_alle_clips_und_stille_fuer_bild() {
        let a = auftrag(vec![info(Art::Video, true, None), info(Art::Bild, false, None)]);
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[v][a]"));
        assert!(g.contains("anullsrc"));
        assert!(g.contains("fps=30"));
        assert!(args.contains(&"-loop".to_string()));
        assert!(args.contains(&"h264_qsv".to_string()));
        assert!(args.contains(&"d3d11va".to_string()));
        assert!(args.contains(&"-map_metadata".to_string()));
        assert_eq!(args.last().unwrap(), "z.mp4");
        assert_eq!(args.iter().filter(|x| *x == "-protocol_whitelist").count(), 2);
    }

    #[test]
    fn sicher_und_andere_kodierer() {
        let mut a = auftrag(vec![info(Art::Video, true, None)]);
        assert!(texte(&a, Dekodierung::Sicher, Kodierer::Qsv).contains(&"d3d12va".to_string()));
        a.codec = Codec::Hevc;
        let n = texte(&a, Dekodierung::Schnell, Kodierer::Nvenc);
        assert!(n.contains(&"hevc_nvenc".to_string()) && n.contains(&"-cq".to_string()) && n.contains(&"hvc1".to_string()));
        let s = texte(&a, Dekodierung::Schnell, Kodierer::Software);
        assert!(s.contains(&"libx265".to_string()) && s.contains(&"-crf".to_string()));
        assert!(texte(&a, Dekodierung::Schnell, Kodierer::Amf).contains(&"hevc_amf".to_string()));
    }

    #[test]
    fn hdr_wird_nach_sdr_umgerechnet() {
        let a = auftrag(vec![info(Art::Video, true, Some("HLG"))]);
        assert!(texte(&a, Dekodierung::Schnell, Kodierer::Qsv).iter().any(|x| x.contains("tonemap=tonemap=hable")));
    }

    #[test]
    fn pruefung() {
        assert!(pruefen(&auftrag(vec![])).is_err());
        assert!(pruefen(&auftrag(vec![info(Art::Video, true, None)])).is_ok());
        let mut a = auftrag(vec![info(Art::Video, true, None)]);
        a.hdr_behalten = true;
        assert!(pruefen(&a).is_err()); // h264 + HDR
        a.codec = Codec::Hevc;
        assert!(pruefen(&a).is_err()); // Clip ohne HDR
        let mut a = auftrag(vec![info(Art::Video, true, None)]);
        a.breite = 1921;
        assert!(pruefen(&a).is_err());
    }

    #[test]
    fn ton_mischen_mit_blenden() {
        let mut a = auftrag(vec![info(Art::Video, true, None), info(Art::Video, true, None)]);
        a.clips[0].ton = TonEinst { lautstaerke: 0.5, einblenden: 1.0, ausblenden: 0.5, stumm: false };
        a.clips[1].ton.stumm = true;
        a.ton_clips.push(ExportTonClip {
            info: info(Art::Audio, true, None),
            ein: 3.0,
            aus: 60.0,
            start: 1.5,
            ton: TonEinst { lautstaerke: 0.8, ..TonEinst::default() },
            tempo: 1.0,
        });
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("volume=0.500,afade=t=in:st=0:d=1.000000,afade=t=out:st=2.000000:d=0.500000[a0]"), "{g}");
        assert!(g.contains("anullsrc=r=48000:cl=stereo,atrim=duration=2.500000,aformat=sample_fmts=fltp:channel_layouts=stereo[a1]"), "stumm = Stille");
        // Tonspur ganz (57 s ab 1,5 s): sie bestimmt die Laenge, die Hauptspur (5 s) laeuft schwarz/still weiter
        assert!(g.contains("[vh]tpad=stop_mode=add:stop_duration=53.500000:color=black[v]") && g.contains("[ah]apad=whole_dur=58.500000[a]"), "{g}");
        assert!(g.contains("[2:a:0]") && g.contains("atrim=duration=57.000000") && g.contains("adelay=delays=1500:all=1[t0]"), "{g}");
        assert!(g.contains("[a][t0]amix=inputs=2:duration=first:normalize=0"));
        assert!(args.contains(&"[am]".to_string()) && args.contains(&"-vn".to_string()));
    }

    #[test]
    fn uebergaenge() {
        let mut a = auftrag((0..4).map(|_| info(Art::Video, true, None)).collect());
        a.clips[1].uebergang = Uebergang { art: UeArt::Ueberblenden, dauer: 0.5 };
        a.clips[3].uebergang = Uebergang { art: UeArt::Zoom, dauer: 1.0 };
        assert_eq!(a.haupt_dauer(), 10.0 - 1.5);
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        // Clip 1 und 2 ohne Uebergang dazwischen: ein Lauf (concat), die Laeufe per xfade/acrossfade
        assert!(g.contains("[v1][a1][v2][a2]concat=n=2:v=1:a=1[lv1][la1]"), "{g}");
        assert!(g.contains("[v0][lv1]xfade=transition=fade:duration=0.500000:offset=2.000000[xv1]"), "{g}");
        assert!(g.contains("[a0][la1]acrossfade=d=0.500000:c1=tri:c2=tri[xa1]"), "{g}");
        assert!(g.contains("[xv1][v3]xfade=transition=zoomin:duration=1.000000:offset=6.000000[v]"), "{g}");
        assert!(g.contains("[xa1][a3]acrossfade=d=1.000000:c1=tri:c2=tri[a]"), "{g}");
        assert!(!g.contains("concat=n=4"), "{g}");
        // Ohne Uebergaenge wie bisher ein concat
        let b = auftrag((0..3).map(|_| info(Art::Video, true, None)).collect());
        let args = texte(&b, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[v][a]"), "{g}");
    }

    #[test]
    fn bild_drehen_zuschneiden_farbe() {
        let mut a = auftrag(vec![info(Art::Video, true, None), info(Art::Video, true, None)]);
        a.clips[0].bild = BildEinst { helligkeit: 0.4, kontrast: 1.2, saettigung: 0.0, drehung: 1, zuschnitt: [0.1, 0.0, 0.1, 0.2] };
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        let v0 = g.split(';').find(|t| t.starts_with("[0:v:0]")).unwrap();
        let (dreh, crop, lut, scale) =
            (v0.find("transpose=clock").unwrap(), v0.find("crop=").unwrap(), v0.find("lutyuv=").unwrap(), v0.find("scale=").unwrap());
        assert!(dreh < crop && crop < lut && lut < scale, "Reihenfolge: {v0}");
        assert!(v0.contains("crop=w=trunc(iw*0.80000/2)*2:h=trunc(ih*0.80000/2)*2:x=trunc(iw*0.10000/2)*2:y=trunc(ih*0.00000/2)*2"), "{v0}");
        assert!(v0.contains("format=yuv420p,lutyuv=y='(val-128)*1.2000+128+25.600'"), "{v0}");
        assert!(v0.contains("u='(val-128)*0.0000+128'"));
        // unveraenderter Clip: keine Filter
        let v1 = g.split(';').find(|t| t.starts_with("[1:v:0]")).unwrap();
        assert!(!v1.contains("lutyuv") && !v1.contains("crop") && !v1.contains("transpose"));
    }

    #[test]
    fn mono_volle_lautstaerke() {
        let mut a = auftrag(vec![info(Art::Video, true, None), info(Art::Video, true, None)]);
        a.clips[0].info.audio.as_mut().unwrap().kanaele = 1;
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("[0:a:0]aresample=48000:async=1:first_pts=0,pan=stereo|c0=c0|c1=c0,aformat"), "{g}");
        assert!(g.contains("[1:a:0]aresample=48000:async=1:first_pts=0,aformat"), "Stereo unveraendert");
    }

    #[test]
    fn tempo_bild_und_ton() {
        let mut a = auftrag(vec![info(Art::Video, true, None), info(Art::Bild, false, None)]);
        a.clips[0].tempo = 2.0; // 2,5 s Quelle -> 1,25 s
        a.clips[1].tempo = 2.0; // Foto: Tempo wirkungslos
        a.ton_clips.push(ExportTonClip { info: info(Art::Audio, true, None), ein: 0.0, aus: 60.0, start: 1.0, ton: TonEinst::default(), tempo: 0.3 });
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        // Quelle wird ganz gelesen, Timeline-Dauer halbiert
        assert!(args.windows(4).any(|w| w == ["-ss", "0.000000", "-t", "2.500000"]), "{args:?}");
        assert!(g.contains("[0:v:0]setpts=(PTS-STARTPTS)/2.000000,"), "{g}");
        assert!(g.contains("trim=duration=1.250000"), "{g}");
        assert!(g.contains("channel_layouts=stereo,atempo=2.000000,apad=whole_dur=1.250000"), "{g}");
        assert!(g.contains("[1:v:0]setpts=PTS-STARTPTS,"), "Foto ohne Tempo");
        // Tonspur 0,3x: Kette 0,5 * 0,6; 60 s Quelle -> 200 s ab 1 s, laenger als die Hauptspur (3,75 s)
        assert!(g.contains("atempo=0.5,atempo=0.600000,atrim=duration=200.000000"), "{g}");
        assert!(args.windows(2).any(|w| w == ["-t", "60.000000"]), "{args:?}");
        assert!(g.contains("tpad=stop_mode=add:stop_duration=197.250000"), "{g}");
        let mut b = a.clone();
        b.clips[0].tempo = 5.0;
        assert!(pruefen(&b).is_err());
    }

    #[test]
    fn d3d11va_fehler_erkennen() {
        assert!(hw_fehler("[hevc @ 0x1] hardware accelerator failed to decode picture"));
        assert!(hw_fehler("[hevc @ 0x1] Failed to build bitstreamFailed to add bitstream or slice control buffer"));
        assert!(!hw_fehler("[aac @ 0x1] Too many bits"));
    }

    #[test]
    fn dateinamen() {
        assert_eq!(bereinigter_name("Urlaub"), "Urlaub.mp4");
        assert_eq!(bereinigter_name("a/b:c.mp4"), "a_b_c.mp4");
        assert_eq!(bereinigter_name("  "), "Video.mp4");
    }

    #[test]
    fn texte_als_rohbilder() {
        let mut a = auftrag(vec![info(Art::Video, true, None), info(Art::Video, true, None)]); // 5 s
        let text = |w: u32, h: u32, start: f64, dauer: f64| ExportText {
            pixel: std::sync::Arc::new(vec![7u8; (w * h * 4) as usize]),
            x: -3,
            y: 900,
            w,
            h,
            start,
            dauer,
            deckkraft: 0.5,
            einblenden: 0.5,
            ausblenden: 0.0,
        };
        a.texte.push(text(101, 40, 1.0, 2.0));
        a.texte.push(text(50, 61, 4.0, 3.0)); // reicht 2 s ueber die Hauptspur
        assert_eq!(a.gesamt(), 7.0);
        assert_eq!(text_leinwand(&a), Some((102, 62)));
        let d = text_daten(&a);
        assert_eq!(d.len(), 102 * 62 * 4 * 2);
        // Text 1 oben links, Rest durchsichtig
        assert_eq!((d[0], d[100 * 4 + 3], d[101 * 4], d[102 * 4 * 40]), (7, 7, 0, 0));
        assert_eq!((d[102 * 62 * 4 + 49 * 4], d[102 * 62 * 4 + 50 * 4]), (7, 0));
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(args.windows(10).any(|w| w == ["-f", "rawvideo", "-pix_fmt", "bgra", "-s", "102x62", "-framerate", "30", "-i", "pipe:0"]), "{args:?}");
        assert!(g.contains("[2:v:0]split=2[ts0][ts1]"), "{g}");
        assert!(g.contains("[ts0]select='eq(n,0)',loop=loop=-1:size=1,trim=duration=2.000000,setpts=PTS-STARTPTS+1.000000/TB,colorchannelmixer=aa=0.5000,fade=t=in:st=1.000000:d=0.500000:alpha=1[tx0]"), "{g}");
        assert!(g.contains("[v][tx0]overlay=x=-3:y=900:eof_action=pass:format=yuv420[vt0]"), "{g}");
        assert!(g.contains("[vt0][tx1]overlay") && g.contains("[vt1]format=nv12[vo]"), "{g}");
        assert!(g.contains("[vh]tpad=stop_mode=add:stop_duration=2.000000"), "{g}");
        assert!(!g.contains("zscale=tin=iec61966-2-1"), "SDR: Texte unveraendert");
        // HDR behalten (HLG): Textfarben werden auf 203 cd/m2 Referenzweiss umgerechnet
        let mut h = a.clone();
        for c in &mut h.clips {
            c.info.video.as_mut().unwrap().hdr = Some("HLG");
        }
        h.codec = Codec::Hevc;
        h.hdr_behalten = true;
        let args = texte(&h, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("alpha=1,format=gbrapf32le,zscale=tin=iec61966-2-1:pin=bt709:min=gbr:rin=full:t=arib-std-b67:p=bt2020:m=bt2020nc:r=tv:npl=203,format=yuva420p10le[tx0]"), "{g}");
        assert!(args.windows(2).any(|w| w == ["-color_trc", "arib-std-b67"]), "{args:?}");
    }

    #[test]
    fn bild_in_bild() {
        let mut a = auftrag(vec![info(Art::Video, true, None), info(Art::Video, true, None)]); // 5 s
        let ueber = |info: MedienInfo, start: f64, spur: usize, lage: Lage| ExportUeberClip {
            info,
            ein: 1.0,
            aus: 4.0,
            start,
            spur,
            ton: TonEinst::default(),
            bild: BildEinst::default(),
            tempo: 1.0,
            lage,
        };
        // obere Spur zuerst eingetragen: im Graph trotzdem zuletzt (obenauf)
        a.ueber_clips.push(ueber(info(Art::Bild, false, None), 0.5, 1, Lage { x: 0.9, y: 0.1, groesse: 0.2, deckkraft: 0.5 }));
        a.ueber_clips.push(ueber(info(Art::Video, true, None), 3.0, 0, Lage::default()));
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        // Eingaben: 2 Clips, dann Video (Spur 0), dann Foto (Spur 1)
        assert_eq!(args.iter().filter(|x| *x == "-i").count(), 4);
        // Video-BiB: 3 s Quelle ab 1 s, ganz - reicht 1 s ueber die Hauptspur (5 s) hinaus
        assert!(args.windows(4).any(|w| w == ["-ss", "1.000000", "-t", "3.000000"]), "{args:?}");
        assert!(g.contains("[vh]tpad=stop_mode=add:stop_duration=1.000000:color=black[v]") && g.contains("[ah]apad=whole_dur=6.000000[a]"), "{g}");
        // halbe Groesse von 1920x1080 in der Mitte
        assert!(g.contains("[2:v:0]setpts=PTS-STARTPTS,scale=960:540:flags=bicubic,format=yuva420p,"), "{g}");
        assert!(g.contains("trim=duration=3.000000,setpts=PTS-STARTPTS+3.000000/TB[u0]"), "{g}");
        assert!(g.contains("[v][u0]overlay=x=480:y=270:eof_action=pass:format=yuv420[vu0]"), "{g}");
        // Foto: 20 % (384x216), Mitte bei 1728/108, halb durchsichtig, BT.709
        assert!(g.contains("scale=384:216:flags=bicubic:out_color_matrix=bt709:out_range=tv,format=yuva420p"), "{g}");
        assert!(g.contains(",lut=a='val*0.5000'[u1]"), "{g}");
        assert!(g.contains("[vu0][u1]overlay=x=1536:y=0:eof_action=pass"), "{g}");
        assert!(g.contains("[vu1]format=nv12[vo]") && args.contains(&"[vo]".to_string()));
        // Ton des BiB-Videos ab 3 s dazugemischt (aus derselben Eingabe)
        assert!(g.contains("[2:a:0]aresample") && g.contains("adelay=delays=3000:all=1[t0]"), "{g}");
        assert!(g.contains("[a][t0]amix=inputs=2"), "{g}");
        // ohne Bild-in-Bild bleibt alles wie bisher
        let b = auftrag(vec![info(Art::Video, true, None)]);
        let args = texte(&b, Dekodierung::Schnell, Kodierer::Qsv);
        assert!(args.windows(2).any(|w| w == ["-map", "[v]"]));
        // HDR behalten nur, wenn auch die BiB-Clips HDR sind
        let mut c = auftrag(vec![info(Art::Video, true, Some("HLG"))]);
        c.codec = Codec::Hevc;
        c.hdr_behalten = true;
        assert!(pruefen(&c).is_ok());
        c.ueber_clips.push(ueber(info(Art::Video, false, None), 0.0, 0, Lage::default()));
        assert!(pruefen(&c).is_err());
    }

    #[test]
    fn nur_bild_in_bild_auf_schwarz() {
        let mut a = auftrag(Vec::new());
        assert!(pruefen(&a).is_err(), "ganz leer");
        a.ueber_clips.push(ExportUeberClip {
            info: info(Art::Video, true, None),
            ein: 0.0,
            aus: 3.0,
            start: 1.0,
            spur: 0,
            ton: TonEinst::default(),
            bild: BildEinst::default(),
            tempo: 1.0,
            lage: Lage::default(),
        });
        assert!(pruefen(&a).is_ok());
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("color=c=black:s=1920x1080:r=30:d=4.000000,setsar=1,format=nv12[v]"), "{g}");
        assert!(g.contains("anullsrc=r=48000:cl=stereo,atrim=duration=4.000000,aformat=sample_fmts=fltp:channel_layouts=stereo[a]"), "{g}");
        assert!(g.contains("[0:v:0]") && !g.contains("[vh]"), "BiB ist Eingabe 0: {g}");
    }

    #[test]
    fn transparentes_foto_auf_hauptspur_wird_schwarz() {
        let mut logo = info(Art::Bild, false, None);
        logo.video.as_mut().unwrap().pix_fmt = "rgba".into();
        let a = auftrag(vec![logo, info(Art::Bild, false, None)]);
        let args = texte(&a, Dekodierung::Schnell, Kodierer::Qsv);
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("[0:v:0]setpts=PTS-STARTPTS,format=gbrap,premultiply=inplace=1,"), "{g}");
        assert!(!g.contains("[1:v:0]setpts=PTS-STARTPTS,format=gbrap"), "ohne Alpha unveraendert: {g}");
    }
}
