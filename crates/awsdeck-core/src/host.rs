//! The shell script that awsdeck runs on the server through SSM, and reading its output.
//!
//! No double curly braces in the scripts: SSM would take them for parameters. That is why Docker prints `--format json`
//! instead of a Go template.

use serde::Deserialize;

use crate::model::{Container, Host, LogLine, Usage};

pub const STATUS_SCRIPT: &str = r#"echo "uptime $(cut -d' ' -f1 /proc/uptime)"
echo "load $(cut -d' ' -f1-3 /proc/loadavg)"
free -b | awk '/^Mem:/ {print "mem", $2, $3, $7}'
df -B1 --output=size,used,avail / | awk 'NR==2 {print "disk", $1, $2, $3}'
if command -v dnf >/dev/null 2>&1; then echo "reboot $(dnf needs-restarting -r 2>&1 | grep -i -m1 reboot)"; fi
echo "--- ps"
docker ps -a --no-trunc --format json
echo "--- stats"
docker stats --no-stream --no-trunc --format json
"#;

/// SSM returns at most 24,000 characters of output. Logs are cut at the start, so the newest lines stay.
const LOG_BYTES: u32 = 20_000;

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

/// Reads the output of [`STATUS_SCRIPT`]. Lines it does not understand are skipped.
pub fn parse_status(output: &str, compose_project: Option<&str>) -> Host {
    let mut host = Host::default();
    let mut section = "";
    let mut stats = Vec::new();
    for line in output.lines() {
        if let Some(name) = line.strip_prefix("--- ") {
            section = name;
            continue;
        }
        match section {
            "ps" => {
                if let Ok(ps) = serde_json::from_str::<PsLine>(line) {
                    host.containers.push(container(ps));
                }
            }
            "stats" => {
                if let Ok(line) = serde_json::from_str::<StatsLine>(line) {
                    stats.push(line);
                }
            }
            _ => read_system_line(&mut host, line),
        }
    }
    if let Some(project) = compose_project {
        host.containers
            .retain(|c| c.project.as_deref() == Some(project));
    }
    for container in &mut host.containers {
        if let Some(stat) = stats.iter().find(|s| s.name == container.name) {
            container.cpu = Some(stat.cpu_perc.clone());
            container.memory = stat.mem_usage.split(" / ").next().map(ToOwned::to_owned);
        }
    }
    host.containers.sort_by(|a, b| a.label().cmp(b.label()));
    host
}

fn read_system_line(host: &mut Host, line: &str) {
    let Some((key, rest)) = line.split_once(' ') else {
        return;
    };
    let numbers: Vec<u64> = rest
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    match (key, numbers.as_slice()) {
        ("uptime", _) => {
            host.uptime_secs = rest.split('.').next().and_then(|s| s.trim().parse().ok());
        }
        ("load", _) => host.load = Some(rest.trim().to_owned()),
        ("mem", &[total, used, available]) => {
            host.memory = Some(Usage {
                total,
                used,
                available,
            })
        }
        ("disk", &[total, used, available]) => {
            host.disk = Some(Usage {
                total,
                used,
                available,
            })
        }
        ("reboot", _) => {
            let text = rest.to_lowercase();
            host.reboot_required =
                if text.contains("not be necessary") || text.contains("not necessary") {
                    Some(false)
                } else if text.contains("required") {
                    Some(true)
                } else {
                    None
                };
        }
        _ => {}
    }
}

fn container(ps: PsLine) -> Container {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = r#"uptime 1123456.78
load 0.08 0.12 0.10
mem 1983512576 812000000 1050000000
disk 32196526080 12884901888 19311624192
reboot Reboot is required to fully utilize these updates.
--- ps
{"Command":"\"caddy run\"","Image":"caddy:2.11.7-alpine","Labels":"com.docker.compose.project=fliesen-office,com.docker.compose.service=caddy","Names":"fliesen-office-caddy-1","State":"running","Status":"Up 3 days"}
{"Image":"111122223333.dkr.ecr.eu-central-1.amazonaws.com/invoice-backend:06a9078b","Labels":"com.docker.compose.service=backend,com.docker.compose.project=fliesen-office","Names":"fliesen-office-backend-1","State":"running","Status":"Up 3 days (healthy)"}
{"Image":"postgres:18.6","Labels":"com.docker.compose.project=fliesen-office,com.docker.compose.service=postgres","Names":"fliesen-office-postgres-1","State":"running","Status":"Up 3 days (unhealthy)"}
{"Image":"other:1","Labels":"com.docker.compose.project=else,com.docker.compose.service=x","Names":"else-x-1","State":"exited","Status":"Exited (0) 2 weeks ago"}
not json
--- stats
{"CPUPerc":"0.52%","MemUsage":"310.5MiB / 1GiB","Name":"fliesen-office-backend-1"}
"#;

    #[test]
    fn reads_the_system() {
        let host = parse_status(OUTPUT, None);
        assert_eq!(host.uptime_secs, Some(1_123_456));
        assert_eq!(host.load.as_deref(), Some("0.08 0.12 0.10"));
        assert_eq!(host.memory.unwrap().used, 812_000_000);
        assert_eq!(host.disk.unwrap().percent_used(), 40);
        assert_eq!(host.reboot_required, Some(true));
    }

    #[test]
    fn reads_the_containers() {
        let host = parse_status(OUTPUT, Some("fliesen-office"));
        let names: Vec<&str> = host.containers.iter().map(Container::label).collect();
        assert_eq!(names, ["backend", "caddy", "postgres"]);

        let backend = &host.containers[0];
        assert_eq!(backend.health.as_deref(), Some("healthy"));
        assert_eq!(backend.image_tag(), Some("06a9078b"));
        assert_eq!(backend.cpu.as_deref(), Some("0.52%"));
        assert_eq!(backend.memory.as_deref(), Some("310.5MiB"));
        assert!(backend.is_ok());

        assert_eq!(host.containers[1].health, None);
        assert!(!host.containers[2].is_ok());
    }

    #[test]
    fn all_containers_without_a_project() {
        assert_eq!(parse_status(OUTPUT, None).containers.len(), 4);
    }

    #[test]
    fn reboot_not_needed_or_unknown() {
        let host = parse_status(
            "reboot No core libraries or services have been updated since boot-up.\n",
            None,
        );
        assert_eq!(host.reboot_required, None);
        let host = parse_status("reboot Reboot should not be necessary.\n", None);
        assert_eq!(host.reboot_required, Some(false));
    }

    #[test]
    fn status_script_has_no_ssm_parameters() {
        assert!(!STATUS_SCRIPT.contains("{{"));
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
