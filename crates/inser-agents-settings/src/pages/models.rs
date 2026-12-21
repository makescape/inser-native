//! Page « Modèles visibles » (`settings/ModelsPage.tsx`, lot 5, AC-5.3) : pour chaque moteur
//! proposé, son catalogue (`harness_models`) et un interrupteur par modèle, appliqué au sélecteur
//! de modèle. Préférence d'inser (`model_visibility`, stockage local) : le harness ne dit pas
//! quand un modèle est sorti. Le dernier modèle visible d'un moteur ne se masque pas ; un modèle
//! masqué reste celui d'une session qui l'utilise déjà.

use std::collections::HashSet;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::defaults::offered_engines;
use inser_agents::harness::{EngineDescriptor, ModelInfo};
use inser_agents::model_visibility::ModelVisibilityStore;
use inser_agents::model_age;
use inser_agents::settings::page_models::{ModelsBody, model_row, models_aside, models_body, models_request};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, failed, group, page_head, pending, row, section, toggle};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use crate::roles;

/// Id d'élément d'un moteur (caractères hors `\w-` remplacés).
pub fn engine_dom_id(engine: &str) -> String {
    let safe: String = engine.chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    format!("agents-models-{safe}")
}

/// Pilote d'API ?, et le catalogue à demander (moteur, instance).
type Wanted = (bool, Option<(String, Option<String>)>);

pub struct ModelsPage {
    store: Entity<AgentsStore>,
    visibility: Entity<ModelVisibilityStore>,
    /// Catalogues (clé moteur + instance) et fournisseurs déjà demandés par cette page.
    asked: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

impl ModelsPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let visibility = ModelVisibilityStore::global(cx);
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| {
                this.request(cx);
                cx.notify();
            }),
            cx.observe(&visibility, |_, _, cx| cx.notify()),
        ];
        let mut this = Self { store, visibility, asked: HashSet::new(), _subscriptions: subscriptions };
        this.request(cx);
        this
    }

    /// Demande ce qui manque : instances de fournisseurs d'un pilote d'API, catalogue de chaque
    /// moteur actif (celui de sa première instance prête pour un pilote sans instance implicite).
    fn request(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let wanted: Vec<Wanted> = offered_engines(&s.engines)
            .into_iter()
            .map(|e| {
                let (api, load) = models_request(s, e);
                (api, load.map(|instance| (e.id.clone(), instance)))
            })
            .collect();
        let mut providers = false;
        let mut loads = Vec::new();
        for (api, load) in wanted {
            if api && self.asked.insert("providers".into()) {
                providers = true;
            }
            if let Some((engine, instance)) = load
                && self.asked.insert(format!("{engine}\u{0}{}", instance.clone().unwrap_or_default()))
            {
                loads.push((engine, instance));
            }
        }
        if !providers && loads.is_empty() {
            return;
        }
        // Différé : la page peut être créée pendant une mise à jour du store.
        let store = self.store.clone();
        cx.defer(move |cx| {
            store.update(cx, |s, cx| {
                if providers {
                    s.load_providers(false, cx).detach();
                }
                for (engine, instance) in loads {
                    s.load_models(&engine, false, instance.as_deref(), cx).detach();
                }
            })
        });
    }

    fn engine_section(&self, e: &EngineDescriptor, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = engine_dom_id(&e.id);
        let body = models_body(self.store.read(cx), e);
        let hidden: Option<Vec<String>> = self.visibility.read(cx).hidden_of(&e.id).map(<[String]>::to_vec);
        let aside = match &body {
            ModelsBody::Models(models) => {
                let (label, masked) = models_aside(models, hidden.as_deref(), model_age::today());
                let vis = self.visibility.clone();
                let engine = e.id.clone();
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(label)
                        .when(masked > 0, |d| {
                            d.child(Button::new(SharedString::from(format!("{id}-all"))).tone(Tone::Ghost).label(tr("Show all", "Tout afficher")).on_click(
                                move |_, _, cx| vis.update(cx, |v, cx| v.show_all(Some(&engine), cx)),
                            ))
                        })
                        .into_any_element(),
                )
            }
            _ => None,
        };
        let rows: Vec<AnyElement> = match body {
            ModelsBody::Failed(error) => {
                let store = self.store.clone();
                let (_, load) = models_request(self.store.read(cx), e);
                let instance = load.flatten();
                let engine = e.id.clone();
                vec![failed(SharedString::from(format!("{id}-retry")), tr("Catalog request rejected", "Catalogue refusé"), &error, move |_, _, cx| {
                    store.update(cx, |s, cx| s.load_models(&engine, true, instance.as_deref(), cx).detach());
                }, cx)]
            }
            ModelsBody::Models(models) => models
                .iter()
                .enumerate()
                .map(|(i, m)| self.model_row(&format!("{id}-{i}"), &e.id, m, &models, hidden.as_deref(), cx))
                .collect(),
            other => vec![pending(other.text().unwrap_or_default(), cx)],
        };
        section(SharedString::from(id), e.name.clone(), aside, first, group(rows, cx), cx).into_any_element()
    }

    fn model_row(&self, id: &str, engine: &str, m: &ModelInfo, models: &[ModelInfo], hidden: Option<&[String]>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let today = model_age::today();
        let r = model_row(m, models, hidden, today);
        let vis = self.visibility.clone();
        // Les retirés ne comptent pas comme visibles : le dernier modèle récent reste figé.
        let models_owned: Vec<ModelInfo> = models.iter().filter(|x| !model_age::is_retired(&x.id, today)).cloned().collect();
        let (engine, model_id) = (engine.to_string(), m.id.clone());
        let description: SharedString = m.description.clone().into();
        row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(div().flex_none().text_color(if r.on { t.fg } else { t.fg_muted }).child(m.name.clone()))
                            .when(m.name != m.id, |d| d.child(div().min_w_0().truncate().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(m.id.clone()))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-desc")))
                            .mt(px(2.0))
                            .truncate()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .when(!description.is_empty(), |d| d.tooltip(move |w, cx| tooltip(description.clone(), w, cx)))
                            .child(r.note),
                    ),
            )
            .child(toggle(
                SharedString::from(id.to_string()),
                r.on,
                r.last || r.retired,
                if r.retired {
                    Some(SharedString::from(tr("Released more than four months ago", "Sorti il y a plus de quatre mois")))
                } else {
                    r.last.then(|| SharedString::from(tr("Keep at least one model visible per engine", "Un moteur garde au moins un modèle visible")))
                },
                move |on, _, cx| vis.update(cx, |v, cx| v.set_shown(&engine, &models_owned, &model_id, on, cx)),
                cx,
            ))
            .into_any_element()
    }
}

impl Render for ModelsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let engines: Vec<EngineDescriptor> = offered_engines(&self.store.read(cx).engines).into_iter().cloned().collect();
        let vis = self.visibility.read(cx);
        let any = engines.iter().any(|e| vis.hidden_of(&e.id).is_some_and(|h| !h.is_empty()));
        let visibility = self.visibility.clone();
        let aside = any.then(|| {
            Button::new("agents-models-show-all")
                .icon(Lucide::Eye)
                .label(tr("Show all", "Tout afficher"))
                .on_click(move |_, _, cx| visibility.update(cx, |v, cx| v.show_all(None, cx)))
                .into_any_element()
        });
        let head = page_head(
            tr("Visible models", "Modèles visibles"),
            tr(
                "Choose which models appear in the model picker for each engine. Hidden models keep working in sessions that already use them.",
                "Les modèles proposés par le sélecteur, moteur par moteur. Un modèle masqué reste actif dans les sessions qui l'utilisent.",
            ),
            aside,
            cx,
        );
        let body: Vec<AnyElement> = if engines.is_empty() {
            vec![group([pending(tr("Loading engines…", "Lecture des moteurs…"), cx)], cx).into_any_element()]
        } else {
            engines.iter().enumerate().map(|(i, e)| self.engine_section(e, i == 0, cx)).collect()
        };
        div().child(head).children(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use inser_agents::harness::harness_client;
    use inser_agents::settings::page_models::model_row;

    use crate::test_support::fresh;

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..8 {
            cx.run_until_parked();
            if let Some(m) = cx.update(|_, cx| harness_client(cx).mock().cloned()) {
                m.settle();
            }
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
        }
    }

    /// Store joint au harness simulé (moteurs lus), puis la page dans une fenêtre.
    fn page(cx: &mut TestAppContext, edit: impl FnOnce(&mut AgentsStore)) -> (Entity<AgentsStore>, Entity<ModelsPage>, VisualTestContext) {
        let store = fresh(cx);
        store.update(cx, |s, cx| s.connect(cx)).detach();
        for _ in 0..8 {
            cx.run_until_parked();
            if let Some(m) = cx.update(|cx| harness_client(cx).mock().cloned()) {
                m.settle();
            }
        }
        assert!(store.read_with(cx, |s, _| s.connected && !s.engines.is_empty()), "harness joint");
        store.update(cx, |s, _| {
            edit(s);
            s.models.clear();
        });
        let (page, vcx) = cx.add_window_view(ModelsPage::new);
        let mut vcx = vcx.clone();
        settle(&mut vcx);
        (store, page, vcx)
    }

    fn catalog(store: &Entity<AgentsStore>, engine: &str, cx: &mut VisualTestContext) -> Vec<ModelInfo> {
        store.read_with(cx, |s, _| {
            let e = s.engines.iter().find(|e| e.id == engine).expect("moteur");
            match models_body(s, e) {
                ModelsBody::Models(m) => m,
                _ => vec![],
            }
        })
    }

    /// « modèles visibles : un interrupteur par modèle, appliqué au store, le dernier visible
    /// figé, « Tout afficher » »
    #[gpui_kit::test]
    fn interrupteurs(cx: &mut TestAppContext) {
        let (store, page, mut vcx) = page(cx, |_| {});
        let models = catalog(&store, "claude", &mut vcx);
        assert!(models.len() > 1, "{models:?}");
        let vis = page.read_with(&vcx, |p, _| p.visibility.clone());
        let rows = |vcx: &mut VisualTestContext| {
            vis.read_with(vcx, |v, _| models.iter().map(|m| model_row(m, &models, v.hidden_of("claude"), inser_agents::model_age::today())).collect::<Vec<_>>())
        };
        assert!(rows(&mut vcx).iter().all(|r| r.on));
        // Tout masquer sauf le dernier (ce que fait chaque interrupteur) : il reste figé.
        for m in &models[..models.len() - 1] {
            vis.update(&mut vcx, |v, cx| v.set_shown("claude", &models, &m.id, false, cx));
        }
        let hidden = vis.read_with(&vcx, |v, _| v.hidden_of("claude").map(<[String]>::to_vec)).unwrap_or_default();
        assert_eq!(hidden.len(), models.len() - 1);
        let last = rows(&mut vcx).last().cloned().expect("dernier");
        assert!(last.on && last.last, "le dernier visible est figé");
        vis.update(&mut vcx, |v, cx| v.set_shown("claude", &models, &models[models.len() - 1].id, false, cx));
        assert!(rows(&mut vcx).last().is_some_and(|r| r.on));
        // « Tout afficher » de la page.
        vis.update(&mut vcx, |v, cx| v.show_all(None, cx));
        assert!(vis.read_with(&vcx, |v, _| v.hidden_of("claude").is_none()));
    }

    /// « modèles visibles : le catalogue d'un moteur désactivé n'est pas demandé »
    #[gpui_kit::test]
    fn moteur_desactive(cx: &mut TestAppContext) {
        let (store, _page, mut vcx) = page(cx, |s| {
            for e in s.engines.iter_mut().filter(|e| e.id == "claude") {
                e.enabled = Some(false);
            }
        });
        let asked = store.read_with(&vcx, |s, _| s.models.keys().cloned().collect::<Vec<_>>());
        assert!(!asked.iter().any(|k| k == "claude"), "{asked:?}");
        assert!(!asked.is_empty(), "les autres catalogues sont demandés");
        let body = store.read_with(&vcx, |s, _| s.engines.iter().find(|e| e.id == "claude").map(|e| models_body(s, e)));
        assert!(matches!(body, Some(ModelsBody::Disabled)));
        assert_eq!(ModelsBody::Disabled.text(), Some("Engine disabled. Enable it to select models."));
        let _ = &mut vcx;
    }

    #[test]
    fn id_d_un_moteur() {
        assert_eq!(engine_dom_id("claude"), "agents-models-claude");
        assert_eq!(engine_dom_id("openai/compat.1"), "agents-models-openai_compat_1");
    }
}
