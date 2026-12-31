//! La mémoire (DEV-INS-311) : les notes que le Kernel garde, et les décisions de l'utilisateur.
//! Rien n'est retenu ici d'une session à l'autre, et aucune décision n'est prise d'avance.

use gpui_kit::{Context, Task};

use super::AgentsStore;
use crate::harness::{
    HarnessClient, HarnessFuture, MEMORY_METHOD, MemoryAdd, MemoryDecide, MemoryDecision, MemoryForget, MemoryForgotten, MemoryNote,
    MemoryQuery, MemoryResume, MemoryScopeName, MemoryView,
};
use crate::settings::memory::outdated;

/// L'action en cours : une seule à la fois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryOp {
    Add,
    /// Sur cette note.
    Decide(String),
    Forget(String),
    Resume(String),
}

/// La dernière saisie envoyée et sa clé. Le même texte renvoyé après une réponse perdue porte la
/// même clé : le Kernel répond alors la note déjà gardée, sans en créer une seconde.
#[derive(Clone, PartialEq, Eq)]
struct Sent {
    scope: MemoryScopeName,
    folder: Option<String>,
    text: String,
    key: String,
}

#[derive(Default)]
pub struct MemorySlot {
    pub view: Option<MemoryView>,
    pub error: Option<String>,
    pub loading: bool,
    pub op: Option<MemoryOp>,
    pub action_error: Option<String>,
    /// La note que nomme le refus ; `None` pour une saisie.
    pub refused: Option<String>,
    /// Le dernier oubli, tant qu'il n'est pas masqué.
    pub forgotten: Option<MemoryForgotten>,
    sent: Option<Sent>,
    /// Notes nommées par un fil et absentes de la liste, déjà cherchées une fois.
    sought: std::collections::HashSet<String>,
    again: bool,
}

impl MemorySlot {
    pub fn note(&self, id: &str) -> Option<(&crate::harness::MemoryScope, &MemoryNote)> {
        self.view.iter().flat_map(|view| &view.scopes).find_map(|scope| scope.notes.iter().find(|note| note.id == id).map(|note| (scope, note)))
    }

    /// Les notes servent, et il y en a : allumée par défaut, la mémoire de presque tous est vide.
    pub fn serves(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.enabled && view.scopes.iter().any(|scope| !scope.notes.is_empty()))
    }

    /// Un fil l'a nommée, et la liste a été relue pour elle.
    pub fn sought(&self, id: &str) -> bool {
        self.sought.contains(id)
    }

    /// Les notes qui attendent une décision.
    pub fn waiting(&self) -> usize {
        let notes = self.view.iter().flat_map(|view| &view.scopes).flat_map(|scope| &scope.notes);
        notes.filter(|note| crate::settings::memory::waits(note)).count()
    }
}

impl AgentsStore {
    pub fn memory_offered(&self) -> bool {
        self.harness_offers(MEMORY_METHOD)
    }

    /// Lit toutes les notes (une fois, sauf `force`). Une demande arrivée pendant une lecture en
    /// relance une : ce qu'elle annonce peut être plus récent que la réponse attendue.
    pub fn load_memory(&mut self, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if !self.memory_offered() {
            return Task::ready(());
        }
        if self.memory.loading {
            self.memory.again |= force;
            return Task::ready(());
        }
        if !force && (self.memory.view.is_some() || self.memory.error.is_some()) {
            return Task::ready(());
        }
        self.memory.loading = true;
        self.changed(cx);
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(read) = this.update(cx, |_, cx| Self::client(cx).memory(MemoryQuery::default())) else { return };
                let result = read.await;
                let again = this.update(cx, |s, cx| {
                    if generation != s.rt.generation {
                        return false;
                    }
                    match result {
                        Ok(view) => {
                            s.memory.view = Some(view);
                            s.memory.error = None;
                        }
                        Err(e) => s.memory.error = Some(e),
                    }
                    let again = std::mem::take(&mut s.memory.again);
                    s.memory.loading = again;
                    s.changed(cx);
                    again
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
    }

    /// Un fil nomme la note `id` : la liste est relue une fois si elle ne la connaît pas encore.
    pub fn seek_memory_note(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.memory.note(id).is_none() && self.memory.sought.insert(id.to_string()) {
            self.load_memory(true, cx).detach();
        }
    }

    /// `false` si le Kernel a refusé, ou si une autre action tourne.
    fn act_on_memory<T: 'static>(
        &mut self,
        op: MemoryOp,
        call: impl FnOnce(HarnessClient) -> HarnessFuture<T>,
        done: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.memory.op.is_some() {
            return Task::ready(false);
        }
        self.memory.op = Some(op.clone());
        self.memory.action_error = None;
        self.memory.refused = None;
        self.memory.forgotten = None;
        self.changed(cx);
        let generation = self.rt.generation;
        let sent = call(Self::client(cx));
        cx.spawn(async move |this, cx| {
            let result = sent.await;
            let read = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return None;
                }
                let (ok, reread) = match result {
                    Ok(value) => {
                        done(s, value);
                        (true, true)
                    }
                    Err(e) => {
                        // Refusée parce que la note a changé : la suite se décide sur son texte actuel.
                        let reread = outdated(&e);
                        s.memory.action_error = Some(e);
                        s.memory.refused = match &op {
                            MemoryOp::Decide(id) | MemoryOp::Forget(id) => Some(id.clone()),
                            MemoryOp::Add | MemoryOp::Resume(_) => None,
                        };
                        (false, reread)
                    }
                };
                Some((ok, reread.then(|| s.load_memory(true, cx))))
            });
            let Ok(Some((ok, read))) = read else { return false };
            if let Some(read) = read {
                read.await;
            }
            let _ = this.update(cx, |s, cx| {
                if generation == s.rt.generation {
                    s.memory.op = None;
                    s.changed(cx);
                }
            });
            ok
        })
    }

    /// Garde une note écrite par l'utilisateur, pour tous ses projets ou pour celui de `folder`.
    pub fn add_memory_note(&mut self, scope: MemoryScopeName, folder: Option<String>, text: &str, cx: &mut Context<Self>) -> Task<bool> {
        let text = text.trim().to_string();
        if self.memory.op.is_some() || text.is_empty() {
            return Task::ready(false);
        }
        let same = self.memory.sent.as_ref().filter(|s| s.scope == scope && s.folder == folder && s.text == text);
        let key = same.map_or_else(|| format!("inser-{:032x}", rand::random::<u128>()), |s| s.key.clone());
        self.memory.sent = Some(Sent { scope, folder: folder.clone(), text: text.clone(), key: key.clone() });
        let call = MemoryAdd { key, scope, folder, text };
        self.act_on_memory(MemoryOp::Add, |client| client.add_memory(call), |s, _| s.memory.sent = None, cx)
    }

    /// La même décision, pour la note de ce projet : deux copies d'une note reprise ailleurs ont le même
    /// identifiant et la même version.
    pub fn decide_memory_note_in(
        &mut self,
        folder: Option<String>,
        id: &str,
        version: u64,
        decision: MemoryDecision,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let call = MemoryDecide { id: id.to_string(), version, decision, text, scope: None, folder };
        self.act_on_memory(MemoryOp::Decide(id.to_string()), |client| client.decide_memory(call), |_, _| (), cx)
    }

    /// L'accord ou le refus de l'utilisateur, sur la version qu'il a lue. `text` : sa rédaction.
    pub fn decide_memory_note(
        &mut self,
        id: &str,
        version: u64,
        decision: MemoryDecision,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        // Une copie reprise d'un autre chemin porte le même identifiant : nommer son projet.
        let folder = self.memory.note(id).filter(|(scope, _)| scope.present).and_then(|(scope, _)| scope.project.clone());
        self.decide_memory_note_in(folder, id, version, decision, text, cx)
    }

    /// Efface le texte de la note, puis dit quelles sessions ont pu le garder.
    pub fn forget_memory_note(&mut self, id: &str, cx: &mut Context<Self>) -> Task<bool> {
        let call = MemoryForget { ids: vec![id.to_string()] };
        self.act_on_memory(MemoryOp::Forget(id.to_string()), |client| client.forget_memory(call), |s, done| s.memory.forgotten = Some(done), cx)
    }

    /// Recopie les notes d'un projet déplacé vers son dossier actuel ; chacune se relit ensuite.
    pub fn resume_memory(&mut self, project: &str, folder: String, cx: &mut Context<Self>) -> Task<bool> {
        let call = MemoryResume { project: project.to_string(), folder };
        self.act_on_memory(MemoryOp::Resume(project.to_string()), |client| client.resume_memory(call), |_, _| (), cx)
    }

    /// Masque le refus et le dernier oubli.
    pub fn dismiss_memory(&mut self, cx: &mut Context<Self>) {
        self.memory.action_error = None;
        self.memory.refused = None;
        self.memory.forgotten = None;
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests;
