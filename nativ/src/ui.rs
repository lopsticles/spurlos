//! Eigene Bedienelemente im Sofort-Modus: Jedes Eingabe-Ereignis zeichnet das
//! ganze Fenster neu; die Elemente pruefen dabei selbst, ob sie getroffen wurden.

use crate::grafik::{Farbe, Grafik, Stil, R};

// Dunkles Design (wie die bisherige Oberflaeche)
pub const HINTERGRUND: Farbe = Farbe::hex(0x121316);
pub const PANEL: Farbe = Farbe::hex(0x1b1d22);
pub const PANEL_2: Farbe = Farbe::hex(0x23262d);
pub const RAND: Farbe = Farbe::hex(0x2e323a);
pub const TEXT: Farbe = Farbe::hex(0xe7e9ee);
pub const LEISE: Farbe = Farbe::hex(0x8b919c);
pub const AKZENT: Farbe = Farbe::hex(0x3fd0c9);
pub const AKZENT_2: Farbe = Farbe::hex(0x2aa8a2);
pub const WARN: Farbe = Farbe::hex(0xf2b84b);
pub const FEHLER: Farbe = Farbe::hex(0xef6b6b);
pub const AUF_AKZENT: Farbe = Farbe::hex(0x061615);

/// Symbole aus "Segoe Fluent Icons"
pub mod sym {
    pub const ORDNER: &str = "\u{E8B7}";
    pub const LAUFWERK: &str = "\u{EDA2}";
    pub const HOCH: &str = "\u{E74A}";
    pub const VIDEO: &str = "\u{E714}";
    pub const TON: &str = "\u{E8D6}";
    pub const BILD: &str = "\u{EB9F}";
    pub const PLUS: &str = "\u{E710}";
    pub const EXPORT: &str = "\u{EDE1}";
    pub const SCHLIESSEN: &str = "\u{E8BB}";
    pub const WOLKE: &str = "\u{E753}";
    pub const DESKTOP: &str = "\u{E7F4}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const DOKUMENT: &str = "\u{E8A5}";
    pub const SCHLOSS: &str = "\u{E72E}";
    pub const ABSPIELEN: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const BILD_ZURUECK: &str = "\u{E892}";
    pub const BILD_VOR: &str = "\u{E893}";
    pub const INFO: &str = "\u{E946}";
    pub const RUECKGAENGIG: &str = "\u{E7A7}";
    pub const WIEDERHOLEN: &str = "\u{E7A6}";
    pub const SCHNEIDEN: &str = "\u{E8C6}";
    pub const LOESCHEN: &str = "\u{E74D}";
    pub const ZOOM_AUS: &str = "\u{E71F}";
    pub const ZOOM_EIN: &str = "\u{E8A3}";
    pub const ANPASSEN: &str = "\u{E9A6}";
    pub const TON_ABTRENNEN: &str = "\u{E8D6}";
    pub const LAUT: &str = "\u{E767}";
    pub const STUMM: &str = "\u{E74F}";
    pub const SPEICHERN: &str = "\u{E74E}";
    /// Uebergang am Schnitt (Stufe 6c)
    pub const UEBERGANG: &str = "\u{E8AB}";
    /// Schrift (neuer Text)
    pub const TEXT_NEU: &str = "\u{E8D2}";
    pub const OEFFNEN: &str = "\u{E8E5}";
    pub const NEU: &str = "\u{E7C3}";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taste {
    Esc,
    Enter,
    Zurueck,
    Hoch,
    Runter,
    BildHoch,
    BildRunter,
    Pos1,
    Ende,
    Entf,
    Leer,
    Links,
    Rechts,
    Plus,
    Minus,
    Buchstabe(char),
}

#[derive(Default)]
pub struct Eingabe {
    pub maus: (f32, f32),
    pub links_unten: bool,
    /// Nur in dem Ereignis wahr, in dem es passiert ist:
    pub gedrueckt: bool,
    pub losgelassen: bool,
    pub doppel: bool,
    pub rad: f32,
    pub taste: Option<Taste>,
    /// Getippte Zeichen (WM_CHAR) in diesem Ereignis
    pub zeichen: Vec<char>,
    pub strg: bool,
    pub umschalt: bool,
    /// Wo die linke Taste zuletzt gedrueckt wurde
    pub druck: (f32, f32),
}

impl Eingabe {
    pub fn einmalige_zuruecksetzen(&mut self) {
        self.gedrueckt = false;
        self.losgelassen = false;
        self.doppel = false;
        self.rad = 0.0;
        self.taste = None;
        self.zeichen.clear();
    }
}

/// Ein Bild = Grafik + Eingabe. `gesperrt`: Ein Dialog liegt darueber, die
/// Elemente darunter reagieren nicht.
pub struct Ui<'a> {
    pub g: &'a Grafik,
    pub e: &'a Eingabe,
    pub gesperrt: bool,
}

impl<'a> Ui<'a> {
    pub fn ueber(&self, r: R) -> bool {
        !self.gesperrt && r.enthaelt(self.e.maus)
    }

    /// Klick = innerhalb gedrueckt und innerhalb losgelassen.
    pub fn klick(&self, r: R) -> bool {
        !self.gesperrt && self.e.losgelassen && r.enthaelt(self.e.druck) && r.enthaelt(self.e.maus)
    }

    pub fn gedrueckt_in(&self, r: R) -> bool {
        !self.gesperrt && self.e.gedrueckt && r.enthaelt(self.e.maus)
    }

    pub fn doppel_in(&self, r: R) -> bool {
        !self.gesperrt && self.e.doppel && r.enthaelt(self.e.maus)
    }

    pub fn taste(&self) -> Option<Taste> {
        if self.gesperrt { None } else { self.e.taste }
    }

    pub fn rad_in(&self, r: R) -> f32 {
        if self.ueber(r) { self.e.rad } else { 0.0 }
    }

    /// Normaler Knopf. Liefert die benoetigte Breite, wenn `r.w == 0`.
    pub fn knopf(&self, r: R, symbol: Option<&str>, text: &str, art: KnopfArt, aktiv: bool) -> bool {
        let ueber = aktiv && self.ueber(r);
        let gedrueckt = ueber && self.e.links_unten && r.enthaelt(self.e.druck);
        let (grund, schrift) = match art {
            KnopfArt::Primaer if aktiv => (
                if gedrueckt { AKZENT_2 } else if ueber { Farbe::hex(0x5adbd5) } else { AKZENT },
                AUF_AKZENT,
            ),
            KnopfArt::Flach => (
                if gedrueckt { RAND } else if ueber { PANEL_2 } else { Farbe::hex(0x000000).alpha(0.0) },
                if aktiv { TEXT } else { LEISE.alpha(0.6) },
            ),
            _ => (
                if !aktiv { PANEL_2.alpha(0.5) } else if gedrueckt { RAND } else if ueber { Farbe::hex(0x2c3038) } else { PANEL_2 },
                if aktiv { TEXT } else { LEISE.alpha(0.6) },
            ),
        };
        self.g.rund(r, 6.0, grund);
        if art == KnopfArt::Normal {
            self.g.rund_rahmen(r, 6.0, RAND, 1.0);
        }
        let mut inhalt = r.innen_xy(10.0, 0.0);
        if let Some(s) = symbol {
            if text.is_empty() {
                self.g.text(s, r, Stil::symbol(14.0), schrift);
                return aktiv && self.klick(r);
            }
            let (sr, rest) = inhalt.links_ab(20.0);
            self.g.text(s, sr, Stil::symbol(13.0), schrift);
            inhalt = rest;
        }
        let stil = if symbol.is_some() { Stil::ui(13.0) } else { Stil::ui(13.0).mitte() };
        let stil = if art == KnopfArt::Primaer { stil.fett() } else { stil };
        self.g.text(text, inhalt, stil, schrift);
        aktiv && self.klick(r)
    }

    /// Schieberegler (waagerecht). Liefert beim Ziehen den neuen Wert und ob das
    /// Ziehen gerade beginnt / endet (fuer Rueckgaengig: einmal beim Beginn merken).
    pub fn regler(&self, r: R, wert: f32, min: f32, max: f32) -> Option<(f32, ReglerPhase)> {
        let bahn = r.innen_xy(6.0, 0.0);
        let anteil = ((wert - min) / (max - min)).clamp(0.0, 1.0);
        let my = r.y + r.h / 2.0;
        let gezogen = !self.gesperrt && r.enthaelt(self.e.druck) && (self.e.links_unten || self.e.losgelassen);
        let aktiv = gezogen || self.ueber(r);
        self.g.rund(R::neu(bahn.x, my - 2.0, bahn.w, 4.0), 2.0, RAND);
        self.g.rund(R::neu(bahn.x, my - 2.0, bahn.w * anteil, 4.0), 2.0, AKZENT_2);
        let kx = bahn.x + bahn.w * anteil;
        self.g.rund(R::neu(kx - 7.0, my - 7.0, 14.0, 14.0), 7.0, if aktiv { TEXT } else { AKZENT });
        if !gezogen {
            return None;
        }
        let neu = min + ((self.e.maus.0 - bahn.x) / bahn.w.max(1.0)).clamp(0.0, 1.0) * (max - min);
        let phase = if self.e.gedrueckt {
            ReglerPhase::Start
        } else if self.e.losgelassen {
            ReglerPhase::Ende
        } else {
            ReglerPhase::Ziehen
        };
        Some((neu, phase))
    }

    pub fn knopf_breite(&self, symbol: bool, text: &str) -> f32 {
        let (w, _) = self.g.mass(text, Stil::ui(13.0).fett(), 1000.0);
        w + 20.0 + if symbol { 20.0 } else { 0.0 }
    }

    /// Ueberschrift eines Panels (klein, Grossbuchstaben)
    pub fn panel_kopf(&self, r: R, titel: &str, zusatz: &str) {
        self.g.flaeche(r, PANEL);
        self.g.linie((r.x, r.unten() - 0.5), (r.rechts(), r.unten() - 0.5), Farbe::hex(0x1d2026), 1.0);
        let t = titel.to_uppercase();
        let (w, _) = self.g.mass(&t, Stil::ui(11.0).fett(), 1000.0);
        let innen = r.innen_xy(12.0, 0.0);
        self.g.text(&t, innen, Stil::ui(11.0).fett(), LEISE);
        if !zusatz.is_empty() {
            let (_, rest) = innen.links_ab(w + 8.0);
            self.g.text(zusatz, rest, Stil::ui(11.0), LEISE.alpha(0.7));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KnopfArt {
    Normal,
    Primaer,
    Flach,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReglerPhase {
    Start,
    Ziehen,
    Ende,
}
