//! Medien: Analyse (ueber die eigene FFmpeg-Bruecke) und die Liste der
//! importierten Dateien. Gespeichert werden nur Pfade und Kennwerte –
//! keine Bilder, keine Kopien.

use crate::ff;
use std::path::{Path, PathBuf};

/// Dateiendungen, die der Datei-Browser zeigt und der Import annimmt.
pub const ENDUNGEN: &[&str] = &[
    "mp4", "m4v", "mov", "3gp", "mkv", "webm", "avi", "mts", "m2ts", "mp3", "m4a", "aac", "wav",
    "ogg", "opus", "flac", "jpg", "jpeg", "png", "webp",
];

pub fn ist_medium(p: &Path) -> bool {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| ENDUNGEN.contains(&e.as_str()))
}

/// Nur fuer das Symbol im Datei-Browser (dort wird nichts geoeffnet).
pub fn art_nach_endung(p: &Path) -> Art {
    match p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
        Some("mp3" | "m4a" | "aac" | "wav" | "ogg" | "opus" | "flac") => Art::Audio,
        Some("jpg" | "jpeg" | "png" | "webp") => Art::Bild,
        _ => Art::Video,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Art {
    Video,
    Audio,
    Bild,
}

impl Art {
    pub fn name(self) -> &'static str {
        match self {
            Art::Video => "Video",
            Art::Audio => "Ton",
            Art::Bild => "Bild",
        }
    }
}

#[derive(Clone)]
pub struct VideoInfo {
    pub codec: String,
    pub profil: String,
    pub breite: u32,
    pub hoehe: u32,
    /// Angezeigte Groesse nach Drehung
    pub anzeige_breite: u32,
    pub anzeige_hoehe: u32,
    pub drehung: i32,
    pub fps: f64,
    pub fps_nominal: f64,
    pub vfr: bool,
    pub pix_fmt: String,
    pub bit_tiefe: u32,
    pub hdr: Option<&'static str>,
    pub bt2020: bool,
    /// Keine Farbmatrix in der Datei: Vorschau und Export raten nach der Groesse
    pub matrix_unbekannt: bool,
    pub bitrate: Option<u64>,
}

impl VideoInfo {
    /// Quelle mit Transparenz (PNG/WebP mit Alpha, Paletten-PNG)
    pub fn hat_alpha(&self) -> bool {
        let p = self.pix_fmt.as_str();
        p == "pal8"
            || ["rgba", "bgra", "argb", "abgr", "ya", "yuva", "gbrap"].iter().any(|a| p.starts_with(a))
    }
}

#[derive(Clone)]
pub struct AudioInfo {
    pub codec: String,
    pub kanaele: u32,
    pub abtastrate: u32,
}

#[derive(Clone)]
pub struct MedienInfo {
    pub id: u32,
    pub name: String,
    pub pfad: PathBuf,
    pub groesse: u64,
    pub dauer: f64,
    pub art: Art,
    pub container: String,
    pub video: Option<VideoInfo>,
    pub audio: Option<AudioInfo>,
}

pub fn analysieren(pfad: &Path, id: u32) -> Result<MedienInfo, String> {
    let roh = ff::analysieren(pfad)?;

    let dauer = if roh.dauer > 0.0 { roh.dauer } else { roh.video.as_ref().map_or(0.0, |v| v.dauer) };

    let video = roh.video.map(|v| {
        let drehung = normieren(v.drehung);
        let (aw, ah) = if drehung.abs() % 180 == 90 { (v.hoehe, v.breite) } else { (v.breite, v.hoehe) };
        let fps_nominal = if v.fps_nominal > 0.0 { v.fps_nominal } else { v.fps };
        VideoInfo {
            vfr: ist_vfr(v.fps, fps_nominal),
            codec: v.codec,
            profil: v.profil,
            breite: v.breite,
            hoehe: v.hoehe,
            anzeige_breite: aw,
            anzeige_hoehe: ah,
            drehung,
            fps: v.fps,
            fps_nominal,
            pix_fmt: v.pix_fmt,
            bit_tiefe: v.bit_tiefe,
            hdr: v.hdr,
            bt2020: v.bt2020,
            matrix_unbekannt: v.matrix_unbekannt,
            bitrate: v.bitrate,
        }
    });
    let audio = roh.audio.map(|a| AudioInfo { codec: a.codec, kanaele: a.kanaele, abtastrate: a.abtastrate });

    let art = art_bestimmen(video.is_some(), audio.is_some(), dauer, &roh.container)
        .ok_or_else(|| "weder Bild noch Ton gefunden".to_string())?;

    Ok(MedienInfo {
        id,
        name: pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        pfad: pfad.to_path_buf(),
        groesse: std::fs::metadata(pfad).map(|m| m.len()).unwrap_or(0),
        dauer,
        art,
        container: roh.container,
        video,
        audio,
    })
}

/// Android nimmt mit variabler Bildrate auf: Mittel weicht vom Nennwert ab.
fn ist_vfr(fps: f64, nominal: f64) -> bool {
    fps > 0.0 && nominal > 0.0 && ((fps - nominal).abs() / nominal) > 0.01
}

fn art_bestimmen(video: bool, audio: bool, dauer: f64, container: &str) -> Option<Art> {
    match (video, audio) {
        (true, _) if dauer <= 0.05 || container.contains("image2") || container.ends_with("_pipe") => Some(Art::Bild),
        (true, _) => Some(Art::Video),
        (false, true) => Some(Art::Audio),
        (false, false) => None,
    }
}

fn normieren(r: i32) -> i32 {
    let r = r.rem_euclid(360);
    if r > 180 { r - 360 } else { r }
}

/// Liste der importierten Medien. Jede Datei nur einmal.
#[derive(Default)]
pub struct Bibliothek {
    naechste: u32,
    pub medien: Vec<MedienInfo>,
}

impl Bibliothek {
    pub fn enthaelt(&self, pfad: &Path) -> bool {
        self.medien.iter().any(|m| m.pfad == pfad)
    }

    pub fn neue_id(&mut self) -> u32 {
        self.naechste += 1;
        self.naechste
    }

    /// Ist `pfad` eine der Quelldateien? (Export darf kein Original ueberschreiben.)
    #[allow(dead_code)]
    pub fn ist_quelle(&self, pfad: &Path) -> bool {
        let ziel = std::fs::canonicalize(pfad).ok();
        self.medien
            .iter()
            .any(|m| m.pfad == pfad || (ziel.is_some() && std::fs::canonicalize(&m.pfad).ok() == ziel))
    }
}

// ---------------------------------------------------------------- Anzeige

pub fn zeit_text(s: f64) -> String {
    let s = s.max(0.0);
    let ganz = s.floor() as u64;
    let (h, m, sek) = (ganz / 3600, (ganz / 60) % 60, ganz % 60);
    if h > 0 { format!("{h}:{m:02}:{sek:02}") } else { format!("{m}:{sek:02}") }
}

pub fn groesse_text(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9).replace('.', ",")
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6).replace('.', ",")
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{b:.0} B")
    }
}

pub fn fps_text(f: f64) -> String {
    format!("{f:.3}").trim_end_matches('0').trim_end_matches('.').replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drehung_normiert() {
        assert_eq!(normieren(270), -90);
        assert_eq!(normieren(-90), -90);
        assert_eq!(normieren(90), 90);
        assert_eq!(normieren(180), 180);
    }

    #[test]
    fn vfr_erkennung() {
        assert!(ist_vfr(28.99, 30.0));
        assert!(!ist_vfr(29.87, 30.0)); // unter 1 %: Runden erledigt der Export
        assert!(!ist_vfr(29.97, 30000.0 / 1001.0));
        assert!(!ist_vfr(0.0, 30.0));
    }

    #[test]
    fn art() {
        assert_eq!(art_bestimmen(true, true, 12.0, "mov,mp4,m4a,3gp,3g2,mj2"), Some(Art::Video));
        assert_eq!(art_bestimmen(true, false, 0.04, "png_pipe"), Some(Art::Bild));
        assert_eq!(art_bestimmen(false, true, 200.0, "mp3"), Some(Art::Audio));
        assert_eq!(art_bestimmen(false, false, 1.0, "x"), None);
    }

    #[test]
    fn texte() {
        assert_eq!(zeit_text(65.4), "1:05");
        assert_eq!(zeit_text(3725.0), "1:02:05");
        assert_eq!(groesse_text(2_800_000_000), "2,80 GB");
        assert_eq!(fps_text(29.87), "29,87");
        assert_eq!(fps_text(30.0), "30");
    }
}
