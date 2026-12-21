//! Panneau de session (lot 4, V2, AC-4.4). La fiche de la session active se place à côté du fil
//! quand la colonne tient. Sinon elle flotte sur le fil à la demande.
//! Ce qu'elle montre du harness vient de ce que la fenêtre a déjà lu ; ce qu'elle montre de
//! la machine (branche du projet, serveurs locaux, pull request) est lu par `inser-core`
//! (`git_status`, `session_panel::session_servers`, `session_panel::session_pull_request`), à
//! l'ouverture, au changement de session, toutes les 15 s tant qu'elle est ouverte (sauf `gh`, qui
//! va sur le réseau) et sur « Actualiser ».
//!
//! Store : [`SessionPanel`] (`useSessionPanel`), global ; événement [`SessionPanelEvent`].

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::LazyLock;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global};
use inser_core::i18n::tr;
use inser_core::tr_format;
use regex::Regex;

use crate::harness::{Block, Entry, MessageKind, Role};
use crate::persist::{Storage, storage};
use crate::toasts::{Tone, toast};

mod sections;
pub use sections::{PanelSections, Section, SectionEdit};
/// US17 : intention de squash liée à la révision attendue, revalidée puis rapprochée.
pub mod squash;

/// Un port en écoute d'un processus de la session (`inser_core::session_panel::Server`).
pub use inser_core::session_panel::Server;
/// La pull request de la branche du projet, selon `gh pr view`.
pub use inser_core::session_panel::PullRequest;

/// Ce qu'une lecture a donné (la valeur précédente gardée pendant la relecture ou après un échec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load<T> {
    Loading { value: Option<T> },
    Ready { value: T },
    Error { error: String, value: Option<T> },
}

/// Les serveurs des processus d'inser qui travaillent dans `roots` (worktree, projet), sur le
/// runtime de `Core` (`inser_ui::core::run`).
pub fn session_servers(cx: &App, roots: Vec<String>) -> impl Future<Output = Result<Vec<Server>, String>> + 'static {
    inser_ui::core::run(cx, move |_| inser_core::session_panel::session_servers(roots))
}

/// `gh pr view` dans le projet (12 s au plus) ; `None` : aucune pour sa branche.
pub fn session_pull_request(cx: &App, repo: String) -> impl Future<Output = Result<Option<PullRequest>, String>> + 'static {
    inser_ui::core::run(cx, move |_| inser_core::session_panel::session_pull_request(PathBuf::from(repo)))
}

/// Toutes les 15 s tant que le panneau est ouvert.
pub const PANEL_EVERY_MS: u64 = 15_000;

/// L'état d'une pull request, en français (`state` : `OPEN`, `MERGED`, `CLOSED`).
pub fn pr_state(state: &str, is_draft: bool) -> &'static str {
    match state {
        "MERGED" => tr("merged", "fusionnée"),
        "CLOSED" => tr("closed", "fermée"),
        _ if is_draft => tr("draft", "brouillon"),
        _ => tr("open", "ouverte"),
    }
}

static PR_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/(?:pull|merge_requests|pull-requests)/(\d+)$").expect("regex"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z]+://").expect("regex"));

/// Le nom court d'un lien de pull request : `#123` chez GitHub ou GitLab, sinon l'adresse sans protocole.
pub fn pr_label(url: &str) -> String {
    let path = url.trim_end_matches('/');
    if let Some(m) = PR_NUMBER.captures(path) {
        return format!("#{}", &m[1]);
    }
    SCHEME.replace(path, "").into_owned()
}

/// L'adresse d'un serveur local.
pub fn server_url(port: u16) -> String {
    format!("http://localhost:{port}")
}

static LOOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[\\/]sessions[\\/]desk-[^\\/]+[\\/]?$").expect("regex"));

/// Une session sans projet : son dossier est un dossier de session du harness.
pub fn loose_repo(repo: &str) -> bool {
    LOOSE.is_match(repo)
}

/// La branche du projet : son nom, ou la HEAD détachée et son commit.
pub fn branch_label(head: Option<&str>, oid: Option<&str>) -> String {
    match (head, oid) {
        (Some(head), _) if !head.is_empty() => head.to_string(),
        (_, Some(oid)) if !oid.is_empty() => tr_format!("Detached HEAD ({})", "HEAD détachée ({})", oid.chars().take(7).collect::<String>()),
        _ => tr("Repository with no commits", "Dépôt sans commit").into(),
    }
}

/// Au-delà, le récapitulatif est coupé à quatre lignes.
pub const RECAP_FOLD: usize = 160;

/// Le récapitulatif : la dernière réponse de l'agent (ses mots `final`, sinon ses derniers mots),
/// en un paragraphe ; `None` tant qu'il n'a rien dit.
pub fn recap(entries: &[Entry]) -> Option<String> {
    let mut last = None;
    // Une fiche par fenêtre peut être visible pendant le flux. Ne pas reconstruire
    // les paragraphes de toute la conversation pour en afficher un seul.
    for e in entries.iter().rev().filter(|e| e.role == Role::Assistant) {
        let finished = e.message == Some(MessageKind::Final);
        if !finished && last.is_some() {
            continue;
        }
        let mut text = String::new();
        for word in e.content.iter().filter_map(Block::message_text).flat_map(str::split_whitespace) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
        if text.is_empty() {
            continue;
        }
        if finished {
            return Some(text);
        }
        last = Some(text);
    }
    last
}

/// Le panneau s'est ouvert ou fermé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPanelEvent {
    Toggled(bool),
}

const CLOSED_PANELS_KEY: &str = "inser.agents.closedSessionPanels";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presentation {
    Column,
    Hidden,
    Floating,
}

/// Le choix permanent suit le fil. La place de la colonne appartient à sa fenêtre et ne doit
/// jamais modifier ce choix : rétrécir puis agrandir retrouve la fiche telle qu'elle était.
#[derive(Debug)]
pub struct SessionPanel {
    pub sections: Entity<PanelSections>,
    closed_inline: Rc<RefCell<BTreeSet<String>>>,
    /// Seul le fil actif mesuré peut recevoir une demande explicite dans cette fenêtre.
    layout: Option<(String, Presentation)>,
    /// Une ouverture demandée avant la mesure de sa session (« Montrer les changements » change
    /// de volet) : prise à la mesure suivante si la colonne tient, oubliée sinon.
    pending_open: Option<String>,
    storage: Storage,
}

impl EventEmitter<SessionPanelEvent> for SessionPanel {}

struct SessionPanelGlobal(Entity<SessionPanel>);
impl Global for SessionPanelGlobal {}

impl SessionPanel {
    fn new(storage: Storage, cx: &mut App) -> Self {
        let closed_inline = storage
            .get_json(CLOSED_PANELS_KEY)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .collect();
        let sections = cx.new(|_| PanelSections::load(storage.clone()));
        Self { sections, closed_inline: Rc::new(RefCell::new(closed_inline)), layout: None, pending_open: None, storage }
    }

    pub fn init(cx: &mut App) {
        if cx.try_global::<SessionPanelGlobal>().is_none() {
            let panel = cx.new(|cx| Self::new(storage(cx), cx));
            cx.set_global(SessionPanelGlobal(panel));
        }
    }

    pub fn global(cx: &mut App) -> Entity<SessionPanel> {
        Self::init(cx);
        cx.global::<SessionPanelGlobal>().0.clone()
    }

    /// Les fenêtres secondaires partagent uniquement les préférences persistées.
    /// Une mesure locale ne doit pas masquer ni montrer la fiche sur un autre écran.
    pub fn secondary(cx: &mut App) -> Entity<Self> {
        let main = Self::global(cx);
        cx.new(|cx| {
            let main = main.read(cx);
            Self {
                sections: main.sections.clone(),
                closed_inline: main.closed_inline.clone(),
                storage: main.storage.clone(),
                layout: None,
                pending_open: None,
            }
        })
    }

    /// La disposition peut être calculée pendant une mutation d'AgentsStore. La session active
    /// vient donc de l'appelant, sans relire ce store ni initialiser le panneau. Sans mesure, la
    /// fiche n'est pas montrée.
    pub fn shown(task_id: &str, cx: &App) -> bool {
        cx.try_global::<SessionPanelGlobal>().is_some_and(|panel| panel.0.read(cx).visible(task_id))
    }

    /// La colonne de cette session tient dans le volet actif de la fenêtre principale, que la
    /// fiche soit ouverte ou fermée.
    pub fn inline(task_id: &str, cx: &App) -> bool {
        cx.try_global::<SessionPanelGlobal>().is_some_and(|panel| panel.0.read(cx).fits(task_id))
    }

    pub fn available(task_id: &str, cx: &App) -> bool {
        cx.try_global::<SessionPanelGlobal>().is_some_and(|panel| panel.0.read(cx).measured(task_id))
    }

    fn presentation(&self, task_id: &str) -> Option<Presentation> {
        self.layout.as_ref().filter(|(id, _)| id == task_id).map(|(_, mode)| *mode)
    }

    pub fn measured(&self, task_id: &str) -> bool {
        self.presentation(task_id).is_some()
    }

    /// La colonne de cette session tient dans la fenêtre de ce panneau.
    pub fn fits(&self, task_id: &str) -> bool {
        self.presentation(task_id) == Some(Presentation::Column)
    }

    /// La mesure du volet actif. Un changement de largeur ou de session ne modifie jamais le
    /// choix d'affichage : il montre ou retire la fiche selon ce choix.
    pub fn set_inline(&mut self, task_id: &str, inline: bool, cx: &mut Context<Self>) {
        if task_id.trim().is_empty() {
            self.reset_layout(cx);
            return;
        }
        let pending = self.pending_open.take().filter(|id| id == task_id && inline);
        // Un rendu du même fil étroit conserve la fiche. Tout changement de fil ou de
        // présentation oublie son ouverture temporaire, même au retour sur le même fil.
        if !self.measured(task_id) || self.fits(task_id) != inline {
            self.layout = Some((task_id.to_owned(), if inline { Presentation::Column } else { Presentation::Hidden }));
            cx.notify();
        }
        if pending.is_some() {
            self.set_inline_open(task_id, true, cx);
        }
    }

    pub fn reset_layout(&mut self, cx: &mut Context<Self>) {
        self.pending_open = None;
        if self.layout.take().is_some() {
            cx.notify();
        }
    }

    pub fn visible(&self, task_id: &str) -> bool {
        match self.presentation(task_id) {
            Some(Presentation::Column) => !self.closed_inline.borrow().contains(task_id),
            Some(Presentation::Floating) => true,
            _ => false,
        }
    }

    fn changed(&self, open: bool, cx: &mut Context<Self>) {
        cx.emit(SessionPanelEvent::Toggled(open));
        cx.notify();
    }

    fn set_inline_open(&mut self, task_id: &str, open: bool, cx: &mut Context<Self>) {
        let changed = if open { self.closed_inline.borrow_mut().remove(task_id) } else { self.closed_inline.borrow_mut().insert(task_id.to_owned()) };
        if changed && self.storage.set_json(CLOSED_PANELS_KEY, &*self.closed_inline.borrow()).is_err() {
            toast(
                cx,
                tr("Could not save the session panel preference.", "Impossible d’enregistrer la préférence du panneau de session."),
                Tone::Warning,
                Default::default(),
            );
        }
        if changed {
            self.changed(open, cx);
        }
    }

    /// Seuls le bouton, la palette et le raccourci peuvent ouvrir la fiche flottante.
    pub fn toggle_for(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let open = !self.visible(task_id);
        if self.fits(task_id) {
            self.set_inline_open(task_id, open, cx);
        } else if let Some((id, mode)) = &mut self.layout && id == task_id {
            *mode = if open { Presentation::Floating } else { Presentation::Hidden };
            self.changed(open, cx);
        }
    }

    pub fn dismiss_floating(&mut self, cx: &mut Context<Self>) {
        if let Some((_, mode @ Presentation::Floating)) = &mut self.layout {
            *mode = Presentation::Hidden;
            self.changed(false, cx);
        }
    }

    /// Fermer la fiche montrée (croix, Échap dans la fiche) ; rien quand elle ne l'est pas.
    pub fn close_for(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.visible(task_id) {
            self.toggle_for(task_id, cx);
        }
    }

    /// Une autre commande veut montrer la fiche (« Montrer les changements »). Elle s'ouvre si sa
    /// colonne tient, à la mesure suivante quand la session vient de changer ; sinon rien ne
    /// s'ouvre, et l'action de l'appelant suit son cours.
    pub fn open_for(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if task_id.trim().is_empty() || self.visible(task_id) {
            return;
        }
        if self.fits(task_id) {
            self.set_inline_open(task_id, true, cx);
        } else if !self.measured(task_id) {
            self.pending_open = Some(task_id.to_owned());
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::set_storage;
    use crate::toasts::ToastsStore;
    use gpui_kit::TestAppContext;
    use std::{cell::Cell, rc::Rc};

    /// « branche, pull request, serveur : leurs libellés »
    #[test]
    fn libelles() {
        assert_eq!(branch_label(Some("main"), Some("abc")), "main");
        assert_eq!(branch_label(None, Some("4f1c2a90d3e7")), "Detached HEAD (4f1c2a9)");
        assert_eq!(branch_label(None, None), "Repository with no commits");
        assert_eq!(pr_state("OPEN", true), "draft");
        assert_eq!(pr_state("OPEN", false), "open");
        assert_eq!(pr_state("MERGED", false), "merged");
        assert_eq!(pr_state("CLOSED", true), "closed");
        assert_eq!(pr_label("https://github.com/o/r/pull/42/"), "#42");
        assert_eq!(pr_label("https://gitlab.com/o/r/-/merge_requests/7"), "#7");
        assert_eq!(pr_label("https://github.com/o/r/compare/termorcharness/x?expand=1"), "github.com/o/r/compare/termorcharness/x?expand=1");
        assert_eq!(server_url(5173), "http://localhost:5173");
        assert!(loose_repo("C:\\Users\\dev\\.termorcharness\\data\\sessions\\desk-1-abc"));
        assert!(!loose_repo("C:/Projets/inser"));
    }

    fn entry(role: Role, text: &str, message: Option<MessageKind>) -> Entry {
        Entry { v: 1, seq: 0, ts_ms: 0, turn: None, role, message, content: vec![Block::text(text)], origin: None }
    }

    /// « récapitulatif : la dernière réponse finale de l'agent, sinon ses derniers mots »
    #[test]
    fn recapitulatif() {
        assert_eq!(recap(&[]), None);
        let mut answer = entry(Role::Assistant, "  Branche\n", Some(MessageKind::Final));
        answer.content.push(Block::text("\t prête. "));
        let empty = entry(Role::Assistant, "   ", Some(MessageKind::Final));
        let newer = entry(Role::Assistant, "En cours", Some(MessageKind::Progress));
        assert_eq!(recap(&[answer, empty, newer]).as_deref(), Some("Branche prête."));
        assert_eq!(
            recap(&[entry(Role::User, "Fais-le", None), entry(Role::Assistant, "Je regarde…", Some(MessageKind::Progress))]).as_deref(),
            Some("Je regarde…")
        );
        assert_eq!(
            recap(&[entry(Role::Assistant, "Fait :\n\n- a\n- b", Some(MessageKind::Final)), entry(Role::Assistant, "Encore…", Some(MessageKind::Progress))])
                .as_deref(),
            Some("Fait : - a - b")
        );
    }

    fn shown(cx: &mut TestAppContext, task: &str) -> bool {
        cx.update(|cx| SessionPanel::shown(task, cx))
    }

    #[gpui_kit::test]
    fn lecture_sans_initialisation_et_sans_stockage(cx: &mut TestAppContext) {
        // Sans mesure, aucune fiche : la colonne n'a pas encore prouvé qu'elle tient.
        assert!(!shown(cx, "a"));
        assert!(!shown(cx, ""));
        cx.update(|cx| {
            assert!(!SessionPanel::inline("a", cx));
            assert!(!cx.has_global::<SessionPanelGlobal>());
        });
        let panel = cx.update(SessionPanel::global);
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        assert!(shown(cx, "a"), "ouverte par défaut");
        panel.update(cx, |p, cx| p.toggle_for("a", cx));
        assert!(!shown(cx, "a"));
        panel.update(cx, |p, cx| p.set_inline("b", true, cx));
        assert!(shown(cx, "b"));
        assert!(!cx.update(|cx| SessionPanel::inline("a", cx)), "une seule session mesurée par fenêtre");
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        panel.update(cx, |p, cx| p.toggle_for("a", cx));
        assert!(shown(cx, "a"));
    }

    /// Les deux présentations et les actions du store sont documentées.
    #[test]
    fn flo_a01_le_modele_decrit_la_fiche_flottante() {
        let model = include_str!("../../MODEL.md");
        let row = model.lines().find(|l| l.starts_with("| `SessionPanel`")).expect("ligne du store");
        assert!(row.contains("fiche flottante"), "{row}");
        for action in ["set_inline", "measured", "fits", "visible", "toggle_for", "close_for", "dismiss_floating", "open_for", "reset_layout"] {
            assert!(row.contains(&format!("`{action}`")), "{action} : {row}");
        }
    }

    /// La fiche flottante est locale à la fenêtre et ne change jamais le choix de colonne.
    #[gpui_kit::test]
    fn flo_a01_sans_colonne_seule_la_demande_explicite_ouvre_la_fiche(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        cx.update(|cx| set_storage(cx, storage.clone()));
        let panel = cx.update(SessionPanel::global);
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let _sub = cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&panel, move |_, e: &SessionPanelEvent, _| events.borrow_mut().push(*e))
        });
        for closed in [false, true] {
            panel.update(cx, |p, cx| p.set_inline("a", false, cx));
            assert!(!shown(cx, "a"));
            panel.update(cx, |p, cx| p.toggle_for("a", cx));
            panel.update(cx, |p, cx| p.set_inline("a", false, cx));
            assert!(shown(cx, "a"));
            assert!(!cx.update(|cx| SessionPanel::inline("a", cx)));
            panel.update(cx, |p, cx| p.close_for("a", cx));
            assert!(!shown(cx, "a"));
            assert_eq!(storage.get_json(CLOSED_PANELS_KEY), if closed { serde_json::json!(["a"]) } else { serde_json::Value::Null });
            panel.update(cx, |p, cx| p.set_inline("a", true, cx));
            assert_eq!(shown(cx, "a"), !closed, "la colonne revenue montre le choix");
            if !closed {
                panel.update(cx, |p, cx| p.close_for("a", cx));
            }
        }
        use SessionPanelEvent::Toggled;
        assert_eq!(*events.borrow(), [Toggled(true), Toggled(false), Toggled(false), Toggled(true), Toggled(false)]);
    }

    #[gpui_kit::test]
    fn flo_a01_aucun_retour_spontane(cx: &mut TestAppContext) {
        let panel = cx.update(SessionPanel::global);
        let other = cx.update(SessionPanel::secondary);
        other.update(cx, |p, cx| p.set_inline("a", false, cx));
        for change in 0..3 {
            panel.update(cx, |p, cx| p.set_inline("a", false, cx));
            panel.update(cx, |p, cx| p.toggle_for("b", cx));
            assert!(!shown(cx, "a") && !shown(cx, "b"));
            panel.update(cx, |p, cx| p.toggle_for("a", cx));
            assert!(shown(cx, "a"));
            assert!(!other.read_with(cx, |p, _| p.visible("a")));
            panel.update(cx, |p, cx| match change {
                0 => p.set_inline("b", false, cx),
                1 => p.set_inline("a", true, cx),
                _ => p.reset_layout(cx),
            });
            panel.update(cx, |p, cx| p.set_inline("a", false, cx));
            assert!(!shown(cx, "a") && !shown(cx, "b"));
        }
        panel.update(cx, |p, cx| p.open_for("a", cx));
        assert!(!shown(cx, "a"), "une action indirecte ne pose jamais de fiche flottante");
    }

    #[gpui_kit::test]
    fn seules_les_fermetures_survivent_au_redemarrage(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        storage.set(CLOSED_PANELS_KEY, r#"["a", null, 2, "a", ""]"#).unwrap();
        cx.update(|cx| set_storage(cx, storage.clone()));
        let panel = cx.update(SessionPanel::global);
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        assert!(!shown(cx, "a"));
        panel.update(cx, |p, cx| p.set_inline("b", true, cx));
        assert!(shown(cx, "b"));
        panel.update(cx, |p, cx| p.close_for("b", cx));
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        panel.update(cx, |p, cx| p.toggle_for("a", cx));
        assert_eq!(storage.get_json(CLOSED_PANELS_KEY), serde_json::json!(["b"]));
        cx.update(|cx| {
            cx.remove_global::<SessionPanelGlobal>();
            SessionPanel::init(cx);
        });
        assert!(!shown(cx, "a"), "la mesure ne survit pas au redémarrage");
        let panel = cx.update(SessionPanel::global);
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        assert!(shown(cx, "a"));
        panel.update(cx, |p, cx| p.set_inline("b", true, cx));
        assert!(!shown(cx, "b"));
    }

    /// SP-A01 · « Montrer les changements » : l'ouverture demandée avant la mesure de sa session
    /// est prise si la colonne tient, oubliée sinon. Elle ne revient pas à l'agrandissement suivant.
    #[gpui_kit::test]
    fn ouverture_demandee_prise_seulement_si_la_colonne_tient(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        storage.set(CLOSED_PANELS_KEY, r#"["a", "b"]"#).unwrap();
        cx.update(|cx| set_storage(cx, storage.clone()));
        let panel = cx.update(SessionPanel::global);
        panel.update(cx, |p, cx| p.set_inline("z", true, cx));
        panel.update(cx, |p, cx| p.open_for("a", cx));
        assert!(!shown(cx, "a"), "rien avant la mesure de sa session");
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        assert!(shown(cx, "a"));
        panel.update(cx, |p, cx| p.open_for("b", cx));
        panel.update(cx, |p, cx| p.set_inline("b", false, cx));
        assert!(!shown(cx, "b"), "sans colonne, rien ne s'ouvre");
        panel.update(cx, |p, cx| p.set_inline("b", true, cx));
        assert!(!shown(cx, "b"), "la demande oubliée ne revient pas avec la place");
        assert_eq!(storage.get_json(CLOSED_PANELS_KEY), serde_json::json!(["b"]));
        panel.update(cx, |p, cx| p.open_for("b", cx));
        assert!(shown(cx, "b"), "colonne déjà mesurée : ouverte tout de suite");
        panel.update(cx, |p, cx| p.set_inline("c", false, cx));
        panel.update(cx, |p, cx| p.open_for("c", cx));
        panel.update(cx, |p, cx| p.reset_layout(cx));
        panel.update(cx, |p, cx| p.set_inline("c", true, cx));
        assert!(shown(cx, "c"), "ouverte par défaut, sans dépendre de la demande oubliée");
        assert_eq!(storage.get_json(CLOSED_PANELS_KEY), serde_json::json!([]));
    }

    #[gpui_kit::test]
    fn changement_de_largeur_sans_notification_en_boucle(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        cx.update(|cx| set_storage(cx, storage.clone()));
        let panel = cx.update(SessionPanel::global);
        let count = Rc::new(Cell::new(0));
        let _observer = cx.update(|cx| {
            let count = count.clone();
            cx.observe(&panel, move |_, _| count.set(count.get() + 1))
        });
        for _ in 0..2 {
            panel.update(cx, |p, cx| p.set_inline("a", true, cx));
            panel.update(cx, |p, cx| p.close_for("a", cx));
        }
        assert_eq!(count.get(), 2);
        assert!(cx.update(|cx| SessionPanel::inline("a", cx)));
        assert!(!shown(cx, "a"));
        for _ in 0..2 {
            panel.update(cx, |p, cx| p.set_inline("a", false, cx));
        }
        assert_eq!(count.get(), 3);
        for _ in 0..2 {
            panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        }
        assert_eq!(count.get(), 4);
        assert!(!shown(cx, "a"), "rétrécir puis agrandir garde la fermeture");
        assert_eq!(storage.get_json(CLOSED_PANELS_KEY), serde_json::json!(["a"]));
        for _ in 0..2 {
            panel.update(cx, |p, cx| p.reset_layout(cx));
        }
        assert_eq!(count.get(), 5);
        assert!(!cx.update(|cx| SessionPanel::inline("a", cx)));
    }

    #[gpui_kit::test]
    fn erreur_de_stockage_signalee_sans_perdre_le_choix(cx: &mut TestAppContext) {
        let storage = Storage::memory();
        storage.set(CLOSED_PANELS_KEY, "invalid").unwrap();
        storage.set_failing(Some("disk full"));
        cx.update(|cx| set_storage(cx, storage.clone()));
        let panel = cx.update(SessionPanel::global);
        panel.update(cx, |p, cx| p.set_inline("a", true, cx));
        assert!(shown(cx, "a"));
        panel.update(cx, |p, cx| p.close_for("a", cx));
        assert!(!shown(cx, "a"));
        let toasts = cx.update(ToastsStore::global);
        assert_eq!(toasts.read_with(cx, |s, _| s.items()[0].tone), Tone::Warning);
        storage.set_failing(None);
        panel.update(cx, |p, cx| p.set_inline("b", true, cx));
        panel.update(cx, |p, cx| p.close_for("b", cx));
        assert_eq!(storage.get_json(CLOSED_PANELS_KEY), serde_json::json!(["a", "b"]));
    }
}
