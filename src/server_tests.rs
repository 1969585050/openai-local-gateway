use super::*;
use crate::protocol::{convert, result, Cache};
use axum::body::Bytes;
use reqwest::Client;

#[test]
fn tools_and_isolation() {
    let mut cache = Cache::default();
    let mut b = json!({"model":"gpt-6.3-astra","messages":[{"role":"user","content":[{"type":"text","text":"hi"},{"type":"image_url","image_url":{"url":"data:example"}}]}],"tools":[{"type":"function","function":{"name":"read","parameters":{"type":"object"}}}],"reasoning_effort":"none","temperature":1,"response_format":{"type":"json_schema","json_schema":{"name":"schema"}}});
    let v = convert(&b, [1; 32], &mut cache).unwrap();
    assert_eq!(v["input"][0]["content"][1]["detail"], "auto");
    assert_eq!(v["text"]["format"]["type"], "json_schema");
    assert_eq!(v["tools"][0]["name"], "read");
    assert_eq!(v["reasoning"]["effort"], "low");
    assert!(v.get("temperature").is_none());
    assert_eq!(v["store"], false);
    let mut r = json!({"status":"completed","output":[{"type":"reasoning","encrypted_content":"test"},{"type":"function_call","name":"read","call_id":"1","arguments":"{}"}]});
    let out = result(&r, [1; 32], &mut cache).unwrap();
    assert_eq!(out.finish, "tool_calls");
    b["messages"].as_array_mut().unwrap().extend([
        json!({"role":"assistant","tool_calls":out.calls}),
        json!({"role":"tool","tool_call_id":"1","content":"ok"}),
    ]);
    let v = convert(&b, [1; 32], &mut cache).unwrap();
    assert_eq!(v["input"][1]["type"], "reasoning");
    assert_eq!(v["input"][3]["type"], "function_call_output");
    assert_eq!(
        convert(&b, [2; 32], &mut cache).unwrap()["input"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    r["status"] = json!("incomplete");
    let out = result(&r, [1; 32], &mut cache).unwrap();
    assert_eq!(out.finish, "length");
    assert!(out.calls.is_empty());
}

#[tokio::test]
async fn fragmented_sse() {
    let s = Arc::new(Stats::default());
    s.active.store(1, Relaxed);
    let reply = Reply::new("model", true, [0; 32], Active(s.clone()));
    let end = json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"text":"你好"}]}],"usage":{"total_tokens":7}}});
    let events = format!(
        "data: {}\r\n\r\ndata: {end}\n\n",
        json!({"type":"response.output_text.delta","delta":"你好"})
    );
    let log = Arc::new(crate::journal::Journal::default());
    let response = reply.stream(
        futures_util::stream::iter(
            events
                .into_bytes()
                .into_iter()
                .map(|b| Ok(Bytes::from(vec![b]))),
        ),
        log.begin("chat/completions"),
    );
    let raw = String::from_utf8(
        to_bytes(response.into_body(), 65536)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert_eq!(log.snapshot()[0].code, 200);
    assert!(log.snapshot()[0].first.is_some());
    assert_eq!(log.snapshot()[0].total, Some(7));
    assert_eq!(raw.matches("你好").count(), 1);
    assert!(raw.ends_with("data: [DONE]\n\n"));
    assert!(raw.contains("\"total_tokens\":7"));
    assert_eq!(s.active.load(Relaxed), 0);
}

async fn fake(req: Request) -> Response {
    let (p, b) = req.into_parts();
    let bytes = to_bytes(b, 65536).await.unwrap();
    if p.uri.path() != "/v1/responses" {
        return bytes.into_response();
    }
    let data: V = serde_json::from_slice(&bytes).unwrap();
    if data["model"] == "test-error" {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "10")],
            Json(json!({"error":"limited"})),
        )
            .into_response();
    }
    if data["input"].is_string() {
        return Json(data).into_response();
    }
    Json(json!({"status":"completed","output":[{"type":"message","content":[{"text":format!("{}:{}",header(&p.headers,"openai-project"),data["max_output_tokens"])}]}],"usage":{"total_tokens":7}})).into_response()
}
#[tokio::test]
async fn http_contract() {
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", upstream.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(upstream, Router::new().fallback(fake))
            .await
            .unwrap()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let conf = json!({"port":addr.port(),"allowedOrigins":["http://localhost:8080"]});
    let app = router(conf, Arc::default(), base).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{addr}");
    let health = || c.get(format!("{url}/health"));
    assert_eq!(
        health()
            .header("host", "invalid")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        health()
            .header("origin", "https://invalid.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let pre = c
        .request(Method::OPTIONS, format!("{url}/v1/chat/completions"))
        .header("origin", "http://localhost:8080")
        .send()
        .await
        .unwrap();
    assert_eq!(pre.status(), 204);
    assert_eq!(
        pre.headers()["access-control-allow-origin"],
        "http://localhost:8080"
    );
    assert_eq!(
        c.get(format!("{url}/models"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for path in [
        "/v1/models",
        "/direct/v1/models",
        "/v1/models/m",
        "/models/",
    ] {
        assert_eq!(
            c.get(format!("{url}{path}"))
                .bearer_auth("test")
                .send()
                .await
                .unwrap()
                .status(),
            200
        )
    }
    let post = |path: &str, b: &V| {
        c.post(format!("{url}{path}"))
            .bearer_auth("test")
            .header("openai-project", "P")
            .json(b)
            .send()
    };
    let mut b =
        json!({"model":"test-1","messages":[{"role":"user","content":"hi"}],"max_tokens":50});
    assert_eq!(post("/unknown", &b).await.unwrap().status(), 404);
    assert_eq!(
        post("/v1/chat/completions", &V::Null)
            .await
            .unwrap()
            .status(),
        400
    );
    let (a, d) = tokio::join!(
        post("/v1/chat/completions", &b),
        post("/direct/v1/chat/completions", &b)
    );
    assert_eq!(
        a.unwrap().json::<V>().await.unwrap()["choices"][0]["message"]["content"],
        "P:50"
    );
    assert_eq!(d.unwrap().json::<V>().await.unwrap(), b);
    b["model"] = json!("unlisted-model");
    let response = post("/v1/chat/completions", &b)
        .await
        .unwrap()
        .json::<V>()
        .await
        .unwrap();
    assert_eq!(response["choices"][0]["message"]["content"], "P:50");
    assert_eq!(response["model"], b["model"]);
    assert_eq!(response["usage"]["total_tokens"], 7);
    assert_eq!(
        post("/convert/v1/chat/completions", &b)
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        post("/v1/chat/completions", &json!({"messages":[]}))
            .await
            .unwrap()
            .status(),
        400
    );
    b["model"] = json!("test-error");
    let err = post("/v1/chat/completions", &b).await.unwrap();
    assert_eq!(err.status(), 429);
    assert_eq!(err.headers()["retry-after"], "10");
    b["n"] = json!(2);
    assert_eq!(
        post("/v1/chat/completions", &b).await.unwrap().status(),
        400
    );
    for path in ["/v1/responses", "/v1/embeddings"] {
        let raw = json!({"input":"hello"});
        assert_eq!(
            post(path, &raw).await.unwrap().json::<V>().await.unwrap(),
            raw
        )
    }
    assert_eq!(
        health().send().await.unwrap().json::<V>().await.unwrap()["converted"],
        3
    );
    let entries = crate::journal::LOG.snapshot();
    assert!(entries
        .iter()
        .any(|r| r.code == 429 && r.model == "test-error" && r.mode == "协议转换"));
    assert!(entries
        .iter()
        .any(|r| r.code == 200 && r.mode == "直接转发"));
    assert!(entries.iter().any(|r| r.code == 401));
    assert!(!entries.iter().any(|r| r.line().contains("hello")
        || r.line().contains("Bearer")
        || r.endpoint == "health"));
}
#[tokio::test]
async fn stream_error_is_logged() {
    let log = Arc::new(crate::journal::Journal::default());
    let stats = Arc::new(Stats::default());
    stats.active.store(1, Relaxed);
    let reply = Reply::new("model", true, [0; 32], Active(stats));
    let response = reply.stream(futures_util::stream::empty(), log.begin("chat/completions"));
    let _ = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(log.snapshot()[0].code, 502);
}
