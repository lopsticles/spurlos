//! Export-Dialog: Einstellungen waehlen, Ziel im eigenen Ordner-Browser (kein
//! Windows-Speichern-Dialog: der wuerde "Zuletzt verwendet" fuellen), dann
//! rendert ffmpeg direkt in die Zieldatei. Fortschritt und Abbruch hier.

use std::path::PathBuf;

use crate::app::timecode;
use crate::dateiwahl::{Dateiwahl, Ergebnis};
use crate::dekoder::Weck;
use crate::export::{self, Auftrag, Codec, Export, ExportClip, ExportText, ExportTonClip, ExportUeberClip, Phase, Qualitaet};
use crate::grafik::{Farbe, Grafik, Stil, R};
use crate::projekt::TextClip;
use crate::medien::{fps_text, Art};
use crate::ui::{self, sym, KnopfArt, Taste, Ui};

pub enum DialogErgebnis {
    Offen,
    Schliessen,
}

/// Was der Dialog vom Projekt braucht
pub struct ExportKontext<'a> {
    pub clips: Vec<ExportClip>,
    pub ton_clips: Vec<ExportTonClip>,
    pub ueber_clips: Vec<ExportUeberClip>,
    pub text_clips: Vec<TextClip>,
    pub aufloesung: (u32, u32),
    pub fps: f64,
    pub ffmpeg: Option<&'a std::path::Path>,
    pub weck: Weck,
}

pub struct ExportDialog {
    name: String,
    ordner: PathBuf,
    aufloesung: usize,
    bildrate: usize,
    codec: Codec,
    qualitaet: Qualitaet,
    hdr_behalten: bool,
    browser: Option<Dateiwahl>,
    export: Option<Export>,
    /// Nur Test: beim naechsten Zeichnen sofort hierhin exportieren
    sofort: Option<PathBuf>,
    fehler: Option<String>,
}

fn gerade(x: f64) -> u32 {
    ((x.round() as u32) / 2 * 2).max(2)
}

impl ExportDialog {
    pub fn neu(clips: &[ExportClip], ordner: Option<PathBuf>) -> ExportDialog {
        let basis = clips
            .first()
            .map(|c| c.info.name.rsplit_once('.').map_or(c.info.name.as_str(), |(n, _)| n).to_string())
            .unwrap_or_else(|| "Video".into());
        let ordner = ordner
            .filter(|p| p.is_dir())
            .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Videos")).filter(|p| p.is_dir()))
            .unwrap_or_else(|| PathBuf::from("C:\\"));
        ExportDialog {
            name: format!("{basis}_bearbeitet"),
            ordner,
            aufloesung: 0,
            bildrate: 0,
            codec: Codec::H264,
            qualitaet: Qualitaet::Mittel,
            hdr_behalten: false,
            browser: None,
            export: None,
            sofort: None,
            fehler: None,
        }
    }

    /// Nur Test: sofort mit den Voreinstellungen nach `ziel` exportieren
    pub fn sofort_starten(&mut self, ziel: PathBuf) {
        self.sofort = Some(ziel);
    }

    fn sofort_ausfuehren(&mut self, g: &Grafik, k: &ExportKontext, ziel: PathBuf) {
        let (b, h) = k.aufloesung;
        // Test: VIDEOEDITOR_TESTHDR = HEVC mit "HDR behalten" (nur Debug-Build)
        let hdr = cfg!(debug_assertions) && std::env::var_os("VIDEOEDITOR_TESTHDR").is_some();
        if hdr {
            self.codec = Codec::Hevc;
        }
        let a = Auftrag {
            clips: k.clips.clone(),
            ton_clips: k.ton_clips.clone(),
            ueber_clips: k.ueber_clips.clone(),
            texte: texte_rendern(g, &k.text_clips, b & !1, h & !1),
            breite: b & !1,
            hoehe: h & !1,
            fps: k.fps,
            codec: self.codec,
            qualitaet: self.qualitaet,
            hdr_behalten: hdr,
            ziel,
        };
        match (export::pruefen(&a), k.ffmpeg) {
            (Ok(()), Some(f)) => self.export = Some(Export::starten(a, f.to_path_buf(), k.weck.clone())),
            (Err(e), _) => self.fehler = Some(e),
            (_, None) => self.fehler = Some("ffmpeg.exe fehlt".into()),
        }
        if let (true, Some(e)) = (cfg!(debug_assertions), &self.fehler) {
            eprintln!("TEST-EXPORT abgelehnt: {e}");
        }
    }

    /// Ergebnis eines beendeten Exports (None = laeuft noch / nicht gestartet)
    pub fn ergebnis(&self) -> Option<(Phase, bool)> {
        let s = self.export.as_ref()?.stand();
        (!matches!(s.phase, Phase::Vorbereiten | Phase::Laeuft)).then_some((s.phase, s.sicher))
    }

    /// Laeuft gerade ein Export? (Dann darf das Fenster nicht einfach weg.)
    pub fn laeuft(&self) -> bool {
        self.export.as_ref().is_some_and(|e| e.laeuft())
    }

    pub fn ordner(&self) -> &std::path::Path {
        &self.ordner
    }

    /// Wahlmoeglichkeiten Aufloesung: (Text, Breite, Hoehe)
    fn aufloesungen(k: &ExportKontext) -> Vec<(String, u32, u32)> {
        let (b, h) = k.aufloesung;
        let kurz = b.min(h) as f64;
        let mut v = vec![(format!("Wie Projekt ({b} × {h})"), b, h)];
        for z in [2160.0, 1440.0, 1080.0, 720.0] {
            if z < kurz {
                let f = z / kurz;
                let (zb, zh) = (gerade(b as f64 * f), gerade(h as f64 * f));
                v.push((format!("{}p ({zb} × {zh})", z as u32), zb, zh));
            }
        }
        v
    }

    fn bildraten(k: &ExportKontext) -> Vec<f64> {
        let mut v = vec![k.fps];
        for f in [24.0, 25.0, 30.0, 50.0, 60.0] {
            if !v.iter().any(|x: &f64| (x - f).abs() < 0.01) {
                v.push(f);
            }
        }
        v
    }

    fn ziel(&self) -> PathBuf {
        self.ordner.join(export::bereinigter_name(&self.name))
    }

    pub fn zeichnen(&mut self, ui: &Ui, fenster: R, k: &ExportKontext, ist_quelle: impl Fn(&std::path::Path) -> bool) -> DialogErgebnis {
        if let Some(z) = self.sofort.take() {
            self.sofort_ausfuehren(ui.g, k, z);
        }
        // Ordner-Browser obenauf
        if let Some(mut b) = self.browser.take() {
            match b.zeichnen(ui, fenster) {
                Ergebnis::Offen => self.browser = Some(b),
                Ergebnis::Ordner(o) => self.ordner = o,
                _ => {}
            }
            return DialogErgebnis::Offen;
        }
        let g = ui.g;
        g.flaeche(fenster, Farbe::hex(0x000000).alpha(0.55));
        let w = 600.0f32.min(fenster.w - 40.0);
        let h = 520.0f32.min(fenster.h - 40.0);
        let dlg = R::neu(fenster.x + (fenster.w - w) / 2.0, fenster.y + (fenster.h - h) / 2.0, w, h);
        g.rund(dlg, 10.0, ui::PANEL);
        g.rund_rahmen(dlg, 10.0, ui::RAND, 1.0);
        let (kopf, rest) = dlg.oben_ab(50.0);
        g.text("Video exportieren", kopf.innen_xy(18.0, 0.0), Stil::ui(15.0).fett(), ui::TEXT);
        let innen = rest.innen_xy(20.0, 6.0);

        if self.export.is_some() {
            return self.fortschritt(ui, innen);
        }

        let mut ergebnis = DialogErgebnis::Offen;
        let mut y = innen.y;
        let zeile_h = 34.0;
        let beschriftung = |text: &str, y: f32| {
            g.text(text, R::neu(innen.x, y, 110.0, zeile_h), Stil::ui(12.5), ui::LEISE);
        };
        let feld = |y: f32| R::neu(innen.x + 120.0, y + 3.0, innen.w - 120.0, zeile_h - 6.0);

        // Dateiname (Texteingabe)
        beschriftung("Dateiname", y);
        let f = feld(y);
        for c in &ui.e.zeichen {
            if self.name.chars().count() < 120 {
                self.name.push(*c);
            }
        }
        if ui.e.taste == Some(Taste::Zurueck) {
            self.name.pop();
        }
        g.rund(f, 6.0, ui::HINTERGRUND);
        g.rund_rahmen(f, 6.0, ui::AKZENT, 1.0);
        let anzeige = format!("{}▏.mp4", self.name);
        g.text(&anzeige, f.innen_xy(10.0, 0.0), Stil::ui(13.0), ui::TEXT);
        y += zeile_h + 4.0;

        // Ordner
        beschriftung("Ordner", y);
        let f = feld(y);
        let (pfad_r, knopf_r) = f.rechts_ab(96.0);
        g.text(&self.ordner.display().to_string(), R::neu(pfad_r.x, pfad_r.y, pfad_r.w - 8.0, pfad_r.h), Stil::ui(12.0), ui::TEXT);
        if ui.knopf(knopf_r, Some(sym::ORDNER), "Ändern", KnopfArt::Normal, true) {
            self.browser = Some(Dateiwahl::zielordner(Some(self.ordner.clone())));
        }
        y += zeile_h + 10.0;

        // Aufloesung
        let aufl = Self::aufloesungen(k);
        self.aufloesung = self.aufloesung.min(aufl.len() - 1);
        beschriftung("Auflösung", y);
        let texte: Vec<String> = aufl.iter().map(|a| a.0.split(' ').next().unwrap_or("").to_string()).collect();
        let texte: Vec<&str> = texte.iter().map(|s| if s == "Wie" { "Wie Projekt" } else { s.as_str() }).collect();
        if let Some(i) = wahl(ui, feld(y), &texte, self.aufloesung, true) {
            self.aufloesung = i;
        }
        y += zeile_h;
        g.text(&aufl[self.aufloesung].0, R::neu(innen.x + 120.0, y - 6.0, innen.w - 120.0, 16.0), Stil::ui(10.5), ui::LEISE);
        y += 14.0;

        // Bildrate
        let raten = Self::bildraten(k);
        self.bildrate = self.bildrate.min(raten.len() - 1);
        beschriftung("Bildrate", y);
        let texte: Vec<String> = raten.iter().enumerate().map(|(i, f)| if i == 0 { format!("{} (Projekt)", fps_text(*f)) } else { fps_text(*f) }).collect();
        let texte: Vec<&str> = texte.iter().map(String::as_str).collect();
        if let Some(i) = wahl(ui, feld(y), &texte, self.bildrate, true) {
            self.bildrate = i;
        }
        y += zeile_h + 6.0;

        // Codec
        beschriftung("Format", y);
        let codecs = [Codec::H264, Codec::Hevc, Codec::Av1];
        let ci = codecs.iter().position(|c| *c == self.codec).unwrap_or(0);
        if let Some(i) = wahl(ui, feld(y), &["H.264 (überall)", "HEVC (kleiner)", "AV1 (am kleinsten)"], ci, true) {
            self.codec = codecs[i];
        }
        y += zeile_h + 6.0;

        // Qualitaet
        beschriftung("Qualität", y);
        let qs = [Qualitaet::Hoch, Qualitaet::Mittel, Qualitaet::Klein];
        let qi = qs.iter().position(|q| *q == self.qualitaet).unwrap_or(1);
        if let Some(i) = wahl(ui, feld(y), &["Hoch", "Mittel", "Klein"], qi, true) {
            self.qualitaet = qs[i];
        }
        y += zeile_h + 6.0;

        // HDR (nur wenn HDR-Clips dabei sind)
        let hdr_clips = k.clips.iter().filter(|c| c.info.video.as_ref().and_then(|v| v.hdr).is_some()).count();
        let ueber_hdr = k.ueber_clips.iter().all(|c| c.info.art == Art::Video && c.info.video.as_ref().and_then(|v| v.hdr).is_some());
        let alle_hdr = hdr_clips == k.clips.len() && k.clips.iter().all(|c| c.info.art == Art::Video) && ueber_hdr;
        let behalten_moeglich = alle_hdr && self.codec != Codec::H264;
        if !behalten_moeglich {
            self.hdr_behalten = false;
        }
        if hdr_clips > 0 {
            beschriftung("HDR", y);
            let zweite = if behalten_moeglich {
                "HDR behalten (10 Bit)"
            } else if self.codec == Codec::H264 {
                "behalten: nur HEVC/AV1"
            } else {
                "behalten: nur wenn alle HDR"
            };
            if let Some(i) = wahl(ui, feld(y), &["In SDR umwandeln", zweite], self.hdr_behalten as usize, true) {
                if i == 0 || behalten_moeglich {
                    self.hdr_behalten = i == 1;
                }
            }
            y += zeile_h + 6.0;
        }

        // Hinweise
        // Laenge: bis zum Ende des spaetesten Clips auf irgendeiner Spur (wie der Export)
        let haupt: f64 = k.clips.iter().map(crate::export::ExportClip::dauer).sum::<f64>() - k.clips.iter().skip(1).filter(|c| c.uebergang.art != crate::projekt::UeArt::Keiner).map(|c| c.uebergang.dauer).sum::<f64>();
        let dauer = k
            .ton_clips
            .iter()
            .map(|c| c.start + (c.aus - c.ein) / c.tempo)
            .chain(k.ueber_clips.iter().map(|c| c.start + (c.aus - c.ein) / c.tempo_wirksam()))
            .chain(k.text_clips.iter().map(TextClip::ende))
            .fold(haupt, f64::max);
        let info = format!(
            "{} Clips · {} · Ton AAC 192 kbit/s · Metadaten (z. B. GPS) werden nicht übernommen",
            k.clips.len() + k.ton_clips.len() + k.ueber_clips.len(),
            timecode(dauer, raten[self.bildrate])
        );
        g.text(&info, R::neu(innen.x, y + 4.0, innen.w, 18.0), Stil::ui(11.5), ui::LEISE);
        y += 24.0;
        let ziel = self.ziel();
        let warnung = if ist_quelle(&ziel) {
            Some(("Das Ziel ist eine Quelldatei – das Original wird nie überschrieben. Bitte anderen Namen wählen.".to_string(), ui::FEHLER))
        } else if ziel.exists() {
            Some((format!("{} gibt es schon und wird ersetzt.", ziel.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()), ui::WARN))
        } else {
            None
        };
        let meldung = warnung.or_else(|| self.fehler.clone().map(|f| (f, ui::FEHLER)));
        if let Some((t, f)) = &meldung {
            g.text(t, R::neu(innen.x, y, innen.w, 32.0), Stil::ui(11.5).umbrechen(), *f);
        }

        // Knoepfe
        let fuss = R::neu(dlg.x + 20.0, dlg.unten() - 56.0, dlg.w - 40.0, 36.0);
        let (start_r, rest) = fuss.rechts_ab(150.0);
        let (abbr_r, _) = rest.rechts_ab(128.0);
        let abbr_r = R::neu(abbr_r.x, abbr_r.y, abbr_r.w - 10.0, abbr_r.h);
        if ui.knopf(abbr_r, None, "Abbrechen", KnopfArt::Normal, true) || ui.e.taste == Some(Taste::Esc) {
            ergebnis = DialogErgebnis::Schliessen;
        }
        let darf = !ist_quelle(&ziel) && k.ffmpeg.is_some() && !self.name.trim().is_empty();
        if ui.knopf(start_r, Some(sym::EXPORT), "Exportieren", KnopfArt::Primaer, darf) || (darf && ui.e.taste == Some(Taste::Enter)) {
            let (_, b, h) = aufl[self.aufloesung];
            let a = Auftrag {
                clips: k.clips.clone(),
                ton_clips: k.ton_clips.clone(),
                ueber_clips: k.ueber_clips.clone(),
                texte: texte_rendern(g, &k.text_clips, b, h),
                breite: b,
                hoehe: h,
                fps: raten[self.bildrate],
                codec: self.codec,
                qualitaet: self.qualitaet,
                hdr_behalten: self.hdr_behalten,
                ziel,
            };
            match export::pruefen(&a) {
                Ok(()) => {
                    self.fehler = None;
                    self.export = Some(Export::starten(a, k.ffmpeg.unwrap().to_path_buf(), k.weck.clone()));
                }
                Err(e) => self.fehler = Some(e),
            }
        }
        if k.ffmpeg.is_none() {
            g.text("ffmpeg.exe fehlt im Programmordner.", R::neu(fuss.x, fuss.y, fuss.w - 300.0, fuss.h), Stil::ui(12.0), ui::FEHLER);
        }
        ergebnis
    }

    fn fortschritt(&mut self, ui: &Ui, innen: R) -> DialogErgebnis {
        let g = ui.g;
        let e = self.export.as_ref().unwrap();
        let s = e.stand();
        let mut y = innen.y + 10.0;
        g.text("Ziel", R::neu(innen.x, y, 80.0, 20.0), Stil::ui(12.0), ui::LEISE);
        g.text(&e.ziel.display().to_string(), R::neu(innen.x + 80.0, y, innen.w - 80.0, 40.0), Stil::ui(12.0).umbrechen(), ui::TEXT);
        y += 48.0;
        // Balken
        let balken = R::neu(innen.x, y, innen.w, 10.0);
        g.rund(balken, 5.0, ui::PANEL_2);
        g.rund(R::neu(balken.x, balken.y, balken.w * s.anteil as f32, balken.h), 5.0, ui::AKZENT);
        y += 22.0;
        let vergangen = s.gestartet.elapsed().as_secs_f64();
        let rest = if s.anteil > 0.02 && s.phase == Phase::Laeuft {
            format!(" · noch etwa {}", minuten((vergangen / s.anteil) * (1.0 - s.anteil)))
        } else {
            String::new()
        };
        let tempo = s.tempo.map(|t| format!(" · {:.1}× Echtzeit", t).replace('.', ",")).unwrap_or_default();
        let text = match &s.phase {
            Phase::Vorbereiten => "Kodierer wird geprüft …".to_string(),
            Phase::Laeuft => format!("{:.1} % · {} von {}{tempo}{rest}", s.anteil * 100.0, minuten(s.sekunden), minuten(e.gesamt)).replace('.', ","),
            Phase::Fertig => "Fertig.".to_string(),
            Phase::Abgebrochen => "Abgebrochen – die unfertige Datei wurde gelöscht.".to_string(),
            Phase::Fehler(_) => "Fehlgeschlagen – die unfertige Datei wurde gelöscht.".to_string(),
        };
        let farbe = match s.phase {
            Phase::Fertig => ui::AKZENT,
            Phase::Fehler(_) => ui::FEHLER,
            _ => ui::TEXT,
        };
        g.text(&text, R::neu(innen.x, y, innen.w, 20.0), Stil::ui(13.0), farbe);
        y += 28.0;
        if let Some(k) = s.kodierer {
            g.text(&format!("Kodierer: {}", k.name()), R::neu(innen.x, y, innen.w, 18.0), Stil::ui(11.5), ui::LEISE);
            y += 20.0;
        }
        if s.sicher {
            g.text(
                "Sicherer Modus: Die Grafikkarte konnte einige sehr große Bilder nicht schnell dekodieren – der Export läuft neu mit langsamerer, fehlerfreier Dekodierung.",
                R::neu(innen.x, y, innen.w, 40.0),
                Stil::ui(11.5).umbrechen(),
                ui::WARN,
            );
            y += 44.0;
        }
        if let Phase::Fehler(m) = &s.phase {
            g.text(m, R::neu(innen.x, y, innen.w, 140.0), Stil::mono(10.5).umbrechen(), ui::FEHLER);
        }
        let knopf = R::neu(innen.rechts() - 140.0, innen.unten() - 44.0, 140.0, 36.0);
        let laeuft = e.laeuft();
        if laeuft {
            if ui.knopf(knopf, None, "Abbrechen", KnopfArt::Normal, true) || ui.e.taste == Some(Taste::Esc) {
                e.abbrechen();
            }
            DialogErgebnis::Offen
        } else if ui.knopf(knopf, None, "Schließen", KnopfArt::Primaer, true)
            || matches!(ui.e.taste, Some(Taste::Esc) | Some(Taste::Enter))
        {
            DialogErgebnis::Schliessen
        } else {
            DialogErgebnis::Offen
        }
    }
}

/// Auswahl aus mehreren Knoepfen nebeneinander. Liefert den angeklickten Index.
fn wahl(ui: &Ui, r: R, texte: &[&str], aktiv: usize, frei: bool) -> Option<usize> {
    let n = texte.len().max(1) as f32;
    let bw = (r.w - (n - 1.0) * 6.0) / n;
    let mut neu = None;
    for (i, t) in texte.iter().enumerate() {
        let k = R::neu(r.x + i as f32 * (bw + 6.0), r.y, bw, r.h);
        let art = if i == aktiv { KnopfArt::Primaer } else { KnopfArt::Normal };
        if ui.knopf(k, None, t, art, frei) {
            neu = Some(i);
        }
    }
    neu
}

fn minuten(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Texte fuer den Export rendern (gleicher Renderer wie die Vorschau, nur RAM)
fn texte_rendern(g: &Grafik, texte: &[TextClip], b: u32, h: u32) -> Vec<ExportText> {
    texte
        .iter()
        .filter_map(|c| {
            let (pixel, x, y, w, hh) = g.text_pixel(&c.text, &c.stil, b, h)?;
            Some(ExportText {
                pixel: std::sync::Arc::new(pixel),
                x,
                y,
                w,
                h: hh,
                start: c.start,
                dauer: c.dauer,
                deckkraft: c.stil.deckkraft,
                einblenden: c.stil.einblenden,
                ausblenden: c.stil.ausblenden,
            })
        })
        .collect()
}
