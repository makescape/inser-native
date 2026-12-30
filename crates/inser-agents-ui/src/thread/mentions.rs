//! `@` et `/` dans le compositeur (`thread/Mentions.tsx`, lot 3, AC-3.4 ; `compose::mentions`) :
//! la liste s'ouvre au-dessus du champ quand le curseur suit un `@` ou un `/` qui ouvre un mot.
//! Flèches pour parcourir, Entrée ou Tab pour choisir, Échap pour fermer. Une session citée devient
//! le texte `@titre` ; une commande s'exécute dans la fenêtre et sa saisie disparaît du champ.
//! Positions en octets UTF-8 (celles du champ de gpui-kit).
//!
//! US08 (T043) : dans le champ d'un fil, après ces mentions inchangées, « Citer · titre » propose
//! les sessions de tous les projets (désambiguïsées par projet ; `@#` inclut les archives) et une
//! URL de PR valide propose « Joindre la pull request ». Ces lignes ne sont jamais choisies par
//! défaut (flèches ou clic) et ouvrent le panneau de citation (`thread::references`) au lieu
//! d'insérer du texte.

pub(crate) mod paths;

use std::rc::Rc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{App, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px};
use inser_agents::compose::mentions::{
    SKILL_PREFIX, Command, CommandId, CommandState, MentionItem, MentionSession, QuoteItem, QuoteQuery, QuoteSession, commands_for_harness, filter_mentions,
    matches_command, matches_skill, mention_catalog, mention_query, quote_catalog, quote_query, replace_query, session_command, session_commands,
    slash_query, step, token_text, typed_worktrees,
};
use inser_agents::compose::references::PullKey;
use inser_agents::derive::{is_loose, project_folder};
use inser_agents::harness::{CatalogSkill, DirEntry, DirEntryKind};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, size};

use crate::theme::{ThreadTheme, ThreadTypography as _};
use crate::widgets::menu::{MenuAlign, MenuItem, MenuPopup};

/// L'icône d'une commande.
pub fn command_icon(id: CommandId) -> Lucide {
    match id {
        CommandId::Chat => Lucide::MessageSquare,
        CommandId::Mcp => Lucide::Plug,
        CommandId::Plan => Lucide::Eye,
        CommandId::Default => Lucide::ArrowRight,
        CommandId::Model => Lucide::Box,
        CommandId::Fast => Lucide::Zap,
        CommandId::Goal => Lucide::Goal,
        CommandId::Worktrees | CommandId::Fork => Lucide::GitBranch,
        CommandId::Side | CommandId::Btw => Lucide::MessagesSquare,
        CommandId::Clear => Lucide::RotateCw,
    }
}

/// Le projet d'une session, comparable, le même dans ses worktrees : `None` sans projet.
pub fn project_key(repo: Option<&str>) -> Option<String> {
    repo.map(|repo| inser_agents::catalog::folder_key(&project_folder(repo)))
}

/// Une ligne de la liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionOption {
    Mention(MentionItem),
    Path(DirEntry),
    PathStatus(&'static str),
    Command(Command),
    /// Une skill ou une commande que le harness ouvre dans le message.
    Skill(CatalogSkill),
    /// Citer un message d'une session, de n'importe quel projet (US08).
    Quote(QuoteItem),
    /// Joindre une PR donnée par son URL (US08).
    Pull(PullKey),
}

impl MentionOption {
    pub fn label(&self) -> String {
        match self {
            Self::Mention(m) => m.label.clone(),
            Self::Path(e) => e.name.clone(),
            Self::PathStatus(text) => (*text).into(),
            Self::Command(c) => format!("/{}", c.label),
            // Un nom ne se traduit jamais : c'est lui qui part.
            Self::Skill(k) => k.name.clone(),
            Self::Quote(q) => tr_format!("Quote · {}", "Citer · {}", q.label),
            Self::Pull(key) => format!("{} {}", key.forge.words(tr("Attach pull request", "Joindre la pull request")), key.label()),
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            Self::Mention(m) => &m.detail,
            Self::Path(e) => e.path.rsplit_once('/').map_or_else(
                || if e.kind == DirEntryKind::Dir { tr("Folder", "Dossier") } else { tr("File", "Fichier") },
                |(parent, _)| parent,
            ),
            Self::PathStatus(_) => "",
            Self::Command(c) => c.detail,
            Self::Skill(k) if k.description.is_empty() => "Skill",
            Self::Skill(k) => &k.description,
            Self::Quote(q) => &q.detail,
            Self::Pull(key) => &key.host,
        }
    }

    fn key(&self) -> String {
        match self {
            Self::Mention(m) => format!("m:{}", m.id),
            Self::Path(e) => format!("path:{}", e.path),
            Self::PathStatus(_) => "path-status".into(),
            Self::Command(c) => format!("c:{}", c.id.as_str()),
            Self::Skill(k) => format!("skill:{}", k.name),
            Self::Quote(q) => format!("q:{}", q.id),
            Self::Pull(key) => format!("p:{}", key.url()),
        }
    }
}

/// Ce qu'ouvre un choix « Citer » ou « Joindre la PR » : rien n'est lu ni ajouté avant le panneau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceStart {
    Thread(String),
    Pull(PullKey),
}

/// Lignes « Citer » au plus, après les mentions.
const QUOTE_OPTIONS: usize = 6;

/// Les options du champ d'un fil : celles d'avant ([`options_for_harness`], inchangées et en
/// premier), puis la PR d'une URL valide et les sessions à citer de tous les projets (`@#` :
/// archives comprises). Une `/` ne propose que les commandes.
#[allow(clippy::too_many_arguments)]
pub fn options_with_references(
    found: &Found,
    sessions: &[MentionSession],
    quotable: &[QuoteSession],
    project: Option<&str>,
    current: Option<&str>,
    state: &CommandState,
    bash: bool,
) -> Vec<MentionOption> {
    let mut out = options_for_harness(found, sessions, project, current, state, bash);
    if found.slash {
        return out;
    }
    let project = project_key(project);
    match quote_query(&found.query) {
        QuoteQuery::Pull(key) => out.push(MentionOption::Pull(key)),
        QuoteQuery::Sessions { query, archives } => out.extend(
            quote_catalog(quotable, project.as_deref(), current, &query, archives).into_iter().take(QUOTE_OPTIONS).map(MentionOption::Quote),
        ),
    }
    out
}

/// La requête en cours : `@` ou `/`, son début (octets) et son texte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub slash: bool,
    pub start: usize,
    pub query: String,
}

impl Found {
    fn key(&self) -> String {
        format!("{}{}:{}", if self.slash { "/" } else { "@" }, self.start, self.query)
    }
}

/// La requête qui précède le curseur `caret` dans `text` (`None` : pas de liste).
pub fn found_at(text: &str, caret: Option<usize>) -> Option<Found> {
    let caret = caret?;
    let before = text.get(..caret)?;
    if let Some(q) = mention_query(before) {
        return Some(Found { slash: false, start: q.start, query: q.query });
    }
    slash_query(before).map(|q| Found { slash: true, start: q.start, query: q.query })
}

/// Les options d'une requête (8 sessions au plus).
pub fn options_for(found: &Found, sessions: &[MentionSession], project: Option<&str>, current: Option<&str>, state: &CommandState) -> Vec<MentionOption> {
    options_for_harness(found, sessions, project, current, state, false)
}

/// Bash ne gère ni les serveurs MCP ni les objectifs. Les mentions de sessions restent locales.
pub fn options_for_harness(
    found: &Found, sessions: &[MentionSession], project: Option<&str>, current: Option<&str>, state: &CommandState, bash: bool,
) -> Vec<MentionOption> {
    if found.slash {
        return commands_for_harness(state, bash)
            .into_iter()
            .filter(|c| matches_command(c.label, c.id.as_str(), &found.query))
            .map(MentionOption::Command)
            .collect();
    }
    let project = project_key(project);
    filter_mentions(&mention_catalog(sessions, project.as_deref(), current), &found.query)
        .into_iter()
        .take(8)
        .map(MentionOption::Mention)
        .collect()
}

/// Les sessions citables, tirées du store (archivées et chats latéraux exclus).
pub fn mention_sessions(store: &AgentsStore) -> Vec<MentionSession> {
    store
        .listed_tasks()
        .into_iter()
        .map(|t| {
            let loose = is_loose(&t.task_id, &t.repo);
            MentionSession {
                id: t.task_id.clone(),
                title: store.title_of(&t.task_id),
                project: if loose { None } else { project_key(Some(&t.repo)) },
                place: if loose { tr("no project", "sans projet").into() } else { t.repo.clone() },
            }
        })
        .collect()
}

/// Ce que fait une touche quand la liste est ouverte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionKey {
    /// La touche n'est pas pour la liste.
    Ignored,
    /// Prise (surbrillance déplacée, liste fermée).
    Handled,
    /// Choisir l'option de ce rang.
    Choose(usize),
}

/// Le résultat d'un choix : le nouveau texte, le curseur, et la commande à lancer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub text: String,
    pub caret: usize,
    pub command: Option<CommandId>,
    /// Une citation ou une PR à préparer dans le panneau (US08) ; la requête quitte le champ.
    pub reference: Option<ReferenceStart>,
}

/// L'état de la liste dans un compositeur : curseur suivi, surbrillance, requête fermée par Échap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mentions {
    caret: Option<usize>,
    active: Option<usize>,
    /// Requête fermée par Échap : la liste reste fermée tant qu'elle ne change pas.
    dismissed: Option<String>,
}

impl Mentions {
    /// À appeler quand le texte ou le curseur bouge ; `caret` : `None` pour une sélection.
    pub fn track(&mut self, caret: Option<usize>) {
        if caret != self.caret {
            self.caret = caret;
            // Une `@` part sur la première ligne ; une `/` nue attend un choix explicite.
            self.active = None;
        }
    }

    pub fn found(&self, text: &str) -> Option<Found> {
        let found = found_at(text, self.caret)?;
        // Une question latérale peut citer /wt ou @mot. Entrée doit préparer toute
        // la question, sans ouvrir de worktree ni interroger le dossier du fil.
        (text[..found.start].trim().is_empty() || session_command(text).is_none()).then_some(found)
    }

    pub(crate) fn searches_paths(&self, text: &str) -> bool {
        self.found(text).is_some_and(|f| !f.slash && !f.query.is_empty() && Some(f.key()) != self.dismissed
            && matches!(quote_query(&f.query), QuoteQuery::Sessions { archives: false, .. }))
    }

    /// La liste est-elle ouverte, avec ces options ?
    pub fn is_open(&self, text: &str, options: &[MentionOption]) -> bool {
        self.found(text).is_some_and(|f| Some(f.key()) != self.dismissed) && !options.is_empty()
    }

    /// La ligne en surbrillance : celle des flèches, sinon la première pour une `@`.
    pub fn highlighted(&self, text: &str, options: &[MentionOption]) -> Option<usize> {
        if !self.is_open(text, options) {
            return None;
        }
        self.active
            .or_else(|| matches!(options.first(), Some(MentionOption::Mention(_) | MentionOption::Path(_))).then_some(0))
            .or_else(|| self.typed(text, options))
    }

    /// Les commandes de session ne remplacent jamais une partie d'un autre mot,
    /// ni une commande citée dans le corps d'un message.
    pub(super) fn append_session_commands(&self, text: &str, found: &Found, options: &mut Vec<MentionOption>) {
        if found.slash && text[..found.start].trim().is_empty()
            && self.caret.and_then(|n| text.get(n..)).is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        {
            options.extend(session_commands().into_iter()
                .filter(|c| matches_command(c.label, c.id.as_str(), &found.query))
                .map(MentionOption::Command));
        }
    }

    /// La requête d'une `/` en tête de message : seule place où le harness ouvre une skill.
    pub fn asks_skills(&self, text: &str) -> bool {
        self.found(text).is_some_and(|f| f.slash && f.start == 0 && Some(f.key()) != self.dismissed)
    }

    /// Les skills et commandes du dossier, après les commandes d'inser.
    pub fn append_skills(&self, text: &str, found: &Found, skills: &[CatalogSkill], options: &mut Vec<MentionOption>) {
        if self.asks_skills(text) {
            options.extend(skills.iter().filter(|k| matches_skill(&k.name, &k.description, &found.query)).cloned().map(MentionOption::Skill));
        }
    }

    /// Seules /wt et les commandes de session écrites en entier dispensent des flèches.
    fn typed(&self, text: &str, options: &[MentionOption]) -> Option<usize> {
        let found = self.found(text).filter(|f| f.slash)?;
        let id = if typed_worktrees(&found.query) { CommandId::Worktrees } else { session_command(text)?.0 };
        options.iter().position(|o| matches!(o, MentionOption::Command(c) if c.id == id))
    }

    /// Le clavier de la liste (`key` au nom de GPUI : `down`, `up`, `enter`, `tab`, `escape`).
    pub fn on_key(&mut self, key: &str, shift: bool, text: &str, options: &[MentionOption]) -> MentionKey {
        if !self.is_open(text, options) {
            return MentionKey::Ignored;
        }
        let found = self.found(text);
        match key {
            "down" | "up" => {
                self.active = step(self.active, options.len(), key == "down");
                MentionKey::Handled
            }
            "enter" | "tab" if !shift => {
                let chosen = self
                    .active
                    .or_else(|| found.as_ref().filter(|f| !f.slash).map(|_| 0))
                    .or_else(|| self.typed(text, options));
                chosen.map_or(MentionKey::Ignored, MentionKey::Choose)
            }
            "escape" => {
                self.dismissed = found.map(|f| f.key());
                MentionKey::Handled
            }
            _ => MentionKey::Ignored,
        }
    }

    /// Choisit `option` : remplace la requête (`@titre ` pour une session, rien pour une commande).
    pub fn choose(&mut self, text: &str, option: &MentionOption) -> Option<Chosen> {
        let found = self.found(text)?;
        let caret = self.caret?;
        let insert = match option {
            MentionOption::Mention(m) => token_text(&m.label),
            MentionOption::Skill(k) => format!("/{SKILL_PREFIX}{}", k.name),
            MentionOption::Path(entry) => paths::path_mention(&entry.path)?,
            MentionOption::PathStatus(_) => return None,
            MentionOption::Command(_) | MentionOption::Quote(_) | MentionOption::Pull(_) => String::new(),
        };
        let (next, at) = replace_query(text, found.start, caret, &insert);
        self.caret = Some(at);
        self.active = None;
        Some(Chosen {
            text: next,
            caret: at,
            command: match option {
                MentionOption::Command(c) => Some(c.id),
                _ => None,
            },
            reference: match option {
                MentionOption::Quote(q) => Some(ReferenceStart::Thread(q.id.clone())),
                MentionOption::Pull(key) => Some(ReferenceStart::Pull(key.clone())),
                _ => None,
            },
        })
    }
}

type OnChoose = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// La liste, au-dessus du champ (« th-menu », 18 rem). Le champ garde le focus.
#[derive(IntoElement)]
pub struct MentionList {
    id: ElementId,
    options: Vec<MentionOption>,
    highlighted: Option<usize>,
    on_choose: OnChoose,
}

impl MentionList {
    pub fn new(
        id: impl Into<ElementId>,
        options: Vec<MentionOption>,
        highlighted: Option<usize>,
        on_choose: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), options, highlighted, on_choose: Rc::new(on_choose) }
    }
}

impl RenderOnce for MentionList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let popup = match self.options.first() {
            Some(MentionOption::Command(_) | MentionOption::Skill(_)) => MenuPopup::localized(self.id.clone(), "Commands", "Commandes"),
            Some(MentionOption::Path(_) | MentionOption::PathStatus(_)) => MenuPopup::localized(self.id.clone(), "Session paths", "Chemins de la session"),
            Some(MentionOption::Mention(_)) => MenuPopup::localized(self.id.clone(), "Reference a session", "Citer une session"),
            _ => MenuPopup::localized(self.id.clone(), "Quote a thread or a pull request", "Citer un fil ou une pull request"),
        };
        popup
            .align(MenuAlign::Start)
            .width(th.rem(18.0))
            .max_height((window.viewport_size().height * 0.4).min(th.rem(24.0)))
            .active_index(self.highlighted)
            .children(self.options.into_iter().enumerate().map(|(i, option)| {
                let icon = match &option {
                    MentionOption::Command(c) => command_icon(c.id),
                    MentionOption::Skill(k) if k.source == "extension" => Lucide::Puzzle,
                    MentionOption::Skill(_) => Lucide::Sparkles,
                    MentionOption::Mention(_) => Lucide::MessagesSquare,
                    MentionOption::Path(e) if e.kind == DirEntryKind::Dir => Lucide::Folder,
                    MentionOption::Path(_) | MentionOption::PathStatus(_) => Lucide::File,
                    MentionOption::Quote(_) => Lucide::MessageSquare,
                    MentionOption::Pull(_) => Lucide::GitPullRequest,
                };
                let choose = self.on_choose.clone();
                let name = match &option {
                    MentionOption::Command(c) if c.id.session_only() => format!("/{} · {}", c.label, c.detail),
                    MentionOption::Skill(k) => format!("Skill · {}", k.name),
                    _ => option.label(),
                };
                MenuItem::new(SharedString::from(format!("{:?}-{}", self.id, option.key())))
                    .name(name)
                    .disabled(matches!(option, MentionOption::PathStatus(_)))
                    .checked(Some(i) == self.highlighted)
                    .on_select(move |_, w, cx| choose(i, w, cx))
                    .child(div().mt(px(2.0)).flex_none().text_color(th.muted_fg).child(Icon::new(icon).with_size(th.rem(1.0))))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().truncate().th_role(typography::MENU_ITEM, &th).child(option.label()))
                            .child(div().truncate().text_size(th.text(size::XS)).text_color(th.muted_fg).child(option.detail().to_string())),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions() -> Vec<MentionSession> {
        vec![
            MentionSession { id: "t1".into(), title: "Parseur".into(), project: Some("c:/repo".into()), place: "C:/repo".into() },
            MentionSession { id: "t2".into(), title: "Tests".into(), project: Some("c:/repo".into()), place: "C:/repo".into() },
            MentionSession { id: "t3".into(), title: "Ailleurs".into(), project: Some("c:/autre".into()), place: "C:/autre".into() },
        ]
    }

    fn state() -> CommandState {
        CommandState { plan: false, plan_offered: true, fast: None, goal: None, worktrees: false }
    }

    #[test]
    fn bash_garde_les_commandes_locales_et_les_mentions() {
        let state = CommandState { goal: Some((true, false)), ..state() };
        let options = |query: &str, bash| options_for_harness(&found_at(query, Some(query.len())).unwrap(), &sessions(), Some("c:/repo"), None, &state, bash);
        for command in ["/goal", "/mcp"] {
            assert!(options(command, true).is_empty());
            assert_eq!(options(command, false).len(), 1);
        }
        assert_eq!(options("/chat", true)[0].detail(), "Choose a project folder");
        assert_eq!(options("/chat", false)[0].detail(), "Start a session without a project");
        assert_eq!(options("/plan", true).len(), 1);
        assert_eq!(options("@pa", true), options("@pa", false));
    }

    /// « une @ propose les sessions du projet, sauf la sienne ; Entrée choisit la première »
    #[test]
    fn mention_d_une_session() {
        let text = "voir @pa";
        let mut m = Mentions::default();
        m.track(Some(text.len()));
        let found = m.found(text).expect("requête");
        assert!(!found.slash);
        let options = options_for(&found, &sessions(), Some("C:\\repo\\"), Some("t2"), &state());
        assert_eq!(options.len(), 1);
        assert!(m.is_open(text, &options));
        assert_eq!(m.highlighted(text, &options), Some(0));
        assert_eq!(m.on_key("enter", false, text, &options), MentionKey::Choose(0));
        let chosen = m.choose(text, &options[0]).expect("choix");
        assert_eq!(chosen.text, "voir @Parseur ");
        assert_eq!(chosen.caret, chosen.text.len());
        assert_eq!(chosen.command, None);
    }

    /// « une / nue attend un choix explicite ; une commande disparaît du champ »
    #[test]
    fn commande() {
        let text = "/pl";
        let mut m = Mentions::default();
        m.track(Some(3));
        let found = m.found(text).expect("requête");
        let options = options_for(&found, &[], None, None, &state());
        assert!(options.iter().any(|o| matches!(o, MentionOption::Command(c) if c.id == CommandId::Plan)));
        assert_eq!(m.highlighted(text, &options), None);
        assert_eq!(m.on_key("enter", false, text, &options), MentionKey::Ignored);
        assert_eq!(m.on_key("down", false, text, &options), MentionKey::Handled);
        assert_eq!(m.highlighted(text, &options), Some(0));
        let chosen = m.choose(text, &options[0]).expect("choix");
        assert_eq!(chosen.text, "");
        assert_eq!(chosen.command, Some(CommandId::Plan));
    }

    #[test]
    fn dev_ins_218_le_corps_de_la_question_ne_declenche_pas_deux_commandes() {
        let mut mentions = Mentions::default();
        for text in ["/side aide sur /wt", "/btw nomme @abricot", "/fork /mcp", "/clear /wt", "/CLEAR @fichier"] {
            mentions.track(Some(text.len()));
            assert!(mentions.found(text).is_none());
            assert!(!mentions.searches_paths(text));
        }
        for (text, at) in [("Parle de /side", "Parle de /side".len()), ("/sideways", "/side".len()),
            ("Explique /clear", "Explique /clear".len()), ("/clearer", "/clear".len())] {
            mentions.track(Some(at));
            let found = mentions.found(text).unwrap();
            let mut options = vec![];
            mentions.append_session_commands(text, &found, &mut options);
            assert!(options.is_empty());
        }
    }

    /// Une skill se choisit en tête de message seulement, sous son nom exact, et le choix ferme la liste.
    #[test]
    fn une_skill_s_offre_en_tete_seulement() {
        let skill = |name: &str, description: &str| CatalogSkill { name: name.into(), description: description.into(), source: "extension".into(), user_only: false };
        let skills = [skill("outils-relire", "Relit un texte."), skill("outils_bilan", "Fait le bilan du jour.")];
        let offered = |text: &str| {
            let mut m = Mentions::default();
            m.track(Some(text.len()));
            let mut options = vec![];
            if let Some(found) = m.found(text) {
                m.append_skills(text, &found, &skills, &mut options);
            }
            options.iter().map(MentionOption::label).collect::<Vec<_>>()
        };
        assert_eq!(offered("/"), ["outils-relire", "outils_bilan"]);
        assert_eq!(offered("/relire"), ["outils-relire"]);
        assert_eq!(offered("/jour"), ["outils_bilan"]);
        assert_eq!(offered("/skill:outils_b"), ["outils_bilan"]);
        assert_eq!(offered("/skill:jour"), Vec::<String>::new());
        for text in ["voir /relire", " /relire", "@relire", "/relire mot"] {
            assert!(offered(text).is_empty(), "{text}");
        }
        let mut m = Mentions::default();
        m.track(Some(4));
        let option = MentionOption::Skill(skills[0].clone());
        let chosen = m.choose("/rel", &option).unwrap();
        assert_eq!((chosen.text.as_str(), chosen.command), ("/skill:outils-relire ", None));
        assert!(m.found(&chosen.text).is_none());
        // Le nom écrit en entier part d'un Entrée, sans passer par la liste.
        let typed = "/skill:outils-relire";
        m.track(Some(typed.len()));
        assert_eq!(m.on_key("enter", false, typed, &[option]), MentionKey::Ignored);
    }

    /// `/wt` en entier s'ouvre d'un Entrée, même après du texte ; ses débuts attendent les flèches.
    #[test]
    fn wt_ecrit_en_entier() {
        let state = CommandState { worktrees: true, ..state() };
        for (text, chosen) in [("/wt", true), ("Refais l'accueil /wt", true), ("/worktrees", true), ("/w", false), ("/", false)] {
            let mut m = Mentions::default();
            m.track(Some(text.len()));
            let options = options_for(&m.found(text).unwrap(), &[], None, None, &state);
            assert_eq!(m.highlighted(text, &options).is_some(), chosen, "{text}");
            let key = m.on_key("enter", false, text, &options);
            assert_eq!(matches!(key, MentionKey::Choose(_)), chosen, "{text}");
            if let MentionKey::Choose(i) = key {
                assert_eq!(m.choose(text, &options[i]).unwrap().command, Some(CommandId::Worktrees), "{text}");
            }
        }
        // Sans projet, la commande n'est pas offerte : le texte part tel quel.
        let mut m = Mentions::default();
        m.track(Some(3));
        let options = options_for(&m.found("/wt").unwrap(), &[], None, None, &self::state());
        assert_eq!(m.on_key("enter", false, "/wt", &options), MentionKey::Ignored);
    }

    /// « Échap ferme la liste jusqu'à ce que la requête change »
    #[test]
    fn echap() {
        let text = "@t";
        let mut m = Mentions::default();
        m.track(Some(2));
        let options = options_for(&m.found(text).expect("requête"), &sessions(), Some("c:/repo"), None, &state());
        assert!(m.is_open(text, &options));
        assert_eq!(m.on_key("escape", false, text, &options), MentionKey::Handled);
        assert!(!m.is_open(text, &options));
        let longer = "@te";
        m.track(Some(3));
        assert!(m.is_open(longer, &options));
    }

    #[test]
    fn sans_curseur_pas_de_liste() {
        let mut m = Mentions::default();
        m.track(None);
        assert_eq!(m.found("@a"), None);
        assert_eq!(project_key(Some("C:\\A\\B\\")), Some("c:/a/b".into()));
        assert_eq!(project_key(Some("C:/A/B.worktrees/essai")), Some("c:/a/b".into()));
        assert_eq!(command_icon(CommandId::Goal), Lucide::Goal);
    }
}
