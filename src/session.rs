//! One session per connected target: a thread that asks for the views on screen every few seconds
//! and answers over a channel, so the window never waits on ssh or a cluster. Several run at once.

use crate::command::{self, Run};
use crate::denied::{self, Denied};
use crate::ecs;
use crate::targets::{Kind, Target};
use crate::tools;
use crate::views::{self, Table, View};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Why a view could not be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub text: String,
    /// Set when the target refused: which layer, and who can change it.
    pub denied: Option<Box<Denied>>,
    /// Set when a command line of the suite is missing on the computer.
    pub missing: Option<String>,
    /// Set when a tool is missing on this Mac: kubectl, aws, or the plugin kubectl logs in with.
    pub missing_here: Option<String>,
}

pub enum Msg {
    Got {
        target: String,
        view: View,
        result: Result<Table, Problem>,
    },
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Asks once. Plain, so it is tested with a fake runner.
pub fn fetch(t: &Target, view: View, run: &dyn Run, now: i64) -> Result<Table, Problem> {
    let problem = |text: String| {
        let missing = [
            "redline-cli",
            "rustdu-cli",
            "scout-cli",
            "relay-cli",
            "ignition-cli",
        ]
        .into_iter()
        .find(|c| {
            text.contains(&format!("{c}: command not found"))
                || text.contains(&format!("{c}: not found"))
        })
        .map(String::from);
        let missing_here = tools::missing_from_error(&text);
        Problem {
            denied: if missing.is_some() || missing_here.is_some() {
                None
            } else {
                denied::explain(&text).map(Box::new)
            },
            missing,
            missing_here,
            text,
        }
    };
    if let Some(p) = run.first_missing(tools::needed(&t.kind)) {
        return Err(Problem {
            text: format!("{p} is not installed on this Mac"),
            denied: None,
            missing: None,
            missing_here: Some(p.to_string()),
        });
    }
    if let Kind::Ecs {
        cluster,
        profile,
        region,
    } = &t.kind
    {
        return ecs::fetch(
            cluster,
            profile.as_deref(),
            region.as_deref(),
            view,
            run,
            now,
        )
        .map_err(problem);
    }
    let argv = views::argv(t, view, &command::control_dir()).map_err(problem)?;
    let out = run.run(&argv).map_err(problem)?;
    views::parse(view, &out, now).map_err(problem)
}

pub struct Session {
    stop: Arc<AtomicBool>,
    poke: Arc<AtomicBool>,
    wanted: Arc<Mutex<Vec<View>>>,
}

impl Session {
    pub fn start(
        target: Target,
        run: Arc<dyn Run>,
        tx: Sender<Msg>,
        wake: impl Fn() + Send + 'static,
        every: Duration,
    ) -> Session {
        let stop = Arc::new(AtomicBool::new(false));
        let poke = Arc::new(AtomicBool::new(true));
        let wanted = Arc::new(Mutex::new(Vec::new()));
        let (s, p, w) = (stop.clone(), poke.clone(), wanted.clone());
        std::thread::spawn(move || {
            // Ask for the first view once even off screen, so the list shows whether it answers.
            let mut first = views::views_for(&target.kind).first().copied();
            while !s.load(Ordering::Relaxed) {
                p.store(false, Ordering::Relaxed);
                let mut views: Vec<View> = w.lock().map(|v| v.clone()).unwrap_or_default();
                if let Some(f) = first.take()
                    && views.is_empty()
                {
                    views.push(f);
                }
                let mut hold = false;
                for view in views {
                    if s.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = fetch(&target, view, run.as_ref(), unix_now());
                    hold = matches!(&result, Err(p) if p.denied.as_ref().is_some_and(|d| d.needs_the_user()));
                    if tx
                        .send(Msg::Got {
                            target: target.name.clone(),
                            view,
                            result,
                        })
                        .is_err()
                    {
                        return;
                    }
                    wake();
                    if hold {
                        break;
                    }
                }
                let start = Instant::now();
                while (hold || start.elapsed() < every)
                    && !s.load(Ordering::Relaxed)
                    && !p.load(Ordering::Relaxed)
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            if let Some(argv) = command::close_argv(&target) {
                let _ = run.run(&argv);
            }
        });
        Session { stop, poke, wanted }
    }

    /// The views to keep fresh; empty while nothing of this target is on screen, so it idles.
    pub fn want(&self, views: &[View]) {
        if let Ok(mut w) = self.wanted.lock()
            && *w != views
        {
            let new_view = views.iter().any(|v| !w.contains(v));
            *w = views.to_vec();
            if new_view {
                self.poke.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Ask now instead of at the next turn.
    pub fn refresh(&self) {
        self.poke.store(true, Ordering::Relaxed);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    struct Fake(Mutex<Vec<String>>, Result<String, String>);

    impl Run for Fake {
        fn run(&self, argv: &[String]) -> Result<String, String> {
            self.0.lock().unwrap().push(argv.join(" "));
            self.1.clone()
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

    fn ssh() -> Target {
        Target {
            name: "devbox".into(),
            kind: Kind::Ssh {
                host: "devbox".into(),
                via: None,
            },
        }
    }

    #[test]
    fn a_refusal_is_explained_and_a_missing_cli_named() {
        let denied = Fake(
            Mutex::new(vec![]),
            Err(r#"Error from server (Forbidden): pods is forbidden: User "dev@example.com" cannot list resource "pods" in API group "" at the cluster scope"#.into()),
        );
        let p = fetch(&kube(), View::Pods, &denied, 0).unwrap_err();
        assert_eq!(p.denied.unwrap().by, "Kubernetes RBAC");
        let missing = Fake(
            Mutex::new(vec![]),
            Err("sh: 1: rustdu-cli: not found".into()),
        );
        let p = fetch(&ssh(), View::Disk, &missing, 0).unwrap_err();
        assert_eq!((p.missing.as_deref(), p.denied), (Some("rustdu-cli"), None));
        let plugin = Fake(
            Mutex::new(vec![]),
            Err("getting credentials: exec: executable aws not found".into()),
        );
        let p = fetch(&kube(), View::Pods, &plugin, 0).unwrap_err();
        assert_eq!((p.missing_here.as_deref(), p.denied), (Some("aws"), None));
        let ok = Fake(Mutex::new(vec![]), Ok(r#"{"items":[]}"#.into()));
        assert!(fetch(&kube(), View::Pods, &ok, 0).unwrap().rows.is_empty());
    }

    struct NoKubectl;
    impl Run for NoKubectl {
        fn run(&self, _: &[String]) -> Result<String, String> {
            panic!("nothing runs when the tool is missing")
        }
        fn first_missing<'a>(&self, p: &[&'a str]) -> Option<&'a str> {
            p.first().copied()
        }
    }

    #[test]
    fn a_missing_tool_is_said_before_anything_runs() {
        let p = fetch(&kube(), View::Pods, &NoKubectl, 0).unwrap_err();
        assert_eq!(p.missing_here.as_deref(), Some("kubectl"));
        assert_eq!(p.text, "kubectl is not installed on this Mac");
    }

    #[test]
    fn a_refused_key_is_not_asked_for_again_by_itself() {
        let fake = Arc::new(Fake(
            Mutex::new(vec![]),
            Err("me@devbox: Permission denied (publickey).".into()),
        ));
        let (tx, rx) = channel();
        let s = Session::start(ssh(), fake.clone(), tx, || {}, Duration::from_millis(50));
        let asked = || fake.0.lock().unwrap().len();
        let wait = Duration::from_secs(3);
        rx.recv_timeout(wait).unwrap();
        s.want(&[View::Processes, View::Disk]);
        rx.recv_timeout(wait).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(asked(), 2, "one approval window, not one per view and turn");
        s.refresh();
        rx.recv_timeout(wait).unwrap();
        assert_eq!(asked(), 3);
    }

    #[test]
    fn a_session_asks_only_for_what_is_wanted_and_closes_its_connection() {
        let fake = Arc::new(Fake(Mutex::new(vec![]), Ok("Linux devbox\n".into())));
        let (tx, rx) = channel();
        let s = Session::start(ssh(), fake.clone(), tx, || {}, Duration::from_secs(60));
        // Once on connecting, to know it answers; then nothing until something is on screen.
        let Msg::Got {
            target,
            view,
            result,
        } = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!((target.as_str(), view), ("devbox", View::Overview));
        assert_eq!(result.unwrap().rows[0][1], "Linux devbox");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            fake.0.lock().unwrap().len(),
            1,
            "nothing on screen, nothing more asked"
        );
        s.want(&[View::Processes]);
        let Msg::Got { view, .. } = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(view, View::Processes);
        drop(s);
        std::thread::sleep(Duration::from_millis(400));
        let calls = fake.0.lock().unwrap();
        assert!(
            calls.last().unwrap().ends_with("-O exit devbox"),
            "{calls:?}"
        );
    }
}
