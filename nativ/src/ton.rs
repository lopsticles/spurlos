//! Ton-Ausgabe ueber WASAPI (in Windows eingebaut), geteilter Modus,
//! 48 kHz float Stereo – Windows wandelt bei Bedarf in das Geraeteformat.
//!
//! Dieser Faden stellt die Wiedergabe-Uhr: Die Geraeteposition (IAudioClock)
//! sagt, welches Sample gerade aus dem Lautsprecher kommt; eine Liste der
//! geschriebenen Abschnitte ordnet ihm seine Zeit im Video zu.
//! Ohne Tongeraet laeuft die Uhr mit der Systemzeit (Ton wird verworfen).

use std::collections::VecDeque;
use std::sync::atomic::Ordering::*;
use std::sync::Arc;
use std::time::Duration;

use windows::core::Result;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::player::Geteilt;

const RATE: u64 = 48_000;

pub fn ausgabe(g: Arc<Geteilt>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = laufen(&g) {
            *g.ton_fehler.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Tonausgabe: {}", e.message()));
            ohne_geraet(&g);
        }
        CoUninitialize();
    }
}

/// Kein Tongeraet: Ton verwerfen, Uhr nie auf den Ton warten lassen.
fn ohne_geraet(g: &Geteilt) {
    while !g.stopp.load(Acquire) {
        {
            let mut t = g.ton.lock().unwrap_or_else(|e| e.into_inner());
            t.v.clear();
        }
        g.ton_fertig.store(true, Release);
        g.uhr.lock().unwrap_or_else(|e| e.into_inner()).wartet = false;
        g.ton_cv.notify_all();
        let t = g.ton.lock().unwrap_or_else(|e| e.into_inner());
        let _ = g.ton_cv.wait_timeout(t, Duration::from_millis(20));
    }
}

struct Ereignis(HANDLE);
impl Drop for Ereignis {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Vorrat im Geraetepuffer. Klein, damit Pause und Suchen sofort greifen.
const VORRAT: u64 = RATE * 60 / 1000;

/// Geschriebener Abschnitt: ab Geraete-Sample `start`, `laenge` Samples.
/// `pts` = Videozeit des ersten Samples, None = Stille.
struct Abschnitt {
    start: u64,
    laenge: u64,
    pts: Option<f64>,
    serie: u64,
}

/// Der Tonstrom laeuft ab dem Oeffnen der Datei ununterbrochen und spielt Stille,
/// solange nichts abgespielt wird. Grund: Digitale Ausgaenge (Monitor per HDMI/
/// DisplayPort, S/PDIF, Bluetooth) verschlucken nach jedem Neustart des Stroms
/// den Anfang (~1 s), bis der Empfaenger wieder eingerastet ist.
unsafe fn laufen(g: &Geteilt) -> Result<()> {
    let geraete: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let geraet = geraete.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient = geraet.Activate(CLSCTX_ALL, None)?;
    let format = WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: 2,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        1_000_000, // 100 ms Puffer
        0,
        &format,
        None,
    )?;
    let ereignis = Ereignis(CreateEventW(None, false, false, None)?);
    client.SetEventHandle(ereignis.0)?;
    let puffer = client.GetBufferSize()? as u64;
    let schreiber: IAudioRenderClient = client.GetService()?;
    let geraeteuhr: IAudioClock = client.GetService()?;
    let frequenz = geraeteuhr.GetFrequency()?.max(1);
    let mut qpc_frequenz = 0i64;
    let _ = QueryPerformanceFrequency(&mut qpc_frequenz);

    let position = || -> (u64, f64) {
        let (mut pos, mut qpc) = (0u64, 0u64);
        if geraeteuhr.GetPosition(&mut pos, Some(&mut qpc)).is_err() {
            return (0, 0.0);
        }
        // Wie alt ist die Angabe? (qpc in 100 ns)
        let mut jetzt = 0i64;
        let _ = QueryPerformanceCounter(&mut jetzt);
        let jetzt_100ns = (jetzt as i128 * 10_000_000 / qpc_frequenz.max(1) as i128) as i64;
        let alter = ((jetzt_100ns - qpc as i64).max(0) as f64 / 1e7).min(0.05);
        ((pos as u128 * RATE as u128 / frequenz as u128) as u64, alter)
    };

    let mut geschrieben = 0u64;
    let mut abschnitte: VecDeque<Abschnitt> = VecDeque::new();
    let mut gestartet = false;
    // Zuletzt geschriebener Ton (fuer Pause: noch nicht gespielten Rest zuruecklegen)
    let mut verlauf: VecDeque<f32> = VecDeque::new();
    let mut lief = false;

    while !g.stopp.load(Acquire) {
        if gestartet {
            WaitForSingleObject(ereignis.0, 20);
            if g.stopp.load(Acquire) {
                break;
            }
        }
        let serie = g.serie();
        let soll = g.uhr.lock().unwrap_or_else(|e| e.into_inner()).laeuft && g.start_frei.load(Acquire);
        if abschnitte.back().is_some_and(|a| a.serie != serie) {
            verlauf.clear(); // gesucht: alter Ton zaehlt nicht mehr
        }
        if lief && !soll && gestartet {
            // Pause: Was schon im Geraet liegt, laeuft noch ab (<= 60 ms). Diesen Rest
            // in den Ring zuruecklegen, damit es beim Fortsetzen nahtlos weitergeht.
            let (pos, _) = position();
            if let Some(a) = abschnitte.iter().rev().find(|a| a.serie == serie && a.pts.is_some()) {
                let rest = ((a.start + a.laenge).saturating_sub(pos) as usize).min(verlauf.len() / 2);
                let mut r = g.ton.lock().unwrap_or_else(|e| e.into_inner());
                if rest > 0 && g.serie() == serie {
                    for &s in verlauf.iter().rev().take(rest * 2) {
                        r.v.push_front(s);
                    }
                    r.pts -= rest as f64 / RATE as f64;
                }
            }
            verlauf.clear();
        }
        lief = soll;

        // Vorrat auffuellen: Ton, wenn abgespielt wird, sonst Stille
        let belegt = client.GetCurrentPadding()? as u64;
        let mut frei = VORRAT.min(puffer).saturating_sub(belegt) as usize;
        let ende;
        {
            let mut r = g.ton.lock().unwrap_or_else(|e| e.into_inner());
            if soll && frei > 0 && g.serie() == serie {
                let n = frei.min(r.v.len() / 2);
                if n > 0 {
                    let ziel = std::slice::from_raw_parts_mut(schreiber.GetBuffer(n as u32)? as *mut f32, n * 2);
                    for (z, q) in ziel.iter_mut().zip(r.v.drain(..n * 2)) {
                        *z = q;
                        verlauf.push_back(q);
                    }
                    let zu_viel = verlauf.len().saturating_sub(VORRAT as usize * 4);
                    verlauf.drain(..zu_viel);
                    schreiber.ReleaseBuffer(n as u32, 0)?;
                    abschnitte.push_back(Abschnitt { start: geschrieben, laenge: n as u64, pts: Some(r.pts), serie });
                    geschrieben += n as u64;
                    r.pts += n as f64 / RATE as f64;
                    frei -= n;
                }
            }
            ende = r.ende && r.v.is_empty();
        }
        g.ton_cv.notify_all();
        if frei > 0 {
            // Stille (bei Pause, vor dem Start, oder wenn der Dekoder nicht nachkommt)
            schreiber.GetBuffer(frei as u32)?;
            schreiber.ReleaseBuffer(frei as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            abschnitte.push_back(Abschnitt { start: geschrieben, laenge: frei as u64, pts: None, serie });
            geschrieben += frei as u64;
        }
        if !gestartet {
            client.Start()?;
            gestartet = true;
        }

        // Was kommt gerade aus dem Lautsprecher?
        let (pos, alter) = position();
        while abschnitte.len() > 1 && abschnitte[0].start + abschnitte[0].laenge <= pos {
            abschnitte.pop_front();
        }
        // Ende des geschriebenen Tons der aktuellen Suche
        let letzt = abschnitte
            .iter()
            .rev()
            .find(|a| a.serie == serie && a.pts.is_some())
            .map(|a| (a.pts.unwrap() + a.laenge as f64 / RATE as f64, a.start + a.laenge));
        if ende && letzt.is_none_or(|(_, bis)| pos >= bis) {
            // Ton ist ganz gespielt (oder es gab keinen): Uhr laeuft frei weiter
            if !g.ton_fertig.swap(true, AcqRel) {
                g.uhr.lock().unwrap_or_else(|e| e.into_inner()).wartet = false;
            }
            continue;
        }
        let Some(a) = abschnitte.front() else { continue };
        let (Some(pts0), true) = (a.pts, a.serie == serie) else {
            continue; // Stille oder alte Suche: Uhr wartet bzw. laeuft bis zur Grenze
        };
        let (grenze, _) = letzt.unwrap_or((pts0, 0));
        let pts = (pts0 + pos.saturating_sub(a.start).min(a.laenge) as f64 / RATE as f64 + alter).min(grenze);
        let mut u = g.uhr.lock().unwrap_or_else(|e| e.into_inner());
        if g.serie() == serie && u.laeuft {
            u.stellen(pts);
            u.wartet = false;
            u.grenze = if ende { f64::INFINITY } else { grenze };
        }
    }
    if gestartet {
        let _ = client.Stop();
    }
    Ok(())
}
