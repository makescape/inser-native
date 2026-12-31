//! La mémoire simulée : les règles du Kernel qui se voient à l'écran (versions, taille, secret,
//! rejeu), sans fichier ni projet réel.

use serde_json::{Value, json};

use super::state::{R, State, parse, to_value};
use crate::harness::memory::*;

const DAY_MS: i64 = 86_400_000;

#[derive(Default)]
pub(super) struct Memory {
    pub scopes: Vec<MemoryScope>,
    /// Clé de la saisie et note qu'elle a créée.
    keys: Vec<(String, String)>,
    /// Sessions à qui chaque note a été donnée.
    pub given: Vec<(String, MemoryRecipient)>,
    drawn: u32,
}

pub(super) fn limit(scope: MemoryScopeName) -> u64 {
    match scope {
        MemoryScopeName::User => 2048,
        MemoryScopeName::Project => 6144,
    }
}

/// Octets d'une note comme le Kernel la compte : la ligne que l'agent lit, guillemets échappés.
fn cost(text: &str) -> usize {
    text.len() + text.matches('"').count() + 16
}

impl Memory {
    fn at(&self, id: &str) -> Option<(usize, usize)> {
        self.scopes.iter().enumerate().find_map(|(s, scope)| scope.notes.iter().position(|n| n.id == id).map(|n| (s, n)))
    }

    pub fn scope(&mut self, scope: MemoryScopeName, project: Option<&str>) -> &mut MemoryScope {
        let project = project.filter(|_| scope == MemoryScopeName::Project).map(str::to_string);
        let at = self.scopes.iter().position(|s| s.scope == scope && s.project == project).unwrap_or_else(|| {
            self.scopes.push(MemoryScope { scope, project, present: true, used: 0, limit: limit(scope), notes: vec![] });
            self.scopes.len() - 1
        });
        &mut self.scopes[at]
    }

    fn count(&mut self) {
        for scope in &mut self.scopes {
            scope.used = scope.notes.iter().filter(|n| n.state == MemoryState::Active).map(|n| cost(&n.text) as u64).sum();
        }
    }
}

fn check(text: &str) -> R<String> {
    let text = text.trim();
    match text {
        "" => Err("memory_text: a note needs a text".into()),
        _ if text.len() > 1024 => Err(format!("memory_full: this note takes {} bytes, 1024 at most. Shorten it.", text.len())),
        _ if ["ghp_", "sk-", "glpat-"].iter().any(|t| text.contains(t)) => Err("memory_secret: this note seems to hold a secret. It was not kept.".into()),
        _ if text.contains('\n') => Err("memory_text: a note is one line of plain text".into()),
        _ => Ok(text.into()),
    }
}

fn room(scope: &MemoryScope, but: Option<&str>, text: &str) -> R<()> {
    let used: usize = scope.notes.iter().filter(|n| n.state == MemoryState::Active && Some(n.id.as_str()) != but).map(|n| cost(&n.text)).sum();
    if used + cost(text) > scope.limit as usize {
        return Err(format!("memory_full: {used} of {} bytes are taken and this note takes {}. Forget or shorten a note.", scope.limit, cost(text)));
    }
    Ok(())
}

impl State {
    /// Ce que montre une machine où les notes servent : une de l'utilisateur, une du projet donnée à
    /// un fil Claude et à un fil Bash, une trop ancienne, et une que l'agent vient de proposer après
    /// avoir lu une page.
    pub(super) fn memory_demo(&mut self) {
        use inser_core::i18n::tr;
        let task = "desk-1795932000000-a41c09";
        let Some(project) = self.tasks.get(task).map(|rec| rec.view.repo.clone()) else { return };
        let mine = MemoryOrigin { sources_known: true, ..Default::default() };
        let user = self.draw_note(tr("Answer in French, code in English.", "Réponds en français, code en anglais."), MemoryState::Active, mine.clone());
        let kept = self.draw_note(tr("The tests need Docker.", "Les tests demandent Docker."), MemoryState::Active, mine.clone());
        let mut old = self.draw_note(tr("The staging server is on port 8081.", "Le serveur de préproduction est sur le port 8081."), MemoryState::Stale, mine);
        (old.created_ms, old.confirmed_ms, old.until_ms) = (self.clock - 120 * DAY_MS, Some(self.clock - 120 * DAY_MS), self.clock - 30 * DAY_MS);
        let proposed = self.draw_note(
            tr("Hub tests run with `cargo test -p hub`.", "Les tests du hub se lancent avec `cargo test -p hub`."),
            MemoryState::Proposed,
            MemoryOrigin {
                agent: true, session: Some(MemoryRecipient { harness: "kernel".into(), task_id: task.into() }), engine: Some("claude".into()),
                turn: Some(2), sources: vec!["https://docs.exemple.org/hub".into()], sources_known: true,
            },
        );
        for (session, harness) in [(task, "kernel"), ("bash-demo", "bash")] {
            self.memory.given.push((kept.id.clone(), MemoryRecipient { harness: harness.into(), task_id: session.into() }));
        }
        let given = json!({"engine": "claude", "whole": true, "added": [kept.id, user.id], "withdrawn": [],
            "notes": [{"id": kept.id, "version": 1}, {"id": user.id, "version": 1}]});
        let (id, version) = (proposed.id.clone(), proposed.version);
        self.memory.scope(MemoryScopeName::User, None).notes.push(user);
        self.memory.scope(MemoryScopeName::Project, Some(&project)).notes.extend([old, kept, proposed]);
        self.seq += 1;
        let (seq, ts_ms) = (self.seq, self.clock);
        if let Some(rec) = self.tasks.get_mut(task) {
            let payload = given.as_object().cloned().unwrap_or_default();
            rec.context.push(crate::harness::JournalEvent { seq, ts_ms, task_id: task.into(), turn: Some(1), kind: "memory.given".into(), payload: payload.into_iter().collect() });
        }
        self.notice(task, "memory.proposed", &format!("Note suggested: {id} v{version}"), true);
    }

    pub(super) fn memory_on(&self) -> bool {
        self.flags().iter().any(|flag| flag.name == MEMORY_FLAG && flag.on)
    }

    fn memory_ready(&self) -> R<()> {
        if self.memory_on() { Ok(()) } else { Err("memory_off: notes are off on this machine (flag memory.notes)".into()) }
    }

    /// Une note telle que le Kernel la garde. `agent` : le moteur et la session d'une proposition.
    pub(super) fn draw_note(&mut self, text: &str, state: MemoryState, origin: MemoryOrigin) -> MemoryNote {
        self.memory.drawn += 1;
        let now = self.clock;
        let kept = if state == MemoryState::Proposed { 14 } else { 90 };
        MemoryNote {
            id: format!("m{:08x}", 0x4f2a_1c00 + self.memory.drawn), version: 1, text: text.into(), state, why: None, origin,
            created_ms: now, confirmed_ms: (state != MemoryState::Proposed).then_some(now), until_ms: now + kept * DAY_MS, replaces: None,
        }
    }

    pub(super) fn memory_view(&mut self) -> Value {
        self.memory.scope(MemoryScopeName::User, None);
        self.memory.count();
        self.memory.scopes.sort_by_key(|s| s.project.clone());
        to_value(&MemoryView { enabled: self.memory_on(), project: None, scopes: self.memory.scopes.clone(), unreadable: vec![] })
    }

    pub(super) fn memory_add(&mut self, params: &Value) -> R<Value> {
        self.memory_ready()?;
        let call: MemoryAdd = parse(params)?;
        if let Some((_, id)) = self.memory.keys.iter().find(|(key, _)| *key == call.key) {
            let Some((s, n)) = self.memory.at(id) else { return Err("memory_version: this note changed since it was read.".into()) };
            return Ok(to_value(&self.memory.scopes[s].notes[n]));
        }
        let text = check(&call.text)?;
        if call.scope == MemoryScopeName::Project && call.folder.is_none() {
            return Err("memory_invalid: name the project's folder".into());
        }
        room(self.memory.scope(call.scope, call.folder.as_deref()), None, &text)?;
        let note = self.draw_note(&text, MemoryState::Active, MemoryOrigin { sources_known: true, ..Default::default() });
        self.memory.keys.push((call.key, note.id.clone()));
        self.memory.scope(call.scope, call.folder.as_deref()).notes.push(note.clone());
        Ok(to_value(&note))
    }

    pub(super) fn memory_decide(&mut self, params: &Value) -> R<Value> {
        let call: MemoryDecide = parse(params)?;
        let refuse = call.decision == MemoryDecision::Refuse;
        if !refuse {
            self.memory_ready()?;
        }
        let Some((s, n)) = self.memory.at(&call.id) else {
            return if refuse { Ok(json!({"refused": true})) } else { Err("memory_version: this note changed since it was read.".into()) };
        };
        let found = self.memory.scopes[s].notes[n].clone();
        if found.version != call.version {
            return Err("memory_version: this note changed since it was read. Read the notes again.".into());
        }
        if refuse {
            self.memory.scopes[s].notes.remove(n);
            return Ok(json!({"refused": true}));
        }
        let text = check(call.text.as_deref().unwrap_or(&found.text))?;
        let replaced = found.replaces.as_ref().map(|r| r.id.clone());
        room(&self.memory.scopes[s], Some(replaced.as_deref().unwrap_or(&call.id)), &text)?;
        let now = self.clock;
        let note = &mut self.memory.scopes[s].notes[n];
        note.version += u64::from(note.text != text);
        (note.text, note.state, note.why, note.replaces) = (text, MemoryState::Active, None, None);
        (note.confirmed_ms, note.until_ms) = (Some(now), now + 90 * DAY_MS);
        let note = note.clone();
        self.memory.scopes[s].notes.retain(|n| Some(&n.id) != replaced.as_ref());
        Ok(json!({"note": note, "refused": false}))
    }

    pub(super) fn memory_forget(&mut self, params: &Value) -> R<Value> {
        let call: MemoryForget = parse(params)?;
        let mut forgotten = 0;
        for scope in &mut self.memory.scopes {
            let before = scope.notes.len();
            scope.notes.retain(|n| !call.ids.contains(&n.id));
            forgotten += (before - scope.notes.len()) as u32;
        }
        let sessions = self.memory.given.iter().filter(|(id, _)| call.ids.contains(id)).map(|(_, session)| session.clone()).collect();
        Ok(to_value(&MemoryForgotten { forgotten, sessions, unreadable: 0 }))
    }

    pub(super) fn memory_resume(&mut self, params: &Value) -> R<Value> {
        self.memory_ready()?;
        let call: MemoryResume = parse(params)?;
        let moved: Vec<MemoryNote> = self.memory.scopes.iter().filter(|s| !s.present && s.project.as_deref() == Some(&call.project))
            .flat_map(|s| s.notes.clone()).map(|n| MemoryNote { version: n.version + 1, state: MemoryState::Suspended, why: Some(MemorySuspended::Moved), ..n }).collect();
        if moved.is_empty() {
            return Err("memory_invalid: no note waits at that path".into());
        }
        self.memory.scopes.retain(|s| s.project.as_deref() != Some(&call.project));
        let scope = self.memory.scope(MemoryScopeName::Project, Some(&call.folder));
        scope.notes.extend(moved);
        Ok(to_value(scope))
    }
}
