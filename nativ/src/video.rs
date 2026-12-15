//! Videobild auf die GPU: NV12/P010 aus dem RAM in zwei Texturen (Helligkeit,
//! Farbe), eigener Shader rechnet YUV -> RGB (BT.601/709/2020, 8/10 Bit,
//! begrenzter/voller Bereich), dreht das Bild und bildet HDR (PQ/HLG) einfach
//! auf SDR ab. Ergebnis ist eine RGB-Textur in Anzeigegroesse, die Direct2D
//! skaliert in die Oberflaeche zeichnet.
//!
//! Alles nur im Grafikspeicher; nichts wird geschrieben.

use std::mem::ManuallyDrop;

use windows::core::{s, Interface, Result, PCSTR};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::Fxc::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface;

use crate::ff::VeBild;
use crate::projekt::{BildEinst, HELL_MAX};

const SHADER: &str = r#"
cbuffer P : register(b0) {
    float4 bereich;   // y-Versatz, y-Umfang, c-Versatz, c-Umfang (in Codewerten)
    float4 koeff;     // R = Y + a*Cr; G = Y - b*Cb - c*Cr; B = Y + d*Cb
    float4 sonst;     // Skala (Codewert je 1.0), Drehung (0..3), HDR (0/1 PQ/2 HLG), Spitze (x 100 cd/m2)
    float4 anpass;    // Helligkeit (Anteil des Codebereichs), Kontrast, Saettigung, Mitte (Codewert, 0 = aus)
    float4 ausschn;   // sichtbarer Bereich im gedrehten Bild: x, y, Breite, Hoehe (0..1)
    float4 extra;     // x: Alpha-Ebene vorhanden (0/1)
};
Texture2D<float>  ty : register(t0);
Texture2D<float2> tc : register(t1);
Texture2D<float>  ta : register(t2);
SamplerState abt : register(s0);

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

V vs(uint id : SV_VertexID) {
    V o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = uv;
    return o;
}

float3 pq(float3 e) {   // -> linear, 1.0 = 10000 cd/m2
    const float m1 = 0.1593017578125, m2 = 78.84375;
    const float c1 = 0.8359375, c2 = 18.8515625, c3 = 18.6875;
    float3 p = pow(saturate(e), 1.0 / m2);
    return pow(max(p - c1, 0) / (c2 - c3 * p), 1.0 / m1);
}

float3 hlg(float3 e) {  // -> Szene linear 0..1
    const float a = 0.17883277, b = 0.28466892, c = 0.55991073;
    e = saturate(e);
    float3 lo = e * e / 3.0;
    float3 hi = (exp((e - c) / a) + b) / 12.0;
    return lerp(lo, hi, step(0.5, e));
}

float hable(float x) {
    const float a = 0.15, b = 0.50, c = 0.10, d = 0.20, e = 0.02, f = 0.30;
    return (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
}

float3 bt709_oetf(float3 l) {
    l = saturate(l);
    return lerp(4.5 * l, 1.099 * pow(l, 0.45) - 0.099, step(0.018, l));
}

// Helligkeit/Kontrast/Saettigung auf Codewerten - dieselbe Formel wie der Export:
// lutyuv y=(val-M)*k+M+h*2M, u/v=(val-M)*s+M (M = 128 bzw. 512), geklemmt auf 0 .. 2M-1
void anpassen(inout float y, inout float2 c, float mitte) {
    float voll = 2.0 * mitte;
    y = clamp((y - mitte) * anpass.y + mitte + anpass.x * voll, 0, voll - 1);
    c = clamp((c - mitte) * anpass.z + mitte, 0, voll - 1);
}

float4 ps(V i) : SV_Target {
    float2 u = ausschn.xy + i.uv * ausschn.zw;
    float2 q = u;
    int dreh = (int)sonst.y;
    if (dreh == 1)      q = float2(u.y, 1 - u.x);   // im Uhrzeigersinn (Display-Matrix -90)
    else if (dreh == 2) q = float2(1 - u.y, u.x);   // gegen den Uhrzeigersinn (+90)
    else if (dreh == 3) q = 1 - u;

    int hdr = (int)sonst.z;
    float  yc = ty.Sample(abt, q) * sonst.x;
    float2 cc = tc.Sample(abt, q) * sonst.x;
    // SDR: direkt auf den Codewerten der Quelle (wie der Export vor dem Skalieren)
    if (anpass.w > 0 && hdr == 0) anpassen(yc, cc, anpass.w);
    float  y = (yc - bereich.x) / bereich.y;
    float2 c = (cc - bereich.z) / bereich.w;
    float3 rgb = float3(y + koeff.x * c.y,
                        y - koeff.y * c.x - koeff.z * c.y,
                        y + koeff.w * c.x);

    if (hdr != 0) {
        // Wie der Export (zscale npl=100 + tonemap=hable:desat=0), damit die
        // Vorschau dem fertigen Video entspricht. Linear: 1.0 = 100 cd/m2.
        float3 l;
        if (hdr == 1) {
            l = pq(rgb) * 100.0;
        } else {
            float3 s = hlg(rgb);
            float ys = dot(s, float3(0.2627, 0.6780, 0.0593));
            l = s * pow(max(ys, 1e-6), 0.2) * 10.0;   // OOTF, Spitze 1000 cd/m2
        }
        // BT.2020 -> BT.709
        l = float3(dot(l, float3( 1.6605, -0.5876, -0.0728)),
                   dot(l, float3(-0.1246,  1.1329, -0.0083)),
                   dot(l, float3(-0.0182, -0.1006,  1.1187)));
        l = max(l, 0);
        // Hable auf dem hellsten Kanal, Farbverhaeltnis bleibt
        float m = max(max(l.r, l.g), l.b);
        float k = (m > 1e-6) ? hable(m) / hable(sonst.w) / m : 0;
        rgb = bt709_oetf(l * k);
        if (anpass.w > 0) {
            // Der Export passt HDR erst nach dem Abbilden an: BT.709, 8 Bit, begrenzt
            rgb = saturate(rgb);
            float yl = dot(rgb, float3(0.2126, 0.7152, 0.0722));
            float  y8 = 16 + 219 * yl;
            float2 c8 = float2(128 + 224 * (rgb.b - yl) / 1.8556, 128 + 224 * (rgb.r - yl) / 1.5748);
            anpassen(y8, c8, 128);
            yl = (y8 - 16) / 219;
            float2 cn = (c8 - 128) / 224;
            rgb = float3(yl + 1.5748 * cn.y, yl - 0.1873 * cn.x - 0.4681 * cn.y, yl + 1.8556 * cn.x);
        }
    }
    // vormultipliert (Direct2D legt Bild-in-Bild damit ueber die Hauptspur; auf der
    // Hauptspur wird Transparentes schwarz - wie der Export)
    float a = extra.x > 0.5 ? ta.Sample(abt, q) : 1.0;
    return float4(saturate(rgb) * a, a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Parameter {
    bereich: [f32; 4],
    koeff: [f32; 4],
    sonst: [f32; 4],
    anpass: [f32; 4],
    ausschn: [f32; 4],
    extra: [f32; 4],
}

struct Texturen {
    format: i32,
    breite: u32,
    hoehe: u32,
    y: ID3D11Texture2D,
    c: ID3D11Texture2D,
    /// Alpha-Ebene (nur transparente Quellen)
    a: Option<ID3D11Texture2D>,
    srv: [Option<ID3D11ShaderResourceView>; 3],
}

struct Ziel {
    breite: u32,
    hoehe: u32,
    rtv: ID3D11RenderTargetView,
    bitmap: ID2D1Bitmap1,
}

/// Eine Ebene: eigenes Bild (Hauptspur oder eine Bild-in-Bild-Spur)
#[derive(Default)]
pub struct Ebene {
    tex: Option<Texturen>,
    ziel: Option<Ziel>,
    /// Ein Bild ist da (sonst Platzhalter zeichnen)
    pub hat_bild: bool,
}

/// Ebenen: 0 = Hauptspur, 1.. = Bild-in-Bild-Spuren, die letzte = naechster Clip
/// waehrend eines Uebergangs (Stufe 6c)
pub const EBENEN: usize = 2 + crate::projekt::BILDSPUREN_MAX;

pub struct VideoAnzeige {
    geraet: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    abtaster: ID3D11SamplerState,
    puffer: ID3D11Buffer,
    /// Zuletzt in den Konstantenpuffer geschrieben (gilt fuer alle Ebenen)
    param: Option<Parameter>,
    pub ebenen: Vec<Ebene>,
}

fn uebersetzen(einstieg: PCSTR, ziel: PCSTR) -> Result<Vec<u8>> {
    unsafe {
        let mut code = None;
        let mut fehler = None;
        let r = D3DCompile(
            SHADER.as_ptr() as *const _,
            SHADER.len(),
            s!("video.hlsl"),
            None,
            None,
            einstieg,
            ziel,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut fehler),
        );
        if let Err(e) = r {
            if let Some(f) = fehler {
                let t = std::slice::from_raw_parts(f.GetBufferPointer() as *const u8, f.GetBufferSize());
                eprintln!("VideoEditor: Shader: {}", String::from_utf8_lossy(t));
            }
            return Err(e);
        }
        let code = code.unwrap();
        Ok(std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize()).to_vec())
    }
}

impl VideoAnzeige {
    pub fn neu(geraet: &ID3D11Device) -> Result<VideoAnzeige> {
        unsafe {
            let ctx = geraet.GetImmediateContext()?;
            let vs_code = uebersetzen(s!("vs"), s!("vs_5_0"))?;
            let ps_code = uebersetzen(s!("ps"), s!("ps_5_0"))?;
            let mut vs = None;
            geraet.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            let mut ps = None;
            geraet.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            let mut abtaster = None;
            geraet.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut abtaster),
            )?;
            let mut puffer = None;
            geraet.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Parameter>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut puffer),
            )?;
            Ok(VideoAnzeige {
                geraet: geraet.clone(),
                ctx,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                abtaster: abtaster.unwrap(),
                puffer: puffer.unwrap(),
                param: None,
                ebenen: (0..EBENEN).map(|_| Ebene::default()).collect(),
            })
        }
    }

    fn textur(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
        let mut t = None;
        unsafe {
            self.geraet.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: bind.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut t),
            )?;
        }
        Ok(t.unwrap())
    }

    fn texturen_pruefen(&mut self, e: usize, b: &VeBild) -> Result<()> {
        let (w, h) = (b.breite.max(1) as u32, b.hoehe.max(1) as u32);
        let alpha = !b.alpha.is_null();
        if self.ebenen[e].tex.as_ref().is_some_and(|t| t.format == b.format && t.breite == w && t.hoehe == h && t.a.is_some() == alpha) {
            return Ok(());
        }
        let (fy, fc) = if b.format == 1 {
            (DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM)
        } else {
            (DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM)
        };
        let y = self.textur(w, h, fy, D3D11_BIND_SHADER_RESOURCE)?;
        let c = self.textur(w.div_ceil(2), h.div_ceil(2), fc, D3D11_BIND_SHADER_RESOURCE)?;
        let a = if alpha { Some(self.textur(w, h, DXGI_FORMAT_R8_UNORM, D3D11_BIND_SHADER_RESOURCE)?) } else { None };
        let (mut sy, mut sc, mut sa) = (None, None, None);
        unsafe {
            self.geraet.CreateShaderResourceView(&y, None, Some(&mut sy))?;
            self.geraet.CreateShaderResourceView(&c, None, Some(&mut sc))?;
            if let Some(a) = &a {
                self.geraet.CreateShaderResourceView(a, None, Some(&mut sa))?;
            }
        }
        self.ebenen[e].tex = Some(Texturen { format: b.format, breite: w, hoehe: h, y, c, a, srv: [sy, sc, sa] });
        Ok(())
    }

    fn ziel_pruefen(&mut self, e: usize, d2d: &ID2D1DeviceContext, w: u32, h: u32) -> Result<()> {
        if self.ebenen[e].ziel.as_ref().is_some_and(|z| z.breite == w && z.hoehe == h) {
            return Ok(());
        }
        self.ebenen[e].ziel = None;
        let t = self.textur(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        let mut rtv = None;
        unsafe {
            self.geraet.CreateRenderTargetView(&t, None, Some(&mut rtv))?;
            let flaeche: IDXGISurface = t.cast()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                // vormultipliert: Bild-in-Bild wird mit Deckkraft (und Alpha) darueber gelegt
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let bitmap = d2d.CreateBitmapFromDxgiSurface(&flaeche, Some(&props))?;
            self.ebenen[e].ziel = Some(Ziel { breite: w, hoehe: h, rtv: rtv.unwrap(), bitmap });
        }
        Ok(())
    }

    /// Bild in Ebene `e` hochladen und in RGB umrechnen. `drehung` wie in medien.rs (Grad,
    /// -90/90/180, Drehung der Datei); `einst` = Bildeinstellungen des Clips (eigene
    /// Drehung, Zuschnitt, Farbe).
    pub fn hochladen(&mut self, e: usize, d2d: &ID2D1DeviceContext, b: &crate::ff::Bild, drehung: i32, einst: &BildEinst) -> Result<()> {
        if e >= self.ebenen.len() {
            return Ok(());
        }
        let drehung = einst.gesamt_drehung(drehung);
        let quer = drehung.abs() == 90;
        let (zw, zh) = if quer { (b.hoehe as u32, b.breite as u32) } else { (b.breite as u32, b.hoehe as u32) };
        let a = einst.ausschnitt();
        let (zw, zh) = ((zw as f32 * a[2]).round() as u32, (zh as f32 * a[3]).round() as u32);
        self.ziel_pruefen(e, d2d, zw.max(1), zh.max(1))?;
        self.texturen_pruefen(e, b)?;
        let param = parameter(b, drehung, einst);
        let tex = self.ebenen[e].tex.as_ref().unwrap();
        unsafe {
            self.ctx.UpdateSubresource(&tex.y, 0, None, b.ebene(0).as_ptr() as *const _, b.zeile[0] as u32, 0);
            self.ctx.UpdateSubresource(&tex.c, 0, None, b.ebene(1).as_ptr() as *const _, b.zeile[1] as u32, 0);
            if let (Some(a), Some(daten)) = (&tex.a, b.alpha()) {
                self.ctx.UpdateSubresource(a, 0, None, daten.as_ptr() as *const _, b.alpha_zeile as u32, 0);
            }
        }
        let srv = tex.srv.clone();
        let ziel = self.ebenen[e].ziel.as_ref().unwrap();
        unsafe {
            let ctx = &self.ctx;
            if self.param != Some(param) {
                ctx.UpdateSubresource(&self.puffer, 0, None, &param as *const _ as *const _, 0, 0);
                self.param = Some(param);
            }
            ctx.OMSetRenderTargets(Some(&[Some(ziel.rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: ziel.breite as f32,
                Height: ziel.hoehe as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetShaderResources(0, Some(&srv));
            ctx.PSSetSamplers(0, Some(&[Some(self.abtaster.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.puffer.clone())]));
            ctx.Draw(3, 0);
            // Ziel wieder loesen, damit Direct2D es lesen kann
            ctx.OMSetRenderTargets(None, None);
            ctx.PSSetShaderResources(0, Some(&[None, None, None]));
        }
        self.ebenen[e].hat_bild = true;
        Ok(())
    }

    /// Ebene `e` in `r` zeichnen, mit Deckkraft (0..1)
    pub fn zeichnen(&self, e: usize, d2d: &ID2D1DeviceContext, r: D2D_RECT_F, deckkraft: f32) -> bool {
        let Some(eb) = self.ebenen.get(e).filter(|eb| eb.hat_bild) else { return false };
        if let Some(z) = &eb.ziel {
            unsafe {
                d2d.DrawBitmap(&z.bitmap, Some(&r), deckkraft, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
            }
        }
        true
    }

    /// Seitenverhaeltnis des angezeigten Bildes der Ebene `e`
    pub fn verhaeltnis(&self, e: usize) -> Option<f32> {
        let eb = self.ebenen.get(e)?;
        eb.ziel.as_ref().filter(|_| eb.hat_bild).map(|z| z.breite as f32 / z.hoehe.max(1) as f32)
    }

    /// Alle Ebenen leeren (Platzhalter zeigen)
    pub fn leeren(&mut self) {
        for e in &mut self.ebenen {
            e.hat_bild = false;
        }
    }
}

// AVColorSpace / AVColorRange / AVColorTransferCharacteristic
const SPC_BT709: i32 = 1;
const SPC_BT470BG: i32 = 5;
const SPC_SMPTE170M: i32 = 6;
const SPC_BT2020_NCL: i32 = 9;
const SPC_BT2020_CL: i32 = 10;
const RANGE_JPEG: i32 = 2;
const TRC_PQ: i32 = 16;
const TRC_HLG: i32 = 18;

fn parameter(b: &VeBild, drehung: i32, einst: &BildEinst) -> Parameter {
    let zehn = b.format == 1;
    let voll = b.bereich == RANGE_JPEG;
    // Codewert je 1.0 im Shader: 8 Bit = 255, P010 (10 Bit oben in 16 Bit) = 65535/64
    let skala = if zehn { 65535.0 / 64.0 } else { 255.0 };
    let bereich = match (zehn, voll) {
        (false, false) => [16.0, 219.0, 128.0, 224.0],
        (false, true) => [0.0, 255.0, 128.0, 255.0],
        (true, false) => [64.0, 876.0, 512.0, 896.0],
        (true, true) => [0.0, 1023.0, 512.0, 1023.0],
    };
    let (kr, kb) = match b.matrix {
        SPC_BT709 => (0.2126, 0.0722),
        SPC_BT470BG | SPC_SMPTE170M => (0.299, 0.114),
        SPC_BT2020_NCL | SPC_BT2020_CL => (0.2627, 0.0593),
        // unbekannt: nach Groesse raten (wie die meisten Player)
        _ if b.hoehe >= 720 || b.breite >= 1280 => (0.2126, 0.0722),
        _ => (0.299, 0.114),
    };
    let kg = 1.0 - kr - kb;
    let koeff = [2.0 * (1.0 - kr), 2.0 * kb * (1.0 - kb) / kg, 2.0 * kr * (1.0 - kr) / kg, 2.0 * (1.0 - kb)];
    let dreh = match drehung {
        -90 | 270 => 1.0,
        90 | -270 => 2.0,
        180 | -180 => 3.0,
        _ => 0.0,
    };
    let hdr = match b.transfer {
        TRC_PQ => 1.0,
        TRC_HLG => 2.0,
        _ => 0.0,
    };
    let mitte = if zehn { 512.0 } else { 128.0 };
    let anpass = if einst.farbe_aktiv() {
        [einst.helligkeit * HELL_MAX, einst.kontrast, einst.saettigung, mitte]
    } else {
        [0.0, 1.0, 1.0, 0.0]
    };
    let extra = [if b.alpha.is_null() { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0];
    Parameter { bereich, koeff, sonst: [skala, dreh, hdr, 10.0], anpass, ausschn: einst.ausschnitt(), extra }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bild(format: i32, matrix: i32, bereich: i32, transfer: i32, h: i32) -> VeBild {
        let mut b: VeBild = unsafe { std::mem::zeroed() };
        b.format = format;
        b.breite = h * 16 / 9;
        b.hoehe = h;
        b.matrix = matrix;
        b.bereich = bereich;
        b.transfer = transfer;
        b
    }

    #[test]
    fn bereiche_und_matrix() {
        // 8 Bit begrenzt, BT.709
        let p = parameter(&bild(0, SPC_BT709, 1, 1, 1080), 0, &BildEinst::default());
        assert_eq!(p.bereich, [16.0, 219.0, 128.0, 224.0]);
        assert!((p.koeff[0] - 1.5748).abs() < 1e-4);
        assert!((p.koeff[3] - 1.8556).abs() < 1e-4);
        // 10 Bit (P010), BT.2020, HLG
        let p = parameter(&bild(1, SPC_BT2020_NCL, 1, TRC_HLG, 2160), -90, &BildEinst::default());
        assert_eq!(p.bereich, [64.0, 876.0, 512.0, 896.0]);
        assert!((p.sonst[0] - 1023.984375).abs() < 1e-3);
        assert_eq!(p.sonst[1], 1.0); // im Uhrzeigersinn
        assert_eq!(p.sonst[2], 2.0); // HLG
        // unbekannte Matrix: SD -> BT.601, HD -> BT.709
        assert!((parameter(&bild(0, 2, 1, 1, 480), 0, &BildEinst::default()).koeff[0] - 1.402).abs() < 1e-3);
        assert!((parameter(&bild(0, 2, 1, 1, 720), 0, &BildEinst::default()).koeff[0] - 1.5748).abs() < 1e-4);
        // voller Bereich (JPEG)
        assert_eq!(parameter(&bild(0, SPC_SMPTE170M, RANGE_JPEG, 1, 480), 90, &BildEinst::default()).bereich, [0.0, 255.0, 128.0, 255.0]);
        assert_eq!(parameter(&bild(0, SPC_SMPTE170M, RANGE_JPEG, 1, 480), 90, &BildEinst::default()).sonst[1], 2.0);
    }
}
