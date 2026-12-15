//! Projekte (Stufe 6): Neu, Oeffnen, Speichern (unter), automatische Sicherung und
//! Wiederherstellen nach einem Absturz.
//!
//! Die Projektdatei enthaelt nur Verweise auf die Originale und die Schnitte (siehe
//! `projektdatei`). Die automatische Sicherung liegt im Programmordner unter
//! `daten\autosicherung.veprojekt`: alle 30 s, solange es ungespeicherte Aenderungen
//! gibt; nach dem Speichern bzw. beim normalen Beenden wird sie geloescht. Liegt sie
//! beim Start noch da, wurde das Programm nicht normal beendet -> wiederherstellen?
//!
//! Laufen zwei Fenster gleichzeitig, sichert nur das erste (Sperrdatei), damit sie
//! sich die Sicherung nicht gegenseitig ueberschreiben.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{App, Bereich, Modus};
use crate::dateiwahl::Dateiwahl;
use crate::grafik::{Grafik, R};
use crate::projekt::Projekt;
use crate::projektdatei::{self, Inhalt};
use crate::projektdialog::{Frage, SpeichernDialog, SpeichernErgebnis};
use crate::ui::{Eingabe, Ui};

const SICHERN_ALLE: Duration = Duration::from_secs(30);
const PRUEFEN_ALLE: Duration = Duration::from_millis(1000);
const MELDUNG_DAUER: Duration = Duration::from_secs(8);

/// Was nach dem Speichern bzw. nach der Frage passieren soll
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Danach {
    Nichts,
    Neu,
    Oeffnen,
    Beenden,
}

enum FrageArt {
    Ungespeichert(Danach),
    Wiederherstellen,
}

/// Projekt wird geladen: Medien werden noch analysiert
struct Laden {
    inhalt: Inhalt,
    pfad: Option<PathBuf>,
    wiederhergestellt: bool,
    /// alte Medien-ID (Datei) -> neue ID
    ids: HashMap<u32, u32>,
}

pub struct Verwaltung {
    daten: PathBuf,
    /// Projektdatei, in die "Speichern" schreibt
    pub pfad: Option<PathBuf>,
    /// Stand beim letzten Speichern/Oeffnen (Kopf auf 0, damit Abspielen nichts aendert)
    gespeichert: String,
    pub geaendert: bool,
    pruef_zeit: Instant,
    /// Sperrdatei: nur wer sie haelt, sichert automatisch
    sperre: Option<File>,
    sicherung_text: String,
    sicherung_zeit: Instant,
    sicherung_alle: Duration,
    dialog: Option<(SpeichernDialog, Danach)>,
    frage: Option<(Frage, FrageArt)>,
    wiederherstellen: Option<Inhalt>,
    laden: Option<Laden>,
    /// Zuletzt benutzter Projektordner
    ordner: Option<PathBuf>,
    meldung: Option<(String, bool, Instant)>,
}

impl Verwaltung {
    pub fn neu(daten: PathBuf, weck: std::sync::Arc<dyn Fn() + Send + Sync>) -> Verwaltung {
        let mut v = Verwaltung {
            daten,
            pfad: None,
            gespeichert: String::new(),
            geaendert: false,
            pruef_zeit: Instant::now(),
            sperre: None,
            sicherung_text: String::new(),
            sicherung_zeit: Instant::now(),
            sicherung_alle: SICHERN_ALLE,
            dialog: None,
            frage: None,
            wiederherstellen: None,
            laden: None,
            ordner: None,
            meldung: None,
        };
        let _ = std::fs::create_dir_all(&v.daten);
        // Ohne Teilen geoeffnet: ein zweites Fenster bekommt sie nicht
        v.sperre = OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(v.daten.join("sitzung.sperre")).ok();
        if v.sperre.is_some() {
            if let Ok(inh) = projektdatei::laden(&v.sicherung_pfad()) {
                let name = inh.quelle.as_deref().map_or("Unbenannt".to_string(), anzeige_name);
                v.frage = Some((
                    Frage {
                        titel: "Projekt wiederherstellen?".into(),
                        text: format!(
                            "Der VideoEditor wurde zuletzt beendet, ohne das Projekt „{name}“ zu speichern. \
                             Soll der automatisch gesicherte Stand wiederhergestellt werden?"
                        ),
                        knoepfe: vec!["Wiederherstellen", "Verwerfen"],
                    },
                    FrageArt::Wiederherstellen,
                ));
                v.wiederherstellen = Some(inh);
            }
        }
        // Wecker: pruefen und sichern auch, wenn sonst nichts passiert
        std::thread::Builder::new()
            .name("sicherung".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(5));
                weck();
            })
            .ok();
        v
    }

    fn sicherung_pfad(&self) -> PathBuf {
        self.daten.join(format!("autosicherung.{}", projektdatei::ENDUNG))
    }

    /// Nur Tests: ohne automatische Sicherung (oder mit eigenem Takt)
    pub fn test_einstellen(&mut self, takt: Option<Duration>) {
        match takt {
            Some(t) => self.sicherung_alle = t,
            None => {
                self.sperre = None;
                self.frage = None;
                self.wiederherstellen = None;
            }
        }
    }

    fn sicherung_loeschen(&mut self) {
        if self.sperre.is_some() {
            let _ = std::fs::remove_file(self.sicherung_pfad());
        }
        self.sicherung_text.clear();
    }

    pub(super) fn melden(&mut self, text: String, fehler: bool) {
        self.meldung = Some((text, fehler, Instant::now()));
    }

    /// Meldung fuer die Kopfzeile (verschwindet nach ein paar Sekunden)
    pub fn meldung(&self) -> Option<(&str, bool)> {
        self.meldung.as_ref().filter(|m| m.2.elapsed() < MELDUNG_DAUER).map(|m| (m.0.as_str(), m.1))
    }

    pub fn dialog_offen(&self) -> bool {
        self.dialog.is_some() || self.frage.is_some()
    }

    pub fn laedt(&self) -> bool {
        self.laden.is_some()
    }

    pub fn name(&self) -> String {
        self.pfad.as_deref().map_or("Unbenannt".to_string(), anzeige_name)
    }
}

fn anzeige_name(p: &Path) -> String {
    p.file_stem().map_or_else(|| p.display().to_string(), |s| s.to_string_lossy().into_owned())
}

impl App {
    fn projekt_text(&self, kopf: f64, quelle: Option<&Path>) -> Result<String, String> {
        projektdatei::schreiben(&self.projekt, &self.bib.medien, kopf, quelle)
    }

    /// Beim Programmstart: das leere Projekt gilt als gespeichert
    pub(super) fn projekt_start(&mut self) {
        self.pv.gespeichert = self.projekt_text(0.0, None).unwrap_or_default();
    }

    fn kopf_jetzt(&self) -> f64 {
        match (self.modus, &self.player) {
            (Modus::Timeline, Some(p)) if self.trim.is_none() => p.position(),
            _ => self.kopf,
        }
    }

    fn geaendert_pruefen(&mut self) {
        if self.pv.laden.is_none() {
            self.pv.geaendert = self.projekt_text(0.0, None).map_or(true, |t| t != self.pv.gespeichert);
        }
        self.pv.pruef_zeit = Instant::now();
    }

    /// Fenstertitel: Projektname, * bei ungespeicherten Aenderungen
    pub fn titel(&self) -> String {
        format!("{}{} – VideoEditor", self.pv.name(), if self.pv.geaendert { " *" } else { "" })
    }

    /// Jedes Bild (aus `abholen`): Laden abschliessen, Aenderungen pruefen, sichern.
    pub(super) fn projekt_pflegen(&mut self) {
        if self.pv.laden.is_some() && self.offen.is_empty() {
            self.laden_abschliessen();
        }
        if self.pv.pruef_zeit.elapsed() < PRUEFEN_ALLE {
            return;
        }
        self.geaendert_pruefen();
        if self.pv.sperre.is_none() || self.pv.wiederherstellen.is_some() || self.pv.laden.is_some() {
            return;
        }
        if !self.pv.geaendert {
            if !self.pv.sicherung_text.is_empty() {
                self.pv.sicherung_loeschen();
            }
            return;
        }
        if self.pv.sicherung_zeit.elapsed() < self.pv.sicherung_alle {
            return;
        }
        self.pv.sicherung_zeit = Instant::now();
        let quelle = self.pv.pfad.clone();
        if let Ok(text) = self.projekt_text(self.kopf_jetzt(), quelle.as_deref()) {
            if text != self.pv.sicherung_text {
                match projektdatei::speichern(&self.pv.sicherung_pfad(), &text) {
                    Ok(()) => {
                        if cfg!(debug_assertions) {
                            eprintln!("TEST-SICHERUNG {} Bytes", text.len());
                        }
                        self.pv.sicherung_text = text;
                    }
                    Err(e) => self.pv.melden(format!("Automatische Sicherung fehlgeschlagen: {e}"), true),
                }
            }
        }
    }

    // ------------------------------------------------------------ Befehle

    pub fn projekt_neu(&mut self) {
        self.anfragen(Danach::Neu);
    }

    pub fn projekt_oeffnen(&mut self) {
        self.anfragen(Danach::Oeffnen);
    }

    /// Strg+S (bzw. Strg+Umschalt+S = unter neuem Namen)
    pub fn projekt_speichern(&mut self, unter: bool, danach: Danach) {
        if self.pv.laden.is_some() {
            return;
        }
        match self.pv.pfad.clone() {
            Some(p) if !unter => {
                if self.in_datei(&p) {
                    self.ausfuehren(danach);
                }
            }
            _ => {
                let name = self.pv.pfad.as_deref().map(anzeige_name).or_else(|| {
                    let erstes = self.projekt.clips.first().map(|c| c.medien_id);
                    erstes.and_then(|id| self.medium(id)).map(|m| anzeige_name(&m.pfad))
                });
                let ordner = self
                    .pv
                    .pfad
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                    .or_else(|| self.pv.ordner.clone())
                    .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Documents")))
                    .unwrap_or_default();
                self.pv.dialog = Some((SpeichernDialog::neu(&name.unwrap_or_else(|| "Projekt".into()), ordner), danach));
            }
        }
    }

    /// Fenster schliessen? Bei ungespeicherten Aenderungen erst fragen (false).
    pub fn schliessen_anfragen(&mut self) -> bool {
        if self.beenden {
            return true;
        }
        self.geaendert_pruefen();
        if self.pv.geaendert && self.pv.wiederherstellen.is_none() {
            self.anfragen(Danach::Beenden);
            return false;
        }
        if self.pv.wiederherstellen.is_none() {
            self.pv.sicherung_loeschen();
        }
        true
    }

    fn anfragen(&mut self, danach: Danach) {
        if self.pv.dialog_offen() {
            return;
        }
        self.geaendert_pruefen();
        if !self.pv.geaendert {
            return self.ausfuehren(danach);
        }
        self.pv.frage = Some((
            Frage {
                titel: "Änderungen speichern?".into(),
                text: format!("Das Projekt „{}“ hat ungespeicherte Änderungen.", self.pv.name()),
                knoepfe: vec!["Speichern", "Nicht speichern", "Abbrechen"],
            },
            FrageArt::Ungespeichert(danach),
        ));
    }

    fn ausfuehren(&mut self, danach: Danach) {
        match danach {
            Danach::Nichts => {}
            Danach::Neu => {
                self.leeren();
                self.pv.melden("Neues Projekt".into(), false);
            }
            Danach::Oeffnen => self.dateiwahl = Some(Dateiwahl::projekt(self.pv.ordner.clone())),
            Danach::Beenden => {
                self.pv.sicherung_loeschen();
                self.beenden = true;
            }
        }
    }

    pub(super) fn in_datei(&mut self, ziel: &Path) -> bool {
        let text = match self.projekt_text(self.kopf_jetzt(), None) {
            Ok(t) => t,
            Err(e) => {
                self.pv.melden(format!("Nicht gespeichert: {e}"), true);
                return false;
            }
        };
        match projektdatei::speichern(ziel, &text) {
            Ok(()) => {
                self.pv.pfad = Some(ziel.to_path_buf());
                self.pv.ordner = ziel.parent().map(Path::to_path_buf);
                self.pv.gespeichert = self.projekt_text(0.0, None).unwrap_or_default();
                self.pv.geaendert = false;
                self.pv.sicherung_loeschen();
                self.pv.melden(format!("Gespeichert: {}", ziel.display()), false);
                true
            }
            Err(e) => {
                self.pv.melden(format!("Nicht gespeichert: {e}"), true);
                false
            }
        }
    }

    /// Alles leeren: keine Medien, leere Timeline, kein Projektpfad
    fn leeren(&mut self) {
        self.player = None;
        self.belegung = None;
        self.scrub = None;
        self.kopf_scrub = None;
        self.trim = None;
        self.tempo_zug = None;
        self.vorschau_zug = None;
        self.medien_ziehen = None;
        for m in std::mem::take(&mut self.bib.medien) {
            self.film.entfernen(m.id);
            self.wellen.entfernen(m.id);
            self.vergessen.push(m.id);
        }
        self.offen.clear();
        self.fehler.clear();
        self.auswahl = None;
        self.zl.auswahl = None;
        self.projekt = self.frisch(Projekt::default());
        self.kopf = 0.0;
        self.modus = Modus::Quelle;
        self.fokus = Bereich::Medien;
        self.pv.pfad = None;
        self.pv.laden = None;
        self.pv.gespeichert = self.projekt_text(0.0, None).unwrap_or_default();
        self.pv.geaendert = false;
        self.pv.sicherung_loeschen();
    }

    /// Neues Projekt-Objekt mit hoeheren Versionen, damit Player & Co. neu aufbauen
    fn frisch(&self, mut p: Projekt) -> Projekt {
        p.version = self.projekt.version + 1;
        p.ton_version = self.projekt.ton_version + 1;
        p.bild_version = self.projekt.bild_version + 1;
        p
    }

    /// Projektdatei oeffnen (aus dem Datei-Browser)
    pub fn datei_oeffnen(&mut self, pfad: PathBuf) {
        self.pv.ordner = pfad.parent().map(Path::to_path_buf);
        match projektdatei::laden(&pfad) {
            Ok(inh) => self.laden_starten(inh, Some(pfad), false),
            Err(e) => self.pv.melden(format!("Projekt nicht geöffnet: {e}"), true),
        }
    }

    fn laden_starten(&mut self, inhalt: Inhalt, pfad: Option<PathBuf>, wiederhergestellt: bool) {
        self.leeren();
        let mut ids = HashMap::new();
        for (alt, p) in &inhalt.medien {
            if ids.contains_key(alt) || self.offen.iter().any(|o| o.0 == *p) {
                continue;
            }
            let id = self.bib.neue_id();
            ids.insert(*alt, id);
            self.analysieren(p.clone(), id);
        }
        self.pv.laden = Some(Laden { inhalt, pfad, wiederhergestellt, ids });
    }

    fn laden_abschliessen(&mut self) {
        let Some(mut l) = self.pv.laden.take() else { return };
        let da: HashMap<u32, u32> = l.ids.into_iter().filter(|(_, neu)| self.bib.medien.iter().any(|m| m.id == *neu)).collect();
        let fehlen = l.inhalt.medien.len().saturating_sub(da.len());
        let weg = l.inhalt.medien_zuordnen(&da);
        let kopf = l.inhalt.kopf;
        let uebersprungen = l.inhalt.uebersprungen;
        self.pv.pfad = if l.wiederhergestellt { l.inhalt.quelle.take() } else { l.pfad };
        let p = self.frisch(l.inhalt.projekt());
        self.projekt = p;
        self.kopf = kopf.clamp(0.0, self.projekt.dauer());
        if !self.projekt.clips.is_empty() || !self.projekt.ueber_clips.is_empty() || !self.projekt.ton_clips.is_empty() {
            self.modus = Modus::Timeline;
            self.fokus = Bereich::Timeline;
            self.zl.anpassen(self.projekt.dauer());
        }
        self.auswahl = self.bib.medien.first().map(|m| m.id);
        // Wiederhergestellt = noch nicht gespeichert; sonst ist der geladene Stand der gespeicherte
        // (auch wenn Clips fehlen: die Datei bleibt unangetastet, solange nicht gespeichert wird)
        self.pv.gespeichert = if l.wiederhergestellt { String::new() } else { self.projekt_text(0.0, None).unwrap_or_default() };
        self.geaendert_pruefen();
        let mut text = if l.wiederhergestellt { format!("Wiederhergestellt: {}", self.pv.name()) } else { format!("Geöffnet: {}", self.pv.name()) };
        let mut problem = false;
        if fehlen > 0 {
            problem = true;
            text.push_str(&format!(
                " – {fehlen} Datei(en) nicht gefunden{}",
                if weg > 0 { format!(", {weg} Clip(s) weggelassen. Beim Speichern gehen sie verloren.") } else { String::new() }
            ));
        }
        if uebersprungen > 0 {
            problem = true;
            text.push_str(&format!(" – {uebersprungen} Zeile(n) unlesbar"));
        }
        self.pv.melden(text, problem);
    }

    // ------------------------------------------------------------ Dialoge

    /// Speichern-Dialog und Fragen obenauf zeichnen
    pub(super) fn projekt_dialoge(&mut self, g: &Grafik, e: &Eingabe, fenster: R) {
        let ui = Ui { g, e, gesperrt: false };
        if let Some((mut d, danach)) = self.pv.dialog.take() {
            match d.zeichnen(&ui, fenster) {
                SpeichernErgebnis::Offen => self.pv.dialog = Some((d, danach)),
                SpeichernErgebnis::Abbrechen => self.pv.ordner = Some(d.ordner().to_path_buf()),
                SpeichernErgebnis::Speichern(ziel) => {
                    if self.in_datei(&ziel) {
                        self.ausfuehren(danach);
                    } else {
                        self.pv.dialog = Some((d, danach));
                    }
                }
            }
            return;
        }
        let Some((f, art)) = self.pv.frage.take() else { return };
        match (f.zeichnen(&ui, fenster), art) {
            (None, art) => self.pv.frage = Some((f, art)),
            (Some(0), FrageArt::Ungespeichert(danach)) => self.projekt_speichern(false, danach),
            (Some(1), FrageArt::Ungespeichert(danach)) => self.ausfuehren(danach),
            (Some(_), FrageArt::Ungespeichert(_)) => {}
            (Some(0), FrageArt::Wiederherstellen) => {
                if let Some(inh) = self.pv.wiederherstellen.take() {
                    self.laden_starten(inh, None, true);
                }
            }
            (Some(_), FrageArt::Wiederherstellen) => {
                self.pv.wiederherstellen = None;
                self.pv.sicherung_loeschen();
            }
        }
    }
}
