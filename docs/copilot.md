# GitHub Copilot CLI compatibility

Forgra runs `copilot --acp --stdio`. GitHub describes [the ACP server](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server) as public preview. The candidate minimum is **1.0.129**. Earlier versions and prereleases are rejected. Later stable versions must still pass capability and configuration checks. The [1.0.60 release](https://github.com/github/copilot-cli/releases/tag/v1.0.60) changed ACP filtering and effort handling. Recheck project configuration discovery when upgrading from [1.0.129](https://github.com/github/copilot-cli/releases/tag/v1.0.129).

## Setup

1. Install the native CLI on PATH, including the Windows npm shim where applicable. Use `copilot login` externally or configure a native model provider. Forgra does not read the native credential store or use the GitHub connector login for Copilot.
2. Run `forgra doctor --json` in the target. Verify the executable and version, ACP session readiness, model count and repository trust separately. An initialization response alone does not establish account access. For login errors, sign in through the CLI. For policy errors, check with the organization administrator.
3. Choose Copilot in Settings and select an exact advertised model. The following fragment illustrates a restricted Ask profile. Use these identifiers only if your CLI offers both choices.

```json
{
  "harnesses": { "enabled": ["copilot"] },
  "harness_profiles": {
    "inspect": {
      "harness": "copilot",
      "model": "gpt-5.4",
      "effort": "medium",
      "approval_policy": "ask_user"
    }
  },
  "roles": { "ask": "inspect" }
}
```

4. Run `forgra ask "Explain the project layout"` for a real request. A prompt can consume account usage. Review [local trust commands](cli.md#copilot-startup-and-authorization) before enabling writes.

## Qualification record

The Windows npm CLI identified itself as Copilot 1.0.129. With the available native account environment, `session/new` returned JSON-RPC error `-32000 Authentication required`. The remainder of the live checks used that executable with an isolated CLI home, a synthetic Git repository and a custom loopback model. No GitHub-hosted answer, paid charge, organizational policy or real account entitlement was qualified.

| Capability | Evidence and behavior |
| --- | --- |
| Sessions | ACP v1 and new sessions worked against the loopback model. Closing, reopening and loading replayed messages. Forgra consumes setup before starting new output and usage. |
| Selection | The CLI exposed config options. Forgra sets model first, then selects an advertised effort and checks the returned values. Auto was advertised but refused by the local endpoint. |
| Tools and output | The restricted model saw file inspection, search and questions. An attempted create tool was unavailable. Writable edit used a permission request with a fileName target. Output chunks precede the final prompt response. |
| Workflow | The local model produced a Plan, edited a sample file through the native CLI, passed a test that asserted the edited file contained the expected text and returned a Review with no blockers. The run stopped at Review approval with no publication. |
| Forms | Native ask_user produced a form elicitation. Forgra uses its shared question and response validation. |
| Corrections | Negotiated steering reported injected during a turn and promptRequired when idle. Uncertain delivery must be resolved manually. |
| Cancellation | The CLI returned cancelled after session/cancel. A new request completed after reopening. |
| Attachments | The handshake advertised embedded context and images. A selected model must separately advertise vision. No end-to-end visual answer was qualified. |
| Accounting | Prompt counters accumulated within the process and restarted after reload. Context readings were available. The local provider reported zero credits and requests. Paid accounting and account window formats remain experimental. |

### Sanitized protocol examples

These excerpts omit transport IDs, file paths, prompts and native session identifiers. The first shows initialization fields used for negotiation.

```json
{
  "protocolVersion": 1,
  "agentInfo": { "name": "Copilot", "version": "1.0.129" },
  "agentCapabilities": {
    "loadSession": true,
    "promptCapabilities": { "image": true, "embeddedContext": true },
    "sessionCapabilities": { "close": {} }
  },
  "_meta": {
    "steering": { "supported": true },
    "github.com/copilot": { "approveReadOnlyShellCommands": false }
  }
}
```

A restricted session reported these selections.

```json
[
  { "id": "mode", "currentValue": "https://agentclientprotocol.com/protocol/session-modes#agent" },
  { "id": "model", "currentValue": "forgra-test" },
  { "id": "allow_all", "currentValue": "off" }
]
```

The final prompt result and separate session checkpoint have different scopes.

```json
[
  { "stopReason": "end_turn", "usage": { "inputTokens": 10, "outputTokens": 2, "totalTokens": 12, "cachedWriteTokens": 0 } },
  { "method": "github.com/copilot/sessionEvent", "params": { "type": "session.usage_checkpoint", "data": { "totalNanoAiu": 0, "totalPremiumRequests": 0 } } }
]
```

## Permissions and recovery

Restricted roles use a positive tool list of `view`, `glob`, `grep` and `ask_user`, with shell and write denials. The CLI can present search as `rg`. Forgra disables built-in MCPs, custom instructions, automatic escalation, plugin discovery and process spawning for the restricted launch. Direct slash commands are blocked. A read-only permission request cannot authorize a mutation. Forgra also checks Git-visible changes.

Review the [native configuration locations](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference) if startup fails. Forgra checks the workspace and ancestors, user settings and machine policy sources before restricted launch. Hooks, extensions, project settings and unverified managed policy can block startup even in a trusted repository. Do not disable an organizational control to make a run pass. Select another restricted harness. The preview protocol does not attest to every remote or organization-managed configuration. Qualification of these configurations is outstanding.

Writable sessions need a grant in Git's local `info/forgra-copilot-trust.json`. Copilot uses its configured sandbox. Commands may run unsandboxed and project configuration can execute code. Ask User and Conservative Auto use Forgra's evaluator. Native Auto is unavailable. Full Access requires independent workflow-profile or chat authorization. Changes to an authorized profile or its role mapping can require reauthorization. Portable preferences carry no grants. The unified grammar is `forgra trust copilot grant repository|workflow-full-access|chat-full-access`; retired flag forms are rejected.

Trusted writable Copilot workflow steps and Default chats load skills from Copilot's native roots (project `.github/skills`, `.agents/skills`, `.claude/skills`; personal `~/.copilot/skills`, `~/.agents/skills`, `~/.claude/skills`). Forgra pins `SKILL.md` by SHA-256, verifies it before each execution, and inlines the verified contents into the prompt instead of a leading `/skill` token. Skill requests on restricted or read-only runs are rejected before launch.

Forgra checks the permission mode and tool policy when opening, loading and configuring a session. Conflicting setup notifications stop the run before submission even if the final response reports the expected settings.

A saved ACP session binds its provider, working directory, permission posture and selection. When resuming a paused question, Forgra sends the saved answer only for the matching request. If that attempt is interrupted after submission, the old question cannot trigger another automatic attempt. Inspect the transcript and retained files before explicitly retrying a workflow step or using `/fresh` in chat. Changing between restricted and writable chat starts a new native session with bounded transcript context. See [interactive controls](tui.md#copilot-chat-controls) and [workflow recovery](workflows.md#copilot-workflow-execution).

## Models and presets

Discovery opens a bounded session in a temporary directory without sending a model prompt. It requests session closure when advertised. Forgra uses the CLI's catalog, including enterprise and custom IDs. Cached selections survive a refresh failure. An unsupported explicit model or effort fails before submission.

The ranked pairs are Forgra's flagship and efficient catalog IDs (`gpt-6.3-astra` and `gpt-6-luna`) followed by `gpt-5.4` and `gpt-5.4-mini`. These are candidates, with no guarantee of availability. See [GitHub's model comparison](https://docs.github.com/en/copilot/reference/ai-models/model-comparison). A pair must be advertised and the chosen effort must be supported. Select an exact model manually for unranked catalogs. Use Auto only as an explicit CLI choice where available.

| Preset | Routine | Medium | High | Planning and highest |
| --- | --- | --- | --- | --- |
| Quality | Flagship medium | Flagship medium | Flagship high | Flagship high |
| Balance | Efficient low | Flagship low | Flagship medium | Flagship high |
| Cheap | Efficient low | Efficient low | Efficient high | Flagship low |

## Usage and limits

See [Copilot pricing](model-pricing.md#copilot). Harness Limits checks structured account windows first. It can issue the advertised informational `/usage` command in a background session. The loopback response started with `Session Usage` and included `Requests: 0 Premium (0s)`. Those fields cannot establish an account quota. Unknown formats show `Account limits unavailable` as an error, or a stale prior sample with its age. A stale cached reading keeps its value and age while only the `stale` status is shown as an error. The fallback account format and nonzero credit reconciliation are fixture-tested only.
