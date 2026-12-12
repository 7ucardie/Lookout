//! ECS, asked in two steps as the aws CLI wants: list the services or tasks of a cluster, then
//! describe them in batches (ten services, a hundred tasks per call). Only `list-*` and
//! `describe-*` run; `command::aws_argv` refuses anything else.

use crate::command::{Run, aws_argv};
use crate::views::{self, Table, View};
use serde_json::Value;

pub fn fetch(
    cluster: &str,
    profile: Option<&str>,
    region: Option<&str>,
    view: View,
    run: &dyn Run,
    now: i64,
) -> Result<Table, String> {
    let (list_op, key, describe_op, flag, batch, out_key) = match view {
        View::Services => (
            "list-services",
            "serviceArns",
            "describe-services",
            "--services",
            10,
            "services",
        ),
        View::Tasks => (
            "list-tasks",
            "taskArns",
            "describe-tasks",
            "--tasks",
            100,
            "tasks",
        ),
        _ => return Err(format!("{} is not a view of an ECS cluster", view.name())),
    };
    let listed = run.run(&aws_argv(
        profile,
        region,
        "ecs",
        list_op,
        &["--cluster", cluster],
    )?)?;
    let arns = arns(&listed, key)?;
    let mut all = Vec::new();
    let mut failures = Vec::new();
    for chunk in arns.chunks(batch) {
        let mut args = vec!["--cluster", cluster, flag];
        args.extend(chunk.iter().map(String::as_str));
        let out = run.run(&aws_argv(profile, region, "ecs", describe_op, &args)?)?;
        let v: Value = serde_json::from_str(out.trim()).map_err(|e| e.to_string())?;
        all.extend(v[out_key].as_array().cloned().unwrap_or_default());
        failures.extend(v["failures"].as_array().cloned().unwrap_or_default());
    }
    let combined = serde_json::json!({ out_key: all, "failures": failures });
    views::parse(view, &combined.to_string(), now)
}

fn arns(text: &str, key: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(text.trim())
        .map_err(|e| format!("the answer is not the JSON Lookout expects ({e})"))?;
    Ok(v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(String::from))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const NOW: i64 = 1_765_540_800; // 2025-12-12T12:00:00Z

    /// Answers by operation, and keeps every command line it was given.
    struct Fake {
        calls: Mutex<Vec<String>>,
        answers: Vec<(&'static str, Result<String, String>)>,
    }

    impl Run for Fake {
        fn run(&self, argv: &[String]) -> Result<String, String> {
            let line = argv.join(" ");
            self.calls.lock().unwrap().push(line.clone());
            self.answers
                .iter()
                .find(|(op, _)| argv.get(2).map(String::as_str) == Some(op))
                .map(|(_, a)| a.clone())
                .unwrap_or_else(|| Err(format!("unexpected: {line}")))
        }
    }

    #[test]
    fn services_are_listed_then_described_in_tens() {
        let arns: Vec<String> = (0..12)
            .map(|i| format!("\"arn:aws:ecs:eu-west-1:111122223333:service/shop/s{i}\""))
            .collect();
        let fake = Fake {
            calls: Mutex::new(vec![]),
            answers: vec![
                ("list-services", Ok(format!("{{\"serviceArns\":[{}]}}", arns.join(",")))),
                (
                    "describe-services",
                    Ok(r#"{"services":[{"serviceName":"api","status":"ACTIVE","runningCount":2,"desiredCount":3,"pendingCount":1,"launchType":"FARGATE","taskDefinition":"arn:aws:ecs:eu-west-1:111122223333:task-definition/api:42","createdAt":"2025-12-10T12:00:00.000000+00:00","deployments":[{"status":"PRIMARY","rolloutState":"IN_PROGRESS"}]}],"failures":[]}"#.into()),
                ),
            ],
        };
        let t = fetch("shop", Some("prod"), None, View::Services, &fake, NOW).unwrap();
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 3, "one list, two describes: {calls:?}");
        assert!(calls[1].contains("--services arn:aws:ecs:eu-west-1:111122223333:service/shop/s0"));
        assert!(calls[2].contains(
            "service/shop/s10 arn:aws:ecs:eu-west-1:111122223333:service/shop/s11 --profile prod"
        ));
        assert_eq!(
            t.rows[0],
            vec![
                "api",
                "ACTIVE",
                "2",
                "3",
                "1",
                "IN_PROGRESS",
                "FARGATE",
                "api:42",
                "2d"
            ]
        );
        assert_eq!(t.rows.len(), 2);
    }

    #[test]
    fn tasks_show_their_containers_and_why_they_stopped() {
        let fake = Fake {
            calls: Mutex::new(vec![]),
            answers: vec![
                ("list-tasks", Ok(r#"{"taskArns":["arn:aws:ecs:eu-west-1:111122223333:task/shop/0123abcd"]}"#.into())),
                (
                    "describe-tasks",
                    Ok(r#"{"tasks":[{"taskArn":"arn:aws:ecs:eu-west-1:111122223333:task/shop/0123abcd","group":"service:api","lastStatus":"STOPPED","desiredStatus":"STOPPED","healthStatus":"UNHEALTHY","stoppedReason":"Essential container in task exited","cpu":"256","memory":"512","availabilityZone":"eu-west-1a","startedAt":"2025-12-12T11:30:00+00:00","containers":[{"name":"app","lastStatus":"STOPPED","exitCode":137},{"name":"sidecar","lastStatus":"RUNNING"}]}],"failures":[]}"#.into()),
                ),
            ],
        };
        let t = fetch("shop", None, Some("eu-west-1"), View::Tasks, &fake, NOW).unwrap();
        assert_eq!(t.rows[0][0], "0123abcd");
        assert_eq!(t.rows[0][2], "STOPPED: Essential container in task exited");
        assert_eq!(t.rows[0][5], "app stopped (exit 137), sidecar running");
        assert_eq!(t.rows[0][9], "30m");
    }

    #[test]
    fn an_empty_cluster_asks_once_and_a_refusal_comes_back_whole() {
        let empty = Fake {
            calls: Mutex::new(vec![]),
            answers: vec![("list-tasks", Ok(r#"{"taskArns":[]}"#.into()))],
        };
        assert!(
            fetch("shop", None, None, View::Tasks, &empty, NOW)
                .unwrap()
                .rows
                .is_empty()
        );
        assert_eq!(empty.calls.lock().unwrap().len(), 1);
        let scp = "An error occurred (AccessDeniedException) when calling the ListServices operation: User: arn:aws:sts::111122223333:assumed-role/Dev/me is not authorized to perform: ecs:ListServices on resource: * with an explicit deny in a service control policy";
        let denied = Fake {
            calls: Mutex::new(vec![]),
            answers: vec![("list-services", Err(scp.into()))],
        };
        let err = fetch("shop", None, None, View::Services, &denied, NOW).unwrap_err();
        assert_eq!(
            crate::denied::explain(&err).unwrap().by,
            "an AWS service control policy"
        );
        assert!(fetch("shop", None, None, View::Pods, &empty, NOW).is_err());
    }
}
