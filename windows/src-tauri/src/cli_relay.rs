// The chat on the user's own subscription (Settings → Chat → Your AI
// subscriptions, as on the Mac: CLIRelay.swift). With the switch on, the chat
// is answered by the provider's official terminal tool, signed in with the
// user's own account: Claude Code (claude_code.rs), Antigravity CLI or Gemini
// CLI, Codex CLI, Cursor CLI, GitHub Copilot CLI and the user's Hermes agent.
// Coucou reads no credential and makes no network call of its own.
//
// Each run is kept apart from the user's sessions and can only answer: plan,
// ask or read-only modes, no shell, no edits, no user hooks, MCP servers,
// extensions or plugins where the tool lets us turn them off, nothing saved to
// resume, in an empty folder of Coucou's. Web search for the chat only: a
// dropped file is read with no web at all (a file written to steer the model
// could otherwise send what it reads to a website). Claude Code reads the file
// itself; the other tools get a text file's contents in the prompt. Hermes
// loads tools and approves shell commands on its own unless it is told not to,
// so it is always started with `--safe-mode` and an empty toolset (`-t ""`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::chat::{self, Chat, ChatContext, ChatReply, ModelInfo};
use crate::i18n::tf;
use crate::settings::Settings;
use crate::{claude_code, platform, secrets, settings};

/// How long a chat turn may take: it may search the web.
const CHAT_TIMEOUT: Duration = Duration::from_secs(180);
/// A dropped text file's contents go in the prompt up to this size.
const MAX_INLINE_TEXT: u64 = 200_000;

/// The Gemini CLI policy that keeps a run off the web while it reads a file.
const NO_WEB_POLICY: &str = "[[rule]]\ntoolName = [\"google_web_search\", \"web_fetch\"]\ndecision = \"deny\"\npriority = 900\ndenyMessage = \"No web while Coucou reads a file.\"\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cli {
    Claude,
    Antigravity,
    Gemini,
    Codex,
    Cursor,
    Copilot,
    Hermes,
}

impl Cli {
    pub fn name(self) -> &'static str {
        match self {
            Cli::Claude => "Claude Code",
            Cli::Antigravity => "Antigravity CLI",
            Cli::Gemini => "Gemini CLI",
            Cli::Codex => "Codex CLI",
            Cli::Cursor => "Cursor CLI",
            Cli::Copilot => "Copilot CLI",
            Cli::Hermes => "Hermes",
        }
    }

    /// Its executable names, the official one first.
    fn binaries(self) -> &'static [&'static str] {
        match self {
            Cli::Claude => &["claude"],
            Cli::Antigravity => &["agy"],
            Cli::Gemini => &["gemini"],
            Cli::Codex => &["codex"],
            Cli::Cursor => &["cursor-agent", "agent"],
            Cli::Copilot => &["copilot"],
            Cli::Hermes => &["hermes"],
        }
    }

    /// What to type once in a terminal to sign in.
    pub fn sign_in(self) -> &'static str {
        match self {
            Cli::Claude => "claude",
            Cli::Antigravity => "agy",
            Cli::Gemini => "gemini",
            Cli::Codex => "codex login",
            Cli::Cursor => "cursor-agent login",
            Cli::Copilot => "copilot",
            Cli::Hermes => "hermes setup",
        }
    }

    pub fn install_url(self) -> &'static str {
        match self {
            Cli::Claude => "https://code.claude.com/docs/en/setup",
            Cli::Antigravity => "https://antigravity.google/docs/cli",
            Cli::Gemini => "https://geminicli.com",
            Cli::Codex => "https://developers.openai.com/codex/cli",
            Cli::Cursor => "https://cursor.com/cli",
            Cli::Copilot => "https://docs.github.com/copilot/how-tos/copilot-cli",
            Cli::Hermes => "https://hermes-agent.nousresearch.com/docs",
        }
    }

    /// The tool, when it is installed.
    pub fn exe(self) -> Option<PathBuf> {
        self.binaries().iter().find_map(|name| platform::cli_candidates(name).into_iter().next())
    }
}

/// The providers listed under "Your AI subscriptions", in order.
pub const PROVIDERS: [&str; 6] = ["anthropic", "google", "openai", "cursor", "copilot", "hermes"];

/// The tools that answer for `provider`, the preferred one first. Empty: API only.
pub fn clis_for(provider: &str) -> &'static [Cli] {
    match provider {
        "anthropic" => &[Cli::Claude],
        "google" => &[Cli::Antigravity, Cli::Gemini],
        "openai" => &[Cli::Codex],
        "cursor" => &[Cli::Cursor],
        "copilot" => &[Cli::Copilot],
        "hermes" => &[Cli::Hermes],
        _ => &[],
    }
}

/// Cursor, Copilot and Hermes have no API here: they answer only through their tool.
pub fn subscription_only(provider: &str) -> bool {
    matches!(provider, "cursor" | "copilot" | "hermes")
}

fn key_for(provider: &str) -> Option<&'static str> {
    match provider {
        "anthropic" => Some(crate::claude::KEY),
        "google" => Some("google-api-key"),
        "openai" => Some("openai-api-key"),
        _ => None,
    }
}

/// The installed tool that answers for `provider`, if any.
pub fn installed(provider: &str) -> Option<(Cli, PathBuf)> {
    clis_for(provider).iter().find_map(|cli| cli.exe().map(|path| (*cli, path)))
}

/// Whether the chat with `provider` goes through the user's subscription.
pub fn uses_subscription(settings: &Settings, provider: &str) -> bool {
    if clis_for(provider).is_empty() {
        return false;
    }
    if let Some(on) = settings.chat_subscriptions.get(provider) {
        return *on;
    }
    // Never chosen: on when there is no key to use instead (what 0.5.5 did for
    // Claude), and for Cursor, Copilot and Hermes once their tool is installed.
    if subscription_only(provider) {
        return installed(provider).is_some();
    }
    key_for(provider).is_some_and(|key| !secrets::present(key))
}

/// One row of Settings → Chat → Your AI subscriptions.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub provider: &'static str,
    /// The tool that answers (or would, once installed).
    pub tool: &'static str,
    pub installed: bool,
    pub on: bool,
    pub sign_in: &'static str,
    pub install_url: &'static str,
    pub subscription_only: bool,
}

pub fn status(settings: &Settings) -> Vec<Status> {
    PROVIDERS
        .iter()
        .map(|provider| {
            let found = installed(provider).map(|(cli, _)| cli);
            let cli = found.unwrap_or(clis_for(provider)[0]);
            Status {
                provider,
                tool: cli.name(),
                installed: found.is_some(),
                on: uses_subscription(settings, provider),
                sign_in: cli.sign_in(),
                install_url: cli.install_url(),
                subscription_only: subscription_only(provider),
            }
        })
        .collect()
}

/// What Hermes is asked when the chat has no model saved for it yet.
pub const HERMES_DEFAULT_MODEL: &str = "anthropic:claude-opus-5-5";

/// The models offered in the picker: Claude Code's, Hermes's, else the tool's own choice.
pub fn models(provider: &str) -> Vec<ModelInfo> {
    if provider == "anthropic" {
        return claude_code::models();
    }
    if provider == "hermes" {
        return hermes_models();
    }
    let tool = installed(provider).map(|(cli, _)| cli).unwrap_or(clis_for(provider)[0]);
    vec![ModelInfo { id: String::new(), label: tf("The model chosen in {tool}", &[("tool", tool.name())]) }]
}

// ── Hermes' models ────────────────────────────────────────────────────────────
//
// Hermes names a model by its provider and its name; the id Coucou keeps is
// both, `provider:model`, cut at the first colon (a model's own name may hold
// more colons). Claude's three come from the user's Anthropic login in Hermes,
// and the OpenCode Go ones from `opencode models` when that tool is installed.

const HERMES_CLAUDE: [(&str, &str); 3] = [
    ("anthropic:claude-opus-5-5", "Claude Opus 5.5"),
    ("anthropic:claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("anthropic:claude-haiku-5-5", "Claude Haiku 5.5"),
];

/// What the picker shows when `opencode models` can't be asked.
const OPENCODE_GO_FALLBACK: [(&str, &str); 2] = [
    ("opencode-go:muse-spark-1.3-contributor", "Muse Spark 1.3 (OpenCode Go)"),
    ("opencode-go:claude-haiku-5-5", "Claude Haiku 5.5 (OpenCode Go)"),
];

/// How long `opencode models` may take before the fallback list is used.
const OPENCODE_TIMEOUT: Duration = Duration::from_secs(4);

/// The Go models once `opencode models` answered, kept for the life of the process.
static OPENCODE_GO: OnceLock<Vec<ModelInfo>> = OnceLock::new();

fn hermes_models() -> Vec<ModelInfo> {
    let mut out: Vec<ModelInfo> =
        HERMES_CLAUDE.iter().map(|(id, label)| ModelInfo { id: (*id).into(), label: (*label).into() }).collect();
    out.extend(opencode_go_models());
    out
}

fn opencode_go_models() -> Vec<ModelInfo> {
    if let Some(cached) = OPENCODE_GO.get() {
        return cached.clone();
    }
    let listed = platform::cli_candidates("opencode")
        .into_iter()
        .next()
        .and_then(|exe| run_with_timeout(&exe, &["models"], OPENCODE_TIMEOUT))
        .map(|text| opencode_go_from_lines(&text))
        .filter(|models| !models.is_empty());
    match listed {
        // A failed or empty call is not remembered: the tool may be installed or signed in later.
        Some(models) => OPENCODE_GO.get_or_init(|| models).clone(),
        None => OPENCODE_GO_FALLBACK.iter().map(|(id, label)| ModelInfo { id: (*id).into(), label: (*label).into() }).collect(),
    }
}

/// `opencode models` prints one `provider/model` per line: the Go plan's ones,
/// the muse-spark models first (what the user reaches for), the rest as listed.
fn opencode_go_from_lines(text: &str) -> Vec<ModelInfo> {
    let names: Vec<&str> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("opencode-go/"))
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
        .collect();
    let (mut first, rest): (Vec<&str>, Vec<&str>) = names.into_iter().partition(|name| name.starts_with("muse-spark"));
    // Newest first: 1.3 before 1.2, whatever order the tool lists them in.
    first.sort_unstable_by(|a, b| b.cmp(a));
    first
        .into_iter()
        .chain(rest)
        .map(|name| ModelInfo { id: format!("opencode-go:{name}"), label: format!("{} (OpenCode Go)", readable(name)) })
        .collect()
}

/// `claude-haiku-5-5` as "Claude Haiku 5.5": words capitalised, a run of bare
/// numbers read as one version. The `-contributor` tier of a model's id is not
/// part of its name.
fn readable(id: &str) -> String {
    let id = id.strip_suffix("-contributor").unwrap_or(id);
    let mut words: Vec<String> = Vec::new();
    let mut last_was_number = false;
    for part in id.split('-') {
        let number = !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
        if number && last_was_number {
            let previous = words.last_mut().expect("a number follows another");
            previous.push('.');
            previous.push_str(part);
        } else if matches!(part, "gpt" | "glm") {
            words.push(part.to_uppercase());
        } else {
            let mut chars = part.chars();
            words.push(chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default());
        }
        last_was_number = number;
    }
    words.join(" ")
}

/// Runs `exe args` and returns its stdout if it exits in time with success.
fn run_with_timeout(exe: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    platform::no_console(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    // The list is a few hundred bytes: the pipe never fills while we wait.
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    use std::io::Read;
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Provider and model of a Hermes model id, cut at the first colon. An id with
/// no colon (nothing saved, or a stale one) names neither: Hermes then uses its own.
fn hermes_model(id: &str) -> Option<(&str, &str)> {
    let (provider, model) = id.split_once(':')?;
    (!provider.is_empty() && !model.is_empty()).then_some((provider, model))
}

// ── One run ───────────────────────────────────────────────────────────────────

pub struct Request<'a> {
    /// None: the tool's own default model.
    pub model: Option<&'a str>,
    pub system: &'a str,
    pub prompt: &'a str,
    pub web: bool,
    pub no_web_policy: Option<&'a Path>,
}

/// The prompt as the tool receives it: the system prompt on top.
fn full_prompt(r: &Request<'_>) -> String {
    format!("<instructions>\n{}\n</instructions>\n\n{}", r.system, r.prompt)
}

/// The command line of one run (everything but Claude Code, see claude_code.rs).
/// `prompt_arg`: the prompt goes in the arguments; else on stdin (npm's `.cmd`
/// shims on Windows can't take a multi-line argument).
fn args(cli: Cli, r: &Request<'_>, prompt_arg: bool) -> Vec<OsString> {
    let model = r.model.filter(|m| !m.is_empty());
    let prompt = full_prompt(r);
    let mut out: Vec<String> = Vec::new();
    match cli {
        Cli::Claude => unreachable!("Claude Code runs through claude_code.rs"),
        Cli::Hermes => {
            // `--safe-mode` and the empty toolset keep Hermes from loading tools and
            // approving shell commands by itself: it only answers. The prompt is on stdin.
            out.extend(
                ["chat", "--query-file", "-", "--format", "stream-json", "--safe-mode", "-t", "", "--source", "tool"]
                    .map(String::from),
            );
            if let Some((provider, name)) = model.and_then(hermes_model) {
                out.extend(["--provider".into(), provider.to_string(), "-m".into(), name.to_string()]);
            }
        }
        Cli::Gemini => {
            // Plan mode: read-only tools and Google search, nothing that writes or runs.
            if prompt_arg {
                out.extend(["-p".into(), prompt]);
            }
            out.extend(
                ["--output-format", "json", "--approval-mode", "plan", "--skip-trust", "--extensions", "none",
                 "--allowed-mcp-server-names", "coucou-none"]
                    .map(String::from),
            );
            if let (false, Some(policy)) = (r.web, r.no_web_policy) {
                out.extend(["--policy".into(), policy.to_string_lossy().into_owned()]);
            }
        }
        Cli::Antigravity => {
            out.extend(["-p".into(), prompt]);
            out.extend(["--output-format", "json", "--mode", "plan", "--disable-slash-commands"].map(String::from));
        }
        Cli::Codex => {
            // Read-only sandbox and no shell at all; it searches only for the chat.
            if r.web {
                out.push("--search".into());
            }
            out.extend(
                ["exec", "--json", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config", "--ignore-rules",
                 "--sandbox", "read-only", "--color", "never"]
                    .map(String::from),
            );
            for feature in ["shell_tool", "unified_exec", "apps", "plugins", "hooks"] {
                out.extend(["--disable".into(), feature.into()]);
            }
        }
        Cli::Cursor => {
            // Print mode, ask mode: answers and reads, never edits or runs (no --force).
            out.push("-p".into());
            if prompt_arg {
                out.push(prompt);
            }
            out.extend(["--output-format", "json", "--mode", "ask", "--trust"].map(String::from));
        }
        Cli::Copilot => {
            if prompt_arg {
                out.extend(["-p".into(), prompt]);
            }
            out.extend(
                ["--silent", "--no-custom-instructions", "--disable-builtin-mcps", "--no-ask-user", "--no-auto-update",
                 "--no-color"]
                    .map(String::from),
            );
            if r.web {
                out.extend(["--available-tools", "web_fetch", "--allow-all-urls"].map(String::from));
            } else {
                out.extend(["--available-tools", "view"].map(String::from));
            }
        }
    }
    // Hermes took its model above, as `--provider` and `-m`.
    if let (Some(model), false) = (model, cli == Cli::Hermes) {
        out.extend(["--model".into(), model.to_string()]);
    }
    if cli == Cli::Codex {
        out.push("-".into());
    }
    out.into_iter().map(OsString::from).collect()
}

/// Whether the prompt goes in on stdin: Codex and Hermes always; Gemini, Cursor and
/// Copilot when they are npm's `.cmd` shims; Antigravity never.
fn prompt_on_stdin(cli: Cli, exe: &Path) -> bool {
    let shim = exe
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    match cli {
        Cli::Codex | Cli::Claude | Cli::Hermes => true,
        Cli::Antigravity => false,
        Cli::Gemini | Cli::Cursor | Cli::Copilot => shim,
    }
}

/// Runs the tool once and returns the text of its answer.
async fn ask(cli: Cli, exe: &Path, r: &Request<'_>) -> Result<String, String> {
    let workdir = settings::local_dir().join("relay");
    std::fs::create_dir_all(&workdir).map_err(|e| e.to_string())?;
    let stdin_prompt = prompt_on_stdin(cli, exe);

    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(args(cli, r, !stdin_prompt))
        .current_dir(&workdir)
        .env_remove("CLAUDECODE")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // An npm install is a node script: its own folder first on PATH so it finds its Node.
    if let Some(dir) = exe.parent() {
        let mut dirs = vec![dir.to_path_buf()];
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        if let Ok(joined) = std::env::join_paths(dirs) {
            cmd.env("PATH", joined);
        }
    }
    platform::no_console(cmd.as_std_mut());

    let mut child = cmd
        .spawn()
        .map_err(|e| tf("Could not start {tool}: {error}", &[("tool", cli.name()), ("error", &e.to_string())]))?;
    if let Some(mut stdin) = child.stdin.take() {
        if stdin_prompt {
            stdin.write_all(full_prompt(r).as_bytes()).await.map_err(|e| e.to_string())?;
        }
        drop(stdin);
    }
    let output = tokio::time::timeout(CHAT_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| tf("{tool} took too long to answer.", &[("tool", cli.name())]))?
        .map_err(|e| e.to_string())?;
    parse(cli, &output.stdout, &output.stderr, output.status.success())
}

// ── Output formats ────────────────────────────────────────────────────────────

/// The answer's text, or why there is none.
fn parse(cli: Cli, stdout: &[u8], stderr: &[u8], success: bool) -> Result<String, String> {
    let detail = last_line(stderr);
    let result = match cli {
        Cli::Claude | Cli::Cursor => parse_result_object(cli, stdout),
        Cli::Gemini | Cli::Antigravity => parse_response_object(cli, stdout, stderr),
        Cli::Codex => parse_codex_events(cli, stdout),
        Cli::Hermes => parse_hermes_result(stdout),
        Cli::Copilot => {
            let text = String::from_utf8_lossy(stdout).trim().to_string();
            if success && !text.is_empty() { Ok(text) } else { Err(Failure::NoAnswer) }
        }
    };
    match result {
        Ok(text) => Ok(text),
        Err(failure) => {
            let said = match &failure {
                Failure::Said(why) => why.clone(),
                Failure::NoAnswer => detail.clone(),
            };
            if needs_sign_in(&said) {
                return Err(tf(
                    "{tool} is not signed in. Sign in once in a terminal: {command}",
                    &[("tool", cli.name()), ("command", cli.sign_in())],
                ));
            }
            match failure {
                Failure::Said(why) => Err(why),
                Failure::NoAnswer if detail.is_empty() => Err(tf("{tool} gave no answer.", &[("tool", cli.name())])),
                Failure::NoAnswer => Err(format!("{} ({detail})", tf("{tool} gave no answer.", &[("tool", cli.name())]))),
            }
        }
    }
}

enum Failure {
    NoAnswer,
    Said(String),
}

/// Claude Code and Cursor: `{"result": …, "is_error": …}`.
fn parse_result_object(cli: Cli, stdout: &[u8]) -> Result<String, Failure> {
    let json = last_json_object(stdout).ok_or(Failure::NoAnswer)?;
    let text = json.get("result").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if json.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(Failure::Said(if text.is_empty() {
            tf("{tool} could not answer.", &[("tool", cli.name())])
        } else {
            text
        }));
    }
    if text.is_empty() { Err(Failure::NoAnswer) } else { Ok(text) }
}

/// `hermes chat --format stream-json`: one JSON event per line, the last of them
/// `{"type":"result","exit_code":0,"text":"…"}`. A non-zero exit code is a
/// failure, and its text says why.
fn parse_hermes_result(stdout: &[u8]) -> Result<String, Failure> {
    let text = String::from_utf8_lossy(stdout);
    let result = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find(|event| event["type"] == "result")
        .ok_or(Failure::NoAnswer)?;
    let said = result["text"].as_str().unwrap_or("").trim().to_string();
    if result["exit_code"].as_i64().unwrap_or(0) != 0 {
        return Err(if said.is_empty() { Failure::NoAnswer } else { Failure::Said(said) });
    }
    if said.is_empty() { Err(Failure::NoAnswer) } else { Ok(said) }
}

/// Gemini CLI and Antigravity CLI: `{"response": …, "error": {…}}`, the error on stderr too.
fn parse_response_object(_cli: Cli, stdout: &[u8], stderr: &[u8]) -> Result<String, Failure> {
    let out = last_json_object(stdout);
    if let Some(text) = out.as_ref().and_then(|j| j.get("response")).and_then(Value::as_str) {
        if !text.trim().is_empty() {
            return Ok(text.trim().to_string());
        }
    }
    for json in [out, last_json_object(stderr)].into_iter().flatten() {
        let error = &json["error"];
        let message = error["message"].as_str().or_else(|| error.as_str()).unwrap_or("");
        if !message.is_empty() {
            return Err(Failure::Said(message.to_string()));
        }
    }
    Err(Failure::NoAnswer)
}

/// `codex exec --json`: one event per line; the answer is the last finished agent message.
fn parse_codex_events(_cli: Cli, stdout: &[u8]) -> Result<String, Failure> {
    let mut answer = None;
    let mut failure = None;
    for line in String::from_utf8_lossy(stdout).lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        match event["type"].as_str() {
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                if let Some(text) = event["item"]["text"].as_str().filter(|t| !t.is_empty()) {
                    answer = Some(text.trim().to_string());
                }
            }
            Some("turn.failed") => failure = event["error"]["message"].as_str().map(String::from),
            Some("error") => failure = event["message"].as_str().map(String::from),
            _ => {}
        }
    }
    match (answer, failure) {
        (Some(text), _) => Ok(text),
        (None, Some(why)) => Err(Failure::Said(why)),
        (None, None) => Err(Failure::NoAnswer),
    }
}

/// The last JSON object in a tool's output (some print a line or two before it).
/// Claude Code 2.1 prints an array of events instead: its `result` one is taken.
fn last_json_object(bytes: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(bytes);
    let whole = serde_json::from_str::<Value>(text.trim()).ok().and_then(claude_code::result_event);
    if whole.is_some() {
        return whole;
    }
    let start = text.rfind("\n{").or_else(|| text.rfind("\n["))?;
    serde_json::from_str::<Value>(text[start + 1..].trim()).ok().and_then(claude_code::result_event)
}

/// The last line a tool wrote on stderr, without terminal colours.
fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            clean.push(c);
        }
    }
    clean.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string()
}

fn needs_sign_in(text: &str) -> bool {
    let t = text.to_lowercase();
    ["log in", "login", "logged in", "authenticat", "unauthorized", "401", "sign in", "signed in", "auth method",
     "invalid api key"]
        .iter()
        .any(|needle| t.contains(needle))
}

// ── The chat ──────────────────────────────────────────────────────────────────

/// One chat turn with `provider` answered through the user's subscription.
pub async fn send(
    chat: &Chat,
    provider: &str,
    model: &str,
    query: String,
    context: Option<ChatContext>,
) -> Result<ChatReply, String> {
    let Some((cli, exe)) = installed(provider) else {
        let tool = clis_for(provider).first().map(|c| c.name()).unwrap_or(provider);
        return Err(tf(
            "{tool} is not installed. Install it from Settings → Chat, sign in once in a terminal, then ask again.",
            &[("tool", tool)],
        ));
    };
    let turn = chat.begin(&format!("subscription:{provider}"));
    let reads_file = turn.first && matches!(context, Some(ChatContext::File { .. }));
    // Hermes runs with no tools, so it has no web search to claim.
    let system = chat::system_prompt(!reads_file && cli != Cli::Hermes);
    let text = if cli == Cli::Claude {
        // Reading a dropped file, Claude Code reads it itself and gets no web at all.
        let inbox = crate::files::inbox_dir();
        let tools: &[&str] = if reads_file { &["Read"] } else { &["WebSearch", "WebFetch"] };
        let prompt = claude_code::chat_prompt(&turn.history, turn.first, context.as_ref(), &query);
        claude_code::ask(&claude_code::Request {
            model,
            system: &system,
            prompt: &prompt,
            tools,
            read_dir: reads_file.then_some(inbox.as_path()),
            timeout: CHAT_TIMEOUT,
        })
        .await?
    } else {
        let prompt = chat_prompt(&turn.history, turn.first, context.as_ref(), &query);
        let policy = (cli == Cli::Gemini && reads_file).then(|| {
            let path = settings::local_dir().join("relay").join("gemini-no-web.toml");
            let _ = std::fs::create_dir_all(settings::local_dir().join("relay"));
            let _ = std::fs::write(&path, NO_WEB_POLICY);
            path
        });
        // Only Hermes is told the model: the other tools keep the one chosen in their own app.
        let model = (cli == Cli::Hermes).then_some(model);
        let request = Request { model, system: &system, prompt: &prompt, web: !reads_file, no_web_policy: policy.as_deref() };
        ask(cli, &exe, &request).await?
    };
    // The record keeps the file's name, never its contents: later turns search the web.
    let plain = chat::plain_question(turn.first, context.as_ref(), &query);
    chat.commit(&turn, json!({ "role": "user", "content": plain }), json!({ "role": "assistant", "content": text }), &plain, &text);
    Ok(ChatReply { text })
}

/// One chat turn as a single prompt for the tools other than Claude Code: the
/// earlier plain turns, then a text file's contents or the window, then the question.
fn chat_prompt(history: &[Value], first: bool, context: Option<&ChatContext>, query: &str) -> String {
    let mut out = String::new();
    if !history.is_empty() {
        out.push_str("The conversation so far:\n<conversation>\n");
        for turn in history {
            let role = turn.get("role").and_then(Value::as_str).unwrap_or("user");
            let text = turn.get("content").and_then(Value::as_str).unwrap_or("");
            out.push_str(&format!("<{role}>\n{text}\n</{role}>\n"));
        }
        out.push_str("</conversation>\n\nThe user's new message:\n");
    }
    match context.filter(|_| first) {
        Some(ChatContext::File { name, path }) => match inline_text(Path::new(path)) {
            Some(body) => out.push_str(&format!("File: {name}\nFile contents:\n{body}\n\n")),
            None => out.push_str(&format!("File: {name} (its contents can't be read here)\n\n")),
        },
        Some(ChatContext::Window { app_name, title, url }) => {
            out.push_str(&chat::window_line(app_name, title, url.as_deref()));
            out.push_str("\n\n");
        }
        None => {}
    }
    out.push_str(query);
    out
}

/// A text file's contents, up to MAX_INLINE_TEXT; nothing for anything else.
fn inline_text(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > MAX_INLINE_TEXT {
        return None;
    }
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    (!text.contains('\0')).then_some(text)
}

/// Settings → Chat: the switch of `provider` moved.
pub fn set(settings: &mut Settings, provider: &str, on: bool) {
    if clis_for(provider).is_empty() {
        return;
    }
    settings.chat_subscriptions.insert(provider.to_string(), on);
    // The chat can't stay on a provider that no longer answers.
    if !on && subscription_only(provider) && settings.chat_provider == provider {
        settings.chat_provider = chat::ANTHROPIC.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn after(args: &[String], flag: &str) -> Option<String> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1).cloned())
    }

    fn request(web: bool) -> Request<'static> {
        Request { model: None, system: "SYS", prompt: "Hello?", web, no_web_policy: None }
    }

    #[test]
    fn each_tool_only_answers() {
        let gemini = strings(&args(Cli::Gemini, &request(true), true));
        assert!(after(&gemini, "-p").unwrap().starts_with("<instructions>\nSYS\n</instructions>"));
        assert_eq!(after(&gemini, "--approval-mode").as_deref(), Some("plan"));
        assert_eq!(after(&gemini, "--extensions").as_deref(), Some("none"));
        let policy = PathBuf::from("/tmp/no-web.toml");
        let file = Request { no_web_policy: Some(&policy), ..request(false) };
        assert_eq!(after(&strings(&args(Cli::Gemini, &file, true)), "--policy").as_deref(), Some("/tmp/no-web.toml"));
        // Through npm's .cmd shim the prompt goes on stdin.
        assert!(!strings(&args(Cli::Gemini, &request(true), false)).contains(&"-p".to_string()));

        let agy = strings(&args(Cli::Antigravity, &request(true), true));
        assert_eq!(after(&agy, "--mode").as_deref(), Some("plan"));

        let codex = strings(&args(Cli::Codex, &request(true), false));
        assert_eq!(&codex[..2], ["--search", "exec"]);
        assert_eq!(codex.last().map(String::as_str), Some("-"));
        assert_eq!(after(&codex, "--sandbox").as_deref(), Some("read-only"));
        assert!(codex.contains(&"shell_tool".to_string()) && codex.contains(&"--ephemeral".to_string()));
        assert!(!strings(&args(Cli::Codex, &request(false), false)).contains(&"--search".to_string()));

        let cursor = strings(&args(Cli::Cursor, &request(true), true));
        assert_eq!(after(&cursor, "--mode").as_deref(), Some("ask"));
        assert!(!cursor.contains(&"--force".to_string()) && !cursor.contains(&"--yolo".to_string()));

        let copilot = strings(&args(Cli::Copilot, &request(true), true));
        assert_eq!(after(&copilot, "--available-tools").as_deref(), Some("web_fetch"));
        assert!(!copilot.contains(&"--allow-all-tools".to_string()));
        let copilot_file = strings(&args(Cli::Copilot, &request(false), true));
        assert_eq!(after(&copilot_file, "--available-tools").as_deref(), Some("view"));
        assert!(!copilot_file.contains(&"--allow-all-urls".to_string()));

        let model = Request { model: Some("m1"), ..request(true) };
        assert_eq!(after(&strings(&args(Cli::Cursor, &model, true)), "--model").as_deref(), Some("m1"));
        let empty = Request { model: Some(""), ..request(true) };
        assert!(!strings(&args(Cli::Cursor, &empty, true)).contains(&"--model".to_string()));
    }

    #[test]
    fn hermes_only_answers_and_is_told_which_model() {
        let model = Request { model: Some("anthropic:claude-opus-5-5"), ..request(true) };
        let a = strings(&args(Cli::Hermes, &model, false));
        assert_eq!(&a[..3], ["chat", "--query-file", "-"]);
        assert_eq!(after(&a, "--format").as_deref(), Some("stream-json"));
        assert_eq!(after(&a, "--source").as_deref(), Some("tool"));
        // Without these two Hermes loads its tools and approves shell commands by itself.
        assert!(a.contains(&"--safe-mode".to_string()), "{a:?}");
        let tools = a.iter().position(|x| x == "-t").expect("-t is given");
        assert_eq!(a[tools + 1], "", "{a:?}");
        assert_eq!(after(&a, "--provider").as_deref(), Some("anthropic"));
        assert_eq!(after(&a, "-m").as_deref(), Some("claude-opus-5-5"));
        assert!(!a.contains(&"--model".to_string()));
        // The prompt rides on stdin, never in the arguments.
        assert!(!a.iter().any(|x| x.contains("Hello?")) && !a.contains(&"-p".to_string()));
        assert!(prompt_on_stdin(Cli::Hermes, Path::new("/usr/bin/hermes")));

        // A model whose own name holds a colon is cut at the first one only.
        let colon = Request { model: Some("openrouter:meta/llama:free"), ..request(true) };
        let a = strings(&args(Cli::Hermes, &colon, false));
        assert_eq!(after(&a, "--provider").as_deref(), Some("openrouter"));
        assert_eq!(after(&a, "-m").as_deref(), Some("meta/llama:free"));

        // No usable model: Hermes keeps its own, and the safety flags stay.
        for none in [None, Some(""), Some("claude-opus-5-5"), Some(":x"), Some("x:")] {
            let a = strings(&args(Cli::Hermes, &Request { model: none, ..request(true) }, false));
            assert!(!a.contains(&"--provider".to_string()) && !a.contains(&"-m".to_string()), "{none:?}");
            assert!(a.contains(&"--safe-mode".to_string()) && a.contains(&"-t".to_string()), "{none:?}");
        }
    }

    #[test]
    fn hermes_answers_with_the_text_of_its_last_result_event() {
        let ok = b"{\"type\":\"session\"}\n{\"type\":\"message\",\"text\":\"draft\"}\n{\"type\":\"result\",\"exit_code\":0,\"text\":\" pong \"}\n";
        assert_eq!(parse(Cli::Hermes, ok, b"", true).unwrap(), "pong");
        // Hermes prints a blank line and its session id after the result.
        let after_it = b"{\"type\": \"result\", \"exit_code\": 0, \"text\": \"pong\", \"tokens\": {\"total\": 870}}\n\nsession_id: local-91ee\n";
        assert_eq!(parse(Cli::Hermes, after_it, b"", true).unwrap(), "pong");
        let failed = b"{\"type\":\"result\",\"exit_code\":1,\"text\":\"Model not available on your plan\"}\n";
        assert_eq!(parse(Cli::Hermes, failed, b"", false).unwrap_err(), "Model not available on your plan");
        let auth = b"{\"type\":\"result\",\"exit_code\":1,\"text\":\"401 Unauthorized\"}\n";
        assert!(parse(Cli::Hermes, auth, b"", false).unwrap_err().ends_with("hermes setup"));
        // Garbage, or a result with no text: no answer, with what Hermes said on stderr.
        assert_eq!(parse(Cli::Hermes, b"not json at all", b"", true).unwrap_err(), "Hermes gave no answer.");
        assert_eq!(parse(Cli::Hermes, b"", b"boom\n", false).unwrap_err(), "Hermes gave no answer. (boom)");
        assert_eq!(parse(Cli::Hermes, br#"{"type":"result","exit_code":0,"text":""}"#, b"", true).unwrap_err(), "Hermes gave no answer.");
        assert_eq!(parse(Cli::Hermes, br#"{"type":"message","text":"x"}"#, b"", true).unwrap_err(), "Hermes gave no answer.");
    }

    #[test]
    fn hermes_is_a_subscription_only_provider() {
        assert_eq!(clis_for("hermes"), [Cli::Hermes]);
        assert!(PROVIDERS.contains(&"hermes") && subscription_only("hermes"));
        assert_eq!((Cli::Hermes.name(), Cli::Hermes.binaries()), ("Hermes", &["hermes"][..]));
    }

    #[test]
    fn hermes_offers_claude_then_the_opencode_go_models() {
        let ids: Vec<String> = hermes_models().into_iter().map(|m| m.id).collect();
        assert_eq!(&ids[..3], ["anthropic:claude-opus-5-5", "anthropic:claude-sonnet-5-5", "anthropic:claude-haiku-5-5"]);
        assert!(ids.len() >= 5 && ids[3..].iter().all(|id| id.starts_with("opencode-go:")), "{ids:?}");
        assert_eq!(models("hermes").len(), ids.len());
        assert_eq!(OPENCODE_GO_FALLBACK[0], ("opencode-go:muse-spark-1.3-contributor", "Muse Spark 1.3 (OpenCode Go)"));
        assert_eq!(OPENCODE_GO_FALLBACK[1], ("opencode-go:claude-haiku-5-5", "Claude Haiku 5.5 (OpenCode Go)"));
    }

    #[test]
    fn only_the_go_models_of_opencode_are_kept_with_muse_spark_first() {
        let out = "opencode/big-pickle\nopencode-go/kimi-k3\n  opencode-go/muse-spark-1.3-contributor  \nanthropic/claude-haiku-5-5\n\
                   opencode-go/claude-haiku-5-5\nopencode-go/\nopencode-go/muse-spark-1.2-contributor\nnot a model\nopencode-go/glm-5.3\n";
        let got: Vec<(String, String)> = opencode_go_from_lines(out).into_iter().map(|m| (m.id, m.label)).collect();
        let want = [
            ("opencode-go:muse-spark-1.3-contributor", "Muse Spark 1.3 (OpenCode Go)"),
            ("opencode-go:muse-spark-1.2-contributor", "Muse Spark 1.2 (OpenCode Go)"),
            ("opencode-go:kimi-k3", "Kimi K3 (OpenCode Go)"),
            ("opencode-go:claude-haiku-5-5", "Claude Haiku 5.5 (OpenCode Go)"),
            ("opencode-go:glm-5.3", "GLM 5.3 (OpenCode Go)"),
        ];
        assert_eq!(got, want.map(|(id, label)| (id.to_string(), label.to_string())));
        assert!(opencode_go_from_lines("").is_empty());
        assert!(opencode_go_from_lines("some error\nopencode/x\n").is_empty());
    }

    #[test]
    fn a_tool_that_hangs_or_fails_gives_nothing() {
        #[cfg(unix)]
        {
            assert_eq!(run_with_timeout(Path::new("/bin/echo"), &["hi"], Duration::from_secs(5)).as_deref(), Some("hi\n"));
            assert_eq!(run_with_timeout(Path::new("/bin/sleep"), &["5"], Duration::from_millis(100)), None);
            assert_eq!(run_with_timeout(Path::new("/bin/false"), &[], Duration::from_secs(5)), None);
        }
        assert_eq!(run_with_timeout(Path::new("/no/such/tool"), &[], Duration::from_secs(1)), None);
    }

    #[test]
    fn claude_code_2_1_events_are_read_for_cursor_and_the_others_too() {
        let events = br#"[{"type":"system"},{"type":"result","result":"Yo","is_error":false}]"#;
        assert_eq!(parse(Cli::Claude, events, b"", true).unwrap(), "Yo");
        assert_eq!(last_json_object(events).unwrap()["result"], "Yo");
        assert_eq!(last_json_object(b"warming up\n[{\"type\":\"result\",\"result\":\"Yo\"}]").unwrap()["result"], "Yo");
        assert_eq!(last_json_object(br#"{"result":"Yo"}"#).unwrap()["result"], "Yo");
        assert!(last_json_object(br#"[{"type":"system"}]"#).is_none());
        assert!(last_json_object(b"[1,2]").is_none());
    }

    #[test]
    fn the_prompt_goes_on_stdin_through_a_cmd_shim() {
        assert!(prompt_on_stdin(Cli::Codex, Path::new("codex")));
        assert!(!prompt_on_stdin(Cli::Antigravity, Path::new("agy.exe")));
        assert!(prompt_on_stdin(Cli::Gemini, Path::new(r"C:\npm\gemini.cmd")));
        assert!(!prompt_on_stdin(Cli::Gemini, Path::new("/usr/local/bin/gemini")));
        assert!(prompt_on_stdin(Cli::Copilot, Path::new("copilot.CMD")));
    }

    #[test]
    fn answers_come_from_each_format() {
        assert_eq!(parse(Cli::Cursor, b"warming up\n{\"result\":\"Yo\",\"is_error\":false}", b"", true).unwrap(), "Yo");
        assert_eq!(parse(Cli::Gemini, br#"{"response":"Bonjour","stats":{}}"#, b"", true).unwrap(), "Bonjour");
        assert_eq!(parse(Cli::Antigravity, br#"{"status":"SUCCESS","response":"Hey"}"#, b"", true).unwrap(), "Hey");
        let events = b"{\"type\":\"thread.started\"}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"reasoning\",\"text\":\"x\"}}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Final\"}}\n";
        assert_eq!(parse(Cli::Codex, events, b"", true).unwrap(), "Final");
        assert_eq!(parse(Cli::Copilot, b"  The answer\n", b"", true).unwrap(), "The answer");
    }

    #[test]
    fn failures_say_why_and_how_to_sign_in() {
        let quota = br#"{"error":{"type":"Error","message":"Quota exceeded"}}"#;
        assert_eq!(parse(Cli::Gemini, b"", quota, false).unwrap_err(), "Quota exceeded");
        let auth = br#"{"error":{"message":"Please set an Auth method in your settings.json"}}"#;
        assert!(parse(Cli::Gemini, b"", auth, false).unwrap_err().ends_with("gemini"));
        let codex = br#"{"type":"error","message":"unexpected status 401 Unauthorized"}"#;
        assert!(parse(Cli::Codex, codex, b"", false).unwrap_err().ends_with("codex login"));
        let crash = b"\x1b[31mboom: model not found\x1b[0m\n";
        assert_eq!(parse(Cli::Copilot, b"", crash, false).unwrap_err(), "Copilot CLI gave no answer. (boom: model not found)");
        assert_eq!(parse(Cli::Cursor, br#"{"is_error":true,"result":"Usage limit"}"#, b"", false).unwrap_err(), "Usage limit");
    }

    #[test]
    fn a_file_goes_in_the_prompt_but_not_in_the_history() {
        let dir = std::env::temp_dir().join(format!("coucou-cli-relay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.txt");
        std::fs::write(&path, "secret plan").unwrap();
        let file = ChatContext::File { name: "notes.txt".into(), path: path.to_string_lossy().into_owned() };
        let p = chat_prompt(&[], true, Some(&file), "Sum it up");
        assert!(p.starts_with("File: notes.txt\nFile contents:\nsecret plan\n\n") && p.ends_with("Sum it up"));
        assert!(!chat::plain_question(true, Some(&file), "Sum it up").contains("secret plan"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_switch_defaults_and_choices() {
        let mut s = Settings::default();
        // Ollama has no subscription; a choice sticks; turning Cursor off leaves its chat.
        assert!(!uses_subscription(&s, "ollama"));
        set(&mut s, "google", true);
        assert!(uses_subscription(&s, "google"));
        set(&mut s, "google", false);
        assert!(!uses_subscription(&s, "google"));
        s.chat_provider = "cursor".into();
        set(&mut s, "cursor", false);
        assert_eq!(s.chat_provider, "anthropic");
        assert_eq!(status(&s).len(), PROVIDERS.len());
    }
}
