//! Talking to the model: OpenAI's chat completions (Ollama, LM Studio,
//! LocalAI, llama.cpp, vLLM, Jan, OpenAI, OpenRouter, Groq, Mistral, Gemini,
//! DeepSeek …) and Anthropic's messages. One answer per request (no
//! streaming); the conversation is converted to each format and back.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::{Api, Config, ToolCall, Turn};
use crate::agent::ToolSpec;

/// Anthropic's API version header.
const ANTHROPIC_VERSION: &str = "2023-06-01";
/// The longest answer asked of Anthropic (its API needs a limit).
const ANTHROPIC_MAX_TOKENS: u32 = 4096;

fn http() -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| format!("TLS is not available: {e}"))?;
    Ok(ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout_connect(Duration::from_secs(10))
        // a local model on a small machine can take minutes for an answer
        .timeout_read(Duration::from_secs(600))
        .user_agent(&format!("Shellport/{}", env!("CARGO_PKG_VERSION")))
        .build())
}

fn url(cfg: &Config, path: &str) -> String {
    format!("{}/{path}", cfg.base_url.trim_end_matches('/'))
}

/// A request with the provider's headers (the key, when there is one).
fn request(agent: &ureq::Agent, cfg: &Config, method: &str, path: &str) -> ureq::Request {
    let r = agent.request(method, &url(cfg, path));
    match cfg.api {
        Api::Anthropic => r.set("x-api-key", &cfg.key).set("anthropic-version", ANTHROPIC_VERSION),
        Api::OpenAi if !cfg.key.is_empty() => r.set("Authorization", &format!("Bearer {}", cfg.key)),
        Api::OpenAi => r,
    }
}

fn send(cfg: &Config, req: ureq::Request, body: Option<Value>) -> Result<Value, String> {
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    match resp {
        Ok(r) => r.into_json::<Value>().map_err(|e| format!("The answer could not be read: {e}")),
        Err(ureq::Error::Status(code, r)) => Err(status_message(code, &r.into_string().unwrap_or_default())),
        Err(ureq::Error::Transport(t)) => Err(transport_message(cfg, &t.to_string())),
    }
}

/// The error a server gave, in a sentence.
pub fn status_message(code: u16, body: &str) -> String {
    let v: Option<Value> = serde_json::from_str(body).ok();
    let msg = v
        .as_ref()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or_else(|| v["error"].as_str())
                .or_else(|| v["message"].as_str())
                .or_else(|| v["detail"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.trim().chars().take(300).collect());
    match code {
        401 | 403 => format!("The server did not accept the API key ({code}): {msg}"),
        404 => format!("Not found ({code}): {msg}. Check the address (it usually ends in /v1) and the model's name."),
        429 => format!("Too many requests, or no credit left ({code}): {msg}"),
        _ => format!("The server answered with error {code}: {msg}"),
    }
}

fn transport_message(cfg: &Config, detail: &str) -> String {
    let lower = detail.to_lowercase();
    if lower.contains("refused") || lower.contains("10061") {
        format!("Nothing answers at {}. Is the server (Ollama, LM Studio …) running?", cfg.base_url)
    } else if lower.contains("timed out") || lower.contains("timeout") {
        format!("{} did not answer in time.", cfg.base_url)
    } else if lower.contains("dns") || lower.contains("resolve") || lower.contains("lookup") {
        format!("The name in {} could not be found.", cfg.base_url)
    } else {
        format!("{} cannot be reached: {detail}", cfg.base_url)
    }
}

/// Whether an error says the model cannot use tools (many small local
/// models cannot); the conversation then goes on without them.
pub fn tools_unsupported(error: &str) -> bool {
    let e = error.to_lowercase();
    e.contains("does not support tools") || (e.contains("tool") && (e.contains("not support") || e.contains("unsupported")))
}

/// The models the server offers, sorted.
pub fn list_models(cfg: &Config) -> Result<Vec<String>, String> {
    let agent = http()?;
    let v = send(cfg, request(&agent, cfg, "GET", "models"), None)?;
    let mut names: Vec<String> = v["data"]
        .as_array()
        .or_else(|| v["models"].as_array())
        .map(|a| a.iter().filter_map(|m| m["id"].as_str().or_else(|| m["name"].as_str()).map(str::to_string)).collect())
        .unwrap_or_default();
    names.sort();
    names.dedup();
    Ok(names)
}

/// Asks the model for its next turn.
pub fn chat(cfg: &Config, system: &str, history: &[Turn], tools: &[ToolSpec]) -> Result<Turn, String> {
    let agent = http()?;
    match cfg.api {
        Api::OpenAi => {
            let mut body = json!({ "model": cfg.model, "messages": openai_messages(system, history), "stream": false });
            if !tools.is_empty() {
                body["tools"] = Value::Array(tools.iter().map(openai_tool).collect());
            }
            let v = send(cfg, request(&agent, cfg, "POST", "chat/completions"), Some(body))?;
            parse_openai(&v)
        }
        Api::Anthropic => {
            let mut body = json!({
                "model": cfg.model,
                "max_tokens": ANTHROPIC_MAX_TOKENS,
                "system": system,
                "messages": anthropic_messages(history),
            });
            if !tools.is_empty() {
                body["tools"] = Value::Array(tools.iter().map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.schema})).collect());
            }
            let v = send(cfg, request(&agent, cfg, "POST", "messages"), Some(body))?;
            parse_anthropic(&v)
        }
    }
}

// ----- OpenAI chat completions ------------------------------------------------------

fn openai_tool(t: &ToolSpec) -> Value {
    json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.schema}})
}

pub fn openai_messages(system: &str, history: &[Turn]) -> Vec<Value> {
    let mut out = vec![json!({"role": "system", "content": system})];
    for turn in history {
        out.push(match turn {
            Turn::User(text) => json!({"role": "user", "content": text}),
            Turn::Assistant { text, calls } => {
                let mut m = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) }});
                if !calls.is_empty() {
                    m["tool_calls"] = Value::Array(
                        calls
                            .iter()
                            .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.arguments.to_string()}}))
                            .collect(),
                    );
                }
                m
            }
            Turn::Tool { call_id, output, .. } => json!({"role": "tool", "tool_call_id": call_id, "content": output}),
        });
    }
    out
}

pub fn parse_openai(v: &Value) -> Result<Turn, String> {
    let msg = &v["choices"][0]["message"];
    if msg.is_null() {
        return Err("The server gave no answer.".into());
    }
    let text = strip_thinking(msg["content"].as_str().unwrap_or_default());
    let calls = msg["tool_calls"]
        .as_array()
        .map(|a| {
            a.iter()
                .enumerate()
                .map(|(i, c)| {
                    let f = &c["function"];
                    // arguments come as a JSON string; a few servers send the object
                    let arguments = match &f["arguments"] {
                        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                        Value::Null => json!({}),
                        other => other.clone(),
                    };
                    ToolCall {
                        id: c["id"].as_str().filter(|s| !s.is_empty()).map_or_else(|| format!("call_{i}"), str::to_string),
                        name: f["name"].as_str().unwrap_or_default().to_string(),
                        arguments,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Turn::Assistant { text, calls })
}

/// Reasoning models (DeepSeek R1, Qwen 3 …) put their thinking in
/// <think> … </think> before the answer: only the answer is kept.
fn strip_thinking(text: &str) -> String {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix("<think>") {
        if let Some(end) = rest.find("</think>") {
            return rest[end + "</think>".len()..].trim().to_string();
        }
    }
    text.trim().to_string()
}

// ----- Anthropic messages ----------------------------------------------------------

pub fn anthropic_messages(history: &[Turn]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    // one message per role in a row: tool results (and a question after
    // them) go into the same user message
    let mut push = |role: &str, blocks: Vec<Value>| {
        if let Some(last) = out.last_mut() {
            if last["role"] == role {
                if let Some(content) = last["content"].as_array_mut() {
                    content.extend(blocks);
                    return;
                }
            }
        }
        out.push(json!({"role": role, "content": blocks}));
    };
    for turn in history {
        match turn {
            Turn::User(text) => push("user", vec![json!({"type": "text", "text": text})]),
            Turn::Assistant { text, calls } => {
                let mut blocks = Vec::new();
                if !text.is_empty() {
                    blocks.push(json!({"type": "text", "text": text}));
                }
                for c in calls {
                    blocks.push(json!({"type": "tool_use", "id": c.id, "name": c.name, "input": c.arguments}));
                }
                if blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": "…"}));
                }
                push("assistant", blocks);
            }
            Turn::Tool { call_id, output, is_error, .. } => {
                push("user", vec![json!({"type": "tool_result", "tool_use_id": call_id, "content": output, "is_error": is_error})]);
            }
        }
    }
    out
}

pub fn parse_anthropic(v: &Value) -> Result<Turn, String> {
    let Some(blocks) = v["content"].as_array() else {
        return Err("The server gave no answer.".into());
    };
    let mut text = String::new();
    let mut calls = Vec::new();
    for b in blocks {
        match b["type"].as_str() {
            Some("text") => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(b["text"].as_str().unwrap_or_default());
            }
            Some("tool_use") => calls.push(ToolCall {
                id: b["id"].as_str().unwrap_or_default().to_string(),
                name: b["name"].as_str().unwrap_or_default().to_string(),
                arguments: b["input"].clone(),
            }),
            _ => {}
        }
    }
    Ok(Turn::Assistant { text: text.trim().to_string(), calls })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history() -> Vec<Turn> {
        vec![
            Turn::User("How full is the disk on web-1?".into()),
            Turn::Assistant {
                text: String::new(),
                calls: vec![ToolCall { id: "c1".into(), name: "run_command".into(), arguments: json!({"host": "web-1", "command": "df -h /"}) }],
            },
            Turn::Tool { call_id: "c1".into(), name: "run_command".into(), output: "exit status: 0\n/dev/sda1 40G 31G 9G 78% /".into(), is_error: false },
            Turn::Assistant { text: "78 % used.".into(), calls: vec![] },
            Turn::User("Thanks".into()),
        ]
    }

    #[test]
    fn openai_format_both_ways() {
        let m = openai_messages("be brief", &history());
        assert_eq!(m[0], json!({"role": "system", "content": "be brief"}));
        assert_eq!(m[2]["content"], Value::Null);
        assert_eq!(m[2]["tool_calls"][0]["function"]["name"], "run_command");
        // arguments go as a JSON string
        let args: Value = serde_json::from_str(m[2]["tool_calls"][0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args["command"], "df -h /");
        assert_eq!(m[3], json!({"role": "tool", "tool_call_id": "c1", "content": "exit status: 0\n/dev/sda1 40G 31G 9G 78% /"}));
        assert_eq!(m.len(), 6);

        let answer = json!({"choices": [{"message": {"role": "assistant", "content": "<think>hmm</think>\nLet me look.", "tool_calls": [
            {"id": "x", "type": "function", "function": {"name": "list_hosts", "arguments": "{\"query\":\"web\"}"}},
            {"type": "function", "function": {"name": "run_command", "arguments": {"host": "a", "command": "uptime"}}}
        ]}}]});
        let Turn::Assistant { text, calls } = parse_openai(&answer).unwrap() else { panic!() };
        assert_eq!(text, "Let me look.");
        assert_eq!(calls[0], ToolCall { id: "x".into(), name: "list_hosts".into(), arguments: json!({"query": "web"}) });
        // no id, arguments as an object (some local servers)
        assert_eq!(calls[1].id, "call_1");
        assert_eq!(calls[1].arguments["command"], "uptime");
        assert!(parse_openai(&json!({"error": "x"})).is_err());
    }

    #[test]
    fn anthropic_format_both_ways() {
        let m = anthropic_messages(&history());
        // user, assistant (tool use), user (tool result + nothing), assistant, user
        assert_eq!(m.len(), 5);
        assert_eq!(m[1]["content"][0]["type"], "tool_use");
        assert_eq!(m[1]["content"][0]["input"]["host"], "web-1");
        assert_eq!(m[2]["role"], "user");
        assert_eq!(m[2]["content"][0]["type"], "tool_result");
        assert_eq!(m[2]["content"][0]["tool_use_id"], "c1");
        // a question right after tool results joins their message
        let mut h = history();
        h.truncate(3);
        h.push(Turn::User("and /var?".into()));
        let m = anthropic_messages(&h);
        assert_eq!(m.len(), 3);
        assert_eq!(m[2]["content"].as_array().unwrap().len(), 2);

        let answer = json!({"content": [
            {"type": "text", "text": "Checking."},
            {"type": "tool_use", "id": "tu1", "name": "run_command", "input": {"host": "web-1", "command": "df -h /var"}}
        ], "stop_reason": "tool_use"});
        let Turn::Assistant { text, calls } = parse_anthropic(&answer).unwrap() else { panic!() };
        assert_eq!(text, "Checking.");
        assert_eq!(calls[0].id, "tu1");
        assert_eq!(calls[0].arguments["command"], "df -h /var");
    }

    #[test]
    fn errors_in_plain_words() {
        assert!(status_message(401, r#"{"error":{"message":"invalid x-api-key"}}"#).contains("did not accept the API key"));
        assert!(status_message(404, r#"{"error":"model 'llama9' not found"}"#).contains("model 'llama9' not found"));
        assert!(tools_unsupported("The server answered with error 400: registry.ollama.ai/library/gemma2:2b does not support tools"));
        assert!(!tools_unsupported("Not found (404)"));
        let cfg = Config { base_url: "http://localhost:11434/v1".into(), ..Default::default() };
        assert!(transport_message(&cfg, "Connection Failed: Connect error: connection refused").contains("Is the server"));
    }

    #[test]
    fn talks_to_an_openai_compatible_server() {
        let (port, seen) = fake::serve(vec![
            r#"{"object":"list","data":[{"id":"qwen2.5:7b"},{"id":"llama3.1"}]}"#.into(),
            r#"{"choices":[{"message":{"role":"assistant","content":"Hello!"}}]}"#.into(),
        ]);
        let cfg = Config { api: Api::OpenAi, base_url: format!("http://127.0.0.1:{port}/v1"), model: "llama3.1".into(), key: "sk-test".into() };
        assert_eq!(list_models(&cfg).unwrap(), vec!["llama3.1".to_string(), "qwen2.5:7b".to_string()]);
        let turn = chat(&cfg, "be brief", &[Turn::User("Hi".into())], &crate::agent::tool_specs(&crate::settings::Settings::default())).unwrap();
        assert_eq!(turn, Turn::Assistant { text: "Hello!".into(), calls: vec![] });
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "GET /v1/models HTTP/1.1");
        assert_eq!(seen[1].0, "POST /v1/chat/completions HTTP/1.1");
        assert_eq!(seen[1].1, "Authorization: Bearer sk-test");
        let sent: Value = serde_json::from_str(&seen[1].2).unwrap();
        assert_eq!(sent["model"], "llama3.1");
        assert_eq!(sent["messages"][1]["content"], "Hi");
        assert!(sent["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "run_command"));
    }
}

/// A tiny HTTP server for tests: it gives the prepared answers in turn and
/// keeps each request's first line, authorization header and body.
#[cfg(test)]
pub mod fake {
    pub type Seen = std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>>;

    pub fn serve(answers: Vec<String>) -> (u16, Seen) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Seen = Default::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for (stream, answer) in listener.incoming().zip(answers) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let (mut len, mut auth) = (0usize, String::new());
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    let lower = h.to_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    if lower.starts_with("authorization:") {
                        auth = h.trim().to_string();
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                log.lock().unwrap().push((first.trim().to_string(), auth, String::from_utf8(body).unwrap()));
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            }
        });
        (port, seen)
    }
}
