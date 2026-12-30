//! Réglages du mode Agents : la logique pure de `features/agents/settings/*.ts` et celle des pages
//! `.tsx` (modèles, textes, regroupements). Les vues sont faites ailleurs.

pub mod budgets;
pub mod extensions;
pub mod fallbacks;
pub mod flags;
pub mod follow;
pub mod forges;
pub mod journal;
pub mod journal_turns;
pub mod mcp;
pub mod memory;
pub mod opencode;
pub mod page_models;
pub mod page_text;
pub mod pages;
pub mod policy;
pub mod providers;
pub mod schedules;
pub mod secret_field;
pub mod session_link;
pub mod setup;
pub mod secrets;
pub mod trust;
pub mod usage_activity_store;

/// Un nombre écrit comme `String(n)` en JavaScript (`12.5`, `12`).
pub fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 { format!("{n:.0}") } else { format!("{n}") }
}

#[cfg(test)]
mod store_tests;
