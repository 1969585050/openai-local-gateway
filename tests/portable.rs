use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    ptr::null_mut,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{VK_END, VK_HOME, VK_RIGHT},
        WindowsAndMessaging::*,
    },
};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait(mut check: impl FnMut() -> bool) {
    for _ in 0..100 {
        if check() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50))
    }
    panic!("等待窗口或服务超时")
}
fn health(p: u16) -> bool {
    let Ok(mut stream) =
        TcpStream::connect_timeout(&([127, 0, 0, 1], p).into(), Duration::from_millis(200))
    else {
        return false;
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    write!(
        stream,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    buf.contains("OpenAILocalGateway")
}
unsafe fn panel(pid: u32) -> HWND {
    let mut w: HWND = null_mut();
    wait(|| {
        let mut next = FindWindowExW(null_mut(), null_mut(), null_mut(), null_mut());
        while !next.is_null() {
            let mut owner = 0;
            GetWindowThreadProcessId(next, &mut owner);
            if owner == pid && IsWindowVisible(next) != 0 && !GetDlgItem(next, 8).is_null() {
                w = next;
                return true;
            }
            next = FindWindowExW(null_mut(), next, null_mut(), null_mut());
        }
        false
    });
    w
}
unsafe fn alpha(w: HWND) -> u8 {
    let mut value = 0;
    assert_ne!(
        GetLayeredWindowAttributes(w, null_mut(), &mut value, null_mut()),
        0
    );
    value
}
#[test]
#[ignore = "需要 Windows 桌面会话"]
fn standalone() {
    let dir = std::env::temp_dir().join(format!(
        "RustGatewaySmoke-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("网关.exe");
    fs::copy(env!("CARGO_BIN_EXE_openai-local-gateway"), &exe).unwrap();
    let mut child = ChildGuard(Command::new(&exe).current_dir(&dir).spawn().unwrap());
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    unsafe {
        let w = panel(child.0.id());
        let click = |id| {
            SendMessageW(GetDlgItem(w, id), BM_CLICK, 0, 0);
        };
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_ne!(SendMessageW(w, WM_GETICON, ICON_SMALL as usize, 0), 0);
        assert_ne!(GetClassLongPtrW(w, GCLP_HICON), 0);
        let mut bounds = std::mem::zeroed();
        assert_ne!(GetWindowRect(w, &mut bounds), 0);
        assert!(bounds.right - bounds.left <= 600 && bounds.bottom - bounds.top <= 300);
        click(4);
        assert!(GetDlgItem(w, 5).is_null());
        click(3);
        click(20);
        assert_ne!(IsWindowVisible(GetDlgItem(w, 22)), 0);
        click(24);
        click(23);
        click(22);
        click(20);
        assert_ne!(IsWindowVisible(GetDlgItem(w, 2)), 0);
        assert_eq!(alpha(w), 226);
        let slider = GetDlgItem(w, 27);
        let adjust = |key: u16| {
            SendMessageW(slider, WM_KEYDOWN, key as usize, 0);
            SendMessageW(slider, WM_KEYUP, key as usize, 0);
        };
        click(2);
        assert!(GetDlgItem(w, 9).is_null());
        assert_ne!(IsWindowVisible(slider), 0);
        adjust(VK_END);
        assert_eq!(alpha(w), 76);
        click(26);
        assert_eq!(alpha(w), 226);
        adjust(VK_HOME);
        assert_eq!(alpha(w), 255);
        click(6);
        assert_eq!(alpha(w), 226);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        click(2);
        let text: Vec<u16> = port.to_string().encode_utf16().chain([0]).collect();
        assert_ne!(
            SendMessageW(GetDlgItem(w, 8), WM_SETTEXT, 0, text.as_ptr() as isize),
            0
        );
        click(7);
        let file = dir.join("gateway.json");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&file).unwrap()).unwrap()["port"],
            port
        );
        // 模拟旧托盘和监听进程，验证一次点击即可停止旧服务并接管原端口。
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{CreateEventW, WaitForSingleObject},
        };
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let name: Vec<_> = format!(r"Local\OpenAILocalGateway_{port}_Stop")
            .encode_utf16()
            .chain([0])
            .collect();
        let event = CreateEventW(null_mut(), 1, 0, name.as_ptr());
        assert!(!event.is_null());
        wait(|| {
            let mut label = [0u16; 64];
            let n = SendMessageW(
                GetDlgItem(w, 1),
                WM_GETTEXT,
                label.len(),
                label.as_mut_ptr() as isize,
            );
            String::from_utf16_lossy(&label[..n as usize]) == "结束并启动"
        });
        click(1);
        listener.set_nonblocking(true).unwrap();
        let mut client = None;
        wait(|| {
            client = listener.accept().ok();
            client.is_some()
        });
        let (mut s, _) = client.unwrap();
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut buf = Vec::new();
        while !buf.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            s.read_exact(&mut byte).unwrap();
            buf.push(byte[0]);
        }
        s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"service\":\"OpenAILocalGateway\",\"gatewayVersion\":2,\"active\":0}").unwrap();
        drop(s);
        assert_eq!(WaitForSingleObject(event, 2000), 0);
        CloseHandle(event);
        drop(listener);
        wait(|| health(port));
        let mut expected: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        click(2);
        assert_ne!(GetWindowLongW(GetDlgItem(w, 8), GWL_STYLE) & ES_READONLY, 0);
        adjust(VK_RIGHT);
        assert_eq!(alpha(w), 224);
        click(7);
        assert_eq!(IsWindowVisible(slider), 0);
        assert!(health(port));
        expected["transparency"] = 12.into();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&file).unwrap()).unwrap(),
            expected
        );
        SendMessageW(w, WM_CLOSE, 0, 0);
        assert_eq!(IsWindowVisible(w), 0);
        assert!(health(port));
        SendMessageW(w, WM_APP + 1, 1, WM_LBUTTONDBLCLK as isize);
        assert_ne!(IsWindowVisible(w), 0);
        click(1);
        wait(|| TcpListener::bind(("127.0.0.1", port)).is_ok());
        click(1);
        wait(|| health(port));
        click(1);
        SendMessageW(w, WM_CLOSE, 0, 0);
        wait(|| child.0.try_wait().unwrap().is_some());
        assert!(child.0.wait().unwrap().success());
        let mut restarted = ChildGuard(Command::new(&exe).current_dir(&dir).spawn().unwrap());
        let restored = panel(restarted.0.id());
        assert_eq!(alpha(restored), 224);
        SendMessageW(restored, WM_CLOSE, 0, 0);
        wait(|| restarted.0.try_wait().unwrap().is_some());
        assert!(restarted.0.wait().unwrap().success());
        fs::remove_file(file).unwrap();
        fs::remove_file(exe).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
