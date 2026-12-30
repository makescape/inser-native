# Règles de l’organisation (US105)

Un administrateur peut poser un fichier sur un ordinateur pour dire ce qu’Orcharness et Inser y font, et demander un journal de ce qui a été fait. Sans ce fichier, rien ne change.

Le format, chaque clé et le journal sont décrits par Orcharness ([`docs/agents/org-policy.md`](https://github.com/makescape/orcharness/blob/main/docs/agents/org-policy.md)). Cette page dit ce qu’Inser en fait.

## Le fichier

| Système | Chemin |
|---|---|
| macOS | `/Library/Application Support/Inser/policy.json` |
| Linux | `/etc/inser/policy.json` |
| Windows | pas encore lu |

Il appartient à `root`, comme chaque dossier au-dessus, et personne d’autre ne peut l’écrire. Aucun réglage ni aucune variable ne déplace ce chemin. `INSER_POLICY_FILE` n’existe que dans la construction d’automatisation des scénarios : une version publiée ne la lit pas.

Inser relit le fichier à chaque envoi et à chaque ouverture des réglages. Une règle retirée rend le choix sans relancer Inser ; le moteur, lui, demande un redémarrage.

## Qui applique quoi

| Clé | Appliquée par |
|---|---|
| `engines`, `maxMode`, `network`, `hostCommands`, `mcp`, `audit` | le moteur, à chaque tour. Inser montre le verrou et n’envoie pas ce qui serait refusé |
| `updates: "off"` | Inser : ni recherche, ni téléchargement, ni installation, pour lui comme pour Orcharness. Un paquet déjà là démarre ; sans paquet, il s’ajoute depuis un dossier |
| `remote: "off"` | Inser : aucun accès ouvert, aucune invitation, aucun lien, pas de contrôle par MCP. Un accès laissé ouvert ne se rouvre pas |

## Ce que tu vois

- **Réglages › Règles de l’organisation** : l’organisation, les règles, l’empreinte du fichier, le journal d’audit et son export. La page s’ouvre sans moteur.
- **Un choix verrouillé** garde sa place, avec un cadenas. Il reste atteignable au clavier et dit « Réglé par … ».
- **Un fil resté au-dessus de la règle** se lit. Il propose « Repasser en Auto ». Ton choix n’est pas réécrit : il revient quand la règle part.
- **Yolo verrouillé** n’approuve aucune carte en attente.

Le mode porte le même nom sous Kernel et sous Bash, pas le même effet : Yolo sort du bac à sable sous Kernel et y reste sous Bash. La règle vaut pour les deux.

## Quand aucun tour ne part

| Phrase | Ce qu’il faut faire |
|---|---|
| Règles de l’organisation illisibles (clé) | contacter l’administrateur. Les fils se lisent encore ; mises à jour et accès sont fermés |
| Les règles ont changé | redémarrer le moteur, depuis la page |
| Ce moteur ignore les règles | mettre Orcharness à jour : une version d’avant les règles ne reçoit rien sur cet ordinateur |
| Le journal d’audit ne s’écrit pas | libérer de la place, ou contacter l’administrateur |

Un hôte joint par SSH suit les règles de son ordinateur, pas celles d’ici. S’il refuse, Inser dit seulement que le serveur SSH a refusé.

## Journal d’audit

Il note des actions, jamais un message, un titre ou une commande. Inser y ajoute les siennes, avant qu’elles aient lieu : accès ouvert, code créé, lien partagé, export, recherche et installation d’une mise à jour.

- Si le journal ne s’écrit pas, l’action n’a pas lieu. Fermer un accès, retirer un appareil ou révoquer un lien aboutit toujours.
- Sans moteur, aucun accès ne s’ouvre et rien ne s’exporte. Une mise à jour a lieu quand même, sans ligne : elle peut réparer le moteur.
- Les recherches de mise à jour qu’Inser fait seul en arrière-plan, et la réouverture au lancement d’un accès déjà noté, n’ont pas de ligne.

**Exporter…** écrit les lignes telles quelles, puis une dernière qui les compte et répète la dernière empreinte. Le fichier n’est lisible que par toi. `orcli audit verify` le compare au journal.

Une ligne retirée se voit en comparant deux exports. Avant le premier, rien ne le prouve.

## Limites

- Ces règles tiennent Orcharness et Inser, pas l’ordinateur. Le même utilisateur peut lancer `claude`, `codex` ou sa propre construction dans un terminal.
- Un abonnement personnel et un abonnement d’entreprise chez le même fournisseur ne se distinguent pas.
- Le journal appartient à l’utilisateur sur son disque : il peut l’effacer. Seul un export gardé ailleurs le montre.
- Avec `mcp`, les serveurs tenus par Inser sont refusés aussi, navigateur piloté par l’agent compris.
- Le journal dit qu’une action vient d’un appareil associé ou d’un client MCP parce qu’Inser le déclare : le moteur ne peut pas le vérifier.
- `network` tient les commandes des agents et la recherche des moteurs. La dictée et la lecture par un service en ligne, choisies dans **Réglages › Voix**, n’y sont pas soumises.

## Dans le code

| Fichier | Rôle |
|---|---|
| `inser-core/src/policy.rs` | lecture du fichier, types, refus des mises à jour et des accès |
| `inser-core/src/policy/cases.json` | la table de cas d’Orcharness, copiée par `tools/orcharness-contract.sh --sync` |
| `inser-agents/src/harness/policy.rs` | appels `harness_policy` et `harness_audit` |
| `inser-agents/src/store/policy.rs` | état des règles, verrous, dernier contrôle avant un envoi |
| `inser-agents/src/settings/policy.rs` | textes et traduction des refus `policy:` |
| `inser-agents-settings/src/pages/policy.rs` | la page |

Le moteur annonce `policyProtocol` et l’empreinte qu’il a lue. Inser compare cette empreinte à celle du fichier : différentes, l’envoi attend le redémarrage.

## Essais

`D105-regles-organisation` et `D108-regles-organisation-anglais` jouent le parcours sur le harness simulé, avec des règles dans le dossier du scénario. Ils prouvent l’écran, pas le contrôle : un vrai moteur ne lit que le chemin de l’administrateur.
