# Vérifier le contrat RPC d’Orcharness

Depuis la racine d’Inser, la commande suivante lance les mêmes tests que la CI Linux.
Elle utilise le transport simulé et ne démarre aucun daemon.

```sh
sh tools/orcharness-contract.sh --check
```

Le test Rust `cargo test --locked -p inser-agents --lib harness::drift_tests::` vérifie
toujours [l’extrait local](../crates/inser-agents/src/harness/drift_tests/orcharness.json).
S’il manque ou ne se lit plus, le contrôle échoue. Il compare les noms transmis par
`client.rs`, ses modules MCP, `release.rs` et `inser-core/src/harness/mod.rs` au contrat
RPC 4. Le numéro de protocole seul ne garantit pas la présence des méthodes. Par exemple,
le contrat 0.6.1 n’offre ni `harness_mcp_gateway` ni `harness_engine_account_home`.

Les alias des réglages sont contrôlés sous leurs noms transmis. Les deux commandes
`harness_mcp_serve` et `harness_mcp_reply` appartiennent à Bash. Les exceptions des anciens
protocoles et les commandes locales restent explicites dans
[drift_tests.rs](../crates/inser-agents/src/harness/drift_tests.rs).

La colonne `works` du Kernel désigne les méthodes susceptibles de démarrer ou modifier
un travail pendant un arrêt. Un client en lecture seule ne doit y avoir accès dans
aucun cas. Le service Inser réserve aussi certaines commandes classées `reads` au client
écrivain. Le test confronte cette liste bornée à `service::is_mutation`. Pour les objets
énumérés dans `TYPES`, il vérifie les noms de champs, leur présence obligatoire ou
facultative et les valeurs nulles possibles. Il contrôle aussi la lecture des réponses
d’usage RPC 4 antérieures à `costEstimated`.

## Comparer avec les sources puis actualiser l’extrait

Lorsqu’il existe, le dépôt voisin `../orcharness` ou, à défaut, `../termorcharness`
est comparé à l’extrait. Un chemin explicite est prioritaire, dans l’ordre
`ORCHARNESS_DIR`, puis `TERMORCHARNESS_DIR`. Tout dépôt sélectionné doit être complet.

```sh
export ORCHARNESS_DIR="$(cd ../orcharness && pwd)"
sh tools/orcharness-contract.sh --check
```

Le contrôle confronte l’union `HarnessMethod` générée dans
`packages/harness-client/src/contract.ts` à la table `METHODS` de `rpc/src/methods.rs`.
Il vérifie aussi le dispatch de `bash/src/daemon.rs` et l’égalité octet par octet de
`crates/inser-core/src/openai-prices.json` avec la source d’Orcharness
`kernel/core/src/harness/budget/openai-prices.json`.

Après examen du changement, adapter les appels et les types concernés. Si les tarifs
ont changé, recopier la grille canonique avant la synchronisation. Cette commande
contrôle les sources, remplace uniquement l’extrait local puis rejoue les tests.

```sh
sh tools/orcharness-contract.sh --sync
git diff -- crates/inser-agents/src/harness/drift_tests/orcharness.json
```

L’extrait est une sélection et une reformulation des déclarations d’[Orcharness](https://github.com/makescape/orcharness),
Copyright 2026 Makescape, sous [licence Apache 2.0](../assets/licenses/LICENSE-APACHE).
Il sert aux tests. L’archive du Kernel téléchargée par l’application conserve sa propre
épingle et ses contrôles d’intégrité.
