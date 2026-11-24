//! Vorschaubilder fuer die Timeline - ausschliesslich im RAM, bei jedem
//! Programmstart neu berechnet. Ein Faden mit niedriger Prioritaet arbeitet die
//! Medien nacheinander ab (nur Schluesselbilder, Software-Dekoder).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::dekoder::{sperren, Weck};
use crate::ff::Vorschau;
use crate::medien::{Art, MedienInfo};

/// Hoehe eines Vorschaubilds in Pixeln (doppelt so scharf wie die Spur hoch ist)
pub const BILD_HOEHE: u32 = 112;

pub struct Streifen {
    /// Groesse eines Bildes in Pixeln (nach Drehung)
    pub breite: u32,
    pub hoehe: u32,
    pub dauer: f64,
    /// BGRA, `breite` x `hoehe`; None = noch nicht fertig
    pub bilder: Vec<Option<Arc<Vec<u8>>>>,
}

struct Auftrag {
    id: u32,
    pfad: PathBuf,
    dauer: f64,
    drehung: i32,
    /// Quellgroesse (vor der Drehung)
    breite: u32,
    hoehe: u32,
    n: usize,
}

pub struct Filmstreifen {
    daten: Arc<Mutex<HashMap<u32, Streifen>>>,
    auftraege: Sender<Auftrag>,
}

impl Filmstreifen {
    pub fn neu(weck: Weck) -> Filmstreifen {
        let daten = Arc::new(Mutex::new(HashMap::new()));
        let (auftraege, empfang) = channel();
        let d = daten.clone();
        let _ = std::thread::Builder::new().name("filmstreifen".into()).spawn(move || arbeiten(empfang, d, weck));
        Filmstreifen { daten, auftraege }
    }

    /// Streifen fuer ein Medium berechnen lassen (einmal je Medium)
    pub fn anfordern(&self, m: &MedienInfo) {
        let Some(v) = &m.video else { return };
        let mut d = sperren(&self.daten);
        if d.contains_key(&m.id) {
            return;
        }
        let verh = v.anzeige_breite as f64 / v.anzeige_hoehe.max(1) as f64;
        let breite = ((BILD_HOEHE as f64 * verh).round() as u32).clamp(32, 400) & !1;
        let n = if m.art == Art::Bild { 1 } else { ((m.dauer / 3.0).ceil() as usize).clamp(1, 40) };
        d.insert(m.id, Streifen { breite, hoehe: BILD_HOEHE, dauer: m.dauer, bilder: vec![None; n] });
        let quer = v.drehung.abs() == 90;
        let _ = self.auftraege.send(Auftrag {
            id: m.id,
            pfad: m.pfad.clone(),
            dauer: m.dauer,
            drehung: v.drehung,
            breite: if quer { BILD_HOEHE } else { breite },
            hoehe: if quer { breite } else { BILD_HOEHE },
            n,
        });
    }

    pub fn entfernen(&self, id: u32) {
        sperren(&self.daten).remove(&id);
    }

    /// Groesse eines Bildes (Pixel) und naechstes vorhandenes Bild fuer Quellzeit t
    pub fn bild(&self, id: u32, t: f64) -> Option<(u32, u32, usize, Arc<Vec<u8>>)> {
        let d = sperren(&self.daten);
        let s = d.get(&id)?;
        let n = s.bilder.len();
        let i = ((t / s.dauer.max(1e-3)) * n as f64).floor().clamp(0.0, (n - 1) as f64) as usize;
        // noch nicht fertig: naechstgelegenes nehmen
        (0..n).flat_map(|a| [i.checked_sub(a), Some(i + a)]).flatten().filter(|&j| j < n).find_map(|j| {
            s.bilder[j].as_ref().map(|b| (s.breite, s.hoehe, j, b.clone()))
        })
    }

    /// Seitenverhaeltnis der Bilder (fuer die Kachelbreite)
    pub fn verhaeltnis(&self, id: u32) -> Option<f32> {
        sperren(&self.daten).get(&id).map(|s| s.breite as f32 / s.hoehe as f32)
    }
}

fn arbeiten(auftraege: Receiver<Auftrag>, daten: Arc<Mutex<HashMap<u32, Streifen>>>, weck: Weck) {
    niedrige_prioritaet();
    while let Ok(a) = auftraege.recv() {
        let Ok(v) = Vorschau::oeffnen(&a.pfad) else { continue };
        for i in 0..a.n {
            if !sperren(&daten).contains_key(&a.id) {
                break; // Medium wurde entfernt
            }
            let t = if a.n == 1 { 0.0 } else { (i as f64 + 0.5) / a.n as f64 * a.dauer };
            let Some(roh) = v.bild(t, a.breite, a.hoehe) else { continue };
            let bild = drehen(&roh, a.breite, a.hoehe, a.drehung);
            if let Some(s) = sperren(&daten).get_mut(&a.id) {
                if let Some(platz) = s.bilder.get_mut(i) {
                    *platz = Some(Arc::new(bild));
                }
            }
            if i % 4 == 3 || i + 1 == a.n {
                weck();
            }
        }
    }
}

/// BGRA-Bild drehen wie die Anzeige (Grad wie in medien.rs: -90 = im Uhrzeigersinn)
fn drehen(q: &[u8], w: u32, h: u32, drehung: i32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    match drehung {
        -90 | 270 | 90 | -270 => {
            // Ziel ist h breit und w hoch
            let mut z = vec![0u8; q.len()];
            for y in 0..h {
                for x in 0..w {
                    let (zx, zy) = if drehung == -90 || drehung == 270 { (h - 1 - y, x) } else { (y, w - 1 - x) };
                    let a = (y * w + x) * 4;
                    let b = (zy * h + zx) * 4;
                    z[b..b + 4].copy_from_slice(&q[a..a + 4]);
                }
            }
            z
        }
        180 | -180 => {
            let mut z = q.to_vec();
            z.chunks_exact_mut(4).rev().zip(q.chunks_exact(4)).for_each(|(d, s)| d.copy_from_slice(s));
            z
        }
        _ => q.to_vec(),
    }
}

fn niedrige_prioritaet() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::drehen;

    #[test]
    fn drehen_wie_die_anzeige() {
        // 2x1: links A, rechts B
        let q = [1, 1, 1, 1, 2, 2, 2, 2];
        // im Uhrzeigersinn: oben A, unten B
        assert_eq!(drehen(&q, 2, 1, -90), vec![1, 1, 1, 1, 2, 2, 2, 2]);
        // gegen den Uhrzeigersinn: oben B, unten A
        assert_eq!(drehen(&q, 2, 1, 90), vec![2, 2, 2, 2, 1, 1, 1, 1]);
        assert_eq!(drehen(&q, 2, 1, 180), vec![2, 2, 2, 2, 1, 1, 1, 1]);
    }
}
