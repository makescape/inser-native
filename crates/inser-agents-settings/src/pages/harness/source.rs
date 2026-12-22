//! La ligne « Source du harness » d'une build de développement : le paquet du dépôt voisin (Dev)
//! ou celui d'un Inser publié (Dernière), la build de chacun, où en est le constructeur, et une
//! nouvelle build à utiliser. Un choix prépare le paquet, puis une confirmation le prend
//! (`source_ready::confirmation`, partagée avec le diagnostic). Absente partout où `inser-core` n'offre pas ce choix.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, px,
};
use inser_agents::harness::core::HarnessKind;
use inser_agents::harness::source::{
    BuildState, HarnessSource, HarnessSourceModel, builder_error, builder_line, engine_updating, missing_line, running_line, trouble_line, updating_reason,
    use_label, waiting_line,
};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{Button, row};
use inser_agents_ui::widgets::source_ready;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::{HarnessPage, Mode};
use crate::controls::segmented_enabled;

/// Dev et Dernière se partagent le profil de chaque hôte : ce qui le protège, selon cet hôte.
fn shared_profile(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::Kernel => tr(
            "On Kernel, both use the same sessions and data. Kernel refuses a newer journal schema and leaves it unchanged.",
            "Sous Kernel, les deux utilisent les mêmes sessions et les mêmes données. Kernel refuse un schéma de journal plus récent et n’y touche pas.",
        ),
        HarnessKind::Bash => tr(
            "On Bash, both use the same sessions and data. Bash does not check which version wrote a session: continuing one in Latest drops what only Dev records.",
            "Sous Bash, les deux utilisent les mêmes sessions et les mêmes données. Bash ne vérifie pas quelle version a écrit une session : la continuer avec Dernière efface ce que seul Dev enregistre.",
        ),
    }
}

impl HarnessPage {
    pub(super) fn source_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.source.read(cx);
        let status = model.status.clone()?;
        let (switching, error) = (model.switching, model.error.clone());
        // Comme l'hôte : « Continuer » choisi, le profil reste au service et à son paquet.
        let locked = self.service.summary.as_ref().is_some_and(|s| s.as_ref().is_ok_and(|s| s.view.mode == Ok(Mode::Persistent)));
        let t = *cx.tokens();
        let store = AgentsStore::global(cx).read(cx);
        let updating = engine_updating(store);
        let line = |id: &'static str, role: Role, text: String, color| {
            let text = SharedString::from(text);
            div().id(id).test_support().role(role).aria_label(text.clone()).mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(color).child(text)
        };
        let builder = builder_line(&status);
        let building = status.builder.as_ref().is_some_and(|b| b.state == BuildState::Building);
        let waiting = waiting_line(&status).filter(|_| !switching && !locked && !updating);
        let info = div()
            .min_w_0()
            .flex_1()
            .child(div().text_color(t.fg).child(tr("Harness source", "Source du harness")))
            .child(line(
                "harness-source-help",
                Role::Label,
                tr_format!(
                    "Dev runs the package built from the neighbouring Orcharness checkout, local changes included. Latest runs what a published Inser uses. Switching restarts the harness, like switching the session host. {}",
                    "Dev utilise le paquet construit depuis le dépôt Orcharness voisin, modifications locales comprises. Dernière utilise celui d’un Inser publié. Changer redémarre le harness, comme changer d’hôte. {}",
                    shared_profile(self.kind)
                ),
                t.fg_muted,
            ))
            .child(line("harness-source-running", Role::Status, running_line(&status), t.fg_soft))
            .when_some(missing_line(&status), |d, text| d.child(line("harness-source-missing", Role::Status, text.into(), if building { t.fg_soft } else { t.diag_warning })))
            .when_some(trouble_line(&status), |d, text| d.child(line("harness-source-trouble", Role::Label, text, t.diag_warning)))
            .when(updating && !locked, |d| d.child(line("harness-source-updating", Role::Label, updating_reason().into(), t.fg_muted)))
            .when(locked, |d| {
                d.child(line("harness-source-locked", Role::Label, tr(
                    "Keep running is chosen: choose Stop with Inser to change the harness source.",
                    "« Continuer » est choisi : choisis « S'arrêter avec Inser » pour changer la source du harness.",
                ).into(), t.fg_muted))
            })
            .when_some(builder, |d, (text, failed)| {
                d.child(line("harness-source-builder", Role::Status, text, if failed { t.diag_warning } else { t.fg_muted }))
            })
            .when_some(waiting.zip(status.waiting), |d, (text, source)| {
                d.child(line("harness-source-waiting", Role::Status, text, t.fg_soft)).child(div().mt(px(8.0)).flex().child(
                    Button::new("harness-source-use").label(use_label(source)).on_click(move |_, _, cx| HarnessSourceModel::choose(source, cx)),
                ))
            })
            .children(source_ready::confirmation(locked, cx))
            .when(switching, |d| d.child(line("harness-source-switching", Role::Status, tr("Preparing the package…", "Préparation du paquet…").into(), t.fg_soft)))
            .when_some(error, |d, text| {
                d.child(line("harness-source-error", Role::Label, tr_format!("Could not switch: {text}", "Changement impossible : {text}"), t.diag_error))
            });
        let choice = segmented_enabled(
            "harness-source",
            &status.choice,
            [HarnessSource::Dev, HarnessSource::Latest].into_iter().map(|source| (source, source.name().into())).collect(),
            !switching && !locked && !updating,
            |source, _, cx| HarnessSourceModel::choose(source, cx),
        );
        // Sous la ligne, sur toute sa largeur : une erreur du compilateur se lit alignée.
        let excerpt = builder_error(&status).map(|text| {
            let text = SharedString::from(text);
            div()
                .id("harness-source-builder-error")
                .test_support()
                .role(Role::Label)
                .aria_label(text.clone())
                .mx(px(14.0))
                .mb(px(12.0))
                .rounded(px(6.0))
                .bg(t.fills().field)
                .px(px(10.0))
                .py(px(8.0))
                .text_role(typography::CODE_BLOCK, cx)
                .text_color(t.fg_soft)
                .child(text)
        });
        let control = div()
            .id("harness-source-choice")
            .test_support()
            .role(Role::Group)
            .aria_label(tr("Harness source", "Source du harness"))
            .flex_none()
            .child(choice);
        Some(div().flex().flex_col().child(row().child(info).child(control)).children(excerpt).into_any_element())
    }
}

#[cfg(test)]
mod tests;
