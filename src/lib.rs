//! Lookout: the user's other computers and clusters, next to their Mac. A computer is reached with the
//! user's own ssh and shows what the suite's command lines say there (processes, disks, findings); a
//! cluster is a kubectl context (EKS, AKS, GKE or any other) and shows its nodes, pods, deployments
//! and events. Several are connected at once, each in a session of its own. It only reads, and when
//! a cloud refuses, `denied` says which layer refused. `App` is its window, on its own (`run`) or as a
//! section of Patina (`App::embedded`).

pub mod alerts;
pub mod cli;
pub mod command;
pub mod denied;
pub mod ecs;
mod gui;
pub mod menu;
pub mod session;
/// The rest of the Patina suite, as the window on its own shows it; the same file in every app.
pub mod suite;
pub mod targets;
pub mod tools;
pub mod trends;
pub mod views;

pub use gui::{Action, App, Link, Selection, item_actions, run};
pub use menu::{Menu, MenuItem};
