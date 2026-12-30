//! US13 · Discussions et conflits de la PR liée, dans la fiche (T069). Lues seulement pour une
//! PR liée et lue maintenant ([`DiscussionKey::of`]) : compteur des demandes actives, filtres,
//! état de fusion, complétude de chaque source et lien vers la discussion originale. Un fil
//! n'ouvre un fichier de la session que si la cible est exacte ([`review_jump`]), revérifiée au
//! clic. La lecture ne modifie pas GitHub et rien ne touche aux brouillons. Les actions
//! publiques d'US16 vivent à part, dans [`public`], derrière un aperçu explicite.

use std::collections::HashSet;

use inser_agents::review::links::{JumpRefusal, ReviewJump, review_jump};
use inser_core::session_panel::pr_discussions::{
    Count, DiscussionKey, DiscussionReport, DiscussionRequest, Feedback, Filter, Gap, GroupKind,
    LocalDiscussionForge, MergeState, Mergeability, ReviewThread, SourceKind, ThreadStatus,
    Verdict, VerdictState, read_discussions_with_heads, read_local_version,
};
use inser_core::session_panel::pr_link::{ActiveLink, Resolution};

use super::pr_link::{age_label, forge_tools, pr_note};
use super::*;

/// Même si la fiche connaissait déjà cette tête, une autre admission peut
/// encore en vérifier une plus ancienne. Une clé de requête seule ne suffit pas.
#[cfg(test)]
pub(super) fn observed_head(report: &DiscussionReport) -> Option<&str> {
    if report.head_moved_unverified {
        return Some("");
    }
    report.head_moved.as_deref().or_else(|| report.merge.as_ref().ok().map(|m| m.head_sha.as_str()))
}

/// PR dont les discussions sont lues au plus pour une fiche.
const MAX_PRS: usize = 3;
/// Retours montrés au plus par groupe ; le reste est sur GitHub.
const MAX_SHOWN: usize = 20;

// ---------- libellés (logique pure) ----------

/// Le compteur des demandes actives ; une lecture incomplète ne donne qu'un minimum.
pub fn count_label(count: Count) -> String {
    match count {
        Count::Exact(0) => tr("No active request", "Aucune demande active").into(),
        Count::Exact(1) => tr("1 active request", "1 demande active").into(),
        Count::Exact(n) => tr_format!("{n} active requests", "{n} demandes actives"),
        Count::AtLeast(1) => tr(
            "At least 1 active request · incomplete read",
            "Au moins 1 demande active · lecture incomplète",
        )
        .into(),
        Count::AtLeast(n) => tr_format!(
            "At least {n} active requests · incomplete read",
            "Au moins {n} demandes actives · lecture incomplète"
        ),
    }
}

pub fn filter_label(filter: Filter, n: usize) -> String {
    match filter {
        Filter::Active => tr_format!("Active ({n})", "Actives ({n})"),
        Filter::All => tr_format!("All ({n})", "Toutes ({n})"),
    }
}

pub fn group_label(kind: GroupKind, n: usize) -> String {
    match kind {
        GroupKind::Open => tr_format!("Open requests ({n})", "Demandes ouvertes ({n})"),
        GroupKind::General => tr_format!("General comments ({n})", "Commentaires généraux ({n})"),
        GroupKind::Verdicts => tr_format!("Reviews ({n})", "Verdicts ({n})"),
        GroupKind::Outdated => tr_format!("Outdated threads ({n})", "Fils anciens ({n})"),
        GroupKind::Resolved => tr_format!("Resolved threads ({n})", "Fils résolus ({n})"),
    }
}

/// Un groupe replié par le filtre actif : il reste consultable.
pub fn folded_label(kind: GroupKind, n: usize) -> String {
    tr_format!("{} · show", "{} · afficher", group_label(kind, n))
}

pub fn status_label(status: ThreadStatus, carried: bool) -> &'static str {
    if carried {
        return tr(
            "Not confirmed · previous read",
            "Non confirmé · lecture précédente",
        );
    }
    match status {
        ThreadStatus::Open => tr("Open", "Ouvert"),
        ThreadStatus::Outdated => tr("Outdated", "Ancien"),
        ThreadStatus::Resolved => tr("Resolved", "Résolu"),
    }
}

pub fn verdict_label(v: &Verdict) -> String {
    let state = match v.state {
        VerdictState::Approved => tr("Approved", "Approuvé"),
        VerdictState::ChangesRequested => tr("Changes requested", "Changements demandés"),
        VerdictState::Commented => tr("Commented", "Commentaire"),
        VerdictState::Dismissed => tr("Dismissed", "Écarté"),
    };
    let mut parts = vec![author_label(v.author.as_deref()), state.to_string()];
    if v.superseded {
        parts.push(tr("replaced", "remplacé").into());
    }
    if !v.on_head {
        parts.push(tr("older revision", "révision antérieure").into());
    }
    parts.join(" · ")
}

pub fn author_label(author: Option<&str>) -> String {
    author.map_or_else(
        || tr("unknown author", "auteur inconnu").into(),
        str::to_string,
    )
}

/// Fichier et ligne ; un fil ancien montre sa ligne d'origine.
pub fn location_label(t: &ReviewThread) -> String {
    let line =
        |a: Option<&inser_core::session_panel::pr_discussions::Anchor>| a.and_then(|a| a.line);
    match (line(t.current.as_ref()), line(t.original.as_ref())) {
        _ if t.file_level => tr_format!("{} · whole file", "{} · fichier entier", t.path),
        (Some(l), _) => format!("{}:{l}", t.path),
        (None, Some(l)) => tr_format!("{} · was line {l}", "{} · ligne {l} à l’origine", t.path),
        (None, None) => t.path.clone(),
    }
}

pub fn merge_label(merge: &Result<MergeState, Gap>) -> String {
    match merge {
        Ok(m) => match m.mergeable {
            Mergeability::Mergeable => tr("No merge conflict", "Aucun conflit de fusion").into(),
            Mergeability::Conflicting => tr_format!(
                "Merge conflict with {} · GitHub does not list the files",
                "Conflit de fusion avec {} · GitHub ne liste pas les fichiers",
                m.base_ref
            ),
            // GitLab donne son motif ; GitHub, seulement qu'il calcule encore.
            Mergeability::Unknown if forge::spoken() == forge::ForgeKind::GitLab => {
                forge::merge_status(m.detail.as_deref().unwrap_or_default()).1.into()
            }
            Mergeability::Unknown => tr(
                "Mergeability unknown: GitHub has not computed it yet",
                "Fusionnabilité inconnue : GitHub ne l’a pas encore calculée",
            )
            .into(),
        },
        Err(gap) => tr_format!(
            "Merge state not read: {}",
            "État de fusion non lu : {}",
            gap_reason(gap)
        ),
    }
}

pub fn gap_reason(gap: &Gap) -> String {
    match gap {
        Gap::NotRead => tr("not read", "non lu").into(),
        Gap::Truncated(n) => tr_format!("more than {n} pages", "plus de {n} pages"),
        Gap::Unavailable(e) | Gap::Forbidden(e) | Gap::Throttled(e) | Gap::AccountChanged(e) => {
            e.clone()
        }
    }
}

/// Une source incomplète : son nom et le motif.
pub fn gap_label(source: SourceKind, gap: &Gap) -> String {
    let source = match source {
        SourceKind::Merge => tr("Merge state", "État de fusion"),
        SourceKind::General => tr("General comments", "Commentaires généraux"),
        SourceKind::Verdicts => tr("Reviews", "Verdicts"),
        SourceKind::Threads => tr("Review threads", "Fils de revue"),
    };
    tr_format!(
        "Incomplete · {source}: {}",
        "Incomplet · {source} : {}",
        gap_reason(gap)
    )
}

pub fn refusal_label(why: JumpRefusal) -> &'static str {
    match why {
        JumpRefusal::Unconfirmed => tr(
            "Not confirmed by the last read: open the discussion on GitHub",
            "Non confirmé par la dernière lecture : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::Outdated => tr(
            "This line no longer exists on the current revision: see the excerpt or the discussion on GitHub",
            "Cette ligne n’existe plus sur la révision courante : vois l’extrait ou la discussion sur GitHub",
        ),
        JumpRefusal::HeadMoved => tr(
            "The pull request moved since this read: refresh",
            "La pull request a avancé depuis cette lecture : actualise",
        ),
        JumpRefusal::OtherRevision => tr(
            "The session or the comment is on another revision: open the discussion on GitHub",
            "La session ou le commentaire est sur une autre révision : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::BaseSide => tr(
            "Comment on the base side: open the discussion on GitHub",
            "Commentaire côté base : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::UnsafePath => tr(
            "Unusual file path: open the discussion on GitHub",
            "Chemin de fichier inhabituel : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::UnknownVersion => tr(
            "The session’s revision could not be checked: open the discussion on GitHub",
            "La révision de la session n’a pas pu être vérifiée : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::OtherFolder => tr(
            "The session folder is not the repository root: open the discussion on GitHub",
            "Le dossier de la session n’est pas la racine du dépôt : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::LocalChanges => tr(
            "This file has local changes: open the discussion on GitHub",
            "Ce fichier a des modifications locales : ouvre la discussion sur GitHub",
        ),
        JumpRefusal::NoLine => tr(
            "No line is known: open the discussion on GitHub",
            "Aucune ligne connue : ouvre la discussion sur GitHub",
        ),
    }
}

pub fn head_moved_label(sha: &str) -> String {
    tr_format!(
        "The pull request moved to {} after it was linked · refresh",
        "La pull request est passée à {} depuis sa liaison · actualise",
        sha.get(..7).unwrap_or(sha)
    )
}

pub fn quota_label(retry_after_ms: i64, now_ms: i64) -> String {
    let seconds = ((retry_after_ms - now_ms).max(0) + 999) / 1000;
    tr_format!(
        "GitHub read limit reached · next read in {seconds} s",
        "Limite de lecture GitHub atteinte · prochaine lecture dans {seconds} s"
    )
}

/// La première ligne non vide d'un texte.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

// ---------- modèle de la vue (logique pure) ----------

/// Une ligne de la section, avant rendu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Header {
        count: String,
        filters: Vec<(Filter, String, bool)>,
    },
    Note {
        text: String,
        alarming: bool,
    },
    Group {
        kind: GroupKind,
        label: String,
        folded: bool,
    },
    Thread {
        id: String,
        label: String,
        status: &'static str,
        body: String,
        url: String,
        jump: ReviewJump,
        excerpt: String,
        last: Option<String>,
    },
    General {
        id: String,
        label: String,
        url: String,
    },
    Verdict {
        id: String,
        label: String,
        url: String,
        blocking: bool,
    },
    More {
        label: String,
    },
}

/// Ce que montre la section pour une lecture : compteur et filtres, fusion, mentions
/// d'incomplétude, puis les groupes de retours.
pub fn lines(
    report: &DiscussionReport,
    filter: Filter,
    folder: Option<&str>,
    now_ms: i64,
) -> Vec<Line> {
    let total =
        report.general.items.len() + report.verdicts.items.len() + report.threads.items.len();
    let active = match report.active_count() {
        Count::Exact(n) | Count::AtLeast(n) => n,
    };
    let mut out = vec![Line::Header {
        count: count_label(report.active_count()),
        filters: vec![
            (
                Filter::Active,
                filter_label(Filter::Active, active),
                filter == Filter::Active,
            ),
            (
                Filter::All,
                filter_label(Filter::All, total),
                filter == Filter::All,
            ),
        ],
    }];
    let conflict = report
        .merge
        .as_ref()
        .is_ok_and(|m| m.mergeable == Mergeability::Conflicting);
    out.push(Line::Note {
        text: merge_label(&report.merge),
        alarming: conflict,
    });
    if let Some(sha) = &report.head_moved {
        out.push(Line::Note {
            text: head_moved_label(sha),
            alarming: true,
        });
    }
    for (source, gap) in report.gaps() {
        if source != SourceKind::Merge {
            out.push(Line::Note {
                text: gap_label(source, gap),
                alarming: true,
            });
        }
    }
    if let Some(at) = report.retry_after_ms.filter(|at| *at > now_ms) {
        out.push(Line::Note {
            text: quota_label(at, now_ms),
            alarming: true,
        });
    }
    for group in report.groups(filter) {
        let n = group.items.len();
        if group.folded {
            out.push(Line::Group {
                kind: group.kind,
                label: folded_label(group.kind, n),
                folded: true,
            });
            continue;
        }
        out.push(Line::Group {
            kind: group.kind,
            label: group_label(group.kind, n),
            folded: false,
        });
        for item in group.items.iter().take(MAX_SHOWN) {
            out.push(match item {
                Feedback::Thread(t) => Line::Thread {
                    id: t.id.clone(),
                    label: format!(
                        "{} · {}",
                        location_label(t),
                        author_label(t.author.as_deref())
                    ),
                    status: status_label(t.status(), t.carried),
                    body: first_line(&t.body),
                    url: t.url.clone(),
                    jump: review_jump(t, report, report.local.as_ref().ok(), folder),
                    excerpt: t.excerpt.clone(),
                    last: t.last_at_ms.map(|at| {
                        if t.comments == 1 {
                            return tr_format!(
                                "Last activity {} by {} · 1 comment",
                                "Dernière activité {} par {} · 1 commentaire",
                                age_label(now_ms, at),
                                author_label(t.last_author.as_deref())
                            );
                        }
                        tr_format!(
                            "Last activity {} by {} · {} comments",
                            "Dernière activité {} par {} · {} commentaires",
                            age_label(now_ms, at),
                            author_label(t.last_author.as_deref()),
                            t.comments
                        )
                    }),
                },
                Feedback::General(g) => Line::General {
                    id: g.id.to_string(),
                    label: format!(
                        "{} · {}",
                        author_label(g.author.as_deref()),
                        first_line(&g.body)
                    ),
                    url: g.url.clone(),
                },
                Feedback::Verdict(v) => Line::Verdict {
                    id: v.id.to_string(),
                    label: verdict_label(v),
                    url: v.url.clone(),
                    blocking: v.blocking(),
                },
            });
        }
        if n > MAX_SHOWN {
            out.push(Line::More {
                label: tr_format!("{} more on GitHub", "{} de plus sur GitHub", n - MAX_SHOWN),
            });
        }
    }
    out
}

/// Les PR dont les discussions peuvent être lues : liées, lues maintenant, avec leur état.
pub fn targets(resolution: &Resolution) -> Vec<DiscussionKey> {
    let mut out: Vec<DiscussionKey> = Vec::new();
    for key in resolution.active.iter().filter_map(DiscussionKey::of) {
        if !out.contains(&key) {
            out.push(key);
        }
    }
    out.truncate(MAX_PRS);
    out
}

// ---------- état de la carte ----------

/// La dernière lecture d'une PR, et celle en cours.
struct Entry {
    key: DiscussionKey,
    /// La lecture attendue ; une réponse plus ancienne est ignorée.
    serial: u64,
    folder: Option<String>,
    reading: bool,
    report: Option<DiscussionReport>,
}

/// Ce que la carte sait des discussions de ses PR.
#[derive(Default)]
pub(super) struct Discussions {
    entries: Vec<Entry>,
    pub(super) filter: Filter,
    expanded: HashSet<String>,
    serial: u64,
    /// Résultat du dernier saut ; vrai : une erreur.
    message: Option<(String, bool)>,
    /// US16 : la surface de revue publique de cette fiche et ses champs (jamais partagés).
    public: public::PublicSurface,
}

impl Discussions {
    fn entry(&self, key: &DiscussionKey) -> Option<&Entry> {
        self.entries.iter().find(|e| &e.key == key)
    }

    /// Une nouvelle lecture pour `key`, sauf pendant l'attente d'un quota.
    pub(super) fn begin(
        &mut self,
        key: &DiscussionKey,
        folder: Option<String>,
        now_ms: i64,
    ) -> Option<u64> {
        if let Some(at) = self
            .entry(key)
            .and_then(|e| e.report.as_ref())
            .and_then(|r| r.retry_after_ms)
            .filter(|at| *at > now_ms)
        {
            self.message = Some((quota_label(at, now_ms), true));
            return None;
        }
        self.serial += 1;
        let serial = self.serial;
        match self.entries.iter_mut().find(|e| &e.key == key) {
            Some(entry) => {
                entry.serial = serial;
                entry.folder = folder;
                entry.reading = true;
            }
            None => self.entries.push(Entry {
                key: key.clone(),
                serial,
                folder,
                reading: true,
                report: None,
            }),
        }
        Some(serial)
    }

    /// Ne garde que les PR encore visées.
    fn keep(&mut self, keys: &[DiscussionKey]) {
        self.entries.retain(|e| keys.contains(&e.key));
    }
}

impl SessionPanelView {
    /// Le même lien, la même PR lue maintenant (compte et tête compris) et le même dossier.
    fn discussion_current(&self, generation: u64, key: &DiscussionKey, cx: &App) -> bool {
        self.link_current(generation, cx)
            && self
                .card
                .as_ref()
                .is_some_and(|c| targets(&c.link.resolution()).contains(key))
    }

    /// L'ouverture d'une fiche ne lance pas toutes les pages de revue.
    /// Après actualisation du lien, ne rafraîchir que les revues déjà demandées.
    pub(super) fn refresh_known_discussions(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_mut() else {
            return;
        };
        let keys = targets(&card.link.resolution());
        let discussions = &mut card.link.discussions;
        discussions.keep(&keys);
        for key in keys {
            if self
                .card
                .as_ref()
                .is_some_and(|c| c.link.discussions.entry(&key).is_some())
            {
                self.read_discussions(&key, cx);
            }
        }
    }

    pub(super) fn read_discussions(&mut self, selected: &DiscussionKey, cx: &mut Context<Self>) {
        self.speak();
        let Some(card) = &self.card else { return };
        if card.remote {
            return;
        }
        let readable = Self::local(cx) && self.project(&card.task_id, cx).is_some();
        let tools = forge_tools(cx).filter(|_| readable);
        let keys = targets(&card.link.resolution());
        let folder = self.session_folder();
        let generation = self.link_serial;
        let now = inser_agents::now_ms();
        let Some(card) = &mut self.card else { return };
        let discussions = &mut card.link.discussions;
        discussions.keep(&keys);
        discussions.message = None;
        let Some(tools) = tools else {
            cx.notify();
            return;
        };
        for key in keys.into_iter().filter(|k| k == selected) {
            let Some(serial) = discussions.begin(&key, folder.clone(), now) else {
                continue;
            };
            let store = self.store.clone();
            let scope = store.read(cx).pr_head_read(&card.task_id);
            let request = DiscussionRequest::new(key.clone(), folder.clone());
            let tools = tools.clone();
            let read = super::pr_link::forge_heads(cx, LocalDiscussionForge, move |runner, heads| async move {
                read_discussions_with_heads(&*runner, &tools, &request, now, &|head| heads(head.into())).await
            }, {
                let (scope, store) = (scope.clone(), store.clone());
                move |head, cx| scope.observe(store.read(cx), &key.pr, &key.account, head)
            });
            cx.spawn(async move |this, cx| {
                let report = read.await;
                if let Some(why) = report.account_change() {
                    cx.update(|cx| scope.account_changed(store.read(cx), &report.key.pr, &report.key.account, why));
                }
                let _ = this.update(cx, |this, cx| {
                    this.apply_discussions(generation, serial, report, cx)
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Applique une lecture si elle vise encore la même liaison, PR, compte, tête et dossier, et
    /// si c'est la dernière demandée. Une lecture incomplète garde les fils non relus, marqués.
    pub(super) fn apply_discussions(
        &mut self,
        generation: u64,
        serial: u64,
        mut report: DiscussionReport,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.discussion_current(generation, &report.key, cx) {
            return false;
        }
        let folder = self.session_folder();
        let Some(card) = self.card.as_mut() else {
            return false;
        };
        let Some(entry) = card
            .link
            .discussions
            .entries
            .iter_mut()
            .find(|e| e.key == report.key && e.serial == serial && e.reading)
        else {
            return false;
        };
        if entry.folder != folder {
            return false;
        }
        if let Some(previous) = &entry.report {
            report.carry_from(previous);
        }
        entry.report = Some(report);
        entry.reading = false;
        cx.notify();
        true
    }

    fn set_discussion_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.link.discussions.filter = filter;
            cx.notify();
        }
    }

    fn toggle_thread(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            let expanded = &mut card.link.discussions.expanded;
            if !expanded.remove(&id) {
                expanded.insert(id);
            }
            cx.notify();
        }
    }

    /// Ouvre le fil dans les fichiers de la session après avoir relu la version locale ; une
    /// cible devenue incertaine n'ouvre rien.
    fn open_thread(&mut self, key: DiscussionKey, thread_id: String, cx: &mut Context<Self>) {
        let generation = self.link_serial;
        let folder = self.session_folder();
        let Some(card) = &self.card else { return };
        let Some(serial) = card
            .link
            .discussions
            .entry(&key)
            .filter(|e| !e.reading)
            .map(|e| e.serial)
        else {
            return;
        };
        let task_id = card.task_id.clone();
        let readable = Self::local(cx) && self.project(&task_id, cx).is_some();
        let (Some(tools), Some(path)) = (forge_tools(cx).filter(|_| readable), folder.clone())
        else {
            if let Some(card) = &mut self.card {
                card.link.discussions.message =
                    Some((refusal_label(JumpRefusal::UnknownVersion).into(), true));
            }
            cx.notify();
            return;
        };
        let Some(report) = card
            .link
            .discussions
            .entry(&key)
            .and_then(|e| e.report.as_ref())
        else {
            return;
        };
        let Some(thread) = report.threads.items.iter().find(|t| t.id == thread_id) else {
            return;
        };
        let ReviewJump::File(target) =
            review_jump(thread, report, report.local.as_ref().ok(), Some(&path))
        else {
            return;
        };
        let Some(client) = current_harness_client(cx) else {
            return;
        };
        let ticket = inser_agents::review::files::TaskFiles::global(cx)
            .update(cx, |files, _| files.reserve_review(&task_id));
        let read = client.read_file(inser_agents::harness::TaskPathCall {
            task_id: task_id.clone(),
            path: target.path.clone(),
        });
        let read = background(cx, async move {
            let file = read
                .await
                .ok()
                .filter(|f| f.path == target.path && !f.binary && !f.truncated);
            let local = read_local_version(&LocalDiscussionForge, &tools, &path).await;
            let exact = match (&file, &local) {
                (Some(f), Ok(v)) => {
                    inser_core::session_panel::pr_discussions::matches_review_text(
                        &LocalDiscussionForge,
                        &tools,
                        v,
                        &target.path,
                        &f.content,
                        target.line,
                    )
                    .await
                }
                _ => false,
            };
            (local, file.filter(|_| exact))
        });
        cx.spawn(async move |this, cx| {
            let (local,file) = read.await;
            let _ = this.update(cx, |this, cx| {
                if !this.discussion_current(generation, &key, cx) || this.session_folder() != folder
                {
                    return;
                }
                let Some(card) = this.card.as_mut() else {
                    return;
                };
                let report = card
                    .link
                    .discussions
                    .entry(&key)
                    .filter(|e| !e.reading && e.serial == serial)
                    .and_then(|e| e.report.as_ref());
                let Some((report, thread)) = report.and_then(|r| {
                    r.threads
                        .items
                        .iter()
                        .find(|t| t.id == thread_id)
                        .map(|t| (r, t))
                }) else {
                    return;
                };
                let jump = review_jump(thread, report, local.as_ref().ok(), folder.as_deref());
                card.link.discussions.message = match jump {
                    ReviewJump::File(target) => {
                        let opened=file.filter(|f|f.path==target.path).is_some_and(|file|inser_agents::review::open::open_review_snapshot(&task_id,ticket,key.head_sha.clone(),file,target.line,cx));
                        (!opened).then(|| (tr("File or line not confirmed. See the discussion on GitHub.","Fichier ou ligne non confirmés. Consulte la discussion sur GitHub.").into(),true))
                    }
                    ReviewJump::Original { why, .. } => Some((refusal_label(why).into(), true)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn filter_chip(
        &self,
        id: String,
        label: String,
        selected: bool,
        filter: Filter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let me = cx.entity().downgrade();
        gpui_kit::base::Button::new(SharedString::from(id))
            .accessibility_label(SharedString::from(label.clone()))
            .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
            .aria_selected(selected)
            .flex()
            .flex_none()
            .items_center()
            .h(px(22.0))
            .px(px(6.0))
            .rounded(px(5.0))
            .text_role(typography::CAPTION, cx)
            .text_color(if selected { t.fg } else { t.fg_muted })
            .when(selected, |d| d.bg(t.chrome_hover))
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| this.set_discussion_filter(filter, cx))
                    .ok();
            })
            .child(label)
            .into_any_element()
    }

    /// Les lignes « Discussions » sous une PR active de la section « Pull request ».
    pub(super) fn discussion_rows(
        &mut self,
        index: usize,
        active: &ActiveLink,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let group = format!("disc{index}");
        let Some(key) = DiscussionKey::of(active) else {
            // Une liaison ancienne ou retirée ne montre aucune discussion.
            return Vec::new();
        };
        let folder = self.session_folder();
        let now = inser_agents::now_ms();
        let Some(card) = &self.card else {
            return Vec::new();
        };
        let discussions = &card.link.discussions;
        let Some(entry) = discussions.entry(&key) else {
            if forge_tools(cx).is_none() {
                return Vec::new();
            }
            let me = cx.entity().downgrade();
            return vec![
                gpui_kit::base::Button::new(SharedString::from(format!("agents-sp-{group}-read")))
                    .accessibility_label(tr("Read discussions", "Lire les discussions"))
                    .focus_visible(move |d| {
                        d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)])
                    })
                    .flex()
                    .items_center()
                    // Comme les autres lignes de la fiche : la hauteur, les écarts et le bord gauche.
                    .justify_start()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .h(px(Control::LG.or((30.0, 6.0), cx).0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.chrome_hover))
                    .text_color(t.fg_soft)
                    .child(icon(Lucide::MessagesSquare, cx))
                    .child(div().id(SharedString::from(format!("agents-sp-{group}-read-label"))).test_support().child(tr("Read discussions", "Lire les discussions")))
                    .on_click(move |_, _, cx| {
                        me.update(cx, |this, cx| this.read_discussions(&key, cx))
                            .ok();
                    })
                    .into_any_element(),
            ];
        };
        let (reading, filter, message) = (
            entry.reading,
            discussions.filter,
            discussions.message.clone(),
        );
        let expanded = discussions.expanded.clone();
        let model = entry
            .report
            .as_ref()
            .map(|r| lines(r, filter, folder.as_deref(), now));
        let mut rows = Vec::new();
        let me = cx.entity().downgrade();
        let Some(model) = model else {
            if reading {
                rows.push(pr_note(
                    &group,
                    0,
                    tr("Reading discussions…", "Lecture des discussions…"),
                    t.fg_muted,
                    cx,
                ));
            }
            return rows;
        };
        for (i, line) in model.into_iter().enumerate() {
            match line {
                Line::Header { count, filters } => {
                    let reload = {
                        let me = me.clone();
                        let selected = key.clone();
                        small(
                            SharedString::from(format!("agents-sp-{group}-reload")),
                            Lucide::RefreshCw,
                            12.0,
                            tr("Read the discussions again", "Relire les discussions").into(),
                            move |_, cx| {
                                me.update(cx, |this, cx| this.read_discussions(&selected, cx))
                                    .ok();
                            },
                            cx,
                        )
                    };
                    let chips: Vec<AnyElement> = filters
                        .into_iter()
                        .map(|(f, label, selected)| {
                            let id = format!(
                                "agents-sp-{group}-filter-{}",
                                if f == Filter::Active { "active" } else { "all" }
                            );
                            self.filter_chip(id, label, selected, f, cx)
                        })
                        .collect();
                    let text: SharedString = if reading {
                        tr_format!("{count} · reading…", "{count} · lecture…").into()
                    } else {
                        count.into()
                    };
                    rows.push(
                        div()
                            .id(SharedString::from(format!("agents-sp-{group}")))
                            .flex()
                            .flex_wrap()
                            .min_w_0()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .child(icon(Lucide::MessagesSquare, cx))
                            .child(
                                div()
                                    .id(SharedString::from(format!("agents-sp-{group}-count")))
                                    .test_support()
                                    .role(gpui_kit::Role::Label)
                                    .aria_label(text.clone())
                                    .min_w_0()
                                    .w_full()
                                    .text_color(t.fg_soft)
                                    .child(text),
                            )
                            .children(chips)
                            .child(reload)
                            .into_any_element(),
                    );
                }
                Line::Note { text, alarming } => {
                    rows.push(pr_note(
                        &group,
                        i,
                        text,
                        if alarming { t.diag_warning } else { t.fg_muted },
                        cx,
                    ));
                }
                Line::Group { label, folded, .. } => {
                    let id = format!("agents-sp-{group}-group-{i}");
                    if folded {
                        let me = me.clone();
                        rows.push(row(
                            id,
                            Lucide::ChevronRight,
                            label,
                            None,
                            None,
                            Some(Box::new(move |_: &mut Window, cx: &mut App| {
                                me.update(cx, |this, cx| {
                                    this.set_discussion_filter(Filter::All, cx)
                                })
                                .ok();
                            })),
                            cx,
                        ));
                    } else {
                        rows.push(
                            div()
                                .id(SharedString::from(id))
                                .role(gpui_kit::Role::Heading)
                                .aria_label(SharedString::from(label.clone()))
                                .px(px(6.0))
                                .pt(px(4.0))
                                .text_role(typography::CAPTION, cx)
                                .text_color(t.fg_faint)
                                .child(label)
                                .into_any_element(),
                        );
                    }
                }
                Line::Thread {
                    id,
                    label,
                    status,
                    body,
                    url,
                    jump,
                    excerpt,
                    last,
                } => {
                    let open = expanded.contains(&id);
                    let copy = self.copy_button(
                        &format!("{group}-{id}"),
                        url,
                        tr(
                            "Copy the discussion link",
                            "Copier le lien de la discussion",
                        ),
                        cx,
                    );
                    let goto = match &jump {
                        ReviewJump::File(_) => {
                            let (me, key, id) = (me.clone(), key.clone(), id.clone());
                            Some(small(
                                SharedString::from(format!("agents-sp-{group}-open-{id}")),
                                Lucide::FileCode,
                                12.0,
                                tr(
                                    "Open this line in the session files",
                                    "Ouvrir cette ligne dans les fichiers de la session",
                                )
                                .into(),
                                move |_, cx| {
                                    me.update(cx, |this, cx| {
                                        this.open_thread(key.clone(), id.clone(), cx)
                                    })
                                    .ok();
                                },
                                cx,
                            ))
                        }
                        ReviewJump::Original { .. } => None,
                    };
                    let toggle = me.clone();
                    let toggled = id.clone();
                    let text: SharedString = label.into();
                    rows.push(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .child(
                                gpui_kit::base::Button::new(SharedString::from(format!(
                                    "agents-sp-{group}-thread-{id}"
                                )))
                                .accessibility_label(text.clone())
                                .focus_visible(move |d| {
                                    d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)])
                                })
                                .aria_description(SharedString::from(status))
                                .aria_expanded(open)
                                .flex_1()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(6.0))
                                .h(px(Control::LG.or((30.0, 6.0), cx).0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .hover(move |d| d.bg(t.chrome_hover))
                                .on_click(move |_, _, cx| {
                                    toggle
                                        .update(cx, |this, cx| {
                                            this.toggle_thread(toggled.clone(), cx)
                                        })
                                        .ok();
                                })
                                .child(icon(
                                    if open {
                                        Lucide::ChevronDown
                                    } else {
                                        Lucide::ChevronRight
                                    },
                                    cx,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_color(t.fg_soft)
                                        .child(text),
                                )
                                .child(muted(status, cx)),
                            )
                            .children(goto)
                            .child(copy)
                            .into_any_element(),
                    );
                    if !body.is_empty() {
                        rows.push(pr_note(&group, i * 4 + 10_000, body, t.fg_muted, cx));
                    }
                    if open {
                        if !excerpt.is_empty() {
                            let excerpt: SharedString = excerpt.into();
                            rows.push(
                                div()
                                    .id(SharedString::from(format!(
                                        "agents-sp-{group}-excerpt-{id}"
                                    )))
                                    .role(gpui_kit::Role::Label)
                                    .aria_label(excerpt.clone())
                                    .mx(px(6.0))
                                    .mb(px(4.0))
                                    .p(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(t.fills().field)
                                    .font_family(inser_ui::appearance::FONT_MONO)
                                    .text_size(typography::scaled(typography::size::XS, cx))
                                    .text_color(t.fg_soft)
                                    .child(excerpt)
                                    .into_any_element(),
                            );
                        }
                        if let ReviewJump::Original { why, .. } = jump {
                            rows.push(pr_note(
                                &group,
                                i * 4 + 10_001,
                                refusal_label(why),
                                t.fg_muted,
                                cx,
                            ));
                        }
                        if let Some(last) = last {
                            rows.push(pr_note(&group, i * 4 + 10_002, last, t.fg_muted, cx));
                        }
                    }
                }
                Line::General { id, label, url } => {
                    let copy = self.copy_button(
                        &format!("{group}-g{id}"),
                        url,
                        tr("Copy the comment link", "Copier le lien du commentaire"),
                        cx,
                    );
                    rows.push(row(
                        format!("agents-sp-{group}-general-{id}"),
                        Lucide::MessageCircle,
                        label,
                        Some(copy),
                        None,
                        None,
                        cx,
                    ));
                }
                Line::Verdict {
                    id,
                    label,
                    url,
                    blocking,
                } => {
                    let copy = self.copy_button(
                        &format!("{group}-v{id}"),
                        url,
                        tr("Copy the review link", "Copier le lien du verdict"),
                        cx,
                    );
                    rows.push(row(
                        format!("agents-sp-{group}-verdict-{id}"),
                        if blocking {
                            Lucide::TriangleAlert
                        } else {
                            Lucide::BadgeCheck
                        },
                        label,
                        Some(copy),
                        None,
                        None,
                        cx,
                    ));
                }
                Line::More { label } => rows.push(pr_note(&group, i, label, t.fg_muted, cx)),
            }
        }
        // US16 : la revue publique, séparée du brouillon privé.
        rows.extend(self.public_rows(&group, &key, cx));
        if let Some((text, error)) = message {
            rows.push(pr_note(
                &group,
                20_000,
                text,
                if error { t.danger } else { t.fg_muted },
                cx,
            ));
        }
        rows
    }
}

/// US16 : revue publique, réponse, résolution et réouverture (T081).
mod public;

#[cfg(test)]
mod tests;
