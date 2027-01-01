//! Closed inventory. Only a static binding can cross the storage boundary.
mod events;
mod report;
const BUILD: &str = env!("USAGE_BUILD");
const VERSION: &str = env!("USAGE_INVENTORY");
use super::*;
pub use events::{background, preflight, View};
use events::{control, Control};
use support::App;
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Surface {
    Overview,
    Linear,
    LinearHelp,
    TaskList,
    LinkPicker,
    Menu,
    Details,
    Report,
    Preview,
    Prs,
    TabNumber,
    SessionNumber,
    Dashboard,
    Sessions,
    Repos,
    Tags,
    Compose,
    TaskDraft,
    TaskOptions,
    Presets,
    Confirm,
    MergeConfirm,
    Close,
    Project,
    Agent,
    Cli,
    Internal,
    Picker,
    Lua,
}
use Surface::*;
// Each surface must explicitly opt into visit tracking or be a non-menu
// entry point. Picker visits carry their own catalog action.
macro_rules! screens {
    ($($screen:ident),+) => {
        const SCREENS:&[Surface]=&[$($screen),+];
        impl Surface {
            fn records_visits(self)->bool {
                match self {
                    $($screen)|+ => true,
                    Project | Agent | Cli | Internal | Lua => false,
                }
            }
        }
    }
}
screens!(
    TaskList,
    LinkPicker,
    Overview,
    Linear,
    LinearHelp,
    Menu,
    Details,
    Report,
    Preview,
    Prs,
    TabNumber,
    SessionNumber,
    Dashboard,
    Sessions,
    Repos,
    Tags,
    Compose,
    TaskDraft,
    TaskOptions,
    Presets,
    Confirm,
    MergeConfirm,
    Close,
    Picker
);
#[derive(Clone, Copy)]
enum Policy {
    Native,
    Track,
    WithMenu(Action),
    Exempt(&'static str),
}
use Policy::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    surface: Surface,
    key: &'static str,
    action: Action,
}

macro_rules! catalog {
    (menus { $($menu:ident => $mid:literal, $mpolicy:expr;)* }
     $($variant:ident => $id:literal, $policy:expr, [$($surface:ident($key:literal)),+];)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Action { $($menu,)* $($variant,)+ }

        impl Action {
            fn definition(self) -> (&'static str, Policy) {
                match self {
                    $(Self::$menu => ($mid, $mpolicy),)*
                    $(Self::$variant => ($id, $policy),)+
                }
            }
        }
        #[cfg(test)]
        const MENUS: &[Action] = &[$(Action::$menu,)*];
        const ALL: &[Binding] = &[$($(
            Binding { surface: $surface, key: $key, action: Action::$variant },
        )+)+];
    }
}
include!("usage/catalog.rs");
pub fn lookup(surface: Surface, key: &str) -> Option<Binding> {
    let key = if key == " " { "space" } else { key };
    ALL.iter()
        .find(|b| b.surface == surface && b.key == key)
        .copied()
}
pub struct MenuItem {
    pub action: Action,
    pub key: &'static str,
    pub label: &'static str,
}
pub type Groups = [(&'static str, Vec<MenuItem>); 4];
impl Action {
    pub fn item(self, label: &'static str) -> MenuItem {
        let key = ALL
            .iter()
            .find(|b| b.surface == Menu && b.action == self)
            .expect("missing menu binding")
            .key;
        MenuItem {
            action: self,
            label,
            key: if key == "enter" { "Enter" } else { key },
        }
    }
    pub fn linear_key(self) -> &'static str {
        match ALL
            .iter()
            .find(|b| b.surface == Linear && b.action == self)
            .expect("missing Linear binding")
            .key
        {
            "space" => "Space",
            "enter" => "Enter",
            "page-down" => "PgDn",
            "esc" => "Esc",
            key => key,
        }
    }
    pub fn preset(self) -> Binding {
        ALL.iter()
            .find(|b| b.surface == Presets && b.action == self)
            .copied()
            .expect("missing preset binding")
    }
    pub fn picker(self) -> Binding {
        ALL.iter()
            .find(|b| b.surface == Picker && b.action == self)
            .copied()
            .expect("missing picker binding")
    }
}
pub fn board_binding(surface: Surface, key: &str, groups: &Groups) -> Option<Binding> {
    if matches!(surface, Overview | Menu | TaskList) {
        if surface == TaskList && !matches!(key, "enter" | "C") {
            return lookup(surface, key);
        }
        let display = if key == "enter" { "Enter" } else { key };
        if let Some(item) = groups
            .iter()
            .flat_map(|(_, items)| items)
            .find(|item| item.key == display)
        {
            return ALL
                .iter()
                .find(|b| b.surface == surface && b.key == key && b.action == item.action)
                .copied();
        }
    }
    lookup(surface, key)
}
impl Binding {
    pub fn action(self) -> Action {
        self.action
    }

    pub fn key(self) -> &'static str {
        if self.key == "space" {
            " "
        } else {
            self.key
        }
    }

    // The open inherits the invoking surface and key without becoming
    // another keybinding or competing with the operation during lookup.
    pub fn menu(self) -> Option<Self> {
        match self.action.definition().1 {
            WithMenu(action) => Some(Self { action, ..self }),
            Track | Native | Exempt(_) => None,
        }
    }

    #[cfg(test)]
    fn counter(self) -> String {
        let (id, _) = self.action.definition();
        format!("{:?}.{}.{}", self.surface, id, self.key)
    }
}
/// A recognized action whose prerequisites were not met.
pub fn rejected(binding: Binding) {
    events::reject(binding);
}

pub fn dispatch<T>(binding: Binding, run: impl FnOnce() -> App<T>) -> App<T> {
    prepare(binding, run)()
}

/// Prepare on the input thread, then execute once here or in a worker.
pub fn prepare<T>(binding: Binding, run: impl FnOnce() -> App<T>) -> impl FnOnce() -> App<T> {
    prepare_at(binding, events::now_ns(), run)
}

fn prepare_at<T>(
    binding: Binding,
    started: i64,
    run: impl FnOnce() -> App<T>,
) -> impl FnOnce() -> App<T> {
    let receipt = match binding.action.definition().1 {
        Native | Track | WithMenu(_) => Some(events::capture(binding, started)),
        Exempt(_) => None,
    };
    move || match receipt {
        Some(receipt) => receipt.run(run),
        None => run(),
    }
}

fn audit() -> App<()> {
    let map = support::rex_json(&["keymap", "--json"])?;
    let mut missing = std::collections::BTreeSet::new();
    for b in ALL
        .iter()
        .filter(|b| b.surface == Lua && b.key != "palette")
    {
        missing.insert(b.key);
    }
    let mut gaps = 0;
    for row in map["bindings"].as_array().ok_or("Missing Rex bindings")? {
        let mut key = list(&row["keys"])
            .iter()
            .map(string)
            .collect::<Vec<_>>()
            .join(">");
        let mode = string(&row["mode"]);
        if !mode.is_empty() {
            key = format!("{mode}/{key}");
        }
        let Some(binding) = lookup(Lua, &key) else {
            gaps += 1;
            println!("Unregistered binding (details omitted)");
            continue;
        };
        if !missing.remove(binding.key) {
            gaps += 1;
            println!("{key} · duplicate binding");
        }
        let (id, policy) = binding.action.definition();
        let installed = if matches!(policy, Native) {
            "usage_native"
        } else {
            id
        };
        if row["action"] != installed
            || (binding.action == Action::LuaProjectKey && row["args"]["key"] != key)
        {
            gaps += 1;
            println!("{key} · expected {id}, different action installed");
            continue;
        }
        match policy {
            Exempt(reason) => println!("{key} · {id} · untracked · {reason}"),
            Native | Track | WithMenu(_) => {
                if row["args"]["usage_entry"] != key
                    || (matches!(policy, Native) && row["args"]["usage_action"] != id)
                {
                    gaps += 1;
                    println!("{key} · {id} · missing dispatch metadata");
                }
            }
        }
    }
    gaps += missing.len();
    for key in missing {
        println!("{key} · not installed");
    }
    if gaps > 0 {
        return Err(format!("{gaps} configured binding discrepancies").into());
    }
    println!("Configured bindings match the catalog.");
    Ok(())
}

fn inventory() -> impl Iterator<Item = Binding> {
    ALL.iter().flat_map(|&b| b.menu().into_iter().chain([b]))
}

const HELP: &str = "Usage: rex-tools usage [report [--since DATE] [--until DATE] [--build ID] [--actor ACTOR]|status|audit|inventory|disable|enable|clear]";
pub fn run(args: &[String]) -> App<()> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    match words.as_slice() {
        [] | ["status"] => control(Control::Status),
        ["report", options @ ..] => report::run(options),
        ["audit"] => audit(),
        ["_pending", stamp, ..] => events::deferred(stamp.parse()?, &args[2..]),
        ["_state", change] => events::state(change),
        ["clear"] => control(Control::Clear),
        ["disable" | "pause"] => control(Control::Pause(true)),
        ["enable" | "resume"] => control(Control::Pause(false)),
        ["inventory"] => {
            for b in inventory() {
                let (id, policy) = b.action.definition();
                let reason = match policy {
                    Native => "attempt",
                    Track | WithMenu(_) => "tracked",
                    Exempt(reason) => reason,
                };
                println!("{:?}\t{}\t{id}\t{reason}", b.surface, b.key)
            }
            Ok(())
        }
        ["_stamp"] => {
            // A clock read only. No storage or action metadata before success.
            println!("{}", events::now_ns());
            Ok(())
        }
        ["_lua", id, key, stamp, extra @ ..] => {
            let started = stamp.parse()?;
            if !(1..=events::now_ns()).contains(&started) {
                return Err("Invalid Lua invocation timestamp".into());
            }
            let surface = if *id == "back" && *key == "esc" {
                Overview
            } else {
                Lua
            };
            let b = ALL
                .iter()
                .find(|b| b.surface == surface && b.key == *key && b.action.definition().0 == *id)
                .ok_or("Unknown Rex binding")?;
            events::lua(*b, started, extra)
        }
        _ => Err(HELP.into()),
    }
}

pub fn command<T>(surface: Surface, key: &str, run: impl FnOnce() -> App<T>) -> App<T> {
    let b = lookup(surface, key).ok_or_else(|| {
        if surface == Project {
            format!("Unknown command or invalid arguments for {key}")
        } else {
            USAGE.into()
        }
    })?;
    // Native tools launched by Lua already have a binding receipt.
    if matches!(surface, Cli | Project) && std::env::var_os("REX_USAGE_LAUNCH").is_some() {
        return run();
    }
    dispatch(b, run)
}

// All dimensions are catalog values. Retain the full inventory once per
// version so a later report can also show removed, never-used entries.
type Entry = (String, String, String);
fn entries() -> impl Iterator<Item = (Entry, &'static str)> {
    inventory().map(|b| {
        let (id, policy) = b.action.definition();
        let coverage = match policy {
            Exempt(_) => "uninstrumented",
            Native => "attempt-only",
            Track if b.surface == Lua || (b.surface == Overview && b.key == "esc") => {
                "attempt-only"
            }
            Track | WithMenu(_) => "tracked",
        };
        (
            (format!("{:?}", b.surface), id.into(), b.key.into()),
            coverage,
        )
    })
}
fn snapshot() -> String {
    serde_json::to_string(&entries().collect::<Vec<_>>()).unwrap()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bindings_have_explicit_policies_and_unique_counters() {
        for surface in SCREENS {
            assert!(
                ALL.iter().any(|b| b.surface == *surface),
                "Empty menu {surface:?}"
            );
        }
        for menu in MENUS {
            assert!(
                inventory().any(|b| b.action == *menu),
                "Unused menu {menu:?}"
            );
        }
        let mut seen = std::collections::HashSet::new();
        for b in inventory() {
            assert!(seen.insert(b.counter()), "{b:?}");
            if let Some(menu) = b.menu() {
                assert!(MENUS.contains(&menu.action) && menu.menu().is_none());
            }
            if let Exempt(reason) = b.action.definition().1 {
                assert!(!reason.trim().is_empty())
            }
            if b.surface == Menu && !matches!(b.action, Action::Scroll | Action::Back) {
                assert!(
                    ALL.iter()
                        .any(|a| a.surface == Overview && a.action == b.action && a.key == b.key),
                    "{b:?}"
                );
            }
        }
    }
    #[test]
    fn context_specific_actions_do_not_depend_on_labels() {
        for action in [
            Action::Claim,
            Action::Release,
            Action::Open,
            Action::Restart,
            Action::Start,
            Action::Close,
            Action::CancelPlan,
        ] {
            let item = action.item("renamed");
            let key = if item.key == "Enter" {
                "enter"
            } else {
                item.key
            };
            let groups = [("", vec![item]), ("", vec![]), ("", vec![]), ("", vec![])];
            for surface in [Overview, Menu] {
                assert_eq!(board_binding(surface, key, &groups).unwrap().action, action)
            }
        }
    }
}
