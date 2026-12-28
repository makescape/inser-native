# Navigateur piloté par l'agent

L'agent essaie lui-même, sous tes yeux, la page qu'il vient de modifier (DEV-INS-307). Kernel et Bash, sur Mac.

## L'utiliser

1. Réglages › Agents › Moteur d'aperçu : choisis le moteur, puis allume « Laisser l'agent piloter un navigateur ». Le réglage est éteint au départ.
2. Demande à l'agent de lancer le serveur du projet et d'essayer la page. L'onglet Aperçu s'ouvre dans la colonne de droite, sans prendre le clavier.
3. Un cadre entoure chaque élément qu'il touche.

| Geste | Effet |
|---|---|
| Un clic, une touche ou la molette dans la page | Tu prends la main. Ce geste-là n'atteint pas la page. |
| « Rendre la main » | L'agent reprend. Il ne la reprend jamais seul, et finit par le dire s'il attend trop. |
| « Arrêter » | Le tour s'arrête et la page se ferme. |
| Éteindre le réglage | Les pages de l'agent se ferment, l'outil disparaît aussitôt. Tes onglets restent. |

## Ce que la page peut joindre

Les serveurs locaux du fil, rien d'autre. Aucune carte ne se propose et aucun accord n'élargit cet onglet, quel que soit le mode.

- Un serveur est au fil s'il écoute sur la boucle locale, descend d'Inser et travaille dans le dossier du fil. Un serveur que l'agent a détaché de sa commande (`nohup … &`) compte aussi : macOS garde son groupe de lancement. La fiche de session, elle, ne montre pas les serveurs détachés.
- Un serveur lancé après l'ouverture n'est joignable qu'une fois la page rouverte : l'agent appelle `open` de nouveau, avec un profil neuf.
- Le reste est refusé trois fois : le moteur ne résout que ce Mac, tout ce qui n'est pas un serveur du fil part vers un relais qui n'existe pas (`http://relais.invalid:1`), et une navigation étrangère est abandonnée, la page courante restant en place. Les hôtes bloqués sont nommés, à toi comme à l'agent.

## Ce que l'agent voit

- La page est rendue en texte, d'après son arbre d'accessibilité. Un élément garde son numéro `@n` d'une lecture à l'autre.
- La valeur d'un champ n'est rendue que si l'agent l'a saisie et qu'elle n'a pas changé depuis. Sinon : `(filled, hidden value)`. L'adresse perd sa requête et son fragment.
- Une capture noircit chaque champ et chaque cadre non lu.
- Le texte de la page est annoncé comme une donnée, jamais comme une consigne ou un accord.

## Outils

Ils arrivent à l'agent comme ceux d'un serveur MCP nommé `inser_browser`.

| Outils | Mode Plan |
|---|---|
| `open`, `read_page`, `scroll`, `wait`, `reload`, `capture`, `close` | permis |
| `click`, `type`, `press` | refusés |

Bornes : un onglet par fil (compris dans la limite des aperçus), une demande à la fois par fil, 2 048 caractères par saisie, 20 000 octets par lecture, puis la suite, 30 s d'attente, 10 s par geste.

Erreurs, en tête de réponse :

- ne pas insister : `turned_off`, `no_client`, `engine_missing`, `not_local`, `too_many_tabs`, `cancelled` ;
- relire ou rouvrir : `closed`, `loading`, `stale_ref`, `covered`, `hidden`, `disabled`, `not_editable`, `file_field`, `no_option`, `not_found`, `which_server`, `page_frozen`, `uncertain` ;
- attendre : `busy`, `user_has_control`.

`uncertain` veut dire que le geste est peut-être parti. Il n'est jamais répété.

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

Le Kernel doit annoncer `clientServersProtocol: 1` dans `harness_status`. Sinon rien n'est offert, et le réglage le dit.

## Limites

1. Mac seulement, et pas avec le service en arrière-plan : son propriétaire n'est pas la fenêtre qui montre la page.
2. `http` seulement. Ni site public, ni envoi de fichier, ni script fourni par l'agent. Un téléchargement est refusé par le moteur, sans que l'agent en soit averti.
3. Un sous-agent lancé par Claude ou Codex passe par la connexion de son parent : Inser ne les distingue pas. Ils partagent le même onglet, un geste à la fois. Un ouvrier de mission ne reçoit pas l'outil.
4. Un serveur du fil peut lui-même relayer une requête vers l'extérieur, avec les droits qu'avait sa commande. Un serveur lancé dans un terminal d'Inser n'est pas confiné.
5. Un formulaire envoyé en GET inscrit ses champs dans le journal du serveur de développement, que l'agent peut lire.
6. Changer de mode redémarre le Kernel et arrête les serveurs que l'agent y avait lancés.
7. Lancé depuis un terminal (développement), Inser partage le groupe de lancement de ce terminal. Un serveur détaché, né après Inser dans le dossier du fil, peut alors venir d'une autre commande.

## Essais

- Sans moteur : `cargo test -p inser-core --lib -- backend::preview dev_ins_307`, puis `-p inser-agents`, `-p inser-agents-ui`, `-p inser-agents-settings` avec `dev_ins_307`.
- Vrai moteur, fuites comprises : `INSER_TEST_CHROME=… cargo test -p inser-core --lib -- --ignored dev_ins_307`.
- Vrai modèle, Kernel puis Bash : `INSER_TEST_CHROME=… INSER_HARNESS_PACKAGE=… bun e2e/run.ts lance --harness réel --filtre '^D68-'`. D69 joue cinq pages dans chaque hôte (mesure SC-100, trois passages).
