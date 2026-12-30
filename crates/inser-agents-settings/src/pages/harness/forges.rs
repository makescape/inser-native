//! « Forges » : les GitLab où `glab` est connecté, et celui qu'Inser ne doit pas joindre (US106).
use gpui_kit::{AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div};
use inser_agents::settings::forges::{Forges, Seen};
use inser_agents_ui::widgets::settings_ui::{group, row, section, toggle_named};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::super::engine_setup::{icon_button, spin_icon};

pub struct ForgesView {
    forges: Entity<Forges>,
    _changed: Subscription,
}

impl ForgesView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let forges = Forges::global(cx);
        let changed = cx.observe(&forges, |_, _, cx| cx.notify());
        forges.update(cx, |f, cx| f.read(cx));
        Self { forges, _changed: changed }
    }

    fn state(seen: &Seen, off: bool) -> (String, bool) {
        match &seen.state {
            _ if off => (tr("Off. Inser reads and writes nothing there.", "Éteint. Inser n'y lit et n'y écrit rien.").into(), false),
            Ok((account, Some(version))) => (tr_format!("Signed in as {account} · GitLab {version}", "Connecté avec {account} · GitLab {version}"), false),
            Ok((account, None)) => (tr_format!("Signed in as {account}", "Connecté avec {account}"), false),
            Err(why) => (why.clone(), true),
        }
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let forges = self.forges.read(cx);
        let mut rows: Vec<AnyElement> = forges.hosts().into_iter().enumerate().map(|(i, seen)| {
            let (host, off) = (seen.host.clone(), forges.is_off(&seen.host));
            let (state, wrong) = Self::state(&seen, off);
            row()
                .child(div().id(("agents-forge", i)).role(Role::Status).aria_label(format!("{host}. {state}")).flex_1().min_w_0()
                    .child(div().text_color(t.fg).child(host.clone()))
                    .child(div().text_role(typography::META, cx).text_color(if wrong { t.diag_warning } else { t.fg_muted }).child(state)))
                .child(toggle_named(("agents-forge-toggle", i), tr_format!("Use {host}", "Utiliser {host}"), !off, false, None, {
                    let forges = self.forges.clone();
                    move |on, _, cx| forges.update(cx, |f, cx| f.set_on(&host, on, cx))
                }, cx))
                .into_any_element()
        }).collect();
        let help = match forges.problem() {
            Some(why) => why.to_string(),
            None if forges.reading() && rows.is_empty() => tr("Reading `glab`…", "Lecture de `glab`…").into(),
            None if rows.is_empty() => tr(
                "No GitLab. Install GitLab CLI (`glab`), then run `glab auth login`: Inser recognizes it by itself.",
                "Aucun GitLab. Installe GitLab CLI (`glab`), puis lance `glab auth login` : Inser le reconnaît tout seul.",
            ).into(),
            None => tr(
                "To add another one, run `glab auth login --hostname` with its host. GitHub goes through `gh`.",
                "Pour en ajouter un autre, lance `glab auth login --hostname` avec son hôte. GitHub passe par `gh`.",
            ).into(),
        };
        let wrong = forges.problem().is_some();
        rows.push(row().child(
            div().id("agents-forges-help").role(Role::Status).aria_label(help.clone()).min_w_0().flex_1()
                .text_role(typography::DESCRIPTION, cx).text_color(if wrong { t.diag_warning } else { t.fg_muted }).child(help),
        ).into_any_element());
        rows
    }
}

impl Render for ForgesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, reading) = (self.rows(cx), self.forges.read(cx).reading());
        let refresh = icon_button(
            "agents-forges-refresh",
            spin_icon("agents-forges-refresh-icon", Lucide::RefreshCw, 13.0, reading),
            tr("Read GitLab connections again", "Relire les connexions GitLab"),
            24.0,
            reading,
            cx.listener(|this, _, _, cx| this.forges.update(cx, |f, cx| f.read(cx))),
            cx,
        );
        section("agents-application-forges", "Forges", Some(refresh), false, group(rows, cx), cx)
    }
}
