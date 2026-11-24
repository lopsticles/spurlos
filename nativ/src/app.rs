//! Zustand und Aufbau des Hauptfensters: Kopf, Medien, Vorschau mit Player (N2),
//! Eigenschaften, Timeline-Platzhalter, plus Import im Hintergrund.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use crate::dateiwahl::{Dateiwahl, Ergebnis};
use crate::grafik::{Farbe, Stil, R};
use crate::medien::{self, Art, Bibliothek, MedienInfo};
use crate::player::Player;
use crate::ui::{self, sym, KnopfArt, Taste, Ui};

pub enum Nachricht {
    Fertig(PathBuf, Result<MedienInfo, String>),
}

pub struct App {
    pub bib: Bibliothek,
    auswahl: Option<u32>,
    dateiwahl: Option<Dateiwahl>,
    letzter_ordner: Option<PathBuf>,
    /// Import: wartende und laufende Dateien
    offen: Vec<PathBuf>,
    sender: Sender<Nachricht>,
    empfaenger: Receiver<Nachricht>,
    fehler: Vec<String>,
    medien_scroll: f32,
    weck: Arc<dyn Fn() + Send + Sync>,
    pub ffmpeg_version: String,
    ffmpeg_exe: bool,
    // Wiedergabe (N2)
    player: Option<Player>,
    player_id: Option<u32>,
    player_fehler: Option<String>,
    /// Statistik-Overlay (Taste I)
    statistik: bool,
    /// Regler wird gerade gezogen
    scrub: Option<Scrub>,
    braucht_bilder: bool,
    /// Nur Test: nach dem Oeffnen sofort abspielen, am Ende Statistik ausgeben
    pub test_abspielen: bool,
    test_gemeldet: bool,
}

impl App {
    pub fn neu(weck: Arc<dyn Fn() + Send + Sync>, ffmpeg_version: String, ffmpeg_exe: bool) -> App {
        let (sender, empfaenger) = channel();
        App {
            bib: Bibliothek::default(),
            auswahl: None,
            dateiwahl: None,
            letzter_ordner: None,
            offen: Vec::new(),
            sender,
            empfaenger,
            fehler: Vec::new(),
            medien_scroll: 0.0,
            weck,
            ffmpeg_version,
            ffmpeg_exe,
            player: None,
            player_id: None,
            player_fehler: None,
            statistik: false,
            scrub: None,
            braucht_bilder: false,
            test_abspielen: false,
            test_gemeldet: false,
        }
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
            if self.bib.enthaelt(&p) || self.offen.contains(&p) {
                continue;
            }
            self.offen.push(p.clone());
            let id = self.bib.neue_id();
            let s = self.sender.clone();
            let weck = self.weck.clone();
            // Analyse liest nur Kopfdaten (kurz) – ein Faden je Datei.
            std::thread::spawn(move || {
                let erg = medien::analysieren(&p, id).map_err(|e| {
                    format!("{}: {e}", p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
                });
                let _ = s.send(Nachricht::Fertig(p, erg));
                weck();
            });
        }
    }

    /// Ergebnisse aus dem Hintergrund uebernehmen. true = etwas hat sich geaendert.
    pub fn abholen(&mut self) -> bool {
        let mut neu = false;
        while let Ok(n) = self.empfaenger.try_recv() {
            match n {
                Nachricht::Fertig(pfad, Ok(m)) => {
                    self.offen.retain(|p| *p != pfad);
                    self.bib.medien.push(m);
                    self.bib.medien.sort_by_key(|m| m.id);
                }
                Nachricht::Fertig(pfad, Err(e)) => {
                    self.offen.retain(|p| *p != pfad);
                    self.fehler.push(e);
                }
            }
            neu = true;
        }
        if self.auswahl.is_none() {
            self.auswahl = self.bib.medien.first().map(|m| m.id);
        }
        neu
    }

    // ------------------------------------------------------------ Zeichnen

    /// Muss weiter gezeichnet werden (Wiedergabe laeuft)?
    pub fn braucht_bilder(&self) -> bool {
        self.braucht_bilder
    }

    /// Player zur Auswahl passend halten und das faellige Bild hochladen.
    /// Laeuft vor `beginnen` (Direct3D-Arbeit ausserhalb des Direct2D-Bildes).
    fn player_pflegen(&mut self, g: &crate::grafik::Grafik) {
        let gewaehlt = self.gewaehlt().map(|m| (m.id, m.pfad.clone()));
        if self.player_id != gewaehlt.as_ref().map(|m| m.0) {
            self.player = None;
            self.scrub = None;
            g.video_leeren();
            self.player_fehler = None;
            self.player_id = gewaehlt.as_ref().map(|m| m.0);
            self.test_gemeldet = false;
            if let Some((_, pfad)) = gewaehlt {
                match Player::oeffnen(&pfad, self.weck.clone(), 2) {
                    Ok(mut p) => {
                        if self.test_abspielen {
                            p.abspielen();
                        }
                        self.player = Some(p);
                    }
                    Err(e) => self.player_fehler = Some(format!("Wiedergabe nicht möglich: {e}")),
                }
            }
        }
        let drehung = self.gewaehlt().and_then(|m| m.video.as_ref()).map_or(0, |v| v.drehung);
        self.braucht_bilder = false;
        if let Some(p) = &mut self.player {
            let toleranz = 0.5 / g.bildrate();
            self.braucht_bilder = p.bild_waehlen(toleranz, |b| {
                g.video_hochladen(b, drehung);
            });
            // Grafikgeraet neu angelegt: angehaltenes Bild neu holen
            if !p.laeuft() && p.g.info.hat_video && p.angezeigt.is_some() && g.video_verfuegbar() && g.video_verhaeltnis().is_none() {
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

    pub fn zeichnen(&mut self, g: &crate::grafik::Grafik, e: &crate::ui::Eingabe, fenster: R) {
        self.player_pflegen(g);
        g.beginnen(ui::HINTERGRUND);
        let ui = Ui { g, e, gesperrt: self.dateiwahl.is_some() };

        let (kopf, rest) = fenster.oben_ab(44.0);
        let (zeitleiste, mitte) = rest.unten_ab(190.0);
        self.kopf(&ui, kopf);
        let (medien, rest) = mitte.links_ab(300.0);
        let (eigen, player) = rest.rechts_ab(280.0);
        self.medien(&ui, medien);
        self.player(&ui, player);
        self.eigenschaften(&ui, eigen);
        self.zeitleiste(&ui, zeitleiste);

        // Trennlinien
        g.linie((medien.rechts() - 0.5, mitte.y), (medien.rechts() - 0.5, mitte.unten()), ui::RAND, 1.0);
        g.linie((eigen.x + 0.5, mitte.y), (eigen.x + 0.5, mitte.unten()), ui::RAND, 1.0);
        g.linie((fenster.x, zeitleiste.y + 0.5), (fenster.rechts(), zeitleiste.y + 0.5), ui::RAND, 1.0);

        // Tasten im Hauptfenster
        if let Some(t) = ui.taste() {
            match t {
                Taste::Buchstabe('I') if e.strg => self.dateiwahl_oeffnen(),
                Taste::Entf => self.auswahl_entfernen(),
                Taste::Hoch | Taste::Runter => self.auswahl_bewegen(if t == Taste::Hoch { -1 } else { 1 }),
                Taste::Buchstabe('I') => self.statistik = !self.statistik,
                _ => {}
            }
            if let Some(p) = &mut self.player {
                match t {
                    Taste::Leer => p.umschalten(),
                    // Umschalt: eine Sekunde, sonst ein Bild
                    Taste::Rechts | Taste::Links if e.umschalt => {
                        let d = if t == Taste::Rechts { 1.0 } else { -1.0 };
                        let ziel = p.position() + d;
                        p.pause();
                        p.suchen(ziel, true);
                    }
                    Taste::Rechts => p.schritt_vor(),
                    Taste::Links => p.schritt_zurueck(),
                    Taste::Pos1 => p.suchen(0.0, true),
                    Taste::Ende => {
                        let d = p.dauer();
                        p.pause();
                        p.suchen(d, true)
                    }
                    _ => {}
                }
            }
        }
        if self.player.as_ref().is_some_and(|p| p.laeuft()) {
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
            }
        }
    }

    fn auswahl_entfernen(&mut self) {
        if let Some(id) = self.auswahl {
            let i = self.bib.medien.iter().position(|m| m.id == id);
            self.bib.medien.retain(|m| m.id != id);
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
        let bw = ui.knopf_breite(true, "Exportieren");
        let (exp, rest) = rest.rechts_ab(bw);
        // Export kommt in N4
        ui.knopf(exp, Some(sym::EXPORT), "Exportieren", KnopfArt::Primaer, false);
        let status = if !self.offen.is_empty() {
            (format!("Analysiere {} Datei(en) …", self.offen.len()), ui::LEISE)
        } else if let Some(f) = self.fehler.last() {
            let mehr = if self.fehler.len() > 1 { format!(" (+{} weitere)", self.fehler.len() - 1) } else { String::new() };
            (format!("Nicht importiert: {f}{mehr}"), ui::FEHLER)
        } else if !self.ffmpeg_exe {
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
        for (i, m) in self.bib.medien.iter().enumerate() {
            let k = kachel_rect(inhalt, i, spalten, kw, kh, self.medien_scroll);
            if k.unten() < inhalt.y || k.y > inhalt.unten() {
                continue;
            }
            let gewaehlt = self.auswahl == Some(m.id);
            kachel(ui, k, m, gewaehlt);
            if ui.gedrueckt_in(k) && inhalt.enthaelt(ui.e.maus) {
                klick = Some(m.id);
            }
        }
        for (j, p) in self.offen.iter().enumerate() {
            let k = kachel_rect(inhalt, n + j, spalten, kw, kh, self.medien_scroll);
            let (bild, name) = k.oben_ab(kh - 26.0);
            g.rund(bild, 6.0, ui::PANEL_2.alpha(0.6));
            g.text("wird analysiert …", bild, Stil::ui(11.0).mitte(), ui::LEISE);
            g.text(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), name.innen_xy(2.0, 0.0), Stil::ui(12.0), ui::LEISE);
        }
        g.clip_ende();
        if let Some(id) = klick {
            self.auswahl = Some(id);
        }
    }

    fn player(&mut self, ui: &Ui, r: R) {
        let g = ui.g;
        let (kopf, rest) = r.oben_ab(34.0);
        g.flaeche(kopf, ui::PANEL);
        g.linie((kopf.x, kopf.unten() - 0.5), (kopf.rechts(), kopf.unten() - 0.5), Farbe::hex(0x1d2026), 1.0);
        let gewaehlt = self.gewaehlt().cloned();
        let schild = R::neu(kopf.x + 12.0, kopf.y + 8.0, 56.0, 18.0);
        g.rund(schild, 4.0, Farbe::hex(0x2f343d));
        g.text(if gewaehlt.is_some() { "QUELLE" } else { "–" }, schild, Stil::ui(10.0).mitte().fett(), Farbe::hex(0xc3c8d1));
        if let Some(m) = &gewaehlt {
            g.text(&m.name, R::neu(schild.rechts() + 10.0, kopf.y, kopf.w - 90.0, kopf.h), Stil::ui(12.0), ui::LEISE);
        }

        let (steuer, buehne) = rest.unten_ab(76.0);
        g.flaeche(buehne, Farbe::hex(0x0b0c0e));
        g.flaeche(steuer, ui::PANEL);
        match &gewaehlt {
            None => g.text("Kein Clip ausgewählt", buehne, Stil::ui(13.0).mitte(), ui::LEISE),
            Some(m) => {
                // Bildflaeche im richtigen Seitenverhaeltnis (nach Drehung)
                let v = g.video_verhaeltnis().unwrap_or_else(|| {
                    m.video.as_ref().map(|v| v.anzeige_breite as f32 / v.anzeige_hoehe.max(1) as f32).unwrap_or(16.0 / 9.0)
                });
                let flaeche = buehne.innen(16.0).einpassen(v);
                g.flaeche(flaeche, Farbe::hex(0x000000));
                let bild_da = m.video.is_some() && g.video_zeichnen(flaeche);
                if !bild_da {
                    g.rund_rahmen(flaeche, 0.0, ui::RAND, 1.0);
                    let sy = match m.art {
                        Art::Video => sym::VIDEO,
                        Art::Audio => sym::TON,
                        Art::Bild => sym::BILD,
                    };
                    let mitte = R::neu(flaeche.x, flaeche.y + flaeche.h / 2.0 - 40.0, flaeche.w, 40.0);
                    g.text(sy, mitte, Stil::symbol(26.0), ui::LEISE.alpha(0.7));
                    let text = if let Some(f) = &self.player_fehler {
                        f.clone()
                    } else if m.video.is_some() {
                        "wird geladen …".to_string()
                    } else {
                        "Nur Ton".to_string()
                    };
                    let farbe = if self.player_fehler.is_some() { ui::FEHLER } else { ui::LEISE };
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
        }
        self.steuerleiste(ui, steuer, gewaehlt.as_ref());
    }

    /// Regler (Scrubben) und Knoepfe unter der Vorschau
    fn steuerleiste(&mut self, ui: &Ui, r: R, m: Option<&MedienInfo>) {
        let g = ui.g;
        let fps = m.and_then(|m| m.video.as_ref()).map_or(30.0, |v| v.fps_nominal);
        let standbild = m.is_some_and(|m| m.art == Art::Bild);
        let (regler_zeile, rest) = r.oben_ab(26.0);
        let knoepfe = rest.innen_xy(12.0, 6.0);

        // --- Regler
        let bahn = regler_zeile.innen_xy(14.0, 0.0);
        let (dauer, mut pos) = self.player.as_ref().map_or((0.0, 0.0), |p| (p.dauer(), p.position()));
        let aktiv = self.player.is_some() && dauer > 0.05 && !standbild;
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
        let bedienbar = aktiv;
        if ui.knopf(k_zurueck, Some(sym::BILD_ZURUECK), "", KnopfArt::Flach, bedienbar) {
            if let Some(p) = &mut self.player {
                p.schritt_zurueck();
            }
        }
        if ui.knopf(k_spiel, Some(if laeuft { sym::PAUSE } else { sym::ABSPIELEN }), "", KnopfArt::Normal, bedienbar) {
            if let Some(p) = &mut self.player {
                p.umschalten();
            }
        }
        if ui.knopf(k_vor, Some(sym::BILD_VOR), "", KnopfArt::Flach, bedienbar) {
            if let Some(p) = &mut self.player {
                p.schritt_vor();
            }
        }

        // Zeit links, Statistik-Schalter rechts
        let zeit = format!("{} / {}", timecode(pos, fps), timecode(if dauer > 0.0 { dauer } else { m.map_or(0.0, |m| m.dauer) }, fps));
        g.text(&zeit, R::neu(knoepfe.x + 2.0, knoepfe.y, (k_zurueck.x - knoepfe.x - 8.0).max(0.0), knoepfe.h), Stil::mono(12.5), ui::LEISE);
        let k_info = R::neu(knoepfe.rechts() - bw, knoepfe.y, bw, knoepfe.h);
        let info_art = if self.statistik { KnopfArt::Normal } else { KnopfArt::Flach };
        if ui.knopf(k_info, Some(sym::INFO), "", info_art, self.player.is_some()) {
            self.statistik = !self.statistik;
        }
        let tasten = "Leertaste · ← → Bild · Umschalt Sekunde · I Statistik";
        g.text(tasten, R::neu(k_vor.rechts() + 12.0, knoepfe.y, (k_info.x - k_vor.rechts() - 20.0).max(0.0), knoepfe.h), Stil::ui(11.0).rechts(), ui::LEISE.alpha(0.6));
    }

    fn eigenschaften(&mut self, ui: &Ui, r: R) {
        let g = ui.g;
        g.flaeche(r, ui::PANEL);
        let (kopf, inhalt) = r.oben_ab(34.0);
        ui.panel_kopf(kopf, "Eigenschaften", "");
        let inhalt = inhalt.innen_xy(14.0, 6.0);
        let Some(m) = self.gewaehlt().cloned() else {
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

        abschnitt("Datei", &mut y);
        zeile("Name", &m.name, ui::TEXT, &mut y);
        zeile("Ordner", &m.pfad.parent().map(|p| p.display().to_string()).unwrap_or_default(), ui::TEXT, &mut y);
        zeile("Größe", &medien::groesse_text(m.groesse), ui::TEXT, &mut y);
        zeile("Dauer", &timecode(m.dauer, m.video.as_ref().map_or(30.0, |v| v.fps_nominal)), ui::TEXT, &mut y);
        zeile("Art", m.art.name(), ui::TEXT, &mut y);
        zeile("Container", &m.container, ui::TEXT, &mut y);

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
        let g = ui.g;
        g.flaeche(r, ui::PANEL);
        let (kopf, inhalt) = r.oben_ab(34.0);
        ui.panel_kopf(kopf, "Timeline", "");
        g.text(
            "Timeline folgt in Stufe N3",
            inhalt,
            Stil::ui(12.0).mitte(),
            ui::LEISE.alpha(0.7),
        );
        let fuss = R::neu(r.x + 12.0, r.unten() - 22.0, r.w - 24.0, 18.0);
        g.text(&format!("FFmpeg: {}", self.ffmpeg_version), fuss, Stil::ui(10.5).rechts(), ui::LEISE.alpha(0.6));
    }

    fn gewaehlt(&self) -> Option<&MedienInfo> {
        self.auswahl.and_then(|id| self.bib.medien.iter().find(|m| m.id == id))
    }
}

fn kachel_rect(inhalt: R, i: usize, spalten: usize, kw: f32, kh: f32, scroll: f32) -> R {
    let (zeile, spalte) = (i / spalten, i % spalten);
    R::neu(inhalt.x + spalte as f32 * (kw + 10.0), inhalt.y + zeile as f32 * (kh + 10.0) - scroll, kw, kh)
}

fn kachel(ui: &Ui, k: R, m: &MedienInfo, gewaehlt: bool) {
    let g = ui.g;
    let (bild, name) = k.oben_ab(k.h - 26.0);
    g.rund(bild, 6.0, Farbe::hex(0x0b0c0e));
    let sy = match m.art {
        Art::Video => sym::VIDEO,
        Art::Audio => sym::TON,
        Art::Bild => sym::BILD,
    };
    g.text(sy, bild, Stil::symbol(20.0), ui::LEISE.alpha(0.7));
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
    let gesamt = (s.max(0.0) * fps).floor() as u64;
    let f = gesamt % fps as u64;
    let sek = gesamt / fps as u64;
    format!("{:02}:{:02}:{:02}:{:02}", sek / 3600, (sek / 60) % 60, sek % 60, f)
}

/// Zeilen fuer das Statistik-Overlay (Taste I)
fn statistik_text(p: &Player) -> Vec<String> {
    use std::sync::atomic::Ordering::Relaxed;
    let g = &p.g;
    let (hw, sw) = (g.hw_bilder.load(Relaxed), g.sw_bilder.load(Relaxed));
    let gpu = match g.info.hw {
        2 => "GPU (D3D12)",
        1 => "GPU (D3D11)",
        _ => "Software",
    };
    let art = if hw > 0 && sw > 0 { format!("{gpu} + Software") } else if sw > 0 { "Software".into() } else { gpu.into() };
    let (pakete, bytes, bilder, ton) = p.puffer();
    let mut z = Vec::new();
    if g.info.hat_video {
        z.push(format!("Dekoder  {} · {}", g.info.decoder, art));
        z.push(format!(
            "Bilder   gezeigt {} · verworfen {} · dekodiert {}",
            p.stat.gezeigt,
            p.stat.verworfen,
            g.dekodiert.load(Relaxed)
        ));
    }
    z.push(format!(
        "Puffer   {} Pakete ({:.1} MB) · {} Bilder · Ton {:.2} s",
        pakete,
        bytes as f64 / 1e6,
        bilder,
        ton
    ));
    if g.info.hat_video && g.info.hat_audio {
        z.push(format!("A/V      {:+.1} ms", p.stat.av_abstand * 1000.0));
    }
    let fehler = g.dekodierfehler.load(Relaxed);
    if fehler > 0 {
        z.push(format!("Fehler   {fehler} beim Dekodieren"));
    }
    if let Some(f) = g.ton_fehler.lock().ok().and_then(|f| f.clone()) {
        z.push(f);
    }
    z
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
