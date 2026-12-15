//! Ton-Ausgabe ueber WASAPI (in Windows eingebaut), geteilter Modus,
//! 48 kHz float Stereo - Windows wandelt bei Bedarf in das Geraeteformat.
//!
//! Dieser Faden stellt die Wiedergabe-Uhr (Timeline-Zeit): Die Geraeteposition
//! (IAudioClock) sagt, welches Sample gerade aus dem Lautsprecher kommt; eine
//! Liste der geschriebenen Abschnitte ordnet ihm seine Zeit zu.
//!
//! Mischer (Stufe 3): Ton der Hauptspur (Clip unter der Schreibposition) plus
//! alle Ton-Clips, die gerade laufen - jeweils mit Lautstaerke und Blenden.
//! Geschrieben wird in Stuecken, die an jeder Clipgrenze enden. Clips ohne Ton
//! liefern Stille mit Zeitangabe, damit die Uhr lueckenlos weiterlaeuft.
//! Ohne Tongeraet laeuft die Uhr mit der Systemzeit.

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

use crate::dekoder::{sperren, Dekodierer};
use crate::player::Steuer;
use crate::projekt::TonEinst;

const RATE: u64 = 48_000;
/// Vorrat im Geraetepuffer. Klein, damit Pause und Suchen sofort greifen.
const VORRAT: u64 = RATE * 60 / 1000;
/// So weit darf der Tonring neben der erwarteten Stelle liegen (Sekunden)
const SPIEL: f64 = 0.02;
/// So viel Geschriebenes merken (fuer das Zuruecklegen beim Pausieren)
const VERLAUF: u64 = RATE / 4;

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
        for d in sperren(&s.dek).iter().chain(sperren(&s.ton_dek).iter()).flatten() {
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

/// Was eine Quelle zu einem Stueck beigetragen hat (roh, vor Lautstaerke)
struct Beitrag {
    d: Arc<Dekodierer>,
    /// fuehrende Stille (Ton der Quelle beginnt spaeter), in Frames
    luecke: usize,
    roh: Vec<f32>,
    /// Quellzeit des ersten Samples in `roh`
    pts: f64,
}

/// Ein geschriebenes Stueck mit Ton (fuer das Zuruecklegen beim Pausieren)
struct Stueck {
    geraet_start: u64,
    n: usize,
    beitraege: Vec<Beitrag>,
}

/// Schreibt in den Geraetepuffer und fuehrt die Abschnittsliste.
struct Schreiber<'a> {
    ziel: &'a IAudioRenderClient,
    geschrieben: u64,
    abschnitte: VecDeque<Abschnitt>,
    verlauf: VecDeque<Stueck>,
}

impl Schreiber<'_> {
    unsafe fn stille(&mut self, n: usize, pts: Option<f64>, serie: u64) -> Result<()> {
        if n == 0 {
            return Ok(());
        }
        self.ziel.GetBuffer(n as u32)?;
        self.ziel.ReleaseBuffer(n as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
        self.abschnitt(n, pts, serie);
        Ok(())
    }

    unsafe fn ton(&mut self, daten: &[f32], pts: f64, serie: u64) -> Result<()> {
        let n = daten.len() / 2;
        let ziel = std::slice::from_raw_parts_mut(self.ziel.GetBuffer(n as u32)? as *mut f32, n * 2);
        ziel.copy_from_slice(daten);
        self.ziel.ReleaseBuffer(n as u32, 0)?;
        self.abschnitt(n, Some(pts), serie);
        Ok(())
    }

    fn abschnitt(&mut self, n: usize, pts: Option<f64>, serie: u64) {
        self.abschnitte.push_back(Abschnitt { start: self.geschrieben, laenge: n as u64, pts, serie });
        self.geschrieben += n as u64;
    }

    fn merken(&mut self, s: Stueck) {
        self.verlauf.push_back(s);
        while self.verlauf.front().is_some_and(|v| v.geraet_start + (v.n as u64) + VERLAUF < self.geschrieben) {
            self.verlauf.pop_front();
        }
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
            zuruecklegen(s, &mut w, position().0, serie);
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

// ---------------------------------------------------------------- Mischer

/// Eine Quelle in einem Stueck
struct Quelle {
    d: Arc<Dekodierer>,
    /// erwartete Quellzeit am Stueckanfang
    erwartet: f64,
    /// Zeit im Clip am Stueckanfang und Clipdauer (fuer die Blenden)
    im_clip: f64,
    dauer: f64,
    einst: TonEinst,
    /// Uebergang (Stufe 6c): linear ueberblenden ab Zeit im Clip `ab`, `lang` Sekunden;
    /// `rein` = einblenden (naechster Clip), sonst ausblenden. Wie FFmpeg `acrossfade` (tri).
    ue: Option<(f64, f64, bool)>,
}

impl Quelle {
    /// Verstaerkung fuer die Zeit `x` im Clip
    fn faktor(&self, x: f64) -> f32 {
        let mut g = self.einst.faktor(x, self.dauer);
        if let Some((ab, lang, rein)) = self.ue {
            let w = ((x - ab) / lang).clamp(0.0, 1.0) as f32;
            g *= if rein { w } else { 1.0 - w };
        }
        g
    }
}

/// Kann die Quelle `n` Frames ab `erwartet` liefern? Veraltetes wird dabei verworfen.
fn bereit(d: &Dekodierer, erwartet: f64, n: usize) -> bool {
    let mut r = sperren(&d.g.ton);
    loop {
        if r.v.is_empty() {
            return r.ende;
        }
        let abw = r.pts - erwartet;
        if abw < -SPIEL {
            // Ring liegt vor der Stelle: ueberspringen
            let weg = (((-abw) * RATE as f64 / r.tempo).round() as usize).min(r.v.len() / 2);
            r.v.drain(..weg * 2);
            r.pts += weg as f64 * r.tempo / RATE as f64;
            d.g.ton_cv.notify_all();
            continue;
        }
        let luecke = if abw > SPIEL { (abw * RATE as f64 / r.tempo).round() as usize } else { 0 };
        return luecke >= n || r.v.len() / 2 >= n - luecke || r.ende;
    }
}

/// `n` Frames nehmen (vorher `bereit` pruefen): fuehrende Luecke, Ton, Rest Stille.
fn nehmen(d: &Arc<Dekodierer>, erwartet: f64, n: usize) -> Beitrag {
    let mut r = sperren(&d.g.ton);
    let abw = r.pts - erwartet;
    let luecke = if abw > SPIEL { ((abw * RATE as f64 / r.tempo).round() as usize).min(n) } else { 0 };
    let k = (n - luecke).min(r.v.len() / 2);
    let pts = r.pts;
    let roh: Vec<f32> = r.v.drain(..k * 2).collect();
    r.pts += k as f64 * r.tempo / RATE as f64;
    drop(r);
    d.g.ton_cv.notify_all();
    Beitrag { d: d.clone(), luecke, roh, pts }
}

/// Bis zu `frei` Samples ab Timeline-Zeit `cursor` mischen und schreiben.
/// Bricht ab, wenn eine Quelle noch nicht so weit ist (Aussetzer -> Rest wird
/// Stille ohne Zeit, die Uhr wartet).
unsafe fn fuellen(s: &Steuer, w: &mut Schreiber, cursor: &mut f64, frei: &mut usize, serie: u64) -> Result<()> {
    'stuecke: while *frei > 0 && s.serie() == serie {
        let t = *cursor;
        if t >= s.dauer - 1e-6 {
            break; // Ende der Timeline
        }
        // Hinter dem Ende der Hauptspur (andere Spuren reichen weiter): kein Abschnitt
        let k = s.segment_bei(t);

        // Stueck endet an der naechsten Grenze (Abschnitt, Beginn/Ende eines Ton-Clips)
        let mut grenze = k.map_or(s.dauer, |k| s.segmente[k].ende().min(s.dauer));
        // Uebergang: der naechste Clip setzt schon vor dem Ende ein
        if let Some(n) = k.and_then(|k| s.segmente.get(k + 1)).filter(|n| n.ue_dauer() > 0.0 && n.start > t + 1e-9) {
            grenze = grenze.min(n.start);
        }
        for c in &s.tonclips {
            if c.start > t + 1e-9 {
                grenze = grenze.min(c.start);
            } else if c.ende() > t + 1e-9 {
                grenze = grenze.min(c.ende());
            }
        }
        let n = (*frei).min((((grenze - t) * RATE as f64).round() as usize).max(1));
        let (abschnitt_ton, clip_ton) = sperren(&s.ton).clone();

        // Quellen sammeln
        let mut quellen: Vec<Quelle> = Vec::new();
        if let Some(k) = k {
            // Im Uebergang klingen beide Clips: der aktuelle aus, der naechste ein
            let ue = s.ue_bei(k, t);
            let naechster = s.segmente.get(k + 1).filter(|n| n.ue_dauer() > 0.0);
            let mut beteiligt = vec![(k, naechster.map(|n| (n.start - s.segmente[k].start, n.ue_dauer(), false)))];
            if let Some((n, _)) = ue {
                beteiligt.push((n, Some((0.0, s.segmente[n].ue_dauer(), true))));
            }
            for (k, x) in beteiligt {
                let seg = &s.segmente[k];
                let e = abschnitt_ton.get(k).copied().unwrap_or_default();
                if !seg.standbild && !e.stumm {
                    let Some(d) = s.dek(k) else { break 'stuecke };
                    if d.g.fehler.get().is_none() {
                        let Some(i) = d.g.info() else { break 'stuecke }; // Datei wird noch geoeffnet
                        if i.hat_audio {
                            quellen.push(Quelle { erwartet: seg.quelle(t), im_clip: t - seg.start, dauer: seg.ende() - seg.start, einst: e, d, ue: x });
                        }
                    }
                }
            }
        }
        for (j, c) in s.tonclips.iter().enumerate() {
            if !(c.start <= t + 1e-9 && c.ende() > t + 1e-9) {
                continue;
            }
            let e = clip_ton.get(j).copied().unwrap_or_default();
            if e.stumm {
                continue;
            }
            let Some(d) = s.ton_dek(j) else { break 'stuecke };
            if d.g.fehler.get().is_some() {
                continue;
            }
            let Some(i) = d.g.info() else { break 'stuecke };
            if i.hat_audio {
                quellen.push(Quelle { erwartet: c.quelle(t), im_clip: t - c.start, dauer: c.ende() - c.start, einst: e, d, ue: None });
            }
        }

        // Alle bereit? Sonst nichts verbrauchen (sonst laege der Ton versetzt)
        if !quellen.iter().all(|q| bereit(&q.d, q.erwartet, n)) {
            break;
        }

        // Mischen
        let mut mix = vec![0.0f32; n * 2];
        let mut beitraege = Vec::with_capacity(quellen.len());
        for q in &quellen {
            let b = nehmen(&q.d, q.erwartet, n);
            for (f, paar) in b.roh.chunks_exact(2).enumerate() {
                let i = b.luecke + f;
                let g = q.faktor(q.im_clip + i as f64 / RATE as f64);
                mix[i * 2] += paar[0] * g;
                mix[i * 2 + 1] += paar[1] * g;
            }
            beitraege.push(b);
        }
        for x in &mut mix {
            *x = x.clamp(-1.0, 1.0);
        }
        let geraet_start = w.geschrieben;
        w.ton(&mix, t, serie)?;
        w.merken(Stueck { geraet_start, n, beitraege });
        *cursor += n as f64 / RATE as f64;
        *frei -= n;
    }
    Ok(())
}

/// Pause: Was schon im Geraet liegt, laeuft noch ab (<= 60 ms). Den noch nicht
/// gespielten Ton jeder Quelle zurueck in ihren Ring legen, damit es beim
/// Fortsetzen nahtlos weitergeht (neuestes Stueck zuerst).
fn zuruecklegen(s: &Steuer, w: &mut Schreiber, pos: u64, serie: u64) {
    if s.serie() != serie {
        w.verlauf.clear();
        return;
    }
    while let Some(st) = w.verlauf.pop_back() {
        let ende = st.geraet_start + st.n as u64;
        if ende <= pos {
            break; // schon gespielt
        }
        let ab = (pos.max(st.geraet_start) - st.geraet_start) as usize; // erstes ungespieltes Frame im Stueck
        for b in &st.beitraege {
            let von = ab.max(b.luecke) - b.luecke; // in `roh`
            if von * 2 >= b.roh.len() {
                continue;
            }
            let zurueck = &b.roh[von * 2..];
            let mut r = sperren(&b.d.g.ton);
            // nur, wenn der Ring genau hinter diesem Stueck steht
            let roh_ende = b.pts + (b.roh.len() / 2) as f64 * r.tempo / RATE as f64;
            if (r.pts - roh_ende).abs() > 0.002 && !r.v.is_empty() {
                continue;
            }
            for &x in zurueck.iter().rev() {
                r.v.push_front(x);
            }
            r.pts = b.pts + von as f64 * r.tempo / RATE as f64;
        }
    }
    w.verlauf.clear();
}
