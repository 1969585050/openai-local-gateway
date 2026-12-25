use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub type Scope = [u8; 32];
#[derive(Default)]
pub struct Cache(VecDeque<(Scope, Instant, Vec<V>)>);
fn key(scope: Scope, c: &V) -> Scope {
    Sha256::digest(
        serde_json::to_vec(&(scope, &c["call_id"], &c["name"], &c["arguments"])).unwrap(),
    )
    .into()
}
impl Cache {
    pub fn prune(&mut self) {
        self.0
            .retain(|(_, t, _)| t.elapsed() < Duration::from_secs(900))
    }
    fn remember(&mut self, scope: Scope, items: &[V]) {
        self.prune();
        let mut pending = vec![];
        for i in items {
            if i["type"] == "reasoning" && i["encrypted_content"].is_string() {
                pending.push(i.clone())
            }
            if i["type"] == "function_call" && !pending.is_empty() {
                self.0
                    .push_back((key(scope, i), Instant::now(), std::mem::take(&mut pending)));
                if self.0.len() > 64 {
                    self.0.pop_front();
                }
            }
        }
    }
}
fn named(v: &V) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty())
}
pub fn convert(b: &V, scope: Scope, cache: &mut Cache) -> Result<V, &'static str> {
    let messages = b["messages"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("messages")?;
    if !b["n"].is_null() && b["n"] != 1 {
        return Err("n");
    }
    if !b["stream"].is_null() && !b["stream"].is_boolean() {
        return Err("stream");
    }
    for k in [
        "functions",
        "function_call",
        "audio",
        "prediction",
        "modalities",
    ] {
        if !b[k].is_null() {
            return Err(k);
        }
    }
    if !b["stop"].is_null() && b["stop"] != json!([]) {
        return Err("stop");
    }
    let mut input = vec![];
    cache.prune();
    for m in messages {
        let role = m["role"].as_str().ok_or("messages")?;
        if !matches!(role, "system" | "developer" | "user" | "assistant" | "tool")
            || !m["function_call"].is_null()
        {
            return Err("messages");
        }
        let c = &m["content"];
        if role == "tool" {
            if !named(&m["tool_call_id"]) {
                return Err("tool_call_id");
            }
            input.push(json!({"type":"function_call_output","call_id":m["tool_call_id"],"output":c.as_str().map(str::to_owned).unwrap_or_else(||c.to_string())}));
            continue;
        }
        let calls = if m["tool_calls"].is_null() {
            &[][..]
        } else {
            m["tool_calls"].as_array().ok_or("tool_calls")?.as_slice()
        };
        if !c.is_null() && (c != "" || calls.is_empty()) {
            let content = match c {
                V::Array(parts) => {
                    let mut out = vec![];
                    for p in parts {
                        out.push(match p["type"].as_str(){
 Some("text")=>json!({"type":"input_text","text":p["text"].as_str().ok_or("messages")?}),
 Some("image_url")=>json!({"type":"input_image","image_url":p["image_url"]["url"].as_str().ok_or("messages")?,"detail":p["image_url"]["detail"].as_str().unwrap_or("auto")}),
 _=>return Err("messages")
 });
                    }
                    V::Array(out)
                }
                V::String(_) => c.clone(),
                _ => return Err("messages"),
            };
            input.push(json!({"role":role,"content":content}));
        }
        for t in calls {
            let f = &t["function"];
            if !named(&t["id"]) || !named(&f["name"]) {
                return Err("tool_calls");
            }
            let call = json!({"type":"function_call","call_id":t["id"],"name":f["name"],"arguments":f["arguments"]});
            let id = key(scope, &call);
            if let Some((_, _, items)) = cache.0.iter().rev().find(|x| x.0 == id) {
                input.extend_from_slice(items)
            }
            input.push(call);
        }
    }
    let model = b["model"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("model")?;
    let mut r = json!({"model":model,"input":input,"store":false,"stream":b["stream"]==true});
    let effort = b["reasoning_effort"].as_str();
    if model == "gpt-6.3-astra" || model.starts_with("gpt-6.3-astra-") {
        r["reasoning"] = json!({"effort":effort.filter(|e|matches!(*e,"low"|"medium"|"high"|"xhigh")).unwrap_or("low")});
    } else {
        if let Some(e) = effort {
            r["reasoning"] = json!({"effort":e})
        }
        if matches!(effort, None | Some("none")) {
            for k in ["temperature", "top_p"] {
                if !b[k].is_null() {
                    r[k] = b[k].clone()
                }
            }
        }
    }
    if !b["tools"].is_null() {
        let mut tools = vec![];
        for t in b["tools"].as_array().ok_or("tools")? {
            let f = &t["function"];
            if t["type"] != "function" || !named(&f["name"]) {
                return Err("tools");
            }
            let mut v = json!({"type":"function","name":f["name"],"strict":f["strict"]==true});
            for k in ["description", "parameters"] {
                if !f[k].is_null() {
                    v[k] = f[k].clone()
                }
            }
            tools.push(v);
        }
        if !tools.is_empty() {
            r["tools"] = tools.into();
            let choice = &b["tool_choice"];
            r["tool_choice"] = if choice["function"].is_object() {
                json!({"type":"function","name":choice["function"]["name"]})
            } else if choice.is_null() {
                json!("auto")
            } else {
                choice.clone()
            };
            r["parallel_tool_calls"] = json!(b["parallel_tool_calls"] == true);
        }
    }
    if !r["reasoning"].is_null() || !r["tools"].is_null() {
        r["include"] = json!(["reasoning.encrypted_content"])
    }
    let fmt = &b["response_format"];
    match fmt["type"].as_str() {
        Some("json_object") => r["text"] = json!({"format":{"type":"json_object"}}),
        Some("json_schema") => {
            if !fmt["json_schema"].is_object() {
                return Err("response_format");
            }
            r["text"] = json!({"format":fmt["json_schema"]});
            r["text"]["format"]["type"] = json!("json_schema");
        }
        _ => {}
    }
    for k in ["max_completion_tokens", "max_tokens"] {
        if !b[k].is_null() {
            r["max_output_tokens"] = b[k].clone();
            break;
        }
    }
    Ok(r)
}
pub struct Output {
    pub text: String,
    pub calls: Vec<V>,
    pub usage: V,
    pub finish: &'static str,
}
pub fn result(r: &V, scope: Scope, cache: &mut Cache) -> Option<Output> {
    let items = r["output"].as_array()?;
    let complete = r["status"] == "completed";
    if !complete && r["status"] != "incomplete" {
        return None;
    }
    let mut text = String::new();
    let mut calls = vec![];
    for i in items {
        if i["type"] == "message" {
            for p in i["content"].as_array()? {
                text.push_str(
                    p["text"]
                        .as_str()
                        .or_else(|| p["refusal"].as_str())
                        .unwrap_or_default(),
                )
            }
        }
        if complete && i["type"] == "function_call" && i["status"] != "incomplete" {
            calls.push(json!({"type":"function","id":i["call_id"],"function":{"name":i["name"],"arguments":i["arguments"]}}))
        }
    }
    if complete {
        cache.remember(scope, items)
    }
    let u = &r["usage"];
    let usage = json!({"prompt_tokens":u["input_tokens"].as_u64().unwrap_or(0),"completion_tokens":u["output_tokens"].as_u64().unwrap_or(0),"total_tokens":u["total_tokens"].as_u64().unwrap_or(0)});
    let finish = if !complete {
        "length"
    } else if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    Some(Output {
        text,
        calls,
        usage,
        finish,
    })
}
