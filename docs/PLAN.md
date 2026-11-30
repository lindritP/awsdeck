# Plan

Re-planned on 2026-11-30: awsdeck is a general resource browser in the style of k9s. The project dashboard of v0.2
(and `.awsdeck.toml`) is gone; its building blocks live on as actions on resources.

## Requirements

| Area | Decision |
|---|---|
| Goal | General open-source AWS TUI in the style of k9s: works in any account, no configuration |
| What sets it apart | Tag views across services (with costs), safety (protected profiles, typed names, read-only, action log), fast and good-looking |
| Start page | The list of services with the number of resources |
| Navigation | `:` command line with suggestions and aliases, `/` filter, `enter` drills down (breadcrumbs), `d` details (structured, `J` for the raw AWS JSON), `o`/`O` sort, `space` + `=` compare two resources |
| Actions | Full set; `a` opens the menu of a resource, frequent ones have their own key. Dangerous ones need confirmation, the resource name typed on protected profiles |
| Large accounts | Pages of up to 1000 items, the next page loads when the list is scrolled to its end |
| Paid APIs | Cost Explorer only on request and cached on disk; Live Tail with a note on its price |
| Accounts | One profile and one region at a time; switch with `P` / `R`; SSO login from inside the tool |
| Stack | Rust, Ratatui, the official `aws-sdk-rust`; the AWS CLI for login, shells and the raw JSON |
| Distribution | GitHub, Homebrew tap, crates.io; MIT OR Apache-2.0; macOS and Linux |

## Services

| Service | Views | Actions |
|---|---|---|
| EC2 | Instances, Volumes, Elastic IPs, Security Groups → rules | start, stop, reboot, terminate, shell (SSM), Docker containers → logs and shell (SSM), add and remove rules, snapshot, release, delete |
| S3 | Buckets → folders → objects → versions | download, upload, delete, restore a version, presigned URL |
| Lambda | Functions → aliases, logs | invoke, logs |
| CloudWatch Logs | Groups → streams → events | search, Live Tail, retention, delete |
| ECR | Repositories → images | scan findings, delete, copy the pull command |
| IAM | Users, roles, policies → document | deactivate and delete access keys, attach and detach policies |
| RDS | Databases → snapshots | start, stop, reboot, snapshot |
| ECS | Clusters → services → tasks | force a new deployment, change the desired count, stop a task, exec shell, logs |
| SSM | Parameters, documents, command history | show (masked) and change parameters, run a document |
| Route 53 | Zones → records | create, change, delete records |
| AWS Backup | Vaults → recovery points, jobs | start a backup now |
| Cost Explorer | by service, month and tag | read only, cached |

## Architecture

```
crates/awsdeck-core/     no terminal: settings, profiles, AWS access, the resource catalogue
  resource.rs            what every list shows: items with cells, details, actions, where Enter leads
  catalog.rs             the kinds of resources: names, aliases, columns
  services/              one module per AWS service: SDK calls → items, details, actions
  backend/               trait Backend → AwsBackend | DemoBackend (made-up data for --demo and tests)
crates/awsdeck/          the TUI
  app/                   state machine: message in, effects out; a stack of views
  ui/                    drawing
```

- AWS calls never block the UI: they run as tokio tasks and send their results back with the ID of the view that
  asked, so an answer for a view that was closed is dropped.
- The raw JSON comes from the AWS CLI (`aws ec2 describe-instances --output json`): the Rust SDK cannot give back
  AWS's own JSON, and the CLI is needed for login and shells anyway.
- The SDK crates are large (`aws-sdk-ec2` alone takes 90 s to compile); CI caches them and runs on macOS only weekly
  and for releases.

## Phases

| Version | Content | Done when |
|---|---|---|
| 0.1 | Foundation: event loop, profiles, SSO login, themes, settings, demo backend | done |
| 0.2 | Project dashboard | done, replaced by the browser in 0.3 |
| 0.3 | CI on Linux only for pushes. Dashboard removed. The browser: service list, `:` commands, filter, sorting, drill-down, details with raw JSON, action menu, input forms, paging. EC2 and S3 with all their actions | Instances and buckets can be browsed in any account, a shell opened and files downloaded |
| 0.4 | Lambda, CloudWatch Logs, ECR, SSM | Logs and parameters without the console |
| 0.5 | IAM, RDS, ECS, Route 53, AWS Backup, Cost Explorer | All twelve services |
| 0.6 | Tag views with costs per tag, compare, polish and speed | `:tag Project=…` shows a whole project |
| 1.0 | README with GIF, Homebrew, crates.io | `brew install lindritP/tap/awsdeck` works |

## Testing

The app is a state machine (`App::update`: message in, effects out), tested without AWS or a terminal. Screens are
tested with `ratatui::backend::TestBackend` and `insta` snapshots, with fixed data and a fixed clock.

## Risks

- "AWS" in the name: AWS's trademark guidelines discourage it; a rename may become necessary.
- Full actions in production: protected profiles need the name typed, read-only mode blocks all changes.
- Logs of Docker containers come through SSM Run Command: polled, not streamed, and visible in the command history.
