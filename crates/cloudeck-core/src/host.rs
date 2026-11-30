//! Shell scripts that cloudeck runs on an instance through SSM, and reading their output.
//!
//! No double curly braces in the scripts: SSM would take them for parameters. That is why Docker prints `--format json`
//! instead of a Go template.

use serde::Deserialize;

use crate::model::LogLine;

/// The containers with their resource use.
pub const CONTAINERS_SCRIPT: &str = r#"if ! command -v docker >/dev/null 2>&1; then echo "--- no docker"; exit 0; fi
echo "--- ps"
docker ps -a --no-trunc --format json
echo "--- stats"
docker stats --no-stream --no-trunc --format json
"#;

/// SSM returns at most 24,000 characters of output. Logs are cut at the start, so the newest lines stay.
const LOG_BYTES: u32 = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    /// Compose service name, e.g. `backend`.
    pub service: Option<String>,
    pub project: Option<String>,
    pub image: String,
    /// `running`, `exited`, `restarting`, …
    pub state: String,
    /// What `docker ps` shows, e.g. `Up 2 days (healthy)`.
    pub status: String,
    /// `healthy`, `unhealthy` or `starting`, if the container has a health check.
    pub health: Option<String>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
    /// The line of `docker ps`.
    pub raw: String,
}

impl Container {
    pub fn is_ok(&self) -> bool {
        self.state == "running" && self.health.as_deref() != Some("unhealthy")
    }
}

/// Whether `name` (of a container or user) can go into a shell command as it is.
pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// `docker logs` of one container: the last lines, or everything after `since` (Unix time with nanoseconds).
pub fn logs_script(container: &str, since: Option<&str>) -> Result<String, String> {
    if !is_safe_name(container) {
        return Err(format!("unexpected container name {container:?}"));
    }
    let range = match since {
        Some(since) if since.chars().all(|c| c.is_ascii_digit() || c == '.') => {
            format!("--since {since}")
        }
        Some(since) => return Err(format!("unexpected time {since:?}")),
        None => "--tail 300".to_owned(),
    };
    Ok(format!(
        "docker logs --timestamps {range} {container} 2>&1 | tail -c {LOG_BYTES}"
    ))
}

pub fn parse_logs(output: &str) -> Vec<LogLine> {
    let mut lines = output.lines();
    // `tail -c` may have cut the first line
    if output.len() as u32 >= LOG_BYTES {
        lines.next();
    }
    lines.map(LogLine::parse).collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PsLine {
    names: String,
    image: String,
    state: String,
    status: String,
    #[serde(default)]
    labels: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StatsLine {
    name: String,
    #[serde(rename = "CPUPerc")]
    cpu_perc: String,
    mem_usage: String,
}

/// Reads the output of [`CONTAINERS_SCRIPT`]; `Err` if the instance has no Docker.
pub fn parse_containers(output: &str) -> Result<Vec<Container>, String> {
    let mut containers = Vec::new();
    let mut stats = Vec::new();
    let mut section = "";
    for line in output.lines() {
        if let Some(name) = line.strip_prefix("--- ") {
            if name == "no docker" {
                return Err("Docker is not installed on this instance".into());
            }
            section = name;
            continue;
        }
        match section {
            "ps" => {
                if let Ok(ps) = serde_json::from_str::<PsLine>(line) {
                    containers.push(container(ps, line));
                }
            }
            "stats" => {
                if let Ok(line) = serde_json::from_str::<StatsLine>(line) {
                    stats.push(line);
                }
            }
            _ => {}
        }
    }
    for container in &mut containers {
        if let Some(stat) = stats.iter().find(|s| s.name == container.name) {
            container.cpu = Some(stat.cpu_perc.clone());
            container.memory = stat.mem_usage.split(" / ").next().map(ToOwned::to_owned);
        }
    }
    containers.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(containers)
}

fn container(ps: PsLine, raw: &str) -> Container {
    let label = |key: &str| {
        ps.labels
            .split(',')
            .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
            .map(ToOwned::to_owned)
    };
    let health = ["unhealthy", "healthy", "health: starting"]
        .into_iter()
        .find(|word| ps.status.contains(&format!("({word})")))
        .map(|word| word.trim_start_matches("health: ").to_owned());
    Container {
        service: label("com.docker.compose.service"),
        project: label("com.docker.compose.project"),
        name: ps.names,
        image: ps.image,
        state: ps.state,
        status: ps.status,
        health,
        cpu: None,
        memory: None,
        raw: raw.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = r#"--- ps
{"Image":"caddy:2.11.7-alpine","Labels":"com.docker.compose.project=shop,com.docker.compose.service=caddy","Names":"shop-caddy-1","State":"running","Status":"Up 3 days"}
{"Image":"registry/api:06a9078b","Labels":"com.docker.compose.service=api,com.docker.compose.project=shop","Names":"shop-api-1","State":"running","Status":"Up 3 days (healthy)"}
{"Image":"postgres:18.6","Labels":"","Names":"db","State":"running","Status":"Up 3 days (unhealthy)"}
not json
--- stats
{"CPUPerc":"0.52%","MemUsage":"310.5MiB / 1GiB","Name":"shop-api-1"}
"#;

    #[test]
    fn reads_the_containers() {
        let containers = parse_containers(OUTPUT).unwrap();
        let names: Vec<&str> = containers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["db", "shop-api-1", "shop-caddy-1"]);
        let api = &containers[1];
        assert_eq!(api.service.as_deref(), Some("api"));
        assert_eq!(api.health.as_deref(), Some("healthy"));
        assert_eq!(api.cpu.as_deref(), Some("0.52%"));
        assert_eq!(api.memory.as_deref(), Some("310.5MiB"));
        assert!(api.raw.starts_with('{'));
        assert!(!containers[0].is_ok());
    }

    #[test]
    fn says_when_there_is_no_docker() {
        assert!(parse_containers("--- no docker\n").is_err());
    }

    #[test]
    fn scripts_have_no_ssm_parameters() {
        assert!(!CONTAINERS_SCRIPT.contains("{{"));
    }

    #[test]
    fn logs_script_accepts_only_safe_input() {
        assert_eq!(
            logs_script("app-web-1", None).unwrap(),
            "docker logs --timestamps --tail 300 app-web-1 2>&1 | tail -c 20000"
        );
        assert!(
            logs_script("app-web-1", Some("1764511200.000000001"))
                .unwrap()
                .contains("--since 1764511200.000000001")
        );
        assert!(logs_script("web; rm -rf /", None).is_err());
        assert!(logs_script("-v", None).is_err());
        assert!(logs_script("web", Some("now; reboot")).is_err());
    }

    #[test]
    fn cut_logs_lose_their_first_line() {
        let long = format!("{}\nlast", "x".repeat(LOG_BYTES as usize));
        let lines = parse_logs(&long);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "last");
    }
}
