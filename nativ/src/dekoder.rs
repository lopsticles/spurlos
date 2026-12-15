//! Dekodierer: eine geoeffnete Datei mit eigenen Faeden, liest direkt aus dem Original.
//!
//!  - Leser: oeffnet die Datei (im Hintergrund - die Oberflaeche wartet nie),
//!    liest Pakete (komprimiert) in zwei Schlangen, fuehrt Suchen aus
//!  - Bild-Dekoder: GPU (D3D12, D3D11) oder Software -> Bildring im RAM (8 Bilder)
//!  - Ton-Dekoder: -> 48 kHz float Stereo, Tonring im RAM (max. 2 s)
//!
//! Suchen: Jede Suche bekommt eine neue Nummer (`serie`). Alles, was mit einer
//! alten Nummer unterwegs ist, wird verworfen. Bildgenau: ab dem Schluesselbild
//! davor dekodieren, Bilder vor dem Ziel verwerfen. Beim Scrubben nur das erste Bild.
//!
//! Harte Regel: nichts wird geschrieben. Pakete, Bilder, Ton nur im RAM.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::ff::{self, Bild, Empfangen, Gelesen, Paket, Quelle, QuellInfo};

/// Bilder im Ring (inkl. des gerade gezeigten)
const BILDER_MAX: usize = 8;
/// Ton im Ring: 2 s
const TON_MAX: usize = 48_000 * 2 * 2;
/// Pakete: genug, wenn jede Schlange so viele hat ...
const PAKETE_GENUG: usize = 60;
/// ... oder wenn zusammen so viele Bytes warten
const PAKET_BYTES_MAX: usize = 200 << 20;

pub type Weck = Arc<dyn Fn() + Send + Sync>;

pub fn sperren<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Zaehler fuer die Statistik, gemeinsam fuer alle Dekodierer eines Players
#[derive(Default)]
pub struct Zaehler {
    pub dekodiert: AtomicU64,
    pub hw_bilder: AtomicU64,
    pub sw_bilder: AtomicU64,
    pub dekodierfehler: AtomicU64,
    /// Messung (Debug): Zeit fuer das Holen eines Bildes (Dekoder + Zuruecklesen), Mikrosekunden
    pub holen_us: AtomicU64,
    pub holen_max_us: AtomicU64,
    pub holen_n: AtomicU64,
}

// ---------------------------------------------------------------- Schlangen

enum Eintrag {
    Paket(Paket, u64),
    Ende(u64),
}

#[derive(Default)]
struct Schlange {
    v: VecDeque<(Eintrag, usize)>,
    bytes: usize,
}

struct PaketSchlange {
    m: Mutex<Schlange>,
    cv: Condvar,
}

impl PaketSchlange {
    fn neu() -> Self {
        PaketSchlange { m: Mutex::new(Schlange::default()), cv: Condvar::new() }
    }
    fn rein(&self, e: Eintrag, n: usize) {
        let mut s = sperren(&self.m);
        s.bytes += n;
        s.v.push_back((e, n));
        self.cv.notify_all();
    }
    fn leeren(&self) {
        let mut s = sperren(&self.m);
        s.v.clear();
        s.bytes = 0;
    }
    fn laenge(&self) -> (usize, usize) {
        let s = sperren(&self.m);
        (s.v.len(), s.bytes)
    }
}

pub struct RingBild {
    pub bild: Bild,
    pub pts: f64,
    pub dauer: f64,
    pub gezeigt: bool,
}

#[derive(Default)]
pub struct BildRing {
    pub v: VecDeque<RingBild>,
    /// Dekoder hat fuer die aktuelle Serie alle Bilder geliefert
    pub ende: bool,
}

#[derive(Default)]
pub struct TonRing {
    /// Zeit des ersten Samples in `v`
    pub pts: f64,
    /// Quellsekunden je Ausgabesekunde (Tempo des Clips): ein Frame im Ring deckt
    /// `tempo / 48000` s der Quelle ab
    pub tempo: f64,
    pub v: VecDeque<f32>,
    pub ende: bool,
}

#[derive(Clone, Copy)]
struct Suche {
    serie: u64,
    ziel: f64,
    genau: bool,
}


// ---------------------------------------------------------------- Geteilt

/// Welche Stroeme ein Dekodierer liest
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Strom {
    Beide,
    /// Ton-Clips: Bildstrom wird gar nicht gelesen
    NurTon,
    /// Bild-in-Bild (Stufe 5): Tonstrom wird gar nicht gelesen
    NurBild,
}

pub struct DekGeteilt {
    pfad: PathBuf,
    strom: Strom,
    /// Tempo (Stufe 4b): Ton wird mit atempo gestreckt/gestaucht
    tempo: f64,
    quelle: OnceLock<Quelle>,
    info: OnceLock<QuellInfo>,
    /// Datei liess sich nicht oeffnen
    pub fehler: OnceLock<String>,
    offen_m: Mutex<()>,
    offen_cv: Condvar,
    pub serie: AtomicU64,
    pub stopp: AtomicBool,
    suche: Mutex<Suche>,
    /// Neue Suche fuer den Leser
    leser_auftrag: Mutex<Option<(u64, f64)>>,
    leser_cv: Condvar,
    vq: PaketSchlange,
    aq: PaketSchlange,
    pub bilder: Mutex<BildRing>,
    pub bilder_cv: Condvar,
    pub ton: Mutex<TonRing>,
    pub ton_cv: Condvar,
    pub weck: Weck,
    pub z: Arc<Zaehler>,
}

impl DekGeteilt {
    pub fn serie(&self) -> u64 {
        self.serie.load(Acquire)
    }
    fn q(&self) -> &Quelle {
        self.quelle.get().expect("Quelle offen")
    }
    pub fn info(&self) -> Option<&QuellInfo> {
        self.info.get()
    }
    fn aufwecken(&self) {
        self.leser_cv.notify_all();
        self.vq.cv.notify_all();
        self.aq.cv.notify_all();
        self.bilder_cv.notify_all();
        self.ton_cv.notify_all();
        self.offen_cv.notify_all();
    }
    /// Dekoder-Faeden: warten, bis der Leser die Datei geoeffnet hat. false = Stopp/Fehler.
    fn auf_quelle_warten(&self) -> bool {
        let mut m = sperren(&self.offen_m);
        loop {
            if self.stopp.load(Acquire) || self.fehler.get().is_some() {
                return false;
            }
            if self.quelle.get().is_some() {
                return true;
            }
            m = self.offen_cv.wait_timeout(m, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

// ---------------------------------------------------------------- Dekodierer

pub struct Dekodierer {
    pub g: Arc<DekGeteilt>,
    /// Dauer der Datei (aus der Analyse), begrenzt Suchziele
    dauer: f64,
    faeden: Vec<JoinHandle<()>>,
}

impl Dekodierer {
    /// Oeffnet die Datei im Hintergrund und sucht bildgenau auf `ziel`.
    pub fn neu(pfad: PathBuf, dauer: f64, ziel: f64, strom: Strom, tempo: f64, weck: Weck, z: Arc<Zaehler>) -> Dekodierer {
        let ziel = ziel.clamp(0.0, (dauer - 0.001).max(0.0));
        let g = Arc::new(DekGeteilt {
            pfad,
            strom,
            tempo,
            quelle: OnceLock::new(),
            info: OnceLock::new(),
            fehler: OnceLock::new(),
            offen_m: Mutex::new(()),
            offen_cv: Condvar::new(),
            serie: AtomicU64::new(1),
            stopp: AtomicBool::new(false),
            suche: Mutex::new(Suche { serie: 1, ziel, genau: true }),
            leser_auftrag: Mutex::new(Some((1, ziel))),
            leser_cv: Condvar::new(),
            vq: PaketSchlange::neu(),
            aq: PaketSchlange::neu(),
            bilder: Mutex::new(BildRing::default()),
            bilder_cv: Condvar::new(),
            ton: Mutex::new(TonRing { pts: ziel, tempo, ..Default::default() }),
            ton_cv: Condvar::new(),
            weck,
            z,
        });
        let mut faeden = Vec::new();
        let starten = |name: &str, f: fn(Arc<DekGeteilt>), g: &Arc<DekGeteilt>| {
            let g = g.clone();
            std::thread::Builder::new().name(name.into()).spawn(move || f(g)).expect("Faden")
        };
        faeden.push(starten("leser", leser, &g));
        faeden.push(starten("bild", bild_dekoder, &g));
        faeden.push(starten("ton", ton_dekoder, &g));
        Dekodierer { g, dauer, faeden }
    }

    /// Letztes Suchziel (Quellzeit) und ob bildgenau
    pub fn ziel(&self) -> (f64, bool) {
        let s = sperren(&self.g.suche);
        (s.ziel, s.genau)
    }

    /// Steht der Dekodierer noch (bildgenau) auf `q`, d. h. wurde seit der letzten
    /// Suche dorthin nichts verbraucht? Dann ist eine neue Suche unnoetig. Das
    /// letzte Suchziel allein reicht nicht: ein Clip, der gespielt hat, steht weiter.
    pub fn steht_auf(&self, q: f64) -> bool {
        let (ziel, genau) = self.ziel();
        if !genau || (ziel - q.clamp(0.0, (self.dauer - 0.001).max(0.0))).abs() > 1e-9 {
            return false;
        }
        if self.g.strom == Strom::NurTon {
            (sperren(&self.g.ton).pts - ziel).abs() < 0.002
        } else {
            sperren(&self.g.bilder).v.front().is_none_or(|f| f.pts <= ziel + 1e-3)
        }
    }

    pub fn suchen(&self, ziel: f64, genau: bool) {
        let ziel = ziel.clamp(0.0, (self.dauer - 0.001).max(0.0));
        let g = &self.g;
        let serie = g.serie.fetch_add(1, AcqRel) + 1;
        *sperren(&g.suche) = Suche { serie, ziel, genau };
        {
            let mut b = sperren(&g.bilder);
            b.v.clear();
            b.ende = false;
        }
        {
            let mut t = sperren(&g.ton);
            t.v.clear();
            t.ende = false;
            t.pts = ziel;
        }
        *sperren(&g.leser_auftrag) = Some((serie, ziel));
        g.aufwecken();
    }

    pub fn puffer(&self) -> (usize, usize, usize, f64) {
        let (vp, vb) = self.g.vq.laenge();
        let (ap, ab) = self.g.aq.laenge();
        let bilder = sperren(&self.g.bilder).v.len();
        let ton = sperren(&self.g.ton).v.len() as f64 / 96_000.0;
        (vp + ap, vb + ab, bilder, ton)
    }
}

impl Drop for Dekodierer {
    fn drop(&mut self) {
        self.g.stopp.store(true, Release);
        self.g.aufwecken();
        for f in self.faeden.drain(..) {
            let _ = f.join();
        }
    }
}

// ---------------------------------------------------------------- Faeden

fn leser(g: Arc<DekGeteilt>) {
    // Erst mit GPU-Dekodierung, notfalls ohne
    // Nur Ton: kein GPU-Geraet noetig
    let hw = if g.strom == Strom::NurTon { 0 } else { 2 };
    match Quelle::oeffnen(&g.pfad, hw).or_else(|_| Quelle::oeffnen(&g.pfad, 0)) {
        Ok((q, i)) => {
            match g.strom {
                Strom::NurTon => q.nur_ton(),
                Strom::NurBild => q.nur_bild(),
                Strom::Beide => {}
            }
            let _ = g.info.set(i);
            let _ = g.quelle.set(q);
        }
        Err(e) => {
            let _ = g.fehler.set(e);
        }
    }
    {
        let _m = sperren(&g.offen_m);
        g.offen_cv.notify_all();
    }
    (g.weck)();
    let Some(info) = g.info() else { return };
    let (hat_video, hat_audio) = (info.hat_video && g.strom != Strom::NurTon, info.hat_audio && g.strom != Strom::NurBild);
    let mut serie = 0u64;
    let mut ende = false;
    while !g.stopp.load(Acquire) {
        if let Some((s, ziel)) = sperren(&g.leser_auftrag).take() {
            g.vq.leeren();
            g.aq.leeren();
            g.q().suchen(ziel);
            serie = s;
            ende = false;
        }
        let voll = {
            let (vn, vb) = g.vq.laenge();
            let (an, ab) = g.aq.laenge();
            vb + ab > PAKET_BYTES_MAX || ((!hat_video || vn >= PAKETE_GENUG) && (!hat_audio || an >= PAKETE_GENUG))
        };
        if ende || voll {
            let a = sperren(&g.leser_auftrag);
            if a.is_none() && !g.stopp.load(Acquire) {
                let _ = g.leser_cv.wait_timeout(a, Duration::from_millis(50));
            }
            continue;
        }
        match g.q().lesen() {
            Gelesen::Paket { paket, ton, groesse } => {
                if ton { &g.aq } else { &g.vq }.rein(Eintrag::Paket(paket, serie), groesse);
            }
            Gelesen::Ende | Gelesen::Fehler => {
                g.vq.rein(Eintrag::Ende(serie), 0);
                g.aq.rein(Eintrag::Ende(serie), 0);
                ende = true;
            }
        }
    }
}

/// Naechster Eintrag einer Schlange (wartet). None = Stopp.
fn holen(g: &DekGeteilt, q: &PaketSchlange) -> Option<Eintrag> {
    let mut s = sperren(&q.m);
    loop {
        if g.stopp.load(Acquire) {
            return None;
        }
        if let Some((e, n)) = s.v.pop_front() {
            s.bytes -= n;
            drop(s);
            g.leser_cv.notify_all();
            return Some(e);
        }
        s = q.cv.wait_timeout(s, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Gemeinsamer Ablauf beider Dekoder: Serien verfolgen, Pakete senden, Ausgabe abholen.
struct Dekoderlauf {
    serie: u64,
    suche: Suche,
}

impl Dekoderlauf {
    /// Gehoert der Eintrag zur aktuellen Suche? Bei neuer Serie: Dekoder leeren.
    fn pruefen(&mut self, g: &DekGeteilt, serie: u64, zuruecksetzen: impl FnOnce()) -> bool {
        if serie < g.serie() {
            return false; // veraltet
        }
        if serie != self.serie {
            zuruecksetzen();
            self.serie = serie;
            self.suche = *sperren(&g.suche);
        }
        // Inzwischen schon wieder gesucht: Eintrag ist veraltet
        self.suche.serie == serie
    }
}

fn bild_dekoder(g: Arc<DekGeteilt>) {
    if !g.auf_quelle_warten() || !g.info().is_some_and(|i| i.hat_video) || g.strom == Strom::NurTon {
        return;
    }
    let mut lauf = Dekoderlauf { serie: 0, suche: Suche { serie: 0, ziel: 0.0, genau: true } };
    let mut letzte_pts = 0.0;
    while let Some(e) = holen(&g, &g.vq) {
        let (paket, serie) = match e {
            Eintrag::Paket(p, s) => (Some(p), s),
            Eintrag::Ende(s) => (None, s),
        };
        if !lauf.pruefen(&g, serie, || g.q().video_zuruecksetzen()) {
            continue;
        }
        loop {
            let gesendet = g.q().video_senden(paket.as_ref());
            // Alle fertigen Bilder abholen
            loop {
                let bis = lauf.suche.genau.then_some(lauf.suche.ziel);
                let t0 = std::time::Instant::now();
                let erg = g.q().video_empfangen(bis);
                if matches!(erg, Empfangen::Da(_)) {
                    let us = t0.elapsed().as_micros() as u64;
                    g.z.holen_us.fetch_add(us, Relaxed);
                    g.z.holen_max_us.fetch_max(us, Relaxed);
                    g.z.holen_n.fetch_add(1, Relaxed);
                }
                match erg {
                    Empfangen::Weg => continue,
                    Empfangen::Da(b) => {
                        g.z.dekodiert.fetch_add(1, Relaxed);
                        if b.hw != 0 { &g.z.hw_bilder } else { &g.z.sw_bilder }.fetch_add(1, Relaxed);
                        let pts = if b.pts > ff::KEINE_ZEIT { b.pts } else { letzte_pts };
                        let dauer = if b.dauer > 0.0 { b.dauer } else { g.info().map_or(1.0 / 30.0, |i| i.bild_dauer) };
                        letzte_pts = pts + dauer;
                        // Bildgenau: Bilder, die vor dem Ziel enden, verwerfen
                        if lauf.suche.genau && pts + dauer <= lauf.suche.ziel + 1e-4 {
                            continue;
                        }
                        if !bild_ablegen(&g, lauf.serie, RingBild { bild: b, pts, dauer, gezeigt: false }) {
                            break;
                        }
                    }
                    Empfangen::Mehr => break,
                    Empfangen::Ende => {
                        let mut r = sperren(&g.bilder);
                        if g.serie() == lauf.serie {
                            r.ende = true;
                        }
                        drop(r);
                        (g.weck)();
                        break;
                    }
                    Empfangen::Fehler(rc) => {
                        if cfg!(debug_assertions) {
                            eprintln!("Bild empfangen: Fehler {rc}");
                        }
                        g.z.dekodierfehler.fetch_add(1, Relaxed);
                        break;
                    }
                }
                if g.stopp.load(Acquire) {
                    return;
                }
            }
            if g.serie() != lauf.serie {
                break; // inzwischen gesucht
            }
            match gesendet {
                Ok(false) => continue, // Dekoder war voll, Paket nochmal senden
                Err(rc) => {
                    if cfg!(debug_assertions) {
                        eprintln!("Bild senden: Fehler {rc}");
                    }
                    g.z.dekodierfehler.fetch_add(1, Relaxed);
                    break;
                }
                Ok(true) => break,
            }
        }
    }
}

/// Bild in den Ring (wartet, solange er voll ist). false = veraltet/Stopp.
fn bild_ablegen(g: &DekGeteilt, serie: u64, b: RingBild) -> bool {
    let mut r = sperren(&g.bilder);
    loop {
        if g.stopp.load(Acquire) || g.serie() != serie {
            return false;
        }
        if r.v.len() < BILDER_MAX {
            let war_leer = r.v.iter().all(|f| f.gezeigt);
            r.v.push_back(b);
            drop(r);
            if war_leer {
                (g.weck)();
            }
            return true;
        }
        r = g.bilder_cv.wait_timeout(r, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

fn ton_dekoder(g: Arc<DekGeteilt>) {
    if !g.auf_quelle_warten() || !g.info().is_some_and(|i| i.hat_audio) || g.strom == Strom::NurBild {
        return;
    }
    let mut lauf = Dekoderlauf { serie: 0, suche: Suche { serie: 0, ziel: 0.0, genau: true } };
    let mut strecker: Option<Strecker> = None;
    while let Some(e) = holen(&g, &g.aq) {
        let (paket, serie) = match e {
            Eintrag::Paket(p, s) => (Some(p), s),
            Eintrag::Ende(s) => (None, s),
        };
        if !lauf.pruefen(&g, serie, || {
            g.q().audio_zuruecksetzen();
            strecker = None;
        }) {
            continue;
        }
        loop {
            let gesendet = g.q().audio_senden(paket.as_ref());
            loop {
                match g.q().audio_empfangen() {
                    Empfangen::Da(t) => {
                        let ok = if (g.tempo - 1.0).abs() < 1e-6 {
                            ton_ablegen(&g, lauf.serie, lauf.suche.ziel, t)
                        } else {
                            strecken(&g, &lauf, &mut strecker, Some(t))
                        };
                        if !ok {
                            break;
                        }
                    }
                    Empfangen::Mehr => break,
                    Empfangen::Ende => {
                        // Rest aus dem Strecker holen
                        if strecker.is_some() && !strecken(&g, &lauf, &mut strecker, None) {
                            break;
                        }
                        let mut r = sperren(&g.ton);
                        if g.serie() == lauf.serie {
                            r.ende = true;
                        }
                        drop(r);
                        g.ton_cv.notify_all();
                        break;
                    }
                    Empfangen::Fehler(_) | Empfangen::Weg => break,
                }
                if g.stopp.load(Acquire) {
                    return;
                }
            }
            if g.serie() != lauf.serie {
                break;
            }
            match gesendet {
                Ok(false) => continue,
                _ => break,
            }
        }
    }
}

/// Tempo != 1: dekodierten Ton (Quellzeit) durch atempo schicken. Die Zeit der
/// Ausgabe wird gezaehlt: Ausgabe-Frame k entspricht Quellzeit `basis + k * tempo / 48000`.
struct Strecker {
    f: ff::Tempo,
    basis: f64,
    raus: u64,
}

/// `t` = None: Ende, Rest ausgeben. false = veraltet/Stopp.
fn strecken(g: &DekGeteilt, lauf: &Dekoderlauf, s: &mut Option<Strecker>, t: Option<ff::Ton>) -> bool {
    let ziel = lauf.suche.ziel;
    match t {
        Some(t) => {
            let (daten, pts) = vor_ziel_weg(&t, ziel);
            if daten.is_empty() {
                return true;
            }
            if s.is_none() {
                let Some(f) = ff::Tempo::neu(g.tempo) else { return true };
                let basis = if pts > ff::KEINE_ZEIT { pts } else { ziel };
                *s = Some(Strecker { f, basis, raus: 0 });
            }
            if let Some(x) = s.as_mut() {
                x.f.rein(daten);
            }
        }
        None => {
            if let Some(x) = s.as_mut() {
                x.f.ende();
            }
        }
    }
    let Some(x) = s.as_mut() else { return true };
    while let Some(d) = x.f.raus() {
        let pts = x.basis + x.raus as f64 * g.tempo / 48_000.0;
        x.raus += (d.len() / 2) as u64;
        if !ton_ablegen(g, lauf.serie, f64::NEG_INFINITY, ff::Ton { pts, daten: d }) {
            return false;
        }
    }
    true
}

/// Samples vor dem Suchziel abschneiden
fn vor_ziel_weg(t: &ff::Ton, ziel: f64) -> (&[f32], f64) {
    let mut daten = &t.daten[..];
    let mut pts = t.pts;
    if pts > ff::KEINE_ZEIT && pts < ziel {
        let weg = (((ziel - pts) * 48_000.0).round() as usize * 2).min(daten.len());
        daten = &daten[weg..];
        pts = ziel;
    }
    (daten, pts)
}

/// Ton in den Ring; Samples vor dem Suchziel fallen weg.
fn ton_ablegen(g: &DekGeteilt, serie: u64, ziel: f64, t: ff::Ton) -> bool {
    let (daten, pts) = vor_ziel_weg(&t, ziel);
    if daten.is_empty() {
        return true;
    }
    let mut r = sperren(&g.ton);
    loop {
        if g.stopp.load(Acquire) || g.serie() != serie {
            return false;
        }
        if r.v.len() < TON_MAX {
            if r.v.is_empty() && pts > ff::KEINE_ZEIT {
                r.pts = pts;
            }
            r.v.extend(daten.iter().copied());
            drop(r);
            g.ton_cv.notify_all();
            return true;
        }
        r = g.ton_cv.wait_timeout(r, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

