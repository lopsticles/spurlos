//! Timeline-Ansicht der magnetischen Hauptspur: Lineal, Clips mit Filmstreifen,
//! Abspielkopf. Bedienung mit der Maus (Kopf setzen/scrubben, Clip ziehen =
//! verschieben, Kanten ziehen = trimmen, Strg+Rad = Zoom, Rad = Bildlauf).
//! Gezeichnet im Sofort-Modus wie alle Bedienelemente (ui.rs).

use crate::filmstreifen::Filmstreifen;
use crate::grafik::{Farbe, Stil, R};
use crate::medien::MedienInfo;
use crate::projekt::Projekt;
use crate::ui::{self, sym, KnopfArt, Ui};

/// Linker Rand vor 0 s
const X0: f32 = 16.0;
const LINEAL_H: f32 = 24.0;
const SPUR_H: f32 = 64.0;
/// Fangbereich der Kanten und des Kopfes (DIP)
const FANG: f32 = 8.0;
const PPS_MIN: f32 = 0.5;
const PPS_MAX: f32 = 400.0;

enum Ziehen {
    Kopf,
    Trim { id: u32, links: bool, ein0: f64, aus0: f64, x0: f32 },
    Clip { id: u32, x0: f32, bewegt: bool },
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
    ziehen: Option<Ziehen>,
    /// Innenbereich des letzten Bildes (fuer Einfuegen von aussen, Anpassen)
    koerper: R,
}

impl Default for Zeitleiste {
    fn default() -> Self {
        Zeitleiste { pps: 40.0, scroll: 0.0, auswahl: None, ziehen: None, koerper: R::default() }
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

    /// Einfuegestelle (Index) fuer die Maus-x
    pub fn einfuege_index(&self, p: &Projekt, x: f32) -> usize {
        let mut s = 0.0;
        for (i, c) in p.clips.iter().enumerate() {
            if x < self.x(s + c.dauer() / 2.0) {
                return i;
            }
            s += c.dauer();
        }
        p.clips.len()
    }

    pub fn zoomen(&mut self, pps: f32, anker_x: Option<f32>, kopf: f64) {
        let pps = pps.clamp(PPS_MIN, PPS_MAX);
        let ax = anker_x.unwrap_or_else(|| self.x(kopf).clamp(self.koerper.x, self.koerper.rechts()));
        let t_anker = self.t(ax);
        self.pps = pps;
        self.scroll = (X0 + t_anker as f32 * pps - (ax - self.koerper.x)).max(0.0);
    }

    pub fn anpassen(&mut self, dauer: f64) {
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
        if self.auswahl.is_some_and(|id| k.projekt.index(id).is_none()) {
            self.auswahl = None;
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

        let lineal = R::neu(self.koerper.x, self.koerper.y, self.koerper.w, LINEAL_H);
        let spur = R::neu(self.koerper.x, lineal.unten() + 8.0, self.koerper.w, SPUR_H);

        // --- Maus druecken
        if ui.gedrueckt_in(self.koerper) {
            aktionen.push(Aktion::Fokus);
            let m = ui.e.maus;
            let mut treffer = None;
            let mut s = 0.0;
            for c in &p.clips {
                let cr = R::neu(self.x(s), spur.y, (c.dauer() as f32 * self.pps).max(3.0), spur.h);
                if cr.enthaelt(m) {
                    treffer = Some((*c, cr));
                }
                s += c.dauer();
            }
            match treffer {
                Some((c, cr)) => {
                    self.auswahl = Some(c.id);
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
                    let dt = ((mx - x0) / self.pps) as f64;
                    let medien_id = p.clips[i].medien_id;
                    if links {
                        p.trimmen(id, ein0 + dt, aus0, k.medien);
                        aktionen.push(Aktion::TrimVorschau { medien_id, quellzeit: p.clips[i].ein });
                    } else {
                        let mut aus = aus0 + dt;
                        // rechte Kante rastet am Kopf ein
                        let kante = start + (aus - ein0);
                        if ((kante - k.kopf).abs() as f32) * self.pps < FANG {
                            aus = k.kopf - start + ein0;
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
        let mut s = 0.0;
        let mut gezogen = None;
        for c in &p.clips {
            let cr = R::neu(self.x(s), spur.y, (c.dauer() as f32 * self.pps).max(3.0), spur.h);
            s += c.dauer();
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
            self.clip_zeichnen(ui, cr, c, medien, film, 1.0);
        }
        // Einfuegemarke (Clip verschieben oder Medium von aussen)
        let marke_x = match (&gezogen, k.von_aussen) {
            (Some(_), _) => Some(mx),
            (None, Some(x)) => Some(x),
            _ => None,
        };
        if let Some(x) = marke_x {
            let i = self.einfuege_index(p, x);
            let mx = self.x(p.start(i));
            g.rund(R::neu(mx - 1.5, spur.y - 4.0, 3.0, spur.h + 8.0), 1.5, ui::AKZENT);
        }
        if let Some((c, cr)) = gezogen {
            self.clip_zeichnen(ui, cr, &c, medien, film, 0.85);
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
        if knopf(&mut x, sym::SCHNEIDEN, n > 0) {
            if let Some(id) = p.teilen(kopf) {
                self.auswahl = Some(id);
            }
        }
        x -= 8.0;
        if knopf(&mut x, sym::WIEDERHOLEN, p.kann_wiederholen()) {
            p.wiederholen();
        }
        if knopf(&mut x, sym::RUECKGAENGIG, p.kann_rueckgaengig()) {
            p.rueckgaengig();
        }
    }

    /// Ausgewaehlten Clip loeschen, Auswahl rueckt nach
    pub fn loeschen(&mut self, p: &mut Projekt, id: u32) {
        let Some(i) = p.index(id) else { return };
        p.loeschen(id);
        self.auswahl = p.clips.get(i.min(p.clips.len().saturating_sub(1))).map(|c| c.id);
    }

    fn clip_zeichnen(&self, ui: &Ui, cr: R, c: &crate::projekt::Clip, medien: &[MedienInfo], film: &Filmstreifen, deckkraft: f32) {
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
                    let tq = (c.ein + ((x - innen.x + tw / 2.0) / self.pps) as f64).min(c.aus);
                    if let Some((bw, bh, j, bild)) = film.bild(c.medien_id, tq) {
                        g.bgra_zeichnen((c.medien_id, j), bw, bh, &bild, R::neu(x, innen.y, tw, innen.h));
                    }
                    x += tw;
                }
                g.clip_ende();
            }
        }
        // Name + Dauer
        if cr.w > 30.0 {
            let text = format!("{} · {}", m.map_or("?", |m| m.name.as_str()), dauer_text(c.dauer()));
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
