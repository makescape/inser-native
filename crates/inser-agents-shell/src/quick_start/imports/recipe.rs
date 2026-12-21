//! Recette pilotée de l'import (US34) : des historiques JSONL entièrement synthétiques, écrits par
//! [`install_recipe`] dans le profil temporaire de la recette, puis ajoutés au panneau par une
//! action explicite qui emprunte le même chemin que la fenêtre du système
//! ([`super::ImportHistoryPanel::add_sources`], `set_origin`, `adopt_folder`).
//!
//! Raccord du coordinateur : appeler [`install_recipe`] depuis une application compilée avec
//! `--features automation`, seulement. Même alors, l'installation est refusée hors du harness
//! simulé, sans `INSER_E2E_ROOT` (dossier absolu existant), sans `INSER_DATA_DIR` placé sous
//! cette racine (le profil temporaire d'Inser) et sans [`RECIPE_TRIGGER`]`=`[`RECIPE_TRIGGER_VALUE`].
//! Aucun dossier personnel, aucun historique réel n'est lu ; rien n'est écrit hors de
//! `INSER_E2E_ROOT/`[`RECIPE_FOLDER`], et un fichier existant différent n'est jamais remplacé.
//!
//! Le corpus : deux conversations Codex (`recette-a` dans `/recette/ancien/app`, `recette-b`
//! dans `/recette/garde`), une conversation Claude au même identifiant que la première Codex,
//! un fichier corrompu ; un dossier de destination pour le projet déplacé et un worktree existant
//! (un fichier témoin) à adopter.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{App, Global};
use inser_agents::harness::harness_client;
use inser_core::backend::imports::HistoryProvider;
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::json;

pub const RECIPE_TRIGGER: &str = "INSER_IMPORT_RECIPE";
pub const RECIPE_TRIGGER_VALUE: &str = "synthetic";
/// Sous-dossier de `INSER_E2E_ROOT` où la recette écrit son corpus.
pub const RECIPE_FOLDER: &str = "import-recipe";
/// Dossier d'origine déclaré par le projet à déplacer.
pub const RECIPE_MOVED_ORIGIN: &str = "/recette/ancien/app";
/// Dossier d'origine déclaré par le projet gardé.
pub const RECIPE_KEPT_ORIGIN: &str = "/recette/garde";

/// Le corpus installé : chemins absolus, tous sous `INSER_E2E_ROOT/import-recipe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeFiles {
    pub files: Vec<(HistoryProvider, PathBuf)>,
    /// Nouveau dossier du projet déplacé.
    pub moved_to: PathBuf,
    /// Worktree existant à adopter.
    pub worktree: PathBuf,
}

struct Installed(Rc<RecipeFiles>);
impl Global for Installed {}

fn line(v: serde_json::Value) -> String {
    format!("{v}\n")
}

fn codex(id: &str, cwd: &str, user: &str, agent: &str) -> String {
    line(json!({"timestamp": "2026-12-01T10:00:00.000Z", "type": "session_meta", "payload": {"id": id, "timestamp": "2026-12-01T10:00:00.000Z", "cwd": cwd}}))
        + &line(json!({"timestamp": "2026-12-01T10:01:00.000Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": user}]}}))
        + &line(json!({"timestamp": "2026-12-01T10:01:00.000Z", "type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{}", "call_id": "c1"}}))
        + &line(json!({"timestamp": "2026-12-01T10:01:00.000Z", "type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": agent}]}}))
}

fn claude(id: &str, cwd: &str, user: &str, agent: &str) -> String {
    line(json!({"type": "summary", "summary": "Recette Claude synthétique", "leafUuid": "u-0"}))
        + &line(json!({"type": "user", "sessionId": id, "cwd": cwd, "uuid": "u-1", "timestamp": "2026-12-02T09:01:00.000Z", "message": {"role": "user", "content": user}}))
        + &line(json!({"type": "assistant", "sessionId": id, "cwd": cwd, "uuid": "a-1", "timestamp": "2026-12-02T09:01:00.000Z",
            "message": {"role": "assistant", "content": [{"type": "thinking", "thinking": "caché"}, {"type": "text", "text": agent}]}}))
}

/// Les fichiers du corpus : (fournisseur, nom, contenu).
pub fn corpus() -> Vec<(HistoryProvider, &'static str, String)> {
    vec![
        (HistoryProvider::Codex, "1-codex-recette-a.jsonl", codex("recette-a", RECIPE_MOVED_ORIGIN, "Corrige le filtre de la recette.", "Filtre de la recette corrigé.")),
        (HistoryProvider::Codex, "2-codex-recette-b.jsonl", codex("recette-b", RECIPE_KEPT_ORIGIN, "Ajoute un test de recette.", "Test de recette ajouté.")),
        (HistoryProvider::Claude, "3-claude-recette-a.jsonl", claude("recette-a", RECIPE_MOVED_ORIGIN, "Relis la page de recette.", "Page de recette relue.")),
        (HistoryProvider::Codex, "4-codex-corrompu.jsonl", "{ligne invalide de recette\n".to_string()),
    ]
}

fn refuse(en: &'static str, fr: &'static str) -> String {
    tr(en, fr).to_string()
}

/// Installe la recette d'après l'environnement (voir le module). À n'appeler que depuis une
/// application compilée avec `--features automation`.
pub fn install_recipe(cx: &mut App) -> Result<RecipeFiles, String> {
    let root = std::env::var_os("INSER_E2E_ROOT").map(PathBuf::from);
    let data = std::env::var_os("INSER_DATA_DIR").map(PathBuf::from);
    let trigger = std::env::var(RECIPE_TRIGGER).ok();
    install_recipe_in(cx, root.as_deref(), data.as_deref(), trigger.as_deref())
}

/// [`install_recipe`] avec ses entrées explicites (tests).
pub fn install_recipe_in(cx: &mut App, root: Option<&Path>, data: Option<&Path>, trigger: Option<&str>) -> Result<RecipeFiles, String> {
    if harness_client(cx).mock().is_none() {
        return Err(refuse("The import recipe only runs on the simulated harness.", "La recette d’import ne fonctionne qu’avec le harness simulé."));
    }
    if trigger != Some(RECIPE_TRIGGER_VALUE) {
        return Err(tr_format!(
            "Set {RECIPE_TRIGGER}={RECIPE_TRIGGER_VALUE} to use the import recipe.",
            "Définis {RECIPE_TRIGGER}={RECIPE_TRIGGER_VALUE} pour utiliser la recette d’import."
        ));
    }
    let root = root
        .filter(|r| r.is_absolute())
        .and_then(|r| r.canonicalize().ok())
        .filter(|r| r.is_dir())
        .ok_or_else(|| refuse("INSER_E2E_ROOT must be an existing absolute folder.", "INSER_E2E_ROOT doit être un dossier absolu existant."))?;
    let inside = data.filter(|d| d.is_absolute()).and_then(|d| d.canonicalize().ok()).is_some_and(|d| d.starts_with(&root) && d != root);
    if !inside {
        return Err(refuse(
            "INSER_DATA_DIR must be the recipe's temporary Inser profile, under INSER_E2E_ROOT.",
            "INSER_DATA_DIR doit être le profil temporaire d’Inser de la recette, sous INSER_E2E_ROOT.",
        ));
    }
    let folder = root.join(RECIPE_FOLDER);
    let files = write_corpus(&folder)?;
    cx.set_global(Installed(Rc::new(files.clone())));
    Ok(files)
}

/// Un dossier à soi : créé s'il manque, refusé si c'est un lien ou autre chose qu'un dossier.
fn own_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(refuse("The recipe folder is not a plain folder; nothing was written.", "Le dossier de recette n’est pas un simple dossier ; rien n’a été écrit.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(dir).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Écrit un fichier neuf ; s'il existe déjà, il doit être identique (relance de la recette).
fn own_file(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write as _;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut f) => f.write_all(content.as_bytes()).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let same = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) && std::fs::read(path).is_ok_and(|b| b == content.as_bytes());
            if same {
                Ok(())
            } else {
                Err(refuse("A different recipe file already exists; it was left untouched.", "Un autre fichier de recette existe déjà ; il est laissé tel quel."))
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

fn write_corpus(folder: &Path) -> Result<RecipeFiles, String> {
    own_dir(folder)?;
    let mut files = vec![];
    for (provider, name, content) in corpus() {
        let path = folder.join(name);
        own_file(&path, &content)?;
        files.push((provider, path));
    }
    let moved_to = folder.join("projet-deplace");
    own_dir(&moved_to)?;
    let worktree = folder.join("worktree-existant");
    own_dir(&worktree)?;
    own_file(&worktree.join("TEMOIN.txt"), "Fichier témoin du worktree adopté (recette synthétique).\n")?;
    Ok(RecipeFiles { files, moved_to, worktree })
}

/// Le corpus de la recette, s'il est installé et que le harness est toujours simulé.
pub fn recipe_files(cx: &mut App) -> Option<Rc<RecipeFiles>> {
    let files = cx.try_global::<Installed>()?.0.clone();
    harness_client(cx).mock().is_some().then_some(files)
}
