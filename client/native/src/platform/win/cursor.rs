//! Read the desktop cursor without moving it or modifying its visibility.
use super::*;
use crate::platform::SystemPointer;
use qzoj_proto::CursorShape;

#[repr(C)]
struct Bitmap {
    kind: i32, width: i32, height: i32, stride: i32,
    planes: u16, bits_per_pixel: u16, bits: *mut c_void,
}

#[link(name = "gdi32")]
extern "system" {
    fn GetObjectW(obj: *mut c_void, size: i32, bitmap: *mut Bitmap) -> i32;
    fn CreateDIBSection(dc: *mut c_void, info: *const BitmapInfo, usage: u32, bits: *mut *mut u8, section: *mut c_void, offset: u32) -> *mut c_void;
    fn GdiFlush() -> i32;
}
#[link(name = "user32")]
extern "system" { fn GetAsyncKeyState(key: i32) -> i16; }

pub fn sample_cursor(previous: usize, previous_buttons: u8) -> (SystemPointer, Option<CursorShape>) {
    unsafe {
        let mut info: CursorInfo = std::mem::zeroed();
        info.size = std::mem::size_of::<CursorInfo>() as u32;
        if GetCursorInfo(&mut info) == 0 { return (SystemPointer::default(), None); }
        let handle = info.cursor as usize;
        let mut buttons = 0;
        for (bit, vk) in [1, 4, 2].iter().enumerate() {
            if GetAsyncKeyState(*vk) < 0 { buttons |= 1 << bit; }
        }
        let changed = handle != previous || buttons != previous_buttons;
        let shape = if handle != 0 && changed { read_shape(info.cursor) } else { None };
        (SystemPointer {
            x: info.x.saturating_sub(GetSystemMetrics(SM_XVIRTUALSCREEN)),
            y: info.y.saturating_sub(GetSystemMetrics(SM_YVIRTUALSCREEN)),
            visible: info.flags == 1 && handle != 0 && (handle == previous || shape.is_some()),
            buttons, handle,
        }, shape)
    }
}

pub(super) unsafe fn read_shape(handle: *mut c_void) -> Option<CursorShape> {
    let mut icon: IconInfo = std::mem::zeroed();
    if GetIconInfo(handle, &mut icon) == 0 { return None; }
    let mono = icon.color.is_null();
    let mut bitmap: Bitmap = std::mem::zeroed();
    let ok = GetObjectW(if mono {icon.mask} else {icon.color}, std::mem::size_of::<Bitmap>() as i32, &mut bitmap);
    if !icon.mask.is_null() { DeleteObject(icon.mask); }
    if !mono { DeleteObject(icon.color); }
    if ok == 0 { return None; }
    let height = if mono { bitmap.height / 2 } else { bitmap.height };
    let width = bitmap.width;
    if !(1..=128).contains(&width) || !(1..=128).contains(&height) { return None; }
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    if dc.is_null() { return None; }
    let mut bi: BitmapInfo = std::mem::zeroed();
    bi.header.size = std::mem::size_of::<BitmapInfoHeader>() as u32;
    bi.header.width = width;
    bi.header.height = -height;
    bi.header.planes = 1;
    bi.header.bit_count = 32;
    let mut bits = std::ptr::null_mut();
    let dib = CreateDIBSection(dc, &bi, 0, &mut bits, std::ptr::null_mut(), 0);
    if dib.is_null() || bits.is_null() {
        if !dib.is_null() { DeleteObject(dib); }
        DeleteDC(dc);
        return None;
    }
    let old = SelectObject(dc, dib);
    if old.is_null() { DeleteObject(dib); DeleteDC(dc); return None; }
    let len = (width * height * 4) as usize;
    // Two backgrounds recover coverage for alpha and monochrome AND-mask cursors.
    let render = |background| {
        std::ptr::write_bytes(bits, background, len);
        let ok = DrawIconEx(dc, 0, 0, handle, width, height, 0, std::ptr::null_mut(), 3);
        GdiFlush();
        (ok != 0).then(|| std::slice::from_raw_parts(bits, len).to_vec())
    };
    let black = render(0);
    let white = render(255);
    let probe = render(0x5a);
    SelectObject(dc, old);
    DeleteObject(dib);
    DeleteDC(dc);
    let mut rgba = black?;
    for ((dark, light), mid) in rgba.chunks_exact_mut(4).zip(white?.chunks_exact(4)).zip(probe?.chunks_exact(4)) {
        if (0..3).all(|i| light[i] == !dark[i] && mid[i] == (dark[i] ^ 0x5a)) {
            dark.swap(0, 2);
            dark[3] = 0;
            continue;
        }
        let alpha = 255 - light[0].saturating_sub(dark[0]);
        for ch in &mut dark[..3] {
            *ch = if alpha == 0 { 0 } else { ((u32::from(*ch) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8 };
        }
        dark.swap(0, 2);
        dark[3] = alpha;
    }
    let shape = CursorShape { width: width as u16, height: height as u16, hot_x: icon.hotspot_x as u16, hot_y: icon.hotspot_y as u16, rgba };
    shape.valid().then_some(shape)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_cursor_preserves_straight_alpha_and_hotspot() {
        #[link(name = "gdi32")]
        extern "system" {
            fn CreateBitmap(w: i32, h: i32, planes: u32, depth: u32, pixels: *const u8) -> *mut c_void;
        }
        #[link(name = "user32")]
        extern "system" {
            fn CreateIconIndirect(info: *const IconInfo) -> *mut c_void;
            fn DestroyCursor(cursor: *mut c_void) -> i32;
        }
        unsafe {
            let mut info: BitmapInfo = std::mem::zeroed();
            info.header.size = std::mem::size_of::<BitmapInfoHeader>() as u32;
            info.header.width = 2;
            info.header.height = -2;
            info.header.planes = 1;
            info.header.bit_count = 32;
            let mut bits = std::ptr::null_mut();
            let color = CreateDIBSection(std::ptr::null_mut(), &info, 0, &mut bits, std::ptr::null_mut(), 0);
            assert!(!color.is_null());
            let bgra = [30,60,90,255, 16,32,64,128, 0,0,0,0, 127,127,127,254];
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits, bgra.len());
            let mask = CreateBitmap(2, 2, 1, 1, [0u8;4].as_ptr());
            let icon = CreateIconIndirect(&IconInfo { is_icon: 0, hotspot_x: 1, hotspot_y: 0, mask, color });
            DeleteObject(mask);
            assert!(!icon.is_null());
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let old = SelectObject(dc, color);
            std::ptr::write_bytes(bits, 0, bgra.len());
            assert_ne!(DrawIconEx(dc, 0, 0, icon, 2, 2, 0, std::ptr::null_mut(), 3), 0);
            GdiFlush();
            let rendered = std::slice::from_raw_parts(bits, bgra.len()).to_vec();
            SelectObject(dc, old);
            DeleteDC(dc);
            DeleteObject(color);
            let shape = read_shape(icon).expect("color cursor");
            DestroyCursor(icon);
            assert_eq!((shape.width, shape.height, shape.hot_x, shape.hot_y), (2,2,1,0));
            for ((rgba, source), reference) in shape.rgba.chunks_exact(4).zip(bgra.chunks_exact(4)).zip(rendered.chunks_exact(4)) {
                assert_eq!(rgba[3], source[3]);
                for c in 0..3 {
                    let premultiplied = (u32::from(rgba[c]) * u32::from(rgba[3]) + 127) / 255;
                    assert_eq!(premultiplied, u32::from(reference[2-c]), "rgba={rgba:?} channel={c}");
                }
            }
        }
    }
}
