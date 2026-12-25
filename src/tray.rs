use std::{
    mem::{size_of, zeroed},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};
pub unsafe fn app_icon(size: i32) -> HICON {
    let module = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut());
    let h = LoadImageW(
        module,
        101usize as *const u16,
        IMAGE_ICON,
        size,
        size,
        LR_SHARED,
    );
    if h.is_null() {
        LoadIconW(null_mut(), IDI_APPLICATION)
    } else {
        h
    }
}
pub const MESSAGE: u32 = WM_APP + 1;
pub unsafe fn icon(w: HWND, op: u32) -> bool {
    let mut d: NOTIFYICONDATAW = zeroed();
    d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = w;
    d.uID = 1;
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    d.uCallbackMessage = MESSAGE;
    d.hIcon = app_icon(GetSystemMetrics(SM_CXSMICON));
    let tip: Vec<_> = "OpenAI 本地网关 · 双击打开面板".encode_utf16().collect();
    d.szTip[..tip.len()].copy_from_slice(&tip);
    Shell_NotifyIconW(op, &d) != 0
}
pub unsafe fn add(w: HWND) -> bool {
    icon(w, NIM_ADD) || icon(w, NIM_MODIFY)
}
pub unsafe fn remove(w: HWND) {
    icon(w, NIM_DELETE);
}
pub unsafe fn menu(w: HWND, running: bool) -> u32 {
    let m = CreatePopupMenu();
    for (id, text) in [
        (10, "打开控制面板"),
        (
            1,
            if running {
                "停止网关"
            } else {
                "启动网关"
            },
        ),
        (3, "复制自动转换地址"),
        (4, "复制强制转换地址"),
        (5, "复制直接转发地址"),
        (2, "网关设置"),
        (12, "复制第三方许可声明"),
        (11, "停止并退出"),
    ] {
        let t: Vec<_> = text.encode_utf16().chain([0]).collect();
        AppendMenuW(m, MF_STRING, id, t.as_ptr());
    }
    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    SetForegroundWindow(w);
    let cmd = TrackPopupMenu(
        m,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        p.x,
        p.y,
        0,
        w,
        null_mut(),
    );
    DestroyMenu(m);
    PostMessageW(w, WM_NULL, 0, 0);
    cmd as u32
}
