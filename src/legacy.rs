use crate::config;
use std::{
    io::{Read, Write},
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE},
};
fn name(port: u16) -> Vec<u16> {
    format!(r"Local\OpenAILocalGateway_{port}_Stop")
        .encode_utf16()
        .chain([0])
        .collect()
}
// 持有同一个旧托盘事件句柄，避免检查期间误发信号给新实例。
struct Signal(HANDLE);
impl Drop for Signal {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn signal(port: u16) -> Option<Signal> {
    let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name(port).as_ptr()) };
    (!h.is_null()).then(|| Signal(h))
}
pub fn detected(port: u16) -> bool {
    signal(port).is_some()
}
fn active(port: u16) -> Option<u64> {
    let timeout = Duration::from_secs(1);
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), timeout).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(
        s,
        "GET /health HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let deadline = Instant::now() + timeout;
    let mut raw = Vec::new();
    let mut buf = [0; 2048];
    loop {
        s.set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = s.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > 16384 {
            return None;
        }
    }
    let (head, body) = std::str::from_utf8(&raw).ok()?.split_once("\r\n\r\n")?;
    if head.split_whitespace().nth(1)? != "200" {
        return None;
    }
    let data: serde_json::Value = serde_json::from_str(body).ok()?;
    if data["service"] != "OpenAILocalGateway" || data["gatewayVersion"] != 2 {
        return None;
    }
    data["active"].as_u64()
}
pub fn release(port: u16) -> Result<(), String> {
    if config::free(port) {
        return Ok(());
    }
    let event = signal(port).ok_or("端口已被其他程序占用，请更换端口或手动释放")?;
    match active(port) {
        Some(0) => {}
        Some(n) => return Err(format!("旧网关有 {n} 个请求正在处理，请稍后再启动")),
        None => return Err("无法确认旧网关状态，未停止占用程序".into()),
    }
    if unsafe { SetEvent(event.0) } == 0 {
        return Err("无法通知旧网关退出，请从旧托盘停止".into());
    }
    drop(event);
    let deadline = Instant::now() + Duration::from_secs(7);
    while !config::free(port) {
        if Instant::now() >= deadline {
            return Err("旧网关尚未释放端口，请检查旧托盘后重试".into());
        }
        thread::sleep(Duration::from_millis(80));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    #[test]
    fn unrelated_listener_is_preserved() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = listener.local_addr().unwrap().port();
        assert!(release(p).is_err());
        assert!(!config::free(p));
    }
    #[test]
    fn only_idle_identified_gateway_receives_stop() {
        for (service, count, expected) in [
            ("other", 0, false),
            ("OpenAILocalGateway", 1, false),
            ("OpenAILocalGateway", 0, true),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let p = listener.local_addr().unwrap().port();
            assert!(!detected(p));
            let event = Signal(unsafe { CreateEventW(std::ptr::null(), 1, 0, name(p).as_ptr()) });
            assert!(!event.0.is_null());
            let worker = thread::spawn(move || release(p));
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0; 1024];
            let mut n = 0;
            while !req[..n].ends_with(b"\r\n\r\n") {
                let read = s.read(&mut req[n..]).unwrap();
                assert!(read > 0);
                n += read;
            }
            let body = serde_json::json!({"service":service,"gatewayVersion":2,"active":count});
            write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}").unwrap();
            drop(s);
            assert_eq!(unsafe { WaitForSingleObject(event.0, 500) } == 0, expected);
            if expected {
                drop(listener)
            }
            assert_eq!(worker.join().unwrap().is_ok(), expected);
        }
    }
}
