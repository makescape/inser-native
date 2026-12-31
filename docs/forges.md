# GitLab à côté de GitHub (US106)

Inser lit et pilote les merge requests de gitlab.com et des instances auto-hébergées, avec les mêmes écrans que pour GitHub. Il passe par [`glab`](https://docs.gitlab.com/cli/), l’outil officiel de GitLab, comme il passe par `gh` pour GitHub. Il ne lit, ne garde et n’affiche aucun jeton.

## Se connecter

1. Installer `glab`, puis lancer `glab auth login --hostname gitlab.exemple.org`.
2. C’est tout. Inser reconnaît les GitLab où `glab` est connecté, comme T3 Code.

Quand `glab` n’est pas connecté à l’hôte d’une session, la fiche le dit et donne la commande à copier. Commit et push restent possibles. Une fois connecté, actualiser la fiche. Elle dit aussi quand le jeton a été révoqué, ou quand le projet est introuvable ou inaccessible avec ce compte.

**Réglages › Application › Forges** montre les connexions de `glab`, avec le compte et la version. L’interrupteur éteint un hôte : Inser n’y lit et n’y écrit plus rien, et les liens déjà posés restent. Ce choix vaut pour Kernel et pour Bash.

Un certificat privé se déclare dans `glab` (`ca_cert`). Inser n’accepte jamais un certificat inconnu et n’utilise que HTTPS.

## Ce qui est couvert

| Parcours | GitLab |
|---|---|
| Lier une MR | branche de la session, URL, `groupe/projet!12`, `!12`, sous-groupes et forks |
| Contrôles | tâches du pipeline, `allow_failure` rend une tâche facultative, fin du journal |
| Discussions | fils, commentaires, approbations, demande de changements, motif de blocage |
| Créer | brouillon ou prête, puis passage en prête |
| Relire | notes sur des lignes, réponse, résolution, approbation du commit relu |
| Fusionner | squash, sur le commit relu, branche source gardée |
| Faire relire par un agent | oui, comme sur GitHub |
| Citer dans un message | URL d’une merge request |

Restent sur GitLab : « Demander des changements » (GitLab ne l’offre pas à `glab`), les piles et les trains de fusion.

## Différences visibles

- **Deux commits.** Avec la méthode « commit de fusion », GitLab ajoute le squash puis la fusion. Le récapitulatif le dit avant l’accord et le reçu nomme les deux.
- **État de fusion.** Inser ne fusionne que si GitLab répond `mergeable`. Toute autre valeur, même inconnue, bloque avec son motif. Une tâche obligatoire en échec ou en cours bloque aussi, sur la tête comme sur le résultat fusionné, même si le projet l’accepte. Un pipeline que GitLab annonce mais qu’Inser n’a pas pu lire en entier bloque : ce n’est pas une absence de pipeline. Un pipeline sans aucune tâche compte par son propre état : un `.gitlab-ci.yml` invalide en laisse un en échec, et la fusion s’arrête, même si GitLab répond `mergeable`.
- **Lecture qui bouge.** Si un commit arrive ou si un autre pipeline démarre pendant la lecture, Inser demande de relire. Au-delà de 1 000 commits, la fusion se fait sur GitLab.
- **Revue envoyée note par note.** GitLab saurait tout publier d’un coup, mais publierait aussi les brouillons commencés sur le site. Une revue coupée se reprend : les notes déjà parties ne sont pas renvoyées, et seuls les brouillons créés par cette revue sont publiés, reconnus à leur identifiant. Si l’origine d’un brouillon n’est pas sûre, ou s’il a été retouché sur le site, la reprise ne publie rien : publie-le ou supprime-le sur GitLab, puis relis. Chaque brouillon est aussi relu juste avant de partir. GitLab ne sait pas publier une version précise d’un brouillon : une retouche faite sur le site entre cette relecture et l’envoi partirait quand même. Si Inser s’est fermé avant l’envoi, rien n’est parti : la revue redevient modifiable, avec son texte.
- **Approbation.** Elle porte sur le commit relu. GitLab la refuse si un commit est arrivé, si tu as déjà approuvé ou s’il exige ton mot de passe.

## Sécurité

- Un dépôt ne peut pas faire envoyer ton jeton ailleurs. Inser demande d’abord à `glab` s’il est connecté à l’hôte du remote ; sans connexion, `glab` répond sans rien envoyer à cet hôte. Seul gitlab.com est interrogé quand même, sans jeton.
- `glab` part d’un environnement vide, dans un dossier vide, avec l’hôte, HTTPS et la vérification du certificat imposés. Avant chaque série d’appels, Inser relit l’hôte visé. S’il diffère, rien ne part.
- Une liste fermée fixe les écritures permises. La fusion exige le commit relu et ne supprime jamais la branche.
- Une réponse perdue se relit, sans second envoi.
- Une URL avec un port, un identifiant, `..` ou un caractère encodé est refusée.
- Des réglages `glab` déplacés par `XDG_CONFIG_HOME` ou `GLAB_CONFIG_DIR` sont suivis si Inser voit la variable. Lancé depuis le Finder, il ne la voit pas.
- Le jeton de `glab` donne souvent accès à tous tes projets. Un [jeton limité à un projet](https://docs.gitlab.com/user/project/settings/project_access_tokens/) réduit ce risque.

## Essais

`D106-revue-gitlab` et `D107-revue-gitlab-francais` jouent le parcours sur un double. Les essais `#[ignore = "vraie instance GitLab"]` d’`inser-core` se lancent avec `INSER_GITLAB_HOST` et un `glab` connecté.
