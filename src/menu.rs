//! The menus as data: the half of the suite's menu contract that Patina reads, the same types
//! field for field as Redline's, Ignition's, Relay's and Scout's src/menu.rs. Lookout draws no
//! native menu bar of its own yet, so the muda half is left out.

use eframe::egui;

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub title: String,
    pub items: Vec<MenuItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    Action {
        /// Handed back to `App::menu_action`.
        id: String,
        label: String,
        enabled: bool,
        /// Some for an item that shows a tick.
        checked: Option<bool>,
        shortcut: Option<egui::KeyboardShortcut>,
    },
    Submenu(Menu),
    Separator,
}

impl MenuItem {
    pub fn action(id: &str, label: &str) -> MenuItem {
        MenuItem::Action {
            id: id.to_string(),
            label: label.to_string(),
            enabled: true,
            checked: None,
            shortcut: None,
        }
    }

    pub fn enabled(mut self, on: bool) -> MenuItem {
        if let MenuItem::Action { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }

    pub fn checked(mut self, on: bool) -> MenuItem {
        if let MenuItem::Action { checked, .. } = &mut self {
            *checked = Some(on);
        }
        self
    }

    pub fn shortcut(mut self, keys: egui::KeyboardShortcut) -> MenuItem {
        if let MenuItem::Action { shortcut, .. } = &mut self {
            *shortcut = Some(keys);
        }
        self
    }
}

/// Every action id in these menus, submenus included, in order.
pub fn ids(menus: &[Menu]) -> Vec<&str> {
    fn walk<'a>(items: &'a [MenuItem], out: &mut Vec<&'a str>) {
        for item in items {
            match item {
                MenuItem::Action { id, .. } => out.push(id),
                MenuItem::Submenu(menu) => walk(&menu.items, out),
                MenuItem::Separator => {}
            }
        }
    }
    let mut out = Vec::new();
    for menu in menus {
        walk(&menu.items, &mut out);
    }
    out
}
