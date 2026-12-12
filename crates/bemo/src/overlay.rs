//! GPU resources for the disk: D3D11 device â†’ composition swap chain â†’ Direct2D,
//! shown through DirectComposition. Everything here is created on show and
//! dropped on hide, so a hidden Bemo holds no GPU memory.

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::{Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering};

/// What the pointer is over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    None,
    Body,
    Art,
    Progress,
    Volume,
    Play,
    Prev,
    Next,
    /// Bottom arc, left to right: Wi-Fi, Bluetooth, speaker mute, mic mute, brightness.
    Toggle(u8),
}

/// Media state the disk shows; `Default` is "nothing to control".
#[derive(Default)]
pub struct View {
    pub playing: bool,
    pub can_play: bool,
    pub can_next: bool,
    pub can_prev: bool,
    /// Track position, 0..1, when the app reports one.
    pub progress: Option<f32>,
    pub sessions: usize,
    pub index: usize,
    /// Draw the art bitmap, dimmed when nothing is playing.
    pub art: bool,
    pub dim: bool,
    /// A track is loading: spin over the art.
    pub loading: bool,
    /// Master volume 0..1, speaker mute and mic mute; `None` when there's no such device.
    pub volume: Option<f32>,
    pub muted: Option<bool>,
    pub mic_muted: Option<bool>,
    /// Radio on/off and brightness 0..1; `None` when there's no such radio or control.
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub brightness: Option<f32>,
    /// "Title · Artist" for the pill under the disk; empty shows "Nothing playing".
    pub title: String,
}

// Layout, as fractions of the disk radius.
const ART: f32 = 0.40;
const PROGRESS: f32 = 0.47;
const PROGRESS_OUT: f32 = 0.54;
const VOLUME: f32 = 0.93;
const VOLUME_IN: f32 = 0.86;
const ORBIT: f32 = 0.70;
const BUTTON: f32 = 0.12;
const TOGGLE_STEP: f32 = 22.0;
/// Ring stroke widths, and the gap between band pieces and between the band and the rings (~6 px,
/// --spacing-1-5, at the default size); CORNER is the pieces' corner radius (~8 px, --radius-element).
const PROGRESS_W: f32 = 0.016;
const VOLUME_W: f32 = 0.025;
const GAP: f32 = 0.04;
const CORNER: f32 = 0.05;
/// Room past the outer toggles' centers to the toggle section's edges, in degrees: a button's half-width at ORBIT, plus a margin.
const TOGGLE_PAD: f32 = 14.0;
const TOGGLES: u8 = 5;
/// Show and hide animation length.
pub const ANIM_MS: u32 = 140;

/// Bit i set = `Hit::Toggle(i)` is shown. Set from the config on reload.
static SHOWN: AtomicU8 = AtomicU8::new(0b11111);

pub fn set_toggles(shown: [bool; 5]) {
    SHOWN.store(shown.iter().rev().fold(0, |m, &on| m << 1 | on as u8), Ordering::Relaxed);
}

fn shown_count() -> u8 {
    SHOWN.load(Ordering::Relaxed).count_ones() as u8
}

/// Half the toggle section's angle, centered on 90° (straight down); 0 with no toggles shown.
fn toggle_half() -> f32 {
    match shown_count() {
        0 => 0.0,
        n => (n as f32 - 1.0) / 2.0 * TOGGLE_STEP + TOGGLE_PAD,
    }
}

/// The media segments as (button, start°, end°), clockwise from the toggle section's left edge:
/// the rest of the ring split in three, so Play stays at the top.
fn media() -> [(Hit, f32, f32); 3] {
    let start = 90.0 + toggle_half();
    let w = (360.0 - 2.0 * toggle_half()) / 3.0;
    [Hit::Prev, Hit::Play, Hit::Next].map(|h| {
        let k = match h { Hit::Prev => 0.0, Hit::Play => 1.0, _ => 2.0 };
        (h, start + k * w, start + (k + 1.0) * w)
    })
}

/// Every button with its angle in degrees (0 = right, 90 = down). Media buttons sit mid-segment;
/// the shown toggles stay centered at the bottom.
fn buttons() -> impl Iterator<Item = (Hit, f32)> {
    let shown = SHOWN.load(Ordering::Relaxed);
    let mid = (shown_count() as f32 - 1.0) / 2.0;
    let toggles = (0..TOGGLES).filter(move |i| shown & 1 << i != 0).enumerate();
    media()
        .into_iter()
        .map(|(h, a0, a1)| (h, (a0 + a1) / 2.0))
        .chain(toggles.map(move |(k, i)| (Hit::Toggle(i), 90.0 + (mid - k as f32) * TOGGLE_STEP)))
}

fn polar(deg: f32, r: f32) -> (f32, f32) {
    let a = deg.to_radians();
    (a.cos() * r, a.sin() * r)
}

/// Disk radius inside a window of `size` px; the margin holds the shadow.
fn radius(size: f32) -> f32 {
    size * 0.45
}

/// Window height for a disk of `size` px: the disk's square plus room for the title pill below it.
pub fn height(size: i32) -> i32 {
    size + size * 14 / 100
}

/// Maps a client-area point to the element under it.
pub fn hit(x: f32, y: f32, size: f32) -> Hit {
    let r = radius(size);
    let (dx, dy) = ((x - size / 2.0) / r, (y - size / 2.0) / r);
    let d = dx.hypot(dy);
    if d > 1.0 {
        return Hit::None;
    }
    let over = |&(_, a): &(Hit, f32)| {
        let (bx, by) = polar(a, ORBIT);
        (dx - bx).hypot(dy - by) <= BUTTON
    };
    if let Some((h, _)) = buttons().find(over) {
        h
    } else if d <= ART {
        Hit::Art
    } else if d <= PROGRESS_OUT {
        Hit::Progress
    } else if d < VOLUME_IN {
        // Anywhere in a media segment presses its button; the toggle section's gaps are Body.
        // Angles from the toggle section's left edge, so the segments run 0..360 without wrapping.
        let a = (dy.atan2(dx).to_degrees() - 90.0 - toggle_half()).rem_euclid(360.0) + 90.0 + toggle_half();
        media().into_iter().find(|&(_, a0, a1)| (a0..a1).contains(&a)).map_or(Hit::Body, |(h, ..)| h)
    } else {
        Hit::Volume
    }
}

/// Position on the progress ring under a point: 0 at the top, growing clockwise.
pub fn ring_frac(x: f32, y: f32, size: f32) -> f32 {
    let a = (y - size / 2.0).atan2(x - size / 2.0).to_degrees();
    (a - 270.0).rem_euclid(360.0) / 360.0
}

/// Copies the screen pixels under the (still hidden) disk, top-down BGRA.
pub fn snapshot(x: i32, y: i32, size: i32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, size, size);
        let old = SelectObject(mem, bmp.into());
        let _ = BitBlt(mem, 0, 0, size, size, Some(screen), x, y, SRCCOPY);
        SelectObject(mem, old);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        GetDIBits(mem, bmp, 0, size as u32, Some(px.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
    px
}

/// The device objects that are slow to make (D3D11CreateDevice alone is ~30 ms). Kept
/// across shows so the disk appears fast; everything sized or drawn is still per show.
pub struct Gpu {
    d3d: ID3D11Device,
    dxgi: IDXGIFactory2,
    d2d: ID2D1Factory1,
    device: ID2D1Device,
    dcomp: IDCompositionDevice,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
}

impl Gpu {
    pub fn new() -> Result<Self> {
        unsafe {
            let mut d3d = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            let d3d: ID3D11Device = d3d.unwrap();
            let dxgi_dev: IDXGIDevice = d3d.cast()?;
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let device = d2d.CreateDevice(&dxgi_dev)?;
            let dcomp = DCompositionCreateDevice(&dxgi_dev)?;
            let dwrite = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(Self { d3d, dxgi: CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?, d2d, device, dcomp, dwrite, wic })
        }
    }
}

pub struct Renderer {
    swap: IDXGISwapChain1,
    factory: ID2D1Factory1,
    dc: ID2D1DeviceContext,
    dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    scale: IDCompositionScaleTransform,
    fade: IDCompositionEffectGroup,
    _blur: ID2D1Effect,
    glass: ID2D1ImageBrush,
    round: ID2D1StrokeStyle,
    dwrite: IDWriteFactory,
    /// One line of Segoe UI, cut with "…" when too long.
    caption: IDWriteTextFormat,
    /// The title pill's text, laid out once per title rather than once per frame.
    title: RefCell<Option<(String, IDWriteTextLayout, DWRITE_TEXT_METRICS)>>,
    wic: IWICImagingFactory,
    /// Brushes that never change, made once per show instead of once per frame.
    shadow: ID2D1RadialGradientBrush,
    rim: ID2D1LinearGradientBrush,
    tint: ID2D1SolidColorBrush,
    /// The one brush for every flat color: `draw` recolors it before each use.
    solid: ID2D1SolidColorBrush,
    size: u32,
    /// Decoded album art, tagged with the `art_gen` it came from.
    art: RefCell<(u32, Option<ID2D1Bitmap1>)>,
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// `0xRRGGBB` at alpha `a`.
fn hex(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let ch = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    rgba(ch(16), ch(8), ch(0), a)
}

// Astryx Core dark tokens, the same set the settings window uses.
const CARD: u32 = 0x1F1F22; // --color-background-card
const POPOVER: u32 = 0x28292C; // --color-background-popover
const TEXT: u32 = 0xDFE2E5; // --color-text-primary
const TEXT_SECONDARY: u32 = 0xB0B5BB; // --color-text-secondary
const TEXT_DISABLED: u32 = 0x6F747C; // --color-text-disabled
const ACCENT: u32 = 0x2694FE; // --color-icon-accent
const ACCENT_MUTED: u32 = 0x0082FB; // --color-accent-muted, at 25%
const BORDER: u32 = 0xF2F4F6; // --color-border, at 10%
const HOVER_A: f32 = 0.08; // --color-overlay-hover, raised a step to read on glass
const PRESSED_A: f32 = 0.16; // --color-overlay-pressed, likewise

/// `rgb` with white laid over it at alpha `w`, as one opaque color.
fn lighten(rgb: u32, w: f32) -> D2D1_COLOR_F {
    let c = hex(rgb, 1.0);
    rgba(c.r + (1.0 - c.r) * w, c.g + (1.0 - c.g) * w, c.b + (1.0 - c.b) * w, 1.0)
}

fn circle(point: Vector2, r: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE { point, radiusX: r, radiusY: r }
}

impl Renderer {
    /// `backdrop` is the `snapshot` of the screen under the window.
    pub fn new(gpu: &Gpu, hwnd: HWND, size: u32, backdrop: &[u8]) -> Result<Self> {
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size,
                Height: height(size as i32) as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = gpu.dxgi.CreateSwapChainForComposition(&gpu.d3d, &desc, None)?;
            let d2d = gpu.d2d.clone();
            let dc = gpu.device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let surface: IDXGISurface = swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bitmap = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            dc.SetTarget(&bitmap);

            // Frosted glass: the backdrop through a Gaussian blur, painted with an image brush.
            let s = size as f32;
            let back = dc.CreateBitmap(
                D2D_SIZE_U { width: size, height: size },
                Some(backdrop.as_ptr().cast()),
                size * 4,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                },
            )?;
            let blur = dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, &back, true);
            let sigma = radius(s) * 0.09;
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &sigma.to_le_bytes(),
            )?;
            blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                D2D1_PROPERTY_TYPE_ENUM,
                &(D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes(),
            )?;
            let glass = dc.CreateImageBrush(
                &blur.GetOutput()?,
                &D2D1_IMAGE_BRUSH_PROPERTIES {
                    sourceRectangle: D2D_RECT_F { left: 0.0, top: 0.0, right: s, bottom: s },
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                },
                None,
            )?;
            let round = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )?;

            let dwrite = gpu.dwrite.clone();
            let caption = dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                s * 0.045,
                w!(""),
            )?;
            caption.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&caption)?;
            caption.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &ellipsis)?;

            let dcomp = gpu.dcomp.clone();
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swap)?;
            // Hooks for `animate`: scale about the center, and opacity.
            let scale = dcomp.CreateScaleTransform()?;
            scale.SetCenterX2(s / 2.0)?;
            scale.SetCenterY2(s / 2.0)?;
            let fade = dcomp.CreateEffectGroup()?;
            visual.SetTransform(&scale)?;
            visual.SetEffect(&fade)?;
            target.SetRoot(&visual)?;

            // Soft shadow, a little below the disk, fading out at the window edge.
            let (c, r) = (s / 2.0, radius(s));
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: rgba(0.0, 0.0, 0.0, 0.40) },
                D2D1_GRADIENT_STOP { position: r / c * 0.96, color: rgba(0.0, 0.0, 0.0, 0.40) },
                D2D1_GRADIENT_STOP { position: 1.0, color: rgba(0.0, 0.0, 0.0, 0.0) },
            ];
            let stops = dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
            let shadow = dc.CreateRadialGradientBrush(
                &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: Vector2 { x: c, y: c + r * 0.03 },
                    gradientOriginOffset: Vector2 { x: 0.0, y: 0.0 },
                    radiusX: c,
                    radiusY: c,
                },
                None,
                &stops,
            )?;
            // Highlight rim: bright at the top, fading toward the bottom.
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: hex(BORDER, 0.24) },
                D2D1_GRADIENT_STOP { position: 1.0, color: hex(BORDER, 0.06) },
            ];
            let stops = dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
            let rim = dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { x: c, y: c - r },
                    endPoint: Vector2 { x: c, y: c + r },
                },
                None,
                &stops,
            )?;
            let tint = dc.CreateSolidColorBrush(&hex(CARD, 0.82), None)?;
            let solid = dc.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;

            Ok(Self {
                title: RefCell::new(None),
                wic: gpu.wic.clone(),
                shadow,
                rim,
                tint,
                solid,
                swap,
                factory: d2d,
                dc,
                dcomp,
                _target: target,
                _visual: visual,
                scale,
                fade,
                _blur: blur,
                glass,
                round: round.into(),
                dwrite,
                caption,
                size,
                art: RefCell::new((u32::MAX, None)),
            })
        }
    }

    /// Scales and fades the disk in (`show`) or out over `ANIM_MS`. DirectComposition
    /// runs the curves on its own, so no frames are drawn here.
    pub fn animate(&self, show: bool) -> Result<()> {
        let (from, to) = if show { (0.0, 1.0) } else { (1.0, 0.0) };
        unsafe {
            let ease = |v0: f32, v1: f32| -> Result<IDCompositionAnimation> {
                // Ease-out cubic v1 - (v1 - v0)(1 - t/T)^3, expanded into AddCubic's coefficients.
                let (d, t) = (v1 - v0, ANIM_MS as f32 / 1000.0);
                let a = self.dcomp.CreateAnimation()?;
                a.AddCubic(0.0, v0, 3.0 * d / t, -3.0 * d / (t * t), d / (t * t * t))?;
                a.End(t as f64, v1)?;
                Ok(a)
            };
            let grow = |p: f32| 0.88 + 0.12 * p; // starts at 88% size
            let s = ease(grow(from), grow(to))?;
            self.scale.SetScaleX(&s)?;
            self.scale.SetScaleY(&s)?;
            self.fade.SetOpacity(&ease(from, to)?)?;
            self.dcomp.Commit()
        }
    }

    /// Decodes `bytes` (any WIC format) unless `generation` is already loaded.
    pub fn set_art(&self, bytes: &[u8], generation: u32) {
        if self.art.borrow().0 == generation {
            return;
        }
        let bmp = (!bytes.is_empty()).then(|| self.decode(bytes)).and_then(|r| {
            r.map_err(|e| crate::log(&format!("album art decode failed: {e:?}"))).ok()
        });
        *self.art.borrow_mut() = (generation, bmp);
    }

    fn decode(&self, bytes: &[u8]) -> Result<ID2D1Bitmap1> {
        unsafe {
            let wic = &self.wic;
            // The stream borrows `bytes`; it's done with them before this returns.
            let stream = wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let frame = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
            let conv = wic.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeMedianCut)?;
            self.dc.CreateBitmapFromWicBitmap(&conv, None)
        }
    }

    /// Draws one frame: on show, media events, input, and once a second while open.
    pub fn draw(&self, hover: Hit, pressed: Hit, view: &View) -> Result<()> {
        let s = self.size as f32;
        let c = s / 2.0;
        let center = Vector2 { x: c, y: c };
        let r = radius(s);
        let at = |deg: f32, f: f32| {
            let (x, y) = polar(deg, f * r);
            Vector2 { x: c + x, y: c + y }
        };
        let glow = |h: Hit| {
            if pressed == h {
                PRESSED_A
            } else if hover == h && pressed == Hit::None {
                HOVER_A
            } else {
                0.0
            }
        };
        unsafe {
            let dc = &self.dc;
            // Every flat color goes through `self.solid`; D2D captures a brush's color at each draw call.
            let solid = |c: D2D1_COLOR_F| {
                self.solid.SetColor(&c);
                &self.solid
            };
            let white = |a: f32| solid(rgba(1.0, 1.0, 1.0, a));
            let token = |rgb: u32, a: f32| solid(hex(rgb, a));
            dc.BeginDraw();
            dc.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            dc.FillEllipse(&circle(center, c), &self.shadow);
            // Frosted glass with a dark tint, and the highlight rim.
            dc.FillEllipse(&circle(center, r), &self.glass);
            dc.FillEllipse(&circle(center, r), &self.tint);
            dc.DrawEllipse(&circle(center, r - r * 0.005), &self.rim, r * 0.01, None);

            // Volume ring, progress ring and the art well.
            // Tracks are --color-border; volume fills in primary text, progress in the accent.
            dc.DrawEllipse(&circle(center, VOLUME * r), token(BORDER, 0.12 + glow(Hit::Volume)), r * VOLUME_W, None);
            if let Some(v) = view.volume.filter(|v| *v > 0.002) {
                let level = self.arc(center, VOLUME * r, 270.0, 270.0 + v.min(1.0) * 359.9)?;
                let fill = if view.muted == Some(true) { token(TEXT_DISABLED, 1.0) } else { token(TEXT, 1.0) };
                dc.DrawGeometry(&level, fill, r * VOLUME_W, &self.round);
            }
            dc.DrawEllipse(&circle(center, PROGRESS * r), token(BORDER, 0.14 + glow(Hit::Progress)), r * PROGRESS_W, None);
            if let Some(p) = view.progress.filter(|p| *p > 0.002) {
                let done = self.arc(center, PROGRESS * r, 270.0, 270.0 + p.min(1.0) * 359.9)?;
                dc.DrawGeometry(&done, token(ACCENT, 1.0), r * PROGRESS_W, &self.round);
            }

            // Album art, cropped to fill the well.
            let well = circle(center, ART * r);
            dc.FillEllipse(&well, token(POPOVER, 0.9));
            if let (true, Some(bmp)) = (view.art, &self.art.borrow().1) {
                let sz = bmp.GetSize();
                let k = 2.0 * ART * r / sz.width.min(sz.height);
                let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                };
                let brush = dc.CreateBitmapBrush(bmp, Some(&props), None)?;
                brush.SetTransform(&Matrix3x2 {
                    m11: k,
                    m12: 0.0,
                    m21: 0.0,
                    m22: k,
                    m31: c - sz.width * k / 2.0,
                    m32: c - sz.height * k / 2.0,
                });
                dc.FillEllipse(&well, &brush);
                if view.dim {
                    dc.FillEllipse(&well, solid(rgba(0.0, 0.0, 0.0, 0.55)));
                }
            } else {
                // No art yet: a faint music note in the empty well.
                let u = ART * r * 0.32;
                let faint = token(TEXT_DISABLED, 1.0);
                let head = D2D1_ELLIPSE { point: Vector2 { x: c - 0.35 * u, y: c + 0.55 * u }, radiusX: 0.38 * u, radiusY: 0.3 * u };
                dc.FillEllipse(&head, faint);
                let (foot, top) = (Vector2 { x: c + 0.02 * u, y: c + 0.55 * u }, Vector2 { x: c + 0.02 * u, y: c - 0.8 * u });
                dc.DrawLine(foot, top, faint, r * 0.016, &self.round);
                dc.DrawLine(top, Vector2 { x: c + 0.55 * u, y: c - 0.45 * u }, faint, r * 0.016, &self.round);
            }
            if glow(Hit::Art) > 0.0 {
                dc.FillEllipse(&well, white(glow(Hit::Art)));
            }
            if view.loading {
                // A 270° arc that turns once a second; the angle comes from the clock, so frame timing doesn't matter.
                dc.FillEllipse(&well, solid(rgba(0.0, 0.0, 0.0, 0.45)));
                let a = (GetTickCount64() % 1000) as f32 * 0.36;
                let spin = self.arc(center, ART * r * 0.35, a, a + 270.0)?;
                dc.DrawGeometry(&spin, token(ACCENT, 1.0), r * 0.03, &self.round);
            }

            // One dot per media session; the shown one is bright.
            if view.sessions > 1 {
                let gap = r * 0.065;
                let x0 = c - gap * (view.sessions - 1) as f32 / 2.0;
                for i in 0..view.sessions {
                    let p = Vector2 { x: x0 + gap * i as f32, y: c + ART * r * 0.78 };
                    dc.FillEllipse(&circle(p, r * 0.03), solid(rgba(0.0, 0.0, 0.0, 0.45)));
                    dc.FillEllipse(&circle(p, r * 0.018), token(if i == view.index { TEXT } else { TEXT_DISABLED }, 1.0));
                }
            }

            // The band between the progress and volume rings holds two sections: the toggles at the
            // bottom, sized to fit them, and media in the rest, as equal segments with the hover overlay
            // over a whole segment (an Astryx ButtonGroup). Every piece is separate: one GAP between pieces
            // and between the band and each ring, and --radius-element corners.
            let (gap, k) = (GAP * r, CORNER * r);
            let (ri, ro) = ((PROGRESS + PROGRESS_W / 2.0 + GAP) * r, (VOLUME - VOLUME_W / 2.0 - GAP) * r);
            // The piece is inset by `k`, then a round-joined stroke of 2k grows it back with rounded corners.
            // Colors are opaque so the fill and the stroke don't double up where they overlap.
            let piece = |a0: f32, a1: f32, color: D2D1_COLOR_F| -> Result<()> {
                let g = self.ring_piece(center, ri + k, ro - k, a0, a1, gap + 2.0 * k)?;
                dc.FillGeometry(&g, solid(color), None);
                dc.DrawGeometry(&g, solid(color), 2.0 * k, &self.round);
                Ok(())
            };
            for (h, a0, a1) in media() {
                let enabled = match h {
                    Hit::Play => view.can_play,
                    Hit::Next => view.can_next,
                    _ => view.can_prev,
                };
                piece(a0, a1, lighten(POPOVER, if enabled { glow(h) } else { 0.0 }))?;
            }
            if shown_count() > 0 {
                piece(90.0 - toggle_half(), 90.0 + toggle_half(), lighten(POPOVER, 0.0))?;
            }

            let (ink, grey, blue) = (hex(TEXT, 1.0), hex(TEXT_DISABLED, 1.0), hex(ACCENT, 1.0));
            // shortcut: icon and arc geometries are still rebuilt per frame; cache them per layout if the spinner's cost shows up.
            for (h, a) in buttons() {
                // Toggles: `Some(None)` = unavailable (grey), `Some(Some(true))` = off (slashed).
                let slash = match h {
                    Hit::Toggle(0) => Some(view.wifi.map(|on| !on)),
                    Hit::Toggle(1) => Some(view.bluetooth.map(|on| !on)),
                    Hit::Toggle(2) => Some(view.muted),
                    Hit::Toggle(3) => Some(view.mic_muted),
                    Hit::Toggle(_) => Some(view.brightness.map(|_| false)),
                    _ => None,
                };
                let on = match h {
                    Hit::Play => view.can_play,
                    Hit::Next => view.can_next,
                    Hit::Prev => view.can_prev,
                    _ => slash.is_none_or(|m| m.is_some()),
                };
                let p = at(a, ORBIT);
                // A radio that's on, or a speaker/mic that's live, gets an accent disc, ring and icon.
                let lit = matches!(h, Hit::Toggle(0..=3)) && slash == Some(Some(false));
                let g = glow(h);
                if g > 0.0 && matches!(h, Hit::Toggle(_)) {
                    dc.FillEllipse(&circle(p, BUTTON * r), white(g));
                }
                if lit {
                    dc.FillEllipse(&circle(p, BUTTON * r), token(ACCENT_MUTED, 0.25));
                    dc.DrawEllipse(&circle(p, BUTTON * r - r * 0.004), token(ACCENT, 0.7), r * 0.008, None);
                }
                let u = if h == Hit::Play { r * 0.085 } else { r * 0.065 };
                let h = if h == Hit::Play && view.playing { Hit::Body } else { h };
                self.icon(h, p, u, solid(if lit { blue } else if on { ink } else { grey }), r * 0.016)?;
                if let (Hit::Toggle(4), Some(b)) = (h, view.brightness.filter(|b| *b > 0.002)) {
                    // Brightness level: an arc around the sun, from 12 o'clock.
                    let level = self.arc(p, BUTTON * r * 0.92, 270.0, 270.0 + b.min(1.0) * 359.9)?;
                    dc.DrawGeometry(&level, token(TEXT_SECONDARY, 1.0), r * 0.012, &self.round);
                }
                if slash == Some(Some(true)) {
                    // Muted or off: a slash across the icon.
                    let (a, b) = (Vector2 { x: p.x - 0.8 * u, y: p.y - 0.8 * u }, Vector2 { x: p.x + 0.8 * u, y: p.y + 0.8 * u });
                    dc.DrawLine(a, b, solid(ink), r * 0.016, &self.round);
                }
            }

            // Title pill under the disk; a dimmer placeholder when no track has been seen.
            {
                let (title, color) = if view.title.is_empty() { ("Nothing playing", TEXT_SECONDARY) } else { (view.title.as_str(), TEXT) };
                let (px, py) = (s * 0.04, s * 0.018);
                let max = s * 0.94 - 2.0 * px;
                let mut cache = self.title.borrow_mut();
                if cache.as_ref().is_none_or(|(t, ..)| t != title) {
                    let text: Vec<u16> = title.encode_utf16().collect();
                    let layout = self.dwrite.CreateTextLayout(&text, &self.caption, max, s)?;
                    let mut m = DWRITE_TEXT_METRICS::default();
                    layout.GetMetrics(&mut m)?;
                    *cache = Some((title.to_string(), layout, m));
                }
                let Some((_, layout, m)) = cache.as_ref() else { unreachable!() };
                let (w, h) = (m.width.min(max) + 2.0 * px, m.height + 2.0 * py);
                let top = s + (height(self.size as i32) as f32 - s) * 0.45 - h / 2.0;
                let rect = D2D_RECT_F { left: c - w / 2.0, top, right: c + w / 2.0, bottom: top + h };
                let pill = D2D1_ROUNDED_RECT { rect, radiusX: h / 2.0, radiusY: h / 2.0 };
                dc.FillRoundedRectangle(&pill, token(POPOVER, 0.92));
                dc.DrawRoundedRectangle(&pill, token(BORDER, 0.12), 1.0, None);
                let ink = token(color, 1.0);
                dc.DrawTextLayout(Vector2 { x: rect.left + px, y: top + py }, layout, ink, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }

            dc.EndDraw(None, None)?;
            // No vblank wait: DWM composes on its own beat, and waiting cost ~9 ms per show.
            self.swap.Present(0, DXGI_PRESENT(0)).ok()?;
            self.dcomp.Commit()?;
        }
        Ok(())
    }

    /// Vector icon for `h`, centered on `p`, about `2u` across.
    fn icon(&self, h: Hit, p: Vector2, u: f32, ink: &ID2D1SolidColorBrush, w: f32) -> Result<()> {
        let q = |x: f32, y: f32| Vector2 { x: p.x + x * u, y: p.y + y * u };
        let pts = |v: &[(f32, f32)]| v.iter().map(|&(x, y)| q(x, y)).collect::<Vec<_>>();
        let dc = &self.dc;
        unsafe {
            let fill = |v: &[(f32, f32)]| -> Result<()> {
                dc.FillGeometry(&self.path(&pts(v), true)?, ink, None);
                Ok(())
            };
            let line = |v: &[(f32, f32)], closed: bool| -> Result<()> {
                dc.DrawGeometry(&self.path(&pts(v), closed)?, ink, w, &self.round);
                Ok(())
            };
            let arc = |cx: f32, cy: f32, rad: f32, a0: f32, a1: f32| -> Result<()> {
                dc.DrawGeometry(&self.arc(q(cx, cy), rad * u, a0, a1)?, ink, w, &self.round);
                Ok(())
            };
            match h {
                Hit::Play => fill(&[(-0.6, -0.85), (0.9, 0.0), (-0.6, 0.85)])?,
                // `Body` stands in for Pause: two bars.
                Hit::Body => {
                    fill(&[(-0.65, -0.8), (-0.2, -0.8), (-0.2, 0.8), (-0.65, 0.8)])?;
                    fill(&[(0.2, -0.8), (0.65, -0.8), (0.65, 0.8), (0.2, 0.8)])?;
                }
                Hit::Next | Hit::Prev => {
                    let k = if h == Hit::Next { 1.0 } else { -1.0 };
                    fill(&[(-0.75 * k, -0.7), (0.45 * k, 0.0), (-0.75 * k, 0.7)])?;
                    fill(&[(0.55 * k, -0.7), (0.8 * k, -0.7), (0.8 * k, 0.7), (0.55 * k, 0.7)])?;
                }
                // Wi-Fi: three arcs over a dot.
                Hit::Toggle(0) => {
                    for k in [0.5, 1.0, 1.5] {
                        arc(0.0, 0.75, k, 225.0, 315.0)?;
                    }
                    dc.FillEllipse(&circle(q(0.0, 0.75), 0.15 * u), ink);
                }
                Hit::Toggle(1) => line(
                    &[(-0.5, -0.45), (0.45, 0.45), (0.0, 0.9), (0.0, -0.9), (0.45, -0.45), (-0.5, 0.45)],
                    false,
                )?,
                // Speaker with two waves.
                Hit::Toggle(2) => {
                    line(&[(-0.9, -0.3), (-0.45, -0.3), (0.05, -0.75), (0.05, 0.75), (-0.45, 0.3), (-0.9, 0.3)], true)?;
                    arc(0.1, 0.0, 0.45, -45.0, 45.0)?;
                    arc(0.1, 0.0, 0.8, -45.0, 45.0)?;
                }
                // Microphone: capsule, cradle and stem.
                Hit::Toggle(3) => {
                    let (a, b) = (q(-0.3, -0.9), q(0.3, 0.15));
                    let rect = D2D_RECT_F { left: a.x, top: a.y, right: b.x, bottom: b.y };
                    let pill = D2D1_ROUNDED_RECT { rect, radiusX: 0.3 * u, radiusY: 0.3 * u };
                    dc.DrawRoundedRectangle(&pill, ink, w, &self.round);
                    arc(0.0, -0.05, 0.6, 0.0, 180.0)?;
                    line(&[(0.0, 0.55), (0.0, 0.9)], false)?;
                }
                // Brightness: sun with eight rays.
                Hit::Toggle(_) => {
                    dc.DrawEllipse(&circle(p, 0.35 * u), ink, w, None);
                    for i in 0..8 {
                        let (x, y) = polar(i as f32 * 45.0, 1.0);
                        line(&[(x * 0.6, y * 0.6), (x * 0.9, y * 0.9)], false)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn path(&self, pts: &[Vector2], closed: bool) -> Result<ID2D1PathGeometry> {
        unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close()?;
            Ok(g.into())
        }
    }

    /// Filled piece of the ring between radii `ri` and `ro` around `c`, clockwise from `a0` to `a1` degrees,
    /// with each straight end pulled in by `gap / 2` so neighbors sit an even `gap` apart, not a wedge.
    fn ring_piece(&self, c: Vector2, ri: f32, ro: f32, a0: f32, a1: f32, gap: f32) -> Result<ID2D1PathGeometry> {
        let (di, dout) = ((gap / 2.0 / ri).asin().to_degrees(), (gap / 2.0 / ro).asin().to_degrees());
        let (i0, o0, o1, i1) = (a0 + di, a0 + dout, a1 - dout, a1 - di);
        let pt = |deg: f32, rad: f32| {
            let (x, y) = polar(deg, rad);
            Vector2 { x: c.x + x, y: c.y + y }
        };
        let arc = |deg: f32, rad: f32, span: f32, dir| D2D1_ARC_SEGMENT {
            point: pt(deg, rad),
            size: D2D_SIZE_F { width: rad, height: rad },
            rotationAngle: 0.0,
            sweepDirection: dir,
            arcSize: if span > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        };
        unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.BeginFigure(pt(i0, ri), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(o0, ro));
            sink.AddArc(&arc(o1, ro, o1 - o0, D2D1_SWEEP_DIRECTION_CLOCKWISE));
            sink.AddLine(pt(i1, ri));
            sink.AddArc(&arc(i0, ri, i1 - i0, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(g.into())
        }
    }

    /// Open arc around `c`, clockwise on screen from `a0` to `a1` degrees.
    fn arc(&self, c: Vector2, rad: f32, a0: f32, a1: f32) -> Result<ID2D1PathGeometry> {
        let p = |a: f32| {
            let (x, y) = polar(a, rad);
            Vector2 { x: c.x + x, y: c.y + y }
        };
        unsafe {
            let g = self.factory.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.BeginFigure(p(a0), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(a1),
                size: D2D_SIZE_F { width: rad, height: rad },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if a1 - a0 > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            Ok(g.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_layout_at_100_and_150_percent() {
        for size in [280.0, 420.0] {
            let (c, r) = (size / 2.0, radius(size));
            let at = |deg: f32, f: f32| {
                let (x, y) = polar(deg, f * r);
                hit(c + x, c + y, size)
            };
            assert_eq!(hit(c, c, size), Hit::Art);
            assert_eq!(at(270.0, ORBIT), Hit::Play);
            assert_eq!(at(0.0, ORBIT), Hit::Next);
            assert_eq!(at(180.0, ORBIT), Hit::Prev);
            assert_eq!(at(134.0, ORBIT), Hit::Toggle(0));
            assert_eq!(at(90.0, ORBIT), Hit::Toggle(2));
            assert_eq!(at(46.0, ORBIT), Hit::Toggle(4));
            assert_eq!(at(30.0, PROGRESS), Hit::Progress);
            assert_eq!(at(200.0, VOLUME), Hit::Volume);
            // Media segments press their button anywhere in the segment, down to the divider.
            assert_eq!(at(215.0, ORBIT), Hit::Prev);
            assert_eq!(at(240.0, 0.6), Hit::Play);
            assert_eq!(at(320.0, 0.82), Hit::Next);
            assert_eq!(at(10.0, 0.6), Hit::Next);
            assert_eq!(at(170.0, 0.8), Hit::Prev);
            assert_eq!(hit(1.0, 1.0, size), Hit::None);
            let frac = |deg: f32| {
                let (x, y) = polar(deg, PROGRESS * r);
                ring_frac(c + x, c + y, size)
            };
            assert!(frac(270.0).min(1.0 - frac(270.0)) < 1e-3);
            assert!((frac(0.0) - 0.25).abs() < 1e-3);
            assert!((frac(90.0) - 0.5).abs() < 1e-3);
            assert!((frac(180.0) - 0.75).abs() < 1e-3);

            // Hiding Bluetooth and brightness re-centers the other three. SHOWN is global, so this stays in one test.
            set_toggles([true, false, true, true, false]);
            assert_eq!(at(112.0, ORBIT), Hit::Toggle(0));
            assert_eq!(at(90.0, ORBIT), Hit::Toggle(2));
            assert_eq!(at(68.0, ORBIT), Hit::Toggle(3));
            // The toggle section shrinks to 54°..126° and Next's segment grows into the freed space.
            assert_eq!(at(46.0, ORBIT), Hit::Next);
            assert_eq!(at(57.0, 0.6), Hit::Body);
            // With no toggles, the three segments split the ring in 120° thirds, Play still on top.
            set_toggles([false; 5]);
            assert_eq!(at(270.0, ORBIT), Hit::Play);
            assert_eq!(at(150.0, ORBIT), Hit::Prev);
            assert_eq!(at(30.0, ORBIT), Hit::Next);
            assert_eq!(at(95.0, 0.6), Hit::Prev);
            assert_eq!(at(85.0, 0.6), Hit::Next);
            set_toggles([true; 5]);
        }
    }
}
