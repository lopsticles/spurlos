//! Player: spielt eine Folge von Abschnitten ab – die Clips der Timeline oder
//! eine einzelne Quelle (ein Abschnitt ueber die ganze Datei).
//!
//! Je Abschnitt ein Dekodierer (dekoder.rs), aber immer nur zwei zugleich: der
//! aktuelle und der naechste, der schon auf seinem Anfang steht. So geht es am
//! Schnitt ohne Haenger weiter. Die Ton-Ausgabe (ton.rs) zieht den Ton ueber die
//! Abschnittsgrenzen hinweg und stellt die Uhr (Timeline-Zeit). Die Bildanzeige
//! (UI-Faden) folgt der Uhr und verwirft notfalls Bilder (gezaehlt).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::dekoder::{sperren, Dekodierer, Weck, Zaehler};
use crate::ff::Bild;
use crate::projekt::{BildEinst, TonEinst};

// ---------------------------------------------------------------- Abschnitte

#[derive(Clone)]
pub struct Segment {
    pub pfad: PathBuf,
    /// Dauer der Quelldatei
    pub quell_dauer: f64,
    /// Bereich in der Quelle
    pub ein: f64,
    pub aus: f64,
    /// Beginn auf der Timeline
    pub start: f64,
    pub drehung: i32,
    pub standbild: bool,
    /// Lautstaerke/Blenden des Clips (Anfangswert; live in `Steuer::ton`)
    pub ton: TonEinst,
    /// Bildeinstellungen (Anfangswert; live in `Player::bild`)
    pub bild: BildEinst,
    /// Tempo (Quellsekunden je Timeline-Sekunde), Standbild: 1
    pub tempo: f64,
}

/// Clip auf einer Tonspur: eigener Dekodierer, der nur Ton liest
#[derive(Clone)]
pub struct TonAbschnitt {
    pub pfad: PathBuf,
    pub quell_dauer: f64,
    pub ein: f64,
    pub aus: f64,
    pub start: f64,
    pub ton: TonEinst,
    pub tempo: f64,
}

impl TonAbschnitt {
    pub fn ende(&self) -> f64 {
        self.start + (self.aus - self.ein) / self.tempo
    }
    pub fn quelle(&self, t: f64) -> f64 {
        self.ein + (t - self.start).max(0.0) * self.tempo
    }
}

impl Segment {
    pub fn ende(&self) -> f64 {
        self.start + (self.aus - self.ein) / self.tempo
    }
    /// Quellzeit zur Timeline-Zeit t (Standbild: immer 0)
    pub fn quelle(&self, t: f64) -> f64 {
        if self.standbild {
            0.0
        } else {
            self.ein + (t - self.start).max(0.0) * self.tempo
        }
    }
    /// Timeline-Zeit zur Quellzeit q
    pub fn timeline(&self, q: f64) -> f64 {
        if self.standbild {
            self.start
        } else {
            self.start + (q - self.ein) / self.tempo
        }
    }
}

// ---------------------------------------------------------------- Uhr

/// Wiedergabe-Uhr (Timeline-Zeit). Die Ton-Ausgabe stellt sie laufend nach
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
    fn neu(pts: f64) -> Uhr {
        Uhr { pts, seit: Instant::now(), laeuft: false, wartet: false, grenze: f64::INFINITY }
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

// ---------------------------------------------------------------- Steuer

/// Gemeinsam mit der Ton-Ausgabe
pub struct Steuer {
    pub segmente: Vec<Segment>,
    pub dauer: f64,
    /// Dekodierer je Abschnitt (nur aktueller + naechster)
    pub dek: Mutex<Vec<Option<Arc<Dekodierer>>>>,
    /// Clips der Tonspuren und ihre Dekodierer (nur die gerade noetigen)
    pub tonclips: Vec<TonAbschnitt>,
    pub ton_dek: Mutex<Vec<Option<Arc<Dekodierer>>>>,
    /// Lautstaerke/Blenden, live aenderbar: (Abschnitte, Ton-Clips)
    pub ton: Mutex<(Vec<TonEinst>, Vec<TonEinst>)>,
    pub serie: AtomicU64,
    pub stopp: AtomicBool,
    pub uhr: Mutex<Uhr>,
    /// Erstes Bild nach dem Suchen ist zu sehen -> Ton darf starten
    pub start_frei: AtomicBool,
    pub ton_fehler: Mutex<Option<String>>,
    pub weck: Weck,
    pub z: Arc<Zaehler>,
}

impl Steuer {
    pub fn serie(&self) -> u64 {
        self.serie.load(Acquire)
    }
    /// Abschnitt zur Timeline-Zeit t (hinter dem Ende: der letzte)
    pub fn segment_bei(&self, t: f64) -> Option<usize> {
        if self.segmente.is_empty() {
            return None;
        }
        Some(self.segmente.iter().position(|s| t < s.ende() - 1e-9).unwrap_or(self.segmente.len() - 1))
    }
    pub fn dek(&self, i: usize) -> Option<Arc<Dekodierer>> {
        sperren(&self.dek).get(i).cloned().flatten()
    }
    pub fn ton_dek(&self, i: usize) -> Option<Arc<Dekodierer>> {
        sperren(&self.ton_dek).get(i).cloned().flatten()
    }
}

// ---------------------------------------------------------------- Player

pub struct Statistik {
    pub gezeigt: u64,
    pub verworfen: u64,
    pub av_abstand: f64,
}

pub struct Player {
    /// Messung (nur mit VIDEOEDITOR_MESSEN): letzte Runde, groesste Luecke, Hochladezeit
    mess: Option<Messung>,
    pub s: Arc<Steuer>,
    ausgabe: Option<JoinHandle<()>>,
    /// Position (Timeline): Suchziel bzw. angezeigtes Bild; beim Abspielen die Uhr
    kopf: f64,
    /// Zuletzt angezeigtes Bild: (Timeline-Zeit, Dauer, Abschnitt)
    pub angezeigt: Option<(f64, f64, usize)>,
    /// Nach Bildschritten passt der Ton nicht mehr zur Position
    verschoben: bool,
    /// Scrubben: Wunschposition, solange die letzte Suche noch laeuft
    scrub_wunsch: Option<f64>,
    pub am_ende: bool,
    pub stat: Statistik,
    /// Bildeinstellungen je Abschnitt (live aenderbar, nur UI-Faden)
    bild: Vec<BildEinst>,
    /// Einstellungen geaendert: angezeigtes Bild neu umrechnen
    neu_zeichnen: bool,
}

/// Zeitmessung fuer die Fehlersuche (VIDEOEDITOR_MESSEN), Ausgabe alle 2 s auf stderr
#[derive(Default)]
struct Messung {
    letzte: Option<Instant>,
    start: Option<Instant>,
    luecke_max: u64,
    runden: u64,
    hoch_us: u64,
    hoch_max: u64,
    bilder: u64,
}

impl Messung {
    fn runde(&mut self, z: &Zaehler) {
        let jetzt = Instant::now();
        if let Some(l) = self.letzte {
            self.luecke_max = self.luecke_max.max(jetzt.duration_since(l).as_micros() as u64);
        }
        self.letzte = Some(jetzt);
        self.runden += 1;
        let start = *self.start.get_or_insert(jetzt);
        if jetzt.duration_since(start).as_secs_f64() >= 2.0 {
            let n = z.holen_n.swap(0, Relaxed).max(1);
            eprintln!(
                "MESSUNG {:.0} Runden/s, Luecke max {:.1} ms | hochladen {:.1} ms (max {:.1}) bei {} Bildern | holen {:.1} ms (max {:.1}) bei {} Bildern",
                self.runden as f64 / 2.0,
                self.luecke_max as f64 / 1000.0,
                self.hoch_us as f64 / self.bilder.max(1) as f64 / 1000.0,
                self.hoch_max as f64 / 1000.0,
                self.bilder,
                z.holen_us.swap(0, Relaxed) as f64 / n as f64 / 1000.0,
                z.holen_max_us.swap(0, Relaxed) as f64 / 1000.0,
                n
            );
            *self = Messung { letzte: self.letzte, ..Default::default() };
        }
    }
}

/// Ton-Clips so frueh oeffnen (Sekunden vor ihrem Beginn)
const VORLAUF: f64 = 4.0;

/// Dekodierer im Hintergrund beenden (das Warten auf die Faeden blockiert sonst)
fn wegwerfen(d: Arc<Dekodierer>) {
    let _ = std::thread::Builder::new().name("aufraeumen".into()).spawn(move || drop(d));
}

impl Player {
    /// Neuer Player, angehalten bei Timeline-Zeit `t`.
    pub fn neu(segmente: Vec<Segment>, tonclips: Vec<TonAbschnitt>, t: f64, weck: Weck) -> Player {
        let dauer = segmente.last().map_or(0.0, |s| s.ende());
        let n = segmente.len();
        let m = tonclips.len();
        let t = t.clamp(0.0, (dauer - 0.001).max(0.0));
        let ton = (segmente.iter().map(|s| s.ton).collect(), tonclips.iter().map(|c| c.ton).collect());
        let s = Arc::new(Steuer {
            segmente,
            dauer,
            dek: Mutex::new(vec![None; n]),
            tonclips,
            ton_dek: Mutex::new(vec![None; m]),
            ton: Mutex::new(ton),
            serie: AtomicU64::new(1),
            stopp: AtomicBool::new(false),
            uhr: Mutex::new(Uhr::neu(t)),
            start_frei: AtomicBool::new(false),
            ton_fehler: Mutex::new(None),
            weck,
            z: Arc::new(Zaehler::default()),
        });
        let s2 = s.clone();
        let ausgabe = std::thread::Builder::new()
            .name("ausgabe".into())
            .spawn(move || crate::ton::ausgabe(s2))
            .ok();
        let mut p = Player {
            s,
            ausgabe,
            kopf: t,
            angezeigt: None,
            verschoben: false,
            scrub_wunsch: None,
            mess: std::env::var("VIDEOEDITOR_MESSEN").ok().map(|_| Messung::default()),
            am_ende: false,
            stat: Statistik { gezeigt: 0, verworfen: 0, av_abstand: 0.0 },
            bild: Vec::new(),
            neu_zeichnen: false,
        };
        p.bild = p.s.segmente.iter().map(|x| x.bild).collect();
        p.pflegen(t);
        p
    }

    pub fn dauer(&self) -> f64 {
        self.s.dauer
    }

    pub fn laeuft(&self) -> bool {
        sperren(&self.s.uhr).laeuft
    }

    /// Aktuelle Position (Timeline-Zeit)
    pub fn position(&self) -> f64 {
        let u = sperren(&self.s.uhr);
        if u.laeuft { u.lesen().min(self.s.dauer) } else { self.kopf }
    }

    /// Dekodierer fuer den Abschnitt bei t und den naechsten bereithalten, alle
    /// anderen beenden.
    fn pflegen(&mut self, t: f64) {
        let Some(k) = self.s.segment_bei(t) else { return };
        let mut d = sperren(&self.s.dek);
        for (i, platz) in d.iter_mut().enumerate() {
            // k-1 behalten: beim Hin- und Herziehen ueber eine Clipgrenze nicht jedes Mal neu oeffnen
            if i + 1 == k {
                continue;
            }
            if i == k || i == k + 1 {
                if platz.is_none() {
                    let seg = &self.s.segmente[i];
                    let ziel = if i == k { seg.quelle(t) } else { seg.quelle(seg.start) };
                    *platz = Some(Arc::new(Dekodierer::neu(
                        seg.pfad.clone(),
                        seg.quell_dauer,
                        ziel,
                        false,
                        seg.tempo,
                        self.s.weck.clone(),
                        self.s.z.clone(),
                    )));
                }
            } else if let Some(x) = platz.take() {
                wegwerfen(x);
            }
        }
        drop(d);
        // Ton-Clips: offen, solange sie gleich drankommen oder gerade laufen
        let mut d = sperren(&self.s.ton_dek);
        for (i, platz) in d.iter_mut().enumerate() {
            let c = &self.s.tonclips[i];
            let noetig = c.start < t + VORLAUF && c.ende() > t - 0.5;
            if noetig && platz.is_none() {
                *platz = Some(Arc::new(Dekodierer::neu(
                    c.pfad.clone(),
                    c.quell_dauer,
                    c.quelle(t),
                    true,
                    c.tempo,
                    self.s.weck.clone(),
                    self.s.z.clone(),
                )));
            } else if !noetig {
                if let Some(x) = platz.take() {
                    wegwerfen(x);
                }
            }
        }
    }

    /// Bildeinstellungen live aendern (Regler): das angezeigte Bild wird neu umgerechnet
    pub fn bild_setzen(&mut self, bild: Vec<BildEinst>) {
        if bild.len() == self.s.segmente.len() && bild != self.bild {
            self.bild = bild;
            self.neu_zeichnen = true;
        }
    }

    /// Lautstaerke/Blenden live aendern (Regler), ohne den Player neu aufzubauen
    pub fn ton_setzen(&self, abschnitte: Vec<TonEinst>, tonclips: Vec<TonEinst>) {
        let mut t = sperren(&self.s.ton);
        if t.0.len() == abschnitte.len() && t.1.len() == tonclips.len() {
            *t = (abschnitte, tonclips);
        }
    }

    pub fn suchen(&mut self, ziel: f64, genau: bool) {
        let t = ziel.clamp(0.0, (self.s.dauer - 0.001).max(0.0));
        self.s.serie.fetch_add(1, AcqRel);
        self.s.start_frei.store(false, Release);
        {
            let mut u = sperren(&self.s.uhr);
            u.stellen(t);
            u.wartet = true;
            u.grenze = f64::INFINITY;
        }
        self.pflegen(t);
        // Ton-Clips auf die neue Stelle (bzw. ihren Anfang) setzen
        for (i, c) in self.s.tonclips.iter().enumerate() {
            if let Some(d) = self.s.ton_dek(i) {
                let q = c.quelle(t);
                if d.ziel() != (q, true) {
                    d.suchen(q, true);
                }
            }
        }
        if let Some(k) = self.s.segment_bei(t) {
            if let Some(d) = self.s.dek(k) {
                d.suchen(self.s.segmente[k].quelle(t), genau);
            }
            // Der naechste Abschnitt steht wieder auf seinem Anfang
            if let (Some(d), Some(n)) = (self.s.dek(k + 1), self.s.segmente.get(k + 1)) {
                if d.ziel() != (n.quelle(n.start), true) || self.angezeigt.is_some_and(|a| a.2 > k) {
                    d.suchen(n.quelle(n.start), true);
                }
            }
        }
        self.kopf = t;
        self.verschoben = false;
        self.am_ende = false;
    }

    /// Beim Ziehen am Regler: nur Schluesselbilder, hoechstens eine Suche zugleich.
    pub fn scrubben(&mut self, ziel: f64) {
        if self.s.start_frei.load(Acquire) {
            self.suchen(ziel, false);
        } else {
            self.scrub_wunsch = Some(ziel);
        }
    }

    pub fn abspielen(&mut self) {
        if self.s.dauer <= 0.05 {
            return; // Standbild als Quelle
        }
        if self.am_ende {
            self.suchen(0.0, true);
        } else if self.verschoben {
            let p = self.kopf;
            self.suchen(p, true);
        }
        let mut u = sperren(&self.s.uhr);
        if !u.laeuft {
            u.stellen(self.kopf);
            u.wartet = true;
            u.laeuft = true;
        }
    }

    pub fn pause(&mut self) {
        let mut u = sperren(&self.s.uhr);
        if u.laeuft {
            let p = u.lesen().min(self.s.dauer);
            u.stellen(p);
            u.laeuft = false;
            self.kopf = p;
        }
    }

    pub fn umschalten(&mut self) {
        if self.laeuft() {
            self.pause()
        } else {
            self.abspielen()
        }
    }

    fn bild_dauer(&self) -> f64 {
        self.angezeigt.map_or(1.0 / 30.0, |a| a.1)
    }

    /// Ein Bild vor (nur angehalten)
    pub fn schritt_vor(&mut self) {
        self.pause();
        let Some(k) = self.s.segment_bei(self.kopf) else { return };
        let seg = &self.s.segmente[k];
        if !seg.standbild {
            if let Some(d) = self.s.dek(k) {
                let mut b = sperren(&d.g.bilder);
                if b.v.len() >= 2 && b.v[0].gezeigt && b.v[1].pts < seg.aus - 1e-6 {
                    b.v.pop_front();
                    self.verschoben = true;
                    d.g.bilder_cv.notify_all();
                    return;
                }
                if b.v.len() < 2 && !b.ende && self.kopf + self.bild_dauer() < seg.ende() {
                    return; // naechstes Bild ist noch nicht dekodiert
                }
            }
        }
        // Am Ende des Abschnitts: weiter im naechsten
        let ziel = if seg.standbild { self.kopf + self.bild_dauer() } else { seg.ende() };
        if ziel < self.s.dauer - 1e-6 {
            self.suchen(ziel, true);
        }
    }

    /// Ein Bild zurueck: bildgenau auf das vorige Bild suchen
    pub fn schritt_zurueck(&mut self) {
        self.pause();
        let p = self.angezeigt.map_or(self.kopf, |a| a.0.max(self.s.segmente[a.2].start));
        if p > 0.0005 {
            self.suchen((p - self.bild_dauer() * 0.5).max(0.0), true);
        }
    }

    /// Vor jedem Bild (UI-Faden): faelliges Bild bestimmen. `hochladen` bekommt das
    /// Bild und seine Drehung, wenn ein neues angezeigt werden soll. `toleranz` =
    /// halbes Bildschirm-Intervall. Liefert true, wenn laufend gezeichnet werden muss.
    pub fn bild_waehlen(&mut self, toleranz: f64, hochladen: impl FnOnce(&Bild, i32, &BildEinst)) -> bool {
        let s = self.s.clone();
        if let Some(m) = &mut self.mess {
            m.runde(&s.z);
        }
        let (laeuft, t) = {
            let u = sperren(&s.uhr);
            (u.laeuft && !u.wartet, u.lesen())
        };
        let t = if laeuft { t.min(s.dauer) } else { self.kopf };
        if laeuft {
            self.kopf = t;
        }
        self.pflegen(t);
        let Some(k) = s.segment_bei(t) else { return false };
        let seg = &s.segmente[k];
        let q = seg.quelle(t);

        let mut neu = None;
        if let Some(d) = s.dek(k) {
            let mut b = sperren(&d.g.bilder);
            if laeuft && !seg.standbild {
                while b.v.len() >= 2 && b.v[1].pts <= q + toleranz * seg.tempo && b.v[1].pts < seg.aus {
                    if let Some(alt) = b.v.pop_front() {
                        if !alt.gezeigt {
                            self.stat.verworfen += 1;
                            if cfg!(debug_assertions) {
                                eprintln!("VERWORFEN t={t:.3} Clip {k} q={q:.3} Bild {:.3}", alt.pts);
                            }
                        }
                    }
                    d.g.bilder_cv.notify_all();
                }
            }
            if let Some(f) = b.v.front_mut() {
                let neues = self.angezeigt.is_none_or(|a| a.2 != k);
                if (!f.gezeigt || neues || self.neu_zeichnen) && (!laeuft || seg.standbild || f.pts <= q + toleranz * seg.tempo) {
                    let t0 = Instant::now();
                    hochladen(&f.bild, seg.drehung, self.bild.get(k).unwrap_or(&seg.bild));
                    self.neu_zeichnen = false;
                    if let Some(m) = &mut self.mess {
                        let us = t0.elapsed().as_micros() as u64;
                        m.hoch_us += us;
                        m.hoch_max = m.hoch_max.max(us);
                        m.bilder += 1;
                    }
                    f.gezeigt = true;
                    self.stat.gezeigt += 1;
                    let zeit = if seg.standbild { t } else { seg.timeline(f.pts) };
                    self.stat.av_abstand = if laeuft { zeit - t } else { 0.0 };
                    neu = Some((zeit, f.dauer / seg.tempo));
                }
            }
            drop(b);
            // Ohne Bild (nur Ton, Fehler): Ton darf trotzdem starten
            if !s.start_frei.load(Acquire) && (d.g.fehler.get().is_some() || d.g.info().is_some_and(|i| !i.hat_video)) {
                s.start_frei.store(true, Release);
            }
        }
        if let Some((zeit, dauer)) = neu {
            self.angezeigt = Some((zeit, dauer, k));
            if !laeuft && self.verschoben && !seg.standbild {
                self.kopf = zeit; // nach einem Bildschritt
            }
            if !s.start_frei.swap(true, AcqRel) {
                if let Some(w) = self.scrub_wunsch.take() {
                    self.suchen(w, false);
                }
            }
        }
        if laeuft && t >= s.dauer - toleranz.max(0.002) {
            self.pause();
            self.kopf = s.dauer;
            self.am_ende = true;
        }
        self.laeuft() || self.scrub_wunsch.is_some()
    }

    /// Der Dekodierer des aktuellen Abschnitts (fuer Statistik/Puffer)
    pub fn aktueller(&self) -> Option<Arc<Dekodierer>> {
        self.s.segment_bei(self.position()).and_then(|k| self.s.dek(k))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.s.stopp.store(true, Release);
        if let Some(a) = self.ausgabe.take() {
            let _ = a.join();
        }
        for d in sperren(&self.s.dek).iter_mut().chain(sperren(&self.s.ton_dek).iter_mut()) {
            if let Some(x) = d.take() {
                wegwerfen(x);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn uhr_steht_laeuft_und_haelt_an_der_grenze() {
        let mut u = Uhr::neu(0.0);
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

    #[test]
    fn abschnitte_zeiten() {
        let seg = |start: f64, ein: f64, aus: f64, standbild: bool| Segment {
            pfad: PathBuf::new(),
            quell_dauer: 20.0,
            ein,
            aus,
            start,
            drehung: 0,
            bild: BildEinst::default(),
            tempo: 1.0,
            standbild,
            ton: TonEinst::default(),
        };
        let a = seg(0.0, 2.0, 7.0, false);
        assert_eq!(a.ende(), 5.0);
        assert_eq!(a.quelle(1.0), 3.0);
        assert_eq!(a.timeline(3.0), 1.0);
        let b = seg(5.0, 0.0, 5.0, true);
        assert_eq!(b.quelle(7.0), 0.0);
        assert_eq!(b.timeline(0.0), 5.0);
        let s = Steuer {
            segmente: vec![a, b],
            dauer: 10.0,
            dek: Mutex::new(vec![None, None]),
            tonclips: Vec::new(),
            ton_dek: Mutex::new(Vec::new()),
            ton: Mutex::new((Vec::new(), Vec::new())),
            serie: AtomicU64::new(1),
            stopp: AtomicBool::new(false),
            uhr: Mutex::new(Uhr::neu(0.0)),
            start_frei: AtomicBool::new(false),
            ton_fehler: Mutex::new(None),
            weck: Arc::new(|| {}),
            z: Arc::new(Zaehler::default()),
        };
        assert_eq!(s.segment_bei(0.0), Some(0));
        assert_eq!(s.segment_bei(4.999), Some(0));
        assert_eq!(s.segment_bei(5.0), Some(1));
        assert_eq!(s.segment_bei(99.0), Some(1));
    }
}
