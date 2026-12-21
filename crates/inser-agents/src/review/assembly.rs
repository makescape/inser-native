//! US33 · Vérifier et assembler des contributions complémentaires (T163, T165).
//!
//! Une mission dont deux producteurs ont réussi et dont un dépendant attend leur code : la
//! proposition immuable ([`Proposal`]) liste prérequis, tentatives retenues, contrôles et
//! plafonds ; le déroulé ([`AssemblyFlow`]) réserve, matérialise dans une copie isolée,
//! réconcilie par lecture, contrôle la copie et n'admet le dépendant que sur elle.
//!
//! Hôtes réels : aucun n'offre ce contrat ; l'onglet Mission reste en mode manuel, sans appel
//! (ni `harness_plan_assembly`, ni `harness_budget_pool`, ni RPC nouveau). Le double strict
//! ([`double::Us33Host`]) n'est choisi qu'avec le harness simulé et `INSER_MOCK_ASSEMBLY=us33`.
//!
//! Store : [`Assemblies`], global ; un [`AssemblyFlow`] par appel de mission.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{App, AppContext, Context, Entity, Global};

use crate::harness::assembly::AssemblyHost;
use crate::harness::harness_client;

#[path = "assembly/double.rs"]
pub mod double;
#[path = "assembly/flow.rs"]
pub mod flow;
#[path = "assembly/labels.rs"]
pub mod labels;
#[path = "assembly/merge.rs"]
pub mod merge;
#[path = "assembly/proposal.rs"]
pub mod proposal;

#[cfg(test)]
#[path = "assembly/tests.rs"]
mod tests;

pub use flow::{AssemblyFlow, CheckState, Counters, FlowStatus, Refusal, Superseded, Uncertainty};
pub use proposal::{Blocker, Prerequisites, Proposal, RetainedAttempt};

/// Déclencheur explicite du double (avec le harness simulé déjà actif).
pub const MOCK_ENV: &str = "INSER_MOCK_ASSEMBLY";
/// Seule valeur reconnue.
pub const MOCK_VALUE: &str = "us33";

/// Le double est demandé : harness simulé actif et `INSER_MOCK_ASSEMBLY=us33`, rien d'autre.
pub fn host_requested(mock_active: bool, env: Option<&str>) -> bool {
    mock_active && env == Some(MOCK_VALUE)
}

/// L'identité de la mission d'un appel de plan d'une session.
pub fn assembly_mission(task_id: &str, call: &str) -> String {
    format!("{task_id}/{call}")
}

#[derive(Default)]
pub struct Assemblies {
    host: Option<Arc<dyn AssemblyHost>>,
    flows: HashMap<String, AssemblyFlow>,
}

struct AssembliesGlobal(Entity<Assemblies>);
impl Global for AssembliesGlobal {}

impl Assemblies {
    /// Crée le store ; le double n'est retenu que sur demande explicite.
    pub fn init(cx: &mut App) {
        if cx.try_global::<AssembliesGlobal>().is_none() {
            let mock = harness_client(cx).mock().is_some();
            let host: Option<Arc<dyn AssemblyHost>> =
                host_requested(mock, std::env::var(MOCK_ENV).ok().as_deref()).then(|| Arc::new(double::Us33Host::demo()) as Arc<dyn AssemblyHost>);
            let entity = cx.new(|_| Assemblies { host, flows: HashMap::new() });
            cx.set_global(AssembliesGlobal(entity));
        }
    }

    pub fn global(cx: &mut App) -> Entity<Assemblies> {
        Self::init(cx);
        cx.global::<AssembliesGlobal>().0.clone()
    }

    /// Remplace l'hôte (tests, fixtures) ; les déroulés repartent de zéro.
    pub fn set_host(&mut self, host: Option<Arc<dyn AssemblyHost>>, cx: &mut Context<Self>) {
        self.host = host;
        self.flows.clear();
        cx.notify();
    }

    /// Un hôte capable est branché (le double seulement, à ce jour).
    pub fn host_active(&self) -> bool {
        self.host.is_some()
    }

    pub fn flow(&self, mission: &str) -> Option<&AssemblyFlow> {
        self.flows.get(mission)
    }

    /// Lit la mission une fois (au premier affichage). Sans hôte : rien.
    pub fn ensure(&mut self, mission: &str, cx: &mut Context<Self>) {
        if self.host.is_none() || self.flows.contains_key(mission) {
            return;
        }
        let _ = self.act(mission, cx, |f, h| f.refresh(h));
    }

    fn act<T>(&mut self, mission: &str, cx: &mut Context<Self>, run: impl FnOnce(&mut AssemblyFlow, Option<&dyn AssemblyHost>) -> Result<T, Refusal>) -> Result<T, Refusal> {
        let host = self.host.clone();
        let flow = self.flows.entry(mission.to_string()).or_insert_with(|| AssemblyFlow::new(mission));
        let out = run(flow, host.as_deref());
        if let Err(refusal) = &out {
            flow.note_refusal(refusal);
        }
        cx.notify();
        out
    }

    pub fn refresh(&mut self, mission: &str, cx: &mut Context<Self>) -> Result<(), Refusal> {
        self.act(mission, cx, |f, h| f.refresh(h))
    }
    pub fn agree(&mut self, mission: &str, version: u32, digest: &str, cx: &mut Context<Self>) -> Result<bool, Refusal> {
        self.act(mission, cx, |f, _| f.agree(version, digest))
    }
    pub fn assemble(&mut self, mission: &str, cx: &mut Context<Self>) -> Result<bool, Refusal> {
        self.act(mission, cx, |f, h| f.assemble(h))
    }
    pub fn reconcile(&mut self, mission: &str, cx: &mut Context<Self>) -> Result<bool, Refusal> {
        self.act(mission, cx, |f, h| f.reconcile(h))
    }
    pub fn run_checks(&mut self, mission: &str, cx: &mut Context<Self>) -> Result<bool, Refusal> {
        self.act(mission, cx, |f, h| f.run_checks(h))
    }
    pub fn admit(&mut self, mission: &str, dependent: &str, cx: &mut Context<Self>) -> Result<bool, Refusal> {
        self.act(mission, cx, |f, h| f.admit(h, dependent))
    }
    pub fn retry(&mut self, mission: &str, node: &str, cx: &mut Context<Self>) -> Result<u32, Refusal> {
        self.act(mission, cx, |f, h| f.retry(h, node))
    }
}
