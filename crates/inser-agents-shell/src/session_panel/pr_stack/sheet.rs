//! US18 · T089 · ce qui se lit de la pile (logique pure, anglais puis français).
//!
//! Une seule entrée dans la fiche. Ouverte, la pile se pose dans une surface à trois bandes :
//! - l'en-tête : ce que montre l'étape, la PR, l'âge de la lecture, les outils ;
//! - le corps : les avis (une fois chacun), puis la chaîne de la branche de base à la dernière
//!   couche, les liens à corriger à part ; ou l'aperçu d'une opération (branches, diff avant et
//!   après, fichiers, limites) ;
//! - le pied : ce que fera l'action ou la suite attendue, puis une seule action.
//!
//! La cause d'un blocage se lit une fois, sur la couche qui la porte ; les couches suivantes
//! disent seulement qui elles attendent.

use inser_core::session_panel::pr_link::PrRef;

use super::*;

/// Le rôle accessible d'une ligne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackRole {
    Button,
    Label,
    Status,
    Heading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackTone {
    Plain,
    Quiet,
    /// À regarder : lien déduit ou incertain, issue à vérifier.
    Warn,
    /// Bloque : contrôles en échec, refus, limite d'un aperçu.
    Stop,
}

/// Où une ligne se pose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackSlot {
    /// L'unique ligne de la fiche.
    Entry,
    Title,
    Meta,
    Tool,
    Notice,
    /// La branche de base, en tête de chaîne.
    Trunk,
    Layer,
    AsideTitle,
    Aside,
    Note,
    /// Aperçu : les branches de l'opération.
    Move,
    Columns,
    Figure,
    Files,
    Limit,
    FootNote,
    Quiet,
    Primary,
}

/// Le lien d'une couche vers sa base, tel que le rail le dessine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkMark {
    /// La base est une branche longue du dépôt.
    Base,
    Confirmed,
    Deduced,
    Uncertain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateMark {
    Passing,
    Failing,
    Pending,
    Unknown,
    Merged,
    Closed,
}

/// Les cellules d'une couche : numéro, branche, base, lien, état, attente.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerCells {
    pub number: String,
    pub head: String,
    /// « sur stack/a ».
    pub base: String,
    pub link: LinkMark,
    pub link_text: Option<String>,
    pub state: StateMark,
    pub state_text: String,
    /// Ce que la couche attend, ou ce qu'il lui reste à faire.
    pub hold: Option<String>,
    /// « cette pull request », sur la couche active.
    pub active: Option<String>,
}

/// Une ligne de la pile, telle que rendue. `label` est le nom accessible complet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackLine {
    pub id: String,
    pub slot: StackSlot,
    pub role: StackRole,
    pub label: String,
    /// Le texte montré, s'il est plus court que le nom accessible.
    pub text: Option<String>,
    pub detail: Option<String>,
    /// Les cellules montrées (branches, chiffres, fichiers).
    pub values: Vec<String>,
    pub tone: StackTone,
    pub action: Option<StackUiAction>,
    pub layer: Option<LayerCells>,
}

impl StackLine {
    fn new(id: String, slot: StackSlot, role: StackRole, label: impl Into<String>) -> Self {
        Self {
            id,
            slot,
            role,
            label: label.into(),
            text: None,
            detail: None,
            values: Vec::new(),
            tone: StackTone::Plain,
            action: None,
            layer: None,
        }
    }

    fn tone(mut self, tone: StackTone) -> Self {
        self.tone = tone;
        self
    }

    fn shown(mut self, text: impl Into<String>, detail: Option<String>) -> Self {
        self.text = Some(text.into());
        self.detail = detail;
        self
    }

    fn values(mut self, values: Vec<String>) -> Self {
        self.values = values;
        self
    }

    fn act(mut self, action: Option<StackUiAction>) -> Self {
        self.action = action;
        self
    }

    /// Le texte montré.
    pub fn text(&self) -> &str {
        self.text.as_deref().unwrap_or(&self.label)
    }
}

// ---------- libellés ----------

fn number(pr: &PrRef) -> String {
    format!("#{}", pr.number)
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn age(now_ms: i64, at_ms: i64) -> String {
    let minutes = (now_ms - at_ms).max(0) / 60_000;
    if minutes < 1 { tr("just now", "à l’instant").into() } else { tr_format!("{minutes} min ago", "il y a {minutes} min") }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Des textes distincts, dans l'ordre : une même cause ne se lit qu'une fois.
fn distinct(blocks: &[StackBlock]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for text in blocks.iter().map(StackBlock::text) {
        if !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

fn state_of(layer: &Layer) -> (StateMark, String) {
    let obs = &layer.obs;
    match &obs.state {
        LayerState::Merged { .. } => (StateMark::Merged, tr("Merged", "Fusionnée").into()),
        LayerState::Closed => (StateMark::Closed, tr("Closed", "Fermée").into()),
        LayerState::Open => {
            let (mark, verdict) = match obs.verdict {
                Verdict::Passing => (StateMark::Passing, tr("checks pass", "contrôles réussis")),
                Verdict::Failing => (StateMark::Failing, tr("checks failing", "contrôles en échec")),
                Verdict::Pending => (StateMark::Pending, tr("checks running", "contrôles en cours")),
                Verdict::Unknown => (StateMark::Unknown, tr("checks unknown", "contrôles inconnus")),
            };
            (mark, if obs.draft { tr_format!("Draft, {verdict}", "Brouillon, {verdict}") } else { capital(verdict) })
        }
    }
}

fn link_of(link: &Link) -> (LinkMark, Option<String>) {
    match link {
        Link::Trunk | Link::External { .. } => (LinkMark::Base, None),
        Link::Parent { provenance: Provenance::Declared, .. } => (LinkMark::Confirmed, Some(tr("confirmed link", "lien confirmé").into())),
        Link::Parent { provenance: Provenance::Deduced, pr } => {
            (LinkMark::Deduced, Some(tr_format!("link deduced from {}", "lien déduit de {}", number(pr))))
        }
        _ => (LinkMark::Uncertain, Some(tr("uncertain link", "lien incertain").into())),
    }
}

/// Ce que la couche attend. Son propre état (contrôles, brouillon) se lit déjà dans sa
/// colonne d'état ; la cause d'un ancêtre n'est pas répétée, seul l'ancêtre est nommé.
fn hold_of(layer: &Layer) -> Option<String> {
    if !layer.obs.open() {
        return None;
    }
    let blocks = &layer.blocks;
    blocks
        .iter()
        .find(|b| matches!(b, StackBlock::ParentMerged { .. } | StackBlock::NeedsRevalidation { .. }))
        .map(StackBlock::text)
        .or_else(|| {
            blocks.iter().find_map(|b| match b {
                StackBlock::AncestorBlocked { ancestor, .. } => Some(tr_format!("Waits for {}", "Attend {}", number(ancestor))),
                _ => None,
            })
        })
        .or_else(|| {
            blocks.iter().find_map(|b| match b {
                StackBlock::ParentOpen { parent } => Some(tr_format!("Waits for {} to merge", "Attend la fusion de {}", number(parent))),
                _ => None,
            })
        })
}

/// Les cellules d'une couche de la chaîne.
pub fn layer_cells(layer: &Layer, active: &PrRef) -> LayerCells {
    let (link, link_text) = link_of(&layer.link);
    let (state, state_text) = state_of(layer);
    LayerCells {
        number: number(&layer.obs.pr),
        head: layer.obs.head_ref.clone(),
        base: tr_format!("on {}", "sur {}", layer.obs.base_ref),
        link,
        link_text,
        state,
        state_text,
        hold: hold_of(layer),
        active: layer.obs.pr.same(active).then(|| tr("this pull request", "cette pull request").into()),
    }
}

/// `#2 stack/b sur stack/a, lien confirmé, Contrôles réussis, Attend #1, cette pull request`.
pub fn layer_label(layer: &Layer, active: &PrRef) -> String {
    let c = layer_cells(layer, active);
    let mut parts = vec![format!("{} {} {}", c.number, c.head, c.base)];
    parts.extend(c.link_text);
    parts.push(c.state_text);
    parts.extend(c.hold);
    parts.extend(c.active);
    parts.join(", ")
}

fn layer_tone(layer: &Layer, cells: &LayerCells) -> StackTone {
    match cells.state {
        StateMark::Failing | StateMark::Closed => StackTone::Stop,
        StateMark::Merged => StackTone::Quiet,
        _ if matches!(cells.link, LinkMark::Deduced | LinkMark::Uncertain) && layer.obs.open() => StackTone::Warn,
        _ => StackTone::Plain,
    }
}

/// Pourquoi une relation est mise à part, sans le numéro de la couche.
fn uncertain_reason(layer: &Layer) -> String {
    let list = |prs: &[PrRef], sep: &str| prs.iter().map(number).collect::<Vec<_>>().join(sep);
    match &layer.link {
        Link::Ambiguous(prs) => tr_format!("several possible parents ({})", "plusieurs parents possibles ({})", list(prs, ", ")),
        Link::Cycle(prs) => tr_format!("loop {}", "boucle {}", list(prs, " → ")),
        Link::Parent { pr, provenance: Provenance::Deduced } => {
            tr_format!("parent {} deduced from the base revision only", "parent {} déduit de la seule révision de base", number(pr))
        }
        Link::Changed { was, now } => {
            let side = |p: &Option<PrRef>| p.as_ref().map(number).unwrap_or_else(|| tr("its base branch", "sa branche de base").into());
            tr_format!("parent changed from {} to {}", "parent passé de {} à {}", side(was), side(now))
        }
        _ => tr("related to an uncertain link", "liée à un lien incertain").into(),
    }
}

/// `#1 : boucle #1 → #2 → #3`.
pub fn uncertain_label(layer: &Layer) -> String {
    tr_format!("{}: {}", "{} : {}", number(&layer.obs.pr), uncertain_reason(layer))
}

/// Le nom accessible de l'étape, son texte court et ce qu'elle déclenche.
fn step_parts(step: &Step) -> (String, Option<String>, Option<StackUiAction>) {
    let preview = Some(StackUiAction::Preview);
    match step {
        Step::Retarget { pr, to_base_ref } => (
            tr_format!("Preview the base update of {} to {to_base_ref}", "Aperçu de la mise à jour de la base de {} vers {to_base_ref}", number(pr)),
            Some(tr_format!("Update the base of {}…", "Mettre à jour la base de {}…", number(pr))),
            preview,
        ),
        Step::Revalidate { pr } => (
            tr_format!("Preview the review of {} on its new base", "Aperçu de la relecture de {} sur sa nouvelle base", number(pr)),
            Some(tr_format!("Review {} on its new base…", "Relire {} sur sa nouvelle base…", number(pr))),
            preview,
        ),
        Step::CreateChild { head_ref, .. } => (
            tr_format!("Preview a child pull request from {head_ref}", "Aperçu d’une PR enfant depuis {head_ref}"),
            Some(tr_format!("Create a child PR from {head_ref}…", "Créer une PR enfant depuis {head_ref}…")),
            preview,
        ),
        Step::Squash { pr } => (
            tr_format!("Next: {} can be merged with “Merge on GitHub”", "Suite : {} peut être fusionnée avec « Fusionner sur GitHub »", number(pr)),
            None,
            None,
        ),
        Step::FixLink { pr } => {
            (tr_format!("Fix the link of {} on GitHub, then read again", "Corrige le lien de {} sur GitHub, puis relis", number(pr)), None, None)
        }
    }
}

/// L'entrée de la fiche : ce qu'est la pile, puis son état en un mot.
fn summary_parts(view: &StackView) -> (String, Option<String>, StackTone) {
    let Some(p) = &view.projection else { return (tr("Show the stack", "Afficher la pile").into(), None, StackTone::Quiet) };
    let count = match p.chain.len() {
        0 => tr("Stack", "Pile").into(),
        1 => tr("Stack: this pull request only", "Pile : cette pull request seule").into(),
        n => tr_format!("Stack of {n} pull requests", "Pile de {n} pull requests"),
    };
    let (status, tone) = if view.pending.is_some() {
        (tr("to verify", "à vérifier").into(), StackTone::Warn)
    } else if !p.isolated.is_empty() {
        (tr("link to fix", "lien à corriger").into(), StackTone::Warn)
    } else if let Some(blocked) = p.chain.iter().find(|l| l.obs.open() && !l.blocks.is_empty()) {
        (tr_format!("{} blocked", "{} bloquée", number(&blocked.obs.pr)), StackTone::Stop)
    } else {
        (tr("no blocker", "aucun blocage").into(), StackTone::Quiet)
    };
    (count, Some(status), tone)
}

/// Le nom accessible de l'entrée : `Pile de 3 pull requests, #1 bloquée`.
pub fn summary_label(view: &StackView) -> String {
    match summary_parts(view) {
        (count, Some(status), _) => format!("{count}, {status}"),
        (count, None, _) => count,
    }
}

// ---------- bandes ----------

type Id<'a> = &'a dyn Fn(&str) -> String;

/// Les avis en tête du corps : chacun une fois, le refus et ses causes sur une seule ligne.
fn notices(id: Id, view: &StackView, out: &mut Vec<StackLine>) {
    use StackSlot::Notice;
    if let Some(note) = &view.note {
        out.push(StackLine::new(id("note"), Notice, StackRole::Status, note.clone()).tone(StackTone::Warn));
    }
    if let Some(reason) = &view.pending {
        out.push(StackLine::new(id("pending"), Notice, StackRole::Status, reason.clone()).tone(StackTone::Warn));
    }
    let mut said: Vec<String> = Vec::new();
    match view.result.as_ref().filter(|_| view.preview.is_none()) {
        Some(OpResult::Done(receipt)) => {
            let pr = number(&receipt.layer);
            let label = match &receipt.kind {
                ReceiptKind::Retargeted { to, .. } => tr_format!("Done: {pr} now targets {to}", "Fait : {pr} cible maintenant {to}"),
                ReceiptKind::Revalidated(r) => tr_format!("{pr} reviewed on {}", "{pr} relue sur {}", r.base_ref),
                ReceiptKind::ChildCreated { child, .. } => {
                    tr_format!("Draft child pull request {} created", "PR enfant {} créée en brouillon", number(child))
                }
            };
            out.push(StackLine::new(id("result"), Notice, StackRole::Status, label));
        }
        Some(OpResult::Refused(blocks)) => {
            said = distinct(blocks);
            let why = said.join(" ");
            out.push(
                StackLine::new(id("result"), Notice, StackRole::Status, tr_format!("Not done: {why}", "Non fait : {why}"))
                    .shown(tr("Not done", "Non fait"), Some(why))
                    .tone(StackTone::Stop),
            );
        }
        Some(OpResult::NotApplied) => out.push(
            StackLine::new(id("result"), Notice, StackRole::Status, tr("Nothing was changed on GitHub", "Rien n’a été modifié sur GitHub"))
                .tone(StackTone::Quiet),
        ),
        Some(OpResult::ToVerify { .. }) | None => {}
    }
    for (i, text) in distinct(&view.failure).into_iter().filter(|text| !said.contains(text)).enumerate() {
        out.push(StackLine::new(id(&format!("failure-{i}")), Notice, StackRole::Status, text).tone(StackTone::Stop));
    }
    if view.stale {
        out.push(
            StackLine::new(
                id("stale"),
                Notice,
                StackRole::Status,
                tr("Refresh the linked pull request, then read the stack again.", "Actualise la pull request liée puis relis la pile."),
            )
            .tone(StackTone::Warn),
        );
    }
}

fn busy_line(id: Id) -> StackLine {
    StackLine::new(id("busy"), StackSlot::Meta, StackRole::Status, tr("Talking to GitHub…", "Échange avec GitHub…")).tone(StackTone::Quiet)
}

fn close_tool(id: Id) -> StackLine {
    StackLine::new(id("close"), StackSlot::Tool, StackRole::Button, tr("Close (Esc)", "Fermer (Échap)")).act(Some(StackUiAction::Close))
}

fn reread(id: Id, name: &str, slot: StackSlot, action: StackUiAction) -> StackLine {
    StackLine::new(id(name), slot, StackRole::Button, tr("Read the stack again", "Relire la pile")).act(Some(action))
}

/// La pile : la chaîne de haut en bas, les liens à corriger à part, puis l'unique étape.
fn chain_sheet(id: Id, view: &StackView, now_ms: i64, out: &mut Vec<StackLine>) {
    use StackSlot::*;
    out.push(StackLine::new(id("title"), Title, StackRole::Heading, tr("Pull request stack", "Pile de pull requests")));
    if let Some(p) = &view.projection {
        out.push(StackLine::new(id("pr"), Meta, StackRole::Label, p.scope.pr.label()));
    }
    if view.busy {
        out.push(busy_line(id));
    } else if let Some(p) = &view.projection {
        let read = tr_format!("Read {}", "Lue {}", age(now_ms, p.read_at_ms));
        out.push(if p.complete {
            StackLine::new(id("header"), Meta, StackRole::Status, read).tone(StackTone::Quiet)
        } else {
            StackLine::new(id("header"), Meta, StackRole::Status, tr_format!("{read}, partial reading", "{read}, lecture partielle")).tone(StackTone::Warn)
        });
    }
    // Une seule action « Relire » : au pied quand elle est la suite attendue, sinon en outil.
    let must_read = view.pending.is_some() || view.stale || view.projection.is_none();
    if !view.busy && !must_read {
        out.push(reread(id, "reread", Tool, StackUiAction::Reread));
    }
    out.push(close_tool(id));
    notices(id, view, out);
    if let Some(p) = &view.projection {
        if let Some(first) = p.chain.first() {
            let base = first.obs.base_ref.clone();
            out.push(StackLine::new(id("trunk"), Trunk, StackRole::Label, tr_format!("Base branch {base}", "Branche de base {base}")).shown(base, None));
        }
        for layer in &p.chain {
            let cells = layer_cells(layer, &p.scope.pr);
            let mut row = StackLine::new(id(&format!("layer-{}", layer.obs.pr.number)), Layer, StackRole::Label, layer_label(layer, &p.scope.pr))
                .tone(layer_tone(layer, &cells));
            row.layer = Some(cells);
            out.push(row);
        }
        if !p.isolated.is_empty() {
            let title = tr("Links to fix on GitHub", "Liens à corriger sur GitHub");
            let wait = tr("Operations wait until they are fixed.", "Les opérations attendent leur correction.");
            out.push(
                StackLine::new(id("uncertain"), AsideTitle, StackRole::Status, format!("{title}. {wait}"))
                    .shown(title, Some(wait.into()))
                    .tone(StackTone::Warn),
            );
            for layer in &p.isolated {
                out.push(
                    StackLine::new(id(&format!("uncertain-{}", layer.obs.pr.number)), Aside, StackRole::Label, uncertain_label(layer))
                        .shown(number(&layer.obs.pr), Some(uncertain_reason(layer)))
                        .values(vec![layer.obs.head_ref.clone()]),
                );
            }
        }
        if p.children.len() > 1 {
            let list: Vec<String> = p.children.iter().map(number).collect();
            out.push(
                StackLine::new(id("children"), Note, StackRole::Label, tr_format!("Child pull requests: {}", "PR enfants : {}", list.join(", ")))
                    .tone(StackTone::Quiet),
            );
        }
        for (i, note) in p.notes.iter().enumerate() {
            out.push(StackLine::new(id(&format!("read-note-{i}")), Note, StackRole::Label, note.clone()).tone(StackTone::Quiet));
        }
        if view.pending.is_none()
            && !view.stale
            && let Some(step) = next_step(p)
        {
            let (label, text, action) = step_parts(step);
            match action {
                Some(action) => {
                    let mut line = StackLine::new(id("step"), Primary, StackRole::Button, label).act((!view.busy).then_some(action));
                    line.text = text;
                    out.push(line);
                }
                None => out.push(StackLine::new(id("step"), FootNote, StackRole::Status, label)),
            }
            if let Step::FixLink { pr } = step
                && p.layer(pr).is_some_and(|l| matches!(l.link, Link::Changed { .. }))
                && !view.busy
            {
                out.push(
                    StackLine::new(
                        id("acknowledge"),
                        Quiet,
                        StackRole::Button,
                        tr_format!("Accept the new base of {}", "Accepter la nouvelle base de {}", number(pr)),
                    )
                    .act(Some(StackUiAction::Acknowledge)),
                );
            }
        }
        if view.receipts > 0 {
            let label = match view.receipts {
                1 => tr("1 earlier receipt kept", "1 reçu précédent gardé").into(),
                n => tr_format!("{n} earlier receipts kept", "{n} reçus précédents gardés"),
            };
            out.push(StackLine::new(id("receipts"), FootNote, StackRole::Label, label).tone(StackTone::Quiet));
        }
    }
    if !view.busy {
        if view.pending.is_some() {
            out.push(reread(id, "verify", Primary, StackUiAction::Verify));
        } else if must_read {
            out.push(reread(id, "reread", Primary, StackUiAction::Reread));
        }
    }
}

/// L'aperçu d'une opération, à la place de la liste : les branches, le diff avant et après,
/// les fichiers, les limites ; au pied, ce que fera la confirmation, une seule.
fn preview_sheet(id: Id, view: &StackView, preview: &OpPreview, out: &mut Vec<StackLine>) {
    use StackSlot::*;
    let pr = number(&preview.layer);
    let title = match &preview.kind {
        OpKind::Retarget { .. } => tr_format!("Update the base of {pr}", "Mettre à jour la base de {pr}"),
        OpKind::Revalidate => tr_format!("Review {pr} on its new base", "Relire {pr} sur sa nouvelle base"),
        OpKind::CreateChild { .. } => tr("Create a child pull request", "Créer une PR enfant").into(),
    };
    out.push(StackLine::new(id("title"), Title, StackRole::Heading, title));
    out.push(StackLine::new(id("pr"), Meta, StackRole::Label, preview.scope.pr.label()));
    let head = short(&preview.head_sha).to_string();
    out.push(StackLine::new(id("head"), Meta, StackRole::Label, tr_format!("Head {head}", "Tête {head}")).shown(head, None).tone(StackTone::Quiet));
    if view.busy {
        out.push(busy_line(id));
    }
    out.push(close_tool(id));
    notices(id, view, out);

    let (label, branches) = match &preview.kind {
        OpKind::Retarget { to_base_ref } => (
            tr_format!("Base update of {pr}: {} → {to_base_ref}", "Mise à jour de la base de {pr} : {} → {to_base_ref}", preview.base_ref_before),
            vec![tr("Base", "Base").into(), preview.base_ref_before.clone(), tr("becomes", "devient").into(), to_base_ref.clone()],
        ),
        OpKind::Revalidate => (
            tr_format!("Review of {pr} on {}", "Relecture de {pr} sur {}", preview.base_ref_after),
            vec![tr("New base", "Nouvelle base").into(), preview.base_ref_after.clone()],
        ),
        OpKind::CreateChild { head_ref, .. } => (
            tr_format!("Draft child pull request: {} ← {head_ref}", "PR enfant en brouillon : {} ← {head_ref}", preview.base_ref_after),
            vec![tr("From", "Depuis").into(), head_ref.clone(), tr("onto", "sur").into(), preview.base_ref_after.clone()],
        ),
    };
    out.push(StackLine::new(id("preview-title"), Move, StackRole::Label, label).values(branches));

    // Une PR enfant n'a pas d'avant : son diff se lit seul.
    let compared = !matches!(preview.kind, OpKind::CreateChild { .. });
    if compared {
        let (before, after) = (tr("Before", "Avant"), tr("After", "Après"));
        out.push(
            StackLine::new(id("preview-columns"), Columns, StackRole::Label, tr("Diff before and after", "Diff avant et après"))
                .values(vec![before.into(), after.into()])
                .tone(StackTone::Quiet),
        );
    }
    let figure = |name: &str, what: &str, before: usize, after: usize| {
        let (label, values) = if compared {
            (tr_format!("{what}: {before} before, {after} after", "{what} : {before} avant, {after} après"), vec![before.to_string(), after.to_string()])
        } else {
            (tr_format!("{what}: {after}", "{what} : {after}"), vec![after.to_string()])
        };
        StackLine::new(id(name), Figure, StackRole::Label, label).shown(what, None).values(values)
    };
    let (before, after) = (&preview.before, &preview.after);
    out.push(figure("preview-commits", tr("Commits in the diff", "Commits dans le diff"), before.ahead_by as usize, after.ahead_by as usize));
    out.push(figure("preview-files", tr("Files in the diff", "Fichiers dans le diff"), before.files.len(), after.files.len()));
    out.push(figure("preview-behind", tr("Commits behind the base", "Commits de retard sur la base"), before.behind_by as usize, after.behind_by as usize));

    let files = |name: &str, what: &str, files: &[String]| {
        let shown: Vec<String> = files.iter().take(5).cloned().collect();
        let more = files.len().saturating_sub(shown.len());
        let list = if more > 0 { format!("{} (+{more})", shown.join(", ")) } else { shown.join(", ") };
        StackLine::new(id(name), Files, StackRole::Label, tr_format!("{what}: {list}", "{what} : {list}"))
            .shown(what, (more > 0).then(|| format!("+{more}")))
            .values(shown)
    };
    if !preview.added_files.is_empty() {
        out.push(files("preview-added", tr("Brought into the diff", "Ajouté au diff"), &preview.added_files));
    }
    if !preview.removed_files.is_empty() {
        out.push(files("preview-removed", tr("No longer in the diff", "Retiré du diff"), &preview.removed_files));
    }
    let mut limits: Vec<(String, Option<String>)> = Vec::new();
    for block in &preview.blocks {
        let text = block.text();
        if limits.iter().any(|(known, _)| *known == text) {
            continue;
        }
        let commits = matches!(block, StackBlock::RewriteRequired { .. } if !preview.reintroduced.is_empty())
            .then(|| preview.reintroduced.iter().take(5).map(|sha| short(sha)).collect::<Vec<_>>().join(", "));
        limits.push((text, commits));
    }
    for (i, (text, commits)) in limits.into_iter().enumerate() {
        let mut line = StackLine::new(id(&format!("preview-block-{i}")), Limit, StackRole::Status, text).tone(StackTone::Stop);
        line.detail = commits;
        out.push(line);
    }

    if preview.confirmable() {
        let effect = match &preview.kind {
            OpKind::Retarget { .. } => tr_format!(
                "Only the base of {pr} changes on GitHub. No branch is rewritten.",
                "Seule la base de {pr} change sur GitHub. Aucune branche n’est réécrite."
            ),
            OpKind::Revalidate => tr("Nothing changes on GitHub. Inser records your review.", "Rien ne change sur GitHub. Inser enregistre ta relecture.").into(),
            OpKind::CreateChild { .. } => tr("Opens a draft on GitHub. No branch is changed.", "Ouvre un brouillon sur GitHub. Aucune branche n’est modifiée.").into(),
        };
        out.push(StackLine::new(id("preview-effect"), FootNote, StackRole::Label, effect).tone(StackTone::Quiet));
        out.push(StackLine::new(id("cancel"), Quiet, StackRole::Button, tr("Cancel", "Annuler")).act((!view.busy).then_some(StackUiAction::Cancel)));
        let (label, text) = match &preview.kind {
            OpKind::Retarget { to_base_ref } => (
                tr_format!("Confirm: {pr} targets {to_base_ref}", "Confirmer : {pr} cible {to_base_ref}"),
                tr("Update the base", "Mettre à jour la base"),
            ),
            OpKind::Revalidate => (tr_format!("Confirm the review of {pr}", "Confirmer la relecture de {pr}"), tr("Confirm the review", "Confirmer la relecture")),
            OpKind::CreateChild { .. } => {
                (tr("Create the draft child pull request", "Créer la PR enfant en brouillon").into(), tr("Create the draft", "Créer le brouillon"))
            }
        };
        let ready = !view.busy && !view.stale && view.pending.is_none();
        out.push(StackLine::new(id("confirm"), Primary, StackRole::Button, label).shown(text, None).act(ready.then_some(StackUiAction::Confirm)));
    } else {
        out.push(
            StackLine::new(
                id("preview-effect"),
                FootNote,
                StackRole::Status,
                tr("Nothing is sent while a limit remains.", "Rien n’est envoyé tant qu’une limite reste."),
            )
            .tone(StackTone::Quiet),
        );
        out.push(
            StackLine::new(id("cancel"), Quiet, StackRole::Button, tr("Back to the stack", "Retour à la pile"))
                .act((!view.busy).then_some(StackUiAction::Cancel)),
        );
    }
}

/// Les lignes de la pile : l'entrée de la fiche, puis, ouverte, celles de sa surface.
pub fn stack_lines(index: usize, view: &StackView, now_ms: i64) -> Vec<StackLine> {
    let id = move |suffix: &str| format!("agents-sp-stack-{index}-{suffix}");
    let (text, status, tone) = summary_parts(view);
    // Surface ouverte, l'entrée reste à sa place, inerte.
    let mut out = vec![
        StackLine::new(id("open"), StackSlot::Entry, StackRole::Button, summary_label(view))
            .shown(text, status)
            .tone(tone)
            .act((!view.open).then_some(StackUiAction::Open)),
    ];
    if view.open {
        match &view.preview {
            Some(preview) => preview_sheet(&id, view, preview, &mut out),
            None => chain_sheet(&id, view, now_ms, &mut out),
        }
    }
    out
}
