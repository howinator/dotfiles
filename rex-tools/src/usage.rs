//! Closed inventory. Only a static binding can cross the storage boundary.
use super::*;
use rusqlite::{Connection, TransactionBehavior};
use std::time::Duration;
use support::App;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Overview,
    Menu,
    Details,
    Report,
    Preview,
    Prs,
    Dashboard,
    Sessions,
    Repos,
    Tags,
    Compose,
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
#[derive(Clone, Copy)]
enum Policy {
    Track,
    WithMenu(Action),
    Exempt(&'static str),
}
use Policy::*;
#[derive(Clone, Copy, Debug)]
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
    pub fn picker(self) -> Binding {
        ALL.iter()
            .find(|b| b.surface == Picker && b.action == self)
            .copied()
            .expect("missing picker binding")
    }
}
pub fn board_binding(surface: Surface, key: &str, groups: &Groups) -> Option<Binding> {
    if matches!(surface, Overview | Menu) {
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
            Track | Exempt(_) => None,
        }
    }

    fn counter(self) -> String {
        let (id, _) = self.action.definition();
        format!("{:?}.{}.{}", self.surface, id, self.key)
    }
}
pub fn dispatch<T>(binding: Binding, run: impl FnOnce() -> App<T>) -> App<T> {
    let value = run()?;
    match binding.action.definition().1 {
        Track | WithMenu(_) => {
            // A failed counter must never trigger a retry of a successful action.
            let _ = store(Control::Hit(binding));
        }
        Exempt(_) => (),
    }
    Ok(value)
}

enum Control {
    Hit(Binding),
    Report,
    Clear,
    Disable,
    Enable,
}
fn store(op: Control) -> App<()> {
    if std::env::var_os("HOME").is_none() {
        return Ok(());
    }
    let dir = support::state("rex-usage");
    support::private(&dir)?;
    let mut db = Connection::open(dir.join("counts.sqlite"))?;
    db.busy_timeout(Duration::from_millis(250))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS period(start INTEGER, paused INTEGER, excluded INTEGER);
 CREATE TABLE IF NOT EXISTS counts(action TEXT PRIMARY KEY,n INTEGER,last INTEGER);
 INSERT INTO period SELECT unixepoch(),NULL,0 WHERE NOT EXISTS(SELECT 1 FROM period);",
    )?;
    match op {
        Control::Hit(b) => {
            tx.execute(
                "INSERT INTO counts SELECT ?1,1,unixepoch()
                 WHERE NOT EXISTS(SELECT 1 FROM period WHERE paused IS NOT NULL)
                 ON CONFLICT(action) DO UPDATE SET n=n+1,last=excluded.last",
                [b.counter()],
            )?;
        }
        Control::Clear => tx.execute_batch(
            "PRAGMA secure_delete=ON;
             DELETE FROM counts;
             UPDATE period SET start=unixepoch(),excluded=0,
                paused=CASE WHEN paused IS NOT NULL THEN unixepoch() END;",
        )?,
        Control::Disable => {
            tx.execute_batch("UPDATE period SET paused=unixepoch() WHERE paused IS NULL;")?
        }
        Control::Enable => tx.execute_batch(
            "UPDATE period SET excluded=excluded+max(0,unixepoch()-paused),
             paused=NULL WHERE paused IS NOT NULL;",
        )?,
        Control::Report => {
            let (paused, elapsed): (bool, i64) = tx.query_row(
                "SELECT paused IS NOT NULL,max(0,coalesce(paused,unixepoch())-start-excluded)
                 FROM period",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            println!(
                "Tracking {} · {elapsed}s enabled",
                if paused { "disabled" } else { "enabled" }
            );
            let mut q = tx.prepare("SELECT action,n FROM counts ORDER BY action")?;
            for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                let (id, n) = row?;
                println!("{id}\t{n}")
            }
        }
    }
    tx.commit()?;
    Ok(())
}
fn inventory() -> impl Iterator<Item = Binding> {
    ALL.iter().flat_map(|&b| b.menu().into_iter().chain([b]))
}

pub fn run(args: &[String]) -> App<()> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    match words.as_slice() {
        [] | ["report"] => store(Control::Report),
        ["clear"] => store(Control::Clear),
        ["disable" | "pause"] => store(Control::Disable),
        ["enable" | "resume"] => store(Control::Enable),
        ["inventory"] => {
            for b in inventory() {
                let (id, policy) = b.action.definition();
                let reason = match policy {
                    Track | WithMenu(_) => "tracked",
                    Exempt(reason) => reason,
                };
                println!("{:?}\t{}\t{id}\t{reason}", b.surface, b.key)
            }
            Ok(())
        }
        ["_lua", id, key] => {
            let b = ALL
                .iter()
                .find(|b| b.surface == Lua && b.key == *key && b.action.definition().0 == *id)
                .ok_or("Unknown Rex binding")?;
            dispatch(*b, || Ok(()))
        }
        _ => Err("Usage: rex-tools usage [report|inventory|disable|enable|clear]".into()),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bindings_have_explicit_policies_and_unique_counters() {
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
