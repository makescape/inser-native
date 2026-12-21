//! Le diagnostic du harness partagé (`HarnessDiagnostic.tsx`, AC-1.5) : un seul modèle global pour
//! les écrans qui le montrent (board vide, fil à venir, page des agents des réglages). Il relit
//! `harness_diagnose` à chaque nouvel échec du lien — une fois, quel que soit le nombre de vues —,
//! et tient l'état « nouvel essai » / « réinstallation » commun à toutes.

use inser_core::tr_format;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription};

use crate::harness::{HarnessDiagnosis, harness_client};
use crate::store::{AgentsStore, HarnessLink};
use crate::toasts::{Tone, ToastOptions, toast};

/// La proposition de reprise est produite par le démarrage du vrai Kernel.
/// La consulter ne démarre pas le daemon et ne lit pas le profil.
pub fn recovery_offer(cx: &App) -> Option<(inser_core::harness::recovery::Offer, Option<String>)> {
    if !AgentsStore::is_real_harness(cx) {
        return None;
    }
    cx.try_global::<inser_ui::core::CoreHandle>()?.0.harness.recovery_offer()
}

/// L'écran de diagnostic doit-il être montré : lien perdu, ou nouvel essai lancé depuis lui.
pub fn diagnostic_shown(link: &HarnessLink, retrying: bool) -> bool {
    match link {
        HarnessLink::Lost { .. } => true,
        HarnessLink::Connecting { .. } => retrying,
        HarnessLink::Ready => false,
    }
}

/// Le modèle partagé. Observer l'entité ([`HarnessDiagnosticModel::global`]) pour se redessiner.
pub struct HarnessDiagnosticModel {
    /// Le dernier échec (raison, essais) : il reste affiché pendant un nouvel essai.
    pub lost: Option<(String, Option<u32>)>,
    pub diagnosis: Option<HarnessDiagnosis>,
    /// Lecture du diagnostic en cours.
    pub reading: bool,
    /// Nouvel essai lancé depuis un écran de diagnostic (« Nouvel essai… » jusqu'à la réponse).
    pub retrying: bool,
    pub reinstalling: bool,
    /// Incrémenté à chaque diagnostic lu : les vues redescendent l'extrait tout en bas.
    pub read_tick: u64,
    _observe: Subscription,
}

struct DiagnosticGlobal(Entity<HarnessDiagnosticModel>);

impl Global for DiagnosticGlobal {}

impl HarnessDiagnosticModel {
    /// Le modèle global (créé à la première demande).
    pub fn global(cx: &mut App) -> Entity<HarnessDiagnosticModel> {
        if let Some(g) = cx.try_global::<DiagnosticGlobal>() {
            return g.0.clone();
        }
        let store = AgentsStore::global(cx);
        let entity = cx.new(|cx| {
            let observe = cx.observe(&store, |this: &mut Self, _, cx| this.sync(cx));
            let mut this = Self {
                lost: None,
                diagnosis: None,
                reading: true,
                retrying: false,
                reinstalling: false,
                read_tick: 0,
                _observe: observe,
            };
            this.sync(cx);
            this
        });
        cx.set_global(DiagnosticGlobal(entity.clone()));
        entity
    }

    /// Montrer le diagnostic, d'après le lien et l'état partagé (`useShowDiagnostic`).
    pub fn shown(cx: &mut App) -> bool {
        let retrying = Self::global(cx).read(cx).retrying;
        diagnostic_shown(&AgentsStore::global(cx).read(cx).link, retrying)
    }

    /// Un nouvel échec relit le diagnostic ; pendant un nouvel essai, le dernier reste.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let link = AgentsStore::global(cx).read(cx).link.clone();
        // Un lien rétabli oublie l'échec d'avant : perdu de nouveau pour la même raison, il est
        // un nouvel échec, dont le diagnostic est relu (le journal du daemon a pu changer).
        if matches!(link, HarnessLink::Ready) {
            self.lost = None;
            return;
        }
        let HarnessLink::Lost { reason, attempts } = link else { return };
        let failure = Some((reason, attempts));
        if self.lost == failure {
            return;
        }
        self.lost = failure;
        if recovery_offer(cx).is_some() {
            self.diagnosis = None;
            self.reading = false;
            cx.notify();
            return;
        }
        self.reading = true;
        cx.notify();
        let read = harness_client(cx).diagnose();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                this.diagnosis = result.ok();
                this.reading = false;
                this.read_tick += 1;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_retrying(&mut self, on: bool, cx: &mut Context<Self>) {
        self.retrying = on;
        cx.notify();
    }

    /// « Réessayer » : relance la connexion depuis le premier essai.
    pub fn retry(cx: &mut App) {
        let model = Self::global(cx);
        if model.read(cx).retrying {
            return;
        }
        model.update(cx, |m, cx| m.set_retrying(true, cx));
        let task = AgentsStore::global(cx).update(cx, |s, cx| s.connect(cx));
        cx.spawn(async move |cx| {
            task.await;
            cx.update(|cx| model.update(cx, |m, cx| m.set_retrying(false, cx)));
        })
        .detach();
    }

    /// « Réinstaller le paquet » : vérifie / réinstalle le paquet du harness, puis reconnecte.
    pub fn reinstall(cx: &mut App) {
        let model = Self::global(cx);
        if model.read(cx).retrying || !cx.has_global::<inser_ui::core::CoreHandle>() {
            return;
        }
        model.update(cx, |m, cx| {
            m.reinstalling = true;
            m.set_retrying(true, cx);
        });
        let check = crate::harness::core::check_harness_update(&inser_ui::core::CoreHandle::get(cx));
        cx.spawn(async move |cx| {
            let result = check.await;
            let ok = cx.update(|cx| {
                model.update(cx, |m, cx| {
                    m.reinstalling = false;
                    cx.notify();
                });
                match result {
                    Ok(_) => true,
                    Err(e) => {
                        toast(cx, tr_format!("Harness package: {e}", "Paquet du harness : {e}"), Tone::Error, ToastOptions::default());
                        false
                    }
                }
            });
            if ok {
                let task = cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.connect(cx)));
                task.await;
            }
            cx.update(|cx| model.update(cx, |m, cx| m.set_retrying(false, cx)));
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_diagnostic_se_montre_lien_perdu_ou_pendant_un_essai_lance_de_lui() {
        let lost = HarnessLink::Lost { reason: "x".into(), attempts: Some(2) };
        assert!(diagnostic_shown(&lost, false));
        assert!(diagnostic_shown(&HarnessLink::Connecting { attempt: 1 }, true));
        assert!(!diagnostic_shown(&HarnessLink::Connecting { attempt: 1 }, false));
        assert!(!diagnostic_shown(&HarnessLink::Ready, true));
    }
}
