// cpui 0.4.3 gates JPEG and WebP behind optional dependencies. Use the
// platform codecs on the download threads when those features are absent.
use cpui::Bitmap;

fn pixel_len(w: usize, h: usize) -> Option<usize> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 {
        return None;
    }
    Some(w * h * 4)
}

#[cfg(any(windows, target_os = "macos"))]
fn pixel_buffer(w: usize, h: usize) -> Option<Vec<u8>> {
    let len = pixel_len(w, h)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).ok()?;
    pixels.resize(len, 0);
    Some(pixels)
}

#[test]
fn invalid_images() {
    for (w, h) in [(0, 1), (1, 0), (30000, 30000), (2049, 1), (1, 2049)] {
        assert!(pixel_len(w, h).is_none());
    }
    assert_eq!(pixel_len(2048, 2048), Some(16777216));
    for bytes in [
        &b"\x89PNG\r\n\x1a\n"[..],
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0u0\0\0u0",
        b"\xff\xd8\xff",
        b"\xff\xd8\xff\xc0\0\x0b\x08u0u0\x01\x01\x11\0\xff\xd9",
    ] {
        assert!(decode_bitmap(bytes).is_none());
    }
}

pub(super) fn decode_bitmap(bytes: &[u8]) -> Option<Bitmap> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        pixel_len(w as usize, h as usize)?;
        return Bitmap::from_png(bytes).ok();
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff])
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
    {
        return native(bytes);
    }
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
fn native(_: &[u8]) -> Option<Bitmap> {
    None
}

#[cfg(target_os = "macos")]
fn native(bytes: &[u8]) -> Option<Bitmap> {
    use std::{ffi::c_void, ptr::null_mut};
    type Ref = *mut c_void;
    #[repr(C)]
    struct Rect(f64, f64, f64, f64);
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreate(allocator: Ref, data: *const u8, len: isize) -> Ref;
        fn CFRelease(object: Ref);
        fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
        fn CFNumberGetValue(number: Ref, kind: isize, value: *mut i64) -> u8;
    }
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
        static kCGImagePropertyPixelWidth: Ref;
        static kCGImagePropertyPixelHeight: Ref;
        fn CGImageSourceCopyPropertiesAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
        fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGBitmapContextCreate(
            data: *mut u8,
            w: usize,
            h: usize,
            bits: usize,
            stride: usize,
            space: Ref,
            info: u32,
        ) -> Ref;
        fn CGContextDrawImage(ctx: Ref, rect: Rect, image: Ref);
    }
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }
    let own = |p: Ref| (!p.is_null()).then(|| Owned(p));
    // Each Create result holds one reference. Drop the context before moving its backing buffer.
    unsafe {
        let data = own(CFDataCreate(
            null_mut(),
            bytes.as_ptr(),
            bytes.len().try_into().ok()?,
        ))?;
        let source = own(CGImageSourceCreateWithData(data.0, null_mut()))?;
        let props = own(CGImageSourceCopyPropertiesAtIndex(source.0, 0, null_mut()))?;
        let dimension = |key| {
            let number = CFDictionaryGetValue(props.0, key);
            let mut value = 0;
            // kCFNumberSInt64Type
            if number.is_null() || CFNumberGetValue(number, 4, &mut value) == 0 {
                return None;
            }
            usize::try_from(value).ok()
        };
        pixel_len(
            dimension(kCGImagePropertyPixelWidth)?,
            dimension(kCGImagePropertyPixelHeight)?,
        )?;
        let image = own(CGImageSourceCreateImageAtIndex(source.0, 0, null_mut()))?;
        let (w, h) = (CGImageGetWidth(image.0), CGImageGetHeight(image.0));
        let space = own(CGColorSpaceCreateDeviceRGB())?;
        let stride = w.checked_mul(4)?;
        let mut pixels = pixel_buffer(w, h)?;
        let ctx = own(CGBitmapContextCreate(
            pixels.as_mut_ptr(),
            w,
            h,
            8,
            stride,
            space.0,
            1,
        ))?;
        CGContextDrawImage(ctx.0, Rect(0., 0., w as f64, h as f64), image.0);
        drop(ctx);
        // kCGImageAlphaPremultipliedLast -> straight RGBA.
        for p in pixels.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Bitmap::from_rgba(w.try_into().ok()?, h.try_into().ok()?, pixels)
    }
}

#[cfg(windows)]
fn native(bytes: &[u8]) -> Option<Bitmap> {
    use std::{ffi::c_void, ptr::null_mut};
    type Ref = *mut c_void;
    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    const RGBA: Guid = Guid(
        0xf5c7ad2d,
        0x6a8d,
        0x43dd,
        [0xa7, 0xa8, 0xa2, 0x99, 0x35, 0x26, 0x1a, 0xe9],
    );
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: Ref, flags: u32) -> i32;
        fn CoUninitialize();
    }
    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn SHCreateMemStream(data: *const u8, len: u32) -> Ref;
    }
    #[link(name = "windowscodecs")]
    unsafe extern "system" {
        fn WICCreateImagingFactory_Proxy(version: u32, out: *mut Ref) -> i32;
        fn IWICImagingFactory_CreateDecoderFromStream_Proxy(
            factory: Ref,
            stream: Ref,
            vendor: Ref,
            options: u32,
            out: *mut Ref,
        ) -> i32;
        fn IWICBitmapDecoder_GetFrame_Proxy(decoder: Ref, index: u32, out: *mut Ref) -> i32;
        fn WICConvertBitmapSource(format: *const Guid, source: Ref, out: *mut Ref) -> i32;
        fn IWICBitmapSource_GetSize_Proxy(source: Ref, w: *mut u32, h: *mut u32) -> i32;
        fn IWICBitmapSource_CopyPixels_Proxy(
            source: Ref,
            rect: Ref,
            stride: u32,
            len: u32,
            data: *mut u8,
        ) -> i32;
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            // IUnknown::Release is slot 2 on every COM interface.
            type Release = unsafe extern "system" fn(Ref) -> u32;
            unsafe {
                let table = *self.0.cast::<*const Release>();
                (*table.add(2))(self.0);
            }
        }
    }
    fn create(f: impl FnOnce(*mut Ref) -> i32) -> Option<Owned> {
        let mut p = null_mut();
        (f(&mut p) >= 0 && !p.is_null()).then(|| Owned(p))
    }
    // Worker-local COM objects stay alive through CopyPixels and drop in reverse order.
    unsafe {
        let _apartment = match CoInitializeEx(null_mut(), 0) {
            0 | 1 => Some(Apartment),
            -2147417850 => None, // RPC_E_CHANGED_MODE: already initialized as STA
            _ => return None,
        };
        let stream = SHCreateMemStream(bytes.as_ptr(), bytes.len().try_into().ok()?);
        if stream.is_null() {
            return None;
        }
        let stream = Owned(stream);
        let factory = create(|out| WICCreateImagingFactory_Proxy(0x236, out))?;
        let decoder = create(|out| {
            IWICImagingFactory_CreateDecoderFromStream_Proxy(
                factory.0,
                stream.0,
                null_mut(),
                0,
                out,
            )
        })?;
        let frame = create(|out| IWICBitmapDecoder_GetFrame_Proxy(decoder.0, 0, out))?;
        let (mut w, mut h) = (0, 0);
        if IWICBitmapSource_GetSize_Proxy(frame.0, &mut w, &mut h) < 0 {
            return None;
        }
        let stride = w.checked_mul(4)?;
        let len = stride.checked_mul(h)?;
        let mut pixels = pixel_buffer(w as usize, h as usize)?;
        let source = create(|out| WICConvertBitmapSource(&RGBA, frame.0, out))?;
        if IWICBitmapSource_CopyPixels_Proxy(source.0, null_mut(), stride, len, pixels.as_mut_ptr())
            < 0
        {
            return None;
        }
        Bitmap::from_rgba(w, h, pixels)
    }
}
