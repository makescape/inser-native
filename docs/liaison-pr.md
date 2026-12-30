# Lier la pull request d’une session (US11, US75)

[Spécification US11](features/parite-agents/003-github/spec.md#us11) · [Spécification US75](features/parite-agents/009-suite-int68/spec.md#us75)

La section « Pull request » de la fiche relie une session à sa PR GitHub. Seules des lectures partent (`gh api --method GET`, `git rev-parse`, `git remote -v`). Lier ou délier ne change rien sur GitHub.

Une merge request GitLab se lie de la même façon, une fois `glab` connecté à son instance : voir [GitLab à côté de GitHub](forges.md).

## Branche nommée : suggestion

Quand le dossier de la session (worktree ou projet sur place) est sur une branche nommée, la fiche lit sa branche et son upstream. Elle cherche ensuite les PR `propriétaire:branche` dans les dépôts GitHub de ses remotes. Une seule PR ouverte, ou une seule PR, est suggérée. S’il y en a plusieurs, l’utilisateur choisit. Le champ « Lier une pull request… » accepte toujours une URL, `propriétaire/dépôt#12` ou un numéro seul.

## Tête détachée : choix sur demande

Un worktree créé par le Kernel est souvent en tête détachée. Dans ce cas, rien n’est suggéré et rien n’est cherché à l’ouverture.

La fiche propose « Lier la PR de cette branche… » seulement si la branche d’origine X est sûre. Elle est lue dans le `task.created` de la session : `branch` de premier niveau, `worktree` égal au dossier ouvert, `inPlace: false`. Sinon, la fiche reste celle d’une session sans PR.

Le bouton est un bouton standard : il est atteignable par Tab, avec un focus visible, et s’active par Entrée ou Espace. Au clic, la fiche relit le compte puis cherche les PR dont la source est X. Toutes sont proposées, même une seule, qu’elles soient ouvertes, fusionnées ou fermées. Rien n’est présélectionné. Une PR n’est retenue que si son couple propriétaire **et** dépôt source figure parmi les remotes.

Réponses possibles :

- **Aucune PR** : « Aucune pull request trouvée pour X dans les dépôts consultés », et le champ d’URL s’ouvre.
- **Accès refusé** (403) : « Accès à GitHub refusé : … ».
- **Dépôt masqué** (404 sur la liste, c’est ainsi que GitHub masque un dépôt privé) : « Dépôt introuvable ou inaccessible avec ce compte : propriétaire/dépôt ». Ce n’est jamais une absence de PR.
- **Refus partiel** : il est dit à côté des candidates, d’une absence ou d’une indisponibilité.
- **Compte changé** depuis la lecture de la fiche : aucune candidate n’est reprise, l’état lu est invalidé et la fiche demande d’actualiser le panneau ; la demande disparaît une fois l’actualisation faite.

Une saisie manuelle et la recherche par branche ne se mélangent jamais. Modifier ou valider la saisie efface la recherche par branche. Une nouvelle recherche par branche remplace les candidates de la saisie. Une réponse arrivée après un changement de session, de choix ou de profil est ignorée.

## Bornes

- Trois dépôts distincts interrogés au plus, parmi les remotes du dossier.
- Une recherche par dépôt de base et par propriétaire, soit neuf au plus.
- Vingt résultats par recherche.

Quand une borne est atteinte, la fiche le dit : « Recherche limitée à 3 dépôts et 20 résultats par recherche : d’autres pull requests peuvent exister ».

## Limites connues

- **Offre absente après déliaison et réouverture.** Une fois une PR déliée, la suggestion n’est plus lue, donc la tête détachée n’est plus constatée. Si on ferme puis rouvre la fiche, seul le champ d’URL reste.
- **État détaché gardé si la branche change fiche ouverte.** La fiche garde ce qu’elle a constaté jusqu’à une relecture qui suggère. Aucune nouvelle suggestion n’est faite entre-temps.
- **Fork absent des remotes.** Une PR dont la source est un fork qui n’est pas un remote du worktree est écartée. Il faut coller son URL.
- **Changement de compte pendant la recherche.** Le compte est comparé à celui relu au début de la recherche. Un changement survenu après cette relecture, pendant les requêtes, n’est pas détecté.
