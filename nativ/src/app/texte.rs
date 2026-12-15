//! Texte (Stufe 6b): Bedienung im Vorschaubild (waehlen, verschieben, Groesse an der
//! Ecke, Doppelklick = bearbeiten) und der Reiter "Text" in den Eigenschaften.
//! Gerendert wird mit `Grafik::text_zeichnen` – derselbe Renderer wie im Export.

use super::{App, Belegung, Bereich};
use crate::grafik::{Farbe, Stil, R};
use crate::projekt::{TextClip, TextStil, SCHRIFTEN, TEXT_GROESSE_MAX, TEXT_GROESSE_MIN};
use crate::ui::{self, KnopfArt, ReglerPhase, Taste, Ui};

/// Text im Vorschaubild ziehen
#[derive(Clone, Copy)]
pub(super) struct TextZug {
    id: u32,
    /// an einer Ecke: Groesse aendern, sonst verschieben
    groesse: bool,
    maus0: (f32, f32),
    stil0: TextStil,
    mitte: (f32, f32),
    abstand0: f32,
}

/// Farben zur Auswahl
const FARBEN: [u32; 8] = [0xffffff, 0x000000, 0xffd400, 0xff3b30, 0xff9500, 0x34c759, 0x0a84ff, 0xff2d92];
/// Hoechstlaenge eines Textes (Zeichen)
const TEXT_MAX: usize = 500;

impl App {
    /// Zeit, die das Vorschaubild gerade zeigt
    fn vorschau_zeit(&self) -> f64 {
        match (&self.player, &self.belegung) {
            (Some(p), Some(Belegung::Timeline(_))) => p.position(),
            _ => self.kopf,
        }
    }

    /// Sichtbare Texte mit Kasten (DIPs) und Deckkraft. Fuellt nebenbei den Bildspeicher
    /// der Grafik, darum ausserhalb eines `clip` aufrufen. Der gewaehlte Text erscheint
    /// auch ausserhalb seiner Zeit, dann blass – sonst saehe man beim Einstellen nichts.
    /// Beim Abspielen nicht: dann zeigt die Vorschau genau das, was exportiert wird.
    fn text_kaesten(&self, ui: &Ui, f: R) -> Vec<(TextClip, R, f32)> {
        let t = self.vorschau_zeit();
        let laeuft = self.player.as_ref().is_some_and(|p| p.laeuft());
        let mut liste: Vec<&TextClip> = self
            .projekt
            .text_clips
            .iter()
            .filter(|c| (t >= c.start && t < c.ende()) || (!laeuft && Some(c.id) == self.zl.auswahl))
            .collect();
        liste.sort_by_key(|c| c.spur);
        liste
            .into_iter()
            .filter_map(|c| {
                let r = ui.g.text_zeichnen(&c.text, &c.stil, f, 0.0)?;
                let d = if t >= c.start && t < c.ende() { c.deckkraft_bei(t - c.start) } else { 0.35 * c.stil.deckkraft };
                Some((c.clone(), r, d))
            })
            .collect()
    }

    /// Maus auf Texten im Vorschaubild. Liefert die Texte zum Zeichnen (nach dem
    /// Ziehschritt) und ob die Maus hier gedrueckt wurde (dann nicht an Bild-in-Bild weiter).
    pub(super) fn texte_maus(&mut self, ui: &Ui, f: R) -> (Vec<(TextClip, R, f32)>, bool, (bool, bool)) {
        let ecken = |r: R| [(r.x, r.y), (r.rechts(), r.y), (r.x, r.unten()), (r.rechts(), r.unten())];
        let mut genommen = false;
        if self.text_zug.is_none() && self.vorschau_zug.is_none() && ui.gedrueckt_in(f.innen(-10.0)) {
            let kaesten = self.text_kaesten(ui, f);
            let m = ui.e.maus;
            let an_ecke = |r: R| ecken(r).iter().any(|e| (m.0 - e.0).abs() <= 9.0 && (m.1 - e.1).abs() <= 9.0);
            let gewaehlt = kaesten.iter().find(|k| Some(k.0.id) == self.zl.auswahl && an_ecke(k.1)).map(|k| (k, true));
            let treffer = gewaehlt.or_else(|| kaesten.iter().rev().find(|k| k.1.enthaelt(m)).map(|k| (k, false)));
            if let Some(((c, r, _), groesse)) = treffer {
                genommen = true;
                if ui.doppel_in(*r) {
                    self.zl.auswahl = Some(c.id);
                    self.text_bearbeiten(Some(c.id));
                } else {
                    self.projekt.merken();
                    self.zl.auswahl = Some(c.id);
                    self.fokus = Bereich::Timeline;
                    self.reiter = super::Reiter::Text;
                    let mitte = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                    let abstand0 = (m.0 - mitte.0).hypot(m.1 - mitte.1).max(1.0);
                    self.text_zug = Some(TextZug { id: c.id, groesse, maus0: m, stil0: c.stil, mitte, abstand0 });
                }
            }
        }
        let mut einrasten = (false, false);
        if let Some(z) = self.text_zug {
            let m = ui.e.maus;
            let mut s = z.stil0;
            if z.groesse {
                s.groesse = (z.stil0.groesse * (m.0 - z.mitte.0).hypot(m.1 - z.mitte.1) / z.abstand0).clamp(TEXT_GROESSE_MIN, TEXT_GROESSE_MAX);
            } else {
                s.x = z.stil0.x + (m.0 - z.maus0.0) / f.w.max(1.0);
                s.y = z.stil0.y + (m.1 - z.maus0.1) / f.h.max(1.0);
                if ((s.x - 0.5) * f.w).abs() < 6.0 {
                    s.x = 0.5;
                    einrasten.0 = true;
                }
                if ((s.y - 0.5) * f.h).abs() < 6.0 {
                    s.y = 0.5;
                    einrasten.1 = true;
                }
            }
            if let Some(c) = self.projekt.text_clip(z.id).cloned() {
                self.projekt.text_setzen(z.id, &c.text, s);
            }
            if ui.e.losgelassen || !ui.e.links_unten {
                self.projekt.merken_ohne_wirkung_verwerfen();
                self.text_zug = None;
            }
        }
        (self.text_kaesten(ui, f), genommen, einrasten)
    }

    /// Texte zeichnen (innerhalb des Bild-`clip`; die Bilder liegen schon bereit)
    pub(super) fn texte_zeichnen(&self, ui: &Ui, f: R, kaesten: &[(TextClip, R, f32)]) {
        for (c, _, d) in kaesten {
            ui.g.text_zeichnen(&c.text, &c.stil, f, *d);
        }
    }

    /// Rahmen um den gewaehlten Text (ausserhalb des `clip`)
    pub(super) fn texte_rahmen(&self, ui: &Ui, kaesten: &[(TextClip, R, f32)]) {
        let g = ui.g;
        if self.player.as_ref().is_some_and(|p| p.laeuft()) {
            return;
        }
        if let Some((_, r, _)) = kaesten.iter().find(|k| Some(k.0.id) == self.zl.auswahl) {
            g.rund_rahmen(*r, 0.0, ui::AKZENT, 1.5);
            for (x, y) in [(r.x, r.y), (r.rechts(), r.y), (r.x, r.unten()), (r.rechts(), r.unten())] {
                let k = R::neu(x - 5.0, y - 5.0, 10.0, 10.0);
                g.flaeche(k, ui::AKZENT);
                g.rund_rahmen(k, 0.0, Farbe::hex(0x000000), 1.0);
            }
        } else if let Some((_, r, _)) = kaesten.iter().rev().find(|k| ui.ueber(k.1) && self.text_zug.is_none()) {
            g.rund_rahmen(*r, 0.0, ui::TEXT.alpha(0.5), 1.0);
        }
    }

    /// Texteingabe beginnen (Some) oder beenden (None)
    pub(super) fn text_bearbeiten(&mut self, id: Option<u32>) {
        if self.text_eingabe == id {
            return;
        }
        if self.text_eingabe.is_some() {
            self.projekt.merken_ohne_wirkung_verwerfen();
        }
        if id.is_some() {
            self.projekt.merken();
            self.reiter = super::Reiter::Text;
        }
        self.text_platzhalter = false;
        self.text_eingabe = id;
        // Schreibmarke ans Ende des Textes
        self.text_marke = id.and_then(|i| self.projekt.text_clip(i)).map_or(0, |c| c.text.chars().count());
    }

    /// Jedes Bild: Eingabe beenden, wenn der Text nicht mehr gewaehlt ist
    pub(super) fn text_eingabe_pruefen(&mut self) {
        if let Some(id) = self.text_eingabe {
            if self.zl.auswahl != Some(id) || self.projekt.text_clip(id).is_none() {
                self.text_bearbeiten(None);
            }
        }
    }

    /// Stil aendern als ein Rueckgaengig-Schritt (Klick)
    fn stil_klick(&mut self, c: &TextClip, s: TextStil) {
        if s != c.stil {
            if self.text_eingabe.is_none() {
                self.projekt.merken();
            }
            self.projekt.text_setzen(c.id, &c.text, s);
        }
    }

    /// Reiter "Text" in den Eigenschaften
    pub(super) fn text_regler(&mut self, ui: &Ui, r: R, id: u32) {
        let g = ui.g;
        let Some(c) = self.projekt.text_clip(id).cloned() else { return };
        let s = c.stil;
        let mut y = r.y;
        let titel = |t: &str, y: &mut f32| {
            *y += 4.0;
            g.text(t, R::neu(r.x, *y, r.w, 18.0), Stil::ui(11.0), ui::LEISE);
            *y += 20.0;
        };

        // --- Texteingabe
        titel("TEXT", &mut y);
        let feld = R::neu(r.x, y, r.w, 56.0);
        let bearbeitet = self.text_eingabe == Some(id);
        if ui.e.gedrueckt && feld.enthaelt(ui.e.druck) {
            self.text_bearbeiten(Some(id));
        } else if bearbeitet && ui.e.gedrueckt && !ui.e.doppel && !feld.enthaelt(ui.e.druck) {
            // Klick daneben beendet die Eingabe (der Doppelklick im Bild beginnt sie)
            self.text_bearbeiten(None);
        }
        let bearbeitet = self.text_eingabe == Some(id);
        if bearbeitet {
            let mut t = c.text.clone();
            if self.text_platzhalter && (!ui.e.zeichen.is_empty() || matches!(ui.e.taste, Some(Taste::Zurueck | Taste::Entf))) {
                t.clear();
                self.text_marke = 0;
                self.text_platzhalter = false;
            }
            if ui.e.taste == Some(Taste::Esc) {
                self.text_bearbeiten(None);
            } else {
                eingabe_anwenden(&mut t, &mut self.text_marke, &ui.e.zeichen, ui.e.taste);
            }
            if t != c.text {
                self.projekt.text_setzen(id, &t, s);
            }
        }
        let bearbeitet = self.text_eingabe == Some(id);
        let text = self.projekt.text_clip(id).map_or(String::new(), |c| c.text.clone());
        g.rund(feld, 6.0, ui::HINTERGRUND);
        g.rund_rahmen(feld, 6.0, if bearbeitet { ui::AKZENT } else if ui.ueber(feld) { ui::LEISE } else { ui::RAND }, 1.0);
        let anzeige = if bearbeitet {
            let m = self.text_marke.min(text.chars().count());
            let mut a: String = text.chars().take(m).collect();
            a.push('▏');
            a.extend(text.chars().skip(m));
            a
        } else if text.is_empty() {
            "Hier klicken und tippen …".into()
        } else {
            text.clone()
        };
        g.clip(feld.innen(2.0));
        g.text(&anzeige, feld.innen_xy(10.0, 6.0), Stil::ui(13.0).umbrechen(), if text.is_empty() && !bearbeitet { ui::LEISE } else { ui::TEXT });
        g.clip_ende();
        y += 60.0;
        if bearbeitet {
            g.text("Enter = neue Zeile · Esc = fertig", R::neu(r.x, y, r.w, 16.0), Stil::ui(10.5), ui::AKZENT);
        }
        y += 20.0;

        // --- Schrift: Name mit Pfeilen
        let zeile = R::neu(r.x, y, r.w, 28.0);
        let (links, rest) = zeile.links_ab(30.0);
        let (rechts, mitte) = rest.rechts_ab(30.0);
        let n = SCHRIFTEN.len() as u8;
        if ui.knopf(links, Some("\u{E76B}"), "", KnopfArt::Normal, true) {
            self.stil_klick(&c, TextStil { schrift: (s.schrift + n - 1) % n, ..s });
        }
        g.text(SCHRIFTEN[s.schrift as usize % SCHRIFTEN.len()], mitte, Stil::ui(12.5).mitte(), ui::TEXT);
        if ui.knopf(rechts, Some("\u{E76C}"), "", KnopfArt::Normal, true) {
            self.stil_klick(&c, TextStil { schrift: (s.schrift + 1) % n, ..s });
        }
        y += 34.0;
        // Fett, Kursiv | links, mittig, rechts (Symbole)
        let symbole: [(&str, bool); 5] = [("\u{E8DD}", s.fett), ("\u{E8DB}", s.kursiv), ("\u{E8E4}", s.ausrichtung == 0), ("\u{E8E3}", s.ausrichtung == 1), ("\u{E8E2}", s.ausrichtung == 2)];
        let bw = (r.w - 4.0 * 4.0 - 8.0) / 5.0;
        for (i, (sym, an)) in symbole.iter().enumerate() {
            let x = r.x + i as f32 * (bw + 4.0) + if i >= 2 { 8.0 } else { 0.0 };
            if ui.knopf(R::neu(x, y, bw, 28.0), Some(sym), "", if *an { KnopfArt::Primaer } else { KnopfArt::Normal }, true) {
                let neu = match i {
                    0 => TextStil { fett: !s.fett, ..s },
                    1 => TextStil { kursiv: !s.kursiv, ..s },
                    a => TextStil { ausrichtung: a as u8 - 2, ..s },
                };
                self.stil_klick(&c, neu);
            }
        }
        y += 34.0;
        // Schatten, Kasten
        let bw = (r.w - 4.0) / 2.0;
        for (i, (name, an)) in [("Schatten", s.schatten), ("Kasten", s.hintergrund)].iter().enumerate() {
            if ui.knopf(R::neu(r.x + i as f32 * (bw + 4.0), y, bw, 28.0), None, name, if *an { KnopfArt::Primaer } else { KnopfArt::Normal }, true) {
                let neu = if i == 0 { TextStil { schatten: !s.schatten, ..s } } else { TextStil { hintergrund: !s.hintergrund, ..s } };
                self.stil_klick(&c, neu);
            }
        }
        y += 36.0;
        // Farbe (und Kastenfarbe)
        let farbzeile = |y: f32, aktuell: u32| -> Option<u32> {
            let fw = ((r.w - 84.0) / FARBEN.len() as f32).min(26.0);
            let mut gewaehlt = None;
            for (i, f) in FARBEN.iter().enumerate() {
                let k = R::neu(r.x + 84.0 + i as f32 * fw, y + 2.0, fw - 4.0, 20.0);
                g.rund(k, 4.0, Farbe::hex(*f));
                let an = *f == aktuell;
                g.rund_rahmen(k.innen(-2.0), 5.0, if an { ui::AKZENT } else if ui.ueber(k) { ui::LEISE } else { ui::RAND }, if an { 2.0 } else { 1.0 });
                if ui.klick(k) {
                    gewaehlt = Some(*f);
                }
            }
            gewaehlt
        };
        g.text("Farbe", R::neu(r.x, y, 84.0, 24.0), Stil::ui(12.0), ui::LEISE);
        if let Some(f) = farbzeile(y, s.farbe) {
            self.stil_klick(&c, TextStil { farbe: f, ..s });
        }
        y += 30.0;
        if s.hintergrund {
            g.text("Kasten", R::neu(r.x, y, 84.0, 24.0), Stil::ui(12.0), ui::LEISE);
            if let Some(f) = farbzeile(y, s.hg_farbe) {
                self.stil_klick(&c, TextStil { hg_farbe: f, ..s });
            }
            y += 30.0;
        }

        // --- Regler
        let prozent = |v: f32| format!("{:.0} %", v * 100.0);
        let sek = |v: f32| format!("{v:.1} s");
        let grund = TextStil::default();
        let mut regler: Vec<(&str, f32, f32, f32, f32, String, u8)> = vec![
            ("Größe", s.groesse, TEXT_GROESSE_MIN, 0.25, grund.groesse, prozent(s.groesse), 0),
            ("Deckkraft", s.deckkraft, 0.0, 1.0, 1.0, prozent(s.deckkraft), 1),
            ("Einblenden", s.einblenden as f32, 0.0, 3.0, 0.0, sek(s.einblenden as f32), 2),
            ("Ausblenden", s.ausblenden as f32, 0.0, 3.0, 0.0, sek(s.ausblenden as f32), 3),
        ];
        if s.hintergrund {
            regler.insert(2, ("Kasten", s.hg_deckkraft, 0.0, 1.0, grund.hg_deckkraft, prozent(s.hg_deckkraft), 4));
        }
        y += 4.0;
        for (name, wert, min, max, grundwert, anzeige, art) in regler {
            let zeile = R::neu(r.x, y, r.w, 24.0);
            let (kr, rest) = zeile.links_ab(84.0);
            let (wr, rr) = rest.rechts_ab(50.0);
            g.text(name, kr, Stil::ui(12.0), ui::LEISE);
            g.text(&anzeige, wr, Stil::ui(11.5).rechts(), ui::TEXT);
            let neu = if ui.doppel_in(rr) {
                self.projekt.merken();
                Some((grundwert, ReglerPhase::Ende))
            } else {
                ui.regler(rr, wert.min(max), min, max).map(|(v, p)| {
                    let v = if art >= 2 && art <= 3 { (v * 10.0).round() / 10.0 } else { (v * 100.0).round() / 100.0 };
                    (if art == 0 { v.max(TEXT_GROESSE_MIN) } else { v }, p)
                })
            };
            if let Some((v, phase)) = neu {
                if phase == ReglerPhase::Start && self.text_eingabe.is_none() {
                    self.projekt.merken();
                }
                let mut n = self.projekt.text_clip(id).map_or(s, |c| c.stil);
                match art {
                    0 => n.groesse = v,
                    1 => n.deckkraft = v,
                    2 => n.einblenden = v as f64,
                    3 => n.ausblenden = v as f64,
                    _ => n.hg_deckkraft = v,
                }
                let t = self.projekt.text_clip(id).map_or(String::new(), |c| c.text.clone());
                self.projekt.text_setzen(id, &t, n);
                if phase == ReglerPhase::Ende && self.text_eingabe.is_none() {
                    self.projekt.merken_ohne_wirkung_verwerfen();
                }
            }
            y += 28.0;
        }

        // --- Lage: oben, mittig, unten (waagrecht mittig)
        y += 4.0;
        g.text("Lage", R::neu(r.x, y, 44.0, 28.0), Stil::ui(12.0), ui::LEISE);
        let bw = (r.w - 44.0 - 2.0 * 4.0) / 3.0;
        for (i, (name, ly)) in [("Oben", 0.12f32), ("Mitte", 0.5), ("Unten", 0.88)].iter().enumerate() {
            let k = R::neu(r.x + 44.0 + i as f32 * (bw + 4.0), y, bw, 28.0);
            if ui.knopf(k, None, name, KnopfArt::Normal, s.x != 0.5 || s.y != *ly) {
                self.stil_klick(&c, TextStil { x: 0.5, y: *ly, ..s });
            }
        }
        y += 38.0;
        if y + 34.0 < r.unten() {
            g.text("Im Bild: ziehen = verschieben, Ecke = Größe, Doppelklick = Text ändern.", R::neu(r.x, y, r.w, 34.0), Stil::ui(11.0).umbrechen(), ui::LEISE);
        }
    }
}

/// Getippte Zeichen und Tasten auf den Text anwenden. `marke` = Schreibmarke in
/// Zeichen (nicht Bytes), wird mitgefuehrt und auf den Text begrenzt.
fn eingabe_anwenden(t: &mut String, marke: &mut usize, zeichen: &[char], taste: Option<Taste>) {
    let mut z: Vec<char> = t.chars().collect();
    let mut m = (*marke).min(z.len());
    for &c in zeichen {
        if z.len() < TEXT_MAX {
            z.insert(m, c);
            m += 1;
        }
    }
    // Anfang der Zeile, in der Position p liegt
    let zeilenanfang = |z: &[char], p: usize| z[..p].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1);
    let zeilenende = |z: &[char], p: usize| z[p..].iter().position(|&c| c == '\n').map_or(z.len(), |i| p + i);
    match taste {
        Some(Taste::Zurueck) if m > 0 => {
            z.remove(m - 1);
            m -= 1;
        }
        Some(Taste::Entf) if m < z.len() => {
            z.remove(m);
        }
        Some(Taste::Enter) if z.len() < TEXT_MAX && z.iter().filter(|&&c| c == '\n').count() < 7 => {
            z.insert(m, '\n');
            m += 1;
        }
        Some(Taste::Links) => m = m.saturating_sub(1),
        Some(Taste::Rechts) => m = (m + 1).min(z.len()),
        Some(Taste::Pos1) => m = zeilenanfang(&z, m),
        Some(Taste::Ende) => m = zeilenende(&z, m),
        Some(Taste::Hoch) => {
            let a = zeilenanfang(&z, m);
            if a > 0 {
                let va = zeilenanfang(&z, a - 1);
                m = (va + (m - a)).min(a - 1);
            }
        }
        Some(Taste::Runter) => {
            let e = zeilenende(&z, m);
            if e < z.len() {
                let spalte = m - zeilenanfang(&z, m);
                m = (e + 1 + spalte).min(zeilenende(&z, e + 1));
            }
        }
        _ => {}
    }
    *t = z.into_iter().collect();
    *marke = m;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tippen(t: &str, m: usize, zeichen: &str, taste: Option<Taste>) -> (String, usize) {
        let (mut t, mut m) = (t.to_string(), m);
        eingabe_anwenden(&mut t, &mut m, &zeichen.chars().collect::<Vec<_>>(), taste);
        (t, m)
    }

    #[test]
    fn schreibmarke() {
        assert_eq!(tippen("Hallo", 5, "!", None), ("Hallo!".into(), 6));
        assert_eq!(tippen("Hallo", 0, "Ä", None), ("ÄHallo".into(), 1), "Umlaut: Zeichen statt Bytes");
        assert_eq!(tippen("Hallo", 2, "", Some(Taste::Zurueck)), ("Hllo".into(), 1));
        assert_eq!(tippen("Hallo", 0, "", Some(Taste::Zurueck)), ("Hallo".into(), 0));
        assert_eq!(tippen("Hallo", 2, "", Some(Taste::Entf)), ("Halo".into(), 2));
        assert_eq!(tippen("Hallo", 5, "", Some(Taste::Entf)), ("Hallo".into(), 5));
        assert_eq!(tippen("Hallo", 2, "", Some(Taste::Enter)), ("Ha\nllo".into(), 3));
        assert_eq!(tippen("Hallo", 0, "", Some(Taste::Links)), ("Hallo".into(), 0));
        assert_eq!(tippen("Hallo", 5, "", Some(Taste::Rechts)), ("Hallo".into(), 5));
        assert_eq!(tippen("Hallo", 99, "x", None), ("Hallox".into(), 6), "Marke hinter dem Ende");
        // Zeilen: "ab\ncdef\ng"
        let t = "ab\ncdef\ng";
        assert_eq!(tippen(t, 5, "", Some(Taste::Pos1)).1, 3);
        assert_eq!(tippen(t, 5, "", Some(Taste::Ende)).1, 7);
        assert_eq!(tippen(t, 6, "", Some(Taste::Hoch)).1, 2, "Spalte 3 -> Ende der kurzen Zeile");
        assert_eq!(tippen(t, 4, "", Some(Taste::Hoch)).1, 1);
        assert_eq!(tippen(t, 1, "", Some(Taste::Hoch)).1, 1, "erste Zeile bleibt");
        assert_eq!(tippen(t, 1, "", Some(Taste::Runter)).1, 4);
        assert_eq!(tippen(t, 6, "", Some(Taste::Runter)).1, 9, "Spalte 3 -> Ende der kurzen Zeile");
        assert_eq!(tippen(t, 9, "", Some(Taste::Runter)).1, 9, "letzte Zeile bleibt");
    }
}
