use serde_json::{json, Value};
use std::{fs, io::Write, path::PathBuf};

pub fn home() -> PathBuf {
    std::env::current_exe().unwrap().parent().unwrap().into()
}
pub fn config() -> Result<Value, String> {
    let text = match fs::read_to_string(home().join("gateway.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            include_str!("../gateway.default.json").to_owned()
        }
        Err(e) => return Err(e.to_string()),
    };
    parse(&text)
}
fn parse(text: &str) -> Result<Value, String> {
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
    for rule in data["convertModels"].as_array().unwrap() {
        let s = rule.as_str().ok_or("模型名称必须是字符串")?;
        if s.trim() != s || s.is_empty() || s.contains(char::is_whitespace) {
            return Err("模型名称无效".into());
        }
        edit(&data, "18341", s)?;
    }
    for origin in data["allowedOrigins"].as_array().unwrap() {
        let s = origin.as_str().ok_or("来源必须是字符串")?;
        let url = reqwest::Url::parse(s).map_err(|_| "来源地址无效")?;
        if !matches!(url.scheme(), "http" | "https") || url.origin().ascii_serialization() != s {
            return Err("只允许完整的 HTTP 或 HTTPS 来源，不含路径".into());
        }
    }
    Ok(data)
}
pub fn port(v: &Value) -> u16 {
    v["port"].as_u64().unwrap_or(18341) as u16
}
pub const DEFAULT_TRANSPARENCY: u8 = 11;
pub const MAX_TRANSPARENCY: u8 = 70;

// 兼容旧配置。外观字段无效时保留可见的面板，不影响网关启动。
pub fn transparency(v: &Value) -> u8 {
    v["transparency"]
        .as_u64()
        .filter(|&n| n <= MAX_TRANSPARENCY as u64)
        .map_or(DEFAULT_TRANSPARENCY, |n| n as u8)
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

pub enum Status {
    Offline,
    Online(Value),
}
pub fn free(p: u16) -> bool {
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, p)).is_ok()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_transparency() {
        let defaults = parse(include_str!("../gateway.default.json")).unwrap();
        assert_eq!(defaults["transparency"], DEFAULT_TRANSPARENCY);
        for value in [
            json!({}),
            json!({"transparency": -1}),
            json!({"transparency": 100}),
            json!({"transparency": "25"}),
        ] {
            assert_eq!(transparency(&value), DEFAULT_TRANSPARENCY);
        }
        for n in [0, 30, MAX_TRANSPARENCY] {
            let old = json!({"transparency": n});
            assert_eq!(transparency(&edit(&old, "19222", "test").unwrap()), n);
        }
    }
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
fn defaults_and_validation() {
    assert_eq!(
        port(&parse(include_str!("../gateway.default.json")).unwrap()),
        18341
    );
    for invalid in [
        r#"{"allowedOrigins":["*"],"convertModels":[]}"#,
        r#"{"allowedOrigins":[],"convertModels":["*"]}"#,
    ] {
        assert!(parse(invalid).is_err())
    }
}
