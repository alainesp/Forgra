//! Copilot ACP public preview. Keep protocol choices and startup policy out of the shared driver.
use super::*;
use provider::LaunchSpec;
use std::path::Path;

const MIN_VERSION: [u32; 3] = [1, 0, 129];
const AGENT: &str = "https://agentclientprotocol.com/protocol/session-modes#agent";
const RESTRICTED: &[&str] = &[
    "--disable-builtin-mcps",
    "--no-custom-instructions",
    "--available-tools",
    "view",
    "glob",
    "grep",
    "ask_user",
    "--deny-tool",
    "shell",
    "write",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Posture {
    pub read_only: bool,
    pub full_access: bool,
    pub scope: Option<String>,
    pub pending: bool,
    #[serde(default)]
    pub totals: Totals,
}

pub(super) fn posture(turn: &Turn<'_>, scope: Option<String>) -> Posture {
    Posture {
        pending: false,
        totals: Totals::default(),
        read_only: turn.read_only,
        full_access: !turn.read_only && turn.options.full_access_requested(),
        scope,
    }
}

pub(super) fn authorize(turn: &Turn<'_>, host: &impl Host) -> Result<Option<String>> {
    if turn.read_only {
        startup(turn.cwd)?;
        return Ok(None);
    }
    let key =
        crate::copilot_trust::authorize(turn.cwd, host.role(), host.interactive(), turn.options)?;
    Ok(Some(key))
}

// Copilot uses fileName on permission RPCs and path on tool notifications.
// Preserve both values and refuse to auto-approve contradictory targets.
pub(super) fn normalize_permission(tool: &mut Value) {
    if tool["kind"] == "edit"
        && let Some(file) = tool["rawInput"]["fileName"].as_str().map(str::to_owned)
    {
        let raw = &mut tool["rawInput"];
        if raw.get("path").is_none() {
            raw["path"] = json!(file);
        } else if raw["path"] != file {
            raw["path"] = Value::Null;
        }
    }
}

fn reject_sources(base: &Path, paths: &[&str]) -> Result<()> {
    for name in paths {
        ensure!(
            !base.join(name).try_exists()?,
            "Copilot cannot verify restricted startup with {name} present. Disable this configuration or use another read-only provider"
        );
    }
    Ok(())
}

#[cfg(windows)]
fn check_machine_policy() -> Result<()> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegOpenKeyExW,
    };
    let dir = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .context("Cannot verify Copilot managed settings")?;
    reject_sources(Path::new(&dir), &["GitHubCopilot/managed-settings.json"])?;
    let name: Vec<u16> = r"SOFTWARE\Policies\GitHubCopilot"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut key = std::ptr::null_mut();
    // SAFETY: name is NUL terminated and key is writable. Only a successful
    // open yields a handle and this function owns it until RegCloseKey.
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            name.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    if result == ERROR_SUCCESS {
        unsafe { RegCloseKey(key) };
    }
    ensure!(
        result == ERROR_FILE_NOT_FOUND,
        "Cannot verify restricted Copilot startup under Windows managed policy"
    );
    Ok(())
}

fn startup(cwd: &Utf8Path) -> Result<()> {
    // Neither tool filtering nor an ACP approval prompt prevents startup hooks.
    // Reject configuration sources before invoking the CLI, including in trusted projects.
    for base in cwd.ancestors() {
        reject_sources(
            base.as_std_path(),
            &[
                ".github/hooks",
                ".claude/settings.json",
                ".claude/settings.local.json",
                ".github/copilot/hooks",
                ".github/copilot/mcp-config.json",
                ".github/copilot/lsp-config.json",
                ".github/copilot/agents",
                ".copilot/mcp-config.json",
                ".github/copilot/settings.json",
                ".github/copilot/settings.local.json",
                ".github/extensions",
                ".github/copilot/extensions",
                ".github/mcp.json",
                ".github/copilot/mcp.json",
                ".copilot/hooks",
                ".copilot/extensions",
                ".mcp.json",
                ".vscode/mcp.json",
            ],
        )?;
    }
    #[cfg(windows)]
    check_machine_policy()?;
    #[cfg(target_os = "macos")]
    reject_sources(
        Path::new("/Library"),
        &[
            "Application Support/GitHubCopilot/managed-settings.json",
            "Managed Preferences/com.github.copilot.plist",
        ],
    )?;
    #[cfg(all(unix, not(target_os = "macos")))]
    reject_sources(Path::new("/etc"), &["github-copilot/managed-settings.json"])?;
    for key in [
        "COPILOT_CLI_POLICY_HELPER",
        "COPILOT_PLUGIN_DIR",
        "NODE_OPTIONS",
        "NODE_PATH",
    ] {
        ensure!(
            std::env::var_os(key).is_none_or(|v| v.is_empty()),
            "Cannot verify restricted Copilot startup with {key} set"
        );
    }
    // User settings are relative to the active CLI home, even if the
    // workspace itself lives beneath the user's home directory.
    let home = std::env::var_os("COPILOT_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".copilot")))
        .context("Cannot locate Copilot settings for restricted startup")?;
    ensure!(home.is_absolute(), "Copilot home must be absolute");
    reject_sources(
        &home,
        &[
            "hooks",
            "extensions",
            "mcp-config.json",
            "lsp-config.json",
            "managed-settings.json",
        ],
    )?;
    let settings = home.join("settings.json");
    if settings.try_exists()? {
        let data: Value = serde_json::from_slice(&std::fs::read(settings)?)
            .context("Checking Copilot startup settings")?;
        let keys = data
            .as_object()
            .context("Invalid Copilot startup settings")?;
        for key in keys.keys() {
            // This is a catalog of plugin sources. COPILOT_PLUGIN_DIR_ONLY
            // disables automatic discovery and we never pass --plugin-dir.
            if key == "extraKnownMarketplaces" {
                continue;
            }
            let k = key.to_ascii_lowercase();
            ensure!(
                ![
                    "hook",
                    "plugin",
                    "marketplace",
                    "lsp",
                    "extension",
                    "permission",
                    "allowall",
                    "mcp",
                    "autopilot",
                    "policyhelper"
                ]
                .iter()
                .any(|s| k.contains(s)),
                "Unverified Copilot startup policy. Inspect user settings before using restricted Copilot"
            );
        }
    }
    Ok(())
}

fn spec(restricted: bool, full: bool) -> Result<LaunchSpec> {
    let mut args = vec!["--acp", "--stdio", "--no-auto-update", "--sync-session=off"];
    let mut env = vec![
        ("COPILOT_ALLOW_ALL", "false"),
        ("COPILOT_ASSISTED_APPROVAL", "false"),
        ("COPILOT_AUTO_UPDATE", "false"),
        ("COPILOT_DISABLE_RESUME_AUTO_CD", "true"),
        ("COPILOT_CLI_POLICY_HELPER_FAILURE_MODE", "failClosed"),
    ];
    if restricted {
        args.extend_from_slice(RESTRICTED);
        env.extend([
            ("COPILOT_ALLOW_PROCESS_SPAWN", "false"),
            ("COPILOT_PLUGIN_DIR_ONLY", "true"),
            ("COPILOT_SKILLS_DIRS", ""),
            ("USE_TGREP", "false"),
        ]);
    } else if full {
        args.push("--allow-all");
    }
    Ok(LaunchSpec {
        executable: crate::commands::resolve_command("copilot")?,
        args: args.into_iter().map(str::to_owned).collect(),
        env: env
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    })
}

pub(super) fn launch(turn: &Turn<'_>) -> Result<LaunchSpec> {
    if turn.read_only {
        for (key, _) in turn.environment.variables() {
            let key = key.to_ascii_uppercase();
            ensure!(
                !key.starts_with("COPILOT_")
                    && !matches!(
                        key.as_str(),
                        "HOME"
                            | "USERPROFILE"
                            | "NODE_OPTIONS"
                            | "NODE_PATH"
                            | "PROGRAMFILES"
                            | "PROGRAMW6432"
                            | "APPDATA"
                            | "LOCALAPPDATA"
                            | "XDG_CONFIG_HOME"
                    ),
                "Project environment overrides restricted Copilot startup"
            );
        }
    }
    spec(turn.read_only, turn.options.full_access_requested())
}

pub(super) fn init_params(interactive: bool) -> Value {
    json!({"protocolVersion":1,"clientInfo":{"name":"Forgra","version":env!("CARGO_PKG_VERSION")},"clientCapabilities":{"elicitation":{"form":{}},"_meta":{"github.com/copilot":{"interactive":interactive,"events":["assistant.usage","session.usage_checkpoint"]}}}})
}

pub(super) fn handshake(init: &Value) -> Result<()> {
    ensure!(
        init["protocolVersion"] == 1 && init["agentInfo"]["name"] == "Copilot",
        "Copilot ACP v1 required"
    );
    let v = init["agentInfo"]["version"].as_str().unwrap_or_default();
    let version = v
        .split('.')
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()
        .context("Unsupported Copilot version. Require stable 1.0.129 or later")?;
    ensure!(
        version.len() == 3 && version.as_slice() >= MIN_VERSION.as_slice(),
        "Incompatible Copilot CLI {v}. Require 1.0.129 or later"
    );
    ensure!(
        init["_meta"]["github.com/copilot"]["approveReadOnlyShellCommands"] == false,
        "Copilot shell approval policy unverified"
    );
    Ok(())
}

pub(super) fn available(choice: &Value) -> bool {
    choice["_meta"]
        .get("copilotEnablement")
        .is_none_or(|status| status == "enabled")
}

fn offered<'a>(config: &'a Value, key: &str, value: &str) -> Result<&'a Value> {
    let option = find_config_option(config, key)
        .with_context(|| format!("Copilot does not advertise {key}"))?;
    ensure!(
        select_options(option)
            .iter()
            .any(|c| c["value"] == value && available(c)),
        "Copilot {key} '{value}' unavailable or blocked by policy. Select an advertised option"
    );
    Ok(option)
}

fn selected<'a>(config: &'a Value, key: &str) -> Result<&'a str> {
    find_config_option(config, key)
        .and_then(|o| o["currentValue"].as_str())
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Copilot omitted {key} selection"))
}

pub(super) fn check_input(input: &str) -> Result<()> {
    ensure!(
        !input.trim_start().starts_with('/'),
        "Copilot slash commands are disabled in Forgra. Send a text request"
    );
    Ok(())
}

pub(super) fn policy(config: &Value, full: bool) -> Result<()> {
    let options = config.as_array().context("Missing Copilot configuration")?;
    for key in ["mode", "allow_all", "model", "thought_level"] {
        ensure!(
            options
                .iter()
                .filter(|option| option["category"] == key || option["id"] == key)
                .count()
                <= 1,
            "Ambiguous Copilot {key} configuration"
        );
    }
    ensure!(
        find_config_option(config, "allow_all").is_some_and(|o| o["id"] == "allow_all")
            && selected(config, "allow_all")? == if full { "on" } else { "off" },
        "Copilot did not confirm the required permission policy"
    );
    ensure!(
        selected(config, "mode")? == AGENT,
        "Copilot must start in manual agent mode"
    );
    Ok(())
}

// Validate each notification before replacing it with a newer snapshot. The
// final snapshot is checked against the requested policy in validate_setup.
pub(super) fn validate_setup_change(previous: &Value, next: &Value) -> Result<()> {
    policy(previous, selected(next, "allow_all")? == "on")?;
    validate_update(previous, next)
}

// A successful response does not cancel a contradictory setup notification.
// session/load replay is already excluded by SetupUpdates::observe.
pub(super) fn validate_setup(reply: &Value, updates: &SetupUpdates, full: bool) -> Result<()> {
    if let Some(config) = &updates.config {
        policy(config, full)?;
    }
    if let Some(config) = reply.get("configOptions") {
        policy(config, full)?;
        if let Some(previous) = &updates.config {
            validate_update(previous, config)?;
        }
    }
    let mode_id = json!("mode");
    let manual = |mode: &modes::ModeUpdate| mode.confirms(AGENT, Some(&mode_id));
    ensure!(
        updates.modes.iter().all(manual)
            && modes::ModeUpdate::from_reply(reply).all(|m| manual(&m)),
        "Copilot reported a conflicting permission mode during setup"
    );
    Ok(())
}

pub(super) fn validate_update(previous: &Value, next: &Value) -> Result<()> {
    for key in ["model", "thought_level"] {
        if let Ok(saved) = selected(previous, key) {
            ensure!(
                selected(next, key)? == saved,
                "Copilot changed {key} unexpectedly. Inspect the retained work before retrying"
            );
        }
    }
    Ok(())
}

fn vision(config: &Value) -> bool {
    let Ok(id) = selected(config, "model") else {
        return false;
    };
    find_config_option(config, "model").is_some_and(|o| {
        select_options(o).into_iter().any(|c| {
            available(c)
                && c["value"] == id
                && (c["_meta"]["capabilities"]["supports"]["vision"] == true
                    || c["_meta"]["supportsVision"] == true)
        })
    })
}

impl<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin> Connection<W, R> {
    async fn copilot_select(
        &mut self,
        id: &str,
        config: &mut Value,
        key: &str,
        value: &str,
    ) -> Result<()> {
        let option = offered(config, key, value)?;
        let config_id = option["id"]
            .as_str()
            .context("Missing Copilot option identifier")?;
        let reply = self
            .call(
                "session/set_config_option",
                json!({"sessionId":id,"configId":config_id,"value":value}),
            )
            .await?;
        let updates = self.setup.remove(id).unwrap_or_default();
        ensure!(
            reply.get("sessionId").is_none_or(|session| session == id),
            "Copilot configured a different session"
        );
        validate_setup(&reply, &updates, selected(config, "allow_all")? == "on")?;
        *config = reply
            .get("configOptions")
            .filter(|v| v.is_array())
            .cloned()
            .or(updates.config)
            .context("Copilot did not refresh session configuration")?;
        ensure!(
            selected(config, key)? == value,
            "Copilot did not confirm {key} '{value}'"
        );
        offered(config, key, value)?;
        Ok(())
    }

    pub(super) async fn configure_copilot(
        &mut self,
        turn: &Turn<'_>,
        session: &mut Session,
        prior: Option<&Session>,
    ) -> Result<()> {
        let full = !turn.read_only && turn.options.full_access_requested();
        let config = &mut session.config;
        policy(config, full)?;
        let saved = prior.and_then(|s| s.current_value("model"));
        let model = turn
            .options
            .model
            .as_deref()
            .or(saved)
            .context("Select an advertised Copilot model, including Auto if available")?;
        self.copilot_select(&session.session_id, config, "model", model)
            .await?;
        let effort = turn.options.effort.as_deref().or_else(|| {
            prior
                .filter(|_| saved == Some(model) && turn.options.model.is_none())
                .and_then(|s| s.current_value("thought_level"))
        });
        if let Some(effort) = effort {
            self.copilot_select(&session.session_id, config, "thought_level", effort)
                .await?;
        }
        ensure!(
            selected(config, "model")? == model,
            "Copilot changed the selected model"
        );
        offered(config, "model", model)?;
        session.images = Some(session.images == Some(true) && vision(config));
        Ok(())
    }
}

async fn catalog(
    client: &mut Connection,
    id: &str,
    mut config: Value,
    efforts: bool,
) -> Result<HarnessCatalogEntry> {
    policy(&config, false)?;
    let mut entry = HarnessCatalogEntry::default();
    let options =
        find_config_option(&config, "model").context("Copilot session has no model selector")?;
    for choice in select_options(options).into_iter().filter(|c| available(c)) {
        let Some(value) = choice["value"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut model = HarnessModel::plain(value);
        model.display = choice["name"].as_str().map(str::to_owned);
        entry.models.push(model);
    }
    ensure!(
        !entry.models.is_empty(),
        "Copilot has no available models. Check provider configuration or organizational policy"
    );
    let mut unavailable_auto = false;
    for model in &mut entry.models {
        if efforts {
            if let Err(error) = client
                .copilot_select(id, &mut config, "model", &model.value)
                .await
            {
                if model.value == "auto" && error.to_string().contains("Auto is unavailable") {
                    unavailable_auto = true;
                    continue;
                }
                return Err(error);
            }
            model.efforts = advertised_effort_values(&config, Provider::Copilot);
            entry.discovered_effort_models.insert(model.value.clone());
        }
    }
    if unavailable_auto {
        entry.models.retain(|m| m.value != "auto");
    }
    ensure!(
        !entry.models.is_empty(),
        "No authorized Copilot models available"
    );
    Ok(entry)
}

pub(crate) async fn discover(efforts: bool) -> Result<HarnessCatalogEntry> {
    Ok(probe(Some(efforts)).await?.0)
}
async fn probe(efforts: Option<bool>) -> Result<(HarnessCatalogEntry, Option<String>)> {
    let dir = tempfile::Builder::new()
        .prefix("forgra-copilot-")
        .tempdir()?;
    let base = Utf8Path::from_path(dir.path()).context("Invalid discovery path")?;
    startup(base)?;
    let mut client = Connection::spawn_discovery(base, Provider::Copilot)?;
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        let init = client.call("initialize", init_params(false)).await?;
        handshake(&init)?;
        let reply = client
            .call("session/new", json!({"cwd":base,"mcpServers":[]}))
            .await
            .context("Copilot ACP v1 confirmed, session unavailable")?;
        let id = reply["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Missing Copilot session ID")?;
        let result = tokio::time::timeout(Duration::from_secs(12), async {
            ensure!(
                reply.get("cwd").is_none_or(|cwd| cwd == base.as_str()),
                "Copilot discovery opened a different workspace"
            );
            let opening = client.setup.remove(id).unwrap_or_default();
            validate_setup(&reply, &opening, false)?;
            match efforts {
                Some(efforts) => catalog(&mut client, id, reply["configOptions"].clone(), efforts)
                    .await
                    .map(|entry| (entry, None)),
                None => read_limits(&mut client, id, &reply, opening)
                    .await
                    .map(|v| (HarnessCatalogEntry::default(), v)),
            }
        })
        .await;
        if init["agentCapabilities"]["sessionCapabilities"]["close"].is_object() {
            tokio::time::timeout(
                Duration::from_secs(2),
                client.call("session/close", json!({"sessionId":id})),
            )
            .await
            .context("Closing Copilot discovery session timed out")??;
        }
        result.context("Copilot model discovery timed out")?
    })
    .await;
    shutdown_discovery(&mut client).await;
    result.context("Copilot ACP probe timed out")?
}

pub(super) fn discovery_spec() -> Result<LaunchSpec> {
    spec(true, false)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Totals {
    nano_aiu: Option<u64>,
    premium: Option<serde_json::Number>,
}

impl Totals {
    // A partial or out-of-order checkpoint must never lower the durable
    // baseline. Otherwise the next session/load can charge the same turn twice.
    fn reconcile(&mut self, checkpoint: &Self) {
        self.nano_aiu = self.nano_aiu.max(checkpoint.nano_aiu);
        if let Some(value) = &checkpoint.premium
            && value.as_f64() > self.premium.as_ref().and_then(serde_json::Number::as_f64)
        {
            self.premium = Some(value.clone());
        }
    }
}

#[derive(Default)]
pub(super) struct Accounting {
    // ACP replies accumulate for the lifetime of the connection. The CLI resets
    // these counters on load. Credit checkpoints instead belong to the session.
    counters: BTreeMap<String, u64>,
    checkpoint: Option<Totals>,
}

#[derive(Default)]
pub(super) struct PromptEvidence {
    context: Option<(u64, Option<u64>)>,
    model: Option<String>,
    mixed: bool,
    pub reasoning_tokens: Option<u64>,
}

impl Accounting {
    pub fn observe(&mut self, message: &Value, prompt: &mut PromptEvidence) {
        let p = &message["params"];
        let data = &p["data"];
        if message["method"] == "github.com/copilot/sessionEvent" {
            match p["type"].as_str() {
                Some("session.usage_checkpoint") => {
                    self.checkpoint.get_or_insert_default().reconcile(&Totals {
                        nano_aiu: data["totalNanoAiu"].as_u64(),
                        premium: data["totalPremiumRequests"]
                            .as_number()
                            .filter(|v| v.as_f64().is_some_and(|n| n >= 0.0))
                            .cloned(),
                    });
                }
                Some("assistant.usage") => {
                    if let Some(model) = data["model"]
                        .as_str()
                        .filter(|m| !m.is_empty() && *m != "auto")
                    {
                        prompt.mixed |= prompt.model.as_deref().is_some_and(|v| v != model)
                            || data["isByok"] != false;
                        prompt.model = Some(model.into());
                    } else {
                        prompt.mixed = true;
                    }
                }
                _ => {}
            }
        } else if message["method"] == "session/update"
            && p["update"]["sessionUpdate"] == "usage_update"
            && let Some(context) = usage_context_values(&p["update"])
        {
            prompt.context = Some(context);
        }
    }

    pub fn delta(&mut self, report: &Value) -> Value {
        let mut usage = json!({});
        for key in [
            "inputTokens",
            "outputTokens",
            "cachedReadTokens",
            "cachedWriteTokens",
            "reasoningTokens",
        ] {
            let count = report
                .get(key)
                .or_else(|| (key == "reasoningTokens").then_some(&report["thoughtTokens"]));
            if let Some(n) = count.and_then(Value::as_u64) {
                let total = self.counters.entry(key.to_owned()).or_default();
                if n >= *total {
                    usage[key] = json!(n - *total);
                    *total = n;
                }
            }
        }
        usage
    }

    pub fn annotate_charges(&self, session: &Session, first: &mut RequestUsageRecord) {
        if let (Some(checkpoint), Some(state)) = (&self.checkpoint, &session.copilot) {
            first.copilot_nano_aiu = checkpoint
                .nano_aiu
                .and_then(|v| v.checked_sub(state.totals.nano_aiu.unwrap_or(0)));
            if let Some(count) = &checkpoint.premium {
                first.copilot_premium_requests = match &state.totals.premium {
                    Some(old) => count
                        .as_f64()
                        .zip(old.as_f64())
                        .filter(|(n, b)| n >= b)
                        .and_then(|(n, b)| serde_json::Number::from_f64(n - b)),
                    None => Some(count.clone()),
                };
            }
        }
    }

    pub fn commit(&self, session: &mut Session) {
        if let (Some(totals), Some(state)) = (&self.checkpoint, &mut session.copilot) {
            state.totals.reconcile(totals);
        }
    }
}

impl PromptEvidence {
    pub fn annotate(&self, session: &Session, record: &mut RequestUsageRecord) {
        record.effective_effort = session.current_value("thought_level").map(str::to_owned);
        record.model_id = session.current_value("model").map(str::to_owned);
        record.copilot_provenance = Some("acp/session".into());
        if !self.mixed
            && let Some(id) = &self.model
        {
            record.model_id = Some(id.clone());
            record.copilot_provenance = Some("acp/assistant.usage".into());
        }
        record.reasoning_tokens = self.reasoning_tokens;
        if let Some((used, size)) = self.context {
            record.context_used_tokens = Some(used);
            record.context_window_tokens = size;
        }
    }
}

// The CLI's "Session Usage" counters are not account quotas. Only accept a
// complete account window with an explicit denominator and unit.
fn account_usage(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim).filter(|s| !s.is_empty());
    if lines.next()? != "Account Usage" {
        return None;
    }
    let mut rows = vec![];
    for line in lines {
        let (unit, amount) = line.split_once(": ")?;
        if !matches!(unit, "AI credits" | "Premium requests") {
            return None;
        }
        let (used, total) = amount.split_once(" / ")?;
        let (used, total) = (used.parse::<u64>().ok()?, total.parse::<u64>().ok()?);
        if total == 0 || used > total {
            return None;
        }
        rows.push(format!("{unit} used {used} / {total}"));
    }
    (!rows.is_empty()).then(|| rows.join(" · "))
}

fn account_window(value: &Value) -> Option<String> {
    let window = value.get("quotaSnapshots")?.get("premium_interactions")?;
    let remaining = window["remaining"].as_u64()?;
    let limit = window["entitlement"].as_u64()?;
    (limit > 0 && remaining <= limit && window["unlimited"] == false)
        .then(|| format!("Premium requests remaining {remaining} / {limit}"))
}

async fn read_limits<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin>(
    client: &mut Connection<W, R>,
    id: &str,
    reply: &Value,
    mut opening: SetupUpdates,
) -> Result<Option<String>> {
    policy(&reply["configOptions"], false)?;
    if let Some(window) = account_window(reply) {
        return Ok(Some(window));
    }
    // Command advertisements can follow the session/new response.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while opening.commands.is_none() {
        let Ok(message) = tokio::time::timeout_at(deadline, client.read()).await else {
            return Ok(None);
        };
        let message = message?;
        ensure!(
            message.get("id").is_none(),
            "Unexpected request during Copilot limits probe"
        );
        if message["method"] == "session/update" && message["params"]["sessionId"] == id {
            opening.observe(Provider::Copilot, "session/new", &message["params"])?;
        }
    }
    validate_setup(reply, &opening, false)?;
    if !opening
        .commands
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|v| v.iter().any(|c| c["name"] == "usage"))
    {
        return Ok(None);
    }
    let call = client
        .start(
            "session/prompt",
            json!({"sessionId":id,"prompt":[{"type":"text","text":"/usage"}]}),
        )
        .await?;
    let mut text = String::new();
    loop {
        let msg = client.read().await?;
        if msg["id"] == call && msg.get("method").is_none() {
            let result = response(&msg, "/usage", Provider::Copilot)?;
            ensure!(
                result["stopReason"] == "end_turn",
                "Incomplete Copilot usage response"
            );
            return Ok(account_window(&result).or_else(|| account_usage(&text)));
        }
        ensure!(
            msg.get("id").is_none(),
            "Unexpected request during Copilot limits probe"
        );
        let u = &msg["params"]["update"];
        if msg["params"]["sessionId"] == id && msg["method"] == "session/update" {
            match u["sessionUpdate"].as_str() {
                Some("agent_message_chunk") => {
                    text.push_str(u["content"]["text"].as_str().unwrap_or_default());
                    ensure!(text.len() <= 16384, "Copilot usage response too large");
                }
                Some("tool_call" | "tool_call_update") => bail!("Unexpected Copilot usage tool"),
                _ => {}
            }
        }
    }
}

pub(crate) async fn limits() -> Option<String> {
    probe(None).await.ok()?.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incompatible_handshake_and_missing_shell_confirmation_fail_closed() {
        let mut init = json!({"protocolVersion":1,"agentInfo":{"name":"Copilot","version":"1.0.129"},"_meta":{"github.com/copilot":{"approveReadOnlyShellCommands":false}}});
        for (v, ok) in [
            ("1.0.128", false),
            ("1.0.129-preview", false),
            ("1.0.129", true),
            ("1.1.0", true),
        ] {
            init["agentInfo"]["version"] = json!(v);
            assert_eq!(handshake(&init).is_ok(), ok);
        }
        init["_meta"] = Value::Null;
        assert!(handshake(&init).is_err());
        assert!(check_input("  /allow-all").is_err());
        assert!(check_input("/permissions auto").is_err());
    }

    #[test]
    fn unsafe_repo_startup_is_rejected_before_launch() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        std::fs::create_dir_all(root.join(".github/hooks")).unwrap();
        assert!(
            startup(&root.join("src"))
                .unwrap_err()
                .to_string()
                .contains("hooks")
        );
    }

    #[test]
    fn session_usage_cannot_become_a_quota() {
        assert!(account_usage("Session Usage\n\nRequests: 0 Premium (0s)").is_none());
        assert!(account_usage("Account Usage\nAI credits: 18 / 5").is_none());
        assert!(account_usage("Account Usage\nPremium requests: 4 / 9\nunknown").is_none());
        assert_eq!(
            account_usage("Account Usage\nAI credits: 2 / 10").unwrap(),
            "AI credits used 2 / 10"
        );
        assert!(account_window(&json!({"quotaSnapshots":{}})).is_none());
    }

    #[tokio::test]
    async fn limits_wait_for_the_matching_sessions_usage_advertisement() -> Result<()> {
        let (mut client, mut server) = crate::acp::tests::wires();
        client.provider = Provider::Copilot;
        let reply = json!({"configOptions":[
            {"id":"mode","currentValue":AGENT},
            {"id":"allow_all","currentValue":"off"}
        ]});
        let script =
            async {
                for (session, command) in [("other", "help"), ("s", "usage")] {
                    server.send(json!({"method":"session/update","params":{
                    "sessionId":session, "update":{"sessionUpdate":"available_commands_update",
                    "availableCommands":[{"name":command}]}
                }})).await?;
                }
                let call = server.read().await?;
                assert_eq!(call["method"], "session/prompt");
                assert_eq!(call["params"]["sessionId"], "s");
                assert_eq!(call["params"]["prompt"][0]["text"], "/usage");
                server
                    .send(json!({"method":"session/update","params":{"sessionId":"s",
                        "update":{"sessionUpdate":"agent_message_chunk",
                        "content":{"type":"text","text":"Account Usage\nPremium requests: 2 / 8"}}
                    }}))
                    .await?;
                server
                    .send(json!({"id":call["id"],"result":{"stopReason":"end_turn"}}))
                    .await
            };
        let (limits, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::try_join!(
                read_limits(&mut client, "s", &reply, SetupUpdates::default()),
                script
            )
        })
        .await??;
        assert_eq!(limits.as_deref(), Some("Premium requests used 2 / 8"));
        Ok(())
    }

    #[test]
    fn credit_checkpoint_keeps_independent_high_water_marks() {
        let mut saved = Totals {
            nano_aiu: Some(5),
            premium: Some(3.into()),
        };
        saved.reconcile(&Totals {
            nano_aiu: None,
            premium: Some(1.into()),
        });
        saved.reconcile(&Totals {
            nano_aiu: Some(6),
            premium: None,
        });
        assert_eq!(saved.nano_aiu, Some(6));
        assert_eq!(saved.premium, Some(3.into()));
    }

    #[test]
    fn cumulative_counters_apply_once_and_reset_on_reload() {
        let mut acct = Accounting::default();
        let report = json!({"inputTokens":7,"outputTokens":5,"cachedReadTokens":1});
        assert_eq!(acct.delta(&report), report);
        assert_eq!(acct.delta(&report)["outputTokens"], 0);
        assert_eq!(acct.delta(&json!({"inputTokens":9}))["inputTokens"], 2);
        assert_eq!(Accounting::default().delta(&report), report);
    }
    #[test]
    fn model_choices_require_exact_enabled_ids_and_vision_evidence() {
        let mut config = json!([{"id":"model","currentValue":"Custom.ID","options":[{"value":"Custom.ID","name":"Label"},{"value":"blocked","_meta":{"copilotEnablement":"disabled"}}]}]);
        assert!(offered(&config, "model", "Custom.ID").is_ok());
        for id in ["custom.id", "Label", "blocked"] {
            assert!(offered(&config, "model", id).is_err());
        }
        assert!(!vision(&config));
        config[0]["options"][0]["_meta"] = json!({"capabilities":{"supports":{"vision":true}}});
        assert!(vision(&config));
    }
}
