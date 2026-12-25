use super::*;

pub(super) const SLIDER: i32 = 27;
pub(super) const TOP: i32 = 107;
pub(super) fn readout() -> RECT {
    rect(365, TOP, 54, 24)
}
// CommCtrl.h 定义为 WM_USER，windows-sys 0.59 未导出该别名。
const TBM_GETPOS: u32 = WM_USER;

pub(super) unsafe fn create(w: HWND) {
    InitCommonControlsEx(&INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_BAR_CLASSES,
    });
    let slider = CreateWindowExW(
        0,
        TRACKBAR_CLASSW,
        wide("窗口透明度").as_ptr(),
        WS_CHILD | WS_TABSTOP | TBS_NOTICKS,
        scale(88),
        scale(TOP),
        scale(274),
        scale(24),
        w,
        SLIDER as HMENU,
        nil(),
        nil(),
    );
    SendMessageW(
        slider,
        TBM_SETRANGEMAX,
        0,
        config::MAX_TRANSPARENCY as isize,
    );
    SendMessageW(slider, TBM_SETPAGESIZE, 0, 5);
}

pub(super) unsafe fn position(w: HWND) -> u8 {
    SendMessageW(GetDlgItem(w, SLIDER), TBM_GETPOS, 0, 0) as u8
}

pub(super) unsafe fn set(w: HWND, percent: u8) {
    SendMessageW(GetDlgItem(w, SLIDER), TBM_SETPOS, 1, percent as isize);
    preview(w);
}

pub(super) unsafe fn preview(w: HWND) {
    let alpha = (255 * (100 - u16::from(position(w))) / 100) as u8;
    SetLayeredWindowAttributes(w, 0, alpha, LWA_ALPHA);
    // 原生控件只刷新滑块附近，自绘的填充色需要重绘整条轨道。
    let slider = GetDlgItem(w, SLIDER);
    if !slider.is_null() {
        InvalidateRect(slider, nil(), 0);
    }
    InvalidateRect(w, &readout(), 0);
}

// 由系统滑块处理命中、拖动和键盘操作，绘制时跟随实际滑块位置。
pub(super) unsafe fn draw(d: &NMCUSTOMDRAW) -> LRESULT {
    if d.dwDrawStage != CDDS_PREPAINT {
        return CDRF_DODEFAULT as LRESULT;
    }
    let slider = d.hdr.hwndFrom;
    // 部分系统在预绘制阶段给出的 rc 为空，使用滑块自己的客户区。
    let mut bounds: RECT = zeroed();
    GetClientRect(slider, &mut bounds);
    let mut thumb: RECT = zeroed();
    SendMessageW(
        slider,
        TBM_GETTHUMBRECT,
        0,
        (&mut thumb as *mut RECT) as isize,
    );
    let c = Canvas(d.hdc);
    let x = (thumb.left + thumb.right) / 2;
    let y = bounds.bottom / 2;
    let band = |left, right, radius| RECT {
        left,
        right,
        top: y - radius,
        bottom: y + radius,
    };
    c.block(bounds, glass::slider_background(), 0);
    c.block(band(scale(5), bounds.right - scale(5), scale(2)), LINE, 2);
    c.block(band(scale(5), x, scale(2)), BLUE, 2);
    let dot = |r| band(x - scale(r), x + scale(r), scale(r));
    if GetFocus() == slider {
        c.block(dot(8), 0x46726a, 8);
    }
    c.block(dot(6), WHITE, 6);
    CDRF_SKIPDEFAULT as LRESULT
}
