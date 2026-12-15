//! Timeline-Ansicht der magnetischen Hauptspur: Lineal, Clips mit Filmstreifen,
//! Abspielkopf. Bedienung mit der Maus (Kopf setzen/scrubben, Clip ziehen =
//! verschieben, Kanten ziehen = trimmen, Strg+Rad = Zoom, Rad = Bildlauf).
//! Gezeichnet im Sofort-Modus wie alle Bedienelemente (ui.rs).

use crate::filmstreifen::Filmstreifen;
use crate::grafik::{Farbe, Stil, R};
use crate::medien::MedienInfo;
use crate::projekt::{Clip, FreiClip, Projekt, TextClip, TextStil, BILDSPUREN_MAX, TEXTSPUREN_MAX, TONSPUREN_MAX};
use crate::wellenform::{Wellenform, PRO_SEKUNDE};
use crate::ui::{self, sym, KnopfArt, Ui};

/// Linker Rand vor 0 s
const X0: f32 = 16.0;
const LINEAL_H: f32 = 24.0;
const SPUR_H: f32 = 64.0;
/// Hoehe einer Tonspur und Abstand
const TON_H: f32 = 40.0;
const TON_ABSTAND: f32 = 4.0;
/// Hoehe einer Bild-in-Bild-Spur (Abstand wie bei den Tonspuren)
const UEBER_H: f32 = 46.0;
/// Hoehe einer Textspur
const TEXT_H: f32 = 30.0;
/// Fangbereich der Kanten und des Kopfes (DIP)
const FANG: f32 = 8.0;
const PPS_MIN: f32 = 0.5;
const PPS_MAX: f32 = 400.0;

enum Ziehen {
    Kopf,
    Trim { id: u32, links: bool, ein0: f64, aus0: f64, x0: f32 },
    Clip { id: u32, x0: f32, bewegt: bool },
    /// Frei platzierter Clip (Tonspur oder Bild-in-Bild)
    Frei { id: u32, x0: f32, start0: f64, bewegt: bool },
    FreiTrim { id: u32, links: bool, ein0: f64, aus0: f64, x0: f32 },
    /// Text verschieben bzw. Anfang/Ende ziehen (Stufe 6)
    Text { id: u32, x0: f32, start0: f64, bewegt: bool },
    TextTrim { id: u32, links: bool, start0: f64, ende0: f64, x0: f32 },
    Zoom,
}

/// Was die Timeline der App meldet
pub enum Aktion {
    /// Kopf bewegt; `schnell` = waehrend des Ziehens
    Kopf { t: f64, schnell: bool },
    /// Beim Trimmen das Bild an der Schnittkante zeigen
    TrimVorschau { medien_id: u32, quellzeit: f64 },
    TrimEnde,
    /// Klick in die Timeline (Vorschau zeigt die Timeline)
    Fokus,
}

pub struct Kontext<'a> {
    pub projekt: &'a mut Projekt,
    pub medien: &'a [MedienInfo],
    pub film: &'a Filmstreifen,
    pub wellen: &'a Wellenform,
    pub kopf: f64,
    pub fps: f64,
    pub laeuft: bool,
    /// Ein Medium wird von aussen hereingezogen (Maus-x), Einfuegemarke zeigen
    pub von_aussen: Option<f32>,
}

pub struct Zeitleiste {
    /// Bildpunkte (DIP) je Sekunde
    pub pps: f32,
    pub scroll: f32,
    pub auswahl: Option<u32>,
    /// Gewaehlter Uebergang (Stufe 6c): ID des Clips, an dessen Anfang er liegt.
    /// Schliesst `auswahl` aus.
    pub ue_auswahl: Option<u32>,
    ziehen: Option<Ziehen>,
    /// Innenbereich des letzten Bildes (fuer Einfuegen von aussen, Anpassen)
    koerper: R,
    /// Oberkante der ersten Tonspur und Zahl der gezeigten Tonspuren
    ton_y: f32,
    ton_n: usize,
    /// Oberkante der obersten Bild-in-Bild-Spur und Zahl der gezeigten
    ueber_y: f32,
    ueber_n: usize,
    /// Oberkante der obersten Textspur und Zahl der gezeigten
    text_y: f32,
    text_n: usize,
    /// Neuer Text hatte keinen Platz (die App meldet es)
    pub text_voll: bool,
    /// Eben angelegter Text (die App beginnt gleich die Eingabe)
    pub text_angelegt: Option<u32>,
    /// Anpassen, sobald die Breite bekannt ist (Projekt beim Start geoeffnet)
    anpassen_offen: Option<f64>,
}

impl Default for Zeitleiste {
    fn default() -> Self {
        Zeitleiste { pps: 40.0, scroll: 0.0, auswahl: None, ue_auswahl: None, ziehen: None, koerper: R::default(), ton_y: 0.0, ton_n: 1, ueber_y: 0.0, ueber_n: 1, text_y: 0.0, text_n: 1, text_voll: false, text_angelegt: None, anpassen_offen: None }
    }
}

impl Zeitleiste {
    pub fn zieht(&self) -> bool {
        self.ziehen.is_some()
    }

    fn x(&self, t: f64) -> f32 {
        self.koerper.x + X0 + t as f32 * self.pps - self.scroll
    }

    fn t(&self, x: f32) -> f64 {
        ((x - self.koerper.x - X0 + self.scroll) / self.pps).max(0.0) as f64
    }

    /// Liegt der Punkt ueber der Spur (fuer Ziehen aus dem Medienbereich)?
    pub fn ueber(&self, p: (f32, f32)) -> bool {
        self.koerper.enthaelt(p)
    }

    /// Zieht oder trimmt gerade einen frei platzierten Clip? Dann bleiben Panelhoehe
    /// und Spurzahlen stehen, sonst rutschen die Spuren unter der Maus weg.
    fn zieht_frei(&self) -> bool {
        matches!(self.ziehen, Some(Ziehen::Frei { .. } | Ziehen::FreiTrim { .. } | Ziehen::Text { .. } | Ziehen::TextTrim { .. }))
    }

    /// Gezeigte Ton- und Bild-in-Bild-Spuren: die benutzten plus eine leere zum Hineinziehen
    fn spurzahlen(p: &Projekt) -> (usize, usize, usize) {
        ((p.tonspuren() + 1).min(TONSPUREN_MAX), (p.bildspuren() + 1).min(BILDSPUREN_MAX), (p.textspuren() + 1).min(TEXTSPUREN_MAX))
    }

    /// Benoetigte Hoehe des Panels (Bild-in-Bild-, Haupt- und Tonspuren)
    pub fn hoehe(&self, p: &Projekt) -> f32 {
        let (n, u, t) = if self.zieht_frei() { (self.ton_n, self.ueber_n, self.text_n) } else { Self::spurzahlen(p) };
        34.0 + 2.0 + LINEAL_H + 8.0 + t as f32 * (TEXT_H + TON_ABSTAND) + u as f32 * (UEBER_H + TON_ABSTAND) + SPUR_H + 8.0 + n as f32 * (TON_H + TON_ABSTAND) + 26.0
    }

    fn ton_r(&self, spur: usize) -> R {
        R::neu(self.koerper.x, self.ton_y + spur as f32 * (TON_H + TON_ABSTAND), self.koerper.w, TON_H)
    }

    /// Bild-in-Bild-Spur: hoehere Spuren liegen oben (wie im Bild obenauf)
    fn ueber_r(&self, spur: usize) -> R {
        let reihe = self.ueber_n.saturating_sub(1 + spur);
        R::neu(self.koerper.x, self.ueber_y + reihe as f32 * (UEBER_H + TON_ABSTAND), self.koerper.w, UEBER_H)
    }

    /// Textspur: hoehere Spuren liegen oben
    fn text_r(&self, spur: usize) -> R {
        let reihe = self.text_n.saturating_sub(1 + spur);
        R::neu(self.koerper.x, self.text_y + reihe as f32 * (TEXT_H + TON_ABSTAND), self.koerper.w, TEXT_H)
    }

    fn text_spur_bei(&self, y: f32) -> Option<usize> {
        (0..self.text_n).find(|&s| {
            let r = self.text_r(s);
            y >= r.y - TON_ABSTAND / 2.0 && y < r.unten() + TON_ABSTAND / 2.0
        })
    }

    fn text_clip_r(&self, c: &TextClip) -> R {
        let r = self.text_r(c.spur);
        R::neu(self.x(c.start), r.y, (c.dauer as f32 * self.pps).max(3.0), r.h)
    }

    fn spur_r(&self, bild: bool, spur: usize) -> R {
        if bild { self.ueber_r(spur) } else { self.ton_r(spur) }
    }

    /// Ton- (`bild` = false) oder Bild-in-Bild-Spur unter dem Punkt (nur gezeigte Spuren)
    fn spur_bei(&self, bild: bool, y: f32) -> Option<usize> {
        let n = if bild { self.ueber_n } else { self.ton_n };
        (0..n).find(|&s| {
            let r = self.spur_r(bild, s);
            y >= r.y - TON_ABSTAND / 2.0 && y < r.unten() + TON_ABSTAND / 2.0
        })
    }

    /// Ziel beim Hineinziehen von aussen: liegt der Punkt ueber einer Tonspur,
    /// dann (Zeit, Spur)
    pub fn ton_ziel(&self, m: (f32, f32)) -> Option<(f64, usize)> {
        if !self.koerper.enthaelt(m) {
            return None;
        }
        self.spur_bei(false, m.1).map(|s| (self.t(m.0), s))
    }

    /// Wie `ton_ziel`, fuer die Bild-in-Bild-Spuren
    pub fn ueber_ziel(&self, m: (f32, f32)) -> Option<(f64, usize)> {
        if !self.koerper.enthaelt(m) {
            return None;
        }
        self.spur_bei(true, m.1).map(|s| (self.t(m.0), s))
    }

    /// Einfuegestelle (Index) fuer die Maus-x
    pub fn einfuege_index(&self, p: &Projekt, x: f32) -> usize {
        let y = self.koerper.y;
        self.haupt_rechtecke(p, R::neu(0.0, y, 0.0, 1.0)).iter().position(|(_, r)| x < r.x + r.w / 2.0).unwrap_or(p.clips.len())
    }

    /// Rechtecke der Clips der Hauptspur in der Spur `spur`. Ueberlappen sich zwei Clips
    /// (Uebergang), stossen ihre Rechtecke in der Mitte der Ueberlappung aneinander.
    fn haupt_rechtecke(&self, p: &Projekt, spur: R) -> Vec<(Clip, R)> {
        let n = p.clips.len();
        let mut start = 0.0;
        let mut v = Vec::with_capacity(n);
        for (i, c) in p.clips.iter().enumerate() {
            let rein = p.ueberlappung(i);
            start -= rein;
            let raus = if i + 1 < n { p.ueberlappung(i + 1) } else { 0.0 };
            let (a, b) = (start + rein / 2.0, start + c.dauer() - raus / 2.0);
            v.push((*c, R::neu(self.x(a), spur.y, ((b - a) as f32 * self.pps).max(3.0), spur.h)));
            start += c.dauer();
        }
        v
    }

    /// Knopf fuer den Uebergang am Schnitt vor Clip `i` (i >= 1) und die Ueberlappung (x0, x1)
    fn ue_knoepfe(&self, p: &Projekt, spur: R) -> Vec<(usize, R, (f32, f32))> {
        let rechtecke = self.haupt_rechtecke(p, spur);
        (1..rechtecke.len())
            .filter(|&i| rechtecke[i - 1].1.w >= 14.0 && rechtecke[i].1.w >= 14.0)
            .map(|i| {
                let x = rechtecke[i].1.x;
                let d = p.ueberlappung(i);
                let s = p.start(i);
                (i, R::neu(x - 9.0, spur.y + spur.h / 2.0 - 9.0, 18.0, 18.0), (self.x(s), self.x(s + d)))
            })
            .collect()
    }

    pub fn zoomen(&mut self, pps: f32, anker_x: Option<f32>, kopf: f64) {
        let pps = pps.clamp(PPS_MIN, PPS_MAX);
        let ax = anker_x.unwrap_or_else(|| self.x(kopf).clamp(self.koerper.x, self.koerper.rechts()));
        let t_anker = self.t(ax);
        self.pps = pps;
        self.scroll = (X0 + t_anker as f32 * pps - (ax - self.koerper.x)).max(0.0);
    }

    pub fn anpassen(&mut self, dauer: f64) {
        if self.koerper.w < 100.0 {
            self.anpassen_offen = Some(dauer);
            return;
        }
        let d = dauer.max(1.0) as f32;
        self.pps = ((self.koerper.w - X0 - 40.0) / d).clamp(PPS_MIN, PPS_MAX);
        self.scroll = 0.0;
    }

    /// Kopf beim Abspielen im Blick behalten
    fn folgen(&mut self, kopf: f64) {
        let x = self.x(kopf);
        if x > self.koerper.rechts() - 40.0 || x < self.koerper.x {
            self.scroll = (X0 + kopf as f32 * self.pps - self.koerper.w * 0.2).max(0.0);
        }
    }

    // ------------------------------------------------------------ Zeichnen + Bedienung

    pub fn zeichnen(&mut self, ui: &Ui, r: R, mut k: Kontext) -> Vec<Aktion> {
        let g = ui.g;
        let mut aktionen = Vec::new();
        g.flaeche(r, ui::PANEL);
        let (kopfzeile, koerper) = r.oben_ab(34.0);
        self.koerper = koerper.innen_xy(0.0, 2.0);
        if let Some(d) = self.anpassen_offen.take() {
            self.anpassen(d);
        }
        if self.auswahl.is_some_and(|id| k.projekt.index(id).is_none() && k.projekt.frei_clip(id).is_none() && k.projekt.text_clip(id).is_none()) {
            self.auswahl = None;
        }
        if self.ue_auswahl.is_some_and(|id| k.projekt.index(id).is_none_or(|i| i == 0)) {
            self.ue_auswahl = None;
        }
        self.kopfzeile(ui, kopfzeile, &mut k);
        let (medien, film) = (k.medien, k.film);
        let p = &mut *k.projekt;
        let dauer = p.dauer();

        // Bildlauf und Zoom
        let rad = ui.rad_in(self.koerper);
        if rad != 0.0 {
            if ui.e.strg {
                self.zoomen(self.pps * 1.25f32.powf(rad), Some(ui.e.maus.0), k.kopf);
            } else {
                self.scroll -= rad * 80.0;
            }
        }
        let max_scroll = (X0 + dauer as f32 * self.pps + 400.0 - self.koerper.w).max(0.0);
        if k.laeuft && self.ziehen.is_none() {
            self.folgen(k.kopf);
        }
        self.scroll = self.scroll.clamp(0.0, max_scroll);

        if !self.zieht_frei() {
            (self.ton_n, self.ueber_n, self.text_n) = Self::spurzahlen(p);
        }
        let lineal = R::neu(self.koerper.x, self.koerper.y, self.koerper.w, LINEAL_H);
        self.text_y = lineal.unten() + 8.0;
        self.ueber_y = self.text_y + self.text_n as f32 * (TEXT_H + TON_ABSTAND);
        let spur = R::neu(self.koerper.x, self.ueber_y + self.ueber_n as f32 * (UEBER_H + TON_ABSTAND), self.koerper.w, SPUR_H);
        self.ton_y = spur.unten() + 8.0;
        let wellen = k.wellen;

        // --- Maus druecken: zuerst frei platzierte Clips (Bild-in-Bild, Ton)
        let mut frei_getroffen = false;
        // Texte zuerst (liegen ganz oben)
        if ui.gedrueckt_in(self.koerper) {
            let m = ui.e.maus;
            if let Some(c) = p.text_clips.iter().find(|c| self.text_clip_r(c).enthaelt(m)).cloned() {
                let cr = self.text_clip_r(&c);
                frei_getroffen = true;
                aktionen.push(Aktion::Fokus);
                self.auswahl = Some(c.id);
                p.merken();
                let griff = if cr.w > 3.0 * FANG { FANG } else { cr.w / 4.0 };
                self.ziehen = Some(if m.0 < cr.x + griff || m.0 > cr.rechts() - griff {
                    Ziehen::TextTrim { id: c.id, links: m.0 < cr.x + griff, start0: c.start, ende0: c.ende(), x0: m.0 }
                } else {
                    Ziehen::Text { id: c.id, x0: m.0, start0: c.start, bewegt: false }
                });
            }
        }
        if ui.gedrueckt_in(self.koerper) && !frei_getroffen {
            let m = ui.e.maus;
            let alle: Vec<(FreiClip, bool)> = p.ueber_clips.iter().map(|c| (*c, true)).chain(p.ton_clips.iter().map(|c| (*c, false))).collect();
            for (c, bild) in alle {
                let cr = self.frei_r(&c, bild);
                if cr.enthaelt(m) {
                    frei_getroffen = true;
                    aktionen.push(Aktion::Fokus);
                    self.auswahl = Some(c.id);
                    p.merken();
                    let griff = if cr.w > 3.0 * FANG { FANG } else { cr.w / 4.0 };
                    self.ziehen = Some(if m.0 < cr.x + griff || m.0 > cr.rechts() - griff {
                        Ziehen::FreiTrim { id: c.id, links: m.0 < cr.x + griff, ein0: c.ein, aus0: c.aus, x0: m.0 }
                    } else {
                        Ziehen::Frei { id: c.id, x0: m.0, start0: c.start, bewegt: false }
                    });
                    break;
                }
            }
        }
        // Uebergangs-Knopf am Schnitt (liegt ueber den Trimm-Griffen)
        if ui.gedrueckt_in(self.koerper) && !frei_getroffen {
            let m = ui.e.maus;
            if let Some((i, _, _)) = self.ue_knoepfe(p, spur).into_iter().find(|k| k.1.innen(-2.0).enthaelt(m)) {
                frei_getroffen = true;
                aktionen.push(Aktion::Fokus);
                self.auswahl = None;
                self.ue_auswahl = Some(p.clips[i].id);
            }
        }
        if ui.gedrueckt_in(self.koerper) && frei_getroffen && self.auswahl.is_some() {
            self.ue_auswahl = None;
        }
        if ui.gedrueckt_in(self.koerper) && !frei_getroffen {
            aktionen.push(Aktion::Fokus);
            let m = ui.e.maus;
            let treffer = self.haupt_rechtecke(p, spur).into_iter().rfind(|(_, cr)| cr.enthaelt(m));
            match treffer {
                Some((c, cr)) => {
                    self.auswahl = Some(c.id);
                    self.ue_auswahl = None;
                    let griff = if cr.w > 3.0 * FANG { FANG } else { cr.w / 4.0 };
                    if m.0 < cr.x + griff || m.0 > cr.rechts() - griff {
                        p.merken();
                        self.ziehen = Some(Ziehen::Trim { id: c.id, links: m.0 < cr.x + griff, ein0: c.ein, aus0: c.aus, x0: m.0 });
                    } else {
                        self.ziehen = Some(Ziehen::Clip { id: c.id, x0: m.0, bewegt: false });
                    }
                }
                None => {
                    self.ziehen = Some(Ziehen::Kopf);
                }
            }
        }

        // --- Ziehen
        let ende = ui.e.losgelassen || !ui.e.links_unten;
        let mx = ui.e.maus.0;
        match self.ziehen.take() {
            Some(Ziehen::Kopf) => {
                let t = self.t(mx).min(dauer);
                aktionen.push(Aktion::Kopf { t, schnell: !ende });
                if !ende {
                    self.ziehen = Some(Ziehen::Kopf);
                }
            }
            Some(Ziehen::Trim { id, links, ein0, aus0, x0 }) => {
                if let Some(i) = p.index(id) {
                    let start = p.start(i);
                    // Mausweg (Timeline) in Quellzeit umrechnen
                    let tempo = p.clips[i].tempo;
                    let dt = ((mx - x0) / self.pps) as f64 * tempo;
                    let medien_id = p.clips[i].medien_id;
                    if links {
                        p.trimmen(id, ein0 + dt, aus0, k.medien);
                        aktionen.push(Aktion::TrimVorschau { medien_id, quellzeit: p.clips[i].ein });
                    } else {
                        let mut aus = aus0 + dt;
                        // rechte Kante rastet am Kopf ein
                        let kante = start + (aus - ein0) / tempo;
                        if ((kante - k.kopf).abs() as f32) * self.pps < FANG {
                            aus = (k.kopf - start) * tempo + ein0;
                        }
                        p.trimmen(id, ein0, aus, k.medien);
                        aktionen.push(Aktion::TrimVorschau { medien_id, quellzeit: (p.clips[i].aus - 0.001).max(p.clips[i].ein) });
                    }
                }
                if ende {
                    p.merken_ohne_wirkung_verwerfen();
                    aktionen.push(Aktion::TrimEnde);
                } else {
                    self.ziehen = Some(Ziehen::Trim { id, links, ein0, aus0, x0 });
                }
            }
            Some(Ziehen::Clip { id, x0, bewegt }) => {
                let bewegt = bewegt || (mx - x0).abs() >= 5.0;
                if ende {
                    if bewegt {
                        let ziel = self.einfuege_index(p, mx);
                        p.verschieben(id, ziel);
                    }
                } else {
                    // am Rand mitlaufen
                    if bewegt && mx > self.koerper.rechts() - 30.0 {
                        self.scroll = (self.scroll + 12.0).min(max_scroll);
                    } else if bewegt && mx < self.koerper.x + 30.0 {
                        self.scroll = (self.scroll - 12.0).max(0.0);
                    }
                    self.ziehen = Some(Ziehen::Clip { id, x0, bewegt });
                }
            }
            Some(Ziehen::Frei { id, x0, start0, bewegt }) => {
                let (alt_spur, bild) = p.frei_clip(id).map_or((0, false), |(c, b)| (c.spur, b));
                let bewegt = bewegt || (mx - x0).abs() >= 4.0 || self.spur_bei(bild, ui.e.maus.1).is_some_and(|s| s != alt_spur);
                if bewegt {
                    let mut start = (start0 + ((mx - x0) / self.pps) as f64).max(0.0);
                    // am Kopf und an 0 einrasten
                    if ((start - k.kopf).abs() as f32) * self.pps < FANG {
                        start = k.kopf;
                    }
                    if (start as f32) * self.pps < FANG {
                        start = 0.0;
                    }
                    let spur = self.spur_bei(bild, ui.e.maus.1).unwrap_or(alt_spur);
                    if !p.frei_verschieben(id, start, spur) {
                        // auf der Wunschspur belegt: wenigstens zeitlich mitgehen
                        if let Some(alt) = p.frei_clip(id).map(|(c, _)| c.spur) {
                            p.frei_verschieben(id, start, alt);
                        }
                    }
                }
                if ende {
                    p.merken_ohne_wirkung_verwerfen();
                } else {
                    self.ziehen = Some(Ziehen::Frei { id, x0, start0, bewegt });
                }
            }
            Some(Ziehen::FreiTrim { id, links, ein0, aus0, x0 }) => {
                let tempo = p.frei_clip(id).map_or(1.0, |(c, _)| c.tempo);
                let dt = ((mx - x0) / self.pps) as f64 * tempo;
                if links {
                    p.frei_trimmen(id, ein0 + dt, aus0, medien);
                } else if let Some(c) = p.frei_clip(id).map(|(c, _)| *c) {
                    let mut aus = aus0 + dt;
                    let kante = c.start + (aus - c.ein) / tempo;
                    if ((kante - k.kopf).abs() as f32) * self.pps < FANG {
                        aus = (k.kopf - c.start) * tempo + c.ein;
                    }
                    p.frei_trimmen(id, c.ein, aus, medien);
                }
                if ende {
                    p.merken_ohne_wirkung_verwerfen();
                } else {
                    self.ziehen = Some(Ziehen::FreiTrim { id, links, ein0, aus0, x0 });
                }
            }
            Some(Ziehen::Text { id, x0, start0, bewegt }) => {
                let alt_spur = p.text_clip(id).map_or(0, |c| c.spur);
                let bewegt = bewegt || (mx - x0).abs() >= 4.0 || self.text_spur_bei(ui.e.maus.1).is_some_and(|s| s != alt_spur);
                if bewegt {
                    let mut start = (start0 + ((mx - x0) / self.pps) as f64).max(0.0);
                    if ((start - k.kopf).abs() as f32) * self.pps < FANG {
                        start = k.kopf;
                    }
                    if (start as f32) * self.pps < FANG {
                        start = 0.0;
                    }
                    let spur = self.text_spur_bei(ui.e.maus.1).unwrap_or(alt_spur);
                    if !p.text_verschieben(id, start, spur) {
                        p.text_verschieben(id, start, alt_spur);
                    }
                }
                if ende {
                    p.merken_ohne_wirkung_verwerfen();
                } else {
                    self.ziehen = Some(Ziehen::Text { id, x0, start0, bewegt });
                }
            }
            Some(Ziehen::TextTrim { id, links, start0, ende0, x0 }) => {
                let dt = ((mx - x0) / self.pps) as f64;
                let einrasten = |t: f64| if ((t - k.kopf).abs() as f32) * self.pps < FANG { k.kopf } else { t };
                if links {
                    p.text_trimmen(id, einrasten(start0 + dt), ende0);
                } else {
                    p.text_trimmen(id, start0, einrasten(ende0 + dt));
                }
                if ende {
                    p.merken_ohne_wirkung_verwerfen();
                } else {
                    self.ziehen = Some(Ziehen::TextTrim { id, links, start0, ende0, x0 });
                }
            }
            Some(Ziehen::Zoom) if !ende => self.ziehen = Some(Ziehen::Zoom),
            _ => {}
        }

        // --- Zeichnen
        g.clip(self.koerper);
        self.lineal_zeichnen(ui, lineal, dauer);
        if p.clips.is_empty() {
            let hinweis = if k.von_aussen.is_some() { "Hier loslassen" } else { "Clips hierher ziehen, im Medienbereich doppelklicken oder ＋" };
            g.rund(spur.innen_xy(X0, 0.0), 6.0, ui::PANEL_2.alpha(0.5));
            g.text(hinweis, spur, Stil::ui(12.0).mitte(), ui::LEISE);
        }
        let mut gezogen = None;
        let rechtecke = self.haupt_rechtecke(p, spur);
        for (c, cr) in &rechtecke {
            let (c, cr) = (c, *cr);
            if let Some(Ziehen::Clip { id, x0, bewegt: true }) = &self.ziehen {
                if *id == c.id {
                    gezogen = Some((*c, R::neu(cr.x + mx - x0, cr.y, cr.w, cr.h)));
                    g.rund(cr, 6.0, ui::PANEL_2.alpha(0.6));
                    continue;
                }
            }
            if cr.rechts() < self.koerper.x || cr.x > self.koerper.rechts() {
                continue;
            }
            self.clip_zeichnen(ui, cr, c, medien, film, wellen, 1.0);
        }
        // Uebergaenge: Ueberlappung als Band, Knopf am Schnitt
        if gezogen.is_none() {
            for (i, kr, (x0, x1)) in self.ue_knoepfe(p, spur) {
                let id = p.clips[i].id;
                let gewaehlt = self.ue_auswahl == Some(id);
                let aktiv = p.ueberlappung(i) > 0.0;
                if aktiv {
                    let band = R::neu(x0, spur.y + 3.0, (x1 - x0).max(2.0), spur.h - 6.0);
                    g.rund(band, 3.0, ui::AKZENT.alpha(if gewaehlt { 0.35 } else { 0.2 }));
                    g.rund_rahmen(band, 3.0, ui::AKZENT.alpha(if gewaehlt { 0.9 } else { 0.5 }), 1.0);
                }
                let ueber = ui.ueber(kr.innen(-2.0));
                if aktiv || gewaehlt || ueber {
                    let grund = if gewaehlt || aktiv { ui::AKZENT } else { ui::PANEL_2 };
                    g.rund(kr, 9.0, grund);
                    g.rund_rahmen(kr, 9.0, if gewaehlt { Farbe::hex(0xffffff) } else { Farbe::hex(0x000000).alpha(0.6) }, if gewaehlt { 1.5 } else { 1.0 });
                    g.text(sym::UEBERGANG, kr, Stil::symbol(10.0), if gewaehlt || aktiv { ui::AUF_AKZENT } else { ui::TEXT });
                } else {
                    // unauffaellig: kleiner Punkt, damit man weiss, wo man klicken kann
                    g.rund(R::neu(kr.x + 6.0, kr.y + 6.0, 6.0, 6.0), 3.0, ui::TEXT.alpha(0.45));
                }
            }
        }
        // Einfuegemarke (Clip verschieben oder Medium von aussen)
        let ueber_ton = k.von_aussen.is_some_and(|x| self.ton_ziel((x, ui.e.maus.1)).is_some() || self.ueber_ziel((x, ui.e.maus.1)).is_some());
        let marke_x = match (&gezogen, k.von_aussen) {
            (Some(_), _) => Some(mx),
            (None, Some(x)) if !ueber_ton => Some(x),
            _ => None,
        };
        if let Some(x) = marke_x {
            let i = self.einfuege_index(p, x);
            let mx = rechtecke.get(i).map_or_else(|| self.x(p.haupt_dauer()), |(_, r)| r.x);
            g.rund(R::neu(mx - 1.5, spur.y - 4.0, 3.0, spur.h + 8.0), 1.5, ui::AKZENT);
        }
        if let Some((c, cr)) = gezogen {
            self.clip_zeichnen(ui, cr, &c, medien, film, wellen, 0.85);
        }

        // Tonspuren
        for s in 0..self.ton_n {
            let r = self.ton_r(s);
            g.rund(r, 6.0, ui::PANEL_2.alpha(0.35));
        }
        if p.ton_clips.is_empty() {
            let r = self.ton_r(0);
            g.text("Tonspur – Musik oder abgetrennten Ton hierher ziehen", r, Stil::ui(11.0).mitte(), ui::LEISE.alpha(0.7));
        }
        for c in &p.ton_clips {
            let cr = self.frei_r(c, false);
            if cr.rechts() < self.koerper.x || cr.x > self.koerper.rechts() {
                continue;
            }
            self.ton_clip_zeichnen(ui, cr, c, medien, wellen);
        }
        // Bild-in-Bild-Spuren
        for s in 0..self.ueber_n {
            g.rund(self.ueber_r(s), 6.0, ui::PANEL_2.alpha(0.35));
        }
        if p.ueber_clips.is_empty() {
            let r = self.ueber_r(0);
            g.text("Bild-in-Bild – Video oder Foto hierher ziehen", r, Stil::ui(11.0).mitte(), ui::LEISE.alpha(0.7));
        }
        for c in &p.ueber_clips {
            let cr = self.frei_r(c, true);
            if cr.rechts() < self.koerper.x || cr.x > self.koerper.rechts() {
                continue;
            }
            // wie ein Clip der Hauptspur (Filmstreifen, Name, Ton-Leiste), nur flacher
            let als_clip = Clip { id: c.id, medien_id: c.medien_id, ein: c.ein, aus: c.aus, ton: c.ton, bild: c.bild, tempo: c.tempo, uebergang: Default::default() };
            self.clip_zeichnen(ui, cr, &als_clip, medien, film, wellen, 1.0);
        }
        // Textspuren
        for s in 0..self.text_n {
            g.rund(self.text_r(s), 6.0, ui::PANEL_2.alpha(0.35));
        }
        if p.text_clips.is_empty() {
            g.text("Texte – mit dem Schrift-Knopf oben einen Text am Abspielkopf anlegen", self.text_r(0), Stil::ui(11.0).mitte(), ui::LEISE.alpha(0.7));
        }
        for c in &p.text_clips {
            let cr = self.text_clip_r(c);
            if cr.rechts() < self.koerper.x || cr.x > self.koerper.rechts() {
                continue;
            }
            self.text_clip_zeichnen(ui, cr, c);
        }
        // Einfuegemarke fuer Ton bzw. Bild-in-Bild von aussen
        let ziel = k.von_aussen.and_then(|x| {
            let m = (x, ui.e.maus.1);
            self.ton_ziel(m).map(|(t, s)| (t, self.ton_r(s))).or_else(|| self.ueber_ziel(m).map(|(t, s)| (t, self.ueber_r(s))))
        });
        if let Some((t, r)) = ziel {
            let x = self.x(t);
            g.rund(R::neu(x - 1.5, r.y - 2.0, 3.0, r.h + 4.0), 1.5, ui::AKZENT);
        }
        // Abspielkopf
        let kx = self.x(k.kopf);
        if kx >= self.koerper.x - 1.0 && kx <= self.koerper.rechts() + 1.0 {
            g.linie((kx, lineal.y), (kx, self.koerper.unten()), Farbe::hex(0xffffff), 1.5);
            g.rund(R::neu(kx - 6.0, lineal.y, 12.0, 12.0), 3.0, Farbe::hex(0xffffff));
        }
        g.clip_ende();
        aktionen
    }

    fn kopfzeile(&mut self, ui: &Ui, r: R, k: &mut Kontext) {
        let g = ui.g;
        let kopf = k.kopf;
        let fps = k.fps;
        let p = &mut *k.projekt;
        ui.panel_kopf(r, "Timeline", "");
        let innen = r.innen_xy(12.0, 4.0);
        let n = p.clips.len();
        let info = if n > 0 {
            format!("{n} Clip{} · {}", if n == 1 { "" } else { "s" }, crate::app::timecode(p.dauer(), fps))
        } else {
            String::new()
        };
        g.text(&info, R::neu(innen.x + 80.0, innen.y, 220.0, innen.h), Stil::ui(11.0), ui::LEISE.alpha(0.8));

        // rechts: Zoom
        let bw = 28.0;
        let mut x = innen.rechts();
        let knopf = |x: &mut f32, s: &str, aktiv: bool| -> bool {
            *x -= bw;
            ui.knopf(R::neu(*x, innen.y, bw, innen.h), Some(s), "", KnopfArt::Flach, aktiv)
        };
        if knopf(&mut x, sym::ANPASSEN, n > 0) {
            self.anpassen(p.dauer());
        }
        if knopf(&mut x, sym::ZOOM_EIN, true) {
            self.zoomen(self.pps * 1.5, None, kopf);
        }
        // Zoom-Regler (logarithmisch)
        x -= 96.0;
        let regler = R::neu(x, innen.y, 90.0, innen.h);
        let wert = (self.pps / PPS_MIN).ln() / (PPS_MAX / PPS_MIN).ln();
        if ui.gedrueckt_in(regler) {
            self.ziehen = Some(Ziehen::Zoom);
        }
        if matches!(self.ziehen, Some(Ziehen::Zoom)) {
            let v = ((ui.e.maus.0 - regler.x) / regler.w).clamp(0.0, 1.0);
            self.zoomen(PPS_MIN * (PPS_MAX / PPS_MIN).powf(v), None, kopf);
        }
        let my = regler.y + regler.h / 2.0;
        g.rund(R::neu(regler.x, my - 1.5, regler.w, 3.0), 1.5, ui::RAND);
        g.rund(R::neu(regler.x + regler.w * wert - 5.0, my - 5.0, 10.0, 10.0), 5.0, ui::LEISE);
        if knopf(&mut x, sym::ZOOM_AUS, true) {
            self.zoomen(self.pps / 1.5, None, kopf);
        }

        // links daneben: Bearbeiten
        x -= 16.0;
        if knopf(&mut x, sym::LOESCHEN, self.auswahl.is_some()) {
            if let Some(id) = self.auswahl {
                self.loeschen(p, id);
            }
        }
        if knopf(&mut x, sym::TEXT_NEU, true) {
            self.text_neu(p, kopf);
        }
        if knopf(&mut x, sym::SCHNEIDEN, n > 0 || !p.text_clips.is_empty()) {
            self.teilen(p, kopf);
        }
        // Ton des gewaehlten Video-Clips abtrennen
        let abtrennbar = self.auswahl.and_then(|id| p.clip(id)).is_some_and(|c| {
            !c.ton.stumm && k.medien.iter().any(|m| m.id == c.medien_id && m.audio.is_some() && m.art == crate::medien::Art::Video)
        });
        if knopf(&mut x, sym::TON_ABTRENNEN, abtrennbar) {
            self.ton_abtrennen(p, k.medien);
        }
        x -= 8.0;
        if knopf(&mut x, sym::WIEDERHOLEN, p.kann_wiederholen()) {
            p.wiederholen();
        }
        if knopf(&mut x, sym::RUECKGAENGIG, p.kann_rueckgaengig()) {
            p.rueckgaengig();
        }
    }

    fn frei_r(&self, c: &FreiClip, bild: bool) -> R {
        let r = self.spur_r(bild, c.spur);
        R::neu(self.x(c.start), r.y, (c.dauer() as f32 * self.pps).max(3.0), r.h)
    }

    fn ton_clip_zeichnen(&self, ui: &Ui, cr: R, c: &FreiClip, medien: &[MedienInfo], wellen: &Wellenform) {
        let g = ui.g;
        let farbe = if c.ton.stumm { Farbe::hex(0x2a2f37) } else { Farbe::hex(0x1e3550) };
        g.rund(cr, 6.0, farbe);
        let sicht = R::neu(cr.x.max(self.koerper.x), cr.y, (cr.rechts().min(self.koerper.rechts()) - cr.x.max(self.koerper.x)).max(0.0), cr.h);
        if let Some(w) = wellen.werte(c.medien_id) {
            g.clip(sicht);
            welle_zeichnen(ui, cr.innen_xy(2.0, 4.0), sicht, &w, c.ein, c.aus, c.tempo, c.ton, Farbe::hex(0x6fb3ff).alpha(if c.ton.stumm { 0.3 } else { 0.85 }));
            g.clip_ende();
        }
        // Blenden als Rampen andeuten
        let dauer = c.dauer() as f32;
        for (b, links) in [(c.ton.einblenden as f32, true), (c.ton.ausblenden as f32, false)] {
            if b > 0.0 && dauer > 0.0 {
                let bw = (b / dauer * cr.w).min(cr.w);
                let (a, z) = if links { ((cr.x, cr.unten()), (cr.x + bw, cr.y)) } else { ((cr.rechts() - bw, cr.y), (cr.rechts(), cr.unten())) };
                g.linie(a, z, ui::WARN.alpha(0.9), 1.5);
            }
        }
        if cr.w > 30.0 {
            let m = medien.iter().find(|m| m.id == c.medien_id);
            let laut = if c.ton.stumm { " · stumm".to_string() } else if (c.ton.lautstaerke - 1.0).abs() > 0.005 { format!(" · {:.0} %", c.ton.lautstaerke * 100.0) } else { String::new() };
            let laut = if (c.tempo - 1.0).abs() > 1e-6 { format!(" · {}{laut}", tempo_text(c.tempo)) } else { laut };
            let text = format!("{} · {}{laut}", m.map_or("?", |m| m.name.as_str()), dauer_text(c.dauer()));
            let (tw, _) = g.mass(&text, Stil::ui(10.0), 1000.0);
            let schild = R::neu(cr.x + 4.0, cr.y + 3.0, (tw + 10.0).min(cr.w - 8.0), 14.0);
            g.rund(schild, 3.0, Farbe::hex(0x000000).alpha(0.6));
            g.text(&text, schild.innen_xy(5.0, 0.0), Stil::ui(10.0), ui::TEXT);
        }
        if self.auswahl == Some(c.id) {
            g.rund_rahmen(cr, 6.0, ui::AKZENT, 2.0);
            if cr.w > 3.0 * FANG {
                for gx in [cr.x + 3.0, cr.rechts() - 6.0] {
                    g.rund(R::neu(gx, cr.y + cr.h / 2.0 - 8.0, 3.0, 16.0), 1.5, ui::AKZENT);
                }
            }
        } else if ui.ueber(cr) && self.ziehen.is_none() {
            g.rund_rahmen(cr, 6.0, ui::LEISE.alpha(0.6), 1.0);
        }
    }

    fn text_clip_zeichnen(&self, ui: &Ui, cr: R, c: &TextClip) {
        let g = ui.g;
        g.rund(cr, 6.0, Farbe::hex(0x4a2d5e));
        // Blenden andeuten
        let dauer = c.dauer as f32;
        for (b, links) in [(c.stil.einblenden as f32, true), (c.stil.ausblenden as f32, false)] {
            if b > 0.0 && dauer > 0.0 {
                let bw = (b / dauer * cr.w).min(cr.w);
                let (a, z) = if links { ((cr.x, cr.unten()), (cr.x + bw, cr.y)) } else { ((cr.rechts() - bw, cr.y), (cr.rechts(), cr.unten())) };
                g.linie(a, z, ui::WARN.alpha(0.9), 1.5);
            }
        }
        if cr.w > 24.0 {
            let zeile = c.text.lines().next().unwrap_or("");
            let inhalt = if zeile.trim().is_empty() { "(leer)" } else { zeile };
            let sicht_x = cr.x.max(self.koerper.x);
            let r = R::neu(sicht_x + 8.0, cr.y, (cr.rechts() - sicht_x - 12.0).max(0.0), cr.h);
            g.text(&format!("T  {inhalt}"), r, Stil::ui(11.0), ui::TEXT);
        }
        if self.auswahl == Some(c.id) {
            g.rund_rahmen(cr, 6.0, ui::AKZENT, 2.0);
            if cr.w > 3.0 * FANG {
                for gx in [cr.x + 3.0, cr.rechts() - 6.0] {
                    g.rund(R::neu(gx, cr.y + cr.h / 2.0 - 6.0, 3.0, 12.0), 1.5, ui::AKZENT);
                }
            }
        } else if ui.ueber(cr) && self.ziehen.is_none() {
            g.rund_rahmen(cr, 6.0, ui::LEISE.alpha(0.6), 1.0);
        }
    }

    /// Neuen Text am Kopf anlegen und waehlen
    pub fn text_neu(&mut self, p: &mut Projekt, kopf: f64) -> Option<u32> {
        let stil = self.auswahl.and_then(|id| p.text_clip(id)).map_or(TextStil::default(), |c| c.stil);
        let Some(id) = p.text_einfuegen(kopf, 0, "Text", stil) else {
            self.text_voll = true;
            return None;
        };
        self.text_angelegt = Some(id);
        self.auswahl = Some(id);
        Some(id)
    }

    /// Ausgewaehlten Clip loeschen, Auswahl rueckt nach
    pub fn loeschen(&mut self, p: &mut Projekt, id: u32) {
        if let Some(i) = p.index(id) {
            p.loeschen(id);
            self.auswahl = p.clips.get(i.min(p.clips.len().saturating_sub(1))).map(|c| c.id);
        } else {
            p.entfernen(id);
            self.auswahl = None;
        }
    }

    /// S: gewaehlten Ton- oder Bild-in-Bild-Clip am Kopf teilen, sonst die Hauptspur
    pub fn teilen(&mut self, p: &mut Projekt, kopf: f64) {
        if let Some(t) = self.auswahl.and_then(|id| p.text_clip(id)).filter(|c| c.start < kopf && c.ende() > kopf).map(|c| c.id) {
            if let Some(neu) = p.text_teilen(t, kopf) {
                self.auswahl = Some(neu);
            }
            return;
        }
        let frei = self.auswahl.and_then(|id| p.frei_clip(id).map(|(c, _)| *c)).filter(|c| c.start < kopf && c.ende() > kopf);
        let neu = match frei {
            Some(c) => p.frei_teilen(c.id, kopf),
            None => p.teilen(kopf),
        };
        if neu.is_some() {
            self.auswahl = neu;
        }
    }

    /// Ton des gewaehlten Video-Clips auf eine Tonspur legen
    pub fn ton_abtrennen(&mut self, p: &mut Projekt, medien: &[MedienInfo]) {
        if let Some(t) = self.auswahl.and_then(|id| p.ton_abtrennen(id, medien)) {
            self.auswahl = Some(t);
        }
    }

    fn clip_zeichnen(&self, ui: &Ui, cr: R, c: &crate::projekt::Clip, medien: &[MedienInfo], film: &Filmstreifen, wellen: &Wellenform, deckkraft: f32) {
        let g = ui.g;
        let m = medien.iter().find(|m| m.id == c.medien_id);
        g.rund(cr, 6.0, Farbe::hex(0x1f3b3a).alpha(deckkraft));
        // Filmstreifen
        let innen = cr.innen_xy(1.0, 4.0);
        let sicht = R::neu(innen.x.max(self.koerper.x), innen.y, (innen.rechts().min(self.koerper.rechts()) - innen.x.max(self.koerper.x)).max(0.0), innen.h);
        if sicht.w > 0.0 {
            if let Some(v) = film.verhaeltnis(c.medien_id) {
                let tw = (innen.h * v).max(8.0);
                g.clip(sicht);
                let erste = ((sicht.x - innen.x) / tw).floor().max(0.0);
                let mut x = innen.x + erste * tw;
                while x < sicht.rechts() {
                    let tq = (c.ein + ((x - innen.x + tw / 2.0) / self.pps) as f64 * c.tempo).min(c.aus);
                    if let Some((bw, bh, j, bild)) = film.bild(c.medien_id, tq) {
                        g.bgra_zeichnen((c.medien_id, j), bw, bh, &bild, R::neu(x, innen.y, tw, innen.h));
                    }
                    x += tw;
                }
                g.clip_ende();
            }
        }
        // Ton des Clips als Leiste unten (abgetrennt/stumm: Hinweis statt Welle)
        if m.is_some_and(|m| m.audio.is_some()) && sicht.w > 0.0 {
            let leiste = R::neu(cr.x + 1.0, cr.unten() - 18.0, cr.w - 2.0, 14.0);
            g.clip(R::neu(sicht.x, leiste.y, sicht.w, leiste.h));
            g.flaeche(leiste, Farbe::hex(0x000000).alpha(0.55));
            if c.ton.stumm {
                g.text("Ton aus", leiste.innen_xy(6.0, 0.0), Stil::ui(9.5), ui::LEISE);
            } else if let Some(w) = wellen.werte(c.medien_id) {
                welle_zeichnen(ui, leiste, sicht, &w, c.ein, c.aus, c.tempo, c.ton, ui::AKZENT.alpha(0.8));
            }
            g.clip_ende();
        }
        // Name + Dauer
        if cr.w > 30.0 {
            let laut = if !c.ton.stumm && (c.ton.lautstaerke - 1.0).abs() > 0.005 { format!(" · {:.0} %", c.ton.lautstaerke * 100.0) } else { String::new() };
            let laut = if (c.tempo - 1.0).abs() > 1e-6 { format!(" · {}{laut}", tempo_text(c.tempo)) } else { laut };
            let text = format!("{} · {}{laut}", m.map_or("?", |m| m.name.as_str()), dauer_text(c.dauer()));
            let (tw, _) = g.mass(&text, Stil::ui(10.5), 1000.0);
            let schild = R::neu(cr.x + 4.0, cr.y + 4.0, (tw + 10.0).min(cr.w - 8.0), 16.0);
            g.rund(schild, 3.0, Farbe::hex(0x000000).alpha(0.65));
            g.text(&text, schild.innen_xy(5.0, 0.0), Stil::ui(10.5), ui::TEXT);
        }
        let gewaehlt = self.auswahl == Some(c.id);
        if gewaehlt {
            g.rund_rahmen(cr, 6.0, ui::AKZENT, 2.0);
            // Griffe zum Trimmen
            if cr.w > 3.0 * FANG {
                for gx in [cr.x + 3.0, cr.rechts() - 6.0] {
                    g.rund(R::neu(gx, cr.y + cr.h / 2.0 - 10.0, 3.0, 20.0), 1.5, ui::AKZENT);
                }
            }
        } else if ui.ueber(cr) && self.ziehen.is_none() {
            g.rund_rahmen(cr, 6.0, ui::LEISE.alpha(0.6), 1.0);
        }
    }

    fn lineal_zeichnen(&self, ui: &Ui, r: R, _dauer: f64) {
        let g = ui.g;
        const SCHRITTE: [f64; 17] = [1.0 / 30.0, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0];
        let gross = SCHRITTE.iter().copied().find(|s| *s as f32 * self.pps >= 90.0).unwrap_or(3600.0);
        let klein = gross / if gross >= 1.0 && (gross % 5.0).abs() < 1e-9 { 5.0 } else { 2.0 };
        let t0 = (self.t(r.x) / klein).floor().max(0.0) * klein;
        let mut i = 0;
        loop {
            let t = t0 + i as f64 * klein;
            let x = self.x(t);
            if x > r.rechts() {
                break;
            }
            i += 1;
            let ist_gross = ((t / gross) - (t / gross).round()).abs() < 1e-6;
            let y0 = if ist_gross { r.y + 12.0 } else { r.y + 18.0 };
            g.linie((x.round() + 0.5, y0), (x.round() + 0.5, r.unten()), Farbe::hex(0x3a3f49), 1.0);
            if ist_gross {
                g.text(&lineal_text(t, gross), R::neu(x + 3.0, r.y, 80.0, 12.0), Stil::mono(9.5), ui::LEISE);
            }
        }
    }
}

/// Tempo als Text, z. B. "1,5×"
pub fn tempo_text(t: f64) -> String {
    let s = format!("{t:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{}×", s.replace('.', ","))
}

fn dauer_text(s: f64) -> String {
    let m = (s / 60.0).floor();
    let r = s - m * 60.0;
    if m > 0.0 {
        format!("{}:{:04.1}", m as u64, r).replace('.', ",")
    } else {
        format!("{r:.1}s").replace('.', ",")
    }
}

fn lineal_text(t: f64, schritt: f64) -> String {
    let h = (t / 3600.0).floor() as u64;
    let m = ((t % 3600.0) / 60.0).floor() as u64;
    let s = t % 60.0;
    let ss = if schritt < 1.0 {
        if schritt < 0.1 { format!("{s:05.2}") } else { format!("{s:04.1}") }
    } else {
        format!("{:02}", s.round() as u64)
    };
    if h > 0 { format!("{h}:{m:02}:{ss}") } else { format!("{m}:{ss}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte() {
        assert_eq!(dauer_text(5.0), "5,0s");
        assert_eq!(dauer_text(65.25), "1:05,2");
        assert_eq!(lineal_text(90.0, 10.0), "1:30");
        assert_eq!(lineal_text(1.5, 0.5), "0:01.5");
    }
}

/// Wellenform (Spitzenwerte je 10 ms) fuer den Quellbereich `ein..aus` in `r`,
/// nur der sichtbare Teil. Hoehe folgt Lautstaerke und Blenden.
#[allow(clippy::too_many_arguments)]
/// `tempo`: Blenden sind in Timeline-Sekunden angegeben
fn welle_zeichnen(ui: &Ui, r: R, sicht: R, werte: &[u8], ein: f64, aus: f64, tempo: f64, ton: crate::projekt::TonEinst, farbe: Farbe) {
    let dauer = aus - ein;
    if dauer <= 0.0 || r.w <= 0.0 || werte.is_empty() {
        return;
    }
    let form = crate::projekt::TonEinst { stumm: false, ..ton };
    let schritt = 2.0f32;
    let mitte = r.y + r.h / 2.0;
    let mut x = r.x.max(sicht.x).floor();
    let x1 = r.rechts().min(sicht.rechts());
    while x < x1 {
        let ta = ein + ((x - r.x) / r.w) as f64 * dauer;
        let tb = ein + ((x + schritt - r.x) / r.w) as f64 * dauer;
        let ia = (ta * PRO_SEKUNDE) as usize;
        let ib = ((tb * PRO_SEKUNDE).ceil() as usize).max(ia + 1).min(werte.len());
        if ia >= werte.len() {
            break;
        }
        let v = werte[ia..ib].iter().copied().max().unwrap_or(0) as f32 / 255.0;
        let h = ((v * form.faktor((ta - ein) / tempo, dauer / tempo)).min(1.0) * r.h / 2.0).max(0.5);
        ui.g.flaeche(R::neu(x, mitte - h, schritt - 0.6, 2.0 * h), farbe);
        x += schritt;
    }
}
