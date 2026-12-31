//! Read completed or active reviews for the lead hook.
use super::*;

pub fn active(job: &V) -> bool {
    matches!(string(&job["state"]), "Starting" | "Reviewing" | "Merging")
}
pub fn jobs(p: &V) -> impl DoubleEndedIterator<Item = &V> {
    p["reviews"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
}
