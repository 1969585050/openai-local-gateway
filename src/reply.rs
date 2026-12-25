use crate::protocol::{self, Cache, Output, Scope};
use axum::{
    body::Body,
    response::{IntoResponse, Response},
    Json,
};
use futures_util::StreamExt;
use serde_json::{json, Value as V};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Default)]
pub struct Stats {
    pub active: AtomicUsize,
    pub forwarded: AtomicUsize,
    pub converted: AtomicUsize,
    pub completed: AtomicUsize,
    pub calls: AtomicUsize,
    pub results: AtomicUsize,
    pub last: AtomicUsize,
    pub cache: Mutex<Cache>,
}
impl Stats {
    pub fn health(&self) -> V {
        json!({"service":"OpenAILocalGateway","gatewayVersion":2,"active":self.active.load(Relaxed),"forwarded":self.forwarded.load(Relaxed),"converted":self.converted.load(Relaxed),"completed":self.completed.load(Relaxed),"toolCalls":self.calls.load(Relaxed),"toolResults":self.results.load(Relaxed),"lastStatus":self.last.load(Relaxed)})
    }
}
pub struct Active(pub Arc<Stats>);
impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Relaxed);
    }
}
pub struct Reply {
    base: V,
    usage: bool,
    scope: Scope,
    guard: Active,
}
impl Reply {
    pub fn new(model: &str, usage: bool, scope: Scope, guard: Active) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            base: json!({"model":model,"id":format!("chatcmpl-{:x}-{}",now.as_nanos(),SEQ.fetch_add(1,Relaxed)),"created":now.as_secs()}),
            usage,
            scope,
            guard,
        }
    }
    fn result(&self, r: &V) -> Option<Output> {
        let s = &self.guard.0;
        let out = protocol::result(r, self.scope, &mut *s.cache.lock().ok()?)?;
        if out.finish != "length" {
            s.completed.fetch_add(1, Relaxed);
            s.calls.fetch_add(out.calls.len(), Relaxed);
        }
        Some(out)
    }
    pub fn single(&self, r: &V) -> Option<Response> {
        let out = self.result(r)?;
        let mut message = json!({"role":"assistant","content":out.text});
        if !out.calls.is_empty() {
            message["tool_calls"] = out.calls.into()
        }
        let mut v = self.base.clone();
        v["object"] = json!("chat.completion");
        v["usage"] = out.usage;
        v["choices"] = json!([{"index":0,"message":message,"finish_reason":out.finish}]);
        Some(Json(v).into_response())
    }
    fn chunk(&self, delta: V, finish: Option<&str>) -> String {
        let mut v = self.base.clone();
        v["object"] = json!("chat.completion.chunk");
        v["choices"] = json!([{"index":0,"delta":delta,"finish_reason":finish}]);
        if self.usage {
            v["usage"] = V::Null
        }
        format!("data: {v}\n\n")
    }
    fn event(
        &self,
        line: &[u8],
        sent: &mut bool,
        trace: &crate::journal::Trace,
    ) -> Option<(String, bool)> {
        let Some(data) = line.strip_prefix(b"data:") else {
            return Some((String::new(), false));
        };
        let data = std::str::from_utf8(data).ok()?.trim();
        if data.is_empty() {
            return Some((String::new(), false));
        }
        let e: V = serde_json::from_str(data).ok()?;
        let mut s = String::new();
        match e["type"].as_str()? {
            "response.output_text.delta" | "response.refusal.delta" => {
                s = self.chunk(json!({"content":e["delta"].as_str()?}), None);
                if !*sent && !e["delta"].as_str()?.is_empty() {
                    trace.first();
                    *sent = true;
                }
            }
            "response.failed" | "error" => return None,
            "response.completed" | "response.incomplete" => {
                let mut out = self.result(&e["response"])?;
                trace.usage(&e["response"]["usage"]);
                if !*sent && !out.text.is_empty() {
                    s += &self.chunk(json!({"content":out.text}), None)
                }
                if !out.calls.is_empty() {
                    for (idx, c) in out.calls.iter_mut().enumerate() {
                        c["index"] = idx.into()
                    }
                    s += &self.chunk(json!({"tool_calls":out.calls}), None)
                }
                s += &self.chunk(json!({}), Some(out.finish));
                if self.usage {
                    let mut v = self.base.clone();
                    v["object"] = json!("chat.completion.chunk");
                    v["usage"] = out.usage;
                    v["choices"] = json!([]);
                    s += &format!("data: {v}\n\n")
                }
                s += "data: [DONE]\n\n";
                return Some((s, true));
            }
            _ => {}
        }
        Some((s, false))
    }
    pub fn stream(
        self,
        mut source: impl futures_util::Stream<Item = Result<axum::body::Bytes, reqwest::Error>>
            + Send
            + Unpin
            + 'static,
        trace: Arc<crate::journal::Trace>,
    ) -> Response {
        let body = Body::from_stream(async_stream::stream! {
            yield Ok::<_, std::convert::Infallible>(self.chunk(json!({"role":"assistant"}), None));
            let mut sent = false;
            let mut line = Vec::new();
            // 按字节收齐一行后解码，避免 UTF-8 字符被网络分片截断。
            'read: while let Some(Ok(bytes)) = source.next().await {
                for part in bytes.split_inclusive(|&b| b == b'\n') {
                    if line.len() + part.len() > 64 * 1024 * 1024 { break 'read }
                    line.extend_from_slice(part);
                    if !line.ends_with(b"\n") { continue }
                    let Some((message, done)) = self.event(&line, &mut sent,&trace) else { break 'read };
                    line.clear();
                    if done {trace.finish(200,"");}
                    if !message.is_empty() { yield Ok(message) }
                    if done { return }
                }
            }
            trace.finish(502,"流式中断");
            yield Ok("data: {\"error\":{\"message\":\"Upstream stream failed\"}}\n\n".to_owned());
        });
        ([("content-type", "text/event-stream; charset=utf-8")], body).into_response()
    }
}
