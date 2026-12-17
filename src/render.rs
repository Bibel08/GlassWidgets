use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_LIGHT,
    FW_NORMAL, FW_SEMIBOLD, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    UpdateLayeredWindow, ULW_ALPHA,
};

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

pub struct GlassCanvas {
    pub w: i32,
    pub h: i32,
    pub pixels: Vec<u32>, // Premultiplied BGRA (0xAARRGGBB in little-endian u32)
}

#[inline]
fn pack_premul(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let af = a as u32;
    let pr = ((r as u32) * af + 127) / 255;
    let pg = ((g as u32) * af + 127) / 255;
    let pb = ((b as u32) * af + 127) / 255;
    (af << 24) | (pr << 16) | (pg << 8) | pb
}

#[inline]
fn blend_over(dst: u32, src_r: u8, src_g: u8, src_b: u8, src_a: u8) -> u32 {
    if src_a == 0 {
        return dst;
    }
    if src_a == 255 {
        return pack_premul(src_r, src_g, src_b, 255);
    }
    let sa = src_a as u32;
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sr = ((src_r as u32) * sa + 127) / 255;
    let sg = ((src_g as u32) * sa + 127) / 255;
    let sb = ((src_b as u32) * sa + 127) / 255;

    let oa = (sa + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

fn sdf_round_rect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = ((x1 - x0) * 0.5 - r).max(0.0);
    let hy = ((y1 - y0) * 0.5 - r).max(0.0);
    let qx = (px - cx).abs() - hx;
    let qy = (py - cy).abs() - hy;
    let out_d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_d = qx.max(qy).min(0.0);
    out_d + in_d - r
}

impl GlassCanvas {
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            pixels: vec![0u32; (w.max(1) * h.max(1)) as usize],
        }
    }

    pub fn draw_glass_card(&mut self, radius: f32) {
        let w = self.w as f32;
        let h = self.h as f32;
        for y in 0..self.h {
            let py = y as f32 + 0.5;
            for x in 0..self.w {
                let px = x as f32 + 0.5;
                let d = sdf_round_rect(px, py, 1.0, 1.0, w - 1.0, h - 1.0, radius);
                if d > 1.0 {
                    continue;
                }
                let cov = (0.5 - d).clamp(0.0, 1.0);
                // Diagonal translucent smoked glass gradient (always see wallpaper cleanly!)
                let t = ((px / w) * 0.55 + (py / h) * 0.45).clamp(0.0, 1.0);
                let mut r = (34.0 * (1.0 - t) + 14.0 * t) as u8;
                let mut g = (44.0 * (1.0 - t) + 18.0 * t) as u8;
                let mut b = (68.0 * (1.0 - t) + 30.0 * t) as u8;
                let mut a = ((128.0 * (1.0 - t) + 146.0 * t) * cov).round() as u8;

                // Subtle crystal rim highlight near border
                if d > -1.4 && d <= 0.6 {
                    let rim_k = (1.0 - ((d + 0.4).abs() / 1.0)).clamp(0.0, 1.0);
                    let rim_a = ((110.0 * (1.0 - t * 0.45)) * rim_k * cov).round() as u8;
                    let idx = (y * self.w + x) as usize;
                    let base = pack_premul(r, g, b, a);
                    self.pixels[idx] = blend_over(base, 255, 255, 255, rim_a);
                    continue;
                }
                // Soft top specular sheen
                if py < 28.0 {
                    let sheen = ((1.0 - py / 28.0) * 20.0) as u8;
                    r = r.saturating_add(sheen);
                    g = g.saturating_add(sheen);
                    b = b.saturating_add(sheen);
                    a = a.saturating_add(sheen / 2);
                }
                self.pixels[(y * self.w + x) as usize] = pack_premul(r, g, b, a);
            }
        }
    }

    pub fn draw_glass_circle_card(&mut self) {
        let cx = self.w as f32 * 0.5;
        let cy = self.h as f32 * 0.5;
        let rad = cx.min(cy) - 2.0;
        for y in 0..self.h {
            let py = y as f32 + 0.5;
            for x in 0..self.w {
                let px = x as f32 + 0.5;
                let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - rad;
                if dist > 1.0 {
                    continue;
                }
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                let t = ((px / self.w as f32) * 0.5 + (py / self.h as f32) * 0.5).clamp(0.0, 1.0);
                let r = (34.0 * (1.0 - t) + 14.0 * t) as u8;
                let g = (44.0 * (1.0 - t) + 18.0 * t) as u8;
                let b = (68.0 * (1.0 - t) + 30.0 * t) as u8;
                let a = ((128.0 * (1.0 - t) + 148.0 * t) * cov).round() as u8;
                let mut col = pack_premul(r, g, b, a);
                if dist > -1.5 && dist <= 0.6 {
                    let rim = (1.0 - ((dist + 0.45).abs() / 1.05)).clamp(0.0, 1.0);
                    col = blend_over(col, 255, 255, 255, (125.0 * rim * cov) as u8);
                }
                self.pixels[(y * self.w + x) as usize] = col;
            }
        }
    }

    pub fn fill_round_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: f32,
        fill: Rgba,
        border: Option<Rgba>,
    ) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        for py_i in y0..y1 {
            let py = py_i as f32 + 0.5;
            for px_i in x0..x1 {
                let px = px_i as f32 + 0.5;
                let d = sdf_round_rect(px, py, x as f32, y as f32, (x + w) as f32, (y + h) as f32, r);
                if d > 1.0 {
                    continue;
                }
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let idx = (py_i * self.w + px_i) as usize;
                let fa = (fill.a as f32 * cov).round() as u8;
                let mut dst = blend_over(self.pixels[idx], fill.r, fill.g, fill.b, fa);
                if let Some(bc) = border {
                    if d > -1.3 && d <= 0.5 {
                        let bk = (1.0 - ((d + 0.4).abs() / 0.9)).clamp(0.0, 1.0);
                        let ba = (bc.a as f32 * bk * cov).round() as u8;
                        dst = blend_over(dst, bc.r, bc.g, bc.b, ba);
                    }
                }
                self.pixels[idx] = dst;
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, rad: f32, fill: Rgba) {
        let x0 = (cx - rad - 2.0).floor().max(0.0) as i32;
        let y0 = (cy - rad - 2.0).floor().max(0.0) as i32;
        let x1 = (cx + rad + 2.0).ceil().min(self.w as f32) as i32;
        let y1 = (cy + rad + 2.0).ceil().min(self.h as f32) as i32;
        for py_i in y0..y1 {
            let py = py_i as f32 + 0.5;
            for px_i in x0..x1 {
                let px = px_i as f32 + 0.5;
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - rad;
                if d > 1.0 {
                    continue;
                }
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let idx = (py_i * self.w + px_i) as usize;
                self.pixels[idx] = blend_over(
                    self.pixels[idx],
                    fill.r,
                    fill.g,
                    fill.b,
                    (fill.a as f32 * cov).round() as u8,
                );
            }
        }
    }

    pub fn draw_line_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, col: Rgba) {
        let half = width * 0.5;
        let min_x = (x0.min(x1) - half - 2.0).floor().max(0.0) as i32;
        let max_x = (x0.max(x1) + half + 2.0).ceil().min(self.w as f32) as i32;
        let min_y = (y0.min(y1) - half - 2.0).floor().max(0.0) as i32;
        let max_y = (y0.max(y1) + half + 2.0).ceil().min(self.h as f32) as i32;
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = (dx * dx + dy * dy).max(1e-5);
        for py_i in min_y..max_y {
            let py = py_i as f32 + 0.5;
            for px_i in min_x..max_x {
                let px = px_i as f32 + 0.5;
                let t = (((px - x0) * dx + (py - y0) * dy) / len_sq).clamp(0.0, 1.0);
                let proj_x = x0 + t * dx;
                let proj_y = y0 + t * dy;
                let d = ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt() - half;
                if d > 1.0 {
                    continue;
                }
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let idx = (py_i * self.w + px_i) as usize;
                self.pixels[idx] = blend_over(
                    self.pixels[idx],
                    col.r,
                    col.g,
                    col.b,
                    (col.a as f32 * cov).round() as u8,
                );
            }
        }
    }

    /// Anti-aliased filled triangle (used for crisp vector Play / Prev / Next media icons)
    pub fn fill_triangle(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32, col: Rgba) {
        let min_x = x0.min(x1).min(x2).floor().max(0.0) as i32 - 1;
        let max_x = x0.max(x1).max(x2).ceil().min(self.w as f32) as i32 + 1;
        let min_y = y0.min(y1).min(y2).floor().max(0.0) as i32 - 1;
        let max_y = y0.max(y1).max(y2).ceil().min(self.h as f32) as i32 + 1;

        let edges = [(x0, y0, x1, y1), (x1, y1, x2, y2), (x2, y2, x0, y0)];
        let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        if area.abs() < 1e-4 {
            return;
        }
        let sign = if area > 0.0 { 1.0 } else { -1.0 };

        for py_i in min_y.max(0)..max_y.min(self.h) {
            let py = py_i as f32 + 0.5;
            for px_i in min_x.max(0)..max_x.min(self.w) {
                let px = px_i as f32 + 0.5;
                let mut min_inside = f32::INFINITY;
                for &(ax, ay, bx, by) in &edges {
                    let ex = bx - ax;
                    let ey = by - ay;
                    let len = (ex * ex + ey * ey).sqrt().max(1e-5);
                    let dist = sign * ((px - ax) * ey - (py - ay) * ex) / len;
                    min_inside = min_inside.min(-dist);
                }
                let cov = (min_inside + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let idx = (py_i * self.w + px_i) as usize;
                self.pixels[idx] = blend_over(
                    self.pixels[idx],
                    col.r,
                    col.g,
                    col.b,
                    (col.a as f32 * cov).round() as u8,
                );
            }
        }
    }

    /// Draws crisp 100% opaque anti-aliased text onto our premultiplied translucent glass canvas!
    pub fn draw_text(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        font_px: i32,
        weight: u32,
        col: Rgba,
        align: u32, // 0=left, 1=center, 2=right
    ) {
        if text.is_empty() || w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB as u32,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !bmp.is_null() && !bits.is_null() {
                let old_bmp = SelectObject(mem_dc, bmp as _);
                let font_name = to_wide(if weight == FW_LIGHT { "Segoe UI Light" } else { "Segoe UI" });
                let font = CreateFontW(
                    -font_px,
                    0,
                    0,
                    0,
                    weight as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    ANTIALIASED_QUALITY as u32,
                    (DEFAULT_PITCH | FF_SWISS) as u32,
                    font_name.as_ptr(),
                );
                let old_font = SelectObject(mem_dc, font as _);
                SetBkMode(mem_dc, TRANSPARENT as i32);
                SetTextColor(mem_dc, 0x00FF_FFFF); // Pure white mask on zeroed black DIB!

                let mut rc = RECT { left: 0, top: 0, right: w, bottom: h };
                let mut wt = to_wide(text);
                let flags = DT_SINGLELINE
                    | DT_VCENTER
                    | DT_END_ELLIPSIS
                    | match align {
                        1 => DT_CENTER,
                        2 => DT_RIGHT,
                        _ => DT_LEFT,
                    };
                DrawTextW(mem_dc, wt.as_mut_ptr(), (wt.len() - 1) as i32, &mut rc, flags);

                let mask = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
                for ty in 0..h {
                    let dy = y + ty;
                    if dy < 0 || dy >= self.h {
                        continue;
                    }
                    for tx in 0..w {
                        let dx = x + tx;
                        if dx < 0 || dx >= self.w {
                            continue;
                        }
                        let m = (mask[(ty * w + tx) as usize] & 0xFF) as u32;
                        if m == 0 {
                            continue;
                        }
                        // Soft 1px drop shadow for razor legibility on bright wallpapers
                        if dx + 1 < self.w && dy + 1 < self.h {
                            let sidx = ((dy + 1) * self.w + (dx + 1)) as usize;
                            let sa = ((m * 130) / 255) as u8;
                            self.pixels[sidx] = blend_over(self.pixels[sidx], 0, 0, 0, sa);
                        }
                        let a = ((m * col.a as u32 + 127) / 255) as u8;
                        let idx = (dy * self.w + dx) as usize;
                        self.pixels[idx] = blend_over(self.pixels[idx], col.r, col.g, col.b, a);
                    }
                }

                SelectObject(mem_dc, old_font);
                DeleteObject(font as _);
                SelectObject(mem_dc, old_bmp);
                DeleteObject(bmp as _);
            }
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }
    }

    pub fn present_to_hwnd(&self, hwnd: HWND) {
        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.w,
                    biHeight: -self.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB as u32,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !bmp.is_null() && !bits.is_null() {
                std::ptr::copy_nonoverlapping(
                    self.pixels.as_ptr(),
                    bits as *mut u32,
                    self.pixels.len(),
                );
                let old = SelectObject(mem_dc, bmp as _);
                let pt_src = POINT { x: 0, y: 0 };
                let sz = SIZE { cx: self.w, cy: self.h };
                let blend = windows_sys::Win32::Graphics::Gdi::BLENDFUNCTION {
                    BlendOp: 0, // AC_SRC_OVER
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: 1, // AC_SRC_ALPHA
                };
                UpdateLayeredWindow(
                    hwnd,
                    screen_dc,
                    std::ptr::null(),
                    &sz,
                    mem_dc,
                    &pt_src,
                    0,
                    &blend,
                    ULW_ALPHA,
                );
                SelectObject(mem_dc, old);
                DeleteObject(bmp as _);
            }
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }
    }
}

pub const W_LIGHT: u32 = FW_LIGHT;
pub const W_REG: u32 = FW_NORMAL;
pub const W_SEMI: u32 = FW_SEMIBOLD;
