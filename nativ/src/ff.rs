//! Anbindung an die eigene FFmpeg-Bruecke (bruecke/ffbruecke.c).
//! Die Strukturen hier muessen 1:1 zu bruecke/ffbruecke.h passen.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

#[repr(C)]
#[derive(Clone, Copy)]
struct VeVideo {
    codec: [c_char; 32],
    profil: [c_char; 48],
    pix_fmt: [c_char; 32],
    breite: i32,
    hoehe: i32,
    drehung: i32,
    bit_tiefe: i32,
    farb_transfer: i32,
    farb_primaer: i32,
    farb_matrix: i32,
    farb_bereich: i32,
    fps: f64,
    fps_nominal: f64,
    dauer: f64,
    bitrate: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VeAudio {
    codec: [c_char; 32],
    kanaele: i32,
    abtastrate: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VeInfo {
    container: [c_char; 64],
    dauer: f64,
    bitrate_gesamt: i64,
    video_index: i32,
    audio_index: i32,
    video: VeVideo,
    audio: VeAudio,
}

extern "C" {
    fn ve_init();
    fn ve_versionen(ziel: *mut c_char, groesse: c_int);
    fn ve_analysieren(pfad: *const c_char, info: *mut VeInfo, fehler: *mut c_char, groesse: c_int) -> c_int;
}

const TRC_PQ: i32 = 16;
const TRC_HLG: i32 = 18;

pub fn init() {
    unsafe { ve_init() }
}

pub fn versionen() -> String {
    let mut puffer = [0 as c_char; 128];
    unsafe { ve_versionen(puffer.as_mut_ptr(), puffer.len() as c_int) };
    text(&puffer)
}

fn text(feld: &[c_char]) -> String {
    // Die Bruecke schliesst jedes Feld mit 0 ab (snprintf).
    unsafe { CStr::from_ptr(feld.as_ptr()) }.to_string_lossy().into_owned()
}

/// Rohdaten der Analyse – Auswertung (VFR, HDR, Art) in `medien.rs`.
pub struct Roh {
    pub container: String,
    pub dauer: f64,
    pub video: Option<RohVideo>,
    pub audio: Option<RohAudio>,
}

pub struct RohVideo {
    pub codec: String,
    pub profil: String,
    pub pix_fmt: String,
    pub breite: u32,
    pub hoehe: u32,
    pub drehung: i32,
    pub bit_tiefe: u32,
    pub hdr: Option<&'static str>,
    pub bt2020: bool,
    /// Datei sagt nicht, welche Farbmatrix (BT.601/709) sie benutzt
    pub matrix_unbekannt: bool,
    pub fps: f64,
    pub fps_nominal: f64,
    pub dauer: f64,
    pub bitrate: Option<u64>,
}

pub struct RohAudio {
    pub codec: String,
    pub kanaele: u32,
    pub abtastrate: u32,
}

pub fn analysieren(pfad: &std::path::Path) -> Result<Roh, String> {
    let pfad_c = CString::new(pfad.to_string_lossy().as_bytes())
        .map_err(|_| "ungültiger Dateiname".to_string())?;
    let mut info = std::mem::MaybeUninit::<VeInfo>::zeroed();
    let mut fehler = [0 as c_char; 256];
    let rc = unsafe {
        ve_analysieren(pfad_c.as_ptr(), info.as_mut_ptr(), fehler.as_mut_ptr(), fehler.len() as c_int)
    };
    if rc < 0 {
        return Err(format!("keine lesbare Mediendatei ({})", text(&fehler)));
    }
    let i = unsafe { info.assume_init() };

    let video = (i.video_index >= 0).then(|| {
        let v = &i.video;
        RohVideo {
            codec: text(&v.codec),
            profil: text(&v.profil),
            pix_fmt: text(&v.pix_fmt),
            breite: v.breite.max(0) as u32,
            hoehe: v.hoehe.max(0) as u32,
            drehung: v.drehung,
            bit_tiefe: v.bit_tiefe.max(0) as u32,
            hdr: match v.farb_transfer {
                TRC_PQ => Some("HDR10/PQ"),
                TRC_HLG => Some("HLG"),
                _ => None,
            },
            bt2020: v.farb_primaer == 9,
            matrix_unbekannt: v.farb_matrix == 2,
            fps: v.fps,
            fps_nominal: v.fps_nominal,
            dauer: v.dauer,
            bitrate: (v.bitrate > 0).then_some(v.bitrate as u64),
        }
    });
    let audio = (i.audio_index >= 0).then(|| RohAudio {
        codec: text(&i.audio.codec),
        kanaele: i.audio.kanaele.max(0) as u32,
        abtastrate: i.audio.abtastrate.max(0) as u32,
    });
    Ok(Roh { container: text(&i.container), dauer: i.dauer, video, audio })
}

// ================================================================ Wiedergabe (N2)
//
// Duenne Huellen um die Wiedergabe-Funktionen der Bruecke. Welche Funktion
// von welchem Faden aufgerufen werden darf, steht in bruecke/ffbruecke.h;
// `player.rs` haelt sich daran (Leser / Bild-Dekoder / Ton-Dekoder).



#[repr(C)]
struct VeQuellInfo {
    hat_video: i32,
    hat_audio: i32,
    hw_moeglich: i32,
    _rest: i32,
    dauer: f64,
    bild_dauer: f64,
    decoder: [c_char; 32],
}

/// Ein dekodiertes Bild (NV12 oder P010) im RAM. Gibt sich beim Fallenlassen frei.
#[repr(C)]
pub struct VeBild {
    pub format: i32,
    pub breite: i32,
    pub hoehe: i32,
    pub hw: i32,
    pub ebene: [*const u8; 2],
    pub zeile: [i32; 2],
    pub pts: f64,
    pub dauer: f64,
    pub matrix: i32,
    pub bereich: i32,
    pub transfer: i32,
    pub primaer: i32,
    intern: *mut c_void,
    /// Alpha-Ebene (8 Bit, volle Aufloesung) oder null
    pub alpha: *const u8,
    pub alpha_zeile: i32,
    intern_alpha: *mut c_void,
}

#[repr(C)]
struct VeTon {
    daten: *mut f32,
    frames: i32,
    _rest: i32,
    pts: f64,
}

enum VeQuelleRoh {}

extern "C" {
    fn ve_quelle_oeffnen(pfad: *const c_char, hw: c_int, info: *mut VeQuellInfo, fehler: *mut c_char, n: c_int) -> *mut VeQuelleRoh;
    fn ve_quelle_schliessen(q: *mut VeQuelleRoh);
    fn ve_paket_lesen(q: *mut VeQuelleRoh, paket: *mut *mut c_void, art: *mut c_int, groesse: *mut c_int) -> c_int;
    fn ve_paket_frei(p: *mut c_void);
    fn ve_suchen(q: *mut VeQuelleRoh, sek: f64) -> c_int;
    fn ve_video_senden(q: *mut VeQuelleRoh, p: *mut c_void) -> c_int;
    fn ve_video_empfangen(q: *mut VeQuelleRoh, b: *mut *mut VeBild, verwerfen_bis: f64) -> c_int;
    fn ve_video_zuruecksetzen(q: *mut VeQuelleRoh);
    fn ve_bild_frei(b: *mut VeBild);
    fn ve_audio_senden(q: *mut VeQuelleRoh, p: *mut c_void) -> c_int;
    fn ve_audio_empfangen(q: *mut VeQuelleRoh, t: *mut *mut VeTon) -> c_int;
    fn ve_audio_zuruecksetzen(q: *mut VeQuelleRoh);
    fn ve_ton_frei(t: *mut VeTon);
    fn ve_quelle_nur_ton(q: *mut VeQuelleRoh);
    fn ve_quelle_nur_bild(q: *mut VeQuelleRoh);
}

/// Zeit unbekannt (Bruecke liefert dann -1e9)
pub const KEINE_ZEIT: f64 = -1e8;

pub struct QuellInfo {
    pub hat_video: bool,
    pub hat_audio: bool,
    /// 0 Software, 1 d3d11va, 2 d3d12va
    pub hw: i32,
    #[allow(dead_code)]
    pub dauer: f64,
    pub bild_dauer: f64,
    pub decoder: String,
}

/// Geoeffnete Datei. Wird von drei Faeden gleichzeitig benutzt – jeder nur
/// mit seiner Funktionsgruppe (die Bruecke trennt die Zustaende).
pub struct Quelle(*mut VeQuelleRoh);
unsafe impl Send for Quelle {}
unsafe impl Sync for Quelle {}

impl Drop for Quelle {
    fn drop(&mut self) {
        unsafe { ve_quelle_schliessen(self.0) }
    }
}

pub struct Paket(*mut c_void);
unsafe impl Send for Paket {}
impl Drop for Paket {
    fn drop(&mut self) {
        unsafe { ve_paket_frei(self.0) }
    }
}

pub struct Bild(*mut VeBild);
unsafe impl Send for Bild {}
impl Drop for Bild {
    fn drop(&mut self) {
        unsafe { ve_bild_frei(self.0) }
    }
}
impl std::ops::Deref for Bild {
    type Target = VeBild;
    fn deref(&self) -> &VeBild {
        unsafe { &*self.0 }
    }
}
impl Bild {
    /// Ebene `i` als Bytes (Zeilen * Zeilenlaenge)
    pub fn ebene(&self, i: usize) -> &[u8] {
        let h = if i == 0 { self.hoehe } else { (self.hoehe + 1) / 2 };
        unsafe { std::slice::from_raw_parts(self.ebene[i], (self.zeile[i].max(0) * h.max(0)) as usize) }
    }
    /// Alpha-Ebene, falls die Quelle Transparenz hat
    pub fn alpha(&self) -> Option<&[u8]> {
        if self.alpha.is_null() || self.alpha_zeile <= 0 {
            return None;
        }
        unsafe { Some(std::slice::from_raw_parts(self.alpha, (self.alpha_zeile * self.hoehe.max(0)) as usize)) }
    }
}

pub enum Gelesen {
    Paket { paket: Paket, ton: bool, groesse: usize },
    Ende,
    Fehler,
}

pub enum Empfangen<T> {
    Da(T),
    Mehr,
    /// Bild vor dem Suchziel, nicht geholt
    Weg,
    Ende,
    Fehler(i32),
}

pub struct Ton {
    pub pts: f64,
    /// 48 kHz Stereo verschraenkt
    pub daten: Vec<f32>,
}

impl Quelle {
    /// `hw`: hoechste erlaubte GPU-Stufe (2 = D3D12, 1 = D3D11, 0 = nur Software)
    pub fn oeffnen(pfad: &std::path::Path, hw: i32) -> Result<(Quelle, QuellInfo), String> {
        let pfad_c = CString::new(pfad.to_string_lossy().as_bytes()).map_err(|_| "ungültiger Dateiname".to_string())?;
        let mut info = std::mem::MaybeUninit::<VeQuellInfo>::zeroed();
        let mut fehler = [0 as c_char; 256];
        let q = unsafe { ve_quelle_oeffnen(pfad_c.as_ptr(), hw as c_int, info.as_mut_ptr(), fehler.as_mut_ptr(), fehler.len() as c_int) };
        if q.is_null() {
            return Err(text(&fehler));
        }
        let i = unsafe { info.assume_init() };
        Ok((
            Quelle(q),
            QuellInfo {
                hat_video: i.hat_video != 0,
                hat_audio: i.hat_audio != 0,
                hw: i.hw_moeglich,
                dauer: i.dauer,
                bild_dauer: i.bild_dauer,
                decoder: text(&i.decoder),
            },
        ))
    }

    /// Bildstrom abschalten (nur Ton lesen). Vor dem ersten `lesen` aufrufen.
    pub fn nur_ton(&self) {
        unsafe { ve_quelle_nur_ton(self.0) }
    }

    /// Tonstrom abschalten (nur Bild lesen, Bild-in-Bild). Vor dem ersten `lesen` aufrufen.
    pub fn nur_bild(&self) {
        unsafe { ve_quelle_nur_bild(self.0) }
    }

    // --- Leser-Faden
    pub fn lesen(&self) -> Gelesen {
        let (mut p, mut art, mut n) = (std::ptr::null_mut(), 0, 0);
        match unsafe { ve_paket_lesen(self.0, &mut p, &mut art, &mut n) } {
            0 => Gelesen::Paket { paket: Paket(p), ton: art == 1, groesse: n.max(0) as usize },
            1 => Gelesen::Ende,
            _ => Gelesen::Fehler,
        }
    }
    pub fn suchen(&self, sek: f64) -> bool {
        unsafe { ve_suchen(self.0, sek) >= 0 }
    }

    // --- Bild-Faden. Liefert false, wenn der Dekoder erst Bilder abgeben muss.
    pub fn video_senden(&self, p: Option<&Paket>) -> Result<bool, i32> {
        match unsafe { ve_video_senden(self.0, p.map_or(std::ptr::null_mut(), |p| p.0)) } {
            0 | 2 => Ok(true),
            1 => Ok(false),
            rc => Err(rc),
        }
    }
    /// `verwerfen_bis`: Bilder, die vor dieser Zeit enden, ueberspringen (bildgenaues Suchen)
    pub fn video_empfangen(&self, verwerfen_bis: Option<f64>) -> Empfangen<Bild> {
        let mut b = std::ptr::null_mut();
        match unsafe { ve_video_empfangen(self.0, &mut b, verwerfen_bis.unwrap_or(-1e9)) } {
            0 => Empfangen::Da(Bild(b)),
            1 => Empfangen::Mehr,
            3 => Empfangen::Weg,
            2 => Empfangen::Ende,
            rc => Empfangen::Fehler(rc),
        }
    }
    pub fn video_zuruecksetzen(&self) {
        unsafe { ve_video_zuruecksetzen(self.0) }
    }

    // --- Ton-Faden
    pub fn audio_senden(&self, p: Option<&Paket>) -> Result<bool, i32> {
        match unsafe { ve_audio_senden(self.0, p.map_or(std::ptr::null_mut(), |p| p.0)) } {
            0 | 2 => Ok(true),
            1 => Ok(false),
            rc => Err(rc),
        }
    }
    pub fn audio_empfangen(&self) -> Empfangen<Ton> {
        let mut t = std::ptr::null_mut();
        match unsafe { ve_audio_empfangen(self.0, &mut t) } {
            0 => unsafe {
                let r = &*t;
                let daten = std::slice::from_raw_parts(r.daten, r.frames.max(0) as usize * 2).to_vec();
                let pts = r.pts;
                ve_ton_frei(t);
                Empfangen::Da(Ton { pts, daten })
            },
            1 => Empfangen::Mehr,
            2 => Empfangen::Ende,
            rc => Empfangen::Fehler(rc),
        }
    }
    pub fn audio_zuruecksetzen(&self) {
        unsafe { ve_audio_zuruecksetzen(self.0) }
    }
}

// ================================================================ Vorschaubilder

extern "C" {
    fn ve_vorschau_oeffnen(pfad: *const c_char, fehler: *mut c_char, n: c_int) -> *mut VeQuelleRoh;
    fn ve_vorschau_bild(q: *mut VeQuelleRoh, sek: f64, breite: c_int, hoehe: c_int, bgra: *mut u8) -> c_int;
}

/// Datei fuer Filmstreifen-Bilder (Software, nur Schluesselbilder)
pub struct Vorschau(Quelle);

impl Vorschau {
    pub fn oeffnen(pfad: &std::path::Path) -> Result<Vorschau, String> {
        let pfad_c = CString::new(pfad.to_string_lossy().as_bytes()).map_err(|_| "ungültiger Dateiname".to_string())?;
        let mut fehler = [0 as c_char; 256];
        let q = unsafe { ve_vorschau_oeffnen(pfad_c.as_ptr(), fehler.as_mut_ptr(), fehler.len() as c_int) };
        if q.is_null() {
            return Err(text(&fehler));
        }
        Ok(Vorschau(Quelle(q)))
    }

    /// Schluesselbild an/vor `sek` als BGRA (`breite` x `hoehe`, ohne Drehung)
    pub fn bild(&self, sek: f64, breite: u32, hoehe: u32) -> Option<Vec<u8>> {
        let mut v = vec![0u8; breite as usize * hoehe as usize * 4];
        let rc = unsafe { ve_vorschau_bild((self.0).0, sek, breite as c_int, hoehe as c_int, v.as_mut_ptr()) };
        (rc == 0).then_some(v)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn vorschau_png() {
        let p = std::env::var("VORSCHAU_TEST").unwrap();
        super::init();
        let v = super::Vorschau::oeffnen(std::path::Path::new(&p)).unwrap();
        eprintln!("offen");
        let b = v.bild(0.0, 148, 112);
        eprintln!("bild {:?}", b.map(|b| b.len()));
    }
}

// ---------------------------------------------------------------- Tempo (Stufe 4b)

enum VeTempoRoh {}

extern "C" {
    fn ve_tempo_neu(kette: *const c_char) -> *mut VeTempoRoh;
    fn ve_tempo_rein(t: *mut VeTempoRoh, daten: *const f32, frames: c_int) -> c_int;
    fn ve_tempo_raus(t: *mut VeTempoRoh, ton: *mut *mut VeTon) -> c_int;
    fn ve_tempo_frei(t: *mut VeTempoRoh);
}

/// atempo-Kette fuer ein Tempo - dieselbe fuer Vorschau und Export.
/// Ein atempo-Glied kann 0,5 .. 100; darunter wird mit 0,5 vorgeschaltet.
pub fn atempo_kette(tempo: f64) -> String {
    let mut t = tempo;
    let mut glieder = Vec::new();
    while t < 0.5 - 1e-9 {
        glieder.push("atempo=0.5".to_string());
        t /= 0.5;
    }
    glieder.push(format!("atempo={t:.6}"));
    glieder.join(",")
}

/// Tonstrecker (48 kHz float Stereo). Nur von einem Faden benutzen.
pub struct Tempo(*mut VeTempoRoh);

// Wird nur vom Ton-Dekoder-Faden benutzt, der es auch anlegt
unsafe impl Send for Tempo {}

impl Tempo {
    pub fn neu(tempo: f64) -> Option<Tempo> {
        let k = CString::new(atempo_kette(tempo)).ok()?;
        let t = unsafe { ve_tempo_neu(k.as_ptr()) };
        (!t.is_null()).then_some(Tempo(t))
    }
    /// Stereo-Frames einspeisen (verschraenkt)
    pub fn rein(&mut self, daten: &[f32]) {
        unsafe { ve_tempo_rein(self.0, daten.as_ptr(), (daten.len() / 2) as c_int) };
    }
    /// Ende: den Rest ausgeben lassen
    pub fn ende(&mut self) {
        unsafe { ve_tempo_rein(self.0, std::ptr::null(), 0) };
    }
    /// Fertigen Ton abholen (None = braucht mehr / Ende)
    pub fn raus(&mut self) -> Option<Vec<f32>> {
        let mut t = std::ptr::null_mut();
        match unsafe { ve_tempo_raus(self.0, &mut t) } {
            0 => unsafe {
                let r = &*t;
                let d = std::slice::from_raw_parts(r.daten, r.frames.max(0) as usize * 2).to_vec();
                ve_ton_frei(t);
                Some(d)
            },
            _ => None,
        }
    }
}

impl Drop for Tempo {
    fn drop(&mut self) {
        unsafe { ve_tempo_frei(self.0) }
    }
}
