//! Attentes des tests (US50, AC-50.1). Une attente qui dépend d'un autre fil, d'une autre tâche ou
//! d'un processus réel attend sa condition jusqu'à [`PATIENCE`] : une borne qui ne sépare que
//! « lent » de « jamais », jamais une mesure de vitesse. Sous charge, une condition atteinte en 6 s
//! n'est pas un défaut ; une condition jamais atteinte échoue toujours, seulement plus tard.
//!
//! Hors de cette règle, et à garder telles quelles : une assertion d'absence (« rien ne se passe
//! pendant X ») garde sa durée, et un délai du produit testé reste celui du produit.

use std::time::{Duration, Instant};

/// La borne commune des attentes de test de ce crate.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);

/// Interroge `done` toutes les `step` jusqu'à ce qu'il réponde vrai ; `false` après [`PATIENCE`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn until(step: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(step);
    }
}

/// [`until`] dans une tâche : l'attente rend la main au runtime entre deux essais.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn until_async(step: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(step).await;
    }
}
