//! Lookout's window, on its own or as a section of Patina: the list of computers and clusters on the
//! left, the chosen view of the chosen one (or of all connected ones) on the right. Every target that
//! is connected has its own session on a thread; the window only shows their last answers.

use crate::command::{self, Run};
use crate::menu::{Menu, MenuItem};
use crate::session::{Msg, Problem, Session};
use crate::targets::{self, Cloud, Kind, Target};
use crate::views::{self, Table, View};
use crate::{alerts, trends};
use eframe::egui;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const REFRESH_KEY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::R);
const EVERY: Duration = Duration::from_secs(5);

/// A request for another app of the suite. Lookout raises none yet: what it shows lives on another
/// machine, where the Mac's own apps cannot follow. The type is here so Patina builds against it like
/// every other app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    All,
    One(String),
}

/// One thing the user can do with a target. The right-click menu, the Target menu and the buttons
/// above the view are built from this one list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Connect,
    Disconnect,
    Refresh,
    CopyAddress,
    Remove,
}

/// The actions for a target, with their labels and whether they can be used now. Plain, so tested.
pub fn item_actions(connected: bool) -> Vec<(Action, &'static str, bool)> {
    vec![
        (Action::Connect, "Connect", !connected),
        (Action::Disconnect, "Disconnect", connected),
        (Action::Refresh, "Refresh", connected),
        (Action::CopyAddress, "Copy Address", true),
        (Action::Remove, "Remove from List", true),
    ]
}

struct Entry {
    result: Result<Table, Problem>,
    at: Instant,
}

/// A pod's logs and its events, as one answer.
type PodAnswer = (Result<String, String>, Result<Table, String>);

struct Pod {
    target: String,
    namespace: String,
    name: String,
    logs: Option<Result<String, String>>,
    events: Option<Result<Table, String>>,
    rx: Option<Receiver<PodAnswer>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AddKind {
    #[default]
    Ssh,
    Kube,
    Ecs,
    Cloud(Cloud),
}

/// The Add sheet. Contexts come from kubectl, clusters from `aws ecs list-clusters`, on threads.
#[derive(Default)]
struct Add {
    kind: AddKind,
    name: String,
    host: String,
    via: String,
    context: String,
    contexts: Option<Result<Vec<String>, String>>,
    asked: bool,
    cluster: String,
    profile: String,
    region: String,
    clusters: Option<Result<Vec<String>, String>>,
    /// A cloud's subscription or project, and its resource group or region.
    scope: String,
    place: String,
    error: Option<String>,
}

fn optional(s: &str) -> Option<String> {
    Some(s.trim().to_string()).filter(|v| !v.is_empty())
}

impl Add {
    /// The target the sheet describes; the name falls back to the host, context or cluster.
    fn target(&self) -> Target {
        let kind = match self.kind {
            AddKind::Ssh => Kind::Ssh {
                host: self.host.trim().into(),
                via: optional(&self.via),
            },
            AddKind::Kube => Kind::Kube {
                context: self.context.trim().into(),
            },
            AddKind::Ecs => Kind::Ecs {
                cluster: self.cluster.trim().into(),
                profile: optional(&self.profile),
                region: optional(&self.region),
            },
            AddKind::Cloud(cloud) => Kind::Cloud {
                cloud,
                scope: optional(&self.scope),
                place: optional(&self.place),
            },
        };
        let name = optional(&self.name).unwrap_or_else(|| match self.kind {
            AddKind::Ssh => self.host.trim().into(),
            AddKind::Kube => self.context.trim().into(),
            AddKind::Ecs => self.cluster.trim().into(),
            AddKind::Cloud(cloud) => optional(&self.place)
                .or(optional(&self.scope))
                .unwrap_or_else(|| cloud.word().into()),
        });
        Target { name, kind }
    }
}

pub struct App {
    embedded: bool,
    run: Arc<dyn Run>,
    targets: Vec<Target>,
    bad_lines: Vec<String>,
    sessions: HashMap<String, Session>,
    data: HashMap<(String, View), Entry>,
    selection: Selection,
    view: View,
    query: String,
    sort: Option<(usize, bool)>,
    add: Option<Add>,
    contexts_rx: Option<Receiver<Result<Vec<String>, String>>>,
    clusters_rx: Option<Receiver<Result<Vec<String>, String>>>,
    /// The tools missing on this Mac, looked for on a thread when the Add sheet opens.
    missing_here: Option<Vec<&'static str>>,
    missing_rx: Option<Receiver<Vec<&'static str>>>,
    /// The pod picked in the Pods view, and its logs and events, asked on a thread.
    pod: Option<Pod>,
    /// What deserves a nudge, per target and view, and whether new ones become notifications.
    alerts: HashMap<(String, View), Vec<String>>,
    notify: bool,
    /// Disk samples for the trend, read once and appended to every ten minutes.
    history: Vec<(String, String, trends::Sample)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    wake: egui::Context,
    note: Option<String>,
}

impl App {
    /// For use inside another window (the Patina suite).
    pub fn embedded(ctx: &egui::Context) -> Self {
        Self::new(ctx, Arc::new(command::System::default()), true)
    }

    pub fn new(ctx: &egui::Context, run: Arc<dyn Run>, embedded: bool) -> Self {
        let (targets, bad_lines) = targets::load();
        let (tx, rx) = channel();
        App {
            embedded,
            run,
            selection: targets
                .first()
                .map_or(Selection::All, |t| Selection::One(t.name.clone())),
            view: targets
                .first()
                .map_or(View::Overview, |t| views::views_for(&t.kind)[0]),
            targets,
            bad_lines,
            sessions: HashMap::new(),
            data: HashMap::new(),
            query: String::new(),
            sort: None,
            add: None,
            contexts_rx: None,
            clusters_rx: None,
            missing_here: None,
            missing_rx: None,
            pod: None,
            alerts: HashMap::new(),
            notify: true,
            history: trends::file()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .map(|t| trends::parse(&t))
                .unwrap_or_default(),
            tx,
            rx,
            wake: ctx.clone(),
            note: None,
        }
    }

    /// Lookout raises no links yet; Patina asks anyway, like every app.
    pub fn take_links(&mut self) -> Vec<Link> {
        Vec::new()
    }

    pub fn show_search(&mut self, text: &str) {
        self.query = text.to_string();
    }

    pub fn is_embedded(&self) -> bool {
        self.embedded
    }

    fn target(&self, name: &str) -> Option<&Target> {
        self.targets.iter().find(|t| t.name == name)
    }

    fn selected_target(&self) -> Option<&Target> {
        match &self.selection {
            Selection::One(n) => self.target(n),
            Selection::All => None,
        }
    }

    pub fn connect(&mut self, name: &str) {
        let Some(t) = self.target(name).cloned() else {
            return;
        };
        if self.sessions.contains_key(name) {
            return;
        }
        let wake = self.wake.clone();
        let s = Session::start(
            t,
            self.run.clone(),
            self.tx.clone(),
            move || wake.request_repaint(),
            EVERY,
        );
        self.sessions.insert(name.to_string(), s);
    }

    pub fn disconnect(&mut self, name: &str) {
        self.sessions.remove(name);
        self.data.retain(|(t, _), _| t != name);
    }

    fn apply(&mut self, ctx: &egui::Context, name: &str, action: Action) {
        match action {
            Action::Connect => self.connect(name),
            Action::Disconnect => self.disconnect(name),
            Action::Refresh => {
                if let Some(s) = self.sessions.get(name) {
                    s.refresh();
                }
            }
            Action::CopyAddress => {
                if let Some(t) = self.target(name) {
                    ctx.copy_text(t.address());
                }
            }
            Action::Remove => {
                self.disconnect(name);
                self.targets.retain(|t| t.name != name);
                if self.selection == Selection::One(name.to_string()) {
                    self.selection = Selection::All;
                }
                self.save();
            }
        }
    }

    fn save(&mut self) {
        if let Err(e) = targets::save(&self.targets) {
            self.note = Some(format!("Could not save the list: {e}"));
        }
    }

    fn poll(&mut self) {
        while let Ok(Msg::Got {
            target,
            view,
            result,
        }) = self.rx.try_recv()
        {
            if self.sessions.contains_key(&target) {
                if let Ok(t) = &result {
                    self.noticed(&target, view, t);
                }
                self.data.insert(
                    (target, view),
                    Entry {
                        result,
                        at: Instant::now(),
                    },
                );
            }
        }
        if let Some(rx) = &self.contexts_rx
            && let Ok(r) = rx.try_recv()
        {
            if let Some(add) = &mut self.add {
                add.contexts = Some(r);
            }
            self.contexts_rx = None;
        }
        if let Some(rx) = &self.missing_rx
            && let Ok(m) = rx.try_recv()
        {
            self.missing_here = Some(m);
            self.missing_rx = None;
        }
        if let Some(rx) = &self.clusters_rx
            && let Ok(r) = rx.try_recv()
        {
            if let Some(add) = &mut self.add {
                add.clusters = Some(r);
            }
            self.clusters_rx = None;
        }
    }

    /// New alerts become a notification (on a thread); disk use becomes a trend sample.
    fn noticed(&mut self, target: &str, view: View, t: &Table) {
        let now = alerts::find(view, t);
        let key = (target.to_string(), view);
        let before = self.alerts.get(&key).cloned().unwrap_or_default();
        let fresh: Vec<String> = alerts::new_since(&before, &now)
            .into_iter()
            .cloned()
            .collect();
        if self.notify && !fresh.is_empty() {
            let run = self.run.clone();
            let text = fresh.join("; ");
            let title = format!("Lookout: {target}");
            std::thread::spawn(move || {
                let _ = run.run(&alerts::notify_argv(&title, &text));
            });
        }
        self.alerts.insert(key, now);
        if view == View::Disk {
            self.sample_disks(target, t);
        }
    }

    fn sample_disks(&mut self, target: &str, t: &Table) {
        let col = |n: &str| t.columns.iter().position(|c| c == n);
        let (Some(m), Some(u), Some(s)) = (col("Mount"), col("Used"), col("Size")) else {
            return;
        };
        let at = crate::session::unix_now();
        let mut lines = String::new();
        for r in &t.rows {
            let (Some(used), Some(total)) = (views::number(&r[u]), views::number(&r[s])) else {
                continue;
            };
            let last = self
                .history
                .iter()
                .rev()
                .find(|(tg, mt, _)| tg == target && *mt == r[m])
                .map(|(_, _, s)| s.at);
            if last.is_some_and(|l| at - l < 600) {
                continue;
            }
            let sample = trends::Sample { at, used, total };
            lines.push_str(&trends::line(target, &r[m], sample));
            self.history
                .push((target.to_string(), r[m].clone(), sample));
        }
        if !lines.is_empty()
            && let Some(file) = trends::file()
        {
            std::thread::spawn(move || {
                use std::io::Write;
                if let Some(d) = file.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(file)
                {
                    let _ = f.write_all(lines.as_bytes());
                }
            });
        }
    }

    /// The disk table with when each disk will be full, from its samples.
    fn with_trend(&self, target: &str, t: &Table) -> Table {
        let Some(m) = t.columns.iter().position(|c| c == "Mount") else {
            return t.clone();
        };
        let now = crate::session::unix_now();
        let mut out = t.clone();
        out.columns.push("Full".into());
        for r in &mut out.rows {
            let samples: Vec<trends::Sample> = self
                .history
                .iter()
                .filter(|(tg, mt, _)| tg == target && *mt == r[m])
                .map(|(_, _, s)| *s)
                .collect();
            r.push(trends::days_to_full(&samples, now).map_or(String::new(), trends::words));
        }
        // "Full" is now taken by the percentage; the new column says when.
        if let Some(last) = out.columns.last_mut() {
            *last = "Full when".into();
        }
        out
    }

    /// Every alert now, with its target.
    pub fn all_alerts(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .alerts
            .iter()
            .filter(|((t, _), _)| self.sessions.contains_key(t))
            .flat_map(|((t, _), a)| a.iter().map(move |a| format!("{t}: {a}")))
            .collect();
        v.sort();
        v
    }

    /// The views that should be on screen: what each session keeps fresh.
    fn wanted(&self, active: bool) -> HashMap<String, Vec<View>> {
        let mut out: HashMap<String, Vec<View>> = HashMap::new();
        if !active {
            return out;
        }
        for t in &self.targets {
            let on = match &self.selection {
                Selection::One(n) => *n == t.name,
                Selection::All => views::views_for(&t.kind).contains(&self.view),
            };
            if on && views::views_for(&t.kind).contains(&self.view) {
                out.entry(t.name.clone()).or_default().push(self.view);
            }
        }
        out
    }

    /// Background work for every frame. Off screen, every session idles: nothing is asked.
    pub fn logic(&mut self, ctx: &egui::Context, active: bool) {
        self.poll();
        let wanted = self.wanted(active);
        for (name, s) in &self.sessions {
            s.want(wanted.get(name).map_or(&[][..], Vec::as_slice));
        }
        if active && ctx.input_mut(|i| i.consume_shortcut(&REFRESH_KEY)) {
            for s in self.sessions.values() {
                s.refresh();
            }
        }
    }

    /// The views the top bar offers for the selection.
    fn offered(&self) -> Vec<View> {
        match self.selected_target() {
            Some(t) => views::views_for(&t.kind).to_vec(),
            None => views::ALL
                .into_iter()
                .filter(|v| {
                    self.targets.iter().any(|t| {
                        self.sessions.contains_key(&t.name) && views::views_for(&t.kind).contains(v)
                    })
                })
                .collect(),
        }
    }

    fn select(&mut self, s: Selection) {
        self.selection = s;
        let offered = self.offered();
        if !offered.contains(&self.view)
            && let Some(v) = offered.first()
        {
            self.view = *v;
        }
        self.sort = None;
    }

    pub fn menus(&self) -> Vec<Menu> {
        let item = MenuItem::action;
        let mut target = Vec::new();
        match self.selected_target() {
            Some(t) => {
                let connected = self.sessions.contains_key(&t.name);
                for (i, (_, label, enabled)) in item_actions(connected).into_iter().enumerate() {
                    if i == 4 {
                        target.push(MenuItem::Separator);
                    }
                    target.push(item(&format!("target.{i}"), label).enabled(enabled));
                }
            }
            None => target.push(item("target.none", "Select a Target").enabled(false)),
        }
        let mut view: Vec<MenuItem> = self
            .offered()
            .into_iter()
            .map(|v| item(&format!("view.{}", v.key()), v.name()).checked(v == self.view))
            .collect();
        view.push(MenuItem::Separator);
        view.push(item("view.notify", "Notify About New Alerts").checked(self.notify));
        vec![
            Menu {
                title: "File".into(),
                items: vec![
                    item("file.add", "Add Computer or Cluster…"),
                    item("file.refresh", "Refresh")
                        .shortcut(REFRESH_KEY)
                        .enabled(!self.sessions.is_empty()),
                ],
            },
            Menu {
                title: "View".into(),
                items: view,
            },
            Menu {
                title: "Target".into(),
                items: target,
            },
        ]
    }

    pub fn menu_action(&mut self, ctx: &egui::Context, id: &str) {
        if id == "file.add" {
            self.add = Some(Add::default());
        } else if id == "file.refresh" {
            for s in self.sessions.values() {
                s.refresh();
            }
        } else if id == "view.notify" {
            self.notify = !self.notify;
        } else if let Some(v) = id.strip_prefix("view.").and_then(View::from_key) {
            self.view = v;
            self.sort = None;
        } else if let Some(i) = id
            .strip_prefix("target.")
            .and_then(|i| i.parse::<usize>().ok())
            && let Some(t) = self.selected_target().map(|t| t.name.clone())
        {
            let connected = self.sessions.contains_key(&t);
            if let Some((action, _, true)) = item_actions(connected).into_iter().nth(i) {
                self.apply(ctx, &t, action);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut todo: Option<(String, Action)> = None;
        self.list(ui, &mut todo);
        self.top_bar(ui, &mut todo);
        self.status_bar(ui);
        self.pod_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| self.body(ui, &mut todo));
        if let Some((name, a)) = todo {
            self.apply(&ctx, &name, a);
        }
        self.add_sheet(&ctx);
    }

    fn state(&self, name: &str) -> (&'static str, egui::Color32, egui::Color32) {
        let ok = egui::Color32::from_rgb(0x3f, 0xa3, 0x6a);
        let warn = egui::Color32::from_rgb(0xd0, 0x8a, 0x2c);
        let bad = egui::Color32::from_rgb(0xd0, 0x4a, 0x3a);
        let off = egui::Color32::GRAY;
        if !self.sessions.contains_key(name) {
            return ("not connected", off, off);
        }
        let mut last: Option<&Entry> = None;
        for ((t, _), e) in &self.data {
            if t == name && last.is_none_or(|l| e.at > l.at) {
                last = Some(e);
            }
        }
        match last.map(|e| &e.result) {
            None => ("connecting…", warn, warn),
            Some(Ok(_)) => ("connected", ok, ok),
            Some(Err(p)) if p.denied.is_some() => ("refused", bad, bad),
            Some(Err(p)) if p.missing.is_some() => ("connected, a CLI is missing", warn, warn),
            Some(Err(p)) if p.missing_here.is_some() => {
                ("a tool is missing on this Mac", warn, warn)
            }
            Some(Err(_)) => ("failed", bad, bad),
        }
    }

    fn list(&mut self, ui: &mut egui::Ui, todo: &mut Option<(String, Action)>) {
        egui::Panel::left("lookout-list")
            .resizable(true)
            .default_size(230.0)
            .min_size(180.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.strong("Computers and clusters");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+").on_hover_text("Add a computer or cluster").clicked() {
                            self.add = Some(Add::default());
                        }
                    });
                });
                ui.add_space(4.0);
                let connected = self.sessions.len();
                if ui
                    .selectable_label(
                        self.selection == Selection::All,
                        format!("All connected ({connected})"),
                    )
                    .clicked()
                {
                    self.select(Selection::All);
                }
                ui.separator();
                if self.targets.is_empty() {
                    ui.weak("Nothing yet. Add a computer you reach with ssh, or a kubectl context (EKS, AKS, GKE or any cluster).");
                }
                let names: Vec<(String, String)> =
                    self.targets.iter().map(|t| (t.name.clone(), t.address())).collect();
                for (name, address) in names {
                    let (word, dot, _) = self.state(&name);
                    let selected = self.selection == Selection::One(name.clone());
                    let r = ui
                        .horizontal(|ui| {
                            ui.label(egui::RichText::new("●").color(dot)).on_hover_text(word);
                            ui.vertical(|ui| {
                                let r = ui.selectable_label(selected, &name);
                                ui.label(egui::RichText::new(&address).small().weak());
                                r
                            })
                            .inner
                        })
                        .inner;
                    if r.clicked() {
                        self.select(Selection::One(name.clone()));
                    }
                    if r.double_clicked() && !self.sessions.contains_key(&name) {
                        *todo = Some((name.clone(), Action::Connect));
                    }
                    let is_on = self.sessions.contains_key(&name);
                    r.context_menu(|ui| {
                        for (i, (action, label, enabled)) in item_actions(is_on).into_iter().enumerate() {
                            if i == 4 {
                                ui.separator();
                            }
                            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                                *todo = Some((name.clone(), action));
                                ui.close();
                            }
                        }
                    });
                }
                if !self.bad_lines.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} line(s) of the list could not be read and were left out",
                            self.bad_lines.len()
                        ))
                        .small()
                        .color(ui.visuals().warn_fg_color),
                    )
                    .on_hover_text(self.bad_lines.join("\n"));
                }
            });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, todo: &mut Option<(String, Action)>) {
        egui::Panel::top("lookout-top").show(ui, |ui| {
            ui.horizontal(|ui| {
                for v in self.offered() {
                    if ui.selectable_label(self.view == v, v.name()).clicked() {
                        self.view = v;
                        self.sort = None;
                    }
                }
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Search")
                        .desired_width(180.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(t) = self.selected_target() {
                        let name = t.name.clone();
                        let connected = self.sessions.contains_key(&name);
                        for (action, label, enabled) in
                            item_actions(connected).into_iter().take(3).rev()
                        {
                            if enabled && ui.button(label).clicked() {
                                *todo = Some((name.clone(), action));
                            }
                        }
                    }
                });
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("lookout-status").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(t) = self.selected_target() {
                    let (word, _, color) = self.state(&t.name);
                    ui.label(egui::RichText::new(word).color(color));
                    if let Some(e) = self.data.get(&(t.name.clone(), self.view)) {
                        ui.weak(format!("· asked {} s ago", e.at.elapsed().as_secs()));
                    }
                } else {
                    ui.weak(format!("{} connected", self.sessions.len()));
                }
                let all = self.all_alerts();
                if !all.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("· {} alert(s)", all.len()))
                            .color(ui.visuals().warn_fg_color),
                    )
                    .on_hover_text(all.join("\n"));
                }
                ui.weak("· only reads: no exec, no changes");
                if let Some(n) = &self.note {
                    ui.label(egui::RichText::new(n).color(ui.visuals().warn_fg_color));
                }
            });
        });
    }

    fn body(&mut self, ui: &mut egui::Ui, todo: &mut Option<(String, Action)>) {
        match self.selection.clone() {
            Selection::One(name) => {
                if !self.sessions.contains_key(&name) {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        ui.weak(match self.target(&name) {
                            Some(t) => format!(
                                "{name} is not connected. It is reached with {}.",
                                t.address()
                            ),
                            None => "Choose a computer or cluster.".into(),
                        });
                        ui.add_space(8.0);
                        if self.target(&name).is_some() && ui.button("Connect").clicked() {
                            *todo = Some((name.clone(), Action::Connect));
                        }
                    });
                    return;
                }
                match self.data.get(&(name.clone(), self.view)).map(|e| &e.result) {
                    None => {
                        ui.centered_and_justified(|ui| {
                            ui.spinner();
                        });
                    }
                    Some(Err(p)) => problem(ui, p),
                    Some(Ok(t)) => {
                        let t = if self.view == View::Disk {
                            self.with_trend(&name, t)
                        } else {
                            t.clone()
                        };
                        let picked = self.table(ui, &t, self.view == View::Pods);
                        if let Some(row) = picked {
                            self.pick_pod(&name, &row);
                        }
                    }
                }
            }
            Selection::All => {
                let mut parts: Vec<(String, Table)> = Vec::new();
                let mut problems: Vec<(String, String)> = Vec::new();
                for t in &self.targets {
                    if !self.sessions.contains_key(&t.name) {
                        continue;
                    }
                    match self
                        .data
                        .get(&(t.name.clone(), self.view))
                        .map(|e| &e.result)
                    {
                        Some(Ok(table)) => parts.push((t.name.clone(), table.clone())),
                        Some(Err(p)) => problems.push((
                            t.name.clone(),
                            p.denied.as_ref().map_or(p.text.clone(), |d| d.title()),
                        )),
                        None => {}
                    }
                }
                if self.sessions.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.weak(
                            "Connect one or more computers or clusters to see them side by side.",
                        );
                    });
                    return;
                }
                for (name, text) in &problems {
                    ui.label(
                        egui::RichText::new(format!("{name}: {}", first_line(text)))
                            .color(ui.visuals().warn_fg_color),
                    );
                }
                let refs: Vec<(&str, &Table)> =
                    parts.iter().map(|(n, t)| (n.as_str(), t)).collect();
                let merged = views::merge(&refs);
                self.table(ui, &merged, false);
            }
        }
    }

    /// Asks for a pod's logs and events, on a thread.
    fn pick_pod(&mut self, target: &str, row: &[String]) {
        let (Some(namespace), Some(name)) = (row.first(), row.get(1)) else {
            return;
        };
        let Some(Kind::Kube { context }) = self.target(target).map(|t| t.kind.clone()) else {
            return;
        };
        let (tx, rx) = channel();
        let (run, wake) = (self.run.clone(), self.wake.clone());
        let (ns, pod) = (namespace.clone(), name.clone());
        std::thread::spawn(move || {
            let logs = command::pod_logs_argv(&context, &ns, &pod).and_then(|a| run.run(&a));
            let events = command::pod_events_argv(&context, &ns, &pod)
                .and_then(|a| run.run(&a))
                .and_then(|o| views::parse(View::Events, &o, crate::session::unix_now()));
            let _ = tx.send((logs, events));
            wake.request_repaint();
        });
        self.pod = Some(Pod {
            target: target.to_string(),
            namespace: namespace.clone(),
            name: name.clone(),
            logs: None,
            events: None,
            rx: Some(rx),
        });
    }

    fn pod_panel(&mut self, ui: &mut egui::Ui) {
        let show = self.view == View::Pods
            && self
                .pod
                .as_ref()
                .is_some_and(|p| self.selection == Selection::One(p.target.clone()));
        if !show {
            return;
        }
        let mut close = false;
        egui::Panel::bottom("lookout-pod")
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                let Some(p) = &mut self.pod else {
                    return;
                };
                if let Some(rx) = &p.rx
                    && let Ok((logs, events)) = rx.try_recv()
                {
                    p.logs = Some(logs);
                    p.events = Some(events);
                    p.rx = None;
                }
                ui.horizontal(|ui| {
                    ui.strong(format!("{}/{}", p.namespace, p.name));
                    ui.weak("the last 200 lines of every container, and its events");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Close").clicked() {
                            close = true;
                        }
                    });
                });
                ui.separator();
                if p.rx.is_some() {
                    ui.spinner();
                    return;
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if let Some(Ok(t)) = &p.events {
                            for r in &t.rows {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}  {}  {}  {}",
                                        r[0], r[2], r[3], r[5]
                                    ))
                                    .small()
                                    .color(
                                        if r[2] == "Warning" {
                                            ui.visuals().warn_fg_color
                                        } else {
                                            ui.visuals().weak_text_color()
                                        },
                                    ),
                                );
                            }
                            ui.separator();
                        }
                        match &p.logs {
                            Some(Ok(text)) if text.trim().is_empty() => {
                                ui.weak("No log lines.");
                            }
                            Some(Ok(text)) => {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(text).monospace().small())
                                        .wrap(),
                                );
                            }
                            Some(Err(e)) => {
                                let why =
                                    crate::denied::explain(e).map_or(e.clone(), |d| d.title());
                                ui.label(
                                    egui::RichText::new(why).color(ui.visuals().warn_fg_color),
                                );
                            }
                            None => {}
                        }
                    });
            });
        if close {
            self.pod = None;
        }
    }

    /// Draws a table; with `pick`, a click on a row returns it.
    fn table(&mut self, ui: &mut egui::Ui, t: &Table, pick: bool) -> Option<Vec<String>> {
        if let Some(note) = &t.note {
            ui.weak(note);
        }
        let mut rows = views::filter(t, &self.query);
        if let Some((col, desc)) = self.sort {
            views::sort_rows(&mut rows, col, t.numeric.contains(&col), desc);
        }
        if rows.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak(if t.rows.is_empty() {
                    "Nothing here."
                } else {
                    "Nothing matches the search."
                });
            });
            return None;
        }
        use egui_extras::{Column, TableBuilder};
        ui.style_mut().interaction.selectable_labels = false;
        let n = t.columns.len();
        let mut b = TableBuilder::new(ui).striped(true).resizable(true);
        if pick {
            b = b.sense(egui::Sense::click());
        }
        for i in 0..n {
            b = b.column(if i + 1 == n {
                Column::remainder().clip(true)
            } else {
                Column::auto().at_least(50.0).clip(true)
            });
        }
        let mut clicked = None;
        let mut picked: Option<Vec<String>> = None;
        // The overview is label and value: no header to sort by.
        let height = if t.columns.iter().all(String::is_empty) {
            0.0
        } else {
            22.0
        };
        b.header(height, |mut h| {
            for (i, c) in t.columns.iter().enumerate() {
                h.col(|ui| {
                    let arrow = match self.sort {
                        Some((s, true)) if s == i => " ▼",
                        Some((s, false)) if s == i => " ▲",
                        _ => "",
                    };
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new(format!("{c}{arrow}")).strong())
                                .frame(false),
                        )
                        .clicked()
                    {
                        clicked = Some(i);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(22.0, rows.len(), |mut row| {
                let r = rows[row.index()];
                for (i, cell) in r.iter().enumerate() {
                    row.col(|ui| {
                        if t.numeric.contains(&i) {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(cell);
                                },
                            );
                        } else {
                            ui.add(egui::Label::new(cell).truncate());
                        }
                    });
                }
                if pick && row.response().clicked() {
                    picked = Some(r.clone());
                }
            });
        });
        if picked.is_some() {
            return picked;
        }
        if let Some(i) = clicked {
            self.sort = match self.sort {
                Some((s, d)) if s == i => Some((i, !d)),
                _ => Some((i, t.numeric.contains(&i))),
            };
        }
        None
    }

    fn add_sheet(&mut self, ctx: &egui::Context) {
        let Some(add) = &mut self.add else {
            return;
        };
        if self.missing_here.is_none() && self.missing_rx.is_none() {
            let (tx, rx) = channel();
            let (run, wake) = (self.run.clone(), self.wake.clone());
            std::thread::spawn(move || {
                let missing: Vec<&'static str> = ["ssh", "kubectl", "aws"]
                    .into_iter()
                    .filter(|p| run.first_missing(&[*p]).is_some())
                    .collect();
                let _ = tx.send(missing);
                wake.request_repaint();
            });
            self.missing_rx = Some(rx);
        }
        if add.kind == AddKind::Kube && !add.asked {
            add.asked = true;
            let (tx, rx) = channel();
            let (run, wake) = (self.run.clone(), self.wake.clone());
            std::thread::spawn(move || {
                let r = run
                    .run(&command::kube_contexts_argv())
                    .map(|o| command::parse_contexts(&o));
                let _ = tx.send(r);
                wake.request_repaint();
            });
            self.contexts_rx = Some(rx);
        }
        let mut done: Option<bool> = None;
        let mut load_clusters = false;
        egui::Modal::new(egui::Id::unique("lookout-add")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Add a computer or cluster");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut add.kind, AddKind::Ssh, "Computer (ssh)");
                ui.selectable_value(&mut add.kind, AddKind::Kube, "Cluster (kubectl)");
                ui.selectable_value(&mut add.kind, AddKind::Ecs, "ECS (aws)");
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut add.kind, AddKind::Cloud(Cloud::Azure), "Container Apps (az)");
                ui.selectable_value(&mut add.kind, AddKind::Cloud(Cloud::Google), "Cloud Run (gcloud)");
                ui.selectable_value(&mut add.kind, AddKind::Cloud(Cloud::Stackit), "STACKIT (stackit)");
            });
            let tool = match add.kind {
                AddKind::Ssh => "ssh",
                AddKind::Kube => "kubectl",
                AddKind::Ecs => "aws",
                AddKind::Cloud(Cloud::Azure) => "az",
                AddKind::Cloud(Cloud::Google) => "gcloud",
                AddKind::Cloud(Cloud::Stackit) => "stackit",
            };
            if self.missing_here.as_ref().is_some_and(|m| m.contains(&tool)) {
                let hint = crate::tools::install_hint(tool)
                    .map_or(String::new(), |h| format!(": {h}"));
                ui.label(
                    egui::RichText::new(format!("{tool} is not installed on this Mac{hint}"))
                        .color(ui.visuals().warn_fg_color),
                );
            }
            ui.add_space(6.0);
            egui::Grid::new("lookout-add-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut add.name);
                ui.end_row();
                if let AddKind::Cloud(cloud) = add.kind {
                    let (a, b) = cloud.keys();
                    let required = cloud == Cloud::Stackit;
                    ui.label(capital(a));
                    ui.add(egui::TextEdit::singleline(&mut add.scope).hint_text(if required {
                        "required"
                    } else {
                        "the CLI's default if empty"
                    }));
                    ui.end_row();
                    ui.label(capital(b));
                    ui.add(egui::TextEdit::singleline(&mut add.place).hint_text("all if empty"));
                    ui.end_row();
                } else if add.kind == AddKind::Ecs {
                    ui.label("Profile");
                    ui.add(egui::TextEdit::singleline(&mut add.profile).hint_text("default if empty"));
                    ui.end_row();
                    ui.label("Region");
                    ui.add(egui::TextEdit::singleline(&mut add.region).hint_text("the profile's if empty"));
                    ui.end_row();
                    ui.label("Cluster");
                    ui.horizontal(|ui| {
                        match &add.clusters {
                            Some(Ok(list)) if !list.is_empty() => {
                                egui::ComboBox::from_id_salt("lookout-cluster")
                                    .selected_text(if add.cluster.is_empty() { "Choose…" } else { add.cluster.as_str() })
                                    .width(200.0)
                                    .show_ui(ui, |ui| {
                                        for c in list {
                                            ui.selectable_value(&mut add.cluster, c.clone(), c);
                                        }
                                    });
                            }
                            _ => {
                                ui.add(egui::TextEdit::singleline(&mut add.cluster).desired_width(200.0));
                            }
                        }
                        if self.clusters_rx.is_some() {
                            ui.spinner();
                        } else if ui.small_button("List").on_hover_text("aws ecs list-clusters").clicked() {
                            load_clusters = true;
                        }
                    });
                    ui.end_row();
                } else if add.kind == AddKind::Kube {
                    ui.label("Context");
                    match &add.contexts {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.weak("Asking kubectl…");
                            });
                        }
                        Some(Ok(list)) if !list.is_empty() => {
                            egui::ComboBox::from_id_salt("lookout-context")
                                .selected_text(if add.context.is_empty() { "Choose…" } else { add.context.as_str() })
                                .width(280.0)
                                .show_ui(ui, |ui| {
                                    for c in list {
                                        ui.selectable_value(&mut add.context, c.clone(), c);
                                    }
                                });
                        }
                        Some(_) => {
                            ui.text_edit_singleline(&mut add.context);
                        }
                    }
                    ui.end_row();
                } else {
                    ui.label("Host");
                    ui.add(egui::TextEdit::singleline(&mut add.host).hint_text("devbox or user@host"));
                    ui.end_row();
                    ui.label("Through");
                    ui.add(egui::TextEdit::singleline(&mut add.via).hint_text("jump host or proxy (optional)"));
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(match add.kind {
                    AddKind::Kube => "EKS: aws eks update-kubeconfig. AKS: az aks get-credentials. GKE: gcloud container clusters get-credentials. Lookout only runs kubectl get.",
                    AddKind::Ecs => "Uses your own aws CLI and its login (aws sso login). Lookout only runs aws ecs list-* and describe-*.",
                    AddKind::Cloud(Cloud::Azure) => "Uses your own az and its login (az login, and az extension add -n containerapp). Lookout only runs az containerapp list.",
                    AddKind::Cloud(Cloud::Google) => "Uses your own gcloud and its login (gcloud auth login). Lookout only runs gcloud run services list.",
                    AddKind::Cloud(Cloud::Stackit) => "Uses your own stackit CLI and its login (stackit auth login). Lookout only runs stackit server list. For SKE clusters, add their kubeconfig as a kubectl cluster.",
                    AddKind::Ssh => "Uses your own ssh, ~/.ssh/config and keys; it never asks for a password. On the computer, Lookout runs the suite's command lines (redline-cli, rustdu-cli, relay-cli, ignition-cli, scout-cli) if they are installed.",
                })
                .small()
                .weak(),
            );
            if let Some(Err(e)) = &add.clusters
                && add.kind == AddKind::Ecs
            {
                let why = crate::denied::explain(e).map_or(e.clone(), |d| d.title());
                ui.label(egui::RichText::new(first_line(&why)).color(ui.visuals().warn_fg_color));
            }
            if let Some(e) = &add.error {
                ui.label(egui::RichText::new(e).color(ui.visuals().error_fg_color));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Add and Connect").clicked() {
                    done = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if load_clusters {
            let (tx, rx) = channel();
            let (run, wake) = (self.run.clone(), self.wake.clone());
            let (profile, region) = (optional(&add.profile), optional(&add.region));
            std::thread::spawn(move || {
                let r = command::aws_argv(
                    profile.as_deref(),
                    region.as_deref(),
                    "ecs",
                    "list-clusters",
                    &[],
                )
                .and_then(|argv| run.run(&argv))
                .and_then(|o| command::parse_clusters(&o));
                let _ = tx.send(r);
                wake.request_repaint();
            });
            self.clusters_rx = Some(rx);
        }
        match done {
            Some(true) => {
                let t = add.target();
                let taken = self.targets.iter().any(|o| o.name == t.name);
                match targets::check(&t) {
                    Err(e) => add.error = Some(e),
                    Ok(()) if taken => add.error = Some("That name is already in the list".into()),
                    Ok(()) => {
                        let name = t.name.clone();
                        self.targets.push(t);
                        self.add = None;
                        self.save();
                        self.connect(&name);
                        self.select(Selection::One(name));
                    }
                }
            }
            Some(false) => self.add = None,
            None => {}
        }
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

/// A view that could not be shown: a refusal gets its layer and who can change it.
fn problem(ui: &mut egui::Ui, p: &Problem) {
    ui.add_space(12.0);
    if let Some(d) = &p.denied {
        ui.heading(egui::RichText::new(d.title()).color(ui.visuals().error_fg_color));
        ui.add_space(4.0);
        ui.label(d.meaning());
        ui.add_space(6.0);
        egui::Grid::new("lookout-denied")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                let mut row = |k: &str, v: &Option<String>| {
                    if let Some(v) = v {
                        ui.weak(k);
                        ui.add(egui::Label::new(egui::RichText::new(v).monospace()).wrap());
                        ui.end_row();
                    }
                };
                row("Who", &d.who);
                row("Wanted", &d.action);
                row("On", &d.resource);
                row("Rule", &d.policy);
                let kind = match d.explicit {
                    Some(true) => Some("a rule says no (explicit deny)".to_string()),
                    Some(false) => Some("nothing allows it (no grant)".to_string()),
                    None => None,
                };
                row("How", &kind);
            });
    } else if let Some(tool) = &p.missing_here {
        ui.heading(format!("{tool} is not installed on this Mac"));
        ui.add_space(4.0);
        ui.label(format!(
            "Lookout uses your own {tool} to reach this target. Install it, then Refresh:"
        ));
        match crate::tools::install_hint(tool) {
            Some(hint) => {
                ui.horizontal(|ui| {
                    ui.monospace(hint);
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(hint.to_string());
                    }
                });
            }
            None => {
                ui.weak("See the tool's own installation guide.");
            }
        }
        ui.weak("Lookout looks for it on your PATH and in /opt/homebrew/bin, /usr/local/bin and ~/.local/bin.");
    } else if let Some(cli) = &p.missing {
        ui.heading(format!("{cli} is not installed on this computer"));
        ui.add_space(4.0);
        let app = match cli.as_str() {
            "redline-cli" => "Redline",
            "rustdu-cli" => "RustDU",
            "relay-cli" => "Relay",
            "ignition-cli" => "Ignition",
            _ => "Scout",
        };
        ui.label("Install it there once, for the user Lookout logs in as:");
        ui.monospace(format!(
            "cargo install --git https://github.com/7ucardie/{app} --bin {cli}"
        ));
    } else {
        ui.heading(egui::RichText::new("Could not ask").color(ui.visuals().warn_fg_color));
    }
    ui.add_space(8.0);
    ui.collapsing("What the tool said", |ui| {
        ui.add(egui::Label::new(egui::RichText::new(&p.text).monospace().small()).wrap());
    });
}

/// Lookout on its own.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Lookout")
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([760.0, 420.0])
            .with_app_id("lookout")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/lookout.png"))
                    .expect("bundled icon is a valid png"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "Lookout",
        opts,
        Box::new(|cc| {
            Ok(Box::new(Window(
                App::new(&cc.egui_ctx, Arc::new(command::System::default()), false),
                Suite::default(),
            )))
        }),
    )?;
    Ok(())
}

/// The app as the only thing in its own window, with the way to the rest of the suite.
struct Window(App, Suite);

/// Whether the suite window is open, and the bundles found when it opened.
#[derive(Default)]
struct Suite {
    open: bool,
    found: Option<Vec<Option<std::path::PathBuf>>>,
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.0.logic(ctx, true);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::suite::strip(ui, &mut self.1.open);
        self.0.ui(ui);
        let ctx = ui.ctx().clone();
        crate::suite::window(&ctx, &mut self.1.open, "Lookout", &mut self.1.found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Never;
    impl Run for Never {
        fn run(&self, _: &[String]) -> Result<String, String> {
            Err("not in tests".into())
        }
    }

    fn app() -> App {
        let mut a = App::new(&egui::Context::default(), Arc::new(Never), true);
        a.targets = vec![
            Target {
                name: "devbox".into(),
                kind: Kind::Ssh {
                    host: "devbox".into(),
                    via: None,
                },
            },
            Target {
                name: "prod".into(),
                kind: Kind::Kube {
                    context: "prod".into(),
                },
            },
        ];
        a
    }

    #[test]
    fn the_add_sheet_makes_a_target_of_each_kind() {
        let mut add = Add {
            kind: AddKind::Ecs,
            cluster: " shop ".into(),
            region: "eu-west-1".into(),
            ..Default::default()
        };
        assert_eq!(
            add.target(),
            Target {
                name: "shop".into(),
                kind: Kind::Ecs {
                    cluster: "shop".into(),
                    profile: None,
                    region: Some("eu-west-1".into())
                }
            }
        );
        add.kind = AddKind::Ssh;
        add.host = "admin@198.51.100.7".into();
        add.via = "bastion".into();
        add.name = "web".into();
        assert_eq!(add.target().address(), "ssh admin@198.51.100.7 via bastion");
        assert_eq!(add.target().name, "web");
    }

    #[test]
    fn the_actions_follow_the_connection() {
        let off = item_actions(false);
        let on = item_actions(true);
        assert_eq!(off.len(), on.len());
        assert!(off[0].2 && !off[1].2 && !off[2].2);
        assert!(!on[0].2 && on[1].2 && on[2].2);
        assert_eq!(off.last().unwrap().1, "Remove from List");
    }

    #[test]
    fn the_target_menu_is_the_same_list_as_the_right_click_menu() {
        let mut a = app();
        a.select(Selection::One("devbox".into()));
        let menus = a.menus();
        let target = &menus.iter().find(|m| m.title == "Target").unwrap().items;
        let labels: Vec<&str> = target
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        let want: Vec<&str> = item_actions(false).iter().map(|(_, l, _)| *l).collect();
        assert_eq!(labels, want);
        let ids = crate::menu::ids(&menus);
        assert!(ids.contains(&"view.processes") && !ids.contains(&"view.pods"));
    }

    #[test]
    fn only_what_is_on_screen_is_asked_for() {
        let mut a = app();
        a.select(Selection::One("prod".into()));
        assert_eq!(a.view, View::Nodes);
        let w = a.wanted(true);
        assert_eq!(w.get("prod"), Some(&vec![View::Nodes]));
        assert!(!w.contains_key("devbox"));
        assert!(a.wanted(false).is_empty());
        a.selection = Selection::All;
        a.view = View::Processes;
        let w = a.wanted(true);
        assert_eq!(w.get("devbox"), Some(&vec![View::Processes]));
        assert!(!w.contains_key("prod"));
    }
}
