//! Textes de la mémoire (page « Mémoire » et ligne « Note proposée » du fil) : pur, à partir de ce
//! que le Kernel dit. « Reçue », jamais « utilisée » : personne ne sait ce que le modèle en a fait.

use chrono::{Datelike, TimeZone};
use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{MemoryForgotten, MemoryNote, MemoryOrigin, MemoryRecipient, MemoryScope, MemoryScopeName, MemoryState, MemorySuspended};

/// Octets UTF-8 d'une note, comme le Kernel les compte.
pub const NOTE_LIMIT: usize = 1024;

/// « 12 déc. 2026 », heure locale.
fn day(ms: i64) -> String {
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(d) => tr_format!("{1} {0}, {2}", "{} {} {}", d.day(), crate::zone::months_short()[d.month0() as usize], d.year()),
        None => "—".into(),
    }
}

/// Le code d'un refus (`memory_secret: …`), sans son explication.
pub fn code(raw: &str) -> Option<&str> {
    let at = raw.find("memory_")?;
    let rest = &raw[at..];
    let end = rest.find(':')?;
    rest[..end].bytes().all(|b| b.is_ascii_lowercase() || b == b'_').then_some(&rest[..end])
}

/// La note n'est plus celle qui a été lue : la liste est relue avant une autre décision.
pub fn outdated(raw: &str) -> bool {
    matches!(code(raw), Some("memory_version" | "memory_suspended"))
}

/// Un refus dans la langue de l'interface. Le Kernel n'y répète jamais le texte de la note.
pub fn refusal(raw: &str) -> String {
    let Some(code) = code(raw) else { return raw.to_string() };
    let said = raw.split_once(&format!("{code}:")).map_or("", |(_, said)| said.trim());
    match code {
        "memory_off" => tr("Notes are off. Turn them on in Settings › Memory.", "Les notes sont éteintes. Allume-les dans Réglages › Mémoire.").into(),
        "memory_secret" if said.contains("cannot be read") => tr(
            "A secret file of this project can’t be read, so this note can’t be checked. Not kept.",
            "Un fichier secret de ce projet est illisible : la note ne peut pas être vérifiée. Non gardée.",
        ).into(),
        "memory_secret" => tr("This note seems to contain a secret. Not kept.", "Cette note semble contenir un secret. Non gardée.").into(),
        "memory_text" => tr(
            "A note is one line of plain text, without hidden characters.",
            "Une note tient sur une ligne de texte simple, sans caractère caché.",
        ).into(),
        "memory_full" if said.contains("1024 at most") => tr("This note is too long: 1,024 bytes at most.", "Cette note est trop longue : 1 024 octets au plus.").into(),
        "memory_full" => {
            let full = tr("Memory is full. Forget or shorten a note.", "Mémoire pleine. Oublie ou raccourcis une note.");
            match sizes(said) {
                Some([used, limit, needed]) => tr_format!("{full} The others take {used} of {limit} bytes, this one takes {needed}.", "{full} Les autres prennent {used} octets sur {limit}, celle-ci en prend {needed}."),
                None => full.into(),
            }
        }
        "memory_copy" => tr(
            "Another project keeps this note too. Forget it, then write it again for all your projects.",
            "Un autre projet garde aussi cette note. Oublie-la, puis réécris-la pour tous tes projets.",
        ).into(),
        "memory_version" | "memory_suspended" => tr(
            "This note changed since you read it. Nothing was saved. Read it again below.",
            "Cette note a changé depuis ta lecture. Rien n’est enregistré. Relis-la ci-dessous.",
        ).into(),
        "memory_busy" => tr("The memory is being written by another program. Try again.", "La mémoire est en cours d’écriture par un autre programme. Réessaie.").into(),
        "memory_unreadable" => tr(
            "The memory file can’t be read. Nothing was written over it.",
            "Le fichier de mémoire est illisible. Rien n’a été écrit par-dessus.",
        ).into(),
        _ => tr_format!("Not saved: {said}", "Non enregistré : {said}"),
    }
}

/// Ce que la note attend, ou jusqu'à quand elle vaut. `present` : son dossier est encore là, sinon elle n'est
/// donnée à personne.
pub fn state_line(note: &MemoryNote, present: bool) -> String {
    let until = day(note.until_ms);
    match note.state {
        MemoryState::Proposed => tr_format!("Waiting for you. Erased on {until} without an answer.", "Attend ta décision. Effacée le {until} sans réponse."),
        MemoryState::Active if !present => tr_format!("Kept until {until}. Not given while its folder is missing.", "Gardée jusqu’au {until}. Pas donnée tant que son dossier manque."),
        MemoryState::Active => tr_format!("Given to sessions until {until}, unless you confirm it again.", "Donnée aux sessions jusqu’au {until}, sauf nouvelle confirmation."),
        MemoryState::Stale => tr("Not confirmed for 90 days, no longer given.", "Non confirmée depuis 90 jours, plus donnée.").into(),
        MemoryState::Suspended => match note.why {
            Some(MemorySuspended::Folder) => tr("Another folder is now at this path. Review this note.", "Un autre dossier occupe ce chemin. Relis cette note."),
            Some(MemorySuspended::Launch) => tr(
                "This disk can’t tell whether the folder was replaced. Confirm the note at each launch.",
                "Ce disque ne dit pas si le dossier a été remplacé. Confirme la note à chaque lancement.",
            ),
            Some(MemorySuspended::Moved) => tr("Brought from the previous path. Review this note.", "Reprise de l’ancien chemin. Relis cette note."),
            Some(MemorySuspended::File) | None => tr("Changed outside Inser. Review this note.", "Modifiée hors d’Inser. Relis cette note."),
        }.into(),
    }
}

/// Une note que l'utilisateur doit relire avant qu'elle soit donnée.
pub fn waits(note: &MemoryNote) -> bool {
    note.state != MemoryState::Active
}

/// Qui l'a écrite. `title` : le titre connu de la session d'où vient une proposition.
pub fn origin_line(origin: &MemoryOrigin, title: Option<&str>) -> String {
    if !origin.agent {
        return tr("Written by you", "Écrite par toi").into();
    }
    let engine = origin.engine.as_deref().map(crate::thread::notices::engine_name).unwrap_or_else(|| tr("an agent", "un agent").into());
    match title {
        Some(title) => tr_format!("Suggested by {engine} in “{title}”", "Proposée par {engine} dans « {title} »"),
        None => tr_format!("Suggested by {engine}", "Proposée par {engine}"),
    }
}

/// Ce que la session avait lu de l'extérieur, pour une note qu'un agent propose.
pub fn sources_line(origin: &MemoryOrigin) -> Option<String> {
    if !origin.agent {
        return None;
    }
    if !origin.sources.is_empty() {
        let sources = origin.sources.iter().map(|source| source_text(source)).collect::<Vec<_>>().join(", ");
        return Some(tr_format!("Written after external content: {sources}.", "Écrite après un contenu externe : {sources}."));
    }
    (!origin.sources_known).then(|| tr("Inser cannot tell what this session read.", "Inser ne sait pas ce que cette session a lu.").into())
}

/// Une source dans la langue de l'interface. Le Kernel écrit son genre en anglais, puis son nom, qui reste tel
/// quel ; un genre inconnu aussi.
fn source_text(source: &str) -> String {
    let kinds = [("page ", tr("page ", "page ")), ("folder ", tr("folder ", "dossier ")), ("search ", tr("search ", "recherche ")), ("MCP server ", tr("MCP server ", "serveur MCP "))];
    if let Some((name, kind)) = kinds.iter().find_map(|(from, to)| Some((source.strip_prefix(from)?, to))) {
        return format!("{kind}{name}");
    }
    match source.strip_suffix(" more").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        Some(n) => tr_format!("{n} more", "{n} de plus"),
        None => source.to_string(),
    }
}

/// « 312 / 6 144 octets ».
pub fn size_line(scope: &MemoryScope) -> String {
    let (used, limit) = (grouped(scope.used), grouped(scope.limit));
    if !scope.present {
        return tr_format!("{used} / {limit} bytes, not given", "{used} / {limit} octets, non donnés");
    }
    tr_format!("{used} / {limit} bytes given", "{used} / {limit} octets donnés")
}

/// Les trois tailles d'un refus du Kernel : prises par les autres notes, permises, demandée. Il compte
/// chaque note comme l'agent la lit, seize octets de plus que son texte.
fn sizes(said: &str) -> Option<[String; 3]> {
    let numbers: Vec<u64> = said.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    <[u64; 3]>::try_from(numbers).ok().map(|numbers| numbers.map(grouped))
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let sep = tr(",", "\u{202f}");
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push_str(sep);
        }
        out.push(c);
    }
    out
}

/// Le nom d'une session qui a pu garder une note : son titre, sinon son harness.
pub fn recipient(session: &MemoryRecipient, title: Option<&str>) -> String {
    match (title, session.harness.as_str()) {
        (Some(title), _) => tr_format!("“{title}”", "« {title} »"),
        (None, "bash") => tr("a Bash session", "une session Bash").into(),
        (None, _) => tr("a Kernel session", "une session Kernel").into(),
    }
}

/// Ce que l'oubli a fait, et ce qu'il ne peut pas reprendre. `names` : les sessions nommées.
pub fn forgotten_text(done: &MemoryForgotten, names: &[String]) -> String {
    let what = match done.forgotten {
        0 => tr("This note was already forgotten.", "Cette note était déjà oubliée.").to_string(),
        1 => tr("Note forgotten.", "Note oubliée.").into(),
        n => tr_format!("{n} notes forgotten.", "{n} notes oubliées."),
    };
    let listed = names.join(", ");
    let kept = match done.sessions.len() {
        0 => tr("No session received it.", "Aucune session ne l’a reçue.").to_string(),
        1 => tr_format!("1 session may have kept it: {listed}.", "1 session a pu la garder : {listed}."),
        n => tr_format!("{n} sessions may have kept it: {listed}.", "{n} sessions ont pu la garder : {listed}."),
    };
    let unread = (done.unreadable > 0).then(|| tr(
        " A memory file can’t be read: it may still hold this note.",
        " Un fichier de mémoire est illisible : il peut encore la contenir.",
    ));
    format!("{what} {kept}{}", unread.unwrap_or_default())
}

/// Les noms affichés d'un oubli, sans répéter « une session Bash » dix fois.
pub fn recipients(sessions: &[MemoryRecipient], title: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut names: Vec<(String, usize)> = Vec::new();
    for session in sessions {
        let name = recipient(session, title(&session.task_id).as_deref());
        match names.iter_mut().find(|(known, _)| *known == name) {
            Some((_, n)) => *n += 1,
            None => names.push((name, 1)),
        }
    }
    names.into_iter().map(|(name, n)| if n > 1 { format!("{name} × {n}") } else { name }).collect()
}

/// Où vaut la note, en un mot.
pub fn scope_label(scope: MemoryScopeName) -> &'static str {
    match scope {
        MemoryScopeName::User => tr("All your projects", "Tous tes projets"),
        MemoryScopeName::Project => tr("This project", "Ce projet"),
    }
}

/// La note que nomme l'avis `memory.proposed` d'un fil : « Note suggested: m4f2a1c09 v1 ».
pub fn proposed(text: &str) -> Option<(&str, u64)> {
    let (id, version) = text.trim().strip_prefix("Note suggested: ")?.rsplit_once(" v")?;
    let known = id.strip_prefix('m').is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    known.then_some((id, version.parse().ok()?))
}

/// Ce qu'un tour a reçu de la mémoire (`memory.given` du journal) : identifiants seuls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Received {
    pub turn: Option<i64>,
    pub added: Vec<String>,
    pub withdrawn: Vec<String>,
    /// Ce que la conversation tient après ce tour.
    pub notes: Vec<(String, u64)>,
    /// Il en manque : un Kernel plus ancien coupe une longue remise, ou il y en a eu trop pour une lecture.
    pub cut: bool,
}

/// Lit les remises d'une session, de la plus récente à la plus ancienne.
pub fn received(events: &[crate::harness::JournalEvent]) -> Vec<Received> {
    let ids = |value: &serde_json::Value| -> Vec<String> { value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect() };
    events.iter().filter(|event| event.kind == "memory.given").map(|event| {
        // Une clé peut manquer : une remise coupée n'a que son début.
        let p = |key: &str| event.payload.get(key).unwrap_or(&serde_json::Value::Null);
        Received {
            turn: event.turn.map(i64::from),
            added: ids(p("added")),
            withdrawn: ids(p("withdrawn")),
            notes: p("notes").as_array().into_iter().flatten().filter_map(|n| Some((n["id"].as_str()?.to_string(), n["version"].as_u64()?))).collect(),
            cut: p("truncated").is_string(),
        }
    }).collect()
}

/// Les notes reçues, la plus récente remise d'abord. `known` : version et texte tenus maintenant ;
/// le journal ne garde que des identifiants.
pub fn received_lines(received: &[Received], known: impl Fn(&str) -> Option<(u64, String)>) -> Vec<String> {
    let mut lines = Vec::new();
    for gave in received {
        let turn = gave.turn.map_or_else(|| tr("Earlier", "Avant").to_string(), |turn| tr_format!("Turn {turn}", "Tour {turn}"));
        for id in &gave.added {
            let version = gave.notes.iter().find(|(note, _)| note == id).map(|(_, version)| *version);
            lines.push(match known(id) {
                Some((now, text)) if version.is_none_or(|v| v == now) => tr_format!("{turn} · “{text}”", "{turn} · « {text} »"),
                Some((_, text)) => tr_format!("{turn} · an earlier wording of “{text}”", "{turn} · une rédaction précédente de « {text} »"),
                None => tr_format!("{turn} · a note forgotten since", "{turn} · une note oubliée depuis"),
            });
        }
        if !gave.withdrawn.is_empty() {
            let n = gave.withdrawn.len();
            lines.push(if n == 1 {
                tr_format!("{turn} · told that 1 note no longer holds", "{turn} · prévenue qu’une note ne vaut plus")
            } else {
                tr_format!("{turn} · told that {n} notes no longer hold", "{turn} · prévenue que {n} notes ne valent plus")
            });
        }
        if gave.cut {
            lines.push(tr_format!("{turn} · incomplete list, other notes were received", "{turn} · liste incomplète, d’autres notes ont été reçues"));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;

    fn note(state: MemoryState, why: Option<MemorySuspended>) -> MemoryNote {
        MemoryNote {
            id: "m4f2a1c09".into(), version: 1, text: "Les tests demandent Docker.".into(), state, why,
            origin: MemoryOrigin { sources_known: true, ..Default::default() },
            created_ms: 0, confirmed_ms: Some(0), until_ms: 1_795_940_000_000, replaces: None,
        }
    }

    #[test]
    fn chaque_refus_est_dit_dans_les_deux_langues_sans_le_texte() {
        let raws = [
            "memory_off: notes are off", "memory_secret: this note seems to hold a secret. It was not kept.",
            "memory_secret: a secret file of the project cannot be read, so this note cannot be checked.", "memory_text: a note needs a text",
            "memory_full: this note takes 2000 bytes, 1024 at most. Shorten it.", "memory_full: 6000 of 6144 bytes are taken and this note takes 300.",
            "memory_version: this note changed", "memory_suspended: this note", "memory_busy: x", "memory_unreadable: x cannot be read",
            "memory_copy: another project keeps this note too.",
        ];
        for raw in raws {
            let english = with_language(Language::English, || refusal(raw));
            let french = with_language(Language::French, || refusal(raw));
            assert!(english != french && !english.contains("memory_") && !french.contains("memory_"), "{raw} : {english} / {french}");
        }
        assert!(refusal(raws[4]).contains("1,024"));
        assert_eq!(refusal(raws[5]), "Memory is full. Forget or shorten a note. The others take 6,000 of 6,144 bytes, this one takes 300.");
        assert_eq!(refusal("memory_full: 1000 notes are kept."), "Memory is full. Forget or shorten a note.", "un refus sans taille reste une phrase");
        assert!(outdated(raws[6]) && outdated(raws[7]) && !outdated(raws[0]));
        assert_eq!(refusal("harness did not respond"), "harness did not respond", "un refus inconnu reste tel quel");
        assert_eq!(refusal("memory_refused: three notes were already proposed"), "Not saved: three notes were already proposed");
    }

    #[test]
    fn chaque_etat_dit_ce_que_la_note_attend() {
        let states = [
            note(MemoryState::Proposed, None), note(MemoryState::Active, None), note(MemoryState::Stale, None),
            note(MemoryState::Suspended, Some(MemorySuspended::File)), note(MemoryState::Suspended, Some(MemorySuspended::Folder)),
            note(MemoryState::Suspended, Some(MemorySuspended::Launch)), note(MemoryState::Suspended, Some(MemorySuspended::Moved)),
        ];
        for language in [Language::English, Language::French] {
            let lines: std::collections::BTreeSet<String> = with_language(language, || states.iter().map(|note| state_line(note, true)).collect());
            assert_eq!(lines.len(), states.len(), "{lines:?}");
        }
        assert!(!waits(&states[1]) && states.iter().filter(|n| waits(n)).count() == 6);
    }

    /// Un projet absent : aucune ligne ne dit donnée une note qui ne l'est pas.
    #[test]
    fn un_projet_absent_ne_donne_aucune_note() {
        let scope = MemoryScope { scope: MemoryScopeName::Project, project: Some("/projets/app".into()), present: false, used: 32, limit: 6144, notes: vec![] };
        let active = note(MemoryState::Active, None);
        assert!(state_line(&active, false).starts_with("Kept until ") && state_line(&active, false).ends_with(". Not given while its folder is missing."));
        assert_eq!(size_line(&scope), "32 / 6,144 bytes, not given");
        with_language(Language::French, || {
            assert!(state_line(&active, false).starts_with("Gardée jusqu’au ") && !state_line(&active, false).contains("Donnée aux sessions"));
            assert_eq!(size_line(&scope), "32 / 6\u{202f}144 octets, non donnés");
        });
        // Les autres attendent la même chose, dossier présent ou non.
        for state in [MemoryState::Proposed, MemoryState::Stale] {
            assert_eq!(state_line(&note(state, None), false), state_line(&note(state, None), true));
        }
    }

    #[test]
    fn les_sources_connues_se_disent_en_francais_et_les_autres_restent() {
        let sources = ["page https://a.test/more", "folder /ailleurs/lib", "search how to build", "MCP server tracker", "podcast 7", "12 more"].map(String::from).to_vec();
        let origin = MemoryOrigin { agent: true, sources: sources.clone(), sources_known: true, ..Default::default() };
        assert_eq!(sources_line(&origin), Some(format!("Written after external content: {}.", sources.join(", "))));
        with_language(Language::French, || assert_eq!(
            sources_line(&origin).as_deref(),
            Some("Écrite après un contenu externe : page https://a.test/more, dossier /ailleurs/lib, recherche how to build, serveur MCP tracker, podcast 7, 12 de plus."),
        ));
    }

    #[test]
    fn la_source_externe_est_nommee_et_son_absence_n_est_pas_une_preuve() {
        let mut origin = MemoryOrigin { agent: true, engine: Some("claude".into()), sources: vec!["https://exemple.org".into()], sources_known: true, ..Default::default() };
        assert_eq!(sources_line(&origin).as_deref(), Some("Written after external content: https://exemple.org."));
        origin.sources.clear();
        assert_eq!(sources_line(&origin), None);
        origin.sources_known = false;
        assert_eq!(sources_line(&origin).as_deref(), Some("Inser cannot tell what this session read."));
        origin.agent = false;
        assert_eq!((sources_line(&origin), origin_line(&origin, None).as_str()), (None, "Written by you"));
    }

    #[test]
    fn l_oubli_nomme_les_sessions_et_ne_promet_pas_plus() {
        let of = |harness: &str, id: &str| MemoryRecipient { harness: harness.into(), task_id: id.into() };
        let done = MemoryForgotten { forgotten: 1, sessions: vec![of("kernel", "a"), of("bash", "b"), of("bash", "c")], unreadable: 1 };
        let names = recipients(&done.sessions, |id| (id == "a").then(|| "Tests".to_string()));
        assert_eq!(names, ["“Tests”", "a Bash session × 2"]);
        assert_eq!(
            forgotten_text(&done, &names),
            "Note forgotten. 3 sessions may have kept it: “Tests”, a Bash session × 2. A memory file can’t be read: it may still hold this note."
        );
        with_language(Language::French, || {
            assert_eq!(forgotten_text(&MemoryForgotten::default(), &[]), "Cette note était déjà oubliée. Aucune session ne l’a reçue.");
        });
    }

    #[test]
    fn seul_l_avis_du_kernel_nomme_une_note() {
        assert_eq!(proposed("Note suggested: m4f2a1c09 v3"), Some(("m4f2a1c09", 3)));
        for odd in ["Note suggested: ../x v1", "Note suggested: m v1", "Note suggested: m4f v", "autre chose", "Note suggested: m4f2a1c09"] {
            assert_eq!(proposed(odd), None, "{odd}");
        }
    }

    #[test]
    fn les_notes_recues_se_lisent_au_journal() {
        let event = |kind: &str, turn: i64, payload: serde_json::Value| -> crate::harness::JournalEvent {
            serde_json::from_value(json!({"seq": turn, "tsMs": 0, "taskId": "t", "turn": turn, "kind": kind, "payload": payload})).unwrap()
        };
        let events = [
            event("memory.given", 4, json!({"added": ["m2"], "withdrawn": ["m1"], "notes": [{"id": "m2", "version": 1}]})),
            event("turn.finished", 3, json!({})),
            event("memory.given", 1, json!({"added": ["m1"], "withdrawn": [], "notes": [{"id": "m1", "version": 2}]})),
        ];
        let read = received(&events);
        assert_eq!(read.iter().map(|r| r.turn).collect::<Vec<_>>(), [Some(4), Some(1)]);
        assert_eq!((read[0].withdrawn.clone(), read[1].notes.clone()), (vec!["m1".to_string()], vec![("m1".to_string(), 2)]));
        let known = |id: &str| (id == "m2").then(|| (2, "Port 5433.".to_string()));
        assert_eq!(received_lines(&read, known), [
            "Turn 4 · an earlier wording of “Port 5433.”", "Turn 4 · told that 1 note no longer holds", "Turn 1 · a note forgotten since",
        ]);
        let said = with_language(Language::French, || received_lines(&read, |_| Some((1, "Port 5433.".into()))).join("\n"));
        assert!(said.starts_with("Tour 4 · « Port 5433. »") && !said.contains("utilis") && !said.contains("incomplète"), "{said}");
        // Coupée par un Kernel plus ancien : jamais une liste vide.
        let cut = received(&[event("memory.given", 2, json!({"truncated": "{\"added\":[\"m1\""}))]);
        assert_eq!(received_lines(&cut, known), ["Turn 2 · incomplete list, other notes were received"]);
    }

    #[test]
    fn la_taille_se_lit_par_milliers() {
        let scope = MemoryScope { scope: MemoryScopeName::Project, project: None, present: true, used: 312, limit: 6144, notes: vec![] };
        assert_eq!(size_line(&scope), "312 / 6,144 bytes given");
        with_language(Language::French, || assert_eq!(size_line(&scope), "312 / 6\u{202f}144 octets donnés"));
    }
}
