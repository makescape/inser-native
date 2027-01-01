//! Les extensions (DEV-INS-310) : la liste que tient le Kernel, la fiche en cours de lecture, et les
//! gestes de l'utilisateur. L'accord part avec l'empreinte de la fiche affichée, jamais une autre.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::{Context, Task};

use super::AgentsStore;
use crate::harness::client::CATALOG_METHOD;
use crate::harness::{
    CatalogCall, CatalogSkill, EXTENSIONS_FLAG, EXTENSIONS_METHOD, ExtensionEntry, ExtensionHookDecide, ExtensionHookDecision,
    ExtensionInstall, ExtensionRemove, ExtensionReview, ExtensionReviewCall, ExtensionScope, ExtensionSet, ExtensionSource, HarnessClient,
    HarnessFuture,
};
use crate::settings::extensions::{code, outdated, sheet_expired, unfinished};

mod sign_in;
pub use sign_in::{RemoteServer, SignIn, SignPhase, remote_servers};

/// L'action en cours : une seule à la fois. La lecture d'une fiche s'abandonne, les autres non.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionOp {
    /// Une source, ou l'extension dont on cherche une mise à jour.
    Review(Option<String>),
    Install,
    Set(String),
    Remove(String),
    /// La décision sur une de ses commandes.
    Hook(String),
}

#[derive(Default)]
pub struct ExtensionsSlot {
    pub list: Option<Vec<ExtensionEntry>>,
    pub error: Option<String>,
    pub loading: bool,
    pub op: Option<ExtensionOp>,
    pub action_error: Option<String>,
    /// Les extensions dont une action a pu s'écrire sans réponse, jusqu'à la relecture de chacune.
    unsure: HashSet<String>,
    /// L'extension que nomme le refus ; `None` pour une source ou une fiche.
    pub refused: Option<String>,
    /// La fiche lue, à accepter ou à fermer.
    pub review: Option<ExtensionReview>,
    /// Rang de la dernière lecture de fiche : une lecture abandonnée ne revient pas à l'écran.
    asked: u64,
    again: bool,
    /// Une lecture déjà en cours ne peut ni annuler ces actions ni lever le doute sur leur effet.
    changed_during_read: HashSet<String>,
    /// La connexion en cours à un service, ou la dernière finie.
    pub sign_in: Option<SignIn>,
    signs: u64,
}

impl ExtensionsSlot {
    pub fn entry(&self, id: &str) -> Option<&ExtensionEntry> {
        self.list.iter().flatten().find(|entry| entry.id == id)
    }

    /// Ce que la liste dit de cette extension ne vaut peut-être plus.
    pub fn unsure(&self, id: &str) -> bool {
        self.unsure.contains(id)
    }

    fn protect(&mut self, id: &str) {
        if self.loading {
            self.changed_during_read.insert(id.to_string());
        }
    }

    /// L'entrée que rend une action : vraie avant la relecture, et sans elle.
    fn apply(&mut self, entry: ExtensionEntry) {
        self.protect(&entry.id);
        self.unsure.remove(&entry.id);
        let list = self.list.get_or_insert_default();
        if let Some(kept) = list.iter_mut().find(|kept| kept.id == entry.id) {
            *kept = entry;
        } else {
            list.push(entry);
        }
    }
}

impl AgentsStore {
    /// Le Bash en cours lance-t-il les hooks autorisés ? `None` sous Kernel.
    pub fn bash_runs_hooks(&self) -> Option<bool> {
        self.is_bash().then(|| self.session_protocols.extension_hooks_protocol == Some(1))
    }
}

/// Les skills et commandes d'un dossier, relues quand le menu s'ouvre après ce délai.
const CATALOG_FRESH: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct CatalogSlot {
    pub skills: Vec<CatalogSkill>,
    pub loading: bool,
    read: Option<Instant>,
}

/// Ce dont dépend un catalogue : le dossier de la session et son moteur.
pub type CatalogKey = (String, String);

#[derive(Default)]
pub struct Catalogs(HashMap<CatalogKey, CatalogSlot>);

impl AgentsStore {
    pub fn extensions_offered(&self) -> bool {
        self.harness_offers(EXTENSIONS_METHOD)
    }

    /// Le harness qui tourne charge les extensions ; `None` tant que le drapeau n'est pas lu.
    pub fn extensions_on(&self) -> Option<bool> {
        self.flags.flags.as_ref()?.iter().find(|flag| flag.name == EXTENSIONS_FLAG).map(|flag| flag.on)
    }

    pub fn load_extensions(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if !self.extensions_offered() {
            return Task::ready(());
        }
        if self.extensions.loading {
            self.extensions.again |= force;
            return Task::ready(());
        }
        if !force && (self.extensions.list.is_some() || self.extensions.error.is_some()) {
            return Task::ready(());
        }
        self.extensions.loading = true;
        self.changed(cx);
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(read) = this.update(cx, |_, cx| Self::client(cx).extensions()) else { return };
                let result = read.await;
                let again = this.update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return false;
                    }
                    let again = std::mem::take(&mut s.extensions.again);
                    let changed = std::mem::take(&mut s.extensions.changed_during_read);
                    match result {
                        Ok(mut read) => {
                            // Garder les autres entrées même si la relecture suivante échoue.
                            if !changed.is_empty() {
                                // Sans entrée en cache, une réponse perdue ne vaut pas un retrait confirmé.
                                read.extensions.retain(|e| !changed.contains(&e.id) || (s.extensions.unsure(&e.id) && s.extensions.entry(&e.id).is_none()));
                                read.extensions.extend(s.extensions.list.take().into_iter().flatten().filter(|e| changed.contains(&e.id)));
                            }
                            s.extensions.list = Some(read.extensions);
                            s.extensions.error = None;
                            s.extensions.unsure.retain(|id| changed.contains(id));
                        }
                        Err(_) if again => return true,
                        // Éteintes : la page le dit avec l'interrupteur, pas comme une panne.
                        Err(e) if code(&e) == Some("extension_off") => {
                            s.extensions.list = Some(Vec::new());
                            s.extensions.error = None;
                        }
                        Err(e) => s.extensions.error = Some(e),
                    }
                    s.extensions.loading = again;
                    s.changed(cx);
                    again
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
    }

    fn start_extension_op(&mut self, op: ExtensionOp, cx: &mut Context<Self>) -> bool {
        if self.extensions.op.is_some() {
            return false;
        }
        self.extensions.op = Some(op);
        self.extensions.action_error = None;
        self.extensions.refused = None;
        self.changed(cx);
        true
    }

    /// Lit la fiche d'une source, ou de la source d'une extension installée. Rien n'en est lancé.
    pub fn review_extension(&mut self, call: ExtensionReviewCall, cx: &mut Context<Self>) -> Task<bool> {
        if !self.start_extension_op(ExtensionOp::Review(call.id.clone()), cx) {
            return Task::ready(false);
        }
        self.extensions.review = None;
        self.extensions.asked += 1;
        let (asked, generation, id) = (self.extensions.asked, self.rt.generation, call.id.clone());
        let read = Self::client(cx).review_extension(call);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.extensions.asked != asked {
                    return false;
                }
                s.extensions.op = None;
                let ok = match result {
                    Ok(review) => {
                        s.extensions.review = Some(review);
                        true
                    }
                    Err(e) => {
                        s.extensions.action_error = Some(e);
                        s.extensions.refused = id;
                        false
                    }
                };
                s.changed(cx);
                ok
            })
            .unwrap_or(false)
        })
    }

    /// Ferme la fiche, ou abandonne sa lecture.
    pub fn close_extension_review(&mut self, cx: &mut Context<Self>) {
        self.extensions.asked += 1;
        self.extensions.review = None;
        self.extensions.action_error = None;
        self.extensions.refused = None;
        if matches!(self.extensions.op, Some(ExtensionOp::Review(_))) {
            self.extensions.op = None;
        }
        self.changed(cx);
    }

    fn act_on_extension<T: 'static>(
        &mut self,
        op: ExtensionOp,
        call: impl FnOnce(HarnessClient) -> HarnessFuture<T>,
        done: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if !self.start_extension_op(op.clone(), cx) {
            return Task::ready(false);
        }
        let generation = self.rt.generation;
        let sent = call(Self::client(cx));
        cx.spawn(async move |this, cx| {
            let result = sent.await;
            let after = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return None;
                }
                let ok = match result {
                    Ok(answer) => {
                        done(s, answer);
                        true
                    }
                    Err(e) => {
                        s.extensions.refused = match &op {
                            ExtensionOp::Set(id) | ExtensionOp::Remove(id) | ExtensionOp::Hook(id) => Some(id.clone()),
                            ExtensionOp::Review(_) | ExtensionOp::Install => None,
                        };
                        // Une réponse perdue laisse l'effet incertain : la liste dit ce qu'il en est.
                        // Une commande qui n'est plus celle lue se relit aussi.
                        let changed = matches!(op, ExtensionOp::Hook(_)) && sheet_expired(&e);
                        // Un échec en route a pu en écrire une partie : un refus, un début de retrait.
                        let lost = unfinished(&e) || code(&e).is_none();
                        if lost {
                            let id = match &op {
                                ExtensionOp::Install => s.extensions.review.as_ref().map(|r| &r.id),
                                _ => s.extensions.refused.as_ref(),
                            };
                            if let Some(id) = id.cloned() {
                                s.extensions.protect(&id);
                                s.extensions.unsure.insert(id);
                            }
                        }
                        let reread = outdated(&e) || lost || changed;
                        s.extensions.action_error = Some(e);
                        if !reread {
                            s.extensions.op = None;
                            s.changed(cx);
                            return Some((false, None));
                        }
                        false
                    }
                };
                s.catalogs.0.clear();
                let list = s.load_extensions(true, cx);
                // Leurs serveurs sont aussi dans « Serveurs MCP ».
                let mcp = s.mcp.settings.is_some().then(|| s.reread_mcp(generation, cx));
                Some((ok, Some((list, mcp))))
            });
            let Ok(Some((ok, follow))) = after else { return false };
            if let Some((list, mcp)) = follow {
                list.await;
                if let Some(mcp) = mcp {
                    mcp.await;
                }
            }
            let _ = this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    s.extensions.op = None;
                    s.changed(cx);
                }
            });
            ok
        })
    }

    /// Installe la version de la fiche affichée. `scope` : absente pour une mise à jour.
    pub fn install_extension(&mut self, scope: Option<ExtensionScope>, cx: &mut Context<Self>) -> Task<bool> {
        let Some(review) = &self.extensions.review else { return Task::ready(false) };
        let call = ExtensionInstall { review_id: review.review_id.clone(), digest: review.digest.clone(), scope };
        self.act_on_extension(ExtensionOp::Install, |client| client.install_extension(call), |s, entry| {
            s.extensions.apply(entry);
            s.extensions.review = None;
        }, cx)
    }

    /// Allume, éteint, ou change les projets d'une extension, à la révision lue.
    pub fn set_extension(&mut self, id: &str, enabled: Option<bool>, scope: Option<ExtensionScope>, cx: &mut Context<Self>) -> Task<bool> {
        let Some(revision) = self.extensions.entry(id).map(|e| e.revision) else { return Task::ready(false) };
        let call = ExtensionSet { id: id.to_string(), revision, enabled, scope };
        self.act_on_extension(ExtensionOp::Set(id.to_string()), |client| client.set_extension(call), |s, entry| s.extensions.apply(entry), cx)
    }

    /// Arrête ses serveurs, puis efface ses copies, ses données et ses connexions.
    pub fn remove_extension(&mut self, id: &str, cx: &mut Context<Self>) -> Task<bool> {
        let Some(revision) = self.extensions.entry(id).map(|e| e.revision) else { return Task::ready(false) };
        let call = ExtensionRemove { id: id.to_string(), revision };
        let id = id.to_string();
        self.act_on_extension(ExtensionOp::Remove(id.clone()), |client| client.remove_extension(call), move |s, answer| {
            if answer.removed {
                s.extensions.protect(&id);
                s.extensions.unsure.remove(&id);
                if let Some(list) = &mut s.extensions.list {
                    list.retain(|entry| entry.id != id);
                }
            }
        }, cx)
    }

    /// Autorise ou refuse une seule commande. Rien ne décide pour plusieurs à la fois. `revision` : celle
    /// qui était à l'écran, et non celle de la liste, relue depuis peut-être.
    pub fn decide_extension_hook(&mut self, id: &str, revision: u64, digest: &str, decision: ExtensionHookDecision, cx: &mut Context<Self>) -> Task<bool> {
        let call = ExtensionHookDecide { id: id.to_string(), revision, digest: digest.to_string(), decision };
        self.act_on_extension(ExtensionOp::Hook(id.to_string()), |client| client.decide_extension_hook(call), |s, entry| s.extensions.apply(entry), cx)
    }

    /// La source de la fiche affichée, pour la relire quand elle ne vaut plus.
    pub fn reviewed_source(&self) -> Option<ExtensionSource> {
        self.extensions.review.as_ref().map(|review| review.source.clone())
    }

    pub fn dismiss_extension_error(&mut self, cx: &mut Context<Self>) {
        self.extensions.action_error = None;
        self.extensions.refused = None;
        self.changed(cx);
    }

    // ---------- menu `/` ----------

    /// Les skills et commandes d'un dossier, telles que lues la dernière fois.
    pub fn catalog_skills(&self, key: &CatalogKey) -> &[CatalogSkill] {
        self.catalogs.0.get(key).map_or(&[], |slot| slot.skills.as_slice())
    }

    /// Demande le catalogue d'un dossier si celui en main date. Un échec laisse l'ancien : le menu
    /// garde ses commandes.
    pub fn load_catalog(&mut self, key: &CatalogKey, cx: &mut Context<Self>) {
        if key.0.is_empty() || !self.connected || !self.harness_offers(CATALOG_METHOD) {
            return;
        }
        let slot = self.catalogs.0.entry(key.clone()).or_default();
        if slot.loading || slot.read.is_some_and(|at| at.elapsed() < CATALOG_FRESH) {
            return;
        }
        slot.loading = true;
        let generation = self.rt.generation;
        let read = Self::client(cx).catalog(CatalogCall { folder: key.0.clone(), engine: Some(key.1.clone()).filter(|e| !e.is_empty()) });
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                let slot = s.catalogs.0.entry(key).or_default();
                (slot.loading, slot.read) = (false, Some(Instant::now()));
                if let Ok(catalog) = result {
                    slot.skills = catalog.skills;
                }
                s.changed_volatile(cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
