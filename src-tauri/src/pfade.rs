//! Portable Ordnerstruktur: alles liegt neben der exe.
//!
//! ```text
//! VideoEditor\
//! ├─ VideoEditor.exe
//! ├─ ffmpeg.exe / ffprobe.exe
//! ├─ webview2\        fester WebView2-Stand (optional)
//! └─ daten\           Projekte (nur Pfade+Zeiten), Einstellungen, WebView2-Profil
//! ```

use std::path::PathBuf;

pub struct Pfade {
    pub programm: PathBuf,
    pub daten: PathBuf,
    pub webview_profil: PathBuf,
    pub webview_fest: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

impl Pfade {
    pub fn ermitteln() -> Self {
        let programm = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let daten = programm.join("daten");
        let webview_profil = daten.join("webview2-profil");
        let webview_fest = Some(programm.join("webview2"))
            .filter(|p| p.join("msedgewebview2.exe").is_file());

        Pfade {
            ffmpeg: werkzeug(&programm, "ffmpeg.exe"),
            ffprobe: werkzeug(&programm, "ffprobe.exe"),
            programm,
            daten,
            webview_profil,
            webview_fest,
        }
    }
}

/// Sucht ffmpeg/ffprobe neben der exe; in Entwicklungs-Builds zusaetzlich in `vendor/`.
fn werkzeug(programm: &std::path::Path, name: &str) -> Option<PathBuf> {
    let neben = programm.join(name);
    if neben.is_file() {
        return Some(neben);
    }
    #[cfg(debug_assertions)]
    {
        let vendor = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../vendor").join(name);
        if vendor.is_file() {
            return Some(vendor);
        }
    }
    None
}
