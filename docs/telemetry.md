# KingsCode Telemetry & Privacy

KingsCode includes **strictly opt-in**, daemon-owned anonymous product telemetry modeled after Orca and T3 Code. Nothing is sent unless you explicitly choose to opt in during first-run onboarding or in **Settings → About → Privacy & Telemetry**.

## Summary

- **Default state:** Strict opt-in (`consent = "unset"`). Zero telemetry leaves your machine until you opt in.
- **Anonymous identity:** A randomly generated local UUID is hashed with SHA-256 (`installIdHash`). Only the hash is ever sent, and PostHog person profiles are disabled (`$process_person_profile: false`).
- **Transport:** Collected and batched exclusively by the Rust daemon (`crates/daemon/src/telemetry.rs`), never by the webview.
- **Settings & replay:** Toggle anytime in **Settings → About → Privacy & Telemetry**, or replay the onboarding dialog from **Settings → About → Welcome page**.

## What Is Collected (Only When Opted In)

Every event includes common metadata: `app_version`, `release_channel`, `os`, `arch`, `protocol_version`, `$lib`, `$lib_version`, and `$process_person_profile: false`.

| Event                                                                                           | Properties                                                                                                                                                                                                                                                                                                                                         |
| ----------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `app.started`                                                                                   | `configured_agents_count`, `installed_agents_count`, `project_count`                                                                                                                                                                                                                                                                               |
| `app.session_ended`                                                                             | `uptime_secs`                                                                                                                                                                                                                                                                                                                                      |
| `provider.turn.completed`                                                                       | `provider_kind`, `agent_id` (built-in allowlist or `"custom"`), `model` (sanitized slug or `"custom"`), `runtime_mode`, `interaction_mode`, `workspace_mode`, `outcome`, `stop_reason` (allowlist), `failure_class`, `duration_ms`, `input_tokens`, `output_tokens`, `context_used_tokens`, `context_window_tokens`, `cost_usd`, `tool_call_count` |
| `thread.created`                                                                                | `workspace_mode`, `provider_kind`, `agent_id`, `is_fork`, `is_side_chat`                                                                                                                                                                                                                                                                           |
| `feature.used`                                                                                  | `feature` (`checkpoint_rollback`, `git_commit`, `git_push`, `pr_created`, `pr_checkout`, `preview_opened`, `terminal_opened`, `usage_limit_auto_resume`)                                                                                                                                                                                           |
| `onboarding.started` / `onboarding.step_viewed` / `onboarding.completed` / `onboarding.skipped` | `step` (`welcome`, `agents`, `project`, `telemetry`), `mode` (`first_run`, `replay`)                                                                                                                                                                                                                                                               |

## What Is Never Collected

KingsCode enforces closed-schema Rust types and strict sanitizers so the following never leave your machine:

- User prompts, agent replies, code, diffs, or file contents
- File paths, workspace directories, repository names, or branch names
- Custom local agent binary names or arguments (collapsed to `"custom"`)
- Terminal output, secrets, API keys, or raw OS error strings

## Environment Overrides

The following environment variables always override UI consent and force telemetry **off**:

1. `DO_NOT_TRACK=1` (or `true` / `yes`)
2. `KINGSCODE_TELEMETRY_ENABLED=false` (or `0` / `no`) or `KINGSCODE_TELEMETRY_DISABLED=1` (or `true` / `yes`)
3. Standard CI environment variables (`CI`, `GITHUB_ACTIONS`, `BUILDKITE`, `CIRCLECI`, `GITLAB_CI`, `JENKINS_URL`, `TF_BUILD`)

## Configuring the Ingestion Endpoint

The daemon sends batches in PostHog `/batch/` JSON format. Configure the target at build time or runtime:

- `KINGSCODE_POSTHOG_API_KEY`: PostHog project API key, or the Cloudflare Worker's `INGEST_TOKEN` when routing through the ingest proxy
- `KINGSCODE_TELEMETRY_ENDPOINT`: Full batch URL override (takes precedence, e.g. your Cloudflare Worker `https://ingest.example.com/batch/`)
- `KINGSCODE_POSTHOG_HOST`: Base PostHog host (defaults to `https://us.i.posthog.com/batch/` when an API key is provided without an explicit endpoint)
- `KINGSCODE_RELEASE_CHANNEL`: Optional release channel tag (`dev` / `stable` fallback)

If neither an endpoint/host nor an API key is configured, telemetry silently no-ops even if opted in.

For deploying the included hybrid **Cloudflare Worker + D1 + PostHog** proxy, see [`workers/telemetry-ingest/README.md`](../workers/telemetry-ingest/README.md).
