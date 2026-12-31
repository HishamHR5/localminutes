//! The summary engine: `llama-server` (llama.cpp) as a helper process.
//!
//! The app starts the helper when it needs a model and stops it after some
//! idle minutes. The helper listens only on 127.0.0.1, on a free port, and
//! answers only requests with a random key, so other programs cannot use it.
//! It has no TLS and gets `--offline`: it cannot download anything.
//! Each URL also passes `ensure_local_url` (constraint 1), ureq has no TLS
//! support compiled in, and proxies from the environment are turned off.
//!
//! There are two helpers at most: one for the summary model (summaries and
//! Ask) and one for the small search model.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use lm_core::net::ensure_local_url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::models;

/// Overrides the path of the helper (tests and development).
pub const ENGINE_ENV: &str = "LOCALMINUTES_LLAMA_SERVER";
/// A helper without work stops after this time and frees its memory.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// Longest time to load a model. The first start also prepares the GPU code.
const LOAD_TIMEOUT: Duration = Duration::from_secs(180);
/// Context of the search model (its own maximum).
const SEARCH_CTX: u32 = 2_048;
/// Context when the caller does not set one.
const DEFAULT_CTX: u32 = 8_192;

/// Runs the helper, and stops it when the app closes the pipe or ends (also
/// after a crash: then macOS closes the pipe). `$0` is the helper.
const GUARD: &str = r#""$0" "$@" </dev/null >&2 & p=$!; exec 2>/dev/null; read -r _; kill "$p"; (sleep 5; kill -9 "$p") & k=$!; wait "$p"; kill "$k""#;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

impl Message {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        Self { role: role.into(), content: content.into(), tool_calls: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

#[derive(Debug, Clone, Default)]
pub struct ChatOptions {
    pub temperature: Option<f32>,
    /// Context (tokens) that the call needs.
    pub num_ctx: Option<u32>,
    /// JSON schema for structured output.
    pub format: Option<Value>,
    /// Tool definitions (OpenAI function format).
    pub tools: Vec<Value>,
    /// Stop the helper right after the call (frees its memory).
    pub unload_after: bool,
    /// For thinking models (for example qwen3): `Some(false)` turns the
    /// hidden reasoning off. `None` uses the model default.
    pub think: Option<bool>,
    /// Largest number of tokens in the answer. `None`: no limit.
    pub num_predict: Option<i32>,
}

/// The helper cannot run now. The caller can try again later.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct EngineUnavailable(String);

fn not_started(why: impl std::fmt::Display) -> anyhow::Error {
    EngineUnavailable(format!("The summary engine did not start: {why}")).into()
}

/// The model file is not on this Mac.
#[derive(Debug, thiserror::Error)]
#[error("The model {0} is not installed. Open Models and download it.")]
pub struct ModelNotInstalled(pub String);

/// True when the error (or its cause) means that the helper cannot run now.
pub fn is_unavailable(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<EngineUnavailable>())
}

/// True when the error (or its cause) means that the model is not installed.
pub fn is_not_installed(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<ModelNotInstalled>())
}

/// Finds `llama-server`: `$LOCALMINUTES_LLAMA_SERVER`, next to the running
/// executable, or the development build (`scripts/build-llama.sh`).
pub fn find_engine() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(ENGINE_ENV).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
        return Err(not_started(format!("{ENGINE_ENV} points to {}, which does not exist", p.display())));
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("llama-server")))
        && p.is_file()
    {
        return Ok(p);
    }
    let builds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/llama.cpp");
    let mut found: Vec<PathBuf> = std::fs::read_dir(builds)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("llama-server"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop().ok_or_else(|| {
        not_started("the helper llama-server is missing. Install the app again (developers: scripts/build-llama.sh)")
    })
}

// ---------------------------------------------------------------------------
// The helper process
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Chat,
    Search,
}

struct Server {
    guard: Child,
    base: Url,
    key: String,
    model: PathBuf,
    ctx: u32,
    last_used: Instant,
    log: Log,
}

/// The last lines of the helper, for error texts. They hold no meeting text.
#[derive(Clone, Default)]
struct Log {
    lines: Arc<Mutex<VecDeque<String>>>,
    ended: Arc<AtomicBool>,
}

impl Log {
    fn push(&self, line: String) {
        let mut l = lock(&self.lines);
        if l.len() >= 40 {
            l.pop_front();
        }
        l.push_back(line);
    }

    /// The last error line, without the time and level columns.
    fn problem(&self) -> String {
        let l = lock(&self.lines);
        if l.iter().any(|s| s.contains("model loading error") || s.contains("failed to load model")) {
            return "it cannot read the model file. There is not enough free memory, or the file is damaged. \
Close other apps and try again, or delete the model on the Models page and get it again"
                .into();
        }
        let error = l.iter().rev().find_map(|s| s.split_once(" E ").map(|(_, t)| t));
        error.or(l.back().map(String::as_str)).unwrap_or("it ended without a message").trim().to_string()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static CHAT: Mutex<Option<Server>> = Mutex::new(None);
static SEARCH: Mutex<Option<Server>> = Mutex::new(None);

impl Server {
    fn start(role: Role, model: &Path, ctx: u32) -> Result<Self> {
        let bin = find_engine()?;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let started = Instant::now();
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(GUARD).arg(&bin);
        // Port 0: macOS gives a free port. The helper prints it.
        cmd.args(["--host", "127.0.0.1", "--port", "0", "--offline", "--no-ui", "--no-slots", "--parallel", "1"]);
        // No copy of old prompts in memory.
        cmd.args(["--cache-ram", "0"]);
        cmd.arg("--ctx-size").arg(ctx.to_string()).arg("--model").arg(model);
        if role == Role::Search {
            let n = ctx.to_string();
            cmd.args(["--embeddings", "--pooling", "mean", "--batch-size", &n, "--ubatch-size", &n]);
        }
        // In the environment, not in the arguments: other users can see arguments.
        cmd.env("LLAMA_API_KEY", &key);
        let mut guard = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| not_started(format!("cannot run {}: {e}", bin.display())))?;

        let log = Log::default();
        let (tx, rx) = mpsc::channel();
        let stderr = guard.stderr.take().context("no output of the helper")?;
        let writer = log.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).split(b'\n').map_while(|l| l.ok()) {
                let line = String::from_utf8_lossy(&line).into_owned();
                if let Some(url) = listening_url(&line) {
                    let _ = tx.send(url);
                }
                writer.push(line);
            }
            writer.ended.store(true, Ordering::SeqCst);
        });

        let mut server = Self {
            guard,
            base: Url::parse("http://127.0.0.1/")?,
            key,
            model: model.to_path_buf(),
            ctx,
            last_used: Instant::now(),
            log,
        };
        match server.wait_until_ready(&rx) {
            Ok(()) => {
                let model = model.file_name().unwrap_or_default().to_string_lossy();
                tracing::info!(%model, ctx, ms = started.elapsed().as_millis() as u64, "summary engine started");
                Ok(server)
            }
            Err(e) => {
                server.stop();
                Err(e)
            }
        }
    }

    fn wait_until_ready(&mut self, address: &mpsc::Receiver<String>) -> Result<()> {
        let until = Instant::now() + LOAD_TIMEOUT;
        let url = address.recv_timeout(LOAD_TIMEOUT).map_err(|_| not_started(self.log.problem()))?;
        self.base = ensure_local_url(&url)?;
        let agent = agent(Duration::from_secs(5));
        let health = self.url("/health")?;
        loop {
            if self.log.ended.load(Ordering::SeqCst) {
                return Err(not_started(self.log.problem()));
            }
            if agent.get(&health).call().is_ok_and(|r| r.status().is_success()) {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(not_started("the model did not load in 3 minutes"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn url(&self, path: &str) -> Result<String> {
        let u = self.base.join(path)?;
        ensure_local_url(u.as_str())?;
        Ok(u.to_string())
    }

    /// Sends one request. A helper that ended gives [`EngineUnavailable`].
    fn request(&mut self, path: &str, body: Option<&Value>) -> Result<Value> {
        let url = self.url(path)?;
        let agent = agent(Duration::from_secs(60 * 30));
        let auth = format!("Bearer {}", self.key);
        let sent = match body {
            Some(b) => agent.post(&url).header("Authorization", &auth).send_json(b),
            None => agent.get(&url).header("Authorization", &auth).call(),
        };
        self.last_used = Instant::now();
        let mut resp = match sent {
            Ok(r) => r,
            Err(ureq::Error::Io(_) | ureq::Error::ConnectionFailed) => {
                tracing::warn!(last = %self.log.problem(), "summary engine stopped during the work");
                return Err(EngineUnavailable("The summary engine stopped during the work.".into()).into());
            }
            Err(e) => return Err(e.into()),
        };
        let status = resp.status();
        let v: Value =
            resp.body_mut().with_config().limit(200 << 20).read_json().context("invalid JSON from the summary engine")?;
        if !status.is_success() {
            bail!("summary engine: {}", v["error"]["message"].as_str().unwrap_or("error"));
        }
        Ok(v)
    }

    fn stop(&mut self) {
        // The guard sees the end of the pipe and stops the helper.
        drop(self.guard.stdin.take());
        let _ = self.guard.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// The address in the line `… listening on http://127.0.0.1:54321`.
fn listening_url(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("listening on ")?;
    let url = rest.split_whitespace().next()?;
    url.starts_with("http://").then(|| url.to_string())
}

/// Stops the helpers that have no work. Called when the app ends; a helper
/// that works now stops with the app (its guard sees the closed pipe).
pub fn stop_all() {
    for slot in [&CHAT, &SEARCH] {
        if let Ok(mut s) = slot.try_lock() {
            *s = None;
        }
    }
}

/// Stops the helper that uses this file (before the file is deleted).
fn stop_model(model: &Path) {
    for slot in [&CHAT, &SEARCH] {
        let mut s = lock(slot);
        if s.as_ref().is_some_and(|s| s.model == model) {
            *s = None;
        }
    }
}

fn start_idle_watch() {
    static WATCH: Once = Once::new();
    WATCH.call_once(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(15));
                for slot in [&CHAT, &SEARCH] {
                    if let Ok(mut s) = slot.try_lock()
                        && s.as_ref().is_some_and(|s| s.last_used.elapsed() >= IDLE)
                    {
                        *s = None;
                        tracing::info!("summary engine stopped: no work");
                    }
                }
            }
        });
    });
}

// ---------------------------------------------------------------------------
// The client
// ---------------------------------------------------------------------------

/// Runs the models of one models folder.
#[derive(Debug, Clone)]
pub struct Engine {
    models_dir: PathBuf,
}

impl Engine {
    pub fn new(models_dir: &Path) -> Self {
        Self { models_dir: models_dir.to_path_buf() }
    }

    /// Runs `work` with a helper that has this model and at least this
    /// context. Calls for the same helper wait for each other.
    fn with_server<T>(&self, role: Role, model: &str, ctx: u32, work: impl FnOnce(&mut Server) -> Result<T>) -> Result<T> {
        let path = models::installed_path(&self.models_dir, model).ok_or_else(|| ModelNotInstalled(model.trim().to_string()))?;
        start_idle_watch();
        let mut slot = lock(match role {
            Role::Chat => &CHAT,
            Role::Search => &SEARCH,
        });
        let usable = slot.as_ref().is_some_and(|s| s.model == path && s.ctx >= ctx && !s.log.ended.load(Ordering::SeqCst));
        if !usable {
            // First stop the old one: two large models do not fit in memory.
            *slot = None;
            *slot = Some(Server::start(role, &path, ctx)?);
        }
        let result = work(slot.as_mut().context("no helper")?);
        if result.as_ref().is_err_and(is_unavailable) {
            *slot = None;
        }
        result
    }

    /// Stops the helper that uses this model.
    pub fn release(&self, model: &str) {
        if let Some(p) = models::installed_path(&self.models_dir, model) {
            stop_model(&p);
        }
    }

    /// The longest context of a model.
    pub fn context_length(&self, model: &str) -> Result<Option<u32>> {
        if let Some(m) = models::summary_model(model) {
            return Ok(Some(m.context));
        }
        // A file of the user: the helper reads it from the file.
        let v = self.with_server(Role::Chat, model, 4_096, |s| s.request("/v1/models", None))?;
        Ok(v["data"][0]["meta"]["n_ctx_train"].as_u64().map(|n| n.min(u64::from(u32::MAX)) as u32))
    }

    /// One chat call.
    pub fn chat(&self, model: &str, messages: &[Message], opt: &ChatOptions) -> Result<Message> {
        let body = chat_body(messages, opt);
        let v = self.with_server(Role::Chat, model, opt.num_ctx.unwrap_or(DEFAULT_CTX), |s| {
            s.request("/v1/chat/completions", Some(&body))
        });
        if opt.unload_after {
            self.release(model);
        }
        parse_answer(&v?)
    }

    /// Text vectors for the search by meaning (length 1).
    pub fn embed(&self, model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        self.with_server(Role::Search, model, SEARCH_CTX, |s| embed_with(s, inputs))
    }
}

fn embed_with(s: &mut Server, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let v = match s.request("/v1/embeddings", Some(&json!({ "input": inputs }))) {
        Ok(v) => v,
        // A text is longer than the model can read: use its first part.
        Err(e) if format!("{e:#}").contains("too large") => {
            if let [text] = inputs {
                let half: String = text.chars().take(text.chars().count() / 2).collect();
                if half.is_empty() {
                    return Err(e);
                }
                return embed_with(s, &[half]);
            }
            return inputs.iter().map(|t| Ok(embed_with(s, std::slice::from_ref(t))?.remove(0))).collect();
        }
        Err(e) => return Err(e),
    };
    let mut rows: Vec<(u64, Vec<f32>)> = Vec::with_capacity(inputs.len());
    for d in v["data"].as_array().context("no embeddings")? {
        rows.push((d["index"].as_u64().unwrap_or(0), serde_json::from_value(d["embedding"].clone()).context("no embedding")?));
    }
    if rows.len() != inputs.len() {
        bail!("the summary engine returned {} embeddings for {} texts", rows.len(), inputs.len());
    }
    rows.sort_by_key(|r| r.0);
    Ok(rows.into_iter().map(|r| r.1).collect())
}

/// The request in the OpenAI format: a tool call has an ID and its arguments
/// are a string; the answer of a tool names the ID of its call.
fn chat_body(messages: &[Message], opt: &ChatOptions) -> Value {
    let mut waiting: VecDeque<String> = VecDeque::new();
    let list: Vec<Value> = messages
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut out = json!({ "role": m.role, "content": m.content });
            if !m.tool_calls.is_empty() {
                let calls: Vec<Value> = m
                    .tool_calls
                    .iter()
                    .enumerate()
                    .map(|(n, c)| {
                        let id = format!("call_{i}_{n}");
                        waiting.push_back(id.clone());
                        json!({ "id": id, "type": "function",
                                "function": { "name": c.name, "arguments": c.arguments.to_string() } })
                    })
                    .collect();
                out["tool_calls"] = json!(calls);
            }
            if m.role == "tool" {
                out["tool_call_id"] = json!(waiting.pop_front().unwrap_or_default());
            }
            out
        })
        .collect();
    let mut body = json!({ "messages": list, "stream": false });
    if let Some(t) = opt.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(n) = opt.num_predict {
        body["max_tokens"] = json!(n);
    }
    if let Some(f) = &opt.format {
        body["response_format"] = json!({ "type": "json_schema", "json_schema": { "name": "answer", "schema": f } });
    }
    if !opt.tools.is_empty() {
        body["tools"] = json!(opt.tools);
    }
    if let Some(t) = opt.think {
        body["chat_template_kwargs"] = json!({ "enable_thinking": t });
    }
    body
}

fn parse_answer(v: &Value) -> Result<Message> {
    let m = v["choices"][0]["message"].as_object().context("no message in the answer of the summary engine")?;
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().to_string();
    let tool_calls = m
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|c| {
            let args = c["function"]["arguments"].as_str().and_then(|s| serde_json::from_str(s).ok());
            ToolCall { name: text(c["function"].get("name")), arguments: args.unwrap_or_else(|| json!({})) }
        })
        .collect();
    Ok(Message { role: "assistant".into(), content: text(m.get("content")), tool_calls })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_body_has_the_optional_settings() {
        let opt = ChatOptions {
            num_predict: Some(4_096),
            think: Some(false),
            format: Some(json!({ "type": "object" })),
            ..Default::default()
        };
        let b = chat_body(&[Message::new("user", "hi")], &opt);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], json!(false));
        assert_eq!(b["max_tokens"], json!(4_096));
        assert_eq!(b["response_format"]["json_schema"]["schema"]["type"], json!("object"));
        // Not set: not sent (model defaults).
        let b = chat_body(&[], &ChatOptions::default());
        for key in ["chat_template_kwargs", "max_tokens", "response_format", "tools", "temperature"] {
            assert!(b.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn tool_answers_name_their_call() {
        let call = |n: &str| ToolCall { name: n.into(), arguments: json!({ "q": 1 }) };
        let mut asked = Message::new("assistant", "");
        asked.tool_calls = vec![call("a"), call("b")];
        let b = chat_body(&[asked, Message::new("tool", "1"), Message::new("tool", "2")], &ChatOptions::default());
        let m = &b["messages"];
        assert_eq!(m[0]["tool_calls"][0]["function"]["arguments"], json!("{\"q\":1}"));
        assert_eq!(m[1]["tool_call_id"], m[0]["tool_calls"][0]["id"]);
        assert_eq!(m[2]["tool_call_id"], m[0]["tool_calls"][1]["id"]);
        assert_ne!(m[1]["tool_call_id"], m[2]["tool_call_id"]);
    }

    #[test]
    fn answers_with_text_or_tools() {
        let v = json!({ "choices": [{ "message": { "role": "assistant", "content": null, "tool_calls": [
            { "id": "x", "type": "function", "function": { "name": "search_text", "arguments": "{\"query\":\"bug\"}" } },
            { "id": "y", "type": "function", "function": { "name": "bad", "arguments": "{" } } ] } }] });
        let m = parse_answer(&v).unwrap();
        assert_eq!(m.content, "");
        assert_eq!(m.tool_calls[0], ToolCall { name: "search_text".into(), arguments: json!({ "query": "bug" }) });
        assert_eq!(m.tool_calls[1].arguments, json!({}));
        assert!(parse_answer(&json!({ "error": "x" })).is_err());
    }

    #[test]
    fn reads_the_address_of_the_helper() {
        let line = "0.00.024.000 I srv  main: listening on http://127.0.0.1:54321";
        assert_eq!(listening_url(line).as_deref(), Some("http://127.0.0.1:54321"));
        assert_eq!(listening_url("loading model"), None);
        assert_eq!(listening_url("listening on unix:///tmp/x"), None);
    }

    #[test]
    fn a_damaged_model_file_has_a_clear_text() {
        let log = Log::default();
        assert_eq!(log.problem(), "it ended without a message");
        log.push("0.00.1 E srv  load: no memory".into());
        assert_eq!(log.problem(), "srv  load: no memory");
        log.push("0.00.2 E srv  server_run_i: exiting due to model loading error".into());
        assert!(log.problem().contains("Models page"));
    }

    #[test]
    fn a_missing_model_has_its_own_error() {
        let dir = std::env::temp_dir().join("lm-no-models-here");
        let e = Engine::new(&dir).chat("qwen3:8b", &[], &ChatOptions::default()).unwrap_err();
        assert!(is_not_installed(&e) && !is_unavailable(&e));
        assert!(e.to_string().contains("qwen3:8b"));
    }
}
