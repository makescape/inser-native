# Versionnement d’Inser sur main

- La série commence à `0.0.1` et finit à `0.0.999`. Le dernier nombre comporte un à trois chiffres, sans zéro initial. Incrémenter d’une unité par livraison, y compris de `0.0.9` à `0.0.10` et de `0.0.99` à `0.0.100`. À `0.0.999`, attendre une décision explicite pour changer de série.
- Sur `main`, garder un commit cohérent par changement intégré. La version de `[workspace.package]` dans `Cargo.toml`, les membres locaux de `Cargo.lock` et `packaging/Packager.toml` doivent correspondre. Les métadonnées `+dev` et `+<révision>` servent à identifier la compilation. Le nom de l’application reste **Inser**.
- Pour une livraison d’Inser seul, vérifier `bun scripts-release.ts bump dev --dry-run` puis lancer `bun scripts-release.ts bump dev` une seule fois. Pour avancer les deux dépôts depuis la même version, lancer les deux commandes depuis Orcharness avec `--inser ../inser-native` et éviter un second incrément côté Inser.
- Dans `makescape/orcharness`, **un seul tag signé** `v0.0.X` réunit Kernel, Bash, orcli, le pont Claude et la crate RPC. Le numéro de protocole réseau évolue indépendamment. Le dépôt historique orcli ne publie plus de version.
- Inser publie sa propre préversion GitHub sous un tag signé `v0.0.X` dans `makescape/inser-native`. Si l’épingle du moteur change, publier Orcharness en premier. Vérifier la révision, le protocole, les tailles, les empreintes des archives et la reprise avant d’inscrire l’épingle. Valider les tests, le contrat RPC et la compilation sur la révision propre d’Inser.
- Garder les préversions hors des catalogues Stable et Dernière. Une signature ad hoc reste locale. Conserver les profils existants. Ne jamais déplacer un tag publié ou remplacer ses fichiers. Corriger à la version suivante. La suppression des anciennes séries était une opération ponctuelle.

Voir la [procédure de livraison](../../RELEASE.md).
