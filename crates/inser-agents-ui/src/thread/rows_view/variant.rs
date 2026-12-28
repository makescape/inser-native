//! Modifier depuis un message choisi dans le fil (US06, FR-006).
//!
//! Sous chaque message de l'utilisateur, dans la rangée de l'heure et de la copie (même hauteur,
//! révélée au survol, atteignable au clavier), « Modifier depuis ici » ([`edit_here_action`]) ouvre
//! la comparaison, sans rien copier. Le panneau ([`variant_panel`]) montre la frontière juste avant
//! le message, les messages laissés hors de la variante, les effets externes déjà produits (jamais
//! annulés), le choix des fichiers (« Conserver mes fichiers » ou « Repartir des fichiers de ce
//! point »), les non suivis à copier et les écarts avec les fichiers courants. Seule « Créer la
//! variante » agit, sur l'aperçu affiché ; le résultat est un brouillon, jamais envoyé.
//!
//! Une variante incomplète reste affichée, non démarrée, avec « Reprendre la copie » et « Garder
//! le brouillon seul ». Sur un hôte qui ne garantit pas la reprise exacte, le geste récupère le
//! texte (panneau US05) sans changer le fil. Chaque commande est un bouton nommé, focalisable au
//! clavier ; les choix sont des boutons radio et des cases annoncés comme tels.
//!
//! Le panneau se monte au-dessus de la file (`queue_tray.rs`) ; les reçus sont relus à la connexion
//! par le store. Raccord du coordinateur : l'ouverture du volet du brouillon de la variante
//! ([`AgentsStore::variant_draft`]) reste hors de ce module.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Toggled, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::harness::Role;
use inser_agents::review::variant::{Anchor, FilesChoice, Phase, VariantPreview, VariantRecord, external_notice};
use inser_agents::store::AgentsStore;
use inser_agents::thread::rows::UserRow;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::typography;

use crate::theme::{ThreadTheme, ThreadTypography as _};

use super::{RowEnv, selectable};

/// Une commande du panneau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariantAction {
    Choose(FilesChoice),
    Toggle(String),
    Confirm,
    Cancel,
    Resume,
    DraftOnly,
    Dismiss,
}

impl VariantAction {
    pub fn label(&self) -> String {
        match self {
            Self::Choose(choice) => choice.label().into(),
            Self::Toggle(path) => path.clone(),
            Self::Confirm => tr("Create the variant", "Créer la variante").into(),
            Self::Cancel => tr("Cancel", "Annuler").into(),
            Self::Resume => tr("Resume the copy", "Reprendre la copie").into(),
            Self::DraftOnly => tr("Keep the draft only", "Garder le brouillon seul").into(),
            Self::Dismiss => tr("Dismiss", "Masquer").into(),
        }
    }

    /// Identifiant stable de l'élément (tests et captures).
    pub fn element_id(&self, index: usize) -> SharedString {
        match self {
            Self::Choose(FilesChoice::Keep) => "variant-choice-keep".into(),
            Self::Choose(FilesChoice::FromPoint) => "variant-choice-point".into(),
            Self::Toggle(_) => format!("variant-untracked-{index}").into(),
            Self::Confirm => "variant-confirm".into(),
            Self::Cancel => "variant-cancel".into(),
            Self::Resume => "variant-resume".into(),
            Self::DraftOnly => "variant-draft-only".into(),
            Self::Dismiss => "variant-dismiss".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariantTone {
    Neutral,
    Warning,
}

/// Ce que le panneau affiche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantModel {
    pub headline: String,
    /// La frontière et ce qui est gardé.
    pub boundary: Option<String>,
    /// Les messages laissés hors de la variante.
    pub affected: Vec<String>,
    /// Les effets externes déjà produits, puis la mention qu'ils ne sont pas annulés.
    pub external: Vec<String>,
    /// Le choix des fichiers : sélection et disponibilité du point.
    pub choice: Option<(FilesChoice, bool)>,
    /// Les non suivis et leur sélection.
    pub untracked: Vec<(String, bool)>,
    /// Les écarts avec les fichiers courants.
    pub diffs: Vec<String>,
    pub detail: Option<String>,
    /// Le texte du message, qui devient le brouillon.
    pub text: Option<String>,
    pub tone: VariantTone,
    pub actions: Vec<VariantAction>,
}

/// Ce que le store dit de la variante de la session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VariantView {
    pub preview: Option<VariantPreview>,
    pub record: Option<VariantRecord>,
    pub busy: bool,
    pub refusal: Option<String>,
}

fn source_unchanged() -> &'static str {
    tr(
        "The source session, its draft and its files stay as they are.",
        "La session source, son brouillon et ses fichiers restent tels quels.",
    )
}

fn boundary_text(p: &VariantPreview) -> String {
    let n = p.prefix.len();
    match p.anchor {
        Anchor::Base => tr_format!(
            "Starts at the start of the session, just before message {}: no earlier message is kept.",
            "Part du départ de la session, juste avant le message {} : aucun message antérieur n’est gardé.",
            p.turn
        ),
        Anchor::Turn(t) => tr_format!(
            "Starts just before message {}: keeps {n} earlier message(s), up to the end of turn {t}.",
            "Part juste avant le message {} : garde {n} message(s) antérieur(s), jusqu’à la fin du tour {t}.",
            p.turn
        ),
    }
}

fn short(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(79).collect::<String>())
    } else {
        line.to_string()
    }
}

/// Le panneau, ou rien quand il n'y a rien à dire.
pub fn variant_model(view: &VariantView) -> Option<VariantModel> {
    let base = |headline: String, tone| VariantModel {
        headline,
        boundary: None,
        affected: vec![],
        external: vec![],
        choice: None,
        untracked: vec![],
        diffs: vec![],
        detail: None,
        text: None,
        tone,
        actions: vec![],
    };
    if view.busy {
        let turn = view.record.as_ref().map_or(0, |r| r.turn);
        return Some(VariantModel {
            detail: Some(
                tr(
                    "Copying, then checking the thread and the files. Nothing is sent, and the source doesn’t change.",
                    "Copie, puis vérification du fil et des fichiers. Rien n’est envoyé et la source ne change pas.",
                )
                .into(),
            ),
            ..base(tr_format!("Creating the variant from message {turn}…", "Création de la variante depuis le message {turn}…"), VariantTone::Neutral)
        });
    }
    if let Some(p) = &view.preview {
        let mut actions = vec![VariantAction::Choose(FilesChoice::Keep), VariantAction::Choose(FilesChoice::FromPoint)];
        let untracked: Vec<(String, bool)> = if p.choice == FilesChoice::Keep {
            p.untracked_paths().into_iter().map(|path| {
                let on = p.untracked.contains(&path);
                (path, on)
            }).collect()
        } else {
            vec![]
        };
        actions.extend(untracked.iter().map(|(path, _)| VariantAction::Toggle(path.clone())));
        actions.extend([VariantAction::Confirm, VariantAction::DraftOnly, VariantAction::Cancel]);
        let mut diffs: Vec<String> = p.diffs().iter().map(|d| d.describe()).collect();
        if diffs.is_empty() {
            diffs.push(tr("Same files as now.", "Mêmes fichiers qu’actuellement.").into());
        }
        let mut external = p.external.clone();
        external.push(external_notice().into());
        let detail = view.refusal.clone().unwrap_or_else(|| {
            tr_format!(
                "{} The variant starts as a draft with this message; nothing is sent.",
                "{} La variante démarre en brouillon avec ce message ; rien n’est envoyé.",
                source_unchanged()
            )
        });
        return Some(VariantModel {
            boundary: Some(boundary_text(p)),
            affected: p.affected.iter().map(|(t, text)| tr_format!("Message {t}: {}", "Message {t} : {}", short(text))).collect(),
            external,
            choice: Some((p.choice, p.point_available())),
            untracked,
            diffs,
            detail: Some(detail),
            text: Some(p.text.clone()),
            tone: if view.refusal.is_some() { VariantTone::Warning } else { VariantTone::Neutral },
            actions,
            ..base(tr_format!("Edit from message {}", "Modifier depuis le message {}", p.turn), VariantTone::Neutral)
        });
    }
    match &view.record {
        Some(r) if r.phase == Phase::Ready => Some(VariantModel {
            detail: Some(tr_format!(
                "Thread kept up to {}; files: {}. Thread and files checked. Nothing was sent. {}",
                "Fil gardé jusqu’à {} ; fichiers : {}. Fil et fichiers vérifiés. Rien n’est parti. {}",
                r.anchor.label(),
                r.choice.label(),
                view.refusal.clone().unwrap_or_else(|| source_unchanged().into())
            )),
            text: Some(r.text.clone()),
            actions: vec![VariantAction::Dismiss],
            ..base(tr_format!("Variant ready: draft from message {}", "Variante prête : brouillon depuis le message {}", r.turn), VariantTone::Neutral)
        }),
        Some(r) if r.unsettled() => Some(VariantModel {
            detail: Some(view.refusal.clone().or_else(|| r.reason.clone()).unwrap_or_else(|| {
                tr("The variant wasn’t checked. Nothing was sent.", "La variante n’a pas été vérifiée. Rien n’est parti.").into()
            })),
            text: Some(r.text.clone()),
            actions: vec![VariantAction::Resume, VariantAction::DraftOnly],
            ..base(tr_format!("Variant from message {} not started", "Variante depuis le message {} non démarrée", r.turn), VariantTone::Warning)
        }),
        _ => view.refusal.clone().map(|reason| VariantModel {
            detail: Some(reason),
            actions: vec![VariantAction::Dismiss],
            ..base(tr("Nothing was copied", "Rien n’a été copié").into(), VariantTone::Warning)
        }),
    }
}

fn view_for(id: &str, cx: &mut App) -> VariantView {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    s.variant(id)
        .map(|v| VariantView { preview: v.preview.clone(), record: v.record.clone(), busy: v.busy, refusal: v.refusal.clone() })
        .unwrap_or_default()
}

fn act(id: &str, action: &VariantAction, shown: &VariantView, cx: &mut App) {
    let store = AgentsStore::global(cx);
    store.update(cx, |s, cx| match action {
        VariantAction::Choose(choice) => {
            s.choose_variant_files(id, *choice, cx);
        }
        VariantAction::Toggle(path) => {
            s.toggle_variant_untracked(id, path, cx);
        }
        VariantAction::Confirm => {
            if let Some(token) = shown.preview.as_ref().map(|p| p.token) {
                s.confirm_variant(id, token, cx).detach();
            }
        }
        VariantAction::Cancel => {
            s.cancel_variant(id, cx);
        }
        VariantAction::Resume => s.resume_variant(id, cx).detach(),
        VariantAction::DraftOnly => {
            s.keep_variant_draft_only(id, cx);
        }
        VariantAction::Dismiss => {
            if !s.dismiss_variant(id, cx) {
                s.cancel_variant(id, cx);
            }
        }
    });
}

fn list(id: &'static str, label: String, items: &[String], th: &ThreadTheme) -> AnyElement {
    div()
        .id(id)
        .role(gpui_kit::Role::List)
        .aria_label(SharedString::from(label.clone()))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_color(th.muted_fg).child(label))
        .children(items.iter().enumerate().map(|(i, item)| {
            div()
                .id(SharedString::from(format!("{id}-{i}")))
                .role(gpui_kit::Role::ListItem)
                .aria_label(SharedString::from(item.clone()))
                .pl(px(8.0))
                .text_color(th.foreground)
                .child(format!("· {item}"))
                .test_support()
        }))
        .test_support()
        .into_any_element()
}

/// Le panneau de la variante de `id`, ou rien.
pub fn variant_panel(id: &str, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    // Le panneau du retour à un message (`rewind`) couvre les deux voies.
    if AgentsStore::global(cx).read(cx).rewind_offered_for(id) {
        return None;
    }
    let drafts = DraftsStore::global(cx);
    window.use_keyed_state(SharedString::from(format!("variant-drafts-{id}")), cx, move |_, cx| {
        cx.observe(&drafts, |_, _, cx| cx.notify())
    });
    let displayed = view_for(id, cx);
    let model = variant_model(&displayed)?;
    let store = AgentsStore::global(cx);
    let (epoch, profile) = {
        let s = store.read(cx);
        (s.epoch, s.draft_profile())
    };
    let th = ThreadTheme::get(cx);
    let tone = match model.tone {
        VariantTone::Neutral => th.muted_fg,
        VariantTone::Warning => th.warning_fg,
    };
    let mut toggles = 0;
    let button = |action: VariantAction, index: usize| {
        let id = id.to_string();
        let shown = displayed.clone();
        let shown_profile = profile.clone();
        let (hover, fg) = (th.accent, th.foreground);
        let label: SharedString = action.label().into();
        let (role, toggled) = match &action {
            VariantAction::Choose(c) => (Some(gpui_kit::Role::RadioButton), Some(model.choice.is_some_and(|(sel, _)| sel == *c))),
            VariantAction::Toggle(path) => (
                Some(gpui_kit::Role::CheckBox),
                Some(model.untracked.iter().any(|(p, on)| p == path && *on)),
            ),
            _ => (None, None),
        };
        let enabled = match &action {
            VariantAction::Choose(FilesChoice::FromPoint) => model.choice.is_some_and(|(_, point)| point),
            _ => true,
        };
        let description: Option<SharedString> = match &action {
            VariantAction::Choose(FilesChoice::FromPoint) if !enabled => Some(inser_agents::review::variant::point_missing().into()),
            VariantAction::Choose(c) => Some(c.description().into()),
            VariantAction::Toggle(_) => Some(tr("Untracked file: copy it into the variant.", "Fichier non suivi : le copier dans la variante.").into()),
            VariantAction::Confirm => Some(tr(
                "Copies the files you chose into an isolated variant, checks the thread and the files, then opens its draft. Nothing is sent.",
                "Copie les fichiers choisis dans une variante isolée, vérifie le fil et les fichiers, puis ouvre son brouillon. Rien n’est envoyé.",
            ).into()),
            VariantAction::Resume => Some(tr(
                "Reads the same variant again and completes it if needed. It never creates a second one.",
                "Relit la même variante et la complète au besoin. Elle n’en crée jamais une seconde.",
            ).into()),
            VariantAction::DraftOnly => Some(tr(
                "Keeps only the message text beside your draft. Nothing is copied or sent.",
                "Garde seulement le texte du message à côté de ton brouillon. Rien n’est copié ni envoyé.",
            ).into()),
            _ => None,
        };
        let primary = matches!(action, VariantAction::Confirm | VariantAction::Resume);
        Button::new(action.element_id(index))
            .accessibility_label(label.clone())
            .when_some(role, |b, role| b.role(role))
            .when_some(toggled, |b, on| b.aria_toggled(if on { Toggled::True } else { Toggled::False }))
            .when_some(description, |b, d| b.aria_description(d))
            .disabled(!enabled)
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .whitespace_nowrap()
            .map(|b| if primary { b.bg(th.secondary).text_color(th.foreground) } else { b.text_color(th.muted_fg) })
            .when(toggled == Some(true), |b| b.bg(th.secondary).text_color(th.foreground))
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg)))
            .when(toggled.is_some(), |b| {
                b.child(Icon::new(if toggled == Some(true) { Lucide::Check } else { Lucide::Circle }).with_size(th.rem(0.75)))
            })
            .child(label)
            .when(enabled, |b| {
                b.on_click(move |_, _, cx| {
                    let current = AgentsStore::global(cx);
                    if current.read(cx).epoch == epoch
                        && current.read(cx).draft_profile() == shown_profile
                        && view_for(&id, cx) == shown
                    {
                        act(&id, &action, &shown, cx)
                    }
                })
            })
            .into_any_element()
    };
    let mut choices = vec![];
    let mut checks = vec![];
    let mut commands = vec![];
    for action in model.actions.iter().cloned() {
        match action {
            VariantAction::Choose(_) => choices.push(button(action, 0)),
            VariantAction::Toggle(_) => {
                checks.push(button(action, toggles));
                toggles += 1;
            }
            _ => commands.push(button(action, 0)),
        }
    }
    let label_div = |eid: &'static str, text: String, color| {
        div()
            .id(eid)
            .role(gpui_kit::Role::Label)
            .aria_label(SharedString::from(text.clone()))
            .text_color(color)
            .child(text)
            .test_support()
    };
    Some(
        div()
            .id(SharedString::from(format!("variant-panel-{id}")))
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(model.headline.clone()))
            .mb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .px(px(8.0))
            .py(px(6.0))
            .th_role(typography::QUEUE_ITEM, &th)
            .child(
                div()
                    .id("variant-headline")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(SharedString::from(model.headline.clone()))
                    .text_color(th.foreground)
                    .child(model.headline.clone())
                    .test_support(),
            )
            .when_some(model.boundary.clone(), |d, b| d.child(label_div("variant-boundary", b, th.foreground)))
            .when(!model.affected.is_empty(), |d| {
                d.child(list("variant-affected", tr("Left out of the variant:", "Laissés hors de la variante :").into(), &model.affected, &th))
            })
            .when(!model.external.is_empty(), |d| {
                d.child(list("variant-external", tr("Not undone:", "Non annulés :").into(), &model.external, &th))
            })
            .when(!choices.is_empty(), |d| {
                d.child(
                    div()
                        .id("variant-choices")
                        .role(gpui_kit::Role::RadioGroup)
                        .aria_label(SharedString::from(tr("Files of the variant", "Fichiers de la variante")))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(choices)
                        .test_support(),
                )
            })
            .when(!checks.is_empty(), |d| {
                d.child(
                    div()
                        .id("variant-untracked")
                        .role(gpui_kit::Role::Group)
                        .aria_label(SharedString::from(tr("Untracked files to copy", "Fichiers non suivis à copier")))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(checks)
                        .test_support(),
                )
            })
            .when(!model.diffs.is_empty(), |d| {
                d.child(list("variant-diffs", tr("Compared with your current files:", "Par rapport à tes fichiers actuels :").into(), &model.diffs, &th))
            })
            .when_some(model.text.clone(), |d, text| {
                d.child(
                    div()
                        .id("variant-text")
                        .role(gpui_kit::Role::Group)
                        .aria_label(SharedString::from(tr_format!("Draft of the variant: {}", "Brouillon de la variante : {}", text.trim())))
                        .max_h(th.rem(7.0))
                        .overflow_y_scroll()
                        .rounded(px(8.0))
                        .bg(th.message)
                        .text_color(th.message_fg)
                        .px(px(8.0))
                        .py(px(4.0))
                        .child(selectable("variant-text-body", text, &th))
                        .test_support(),
                )
            })
            .when_some(model.detail.clone(), |d, detail| d.child(label_div("variant-detail", detail, tone)))
            .when(!commands.is_empty(), |d| d.child(div().flex().flex_wrap().justify_end().gap(px(6.0)).children(commands)))
            .test_support()
            .into_any_element(),
    )
}

/// Le tour du message de l'utilisateur affiché par `row` (`"{seq}:…"`), s'il porte un texte.
fn row_turn(s: &AgentsStore, task_id: &str, row: &UserRow) -> Option<i64> {
    let seq: i64 = row.id.split(':').next()?.parse().ok()?;
    s.logs.get(task_id)?.entries.iter().find(|e| {
        e.seq == seq
            && e.role == Role::User
            && e.content.iter().any(|b| b.message_text().is_some_and(|t| !t.trim().is_empty()))
    })?.turn
}

/// « Modifier depuis ici » sous un message de l'utilisateur ; rien sans tour connu, sous Bash ou
/// tant que la session n'est pas lue.
pub fn edit_here_action(row: &UserRow, env: &RowEnv, cx: &mut App) -> Option<AnyElement> {
    if AgentsStore::global(cx).read(cx).rewind_offered_for(&env.task_id) {
        return super::rewind::rewind_action(row, env, false, cx);
    }
    let id = env.task_id.to_string();
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    if s.is_bash() || !s.tasks.contains_key(&id) {
        return None;
    }
    let turn = row_turn(s, &id, row)?;
    let th = env.th;
    let (fg, hover) = (th.foreground, th.accent);
    let busy = s.variant_busy(&id);
    let detail: SharedString = if AgentsStore::variant_qualified(cx) {
        tr_format!(
            "Opens a comparison from message {turn}: earlier messages, files and effects. Nothing is copied before you confirm, and the source stays as it is.",
            "Ouvre une comparaison depuis le message {turn} : messages antérieurs, fichiers et effets. Rien n’est copié avant ta confirmation et la source reste telle quelle.",
        )
        .into()
    } else {
        tr(
            "This harness doesn’t guarantee restoring the thread or untracked files: you’ll get the message text beside your draft, without changing the thread.",
            "Ce harness ne garantit pas la reprise du fil ni des fichiers non suivis : tu récupéreras le texte du message à côté de ton brouillon, sans changer le fil.",
        )
        .into()
    };
    let label: SharedString = tr("Edit from here", "Modifier depuis ici").into();
    let tip = detail.clone();
    let (epoch, profile, revision) = (s.epoch, s.draft_profile(), s.transcript_revision(&id));
    let shown = row.clone();
    Some(
        Button::new(SharedString::from(format!("variant-edit-{turn}")))
            .accessibility_label(tr_format!("Edit from message {turn}", "Modifier depuis le message {turn}"))
            .aria_description(detail)
            .disabled(busy)
            .focus_visible(move |d| d.shadow(vec![focus_ring(fg)]))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(th.rem(1.5))
            .px(px(8.0))
            .rounded(px(8.0))
            .th_role(typography::BUTTON_SM, &th)
            .whitespace_nowrap()
            .text_color(th.muted_fg)
            .when(busy, |b| b.opacity(0.5))
            .when(!busy, |b| b.cursor_pointer().hover(move |s| s.bg(hover).text_color(fg)))
            .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
            .child(Icon::new(Lucide::GitBranch).with_size(th.rem(0.75)))
            .child(label)
            .when(!busy, |b| {
                b.on_click(move |_, _, cx| {
                    let store = AgentsStore::global(cx);
                    store.update(cx, |s, cx| {
                        if epoch != s.epoch
                            || profile != s.draft_profile()
                            || s.transcript_revision(&id) != revision
                            || row_turn(s, &id, &shown) != Some(turn)
                        {
                            return;
                        }
                        // Le refus (hôte incapable, session occupée) est montré par les panneaux.
                        let _ = s.edit_from_message(&id, turn, cx);
                    });
                })
            })
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests;
