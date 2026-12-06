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

/// Toneinstellungen eines Clips (Video- oder Ton-Clip)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonEinst {
    /// 1.0 = unveraendert, 0 .. 2
    pub lautstaerke: f32,
    /// Einblenden / Ausblenden in Sekunden
    pub einblenden: f64,
    pub ausblenden: f64,
    /// Ton aus (bei Video-Clips: auch nach dem Abtrennen)
    pub stumm: bool,
}

impl Default for TonEinst {
    fn default() -> Self {
        TonEinst { lautstaerke: 1.0, einblenden: 0.0, ausblenden: 0.0, stumm: false }
    }
}

impl TonEinst {
    /// Verstaerkung zur Zeit `t` im Clip (0 .. dauer): Lautstaerke mal Blenden
    pub fn faktor(&self, t: f64, dauer: f64) -> f32 {
        if self.stumm {
            return 0.0;
        }
        let mut f = self.lautstaerke as f64;
        if self.einblenden > 0.0 && t < self.einblenden {
            f *= (t / self.einblenden).clamp(0.0, 1.0);
        }
        if self.ausblenden > 0.0 && t > dauer - self.ausblenden {
            f *= ((dauer - t) / self.ausblenden).clamp(0.0, 1.0);
        }
        f as f32
    }
}

/// Bildeinstellungen eines Video-Clips (Stufe 4). Vorschau (Shader) und Export
/// (lutyuv/transpose/crop) rechnen dieselbe Formel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BildEinst {
    /// -1 .. 1, 0 = unveraendert (Versatz `helligkeit * HELL_MAX` des Codebereichs)
    pub helligkeit: f32,
    /// 0 .. 2, 1 = unveraendert (um die Mitte gespreizt)
    pub kontrast: f32,
    /// 0 .. 2, 1 = unveraendert (0 = Graustufen)
    pub saettigung: f32,
    /// Zusaetzliche Drehung in Vierteln im Uhrzeigersinn (0..3)
    pub drehung: u8,
    /// Zuschnitt als Anteil des (gedrehten) Bildes: links, oben, rechts, unten
    pub zuschnitt: [f32; 4],
}

/// Groesster Helligkeitsversatz (Anteil des Codebereichs) bei Regler 100 %
pub const HELL_MAX: f32 = 0.25;
/// Hoechster Zuschnitt je Seite
pub const ZUSCHNITT_MAX: f32 = 0.45;

impl Default for BildEinst {
    fn default() -> Self {
        BildEinst { helligkeit: 0.0, kontrast: 1.0, saettigung: 1.0, drehung: 0, zuschnitt: [0.0; 4] }
    }
}

impl BildEinst {
    /// Farbe veraendert?
    pub fn farbe_aktiv(&self) -> bool {
        self.helligkeit.abs() > 1e-4 || (self.kontrast - 1.0).abs() > 1e-4 || (self.saettigung - 1.0).abs() > 1e-4
    }
    pub fn zuschnitt_aktiv(&self) -> bool {
        self.zuschnitt.iter().any(|&z| z > 1e-4)
    }
    /// Sichtbarer Bereich (x, y, Breite, Hoehe) als Anteil des gedrehten Bildes
    pub fn ausschnitt(&self) -> [f32; 4] {
        let [l, o, r, u] = self.zuschnitt.map(|z| z.clamp(0.0, ZUSCHNITT_MAX));
        [l, o, (1.0 - l - r).max(0.05), (1.0 - o - u).max(0.05)]
    }
    /// Gesamtdrehung in Grad wie `VideoInfo::drehung` (-90 = im Uhrzeigersinn),
    /// aus der Drehung der Datei und der eigenen Drehung
    pub fn gesamt_drehung(&self, datei: i32) -> i32 {
        // in Viertel im Uhrzeigersinn umrechnen, addieren, zurueck
        let datei_v = match datei {
            -90 | 270 => 1,
            180 | -180 => 2,
            90 | -270 => 3,
            _ => 0,
        };
        match (datei_v + self.drehung as i32) % 4 {
            1 => -90,
            2 => 180,
            3 => 90,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    pub id: u32,
    pub medien_id: u32,
    /// Bereich in der Quelle (Sekunden)
    pub ein: f64,
    pub aus: f64,
    pub ton: TonEinst,
    pub bild: BildEinst,
    /// Wiedergabetempo (1 = normal, TEMPO_MIN .. TEMPO_MAX). Die Tonhoehe bleibt.
    pub tempo: f64,
}

/// Tempo-Grenzen (Vorschau und Export rechnen mit derselben atempo-Kette)
pub const TEMPO_MIN: f64 = 0.25;
pub const TEMPO_MAX: f64 = 4.0;

impl Clip {
    /// Dauer auf der Timeline
    pub fn dauer(&self) -> f64 {
        (self.aus - self.ein) / self.tempo
    }
}

/// Clip auf einer Tonspur: frei platziert (nicht magnetisch)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonClip {
    pub id: u32,
    pub medien_id: u32,
    pub ein: f64,
    pub aus: f64,
    /// Beginn auf der Timeline
    pub start: f64,
    /// Tonspur (0 = erste unter dem Video)
    pub spur: usize,
    pub ton: TonEinst,
    pub tempo: f64,
}

impl TonClip {
    /// Dauer auf der Timeline
    pub fn dauer(&self) -> f64 {
        (self.aus - self.ein) / self.tempo
    }
    pub fn ende(&self) -> f64 {
        self.start + self.dauer()
    }
}

/// Hoechstens so viele Tonspuren
pub const TONSPUREN_MAX: usize = 4;

pub struct Treffer {
    pub index: usize,
    pub clip: Clip,
    pub start: f64,
}

/// Was Rueckgaengig/Wiederholen sichert
#[derive(Clone, PartialEq, Default)]
struct Zustand {
    clips: Vec<Clip>,
    ton_clips: Vec<TonClip>,
}

#[derive(Default)]
pub struct Projekt {
    pub clips: Vec<Clip>,
    pub ton_clips: Vec<TonClip>,
    undo: Vec<Zustand>,
    redo: Vec<Zustand>,
    naechste_id: u32,
    /// Steigt bei jeder Aenderung (Player neu aufbauen, Anzeige auffrischen)
    pub version: u64,
    /// Steigt, wenn sich nur Lautstaerke/Blenden aendern (Player muss nicht neu)
    pub ton_version: u64,
    /// Steigt, wenn sich nur Bildeinstellungen aendern (Player muss nicht neu)
    pub bild_version: u64,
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

    /// Projekt-Aufloesung: vom ersten Video (angezeigte Groesse, gerade Zahlen).
    /// Ist dieses Video um 90° gedreht, wird das Projekt hoch- bzw. querkant.
    pub fn aufloesung(&self, medien: &[MedienInfo]) -> (u32, u32) {
        for c in &self.clips {
            if let Some(v) = medien.iter().find(|m| m.id == c.medien_id).and_then(|m| m.video.as_ref()) {
                let (w, h) = (v.anzeige_breite & !1, v.anzeige_hoehe & !1);
                return if c.bild.drehung % 2 == 1 { (h, w) } else { (w, h) };
            }
        }
        (1920, 1080)
    }

    // ------------------------------------------------------------ Rueckgaengig

    fn zustand(&self) -> Zustand {
        Zustand { clips: self.clips.clone(), ton_clips: self.ton_clips.clone() }
    }

    fn zustand_setzen(&mut self, z: Zustand) -> Zustand {
        let alt = self.zustand();
        self.clips = z.clips;
        self.ton_clips = z.ton_clips;
        alt
    }

    /// Zustand VOR einer Aenderung sichern
    pub fn merken(&mut self) {
        self.undo.push(self.zustand());
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Nach einer Ziehaktion ohne Wirkung: den ueberfluessigen Undo-Schritt entfernen
    pub fn merken_ohne_wirkung_verwerfen(&mut self) {
        if self.undo.last() == Some(&self.zustand()) {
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
            let alt = self.zustand_setzen(z);
            self.redo.push(alt);
            self.geaendert();
        }
    }

    pub fn wiederholen(&mut self) {
        if let Some(z) = self.redo.pop() {
            let alt = self.zustand_setzen(z);
            self.undo.push(alt);
            self.geaendert();
        }
    }

    fn geaendert(&mut self) {
        self.version += 1;
    }

    // ------------------------------------------------------------ Aenderungen

    pub fn einfuegen(&mut self, m: &MedienInfo, index: Option<usize>) -> Option<u32> {
        if m.art == Art::Audio {
            return None; // Ton gehoert auf eine Tonspur (ton_einfuegen)
        }
        self.merken();
        self.naechste_id += 1;
        let c = Clip {
            id: self.naechste_id,
            medien_id: m.id,
            ein: 0.0,
            aus: if m.art == Art::Bild { BILD_DAUER } else { r3(m.dauer) },
            ton: TonEinst::default(),
            bild: BildEinst::default(),
            tempo: 1.0,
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
        let schnitt = r3(clip.ein + (t - start) * clip.tempo);
        if schnitt - clip.ein < MIN_DAUER || clip.aus - schnitt < MIN_DAUER {
            return None;
        }
        self.merken();
        self.naechste_id += 1;
        // Blenden: Einblenden bleibt links, Ausblenden wandert nach rechts
        let rechts = Clip { id: self.naechste_id, ein: schnitt, ton: TonEinst { einblenden: 0.0, ..clip.ton }, ..clip };
        self.clips[index].ton.ausblenden = 0.0;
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
        if self.clips.iter().any(|c| c.medien_id == medien_id) || self.ton_clips.iter().any(|c| c.medien_id == medien_id) {
            self.merken();
            self.clips.retain(|c| c.medien_id != medien_id);
            self.ton_clips.retain(|c| c.medien_id != medien_id);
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

// ---------------------------------------------------------------- Ton (Stufe 3)

impl Projekt {
    pub fn ton_clip(&self, id: u32) -> Option<&TonClip> {
        self.ton_clips.iter().find(|c| c.id == id)
    }

    /// Lautstaerke/Blenden setzen, ohne `merken()` (Regler: einmal beim Druecken merken).
    /// Aendert nur `ton_version` - der Player muss nicht neu aufgebaut werden.
    pub fn ton_setzen(&mut self, id: u32, t: TonEinst) {
        let ziel = if let Some(i) = self.index(id) {
            &mut self.clips[i].ton
        } else if let Some(c) = self.ton_clips.iter_mut().find(|c| c.id == id) {
            &mut c.ton
        } else {
            return;
        };
        if *ziel != t {
            *ziel = t;
            self.ton_version += 1;
        }
    }

    /// Bildeinstellungen setzen, ohne `merken()` (Regler: einmal beim Druecken merken).
    /// Aendert nur `bild_version` - der Player muss nicht neu aufgebaut werden.
    pub fn bild_setzen(&mut self, id: u32, b: BildEinst) {
        if let Some(i) = self.index(id) {
            if self.clips[i].bild != b {
                self.clips[i].bild = b;
                self.bild_version += 1;
            }
        }
    }

    /// Tempo eines Video- oder Ton-Clips setzen (mit `merken()`). Die Dauer auf der
    /// Timeline aendert sich, der Quellbereich bleibt. Ein Ton-Clip, der dann einen
    /// Nachbarn ueberlappen wuerde, bleibt unveraendert (false).
    pub fn tempo_setzen(&mut self, id: u32, tempo: f64) -> bool {
        let tempo = ((tempo.clamp(TEMPO_MIN, TEMPO_MAX)) * 100.0).round() / 100.0;
        if let Some(i) = self.index(id) {
            if self.clips[i].tempo == tempo {
                return false;
            }
            self.merken();
            self.clips[i].tempo = tempo;
        } else if let Some(c) = self.ton_clip(id).copied() {
            if c.tempo == tempo || !self.passt(c.spur, c.start, (c.aus - c.ein) / tempo, id) {
                return false;
            }
            self.merken();
            if let Some(t) = self.ton_clips.iter_mut().find(|t| t.id == id) {
                t.tempo = tempo;
            }
        } else {
            return false;
        }
        self.geaendert();
        true
    }

    /// Passt `[start, start+dauer)` auf `spur`, ohne andere Clips (ausser `ohne`) zu ueberlappen?
    pub fn passt(&self, spur: usize, start: f64, dauer: f64, ohne: u32) -> bool {
        self.ton_clips
            .iter()
            .filter(|c| c.spur == spur && c.id != ohne)
            .all(|c| start + dauer <= c.start + 1e-6 || start >= c.ende() - 1e-6)
    }

    /// Erste Spur ab `wunsch`, auf der der Bereich frei ist
    pub fn freie_spur(&self, wunsch: usize, start: f64, dauer: f64, ohne: u32) -> Option<usize> {
        (wunsch..TONSPUREN_MAX).chain(0..wunsch).find(|&s| self.passt(s, start, dauer, ohne))
    }

    /// Anzahl der benutzten Tonspuren (fuer die Anzeige)
    pub fn tonspuren(&self) -> usize {
        self.ton_clips.iter().map(|c| c.spur + 1).max().unwrap_or(0)
    }

    /// Ton einer Datei (Musik oder Ton eines Videos) auf eine Tonspur legen
    pub fn ton_einfuegen(&mut self, m: &MedienInfo, start: f64, spur: usize) -> Option<u32> {
        if m.audio.is_none() || m.art == Art::Bild {
            return None;
        }
        let dauer = r3(m.dauer);
        let start = r3(start.max(0.0));
        let spur = self.freie_spur(spur.min(TONSPUREN_MAX - 1), start, dauer, 0)?;
        self.merken();
        self.naechste_id += 1;
        let c = TonClip { id: self.naechste_id, medien_id: m.id, ein: 0.0, aus: dauer, start, spur, ton: TonEinst::default(), tempo: 1.0 };
        self.ton_clips.push(c);
        self.geaendert();
        Some(c.id)
    }

    /// Ton eines Video-Clips abtrennen: Video wird stumm, der Ton liegt als eigener
    /// Clip an derselben Stelle auf einer Tonspur. Liefert die ID des Ton-Clips.
    pub fn ton_abtrennen(&mut self, id: u32, medien: &[MedienInfo]) -> Option<u32> {
        let i = self.index(id)?;
        let c = self.clips[i];
        let m = medien.iter().find(|m| m.id == c.medien_id)?;
        if c.ton.stumm || m.audio.is_none() || m.art != Art::Video {
            return None;
        }
        let start = self.start(i);
        let spur = self.freie_spur(0, start, c.dauer(), 0)?;
        self.merken();
        self.naechste_id += 1;
        let t = TonClip { id: self.naechste_id, medien_id: c.medien_id, ein: c.ein, aus: c.aus, start, spur, ton: c.ton, tempo: c.tempo };
        self.ton_clips.push(t);
        self.clips[i].ton.stumm = true;
        self.geaendert();
        Some(t.id)
    }

    /// Ton-Clip verschieben (ohne `merken()`, der Aufrufer merkt beim Druecken).
    /// Ueberlappt das Ziel, bleibt der Clip, wo er ist.
    pub fn ton_verschieben(&mut self, id: u32, start: f64, spur: usize) -> bool {
        let Some(c) = self.ton_clip(id).copied() else { return false };
        let start = r3(start.max(0.0));
        let spur = spur.min(TONSPUREN_MAX - 1);
        if (c.start == start && c.spur == spur) || !self.passt(spur, start, c.dauer(), id) {
            return false;
        }
        if let Some(t) = self.ton_clips.iter_mut().find(|t| t.id == id) {
            t.start = start;
            t.spur = spur;
        }
        self.geaendert();
        true
    }

    /// Ton-Clip trimmen (ohne `merken()`). Links trimmen haelt das rechte Ende fest.
    pub fn ton_trimmen(&mut self, id: u32, ein: f64, aus: f64, medien: &[MedienInfo]) {
        let Some(c) = self.ton_clip(id).copied() else { return };
        let max = medien.iter().find(|m| m.id == c.medien_id).map_or(c.aus, |m| m.dauer);
        let mut ein = r3(ein.min(aus - MIN_DAUER).max(0.0));
        let aus = r3(aus.max(ein + MIN_DAUER).min(max));
        // Start verschiebt sich mit dem linken Rand, nicht unter 0
        let mut start = c.start + (ein - c.ein) / c.tempo;
        if start < 0.0 {
            ein -= start * c.tempo;
            start = 0.0;
        }
        let start = r3(start);
        if !self.passt(c.spur, start, (aus - ein) / c.tempo, id) || (c.ein == ein && c.aus == aus) {
            return;
        }
        if let Some(t) = self.ton_clips.iter_mut().find(|t| t.id == id) {
            t.ein = ein;
            t.aus = aus;
            t.start = start;
        }
        self.geaendert();
    }

    /// Ton-Clip bei Timeline-Zeit t teilen. Liefert die ID des rechten Teils.
    pub fn ton_teilen(&mut self, id: u32, t: f64) -> Option<u32> {
        let c = self.ton_clip(id).copied()?;
        let schnitt = r3(c.ein + (t - c.start) * c.tempo);
        if schnitt - c.ein < MIN_DAUER || c.aus - schnitt < MIN_DAUER {
            return None;
        }
        self.merken();
        self.naechste_id += 1;
        let rechts = TonClip {
            id: self.naechste_id,
            ein: schnitt,
            start: r3(c.start + (schnitt - c.ein) / c.tempo),
            ton: TonEinst { einblenden: 0.0, ..c.ton },
            ..c
        };
        if let Some(l) = self.ton_clips.iter_mut().find(|x| x.id == id) {
            l.aus = schnitt;
            l.ton.ausblenden = 0.0;
        }
        self.ton_clips.push(rechts);
        self.geaendert();
        Some(rechts.id)
    }

    /// Video- oder Ton-Clip loeschen
    pub fn entfernen(&mut self, id: u32) {
        if self.index(id).is_some() {
            self.loeschen(id);
        } else if self.ton_clip(id).is_some() {
            self.merken();
            self.ton_clips.retain(|c| c.id != id);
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
                matrix_unbekannt: false,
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

    fn mit_ton(mut x: MedienInfo) -> MedienInfo {
        x.audio = Some(crate::medien::AudioInfo { codec: "aac".into(), kanaele: 2, abtastrate: 48000 });
        x
    }

    #[test]
    fn ton_abtrennen_verschieben_trimmen_teilen() {
        let video = mit_ton(m(1, Art::Video, 10.0, false));
        let musik = mit_ton(m(2, Art::Audio, 30.0, false));
        let medien = vec![video.clone(), musik.clone()];
        let mut p = Projekt::default();
        let v1 = p.einfuegen(&video, None).unwrap();
        p.einfuegen(&video, None).unwrap();

        // Abtrennen: Video stumm, Ton liegt an derselben Stelle
        let v2 = p.clips[1].id;
        let t = p.ton_abtrennen(v2, &medien).unwrap();
        assert!(p.clips[1].ton.stumm);
        let tc = *p.ton_clip(t).unwrap();
        assert_eq!((tc.start, tc.ein, tc.aus, tc.spur), (10.0, 0.0, 10.0, 0));
        assert_eq!(p.ton_abtrennen(v2, &medien), None, "schon abgetrennt");

        // Musik: Spur 0 ist ab 10 s belegt -> passt bei 5 s nur auf Spur 1
        let mu = p.ton_einfuegen(&musik, 5.0, 0).unwrap();
        assert_eq!(p.ton_clip(mu).unwrap().spur, 1);
        assert_eq!(p.tonspuren(), 2);

        // Verschieben: ueberlappt -> bleibt; frei -> bewegt
        assert!(!p.ton_verschieben(t, 12.0, 1));
        assert!(p.ton_verschieben(t, 40.0, 1));
        assert_eq!(p.ton_clip(t).unwrap().start, 40.0);

        // Links trimmen haelt das rechte Ende fest
        p.ton_trimmen(mu, 2.0, 30.0, &medien);
        let c = p.ton_clip(mu).unwrap();
        assert_eq!((c.ein, c.start, c.ende()), (2.0, 7.0, 35.0));

        // Teilen
        let r = p.ton_teilen(mu, 20.0).unwrap();
        assert_eq!(p.ton_clip(mu).unwrap().aus, 15.0);
        let rc = p.ton_clip(r).unwrap();
        assert_eq!((rc.ein, rc.start), (15.0, 20.0));

        // Rueckgaengig nimmt Tonspuren mit
        p.rueckgaengig(); // Teilen
        p.rueckgaengig(); // Einfuegen Musik (Trimmen/Verschieben ohne merken)
        assert!(p.ton_clip(mu).is_none());
        p.rueckgaengig(); // Abtrennen
        assert!(p.ton_clips.is_empty() && !p.clips[1].ton.stumm);
        let _ = v1;
    }

    #[test]
    fn lautstaerke_und_blenden() {
        let t = TonEinst { lautstaerke: 0.5, einblenden: 2.0, ausblenden: 1.0, stumm: false };
        assert_eq!(t.faktor(0.0, 10.0), 0.0);
        assert!((t.faktor(1.0, 10.0) - 0.25).abs() < 1e-6);
        assert!((t.faktor(5.0, 10.0) - 0.5).abs() < 1e-6);
        assert!((t.faktor(9.5, 10.0) - 0.25).abs() < 1e-6);
        assert_eq!(TonEinst { stumm: true, ..t }.faktor(5.0, 10.0), 0.0);
        // Regler aendern nur ton_version
        let video = mit_ton(m(1, Art::Video, 10.0, false));
        let mut p = Projekt::default();
        let id = p.einfuegen(&video, None).unwrap();
        let v = p.version;
        p.ton_setzen(id, t);
        assert_eq!(p.version, v);
        assert_eq!(p.ton_version, 1);
        assert_eq!(p.clip(id).map(|c| c.ton), Some(t));
    }

    #[test]
    fn tempo_dauer_teilen_abtrennen() {
        let video = mit_ton(m(1, Art::Video, 10.0, false));
        let musik = mit_ton(m(2, Art::Audio, 30.0, false));
        let medien = vec![video.clone(), musik.clone()];
        let mut p = Projekt::default();
        let a = p.einfuegen(&video, None).unwrap();
        p.einfuegen(&video, None).unwrap();

        // 2x: 10 s Quelle -> 5 s Timeline; Undo
        assert!(p.tempo_setzen(a, 2.0));
        assert_eq!(p.dauer(), 15.0);
        assert_eq!(p.start(1), 5.0);
        assert!(!p.tempo_setzen(a, 2.0), "unveraendert = kein Schritt");
        p.rueckgaengig();
        assert_eq!(p.dauer(), 20.0);
        p.wiederholen();

        // Grenzen
        p.tempo_setzen(a, 9.0);
        assert_eq!(p.clip(a).unwrap().tempo, TEMPO_MAX);
        p.tempo_setzen(a, 0.5);
        assert_eq!(p.clip(a).unwrap().dauer(), 20.0);

        // Teilen bei Timeline 4 s = Quelle 2 s
        let r = p.teilen(4.0).unwrap();
        assert_eq!((p.clips[0].aus, p.clip(r).unwrap().ein), (2.0, 2.0));
        assert_eq!(p.clip(r).unwrap().tempo, 0.5);
        assert_eq!(p.dauer(), 30.0);

        // Abtrennen nimmt das Tempo mit, gleiche Laenge auf der Tonspur
        let t = p.ton_abtrennen(r, &medien).unwrap();
        let tc = *p.ton_clip(t).unwrap();
        assert_eq!((tc.start, tc.tempo, tc.dauer()), (4.0, 0.5, 16.0));
        // Ton-Clip teilen bei Timeline 8 s = 2 s Quelle nach seinem ein
        let t2 = p.ton_teilen(t, 8.0).unwrap();
        let rc = *p.ton_clip(t2).unwrap();
        assert_eq!((rc.ein, rc.start), (4.0, 8.0));

        // Musik dahinter; der erste Teil darf nicht in sie hineinwachsen
        let mu = p.ton_einfuegen(&musik, 20.0, tc.spur).unwrap();
        assert_eq!(p.ton_clip(mu).unwrap().spur, tc.spur);
        assert!(!p.tempo_setzen(t2, 0.25), "wuerde die Musik ueberlappen");
        assert!(p.tempo_setzen(t2, 1.0));
        assert_eq!(p.ton_clip(t2).unwrap().dauer(), 6.0);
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
