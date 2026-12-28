//! US36 · Le filtre « À traiter » du Board (T184) : demandes, échecs, résultats à relire et
//! tâches dues, sous les mêmes clés que la palette et les avis système. Reporter ne répond à
//! rien ; une décision bloquante reste listée. Les réglages des avis sont ceux du profil.
//!
//! Sélecteurs : `board-attention-toggle`, `board-attention-settings-toggle`,
//! `board-attention-list`, `("board-attention-item", n)`, `("board-attention-open", n)`,
//! `("board-attention-read", n)`, `board-attention-snooze-<n>-<k>`, `("board-attention-restore", n)`,
//! `board-attention-snoozed-title`, `board-attention-empty`,
//! `board-attention-notice`, `board-attention-error`, `board-attention-system`,
//! `board-attention-decisions`, `board-attention-reminders`, `board-attention-privacy-minimal`,
//! `board-attention-privacy-project`, `board-attention-permission`.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::attention::{AttentionItem, AttentionKind, AttentionStore, NotifyPermission, Privacy, activate_alert};
use inser_agents::derive::{repo_name, shown_project, shown_title};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, toggle_named};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

/// L'icône d'une nature d'élément.
pub fn kind_icon(kind: AttentionKind) -> Lucide {
    match kind {
        AttentionKind::Permission => Lucide::BadgeCheck,
        AttentionKind::Question => Lucide::MessageCircle,
        AttentionKind::Failure => Lucide::CircleAlert,
        AttentionKind::Review => Lucide::FileDiff,
        AttentionKind::Due => Lucide::CalendarClock,
        AttentionKind::Verify => Lucide::TriangleAlert,
    }
}

/// Le libellé du filtre et son compteur partagé.
pub fn toggle_label(count: usize) -> String {
    if count == 0 {
        tr("Needs attention", "À traiter").into()
    } else {
        tr_format!("Needs attention · {count}", "À traiter · {count}")
    }
}

/// Ce qu'une ligne dit au lecteur d'écran : nature, titre, projet, état (lu, reporté).
pub fn item_description(item: &AttentionItem) -> String {
    let mut parts = vec![item.kind().label().to_string()];
    if !item.source.project.trim().is_empty() {
        parts.push(shown_project(&repo_name(&item.source.project)));
    }
    if let Some(due) = &item.source.due {
        parts.push(tr_format!("due {}", "échéance {}", due.label()));
    }
    if let Some(snooze) = item.state.snooze.as_ref().filter(|_| item.snoozed) {
        parts.push(tr_format!("reminder at {}", "rappel à {}", snooze.until.label()));
    }
    if item.blocking() {
        parts.push(tr("blocks an agent", "bloque un agent").into());
    } else if item.read() {
        parts.push(tr("read", "lu").into());
    }
    parts.join(" · ")
}

/// Le titre montré dans l'application (le fil ou la tâche), jamais le texte de la demande.
pub fn item_title(item: &AttentionItem) -> String {
    if item.source.title.trim().is_empty() {
        item.kind().label().into()
    } else {
        shown_title(&item.source.title)
    }
}

/// Le panneau d'attention en tête du Board.
pub struct AttentionPanel {
    attention: Entity<AttentionStore>,
    settings_open: bool,
    message: Option<String>,
    _observe: Subscription,
}

impl AttentionPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let attention = AttentionStore::global(cx);
        let observe = cx.observe(&attention, |_, _, cx| cx.notify());
        Self {
            attention,
            settings_open: false,
            message: None,
            _observe: observe,
        }
    }

    /// Le filtre est actif : le Board montre cette liste à la place des colonnes.
    pub fn filtering(&self, cx: &App) -> bool {
        self.attention.read(cx).filter()
    }

    fn report(&mut self, outcome: Result<(), String>, cx: &mut Context<Self>) {
        self.message = outcome.err();
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let a = self.attention.read(cx);
        let (on, count) = (a.filter(), a.count());
        let store = self.attention.clone();
        let me = cx.entity();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(t.divider)
            .child(
                Button::new("board-attention-toggle")
                    .tone(if on { Tone::Raised } else { Tone::Ghost })
                    .icon(Lucide::CircleAlert)
                    .label(toggle_label(count))
                    .name(if on {
                        tr_format!(
                            "Needs attention, {count} · Show all columns",
                            "À traiter, {count} · Montrer toutes les colonnes"
                        )
                    } else {
                        tr_format!(
                            "Needs attention, {count} · Filter the Board",
                            "À traiter, {count} · Filtrer le Board"
                        )
                    })
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_filter(!s.filter(), cx))),
            )
            .when(on, |d| {
                d.child(
                    Button::new("board-attention-settings-toggle")
                        .tone(Tone::Ghost)
                        .icon(Lucide::SlidersHorizontal)
                        .label(tr("Notifications", "Avis"))
                        .name(tr(
                            "Notification settings for this profile",
                            "Réglages des avis de ce profil",
                        ))
                        .on_click(move |_, _, cx| {
                            me.update(cx, |p, cx| {
                                p.settings_open = !p.settings_open;
                                cx.notify();
                            })
                        }),
                )
            })
            .into_any_element()
    }

    fn line(id: &'static str, text: String, warn: bool, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id(id)
            .role(gpui_kit::Role::Status)
            .aria_label(text.clone())
            .px(px(12.0))
            .py(px(4.0))
            .text_role(typography::CAPTION_SM, cx)
            .text_color(if warn { t.diag_warning } else { t.fg_muted })
            .child(text)
            .into_any_element()
    }

    fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let a = self.attention.read(cx);
        let settings = a.settings();
        let permission = a.permission();
        let readonly = a.error().is_some() || a.profile().is_none();
        let set = |change: fn(&mut inser_agents::attention::AttentionSettings, bool)| {
            let profile = a.profile().map(str::to_string);
            let (store, me) = (self.attention.clone(), cx.entity());
            move |on: bool, _: &mut Window, cx: &mut App| {
                let outcome = store.update(cx, |s, cx| {
                    s.edit_profile_settings(profile.as_deref(), |v| change(v, on), cx)
                });
                me.update(cx, |p, cx| p.report(outcome, cx));
            }
        };
        let privacy = |value: Privacy| {
            let profile = a.profile().map(str::to_string);
            let (store, me) = (self.attention.clone(), cx.entity());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                let outcome = store.update(cx, |s, cx| {
                    s.edit_profile_settings(profile.as_deref(), |v| v.privacy = value, cx)
                });
                me.update(cx, |p, cx| p.report(outcome, cx));
            }
        };
        let row = |label: &'static str, control: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(label))
                .child(control)
        };
        let blocked = settings.system && permission != NotifyPermission::Checking && !permission.can_submit();
        div()
            .id("board-attention-settings")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Notification settings", "Réglages des avis"))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(8.0))
            .text_role(typography::CAPTION_SM, cx)
            .child(row(
                tr("System notifications", "Avis système"),
                toggle_named(
                    "board-attention-system",
                    tr("System notifications", "Avis système"),
                    settings.system,
                    readonly,
                    None,
                    set(|v, on| v.system = on),
                    cx,
                ),
            ))
            .child(row(
                tr("Approvals and questions", "Autorisations et questions"),
                toggle_named(
                    "board-attention-decisions",
                    tr(
                        "Notify approvals and questions",
                        "Aviser les autorisations et questions",
                    ),
                    settings.decisions,
                    readonly,
                    None,
                    set(|v, on| v.decisions = on),
                    cx,
                ),
            ))
            .child(row(
                tr("Due tasks and reminders", "Échéances et rappels"),
                toggle_named(
                    "board-attention-reminders",
                    tr("Notify due tasks and reminders", "Aviser les échéances et rappels"),
                    settings.reminders,
                    readonly,
                    None,
                    set(|v, on| v.reminders = on),
                    cx,
                ),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(tr("Notification shows", "L’avis montre"))
                    .child(
                        Button::new("board-attention-privacy-minimal")
                            .tone(if settings.privacy == Privacy::Minimal {
                                Tone::Raised
                            } else {
                                Tone::Ghost
                            })
                            .label(tr("Type only", "La nature seule"))
                            .name(tr(
                                "Notifications show the type only (default)",
                                "Les avis ne montrent que la nature (par défaut)",
                            ))
                            .disabled(readonly)
                            .on_click(privacy(Privacy::Minimal)),
                    )
                    .child(
                        Button::new("board-attention-privacy-project")
                            .tone(if settings.privacy == Privacy::Project {
                                Tone::Raised
                            } else {
                                Tone::Ghost
                            })
                            .label(tr("Type and project", "Nature et projet"))
                            .name(tr(
                                "Notifications show the type and project name, never an excerpt",
                                "Les avis montrent la nature et le projet, jamais d’extrait",
                            ))
                            .disabled(readonly)
                            .on_click(privacy(Privacy::Project)),
                    ),
            )
            .child(Self::line(
                "board-attention-permission",
                permission.label().to_string(),
                false,
                cx,
            ))
            .when(blocked, |d| {
                d.child(Self::line(
                    "board-attention-blocked",
                    tr(
                        "The system does not show Inser notifications. Reminders stay in Inser and on this Board.",
                        "Le système ne montre pas les avis d’Inser. Les rappels restent dans Inser et sur ce Board.",
                    )
                    .into(),
                    true,
                    cx,
                ))
            })
            .into_any_element()
    }

    fn item_row(&self, item: &AttentionItem, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = item.id.clone();
        let (store, me) = (self.attention.clone(), cx.entity());
        let title = item_title(item);
        let description = item_description(item);
        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.0));
        let open_key = key.clone();
        actions = actions.child(
            Button::new(("board-attention-open", n))
                .tone(Tone::Raised)
                .label(if item.blocking() {
                    tr("Open request", "Ouvrir la demande")
                } else {
                    tr("Open", "Ouvrir")
                })
                .name(tr_format!("Open {title}", "Ouvrir {title}"))
                .on_click(move |_, _, cx| {
                    activate_alert(&open_key, cx);
                }),
        );
        if !item.read() && !item.blocking() {
            let (store, me, key) = (store.clone(), me.clone(), key.clone());
            actions = actions.child(
                Button::new(("board-attention-read", n))
                    .tone(Tone::Ghost)
                    .label(tr("Mark read", "Marquer lu"))
                    .name(tr_format!(
                        "Mark {title} read (it stays to handle)",
                        "Marquer {title} comme lu (reste à traiter)"
                    ))
                    .on_click(move |_, _, cx| {
                        let outcome = store.update(cx, |s, cx| s.mark_read(&key, cx));
                        me.update(cx, |p, cx| p.report(outcome, cx));
                    }),
            );
        }
        if item.snoozed {
            let (store, me, key) = (store.clone(), me.clone(), key.clone());
            actions = actions.child(
                Button::new(("board-attention-restore", n))
                    .tone(Tone::Ghost)
                    .label(tr("Restore now", "Rétablir maintenant"))
                    .on_click(move |_, _, cx| {
                        let outcome = store.update(cx, |s, cx| s.unsnooze(&key, cx));
                        me.update(cx, |p, cx| p.report(outcome, cx));
                    }),
            );
        } else {
            for (k, preset) in self.attention.read(cx).snooze_presets().into_iter().enumerate() {
                let (store, me, key) = (store.clone(), me.clone(), key.clone());
                let name = if item.blocking() {
                    tr_format!(
                        "Remind me {} (the request stays visible and unanswered)",
                        "Me le rappeler : {} (la demande reste visible, sans réponse)",
                        preset.label
                    )
                } else {
                    tr_format!("Snooze until {}", "Reporter : {}", preset.label)
                };
                actions = actions.child(
                    Button::new(SharedString::from(format!("board-attention-snooze-{n}-{k}")))
                        .tone(Tone::Ghost)
                        .label(preset.label.clone())
                        .name(name)
                        .on_click(move |_, _, cx| {
                            let outcome = store.update(cx, |s, cx| s.snooze(&key, preset.until.clone(), cx));
                            me.update(cx, |p, cx| p.report(outcome, cx));
                        }),
                );
            }
        }
        let urgent = item.blocking();
        div()
            .id(("board-attention-item", n))
            .role(gpui_kit::Role::Group)
            .aria_label(format!("{} · {title}", item.kind().label()))
            .aria_description(description)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if urgent { t.card_alert_line } else { t.card_line })
            .bg(if urgent { t.card_alert } else { t.card })
            .px(px(12.0))
            .py(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if urgent { t.diag_warning } else { t.fg_muted })
                            .child(Icon::new(kind_icon(item.kind())).with_size(px(14.0))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(typography::scaled(typography::size::CONTROL, cx))
                            .font_weight(if item.read() {
                                FontWeight::NORMAL
                            } else {
                                FontWeight::SEMIBOLD
                            })
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_role(typography::CAPTION_SM, cx)
                            .text_color(t.fg_muted)
                            .child(item.kind().label()),
                    ),
            )
            .child(
                div()
                    .text_role(typography::CAPTION_SM, cx)
                    .text_color(t.fg_muted)
                    .truncate()
                    .child(item_description(item)),
            )
            .child(actions)
            .into_any_element()
    }
}

impl Render for AttentionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(cx);
        let a = self.attention.read(cx);
        if !a.filter() {
            return div().flex().flex_col().flex_none().child(header);
        }
        let notice = a.notice().map(str::to_string);
        let error = a.error().map(str::to_string);
        let active: Vec<AttentionItem> = a.active().cloned().collect();
        let snoozed: Vec<AttentionItem> = a.snoozed().cloned().collect();
        let settings = self.settings_open.then(|| self.settings(cx));
        let mut list = div()
            .id("board-attention-list")
            .role(gpui_kit::Role::List)
            .aria_label(tr("Needs attention", "À traiter"))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(8.0))
            .p(px(12.0));
        if active.is_empty() {
            list = list.child(Self::line(
                "board-attention-empty",
                tr("Nothing needs your attention.", "Rien n’attend ton attention.").into(),
                false,
                cx,
            ));
        }
        for (n, item) in active.iter().enumerate() {
            list = list.child(self.item_row(item, n, cx));
        }
        if !snoozed.is_empty() {
            list = list.child(
                div()
                    .id("board-attention-snoozed-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("Snoozed", "Reportés"))
                    .pt(px(6.0))
                    .text_role(typography::CAPTION_SM, cx)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr_format!("Snoozed · {}", "Reportés · {}", snoozed.len())),
            );
            for (k, item) in snoozed.iter().enumerate() {
                list = list.child(self.item_row(item, active.len() + k, cx));
            }
        }
        let message = self.message.clone();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(header)
            .when_some(settings, |d, s| d.child(s))
            .when_some(notice, |d, text| {
                d.child(Self::line("board-attention-notice", text, true, cx))
            })
            .when_some(error, |d, text| {
                d.child(Self::line("board-attention-error", text, true, cx))
            })
            .when_some(message, |d, text| {
                d.child(Self::line("board-attention-message", text, true, cx))
            })
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::attention::{AttentionKey, EntryState, LOCAL_HOST, Snooze, Source};
    use inser_agents::backlog::Due;
    use inser_agents::zone::FixedZone;
    use inser_core::i18n::{Language, with_language};

    fn item(kind: AttentionKind, read: bool, snoozed: bool) -> AttentionItem {
        let key = AttentionKey {
            profile: "kernel-synth".into(),
            host: LOCAL_HOST.into(),
            kind,
            thread: "desk-a".into(),
            request: "card-1".into(),
            revision: "1".into(),
        };
        let snooze = snoozed.then(|| Snooze {
            until: Due::at(1_797_400_000_000, &FixedZone(60)),
            set_ms: 0,
        });
        AttentionItem {
            id: key.encode(),
            source: Source {
                key,
                session: Some("desk-a".into()),
                task: None,
                project: "/synth/app".into(),
                title: "Corriger le filtre".into(),
                due: None,
            },
            state: EntryState {
                read_ms: read.then_some(1),
                snooze,
                ..EntryState::default()
            },
            snoozed,
        }
    }

    #[test]
    fn attention_libelles_du_filtre_et_des_lignes_en_anglais_et_en_francais() {
        assert_eq!(toggle_label(0), "Needs attention");
        assert_eq!(toggle_label(3), "Needs attention · 3");
        let urgent = item(AttentionKind::Permission, false, true);
        assert_eq!(
            item_description(&urgent),
            "Approval · app · reminder at Wed, Dec 16 06:46 UTC+01:00 · blocks an agent"
        );
        assert_eq!(
            item_description(&item(AttentionKind::Review, true, false)),
            "To review · app · read"
        );
        with_language(Language::French, || {
            assert_eq!(toggle_label(2), "À traiter · 2");
            assert_eq!(
                item_description(&item(AttentionKind::Failure, false, false)),
                "Échec · app"
            );
        });
        assert_eq!(item_title(&urgent), "Corriger le filtre");
    }

    /// Le Board rendu sur doubles : filtre et compteur, report par clic, lien profond vers la
    /// demande courante, sans réponse. Ce n'est pas une recette visuelle (captures : coordinateur).
    #[gpui_kit::test]
    fn attention_board_filtre_report_et_lien_profond_rendus(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, size};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{Card, HarnessClient, RequestKind, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{AgentsStore, HarnessLink, View};
        use std::rc::Rc;

        const T0: i64 = 1_797_400_000_000;
        const A: &str = "desk-1795940000000-aaaaaa";
        let mock = MockHarness::new(MockOptions::instant());
        let (window, store, attention) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store =
                cx.new(|_| {
                    let mut s = AgentsStore::empty();
                    s.connected = true;
                    s.link = HarnessLink::Ready;
                    s.view = View::Board;
                    s.tasks.insert(A.into(), serde_json::from_value(serde_json::json!({
                    "taskId": A, "repo": "/synth/app", "engine": "claude", "instance": "claude", "state": "running"
                })).unwrap());
                    s.cards.insert(
                        "card-1".into(),
                        Card {
                            root: None,
                            id: "card-1".into(),
                            task_id: A.into(),
                            turn: 1,
                            kind: RequestKind::Tool,
                            name: "run_code".into(),
                            summary: "rm secret.txt".into(),
                            input: serde_json::json!({}),
                            groupable: true,
                            taint: None,
                            secret_request: None,
                        },
                    );
                    s
                });
            AgentsStore::set_global(cx, store.clone());
            let attention = AttentionStore::global(cx);
            attention.update(cx, |a, cx| {
                a.set_zone(Rc::new(inser_agents::zone::FixedZone(60)));
                a.set_clock(Rc::new(|| T0), cx);
            });
            let id = store
                .update(cx, |s, cx| s.add_backlog_task("/synth/app", "Préparer la démo", "", cx))
                .expect("tâche");
            store
                .update(cx, |s, cx| {
                    s.set_backlog_due(&id, Some(Due::at(T0 - 3_600_000, &FixedZone(60))), cx)
                })
                .expect("échéance");
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(1000.0), px(700.0)),
                })),
                ..Default::default()
            };
            let (window, _) =
                gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::board::Board::new(w, cx))).unwrap();
            (window, store, attention)
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("board-attention-toggle").label(),
                Some("Needs attention, 2 · Filter the Board")
            );
            assert!(
                w.try_find("board-attention-list").is_none(),
                "sans filtre, le Board garde ses colonnes"
            );
            w.click("board-attention-toggle", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(
            attention.read_with(cx, |a, _| a.filter()),
            "le clic active le filtre partagé"
        );
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(
                w.try_find("board-attention-settings-toggle").is_some(),
                "le filtre montre ses réglages"
            );
            assert!(w.try_find("board-attention-empty").is_none());
            // La décision bloquante d'abord, puis l'échéance ; chaque ligne nomme ce qu'elle ouvre.
            assert_eq!(
                w.find(("board-attention-open", 0usize)).label(),
                Some("Open desk-1795940000000-aaaaaa")
            );
            assert_eq!(
                w.find(("board-attention-open", 1usize)).label(),
                Some("Open Préparer la démo")
            );
            assert!(
                w.try_find(("board-attention-read", 0usize)).is_none(),
                "une demande bloquante ne se marque pas lue"
            );
            // Reporter l'échéance (premier report proposé) : elle passe dans « Reportés ».
            w.click("board-attention-snooze-1-0", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(attention.read_with(cx, |a, _| a.count()), 1);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("board-attention-toggle").label(),
                Some("Needs attention, 1 · Show all columns")
            );
            assert!(
                w.try_find(("board-attention-restore", 1usize)).is_some(),
                "l'échéance passe dans « Reportés »"
            );
            assert!(w.try_find("board-attention-snooze-1-0").is_none());
            // La demande reste visible ; l'ouvrir montre le fil sans y répondre.
            w.click(("board-attention-open", 0usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(store.read_with(cx, |s, _| (s.view, s.cards.len())), (View::Sessions, 1));
        assert!(mock.calls_to("harness_answer").is_empty());
    }
}
