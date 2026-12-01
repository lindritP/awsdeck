# Plan

Re-planned on 2026-11-30: cloudeck is a general resource browser in the style of k9s. The project dashboard of v0.2
(and `.cloudeck.toml`) is gone; its building blocks live on as actions on resources.

## Requirements

| Area | Decision |
|---|---|
| Goal | General open-source AWS TUI in the style of k9s: works in any account, no configuration |
| What sets it apart | Tag views across services (with costs), safety (protected profiles, typed names, read-only, action log), fast and good-looking |
| Start page | A side bar of the services in groups with the number of resources, the first page of the selected one beside it |
| Navigation | `:` command line with suggestions and aliases, `/` filter, `enter` drills down (breadcrumbs), `d` details (structured, `J` for the raw AWS JSON), `o`/`O` sort, `space` + `=` compare two resources |
| Actions | Full set; `a` opens the menu of a resource, frequent ones have their own key. Dangerous ones need confirmation, the resource name typed on protected profiles |
| Large accounts | Pages of up to 1000 items, the next page loads when the list is scrolled to its end |
| Paid APIs | Cost Explorer only on request and cached on disk; Live Tail with a note on its price |
| Accounts | One profile and one region at a time; switch with `P` / `R`; SSO login from inside the tool |
| Stack | Rust, Ratatui, the official `aws-sdk-rust`; the AWS CLI for login, shells and the raw JSON |
| Distribution | GitHub releases and a Homebrew tap in this repository; MIT OR Apache-2.0; macOS and Linux |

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
| DynamoDB | Tables → items | delete an item |
| SQS | Queues | send a message, purge |
| SNS | Topics → subscriptions | publish, unsubscribe |
| EKS | Clusters → node groups | add to the kubeconfig, change the desired size |
| ELB | Load balancers → target groups → targets with their health | read only |
| Secrets Manager | Secrets | show, copy and change the value, rotate now |
| CloudFront | Distributions → invalidations | invalidate paths |

## Architecture

```
crates/cloudeck-core/     no terminal: settings, profiles, AWS access, the resource catalogue
  resource.rs            what every list shows: items with cells, details, actions, where Enter leads
  catalog.rs             the kinds of resources: names, aliases, columns
  services/              one module per AWS service: SDK calls → items, details, actions
  backend/               trait Backend → AwsBackend | DemoBackend (made-up data for --demo and tests)
crates/cloudeck/          the TUI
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
| 0.3 | CI on Linux only for pushes. Dashboard removed. The browser: service list, `:` commands, filter, sorting, drill-down, details with raw JSON, action menu, input forms, paging. EC2 and S3 with all their actions | done |
| 0.4 | Lambda, CloudWatch Logs (events, filter patterns, Live Tail), ECR, SSM (parameters, documents, Run Command history) | done |
| 0.5 | IAM, RDS, ECS, Route 53, AWS Backup, Cost Explorer | done |
| 0.6 | Tag views with costs per tag, compare, polish and speed | done; nothing was measured slow, so speed waits for a case |
| 1.0 | README with GIF, Homebrew | done: `brew install cloudeck` works from the tap in this repository |
| 1.1 | Focus border; DynamoDB, SQS, SNS, EKS, load balancers, Secrets Manager, CloudFront | done |

## Decisions of 0.5

- **Cost Explorer** lists are marked `paid` in the catalogue: the start page shows "on request" instead of counting
  them, they never reload on their own, and their answers are kept on disk (`~/.cache/cloudeck/costs/`, one file per
  profile, list and month) for 6 hours. `r` on a cost list asks again. There is no raw JSON for costs, since every
  `J` would cost a cent. Lists: by month (the last twelve) → by service of that month; by service (the current month
  and the one before); by tag (the active cost allocation tags) → by tag value. Amounts are unblended costs.
- **IAM**: Enter on a user or role shows its policies (attached managed ones, then inline ones); the access keys of a
  user are an action (`K`). The policies list shows the customer managed policies. Detaching a policy and
  deactivating or deleting a key are destructive (name typed); attaching a policy and activating a key are changes.
- **RDS**: database instances and their snapshots; Aurora clusters are not listed separately.
- **ECS**: items carry where their logs are (`Item::logs`) and where a shell goes (`Item::shell`): a service shows the
  log group of its first container with `awslogs`, a task its own stream; ECS Exec goes into the container that runs
  the Exec agent. Task definitions are read once per revision, as they never change. Lambda functions use
  `Item::logs` too.
- **Route 53**: records are created with CREATE (an existing record is never overwritten by accident), changed with
  UPSERT and deleted exactly as Route 53 has them at that moment. Alias records and records with a routing policy
  can only be deleted; the SOA and NS records of the zone apex not at all. Values are separated by commas; commas
  inside quotes belong to the value.
- **AWS Backup**: "back up now" starts a job for the resource of a recovery point or job, into the same vault with
  the same IAM role.

## Decisions of 0.6

- **Tags** come from the Resource Groups Tagging API (free): `:tag` → keys → values → resources, or straight
  `:tag Key=value`. A resource leads to its own list, filtered to its ID (`tags::locate` maps ARNs to kinds);
  resources cloudeck has no list for (AMIs, snapshots, VPCs, …) are shown but lead nowhere. Global resources (IAM,
  Route 53) are found only in us-east-1, as the API works per region.
- **Costs per tag**: `$` on a tag key opens the costs per value, on a value (or the resources of a value) the costs
  per service of that value in the current month, with the month before. Both are Cost Explorer lists, so paid and
  cached; a tag value in the cost lists leads to its resources. Costs need the tag activated as a cost allocation
  tag.
- **Compare**: `space` marks one resource (`◆`), `=` compares it with the selected one of the same kind: both
  details side by side, differing fields in the warning colour, `D` shows only those. The mark stays until it is
  removed or the account or region changes, so one resource can be compared with several.
- **Polish**: JSON (policy documents, raw JSON, outputs) is indented, wrapped and coloured everywhere; a `Deny` is
  red.
- **Start page** (decided with the owner after 0.6): a side bar with the kinds in groups (Compute, Storage & Data,
  Network, Operations, Security, Account) and their counts, and beside it the first page of the selected kind, which
  the start page reads anyway to count. `enter` opens that list at once with this page and reads it again. The side
  bar stays beside every view (the list open from it marked, a click opens another); `b` switches that off and on,
  for lists that need the width. Below 90 columns it is only on the start page and takes its whole width. The header is a bar (red for a protected profile);
  at the start a welcome screen with the logo shows where cloudeck connects to and stays until `enter`
  (the start page loads behind it); a list to start with (`cloudeck ec2`) skips it, and switching profile or region
  does not show it again.

## Name and logo

- **Renamed from awsdeck to cloudeck** (decided with the owner after 0.6): crates `cloudeck` and `cloudeck-core`,
  the binary, the settings in `~/.config/cloudeck/`, the environment variables `CLOUDECK_CONFIG` and
  `CLOUDECK_READ_ONLY`, the GitHub repository `lindritP/cloudeck`. Both crate names were free on crates.io.
- **Logo**: big block letters with a shadow (`crates/cloudeck/src/logo.rs`), `clou` in the text colour and `deck` in
  the accent, the `d` belonging to `deck`. It is on the welcome screen, at the top of the help (which scrolls now)
  and in `cloudeck --version`; narrower than 66 columns a two-line version takes its place. The README shows it as
  SVG (`docs/logo-dark.svg`, `docs/logo-light.svg`), drawn from the same letters.

## Decisions of 1.0

- **Homebrew** from this repository instead of a separate `homebrew-tap` repository (the owner's choice):
  `brew tap lindritP/cloudeck https://github.com/lindritP/cloudeck`, `brew trust lindritp/cloudeck` (Homebrew 7 loads
  formulae of other taps only once trusted, a separate tap repository would need it too), then `brew install cloudeck`.
  The workflow "Homebrew" checks exactly that on macOS and Linux after every release. The release
  workflow writes `Formula/cloudeck.rb` with its own token, so no second repository and no personal token. The formula
  points at prebuilt archives (macOS arm64 and Intel, Linux x86_64 and arm64, built on Ubuntu 22.04 for an older
  glibc): built from source, `brew install` would compile the whole AWS SDK.
- **No crates.io** for now (the owner's choice); `cargo install --git` works instead.
- **The GIF** is rendered by GitHub Actions with vhs from `docs/demo.tape` and the demo data, so nothing needs to be
  installed locally.

## Decisions of 1.1

- **Focus**: the view that has the keys has its border in the accent colour; the side bar has it only on the start
  page.
- **Seven more services** (the owner's choice): DynamoDB, SQS, SNS, EKS, load balancers (ELBv2), Secrets Manager and
  CloudFront, in the side bar groups Compute, Storage & Data, Network, a new group Messaging, and Security.
- **What is not read on its own**: DynamoDB items come from Scan, which costs read capacity, so that list is not
  reloaded automatically. SQS messages are not shown at all: receiving a message hides it from the consumers and
  counts towards its dead-letter queue. Secret values are read only on `v` or `c`, like SecureString parameters.
- **Lists with a request per row** (queue attributes, topic attributes, cluster, node group and table details, target
  health) send those requests at the same time (`services::each`).
- **The kubeconfig** is written by `aws eks update-kubeconfig`, so it looks exactly as the AWS CLI would write it; it
  changes a local file, nothing in AWS, so it needs no confirmation.
- **CloudFront** is global: its client always goes to us-east-1, like Cost Explorer.

## Testing

The app is a state machine (`App::update`: message in, effects out), tested without AWS or a terminal. Screens are
tested with `ratatui::backend::TestBackend` and `insta` snapshots, with fixed data and a fixed clock.

## Risks

- "AWS" in the name: resolved by the rename to cloudeck.
- Full actions in production: protected profiles need the name typed, read-only mode blocks all changes.
- Logs of Docker containers come through SSM Run Command: polled, not streamed, and visible in the command history.
