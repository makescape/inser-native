# Inser

Pour tout travail de version, d’épingle, de paquet, de tag ou de publication, appliquer les
[règles de versionnement](.claude/rules/versioning.md) et consulter [RELEASE.md](RELEASE.md).
Inser et Orcharness portent toujours le même numéro, tag et release compris, de `0.1.5` à `0.1.999`.
Le numéro se change depuis Orcharness, pour les deux dépôts à la fois.

## Correction d’un bug

Créer ou retrouver l’US dans le projet DEV-INS via le MCP OpenTrack. Décrire le contexte,
les étapes de reproduction, le résultat attendu et le résultat observé. Joindre si possible
des captures du profil de test sans données privées. Reproduire avant de corriger.

Vérifier le parcours dans Inser avec `mcp-app-desktop` sur un profil isolé. Pour un parcours
LLM, utiliser le vrai moteur avec consommation réelle, sans mock. Consigner dans l’US la
cause établie, les limites du diagnostic, le correctif et les résultats des essais. Après
le push autorisé, vérifier le commit distant, le lier dans l’US et clôturer celle-ci.

## Validation locale

Sur Mac, tester chaque modification d’Inser dans l’application de développement avec
le vrai paquet Orcharness, d’abord Kernel puis Bash. Exécuter
`bun e2e/run.ts lance --harness réel --filtre '^M24-'`. Le scénario utilise un profil
temporaire, contrôle l’hôte RPC et son dossier, retrouve un brouillon après un aller-retour
et vérifie la persistance du choix après relance. Il n’envoie aucun message.
Pour une nouvelle épingle, refaire le parcours sans `INSER_HARNESS_PACKAGE` sur un profil
vierge. Signaler toute vérification impossible. M24 ne remplace pas un essai du parcours LLM.
