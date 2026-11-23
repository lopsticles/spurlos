//! Export: Timeline -> ein FFmpeg-Aufruf mit Filtergraph, gerendert direkt aus den
//! Originalen in die Zieldatei. Keine Zwischendateien, kein Zwei-Pass-Log.
//! Bricht der Export ab oder scheitert, wird die unfertige Zieldatei geloescht –
//! sonst laege ein Schnipsel herum.
//!
//! Die Oberflaeche schickt nur Medien-IDs und Zeiten. Pfade loest Rust selbst
//! ueber die Freigaben auf; das Ziel waehlt der Nutzer im Speichern-Dialog.

use crate::medien::{ohne_konsole, MedienInfo};
use crate::Zustand;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExportClip {
    pub medien_id: u32,
    pub ein: f64,
    pub aus: f64,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExportAuftrag {
    pub clips: Vec<ExportClip>,
    pub breite: u32,
    pub hoehe: u32,
    pub fps: f64,
    pub codec: String,     // "h264" | "hevc" | "av1"
    pub qualitaet: String, // "hoch" | "mittel" | "klein"
    pub hdr: String,       // "sdr" | "behalten"
    pub dateiname: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Fortschritt {
    anteil: f64,
    sekunden: f64,
    tempo: Option<f64>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Ende {
    ok: bool,
    abgebrochen: bool,
    ziel: String,
    meldung: String,
}

#[derive(Default)]
pub struct ExportZustand {
    lauf: Mutex<Option<Lauf>>,
}

struct Lauf {
    kind: Arc<Mutex<Child>>,
    ziel: PathBuf,
    abgebrochen: Arc<AtomicBool>,
}

// ---------------------------------------------------------------- Pruefen + Befehl bauen

pub struct Quelle {
    pub pfad: PathBuf,
    pub info: MedienInfo,
}

pub fn pruefen(a: &ExportAuftrag) -> Result<(), String> {
    if a.clips.is_empty() {
        return Err("Die Timeline ist leer.".into());
    }
    if a.breite < 16 || a.hoehe < 16 || a.breite > 7680 || a.hoehe > 4320 || a.breite % 2 != 0 || a.hoehe % 2 != 0 {
        return Err(format!("Ungueltige Aufloesung {}x{}", a.breite, a.hoehe));
    }
    if !(1.0..=120.0).contains(&a.fps) {
        return Err(format!("Ungueltige Bildrate {}", a.fps));
    }
    if !matches!(a.codec.as_str(), "h264" | "hevc" | "av1") {
        return Err("Unbekannter Codec".into());
    }
    if !matches!(a.qualitaet.as_str(), "hoch" | "mittel" | "klein") {
        return Err("Unbekannte Qualitaet".into());
    }
    if !matches!(a.hdr.as_str(), "sdr" | "behalten") {
        return Err("Unbekannte HDR-Einstellung".into());
    }
    if a.hdr == "behalten" && a.codec == "h264" {
        return Err("HDR behalten geht nur mit HEVC oder AV1.".into());
    }
    for c in &a.clips {
        if !(c.ein.is_finite() && c.aus.is_finite()) || c.ein < 0.0 || c.aus - c.ein < 0.001 {
            return Err("Ungueltige Clip-Zeiten".into());
        }
    }
    Ok(())
}

fn zeit(s: f64) -> String {
    format!("{s:.6}")
}

/// Baut die ffmpeg-Argumente. Reine Funktion, damit sie testbar ist.
pub fn argumente(a: &ExportAuftrag, quellen: &[Quelle], ziel: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    let mut s = |x: &str| args.push(x.into());
    for x in ["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-progress", "pipe:1", "-nostats"] {
        s(x);
    }

    let (w, h) = (a.breite, a.hoehe);
    let fps = a.fps;
    let hdr_behalten = a.hdr == "behalten";
    let pix = if hdr_behalten { "p010le" } else { "nv12" };
    let mut graph: Vec<String> = Vec::new();
    let mut verkettung = String::new();

    for (i, (clip, q)) in a.clips.iter().zip(quellen).enumerate() {
        let dauer = clip.aus - clip.ein;
        let bild = q.info.art == "bild";

        args.push("-protocol_whitelist".into());
        args.push("file".into());
        if bild {
            for x in ["-loop".to_string(), "1".into(), "-framerate".into(), format!("{fps}"), "-t".into(), zeit(dauer)] {
                args.push(x.into());
            }
        } else {
            // Hardware-Dekodierung (Arc): ~5x schneller als CPU bei 4K-HEVC.
            // Nicht unterstuetzte Codecs dekodiert ffmpeg selbststaendig auf der CPU.
            if q.info.art == "video" {
                args.push("-hwaccel".into());
                args.push("d3d11va".into());
            }
            for x in ["-ss".to_string(), zeit(clip.ein), "-t".into(), zeit(dauer)] {
                args.push(x.into());
            }
        }
        args.push("-i".into());
        args.push(q.pfad.clone().into_os_string());

        // --- Bild: auf Projektgroesse einpassen, feste Bildrate (Android-VFR!)
        let mut v = format!("[{i}:v:0]setpts=PTS-STARTPTS,");
        let clip_hdr = q.info.video.as_ref().and_then(|v| v.hdr.clone());
        if let (Some(art), false) = (clip_hdr, hdr_behalten) {
            // zscale braucht die Farbangaben am Bild selbst, sonst "no path between
            // colorspaces" (tin=/pin= reichen nicht). Android-HDR ist immer BT.2020.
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
        if q.info.audio.is_some() && !bild {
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

    let qwert = match a.qualitaet.as_str() {
        "hoch" => "20",
        "klein" => "29",
        _ => "24",
    };
    match a.codec.as_str() {
        "hevc" => {
            for x in ["-c:v", "hevc_qsv", "-preset", "slow", "-global_quality", qwert, "-tag:v", "hvc1"] {
                s(x);
            }
            if hdr_behalten {
                for x in ["-profile:v", "main10"] {
                    s(x);
                }
            }
        }
        "av1" => {
            for x in ["-c:v", "av1_qsv", "-preset", "slow", "-global_quality", qwert] {
                s(x);
            }
        }
        _ => {
            for x in ["-c:v", "h264_qsv", "-preset", "slow", "-global_quality", qwert] {
                s(x);
            }
        }
    }

    if hdr_behalten {
        let trc = quellen
            .iter()
            .filter_map(|q| q.info.video.as_ref()?.hdr.clone())
            .next()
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
    args.push(ziel.as_os_str().to_owned());
    args
}

// ---------------------------------------------------------------- Befehle

/// Startet den Export. `Ok(None)` = Nutzer hat den Speichern-Dialog abgebrochen.
#[tauri::command]
pub async fn export_starten(app: AppHandle, auftrag: ExportAuftrag) -> Result<Option<String>, String> {
    pruefen(&auftrag)?;
    {
        let ez = app.state::<ExportZustand>();
        if ez.lauf.lock().unwrap().is_some() {
            return Err("Es laeuft bereits ein Export.".into());
        }
    }

    let z = app.state::<Zustand>();
    let ffmpeg = z.pfade.ffmpeg.clone().ok_or("ffmpeg.exe fehlt im Programmordner")?;
    let mut quellen = Vec::new();
    for c in &auftrag.clips {
        let pfad = z.freigaben.pfad(c.medien_id).ok_or("Unbekannte Quelle")?;
        let info = z.freigaben.info(c.medien_id).ok_or("Quelle nicht analysiert")?;
        if info.art != "bild" && c.aus > info.dauer + 0.5 {
            return Err(format!("Clip reicht ueber das Ende von {}", info.name));
        }
        quellen.push(Quelle { pfad, info });
    }
    if auftrag.hdr == "behalten"
        && quellen.iter().any(|q| q.info.art != "audio" && q.info.video.as_ref().and_then(|v| v.hdr.as_ref()).is_none())
    {
        return Err("HDR behalten geht nur, wenn alle Clips HDR sind.".into());
    }

    // Ziel waehlt der Nutzer. (Debug-Build: automatischer Test ueber VIDEOEDITOR_TESTEXPORT.)
    use tauri_plugin_dialog::DialogExt;
    let vorschlag = bereinigter_name(&auftrag.dateiname);
    #[cfg(debug_assertions)]
    let testziel = std::env::var("VIDEOEDITOR_TESTEXPORT").ok().map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    let testziel: Option<PathBuf> = None;
    let Some(ziel) = testziel.or_else(|| app
        .dialog()
        .file()
        .set_title("Video exportieren")
        .set_file_name(&vorschlag)
        .add_filter("MP4-Video", &["mp4"])
        .blocking_save_file()
        .and_then(|p| p.into_path().ok()))
    else {
        return Ok(None);
    };
    let ziel = if ziel.extension().map(|e| e.eq_ignore_ascii_case("mp4")) == Some(true) {
        ziel
    } else {
        ziel.with_extension("mp4")
    };
    if z.freigaben.ist_quelle(&ziel) {
        return Err("Das Ziel ist eine der Quelldateien. Das Original wird nie ueberschrieben – bitte einen anderen Namen waehlen.".into());
    }

    let args = argumente(&auftrag, &quellen, &ziel);
    let laenge: usize = args.iter().map(|a| a.len() + 3).sum();
    if laenge > 30_000 {
        return Err("Zu viele Clips fuer einen Export-Aufruf (Grenze der Windows-Befehlszeile).".into());
    }

    let mut cmd = Command::new(ffmpeg);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    ohne_konsole(&mut cmd);
    let mut kind = cmd.spawn().map_err(|e| format!("ffmpeg nicht startbar: {e}"))?;
    let stdout = kind.stdout.take().unwrap();
    let stderr = kind.stderr.take().unwrap();

    let kind = Arc::new(Mutex::new(kind));
    let abgebrochen = Arc::new(AtomicBool::new(false));
    *app.state::<ExportZustand>().lauf.lock().unwrap() = Some(Lauf {
        kind: kind.clone(),
        ziel: ziel.clone(),
        abgebrochen: abgebrochen.clone(),
    });

    // stderr: nur die letzten Zeilen fuer die Fehlermeldung behalten
    let fehlerzeilen = Arc::new(Mutex::new(Vec::<String>::new()));
    {
        let fz = fehlerzeilen.clone();
        std::thread::spawn(move || {
            for z in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut g = fz.lock().unwrap();
                g.push(z);
                if g.len() > 12 {
                    g.remove(0);
                }
            }
        });
    }

    let gesamt: f64 = auftrag.clips.iter().map(|c| c.aus - c.ein).sum();
    let app2 = app.clone();
    let ziel2 = ziel.clone();
    std::thread::spawn(move || {
        let mut tempo = None;
        for zeile in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(v) = zeile.strip_prefix("speed=") {
                tempo = v.trim().trim_end_matches('x').parse::<f64>().ok();
            } else if let Some(v) = zeile.strip_prefix("out_time_us=") {
                if let Ok(us) = v.trim().parse::<f64>() {
                    let sek = (us / 1e6).max(0.0);
                    let _ = app2.emit(
                        "export-fortschritt",
                        Fortschritt { anteil: (sek / gesamt).clamp(0.0, 1.0), sekunden: sek, tempo },
                    );
                }
            }
        }
        let status = kind.lock().unwrap().wait();
        let ok = matches!(status, Ok(s) if s.success());
        let war_abbruch = abgebrochen.load(Ordering::SeqCst);
        if !ok {
            let _ = std::fs::remove_file(&ziel2);
        }
        let meldung = if ok {
            String::new()
        } else if war_abbruch {
            "Export abgebrochen".into()
        } else {
            let z = fehlerzeilen.lock().unwrap().join("\n");
            if z.is_empty() { "ffmpeg ist ohne Meldung gescheitert".into() } else { z }
        };
        *app2.state::<ExportZustand>().lauf.lock().unwrap() = None;
        let _ = app2.emit(
            "export-ende",
            Ende { ok, abgebrochen: war_abbruch, ziel: ziel2.to_string_lossy().into_owned(), meldung },
        );
    });

    Ok(Some(ziel.to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn export_abbrechen(app: AppHandle) {
    abbrechen(&app, false);
}

/// Bricht einen laufenden Export ab. `warten`: beim Programmende synchron warten
/// und die unfertige Datei selbst loeschen.
pub fn abbrechen(app: &AppHandle, warten: bool) {
    let ez = app.state::<ExportZustand>();
    let lauf = ez.lauf.lock().unwrap();
    if let Some(l) = lauf.as_ref() {
        l.abgebrochen.store(true, Ordering::SeqCst);
        let mut k = l.kind.lock().unwrap();
        let _ = k.kill();
        if warten {
            let _ = k.wait();
            let _ = std::fs::remove_file(&l.ziel);
        }
    }
}

fn bereinigter_name(n: &str) -> String {
    let n: String = n
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let n = n.trim().trim_end_matches(".mp4");
    if n.is_empty() { "Video.mp4".into() } else { format!("{n}.mp4") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medien::{AudioInfo, VideoInfo};

    fn info(art: &'static str, audio: bool, hdr: Option<&str>) -> MedienInfo {
        MedienInfo {
            id: 1,
            url: String::new(),
            name: "x.mp4".into(),
            pfad: String::new(),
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
                hdr: hdr.map(String::from),
                bitrate: None,
            }),
            audio: audio.then(|| AudioInfo { codec: "aac".into(), kanaele: 2, abtastrate: 48000 }),
        }
    }

    fn auftrag(n: usize) -> ExportAuftrag {
        ExportAuftrag {
            clips: (0..n).map(|i| ExportClip { medien_id: 1, ein: i as f64, aus: i as f64 + 2.5 }).collect(),
            breite: 1920,
            hoehe: 1080,
            fps: 30.0,
            codec: "h264".into(),
            qualitaet: "mittel".into(),
            hdr: "sdr".into(),
            dateiname: "a".into(),
        }
    }

    #[test]
    fn graph_hat_alle_clips_und_stille_fuer_bild() {
        let a = auftrag(2);
        let q = vec![
            Quelle { pfad: "a.mp4".into(), info: info("video", true, None) },
            Quelle { pfad: "b.jpg".into(), info: info("bild", false, None) },
        ];
        let args: Vec<String> = argumente(&a, &q, Path::new("z.mp4")).iter().map(|s| s.to_string_lossy().into()).collect();
        let g = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[v][a]"));
        assert!(g.contains("anullsrc"));
        assert!(g.contains("fps=30"));
        assert!(args.contains(&"-loop".to_string()));
        assert!(args.contains(&"h264_qsv".to_string()));
        assert!(args.contains(&"-map_metadata".to_string()));
        assert_eq!(args.last().unwrap(), "z.mp4");
        assert_eq!(args.iter().filter(|x| *x == "-protocol_whitelist").count(), 2);
    }

    #[test]
    fn hdr_wird_nach_sdr_umgerechnet() {
        let a = auftrag(1);
        let q = vec![Quelle { pfad: "a.mp4".into(), info: info("video", true, Some("HLG")) }];
        let args: Vec<String> = argumente(&a, &q, Path::new("z.mp4")).iter().map(|s| s.to_string_lossy().into()).collect();
        assert!(args.iter().any(|x| x.contains("tonemap=tonemap=hable")));
    }

    #[test]
    fn pruefung() {
        assert!(pruefen(&auftrag(0)).is_err());
        assert!(pruefen(&auftrag(1)).is_ok());
        let mut a = auftrag(1);
        a.hdr = "behalten".into();
        assert!(pruefen(&a).is_err()); // h264 + HDR
        let mut a = auftrag(1);
        a.breite = 1921;
        assert!(pruefen(&a).is_err());
    }

    #[test]
    fn dateinamen() {
        assert_eq!(bereinigter_name("Urlaub"), "Urlaub.mp4");
        assert_eq!(bereinigter_name("a/b:c.mp4"), "a_b_c.mp4");
        assert_eq!(bereinigter_name("  "), "Video.mp4");
    }
}
