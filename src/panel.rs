mod glass;
mod transparency;
use crate::journal::LOG;
use crate::legacy;
use crate::{config, server::Service, tray};
use config::{port, Status};
use serde_json::Value;
use std::sync::mpsc;
use std::{
    cell::RefCell,
    mem::zeroed,
    ptr::null_mut as nil,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
const W: i32 = 500;
const H: i32 = 192;
const PAGE: usize = 4;
fn blend(a: u32, b: u32, t: f64) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16] {
        let ch = |v: u32| ((v >> shift) & 255u32) as f64;
        out |= ((ch(a) * (1. - t) + ch(b) * t) as u32) << shift;
    }
    out
}
const BLUE: u32 = 0x81daca;
const TEXT: u32 = 0xf7fbff;
const DIM: u32 = 0xc3ccd1;
const LINE: u32 = 0x41484e;
const WHITE: u32 = 0xffffff;
const PATHS: [&str; 3] = ["/v1", "/convert/v1", "/direct/v1"];
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn color(v: u32) -> u32 {
    v.swap_bytes() >> 8
}
fn scale(x: i32) -> i32 {
    unsafe { (x * DPI + 48) / 96 }
}
static mut DPI: i32 = 96;
fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: scale(x),
        top: scale(y),
        right: scale(x + w),
        bottom: scale(y + h),
    }
}
unsafe fn font(sz: i32, bold: bool, mono: bool) -> HFONT {
    CreateFontW(
        -scale(sz),
        0,
        0,
        0,
        if bold { 700 } else { 400 },
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        wide(if mono {
            "Consolas"
        } else {
            "Microsoft YaHei UI"
        })
        .as_ptr(),
    )
}
struct Canvas(HDC);
impl Canvas {
    unsafe fn performance(&self, rows: &[crate::journal::Row]) {
        let p = crate::performance::Summary::from_rows(rows);

        let peak = |values: &[Option<f64>]| values.iter().flatten().copied().fold(1f64, f64::max);
        let ms = peak(&p.series[0]).max(peak(&p.series[1]));
        for y in [50, 74, 98] {
            self.block(rect(194, y, 284, 1), 0x394047, 0);
        }
        SetBkMode(self.0, TRANSPARENT as i32);
        for (i, (title, value, ink, style)) in [
            ("平均耗时", p.avg, BLUE, PS_SOLID),
            ("平均首字", p.first, WHITE, PS_DASH),
            ("输出 tok/s", p.speed, 0xb5c1cc, PS_DOT),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 41 + i as i32 * 21;
            self.label(45, y, 73, title, 12, DIM, false);
            self.label(119, y, 73, &value, 14, TEXT, true);
            let pen = CreatePen(style, 1, color(ink));
            let old = SelectObject(self.0, pen);
            MoveToEx(self.0, scale(18), scale(y + 12), nil());
            LineTo(self.0, scale(39), scale(y + 12));
            let values = &p.series[i];
            let max = if i == 2 { peak(values) } else { ms };
            // 同一列对应同一请求，缺失的指标断开绘制。
            let mut connected = false;
            for (j, v) in values.iter().enumerate() {
                let Some(v) = v else {
                    connected = false;
                    continue;
                };
                let x =
                    477 - 282 * (values.len() - 1 - j) as i32 / (values.len() - 1).max(1) as i32;
                let y = 98 - (48. * v / max).round() as i32;
                if connected {
                    LineTo(self.0, scale(x), scale(y));
                } else {
                    MoveToEx(self.0, scale(x), scale(y), nil());
                }
                if values.get(j + 1).is_none_or(Option::is_none) {
                    self.block(rect(x - 2, y - 2, 4, 4), ink, 2);
                }
                connected = true;
            }
            SelectObject(self.0, old);
            DeleteObject(pen);
        }
    }
    unsafe fn block(&self, r: RECT, bg: u32, radius: i32) {
        let brush = CreateSolidBrush(color(bg));
        let old = SelectObject(self.0, brush);
        let pen = SelectObject(self.0, GetStockObject(NULL_PEN));
        RoundRect(
            self.0,
            r.left,
            r.top,
            r.right + 1,
            r.bottom + 1,
            scale(radius) * 2,
            scale(radius) * 2,
        );
        SelectObject(self.0, pen);
        SelectObject(self.0, old);
        DeleteObject(brush);
    }
    unsafe fn text(
        &self,
        mut r: RECT,
        s: &str,
        sz: i32,
        c: u32,
        bold: bool,
        mono: bool,
        center: bool,
    ) {
        let f = font(sz, bold, mono);
        let old = SelectObject(self.0, f);
        SetBkMode(self.0, TRANSPARENT as i32);
        SetTextColor(self.0, color(c));
        DrawTextW(
            self.0,
            wide(s).as_ptr(),
            -1,
            &mut r,
            DT_VCENTER
                | DT_SINGLELINE
                | DT_NOPREFIX
                | DT_END_ELLIPSIS
                | if center { DT_CENTER } else { 0 },
        );
        SelectObject(self.0, old);
        DeleteObject(f);
    }
    unsafe fn label(&self, x: i32, y: i32, w: i32, t: &str, sz: i32, c: u32, bold: bool) {
        self.text(rect(x, y, w, 24), t, sz, c, bold, false, false)
    }
}
struct App {
    data: Value,
    status: Status,
    editing: bool,
    logs: bool,
    page: usize,
    mode: usize,
    feedback: String,
    until: Instant,
    legacy: bool,
    pending: Option<mpsc::Receiver<Result<(), String>>>,
    service: Option<Service>,
    edit_font: HFONT,
}
thread_local! {static STATE: RefCell<Option<App>>=const{RefCell::new(None)};}
impl App {
    fn address(&self, i: usize) -> String {
        format!("http://127.0.0.1:{}{}", port(&self.data), PATHS[i])
    }
    fn online(&self) -> bool {
        matches!(self.status, Status::Online(_))
    }
    fn notice(&mut self, msg: &str) {
        self.feedback = msg.into();
        self.until = Instant::now() + Duration::from_secs(4);
    }
    fn action(&self) -> &'static str {
        if self.pending.is_some() {
            "切换中…"
        } else if self.legacy {
            "结束并启动"
        } else if self.online() {
            "停止网关"
        } else {
            "启动网关"
        }
    }
    unsafe fn tick(&mut self, w: HWND) {
        if self.service.as_ref().is_some_and(Service::finished) {
            self.service = None;
            self.notice("网关已意外停止");
            ShowWindow(w, SW_RESTORE);
        }
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("切换失败，请重试".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.pending = None;
                match result.and_then(|_| Service::start(self.data.clone())) {
                    Ok(svc) => {
                        self.service = Some(svc);
                        self.notice("旧端口已释放，新网关已启动");
                    }
                    Err(e) => {
                        self.notice(&e);
                        ShowWindow(w, SW_RESTORE);
                    }
                }
            }
        }
        self.legacy = self.service.is_none() && legacy::detected(port(&self.data));
        self.status = self
            .service
            .as_ref()
            .map_or(Status::Offline, |svc| Status::Online(svc.stats.health()));
        self.refresh(w);
    }
    unsafe fn refresh(&self, w: HWND) {
        let b = GetDlgItem(w, 1);
        EnableWindow(b, (self.pending.is_none()) as i32);
        if self.editing {
            let locked = self.service.is_some() || self.pending.is_some();
            for id in [8, 9] {
                let field = GetDlgItem(w, id);
                if (GetWindowLongW(field, GWL_STYLE) & ES_READONLY != 0) != locked {
                    SendMessageW(field, EM_SETREADONLY, locked as usize, 0);
                }
            }
        }
        if button_text(b) != self.action() {
            SetWindowTextW(b, wide(self.action()).as_ptr());
            InvalidateRect(b, nil(), 0);
        }
        InvalidateRect(w, nil(), 0);
    }
    unsafe fn switch(&mut self, w: HWND, edit: bool) {
        self.logs = false;
        ShowWindow(GetDlgItem(w, 25), if edit { SW_HIDE } else { SW_SHOW });
        for id in 21..=24 {
            ShowWindow(GetDlgItem(w, id), SW_HIDE);
        }
        ShowWindow(GetDlgItem(w, 20), if edit { SW_HIDE } else { SW_SHOW });
        SetWindowTextW(GetDlgItem(w, 20), wide("请求日志").as_ptr());
        self.editing = edit;
        self.feedback.clear();
        transparency::set(w, config::transparency(&self.data));
        for id in [26, transparency::SLIDER] {
            ShowWindow(GetDlgItem(w, id), if edit { SW_SHOW } else { SW_HIDE });
        }
        for id in 2..=9 {
            ShowWindow(
                GetDlgItem(w, id),
                if (id >= 6) == edit { SW_SHOW } else { SW_HIDE },
            );
        }
        if edit {
            SetWindowTextW(
                GetDlgItem(w, 8),
                wide(&port(&self.data).to_string()).as_ptr(),
            );
            SetWindowTextW(GetDlgItem(w, 9), wide(&config::rules(&self.data)).as_ptr());
        }
        self.refresh(w);
        SetFocus(GetDlgItem(w, if edit { transparency::SLIDER } else { 2 }));
    }
    unsafe fn command(&mut self, w: HWND, id: i32) -> Result<(), String> {
        match id {
            1 => {
                if self.pending.is_some() {
                    return Ok(());
                }
                if let Some(service) = &self.service {
                    if service.stats.health()["active"] != 0 {
                        return Err("当前有请求正在处理，完成后再停止".into());
                    }
                    self.service = None;
                } else {
                    if config::config()? != self.data {
                        return Err("配置已变更，请重新打开面板".into());
                    }
                    let p = port(&self.data);
                    if !config::free(p) {
                        let (tx, rx) = mpsc::channel();
                        std::thread::Builder::new()
                            .spawn(move || {
                                let _ = tx.send(legacy::release(p));
                            })
                            .map_err(|e| e.to_string())?;
                        self.pending = Some(rx);
                    } else {
                        self.service = Some(Service::start(self.data.clone())?);
                    }
                }
                self.feedback.clear();
                self.tick(w);
            }
            20 => {
                if self.logs {
                    self.switch(w, false)
                } else {
                    self.logs = true;
                    ShowWindow(GetDlgItem(w, 25), SW_HIDE);
                    self.page = 0;
                    self.feedback.clear();
                    SetWindowTextW(GetDlgItem(w, 20), wide("返回首页").as_ptr());
                    for id in 2..=5 {
                        ShowWindow(GetDlgItem(w, id), SW_HIDE);
                    }
                    for id in 21..=24 {
                        ShowWindow(GetDlgItem(w, id), SW_SHOW);
                    }
                }
            }
            21 => {
                let rows = LOG.snapshot();
                if rows.is_empty() {
                    return Err("暂无可复制的日志".into());
                }
                copy(
                    w,
                    &rows
                        .iter()
                        .map(|r| r.line())
                        .collect::<Vec<_>>()
                        .join("\r\n"),
                )?;
                self.notice("已复制全部请求日志");
            }
            22 => {
                LOG.clear();
                self.page = 0;
                self.notice("已清空日志");
            }
            23 => self.page = self.page.saturating_sub(1),
            24 => self.page = (self.page + 1).min(LOG.snapshot().len().saturating_sub(1) / PAGE),
            2 => self.switch(w, true),
            3..=5 => {
                self.mode = (id - 3) as usize;
                self.feedback.clear();
                for n in 3..=5 {
                    InvalidateRect(GetDlgItem(w, n), nil(), 0);
                }
            }
            25 => {
                copy(w, &self.address(self.mode))?;
                self.notice("地址已复制");
            }
            26 if self.editing => transparency::set(w, config::DEFAULT_TRANSPARENCY),
            6 => self.switch(w, false),
            7 => {
                let port_text = button_text(GetDlgItem(w, 8));
                let models = button_text(GetDlgItem(w, 9));
                if self.pending.is_some() {
                    return Err("切换中，请稍后保存".into());
                }
                // 单独调整外观时保留原配置，不重写端口或规范化已有模型规则。
                let mut next = if port_text == port(&self.data).to_string()
                    && models == config::rules(&self.data)
                {
                    self.data.clone()
                } else {
                    if self.service.is_some() {
                        return Err("修改端口或模型前请先停止网关".into());
                    }
                    config::edit(&self.data, &port_text, &models)?
                };
                next["transparency"] = transparency::position(w).into();
                if port(&next) != port(&self.data) && !config::free(port(&next)) {
                    return Err("新端口已被占用，请换一个端口".into());
                }
                config::save(&self.data, &next)?;
                self.data = next;
                self.tick(w);

                self.switch(w, false);
                self.notice("设置已保存");
            }
            _ => {}
        }
        Ok(())
    }
    unsafe fn draw(&self, w: HWND, c: &Canvas) {
        glass::draw(
            c.0,
            if self.logs {
                1
            } else if self.editing {
                2
            } else {
                0
            },
        );
        let (state, accent) = match self.status {
            Status::Online(_) => ("运行中", BLUE),
            Status::Offline if self.pending.is_some() => ("切换中", 0xffba72),
            Status::Offline if self.legacy => ("旧版运行", 0xffba72),
            _ => ("已停止", 0xdbdfec),
        };
        c.block(rect(15, 16, 8, 8), accent, 4);
        c.label(30, 8, 70, state, 14, accent, true);
        c.text(
            rect(93, 8, 144, 24),
            &format!("127.0.0.1:{}", port(&self.data)),
            14,
            0xf3f9ff,
            false,
            true,
            false,
        );
        let feedback = Instant::now() < self.until && !self.feedback.is_empty();
        if self.logs {
            let rows = LOG.snapshot();

            if rows.is_empty() {
                c.text(
                    rect(18, 68, 464, 50),
                    "暂无请求",
                    15,
                    DIM,
                    false,
                    false,
                    true,
                );
            }
            for (i, r) in rows.iter().skip(self.page * PAGE).take(PAGE).enumerate() {
                let y = 41 + i as i32 * 26;
                if i > 0 {
                    c.block(rect(16, y, 468, 1), LINE, 0)
                }
                let ink = match r.code {
                    0 => BLUE,
                    200..=299 => 0x72fbd0,
                    _ => 0xff9a9f,
                };
                c.label(16, y + 1, 60, &r.time, 12, DIM, false);
                c.label(
                    78,
                    y + 1,
                    121,
                    if r.model == "—" {
                        &r.endpoint
                    } else {
                        &r.model
                    },
                    13,
                    TEXT,
                    true,
                );
                c.label(202, y + 1, 55, r.mode, 12, DIM, false);
                c.label(259, y + 1, 78, &r.status, 12, ink, true);
                c.label(339, y + 1, 70, &r.elapsed(), 12, TEXT, false);
                c.label(412, y + 1, 73, &r.tokens(), 12, DIM, false);
            }
            let page = format!(
                "{} 条   ·   第 {} / {} 页",
                rows.len(),
                self.page + 1,
                rows.len().div_ceil(PAGE).max(1)
            );
            c.label(
                14,
                156,
                180,
                if feedback { &self.feedback } else { &page },
                13,
                DIM,
                false,
            );
            return;
        }
        if self.editing {
            c.label(16, 45, 70, "监听端口", 13, TEXT, true);
            c.label(
                198,
                45,
                283,
                if self.online() {
                    "停止网关后可修改端口和模型"
                } else {
                    "可用端口 1024 – 65535"
                },
                13,
                DIM,
                false,
            );
            c.label(16, 75, 70, "转换模型", 13, TEXT, true);
            c.label(16, 119, 70, "透明度", 13, TEXT, true);
            c.text(
                rect(365, 119, 54, 24),
                &format!("{}%", transparency::position(w)),
                14,
                BLUE,
                true,
                true,
                true,
            );
            if feedback {
                c.label(16, 156, 320, &self.feedback, 13, BLUE, false)
            } else {
                c.label(
                    16,
                    156,
                    320,
                    "模型每行一个，末尾可用 * 匹配前缀",
                    12,
                    DIM,
                    false,
                );
            }
            return;
        }
        c.performance(&LOG.snapshot());

        c.text(
            rect(21, 153, 392, 24),
            &self.address(self.mode),
            15,
            TEXT,
            false,
            true,
            false,
        );
        let hint = if feedback {
            self.feedback.clone()
        } else if self.pending.is_some() {
            "等待旧网关释放端口…".into()
        } else if self.legacy {
            "启动时将结束空闲的旧网关".into()
        } else if let Status::Online(v) = &self.status {
            let n = v["active"].as_u64().unwrap_or(0);
            let code = v["lastStatus"].as_u64().unwrap_or(0);
            if n > 0 {
                format!("处理中  {n}")
            } else if code > 0 {
                format!("上次响应  HTTP {code}")
            } else {
                "等待请求".into()
            }
        } else {
            String::new()
        };
        c.block(rect(20, 148, 460, 1), LINE, 0);
        c.text(rect(260, 119, 219, 24), &hint, 12, DIM, false, false, false);
    }
}
unsafe fn button_text(w: HWND) -> String {
    let mut s = vec![0u16; GetWindowTextLengthW(w) as usize + 1];
    let n = GetWindowTextW(w, s.as_mut_ptr(), s.len() as i32);
    String::from_utf16_lossy(&s[..n as usize])
}
unsafe fn copy(w: HWND, text: &str) -> Result<(), String> {
    let data = wide(text);
    let h = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
    if h.is_null() {
        return Err("无法分配剪贴板内存".into());
    }
    let p = GlobalLock(h) as *mut u16;
    if p.is_null() {
        GlobalFree(h);
        return Err("复制失败".into());
    }
    p.copy_from_nonoverlapping(data.as_ptr(), data.len());
    GlobalUnlock(h);
    if OpenClipboard(w) == 0 {
        GlobalFree(h);
        return Err("剪贴板被占用，请重试".into());
    }
    let ok = EmptyClipboard() != 0 && !SetClipboardData(13, h).is_null();
    CloseClipboard();
    if !ok {
        GlobalFree(h);
        return Err("复制失败".into());
    }
    Ok(())
}
unsafe fn add_controls(w: HWND) {
    for (id, t, x, y, width, height) in [
        (1, "启动网关", 400, 6, 92, 28),
        (2, "设置", 338, 6, 56, 28),
        (20, "请求日志", 249, 6, 83, 28),
        (21, "复制全部", 200, 154, 80, 27),
        (22, "清空", 286, 154, 56, 27),
        (23, "上一页", 348, 154, 69, 27),
        (24, "下一页", 423, 154, 69, 27),
        (3, "自动转换", 14, 119, 76, 25),
        (4, "强制转换", 92, 119, 76, 25),
        (5, "直接转发", 170, 119, 76, 25),
        (25, "复制", 425, 153, 60, 25),
        (6, "取消", 345, 154, 66, 27),
        (7, "保存", 419, 154, 73, 27),
        (8, "", 88, 45, 98, 24),
        (9, "", 88, 74, 395, 41),
        (26, "默认", 424, 119, 59, 24),
    ] {
        let edit = matches!(id, 8 | 9);
        let style = if edit {
            if id == 9 {
                WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32
            } else {
                ES_AUTOHSCROLL as u32
            }
        } else {
            BS_OWNERDRAW as u32
        };
        let child = CreateWindowExW(
            0,
            wide(if edit { "EDIT" } else { "BUTTON" }).as_ptr(),
            wide(t).as_ptr(),
            WS_TABSTOP
                | WS_CHILD
                | style
                | if id <= 5 || id == 20 || id == 25 {
                    WS_VISIBLE
                } else {
                    0
                },
            scale(x),
            scale(y),
            scale(width),
            scale(height),
            w,
            id as HMENU,
            nil(),
            nil(),
        );
        if edit {
            STATE.with(|s| {
                let f = s.borrow().as_ref().unwrap().edit_font;
                SendMessageW(child, WM_SETFONT, f as usize, 0);
                SendMessageW(child, EM_SETMARGINS, 3, 0x00060006);
            });
        }
    }
    transparency::create(w);
}
unsafe fn draw_button(d: &DRAWITEMSTRUCT) {
    let c = Canvas(d.hDC);
    let id = d.CtlID;
    let t = button_text(d.hwndItem);
    let selected = (3..=5).contains(&id)
        && STATE.with(|s| {
            s.try_borrow()
                .ok()
                .is_some_and(|a| a.as_ref().is_some_and(|a| a.mode == id as usize - 3))
        });
    let (tint, alpha, fg) = match id {
        1 if t == "停止网关" => (0x384147, 0.9, WHITE),
        1 | 7 => (BLUE, 0.96, 0x10231f),
        _ if selected => (0x37554f, 0.94, 0xc1fff4),
        3..=5 => (0, 0., DIM),
        25 => (0x35423f, 0.9, BLUE),
        _ => (0x343a40, 0.78, TEXT),
    };
    let pressed = d.itemState & ODS_SELECTED != 0;
    if pressed {
        glass::button(d, 0x465157, 0.9)
    } else {
        glass::button(d, tint, alpha)
    }
    c.text(
        d.rcItem,
        &t,
        13,
        if pressed { WHITE } else { fg },
        true,
        false,
        true,
    );
}
unsafe extern "system" fn proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            if STATE.with(|s| s.borrow().as_ref().unwrap().pending.is_some()) {
                return 0;
            }
            let running = STATE.with(|s| s.borrow().as_ref().unwrap().online());
            if running {
                if tray::add(w) {
                    ShowWindow(w, SW_HIDE);
                } else {
                    ShowWindow(w, SW_MINIMIZE);
                }
            } else {
                DestroyWindow(w);
            }
            0
        }
        tray::MESSAGE => {
            let command = match lp as u32 {
                WM_LBUTTONDBLCLK => 10,
                WM_RBUTTONUP => {
                    tray::menu(w, STATE.with(|s| s.borrow().as_ref().unwrap().online()))
                }
                _ => 0,
            };
            if command == 0 {
                return 0;
            }
            if command == 12 {
                let result = copy(w, include_str!("../THIRD-PARTY.txt"));
                ShowWindow(w, SW_RESTORE);
                STATE.with(|s| {
                    let mut state = s.borrow_mut();
                    let a = state.as_mut().unwrap();
                    a.notice(result.err().as_deref().unwrap_or("已复制第三方许可声明"));
                    a.refresh(w);
                });
                return 0;
            }
            if command == 11 {
                if STATE.with(|s| s.borrow().as_ref().unwrap().pending.is_some()) {
                    return 0;
                }
                if STATE.with(|s| {
                    s.borrow()
                        .as_ref()
                        .unwrap()
                        .service
                        .as_ref()
                        .is_some_and(|svc| svc.stats.health()["active"] != 0)
                }) {
                    if MessageBoxW(
                        w,
                        wide("仍有请求正在处理，退出将中断请求。确定退出？").as_ptr(),
                        wide("OpenAI 本地网关").as_ptr(),
                        MB_YESNO | MB_ICONWARNING,
                    ) != IDYES
                    {
                        return 0;
                    }
                }
                DestroyWindow(w);
                return 0;
            }
            if command == 10 || command == 2 {
                ShowWindow(w, SW_RESTORE);
                SetForegroundWindow(w);
            }
            if command != 10 {
                let show = STATE.with(|s| {
                    let mut a = s.borrow_mut();
                    let a = a.as_mut().unwrap();
                    if (3..=5).contains(&command) {
                        let addr = a.address((command - 3) as usize);
                        if let Err(e) = copy(w, &addr) {
                            a.notice(&e);
                            return true;
                        }
                        a.notice("地址已复制");
                        return false;
                    }
                    if let Err(e) = a.command(w, command as i32) {
                        a.notice(&e);
                        return true;
                    }
                    a.refresh(w);
                    command == 1 && !a.online()
                });
                if show {
                    ShowWindow(w, SW_RESTORE);
                    SetForegroundWindow(w);
                }
            }
            0
        }
        WM_CREATE => {
            tray::add(w);
            add_controls(w);
            SetTimer(w, 1, 850, None);
            STATE.with(|s| s.borrow_mut().as_mut().unwrap().tick(w));
            SetTimer(w, 2, 120, None);
            0
        }
        WM_TIMER => {
            if wp == 2 {
                KillTimer(w, 2);
            }
            STATE.with(|s| s.borrow_mut().as_mut().unwrap().tick(w));
            0
        }
        WM_HSCROLL if lp != 0 && lp as HWND == GetDlgItem(w, transparency::SLIDER) => {
            transparency::preview(w);
            0
        }
        WM_NOTIFY
            if wp == transparency::SLIDER as usize
                && lp != 0
                && (*(lp as *const NMHDR)).code == NM_CUSTOMDRAW =>
        {
            transparency::draw(&*(lp as *const NMCUSTOMDRAW))
        }
        WM_COMMAND if wp >> 16 == 0 && (wp <= 7 || (20..=26).contains(&wp)) && lp != 0 => {
            STATE.with(|s| {
                let mut a = s.borrow_mut();
                let a = a.as_mut().unwrap();
                if let Err(e) = a.command(w, wp as i32) {
                    a.notice(&e)
                }
                a.refresh(w);
            });
            0
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = wp as HDC;
            SetBkColor(dc, color(0x16191d));
            SetTextColor(dc, color(TEXT));
            SetDCBrushColor(dc, color(0x16191d));
            GetStockObject(DC_BRUSH) as isize
        }
        WM_DRAWITEM => {
            draw_button(&*(lp as *const DRAWITEMSTRUCT));
            1
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(w, &mut ps);
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, scale(W), scale(H));
            let prev = SelectObject(mem, bitmap);
            STATE.with(|s| {
                if let Ok(a) = s.try_borrow() {
                    a.as_ref().unwrap().draw(w, &Canvas(mem))
                }
            });
            BitBlt(dc, 0, 0, scale(W), scale(H), mem, 0, 0, SRCCOPY);
            SelectObject(mem, prev);
            DeleteObject(bitmap);
            DeleteDC(mem);
            EndPaint(w, &ps);
            0
        }
        WM_DESTROY => {
            tray::remove(w);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}
pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut frame: RECT = zeroed();
        AdjustWindowRect(&mut frame, style, 0);
        DPI = (GetDpiForSystem() as i32)
            .min((600 - frame.right + frame.left) * 96 / W)
            .min((300 - frame.bottom + frame.top) * 96 / H);
        let title = wide("OpenAI 本地网关");
        let data = match config::config() {
            Ok(data) => data,
            Err(e) => {
                MessageBoxW(
                    nil(),
                    wide(&format!("未能读取 gateway.json。\n{e}")).as_ptr(),
                    title.as_ptr(),
                    MB_ICONERROR,
                );
                return;
            }
        };
        use std::hash::{Hash, Hasher};
        let mut id = std::hash::DefaultHasher::new();
        config::home().hash(&mut id);
        let class = wide(&format!("RustGateway_{}", id.finish()));
        let old = FindWindowW(class.as_ptr(), nil());
        if !old.is_null() {
            ShowWindow(old, SW_RESTORE);
            SetForegroundWindow(old);
            return;
        }
        let initial_transparency = config::transparency(&data);
        let edit_font = font(15, false, true);
        STATE.with(|s| {
            *s.borrow_mut() = Some(App {
                data,
                status: Status::Offline,
                editing: false,
                logs: false,
                page: 0,
                mode: 0,
                feedback: String::new(),
                until: Instant::now(),
                legacy: false,
                pending: None,
                service: None,
                edit_font,
            })
        });
        let inst = GetModuleHandleW(nil());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst,
            hCursor: LoadCursorW(nil(), IDC_ARROW),
            hIcon: tray::app_icon(GetSystemMetrics(SM_CXICON)),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);

        let mut r = rect(0, 0, W, H);
        AdjustWindowRect(&mut r, style, 0);
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        let w = CreateWindowExW(
            WS_EX_LAYERED,
            class.as_ptr(),
            title.as_ptr(),
            style,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            ((GetSystemMetrics(SM_CYSCREEN) - height) / 2).max(0),
            width,
            height,
            nil(),
            nil(),
            inst,
            nil(),
        );
        if w.is_null() {
            return;
        }
        SendMessageW(
            w,
            WM_SETICON,
            ICON_SMALL as usize,
            tray::app_icon(GetSystemMetrics(SM_CXSMICON)) as isize,
        );
        use windows_sys::Win32::Graphics::Dwm::*;
        for (key, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32),
            (DWMWA_CAPTION_COLOR, color(0x15191d)),
            (DWMWA_TEXT_COLOR, color(WHITE)),
        ] {
            DwmSetWindowAttribute(w, key as u32, (&value as *const u32).cast(), 4);
        }
        transparency::set(w, initial_transparency);
        ShowWindow(w, SW_SHOW);
        let restart = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, nil(), 0, 0) > 0 {
            if msg.message == restart && !tray::add(w) {
                ShowWindow(w, SW_RESTORE);
            }
            if IsDialogMessageW(w, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        DeleteObject(edit_font);
    }
}
