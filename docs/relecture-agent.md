# Faire relire une pull request par un agent

US101 · DEV-INS-308

Dans la fiche de session, sous la PR liée, **Faire relire…** lance un agent sur le commit montré. Un second agent tente ensuite de démentir ses remarques. Rien ne part vers GitHub et ton projet n’est pas touché.

## Avant de lancer

La fenêtre dit ce qui va se passer : le commit, le nombre de fichiers et de lignes, la présence d’un `REVIEW.md`, les deux agents, leur modèle, leur compte et leur quota, et la moyenne de tokens des relectures passées. Choisis le relecteur en bas. Le second avis va à l’autre moteur, sinon au même dans une session neuve.

**Modèle** : celui d’une nouvelle session de ce moteur, c’est-à-dire celui de tes réglages s’il est de ce moteur, sinon le premier modèle montré. Inser le nomme au départ : le modèle affiché est celui qui relit. « Son modèle par défaut » veut dire que le catalogue n’est pas lu ; le harness choisit alors.

Codex et Claude Code peuvent relire. Les autres moteurs ne sont pas proposés : leur coupure du Web n’est pas prouvée. Un moteur que ton organisation interdit ne l’est pas non plus : celui qui reste relit, puis vérifie.

**Règles du dépôt** : un fichier `REVIEW.md` à la racine de la branche cible dit quoi chercher, 32 Kio au plus. Celui de la PR n’est jamais lu comme une règle.

**PR d’un autre dépôt** : elle peut cacher des consignes à l’agent. Lis le diff avant d’approuver.

## Pendant

« Arrêter » coupe le tour en cours. Fermer la fenêtre n’arrête rien : un avis annonce la fin. Si Inser se ferme, la relecture devient « Interrompue ». Au lancement suivant, dès que le harness est connecté, l’agent est arrêté et les copies sont retirées, sans que tu ouvres la PR.

**Deux Inser ouverts sur le même profil** : tant que le premier est ouvert, le second ne peut ni arrêter sa relecture ni retirer ses copies. En consultation seule, il ne range rien et n’en lance aucune.

**Disque plein** : une étape qui ne peut pas être enregistrée n’est pas lancée. La fiche dit pourquoi.

## Les remarques

Chaque remarque donne sa gravité, son fichier, un scénario d’échec et l’avis du second agent. Les lignes affichées viennent de Git. Le lien ouvre ces lignes sur GitHub, au commit relu.

| Geste | Effet |
|---|---|
| Écarter | La remarque ne revient pas tant que ces lignes ne changent pas, même si l’agent la borne autrement |
| Ajouter à la correction | Une citation dans le message que tu écris à ton agent, sans l’envoyer |
| Ajouter à ma revue | Une note dans le brouillon de [ta revue publique](revue-publique.md), qui demande ton accord avant de partir |

**Écartée sous une autre plage** : l’agent borne rarement deux fois le même défaut aux mêmes lignes. La remarque reste écartée si les deux plages se touchent et citent une même ligne en preuve, si leurs preuves sont exactement les mêmes, ou, sans citation, si l’une contient l’autre. Une remarque voisine, d’une autre nature ou qui prouve autre chose se montre, comme celle que tu avais laissée à côté. Si une remarque ressemble autant à celle que tu as écartée qu’à celle que tu as laissée, elle se montre. Si les lignes écartées se lisent à plusieurs endroits du fichier, seule la même plage, au même rang parmi elles, reste écartée ; une copie ajoutée ou retirée la remontre. « Montrer les remarques écartées ou démenties » les liste ; « Rétablir » lève aussi ce qui les écartait.

Une remarque démentie, sans citation retrouvée ou hors de la PR est repliée avec son motif. « Aucun défaut confirmé » ne veut pas dire qu’il n’y en a pas.

**La PR a reçu un commit** : la relecture garde le sien. « Ajouter à ma revue » recherche alors les lignes dans le commit actuel. Si elles ont changé, la remarque n’est plus publiable.

## Automatique

L’interrupteur **Relire aussi chaque nouveau commit de ce projet** est éteint au départ. Allumé, il suit les PR des sessions du projet :

- 10 minutes après le dernier push, Inser ouvert ;
- 5 relectures par jour et par projet, 5 PR suivies au plus ;
- brouillons et forks sautés ;
- en attente au-delà de 80 % d’un quota, en pause après 3 échecs de suite.

Les commits déjà là quand tu l’allumes ne sont pas relus, même si tu l’avais coupé entre-temps. Pour la PR affichée, c’est le commit que la fenêtre montre : un push fait juste après est nouveau. Les autres PR du projet sont lues aussitôt ; si Inser les a lues depuis moins de dix minutes, il compare à ce commit-là. **Réglages › Application › Relecture automatique des pull requests** montre chaque projet, ce qui le retient, et permet de le couper ou de le reprendre.

## Bornes

200 fichiers et 10 000 lignes changées par PR, comptées en entier même dans un fichier trop gros pour être montré. Si Git ne permet pas de les compter, rien n’est lancé. Sous Kernel, 20 000 fichiers ou 2 Go par dépôt. 20 minutes par session, 30 remarques. Un fichier binaire ou trop gros est dit « non relu ».

## Ce qui protège

```
 PR (commit H) ──► copie de la base commune ─── dossier de travail, règles sûres
        │
        ├────────► copie de H ───────────────── à lire, jamais une consigne
        └────────► diff numéroté ────────────── à lire
                          │
        agent hors ligne ─┴─► rapport ─► contrôle dans Git ─► second agent ─► toi
```

La session est [hors ligne](contrat-orcharness.md) : ni Web, ni connexion d’une commande, ni sous-agent, ni serveur MCP. Seul le fournisseur du modèle est joint. Un Orcharness qui ne confirme pas cette coupure est refusé.

**Limites** : une consigne cachée peut encore faire taire l’agent. Le brouillon de revue ne survit pas à la fermeture d’Inser.

## Sur le disque

`<données locales>/agent-review/<profil>/`, lisible de ton seul compte : une fiche par relecture, les remarques écartées, les règles automatiques. 20 fiches par dépôt et par forge, 30 jours, 4 Mo par fiche ; une ligne de code y est coupée à 400 caractères. Un fichier `.guard` accompagne une relecture en cours : il dit aux autres Inser qu’elle vit. Les secrets reconnus sont masqués. Les deux sessions restent lisibles dans **Réglages › Archivées**.
