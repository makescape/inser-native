//! Citer une réponse, un fil ou une PR (US08, T042 et T043 ; `compose::references`).
//!
//! - **Choisir** : depuis le sélecteur `@` du compositeur (« Citer · titre », désambiguïsé par
//!   projet ; `@#` inclut les archives ; `@<URL de PR>`), ou depuis un message du fil par
//!   [`quote_message`] (à raccorder dans `rows_view.rs` par le coordinateur).
//! - **Citer** : un passage choisi au clavier ou à la souris dans le message, ou le message entier ;
//!   « Prévisualiser » montre le bloc exact qui partira. Une source d'un autre projet ou archivée
//!   demande un accord explicite ; une source inaccessible est bloquée.
//! - **Revérifier** : la pièce est relue à l'ajout et à l'envoi (une seule source à la fois, au
//!   même instant, via [`Prefetched`]) ; au retour sur un brouillon, une référence ancienne est
//!   signalée et peut être remplacée à sa place ou retirée sans toucher au texte.
//!
//! - **Rouvrir** : « Ouvrir la source » ouvre le fil exact et le fait défiler jusqu'au message
//!   cité, mis en évidence un instant et annoncé (`AgentsStore::reveal_entry`, consommé une fois
//!   par le fil de cette session) ; un message absent ou cité sous un autre profil ouvre le fil
//!   sans défiler, avec une notice. Une PR s'ouvre sur son URL.
//!
//! Lecture des sources : un message vient du transcript déjà chargé dans le store (une seule
//! entrée) ; une PR vient du lecteur que l'hôte installe par [`set_pull_source`]. Sans lecteur de
//! PR, une PR ne peut être que liée (son URL seule, annoncée comme non lue).

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::future::AbortHandle;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use inser_agents::catalog::{folder_key, is_archived, is_side};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::excerpts::{DraftScope, ExcerptRefusal, Instruction, Saved, digest};
use inser_agents::compose::mentions::QuoteSession;
use inser_agents::compose::references::{
    Access, MessageSnapshot, PullFacts, PullKey, PullSnapshot, Reference, ReferenceRefusal, SourceKey, SourceReader,
    SourceTarget, Staleness, check, needs_consent, pull_link, pull_reference, quote, quote_instruction, reference_block, source_target,
};
use inser_core::backend::ExecRequest;
use inser_core::session_panel::pr_link::{FORGE_HOST, ForgeRunner as _, ForgeTools, LocalForge, github_repo_of_remote, gitlab};
use inser_core::session_panel::forge::ForgeKind;
use inser_core::session_panel::pr_quote::{self, PullFactsRead, PullReadError};
use inser_agents::derive::is_loose;
use inser_agents::harness::{Block, Role};
use inser_agents::search::project_name;
use inser_agents::store::AgentsStore;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, size};

use super::attachments::{notice, preview};
use super::excerpt_inbox::{ExcerptInbox, current_profile};
use super::queue_tray::{th_icon_button, th_text_button};
use crate::theme::{ThreadTheme, ThreadTypography as _};

mod instruction;

/// Messages proposés au choix dans le panneau (les plus récents).
const PICK_LIMIT: usize = 20;

// --- Lecture des sources ---------------------------------------------------------------------

/// Le lecteur de PR de l'hôte. Il lit la PR demandée au moment de l'appel, avec un délai borné,
/// et ne rend que ses informations approuvables ([`PullSnapshot`]).
///
/// La lecture est asynchrone ([`PullSource::read`]) : elle ne bloque jamais le fil d'interface,
/// et abandonner la tâche rendue l'annule (le lecteur réel arrête alors `gh`). Une doublure
/// déterministe peut répondre sans attente par [`PullSource::read_now`] ; elle est alors lue
/// comme avant, au même instant.
pub trait PullSource {
    /// Réponse immédiate, sans réseau ni attente (doublures des tests). `None` : la lecture
    /// passe par [`PullSource::read`].
    fn read_now(&self, _key: &PullKey) -> Option<Access<PullSnapshot>> {
        None
    }

    /// Lit `key` hors du fil d'interface. Abandonner la tâche annule la lecture.
    fn read(&self, key: &PullKey, cx: &mut App) -> Task<Access<PullSnapshot>>;

    /// Les dépôts `(propriétaire, dépôt)` de `host` parmi les remotes de lecture du dossier `folder`, lus
    /// maintenant hors du fil d'interface. `None` : inconnus (pas de dépôt git, `git` absent,
    /// délai) ; l'accord de transfert reste alors demandé.
    fn repos_of(&self, _folder: &str, _host: &str, _cx: &mut App) -> Task<Option<Vec<(String, String)>>> {
        Task::ready(None)
    }
}

/// Les dépôts de `host` parmi les remotes de lecture (`(fetch)`) d'une sortie de `git remote -v`,
/// dédoublonnés sans casse. Une ligne illisible ou d'un autre hôte est ignorée.
pub fn fetch_remotes(text: &str, host: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(_name), Some(url), Some("(fetch)"), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
        let found = if host == FORGE_HOST {
            github_repo_of_remote(url)
        } else {
            gitlab::remote(url).filter(|(h, _)| h == host).and_then(|(_, path)| path.rsplit_once('/').map(|(o, r)| (o.to_string(), r.to_string())))
        };
        let Some((owner, repo)) = found else { continue };
        if !out.iter().any(|(o, r)| o.eq_ignore_ascii_case(&owner) && r.eq_ignore_ascii_case(&repo)) {
            out.push((owner, repo));
        }
    }
    out
}

struct PullSourceGlobal(Rc<dyn PullSource>);
impl Global for PullSourceGlobal {}

/// Installe le lecteur de PR (coquille, ou simulateur des tests).
pub fn set_pull_source(cx: &mut App, source: Rc<dyn PullSource>) {
    cx.set_global(PullSourceGlobal(source));
}

fn pull_source(cx: &App) -> Option<Rc<dyn PullSource>> {
    cx.try_global::<PullSourceGlobal>().map(|g| g.0.clone())
}

/// Installe le lecteur de PR réel : `gh api` en lecture seule, borné et sans shell
/// (`inser_core::session_panel::pr_quote`), lancé sur le runtime de `Core`. À appeler par
/// `inser-app` après `inser_agents_ui::init` et `CoreHandle::init`.
///
/// Refusé (rien n'est installé, la PR reste un lien seul) sans `Core` ou sous harness simulé :
/// la démo et les recettes ne lancent jamais `gh`.
pub fn install_pull_source(cx: &mut App) -> Result<(), String> {
    let mock = std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
        || inser_agents::harness::current_harness_client(cx).is_some_and(|c| c.mock().is_some());
    if mock {
        return Err(tr(
            "Pull requests are never read from GitHub on the simulated harness.",
            "Les pull requests ne sont jamais lues sur GitHub avec le harness simulé.",
        )
        .into());
    }
    if cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
        return Err(tr(
            "Pull request reader unavailable: the backend isn’t started.",
            "Lecteur de pull request indisponible : le backend n’est pas démarré.",
        )
        .into());
    }
    set_pull_source(cx, Rc::new(GhPullSource));
    Ok(())
}

/// Le lecteur réel : une lecture `gh` par demande, sur le runtime de `Core`.
#[derive(Default)]
struct GhPullSource;

/// Annule la lecture lancée sur le runtime de `Core` quand sa tâche d'interface est abandonnée.
struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl PullSource for GhPullSource {
    fn read(&self, key: &PullKey, cx: &mut App) -> Task<Access<PullSnapshot>> {
        let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|h| h.0.clone()) else {
            return Task::ready(Access::Unavailable(no_pull_reader().into()));
        };
        // Relus à chaque fois : une instance GitLab peut avoir été déclarée depuis.
        let (tools, wanted) = (ForgeTools::default(), key.clone());
        let (reading, abort) = futures::future::abortable(async move {
            pr_quote::read(&LocalForge, &tools, &wanted.host, &wanted.owner, &wanted.repo, wanted.number, pr_quote::DEADLINE).await
        });
        // Abandonné, le futur de lecture est détruit sur le runtime : `gh` est tué avec lui.
        let joined = core.runtime().spawn(reading);
        let guard = AbortOnDrop(abort);
        let key = key.clone();
        cx.background_executor().spawn(async move {
            let _guard = guard;
            let read = match joined.await {
                Ok(Ok(read)) => read,
                Ok(Err(_aborted)) => Err(PullReadError::Unavailable(tr("reading cancelled", "lecture annulée").into())),
                Err(_) => Err(PullReadError::Unavailable(tr("gh could not start", "gh n’a pas pu démarrer").into())),
            };
            pull_access(key, read)
        })
    }

    fn repos_of(&self, folder: &str, host: &str, cx: &mut App) -> Task<Option<Vec<(String, String)>>> {
        let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|h| h.0.clone()) else {
            return Task::ready(None);
        };
        // Sans shell : `git remote -v` dans le dossier du projet, borné.
        let mut request = ExecRequest::new(ForgeTools::default().git, folder).args(["remote", "-v"]);
        request.timeout = Some(REMOTES_DEADLINE);
        let (reading, abort) = futures::future::abortable(async move { LocalForge.exec(&request).await });
        let (joined, host) = (core.runtime().spawn(reading), host.to_string());
        let guard = AbortOnDrop(abort);
        cx.background_executor().spawn(async move {
            let _guard = guard;
            match joined.await {
                Ok(Ok(Ok(out))) if out.success() && !out.timed_out => Some(fetch_remotes(&out.stdout_text(), &host)),
                _ => None,
            }
        })
    }
}

/// Délai de lecture des remotes du projet du brouillon.
const REMOTES_DEADLINE: Duration = Duration::from_secs(5);

/// Ce que donne une lecture `gh` : les seules informations approuvables, ou son motif lisible.
/// Le projet local de la PR n'est pas déduit ici : [`read_attributed`] l'attribue au projet du
/// brouillon quand un remote de ce projet est prouvé être le dépôt de la PR ; sinon l'accord de
/// transfert est demandé dès que le brouillon appartient à un projet.
pub fn pull_access(key: PullKey, read: Result<PullFactsRead, PullReadError>) -> Access<PullSnapshot> {
    match read {
        Ok(f) => Access::Readable(PullSnapshot {
            key,
            project: None,
            facts: PullFacts { title: f.title, state: f.state, base: Some(f.base), head: f.head },
        }),
        Err(e) => Access::Unavailable(e.message()),
    }
}

/// Lit `key` pour le brouillon dont le projet est le dossier `folder`. Une PR lue dont le dépôt
/// est, sans casse, celui d'un remote de lecture de ce dossier (lu au même moment) est attribuée
/// à ce projet : aucun accord de transfert ne lui est alors demandé. Remotes inconnus, autre
/// dépôt, autre hôte ou brouillon sans projet : rien n'est attribué, l'accord
/// reste exigé.
fn read_attributed(source: &Rc<dyn PullSource>, key: &PullKey, folder: Option<String>, cx: &mut App) -> Task<Access<PullSnapshot>> {
    let reading = source.read(key, cx);
    let Some(folder) = folder.filter(|_| key.host == FORGE_HOST || key.forge == ForgeKind::GitLab) else { return reading };
    let repos = source.repos_of(&folder, &key.host, cx);
    cx.spawn(async move |_| {
        let mut access = reading.await;
        if let Access::Readable(snap) = &mut access {
            let same = repos.await.is_some_and(|repos| {
                repos.iter().any(|(owner, repo)| owner.eq_ignore_ascii_case(&snap.key.owner) && repo.eq_ignore_ascii_case(&snap.key.repo))
            });
            if same {
                snap.project = Some(folder_key(&folder));
            }
        }
        access
    })
}

/// Une phrase sur `r`, dans les mots de sa forge.
fn words(r: &Reference, text: &'static str) -> String {
    match &r.source {
        SourceKey::Pull(key) => key.forge.words(text),
        SourceKey::Message { .. } => text.into(),
    }
}

/// Un lecteur de PR est-il branché ?
pub fn pull_reader_available(cx: &App) -> bool {
    pull_source(cx).is_some()
}

/// Le projet du brouillon de `task` (`None` : sans projet).
pub fn target_project(store: &AgentsStore, task: &str) -> Option<String> {
    store.tasks.get(task).filter(|t| !is_loose(&t.task_id, &t.repo)).map(|t| folder_key(&t.repo))
}

/// Le dossier du projet du brouillon de `task`, tel quel (`None` : sans projet).
fn target_folder(task: &str, cx: &App) -> Option<String> {
    let store = AgentsStore::try_global(cx)?;
    store.read(cx).tasks.get(task).filter(|t| !is_loose(&t.task_id, &t.repo)).map(|t| t.repo.clone())
}

fn author(role: Role) -> Option<&'static str> {
    match role {
        Role::User => Some("user"),
        Role::Assistant => Some("assistant"),
        Role::Tool | Role::System => None,
    }
}

/// Le message `seq` de `task` tel que le store le connaît maintenant : une seule entrée.
pub fn read_message(store: &AgentsStore, task: &str, seq: i64) -> Access<MessageSnapshot> {
    let Some(view) = store.tasks.get(task) else { return Access::Missing };
    let Some(log) = store.logs.get(task).filter(|l| l.loaded) else {
        return Access::Unavailable(tr("this thread isn’t loaded", "ce fil n’est pas chargé").into());
    };
    let Some(entry) = log.entries.iter().find(|e| e.seq == seq) else { return Access::Missing };
    let Some(by) = author(entry.role) else { return Access::Missing };
    let text = entry.content.iter().filter_map(Block::message_text).collect::<Vec<_>>().join("\n");
    if text.trim().is_empty() {
        return Access::Missing;
    }
    let loose = is_loose(task, &view.repo);
    Access::Readable(MessageSnapshot {
        task: task.to_string(),
        seq,
        project: (!loose).then(|| folder_key(&view.repo)),
        place: project_name(task, &view.repo),
        origin: view.repo.clone(),
        title: store.title_of(task),
        author: by.to_string(),
        text,
        archived: is_archived(&store.catalog, task),
    })
}

/// Les messages qu'on peut citer dans `task`, du plus récent au plus ancien : `(seq, auteur,
/// texte)`. Montrés localement pour choisir ; `None` : le fil n'est pas chargé.
pub fn quotable_messages(store: &AgentsStore, task: &str) -> Option<Vec<(i64, String, String)>> {
    let log = store.logs.get(task).filter(|l| l.loaded)?;
    Some(
        log.entries
            .iter()
            .rev()
            .filter_map(|e| {
                let by = author(e.role)?;
                let text = e.content.iter().filter_map(Block::message_text).collect::<Vec<_>>().join("\n");
                (!text.trim().is_empty()).then(|| (e.seq, by.to_string(), text))
            })
            .take(PICK_LIMIT)
            .collect(),
    )
}

/// Les sessions qu'on peut citer : toutes, archivées comprises (montrées avec `@#`), sans les
/// chats latéraux.
pub fn quote_sessions(store: &AgentsStore) -> Vec<QuoteSession> {
    store
        .tasks
        .values()
        .filter(|t| !is_side(&store.catalog, &t.task_id))
        .map(|t| {
            let loose = is_loose(&t.task_id, &t.repo);
            QuoteSession {
                id: t.task_id.clone(),
                title: store.title_of(&t.task_id),
                project: (!loose).then(|| folder_key(&t.repo)),
                place: project_name(&t.task_id, &t.repo),
                folder: if loose { String::new() } else { t.repo.clone() },
                archived: is_archived(&store.catalog, &t.task_id),
            }
        })
        .collect()
}

/// Les lectures faites à l'instant pour des sources précises, puis rendues telles quelles. Une
/// source non lue ici est « indisponible » : rien d'autre n'est lu.
///
/// Une PR dont le lecteur ne répond pas sans attente prend la lecture asynchrone que
/// [`QuoteDesk`] a terminée pour ce brouillon il y a moins de [`QuoteDesk::pull_fresh`] ; sans
/// elle, la PR est « en cours de vérification » ([`Prefetched::pending`]) et rien n'en part.
#[derive(Default)]
pub struct Prefetched {
    messages: HashMap<(String, i64), Access<MessageSnapshot>>,
    pulls: HashMap<PullKey, Access<PullSnapshot>>,
    pending: HashSet<PullKey>,
}

impl Prefetched {
    pub fn read(cx: &App, keys: impl IntoIterator<Item = SourceKey>) -> Self {
        Self::read_with(cx, keys, |_| None)
    }

    /// Comme [`Prefetched::read`], avec les lectures de PR asynchrones encore fraîches d'un
    /// brouillon (`fresh`), prises quand le lecteur ne répond pas sans attente.
    pub fn read_with(
        cx: &App,
        keys: impl IntoIterator<Item = SourceKey>,
        fresh: impl Fn(&PullKey) -> Option<Access<PullSnapshot>>,
    ) -> Self {
        let store = AgentsStore::try_global(cx);
        let pulls = pull_source(cx);
        let mut out = Self::default();
        for key in keys {
            match key {
                SourceKey::Message { task, seq } => {
                    let access = match &store {
                        Some(s) => read_message(s.read(cx), &task, seq),
                        None => Access::Unavailable(tr("no session store", "aucun store de sessions").into()),
                    };
                    out.messages.insert((task, seq), access);
                }
                SourceKey::Pull(key) => {
                    let access = match &pulls {
                        None => Access::Unavailable(no_pull_reader().into()),
                        Some(p) => match p.read_now(&key) {
                            Some(access) => access,
                            None => match fresh(&key) {
                                Some(access) => access,
                                None => {
                                    out.pending.insert(key.clone());
                                    Access::Unavailable(pull_checking().into())
                                }
                            },
                        },
                    };
                    out.pulls.insert(key, access);
                }
            }
        }
        out
    }

    /// Les PR qui n'ont pas pu être lues sans attente ni lecture fraîche.
    pub fn pending(&self) -> &HashSet<PullKey> {
        &self.pending
    }

    /// Tient `snap` pour lu à l'instant (la lecture demandée juste avant, montrée en aperçu).
    fn hold(&mut self, snap: PullSnapshot) {
        self.pending.remove(&snap.key);
        self.pulls.insert(snap.key.clone(), Access::Readable(snap));
    }
}

impl SourceReader for Prefetched {
    fn message(&self, task: &str, seq: i64) -> Access<MessageSnapshot> {
        self.messages.get(&(task.to_string(), seq)).cloned().unwrap_or_else(|| Access::Unavailable(not_read().into()))
    }

    fn pull(&self, key: &PullKey) -> Access<PullSnapshot> {
        self.pulls.get(key).cloned().unwrap_or_else(|| Access::Unavailable(not_read().into()))
    }
}

fn not_read() -> &'static str {
    tr("not read", "non lue")
}

fn no_pull_reader() -> &'static str {
    tr("no pull request reader is connected", "aucun lecteur de pull request n’est branché")
}

fn pull_checking() -> &'static str {
    tr("the pull request is being checked, send again in a moment", "la pull request est en cours de vérification, renvoie dans un instant")
}

/// Les sources à relire pour le brouillon `task`. Un lien seul ne lit rien : il n'y est pas.
fn draft_sources(cx: &mut App, task: &str) -> Vec<SourceKey> {
    DraftsStore::global(cx)
        .read(cx)
        .excerpt_set(task)
        .map(|s| s.references().filter(|r| !r.link_only()).map(|r| r.source.clone()).collect())
        .unwrap_or_default()
}

fn scope(task: &str, cx: &App) -> DraftScope {
    DraftScope { profile: current_profile(cx), task: task.to_string() }
}

fn target_of(task: &str, cx: &App) -> Option<String> {
    AgentsStore::try_global(cx).and_then(|s| target_project(s.read(cx), task))
}

/// Le message à envoyer pour `task` : chaque référence relue maintenant (accès, version,
/// accord), puis le texte et les pièces dans l'ordre du brouillon. Un refus : rien ne part.
pub fn outgoing_checked(task: &str, text: &str, cx: &mut App) -> Result<String, ExcerptRefusal> {
    let profile = current_profile(cx);
    let target = target_of(task, cx);
    let sources = draft_sources(cx, task);
    let desk = QuoteDesk::global(cx);
    let reader = {
        let desk = desk.read(cx);
        Prefetched::read_with(cx, sources, |k| desk.fresh_pull(task, k).cloned())
    };
    let result = DraftsStore::global(cx).update(cx, |d, cx| d.outgoing_checked(task, &profile, text, target.as_deref(), &reader, cx));
    match &result {
        // Le brouillon part : ses lectures de PR en cours sont annulées, leurs résultats oubliés.
        Ok(_) => QuoteDesk::global(cx).update(cx, |desk, cx| desk.forget_pulls(task, cx)),
        // Relit l'état des cartes ; une PR en attente de vérification est lue maintenant.
        Err(ExcerptRefusal::Reference(_)) => QuoteDesk::global(cx).update(cx, |desk, cx| desk.refresh_checks(task, cx)),
        Err(_) => {}
    }
    result
}

// --- Le choix en cours -----------------------------------------------------------------------

/// Ce qu'on est en train de citer (un seul choix en cours par brouillon).
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// Un message d'un fil ; `seq` : pas encore choisi ; `range` : `None` pour le message entier.
    Thread { task: String, seq: Option<i64>, range: Option<Range<usize>> },
    /// Une PR ; `read` : ses informations lues avec autorisation, sinon le lien seul.
    Pull { key: PullKey, read: Option<PullSnapshot> },
}

/// Le choix en cours pour un brouillon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picking {
    pub pick: Pick,
    /// Version du brouillon vue à l'ouverture.
    pub seen: u64,
    /// Profil au moment du choix.
    pub profile: String,
    /// Le transfert entre projets (ou d'une archive) est explicitement autorisé.
    pub consent: bool,
    /// La référence remplacée, le cas échéant (même place, même identifiant).
    pub replacing: Option<String>,
    /// L'aperçu exact est montré.
    pub previewing: bool,
    pub refusal: Option<ExcerptRefusal>,
    /// La PR choisie est en cours de lecture (hors du fil d'interface).
    pub reading: bool,
    /// Quand la PR choisie a été lue (lecture asynchrone terminée).
    pub read_at: Option<Instant>,
    /// La saisie brute reste dans le champ de sa fenêtre. Seule la consigne filtrée est partagée.
    instruction: Result<Instruction, ReferenceRefusal>,
    /// Quand seule la consigne change, le passage et l’accord d’origine restent intacts.
    editing: Option<Reference>,
    /// Un événement d’une ancienne fenêtre ne doit pas annoter une nouvelle sélection.
    selection: u64,
    message: Option<MessageIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MessageIdentity {
    origin: String,
    author: String,
    version: String,
}

impl MessageIdentity {
    fn of(snap: &MessageSnapshot) -> Self {
        Self { origin: snap.origin.clone(), author: snap.author.clone(), version: digest(&snap.text) }
    }

    fn selected(pick: &Pick, cx: &App) -> Option<Self> {
        let Pick::Thread { task, seq: Some(seq), .. } = pick else { return None };
        let store = AgentsStore::try_global(cx)?;
        let Access::Readable(snap) = read_message(store.read(cx), task, *seq) else { return None };
        Some(Self::of(&snap))
    }
}

/// L'état relu des références d'un brouillon : `(identifiant de la pièce, résultat)`.
type Checks = Vec<(String, Result<(), ReferenceRefusal>)>;

/// Une PR d'un brouillon lue hors du fil d'interface : la lecture en cours (l'abandonner
/// l'annule) et le dernier résultat terminé, avec son heure.
#[derive(Default)]
struct PullCheck {
    pending: Option<Task<()>>,
    done: Option<(Access<PullSnapshot>, Instant)>,
}

/// Durée pendant laquelle une lecture de PR terminée vaut pour l'envoi du brouillon.
pub const PULL_FRESH: Duration = Duration::from_secs(60);

/// Les choix en cours par brouillon, et l'état relu des références de chaque brouillon.
pub struct QuoteDesk {
    picking: HashMap<String, Picking>,
    selection: u64,
    checks: HashMap<String, Checks>,
    /// La lecture demandée dans le panneau, par brouillon.
    pick_reads: HashMap<String, Task<()>>,
    /// Les lectures de PR par brouillon (vérification des cartes et de l'envoi).
    pulls: HashMap<String, HashMap<PullKey, PullCheck>>,
    /// Une lecture plus ancienne ne vaut plus pour l'envoi ([`PULL_FRESH`]).
    pub pull_fresh: Duration,
}

impl Default for QuoteDesk {
    fn default() -> Self {
        Self { picking: HashMap::new(), selection: 0, checks: HashMap::new(), pick_reads: HashMap::new(), pulls: HashMap::new(), pull_fresh: PULL_FRESH }
    }
}

struct DeskGlobal(Entity<QuoteDesk>);
impl Global for DeskGlobal {}

/// Point d'entrée de « Citer » sur un message du fil (`rows_view.rs`, raccord du coordinateur) :
/// ouvre le choix dans le compositeur de `target` sur le message `seq` de `source`, avec le
/// passage sélectionné (`range`, octets du texte du message) s'il y en a un. Rien n'est ajouté
/// avant « Ajouter ».
pub fn quote_message(target: &str, source: &str, seq: i64, range: Option<Range<usize>>, cx: &mut App) {
    QuoteDesk::global(cx).update(cx, |d, cx| d.begin_quote(target, source, Some(seq), range, cx));
}

/// Le passage du message qui correspond à la rangée `row_id` (`seq:bloc`, voir
/// `inser_agents::thread::rows`) et, s'il y en a un, au passage `range` sélectionné dans son bloc :
/// `(seq, octets dans le texte du message)`. `None` : rangée inconnue ou passage hors du bloc.
pub fn row_passage(store: &AgentsStore, source: &str, row_id: &str, range: Option<Range<usize>>) -> Option<(i64, Range<usize>)> {
    let (seq, offset, text) = row_block(store, source, row_id)?;
    let r = range.unwrap_or(0..text.len());
    (!r.is_empty() && text.get(r.clone()).is_some()).then(|| (seq, offset + r.start..offset + r.end))
}

fn row_block<'a>(store: &'a AgentsStore, source: &str, row_id: &str) -> Option<(i64, usize, &'a str)> {
    let (seq, block) = row_id.split_once(':')?;
    let (seq, block): (i64, usize) = (seq.parse().ok()?, block.parse().ok()?);
    let entry = store.logs.get(source)?.entries.iter().find(|e| e.seq == seq)?;
    let mut offset = 0;
    for (k, b) in entry.content.iter().enumerate() {
        let Some(text) = b.message_text() else { continue };
        if k == block {
            return Some((seq, offset, text));
        }
        offset += text.len() + 1;
    }
    None
}

/// Le texte rendu peut avoir été remplacé entre l'affichage et le clic. Ne jamais reporter
/// les bornes d'une sélection sur une autre version du bloc.
pub(super) fn quote_visible_row(target: &str, source: &str, row_id: &str, selected: Option<(&str, Range<usize>)>, cx: &mut App) {
    let range = selected.and_then(|(shown, range)| {
        let store = AgentsStore::try_global(cx)?;
        let (_, _, text) = row_block(store.read(cx), source, row_id)?;
        (shown == text).then_some(range)
    });
    quote_row(target, source, row_id, range, cx);
}

/// « Citer » sur une rangée du fil `source` (`rows_view.rs`) : ouvre le choix dans le
/// compositeur de `target` sur ce bloc, ou sur `range` (octets du texte de la rangée) s'il est
/// sélectionné. `false` : la rangée n'est pas un message citable.
pub fn quote_row(target: &str, source: &str, row_id: &str, range: Option<Range<usize>>, cx: &mut App) -> bool {
    let Some((seq, passage)) = AgentsStore::try_global(cx).and_then(|s| row_passage(s.read(cx), source, row_id, range)) else {
        return false;
    };
    quote_message(target, source, seq, Some(passage), cx);
    true
}

impl QuoteDesk {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<DeskGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(DeskGlobal(entity.clone()));
        entity
    }

    pub fn picking(&self, target: &str) -> Option<&Picking> {
        self.picking.get(target)
    }

    fn start(&mut self, target: &str, pick: Pick, replacing: Option<String>, cx: &mut Context<Self>) {
        let seen = DraftsStore::global(cx).read(cx).excerpts_version(target);
        let profile = current_profile(cx);
        // Un nouveau choix annule la lecture de l'ancien.
        self.pick_reads.remove(target);
        self.selection += 1;
        let message = MessageIdentity::selected(&pick, cx);
        self.picking.insert(
            target.to_string(),
            Picking {
                pick, seen, profile, consent: false, replacing, previewing: false, refusal: None, reading: false, read_at: None,
                instruction: Ok(Instruction::default()), editing: None, selection: self.selection, message,
            },
        );
        cx.notify();
    }

    /// Ouvre le choix d'un message de `source` (charge son transcript s'il ne l'est pas : pour
    /// le montrer ici seulement).
    pub fn begin_quote(&mut self, target: &str, source: &str, seq: Option<i64>, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        if let Some(store) = AgentsStore::try_global(cx) {
            let s = store.read(cx);
            if s.connected && s.tasks.contains_key(source) && !s.logs.get(source).is_some_and(|l| l.loaded) {
                let owned = source.to_string();
                store.update(cx, |s, cx| s.load_transcript(&owned, false, cx)).detach();
            }
        }
        let previewing = range.is_some();
        self.start(target, Pick::Thread { task: source.to_string(), seq, range }, None, cx);
        if let Some(p) = self.picking.get_mut(target) {
            p.previewing = previewing;
        }
    }

    /// Ouvre le choix d'une PR donnée par son URL : rien n'est lu.
    pub fn begin_pull(&mut self, target: &str, key: PullKey, cx: &mut Context<Self>) {
        self.start(target, Pick::Pull { key, read: None }, None, cx);
    }

    /// Rouvre le choix sur la source de `r` pour la remplacer à sa place.
    pub fn begin_replace(&mut self, target: &str, r: &Reference, cx: &mut Context<Self>) {
        let pick = match &r.source {
            SourceKey::Message { task, seq } => Pick::Thread { task: task.clone(), seq: Some(*seq), range: None },
            SourceKey::Pull(key) => Pick::Pull { key: key.clone(), read: None },
        };
        self.start(target, pick, Some(r.id.clone()), cx);
    }

    fn edit(&mut self, target: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Picking)) {
        if let Some(p) = self.picking.get_mut(target) {
            change(p);
            cx.notify();
        }
    }

    pub fn choose_message(&mut self, target: &str, seq: Option<i64>, cx: &mut Context<Self>) {
        let Some(p) = self.picking.get_mut(target).filter(|p| p.editing.is_none()) else { return };
        let Pick::Thread { seq: s, range, .. } = &mut p.pick else { return };
        *s = seq;
        *range = None;
        self.selection += 1;
        p.selection = self.selection;
        p.instruction = Ok(Instruction::default());
        p.message = MessageIdentity::selected(&p.pick, cx);
        p.consent = false;
        p.previewing = false;
        p.refusal = None;
        cx.notify();
    }

    /// Cite `range` du message choisi (`None` : tout le message) et montre l'aperçu.
    pub fn set_range(&mut self, target: &str, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        self.edit(target, cx, |p| {
            if let Pick::Thread { range: r, .. } = &mut p.pick {
                *r = range;
            }
            p.previewing = true;
            p.refusal = None;
        });
    }

    pub fn set_consent(&mut self, target: &str, consent: bool, cx: &mut Context<Self>) {
        self.edit(target, cx, |p| {
            p.consent = consent;
            p.refusal = None;
        });
    }

    pub fn toggle_preview(&mut self, target: &str, cx: &mut Context<Self>) {
        self.edit(target, cx, |p| p.previewing = !p.previewing);
    }

    pub fn note_refusal(&mut self, target: &str, refusal: ExcerptRefusal, cx: &mut Context<Self>) {
        self.edit(target, cx, |p| p.refusal = Some(refusal));
    }

    /// Lecture autorisée de la PR choisie : ses seules informations approuvables. Le lien seul
    /// reste possible si elle échoue.
    ///
    /// Un lecteur asynchrone lit hors du fil d'interface (`reading`) ; la lecture est annulée si
    /// le choix est annulé, remplacé ou ajouté avant sa fin, et son résultat ignoré.
    pub fn read_pull(&mut self, target: &str, cx: &mut Context<Self>) {
        let Some(Pick::Pull { key, .. }) = self.picking.get(target).map(|p| p.pick.clone()) else { return };
        let now = match pull_source(cx) {
            None => Some(Access::Unavailable(no_pull_reader().into())),
            Some(source) => match source.read_now(&key) {
                Some(access) => Some(access),
                None => {
                    let reading = read_attributed(&source, &key, target_folder(target, cx), cx);
                    let (owner, wanted) = (target.to_string(), key.clone());
                    let task = cx.spawn(async move |this, cx| {
                        let access = reading.await;
                        let _ = this.update(cx, |d, cx| d.finish_pick_read(&owner, &wanted, access, cx));
                    });
                    self.pick_reads.insert(target.to_string(), task);
                    None
                }
            },
        };
        match now {
            Some(access) => self.apply_pull_read(target, access, None, cx),
            None => self.edit(target, cx, |p| {
                p.reading = true;
                p.refusal = None;
            }),
        }
    }

    fn finish_pick_read(&mut self, target: &str, key: &PullKey, access: Access<PullSnapshot>, cx: &mut Context<Self>) {
        self.pick_reads.remove(target);
        // Le choix a changé entre-temps : le résultat ne le concerne plus.
        let current = self.picking.get(target).is_some_and(|p| p.reading && matches!(&p.pick, Pick::Pull { key: k, read: None } if k == key));
        if current {
            self.apply_pull_read(target, access, Some(Instant::now()), cx);
        }
    }

    fn apply_pull_read(&mut self, target: &str, access: Access<PullSnapshot>, at: Option<Instant>, cx: &mut Context<Self>) {
        self.edit(target, cx, |p| {
            p.reading = false;
            let Pick::Pull { read, .. } = &mut p.pick else { return };
            if matches!(access, Access::Readable(_)) {
                p.read_at = at;
            }
            match access {
                Access::Readable(snap) => {
                    *read = Some(snap);
                    p.refusal = None;
                    p.previewing = true;
                }
                Access::Missing => p.refusal = Some(ExcerptRefusal::Reference(ReferenceRefusal::Stale(Staleness::Gone))),
                Access::Private => p.refusal = Some(ExcerptRefusal::Reference(ReferenceRefusal::Private)),
                Access::Unavailable(e) => p.refusal = Some(ExcerptRefusal::Reference(ReferenceRefusal::Unavailable(e))),
            }
        });
    }

    /// La référence telle qu'elle serait jointe maintenant.
    pub fn build(&self, target: &str, cx: &App) -> Result<Reference, ReferenceRefusal> {
        let p = self.picking.get(target).ok_or(ReferenceRefusal::Empty)?;
        let project = target_of(target, cx);
        let now = current_profile(cx);
        if p.profile != now {
            return Err(ReferenceRefusal::OtherProfile { expected: p.profile.clone(), found: now });
        }
        match &p.pick {
            Pick::Thread { task, seq, range } => {
                let seq = seq.ok_or(ReferenceRefusal::Empty)?;
                let reader = Prefetched::read(cx, [SourceKey::Message { task: task.clone(), seq }]);
                let instruction = p.instruction.as_ref().map_err(Clone::clone)?;
                if let Some(original) = &p.editing {
                    check(original, &p.profile, project.as_deref(), &reader)?;
                    let mut r = original.clone();
                    r.set_instruction(instruction)?;
                    return Ok(r);
                }
                let snap = match reader.message(task, seq) {
                    Access::Readable(m) => m,
                    Access::Missing => return Err(ReferenceRefusal::Stale(Staleness::Gone)),
                    Access::Private => return Err(ReferenceRefusal::Private),
                    Access::Unavailable(e) => return Err(ReferenceRefusal::Unavailable(e)),
                };
                if p.message.as_ref().is_some_and(|seen| seen != &MessageIdentity::of(&snap)) {
                    return Err(ReferenceRefusal::Stale(Staleness::Changed));
                }
                let mut r = quote(&snap, range.clone(), &p.profile, project.as_deref(), p.consent)?;
                r.set_instruction(instruction)?;
                Ok(r)
            }
            Pick::Pull { key, read: None } => Ok(pull_link(key.clone(), &p.profile)),
            Pick::Pull { read: Some(snap), .. } => pull_reference(snap, &p.profile, project.as_deref(), p.consent),
        }
    }

    /// Faut-il un accord pour la source choisie ? `(projet de la source, archivée)`.
    pub fn consent_needed(&self, target: &str, cx: &App) -> Option<(String, bool)> {
        let p = self.picking.get(target)?;
        let project = target_of(target, cx);
        match &p.pick {
            Pick::Thread { task, .. } => {
                let store = AgentsStore::try_global(cx)?;
                let s = store.read(cx);
                let view = s.tasks.get(task)?;
                let from = (!is_loose(task, &view.repo)).then(|| folder_key(&view.repo));
                let archived = is_archived(&s.catalog, task);
                needs_consent(from.as_deref(), project.as_deref(), archived).then(|| (project_name(task, &view.repo), archived))
            }
            Pick::Pull { key, read: Some(snap) } => {
                needs_consent(snap.project.as_deref(), project.as_deref(), false).then(|| (key.label(), false))
            }
            Pick::Pull { read: None, .. } => None,
        }
    }

    /// Joint (ou remplace) la référence choisie, vérifiée maintenant contre la version du
    /// brouillon vue à l'ouverture ; refusée, le choix reste ouvert avec son motif.
    pub fn confirm(&mut self, target: &str, cx: &mut Context<Self>) -> Result<Saved, ExcerptRefusal> {
        let Some(p) = self.picking.get(target).cloned() else { return Err(ExcerptRefusal::Missing) };
        let now = current_profile(cx);
        let result: Result<(String, Saved), ExcerptRefusal> = if now != p.profile {
            Err(ExcerptRefusal::OtherProfile { expected: p.profile.clone(), found: now })
        } else {
            match self.build(target, cx) {
                Err(refusal) => Err(ExcerptRefusal::Reference(refusal)),
                Ok(reference) => {
                    // Un lien seul ne lit rien.
                    let mut reader = if reference.link_only() {
                        Prefetched::default()
                    } else {
                        Prefetched::read_with(cx, [reference.source.clone()], |k| self.fresh_pull(target, k).cloned())
                    };
                    // Un lecteur asynchrone ne relit pas à l'ajout : la PR est celle lue juste
                    // avant à la demande et montrée en aperçu, gardée comme lecture du brouillon.
                    if let Pick::Pull { key, read: Some(snap) } = &p.pick
                        && reader.pending().contains(key)
                    {
                        reader.hold(snap.clone());
                    }
                    let (scope, project) = (scope(target, cx), target_of(target, cx));
                    DraftsStore::global(cx).update(cx, |d, cx| match &p.replacing {
                        Some(id) => d.replace_reference(&scope, p.seen, id, reference, project.as_deref(), &reader, cx).map(|saved| (id.clone(), saved)),
                        None => d.add_reference(&scope, p.seen, reference, project.as_deref(), &reader, cx),
                    })
                }
            }
        };
        let result = match result {
            Ok((id, saved)) => {
                if let Some(Pick::Pull { key, read: Some(snap) }) = self.picking.get(target).map(|p| &p.pick)
                    && let Some(at) = p.read_at
                {
                    // La lecture asynchrone qui a servi à l'ajout vaut pour l'envoi, à son heure.
                    let check = self.pulls.entry(target.to_string()).or_default().entry(key.clone()).or_default();
                    check.done = Some((Access::Readable(snap.clone()), at));
                }
                self.pick_reads.remove(target);
                self.picking.remove(target);
                // Vérifiée à l'instant par l'ajout : à jour, sans nouvelle lecture.
                let checks = self.checks.entry(target.to_string()).or_default();
                checks.retain(|(i, _)| *i != id);
                checks.push((id, Ok(())));
                Ok(saved)
            }
            Err(refusal) => Err(refusal),
        };
        match &result {
            Ok(_) => {}
            Err(refusal) => {
                if let Some(p) = self.picking.get_mut(target) {
                    p.refusal = Some(refusal.clone());
                }
            }
        }
        cx.notify();
        result
    }

    /// Relit la version du brouillon après un refus de version (deux fenêtres).
    pub fn review_again(&mut self, target: &str, cx: &mut Context<Self>) {
        let seen = DraftsStore::global(cx).read(cx).excerpts_version(target);
        let profile = current_profile(cx);
        self.edit(target, cx, |p| {
            if p.editing.is_some() || p.profile != profile {
                return;
            }
            p.seen = seen;
            p.refusal = None;
        });
    }

    pub fn cancel(&mut self, target: &str, cx: &mut Context<Self>) {
        // Annule aussi la lecture en cours du choix.
        self.pick_reads.remove(target);
        if self.picking.remove(target).is_some() {
            cx.notify();
        }
    }

    /// Relit l'état des références du brouillon `task` (retour sur le brouillon, retrait, refus
    /// d'envoi). Une PR que le lecteur ne lit pas sans attente est lue hors du fil d'interface
    /// si sa dernière lecture n'est plus fraîche ; sa carte dit « vérification » jusqu'au
    /// résultat. Les lectures des PR retirées du brouillon sont annulées.
    pub fn refresh_checks(&mut self, task: &str, cx: &mut Context<Self>) {
        let profile = current_profile(cx);
        let target = target_of(task, cx);
        let sources = draft_sources(cx, task);
        let wanted: HashSet<PullKey> = sources.iter().filter_map(|s| if let SourceKey::Pull(k) = s { Some(k.clone()) } else { None }).collect();
        if let Some(pulls) = self.pulls.get_mut(task) {
            // Abandonnées, les lectures en cours sont annulées.
            pulls.retain(|k, _| wanted.contains(k));
        }
        let reader = Prefetched::read_with(cx, sources, |k| self.fresh_pull(task, k).cloned());
        for key in reader.pending().clone() {
            self.start_pull_check(task, key, cx);
        }
        let drafts = DraftsStore::global(cx);
        let drafts = drafts.read(cx);
        // Une PR en cours de vérification n'a pas encore d'état : sa carte le dit à part.
        let waiting: HashSet<String> = drafts
            .excerpt_set(task)
            .map(|s| {
                s.references()
                    .filter(|r| matches!(&r.source, SourceKey::Pull(k) if !r.link_only() && reader.pending().contains(k)))
                    .map(|r| r.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let checks = drafts.reference_checks(task, &profile, target.as_deref(), &reader);
        let checks = checks.into_iter().filter(|(id, _)| !waiting.contains(id)).collect();
        self.checks.insert(task.to_string(), checks);
        cx.notify();
    }

    /// Lance la lecture de `key` pour le brouillon `task`, sauf si elle est déjà en cours.
    fn start_pull_check(&mut self, task: &str, key: PullKey, cx: &mut Context<Self>) {
        let Some(source) = pull_source(cx) else { return };
        if self.pulls.get(task).and_then(|p| p.get(&key)).is_some_and(|c| c.pending.is_some()) {
            return;
        }
        let reading = read_attributed(&source, &key, target_folder(task, cx), cx);
        let (owner, wanted) = (task.to_string(), key.clone());
        let pending = cx.spawn(async move |this, cx| {
            let access = reading.await;
            let _ = this.update(cx, |d, cx| d.finish_pull_check(&owner, &wanted, access, cx));
        });
        self.pulls.entry(task.to_string()).or_default().entry(key).or_default().pending = Some(pending);
    }

    fn finish_pull_check(&mut self, task: &str, key: &PullKey, access: Access<PullSnapshot>, cx: &mut Context<Self>) {
        let Some(check) = self.pulls.get_mut(task).and_then(|p| p.get_mut(key)) else { return };
        check.pending = None;
        check.done = Some((access, Instant::now()));
        // Lecture fraîche : rien n'est relancé, les cartes prennent leur état.
        self.refresh_checks(task, cx);
    }

    /// La dernière lecture terminée de `key` pour le brouillon `task`, si elle est fraîche.
    fn fresh_pull(&self, task: &str, key: &PullKey) -> Option<&Access<PullSnapshot>> {
        let (access, at) = self.pulls.get(task)?.get(key)?.done.as_ref()?;
        (at.elapsed() < self.pull_fresh).then_some(access)
    }

    /// La PR `key` du brouillon `task` est-elle en cours de lecture ?
    pub fn pull_checking(&self, task: &str, key: &PullKey) -> bool {
        self.pulls.get(task).and_then(|p| p.get(key)).is_some_and(|c| c.pending.is_some())
    }

    /// Le brouillon `task` est parti (ou abandonné) : ses lectures de PR en cours sont annulées
    /// et leurs résultats oubliés.
    pub fn forget_pulls(&mut self, task: &str, cx: &mut Context<Self>) {
        let mut changed = self.pulls.remove(task).is_some();
        // La lecture encore en cours dans le panneau de ce brouillon est annulée aussi.
        if self.pick_reads.remove(task).is_some() {
            if let Some(p) = self.picking.get_mut(task) {
                p.reading = false;
            }
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// L'état relu de la référence `id` du brouillon `task`.
    pub fn check_of(&self, task: &str, id: &str) -> Option<&Result<(), ReferenceRefusal>> {
        self.checks.get(task)?.iter().find(|(i, _)| i == id).map(|(_, c)| c)
    }
}

/// Garde `field` (le texte du message choisi, pour y sélectionner un passage) en accord avec le
/// choix en cours de `target`. À appeler au rendu du compositeur.
pub fn sync_field(field: &mut Option<(String, Entity<TextareaState>)>, target: &str, window: &mut Window, cx: &mut App) {
    let desk = QuoteDesk::global(cx);
    let wanted = desk.read(cx).picking(target).and_then(|p| match &p.pick {
        Pick::Thread { task, seq: Some(seq), range } if p.editing.is_none() && p.profile == current_profile(cx) => {
            Some((task.clone(), *seq, range.clone(), p.message.is_none()))
        }
        _ => None,
    });
    let Some((task, seq, range, first_read)) = wanted else {
        *field = None;
        return;
    };
    let message = AgentsStore::try_global(cx).and_then(|s| match read_message(s.read(cx), &task, seq) {
        Access::Readable(m) => Some(m),
        _ => None,
    });
    let Some(message) = message else {
        *field = None;
        return;
    };
    // L’ouverture peut avoir précédé le chargement du transcript. Lier la consigne à la
    // première version montrée, même si le message est remplacé pendant la saisie.
    if first_read {
        desk.update(cx, |d, _| {
            if let Some(p) = d.picking.get_mut(target) {
                p.message = Some(MessageIdentity::of(&message));
            }
        });
    }
    let text = message.text;
    let range = range.filter(|r| !r.is_empty() && r.len() < text.len() && text.get(r.clone()).is_some());
    let key = format!("{task}:{seq}:{range:?}:{}", digest(&text));
    if field.as_ref().is_some_and(|(k, _)| *k == key) {
        return;
    }
    let input = cx.new(|cx| {
        let mut state = TextareaState::new(window, cx).auto_grow(2, 8);
        state.set_value(text, window, cx);
        if let Some(range) = range {
            state.set_selected_range(range, cx);
        }
        state
    });
    *field = Some((key, input));
}

// --- Libellés --------------------------------------------------------------------------------

/// Ce que dit une carte d'une référence : nom et détails.
pub fn reference_labels(r: &Reference) -> (String, Vec<String>) {
    match &r.source {
        SourceKey::Message { seq, .. } => {
            let mut details = Vec::new();
            if !r.place.is_empty() {
                details.push(r.place.clone());
            }
            details.push(tr_format!("message {seq}", "message {seq}"));
            details.push(if r.range.is_some() { tr("passage", "passage").to_string() } else { tr("whole message", "message entier").to_string() });
            (r.label.clone(), details)
        }
        SourceKey::Pull(key) if r.link_only() => (key.label(), vec![tr("link only, not read", "lien seul, non lu").to_string()]),
        SourceKey::Pull(key) => {
            let head: String = r.version.as_deref().unwrap_or_default().chars().take(7).collect();
            let mut details = vec![key.label()];
            if let Some(facts) = &r.pull {
                details.push(pull_state_label(&facts.state));
                if let Some(base) = &facts.base {
                    details.push(tr_format!("base {base}", "base {base}"));
                }
            }
            details.push(tr_format!("head {head}", "tête {head}"));
            (r.label.clone(), details)
        }
    }
}

/// L'état lu d'une PR, dans la langue de l'interface (la pièce envoyée garde `OPEN`, etc.).
fn pull_state_label(state: &str) -> String {
    match state {
        "OPEN" => tr("open", "ouverte").into(),
        "MERGED" => tr("merged", "fusionnée").into(),
        "CLOSED" => tr("closed", "fermée").into(),
        other => other.to_lowercase(),
    }
}

/// Le motif montré pour une référence relue.
pub fn check_notice(check: &Result<(), ReferenceRefusal>) -> Option<String> {
    check.as_ref().err().map(ReferenceRefusal::message)
}

fn reference_icon(r: &Reference) -> Lucide {
    match r.source {
        SourceKey::Message { .. } => Lucide::MessageSquare,
        SourceKey::Pull(_) => Lucide::GitPullRequest,
    }
}

/// La notice d'un message cité rouvert que le fil ne contient plus (compacté, retiré, autre
/// époque) : le fil s'ouvre sans défiler.
pub fn quoted_message_missing() -> &'static str {
    tr(
        "Quoted message not found: it may have been compacted or removed.",
        "Message cité introuvable : il a peut-être été compacté ou retiré.",
    )
}

/// La notice d'un message cité sous un autre profil : son numéro ne désigne rien ici.
pub fn quoted_message_other_profile() -> &'static str {
    tr(
        "Quoted message not found: it was quoted with another profile.",
        "Message cité introuvable : il a été cité avec un autre profil.",
    )
}

/// Une citation envoyée garde son instantané. Le numéro désigne le journal du même
/// profil uniquement. Le fil traite une ouverture différée et les entrées retirées.
pub(super) fn open_sent_source(task: &str, seq: i64, profile: &str, version: &str, cx: &mut App) {
    let Some(store) = AgentsStore::try_global(cx) else { return };
    let s = store.read(cx);
    if profile != current_profile(cx) {
        toast(cx, quoted_message_other_profile(), Tone::Warning, ToastOptions::default());
    } else if !s.tasks.contains_key(task) {
        toast(cx, ReferenceRefusal::Stale(Staleness::Gone).message(), Tone::Error, ToastOptions::default());
    } else {
        store.update(cx, |s, cx| s.reveal_entry_at_version(task, seq, Some(version.to_owned()), cx));
    }
}

/// « Ouvrir la source » : le fil exact, défilé jusqu'au message cité par son fil (voir
/// `AgentsStore::reveal_entry`), ou l'URL de la PR. Rien n'est lu ni ajouté au brouillon.
fn open_source(r: &Reference, cx: &mut App) {
    match source_target(r) {
        SourceTarget::Thread { task, seq } => {
            let Some(store) = AgentsStore::try_global(cx) else { return };
            if !store.read(cx).tasks.contains_key(&task) {
                toast(cx, ReferenceRefusal::Stale(Staleness::Gone).message(), Tone::Error, ToastOptions::default());
            } else if r.profile != current_profile(cx) {
                store.update(cx, |s, cx| s.open_session(&task, false, cx));
                toast(cx, quoted_message_other_profile(), Tone::Warning, ToastOptions::default());
            } else {
                // La session vient d'être vue : elle existe, la demande est posée.
                store.update(cx, |s, cx| s.reveal_entry(&task, seq, cx));
            }
        }
        SourceTarget::Url(url) => cx.open_url(&url),
    }
}

// --- Vues ------------------------------------------------------------------------------------

/// La carte d'une référence dans le brouillon : source, état relu, aperçu exact, ouverture de
/// la source, remplacement et retrait.
pub(super) fn reference_card(_index: usize, task: &str, version: u64, r: Reference, th: &ThreadTheme, cx: &mut App) -> impl IntoElement {
    let desk = QuoteDesk::global(cx);
    let check = desk.read(cx).check_of(task, &r.id).cloned();
    let (name, details) = reference_labels(&r);
    let state = check.as_ref().and_then(check_notice);
    let checking = match &r.source {
        SourceKey::Pull(key) if !r.link_only() => desk.read(cx).pull_checking(task, key) && check.is_none(),
        _ => false,
    };
    let stale = check.as_ref().is_some_and(|c| c.as_ref().is_err_and(|e| e.is_stale() || matches!(e, ReferenceRefusal::NeedsConsent { .. })));
    let (open_ref, replace_ref) = (r.clone(), r.clone());
    let (remove_task, remove_id) = (task.to_string(), r.id.clone());
    let replace_task = task.to_string();
    let id = |what: &str| SharedString::from(format!("reference-{what}-{}", r.id));
    let remove = th_icon_button(id("remove"), Lucide::X, tr_format!("Remove {name}", "Retirer {name}"), th)
        .size(th.rem(1.25))
        .on_click(move |_, _, cx| {
            let result = ExcerptInbox::global(cx).update(cx, |b, cx| b.remove(&remove_task, &remove_id, version, cx));
            match result {
                Ok(_) => QuoteDesk::global(cx).update(cx, |d, cx| d.refresh_checks(&remove_task, cx)),
                Err(refusal) => {
                    toast(cx, refusal.message(), Tone::Error, ToastOptions::default());
                }
            }
        })
        .test_support();
    let open = th_icon_button(id("open"), Lucide::ExternalLink, tr_format!("Open source of {name}", "Ouvrir la source de {name}"), th)
        .size(th.rem(1.25))
        .on_click(move |_, _, cx| open_source(&open_ref, cx))
        .test_support();
    let replace = th_text_button(id("replace"), tr("Replace", "Remplacer"), true, th)
        .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.begin_replace(&replace_task, &replace_ref, cx)))
        .test_support();
    let body = if r.link_only() {
        notice(id("link"), words(&r, tr(
            "Only the link will be sent. Inser hasn’t read this pull request.",
            "Seul le lien partira. Inser n’a pas lu cette pull request.",
        )), th.muted_fg, th)
        .test_support()
        .into_any_element()
    } else {
        preview(id("preview"), &r.text, th).test_support().into_any_element()
    };
    let consent = r.consent.as_ref().map(|c| {
        let text = if c.archived {
            tr("Transfer from an archived thread allowed", "Transfert depuis un fil archivé autorisé").to_string()
        } else {
            tr_format!("Transfer from {} allowed", "Transfert depuis {} autorisé", if r.place.is_empty() { r.origin.as_str() } else { r.place.as_str() })
        };
        notice(id("consent"), text, th.muted_fg, th).test_support()
    });
    div()
        .id(SharedString::from(format!("reference-{}", r.id)))
        .role(gpui_kit::Role::ListItem)
        .aria_label(SharedString::from(format!("{name}, {}", details.join(", "))))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(th.accent)
        .p(px(6.0))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.0))
                .text_size(th.text(size::XS))
                .text_color(th.foreground)
                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(reference_icon(&r)).with_size(th.rem(0.75))))
                .child(div().min_w_0().truncate().child(crate::widgets::overflow_text("reference-name", name.clone())))
                .child(div().flex_1().min_w_0().truncate().text_color(th.muted_fg).child(details.join(" · ")))
                .child(open)
                .child(remove),
        )
        .children(state.map(|text| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(notice(id("state"), text, th.warning_fg, th).flex_1().test_support())
                .when(stale, |d| d.child(replace))
        }))
        .when(checking, |d| {
            d.child(
                notice(id("checking"), words(&r, tr(
                    "Checking this pull request… It will be sent once checked.",
                    "Vérification de cette pull request… Elle partira une fois vérifiée.",
                )), th.muted_fg, th)
                .role(gpui_kit::Role::Status)
                .test_support(),
            )
        })
        .children(consent)
        .when(r.masked > 0, |d| d.child(notice(id("masked"), super::attachments::masked_label(r.masked), th.muted_fg, th)))
        .child(body)
        .when(matches!(r.source, SourceKey::Message { .. }) && r.profile == current_profile(cx), |d| d.child(instruction::card(task, version, &r, th)))
        .test_support()
}

/// Le choix en cours pour le brouillon `target` : source désambiguïsée, passage, accord,
/// aperçu exact et refus éventuel ; « Ajouter » (ou « Remplacer ») la joint, rien n'entre avant.
#[derive(IntoElement)]
pub struct ReferencePanel {
    target: String,
    field: Option<Entity<TextareaState>>,
}

impl ReferencePanel {
    pub fn new(target: impl Into<String>, field: Option<Entity<TextareaState>>) -> Self {
        Self { target: target.into(), field }
    }
}

impl RenderOnce for ReferencePanel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let desk = QuoteDesk::global(cx);
        let Some(p) = desk.read(cx).picking(&self.target).cloned() else { return div().into_any_element() };
        let th = ThreadTheme::get(cx);
        let target = self.target.clone();
        let built = desk.read(cx).build(&target, cx);
        let editing = p.editing.is_some();
        let consent_needed = desk.read(cx).consent_needed(&target, cx).filter(|_| !editing);
        let title = if editing {
            tr("Instruction for this quote", "Consigne pour cette citation")
        } else if p.replacing.is_some() {
            tr("Replace reference", "Remplacer la référence")
        } else {
            tr("Quote in this message", "Citer dans ce message")
        };
        let mut panel = div()
            .id("reference-panel")
            .role(gpui_kit::Role::Dialog)
            .aria_label(title)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .mb(px(8.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .test_support()
            .child(div().th_role(typography::MENU_ITEM, &th).text_color(th.foreground).child(title));
        if matches!(built, Err(ReferenceRefusal::OtherProfile { .. })) {
            return panel.child(notice("reference-build-refusal", tr(
                "The profile changed. Cancel and select the quote again.",
                "Le profil a changé. Annule et sélectionne à nouveau la citation.",
            ), th.error_fg, &th).test_support())
                .child(th_text_button("reference-cancel", tr("Cancel", "Annuler"), true, &th)
                    .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.cancel(&target, cx)))
                    .test_support())
                .into_any_element();
        }
        match &p.pick {
            Pick::Thread { task, seq, .. } => {
                let store = AgentsStore::try_global(cx);
                let (source, listed) = match &store {
                    Some(s) => {
                        let s = s.read(cx);
                        let place = s.tasks.get(task).map(|t| project_name(task, &t.repo)).unwrap_or_default();
                        let archived = is_archived(&s.catalog, task);
                        let mut line = format!("{} · {place}", s.title_of(task));
                        if archived {
                            line = tr_format!("{line} · archived", "{line} · archivée");
                        }
                        (line, quotable_messages(s, task))
                    }
                    None => (task.clone(), None),
                };
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(th.text(size::XS))
                        .text_color(th.muted_fg)
                        .child(Icon::new(Lucide::MessageSquare).with_size(th.rem(0.75)))
                        .child(div().min_w_0().truncate().child(source)),
                );
                match (seq, listed) {
                    (_, None) => {
                        panel = panel.child(notice("reference-loading", tr(
                            "This thread’s messages aren’t loaded. Open the thread, then quote again.",
                            "Les messages de ce fil ne sont pas chargés. Ouvre le fil, puis cite de nouveau.",
                        ), th.muted_fg, &th));
                    }
                    (None, Some(messages)) => {
                        panel = panel.child(
                            div()
                                .id("reference-messages")
                                .role(gpui_kit::Role::List)
                                .aria_label(tr("Messages to quote", "Messages à citer"))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .max_h(th.rem(10.0))
                                .overflow_y_scroll()
                                .children(messages.into_iter().map(|(seq, by, text)| {
                                    let first: String = text.lines().next().unwrap_or_default().chars().take(80).collect();
                                    let who = if by == "user" { tr("You", "Toi") } else { tr("Agent", "Agent") };
                                    let target = target.clone();
                                    th_text_button(SharedString::from(format!("reference-message-{seq}")), format!("{who} · {first}"), true, &th)
                                        .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.choose_message(&target, Some(seq), cx)))
                                        .test_support()
                                })),
                        );
                    }
                    (Some(_), Some(_)) => {
                        if let Some(field) = self.field.clone().filter(|_| !editing) {
                            let (whole, part, other) = (target.clone(), target.clone(), target.clone());
                            let selection_field = field.clone();
                            panel = panel
                                .child(
                                    div().id("reference-field").rounded(px(6.0)).bg(th.code_background).px(px(6.0)).font_family(FONT_MONO).text_size(th.text(size::XS))
                                        .test_support()
                                        .child(Textarea::new(&field).appearance(false).aria_label(tr(
                                            "Message to quote. Select the words to quote.",
                                            "Message à citer. Sélectionne les mots à citer.",
                                        ))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .child(th_text_button("reference-other", tr("Other message", "Autre message"), true, &th)
                                            .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.choose_message(&other, None, cx))))
                                        .child(th_text_button("reference-whole", tr("Quote whole message", "Citer tout le message"), true, &th)
                                            .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.set_range(&whole, None, cx)))
                                            .test_support())
                                        .child(th_text_button("reference-quote", tr("Quote selection", "Citer la sélection"), false, &th)
                                            .on_click(move |_, _, cx| quote_selection(&part, &selection_field, cx))
                                            .test_support()),
                                );
                        }
                    }
                }
            }
            Pick::Pull { key, read } => {
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(th.text(size::XS))
                        .text_color(th.muted_fg)
                        .child(Icon::new(Lucide::GitPullRequest).with_size(th.rem(0.75)))
                        .child(div().min_w_0().truncate().child(format!("{} · {}", key.label(), key.host))),
                );
                match read {
                    None if p.reading => {
                        panel = panel
                            .child(notice("reference-link-only", key.forge.words(tr(
                                "Only the link will be sent. Inser hasn’t read this pull request.",
                                "Seul le lien partira. Inser n’a pas lu cette pull request.",
                            )), th.muted_fg, &th).test_support())
                            .child(
                                notice("reference-reading", tr(
                                    "Reading title, state, base and head…",
                                    "Lecture du titre, de l’état, de la base et de la tête…",
                                ), th.muted_fg, &th)
                                .role(gpui_kit::Role::Status)
                                .test_support(),
                            );
                    }
                    None => {
                        let reader = pull_reader_available(cx);
                        let read_target = target.clone();
                        panel = panel
                            .child(notice("reference-link-only", key.forge.words(tr(
                                "Only the link will be sent. Inser hasn’t read this pull request.",
                                "Seul le lien partira. Inser n’a pas lu cette pull request.",
                            )), th.muted_fg, &th).test_support())
                            .when(reader, |d| {
                                d.child(div().flex().child(
                                    th_text_button("reference-read-pull", tr("Read title, state and head", "Lire le titre, l’état et la tête"), true, &th)
                                        .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.read_pull(&read_target, cx)))
                                        .test_support(),
                                ))
                            })
                            .when(!reader, |d| d.child(notice("reference-no-reader", tr(
                                "Pull request details can’t be read here yet.",
                                "Les informations des pull requests ne peuvent pas encore être lues ici.",
                            ), th.muted_fg, &th)));
                    }
                    Some(_) => {
                        panel = panel.child(notice("reference-approved", tr(
                            "Only the title, state, base and head below will be sent. No description, comments or commits.",
                            "Seuls le titre, l’état, la base et la tête ci-dessous partiront. Ni description, ni commentaires, ni commits.",
                        ), th.muted_fg, &th).test_support());
                    }
                }
            }
        }
        let selected = matches!(p.pick, Pick::Thread { seq: Some(_), .. });
        let instruction_input = if selected && (editing || self.field.is_some()) {
            let (field, input) = instruction::field(&target, &p, &th, window, cx);
            panel = panel.child(field);
            Some(input)
        } else {
            None
        };
        if let Some((from, archived)) = consent_needed {
            let consent_target = target.clone();
            let on = p.consent;
            let text = if archived {
                tr("This thread is archived. Its passage will only be sent if you allow it.", "Ce fil est archivé. Son passage ne partira que si tu l’autorises.").to_string()
            } else {
                tr_format!(
                    "This source belongs to {from}, another project. It will only be sent if you allow the transfer.",
                    "Cette source appartient à {from}, un autre projet. Elle ne partira que si tu autorises le transfert."
                )
            };
            // `min_w_0` : sans lui, l'avertissement garde la largeur de sa ligne entière, ne se
            // replie pas et pousse le bouton hors de la carte (GH3, N2).
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(notice("reference-consent-needed", text, th.warning_fg, &th).flex_1().min_w_0().test_support())
                    .child(
                        th_text_button(
                            "reference-consent",
                            if on { tr("Transfer allowed", "Transfert autorisé") } else { tr("Allow transfer", "Autoriser le transfert") },
                            on,
                            &th,
                        )
                        .aria_label(if on { tr("Withdraw transfer permission", "Retirer l’autorisation de transfert") } else { tr("Allow transfer", "Autoriser le transfert") })
                        .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.set_consent(&consent_target, !on, cx)))
                        .test_support(),
                    ),
            );
        }
        if p.previewing || (selected && built.is_err() && !matches!(built, Err(ReferenceRefusal::NeedsConsent { .. }))) {
            panel = panel.child(match &built {
                Ok(r) => preview("reference-exact", &reference_block(r), &th).into_any_element(),
                Err(refusal) => notice("reference-build-refusal", refusal.message(), th.error_fg, &th).test_support().into_any_element(),
            });
        }
        let stale = !editing && matches!(p.refusal, Some(ExcerptRefusal::StaleVersion { .. }));
        // Lecture de la PR refusée : son motif reste lisible, et le lien seul (annoncé non lu)
        // peut encore être joint ; rien de la PR n'est lu à l'envoi.
        let link_fallback = matches!(p.pick, Pick::Pull { read: None, .. }) && matches!(p.refusal, Some(ExcerptRefusal::Reference(_)));
        let can_add = built.is_ok() && !p.reading && (p.refusal.is_none() || link_fallback);
        let (cancel, review, show, add) = (target.clone(), target.clone(), target.clone(), target.clone());
        panel
            .children(p.refusal.as_ref().map(|r| notice("reference-refusal", r.message(), th.error_fg, &th).test_support()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(6.0))
                    .child(th_text_button("reference-cancel", tr("Cancel", "Annuler"), true, &th)
                        .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.cancel(&cancel, cx)))
                        .test_support())
                    .child(th_text_button("reference-preview-toggle", if p.previewing { tr("Hide preview", "Masquer l’aperçu") } else { tr("Preview", "Prévisualiser") }, true, &th)
                        .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.toggle_preview(&show, cx)))
                        .test_support())
                    .when(stale, |d| {
                        d.child(th_text_button("reference-review", tr("Review again", "Relire"), true, &th)
                            .on_click(move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.review_again(&review, cx)))
                            .test_support())
                    })
                    .when(can_add, |d| {
                        let label = if editing { tr("Save", "Enregistrer") } else if p.replacing.is_some() { tr("Replace", "Remplacer") } else { tr("Add", "Ajouter") };
                        d.child(th_text_button("reference-add", label, false, &th)
                            .on_click(move |_, _, cx| {
                                QuoteDesk::global(cx).update(cx, |d, cx| {
                                    // La dernière frappe peut précéder son événement Change.
                                    // Un clic issu d’une autre sélection ne confirme rien.
                                    let Some(active) = d.picking(&add) else { return };
                                    if active.selection != p.selection || active.pick != p.pick || active.seen != p.seen || active.consent != p.consent {
                                        return;
                                    }
                                    if let Some(input) = &instruction_input {
                                        let now = quote_instruction(&input.read(cx).value());
                                        if active.instruction != p.instruction && active.instruction != now {
                                            return;
                                        }
                                        let invalid = now.is_err();
                                        d.change_instruction(&add, p.selection, now, cx);
                                        if invalid {
                                            return;
                                        }
                                    }
                                    // Le motif d’un refus reste affiché dans le panneau.
                                    let _ = d.confirm(&add, cx);
                                });
                            })
                            .test_support())
                    }),
            )
            .into_any_element()
    }
}

/// « Citer la sélection » : le passage sélectionné dans le message, à condition que le texte
/// montré soit resté celui du message.
fn quote_selection(target: &str, field: &Entity<TextareaState>, cx: &mut App) {
    let (value, range) = {
        let f = field.read(cx);
        (f.value().to_string(), f.selected_range())
    };
    let desk = QuoteDesk::global(cx);
    let source = desk.read(cx).picking(target).and_then(|p| match &p.pick {
        Pick::Thread { task, seq: Some(seq), .. } => Some((task.clone(), *seq)),
        _ => None,
    });
    let current = source.and_then(|(task, seq)| {
        AgentsStore::try_global(cx).and_then(|s| match read_message(s.read(cx), &task, seq) {
            Access::Readable(m) => Some(m.text),
            _ => None,
        })
    });
    let refusal = match current {
        None => Some(ReferenceRefusal::Stale(Staleness::Gone)),
        Some(text) if text != value => Some(ReferenceRefusal::OutOfRange),
        Some(_) if range.is_empty() => Some(ReferenceRefusal::Empty),
        Some(_) => None,
    };
    desk.update(cx, |d, cx| match refusal {
        Some(r) => d.note_refusal(target, ExcerptRefusal::Reference(r), cx),
        None => d.set_range(target, Some(range), cx),
    });
}

#[cfg(test)]
#[path = "references_tests.rs"]
mod tests;
