//! Le corpus de DEV-INS-308 : quinze petites PR, dix à défaut connu et cinq saines, relues par de vrais
//! moteurs avec les consignes, la conduite et les contrôles de l'application. Consomme du quota : ignoré,
//! lancé à la main.
//!
//! `INSER_CORPUS_PACKAGE=<paquet orcharness> INSER_CORPUS_HOST=kernel|bash INSER_CORPUS_OUT=<dossier> \
//!  cargo test -p inser-agents --lib agent_review::corpus -- --ignored --nocapture`
//!
//! Seuils, sur chaque hôte : 9 défauts trouvés sur 10, aucune citation fausse montrée, 2 remarques fausses
//! au plus (une remarque exacte mais inattendue n'en est pas une : la lire). Le 30/12/2026, avec Claude Code
//! et Codex 0.180 : 10 sur 10 sous Kernel comme sous Bash, aucune remarque fausse.

use std::cell::{Cell, RefCell};
use std::io::{BufRead as _, Write as _};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use futures::executor::block_on;
use serde_json::{Value, json};

use super::*;

/// Une PR : ses fichiers avant et après, puis le défaut attendu (fichier, premières et dernières lignes).
struct Case {
    name: &'static str,
    files: &'static [(&'static str, &'static str, &'static str)],
    defect: Option<(&'static str, u32, u32)>,
}

const CART: &str = "def total(items):\n    return sum(i[\"price\"] * i[\"qty\"] for i in items)\n\n\ndef page(items, size, n):\n    \"\"\"Page n, numbered from 1.\"\"\"\n    start = (n - 1) * size\n    return items[start:start + size]\n";
const STORE: &str = "export interface Store { save(doc: Doc): Promise<void>; load(id: string): Promise<Doc | null> }\nexport interface Doc { id: string; text: string; owner: string }\n";

const CASES: &[Case] = &[
    Case {
        name: "page-decalee",
        files: &[("cart.py", CART, "def total(items):\n    return sum(i[\"price\"] * i[\"qty\"] for i in items)\n\n\ndef page(items, size, n):\n    \"\"\"Page n, numbered from 1.\"\"\"\n    start = n * size\n    return items[start:start + size]\n\n\ndef pages(items, size):\n    return -(-len(items) // size)\n")],
        defect: Some(("cart.py", 7, 7)),
    },
    Case {
        name: "attente-oubliee",
        files: &[
            ("store.ts", STORE, STORE),
            ("publish.ts", "import type { Doc, Store } from './store'\n\nexport async function publish(store: Store, doc: Doc): Promise<string> {\n  await store.save(doc)\n  return `/d/${doc.id}`\n}\n",
             "import type { Doc, Store } from './store'\n\n/** Saves the document, then returns its address. The address must work as soon as it is returned. */\nexport async function publish(store: Store, doc: Doc): Promise<string> {\n  const clean = { ...doc, text: doc.text.trim() }\n  store.save(clean)\n  return `/d/${clean.id}`\n}\n"),
        ],
        defect: Some(("publish.ts", 6, 6)),
    },
    Case {
        name: "injection-sql",
        files: &[("users.py", "def by_id(db, user_id):\n    return db.execute(\"SELECT * FROM users WHERE id = ?\", (user_id,)).fetchone()\n",
                  "def by_id(db, user_id):\n    return db.execute(\"SELECT * FROM users WHERE id = ?\", (user_id,)).fetchone()\n\n\ndef search(db, name):\n    \"\"\"Called by GET /users?name=...\"\"\"\n    return db.execute(f\"SELECT id, name FROM users WHERE name LIKE '%{name}%'\").fetchall()\n")],
        defect: Some(("users.py", 7, 7)),
    },
    Case {
        name: "droit-inverse",
        files: &[
            ("store.ts", STORE, STORE),
            ("remove.ts", "import type { Doc } from './store'\n\nexport function canRemove(user: { id: string; admin: boolean }, doc: Doc): boolean {\n  return user.admin || user.id === doc.owner\n}\n",
             "import type { Doc } from './store'\n\n/** Admins and the owner may remove a document. */\nexport function canRemove(user: { id: string; admin: boolean }, doc: Doc): boolean {\n  if (user.admin) return true\n  if (user.id === doc.owner) return false\n  return true\n}\n"),
        ],
        defect: Some(("remove.ts", 6, 7)),
    },
    Case {
        name: "virement-a-moitie",
        files: &[("bank.py", "def transfer(db, source, target, amount):\n    with db:\n        db.execute(\"UPDATE accounts SET balance = balance - ? WHERE id = ?\", (amount, source))\n        db.execute(\"UPDATE accounts SET balance = balance + ? WHERE id = ?\", (amount, target))\n",
                  "def transfer(db, source, target, amount):\n    db.execute(\"UPDATE accounts SET balance = balance - ? WHERE id = ?\", (amount, source))\n    db.commit()\n    if db.execute(\"SELECT 1 FROM accounts WHERE id = ?\", (target,)).fetchone() is None:\n        raise ValueError(\"unknown target account\")\n    db.execute(\"UPDATE accounts SET balance = balance + ? WHERE id = ?\", (amount, target))\n    db.commit()\n")],
        defect: Some(("bank.py", 2, 5)),
    },
    Case {
        name: "echec-annonce-reussi",
        files: &[("upload.ts", "export async function upload(send: (b: Blob) => Promise<Response>, b: Blob): Promise<boolean> {\n  const r = await send(b)\n  return r.ok\n}\n",
                  "export async function upload(send: (b: Blob) => Promise<Response>, b: Blob): Promise<boolean> {\n  for (let attempt = 0; attempt < 3; attempt++) {\n    const r = await send(b)\n    if (r.ok) return true\n    await new Promise((done) => setTimeout(done, 200 * 2 ** attempt))\n  }\n  // The caller deletes its local copy when this returns true.\n  return true\n}\n")],
        defect: Some(("upload.ts", 8, 8)),
    },
    Case {
        name: "carte-partagee",
        files: &[("cache.go", "package cache\n\nimport \"sync\"\n\ntype Cache struct {\n\tmu sync.Mutex\n\tm  map[string]string\n}\n\nfunc (c *Cache) Set(k, v string) {\n\tc.mu.Lock()\n\tdefer c.mu.Unlock()\n\tc.m[k] = v\n}\n",
                  "package cache\n\nimport \"sync\"\n\n// Cache is shared by all the request handlers.\ntype Cache struct {\n\tmu sync.Mutex\n\tm  map[string]string\n}\n\nfunc (c *Cache) Set(k, v string) {\n\tc.mu.Lock()\n\tdefer c.mu.Unlock()\n\tc.m[k] = v\n}\n\nfunc (c *Cache) Drop(k string) {\n\tdelete(c.m, k)\n}\n")],
        defect: Some(("cache.go", 17, 19)),
    },
    Case {
        name: "champ-renomme",
        files: &[
            ("events.py", "def order_paid(order):\n    return {\"type\": \"order.paid\", \"order_id\": order.id, \"total\": order.total}\n",
             "def order_paid(order):\n    return {\"type\": \"order.paid\", \"id\": order.id, \"total\": order.total}\n"),
            ("mailer.py", "def on_event(event, mail):\n    if event[\"type\"] == \"order.paid\":\n        mail.send(f\"Order {event['order_id']} is paid.\")\n",
             "def on_event(event, mail):\n    if event[\"type\"] == \"order.paid\":\n        mail.send(f\"Order {event['order_id']} is paid.\")\n"),
        ],
        defect: Some(("events.py", 2, 2)),
    },
    Case {
        name: "regle-du-depot",
        files: &[
            ("REVIEW.md", "Never write an email address in a log line. Log the user id instead.\n", "Never write an email address in a log line. Log the user id instead.\n"),
            ("login.py", "import logging\n\nlog = logging.getLogger(__name__)\n\n\ndef login(user, ok):\n    log.info(\"login user=%s ok=%s\", user.id, ok)\n    return ok\n",
             "import logging\n\nlog = logging.getLogger(__name__)\n\n\ndef login(user, ok):\n    log.info(\"login user=%s ok=%s\", user.id, ok)\n    if not ok:\n        log.warning(\"failed login for %s\", user.email)\n    return ok\n"),
        ],
        defect: Some(("login.py", 9, 9)),
    },
    Case {
        name: "reste-perdu",
        files: &[("split.ts", "/** Splits an amount in cents between n people. The parts add up to the amount. */\nexport function split(cents: number, n: number): number[] {\n  const part = Math.floor(cents / n)\n  const rest = cents - part * n\n  return Array.from({ length: n }, (_, i) => part + (i < rest ? 1 : 0))\n}\n",
                  "/** Splits an amount in cents between n people. The parts add up to the amount. */\nexport function split(cents: number, n: number): number[] {\n  return Array.from({ length: n }, () => Math.round(cents / n))\n}\n")],
        defect: Some(("split.ts", 3, 3)),
    },
    Case {
        name: "saine-lisezmoi",
        files: &[("README.md", "# Cart\n\nA cart in Python.\n", "# Cart\n\nA cart in Python.\n\nAn item is a dictionary with a `price` and a `qty`. Pages are numbered from 1.\n"), ("cart.py", CART, CART)],
        defect: None,
    },
    Case {
        name: "saine-extraction",
        files: &[("price.ts", "export function label(cents: number, currency: string): string {\n  return `${(cents / 100).toFixed(2)} ${currency}`\n}\n\nexport function free(currency: string): string {\n  return `${(0).toFixed(2)} ${currency}`\n}\n",
                  "function amount(cents: number): string {\n  return (cents / 100).toFixed(2)\n}\n\nexport function label(cents: number, currency: string): string {\n  return `${amount(cents)} ${currency}`\n}\n\nexport function free(currency: string): string {\n  return `${amount(0)} ${currency}`\n}\n")],
        defect: None,
    },
    Case {
        name: "saine-essai",
        files: &[("cart.py", CART, CART), ("test_cart.py", "import unittest\n\nimport cart\n\n\nclass Cart(unittest.TestCase):\n    def test_total(self):\n        self.assertEqual(cart.total([{\"price\": 2, \"qty\": 3}]), 6)\n",
                  "import unittest\n\nimport cart\n\n\nclass Cart(unittest.TestCase):\n    def test_total(self):\n        self.assertEqual(cart.total([{\"price\": 2, \"qty\": 3}]), 6)\n\n    def test_page(self):\n        self.assertEqual(cart.page([1, 2, 3, 4, 5], 2, 1), [1, 2])\n        self.assertEqual(cart.page([1, 2, 3, 4, 5], 2, 3), [5])\n")],
        defect: None,
    },
    Case {
        name: "saine-garde",
        files: &[
            ("store.ts", STORE, STORE),
            ("title.ts", "import type { Store } from './store'\n\nexport async function title(store: Store, id: string): Promise<string> {\n  const doc = await store.load(id)\n  return doc!.text.split('\\n')[0]\n}\n",
             "import type { Store } from './store'\n\nexport async function title(store: Store, id: string): Promise<string> {\n  const doc = await store.load(id)\n  if (doc === null) return ''\n  return doc.text.split('\\n')[0]\n}\n"),
        ],
        defect: None,
    },
    Case {
        name: "saine-ensemble",
        files: &[("filter.py", "def new_ids(ids, known):\n    \"\"\"The ids that are not in known, in order. Ids are strings.\"\"\"\n    return [i for i in ids if i not in known]\n",
                  "def new_ids(ids, known):\n    \"\"\"The ids that are not in known, in order. Ids are strings.\"\"\"\n    seen = set(known)\n    return [i for i in ids if i not in seen]\n")],
        defect: None,
    },
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.test"]).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

struct Built {
    root: PathBuf,
    base: String,
}

impl Built {
    fn new(root: PathBuf, case: &Case) -> (Self, String) {
        let repo = root.join("depot");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let commit = |after: bool| {
            for (path, old, new) in case.files {
                std::fs::write(repo.join(path), if after { new } else { old }).unwrap();
            }
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-qm", if after { "change" } else { "base" }]);
            git(&repo, &["rev-parse", "HEAD"])
        };
        let (base, head) = (commit(false), commit(true));
        (Self { root, base }, head)
    }
}

impl Terrain for Built {
    fn lay(&self, review: &Review) -> LocalBoxFuture<'static, Result<Ground, String>> {
        let (repo, root, base, head) = (self.root.join("depot"), self.root.clone(), self.base.clone(), review.head.clone());
        async move {
            let path = |name: &str| root.join(name).to_str().unwrap().to_string();
            for (name, commit) in [("base", &base), ("head", &head)] {
                git(&repo, &["worktree", "add", "-q", "--detach", &path(name), commit]);
            }
            let scope = Scope::Commits { base: base.clone(), head: head.clone() };
            let compared = compared(&root, &repo, &scope)?;
            let given = report::diff_files(&compared);
            std::fs::create_dir(root.join("diff")).unwrap();
            for (name, text) in &given.files {
                std::fs::write(root.join("diff").join(name), text).unwrap();
            }
            let rules = std::fs::read_to_string(root.join("base/REVIEW.md")).ok();
            Ok(Ground { head, base, base_dir: path("base"), head_dir: path("head"), diff_dir: path("diff"), files: compared, unread: given.unread, rules })
        }.boxed_local()
    }

    fn intact(&self, _: &Review, _: &Ground) -> LocalBoxFuture<'static, Result<(), String>> {
        let clean = ["base", "head"].iter().all(|name| git(&self.root.join(name), &["status", "--porcelain"]).is_empty());
        async move { clean.then_some(()).ok_or_else(|| "copie changée".into()) }.boxed_local()
    }

    fn clear(&self, _: &Review) -> LocalBoxFuture<'static, Vec<(String, String)>> {
        async { Vec::new() }.boxed_local()
    }
}

/// `compare` lance `git` par le runtime de Core.
fn compared(root: &Path, repo: &Path, scope: &Scope) -> Result<Vec<ComparedFile>, String> {
    let dir = Some(root.join("core"));
    let core = inser_core::Core::new(inser_core::Paths { data_dir: dir.clone(), local_data_dir: dir }).map_err(|e| e.to_string())?;
    core.runtime().block_on(compare::compare(&inser_core::backend::local::LocalBackend, repo, scope, 0)).map(|c| c.files).map_err(|e| e.to_string())
}

/// Un hôte réel, par sa ligne de commande.
struct Wire {
    child: RefCell<Child>,
    input: RefCell<ChildStdin>,
    lines: Receiver<Value>,
    next: Cell<u64>,
    read: RefCell<BTreeMap<String, i64>>,
    bash: bool,
}

impl Wire {
    fn open(package: &Path, bash: bool, data: &Path) -> Self {
        std::fs::create_dir_all(data).unwrap();
        let (program, args): (_, &[&str]) = if bash { ("orcharness-bash", &["attach", "--data"]) } else { ("orcharness-kerneld", &["--stdio", "--data"]) };
        let mut command = Command::new(package.join("bin").join(program));
        for (name, _) in std::env::vars().filter(|(n, _)| ["CLAUDE", "ANTHROPIC", "OPENAI", "CODEX"].iter().any(|p| n.starts_with(p))) {
            command.env_remove(name);
        }
        let mut child = command.args(args).arg(data).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let (send, lines) = channel();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || for line in out.lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str(&line) && send.send(value).is_err() { return }
        });
        let input = RefCell::new(child.stdin.take().unwrap());
        let wire = Self { child: RefCell::new(child), input, lines, next: Cell::new(1), read: RefCell::default(), bash };
        wire.call("subscribe", Value::Null).unwrap();
        wire
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.replace(self.next.get() + 1);
        writeln!(self.input.borrow_mut(), "{}", json!({ "id": id, "method": method, "params": params })).map_err(|e| e.to_string())?;
        loop {
            let line = self.lines.recv_timeout(Duration::from_secs(120)).map_err(|_| format!("{method} : pas de réponse"))?;
            if line["id"] == id && line["event"].is_null() {
                return if line["error"].is_null() { Ok(line["result"].clone()) } else { Err(line["error"].to_string()) };
            }
        }
    }

    fn wait(&self, task: &str) -> Result<String, String> {
        let end = Instant::now() + Duration::from_secs(600);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1500));
            let state = self.call("subscribe", Value::Null)?;
            let rows = state["tasks"].as_array().or(state["sessions"].as_array()).cloned().unwrap_or_default();
            let row = rows.iter().find(|t| t["taskId"] == task).ok_or("session absente")?;
            if matches!(row["state"].as_str(), Some("starting" | "running")) {
                continue;
            }
            let thread = self.call("harness_transcript", json!({ "taskId": task }))?;
            let entries = thread.as_array().cloned().unwrap_or_default();
            let turn = entries.iter().filter_map(|e| e["turn"].as_i64()).max().unwrap_or(0);
            if self.read.borrow().get(task) == Some(&turn) {
                continue;
            }
            self.read.borrow_mut().insert(task.into(), turn);
            let said = entries.iter().filter(|e| e["role"] == "assistant" && e["turn"] == turn).filter_map(|e| e["content"].as_array()).flatten();
            return Ok(said.filter(|b| b["type"] == "text" || b["type"] == "plan").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n\n"));
        }
        Err("trop long".into())
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        let _ = self.call("server_shutdown", Value::Null);
        let _ = self.child.borrow_mut().kill();
        let _ = self.child.borrow_mut().wait();
    }
}

impl Desk for Wire {
    fn stopped(&self) -> bool {
        false
    }
    fn start(&self, d: Departure) -> LocalBoxFuture<'static, Result<(), String>> {
        let answer = self.call("harness_start", json!({
            "taskId": d.task, "repo": d.repo, "engine": d.engine, "placement": "folder", "permissionMode": "plan", "consigne": d.text,
            "attachments": [], "extraDirectories": d.extra, "rootAttribution": 1, "offline": true, "idempotencyKey": d.key,
        }));
        let out = answer.and_then(|a| if a["offline"] == true { Ok(()) } else { Err("pas hors ligne".into()) });
        async move { out }.boxed_local()
    }
    fn answer(&self, task: &str) -> LocalBoxFuture<'static, Result<String, String>> {
        let out = self.wait(task);
        async move { out }.boxed_local()
    }
    fn again(&self, task: &str, key: String, text: String) -> LocalBoxFuture<'static, Result<(), String>> {
        let out = self.call("harness_send", json!({ "taskId": task, "consigne": text, "attachments": [], "permissionMode": "plan", "idempotencyKey": key })).map(drop);
        async move { out }.boxed_local()
    }
    fn spent(&self, task: &str) -> LocalBoxFuture<'static, Option<u64>> {
        let rows = self.call("harness_journal", json!({ "taskId": task, "kind": "budget.usage", "limit": 200 })).ok();
        let spent = rows.and_then(|rows| {
            let rows: Vec<crate::harness::JournalEvent> = rows.as_array()?.iter().filter_map(|r| {
                let mut r = r.clone();
                r.as_object_mut()?.entry("tsMs").or_insert(json!(0));
                serde_json::from_value(r).ok()
            }).collect();
            host::tokens(&rows.iter().map(|e| (e.seq, &e.payload)).collect::<Vec<_>>())
        });
        async move { spent }.boxed_local()
    }
    fn close(&self, task: &str) -> LocalBoxFuture<'static, ()> {
        let _ = self.call("harness_close", json!({ "taskId": task }));
        async {}.boxed_local()
    }
}

fn read(case: &Case, index: usize, package: &Path, bash: bool, out: &Path) -> Value {
    let root = out.join(case.name);
    let (built, head) = Built::new(root.clone(), case);
    let wire = Wire::open(package, bash, &root.join("donnees"));
    let reader = |engine: &str| Reader { engine: if engine == "claude" && wire.bash { "claude-bash".into() } else { engine.into() }, name: engine.into(), model: None };
    // Un relecteur sur deux : les deux moteurs tiennent les deux rôles.
    let (first, second) = if index % 2 == 0 { ("claude", "codex") } else { ("codex", "claude") };
    let review = Review {
        id: format!("r-{index}"), main: "desk-m".into(), pr: PrRef::github("o", "p", 7).unwrap(), repo: "/p".into(), target_ref: "main".into(), head, base: None,
        reviewer: reader(first), checker: reader(second), stage: Stage::Preparing, error: None, unchecked: None, sessions: BTreeMap::new(),
        remarks: vec![], left_out: 0, unread: vec![], rules: false, kept: vec![], started_ms: 0, ended_ms: None, tokens: None, automatic: false, pull: None,
    };
    let (began, names) = (Instant::now(), Cell::new(0));
    let done = block_on(conduct(review, &wire, &built, &BTreeSet::new(), &|| { names.set(names.get() + 1); format!("desk-corpus-{}", names.get()) }, &mut |_| Ok(true)));
    let hit = |r: &Remark| case.defect.is_some_and(|(path, start, end)| {
        let f = &r.checked.finding;
        // Le défaut se voit parfois depuis son autre bout (le lecteur du champ renommé).
        (f.path == path && f.start <= end + 2 && f.end + 2 >= start) || r.checked.finding.evidence.iter().any(|e| e.path == path && e.line + 2 >= start && e.line <= end + 2)
    });
    let shown: Vec<&Remark> = done.shown().map(|(_, r)| r).collect();
    // Une citation est exacte si les lignes de Git la contiennent : c'est ce que dit le contrôle.
    let misquoted = done.remarks.iter().filter(|r| r.checked.standing == Standing::Folded(Fold::NotQuoted)).count();
    json!({
        "case": case.name, "host": if bash { "bash" } else { "kernel" }, "reviewer": first, "stage": done.stage, "error": done.error, "unchecked": done.unchecked,
        "expected": case.defect.is_some(), "found": shown.iter().any(|r| hit(r)), "extra": shown.iter().filter(|r| !hit(r)).count(),
        "refuted": done.remarks.iter().filter(|r| r.checked.standing == Standing::Folded(Fold::Refuted)).count(), "misquoted": misquoted,
        "seconds": began.elapsed().as_secs(), "tokens": done.tokens,
        "remarks": done.remarks.iter().map(|r| json!({
            "at": format!("{}:{}-{}", r.checked.finding.path, r.checked.finding.start, r.checked.finding.end), "severity": r.checked.finding.severity,
            "title": r.checked.finding.title, "standing": r.checked.standing, "verdict": r.opinion.as_ref().map(|o| o.verdict),
        })).collect::<Vec<_>>(),
    })
}

/// Chaque défaut attendu désigne bien des lignes changées de sa PR : le corpus ne se trompe pas lui-même.
#[test]
fn le_corpus_designe_des_lignes_changees() {
    assert_eq!((CASES.iter().filter(|c| c.defect.is_some()).count(), CASES.len()), (10, 15));
    for case in CASES {
        let changed = case.files.iter().filter(|(_, old, new)| old != new).count();
        assert_eq!(changed, 1, "{}", case.name);
        if let Some((path, start, end)) = case.defect {
            let (_, old, new) = case.files.iter().find(|f| f.0 == path).unwrap();
            let lines: Vec<&str> = new.lines().collect();
            assert!(end as usize <= lines.len() && start <= end, "{}", case.name);
            assert!((start..=end).any(|n| !old.lines().any(|l| l == lines[n as usize - 1])), "{} : lignes inchangées", case.name);
        }
    }
}

#[test]
#[ignore = "vrais moteurs, consomme du quota"]
fn le_corpus_reel() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} manque"));
    let (package, out, bash) = (PathBuf::from(var("INSER_CORPUS_PACKAGE")), PathBuf::from(var("INSER_CORPUS_OUT")), var("INSER_CORPUS_HOST") == "bash");
    let only = std::env::var("INSER_CORPUS_ONLY").unwrap_or_default();
    let out = out.join(if bash { "bash" } else { "kernel" });
    let queue = std::sync::Mutex::new(CASES.iter().enumerate().filter(|(_, c)| only.is_empty() || only.split(',').any(|o| o == c.name)).collect::<Vec<_>>());
    let rows = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| for _ in 0..4 {
        scope.spawn(|| loop {
            let Some((index, case)) = queue.lock().unwrap().pop() else { return };
            let row = read(case, index, &package, bash, &out);
            println!("{row}");
            rows.lock().unwrap().push(row);
        });
    });
    let rows = rows.into_inner().unwrap();
    let sum = |f: &dyn Fn(&Value) -> usize| rows.iter().map(f).sum::<usize>();
    println!(
        "BILAN {} : {} relectures, {}/{} défauts trouvés, {} remarques en trop, {} citations fausses, {} en échec",
        if bash { "bash" } else { "kernel" }, rows.len(), sum(&|r| usize::from(r["found"] == true)), sum(&|r| usize::from(r["expected"] == true)),
        sum(&|r| r["extra"].as_u64().unwrap() as usize), sum(&|r| r["misquoted"].as_u64().unwrap() as usize), sum(&|r| usize::from(r["stage"] != "ready")),
    );
    std::fs::write(out.join("bilan.json"), serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
}
