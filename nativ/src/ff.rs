//! Anbindung an die eigene FFmpeg-Bruecke (bruecke/ffbruecke.c).
//! Die Strukturen hier muessen 1:1 zu bruecke/ffbruecke.h passen.

use std::ffi::{c_char, c_int, CStr, CString};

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
