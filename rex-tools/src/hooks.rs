//! Codex hook interfaces. SessionStart may reserve the just-launched block.
//! A reservation is never proof of writer ownership for agent input.
use super::*;
pub fn notice(p: &V, t: &V) -> String {
    let role = if yes(&t["lead"]) {
        "You are project lead. Keep your task and coordinate the project. Check rex-project status and rex-project brief. Use rex-project plan to propose tasks and dependencies. Wait for explicit approval before launching agents."
    } else {
        "You are not project lead. Continue your own task."
    };
    format!("You are working in Rex project {}, task {}. {role} This session is shared. Keep the session name unchanged. Use the rex-project skill (~/.agents/skills/rex-project/SKILL.md) when you need shared context, sibling worktrees or coordination. Run rex-project status to find tasks and rex-project show TASK for a sibling's worktree path. Use rex-project agent TASK to verify the main thread before authorized messages.",
        string(&p["name"]),string(&t["name"]))
}
