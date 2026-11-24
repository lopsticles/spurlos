//! Abdichtung gegen Windows-Reste: keine Absturzabbilder, keine Fehlerberichte.
//!
//! Die systemweiten Teile (Auslagerungsdatei beim Herunterfahren leeren,
//! WER-LocalDumps fuer die exe abschalten) brauchen Adminrechte und stehen in
//! `werkzeuge/haerten.ps1`.

use windows::core::HSTRING;
use windows::Win32::System::Diagnostics::Debug::{
    SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
};
use windows::Win32::System::ErrorReporting::WerAddExcludedApplication;

/// Prozessweite Einstellungen, so frueh wie moeglich aufrufen.
pub fn prozess_abdichten() {
    unsafe {
        // Kein "Programm reagiert nicht mehr"-Dialog, der einen Dump anbietet.
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);

        // Diese exe von der Windows-Fehlerberichterstattung ausnehmen (nur aktueller
        // Benutzer, braucht keine Adminrechte). Bei einem Absturz wird nichts gesammelt.
        if let Some(name) = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_owned())) {
            let _ = WerAddExcludedApplication(&HSTRING::from(name.to_string_lossy().as_ref()), false);
        }
    }

    // Rust-Paniken: nur eine Zeile auf stderr, kein Backtrace mit Speicherinhalt.
    std::panic::set_hook(Box::new(|info| {
        eprintln!("VideoEditor: interner Fehler: {info}");
    }));
}
