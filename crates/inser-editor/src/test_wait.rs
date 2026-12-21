//! Attentes des tests (US50, AC-50.1). Une attente qui dépend d'un autre fil (runtime de `Core`)
//! attend sa condition jusqu'à [`PATIENCE`] : une borne qui ne sépare que « lent » de « jamais »,
//! jamais une mesure de vitesse. Une assertion d'absence garde sa durée ; un délai du produit testé
//! reste celui du produit. Même règle qu'`inser-core`.

use std::time::Duration;

/// La borne commune des attentes de test de ce crate.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);
