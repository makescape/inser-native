# Extensions (US103)

Une extension est un paquet de skills, de commandes, de serveurs MCP et de hooks écrit par quelqu’un d’autre. Inser montre ce qu’elle peut faire, tu acceptes une version précise, et Kernel comme Bash chargent cette copie.

Orcharness lit, garde et charge les extensions ([`docs/agents/extensions.md`](https://github.com/makescape/orcharness/blob/main/docs/agents/extensions.md)). Inser montre la fiche et transmet l’accord. Il n’y a ni place de marché, ni code ajouté à l’interface d’Inser.

## Allumer

Les extensions sont éteintes par défaut. **Réglages › Extensions › Charger les extensions**, puis redémarrer le harness.

## Installer

1. **Adresse** : un dépôt Git (`https://…`, `ssh://…`, `git@hôte:chemin`) ou un dossier de ta machine. Au besoin, une branche, un tag, un commit ou un dossier interne. Jamais de mot de passe dans l’adresse.
2. **Lire la fiche** : rien de la source n’est lancé. La fiche montre le commit, l’empreinte, chaque commande en entier, hooks compris, les hôtes joints, les variables reçues, et ce qui n’est pas chargé avec sa raison.
3. **La charger dans** : tous tes projets, ou ceux que tu choisis. Aucun n’est coché d’avance. Un projet vaut pour tous ses worktrees.
4. **Installer cette version** : l’accord porte sur l’empreinte affichée. La fiche vaut une heure.

Formats lus : [Agent Plugins](https://agent-plugins.org/specification) et les emplacements par défaut de Claude Code.

## Décider des hooks

Un hook est une commande que l’extension veut lancer seule : avant le premier message d’une session, avant chaque message, avant ou après un outil. Elle tourne **hors du bac à sable, avec tes droits**, dans la copie de l’extension.

- **Installer n’en lance aucun.** La ligne de l’extension dit combien attendent ta décision, et **Détail** les montre : le moment, la commande entière, le délai, l’état.
- **Autoriser…** porte sur une seule commande, après une confirmation qui redit quand elle part. Si l’extension, ses projets ou une règle changent entre-temps, la confirmation se ferme et rien n’est envoyé. **Refuser** vaut tout de suite, et arrête celle qui tourne. Aucun bouton n’en accorde plusieurs.
- **L’accord porte sur l’empreinte** de la commande et de tous les fichiers de l’extension. Un script changé, une nouvelle version : tout est à décider de nouveau. La page dit ce que tu avais décidé avant, et le fil prévient.
- **Avant un outil**, un hook peut refuser un appel. Il n’en autorise aucun. En échec ou trop lent, il laisse passer et le fil le dit.
- **Sous Kernel et sous Bash**, les mêmes hooks partent, aux mêmes moments. Sous Bash, le Kernel d’à côté les lance : Bash dit ce qui arrive, Inser transmet. Une session hors ligne n’en lance aucun.
- **Sous Bash, si le Kernel ne répond pas**, le message part, la commande aussi, et le fil dit que les hooks n’ont pas été lancés. Même règle que pour un garde en échec.
- **« Avant un outil »** vise, sous Bash, chaque commande `bash`, celles des sous-agents comprises. Un filtre qui ne nomme que `run_code` n’y part jamais : la fiche le dit.
- Une règle `hostCommands: false` de ton organisation les retient tous : l’accord n’est pas proposé.

| État | Ce que tu vois |
|---|---|
| Jamais décidé | « À décider : il ne part pas sans ton accord. » |
| Décidé dans une autre version | « À décider : tu l’avais autorisé (ou refusé) dans une autre version… » |
| Autorisé | « Autorisé : il part seul. » |
| Autorisé, vu sous un Bash qui ne le lance pas | « Autorisé : il part seul sous Kernel, jamais sous Bash. », avec sa raison |
| Autorisé, extension éteinte ou altérée | « Autorisé, mais l’extension n’est pas chargée : il ne part pas. » |
| Réponse perdue, liste non relue | « Inconnu pour l’instant : relis la liste. » Aucun geste n’est offert |
| Refusé | « Refusé : il ne part jamais. » |
| Retenu par l’organisation | « Ton organisation n’autorise aucun hook d’extension. » |

Un hook refusé, éteint ou retiré pendant qu’il tourne est arrêté avant la réponse. S’il ne s’arrête pas, la page dit qu’il tourne encore : le refus est gardé, et rien n’est effacé avant sa fin.

Quand une nouvelle version change ou supprime un hook que tu avais autorisé, le fil le dit une fois. Il cesse de partir dans les deux cas.

Un Orcharness plus ancien ne lance aucun hook et n’annonce pas `extensionHooksProtocol` : la fiche les range alors sous « Non chargé », sans rien proposer.

## Ce qui n’est pas chargé

Les hooks d’un autre moment (`Stop`…), au filtre trop large, ou qu’Orcharness ne saurait pas lancer tels quels (`"shell": "bash"`, un dossier de l’extension nommé dans `$(…)`), les agents déclarés, les programmes de `bin/`, et tout élément qui demande une valeur que seul Claude Code fournit. La fiche les nomme. Une skill qui lit des fichiers hors de son dossier n’est pas chargée sous Bash.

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
- Un hook autorisé part sans carte. Lis sa commande, et le script qu’elle nomme.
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

`D103-extension` joue le parcours sur le harness simulé, hooks compris. La recette réelle est la fiche `EX-01`.
