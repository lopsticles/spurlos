//! Player: spielt eine Datei direkt aus dem Original ab.
//!
//! Faeden je geoeffneter Datei:
//!  - Leser: liest Pakete (komprimiert) in zwei Schlangen, fuehrt Suchen aus
//!  - Bild-Dekoder: d3d11va (sonst Software) -> kleiner Bildring im RAM (8 Bilder)
//!  - Ton-Dekoder: -> 48 kHz float Stereo, Tonring im RAM (max. 2 s)
//!  - Ton-Ausgabe (ton.rs): WASAPI, stellt die Uhr. Die Tonuhr ist die Master-Uhr,
//!    die Bildanzeige (UI-Faden) folgt ihr und verwirft notfalls Bilder (gezaehlt).
//!
//! Suchen: Jede Suche bekommt eine neue Nummer (`serie`). Alles, was mit einer
//! alten Nummer unterwegs ist, wird verworfen. Bildgenau: ab dem Schluesselbild
//! davor dekodieren, Bilder vor dem Ziel verwerfen. Beim Scrubben nur bis zum
//! ersten Bild (Schluesselbild).
//!
//! Harte Regel: nichts wird geschrieben. Pakete, Bilder, Ton nur im RAM.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::ff::{self, Bild, Empfangen, Gelesen, Paket, Quelle, QuellInfo};

/// Bilder im Ring (inkl. des gerade gezeigten)
const BILDER_MAX: usize = 8;
/// Ton im Ring: 2 s
const TON_MAX: usize = 48_000 * 2 * 2;
/// Pakete: genug, wenn jede Schlange so viele hat …
const PAKETE_GENUG: usize = 60;
/// … oder wenn zusammen so viele Bytes warten
const PAKET_BYTES_MAX: usize = 200 << 20;

pub type Weck = Arc<dyn Fn() + Send + Sync>;

fn sperren<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- Uhr

/// Wiedergabe-Uhr. Mit Ton stellt die Ton-Ausgabe sie laufend nach
/// (Geraeteposition), dazwischen laeuft sie mit der Systemzeit weiter.
pub struct Uhr {
    pts: f64,
    seit: Instant,
    pub laeuft: bool,
    /// Warten auf den Ton (nach Start/Suchen): Uhr steht
    pub wartet: bool,
    /// Nicht ueber das Ende des geschriebenen Tons hinauslaufen
    pub grenze: f64,
}

impl Uhr {
    fn neu() -> Uhr {
        Uhr { pts: 0.0, seit: Instant::now(), laeuft: false, wartet: false, grenze: f64::INFINITY }
    }
    pub fn lesen(&self) -> f64 {
        if self.laeuft && !self.wartet {
            (self.pts + self.seit.elapsed().as_secs_f64()).min(self.grenze.max(self.pts))
        } else {
            self.pts
        }
    }
    pub fn stellen(&mut self, pts: f64) {
        self.pts = pts;
        self.seit = Instant::now();
    }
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

pub struct Geteilt {
    quelle: Quelle,
    pub info: QuellInfo,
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
    pub uhr: Mutex<Uhr>,
    /// Erstes Bild nach dem Suchen ist zu sehen -> Ton darf starten
    pub start_frei: AtomicBool,
    /// Ton fuer die aktuelle Serie komplett ausgegeben
    pub ton_fertig: AtomicBool,
    pub ton_fehler: Mutex<Option<String>>,
    pub weck: Weck,
    // Statistik
    pub dekodiert: AtomicU64,
    pub hw_bilder: AtomicU64,
    pub sw_bilder: AtomicU64,
    pub dekodierfehler: AtomicU64,
}

impl Geteilt {
    pub fn serie(&self) -> u64 {
        self.serie.load(Acquire)
    }
    fn aufwecken(&self) {
        self.leser_cv.notify_all();
        self.vq.cv.notify_all();
        self.aq.cv.notify_all();
        self.bilder_cv.notify_all();
        self.ton_cv.notify_all();
    }
}

// ---------------------------------------------------------------- Player

pub struct Statistik {
    pub gezeigt: u64,
    pub verworfen: u64,
    pub av_abstand: f64,
}

pub struct Player {
    pub g: Arc<Geteilt>,
    faeden: Vec<JoinHandle<()>>,
    /// Zuletzt angezeigtes Bild (pts, dauer)
    pub angezeigt: Option<(f64, f64)>,
    /// Nach Bildschritten passt der Ton nicht mehr zur Position
    verschoben: bool,
    /// Scrubben: Wunschposition, solange die letzte Suche noch laeuft
    scrub_wunsch: Option<f64>,
    pub am_ende: bool,
    pub stat: Statistik,
}

impl Player {
    /// `hw_stufe`: 2 = D3D12 (Bild bleibt auf der GPU), 1 = D3D11, 0 = Software
    pub fn oeffnen(pfad: &Path, weck: Weck, hw_stufe: i32) -> Result<Player, String> {
        // Erst mit GPU-Dekodierung, notfalls ohne
        let (quelle, info) = match Quelle::oeffnen(pfad, hw_stufe) {
            Ok(x) => x,
            Err(_) => Quelle::oeffnen(pfad, 0)?,
        };
        let g = Arc::new(Geteilt {
            quelle,
            serie: AtomicU64::new(1),
            stopp: AtomicBool::new(false),
            suche: Mutex::new(Suche { serie: 1, ziel: 0.0, genau: true }),
            leser_auftrag: Mutex::new(Some((1, 0.0))),
            leser_cv: Condvar::new(),
            vq: PaketSchlange::neu(),
            aq: PaketSchlange::neu(),
            bilder: Mutex::new(BildRing::default()),
            bilder_cv: Condvar::new(),
            ton: Mutex::new(TonRing::default()),
            ton_cv: Condvar::new(),
            uhr: Mutex::new(Uhr::neu()),
            start_frei: AtomicBool::new(!info.hat_video),
            ton_fertig: AtomicBool::new(!info.hat_audio),
            ton_fehler: Mutex::new(None),
            weck,
            dekodiert: AtomicU64::new(0),
            hw_bilder: AtomicU64::new(0),
            sw_bilder: AtomicU64::new(0),
            dekodierfehler: AtomicU64::new(0),
            info,
        });
        let mut faeden = Vec::new();
        let starten = |name: &str, f: fn(Arc<Geteilt>), g: &Arc<Geteilt>| {
            let g = g.clone();
            std::thread::Builder::new().name(name.into()).spawn(move || f(g)).expect("Faden")
        };
        faeden.push(starten("leser", leser, &g));
        if g.info.hat_video {
            faeden.push(starten("bild", bild_dekoder, &g));
        }
        if g.info.hat_audio {
            faeden.push(starten("ton", ton_dekoder, &g));
            faeden.push(starten("ausgabe", crate::ton::ausgabe, &g));
        }
        Ok(Player {
            g,
            faeden,
            angezeigt: None,
            verschoben: false,
            scrub_wunsch: None,
            am_ende: false,
            stat: Statistik { gezeigt: 0, verworfen: 0, av_abstand: 0.0 },
        })
    }

    pub fn dauer(&self) -> f64 {
        self.g.info.dauer
    }

    pub fn laeuft(&self) -> bool {
        sperren(&self.g.uhr).laeuft
    }

    /// Aktuelle Position (Uhr bzw. angezeigtes Bild)
    pub fn position(&self) -> f64 {
        let u = sperren(&self.g.uhr);
        if !u.laeuft {
            if let Some((p, _)) = self.angezeigt {
                return p.max(0.0);
            }
        }
        u.lesen().max(0.0)
    }

    pub fn suchen(&mut self, ziel: f64, genau: bool) {
        let ziel = ziel.clamp(0.0, (self.dauer() - 0.001).max(0.0));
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
        g.start_frei.store(!g.info.hat_video, Release);
        g.ton_fertig.store(!g.info.hat_audio, Release);
        {
            let mut u = sperren(&g.uhr);
            u.stellen(ziel);
            u.wartet = g.info.hat_audio;
            u.grenze = f64::INFINITY;
        }
        *sperren(&g.leser_auftrag) = Some((serie, ziel));
        g.aufwecken();
        self.verschoben = false;
        self.am_ende = false;
    }

    /// Beim Ziehen am Regler: nur Schluesselbilder, hoechstens eine Suche zugleich.
    pub fn scrubben(&mut self, ziel: f64) {
        if self.g.start_frei.load(Acquire) || !self.g.info.hat_video {
            self.suchen(ziel, false);
        } else {
            self.scrub_wunsch = Some(ziel);
        }
    }

    pub fn abspielen(&mut self) {
        if self.g.info.hat_video && self.g.info.dauer <= 0.05 {
            return; // Standbild
        }
        if self.am_ende {
            self.suchen(0.0, true);
        } else if self.verschoben {
            let p = self.angezeigt.map_or(0.0, |a| a.0);
            self.suchen(p, true);
        }
        let mut u = sperren(&self.g.uhr);
        if !u.laeuft {
            let p = if self.g.info.hat_video { self.angezeigt.map_or(u.lesen(), |a| a.0) } else { u.lesen() };
            u.stellen(p.max(0.0));
            u.wartet = self.g.info.hat_audio && !self.g.ton_fertig.load(Acquire);
            u.laeuft = true;
        }
        drop(u);
        self.g.ton_cv.notify_all();
    }

    pub fn pause(&mut self) {
        let mut u = sperren(&self.g.uhr);
        if u.laeuft {
            let p = u.lesen();
            u.stellen(p);
            u.laeuft = false;
        }
        drop(u);
        self.g.ton_cv.notify_all();
    }

    pub fn umschalten(&mut self) {
        if self.laeuft() {
            self.pause()
        } else {
            self.abspielen()
        }
    }

    /// Ein Bild vor (nur angehalten)
    pub fn schritt_vor(&mut self) {
        self.pause();
        let mut b = sperren(&self.g.bilder);
        if b.v.len() >= 2 && b.v[0].gezeigt {
            b.v.pop_front();
            self.verschoben = true;
            self.g.bilder_cv.notify_all();
        }
    }

    /// Ein Bild zurueck: bildgenau auf das vorige Bild suchen
    pub fn schritt_zurueck(&mut self) {
        self.pause();
        if let Some((p, d)) = self.angezeigt {
            if p > 0.0005 {
                self.suchen((p - d * 0.5).max(0.0), true);
            }
        }
    }

    /// Vor jedem Bild (UI-Faden): faelliges Bild bestimmen. `hochladen` bekommt
    /// das Bild, wenn ein neues angezeigt werden soll. `toleranz` = halbes
    /// Bildschirm-Intervall. Liefert true, wenn laufend neu gezeichnet werden muss.
    pub fn bild_waehlen(&mut self, toleranz: f64, hochladen: impl FnOnce(&Bild)) -> bool {
        let g = self.g.clone();
        let (laeuft, t) = {
            let u = sperren(&g.uhr);
            (u.laeuft && !u.wartet, u.lesen())
        };
        let mut neu = None;
        let mut ende_erreicht = false;
        {
            let mut b = sperren(&g.bilder);
            if laeuft {
                while b.v.len() >= 2 && b.v[1].pts <= t + toleranz {
                    if let Some(alt) = b.v.pop_front() {
                        if !alt.gezeigt {
                            self.stat.verworfen += 1;
                        }
                    }
                    g.bilder_cv.notify_all();
                }
            }
            if let Some(f) = b.v.front_mut() {
                if !f.gezeigt && (!laeuft || f.pts <= t + toleranz) {
                    hochladen(&f.bild);
                    f.gezeigt = true;
                    self.stat.gezeigt += 1;
                    self.stat.av_abstand = if laeuft { f.pts - t } else { 0.0 };
                    neu = Some((f.pts, f.dauer));
                }
            }
            if laeuft && b.ende && b.v.len() <= 1 {
                let letzt = b.v.front().map_or(0.0, |f| f.pts + f.dauer);
                ende_erreicht = t >= letzt - toleranz;
            }
        }
        if let Some(a) = neu {
            self.angezeigt = Some(a);
            if !g.start_frei.swap(true, AcqRel) {
                g.ton_cv.notify_all();
                if let Some(w) = self.scrub_wunsch.take() {
                    self.suchen(w, false);
                }
            }
        }
        if !g.info.hat_video && laeuft && g.ton_fertig.load(Acquire) {
            ende_erreicht = true;
        }
        if ende_erreicht && g.ton_fertig.load(Acquire) {
            self.pause();
            self.am_ende = true;
        }
        self.laeuft() || self.scrub_wunsch.is_some()
    }

    pub fn puffer(&self) -> (usize, usize, usize, f64) {
        let (vp, vb) = self.g.vq.laenge();
        let (ap, ab) = self.g.aq.laenge();
        let bilder = sperren(&self.g.bilder).v.len();
        let ton = sperren(&self.g.ton).v.len() as f64 / 96_000.0;
        (vp + ap, vb + ab, bilder, ton)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.g.stopp.store(true, Release);
        self.g.aufwecken();
        for f in self.faeden.drain(..) {
            let _ = f.join();
        }
    }
}

// ---------------------------------------------------------------- Faeden

fn leser(g: Arc<Geteilt>) {
    let mut serie = 0u64;
    let mut ende = false;
    while !g.stopp.load(Acquire) {
        if let Some((s, ziel)) = sperren(&g.leser_auftrag).take() {
            g.vq.leeren();
            g.aq.leeren();
            g.quelle.suchen(ziel);
            serie = s;
            ende = false;
        }
        let voll = {
            let (vn, vb) = g.vq.laenge();
            let (an, ab) = g.aq.laenge();
            vb + ab > PAKET_BYTES_MAX
                || ((!g.info.hat_video || vn >= PAKETE_GENUG) && (!g.info.hat_audio || an >= PAKETE_GENUG))
        };
        if ende || voll {
            let a = sperren(&g.leser_auftrag);
            if a.is_none() && !g.stopp.load(Acquire) {
                let _ = g.leser_cv.wait_timeout(a, Duration::from_millis(50));
            }
            continue;
        }
        match g.quelle.lesen() {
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
fn holen(g: &Geteilt, q: &PaketSchlange) -> Option<Eintrag> {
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
    fn pruefen(&mut self, g: &Geteilt, serie: u64, zuruecksetzen: impl FnOnce()) -> bool {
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

fn bild_dekoder(g: Arc<Geteilt>) {
    let mut lauf = Dekoderlauf { serie: 0, suche: Suche { serie: 0, ziel: 0.0, genau: true } };
    let mut letzte_pts = 0.0;
    while let Some(e) = holen(&g, &g.vq) {
        let (paket, serie) = match e {
            Eintrag::Paket(p, s) => (Some(p), s),
            Eintrag::Ende(s) => (None, s),
        };
        if !lauf.pruefen(&g, serie, || g.quelle.video_zuruecksetzen()) {
            continue;
        }
        loop {
            let gesendet = g.quelle.video_senden(paket.as_ref());
            // Alle fertigen Bilder abholen
            loop {
                let bis = lauf.suche.genau.then_some(lauf.suche.ziel);
                match g.quelle.video_empfangen(bis) {
                    Empfangen::Weg => continue,
                    Empfangen::Da(b) => {
                        g.dekodiert.fetch_add(1, Relaxed);
                        if b.hw != 0 { &g.hw_bilder } else { &g.sw_bilder }.fetch_add(1, Relaxed);
                        let pts = if b.pts > ff::KEINE_ZEIT { b.pts } else { letzte_pts };
                        let dauer = if b.dauer > 0.0 { b.dauer } else { g.info.bild_dauer };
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
                        g.dekodierfehler.fetch_add(1, Relaxed);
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
                    g.dekodierfehler.fetch_add(1, Relaxed);
                    break;
                }
                Ok(true) => break,
            }
        }
    }
}

/// Bild in den Ring (wartet, solange er voll ist). false = veraltet/Stopp.
fn bild_ablegen(g: &Geteilt, serie: u64, b: RingBild) -> bool {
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

fn ton_dekoder(g: Arc<Geteilt>) {
    let mut lauf = Dekoderlauf { serie: 0, suche: Suche { serie: 0, ziel: 0.0, genau: true } };
    while let Some(e) = holen(&g, &g.aq) {
        let (paket, serie) = match e {
            Eintrag::Paket(p, s) => (Some(p), s),
            Eintrag::Ende(s) => (None, s),
        };
        if !lauf.pruefen(&g, serie, || g.quelle.audio_zuruecksetzen()) {
            continue;
        }
        loop {
            let gesendet = g.quelle.audio_senden(paket.as_ref());
            loop {
                match g.quelle.audio_empfangen() {
                    Empfangen::Da(t) => {
                        if !ton_ablegen(&g, lauf.serie, lauf.suche.ziel, t) {
                            break;
                        }
                    }
                    Empfangen::Mehr => break,
                    Empfangen::Ende => {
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

/// Ton in den Ring; Samples vor dem Suchziel fallen weg.
fn ton_ablegen(g: &Geteilt, serie: u64, ziel: f64, t: ff::Ton) -> bool {
    let mut daten = &t.daten[..];
    let mut pts = t.pts;
    if pts > ff::KEINE_ZEIT && pts < ziel {
        let weg = (((ziel - pts) * 48_000.0).round() as usize * 2).min(daten.len());
        daten = &daten[weg..];
        pts = ziel;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uhr_steht_laeuft_und_haelt_an_der_grenze() {
        let mut u = Uhr::neu();
        u.stellen(5.0);
        assert_eq!(u.lesen(), 5.0); // angehalten
        u.laeuft = true;
        u.wartet = true;
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(u.lesen(), 5.0); // wartet auf den Ton
        u.wartet = false;
        u.grenze = 5.01;
        std::thread::sleep(Duration::from_millis(30));
        assert!((u.lesen() - 5.01).abs() < 1e-9); // nicht ueber den geschriebenen Ton hinaus
        u.grenze = f64::INFINITY;
        assert!(u.lesen() > 5.02);
    }
}
