//! Textes des extensions (page « Extensions », fiche, avis du fil) : pur. Une extension est du code
//! d'inconnus : chaque commande, chaque adresse et chaque variable se lit en entier, et ce qui n'est
//! pas chargé dit pourquoi.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use crate::harness::{
    ExtensionChanges, ExtensionComponent, ExtensionContents, ExtensionEntry, ExtensionFileChange, ExtensionFormat, ExtensionIgnored,
    ExtensionKind, ExtensionNotice, ExtensionReview, ExtensionScope, ExtensionServer, ExtensionSource, ExtensionState, ExtensionSuspended,
    ExtensionUnpinned, ExtensionWarning, ExtensionWhy,
};

/// Le code d'un refus (`extension_changed: …`), sans son explication.
pub fn code(raw: &str) -> Option<&str> {
    let rest = &raw[raw.find("extension_")?..];
    let end = rest.find(':')?;
    rest[..end].bytes().all(|b| b.is_ascii_lowercase() || b == b'_').then_some(&rest[..end])
}

/// L'entrée n'est plus celle qui a été lue : la liste est relue avant un autre geste.
pub fn outdated(raw: &str) -> bool {
    code(raw) == Some("extension_revision")
}

/// La fiche ne vaut plus : elle se relit.
pub fn sheet_expired(raw: &str) -> bool {
    code(raw) == Some("extension_changed")
}

/// Un refus dans la langue de l'interface, avec l'explication du Kernel quand elle nomme un fichier.
pub fn refusal(raw: &str) -> String {
    let Some(code) = code(raw) else { return raw.to_string() };
    let said = raw.split_once(&format!("{code}:")).map_or("", |(_, said)| said.trim());
    let with = |text: &str| if said.is_empty() { text.to_string() } else { format!("{text} {said}") };
    match code {
        "extension_changed" => tr("What you read is no longer there. Read the sheet again.", "Ce que tu as lu n’est plus là. Relis la fiche.").into(),
        "extension_revision" => tr("This extension changed since you read it. Nothing was done.", "Cette extension a changé depuis ta lecture. Rien n’a été fait.").into(),
        "extension_busy" => tr("Another request is running. Try again.", "Une autre demande est en cours. Réessaie.").into(),
        "extension_off" => tr("Extensions are off. Turn them on above.", "Les extensions sont éteintes. Allume-les ci-dessus.").into(),
        "extension_name_taken" => with(tr("Another extension already uses this name.", "Une autre extension porte déjà ce nom.")),
        "extension_refused" => with(tr("This source is refused.", "Cette source est refusée.")),
        // La raison du Kernel redirait « réessaie ».
        "extension_unreachable" if said.contains("was not read in") => tr(
            "The source took too long to read. Check your connection, then try again.",
            "La source met trop de temps à se lire. Vérifie ta connexion, puis réessaie.",
        ).into(),
        "extension_unreachable" => with(tr("The source did not answer. Try again.", "La source ne répond pas. Réessaie.")),
        "extension_invalid" => with(tr("This address can’t be read.", "Cette adresse ne se lit pas.")),
        _ => with(tr("Could not finish.", "Opération impossible.")),
    }
}

/// Ce que l'utilisateur a saisi : un dossier absolu, sinon une adresse Git.
pub fn source_of(address: &str, reference: &str, subdir: &str) -> Option<ExtensionSource> {
    let address = address.trim();
    let filled = |text: &str| Some(text.trim().to_string()).filter(|t| !t.is_empty());
    if address.is_empty() {
        return None;
    }
    let drive = address.as_bytes().get(1) == Some(&b':') && address.as_bytes()[0].is_ascii_alphabetic();
    if address.starts_with('/') || drive {
        return Some(ExtensionSource::Folder { path: address.into() });
    }
    Some(ExtensionSource::Git { url: address.into(), reference: filled(reference), subdir: filled(subdir) })
}

/// « https://… · main · plugins/outil ».
pub fn source_line(source: &ExtensionSource) -> String {
    match source {
        ExtensionSource::Folder { path } => path.clone(),
        ExtensionSource::Git { url, reference, subdir } => {
            [Some(url), reference.as_ref(), subdir.as_ref()].into_iter().flatten().cloned().collect::<Vec<_>>().join(" · ")
        }
    }
}

/// Les douze premiers caractères d'un commit ou d'une empreinte.
pub fn short(hex: &str) -> &str {
    hex.get(..12).unwrap_or(hex)
}

/// « Commit 1a2b… · empreinte 3c4d… ».
pub fn identity_line(commit: Option<&str>, digest: &str) -> String {
    let digest = short(digest);
    match commit.map(short) {
        Some(commit) => tr_format!("Commit {commit} · fingerprint {digest}", "Commit {commit} · empreinte {digest}"),
        None => tr_format!("Fingerprint {digest}", "Empreinte {digest}"),
    }
}

pub fn format_label(format: ExtensionFormat) -> &'static str {
    match format {
        ExtensionFormat::AgentPlugins => "Agent Plugins",
        ExtensionFormat::ClaudeCode => tr("Claude Code format", "Format Claude Code"),
        ExtensionFormat::Folders => tr("Folders without a manifest", "Dossiers sans manifeste"),
        ExtensionFormat::Other => tr("Unknown format", "Format inconnu"),
    }
}

pub fn state_line(entry: &ExtensionEntry) -> String {
    let name = &entry.name;
    match entry.state {
        ExtensionState::Active => tr("On", "Allumée").into(),
        ExtensionState::Off => tr("Off: kept, not loaded.", "Éteinte : gardée, non chargée.").into(),
        ExtensionState::Removing => tr("Removal unfinished. Ask again to finish it.", "Retrait inachevé. Redemande-le pour le finir.").into(),
        ExtensionState::Suspended if entry.why == Some(ExtensionSuspended::Index) => tr(
            "The list of extensions changed on disk: none is loaded. Install this one again.",
            "La liste des extensions a changé sur le disque : aucune n’est chargée. Réinstalle celle-ci.",
        ).into(),
        ExtensionState::Suspended => tr_format!("{name} changed on disk: not loaded. Install it again.", "{name} a changé sur le disque : non chargée. Réinstalle-la."),
        ExtensionState::Other => tr("Unknown state: update Inser.", "État inconnu : mets Inser à jour.").into(),
    }
}

pub fn scope_line(scope: &ExtensionScope) -> String {
    match scope {
        ExtensionScope::All => tr("In all your projects", "Dans tous tes projets").into(),
        ExtensionScope::Projects { projects } if projects.is_empty() => tr("In no project", "Dans aucun projet").into(),
        ExtensionScope::Projects { projects } => {
            let names = projects.iter().map(|p| folder_name(p)).collect::<Vec<_>>().join(", ");
            tr_format!("In {names}", "Dans {names}")
        }
    }
}

fn folder_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

pub fn kind_label(kind: ExtensionKind) -> &'static str {
    match kind {
        ExtensionKind::Server => tr("MCP server", "Serveur MCP"),
        ExtensionKind::Skill => "Skill",
        ExtensionKind::Command => tr("Command", "Commande"),
        ExtensionKind::Other => tr("Component", "Élément"),
    }
}

/// « 1 serveur MCP, 2 skills · 3 non chargés ».
pub fn summary(contents: &ExtensionContents) -> String {
    let count = |kind| contents.components.iter().filter(|c| c.kind == kind).count();
    let (servers, skills, commands, out) = (count(ExtensionKind::Server), count(ExtensionKind::Skill), count(ExtensionKind::Command), contents.ignored.len());
    let mut parts = Vec::new();
    match servers {
        0 => {}
        1 => parts.push(tr("1 MCP server", "1 serveur MCP").to_string()),
        n => parts.push(tr_format!("{n} MCP servers", "{n} serveurs MCP")),
    }
    match skills {
        0 => {}
        1 => parts.push("1 skill".into()),
        n => parts.push(format!("{n} skills")),
    }
    match commands {
        0 => {}
        1 => parts.push(tr("1 command", "1 commande").into()),
        n => parts.push(tr_format!("{n} commands", "{n} commandes")),
    }
    let loaded = if parts.is_empty() { tr("Nothing is loaded", "Rien n’est chargé").to_string() } else { parts.join(", ") };
    match out {
        0 => loaded,
        1 => tr_format!("{loaded} · 1 item not loaded", "{loaded} · 1 élément non chargé"),
        n => tr_format!("{loaded} · {n} items not loaded", "{loaded} · {n} éléments non chargés"),
    }
}

/// Une commande entière, chaque argument séparable à l'œil : jamais coupée.
pub fn command_line(command: &[String]) -> String {
    let quote = |arg: &String| {
        let plain = !arg.is_empty() && arg.chars().all(|c| c.is_alphanumeric() || "-_./:@=+,%{}$".contains(c));
        if plain { arg.clone() } else { format!("'{}'", arg.replace('\'', "'\\''")) }
    };
    command.iter().map(quote).collect::<Vec<_>>().join(" ")
}

pub fn unpinned_line(why: ExtensionUnpinned) -> &'static str {
    match why {
        ExtensionUnpinned::Fetched => tr("It downloads packages when it starts.", "Il télécharge des paquets à son démarrage."),
        ExtensionUnpinned::Container => tr("It runs a container image.", "Il lance une image de conteneur."),
        ExtensionUnpinned::Remote => tr("It runs on another machine.", "Il tourne sur une autre machine."),
        ExtensionUnpinned::Data => tr("It can load what it wrote in its data folder.", "Il peut charger ce qu’il a écrit dans son dossier de données."),
        ExtensionUnpinned::Other => tr("Its fingerprint is incomplete.", "Son empreinte est incomplète."),
    }
}

/// Tout ce qu'un serveur exécute, joint ou reçoit, une ligne par fait.
pub fn server_lines(server: &ExtensionServer) -> Vec<String> {
    let mut lines = Vec::new();
    if !server.command.is_empty() {
        let command = command_line(&server.command);
        lines.push(tr_format!("Runs: {command}", "Lance : {command}"));
    }
    if let Some(folder) = &server.folder {
        lines.push(tr_format!("In the folder {folder}", "Dans le dossier {folder}"));
    }
    if let Some(url) = &server.url {
        lines.push(tr_format!("Connects to {url}", "Se connecte à {url}"));
    }
    for name in &server.variables {
        lines.push(tr_format!("Receives the variable {name}.", "Reçoit la variable {name}."));
    }
    for v in &server.environment {
        lines.push(tr_format!("Sets {} to {}", "Fixe {} à {}", v.name, v.value));
    }
    if !server.headers.is_empty() {
        let names = server.headers.join(", ");
        lines.push(tr_format!("Sends the headers {names}", "Envoie les en-têtes {names}"));
    }
    if !server.unpinned.is_empty() {
        let why = server.unpinned.iter().map(|w| unpinned_line(*w)).collect::<Vec<_>>().join(" ");
        lines.push(tr_format!("This server can load code outside the fingerprint. {why}", "Ce serveur peut charger du code hors empreinte. {why}"));
    }
    lines
}

/// Comment l'appeler, et sous quel harness elle manque.
pub fn component_lines(component: &ExtensionComponent) -> Vec<String> {
    let mut lines = Vec::new();
    let name = &component.name;
    match component.kind {
        ExtensionKind::Command => lines.push(tr_format!("Called with /skill:{name}, only when you ask.", "S’appelle par /skill:{name}, à ta demande seulement.")),
        ExtensionKind::Skill if component.user_only => lines.push(tr_format!("Called with /skill:{name}. The model is not told of it.", "S’appelle par /skill:{name}. Le modèle n’en sait rien.")),
        _ => {}
    }
    if component.not_with_bash.is_some() {
        lines.push(tr(
            "Not loaded with Bash: it reads files outside its own folder.",
            "Non chargée sous Bash : elle lit des fichiers hors de son dossier.",
        ).into());
    }
    lines
}

/// Pourquoi un élément n'est pas chargé. Une raison inconnue garde la phrase du Kernel.
pub fn ignored_line(item: &ExtensionIgnored) -> String {
    let why = match item.why {
        ExtensionWhy::Agents => tr("agents of an extension are not loaded", "les agents d’une extension ne sont pas chargés"),
        ExtensionWhy::Hooks => tr("hooks are not loaded", "les hooks ne sont pas chargés"),
        ExtensionWhy::Programs => tr("its programs are put on nobody’s path", "ses programmes ne sont ajoutés à aucun PATH"),
        ExtensionWhy::Unsupported => tr("Orcharness has nothing of this kind", "Orcharness n’a rien de ce genre"),
        ExtensionWhy::Moved => tr("the manifest puts it outside the usual place", "le manifeste le range hors de la place habituelle"),
        ExtensionWhy::Name => tr("its name can’t be used", "son nom n’est pas utilisable"),
        ExtensionWhy::Taken => tr("another item of the extension has the same name", "un autre élément de l’extension a le même nom"),
        ExtensionWhy::Header => tr("its text or header can’t be read", "son texte ou son en-tête est illisible"),
        ExtensionWhy::Arguments => tr("it takes arguments one by one, or runs a program first", "elle prend ses arguments un par un, ou lance d’abord un programme"),
        ExtensionWhy::Subfolder => tr("commands in a subfolder are not loaded", "les commandes d’un sous-dossier ne sont pas chargées"),
        ExtensionWhy::UserConfig => tr("it needs a value that Claude Code asks for", "il lui faut une valeur que Claude Code demande"),
        ExtensionWhy::ClientValue => tr("it reads a value only Claude Code gives", "il lit une valeur que seul Claude Code donne"),
        ExtensionWhy::Outside => tr("a path leaves the extension", "un chemin sort de l’extension"),
        ExtensionWhy::Declaration => tr("its declaration can’t be read", "sa déclaration est illisible"),
        ExtensionWhy::Layout => tr("this format has no such item", "ce format n’a pas cet élément"),
        ExtensionWhy::Other => item.reason.as_str(),
    };
    format!("{} · {} · {why}", item.kind, item.path)
}

/// Une remarque ; celle du Kernel reste en anglais sous la traduction quand elle nomme un détail.
pub fn warning_line(warning: &ExtensionWarning) -> String {
    let said = match warning.notice {
        ExtensionNotice::UnknownField => tr("a manifest field is not known", "un champ du manifeste est inconnu"),
        ExtensionNotice::OtherManifest => tr("this manifest belongs to another product", "ce manifeste vient d’un autre produit"),
        ExtensionNotice::Dependencies => tr("it says it needs other packages, which are not installed", "elle dit dépendre d’autres paquets, non installés"),
        ExtensionNotice::Packages => tr("a server needs npm or Python packages that are missing here", "un serveur demande des paquets npm ou Python absents ici"),
        ExtensionNotice::SkillName => tr("the name this skill gives itself can’t be used", "le nom que se donne cette skill n’est pas utilisable"),
        ExtensionNotice::ClientValue => tr("its text reads a value only Claude Code gives", "son texte lit une valeur que seul Claude Code donne"),
        ExtensionNotice::DataFolder => tr("its text names a data folder only a server reaches", "son texte cite un dossier que seul un serveur atteint"),
        ExtensionNotice::Unrun => tr("its text runs a command in Claude Code; it is not run here", "son texte lance une commande dans Claude Code ; elle n’est pas lancée ici"),
        ExtensionNotice::Other => warning.text.as_str(),
    };
    format!("{} · {said}", warning.path)
}

/// Ce qu'une nouvelle version change, serveurs ajoutés d'abord : c'est le code en plus.
pub fn change_lines(changes: &ExtensionChanges) -> Vec<String> {
    let mut lines = Vec::new();
    for (list, english, french) in [(&changes.added, "Added", "Ajouté"), (&changes.changed, "Changed", "Modifié"), (&changes.removed, "Removed", "Retiré")] {
        let verb = if is_fr() { french } else { english };
        for c in list {
            lines.push(format!("{verb} · {} · {}", kind_label(c.kind), c.name));
        }
    }
    let (mut added, mut removed, mut changed) = (0, 0, 0);
    for file in &changes.files {
        match file.change {
            ExtensionFileChange::Added => added += 1,
            ExtensionFileChange::Removed => removed += 1,
            ExtensionFileChange::Changed | ExtensionFileChange::Other => changed += 1,
        }
    }
    if !changes.files.is_empty() {
        lines.push(tr_format!("Files: {added} added, {changed} changed, {removed} removed", "Fichiers : {added} ajoutés, {changed} modifiés, {removed} retirés"));
    }
    lines
}

/// Ce qu'on accepte sans que personne l'ait vérifié, selon ce que le paquet contient vraiment.
pub fn risk_line(contents: &ExtensionContents) -> &'static str {
    let mut servers = contents.components.iter().filter_map(|c| c.server.as_ref()).peekable();
    if servers.peek().is_none() {
        return tr("Unchecked text. The agent follows what it says.", "Texte non vérifié. L’agent suit ce qu’il dit.");
    }
    if servers.all(|s| s.command.is_empty()) {
        return tr("Unchecked service. It receives what the agent sends it.", "Service non vérifié. Il reçoit ce que l’agent lui envoie.");
    }
    tr("Unchecked code. Its servers run outside the sandbox with your rights.", "Code non vérifié. Ses serveurs tournent hors du bac à sable, avec tes droits.")
}

/// Ce que la fiche dit de la version installée ; `None` pour une première installation.
pub fn update_line(review: &ExtensionReview) -> Option<String> {
    let installed = review.installed.as_ref()?;
    let same = installed.digest == review.digest;
    Some(if same && installed.changes.is_none() {
        tr("The installed copy was altered. Installing this version puts it back.", "La copie installée a été altérée. Installer cette version la remet en état.").into()
    } else if same {
        tr("No update: this is the version you have.", "Pas de mise à jour : c’est la version que tu as.").into()
    } else if installed.changes.is_none() {
        tr("The installed copy was altered: what changes can’t be compared.", "La copie installée a été altérée : les différences ne se comparent pas.").into()
    } else {
        tr("A newer version. The one you have stays in use until you accept this one.", "Une version plus récente. La tienne reste en service tant que tu n’acceptes pas celle-ci.").into()
    })
}

/// L'installation n'apporterait rien, ou serait refusée d'avance.
pub fn installable(review: &ExtensionReview) -> bool {
    review.taken.is_none() && !review.contents.components.is_empty() && review.installed.as_ref().is_none_or(|i| i.digest != review.digest || i.changes.is_none())
}

/// « 12 fichiers, 34 Ko ».
pub fn weight(files: u32, bytes: u64) -> String {
    let size = if bytes < 1024 { format!("{bytes} {}", tr("bytes", "octets")) } else { format!("{} {}", bytes.div_ceil(1024), tr("KB", "Ko")) };
    match files {
        1 => tr_format!("1 file, {size}", "1 fichier, {size}"),
        n => tr_format!("{n} files, {size}", "{n} fichiers, {size}"),
    }
}

/// L'avis du fil pour ces événements ; `None` s'il n'est pas à nous.
pub fn notice(kind: &str, text: &str) -> Option<(String, String)> {
    match kind {
        "extension.suspended" => {
            let name = text.strip_prefix("Extension ").and_then(|t| t.split_once(" changed on the disk")).map(|(name, _)| name);
            Some(match name {
                Some(name) => (tr_format!("{name} changed on disk", "{name} a changé sur le disque"), tr("not loaded", "non chargée").into()),
                None => (tr("Extension not loaded", "Extension non chargée").into(), text.into()),
            })
        }
        "extension.unread" => Some((
            tr("Extensions not read for this message", "Extensions non relues pour ce message").into(),
            tr("none is loaded", "aucune n’est chargée").into(),
        )),
        "skills.untrusted" => Some((
            tr("This project’s skills are not loaded", "Les skills de ce projet ne sont pas chargées").into(),
            tr("approve it in Settings › Trusted projects", "approuve-le dans Réglages › Projets de confiance").into(),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;

    fn both(f: impl Fn() -> String) -> (String, String) {
        (with_language(Language::English, &f), with_language(Language::French, &f))
    }

    #[test]
    fn chaque_refus_se_lit_et_garde_le_fichier_nomme() {
        for raw in ["extension_changed: x", "extension_revision: x", "extension_busy: x", "extension_off: x", "extension_name_taken: x",
            "extension_refused: `docs/guide.md` is a link", "extension_unreachable: x", "extension_invalid: x", "extension_failed: x"] {
            let (en, fr) = both(|| refusal(raw));
            assert!(en != fr && !en.contains("extension_") && !fr.contains("extension_"), "{raw}");
        }
        assert!(refusal("extension_refused: `docs/guide.md` is a link").contains("`docs/guide.md`"));
        assert_eq!(refusal("harness did not respond"), "harness did not respond");
        let slow = refusal("extension_unreachable: the repository was not read in 120 s: try again");
        assert_eq!(slow.matches("try again").count(), 1, "une seule invitation à réessayer : {slow}");
        assert!(outdated("extension_revision: x") && sheet_expired("extension_changed: x") && !outdated("extension_busy: x"));
    }

    #[test]
    fn une_saisie_devient_un_dossier_ou_un_depot() {
        assert_eq!(source_of(" /tmp/outils ", "main", ""), Some(ExtensionSource::Folder { path: "/tmp/outils".into() }));
        assert_eq!(source_of("C:\\outils", "", ""), Some(ExtensionSource::Folder { path: "C:\\outils".into() }));
        let git = source_of("git@github.com:exemple/outils", " v2 ", " ").unwrap();
        assert_eq!(serde_json::to_value(&git).unwrap(), json!({"kind": "git", "url": "git@github.com:exemple/outils", "ref": "v2"}));
        assert_eq!(source_line(&git), "git@github.com:exemple/outils · v2");
        assert_eq!(source_of("  ", "", ""), None);
    }

    #[test]
    fn une_commande_se_lit_entiere_et_sans_ambiguite() {
        let long = "x".repeat(400);
        let command = ["node", "./server.js", "--titre", "Mes notes", "l'a", "", &long].map(String::from);
        let line = command_line(&command);
        assert!(line.starts_with("node ./server.js --titre 'Mes notes' 'l'\\''a' '' ") && line.ends_with(&long), "{line}");
        let server = ExtensionServer {
            transport: "http".into(), command: vec![], folder: None, url: Some("https://mcp.exemple.org/v1".into()), host: Some("mcp.exemple.org".into()),
            variables: vec!["TOKEN".into()], environment: vec![], headers: vec!["Authorization".into()], unpinned: vec![ExtensionUnpinned::Remote],
            signed_in: None,
        };
        assert_eq!(server_lines(&server), [
            "Connects to https://mcp.exemple.org/v1", "Receives the variable TOKEN.", "Sends the headers Authorization",
            "This server can load code outside the fingerprint. It runs on another machine.",
        ]);
    }

    #[test]
    fn l_avertissement_ne_parle_que_de_ce_que_le_paquet_contient() {
        let part = |kind: &str, server: serde_json::Value| json!({ "kind": kind, "name": "n", "description": "", "path": "", "userOnly": false, "server": server });
        let server = |command: serde_json::Value, url: serde_json::Value| json!({
            "transport": "stdio", "command": command, "url": url, "variables": [], "environment": [], "headers": [], "unpinned": [],
        });
        let skill = part("skill", serde_json::Value::Null);
        let service = part("server", server(json!([]), json!("https://mcp.exemple.org/v1")));
        let program = part("server", server(json!(["node", "a.js"]), serde_json::Value::Null));
        for (parts, wanted) in [(vec![&skill], "Unchecked text."), (vec![&skill, &service], "Unchecked service."), (vec![&service, &program], "Unchecked code.")] {
            let contents = serde_json::from_value(json!({ "format": "claudeCode", "name": "n", "components": parts, "ignored": [], "warnings": [] })).unwrap();
            assert!(risk_line(&contents).starts_with(wanted), "{wanted} : {}", risk_line(&contents));
        }
    }

    /// Un mot d'un harness plus récent ne disparaît pas : la phrase anglaise du Kernel reste.
    #[test]
    fn une_raison_inconnue_garde_la_phrase_du_kernel() {
        let item: ExtensionIgnored = serde_json::from_value(json!({"kind": "lune", "path": "lune.json", "why": "eclipse", "reason": "the moon is away"})).unwrap();
        assert_eq!(ignored_line(&item), "lune · lune.json · the moon is away");
        for why in ["agents", "hooks", "programs", "unsupported", "moved", "name", "taken", "header", "arguments", "subfolder", "userConfig", "clientValue", "outside", "declaration", "layout"] {
            let item: ExtensionIgnored = serde_json::from_value(json!({"kind": "k", "path": "p", "why": why, "reason": "RAISON"})).unwrap();
            let (en, fr) = both(|| ignored_line(&item));
            assert!(en != fr && !en.contains("RAISON"), "{why}");
        }
        for notice in ["unknownField", "otherManifest", "dependencies", "packages", "skillName", "clientValue", "dataFolder", "unrun"] {
            let warning: ExtensionWarning = serde_json::from_value(json!({"notice": notice, "path": "p", "text": "TEXTE"})).unwrap();
            let (en, fr) = both(|| warning_line(&warning));
            assert!(en != fr && !en.contains("TEXTE"), "{notice}");
        }
    }

    /// Une copie altérée se remet en état par la même version : la fiche ne dit pas « rien à faire ».
    #[test]
    fn une_copie_alteree_se_reinstalle() {
        let review = |digest: &str, changes: serde_json::Value| -> ExtensionReview {
            let mut installed = json!({"revision": 1, "digest": "a"});
            if !changes.is_null() {
                installed["changes"] = changes;
            }
            serde_json::from_value(json!({
                "reviewId": "r", "id": "outils", "digest": digest, "source": {"kind": "folder", "path": "/o"}, "files": 1, "bytes": 1, "untilMs": 1,
                "installed": installed,
                "contents": {"format": "folders", "name": "outils", "ignored": [], "warnings": [],
                    "components": [{"kind": "skill", "name": "outils-relire", "description": "", "path": "skills/relire"}]},
            })).unwrap()
        };
        let none = json!({"added": [], "removed": [], "changed": [], "files": []});
        for (digest, changes, starts, can) in [
            ("a", serde_json::Value::Null, "The installed copy was altered. Installing", true),
            ("a", none.clone(), "No update", false),
            ("b", none, "A newer version", true),
            ("b", serde_json::Value::Null, "The installed copy was altered: what", true),
        ] {
            let review = review(digest, changes);
            assert!(update_line(&review).unwrap().starts_with(starts), "{digest}");
            assert_eq!(installable(&review), can, "{digest}");
        }
    }

    #[test]
    fn les_avis_du_fil_sont_reconnus() {
        assert_eq!(notice("extension.suspended", "Extension outils changed on the disk: not loaded."), Some(("outils changed on disk".into(), "not loaded".into())));
        assert!(notice("extension.unread", "x").is_some() && notice("skills.untrusted", "x").is_some() && notice("skills.loaded", "x").is_none());
        with_language(Language::French, || assert!(notice("skills.untrusted", "").unwrap().1.contains("Projets de confiance")));
    }
}
