//! Les extensions simulées : une source connue, sa mise à jour qui ajoute un serveur, et les refus
//! que la page doit savoir dire. Rien n'est lu sur le disque ni sur le réseau.

use serde_json::{Value, json};

use super::state::{R, State, parse, to_value};
use crate::harness::extensions::*;

#[derive(Default)]
pub(super) struct Extensions {
    pub list: Vec<ExtensionEntry>,
    reviews: Vec<ExtensionReview>,
    drawn: u32,
    revision: u64,
}

fn digest(version: &str) -> String {
    format!("{:0<64}", if version == "1.0.0" { "3f9c1a77be" } else { "a84d20c5e1" })
}

/// Deux commandes que l'extension lancerait seule. Leur empreinte suit la version, comme celle du
/// Kernel suit les fichiers : une nouvelle version redemande.
fn hooks(version: &str) -> Vec<ExtensionHook> {
    [("UserPromptSubmit", None, "./hooks/rappel.sh", "51c0"), ("PreToolUse", Some("Bash"), "node ./hooks/garde.js --refuser 'git push'", "9e77")]
        .into_iter()
        .map(|(event, matcher, command, start)| ExtensionHook {
            digest: format!("{:0<64}", format!("{start}{}", version.replace('.', ""))), event: event.into(), matcher: matcher.map(String::from),
            command: command.into(), timeout_ms: 5_000, state: ExtensionHookState::Undecided, before: None, blocked: None, unpinned: vec![],
            not_with_bash: "this harness has no point where a hook could be called".into(),
        })
        .collect()
}

/// Ce que le Kernel redit des hooks à un client qui ne les montre pas : l'un attend, l'autre part.
fn settle(contents: &mut ExtensionContents) {
    contents.ignored.retain(|item| item.why != ExtensionWhy::Hooks);
    contents.warnings.retain(|warning| warning.notice != ExtensionNotice::Hooks);
    let (all, allowed) = (contents.hooks.len(), contents.hooks.iter().filter(|hook| hook.state == ExtensionHookState::Allowed).count());
    if allowed < all {
        contents.ignored.insert(0, ExtensionIgnored {
            kind: "hooks".into(), path: "hooks/hooks.json".into(), why: ExtensionWhy::Hooks,
            reason: format!("{} of its {all} commands may not run: each one waits for the user to allow it", all - allowed),
        });
    }
    if allowed > 0 {
        contents.warnings.push(ExtensionWarning {
            notice: ExtensionNotice::Hooks, path: "hooks/hooks.json".into(),
            text: format!("{allowed} of its {all} commands, which the user allowed, run by themselves outside the sandbox"),
        });
    }
}

/// La version 1.1.0 ajoute un serveur qui télécharge ses paquets.
fn contents(version: &str) -> ExtensionContents {
    let server = |name: &str, command: &[&str], unpinned: Vec<ExtensionUnpinned>| ExtensionComponent {
        kind: ExtensionKind::Server, name: name.into(), description: String::new(), path: String::new(), user_only: false, not_with_bash: None,
        server: Some(ExtensionServer {
            transport: "stdio".into(), command: command.iter().map(|c| c.to_string()).collect(), folder: None, url: None, host: None,
            variables: vec!["OUTILS_TOKEN".into()], environment: vec![ExtensionVariable { name: "OUTILS_MODE".into(), value: "lecture".into() }],
            headers: vec![], unpinned, signed_in: None,
        }),
    };
    let mut components = vec![server("ext_outils_notes", &["node", "./server.js", "--titre", "Mes notes"], vec![])];
    if version != "1.0.0" {
        components.insert(0, server("ext_outils_recherche", &["npx", "-y", "@exemple/recherche"], vec![ExtensionUnpinned::Fetched]));
    }
    components.push(ExtensionComponent {
        kind: ExtensionKind::Skill, name: "outils-relire".into(), description: "Relit un texte avant de l'envoyer.".into(), path: "skills/relire".into(),
        user_only: false, not_with_bash: Some("it names a file outside its folder".into()), server: None,
    });
    components.push(ExtensionComponent {
        kind: ExtensionKind::Command, name: "outils-resume".into(), description: "Résume les changements du jour.".into(), path: "commands/resume.md".into(),
        user_only: true, not_with_bash: None, server: None,
    });
    let mut contents = ExtensionContents {
        format: ExtensionFormat::ClaudeCode, name: "outils".into(), title: Some("Outils".into()), version: Some(version.into()),
        description: Some("Des outils de relecture pour une petite équipe.".into()), author: Some("Équipe Exemple".into()), components,
        hooks: hooks(version),
        ignored: vec![
            ExtensionIgnored { kind: "bin".into(), path: "bin".into(), why: ExtensionWhy::Programs, reason: "its programs are put on nobody's path".into() },
        ],
        warnings: vec![ExtensionWarning { notice: ExtensionNotice::ClientValue, path: "skills/relire/SKILL.md".into(), text: "it reads ${CLAUDE_PROJECT_DIR}".into() }],
    };
    settle(&mut contents);
    contents
}

impl State {
    pub(super) fn extensions_on(&mut self) {
        self.flags_applied.insert(EXTENSIONS_FLAG.into(), (true, crate::harness::FlagSource::File));
        self.flags_file.insert(EXTENSIONS_FLAG.into(), true);
    }

    fn extensions_ready(&self) -> R<()> {
        let on = self.flags().iter().any(|flag| flag.name == EXTENSIONS_FLAG && flag.on);
        if on { Ok(()) } else { Err("extension_off: extensions are off on this machine (flag extensions)".into()) }
    }

    pub(super) fn extension_list(&self) -> R<Value> {
        self.extensions_ready()?;
        Ok(to_value(&ExtensionList { extensions: self.extensions.list.clone() }))
    }

    pub(super) fn extension_review(&mut self, params: &Value) -> R<Value> {
        self.extensions_ready()?;
        let call: ExtensionReviewCall = parse(params)?;
        let installed = call.id.as_ref().and_then(|id| self.extensions.list.iter().find(|e| &e.id == id)).cloned();
        let source = match (&call.source, &installed) {
            (Some(source), _) => source.clone(),
            (None, Some(entry)) => entry.source.clone(),
            (None, None) => return Err("extension_revision: this extension is gone. Read the list again.".into()),
        };
        match &source {
            ExtensionSource::Git { url, .. } if url.contains('@') && url.starts_with("https") => return Err("extension_invalid: an address may not hold a password or a token".into()),
            ExtensionSource::Git { url, .. } if url.contains("absent") => return Err("extension_unreachable: the repository did not answer".into()),
            ExtensionSource::Git { url, .. } if url.contains("lien") => return Err("extension_refused: `docs/guide.md` is a link".into()),
            _ => {}
        }
        let installed = installed.or_else(|| self.extensions.list.iter().find(|e| e.id == "outils").cloned());
        let version = if installed.is_some() { "1.1.0" } else { "1.0.0" };
        self.extensions.drawn += 1;
        let mut contents = contents(version);
        // La même commande, dans une version aux fichiers différents : la fiche dit ce qui avait été décidé.
        for hook in &mut contents.hooks {
            let before = installed.iter().flat_map(|e| &e.contents).flat_map(|c| &c.hooks).find(|one| one.command == hook.command);
            hook.before = before.and_then(|one| match one.state {
                ExtensionHookState::Allowed => Some(ExtensionHookDecision::Allow),
                ExtensionHookState::Refused => Some(ExtensionHookDecision::Refuse),
                _ => one.before,
            });
        }
        let review = ExtensionReview {
            review_id: format!("r{:08x}", self.extensions.drawn), id: "outils".into(), digest: digest(version), source, commit: Some(digest(version)[..40].into()),
            files: 12, bytes: 34_120, taken: None,
            installed: installed.map(|entry| {
                let added = contents.components.iter().filter(|c| !entry.contents.iter().flat_map(|k| &k.components).any(|k| k.name == c.name)).cloned().collect();
                ExtensionInstalled {
                    revision: entry.revision, digest: entry.digest, version: entry.version, commit: entry.commit,
                    changes: (entry.state != ExtensionState::Suspended).then(|| ExtensionChanges {
                        added, removed: vec![], changed: vec![],
                        files: vec![ExtensionFile { path: "plugin.json".into(), change: ExtensionFileChange::Changed }],
                    }),
                }
            }),
            contents, until_ms: self.clock + 3_600_000,
        };
        self.extensions.reviews.push(review.clone());
        Ok(to_value(&review))
    }

    pub(super) fn extension_install(&mut self, params: &Value) -> R<Value> {
        self.extensions_ready()?;
        let call: ExtensionInstall = parse(params)?;
        let Some(review) = self.extensions.reviews.iter().find(|r| r.review_id == call.review_id && r.digest == call.digest).cloned() else {
            return Err("extension_changed: this review is no longer kept. Read the source again.".into());
        };
        let before = self.extensions.list.iter().find(|e| e.id == review.id).cloned();
        let Some(scope) = call.scope.or_else(|| before.as_ref().map(|e| e.scope.clone())) else {
            return Err("extension_invalid: name the projects it is loaded in".into());
        };
        self.extensions.revision += 1;
        let entry = ExtensionEntry {
            id: review.id.clone(), name: review.contents.name.clone(), version: review.contents.version.clone(), digest: review.digest, source: review.source,
            commit: review.commit, scope, state: ExtensionState::Active, why: None, revision: self.extensions.revision,
            installed_ms: before.map_or(self.clock, |e| e.installed_ms), updated_ms: self.clock, contents: Some(review.contents),
        };
        self.extensions.list.retain(|e| e.id != entry.id);
        self.extensions.list.push(entry.clone());
        Ok(to_value(&entry))
    }

    pub(super) fn extension_set(&mut self, params: &Value) -> R<Value> {
        self.extensions_ready()?;
        let call: ExtensionSet = parse(params)?;
        self.extensions.revision += 1;
        let revision = self.extensions.revision;
        let Some(entry) = self.extensions.list.iter_mut().find(|e| e.id == call.id && e.revision == call.revision) else {
            return Err("extension_revision: this extension changed since it was read. Read the list again.".into());
        };
        if let Some(on) = call.enabled {
            entry.state = if on { ExtensionState::Active } else { ExtensionState::Off };
        }
        if let Some(scope) = call.scope {
            entry.scope = scope;
        }
        (entry.revision, entry.updated_ms) = (revision, self.clock);
        Ok(to_value(&entry.clone()))
    }

    /// Une décision pour une commande, à la révision lue.
    pub(super) fn extension_hook(&mut self, params: &Value) -> R<Value> {
        self.extensions_ready()?;
        let call: ExtensionHookDecide = parse(params)?;
        self.extensions.revision += 1;
        let revision = self.extensions.revision;
        let Some(entry) = self.extensions.list.iter_mut().find(|e| e.id == call.id && e.revision == call.revision) else {
            return Err("extension_revision: this extension changed since it was read. Read the list again.".into());
        };
        let Some((contents, at)) = entry.contents.as_mut().and_then(|c| Some((c.hooks.iter().position(|h| h.digest == call.digest)?, c))).map(|(at, c)| (c, at)) else {
            return Err("extension_changed: this is not a hook of the version installed".into());
        };
        let hook = &mut contents.hooks[at];
        if hook.blocked.is_some() && call.decision == ExtensionHookDecision::Allow {
            return Err("extension_refused: policy:hostCommands: Exemple does not allow the hooks of an extension.".into());
        }
        (hook.state, hook.before) = match call.decision {
            ExtensionHookDecision::Allow => (ExtensionHookState::Allowed, None),
            _ => (ExtensionHookState::Refused, None),
        };
        settle(contents);
        (entry.revision, entry.updated_ms) = (revision, self.clock);
        Ok(to_value(&entry.clone()))
    }

    pub(super) fn extension_remove(&mut self, params: &Value) -> R<Value> {
        self.extensions_ready()?;
        let call: ExtensionRemove = parse(params)?;
        let before = self.extensions.list.len();
        self.extensions.list.retain(|e| e.id != call.id);
        Ok(to_value(&ExtensionRemoved { removed: self.extensions.list.len() != before }))
    }

    /// Les skills du dossier : une de l'utilisateur, et celles des extensions allumées qui y valent.
    pub(super) fn folder_catalog(&self, params: &Value) -> Value {
        let folder = params["folder"].as_str().unwrap_or_default();
        let mut skills = vec![json!({"name": "bilan", "description": "Fait le bilan d'une session.", "source": "user"})];
        for entry in self.extensions.list.iter().filter(|e| e.state == ExtensionState::Active) {
            let here = match &entry.scope {
                ExtensionScope::All => true,
                ExtensionScope::Projects { projects } => projects.iter().any(|p| folder.starts_with(p.as_str())),
            };
            for c in entry.contents.iter().flat_map(|k| &k.components).filter(|c| here && c.kind != ExtensionKind::Server) {
                skills.push(json!({"name": c.name, "description": c.description, "source": "extension", "userOnly": c.user_only}));
            }
        }
        json!({"skills": skills, "agents": []})
    }
}
