//! Page « Règles de l'organisation » (DEV-INS-312) : ce qu'un administrateur impose sur cette machine,
//! ce que le moteur en applique, et son journal d'audit. Rien ne se règle ici. Elle s'ouvre sans
//! moteur : c'est d'elle qu'on comprend pourquoi il n'y en a pas.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px};
use inser_agents::harness::{AuditNoteDetail, AuditNoteEvent, PolicyState, PolicyView};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::settings::policy::{audit_line, audit_state, changed, ignored, log_line, managed_by, rule_lines};
use inser_agents::store::{AgentsStore, HarnessLink, Standing};
use inser_agents_ui::widgets::settings_ui::{Button, Confirm, Tone, failed, group, page_head, pending, row, section, selectable};
use inser_core::i18n::tr;
use inser_core::policy::unreadable;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::flags::Restart;
use super::providers::{refresh_button, said};

pub struct PolicyPage {
    store: Entity<AgentsStore>,
    /// Le redémarrage attend une confirmation : il arrête les sessions en cours.
    asking: bool,
    restarting: bool,
    exporting: bool,
    /// Ce qu'a donné le dernier export ; la seconde valeur : il a échoué.
    exported: Option<(String, bool)>,
    _subscription: Subscription,
}

impl PolicyPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let subscription = cx.observe(&store, |this: &mut Self, _, cx| {
            this.first_audit(cx);
            cx.notify();
        });
        let mut page = Self { store, asking: false, restarting: false, exporting: false, exported: None, _subscription: subscription };
        page.reload(cx);
        page
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| {
            s.load_policy(true, cx).detach();
            s.load_audit(false, cx).detach();
        });
    }

    /// Le moteur s'est connecté page ouverte : son journal n'est pas encore lu.
    fn first_audit(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let log = &s.policy.log;
        if s.audit_offered() && s.connected && log.lines.is_empty() && log.error.is_none() && !log.loading && !log.read {
            self.store.update(cx, |s, cx| s.load_audit(false, cx).detach());
        }
    }

    fn restart_kind(&self, cx: &App) -> Restart {
        Restart::for_link(self.store.read(cx), AgentsStore::is_real_harness(cx) && cx.try_global::<inser_ui::core::CoreHandle>().is_some())
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.asking = false;
        if self.restarting || self.restart_kind(cx) != Restart::Bound {
            return cx.notify();
        }
        self.restarting = true;
        let task = self.store.update(cx, |s, cx| s.restart_harness(cx));
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.restarting = false;
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Demande où écrire, puis lit tout le journal. Un fichier existant n'est remplacé qu'après
    /// l'accord du sélecteur du système.
    fn export(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        (self.exporting, self.exported) = (true, None);
        let home = std::env::home_dir().unwrap_or_default();
        let folder = Some(home.join("Documents")).filter(|d| d.is_dir()).unwrap_or(home);
        let chosen = cx.prompt_for_new_path(&folder, Some("audit-orcharness.jsonl"));
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = 'export: { match chosen.await {
                Ok(Ok(Some(path))) => {
                    let text = store.update(cx, |s, cx| s.export_audit(cx)).await;
                    match text {
                        Ok(text) => {
                            let lines = text.lines().count().saturating_sub(1);
                            let detail = AuditNoteDetail { lines: Some(lines as u64), version: None };
                            let note = store.update(cx, |s, cx| s.note_action(AuditNoteEvent::LogExported, detail, cx));
                            if let Some(note) = note && let Err(reason) = note.await {
                                break 'export Some((reason, true));
                            }
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let written = cx.background_spawn(async move { write_private(&path, &text) }).await;
                            Some(match written {
                                Ok(()) => (tr_format!("{lines} entries exported to {name}.", "{lines} lignes exportées dans {name}."), false),
                                Err(e) => (tr_format!("Could not write the file: {e}", "Le fichier ne s’écrit pas : {e}"), true),
                            })
                        }
                        Err(e) => Some((e, true)),
                    }
                }
                Ok(Err(e)) => Some((tr_format!("Could not choose a location: {e}", "Aucun emplacement n’a pu être choisi : {e}"), true)),
                Ok(Ok(None)) | Err(_) => None,
            } };
            let _ = this.update(cx, |this, cx| {
                (this.exporting, this.exported) = (false, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn line(id: &str, text: String, muted: bool, cx: &App) -> AnyElement {
        let t = cx.tokens();
        row().child(said(id.to_string(), text, if muted { t.fg_muted } else { t.fg }, cx)).into_any_element()
    }

    /// Une ligne « nom, valeur ».
    fn pair(id: String, name: &str, value: String, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let spoken = tr_format!("{name}: {value}", "{name} : {value}");
        row()
            .when(value.lines().count() > 1, |d| d.items_start())
            .child(div().w(px(180.0)).flex_none().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(name.to_string()))
            .child(
                div()
                    .id(gpui_kit::SharedString::from(id))
                    .role(gpui_kit::Role::Label)
                    .aria_label(spoken)
                    .flex_1()
                    .min_w_0()
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg)
                    .children(value.lines().map(|line| div().child(line.to_string())).collect::<Vec<_>>())
                    .test_support(),
            )
            .into_any_element()
    }

    fn standing_rows(&self, standing: &Standing, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        match standing {
            Standing::Ignored => rows.push(
                row()
                    .child(div().flex_1().min_w_0().child(said("policy-ignored", ignored(), cx.tokens().diag_error, cx)))
                    .child(Button::new("policy-update").label("Application").on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
                    })))
                    .into_any_element(),
            ),
            Standing::Unreadable(key) => rows.push(row().child(said("policy-invalid", unreadable(key), cx.tokens().diag_error, cx)).into_any_element()),
            Standing::Changed => {
                let kind = self.restart_kind(cx);
                rows.push(
                    row()
                        .child(div().flex_1().min_w_0().child(said("policy-changed", changed(), cx.tokens().diag_error, cx)))
                        .child(
                            Button::new("policy-restart")
                                .label(if self.restarting { tr("Restarting…", "Redémarrage…") } else { tr("Restart the engine", "Redémarrer le moteur") })
                                .disabled(self.restarting)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.asking = true;
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
                if self.asking {
                    rows.push(match kind {
                        Restart::Bound => Confirm::new("policy-restart-ask", kind.guidance(), tr("Restart", "Redémarrer"))
                            .on_cancel({
                                let page = cx.entity().downgrade();
                                move |_, cx| {
                                    let _ = page.update(cx, |this, cx| {
                                        this.asking = false;
                                        cx.notify();
                                    });
                                }
                            })
                            .on_confirm(cx.listener(|this, _, _, cx| this.restart(cx)))
                            .into_any_element(),
                        _ => Self::line("policy-restart-guidance", kind.guidance().into(), true, cx),
                    });
                }
            }
            Standing::Free | Standing::Applied { .. } => {}
        }
        rows
    }

    fn rules(&self, view: &PolicyView, cx: &App) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(organization) = &view.organization {
            rows.push(Self::line("policy-managed", managed_by(organization), false, cx));
        }
        if let Some(rules) = &view.rules {
            let lines = rule_lines(rules);
            if lines.is_empty() {
                rows.push(Self::line("policy-empty", tr("Nothing is locked: every choice stays yours.", "Rien n’est verrouillé : chaque choix reste le tien.").into(), true, cx));
            }
            rows.extend(lines.into_iter().enumerate().map(|(i, (name, value))| Self::pair(format!("policy-rule-{i}"), name, value, cx)));
        }
        if let Some(problem) = &view.problem {
            rows.push(Self::pair("policy-problem".into(), &problem.key, problem.reason.clone(), cx));
        }
        if let Some(digest) = &view.digest {
            let t = *cx.tokens();
            rows.push(
                row()
                    .child(div().w(px(180.0)).flex_none().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("File digest", "Empreinte du fichier")))
                    .child(div().flex_1().min_w_0().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(selectable("policy-digest", digest, cx)))
                    .into_any_element(),
            );
        }
        rows
    }

    fn audit_rows(&self, view: Option<&PolicyView>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let kept = view.and_then(|v| Some((v.organization.clone()?, v.rules.as_ref()?.audit?.retention_days)));
        match kept {
            Some((organization, days)) => rows.push(Self::line("policy-audit-kept", audit_line(&organization, days), false, cx)),
            None => rows.push(Self::line("policy-audit-off", tr("No action is recorded on this computer.", "Aucune action n’est enregistrée sur cet ordinateur.").into(), true, cx)),
        }
        if let Some((text, wrong)) = view.and_then(|v| v.audit.as_ref()).map(audit_state) {
            let t = *cx.tokens();
            rows.push(row().child(said("policy-audit-state", text, if wrong { t.diag_error } else { t.fg_muted }, cx)).into_any_element());
        }
        let s = self.store.read(cx);
        let (lines, more, loading) = (s.policy.log.lines.iter().map(|line| (line.seq, log_line(line))).collect::<Vec<_>>(), s.policy.log.has_more, s.policy.log.loading);
        if let Some(error) = s.policy.log.error.clone() {
            rows.push(failed("policy-audit-retry", tr("Could not read the audit log", "Journal d’audit illisible"), &error, cx.listener(|this, _, _, cx| {
                this.store.update(cx, |s, cx| s.load_audit(false, cx)).detach();
            }), cx));
        }
        rows.extend(lines.iter().map(|(seq, line)| Self::line(&format!("policy-audit-{seq}"), line.clone(), true, cx)));
        if more {
            rows.push(row().child(Button::new("policy-audit-more").label(tr("Show earlier entries", "Voir les lignes précédentes")).disabled(loading).on_click(cx.listener(|this, _, _, cx| {
                this.store.update(cx, |s, cx| s.load_audit(true, cx)).detach();
            }))).into_any_element());
        }
        if !lines.is_empty() {
            let t = *cx.tokens();
            let promise = tr(
                "Each entry carries the digest of the one before it. Compare two exports to see a removed entry: before the first one, nothing can prove it.",
                "Chaque ligne porte l’empreinte de la précédente. Compare deux exports pour voir une ligne retirée : avant le premier, rien ne peut le prouver.",
            );
            rows.push(
                row()
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.0))
                        .child(said("policy-audit-promise", promise, t.fg_muted, cx))
                        .when_some(self.exported.clone(), |d, (text, wrong)| d.child(said("policy-audit-exported", text, if wrong { t.diag_error } else { t.fg }, cx))))
                    .child(Button::new("policy-audit-export").tone(Tone::Default)
                        .label(if self.exporting { tr("Exporting…", "Export…") } else { tr("Export…", "Exporter…") })
                        .disabled(self.exporting)
                        .on_click(cx.listener(Self::export)))
                    .into_any_element(),
            );
        }
        rows
    }
}

/// Le journal nomme les projets et les sessions : le fichier n'est lisible que par son propriétaire. Il est
/// écrit à côté puis mis en place d'un coup : un export précédent reste entier si l'écriture échoue.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?.to_string_lossy();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let beside = path.with_file_name(format!(".{name}.{}-{now}.part", std::process::id()));
    let written = write_new(&beside, text).and_then(|()| std::fs::rename(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

fn write_new(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

impl Render for PolicyPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let (standing, view) = (s.policy_standing(), s.shown_policy().cloned());
        let (loading, error, audit, elsewhere) = (s.policy.loading, s.policy.error.clone(), s.connected && s.audit_offered(), s.bash_paths_remote());
        let offline = s.link != HarnessLink::Ready;
        let mut rows = self.standing_rows(&standing, cx);
        if let Some(e) = &error {
            rows.push(failed("policy-retry", tr("Could not read the rules", "Règles illisibles"), e, cx.listener(|this, _, _, cx| this.reload(cx)), cx));
        }
        match &view {
            Some(v) if v.state == PolicyState::None && standing == Standing::Free => rows.push(Self::line("policy-none", if elsewhere {
                tr("No rules on the engine’s computer.", "Aucune règle sur l’ordinateur du moteur.")
            } else {
                tr("No rules on this computer.", "Aucune règle sur cet ordinateur.")
            }.into(), true, cx)),
            Some(v) => rows.extend(self.rules(v, cx)),
            None if error.is_none() => rows.push(pending(if offline {
                tr("Connect an engine to read its rules.", "Connecte un moteur pour lire ses règles.")
            } else {
                tr("Reading the rules…", "Lecture des règles…")
            }, cx)),
            None => {}
        }
        let refresh = refresh_button("policy-refresh", tr("Read again", "Relire"), loading, loading, cx.listener(|this, _, _, cx| this.reload(cx)), cx);
        div()
            .child(page_head(
                tr("Organization rules", "Règles de l’organisation"),
                tr(
                    "Your administrator puts them in a file on this computer. The engine applies them to every turn, and nothing here can change them. Your own choices are kept and come back when a rule is removed.",
                    "Ton administrateur les pose dans un fichier de cet ordinateur. Le moteur les applique à chaque tour, et rien ici ne peut les changer. Tes choix sont gardés et reviennent quand une règle est retirée.",
                ),
                Some(refresh),
                cx,
            ))
            .child(section("agents-policy-rules", tr("Rules", "Règles"), None, true, group(rows, cx), cx))
            .when(audit, |d| {
                let rows = self.audit_rows(view.as_ref(), cx);
                d.child(section("agents-policy-audit", tr("Audit log", "Journal d’audit"), None, false, group(rows, cx), cx))
            })
    }
}

#[cfg(test)]
#[path = "policy/tests.rs"]
mod tests;
