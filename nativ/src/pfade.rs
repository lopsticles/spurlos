//! Portable Ordnerstruktur: alles liegt neben der exe.
//!
//! ```text
//! VideoEditor\
//! ├─ VideoEditor.exe
//! ├─ ffmpeg.exe              (Export, N4)
//! ├─ avcodec-*.dll, …        FFmpeg
//! └─ daten\                  Projekte (nur Pfade+Zeiten), Einstellungen
//! ```

use std::path::PathBuf;

pub struct Pfade {
    #[allow(dead_code)]
    pub programm: PathBuf,
    #[allow(dead_code)]
    pub daten: PathBuf,
    pub ffmpeg: Option<PathBuf>,
}

impl Pfade {
    pub fn ermitteln() -> Self {
        let programm = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        Pfade {
            daten: programm.join("daten"),
            ffmpeg: Some(programm.join("ffmpeg.exe")).filter(|p| p.is_file()),
            programm,
        }
    }
}
