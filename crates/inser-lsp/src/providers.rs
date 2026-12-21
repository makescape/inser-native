//! Fournisseurs LSP de l'éditeur de code (lsp/extensions.ts) : complétion, survol,
//! définition (Ctrl+clic), actions de code. Chaque éditeur d'un langage pris en charge
//! les reçoit ; ils interrogent le serveur du document par `LspStore`.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Result, anyhow};
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Rope, RopeExt,
};
use gpui_kit::{App, Entity, SharedString, Task, WeakEntity, Window};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::actions::OpenFile;
use inser_ui::workspace::FileKey;
use lsp_types::{
    CodeAction, CompletionContext, CompletionItem, CompletionItemTag, CompletionResponse, CompletionTextEdit,
    Documentation, Hover, HoverContents, InsertTextFormat, LocationLink, MarkupContent, MarkupKind,
    ShowDocumentParams, TextEdit, Uri,
};
use serde_json::{Value, json};

use crate::client::locations;
use crate::markdown::{Block, Span, content_blocks, to_markdown};
use crate::paths::{same_file, uri_to_path};
use crate::session::Located;
use crate::store::{EditOrigin, LspStore, Proposed, ProposedList};
use crate::text::{
    editor_position, lsp_range_to_editor, snippet_to_template, template_with_tabstop, to_offset, to_position,
    to_range,
};

const PROVIDER_ID: &str = "inser-lsp";
/// Documentation demandée d'avance (`completionItem/resolve`) pour les premières
/// propositions, dans la limite de `RESOLVE_BUDGET` : le menu de l'éditeur n'a pas de
/// point d'appel pour la demander à la sélection.
const RESOLVE_FIRST: usize = 8;
const RESOLVE_BUDGET: Duration = Duration::from_millis(150);
/// URI des liens de définition qui ne mènent pas à un fichier (Ctrl+clic) : plusieurs
/// définitions (liste « Définitions ») ou aucune (« Aucune définition trouvée »).
const MANY_DEFINITIONS: &str = "inser-lsp://definitions";
const NO_DEFINITION: &str = "inser-lsp://none";

/// Fournisseur d'un éditeur ouvert sur `file`.
struct Provider {
    store: WeakEntity<LspStore>,
    file: FileKey,
    /// Complétions proposées en dernier, lues par `LspStore` à leur insertion.
    proposed: ProposedList,
    /// Définitions multiples du dernier Ctrl+survol, montrées au clic.
    definitions: Rc<RefCell<Vec<Located>>>,
    /// État des documents (`LspStore::edit_origin`) au moment de la requête des actions
    /// de code affichées en dernier : une action choisie après une frappe est périmée.
    actions_origin: Rc<RefCell<Option<EditOrigin>>>,
}

/// Branche les fournisseurs sur l'éditeur ; rend la liste des complétions proposées.
pub(crate) fn install(
    editor: &Entity<EditorState>,
    file: &FileKey,
    store: WeakEntity<LspStore>,
    cx: &mut App,
) -> ProposedList {
    let proposed = ProposedList::default();
    let definitions = Rc::new(RefCell::new(Vec::new()));
    let provider = Rc::new(Provider {
        store: store.clone(),
        file: file.clone(),
        proposed: proposed.clone(),
        definitions: definitions.clone(),
        actions_origin: Rc::default(),
    });
    let show = show_document(store, file.clone(), definitions);
    editor.update(cx, |state, cx| {
        let lsp = state.lsp_mut();
        lsp.completion_provider = Some(provider.clone());
        lsp.hover_provider = Some(provider.clone());
        lsp.definition_provider = Some(provider.clone());
        lsp.code_action_providers.retain(|p| p.id().as_ref() != PROVIDER_ID);
        lsp.code_action_providers.push(provider);
        lsp.show_document = Some(show);
        cx.notify();
    });
    proposed
}

/// Définition dans un autre fichier : ouverte par le propriétaire de l'éditeur
/// (`OpenFile`). Dans le même fichier, l'éditeur déplace lui-même le curseur.
fn show_document(
    store: WeakEntity<LspStore>,
    file: FileKey,
    definitions: Rc<RefCell<Vec<Located>>>,
) -> gpui_kit::component::input::ShowDocumentHandler {
    Rc::new(move |params: &ShowDocumentParams, window: &mut Window, cx: &mut App| {
        let Some(store) = store.upgrade() else { return false };
        match params.uri.as_str() {
            MANY_DEFINITIONS => {
                let found = definitions.borrow().clone();
                // L'éditeur est en cours de mise à jour : les aperçus le liront après.
                cx.defer(move |cx| crate::session::show_locations(&store, tr("Definitions", "Définitions").into(), found, cx));
                return true;
            }
            NO_DEFINITION => {
                store.update(cx, |s, cx| s.flash(tr("No definition found", "Aucune définition trouvée"), cx));
                return true;
            }
            _ => {}
        }
        let Some(path) = uri_to_path(params.uri.as_str()) else { return false };
        let target = FileKey { machine: file.machine.clone(), path };
        if same_file(&target, &file) {
            return false;
        }
        let target = store.read(cx).open_key_for(target);
        let start = params.selection.map(|s| s.start).unwrap_or_default();
        window.dispatch_action(
            Box::new(OpenFile::at(target, Some(start.line + 1), Some(start.character + 1))),
            cx,
        );
        true
    })
}

impl Provider {
    /// Connexion prête et URI du document, modifications en attente envoyées.
    fn context(&self, cx: &mut App) -> Option<(Rc<crate::client::Conn>, String)> {
        self.store.upgrade()?.update(cx, |store, _| store.context(&self.file))
    }
}

/// Début du mot (`[\w$]`) qui finit à `offset`.
fn word_start(rope: &Rope, offset: usize) -> usize {
    let offset = offset.min(rope.len());
    let line_start = rope.line_start_offset(rope.offset_to_point(offset).row);
    let before = rope.slice(line_start..offset).to_string();
    let tail: usize = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .map(char::len_utf8)
        .sum();
    offset - tail
}

/// Documentation LSP (texte, `MarkupContent`) en Markdown sûr pour le menu de l'éditeur.
fn documentation_of(doc: &Value) -> Option<Documentation> {
    let markdown = to_markdown(&content_blocks(doc));
    if markdown.trim().is_empty() {
        return None;
    }
    Some(Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value: markdown }))
}

/// Réponse de complétion (liste ou `CompletionList`) en éléments pour le menu de
/// l'éditeur : triés comme le serveur l'entend, plages en positions de l'éditeur,
/// snippets réduits à leur texte (l'éditeur n'a pas de mode snippet : le curseur ira sur
/// le premier champ), dépréciés barrés. Chacun avec ce qu'il faut pour reconnaître son
/// insertion (`Proposed`).
pub(crate) fn completion_items(rope: &Rope, offset: usize, result: &Value) -> Vec<(CompletionItem, Proposed)> {
    let items = match result {
        Value::Array(items) => items.as_slice(),
        Value::Object(_) => result["items"].as_array().map_or(&[][..], Vec::as_slice),
        _ => &[],
    };
    let mut parsed: Vec<(usize, CompletionItem, &Value)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| serde_json::from_value::<CompletionItem>(v.clone()).ok().map(|item| (i, item, v)))
        .collect();
    let sort_key = |item: &CompletionItem| item.sort_text.clone().unwrap_or_else(|| item.label.clone());
    parsed.sort_by(|a, b| sort_key(&a.1).cmp(&sort_key(&b.1)).then(a.0.cmp(&b.0)));
    let start = word_start(rope, offset);
    parsed
        .into_iter()
        .map(|(_, mut item, raw)| {
            let snippet = item.insert_text_format == Some(InsertTextFormat::SNIPPET);
            let text = |t: String| if snippet { template_with_tabstop(&snippet_to_template(&t)) } else { (t, None) };
            let (range, (new_text, field), from) = match item.text_edit.take() {
                Some(CompletionTextEdit::Edit(e)) => {
                    (lsp_range_to_editor(rope, e.range), text(e.new_text), to_offset(rope, e.range.start))
                }
                Some(CompletionTextEdit::InsertAndReplace(e)) => {
                    (lsp_range_to_editor(rope, e.replace), text(e.new_text), to_offset(rope, e.replace.start))
                }
                None => (
                    lsp_types::Range::new(editor_position(rope, start), editor_position(rope, offset)),
                    text(item.insert_text.clone().unwrap_or_else(|| item.label.clone())),
                    start,
                ),
            };
            item.text_edit = Some(CompletionTextEdit::Edit(TextEdit { range, new_text: new_text.clone() }));
            item.insert_text = None;
            item.insert_text_format = Some(InsertTextFormat::PLAIN_TEXT);
            // Détail court seulement, comme l'original (ou celui de `labelDetails`).
            if let Some(detail) = item.label_details.as_ref().and_then(|d| d.detail.clone()) {
                item.detail = Some(detail);
            }
            if item.detail.as_ref().is_some_and(|d| d.chars().count() >= 60) {
                item.detail = None;
            }
            if item.tags.as_ref().is_some_and(|t| t.contains(&CompletionItemTag::DEPRECATED)) {
                item.deprecated = Some(true);
            }
            item.documentation = raw.get("documentation").and_then(documentation_of);
            let proposed = Proposed {
                start: from,
                text: new_text,
                field,
                item: raw.clone(),
                additional: item.additional_text_edits.clone(),
            };
            (item, proposed)
        })
        .collect()
}

/// Élément résolu (`completionItem/resolve`) : documentation, à défaut le détail en code
/// (`info` de lsp/extensions.ts), et éditions annexes.
fn apply_resolved(item: &mut CompletionItem, proposed: &mut Proposed, resolved: &Value) {
    if item.documentation.is_none() {
        item.documentation = resolved.get("documentation").and_then(documentation_of).or_else(|| {
            let detail = resolved["detail"].as_str().filter(|d| !d.trim().is_empty())?;
            documentation_of(&json!({ "kind": "markdown", "value": format!("```\n{detail}\n```") }))
        });
    }
    if proposed.additional.is_none()
        && let Ok(edits) = serde_json::from_value::<Vec<TextEdit>>(resolved["additionalTextEdits"].clone())
    {
        proposed.additional = Some(edits);
    }
}

/// Aide à la signature (`SignatureHelp`) en Markdown : libellé, paramètre actif en gras,
/// puis sa documentation (ou celle de la signature). `None` sans signature.
pub fn signature_markdown(help: &Value) -> Option<String> {
    let signatures = help["signatures"].as_array().filter(|s| !s.is_empty())?;
    let index = help["activeSignature"].as_u64().unwrap_or(0) as usize;
    let signature = signatures.get(index).unwrap_or(&signatures[0]);
    let label = signature["label"].as_str()?;
    let active = signature["activeParameter"].as_u64().or_else(|| help["activeParameter"].as_u64()).unwrap_or(0) as usize;
    let param = signature["parameters"].as_array().and_then(|p| p.get(active));
    let range = param.and_then(|p| match &p["label"] {
        Value::String(name) => label.find(name.as_str()).map(|at| at..at + name.len()),
        Value::Array(bounds) => {
            // Bornes en unités UTF-16 du libellé.
            let units = |n: u64| {
                let mut count = 0u64;
                for (byte, ch) in label.char_indices() {
                    if count >= n {
                        return byte;
                    }
                    count += ch.len_utf16() as u64;
                }
                label.len()
            };
            let (from, to) = (bounds.first()?.as_u64()?, bounds.get(1)?.as_u64()?);
            Some(units(from)..units(to).max(units(from)))
        }
        _ => None,
    });
    let mut spans = Vec::new();
    match range {
        Some(r) => {
            let (before, hit, after) = (&label[..r.start], &label[r.clone()], &label[r.end..]);
            if !before.is_empty() {
                spans.push(Span::Code(before.to_string()));
            }
            spans.push(Span::Strong(hit.to_string()));
            if !after.is_empty() {
                spans.push(Span::Code(after.to_string()));
            }
        }
        None => spans.push(Span::Code(label.to_string())),
    }
    let mut blocks = vec![Block::Paragraph(spans)];
    let docs = param
        .map(|p| &p["documentation"])
        .filter(|d| !d.is_null())
        .unwrap_or(&signature["documentation"]);
    blocks.extend(content_blocks(docs));
    Some(to_markdown(&blocks))
}

/// Réponse de survol en Markdown sûr, plage en positions de l'éditeur.
pub fn hover_of(rope: &Rope, result: &Value) -> Option<Hover> {
    if result.is_null() {
        return None;
    }
    let markdown = to_markdown(&content_blocks(&result["contents"]));
    if markdown.trim().is_empty() {
        return None;
    }
    let range = serde_json::from_value::<lsp_types::Range>(result["range"].clone()).ok();
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value: markdown }),
        range: range.map(|r| lsp_range_to_editor(rope, r)),
    })
}

impl CompletionProvider for Provider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let empty = || Task::ready(Ok(CompletionResponse::Array(vec![])));
        let Some((conn, uri)) = self.context(cx) else { return empty() };
        if !conn.can("completionProvider") {
            return empty();
        }
        // Caractère de déclenchement (`.`, `::`…) juste avant le curseur, hors d'un mot.
        let before = rope_char_before(text, offset);
        let triggers = conn.cap(&["completionProvider", "triggerCharacters"]);
        let triggered = before.as_ref().is_some_and(|c| triggers.as_array().is_some_and(|t| t.iter().any(|x| x == c)));
        let in_word = word_start(text, offset) < offset;
        let context = if triggered && !in_word {
            json!({ "triggerKind": 2, "triggerCharacter": before })
        } else {
            json!({ "triggerKind": 1 })
        };
        let request = conn.request(
            "textDocument/completion",
            json!({ "textDocument": { "uri": uri }, "position": to_position(text, offset), "context": context }),
            cx,
        );
        let rope = text.clone();
        let proposed = self.proposed.clone();
        let resolvable = conn.cap(&["completionProvider", "resolveProvider"]).as_bool() == Some(true);
        cx.spawn(async move |cx| {
            let mut items = request.await.map(|v| completion_items(&rope, offset, &v)).unwrap_or_default();
            if resolvable {
                // Documentation et éditions annexes des premières propositions, d'avance.
                let wanted: Vec<usize> = (0..items.len().min(RESOLVE_FIRST))
                    .filter(|&i| items[i].0.documentation.is_none() || items[i].1.additional.is_none())
                    .collect();
                let requests: Vec<_> = cx.update(|cx| {
                    wanted.iter().map(|&i| conn.request("completionItem/resolve", items[i].1.item.clone(), cx)).collect()
                });
                let all = futures::future::join_all(requests);
                let timer = cx.background_executor().timer(RESOLVE_BUDGET);
                futures::pin_mut!(all);
                futures::pin_mut!(timer);
                if let futures::future::Either::Left((answers, _)) = futures::future::select(all, timer).await {
                    for (i, answer) in wanted.into_iter().zip(answers) {
                        if let Ok(resolved) = answer {
                            let (item, p) = &mut items[i];
                            apply_resolved(item, p, &resolved);
                        }
                    }
                }
            }
            let (items, list): (Vec<CompletionItem>, Vec<Proposed>) = items.into_iter().unzip();
            *proposed.borrow_mut() = list;
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, cx: &mut App) -> bool {
        let Some(c) = new_text.chars().last() else { return false };
        if c.is_alphanumeric() || c == '_' || c == '$' {
            return true;
        }
        let Some(store) = self.store.upgrade() else { return false };
        let Some(conn) = store.read(cx).synced_conn(&self.file) else { return false };
        let triggers = conn.cap(&["completionProvider", "triggerCharacters"]);
        triggers.as_array().is_some_and(|t| t.iter().any(|x| x.as_str() == Some(&c.to_string())))
    }
}

fn rope_char_before(rope: &Rope, offset: usize) -> Option<String> {
    let offset = offset.min(rope.len());
    let start = rope.line_start_offset(rope.offset_to_point(offset).row);
    rope.slice(start..offset).to_string().chars().last().map(String::from)
}

impl HoverProvider for Provider {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let Some((conn, uri)) = self.context(cx) else { return Task::ready(Ok(None)) };
        if !conn.can("hoverProvider") {
            return Task::ready(Ok(None));
        }
        let request = conn.request(
            "textDocument/hover",
            json!({ "textDocument": { "uri": uri }, "position": to_position(text, offset) }),
            cx,
        );
        let rope = text.clone();
        cx.spawn(async move |_| Ok(request.await.ok().and_then(|v| hover_of(&rope, &v))))
    }
}

impl DefinitionProvider for Provider {
    fn definitions(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Vec<LocationLink>>> {
        let Some((conn, uri)) = self.context(cx) else { return Task::ready(Ok(vec![])) };
        if !conn.can("definitionProvider") {
            return Task::ready(Ok(vec![]));
        }
        let request = conn.request(
            "textDocument/definition",
            json!({ "textDocument": { "uri": uri }, "position": to_position(text, offset) }),
            cx,
        );
        let rope = text.clone();
        let file = self.file.clone();
        let machine = conn.machine.clone();
        let (store, definitions) = (self.store.clone(), self.definitions.clone());
        cx.spawn(async move |cx| {
            let origin = rope
                .word_range(offset)
                .map(|r| lsp_types::Range::new(editor_position(&rope, r.start), editor_position(&rope, r.end)));
            // Lien vers une adresse interne : le clic est traité par `show_document`.
            let special = |uri: &str| -> Vec<LocationLink> {
                let (Some(origin), Ok(target_uri)) = (origin, Uri::from_str(uri)) else { return vec![] };
                vec![LocationLink {
                    origin_selection_range: Some(origin),
                    target_uri,
                    target_range: origin,
                    target_selection_range: origin,
                }]
            };
            let Ok(result) = request.await else { return Ok(vec![]) };
            let found = locations(&result);
            if found.len() > 1 {
                // Plusieurs définitions : la liste « Définitions » (onglet Références).
                let list = cx.update(|cx| {
                    store.upgrade().map(|s| crate::session::located(s.read(cx), &machine, &result)).unwrap_or_default()
                });
                *definitions.borrow_mut() = list;
                return Ok(special(MANY_DEFINITIONS));
            }
            if found.is_empty() {
                return Ok(special(NO_DEFINITION));
            }
            Ok(found
                .into_iter()
                .filter_map(|loc| {
                    let path = uri_to_path(&loc.uri)?;
                    // Même fichier : positions de l'éditeur ; ailleurs, positions LSP pour `OpenFile`.
                    let here = same_file(&FileKey { machine: machine.clone(), path }, &file);
                    let range = if here { lsp_range_to_editor(&rope, loc.range) } else { loc.range };
                    Some(LocationLink {
                        origin_selection_range: origin,
                        target_uri: Uri::from_str(&loc.uri).ok()?,
                        target_range: range,
                        target_selection_range: range,
                    })
                })
                .collect())
        })
    }
}

/// Actions de code de la réponse : `CodeAction` ou `Command` nue, sans les désactivées.
pub fn code_actions_of(result: &Value) -> Vec<CodeAction> {
    let Some(items) = result.as_array() else { return vec![] };
    items
        .iter()
        .filter_map(|item| {
            if item["command"].is_string() {
                let command: lsp_types::Command = serde_json::from_value(item.clone()).ok()?;
                return Some(CodeAction { title: command.title.clone(), command: Some(command), ..Default::default() });
            }
            let action: CodeAction = serde_json::from_value(item.clone()).ok()?;
            action.disabled.is_none().then_some(action)
        })
        .collect()
}

/// Contrôle d'une action de code choisie, avant sa commande éventuelle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Appliquer son édition (précontrôlée) ; en cas d'échec, la commande ne part pas.
    Edit,
    /// Commande seule : vérifier d'abord que le document n'a pas changé depuis la
    /// proposition.
    CheckOrigin,
    Nothing,
}

fn step_after_edit(action: &CodeAction) -> Step {
    match (&action.edit, &action.command) {
        (Some(_), _) => Step::Edit,
        (None, Some(_)) => Step::CheckOrigin,
        (None, None) => Step::Nothing,
    }
}

fn stale_action() -> String {
    tr(
        "Action canceled: the source file changed or is out of sync. Nothing was changed",
        "Action annulée : le fichier d'origine a changé ou n'est plus synchronisé. Rien n'a été modifié",
    )
    .into()
}

fn action_failed(reason: &str) -> String {
    tr_format!("Action failed: {reason}", "Action impossible : {reason}")
}

impl CodeActionProvider for Provider {
    fn id(&self) -> SharedString {
        PROVIDER_ID.into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeAction>>> {
        let Some((conn, uri)) = self.context(cx) else { return Task::ready(Ok(vec![])) };
        if !conn.can("codeActionProvider") {
            return Task::ready(Ok(vec![]));
        }
        let text = state.read(cx).text().clone();
        let diagnostics = self.store.upgrade().map(|s| s.read(cx).diagnostics_in(&self.file, &range)).unwrap_or_default();
        let origin = self.store.upgrade().map(|s| s.read(cx).edit_origin(&self.file));
        let shown = self.actions_origin.clone();
        let request = conn.request(
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": uri },
                "range": to_range(&text, range.start, range.end),
                "context": { "diagnostics": diagnostics, "triggerKind": 1 },
            }),
            cx,
        );
        cx.spawn(async move |_| {
            let actions = request.await.map(|v| code_actions_of(&v)).unwrap_or_default();
            // Les actions affichées sont celles de cette réponse : leur état de référence aussi.
            *shown.borrow_mut() = origin;
            Ok(actions)
        })
    }

    fn perform_code_action(
        &self,
        _state: Entity<EditorState>,
        action: CodeAction,
        _push_to_history: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let store = self.store.clone();
        let file = self.file.clone();
        let origin = self.actions_origin.borrow().clone();
        // Appelé pendant une mise à jour de l'éditeur : tout se fait plus tard.
        cx.spawn(async move |cx| {
            let (conn, _) = store
                .update(cx, |s, _| s.context(&file))?
                .ok_or_else(|| anyhow!(tr("no language server ready", "aucun serveur de langage prêt")))?;
            let token = conn.token();
            let Some(origin) = origin else {
                store.update(cx, |s, cx| s.flash(stale_action(), cx))?;
                return Ok(());
            };
            let mut action = action;
            let resolvable = conn.cap(&["codeActionProvider", "resolveProvider"]).as_bool() == Some(true);
            if action.edit.is_none() && action.command.is_none() && resolvable {
                if !store.update(cx, |s, cx| s.origin_current(&origin, &conn, cx))? {
                    store.update(cx, |s, cx| s.flash(stale_action(), cx))?;
                    return Ok(());
                }
                let request = cx.update(|cx| conn.request("codeAction/resolve", serde_json::to_value(&action).unwrap_or_default(), cx));
                if let Ok(resolved) = request.await
                    && let Ok(resolved) = serde_json::from_value::<CodeAction>(resolved) {
                        action = resolved;
                    }
            }
            // L'action vaut pour l'état des documents où elle a été proposée.
            let mut deferred_origin = None;
            match step_after_edit(&action) {
                Step::Edit => {
                    let edit = serde_json::to_value(&action.edit)?;
                    let apply = store.update(cx, |s, cx| s.apply_workspace_edit(edit, &conn, Some(&origin), cx))?;
                    // Les éditions en mémoire viennent de modifier l'origine elles-mêmes,
                    // dans ce tour. Seule l'écriture sur disque laisse la main à l'utilisateur.
                    if !apply.is_ready() {
                        deferred_origin = Some(origin);
                    }
                    if let Err(reason) = apply.await {
                        // L'édition prépare la commande : sans elle, rien ne s'exécute.
                        store.update(cx, |s, cx| s.flash(action_failed(&reason), cx))?;
                        return Ok(());
                    }
                }
                Step::CheckOrigin => {
                    if !store.update(cx, |s, cx| s.origin_current(&origin, &conn, cx))? {
                        store.update(cx, |s, cx| s.flash(stale_action(), cx))?;
                        return Ok(());
                    }
                }
                Step::Nothing => {}
            }
            if let Some(command) = action.command {
                let params = json!({ "command": command.command, "arguments": command.arguments });
                let Some(request) = store.update(cx, |s, cx| s.action_command(&conn, token, deferred_origin.as_ref(), params, cx))? else {
                    return Ok(());
                };
                if let Err(e) = request.await {
                    let name = conn.name.clone();
                    store.update(cx, |s, cx| s.flash(tr_format!("{name}: {e}", "{name} : {e}"), cx))?;
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_triees_plages_de_l_editeur_snippets_aplatis() {
        // `😀` : deux unités UTF-16, un caractère pour l'éditeur.
        let rope = Rope::from("😀 fo");
        let offset = rope.len();
        let result = json!({ "isIncomplete": false, "items": [
            { "label": "format!", "sortText": "b", "insertTextFormat": 2,
              "textEdit": { "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 5 } },
                            "newText": "format!(\"${1}\")" } },
            { "label": "fold", "sortText": "a" },
        ]});
        let items = completion_items(&rope, offset, &result);
        assert_eq!(items.iter().map(|i| i.0.label.as_str()).collect::<Vec<_>>(), vec!["fold", "format!"]);
        // Snippet : curseur entre les guillemets, remplacement depuis l'octet 5 (après `😀 `).
        assert_eq!((items[1].1.start, items[1].1.field.clone()), (5, Some(9..9)));
        assert_eq!(items[0].1.start, 5);
        let items: Vec<CompletionItem> = items.into_iter().map(|(i, _)| i).collect();
        let Some(CompletionTextEdit::Edit(first)) = &items[0].text_edit else { panic!() };
        // Pas d'édition : le mot tapé est remplacé.
        assert_eq!(first.range, lsp_types::Range::new(lsp_types::Position::new(0, 2), lsp_types::Position::new(0, 4)));
        assert_eq!(first.new_text, "fold");
        let Some(CompletionTextEdit::Edit(second)) = &items[1].text_edit else { panic!() };
        assert_eq!(second.range.start, lsp_types::Position::new(0, 2));
        assert_eq!(second.new_text, "format!(\"\")");
        assert!(completion_items(&rope, offset, &Value::Null).is_empty());
    }

    #[test]
    fn completions_depreciees_et_documentation() {
        let rope = Rope::from("x");
        let items = completion_items(&rope, 1, &json!([
            { "label": "old", "tags": [1], "documentation": "Ancienne *API*" },
            { "label": "new", "additionalTextEdits": [] },
        ]));
        let old = items.iter().find(|i| i.0.label == "old").unwrap();
        assert_eq!(old.0.deprecated, Some(true));
        let Some(Documentation::MarkupContent(doc)) = &old.0.documentation else { panic!() };
        assert!(doc.value.contains("Ancienne"));
        assert!(old.1.additional.is_none());
        let new = items.iter().find(|i| i.0.label == "new").unwrap();
        assert_eq!(new.1.additional, Some(vec![]));
    }

    #[test]
    fn complement_resolu() {
        let rope = Rope::from("x");
        let mut items = completion_items(&rope, 1, &json!([{ "label": "Vec", "data": 3 }]));
        let (item, proposed) = &mut items[0];
        assert_eq!(proposed.item["data"], 3);
        let edit = json!({ "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
                           "newText": "use std::vec::Vec;
" });
        apply_resolved(item, proposed, &json!({ "label": "Vec", "detail": "struct Vec<T>", "additionalTextEdits": [edit] }));
        assert_eq!(proposed.additional.as_ref().map(Vec::len), Some(1));
        let Some(Documentation::MarkupContent(doc)) = &item.documentation else { panic!() };
        assert!(doc.value.contains("struct Vec<T>"));
    }

    #[test]
    fn aide_a_la_signature() {
        let help = json!({ "signatures": [{ "label": "fn add(a: i32, b: i32) -> i32",
            "parameters": [{ "label": "a: i32" }, { "label": [15, 21], "documentation": "Second terme" }] }],
            "activeSignature": 0, "activeParameter": 1 });
        let md = signature_markdown(&help).unwrap();
        assert!(md.contains("**b: i32**"), "{md}");
        assert!(md.contains("`fn add(a: i32, `"), "{md}");
        assert!(md.contains("Second terme"));
        assert!(signature_markdown(&json!({ "signatures": [] })).is_none());
        assert!(signature_markdown(&Value::Null).is_none());
    }

    #[test]
    fn survol_en_markdown_sur() {
        let rope = Rope::from("let x = 1;");
        let hover = hover_of(&rope, &json!({ "contents": { "kind": "markdown", "value": "```rust\nlet x: i32\n```" },
            "range": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 5 } } }))
        .unwrap();
        let HoverContents::Markup(m) = hover.contents else { panic!() };
        assert!(m.value.contains("let x: i32"));
        assert_eq!(hover.range.unwrap().start.character, 4);
        assert!(hover_of(&rope, &json!({ "contents": "" })).is_none());
        assert!(hover_of(&rope, &Value::Null).is_none());
    }

    #[test]
    fn actions_de_code_et_commandes() {
        let actions = code_actions_of(&json!([
            { "title": "Importer", "kind": "quickfix", "edit": { "changes": {} } },
            { "title": "Lancer", "command": "rust-analyzer.run", "arguments": [] },
            { "title": "Indisponible", "disabled": { "reason": "non" } },
        ]));
        assert_eq!(actions.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), vec!["Importer", "Lancer"]);
        assert_eq!(actions[1].command.as_ref().map(|c| c.command.as_str()), Some("rust-analyzer.run"));
    }

    #[test]
    fn action_avec_edition_puis_commande() {
        let actions = code_actions_of(&json!([
            { "title": "Les deux", "edit": { "changes": {} }, "command": { "title": "x", "command": "srv.after" } },
            { "title": "Commande", "command": "srv.run" },
            { "title": "Vide", "kind": "quickfix" },
        ]));
        // L'édition passe d'abord ; son échec arrête tout (la commande ne part pas).
        assert_eq!(step_after_edit(&actions[0]), Step::Edit);
        // Commande seule : l'état du document est revérifié avant de l'exécuter.
        assert_eq!(step_after_edit(&actions[1]), Step::CheckOrigin);
        assert_eq!(step_after_edit(&actions[2]), Step::Nothing);
        assert_eq!(action_failed("x"), "Action failed: x");
        assert!(stale_action().contains("Nothing was changed"));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(action_failed("x"), "Action impossible : x");
            assert!(stale_action().contains("Rien n'a été modifié"));
        });
    }

    #[test]
    fn debut_de_mot() {
        let rope = Rope::from("a.foo_bar");
        assert_eq!(word_start(&rope, rope.len()), 2);
        assert_eq!(word_start(&rope, 2), 2);
        assert_eq!(rope_char_before(&rope, 2).as_deref(), Some("."));
    }
}
