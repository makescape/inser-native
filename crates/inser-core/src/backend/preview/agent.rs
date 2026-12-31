//! DEV-INS-307 · Les gestes de l'agent dans l'onglet qui lui est réservé.
//!
//! - **Lire** : l'arbre d'accessibilité du document principal, une ligne par élément utile. Un
//!   élément sur lequel agir porte un repère `@n`, valable pour cette lecture et ce document.
//! - **Agir** : le repère désigne un nœud, jamais une position. Dans le monde isolé d'inser, un
//!   script court ([`LOCATE_FUNCTION`]) amène l'élément à l'écran et vérifie que le point visé le
//!   touche ; le geste part ensuite comme une vraie entrée. Une action n'est jamais rejouée.
//! - **Taire** : le texte d'un champ n'est rendu que si l'agent l'a saisi et qu'il n'a pas changé.
//!   Tout autre contenu est annoncé « hidden value ». Les adresses rendues perdent leur requête.
//!
//! Le texte rendu est destiné au modèle : il est en anglais, et chaque nom venu de la page est une
//! chaîne JSON, pour qu'il ne puisse pas se faire passer pour la structure de l'arbre.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::{Key, Modifiers};

/// Délai laissé au moteur pour un geste ; au-delà, son résultat est inconnu.
pub const AGENT_TIMEOUT: Duration = Duration::from_secs(10);
/// Texte saisi en une fois.
pub const MAX_TYPED_CHARS: usize = 2048;
/// Taille d'une lecture ; la suite se demande par la ligne de départ.
pub const MAX_PAGE_BYTES: usize = 20_000;
/// Éléments lus au plus dans une page.
const MAX_NODES: usize = 5_000;
const MAX_DEPTH: usize = 40;
const MAX_NAME_CHARS: usize = 200;
/// Repères et saisies gardés pour un document.
pub(super) const MAX_TYPED: usize = 256;

/// Un geste demandé par l'agent.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentOp {
    /// Lire la page à partir de cette ligne.
    Read { from: usize },
    Click { target: u32 },
    /// Remplacer le contenu d'un champ, ou choisir l'option de ce nom dans une liste.
    Type { target: u32, text: String },
    Press { key: Key, modifiers: Modifiers },
    /// Défiler d'un nombre de pixels CSS, vers le bas s'il est positif.
    Scroll { dy: f32 },
}

impl AgentOp {
    /// Le geste peut changer la page ou un serveur : le mode Plan le refuse.
    pub fn acts(&self) -> bool {
        matches!(self, Self::Click { .. } | Self::Type { .. } | Self::Press { .. })
    }
}

/// Le droit d'agir, tel qu'il était à la demande. Dès que l'utilisateur prend la main il ne vaut plus,
/// même s'il la rend avant que le geste ne parte.
#[derive(Clone, Debug, Default)]
pub struct Leave {
    at: u64,
    now: Arc<AtomicU64>,
}

impl Leave {
    /// `now` avance à chaque changement de main : pair, elle est à l'agent. `None` : à l'utilisateur.
    pub fn of(now: &Arc<AtomicU64>) -> Option<Self> {
        let at = now.load(Ordering::SeqCst);
        (at % 2 == 0).then(|| Self { at, now: now.clone() })
    }

    pub fn holds(&self) -> bool {
        self.now.load(Ordering::SeqCst) == self.at
    }
}

impl PartialEq for Leave {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && Arc::ptr_eq(&self.now, &other.now)
    }
}

/// Une lecture de la page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentPage {
    pub title: String,
    pub text: String,
    /// La ligne à demander pour la suite, s'il en reste.
    pub next: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentReply {
    Page(AgentPage),
    /// Le geste est parti ; la zone touchée, en pixels CSS de la vue, pour la montrer.
    Done { area: Option<(f32, f32, f32, f32)> },
}

/// Pourquoi un geste n'a pas abouti. Le texte est pour le modèle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentError {
    /// La page charge, ou attend sa première image.
    Loading,
    /// Le repère vient d'un autre document, ou son élément n'y est plus.
    StaleRef,
    /// Un autre élément reçoit le point visé.
    Covered,
    /// L'élément n'a pas de surface visible.
    Hidden,
    Disabled,
    /// Ce n'est pas un champ où écrire.
    NotEditable,
    /// Un champ de fichier : aucun fichier de l'utilisateur n'est proposé à la page.
    FileField,
    /// La liste n'a aucune option de ce nom.
    NoOption,
    /// Un geste est déjà en cours.
    Busy,
    /// Le moteur ou le serveur ne répond plus.
    Frozen,
    /// Le geste est peut-être parti : il n'est pas répété.
    Uncertain,
    /// L'utilisateur a pris la main avant que le geste ne parte.
    UserHasControl,
    /// La page a changé (adresse, document, taille) avant que le geste ne parte.
    Moved,
    /// L'onglet n'est pas celui de l'agent, ou il est fermé.
    Closed,
    TooLong,
}

impl AgentError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::StaleRef => "stale_ref",
            Self::Covered => "covered",
            Self::Hidden => "hidden",
            Self::Disabled => "disabled",
            Self::NotEditable => "not_editable",
            Self::FileField => "file_field",
            Self::NoOption => "no_option",
            Self::Busy => "busy",
            Self::Frozen => "page_frozen",
            Self::Uncertain => "uncertain",
            Self::UserHasControl => "user_has_control",
            Self::Moved => "page_moved",
            Self::Closed => "closed",
            Self::TooLong => "too_long",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Loading => "The page is still loading. Wait, then read it again.",
            Self::StaleRef => "This @ref is unknown here: its element is gone, or the page changed. Read the page again.",
            Self::Covered => "Another element covers this one at the point that would be clicked. Read the page again.",
            Self::Hidden => "This element has no visible area.",
            Self::Disabled => "This element is disabled.",
            Self::NotEditable => "This element takes no text.",
            Self::FileField => "File fields are not available: no file of the user is ever offered to a page.",
            Self::NoOption => "The list has no option with this exact name.",
            Self::Busy => "Another browser action is still running. Wait for its result.",
            Self::Frozen => "The page stopped answering (its server or the browser engine is gone). Open it again.",
            Self::Uncertain => "Unknown result: the action may have happened and was not repeated. Read the page to find out.",
            Self::UserHasControl => "The user has control of the page and has not handed it back. Do not work around it: say so and end your turn, or call wait.",
            Self::Moved => "The page changed its address, its content or its size before this action was sent, so nothing was done. Read the page again.",
            Self::Closed => "The agent's browser tab is closed.",
            Self::TooLong => "The text is too long.",
        }
    }
}

/// Appelée sur l'élément, dans le monde isolé d'inser : la page n'atteint ni ce script ni ses
/// fonctions. `mode` : `click`, ou `type` avec le texte pour choisir l'option d'une liste. Rend le
/// point à viser et la zone de l'élément, ou le motif du refus.
pub(super) const LOCATE_FUNCTION: &str = r#"function (mode, text) {
  const e = this.nodeType === 1 ? this : this.parentElement;
  if (!e || !e.isConnected) return { no: 'gone' };
  if (e.localName === 'input' && String(e.type).toLowerCase() === 'file') return { no: 'file' };
  if (e.disabled || (e.closest && e.closest('[aria-disabled="true"], fieldset[disabled]'))) return { no: 'disabled' };
  e.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
  let rects = [...e.getClientRects()].filter((r) => r.width > 0 && r.height > 0);
  if (!rects.length) return { no: 'hidden' };
  const around = e.getBoundingClientRect(), area = [around.left, around.top, around.width, around.height];
  if (mode === 'type') {
    if (e.localName === 'select') {
      const wanted = text.trim();
      const option = [...e.options].find((o) => o.label.trim() === wanted || o.text.trim() === wanted);
      if (!option || option.disabled) return { no: 'option' };
      option.selected = true;
      e.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
      e.dispatchEvent(new Event('change', { bubbles: true }));
      return { chosen: true, area };
    }
    const kind = String(e.type || 'text').toLowerCase();
    const plain = e.localName === 'textarea' || (e.localName === 'input' && !['hidden', 'button', 'submit', 'reset', 'image', 'checkbox', 'radio', 'range', 'color'].includes(kind));
    if (!plain && !e.isContentEditable) return { no: 'text' };
    if (e.readOnly) return { no: 'disabled' };
    e.focus({ preventScroll: true });
    let active = e.ownerDocument.activeElement;
    while (active && active.shadowRoot && active.shadowRoot.activeElement) active = active.shadowRoot.activeElement;
    if (active !== e && !(active && active.contains(e))) return { no: 'text' };
    if (plain) e.select();
    else getSelection().selectAllChildren(e);
    return { ready: true, area };
  }
  const within = (hit) => {
    for (let n = hit; n; n = n.parentNode || n.host || null) if (n === e) return true;
    return !!(hit && hit.closest && hit.closest('label') && hit.closest('label').control === e);
  };
  for (const r of rects.slice(0, 8)) {
    const left = Math.max(r.left, 0), top = Math.max(r.top, 0), right = Math.min(r.right, innerWidth), bottom = Math.min(r.bottom, innerHeight);
    if (right <= left || bottom <= top) continue;
    const x = (left + right) / 2, y = (top + bottom) / 2;
    let hit = document.elementFromPoint(x, y);
    while (hit && hit.shadowRoot) {
      const inner = hit.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
    if (within(hit)) return { x, y, area };
  }
  return { no: 'covered' };
}"#;

/// La réponse de [`LOCATE_FUNCTION`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Located {
    Point { x: f64, y: f64, area: Option<(f32, f32, f32, f32)> },
    /// Le champ a le focus, son contenu est sélectionné.
    Ready { area: Option<(f32, f32, f32, f32)> },
    /// L'option de la liste est choisie : rien d'autre à envoyer.
    Chosen { area: Option<(f32, f32, f32, f32)> },
    Refused(AgentError),
}

pub(super) fn located(result: &Value) -> Located {
    let value = &result["result"]["value"];
    if result.get("exceptionDetails").is_some_and(|e| !e.is_null()) || !value.is_object() {
        return Located::Refused(AgentError::StaleRef);
    }
    if let Some(no) = value["no"].as_str() {
        return Located::Refused(match no {
            "file" => AgentError::FileField,
            "disabled" => AgentError::Disabled,
            "hidden" => AgentError::Hidden,
            "option" => AgentError::NoOption,
            "text" => AgentError::NotEditable,
            "covered" => AgentError::Covered,
            _ => AgentError::StaleRef,
        });
    }
    let side = |n: usize| value["area"][n].as_f64().map(|v| v as f32);
    let area = side(0).zip(side(1)).zip(side(2)).zip(side(3)).map(|(((x, y), w), h)| (x, y, w, h));
    match (value["x"].as_f64(), value["y"].as_f64()) {
        (Some(x), Some(y)) => Located::Point { x, y, area },
        _ if value["chosen"] == true => Located::Chosen { area },
        _ if value["ready"] == true => Located::Ready { area },
        _ => Located::Refused(AgentError::StaleRef),
    }
}

/// Une touche écrite par l'agent : `Enter`, `Shift+Tab`, `Meta+a`.
pub fn parse_key(text: &str) -> Option<(Key, Modifiers)> {
    let mut modifiers = Modifiers::default();
    let mut rest = text.trim();
    while let Some((name, after)) = rest.split_once('+').filter(|(name, after)| !name.is_empty() && !after.is_empty()) {
        match name.trim().to_ascii_lowercase().as_str() {
            "shift" => modifiers.shift = true,
            "ctrl" | "control" => modifiers.ctrl = true,
            "alt" | "option" => modifiers.alt = true,
            "meta" | "cmd" | "command" => modifiers.meta = true,
            _ => return None,
        }
        rest = after.trim();
    }
    let key = match rest.to_ascii_lowercase().as_str() {
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "escape" | "esc" => Key::Escape,
        "arrowleft" | "left" => Key::ArrowLeft,
        "arrowright" | "right" => Key::ArrowRight,
        "arrowup" | "up" => Key::ArrowUp,
        "arrowdown" | "down" => Key::ArrowDown,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "space" => Key::Space,
        _ => {
            let mut chars = rest.chars();
            Key::Char(chars.next().filter(|c| chars.next().is_none() && !c.is_control())?)
        }
    };
    Some((key, modifiers))
}

/// Les repères d'un document. Un élément garde le sien d'une lecture à l'autre : un ancien repère
/// ne désigne jamais un autre élément.
#[derive(Debug, Default)]
pub(super) struct Refs {
    nodes: Vec<i64>,
    known: HashMap<i64, u32>,
}

impl Refs {
    fn of(&mut self, node: i64) -> u32 {
        *self.known.entry(node).or_insert_with(|| {
            self.nodes.push(node);
            self.nodes.len() as u32
        })
    }

    pub fn node(&self, target: u32) -> Option<i64> {
        self.nodes.get((target as usize).checked_sub(1)?).copied()
    }

    /// Un document neuf : plus aucun repère ne vaut.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// L'arbre lu, ligne par ligne.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Tree {
    pub title: String,
    pub lines: Vec<String>,
}

impl Tree {
    /// Les lignes à partir de `from`, bornées par [`MAX_PAGE_BYTES`].
    pub fn page(&self, from: usize) -> AgentPage {
        let mut text = String::new();
        let mut at = from.min(self.lines.len());
        while let Some(line) = self.lines.get(at) {
            if !text.is_empty() && text.len() + line.len() + 1 > MAX_PAGE_BYTES {
                break;
            }
            text.push_str(line);
            text.push('\n');
            at += 1;
        }
        AgentPage { title: self.title.clone(), text, next: (at < self.lines.len()).then_some(at) }
    }
}

const FIELDS: [&str; 4] = ["textbox", "searchbox", "combobox", "spinbutton"];
const CONTROLS: [&str; 17] = [
    "button", "link", "checkbox", "radio", "switch", "slider", "listbox", "option", "menuitem", "menuitemcheckbox", "menuitemradio", "tab", "treeitem",
    "textbox", "searchbox", "combobox", "spinbutton",
];
/// Rôles sans intérêt propre : seuls leurs enfants comptent.
const WRAPPERS: [&str; 9] = ["generic", "none", "presentation", "LabelText", "paragraph", "MenuListPopup", "group", "Section", "Legend"];

fn clean(text: &str) -> String {
    let mut out = String::new();
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() > MAX_NAME_CHARS {
            return out.chars().take(MAX_NAME_CHARS).chain(['…']).collect();
        }
    }
    out
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

struct Reader<'a> {
    nodes: HashMap<&'a str, &'a Value>,
    /// Ce que l'agent a saisi, par nœud.
    typed: &'a HashMap<i64, String>,
    seen: HashSet<&'a str>,
    refs: &'a mut Refs,
    tree: Tree,
}

impl<'a> Reader<'a> {
    fn property(node: &'a Value, name: &str) -> Option<&'a Value> {
        node["properties"].as_array()?.iter().find(|p| p["name"] == name).map(|p| &p["value"]["value"])
    }

    fn on(node: &Value, name: &str) -> bool {
        Reader::property(node, name).is_some_and(|v| v == true || v == "true")
    }

    fn children(&mut self, node: &'a Value, depth: usize, parent: &str, quiet: bool) {
        for id in node["childIds"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            self.visit(id, depth, parent, quiet);
        }
    }

    /// `parent` : le nom déjà écrit, qu'un texte enfant ne répète pas. `quiet` : dans une liste,
    /// l'option choisie n'est pas dite.
    fn visit(&mut self, id: &'a str, depth: usize, parent: &str, quiet: bool) {
        if self.seen.len() >= MAX_NODES || !self.seen.insert(id) {
            return;
        }
        let Some(node) = self.nodes.get(id).copied() else { return };
        let role = node["role"]["value"].as_str().unwrap_or("generic");
        if role == "InlineTextBox" {
            return;
        }
        if node["ignored"] == true {
            return self.children(node, depth, parent, quiet);
        }
        let name = clean(node["name"]["value"].as_str().unwrap_or_default());
        if role == "RootWebArea" {
            self.tree.title = name;
            return self.children(node, depth, parent, quiet);
        }
        if role == "StaticText" {
            if !name.is_empty() && !parent.contains(&name) {
                self.line(depth, format!("text {}", quoted(&name)));
            }
            return;
        }
        let editable = Reader::property(node, "editable").and_then(Value::as_str).is_some_and(|e| !e.is_empty() && e != "none");
        let field = FIELDS.contains(&role) || (editable && role != "generic" && role != "paragraph");
        let control = field || editable || CONTROLS.contains(&role) || (Reader::on(node, "focusable") && !name.is_empty());
        if !control && name.is_empty() && WRAPPERS.contains(&role) {
            return self.children(node, depth, parent, quiet);
        }
        if role.starts_with("Iframe") {
            self.line(depth, "iframe (content not read)".into());
            return;
        }
        let mut line = role.to_string();
        if !name.is_empty() {
            line.push_str(&format!(" {}", quoted(&name)));
        }
        let backend = node["backendDOMNodeId"].as_i64();
        if let Some(backend) = backend.filter(|_| control) {
            line.push_str(&format!(" @{}", self.refs.of(backend)));
        }
        if let Some(level) = Reader::property(node, "level").and_then(Value::as_i64) {
            line.push_str(&format!(" level={level}"));
        }
        for state in ["disabled", "required", "focused", "expanded"] {
            if Reader::on(node, state) {
                line.push_str(&format!(" {state}"));
            }
        }
        for state in ["checked", "pressed"] {
            match Reader::property(node, state).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)) {
                Some(v) if v == "true" || v == "mixed" => line.push_str(&format!(" {state}{}", if v == "mixed" { "=mixed" } else { "" })),
                _ => {}
            }
        }
        if !quiet && Reader::on(node, "selected") {
            line.push_str(" selected");
        }
        if Reader::property(node, "invalid").is_some_and(|v| v != "false" && v != false) {
            line.push_str(" invalid");
        }
        if field || editable {
            let value = node["value"]["value"].as_str().unwrap_or_default();
            match backend.and_then(|b| self.typed.get(&b)) {
                Some(typed) if typed == value => line.push_str(&format!(" value={}", quoted(&clean(value)))),
                _ if !value.is_empty() => line.push_str(" (filled, hidden value)"),
                _ => {}
            }
        }
        self.line(depth, line);
        // Le contenu d'un champ est ce qui y est écrit ; seules les options d'une liste se lisent.
        if field || editable {
            if role == "combobox" && !editable {
                self.children(node, depth + 1, &name, true);
            }
            return;
        }
        self.children(node, depth + 1, &name, quiet);
    }

    fn line(&mut self, depth: usize, text: String) {
        self.tree.lines.push(format!("{}- {text}", "  ".repeat(depth.min(MAX_DEPTH))));
    }
}

/// Les lignes de `Accessibility.getFullAXTree`, sans aucune valeur que l'agent n'a pas saisie.
pub(super) fn read_tree(result: &Value, typed: &HashMap<i64, String>, refs: &mut Refs) -> Option<Tree> {
    let list = result["nodes"].as_array()?;
    let nodes: HashMap<&str, &Value> = list.iter().filter_map(|n| Some((n["nodeId"].as_str()?, n))).collect();
    let root = list.iter().find(|n| n["role"]["value"] == "RootWebArea").or(list.first())?["nodeId"].as_str()?;
    let mut reader = Reader { nodes, typed, seen: HashSet::new(), refs, tree: Tree::default() };
    reader.visit(root, 0, "", false);
    if reader.seen.len() >= MAX_NODES {
        reader.tree.lines.push("- (the page is longer: only its first part was read)".into());
    }
    Some(reader.tree)
}

/// L'adresse rendue à l'agent : ni requête ni fragment, où un formulaire a pu écrire un secret.
pub fn shown_url(url: &str) -> String {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let hidden = if end < url.len() { " (query hidden)" } else { "" };
    format!("{}{hidden}", &url[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, role: &str, name: &str, backend: i64, children: &[&str]) -> Value {
        json!({ "nodeId": id, "role": { "value": role }, "name": { "value": name }, "backendDOMNodeId": backend, "childIds": children })
    }

    fn field(id: &str, name: &str, backend: i64, value: &str) -> Value {
        let mut node = node(id, "textbox", name, backend, &["texte"]);
        node["value"] = json!({ "value": value });
        node["properties"] = json!([{ "name": "editable", "value": { "value": "plaintext" } }]);
        node
    }

    #[test]
    fn dev_ins_307_seul_le_texte_saisi_par_l_agent_se_relit() {
        let page = |secret: &str, mail: &str| json!({ "nodes": [
            node("racine", "RootWebArea", "Inscription", 1, &["mail", "secret", "bouton", "cadre"]),
            field("mail", "E-mail", 10, mail),
            field("secret", "Mot de passe", 11, secret),
            // Chrome répète la valeur d'un champ dans son texte enfant.
            node("texte", "StaticText", "s3cr3t", 12, &[]),
            node("bouton", "button", "Valider", 13, &[]),
            node("cadre", "Iframe", "Paiement", 14, &["texte"]),
        ] });
        let mut refs = Refs::default();
        let typed = HashMap::from([(10, "moi@exemple.test".to_string())]);
        let tree = read_tree(&page("s3cr3t", "moi@exemple.test"), &typed, &mut refs).unwrap();
        assert_eq!(tree.title, "Inscription");
        assert_eq!(tree.lines, [
            "- textbox \"E-mail\" @1 value=\"moi@exemple.test\"",
            "- textbox \"Mot de passe\" @2 (filled, hidden value)",
            "- button \"Valider\" @3",
            "- iframe (content not read)",
        ]);
        // L'utilisateur a changé le champ depuis : sa valeur n'est plus celle de l'agent.
        let tree = read_tree(&page("", "autre@exemple.test"), &typed, &mut refs).unwrap();
        assert!(tree.lines[0].ends_with("@1 (filled, hidden value)"), "{:?}", tree.lines);
        assert!(tree.lines[1].ends_with("@2"), "un champ vide ne dit rien de plus");
        assert!(read_tree(&json!({}), &typed, &mut refs).is_none());
    }

    #[test]
    fn dev_ins_307_un_element_garde_son_repere_et_un_ancien_n_en_designe_jamais_un_autre() {
        let page = |buttons: &[(&str, i64)]| {
            let ids: Vec<&str> = buttons.iter().map(|(name, _)| *name).collect();
            let mut nodes = vec![node("racine", "RootWebArea", "", 1, &ids)];
            nodes.extend(buttons.iter().map(|(name, backend)| node(name, "button", name, *backend, &[])));
            json!({ "nodes": nodes })
        };
        let (mut refs, typed) = (Refs::default(), HashMap::new());
        read_tree(&page(&[("Garder", 20), ("Suite", 21)]), &typed, &mut refs).unwrap();
        // « Supprimer » s'insère devant : il reçoit un numéro neuf, pas celui de « Garder ».
        let tree = read_tree(&page(&[("Supprimer", 22), ("Suite", 21)]), &typed, &mut refs).unwrap();
        assert_eq!(tree.lines, ["- button \"Supprimer\" @3", "- button \"Suite\" @2"]);
        assert_eq!((refs.node(1), refs.node(2), refs.node(3)), (Some(20), Some(21), Some(22)));
        assert_eq!((refs.node(0), refs.node(4)), (None, None));
        refs.clear();
        assert_eq!(refs.node(1), None, "un document neuf n'a plus aucun repère");
    }

    #[test]
    fn dev_ins_307_une_longue_page_se_lit_par_morceaux_sans_perte() {
        let tree = Tree { title: String::new(), lines: (0..1000).map(|n| format!("- text \"ligne {n} {}\"", "é".repeat(30))).collect() };
        let (mut from, mut read, mut parts) = (0, String::new(), 0);
        loop {
            let page = tree.page(from);
            assert!(page.text.len() <= MAX_PAGE_BYTES + 1);
            read.push_str(&page.text);
            parts += 1;
            match page.next {
                Some(next) if next > from => from = next,
                Some(_) => panic!("la lecture n'avance pas"),
                None => break,
            }
        }
        assert!(parts > 1);
        assert_eq!(read.lines().count(), 1000);
        assert_eq!(tree.page(5000), AgentPage::default());
    }

    #[test]
    fn dev_ins_307_touches_et_adresses() {
        assert_eq!(parse_key("Enter"), Some((Key::Enter, Modifiers::default())));
        assert_eq!(parse_key("Shift+Tab"), Some((Key::Tab, Modifiers { shift: true, ..Default::default() })));
        assert_eq!(parse_key("cmd+a"), Some((Key::Char('a'), Modifiers { meta: true, ..Default::default() })));
        assert_eq!(parse_key("+"), Some((Key::Char('+'), Modifiers::default())));
        for odd in ["", "F13", "Hyper+a", "ab", "\n"] {
            assert_eq!(parse_key(odd), None, "{odd:?}");
        }
        let shown = shown_url("http://127.0.0.1:3000/compte?mot=s3cr3t#s3cr3t");
        assert!(shown.starts_with("http://127.0.0.1:3000/compte") && !shown.contains("s3cr3t"), "{shown}");
    }
}
