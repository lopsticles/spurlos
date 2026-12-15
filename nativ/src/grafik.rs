//! Zeichnen mit den in Windows eingebauten Grafikschnittstellen:
//! Direct3D 11 (Geraet + Swapchain, spaeter Video-Texturen und Shader),
//! Direct2D (Flaechen, Linien) und DirectWrite (Schrift).
//! Gezeichnet wird in DIPs (1/96 Zoll); Direct2D rechnet die DPI selbst um.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::projekt::{TextStil, SCHRIFTEN};

// ---------------------------------------------------------------- Grundtypen

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub const fn neu(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn rechts(&self) -> f32 {
        self.x + self.w
    }
    pub fn unten(&self) -> f32 {
        self.y + self.h
    }
    pub fn enthaelt(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.rechts() && p.1 >= self.y && p.1 < self.unten()
    }
    pub fn innen(&self, d: f32) -> R {
        R::neu(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0))
    }
    pub fn innen_xy(&self, dx: f32, dy: f32) -> R {
        R::neu(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    /// Oberen Streifen abschneiden: (Streifen, Rest)
    pub fn oben_ab(&self, h: f32) -> (R, R) {
        let h = h.min(self.h);
        (R::neu(self.x, self.y, self.w, h), R::neu(self.x, self.y + h, self.w, self.h - h))
    }
    pub fn unten_ab(&self, h: f32) -> (R, R) {
        let h = h.min(self.h);
        (R::neu(self.x, self.unten() - h, self.w, h), R::neu(self.x, self.y, self.w, self.h - h))
    }
    pub fn links_ab(&self, w: f32) -> (R, R) {
        let w = w.min(self.w);
        (R::neu(self.x, self.y, w, self.h), R::neu(self.x + w, self.y, self.w - w, self.h))
    }
    pub fn rechts_ab(&self, w: f32) -> (R, R) {
        let w = w.min(self.w);
        (R::neu(self.rechts() - w, self.y, w, self.h), R::neu(self.x, self.y, self.w - w, self.h))
    }
    /// Groesstes Rechteck mit Seitenverhaeltnis `v` (Breite/Hoehe), mittig.
    pub fn einpassen(&self, v: f32) -> R {
        if v <= 0.0 || self.w <= 0.0 || self.h <= 0.0 {
            return *self;
        }
        let (w, h) = if self.w / self.h > v { (self.h * v, self.h) } else { (self.w, self.w / v) };
        R::neu(self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0, w, h)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.rechts(), bottom: self.unten() }
    }
}

/// Farbe als 0xRRGGBB
#[derive(Clone, Copy, PartialEq)]
pub struct Farbe(pub u32, pub f32);

impl Farbe {
    pub const fn hex(c: u32) -> Farbe {
        Farbe(c, 1.0)
    }
    pub const fn alpha(self, a: f32) -> Farbe {
        Farbe(self.0, a)
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: ((self.0 >> 16) & 0xff) as f32 / 255.0,
            g: ((self.0 >> 8) & 0xff) as f32 / 255.0,
            b: (self.0 & 0xff) as f32 / 255.0,
            a: self.1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Schrift {
    Ui,
    Mono,
    /// Segoe Fluent Icons (in Windows 11 eingebaut)
    Symbol,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ausrichtung {
    Links,
    Mitte,
    Rechts,
}

#[derive(Clone, Copy)]
pub struct Stil {
    pub groesse: f32,
    pub fett: bool,
    pub schrift: Schrift,
    pub ausrichtung: Ausrichtung,
    /// Mehrzeilig umbrechen (sonst eine Zeile mit "…")
    pub umbruch: bool,
}

impl Stil {
    pub const fn ui(groesse: f32) -> Stil {
        Stil { groesse, fett: false, schrift: Schrift::Ui, ausrichtung: Ausrichtung::Links, umbruch: false }
    }
    pub const fn mono(groesse: f32) -> Stil {
        Stil { groesse, fett: false, schrift: Schrift::Mono, ausrichtung: Ausrichtung::Links, umbruch: false }
    }
    pub const fn symbol(groesse: f32) -> Stil {
        Stil { groesse, fett: false, schrift: Schrift::Symbol, ausrichtung: Ausrichtung::Mitte, umbruch: false }
    }
    pub const fn fett(mut self) -> Stil {
        self.fett = true;
        self
    }
    pub const fn mitte(mut self) -> Stil {
        self.ausrichtung = Ausrichtung::Mitte;
        self
    }
    pub const fn rechts(mut self) -> Stil {
        self.ausrichtung = Ausrichtung::Rechts;
        self
    }
    pub const fn umbrechen(mut self) -> Stil {
        self.umbruch = true;
        self
    }
}

struct Format {
    format: IDWriteTextFormat,
    auslassung: IDWriteInlineObject,
}

// ---------------------------------------------------------------- Grafik

pub struct Grafik {
    _d3d: ID3D11Device,
    video: RefCell<Option<crate::video::VideoAnzeige>>,
    /// Filmstreifen-Bilder auf der GPU (nur Speicher, keine Datei)
    bitmaps: RefCell<HashMap<(u32, usize), ID2D1Bitmap1>>,
    bildrate: f64,
    swap: IDXGISwapChain1,
    ctx: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    pinsel: ID2D1SolidColorBrush,
    formate: RefCell<HashMap<(u32, bool, Schrift), Format>>,
    /// Gerenderte Texte der Vorschau (Stufe 6), nur auf der GPU
    texte: RefCell<HashMap<u64, TextBild>>,
    dpi: f32,
    ziel_gesetzt: bool,
}

impl Grafik {
    pub fn neu(hwnd: HWND, dpi: f32) -> Result<Grafik> {
        unsafe {
            let mut d3d = None;
            // BGRA-Unterstuetzung ist fuer Direct2D noetig. Video-Unterstuetzung fuer d3d11va (N2).
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                flags,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            let d3d: ID3D11Device = d3d.unwrap();
            let dxgi_geraet: IDXGIDevice = d3d.cast()?;
            let fabrik: IDXGIFactory2 = dxgi_geraet.GetAdapter()?.GetParent()?;

            let beschr = DXGI_SWAP_CHAIN_DESC1 {
                Width: 0,
                Height: 0,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
                Stereo: false.into(),
            };
            let swap = fabrik.CreateSwapChainForHwnd(&d3d, hwnd, &beschr, None, None)?;
            let _ = fabrik.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            let d2d_fabrik: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_geraet = d2d_fabrik.CreateDevice(&dxgi_geraet)?;
            let ctx = d2d_geraet.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let pinsel = ctx.CreateSolidColorBrush(&Farbe::hex(0xffffff).d2d(), None)?;

            let mut g = Grafik {
                video: RefCell::new(crate::video::VideoAnzeige::neu(&d3d).map_err(|e| eprintln!("VideoEditor: Videoanzeige: {e}")).ok()),
                bildrate: bildschirm_hz(),
                bitmaps: RefCell::new(HashMap::new()),
                _d3d: d3d,
                swap,
                ctx,
                dwrite,
                pinsel,
                formate: RefCell::new(HashMap::new()),
                texte: RefCell::new(HashMap::new()),
                dpi,
                ziel_gesetzt: false,
            };
            g.ziel_setzen()?;
            Ok(g)
        }
    }

    fn ziel_setzen(&mut self) -> Result<()> {
        unsafe {
            let flaeche: IDXGISurface = self.swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: self.dpi,
                dpiY: self.dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let bild = self.ctx.CreateBitmapFromDxgiSurface(&flaeche, Some(&props))?;
            self.ctx.SetTarget(&bild);
            self.ctx.SetDpi(self.dpi, self.dpi);
            self.ziel_gesetzt = true;
        }
        Ok(())
    }

    /// Nach WM_SIZE / WM_DPICHANGED
    pub fn groesse_aendern(&mut self, breite: u32, hoehe: u32, dpi: f32) -> Result<()> {
        if breite == 0 || hoehe == 0 {
            return Ok(());
        }
        self.dpi = dpi;
        unsafe {
            self.ctx.SetTarget(None);
            self.ziel_gesetzt = false;
            self.swap.ResizeBuffers(0, breite, hoehe, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.ziel_setzen()
    }

    pub fn beginnen(&self, hintergrund: Farbe) {
        unsafe {
            self.ctx.BeginDraw();
            self.ctx.SetTransform(&Matrix3x2::identity());
            self.ctx.Clear(Some(&hintergrund.d2d()));
        }
    }

    /// Ende des Bildes. Fehler = Geraet verloren (Treiber-Neustart) -> neu anlegen.
    pub fn zeigen(&self) -> Result<()> {
        unsafe {
            self.ctx.EndDraw(None, None)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    pub fn bereit(&self) -> bool {
        self.ziel_gesetzt
    }

    fn pinsel(&self, f: Farbe) -> &ID2D1SolidColorBrush {
        unsafe { self.pinsel.SetColor(&f.d2d()) };
        &self.pinsel
    }

    pub fn flaeche(&self, r: R, f: Farbe) {
        unsafe { self.ctx.FillRectangle(&r.d2d(), self.pinsel(f)) }
    }

    pub fn rund(&self, r: R, radius: f32, f: Farbe) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.ctx.FillRoundedRectangle(&rr, self.pinsel(f)) }
    }

    pub fn rund_rahmen(&self, r: R, radius: f32, f: Farbe, dicke: f32) {
        let r = r.innen(dicke / 2.0);
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.ctx.DrawRoundedRectangle(&rr, self.pinsel(f), dicke, None) }
    }

    pub fn linie(&self, a: (f32, f32), b: (f32, f32), f: Farbe, dicke: f32) {
        unsafe {
            self.ctx.DrawLine(Vector2 { X: a.0, Y: a.1 }, Vector2 { X: b.0, Y: b.1 }, self.pinsel(f), dicke, None)
        }
    }

    pub fn clip(&self, r: R) {
        unsafe { self.ctx.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }

    pub fn clip_ende(&self) {
        unsafe { self.ctx.PopAxisAlignedClip() }
    }

    fn mit_format<T>(&self, stil: Stil, f: impl FnOnce(&Format) -> T) -> T {
        let schluessel = ((stil.groesse * 10.0) as u32, stil.fett, stil.schrift);
        let mut formate = self.formate.borrow_mut();
        if !formate.contains_key(&schluessel) {
            let familie = match stil.schrift {
                Schrift::Ui => "Segoe UI",
                Schrift::Mono => "Consolas",
                Schrift::Symbol => "Segoe Fluent Icons",
            };
            unsafe {
                let format = self
                    .dwrite
                    .CreateTextFormat(
                        &HSTRING::from(familie),
                        None,
                        if stil.fett { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        stil.groesse,
                        &HSTRING::from("de-de"),
                    )
                    .expect("Schrift");
                let auslassung = self.dwrite.CreateEllipsisTrimmingSign(&format).expect("Auslassung");
                formate.insert(schluessel, Format { format, auslassung });
            }
        }
        let fm = &formate[&schluessel];
        unsafe {
            let _ = fm.format.SetTextAlignment(match stil.ausrichtung {
                Ausrichtung::Links => DWRITE_TEXT_ALIGNMENT_LEADING,
                Ausrichtung::Mitte => DWRITE_TEXT_ALIGNMENT_CENTER,
                Ausrichtung::Rechts => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            if stil.umbruch {
                let _ = fm.format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                let _ = fm.format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK);
                let keins = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_NONE, delimiter: 0, delimiterCount: 0 };
                let _ = fm.format.SetTrimming(&keins, None);
            } else {
                let _ = fm.format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fm.format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let kuerzen = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = fm.format.SetTrimming(&kuerzen, &fm.auslassung);
            }
        }
        f(fm)
    }

    /// Text in `r`; einzeilig senkrecht mittig und mit "…" gekuerzt.
    pub fn text(&self, s: &str, r: R, stil: Stil, f: Farbe) {
        if s.is_empty() || r.w <= 0.0 {
            return;
        }
        let w: Vec<u16> = s.encode_utf16().collect();
        self.mit_format(stil, |fm| unsafe {
            self.ctx.DrawText(
                &w,
                &fm.format,
                &r.d2d(),
                self.pinsel(f),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        })
    }

    /// Breite (und bei Umbruch Hoehe) des Textes in DIPs.
    pub fn mass(&self, s: &str, stil: Stil, max_breite: f32) -> (f32, f32) {
        let w: Vec<u16> = s.encode_utf16().collect();
        let stil = Stil { ausrichtung: Ausrichtung::Links, ..stil };
        self.mit_format(stil, |fm| unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&w, &fm.format, max_breite, 100000.0) else {
                return (0.0, 0.0);
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            (m.widthIncludingTrailingWhitespace, m.height)
        })
    }

    #[allow(dead_code)]
    pub fn dpi(&self) -> f32 {
        self.dpi
    }

    // ------------------------------------------------------------ Video

    /// Neues Videobild in Ebene `e` hochladen (vor `beginnen` aufrufen; 0 = Hauptspur,
    /// 1.. = Bild-in-Bild). false = das Bild liess sich nicht anzeigen
    pub fn video_hochladen(&self, e: usize, b: &crate::ff::Bild, drehung: i32, einst: &crate::projekt::BildEinst) -> bool {
        match self.video.borrow_mut().as_mut() {
            Some(v) => match v.hochladen(e, &self.ctx, b, drehung, einst) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("VideoEditor: Bild anzeigen: {e}");
                    false
                }
            },
            None => false,
        }
    }

    /// Letztes Bild der Hauptspur in `r` zeichnen. false = keins da.
    pub fn video_zeichnen(&self, r: R) -> bool {
        self.ebene_zeichnen(0, r, 1.0)
    }

    /// Letztes Bild der Ebene `e` in `r` zeichnen, mit Deckkraft. false = keins da.
    pub fn ebene_zeichnen(&self, e: usize, r: R, deckkraft: f32) -> bool {
        match self.video.borrow().as_ref() {
            Some(v) => v.zeichnen(e, &self.ctx, r.d2d(), deckkraft),
            None => false,
        }
    }

    pub fn video_verhaeltnis(&self) -> Option<f32> {
        self.ebene_verhaeltnis(0)
    }

    pub fn ebene_verhaeltnis(&self, e: usize) -> Option<f32> {
        self.video.borrow().as_ref().and_then(|v| v.verhaeltnis(e))
    }

    pub fn video_leeren(&self) {
        if let Some(v) = self.video.borrow_mut().as_mut() {
            v.leeren();
        }
    }

    pub fn video_verfuegbar(&self) -> bool {
        self.video.borrow().is_some()
    }

    /// BGRA-Bild aus dem RAM zeichnen (Filmstreifen). Die GPU-Kopie wird unter
    /// `schluessel` gemerkt; `vergessen` gibt sie wieder frei.
    pub fn bgra_zeichnen(&self, schluessel: (u32, usize), breite: u32, hoehe: u32, daten: &[u8], ziel: R) {
        let mut cache = self.bitmaps.borrow_mut();
        if !cache.contains_key(&schluessel) {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let groesse = D2D_SIZE_U { width: breite, height: hoehe };
            match unsafe { self.ctx.CreateBitmap(groesse, Some(daten.as_ptr() as *const _), breite * 4, &props) } {
                Ok(b) => {
                    cache.insert(schluessel, b);
                }
                Err(_) => return,
            }
        }
        unsafe {
            self.ctx.DrawBitmap(&cache[&schluessel], Some(&ziel.d2d()), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
    }

    /// Gemerkte Bilder eines Mediums freigeben
    pub fn bgra_vergessen(&self, id: u32) {
        self.bitmaps.borrow_mut().retain(|k, _| k.0 != id);
    }

    /// Bildwiederholrate des Bildschirms (Hz)
    pub fn bildrate(&self) -> f64 {
        self.bildrate
    }

    // ------------------------------------------------------------ Texte (Stufe 6)

    /// Text in ein eigenes Bild rendern, fuer ein Projektbild von `bw` × `bh` Pixeln.
    /// Vorschau und Export benutzen genau diese Funktion, damit der Text gleich aussieht.
    /// Darf nicht aufgerufen werden, waehrend ein `clip` aktiv ist.
    fn text_rendern(&self, text: &str, stil: &TextStil, bw: u32, bh: u32) -> Option<TextBild> {
        let w: Vec<u16> = text.encode_utf16().collect();
        if w.is_empty() || bw < 2 || bh < 2 {
            return None;
        }
        let px = (stil.groesse * bh as f32).max(2.0);
        unsafe {
            let format = self
                .dwrite
                .CreateTextFormat(
                    &HSTRING::from(SCHRIFTEN[stil.schrift as usize % SCHRIFTEN.len()]),
                    None,
                    if stil.fett { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
                    if stil.kursiv { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
                    DWRITE_FONT_STRETCH_NORMAL,
                    px,
                    &HSTRING::from("de-de"),
                )
                .ok()?;
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let layout = self.dwrite.CreateTextLayout(&w, &format, 100000.0, 100000.0).ok()?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m).ok()?;
            // Breite = laengste Zeile, darin links/mittig/rechts ausrichten
            let _ = layout.SetMaxWidth(m.widthIncludingTrailingWhitespace.max(1.0));
            let _ = layout.SetTextAlignment(match stil.ausrichtung {
                0 => DWRITE_TEXT_ALIGNMENT_LEADING,
                2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_CENTER,
            });
            let (tw, th) = (m.widthIncludingTrailingWhitespace, m.height);
            let rand = if stil.hintergrund { px * 0.3 } else { px * 0.06 + 2.0 };
            let schatten = (px * 0.05).max(1.0);
            let iw = (tw + 2.0 * rand + schatten).ceil().min(8192.0) as u32;
            let ih = (th + 2.0 * rand + schatten).ceil().min(8192.0) as u32;
            // Mitte des Textkastens (ohne Schatten) liegt auf (x, y)
            let x = (stil.x * bw as f32 - (tw + 2.0 * rand) / 2.0).round() as i32;
            let y = (stil.y * bh as f32 - (th + 2.0 * rand) / 2.0).round() as i32;

            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                colorContext: ManuallyDrop::new(None),
            };
            let bild = self.ctx.CreateBitmap(D2D_SIZE_U { width: iw, height: ih }, None, 0, &props).ok()?;

            // Zustand sichern, ins eigene Bild zeichnen, Zustand zurueck
            let altes_ziel = self.ctx.GetTarget().ok();
            let (mut dx, mut dy) = (0.0, 0.0);
            self.ctx.GetDpi(&mut dx, &mut dy);
            let mut trafo = Matrix3x2::default();
            self.ctx.GetTransform(&mut trafo);
            self.ctx.SetTarget(&bild);
            self.ctx.SetDpi(96.0, 96.0);
            self.ctx.SetTransform(&Matrix3x2::identity());
            self.ctx.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            if stil.hintergrund {
                let r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: 0.0, top: 0.0, right: tw + 2.0 * rand, bottom: th + 2.0 * rand },
                    radiusX: px * 0.15,
                    radiusY: px * 0.15,
                };
                self.ctx.FillRoundedRectangle(&r, self.pinsel(Farbe(stil.hg_farbe, stil.hg_deckkraft)));
            }
            let ursprung = Vector2 { X: rand - m.left, Y: rand - m.top };
            if stil.schatten {
                let s = Vector2 { X: ursprung.X + schatten, Y: ursprung.Y + schatten };
                self.ctx.DrawTextLayout(s, &layout, self.pinsel(Farbe(0x000000, 0.6)), D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            self.ctx.DrawTextLayout(ursprung, &layout, self.pinsel(Farbe(stil.farbe, 1.0)), D2D1_DRAW_TEXT_OPTIONS_NONE);
            self.ctx.SetTarget(altes_ziel.as_ref());
            self.ctx.SetDpi(dx, dy);
            self.ctx.SetTransform(&trafo);
            Some(TextBild { bild, x, y, w: iw, h: ih })
        }
    }

    /// Text in der Vorschau zeichnen: `f` = Projektbild in DIPs, das Projektbild ist
    /// `bw` × `bh` Pixel gross (Export-Aufloesung). Gerendert wird in der Bildschirm-
    /// aufloesung der Vorschau und gemerkt, solange sich nichts aendert.
    /// Liefert den Kasten des Textes (DIPs) fuer Auswahl und Ziehen.
    pub fn text_zeichnen(&self, text: &str, stil: &TextStil, f: R, deckkraft: f32) -> Option<R> {
        let skala = self.dpi / 96.0;
        let (pw, ph) = ((f.w * skala).round().max(2.0) as u32, (f.h * skala).round().max(2.0) as u32);
        let schluessel = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut h);
            format!("{stil:?}").hash(&mut h);
            (pw, ph).hash(&mut h);
            h.finish()
        };
        if !self.texte.borrow().contains_key(&schluessel) {
            let tb = self.text_rendern(text, stil, pw, ph)?;
            let mut t = self.texte.borrow_mut();
            if t.len() > 48 {
                t.clear();
            }
            t.insert(schluessel, tb);
        }
        let t = self.texte.borrow();
        let tb = &t[&schluessel];
        let ziel = R::neu(f.x + tb.x as f32 / skala, f.y + tb.y as f32 / skala, tb.w as f32 / skala, tb.h as f32 / skala);
        if deckkraft > 0.001 {
            unsafe {
                self.ctx.DrawBitmap(&tb.bild, Some(&ziel.d2d()), deckkraft.min(1.0), D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            }
        }
        Some(ziel)
    }

    /// Text fuer den Export rendern: BGRA mit geradem (nicht vormultipliziertem) Alpha,
    /// Lage (x, y) und Groesse in Pixeln des Ausgabebildes. Nur im RAM.
    pub fn text_pixel(&self, text: &str, stil: &TextStil, bw: u32, bh: u32) -> Option<(Vec<u8>, i32, i32, u32, u32)> {
        let tb = self.text_rendern(text, stil, bw, bh)?;
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let lesbar = self.ctx.CreateBitmap(D2D_SIZE_U { width: tb.w, height: tb.h }, None, 0, &props).ok()?;
            let _ = self.ctx.Flush(None, None);
            lesbar.CopyFromBitmap(None, &tb.bild, None).ok()?;
            let karte = lesbar.Map(D2D1_MAP_OPTIONS_READ).ok()?;
            let zeile = tb.w as usize * 4;
            let mut daten = vec![0u8; zeile * tb.h as usize];
            for y in 0..tb.h as usize {
                let quelle = std::slice::from_raw_parts(karte.bits.add(y * karte.pitch as usize), zeile);
                daten[y * zeile..(y + 1) * zeile].copy_from_slice(quelle);
            }
            let _ = lesbar.Unmap();
            // vormultipliziert -> gerade (ffmpeg overlay erwartet gerades Alpha)
            for p in daten.chunks_exact_mut(4) {
                let a = p[3] as u32;
                if a > 0 && a < 255 {
                    for c in &mut p[..3] {
                        *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
            Some((daten, tb.x, tb.y, tb.w, tb.h))
        }
    }
}

/// Gerenderter Text: Bild (vormultipliziert) und Lage im Projektbild in Pixeln
struct TextBild {
    bild: ID2D1Bitmap1,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

fn bildschirm_hz() -> f64 {
    use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    let mut t = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    unsafe {
        if DwmGetCompositionTimingInfo(HWND::default(), &mut t).is_ok() && t.rateRefresh.uiDenominator > 0 {
            let hz = t.rateRefresh.uiNumerator as f64 / t.rateRefresh.uiDenominator as f64;
            if hz > 20.0 {
                return hz;
            }
        }
    }
    60.0
}

