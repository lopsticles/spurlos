//! Projektdatei (Stufe 6): reiner Text, eine Zeile je Medium bzw. Clip.
//!
//! Enthalten sind nur **Verweise** (Pfade der Originale) und Schnittdaten – nie Bilder,
//! Ton oder sonst etwas aus den Videos. Zahlen werden verlustfrei geschrieben (Rust
//! gibt f64 kuerzest-eindeutig aus), unbekannte Zeilen werden beim Lesen uebergangen,
//! damit spaetere Versionen Felder ergaenzen koennen.
//!
//! ```text
//! VideoEditor-Projekt 1
//! kopf 12.5
//! medium 3 C:\Videos\Urlaub.mp4
//! clip id=1 m=3 ein=0 aus=5 tempo=1 ton=1,0,0,0 bild=0,1,1,0,0,0,0,0
//! clip id=7 m=3 ein=5 aus=9 tempo=1 ton=… bild=… ue=1,0.5      (Uebergang: Art, Dauer)
//! ton id=2 m=4 ein=0 aus=30 start=1 spur=0 tempo=1 ton=0.8,2,2,0
//! ueber id=5 m=6 ein=0 aus=5 start=2 spur=1 tempo=1 ton=… bild=… lage=0.5,0.5,0.5,1
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::medien::MedienInfo;
use crate::projekt::{BildEinst, Clip, FreiClip, Lage, Projekt, TextClip, TextStil, TonEinst, UeArt, Uebergang, BILDSPUREN_MAX, TEMPO_MAX, TEMPO_MIN, TEXTSPUREN_MAX, TONSPUREN_MAX, UE_MAX, UE_MIN};

pub const ENDUNG: &str = "veprojekt";
/// Kennung der ersten Zeile. Bleibt trotz des Namens "Spurlos" so, damit
/// bestehende Projektdateien weiter geoeffnet werden koennen.
const KENNUNG: &str = "VideoEditor-Projekt";
const VERSION: u32 = 1;

/// Gelesener Inhalt einer Projektdatei
#[derive(Debug, Default, PartialEq)]
pub struct Inhalt {
    /// (alte Medien-ID, Pfad) in der Reihenfolge der Medienliste
    pub medien: Vec<(u32, PathBuf)>,
    pub clips: Vec<Clip>,
    pub ton_clips: Vec<FreiClip>,
    pub ueber_clips: Vec<FreiClip>,
    pub text_clips: Vec<TextClip>,
    pub kopf: f64,
    /// Nur Sicherung: zu welcher Projektdatei sie gehoert
    pub quelle: Option<PathBuf>,
    /// Zeilen, die nicht gelesen werden konnten
    pub uebersprungen: usize,
}

// ---------------------------------------------------------------- Schreiben

fn ton_text(t: &TonEinst) -> String {
    format!("{},{},{},{}", t.lautstaerke, t.einblenden, t.ausblenden, t.stumm as u8)
}

fn bild_text(b: &BildEinst) -> String {
    let [l, o, r, u] = b.zuschnitt;
    format!("{},{},{},{},{l},{o},{r},{u}", b.helligkeit, b.kontrast, b.saettigung, b.drehung)
}

/// Projekt als Text. `quelle`: nur fuer die automatische Sicherung.
pub fn schreiben(p: &Projekt, medien: &[MedienInfo], kopf: f64, quelle: Option<&Path>) -> Result<String, String> {
    let mut s = format!("{KENNUNG} {VERSION}\n");
    if let Some(q) = quelle {
        s.push_str(&format!("quelle {}\n", pfad_text(q)?));
    }
    s.push_str(&format!("kopf {kopf}\n"));
    for m in medien {
        s.push_str(&format!("medium {} {}\n", m.id, pfad_text(&m.pfad)?));
    }
    for c in &p.clips {
        s.push_str(&format!(
            "clip id={} m={} ein={} aus={} tempo={} ton={} bild={}",
            c.id,
            c.medien_id,
            c.ein,
            c.aus,
            c.tempo,
            ton_text(&c.ton),
            bild_text(&c.bild)
        ));
        if c.uebergang.art != UeArt::Keiner {
            s.push_str(&format!(" ue={},{}", c.uebergang.art.nummer(), c.uebergang.dauer));
        }
        s.push('\n');
    }
    for (art, liste) in [("ton", &p.ton_clips), ("ueber", &p.ueber_clips)] {
        for c in liste {
            s.push_str(&format!(
                "{art} id={} m={} ein={} aus={} start={} spur={} tempo={} ton={}",
                c.id,
                c.medien_id,
                c.ein,
                c.aus,
                c.start,
                c.spur,
                c.tempo,
                ton_text(&c.ton)
            ));
            if art == "ueber" {
                let l = &c.lage;
                s.push_str(&format!(" bild={} lage={},{},{},{}", bild_text(&c.bild), l.x, l.y, l.groesse, l.deckkraft));
            }
            s.push('\n');
        }
    }
    for c in &p.text_clips {
        s.push_str(&format!(
            "text id={} start={} dauer={} spur={} stil={} inhalt={}\n",
            c.id,
            c.start,
            c.dauer,
            c.spur,
            stil_text(&c.stil),
            text_kodieren(&c.text)
        ));
    }
    Ok(s)
}

fn stil_text(t: &TextStil) -> String {
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        t.schrift,
        t.groesse,
        t.fett as u8,
        t.kursiv as u8,
        t.farbe,
        t.ausrichtung,
        t.schatten as u8,
        t.hintergrund as u8,
        t.hg_farbe,
        t.hg_deckkraft,
        t.x,
        t.y,
        t.deckkraft,
        t.einblenden,
        t.ausblenden
    )
}

/// Text in einem Wort ohne Leerraum: %, Leerzeichen, Tab und Zeilenumbrueche als %XX
fn text_kodieren(t: &str) -> String {
    let mut s = String::with_capacity(t.len());
    for c in t.chars() {
        match c {
            '%' | ' ' | '\t' | '\n' | '\r' => s.push_str(&format!("%{:02X}", c as u32)),
            c => s.push(c),
        }
    }
    s
}

fn text_dekodieren(t: &str) -> Option<String> {
    let mut b = Vec::with_capacity(t.len());
    let roh = t.as_bytes();
    let mut i = 0;
    while i < roh.len() {
        if roh[i] == b'%' {
            let h = std::str::from_utf8(roh.get(i + 1..i + 3)?).ok()?;
            b.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            b.push(roh[i]);
            i += 1;
        }
    }
    String::from_utf8(b).ok()
}

fn text_lesen(rest: &str) -> Option<TextClip> {
    let f = Felder::neu(rest);
    let (id, start, dauer) = (f.ganz("id")?, f.zahl("start")?.max(0.0), f.zahl("dauer")?);
    if !(0.05..=crate::projekt::BILD_MAX + 1.0).contains(&dauer) {
        return None;
    }
    let spur = (f.ganz("spur")? as usize).min(TEXTSPUREN_MAX - 1);
    let [s, g, fe, k, fa, au, sc, hg, hf, hd, x, y, d, e, a] = zahlen::<15>(f.0.get("stil")?)?;
    let stil = TextStil {
        schrift: s.clamp(0.0, 255.0) as u8,
        groesse: g as f32,
        fett: fe != 0.0,
        kursiv: k != 0.0,
        farbe: fa.clamp(0.0, 16777215.0) as u32,
        ausrichtung: au.clamp(0.0, 2.0) as u8,
        schatten: sc != 0.0,
        hintergrund: hg != 0.0,
        hg_farbe: hf.clamp(0.0, 16777215.0) as u32,
        hg_deckkraft: hd as f32,
        x: x as f32,
        y: y as f32,
        deckkraft: d as f32,
        einblenden: e,
        ausblenden: a,
    }
    .begrenzt();
    let text = text_dekodieren(f.0.get("inhalt").copied().unwrap_or(""))?;
    Some(TextClip { id, start, dauer, spur, text, stil })
}

fn pfad_text(p: &Path) -> Result<String, String> {
    let t = p.to_str().ok_or_else(|| format!("Pfad mit ungültigen Zeichen: {}", p.display()))?;
    if t.contains(['\n', '\r']) {
        return Err(format!("Pfad mit Zeilenumbruch: {t}"));
    }
    Ok(t.to_string())
}

/// Sicher schreiben: erst daneben in eine Zwischendatei, dann ersetzen. So bleibt bei
/// einem Absturz mitten im Schreiben immer eine vollstaendige Datei uebrig.
pub fn speichern(pfad: &Path, text: &str) -> Result<(), String> {
    let mut zwischen = pfad.as_os_str().to_owned();
    zwischen.push(".tmp");
    let zwischen = PathBuf::from(zwischen);
    let fehler = |e: std::io::Error| format!("{}: {e}", pfad.display());
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&zwischen).map_err(fehler)?;
        f.write_all(text.as_bytes()).map_err(fehler)?;
        f.sync_all().map_err(fehler)?;
    }
    // rename ersetzt unter Windows eine vorhandene Datei (MoveFileEx mit REPLACE_EXISTING)
    std::fs::rename(&zwischen, pfad).map_err(|e| {
        let _ = std::fs::remove_file(&zwischen);
        fehler(e)
    })
}

// ---------------------------------------------------------------- Lesen

pub fn laden(pfad: &Path) -> Result<Inhalt, String> {
    let roh = std::fs::read(pfad).map_err(|e| format!("{}: {e}", pfad.display()))?;
    if roh.len() > 32 << 20 {
        return Err("Die Datei ist zu groß für eine Projektdatei.".into());
    }
    let text = String::from_utf8(roh).map_err(|_| "Das ist keine Projektdatei (kein Text).".to_string())?;
    lesen(&text)
}

fn zahlen<const N: usize>(t: &str) -> Option<[f64; N]> {
    let mut a = [0.0; N];
    let mut it = t.split(',');
    for x in a.iter_mut() {
        *x = it.next()?.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    }
    it.next().is_none().then_some(a)
}

fn ton_lesen(t: &str) -> Option<TonEinst> {
    let [l, e, a, s] = zahlen::<4>(t)?;
    Some(TonEinst { lautstaerke: (l as f32).clamp(0.0, 4.0), einblenden: e.max(0.0), ausblenden: a.max(0.0), stumm: s != 0.0 })
}

fn bild_lesen(t: &str) -> Option<BildEinst> {
    let [h, k, s, d, l, o, r, u] = zahlen::<8>(t)?;
    Some(BildEinst {
        helligkeit: (h as f32).clamp(-1.0, 1.0),
        kontrast: (k as f32).clamp(0.0, 2.0),
        saettigung: (s as f32).clamp(0.0, 2.0),
        drehung: (d as i64).rem_euclid(4) as u8,
        zuschnitt: [l, o, r, u].map(|z| (z as f32).clamp(0.0, crate::projekt::ZUSCHNITT_MAX)),
    })
}

fn lage_lesen(t: &str) -> Option<Lage> {
    let [x, y, g, d] = zahlen::<4>(t)?;
    Some(Lage { x: x as f32, y: y as f32, groesse: g as f32, deckkraft: d as f32 }.begrenzt())
}

/// Gemeinsame Felder einer Clip-Zeile
struct Felder<'a>(HashMap<&'a str, &'a str>);

impl<'a> Felder<'a> {
    fn neu(rest: &'a str) -> Felder<'a> {
        Felder(rest.split_whitespace().filter_map(|x| x.split_once('=')).collect())
    }
    fn zahl(&self, k: &str) -> Option<f64> {
        self.0.get(k)?.parse::<f64>().ok().filter(|v| v.is_finite())
    }
    fn ganz(&self, k: &str) -> Option<u32> {
        self.0.get(k)?.parse().ok()
    }
    fn ton(&self) -> Option<TonEinst> {
        self.0.get("ton").map_or(Some(TonEinst::default()), |t| ton_lesen(t))
    }
    fn bild(&self) -> Option<BildEinst> {
        self.0.get("bild").map_or(Some(BildEinst::default()), |t| bild_lesen(t))
    }
    /// Uebergang am Anfang (fehlt = keiner)
    fn uebergang(&self) -> Option<Uebergang> {
        let Some(t) = self.0.get("ue") else { return Some(Uebergang::default()) };
        let [a, d] = zahlen::<2>(t)?;
        Some(Uebergang { art: UeArt::aus_nummer(a.clamp(0.0, 255.0) as u8), dauer: d.clamp(UE_MIN, UE_MAX) })
    }
    /// id, Medium, ein, aus, Tempo – mit Plausibilitaetspruefung
    fn grund(&self) -> Option<(u32, u32, f64, f64, f64)> {
        let (id, m, ein, aus) = (self.ganz("id")?, self.ganz("m")?, self.zahl("ein")?, self.zahl("aus")?);
        let tempo = self.zahl("tempo").unwrap_or(1.0).clamp(TEMPO_MIN, TEMPO_MAX);
        (ein >= 0.0 && aus - ein >= 0.001).then_some((id, m, ein, aus, tempo))
    }
    fn frei(&self, spuren: usize) -> Option<FreiClip> {
        let (id, medien_id, ein, aus, tempo) = self.grund()?;
        let start = self.zahl("start")?.max(0.0);
        let spur = (self.ganz("spur")? as usize).min(spuren - 1);
        Some(FreiClip { id, medien_id, ein, aus, start, spur, ton: self.ton()?, tempo, bild: self.bild()?, lage: Lage::default() })
    }
}

pub fn lesen(text: &str) -> Result<Inhalt, String> {
    let mut zeilen = text.lines();
    let kopf = zeilen.next().unwrap_or("").trim_start_matches('\u{feff}').trim();
    let version = kopf
        .strip_prefix(KENNUNG)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .ok_or_else(|| "Das ist keine Projektdatei von Spurlos.".to_string())?;
    if version > VERSION {
        return Err("Die Projektdatei stammt aus einer neueren Version von Spurlos.".into());
    }
    let mut inh = Inhalt::default();
    for z in zeilen {
        let z = z.trim_end_matches('\r');
        if z.trim().is_empty() {
            continue;
        }
        let (art, rest) = z.split_once(' ').unwrap_or((z, ""));
        let ok = match art {
            "kopf" => rest.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|k| inh.kopf = k.max(0.0)).is_some(),
            "quelle" => {
                inh.quelle = Some(PathBuf::from(rest));
                true
            }
            "medium" => match rest.split_once(' ') {
                Some((id, pfad)) if !pfad.is_empty() => id.parse::<u32>().ok().map(|id| inh.medien.push((id, PathBuf::from(pfad)))).is_some(),
                _ => false,
            },
            "clip" => {
                let f = Felder::neu(rest);
                f.grund()
                    .and_then(|(id, medien_id, ein, aus, tempo)| Some(Clip { id, medien_id, ein, aus, tempo, ton: f.ton()?, bild: f.bild()?, uebergang: f.uebergang()? }))
                    .map(|c| inh.clips.push(c))
                    .is_some()
            }
            "text" => text_lesen(rest).map(|c| inh.text_clips.push(c)).is_some(),
            "ton" => Felder::neu(rest).frei(TONSPUREN_MAX).map(|c| inh.ton_clips.push(c)).is_some(),
            "ueber" => {
                let f = Felder::neu(rest);
                f.frei(BILDSPUREN_MAX)
                    .and_then(|mut c| {
                        c.lage = f.0.get("lage").map_or(Some(Lage::default()), |t| lage_lesen(t))?;
                        Some(c)
                    })
                    .map(|c| inh.ueber_clips.push(c))
                    .is_some()
            }
            _ => true, // unbekannt (neuere Version): uebergehen
        };
        if !ok {
            inh.uebersprungen += 1;
        }
    }
    Ok(inh)
}

impl Inhalt {
    /// Clips, deren Medium es nicht (mehr) gibt, herausnehmen; Medien-IDs umschreiben.
    /// `neu`: alte ID -> neue ID der geladenen Medien. Liefert die Zahl entfernter Clips.
    pub fn medien_zuordnen(&mut self, neu: &HashMap<u32, u32>) -> usize {
        let vorher = self.clips.len() + self.ton_clips.len() + self.ueber_clips.len();
        self.clips.retain_mut(|c| neu.get(&c.medien_id).map(|&m| c.medien_id = m).is_some());
        for liste in [&mut self.ton_clips, &mut self.ueber_clips] {
            liste.retain_mut(|c| neu.get(&c.medien_id).map(|&m| c.medien_id = m).is_some());
        }
        vorher - (self.clips.len() + self.ton_clips.len() + self.ueber_clips.len())
    }

    /// Als Projekt (frische Rueckgaengig-Liste). IDs werden neu vergeben, damit doppelte
    /// IDs aus einer beschaedigten Datei nichts durcheinanderbringen.
    pub fn projekt(self) -> Projekt {
        Projekt::aus_teilen(self.clips, self.ton_clips, self.ueber_clips, self.text_clips)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medien::Art;
    use crate::projekt::tests::{m, mit_ton};

    fn medium(id: u32, art: Art, pfad: &str) -> MedienInfo {
        MedienInfo { pfad: PathBuf::from(pfad), ..mit_ton(m(id, art, 60.0, false)) }
    }

    #[test]
    fn hin_und_zurueck() {
        let medien = vec![medium(3, Art::Video, r"C:\Videos\Urlaub 2026 – Strand.mp4"), medium(7, Art::Audio, r"D:\Musik\Lied.m4a")];
        let mut p = Projekt::default();
        p.einfuegen(&medien[0], None).unwrap();
        p.ton_einfuegen(&medien[1], 1.25, 1).unwrap();
        let u = p.ueber_einfuegen(&medien[0], 2.0, 1).unwrap();
        p.lage_setzen(u, Lage { x: 0.123456789, y: 0.9, groesse: 0.3, deckkraft: 0.42 });
        let c = p.clips[0].id;
        p.bild_setzen(c, BildEinst { helligkeit: 0.1, kontrast: 1.2, saettigung: 0.7, drehung: 3, zuschnitt: [0.1, 0.0, 0.05, 0.2] });
        p.ton_setzen(c, TonEinst { lautstaerke: 0.5, einblenden: 1.0, ausblenden: 0.333, stumm: false });
        p.tempo_setzen(c, 1.5);
        let c2 = p.einfuegen(&medien[0], None).unwrap();
        p.uebergang_setzen(c2, crate::projekt::Uebergang { art: UeArt::Schieben, dauer: 0.75 });
        let t = p.text_einfuegen(1.0, 0, "Hallo  100% \"Welt\"
zweite=Zeile	tab ä", TextStil { farbe: 0x12ab34, x: 0.25, kursiv: true, ..TextStil::default() }).unwrap();
        p.text_einfuegen(1.5, 0, "", TextStil::default()).unwrap();
        assert!(p.text_clip(t).is_some());

        let text = schreiben(&p, &medien, 3.5, None).unwrap();
        let inh = lesen(&text).unwrap();
        assert_eq!(inh.uebersprungen, 0, "{text}");
        assert_eq!(inh.kopf, 3.5);
        assert_eq!(inh.medien, vec![(3, medien[0].pfad.clone()), (7, medien[1].pfad.clone())]);
        assert_eq!((inh.clips.clone(), inh.ton_clips.clone(), inh.ueber_clips.clone()), (p.clips.clone(), p.ton_clips.clone(), p.ueber_clips.clone()));
        assert_eq!(inh.text_clips, p.text_clips);
        assert_eq!(inh.text_clips[1].spur, 1);
        // geladenes Projekt schreibt sich wieder genauso
        let q = inh.projekt();
        assert_eq!(schreiben(&q, &medien, 3.5, None).unwrap(), text);
    }

    #[test]
    fn fehlerhafte_dateien() {
        assert!(lesen("").is_err());
        assert!(lesen("Hallo Welt").is_err());
        assert!(lesen("VideoEditor-Projekt 99\n").unwrap_err().contains("neueren"));
        let inh = lesen(
            "\u{feff}VideoEditor-Projekt 1\r\nkopf nan\r\nmedium x C:\\a.mp4\r\nmedium 2 C:\\b.mp4\r\n\
             clip id=1 m=2 ein=5 aus=4\r\nclip id=2 m=2 ein=0 aus=4 tempo=99 ton=1,0,0\r\nclip id=3 m=2 ein=0 aus=4 tempo=99\r\n\
             ueber id=4 m=2 ein=0 aus=1 start=-3 spur=9 lage=7,0.5,50,2\r\nzukunft etwas\r\n",
        )
        .unwrap();
        // kopf nan, medium x, clip ein>aus, ton mit 3 Werten
        assert_eq!(inh.uebersprungen, 4);
        assert_eq!(inh.medien, vec![(2, PathBuf::from(r"C:\b.mp4"))]);
        assert_eq!((inh.clips.len(), inh.clips[0].tempo), (1, TEMPO_MAX));
        let u = inh.ueber_clips[0];
        assert_eq!((u.start, u.spur, u.lage.x, u.lage.groesse, u.lage.deckkraft), (0.0, BILDSPUREN_MAX - 1, 1.5, 3.0, 1.0));
    }

    #[test]
    fn medien_fehlen() {
        let mut inh = lesen(
            "VideoEditor-Projekt 1\nmedium 1 C:\\a.mp4\nmedium 2 C:\\fehlt.mp4\n\
             clip id=1 m=1 ein=0 aus=4\nclip id=2 m=2 ein=0 aus=4\nton id=3 m=2 ein=0 aus=4 start=0 spur=0\n",
        )
        .unwrap();
        let neu: HashMap<u32, u32> = [(1, 10)].into();
        assert_eq!(inh.medien_zuordnen(&neu), 2);
        assert_eq!((inh.clips.len(), inh.clips[0].medien_id, inh.ton_clips.len()), (1, 10, 0));
    }

    #[test]
    fn sicher_speichern() {
        let ordner = std::env::temp_dir().join(format!("ve-projekt-test-{}", std::process::id()));
        std::fs::create_dir_all(&ordner).unwrap();
        let p = ordner.join("a.veprojekt");
        speichern(&p, "eins").unwrap();
        speichern(&p, "zwei").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "zwei");
        assert!(!ordner.join("a.veprojekt.tmp").exists());
        std::fs::remove_dir_all(&ordner).unwrap();
    }
}
