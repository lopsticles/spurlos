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

use crate::dekoder::{sperren, Dekodierer, Strom, Weck, Zaehler};
use crate::ff::Bild;
use crate::projekt::{BildEinst, TonEinst, UeArt};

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
    /// Uebergang vom vorigen Abschnitt: Art und wirksame Dauer (Ueberlappung; 0 = Schnitt)
    pub uebergang: (UeArt, f64),
}

/// Laufender Uebergang (fuer die Anzeige): Art und Weg 0..1
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UeZustand {
    pub art: UeArt,
    pub p: f32,
}

/// Ebene fuer das Bild des naechsten Clips waehrend eines Uebergangs
pub const UE_EBENE: usize = crate::video::EBENEN - 1;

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

/// Clip auf einer Bild-in-Bild-Spur (Stufe 5): eigener Dekodierer, der nur Bild liest.
/// Sein Ton laeuft als `TonAbschnitt` mit. Die Lage liest die App selbst (live).
#[derive(Clone)]
pub struct UeberAbschnitt {
    pub seg: Segment,
    pub spur: usize,
    /// Clip-ID im Projekt (bleibt ueber einen Neuaufbau des Players gleich)
    pub id: u32,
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
    /// Beginnt dieser Abschnitt mit einem Uebergang (ueberlappt den vorigen)?
    pub fn ue_dauer(&self) -> f64 {
        if self.uebergang.0 == UeArt::Keiner { 0.0 } else { self.uebergang.1 }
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
    /// Bild-in-Bild-Clips und ihre Dekodierer (nur die gerade noetigen)
    pub ueber: Vec<UeberAbschnitt>,
    pub ueber_dek: Mutex<Vec<Option<Arc<Dekodierer>>>>,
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
    /// Ende der Hauptspur
    pub fn haupt_ende(&self) -> f64 {
        self.segmente.last().map_or(0.0, |s| s.ende())
    }
    /// Abschnitt zur Timeline-Zeit t (hinter dem Ende: der letzte). Reichen andere
    /// Spuren weiter als die Hauptspur, gibt es dort keinen Abschnitt (Schwarz).
    pub fn segment_bei(&self, t: f64) -> Option<usize> {
        if self.segmente.is_empty() || (self.dauer > self.haupt_ende() + 1e-6 && t >= self.haupt_ende() - 1e-9) {
            return None;
        }
        Some(self.segmente.iter().position(|s| t < s.ende() - 1e-9).unwrap_or(self.segmente.len() - 1))
    }
    /// Laeuft bei t (im Abschnitt k) gerade der Uebergang in den naechsten?
    /// Dann (naechster Abschnitt, Weg 0..1).
    pub fn ue_bei(&self, k: usize, t: f64) -> Option<(usize, f64)> {
        let n = self.segmente.get(k + 1)?;
        let d = n.ue_dauer();
        (d > 0.0 && t >= n.start - 1e-9).then(|| (k + 1, ((t - n.start) / d).clamp(0.0, 1.0)))
    }
    pub fn dek(&self, i: usize) -> Option<Arc<Dekodierer>> {
        sperren(&self.dek).get(i).cloned().flatten()
    }
    pub fn ton_dek(&self, i: usize) -> Option<Arc<Dekodierer>> {
        sperren(&self.ton_dek).get(i).cloned().flatten()
    }
    pub fn ueber_dek(&self, i: usize) -> Option<Arc<Dekodierer>> {
        sperren(&self.ueber_dek).get(i).cloned().flatten()
    }
}

// ---------------------------------------------------------------- Player

pub struct Statistik {
    pub gezeigt: u64,
    pub verworfen: u64,
    /// Davon auf den Bild-in-Bild-Spuren
    pub ueber_verworfen: u64,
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
    /// Bildeinstellungen der Bild-in-Bild-Clips (live aenderbar)
    ueber_bild: Vec<BildEinst>,
    /// Je Bild-in-Bild-Spur: Clip-ID, deren Bild gerade in der Ebene liegt (zeichnen).
    /// Die App setzt es nach einem Neuaufbau vom alten Player, damit nichts flackert.
    pub sichtbar: Vec<Option<u32>>,
    /// Hinter dem Ende der Hauptspur: Ebene 0 nicht zeichnen (Schwarz)
    pub haupt_leer: bool,
    /// Laufender Uebergang (das Bild des naechsten Clips liegt in `UE_EBENE`)
    pub uebergang: Option<UeZustand>,
    /// Abschnitt, dessen Bild gerade in `UE_EBENE` liegt
    ue_angezeigt: Option<usize>,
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
/// Bild-in-Bild-Clips so frueh oeffnen (Bild-Dekodierer sind teurer)
const VORLAUF_BILD: f64 = 2.0;

/// Dekodierer im Hintergrund beenden (das Warten auf die Faeden blockiert sonst)
fn wegwerfen(d: Arc<Dekodierer>) {
    let _ = std::thread::Builder::new().name("aufraeumen".into()).spawn(move || drop(d));
}

impl Player {
    /// Neuer Player, angehalten bei Timeline-Zeit `t`.
    /// `mindestens`: Laenge, die andere Spuren (Texte) verlangen
    pub fn neu(segmente: Vec<Segment>, tonclips: Vec<TonAbschnitt>, ueber: Vec<UeberAbschnitt>, spuren: usize, mindestens: f64, t: f64, weck: Weck) -> Player {
        // Laenge: bis zum Ende des spaetesten Clips auf irgendeiner Spur
        let haupt = segmente.last().map_or(0.0, |s| s.ende());
        let dauer = tonclips.iter().map(|c| c.ende()).chain(ueber.iter().map(|u| u.seg.ende())).fold(haupt.max(mindestens), f64::max);
        let n = segmente.len();
        let m = tonclips.len();
        let u = ueber.len();
        let ueber_bild = ueber.iter().map(|x| x.seg.bild).collect();
        let t = t.clamp(0.0, (dauer - 0.001).max(0.0));
        let ton = (segmente.iter().map(|s| s.ton).collect(), tonclips.iter().map(|c| c.ton).collect());
        let s = Arc::new(Steuer {
            segmente,
            dauer,
            dek: Mutex::new(vec![None; n]),
            tonclips,
            ton_dek: Mutex::new(vec![None; m]),
            ueber,
            ueber_dek: Mutex::new(vec![None; u]),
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
            stat: Statistik { gezeigt: 0, verworfen: 0, ueber_verworfen: 0, av_abstand: 0.0 },
            bild: Vec::new(),
            neu_zeichnen: false,
            ueber_bild,
            sichtbar: vec![None; spuren],
            haupt_leer: false,
            uebergang: None,
            ue_angezeigt: None,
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
        // Hinter der Hauptspur wie "nach dem letzten Abschnitt" (der letzte bleibt offen)
        let k = self.s.segment_bei(t).unwrap_or(self.s.segmente.len());
        let haupt = k < self.s.segmente.len();
        let mut d = sperren(&self.s.dek);
        for (i, platz) in d.iter_mut().enumerate() {
            // k-1 behalten: beim Hin- und Herziehen ueber eine Clipgrenze nicht jedes Mal neu oeffnen
            if i + 1 == k {
                continue;
            }
            if haupt && (i == k || i == k + 1) {
                if platz.is_none() {
                    let seg = &self.s.segmente[i];
                    // Der naechste steht auf seinem Anfang – mitten im Uebergang auf der Stelle
                    let ziel = seg.quelle(t);
                    *platz = Some(Arc::new(Dekodierer::neu(
                        seg.pfad.clone(),
                        seg.quell_dauer,
                        ziel,
                        Strom::Beide,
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
                    Strom::NurTon,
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
        drop(d);
        // Bild-in-Bild: offen, solange sie gleich drankommen oder gerade laufen
        let mut d = sperren(&self.s.ueber_dek);
        for (i, platz) in d.iter_mut().enumerate() {
            let seg = &self.s.ueber[i].seg;
            let noetig = seg.start < t + VORLAUF_BILD && seg.ende() > t - 0.5;
            if noetig && platz.is_none() {
                *platz = Some(Arc::new(Dekodierer::neu(
                    seg.pfad.clone(),
                    seg.quell_dauer,
                    seg.quelle(t),
                    Strom::NurBild,
                    seg.tempo,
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
    pub fn bild_setzen(&mut self, bild: Vec<BildEinst>, ueber: Vec<BildEinst>) {
        if bild.len() == self.s.segmente.len() && ueber.len() == self.s.ueber.len() && (bild != self.bild || ueber != self.ueber_bild) {
            self.bild = bild;
            self.ueber_bild = ueber;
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
                if !d.steht_auf(q) {
                    d.suchen(q, true);
                }
            }
        }
        // Bild-in-Bild: laufende auf die Stelle (beim Scrubben grob), kommende auf ihren Anfang
        for (i, u) in self.s.ueber.iter().enumerate() {
            if let Some(d) = self.s.ueber_dek(i) {
                let q = u.seg.quelle(t);
                let grob = !genau && u.seg.start <= t && !u.seg.standbild;
                if grob || !d.steht_auf(q) {
                    d.suchen(q, !grob);
                }
            }
        }
        if let Some(k) = self.s.segment_bei(t) {
            if let Some(d) = self.s.dek(k) {
                d.suchen(self.s.segmente[k].quelle(t), genau);
            }
            // Der naechste Abschnitt steht wieder auf seinem Anfang (im Uebergang: auf der Stelle)
            if let (Some(d), Some(n)) = (self.s.dek(k + 1), self.s.segmente.get(k + 1)) {
                let q = n.quelle(t);
                if d.ziel() != (q, true) || self.angezeigt.is_some_and(|a| a.2 > k) || t > n.start {
                    d.suchen(q, true);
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
        let Some(k) = self.s.segment_bei(self.kopf) else {
            // hinter der Hauptspur: ein Bild weiter
            let ziel = self.kopf + self.bild_dauer();
            if ziel < self.s.dauer - 1e-6 {
                self.suchen(ziel, true);
            }
            return;
        };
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
    pub fn bild_waehlen(&mut self, toleranz: f64, mut hochladen: impl FnMut(usize, &Bild, i32, &BildEinst)) -> bool {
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
        let Some(k) = s.segment_bei(t) else {
            // Hinter dem Ende der Hauptspur: Schwarz, nur die anderen Spuren laufen
            self.haupt_leer = true;
            self.angezeigt = None;
            self.uebergang = None;
            s.start_frei.store(true, Release);
            if let Some(w) = self.scrub_wunsch.take() {
                self.suchen(w, false);
            }
            self.ueber_waehlen(t, laeuft, toleranz, &mut hochladen);
            self.neu_zeichnen = false;
            return self.ende_pruefen(laeuft, t, toleranz);
        };
        self.haupt_leer = false;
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
                    hochladen(0, &f.bild, seg.drehung, self.bild.get(k).unwrap_or(&seg.bild));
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
        self.ue_waehlen(k, t, laeuft, toleranz, &mut hochladen);
        self.ueber_waehlen(t, laeuft, toleranz, &mut hochladen);
        self.neu_zeichnen = false;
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
        self.ende_pruefen(laeuft, t, toleranz)
    }

    /// Am Ende der Timeline anhalten. Liefert true, wenn laufend gezeichnet werden muss.
    fn ende_pruefen(&mut self, laeuft: bool, t: f64, toleranz: f64) -> bool {
        if laeuft && t >= self.s.dauer - toleranz.max(0.002) {
            self.pause();
            self.kopf = self.s.dauer;
            self.am_ende = true;
        }
        self.laeuft() || self.scrub_wunsch.is_some()
    }

    /// Uebergang: das faellige Bild des naechsten Abschnitts (sein Dekodierer laeuft
    /// schon, danach spielt er als aktueller einfach weiter) in `UE_EBENE` laden.
    /// Wie bei Bild-in-Bild werden ueberholte Bilder auch angehalten verworfen.
    fn ue_waehlen(&mut self, k: usize, t: f64, laeuft: bool, toleranz: f64, hochladen: &mut impl FnMut(usize, &Bild, i32, &BildEinst)) {
        let s = self.s.clone();
        let Some((n, p)) = s.ue_bei(k, t) else {
            self.uebergang = None;
            return;
        };
        let seg = &s.segmente[n];
        let grenze = seg.quelle(t) + toleranz * seg.tempo;
        if let Some(d) = s.dek(n) {
            let mut b = sperren(&d.g.bilder);
            if !seg.standbild {
                while b.v.len() >= 2 && b.v[1].pts <= grenze && b.v[1].pts < seg.aus {
                    if b.v.pop_front().is_some_and(|alt| !alt.gezeigt) && laeuft {
                        self.stat.verworfen += 1;
                    }
                    d.g.bilder_cv.notify_all();
                }
            }
            if let Some(f) = b.v.front_mut() {
                let anderer = self.ue_angezeigt != Some(n);
                if (!f.gezeigt || anderer || self.neu_zeichnen) && (!laeuft || seg.standbild || f.pts <= grenze) {
                    hochladen(UE_EBENE, &f.bild, seg.drehung, self.bild.get(n).unwrap_or(&seg.bild));
                    f.gezeigt = true;
                    self.ue_angezeigt = Some(n);
                }
            }
        }
        // Erst zeigen, wenn das Bild dieses Clips da ist (nicht ein altes stehen lassen)
        self.uebergang = (self.ue_angezeigt == Some(n)).then_some(UeZustand { art: seg.uebergang.0, p: p as f32 });
    }

    /// Bild-in-Bild: je Spur das faellige Bild des Clips unter t in die Ebene
    /// `spur + 1` laden. Auch angehalten werden ueberholte Bilder verworfen, damit
    /// Bildschritte der Hauptspur mitgehen. Ohne Clip unter t bleibt die Spur leer.
    fn ueber_waehlen(&mut self, t: f64, laeuft: bool, toleranz: f64, hochladen: &mut impl FnMut(usize, &Bild, i32, &BildEinst)) {
        let s = self.s.clone();
        for spur in 0..self.sichtbar.len() {
            let Some(i) = s.ueber.iter().position(|u| u.spur == spur && u.seg.start <= t + 1e-9 && t < u.seg.ende() - 1e-9) else {
                self.sichtbar[spur] = None;
                continue;
            };
            let u = &s.ueber[i];
            let seg = &u.seg;
            let q = seg.quelle(t);
            let grenze = q + toleranz * seg.tempo;
            let mut geladen = false;
            if let Some(d) = s.ueber_dek(i) {
                let mut b = sperren(&d.g.bilder);
                if !seg.standbild {
                    while b.v.len() >= 2 && b.v[1].pts <= grenze && b.v[1].pts < seg.aus {
                        if b.v.pop_front().is_some_and(|alt| !alt.gezeigt) && laeuft {
                            self.stat.ueber_verworfen += 1;
                        }
                        d.g.bilder_cv.notify_all();
                    }
                }
                if let Some(f) = b.v.front_mut() {
                    let anderer = self.sichtbar[spur] != Some(u.id);
                    if (!f.gezeigt || anderer || self.neu_zeichnen) && (!laeuft || seg.standbild || f.pts <= grenze) {
                        hochladen(spur + 1, &f.bild, seg.drehung, self.ueber_bild.get(i).unwrap_or(&seg.bild));
                        f.gezeigt = true;
                        geladen = true;
                    }
                }
            }
            if geladen {
                self.sichtbar[spur] = Some(u.id);
            } else if self.sichtbar[spur] != Some(u.id) {
                // Bild des neuen Clips noch nicht da: nicht das alte stehen lassen
                self.sichtbar[spur] = None;
            }
        }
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
        for d in sperren(&self.s.dek).iter_mut().chain(sperren(&self.s.ton_dek).iter_mut()).chain(sperren(&self.s.ueber_dek).iter_mut()) {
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
            uebergang: (UeArt::Keiner, 0.0),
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
            ueber: Vec::new(),
            ueber_dek: Mutex::new(Vec::new()),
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
