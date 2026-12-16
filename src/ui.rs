use crate::common::{self, log, Config};
use crate::win32::{self, to_wide, virtual_screen};
use crate::worker::SharedState;
use std::ffi::c_void;
use std::sync::Arc;
use std::time::Instant;
use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, IsWindow, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, CREATESTRUCTW, GWLP_USERDATA, HCURSOR, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDC_SIZEALL, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WM_CAPTURECHANGED, WM_CREATE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_RBUTTONUP,
    WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const D2DERR_RECREATE_TARGET_HR: HRESULT = HRESULT(0x8899000Cu32 as i32);

pub const PROJECT_URL: &str = "https://github.com/s1oopX/LeagueAutoAccept";
pub const AUTHOR_HANDLE: &str = "@s1oopX";
pub const APP_TITLE: &str = "自动接受对局";
pub const APP_LABEL: &str = "LeagueAutoAccept";

const GH_MASK_64: &[u8; 4096] = include_bytes!("gh_icon_64.bin");

// 96 DPI 逻辑尺寸（方案 A 定稿：125% 缩放下实机物理尺寸 265 x 78 px）
const CARD_W_L: f32 = 212.0;
const CARD_H_L: f32 = 62.0;
const MAIN_H_L: f32 = 39.0;
const RADIUS_L: f32 = 13.0;
const SHADOW_PAD_L: f32 = 20.0;
const PAD_LEFT_L: f32 = 15.0;
const PAD_RIGHT_L: f32 = 15.0;
const TRACK_W_L: f32 = 34.0;
const TRACK_H_L: f32 = 19.0;
const SNAP_L: f32 = 14.0;

const ANIM_MS: f32 = 160.0;
const TIMER_ID_ANIM: usize = 1;
const TICK_MS: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitZone {
    None,
    Drag,
    Toggle,
    Author,
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

// ------------------------------------------------------------ 高斯近似阴影预烘焙

fn rounded_rect_coverage(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - r;
    let hy = (y1 - y0) * 0.5 - r;
    let dx = (x - cx).abs() - hx;
    let dy = (y - cy).abs() - hy;
    let out_dist = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
    (0.5 - out_dist).clamp(0.0, 1.0)
}

fn box_blur_1d(src: &[f32], dst: &mut [f32], w: usize, h: usize, radius: usize, horiz: bool) {
    if radius == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let inv = 1.0 / (2 * radius + 1) as f32;
    let r = radius as isize;
    if horiz {
        for y in 0..h {
            let row = y * w;
            let mut sum = 0.0f32;
            for k in -r..=r {
                let ix = k.clamp(0, w as isize - 1) as usize;
                sum += src[row + ix];
            }
            for x in 0..w {
                dst[row + x] = sum * inv;
                let out_x = (x as isize - r).clamp(0, w as isize - 1) as usize;
                let in_x = (x as isize + r + 1).clamp(0, w as isize - 1) as usize;
                sum += src[row + in_x] - src[row + out_x];
            }
        }
    } else {
        for x in 0..w {
            let mut sum = 0.0f32;
            for k in -r..=r {
                let iy = k.clamp(0, h as isize - 1) as usize;
                sum += src[iy * w + x];
            }
            for y in 0..h {
                dst[y * w + x] = sum * inv;
                let out_y = (y as isize - r).clamp(0, h as isize - 1) as usize;
                let in_y = (y as isize + r + 1).clamp(0, h as isize - 1) as usize;
                sum += src[in_y * w + x] - src[out_y * w + x];
            }
        }
    }
}

fn build_shadow_bgra(win_w: i32, win_h: i32, pad: i32, card_w: i32, card_h: i32, rad: f32, s: f32) -> Vec<u8> {
    let w = win_w as usize;
    let h = win_h as usize;
    let mut total_a = vec![0.0f32; w * h];
    let mut a1 = vec![0.0f32; w * h];
    let mut a2 = vec![0.0f32; w * h];

    let specs = [
        (1.6 * s, 0.8 * s, 20.0 / 255.0),
        (4.8 * s, 2.4 * s, 24.0 / 255.0),
        (9.6 * s, 4.0 * s, 22.0 / 255.0),
    ];

    for (sigma, off_y, max_alpha) in specs {
        let x0 = pad as f32;
        let y0 = pad as f32 + off_y;
        let x1 = (pad + card_w) as f32;
        let y1 = (pad + card_h) as f32 + off_y;
        for py in 0..h {
            for px in 0..w {
                a1[py * w + px] =
                    rounded_rect_coverage(px as f32 + 0.5, py as f32 + 0.5, x0, y0, x1, y1, rad);
            }
        }
        let br = (sigma * 0.9).round().max(1.0) as usize;
        for _ in 0..3 {
            box_blur_1d(&a1, &mut a2, w, h, br, true);
            box_blur_1d(&a2, &mut a1, w, h, br, false);
        }
        for i in 0..(w * h) {
            let sa = a1[i] * max_alpha;
            total_a[i] = sa + total_a[i] * (1.0 - sa);
        }
    }

    // 预乘 BGRA（深石板阴影色 RGB = 15, 23, 42）
    let mut out = vec![0u8; w * h * 4];
    for (i, &alpha) in total_a.iter().enumerate() {
        let a = alpha.clamp(0.0, 1.0);
        out[i * 4] = (42.0 * a).round() as u8;     // B
        out[i * 4 + 1] = (23.0 * a).round() as u8; // G
        out[i * 4 + 2] = (15.0 * a).round() as u8; // R
        out[i * 4 + 3] = (255.0 * a).round() as u8;
    }
    out
}

fn make_gh_premultiplied_bgra_sized(dst_sz: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
    let dst = dst_sz.max(8) as usize;
    let scale = 64.0 / dst as f32;
    let mut out = vec![0u8; dst * dst * 4];
    for dy in 0..dst {
        let sy0 = dy as f32 * scale;
        let sy1 = (dy + 1) as f32 * scale;
        let iy0 = sy0.floor() as usize;
        let iy1 = sy1.ceil().min(64.0) as usize;
        for dx in 0..dst {
            let sx0 = dx as f32 * scale;
            let sx1 = (dx + 1) as f32 * scale;
            let ix0 = sx0.floor() as usize;
            let ix1 = sx1.ceil().min(64.0) as usize;

            let mut acc = 0.0f32;
            let mut wsum = 0.0f32;
            for sy in iy0..iy1 {
                let wy = (sy as f32 + 1.0).min(sy1) - (sy as f32).max(sy0);
                for sx in ix0..ix1 {
                    let wx = (sx as f32 + 1.0).min(sx1) - (sx as f32).max(sx0);
                    let w = wx * wy;
                    acc += GH_MASK_64[sy * 64 + sx] as f32 * w;
                    wsum += w;
                }
            }
            let alpha = if wsum > 0.0 {
                (acc / wsum).round().clamp(0.0, 255.0) as u8
            } else {
                0
            };
            let a = alpha as u32;
            let idx = (dy * dst + dx) * 4;
            out[idx] = ((b as u32 * a + 127) / 255) as u8;
            out[idx + 1] = ((g as u32 * a + 127) / 255) as u8;
            out[idx + 2] = ((r as u32 * a + 127) / 255) as u8;
            out[idx + 3] = alpha;
        }
    }
    out
}

// ------------------------------------------------------------ Direct2D 布局与几何计算

pub struct Metrics {
    pub s: f32,
    pub card_w: i32,
    pub card_h: i32,
    pub main_h: i32,
    pub footer_h: i32,
    pub rad: f32,
    pub pad: i32,
    pub win_w: i32,
    pub win_h: i32,
    pub left_x: f32,
    pub right_x: f32,
    pub track_w: f32,
    pub track_h: f32,
    pub tx: f32,
    pub ty: f32,
    pub dot_box: f32,
    pub dot_x: f32,
    pub dot_y: f32,
    pub gh_size: f32,
    pub chip_pad_l: f32,
    pub chip_gap: f32,
    pub chip_pad_r: f32,
    pub chip_w: f32,
    pub chip_h: f32,
    pub chip_x: f32,
    pub chip_y: f32,
}

impl Metrics {
    pub fn compute(s: f32, handle_text_w: f32) -> Self {
        let px = |v: f32| (v * s).round() as i32;
        let card_w = px(CARD_W_L);
        let card_h = px(CARD_H_L);
        let main_h = px(MAIN_H_L);
        let footer_h = card_h - main_h;
        let rad = (RADIUS_L * s).round();
        let pad = px(SHADOW_PAD_L);
        let win_w = card_w + pad * 2;
        let win_h = card_h + pad * 2;

        let left_x = px(PAD_LEFT_L) as f32;
        let right_x = (card_w - px(PAD_RIGHT_L)) as f32;

        let track_w = px(TRACK_W_L) as f32;
        let track_h = px(TRACK_H_L) as f32;
        let tx = right_x - track_w;
        let ty = ((main_h as f32 - track_h) * 0.5).floor();

        let dot_box = px(10.5).max(10) as f32;
        let dot_x = left_x;
        let dot_y = ((main_h as f32 - dot_box) * 0.5).floor();

        let gh_size = px(8.8).max(9) as f32;
        let chip_pad_l = px(6.5) as f32;
        let chip_gap = px(3.5) as f32;
        let chip_pad_r = px(7.0) as f32;
        let chip_w = (chip_pad_l + gh_size + chip_gap + handle_text_w.ceil() + chip_pad_r).round();
        let chip_h = px(15.5).max(15) as f32;
        let chip_x = right_x - chip_w;
        let chip_y = (main_h as f32 + (footer_h as f32 - chip_h) * 0.5).round();

        Self {
            s,
            card_w,
            card_h,
            main_h,
            footer_h,
            rad,
            pad,
            win_w,
            win_h,
            left_x,
            right_x,
            track_w,
            track_h,
            tx,
            ty,
            dot_box,
            dot_x,
            dot_y,
            gh_size,
            chip_pad_l,
            chip_gap,
            chip_pad_r,
            chip_w,
            chip_h,
            chip_x,
            chip_y,
        }
    }

    pub fn hit_test(&self, x: i32, y: i32) -> HitZone {
        let cx = (x - self.pad) as f32;
        let cy = (y - self.pad) as f32;
        if cx < 0.0 || cx >= self.card_w as f32 || cy < 0.0 || cy >= self.card_h as f32 {
            return HitZone::None;
        }
        let tol6 = (6.0 * self.s).round();
        let tol3 = (3.0 * self.s).round();
        if cy < self.main_h as f32 && cx >= self.tx - tol6 {
            return HitZone::Toggle;
        }
        if cx >= self.chip_x - tol3
            && cx <= self.chip_x + self.chip_w + tol3
            && cy >= self.chip_y - tol3
            && cy <= self.chip_y + self.chip_h + tol3
        {
            return HitZone::Author;
        }
        HitZone::Drag
    }
}

// ------------------------------------------------------------ D2D 渲染器与分层位图表面

pub struct D2DRenderer {
    d2d_factory: ID2D1Factory,
    dw_factory: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    gh_bmp_normal: ID2D1Bitmap,
    gh_bmp_hover: ID2D1Bitmap,
    hdc_screen: HDC,
    hdc_mem: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    dib_bits: *mut u8,
    pub m: Metrics,
    shadow_bgra: Vec<u8>,
    layout_title: IDWriteTextLayout,
    layout_app: IDWriteTextLayout,
    layout_author: IDWriteTextLayout,
    title_off_y: f32,
    app_off_y: f32,
    author_off_y: f32,
}

impl Drop for D2DRenderer {
    fn drop(&mut self) {
        unsafe {
            if !self.hbmp.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.hdc_mem, self.old_obj);
                }
                let _ = DeleteObject(self.hbmp);
            }
            if !self.hdc_mem.is_invalid() {
                let _ = DeleteDC(self.hdc_mem);
            }
            if !self.hdc_screen.is_invalid() {
                let _ = ReleaseDC(HWND::default(), self.hdc_screen);
            }
        }
    }
}

impl D2DRenderer {
    pub fn new(scale: f32) -> windows::core::Result<Self> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let rt = d2d_factory.CreateDCRenderTarget(&props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let hdc_screen = GetDC(HWND::default());
            let hdc_mem = CreateCompatibleDC(hdc_screen);

            // 先建临时 4x4 DIB 绑定一次，以便创建图标纹理
            let (tmp_bmp, tmp_old, tmp_bits) = Self::alloc_dib(hdc_mem, 4, 4)?;
            let tmp_rect = RECT { left: 0, top: 0, right: 4, bottom: 4 };
            rt.BindDC(hdc_mem, &tmp_rect)?;

            let bmp_props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: props.pixelFormat,
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let gh_norm_bytes = make_gh_premultiplied_bgra_sized(16, 71, 85, 105);
            let gh_hov_bytes = make_gh_premultiplied_bgra_sized(16, 15, 23, 42);
            let gh_bmp_normal = rt.CreateBitmap(
                D2D_SIZE_U { width: 16, height: 16 },
                Some(gh_norm_bytes.as_ptr() as *const c_void),
                16 * 4,
                &bmp_props,
            )?;
            let gh_bmp_hover = rt.CreateBitmap(
                D2D_SIZE_U { width: 16, height: 16 },
                Some(gh_hov_bytes.as_ptr() as *const c_void),
                16 * 4,
                &bmp_props,
            )?;

            let (layout_title, title_off_y, _) =
                Self::make_text_layout(&dw_factory, "Microsoft YaHei UI", APP_TITLE, (12.5 * scale).round())?;
            let (layout_app, app_off_y, _) =
                Self::make_text_layout(&dw_factory, "Segoe UI", APP_LABEL, (9.0 * scale).round())?;
            let (layout_author, author_off_y, author_w) =
                Self::make_text_layout(&dw_factory, "Segoe UI", AUTHOR_HANDLE, (9.2 * scale).round())?;

            let mut renderer = Self {
                d2d_factory,
                dw_factory,
                rt,
                gh_bmp_normal,
                gh_bmp_hover,
                hdc_screen,
                hdc_mem,
                hbmp: tmp_bmp,
                old_obj: tmp_old,
                dib_bits: tmp_bits,
                m: Metrics::compute(scale, author_w),
                shadow_bgra: Vec::new(),
                layout_title,
                layout_app,
                layout_author,
                title_off_y,
                app_off_y,
                author_off_y,
            };
            renderer.rebuild_surface(scale)?;
            Ok(renderer)
        }
    }

    fn make_text_format(
        dw: &IDWriteFactory,
        family: &str,
        size_px: f32,
    ) -> windows::core::Result<IDWriteTextFormat> {
        let fam_w = to_wide(family);
        let locale_w = to_wide("zh-CN");
        unsafe {
            let fmt = dw.CreateTextFormat(
                PCWSTR(fam_w.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_px.max(8.0),
                PCWSTR(locale_w.as_ptr()),
            )?;
            fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            Ok(fmt)
        }
    }

    fn make_text_layout(
        dw: &IDWriteFactory,
        family: &str,
        text: &str,
        size_px: f32,
    ) -> windows::core::Result<(IDWriteTextLayout, f32, f32)> {
        let fmt = Self::make_text_format(dw, family, size_px)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = dw.CreateTextLayout(&utf16, &fmt, 400.0, 100.0)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            // 用真实字高近似中心，使英文大写/中文视觉中心与几何中心严格对齐
            let visual_cy = metrics.top + metrics.height * 0.5;
            Ok((layout, visual_cy, metrics.widthIncludingTrailingWhitespace))
        }
    }

    unsafe fn alloc_dib(hdc_mem: HDC, w: i32, h: i32) -> windows::core::Result<(HBITMAP, HGDIOBJ, *mut u8)> {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // Top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbmp = CreateDIBSection(hdc_mem, &bi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0)?;
        let old = SelectObject(hdc_mem, hbmp);
        Ok((hbmp, old, bits as *mut u8))
    }

    pub fn rebuild_surface(&mut self, scale: f32) -> windows::core::Result<()> {
        unsafe {
            let (layout_title, title_off_y, _) =
                Self::make_text_layout(&self.dw_factory, "Microsoft YaHei UI", APP_TITLE, (12.5 * scale).round())?;
            let (layout_app, app_off_y, _) =
                Self::make_text_layout(&self.dw_factory, "Segoe UI", APP_LABEL, (9.0 * scale).round())?;
            let (layout_author, author_off_y, author_w) =
                Self::make_text_layout(&self.dw_factory, "Segoe UI", AUTHOR_HANDLE, (9.2 * scale).round())?;

            self.layout_title = layout_title;
            self.layout_app = layout_app;
            self.layout_author = layout_author;
            self.title_off_y = title_off_y;
            self.app_off_y = app_off_y;
            self.author_off_y = author_off_y;
            self.m = Metrics::compute(scale, author_w);

            if !self.hbmp.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.hdc_mem, self.old_obj);
                }
                let _ = DeleteObject(self.hbmp);
            }
            let (hbmp, old_obj, bits) = Self::alloc_dib(self.hdc_mem, self.m.win_w, self.m.win_h)?;
            self.hbmp = hbmp;
            self.old_obj = old_obj;
            self.dib_bits = bits;

            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: self.m.win_w,
                bottom: self.m.win_h,
            };
            self.rt.BindDC(self.hdc_mem, &bind_rect)?;

            let gh_u = (self.m.gh_size.round() as u32).max(8);
            let bmp_props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let norm_b = make_gh_premultiplied_bgra_sized(gh_u, 71, 85, 105);
            let hov_b = make_gh_premultiplied_bgra_sized(gh_u, 15, 23, 42);
            self.gh_bmp_normal = self.rt.CreateBitmap(
                D2D_SIZE_U { width: gh_u, height: gh_u },
                Some(norm_b.as_ptr() as *const c_void),
                gh_u * 4,
                &bmp_props,
            )?;
            self.gh_bmp_hover = self.rt.CreateBitmap(
                D2D_SIZE_U { width: gh_u, height: gh_u },
                Some(hov_b.as_ptr() as *const c_void),
                gh_u * 4,
                &bmp_props,
            )?;

            self.shadow_bgra = build_shadow_bgra(
                self.m.win_w,
                self.m.win_h,
                self.m.pad,
                self.m.card_w,
                self.m.card_h,
                self.m.rad,
                scale,
            );
            Ok(())
        }
    }

    fn build_footer_geometry(&self, x0: f32, fy: f32, x1: f32, y1: f32, r: f32) -> windows::core::Result<ID2D1PathGeometry> {
        unsafe {
            let geom = self.d2d_factory.CreatePathGeometry()?;
            let sink = geom.Open()?;
            sink.BeginFigure(D2D_POINT_2F { x: x0, y: fy }, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(D2D_POINT_2F { x: x1, y: fy });
            sink.AddLine(D2D_POINT_2F { x: x1, y: y1 - r });
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F { x: x1 - r, y: y1 },
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.AddLine(D2D_POINT_2F { x: x0 + r, y: y1 });
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F { x: x0, y: y1 - r },
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(geom)
        }
    }

    unsafe fn recreate_target(&mut self) -> windows::core::Result<()> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        let rt = self.d2d_factory.CreateDCRenderTarget(&props)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: self.m.win_w,
            bottom: self.m.win_h,
        };
        rt.BindDC(self.hdc_mem, &bind_rect)?;

        let gh_u = (self.m.gh_size.round() as u32).max(8);
        let bmp_props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: props.pixelFormat,
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let norm_b = make_gh_premultiplied_bgra_sized(gh_u, 71, 85, 105);
        let hov_b = make_gh_premultiplied_bgra_sized(gh_u, 15, 23, 42);
        self.gh_bmp_normal = rt.CreateBitmap(
            D2D_SIZE_U { width: gh_u, height: gh_u },
            Some(norm_b.as_ptr() as *const c_void),
            gh_u * 4,
            &bmp_props,
        )?;
        self.gh_bmp_hover = rt.CreateBitmap(
            D2D_SIZE_U { width: gh_u, height: gh_u },
            Some(hov_b.as_ptr() as *const c_void),
            gh_u * 4,
            &bmp_props,
        )?;
        self.rt = rt;
        Ok(())
    }

    pub fn render_frame(&mut self, pos_t: f32, hover_author: bool) -> windows::core::Result<()> {
        match self.render_frame_once(pos_t, hover_author) {
            Err(e) if e.code() == D2DERR_RECREATE_TARGET_HR => unsafe {
                self.recreate_target()?;
                self.render_frame_once(pos_t, hover_author)
            },
            other => other,
        }
    }

    fn render_frame_once(&mut self, pos_t: f32, hover_author: bool) -> windows::core::Result<()> {
        let t = pos_t.clamp(0.0, 1.0);
        let m = &self.m;
        let byte_len = (m.win_w * m.win_h * 4) as usize;

        unsafe {
            // 1. 拷入预烘焙三层柔和阴影底图
            std::ptr::copy_nonoverlapping(self.shadow_bgra.as_ptr(), self.dib_bits, byte_len);

            self.rt.BeginDraw();

            let x0 = m.pad as f32;
            let y0 = m.pad as f32;
            let x1 = (m.pad + m.card_w) as f32;
            let y1 = (m.pad + m.card_h) as f32;
            let fy = (m.pad + m.main_h) as f32;

            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x0, top: y0, right: x1, bottom: y1 },
                radiusX: m.rad,
                radiusY: m.rad,
            };

            // 2. 卡片纯白主底面
            let b_white = self.rt.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)?;
            self.rt.FillRoundedRectangle(&card_rr, &b_white);

            // 3. 底栏冷瓷灰 (#F1F5F9) + 分割线 (#DCE4EE)
            let footer_geom = self.build_footer_geometry(x0, fy, x1, y1, m.rad)?;
            let b_footer = self.rt.CreateSolidColorBrush(&rgba(241, 245, 249, 1.0), None)?;
            self.rt.FillGeometry(&footer_geom, &b_footer, None);

            let b_div = self.rt.CreateSolidColorBrush(&rgba(220, 228, 238, 1.0), None)?;
            self.rt.DrawLine(
                D2D_POINT_2F { x: x0 + 0.5, y: fy + 0.5 },
                D2D_POINT_2F { x: x1 - 0.5, y: fy + 0.5 },
                &b_div,
                1.0,
                None,
            );

            // 4. 内层纯白高光边 + 外层清晰冷灰描边
            let inner_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x0 + 1.5,
                    top: y0 + 1.5,
                    right: x1 - 1.5,
                    bottom: y1 - 1.5,
                },
                radiusX: (m.rad - 1.5).max(1.0),
                radiusY: (m.rad - 1.5).max(1.0),
            };
            let b_hi = self.rt.CreateSolidColorBrush(&rgba(255, 255, 255, 240.0 / 255.0), None)?;
            self.rt.DrawRoundedRectangle(&inner_rr, &b_hi, 1.0, None);

            let outer_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x0 + 0.5,
                    top: y0 + 0.5,
                    right: x1 - 0.5,
                    bottom: y1 - 0.5,
                },
                radiusX: (m.rad - 0.5).max(1.0),
                radiusY: (m.rad - 0.5).max(1.0),
            };
            let b_border = self.rt.CreateSolidColorBrush(&rgba(15, 23, 42, 48.0 / 255.0), None)?;
            self.rt.DrawRoundedRectangle(&outer_rr, &b_border, 1.0, None);

            // 5. 左上呼吸状态点（关=浅灰，开=微光翠绿）
            let dot_cx = x0 + m.dot_x + m.dot_box * 0.5;
            let dot_cy = y0 + m.dot_y + m.dot_box * 0.5;
            let halo_c = rgba(
                lerp_u8(148, 16, t),
                lerp_u8(163, 185, t),
                lerp_u8(184, 129, t),
                (28.0 + 14.0 * t) / 255.0,
            );
            let core_c = rgba(
                lerp_u8(203, 16, t),
                lerp_u8(213, 185, t),
                lerp_u8(225, 129, t),
                1.0,
            );
            let b_halo = self.rt.CreateSolidColorBrush(&halo_c, None)?;
            let b_core = self.rt.CreateSolidColorBrush(&core_c, None)?;
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_cx, y: dot_cy },
                    radiusX: m.dot_box * 0.45,
                    radiusY: m.dot_box * 0.45,
                },
                &b_halo,
            );
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_cx, y: dot_cy },
                    radiusX: m.dot_box * 0.23,
                    radiusY: m.dot_box * 0.23,
                },
                &b_core,
            );

            // 6. 主标题「自动接受对局」与底栏「LeagueAutoAccept」
            let b_title = self.rt.CreateSolidColorBrush(&rgba(15, 23, 42, 1.0), None)?;
            let title_x = (x0 + m.dot_x + m.dot_box + (5.5 * m.s).round()).round();
            let title_y = (y0 + m.main_h as f32 * 0.5 - self.title_off_y).round();
            self.rt.DrawTextLayout(
                D2D_POINT_2F { x: title_x, y: title_y },
                &self.layout_title,
                &b_title,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );

            let b_app = self.rt.CreateSolidColorBrush(&rgba(100, 116, 139, 1.0), None)?;
            let foot_cy = fy + m.footer_h as f32 * 0.5;
            let app_y = (foot_cy - self.app_off_y).round();
            self.rt.DrawTextLayout(
                D2D_POINT_2F { x: x0 + m.left_x, y: app_y },
                &self.layout_app,
                &b_app,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );

            // 7. 右上胶囊开关（线性渐变轨道 + 落盘阴影瓷白圆钮）
            let sx0 = x0 + m.tx;
            let sy0 = y0 + m.ty;
            let sx1 = sx0 + m.track_w;
            let sy1 = sy0 + m.track_h;
            let sw_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: sx0, top: sy0, right: sx1, bottom: sy1 },
                radiusX: m.track_h * 0.5,
                radiusY: m.track_h * 0.5,
            };

            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(lerp_u8(226, 16, t), lerp_u8(232, 185, t), lerp_u8(240, 129, t), 1.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(lerp_u8(226, 5, t), lerp_u8(232, 150, t), lerp_u8(240, 105, t), 1.0),
                },
            ];
            let stop_col = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, Default::default())?;
            let b_track = self.rt.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F { x: sx0, y: sy0 },
                    endPoint: D2D_POINT_2F { x: sx0, y: sy1 },
                },
                None,
                &stop_col,
            )?;
            self.rt.FillRoundedRectangle(&sw_rr, &b_track);

            let b_sw_bd = self.rt.CreateSolidColorBrush(
                &rgba(
                    lerp_u8(203, 5, t),
                    lerp_u8(213, 150, t),
                    lerp_u8(225, 105, t),
                    (220.0 - 70.0 * t) / 255.0,
                ),
                None,
            )?;
            let sw_bd_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: sx0 + 0.4,
                    top: sy0 + 0.4,
                    right: sx1 - 0.4,
                    bottom: sy1 - 0.4,
                },
                radiusX: m.track_h * 0.5 - 0.4,
                radiusY: m.track_h * 0.5 - 0.4,
            };
            self.rt.DrawRoundedRectangle(&sw_bd_rr, &b_sw_bd, 0.8, None);

            let knob_r = m.track_h * 0.5 - 2.08 * m.s;
            let kpad = m.track_h * 0.5;
            let kcx = sx0 + kpad + t * (m.track_w - 2.0 * kpad);
            let kcy = sy0 + m.track_h * 0.5;
            let b_ksh = self.rt.CreateSolidColorBrush(&rgba(6, 78, 59, (28.0 + 17.0 * t) / 255.0), None)?;
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: kcx, y: kcy + 0.9 * m.s },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                &b_ksh,
            );
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: kcx, y: kcy },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                &b_white,
            );

            // 8. 右下可点击 `[GitHub] @s1oopX` 胶囊
            let cx0 = x0 + m.chip_x;
            let cy0 = y0 + m.chip_y;
            let cx1 = cx0 + m.chip_w;
            let cy1 = cy0 + m.chip_h;
            let chip_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: cx0, top: cy0, right: cx1, bottom: cy1 },
                radiusX: m.chip_h * 0.5,
                radiusY: m.chip_h * 0.5,
            };
            let chip_bg_c = if hover_author {
                rgba(236, 242, 249, 1.0)
            } else {
                rgba(255, 255, 255, 1.0)
            };
            let chip_bd_c = if hover_author {
                rgba(148, 163, 184, 1.0)
            } else {
                rgba(203, 213, 225, 1.0)
            };
            let b_cbg = self.rt.CreateSolidColorBrush(&chip_bg_c, None)?;
            let b_cbd = self.rt.CreateSolidColorBrush(&chip_bd_c, None)?;
            self.rt.FillRoundedRectangle(&chip_rr, &b_cbg);

            let chip_bd_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx0 + 0.5,
                    top: cy0 + 0.5,
                    right: cx1 - 0.5,
                    bottom: cy1 - 0.5,
                },
                radiusX: m.chip_h * 0.5 - 0.5,
                radiusY: m.chip_h * 0.5 - 0.5,
            };
            self.rt.DrawRoundedRectangle(&chip_bd_rr, &b_cbd, 1.0, None);

            let gh_x = cx0 + m.chip_pad_l;
            let gh_y = (cy0 + (m.chip_h - m.gh_size) * 0.5).round();
            let gh_dst = D2D_RECT_F {
                left: gh_x,
                top: gh_y,
                right: gh_x + m.gh_size,
                bottom: gh_y + m.gh_size,
            };
            let gh_bmp = if hover_author { &self.gh_bmp_hover } else { &self.gh_bmp_normal };
            self.rt.DrawBitmap(
                gh_bmp,
                Some(&gh_dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );

            let b_author = self.rt.CreateSolidColorBrush(
                &if hover_author {
                    rgba(15, 23, 42, 1.0)
                } else {
                    rgba(51, 65, 85, 1.0)
                },
                None,
            )?;
            let h_tx = (gh_x + m.gh_size + m.chip_gap).round();
            let h_ty = (cy0 + m.chip_h * 0.5 - self.author_off_y).round();
            self.rt.DrawTextLayout(
                D2D_POINT_2F { x: h_tx, y: h_ty },
                &self.layout_author,
                &b_author,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );

            let _ = D2D1_PRESENT_OPTIONS_NONE;
            self.rt.EndDraw(None, None)?;
            Ok(())
        }
    }

    pub fn present(&mut self, hwnd: HWND, x: i32, y: i32, pos_t: f32, hover_author: bool) {
        if self.render_frame(pos_t, hover_author).is_err() {
            return;
        }
        let dst_pt = POINT { x, y };
        let sz = SIZE {
            cx: self.m.win_w,
            cy: self.m.win_h,
        };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                self.hdc_screen,
                Some(&dst_pt),
                Some(&sz),
                self.hdc_mem,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    #[cfg(test)]
    pub fn snapshot_rgba(&self) -> Vec<u8> {
        let len = (self.m.win_w * self.m.win_h * 4) as usize;
        let bgra = unsafe { std::slice::from_raw_parts(self.dib_bits, len) };
        let mut rgba_out = vec![0u8; len];
        for i in 0..(len / 4) {
            let b = bgra[i * 4] as u32;
            let g = bgra[i * 4 + 1] as u32;
            let r = bgra[i * 4 + 2] as u32;
            let a = bgra[i * 4 + 3] as u32;
            if let Some(rr) = (r * 255).checked_div(a) {
                rgba_out[i * 4] = rr.min(255) as u8;
                rgba_out[i * 4 + 1] = ((g * 255) / a).min(255) as u8;
                rgba_out[i * 4 + 2] = ((b * 255) / a).min(255) as u8;
                rgba_out[i * 4 + 3] = a as u8;
            }
        }
        rgba_out
    }
}

// ------------------------------------------------------------ Win32 窗口状态与消息处理

struct WindowCtx {
    cfg: Config,
    state: Arc<SharedState>,
    renderer: D2DRenderer,
    pos: (i32, i32),
    anim_pos: f32,
    anim_from: f32,
    anim_to: f32,
    anim_t0: Option<Instant>,
    hover_author: bool,
    tracking_leave: bool,
    press_root: (i32, i32),
    press_win: (i32, i32),
    press_moved: bool,
    pressed: bool,
    press_zone: HitZone,
    current_cursor: HCURSOR,
    cur_arrow: HCURSOR,
    cur_hand: HCURSOR,
    cur_move: HCURSOR,
}

impl WindowCtx {
    // 吸附与落盘夹取一律取工作区 rcWork：任务栏/停靠栏所在的那一条不算可用区域，
    // 否则卡片会被拖到任务栏下方遮挡。rcWork 异常时退回整块显示器。
    fn monitor_bounds_near(pt: POINT) -> (i32, i32, i32, i32) {
        unsafe {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_invalid() {
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    for r in [mi.rcWork, mi.rcMonitor] {
                        let w = r.right - r.left;
                        let h = r.bottom - r.top;
                        if w > 0 && h > 0 {
                            return (r.left, r.top, w, h);
                        }
                    }
                }
            }
        }
        virtual_screen()
    }

    fn clamp_into_desktop(&mut self) {
        let win_w = self.renderer.m.win_w;
        let win_h = self.renderer.m.win_h;
        let center = POINT {
            x: self.pos.0 + win_w / 2,
            y: self.pos.1 + win_h / 2,
        };
        let (mx, my, mw, mh) = Self::monitor_bounds_near(center);
        let max_x = (mx + mw - win_w).max(mx);
        let max_y = (my + mh - win_h).max(my);
        self.pos.0 = self.pos.0.clamp(mx, max_x);
        self.pos.1 = self.pos.1.clamp(my, max_y);
    }

    fn save_pos(&mut self) {
        self.cfg.x = Some(self.pos.0);
        self.cfg.y = Some(self.pos.1);
        common::save_cfg(&self.cfg);
    }

    fn set_cursor_for_zone(&mut self, zone: HitZone) {
        self.current_cursor = match zone {
            HitZone::Toggle | HitZone::Author => self.cur_hand,
            _ => self.cur_arrow,
        };
        unsafe {
            let _ = SetCursor(self.current_cursor);
        }
    }

    fn toggle(&mut self, hwnd: HWND) {
        let on = !self.state.is_enabled();
        self.state.set_enabled(on);
        self.state.wake();
        self.cfg.enabled = on;
        common::save_cfg(&self.cfg);
        log(if on { "开关 -> 开" } else { "开关 -> 关" });

        self.anim_from = self.anim_pos;
        self.anim_to = if on { 1.0 } else { 0.0 };
        self.anim_t0 = Some(Instant::now());
        unsafe {
            let _ = SetTimer(hwnd, TIMER_ID_ANIM, TICK_MS, None);
        }
    }
}

fn loword_signed(l: isize) -> i32 {
    (l as i16) as i32
}

fn hiword_signed(l: isize) -> i32 {
    ((l >> 16) as i16) as i32
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowCtx;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ctx = &mut *ptr;

    match msg {
        WM_CREATE => {
            ctx.renderer
                .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let _ = SetCursor(ctx.current_cursor);
            LRESULT(1)
        }
        WM_MOUSEACTIVATE => {
            // 悬浮卡片永不抢前台/键盘焦点：避免点击开关时把正在运行的游戏顶掉
            LRESULT(MA_NOACTIVATE as isize)
        }
        WM_MOUSEMOVE => {
            let x = loword_signed(lparam.0);
            let y = hiword_signed(lparam.0);

            if !ctx.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme).is_ok() {
                    ctx.tracking_leave = true;
                }
            }

            if ctx.pressed {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let dx = pt.x - ctx.press_root.0;
                let dy = pt.y - ctx.press_root.1;
                if !ctx.press_moved && dx.abs() <= 4 && dy.abs() <= 4 {
                    return LRESULT(0);
                }
                if !ctx.press_moved {
                    ctx.press_moved = true;
                    if ctx.hover_author {
                        ctx.hover_author = false;
                        ctx.renderer
                            .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, false);
                    }
                    ctx.current_cursor = ctx.cur_move;
                    let _ = SetCursor(ctx.cur_move);
                }

                let (vx, vy, vw, vh) = virtual_screen();
                let win_w = ctx.renderer.m.win_w;
                let win_h = ctx.renderer.m.win_h;
                let snap = (SNAP_L * ctx.renderer.m.s).round() as i32;

                let mut nx = ctx.press_win.0 + dx;
                let mut ny = ctx.press_win.1 + dy;

                // 贴合当前光标所在物理屏幕的四条边缘，同时允许自由跨屏拖动
                let (mx, my, mw, mh) = WindowCtx::monitor_bounds_near(pt);
                if (nx - mx).abs() < snap {
                    nx = mx;
                } else if (nx + win_w - (mx + mw)).abs() < snap {
                    nx = mx + mw - win_w;
                }
                if (ny - my).abs() < snap {
                    ny = my;
                } else if (ny + win_h - (my + mh)).abs() < snap {
                    ny = my + mh - win_h;
                }

                ctx.pos.0 = nx.clamp(vx, (vx + vw - win_w).max(vx));
                ctx.pos.1 = ny.clamp(vy, (vy + vh - win_h).max(vy));
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    ctx.pos.0,
                    ctx.pos.1,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                let zone = ctx.renderer.m.hit_test(x, y);
                let hov = zone == HitZone::Author;
                if ctx.hover_author != hov {
                    ctx.hover_author = hov;
                    ctx.renderer
                        .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
                }
                ctx.set_cursor_for_zone(zone);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ctx.tracking_leave = false;
            if !ctx.pressed && ctx.hover_author {
                ctx.hover_author = false;
                ctx.renderer
                    .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = loword_signed(lparam.0);
            let y = hiword_signed(lparam.0);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            ctx.pressed = true;
            ctx.press_moved = false;
            ctx.press_root = (pt.x, pt.y);
            ctx.press_win = ctx.pos;
            ctx.press_zone = ctx.renderer.m.hit_test(x, y);
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if !ctx.pressed {
                return LRESULT(0);
            }
            ctx.pressed = false;
            let _ = ReleaseCapture();

            let x = loword_signed(lparam.0);
            let y = hiword_signed(lparam.0);
            let zone = ctx.renderer.m.hit_test(x, y);

            if ctx.press_moved {
                // 松手落盘时夹入最近的物理显示器，彻底杜绝停留在异形双屏死区
                ctx.clamp_into_desktop();
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    ctx.pos.0,
                    ctx.pos.1,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
                ctx.save_pos();
                let hov = zone == HitZone::Author;
                if ctx.hover_author != hov {
                    ctx.hover_author = hov;
                    ctx.renderer
                        .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
                }
                ctx.set_cursor_for_zone(zone);
                return LRESULT(0);
            }

            if ctx.press_zone == HitZone::Toggle && zone == HitZone::Toggle {
                ctx.toggle(hwnd);
            } else if ctx.press_zone == HitZone::Author && zone == HitZone::Author {
                log(&format!("打开项目主页 -> {PROJECT_URL}"));
                win32::open_url(PROJECT_URL);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // 拖拽途中若焦点被 Alt+Tab / UAC / 游戏弹窗抢走，不会收到 WM_LBUTTONUP，必须复位防粘滞
            if ctx.pressed {
                ctx.pressed = false;
                if ctx.press_moved {
                    ctx.press_moved = false;
                    ctx.clamp_into_desktop();
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        ctx.pos.0,
                        ctx.pos.1,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    ctx.save_pos();
                }
                ctx.set_cursor_for_zone(HitZone::None);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if ctx.pressed {
                ctx.pressed = false;
                let _ = ReleaseCapture();
            }
            ctx.state.stop();
            ctx.save_pos();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ID_ANIM {
                if let Some(t0) = ctx.anim_t0 {
                    let p = (t0.elapsed().as_secs_f32() * 1000.0 / ANIM_MS).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - p).powi(3);
                    ctx.anim_pos = ctx.anim_from + (ctx.anim_to - ctx.anim_from) * eased;
                    ctx.renderer
                        .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
                    if p >= 1.0 {
                        ctx.anim_t0 = None;
                        let _ = KillTimer(hwnd, TIMER_ID_ANIM);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            // 显示器热插拔/分辨率切换后，窗口可能整个落在已消失的区域里。
            // 这里立即夹回最近显示器的工作区，避免右键退出都够不到的“死窗口”。
            if ctx.pressed {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    ctx.press_root = (pt.x, pt.y);
                }
            }
            ctx.clamp_into_desktop();
            if ctx.pressed {
                ctx.press_win = ctx.pos;
            }
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                ctx.pos.0,
                ctx.pos.1,
                ctx.renderer.m.win_w,
                ctx.renderer.m.win_h,
                SWP_NOACTIVATE,
            );
            ctx.renderer
                .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = GetDpiForWindow(hwnd);
            if new_dpi > 0 {
                let new_scale = new_dpi as f32 / 96.0;
                if (new_scale - ctx.renderer.m.s).abs() > 0.01
                    && ctx.renderer.rebuild_surface(new_scale).is_ok()
                {
                    if lparam.0 != 0 {
                        let suggested = &*(lparam.0 as *const RECT);
                        ctx.pos = (suggested.left, suggested.top);
                    }
                    if !ctx.pressed {
                        ctx.clamp_into_desktop();
                    } else {
                        // 跨异构缩放比显示器拖拽途中同步重设拖拽基准点，防止下一帧跳回旧偏移
                        let mut pt = POINT::default();
                        if GetCursorPos(&mut pt).is_ok() {
                            ctx.press_root = (pt.x, pt.y);
                            ctx.press_win = ctx.pos;
                        }
                    }
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        ctx.pos.0,
                        ctx.pos.1,
                        ctx.renderer.m.win_w,
                        ctx.renderer.m.win_h,
                        SWP_NOACTIVATE,
                    );
                    ctx.renderer
                        .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_ID_ANIM);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run(cfg: Config, state: Arc<SharedState>, dpi_mode: &str) -> windows::core::Result<()> {
    let scale = common::dpi_scale();
    let renderer = D2DRenderer::new(scale)?;

    let (_, _, pw, ph) = WindowCtx::monitor_bounds_near(POINT { x: 0, y: 0 });
    let default_x = pw - renderer.m.win_w - (20.0 * scale).round() as i32;
    let default_y = ph - renderer.m.win_h - (96.0 * scale).round() as i32;
    let init_pos = match (cfg.x, cfg.y) {
        (Some(x), Some(y)) => (x, y),
        _ => (default_x, default_y),
    };
    let init_anim = if state.is_enabled() { 1.0 } else { 0.0 };

    unsafe {
        let cur_arrow = LoadCursorW(HINSTANCE::default(), IDC_ARROW)?;
        let cur_hand = LoadCursorW(HINSTANCE::default(), IDC_HAND)?;
        let cur_move = LoadCursorW(HINSTANCE::default(), IDC_SIZEALL)?;

        let mut ctx = Box::new(WindowCtx {
            cfg,
            state: state.clone(),
            renderer,
            pos: init_pos,
            anim_pos: init_anim,
            anim_from: init_anim,
            anim_to: init_anim,
            anim_t0: None,
            hover_author: false,
            tracking_leave: false,
            press_root: (0, 0),
            press_win: init_pos,
            press_moved: false,
            pressed: false,
            press_zone: HitZone::None,
            current_cursor: cur_arrow,
            cur_arrow,
            cur_hand,
            cur_move,
        });
        ctx.clamp_into_desktop();

        let hinstance: HINSTANCE = GetModuleHandleW(PCWSTR::null())?.into();
        let class_name = to_wide("LeagueAutoAcceptD2DClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let title_w = to_wide(APP_LABEL);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_POPUP,
            ctx.pos.0,
            ctx.pos.1,
            ctx.renderer.m.win_w,
            ctx.renderer.m.win_h,
            HWND::default(),
            None,
            hinstance,
            Some(&mut *ctx as *mut WindowCtx as *const c_void),
        )?;

        // 若上次保存坐标落在不同缩放比的副屏上，创建后立即按该屏真实 DPI 校准一次
        let actual_dpi = GetDpiForWindow(hwnd);
        if actual_dpi > 0 {
            let actual_scale = actual_dpi as f32 / 96.0;
            if (actual_scale - ctx.renderer.m.s).abs() > 0.01
                && ctx.renderer.rebuild_surface(actual_scale).is_ok()
            {
                ctx.clamp_into_desktop();
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    ctx.pos.0,
                    ctx.pos.1,
                    ctx.renderer.m.win_w,
                    ctx.renderer.m.win_h,
                    SWP_NOACTIVATE,
                );
                ctx.renderer
                    .present(hwnd, ctx.pos.0, ctx.pos.1, ctx.anim_pos, ctx.hover_author);
            }
        }

        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        log(&format!(
            "界面启动(Rust+D2D) dpi={dpi_mode} scale={:.2} 开关={}",
            ctx.renderer.m.s,
            state.is_enabled()
        ));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // 若因外部投递 WM_QUIT 提前退出循环而窗口尚未销毁，必须在释放 Box<WindowCtx> 前清空回调指针
        if IsWindow(hwnd).as_bool() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_d2d_offscreen_render_and_hit_zones() {
        let mut r = D2DRenderer::new(1.25).expect("D2D renderer init");
        assert_eq!((r.m.card_w, r.m.card_h), (265, 78));

        r.render_frame(1.0, false).expect("render ON");
        let snap_on = r.snapshot_rgba();
        r.render_frame(1.0, true).expect("render HOVER");
        let snap_hov = r.snapshot_rgba();
        assert_ne!(snap_on, snap_hov);

        r.render_frame(0.0, false).expect("render OFF");
        let snap_off = r.snapshot_rgba();
        assert_ne!(snap_on, snap_off);

        let pad = r.m.pad;
        let tx = pad + (r.m.tx + r.m.track_w * 0.5) as i32;
        let ty = pad + (r.m.ty + r.m.track_h * 0.5) as i32;
        assert_eq!(r.m.hit_test(tx, ty), HitZone::Toggle);

        let ax = pad + (r.m.chip_x + r.m.chip_w * 0.5) as i32;
        let ay = pad + (r.m.chip_y + r.m.chip_h * 0.5) as i32;
        assert_eq!(r.m.hit_test(ax, ay), HitZone::Author);

        assert_eq!(r.m.hit_test(pad + 20, ty), HitZone::Drag);
        assert_eq!(r.m.hit_test(2, 2), HitZone::None);
    }
}
