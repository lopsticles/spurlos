//! Dialoge fuer Projekte (Stufe 6): "Projekt speichern" (Name + Ordner im eigenen
//! Ordner-Browser, kein Windows-Dialog) und eine einfache Frage mit Knoepfen.

use std::path::{Path, PathBuf};

use crate::dateiwahl::{Dateiwahl, Ergebnis};
use crate::grafik::{Farbe, Stil, R};
use crate::projektdatei::ENDUNG;
use crate::ui::{self, sym, KnopfArt, Taste, Ui};

pub enum SpeichernErgebnis {
    Offen,
    Abbrechen,
    Speichern(PathBuf),
}

pub struct SpeichernDialog {
    name: String,
    ordner: PathBuf,
    browser: Option<Dateiwahl>,
    /// Datei gibt es schon: erst der zweite Klick ersetzt sie
    ersetzen_bestaetigt: Option<PathBuf>,
}

/// Dateiname ohne verbotene Zeichen, mit Endung
pub fn dateiname(n: &str) -> Option<String> {
    let n: String = n.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches('.');
    let endung = format!(".{ENDUNG}");
    let n = if n.to_lowercase().ends_with(&endung) { &n[..n.len() - endung.len()] } else { n }.trim();
    (!n.is_empty()).then(|| format!("{n}{endung}"))
}

impl SpeichernDialog {
    pub fn neu(name: &str, ordner: PathBuf) -> SpeichernDialog {
        SpeichernDialog { name: name.to_string(), ordner, browser: None, ersetzen_bestaetigt: None }
    }

    fn ziel(&self) -> Option<PathBuf> {
        dateiname(&self.name).map(|n| self.ordner.join(n))
    }

    pub fn zeichnen(&mut self, ui: &Ui, fenster: R) -> SpeichernErgebnis {
        if let Some(mut b) = self.browser.take() {
            match b.zeichnen(ui, fenster) {
                Ergebnis::Offen => self.browser = Some(b),
                Ergebnis::Ordner(o) => {
                    self.ordner = o;
                    self.ersetzen_bestaetigt = None;
                }
                _ => {}
            }
            return SpeichernErgebnis::Offen;
        }
        let g = ui.g;
        g.flaeche(fenster, Farbe::hex(0x000000).alpha(0.55));
        let w = 560.0f32.min(fenster.w - 40.0);
        let h = 250.0f32.min(fenster.h - 40.0);
        let dlg = R::neu(fenster.x + (fenster.w - w) / 2.0, fenster.y + (fenster.h - h) / 2.0, w, h);
        g.rund(dlg, 10.0, ui::PANEL);
        g.rund_rahmen(dlg, 10.0, ui::RAND, 1.0);
        let (kopf, rest) = dlg.oben_ab(50.0);
        g.text("Projekt speichern", kopf.innen_xy(18.0, 0.0), Stil::ui(15.0).fett(), ui::TEXT);
        let innen = rest.innen_xy(20.0, 4.0);
        let zeile_h = 34.0;
        let beschriftung = |text: &str, y: f32| g.text(text, R::neu(innen.x, y, 110.0, zeile_h), Stil::ui(12.5), ui::LEISE);
        let feld = |y: f32| R::neu(innen.x + 110.0, y + 3.0, innen.w - 110.0, zeile_h - 6.0);
        let mut y = innen.y;

        // Name (Texteingabe)
        let vorher = self.name.clone();
        for c in &ui.e.zeichen {
            if self.name.chars().count() < 120 {
                self.name.push(*c);
            }
        }
        if ui.e.taste == Some(Taste::Zurueck) {
            self.name.pop();
        }
        if self.name != vorher {
            self.ersetzen_bestaetigt = None;
        }
        beschriftung("Name", y);
        let f = feld(y);
        g.rund(f, 6.0, ui::HINTERGRUND);
        g.rund_rahmen(f, 6.0, ui::AKZENT, 1.0);
        g.text(&format!("{}▏.{ENDUNG}", self.name), f.innen_xy(10.0, 0.0), Stil::ui(13.0), ui::TEXT);
        y += zeile_h + 4.0;

        // Ordner
        beschriftung("Ordner", y);
        let f = feld(y);
        let (pfad_r, knopf_r) = f.rechts_ab(96.0);
        g.text(&self.ordner.display().to_string(), R::neu(pfad_r.x, pfad_r.y, pfad_r.w - 8.0, pfad_r.h), Stil::ui(12.0), ui::TEXT);
        if ui.knopf(knopf_r, Some(sym::ORDNER), "Ändern", KnopfArt::Normal, true) {
            self.browser = Some(Dateiwahl::zielordner(Some(self.ordner.clone())));
        }
        y += zeile_h + 8.0;

        let ziel = self.ziel();
        let gibt_es = ziel.as_ref().is_some_and(|z| z.exists());
        let bestaetigt = gibt_es && self.ersetzen_bestaetigt == ziel;
        let (hinweis, farbe) = if ziel.is_none() {
            ("Bitte einen Namen eingeben.".to_string(), ui::LEISE)
        } else if bestaetigt {
            ("Die vorhandene Datei wird ersetzt – noch einmal klicken.".to_string(), ui::WARN)
        } else if gibt_es {
            ("Ein Projekt mit diesem Namen gibt es hier schon.".to_string(), ui::WARN)
        } else {
            ("Gespeichert werden nur Verweise auf deine Dateien und die Schnitte – keine Kopien.".to_string(), ui::LEISE)
        };
        g.text(&hinweis, R::neu(innen.x, y, innen.w, 20.0), Stil::ui(12.0), farbe);

        // Knoepfe
        let mut erg = SpeichernErgebnis::Offen;
        let fuss = R::neu(innen.x, dlg.unten() - 56.0, innen.w, 36.0);
        let titel = if gibt_es { "Ersetzen" } else { "Speichern" };
        let (ok, rest) = fuss.rechts_ab(ui.knopf_breite(true, titel).max(130.0));
        let enter = ui.e.taste == Some(Taste::Enter);
        if (ui.knopf(ok, Some(sym::SPEICHERN), titel, KnopfArt::Primaer, ziel.is_some()) || enter) && ziel.is_some() {
            if gibt_es && !bestaetigt {
                self.ersetzen_bestaetigt = ziel;
            } else if let Some(z) = ziel {
                erg = SpeichernErgebnis::Speichern(z);
            }
        }
        let (abbr, _) = rest.rechts_ab(120.0);
        if ui.knopf(R::neu(abbr.x, abbr.y, abbr.w - 10.0, abbr.h), None, "Abbrechen", KnopfArt::Normal, true) || ui.e.taste == Some(Taste::Esc) {
            erg = SpeichernErgebnis::Abbrechen;
        }
        erg
    }

    pub fn ordner(&self) -> &Path {
        &self.ordner
    }
}

/// Frage mit bis zu drei Knoepfen. Der erste ist der hervorgehobene, Esc = der letzte.
pub struct Frage {
    pub titel: String,
    pub text: String,
    pub knoepfe: Vec<&'static str>,
}

impl Frage {
    /// Liefert den gedrueckten Knopf
    pub fn zeichnen(&self, ui: &Ui, fenster: R) -> Option<usize> {
        let g = ui.g;
        g.flaeche(fenster, Farbe::hex(0x000000).alpha(0.55));
        let w = 520.0f32.min(fenster.w - 40.0);
        let h = 190.0f32.min(fenster.h - 40.0);
        let dlg = R::neu(fenster.x + (fenster.w - w) / 2.0, fenster.y + (fenster.h - h) / 2.0, w, h);
        g.rund(dlg, 10.0, ui::PANEL);
        g.rund_rahmen(dlg, 10.0, ui::RAND, 1.0);
        let (kopf, rest) = dlg.oben_ab(50.0);
        g.text(&self.titel, kopf.innen_xy(18.0, 0.0), Stil::ui(15.0).fett(), ui::TEXT);
        let innen = rest.innen_xy(20.0, 0.0);
        g.text(&self.text, R::neu(innen.x, innen.y, innen.w, 60.0), Stil::ui(13.0).umbrechen(), ui::TEXT);
        let mut fuss = R::neu(innen.x, dlg.unten() - 56.0, innen.w, 36.0);
        let mut gedrueckt = None;
        for (i, k) in self.knoepfe.iter().enumerate() {
            let bw = ui.knopf_breite(false, k).max(110.0);
            let (r, rest) = fuss.rechts_ab(bw);
            let art = if i == 0 { KnopfArt::Primaer } else { KnopfArt::Normal };
            if ui.knopf(r, None, k, art, true) {
                gedrueckt = Some(i);
            }
            fuss = R::neu(rest.x, rest.y, rest.w - 10.0, rest.h);
        }
        match ui.e.taste {
            Some(Taste::Enter) => Some(0),
            Some(Taste::Esc) => Some(self.knoepfe.len() - 1),
            _ => gedrueckt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dateinamen() {
        assert_eq!(dateiname("Urlaub").as_deref(), Some("Urlaub.veprojekt"));
        assert_eq!(dateiname(" a/b:c.VEPROJEKT ").as_deref(), Some("a_b_c.veprojekt"));
        assert_eq!(dateiname("  "), None);
        assert_eq!(dateiname(".veprojekt"), None);
    }
}
