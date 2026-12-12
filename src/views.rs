//! What Lookout shows of a target: for a computer the suite's own command lines, for a cluster
//! kubectl's lists. Each view is a command line and a plain function from its output to a table.

use crate::command::{self, kubectl_argv, ssh_argv};
use crate::targets::{Cloud, Kind, Target};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    Overview,
    Processes,
    Disk,
    Network,
    Startup,
    Findings,
    Nodes,
    Pods,
    Deployments,
    Events,
    Services,
    Tasks,
    ContainerApps,
    CloudRun,
    Servers,
}

impl View {
    pub fn name(self) -> &'static str {
        match self {
            View::Overview => "Overview",
            View::Processes => "Processes",
            View::Disk => "Disk",
            View::Network => "Network",
            View::Startup => "Startup",
            View::Findings => "Findings",
            View::Nodes => "Nodes",
            View::Pods => "Pods",
            View::Deployments => "Deployments",
            View::Events => "Events",
            View::Services => "Services",
            View::Tasks => "Tasks",
            View::ContainerApps => "Container Apps",
            View::CloudRun => "Cloud Run",
            View::Servers => "Servers",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            View::Overview => "overview",
            View::Processes => "processes",
            View::Disk => "disk",
            View::Network => "network",
            View::Startup => "startup",
            View::Findings => "findings",
            View::Nodes => "nodes",
            View::Pods => "pods",
            View::Deployments => "deployments",
            View::Events => "events",
            View::Services => "services",
            View::Tasks => "tasks",
            View::ContainerApps => "containerapps",
            View::CloudRun => "cloudrun",
            View::Servers => "servers",
        }
    }

    pub fn from_key(k: &str) -> Option<View> {
        ALL.into_iter().find(|v| v.key() == k)
    }
}

pub const ALL: [View; 15] = [
    View::Overview,
    View::Processes,
    View::Disk,
    View::Network,
    View::Startup,
    View::Findings,
    View::Nodes,
    View::Pods,
    View::Deployments,
    View::Events,
    View::Services,
    View::Tasks,
    View::ContainerApps,
    View::CloudRun,
    View::Servers,
];

pub fn views_for(kind: &Kind) -> &'static [View] {
    match kind {
        Kind::Ssh { .. } => &[
            View::Overview,
            View::Processes,
            View::Disk,
            View::Network,
            View::Startup,
            View::Findings,
        ],
        Kind::Kube { .. } => &[View::Nodes, View::Pods, View::Deployments, View::Events],
        Kind::Ecs { .. } => &[View::Services, View::Tasks],
        Kind::Cloud { cloud, .. } => match cloud {
            Cloud::Azure => &[View::ContainerApps],
            Cloud::Google => &[View::CloudRun],
            Cloud::Stackit => &[View::Servers],
        },
    }
}

/// The overview's script: who the machine is, how busy, and which of the suite's command lines it
/// has. Only reads.
pub const OVERVIEW: &str = "uname -snrm; uptime; \
     for c in redline-cli rustdu-cli relay-cli ignition-cli scout-cli; do command -v \"$c\" >/dev/null 2>&1 \
     && echo \"$c: installed\" || echo \"$c: not installed\"; done";

/// The command line for one view of one target. Never `--args`: command lines stay on the target.
pub fn argv(t: &Target, view: View, control: &Path) -> Result<Vec<String>, String> {
    match &t.kind {
        Kind::Ssh { host, via } => {
            let via = via.as_deref();
            Ok(match view {
                View::Overview => command::ssh_script_argv(host, via, control, OVERVIEW),
                View::Processes => ssh_argv(
                    host,
                    via,
                    control,
                    &["redline-cli", "--json", "--sort", "cpu", "-n", "200"],
                ),
                View::Disk => ssh_argv(host, via, control, &["rustdu-cli", "--json", "--volumes"]),
                View::Network => {
                    ssh_argv(host, via, control, &["relay-cli", "--json", "-n", "300"])
                }
                View::Startup => ssh_argv(host, via, control, &["ignition-cli", "--json"]),
                View::Findings => ssh_argv(host, via, control, &["scout-cli", "--json"]),
                _ => return Err(format!("{} is not a view of a computer", view.name())),
            })
        }
        Kind::Kube { context } => {
            let what = match view {
                View::Nodes => "nodes",
                View::Pods => "pods",
                View::Deployments => "deployments",
                View::Events => "events",
                _ => return Err(format!("{} is not a view of a cluster", view.name())),
            };
            let mut args = vec!["get", what];
            if view != View::Nodes {
                args.push("--all-namespaces");
            }
            args.extend(["-o", "json"]);
            kubectl_argv(context, &args)
        }
        Kind::Ecs { .. } => Err("an ECS view is asked in steps: see ecs::fetch".into()),
        Kind::Cloud {
            cloud,
            scope,
            place,
        } => {
            if !views_for(&t.kind).contains(&view) {
                return Err(format!("{} is not a view of this target", view.name()));
            }
            command::cloud_argv(*cloud, scope.as_deref(), place.as_deref())
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// A line under the table: what was left out, which app could not be asked.
    pub note: Option<String>,
    /// Columns that hold numbers, right-aligned and sorted as numbers.
    pub numeric: Vec<usize>,
}

impl Table {
    fn new(columns: &[&str], numeric: &[usize]) -> Table {
        Table {
            columns: columns.iter().map(|c| c.to_string()).collect(),
            rows: Vec::new(),
            note: None,
            numeric: numeric.to_vec(),
        }
    }
}

/// Reads a view's output into a table. `now` is Unix seconds, for ages.
pub fn parse(view: View, out: &str, now: i64) -> Result<Table, String> {
    if view == View::Overview {
        return Ok(overview(out));
    }
    // The STACKIT CLI answers an empty list in words, not JSON.
    if view == View::Servers && out.trim_start().starts_with("No ") {
        return Ok(Table::new(
            &["Name", "Status", "Power", "Machine type", "Zone", "ID"],
            &[],
        ));
    }
    let v: Value = serde_json::from_str(out.trim())
        .map_err(|e| format!("the answer is not the JSON Lookout expects ({e})"))?;
    Ok(match view {
        View::Overview => unreachable!(),
        View::Processes => processes(&v),
        View::Disk => disk(&v),
        View::Network => network(&v),
        View::Startup => startup(&v),
        View::Findings => findings(&v),
        View::Nodes => nodes(&v, now),
        View::Pods => pods(&v, now),
        View::Deployments => deployments(&v, now),
        View::Events => events(&v, now),
        View::Services => services(&v, now),
        View::Tasks => tasks(&v, now),
        View::ContainerApps => container_apps(&v),
        View::CloudRun => cloud_run(&v, now),
        View::Servers => servers(&v),
    })
}

fn overview(out: &str) -> Table {
    let mut t = Table::new(&["", ""], &[]);
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    if let Some(system) = lines.next() {
        t.rows.push(vec!["System".into(), system.into()]);
    }
    for line in lines {
        match line.split_once(": ") {
            Some((cli, state)) if cli.ends_with("-cli") => {
                t.rows.push(vec![cli.into(), state.into()]);
            }
            _ => t.rows.push(vec!["Uptime".into(), line.into()]),
        }
    }
    if t.rows.iter().any(|r| r[1] == "not installed") {
        t.note = Some(
            "Install a missing command line on the computer with: cargo install --git https://github.com/7ucardie/<App> --bin <app>-cli"
                .into(),
        );
    }
    t
}

fn s(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn path<'a>(v: &'a Value, keys: &[&str]) -> &'a Value {
    keys.iter().fold(v, |v, k| v.get(k).unwrap_or(&Value::Null))
}

pub fn bytes(n: f64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut n = n.max(0.0);
    let mut u = 0;
    while n >= 1000.0 && u < UNITS.len() - 1 {
        n /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{n:.0} B")
    } else {
        format!("{n:.1} {}", UNITS[u])
    }
}

fn processes(v: &Value) -> Table {
    let mut t = Table::new(
        &["PID", "Name", "User", "CPU %", "Memory", "Threads", "Path"],
        &[0, 3, 4, 5],
    );
    for p in v
        .get("processes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        t.rows.push(vec![
            s(p, "pid"),
            s(p, "name"),
            s(p, "user"),
            p.get("cpu")
                .and_then(Value::as_f64)
                .map(|c| format!("{c:.1}"))
                .unwrap_or_default(),
            p.get("mem")
                .and_then(Value::as_f64)
                .map(bytes)
                .unwrap_or_default(),
            s(p, "threads"),
            s(p, "path"),
        ]);
    }
    let host = &v["host"];
    let mut note = Vec::new();
    if let (Some(cpu), Some(cores)) = (host["cpu"].as_f64(), host["cores"].as_u64()) {
        note.push(format!("CPU {cpu:.0} % of {cores} cores"));
    }
    if let (Some(used), Some(total)) = (host["mem_used"].as_f64(), host["mem_total"].as_f64()) {
        note.push(format!("memory {} of {}", bytes(used), bytes(total)));
    }
    if let Some(more) = v["more"].as_u64().filter(|m| *m > 0) {
        note.push(format!("{more} more processes"));
    }
    t.note = (!note.is_empty()).then(|| note.join(" · "));
    t
}

fn disk(v: &Value) -> Table {
    let mut t = Table::new(
        &[
            "Mount",
            "Name",
            "File system",
            "Size",
            "Used",
            "Free",
            "Full",
        ],
        &[3, 4, 5, 6],
    );
    for d in v
        .get("volumes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let n = |k: &str| d.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let full = if n("total") > 0.0 {
            format!("{:.0} %", 100.0 * n("used") / n("total"))
        } else {
            String::new()
        };
        t.rows.push(vec![
            s(d, "mount"),
            s(d, "name"),
            s(d, "fs"),
            bytes(n("total")),
            bytes(n("used")),
            bytes(n("free")),
            full,
        ]);
    }
    t
}

fn network(v: &Value) -> Table {
    let mut t = Table::new(
        &[
            "PID", "Process", "Proto", "Local", "Remote", "State", "In/s", "Out/s",
        ],
        &[0, 6, 7],
    );
    let end = |addr: &Value, port: &Value| {
        let port = port.as_u64().map_or("*".to_string(), |p| p.to_string());
        match addr.as_str() {
            Some(a) if a.contains(':') => format!("[{a}]:{port}"),
            Some(a) => format!("{a}:{port}"),
            None => format!("*:{port}"),
        }
    };
    for c in v
        .get("connections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let remote = if c["remote_port"].is_null() && c["remote_address"].is_null() {
            String::new()
        } else {
            end(&c["remote_address"], &c["remote_port"])
        };
        let rate = |k: &str| {
            c[k].as_f64()
                .filter(|r| *r > 0.0)
                .map(|r| format!("{}/s", bytes(r)))
                .unwrap_or_default()
        };
        t.rows.push(vec![
            s(c, "pid"),
            s(c, "process"),
            s(c, "proto"),
            end(&c["local_address"], &c["local_port"]),
            remote,
            s(c, "state"),
            rate("rate_in"),
            rate("rate_out"),
        ]);
    }
    t
}

fn startup(v: &Value) -> Table {
    let mut t = Table::new(
        &["Name", "Kind", "Scope", "State", "Starts", "Program"],
        &[],
    );
    for i in v
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        t.rows.push(vec![
            s(i, "name"),
            s(i, "kind"),
            s(i, "scope"),
            s(i, "state"),
            s(i, "starts"),
            s(i, "program"),
        ]);
    }
    t
}

fn findings(v: &Value) -> Table {
    let mut t = Table::new(&["Level", "What", "Why", "From", "Path"], &[]);
    for f in v
        .get("findings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        t.rows.push(vec![
            s(f, "level"),
            s(f, "subject"),
            s(f, "why"),
            s(f, "app"),
            s(f, "path"),
        ]);
    }
    let missing: Vec<String> = v
        .get("not_asked")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str().map(String::from))
        .collect();
    if !missing.is_empty() {
        t.note = Some(format!("Not the whole picture: {}", missing.join("; ")));
    }
    t
}

/// Seconds since the Unix epoch for an RFC 3339 time: `Z` as Kubernetes writes it, or with fractions
/// and an offset as the aws CLI does (`2026-12-01T10:00:00.123000+01:00`).
pub fn parse_time(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let tail = &text[19..];
    let tail = tail
        .strip_prefix('.')
        .map_or(tail, |t| t.trim_start_matches(|c: char| c.is_ascii_digit()));
    let offset = match tail {
        "Z" | "z" => 0,
        t if t.len() == 6 && (t.starts_with('+') || t.starts_with('-')) && &t[3..4] == ":" => {
            let h: i64 = t[1..3].parse().ok()?;
            let m: i64 = t[4..6].parse().ok()?;
            let o = h * 3600 + m * 60;
            if t.starts_with('-') { -o } else { o }
        }
        _ => return None,
    };
    let num = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

/// An age the way kubectl prints it: 45s, 12m, 5h, 3d.
pub fn age(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn age_of(v: &Value, now: i64) -> String {
    path(v, &["metadata", "creationTimestamp"])
        .as_str()
        .and_then(parse_time)
        .map(|t| age(now - t))
        .unwrap_or_default()
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn nodes(v: &Value, now: i64) -> Table {
    let mut t = Table::new(
        &["Name", "Status", "Roles", "Version", "CPU", "Memory", "Age"],
        &[4],
    );
    for n in items(v) {
        let ready = path(n, &["status", "conditions"])
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["type"] == "Ready")
            .map(|c| {
                if c["status"] == "True" {
                    "Ready"
                } else {
                    "NotReady"
                }
            })
            .unwrap_or("Unknown");
        let mut status = ready.to_string();
        if path(n, &["spec", "unschedulable"]).as_bool() == Some(true) {
            status.push_str(",SchedulingDisabled");
        }
        let roles: Vec<&str> = path(n, &["metadata", "labels"])
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, _)| k.strip_prefix("node-role.kubernetes.io/"))
            .collect();
        let memory = path(n, &["status", "capacity", "memory"])
            .as_str()
            .and_then(|m| m.strip_suffix("Ki"))
            .and_then(|k| k.parse::<f64>().ok())
            .map(|k| bytes(k * 1024.0))
            .unwrap_or_default();
        t.rows.push(vec![
            s(&n["metadata"], "name"),
            status,
            if roles.is_empty() {
                "<none>".into()
            } else {
                roles.join(",")
            },
            s(&n["status"]["nodeInfo"], "kubeletVersion"),
            s(&n["status"]["capacity"], "cpu"),
            memory,
            age_of(n, now),
        ]);
    }
    t
}

fn pods(v: &Value, now: i64) -> Table {
    let mut t = Table::new(
        &[
            "Namespace",
            "Name",
            "Ready",
            "Status",
            "Restarts",
            "Node",
            "Age",
        ],
        &[4],
    );
    for p in items(v) {
        let statuses: Vec<&Value> = path(p, &["status", "containerStatuses"])
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        let ready = statuses.iter().filter(|c| c["ready"] == true).count();
        let total = path(p, &["spec", "containers"])
            .as_array()
            .map_or(statuses.len(), Vec::len);
        let restarts: u64 = statuses
            .iter()
            .filter_map(|c| c["restartCount"].as_u64())
            .sum();
        // kubectl shows why a container waits (CrashLoopBackOff, ImagePullBackOff) over the phase.
        let waiting = statuses
            .iter()
            .find_map(|c| path(c, &["state", "waiting", "reason"]).as_str())
            .or_else(|| {
                statuses
                    .iter()
                    .find_map(|c| path(c, &["state", "terminated", "reason"]).as_str())
            });
        let status = if path(p, &["metadata", "deletionTimestamp"]).is_string() {
            "Terminating".to_string()
        } else {
            waiting
                .map(String::from)
                .unwrap_or_else(|| s(&p["status"], "phase"))
        };
        t.rows.push(vec![
            s(&p["metadata"], "namespace"),
            s(&p["metadata"], "name"),
            format!("{ready}/{total}"),
            status,
            restarts.to_string(),
            s(&p["spec"], "nodeName"),
            age_of(p, now),
        ]);
    }
    t
}

fn deployments(v: &Value, now: i64) -> Table {
    let mut t = Table::new(
        &[
            "Namespace",
            "Name",
            "Ready",
            "Up to date",
            "Available",
            "Age",
        ],
        &[3, 4],
    );
    for d in items(v) {
        let n = |k: &str| path(d, &["status", k]).as_u64().unwrap_or(0);
        let want = path(d, &["spec", "replicas"]).as_u64().unwrap_or(0);
        t.rows.push(vec![
            s(&d["metadata"], "namespace"),
            s(&d["metadata"], "name"),
            format!("{}/{want}", n("readyReplicas")),
            n("updatedReplicas").to_string(),
            n("availableReplicas").to_string(),
            age_of(d, now),
        ]);
    }
    t
}

fn events(v: &Value, now: i64) -> Table {
    let mut list: Vec<(i64, Vec<String>)> = items(v)
        .map(|e| {
            let at = ["lastTimestamp", "eventTime", "firstTimestamp"]
                .iter()
                .find_map(|k| e[*k].as_str().and_then(parse_time))
                .or_else(|| {
                    path(e, &["metadata", "creationTimestamp"])
                        .as_str()
                        .and_then(parse_time)
                })
                .unwrap_or(0);
            let object = format!(
                "{}/{}",
                s(&e["involvedObject"], "kind").to_lowercase(),
                s(&e["involvedObject"], "name")
            );
            (
                at,
                vec![
                    if at > 0 { age(now - at) } else { String::new() },
                    s(&e["metadata"], "namespace"),
                    s(e, "type"),
                    s(e, "reason"),
                    object,
                    s(e, "message"),
                ],
            )
        })
        .collect();
    list.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let mut t = Table::new(
        &[
            "Last seen",
            "Namespace",
            "Type",
            "Reason",
            "Object",
            "Message",
        ],
        &[],
    );
    let total = list.len();
    t.rows = list.into_iter().take(300).map(|(_, r)| r).collect();
    if total > 300 {
        t.note = Some(format!("the newest 300 of {total} events"));
    }
    t
}

fn services(v: &Value, now: i64) -> Table {
    let mut t = Table::new(
        &[
            "Name",
            "Status",
            "Running",
            "Desired",
            "Pending",
            "Rollout",
            "Launch",
            "Task definition",
            "Age",
        ],
        &[2, 3, 4],
    );
    for s_ in v
        .get("services")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let rollout = s_["deployments"]
            .as_array()
            .and_then(|d| d.iter().find(|d| d["status"] == "PRIMARY").or(d.first()))
            .map(|d| s(d, "rolloutState"))
            .unwrap_or_default();
        let launch = if s_["launchType"].is_string() {
            s(s_, "launchType")
        } else {
            s_["capacityProviderStrategy"]
                .as_array()
                .and_then(|c| c.first())
                .map(|c| s(c, "capacityProvider"))
                .unwrap_or_default()
        };
        t.rows.push(vec![
            s(s_, "serviceName"),
            s(s_, "status"),
            s(s_, "runningCount"),
            s(s_, "desiredCount"),
            s(s_, "pendingCount"),
            rollout,
            launch,
            s(s_, "taskDefinition")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string(),
            s_["createdAt"]
                .as_str()
                .and_then(parse_time)
                .map(|c| age(now - c))
                .unwrap_or_default(),
        ]);
    }
    let failures = v["failures"].as_array().map_or(0, Vec::len);
    if failures > 0 {
        t.note = Some(format!("{failures} could not be described"));
    }
    t
}

fn tasks(v: &Value, now: i64) -> Table {
    let mut t = Table::new(
        &[
            "Task",
            "Group",
            "Status",
            "Desired",
            "Health",
            "Containers",
            "CPU",
            "Memory",
            "Zone",
            "Started",
        ],
        &[6, 7],
    );
    for k in v
        .get("tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let containers: Vec<String> = k["containers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| match c["exitCode"].as_i64() {
                Some(code) => format!(
                    "{} {} (exit {code})",
                    s(c, "name"),
                    s(c, "lastStatus").to_lowercase()
                ),
                None => format!("{} {}", s(c, "name"), s(c, "lastStatus").to_lowercase()),
            })
            .collect();
        let mut status = s(k, "lastStatus");
        if let Some(why) = k["stoppedReason"].as_str() {
            status = format!("{status}: {why}");
        }
        t.rows.push(vec![
            s(k, "taskArn").rsplit('/').next().unwrap_or("").to_string(),
            s(k, "group"),
            status,
            s(k, "desiredStatus"),
            s(k, "healthStatus"),
            containers.join(", "),
            s(k, "cpu"),
            s(k, "memory"),
            s(k, "availabilityZone"),
            k["startedAt"]
                .as_str()
                .and_then(parse_time)
                .map(|c| age(now - c))
                .unwrap_or_default(),
        ]);
    }
    t
}

/// A list as the CLIs give it: an array, or an object holding one under `items`, `servers` or `value`.
fn list(v: &Value) -> impl Iterator<Item = &Value> {
    let arr = v.as_array().or_else(|| {
        ["items", "servers", "value"]
            .iter()
            .find_map(|k| v[*k].as_array())
    });
    arr.into_iter().flatten()
}

fn container_apps(v: &Value) -> Table {
    let mut t = Table::new(
        &[
            "Name",
            "Group",
            "Location",
            "Running",
            "Provisioning",
            "Revision",
            "Replicas",
            "Address",
        ],
        &[],
    );
    for a in list(v) {
        let p = &a["properties"];
        let scale = &p["template"]["scale"];
        let replicas = match (scale["minReplicas"].as_u64(), scale["maxReplicas"].as_u64()) {
            (Some(lo), Some(hi)) => format!("{lo}–{hi}"),
            (None, Some(hi)) => format!("0–{hi}"),
            _ => String::new(),
        };
        t.rows.push(vec![
            s(a, "name"),
            s(a, "resourceGroup"),
            s(a, "location"),
            s(p, "runningStatus"),
            s(p, "provisioningState"),
            s(p, "latestRevisionName"),
            replicas,
            s(&p["configuration"]["ingress"], "fqdn"),
        ]);
    }
    t
}

fn cloud_run(v: &Value, now: i64) -> Table {
    let mut t = Table::new(
        &["Name", "Region", "Ready", "Revision", "Address", "Age"],
        &[],
    );
    for r in list(v) {
        let ready = path(r, &["status", "conditions"])
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["type"] == "Ready")
            .map(|c| match c["status"].as_str() {
                Some("True") => "Ready".to_string(),
                Some("False") => format!("Not ready: {}", s(c, "reason")),
                _ => "Unknown".to_string(),
            })
            .unwrap_or_default();
        t.rows.push(vec![
            s(&r["metadata"], "name"),
            s(&r["metadata"]["labels"], "cloud.googleapis.com/location"),
            ready,
            s(&r["status"], "latestReadyRevisionName"),
            s(&r["status"], "url"),
            age_of(r, now),
        ]);
    }
    t
}

fn servers(v: &Value) -> Table {
    let mut t = Table::new(
        &["Name", "Status", "Power", "Machine type", "Zone", "ID"],
        &[],
    );
    for sv in list(v) {
        t.rows.push(vec![
            s(sv, "name"),
            s(sv, "status"),
            s(sv, "powerStatus"),
            s(sv, "machineType"),
            s(sv, "availabilityZone"),
            s(sv, "id"),
        ]);
    }
    t
}

/// The All view: the same view of several targets in one table, with the target's name first.
pub fn merge(parts: &[(&str, &Table)]) -> Table {
    let Some((_, first)) = parts.first() else {
        return Table::default();
    };
    let mut t = Table {
        columns: std::iter::once("Target".to_string())
            .chain(first.columns.iter().cloned())
            .collect(),
        rows: Vec::new(),
        note: None,
        numeric: first.numeric.iter().map(|i| i + 1).collect(),
    };
    for (name, part) in parts {
        if part.columns != first.columns {
            continue;
        }
        for row in &part.rows {
            t.rows.push(
                std::iter::once(name.to_string())
                    .chain(row.iter().cloned())
                    .collect(),
            );
        }
    }
    t
}

/// Rows that contain the search text in any cell, case ignored.
pub fn filter<'a>(t: &'a Table, query: &str) -> Vec<&'a Vec<String>> {
    let q = query.trim().to_lowercase();
    t.rows
        .iter()
        .filter(|r| q.is_empty() || r.iter().any(|c| c.to_lowercase().contains(&q)))
        .collect()
}

/// A cell as a number, with the units `bytes` writes ("1.5 GB" is 1.5e9), or a plain one ("12 %").
pub fn number(s: &str) -> Option<f64> {
    let mut it = s.split_whitespace();
    let n: f64 = it.next()?.parse().ok()?;
    let unit = match it.next() {
        Some("KB") => 1e3,
        Some("MB") => 1e6,
        Some("GB") => 1e9,
        Some("TB") => 1e12,
        Some("PB") => 1e15,
        _ => 1.0,
    };
    Some(n * unit)
}

/// Sorts rows by a column: numbers as numbers (with units such as "1.5 GB" or "12 %").
pub fn sort_rows(rows: &mut [&Vec<String>], col: usize, numeric: bool, descending: bool) {
    let key = |s: &str| number(s).unwrap_or(f64::MIN);
    rows.sort_by(|a, b| {
        let (x, y) = (a.get(col).map_or("", |s| s), b.get(col).map_or("", |s| s));
        let o = if numeric {
            key(x).total_cmp(&key(y))
        } else {
            x.to_lowercase().cmp(&y.to_lowercase())
        };
        if descending { o.reverse() } else { o }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const NOW: i64 = 1_765_540_800; // 2025-12-12T12:00:00Z

    fn ssh() -> Target {
        Target {
            name: "devbox".into(),
            kind: Kind::Ssh {
                host: "devbox".into(),
                via: None,
            },
        }
    }

    fn kube() -> Target {
        Target {
            name: "prod".into(),
            kind: Kind::Kube {
                context: "prod".into(),
            },
        }
    }

    #[test]
    fn each_view_is_a_read_only_command() {
        let c = Path::new("/tmp/l");
        let p = argv(&ssh(), View::Processes, c).unwrap();
        assert!(
            p.last()
                .unwrap()
                .ends_with("redline-cli --json --sort cpu -n 200")
        );
        assert!(!p.iter().any(|a| a.contains("--args")));
        assert!(argv(&ssh(), View::Pods, c).is_err());
        assert_eq!(
            argv(&kube(), View::Pods, c).unwrap().join(" "),
            "kubectl --context prod --request-timeout=20s get pods --all-namespaces -o json"
        );
        assert!(
            argv(&kube(), View::Nodes, c)
                .unwrap()
                .join(" ")
                .ends_with("get nodes -o json")
        );
        for view in ALL {
            for t in [ssh(), kube()] {
                let ok = argv(&t, view, c).is_ok();
                assert_eq!(ok, views_for(&t.kind).contains(&view), "{view:?}");
            }
        }
    }

    #[test]
    fn the_overview_says_what_is_installed() {
        let t = parse(
            View::Overview,
            "Linux devbox 6.8.0 x86_64\n 12:00:01 up 3 days,  2 users,  load average: 0.10, 0.20, 0.30\nredline-cli: installed\nrustdu-cli: not installed\nscout-cli: installed\n",
            NOW,
        )
        .unwrap();
        assert_eq!(t.rows[0], vec!["System", "Linux devbox 6.8.0 x86_64"]);
        assert_eq!(t.rows[1][0], "Uptime");
        assert_eq!(t.rows[3], vec!["rustdu-cli", "not installed"]);
        assert!(t.note.unwrap().contains("cargo install"));
    }

    #[test]
    fn the_suites_answers_become_tables() {
        let p = parse(
            View::Processes,
            r#"{"host":{"cpu":23.4,"cores":8,"mem_used":4000000000,"mem_total":16000000000,"net_in":0,"net_out":0},"target":"all","more":12,"processes":[{"pid":42,"ppid":1,"owner":"me","uid":1000,"user":"me","name":"claude","path":"/home/me/.local/bin/claude","start":0,"cpu":12.5,"mem":523000000,"threads":11}]}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(
            p.rows[0],
            vec![
                "42",
                "claude",
                "me",
                "12.5",
                "523.0 MB",
                "11",
                "/home/me/.local/bin/claude"
            ]
        );
        assert_eq!(
            p.note.as_deref(),
            Some("CPU 23 % of 8 cores · memory 4.0 GB of 16.0 GB · 12 more processes")
        );
        let d = parse(
            View::Disk,
            r#"{"volumes":[{"mount":"/","name":"root","fs":"ext4","total":100000000000,"used":25000000000,"free":75000000000}]}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(d.rows[0][6], "25 %");
        let f = parse(
            View::Findings,
            r#"{"findings":[{"rule":"listens_everywhere","level":"worth a look","weight":1,"subject":"devserver","pid":7,"path":null,"why":"listens on port 3000 on every interface","app":"Relay"}],"not_asked":["Ignition: ignition-cli not found"]}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(f.rows[0][..2], ["worth a look", "devserver"]);
        assert!(f.note.unwrap().starts_with("Not the whole picture"));
        assert!(parse(View::Disk, "bash: rustdu-cli: command not found", NOW).is_err());
    }

    #[test]
    fn a_servers_connections_and_startup_items() {
        let net = r#"{"addresses":true,"names":false,"connections":[{"pid":812,"process":"nginx","path":"/usr/sbin/nginx","proto":"TCP4","state":"Listen","rate_in":0,"rate_out":0,"local_port":443,"remote_port":null,"local_address":null,"remote_address":null},{"pid":901,"process":"agent","proto":"TCP6","state":"Established","rate_in":2048,"rate_out":0,"local_port":51000,"remote_port":443,"local_address":"2001:db8::5","remote_address":"2001:db8::9"}]}"#;
        let t = parse(View::Network, net, NOW).unwrap();
        assert_eq!(
            t.rows[0],
            vec!["812", "nginx", "TCP4", "*:443", "", "Listen", "", ""]
        );
        assert_eq!(
            t.rows[1][3..7],
            [
                "[2001:db8::5]:51000",
                "[2001:db8::9]:443",
                "Established",
                "2.0 KB/s"
            ]
        );
        let st = r#"{"items":[{"name":"backup.timer","kind":"Timer","scope":"System","state":"Loaded","starts":"*-*-* 03:00:00","program":null}]}"#;
        assert_eq!(
            parse(View::Startup, st, NOW).unwrap().rows[0],
            vec![
                "backup.timer",
                "Timer",
                "System",
                "Loaded",
                "*-*-* 03:00:00",
                ""
            ]
        );
    }

    #[test]
    fn times_and_ages_read_like_kubectl() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2025-12-12T12:00:00Z"), Some(NOW));
        assert_eq!(parse_time("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_time("yesterday"), None);
        assert_eq!(parse_time("2025-12-12T13:00:00.123456+01:00"), Some(NOW));
        assert_eq!(parse_time("2025-12-12T07:00:00-05:00"), Some(NOW));
        assert_eq!(parse_time("2025-12-12T12:00:00+0100"), None);
        assert_eq!(age(45), "45s");
        assert_eq!(age(3599), "59m");
        assert_eq!(age(7200), "2h");
        assert_eq!(age(3 * 86_400 + 5), "3d");
        assert_eq!(age(-5), "0s");
    }

    #[test]
    fn kubernetes_lists_become_tables() {
        let nodes = r#"{"items":[{"metadata":{"name":"node-1","creationTimestamp":"2025-12-09T12:00:00Z","labels":{"node-role.kubernetes.io/control-plane":""}},"spec":{"unschedulable":true},"status":{"conditions":[{"type":"Ready","status":"True"}],"nodeInfo":{"kubeletVersion":"v1.34.1"},"capacity":{"cpu":"4","memory":"16384000Ki"}}}]}"#;
        let t = parse(View::Nodes, nodes, NOW).unwrap();
        assert_eq!(
            t.rows[0],
            vec![
                "node-1",
                "Ready,SchedulingDisabled",
                "control-plane",
                "v1.34.1",
                "4",
                "16.8 GB",
                "3d"
            ]
        );
        let pods = r#"{"items":[
          {"metadata":{"namespace":"shop","name":"api-1","creationTimestamp":"2025-12-12T11:00:00Z"},"spec":{"nodeName":"node-1","containers":[{},{}]},
           "status":{"phase":"Running","containerStatuses":[{"ready":true,"restartCount":2,"state":{"running":{}}},{"ready":false,"restartCount":5,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}},
          {"metadata":{"namespace":"shop","name":"web-1","creationTimestamp":"2025-12-12T11:59:00Z","deletionTimestamp":"2025-12-12T12:00:00Z"},"spec":{"containers":[{}]},"status":{"phase":"Running"}}]}"#;
        let t = parse(View::Pods, pods, NOW).unwrap();
        assert_eq!(
            t.rows[0],
            vec![
                "shop",
                "api-1",
                "1/2",
                "CrashLoopBackOff",
                "7",
                "node-1",
                "1h"
            ]
        );
        assert_eq!(t.rows[1][3], "Terminating");
        let deps = r#"{"items":[{"metadata":{"namespace":"shop","name":"api","creationTimestamp":"2025-12-11T12:00:00Z"},"spec":{"replicas":3},"status":{"readyReplicas":2,"updatedReplicas":3,"availableReplicas":2}}]}"#;
        assert_eq!(
            parse(View::Deployments, deps, NOW).unwrap().rows[0],
            vec!["shop", "api", "2/3", "3", "2", "1d"]
        );
        let events = r#"{"items":[
          {"metadata":{"namespace":"shop"},"type":"Normal","reason":"Pulled","message":"ok","lastTimestamp":"2025-12-12T11:00:00Z","involvedObject":{"kind":"Pod","name":"api-1"}},
          {"metadata":{"namespace":"shop"},"type":"Warning","reason":"BackOff","message":"Back-off restarting failed container","lastTimestamp":"2025-12-12T11:59:30Z","involvedObject":{"kind":"Pod","name":"api-1"}}]}"#;
        let t = parse(View::Events, events, NOW).unwrap();
        assert_eq!(
            t.rows[0],
            vec![
                "30s",
                "shop",
                "Warning",
                "BackOff",
                "pod/api-1",
                "Back-off restarting failed container"
            ]
        );
    }

    #[test]
    fn cloud_lists_become_tables() {
        let apps = r#"[{"name":"api","resourceGroup":"shop","location":"West Europe","properties":{"runningStatus":"Running","provisioningState":"Succeeded","latestRevisionName":"api--0000007","configuration":{"ingress":{"fqdn":"api.example.com"}},"template":{"scale":{"minReplicas":1,"maxReplicas":5}}}}]"#;
        assert_eq!(
            parse(View::ContainerApps, apps, NOW).unwrap().rows[0],
            vec![
                "api",
                "shop",
                "West Europe",
                "Running",
                "Succeeded",
                "api--0000007",
                "1–5",
                "api.example.com"
            ]
        );
        let run = r#"[{"metadata":{"name":"web","creationTimestamp":"2025-12-11T12:00:00.000000Z","labels":{"cloud.googleapis.com/location":"europe-west4"}},"status":{"url":"https://web.example.com","latestReadyRevisionName":"web-00012","conditions":[{"type":"Ready","status":"False","reason":"RevisionFailed"}]}}]"#;
        assert_eq!(
            parse(View::CloudRun, run, NOW).unwrap().rows[0],
            vec![
                "web",
                "europe-west4",
                "Not ready: RevisionFailed",
                "web-00012",
                "https://web.example.com",
                "1d"
            ]
        );
        let st = r#"{"items":[{"name":"edge-1","status":"ACTIVE","powerStatus":"RUNNING","machineType":"c1.2","availabilityZone":"eu01-1","id":"00000000-0000-0000-0000-000000000003"}]}"#;
        assert_eq!(
            parse(View::Servers, st, NOW).unwrap().rows[0][..3],
            ["edge-1", "ACTIVE", "RUNNING"]
        );
        assert!(
            parse(View::Servers, "No servers found for project \"p\"\n", NOW)
                .unwrap()
                .rows
                .is_empty()
        );
    }

    #[test]
    fn all_merges_filters_and_sorts() {
        let mut a = Table::new(&["Name", "CPU %"], &[1]);
        a.rows = vec![vec!["x".into(), "2.0".into()]];
        let mut b = a.clone();
        b.rows = vec![vec!["y".into(), "10.5".into()], vec!["z".into(), "".into()]];
        let other = Table::new(&["Mount"], &[]);
        let m = merge(&[("devbox", &a), ("web-1", &b), ("odd", &other)]);
        assert_eq!(m.columns, vec!["Target", "Name", "CPU %"]);
        assert_eq!(m.numeric, vec![2]);
        assert_eq!(m.rows.len(), 3);
        let mut rows = filter(&m, "");
        sort_rows(&mut rows, 2, true, true);
        assert_eq!(rows[0][1], "y");
        assert_eq!(rows[2][1], "z");
        assert_eq!(filter(&m, "WEB").len(), 2);
        let mut sizes = [vec!["900 MB".to_string()], vec!["1.5 GB".to_string()]];
        let mut refs: Vec<&Vec<String>> = sizes.iter_mut().map(|r| &*r).collect();
        sort_rows(&mut refs, 0, true, true);
        assert_eq!(refs[0][0], "1.5 GB");
    }
}
