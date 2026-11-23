// Im Release kein Konsolenfenster.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod export;
mod haertung;
mod medien;
mod pfade;

use medien::{Freigaben, MedienInfo};
use pfade::Pfade;
use serde::Serialize;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub struct Zustand {
    pfade: Pfade,
    freigaben: Freigaben,
}

const ENDUNGEN: &[&str] = &[
    "mp4", "m4v", "mov", "3gp", "mkv", "webm", "mp3", "m4a", "aac", "wav", "ogg", "opus", "flac",
    "jpg", "jpeg", "png", "webp",
];

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ImportErgebnis {
    medien: Vec<MedienInfo>,
    fehler: Vec<String>,
    /// Nur Debug-Test: nach dem Import automatisch exportieren.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    test_export: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: &'static str,
    ffmpeg: bool,
    webview_fest: bool,
    programm_ordner: String,
}

/// Oeffnet den Dateidialog auf der Rust-Seite. Nur hier ausgewaehlte Dateien
/// werden freigegeben – die Oberflaeche kann keine beliebigen Pfade anfordern.
#[tauri::command]
async fn import_files(app: AppHandle) -> Result<ImportErgebnis, String> {
    use tauri_plugin_dialog::DialogExt;
    let auswahl = app
        .dialog()
        .file()
        .set_title("Medien importieren")
        .add_filter("Video, Ton, Bild", ENDUNGEN)
        .blocking_pick_files();
    let pfade: Vec<PathBuf> = auswahl
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .collect();
    Ok(importieren(&app, pfade).await)
}

/// Nur fuer automatische Tests im Debug-Build: Dateien aus VIDEOEDITOR_TESTIMPORT
/// (durch ';' getrennt) beim Start importieren. Im Release-Build immer leer.
#[tauri::command]
async fn test_import(app: AppHandle) -> ImportErgebnis {
    #[cfg(debug_assertions)]
    if let Ok(liste) = std::env::var("VIDEOEDITOR_TESTIMPORT") {
        let pfade = liste.split(';').filter(|s| !s.is_empty()).map(PathBuf::from).collect();
        let mut erg = importieren(&app, pfade).await;
        erg.test_export = std::env::var("VIDEOEDITOR_TESTEXPORT").is_ok();
        return erg;
    }
    let _ = app;
    ImportErgebnis { medien: vec![], fehler: vec![], test_export: false }
}

#[tauri::command]
fn app_info(z: State<'_, Zustand>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        ffmpeg: z.pfade.ffmpeg.is_some() && z.pfade.ffprobe.is_some(),
        webview_fest: z.pfade.webview_fest.is_some(),
        programm_ordner: z.pfade.programm.to_string_lossy().into_owned(),
    }
}

async fn importieren(app: &AppHandle, pfade: Vec<PathBuf>) -> ImportErgebnis {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let z = app.state::<Zustand>();
        let mut erg = ImportErgebnis { medien: vec![], fehler: vec![], test_export: false };
        let Some(ffprobe) = z.pfade.ffprobe.clone() else {
            erg.fehler.push("ffprobe.exe fehlt im Programmordner".into());
            return erg;
        };
        for p in pfade {
            if !p.is_file() {
                continue;
            }
            let id = z.freigaben.freigeben(&p);
            match medien::analysieren(&ffprobe, &p, id) {
                Ok(info) => {
                    z.freigaben.merken(&info);
                    erg.medien.push(info)
                }
                Err(e) => erg.fehler.push(format!(
                    "{}: {e}",
                    p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
                )),
            }
        }
        erg
    })
    .await
    .unwrap_or(ImportErgebnis { medien: vec![], fehler: vec!["Import abgebrochen".into()], test_export: false })
}

fn navigation_erlaubt(url: &tauri::Url) -> bool {
    match (url.scheme(), url.host_str()) {
        ("tauri", _) => true,
        ("http" | "https", Some("tauri.localhost")) => true,
        #[cfg(debug_assertions)]
        ("http", Some("127.0.0.1")) => url.port() == Some(1420),
        _ => false,
    }
}

fn main() {
    haertung::prozess_abdichten();

    let pfade = Pfade::ermitteln();
    let _ = std::fs::create_dir_all(&pfade.daten);
    haertung::webview_profil_leeren(&pfade.webview_profil);
    if let Some(fest) = &pfade.webview_fest {
        // Fester WebView2-Stand aus dem Programmordner statt der installierten Laufzeit.
        std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", fest);
    }
    let profil = pfade.webview_profil.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Zustand { pfade, freigaben: Freigaben::default() })
        .manage(export::ExportZustand::default())
        .register_asynchronous_uri_scheme_protocol("media", |ctx, anfrage, antwort| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let z = app.state::<Zustand>();
                antwort.respond(medien::protokoll_antwort(&z.freigaben, &anfrage));
            });
        })
        .invoke_handler(tauri::generate_handler![
            import_files,
            app_info,
            test_import,
            export::export_starten,
            export::export_abbrechen
        ])
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("VideoEditor")
                .inner_size(1440.0, 900.0)
                .min_inner_size(1024.0, 640.0)
                .data_directory(profil)
                .additional_browser_args(haertung::WEBVIEW_ARGS)
                .on_navigation(navigation_erlaubt)
                .build()?;
            Ok(())
        })
        .on_window_event(|fenster, ereignis| {
            // Dateien per Drag & Drop: die Pfade kommen vom Betriebssystem, also
            // ebenfalls eine Auswahl durch den Nutzer.
            if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = ereignis {
                let app = fenster.app_handle().clone();
                let pfade = paths.clone();
                tauri::async_runtime::spawn(async move {
                    let erg = importieren(&app, pfade).await;
                    let _ = app.emit("medien-importiert", erg);
                });
            }
        })
        .build(tauri::generate_context!())
        .expect("VideoEditor konnte nicht starten");

    app.run(|app, ereignis| {
        if let RunEvent::Exit = ereignis {
            // Laufender Export: abbrechen und die unfertige Datei loeschen.
            export::abbrechen(app, true);
            let z = app.state::<Zustand>();
            haertung::webview_profil_aufraeumen(&z.pfade.webview_profil);
        }
    });
}
