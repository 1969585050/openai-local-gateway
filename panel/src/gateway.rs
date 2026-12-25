use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub fn home() -> PathBuf {
    std::env::current_exe().unwrap().parent().unwrap().into()
}
pub fn config() -> Result<Value, String> {
    let text = fs::read_to_string(home().join("gateway.json")).map_err(|e| e.to_string())?;
    let data: Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    if !data["convertModels"].is_array()
        || !data["allowedOrigins"].is_array()
        || data
            .get("port")
            .is_some_and(|v| !v.as_u64().is_some_and(|n| (1024..=65535).contains(&n)))
    {
        return Err("请检查 gateway.json 里的端口和规则".into());
    }
    Ok(data)
}
pub fn port(v: &Value) -> u16 {
    v["port"].as_u64().unwrap_or(18341) as u16
}
pub fn rules(v: &Value) -> String {
    v["convertModels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join("\r\n")
}
pub fn edit(old: &Value, p: &str, lines: &str) -> Result<Value, String> {
    let p = p
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|p| *p >= 1024)
        .ok_or("端口范围为 1024 至 65535")?;
    let mut models = Vec::new();
    for line in lines.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let name = line.strip_suffix('*').unwrap_or(line);
        if name.is_empty()
            || name.contains('*')
            || name.chars().any(char::is_whitespace)
            || name.starts_with("sk-")
        {
            return Err("每行填一个模型名，星号只能放在末尾".into());
        }
        if !models.contains(&line) {
            models.push(line)
        }
    }
    let mut data = old.clone();
    data["port"] = json!(p);
    data["convertModels"] = json!(models);
    Ok(data)
}

pub fn save(old: &Value, new: &Value) -> Result<(), String> {
    if &config()? != old {
        return Err("配置已由其他程序更改，请重新打开面板".into());
    }
    let tmp = home().join(format!(".gateway-{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&tmp).map_err(|e| e.to_string())?;
    let result = (|| {
        f.write_all(serde_json::to_string_pretty(new).unwrap().as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, home().join("gateway.json"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(|e| e.to_string())
}

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    Checking,
    Offline,
    Unavailable,
    Online(Value),
}
pub fn probe(p: u16) -> Status {
    // Windows 对未监听端口的连接拒绝可能晚于探测超时，先检查端口是否空闲。
    if std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, p)).is_ok() {
        return Status::Offline;
    }
    let timeout = Duration::from_millis(600);
    let mut stream =
        match TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, p)), timeout) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => return Status::Offline,
            Err(_) => return Status::Unavailable,
        };
    let read = || -> Option<Value> {
        stream.set_read_timeout(Some(timeout)).ok()?;
        stream.set_write_timeout(Some(timeout)).ok()?;
        write!(
            stream,
            "GET /health HTTP/1.0\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n"
        )
        .ok()?;
        let mut buf = String::new();
        stream.take(16384).read_to_string(&mut buf).ok()?;
        let (head, body) = buf.split_once("\r\n\r\n")?;
        if !head.contains(" 200 ") {
            return None;
        }
        let data: Value = serde_json::from_str(body).ok()?;
        (data["service"] == "OpenAILocalGateway").then_some(data)
    };
    read().map(Status::Online).unwrap_or(Status::Unavailable)
}

pub fn control(start: bool) -> Result<(), String> {
    let dir = home();
    let portable = dir.join(if start {
        "启动网关.exe"
    } else {
        "停止网关.exe"
    });
    let exe = if portable.is_file() {
        portable
    } else {
        dir.join(Path::new("GatewayTray.exe"))
    };
    Command::new(exe)
        .current_dir(dir)
        .arg(if start { "start" } else { "stop" })
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法打开网关程序：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings() {
        let old =
            json!({"allowedOrigins":["https://example.org"],"convertModels":["a"],"extra":true});
        assert_eq!(port(&old), 18341);
        let new = edit(&old, "19222", " a \nb-*\na").unwrap();
        assert_eq!(rules(&new), "a\r\nb-*");
        assert_eq!(new["allowedOrigins"], old["allowedOrigins"]);
        assert_eq!(new["extra"], true);
        for p in ["0", "1023", "65536", "x"] {
            assert!(edit(&old, p, "ok").is_err())
        }
        for m in ["*", "x*y", "a b", "sk-test"] {
            assert!(edit(&old, "18341", m).is_err())
        }
    }
}

#[cfg(test)]
#[test]
fn vacant_port_is_offline() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let p = listener.local_addr().unwrap().port();
    drop(listener);
    assert_eq!(probe(p), Status::Offline);
}
