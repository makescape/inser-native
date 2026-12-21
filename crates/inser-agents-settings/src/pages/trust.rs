//! Page « Projets de confiance » (`settings/TrustPage.tsx`, termorcharness v0.2.2, `#/trust`) : les
//! décisions de la machine (`harness_trusted_projects`), retirées avec `harness_distrust_project` ;
//! un dossier se lit (`harness_project_trust`) puis s'approuve tel que lu (`harness_trust_project`,
//! par empreintes). La confiance couvre ce qu'un projet déclare : serveurs MCP, skills, agents ;
//! pas ses règles. Le dossier se choisit au sélecteur de la plateforme ; si le sélecteur manque,
//! un champ texte prend le relais (comme hors de Tauri dans l'original).

use std::collections::HashSet;

use gpui_kit::component::input::InputEvent;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{Declaration, DeclarationKind, ProjectTrust, SkippedDeclaration, TaskView, TrustState};
use inser_agents::settings::mcp::trust_label;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::settings::trust::{coverage, decided_label, distrust_warning, kind_label, middle_ellipsis, open_tasks_in, unapproved};
use inser_agents::store::{AgentsStore, TrustOp};
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, Tone, WithFocus, action_error, focusable, failed, group, keyed_focus, on_escape, page_head, pending, row, section, selectable,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use super::mcp::trust_tone;
use super::providers::{Fields, autofocus, inline_panel, link_row, mono_field, refresh_button};
use crate::roles;

/// « Ignoré, jamais chargé : a (raison) ; b (raison) ».
pub fn skipped_line(skipped: &[SkippedDeclaration]) -> Option<String> {
    (!skipped.is_empty()).then(|| {
        tr_format!("Ignored and never loaded: {}", "Ignoré, jamais chargé : {}", skipped.iter().map(|s| format!("{} ({})", s.source, s.reason)).collect::<Vec<_>>().join(tr("; ", " ; ")))
    })
}

/// La lecture d'un dossier attend une décision : « Faire confiance » / « Pas maintenant ».
pub fn awaits_decision(state: TrustState) -> bool {
    matches!(state, TrustState::Undecided | TrustState::Changed)
}

/// Le projet déclare des serveurs MCP (renvoi vers « Serveurs MCP »).
pub fn declares_servers(p: &ProjectTrust) -> bool {
    p.declarations.iter().any(|d| d.kind == DeclarationKind::Mcp)
}

pub struct TrustPage {
    store: Entity<AgentsStore>,
    fields: Fields,
    confirming: HashSet<String>,
    open: HashSet<String>,
    /// Le dossier lu, en attente d'une décision.
    folder: Option<String>,
    /// Le sélecteur de dossier a échoué : le champ texte le remplace.
    typed: bool,
    _subscriptions: Vec<Subscription>,
}

impl TrustPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.load_trust(false, cx).detach());
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self { store, fields: Fields::new(), confirming: HashSet::new(), open: HashSet::new(), folder: None, typed: false, _subscriptions: subscriptions }
    }

    fn on_field(&mut self, _key: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => self.submit_typed(window, cx),
            _ => {}
        }
    }

    fn reload(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.load_trust(true, cx)).detach();
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).trust.op.is_some()
    }

    fn read_folder(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.folder = Some(path.clone());
        let task = self.store.update(cx, |s, cx| s.read_project_trust(&path, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if task.await.is_none() {
                let _ = this.update(cx, |this, cx| {
                    this.folder = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose project folder", "Choisir le dossier d'un projet").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            match rx.await {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        let path = path.to_string_lossy().to_string();
                        let _ = this.update_in(cx, |this, window, cx| this.read_folder(path, window, cx));
                    }
                }
                Ok(Ok(None)) => {}
                // Pas de sélecteur sur cette plateforme : le champ texte prend le relais.
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.typed = true;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn submit_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.fields.value("folder", cx).trim().to_string();
        if !text.is_empty() && !self.busy(cx) {
            self.read_folder(text, window, cx);
        }
    }

    fn close_read(&mut self, cx: &mut Context<Self>) {
        self.folder = None;
        self.store.update(cx, |s, cx| s.clear_project_read(cx));
        cx.notify();
    }

    fn approve(&mut self, folder: String, digests: Vec<String>, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.trust_project(&folder, digests, cx)).detach();
    }

    fn distrust(&mut self, project: String, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.store.update(cx, |s, cx| s.distrust_project(&project, cx));
        cx.spawn_in(window, async move |this, cx| {
            let _ = task.await;
            let _ = this.update(cx, |this, cx| {
                this.confirming.remove(&project);
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- rendu ----------

    /// Une déclaration : sorte, nom, fichier qui la déclare, détail du harness.
    fn declaration(d: &Declaration, tone: gpui_kit::Rgba, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let detail: SharedString = d.detail.clone().into();
        div()
            .flex()
            .min_w_0()
            .items_baseline()
            .gap(px(8.0))
            .text_role(typography::DESCRIPTION, cx)
            .text_color(tone)
            .child(div().flex_none().child(kind_label(d.kind)))
            .child(div().flex_none().text_color(t.fg_soft).child(d.name.clone()))
            .child(div().flex_none().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(d.source.clone()))
            .when(!d.detail.is_empty(), |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!("decl-{}-{}-{}", d.source, d.name, d.sha256)))
                        .min_w_0()
                        .truncate()
                        .text_role(roles::MONO_CAPTION, cx)
                        .text_color(t.fg_faint)
                        .child(detail.clone())
                        .tooltip(move |w, cx| tooltip(detail.clone(), w, cx)),
                )
            })
            .into_any_element()
    }

    fn declarations(list: &[&Declaration], cx: &App) -> AnyElement {
        let tone = cx.tokens().fg_muted;
        div().flex().flex_col().gap(px(2.0)).children(list.iter().map(|d| Self::declaration(d, tone, cx))).into_any_element()
    }

    fn path(id: String, project: &str, cx: &App) -> AnyElement {
        let full: SharedString = project.to_string().into();
        div()
            .id(SharedString::from(id))
            .min_w_0()
            .truncate()
            .text_role(roles::MONO, cx)
            .text_color(cx.tokens().fg)
            .child(middle_ellipsis(project, 56))
            .tooltip(move |w, cx| tooltip(full.clone(), w, cx))
            .into_any_element()
    }

    fn project_row(&mut self, p: &ProjectTrust, tasks: &[TaskView], busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let project = p.project.clone();
        let open = self.open.contains(&project);
        let fresh = unapproved(&p.declarations, &p.trusted);

        let mut facts: Vec<AnyElement> = Vec::new();
        if p.decided_at_ms.is_some() && !fresh.is_empty() {
            facts.push(
                div()
                    .mt(px(6.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("trust-{project}-fresh")))
                            .role(gpui_kit::Role::Label)
                            .aria_label(tr("Added or changed since approval and not loaded:", "Ajouté ou modifié depuis l'approbation, non chargé :"))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.diag_warning)
                            .child(tr("Added or changed since approval and not loaded:", "Ajouté ou modifié depuis l'approbation, non chargé :")),
                    )
                    .child(div().mt(px(2.0)).child(Self::declarations(&fresh, cx)))
                    .into_any_element(),
            );
        }
        if let Some(line) = skipped_line(&p.skipped) {
            let sid = SharedString::from(format!("trust-{project}-skipped"));
            facts.push(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(selectable(sid, &line, cx)).into_any_element());
        }

        let toggle_id = project.clone();
        let left = div()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(8.0))
                    .gap_y(px(2.0))
                    .child(Self::path(format!("trust-path-{project}"), &project, cx))
                    .child(div().flex_none().text_role(typography::DESCRIPTION, cx).text_color(trust_tone(p.state, &t)).child(trust_label(p.state)))
                    .when(!p.present, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("trust-absent-{project}")))
                                .role(gpui_kit::Role::Label)
                                .aria_label(tr("folder missing", "dossier absent"))
                                .flex_none()
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.diag_warning)
                                .child(tr("folder missing", "dossier absent")),
                        )
                    })
                    .when(declares_servers(p), |d| {
                        let go = cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Mcp), cx)));
                        let mid = SharedString::from(format!("trust-mcp-{project}"));
                        let mcp_name: SharedString = tr_format!("MCP servers · {project}", "Serveurs MCP · {project}").into();
                        d.child(WithFocus::new(mid.clone(), move |focus, _, cx| {
                            let t = *cx.tokens();
                            focusable(div().id(mid), &focus, true, cx)
                                .role(gpui_kit::Role::Link)
                                .aria_label(mcp_name)
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.0))
                                .rounded(px(4.0))
                                .px(px(4.0))
                                // Texte nu : 2 px de marge sous l'anneau intérieur, rendus par une
                                // marge négative (la ligne ne change pas de hauteur).
                                .py(px(2.0))
                                .my(px(-2.0))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_faint)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(t.fg))
                                .tooltip(|w, cx| tooltip(tr(
                                    "View this project’s servers under MCP servers (read-only)",
                                    "Ses serveurs MCP, en lecture seule, dans « Serveurs MCP »",
                                ), w, cx))
                                .on_click(go)
                                .child(Icon::new(Lucide::ArrowUpRight).with_size(px(12.0)))
                                .child(tr("MCP servers", "Serveurs MCP"))
                                .into_any_element()
                        }))
                    }),
            )
            .child(
                div()
                    .mt(px(1.0))
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_muted)
                    .child(tr_format!("Approved: {}", "Approuvé : {}", coverage(&p.trusted)))
                    .when_some(p.decided_at_ms, |d, ms| d.child(div().text_color(t.fg_faint).child(format!(" · {}", decided_label(ms)))))
                    .when(!p.trusted.is_empty(), |d| {
                        let flip = cx.listener(move |this, _, _, cx| {
                            if !this.open.remove(&toggle_id) {
                                this.open.insert(toggle_id.clone());
                            }
                            cx.notify();
                        });
                        let did = SharedString::from(format!("trust-detail-{project}"));
                        let detail_name: SharedString = format!("{} · {project}", if open { tr("hide", "masquer") } else { tr("details", "détail") }).into();
                        d.child(WithFocus::new(did.clone(), move |focus, _, cx| {
                            let t = *cx.tokens();
                            focusable(div().id(did), &focus, true, cx)
                                .role(gpui_kit::Role::Button)
                                .aria_label(detail_name)
                                .aria_expanded(open)
                                .ml(px(6.0))
                                .rounded(px(4.0))
                                .px(px(4.0))
                                // Texte nu : 2 px de marge sous l'anneau intérieur, rendus par une
                                // marge négative (la ligne ne change pas de hauteur).
                                .py(px(2.0))
                                .my(px(-2.0))
                                .text_color(t.fg_faint)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(t.fg).underline())
                                .on_click(flip)
                                .child(if open { tr("hide", "masquer") } else { tr("details", "détail") })
                                .into_any_element()
                        }))
                    }),
            )
            .when(open, |d| d.child(div().mt(px(4.0)).child(Self::declarations(&p.trusted.iter().collect::<Vec<_>>(), cx))))
            .when(!p.present, |d| {
                d.child(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr(
                    "The folder is missing. Nothing was read or loaded.",
                    "Le dossier n'est plus là : rien n'en est lu ni chargé.",
                )))
            })
            .children(facts);

        let (approve_project, digests) = (project.clone(), p.declarations.iter().map(|d| d.sha256.clone()).collect::<Vec<_>>());
        let confirm_id = project.clone();
        let right = div()
            .flex()
            .flex_none()
            .flex_col()
            .items_end()
            .gap(px(6.0))
            .when(p.state == TrustState::Changed && p.present, |d| {
                d.child(
                    Button::new(SharedString::from(format!("trust-approve-{project}")))
                        .icon(Lucide::ShieldCheck)
                        .label(tr("Approve as is", "Approuver tel quel"))
                        .title(tr("Trust the project’s current declarations as listed", "Approuve ce que le projet déclare maintenant, tel que listé"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.approve(approve_project.clone(), digests.clone(), cx))),
                )
            })
            .child(
                Button::new(SharedString::from(format!("trust-distrust-{project}")))
                    .tone(Tone::Danger)
                    .label(tr("Revoke trust", "Retirer la confiance"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirming.insert(confirm_id.clone());
                        cx.notify();
                    })),
            );

        let confirming = self.confirming.contains(&project).then(|| {
            let (c, d) = (project.clone(), project.clone());
            let weak = cx.entity().downgrade();
            // Le focus va au bouton « Retirer la confiance » (`autoFocus` de l'original).
            Confirm::new(&format!("trust-{project}"), distrust_warning(&p.trusted, open_tasks_in(&project, tasks)), tr("Revoke trust", "Retirer la confiance"))
                .icon(Lucide::ShieldOff)
                .busy(busy)
                .focus_action(true)
                .on_cancel(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.confirming.remove(&c);
                        cx.notify();
                    });
                })
                .on_confirm(cx.listener(move |this, _, w, cx| this.distrust(d.clone(), w, cx)))
        });

        div().child(row().items_start().child(left).child(right)).children(confirming).into_any_element()
    }

    fn add_project(&mut self, op: Option<&TrustOp>, reading: Option<&ProjectTrust>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let busy = op.is_some();
        let is_reading = matches!(op, Some(TrustOp::Read { .. }));
        let mut out = Vec::new();
        if self.typed {
            let input = self.fields.get(
                "folder",
                None,
                false,
                |s| s.placeholder(tr("Absolute folder path, e.g. C:\\Projects\\studio-api", "Chemin absolu du dossier, ex. C:\\Projets\\atelier-api")),
                Self::on_field,
                window,
                cx,
            );
            let filled = self.fields.filled("folder", true, cx);
            out.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(mono_field(&input, window, cx).flex_1())
                    .child(
                        Button::new("trust-read")
                            .tone(Tone::Raised)
                            .label(if is_reading { tr("Loading…", "Lecture…") } else { tr("Read", "Lire") })
                            .disabled(busy || !filled)
                            .on_click(cx.listener(|this, _, w, cx| this.submit_typed(w, cx))),
                    )
                    .into_any_element(),
            );
        } else {
            out.push(link_row(
                "trust-pick",
                Lucide::FolderOpen,
                if is_reading { tr("Reading folder…", "Lecture du dossier…") } else { tr("Choose folder…", "Choisir un dossier…") },
                busy,
                cx.listener(|this, _, w, cx| this.pick(w, cx)),
                cx,
            ));
        }

        let reading = reading.filter(|_| self.folder.is_some());
        if let Some(r) = reading {
            let decide = awaits_decision(r.state);
            let esc = cx.entity().downgrade();
            let folder = self.folder.clone();
            let digests: Vec<String> = r.declarations.iter().map(|d| d.sha256.clone()).collect();
            let declared: Vec<&Declaration> = r.declarations.iter().collect();
            out.push(
                inline_panel(cx)
                    .on_key_down(on_escape(move |_, cx| {
                        let _ = esc.update(cx, |this, cx| this.close_read(cx));
                    }))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(Self::path(format!("trust-reading-{}", r.project), &r.project, cx))
                            .child(div().flex_none().text_role(typography::DESCRIPTION, cx).text_color(trust_tone(r.state, &t)).child(trust_label(r.state))),
                    )
                    .when(!r.declarations.is_empty(), |d| {
                        d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr_format!(
                            "This project declares {}:",
                            "Ce projet déclare {} :", coverage(&r.declarations))))
                            .child(Self::declarations(&declared, cx))
                    })
                    .when(r.declarations.is_empty(), |d| {
                        d.child(
                            div()
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_muted)
                                .child(tr(
                                    "This folder declares no MCP servers, skills or agents. There’s nothing to approve.",
                                    "Ce dossier ne déclare ni serveur MCP, ni skill, ni agent : rien à approuver.",
                                )),
                        )
                    })
                    .when_some(skipped_line(&r.skipped), |d, line| {
                        d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(selectable("trust-reading-skipped", &line, cx)))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .when(r.state == TrustState::Trusted, |d| {
                                d.child(div().mr_auto().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Approved as is.", "Approuvé tel quel.")))
                            })
                            .child(
                                Button::new("trust-close")
                                    .tone(Tone::Ghost)
                                    .label(if decide { tr("Not now", "Pas maintenant") } else { tr("Close", "Fermer") })
                                    .on_click(cx.listener(|this, _, _, cx| this.close_read(cx))),
                            )
                            .when_some(folder.filter(|_| decide), |d, folder| {
                                // « Faire confiance » prend le focus à l'ouverture (`autoFocus`).
                                let focus = keyed_focus(&ElementId::from("trust-do"), window, cx);
                                autofocus(SharedString::from(format!("trust-do-open-{}", r.project)), &focus, window, cx);
                                d.child(
                                    Button::new("trust-do")
                                        .track_focus(&focus)
                                        .tone(Tone::Raised)
                                        .icon(Lucide::ShieldCheck)
                                        .label(tr("Trust", "Faire confiance"))
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| this.approve(folder.clone(), digests.clone(), cx))),
                                )
                            }),
                    )
                    .into_any_element(),
            );
        }
        out
    }
}

impl Render for TrustPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let slot = s.trust.clone();
        let tasks: Vec<TaskView> = s.tasks.values().cloned().collect();
        let busy = slot.op.is_some();

        let aside = slot.projects.as_ref().map(|_| refresh_button("trust-reload", tr("Refresh projects", "Relire les projets"), slot.loading, slot.loading || busy, cx.listener(Self::reload), cx));

        let mut rows: Vec<AnyElement> = Vec::new();
        if let (Some(_), Some(e)) = (&slot.projects, &slot.error) {
            rows.push(failed("trust-refetch", tr("Refresh failed", "Relecture en échec"), e, cx.listener(Self::reload), cx));
        }
        match &slot.projects {
            None => rows.push(match &slot.error {
                Some(e) => failed("trust-retry", tr("Could not load trust decisions", "Décisions illisibles"), e, cx.listener(Self::reload), cx),
                None => pending(tr("Loading projects…", "Lecture des projets…"), cx),
            }),
            Some(list) if list.is_empty() => rows.push(pending(tr("No trusted projects on this machine.", "Aucun projet approuvé sur cette machine."), cx)),
            Some(list) => {
                for p in list {
                    rows.push(self.project_row(p, &tasks, busy, cx));
                }
            }
        }
        let list_aside = slot.projects.as_ref().filter(|p| !p.is_empty()).map(|_| div().child(tr("most recent decision first", "la décision la plus récente d'abord")).into_any_element());
        let add = self.add_project(slot.op.as_ref(), slot.reading.as_ref(), window, cx);

        div()
            .child(page_head(
                tr("Trusted projects", "Projets de confiance"),
                tr(
                    "The harness loads MCP servers, skills and agents declared by these projects. New or changed declarations require your approval again.",
                    "Les projets dont le harness charge les serveurs MCP, skills et agents déclarés. Une déclaration nouvelle ou modifiée redemande ta confiance.",
                ),
                aside,
                cx,
            ))
            .children(action_error("trust-error", slot.action_error.as_deref(), cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_trust_error(cx))), cx))
            .child(section("agents-trust-projects", tr("Approved projects", "Projets approuvés"), list_aside, true, group(rows, cx), cx))
            .child(section("agents-trust-add", tr("Approve project", "Approuver un projet"), None, false, group(add, cx), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(kind: DeclarationKind) -> Declaration {
        Declaration { kind, name: "n".into(), source: ".mcp.json".into(), sha256: "abc".into(), detail: String::new() }
    }

    #[test]
    fn textes_du_projet() {
        assert_eq!(skipped_line(&[]), None);
        let skipped = [
            SkippedDeclaration { source: "a.json".into(), reason: "illisible".into() },
            SkippedDeclaration { source: "b.md".into(), reason: "trop gros".into() },
        ];
        assert_eq!(skipped_line(&skipped).as_deref(), Some("Ignored and never loaded: a.json (illisible); b.md (trop gros)"));
        assert!(awaits_decision(TrustState::Undecided) && awaits_decision(TrustState::Changed));
        assert!(!awaits_decision(TrustState::Trusted) && !awaits_decision(TrustState::Nothing));
        let mut p = ProjectTrust {
            project: "C:\\p".into(),
            state: TrustState::Trusted,
            declarations: vec![decl(DeclarationKind::Skill)],
            skipped: vec![],
            trusted: vec![],
            decided_at_ms: None,
            present: true,
        };
        assert!(!declares_servers(&p));
        p.declarations.push(decl(DeclarationKind::Mcp));
        assert!(declares_servers(&p));
    }
}
