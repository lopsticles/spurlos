//! Timeline-Modell: magnetische Hauptspur. Clips liegen lueckenlos hintereinander,
//! die Position ergibt sich aus der Reihenfolge. Jede Aenderung laeuft ueber
//! `merken()`, damit Rueckgaengig/Wiederholen funktioniert (200 Schritte).
//!
//! Gespeichert werden nur Verweise (Medien-ID) und Zeiten – keine Bilder.

use crate::medien::{Art, MedienInfo};

/// Standarddauer eines Standbilds auf der Timeline
pub const BILD_DAUER: f64 = 5.0;
/// Kuerzester Clip
pub const MIN_DAUER: f64 = 0.1;
const BILD_MAX: f64 = 3600.0;
const UNDO_MAX: usize = 200;

fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    pub id: u32,
    pub medien_id: u32,
    /// Bereich in der Quelle (Sekunden)
    pub ein: f64,
    pub aus: f64,
}

impl Clip {
    pub fn dauer(&self) -> f64 {
        self.aus - self.ein
    }
}

pub struct Treffer {
    pub index: usize,
    pub clip: Clip,
    pub start: f64,
}

#[derive(Default)]
pub struct Projekt {
    pub clips: Vec<Clip>,
    undo: Vec<Vec<Clip>>,
    redo: Vec<Vec<Clip>>,
    naechste_id: u32,
    /// Steigt bei jeder Aenderung (Player neu aufbauen, Anzeige auffrischen)
    pub version: u64,
}

impl Projekt {
    // ------------------------------------------------------------ Abfragen

    pub fn dauer(&self) -> f64 {
        self.clips.iter().map(Clip::dauer).sum()
    }

    pub fn start(&self, index: usize) -> f64 {
        self.clips[..index.min(self.clips.len())].iter().map(Clip::dauer).sum()
    }

    pub fn index(&self, id: u32) -> Option<usize> {
        self.clips.iter().position(|c| c.id == id)
    }

    pub fn clip(&self, id: u32) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }

    /// Clip unter der Zeit t (hinter dem Ende: der letzte Clip)
    pub fn clip_bei(&self, t: f64) -> Option<Treffer> {
        let mut s = 0.0;
        for (i, c) in self.clips.iter().enumerate() {
            let d = c.dauer();
            if t < s + d - 1e-6 {
                return Some(Treffer { index: i, clip: *c, start: s });
            }
            s += d;
        }
        self.clips.last().map(|c| Treffer { index: self.clips.len() - 1, clip: *c, start: s - c.dauer() })
    }

    /// Hoechstes `aus` fuer einen Clip (Laenge der Quelle)
    pub fn max_aus(&self, c: &Clip, medien: &[MedienInfo]) -> f64 {
        match medien.iter().find(|m| m.id == c.medien_id) {
            Some(m) if m.art != Art::Bild => m.dauer,
            _ => BILD_MAX,
        }
    }

    /// Projekt-Bildrate: vom ersten Video; Android-VFR auf die naechste uebliche Rate.
    pub fn fps(&self, medien: &[MedienInfo]) -> f64 {
        let naechste = |liste: &[f64], x: f64| {
            liste.iter().copied().fold(liste[0], |a, b| if (b - x).abs() < (a - x).abs() { b } else { a })
        };
        for c in &self.clips {
            let Some(m) = medien.iter().find(|m| m.id == c.medien_id) else { continue };
            let (Some(v), Art::Video) = (&m.video, m.art) else { continue };
            if v.vfr {
                // Handys nehmen mit ganzzahligen Zielraten auf (nie 29,97): Mittel 29,87 -> 30
                return naechste(&[24.0, 25.0, 30.0, 48.0, 50.0, 60.0, 120.0], v.fps);
            }
            let roh = if v.fps_nominal > 0.0 { v.fps_nominal } else { v.fps };
            let n = naechste(&[23.976, 24.0, 25.0, 29.97, 30.0, 48.0, 50.0, 59.94, 60.0, 120.0], roh);
            return if (n - roh).abs() < 0.05 { n } else { r3(roh) };
        }
        30.0
    }

    /// Projekt-Aufloesung: vom ersten Video (angezeigte Groesse, gerade Zahlen)
    pub fn aufloesung(&self, medien: &[MedienInfo]) -> (u32, u32) {
        for c in &self.clips {
            if let Some(v) = medien.iter().find(|m| m.id == c.medien_id).and_then(|m| m.video.as_ref()) {
                return (v.anzeige_breite & !1, v.anzeige_hoehe & !1);
            }
        }
        (1920, 1080)
    }

    // ------------------------------------------------------------ Rueckgaengig

    /// Zustand VOR einer Aenderung sichern
    pub fn merken(&mut self) {
        self.undo.push(self.clips.clone());
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Nach einer Ziehaktion ohne Wirkung: den ueberfluessigen Undo-Schritt entfernen
    pub fn merken_ohne_wirkung_verwerfen(&mut self) {
        if self.undo.last() == Some(&self.clips) {
            self.undo.pop();
        }
    }

    pub fn kann_rueckgaengig(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn kann_wiederholen(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn rueckgaengig(&mut self) {
        if let Some(z) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.clips, z));
            self.geaendert();
        }
    }

    pub fn wiederholen(&mut self) {
        if let Some(z) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.clips, z));
            self.geaendert();
        }
    }

    fn geaendert(&mut self) {
        self.version += 1;
    }

    // ------------------------------------------------------------ Aenderungen

    pub fn einfuegen(&mut self, m: &MedienInfo, index: Option<usize>) -> Option<u32> {
        if m.art == Art::Audio {
            return None; // Tonspuren kommen mit Stufe 3
        }
        self.merken();
        self.naechste_id += 1;
        let c = Clip {
            id: self.naechste_id,
            medien_id: m.id,
            ein: 0.0,
            aus: if m.art == Art::Bild { BILD_DAUER } else { r3(m.dauer) },
        };
        let i = index.unwrap_or(self.clips.len()).min(self.clips.len());
        self.clips.insert(i, c);
        self.geaendert();
        Some(c.id)
    }

    /// Clip an die Einfuegestelle `nach_index` (vor dem Clip mit diesem Index) bringen
    pub fn verschieben(&mut self, id: u32, nach_index: usize) {
        let Some(von) = self.index(id) else { return };
        let ziel = if nach_index > von { nach_index - 1 } else { nach_index }.min(self.clips.len() - 1);
        if ziel == von {
            return;
        }
        self.merken();
        let c = self.clips.remove(von);
        self.clips.insert(ziel, c);
        self.geaendert();
    }

    /// Teilt den Clip unter t. Liefert die ID des rechten Teils.
    pub fn teilen(&mut self, t: f64) -> Option<u32> {
        let Treffer { index, clip, start } = self.clip_bei(t)?;
        let schnitt = r3(clip.ein + (t - start));
        if schnitt - clip.ein < MIN_DAUER || clip.aus - schnitt < MIN_DAUER {
            return None;
        }
        self.merken();
        self.naechste_id += 1;
        let rechts = Clip { id: self.naechste_id, medien_id: clip.medien_id, ein: schnitt, aus: clip.aus };
        self.clips[index].aus = schnitt;
        self.clips.insert(index + 1, rechts);
        self.geaendert();
        Some(rechts.id)
    }

    pub fn loeschen(&mut self, id: u32) {
        let Some(i) = self.index(id) else { return };
        self.merken();
        self.clips.remove(i);
        self.geaendert();
    }

    /// Alle Clips einer Quelle entfernen (Medium aus der Bibliothek geloescht)
    pub fn medium_entfernen(&mut self, medien_id: u32) {
        if self.clips.iter().any(|c| c.medien_id == medien_id) {
            self.merken();
            self.clips.retain(|c| c.medien_id != medien_id);
            self.geaendert();
        }
    }

    /// Trimmen ohne `merken()` – der Aufrufer merkt einmal zu Beginn des Ziehens.
    pub fn trimmen(&mut self, id: u32, ein: f64, aus: f64, medien: &[MedienInfo]) {
        let Some(i) = self.index(id) else { return };
        let max = self.max_aus(&self.clips[i], medien);
        let ein = ein.min(aus - MIN_DAUER).max(0.0);
        let aus = aus.max(ein + MIN_DAUER).min(max);
        let c = &mut self.clips[i];
        let (ein, aus) = (r3(ein), r3(aus));
        if c.ein != ein || c.aus != aus {
            c.ein = ein;
            c.aus = aus;
            self.geaendert();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medien::VideoInfo;
    use std::path::PathBuf;

    fn m(id: u32, art: Art, dauer: f64, vfr: bool) -> MedienInfo {
        MedienInfo {
            id,
            name: format!("m{id}"),
            pfad: PathBuf::from(format!("m{id}")),
            groesse: 0,
            dauer,
            art,
            container: String::new(),
            video: (art != Art::Audio).then(|| VideoInfo {
                codec: String::new(),
                profil: String::new(),
                breite: 1920,
                hoehe: 1080,
                anzeige_breite: 1080,
                anzeige_hoehe: 1920,
                drehung: -90,
                fps: 29.87,
                fps_nominal: 30.0,
                vfr,
                pix_fmt: String::new(),
                bit_tiefe: 8,
                hdr: None,
                bt2020: false,
                bitrate: None,
            }),
            audio: None,
        }
    }

    #[test]
    fn ablaeufe_wie_stufe_2() {
        let medien = vec![m(1, Art::Video, 20.0, true), m(2, Art::Video, 10.0, false), m(3, Art::Bild, 0.04, false), m(4, Art::Audio, 60.0, false)];
        let mut p = Projekt::default();

        // Einfuegen
        p.einfuegen(&medien[0], None);
        p.einfuegen(&medien[1], None);
        p.einfuegen(&medien[2], None);
        assert_eq!(p.einfuegen(&medien[3], None), None, "Ton noch nicht auf der Hauptspur");
        assert_eq!(p.dauer(), 20.0 + 10.0 + BILD_DAUER);
        assert_eq!(p.fps(&medien), 30.0, "Android-VFR 29,87 -> 30");
        assert_eq!(p.aufloesung(&medien), (1080, 1920));

        // clip_bei
        assert_eq!(p.clip_bei(0.0).unwrap().index, 0);
        assert_eq!(p.clip_bei(19.999).unwrap().index, 0);
        assert_eq!(p.clip_bei(20.0).unwrap().index, 1);
        assert_eq!(p.clip_bei(999.0).unwrap().index, 2, "hinter dem Ende = letzter Clip");

        // Teilen
        assert!(p.teilen(5.0).is_some());
        assert_eq!(p.clips.len(), 4);
        assert_eq!([p.clips[0].ein, p.clips[0].aus, p.clips[1].ein, p.clips[1].aus], [0.0, 5.0, 5.0, 20.0]);
        assert_eq!(p.dauer(), 35.0, "Teilen aendert die Gesamtdauer nicht");
        assert_eq!(p.teilen(5.01), None, "zu nah an der Grenze");

        // Undo / Redo
        p.rueckgaengig();
        assert_eq!(p.clips.len(), 3);
        p.wiederholen();
        assert_eq!(p.clips.len(), 4);

        // Trimmen mit Grenzen
        p.merken();
        let id0 = p.clips[0].id;
        p.trimmen(id0, -3.0, 999.0, &medien);
        assert_eq!([p.clips[0].ein, p.clips[0].aus], [0.0, 20.0], "nicht ueber die Quelle hinaus");
        p.trimmen(id0, 2.0, 2.0, &medien);
        assert!(p.clips[0].dauer() >= MIN_DAUER - 1e-9, "Mindestlaenge");
        p.rueckgaengig();
        assert_eq!([p.clips[0].ein, p.clips[0].aus], [0.0, 5.0]);

        // Bild laesst sich ueber 5 s hinaus ziehen
        let bild = p.clips[3].id;
        p.trimmen(bild, 0.0, 12.0, &medien);
        assert_eq!(p.clips[3].aus, 12.0);

        // Verschieben: letzten Clip an den Anfang
        p.verschieben(bild, 0);
        assert_eq!(p.clips[0].id, bild);
        // an die eigene Stelle = keine Aenderung, kein Undo-Schritt
        let vorher = p.clips.clone();
        let v = p.version;
        p.verschieben(p.clips[1].id, 2);
        assert_eq!(p.clips, vorher);
        assert_eq!(p.version, v);

        // Leerer Undo-Schritt wird verworfen
        p.merken();
        p.merken_ohne_wirkung_verwerfen();
        p.rueckgaengig(); // macht das Verschieben rueckgaengig, nicht den leeren Schritt
        assert_eq!(p.clips[3].id, bild);

        // Loeschen + Undo
        let n = p.clips.len();
        p.loeschen(p.clips[1].id);
        assert_eq!(p.clips.len(), n - 1);
        p.rueckgaengig();
        assert_eq!(p.clips.len(), n);

        // IDs bleiben eindeutig nach Undo + neuem Einfuegen
        p.rueckgaengig();
        assert!(p.einfuegen(&medien[1], None).is_some());
        let mut ids: Vec<u32> = p.clips.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), p.clips.len());

        // Medium entfernen nimmt seine Clips mit (rueckgaengig moeglich)
        let n = p.clips.len();
        p.medium_entfernen(2);
        assert!(p.clips.iter().all(|c| c.medien_id != 2));
        p.rueckgaengig();
        assert_eq!(p.clips.len(), n);
    }

    #[test]
    fn bildrate_ohne_vfr() {
        let mut a = m(1, Art::Video, 5.0, false);
        a.video.as_mut().unwrap().fps_nominal = 30000.0 / 1001.0;
        let mut p = Projekt::default();
        p.einfuegen(&a, None);
        assert_eq!(p.fps(&[a]), 29.97);
        assert_eq!(Projekt::default().fps(&[]), 30.0);
    }
}
