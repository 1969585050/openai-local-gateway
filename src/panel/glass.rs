use super::*;
use std::sync::OnceLock;
const SKY: u32 = 0x141d3a;
static BACK: OnceLock<Vec<u32>> = OnceLock::new();

// 在统一的窗口坐标中渲染光带，让子按钮的圆角外侧和父窗口连续。
fn base(x: f64, y: f64) -> u32 {
    let glow =
        |cx: f64, cy: f64, w: f64, h: f64| (-((x - cx) / w).powi(2) - ((y - cy) / h).powi(2)).exp();
    let mut c = blend(SKY, 0x116e83, glow(32., 138., 180., 140.) * 0.83);
    c = blend(c, 0x6045ab, glow(370., -15., 165., 135.) * 0.94);
    c = blend(c, 0x2876ab, glow(548., 216., 158., 130.) * 0.86);
    let d = y - 157. - 55. * (x / 98. + 0.8).cos();
    c = blend(c, 0x51ceef, 0.19 * (-(d / 29.).powi(2)).exp());
    if d > 0. {
        c = blend(c, 0x162753, 0.31 * (-d / 46.).exp());
    }
    blend(c, 0x9ed9ff, 0.18 * (-(d / 1.8).powi(2)).exp())
}
fn backdrop() -> &'static [u32] {
    BACK.get_or_init(|| {
        (0..H)
            .flat_map(|y| (0..W).map(move |x| base(x as f64, y as f64)))
            .collect()
    })
}
fn sample(x: i32, y: i32) -> u32 {
    backdrop()[(y.clamp(0, H - 1) * W + x.clamp(0, W - 1)) as usize]
}
fn pane(bg: u32, x: f64, y: f64, w: f64, h: f64, r: f64, tint: u32, opacity: f64) -> u32 {
    let dx = (x - w * 0.5).abs() - w * 0.5 + r;
    let dy = (y - h * 0.5).abs() - h * 0.5 + r;
    let depth = r - dx.max(0.).hypot(dy.max(0.)) - dx.max(dy).min(0.);
    if depth < -0.5 {
        return bg;
    }
    let u = x / w;
    let v = y / h;
    let mut c = blend(bg, tint, opacity);
    // 内沿折光、顶部高光和对角反射。
    let shine = 0.035 + 0.14 * (1. - v).powi(4) + 0.065 * (1. - u).powi(2);
    c = blend(c, 0xdbf4ff, shine);
    if depth < 3. {
        let rim = (1. - depth.max(0.) / 3.).powi(2);
        let spec = (0.15 + 0.56 * (u + v - 1.).abs() + 0.16 * (1. - v)).min(0.9);
        c = blend(c, 0xe8fbff, rim * spec);
    }
    blend(bg, c, (depth + 0.5).clamp(0., 1.))
}
fn background(x: i32, y: i32, page: u8) -> u32 {
    let bg = sample(x, y);
    let surface = |l: i32, t: i32, w: i32, h: i32, r: f64, ink: u32, a: f64| {
        pane(
            bg,
            (x - l) as f64 + 0.5,
            (y - t) as f64 + 0.5,
            w as f64,
            h as f64,
            r,
            ink,
            a,
        )
    };
    match page {
        1 => surface(10, 48, 552, 141, 14., 0x091429, 0.76),
        2 => surface(10, 44, 552, 148, 14., 0x091429, 0.62),
        _ if (46..118).contains(&y) => {
            let i = ((x - 10) / 186).clamp(0, 2);
            surface(
                10 + i * 186,
                46,
                180,
                72,
                15.,
                [0x052940, 0x221842, 0x052f38][i as usize],
                0.66,
            )
        }
        _ => surface(10, 162, 552, 39, 17., 0x071a35, 0.62),
    }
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
        6 | 7 => 2,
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
            let mut rgb = pane(
                back,
                x as f64 + 0.5,
                y as f64 + 0.5,
                width as f64,
                height as f64,
                height as f64 * 0.5,
                tint,
                amount,
            );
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
pub(super) fn chart_pixel(x: i32, y: i32) -> u32 {
    page_pixels(0)
        [((y * H / scale(H)).clamp(0, H - 1) * W + (x * W / scale(W)).clamp(0, W - 1)) as usize]
}
