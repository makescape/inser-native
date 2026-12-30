//! Les GitLab où `glab` est connecté (US106). Comme dans T3 Code, rien n'est à déclarer : une connexion
//! `glab auth login` suffit. Réglages › Application › Forges les montre et permet d'en éteindre une.
//!
//! Seuls les hôtes éteints sont gardés. Aucun jeton n'est lu ; la liste vaut pour cette machine, comme
//! `glab` : la même sous Kernel et sous Bash.

use std::sync::Arc;

use futures::future::{LocalBoxFuture, join_all};
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use inser_core::i18n::tr;
use inser_core::session_panel::forge::glab;
use inser_core::session_panel::forge::valid_instance;
use inser_core::session_panel::pr_link::{ForgeRunner, ForgeTools, LocalForge};
use serde::{Deserialize, Serialize};

use crate::harness::current_harness_client;
use crate::persist::Storage;

pub const FORGES_KEY: &str = "inser.agents.forges";
const MAX_OFF: usize = 100;
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Kept {
    v: u32,
    off: Vec<String>,
}

/// Les hôtes éteints d'une valeur gardée ; une entrée invalide est ignorée.
pub fn parse(raw: &str) -> Vec<String> {
    let Ok(kept) = serde_json::from_str::<Kept>(raw) else { return vec![] };
    let mut out: Vec<String> = Vec::new();
    for host in kept.off {
        if kept.v == VERSION && valid_instance(&host) && out.len() < MAX_OFF && !out.contains(&host) {
            out.push(host);
        }
    }
    out
}

/// Une connexion de `glab`, telle que lue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub host: String,
    /// Le compte et la version, si l'instance l'a donnée ; `Err` : pourquoi elle ne répond pas.
    pub state: Result<(String, Option<String>), String>,
}

pub struct Forges {
    storage: Storage,
    off: Vec<String>,
    /// `None` : pas encore lu.
    seen: Option<Vec<Seen>>,
    problem: Option<String>,
    reading: Option<Task<()>>,
    #[cfg(test)]
    runner: Option<Arc<dyn ForgeRunner>>,
}

struct ForgesGlobal(Entity<Forges>);
impl Global for ForgesGlobal {}

/// Éteint ce qui doit l'être avant toute lecture d'une forge.
pub fn init(cx: &mut App) {
    Forges::global(cx);
}

fn load(cx: &mut App) -> Entity<Forges> {
    let storage = crate::persist::storage(cx);
    let off = storage.get(FORGES_KEY).map(|raw| parse(&raw)).unwrap_or_default();
    glab::turn_off(off.clone());
    let entity = cx.new(|_| Forges {
        storage, off, seen: None, problem: None, reading: None,
        #[cfg(test)]
        runner: None,
    });
    cx.set_global(ForgesGlobal(entity.clone()));
    entity
}

impl Forges {
    pub fn global(cx: &mut App) -> Entity<Self> {
        match cx.try_global::<ForgesGlobal>() {
            Some(known) => known.0.clone(),
            None => load(cx),
        }
    }

    /// Les connexions lues, puis les hôtes éteints qui n'y sont pas.
    pub fn hosts(&self) -> Vec<Seen> {
        let mut all = self.seen.clone().unwrap_or_default();
        for host in &self.off {
            if !all.iter().any(|s| s.host == *host) {
                all.push(Seen { host: host.clone(), state: Err(String::new()) });
            }
        }
        all
    }

    pub fn is_off(&self, host: &str) -> bool {
        self.off.iter().any(|h| h == host)
    }

    pub fn off(&self) -> &[String] {
        &self.off
    }

    pub fn reading(&self) -> bool {
        self.reading.is_some()
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Allume ou éteint un hôte. Les liens déjà gardés restent.
    pub fn set_on(&mut self, host: &str, on: bool, cx: &mut Context<Self>) {
        self.problem = self.keep(|off| {
            off.retain(|h| h != host);
            if !on {
                off.push(host.into());
            }
        }).err();
        cx.notify();
    }

    /// Relit ce qui est gardé (une autre fenêtre a pu écrire), change, écrit, puis applique.
    fn keep(&mut self, change: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
        let unsaved = |why: String| format!("{} {why}", tr("This choice could not be saved.", "Ce choix n'a pas pu être enregistré."));
        let guard = self.storage.guard(FORGES_KEY).map_err(unsaved)?;
        let mut off = self.storage.try_get(FORGES_KEY).map_err(unsaved)?.map(|raw| parse(&raw)).unwrap_or_default();
        change(&mut off);
        self.storage.set_json(FORGES_KEY, &Kept { v: VERSION, off: off.clone() }).map_err(unsaved)?;
        drop(guard);
        glab::turn_off(off.clone());
        self.off = off;
        Ok(())
    }

    /// Demande à `glab` où il est connecté. Rien sous un harness simulé sans double de forge.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let Some((runner, tools)) = self.programs(cx) else { return };
        let now = crate::now_ms();
        let answer = self.run(cx, async move {
            let logins = glab::all_logins(&*runner, &tools).await.map_err(|t| t.text(""))?;
            Ok::<_, String>(join_all(logins.into_iter().map(|login| {
                let (runner, tools) = (&runner, &tools);
                async move {
                    let state = match login.account {
                        Ok(account) => Ok((account, glab::version(&**runner, tools, &login.host, now).await.ok())),
                        Err(why) => Err(why.text(&login.host)),
                    };
                    Seen { host: login.host, state }
                }
            })).await)
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.problem = answer.as_ref().err().cloned();
                this.seen = Some(answer.unwrap_or_default());
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn programs(&self, cx: &App) -> Option<(Arc<dyn ForgeRunner>, ForgeTools)> {
        #[cfg(test)]
        if let Some(runner) = &self.runner {
            return Some((runner.clone(), ForgeTools::default()));
        }
        cx.try_global::<inser_ui::core::CoreHandle>()?;
        let mock = current_harness_client(cx).is_some_and(|client| client.mock().is_some());
        Some((Arc::new(LocalForge), if mock { ForgeTools::demo()? } else { ForgeTools::default() }))
    }

    fn run<T: Send + 'static>(&self, cx: &App, work: impl Future<Output = T> + Send + 'static) -> LocalBoxFuture<'static, T> {
        #[cfg(test)]
        if self.runner.is_some() {
            return Box::pin(cx.background_executor().spawn(work));
        }
        Box::pin(inser_ui::core::run(cx, move |_| work))
    }
}

#[cfg(test)]
mod tests;
