//! Le terrain des scénarios simulés (`INSER_MOCK_REVIEW`) : la PR de démonstration, sans Git ni réseau.
//! Tout le reste, départ, contrôles, fenêtre, est celui de l'application.

use super::*;
use inser_core::git::compare::{ChangeStatus, ComparedLine, Part};

const PATH: &str = "src/App.tsx";
const BEFORE: &str = "export function App() {\n  let x = 1;\n  return x;\n}\n";
const AFTER: &str = "export function App() {\n  let x = 2;\n  return x;\n}\n";

const WRONG: (&str, &str) = ("Wrong initial value", "Mauvaise valeur de départ");
const RETURN: (&str, &str) = ("Unexpected return", "Retour inattendu");

pub(crate) fn asked() -> bool {
    std::env::var("INSER_MOCK_REVIEW").as_deref() == Ok("1")
}

pub(super) struct Demo {
    pub dir: PathBuf,
}

impl Terrain for Demo {
    fn lay(&self, review: &Review) -> LocalBoxFuture<'static, Result<Ground, String>> {
        let place = self.dir.join(&review.id);
        let laid = (|| {
            for (side, text) in [("base", BEFORE), ("head", AFTER)] {
                std::fs::create_dir_all(place.join(side).join("src"))?;
                std::fs::write(place.join(side).join(PATH), text)?;
            }
            std::fs::create_dir_all(place.join("diff"))
        })();
        let path = |name: &str| place.join(name).display().to_string();
        let line = |old, new, text: &str| ComparedLine { old, new, text: text.into() };
        let ground = Ground {
            head: review.head.clone(), base: "7".repeat(40), base_dir: path("base"), head_dir: path("head"), diff_dir: path("diff"),
            files: vec![ComparedFile {
                part: Part::Commits, status: ChangeStatus::Modified, path: PATH.into(), old_path: None, binary: false,
                lines: vec![
                    line(Some(1), Some(1), "export function App() {"), line(Some(2), None, "  let x = 1;"), line(None, Some(2), "  let x = 2;"),
                    line(Some(3), Some(3), "  return x;"), line(Some(4), Some(4), "}"),
                ],
                omitted: None, whole: None, repository: false,
            }],
            unread: Vec::new(), rules: None,
        };
        async move { laid.map(|()| ground).map_err(|e: std::io::Error| e.to_string()) }.boxed_local()
    }

    fn intact(&self, _: &Review, _: &Ground) -> LocalBoxFuture<'static, Result<(), String>> {
        async { Ok(()) }.boxed_local()
    }

    fn clear(&self, review: &Review) -> LocalBoxFuture<'static, Vec<(String, String)>> {
        let place = self.dir.join(&review.id);
        let left = std::fs::remove_dir_all(&place).err().map(|e| (place.display().to_string(), e.to_string()));
        async move { left.into_iter().collect() }.boxed_local()
    }
}

/// Ce que répondrait l'agent simulé : un défaut confirmé, un démenti. `None` : autre consigne.
pub(crate) fn answer(consigne: &str) -> Option<String> {
    let head = || consigne.split(|c: char| !c.is_ascii_hexdigit()).find(|w| w.len() == 40 && !w.bytes().all(|b| b == b'7'));
    let finding = |line: u32, title: &str, quote: &str| serde_json::json!({
        "path": PATH, "side": "after", "start": line, "end": line, "title": title, "scenario": tr("App() returns 2.", "App() rend 2."),
        "severity": "important", "category": "bug", "evidence": [{ "path": PATH, "line": line, "quote": quote }],
    });
    let report = if consigne.contains(CHECK_CONTRACT) {
        // La première remarque, écartée, n'est plus soumise : ne juger que ce qui l'est.
        let verdicts = [(WRONG.0, WRONG.1, "confirmed", tr("Read in the code.", "Lu dans le code.")), (RETURN.0, RETURN.1, "refuted", tr("The value is expected.", "La valeur est attendue."))];
        let asked = verdicts.iter().filter(|(en, fr, ..)| consigne.contains(tr(en, fr))).enumerate();
        let rows: Vec<_> = asked.map(|(i, (_, _, verdict, reason))| serde_json::json!({ "id": i + 1, "verdict": verdict, "reason": reason })).collect();
        serde_json::json!({ "contract": CHECK_CONTRACT, "head": head()?, "verdicts": rows })
    } else if consigne.contains(CONTRACT) {
        serde_json::json!({ "contract": CONTRACT, "head": head()?, "findings": [
            finding(2, tr(WRONG.0, WRONG.1), "  let x = 2;"),
            finding(3, tr(RETURN.0, RETURN.1), "  return x;"),
        ] })
    } else {
        return None;
    };
    Some(format!("```json\n{report}\n```"))
}
