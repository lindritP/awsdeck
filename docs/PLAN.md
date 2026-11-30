# Plan

Decided on 2026-11-30. Update this file when a decision changes.

## Requirements

| Area | Decision |
|---|---|
| Goal | General open-source AWS TUI: the start page is a **project dashboard**, below it a k9s-style resource browser |
| Project knowledge | Detect what can be detected (tags, SSM, `docker compose ls`); the rest comes from `.awsdeck.toml` in the project's repo |
| Stack | Rust, Ratatui 0.30, crossterm, tokio, the official `aws-sdk-rust` |
| Actions | Full set, guarded by type-to-confirm, `--read-only`, protected profiles and an action log |
| Accounts | One profile and one region active at a time; switch with `P` / `R`; SSO login from inside the tool |
| Logs | Docker hosts through SSM (`docker logs`), Lambda/ECS through CloudWatch Live Tail |
| UI | English, dashboard tiles, `:` commands, `/` filter, mouse, themes, auto-refresh, warnings |
| Extras | `--demo` with made-up data; AI chat later |
| Distribution | GitHub, Homebrew tap, crates.io; MIT OR Apache-2.0; macOS and Linux |

## Architecture

```
crates/awsdeck-core/     headless: config, AWS access, models, cache, actions, warning rules
  backend/               trait Backend -> AwsBackend (real) | DemoBackend (fixtures)
  project/               detect the project, read .awsdeck.toml
  resources/             registry: list/describe/actions per resource
  audit/                 action log (JSONL)
crates/awsdeck/          the TUI binary
  app.rs                 event loop: key/mouse/tick/results -> message -> update -> render
  views/                 dashboard, list, detail, logs, confirm, profile_picker, help
  theme/                 catppuccin, nord, gruvbox, dracula, terminal
```

Rules:

- AWS calls never block the UI. They run as tokio tasks and send their results back over a channel.
- Everything goes through the `Backend` trait, so the demo mode and the tests need no AWS account.
- For `aws sso login`, an SSM shell or a container shell the TUI is suspended, the terminal handed over and restored
  afterwards.
- Runtime needs: AWS CLI v2 and session-manager-plugin for login and shell, `tofu`/`terraform` for the drift check.
  The tool checks for them at start and says what is missing.

## Project file

```toml
[project]
name    = "Fliesen Office"
profile = "fliesen"
region  = "eu-central-1"
tag     = { key = "Project", value = "fliesen-office" }

[server]
instance = { tag = "Name=fliesen-office" }
run_as   = "ec2-user"

[deploy]
ssm_document     = "fliesen-office-deploy"
parameter        = "ReleaseId"
ecr_repositories = ["invoice-backend", "invoice-frontend"]

[health]
url         = "https://app.example.com/api/actuator/health"
expect_body = "UP"
dns         = { name = "app.example.com", expect = "elastic-ip" }

[backups]
s3               = { bucket = "<bucket>", prefix = "backups/db/daily/", max_age = "26h" }
aws_backup_vault = "fliesen-office"

[settings]
parameter_path = "/fliesen-office/prod"

[infra]
dir  = "infra"
tool = "tofu"

[[actions]]
name    = "Run DB backup now"
ssm     = "systemctl start fliesen-office-backup"
confirm = "simple"
```

Global settings live in `~/.config/awsdeck/config.toml`: theme, `protected_profiles`, refresh intervals, `read_only`.

## How each feature works

| Feature | Implementation |
|---|---|
| Server | EC2 state, SSM online, CPU (CloudWatch). Memory, disk, uptime and pending reboot (`dnf needs-restarting -r`) through SSM |
| Containers | `docker compose ps` and `docker stats` through SSM. Logs with `docker logs --tail --since`, polled every few seconds (24,000 characters per call at most) |
| Deployments | Running commit from `docker inspect`, matched with ECR by digest. History from `ListCommands`. Redeploy: pick a tag, confirm, `SendCommand` |
| Backups | Newest object under the S3 prefix (age, size), plus AWS Backup jobs and recovery points |
| App health | HTTP check, expiry of the TLS certificate, DNS record points to the Elastic IP |
| Costs | Cost Explorer (us-east-1) by service and project tag. Cached on disk, since every request costs 1 cent. Reload by hand only, with "as of ..." |
| Parameter Store | Names and types. Values only on a key press and masked. Change with masked input, then the hint "redeploy needed" |
| Shell | `s` opens a shell on the server, `S` one in the selected container (`AWS-StartInteractiveCommand` + `docker exec`) |
| S3 / ECR | Browse, versions, download, upload, delete, Glacier restore. Images with scan findings and a "deployed" mark |
| Infra drift | `tofu plan -detailed-exitcode` as a child process, started by hand. Exit code 2 means drift and raises a warning |
| Warnings | Backup older than 26 h, failed backup job, certificate expires in under 14 days, container not healthy, SSM offline, disk above 85 %, reboot pending, drift |

## Phases

| Version | Content | Done when |
|---|---|---|
| 0 - Setup | Repo, workspace, CI, licence files | `cargo run` shows an empty TUI, CI is green |
| 0.1 - Foundation | Async event loop, mouse, themes, config, profile picker + SSO login, header (account, region, PROTECTED/READ-ONLY), confirmation rules and action log (core), demo backend, snapshot tests | `awsdeck --demo` runs. With an expired SSO session the login starts and the app continues afterwards |
| 0.2 - Project dashboard | Tiles for server, containers + logs, shell, health, backups, deployments + redeploy, warnings, auto-refresh. The confirm dialog, with the first action that needs it (redeploy) | A small EC2 + Docker Compose project can be run day to day without the console |
| 0.3 - Operations | Costs, Parameter Store, infra drift, custom `[[actions]]` | A password change works entirely in the TUI (change the parameter, redeploy) |
| 0.4 - Browser I | Resource registry, `:` commands, filter, detail view. EC2/SG, S3, ECR, SSM, Backup | Works in an account without `.awsdeck.toml` |
| 0.5 - Browser II | CloudWatch (metrics, alarms, Live Tail), IAM, Lambda, RDS, ECS, Route 53 | All twelve services are covered |
| 1.0 - Release | README with GIF (vhs + demo mode), docs, `cargo-dist` to GitHub Releases, Homebrew tap and crates.io | `brew install lindritP/tap/awsdeck` works |
| later | AI chat (read-only tools) | |

## Testing

State is unit-tested (`update` as a pure function), screens with `ratatui::backend::TestBackend` and `insta`
snapshots. Integration tests against moto are optional.

## Risks

- Compile time and binary size: the Rust SDK is many large crates. Only the needed features, `lto` and `strip` in
  release builds.
- "AWS" in the name: AWS's trademark guidelines discourage it. Common for small open-source tools, but a rename may
  become necessary.
- Full actions on production: profiles listed in `protected_profiles` need an extra confirmation.
- Logs through SSM are polled, not streamed. Good enough for Docker hosts, and no agent is needed on the server.
