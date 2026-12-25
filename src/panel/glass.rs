use super::*;
use std::sync::OnceLock;
fn pane(bg: u32, x: f64, y: f64, w: f64, h: f64, r: f64, tint: u32, opacity: f64) -> u32 {
    let dx = (x - w * 0.5).abs() - w * 0.5 + r;
    let dy = (y - h * 0.5).abs() - h * 0.5 + r;
    let depth = r - dx.max(0.).hypot(dy.max(0.)) - dx.max(dy).min(0.);
    if depth < -0.5 {
        return bg;
    }
    let c = blend(bg, tint, opacity);
    let edge = 0.12 * (1. - depth.clamp(0., 1.));
    blend(bg, blend(c, WHITE, edge), (depth + 0.5).clamp(0., 1.))
}
fn background(x: i32, y: i32, page: u8) -> u32 {
    let (top, height) = match page {
        1 | 2 => (39, 109),
        _ if y < 111 => (39, 70),
        _ => (114, H - 122),
    };
    pane(
        0x101418,
        (x - 8) as f64 + 0.5,
        (y - top) as f64 + 0.5,
        (W - 16) as f64,
        height as f64,
        10.,
        0x262b31,
        0.84,
    )
}
pub(super) fn slider_background() -> u32 {
    background(88, transparency::TOP, 2)
}
static PAGES: [OnceLock<Vec<u32>>; 3] = [const { OnceLock::new() }; 3];
fn page_pixels(page: usize) -> &'static [u32] {
    PAGES[page].get_or_init(|| {
        (0..H)
            .flat_map(|y| (0..W).map(move |x| background(x, y, page as u8)))
            .collect()
    })
}
unsafe fn paint(dc: HDC, width: i32, height: i32, src_width: i32, src_height: i32, pixels: &[u32]) {
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = src_width;
    info.bmiHeader.biHeight = -src_height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    StretchDIBits(
        dc,
        0,
        0,
        width,
        height,
        0,
        0,
        src_width,
        src_height,
        pixels.as_ptr().cast(),
        &info,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}
pub(super) unsafe fn draw(dc: HDC, page: usize) {
    paint(dc, scale(W), scale(H), W, H, page_pixels(page));
}
pub(super) unsafe fn button(d: &DRAWITEMSTRUCT, tint: u32, amount: f64) {
    let width = d.rcItem.right;
    let height = d.rcItem.bottom;
    if width <= 0 || height <= 0 {
        return;
    }
    let mut xy = POINT { x: 0, y: 0 };
    MapWindowPoints(d.hwndItem, GetParent(d.hwndItem), &mut xy, 1);
    let page = match d.CtlID {
        6 | 7 | 26 => 2,
        21..=24 => 1,
        _ => 0,
    };
    let focused = d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0;
    let bg = page_pixels(page);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let xx = ((x + xy.x) * W / scale(W)).clamp(0, W - 1);
            let yy = ((y + xy.y) * H / scale(H)).clamp(0, H - 1);
            let back = bg[(yy * W + xx) as usize];
            let mut rgb = if amount == 0. {
                back
            } else {
                pane(
                    back,
                    x as f64 + 0.5,
                    y as f64 + 0.5,
                    width as f64,
                    height as f64,
                    height as f64 * 0.5,
                    tint,
                    amount,
                )
            };
            if focused {
                let radius = height as f64 / 2.;
                let dx = ((x as f64 + 0.5 - width as f64 / 2.).abs()
                    - (width - height) as f64 / 2.)
                    .max(0.);
                let dist = radius - dx.hypot(y as f64 + 0.5 - radius);
                rgb = blend(
                    rgb,
                    if amount > 0.85 { 0x145377 } else { 0xbdfaff },
                    (1.2 - (dist - 1.7).abs()).clamp(0., 0.92),
                );
            }
            pixels.push(rgb);
        }
    }
    paint(d.hDC, width, height, width, height, &pixels);
}
