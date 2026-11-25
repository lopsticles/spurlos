//! Ton-Wellenform fuer die Timeline - ausschliesslich im RAM, bei jedem
//! Programmstart neu berechnet. Ein Faden mit niedriger Prioritaet dekodiert den
//! Ton jeder Datei einmal (Bildstrom abgeschaltet) und merkt sich je 10 ms den
//! lautesten Wert (0..255). Eine Stunde Ton sind so 360 KB.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::dekoder::{sperren, Weck};
use crate::ff::{Empfangen, Gelesen, Quelle};
use crate::medien::{Art, MedienInfo};

/// Werte je Sekunde
pub const PRO_SEKUNDE: f64 = 100.0;
const FRAMES_JE_WERT: usize = 480; // 48 kHz / 100

type Daten = Arc<Mutex<HashMap<u32, Arc<Vec<u8>>>>>;

pub struct Wellenform {
    daten: Daten,
    auftraege: Sender<(u32, PathBuf)>,
}

impl Wellenform {
    pub fn neu(weck: Weck) -> Wellenform {
        let daten: Daten = Arc::new(Mutex::new(HashMap::new()));
        let (auftraege, empfang) = channel();
        let d = daten.clone();
        let _ = std::thread::Builder::new().name("wellenform".into()).spawn(move || arbeiten(empfang, d, weck));
        Wellenform { daten, auftraege }
    }

    pub fn anfordern(&self, m: &MedienInfo) {
        if m.audio.is_none() || m.art == Art::Bild {
            return;
        }
        let mut d = sperren(&self.daten);
        if d.contains_key(&m.id) {
            return;
        }
        d.insert(m.id, Arc::new(Vec::new()));
        let _ = self.auftraege.send((m.id, m.pfad.clone()));
    }

    pub fn entfernen(&self, id: u32) {
        sperren(&self.daten).remove(&id);
    }

    /// Bisher berechnete Werte (waechst, solange gerechnet wird)
    pub fn werte(&self, id: u32) -> Option<Arc<Vec<u8>>> {
        sperren(&self.daten).get(&id).cloned()
    }
}

fn arbeiten(auftraege: Receiver<(u32, PathBuf)>, daten: Daten, weck: Weck) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    while let Ok((id, pfad)) = auftraege.recv() {
        let Ok((q, info)) = Quelle::oeffnen(&pfad, 0) else { continue };
        if !info.hat_audio {
            continue;
        }
        q.nur_ton();
        let mut werte: Vec<u8> = Vec::new();
        let mut spitze = 0.0f32;
        let mut im_wert = 0usize;
        let mut veroeffentlicht = 0usize;
        let mut ende = false;
        while !ende {
            let paket = match q.lesen() {
                Gelesen::Paket { paket, ton: true, .. } => Some(paket),
                Gelesen::Paket { .. } => continue,
                Gelesen::Ende | Gelesen::Fehler => {
                    ende = true;
                    None
                }
            };
            loop {
                let gesendet = q.audio_senden(paket.as_ref());
                loop {
                    match q.audio_empfangen() {
                        Empfangen::Da(t) => {
                            for paar in t.daten.chunks_exact(2) {
                                spitze = spitze.max(paar[0].abs()).max(paar[1].abs());
                                im_wert += 1;
                                if im_wert == FRAMES_JE_WERT {
                                    werte.push((spitze.min(1.0) * 255.0) as u8);
                                    spitze = 0.0;
                                    im_wert = 0;
                                }
                            }
                        }
                        _ => break,
                    }
                }
                if !matches!(gesendet, Ok(false)) {
                    break;
                }
            }
            // Zwischendurch zeigen (alle ~30 s Ton) und am Ende
            if werte.len() >= veroeffentlicht + 3000 || ende {
                veroeffentlicht = werte.len();
                let mut d = sperren(&daten);
                if !d.contains_key(&id) {
                    break; // Medium wurde entfernt
                }
                d.insert(id, Arc::new(werte.clone()));
                drop(d);
                weck();
            }
        }
    }
}
