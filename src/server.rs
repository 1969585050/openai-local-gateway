use crate::{
    config::port,
    protocol,
    reply::{Active, Reply, Stats},
};
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use futures_util::StreamExt;
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, TcpListener},
    sync::{atomic::Ordering::Relaxed, Arc},
    time::Duration,
};
const REQUEST_HEADERS: [&str; 6] = [
    "authorization",
    "content-type",
    "openai-organization",
    "openai-project",
    "openai-beta",
    "x-client-request-id",
];
const RESPONSE_HEADERS: [&str; 3] = ["x-request-id", "retry-after", "openai-processing-ms"];
const POST: [&str; 12] = [
    "chat/completions",
    "responses",
    "responses/compact",
    "embeddings",
    "audio/transcriptions",
    "audio/translations",
    "audio/speech",
    "images/generations",
    "images/edits",
    "images/variations",
    "completions",
    "moderations",
];
pub struct Service {
    runtime: Option<tokio::runtime::Runtime>,
    pub stats: Arc<Stats>,
    task: tokio::task::JoinHandle<()>,
}
impl Service {
    pub fn start(config: V) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port(&config)))
            .map_err(|_| "端口已占用，请更换端口或停止旧网关")?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let stats = Arc::new(Stats::default());
        let app = router(config, stats.clone(), "https://api.openai.com/v1".into())
            .map_err(|_| "无法初始化 HTTPS 客户端")?;
        let listener = {
            let _enter = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?
        };
        let state = stats.clone();
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                if let Ok(mut cache) = state.cache.lock() {
                    cache.prune()
                }
            }
        });
        let task = runtime.spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            runtime: Some(runtime),
            stats,
            task,
        })
    }
    pub fn finished(&self) -> bool {
        self.task.is_finished()
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_millis(500))
        }
    }
}
struct Gateway {
    config: V,
    stats: Arc<Stats>,
    client: reqwest::Client,
    base: String,
}
fn router(config: V, stats: Arc<Stats>, base: String) -> Result<Router, reqwest::Error> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(300))
        .build()?;
    Ok(Router::new().fallback(handle).with_state(Arc::new(Gateway {
        config,
        stats,
        client,
        base,
    })))
}
fn route(path: &str, method: &Method) -> Option<(&'static str, String)> {
    let p = path.strip_prefix('/')?;
    let (mode, p) = if let Some(p) = p.strip_prefix("direct/") {
        ("direct", p)
    } else if let Some(p) = p.strip_prefix("convert/") {
        ("convert", p)
    } else {
        ("auto", p)
    };
    let p = p.strip_prefix("v1/").unwrap_or(p);
    let p = p.strip_suffix('/').unwrap_or(p);
    let model = p == "models"
        || p.strip_prefix("models/").is_some_and(|id| {
            id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        });
    ((method == Method::GET && model) || (method == Method::POST && POST.contains(&p)))
        .then(|| (mode, p.to_owned()))
}
fn error(status: u16, message: &str, param: Option<&str>) -> Response {
    (StatusCode::from_u16(status).unwrap(),Json(json!({"error":{"message":message,"type":if status>=500{"api_error"}else{"invalid_request_error"},"param":param}}))).into_response()
}
fn fail() -> Response {
    error(502, "OpenAI gateway: upstream request failed", None)
}
fn header<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or_default()
}
async fn handle(State(g): State<Arc<Gateway>>, req: Request) -> Response {
    let endpoint = route(req.uri().path(), req.method())
        .map(|(_, p)| {
            if p.starts_with("models/") {
                "models/:id".to_owned()
            } else {
                p
            }
        })
        .unwrap_or_else(|| "未知接口".to_owned());
    let trace = if req.uri().path() == "/health" || req.method() == Method::OPTIONS {
        None
    } else {
        Some(crate::journal::LOG.begin(&endpoint))
    };
    let res = dispatch(&g, req, trace.as_ref()).await;
    if let Some(t) = trace {
        if !res.status().is_success() || Arc::strong_count(&t) == 1 {
            t.finish(res.status().as_u16(), "")
        }
    }
    res
}
async fn dispatch(
    g: &Gateway,
    req: Request,
    trace: Option<&Arc<crate::journal::Trace>>,
) -> Response {
    let h = req.headers();
    let host = header(h, "host").to_ascii_lowercase();
    let p = port(&g.config);
    if host != format!("127.0.0.1:{p}") && host != format!("localhost:{p}") {
        return error(403, "Invalid local host", None);
    }
    let origin = h.get("origin").cloned();
    if let Some(o) = &origin {
        if h.get_all("origin").iter().count() != 1
            || !g.config["allowedOrigins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == o.to_str().ok())
        {
            return error(403, "Origin not allowed", None);
        }
    }
    let mut res = if origin.is_some() && req.method() == Method::OPTIONS {
        (
            StatusCode::NO_CONTENT,
            [
                ("access-control-allow-methods", "GET, POST".to_owned()),
                (
                    "access-control-allow-headers",
                    format!("*, {}", REQUEST_HEADERS.join(", ")),
                ),
            ],
        )
            .into_response()
    } else if req.method() == Method::GET
        && req.uri().path_and_query().map(|p| p.as_str()) == Some("/health")
    {
        Json(g.stats.health()).into_response()
    } else {
        if let Some(t) = trace {
            proxy(g, req, t).await.unwrap_or_else(|r| r)
        } else {
            error(404, "Unsupported endpoint", None)
        }
    };
    let h = res.headers_mut();
    h.insert("cache-control", "no-store".parse().unwrap());
    if let Some(o) = origin {
        h.insert("access-control-allow-origin", o);
        h.insert("vary", "Origin".parse().unwrap());
        h.insert(
            "access-control-expose-headers",
            RESPONSE_HEADERS.join(", ").parse().unwrap(),
        );
    }
    res
}
async fn proxy(
    g: &Gateway,
    req: Request,
    trace: &Arc<crate::journal::Trace>,
) -> Result<Response, Response> {
    let (parts, body) = req.into_parts();
    let (mode, mut path) = route(parts.uri.path(), &parts.method)
        .ok_or_else(|| error(404, "Unsupported endpoint", None))?;
    let h = &parts.headers;
    let auth = header(h, "authorization");
    if !auth.split_once(' ').is_some_and(|(kind, key)| {
        kind.eq_ignore_ascii_case("Bearer") && !key.is_empty() && !key.contains(char::is_whitespace)
    }) {
        return Err(error(401, "Missing API key", None));
    }
    let stats = &g.stats;
    stats.active.fetch_add(1, Relaxed);
    let mut guard = Some(Active(stats.clone()));
    let mut headers = HeaderMap::new();
    for k in REQUEST_HEADERS {
        if let Some(v) = h.get(k) {
            headers.insert(k, v.clone());
        }
    }
    let mut data = None;
    let mut chat = None;
    if parts.method == Method::POST {
        let mut bytes = to_bytes(body, 64 * 1024 * 1024)
            .await
            .map_err(|_| error(413, "Request too large", None))?;
        headers
            .entry("content-type")
            .or_insert("application/json".parse().unwrap());
        if path == "chat/completions" && mode != "direct" {
            let b: V =
                serde_json::from_slice(&bytes).map_err(|_| error(400, "Invalid JSON", None))?;
            let model = b["model"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| error(400, "Missing model", Some("model")))?;
            trace.model(model);
            let matched = g.config["convertModels"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(V::as_str)
                .any(|m| {
                    m.strip_suffix('*')
                        .map_or(m == model, |s| model.starts_with(s))
                });
            if mode == "convert" || matched {
                trace.mode(if b["stream"] == true {
                    "流式转换"
                } else {
                    "协议转换"
                });
                let scope = Sha256::digest(
                    serde_json::to_vec(&(
                        auth,
                        header(h, "openai-project"),
                        header(h, "openai-organization"),
                        model,
                    ))
                    .unwrap(),
                )
                .into();
                let converted = protocol::convert(&b, scope, &mut stats.cache.lock().unwrap())
                    .map_err(|k| {
                        error(
                            400,
                            &format!("Unsupported or invalid conversion parameter: {k}"),
                            Some(k),
                        )
                    })?;
                bytes = serde_json::to_vec(&converted).unwrap().into();
                path = "responses".into();
                headers.insert("content-type", "application/json".parse().unwrap());
                stats.converted.fetch_add(1, Relaxed);
                if b["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["role"] == "tool")
                {
                    stats.results.fetch_add(1, Relaxed);
                }
                chat = Some((
                    model.to_owned(),
                    b["stream"] == true,
                    b["stream_options"]["include_usage"] == true,
                    scope,
                ));
            }
        } else if bytes.len() <= 1024 * 1024 && bytes.first() == Some(&b'{') {
            if let Ok(v) = serde_json::from_slice::<V>(&bytes) {
                if let Some(m) = v["model"].as_str() {
                    trace.model(m)
                }
            }
        }
        data = Some(bytes);
    }
    if chat.is_none() {
        trace.mode("直接转发");
        stats.forwarded.fetch_add(1, Relaxed);
    }
    let url = format!(
        "{}/{}{}",
        g.base,
        path,
        parts
            .uri
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default()
    );
    let mut request = g.client.request(parts.method, url).headers(headers);
    if let Some(bytes) = data {
        request = request.body(bytes)
    }
    let up = request.send().await.map_err(|e| {
        trace.finish(
            502,
            if e.is_timeout() {
                "请求超时"
            } else if e.is_connect() {
                "连接失败"
            } else {
                "上游异常"
            },
        );
        fail()
    })?;
    let status = up.status();
    stats.last.store(status.as_u16() as usize, Relaxed);
    let meta = up.headers().clone();
    let mut res = if let Some((model, stream, usage, scope)) = chat.filter(|_| status.is_success())
    {
        let reply = Reply::new(&model, usage, scope, guard.take().unwrap());
        if stream {
            reply.stream(up.bytes_stream(), trace.clone())
        } else {
            let body: V = up.json().await.map_err(|_| fail())?;
            trace.usage(&body["usage"]);
            reply.single(&body).ok_or_else(fail)?
        }
    } else {
        let mut source = up.bytes_stream();
        let trace = trace.clone();
        let body = Body::from_stream(async_stream::stream! {
            // 客户端中断或流结束时一起释放请求计数。
            let _guard = guard;
            while let Some(item) = source.next().await {
                if item.is_err(){trace.finish(502,"转发中断")}
                yield item
            }
            trace.finish(status.as_u16(),"");
        });
        let mut r = (status, body).into_response();
        r.headers_mut().insert(
            "content-type",
            meta.get("content-type")
                .cloned()
                .unwrap_or_else(|| "application/json".parse().unwrap()),
        );
        r
    };
    for k in RESPONSE_HEADERS {
        if let Some(v) = meta.get(k) {
            res.headers_mut().insert(k, v.clone());
        }
    }
    Ok(res)
}
#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
