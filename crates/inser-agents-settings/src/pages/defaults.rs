//! Page « Nouvelles tâches » (`settings/DefaultsPage.tsx`) : valeurs de départ d'une nouvelle
//! session (`inser_agents::defaults`), en lignes `SettingRow` dans un groupe.

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use inser_agents::defaults::{
    Choice, PLACEMENTS, TaskDefaults, TaskDefaultsStore, choice_modified, initial_choice, mode_offered, needs_instance,
    PERMISSION_MODES, offered_engines, ready_instances_of, resolve_mode, task_defaults_of,
};
use inser_agents::harness::{EngineDescriptor, Placement};
use inser_agents::model_choice::ModelChoice;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::menu::{MenuAlign, MenuSide};
use inser_agents_ui::widgets::settings_ui::{group, page_head, toggle_named};
use inser_agents_ui::widgets::status::mode_label;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;

use crate::controls::{segmented, setting_row, setting_row_with_layout, stacked_controls};
use inser_agents_ui::thread::model_picker::{CatalogInstance, ModelPicker, account_options, model_choice};

/// Libellé d'un placement.
pub fn placement_label(p: Placement) -> &'static str {
    match p {
        Placement::Worktree => "Worktree",
        Placement::Folder => tr("Folder", "Dossier"),
    }
}

/// Commun aux deux harness : en Auto, le classifieur de Claude Code peut accepter Docker sans carte.
fn docker_auto_help() -> &'static str {
    tr(
        "With Claude Code in Auto, Docker can run with your account's rights, without a card, when Claude Code's classifier allows it.",
        "Avec Claude Code en Auto, Docker peut s’exécuter avec les droits de ton compte, sans carte, quand le classifieur de Claude Code l’autorise.",
    )
}

fn permission_help(bash: bool, npm_registry: bool) -> String {
    format!("{} {}", mode_help(bash, npm_registry), docker_auto_help())
}

fn mode_help(bash: bool, npm_registry: bool) -> &'static str {
    if bash && npm_registry {
        tr(
            "Auto asks before HTTPS access to other hosts. Depending on the Bash version, public package registries open without asking, or npm can be allowed for one turn. Plan is read-only and offline. Yolo can write and connect to registry.npmjs.org:443 without asking.",
            "Auto demande ton accord pour HTTPS vers les autres hôtes. Selon la version de Bash, les registres de paquets publics s’ouvrent sans demande, ou npm s’autorise pour un tour. Plan reste en lecture seule et hors ligne. Yolo peut écrire et joindre registry.npmjs.org:443 sans confirmation.",
        )
    } else if bash {
        tr(
            "Auto can write and asks for approval before each HTTPS connection. Plan reads the project offline. Yolo can write offline.",
            "Auto peut écrire et demande ton accord pour chaque connexion HTTPS. Plan lit le projet sans réseau. Yolo peut écrire sans accès réseau.",
        )
    } else {
        tr(
            "Auto allows routine operations. Plan is read-only. Yolo grants full access without asking.",
            "Auto autorise les opérations courantes. Plan reste en lecture seule. Yolo donne un accès complet, sans rien demander.",
        )
    }
}

/// La description de « Agent et modèle » : un moteur retenu qui n'est plus proposé est remplacé.
pub fn choice_description(retained: Option<&str>, offered: bool) -> String {
    match retained {
        Some(engine) if !offered => {
            tr_format!(
                "The selected engine ({engine}) is no longer available. The first engine is used instead.",
                "Le moteur retenu ({engine}) n'est plus proposé : le premier moteur est pris à sa place.")
        }
        _ => tr(
            "The first engine and its default model and effort are selected by default.",
            "Moteur, modèle et effort. Par défaut : le premier moteur, avec le modèle et l'effort par défaut de son catalogue.",
        ).into(),
    }
}

/// Le catalogue à lire pour le moteur affiché (`needs_instance`) : celui du moteur, celui de sa
/// première instance prête, ou aucun (avec le texte à montrer à la place du sélecteur).
pub fn catalog_instance(bound: Option<bool>, first_ready: Option<&str>) -> (CatalogInstance, Option<&'static str>) {
    match (bound, first_ready) {
        (Some(false), _) => (CatalogInstance::Default, None),
        (Some(true), Some(id)) => (CatalogInstance::Instance(id.to_string()), None),
        (None, _) => (CatalogInstance::Off, Some(tr("Loading instances…", "Lecture des instances…"))),
        (Some(true), None) => (CatalogInstance::Off, Some(tr(
            "No instance is ready. Set one up under Providers to load the catalog.",
            "Aucune instance prête (Fournisseurs) : pas de catalogue",
        ))),
    }
}

pub struct DefaultsPage {
    store: Entity<AgentsStore>,
    defaults: Entity<TaskDefaultsStore>,
    providers_asked: bool,
    _subscriptions: Vec<Subscription>,
}

impl DefaultsPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let defaults = TaskDefaultsStore::global(cx);
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| {
                this.ask_providers(cx);
                cx.notify();
            }),
            cx.observe(&defaults, |_, _, cx| cx.notify()),
        ];
        let mut this = Self { store, defaults, providers_asked: false, _subscriptions: subscriptions };
        this.ask_providers(cx);
        this
    }

    /// Un pilote d'API proposé : ses instances décident du catalogue.
    fn ask_providers(&mut self, cx: &mut Context<Self>) {
        if self.providers_asked || !offered_engines(&self.store.read(cx).engines).iter().any(|e| e.is_api()) {
            return;
        }
        self.providers_asked = true;
        let store = self.store.clone();
        cx.defer(move |cx| store.update(cx, |s, cx| s.load_providers(false, cx).detach()));
    }
}

impl Render for DefaultsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stacked = stacked_controls(window.viewport_size().width, window.rem_size());
        let t = *cx.tokens();
        let values: TaskDefaults = task_defaults_of(&self.defaults.read(cx).defaults);
        let d = TaskDefaults::default();
        let s = self.store.read(cx);
        let engines = s.engines.clone();
        let instances = s.providers.instances.clone();
        let bash = s.is_bash();
        let npm_registry = s.bash_npm_registry;
        let offered: Vec<EngineDescriptor> = offered_engines(&engines).into_iter().cloned().collect();
        let choice = Choice { engine: values.engine.clone(), model: values.model.clone(), effort: values.effort.clone() };
        // Moteur affiché : celui retenu s'il est encore proposé, sinon le premier.
        let (engine, model, effort) = initial_choice(&choice, &engines);
        let workers_engine = engine.clone();
        let descriptor = offered.iter().find(|e| e.id == engine).cloned();
        let bound = needs_instance(descriptor.as_ref(), instances.as_deref());
        let first_ready = ready_instances_of(&engine, instances.as_deref()).first().map(|v| v.id.clone());
        let (instance, empty) = catalog_instance(bound, first_ready.as_deref());
        let state = model_choice(&engine, &ModelChoice { model, effort }, &instance, cx);

        let picker: AnyElement = if offered.is_empty() {
            let message = if bash && !engines.is_empty() { tr("No engine installed on the Bash host", "Aucun moteur installé sur l’hôte Bash") } else { tr("Loading…", "Chargement…") };
            div().px(px(8.0)).text_color(t.fg_faint).child(message).into_any_element()
        } else {
            let (on_engine, on_change, on_account) = (self.defaults.clone(), self.defaults.clone(), self.defaults.clone());
            let shown_engine = engine.clone();
            let held_engine = engine.clone();
            let (accounts, shown_account) = {
                let s = AgentsStore::global(cx).read(cx);
                let kept = values.accounts.get(inser_agents::model_visibility::same_engine(&engine)).map(String::as_str);
                (account_options(s, &offered), s.account_on(&engine, kept).map(|a| a.account.id.clone()))
            };
            let mut p = ModelPicker::new("agents-default-model-picker", offered.clone(), engine.clone(), &state, move |c, _, cx| {
                let engine = shown_engine.clone();
                on_change.update(cx, |s, cx| s.set_choice(Choice { engine: Some(engine), model: c.model, effort: c.effort }, cx));
            })
            .block(true)
            // Sous le champ, aligné à droite (`side="bottom" align="end"`).
            .side(MenuSide::Bottom)
            .align(MenuAlign::End)
            .on_engine(move |engine, _, cx| {
                on_engine.update(cx, |s, cx| s.set_choice(Choice { engine: Some(engine), model: None, effort: None }, cx));
            })
            // Le compte principal de ce moteur ; le modèle reste si le moteur ne change pas.
            .accounts(accounts, shown_account, move |engine, account, _, cx| {
                on_account.update(cx, |s, cx| {
                    s.set_account(&engine, Some(&account), cx);
                    if engine != held_engine {
                        s.set_choice(Choice { engine: Some(engine), model: None, effort: None }, cx);
                    }
                });
            });
            if let Some(text) = empty {
                p = p.empty(text);
            }
            p.into_any_element()
        };

        let reset_choice = self.defaults.clone();
        let choice_row = setting_row_with_layout(
            "agents-default-model",
            tr("Agent and model", "Agent et modèle"),
            choice_description(values.engine.as_deref(), descriptor.is_some() || values.engine.is_none()),
            choice_modified(&choice),
            Box::new(move |_, _, cx| reset_choice.update(cx, |s, cx| s.reset_choice(cx))),
            div().flex().control(Control::LG, (32.0, 6.0), cx).min_w_0().items_center().border_1().border_color(t.hairline).bg(t.fills().field).px(px(1.0)).child(picker),
            true,
            stacked,
            cx,
        );

        let (mode_store, mode_reset) = (self.defaults.clone(), self.defaults.clone());
        let preferred = self.defaults.read(cx).mode_preference();
        let model_modes = state.info.as_ref().map(|m| m.modes.as_slice());
        let resolved = resolve_mode(preferred, model_modes);
        let available: Vec<_> = PERMISSION_MODES
            .iter()
            .copied()
            .filter(|m| mode_offered(*m, model_modes))
            .collect();
        let description = resolved.notice.map(str::to_owned).unwrap_or_else(|| permission_help(bash, npm_registry));
        let mode_row = setting_row_with_layout(
            "agents-default-mode",
            tr("Permission mode", "Mode de permission"),
            description,
            preferred.is_some(),
            Box::new(move |_, _, cx| mode_reset.update(cx, |s, cx| s.reset_mode(cx))),
            segmented(
                "agents-default-mode",
                &resolved.mode.unwrap_or(values.mode),
                available.into_iter().map(|m| (m, SharedString::from(mode_label(m)))).collect(),
                move |m, _, cx| mode_store.update(cx, |s, cx| s.set_mode(m, cx)),
                cx,
            ),
            true,
            stacked,
            cx,
        );

        let (place_store, place_reset) = (self.defaults.clone(), self.defaults.clone());
        let placement_row = setting_row_with_layout(
            "agents-default-placement",
            tr("Location", "Placement"),
            tr(
                "Worktree runs the task in its own Git worktree. Folder runs it directly in the project folder.",
                "Worktree : la tâche travaille dans un worktree du dépôt ; Dossier : dans le dossier lui-même.",
            ),
            values.placement != d.placement,
            Box::new(move |_, _, cx| place_reset.update(cx, |s, cx| s.set_placement(d.placement, cx))),
            segmented(
                "agents-default-placement",
                &values.placement,
                PLACEMENTS.iter().map(|p| (*p, SharedString::from(placement_label(*p)))).collect(),
                move |p, _, cx| place_store.update(cx, |s, cx| s.set_placement(p, cx)),
                cx,
            ),
            true,
            stacked,
            cx,
        );

        // Lot C (AC-3.1) : comme le mode développeur « Travailleurs » de Codescape, un réglage global.
        let (workers_store, workers_reset) = (self.defaults.clone(), self.defaults.clone());
        let issue = self.store.read(cx).worker_start_issue(&workers_engine, values.placement, resolved.mode);
        let description = match issue {
            Some(reason) if values.workers => tr_format!(
                "{reason} Your preference is saved for compatible sessions.",
                "{reason} Ton choix reste enregistré pour les sessions compatibles."),
            Some(reason) => reason.to_string(),
            None => tr(
                "Each worker uses a separate worktree and consumes quota. Up to 4 can run at once, with 8 per session.",
                "Chaque travailleur a son worktree et consomme du quota. Jusqu’à 4 en parallèle et 8 par session.",
            ).to_string(),
        };
        let workers_row = setting_row(
            "agents-default-workers",
            tr("Workers", "Travailleurs"),
            description,
            values.workers != d.workers,
            Box::new(move |_, _, cx| workers_reset.update(cx, |s, cx| s.set_workers(d.workers, cx))),
            toggle_named(
                "agents-default-workers",
                tr("Workers", "Travailleurs"),
                values.workers,
                issue.is_some() && !values.workers,
                issue.map(Into::into),
                move |on, _, cx| workers_store.update(cx, |s, cx| s.set_workers(on, cx)),
                cx,
            ),
            true,
            cx,
        );

        let rows = [choice_row, mode_row, placement_row].into_iter()
            .chain((!bash).then_some(workers_row))
            .map(|r| div().px(px(16.0)).child(r).into_any_element());
        div().child(page_head(tr("New tasks", "Nouvelles tâches"), tr("Defaults for new sessions.", "Valeurs proposées à chaque nouvelle session."), None, cx)).child(group(rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_selecteurs_larges_passent_sous_le_texte_en_fenetre_etroite() {
        assert!(stacked_controls(px(720.0), px(14.0)));
        assert!(stacked_controls(px(959.0), px(16.0)));
        assert!(!stacked_controls(px(960.0), px(16.0)));
        assert!(stacked_controls(px(960.0), px(18.0)));
    }

    #[test]
    fn libelles() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(placement_label(Placement::Worktree), "Worktree");
        assert_eq!(placement_label(Placement::Folder), "Folder");
        let bash = permission_help(true, false);
        assert!(permission_help(true, true).contains("registry.npmjs.org:443"));
        // Les deux Bash : registres ouverts sans demande, ou npm accordé pour un tour.
        let registries = permission_help(true, true);
        assert!(registries.contains("registries open without asking") && registries.contains("npm can be allowed for one turn"));
        assert!(bash.contains("Yolo") && bash.contains("each HTTPS connection"));
        assert!(!bash.contains("Full") && !bash.contains("full access"));
        assert!(permission_help(false, false).contains("Yolo grants full access"));
        // Les deux harness : Docker sans carte quand le classifieur de Claude Code l'accepte en Auto.
        for (bash, npm) in [(false, false), (true, false), (true, true)] {
            assert!(permission_help(bash, npm).ends_with(docker_auto_help()), "{bash} {npm}");
        }
        assert!(docker_auto_help().contains("your account's rights"));
        with_language(Language::French, || {
            assert!(permission_help(false, false).ends_with("quand le classifieur de Claude Code l’autorise."));
            assert_eq!(placement_label(Placement::Folder), "Dossier");
            let bash = permission_help(true, false);
            let registres = permission_help(true, true);
            assert!(registres.contains("s’ouvrent sans demande") && registres.contains("npm s’autorise pour un tour"));
            assert!(bash.contains("Yolo") && bash.contains("chaque connexion HTTPS"));
            assert!(!bash.contains("Full") && !bash.contains("accès complet"));
            assert!(permission_help(false, false).contains("Yolo donne un accès complet"));
        });
    }

    #[test]
    fn moteur_retenu_disparu() {
        assert!(choice_description(Some("gemini"), false).starts_with("The selected engine (gemini) is no longer available"));
        assert!(choice_description(None, false).starts_with("The first engine and its default model and effort"));
        assert!(choice_description(Some("claude"), true).starts_with("The first engine and its default model and effort"));
    }

    #[test]
    fn catalogue_d_un_pilote_d_api() {
        assert_eq!(catalog_instance(Some(false), None), (CatalogInstance::Default, None));
        assert_eq!(catalog_instance(Some(true), Some("i-1")), (CatalogInstance::Instance("i-1".into()), None));
        assert_eq!(catalog_instance(None, None), (CatalogInstance::Off, Some("Loading instances…")));
        assert_eq!(catalog_instance(Some(true), None).1, Some("No instance is ready. Set one up under Providers to load the catalog."));
    }
}
