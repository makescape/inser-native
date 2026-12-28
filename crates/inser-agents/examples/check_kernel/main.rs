//! Contrôle de distribution sur Apple Silicon. Vrai paquet épinglé, daemon et RPC,
//! programme Codex déterministe sans compte. L'enfant n'hérite d'aucune variable du profil.

mod engine;
mod second_fixture;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use std::{env, fs};

use anyhow::{Context, Result, anyhow, bail, ensure};
use futures::executor::block_on;
use inser_agents::harness::core::{CoreTransport, harness_package, stop_harness};
use inser_agents::harness::*;
use inser_core::{
    Core, Paths,
    harness::{HarnessKind, KERNEL_BUILD, RelayAccount, is_account_refusal},
};

const BEFORE: &str = "MODE_TEST=0\n";
const AFTER: &str = "MODE_TEST=1\n";
const EXTERNAL: &str = "USER_EDIT=1\n";

fn main() -> Result<()> {
    let exe = env::current_exe()?;
    if exe.file_name() == Some(OsStr::new("codex")) {
        return engine::run();
    }
    if exe.file_name() == Some(OsStr::new(second_fixture::BRIDGE_NAME)) {
        return second_fixture::run_claude_sdk();
    }
    ensure!(cfg!(all(target_os = "macos", target_arch = "aarch64")), "Ce contrôle nécessite un Mac Apple Silicon.");
    if env::args_os().nth(1).as_deref() == Some(OsStr::new("--isolated")) {
        let home = env::current_dir()?;
        ensure!(home.file_name().and_then(OsStr::to_str).is_some_and(|s| s.starts_with("inser-kernel-check-")));
        ensure!(env::var_os("HOME").as_deref() == Some(home.as_os_str()));
        ensure!(env::var_os("ORCHARNESS_KERNEL_CODEX").as_deref() == Some(home.join("bin/codex").as_os_str()));
        return isolated(&home);
    }

    let tmp = tempfile::Builder::new().prefix("inser-kernel-check-").tempdir()?;
    let home = tmp.path().canonicalize()?;
    let bin = home.join("bin");
    fs::create_dir(&bin)?;
    let fixture = bin.join("codex");
    fs::copy(&exe, &fixture)?;
    let path =
        env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin"), Path::new("/usr/sbin"), Path::new("/sbin")])?;
    let mut child = Command::new(&exe)
        .arg("--isolated")
        .current_dir(&home)
        .env_clear()
        .env("PATH", path)
        .env("LANG", "en_US.UTF-8")
        .env("HOME", &home)
        .env("CFFIXED_USER_HOME", &home)
        .env("TMPDIR", &home)
        .env("INSER_DATA_DIR", home.join("profile"))
        .env("ORCHARNESS_KERNEL_CODEX", &fixture)
        .env("ORCHARNESS_KERNEL_DATA", home.join("kernel"))
        .env("ORCHARNESS_BASH_DATA", home.join("shell"))
        .env("CLAUDE_CONFIG_DIR", home.join("claude"))
        .env("CODEX_HOME", home.join("engine"))
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Échec du contrôle du Kernel ({status}).");
            return Ok(());
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            bail!("Le contrôle du Kernel a dépassé quatre minutes.");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn isolated(home: &Path) -> Result<()> {
    let core = Arc::new(
        Core::new(Paths { data_dir: Some(home.join("data")), local_data_dir: Some(home.join("local")) })
            .map_err(|e| anyhow!(e.to_string()))?,
    );
    let result = block_on(check(&core, home));
    let stopped = block_on(stop_harness(&core));
    core.shutdown();
    result?;
    stopped.map_err(anyhow::Error::msg)
}

async fn check(core: &Arc<Core>, home: &Path) -> Result<()> {
    let package = harness_package(core).await.map_err(anyhow::Error::msg)?;
    ensure!(package.build == KERNEL_BUILD, "Version inattendue du Kernel.");
    let client = HarnessClient::new(CoreTransport::new(core.clone()));
    let (tx, rx) = mpsc::channel();
    let sub = client
        .subscribe(Arc::new(move |event| {
            let _ = tx.send(event);
        }))
        .await
        .map_err(anyhow::Error::msg)?;
    let status = client.harness_status().await.map_err(anyhow::Error::msg)?;
    ensure!(status.rpc_protocol == Some(4) && status.card_write_diff_protocol == Some(1));
    ensure!(PathBuf::from(status.data_dir.context("Profil du Kernel absent")?).canonicalize()? == home.join("kernel"));
    ensure!(client.sessions().await.map_err(anyhow::Error::msg)?.is_empty());
    println!("Kernel {KERNEL_BUILD}, RPC 4, profil neuf.");
    let mut tasks = Vec::new();
    for case in [Case::Ordinary, Case::Allow, Case::Deny, Case::Changed, Case::Stop] {
        let repo = home.join(format!("project-{}", tasks.len()));
        let id = scenario(case, &repo, &client, &rx).await.with_context(|| format!("{case:?}"))?;
        tasks.push(id);
        println!("{case:?} OK");
    }
    sub.unsubscribe();
    stop_harness(core).await.map_err(anyhow::Error::msg)?;
    let _next = client.subscribe(Arc::new(|_| {})).await.map_err(anyhow::Error::msg)?;
    let sessions = client.sessions().await.map_err(anyhow::Error::msg)?;
    ensure!(sessions.len() == tasks.len() && tasks.iter().all(|id| sessions.iter().any(|s| s.task_id == *id)));
    for (n, id) in tasks.iter().enumerate() {
        let call = JournalCall { limit: 10, task_id: Some(id.clone()), kind: Some("turn.started".into()), ..Default::default() };
        let started = client.journal(call).await.map_err(anyhow::Error::msg)?;
        ensure!(started.len() == if n + 1 == tasks.len() { 2 } else { 1 }, "Nombre de tours incorrect après redémarrage.");
    }
    println!("Les cinq sessions et les six tours sont conservés après redémarrage.");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Case {
    Ordinary,
    Allow,
    Deny,
    Changed,
    Stop,
}

async fn scenario(case: Case, repo: &Path, client: &HarnessClient, rx: &mpsc::Receiver<HarnessEvent>) -> Result<String> {
    fs::create_dir(repo)?;
    let file = repo.join(if case == Case::Ordinary { "example.txt" } else { ".env" });
    fs::write(&file, BEFORE)?;
    let id = fresh_task_id();
    let prompt = match case {
        Case::Stop => "WAIT_TEST",
        Case::Ordinary => "PLAIN_TEST",
        _ => "Edit the example.",
    };
    let task = StartCall {
        consigne: prompt.into(),
        attachments: vec![],
        model: None,
        effort: None,
        fast: None,
        task_id: id.clone(),
        repo: repo.to_string_lossy().into_owned(),
        engine: "codex".into(),
        account: None,
        instance: None,
        placement: Placement::Folder,
        permission_mode: PermissionMode::Auto,
        workers: None,
        system: None,
        system_digest: None,
        origin: None,
        // Un contrôle sans personne devant : rien ne répond aux cartes.
        attended: None,
    };
    client.start(task).await.map_err(anyhow::Error::msg)?;
    let retry = SendCall {
        task_id: id.clone(),
        idempotency_key: Some("inser-test-turn-2".into()),
        turn: TurnFields { consigne: "Edit after stop.".into(), ..Default::default() },
        ..Default::default()
    };
    let until = Instant::now() + Duration::from_secs(30);
    let (mut stop, mut resumed, mut cards) = (false, false, 0);
    loop {
        let event = rx.recv_timeout(until.saturating_duration_since(Instant::now()))?;
        let update = match event {
            HarnessEvent::Lost => bail!("Arrêt inattendu du Kernel."),
            HarnessEvent::Update(update) => update,
            _ => continue,
        };
        match update {
            Update::Card { card } if card.task_id == id => {
                ensure!(case != Case::Ordinary && cards == 0 && card.name == "fs.write");
                cards += 1;
                answer(case, &file, &card.id, client).await?;
            }
            Update::Entries { task_id, entries, .. } if task_id == id && case == Case::Stop && !stop => {
                if entries.iter().flat_map(|e| &e.content).any(|b| b.message_text() == Some("Waiting for stop.")) {
                    // La cible périmée ne doit ni interrompre ni lancer un nouveau tour.
                    for (expected_turn, expected) in [(2, SteerStatus::Unavailable), (1, SteerStatus::Steered)] {
                        let call = SteerTurn { task_id: id.clone(), expected_turn, text: "Keep the public API.".into(), origin: None };
                        let got = client.steer(call).await.map_err(anyhow::Error::msg)?;
                        ensure!(got.status == expected, "Guidage du tour {expected_turn} : {:?}", got.status);
                    }
                    let query = JournalCall { task_id: Some(id.clone()), limit: 10, kind: Some("turn.steered".into()), ..Default::default() };
                    let accepted = client.journal(query).await.map_err(anyhow::Error::msg)?;
                    ensure!(accepted.len() == 1 && accepted[0].turn == Some(1), "Le guidage doit atteindre une seule fois le tour 1.");
                    println!("Guidage OK, tour 2 refusé, tour 1 guidé une fois.");
                    ensure!(client.stop(TaskCall::new(&id)).await.map_err(anyhow::Error::msg)?);
                    stop = true;
                }
            }
            Update::Status { task_id, state, error } if task_id == id => {
                if matches!(state, TaskState::Failed | TaskState::Closed) {
                    bail!("Tour interrompu de façon inattendue ({})", error.as_deref().unwrap_or("aucun détail"));
                }
                if state == TaskState::Idle {
                    if case == Case::Stop && !resumed {
                        ensure!(stop && cards == 0 && error.is_some());
                        ensure!(fs::read_to_string(&file)? == BEFORE);
                        // Le programme isolé sert le compte principal. Un relais confirmé
                        // sur le CLI déconnecté n'a pas le droit de s'y rabattre.
                        let refused = relay(client, &retry, "cli").await;
                        ensure!(
                            matches!(refused, Err(ref e) if is_account_refusal(e)),
                            "Le relais sur un autre compte aurait dû être refusé."
                        );
                        // Le solde peut changer entre l'accord de l'utilisateur et la reprise.
                        let exhausted = repo.parent().context("Projet de test hors du profil")?.join("bin/quota-exhausted");
                        fs::write(&exhausted, "")?;
                        let refused = relay(client, &retry, "default").await;
                        ensure!(
                            matches!(refused, Err(ref e) if is_account_refusal(e) && e.contains("quota")),
                            "Le relais sur un compte épuisé aurait dû être refusé."
                        );
                        fs::remove_file(exhausted)?;
                        ensure!(fs::read_to_string(&file)? == BEFORE);
                        relay(client, &retry, "default").await.map_err(anyhow::Error::msg)?;
                        resumed = true;
                    } else {
                        ensure!(error.is_none(), "Erreur à la fin du tour.");
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    ensure!(cards == usize::from(case != Case::Ordinary));
    let expected = match case {
        Case::Changed => EXTERNAL,
        Case::Deny => BEFORE,
        _ => AFTER,
    };
    ensure!(fs::read_to_string(&file)? == expected, "Contenu du fichier inattendu.");
    if case == Case::Stop {
        relay(client, &retry, "default").await.map_err(anyhow::Error::msg)?;
    }
    Ok(id)
}

async fn relay(client: &HarnessClient, retry: &SendCall, account: &str) -> Result<(), String> {
    let to = RelayAccount {
        kind: HarnessKind::Kernel,
        engine: "codex".into(),
        provider: "chatgpt".into(),
        account: Some(account.into()),
    };
    let call = SendCall { engine: Some(to.engine.clone()), account: to.account.clone(), ..retry.clone() };
    client.transport().relay("harness_send", serde_json::json!(call), to).await.map(|_| ())
}

async fn answer(case: Case, file: &Path, id: &str, client: &HarnessClient) -> Result<()> {
    let preview = client.card_write_diff(id).await.map_err(anyhow::Error::msg)?;
    let Some(CardWriteDiff::Text { diff, truncated: false }) = preview else { bail!("Aperçu incomplet.") };
    ensure!(diff.contains("-MODE_TEST=0\n+MODE_TEST=1\n"));
    ensure!(fs::read_to_string(file)? == BEFORE);
    let reply = |decision| client.answer(AnswerCall { root_id: None, card_id: id.to_owned(), decision, scope: Scope::Once });
    if case == Case::Changed {
        fs::write(file, EXTERNAL)?;
        let result = reply(AnswerDecision::Allow).await;
        ensure!(matches!(result, Err(ref e) if e.contains("file changed")), "L'accord périmé aurait dû être bloqué.");
        ensure!(fs::read_to_string(file)? == EXTERNAL);
    }
    let deny = matches!(case, Case::Deny | Case::Changed);
    reply(if deny { AnswerDecision::Deny } else { AnswerDecision::Allow }).await.map_err(anyhow::Error::msg)
}
