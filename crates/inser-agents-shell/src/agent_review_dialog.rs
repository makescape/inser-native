//! « Faire relire… » (US101, DEV-INS-308) : une PR relue par un agent hors ligne, puis par un second
//! qui tente de réfuter.
//!
//! Avant : le commit, les deux agents, ce que ça coûte. Pendant : l'étape, la durée, « Arrêter » ;
//! fermer la fenêtre n'arrête rien. Après : les remarques une à une, avec les lignes lues dans Git.
//! Rien ne part vers GitHub d'ici : « Ajouter à ma revue » pose une note dans le brouillon public, que
//! la revue montre et fait accorder. Les textes de l'agent s'affichent en brut, sans lien actif.

use std::time::Duration;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::review::agent_review::{AgentReviews, AgentReviewsEvent, Choice, Offer, Reader, Remark, Review, Stage};
use inser_agents::review::pr_review::{PublicReviews, draft_key, trusted_profile};
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{ToastAction, ToastOptions, Tone as ToastTone, toast};
use inser_agents_ui::widgets::modal_focus::ModalFocus;
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone, toggle_named};
use inser_core::session_panel::forge::{self, tr};
use inser_core::session_panel::pr_agent_review::{Severity, Side, Standing, Verdict, note_body};
use inser_core::session_panel::pr_ci::PrSize;
use inser_core::session_panel::pr_link::PrSnapshot;
use inser_core::session_panel::pr_review::NoteAnchor;
use inser_core::forge_format as tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_title};
use inser_ui::typography::{self, Typography as _};

pub(crate) fn entry_label() -> &'static str {
    tr("Have it reviewed…", "Faire relire…")
}

pub struct AgentReviewDialog {
    main: String,
    pr: PrSnapshot,
    reviews: Entity<AgentReviews>,
    reader: usize,
    /// Remplacer une relecture finie : l'écran de départ revient.
    again: bool,
    /// Remarques repliées et écartées, montrées sur demande.
    more: bool,
    note: Option<(String, bool)>,
    /// Ce que l'agent aura à lire, dit par GitHub.
    size: Option<PrSize>,
    keys: ModalFocus,
    _tick: Task<()>,
    _read: Task<()>,
    _follow: Task<()>,
    _reviews: [Subscription; 2],
    _store: Option<Subscription>,
}

fn elapsed(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s < 60 { tr_format!("{s} s", "{s} s") } else { tr_format!("{} min {:02} s", "{} min {:02} s", s / 60, s % 60) }
}

/// La remarque telle que la lit l'agent du fil : une donnée citée, jamais un ordre.
fn quoted_for_thread(review: &Review, remark: &Remark) -> String {
    let f = &remark.checked.finding;
    let mut out = tr_format!(
        "[Agent remark · {} · {}:{} · to verify, no permission granted]\n",
        "[Remarque d'un agent · {} · {}:{} · à vérifier, aucune permission accordée]\n",
        review.pr.label(), f.path, f.start
    );
    for line in format!("{}\n{}", f.title, f.scenario).lines() {
        out.push_str("> ");
        out.push_str(&inser_agents::harness::escape_invisible(line));
        out.push('\n');
    }
    out
}

/// Les lignes de la remarque au commit relu, sur GitHub : elles y restent même si la PR change.
fn lines_url(review: &Review, remark: &Remark) -> Option<String> {
    let f = &remark.checked.finding;
    let commit = if f.side == Side::Before { review.base.as_ref()? } else { &review.head };
    let path = f.path.split('/').map(|part| urlencoding(part)).collect::<Vec<_>>().join("/");
    let pr = &review.pr;
    let (place, end) = if pr.kind() == forge::ForgeKind::GitHub { ("blob", "L") } else { ("-/blob", "") };
    (!remark.checked.lines.is_empty()).then(|| format!("https://{}/{}/{}/{place}/{commit}/{path}#L{}-{end}{}", pr.host, pr.owner, pr.repo, f.start, f.end))
}

fn urlencoding(part: &str) -> String {
    part.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Annonce la fin d'une relecture dont la fenêtre n'est pas ouverte.
pub(crate) fn announce(cx: &mut App) -> Subscription {
    let reviews = AgentReviews::global(cx);
    cx.subscribe(&reviews, |_, event, cx| {
        let AgentReviewsEvent::Finished(review) = event else { return };
        let shown = matches!(&crate::dialogs::Dialogs::global(cx).read(cx).open, Some(crate::dialogs::Dialog::AgentReview { pr, .. }) if pr.pr.same(&review.pr));
        let label = review.pr.label();
        let (text, tone) = match review.stage {
            Stage::Ready => match review.shown().count() {
                0 => (tr_format!("Agent review of {label}: no confirmed problem", "Relecture de {label} : aucun défaut confirmé"), ToastTone::Success),
                1 => (tr_format!("Agent review of {label}: 1 remark", "Relecture de {label} : 1 remarque"), ToastTone::Info),
                n => (tr_format!("Agent review of {label}: {n} remarks", "Relecture de {label} : {n} remarques"), ToastTone::Info),
            },
            Stage::Failed => (tr_format!("Agent review of {label} failed", "La relecture de {label} a échoué"), ToastTone::Warning),
            // Arrêtée par l'utilisateur : iel le sait.
            _ => return,
        };
        let Some(pr) = review.pull.clone().filter(|_| !shown) else { return };
        let dialog = crate::dialogs::Dialog::AgentReview { main: review.main.clone(), pr: Box::new(pr) };
        let action = ToastAction::new(tr("Show", "Voir"), move |cx| crate::dialogs::show_dialog(dialog.clone(), cx));
        toast(cx, text, tone, ToastOptions { action: Some(action), duration: Some(15_000) });
    })
}

impl AgentReviewDialog {
    pub fn new(main: String, pr: PrSnapshot, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reviews = AgentReviews::global(cx);
        let observe = cx.observe(&reviews, |_, _, cx| cx.notify());
        // À la fin, la PR a pu recevoir un commit : ses remarques se placent alors sur la tête actuelle.
        let finished = cx.subscribe(&reviews, |d: &mut Self, _, event, cx| {
            if matches!(event, AgentReviewsEvent::Finished(review) if review.pr.same(&d.pr.pr)) {
                d.read(cx);
            }
        });
        // Les modèles arrivent après l'ouverture, ou avec la connexion.
        let store = AgentsStore::try_global(cx).map(|store| cx.observe(&store, |_, _, cx| {
            AgentReviews::read_models(cx);
            cx.notify();
        }));
        AgentReviews::read_models(cx);
        // La durée avance sans évènement.
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let alive = this.update(cx, |d: &mut Self, cx| if d.review(cx).is_some_and(|r| r.stage.active()) { cx.notify() });
            if alive.is_err() {
                return;
            }
        });
        let mut dialog = Self {
            main, pr, reviews, reader: 0, again: false, more: false, note: None, size: None, keys: ModalFocus::new(window, cx), _tick: tick,
            _read: Task::ready(()), _follow: Task::ready(()), _reviews: [observe, finished], _store: store,
        };
        dialog.read(cx);
        dialog
    }

    /// Relit la PR et sa taille. Un échec laisse ce qui était connu.
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(forge) = self.reviews.read(cx).forge() else { return };
        let (pull, size) = (forge.pull(&self.pr.pr, cx), forge.size(&self.pr, cx));
        self._read = cx.spawn(async move |this, cx| {
            let (pull, size) = futures::join!(pull, size);
            let _ = this.update(cx, |d, cx| {
                if let Ok(pull) = pull {
                    d.pr = pull;
                }
                d.size = size.or(d.size);
                cx.notify();
            });
        });
    }

    fn project(&self, cx: &App) -> Option<String> {
        let repo = AgentsStore::try_global(cx)?.read(cx).tasks.get(&self.main)?.repo.clone();
        Some(inser_agents::derive::session_project(repo))
    }

    fn automate(&mut self, on: bool, cx: &mut Context<Self>) {
        let (profile, reviewer) = (Self::profile(cx), self.chosen(&AgentReviews::offer(cx)).map(|(reader, _)| reader.engine));
        let Some(project) = self.project(cx) else { return };
        self.note = self.reviews.update(cx, |r, cx| r.set_rule_from(&profile, &project, reviewer, on, Some(&self.pr), cx)).err().map(|why| (why, true));
        cx.notify();
    }

    fn profile(cx: &App) -> String {
        AgentsStore::try_global(cx).map(|s| s.read(cx).draft_profile()).unwrap_or_default()
    }

    fn review(&self, cx: &mut Context<Self>) -> Option<Review> {
        let (profile, pr) = (Self::profile(cx), self.pr.pr.clone());
        self.reviews.update(cx, |r, _| r.latest(&profile, &pr))
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        crate::dialogs::Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            self.close(cx);
        }
    }

    fn chosen(&self, offer: &Offer) -> Option<(Reader, Reader)> {
        let first = offer.readers.get(self.reader).or(offer.readers.first())?.clone();
        let second = AgentReviews::second(&offer.readers, &first.engine)?;
        Some((first, second))
    }

    /// `readers` : ceux que l'écran montrait au moment du clic. Un catalogue arrivé depuis en nommerait d'autres.
    fn launch(&mut self, (reader, checker): (Reader, Reader), cx: &mut Context<Self>) {
        let repo = AgentsStore::global(cx).read(cx).tasks.get(&self.main).map(|t| t.repo.clone());
        let begun = match repo {
            Some(repo) => self.reviews.update(cx, |r, cx| r.begin(&self.main, &repo, &self.pr, reader, checker, cx)),
            None => Err(tr("The session of this PR no longer exists.", "La session de cette PR n'existe plus.").to_string()),
        };
        self.again = begun.is_err();
        self.note = begun.err().map(|why| (why, true));
        cx.notify();
    }

    fn stop(&mut self, id: &str, cx: &mut Context<Self>) {
        self.reviews.update(cx, |r, cx| r.stop(id, cx));
    }

    /// Déjà dans le message en préparation, ou dans le brouillon de revue : ne pas l'y remettre. Lu
    /// là-bas, car un message part et un brouillon de revue ne survit pas à la fermeture d'Inser.
    fn placed(&self, review: &Review, index: usize, remark: &Remark, cx: &mut Context<Self>) -> (bool, bool) {
        let text = quoted_for_thread(review, remark);
        let in_message = DraftsStore::global(cx).read(cx).draft(&self.main).text.contains(text.trim_end());
        // La sienne d'abord : si la PR a bougé, elle n'est pas aux lignes de la remarque. Sinon la même
        // remarque d'une autre relecture, au même texte et à la même place : deux défauts semblables ailleurs
        // restent deux remarques.
        let (key, body) = (draft_key(&self.pr.pr, &self.pr.account), note_body(&remark.checked.finding, &review.reviewer.name));
        let (own, anchor) = (self.reviews.read(cx).note(&review.id, index).map(str::to_string), remark.checked.anchor());
        let in_review = AgentsStore::try_global(cx).and_then(|s| trusted_profile(s.read(cx), cx)).is_some_and(|profile| {
            PublicReviews::try_global(cx).is_some_and(|r| {
                let draft = r.read(cx).profile(&profile).and_then(|p| p.desk.draft(&key));
                draft.is_some_and(|d| d.notes.iter().any(|n| own.as_ref() == Some(&n.id) || (n.body == body && n.anchor == anchor)))
            })
        });
        (in_message, in_review)
    }

    fn mark(&mut self, id: &str, index: usize, choice: Option<Choice>, cx: &mut Context<Self>) {
        self.note = None;
        let profile = Self::profile(cx);
        if let Err(why) = self.reviews.update(cx, |r, cx| r.choose(&profile, id, index, choice, cx)) {
            self.note = Some((why, true));
        }
        cx.notify();
    }

    fn to_thread(&mut self, review: &Review, index: usize, cx: &mut Context<Self>) {
        let Some(remark) = review.remarks.get(index) else { return };
        let text = quoted_for_thread(review, remark);
        let main = self.main.clone();
        DraftsStore::global(cx).update(cx, |d, cx| {
            let mut draft = d.draft(&main);
            let before = draft.text.trim_end();
            draft.text = if before.is_empty() { text } else { format!("{before}\n\n{text}") };
            d.set_draft(&main, draft, cx);
        });
        self.mark(&review.id, index, Some(Choice::Corrected), cx);
        self.note = Some((tr("Added to the message being written. Nothing was sent.", "Ajoutée au message en préparation. Rien n'est envoyé.").into(), false));
    }

    fn to_review(&mut self, review: &Review, index: usize, cx: &mut Context<Self>) {
        let Some(remark) = review.remarks.get(index) else { return };
        let store = AgentsStore::global(cx);
        let Some(profile) = trusted_profile(store.read(cx), cx) else {
            self.note = Some((tr("Connect the harness to prepare a public review.", "Connecte le harness pour préparer une revue publique.").into(), true));
            return cx.notify();
        };
        if review.head == self.pr.head_sha.to_ascii_lowercase() {
            let anchor = remark.checked.anchor();
            return self.place(review, index, &profile, anchor, cx);
        }
        // La PR a bougé : ses lignes sont recherchées à la tête actuelle avant d'y poser quoi que ce soit.
        let found = self.reviews.read(cx).follow(&profile, review, index, &self.pr.head_sha, cx);
        self.note = Some((tr("Looking for these lines in the current commit…", "Recherche de ces lignes dans le commit actuel…").into(), false));
        let (review, head) = (review.clone(), self.pr.short_sha().to_string());
        self._follow = cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |d, cx| match found {
                Ok(Some(anchor)) => d.place(&review, index, &profile, anchor, cx),
                Ok(None) => d.say(tr_format!("These lines changed in {head}: the remark can no longer be published.", "Ces lignes ont changé dans {head} : la remarque n'est plus publiable."), cx),
                Err(why) => d.say(why, cx),
            });
        });
        cx.notify();
    }

    fn say(&mut self, why: String, cx: &mut Context<Self>) {
        self.note = Some((why, true));
        cx.notify();
    }

    /// Pose la note dans le brouillon de la revue publique.
    fn place(&mut self, review: &Review, index: usize, profile: &str, anchor: NoteAnchor, cx: &mut Context<Self>) {
        let Some(remark) = review.remarks.get(index) else { return };
        let key = draft_key(&self.pr.pr, &self.pr.account);
        let body = note_body(&remark.checked.finding, &review.reviewer.name);
        let added = PublicReviews::global(cx).update(cx, |r, cx| {
            r.ensure_profile(profile, cx);
            r.update_desk(profile, cx, |desk| desk.add_note(&key, anchor, &body))
        });
        if let Some(note) = added {
            self.reviews.update(cx, |r, _| r.noted(&review.id, index, note));
            self.mark(&review.id, index, Some(Choice::Drafted), cx);
            self.note = Some((tr(
                "Added to your public review draft. GitHub receives nothing until you publish the review.",
                "Ajoutée au brouillon de ta revue publique. GitHub ne reçoit rien avant que tu publies la revue.",
            ).into(), false));
        }
        cx.notify();
    }

    fn text(id: impl Into<SharedString>, text: impl Into<String>, color: gpui_kit::Rgba) -> AnyElement {
        let text: String = text.into();
        div().id(id.into()).role(Role::Status).aria_label(text.clone()).text_color(color).child(text).test_support().into_any_element()
    }

    fn departure(&self, offer: &Offer, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut parts = vec![Self::text("agent-review-what", tr_format!(
            "An agent reads commit {} offline, in a frozen copy. A second one tries to prove its findings wrong. Neither can change your project or GitHub.",
            "Un agent lit le commit {} hors ligne, dans une copie figée. Un second tente de démentir ses remarques. Aucun ne peut changer ton projet ni GitHub.",
            self.pr.short_sha()
        ), t.fg_soft)];
        if let Some((first, second)) = self.chosen(offer) {
            let text = if first.engine == second.engine {
                tr_format!("2 sessions: {} reviews, then checks in a new session. They use your quota.", "2 sessions : {} relit, puis vérifie dans une session neuve. Elles utilisent ton quota.", first.name)
            } else {
                tr_format!("2 sessions: {} reviews, {} checks. They use your quota.", "2 sessions : {} relit, {} vérifie. Elles utilisent ton quota.", first.name, second.name)
            };
            parts.push(Self::text("agent-review-cost", text, t.fg_soft));
        }
        if let Some(size) = self.size {
            let rules = if size.rules { tr("Rules: REVIEW.md of the target branch.", "Règles : REVIEW.md de la branche cible.") } else { tr("No REVIEW.md on the target branch.", "Pas de REVIEW.md sur la branche cible.") };
            let files = if size.files == 1 { tr("1 file", "1 fichier").to_string() } else { tr_format!("{} files", "{} fichiers", size.files) };
            parts.push(Self::text("agent-review-size", format!("{files}, +{} −{}. {rules}", size.added, size.removed), t.fg_soft));
        }
        if let (Some((first, second)), Some(store)) = (self.chosen(offer), AgentsStore::try_global(cx)) {
            let mut lines = Vec::new();
            for reader in [&first, &second] {
                let (account, used) = AgentReviews::account(store.read(cx), &reader.engine);
                let model = reader.model.as_ref().map_or_else(|| tr("its default model", "son modèle par défaut").to_string(), |m| m.name.clone());
                let line = match used {
                    Some((used, _)) => format!("{} · {model} · {account} · {used}", reader.name),
                    None => format!("{} · {model} · {account}", reader.name),
                };
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
            let profile = Self::profile(cx);
            if let Some(average) = self.reviews.update(cx, |r, _| r.average_tokens(&profile)) {
                lines.push(tr_format!("Average so far: {} tokens per review", "Moyenne jusqu'ici : {} tokens par relecture", inser_agents::zone::number(average as f64, 0, 0)));
            }
            parts.push(Self::text("agent-review-accounts", lines.join("\n"), t.fg_muted));
        }
        if self.pr.head_owner.as_deref().is_none_or(|owner| !owner.eq_ignore_ascii_case(&self.pr.pr.owner)) {
            parts.push(Self::text("agent-review-foreign", tr(
                "PR from another repository: it may hide instructions for the agent. Read the diff before approving.",
                "PR d'un autre dépôt : elle peut cacher des consignes à l'agent. Lis le diff avant d'approuver.",
            ), t.diag_warning));
        }
        if let Some(why) = &offer.refusal {
            parts.push(Self::text("agent-review-refused", why.clone(), t.diag_error));
        }
        if let Some(project) = self.project(cx) {
            let profile = Self::profile(cx);
            let on = self.reviews.update(cx, |r, _| r.rule(&profile, &project)).is_some();
            let label = tr("Also review each new commit of this project", "Relire aussi chaque nouveau commit de ce projet");
            let hint = tr(
                "While Inser is open, 10 minutes after the last push. 5 a day at most. Drafts and forks are skipped.",
                "Inser ouvert, 10 minutes après le dernier push. 5 par jour au plus. Brouillons et forks sont sautés.",
            );
            parts.push(
                div().flex().items_center().gap(px(12.0)).pt(px(4.0))
                    .child(div().flex_1().min_w_0().child(div().text_color(t.fg).child(label))
                        .child(div().text_role(typography::META, cx).text_color(t.fg_muted).child(hint)))
                    .child(toggle_named("agent-review-auto", label, on, false, None, { let view = cx.entity().downgrade(); move |on, _, cx| { let _ = view.update(cx, |d, cx| d.automate(on, cx)); } }, cx))
                    .into_any_element(),
            );
        }
        parts
    }

    fn state(&self, review: &Review, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut parts = Vec::new();
        let who = match review.stage {
            Stage::Reviewing => Some(&review.reviewer.name),
            Stage::Checking => Some(&review.checker.name),
            _ => None,
        };
        let stage = review.stage.label();
        let text = if review.stage.active() {
            let time = elapsed(inser_agents::now_ms() - review.started_ms);
            match who {
                Some(who) => tr_format!("{stage} · {who} · {time}", "{stage} · {who} · {time}"),
                None => tr_format!("{stage} · {time}", "{stage} · {time}"),
            }
        } else {
            tr_format!("{stage} · commit {}", "{stage} · commit {}", review.head.get(..7).unwrap_or(&review.head))
        };
        let color = if review.stage == Stage::Failed { t.diag_error } else { t.fg };
        parts.push(Self::text("agent-review-stage", text, color));
        if review.stage == Stage::Interrupted {
            parts.push(Self::text("agent-review-interrupted", tr("Inser closed before the end. Reviewing again uses more quota.", "Inser s'est fermé avant la fin. Relire de nouveau utilise encore du quota."), t.fg_soft));
        }
        if let Some(why) = &review.error {
            parts.push(Self::text("agent-review-error", why.clone(), t.diag_error));
        }
        if review.stage.active() {
            let text = if self.reviews.read(cx).elsewhere(review) {
                tr("Another open Inser is running this review: stop it from there.", "Un autre Inser ouvert conduit cette relecture : arrête-la depuis celui-là.")
            } else {
                tr("You can close this window: the review goes on.", "Tu peux fermer cette fenêtre : la relecture continue.")
            };
            parts.push(Self::text("agent-review-background", text, t.fg_muted));
            return parts;
        }
        if review.head != self.pr.head_sha.to_ascii_lowercase() {
            parts.push(Self::text("agent-review-moved", tr_format!(
                "Review of {}. The PR is now at {}: a remark is added to your review only if its lines did not change.",
                "Relecture de {}. La PR est maintenant à {} : une remarque ne s'ajoute à ta revue que si ses lignes n'ont pas changé.",
                review.head.get(..7).unwrap_or(&review.head), self.pr.short_sha()
            ), t.diag_warning));
        }
        if review.stage == Stage::Ready {
            if review.shown().next().is_none() {
                parts.push(Self::text("agent-review-none", tr("No confirmed problem. Some may remain.", "Aucun défaut confirmé. Il peut en rester."), t.fg));
            }
            if let Some(why) = &review.unchecked {
                parts.push(Self::text("agent-review-unchecked", tr_format!("The second opinion is missing: {why}", "Le second avis manque : {why}"), t.diag_warning));
            }
        }
        if !review.unread.is_empty() {
            let (count, names) = (review.unread.len(), review.unread.iter().take(5).cloned().collect::<Vec<_>>().join(", "));
            parts.push(Self::text("agent-review-unread", tr_format!("{count} files not reviewed (binary or too large): {names}", "{count} fichiers non relus (binaires ou trop gros) : {names}"), t.diag_warning));
        }
        if review.left_out > 0 {
            parts.push(Self::text("agent-review-left-out", match review.left_out {
                1 => tr("1 unreadable or surplus finding is not shown.", "1 remarque illisible ou en trop n’est pas montrée.").to_string(),
                n => tr_format!("{n} unreadable or surplus findings are not shown.", "{n} remarques illisibles ou en trop ne sont pas montrées."),
            }, t.fg_muted));
        }
        for (path, why) in &review.kept {
            parts.push(Self::text("agent-review-kept", tr_format!("A copy stays on the disk: {path} ({why})", "Une copie reste sur le disque : {path} ({why})"), t.diag_warning));
        }
        parts
    }

    fn remark(&self, review: &Review, index: usize, remark: &Remark, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (c, f) = (&remark.checked, &remark.checked.finding);
        let tint = match f.severity { Severity::Blocking => t.diag_error, Severity::Important => t.diag_warning, Severity::Minor => t.fg_muted };
        let place = if f.start == f.end { format!("{}:{}", f.path, f.start) } else { format!("{}:{}-{}", f.path, f.start, f.end) };
        let head = format!("{} · {} · {place}", f.severity.label(), f.category.label());
        let opinion = match (&c.standing, &remark.opinion) {
            (Standing::Folded(fold), None) => fold.label().to_string(),
            (Standing::Folded(fold), Some(o)) => format!("{} {}", fold.label(), o.reason),
            (_, Some(o)) if o.verdict == Verdict::Confirmed => tr_format!("Confirmed by {}. {}", "Confirmée par {}. {}", review.checker.name, o.reason),
            (_, Some(o)) => tr_format!("Not settled by {}. {}", "Non tranchée par {}. {}", review.checker.name, o.reason),
            (_, None) => tr("Not checked by a second agent.", "Non vérifiée par un second agent.").to_string(),
        };
        let id = |part: &str| SharedString::from(format!("agent-review-{part}-{index}"));
        let name = format!("{head}. {}. {} {opinion}", f.title, f.scenario);
        let sign = if f.side == Side::Before { "-" } else { "+" };
        let dismissed = remark.choice == Some(Choice::Dismissed);
        let (in_message, in_review) = self.placed(review, index, remark, cx);
        // Une note du brouillon de revue disparaît avec Inser : ne pas dire qu'elle y est encore.
        let done = remark.choice.filter(|c| *c != Choice::Drafted || in_review).map(|choice| match choice {
            Choice::Dismissed => tr("Dismissed", "Écartée"),
            Choice::Corrected => tr("Added to the message", "Ajoutée au message"),
            Choice::Drafted => tr("Added to your review", "Ajoutée à ta revue"),
        });
        let act = |label: &'static str, part: &str, run: fn(&mut Self, &Review, usize, &mut Context<Self>), cx: &mut Context<Self>| {
            let review = review.clone();
            Button::new(id(part)).tone(Tone::Ghost).label(label).on_click(cx.listener(move |d, _, _, cx| run(d, &review, index, cx)))
        };
        div()
            .id(id("remark")).role(Role::ListItem).aria_label(name)
            .flex().flex_col().gap(px(6.0)).p(px(10.0)).rounded(px(6.0)).bg(t.panel)
            .child(div().text_role(typography::META, cx).flex().items_center().gap(px(6.0)).text_color(tint)
                .child(div().min_w_0().child(head))
                .children(lines_url(review, remark).map(|url| {
                    inser_ui::primitives::IconButton::new(id("lines"), Lucide::ExternalLink, tr("Open these lines on GitHub", "Ouvrir ces lignes sur GitHub"))
                        .on_click(move |_, _, cx| cx.open_url(&url))
                })))
            .child(div().text_color(t.fg).child(f.title.clone()))
            .child(div().text_color(t.fg_soft).child(f.scenario.clone()))
            .when(!c.lines.is_empty(), |d| d.child(
                div().id(id("lines")).max_h(px(120.0)).overflow_y_scroll().rounded(px(4.0)).bg(t.chrome).p(px(8.0))
                    .text_role(typography::CODE_BLOCK, cx).text_color(t.fg_soft)
                    .children(c.lines.iter().enumerate().map(|(i, line)| {
                        div().whitespace_nowrap().child(format!("{:>5} {sign} {}", f.start as usize + i, inser_agents::harness::escape_invisible_text(line)))
                    })),
            ))
            .when(c.standing == Standing::Unquoted, |d| d.child(div().text_role(typography::META, cx).text_color(t.fg_muted).child(tr(
                "The agent did not copy this passage. These lines come from Git.", "L'agent n'a pas recopié ce passage. Ces lignes viennent de Git.",
            ))))
            .child(div().text_role(typography::META, cx).text_color(t.fg_muted).child(opinion))
            .child(
                div().flex().flex_wrap().items_center().gap(px(6.0))
                    .when_some(done, |d, done| d.child(div().id(id("done")).role(Role::Status).aria_label(done).text_role(typography::META, cx).text_color(t.fg_muted).child(done).test_support()))
                    .child(div().flex_1())
                    .when(!c.folded(), |d| d.child(if dismissed {
                        act(tr("Restore", "Rétablir"), "restore", |d, r, i, cx| d.mark(&r.id, i, None, cx), cx)
                    } else {
                        act(tr("Dismiss", "Écarter"), "dismiss", |d, r, i, cx| d.mark(&r.id, i, Some(Choice::Dismissed), cx), cx)
                    }))
                    .when(!c.folded() && !dismissed, |d| d
                        .when(!in_message, |d| d.child(act(tr("Add to the correction", "Ajouter à la correction"), "correct", Self::to_thread, cx)))
                        .when(c.publishable && !in_review, |d| d.child(act(tr("Add to my review", "Ajouter à ma revue"), "publish", Self::to_review, cx)))),
            )
            .test_support()
            .into_any_element()
    }

    fn remarks(&self, review: &Review, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts: Vec<AnyElement> = review.shown().map(|(i, r)| self.remark(review, i, r, cx)).collect();
        let hidden: Vec<usize> = (0..review.remarks.len()).filter(|i| review.shown().all(|(shown, _)| shown != *i)).collect();
        if hidden.is_empty() {
            return parts;
        }
        let label = if self.more {
            tr("Hide dismissed and refuted remarks", "Masquer les remarques écartées et démenties").to_string()
        } else {
            match hidden.len() {
                1 => tr("Show 1 dismissed or refuted remark", "Montrer 1 remarque écartée ou démentie").to_string(),
                n => tr_format!("Show {n} dismissed or refuted remarks", "Montrer {n} remarques écartées ou démenties"),
            }
        };
        parts.push(Button::new("agent-review-more").tone(Tone::Ghost).label(label).on_click(cx.listener(|d, _, _, cx| { d.more = !d.more; cx.notify(); })).into_any_element());
        if self.more {
            parts.extend(hidden.into_iter().map(|i| self.remark(review, i, &review.remarks[i], cx)));
        }
        parts
    }

    fn actions(&self, review: Option<&Review>, offer: &Offer, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let mut back = None;
        let row = div().flex().flex_none().items_center().gap(px(8.0)).border_t_1().border_color(t.hairline).px(px(16.0)).py(px(10.0));
        if review.is_none() && self.again {
            back = Some(Button::new("agent-review-back").tone(Tone::Ghost).label(tr("Back to the remarks", "Revenir aux remarques"))
                .on_click(cx.listener(|d, _, _, cx| { d.again = false; cx.notify(); })));
        }
        let close = Button::new("agent-review-close").tone(Tone::Ghost).label(tr("Close", "Fermer")).track_focus(self.keys.close()).on_click(cx.listener(|d, _, _, cx| d.close(cx)));
        if let Some(review) = review {
            let id = review.id.clone();
            let main = if review.stage.active() {
                let (stopping, elsewhere) = (self.reviews.read(cx).is_stopping(&id), self.reviews.read(cx).elsewhere(review));
                Button::new("agent-review-stop").tone(Tone::Raised).disabled(stopping || elsewhere)
                    .label(if stopping { tr("Stopping…", "Arrêt en cours…") } else { tr("Stop", "Arrêter") })
                    .on_click(cx.listener(move |d, _, _, cx| d.stop(&id, cx)))
            } else {
                Button::new("agent-review-again").tone(Tone::Raised).label(tr("Review again…", "Relire de nouveau…"))
                    .on_click(cx.listener(|d, _, _, cx| { d.again = true; d.note = None; cx.notify(); }))
            };
            return row.child(div().flex_1()).child(close).child(main).into_any_element();
        }
        let options = offer.readers.iter().enumerate().map(|(i, r)| SelectOption::new(i.to_string(), r.name.clone())).collect();
        let view = cx.entity().downgrade();
        let select = FieldSelect::new("agent-review-reader", options, Some(self.reader.to_string().into()), move |value, _, cx| {
            let Ok(index) = value.parse::<usize>() else { return };
            let _ = view.update(cx, |d, cx| { d.reader = index; cx.notify(); });
        }).name(tr("Reviewer", "Relecteur")).width(px(170.0)).compact();
        let (ready, readers) = (offer.refusal.is_none(), self.chosen(offer));
        row.when(!offer.readers.is_empty(), |d| d.child(select)).child(div().flex_1()).children(back).child(close).child(
            Button::new("agent-review-start").tone(Tone::Raised).label(tr("Start the review", "Lancer la relecture")).disabled(!ready)
                .when(ready, |b| b.track_focus(self.keys.main()))
                .on_click(cx.listener(move |d, _, _, cx| if let Some(readers) = readers.clone() { d.launch(readers, cx) })),
        ).into_any_element()
    }
}

impl Render for AgentReviewDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        forge::speak(self.pr.pr.kind());
        let t = *cx.tokens();
        let review = self.review(cx).filter(|r| r.stage.active() || !self.again);
        let offer = AgentReviews::offer(cx);
        self.keys.show((review.as_ref().map(|r| r.stage.active()), offer.refusal.is_none()), window, cx);
        let mut parts = match &review {
            Some(review) => {
                let mut parts = self.state(review, cx);
                let ready = match review.stage {
                    Stage::Ready => Some(review.clone()),
                    stage if stage.active() => None,
                    _ => {
                        let (profile, pr) = (Self::profile(cx), self.pr.pr.clone());
                        let ready = self.reviews.update(cx, |r, _| r.last_ready(&profile, &pr));
                        if let Some(ready) = &ready {
                            // Un groupe à elle : ses lignes portent les mêmes noms que celles d'au-dessus.
                            parts.push(div().id("agent-review-previous").flex().flex_col().gap(px(10.0))
                                .child(Self::text("agent-review-previous-title", tr("Previous review:", "Relecture précédente :"), t.fg_muted))
                                .children(self.state(ready, cx)).into_any_element());
                        }
                        ready
                    }
                };
                if let Some(ready) = ready {
                    parts.extend(self.remarks(&ready, cx));
                }
                parts
            }
            None => self.departure(&offer, cx),
        };
        if let Some((text, error)) = &self.note {
            parts.insert(1.min(parts.len()), Self::text("agent-review-note", text.clone(), if *error { t.diag_error } else { t.fg }));
        }
        let actions = self.actions(review.as_ref(), &offer, cx);
        let title = tr_format!("Agent review of {}", "Relecture de {} par un agent", self.pr.pr.label());
        let body = div().flex().flex_col().min_h_0()
            .child(
                div().id("agent-review-body").flex().flex_col().min_h_0().max_h(px(560.0)).overflow_y_scroll().gap(px(10.0)).px(px(16.0)).py(px(12.0))
                    .text_role(typography::ROW_TITLE, cx).text_color(t.fg_soft).children(parts),
            )
            .child(actions).into_any_element();
        crate::view::beside_nav(div(), 640.0, window, cx)
            .id("agent-review-overlay").key_context("AgentsOverlay").absolute().inset_0().flex().items_center().justify_center().occlude()
            .child(
                dialog(
                    div().flex().items_center().gap(px(10.0))
                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::GitPullRequest).with_size(px(15.0))))
                        .child(dialog_title(title.clone(), cx).id("agent-review-title").role(Role::Heading).aria_label(title).test_support()),
                    body, cx,
                )
                .id("agent-review-card").test_support().track_focus(self.keys.card()).w(px(640.0)).max_w_full().mx(px(16.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(Self::on_key)),
            )
    }
}

/// L'entrée sous la PR liée : ouvre la fenêtre, et dit où en est la dernière relecture.
pub(crate) fn entry_row(id: SharedString, main: &str, pr: &PrSnapshot, cx: &mut App) -> AnyElement {
    forge::speak(pr.pr.kind());
    let t = *cx.tokens();
    let profile = AgentReviewDialog::profile(cx);
    let last = AgentReviews::global(cx).update(cx, |r, _| r.latest(&profile, &pr.pr).filter(|l| l.stage.active()).or_else(|| r.last_ready(&profile, &pr.pr)));
    let label = match last {
        Some(r) if r.stage.active() => tr_format!("Agent review: {}…", "Relecture par un agent : {}…", r.stage.label().to_lowercase()),
        Some(r) if r.stage == Stage::Ready => match r.shown().count() {
            0 => tr("Agent review: no confirmed problem", "Relecture par un agent : aucun défaut confirmé").to_string(),
            1 => tr("Agent review: 1 remark", "Relecture par un agent : 1 remarque").to_string(),
            n => tr_format!("Agent review: {n} remarks", "Relecture par un agent : {n} remarques"),
        },
        _ => entry_label().to_string(),
    };
    let dialog = crate::dialogs::Dialog::AgentReview { main: main.to_string(), pr: Box::new(pr.clone()) };
    gpui_kit::base::Button::new(id)
        .accessibility_label(SharedString::from(label.clone()))
        .focus_visible(move |d| d.bg(t.panel).shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
        .flex().items_center().gap(px(8.0)).min_h(px(28.0)).px(px(6.0)).rounded(px(5.0))
        .text_role(typography::META, cx).text_color(t.fg_soft).cursor_pointer()
        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
        .on_click(move |_, _, cx| crate::dialogs::show_dialog(dialog.clone(), cx))
        .child(Icon::new(Lucide::ListChecks).with_size(px(13.0)))
        .child(div().min_w_0().flex_1().child(label))
        .into_any_element()
}

#[cfg(test)]
mod tests;
