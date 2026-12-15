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
pub const BILD_MAX: f64 = 3600.0;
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
    /// Uebergang vom vorigen Clip in diesen (Stufe 6c; beim ersten Clip ohne Wirkung)
    pub uebergang: Uebergang,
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

/// Art eines Uebergangs. Vorschau und Export rechnen mit denselben Formeln
/// (FFmpeg `xfade`: fade, fadeblack, wipeleft, slideleft, zoomin).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UeArt {
    #[default]
    Keiner,
    Ueberblenden,
    Schwarzblende,
    Wischen,
    Schieben,
    Zoom,
}

impl UeArt {
    pub const ALLE: [UeArt; 6] = [UeArt::Keiner, UeArt::Ueberblenden, UeArt::Schwarzblende, UeArt::Wischen, UeArt::Schieben, UeArt::Zoom];
    pub fn name(self) -> &'static str {
        match self {
            UeArt::Keiner => "Keiner",
            UeArt::Ueberblenden => "Überblenden",
            UeArt::Schwarzblende => "Schwarzblende",
            UeArt::Wischen => "Wischen",
            UeArt::Schieben => "Schieben",
            UeArt::Zoom => "Zoom",
        }
    }
    /// Name fuer FFmpeg `xfade`
    pub fn xfade(self) -> &'static str {
        match self {
            UeArt::Keiner | UeArt::Ueberblenden => "fade",
            UeArt::Schwarzblende => "fadeblack",
            UeArt::Wischen => "wipeleft",
            UeArt::Schieben => "slideleft",
            UeArt::Zoom => "zoomin",
        }
    }
    /// Nummer in der Projektdatei
    pub fn nummer(self) -> u8 {
        UeArt::ALLE.iter().position(|a| *a == self).unwrap_or(0) as u8
    }
    pub fn aus_nummer(n: u8) -> UeArt {
        UeArt::ALLE.get(n as usize).copied().unwrap_or_default()
    }
}

/// Uebergang am Anfang eines Clips: Ende des vorigen und Anfang dieses Clips laufen
/// `dauer` Sekunden gleichzeitig – die Hauptspur wird dadurch so viel kuerzer.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Uebergang {
    pub art: UeArt,
    pub dauer: f64,
}

pub const UE_DAUER: f64 = 0.5;
pub const UE_MIN: f64 = 0.1;
pub const UE_MAX: f64 = 3.0;

/// Weg 0..1 eines Uebergangs in die Anteile fuer die Vorschau. Gleiche Formeln wie
/// FFmpeg `xfade` (dort laeuft `progress` von 1 nach 0); nachgemessen.
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Lage eines Bild-in-Bild-Clips im Projektbild (Stufe 5). Vorschau und Export
/// rechnen mit derselben Formel (`rechteck`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lage {
    /// Mitte als Anteil des Projektbildes (0..1, darf hinausragen)
    pub x: f32,
    pub y: f32,
    /// 1 = eingepasst wie auf der Hauptspur (bildfuellend mit Rand)
    pub groesse: f32,
    /// 0..1
    pub deckkraft: f32,
}

pub const GROESSE_MIN: f32 = 0.05;
pub const GROESSE_MAX: f32 = 3.0;

impl Default for Lage {
    fn default() -> Self {
        Lage { x: 0.5, y: 0.5, groesse: 0.5, deckkraft: 1.0 }
    }
}

impl Lage {
    /// Rechteck (x, y, Breite, Hoehe) im Projektbild `pw` x `ph` fuer ein Bild mit
    /// dem Seitenverhaeltnis `v` (Breite/Hoehe, nach Drehen und Zuschnitt)
    pub fn rechteck(&self, v: f32, pw: f32, ph: f32) -> [f32; 4] {
        let v = v.max(1e-3);
        let (fw, fh) = if v > pw / ph { (pw, pw / v) } else { (ph * v, ph) };
        let (w, h) = (fw * self.groesse, fh * self.groesse);
        [self.x * pw - w / 2.0, self.y * ph - h / 2.0, w, h]
    }
    /// Begrenzt auf sinnvolle Werte (Mitte bleibt hoechstens halb ausserhalb)
    pub fn begrenzt(self) -> Lage {
        Lage {
            x: self.x.clamp(-0.5, 1.5),
            y: self.y.clamp(-0.5, 1.5),
            groesse: self.groesse.clamp(GROESSE_MIN, GROESSE_MAX),
            deckkraft: self.deckkraft.clamp(0.0, 1.0),
        }
    }
}

/// Frei platzierter Clip (nicht magnetisch): auf einer Tonspur oder einer
/// Bild-in-Bild-Spur. `bild`/`lage` gelten nur auf Bild-in-Bild-Spuren.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FreiClip {
    pub id: u32,
    pub medien_id: u32,
    pub ein: f64,
    pub aus: f64,
    /// Beginn auf der Timeline
    pub start: f64,
    /// Spur (Ton: 0 = erste unter dem Video; Bild: 0 = erste ueber der Hauptspur)
    pub spur: usize,
    pub ton: TonEinst,
    pub tempo: f64,
    pub bild: BildEinst,
    pub lage: Lage,
}

impl FreiClip {
    /// Dauer auf der Timeline
    pub fn dauer(&self) -> f64 {
        (self.aus - self.ein) / self.tempo
    }
    pub fn ende(&self) -> f64 {
        self.start + self.dauer()
    }
}

/// Hoechstens so viele Tonspuren
/// Schriften zur Auswahl (Windows-Standardschriften, ueberall vorhanden)
pub const SCHRIFTEN: [&str; 8] = ["Segoe UI", "Arial", "Verdana", "Georgia", "Times New Roman", "Impact", "Consolas", "Comic Sans MS"];
/// Hoechstens so viele Textspuren
pub const TEXTSPUREN_MAX: usize = 4;
/// Laenge eines neuen Textes
pub const TEXT_DAUER: f64 = 3.0;
/// Schriftgroesse als Anteil der Bildhoehe
pub const TEXT_GROESSE_MIN: f32 = 0.02;
pub const TEXT_GROESSE_MAX: f32 = 0.4;

/// Aussehen und Lage eines Textes (Stufe 6). Groessen sind Anteile der Bildhoehe,
/// die Lage ist die Mitte des Textes als Anteil des Bildes – so sieht der Text in
/// jeder Aufloesung gleich aus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStil {
    /// Index in `SCHRIFTEN`
    pub schrift: u8,
    pub groesse: f32,
    pub fett: bool,
    pub kursiv: bool,
    /// 0xRRGGBB
    pub farbe: u32,
    /// 0 = links, 1 = Mitte, 2 = rechts (mehrzeilige Texte)
    pub ausrichtung: u8,
    pub schatten: bool,
    /// Kasten hinter dem Text
    pub hintergrund: bool,
    pub hg_farbe: u32,
    pub hg_deckkraft: f32,
    pub x: f32,
    pub y: f32,
    pub deckkraft: f32,
    /// Sekunden
    pub einblenden: f64,
    pub ausblenden: f64,
}

impl Default for TextStil {
    fn default() -> Self {
        TextStil {
            schrift: 0,
            groesse: 0.08,
            fett: true,
            kursiv: false,
            farbe: 0xffffff,
            ausrichtung: 1,
            schatten: true,
            hintergrund: false,
            hg_farbe: 0x000000,
            hg_deckkraft: 0.6,
            x: 0.5,
            y: 0.5,
            deckkraft: 1.0,
            einblenden: 0.0,
            ausblenden: 0.0,
        }
    }
}

impl TextStil {
    pub fn begrenzt(mut self) -> TextStil {
        self.schrift = self.schrift.min(SCHRIFTEN.len() as u8 - 1);
        self.groesse = self.groesse.clamp(TEXT_GROESSE_MIN, TEXT_GROESSE_MAX);
        self.farbe &= 0xffffff;
        self.hg_farbe &= 0xffffff;
        self.ausrichtung = self.ausrichtung.min(2);
        self.hg_deckkraft = self.hg_deckkraft.clamp(0.0, 1.0);
        self.x = self.x.clamp(-0.5, 1.5);
        self.y = self.y.clamp(-0.5, 1.5);
        self.deckkraft = self.deckkraft.clamp(0.0, 1.0);
        self.einblenden = self.einblenden.clamp(0.0, 60.0);
        self.ausblenden = self.ausblenden.clamp(0.0, 60.0);
        self
    }
}

/// Text auf einer Textspur
#[derive(Clone, Debug, PartialEq)]
pub struct TextClip {
    pub id: u32,
    pub start: f64,
    pub dauer: f64,
    pub spur: usize,
    pub text: String,
    pub stil: TextStil,
}

impl TextClip {
    pub fn ende(&self) -> f64 {
        self.start + self.dauer
    }
    /// Deckkraft `t` Sekunden nach Beginn (mit Ein-/Ausblenden)
    pub fn deckkraft_bei(&self, t: f64) -> f32 {
        let mut f = self.stil.deckkraft as f64;
        let (e, a) = (self.stil.einblenden.min(self.dauer), self.stil.ausblenden.min(self.dauer));
        if e > 0.0 && t < e {
            f *= (t / e).clamp(0.0, 1.0);
        }
        if a > 0.0 && t > self.dauer - a {
            f *= ((self.dauer - t) / a).clamp(0.0, 1.0);
        }
        f as f32
    }
}

pub const TONSPUREN_MAX: usize = 4;
/// Hoechstens so viele Bild-in-Bild-Spuren ueber der Hauptspur (zusammen 3 Videospuren)
pub const BILDSPUREN_MAX: usize = 2;

pub struct Treffer {
    pub index: usize,
    pub clip: Clip,
    pub start: f64,
}

/// Was Rueckgaengig/Wiederholen sichert
#[derive(Clone, PartialEq, Default)]
struct Zustand {
    clips: Vec<Clip>,
    ton_clips: Vec<FreiClip>,
    ueber_clips: Vec<FreiClip>,
    text_clips: Vec<TextClip>,
}

#[derive(Default)]
pub struct Projekt {
    pub clips: Vec<Clip>,
    pub ton_clips: Vec<FreiClip>,
    /// Bild-in-Bild-Spuren (Stufe 5)
    pub ueber_clips: Vec<FreiClip>,
    /// Texte (Stufe 6)
    pub text_clips: Vec<TextClip>,
    undo: Vec<Zustand>,
    redo: Vec<Zustand>,
    naechste_id: u32,
    /// Steigt bei jeder Aenderung (Player neu aufbauen, Anzeige auffrischen)
    pub version: u64,
    /// Steigt, wenn sich nur Lautstaerke/Blenden aendern (Player muss nicht neu)
    pub ton_version: u64,
    /// Steigt, wenn sich nur Bildeinstellungen aendern (Player muss nicht neu)
    pub bild_version: u64,
    /// Steigt, wenn sich nur Texte aendern (Player muss nicht neu)
    pub text_version: u64,
}

impl Projekt {
    /// Projekt aus geladenen Clips (Projektdatei). IDs bleiben, ausser eine Datei hat
    /// doppelte – dann werden alle neu vergeben. Rueckgaengig-Liste ist leer.
    pub fn aus_teilen(mut clips: Vec<Clip>, mut ton_clips: Vec<FreiClip>, mut ueber_clips: Vec<FreiClip>, mut text_clips: Vec<TextClip>) -> Projekt {
        let mut ids: Vec<u32> = clips.iter().map(|c| c.id).chain(ton_clips.iter().chain(&ueber_clips).map(|c| c.id)).chain(text_clips.iter().map(|c| c.id)).collect();
        ids.sort_unstable();
        let doppelt = ids.windows(2).any(|w| w[0] == w[1]) || ids.first() == Some(&0);
        let mut naechste_id = ids.last().copied().unwrap_or(0);
        if doppelt {
            naechste_id = 0;
            let mut neu = || {
                naechste_id += 1;
                naechste_id
            };
            clips.iter_mut().for_each(|c| c.id = neu());
            ton_clips.iter_mut().chain(ueber_clips.iter_mut()).for_each(|c| c.id = neu());
            text_clips.iter_mut().for_each(|c| c.id = neu());
        }
        Projekt { clips, ton_clips, ueber_clips, text_clips, naechste_id, ..Projekt::default() }
    }

    // ------------------------------------------------------------ Abfragen

    /// Laenge des Videos: bis zum Ende des spaetesten Clips auf irgendeiner Spur
    pub fn dauer(&self) -> f64 {
        self.ton_clips.iter().chain(&self.ueber_clips).map(FreiClip::ende).chain(self.text_clips.iter().map(TextClip::ende)).fold(self.haupt_dauer(), f64::max)
    }

    /// Nichts auf irgendeiner Spur. Eine leere Hauptspur allein reicht nicht:
    /// Bild-in-Bild, Texte und Ton laufen dann vor Schwarz.
    pub fn ist_leer(&self) -> bool {
        self.clips.is_empty() && self.ton_clips.is_empty() && self.ueber_clips.is_empty() && self.text_clips.is_empty()
    }

    /// Laenge der Hauptspur (Uebergaenge ueberlappen)
    pub fn haupt_dauer(&self) -> f64 {
        self.clips.iter().map(Clip::dauer).sum::<f64>() - (1..self.clips.len()).map(|i| self.ueberlappung(i)).sum::<f64>()
    }

    pub fn start(&self, index: usize) -> f64 {
        let n = index.min(self.clips.len());
        self.clips[..n].iter().map(Clip::dauer).sum::<f64>() - (1..=n.min(self.clips.len().saturating_sub(1))).map(|i| self.ueberlappung(i)).sum::<f64>()
    }

    /// Wirksame Dauer des Uebergangs am Anfang von Clip `i`: hoechstens die halbe
    /// Laenge beider Nachbarn (so passen Uebergaenge an beiden Enden in einen Clip)
    pub fn ueberlappung(&self, i: usize) -> f64 {
        if i == 0 || i >= self.clips.len() || self.clips[i].uebergang.art == UeArt::Keiner {
            return 0.0;
        }
        let max = (self.clips[i - 1].dauer().min(self.clips[i].dauer()) / 2.0).max(0.0);
        r3(self.clips[i].uebergang.dauer.clamp(UE_MIN, UE_MAX).min(max))
    }

    /// Hoechste Dauer, die ein Uebergang am Anfang von Clip `i` haben kann
    pub fn ueberlappung_max(&self, i: usize) -> f64 {
        if i == 0 || i >= self.clips.len() {
            return 0.0;
        }
        (self.clips[i - 1].dauer().min(self.clips[i].dauer()) / 2.0).min(UE_MAX)
    }

    /// Uebergang am Anfang des Clips `id` setzen (ohne `merken`, das macht der Aufrufer)
    pub fn uebergang_setzen(&mut self, id: u32, u: Uebergang) {
        let Some(i) = self.index(id) else { return };
        let u = Uebergang { art: u.art, dauer: r3(u.dauer.clamp(UE_MIN, UE_MAX)) };
        if i > 0 && self.clips[i].uebergang != u {
            self.clips[i].uebergang = u;
            self.geaendert();
        }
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
            s -= self.ueberlappung(i);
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
        Zustand { clips: self.clips.clone(), ton_clips: self.ton_clips.clone(), ueber_clips: self.ueber_clips.clone(), text_clips: self.text_clips.clone() }
    }

    fn zustand_setzen(&mut self, z: Zustand) -> Zustand {
        let alt = self.zustand();
        self.clips = z.clips;
        self.ton_clips = z.ton_clips;
        self.ueber_clips = z.ueber_clips;
        self.text_clips = z.text_clips;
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
            uebergang: Uebergang::default(),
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
        // Der Uebergang am Anfang bleibt links, am neuen Schnitt gibt es keinen
        let rechts = Clip { id: self.naechste_id, ein: schnitt, ton: TonEinst { einblenden: 0.0, ..clip.ton }, uebergang: Uebergang::default(), ..clip };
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
        let frei = self.ton_clips.iter().chain(&self.ueber_clips).any(|c| c.medien_id == medien_id);
        if self.clips.iter().any(|c| c.medien_id == medien_id) || frei {
            self.merken();
            self.clips.retain(|c| c.medien_id != medien_id);
            self.ton_clips.retain(|c| c.medien_id != medien_id);
            self.ueber_clips.retain(|c| c.medien_id != medien_id);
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

// ---------------------------------------------------------------- Frei platzierte Clips (Ton: Stufe 3, Bild-in-Bild: Stufe 5)

impl Projekt {
    pub fn ton_clip(&self, id: u32) -> Option<&FreiClip> {
        self.ton_clips.iter().find(|c| c.id == id)
    }

    pub fn ueber_clip(&self, id: u32) -> Option<&FreiClip> {
        self.ueber_clips.iter().find(|c| c.id == id)
    }

    /// Ton- oder Bild-in-Bild-Clip; `true` = Bild-in-Bild
    pub fn frei_clip(&self, id: u32) -> Option<(&FreiClip, bool)> {
        self.ton_clip(id).map(|c| (c, false)).or_else(|| self.ueber_clip(id).map(|c| (c, true)))
    }

    fn frei_mut(&mut self, id: u32) -> Option<&mut FreiClip> {
        self.ton_clips.iter_mut().chain(self.ueber_clips.iter_mut()).find(|c| c.id == id)
    }

    fn liste(&self, bild: bool) -> &Vec<FreiClip> {
        if bild { &self.ueber_clips } else { &self.ton_clips }
    }

    fn spuren_max(bild: bool) -> usize {
        if bild { BILDSPUREN_MAX } else { TONSPUREN_MAX }
    }

    /// Lautstaerke/Blenden setzen, ohne `merken()` (Regler: einmal beim Druecken merken).
    /// Aendert nur `ton_version` - der Player muss nicht neu aufgebaut werden.
    pub fn ton_setzen(&mut self, id: u32, t: TonEinst) {
        let ziel = if let Some(i) = self.index(id) {
            &mut self.clips[i].ton
        } else if let Some(c) = self.frei_mut(id) {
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
        let ziel = if let Some(i) = self.index(id) {
            &mut self.clips[i].bild
        } else if let Some(c) = self.ueber_clips.iter_mut().find(|c| c.id == id) {
            &mut c.bild
        } else {
            return;
        };
        if *ziel != b {
            *ziel = b;
            self.bild_version += 1;
        }
    }

    /// Lage eines Bild-in-Bild-Clips setzen, ohne `merken()` (Ziehen im Vorschaubild:
    /// einmal beim Druecken merken). Der Player liest die Lage nicht - keine Version.
    pub fn lage_setzen(&mut self, id: u32, l: Lage) {
        if let Some(c) = self.ueber_clips.iter_mut().find(|c| c.id == id) {
            c.lage = l.begrenzt();
        }
    }

    /// Tempo eines Clips setzen (mit `merken()`). Die Dauer auf der Timeline
    /// aendert sich, der Quellbereich bleibt. Ein frei platzierter Clip, der dann
    /// einen Nachbarn ueberlappen wuerde, bleibt unveraendert (false).
    pub fn tempo_setzen(&mut self, id: u32, tempo: f64) -> bool {
        let tempo = ((tempo.clamp(TEMPO_MIN, TEMPO_MAX)) * 100.0).round() / 100.0;
        if let Some(i) = self.index(id) {
            if self.clips[i].tempo == tempo {
                return false;
            }
            self.merken();
            self.clips[i].tempo = tempo;
        } else if let Some((c, bild)) = self.frei_clip(id).map(|(c, b)| (*c, b)) {
            if c.tempo == tempo || !self.passt(bild, c.spur, c.start, (c.aus - c.ein) / tempo, id) {
                return false;
            }
            self.merken();
            if let Some(t) = self.frei_mut(id) {
                t.tempo = tempo;
            }
        } else {
            return false;
        }
        self.geaendert();
        true
    }

    /// Passt `[start, start+dauer)` auf `spur` (Ton- oder Bild-in-Bild-Spuren), ohne
    /// andere Clips (ausser `ohne`) zu ueberlappen?
    pub fn passt(&self, bild: bool, spur: usize, start: f64, dauer: f64, ohne: u32) -> bool {
        self.liste(bild)
            .iter()
            .filter(|c| c.spur == spur && c.id != ohne)
            .all(|c| start + dauer <= c.start + 1e-6 || start >= c.ende() - 1e-6)
    }

    /// Erste Spur ab `wunsch`, auf der der Bereich frei ist
    pub fn freie_spur(&self, bild: bool, wunsch: usize, start: f64, dauer: f64, ohne: u32) -> Option<usize> {
        let n = Self::spuren_max(bild);
        (wunsch..n).chain(0..wunsch.min(n)).find(|&s| self.passt(bild, s, start, dauer, ohne))
    }

    /// Anzahl der benutzten Tonspuren (fuer die Anzeige)
    pub fn tonspuren(&self) -> usize {
        self.ton_clips.iter().map(|c| c.spur + 1).max().unwrap_or(0)
    }

    /// Anzahl der benutzten Bild-in-Bild-Spuren (fuer die Anzeige)
    pub fn bildspuren(&self) -> usize {
        self.ueber_clips.iter().map(|c| c.spur + 1).max().unwrap_or(0)
    }

    fn neuer_frei(&mut self, medien_id: u32, ein: f64, aus: f64, start: f64, spur: usize) -> FreiClip {
        self.naechste_id += 1;
        FreiClip {
            id: self.naechste_id,
            medien_id,
            ein,
            aus,
            start,
            spur,
            ton: TonEinst::default(),
            tempo: 1.0,
            bild: BildEinst::default(),
            lage: Lage::default(),
        }
    }

    /// Ton einer Datei (Musik oder Ton eines Videos) auf eine Tonspur legen
    pub fn ton_einfuegen(&mut self, m: &MedienInfo, start: f64, spur: usize) -> Option<u32> {
        if m.audio.is_none() || m.art == Art::Bild {
            return None;
        }
        let dauer = r3(m.dauer);
        let start = r3(start.max(0.0));
        let spur = self.freie_spur(false, spur.min(TONSPUREN_MAX - 1), start, dauer, 0)?;
        self.merken();
        let c = self.neuer_frei(m.id, 0.0, dauer, start, spur);
        self.ton_clips.push(c);
        self.geaendert();
        Some(c.id)
    }

    /// Video oder Foto auf eine Bild-in-Bild-Spur legen (Stufe 5)
    pub fn ueber_einfuegen(&mut self, m: &MedienInfo, start: f64, spur: usize) -> Option<u32> {
        if m.art == Art::Audio || m.video.is_none() {
            return None;
        }
        let dauer = if m.art == Art::Bild { BILD_DAUER } else { r3(m.dauer) };
        let start = r3(start.max(0.0));
        let spur = self.freie_spur(true, spur.min(BILDSPUREN_MAX - 1), start, dauer, 0)?;
        self.merken();
        let c = self.neuer_frei(m.id, 0.0, dauer, start, spur);
        self.ueber_clips.push(c);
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
        let spur = self.freie_spur(false, 0, start, c.dauer(), 0)?;
        self.merken();
        let t = FreiClip { ton: c.ton, tempo: c.tempo, ..self.neuer_frei(c.medien_id, c.ein, c.aus, start, spur) };
        self.ton_clips.push(t);
        self.clips[i].ton.stumm = true;
        self.geaendert();
        Some(t.id)
    }

    /// Frei platzierten Clip verschieben (ohne `merken()`, der Aufrufer merkt beim
    /// Druecken). Die Spur bleibt in ihrer Art (Ton/Bild). Ueberlappt das Ziel,
    /// bleibt der Clip, wo er ist.
    pub fn frei_verschieben(&mut self, id: u32, start: f64, spur: usize) -> bool {
        let Some((c, bild)) = self.frei_clip(id).map(|(c, b)| (*c, b)) else { return false };
        let start = r3(start.max(0.0));
        let spur = spur.min(Self::spuren_max(bild) - 1);
        if (c.start == start && c.spur == spur) || !self.passt(bild, spur, start, c.dauer(), id) {
            return false;
        }
        if let Some(t) = self.frei_mut(id) {
            t.start = start;
            t.spur = spur;
        }
        self.geaendert();
        true
    }

    /// Frei platzierten Clip trimmen (ohne `merken()`). Links trimmen haelt das rechte Ende fest.
    pub fn frei_trimmen(&mut self, id: u32, ein: f64, aus: f64, medien: &[MedienInfo]) {
        let Some((c, bild)) = self.frei_clip(id).map(|(c, b)| (*c, b)) else { return };
        let max = match medien.iter().find(|m| m.id == c.medien_id) {
            Some(m) if m.art == Art::Bild => BILD_MAX,
            Some(m) => m.dauer,
            None => c.aus,
        };
        let mut ein = r3(ein.min(aus - MIN_DAUER).max(0.0));
        let aus = r3(aus.max(ein + MIN_DAUER).min(max));
        // Start verschiebt sich mit dem linken Rand, nicht unter 0
        let mut start = c.start + (ein - c.ein) / c.tempo;
        if start < 0.0 {
            ein -= start * c.tempo;
            start = 0.0;
        }
        let start = r3(start);
        if !self.passt(bild, c.spur, start, (aus - ein) / c.tempo, id) || (c.ein == ein && c.aus == aus) {
            return;
        }
        if let Some(t) = self.frei_mut(id) {
            t.ein = ein;
            t.aus = aus;
            t.start = start;
        }
        self.geaendert();
    }

    /// Frei platzierten Clip bei Timeline-Zeit t teilen. Liefert die ID des rechten Teils.
    pub fn frei_teilen(&mut self, id: u32, t: f64) -> Option<u32> {
        let (c, bild) = self.frei_clip(id).map(|(c, b)| (*c, b))?;
        let schnitt = r3(c.ein + (t - c.start) * c.tempo);
        if schnitt - c.ein < MIN_DAUER || c.aus - schnitt < MIN_DAUER {
            return None;
        }
        self.merken();
        self.naechste_id += 1;
        let rechts = FreiClip {
            id: self.naechste_id,
            ein: schnitt,
            start: r3(c.start + (schnitt - c.ein) / c.tempo),
            ton: TonEinst { einblenden: 0.0, ..c.ton },
            ..c
        };
        if let Some(l) = self.frei_mut(id) {
            l.aus = schnitt;
            l.ton.ausblenden = 0.0;
        }
        if bild { &mut self.ueber_clips } else { &mut self.ton_clips }.push(rechts);
        self.geaendert();
        Some(rechts.id)
    }

    /// Clip loeschen (Hauptspur, Tonspur, Bild-in-Bild oder Text)
    pub fn entfernen(&mut self, id: u32) {
        if self.index(id).is_some() {
            self.loeschen(id);
        } else if self.frei_clip(id).is_some() {
            self.merken();
            self.ton_clips.retain(|c| c.id != id);
            self.ueber_clips.retain(|c| c.id != id);
            self.geaendert();
        } else if self.text_clip(id).is_some() {
            self.merken();
            self.text_aendern(|p| p.text_clips.retain(|c| c.id != id));
        }
    }

    // ------------------------------------------------------------ Texte (Stufe 6)

    pub fn text_clip(&self, id: u32) -> Option<&TextClip> {
        self.text_clips.iter().find(|c| c.id == id)
    }

    fn text_mut(&mut self, id: u32) -> Option<&mut TextClip> {
        self.text_clips.iter_mut().find(|c| c.id == id)
    }

    /// Anzahl der benutzten Textspuren (fuer die Anzeige)
    pub fn textspuren(&self) -> usize {
        self.text_clips.iter().map(|c| c.spur + 1).max().unwrap_or(0)
    }

    /// Texte aendern: aendert sich dabei die Gesamtlaenge, muss der Player neu (version),
    /// sonst genuegt text_version.
    fn text_aendern(&mut self, f: impl FnOnce(&mut Projekt)) {
        let d0 = self.dauer();
        f(self);
        if (self.dauer() - d0).abs() > 1e-9 {
            self.geaendert();
        }
        self.text_version += 1;
    }

    pub fn text_passt(&self, spur: usize, start: f64, dauer: f64, ohne: u32) -> bool {
        self.text_clips
            .iter()
            .filter(|c| c.spur == spur && c.id != ohne)
            .all(|c| start + dauer <= c.start + 1e-6 || start >= c.ende() - 1e-6)
    }

    /// Neuen Text bei `start` auf die erste freie Textspur ab `spur` legen
    pub fn text_einfuegen(&mut self, start: f64, spur: usize, text: &str, stil: TextStil) -> Option<u32> {
        let start = r3(start.max(0.0));
        let n = TEXTSPUREN_MAX;
        let wunsch = spur.min(n - 1);
        let spur = (wunsch..n).chain(0..wunsch).find(|&s| self.text_passt(s, start, TEXT_DAUER, 0))?;
        self.merken();
        self.naechste_id += 1;
        let c = TextClip { id: self.naechste_id, start, dauer: TEXT_DAUER, spur, text: text.to_string(), stil: stil.begrenzt() };
        self.text_aendern(|p| p.text_clips.push(c));
        Some(self.naechste_id)
    }

    /// Inhalt und Aussehen setzen (ohne `merken()`: der Aufrufer merkt beim Beginn der Eingabe)
    pub fn text_setzen(&mut self, id: u32, text: &str, stil: TextStil) {
        let stil = stil.begrenzt();
        if self.text_clip(id).is_some_and(|c| c.text != text || c.stil != stil) {
            self.text_aendern(|p| {
                if let Some(c) = p.text_mut(id) {
                    c.text = text.to_string();
                    c.stil = stil;
                }
            });
        }
    }

    /// Text verschieben (ohne `merken()`); ueberlappt das Ziel, bleibt er stehen
    pub fn text_verschieben(&mut self, id: u32, start: f64, spur: usize) -> bool {
        let Some(c) = self.text_clip(id).cloned() else { return false };
        let start = r3(start.max(0.0));
        let spur = spur.min(TEXTSPUREN_MAX - 1);
        if (c.start == start && c.spur == spur) || !self.text_passt(spur, start, c.dauer, id) {
            return false;
        }
        self.text_aendern(|p| {
            if let Some(t) = p.text_mut(id) {
                t.start = start;
                t.spur = spur;
            }
        });
        true
    }

    /// Text trimmen (ohne `merken()`): neuer Anfang/neues Ende auf der Timeline
    pub fn text_trimmen(&mut self, id: u32, start: f64, ende: f64) {
        let Some(c) = self.text_clip(id).cloned() else { return };
        let start = r3(start.max(0.0).min(ende - MIN_DAUER));
        let ende = r3(ende.max(start + MIN_DAUER).min(start + BILD_MAX));
        if (c.start == start && c.ende() == ende) || !self.text_passt(c.spur, start, ende - start, id) {
            return;
        }
        self.text_aendern(|p| {
            if let Some(t) = p.text_mut(id) {
                t.start = start;
                t.dauer = r3(ende - start);
            }
        });
    }

    /// Text bei t teilen; rechter Teil ist ein eigener Text mit gleichem Inhalt
    pub fn text_teilen(&mut self, id: u32, t: f64) -> Option<u32> {
        let c = self.text_clip(id).cloned()?;
        let links = r3(t - c.start);
        if links < MIN_DAUER || c.dauer - links < MIN_DAUER {
            return None;
        }
        self.merken();
        self.naechste_id += 1;
        let rechts = TextClip {
            id: self.naechste_id,
            start: r3(c.start + links),
            dauer: r3(c.dauer - links),
            stil: TextStil { einblenden: 0.0, ..c.stil },
            ..c.clone()
        };
        self.text_aendern(|p| {
            if let Some(l) = p.text_mut(id) {
                l.dauer = links;
                l.stil.ausblenden = 0.0;
            }
            p.text_clips.push(rechts);
        });
        Some(self.naechste_id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::medien::VideoInfo;
    use std::path::PathBuf;

    pub(crate) fn m(id: u32, art: Art, dauer: f64, vfr: bool) -> MedienInfo {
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
    fn uebergaenge_ueberlappen() {
        let medien = vec![m(1, Art::Video, 4.0, false), m(2, Art::Video, 10.0, false), m(3, Art::Video, 6.0, false)];
        let mut p = Projekt::default();
        let a = p.einfuegen(&medien[0], None).unwrap();
        let b = p.einfuegen(&medien[1], None).unwrap();
        let c = p.einfuegen(&medien[2], None).unwrap();
        assert_eq!(p.haupt_dauer(), 20.0);
        // Am ersten Clip ohne Wirkung
        p.uebergang_setzen(a, Uebergang { art: UeArt::Ueberblenden, dauer: 1.0 });
        assert_eq!(p.clips[0].uebergang.art, UeArt::Keiner);
        p.merken();
        p.uebergang_setzen(b, Uebergang { art: UeArt::Ueberblenden, dauer: 1.0 });
        // Hoechstens die halbe Laenge des kuerzeren Nachbarn (4 s -> 2 s)
        p.merken();
        p.uebergang_setzen(c, Uebergang { art: UeArt::Zoom, dauer: 3.0 });
        assert_eq!(p.ueberlappung(1), 1.0);
        assert_eq!(p.ueberlappung(2), 3.0);
        assert_eq!(p.haupt_dauer(), 16.0);
        assert_eq!(p.dauer(), 16.0);
        assert_eq!((p.start(0), p.start(1), p.start(2), p.start(3)), (0.0, 3.0, 10.0, 16.0));
        // Im Uebergang gilt noch der vorige Clip
        assert_eq!(p.clip_bei(3.5).unwrap().index, 0);
        assert_eq!(p.clip_bei(4.0).unwrap().index, 1);
        assert_eq!(p.clip_bei(12.9).unwrap().index, 1);
        assert_eq!(p.clip_bei(13.0).unwrap().index, 2);
        // Trimmen kuerzt die Ueberlappung mit
        p.trimmen(a, 0.0, 1.0, &medien);
        assert_eq!(p.ueberlappung(1), 0.5);
        assert_eq!(p.clips[1].uebergang.dauer, 1.0, "gespeicherte Dauer bleibt");
        // Teilen: rechts kein Uebergang
        let r = p.teilen(p.start(1) + 5.0).unwrap();
        assert_eq!(p.clip(r).unwrap().uebergang, Uebergang::default());
        assert_eq!(p.clips[1].uebergang.art, UeArt::Ueberblenden);
        // Rueckgaengig nimmt den Uebergang mit zurueck
        p.rueckgaengig();
        p.rueckgaengig();
        p.rueckgaengig();
        assert_eq!(p.ueberlappung(2), 0.0);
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

    pub(crate) fn mit_ton(mut x: MedienInfo) -> MedienInfo {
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
        assert!(!p.frei_verschieben(t, 12.0, 1));
        assert!(p.frei_verschieben(t, 40.0, 1));
        assert_eq!(p.ton_clip(t).unwrap().start, 40.0);

        // Links trimmen haelt das rechte Ende fest
        p.frei_trimmen(mu, 2.0, 30.0, &medien);
        let c = p.ton_clip(mu).unwrap();
        assert_eq!((c.ein, c.start, c.ende()), (2.0, 7.0, 35.0));

        // Teilen
        let r = p.frei_teilen(mu, 20.0).unwrap();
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
        let t2 = p.frei_teilen(t, 8.0).unwrap();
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

    #[test]
    fn bild_in_bild_spuren() {
        let video = mit_ton(m(1, Art::Video, 10.0, false));
        let foto = m(2, Art::Bild, 0.04, false);
        let musik = mit_ton(m(3, Art::Audio, 30.0, false));
        let medien = vec![video.clone(), foto.clone(), musik.clone()];
        let mut p = Projekt::default();
        p.einfuegen(&video, None).unwrap();
        assert_eq!(p.ueber_einfuegen(&musik, 0.0, 0), None, "Ton gehoert nicht auf eine Bildspur");

        // Foto ab 2 s auf Spur 0 (5 s), Video ab 4 s: Spur 0 belegt -> Spur 1
        let f = p.ueber_einfuegen(&foto, 2.0, 0).unwrap();
        let v = p.ueber_einfuegen(&video, 4.0, 0).unwrap();
        assert_eq!((p.ueber_clip(f).unwrap().dauer(), p.ueber_clip(v).unwrap().spur), (BILD_DAUER, 1));
        assert_eq!(p.bildspuren(), 2);
        assert!(p.ueber_einfuegen(&video, 3.0, 0).is_none(), "beide Spuren belegt");
        assert!(p.ton_clips.is_empty() && p.haupt_dauer() == 10.0);
        assert_eq!(p.dauer(), 14.0, "laengste Spur bestimmt die Laenge");

        // Verschieben: auf Spur 0 nach 7 s frei; Ton-Spuren unberuehrt
        assert!(!p.frei_verschieben(v, 3.0, 0));
        p.merken();
        assert!(p.frei_verschieben(v, 7.0, 0));
        assert_eq!(p.ueber_clip(v).unwrap().spur, 0);
        assert!(p.frei_verschieben(v, 7.0, 9), "Spur wird begrenzt");
        assert_eq!(p.ueber_clip(v).unwrap().spur, BILDSPUREN_MAX - 1);

        // Foto ueber die 5 s hinaus trimmen, Video nicht ueber seine Quelle
        p.frei_trimmen(f, 0.0, 6.0, &medien);
        assert_eq!(p.ueber_clip(f).unwrap().aus, 6.0);
        p.frei_trimmen(v, 0.0, 99.0, &medien);
        assert_eq!(p.ueber_clip(v).unwrap().aus, 10.0);

        // Lage, Bild, Tempo, Teilen
        let alt = p.version;
        p.lage_setzen(v, Lage { x: 0.25, y: 2.0, groesse: 9.0, deckkraft: 0.5 });
        assert_eq!(p.ueber_clip(v).unwrap().lage, Lage { x: 0.25, y: 1.5, groesse: GROESSE_MAX, deckkraft: 0.5 });
        assert_eq!(p.version, alt, "Lage baut den Player nicht neu");
        p.bild_setzen(v, BildEinst { drehung: 1, ..BildEinst::default() });
        assert_eq!(p.ueber_clip(v).unwrap().bild.drehung, 1);
        assert!(p.tempo_setzen(v, 2.0));
        assert_eq!(p.ueber_clip(v).unwrap().dauer(), 5.0);
        let r = p.frei_teilen(v, 9.0).unwrap();
        let rc = *p.ueber_clip(r).unwrap();
        assert_eq!((rc.ein, rc.start, rc.lage.x), (4.0, 9.0, 0.25), "rechter Teil behaelt Lage");

        // Rueckgaengig nimmt die Bildspuren mit (auch die Lage)
        p.rueckgaengig(); // Teilen
        p.rueckgaengig(); // Tempo
        p.rueckgaengig(); // merken() vor Verschieben/Trimmen/Lage
        assert_eq!(p.ueber_clip(v).map(|c| (c.start, c.lage)), Some((4.0, Lage::default())));
        p.entfernen(f);
        assert!(p.ueber_clip(f).is_none());
        p.medium_entfernen(1);
        assert!(p.ueber_clips.is_empty() && p.clips.is_empty());
    }

    #[test]
    fn texte() {
        let mut p = Projekt::default();
        let (v0, t0) = (p.version, p.text_version);
        let a = p.text_einfuegen(1.0, 0, "A", TextStil::default()).unwrap();
        assert_eq!(p.dauer(), 4.0);
        assert!(p.version > v0 && p.text_version > t0, "Laenge geaendert: Player muss neu");
        // ueberlappt: naechste Spur; alle Spuren voll: nichts
        let b = p.text_einfuegen(2.0, 0, "B", TextStil::default()).unwrap();
        assert_eq!(p.text_clip(b).unwrap().spur, 1);
        for s in 2..TEXTSPUREN_MAX {
            let c = p.text_einfuegen(2.5, 0, "C", TextStil::default()).unwrap();
            assert_eq!(p.text_clip(c).unwrap().spur, s);
        }
        assert!(p.text_einfuegen(2.5, 0, "C", TextStil::default()).is_none());
        p.text_clips.retain(|c| c.text != "C");
        // verschieben auf belegte Stelle geht nicht, auf freie schon
        assert!(!p.text_verschieben(b, 1.5, 0));
        assert!(p.text_verschieben(b, 4.0, 0));
        assert_eq!(p.dauer(), 7.0);
        // Inhalt aendern: Laenge bleibt, nur text_version
        let v = p.version;
        p.text_setzen(a, "neu", TextStil { groesse: 9.0, ..TextStil::default() });
        assert_eq!((p.version, p.text_clip(a).unwrap().stil.groesse), (v, TEXT_GROESSE_MAX));
        // trimmen: nicht in den Nachbarn hinein
        p.text_trimmen(a, 1.0, 6.0);
        assert_eq!(p.text_clip(a).unwrap().dauer, 3.0);
        p.text_trimmen(a, 0.5, 4.0);
        assert_eq!((p.text_clip(a).unwrap().start, p.text_clip(a).unwrap().dauer), (0.5, 3.5));
        // teilen: rechter Teil mit gleichem Text, ohne Einblenden
        p.text_setzen(a, "neu", TextStil { einblenden: 1.0, ausblenden: 1.0, ..TextStil::default() });
        let r = p.text_teilen(a, 2.0).unwrap();
        let (l, rr) = (p.text_clip(a).unwrap().clone(), p.text_clip(r).unwrap().clone());
        assert_eq!((l.dauer, l.stil.ausblenden, rr.start, rr.dauer, rr.stil.einblenden, rr.text.as_str()), (1.5, 0.0, 2.0, 2.0, 0.0, "neu"));
        // Deckkraft mit Blenden
        assert_eq!(l.deckkraft_bei(0.5), 0.5);
        assert_eq!(rr.deckkraft_bei(1.5), 0.5);
        // loeschen und rueckgaengig
        p.entfernen(r);
        assert!(p.text_clip(r).is_none());
        p.rueckgaengig();
        assert!(p.text_clip(r).is_some());
    }

    #[test]
    fn lage_rechteck() {
        // 16:9-Bild im 9:16-Projekt (1080 x 1920): Breite fuellt, halbe Groesse, Mitte
        let l = Lage { groesse: 0.5, ..Lage::default() };
        let [x, y, w, h] = l.rechteck(16.0 / 9.0, 1080.0, 1920.0);
        assert!((w - 540.0).abs() < 1e-3 && (h - 303.75).abs() < 1e-3);
        assert!((x - 270.0).abs() < 1e-3 && (y - (960.0 - 303.75 / 2.0)).abs() < 1e-3);
        // Hochkant im Querformat: Hoehe fuellt; Mitte rechts oben
        let l = Lage { x: 0.75, y: 0.25, groesse: 1.0, deckkraft: 1.0 };
        let [x, y, w, h] = l.rechteck(0.5, 1920.0, 1080.0);
        assert_eq!([w, h], [540.0, 1080.0]);
        assert_eq!([x, y], [1440.0 - 270.0, 270.0 - 540.0]);
    }
}
