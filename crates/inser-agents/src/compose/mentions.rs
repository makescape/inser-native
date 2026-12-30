//! Mentions et commandes du compositeur (port de `compose/mentions.ts`, AC-3.4). `@` cite une
//! autre session du même projet : seul le texte `@titre` part au harness. `/` ouvre les
//! commandes, qui agissent dans la fenêtre ; « Objectif » allume la pastille du compositeur, dont
//! le message part en `/goal …`. Pur.
//!
//! Les positions (`start`, `caret`) sont des index d'octets UTF-8 dans le texte.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::search::{base_char, is_mark};

/// Une session qu'une mention peut citer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionSession {
    pub id: String,
    pub title: String,
    /// Son projet (`None` : sans projet).
    pub project: Option<String>,
    pub place: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionItem {
    pub id: String,
    pub label: String,
    pub detail: String,
}

/// Une requête au curseur : ce qui suit le signe, et la place du signe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub query: String,
    pub start: usize,
}

/// Minuscules, accents français repliés : « Modèle » et « modele » se valent.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'œ' => out.push_str("oe"),
            c if is_mark(c) => {}
            c => out.push(base_char(c)),
        }
    }
    out
}

/// La requête `@` au curseur : ce qui suit le dernier `@`, s'il ouvre un mot.
pub fn mention_query(before: &str) -> Option<Query> {
    let start = before.rfind('@')?;
    let query = &before[start + 1..];
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    match before[..start].chars().next_back() {
        None => Some(Query { query: query.into(), start }),
        Some(prev) if prev.is_whitespace() || prev == '(' => Some(Query { query: query.into(), start }),
        _ => None,
    }
}

/// Ce qu'écrit le choix d'une skill : le harness la reconnaît en tête de message seulement.
pub const SKILL_PREFIX: &str = "skill:";

/// La requête `/` au curseur : lettres, chiffres et tirets après un `/` qui ouvre un mot, ou le nom
/// d'une skill après `/skill:`.
pub fn slash_query(before: &str) -> Option<Query> {
    let start = before.rfind('/')?;
    let query = &before[start + 1..];
    let word = query.strip_prefix(SKILL_PREFIX).unwrap_or(query);
    if !word.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    match before[..start].chars().next_back() {
        None => Some(Query { query: query.into(), start }),
        Some(prev) if prev.is_whitespace() => Some(Query { query: query.into(), start }),
        _ => None,
    }
}

/// Les autres sessions du même projet.
pub fn mention_catalog(sessions: &[MentionSession], project: Option<&str>, current: Option<&str>) -> Vec<MentionItem> {
    sessions
        .iter()
        .filter(|s| s.project.as_deref() == project && Some(s.id.as_str()) != current)
        .map(|s| MentionItem { id: s.id.clone(), label: s.title.clone(), detail: s.place.clone() })
        .collect()
}

/// Celles dont le titre (ou le lieu) contient chaque mot de la requête.
pub fn filter_mentions(items: &[MentionItem], query: &str) -> Vec<MentionItem> {
    let q = normalize(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    items
        .iter()
        .filter(|item| {
            let text = normalize(&format!("{} {}", item.label, item.detail));
            words.iter().all(|w| text.contains(w))
        })
        .cloned()
        .collect()
}

// --- Citations (US08) ------------------------------------------------------------------------

/// Préfixe d'une requête `@` qui inclut les sessions archivées, comme `#` dans la palette. Dans le
/// champ, `#` seul reste du texte : la recherche `#` de la palette garde son usage.
pub const ARCHIVE_PREFIX: char = '#';

/// Une session qu'on peut citer, de n'importe quel projet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteSession {
    pub id: String,
    pub title: String,
    /// Clé du projet (`None` : sans projet).
    pub project: Option<String>,
    /// Nom court du projet, ou « sans projet ».
    pub place: String,
    /// Dossier complet, pour départager deux projets de même nom.
    pub folder: String,
    pub archived: bool,
}

/// Une ligne « Citer » : la session par son identifiant ; le titre n'est qu'un libellé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteItem {
    pub id: String,
    pub label: String,
    /// Projet, et de quoi départager deux homonymes.
    pub detail: String,
    pub project: Option<String>,
    pub archived: bool,
    /// D'un autre projet que le brouillon : un accord sera demandé.
    pub other_project: bool,
}

/// Ce que vise une requête `@` pour citer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteQuery {
    /// Des sessions ; `archives` : préfixe [`ARCHIVE_PREFIX`].
    Sessions { query: String, archives: bool },
    /// Une URL de pull request valide.
    Pull(super::references::PullKey),
}

pub fn quote_query(query: &str) -> QuoteQuery {
    if let Some(key) = super::references::parse_pull_url(query) {
        return QuoteQuery::Pull(key);
    }
    match query.strip_prefix(ARCHIVE_PREFIX) {
        Some(rest) => QuoteQuery::Sessions { query: rest.to_string(), archives: true },
        None => QuoteQuery::Sessions { query: query.to_string(), archives: false },
    }
}

/// Les sessions citables pour `query`, hors `current` : celles du projet du brouillon d'abord,
/// puis les autres ; les archivées seulement avec [`ARCHIVE_PREFIX`]. Deux titres identiques
/// sont départagés par le projet, puis par le dossier et l'identifiant.
pub fn quote_catalog(sessions: &[QuoteSession], project: Option<&str>, current: Option<&str>, query: &str, archives: bool) -> Vec<QuoteItem> {
    let q = normalize(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut picked: Vec<&QuoteSession> = sessions
        .iter()
        .filter(|s| Some(s.id.as_str()) != current && (archives || !s.archived))
        .filter(|s| {
            let text = normalize(&format!("{} {}", s.title, s.place));
            words.iter().all(|w| text.contains(w))
        })
        .collect();
    picked.sort_by_key(|s| (s.project.as_deref() != project, s.archived));
    picked
        .iter()
        .map(|s| {
            let twins = picked.iter().filter(|o| normalize(&o.title) == normalize(&s.title)).count() > 1;
            let same_place = picked.iter().any(|o| o.id != s.id && normalize(&o.title) == normalize(&s.title) && o.place == s.place);
            let mut detail = s.place.clone();
            if same_place {
                let short: String = s.id.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
                detail = format!("{} · {short}", if s.folder.is_empty() { &s.place } else { &s.folder });
            } else if twins && s.project.as_deref() == project {
                detail = tr_format!("{} · this project", "{} · ce projet", s.place);
            }
            if s.archived {
                detail = tr_format!("{detail} · archived", "{detail} · archivée");
            }
            QuoteItem {
                id: s.id.clone(),
                label: s.title.clone(),
                detail,
                project: s.project.clone(),
                archived: s.archived,
                other_project: s.project.as_deref() != project,
            }
        })
        .collect()
}

/// Le texte inséré pour une session : `@` et son titre, sans caractère de contrôle.
pub fn token_text(label: &str) -> String {
    let clean: String = label.chars().filter(|c| !(('\u{0}'..='\u{1f}').contains(c) || *c == '\u{7f}')).collect();
    let clean = clean.trim();
    format!("@{}", if clean.is_empty() { "session" } else { clean })
}

/// Une commande répond si son identifiant, ou un mot de son libellé, commence par la requête.
pub fn matches_command(label: &str, id: &str, query: &str) -> bool {
    let prefix = normalize(query);
    normalize(id).starts_with(&prefix) || normalize(label).split_whitespace().any(|w| w.starts_with(&prefix))
}

/// Une skill répond à une requête par son nom (à tout segment) ou par un mot de sa description. Ce
/// qui suit `/skill:` ne cherche que les noms.
pub fn matches_skill(name: &str, description: &str, query: &str) -> bool {
    let (by_name, words) = match query.strip_prefix(SKILL_PREFIX) {
        Some(rest) => (true, normalize(rest)),
        None => (false, normalize(query)),
    };
    let name = normalize(name);
    words.is_empty()
        || name.contains(&words)
        || (!by_name && ("skill".starts_with(&words) || normalize(description).split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&words))))
}

/// `/wt` écrit en entier : Entrée l'ouvre sans passer par les flèches. L'envoyer comme du texte
/// ferait travailler l'agent dans le dossier que la commande devait épargner.
pub fn typed_worktrees(query: &str) -> bool {
    matches!(normalize(query).as_str(), "wt" | "worktree" | "worktrees")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    Chat,
    Mcp,
    Plan,
    Default,
    Model,
    Fast,
    Goal,
    Worktrees,
    Fork,
    Side,
    Btw,
    Clear,
}

impl CommandId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Mcp => "mcp",
            Self::Plan => "plan",
            Self::Default => "default",
            Self::Model => "model",
            Self::Fast => "fast",
            Self::Goal => "goal",
            Self::Worktrees => "wt",
            Self::Fork => "fork",
            Self::Side => "side",
            Self::Btw => "btw",
            Self::Clear => "clear",
        }
    }

    pub fn session_only(self) -> bool {
        matches!(self, Self::Fork | Self::Side | Self::Btw | Self::Clear)
    }
}

/// Une commande en tête seulement. Garder les arguments de /fork et /clear pour expliquer le refus
/// au lieu de les ignorer ou de transmettre la commande au moteur.
pub fn session_command(text: &str) -> Option<(CommandId, &str)> {
    let tail = text.trim_start().strip_prefix('/')?;
    let (word, args) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
    [CommandId::Fork, CommandId::Side, CommandId::Btw, CommandId::Clear].into_iter()
        .find(|cmd| word.eq_ignore_ascii_case(cmd.as_str()))
        .map(|cmd| (cmd, args.trim()))
}

pub fn session_commands() -> [Command; 4] {
    let side = tr("Side chat · optional question", "Chat latéral · question facultative");
    let command = |id: CommandId, detail| Command { id, label: id.as_str(), detail };
    [
        command(CommandId::Fork, tr("Fork from the last reply", "Partir de la dernière réponse")),
        command(CommandId::Side, side),
        command(CommandId::Btw, side),
        command(CommandId::Clear, tr("Next message without previous messages", "Prochain message sans les messages précédents")),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub id: CommandId,
    pub label: &'static str,
    pub detail: &'static str,
}

/// Ce que [`commands`] lit du compositeur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandState {
    pub plan: bool,
    pub plan_offered: bool,
    /// Le mode rapide du modèle (`Some(on)`), absent s'il n'en a pas.
    pub fast: Option<bool>,
    /// Les objectifs : `(offerts, pastille allumée)`.
    pub goal: Option<(bool, bool)>,
    /// `/wt` : la session ou le brouillon a un projet sur cette machine.
    pub worktrees: bool,
}

/// Les commandes offertes : le mode plan seulement si le modèle le propose et qu'il n'est pas
/// déjà choisi ; le mode normal pour en sortir ; « Rapide » seulement pour un modèle qui a un
/// mode rapide ; « Objectif » seulement si le harness annonce les objectifs, hors mode plan,
/// pastille éteinte.
pub fn commands(state: &CommandState) -> Vec<Command> {
    commands_for_harness(state, false)
}

/// Une session Bash exige un projet. MCP et objectifs sont absents de ce daemon.
pub fn commands_for_harness(state: &CommandState, bash: bool) -> Vec<Command> {
    let detail = if bash {
        tr("Choose a project folder", "Choisir le dossier d'un projet")
    } else {
        tr("Start a session without a project", "Ouvrir une session sans projet")
    };
    let mut out = vec![Command { id: CommandId::Chat, label: tr("New session", "Nouvelle session"), detail }];
    if !bash {
        out.push(Command { id: CommandId::Mcp, label: "MCP", detail: tr("Show MCP servers", "Afficher les serveurs MCP") });
    }
    if !state.plan && state.plan_offered {
        out.push(Command { id: CommandId::Plan, label: tr("Plan mode", "Mode plan"), detail: tr("Enable read-only mode", "Activer la lecture seule") });
    }
    if state.plan {
        out.push(Command { id: CommandId::Default, label: tr("Normal mode", "Mode normal"), detail: tr("Exit Plan mode", "Quitter le mode plan") });
    }
    out.push(Command {
        id: CommandId::Model,
        label: tr("Model", "Modèle"),
        detail: tr("Choose the agent, model, and reasoning effort", "Choisir l'agent, le modèle et l'effort"),
    });
    if let Some(on) = state.fast {
        out.push(Command {
            id: CommandId::Fast,
            label: tr("Fast", "Rapide"),
            detail: if on { tr("Turn off Fast mode", "Désactiver le mode rapide") } else { tr("Turn on Fast mode", "Activer le mode rapide") },
        });
    }
    if !bash && let Some((offered, on)) = state.goal
        && offered
        && !on
        && !state.plan
    {
        out.push(Command { id: CommandId::Goal, label: tr("Goal", "Objectif"), detail: tr("Pursue a goal across turns", "Poursuivre un objectif de tour en tour") });
    }
    if state.worktrees {
        out.push(Command {
            id: CommandId::Worktrees,
            label: "wt · Worktrees",
            detail: tr("Work in a separate Git copy", "Travailler dans une copie Git à part"),
        });
    }
    out
}

/// Remplace la requête (`start` à `end`) par `insert` et une espace ; rend le texte et le curseur.
pub fn replace_query(text: &str, start: usize, end: usize, insert: &str) -> (String, usize) {
    let after = &text[end..];
    let glue = if !insert.is_empty() && !after.starts_with(' ') { " " } else { "" };
    (format!("{}{insert}{glue}{after}", &text[..start]), start + insert.len() + glue.len())
}

/// Déplace la surbrillance dans la liste ouverte, en boucle.
pub fn step(active: Option<usize>, len: usize, down: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match active.filter(|a| *a < len) {
        None => Some(if down { 0 } else { len - 1 }),
        Some(at) => Some(if down { (at + 1) % len } else { (at + len - 1) % len }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_218_commande_reservee_en_tete_uniquement() {
        for (text, id, question) in [
            ("/ForK", CommandId::Fork, ""),
            ("/fork autre", CommandId::Fork, "autre"),
            ("  /Side\tQuoi ?\nEt où ? ", CommandId::Side, "Quoi ?\nEt où ?"),
            ("/BTW", CommandId::Btw, ""),
        ] {
            assert_eq!(session_command(text), Some((id, question)));
        }
        for text in ["/", "/fo", "/forker", "expliquer /fork", "/btw/fiche", "/side?", "/wt", "/compact"] {
            assert_eq!(session_command(text), None, "{text}");
        }
    }

    #[test]
    fn dev_ins_231_clear_est_reserve_en_tete_meme_avec_des_arguments() {
        for (text, args) in [("/clear", ""), ("  /cLeAr \n", ""), ("/CLEAR\tLis @ici\npuis /wt", "Lis @ici\npuis /wt")] {
            assert_eq!(session_command(text).map(|(id, rest)| (id.as_str(), rest)), Some(("clear", args)));
        }
        for text in ["/cle", "/clearer", "/clear/", "Explique /clear", "/compact"] {
            assert_eq!(session_command(text), None, "{text}");
        }
        for bash in [true, false] {
            assert!(commands_for_harness(&CommandState::default(), bash).iter().all(|c| !c.id.session_only()));
        }
        assert_eq!(session_commands().iter().filter(|c| c.id.as_str() == "clear" && c.id.session_only()).count(), 1);
    }

    fn q(query: &str, start: usize) -> Option<Query> {
        Some(Query { query: query.into(), start })
    }

    // « `@` au curseur, sans prendre une adresse »
    #[test]
    fn mention_at_caret() {
        assert_eq!(mention_query("@"), q("", 0));
        assert_eq!(mention_query("Vois (@filt"), q("filt", 6));
        assert_eq!(mention_query("kev@exemple.fr"), None);
        assert_eq!(mention_query("@filtre fini"), None);
    }

    // « `/` au curseur »
    #[test]
    fn slash_at_caret() {
        assert_eq!(slash_query("/"), q("", 0));
        assert_eq!(slash_query("Un brouillon\n/modèle"), q("modèle", 13));
        assert_eq!(slash_query("src/lib"), None);
        assert_eq!(slash_query("/plan mode"), None);
    }

    // « AC-3.4 : `@` cite les autres sessions du même projet, accents repliés »
    #[test]
    fn mentions_same_project() {
        let s = |id: &str, title: &str, project: &str, place: &str| MentionSession {
            id: id.into(),
            title: title.into(),
            project: Some(project.into()),
            place: place.into(),
        };
        let sessions = [
            s("a", "Corrige le filtre", "C:/p", "inser"),
            s("b", "Modèle de données", "C:/p", "inser"),
            s("c", "Ailleurs", "C:/q", "autre"),
        ];
        let items = mention_catalog(&sessions, Some("C:/p"), Some("a"));
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(filter_mentions(&items, "MODELE").iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert!(filter_mentions(&items, "zzz").is_empty());
        assert_eq!(normalize("Œuvre Été"), "oeuvre ete");
        assert_eq!(token_text(" Modèle\u{7} "), "@Modèle");
        assert_eq!(token_text(""), "@session");
    }

    fn qs(id: &str, title: &str, project: Option<&str>, place: &str, archived: bool) -> QuoteSession {
        QuoteSession {
            id: id.into(),
            title: title.into(),
            project: project.map(Into::into),
            place: place.into(),
            folder: project.unwrap_or_default().into(),
            archived,
        }
    }

    // T040 « titres identiques : désambiguïsés par projet, jamais par le titre ; ce projet d'abord »
    #[test]
    fn citation_titres_identiques_par_projet() {
        let sessions = [
            qs("desk-1-alpha", "Migration", Some("/p/alpha"), "alpha", false),
            qs("desk-2-beta", "Migration", Some("/p/beta"), "beta", false),
            qs("desk-3-x", "Autre", Some("/p/alpha"), "alpha", false),
            qs("desk-4-ici", "Ici", Some("/p/alpha"), "alpha", false),
        ];
        let items = quote_catalog(&sessions, Some("/p/alpha"), Some("desk-4-ici"), "migr", false);
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["desk-1-alpha", "desk-2-beta"]);
        assert_eq!(items[0].label, items[1].label);
        assert_eq!(items[0].detail, "alpha · this project");
        assert_eq!(items[1].detail, "beta");
        assert!(!items[0].other_project && items[1].other_project, "l'autre projet demandera un accord");
        // Même nom de projet dans deux dossiers : le dossier et la fin de l'identifiant départagent.
        let twins = [qs("desk-a-000001", "Migration", Some("/x/app"), "app", false), qs("desk-b-000002", "Migration", Some("/y/app"), "app", false)];
        let items = quote_catalog(&twins, None, None, "", false);
        assert_eq!(items.iter().map(|i| i.detail.as_str()).collect::<Vec<_>>(), ["/x/app · 000001", "/y/app · 000002"]);
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let items = quote_catalog(&sessions, Some("/p/alpha"), None, "migration", false);
            assert_eq!(items[0].detail, "alpha · ce projet");
        });
    }

    // T040 « raccourci de recherche des archives : `@#` dans le champ, `#` reste à la palette »
    #[test]
    fn citation_archives_et_raccourci_de_la_palette() {
        let sessions = [qs("a1", "Vieille piste", Some("/p/a"), "a", true), qs("a2", "Piste", Some("/p/a"), "a", false)];
        assert_eq!(quote_query("piste"), QuoteQuery::Sessions { query: "piste".into(), archives: false });
        assert_eq!(quote_query("#piste"), QuoteQuery::Sessions { query: "piste".into(), archives: true });
        let plain = quote_catalog(&sessions, Some("/p/a"), None, "piste", false);
        assert_eq!(plain.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a2"], "archivée hors de la recherche ordinaire");
        let all = quote_catalog(&sessions, Some("/p/a"), None, "piste", true);
        assert_eq!(all.iter().map(|i| (i.id.as_str(), i.archived)).collect::<Vec<_>>(), [("a2", false), ("a1", true)]);
        assert_eq!(all[1].detail, "a · archived");
        // Le champ ne capte pas `#` : la palette garde sa recherche de toutes les sessions.
        assert_eq!(mention_query("voir #piste"), None);
        assert_eq!(mention_query("@#piste"), q("#piste", 0));
        assert_eq!(crate::palette::PalettePage::Home.parse("#piste"), (crate::palette::Scope::AllSessions, "piste"));
        assert_eq!(crate::palette::PalettePage::Sessions.parse("# piste"), (crate::palette::Scope::AllSessions, "piste"));
        // Les mentions existantes ne changent pas : même projet, pas d'archives, `@titre`.
        let old = mention_catalog(
            &[MentionSession { id: "a2".into(), title: "Piste".into(), project: Some("/p/a".into()), place: "a".into() }],
            Some("/p/a"),
            None,
        );
        assert_eq!(token_text(&old[0].label), "@Piste");
    }

    // T040 « PR par URL : une requête `@` valide devient une PR, une autre reste une recherche »
    #[test]
    fn citation_pr_par_url() {
        let QuoteQuery::Pull(key) = quote_query("https://github.com/acme/app/pull/12") else { panic!("PR attendue") };
        assert_eq!(key.label(), "acme/app#12");
        assert_eq!(mention_query("Vois @https://github.com/acme/app/pull/12"), q("https://github.com/acme/app/pull/12", 5));
        assert!(matches!(quote_query("https://github.com/acme/app/issues/12"), QuoteQuery::Sessions { archives: false, .. }));
    }

    fn ids(state: CommandState) -> Vec<&'static str> {
        commands(&state).iter().map(|c| c.id.as_str()).collect()
    }

    // « AC-3.4 : les commandes `/` selon le modèle et le mode »
    #[test]
    fn slash_commands() {
        assert_eq!(
            ids(CommandState { plan: false, plan_offered: true, fast: Some(false), goal: None, worktrees: false }),
            ["chat", "mcp", "plan", "model", "fast"]
        );
        assert_eq!(ids(CommandState { plan: true, plan_offered: true, fast: None, goal: None, worktrees: false }), ["chat", "mcp", "default", "model"]);
        assert_eq!(ids(CommandState { plan: false, plan_offered: false, fast: None, goal: None, worktrees: false }), ["chat", "mcp", "model"]);
        let wt = CommandState { plan_offered: true, worktrees: true, ..CommandState::default() };
        assert_eq!(ids(wt.clone()), ["chat", "mcp", "plan", "model", "wt"]);
        assert_eq!(commands_for_harness(&wt, true).last().unwrap().id, CommandId::Worktrees);
        assert!(matches_command("Worktrees", "wt", "wt") && matches_command("Worktrees", "wt", "work"));
        assert!(matches_command("Modèle", "model", "MODÈ"));
        assert!(matches_command("Mode plan", "plan", "pla"));
        assert!(matches_command("Rapide", "fast", "fa"));
        assert!(!matches_command("Modèle", "model", "usr"));
    }

    // « AC-1.1 : « Objectif » seulement si le harness annonce les objectifs, hors mode plan, pastille éteinte »
    #[test]
    fn goal_command() {
        let g = |offered, on, plan| ids(CommandState { plan, plan_offered: true, fast: None, goal: Some((offered, on)), worktrees: false });
        assert_eq!(g(true, false, false), ["chat", "mcp", "plan", "model", "goal"]);
        assert!(!g(false, false, false).contains(&"goal"));
        assert!(!g(true, true, false).contains(&"goal"));
        assert!(!g(true, false, true).contains(&"goal"));
        assert!(matches_command("Objectif", "goal", "goal"));
        assert!(matches_command("Objectif", "goal", "obj"));
    }

    // « insertion et clavier »
    #[test]
    fn insertion_and_keyboard() {
        assert_eq!(replace_query("Vois @fil et", 5, 9, "@Corrige le filtre"), ("Vois @Corrige le filtre et".into(), 23));
        assert_eq!(replace_query("/pla", 0, 4, ""), (String::new(), 0));
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(Some(0), 0, true), None);
    }
}
