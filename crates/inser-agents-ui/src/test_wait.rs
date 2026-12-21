//! Attentes des tests (US50, AC-50.1). Une attente qui dépend d'un autre fil (runtime de `Core`,
//! moteur d'aperçu, processus réel) attend sa condition jusqu'à [`PATIENCE`] : une borne qui ne
//! sépare que « lent » de « jamais », jamais une mesure de vitesse. Une assertion d'absence garde
//! sa durée ; un délai du produit testé reste celui du produit. Même règle qu'`inser-core`.

use std::time::{Duration, Instant};

/// La borne commune des attentes de test de ce crate.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);

/// Interroge `done` toutes les `step` jusqu'à ce qu'il réponde vrai ; `false` après [`PATIENCE`].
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
