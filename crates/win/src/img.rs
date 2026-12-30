//! Image helpers on Windows' own codecs (WinRT `BitmapDecoder` / `BitmapEncoder`) and shell
//! icons (`IShellItemImageFactory`). Callers must be on a thread with WinRT / COM initialised.

use std::ffi::c_void;

use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapInterpolationMode, BitmapPixelFormat,
    BitmapTransform, ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::Streams::{DataReader, DataWriter, IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HGDIOBJ,
    ReleaseDC,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::core::{HSTRING, Interface};

/// How big the decoded pixels come out.
#[derive(Clone, Copy)]
pub(crate) enum Scale {
    /// Exactly this square (stored icons are squares already).
    Exact(u32),
    /// Scaled down (keeping the shape) only when the longer side exceeds this.
    Max(u32),
    /// As stored.
    Full,
    /// As stored, unless it has more pixels than this: then it is not decoded at all.
    FullUpTo(u64),
}

/// Decodes an image to straight RGBA: (pixels, width, height).
pub(crate) fn decode_stream(stream: &IRandomAccessStream, scale: Scale) -> Option<(Vec<u8>, u32, u32)> {
    let dec = BitmapDecoder::CreateAsync(stream).and_then(|op| op.join()).ok()?;
    let (w, h) = (dec.PixelWidth().ok()?, dec.PixelHeight().ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    let (sw, sh) = match scale {
        Scale::Exact(s) => (s, s),
        Scale::Max(m) => {
            let k = (m as f64 / w.max(h) as f64).min(1.0);
            (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
        }
        Scale::FullUpTo(n) if w as u64 * h as u64 > n => return None,
        Scale::Full | Scale::FullUpTo(_) => (w, h),
    };
    let t = BitmapTransform::new().ok()?;
    if (sw, sh) != (w, h) {
        t.SetScaledWidth(sw).ok()?;
        t.SetScaledHeight(sh).ok()?;
        t.SetInterpolationMode(BitmapInterpolationMode::Fant).ok()?;
    }
    let data = dec
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &t,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .and_then(|op| op.join())
        .ok()?
        .DetachPixelData()
        .ok()?;
    (data.len() == (sw as usize * sh as usize * 4)).then(|| (data.to_vec(), sw, sh))
}

/// [`decode_stream`] for an encoded image in memory (PNG, BMP, ...).
pub(crate) fn decode_bytes(bytes: &[u8], scale: Scale) -> Option<(Vec<u8>, u32, u32)> {
    let mem = InMemoryRandomAccessStream::new().ok()?;
    let wr = DataWriter::CreateDataWriter(&mem.GetOutputStreamAt(0).ok()?).ok()?;
    wr.WriteBytes(bytes).ok()?;
    wr.StoreAsync().and_then(|op| op.join()).ok()?;
    let _ = wr.DetachStream();
    let stream: IRandomAccessStream = mem.cast().ok()?;
    stream.Seek(0).ok()?;
    decode_stream(&stream, scale)
}

/// An icon file (ICO, PNG, ...) as a `side` px square of straight RGBA, made from its biggest
/// frame: an `.ico` holds several sizes and the decoder's default frame is often the 16 px one.
/// `side` 0 keeps the frame's own size, capped at `max`. Windows' Fant filter scales both ways,
/// so a 16 px icon grows smoothly instead of in blocks.
pub(crate) fn decode_icon(bytes: &[u8], side: u32, max: u32) -> Option<(Vec<u8>, u32)> {
    let mem = InMemoryRandomAccessStream::new().ok()?;
    let wr = DataWriter::CreateDataWriter(&mem.GetOutputStreamAt(0).ok()?).ok()?;
    wr.WriteBytes(bytes).ok()?;
    wr.StoreAsync().and_then(|op| op.join()).ok()?;
    let _ = wr.DetachStream();
    let stream: IRandomAccessStream = mem.cast().ok()?;
    stream.Seek(0).ok()?;
    let dec = BitmapDecoder::CreateAsync(&stream).and_then(|op| op.join()).ok()?;
    // Icon files hold a handful of sizes; an animated GIF may hold hundreds of frames.
    let n = dec.FrameCount().ok()?.clamp(1, 16);
    let mut best = None;
    let mut best_px = 0u64;
    for i in 0..n {
        let Ok(f) = dec.GetFrameAsync(i).and_then(|op| op.join()) else { continue };
        let (w, h) = (f.PixelWidth().unwrap_or(0), f.PixelHeight().unwrap_or(0));
        if w as u64 * h as u64 > best_px {
            best_px = w as u64 * h as u64;
            best = Some((f, w.max(h)));
        }
    }
    let (frame, long) = best?;
    let side = if side == 0 { long.min(max) } else { side }.max(1);
    let t = BitmapTransform::new().ok()?;
    t.SetScaledWidth(side).ok()?;
    t.SetScaledHeight(side).ok()?;
    t.SetInterpolationMode(BitmapInterpolationMode::Fant).ok()?;
    let data = frame
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &t,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .and_then(|op| op.join())
        .ok()?
        .DetachPixelData()
        .ok()?;
    (data.len() == side as usize * side as usize * 4).then(|| (data.to_vec(), side))
}

/// A picture from the network as a square of `side` px; may run on any thread.
pub fn decode_square(bytes: &[u8], side: u32) -> Option<adacik_core::event::Pixels> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    // SAFETY: COM for the decoder on this thread, released again when this call got it.
    let ours = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let got = decode_bytes(bytes, Scale::Exact(side));
    if ours {
        // SAFETY: balances the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    got.map(|(rgba, w, h)| adacik_core::event::Pixels { w, h, rgba })
}

/// PNG of a straight-RGBA image.
pub(crate) fn encode_png(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let mem = InMemoryRandomAccessStream::new().ok()?;
    let stream: IRandomAccessStream = mem.cast().ok()?;
    let enc = BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId().ok()?, &stream).and_then(|op| op.join()).ok()?;
    enc.SetPixelData(BitmapPixelFormat::Rgba8, BitmapAlphaMode::Straight, w, h, 96.0, 96.0, rgba).ok()?;
    enc.FlushAsync().and_then(|op| op.join()).ok()?;
    let len = stream.Size().ok()? as u32;
    let rd = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    rd.LoadAsync(len).and_then(|op| op.join()).ok()?;
    let mut buf = vec![0u8; len as usize];
    rd.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

/// What the shell draws for an item (a file, a folder, `shell:AppsFolder\<aid>`), `px` square.
/// `icon_only`: the item's icon, never a content thumbnail (a photo would show itself otherwise).
pub(crate) fn shell_image(path: &HSTRING, px: u32, icon_only: bool) -> Option<(Vec<u8>, u32, u32)> {
    let flags = if icon_only { SIIGBF(SIIGBF_BIGGERSIZEOK.0 | SIIGBF_ICONONLY.0) } else { SIIGBF_BIGGERSIZEOK };
    shell_bitmap(path, px, px, flags)
}

/// Like [`shell_image`], but scaled by the shell to fit inside `w` x `h` (keeping its shape), so
/// it can be drawn 1:1: the software renderer's own downscaling only samples 2x2 source pixels.
pub(crate) fn shell_image_fit(path: &HSTRING, w: u32, h: u32, icon_only: bool) -> Option<(Vec<u8>, u32, u32)> {
    // SIIGBF_RESIZETOFIT is 0: shrink (or grow) to fit, aspect kept.
    let flags = if icon_only { SIIGBF_ICONONLY } else { SIIGBF(0) };
    shell_bitmap(path, w, h, flags)
}

fn shell_bitmap(path: &HSTRING, w: u32, h: u32, flags: SIIGBF) -> Option<(Vec<u8>, u32, u32)> {
    // SAFETY: COM calls on the caller's COM thread; the bitmap is ours and deleted below.
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(path, None).ok()?;
        let hb = f.GetImage(SIZE { cx: w as i32, cy: h as i32 }, flags).ok()?;
        let obj = HGDIOBJ(hb.0);
        let mut bm = BITMAP::default();
        let got = GetObjectW(obj, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
        let out = (|| {
            if got == 0 || bm.bmWidth <= 0 || bm.bmHeight == 0 || bm.bmBitsPixel != 32 {
                return None;
            }
            let (w, h) = (bm.bmWidth as usize, bm.bmHeight.unsigned_abs() as usize);
            // Copied out by GDI, top row first (negative height). The shell stores rows in either
            // order (thumbnails and icons differ, even two sizes of one file) and the bitmap's own
            // header claims bottom-up for both; only GDI knows which it is.
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; w * h * 4];
            let dc = GetDC(None);
            let rows = GetDIBits(dc, hb, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
            ReleaseDC(None, dc);
            if rows != h as i32 {
                return None;
            }
            // BGRA -> RGBA
            px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            unpremultiply(&mut px);
            Some((px, w as u32, h as u32))
        })();
        let _ = DeleteObject(obj);
        out
    }
}

/// Shell bitmaps carry premultiplied alpha (they are made for AlphaBlend); turn it straight when
/// the data is consistent with that. An image without any alpha gets it opaque.
pub(crate) fn unpremultiply(px: &mut [u8]) {
    if px.chunks(4).all(|p| p[3] == 0) {
        px.chunks_mut(4).for_each(|p| p[3] = 255);
        return;
    }
    if !px.chunks(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]) {
        return;
    }
    for p in px.chunks_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shell hands bitmaps over with their rows in either order, whatever the header says.
    #[test]
    fn shell_pictures_are_upright() {
        crate::ocr::winrt();
        let dir = std::env::temp_dir().join(format!("adacik-upright-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (w, h) in [(16u32, 12u32), (60, 40), (300, 180), (400, 1000)] {
            // red on top, blue below
            let px: Vec<u8> =
                (0..h).flat_map(|y| (0..w).flat_map(move |_| if y < h / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] })).collect();
            let f = dir.join(format!("{w}x{h}.png"));
            std::fs::write(&f, encode_png(&px, w, h).unwrap()).unwrap();
            let p = HSTRING::from(f.as_path());
            for side in [24, 88] {
                // twice: made fresh, then from the shell's cache
                for _ in 0..2 {
                    for got in [shell_image_fit(&p, side, side, false), shell_image(&p, side, false)] {
                        let (rgba, gw, gh) = got.unwrap();
                        let at = |y: u32| &rgba[((y * gw + gw / 2) * 4) as usize..][..3];
                        assert!(at(1)[0] > at(1)[2], "{w}x{h} at {side}: top is {:?}", at(1));
                        assert!(at(gh - 2)[2] > at(gh - 2)[0], "{w}x{h} at {side}: bottom is {:?}", at(gh - 2));
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn premultiplied_shell_pixels() {
        let mut p = vec![64, 32, 0, 128, 0, 0, 0, 0];
        unpremultiply(&mut p);
        assert_eq!(p, vec![128, 64, 0, 128, 0, 0, 0, 0]);
        let mut q = vec![10, 20, 30, 0];
        unpremultiply(&mut q);
        assert_eq!(q, vec![10, 20, 30, 255]);
    }
}

/// Accent colour of the current desktop wallpaper (main.js `accent:wall`), `None` when there is
/// no wallpaper copy or it has no vivid colour. Windows keeps a decoded copy of the current
/// wallpaper (also for slideshows / Spotlight) in `Themes\TranscodedWallpaper`. Blocks for the
/// decode (a 4K picture takes a while): call it off the UI thread.
pub fn wallpaper_accent() -> Option<u32> {
    let dir = std::env::var_os("APPDATA")?;
    let file = std::path::Path::new(&dir).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
    let bytes = std::fs::read(file).ok()?;
    crate::ocr::winrt();
    // The reference samples a 96 px wide copy; here the longer side is 96 px (same histogram
    // shares, fewer pixels for portrait pictures).
    let (px, _, _) = decode_bytes(&bytes, Scale::Max(96))?;
    adacik_core::accent::from_rgba(&px)
}
