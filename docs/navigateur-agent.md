# Navigateur piloté par l'agent

L'agent essaie lui-même, sous tes yeux, la page qu'il vient de modifier (DEV-INS-307). Kernel et Bash, sur Mac.

## L'utiliser

1. Réglages › Agents › Moteur d'aperçu : choisis le moteur, puis allume « Laisser l'agent piloter un navigateur ». Le réglage est éteint au départ.
2. Demande à l'agent de lancer le serveur du projet et d'essayer la page. L'onglet Aperçu s'ouvre dans la colonne de droite, sans prendre le clavier.
3. Un cadre entoure chaque élément qu'il touche.

| Geste | Effet |
|---|---|
| Un clic, une touche ou la molette dans la page | Tu prends la main. Ce geste-là n'atteint pas la page. Un geste de l'agent pas encore parti est abandonné, même si tu rends la main aussitôt. |
| « Rendre la main » | L'agent reprend. Il ne la reprend jamais seul, et finit par le dire s'il attend trop. |
| « Arrêter » | Le tour s'arrête et la page se ferme. |
| Éteindre le réglage | Les pages de l'agent se ferment, l'outil disparaît aussitôt. Tes onglets restent. |

## Ce que la page peut joindre

Les serveurs locaux du fil, rien d'autre. Aucune carte ne se propose et aucun accord n'élargit cet onglet, quel que soit le mode.

- Un serveur est au fil s'il écoute sur la boucle locale, descend d'Inser et travaille dans le dossier du fil. Un serveur que l'agent a détaché de sa commande (`nohup … &`) compte aussi : macOS garde son groupe de lancement. La fiche de session, elle, ne montre pas les serveurs détachés.
- Un serveur lancé après l'ouverture n'est joignable qu'une fois la page rouverte : l'agent appelle `open` de nouveau, avec un profil neuf.
- `localhost` s'ouvre en `127.0.0.1`, et l'agent en est averti : les cookies de l'un ne sont pas ceux de l'autre. Garder `localhost` ne serait pas sûr : ce nom peut désigner `::1`, où un autre processus tient peut-être le même port.
- Un serveur arrêté fige la page. Il est relu à la fin de chaque tour (1 s, puis 5 s après) : la barre passe alors de « lien vérifié » à « lien à revérifier ». **Sous Bash, c'est le cas courant** : ce que l'agent a lancé s'arrête avec son tour, même avec `nohup`. Il relance le serveur au tour suivant. Pour le garder, lance-le dans un terminal d'Inser.
- Le reste est refusé trois fois : le moteur ne résout que ce Mac, tout ce qui n'est pas un serveur du fil part vers un relais qui n'existe pas (`http://relais.invalid:1`), et une navigation étrangère est abandonnée, la page courante restant en place. Les hôtes bloqués sont nommés, à toi comme à l'agent.

## Ce que l'agent voit

- La page est rendue en texte, d'après son arbre d'accessibilité. Un élément garde son numéro `@n` d'une lecture à l'autre.
- La valeur d'un champ n'est rendue que si l'agent l'a saisie et qu'elle n'a pas changé depuis. Sinon : `(filled, hidden value)`. L'adresse perd sa requête et son fragment.
- Une capture noircit chaque champ et chaque cadre non lu.
- Le texte de la page est annoncé comme une donnée, jamais comme une consigne ou un accord.

- Un téléchargement est refusé. L'agent l'apprend à sa réponse suivante, toi par un bandeau, avec le nom du fichier. Ce nom vient de la page : une seule ligne, 80 caractères au plus, sans caractère invisible, annoncé comme une donnée.

## Outils

Ils arrivent à l'agent comme ceux d'un serveur MCP nommé `inser_browser`.

| Outils | Mode Plan |
|---|---|
| `open`, `read_page`, `scroll`, `wait`, `reload`, `capture`, `close` | permis |
| `click`, `type`, `press` | refusés |

Bornes : un onglet par fil (compris dans la limite des aperçus), une demande à la fois par fil, 2 048 caractères par saisie, 20 000 octets par lecture, puis la suite, 30 s d'attente, 10 s par geste.

Erreurs, en tête de réponse :

- ne pas insister : `turned_off`, `no_client`, `engine_missing`, `not_local`, `too_many_tabs`, `download_refused`, `cancelled` ;
- relire ou rouvrir : `closed`, `loading`, `stale_ref`, `covered`, `hidden`, `disabled`, `not_editable`, `file_field`, `no_option`, `not_found`, `no_page`, `page_moved`, `which_server`, `page_frozen`, `uncertain` ;
- attendre : `busy`, `user_has_control`.

`uncertain` veut dire que le geste est peut-être parti. Il n'est jamais répété. `no_page` et `download_refused` : l'adresse demandée n'a rendu aucune page (réponse 204, navigation annulée) ou un fichier ; la page d'avant reste. S'il n'y en avait pas, l'onglet dit « Aucune page », et une autre adresse du même serveur peut y être saisie. `page_moved` : la page a changé avant que le geste ne parte, rien n'a été fait.

## Fonctionnement

```
 agent ──► Kernel ──► mcpRequest ──► Inser ──► file du fil ──► Chromium ──► serveur du fil
   ▲         │  Plan : lecture seule    │                          │
   │         └◄── harness_mcp_reply ◄───┘                          └──► tout le reste : refusé
   │
 agent sous Bash ──► commande `mcp` ──► Bash ──► Inser ──► Kernel (même chemin)
```

| Partie | Code |
|---|---|
| Lecture, gestes, refus | `crates/inser-core/src/backend/preview/agent.rs`, `cdp.rs` |
| Accès réseau de l'onglet | `launch.rs` (`reach_args`), `preview.rs` (`turn_away`) |
| Prêt des outils au Kernel | `crates/inser-core/src/harness/client_tools.rs` |
| File, serveur vérifié, main | `crates/inser-agents/src/review/preview/agent.rs` |
| Bandeau, cadre | `crates/inser-agents-ui/src/review/preview.rs` |
| Réglage | `crates/inser-agents-settings/src/pages/engines/preview.rs` |

**Un geste et une image ne se croisent jamais.** Pendant `Page.captureScreenshot`, un moteur à l'échelle 2 (écran Retina) agrandit la page. Un clic envoyé à ce moment tombait à la moitié de ses coordonnées, donc sur un autre élément, et l'outil répondait « Done. ». Mesuré sur le vrai moteur : 8 fois sur 8. Le pilote retient donc les clics, survols et défilements jusqu'à la fin de l'image, les tiens comme ceux de l'agent, et une image attend la livraison des gestes déjà partis (`cdp.rs`, `resume`). La file tient 64 entrées ; au-delà, la suite est refusée jusqu'à la fin de l'image, et c'est dit. Un geste retenu qui n'est plus sûr est abandonné, jamais livré ailleurs : la taille, l'adresse ou le document change (`invalidate`), ou tu prends la main (`Leave`). L'agent reçoit `page_moved` ou `user_has_control` ; toi, « La page a changé avant de recevoir ton geste. Recommence. »

**Un téléchargement n'est dit refusé qu'une fois annulé par le moteur** (`Page.downloadProgress`). L'onglet ne s'ouvre pas si le moteur n'accepte pas de les refuser, et un fichier écrit malgré tout arrête le moteur.

**Un tour inachevé se dit.** Inser tué en plein geste sous Kernel : la coupure n'entre au journal qu'à la réouverture du fil. En attendant, un dernier appel sans réponse suffit à afficher « Tour inachevé · il a été coupé, ou il continue ailleurs » (`thread/rows.rs`). Inser ne tranche pas, faute de le savoir. Un tour coupé pendant que l'agent réfléchit, sans appel en cours, ne se voit pas.

Le Kernel doit annoncer `clientServersProtocol: 1` dans `harness_status`. Sinon rien n'est offert, et le réglage le dit.

## Limites

1. Mac seulement, et pas avec le service en arrière-plan : son propriétaire n'est pas la fenêtre qui montre la page.
2. `http` seulement. Ni site public, ni envoi de fichier, ni script fourni par l'agent.
3. Un sous-agent lancé par Claude ou Codex passe par la connexion de son parent : Inser ne les distingue pas. Ils partagent le même onglet, un geste à la fois. Un ouvrier de mission ne reçoit pas l'outil.
4. Un serveur du fil peut lui-même relayer une requête vers l'extérieur, avec les droits qu'avait sa commande. Un serveur lancé dans un terminal d'Inser n'est pas confiné.
5. Un formulaire envoyé en GET inscrit ses champs dans le journal du serveur de développement, que l'agent peut lire.
6. Changer de mode redémarre le Kernel et arrête les serveurs que l'agent y avait lancés.
7. Lancé depuis un terminal (développement), Inser partage le groupe de lancement de ce terminal. Un serveur détaché, né après Inser dans le dossier du fil, peut alors venir d'une autre commande.
8. Un projet déplacé ou supprimé garde son ancien chemin parmi les dossiers interdits au moteur, et les autres projets continuent, sous Bash comme sous Kernel. Le nouveau chemin n'est interdit qu'une fois le projet ajouté de nouveau.

## Essais

- Sans moteur : `cargo test -p inser-core --lib -- backend::preview dev_ins_307`, puis `-p inser-agents`, `-p inser-agents-ui`, `-p inser-agents-settings` avec `dev_ins_307`.
- Vrai moteur, fuites comprises : `INSER_TEST_CHROME=… cargo test -p inser-core --lib -- --ignored dev_ins_307`.
- Vrai modèle, Kernel puis Bash : `INSER_TEST_CHROME=… INSER_HARNESS_PACKAGE=… bun e2e/run.ts lance --harness réel --filtre '^D68-'`. D69 joue cinq pages dans chaque hôte (mesure SC-100, trois passages).
