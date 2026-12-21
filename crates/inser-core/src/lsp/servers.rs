//! Serveurs de langage connus, cherchés dans le PATH de la machine du
//! workspace. Rien n'est jamais installé : un serveur absent est signalé.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use crate::backend::{Backend, Located};

/// Un programme candidat et ses arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

/// Serveur d'une famille de langages (`key` est partagé avec le frontend).
#[derive(Debug, Clone, Copy)]
pub struct ServerSpec {
    pub key: &'static str,
    /// Essayés dans l'ordre : le premier trouvé l'emporte.
    pub candidates: &'static [Candidate],
}

const fn c(program: &'static str, args: &'static [&'static str]) -> Candidate {
    Candidate { program, args }
}

const STDIO: &[&str] = &["--stdio"];

pub const SERVERS: &[ServerSpec] = &[
    ServerSpec { key: "rust", candidates: &[c("rust-analyzer", &[])] },
    ServerSpec { key: "typescript", candidates: &[c("typescript-language-server", STDIO)] },
    ServerSpec {
        key: "python",
        candidates: &[c("pyright-langserver", STDIO), c("pylsp", &[])],
    },
    ServerSpec { key: "go", candidates: &[c("gopls", &[])] },
    ServerSpec { key: "c", candidates: &[c("clangd", &[])] },
    ServerSpec { key: "json", candidates: &[c("vscode-json-language-server", STDIO)] },
    ServerSpec { key: "css", candidates: &[c("vscode-css-language-server", STDIO)] },
    ServerSpec { key: "html", candidates: &[c("vscode-html-language-server", STDIO)] },
    ServerSpec { key: "yaml", candidates: &[c("yaml-language-server", STDIO)] },
    ServerSpec { key: "toml", candidates: &[c("taplo", &["lsp", "stdio"])] },
    ServerSpec { key: "shell", candidates: &[c("bash-language-server", &["start"])] },
    ServerSpec { key: "markdown", candidates: &[c("marksman", &["server"])] },
    ServerSpec { key: "dockerfile", candidates: &[c("docker-langserver", STDIO)] },
    ServerSpec { key: "lua", candidates: &[c("lua-language-server", &[])] },
    ServerSpec { key: "php", candidates: &[c("intelephense", STDIO)] },
];

pub fn spec(key: &str) -> Option<&'static ServerSpec> {
    SERVERS.iter().find(|s| s.key == key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
    Found {
        /// Nom court (`rust-analyzer`), pour l'affichage.
        name: &'static str,
        /// Chemin trouvé dans le PATH (ex. `…\npm\x.cmd`), à lancer tel quel.
        program: String,
        args: Vec<String>,
        /// Variables à ajouter au lancement (voir `Backend::locate`).
        env: Vec<(String, String)>,
    },
    /// Aucun candidat dans le PATH : les noms cherchés, dans l'ordre.
    Missing { programs: Vec<&'static str> },
}

/// Premier candidat de `spec` que `locate` trouve.
pub async fn detect<F, Fut>(spec: &ServerSpec, locate: F) -> Detection
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = Option<Located>>,
{
    for candidate in spec.candidates {
        if let Some(found) = locate(candidate.program).await {
            return Detection::Found {
                name: candidate.program,
                program: found.program,
                args: candidate.args.iter().map(|a| a.to_string()).collect(),
                env: found.env,
            };
        }
    }
    Detection::Missing {
        programs: spec.candidates.iter().map(|c| c.program).collect(),
    }
}

/// Programme trouvé pour une famille, pour l'affichage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundServer {
    pub name: String,
    pub program: String,
}

/// État d'une famille vu par `detect_all` (type `LspDetection` du frontend).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FamilyDetection {
    pub key: String,
    pub found: Option<FoundServer>,
    /// Tous les candidats de la famille, dans l'ordre de recherche.
    pub searched: Vec<String>,
}

/// Délai d'une recherche, attente d'un canal SSH libre comprise (une
/// recherche distante est elle-même bornée à 20 s une fois lancée).
pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(30);

/// Cherche toutes les familles en même temps sur `backend`, sans rien
/// lancer. Une recherche trop longue ou en erreur compte comme absente.
pub async fn detect_all(backend: Arc<dyn Backend>, timeout: Duration) -> Vec<FamilyDetection> {
    let tasks: Vec<_> = SERVERS
        .iter()
        .map(|spec| {
            let backend = backend.clone();
            tokio::spawn(async move {
                let detection = detect(spec, |name| {
                    let backend = backend.clone();
                    async move {
                        tokio::time::timeout(timeout, backend.locate(name))
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .flatten()
                    }
                })
                .await;
                (spec, detection)
            })
        })
        .collect();
    let mut out = Vec::with_capacity(tasks.len());
    for (spec, task) in SERVERS.iter().zip(tasks) {
        let found = match task.await {
            Ok((_, Detection::Found { name, program, .. })) => Some(FoundServer {
                name: name.to_string(),
                program,
            }),
            _ => None,
        };
        out.push(FamilyDetection {
            key: spec.key.to_string(),
            found,
            searched: spec.candidates.iter().map(|c| c.program.to_string()).collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn which_from(found: &'static [(&'static str, &'static str)]) -> impl Fn(&'static str) -> std::future::Ready<Option<Located>> {
        move |name| {
            std::future::ready(found.iter().find(|(n, _)| *n == name).map(|(_, p)| Located {
                program: p.to_string(),
                env: Vec::new(),
            }))
        }
    }

    #[tokio::test]
    async fn first_candidate_wins_then_fallback_then_missing() {
        let python = spec("python").unwrap();
        // Les deux présents : pyright d'abord.
        let both = which_from(&[("pylsp", "/usr/bin/pylsp"), ("pyright-langserver", "/usr/bin/pyright-langserver")]);
        assert_eq!(
            detect(python, both).await,
            Detection::Found {
                name: "pyright-langserver",
                program: "/usr/bin/pyright-langserver".into(),
                args: vec!["--stdio".into()],
                env: vec![],
            }
        );
        // Seulement pylsp : repli, sans argument.
        let fallback = which_from(&[("pylsp", "/usr/bin/pylsp")]);
        assert_eq!(
            detect(python, fallback).await,
            Detection::Found { name: "pylsp", program: "/usr/bin/pylsp".into(), args: vec![], env: vec![] }
        );
        // Rien : les deux noms sont rapportés.
        assert_eq!(
            detect(python, which_from(&[])).await,
            Detection::Missing { programs: vec!["pyright-langserver", "pylsp"] }
        );
        // Shim npm sous Windows : le chemin `.cmd` trouvé est lancé tel quel.
        let ts = which_from(&[("typescript-language-server", r"C:\npm\typescript-language-server.cmd")]);
        match detect(spec("typescript").unwrap(), ts).await {
            Detection::Found { program, args, .. } => {
                assert!(program.ends_with(".cmd"));
                assert_eq!(args, vec!["--stdio".to_string()]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn found_program_keeps_its_launch_env() {
        let env = vec![("PATH".to_string(), "/home/u/.nvm/bin:/usr/bin".to_string())];
        let expected = env.clone();
        let locate = move |name: &'static str| {
            let env = env.clone();
            std::future::ready((name == "yaml-language-server").then(|| Located {
                program: "/home/u/.nvm/bin/yaml-language-server".into(),
                env,
            }))
        };
        match detect(spec("yaml").unwrap(), locate).await {
            Detection::Found { env, args, .. } => {
                assert_eq!(env, expected);
                assert_eq!(args, vec!["--stdio".to_string()]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn table_is_complete_and_unique() {
        let keys: Vec<_> = SERVERS.iter().map(|s| s.key).collect();
        for key in [
            "rust", "typescript", "python", "go", "c", "json", "css", "html", "yaml", "toml",
            "shell", "markdown", "dockerfile", "lua", "php",
        ] {
            assert!(keys.contains(&key), "{key}");
        }
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len());
        assert!(spec("cobol").is_none());
        // Chaque famille a un candidat au moins ; un programme n'appartient
        // qu'à une famille.
        assert!(SERVERS.iter().all(|s| !s.candidates.is_empty()));
        let mut programs: Vec<_> = SERVERS
            .iter()
            .flat_map(|s| s.candidates.iter().map(|c| c.program))
            .collect();
        let total = programs.len();
        programs.sort_unstable();
        programs.dedup();
        assert_eq!(programs.len(), total);
        assert_eq!(spec("toml").unwrap().candidates[0].args, &["lsp", "stdio"]);
        assert_eq!(spec("shell").unwrap().candidates[0].args, &["start"]);
        assert_eq!(spec("markdown").unwrap().candidates[0].args, &["server"]);
    }

    #[test]
    fn detection_serializes_like_the_frontend_type() {
        let found = FamilyDetection {
            key: "rust".into(),
            found: Some(FoundServer { name: "rust-analyzer".into(), program: "/usr/bin/rust-analyzer".into() }),
            searched: vec!["rust-analyzer".into()],
        };
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            serde_json::json!({
                "key": "rust",
                "found": {"name": "rust-analyzer", "program": "/usr/bin/rust-analyzer"},
                "searched": ["rust-analyzer"],
            })
        );
        let missing = FamilyDetection { key: "go".into(), found: None, searched: vec!["gopls".into()] };
        assert_eq!(serde_json::to_value(&missing).unwrap()["found"], serde_json::Value::Null);
    }
}
