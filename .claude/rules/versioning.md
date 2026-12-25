# Versionnement commun d’Inser et d’Orcharness

- **Un seul numéro pour les deux dépôts.** Inser et Orcharness (Kernel, Bash, orcli, le pont Claude et la crate RPC) portent toujours la même version, le même tag signé `v0.1.X` et une release chacun. Une livraison concerne les deux, même si un seul a changé.
- La série commence à `0.1.5` et finit à `0.1.999`. Inser avait déjà publié `0.1.0` à `0.1.4`. Le dernier nombre s’écrit sans zéro initial et avance d’une unité par livraison, y compris de `0.1.9` à `0.1.10` et de `0.1.99` à `0.1.100`. À `0.1.999`, attendre une décision explicite pour changer de série.
- Changer le numéro depuis Orcharness, pour les deux dépôts à la fois : `bun scripts-release.ts bump dev --inser ../inser-native --dry-run`, puis la même commande sans `--dry-run`, une seule fois. Si les deux arbres n’ont pas le même numéro, donner le numéro voulu à la place de `dev`.
- Livrer dans cet ordre : publier Orcharness, inscrire son épingle dans Inser, publier Inser. `publish` et le workflow Linux refusent une épingle dont le numéro diffère de celui d’Inser. Vérifier la révision, le protocole, les tailles, les empreintes des archives et la reprise avant d’inscrire l’épingle. Valider les tests, le contrat RPC et la compilation sur la révision propre d’Inser.
- Sur `main`, garder un commit cohérent par changement intégré. La version de `[workspace.package]` dans `Cargo.toml`, les membres locaux de `Cargo.lock` et `packaging/Packager.toml` doivent correspondre. Les métadonnées `+dev` et `+<révision>` identifient la compilation. Le numéro de protocole réseau évolue indépendamment. Le nom de l’application reste **Inser**.
- Une signature ad hoc reste locale et hors des catalogues Stable et Dernière. Conserver les profils existants. Ne jamais déplacer un tag publié ou remplacer ses fichiers. Corriger à la version suivante.

Voir la [procédure de livraison](../../RELEASE.md).
