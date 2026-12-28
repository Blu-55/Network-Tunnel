//! Icon helpers: the Network Tunnel application icon (the same artwork as the
//! executable icon) in green (tunnel on) or muted gray (off) form for the
//! window, title bar and tray, HICON creation, and extraction of an
//! executable's icon through the Windows Shell for the selected-apps list.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDIBits,
    GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetIconInfo, LoadImageW, HICON, ICONINFO, IMAGE_ICON,
    LR_DEFAULTCOLOR,
};

const GREEN: [u8; 3] = [34, 197, 94];
const GRAY: [u8; 3] = [112, 112, 112];
/// Numeric resource ID of the icon linked into the executable by
/// `windows-resources.rs` (`1 ICON ...`).
const APP_ICON_ID: usize = 1;

/// Returns the Network Tunnel application icon at `size` as straight-alpha
/// RGBA pixels. The green artwork matches the executable icon; when the
/// tunnel is off it is converted to muted gray.
pub fn logo_rgba(size: u32, on: bool) -> Vec<u8> {
    let size = size.max(8);
    if let Some(mut rgba) = app_icon_rgba(size) {
        if !on {
            muted_rgba(&mut rgba);
        }
        return rgba;
    }
    power_badge_rgba(size, on)
}

/// Loads the embedded application icon (resource ID 1) at the requested
/// size through the Windows image loader.
fn app_icon_rgba(size: u32) -> Option<Vec<u8>> {
    if size > 256 {
        return None;
    }
    // SAFETY: GetModuleHandleW(None) returns the main module handle.
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    let instance = HINSTANCE(module.0);
    // SAFETY: the resource ID is the icon linked into this executable and
    // `size` was range-checked; LoadImageW returns an owned icon handle.
    let handle = unsafe {
        LoadImageW(
            instance,
            PCWSTR(APP_ICON_ID as *const u16),
            IMAGE_ICON,
            size as i32,
            size as i32,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()?;
    let icon = HICON(handle.0);
    let rgba = hicon_to_rgba(icon, size);
    // SAFETY: LoadImageW returned an owned icon handle that is no longer used.
    unsafe {
        let _ = DestroyIcon(icon);
    }
    rgba
}

/// Converts RGB to muted grayscale while preserving icon transparency.
fn muted_rgba(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let luma = 0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]);
        let gray = (luma * 0.82).round().clamp(0.0, 255.0) as u8;
        px[0] = gray;
        px[1] = gray;
        px[2] = gray;
    }
}

/// Fallback circular state badge, used only if the executable icon resource
/// cannot be loaded.
fn power_badge_rgba(size: u32, on: bool) -> Vec<u8> {
    let n = size.max(8);
    let s = n as f32;
    let c = s / 2.0;
    let radius = s / 2.0 - 1.0;
    let ring_r = 0.22 * s;
    let ring_t = 0.095 * s;
    let bg = if on { GREEN } else { GRAY };
    let mut out = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let d = (dx * dx + dy * dy).sqrt();
            let idx = ((y * n + x) * 4) as usize;
            let cover = (radius + 0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            // White power glyph: broken ring plus vertical stem at the top.
            let ring = (ring_t / 2.0 + 0.5 - (d - ring_r).abs()).clamp(0.0, 1.0);
            let angle = dy.atan2(dx).to_degrees();
            let in_arc = (-55.0..=235.0).contains(&angle);
            let stem = (ring_t / 2.0 + 0.5 - dx.abs()).clamp(0.0, 1.0)
                * (dy >= -1.2 * ring_r && dy <= -0.15 * ring_r) as u8 as f32;
            let white = ring * (in_arc as u8 as f32) + stem;
            let w = white.clamp(0.0, 1.0);
            let blend = |bgc: u8| -> u8 { (bgc as f32 * (1.0 - w) + 255.0 * w).round() as u8 };
            out[idx] = blend(bg[0]);
            out[idx + 1] = blend(bg[1]);
            out[idx + 2] = blend(bg[2]);
            out[idx + 3] = (cover * 255.0).round() as u8;
        }
    }
    out
}

/// Builds a 32-bit HICON from straight-alpha RGBA pixels. The caller owns the
/// returned HICON and frees it with `DestroyIcon`.
pub fn create_hicon(rgba: &[u8], size: u32) -> Option<HICON> {
    if rgba.len() != (size * size * 4) as usize || size == 0 || size > 256 {
        return None;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: null HDC asks for a screen-compatible DIB; bmi and bits are valid.
    let color =
        unsafe { CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .ok()?;
    if bits.is_null() {
        // SAFETY: color is an owned bitmap.
        unsafe {
            let _ = DeleteObject(color);
        }
        return None;
    }
    // DIB pixels are BGRA with straight alpha, same memory layout as the icon.
    // SAFETY: CreateDIBSection gave us `size*size*4` writable bytes at `bits`.
    unsafe {
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            dst[i * 4] = px[2];
            dst[i * 4 + 1] = px[1];
            dst[i * 4 + 2] = px[0];
            dst[i * 4 + 3] = px[3];
        }
    }
    // AND mask: all zero (fully determined by the alpha channel).
    let zeros = vec![0u8; (size as usize * size as usize).div_ceil(8)];
    // SAFETY: CreateBitmap only reads the given bits buffer.
    let mask: HBITMAP = unsafe {
        CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            Some(zeros.as_ptr() as *const c_void),
        )
    };
    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    // SAFETY: info references valid bitmaps; CreateIconIndirect copies what it needs.
    let icon = unsafe { CreateIconIndirect(&info) };
    // SAFETY: both bitmaps are owned locally and no longer needed after creation.
    unsafe {
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
    }
    icon.ok()
}

/// Frees a HICON previously created with `create_hicon`.
pub fn destroy_hicon(icon: HICON) {
    // SAFETY: caller passes an owned icon that is not used afterwards.
    unsafe {
        let _ = DestroyIcon(icon);
    }
}

/// Extracts the icon of an executable and converts it to straight-alpha RGBA
/// at the size the Shell reports (usually 32x32 for SHGFI_LARGEICON).
pub fn exe_icon_rgba(path: &str, size: u32) -> Option<Vec<u8>> {
    let mut info = SHFILEINFOW::default();
    let wide_path: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: path is NUL-terminated; info is a valid out struct of the right size.
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide_path.as_ptr()),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok == 0 || info.hIcon.0.is_null() {
        return None;
    }
    let result = hicon_to_rgba(info.hIcon, size);
    // SAFETY: hIcon was returned by SHGetFileInfoW and is owned here.
    unsafe {
        let _ = DestroyIcon(info.hIcon);
    }
    result
}

fn hicon_to_rgba(icon: HICON, target: u32) -> Option<Vec<u8>> {
    let mut ii = ICONINFO::default();
    // SAFETY: icon is valid; ii is an out struct.
    unsafe {
        GetIconInfo(icon, &mut ii).ok()?;
    }
    let bmp = ii.hbmColor;
    // SAFETY: ii.hbmColor is a valid bitmap handle until deleted below.
    let cleanup = |bmp: HBITMAP, mask: HBITMAP| unsafe {
        let _ = DeleteObject(bmp);
        let _ = DeleteObject(mask);
    };
    if bmp.0.is_null() {
        // SAFETY: only the mask is owned.
        unsafe {
            let _ = DeleteObject(ii.hbmMask);
        }
        return None;
    }
    let mut bm = BITMAP::default();
    // SAFETY: bm is a valid out buffer for BITMAP.
    let got = unsafe {
        GetObjectW(
            bmp,
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut BITMAP as *mut c_void),
        )
    };
    if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 || bm.bmWidth > 512 || bm.bmHeight > 512 {
        cleanup(bmp, ii.hbmMask);
        return None;
    }
    let w = bm.bmWidth as u32;
    let h = bm.bmHeight as u32;
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    // SAFETY: null HDC asks for a screen-compatible DC used only for GetDIBits.
    let dc = unsafe { CreateCompatibleDC(HDC::default()) };
    // SAFETY: dc is a valid device context (or null, which GetDIBits tolerates
    // for 32-bpp DIBs); buffers match w*h*4 bytes.
    let lines = unsafe {
        GetDIBits(
            dc,
            bmp,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: dc was created above and is owned here.
    if !dc.0.is_null() {
        unsafe {
            let _ = DeleteDC(dc);
        }
    }
    cleanup(bmp, ii.hbmMask);
    if lines == 0 {
        return None;
    }
    // BGRA -> RGBA. Some icons have an all-zero alpha channel (legacy 24-bit
    // icons stored in 32-bit form); in that case treat non-black pixels as opaque.
    let (pixels, _) = pixels.as_chunks::<4>();
    let any_alpha = pixels.iter().any(|p| p[3] != 0);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for (i, px) in pixels.iter().enumerate() {
        let b = px[0];
        let g = px[1];
        let r = px[2];
        let mut a = px[3];
        if !any_alpha {
            a = if r == 0 && g == 0 && b == 0 { 0 } else { 255 };
        }
        out[i * 4] = r;
        out[i * 4 + 1] = g;
        out[i * 4 + 2] = b;
        out[i * 4 + 3] = a;
    }
    // Resize to the requested size with nearest sampling if it differs.
    if w != target || h != target {
        let mut scaled = vec![0u8; (target * target * 4) as usize];
        for y in 0..target {
            for x in 0..target {
                let sx = (x * w / target).min(w - 1);
                let sy = (y * h / target).min(h - 1);
                let si = ((sy * w + sx) * 4) as usize;
                let di = ((y * target + x) * 4) as usize;
                scaled[di..di + 4].copy_from_slice(&out[si..si + 4]);
            }
        }
        out = scaled;
    }
    Some(out)
}

/// Convenience: icon pixels for a path, or None when the path has no icon.
pub fn path_icon_rgba(path: &str, size: u32) -> Option<Vec<u8>> {
    if !Path::new(path).is_file() {
        return None;
    }
    exe_icon_rgba(path, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muted_pixels_become_neutral_gray_and_alpha_is_untouched() {
        let mut sample = vec![46, 232, 134, 200, 21, 91, 54, 255, 0, 0, 0, 0];
        muted_rgba(&mut sample);
        for px in sample.as_chunks::<4>().0 {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
        }
        assert_eq!((sample[3], sample[7], sample[11]), (200, 255, 0));
        assert!(sample[0] > 120, "green swirl stays light in gray form");
    }

    #[test]
    fn off_logo_is_gray_and_preserves_alpha() {
        for size in [16, 32, 64] {
            let on = logo_rgba(size, true);
            let off = logo_rgba(size, false);
            assert_eq!(on.len(), (size * size * 4) as usize);
            assert_eq!(off.len(), on.len());
            let green = on
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| {
                    p[3] > 0 && p[1] > p[0].saturating_add(40) && p[1] > p[2].saturating_add(40)
                })
                .count();
            assert!(green > 4, "ON icon should show the green artwork");
            assert!(
                off.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[0] == p[1] && p[1] == p[2]),
                "OFF icon should be grayscale"
            );
            let alpha_on: Vec<u8> = on.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            let alpha_off: Vec<u8> = off.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            assert_eq!(alpha_on, alpha_off);
        }
    }
}
