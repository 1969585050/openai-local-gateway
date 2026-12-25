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
const W: i32 = 632;
const H: i32 = 610;
const NAVY: u32 = 0x192a43;
const BLUE: u32 = 0x215fca;
const TEXT: u32 = 0x192941;
const DIM: u32 = 0x596d85;
const LINE: u32 = 0xe0e7f1;
const BG: u32 = 0xf3f6fa;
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
    unsafe fn performance(&self, y: i32, rows: &[crate::journal::Row]) {
        let p = crate::performance::Summary::from_rows(rows);
        self.block(rect(22, y, 588, 100), WHITE, 12);
        self.label(39, y + 9, 110, "响应耗时", 14, TEXT, true);
        self.label(
            137,
            y + 9,
            92,
            &format!("最近 {} 次", p.samples.len()),
            12,
            DIM,
            false,
        );
        let peak = p.samples.iter().map(|v| v.0).max().unwrap_or(0);
        if !p.samples.is_empty() {
            self.label(220, y + 9, 94, &format!("峰值 {} ms", peak), 12, DIM, false);
        }
        self.block(rect(40, y + 83, 263, 1), LINE, 0);
        self.block(rect(40, y + 60, 263, 1), BG, 0);
        if p.samples.is_empty() {
            self.text(
                rect(40, y + 43, 263, 34),
                "等待请求数据",
                13,
                DIM,
                false,
                false,
                true,
            );
        }
        for (i, (ms, ok)) in p.samples.iter().enumerate() {
            let h = ((*ms * 45 / peak.max(1)) as i32).max(4);
            self.block(
                rect(40 + 11 * i as i32, y + 83 - h, 8, h),
                if *ok {
                    if i + 1 == p.samples.len() {
                        BLUE
                    } else {
                        0x80abef
                    }
                } else {
                    0xd44047
                },
                3,
            );
        }
        self.block(rect(314, y + 14, 1, 72), LINE, 0);
        for (i, (title, val)) in [
            ("平均耗时", p.avg),
            ("平均首字", p.first),
            ("输出 tok/s", p.speed),
        ]
        .iter()
        .enumerate()
        {
            let x = 319 + 95 * i as i32;
            self.text(rect(x, y + 16, 95, 24), title, 13, DIM, false, false, true);
            self.text(
                rect(x, y + 43, 95, 34),
                val,
                17,
                if i == 2 { 0x087b57 } else { TEXT },
                true,
                true,
                true,
            );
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
        if button_text(b) != self.action() {
            SetWindowTextW(b, wide(self.action()).as_ptr());
            InvalidateRect(b, nil(), 0);
        }
        InvalidateRect(w, nil(), 0);
    }
    unsafe fn switch(&mut self, w: HWND, edit: bool) {
        self.logs = false;
        for id in 21..=24 {
            ShowWindow(GetDlgItem(w, id), SW_HIDE);
        }
        ShowWindow(GetDlgItem(w, 20), if edit { SW_HIDE } else { SW_SHOW });
        SetWindowTextW(GetDlgItem(w, 20), wide("请求日志").as_ptr());
        self.editing = edit;
        self.feedback.clear();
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
        SetFocus(GetDlgItem(w, if edit { 8 } else { 2 }));
        self.refresh(w);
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
            24 => self.page = (self.page + 1).min(LOG.snapshot().len().saturating_sub(1) / 5),
            2 => self.switch(w, true),
            3..=5 => {
                let addr = self.address((id - 3) as usize);
                copy(w, &addr)?;
                self.notice(&format!("已复制  {addr}"));
            }
            6 => self.switch(w, false),
            7 => {
                let next = config::edit(
                    &self.data,
                    &button_text(GetDlgItem(w, 8)),
                    &button_text(GetDlgItem(w, 9)),
                )?;
                if self.pending.is_some() {
                    return Err("切换中，请稍后保存".into());
                }
                if self.service.is_some() {
                    return Err("请先停止网关，再保存配置".into());
                }
                if port(&next) != port(&self.data) && !config::free(port(&next)) {
                    return Err("新端口已被占用，请换一个端口".into());
                }
                config::save(&self.data, &next)?;
                self.data = next;
                self.tick(w);

                self.switch(w, false);
                self.notice("配置已保存，启动网关后生效");
            }
            _ => {}
        }
        Ok(())
    }
    unsafe fn draw(&self, c: &Canvas) {
        c.block(rect(0, 0, W, H), BG, 0);
        c.block(rect(0, 0, W, 98), NAVY, 0);
        c.block(rect(24, 24, 48, 48), 0x2b4564, 13);
        for (x, h) in [(36, 12), (46, 25), (56, 18)] {
            c.block(rect(x, 48 - h / 2, 5, h), 0x71e4c3, 3)
        }
        c.label(87, 19, 295, "OpenAI 本地网关", 21, WHITE, true);
        let (state, accent) = match self.status {
            Status::Online(_) => ("运行中", 0x77e7c0),
            Status::Offline if self.pending.is_some() => ("切换中", 0xffba72),
            Status::Offline if self.legacy => ("旧版运行", 0xffba72),
            Status::Offline => ("已停止", 0xb5c4dc),
        };
        c.block(rect(89, 59, 8, 8), accent, 4);
        c.label(105, 51, 69, state, 13, accent, true);
        c.text(
            rect(174, 51, 150, 24),
            &format!("127.0.0.1:{}", port(&self.data)),
            14,
            0xd2dded,
            false,
            true,
            false,
        );
        if self.logs {
            let rows = LOG.snapshot();
            c.label(
                26,
                117,
                325,
                &format!("请求日志  ·  {} / 200", rows.len()),
                17,
                TEXT,
                true,
            );
            c.performance(156, &rows);
            c.block(rect(22, 272, 588, 268), WHITE, 10);
            if rows.is_empty() {
                c.text(
                    rect(32, 361, 568, 50),
                    "暂无请求",
                    18,
                    TEXT,
                    true,
                    false,
                    true,
                );
                c.text(
                    rect(32, 405, 568, 28),
                    "客户端通过网关发送请求后，日志会自动显示",
                    14,
                    DIM,
                    false,
                    false,
                    true,
                );
            }
            for (i, row) in rows.iter().skip(self.page * 5).take(5).enumerate() {
                let y = 275 + 52 * i as i32;
                if i > 0 {
                    c.block(rect(36, y, 560, 1), LINE, 0)
                }
                let ink = match row.code {
                    0 => BLUE,
                    200..=299 => 0x087b57,
                    _ => 0xb43d30,
                };
                c.text(
                    rect(38, y + 4, 84, 22),
                    &row.time,
                    14,
                    DIM,
                    false,
                    true,
                    false,
                );
                c.label(
                    128,
                    y + 3,
                    314,
                    if row.model == "—" {
                        &row.endpoint
                    } else {
                        &row.model
                    },
                    14,
                    TEXT,
                    true,
                );
                c.label(452, y + 3, 144, &row.status, 14, ink, true);
                c.label(38, y + 24, 88, row.mode, 13, BLUE, false);
                c.label(
                    128,
                    y + 24,
                    220,
                    if row.model == "—" {
                        "—"
                    } else {
                        &row.endpoint
                    },
                    13,
                    DIM,
                    false,
                );
                c.label(452, y + 24, 144, &row.elapsed(), 13, DIM, false);
                c.label(352, y + 24, 96, &row.tokens(), 12, BLUE, false);
            }
            if Instant::now() < self.until && !self.feedback.is_empty() {
                c.label(26, 563, 386, &self.feedback, 13, BLUE, false)
            } else {
                c.label(
                    26,
                    563,
                    385,
                    &format!(
                        "第 {} / {} 页    ·    仅保存在内存，退出后清空",
                        self.page + 1,
                        rows.len().div_ceil(5).max(1)
                    ),
                    13,
                    DIM,
                    false,
                )
            }
            return;
        }
        if self.editing {
            c.label(26, 116, 400, "网关设置", 18, TEXT, true);
            c.label(26, 153, 120, "监听端口", 14, TEXT, true);
            c.label(285, 153, 320, "仅限本机  ·  1024 – 65535", 13, DIM, false);
            c.label(26, 202, 120, "转换模型", 14, TEXT, true);
            c.label(
                26,
                464,
                585,
                "每行一个模型，末尾可用 * 匹配前缀。其他模型直接转发。",
                13,
                DIM,
                false,
            );
            c.label(
                26,
                492,
                575,
                "保存前请先停止网关。更换端口后，客户端地址也需要更新。",
                13,
                DIM,
                false,
            );
        } else {
            c.block(rect(22, 116, 588, 90), WHITE, 12);
            for (i, (name, key)) in [
                ("处理中", "active"),
                ("协议转换", "converted"),
                ("直接转发", "forwarded"),
                ("工具调用", "toolCalls"),
            ]
            .iter()
            .enumerate()
            {
                let x = 22 + i as i32 * 147;
                if i != 0 {
                    c.block(rect(x, 135, 1, 52), LINE, 0)
                }
                let number = if let Status::Online(v) = &self.status {
                    v[*key].to_string()
                } else {
                    "—".into()
                };
                c.label(x + 21, 129, 119, name, 13, DIM, false);
                c.text(
                    rect(x + 20, 154, 122, 40),
                    &number,
                    26,
                    if i == 1 { BLUE } else { TEXT },
                    true,
                    false,
                    false,
                );
            }
            c.performance(218, &LOG.snapshot());
            c.label(25, 333, 136, "接入地址", 17, TEXT, true);
            c.label(398, 333, 218, "客户端选择 OpenAI 兼容接口", 13, DIM, false);
            c.block(rect(22, 369, 588, 174), WHITE, 12);
            for (i, name) in ["自动转换", "强制转换", "直接转发"].iter().enumerate() {
                let y = 369 + i as i32 * 58;
                if i > 0 {
                    c.block(rect(40, y, 553, 1), LINE, 0)
                }
                c.label(42, y + 17, 95, name, 14, TEXT, true);
                c.text(
                    rect(143, y + 17, 363, 24),
                    &self.address(i),
                    15,
                    0x3d5270,
                    false,
                    true,
                    false,
                );
            }
        }
        let (hint, ink) = if Instant::now() < self.until && !self.feedback.is_empty() {
            (self.feedback.clone(), BLUE)
        } else if self.editing {
            ("保留已配置的浏览器来源".into(), DIM)
        } else {
            match &self.status {
                Status::Online(v) => {
                    let status = v["lastStatus"].as_u64().unwrap_or(0);
                    (
                        if status == 0 {
                            "等待首次请求".into()
                        } else {
                            format!("最近一次上游响应   HTTP {status}")
                        },
                        if status >= 400 { 0xb43d30 } else { DIM },
                    )
                }
                _ if self.pending.is_some() => ("正在检查占用，等待端口释放…".into(), DIM),
                _ if self.legacy => (
                    "启动时将自动结束空闲的旧网关，正在处理请求时不会切换".into(),
                    0x995000,
                ),
                _ => ("启动后可查看本次运行统计".into(), DIM),
            }
        };
        c.label(
            26,
            563,
            if self.editing { 368 } else { 455 },
            &hint,
            13,
            ink,
            false,
        );
        if !self.editing {
            c.label(467, 563, 160, "关闭面板不停止网关", 13, DIM, false);
        }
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
        (1, "重新检测", 498, 30, 108, 38),
        (2, "设置", 427, 30, 62, 38),
        (20, "请求日志", 331, 30, 87, 38),
        (21, "复制全部", 434, 114, 94, 32),
        (22, "清空", 539, 114, 68, 32),
        (23, "上一页", 423, 556, 86, 34),
        (24, "下一页", 521, 556, 86, 34),
        (3, "复制", 520, 382, 70, 32),
        (4, "复制", 520, 440, 70, 32),
        (5, "复制", 520, 498, 70, 32),
        (6, "取消", 403, 555, 85, 36),
        (7, "保存配置", 498, 555, 109, 36),
        (8, "", 143, 149, 129, 33),
        (9, "", 143, 201, 463, 252),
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
            if edit { WS_EX_CLIENTEDGE } else { 0 },
            wide(if edit { "EDIT" } else { "BUTTON" }).as_ptr(),
            wide(t).as_ptr(),
            WS_TABSTOP | WS_CHILD | style | if id <= 5 || id == 20 { WS_VISIBLE } else { 0 },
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
            });
        }
    }
}
unsafe fn draw_button(d: &DRAWITEMSTRUCT) {
    let c = Canvas(d.hDC);
    let id = d.CtlID;
    let t = button_text(d.hwndItem);
    let (bg, fg) = match id {
        1 if t == "结束并启动" => (0xffdc9b, 0x663900),
        1 if t == "停止网关" => (0xffe6e2, 0x992e26),
        1 => (0x7ce7c5, NAVY),
        2 | 20 => (0x304b6b, WHITE),
        22 => (0xffe6e2, 0x992e26),
        7 => (BLUE, WHITE),
        _ => (0xeaf2ff, BLUE),
    };
    c.block(
        d.rcItem,
        match id {
            1 | 2 | 20 => NAVY,
            3..=5 => WHITE,
            _ => BG,
        },
        0,
    );
    let pressed = d.itemState & ODS_SELECTED != 0;
    c.block(d.rcItem, if pressed { 0x4470b2 } else { bg }, 7);
    c.text(
        d.rcItem,
        &t,
        14,
        if pressed { WHITE } else { fg },
        true,
        false,
        true,
    );
    if d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0 {
        let mut r = d.rcItem;
        InflateRect(&mut r, -3, -3);
        DrawFocusRect(d.hDC, &r);
    }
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
        WM_COMMAND if wp >> 16 == 0 && (wp <= 7 || (20..=24).contains(&wp)) && lp != 0 => {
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
                    a.as_ref().unwrap().draw(&Canvas(mem))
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
        DPI = (GetDpiForSystem() as i32)
            .min(((GetSystemMetrics(SM_CYSCREEN) - 100) * 96 / H).max(72));
        let title = wide("OpenAI 本地网关  ·  控制面板");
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
        let edit_font = font(15, false, true);
        STATE.with(|s| {
            *s.borrow_mut() = Some(App {
                data,
                status: Status::Offline,
                editing: false,
                logs: false,
                page: 0,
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
            hIcon: LoadIconW(nil(), IDI_APPLICATION),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut r = rect(0, 0, W, H);
        AdjustWindowRect(&mut r, style, 0);
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        let w = CreateWindowExW(
            0,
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
