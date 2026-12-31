//! US11 · La pull request de la session dans la fiche (T061). La lecture part du dossier exact
//! de la session, jamais du dossier principal du projet. La fiche montre la PR retenue (choix
//! explicite, reçu de publication vérifié ou suggestion du worktree), son dépôt, sa source, sa
//! cible, sa révision et l'âge du dernier état ; elle propose les candidates qualifiées, la
//! liaison par URL ou numéro et le retrait local. Aucune action ne modifie GitHub.

use std::path::PathBuf;

use gpui_kit::AppContext as _;
use gpui_kit::component::input::{InputEvent, InputState};
use inser_core::session_panel::forge::{ForgeKind, glab::{Trouble, login_command, looks_like_gitlab}};
use inser_core::session_panel::pr_link::{
    ActiveLink, BranchSearch, ForgeRunner, ForgeState, ForgeStatus, ForgeTools, LinkOrigin, LinkReport,
    ForgeObservation, LinkRequest, LocalForge, Lookup, MAX_REPOS, ObservedForge, PAGE_SIZE, PrRef, PrSnapshot, PublishedLink,
    PublishedPr, Resolution, TaskPrLinks, gather_head, lookup_input, parse_pr_input, resolve,
    search_branch,
};

use super::*;

// ---------- libellés (logique pure) ----------

/// L'âge d'un état lu.
pub fn age_label(now_ms: i64, at_ms: i64) -> String {
    let seconds = (now_ms - at_ms).max(0) / 1000;
    match seconds {
        0..60 => tr("just now", "à l’instant").into(),
        60..3600 => tr_format!("{} min ago", "il y a {} min", seconds / 60),
        3600..86_400 => tr_format!("{} h ago", "il y a {} h", seconds / 3600),
        _ => tr_format!("{} d ago", "il y a {} j", seconds / 86_400),
    }
}

/// D'où vient la PR montrée.
pub fn origin_label(origin: LinkOrigin, saved: bool) -> &'static str {
    match (origin, saved) {
        (LinkOrigin::Manual, _) => tr("Linked manually", "Liée à la main"),
        (LinkOrigin::Published, false) => tr("Opened with Publish", "Ouverte par « Publier »"),
        (LinkOrigin::Published, true) => tr("Kept from Publish", "Retenue depuis « Publier »"),
        (LinkOrigin::Suggested, false) => tr(
            "Suggested by this worktree’s branch",
            "Suggérée par la branche de ce worktree",
        ),
        (LinkOrigin::Suggested, true) => tr(
            "Kept from this worktree’s branch",
            "Retenue depuis la branche de ce worktree",
        ),
    }
}

/// Dépôt de base et branche cible.
pub fn target_line(s: &PrSnapshot) -> String {
    tr_format!(
        "Repository {}/{} · into {}",
        "Dépôt {}/{} · vers {}",
        s.pr.owner,
        s.pr.repo,
        s.base_ref
    )
}

/// Source et révision de tête.
pub fn source_line(s: &PrSnapshot) -> String {
    tr_format!(
        "Source {} · revision {}",
        "Source {} · révision {}",
        s.source_label(),
        s.short_sha()
    )
}

/// L'âge du dernier état et le compte qui l'a lu ; un état ancien ne se modifie pas.
pub fn read_line(s: &PrSnapshot, fresh: bool, now_ms: i64) -> String {
    let age = age_label(now_ms, s.observed_at_ms);
    if fresh {
        tr_format!("Read {age} as {}", "Lue {age} avec {}", s.account)
    } else {
        tr_format!(
            "Last read {age} as {} · read-only",
            "Dernière lecture {age} avec {} · lecture seule",
            s.account
        )
    }
}

/// Une candidate : dépôt et numéro, source, révision.
pub fn candidate_label(s: &PrSnapshot) -> String {
    format!(
        "{} · {} · {}",
        s.pr.label(),
        s.source_label(),
        s.short_sha()
    )
}

/// US75 · La branche d'où vient une session en tête détachée.
pub fn origin_line(branch: &str) -> String {
    tr_format!(
        "This session started from branch {branch}",
        "Cette session vient de la branche {branch}"
    )
}

/// US75 · Les candidates viennent-elles de plusieurs dépôts de base ?
pub fn several_bases(list: &[PrSnapshot]) -> bool {
    let base = |s: &PrSnapshot| s.pr.label().rsplit_once('#').map(|(repo, _)| repo.to_lowercase());
    list.iter().any(|s| base(s) != base(&list[0]))
}

/// US75 · Une PR de la branche d'origine, à choisir : dépôt et numéro, titre, état et dépôt
/// source (`propriétaire/dépôt`), aussi dans le nom accessible.
pub fn branch_candidate_texts(s: &PrSnapshot, several_bases: bool) -> (String, String, String) {
    let pr = s.pr.label();
    let title = s.title.trim();
    let state = pr_state(&s.state, s.is_draft);
    let source = match (&s.head_owner, &s.head_repo) {
        (Some(owner), Some(repo)) => format!("{owner}/{repo}"),
        _ => "?".into(),
    };
    let head = if title.is_empty() { pr.clone() } else { title.to_owned() };
    // La fiche est étroite : le titre d'abord, puis le numéro et l'état, qui distinguent deux PR
    // d'une même branche. Quand la liste mêle plusieurs dépôts de base, le dépôt remplace le
    // numéro seul : deux PR peuvent y porter le même. Le nom accessible dit toujours tout.
    let number = if several_bases { pr.clone() } else { format!("{}{}", s.pr.kind().mark(), s.pr.number) };
    let detail = format!("{number} · {state} · {source}");
    let label = tr_format!("{pr} {title} · {state} · source {source}", "{pr} {title} · {state} · source {source}");
    (label, head, detail)
}

/// US75 · Aucune PR de la branche d'origine dans les dépôts lus.
pub fn branch_empty_line(branch: &str) -> String {
    tr_format!(
        "No pull request found for {branch} in the repositories searched",
        "Aucune pull request trouvée pour {branch} dans les dépôts consultés"
    )
}

/// US75 · La recherche s'est arrêtée à sa borne.
pub fn branch_bounded_line() -> String {
    tr_format!(
        "Search limited to {MAX_REPOS} repositories and {PAGE_SIZE} results per search: other pull requests may exist",
        "Recherche limitée à {MAX_REPOS} dépôts et {PAGE_SIZE} résultats par recherche : d’autres pull requests peuvent exister"
    )
}

/// US75 · Un dépôt a refusé l'accès, un autre a répondu.
pub fn branch_refused_line(error: &str) -> String {
    tr_format!(
        "GitHub access denied for some repositories: {error}",
        "Accès à GitHub refusé pour certains dépôts : {error}"
    )
}

/// Ce que dit la dernière lecture, quand elle ne montre rien d'autre.
pub fn status_line(status: &ForgeStatus, reading: bool) -> Option<String> {
    match status {
        ForgeStatus::Pending if reading => Some(tr("Reading GitHub…", "Lecture de GitHub…").into()),
        ForgeStatus::Pending | ForgeStatus::Fresh => None,
        ForgeStatus::Empty => Some(
            tr(
                "No pull request found for this session",
                "Aucune pull request trouvée pour cette session",
            )
            .into(),
        ),
        ForgeStatus::Unavailable(e) => Some(tr_format!(
            "GitHub unavailable: {e}",
            "GitHub indisponible : {e}"
        )),
        ForgeStatus::Forbidden(e) => Some(tr_format!(
            "GitHub access denied: {e}",
            "Accès à GitHub refusé : {e}"
        )),
    }
}

/// Tests de la fiche : une forge simulée répond à `gh` et `git` (aucun `Core`, aucun programme).
#[cfg(test)]
#[derive(Clone)]
pub(super) struct TestForge(pub(super) std::sync::Arc<dyn ForgeRunner>);

#[cfg(test)]
impl gpui_kit::Global for TestForge {}

/// Lance une lecture de la liaison : `LocalForge` sur le runtime de `Core` (la forge simulée en
/// test).
pub(super) fn forge_read<T, Fut>(
    cx: &App,
    local: impl ForgeRunner + 'static,
    read: impl FnOnce(std::sync::Arc<dyn ForgeRunner>) -> Fut,
) -> futures::future::LocalBoxFuture<'static, T>
where
    T: Send + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
{
    #[cfg(test)]
    if let Some(forge) = cx.try_global::<TestForge>() {
        return Box::pin(cx.background_executor().spawn(forge::keep(read(forge.0.clone()))));
    }
    let read = forge::keep(read(std::sync::Arc::new(local)));
    Box::pin(inser_ui::core::run(cx, move |_| read))
}

/// Consommer les têtes au fil des réponses, même si la lecture reste ensuite
/// suspendue. Le dernier signal précède toujours la remise du résultat complet.
pub(super) fn forge_heads<T, Fut>(
    cx: &mut App,
    local: impl ForgeRunner + 'static,
    read: impl FnOnce(std::sync::Arc<dyn ForgeRunner>, inser_core::Sink<String>) -> Fut,
    observe: impl Fn(&str, &mut App) + 'static,
) -> Task<T>
where
    T: Send + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
{
    forge_observations(cx, |cx, sink| forge_read(cx, local, |runner| read(runner, sink)), move |head, cx| observe(&head, cx))
}

fn forge_observations<T, O>(
    cx: &mut App,
    read: impl FnOnce(&App, inser_core::Sink<O>) -> futures::future::LocalBoxFuture<'static, T>,
    observe: impl Fn(O, &mut App) + 'static,
) -> Task<T>
where
    T: Send + 'static,
    O: Send + 'static,
{
    use futures::StreamExt as _;
    let (sink, mut heads) = inser_ui::core::sink_channel::<O>();
    let result = read(cx, sink);
    cx.spawn(async move |cx| {
        let (_, result) = futures::join!(async {
            while let Some(head) = heads.next().await {
                cx.update(|cx| observe(head, cx));
            }
        }, result);
        result
    })
}

/// Une lecture multi-dépôts peut rester suspendue après une première
/// réponse pertinente, même quand aucun lien ne sera finalement choisi.
fn forge_links<T, Fut>(
    cx: &mut App, store: Entity<AgentsStore>, scope: inser_agents::store::PrHeadRead,
    read: impl FnOnce(ObservedForge) -> Fut,
) -> Task<T>
where
    T: Send + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
{
    observe_forge(cx, store, scope, |cx, observations| {
        forge_read(cx, LocalForge, move |runner| read(ObservedForge { runner, observations }))
    })
}

pub(super) fn observe_forge<T: Send + 'static>(
    cx: &mut App, store: Entity<AgentsStore>, scope: inser_agents::store::PrHeadRead,
    read: impl FnOnce(&App, inser_core::Sink<ForgeObservation>) -> futures::future::LocalBoxFuture<'static, T>,
) -> Task<T> {
    forge_observations(cx, read,
        move |signal, cx| match signal {
            ForgeObservation::Account(account) => scope.observe_account(store.read(cx), &account),
            ForgeObservation::Head(pr, account, head) => scope.observe_link(store.read(cx), &pr, &account, &head, cx),
        })
}

/// Le programme `gh` réel avec le runtime de `Core`, les doubles en démo, sinon aucune lecture.
pub(super) fn forge_tools(cx: &App) -> Option<ForgeTools> {
    #[cfg(test)]
    if cx.has_global::<TestForge>() {
        return Some(ForgeTools::default());
    }
    if !cx.has_global::<CoreHandle>() {
        return None;
    }
    if current_harness_client(cx).is_some_and(|client| client.mock().is_some()) {
        ForgeTools::demo()
    } else {
        Some(ForgeTools::default())
    }
}

// ---------- état de la carte ----------

/// Ce que la carte sait de la PR de sa session.
#[derive(Default)]
pub(super) struct LinkCard {
    /// Le champ ou les résultats viennent de s’ouvrir : la fiche défile jusqu’à eux, une fois.
    reveal: bool,
    /// Ce que le profil garde ; `Err` : illisible, rien n'est réécrit.
    pub(super) saved: Option<Result<TaskPrLinks, String>>,
    pub(super) save_error: Option<String>,
    pub(super) published: Option<PublishedPr>,
    pub(super) report: Option<LinkReport>,
    pub(super) reading: bool,
    profile: String,
    pub(super) editing: bool,
    editor: Option<(Entity<InputState>, Subscription)>,
    /// Candidates d'un numéro seul, à choisir.
    pub(super) picked: Option<Vec<PrSnapshot>>,
    pub(super) looking: bool,
    query: Option<String>,
    /// Résultat de la dernière action ; vrai : une erreur.
    pub(super) message: Option<(String, bool)>,
    /// US13 : discussions des PR liées et lues maintenant.
    pub(super) discussions: super::pr_discussions::Discussions,
    /// US14 : la correction en préparation (sélection, lectures, proposition).
    pub(super) correction: super::pr_correction::CorrectionCard,
    /// US14 : la surface centrée de la correction (ses lignes du rendu, son clavier).
    pub(super) correction_surface: super::pr_correction::Surface,
    /// Une seule section ouverte. Les choix en cours des autres PR restent propres à la fiche.
    pub(super) other_corrections: Vec<super::pr_correction::CorrectionCard>,
    pub(super) follow_serial: u64,
    /// La lecture du lien (`link_serial`) après laquelle s'ouvre le récapitulatif de cette PR.
    pub(super) review_next: Option<(u64, String)>,
    /// US75 : la branche d'origine du worktree de la session (`task.created`), si elle est sûre.
    pub(super) origin: Option<String>,
    /// US75 : la dernière lecture a trouvé le dossier en tête détachée.
    pub(super) detached: bool,
    /// US75 : la recherche des PR de la branche d'origine ; ses candidates sont dans `picked`.
    pub(super) branch: Option<BranchState>,
    /// US75 : le texte qui a demandé d'actualiser parce que le compte GitHub a changé. Une fois
    /// l'actualisation faite, il est retiré s'il est encore le message affiché, lui seul.
    pub(super) account_notice: Option<String>,
}

/// US75 · La recherche des PR de la branche d'origine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BranchState {
    /// Lancée (tant que `looking`).
    Searching,
    /// Terminée : ses remarques (texte, erreur), borne et refus partiel.
    Done(Vec<(String, bool)>),
}

impl LinkCard {
    pub(super) fn busy(&self) -> bool {
        self.reading || self.looking
    }

    /// Retire le champ de liaison (tests).
    #[cfg(test)]
    pub(super) fn drop_editor(&mut self) {
        self.editor = None;
    }

    /// Le champ de liaison, s'il existe (tests).
    #[cfg(test)]
    pub(super) fn editor_input(&self) -> Option<Entity<InputState>> {
        self.editor.as_ref().map(|(input, _)| input.clone())
    }

    /// Un GitLab non lu, à en juger par son nom. D'un autre hébergeur (Bitbucket, Gitea…), la fiche ne dit rien
    /// tant que l'utilisateur ne demande rien.
    fn unread_gitlab(&self) -> bool {
        self.report.as_ref().and_then(|r| r.unread.as_ref()).is_some_and(|(host, _)| looks_like_gitlab(host))
    }

    /// La forge dont parle la fiche : celle de la PR liée, sinon celle des remotes lus.
    pub(super) fn forge_kind(&self) -> ForgeKind {
        let saved = self.saved.as_ref().and_then(|s| s.as_ref().ok()).and_then(|s| s.links.last());
        let published = self.published.as_ref().and_then(|p| match &p.link {
            PublishedLink::Pull(pr) => Some(pr),
            _ => None,
        });
        match (saved.map(|l| &l.pr).or(published), &self.report) {
            (Some(pr), _) => pr.kind(),
            (None, Some(report)) if report.host.is_some() || self.unread_gitlab() => ForgeKind::GitLab,
            _ => ForgeKind::GitHub,
        }
    }

    /// La première lecture court encore : ni la forge, ni une PR déjà ouverte ne sont connues.
    pub(super) fn unknown_yet(&self) -> bool {
        self.reading && self.report.is_none() && self.resolution().active.is_empty()
    }

    pub(super) fn resolution(&self) -> Resolution {
        let empty = TaskPrLinks::default();
        let saved = match &self.saved {
            Some(Ok(saved)) => saved,
            _ => &empty,
        };
        resolve(saved, self.published.as_ref(), self.report.as_ref())
    }
}

/// Ce que donne une saisie de liaison.
enum Entered {
    Choose(Box<PrSnapshot>),
    Pick(Vec<PrSnapshot>),
    Refused(String),
}

pub(super) fn pr_note(
    group: &str,
    index: usize,
    text: impl Into<SharedString>,
    color: gpui_kit::Rgba,
    cx: &App,
) -> AnyElement {
    let text = text.into();
    div()
        .id(SharedString::from(format!(
            "agents-sp-pr-{group}-note-{index}"
        )))
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .px(px(6.0))
        .pb(px(4.0))
        .text_role(typography::CAPTION, cx)
        .text_color(color)
        .child(text)
        .test_support()
        .into_any_element()
}

/// Le nom accessible de la puce d'état de la PR.
pub fn state_chip_label(state: &str) -> String {
    tr_format!("Pull request state: {state}", "État de la pull request : {state}")
}

/// La puce d'état (ouverte, fusionnée…) : visible et lue comme un état par l'arbre
/// d'accessibilité, avec un identifiant stable.
fn state_chip(index: usize, state: &'static str, cx: &App) -> AnyElement {
    div()
        .id(SharedString::from(format!("agents-sp-pr-{index}-state")))
        .role(gpui_kit::Role::Status)
        .aria_label(SharedString::from(state_chip_label(state)))
        .flex_none()
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(cx.tokens().fg_muted)
        .child(state)
        .test_support()
        .into_any_element()
}

/// Le nom accessible de la rangée de la PR (`propriétaire/dépôt#n titre`) et son texte visible,
/// `#n titre · propriétaire/dépôt` : le numéro et le titre d'abord, pour qu'un nom de dépôt long,
/// coupé en fin de rangée, ne les masque pas dans une fiche étroite (GH4, R2). Le dépôt reste
/// aussi sur la ligne « Dépôt … » de la fiche.
pub fn title_texts(pr: &PrRef, title: Option<&str>) -> (String, String) {
    let repo = format!("{}/{}", pr.owner, pr.repo);
    match title {
        Some(title) => (format!("{} {title}", pr.label()), format!("{}{} {title} · {repo}", pr.kind().mark(), pr.number)),
        None => (pr.label(), format!("{}{} · {repo}", pr.kind().mark(), pr.number)),
    }
}

/// La rangée de la PR (icône, texte visible `visible`, puce d'état, `actions`) ; `label` : son
/// nom accessible complet, `propriétaire/dépôt#n titre` ; `chip` :
/// `(état, phase de fusion)`. Une puce courte (ouverte, brouillon…) reste à côté du titre ; celle
/// d'une phase de fusion, plus longue, passe sous le titre pour ne pas le masquer (GH3, N5).
fn title_rows(
    index: usize,
    label: SharedString,
    visible: SharedString,
    chip: Option<(&'static str, bool)>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Vec<AnyElement> {
    let t = *cx.tokens();
    let (beside, below) = match chip {
        Some((state, true)) => (None, Some(state)),
        Some((state, false)) => (Some(state), None),
        None => (None, None),
    };
    let row = div()
        .id(SharedString::from(format!("agents-sp-pr-{index}")))
        .flex()
        .h(px(Control::LG.or((30.0, 6.0), cx).0))
        .min_w_0()
        .items_center()
        .gap(px(8.0))
        .px(px(6.0))
        .child(icon(Lucide::GitPullRequest, cx))
        .child(
            div()
                .id(SharedString::from(format!("agents-sp-pr-{index}-text")))
                .role(gpui_kit::Role::Label)
                .aria_label(label)
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(t.fg_soft)
                .child(visible)
                .test_support(),
        )
        .children(beside.map(|state| state_chip(index, state, cx)))
        .children(actions)
        .into_any_element();
    let mut rows = vec![row];
    rows.extend(below.map(|state| {
        // Alignée sur le titre : marge, icône et écart de la rangée.
        div()
            .id(SharedString::from(format!("agents-sp-pr-{index}-state-line")))
            .flex()
            .min_w_0()
            .pl(px(28.0))
            .pr(px(6.0))
            .pb(px(2.0))
            .child(state_chip(index, state, cx))
            .into_any_element()
    }));
    rows
}

impl SessionPanelView {
    /// Le reçu de publication de la tâche, tel que la colonne l'a lu au journal.
    fn published_of(&self, task_id: &str, cx: &App) -> Option<PublishedPr> {
        AgentsStore::published_pr(
            slot_of(&self.actions.read(cx).slots, task_id)
                .published
                .as_ref(),
        )
    }

    /// Le dossier exact de la session (worktree, ou projet si elle travaille sur place).
    pub(super) fn session_folder(&self) -> Option<String> {
        match &self.card.as_ref()?.folder {
            Load::Ready { value } => Some(value.clone()),
            _ => None,
        }
    }

    // Une carte fermée puis rouverte avec le même identifiant reste une autre lecture.
    pub(super) fn link_current(&self, serial: u64, cx: &App) -> bool {
        let Some(card) = self.card.as_ref() else {
            return false;
        };
        if serial != self.link_serial || card.remote {
            return false;
        }
        let store = self.store.read(cx);
        card.epoch == store.epoch
            && self.task(store) == Some(card.task_id.as_str())
            && card.link.profile == store.draft_profile()
            && card.link.saved.as_ref() == Some(&store.pr_links(&card.task_id, cx))
            && card.link.published == self.published_of(&card.task_id, cx)
    }

    // Une autre fenêtre peut avoir délié la PR ou reçu une lecture plus récente.
    // Ne pas relancer la forge sur notification du cache (boucle entre fenêtres).
    pub(super) fn sync_link_choice(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let Some(saved) = &card.link.saved else {
            return;
        };
        let store = self.store.read(cx);
        if store.epoch != card.epoch || store.draft_profile() != card.link.profile {
            self.release_card(cx);
            self.link_serial += 1;
            return;
        }
        let latest = store.pr_links(&card.task_id, cx);
        if *saved != latest {
            self.link_serial += 1;
            card.link.saved = Some(latest);
            card.link.save_error = None;
            card.link.report = None;
            card.link.reading = false;
            card.link.looking = false;
            card.link.picked = None;
            card.link.branch = None;
            card.link.message = None;
        }
    }

    /// Relit le choix gardé, le reçu et la forge : à l'ouverture, sur « Actualiser » et quand un
    /// nouveau reçu arrive.
    pub(super) fn read_links(&mut self, cx: &mut Context<Self>) {
        self.speak();
        let Some(card) = &self.card else { return };
        if card.remote {
            return;
        }
        let task_id = card.task_id.clone();
        // GitHub n'est lu que pour un projet de cette machine ; le reste vient du profil et du journal.
        let readable = Self::local(cx) && self.project(&task_id, cx).is_some();
        let folder = self.session_folder();
        let saved = self.store.read(cx).pr_links(&task_id, cx);
        let published = self.published_of(&task_id, cx);
        let request = match &saved {
            Ok(saved) => saved.request(folder, published.clone()),
            // Illisible : seul le compte est lu, aucune suggestion ne remplace le choix perdu.
            Err(_) => LinkRequest {
                folder,
                ..LinkRequest::default()
            },
        };
        let tools = forge_tools(cx).filter(|_| readable);
        let Some(card) = &mut self.card else { return };
        let link = &mut card.link;
        // Une lecture faite pour un autre reçu ne s'applique plus à celui-ci.
        if link.published != published {
            link.report = None;
        }
        link.saved = Some(saved);
        link.published = published;
        link.profile = self.store.read(cx).draft_profile();
        self.link_serial += 1;
        let generation = self.link_serial;
        link.looking = false;
        link.picked = None;
        link.branch = None;
        let Some(tools) = tools else {
            link.reading = false;
            cx.notify();
            return;
        };
        link.reading = true;
        let store = self.store.clone();
        let actions = self.actions.clone();
        let scope = store.read(cx).pr_head_read(&task_id);
        let epoch = card.epoch;
        let published = link.published.clone();
        let choice = link.saved.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let now = inser_agents::now_ms();
        let read = forge_links(cx, store.clone(), scope.clone(), move |runner| async move {
            gather_head(&runner, &tools, &request, now).await
        });
        cx.spawn(async move |this, cx| {
            let (report, detached) = read.await;
            // Une fermeture ou un changement de fiche retire le droit de mettre à jour le
            // cache, sans effacer une observation de la liaison d’origine.
            let current = cx.update(|cx| {
                let s = store.read(cx);
                if s.epoch != epoch || !scope.choice_current(s) {
                    return false;
                }
                if this.upgrade().is_some_and(|v| v.read(cx).link_current(generation, cx)) {
                    return true;
                }
                if let Some(before) = choice
                    && AgentsStore::published_pr(slot_of(&actions.read(cx).slots, &task_id).published.as_ref()) == published
                {
                    store.update(cx, |s, cx| scope.observe_links(s, &before, published.as_ref(), &report, cx));
                }
                false
            });
            if !current { return; }
            let _ = this.update(cx, |this, cx| {
                let observed = this
                    .store
                    .update(cx, |s, cx| s.save_pr_resolution(&task_id, published.as_ref(), &report, cx));
                let Some(card) = this.card.as_mut() else {
                    return;
                };
                // L'actualisation demandée est faite, avec le compte courant.
                let notice = card.link.account_notice.take();
                if notice.is_some() && card.link.message.as_ref().map(|(text, _)| text) == notice.as_ref() {
                    card.link.message = None;
                }
                card.link.save_error = observed.as_ref().err().cloned();
                if let Ok(saved) = observed {
                    card.link.saved = Some(Ok(saved));
                }
                // Une lecture sans suggestion (choix, retrait) ne dit rien de la tête : la
                // dernière vue reste.
                if report.suggestion.is_some() {
                    card.link.detached = detached;
                }
                card.link.report = Some(report);
                card.link.reading = false;
                cx.notify();
                this.refresh_known_discussions(cx);
                // US14 : « Actualiser la pull request » attendait cette relecture explicite.
                this.correction_link_read(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Retient une PR qualifiée pour la session.
    pub(super) fn choose_link(&mut self, snapshot: PrSnapshot, origin: LinkOrigin, cx: &mut Context<Self>) {
        forge::speak(snapshot.pr.kind());
        if !self.link_current(self.link_serial, cx) {
            return;
        }
        let Some(card) = &mut self.card else { return };
        self.link_serial += 1;
        let task_id = card.task_id.clone();
        card.link.looking = false;
        card.link.reading = false;
        let result = self
            .store
            .update(cx, |s, cx| s.choose_pr(&task_id, &snapshot, origin, cx));
        let Some(card) = &mut self.card else { return };
        let link = &mut card.link;
        match result {
            Ok(saved) => {
                link.saved = Some(Ok(saved));
                link.save_error = None;
                link.picked = None;
                link.branch = None;
                link.editing = false;
                link.editor = None;
                // La PR vient d'être lue : son état est frais.
                if let Some(report) = &mut link.report {
                    report.links.retain(|(pr, _)| !pr.same(&snapshot.pr));
                    report
                        .links
                        .push((snapshot.pr.clone(), Lookup::Found(snapshot.clone())));
                }
                link.message = Some((
                    tr_format!(
                        "{} linked to this session",
                        "{} liée à cette session",
                        snapshot.pr.label()
                    ),
                    false,
                ));
            }
            Err(e) => link.message = Some((e, true)),
        }
        cx.notify();
    }

    /// Retrait local : la PR n'est ni fermée ni modifiée sur GitHub.
    pub(super) fn unlink(&mut self, pr: PrRef, cx: &mut Context<Self>) {
        forge::speak(pr.kind());
        if !self.link_current(self.link_serial, cx) {
            return;
        }
        let Some(card) = &mut self.card else { return };
        self.link_serial += 1;
        let task_id = card.task_id.clone();
        card.link.looking = false;
        card.link.reading = false;
        let result = self
            .store
            .update(cx, |s, cx| s.unlink_pr(&task_id, &pr, cx));
        let Some(card) = &mut self.card else { return };
        card.link.message = Some(match result {
            Ok(saved) => {
                card.link.saved = Some(Ok(saved));
                card.link.save_error = None;
                (
                    tr_format!(
                        "{} is no longer linked to this session. Nothing changed on GitHub.",
                        "{} n’est plus liée à cette session. Rien n’a changé sur GitHub.",
                        pr.label()
                    ),
                    false,
                )
            }
            Err(e) => (e, true),
        });
        cx.notify();
    }

    pub(super) fn set_link_editing(&mut self, editing: bool, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.link.editing = editing;
            card.link.reveal = editing;
            card.link.query = None;
            card.link.picked = None;
            card.link.branch = None;
            card.link.message = None;
            if !editing {
                if card.link.looking {
                    self.link_serial += 1;
                    card.link.looking = false;
                }
                card.link.editor = None;
            }
            cx.notify();
        }
    }

    /// Le champ de liaison a besoin de la fenêtre : il naît au rendu, avec le focus.
    pub(super) fn ensure_link_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        if !card.link.editing || card.link.editor.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr(
                "PR URL, owner/repo#12 or 12",
                "URL de PR, propriétaire/dépôt#12 ou 12",
            ))
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| {
            match e {
                InputEvent::PressEnter { .. } => this.submit_link(cx),
                InputEvent::Change => {
                    if let Some(card) = &mut this.card {
                        // GPUI peut notifier le même texte après validation par Entrée.
                        if card.link.editor.as_ref().is_some_and(|(input, _)| {
                            card.link.query.as_deref() == Some(input.read(cx).value().as_str())
                        }) {
                            return;
                        }
                        card.link.query = None;
                        if card.link.looking {
                            this.link_serial += 1;
                            card.link.looking = false;
                        }
                        card.link.picked = None;
                        // US75 : la saisie remplace la recherche par branche (titre, absence).
                        card.link.branch = None;
                        card.link.message = None;
                        cx.notify();
                    }
                }
                _ => {}
            }
        });
        card.link.editor = Some((input, events));
    }

    /// Lit la saisie : une PR qualifiée est retenue, un numéro seul fait choisir dépôt et source.
    fn submit_link(&mut self, cx: &mut Context<Self>) {
        self.speak();
        let folder = self.session_folder().map(PathBuf::from);
        if !self.link_current(self.link_serial, cx) {
            return;
        }
        let tools = forge_tools(cx).filter(|_| {
            Self::local(cx)
                && self
                    .card
                    .as_ref()
                    .is_some_and(|card| self.project(&card.task_id, cx).is_some())
        });
        let Some(card) = &mut self.card else { return };
        if !card.link.editing || card.link.busy() {
            return;
        }
        let Some((input, _)) = &card.link.editor else {
            return;
        };
        let text = input.read(cx).value().to_string();
        card.link.query = Some(text.clone());
        // US75 : une saisie validée n'est jamais montrée sous la branche d'origine, ni les
        // candidates de cette branche comme celles de la saisie (champ vide ou refusé compris).
        if card.link.branch.take().is_some() {
            card.link.picked = None;
        }
        let input = match parse_pr_input(&text) {
            Ok(input) => input,
            Err(refusal) => {
                card.link.message = Some((refusal.text(), true));
                cx.notify();
                return;
            }
        };
        let Some(tools) = tools else {
            card.link.message = Some((
                tr(
                    "GitHub can’t be read from this window",
                    "GitHub n’est pas lisible depuis cette fenêtre",
                )
                .into(),
                true,
            ));
            cx.notify();
            return;
        };
        let task_id = card.task_id.clone();
        self.link_serial += 1;
        let generation = self.link_serial;
        card.link.looking = true;
        card.link.picked = None;
        card.link.message = None;
        let now = inser_agents::now_ms();
        let store = self.store.clone();
        let scope = store.read(cx).pr_head_read(&task_id);
        let read = forge_links(cx, store, scope, move |runner| async move {
            lookup_input(&runner, &tools, folder, &input, now).await
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if !this.link_current(generation, cx) {
                    return;
                }
                let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id) else {
                    return;
                };
                card.link.looking = false;
                if !card.link.editing
                    || !card
                        .link
                        .editor
                        .as_ref()
                        .is_some_and(|(input, _)| input.read(cx).value().as_str() == text)
                {
                    cx.notify();
                    return;
                }
                let entered = match result {
                    Ok(Lookup::Found(s)) => Entered::Choose(Box::new(s)),
                    Ok(Lookup::Candidates(list)) => Entered::Pick(list),
                    Ok(Lookup::Empty) => Entered::Refused(
                        tr("No pull request found", "Aucune pull request trouvée").into(),
                    ),
                    Ok(Lookup::Unavailable(e)) => Entered::Refused(tr_format!(
                        "GitHub unavailable: {e}",
                        "GitHub indisponible : {e}"
                    )),
                    Ok(Lookup::Forbidden(e)) => Entered::Refused(tr_format!(
                        "GitHub access denied: {e}",
                        "Accès à GitHub refusé : {e}"
                    )),
                    Err(refusal) => Entered::Refused(refusal.text()),
                };
                match entered {
                    Entered::Choose(s) => this.choose_link(*s, LinkOrigin::Manual, cx),
                    Entered::Pick(list) => {
                        card.link.picked = Some(list);
                        card.link.reveal = true;
                        cx.notify();
                    }
                    Entered::Refused(e) => {
                        card.link.message = Some((e, true));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// US75 · « Lier la PR de cette branche… » : cherche les PR de la branche d'origine dans les
    /// dépôts des remotes, puis fait toujours choisir, même pour une seule. Une réponse arrivée
    /// après un changement de session, de choix ou de profil est ignorée.
    fn search_origin(&mut self, cx: &mut Context<Self>) {
        self.speak();
        let folder = self.session_folder().map(PathBuf::from);
        if !self.link_current(self.link_serial, cx) {
            return;
        }
        let tools = forge_tools(cx).filter(|_| {
            Self::local(cx)
                && self
                    .card
                    .as_ref()
                    .is_some_and(|card| self.project(&card.task_id, cx).is_some())
        });
        let Some(card) = &mut self.card else { return };
        let Some(branch) = card.link.origin.clone().filter(|_| card.link.detached) else {
            return;
        };
        if card.link.busy() {
            return;
        }
        let Some(tools) = tools else {
            card.link.message = Some((
                tr(
                    "GitHub can’t be read from this window",
                    "GitHub n’est pas lisible depuis cette fenêtre",
                )
                .into(),
                true,
            ));
            cx.notify();
            return;
        };
        let task_id = card.task_id.clone();
        self.link_serial += 1;
        let generation = self.link_serial;
        card.link.looking = true;
        card.link.picked = None;
        card.link.branch = Some(BranchState::Searching);
        card.link.message = None;
        let now = inser_agents::now_ms();
        let wanted = branch.clone();
        let store = self.store.clone();
        let scope = store.read(cx).pr_head_read(&task_id);
        let read = forge_links(cx, store, scope, move |runner| async move {
            search_branch(&runner, &tools, folder, &wanted, now).await
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if !this.link_current(generation, cx) {
                    return;
                }
                let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id) else {
                    return;
                };
                let link = &mut card.link;
                link.looking = false;
                // Un autre compte que celui du rapport : rien de cette recherche ne rejoint la
                // fiche. Le rapport est invalidé comme sur un changement de choix (`sync_link_choice`)
                // et l'actualisation le relit avec le compte courant.
                let changed = match &result {
                    Ok(found) => found.account.as_ref().filter(|account| {
                        link.report.as_ref().and_then(|r| r.forge.account()) != Some(account.as_str())
                    }),
                    Err(_) => None,
                };
                if let Some(account) = changed {
                    link.message = Some((
                        tr_format!(
                            "The GitHub account changed since this panel was read (now {account}). Nothing was linked: refresh the panel.",
                            "Le compte GitHub a changé depuis la lecture de la fiche (maintenant {account}). Rien n’a été lié : actualise le panneau."
                        ),
                        true,
                    ));
                    link.account_notice = link.message.as_ref().map(|(text, _)| text.clone());
                    link.report = None;
                    link.reading = false;
                    link.picked = None;
                    link.branch = None;
                    this.link_serial += 1;
                    cx.notify();
                    return;
                }
                let mut notes = Vec::new();
                match result {
                    Ok(BranchSearch { lookup, refused, bounded, .. }) => {
                        match lookup {
                            Lookup::Candidates(list) => link.picked = Some(list),
                            // `search_branch` ne retient jamais une PR d'office.
                            Lookup::Found(s) => link.picked = Some(vec![s]),
                            Lookup::Empty => {
                                notes.push((branch_empty_line(&branch), false));
                                // Le champ d'URL reste le recours.
                                link.editing = true;
                            }
                            Lookup::Unavailable(e) => notes.push((
                                tr_format!("GitHub unavailable: {e}", "GitHub indisponible : {e}"),
                                true,
                            )),
                            Lookup::Forbidden(e) => notes.push((
                                tr_format!(
                                    "GitHub access denied: {e}",
                                    "Accès à GitHub refusé : {e}"
                                ),
                                true,
                            )),
                        }
                        if let Some(e) = refused {
                            notes.push((branch_refused_line(&e), true));
                        }
                        if bounded {
                            notes.push((branch_bounded_line(), false));
                        }
                    }
                    Err(refusal) => notes.push((refusal.text(), true)),
                }
                link.branch = Some(BranchState::Done(notes));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// La commande qui reconnecte `glab` à cet hôte, à copier.
    fn login_row(&mut self, host: &str, cx: &mut Context<Self>) -> AnyElement {
        let command = login_command(host);
        let copy = self.copy_button("pr-login", command.clone(), tr("Copy the sign-in command", "Copier la commande de connexion"), cx);
        row("agents-sp-pr-login", Lucide::Terminal, command, Some(copy), None, None, cx)
    }

    fn active_rows(
        &mut self,
        index: usize,
        active: &ActiveLink,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let generation = self.link_serial;
        let snapshot = active.snapshot.as_ref();
        let merge_state = self.squash_chip_for(&active.pr);
        let url = snapshot.map_or_else(|| active.pr.url(), |s| s.url.clone());
        let copy = self.copy_button(
            &format!("pr-{index}"),
            url,
            tr(
                "Copy pull request URL",
                "Copier l'adresse de la pull request",
            ),
            cx,
        );
        let me = cx.entity().downgrade();
        let keep = snapshot.filter(|_| !active.saved).cloned().map(|snap| {
            let (me, origin) = (me.clone(), active.origin);
            small(
                SharedString::from(format!("agents-sp-pr-keep-{index}")),
                Lucide::Pin,
                12.0,
                tr("Keep this link", "Garder cette liaison").into(),
                move |_, cx| {
                    me.update(cx, |this, cx| {
                        if this.link_current(generation, cx) {
                            this.choose_link(snap.clone(), origin, cx);
                        }
                    })
                    .ok();
                },
                cx,
            )
        });
        let unlink = {
            let pr = active.pr.clone();
            small(
                SharedString::from(format!("agents-sp-pr-unlink-{index}")),
                Lucide::X,
                12.0,
                tr(
                    "Unlink from this session (GitHub is not changed)",
                    "Délier de cette session (GitHub n’est pas modifié)",
                )
                .into(),
                move |_, cx| {
                    me.update(cx, |this, cx| {
                        if this.link_current(generation, cx) {
                            this.unlink(pr.clone(), cx);
                        }
                    })
                    .ok();
                },
                cx,
            )
        };
        let title = snapshot.map(|s| s.title.trim()).filter(|t| !t.is_empty());
        let (label, visible) = title_texts(&active.pr, title);
        let chip = snapshot.map(|s| match merge_state {
            Some(phase) => (phase, true),
            None => (pr_state(&s.state, s.is_draft), false),
        });
        let actions = keep.into_iter().chain([unlink, copy]).collect();
        let mut rows = title_rows(index, label.into(), visible.into(), chip, actions, cx);
        // Fusionnée : le reçu suffit. Sans lui (fusion faite ailleurs), la cible et la source.
        if self.merged(active) {
            if let Some(s) = snapshot.filter(|_| !self.squash_told(active)) {
                rows.push(pr_note("active", index * 5 + 1, target_line(s), t.fg_muted, cx));
                rows.push(pr_note("active", index * 5 + 2, source_line(s), t.fg_muted, cx));
            }
            return rows;
        }
        rows.extend([
            pr_note(
                "active",
                index * 5,
                origin_label(active.origin, active.saved),
                t.fg_muted,
                cx,
            ),
        ]);
        match snapshot {
            Some(s) => {
                rows.push(pr_note(
                    "active",
                    index * 5 + 1,
                    target_line(s),
                    t.fg_muted,
                    cx,
                ));
                rows.push(pr_note(
                    "active",
                    index * 5 + 2,
                    source_line(s),
                    t.fg_muted,
                    cx,
                ));
                rows.push(pr_note(
                    "active",
                    index * 5 + 3,
                    read_line(s, active.fresh, now),
                    t.fg_muted,
                    cx,
                ));
            }
            None => rows.push(pr_note(
                "active",
                index * 5 + 4,
                tr("Not read yet", "Pas encore lue"),
                t.fg_muted,
                cx,
            )),
        }
        rows
    }

    /// La section « Pull request » : PR retenue, candidates, état de la lecture, liaison.
    /// `readable` : un projet de cette machine, dont GitHub peut être lu.
    pub(super) fn pull_requests(
        &mut self,
        task_id: &str,
        readable: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Le reçu peut arriver après l'ouverture : il relance la lecture.
        let published = self.published_of(task_id, cx);
        let stale_receipt = self.card.as_ref().is_some_and(|c| {
            c.link.saved.is_some()
                && c.link.published.as_ref() != published.as_ref()
        });
        if stale_receipt {
            self.read_links(cx);
        }
        let t = *cx.tokens();
        let reveal = self.card.as_mut().is_some_and(|c| std::mem::take(&mut c.link.reveal));
        let card = self.card.as_ref()?;
        let recovered = self.recovered_pull_request(task_id, cx);
        let mut resolution = card.link.resolution();
        if recovered.is_some() && matches!(published.as_ref().map(|p| &p.link), Some(PublishedLink::Compare | PublishedLink::Failed(_))) {
            // Les notes de ces deux variantes décrivent uniquement la tentative initiale.
            resolution.notes.clear();
        }
        let (busy, saved_error, message, picked, editing) = (
            card.link.busy(),
            card.link
                .saved
                .as_ref()
                .and_then(|s| s.as_ref().err().cloned())
                .or_else(|| card.link.save_error.clone()),
            card.link.message.clone(),
            card.link.picked.clone(),
            card.link.editing,
        );
        let editor = card.link.editor.as_ref().map(|(input, _)| input.clone());
        let unlinked = matches!(&card.link.saved, Some(Ok(saved)) if saved.unlinked_at_ms.is_some());
        // US75 : tête détachée et branche d'origine sûre, rien d'autre de montré.
        let offered = self.actions_offered(cx);
        let origin = card.link.origin.clone().filter(|_| {
            (offered || card.link.branch.is_some() || card.link.picked.is_some()) && card.link.detached && resolution.active.is_empty() && resolution.candidates.is_empty()
        });
        let branch = match &card.link.branch {
            Some(BranchState::Searching) if !card.link.looking => None,
            other => other.clone(),
        }
        .filter(|_| origin.is_some());
        // Avec une MR liée aussi, un hôte éteint ou sans connexion n'est pas une panne : le dire, et comment y remédier.
        let unread = card.link.report.as_ref().and_then(|r| r.unread.clone())
            .filter(|(_, why)| resolution.active.is_empty() || matches!(why, Trouble::Off | Trouble::Unknown | Trouble::SignedOut));
        let gitlab = unread.is_some() && card.link.forge_kind() == ForgeKind::GitLab;
        // GitLab n'a rien laissé lire et rien n'est lié : un jeton révoqué ou trop étroit ne doit pas passer pour une
        // branche sans merge request. Ses motifs sont des phrases entières, montrées telles quelles.
        let refused = match &resolution.status {
            ForgeStatus::Forbidden(why) | ForgeStatus::Unavailable(why)
                if unread.is_none() && resolution.active.is_empty() && card.link.forge_kind() == ForgeKind::GitLab => Some(why.clone()),
            _ => None,
        };
        // Refusé dès la lecture du compte, avec une MR liée ou non : se reconnecter suffit.
        let login = card.link.report.as_ref().filter(|r| unread.is_none() && matches!(r.forge, ForgeState::Forbidden(_))).and_then(|r| r.host.clone());
        // US12 : un suivi de contrôles ne survit pas à sa liaison ni à son compte.
        self.sync_ci(&resolution, cx);
        let compare_url = (recovered.is_none() && matches!(
            published.as_ref().map(|p| &p.link),
            Some(PublishedLink::Compare)
        ))
        .then(|| {
            published_pr_url(
                slot_of(&self.actions.read(cx).slots, task_id)
                    .published
                    .as_ref(),
            )
        })
        .flatten();
        // Rien de lié, de trouvé ni de demandé : aucune section, comme dans T3 Code.
        if !gitlab && refused.is_none() && !offered && !editing && origin.is_none() && recovered.is_none() && compare_url.is_none() && picked.is_none()
            && message.is_none() && saved_error.is_none() && resolution.notes.is_empty()
            && resolution.active.is_empty() && resolution.candidates.is_empty()
        {
            return None;
        }
        let now = inser_agents::now_ms();
        let me = cx.entity().downgrade();
        let mut rows = Vec::new();

        for (index, active) in resolution.active.iter().enumerate() {
            rows.extend(self.active_rows(index, active, now, cx));

        }

        let generation = self.link_serial;
        if let Some(name) = &origin {
            rows.push(pr_note("origin", 0, origin_line(name), t.fg_muted, cx));
            if branch == Some(BranchState::Searching) {
                rows.push(pr_note(
                    "origin",
                    1,
                    tr_format!(
                        "Searching GitHub for pull requests from {name}…",
                        "Recherche sur GitHub des pull requests de {name}…"
                    ),
                    t.fg_muted,
                    cx,
                ));
            }
            // Le bouton standard, comme les candidates : arrêt de Tab, focus visible, Entrée et
            // Espace. Il reste là pendant et après la recherche : retiré, il emporterait le focus,
            // et Tab repartirait du début de la fenêtre au lieu d'aller à la première PR.
            if readable && forge_tools(cx).is_some() {
                let me = me.clone();
                let label: SharedString =
                    tr("Link this branch’s PR…", "Lier la PR de cette branche…").into();
                rows.push(
                    gpui_kit::base::Button::new("agents-sp-pr-origin-link")
                        .accessibility_label(label.clone())
                        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(8.0))
                        .px(px(6.0))
                        .py(px(6.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.chrome_hover))
                        .child(icon(Lucide::GitPullRequest, cx))
                        .child(div().min_w_0().flex_1().truncate().text_color(t.fg_soft).child(label))
                        .on_click(move |_, _, cx| {
                            me.update(cx, |this, cx| {
                                if this.link_current(generation, cx) {
                                    this.search_origin(cx);
                                }
                            })
                            .ok();
                        })
                        .into_any_element(),
                );
            }
        }
        let from_branch = picked.is_some() && matches!(branch, Some(BranchState::Done(_)));
        if from_branch && let Some(list) = picked.clone() {
            rows.push(pr_note(
                "origin",
                2,
                tr(
                    "Choose the pull request to link to this session:",
                    "Choisis la pull request à lier à cette session :",
                ),
                t.fg_soft,
                cx,
            ));
            let several_bases = several_bases(&list);
            for (index, snapshot) in list.into_iter().enumerate() {
                let (label, head, detail) = branch_candidate_texts(&snapshot, several_bases);
                let me = me.clone();
                rows.push(
                    gpui_kit::base::Button::new(SharedString::from(format!("agents-sp-pr-branch-candidate-{index}")))
                        .accessibility_label(SharedString::from(label))
                        .focus_visible(move |d|d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                        .flex()
                        .flex_col()
                        .items_start()
                        .min_w_0()
                        .p(px(6.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.chrome_hover))
                        .text_color(t.fg_soft)
                        // Le titre entier, sur autant de lignes qu'il faut (GitHub le borne à 256
                        // caractères) : une infobulle d'une ligne sortirait de la fenêtre.
                        .child(
                            div()
                                .id(SharedString::from(format!("agents-sp-pr-branch-title-{index}")))
                                .test_support()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_left()
                                .child(head),
                        )
                        .child(div().w_full().min_w_0().text_left().child(muted(detail, cx)))
                        .on_click(move |_, _, cx| {
                            me.update(cx, |this, cx| {
                                if this.link_current(generation, cx) {
                                    this.choose_link(snapshot.clone(), LinkOrigin::Manual, cx);
                                }
                            })
                            .ok();
                        })
                        .into_any_element(),
                );
            }
        }
        if let Some(BranchState::Done(notes)) = &branch {
            for (index, (text, error)) in notes.iter().enumerate() {
                rows.push(pr_note(
                    "origin",
                    3 + index,
                    text.clone(),
                    if *error { t.danger } else { t.fg_muted },
                    cx,
                ));
            }
        }
        let (candidates, origin_kind) = match picked.filter(|_| !from_branch) {
            Some(list) => (list, LinkOrigin::Manual),
            None if from_branch => (Vec::new(), LinkOrigin::Manual),
            None => (resolution.candidates.clone(), LinkOrigin::Suggested),
        };
        let nothing_found = candidates.is_empty();
        if !candidates.is_empty() {
            if reveal {
                rows.push(reveal_here());
            }
            rows.push(pr_note(
                "detail",
                rows.len(),
                tr(
                    "Choose the repository and source to link:",
                    "Choisis le dépôt et la source à lier :",
                ),
                t.fg_soft,
                cx,
            ));
            for (index, snapshot) in candidates.into_iter().enumerate() {
                let label = candidate_label(&snapshot);
                let tip: SharedString =
                    format!("{} · {}", snapshot.title, target_line(&snapshot)).into();
                let me = me.clone();
                let state = pr_state(&snapshot.state, snapshot.is_draft);
                rows.push(
                    gpui_kit::base::Button::new(SharedString::from(format!("agents-sp-pr-candidate-{index}")))
                        .accessibility_label(SharedString::from(label))
                        .focus_visible(move |d|d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                        .aria_description(tip.clone())
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                        .flex()
                        .flex_col()
                        .items_start()
                        .min_w_0()
                        .p(px(6.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.chrome_hover))
                        .text_color(t.fg_soft)
                        .child(format!("{} · {state}", snapshot.pr.label()))
                        .child(muted(source_line(&snapshot), cx))
                        .on_click(move |_, _, cx| {
                            me.update(cx, |this, cx| {
                                if this.link_current(generation, cx) {
                                    this.choose_link(snapshot.clone(), origin_kind, cx);
                                }
                            })
                            .ok();
                        })
                        .into_any_element(),
                );
            }
        }

        let nothing = resolution.active.is_empty() && resolution.candidates.is_empty();
        let status = match &resolution.status {
            // US75 : en tête détachée, rien n'a été cherché ; la ligne d'origine le dit.
            // Après un retrait, rien n'est cherché non plus : ne pas annoncer une absence.
            ForgeStatus::Empty if !nothing || recovered.is_some() || origin.is_some() || unlinked => None,
            // Un hébergeur où l'on n'est pas connecté n'est pas une panne.
            _ if unread.is_some() => None,
            _ if refused.is_some() => refused,
            status => status_line(status, busy),
        };
        if let Some((host, why)) = unread {
            rows.push(pr_note("unread", 0, why.text(&host), t.fg_muted, cx));
            match why {
                Trouble::Unknown | Trouble::SignedOut if gitlab => rows.push(self.login_row(&host, cx)),
                Trouble::Off => rows.push(row(
                    "agents-sp-pr-forges",
                    Lucide::Settings,
                    tr("Open Settings…", "Ouvrir les réglages…"),
                    None,
                    None,
                    Some(Box::new(|_, cx| AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx)))),
                    cx,
                )),
                _ => {}
            }
        }
        if let Some(status) = &status {
            let alarming = matches!(
                resolution.status,
                ForgeStatus::Unavailable(_) | ForgeStatus::Forbidden(_)
            );
            rows.push(pr_note(
                "detail",
                rows.len(),
                status.clone(),
                if alarming { t.danger } else { t.fg_muted },
                cx,
            ));
        }
        if let Some(host) = login {
            rows.push(self.login_row(&host, cx));
        }
        if nothing && let Some(pr) = recovered {
            let label = pr.label();
            rows.push(pr_note(
                "detail", rows.len(),
                tr_format!("{label} found. Link it under Publication.", "{label} retrouvée. Tu peux la lier dans Publication."),
                t.fg_muted, cx,
            ));
        }
        for text in resolution.notes {
            rows.push(pr_note("detail", rows.len(), text, t.fg_muted, cx));
        }
        if let Some(url) = compare_url {
            let copy = self.copy_button(
                "compare",
                url,
                tr(
                    "Copy URL to open pull request",
                    "Copier l'adresse pour ouvrir la pull request",
                ),
                cx,
            );
            rows.push(row(
                "agents-sp-pr-compare",
                Lucide::GitBranch,
                tr(
                    "Comparison link · not a pull request",
                    "Lien de comparaison · pas une pull request",
                ),
                Some(copy),
                None,
                None,
                cx,
            ));
        }
        if let Some(error) = saved_error {
            rows.push(pr_note("detail", rows.len(), error, t.danger, cx));
        }
        // Une liaison refusée pour la même raison que la lecture : une seule ligne (GH3, N4).
        if let Some((text, error)) = message.filter(|(text, _)| status.as_deref() != Some(text.as_str())) {
            rows.push(pr_note(
                "detail",
                rows.len(),
                text,
                if error { t.danger } else { t.fg_muted },
                cx,
            ));
        }

        if readable && forge_tools(cx).is_some() && let (true, Some(input)) = (editing, editor) {
            let (submit, cancel) = (me.clone(), me.clone());
            if reveal && nothing_found {
                rows.push(reveal_here());
            }
            rows.push(
                div()
                    .id("agents-sp-pr-link-field")
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .rounded(px(6.0))
                            .bg(t.fills().field)
                            .px(px(8.0))
                            .border_1()
                            .border_color(t.hairline)
                            .child(
                                inser_ui::field::bare_input(
                                    &input,
                                    typography::INPUT.mono(),
                                    cx,
                                )
                                .disabled(busy),
                            ),
                    )
                    .child(small(
                        "agents-sp-pr-link-submit".into(),
                        Lucide::Check,
                        13.0,
                        tr("Link", "Lier").into(),
                        move |_, cx| {
                            submit.update(cx, |this, cx| this.submit_link(cx)).ok();
                        },
                        cx,
                    ))
                    .child(small(
                        "agents-sp-pr-link-cancel".into(),
                        Lucide::X,
                        13.0,
                        tr("Cancel", "Annuler").into(),
                        move |_, cx| {
                            cancel
                                .update(cx, |this, cx| this.set_link_editing(false, cx))
                                .ok();
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        // Les choix et l'entrée du lien doivent rester à portée, même après
        // consultation d'une CI ou d'une revue avec de nombreuses lignes.
        for (index,active) in resolution.active.iter().enumerate() {
            if resolution.active.len() > 1 {
                rows.push(pr_note("review",index,active.pr.label(),t.fg_soft,cx));
            }
            if self.merged(active) {
                if readable && forge_tools(cx).is_some() {
                    rows.extend(self.squash_rows(index, active, cx));
                    if active.pr.kind() == ForgeKind::GitHub && self.stack_remains(active, cx) {
                        rows.extend(self.pr_stack_rows(index, active, cx));
                    }
                }
                continue;
            }
            rows.extend(self.ci_rows(index,active,readable,now,cx));
            if readable && forge_tools(cx).is_some() {
                rows.extend(self.discussion_rows(index,active,cx));
                rows.extend(self.ready_rows(index, active, cx));
                rows.extend(self.squash_rows(index, active, cx));
                if active.pr.kind() == ForgeKind::GitHub {
                    rows.extend(self.pr_stack_rows(index, active, cx));
                }
            }
            // US14 : préparer une correction depuis cette PR (sur demande).
            rows.extend(self.correction_rows(index, readable, cx));
            // US101 : la faire relire par un agent, hors ligne.
            if let Some(snapshot) = active.snapshot.as_ref().filter(|s| active.fresh && s.state == "OPEN")
                && forge_tools(cx).is_some()
                && let Some(main) = self.card.as_ref().filter(|c| !c.remote && Self::local(cx)).map(|c| c.task_id.clone())
                && self.project(&main, cx).is_some()
            {
                rows.push(crate::agent_review_dialog::entry_row(format!("agents-sp-pr-agent-review-{index}").into(), &main, snapshot, cx));
            }
        }
        (!rows.is_empty()).then(|| section(tr("Pull request", "Pull request"), rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    fn snapshot() -> PrSnapshot {
        PrSnapshot {
            pr: PrRef::github("kev", "app", 12).unwrap(),
            title: "Remise".into(),
            url: "https://github.com/kev/app/pull/12".into(),
            state: "OPEN".into(),
            is_draft: false,
            base_ref: "main".into(),
            base_sha: None,
            head_owner: Some("kev".into()),
            head_repo: Some("app".into()),
            head_ref: "inser/task-c".into(),
            head_sha: "1212ccc0ffee".into(),
            observed_at_ms: 1_000,
            account: "synth-user".into(),
        }
    }

    #[test]
    fn la_puce_d_etat_a_un_nom_accessible() {
        assert_eq!(state_chip_label("open"), "Pull request state: open");
        assert_eq!(
            with_language(Language::French, || state_chip_label(pr_state("MERGED", false))),
            "État de la pull request : fusionnée"
        );
    }

    #[test]
    fn libelles_anglais_puis_francais() {
        let s = snapshot();
        let hour = 3_600_000;
        assert_eq!(age_label(1_000 + 5_000, 1_000), "just now");
        assert_eq!(age_label(1_000 + 5 * 60_000, 1_000), "5 min ago");
        assert_eq!(age_label(1_000 + 2 * hour, 1_000), "2 h ago");
        assert_eq!(age_label(1_000 + 50 * hour, 1_000), "2 d ago");
        assert_eq!(target_line(&s), "Repository kev/app · into main");
        assert_eq!(
            source_line(&s),
            "Source kev:inser/task-c · revision 1212ccc"
        );
        assert_eq!(
            read_line(&s, false, 1_000 + hour),
            "Last read 1 h ago as synth-user · read-only"
        );
        assert_eq!(read_line(&s, true, 1_000), "Read just now as synth-user");
        assert_eq!(
            candidate_label(&s),
            "kev/app#12 · kev:inser/task-c · 1212ccc"
        );
        assert_eq!(
            origin_label(LinkOrigin::Published, false),
            "Opened with Publish"
        );
        assert_eq!(
            status_line(&ForgeStatus::Empty, false).as_deref(),
            Some("No pull request found for this session")
        );
        assert_eq!(
            status_line(&ForgeStatus::Pending, true).as_deref(),
            Some("Reading GitHub…")
        );
        assert_eq!(status_line(&ForgeStatus::Fresh, true), None);
        with_language(Language::French, || {
            assert_eq!(age_label(1_000 + 5 * 60_000, 1_000), "il y a 5 min");
            assert_eq!(target_line(&s), "Dépôt kev/app · vers main");
            assert_eq!(
                source_line(&s),
                "Source kev:inser/task-c · révision 1212ccc"
            );
            assert_eq!(
                read_line(&s, false, 1_000 + hour),
                "Dernière lecture il y a 1 h avec synth-user · lecture seule"
            );
            assert_eq!(
                origin_label(LinkOrigin::Suggested, false),
                "Suggérée par la branche de ce worktree"
            );
            assert_eq!(
                status_line(&ForgeStatus::Unavailable("gh : hors ligne".into()), false).as_deref(),
                Some("GitHub indisponible : gh : hors ligne")
            );
            assert_eq!(
                status_line(&ForgeStatus::Forbidden("x".into()), false).as_deref(),
                Some("Accès à GitHub refusé : x")
            );
        });
    }

    #[test]
    fn la_carte_resout_sans_lecture_avec_le_dernier_etat_garde() {
        let s = snapshot();
        let mut saved = TaskPrLinks::default();
        saved.choose(&s, LinkOrigin::Manual, 2_000);
        let card = LinkCard {
            saved: Some(Ok(saved)),
            ..LinkCard::default()
        };
        let res = card.resolution();
        assert_eq!(res.active.len(), 1);
        assert!(res.active[0].saved && !res.active[0].fresh);
        assert_eq!(
            res.active[0].snapshot.as_ref().map(|s| s.observed_at_ms),
            Some(1_000)
        );
        assert_eq!(res.status, ForgeStatus::Pending);
        // Sans rien de gardé, la carte ne sait rien avant la fin de sa première lecture.
        assert!(!LinkCard { reading: true, ..card }.unknown_yet());
        assert!(LinkCard { reading: true, ..LinkCard::default() }.unknown_yet());
        let read = LinkReport {
            host: Some("gitlab.exemple.org".into()), unread: None, read_at_ms: 1, forge: inser_core::session_panel::pr_link::ForgeState::Unavailable("hors ligne".into()), remotes: vec![], links: vec![],
            published: None, suggestion: None,
        };
        assert!(!LinkCard { reading: true, report: Some(read), ..LinkCard::default() }.unknown_yet());
        // Un profil illisible ne montre aucune suggestion à la place du choix perdu.
        let broken = LinkCard {
            saved: Some(Err("illisible".into())),
            ..LinkCard::default()
        };
        assert!(broken.resolution().active.is_empty());
    }

    /// N5 (GH3) : dans une fiche étroite, la puce longue d'une phase de fusion ne masque pas le
    /// titre : il garde une largeur lisible et la puce reste dans la fiche, en anglais et en
    /// français ; une puce courte reste à côté du titre.
    #[gpui_kit::test]
    fn la_puce_de_fusion_laisse_le_titre_lisible(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Bounds, Render, Window, WindowBounds, WindowOptions, size};

        struct Rangee {
            chip: (&'static str, bool),
        }
        impl Render for Rangee {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let actions = (0..3).map(|i| div().id(("action", i as usize)).flex_none().size(px(22.0)).into_any_element()).collect();
                div()
                    .id("fiche")
                    .test_support()
                    .w(px(280.0))
                    .flex()
                    .flex_col()
                    .children(title_rows(0, "kev/app#12 Remise à zéro du compteur".into(), "kev/app#12 Remise à zéro du compteur".into(), Some(self.chip), actions, cx))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
        });
        for lang in [Language::English, Language::French] {
            let accepted = with_language(lang, || tr("merge accepted · confirming", "fusion acceptée · confirmation"));
            for (state, phase) in [(accepted, true), ("open", false)] {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(280.0), px(400.0)) })),
                    ..Default::default()
                };
                let (window, _) = cx
                    .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Rangee { chip: (state, phase) })))
                    .unwrap();
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let fiche = w.find("fiche").bounds();
                    let title = w.find("agents-sp-pr-0-text").bounds();
                    let chip = w.find("agents-sp-pr-0-state").bounds();
                    assert!(f32::from(title.size.width) >= 100.0, "titre masqué ({state}) : {title:?}");
                    assert!(
                        chip.origin.x >= fiche.origin.x && chip.origin.x + chip.size.width <= fiche.origin.x + fiche.size.width,
                        "puce hors de la fiche ({state}) : {chip:?}"
                    );
                    assert_eq!(w.find("agents-sp-pr-0-state").label(), Some(state_chip_label(state).as_str()));
                    if phase {
                        assert!(chip.origin.y >= title.origin.y + title.size.height, "puce de phase sous le titre : {chip:?}");
                    } else {
                        assert!(f32::from(chip.center().y - title.center().y).abs() < 1.0, "puce courte à côté du titre");
                    }
                })
                .unwrap();
            }
        }
    }

    /// R2 (GH4) : avec un nom de dépôt long, dans une fiche étroite, le numéro et le titre de la
    /// PR restent visibles, puce courte ou puce de phase ; le nom accessible garde
    /// `propriétaire/dépôt#n titre` complet.
    #[gpui_kit::test]
    fn depot_long_numero_et_titre_visibles(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Bounds, Render, TextRun, Window, WindowBounds, WindowOptions, size};

        struct Rangee {
            label: SharedString,
            visible: SharedString,
            chip: (&'static str, bool),
        }
        impl Render for Rangee {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                // Une liaison gardée : « Délier » et « Copier l'adresse », comme dans la recette GH4.
                let actions = (0..2).map(|i| div().id(("action", i as usize)).flex_none().size(px(22.0)).into_any_element()).collect();
                // Le contenu d'une fiche de 300 px (sections à 10 px des bords), dans son texte.
                div()
                    .id("fiche")
                    .test_support()
                    .w(px(280.0))
                    .text_role(typography::MENU_ITEM, cx)
                    .flex()
                    .flex_col()
                    .children(title_rows(0, self.label.clone(), self.visible.clone(), Some(self.chip), actions, cx))
            }
        }
        let pr = PrRef::github("MakFly", "inser-recette-pub-2e8b808d", 4).unwrap();
        let (label, visible) = title_texts(&pr, Some("Ajouter la note D"));
        assert_eq!(label, "MakFly/inser-recette-pub-2e8b808d#4 Ajouter la note D", "nom accessible inchangé");
        assert!(visible.starts_with("#4 Ajouter la note D"), "numéro et titre d'abord : {visible}");
        assert!(visible.contains("MakFly/inser-recette-pub-2e8b808d"), "le dépôt reste dans le texte : {visible}");
        // Sans titre lu, le numéro passe aussi avant le dépôt ; le nom accessible reste le lien.
        let (bare, shown) = title_texts(&pr, None);
        assert_eq!(bare, "MakFly/inser-recette-pub-2e8b808d#4");
        assert!(shown.starts_with("#4"), "{shown}");
        // La partie à garder visible, du début du texte : le titre entier quand la puce de phase
        // passe dessous ; à côté d'une puce courte, le numéro et le début du titre (mesures du
        // système de texte de test, plus larges que la police réelle) ; jamais le seul dépôt.
        let upto = |part: &str| -> SharedString {
            let end = visible.find(part).expect("dans le texte") + part.len();
            visible[..end].to_string().into()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
        });
        for lang in [Language::English, Language::French] {
            let accepted = with_language(lang, || tr("merge accepted · confirming", "fusion acceptée · confirmation"));
            let open = with_language(lang, || pr_state("OPEN", false));
            for (state, phase) in [(accepted, true), (open, false)] {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(300.0), px(400.0)) })),
                    ..Default::default()
                };
                let rangee = Rangee { label: label.clone().into(), visible: visible.clone().into(), chip: (state, phase) };
                let (window, _) = cx.update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| rangee))).unwrap();
                let kept = if phase { upto("Ajouter la note D") } else { upto("Ajouter la") };
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let node = w.find("agents-sp-pr-0-text");
                    assert_eq!(node.label(), Some(label.as_str()), "nom accessible complet ({state})");
                    let text = node.bounds();
                    let run = TextRun { len: kept.len(), font: typography::MENU_ITEM.font(), color: gpui_kit::black(), background_color: None, underline: None, strikethrough: None };
                    let needed = w.text_system().shape_line(kept.clone(), typography::MENU_ITEM.text_size(cx), &[run], None).width;
                    assert!(needed > px(0.0), "mesure du texte");
                    assert!(
                        text.size.width >= needed,
                        "numéro et titre coupés ({state}) : {:?} pour {needed:?} ({kept})",
                        text.size.width
                    );
                })
                .unwrap();
            }
        }
    }

    /// Une fiche prête, sans harness ni forge.
    fn ready_card(cx: &mut gpui_kit::TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<SessionPanelView>) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use serde_json::json;

        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"/p/douze","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
        (window, view)
    }

    /// N4 (GH3) : sans connexion, le refus d'accès à GitHub n'est montré qu'une fois, même quand
    /// la liaison par URL vient d'échouer pour la même raison.
    #[gpui_kit::test]
    fn refus_d_acces_montre_une_seule_fois(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_core::session_panel::pr_link::{ForgeState, signed_out_reason};

        let (window, view) = ready_card(cx);
        for lang in [Language::English, Language::French] {
            let refused = with_language(lang, || {
                let reason = signed_out_reason();
                view.update(cx, |view, cx| {
                    let link = &mut view.card.as_mut().unwrap().link;
                    link.report = Some(LinkReport { host: None, unread: None,
                        read_at_ms: 0,
                        forge: ForgeState::Forbidden(reason.clone()),
                        remotes: vec![],
                        links: vec![],
                        published: None,
                        suggestion: None,
                    });
                    // La liaison saisie a échoué pour la même raison.
                    link.message = Some((tr_format!("GitHub access denied: {reason}", "Accès à GitHub refusé : {reason}"), true));
                    cx.notify();
                });
                tr_format!("GitHub access denied: {reason}", "Accès à GitHub refusé : {reason}")
            });
            with_language(lang, || {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    let shown = (0..40)
                        .filter_map(|i| w.try_find(SharedString::from(format!("agents-sp-pr-detail-note-{i}"))))
                        .filter(|n| n.label() == Some(refused.as_str()))
                        .count();
                    assert_eq!(shown, 1, "refus montré {shown} fois : {refused}");
                })
                .unwrap();
            });
        }
    }

    /// Une MR liée dont l'hôte est éteint ou sans connexion : la raison, sans rouge, et le geste qui la lève.
    #[gpui_kit::test]
    fn un_hote_eteint_ou_deconnecte_garde_la_mr_et_dit_quoi_faire(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_core::session_panel::pr_link::ForgeState;

        let (window, view) = ready_card(cx);
        let host = "forge.exemple.org";
        for (why, action) in [(Trouble::Off, "agents-sp-pr-forges"), (Trouble::SignedOut, "agents-sp-pr-login"), (Trouble::Unreachable, "")] {
            let said = why.text(host);
            view.update(cx, |view, cx| {
                let link = &mut view.card.as_mut().unwrap().link;
                let mut linked = snapshot();
                linked.pr = PrRef::gitlab(host, "equipe/app", 2).unwrap();
                let mut saved = TaskPrLinks::default();
                saved.choose(&linked, LinkOrigin::Manual, 2_000);
                link.saved = Some(Ok(saved));
                link.report = Some(LinkReport {
                    host: None, unread: Some((host.into(), why.clone())), read_at_ms: 0, forge: ForgeState::Unavailable(said.clone()), remotes: vec![], links: vec![],
                    published: None, suggestion: None,
                });
                cx.notify();
            });
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("agents-sp-pr-0-state").is_some(), "la MR reste montrée");
                for id in ["agents-sp-pr-forges", "agents-sp-pr-login"] {
                    assert_eq!(w.try_find(id).is_some(), id == action, "{why:?} : {id}");
                }
                let calm = w.try_find("agents-sp-pr-unread-note-0").map(|n| n.label().unwrap_or_default().to_string());
                assert_eq!(calm, (!action.is_empty()).then(|| said.clone()), "{why:?}");
                let failed = (0..40).any(|i| w.try_find(SharedString::from(format!("agents-sp-pr-detail-note-{i}"))).is_some_and(|n| n.label().is_some_and(|l| l.contains(&said))));
                assert_eq!(failed, action.is_empty(), "{why:?} : une panne seulement quand c'en est une");
            })
            .unwrap();
        }
    }

    /// La fiche rendue propose deux candidates, retient celle choisie, puis la délie : seul le
    /// profil change, aucun appel n'est fait au harness ni à GitHub (pas de `Core` ici).
    #[gpui_kit::test]
    fn choisir_une_candidate_puis_delier_reste_local(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{
            HarnessClient,
            mock::{MockHarness, MockOptions},
            set_harness_client,
        };
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.tasks.insert(
                    "tache".into(),
                    serde_json::from_value(json!({"taskId":"tache","repo":"C:/Projets/inser","engine":"codex","state":"idle"})).unwrap(),
                );
                s
            });
            AgentsStore::set_global(cx, store);
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
        });
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| w.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
        };
        let saved = |cx: &mut gpui_kit::TestAppContext| {
            cx.update(|cx| AgentsStore::global(cx).read(cx).pr_links("tache", cx))
                .unwrap()
        };
        render(cx);
        let k12 = snapshot();
        let a12 = PrSnapshot {
            pr: PrRef::github("acme", "app", 12).unwrap(),
            url: "https://github.com/acme/app/pull/12".into(),
            head_owner: Some("acme".into()),
            ..snapshot()
        };
        view.update(cx, |view, cx| {
            view.card.as_mut().unwrap().link.picked = Some(vec![a12.clone(), k12.clone()]);
            cx.notify();
        });
        render(cx);
        assert!(
            saved(cx).links.is_empty(),
            "rien n'est retenu avant le choix"
        );

        view.update(cx, |view, cx| {
            view.choose_link(k12.clone(), LinkOrigin::Manual, cx)
        });
        render(cx);
        assert_eq!(
            saved(cx)
                .links
                .iter()
                .map(|l| l.pr.label())
                .collect::<Vec<_>>(),
            ["kev/app#12"]
        );
        view.read_with(cx, |view, _| {
            let link = &view.card.as_ref().unwrap().link;
            assert!(link.picked.is_none());
            let res = link.resolution();
            assert_eq!(res.active.len(), 1);
            // Sans lecture possible, l'état montré est le dernier gardé, daté et non modifiable.
            assert!(res.active[0].saved && !res.active[0].fresh);
            assert_eq!(
                link.message.as_ref().map(|(m, e)| (m.as_str(), *e)),
                Some(("kev/app#12 linked to this session", false))
            );
        });

        view.update(cx, |view, cx| view.unlink(k12.pr.clone(), cx));
        render(cx);
        let after = saved(cx);
        assert!(after.links.is_empty() && after.unlinked_at_ms.is_some());
        view.read_with(cx, |view, _| {
            let link = &view.card.as_ref().unwrap().link;
            assert!(link.resolution().active.is_empty());
            assert!(
                link.message
                    .as_ref()
                    .is_some_and(|(m, e)| m.contains("Nothing changed on GitHub") && !e)
            );
        });
        // Une autre fenêtre change le choix avant la fin d’une lecture.
        let abandoned = view.update(cx, |view, cx| {
            let serial = view.link_serial;
            view.store
                .update(cx, |s, cx| {
                    s.choose_pr("tache", &a12, LinkOrigin::Manual, cx)
                })
                .unwrap();
            assert!(!view.link_current(serial, cx));
            serial
        });
        render(cx);
        view.update(cx, |view, cx| {
            assert!(!view.link_current(abandoned, cx));
            let card = view.card.as_ref().unwrap();
            assert_eq!(card.link.resolution().active[0].pr, a12.pr);
            let serial = view.link_serial;
            let card = view.card.as_mut().unwrap();
            card.link.looking = true;
            view.set_link_editing(false, cx);
            assert!(!view.link_current(serial, cx), "réponse après Annuler");
            let serial = view.link_serial;
            view.store.update(cx, |store, _| store.epoch += 1);
            assert!(!view.link_current(serial, cx), "réponse d’un ancien profil");
        });
        assert!(mock.calls_to("harness_publish_changes").is_empty());
    }
}

/// US75 : la fiche rendue d'une session en tête détachée (EN et FR).
#[cfg(test)]
mod detached_tests;
