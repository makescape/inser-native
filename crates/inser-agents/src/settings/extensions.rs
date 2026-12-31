//! Textes des extensions (page « Extensions », fiche, avis du fil) : pur. Une extension est du code
//! d'inconnus : chaque commande, chaque adresse et chaque variable se lit en entier, et ce qui n'est
//! pas chargé dit pourquoi.

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use crate::harness::{
    ExtensionChanges, ExtensionComponent, ExtensionContents, ExtensionEntry, ExtensionFileChange, ExtensionFormat, ExtensionHook,
    ExtensionHookDecision, ExtensionHookState, ExtensionIgnored, ExtensionKind, ExtensionNotice, ExtensionReview, ExtensionScope, ExtensionServer, ExtensionSource, ExtensionState, ExtensionSuspended,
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

/// Le geste a échoué en route : une partie a pu s'écrire, comme un refus dont le hook tourne encore.
pub fn unfinished(raw: &str) -> bool {
    code(raw) == Some("extension_failed")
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
        "extension_failed" if said.contains("has not ended yet") => tr(
            "One of its hooks is still running. It won’t start again. Wait, then try again.",
            "Un de ses hooks tourne encore. Il ne repartira pas. Attends, puis réessaie.",
        ).into(),
        "extension_failed" if said.contains("told to stop and still runs") => tr(
            "One of its servers is still running. Nothing was erased, and it won’t start again. Wait, then try again.",
            "Un de ses serveurs tourne encore. Rien n’est effacé, et il ne repartira pas. Attends, puis réessaie.",
        ).into(),
        _ => with(tr("Could not finish.", "Opération impossible.")),
    }
}

/// Le refus d'une décision sur un hook : la fiche n'est pas en cause, la commande l'est.
pub fn hook_refusal(raw: &str) -> String {
    match code(raw) {
        Some("extension_changed") => tr("This command changed since you read it. Nothing was done.", "Cette commande a changé depuis ta lecture. Rien n’a été fait.").into(),
        Some("extension_refused") => tr("This command can’t be allowed here.", "Cette commande ne peut pas être autorisée ici.").into(),
        _ => refusal(raw),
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

/// Le fichier dont le Kernel redit l'état à un client qui ne montre pas les hooks.
const HOOKS_FILE: &str = "hooks/hooks.json";

/// Ce qui n'est pas chargé. La ligne qui répète que des hooks attendent un accord s'efface quand
/// chacun est montré avec son état.
pub fn left_out(contents: &ExtensionContents) -> impl Iterator<Item = &ExtensionIgnored> {
    let told = !contents.hooks.is_empty();
    contents.ignored.iter().filter(move |item| !(told && item.why == ExtensionWhy::Hooks && item.path == HOOKS_FILE))
}

/// Les remarques, sans celle qui répète que des hooks autorisés partent seuls.
pub fn remarks(contents: &ExtensionContents) -> impl Iterator<Item = &ExtensionWarning> {
    let told = !contents.hooks.is_empty();
    contents.warnings.iter().filter(move |w| !(told && w.notice == ExtensionNotice::Hooks && w.path == HOOKS_FILE))
}

/// « 1 serveur MCP, 2 skills, 3 hooks · 3 non chargés ».
pub fn summary(contents: &ExtensionContents) -> String {
    let count = |kind| contents.components.iter().filter(|c| c.kind == kind).count();
    let (servers, skills, commands, out) = (count(ExtensionKind::Server), count(ExtensionKind::Skill), count(ExtensionKind::Command), left_out(contents).count());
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
    match contents.hooks.len() {
        0 => {}
        1 => parts.push("1 hook".into()),
        n => parts.push(format!("{n} hooks")),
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

// ---------- hooks ----------

/// Quand la commande part, et pour quel outil.
pub fn hook_when(hook: &ExtensionHook) -> String {
    let when = match hook.event.as_str() {
        "SessionStart" => tr("Before the first message of a session", "Avant le premier message d’une session"),
        "UserPromptSubmit" => tr("Before each of your messages", "Avant chacun de tes messages"),
        "PreToolUse" => tr("Before a tool, which it may refuse", "Avant un outil, qu’il peut refuser"),
        "PostToolUse" => tr("After a tool", "Après un outil"),
        other => other,
    };
    match &hook.matcher {
        Some(matcher) => format!("{when} · {matcher}"),
        None => when.to_string(),
    }
}

/// La commande attend une décision, et rien d'autre ne la retient.
pub fn hook_waits(hook: &ExtensionHook) -> bool {
    hook.state == ExtensionHookState::Undecided && hook.blocked.is_none()
}

/// Où une commande se trouve : un accord est gardé partout, il n'agit que sous `Active`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookPlace {
    /// L'extension est chargée, et le harness en cours lance cette commande.
    Active,
    /// Le harness en cours est un Bash qui ne la lance pas ([`hook_without_bash`]).
    Bash,
    /// Éteinte, altérée, ou en cours de retrait.
    Unloaded,
    /// La réponse à une décision s'est perdue, et la liste n'a pas pu être relue.
    Unsure,
}

/// Pourquoi une session Bash ne lance pas cette commande ; `None` : elle la lance. `serves` : le Bash
/// en cours sait en lancer, `None` sous Kernel, qui ne le dit pas.
pub fn hook_without_bash(hook: &ExtensionHook, serves: Option<bool>) -> Option<&'static str> {
    let cells_only = hook.matcher.as_deref().is_some_and(|names| !names.split(['|', ',']).any(|name| name.trim() == "Bash"));
    match (serves, &hook.not_with_bash) {
        (Some(false), _) => Some(tr("Does not run with Bash: this version of Orcharness Bash runs no hook.", "Ne part pas sous Bash : cette version d’Orcharness Bash n’en lance aucun.")),
        (_, None) => None,
        (_, Some(_)) if cells_only => Some(tr("Does not run with Bash, which has no code cell.", "Ne part pas sous Bash, qui n’a pas de cellule de code.")),
        (_, Some(_)) => Some(tr("Does not run with Bash: this version of Orcharness cannot do it.", "Ne part pas sous Bash : cette version d’Orcharness ne sait pas le faire.")),
    }
}

/// Le geste a un sens dans cet état. Un état que cet Inser ne connaît pas n'en admet aucun.
pub fn hook_takes(hook: &ExtensionHook, decision: ExtensionHookDecision) -> bool {
    match decision {
        ExtensionHookDecision::Allow => hook.blocked.is_none() && matches!(hook.state, ExtensionHookState::Undecided | ExtensionHookState::Refused),
        ExtensionHookDecision::Refuse => matches!(hook.state, ExtensionHookState::Undecided | ExtensionHookState::Allowed),
        ExtensionHookDecision::Other => false,
    }
}

/// Où en est la commande : ce qui a été dit d'elle, ou d'elle avant que ses fichiers changent.
pub fn hook_state(hook: &ExtensionHook, place: HookPlace) -> &'static str {
    match (hook.state, hook.before) {
        _ if place == HookPlace::Unsure => tr("Unknown for now: read the list again.", "Inconnu pour l’instant : relis la liste."),
        (ExtensionHookState::Allowed, _) if hook.blocked.is_some() => tr("Allowed by you, held back by your organization.", "Autorisé par toi, retenu par ton organisation."),
        (ExtensionHookState::Allowed, _) if place == HookPlace::Unloaded => tr("Allowed, but the extension is not loaded: it does not run.", "Autorisé, mais l’extension n’est pas chargée : il ne part pas."),
        (ExtensionHookState::Allowed, _) if place == HookPlace::Bash => tr("Allowed: it runs by itself with Kernel, never with Bash.", "Autorisé : il part seul sous Kernel, jamais sous Bash."),
        (ExtensionHookState::Allowed, _) => tr("Allowed: it runs by itself.", "Autorisé : il part seul."),
        (ExtensionHookState::Refused, _) => tr("Refused: it never runs.", "Refusé : il ne part jamais."),
        (ExtensionHookState::Undecided, _) if hook.blocked.is_some() => tr("Your organization allows no hook of an extension.", "Ton organisation n’autorise aucun hook d’extension."),
        (ExtensionHookState::Undecided, Some(ExtensionHookDecision::Allow)) => tr(
            "To decide: you allowed it in another version, whose files were different.",
            "À décider : tu l’avais autorisé dans une autre version, aux fichiers différents.",
        ),
        (ExtensionHookState::Undecided, Some(ExtensionHookDecision::Refuse)) => tr(
            "To decide: you refused it in another version, whose files were different.",
            "À décider : tu l’avais refusé dans une autre version, aux fichiers différents.",
        ),
        (ExtensionHookState::Undecided, _) => tr("To decide: it does not run without your agreement.", "À décider : il ne part pas sans ton accord."),
        (ExtensionHookState::Other, _) => tr("Unknown state: update Inser.", "État inconnu : mets Inser à jour."),
    }
}

/// Ce qui la borne, et ce que son empreinte ne couvre pas.
pub fn hook_lines(hook: &ExtensionHook) -> Vec<String> {
    let seconds = hook.timeout_ms.div_ceil(1000);
    let mut lines = vec![tr_format!("Stopped after {seconds} s.", "Arrêté au bout de {seconds} s.")];
    if !hook.unpinned.is_empty() {
        let why = hook.unpinned.iter().map(|w| unpinned_line(*w)).collect::<Vec<_>>().join(" ");
        lines.push(tr_format!("This command can load code outside the fingerprint. {why}", "Ce hook peut charger du code hors empreinte. {why}"));
    }
    lines
}

/// « 2 hooks attendent ta décision. » ; `None` : tout est décidé.
pub fn waiting_line(contents: &ExtensionContents) -> Option<String> {
    match contents.hooks.iter().filter(|hook| hook_waits(hook)).count() {
        0 => None,
        1 => Some(tr("1 hook waits for your decision. It does not run.", "1 hook attend ta décision. Il ne part pas.").into()),
        n => Some(tr_format!("{n} hooks wait for your decision. They do not run.", "{n} hooks attendent ta décision. Ils ne partent pas.")),
    }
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
        ExtensionWhy::Matcher => tr("its filter names nothing that happens here, or is a regular expression", "son filtre ne nomme rien d’ici, ou est une expression régulière"),
        ExtensionWhy::Programs => tr("its programs are put on nobody’s path", "ses programmes ne sont ajoutés à aucun PATH"),
        // Une commande d'un moment connu (« PreToolUse #2 »), dont la forme ne se rend pas fidèlement.
        ExtensionWhy::Unsupported if item.kind == "hooks" && item.path.contains(" #") => tr(
            "Orcharness can’t run it exactly as its author wrote it",
            "Orcharness ne peut pas le lancer tel que son auteur l’a écrit",
        ),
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
        ExtensionNotice::Hooks => tr("the hooks you allowed run by themselves, outside the sandbox", "les hooks que tu as autorisés partent seuls, hors du bac à sable"),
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
    if !contents.hooks.is_empty() {
        return if servers.any(|s| !s.command.is_empty()) {
            tr("Unchecked code. Its servers, and the hooks you allow, run outside the sandbox with your rights.", "Code non vérifié. Ses serveurs, et les hooks que tu autorises, tournent hors du bac à sable, avec tes droits.")
        } else {
            tr("Unchecked code. The hooks you allow run outside the sandbox with your rights.", "Code non vérifié. Les hooks que tu autorises tournent hors du bac à sable, avec tes droits.")
        };
    }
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

/// Rien du paquet ne peut servir.
pub fn hollow(contents: &ExtensionContents) -> bool {
    contents.components.is_empty() && contents.hooks.is_empty()
}

/// L'installation n'apporterait rien, ou serait refusée d'avance.
pub fn installable(review: &ExtensionReview) -> bool {
    review.taken.is_none() && !hollow(&review.contents) && review.installed.as_ref().is_none_or(|i| i.digest != review.digest || i.changes.is_none())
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
        // Un garde sur lequel l'utilisateur compte a pu s'arrêter là.
        "extension.hooks" => {
            let counted = |mark: &str| {
                let (name, count) = text.strip_prefix("Extension ")?.split_once(mark)?.0.rsplit_once(": ")?;
                Some((name, count.parse::<u32>().ok()?))
            };
            // « … 1 more is no longer in it. » : la nouvelle version n'a rien à leur place.
            let more = text.strip_suffix(" no longer in it.").and_then(|t| t.rsplit_once("again. ")).and_then(|(_, t)| t.split(' ').next()?.parse::<u32>().ok());
            Some(if let Some((name, n)) = counted(" of its hooks changed") {
                let (label, detail) = match n {
                    1 => (tr_format!("1 hook of {name} to allow again", "1 hook de {name} à autoriser de nouveau"), tr("changed since you allowed it, it does not run", "changé depuis ton accord, il ne part pas")),
                    n => (tr_format!("{n} hooks of {name} to allow again", "{n} hooks de {name} à autoriser de nouveau"), tr("changed since you allowed them, they do not run", "changés depuis ton accord, ils ne partent pas")),
                };
                let detail = match more {
                    None => detail.to_string(),
                    Some(1) => tr_format!("{detail}. 1 other is gone", "{detail}. 1 autre a disparu"),
                    Some(n) => tr_format!("{detail}. {n} others are gone", "{detail}. {n} autres ont disparu"),
                };
                (label, detail)
            } else {
                match counted(" of the hooks you had allowed") {
                    Some((name, 1)) => (tr_format!("1 hook of {name} is gone", "1 hook de {name} a disparu"), tr("you had allowed it, this version no longer has it", "tu l’avais autorisé, cette version ne l’a plus").into()),
                    Some((name, n)) => (tr_format!("{n} hooks of {name} are gone", "{n} hooks de {name} ont disparu"), tr("you had allowed them, this version no longer has them", "tu les avais autorisés, cette version ne les a plus").into()),
                    None => (tr("Hooks to allow again", "Hooks à autoriser de nouveau").into(), text.into()),
                }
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
        for why in ["agents", "hooks", "matcher", "programs", "unsupported", "moved", "name", "taken", "header", "arguments", "subfolder", "userConfig", "clientValue", "outside", "declaration", "layout"] {
            let item: ExtensionIgnored = serde_json::from_value(json!({"kind": "k", "path": "p", "why": why, "reason": "RAISON"})).unwrap();
            let (en, fr) = both(|| ignored_line(&item));
            assert!(en != fr && !en.contains("RAISON"), "{why}");
        }
        // Un moment inconnu, ou une commande d'un moment connu qui ne se rend pas fidèlement.
        let left = |path: &str| ignored_line(&serde_json::from_value(json!({"kind": "hooks", "path": path, "why": "unsupported", "reason": "R"})).unwrap());
        assert!(left("hooks/hooks.json Stop").ends_with("nothing of this kind"));
        assert!(left("hooks/hooks.json PreToolUse #2").ends_with("exactly as its author wrote it"));
        for notice in ["unknownField", "otherManifest", "dependencies", "packages", "skillName", "clientValue", "dataFolder", "unrun", "hooks"] {
            let warning: ExtensionWarning = serde_json::from_value(json!({"notice": notice, "path": "p", "text": "TEXTE"})).unwrap();
            let (en, fr) = both(|| warning_line(&warning));
            assert!(en != fr && !en.contains("TEXTE"), "{notice}");
        }
    }

    fn hook(state: &str, more: serde_json::Value) -> serde_json::Value {
        let mut hook = json!({"digest": "a", "event": "PreToolUse", "matcher": "Bash", "command": "./garde.sh", "timeoutMs": 5000, "state": state,
            "unpinned": []});
        hook.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
        hook
    }

    fn with_hooks(hooks: serde_json::Value) -> ExtensionContents {
        serde_json::from_value(json!({"format": "claudeCode", "name": "n", "components": [], "hooks": hooks,
            "ignored": [{"kind": "hooks", "path": "hooks/hooks.json", "why": "hooks", "reason": "1 of its 2 commands may not run"},
                {"kind": "hooks", "path": "hooks/hooks.json Stop", "why": "unsupported", "reason": "no event named Stop"},
                {"kind": "hooks", "path": "hooks.json", "why": "hooks", "reason": "another form"}],
            "warnings": [{"notice": "hooks", "path": "hooks/hooks.json", "text": "1 of its 2 commands run"}]})).unwrap()
    }

    /// Chaque état a sa phrase, et une commande retenue par l'organisation n'attend rien de l'utilisateur.
    #[test]
    fn l_etat_d_un_hook_se_lit() {
        let one = |value| serde_json::from_value::<ExtensionHook>(value).unwrap();
        let states = [hook("undecided", json!({})), hook("undecided", json!({"before": "allow"})), hook("undecided", json!({"before": "refuse"})),
            hook("allowed", json!({})), hook("refused", json!({})), hook("undecided", json!({"blocked": "policy"})), hook("allowed", json!({"blocked": "policy"})),
            hook("eclipse", json!({"before": "lune"}))].map(one);
        for language in [Language::English, Language::French] {
            let said: std::collections::BTreeSet<_> = with_language(language, || states.iter().map(|hook| hook_state(hook, HookPlace::Active)).collect());
            assert_eq!(said.len(), states.len(), "{said:?}");
        }
        assert_eq!(states.iter().filter(|hook| hook_waits(hook)).count(), 3);
        // Sous Bash, ou dans une extension éteinte, un hook autorisé ne se dit pas actif.
        for place in [HookPlace::Bash, HookPlace::Unloaded] {
            assert_eq!(states.iter().filter(|hook| hook_state(hook, place) != hook_state(hook, HookPlace::Active)).count(), 1, "{place:?}");
        }
        // Un Bash qui sait les lancer ne dit rien. Sinon, chaque raison a sa phrase.
        let (free, old) = (one(hook("allowed", json!({}))), one(hook("allowed", json!({"notWithBash": "no point"}))));
        let cell = one(hook("allowed", json!({"matcher": "run_code", "notWithBash": "a cell"})));
        assert_eq!([Some(true), None].map(|serves| hook_without_bash(&free, serves)), [None, None]);
        let why: std::collections::BTreeSet<_> = [(&free, Some(false)), (&old, Some(true)), (&cell, None)].map(|(hook, serves)| hook_without_bash(hook, serves)).into();
        assert!(why.len() == 3 && !why.contains(&None), "{why:?}");
        // À décider, trois fois ; autorisé ; refusé ; retenu ; autorisé et retenu ; un état inconnu.
        let takes = |decision| states.iter().map(|hook| hook_takes(hook, decision)).collect::<Vec<_>>();
        assert_eq!(takes(ExtensionHookDecision::Allow), [true, true, true, false, true, false, false, false]);
        assert_eq!(takes(ExtensionHookDecision::Refuse), [true, true, true, true, false, true, true, false]);
        with_language(Language::French, || {
            assert_eq!(hook_when(&states[0]), "Avant un outil, qu’il peut refuser · Bash");
            assert_eq!(hook_when(&one(hook("undecided", json!({"event": "SessionStart", "matcher": null})))), "Avant le premier message d’une session");
            assert_eq!(hook_when(&one(hook("undecided", json!({"event": "Eclipse", "matcher": null})))), "Eclipse");
            let fetched = one(hook("undecided", json!({"unpinned": ["fetched"], "timeoutMs": 1500})));
            assert_eq!(hook_lines(&fetched), ["Arrêté au bout de 2 s.", "Ce hook peut charger du code hors empreinte. Il télécharge des paquets à son démarrage."]);
        });
        assert!(hook_refusal("extension_changed: x").starts_with("This command changed") && hook_refusal("extension_refused: policy:x").starts_with("This command can"));
        assert_eq!(hook_refusal("extension_busy: x"), refusal("extension_busy: x"));
        // Retiré à un hook qui tourne encore : ni « refusé » sans réserve, ni panne sans suite.
        let running = "extension_failed: a hook of this extension was told to stop and has not ended yet. It does not start again. Try again";
        assert!(unfinished(running) && hook_refusal(running).starts_with("One of its hooks is still running."));
        // Le texte du Kernel, mot pour mot (`extensions/remove.rs`).
        let serving = "extension_failed: a server of this extension was told to stop and still runs. Nothing of it was erased, and it does not start again. Try again";
        assert!(refusal(serving).starts_with("One of its servers is still running. Nothing was erased"));
        assert_eq!(refusal("extension_failed: the disk is full"), "Could not finish. the disk is full");
    }

    /// Montrés un par un, les hooks ne se redisent pas en « non chargés ». Un Orcharness plus ancien, qui
    /// n'en donne aucun, garde ses lignes, et un paquet qui n'a que des hooks s'installe.
    #[test]
    fn les_hooks_montres_ne_se_redisent_pas() {
        let shown = with_hooks(json!([hook("undecided", json!({})), hook("allowed", json!({}))]));
        assert_eq!(left_out(&shown).map(|item| item.path.as_str()).collect::<Vec<_>>(), ["hooks/hooks.json Stop", "hooks.json"]);
        assert_eq!(remarks(&shown).count(), 0);
        assert_eq!(summary(&shown), "2 hooks · 2 items not loaded");
        assert_eq!(waiting_line(&shown).as_deref(), Some("1 hook waits for your decision. It does not run."));
        assert!(!hollow(&shown) && risk_line(&shown).starts_with("Unchecked code. The hooks you allow"));
        let before = with_hooks(json!([]));
        assert_eq!((left_out(&before).count(), remarks(&before).count(), waiting_line(&before)), (3, 1, None));
        assert!(hollow(&before) && risk_line(&before).starts_with("Unchecked text."));
        assert_eq!(serde_json::to_value(&before).unwrap().get("hooks"), None);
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
        let again = |n: u32| notice("extension.hooks", &format!("Extension outils: {n} of its hooks changed since they were allowed, and will not run until they are allowed again.")).unwrap();
        assert_eq!(again(1), ("1 hook of outils to allow again".into(), "changed since you allowed it, it does not run".into()));
        assert_eq!(again(2).0, "2 hooks of outils to allow again");
        // Un garde que la nouvelle version n'a plus : dit seul, ou avec ceux qui redemandent.
        let changed = "Extension outils: 1 of its hooks changed since they were allowed, and will not run until they are allowed again.";
        for (text, label, detail) in [
            (format!("{changed} 1 more is no longer in it."), "1 hook of outils to allow again", "changed since you allowed it, it does not run. 1 other is gone"),
            (format!("{changed} 2 more are no longer in it."), "1 hook of outils to allow again", "changed since you allowed it, it does not run. 2 others are gone"),
            ("Extension outils: 1 of the hooks you had allowed is no longer in it.".into(), "1 hook of outils is gone", "you had allowed it, this version no longer has it"),
            ("Extension outils: 3 of the hooks you had allowed are no longer in it.".into(), "3 hooks of outils are gone", "you had allowed them, this version no longer has them"),
        ] {
            assert_eq!(notice("extension.hooks", &text).unwrap(), (label.to_string(), detail.to_string()));
        }
        assert_eq!(notice("extension.hooks", "x").unwrap().1, "x");
        assert!(notice("extension.unread", "x").is_some() && notice("skills.untrusted", "x").is_some() && notice("skills.loaded", "x").is_none());
        with_language(Language::French, || assert!(notice("skills.untrusted", "").unwrap().1.contains("Projets de confiance")));
    }
}
