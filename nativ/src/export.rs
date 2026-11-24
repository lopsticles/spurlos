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
}

#[derive(Clone)]
pub struct Auftrag {
    pub clips: Vec<ExportClip>,
    pub breite: u32,
    pub hoehe: u32,
    pub fps: f64,
    pub codec: Codec,
    pub qualitaet: Qualitaet,
    pub hdr_behalten: bool,
    pub ziel: PathBuf,
}

// ---------------------------------------------------------------- Pruefen + Befehl bauen

pub fn pruefen(a: &Auftrag) -> Result<(), String> {
    if a.clips.is_empty() {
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
    if a.hdr_behalten && a.clips.iter().any(|c| c.info.video.as_ref().and_then(|v| v.hdr).is_none()) {
        return Err("HDR behalten geht nur, wenn alle Clips HDR sind.".into());
    }
    for c in &a.clips {
        if !(c.ein.is_finite() && c.aus.is_finite()) || c.ein < 0.0 || c.aus - c.ein < 0.001 {
            return Err("Ungültige Clip-Zeiten".into());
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
    let mut verkettung = String::new();

    for (i, clip) in a.clips.iter().enumerate() {
        let dauer = clip.aus - clip.ein;
        let bild = clip.info.art == Art::Bild;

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
            for x in ["-ss".to_string(), zeit(clip.ein), "-t".into(), zeit(dauer)] {
                args.push(x.into());
            }
        }
        args.push("-i".into());
        args.push(clip.info.pfad.clone().into_os_string());

        // --- Bild: auf Projektgroesse einpassen, feste Bildrate (Android-VFR!)
        let mut v = format!("[{i}:v:0]setpts=PTS-STARTPTS,");
        let clip_hdr = clip.info.video.as_ref().and_then(|v| v.hdr);
        if let (Some(art), false) = (clip_hdr, a.hdr_behalten) {
            // zscale braucht die Farbangaben am Bild selbst, sonst "no path between
            // colorspaces" (tin=/pin= reichen nicht). Handy-HDR ist immer BT.2020.
            let trc = if art == "HLG" { "arib-std-b67" } else { "smpte2084" };
            v.push_str(&format!(
                "setparams=color_primaries=bt2020:color_trc={trc}:colorspace=bt2020nc:range=tv,\
                 zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                 tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,"
            ));
        }
        v.push_str(&format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,\
             fps={fps},trim=duration={d},setpts=PTS-STARTPTS,format={pix}[v{i}]",
            d = zeit(dauer)
        ));
        graph.push(v);

        // --- Ton: eigener Ton oder Stille gleicher Laenge
        if clip.info.audio.is_some() && !bild {
            graph.push(format!(
                "[{i}:a:0]aresample=48000:async=1:first_pts=0,\
                 aformat=sample_fmts=fltp:channel_layouts=stereo,\
                 apad=whole_dur={d},atrim=duration={d},asetpts=PTS-STARTPTS[a{i}]",
                d = zeit(dauer)
            ));
        } else {
            graph.push(format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={d},\
                 aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}]",
                d = zeit(dauer)
            ));
        }
        verkettung.push_str(&format!("[v{i}][a{i}]"));
    }
    graph.push(format!("{verkettung}concat=n={}:v=1:a=1[v][a]", a.clips.len()));

    let mut s = |x: &str| args.push(x.into());
    s("-filter_complex");
    s(&graph.join(";"));
    for x in ["-map", "[v]", "-map", "[a]"] {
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
        let trc = a
            .clips
            .iter()
            .find_map(|c| c.info.video.as_ref()?.hdr)
            .map(|h| if h == "HLG" { "arib-std-b67" } else { "smpte2084" })
            .unwrap_or("smpte2084");
        for x in ["-color_primaries", "bt2020", "-color_trc", trc, "-colorspace", "bt2020nc"] {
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
        let gesamt: f64 = a.clips.iter().map(|c| c.aus - c.ein).sum();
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
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(OHNE_FENSTER);
        let mut k = match cmd.spawn() {
            Ok(k) => k,
            Err(e) => return Phase::Fehler(format!("ffmpeg nicht startbar: {e}")),
        };
        let stdout = k.stdout.take().unwrap();
        let stderr = k.stderr.take().unwrap();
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
                bitrate: None,
            }),
            audio: audio.then(|| AudioInfo { codec: "aac".into(), kanaele: 2, abtastrate: 48000 }),
        }
    }

    fn auftrag(clips: Vec<MedienInfo>) -> Auftrag {
        Auftrag {
            clips: clips.into_iter().enumerate().map(|(i, info)| ExportClip { info, ein: i as f64, aus: i as f64 + 2.5 }).collect(),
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
}
