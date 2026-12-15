//! Zustand und Aufbau des Hauptfensters: Kopf, Medien, Vorschau mit Player,
//! Eigenschaften, Timeline - plus Import im Hintergrund.
//!
//! Die Vorschau zeigt entweder eine **Quelle** (Klick auf eine Medienkachel) oder
//! die **Timeline** (Klick in die Timeline). Tasten wirken auf das, was gerade zu
//! sehen ist.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use crate::dateiwahl::{Dateiwahl, Ergebnis};
use crate::export::{ExportClip, ExportTonClip, ExportUeberClip};
use crate::exportdialog::{DialogErgebnis, ExportDialog, ExportKontext};
use crate::filmstreifen::Filmstreifen;
use crate::wellenform::Wellenform;
use crate::grafik::{Farbe, Grafik, Stil, R};
use crate::medien::{self, Art, Bibliothek, MedienInfo};
use crate::player::{Player, Segment, TonAbschnitt, UeberAbschnitt};
use crate::projekt::{BildEinst, FreiClip, Lage, TonEinst, UeArt, Uebergang, BILDSPUREN_MAX, GROESSE_MAX, GROESSE_MIN, ZUSCHNITT_MAX};
use crate::projekt::Projekt;
use crate::ui::{self, sym, KnopfArt, ReglerPhase, Taste, Ui};
use crate::zeitleiste::{Aktion, Kontext, Zeitleiste};

mod projekte;
mod texte;
mod uebergaenge;

pub enum Nachricht {
    Fertig(PathBuf, u32, Result<MedienInfo, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modus {
    Quelle,
    Timeline,
}

/// Wofuer der Player gerade gebaut ist
#[derive(Clone, Copy, PartialEq, Eq)]
enum Belegung {
    Quelle(u32),
    Timeline(u64),
    /// Beim Trimmen: Bild an der Schnittkante aus dieser Quelle
    Trim(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bereich {
    Medien,
    Timeline,
}

/// Eine Medienkachel wird gezogen (auf die Timeline)
struct MedienZiehen {
    id: u32,
    start: (f32, f32),
    aktiv: bool,
}

pub struct App {
    pub bib: Bibliothek,
    auswahl: Option<u32>,
    dateiwahl: Option<Dateiwahl>,
    letzter_ordner: Option<PathBuf>,
    /// Import: wartende und laufende Dateien
    offen: Vec<(PathBuf, u32)>,
    sender: Sender<Nachricht>,
    empfaenger: Receiver<Nachricht>,
    fehler: Vec<String>,
    medien_scroll: f32,
    weck: Arc<dyn Fn() + Send + Sync>,
    pub ffmpeg_version: String,
    /// ffmpeg.exe im Programmordner (Export)
    ffmpeg: Option<PathBuf>,
    export_dialog: Option<ExportDialog>,
    /// Zuletzt gewaehlter Exportordner
    export_ordner: Option<PathBuf>,
    /// Nur Test: Timeline sofort hierhin exportieren
    pub test_export: Option<PathBuf>,
    // Timeline (N3)
    projekt: Projekt,
    zl: Zeitleiste,
    film: Filmstreifen,
    wellen: Wellenform,
    /// Position auf der Timeline
    kopf: f64,
    modus: Modus,
    reiter: Reiter,
    /// Tempo-Regler wird gezogen: (Clip, Tempo) - erst beim Loslassen anwenden,
    /// weil jede Tempo-Aenderung die Timeline (und den Player) neu aufbaut
    tempo_zug: Option<(u32, f64)>,
    /// Tempo liess sich nicht setzen (Ton-Clip wuerde den Nachbarn ueberlappen)
    tempo_passt_nicht: Option<u32>,
    fokus: Bereich,
    medien_ziehen: Option<MedienZiehen>,
    /// Bild-in-Bild wird im Vorschaubild gezogen (Lage)
    vorschau_zug: Option<VorschauZug>,
    /// Text im Vorschaubild ziehen bzw. gerade eingetippter Text (Stufe 6b)
    text_zug: Option<texte::TextZug>,
    text_eingabe: Option<u32>,
    /// Der Text ist noch der Platzhalter: das erste Zeichen ersetzt ihn
    text_platzhalter: bool,
    /// Schreibmarke im eingetippten Text (Zeichen, nicht Bytes)
    text_marke: usize,
    /// Stand der Toneinstellungen, die der Player schon hat
    ton_version: u64,
    bild_version: u64,
    /// Trimmen: (Medium, Quellzeit der Schnittkante)
    trim: Option<(u32, f64)>,
    /// Entfernte Medien: GPU-Bilder beim naechsten Zeichnen freigeben
    vergessen: Vec<u32>,
    // Wiedergabe
    player: Option<Player>,
    belegung: Option<Belegung>,
    /// Statistik-Overlay (Taste I)
    statistik: bool,
    /// Regler wird gerade gezogen
    scrub: Option<Scrub>,
    /// Abspielkopf in der Timeline wird gezogen
    kopf_scrub: Option<Scrub>,
    braucht_bilder: bool,
    /// Nur Test: nach dem Oeffnen sofort abspielen, am Ende Statistik ausgeben
    pub test_abspielen: bool,
    /// Nur Test: alle Medien an die Timeline haengen und die Timeline zeigen
    pub test_timeline: bool,
    test_timeline_fertig: bool,
    test_gemeldet: bool,
    /// Projekte speichern/oeffnen, automatische Sicherung (Stufe 6)
    pv: projekte::Verwaltung,
    /// Fenster darf jetzt zu (nach der Frage nach ungespeicherten Aenderungen)
    pub beenden: bool,
}

impl App {
    pub fn neu(weck: Arc<dyn Fn() + Send + Sync>, ffmpeg_version: String, ffmpeg: Option<PathBuf>, daten: PathBuf) -> App {
        let (sender, empfaenger) = channel();
        let pv = projekte::Verwaltung::neu(daten, weck.clone());
        let mut app = App {
            bib: Bibliothek::default(),
            auswahl: None,
            dateiwahl: None,
            letzter_ordner: None,
            offen: Vec::new(),
            sender,
            empfaenger,
            fehler: Vec::new(),
            medien_scroll: 0.0,
            film: Filmstreifen::neu(weck.clone()),
            wellen: Wellenform::neu(weck.clone()),
            weck,
            ffmpeg_version,
            ffmpeg,
            export_dialog: None,
            export_ordner: None,
            test_export: None,
            projekt: Projekt::default(),
            zl: Zeitleiste::default(),
            kopf: 0.0,
            modus: Modus::Quelle,
            reiter: Reiter::Bild,
            tempo_zug: None,
            tempo_passt_nicht: None,
            fokus: Bereich::Medien,
            medien_ziehen: None,
            vorschau_zug: None,
            text_zug: None,
            text_eingabe: None,
            text_platzhalter: false,
            text_marke: 0,
            trim: None,
            ton_version: 0,
            bild_version: 0,
            vergessen: Vec::new(),
            player: None,
            belegung: None,
            statistik: false,
            kopf_scrub: None,
            scrub: None,
            braucht_bilder: false,
            test_abspielen: false,
            test_timeline: false,
            test_timeline_fertig: false,
            test_gemeldet: false,
            pv,
            beenden: false,
        };
        app.projekt_start();
        app
    }

    /// Nur Tests: automatische Sicherung aus (None) oder mit eigenem Takt
    #[allow(dead_code)]
    pub fn test_sicherung(&mut self, takt: Option<std::time::Duration>) {
        self.pv.test_einstellen(takt);
    }

    pub fn dateiwahl_oeffnen(&mut self) {
        if self.dateiwahl.is_none() {
            self.dateiwahl = Some(Dateiwahl::neu(self.letzter_ordner.clone()));
        }
    }

    #[allow(dead_code)]
    pub fn dateiwahl_oeffnen_in(&mut self, ordner: PathBuf) {
        self.letzter_ordner = Some(ordner);
        self.dateiwahl = None;
        self.dateiwahl_oeffnen();
    }

    /// Dateien (oder Ordner: deren Mediendateien, nicht rekursiv) importieren.
    pub fn importieren(&mut self, pfade: Vec<PathBuf>) {
        let mut liste = Vec::new();
        for p in pfade {
            if p.is_dir() {
                if let Ok(it) = std::fs::read_dir(&p) {
                    let mut v: Vec<PathBuf> =
                        it.flatten().map(|e| e.path()).filter(|q| q.is_file() && medien::ist_medium(q)).collect();
                    v.sort();
                    liste.extend(v);
                }
            } else if p.is_file() {
                liste.push(p);
            }
        }
        self.fehler.clear();
        for p in liste {
            if self.bib.enthaelt(&p) || self.offen.iter().any(|o| o.0 == p) {
                continue;
            }
            let id = self.bib.neue_id();
            self.analysieren(p, id);
        }
    }

    /// Kopfdaten einer Datei im Hintergrund lesen (kurz) - ein Faden je Datei.
    fn analysieren(&mut self, p: PathBuf, id: u32) {
        self.offen.push((p.clone(), id));
        let s = self.sender.clone();
        let weck = self.weck.clone();
        std::thread::spawn(move || {
            let erg = medien::analysieren(&p, id).map_err(|e| {
                format!("{}: {e}", p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
            });
            let _ = s.send(Nachricht::Fertig(p, id, erg));
            weck();
        });
    }

    /// Ergebnisse aus dem Hintergrund uebernehmen. true = etwas hat sich geaendert.
    pub fn abholen(&mut self) -> bool {
        let mut neu = false;
        while let Ok(n) = self.empfaenger.try_recv() {
            match n {
                // Inzwischen verworfen (neues Projekt geoeffnet): nicht mehr uebernehmen
                Nachricht::Fertig(pfad, id, _) if !self.offen.contains(&(pfad.clone(), id)) => {}
                Nachricht::Fertig(pfad, id, Ok(m)) => {
                    self.offen.retain(|o| *o != (pfad.clone(), id));
                    self.film.anfordern(&m);
                    self.wellen.anfordern(&m);
                    self.bib.medien.push(m);
                    self.bib.medien.sort_by_key(|m| m.id);
                }
                Nachricht::Fertig(pfad, id, Err(e)) => {
                    self.offen.retain(|o| *o != (pfad.clone(), id));
                    self.fehler.push(e);
                }
            }
            neu = true;
        }
        if self.auswahl.is_none() {
            self.auswahl = self.bib.medien.first().map(|m| m.id);
        }
        if self.test_timeline && !self.test_timeline_fertig && self.offen.is_empty() && !self.bib.medien.is_empty() {
            self.test_timeline_fertig = true;
            // Test: Bild-in-Bild "start,x,y,groesse,deckkraft;..." - je Angabe kommt eines der
            // letzten Medien (kein Ton) auf eine Bild-in-Bild-Spur statt auf die Hauptspur
            let ueber_test: Vec<Vec<f32>> = std::env::var("VIDEOEDITOR_TESTUEBER")
                .map(|t| t.split(';').map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect()).filter(|w: &Vec<f32>| w.len() == 5).collect())
                .unwrap_or_default();
            let bildmedien: Vec<u32> = self.bib.medien.iter().filter(|m| m.art != Art::Audio).map(|m| m.id).collect();
            let ab = bildmedien.len().saturating_sub(ueber_test.len()).max(1);
            let ueber_ids: Vec<u32> = bildmedien[ab.min(bildmedien.len())..].to_vec();
            for m in self.bib.medien.clone() {
                if let Some(j) = ueber_ids.iter().position(|&id| id == m.id) {
                    let w = &ueber_test[j];
                    if let Some(id) = self.projekt.ueber_einfuegen(&m, w[0] as f64, j) {
                        self.projekt.lage_setzen(id, Lage { x: w[1], y: w[2], groesse: w[3], deckkraft: w[4] });
                        self.zl.auswahl = Some(id);
                    }
                } else if m.art == Art::Audio {
                    // Test: Musik ab 1 s auf die erste freie Tonspur
                    self.projekt.ton_einfuegen(&m, 1.0, 0);
                } else {
                    self.projekt.einfuegen(&m, None);
                }
            }
            // Test: Bildeinstellungen fuer den ersten Clip "hell,kontrast,saett,drehung,l,o,r,u"
            if let Ok(t) = std::env::var("VIDEOEDITOR_TESTBILD") {
                let w: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if let (8, Some(c)) = (w.len(), self.projekt.clips.first().copied()) {
                    let b = BildEinst { helligkeit: w[0], kontrast: w[1], saettigung: w[2], drehung: w[3] as u8 % 4, zuschnitt: [w[4], w[5], w[6], w[7]] };
                    self.projekt.bild_setzen(c.id, b);
                    self.zl.auswahl = Some(c.id);
                }
            }
            // Test: Tempo je Clip der Hauptspur, z. B. "2,0.5" (fehlende = 1)
            if let Ok(t) = std::env::var("VIDEOEDITOR_TESTTEMPO") {
                let ids: Vec<u32> = self.projekt.clips.iter().map(|c| c.id).collect();
                for (id, x) in ids.into_iter().zip(t.split(',')) {
                    if let Ok(v) = x.trim().parse::<f64>() {
                        self.projekt.tempo_setzen(id, v);
                    }
                }
            }
            // Test: Ton des ersten Clips abtrennen
            if std::env::var("VIDEOEDITOR_TESTABTRENNEN").is_ok() {
                if let Some(c) = self.projekt.clips.first().copied() {
                    let medien = self.bib.medien.clone();
                    self.projekt.ton_abtrennen(c.id, &medien);
                }
            }
            // Test: jeden Clip in n Teile schneiden (viele Uebergaenge)
            let teile = std::env::var("VIDEOEDITOR_TESTTIMELINE").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
            for c in self.projekt.clips.clone() {
                let start = self.projekt.index(c.id).map_or(0.0, |i| self.projekt.start(i));
                for j in 1..teile.max(1) {
                    self.projekt.teilen(start + c.dauer() * j as f64 / teile as f64);
                }
            }
            // Test: Uebergang an allen Schnitten, "art,dauer" (art = Nummer, 1 = Ueberblenden)
            // oder je Schnitt "art,dauer;art,dauer;…"
            if let Ok(t) = std::env::var("VIDEOEDITOR_TESTUEBERGANG") {
                let liste: Vec<Uebergang> = t
                    .split(';')
                    .filter_map(|x| {
                        let (a, d) = x.split_once(',')?;
                        Some(Uebergang { art: UeArt::aus_nummer(a.trim().parse().ok()?), dauer: d.trim().parse().ok()? })
                    })
                    .collect();
                let ids: Vec<u32> = self.projekt.clips.iter().skip(1).map(|c| c.id).collect();
                for (j, id) in ids.into_iter().enumerate() {
                    if let Some(u) = liste.get(j).or(liste.last().filter(|_| liste.len() == 1)) {
                        self.projekt.uebergang_setzen(id, *u);
                    }
                }
            }
            // Test: Kopf an diese Stelle (Sekunden)
            if let Some(k) = std::env::var("VIDEOEDITOR_TESTKOPF").ok().and_then(|v| v.parse::<f64>().ok()) {
                self.kopf = k;
            }
            self.modus = Modus::Timeline;
            // Test: Projekt hierhin speichern
            if let Ok(z) = std::env::var("VIDEOEDITOR_TESTSPEICHERN") {
                let ok = self.in_datei(std::path::Path::new(&z));
                eprintln!("TEST-GESPEICHERT {ok}");
            }
        }
        if let (Some(ziel), false) = (self.test_export.clone(), self.projekt.ist_leer() || !self.offen.is_empty()) {
            self.test_export = None;
            self.export_oeffnen();
            if let Some(mut d) = self.export_dialog.take() {
                d.sofort_starten(ziel);
                self.export_dialog = Some(d);
            }
        }
        self.projekt_pflegen();
        neu
    }

    // ------------------------------------------------------------ Wiedergabe

    /// Muss weiter gezeichnet werden (Wiedergabe laeuft)?
    pub fn braucht_bilder(&self) -> bool {
        self.braucht_bilder
    }

    fn medium(&self, id: u32) -> Option<&MedienInfo> {
        self.bib.medien.iter().find(|m| m.id == id)
    }

    fn segment_fuer(m: &MedienInfo, ein: f64, aus: f64, start: f64, ton: TonEinst, bild: BildEinst, tempo: f64) -> Segment {
        Segment {
            tempo: if m.art == Art::Bild { 1.0 } else { tempo },
            ton,
            bild,
            pfad: m.pfad.clone(),
            quell_dauer: m.dauer,
            ein,
            aus,
            start,
            drehung: m.video.as_ref().map_or(0, |v| v.drehung),
            standbild: m.art == Art::Bild,
            uebergang: (UeArt::Keiner, 0.0),
        }
    }

    /// Ton fuer den Player: Clips der Tonspuren, dann der Ton der Bild-in-Bild-Videos.
    /// Player-Aufbau und Lautstaerke-Regler nehmen beide diese Reihenfolge.
    fn ton_quellen(&self) -> Vec<(&MedienInfo, FreiClip)> {
        let ton = self.projekt.ton_clips.iter().filter_map(|c| Some((self.medium(c.medien_id)?, *c)));
        let ueber = self.ueber_quellen().into_iter().filter(|(m, _)| m.art == Art::Video && m.audio.is_some());
        ton.chain(ueber).collect()
    }

    /// Bild-in-Bild-Clips mit ihrem Medium (Reihenfolge wie im Projekt)
    fn ueber_quellen(&self) -> Vec<(&MedienInfo, FreiClip)> {
        self.projekt.ueber_clips.iter().filter_map(|c| Some((self.medium(c.medien_id)?, *c))).collect()
    }

    /// Was soll der Player gerade zeigen?
    fn soll_belegung(&self) -> Option<Belegung> {
        if let Some((id, _)) = self.trim {
            return Some(Belegung::Trim(id));
        }
        match self.modus {
            Modus::Quelle => self.auswahl.map(Belegung::Quelle),
            Modus::Timeline if self.projekt.ist_leer() => None,
            // Waehrend des Ziehens in der Timeline nicht neu aufbauen
            Modus::Timeline if self.zl.zieht() && matches!(self.belegung, Some(Belegung::Timeline(_))) => self.belegung,
            Modus::Timeline => Some(Belegung::Timeline(self.projekt.version)),
        }
    }

    /// Player zur Anzeige passend halten und das faellige Bild hochladen.
    /// Laeuft vor `beginnen` (Direct3D-Arbeit ausserhalb des Direct2D-Bildes).
    fn player_pflegen(&mut self, g: &Grafik) {
        for id in self.vergessen.drain(..) {
            g.bgra_vergessen(id);
        }
        let soll = self.soll_belegung();
        if soll != self.belegung {
            let war_laufend = self.player.as_ref().is_some_and(|p| p.laeuft());
            if let (Some(Belegung::Timeline(_)), Some(p)) = (self.belegung, &self.player) {
                self.kopf = p.position();
            }
            // Timeline -> Timeline (nach einer Aenderung): altes Bild stehen lassen
            let gleich_art = matches!((self.belegung, soll), (Some(Belegung::Timeline(_)), Some(Belegung::Timeline(_))));
            if !gleich_art {
                g.video_leeren();
            }
            // Bild-in-Bild-Ebenen ebenso stehen lassen, bis der neue Player sie fuellt
            let alt_sichtbar = self.player.as_ref().filter(|_| gleich_art).map(|p| p.sichtbar.clone());
            self.player = None;
            self.scrub = None;
            self.belegung = soll;
            self.test_gemeldet = false;
            let neu = match soll {
                Some(Belegung::Quelle(id)) | Some(Belegung::Trim(id)) => self.medium(id).map(|m| {
                    let seg = Self::segment_fuer(m, 0.0, m.dauer.max(0.04), 0.0, TonEinst::default(), BildEinst::default(), 1.0);
                    let t = if let Some((_, q)) = self.trim { q } else { 0.0 };
                    Player::neu(vec![seg], Vec::new(), Vec::new(), 0, 0.0, t, self.weck.clone())
                }),
                Some(Belegung::Timeline(_)) => {
                    let mut segs = Vec::new();
                    for (i, c) in self.projekt.clips.iter().enumerate() {
                        if let Some(m) = self.medium(c.medien_id) {
                            let mut seg = Self::segment_fuer(m, c.ein, c.aus, self.projekt.start(i), c.ton, c.bild, c.tempo);
                            seg.uebergang = (c.uebergang.art, self.projekt.ueberlappung(i));
                            segs.push(seg);
                        }
                    }
                    let start = self.projekt.haupt_dauer();
                    // Laenge = laengste Spur (Ton- und Bild-in-Bild-Clips koennen weiter reichen)
                    self.kopf = self.kopf.min(self.projekt.dauer().max(start));
                    let tonclips = self
                        .ton_quellen()
                        .into_iter()
                        .map(|(m, c)| TonAbschnitt { pfad: m.pfad.clone(), quell_dauer: m.dauer, ein: c.ein, aus: c.aus, start: c.start, ton: c.ton, tempo: c.tempo })
                        .collect();
                    let ueber = self
                        .ueber_quellen()
                        .into_iter()
                        .map(|(m, c)| UeberAbschnitt { seg: Self::segment_fuer(m, c.ein, c.aus, c.start, c.ton, c.bild, c.tempo), spur: c.spur, id: c.id })
                        .collect();
                    self.bild_version = self.projekt.bild_version;
                    self.ton_version = self.projekt.ton_version;
                    let mut p = Player::neu(segs, tonclips, ueber, BILDSPUREN_MAX, self.projekt.dauer(), self.kopf, self.weck.clone());
                    if let Some(s) = alt_sichtbar.filter(|s| s.len() == p.sichtbar.len()) {
                        p.sichtbar = s;
                    }
                    Some(p)
                }
                None => None,
            };
            if let Some(mut p) = neu {
                if (self.test_abspielen && !matches!(soll, Some(Belegung::Trim(_)))) || (war_laufend && gleich_art) {
                    p.abspielen();
                }
                self.player = Some(p);
            }
        }
        // Lautstaerke/Blenden geaendert (Regler): live an den Player, ohne Neuaufbau
        if matches!(self.belegung, Some(Belegung::Timeline(_))) && self.ton_version != self.projekt.ton_version {
            self.ton_version = self.projekt.ton_version;
            if let Some(p) = &self.player {
                let medien = &self.bib.medien;
                let da = |id: u32| medien.iter().any(|m| m.id == id);
                let a = self.projekt.clips.iter().filter(|c| da(c.medien_id)).map(|c| c.ton).collect();
                let b = self.ton_quellen().into_iter().map(|(_, c)| c.ton).collect();
                p.ton_setzen(a, b);
            }
        }
        // Bildeinstellungen geaendert (Regler): live, angezeigtes Bild wird neu umgerechnet
        if matches!(self.belegung, Some(Belegung::Timeline(_))) && self.bild_version != self.projekt.bild_version {
            self.bild_version = self.projekt.bild_version;
            let medien = &self.bib.medien;
            let b = self.projekt.clips.iter().filter(|c| medien.iter().any(|m| m.id == c.medien_id)).map(|c| c.bild).collect();
            let u = self.ueber_quellen().into_iter().map(|(_, c)| c.bild).collect();
            if let Some(p) = &mut self.player {
                p.bild_setzen(b, u);
            }
        }
        // Trimmen: Bild an der Schnittkante
        if let (Some((_, q)), Some(p)) = (self.trim, self.player.as_mut()) {
            if (p.position() - q).abs() > 1e-4 {
                p.scrubben(q);
            }
        }
        self.braucht_bilder = false;
        if let Some(p) = &mut self.player {
            let toleranz = 0.5 / g.bildrate();
            self.braucht_bilder = p.bild_waehlen(toleranz, |ebene, b, drehung, einst| {
                g.video_hochladen(ebene, b, drehung, einst);
            });
            if matches!(self.belegung, Some(Belegung::Timeline(_))) && self.kopf_scrub.is_none() {
                self.kopf = p.position();
            }
            // Grafikgeraet neu angelegt: angehaltenes Bild neu holen
            if !p.laeuft() && p.angezeigt.is_some() && g.video_verfuegbar() && g.video_verhaeltnis().is_none() {
                let pos = p.position();
                p.angezeigt = None;
                p.suchen(pos, true);
            }
            if self.test_abspielen && p.am_ende && !self.test_gemeldet {
                self.test_gemeldet = true;
                eprintln!("TEST-STATISTIK {}", statistik_text(p).join(" | "));
            }
        }
    }

    // ------------------------------------------------------------ Zeichnen

    pub fn zeichnen(&mut self, g: &Grafik, e: &crate::ui::Eingabe, fenster: R) {
        self.player_pflegen(g);
        g.beginnen(ui::HINTERGRUND);
        let ui = Ui { g, e, gesperrt: self.dateiwahl.is_some() || self.export_dialog.is_some() || self.pv.dialog_offen() };

        let (kopf, rest) = fenster.oben_ab(44.0);
        let (zeitleiste, mitte) = rest.unten_ab(self.zl.hoehe(&self.projekt).min(rest.h * 0.55));
        self.kopf(&ui, kopf);
        let (medien, rest) = mitte.links_ab(300.0);
        let (eigen, player) = rest.rechts_ab(280.0);
        self.medien(&ui, medien);
        self.player(&ui, player);
        self.eigenschaften(&ui, eigen);
        self.zeitleiste(&ui, zeitleiste);
        self.medien_ziehen_beenden(&ui);

        // Trennlinien
        g.linie((medien.rechts() - 0.5, mitte.y), (medien.rechts() - 0.5, mitte.unten()), ui::RAND, 1.0);
        g.linie((eigen.x + 0.5, mitte.y), (eigen.x + 0.5, mitte.unten()), ui::RAND, 1.0);
        g.linie((fenster.x, zeitleiste.y + 0.5), (fenster.rechts(), zeitleiste.y + 0.5), ui::RAND, 1.0);

        self.text_eingabe_pruefen();
        // Waehrend ein Text eingetippt wird, gehen Tasten an das Textfeld
        if let Some(t) = ui.taste().filter(|_| self.text_eingabe.is_none()) {
            self.taste(t, e);
        }
        if self.player.as_ref().is_some_and(|p| p.laeuft()) || self.zl.zieht() || self.medien_ziehen.is_some() || self.vorschau_zug.is_some() || self.text_zug.is_some() {
            self.braucht_bilder = true;
        }

        // Datei-Browser obenauf
        if let Some(mut dw) = self.dateiwahl.take() {
            let ui2 = Ui { g, e, gesperrt: false };
            match dw.zeichnen(&ui2, fenster) {
                Ergebnis::Offen => self.dateiwahl = Some(dw),
                Ergebnis::Abbrechen => self.letzter_ordner = dw.ordner().map(|p| p.to_path_buf()),
                Ergebnis::Importieren(v) => {
                    self.letzter_ordner = dw.ordner().map(|p| p.to_path_buf());
                    self.importieren(v);
                }
                Ergebnis::Projekt(p) => self.datei_oeffnen(p),
                Ergebnis::Ordner(_) => {}
            }
        }

        // Export-Dialog obenauf
        if let Some(mut d) = self.export_dialog.take() {
            let ui2 = Ui { g, e, gesperrt: false };
            let k = self.export_kontext();
            let bib = &self.bib;
            match d.zeichnen(&ui2, fenster, &k, |p| bib.ist_quelle(p)) {
                DialogErgebnis::Offen => {
                    self.braucht_bilder |= d.laeuft();
                    if let (Some((phase, sicher)), true, false) = (d.ergebnis(), self.test_timeline || cfg!(debug_assertions) && std::env::var_os("VIDEOEDITOR_TESTPROJEKT").is_some(), self.test_gemeldet) {
                        self.test_gemeldet = true;
                        eprintln!("TEST-EXPORT {phase:?} sicher={sicher}");
                    }
                    self.export_dialog = Some(d);
                }
                DialogErgebnis::Schliessen => self.export_ordner = Some(d.ordner().to_path_buf()),
            }
        }

        // Projekt speichern / Fragen obenauf
        self.projekt_dialoge(g, e, fenster);
    }

    /// Timeline-Clips mit ihren Medien fuer den Export
    fn export_kontext(&self) -> ExportKontext<'_> {
        let medien = &self.bib.medien;
        ExportKontext {
            clips: self
                .projekt
                .clips
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let info = medien.iter().find(|m| m.id == c.medien_id)?.clone();
                    let uebergang = Uebergang { art: c.uebergang.art, dauer: self.projekt.ueberlappung(i) };
                    Some(ExportClip { info, ein: c.ein, aus: c.aus, ton: c.ton, bild: c.bild, tempo: c.tempo, uebergang })
                })
                .collect(),
            ton_clips: self
                .projekt
                .ton_clips
                .iter()
                .filter_map(|c| {
                    let info = medien.iter().find(|m| m.id == c.medien_id)?.clone();
                    Some(ExportTonClip { info, ein: c.ein, aus: c.aus, start: c.start, ton: c.ton, tempo: c.tempo })
                })
                .collect(),
            ueber_clips: self
                .ueber_quellen()
                .into_iter()
                .map(|(m, c)| ExportUeberClip {
                    info: m.clone(),
                    ein: c.ein,
                    aus: c.aus,
                    start: c.start,
                    spur: c.spur,
                    ton: c.ton,
                    bild: c.bild,
                    tempo: c.tempo,
                    lage: c.lage,
                })
                .collect(),
            text_clips: self.projekt.text_clips.clone(),
            aufloesung: self.projekt.aufloesung(medien),
            fps: self.projekt.fps(medien),
            ffmpeg: self.ffmpeg.as_deref(),
            weck: self.weck.clone(),
        }
    }

    pub fn export_oeffnen(&mut self) {
        if self.export_dialog.is_none() && !self.projekt.ist_leer() {
            let k = self.export_kontext();
            let d = ExportDialog::neu(&k.clips, self.export_ordner.clone());
            self.export_dialog = Some(d);
        }
    }

    fn taste(&mut self, t: Taste, e: &crate::ui::Eingabe) {
        match t {
            Taste::Buchstabe('S') if e.strg => return self.projekt_speichern(e.umschalt, projekte::Danach::Nichts),
            Taste::Buchstabe('O') if e.strg => return self.projekt_oeffnen(),
            Taste::Buchstabe('N') if e.strg => return self.projekt_neu(),
            Taste::Buchstabe('I') if e.strg => return self.dateiwahl_oeffnen(),
            Taste::Buchstabe('E') if e.strg => return self.export_oeffnen(),
            Taste::Buchstabe('Z') if e.strg && !e.umschalt => return self.projekt.rueckgaengig(),
            Taste::Buchstabe('Y') if e.strg => return self.projekt.wiederholen(),
            Taste::Buchstabe('Z') if e.strg => return self.projekt.wiederholen(),
            Taste::Buchstabe('I') => return self.statistik = !self.statistik,
            Taste::Buchstabe('S') => return self.zl.teilen(&mut self.projekt, self.kopf),
            Taste::Plus => return self.zl.zoomen(self.zl.pps * 1.5, None, self.kopf),
            Taste::Minus => return self.zl.zoomen(self.zl.pps / 1.5, None, self.kopf),
            Taste::Entf | Taste::Zurueck => {
                if let (Bereich::Timeline, Some(id)) = (self.fokus, self.zl.ue_auswahl) {
                    return self.uebergang_entfernen(id);
                }
                match (self.fokus, self.zl.auswahl) {
                    (Bereich::Timeline, Some(id)) => self.zl.loeschen(&mut self.projekt, id),
                    (Bereich::Medien, _) if t == Taste::Entf => self.auswahl_entfernen(),
                    _ => {}
                }
                return;
            }
            Taste::Hoch | Taste::Runter if self.fokus == Bereich::Medien => {
                self.auswahl_bewegen(if t == Taste::Hoch { -1 } else { 1 });
                self.modus = Modus::Quelle;
                return;
            }
            _ => {}
        }
        let Some(p) = &mut self.player else { return };
        match t {
            Taste::Leer => p.umschalten(),
            Taste::Buchstabe('K') => p.pause(),
            Taste::Buchstabe('L') => p.abspielen(),
            Taste::Buchstabe('J') => {
                let ziel = p.position() - 5.0;
                p.pause();
                p.suchen(ziel, true);
            }
            // Umschalt: eine Sekunde, sonst ein Bild
            Taste::Rechts | Taste::Links if e.umschalt => {
                let d = if t == Taste::Rechts { 1.0 } else { -1.0 };
                let ziel = p.position() + d;
                p.pause();
                p.suchen(ziel, true);
            }
            Taste::Rechts => p.schritt_vor(),
            Taste::Links => p.schritt_zurueck(),
            Taste::Pos1 => {
                p.pause();
                p.suchen(0.0, true)
            }
            Taste::Ende => {
                let d = p.dauer();
                p.pause();
                p.suchen(d, true)
            }
            _ => {}
        }
    }

    fn auswahl_entfernen(&mut self) {
        if let Some(id) = self.auswahl {
            let i = self.bib.medien.iter().position(|m| m.id == id);
            self.bib.medien.retain(|m| m.id != id);
            self.projekt.medium_entfernen(id);
            self.film.entfernen(id);
            self.wellen.entfernen(id);
            self.vergessen.push(id);
            self.auswahl = i.and_then(|i| self.bib.medien.get(i.min(self.bib.medien.len().saturating_sub(1)))).map(|m| m.id);
        }
    }

    fn auswahl_bewegen(&mut self, d: isize) {
        let n = self.bib.medien.len();
        if n == 0 {
            return;
        }
        let i = self.auswahl.and_then(|id| self.bib.medien.iter().position(|m| m.id == id));
        let neu = match i {
            None => 0,
            Some(i) => (i as isize + d).clamp(0, n as isize - 1) as usize,
        };
        self.auswahl = Some(self.bib.medien[neu].id);
    }

    /// Medium an die Timeline (ans Ende oder an `index`), Kopf an den neuen Clip
    fn an_timeline(&mut self, id: u32, index: Option<usize>) {
        let Some(m) = self.medium(id).cloned() else { return };
        // Musik/Ton: auf eine Tonspur am Kopf
        if m.art == Art::Audio {
            return self.auf_tonspur(id, self.kopf, 0);
        }
        if let Some(neu) = self.projekt.einfuegen(&m, index) {
            self.zl.auswahl = Some(neu);
            if let Some(i) = self.projekt.index(neu) {
                self.kopf = self.projekt.start(i);
            }
            self.modus = Modus::Timeline;
            self.fokus = Bereich::Timeline;
        }
    }

    /// Ton einer Datei (Musik oder Ton eines Videos) auf eine Tonspur legen
    fn auf_tonspur(&mut self, id: u32, t: f64, spur: usize) {
        let Some(m) = self.medium(id).cloned() else { return };
        if let Some(neu) = self.projekt.ton_einfuegen(&m, t, spur) {
            self.zl.auswahl = Some(neu);
            self.modus = Modus::Timeline;
            self.fokus = Bereich::Timeline;
        }
    }

    /// Video oder Foto auf eine Bild-in-Bild-Spur legen (Stufe 5)
    fn auf_ueberspur(&mut self, id: u32, t: f64, spur: usize) {
        let Some(m) = self.medium(id).cloned() else { return };
        if let Some(neu) = self.projekt.ueber_einfuegen(&m, t, spur) {
            self.zl.auswahl = Some(neu);
            self.modus = Modus::Timeline;
            self.fokus = Bereich::Timeline;
            self.reiter = Reiter::Lage;
        }
    }

    fn kopf(&mut self, ui: &Ui, r: R) {
        let g = ui.g;
        g.flaeche(r, ui::PANEL);
        g.linie((r.x, r.unten() - 0.5), (r.rechts(), r.unten() - 0.5), ui::RAND, 1.0);
        let innen = r.innen_xy(14.0, 7.0);
        let (marke, rest) = innen.links_ab(118.0);
        g.text("VideoEditor", marke, Stil::ui(14.0).fett(), ui::AKZENT);
        let bw = ui.knopf_breite(true, "Importieren");
        let (imp, rest) = rest.links_ab(bw);
        if ui.knopf(imp, Some(sym::PLUS), "Importieren", KnopfArt::Normal, true) {
            self.dateiwahl_oeffnen();
        }
        // Projekt: Neu, Oeffnen, Speichern
        let frei = !self.pv.laedt();
        let mut rest = R::neu(rest.x + 16.0, rest.y, rest.w - 16.0, rest.h);
        for (symbol, text, tipp) in [(sym::NEU, "Neu", 0), (sym::OEFFNEN, "Öffnen", 1), (sym::SPEICHERN, "Speichern", 2)] {
            let bw = ui.knopf_breite(true, text);
            let (k, r2) = rest.links_ab(bw);
            if ui.knopf(k, Some(symbol), text, KnopfArt::Flach, frei) {
                match tipp {
                    0 => self.projekt_neu(),
                    1 => self.projekt_oeffnen(),
                    _ => self.projekt_speichern(false, projekte::Danach::Nichts),
                }
            }
            rest = R::neu(r2.x + 4.0, r2.y, r2.w - 4.0, r2.h);
        }
        // Projektname, * = ungespeicherte Aenderungen
        let name = format!("{}{}", self.pv.name(), if self.pv.geaendert { " *" } else { "" });
        let nw = 220.0f32.min(rest.w * 0.4);
        let (name_r, rest) = rest.links_ab(nw);
        g.text(&name, R::neu(name_r.x + 10.0, name_r.y, name_r.w - 10.0, name_r.h), Stil::ui(12.5), ui::LEISE);
        let bw = ui.knopf_breite(true, "Exportieren");
        let (exp, rest) = rest.rechts_ab(bw);
        if ui.knopf(exp, Some(sym::EXPORT), "Exportieren", KnopfArt::Primaer, !self.projekt.ist_leer()) {
            self.export_oeffnen();
        }
        let status = if let Some((m, fehler)) = self.pv.meldung().filter(|_| self.offen.is_empty()) {
            (m.to_string(), if fehler { ui::WARN } else { ui::LEISE })
        } else if !self.offen.is_empty() {
            (format!("Analysiere {} Datei(en) …", self.offen.len()), ui::LEISE)
        } else if let Some(f) = self.fehler.last() {
            let mehr = if self.fehler.len() > 1 { format!(" (+{} weitere)", self.fehler.len() - 1) } else { String::new() };
            (format!("Nicht importiert: {f}{mehr}"), ui::FEHLER)
        } else if self.ffmpeg.is_none() {
            ("ffmpeg.exe fehlt im Programmordner (für den Export nötig)".to_string(), ui::WARN)
        } else {
            (String::new(), ui::LEISE)
        };
        g.text(&status.0, R::neu(rest.x + 16.0, rest.y, rest.w - 32.0, rest.h), Stil::ui(12.0).rechts(), status.1);
    }

    fn medien(&mut self, ui: &Ui, r: R) {
        let g = ui.g;
        g.flaeche(r, ui::PANEL);
        let (kopf, inhalt) = r.oben_ab(34.0);
        let n = self.bib.medien.len();
        ui.panel_kopf(kopf, "Medien", &if n > 0 { n.to_string() } else { String::new() });
        let inhalt = inhalt.innen(10.0);

        if n == 0 && self.offen.is_empty() {
            let mut y = inhalt.y + inhalt.h * 0.28;
            g.text(sym::VIDEO, R::neu(inhalt.x, y, inhalt.w, 40.0), Stil::symbol(30.0), ui::LEISE.alpha(0.6));
            y += 50.0;
            g.text("Noch keine Medien", R::neu(inhalt.x, y, inhalt.w, 20.0), Stil::ui(13.0).mitte(), ui::TEXT);
            y += 22.0;
            g.text("Importieren (Strg+I)", R::neu(inhalt.x, y, inhalt.w, 18.0), Stil::ui(11.5).mitte(), ui::LEISE);
            g.text("oder Dateien hierher ziehen", R::neu(inhalt.x, y + 17.0, inhalt.w, 18.0), Stil::ui(11.5).mitte(), ui::LEISE);
            return;
        }

        // Kacheln wie bisher: auto-fill, mind. 124 breit
        let spalten = ((inhalt.w + 10.0) / (124.0 + 10.0)).floor().max(1.0) as usize;
        let kw = (inhalt.w - (spalten as f32 - 1.0) * 10.0) / spalten as f32;
        let kh = kw * 9.0 / 16.0 + 26.0;
        let gesamt_n = n + self.offen.len();
        let zeilen = gesamt_n.div_ceil(spalten);
        let gesamt_h = zeilen as f32 * (kh + 10.0) - 10.0;
        let max_scroll = (gesamt_h - inhalt.h).max(0.0);
        self.medien_scroll = (self.medien_scroll - ui.rad_in(inhalt) * 60.0).clamp(0.0, max_scroll);

        g.clip(inhalt);
        let mut klick = None;
        let mut anhaengen = None;
        for (i, m) in self.bib.medien.iter().enumerate() {
            let k = kachel_rect(inhalt, i, spalten, kw, kh, self.medien_scroll);
            if k.unten() < inhalt.y || k.y > inhalt.unten() {
                continue;
            }
            let gewaehlt = self.auswahl == Some(m.id) && self.modus == Modus::Quelle;
            kachel(ui, k, m, gewaehlt, &self.film);
            // ＋ = an die Timeline (bei Maus ueber der Kachel)
            let plus = R::neu(k.rechts() - 28.0, k.y + 4.0, 24.0, 24.0);
            let ueber = ui.ueber(k) && inhalt.enthaelt(ui.e.maus) && self.medien_ziehen.is_none();
            if ueber && ui.knopf(plus, Some(sym::PLUS), "", KnopfArt::Normal, true) {
                anhaengen = Some(m.id);
            } else if ui.doppel_in(k) && inhalt.enthaelt(ui.e.maus) {
                anhaengen = Some(m.id);
            } else if ui.gedrueckt_in(k) && inhalt.enthaelt(ui.e.maus) && !(ueber && plus.enthaelt(ui.e.maus)) {
                klick = Some(m.id);
            }
        }
        for (j, (p, _)) in self.offen.iter().enumerate() {
            let k = kachel_rect(inhalt, n + j, spalten, kw, kh, self.medien_scroll);
            let (bild, name) = k.oben_ab(kh - 26.0);
            g.rund(bild, 6.0, ui::PANEL_2.alpha(0.6));
            g.text("wird analysiert …", bild, Stil::ui(11.0).mitte(), ui::LEISE);
            g.text(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), name.innen_xy(2.0, 0.0), Stil::ui(12.0), ui::LEISE);
        }
        g.clip_ende();
        if ui.gedrueckt_in(r) {
            self.fokus = Bereich::Medien;
        }
        if let Some(id) = klick {
            self.auswahl = Some(id);
            self.modus = Modus::Quelle;
            self.medien_ziehen = Some(MedienZiehen { id, start: ui.e.maus, aktiv: false });
        }
        if let Some(id) = anhaengen {
            self.an_timeline(id, None);
        }
    }

    /// Medienkachel auf die Timeline ziehen: loslassen = einfuegen
    fn medien_ziehen_beenden(&mut self, ui: &Ui) {
        let Some(z) = &mut self.medien_ziehen else { return };
        let m = ui.e.maus;
        if !z.aktiv && ((m.0 - z.start.0).abs() > 6.0 || (m.1 - z.start.1).abs() > 6.0) {
            z.aktiv = true;
        }
        let (id, aktiv) = (z.id, z.aktiv);
        if ui.e.losgelassen || !ui.e.links_unten {
            self.medien_ziehen = None;
            if let (true, Some((t, spur))) = (aktiv, self.zl.ueber_ziel(m)) {
                self.auf_ueberspur(id, t, spur);
            } else if let (true, Some((t, spur))) = (aktiv, self.zl.ton_ziel(m)) {
                self.auf_tonspur(id, t, spur);
            } else if aktiv && self.zl.ueber(m) {
                let i = self.zl.einfuege_index(&self.projekt, m.0);
                self.an_timeline(id, Some(i));
            }
        } else if aktiv {
            // Geist an der Maus
            if let Some(name) = self.medium(id).map(|m| m.name.clone()) {
                let (tw, _) = ui.g.mass(&name, Stil::ui(11.5), 220.0);
                let r = R::neu(m.0 + 12.0, m.1 + 8.0, tw + 30.0, 24.0);
                ui.g.rund(r, 5.0, ui::PANEL_2.alpha(0.95));
                ui.g.rund_rahmen(r, 5.0, ui::AKZENT, 1.0);
                ui.g.text(sym::VIDEO, R::neu(r.x + 4.0, r.y, 18.0, r.h), Stil::symbol(11.0), ui::AKZENT);
                ui.g.text(&name, R::neu(r.x + 22.0, r.y, tw + 6.0, r.h), Stil::ui(11.5), ui::TEXT);
            }
        }
    }

    fn player(&mut self, ui: &Ui, r: R) {
        let g = ui.g;
        let (kopf, rest) = r.oben_ab(34.0);
        g.flaeche(kopf, ui::PANEL);
        g.linie((kopf.x, kopf.unten() - 0.5), (kopf.rechts(), kopf.unten() - 0.5), Farbe::hex(0x1d2026), 1.0);
        let quelle = if self.modus == Modus::Quelle { self.gewaehlt().cloned() } else { None };
        let medien = self.bib.medien.clone();
        let (schild_text, name) = match self.modus {
            Modus::Quelle => (if quelle.is_some() { "QUELLE" } else { "–" }, quelle.as_ref().map(|m| m.name.clone()).unwrap_or_default()),
            Modus::Timeline => {
                let (w, h) = self.projekt.aufloesung(&medien);
                ("TIMELINE", format!("{w} × {h} · {} fps", medien::fps_text(self.projekt.fps(&medien))))
            }
        };
        let schild = R::neu(kopf.x + 12.0, kopf.y + 8.0, 66.0, 18.0);
        let schild_farbe = if self.modus == Modus::Timeline { ui::AKZENT.alpha(0.25) } else { Farbe::hex(0x2f343d) };
        g.rund(schild, 4.0, schild_farbe);
        g.text(schild_text, schild, Stil::ui(10.0).mitte().fett(), Farbe::hex(0xc3c8d1));
        g.text(&name, R::neu(schild.rechts() + 10.0, kopf.y, kopf.w - 100.0, kopf.h), Stil::ui(12.0), ui::LEISE);

        let (steuer, buehne) = rest.unten_ab(76.0);
        g.flaeche(buehne, Farbe::hex(0x0b0c0e));
        g.flaeche(steuer, ui::PANEL);
        // Bildflaeche: Quelle im eigenen Seitenverhaeltnis, Timeline im Projektformat
        let rahmen_v = match self.modus {
            Modus::Timeline if self.trim.is_none() => {
                let (w, h) = self.projekt.aufloesung(&medien);
                Some(w as f32 / h.max(1) as f32)
            }
            _ => None,
        };
        let leer_text = match self.modus {
            Modus::Quelle if quelle.is_none() => Some("Kein Clip ausgewählt"),
            Modus::Timeline if self.projekt.ist_leer() => Some("Timeline ist leer"),
            _ => None,
        };
        if let Some(t) = leer_text {
            g.text(t, buehne, Stil::ui(13.0).mitte(), ui::LEISE);
        } else {
            let v_bild = g.video_verhaeltnis();
            let v = rahmen_v.or(v_bild).unwrap_or_else(|| {
                quelle.as_ref().and_then(|m| m.video.as_ref()).map_or(16.0 / 9.0, |v| v.anzeige_breite as f32 / v.anzeige_hoehe.max(1) as f32)
            });
            let flaeche = buehne.innen(16.0).einpassen(v);
            g.flaeche(flaeche, Farbe::hex(0x000000));
            // Im Projektformat: jedes Bild mit Rand einpassen (wie der Export)
            let bild_r = v_bild.map_or(flaeche, |vb| flaeche.einpassen(vb));
            // Hinter dem Ende der Hauptspur (andere Spuren reichen weiter): Schwarz
            let haupt_leer = self.modus == Modus::Timeline && self.player.as_ref().is_some_and(|p| p.haupt_leer);
            let hat_bild = haupt_leer || (quelle.as_ref().is_none_or(|m| m.video.is_some()) && self.haupt_zeichnen(g, flaeche, bild_r));
            if self.modus == Modus::Timeline && self.trim.is_none() {
                self.ueber_vorschau(ui, flaeche);
            }
            if !hat_bild {
                g.rund_rahmen(flaeche, 0.0, ui::RAND, 1.0);
                let sy = match quelle.as_ref().map(|m| m.art) {
                    Some(Art::Audio) => sym::TON,
                    Some(Art::Bild) => sym::BILD,
                    _ => sym::VIDEO,
                };
                let mitte = R::neu(flaeche.x, flaeche.y + flaeche.h / 2.0 - 40.0, flaeche.w, 40.0);
                g.text(sy, mitte, Stil::symbol(26.0), ui::LEISE.alpha(0.7));
                let fehler = self.player.as_ref().and_then(|p| p.aktueller()).and_then(|d| d.g.fehler.get().cloned());
                let text = match (&fehler, &quelle) {
                    (Some(f), _) => format!("Wiedergabe nicht möglich: {f}"),
                    (None, Some(m)) if m.video.is_none() => "Nur Ton".to_string(),
                    _ => "wird geladen …".to_string(),
                };
                let farbe = if fehler.is_some() { ui::FEHLER } else { ui::LEISE };
                g.text(&text, R::neu(flaeche.x + 8.0, mitte.unten() + 4.0, flaeche.w - 16.0, 20.0), Stil::ui(12.0).mitte(), farbe);
            }
            if self.statistik {
                if let Some(p) = &self.player {
                    let zeilen = statistik_text(p);
                    let h = zeilen.len() as f32 * 17.0 + 12.0;
                    let k = R::neu(buehne.x + 10.0, buehne.y + 10.0, 440.0f32.min(buehne.w - 20.0), h);
                    g.rund(k, 6.0, Farbe::hex(0x000000).alpha(0.72));
                    for (i, z) in zeilen.iter().enumerate() {
                        g.text(z, R::neu(k.x + 10.0, k.y + 6.0 + i as f32 * 17.0, k.w - 20.0, 17.0), Stil::mono(11.5), ui::TEXT);
                    }
                }
            }
        }
        let fps = match self.modus {
            Modus::Quelle => quelle.as_ref().and_then(|m| m.video.as_ref()).map_or(30.0, |v| v.fps_nominal),
            Modus::Timeline => self.projekt.fps(&medien),
        };
        let standbild = quelle.as_ref().is_some_and(|m| m.art == Art::Bild);
        self.steuerleiste(ui, steuer, fps, standbild);
    }

    /// Bild der Hauptspur in `bild_r` zeichnen; waehrend eines Uebergangs beide Clips
    /// im Projektbild `f`, mit denselben Formeln wie FFmpeg `xfade` (dort laeuft
    /// `progress` P = 1 - p). Liefert false, wenn noch kein Bild da ist.
    fn haupt_zeichnen(&self, g: &Grafik, f: R, bild_r: R) -> bool {
        use crate::projekt::smoothstep;
        let ue = match self.modus {
            Modus::Timeline if self.trim.is_none() => self.player.as_ref().and_then(|p| p.uebergang),
            _ => None,
        };
        let Some(u) = ue else { return g.video_zeichnen(bild_r) };
        let e_b = crate::player::UE_EBENE;
        let b_r = g.ebene_verhaeltnis(e_b).map_or(f, |v| f.einpassen(v));
        let (p, gp) = (u.p.clamp(0.0, 1.0), 1.0 - u.p.clamp(0.0, 1.0));
        let schieben = |r: R, dx: f32| R::neu(r.x + dx, r.y, r.w, r.h);
        // B wie im Export als volles Bild: seine schwarzen Raender (anderes
        // Seitenverhaeltnis als das Projekt) blenden mit und verdecken A
        let b_voll = |voll: R, b: R, deckkraft: f32| {
            if deckkraft > 0.0 {
                let s = Farbe::hex(0x000000).alpha(deckkraft);
                g.flaeche(R::neu(voll.x, voll.y, voll.w, (b.y - voll.y).max(0.0)), s);
                g.flaeche(R::neu(voll.x, b.unten(), voll.w, (voll.unten() - b.unten()).max(0.0)), s);
                g.flaeche(R::neu(voll.x, b.y, (b.x - voll.x).max(0.0), b.h), s);
                g.flaeche(R::neu(b.rechts(), b.y, (voll.rechts() - b.rechts()).max(0.0), b.h), s);
            }
            g.ebene_zeichnen(e_b, b, deckkraft);
        };
        g.clip(f);
        let hat = match u.art {
            UeArt::Keiner | UeArt::Ueberblenden => {
                let a = g.ebene_zeichnen(0, bild_r, 1.0);
                b_voll(f, b_r, p);
                a
            }
            UeArt::Schwarzblende => {
                // A·wa + B·wb, dazwischen Schwarz
                let wa = smoothstep(0.8, 1.0, gp) * gp;
                let wb = (1.0 - smoothstep(0.2, 1.0, gp)) * p;
                let a = g.ebene_zeichnen(0, bild_r, if wb < 0.999 { wa / (1.0 - wb) } else { 0.0 });
                b_voll(f, b_r, wb);
                a
            }
            UeArt::Wischen => {
                // B erscheint von rechts: rechts von (1 - p) · Breite
                let a = g.ebene_zeichnen(0, bild_r, 1.0);
                let grenze = f.x + gp * f.w;
                g.clip(R::neu(grenze, f.y, (f.rechts() - grenze).max(0.0), f.h));
                b_voll(f, b_r, 1.0);
                g.clip_ende();
                a
            }
            UeArt::Schieben => {
                // A schiebt nach links hinaus, B kommt von rechts nach
                let a = g.ebene_zeichnen(0, schieben(bild_r, -p * f.w), 1.0);
                b_voll(schieben(f, gp * f.w), schieben(b_r, gp * f.w), 1.0);
                a
            }
            UeArt::Zoom => {
                // Erste Haelfte: in die Mitte von A hineinzoomen, zweite: zu B ueberblenden
                let zf = smoothstep(0.5, 1.0, gp).max(1.0 / 400.0);
                let wa = smoothstep(0.0, 0.5, gp);
                let (mx, my) = (f.x + f.w / 2.0, f.y + f.h / 2.0);
                let gross = R::neu(mx + (bild_r.x - mx) / zf, my + (bild_r.y - my) / zf, bild_r.w / zf, bild_r.h / zf);
                g.ebene_zeichnen(e_b, b_r, 1.0);
                g.ebene_zeichnen(0, gross, wa)
            }
        };
        g.clip_ende();
        hat || g.video_verhaeltnis().is_some()
    }

    /// Sichtbare Bild-in-Bild-Ebenen im Projektbild `f`: (Spur, Clip, Rechteck), unterste zuerst
    fn ueber_ebenen(&self, g: &Grafik, f: R) -> Vec<(usize, FreiClip, R)> {
        let Some(p) = &self.player else { return Vec::new() };
        p.sichtbar
            .iter()
            .enumerate()
            .filter_map(|(spur, id)| {
                let c = *self.projekt.ueber_clip((*id)?)?;
                let v = g.ebene_verhaeltnis(spur + 1)?;
                let [x, y, w, h] = c.lage.rechteck(v, f.w, f.h);
                Some((spur, c, R::neu(f.x + x, f.y + y, w, h)))
            })
            .collect()
    }

    /// Bild-in-Bild ueber das Bild der Hauptspur legen (Projektbild `f`). Maus: Clip
    /// anklicken = waehlen, ziehen = verschieben (rastet an der Mitte ein), Ecke des
    /// gewaehlten Clips ziehen = Groesse.
    fn ueber_vorschau(&mut self, ui: &Ui, f: R) {
        let g = ui.g;
        // Texte liegen obenauf: sie bekommen die Maus zuerst
        let (texte, text_genommen, text_rasten) = self.texte_maus(ui, f);
        let ecken = |r: R| [(r.x, r.y), (r.rechts(), r.y), (r.x, r.unten()), (r.rechts(), r.unten())];
        // --- Druecken
        if self.vorschau_zug.is_none() && self.text_zug.is_none() && !text_genommen && ui.gedrueckt_in(f.innen(-10.0)) {
            let ebenen = self.ueber_ebenen(g, f);
            let m = ui.e.maus;
            let an_ecke = |r: R| ecken(r).iter().any(|e| (m.0 - e.0).abs() <= 9.0 && (m.1 - e.1).abs() <= 9.0);
            let gewaehlt = ebenen.iter().find(|e| Some(e.1.id) == self.zl.auswahl && an_ecke(e.2)).map(|e| (*e, true));
            let treffer = gewaehlt.or_else(|| ebenen.iter().rev().find(|e| e.2.enthaelt(m)).map(|e| (*e, false)));
            if let Some(((_, c, r), groesse)) = treffer {
                self.projekt.merken();
                self.zl.auswahl = Some(c.id);
                self.fokus = Bereich::Timeline;
                let mitte = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                let abstand0 = (m.0 - mitte.0).hypot(m.1 - mitte.1).max(1.0);
                self.vorschau_zug = Some(VorschauZug { id: c.id, groesse, maus0: m, lage0: c.lage, mitte, abstand0 });
            }
        }
        // --- Ziehen
        let mut einrasten = (false, false);
        if let Some(z) = self.vorschau_zug {
            let m = ui.e.maus;
            let mut l = z.lage0;
            if z.groesse {
                l.groesse = z.lage0.groesse * (m.0 - z.mitte.0).hypot(m.1 - z.mitte.1) / z.abstand0;
            } else {
                l.x = z.lage0.x + (m.0 - z.maus0.0) / f.w.max(1.0);
                l.y = z.lage0.y + (m.1 - z.maus0.1) / f.h.max(1.0);
                // an der Bildmitte einrasten (Hilfslinie)
                if ((l.x - 0.5) * f.w).abs() < 6.0 {
                    l.x = 0.5;
                    einrasten.0 = true;
                }
                if ((l.y - 0.5) * f.h).abs() < 6.0 {
                    l.y = 0.5;
                    einrasten.1 = true;
                }
            }
            self.projekt.lage_setzen(z.id, l);
            self.braucht_bilder = true;
            if ui.e.losgelassen || !ui.e.links_unten {
                self.projekt.merken_ohne_wirkung_verwerfen();
                self.vorschau_zug = None;
            }
        }
        // --- Zeichnen (mit der Lage nach diesem Ziehschritt)
        let ebenen = self.ueber_ebenen(g, f);
        g.clip(f);
        for (spur, c, r) in &ebenen {
            g.ebene_zeichnen(spur + 1, *r, c.lage.deckkraft);
        }
        self.texte_zeichnen(ui, f, &texte);
        let einrasten = (einrasten.0 || text_rasten.0, einrasten.1 || text_rasten.1);
        if einrasten.0 {
            g.linie((f.x + f.w / 2.0, f.y), (f.x + f.w / 2.0, f.unten()), ui::AKZENT.alpha(0.8), 1.0);
        }
        if einrasten.1 {
            g.linie((f.x, f.y + f.h / 2.0), (f.rechts(), f.y + f.h / 2.0), ui::AKZENT.alpha(0.8), 1.0);
        }
        g.clip_ende();
        self.texte_rahmen(ui, &texte);
        if let Some((_, _, r)) = ebenen.iter().find(|e| Some(e.1.id) == self.zl.auswahl) {
            g.rund_rahmen(*r, 0.0, ui::AKZENT, 1.5);
            for (x, y) in ecken(*r) {
                let k = R::neu(x - 5.0, y - 5.0, 10.0, 10.0);
                g.flaeche(k, ui::AKZENT);
                g.rund_rahmen(k, 0.0, Farbe::hex(0x000000), 1.0);
            }
        } else if let Some((_, _, r)) = ebenen.iter().rev().find(|e| ui.ueber(e.2) && self.vorschau_zug.is_none()) {
            g.rund_rahmen(*r, 0.0, ui::TEXT.alpha(0.5), 1.0);
        }
    }

    /// Regler (Scrubben) und Knoepfe unter der Vorschau
    fn steuerleiste(&mut self, ui: &Ui, r: R, fps: f64, standbild: bool) {
        let g = ui.g;
        let (regler_zeile, rest) = r.oben_ab(26.0);
        let knoepfe = rest.innen_xy(12.0, 6.0);
        let trimmt = self.trim.is_some();

        // --- Regler
        let bahn = regler_zeile.innen_xy(14.0, 0.0);
        let (dauer, mut pos) = self.player.as_ref().map_or((0.0, 0.0), |p| (p.dauer(), p.position()));
        let aktiv = self.player.is_some() && dauer > 0.05 && !standbild && !trimmt;
        if aktiv {
            let x_zu_zeit = |x: f32| ((x - bahn.x) / bahn.w.max(1.0)).clamp(0.0, 1.0) as f64 * dauer;
            if ui.gedrueckt_in(bahn) {
                let p = self.player.as_mut().unwrap();
                self.scrub = Some(Scrub { war_laufend: p.laeuft(), ziel: -1.0, bewegt: Instant::now(), genau: false });
                p.pause();
            }
            if let (Some(s), Some(p)) = (self.scrub.as_mut(), self.player.as_mut()) {
                let t = x_zu_zeit(ui.e.maus.0);
                if ui.e.losgelassen || !ui.e.links_unten {
                    p.suchen(t, true);
                    if s.war_laufend {
                        p.abspielen();
                    }
                    self.scrub = None;
                } else {
                    if t != s.ziel {
                        // Beim Ziehen: schnell das Schluesselbild davor …
                        s.ziel = t;
                        s.bewegt = Instant::now();
                        s.genau = false;
                        p.scrubben(t);
                    } else if !s.genau && s.bewegt.elapsed().as_millis() >= 150 {
                        // … steht die Maus kurz, dann bildgenau
                        s.genau = true;
                        p.suchen(t, true);
                    }
                    pos = t;
                    self.braucht_bilder = true;
                }
                if matches!(self.belegung, Some(Belegung::Timeline(_))) {
                    self.kopf = pos;
                }
            }
        }
        let anteil = if dauer > 0.0 { (pos / dauer).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let mitte_y = bahn.y + bahn.h / 2.0;
        let ueber = aktiv && ui.ueber(bahn);
        let dicke = if ueber || self.scrub.is_some() { 5.0 } else { 3.0 };
        g.rund(R::neu(bahn.x, mitte_y - dicke / 2.0, bahn.w, dicke), dicke / 2.0, ui::RAND);
        if aktiv {
            let x = bahn.x + bahn.w * anteil;
            g.rund(R::neu(bahn.x, mitte_y - dicke / 2.0, x - bahn.x, dicke), dicke / 2.0, ui::AKZENT);
            g.rund(R::neu(x - 6.0, mitte_y - 6.0, 12.0, 12.0), 6.0, if ueber || self.scrub.is_some() { ui::TEXT } else { ui::AKZENT });
        }

        // --- Knoepfe: Bild zurueck, Abspielen/Pause, Bild vor
        let laeuft = self.player.as_ref().is_some_and(|p| p.laeuft());
        let bw = 36.0;
        let mitte_x = knoepfe.x + knoepfe.w / 2.0;
        let k_zurueck = R::neu(mitte_x - bw * 1.5 - 6.0, knoepfe.y, bw, knoepfe.h);
        let k_spiel = R::neu(mitte_x - bw / 2.0, knoepfe.y, bw, knoepfe.h);
        let k_vor = R::neu(mitte_x + bw / 2.0 + 6.0, knoepfe.y, bw, knoepfe.h);
        if ui.knopf(k_zurueck, Some(sym::BILD_ZURUECK), "", KnopfArt::Flach, aktiv) {
            if let Some(p) = &mut self.player {
                p.schritt_zurueck();
            }
        }
        if ui.knopf(k_spiel, Some(if laeuft { sym::PAUSE } else { sym::ABSPIELEN }), "", KnopfArt::Normal, aktiv) {
            if let Some(p) = &mut self.player {
                p.umschalten();
            }
        }
        if ui.knopf(k_vor, Some(sym::BILD_VOR), "", KnopfArt::Flach, aktiv) {
            if let Some(p) = &mut self.player {
                p.schritt_vor();
            }
        }

        // Zeit links, Statistik-Schalter rechts
        let zeit = format!("{} / {}", timecode(pos, fps), timecode(dauer, fps));
        g.text(&zeit, R::neu(knoepfe.x + 2.0, knoepfe.y, (k_zurueck.x - knoepfe.x - 8.0).max(0.0), knoepfe.h), Stil::mono(12.5), ui::LEISE);
        let k_info = R::neu(knoepfe.rechts() - bw, knoepfe.y, bw, knoepfe.h);
        let info_art = if self.statistik { KnopfArt::Normal } else { KnopfArt::Flach };
        if ui.knopf(k_info, Some(sym::INFO), "", info_art, self.player.is_some()) {
            self.statistik = !self.statistik;
        }
        let tasten = "Leertaste · ← → Bild · S Teilen · Entf · Strg+Z";
        g.text(tasten, R::neu(k_vor.rechts() + 12.0, knoepfe.y, (k_info.x - k_vor.rechts() - 20.0).max(0.0), knoepfe.h), Stil::ui(11.0).rechts(), ui::LEISE.alpha(0.6));
    }

    fn eigenschaften(&mut self, ui: &Ui, r: R) {
        let g = ui.g;
        g.flaeche(r, ui::PANEL);
        let (kopf, inhalt) = r.oben_ab(34.0);
        ui.panel_kopf(kopf, "Eigenschaften", "");
        let inhalt = inhalt.innen_xy(14.0, 6.0);
        if let Some(id) = self.zl.ue_auswahl.filter(|_| self.modus == Modus::Timeline) {
            self.uebergang_regler(ui, inhalt, id);
            return;
        }
        if let Some(id) = self.zl.auswahl.filter(|&id| self.modus == Modus::Timeline && self.projekt.text_clip(id).is_some()) {
            self.text_regler(ui, inhalt, id);
            return;
        }
        // Timeline: ausgewaehlter Clip (Video- oder Ton-Clip); sonst die Quelle
        let clip: Option<GewaehlterClip> = if self.modus == Modus::Timeline {
            self.zl.auswahl.and_then(|id| {
                if let Some(i) = self.projekt.index(id) {
                    let c = self.projekt.clips[i];
                    Some(GewaehlterClip { id, medien_id: c.medien_id, start: self.projekt.start(i), ein: c.ein, aus: c.aus, ton: c.ton, bild: c.bild, tempo: c.tempo, tonspur: false, ueber: false, lage: Lage::default() })
                } else {
                    let (c, bild) = self.projekt.frei_clip(id)?;
                    Some(GewaehlterClip { id, medien_id: c.medien_id, start: c.start, ein: c.ein, aus: c.aus, ton: c.ton, bild: c.bild, tempo: c.tempo, tonspur: !bild, ueber: bild, lage: c.lage })
                }
            })
        } else {
            None
        };
        let m = match clip {
            Some(c) => self.medium(c.medien_id).cloned(),
            None if self.modus == Modus::Quelle => self.gewaehlt().cloned(),
            None => None,
        };
        let Some(m) = m else {
            g.text("Nichts ausgewählt", inhalt.oben_ab(30.0).0, Stil::ui(13.0), ui::LEISE);
            return;
        };
        let mut y = inhalt.y;
        let abschnitt = |titel: &str, y: &mut f32| {
            *y += 10.0;
            g.text(&titel.to_uppercase(), R::neu(inhalt.x, *y, inhalt.w, 18.0), Stil::ui(11.0), ui::LEISE);
            *y += 22.0;
        };
        let zeile = |k: &str, v: &str, farbe: Farbe, y: &mut f32| {
            let (kr, vr) = R::neu(inhalt.x, *y, inhalt.w, 18.0).links_ab(92.0);
            g.text(k, kr, Stil::ui(12.0), ui::LEISE);
            let (_, h) = g.mass(v, Stil::ui(12.0).umbrechen(), vr.w);
            let h = h.max(18.0);
            g.text(v, R::neu(vr.x, vr.y + 1.0, vr.w, h), Stil::ui(12.0).umbrechen(), farbe);
            *y += h + 4.0;
        };

        if let Some(c) = clip {
            // Reiter: Bild (Video/Foto auf der Hauptspur), Ton, Info
            let mut reiter = Vec::new();
            if c.ueber {
                reiter.push((Reiter::Lage, "Lage"));
            }
            if !c.tonspur && m.art != Art::Audio {
                reiter.push((Reiter::Bild, "Bild"));
            }
            if m.audio.is_some() && m.art != Art::Bild {
                reiter.push((Reiter::Ton, "Ton"));
            }
            if m.art != Art::Bild {
                reiter.push((Reiter::Tempo, "Tempo"));
            }
            reiter.push((Reiter::Info, "Info"));
            let aktiv = if reiter.iter().any(|r| r.0 == self.reiter) { self.reiter } else { reiter[0].0 };
            let bw = inhalt.w / reiter.len() as f32;
            for (j, (art, name)) in reiter.iter().enumerate() {
                let kr = R::neu(inhalt.x + j as f32 * bw, y, bw - 4.0, 28.0);
                let an = *art == aktiv;
                g.rund(kr, 6.0, if an { ui::PANEL_2 } else if ui.ueber(kr) { ui::PANEL_2.alpha(0.5) } else { ui::PANEL.alpha(0.0) });
                if an {
                    g.rund(R::neu(kr.x + 10.0, kr.unten() - 2.0, kr.w - 20.0, 2.0), 1.0, ui::AKZENT);
                }
                g.text(name, kr, Stil::ui(12.5).mitte(), if an { ui::TEXT } else { ui::LEISE });
                if ui.klick(kr) {
                    self.reiter = *art;
                }
            }
            y += 32.0;
            let rest = R::neu(inhalt.x, y, inhalt.w, inhalt.unten() - y);
            match aktiv {
                Reiter::Bild => {
                    self.bild_regler(ui, rest, c);
                    return;
                }
                Reiter::Ton => {
                    self.ton_regler(ui, rest, c, &m);
                    return;
                }
                Reiter::Tempo => {
                    self.tempo_regler(ui, rest, c);
                    return;
                }
                Reiter::Lage => {
                    self.lage_regler(ui, rest, c);
                    return;
                }
                Reiter::Info | Reiter::Text => {
                    let fps = self.projekt.fps(&self.bib.medien);
                    abschnitt(if c.tonspur { "Clip auf der Tonspur" } else if c.ueber { "Bild-in-Bild-Clip" } else { "Clip auf der Timeline" }, &mut y);
                    zeile("Start", &timecode(c.start, fps), ui::TEXT, &mut y);
                    zeile("Länge", &timecode((c.aus - c.ein) / c.tempo, fps), ui::TEXT, &mut y);
                    if (c.tempo - 1.0).abs() > 1e-6 {
                        zeile("Tempo", &crate::zeitleiste::tempo_text(c.tempo), ui::TEXT, &mut y);
                    }
                    if m.art != Art::Bild {
                        zeile("Aus Quelle", &format!("{} – {}", timecode(c.ein, fps), timecode(c.aus, fps)), ui::TEXT, &mut y);
                    }
                }
            }
        }

        abschnitt("Datei", &mut y);
        zeile("Name", &m.name, ui::TEXT, &mut y);
        zeile("Ordner", &m.pfad.parent().map(|p| p.display().to_string()).unwrap_or_default(), ui::TEXT, &mut y);
        zeile("Größe", &medien::groesse_text(m.groesse), ui::TEXT, &mut y);
        zeile("Dauer", &timecode(m.dauer, m.video.as_ref().map_or(30.0, |v| v.fps_nominal)), ui::TEXT, &mut y);
        zeile("Art", m.art.name(), ui::TEXT, &mut y);
        if clip.is_none() {
            zeile("Container", &m.container, ui::TEXT, &mut y);
        }

        if let Some(v) = &m.video {
            abschnitt("Video", &mut y);
            let codec = if v.profil.is_empty() { v.codec.clone() } else { format!("{} ({})", v.codec, v.profil) };
            zeile("Codec", &codec, ui::TEXT, &mut y);
            zeile("Auflösung", &format!("{} × {}", v.breite, v.hoehe), ui::TEXT, &mut y);
            if v.drehung != 0 {
                zeile("Drehung", &format!("{}° → {} × {}", v.drehung, v.anzeige_breite, v.anzeige_hoehe), ui::WARN, &mut y);
            }
            if m.art == Art::Video {
                if v.vfr {
                    zeile(
                        "Bildrate",
                        &format!("{} fps variabel (Nenn {})", medien::fps_text(v.fps), medien::fps_text(v.fps_nominal)),
                        ui::WARN,
                        &mut y,
                    );
                } else {
                    zeile("Bildrate", &format!("{} fps", medien::fps_text(v.fps_nominal)), ui::TEXT, &mut y);
                }
            }
            zeile("Pixel", &format!("{} · {} Bit", v.pix_fmt, v.bit_tiefe), ui::TEXT, &mut y);
            match v.hdr {
                Some(h) => zeile("HDR", h, ui::WARN, &mut y),
                None => zeile("HDR", if v.bt2020 { "nein (BT.2020)" } else { "nein" }, ui::TEXT, &mut y),
            }
            if let Some(b) = v.bitrate {
                zeile("Bitrate", &format!("{:.1} Mbit/s", b as f64 / 1e6).replace('.', ","), ui::TEXT, &mut y);
            }
        }
        if let Some(a) = &m.audio {
            abschnitt("Ton", &mut y);
            zeile("Codec", &a.codec, ui::TEXT, &mut y);
            let kan = match a.kanaele {
                1 => "Mono".to_string(),
                2 => "Stereo".to_string(),
                k => format!("{k} Kanäle"),
            };
            zeile("Kanäle", &kan, ui::TEXT, &mut y);
            zeile("Abtastrate", &format!("{} Hz", a.abtastrate), ui::TEXT, &mut y);
        }
    }

    fn zeitleiste(&mut self, ui: &Ui, r: R) {
        let medien = std::mem::take(&mut self.bib.medien);
        let fps = self.projekt.fps(&medien);
        let laeuft = matches!(self.belegung, Some(Belegung::Timeline(_))) && self.player.as_ref().is_some_and(|p| p.laeuft());
        let von_aussen = self.medien_ziehen.as_ref().filter(|z| z.aktiv && self.zl.ueber(ui.e.maus)).map(|_| ui.e.maus.0);
        let aktionen = self.zl.zeichnen(
            ui,
            r,
            Kontext { projekt: &mut self.projekt, medien: &medien, film: &self.film, wellen: &self.wellen, kopf: self.kopf, fps, laeuft, von_aussen },
        );
        if let Some(id) = self.zl.text_angelegt.take() {
            self.text_bearbeiten(Some(id));
            self.text_platzhalter = true;
        }
        if std::mem::take(&mut self.zl.text_voll) {
            self.pv.melden("Kein Platz für einen neuen Text: alle Textspuren sind am Abspielkopf belegt.".into(), true);
        }
        self.bib.medien = medien;
        for a in aktionen {
            match a {
                Aktion::Fokus => {
                    self.fokus = Bereich::Timeline;
                    self.modus = Modus::Timeline;
                }
                Aktion::Kopf { t, schnell } => {
                    self.kopf = t;
                    let Some(p) = self.player.as_mut().filter(|_| matches!(self.belegung, Some(Belegung::Timeline(_)))) else {
                        self.kopf_scrub = None;
                        continue;
                    };
                    // Wie der Regler unter der Vorschau: nur bei Bewegung suchen (Schluesselbild),
                    // steht die Maus kurz, einmal bildgenau; beim Loslassen bildgenau.
                    if schnell {
                        let s = self.kopf_scrub.get_or_insert_with(|| {
                            let war_laufend = p.laeuft();
                            p.pause();
                            Scrub { war_laufend, ziel: -1.0, bewegt: Instant::now(), genau: false }
                        });
                        if t != s.ziel {
                            s.ziel = t;
                            s.bewegt = Instant::now();
                            s.genau = false;
                            p.scrubben(t);
                        } else if !s.genau && s.bewegt.elapsed().as_millis() >= 150 {
                            s.genau = true;
                            p.suchen(t, true);
                        }
                    } else {
                        let war_laufend = self.kopf_scrub.take().is_some_and(|s| s.war_laufend);
                        p.pause();
                        p.suchen(t, true);
                        if war_laufend {
                            p.abspielen();
                        }
                    }
                }
                Aktion::TrimVorschau { medien_id, quellzeit } => self.trim = Some((medien_id, quellzeit)),
                Aktion::TrimEnde => self.trim = None,
            }
        }
        let fuss = R::neu(r.x + 12.0, r.unten() - 18.0, r.w - 24.0, 16.0);
        ui.g.text(&format!("FFmpeg: {}", self.ffmpeg_version), fuss, Stil::ui(10.0).rechts(), ui::LEISE.alpha(0.5));
    }

    fn gewaehlt(&self) -> Option<&MedienInfo> {
        self.auswahl.and_then(|id| self.bib.medien.iter().find(|m| m.id == id))
    }
}

fn kachel_rect(inhalt: R, i: usize, spalten: usize, kw: f32, kh: f32, scroll: f32) -> R {
    let (zeile, spalte) = (i / spalten, i % spalten);
    R::neu(inhalt.x + spalte as f32 * (kw + 10.0), inhalt.y + zeile as f32 * (kh + 10.0) - scroll, kw, kh)
}

fn kachel(ui: &Ui, k: R, m: &MedienInfo, gewaehlt: bool, film: &Filmstreifen) {
    let g = ui.g;
    let (bild, name) = k.oben_ab(k.h - 26.0);
    g.rund(bild, 6.0, Farbe::hex(0x0b0c0e));
    // Vorschaubild aus dem Filmstreifen (Mitte des Clips), sonst Symbol
    let vorschau = film.bild(m.id, m.dauer / 2.0);
    match (vorschau, film.verhaeltnis(m.id)) {
        (Some((bw, bh, j, daten)), Some(v)) => {
            let r = bild.innen(2.0).einpassen(v);
            g.bgra_zeichnen((m.id, j), bw, bh, &daten, r);
        }
        _ => {
            let sy = match m.art {
                Art::Video => sym::VIDEO,
                Art::Audio => sym::TON,
                Art::Bild => sym::BILD,
            };
            g.text(sy, bild, Stil::symbol(20.0), ui::LEISE.alpha(0.7));
        }
    }
    if m.art != Art::Bild {
        let t = medien::zeit_text(m.dauer);
        let (tw, _) = g.mass(&t, Stil::ui(10.0), 200.0);
        let schild = R::neu(bild.rechts() - tw - 14.0, bild.unten() - 22.0, tw + 10.0, 16.0);
        g.rund(schild, 4.0, Farbe::hex(0x000000).alpha(0.65));
        g.text(&t, schild, Stil::ui(10.0).mitte(), ui::TEXT);
    }
    if let Some(v) = &m.video {
        let mut merk = Vec::new();
        if v.hdr.is_some() {
            merk.push("HDR");
        }
        if v.drehung.abs() == 90 {
            merk.push("HOCH");
        }
        if v.vfr {
            merk.push("VFR");
        }
        let mut x = bild.x + 4.0;
        for t in merk {
            let (tw, _) = g.mass(t, Stil::ui(9.5).fett(), 100.0);
            let s = R::neu(x, bild.y + 4.0, tw + 8.0, 15.0);
            g.rund(s, 3.0, ui::WARN.alpha(0.9));
            g.text(t, s, Stil::ui(9.5).fett().mitte(), ui::AUF_AKZENT);
            x += tw + 12.0;
        }
    }
    g.text(&m.name, name.innen_xy(2.0, 0.0), Stil::ui(12.0), ui::TEXT);
    if gewaehlt {
        g.rund_rahmen(bild, 6.0, ui::AKZENT, 2.0);
    } else if ui.ueber(k) {
        g.rund_rahmen(bild, 6.0, ui::RAND, 1.0);
    }
}

/// hh:mm:ss:ff
pub fn timecode(s: f64, fps: f64) -> String {
    let fps = if fps > 0.0 { fps.round().max(1.0) } else { 30.0 };
    let gesamt = (s.max(0.0) * fps + 1e-6).floor() as u64;
    let f = gesamt % fps as u64;
    let sek = gesamt / fps as u64;
    format!("{:02}:{:02}:{:02}:{:02}", sek / 3600, (sek / 60) % 60, sek % 60, f)
}

/// Zeilen fuer das Statistik-Overlay (Taste I)
fn statistik_text(p: &Player) -> Vec<String> {
    use std::sync::atomic::Ordering::Relaxed;
    let z = &p.s.z;
    let (hw, sw) = (z.hw_bilder.load(Relaxed), z.sw_bilder.load(Relaxed));
    let d = p.aktueller();
    let info = d.as_ref().and_then(|d| d.g.info().map(|i| (i.hw, i.decoder.clone(), i.hat_video, i.hat_audio)));
    let gpu = match info.as_ref().map_or(0, |i| i.0) {
        2 => "GPU (D3D12)",
        1 => "GPU (D3D11)",
        _ => "Software",
    };
    // Software-Bilder neben GPU-Bildern (z. B. ein PNG auf der Timeline) gesondert nennen
    let art = if gpu != "Software" && hw > 0 && sw > 0 { format!("{gpu} + Software") } else { gpu.to_string() };
    let mut zeilen = Vec::new();
    if let Some((_, decoder, hat_video, _)) = &info {
        if *hat_video {
            zeilen.push(format!("Dekoder  {decoder} · {art}"));
        }
    }
    zeilen.push(format!(
        "Bilder   gezeigt {} · verworfen {} · dekodiert {}",
        p.stat.gezeigt,
        p.stat.verworfen,
        z.dekodiert.load(Relaxed)
    ));
    if let Some(d) = &d {
        let (pakete, bytes, bilder, ton) = d.puffer();
        zeilen.push(format!("Puffer   {pakete} Pakete ({:.1} MB) · {bilder} Bilder · Ton {ton:.2} s", bytes as f64 / 1e6));
    }
    if p.s.segmente.len() > 1 {
        zeilen.push(format!("Clips    {} auf der Timeline", p.s.segmente.len()));
    }
    if !p.s.ueber.is_empty() {
        zeilen.push(format!("BiB      {} Clips · verworfen {}", p.s.ueber.len(), p.stat.ueber_verworfen));
    }
    zeilen.push(format!("A/V      {:+.1} ms", p.stat.av_abstand * 1000.0));
    let fehler = z.dekodierfehler.load(Relaxed);
    if fehler > 0 {
        zeilen.push(format!("Fehler   {fehler} beim Dekodieren"));
    }
    if let Some(f) = p.s.ton_fehler.lock().ok().and_then(|f| f.clone()) {
        zeilen.push(f);
    }
    zeilen
}

/// Bild-in-Bild im Vorschaubild ziehen
#[derive(Clone, Copy)]
struct VorschauZug {
    id: u32,
    /// true = an einer Ecke: Groesse aendern, sonst verschieben
    groesse: bool,
    maus0: (f32, f32),
    lage0: Lage,
    /// Mitte des Clips auf dem Bildschirm beim Druecken
    mitte: (f32, f32),
    abstand0: f32,
}

/// Regler wird gezogen
struct Scrub {
    /// Lief die Wiedergabe vorher? (danach weiter)
    war_laufend: bool,
    /// Zeit unter der Maus
    ziel: f64,
    /// Letzte Mausbewegung
    bewegt: Instant,
    /// Bildgenaue Suche fuer `ziel` ist schon unterwegs
    genau: bool,
}

/// Der in der Timeline gewaehlte Clip (Hauptspur oder Tonspur)
#[derive(Clone, Copy)]
struct GewaehlterClip {
    id: u32,
    medien_id: u32,
    start: f64,
    ein: f64,
    aus: f64,
    ton: TonEinst,
    bild: BildEinst,
    tempo: f64,
    tonspur: bool,
    /// Bild-in-Bild-Spur (Stufe 5)
    ueber: bool,
    lage: Lage,
}

/// Reiter im Eigenschaften-Panel (gewaehlter Timeline-Clip)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reiter {
    Lage,
    Text,
    Bild,
    Ton,
    Tempo,
    Info,
}

impl App {
    /// Helligkeit, Kontrast, Saettigung, Drehen, Zuschnitt. Doppelklick auf einen
    /// Regler setzt ihn zurueck.
    fn bild_regler(&mut self, ui: &Ui, r: R, c: GewaehlterClip) {
        let g = ui.g;
        let mut y = r.y + 6.0;
        let b = c.bild;
        let kopf = |titel: &str, y: &mut f32| {
            g.text(titel, R::neu(r.x, *y, r.w, 18.0), Stil::ui(11.0), ui::LEISE);
            *y += 22.0;
        };
        let prozent = |v: f32| format!("{:.0} %", v * 100.0);
        // (Ueberschrift davor, Name, Wert, Min, Max, Grundwert, Anzeige)
        let zeilen: [(Option<&str>, &str, f32, f32, f32, f32, String); 7] = [
            (Some("FARBE"), "Helligkeit", b.helligkeit, -1.0, 1.0, 0.0, format!("{:+.0}", b.helligkeit * 100.0).replace("+0", "0")),
            (None, "Kontrast", b.kontrast, 0.0, 2.0, 1.0, prozent(b.kontrast)),
            (None, "Sättigung", b.saettigung, 0.0, 2.0, 1.0, prozent(b.saettigung)),
            (Some("ZUSCHNITT"), "Links", b.zuschnitt[0], 0.0, ZUSCHNITT_MAX, 0.0, prozent(b.zuschnitt[0])),
            (None, "Oben", b.zuschnitt[1], 0.0, ZUSCHNITT_MAX, 0.0, prozent(b.zuschnitt[1])),
            (None, "Rechts", b.zuschnitt[2], 0.0, ZUSCHNITT_MAX, 0.0, prozent(b.zuschnitt[2])),
            (None, "Unten", b.zuschnitt[3], 0.0, ZUSCHNITT_MAX, 0.0, prozent(b.zuschnitt[3])),
        ];
        for (i, (titel, name, wert, min, max, grund, text)) in zeilen.into_iter().enumerate() {
            if let Some(t) = titel {
                y += 6.0;
                kopf(t, &mut y);
            }
            let zeile = R::neu(r.x, y, r.w, 24.0);
            let (kr, rest) = zeile.links_ab(84.0);
            let (wr, regler) = rest.rechts_ab(46.0);
            g.text(name, kr, Stil::ui(12.0), ui::LEISE);
            g.text(&text, wr, Stil::ui(11.5).rechts(), ui::TEXT);
            let neu = if ui.doppel_in(regler) {
                self.projekt.merken();
                Some((grund, ReglerPhase::Ende))
            } else {
                ui.regler(regler, wert, min, max).map(|(v, phase)| {
                    // auf Prozent runden, am Grundwert einrasten
                    let v = if (v - grund).abs() < 0.04 * (max - min) / 2.0 { grund } else { (v * 100.0).round() / 100.0 };
                    (v, phase)
                })
            };
            if let Some((v, phase)) = neu {
                if phase == ReglerPhase::Start {
                    self.projekt.merken();
                }
                let mut nb = b;
                match i {
                    0 => nb.helligkeit = v,
                    1 => nb.kontrast = v,
                    2 => nb.saettigung = v,
                    k => nb.zuschnitt[k - 3] = v,
                }
                self.projekt.bild_setzen(c.id, nb);
                if phase == ReglerPhase::Ende {
                    self.projekt.merken_ohne_wirkung_verwerfen();
                }
            }
            y += 28.0;
        }
        // Drehen / Zuruecksetzen
        y += 8.0;
        kopf("DREHEN", &mut y);
        let (k1, rest) = R::neu(r.x, y, r.w, 30.0).links_ab((r.w - 8.0) / 2.0);
        let (_, k2) = rest.links_ab(8.0);
        let drehen = |d: u8| BildEinst { drehung: (b.drehung + d) % 4, ..b };
        if ui.knopf(k1, None, "↺ 90° links", KnopfArt::Normal, true) {
            self.projekt.merken();
            self.projekt.bild_setzen(c.id, drehen(3));
        }
        if ui.knopf(k2, None, "↻ 90° rechts", KnopfArt::Normal, true) {
            self.projekt.merken();
            self.projekt.bild_setzen(c.id, drehen(1));
        }
        y += 40.0;
        if ui.knopf(R::neu(r.x, y, r.w, 30.0), None, "Alles zurücksetzen", KnopfArt::Normal, b != BildEinst::default()) {
            self.projekt.merken();
            self.projekt.bild_setzen(c.id, BildEinst::default());
        }
    }

    /// Lage eines Bild-in-Bild-Clips: Groesse, Mitte, Deckkraft. Doppelklick auf einen
    /// Regler setzt ihn zurueck. Ziehen im Vorschaubild geht ebenso.
    fn lage_regler(&mut self, ui: &Ui, r: R, c: GewaehlterClip) {
        let g = ui.g;
        let mut y = r.y + 6.0;
        let l = c.lage;
        let grund = Lage::default();
        let prozent = |v: f32| format!("{:.0} %", v * 100.0);
        // (Ueberschrift davor, Name, Wert, Min, Max, Grundwert, Anzeige)
        let zeilen: [(Option<&str>, &str, f32, f32, f32, f32, String); 4] = [
            (Some("GRÖSSE UND LAGE"), "Größe", l.groesse, GROESSE_MIN, 2.0f32.min(GROESSE_MAX), grund.groesse, prozent(l.groesse)),
            (None, "Mitte links", l.x, -0.5, 1.5, 0.5, prozent(l.x)),
            (None, "Mitte oben", l.y, -0.5, 1.5, 0.5, prozent(l.y)),
            (Some("DECKKRAFT"), "Deckkraft", l.deckkraft, 0.0, 1.0, 1.0, prozent(l.deckkraft)),
        ];
        for (i, (titel, name, wert, min, max, grundwert, text)) in zeilen.into_iter().enumerate() {
            if let Some(t) = titel {
                y += 6.0;
                g.text(t, R::neu(r.x, y, r.w, 18.0), Stil::ui(11.0), ui::LEISE);
                y += 22.0;
            }
            let zeile = R::neu(r.x, y, r.w, 24.0);
            let (kr, rest) = zeile.links_ab(84.0);
            let (wr, regler) = rest.rechts_ab(46.0);
            g.text(name, kr, Stil::ui(12.0), ui::LEISE);
            g.text(&text, wr, Stil::ui(11.5).rechts(), ui::TEXT);
            let neu = if ui.doppel_in(regler) {
                self.projekt.merken();
                Some((grundwert, ReglerPhase::Ende))
            } else {
                ui.regler(regler, wert, min, max).map(|(v, phase)| {
                    // auf Prozent runden, am Grundwert einrasten
                    let v = if (v - grundwert).abs() < 0.02 * (max - min) { grundwert } else { (v * 100.0).round() / 100.0 };
                    (v, phase)
                })
            };
            if let Some((v, phase)) = neu {
                if phase == ReglerPhase::Start {
                    self.projekt.merken();
                }
                let mut nl = l;
                match i {
                    0 => nl.groesse = v,
                    1 => nl.x = v,
                    2 => nl.y = v,
                    _ => nl.deckkraft = v,
                }
                self.projekt.lage_setzen(c.id, nl);
                if phase == ReglerPhase::Ende {
                    self.projekt.merken_ohne_wirkung_verwerfen();
                }
            }
            y += 28.0;
        }
        y += 8.0;
        let (k1, rest) = R::neu(r.x, y, r.w, 30.0).links_ab((r.w - 8.0) / 2.0);
        let (_, k2) = rest.links_ab(8.0);
        if ui.knopf(k1, None, "Mittig", KnopfArt::Normal, l.x != 0.5 || l.y != 0.5) {
            self.projekt.merken();
            self.projekt.lage_setzen(c.id, Lage { x: 0.5, y: 0.5, ..l });
        }
        if ui.knopf(k2, None, "Bildfüllend", KnopfArt::Normal, l.groesse != 1.0 || l.x != 0.5 || l.y != 0.5) {
            self.projekt.merken();
            self.projekt.lage_setzen(c.id, Lage { x: 0.5, y: 0.5, groesse: 1.0, ..l });
        }
        y += 38.0;
        if ui.knopf(R::neu(r.x, y, r.w, 30.0), None, "Lage zurücksetzen", KnopfArt::Normal, l != grund) {
            self.projekt.merken();
            self.projekt.lage_setzen(c.id, grund);
        }
        y += 42.0;
        g.text(
            "Im Vorschaubild: Clip ziehen = verschieben, Ecke ziehen = Größe.",
            R::neu(r.x, y, r.w, 36.0),
            Stil::ui(11.5).umbrechen(),
            ui::LEISE,
        );
    }

    /// Tempo 0,25x .. 4x: Regler (logarithmisch, rastet bei 1x ein), feste Stufen.
    /// Gezogen wird nur angezeigt, gesetzt erst beim Loslassen.
    fn tempo_regler(&mut self, ui: &Ui, r: R, c: GewaehlterClip) {
        use crate::projekt::{TEMPO_MAX, TEMPO_MIN};
        use crate::zeitleiste::tempo_text;
        let g = ui.g;
        let mut y = r.y + 10.0;
        g.text("TEMPO", R::neu(r.x, y, r.w, 18.0), Stil::ui(11.0), ui::LEISE);
        y += 24.0;
        let gezeigt = match self.tempo_zug {
            Some((id, t)) if id == c.id => t,
            _ => c.tempo,
        };
        let zeile = R::neu(r.x, y, r.w, 24.0);
        let (kr, rest) = zeile.links_ab(84.0);
        let (wr, regler) = rest.rechts_ab(46.0);
        g.text("Tempo", kr, Stil::ui(12.0), ui::LEISE);
        g.text(&tempo_text(gezeigt), wr, Stil::ui(11.5).rechts(), ui::TEXT);
        let mut setzen = None;
        if ui.doppel_in(regler) {
            self.tempo_zug = None;
            setzen = Some(1.0);
        } else if let Some((v, phase)) = ui.regler(regler, gezeigt.log2() as f32, TEMPO_MIN.log2() as f32, TEMPO_MAX.log2() as f32) {
            // logarithmisch: Mitte = 1x; rastet bei 1x ein, sonst auf 0,05 gerundet
            let t = 2f64.powf(v as f64);
            let t = if v.abs() < 0.08 { 1.0 } else { ((t * 20.0).round() / 20.0).clamp(TEMPO_MIN, TEMPO_MAX) };
            if phase == ReglerPhase::Ende {
                self.tempo_zug = None;
                setzen = Some(t);
            } else {
                self.tempo_zug = Some((c.id, t));
            }
        }
        y += 34.0;
        // Feste Stufen
        const STUFEN: [f64; 6] = [0.25, 0.5, 1.0, 1.5, 2.0, 4.0];
        let bw = (r.w - 2.0 * 6.0) / 3.0;
        for (j, &s) in STUFEN.iter().enumerate() {
            let kr = R::neu(r.x + (j % 3) as f32 * (bw + 6.0), y + (j / 3) as f32 * 36.0, bw, 30.0);
            let art = if (c.tempo - s).abs() < 1e-6 { KnopfArt::Primaer } else { KnopfArt::Normal };
            if ui.knopf(kr, None, &tempo_text(s), art, true) {
                setzen = Some(s);
            }
        }
        y += 2.0 * 36.0 + 8.0;
        if let Some(t) = setzen {
            // merken() passiert in tempo_setzen (nur bei echter Aenderung)
            let ok = self.projekt.tempo_setzen(c.id, t) || (c.tempo - t).abs() < 1e-6;
            self.tempo_passt_nicht = (!ok).then_some(c.id);
        }
        // Wirkung
        let fps = self.projekt.fps(&self.bib.medien);
        let quelle = c.aus - c.ein;
        let text = format!("Länge {} → {}", timecode(quelle, fps), timecode(quelle / gezeigt, fps));
        g.text(&text, R::neu(r.x, y, r.w, 18.0), Stil::ui(12.0), ui::TEXT);
        y += 22.0;
        g.text("Die Tonhöhe bleibt gleich.", R::neu(r.x, y, r.w, 18.0), Stil::ui(11.5), ui::LEISE);
        y += 22.0;
        if self.tempo_passt_nicht == Some(c.id) {
            g.text(
                "Langsamer geht nicht: der Clip würde den nächsten auf seiner Spur überlappen.",
                R::neu(r.x, y, r.w, 36.0),
                Stil::ui(11.5).umbrechen(),
                ui::WARN,
            );
        }
    }

    /// Lautstaerke, Blenden, Stumm, Ton abtrennen. Liefert das neue y.
    fn ton_regler(&mut self, ui: &Ui, r: R, c: GewaehlterClip, m: &MedienInfo) -> f32 {
        let g = ui.g;
        let mut y = r.y + 10.0;
        g.text("TON IM CLIP", R::neu(r.x, y, r.w, 18.0), Stil::ui(11.0), ui::LEISE);
        y += 24.0;
        let dauer = (c.aus - c.ein) / c.tempo;
        let max_blende = (dauer / 2.0).min(5.0) as f32;
        let zeilen: [(&str, f32, f32, f32, String); 3] = [
            ("Lautstärke", c.ton.lautstaerke, 0.0, 2.0, format!("{:.0} %", c.ton.lautstaerke * 100.0)),
            ("Einblenden", c.ton.einblenden as f32, 0.0, max_blende, format!("{:.1} s", c.ton.einblenden).replace('.', ",")),
            ("Ausblenden", c.ton.ausblenden as f32, 0.0, max_blende, format!("{:.1} s", c.ton.ausblenden).replace('.', ",")),
        ];
        for (i, (name, wert, min, max, text)) in zeilen.into_iter().enumerate() {
            let zeile = R::neu(r.x, y, r.w, 24.0);
            let (kr, rest) = zeile.links_ab(84.0);
            let (wr, regler) = rest.rechts_ab(46.0);
            g.text(name, kr, Stil::ui(12.0), ui::LEISE);
            g.text(&text, wr, Stil::ui(11.5).rechts(), ui::TEXT);
            if c.ton.stumm {
                g.rund(R::neu(regler.x + 6.0, regler.y + 10.0, regler.w - 12.0, 4.0), 2.0, ui::RAND);
            } else if let Some((v, phase)) = ui.regler(regler, wert, min, max) {
                if phase == ReglerPhase::Start {
                    self.projekt.merken();
                }
                let mut t = c.ton;
                match i {
                    // Lautstaerke rastet bei 100 % ein
                    0 => t.lautstaerke = if (v - 1.0).abs() < 0.04 { 1.0 } else { (v * 100.0).round() / 100.0 },
                    1 => t.einblenden = ((v * 10.0).round() / 10.0) as f64,
                    _ => t.ausblenden = ((v * 10.0).round() / 10.0) as f64,
                }
                self.projekt.ton_setzen(c.id, t);
                if phase == ReglerPhase::Ende {
                    self.projekt.merken_ohne_wirkung_verwerfen();
                }
            }
            y += 28.0;
        }
        // Knoepfe: Stumm / Ton abtrennen
        y += 4.0;
        let (k1, rest) = R::neu(r.x, y, r.w, 30.0).links_ab((r.w - 8.0) / 2.0);
        let (_, k2) = rest.links_ab(8.0);
        let (sym_stumm, text_stumm) = if c.ton.stumm { (sym::LAUT, "Ton an") } else { (sym::STUMM, "Stumm") };
        if ui.knopf(k1, Some(sym_stumm), text_stumm, KnopfArt::Normal, true) {
            self.projekt.merken();
            self.projekt.ton_setzen(c.id, TonEinst { stumm: !c.ton.stumm, ..c.ton });
        }
        if !c.tonspur && !c.ueber {
            let kann = !c.ton.stumm && m.art == Art::Video;
            if ui.knopf(k2, Some(sym::TON_ABTRENNEN), "Abtrennen", KnopfArt::Normal, kann) {
                self.zl.ton_abtrennen(&mut self.projekt, &self.bib.medien);
            }
        }
        y + 38.0
    }
}
