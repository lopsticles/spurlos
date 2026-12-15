//! Eigener Datei-Browser statt des Windows-Dateidialogs.
//!
//! Warum: Der Windows-Dialog ist ein Stueck Explorer. Er legt Vorschaubilder der
//! Videos im Windows-Zwischenspeicher (thumbcache) ab und traegt Dateien unter
//! "Zuletzt verwendet" ein. Dieser Browser liest nur Namen, Groesse und Datum
//! aus dem Dateisystem – sonst nichts.
//!
//! Netzlaufwerke werden nicht angezeigt (Zugriff = Netzverkehr). Dateien, die
//! nur in der Cloud liegen (OneDrive-Platzhalter), sind nicht waehlbar: Oeffnen
//! wuerde einen Download ausloesen.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows::core::HSTRING;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::{FileTimeToLocalFileTime, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::Time::FileTimeToSystemTime;

use crate::grafik::{Farbe, Stil, R};
use crate::medien;
use crate::ui::{self, sym, KnopfArt, Taste, Ui};

const ATTR_VERSTECKT: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x40000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
const LAUFWERK_NETZ: u32 = 4;
const LAUFWERK_UNGUELTIG: u32 = 1;

const ZEILE: f32 = 28.0;

struct Eintrag {
    name: String,
    pfad: PathBuf,
    ordner: bool,
    laufwerk: bool,
    groesse: u64,
    geaendert: String,
    /// nur in der Cloud – nicht waehlbar
    cloud: bool,
}

struct Ort {
    name: &'static str,
    symbol: &'static str,
    pfad: PathBuf,
}

pub enum Ergebnis {
    Offen,
    Abbrechen,
    Importieren(Vec<PathBuf>),
    /// Modus Zielordner: dieser Ordner wurde gewaehlt
    Ordner(PathBuf),
    /// Modus Projekt: diese Projektdatei oeffnen
    Projekt(PathBuf),
}

pub struct Dateiwahl {
    /// None = "Dieser PC" (Laufwerksliste)
    ordner: Option<PathBuf>,
    eintraege: Vec<Eintrag>,
    auswahl: Vec<bool>,
    cursor: Option<usize>,
    anker: Option<usize>,
    scroll: f32,
    fehler: Option<String>,
    orte: Vec<Ort>,
    /// Zeilen-Hoehe der Liste beim letzten Zeichnen (fuer Bild-hoch/runter)
    sichtbare_zeilen: usize,
    /// Nur Ordner zeigen und einen Zielordner waehlen (Export)
    nur_ordner: bool,
    /// Projektdateien statt Medien zeigen, eine davon oeffnen
    projekte: bool,
}

impl Dateiwahl {
    pub fn neu(start: Option<PathBuf>) -> Dateiwahl {
        let profil = std::env::var_os("USERPROFILE").map(PathBuf::from);
        let mut orte = Vec::new();
        if let Some(p) = &profil {
            for (name, symbol, unter) in [
                ("Desktop", sym::DESKTOP, "Desktop"),
                ("Videos", sym::VIDEO, "Videos"),
                ("Bilder", sym::BILD, "Pictures"),
                ("Musik", sym::TON, "Music"),
                ("Downloads", sym::DOWNLOAD, "Downloads"),
                ("Dokumente", sym::DOKUMENT, "Documents"),
            ] {
                let pfad = p.join(unter);
                if pfad.is_dir() {
                    orte.push(Ort { name, symbol, pfad });
                }
            }
        }
        let start = start
            .filter(|p| p.is_dir())
            .or_else(|| profil.map(|p| p.join("Videos")).filter(|p| p.is_dir()));
        let mut d = Dateiwahl {
            ordner: None,
            eintraege: Vec::new(),
            auswahl: Vec::new(),
            cursor: None,
            anker: None,
            scroll: 0.0,
            fehler: None,
            orte,
            sichtbare_zeilen: 10,
            nur_ordner: false,
            projekte: false,
        };
        d.oeffnen(start);
        d
    }

    /// Zielordner waehlen (nur Ordner sichtbar)
    pub fn zielordner(start: Option<PathBuf>) -> Dateiwahl {
        let mut d = Dateiwahl::neu(None);
        d.nur_ordner = true;
        let start = start.filter(|p| p.is_dir()).or_else(|| d.ordner.clone());
        d.oeffnen(start);
        d
    }

    /// Projektdatei oeffnen (nur Ordner und *.veprojekt sichtbar)
    pub fn projekt(start: Option<PathBuf>) -> Dateiwahl {
        let mut d = Dateiwahl::neu(None);
        d.projekte = true;
        let start = start.filter(|p| p.is_dir()).or_else(|| d.orte.iter().find(|o| o.name == "Dokumente").map(|o| o.pfad.clone())).or_else(|| d.ordner.clone());
        d.oeffnen(start);
        d
    }

    pub fn ordner(&self) -> Option<&Path> {
        self.ordner.as_deref()
    }

    fn oeffnen(&mut self, ordner: Option<PathBuf>) {
        self.fehler = None;
        let (eintraege, fehler) = match &ordner {
            None => (laufwerke(), None),
            Some(p) => match ordner_lesen(p, self.projekte) {
                Ok(e) => (e, None),
                Err(e) => (Vec::new(), Some(e)),
            },
        };
        self.eintraege = eintraege;
        self.fehler = fehler;
        if self.nur_ordner {
            self.eintraege.retain(|e| e.ordner);
        }
        self.auswahl = vec![false; self.eintraege.len()];
        self.cursor = None;
        self.anker = None;
        self.scroll = 0.0;
        self.ordner = ordner;
    }

    fn hoch(&mut self) {
        let alt = self.ordner.clone();
        let eltern = self.ordner.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        self.oeffnen(eltern);
        // Den Ordner, aus dem wir kommen, markieren
        if let Some(alt) = alt {
            if let Some(i) = self.eintraege.iter().position(|e| e.pfad == alt) {
                self.cursor = Some(i);
                self.sichtbar_machen(i);
            }
        }
    }

    fn gewaehlt(&self) -> Vec<PathBuf> {
        self.eintraege
            .iter()
            .zip(&self.auswahl)
            .filter(|(e, a)| **a && !e.ordner && !e.cloud)
            .map(|(e, _)| e.pfad.clone())
            .collect()
    }

    fn anzahl_gewaehlt(&self) -> usize {
        self.auswahl.iter().filter(|a| **a).count()
    }

    fn waehlbar(&self, i: usize) -> bool {
        let e = &self.eintraege[i];
        !e.ordner && !e.cloud
    }

    fn klick_auf(&mut self, i: usize, strg: bool, umschalt: bool) {
        self.cursor = Some(i);
        if !self.waehlbar(i) {
            if !strg && !umschalt {
                self.auswahl.iter_mut().for_each(|a| *a = false);
            }
            return;
        }
        if umschalt {
            let a = self.anker.unwrap_or(i);
            let (von, bis) = (a.min(i), a.max(i));
            if !strg {
                self.auswahl.iter_mut().for_each(|a| *a = false);
            }
            for j in von..=bis {
                if self.waehlbar(j) {
                    self.auswahl[j] = true;
                }
            }
        } else if strg {
            self.auswahl[i] = !self.auswahl[i];
            self.anker = Some(i);
        } else {
            self.auswahl.iter_mut().for_each(|a| *a = false);
            self.auswahl[i] = true;
            self.anker = Some(i);
        }
    }

    fn aktivieren(&mut self, i: usize) -> Ergebnis {
        let e = &self.eintraege[i];
        if e.ordner {
            let p = e.pfad.clone();
            self.oeffnen(Some(p));
            Ergebnis::Offen
        } else if e.cloud {
            Ergebnis::Offen
        } else if self.projekte {
            Ergebnis::Projekt(e.pfad.clone())
        } else {
            if !self.auswahl[i] {
                self.klick_auf(i, false, false);
            }
            Ergebnis::Importieren(self.gewaehlt())
        }
    }

    fn sichtbar_machen(&mut self, i: usize) {
        let oben = i as f32 * ZEILE;
        let hoehe = self.sichtbare_zeilen.max(1) as f32 * ZEILE;
        if oben < self.scroll {
            self.scroll = oben;
        } else if oben + ZEILE > self.scroll + hoehe {
            self.scroll = oben + ZEILE - hoehe;
        }
    }

    fn cursor_bewegen(&mut self, delta: isize, umschalt: bool) {
        if self.eintraege.is_empty() {
            return;
        }
        let max = self.eintraege.len() as isize - 1;
        let neu = match self.cursor {
            None => 0,
            Some(c) => (c as isize + delta).clamp(0, max),
        } as usize;
        self.klick_auf(neu, false, umschalt);
        self.sichtbar_machen(neu);
    }

    // ------------------------------------------------------------ Zeichnen

    pub fn zeichnen(&mut self, ui: &Ui, fenster: R) -> Ergebnis {
        let g = ui.g;
        g.flaeche(fenster, Farbe::hex(0x000000).alpha(0.55));

        let w = (fenster.w - 80.0).min(1000.0).max(560.0).min(fenster.w);
        let h = (fenster.h - 80.0).min(660.0).max(380.0).min(fenster.h);
        let dlg = R::neu(fenster.x + (fenster.w - w) / 2.0, fenster.y + (fenster.h - h) / 2.0, w, h);
        g.rund(dlg, 10.0, ui::PANEL);
        g.rund_rahmen(dlg, 10.0, ui::RAND, 1.0);

        let mut ergebnis = Ergebnis::Offen;

        // Kopf
        let (kopf, rest) = dlg.oben_ab(50.0);
        let titel = if self.nur_ordner {
            "Zielordner wählen"
        } else if self.projekte {
            "Projekt öffnen"
        } else {
            "Medien importieren"
        };
        g.text(titel, kopf.innen_xy(18.0, 0.0), Stil::ui(15.0).fett(), ui::TEXT);
        let x = R::neu(kopf.rechts() - 44.0, kopf.y + 9.0, 32.0, 32.0);
        if ui.knopf(x, Some(sym::SCHLIESSEN), "", KnopfArt::Flach, true) {
            ergebnis = Ergebnis::Abbrechen;
        }

        // Pfadleiste
        let (leiste, rest) = rest.oben_ab(44.0);
        let leiste = leiste.innen_xy(14.0, 4.0);
        let (hoch, pfadfeld) = leiste.links_ab(36.0);
        if ui.knopf(hoch, Some(sym::HOCH), "", KnopfArt::Normal, self.ordner.is_some()) {
            self.hoch();
        }
        let pfadfeld = R::neu(pfadfeld.x + 8.0, pfadfeld.y, pfadfeld.w - 8.0, pfadfeld.h);
        g.rund(pfadfeld, 6.0, ui::HINTERGRUND);
        g.rund_rahmen(pfadfeld, 6.0, ui::RAND, 1.0);
        let pfad_text = match &self.ordner {
            None => "Dieser PC".to_string(),
            Some(p) => p.display().to_string(),
        };
        g.text(&pfad_text, pfadfeld.innen_xy(10.0, 0.0), Stil::mono(12.5), ui::TEXT);

        // Fuss
        let (fuss, koerper) = rest.unten_ab(60.0);
        g.linie((fuss.x, fuss.y + 0.5), (fuss.rechts(), fuss.y + 0.5), ui::RAND, 1.0);
        let fuss_innen = fuss.innen_xy(16.0, 13.0);
        let anzahl = self.anzahl_gewaehlt();
        let (imp, rest_f) = fuss_innen.rechts_ab(if self.nur_ordner { 200.0 } else { 150.0 });
        if self.nur_ordner {
            if ui.knopf(imp, Some(sym::ORDNER), "Diesen Ordner wählen", KnopfArt::Primaer, self.ordner.is_some()) {
                if let Some(o) = self.ordner.clone() {
                    ergebnis = Ergebnis::Ordner(o);
                }
            }
        } else if self.projekte {
            if ui.knopf(imp, Some(sym::OEFFNEN), "Öffnen", KnopfArt::Primaer, anzahl == 1) {
                if let Some(p) = self.gewaehlt().into_iter().next() {
                    ergebnis = Ergebnis::Projekt(p);
                }
            }
        } else {
            let titel = if anzahl > 1 { format!("{anzahl} importieren") } else { "Importieren".to_string() };
            if ui.knopf(imp, Some(sym::PLUS), &titel, KnopfArt::Primaer, anzahl > 0) {
                ergebnis = Ergebnis::Importieren(self.gewaehlt());
            }
        }
        let (abbr, rest_f) = rest_f.rechts_ab(118.0);
        let abbr = R::neu(abbr.x, abbr.y, abbr.w - 10.0, abbr.h);
        if ui.knopf(abbr, None, "Abbrechen", KnopfArt::Normal, true) {
            ergebnis = Ergebnis::Abbrechen;
        }
        let (schloss, hinweis) = rest_f.links_ab(22.0);
        g.text(sym::SCHLOSS, schloss, Stil::symbol(12.0), ui::AKZENT);
        g.text(
            "Nur Name, Größe und Datum werden gelesen – keine Vorschaubilder, keine Einträge in Windows.",
            hinweis,
            Stil::ui(12.0),
            ui::LEISE,
        );

        // Orte (links)
        let (orte, liste) = koerper.links_ab(200.0);
        g.flaeche(orte, ui::HINTERGRUND.alpha(0.35));
        g.linie((orte.rechts() - 0.5, orte.y), (orte.rechts() - 0.5, orte.unten()), ui::RAND, 1.0);
        let mut y = orte.y + 10.0;
        let mut wechsel: Option<Option<PathBuf>> = None;
        for ort in &self.orte {
            let r = R::neu(orte.x + 8.0, y, orte.w - 16.0, 30.0);
            let aktiv = self.ordner.as_deref() == Some(ort.pfad.as_path());
            if ort_zeile(ui, r, ort.symbol, ort.name, aktiv) {
                wechsel = Some(Some(ort.pfad.clone()));
            }
            y += 32.0;
        }
        y += 6.0;
        g.linie((orte.x + 16.0, y), (orte.rechts() - 16.0, y), ui::RAND, 1.0);
        y += 8.0;
        let r = R::neu(orte.x + 8.0, y, orte.w - 16.0, 30.0);
        if ort_zeile(ui, r, sym::LAUFWERK, "Dieser PC", self.ordner.is_none()) {
            wechsel = Some(None);
        }
        if let Some(w) = wechsel {
            self.oeffnen(w);
        }

        // Liste (rechts)
        if let Some(e) = self.liste(ui, liste.innen_xy(12.0, 8.0)) {
            ergebnis = e;
        }

        // Tasten
        if let Some(t) = ui.taste() {
            match t {
                Taste::Esc => ergebnis = Ergebnis::Abbrechen,
                Taste::Zurueck => self.hoch(),
                Taste::Hoch => self.cursor_bewegen(-1, ui.e.umschalt),
                Taste::Runter => self.cursor_bewegen(1, ui.e.umschalt),
                Taste::BildHoch => self.cursor_bewegen(-(self.sichtbare_zeilen as isize - 1).max(1), ui.e.umschalt),
                Taste::BildRunter => self.cursor_bewegen((self.sichtbare_zeilen as isize - 1).max(1), ui.e.umschalt),
                Taste::Pos1 => self.cursor_bewegen(-(self.eintraege.len() as isize), ui.e.umschalt),
                Taste::Ende => self.cursor_bewegen(self.eintraege.len() as isize, ui.e.umschalt),
                Taste::Enter => {
                    if let Some(c) = self.cursor {
                        ergebnis = self.aktivieren(c);
                    } else if anzahl > 0 && !self.projekte {
                        ergebnis = Ergebnis::Importieren(self.gewaehlt());
                    }
                }
                Taste::Buchstabe('A') if ui.e.strg => {
                    for i in 0..self.eintraege.len() {
                        self.auswahl[i] = self.waehlbar(i);
                    }
                }
                _ => {}
            }
        }
        if let Ergebnis::Importieren(v) = &ergebnis {
            if v.is_empty() {
                return Ergebnis::Offen;
            }
        }
        ergebnis
    }

    fn liste(&mut self, ui: &Ui, r: R) -> Option<Ergebnis> {
        let g = ui.g;
        let (kopf, inhalt) = r.oben_ab(26.0);
        let spalten = |z: R| {
            let (datum, rest) = z.rechts_ab(140.0);
            let (groesse, name) = rest.rechts_ab(96.0);
            (name, groesse, datum)
        };
        let (kn, kg, kd) = spalten(kopf);
        g.text("Name", kn.innen_xy(36.0, 0.0), Stil::ui(11.5), ui::LEISE);
        g.text("Größe", kg.innen_xy(8.0, 0.0), Stil::ui(11.5).rechts(), ui::LEISE);
        g.text("Geändert", kd.innen_xy(12.0, 0.0), Stil::ui(11.5), ui::LEISE);
        g.linie((kopf.x, kopf.unten() - 0.5), (kopf.rechts(), kopf.unten() - 0.5), ui::RAND, 1.0);

        self.sichtbare_zeilen = (inhalt.h / ZEILE).floor().max(1.0) as usize;
        let gesamt = self.eintraege.len() as f32 * ZEILE;
        let max_scroll = (gesamt - inhalt.h).max(0.0);
        self.scroll = (self.scroll - ui.rad_in(inhalt) * ZEILE * 3.0).clamp(0.0, max_scroll);

        if let Some(f) = &self.fehler {
            g.text(f, inhalt.innen(16.0).oben_ab(30.0).0, Stil::ui(13.0), ui::FEHLER);
            return None;
        }
        if self.eintraege.is_empty() {
            let t = match (&self.ordner, self.projekte) {
                (None, _) => "Keine Laufwerke gefunden.",
                (Some(_), true) => "Keine Ordner oder Projekte hier.",
                (Some(_), false) => "Keine Ordner oder Mediendateien hier.",
            };
            g.text(t, inhalt.innen(16.0).oben_ab(30.0).0, Stil::ui(13.0), ui::LEISE);
            return None;
        }

        g.clip(inhalt);
        let erste = (self.scroll / ZEILE).floor() as usize;
        let mut ergebnis = None;
        let mut klick: Option<usize> = None;
        let mut doppel: Option<usize> = None;
        for i in erste..self.eintraege.len() {
            let y = inhalt.y + i as f32 * ZEILE - self.scroll;
            if y > inhalt.unten() {
                break;
            }
            let z = R::neu(inhalt.x, y, inhalt.w, ZEILE);
            let e = &self.eintraege[i];
            let gewaehlt = self.auswahl[i];
            let ueber = ui.ueber(z) && inhalt.enthaelt(ui.e.maus);
            if gewaehlt {
                g.rund(z.innen_xy(0.0, 1.0), 5.0, ui::AKZENT_2.alpha(0.28));
            } else if ueber {
                g.rund(z.innen_xy(0.0, 1.0), 5.0, ui::PANEL_2);
            }
            if self.cursor == Some(i) {
                g.rund_rahmen(z.innen_xy(0.0, 1.0), 5.0, ui::AKZENT.alpha(0.6), 1.0);
            }
            let (n, gr, d) = spalten(z);
            let (icon, name) = n.links_ab(34.0);
            let symbol = if e.laufwerk {
                sym::LAUFWERK
            } else if e.ordner {
                sym::ORDNER
            } else if e.cloud {
                sym::WOLKE
            } else if ist_projekt(&e.pfad) {
                sym::DOKUMENT
            } else {
                match medien::art_nach_endung(&e.pfad) {
                    medien::Art::Audio => sym::TON,
                    medien::Art::Bild => sym::BILD,
                    medien::Art::Video => sym::VIDEO,
                }
            };
            let icon_farbe = if e.laufwerk { ui::LEISE } else if e.ordner { ui::WARN.alpha(0.85) } else if e.cloud { ui::LEISE } else { ui::AKZENT };
            g.text(symbol, icon, Stil::symbol(14.0), icon_farbe);
            let tf = if e.cloud { ui::LEISE } else { ui::TEXT };
            g.text(&e.name, name, Stil::ui(13.0), tf);
            if e.cloud {
                g.text("nur online", gr.innen_xy(8.0, 0.0), Stil::ui(12.0).rechts(), ui::LEISE);
            } else if !e.ordner {
                g.text(&medien::groesse_text(e.groesse), gr.innen_xy(8.0, 0.0), Stil::ui(12.0).rechts(), ui::LEISE);
            }
            g.text(&e.geaendert, d.innen_xy(12.0, 0.0), Stil::ui(12.0), ui::LEISE);

            if inhalt.enthaelt(ui.e.maus) {
                if ui.doppel_in(z) {
                    doppel = Some(i);
                } else if ui.gedrueckt_in(z) {
                    klick = Some(i);
                }
            }
        }
        g.clip_ende();

        // Bildlaufleiste
        if max_scroll > 0.0 {
            let anteil = inhalt.h / gesamt;
            let h = (inhalt.h * anteil).max(24.0);
            let y = inhalt.y + (inhalt.h - h) * (self.scroll / max_scroll);
            g.rund(R::neu(inhalt.rechts() - 4.0, y, 4.0, h), 2.0, ui::RAND);
        }

        if let Some(i) = klick {
            self.klick_auf(i, ui.e.strg, ui.e.umschalt);
        }
        if let Some(i) = doppel {
            ergebnis = Some(self.aktivieren(i));
        }
        ergebnis
    }
}

fn ort_zeile(ui: &Ui, r: R, symbol: &str, name: &str, aktiv: bool) -> bool {
    let g = ui.g;
    if aktiv {
        g.rund(r, 6.0, ui::AKZENT_2.alpha(0.22));
    } else if ui.ueber(r) {
        g.rund(r, 6.0, ui::PANEL_2);
    }
    let (s, t) = r.links_ab(34.0);
    g.text(symbol, s, Stil::symbol(14.0), if aktiv { ui::AKZENT } else { ui::LEISE });
    g.text(name, t, Stil::ui(13.0), ui::TEXT);
    ui.klick(r)
}

fn ist_projekt(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(crate::projektdatei::ENDUNG))
}

fn ordner_lesen(p: &Path, projekte: bool) -> Result<Vec<Eintrag>, String> {
    let it = std::fs::read_dir(p).map_err(|e| format!("Ordner nicht lesbar: {e}"))?;
    let mut v = Vec::new();
    for e in it.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let attr = m.file_attributes();
        if attr & (ATTR_VERSTECKT | ATTR_SYSTEM) != 0 {
            continue;
        }
        let pfad = e.path();
        let ordner = m.is_dir();
        if !ordner && !(if projekte { ist_projekt(&pfad) } else { medien::ist_medium(&pfad) }) {
            continue;
        }
        v.push(Eintrag {
            name: e.file_name().to_string_lossy().into_owned(),
            ordner,
            laufwerk: false,
            groesse: m.len(),
            geaendert: datum_text(m.last_write_time()),
            cloud: !ordner && attr & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0,
            pfad,
        });
    }
    v.sort_by(|a, b| b.ordner.cmp(&a.ordner).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

fn laufwerke() -> Vec<Eintrag> {
    let maske = unsafe { GetLogicalDrives() };
    let mut v = Vec::new();
    for i in 0..26u32 {
        if maske & (1 << i) == 0 {
            continue;
        }
        let buchstabe = (b'A' + i as u8) as char;
        let wurzel = format!("{buchstabe}:\\");
        let typ = unsafe { GetDriveTypeW(&HSTRING::from(wurzel.as_str())) };
        if typ == LAUFWERK_NETZ || typ == LAUFWERK_UNGUELTIG {
            continue;
        }
        let mut name = [0u16; 128];
        // Schlaegt fehl, wenn kein Datentraeger eingelegt ist -> auslassen.
        if unsafe { GetVolumeInformationW(&HSTRING::from(wurzel.as_str()), Some(&mut name), None, None, None, None) }.is_err() {
            continue;
        }
        let ende = name.iter().position(|c| *c == 0).unwrap_or(0);
        let bez = String::from_utf16_lossy(&name[..ende]);
        let bez = if bez.is_empty() { "Laufwerk".to_string() } else { bez };
        v.push(Eintrag {
            name: format!("{bez} ({buchstabe}:)"),
            pfad: PathBuf::from(&wurzel),
            ordner: true,
            laufwerk: true,
            groesse: 0,
            geaendert: String::new(),
            cloud: false,
        });
    }
    v
}

fn datum_text(filetime: u64) -> String {
    let ft = FILETIME { dwLowDateTime: filetime as u32, dwHighDateTime: (filetime >> 32) as u32 };
    let mut lokal = FILETIME::default();
    let mut st = SYSTEMTIME::default();
    unsafe {
        if FileTimeToLocalFileTime(&ft, &mut lokal).is_err() || FileTimeToSystemTime(&lokal, &mut st).is_err() {
            return String::new();
        }
    }
    format!("{:02}.{:02}.{} {:02}:{:02}", st.wDay, st.wMonth, st.wYear, st.wHour, st.wMinute)
}
