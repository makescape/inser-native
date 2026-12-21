# Étude · Préparer et vérifier les environnements

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

Le [démarrage](../../../../crates/inser-agents/src/harness/contract.rs#L172-L202) cible un dossier, alors que le contrat de l’hôte (archive Orcharness `v0.6.1:rpc/src/session.rs#L625-L644`) admet des dossiers supplémentaires. Les [terminaux de session](../../../../crates/inser-agents/src/review/terminals.rs#L1-L13) possèdent déjà leur cycle de fermeture. La [détection de serveurs](../../../../crates/inser-core/src/session_panel.rs#L249-L261) est limitée sur Mac. Les [outils de revue](../../../../crates/inser-agents/src/review/home.rs#L13-L38) et les [images](../../../../crates/inser-agents-ui/src/thread/images.rs) sont des points d’intégration.

## Arbitrages et hypothèses

- **US19** — [T3 Code](https://t3.codes/docs/multi-repo-projects) attribue des worktrees et PR par dépôt. [Synara](https://www.trysynara.com/docs/features/multiple-folders) prévient que des dossiers secondaires peuvent rester en accès direct. [Paradev](https://docs.paradev.com/workspaces) décrit son cas cloud. Vérifier chaque racine et isoler la portée de son accord. Un dossier ajouté ne garantit aucune isolation Git.
- **US20 et US21** — Reprendre l’idée de [définitions de projet T3 Code](https://t3.codes/docs/t3-json) et [du cycle de vie Paradev](https://docs.paradev.com/setup-teardown-scripts). La proposition `.inser/actions.json` concerne les commandes d’équipe. Les accords restent sur la machine. [Synara](https://www.trysynara.com/docs/workflows/worktrees) invite à contrôler les travaux en cours avant nettoyage. Le Kernel (archive Orcharness `v0.6.1:kernel/host/src/sessions.rs#L1597-L1620`) retient une copie encore ouverte.
- **US22 à US24** — Commencer par [l’attribution du serveur](https://docs.paradev.com/ports). L’ouverture externe est un incrément utilisable. La [sélection d’un élément](https://t3.codes/docs/browser) et les [diagnostics Synara](https://www.trysynara.com/docs/workflows/browser-verification) exigent un rendu contrôlé. Prototyper un processus séparé avec une surface GPUI avant toute dépendance. Le plafond de 30 secondes est une hypothèse Inser pour limiter mémoire et taille des clips.
- **US25 et US26** — Distinguer une [capture de fenêtre](https://t3.codes/docs/snap-shot), la [réservation d’un simulateur](https://www.trysynara.com/docs/features/ios-simulator) et un [pilote natif distinct](https://docs.paradev.com/computer). Ne pas convertir le [pilote E2E](../../../../e2e/README.md) en fonctionnalité utilisateur. La prise en charge d’un appareil physique reste hors du premier périmètre.

## Vérification qui conditionne la livraison

Faire échouer l’attribution d’un port ambigu, une suppression après apparition d’un fichier, la capture sans consentement et une double réservation. Refuser toute solution navigateur qui imposerait une webview dans Inser natif ou une dépendance JavaScript au client.

## US23 et T116 · Mesure sur le bureau

Le [moteur sans fenêtre de Chromium](https://developer.chrome.com/docs/automation-and-testing/headless)
déjà installé sur la machine de recette a servi à la [vérification locale](../../../apercu-session.md).
Un onglet dispose de son processus, de son profil éphémère et de ses tubes privés.
Le client GPUI affiche le rendu et relaie les entrées. L’essai sous macOS arm64
couvre deux formulaires indépendants, la navigation, le défilement, la reprise et
la fermeture sans arrêt des deux serveurs. La distribution mesurée occupe
environ 206 Mio sur disque pour cette architecture. Les processus sont distincts
et leur mémoire dépend de la page. Aucun moteur n’est inclus dans le paquet
d’Inser. L’absence de moteur compatible laisse l’ouverture externe explicite.
