# Inser

Pour tout travail de version, d’épingle, de paquet, de tag ou de publication, appliquer les
[règles de versionnement](.claude/rules/versioning.md) et consulter [RELEASE.md](RELEASE.md).
Sur `main`, utiliser `0.0.1` à `0.0.999`, sans zéro initial. Le tag d’Inser est indépendant
du tag unique partagé par Kernel, Bash et orcli dans Orcharness.

## Validation locale

Sur Mac, tester chaque modification d’Inser dans l’application de développement avec
le vrai paquet Orcharness, d’abord Kernel puis Bash. Exécuter
`bun e2e/run.ts lance --harness réel --filtre '^M24-'`. Le scénario utilise un profil
temporaire, contrôle l’hôte RPC et son dossier, retrouve un brouillon après un aller-retour
et vérifie la persistance du choix après relance. Il n’envoie aucun message.
Pour une nouvelle épingle, refaire le parcours sans `INSER_HARNESS_PACKAGE` sur un profil
vierge. Signaler toute vérification impossible et distinguer les essais simulés.
