//! Medienverwaltung: freigegebene Dateien, ffprobe-Analyse und das interne
//! `media:`-Protokoll, ueber das die Oberflaeche das Original stueckweise liest.
//!
//! Harte Regel: es entstehen keine Kopien. Das Protokoll liest per Range-Anfrage
//! hoechstens BLOCK Bytes direkt aus dem Original in den RAM und gibt sie an
//! WebView2 weiter (`Cache-Control: no-store`). Die Oberflaeche kennt nur IDs –
//! eine Datei ist nur lesbar, wenn der Nutzer sie selbst ausgewaehlt hat.

use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const BLOCK: u64 = 4 * 1024 * 1024;

#[derive(Default)]
pub struct Freigaben {
    inner: Mutex<FreigabenInner>,
}

#[derive(Default)]
struct FreigabenInner {
    naechste: u32,
    nach_id: HashMap<u32, PathBuf>,
    nach_pfad: HashMap<PathBuf, u32>,
    infos: HashMap<u32, MedienInfo>,
}

impl Freigaben {
    /// Gibt eine vom Nutzer gewaehlte Datei frei und liefert ihre ID.
    pub fn freigeben(&self, pfad: &Path) -> u32 {
        let mut g = self.inner.lock().unwrap();
        if let Some(id) = g.nach_pfad.get(pfad) {
            return *id;
        }
        g.naechste += 1;
        let id = g.naechste;
        g.nach_id.insert(id, pfad.to_path_buf());
        g.nach_pfad.insert(pfad.to_path_buf(), id);
        id
    }

    pub fn pfad(&self, id: u32) -> Option<PathBuf> {
        self.inner.lock().unwrap().nach_id.get(&id).cloned()
    }

    pub fn merken(&self, info: &MedienInfo) {
        self.inner.lock().unwrap().infos.insert(info.id, info.clone());
    }

    pub fn info(&self, id: u32) -> Option<MedienInfo> {
        self.inner.lock().unwrap().infos.get(&id).cloned()
    }

    /// Ist `pfad` eine der freigegebenen Quelldateien? (Export darf kein Original ueberschreiben.)
    pub fn ist_quelle(&self, pfad: &Path) -> bool {
        let g = self.inner.lock().unwrap();
        let ziel = std::fs::canonicalize(pfad).ok();
        g.nach_id.values().any(|q| {
            q == pfad || (ziel.is_some() && std::fs::canonicalize(q).ok() == ziel)
        })
    }
}

// ---------------------------------------------------------------- ffprobe

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MedienInfo {
    pub id: u32,
    pub url: String,
    pub name: String,
    pub pfad: String,
    pub groesse: u64,
    pub dauer: f64,
    pub art: &'static str, // "video" | "audio" | "bild"
    pub container: String,
    pub video: Option<VideoInfo>,
    pub audio: Option<AudioInfo>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub codec: String,
    pub profil: String,
    /// Gespeicherte Groesse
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
    pub hdr: Option<String>,
    pub bitrate: Option<u64>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AudioInfo {
    pub codec: String,
    pub kanaele: u32,
    pub abtastrate: u32,
}

pub fn analysieren(ffprobe: &Path, pfad: &Path, id: u32) -> Result<MedienInfo, String> {
    let mut cmd = Command::new(ffprobe);
    cmd.args(["-v", "error", "-protocol_whitelist", "file", "-print_format", "json", "-show_format", "-show_streams"])
        .arg("-i")
        .arg(pfad);
    ohne_konsole(&mut cmd);
    let out = cmd.output().map_err(|e| format!("ffprobe nicht startbar: {e}"))?;
    if !out.status.success() {
        let fehler = String::from_utf8_lossy(&out.stderr);
        return Err(format!("keine lesbare Mediendatei ({})", fehler.trim()));
    }
    let j: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe-Ausgabe: {e}"))?;

    let streams = j["streams"].as_array().cloned().unwrap_or_default();
    let format = &j["format"];

    let v = streams.iter().find(|s| {
        s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0
    });
    let a = streams.iter().find(|s| s["codec_type"] == "audio");

    let dauer = zahl(&format["duration"])
        .or_else(|| v.and_then(|v| zahl(&v["duration"])))
        .unwrap_or(0.0);

    let video = v.map(|s| {
        let breite = s["width"].as_u64().unwrap_or(0) as u32;
        let hoehe = s["height"].as_u64().unwrap_or(0) as u32;
        let drehung = drehung(s);
        let (aw, ah) = if drehung.abs() % 180 == 90 { (hoehe, breite) } else { (breite, hoehe) };
        let fps = bruch(&s["avg_frame_rate"]).unwrap_or(0.0);
        let fps_nominal = bruch(&s["r_frame_rate"]).unwrap_or(fps);
        // Android nimmt mit variabler Bildrate auf: Mittel weicht vom Nennwert ab.
        let vfr = fps > 0.0 && fps_nominal > 0.0 && ((fps - fps_nominal).abs() / fps_nominal) > 0.01;
        let pix_fmt = s["pix_fmt"].as_str().unwrap_or("").to_string();
        let bit_tiefe = s["bits_per_raw_sample"]
            .as_str()
            .and_then(|b| b.parse().ok())
            .unwrap_or(if pix_fmt.contains("10") { 10 } else { 8 });
        let hdr = match s["color_transfer"].as_str() {
            Some("smpte2084") => Some("HDR10/PQ".to_string()),
            Some("arib-std-b67") => Some("HLG".to_string()),
            _ => None,
        };
        VideoInfo {
            codec: s["codec_name"].as_str().unwrap_or("?").to_string(),
            profil: s["profile"].as_str().unwrap_or("").to_string(),
            breite,
            hoehe,
            anzeige_breite: aw,
            anzeige_hoehe: ah,
            drehung,
            fps,
            fps_nominal,
            vfr,
            pix_fmt,
            bit_tiefe,
            hdr,
            bitrate: zahl(&s["bit_rate"]).map(|b| b as u64),
        }
    });

    let audio = a.map(|s| AudioInfo {
        codec: s["codec_name"].as_str().unwrap_or("?").to_string(),
        kanaele: s["channels"].as_u64().unwrap_or(0) as u32,
        abtastrate: s["sample_rate"].as_str().and_then(|r| r.parse().ok()).unwrap_or(0),
    });

    let container = format["format_name"].as_str().unwrap_or("").to_string();
    let art = match (&video, &audio) {
        (Some(_), _) if dauer <= 0.05 || container.contains("image2") || container.ends_with("_pipe") => "bild",
        (Some(_), _) => "video",
        (None, Some(_)) => "audio",
        (None, None) => return Err("weder Bild noch Ton gefunden".into()),
    };

    Ok(MedienInfo {
        id,
        url: medien_url(id),
        name: pfad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        pfad: pfad.to_string_lossy().into_owned(),
        groesse: std::fs::metadata(pfad).map(|m| m.len()).unwrap_or(0),
        dauer,
        art,
        container,
        video,
        audio,
    })
}

fn drehung(s: &serde_json::Value) -> i32 {
    if let Some(list) = s["side_data_list"].as_array() {
        for sd in list {
            if let Some(r) = sd["rotation"].as_f64() {
                return normieren(r.round() as i32);
            }
        }
    }
    s["tags"]["rotate"]
        .as_str()
        .and_then(|r| r.parse::<i32>().ok())
        .map(|r| normieren(-r)) // Tag ist im Uhrzeigersinn, Display-Matrix gegen
        .unwrap_or(0)
}

fn normieren(r: i32) -> i32 {
    let r = r.rem_euclid(360);
    if r > 180 { r - 360 } else { r }
}

fn zahl(v: &serde_json::Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn bruch(v: &serde_json::Value) -> Option<f64> {
    let s = v.as_str()?;
    let (z, n) = s.split_once('/')?;
    let (z, n): (f64, f64) = (z.parse().ok()?, n.parse().ok()?);
    (n != 0.0 && z != 0.0).then(|| z / n)
}

pub fn ohne_konsole(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

// ---------------------------------------------------------------- media:-Protokoll

/// Unter Windows bildet WebView2 eigene Schemata auf http://<schema>.localhost ab.
pub fn medien_url(id: u32) -> String {
    if cfg!(windows) {
        format!("http://media.localhost/{id}")
    } else {
        format!("media://localhost/{id}")
    }
}

pub fn protokoll_antwort(
    freigaben: &Freigaben,
    anfrage: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{header, Response, StatusCode};

    let fehler = |code: StatusCode| {
        Response::builder()
            .status(code)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Vec::new())
            .unwrap()
    };

    let id: Option<u32> = anfrage.uri().path().trim_start_matches('/').parse().ok();
    let Some(pfad) = id.and_then(|id| freigaben.pfad(id)) else {
        return fehler(StatusCode::NOT_FOUND);
    };
    let Ok(mut datei) = File::open(&pfad) else {
        return fehler(StatusCode::NOT_FOUND);
    };
    let laenge = match datei.metadata() {
        Ok(m) => m.len(),
        Err(_) => return fehler(StatusCode::INTERNAL_SERVER_ERROR),
    };
    if laenge == 0 {
        return fehler(StatusCode::NO_CONTENT);
    }

    let (start, ende_gewuenscht) = anfrage
        .headers()
        .get(header::RANGE)
        .and_then(|r| r.to_str().ok())
        .and_then(bereich_lesen)
        .unwrap_or((Some(0), None));

    // "bytes=-500" = die letzten 500 Bytes
    let (start, ende_gewuenscht) = match (start, ende_gewuenscht) {
        (None, Some(n)) => (laenge.saturating_sub(n), Some(laenge - 1)),
        (Some(s), e) => (s, e),
        (None, None) => (0, None),
    };
    if start >= laenge {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{laenge}"))
            .header(header::CACHE_CONTROL, "no-store")
            .body(Vec::new())
            .unwrap();
    }
    let ende = ende_gewuenscht
        .unwrap_or(u64::MAX)
        .min(laenge - 1)
        .min(start + BLOCK - 1);
    let anzahl = (ende - start + 1) as usize;

    let mut puffer = vec![0u8; anzahl];
    if datei.seek(SeekFrom::Start(start)).is_err() || datei.read_exact(&mut puffer).is_err() {
        return fehler(StatusCode::INTERNAL_SERVER_ERROR);
    }

    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, mime(&pfad))
        .header(header::CONTENT_LENGTH, anzahl.to_string())
        .header(header::CONTENT_RANGE, format!("bytes {start}-{ende}/{laenge}"))
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
        .header(header::PRAGMA, "no-cache")
        // noetig, damit WebGL das Videobild als Textur lesen darf (Stufe 4)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(puffer)
        .unwrap()
}

/// "bytes=START-ENDE" -> (Some(START), Some(ENDE)); "bytes=-N" -> (None, Some(N))
fn bereich_lesen(h: &str) -> Option<(Option<u64>, Option<u64>)> {
    let r = h.trim().strip_prefix("bytes=")?;
    let r = r.split(',').next()?.trim();
    let (a, b) = r.split_once('-')?;
    let a = if a.is_empty() { None } else { Some(a.parse().ok()?) };
    let b = if b.is_empty() { None } else { Some(b.parse().ok()?) };
    if a.is_none() && b.is_none() {
        return None;
    }
    Some((a, b))
}

fn mime(p: &Path) -> &'static str {
    match p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("mp4" | "m4v" | "mov" | "3gp") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("m4a" | "aac") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("ogg" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bereiche() {
        assert_eq!(bereich_lesen("bytes=0-"), Some((Some(0), None)));
        assert_eq!(bereich_lesen("bytes=100-199"), Some((Some(100), Some(199))));
        assert_eq!(bereich_lesen("bytes=-500"), Some((None, Some(500))));
        assert_eq!(bereich_lesen("bytes=-"), None);
        assert_eq!(bereich_lesen("items=0-1"), None);
    }

    #[test]
    fn drehung_normiert() {
        assert_eq!(normieren(270), -90);
        assert_eq!(normieren(-90), -90);
        assert_eq!(normieren(90), 90);
        assert_eq!(normieren(180), 180);
    }
}
