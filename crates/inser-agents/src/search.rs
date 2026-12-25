//! Retrouver une session (port de `search.ts`, lot 2, AC-2.1) : la recherche de la barre
//! latérale, de la palette Ctrl+K et de la page Archivées, sans accents ni casse ; puis les
//! projets du filtre de la barre latérale. Pur.

use inser_core::i18n::tr;

use crate::catalog::{Catalog, folder_key};
use crate::derive::{is_loose, project_folder, repo_name};
use crate::harness::{Block, Entry, Role, TaskView};

/// La lettre de base d'une lettre accentuée : la décomposition canonique (NFD) sans ses marques,
/// pour tous les alphabets (latin étendu, grec, cyrillique…) ; les autres caractères tels quels.
pub fn base_char(c: char) -> char {
    if c.is_ascii() {
        return c;
    }
    let mut base = None;
    unicode_normalization::char::decompose_canonical(c, |d| {
        if base.is_none() && !is_mark(d) {
            base = Some(d);
        }
    });
    base.unwrap_or(c)
}

/// Une marque combinante (catégorie Unicode M : accents, signes diacritiques), retirée par le repli.
pub fn is_mark(c: char) -> bool {
    !c.is_ascii() && unicode_normalization::char::is_combining_mark(c)
}

/// `fold` sans rogner les bords : la recherche dans le fil y retrouve la place de chaque caractère.
pub fn fold_chars(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            '’' | '‘' => out.push('\''),
            c if c.is_ascii() => out.push(c),
            c => unicode_normalization::char::decompose_canonical(c, |d| {
                if !is_mark(d) {
                    out.push(d);
                }
            }),
        }
    }
    out
}

/// Minuscules, sans accents ni ligatures, sans blancs aux bords : « Réglages » trouve « reglages ».
pub fn fold(text: &str) -> String {
    fold_chars(text).trim().to_string()
}

/// Les mots d'une recherche, repliés ; aucun : tout correspond.
pub fn words(query: &str) -> Vec<String> {
    fold(query).split_whitespace().map(str::to_string).collect()
}

/// Chaque mot de `query` se trouve dans l'un des textes (pas forcément le même).
pub fn matches<S: AsRef<str>>(query: &str, texts: &[S]) -> bool {
    let wanted = words(query);
    if wanted.is_empty() {
        return true;
    }
    let haystack = fold(&texts.iter().map(AsRef::as_ref).collect::<Vec<_>>().join("\n"));
    wanted.iter().all(|w| haystack.contains(w.as_str()))
}

/// Ce que l'utilisateur et le moteur ont écrit dans le fil, pour autant que la fenêtre l'ait lu.
pub fn thread_text(entries: Option<&[Entry]>) -> String {
    let mut out: Vec<&str> = Vec::new();
    for e in entries.unwrap_or_default() {
        if e.role != Role::User && e.role != Role::Assistant {
            continue;
        }
        out.extend(e.content.iter().filter_map(Block::message_text));
    }
    out.join("\n")
}

/// Le passage d'un fil qu'une recherche a trouvé, pour la liste des sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    /// Écrit par l'utilisateur ; sinon par l'agent.
    pub user: bool,
    pub text: String,
    /// Les mots cherchés dans `text`.
    pub marks: Vec<std::ops::Range<usize>>,
}

/// Ce qui reste devant le premier mot trouvé, et la longueur d'un extrait (en caractères) : ceux de
/// T3 Code.
const EXCERPT_LEAD: usize = 24;
const EXCERPT_LENGTH: usize = 240;

/// Le dernier message du fil qui contient chaque mot de `query`, coupé autour du premier trouvé ; à
/// défaut, le dernier qui en contient un (les autres sont ailleurs dans le fil).
pub fn excerpt(query: &str, entries: &[Entry]) -> Option<Excerpt> {
    let wanted = words(query);
    let messages = || {
        entries.iter().rev().filter(|e| matches!(e.role, Role::User | Role::Assistant)).filter_map(|e| {
            let text: Vec<&str> = e.content.iter().filter_map(Block::message_text).collect();
            (!text.is_empty()).then(|| (e.role == Role::User, text.join(" ")))
        })
    };
    let holds = |text: &str, all: bool| {
        let text = fold(text);
        if all { wanted.iter().all(|w| text.contains(w.as_str())) } else { wanted.iter().any(|w| text.contains(w.as_str())) }
    };
    let (user, text) = messages().find(|(_, text)| holds(text, true)).or_else(|| messages().find(|(_, text)| holds(text, false)))?;
    // Une seule ligne, sans les marques de Markdown.
    let plain = text.replace("**", "").replace('`', "");
    let chars: Vec<char> = plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let found = marks_of(&chars, &wanted);
    let start = found.first()?.start.saturating_sub(EXCERPT_LEAD);
    let end = chars.len().min(start + EXCERPT_LENGTH);
    let mut out = String::from(if start > 0 { "…" } else { "" });
    let mut offsets = vec![];
    for c in &chars[start..end] {
        offsets.push(out.len());
        out.push(*c);
    }
    offsets.push(out.len());
    let marks = found.iter().filter(|m| m.end <= end).map(|m| offsets[m.start - start]..offsets[m.end - start]).collect();
    if end < chars.len() {
        out.push('…');
    }
    Some(Excerpt { user, text: out, marks })
}

/// Où se trouvent `wanted` (repliés) dans `chars`, en rangs de caractères, sans recouvrement.
fn marks_of(chars: &[char], wanted: &[String]) -> Vec<std::ops::Range<usize>> {
    let mut folded = String::new();
    // Le caractère d'origine de chaque octet replié : un « œ » en donne deux.
    let mut origin = vec![];
    for (i, c) in chars.iter().enumerate() {
        folded.push_str(&fold_chars(c.encode_utf8(&mut [0; 4])));
        origin.resize(folded.len(), i);
    }
    let mut found: Vec<_> = wanted.iter().flat_map(|w| folded.match_indices(w.as_str()).map(|(at, _)| origin[at]..origin[at + w.len() - 1] + 1)).collect();
    found.sort_by_key(|m| (m.start, std::cmp::Reverse(m.end)));
    let mut last = 0;
    found.retain(|m| {
        let kept = m.start >= last;
        if kept {
            last = m.end;
        }
        kept
    });
    found
}

/// Les recherches gardées, la dernière devant.
pub const RECENT_KEY: &str = "inser.agents.recentSearches";
const RECENT_MAX: usize = 10;

/// L'historique `recent` avec `query` en tête, sans doublon ; une recherche vide n'y entre pas.
pub fn remember(recent: &[String], query: &str) -> Vec<String> {
    let query = query.trim();
    if query.is_empty() {
        return recent.to_vec();
    }
    std::iter::once(query.to_owned()).chain(recent.iter().filter(|q| *q != query).cloned()).take(RECENT_MAX).collect()
}

/// Le projet d'une session tel que la liste le nomme : « Sans projet » pour une session sans dossier à elle.
pub fn project_name(task_id: &str, repo: &str) -> String {
    if is_loose(task_id, repo) { tr("No project", "Sans projet").into() } else { repo_name(&project_folder(repo)) }
}

/// Ce qu'une recherche lit d'une session : son titre, son projet, son dossier, son identifiant, son fil.
pub fn session_texts(task: &TaskView, title: &str, entries: Option<&[Entry]>) -> Vec<String> {
    vec![
        title.to_string(),
        project_name(&task.task_id, &task.repo),
        task.repo.clone(),
        task.task_id.clone(),
        thread_text(entries),
    ]
}

/// Rang d'un titre pour une recherche : 0 identique, 1 commence par elle, 2 contient chaque mot, 3 ailleurs.
pub fn title_rank(query: &str, title: &str) -> u8 {
    folded_title_rank(&fold(query), &fold(title))
}

fn folded_title_rank(q: &str, t: &str) -> u8 {
    if t == q {
        return 0;
    }
    if t.starts_with(q) {
        return 1;
    }
    if q.split_whitespace().all(|w| t.contains(w)) { 2 } else { 3 }
}

// ---------- palette ----------

/// Une ligne de la palette : `Waiting` (attend une décision), `Session`, ou une action ou une page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaletteKind {
    Waiting,
    Session,
    Action,
    Page,
}

/// Ce que [`search_palette`] lit d'une ligne.
pub trait PaletteItem {
    fn kind(&self) -> PaletteKind;
    /// Ce que la ligne affiche, et le premier texte cherché.
    fn label(&self) -> &str;
    /// Les autres textes où la recherche trouve la ligne (projet, dossier, fil…).
    fn texts(&self) -> &[String];
    /// La session d'une ligne `Waiting` ou `Session`.
    fn session(&self) -> Option<&str>;
}

/// Une ligne de palette simple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub kind: PaletteKind,
    pub label: String,
    pub texts: Vec<String>,
    pub session: Option<String>,
}

impl PaletteItem for PaletteEntry {
    fn kind(&self) -> PaletteKind {
        self.kind
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn texts(&self) -> &[String] {
        &self.texts
    }
    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }
}

/// La précision du titre prime sur l’ordre d’activité. Les mots-clés (projet, moteur, chemin)
/// passent avant le corps d’une conversation. Les indices départagent les ex æquo.
pub fn search_palette<T: PaletteItem + Clone>(entries: &[T], query: &str) -> Vec<T> {
    palette_indices(entries, query, |_| None).into_iter().map(|i| entries[i].clone()).collect()
}

fn rank(label: &str, query: &str, words: &[&str], metadata: &[String], body: &str) -> Option<u8> {
    let label = fold(label);
    if label == query {
        return Some(0);
    }
    if label.starts_with(query) {
        return Some(1);
    }
    if label.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(query)) {
        return Some(2);
    }
    if words.iter().all(|w| label.contains(w)) {
        return Some(3);
    }
    let metadata = fold_chars(&metadata.join("\n"));
    let mut score = 4;
    for w in words {
        if !label.contains(w) && !metadata.contains(w) {
            if !body.contains(w) {
                return None;
            }
            score = 5;
        }
    }
    Some(score)
}

/// Le texte replié d’un fil est conservé séparément, sans le recopier dans ses lignes.
pub fn palette_indices<'a, T: PaletteItem>(
    entries: &[T],
    query: &str,
    thread: impl Fn(&str) -> Option<&'a str>,
) -> Vec<usize> {
    ranked_indices(entries, query, thread, |_| true)
}

/// Écarter les autres pages avant de parcourir les messages des sessions.
pub(crate) fn ranked_indices<'a, T: PaletteItem>(
    entries: &[T],
    query: &str,
    thread: impl Fn(&str) -> Option<&'a str>,
    include: impl Fn(&T) -> bool,
) -> Vec<usize> {
    let entries_in_scope = entries.iter().enumerate().filter(|(_, row)| include(row));
    let query = fold(query);
    if query.is_empty() {
        return entries_in_scope.map(|(i, _)| i).collect();
    }
    let words: Vec<_> = query.split_whitespace().collect();
    let mut matched = Vec::new();
    let mut listed = std::collections::HashSet::new();
    for (i, entry) in entries_in_scope {
        let body = entry.session().and_then(&thread).unwrap_or_default();
        if let Some(score) = rank(entry.label(), &query, &words, entry.texts(), body) {
            if entry.kind() == PaletteKind::Session {
                listed.insert(entry.session());
            }
            matched.push((score, i));
        }
    }
    matched.sort_unstable();
    matched.into_iter().map(|(_, i)| i).filter(|&i| {
        entries[i].kind() != PaletteKind::Waiting || !listed.contains(&entries[i].session())
    }).collect()
}

// ---------- projets ----------

/// Clé d'un dossier de projet (celle du catalogue des projets ajoutés).
pub fn path_key(path: &str) -> String {
    folder_key(path)
}

/// Clé d'un projet : son dossier, sans casse ni séparateur final ; `""` pour les sessions sans projet.
/// Les sessions d'un worktree sont celles de son projet.
pub fn project_key(task_id: &str, repo: &str) -> String {
    if is_loose(task_id, repo) { String::new() } else { path_key(&project_folder(repo)) }
}

/// Un projet du filtre : ses sessions montrées (hors archives) et toutes (ce que le supprimer efface).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGroup {
    pub key: String,
    pub name: String,
    /// Son dossier ; `None` pour « Sans projet ».
    pub path: Option<String>,
    /// Ses sessions hors archives, dans l'ordre reçu.
    pub listed: Vec<String>,
    /// Toutes ses sessions, archivées comprises.
    pub all: Vec<String>,
}

/// Les projets du filtre, dans l'ordre de leur session la plus récente (`tasks` arrive le plus
/// récemment actif d'abord), puis les projets ajoutés sans session (`added`). Un projet dont
/// toutes les sessions sont archivées n'est pas proposé, sauf s'il a été ajouté.
pub fn project_groups(tasks: &[TaskView], catalog: &Catalog, added: &[String]) -> Vec<ProjectGroup> {
    let mut groups: Vec<ProjectGroup> = Vec::new();
    // Un worktree ajouté à la main est son projet, comme pour les sessions.
    let added: Vec<String> = added.iter().map(|p| project_folder(p)).collect();
    let kept: Vec<String> = added.iter().map(|p| path_key(p)).collect();
    for task in tasks {
        let key = project_key(&task.task_id, &task.repo);
        let entry = catalog.get(&task.task_id);
        // Un chat latéral reste dans la colonne de sa session.
        if entry.is_some_and(|e| e.side.is_some()) {
            continue;
        }
        let at = match groups.iter().position(|g| g.key == key) {
            Some(at) => at,
            None => {
                groups.push(ProjectGroup {
                    path: (!key.is_empty()).then(|| project_folder(&task.repo)),
                    key,
                    name: project_name(&task.task_id, &task.repo),
                    listed: vec![],
                    all: vec![],
                });
                groups.len() - 1
            }
        };
        groups[at].all.push(task.task_id.clone());
        if entry.is_none_or(|e| e.archived.is_none()) {
            groups[at].listed.push(task.task_id.clone());
        }
    }
    for path in added {
        let key = path_key(&path);
        if !groups.iter().any(|g| g.key == key) {
            groups.push(ProjectGroup { key, name: repo_name(&path), path: Some(path), listed: vec![], all: vec![] });
        }
    }
    groups.retain(|g| !g.listed.is_empty() || kept.contains(&g.key));
    groups
}

/// Les sessions que la liste montre : celles des projets choisis (aucun : toutes) dont le titre,
/// le projet, le dossier, l'identifiant ou le fil contiennent chaque mot de la recherche.
pub fn shown_sessions(
    ids: &[String],
    query: &str,
    filter: &[String],
    key_of: impl Fn(&str) -> String,
    texts_of: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    // Sans recherche, le fil n'est pas relu.
    let searching = !words(query).is_empty();
    ids.iter()
        .filter(|id| {
            (filter.is_empty() || filter.contains(&key_of(id))) && (!searching || matches(query, &texts_of(id)))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogEntry;
    use crate::harness::TaskState;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";
    const D: &str = "desk-1795943000000-dddddd";

    fn task(task_id: &str, repo: &str) -> TaskView {
        TaskView {
            task_id: task_id.into(),
            repo: repo.into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    fn entry(role: Role, text: &str, seq: i64) -> Entry {
        Entry { v: 1, seq, ts_ms: seq, turn: None, role, message: None, content: vec![Block::text(text)], origin: None }
    }

    /// L'extrait vient du dernier message qui porte tous les mots, coupé près du premier trouvé ; les
    /// repères tombent sur le texte affiché, même quand un caractère se replie en deux.
    #[test]
    fn extrait_du_fil() {
        let long = format!("{} une Œuvre `rare` à **revoir** ici", "mot ".repeat(20));
        let entries = [entry(Role::User, "œuvre à revoir", 1), entry(Role::Assistant, &long, 2), entry(Role::User, "revoir", 3)];
        let found = excerpt("oeuvre REVOIR", &entries).unwrap();
        assert!(!found.user);
        assert!(found.text.starts_with('…') && found.text.ends_with("une Œuvre rare à revoir ici"), "{}", found.text);
        assert_eq!(found.marks.iter().map(|m| &found.text[m.clone()]).collect::<Vec<_>>(), ["Œuvre", "revoir"]);
        // Aucun message n'a les deux mots : le dernier qui en porte un.
        let apart = excerpt("oeuvre absent", &entries).unwrap();
        assert_eq!(apart.marks.len(), 1);
        assert_eq!(excerpt("absent", &entries), None);
        assert_eq!(excerpt("mot", &[]), None);
        let huge = excerpt("debut", &[entry(Role::User, &format!("début {}", "x".repeat(900)), 1)]).unwrap();
        assert!(huge.text.ends_with('…') && huge.text.chars().count() == EXCERPT_LENGTH + 1);
    }

    #[test]
    fn historique_des_recherches() {
        let mut recent = vec![];
        for query in ["a", " b ", "a", "  "] {
            recent = remember(&recent, query);
        }
        assert_eq!(recent, ["a", "b"]);
        for i in 0..20 {
            recent = remember(&recent, &i.to_string());
        }
        assert_eq!(recent.len(), RECENT_MAX);
        assert_eq!(recent[0], "19");
    }

    // « fold : sans accents, ligatures ni casse, sans blancs aux bords »
    #[test]
    fn fold_strips_accents() {
        assert_eq!(fold("  Réglages À Œuvre "), "reglages a oeuvre");
        assert_eq!(fold("Ça GARÇON l’été"), "ca garcon l'ete");
    }

    // Au-delà du latin-1 : latin étendu, vietnamien, grec, cyrillique (NFD sans marques).
    #[test]
    fn fold_au_dela_du_latin_1() {
        assert_eq!(fold("Łódź Ǎǐ Ệ Ṩ"), "łodz ai e s");
        assert_eq!(fold("Ἀθῆναι"), "αθηναι");
        assert_eq!(fold("Йод"), "иод");
        assert_eq!(base_char('ǘ'), 'u');
        assert_eq!(base_char('x'), 'x');
    }

    // « matches : chaque mot doit se trouver, dans l'un ou l'autre texte »
    #[test]
    fn matches_every_word() {
        assert!(matches("", &["rien"]));
        assert!(matches("regle", &["Règle du filtre"]));
        assert!(matches("FILTRE inser", &["Règle du filtre", "inser"]));
        assert!(!matches("filtre absent", &["Règle du filtre"]));
    }

    // « threadText : ce qu'ont écrit l'utilisateur et le moteur, pas les outils »
    #[test]
    fn thread_text_user_and_engine() {
        let entries =
            [entry(Role::User, "Corrige le panier", 1), entry(Role::Tool, "sortie", 2), entry(Role::Assistant, "C'est fait", 3)];
        assert_eq!(thread_text(Some(&entries)), "Corrige le panier\nC'est fait");
        assert_eq!(thread_text(None), "");
    }

    // « sessionTexts : titre, projet, dossier, identifiant et fil »
    #[test]
    fn session_texts_fields() {
        let t = task(A, "C:/Projets/Élan");
        let texts = session_texts(&t, "Titre", Some(&[entry(Role::Assistant, "remise à plat", 1)]));
        for q in ["titre", "elan", "projets/elan", "aaaaaa", "remise a plat"] {
            assert!(matches(q, &texts), "{q}");
        }
        let loose = task(B, &format!("C:/data/sessions/{B}"));
        assert!(matches("no project", &session_texts(&loose, "x", None)));
    }

    // « titleRank : identique, début, chaque mot, ailleurs »
    #[test]
    fn title_rank_levels() {
        assert_eq!(title_rank("remise", "Remise"), 0);
        assert_eq!(title_rank("remise", "Remise à plat"), 1);
        assert_eq!(title_rank("plat remise", "Remise à plat"), 2);
        assert_eq!(title_rank("remise", "Autre"), 3);
    }

    fn pe(kind: PaletteKind, label: &str, texts: &[&str], session: Option<&str>) -> PaletteEntry {
        PaletteEntry {
            kind,
            label: label.into(),
            texts: texts.iter().map(|s| s.to_string()).collect(),
            session: session.map(str::to_string),
        }
    }

    // « searchPalette : sessions d'abord, meilleurs titres en tête, puis le reste ; une attente n'est pas répétée »
    #[test]
    fn search_palette_order() {
        use PaletteKind::*;
        let entries = vec![
            pe(Waiting, "Remise à plat", &[], Some("b")),
            pe(Action, "Nouvelle session", &[], None),
            pe(Session, "Une remise", &[], Some("a")),
            pe(Session, "Remise à plat", &[], Some("b")),
            pe(Session, "Autre", &["la remise du panier"], Some("c")),
        ];
        let labels: Vec<String> = search_palette(&entries, "remise").into_iter().map(|e| e.label).collect();
        assert_eq!(labels, ["Remise à plat", "Une remise", "Autre"]);
        assert_eq!(search_palette(&entries, "REMISE plat").len(), 1);
        assert_eq!(search_palette(&entries, "nouvelle").len(), 1);
        assert_eq!(search_palette(&entries, "").len(), entries.len());
        assert!(search_palette(&entries, "introuvable").is_empty());
    }

    // « searchPalette : une session qui attend reste quand sa ligne de session ne correspond pas »
    #[test]
    fn search_palette_waiting_kept() {
        use PaletteKind::*;
        let entries = vec![pe(Session, "Session x", &[], Some("x")), pe(Waiting, "Session x", &["Attend ta décision"], Some("x"))];
        assert_eq!(search_palette(&entries, "attend").iter().map(|e| e.kind).collect::<Vec<_>>(), [Waiting]);
        assert_eq!(search_palette(&entries, "session").iter().map(|e| e.kind).collect::<Vec<_>>(), [Session]);
    }

    #[test]
    fn palette_fil_partage_recherche_croisee_et_aucun_resultat() {
        use PaletteKind::*;
        let entries = vec![
            pe(Waiting, "Tâche", &["Attend ta décision"], Some("a")),
            pe(Session, "Tâche", &["Projet Été"], Some("a")),
            pe(Session, "Œuvre", &[], Some("b")),
        ];
        let body = fold_chars("Vérification de l’œuvre");
        let results = |q| palette_indices(&entries, q, |id| (id == "a").then_some(body.as_str()));
        assert_eq!(results("  "), [0, 1, 2]);
        assert_eq!(results("oeuvre"), [2, 1]);
        assert_eq!(results("TACHE ete verification"), [1]);
        assert_eq!(results("décision l'oeuvre"), [0]);
        assert!(results("inconnu").is_empty());
    }

    // « projets : ordre de la session la plus récente, archives à part, projets ajoutés gardés »
    #[test]
    fn project_groups_order() {
        let tasks = [
            task(A, "C:/Projets/inser"),
            task(B, &format!("C:/data/sessions/{B}")),
            task(C, "C:\\Projets\\Inser\\"),
            task(D, "C:/Projets/vieux"),
        ];
        let mut catalog = Catalog::new();
        catalog.insert(D.into(), CatalogEntry { archived: Some(1), ..Default::default() });
        let groups = project_groups(&tasks, &catalog, &["C:/Projets/neuf".into(), "c:/projets/inser".into()]);
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            groups.iter().map(|g| (g.key.clone(), g.name.clone(), g.listed.clone(), g.all.clone())).collect::<Vec<_>>(),
            vec![
                ("c:/projets/inser".into(), "inser".into(), s(&[A, C]), s(&[A, C])),
                ("".into(), "No project".into(), s(&[B]), s(&[B])),
                ("c:/projets/neuf".into(), "neuf".into(), vec![], vec![]),
            ]
        );
        assert_eq!(groups[1].path, None);
        assert_eq!(project_key(&tasks[2].task_id, &tasks[2].repo), "c:/projets/inser");
        // Un worktree ajouté à la main ne fait pas un second projet vide.
        let copy = project_groups(&tasks, &catalog, &["C:/Projets/inser.worktrees/autre".into(), "C:/Projets/neuf.worktrees/x".into()]);
        assert_eq!(copy.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["inser", "No project", "neuf"]);
        let again = project_groups(&tasks, &catalog, &["C:/Projets/vieux".into()]);
        assert_eq!(again.iter().find(|g| g.name == "vieux").map(|g| g.all.clone()), Some(s(&[D])));
    }

    // « shownSessions : projets choisis et recherche, l'ordre reçu gardé »
    #[test]
    fn shown_sessions_filter_and_query() {
        let ids: Vec<String> = [A, B, C].iter().map(|s| s.to_string()).collect();
        let key_of = |id: &str| if id == B { String::new() } else { "c:/p".to_string() };
        let texts_of = |id: &str| if id == A { vec!["Réglage du filtre".to_string()] } else { vec!["Autre chose".to_string()] };
        assert_eq!(shown_sessions(&ids, "", &[], key_of, texts_of), [A, B, C]);
        assert_eq!(shown_sessions(&ids, "", &["".into()], key_of, texts_of), [B]);
        assert_eq!(shown_sessions(&ids, "reglage", &[], key_of, texts_of), [A]);
        assert!(shown_sessions(&ids, "reglage", &["".into()], key_of, texts_of).is_empty());
    }
}
