//! VideoEditor – native Oberflaeche.
//!
//! Grundsatz: alles selbst gebaut ausser FFmpeg. Fenster, Zeichnen, Bedien-
//! elemente und Datei-Browser laufen direkt ueber die in Windows eingebauten
//! Schnittstellen (Win32, Direct3D 11, Direct2D, DirectWrite). Kein Netzwerkcode.

// Im Release kein Konsolenfenster.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod dateiwahl;
mod ff;
mod grafik;
mod haertung;
mod medien;
mod dekoder;
mod export;
mod exportdialog;
mod filmstreifen;
mod pfade;
mod projekt;
mod projektdatei;
mod projektdialog;
mod zeitleiste;
mod player;
mod ton;
mod video;
mod wellenform;
mod ui;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

use app::App;
use grafik::{Grafik, R};
use ui::{Eingabe, Taste};

const WM_WECKEN: u32 = WM_APP + 1;
/// Die App hat nach der Frage "Änderungen speichern?" das Beenden freigegeben
const WM_BEENDEN: u32 = WM_APP + 2;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct Fenster {
    hwnd: HWND,
    grafik: Option<Grafik>,
    app: App,
    eingabe: Eingabe,
    dpi: f32,
    groesse: (u32, u32),
    maus_verfolgt: bool,
    /// Zuletzt gesetzter Fenstertitel
    titel: String,
}

thread_local! {
    static FENSTER: RefCell<Option<Fenster>> = const { RefCell::new(None) };
}

fn mit_fenster<T>(f: impl FnOnce(&mut Fenster) -> T) -> Option<T> {
    FENSTER.with(|z| z.try_borrow_mut().ok().and_then(|mut z| z.as_mut().map(f)))
}

impl Fenster {
    fn skala(&self) -> f32 {
        self.dpi / 96.0
    }

    /// Ein Bild zeichnen (verarbeitet dabei die Eingabe dieses Ereignisses).
    fn bild(&mut self) {
        if self.groesse.0 == 0 || self.groesse.1 == 0 {
            self.eingabe.einmalige_zuruecksetzen();
            return;
        }
        if self.grafik.is_none() {
            match Grafik::neu(self.hwnd, self.dpi) {
                Ok(mut g) => {
                    let _ = g.groesse_aendern(self.groesse.0, self.groesse.1, self.dpi);
                    self.grafik = Some(g);
                }
                Err(e) => {
                    eprintln!("VideoEditor: Grafik nicht verfuegbar: {e}");
                    return;
                }
            }
        }
        self.app.abholen();
        let s = self.skala();
        let r = R::neu(0.0, 0.0, self.groesse.0 as f32 / s, self.groesse.1 as f32 / s);
        let g = self.grafik.as_ref().unwrap();
        if g.bereit() {
            self.app.zeichnen(g, &self.eingabe, r);
            let weiter = g.zeigen().is_ok();
            if weiter && self.app.braucht_bilder() {
                // Wiedergabe: naechstes Bild anfordern (Present wartet auf den Bildschirmtakt)
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            if !weiter {
                // Geraet verloren (z. B. Treiber-Neustart): beim naechsten Bild neu anlegen.
                self.grafik = None;
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
            }
        }
        self.eingabe.einmalige_zuruecksetzen();
        // Fenstertitel: Projektname, * = ungespeichert
        let titel = self.app.titel();
        if titel != self.titel {
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &windows::core::HSTRING::from(titel.as_str()));
            }
            self.titel = titel;
        }
        if std::mem::take(&mut self.app.beenden) {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_BEENDEN, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn maus(&mut self, lparam: LPARAM) {
        let x = (lparam.0 & 0xffff) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xffff) as i16 as f32;
        let s = self.skala();
        self.eingabe.maus = (x / s, y / s);
    }

    /// Strg/Umschalt aus der Mausnachricht (MK_CONTROL, MK_SHIFT)
    fn maus_tasten(&mut self, wparam: WPARAM) {
        self.eingabe.strg = wparam.0 & 0x8 != 0;
        self.eingabe.umschalt = wparam.0 & 0x4 != 0;
    }

    fn tasten_lesen(&mut self) {
        unsafe {
            self.eingabe.strg = GetKeyState(VK_CONTROL.0 as i32) < 0;
            self.eingabe.umschalt = GetKeyState(VK_SHIFT.0 as i32) < 0;
        }
    }
}

/// Ein Eingabe-Ereignis: verarbeiten, zeichnen, und ein zweites Bild anfordern,
/// damit Zustandsaenderungen aus diesem Bild sichtbar werden.
fn ereignis(hwnd: HWND, f: impl FnOnce(&mut Fenster)) {
    mit_fenster(|z| {
        f(z);
        z.bild();
    });
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

extern "system" fn fensterproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                mit_fenster(|z| z.bild());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_SIZE => {
                let (w, h) = ((lparam.0 & 0xffff) as u32, ((lparam.0 >> 16) & 0xffff) as u32);
                mit_fenster(|z| {
                    z.groesse = (w, h);
                    let dpi = z.dpi;
                    if let Some(g) = z.grafik.as_mut() {
                        if g.groesse_aendern(w, h, dpi).is_err() {
                            z.grafik = None;
                        }
                    }
                    z.bild();
                });
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wparam.0 & 0xffff) as f32;
                mit_fenster(|z| z.dpi = dpi);
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let s = mit_fenster(|z| z.skala()).unwrap_or(1.0);
                info.ptMinTrackSize = POINT { x: (1024.0 * s) as i32, y: (640.0 * s) as i32 };
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let verfolgen = mit_fenster(|z| !std::mem::replace(&mut z.maus_verfolgt, true)).unwrap_or(false);
                if verfolgen {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut t);
                }
                mit_fenster(|z| {
                    z.maus(lparam);
                    z.bild();
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                ereignis(hwnd, |z| {
                    z.maus_verfolgt = false;
                    // Beim Ziehen (Maus gefangen) bleibt die letzte Position gueltig
                    if !z.eingabe.links_unten {
                        z.eingabe.maus = (-1.0, -1.0);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(hwnd);
                ereignis(hwnd, |z| {
                    z.maus(lparam);
                    z.maus_tasten(wparam);
                    z.eingabe.links_unten = true;
                    z.eingabe.gedrueckt = true;
                    z.eingabe.doppel = msg == WM_LBUTTONDBLCLK;
                    z.eingabe.druck = z.eingabe.maus;
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                ereignis(hwnd, |z| {
                    z.maus(lparam);
                    z.maus_tasten(wparam);
                    z.eingabe.links_unten = false;
                    z.eingabe.losgelassen = true;
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xffff) as i16 as f32 / 120.0;
                let mut p = POINT { x: (lparam.0 & 0xffff) as i16 as i32, y: ((lparam.0 >> 16) & 0xffff) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                ereignis(hwnd, |z| {
                    let s = z.skala();
                    z.eingabe.maus = (p.x as f32 / s, p.y as f32 / s);
                    z.tasten_lesen();
                    z.eingabe.rad = delta;
                });
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wparam.0 as u16;
                let taste = match VIRTUAL_KEY(vk) {
                    VK_ESCAPE => Some(Taste::Esc),
                    VK_RETURN => Some(Taste::Enter),
                    VK_BACK => Some(Taste::Zurueck),
                    VK_UP => Some(Taste::Hoch),
                    VK_DOWN => Some(Taste::Runter),
                    VK_PRIOR => Some(Taste::BildHoch),
                    VK_NEXT => Some(Taste::BildRunter),
                    VK_HOME => Some(Taste::Pos1),
                    VK_END => Some(Taste::Ende),
                    VK_DELETE => Some(Taste::Entf),
                    VK_SPACE => Some(Taste::Leer),
                    VK_LEFT => Some(Taste::Links),
                    VK_RIGHT => Some(Taste::Rechts),
                    VK_ADD | VK_OEM_PLUS => Some(Taste::Plus),
                    VK_SUBTRACT | VK_OEM_MINUS => Some(Taste::Minus),
                    _ if (0x41..=0x5a).contains(&vk) => Some(Taste::Buchstabe(vk as u8 as char)),
                    _ => None,
                };
                if let Some(t) = taste {
                    ereignis(hwnd, |z| {
                        z.tasten_lesen();
                        z.eingabe.taste = Some(t);
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CHAR => {
                // Getippte Zeichen (Texteingabe); Steuerzeichen kommen als Tasten
                if let Some(c) = char::from_u32(wparam.0 as u32).filter(|c| !c.is_control()) {
                    ereignis(hwnd, |z| z.eingabe.zeichen.push(c));
                }
                LRESULT(0)
            }
            WM_DROPFILES => {
                // Pfade kommen vom Betriebssystem = Auswahl durch den Nutzer.
                let hdrop = HDROP(wparam.0 as *mut _);
                let n = DragQueryFileW(hdrop, u32::MAX, None);
                let mut pfade = Vec::new();
                for i in 0..n {
                    let laenge = DragQueryFileW(hdrop, i, None) as usize;
                    let mut puffer = vec![0u16; laenge + 1];
                    DragQueryFileW(hdrop, i, Some(&mut puffer));
                    pfade.push(PathBuf::from(String::from_utf16_lossy(&puffer[..laenge])));
                }
                DragFinish(hdrop);
                ereignis(hwnd, |z| z.app.importieren(pfade));
                LRESULT(0)
            }
            WM_WECKEN => {
                ereignis(hwnd, |_| {});
                LRESULT(0)
            }
            WM_CLOSE => {
                // Ungespeicherte Aenderungen: erst fragen (die App setzt dann `beenden`)
                let darf = mit_fenster(|z| {
                    let d = z.app.schliessen_anfragen();
                    z.bild();
                    d
                })
                .unwrap_or(true);
                if darf {
                    let _ = DestroyWindow(hwnd);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_BEENDEN => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn main() -> Result<()> {
    haertung::prozess_abdichten();
    ff::init();
    let pfade = pfade::Pfade::ermitteln();

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instanz: HINSTANCE = GetModuleHandleW(None)?.into();
        let klasse = w!("VideoEditorFenster");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(fensterproc),
            hInstance: instanz,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: klasse,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let dpi = GetDpiForSystem() as f32;
        let s = dpi / 96.0;
        let mut r = RECT { left: 0, top: 0, right: (1440.0 * s) as i32, bottom: (900.0 * s) as i32 };
        let _ = AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi as u32);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            klasse,
            w!("VideoEditor"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instanz),
            None,
        )?;

        // Dunkle Titelleiste passend zum Design
        let dunkel: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dunkel as *const i32 as *const _, 4);
        DragAcceptFiles(hwnd, true);

        let hwnd_wert = hwnd.0 as isize;
        let weck: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = PostMessageW(Some(HWND(hwnd_wert as *mut _)), WM_WECKEN, WPARAM(0), LPARAM(0));
        });
        let mut app = App::neu(weck, ff::versionen(), pfade.ffmpeg.clone(), pfade.daten.clone());
        test_haken(&mut app);

        let echte_dpi = GetDpiForWindow(hwnd) as f32;
        FENSTER.with(|z| {
            *z.borrow_mut() = Some(Fenster {
                hwnd,
                grafik: None,
                app,
                eingabe: Eingabe::default(),
                dpi: echte_dpi,
                groesse: (0, 0),
                maus_verfolgt: false,
                titel: String::new(),
            })
        });

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut nachricht = MSG::default();
        while GetMessageW(&mut nachricht, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&nachricht);
            DispatchMessageW(&nachricht);
        }
        // Aufraeumen: laufenden Export beenden (unfertige Datei wird geloescht), Player stoppen
        FENSTER.with(|z| drop(z.borrow_mut().take()));
    }
    Ok(())
}

/// Nur fuer automatische Tests im Debug-Build:
/// VIDEOEDITOR_TESTIMPORT = Dateien (durch ';' getrennt) beim Start importieren,
/// VIDEOEDITOR_TESTDATEIWAHL = Datei-Browser in diesem Ordner oeffnen.
fn test_haken(app: &mut App) {
    #[cfg(debug_assertions)]
    {
        if let Ok(liste) = std::env::var("VIDEOEDITOR_TESTIMPORT") {
            app.importieren(liste.split(';').filter(|s| !s.is_empty()).map(PathBuf::from).collect());
        }
        // Gewaehlte Datei sofort abspielen, am Ende Statistik auf stderr
        if std::env::var("VIDEOEDITOR_TESTABSPIELEN").is_ok() {
            app.test_abspielen = true;
        }
        // Alle importierten Medien an die Timeline haengen und die Timeline zeigen
        if std::env::var("VIDEOEDITOR_TESTTIMELINE").is_ok() {
            app.test_timeline = true;
        }
        // Timeline (mit TESTTIMELINE) sofort hierhin exportieren
        if let Ok(z) = std::env::var("VIDEOEDITOR_TESTEXPORT") {
            app.test_export = Some(PathBuf::from(z));
        }
        if let Ok(ordner) = std::env::var("VIDEOEDITOR_TESTDATEIWAHL") {
            app.dateiwahl_oeffnen_in(PathBuf::from(ordner));
        }
        // Automatische Sicherung: in Tests aus (keine Wiederherstellen-Frage), ausser
        // VIDEOEDITOR_TESTSICHERUNG = Takt in Sekunden
        let test = std::env::vars().any(|(k, _)| k.starts_with("VIDEOEDITOR_TEST"));
        match std::env::var("VIDEOEDITOR_TESTSICHERUNG").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(s) => app.test_sicherung(Some(std::time::Duration::from_secs_f64(s))),
            None if test => app.test_sicherung(None),
            None => {}
        }
        // Projektdatei beim Start oeffnen
        if let Ok(p) = std::env::var("VIDEOEDITOR_TESTPROJEKT") {
            app.datei_oeffnen(PathBuf::from(p));
        }
    }
    let _ = app;
}
