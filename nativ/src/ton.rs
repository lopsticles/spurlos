//! Ton-Ausgabe ueber WASAPI (in Windows eingebaut), geteilter Modus,
//! 48 kHz float Stereo - Windows wandelt bei Bedarf in das Geraeteformat.
//!
//! Dieser Faden stellt die Wiedergabe-Uhr (Timeline-Zeit): Die Geraeteposition
//! (IAudioClock) sagt, welches Sample gerade aus dem Lautsprecher kommt; eine
//! Liste der geschriebenen Abschnitte ordnet ihm seine Zeit zu.
//!
//! Der Ton wird ueber die Clipgrenzen hinweg gezogen: aus dem Tonring des
//! Dekodierers, zu dem die Schreibposition gerade gehoert. Clips ohne Ton
//! (Standbild, stummes Video) liefern Stille mit Zeitangabe, damit die Uhr
//! lueckenlos weiterlaeuft. Ohne Tongeraet laeuft die Uhr mit der Systemzeit.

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

use crate::dekoder::sperren;
use crate::player::Steuer;

const RATE: u64 = 48_000;
/// Vorrat im Geraetepuffer. Klein, damit Pause und Suchen sofort greifen.
const VORRAT: u64 = RATE * 60 / 1000;
/// So weit darf der Tonring neben der erwarteten Stelle liegen (Sekunden)
const SPIEL: f64 = 0.02;

pub fn ausgabe(s: Arc<Steuer>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = laufen(&s) {
            *sperren(&s.ton_fehler) = Some(format!("Tonausgabe: {}", e.message()));
            ohne_geraet(&s);
        }
        CoUninitialize();
    }
}

/// Kein Tongeraet: Ton verwerfen, Uhr nie auf den Ton warten lassen.
fn ohne_geraet(s: &Steuer) {
    while !s.stopp.load(Acquire) {
        for d in sperren(&s.dek).iter().flatten() {
            sperren(&d.g.ton).v.clear();
            d.g.ton_cv.notify_all();
        }
        sperren(&s.uhr).wartet = false;
        std::thread::sleep(Duration::from_millis(20));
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

/// Geschriebener Abschnitt: ab Geraete-Sample `start`, `laenge` Samples.
/// `pts` = Timeline-Zeit des ersten Samples, None = Stille ohne Zeit (Pause,
/// Aussetzer, hinter dem Ende).
struct Abschnitt {
    start: u64,
    laenge: u64,
    pts: Option<f64>,
    serie: u64,
}

/// Schreibt in den Geraetepuffer und fuehrt die Abschnittsliste.
struct Schreiber<'a> {
    ziel: &'a IAudioRenderClient,
    geschrieben: u64,
    abschnitte: VecDeque<Abschnitt>,
    /// Zuletzt geschriebener Ton (fuer Pause: noch nicht gespielten Rest zuruecklegen)
    verlauf: VecDeque<f32>,
}

impl Schreiber<'_> {
    unsafe fn stille(&mut self, n: usize, pts: Option<f64>, serie: u64) -> Result<()> {
        if n == 0 {
            return Ok(());
        }
        self.ziel.GetBuffer(n as u32)?;
        self.ziel.ReleaseBuffer(n as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
        self.abschnitt(n, pts, serie);
        if pts.is_some() {
            self.verlauf.extend(std::iter::repeat_n(0.0, n * 2));
            self.verlauf_kuerzen();
        }
        Ok(())
    }

    unsafe fn ton(&mut self, quelle: impl Iterator<Item = f32>, n: usize, pts: f64, serie: u64) -> Result<()> {
        let ziel = std::slice::from_raw_parts_mut(self.ziel.GetBuffer(n as u32)? as *mut f32, n * 2);
        for (z, q) in ziel.iter_mut().zip(quelle) {
            *z = q;
            self.verlauf.push_back(q);
        }
        self.ziel.ReleaseBuffer(n as u32, 0)?;
        self.abschnitt(n, Some(pts), serie);
        self.verlauf_kuerzen();
        Ok(())
    }

    fn abschnitt(&mut self, n: usize, pts: Option<f64>, serie: u64) {
        self.abschnitte.push_back(Abschnitt { start: self.geschrieben, laenge: n as u64, pts, serie });
        self.geschrieben += n as u64;
    }

    fn verlauf_kuerzen(&mut self) {
        let zu_viel = self.verlauf.len().saturating_sub(VORRAT as usize * 4);
        self.verlauf.drain(..zu_viel);
    }
}

/// Der Tonstrom laeuft ab dem Oeffnen ununterbrochen und spielt Stille, solange
/// nichts abgespielt wird. Grund: Digitale Ausgaenge (Monitor per HDMI/
/// DisplayPort, S/PDIF, Bluetooth) verschlucken nach jedem Neustart des Stroms
/// den Anfang (~1 s), bis der Empfaenger wieder eingerastet ist.
unsafe fn laufen(s: &Steuer) -> Result<()> {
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
    let render: IAudioRenderClient = client.GetService()?;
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

    let mut w = Schreiber { ziel: &render, geschrieben: 0, abschnitte: VecDeque::new(), verlauf: VecDeque::new() };
    let mut gestartet = false;
    let mut lief = false;
    // Schreibposition (Timeline-Zeit); None = beim naechsten Start von der Uhr nehmen
    let mut cursor: Option<f64> = None;
    let mut cursor_serie = 0u64;

    while !s.stopp.load(Acquire) {
        if gestartet {
            WaitForSingleObject(ereignis.0, 20);
            if s.stopp.load(Acquire) {
                break;
            }
        }
        let serie = s.serie();
        if serie != cursor_serie {
            cursor = None; // gesucht
            cursor_serie = serie;
            w.verlauf.clear();
        }
        let soll = sperren(&s.uhr).laeuft && s.start_frei.load(Acquire);
        if lief && !soll && gestartet {
            if let Some(c) = cursor {
                zuruecklegen(s, &mut w, c, position().0, serie);
            }
            cursor = None;
        }
        lief = soll;
        if soll && cursor.is_none() {
            cursor = Some(sperren(&s.uhr).lesen());
        }

        // Vorrat auffuellen: Ton, wenn abgespielt wird, sonst Stille
        let belegt = client.GetCurrentPadding()? as u64;
        let mut frei = VORRAT.min(puffer).saturating_sub(belegt) as usize;
        if let (true, Some(c)) = (soll, cursor.as_mut()) {
            fuellen(s, &mut w, c, &mut frei, serie)?;
        }
        w.stille(frei, None, serie)?;
        if !gestartet {
            client.Start()?;
            gestartet = true;
        }

        // Was kommt gerade aus dem Lautsprecher? -> Uhr stellen
        let (pos, alter) = position();
        while w.abschnitte.len() > 1 && w.abschnitte[0].start + w.abschnitte[0].laenge <= pos {
            w.abschnitte.pop_front();
        }
        let Some(a) = w.abschnitte.front() else { continue };
        let (Some(pts0), true) = (a.pts, a.serie == serie) else {
            continue; // Stille ohne Zeit / alte Suche: Uhr wartet bzw. laeuft bis zur Grenze
        };
        let grenze = w
            .abschnitte
            .iter()
            .rev()
            .find(|a| a.serie == serie && a.pts.is_some())
            .map_or(pts0, |a| a.pts.unwrap() + a.laenge as f64 / RATE as f64);
        let pts = (pts0 + pos.saturating_sub(a.start).min(a.laenge) as f64 / RATE as f64 + alter).min(grenze);
        let mut u = sperren(&s.uhr);
        if s.serie() == serie && u.laeuft {
            u.stellen(pts);
            u.wartet = false;
            u.grenze = grenze;
        }
    }
    if gestartet {
        let _ = client.Stop();
    }
    Ok(())
}

/// Bis zu `frei` Samples ab Timeline-Zeit `cursor` schreiben, ueber Clipgrenzen hinweg.
/// Bricht ab, wenn der Ton noch nicht da ist (Aussetzer -> Rest wird Stille ohne Zeit).
unsafe fn fuellen(s: &Steuer, w: &mut Schreiber, cursor: &mut f64, frei: &mut usize, serie: u64) -> Result<()> {
    while *frei > 0 && s.serie() == serie {
        let t = *cursor;
        if t >= s.dauer - 1e-6 {
            break; // Ende der Timeline
        }
        let Some(k) = s.segment_bei(t) else { break };
        let seg = &s.segmente[k];
        let bis_ende = (((seg.ende() - t) * RATE as f64).round() as usize).max(1);
        let Some(d) = s.dek(k) else { break };
        let stumm = seg.standbild || d.g.fehler.get().is_some() || d.g.info().is_some_and(|i| !i.hat_audio);
        if stumm {
            let n = (*frei).min(bis_ende);
            w.stille(n, Some(t), serie)?;
            *cursor += n as f64 / RATE as f64;
            *frei -= n;
            continue;
        }
        if d.g.info().is_none() {
            break; // Datei wird noch geoeffnet
        }
        let erwartet = seg.quelle(t);
        let mut r = sperren(&d.g.ton);
        if r.v.is_empty() {
            if !r.ende {
                break; // Aussetzer
            }
            // Ton der Datei ist kuerzer als der Clip: Stille bis zum Clipende
            drop(r);
            let n = (*frei).min(bis_ende);
            w.stille(n, Some(t), serie)?;
            *cursor += n as f64 / RATE as f64;
            *frei -= n;
            continue;
        }
        let abweichung = r.pts - erwartet;
        if abweichung < -SPIEL {
            // Ring liegt vor der Stelle: ueberspringen
            let weg = (((-abweichung) * RATE as f64).round() as usize).min(r.v.len() / 2);
            r.v.drain(..weg * 2);
            r.pts += weg as f64 / RATE as f64;
            d.g.ton_cv.notify_all();
            continue;
        }
        if abweichung > SPIEL {
            // Ton beginnt erst spaeter (z. B. nach dem Suchen): Luecke mit Stille
            drop(r);
            let n = (*frei).min(bis_ende).min(((abweichung * RATE as f64).round() as usize).max(1));
            w.stille(n, Some(t), serie)?;
            *cursor += n as f64 / RATE as f64;
            *frei -= n;
            continue;
        }
        let n = (*frei).min(r.v.len() / 2).min(bis_ende);
        w.ton(r.v.drain(..n * 2), n, t, serie)?;
        r.pts += n as f64 / RATE as f64;
        drop(r);
        d.g.ton_cv.notify_all();
        *cursor += n as f64 / RATE as f64;
        *frei -= n;
    }
    Ok(())
}

/// Pause: Was schon im Geraet liegt, laeuft noch ab (<= 60 ms). Den Ton-Rest
/// zurueck in den Ring des Clips legen, damit es beim Fortsetzen nahtlos weitergeht.
fn zuruecklegen(s: &Steuer, w: &mut Schreiber, cursor: f64, pos: u64, serie: u64) {
    let Some(a) = w.abschnitte.iter().rev().find(|a| a.serie == serie && a.pts.is_some()) else { return };
    let rest = ((a.start + a.laenge).saturating_sub(pos) as usize).min(w.verlauf.len() / 2);
    if rest == 0 {
        return;
    }
    let rest_s = rest as f64 / RATE as f64;
    // Nur innerhalb eines Clips zuruecklegen
    let (Some(k), Some(k0)) = (s.segment_bei(cursor - 1e-6), s.segment_bei(cursor - rest_s)) else { return };
    if k != k0 || s.segmente[k].standbild {
        return;
    }
    let Some(d) = s.dek(k) else { return };
    let mut r = sperren(&d.g.ton);
    if s.serie() == serie {
        for &x in w.verlauf.iter().rev().take(rest * 2) {
            r.v.push_front(x);
        }
        r.pts -= rest_s;
    }
    w.verlauf.clear();
}
