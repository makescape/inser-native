//! Tests du store (port de `store.test.ts`, `goals.store.test.ts`, `missions.store.test.ts`,
//! `queue.store.test.ts`). `common` : l'environnement (stockages en mémoire, mock instantané).

mod common;
mod detached;
mod view;
mod turns;
mod sessions;
mod inbox;
mod goals;
mod settings;
mod queue;
mod queue_recovery;
mod relay;
mod ui_flows;
mod missions;
mod engine;
mod pilotage;
/// Revue INT-64 (I63-A02).
mod review_int64;
