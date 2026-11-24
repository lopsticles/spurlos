//! Abdichtung gegen Windows-Reste: keine Absturzabbilder, keine Fehlerberichte,
//! WebView2-Profil ohne Medien-Cache und bei jedem Start frisch.
//!
//! Die systemweiten Teile (Auslagerungsdatei beim Herunterfahren leeren,
//! WER-LocalDumps fuer die exe abschalten) brauchen Adminrechte und stehen in
//! `werkzeuge/haerten.ps1`.

use std::path::Path;

/// Prozessweite Einstellungen, so frueh wie moeglich aufrufen.
pub fn prozess_abdichten() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
        };
        use windows_sys::Win32::System::ErrorReporting::WerAddExcludedApplication;

        // Kein "Programm reagiert nicht mehr"-Dialog, der einen Dump anbietet.
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);

        // Diese exe von der Windows-Fehlerberichterstattung ausnehmen (nur aktueller
        // Benutzer, braucht keine Adminrechte). Bei einem Absturz wird nichts gesammelt.
        if let Ok(exe) = std::env::current_exe() {
            if let Some(name) = exe.file_name() {
                let w: Vec<u16> = name
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                WerAddExcludedApplication(w.as_ptr(), 0);
            }
        }
    }

    // Rust-Paniken: nur eine Zeile auf stderr, kein Backtrace mit Speicherinhalt.
    std::panic::set_hook(Box::new(|info| {
        eprintln!("VideoEditor: interner Fehler: {info}");
    }));
}

/// WebView2-Startargumente. Ueberschreibt Tauris Standard, deshalb sind dessen
/// Werte (msWebOOUI, msPdfOOUI, msSmartScreenProtection) hier mit drin.
pub const WEBVIEW_ARGS: &str = concat!(
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,AutofillServerCommunication,",
    "MediaRouter,OptimizationHints,Translate,SpareRendererForSitePerProcess,",
    // Konto-Anbindung an Windows abschalten. Der Browserprozess fragt sonst ueber den
    // Windows-Kontomanager (WAM, WinHTTP – also am Proxy oder der DNS-Sperre vorbei) Kontodaten
    // bei Microsoft 365 ab (substrate.office.com, 52.97/52.98.x.x).
    "msEdgeOSAccountInfoSubstrate,msEdgeOSAccountInfoManagerCache,msPrimaryOSAccountInfoCache,",
    "msImplicitSignin,msImplicitSignInNetworkRetry,msM365LinksImplicitSignin,msOneAuthWAM,",
    "msForceOneAuthWAM,msEnableProfileMSAAccountSSO,msEnableProfileAADAccountSSO,",
    "msSingleSignOnOSForPrimaryAccountIsShared,msSeamlessWebToBrowserSignIn,",
    "msEnableWebToBrowserSignIn,msEnableAADWebToBrowserSignIn,msQuickAuthToBrowserSignIn,",
    "msSendSSODiagnostics,msAADSSOBrowserHint,msMSASSOBrowserHint,msSSOBrowserHintPhase2 ",
    "--disk-cache-size=1 ",
    "--media-cache-size=1 ",
    "--disable-background-networking ",
    "--disable-component-update ",
    "--disable-domain-reliability ",
    "--disable-sync ",
    "--no-pings ",
    "--disable-breakpad ",
    "--disable-crash-reporter ",
    "--no-default-browser-check ",
    // Netzsperre im Programm selbst (wirkt auch, wenn eine Fremd-Firewall wie Norton
    // die Windows-Firewall-Regeln ersetzt): jede echte Anfrage geht an einen toten
    // Proxy, und kein Hostname laesst sich aufloesen. Die eigenen Schemata
    // (tauri.localhost, media.localhost) faengt WebView2 vorher ab.
    "--proxy-server=http://127.0.0.1:9 ",
    "--host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE localhost , EXCLUDE 127.0.0.1\" ",
    "--autoplay-policy=no-user-gesture-required"
);

/// Das WebView2-Profil enthaelt nichts, was wir behalten muessen (Einstellungen
/// und Projekte liegen in `daten/` und werden von Rust geschrieben). Darum wird
/// es bei jedem Start komplett geloescht – samt Cache und Crashpad-Berichten.
pub fn webview_profil_leeren(profil: &Path) {
    if profil.exists() {
        let _ = std::fs::remove_dir_all(profil);
    }
    let _ = std::fs::create_dir_all(profil);
}

/// Beim Beenden: was sich ohne Sperrkonflikt loeschen laesst, sofort weg.
pub fn webview_profil_aufraeumen(profil: &Path) {
    for teil in ["EBWebView/Crashpad", "EBWebView/Default/Cache", "EBWebView/Default/Code Cache"] {
        let _ = std::fs::remove_dir_all(profil.join(teil));
    }
}
