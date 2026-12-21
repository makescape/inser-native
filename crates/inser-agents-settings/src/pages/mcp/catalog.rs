//! US37 · Section « Catalogue » de la page MCP : les connecteurs connus, en lecture seule. Une
//! entrée se relit (définition, provenance, portée, conditions, verdict) avant toute action ;
//! seule une entrée sans conflit préremplit le formulaire d'ajout manuel, qui reste le seul
//! chemin d'écriture. Rien n'est installé, lancé ni activé d'ici.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use inser_agents::settings::mcp::catalog::{CATALOG_REVISION, CatalogConnector, CatalogContext, CatalogRow, Verdict, catalog_draft, catalog_rows, entry_target, scope_lines};
use inser_agents::settings::mcp::transport_label;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, group, row, section, tag};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt as _;

use super::McpPage;
use super::super::providers::note;
use crate::roles;

/// Les lignes de définition montrées avant toute action : (libellé, valeur).
pub fn definition_lines(e: &CatalogConnector) -> Vec<(&'static str, String)> {
    let mut out = vec![
        (tr("Provenance", "Provenance"), e.provenance.to_string()),
        (tr("Revision", "Révision"), e.revision.to_string()),
        (tr("Transport", "Transport"), transport_label(e.transport.as_str()).to_string()),
        (if e.url.is_empty() { tr("Command", "Commande") } else { tr("Address", "Adresse") }, entry_target(e)),
    ];
    if !e.env.is_empty() {
        out.push((tr("Variables to fill", "Variables à remplir"), e.env.join(", ")));
    }
    if !e.headers.is_empty() {
        out.push((tr("Headers to fill", "En-têtes à remplir"), e.headers.join(", ")));
    }
    if let Some(extra) = e.extra_arg {
        out.push((tr("To add", "À ajouter"), tr(extra.0, extra.1).to_string()));
    }
    out
}

impl McpPage {
    /// Le contexte de comparaison : serveurs relus et ajout offert.
    pub(super) fn catalog_context<'a>(&self, settings: Option<&'a inser_agents::harness::McpSettings>, cx: &App) -> CatalogContext<'a> {
        let store = self.store.read(cx);
        let can_add = store.harness_offers("harness_mcp_add") && !store.kernel_only(inser_agents::settings::pages::NamedPage::Mcp);
        CatalogContext { settings, can_add }
    }

    /// Reprend une entrée dans le formulaire d'ajout manuel, sans rien envoyer.
    pub(super) fn use_entry(&mut self, entry: CatalogConnector, window: &mut Window, cx: &mut Context<Self>) {
        let ok = {
            let slot = self.store.read(cx).mcp.clone();
            let rows = catalog_rows(self.catalog_context(slot.settings.as_ref(), cx));
            rows.iter().any(|r| r.entry.id == entry.id && r.verdict.allows_draft()) && slot.op.is_none()
        };
        if !ok {
            return;
        }
        self.close(window, cx);
        let draft = catalog_draft(&entry);
        self.fields.get("name", Some(&draft.name), true, |s| s.placeholder(tr("Name, e.g. github", "Nom, ex. github")), Self::on_field, window, cx);
        self.fields.get("command", Some(&draft.command), false, |s| s.placeholder(tr("Command, e.g. npx", "Commande, ex. npx")), Self::on_field, window, cx);
        self.fields.get("url", Some(&draft.url), false, |s| s.placeholder(tr("https://example.dev/mcp", "https://exemple.dev/mcp")), Self::on_field, window, cx);
        for r in draft.env.iter().chain(draft.headers.iter()) {
            self.fields.get(&format!("pn:{}", r.id), Some(&r.name), false, |s| s, Self::on_field, window, cx);
        }
        self.new_args(Some(draft.args.clone()), window, cx);
        self.draft = draft;
        self.from_catalog = Some(entry);
        self.reviewing = None;
        self.adding = true;
        cx.notify();
    }

    fn catalog_row(&self, r: &CatalogRow, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let e = r.entry;
        let open = self.reviewing == Some(e.id);
        let tone = match &r.verdict {
            Verdict::Ready => t.fg_muted,
            Verdict::AlreadyPresent { .. } => t.fg_muted,
            Verdict::Conflict { .. } | Verdict::Uncertain { .. } => t.diag_warning,
            Verdict::Blocked { .. } => t.diag_error,
        };
        let verdict = r.verdict.text();
        let head = row()
            .items_start()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x(px(8.0))
                            .gap_y(px(4.0))
                            .child(div().text_color(t.fg).child(tr(e.title.0, e.title.1)))
                            .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(e.id))
                            .child(tag(transport_label(e.transport.as_str()).to_string(), cx))
                            .child(tag(tr_format!("rev. {}", "rév. {}", e.revision), cx)),
                    )
                    .child(note(tr_format!("From {}", "Source : {}", e.provenance), cx).mt(px(1.0)))
                    .child(
                        div()
                            .id(SharedString::from(format!("mcp-catalog-verdict-{}", e.id)))
                            .role(gpui_kit::Role::Label)
                            .aria_label(verdict.clone())
                            .mt(px(1.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(tone)
                            .child(verdict),
                    ),
            )
            .child(
                div().flex_none().self_center().child(
                    Button::new(SharedString::from(format!("mcp-catalog-review-{}", e.id)))
                        .tone(Tone::Ghost)
                        .icon(if open { Lucide::ChevronUp } else { Lucide::ChevronDown })
                        .label(if open { tr("Close", "Fermer") } else { tr("Review", "Relire") })
                        .name(if open { tr_format!("Close {}", "Fermer {}", e.id) } else { tr_format!("Review {}", "Relire {}", e.id) })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reviewing = if this.reviewing == Some(e.id) { None } else { Some(e.id) };
                            cx.notify();
                        })),
                ),
            );
        if !open {
            return head.into_any_element();
        }
        let file = self.store.read(cx).mcp.settings.as_ref().map(|s| s.file.clone());
        let lines = definition_lines(&e);
        let allowed = r.verdict.allows_draft() && !busy;
        let preview = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(14.0))
            .pb(px(12.0))
            .children(lines.into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .gap(px(8.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .child(div().w(px(132.0)).flex_none().text_color(t.fg_faint).child(label))
                    .child(div().min_w_0().flex_1().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_muted).child(value))
                    .into_any_element()
            }))
            .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg).child(tr("Scope", "Portée")))
            .children(scope_lines(file.as_deref()).into_iter().map(|l| note(l, cx).into_any_element()))
            .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg).child(tr("Conditions", "Conditions")))
            .children(e.conditions.iter().map(|c| note(tr(c.0, c.1), cx).into_any_element()))
            .child(
                div().flex().justify_end().gap(px(6.0)).child(
                    Button::new(SharedString::from(format!("mcp-catalog-use-{}", e.id)))
                        .tone(Tone::Raised)
                        .icon(Lucide::Pencil)
                        .label(tr("Fill the add form", "Remplir le formulaire d’ajout"))
                        .title(if allowed {
                            tr("Nothing is written until you press Add.", "Rien n’est écrit avant « Ajouter ».")
                        } else {
                            tr("Not available: see the explanation above.", "Indisponible : voir l’explication ci-dessus.")
                        })
                        .disabled(!allowed)
                        .on_click(cx.listener(move |this, _, w, cx| this.use_entry(e, w, cx))),
                ),
            );
        div().child(head).child(preview).into_any_element()
    }

    pub(super) fn catalog_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let slot = self.store.read(cx).mcp.clone();
        let rows = catalog_rows(self.catalog_context(slot.settings.as_ref(), cx));
        let busy = slot.op.is_some();
        let items: Vec<AnyElement> = rows.iter().map(|r| self.catalog_row(r, busy, cx)).collect();
        section(
            "agents-mcp-catalog",
            tr("Catalog", "Catalogue"),
            Some(
                div()
                    .child(tr_format!(
                        "reviewed {CATALOG_REVISION}, read-only: nothing is installed or started",
                        "relu le {CATALOG_REVISION}, lecture seule : rien n’est installé ni lancé"
                    ))
                    .into_any_element(),
            ),
            false,
            group(items, cx),
            cx,
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::settings::mcp::catalog::CATALOG;
    use inser_core::i18n::{Language, with_language};

    /// La définition relue montre provenance, révision, transport, cible et champs à remplir, sans
    /// aucune valeur, en anglais et en français.
    #[test]
    fn definition_relue() {
        let gh = CATALOG.iter().find(|e| e.id == "github").unwrap();
        let en = with_language(Language::English, || definition_lines(gh));
        assert_eq!(en[0], ("Provenance", gh.provenance.to_string()));
        assert_eq!(en[2], ("Transport", "HTTP".to_string()));
        assert_eq!(en[3], ("Address", "https://api.githubcopilot.com/mcp/".to_string()));
        assert_eq!(en.last().unwrap(), &("Headers to fill", "Authorization".to_string()));
        let fs = CATALOG.iter().find(|e| e.id == "filesystem").unwrap();
        let fr = with_language(Language::French, || definition_lines(fs));
        assert_eq!(fr[3], ("Commande", "npx -y @modelcontextprotocol/server-filesystem".to_string()));
        assert_eq!(fr.last().unwrap().0, "À ajouter");
    }
}
