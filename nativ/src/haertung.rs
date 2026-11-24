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

    // Nur Debug: harte Abstuerze (Zugriffsverletzung usw.) mit Ort melden. Nicht im
    // Release - einen eigenen Absturz-Abfang (SetUnhandledExceptionFilter) werten
    // Virenscanner als verdaechtig (Norton: "IDP.Helu", 2026-11-24).
    #[cfg(debug_assertions)]
    unsafe {
        use windows::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS};
        unsafe extern "system" fn melden(info: *const EXCEPTION_POINTERS) -> i32 {
            let r = &*(*info).ExceptionRecord;
            let ort = modul_und_versatz(r.ExceptionAddress as usize);
            let text = format!(
                "Fehler {:#010x} in {ort}\nFaden: {}",
                r.ExceptionCode.0 as u32,
                std::thread::current().name().unwrap_or("?")
            );
            eprintln!("ABSTURZ {text}");
            #[cfg(debug_assertions)]
            eprintln!("{}", std::backtrace::Backtrace::force_capture());
            fehler_zeigen(&text);
            1 // EXCEPTION_EXECUTE_HANDLER: Prozess endet
        }
        SetUnhandledExceptionFilter(Some(melden));
    }

    // Rust-Paniken: Meldung mit Ort, kein Backtrace mit Speicherinhalt.
    std::panic::set_hook(Box::new(|info| {
        let text = format!("{info}\nFaden: {}", std::thread::current().name().unwrap_or("?"));
        eprintln!("VideoEditor: interner Fehler: {text}");
        fehler_zeigen(&text);
    }));
}

/// "VideoEditor.exe+0x1234" bzw. "avcodec-63.dll+0x5678" (nur Debug)
#[cfg(debug_assertions)]
fn modul_und_versatz(adresse: usize) -> String {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    unsafe {
        let mut modul = HMODULE::default();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags, PCWSTR(adresse as *const u16), &mut modul).is_err() {
            return format!("{adresse:#x}");
        }
        let mut puffer = [0u16; 260];
        let n = GetModuleFileNameW(Some(modul), &mut puffer) as usize;
        let pfad = String::from_utf16_lossy(&puffer[..n]);
        let name = pfad.rsplit('\\').next().unwrap_or(&pfad).to_string();
        format!("{name}+{:#x}", adresse - modul.0 as usize)
    }
}

/// Meldung im Fenster (auch im Release, das keine Konsole hat)
fn fehler_zeigen(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, MB_TOPMOST};
    let t = HSTRING::from(format!(
        "Der VideoEditor ist auf einen internen Fehler gestoßen und wird beendet.\n\n{text}\n\nBitte diese Meldung weitergeben (es wurde nichts gespeichert)."
    ));
    unsafe {
        MessageBoxW(None, &t, &HSTRING::from("VideoEditor – Fehler"), MB_OK | MB_ICONERROR | MB_TOPMOST);
    }
}
