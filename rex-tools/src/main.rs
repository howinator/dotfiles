use serde_json::{json, Value as V};
use std::io::{self, BufRead, Write};

pub mod agent_cli;
pub mod agents;
pub mod attention;
pub mod background;
pub mod composer;
pub mod delivery;
pub mod diff;
pub mod followup;
pub mod github;
pub mod graphql;
pub mod handoff;
pub mod home;
pub mod hooks;
pub mod index;
pub mod lifecycle;
pub mod navigation;
pub mod pr_cache;
pub mod project;
pub mod pulls;
pub mod registry;
pub mod registry_cli;
pub mod repositories;
pub mod routing;
pub mod session_rows;
pub mod support;
pub mod tags;
pub mod terminal;
pub mod worktree;

type Result<T> = std::result::Result<T, String>;

fn yes(v: &V) -> bool {
    match v {
        V::Null => false,
        V::Bool(b) => *b,
        V::String(s) => !s.is_empty(),
        V::Number(n) => n.as_f64() != Some(0.),
        V::Array(a) => !a.is_empty(),
        V::Object(m) => !m.is_empty(),
    }
}

fn list(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn string(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}

// Direct developer entry points. The stowed scripts still run the Python release.
fn main() -> support::App<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (name, rest) = args.split_first().ok_or("Choose a command")?;
    match name.as_str() {
        "--version" | "-V" => {
            println!("rex-tools {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "agent" => std::process::exit(agent_cli::run(rest)),
        "attention" => attention::run(rest),
        "home" => home::run(rest),
        "review" => diff::run(rest),
        "project" => {
            let (cmd, words) = rest.split_first().ok_or("Choose a project command")?;
            let here = if cmd == "projects" {
                V::Null
            } else {
                support::identity()?
            };
            registry_cli::run(cmd, &here, words)
        }
        _ => {
            let text = worktree::run(&args)?;
            if !text.is_empty() {
                println!("{text}");
            }
            Ok(())
        }
    }
}
