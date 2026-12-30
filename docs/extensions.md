# Extensions (US103)

Une extension est un paquet de skills, de commandes et de serveurs MCP écrit par quelqu’un d’autre. Inser montre ce qu’elle peut faire, tu acceptes une version précise, et Kernel comme Bash chargent cette copie.

Orcharness lit, garde et charge les extensions ([`docs/agents/extensions.md`](https://github.com/makescape/orcharness/blob/main/docs/agents/extensions.md)). Inser montre la fiche et transmet l’accord. Il n’y a ni place de marché, ni code ajouté à l’interface d’Inser.

## Allumer

Les extensions sont éteintes par défaut. **Réglages › Extensions › Charger les extensions**, puis redémarrer le harness.

## Installer

1. **Adresse** : un dépôt Git (`https://…`, `ssh://…`, `git@hôte:chemin`) ou un dossier de ta machine. Au besoin, une branche, un tag, un commit ou un dossier interne. Jamais de mot de passe dans l’adresse.
2. **Lire la fiche** : rien de la source n’est lancé. La fiche montre le commit, l’empreinte, chaque commande en entier, les hôtes joints, les variables reçues, et ce qui n’est pas chargé avec sa raison.
3. **La charger dans** : tous tes projets, ou ceux que tu choisis. Aucun n’est coché d’avance. Un projet vaut pour tous ses worktrees.
4. **Installer cette version** : l’accord porte sur l’empreinte affichée. La fiche vaut une heure.

Formats lus : [Agent Plugins](https://agent-plugins.org/specification) et les emplacements par défaut de Claude Code.

## Ce qui n’est pas chargé

Les hooks, les agents déclarés, les programmes de `bin/`, et tout élément qui demande une valeur que seul Claude Code fournit. La fiche les nomme. Une skill qui lit des fichiers hors de son dossier n’est pas chargée sous Bash.

## Se servir d’une extension

- **Skills et commandes** : `/` en tête de message les propose, avec les tiennes. Le choix écrit `/skill:nom `. Le modèle ne connaît pas les commandes : toi seul les appelles.
- **Serveurs MCP** : leurs outils portent le nom `ext_{extension}_{serveur}`. Sous Bash, chaque appel demande une carte, comme pour tes propres serveurs.
- **Service qui demande un compte** : **Connexion…** sur la ligne de l’extension, puis **Se connecter**. La page du service ne s’ouvre que si tu cliques **Ouvrir dans le navigateur**. La connexion vaut pour les nouvelles sessions, sous Kernel et sous Bash. **Se déconnecter** la retire, comme le retrait de l’extension.

## Mettre à jour, éteindre, retirer

- **Chercher une mise à jour** relit la source et montre ce qui change, serveurs ajoutés d’abord. L’ancienne version sert jusqu’à ton accord. Rien ne se met à jour seul.
- **L’interrupteur** garde l’extension sans la charger. **Projets…** change sa portée.
- **Retirer…** arrête ses serveurs, puis efface sa copie, ses données et ses connexions. Un serveur a pu écrire ailleurs : Inser ne le sait pas.
- **Suspendue** : sa copie ou la liste a changé sur le disque. Elle n’est plus chargée, le fil le dit, et la page propose de la réinstaller.

## Sécurité

- Un serveur d’extension tourne **hors du bac à sable, avec tes droits**. Lis sa commande.
- Il part toujours de la copie acceptée, jamais d’un fichier du projet.
- « Code hors empreinte » : le serveur télécharge des paquets, lance un conteneur ou tourne ailleurs. L’empreinte ne couvre pas ce code.
- Une skill peut donner de mauvais ordres au modèle. La fiche ne juge pas son texte.

## Dans le code

| Fichier | Rôle |
|---|---|
| `inser-agents/src/harness/extensions.rs` | contrat et appels `harness_extension*`, `harness_catalog` |
| `inser-agents/src/store/extensions.rs` | liste, fiche, gestes, catalogue du menu `/` |
| `inser-agents/src/store/extensions/sign_in.rs` | connexion à un service distant, hors session |
| `inser-agents/src/settings/extensions.rs` | textes et refus |
| `inser-agents-settings/src/pages/extensions.rs` | la page |
| `inser-agents-settings/src/pages/flag_switch.rs` | l’interrupteur partagé avec la mémoire |
| `inser-agents-ui/src/thread/mentions.rs` | les skills dans le menu `/` |

## Essais

`D103-extension` joue le parcours sur le harness simulé. La recette réelle est la fiche `EX-01`.
