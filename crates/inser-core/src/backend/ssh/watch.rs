//! Surveillance distante par relevés successifs.
//!
//! Pas d'inotify à distance sans agent : on relève l'arbre (`find`) et on
//! compare. Pour ménager le serveur, chaque tour ne rapatrie qu'une empreinte
//! (`cksum` du relevé) ; le relevé complet n'est transféré que si elle change.
//! L'intervalle s'adapte au coût du relevé (10 fois sa durée, entre 2 et 30 s).

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::parse::{self, Snapshot, ROOT_MISSING_CODE};
use super::{quote, root_missing, Session};
use crate::i18n::tr;
use crate::backend::local_watch::keep_parts;
use crate::backend::{BackendError, CancelToken, Result, WatchEvent, WatchHandle, WatchSink};

const MIN_INTERVAL: Duration = Duration::from_secs(2);
const MAX_INTERVAL: Duration = Duration::from_secs(30);
/// Au-delà, le relevé détaillé coûte trop : on ne garde que l'empreinte et
/// on demande de tout revoir quand elle change.
const MAX_ENTRIES: usize = 200_000;
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) struct SshWatch {
    task: JoinHandle<()>,
}

impl WatchHandle for SshWatch {}

impl Drop for SshWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run_snapshot(session: &Session, root: &str, mode: &str) -> Result<Vec<u8>> {
    let command = quote::sh_script(parse::SNAPSHOT_SCRIPT, &[root, mode])?;
    let mut data = Vec::new();
    let out = session
        .run(command, None, &CancelToken::default(), Some(SNAPSHOT_TIMEOUT), &mut |chunk| {
            data.extend_from_slice(chunk);
            true
        })
        .await?;
    if out.code == Some(ROOT_MISSING_CODE) {
        return Err(root_missing(root));
    }
    if out.timed_out {
        return Err(BackendError::Other(tr("Remote scan took too long", "relevé distant trop long").into()));
    }
    Ok(data)
}

/// Relevé détaillé, ou `None` s'il est trop gros pour être comparé.
async fn detailed(session: &Session, root: &str) -> Result<Option<Snapshot>> {
    let data = run_snapshot(session, root, "list").await?;
    let snapshot = parse::parse_snapshot(&data);
    Ok((snapshot.0.len() <= MAX_ENTRIES).then_some(snapshot))
}

fn absolute(root: &str, rel: &str) -> String {
    format!("{}/{rel}", root.trim_end_matches('/'))
}

pub(super) async fn start(
    session: Arc<Session>,
    root: String,
    sink: Arc<dyn WatchSink>,
) -> Result<SshWatch> {
    // Relevés initiaux avant de rendre la main : un changement fait juste
    // après l'appel est vu au tour suivant.
    let mut sum = run_snapshot(&session, &root, "sum").await?;
    let mut previous = detailed(&session, &root).await?;
    let runtime = session.runtime.clone();
    let task = runtime.spawn(async move {
        let mut interval = MIN_INTERVAL;
        loop {
            tokio::time::sleep(interval).await;
            let started = Instant::now();
            let Ok(next_sum) = run_snapshot(&session, &root, "sum").await else {
                // Connexion perdue ou dossier supprimé : la surveillance s'arrête,
                // l'interface relancera après reconnexion.
                return;
            };
            if next_sum != sum {
                sum = next_sum;
                let event = match (&previous, detailed(&session, &root).await) {
                    (Some(before), Ok(Some(after))) => {
                        let paths: Vec<String> = parse::diff(before, &after)
                            .into_iter()
                            .filter(|rel| {
                                let parts: Vec<String> = rel.split('/').map(str::to_string).collect();
                                keep_parts(&parts)
                            })
                            .map(|rel| absolute(&root, &rel))
                            .collect();
                        previous = Some(after);
                        (!paths.is_empty()).then_some(WatchEvent { paths, rescan: false })
                    }
                    (_, Ok(after)) => {
                        previous = after;
                        Some(WatchEvent { paths: Vec::new(), rescan: true })
                    }
                    (_, Err(_)) => return,
                };
                if let Some(event) = event {
                    sink.event(event);
                }
            }
            interval = (started.elapsed() * 10).clamp(MIN_INTERVAL, MAX_INTERVAL);
        }
    });
    Ok(SshWatch { task })
}

#[cfg(test)]
mod tests {
    use super::absolute;

    #[test]
    fn absolute_paths_are_posix() {
        assert_eq!(absolute("/home/u/p", "a/b.rs"), "/home/u/p/a/b.rs");
        assert_eq!(absolute("/home/u/p/", "a"), "/home/u/p/a");
        assert_eq!(absolute("/", "etc"), "/etc");
    }
}
