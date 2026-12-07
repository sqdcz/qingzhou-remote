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

pub fn sample_cursor(previous: usize) -> (SystemPointer, Option<CursorShape>) {
    unsafe {
        let mut info: CursorInfo = std::mem::zeroed();
        info.size = std::mem::size_of::<CursorInfo>() as u32;
        if GetCursorInfo(&mut info) == 0 { return (SystemPointer::default(), None); }
        let handle = info.cursor as usize;
        let shape = if handle != 0 && handle != previous { read_shape(info.cursor) } else { None };
        let mut buttons = 0;
        for (bit, vk) in [1, 4, 2].iter().enumerate() {
            if GetAsyncKeyState(*vk) < 0 { buttons |= 1 << bit; }
        }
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
    SelectObject(dc, old);
    DeleteObject(dib);
    DeleteDC(dc);
    let mut rgba = black?;
    for (dark, light) in rgba.chunks_exact_mut(4).zip(white?.chunks_exact(4)) {
        let alpha = 255 - light[0].saturating_sub(dark[0]);
        for ch in &mut dark[..3] {
            *ch = if alpha == 0 { 0 } else { ((u32::from(*ch) * 255) / u32::from(alpha)).min(255) as u8 };
        }
        dark.swap(0, 2);
        dark[3] = alpha;
    }
    let shape = CursorShape { width: width as u16, height: height as u16, hot_x: icon.hotspot_x as u16, hot_y: icon.hotspot_y as u16, rgba };
    shape.valid().then_some(shape)
}
