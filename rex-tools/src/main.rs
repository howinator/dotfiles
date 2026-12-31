mod domain;
use domain::*;
use serde_json::{json, Value as V};
use std::io::{self, BufRead, Write};

mod agent_cli;
mod agents;
mod attention;
mod background;
mod board;
mod close;
mod close_check;
mod close_recovery;
mod close_screen;
mod composer;
mod daemon;
mod delivery;
mod destinations;
mod diff;
mod followup;
mod github;
mod graphql;
mod handoff;
mod home;
mod hooks;
mod index;
mod lifecycle;
mod lineage;
mod linear;
mod membership;
mod mentions;
mod navigation;
mod pr_cache;
mod project;
mod project_cli;
mod pulls;
mod rebase;
mod registry;
mod registry_cli;
mod repo_settings;
mod repositories;
mod reviews;
mod rexdrop;
mod roles;
mod routing;
mod session_rows;
mod support;
mod tags;
mod tasks;
mod terminal;
mod usage;
mod worktree;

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

const USAGE: &str = "Usage: rex-tools COMMAND [ARGS...]
  project      Projects, worktrees, Overview and reviews (rex-project)
  agent        Discover, inspect and send to Codex panes (rex-agent)
  home         Open Home or the dashboard with --attention
  attention    Track, refresh and open pull requests
  review       Browse changes in this checkout
  hook         Run a Codex lifecycle hook
  lineage      Look up worktree history or associate a Claug session
  settings     Inspect or initialize private Attention and Projects settings
  usage        Local events and action inventory
  --version    Show the installed version";

fn command(name: &str, args: &[String]) -> support::App<()> {
    match name {
        "_navigate" => destinations::run(args),
        "project" => project_cli::run(args),
        "attention" => attention::run(args),
        "home" => home::run(args),
        "review" => diff::run(args),
        "hook" => hooks::run(args),
        "lineage" => lineage::run(args),
        "notify" => roles::notify(args),
        "rexdrop" => rexdrop::run(args),
        "settings" => repo_settings::command(args),
        "_stacked" => repo_settings::stacked(),
        "_tag-key" => {
            let [tag] = args else {
                return Err("Expected one tag".into());
            };
            print!("{}", tags::fold(tag));
            Ok(())
        }
        "daemon" => {
            let [pid] = args else {
                return Err("Expected project ID".into());
            };
            daemon::run(pid)
        }
        "supervisor" => {
            rustix::process::setsid()?;
            let [pid, key] = args else {
                return Err("Expected project and review ID".into());
            };
            reviews::worker(pid, key)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() {
    // Set up once, before starting any worker threads.
    support::init_path();
    let mut argv = std::env::args();
    let entry = argv.next().unwrap_or_default();
    let mut args: Vec<_> = argv.collect();
    match std::path::Path::new(&entry)
        .file_name()
        .and_then(|s| s.to_str())
    {
        Some("rex-project") => args.insert(0, "project".into()),
        Some("rex-agent") => args.insert(0, "agent".into()),
        _ => {}
    }
    let Some((name, rest)) = args.split_first() else {
        println!("{USAGE}");
        return;
    };
    let result = execute_cli(&args, name, rest);
    if let Err(e) = result {
        if e.to_string() == terminal::CANCELLED {
            return;
        }
        if name == "project" {
            eprintln!("rex-project: {e}");
            if terminal::interactive() {
                match rest.first().map(String::as_str) {
                    // Leave the error visible briefly without asking for input.
                    Some("_mention") => std::thread::sleep(std::time::Duration::from_secs(2)),
                    Some("new" | "overview" | "_close") => {
                        let _ = terminal::ask("Press Enter or Esc to close ");
                    }
                    _ => (),
                }
            }
        } else {
            eprintln!("{e}")
        }
        std::process::exit(if name == "hook" { 2 } else { 1 })
    }
}

fn execute_cli(args: &[String], name: &str, rest: &[String]) -> support::App<()> {
    use usage::Surface::*;
    let first = rest.first().map(String::as_str).unwrap_or("");
    // One queue covers nested screens and the final command receipt.
    let interactive = matches!(name, "home" | "_navigate")
        // _finish already runs detached and commits its single receipt inline.
        || (name == "project" && matches!(first, "board" | "_close"))
        || (matches!(name, "project" | "review" | "attention") && terminal::interactive());
    let _drain = interactive.then(usage::background);
    let (surface, key) = match name {
        "lineage" => match first {
            "prepare" | "created" => (Internal, "lineage"),
            "associate" => (Cli, "lineage associate"),
            _ => (Cli, "lineage lookup"),
        },
        "usage" => return usage::command(Internal, "usage", || usage::run(rest)),
        "agent" => std::process::exit(agent_cli::run(rest)),
        "project"
            if rest
                .iter()
                .take_while(|v| v.as_str() != "--")
                .any(|v| matches!(v.as_str(), "-h" | "--help")) =>
        {
            (Cli, "help")
        }
        "project"
            if matches!(
                first,
                "prompt" | "board" | "_finish" | "_close" | "_mention"
            ) =>
        {
            (Internal, first)
        }
        "project" if first.is_empty() => return Err(project_cli::HELP.into()),
        "project" => (Project, first),
        "attention" => return attention::run(rest),
        "home" if rest.iter().any(|a| a == "--attention") => (Cli, "dashboard"),
        "review" if first == "--preview" => (Internal, first),
        "_navigate" | "rexdrop" | "hook" | "notify" | "_stacked" | "_tag-key" | "daemon"
        | "supervisor" | "slug" | "arrange" | "checkout" | "fetch" | "pull" => (Internal, name),
        _ => (Cli, name),
    };
    usage::command(surface, key, || match name {
        "--version" | "-V" => {
            println!("rex-tools {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }

        "slug" | "arrange" | "checkout" | "fetch" | "pull" => match worktree::run(args) {
            Ok(text) => {
                if !text.is_empty() {
                    println!("{text}")
                }
                Ok(())
            }
            Err(message) => Err(message.into()),
        },
        _ => command(name, rest),
    })
}
