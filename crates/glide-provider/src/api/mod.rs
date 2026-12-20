//! OpenAI-compatible providers: OpenAI and OpenRouter on the user's API key, Ollama on this
//! Mac. There's no CLI running the agent here, so Glide runs the loop itself (`session.rs`):
//! stream a Chat Completion, run the tools it calls (Glide's MCP tools, `web_search`,
//! `web_fetch`; never a shell or files), send the results back, until the model answers.
//!
//! Requests go through `/usr/bin/curl` with the key on curl's stdin, never in its arguments
//! (`curl.rs`). Glide's MCP server and Ollama's model list are on this Mac: plain HTTP, no
//! process (`http.rs`).

mod chat;
mod curl;
mod http;
mod mcp;
mod session;
mod web;

#[cfg(test)]
mod tests;

use crate::{keys, Access, Health, McpEndpoint, ModelInfo, Provider, SessionSpec, Started};
use chat::Wire;
use curl::Failure;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The names of the tools Glide's MCP server offers (for a CLI that must name them up front).
pub(crate) fn mcp_tool_names(ep: &McpEndpoint) -> Result<Vec<String>, String> {
    mcp::Mcp::new(ep).connect().map(|(_, tools)| tools.into_iter().map(|t| t.name).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    OpenAi,
    OpenRouter,
    Ollama,
}

pub struct ApiProvider {
    kind: Kind,
}

pub fn openai() -> ApiProvider {
    ApiProvider { kind: Kind::OpenAi }
}
pub fn openrouter() -> ApiProvider {
    ApiProvider { kind: Kind::OpenRouter }
}
pub fn ollama() -> ApiProvider {
    ApiProvider { kind: Kind::Ollama }
}

/// What Glide suggests pulling: small (7 GB), takes pictures, calls tools. Best of those tried
/// on the simulated Mac (Dec 2026): qwen3-vl:8b-instruct never opened an app; gemma4:12b's
/// tool calls don't parse in Ollama 0.40.
const OLLAMA_SUGGESTED: &str = "nemotron-3.5-bolt:e4b";
/// Ollama loads models with a 4k context unless asked; Glide's prompt and tools alone are ~5k.
const OLLAMA_CONTEXT: u64 = 16_384;

impl ApiProvider {
    fn key(&self) -> Option<String> {
        let env = match self.kind {
            Kind::OpenAi => "OPENAI_API_KEY",
            Kind::OpenRouter => "OPENROUTER_API_KEY",
            Kind::Ollama => return None,
        };
        keys::get(self.id()).or_else(|| std::env::var(env).ok().filter(|k| !k.trim().is_empty()))
    }

    fn endpoint(&self, spec: &SessionSpec) -> Result<session::Endpoint, String> {
        let mut extra = Map::new();
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        let model = spec.model.as_str();
        let (url, wire, images, explain, warm): (String, Wire, (usize, usize), Explain, _) = match self.kind {
            Kind::OpenAi => {
                let key = self.key().ok_or_else(|| self.sign_in_hint())?;
                headers.push(("Authorization".into(), format!("Bearer {key}")));
                extra = key_api_extra(self.kind, model, spec.effort.as_deref(), spec.hard);
                ("https://api.openai.com/v1/chat/completions".into(), Wire::OpenAi, (4, 8), explain_openai, None)
            }
            Kind::OpenRouter => {
                let key = self.key().ok_or_else(|| self.sign_in_hint())?;
                headers.push(("Authorization".into(), format!("Bearer {key}")));
                headers.push(("HTTP-Referer".into(), "https://github.com/M0xoo/glide".into()));
                headers.push(("X-Title".into(), "Glide".into()));
                // Claude models think only when asked; asking makes them slower, not better at clicking.
                extra = key_api_extra(self.kind, model, spec.effort.as_deref(), spec.hard);
                ("https://openrouter.ai/api/v1/chat/completions".into(), Wire::OpenAi, (4, 8), explain_openrouter, None)
            }
            Kind::Ollama => {
                let base = ollama_base();
                extra.insert("options".into(), ollama_options());
                // Thinking first makes every step several times slower; Glide's steps are small.
                if !spec.hard && ollama_capabilities(model).iter().any(|c| c == "thinking") && std::env::var("GLIDE_OLLAMA_THINK").map_or(true, |v| v == "0") {
                    extra.insert("think".into(), json!(false));
                }
                extra.insert("keep_alive".into(), json!("30m"));
                let warm = Some(format!("{base}/api/chat"));
                // A small model's context fills fast: fewer pictures.
                (format!("{base}/api/chat"), Wire::Ollama, (2, 4), explain_ollama, warm)
            }
        };
        Ok(session::Endpoint { label: self.label(), url, wire, headers, extra, images, explain, warm })
    }
}

/// Request fields for OpenAI and OpenRouter: reasoning effort where the model takes it, and
/// prompt caching where it must be asked for.
fn key_api_extra(kind: Kind, model: &str, effort: Option<&str>, hard: bool) -> Map<String, Value> {
    let mut extra = Map::new();
    match kind {
        Kind::OpenAi => {
            if let (Some(e), true) = (effort, openai_reasons(model)) {
                extra.insert("reasoning_effort".into(), json!(e));
            }
        }
        Kind::OpenRouter => {
            // Claude models think only when asked; asking makes them slower, not better at clicking.
            if let (Some(e), true) = (effort, hard || !model.starts_with("anthropic/")) {
                extra.insert("reasoning".into(), json!({ "effort": e }));
            }
            // Claude models cache a prompt's start only when asked (OpenRouter's prompt caching
            // guide); top-level is "automatic": the breakpoint moves along with the conversation.
            if model.starts_with("anthropic/") {
                extra.insert("cache_control".into(), json!({ "type": "ephemeral" }));
            }
        }
        Kind::Ollama => {}
    }
    extra
}

type Explain = fn(&Failure, &str) -> (String, bool);

/// OpenAI models that take `reasoning_effort`.
fn openai_reasons(model: &str) -> bool {
    let gpt_reasons = model.starts_with("gpt-") && !model.starts_with("gpt-4") && !model.starts_with("gpt-3") && !model.contains("chat");
    gpt_reasons || model.starts_with("o1") || model.starts_with("o3") || model.starts_with("o4")
}

impl Provider for ApiProvider {
    fn id(&self) -> &'static str {
        match self.kind {
            Kind::OpenAi => "openai",
            Kind::OpenRouter => "openrouter",
            Kind::Ollama => "ollama",
        }
    }

    fn label(&self) -> &'static str {
        match self.kind {
            Kind::OpenAi => "OpenAI",
            Kind::OpenRouter => "OpenRouter",
            Kind::Ollama => "Ollama",
        }
    }

    fn access(&self) -> Access {
        match self.kind {
            Kind::OpenAi => Access::ApiKey { get_key_url: "https://platform.openai.com/api-keys" },
            Kind::OpenRouter => Access::ApiKey { get_key_url: "https://openrouter.ai/keys" },
            Kind::Ollama => Access::Local,
        }
    }

    fn models(&self) -> Vec<ModelInfo> {
        match self.kind {
            Kind::OpenAi => vec![
                // Checked against OpenRouter's public list (its openai/… ids are OpenAI's own), Dec 2026.
                ModelInfo::new("gpt-6-luna", "GPT-6 Luna", "fastest"),
                ModelInfo::new("gpt-6.2-sol", "GPT-6.2 Sol", "balanced"),
                ModelInfo::new("gpt-6.3-astra", "GPT-6.3 Astra", "smartest"),
            ],
            Kind::OpenRouter => vec![
                // All take tools and pictures (https://openrouter.ai/api/v1/models, Dec 2026).
                ModelInfo::new("anthropic/claude-haiku-5.5", "Claude Haiku 5.5", "fastest"),
                ModelInfo::new("openai/gpt-6-luna", "GPT-6 Luna", "fast"),
                ModelInfo::new("google/gemini-3.8-flash", "Gemini 3.8 Flash", "balanced"),
                ModelInfo::new("anthropic/claude-sonnet-5.5", "Claude Sonnet 5.5", "smartest"),
            ],
            Kind::Ollama => ollama_models(),
        }
    }

    fn default_model(&self) -> String {
        match self.kind {
            Kind::OpenAi => "gpt-6.2-sol".into(),
            Kind::OpenRouter => "anthropic/claude-haiku-5.5".into(),
            Kind::Ollama => ollama_models().into_iter().next().map_or_else(|| OLLAMA_SUGGESTED.to_string(), |m| m.id),
        }
    }

    fn accepts_any_model(&self) -> bool {
        matches!(self.kind, Kind::OpenRouter | Kind::Ollama)
    }

    fn efforts(&self) -> &'static [&'static str] {
        match self.kind {
            Kind::OpenAi | Kind::OpenRouter => &["low", "medium", "high"],
            Kind::Ollama => &[],
        }
    }

    fn health(&self) -> Health {
        match self.kind {
            Kind::OpenAi | Kind::OpenRouter => match self.key() {
                Some(_) => Health { installed: true, version: None, detail: format!("Runs on your {} API key.", self.label()) },
                None => Health { installed: false, version: None, detail: format!("Add your {} API key to use it.", self.label()) },
            },
            Kind::Ollama => ollama_health(),
        }
    }

    fn sign_in_hint(&self) -> String {
        match self.kind {
            Kind::OpenAi => "Add a working OpenAI API key in Glide's settings (Models…). Get one at https://platform.openai.com/api-keys.".into(),
            Kind::OpenRouter => "Add a working OpenRouter API key in Glide's settings (Models…). Get one at https://openrouter.ai/keys.".into(),
            Kind::Ollama => format!("Start Ollama (`ollama serve`, or open the Ollama app) and pull a model (`ollama pull {OLLAMA_SUGGESTED}`), then try again."),
        }
    }

    fn is_sign_in_problem(&self, error: &str) -> bool {
        let e = error.to_lowercase();
        match self.kind {
            Kind::Ollama => ["isn't running", "isn't installed", "ollama pull"].iter().any(|k| e.contains(k)),
            _ => {
                ["refused the api key", "no api key", "invalid api key", "incorrect api key", "unauthorized", "no auth credentials"].iter().any(|k| e.contains(k))
            }
        }
    }

    fn tool_note(&self, tool: &str) -> Option<&'static str> {
        match tool {
            web::SEARCH => Some("Searching the web"),
            web::FETCH => Some("Reading a web page"),
            _ => None,
        }
    }

    fn accepts_model(&self, id: &str) -> bool {
        self.fits(id)
    }

    fn start(&self, mut spec: SessionSpec) -> Result<Started, String> {
        spec.model = self.usable_model(&spec.model);
        let ep = self.endpoint(&spec)?;
        session::start(ep, spec)
    }
}

impl ApiProvider {
    /// A name that can't be this provider's (Claude's "sonnet", still in settings after a switch)
    /// becomes the default. OpenRouter ids are `vendor/model`; Ollama runs only what's pulled.
    fn usable_model(&self, wanted: &str) -> String {
        if self.fits(wanted) && !wanted.trim().is_empty() {
            wanted.to_string()
        } else {
            self.default_model()
        }
    }

    fn fits(&self, wanted: &str) -> bool {
        match self.kind {
            // OpenAI's own families: "gpt-…" and the o-series ("o3", "o4-mini"); never "opus".
            Kind::OpenAi => self.models().iter().any(|m| m.id == wanted) || wanted.starts_with("gpt-") || (wanted.starts_with('o') && wanted[1..].starts_with(|c: char| c.is_ascii_digit())),
            Kind::OpenRouter => wanted.contains('/'),
            Kind::Ollama => {
                let pulled = ollama_models();
                let base = |m: &str| m.strip_suffix(":latest").unwrap_or(m).to_string();
                // Ollama down: nothing to check against; the request will say what's wrong.
                pulled.is_empty() || pulled.iter().any(|m| base(&m.id) == base(wanted))
            }
        }
    }
}

/// The API's own words from an error body, or the start of the body.
fn api_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| chat::error_message(&v))
        .unwrap_or_else(|| body.trim().chars().take(300).collect())
}

fn explain_key_api(label: &str, f: &Failure) -> (String, bool) {
    let (code, body) = match f {
        Failure::Status(code, body) => (*code, body),
        Failure::Transport(e) => return (format!("Couldn't reach {label}: {e}"), false),
    };
    let msg = api_message(body);
    let low = body.to_lowercase();
    // Only a 401, or a body that says so, means the key itself is wrong (a 403 is a refusal:
    // a region, a model the account can't use).
    let bad_key = code == 401 || ["invalid api key", "incorrect api key", "invalid_api_key", "invalid x-api-key"].iter().any(|k| low.contains(k));
    let no_credit = code == 402 || ["insufficient_quota", "exceeded your current quota", "insufficient credits", "out of credits", "billing"].iter().any(|k| low.contains(k));
    match code {
        _ if bad_key => (format!("{label} refused the API key: {msg}"), false),
        // Waiting won't help: the account needs money.
        _ if no_credit => (format!("{label}: the account is out of credit. {msg}"), false),
        403 => (format!("{label} refused the request (403): {msg}"), false),
        408 | 429 | 500 | 502 | 503 | 504 | 529 => (format!("{label} is busy ({code}): {msg}"), true),
        // An error in the stream (OpenRouter: "Provider returned error"): worth another go if
        // nothing came yet (the caller checks).
        0 => (format!("{label}: {msg}"), true),
        _ => (format!("{label} answered {code}: {msg}"), false),
    }
}

fn explain_openai(f: &Failure, _model: &str) -> (String, bool) {
    explain_key_api("OpenAI", f)
}

fn explain_openrouter(f: &Failure, _model: &str) -> (String, bool) {
    explain_key_api("OpenRouter", f)
}

fn explain_ollama(f: &Failure, model: &str) -> (String, bool) {
    match f {
        Failure::Status(404, _) => (format!("Ollama doesn't have {model}. Pull it: `ollama pull {model}`."), false),
        Failure::Status(code, body) => {
            let msg = api_message(body);
            if msg.contains("invalid arguments in call to tool") || msg.contains("tool call parsing") {
                (format!("The model {} ({msg}).", session::BAD_TOOL_CALL), true)
            } else if msg.contains("not found") && msg.contains("model") {
                (format!("Ollama doesn't have {model}. Pull it: `ollama pull {model}`."), false)
            } else {
                (format!("Ollama answered {code}: {msg}"), *code == 503 || *code == 0)
            }
        }
        Failure::Transport(e) if e.contains("connect") || e.contains("Connection refused") => {
            ("Ollama isn't running. Start it with `ollama serve` (or open the Ollama app).".into(), false)
        }
        Failure::Transport(e) => (format!("Couldn't reach Ollama: {e}"), false),
    }
}

/// `OLLAMA_HOST` as Ollama reads it (`host`, `host:port`, `http://host:port`), else the default.
fn ollama_base() -> String {
    base_from(std::env::var("OLLAMA_HOST").ok().as_deref())
}

fn base_from(host: Option<&str>) -> String {
    let h = host.map(str::trim).filter(|h| !h.is_empty()).unwrap_or("127.0.0.1:11434").trim_end_matches('/');
    let (scheme, rest) = h.split_once("://").unwrap_or(("http", h));
    let rest = rest.replace("0.0.0.0", "127.0.0.1");
    let has_port = rest.rsplit_once(':').is_some_and(|(_, p)| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty()) && !rest.ends_with(']');
    let port = if has_port { "" } else { ":11434" };
    format!("{scheme}://{rest}{port}")
}

/// Context size, and `GLIDE_OLLAMA_OPTIONS` (JSON: sampling and such) on top. The model's own
/// sampling stays: Qwen's recommended values didn't help on the simulated Mac.
fn ollama_options() -> Value {
    let mut o = json!({ "num_ctx": ollama_context() });
    if let Some(Value::Object(extra)) = std::env::var("GLIDE_OLLAMA_OPTIONS").ok().and_then(|v| serde_json::from_str(&v).ok()) {
        for (k, v) in extra {
            o[k] = v;
        }
    }
    o
}

fn ollama_context() -> u64 {
    std::env::var("GLIDE_OLLAMA_CONTEXT").ok().and_then(|v| v.parse().ok()).filter(|&n| n >= 2048).unwrap_or(OLLAMA_CONTEXT)
}

fn ollama_get(path: &str, connect_ms: u64, read_ms: u64) -> Option<Value> {
    ollama_get_from(&ollama_base(), path, connect_ms, read_ms)
}

fn ollama_get_from(base: &str, path: &str, connect_ms: u64, read_ms: u64) -> Option<Value> {
    let r = http::request("GET", &format!("{base}{path}"), &[], None, Duration::from_millis(connect_ms), Some(Duration::from_millis(read_ms)), None).ok()?;
    (r.status == 200).then(|| serde_json::from_slice(&r.body).ok()).flatten()
}

/// How long Ollama's answers about its models are reused: they're on the way from a request
/// to the app on screen, yet the Models sheet should see a model pulled a moment ago.
const OLLAMA_CACHE: Duration = Duration::from_secs(10);

/// Pulled models, the ones that can drive Glide (tools and pictures) first.
fn ollama_models() -> Vec<ModelInfo> {
    static CACHE: Mutex<Option<(Instant, String, Vec<ModelInfo>)>> = Mutex::new(None);
    let base = ollama_base();
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, b, models)) = cache.as_ref() {
        if at.elapsed() < OLLAMA_CACHE && *b == base {
            return models.clone();
        }
    }
    let models = ollama_models_now();
    // A server that's down isn't remembered: it may be up in a second.
    *cache = (!models.is_empty()).then(|| (Instant::now(), base, models.clone()));
    models
}

fn ollama_models_now() -> Vec<ModelInfo> {
    let Some(tags) = ollama_get("/api/tags", 300, 1000) else { return Vec::new() };
    let mut ranked: Vec<(u8, ModelInfo)> = tags["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["name"].as_str()?.to_string();
            let caps = ollama_capabilities(&id);
            let has = |c: &str| caps.iter().any(|x| x == c);
            if !caps.is_empty() && !has("completion") {
                return None; // Embedding models.
            }
            let size = m["details"]["parameter_size"].as_str().unwrap_or_default();
            let (rank, note) = match (has("tools"), has("vision")) {
                (true, true) => (0, format!("{size} · local").trim_start_matches(" · ").to_string()),
                (true, false) => (1, "no pictures".to_string()),
                _ => (2, "can't use tools".to_string()),
            };
            Some((rank, ModelInfo { label: id.clone(), id, note }))
        })
        .collect();
    // Stable: within a rank, the suggested model leads, then the server's order (newest first).
    ranked.sort_by_key(|(rank, m)| (*rank, m.id != OLLAMA_SUGGESTED));
    ranked.into_iter().map(|(_, m)| m).collect()
}

fn ollama_capabilities(model: &str) -> Vec<String> {
    type Seen = HashMap<String, (Instant, Vec<String>)>;
    static CACHE: Mutex<Option<Seen>> = Mutex::new(None);
    let key = format!("{} {model}", ollama_base());
    if let Some((at, caps)) = CACHE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).get(&key) {
        if at.elapsed() < OLLAMA_CACHE * 6 {
            return caps.clone();
        }
    }
    let caps = ollama_capabilities_now(model);
    if !caps.is_empty() {
        CACHE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, (Instant::now(), caps.clone()));
    }
    caps
}

fn ollama_capabilities_now(model: &str) -> Vec<String> {
    let body = json!({ "model": model }).to_string();
    http::request("POST", &format!("{}/api/show", ollama_base()), &[("Content-Type", "application/json")], Some(body.as_bytes()), Duration::from_millis(300), Some(Duration::from_millis(1500)), None)
        .ok()
        .and_then(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .and_then(|v| v["capabilities"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect()))
        .unwrap_or_default()
}

fn ollama_installed() -> bool {
    ["/opt/homebrew/bin/ollama", "/usr/local/bin/ollama", "/Applications/Ollama.app"].iter().any(|p| std::path::Path::new(p).exists())
}

fn ollama_health() -> Health {
    ollama_health_at(&ollama_base())
}

/// Three cases, told apart by `installed` and `version`:
/// - no answer: `installed: false, version: None`, detail says start (or install) Ollama;
/// - answers, no models: `installed: false, version: Some(_)`, detail says pull one;
/// - answers with models: `installed: true, version: Some(_)`.
fn ollama_health_at(base: &str) -> Health {
    let Some(version) = ollama_get_from(base, "/api/version", 300, 300) else {
        let detail = if ollama_installed() {
            "Ollama isn't running. Start it with `ollama serve` (or open the Ollama app).".to_string()
        } else {
            format!("Ollama isn't installed. Install it with `brew install ollama`, start it with `ollama serve`, then `ollama pull {OLLAMA_SUGGESTED}`.")
        };
        return Health { installed: false, version: None, detail };
    };
    // Running even if it reports no version: `version` stays `Some` so the sheet can tell.
    let version = Some(version["version"].as_str().unwrap_or("unknown").to_string());
    let count = ollama_get_from(base, "/api/tags", 300, 1000).and_then(|t| t["models"].as_array().map(Vec::len)).unwrap_or(0);
    if count == 0 {
        return Health { installed: false, version, detail: format!("Ollama is running but has no models. Pull one in Terminal: `ollama pull {OLLAMA_SUGGESTED}`.") };
    }
    Health { installed: true, version, detail: format!("Runs on this Mac: {count} model{} pulled.", if count == 1 { "" } else { "s" }) }
}
