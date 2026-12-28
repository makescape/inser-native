# Actions de projet

Les sessions **Kernel** et **Bash** permettent d’ajouter un script manuel à la copie de travail sur macOS. Seul **Kernel** propose le panneau **Actions du projet** pour approuver et lancer les commandes. Chaque copie a son propre dossier et ses propres processus.

## Ajouter un script depuis la fiche

Dans une session de projet locale connectée en écriture, clique sur **+** en haut de la fiche de session (**Ajouter un script au projet**).

1. Donne un identifiant unique au script, par exemple `dev`.
2. Saisis le nom du programme, par exemple `bun`, ou un chemin relatif à la copie, comme `scripts/dev`. Les chemins absolus sont refusés. Écris un argument par ligne, par exemple `run` sur la première ligne et `dev` sur la deuxième. Les espaces et les guillemets font partie de l’argument. Le champ vide ne transmet aucun argument.
3. Vérifie le chemin de destination puis choisis **Ajouter le script**. Inser ajoute une action `run` à déclenchement `manual` dans le fichier `.inser/actions.json` de cette copie. L’ajout ne lance rien et ne donne aucun accord.

Si Inser refuse la saisie, corrige le champ puis choisis de nouveau **Ajouter le script**. Le message « Action manuelle. Rien ne sera lancé. » rappelle que l’enregistrement et le lancement sont séparés.

Inser confirme le dossier dans le journal à l’ouverture et à l’enregistrement. Une erreur de lecture du journal ou d’écriture reste affichée même si tu modifies les champs. Si le dossier ou le fichier a changé entre-temps, ferme l’éditeur, vérifie le fichier puis rouvre l’éditeur. Un fichier invalide doit être corrigé à la main. Inser conserve les entrées existantes et leurs annotations. Il refuse les liens et ne crée le dossier `.inser` et le fichier manquants qu’à l’enregistrement. Aucune initialisation Git n’est nécessaire.

## Après l’enregistrement

| Hôte de la session | Suite possible |
|---|---|
| **Kernel** | Dans l’onglet **Terminal**, vérifie la commande et son dossier dans **Actions du projet**. Choisis **Approuver** si nécessaire, puis **Lancer**. |
| **Bash** | Le script reste enregistré dans la copie. Inser ne propose ni approbation ni lancement d’actions de projet pour cette session. |

Sous Bash, **Terminal local** ouvre à ta demande un terminal personnel dans le dossier vérifié de la session. À l’ouverture, Inser ne lit pas les actions du projet et ne saisit aucune commande. Le terminal fonctionne avec tes droits locaux. Pour examiner une page servie depuis ce terminal, voir [Onglet Aperçu](onglet-apercu.md).

Les accords donnés dans Kernel ne déclenchent aucune action dans une session Bash, même dans une copie créée à son démarrage. Changer d’hôte annule les départs automatiques encore en attente. Un programme déjà lancé sous Kernel peut continuer à tourner.

## Le fichier `.inser/actions.json`

Le fichier se range à la racine du dépôt et se versionne avec le code. Il décrit les commandes. Il n’autorise rien.

```json
{
  "version": 1,
  "actions": [
    { "id": "setup", "label": "Installer les dépendances", "kind": "setup",
      "program": "bun", "args": ["install", "--frozen-lockfile"], "trigger": "create" },
    { "id": "test", "label": "Tests unitaires", "kind": "test",
      "program": "bun", "args": ["test", "./src"], "dependsOn": ["setup"], "timeoutSecs": 900 },
    { "id": "serve", "label": "Serveur de développement", "kind": "run",
      "program": "bun", "args": ["run", "dev"], "cwd": "web", "dependsOn": ["setup"] },
    { "id": "down", "label": "Arrêter les conteneurs", "kind": "cleanup",
      "program": "docker", "args": ["compose", "down"], "trigger": "close" }
  ]
}
```

| Clé | Obligatoire | Sens |
|---|---|---|
| `id` | oui | Identifiant stable : minuscules, chiffres, `.`, `_` ou `-` (64 au plus). |
| `label` | non | Libellé affiché (l’identifiant par défaut). |
| `kind` | oui | `setup` (préparation), `run` (lancement), `test` ou `cleanup` (nettoyage). |
| `program` | oui | Un nom cherché dans le `PATH`, ou un chemin relatif à la racine de la copie (`scripts/prepare`). Sans espace. |
| `args` | non | Arguments passés tels quels, sans interprétation. |
| `cwd` | non | Dossier relatif à la racine de la copie (`.` par défaut). |
| `timeoutSecs` | non | Durée maximale, de 1 à 3 600 secondes (600 par défaut). |
| `dependsOn` | non | Actions qui doivent avoir réussi avant celle-ci, dans la même copie. |
| `trigger` | non | `manual` (par défaut), `create` à la création d’une copie, `close` quand elle est libérée (nettoyage seulement ; voir « Nettoyage » plus bas). |

Inser refuse le fichier entier, sans rien lancer, dans ces cas :

- une clé inconnue, en particulier toute tentative d’approbation écrite dans le dépôt. Seules les annotations commençant par `x-` sont ignorées ;
- une dépendance inconnue, une action définie deux fois ou des dépendances en boucle ;
- un dossier ou un programme absolu, contenant `..`, `\` ou `~` ;
- un script `.cmd` ou `.bat`, que Windows lancerait par l’interpréteur de commandes ;
- un fichier ou un dossier `.inser` qui est un lien, un fichier de plus de 64 Kio ou plus de 32 actions.

Sous Kernel, une définition refusée reste lisible dans le panneau avec le motif du refus. Les sections suivantes décrivent ce panneau et les exécutions sous Kernel.

## Approuver

Rien ne s’exécute sans votre accord. Le panneau **Actions du projet** montre pour chaque action la commande exacte, son dossier, son rôle, son déclencheur et sa durée maximale. **Approuver** autorise cette version précise pour ce projet.

- L’accord reste sur votre machine, dans les données d’Inser, jamais dans le dépôt.
- Il ne vaut que pour ce projet. Un autre projet avec le même fichier demande son propre accord.
- Changer la commande, les arguments, le dossier, le rôle, le déclencheur ou la durée annule l’accord. L’action affiche **Modifiée depuis votre accord** et propose **Approuver la nouvelle version**.
- Juste avant chaque départ, Inser relit le fichier dans la copie. Si la version a changé depuis votre accord, rien ne part.

## Lancer, relancer, arrêter

- **Lancer** démarre l’action dans la copie de la session, sans shell. Une seule exécution par action et par copie à la fois.
- Une étape dont une dépendance a échoué, n’a jamais tourné ou a changé reste bloquée, avec le motif affiché.
- Après un échec, un dépassement de durée ou un arrêt, **Relancer** démarre une nouvelle tentative de cette seule étape.
- **Arrêter** demande l’arrêt de l’exécution détenue par Inser puis la force après 3 secondes. Les autres copies ne sont pas touchées.
- Chaque exécution indique son état, sa tentative, sa durée, son code de fin et les dernières lignes de sa sortie.

Une action à déclenchement `create` part une seule fois par copie, même si l’événement de création se répète. Elle part seulement pour une session que vous venez de démarrer dans cette fenêtre, dans un worktree créé pour elle, si son accord vaut pour la version actuelle. Rien ne part au redémarrage d’Inser, à la reconnexion, ni à la réouverture d’une session existante, même jamais préparée. Rien ne part non plus pour un chat latéral, un travailleur ou une session sur place. Ses dépendants partent dès que leurs dépendances ont réussi dans cette fenêtre. Si une dépendance a réussi dans une autre fenêtre d’Inser, l’étape ne part plus seule : sa ligne affiche **Aucune tentative enregistrée pour cette copie** et **Lancer** la démarre. Si vous la lancez à la main avant qu’elle ne parte seule, par exemple juste après son accord, elle ne repart pas ensuite pour cette session, même si cette exécution a échoué ou a été arrêtée : la relancer reste un geste de votre part. Cela vaut depuis n’importe quelle fenêtre d’Inser, même avant que la fenêtre qui a créé la session ait reçu sa création. Un lancement fait pour une autre session, même dans le même dossier, ne compte pas.

Les accords comptent tels qu’ils sont à l’arrivée de la création, relus à cet instant : une action approuvée avant, même depuis une autre fenêtre d’Inser, part ; une action approuvée après ne part jamais seule, **Lancer** la démarre.

**Fermer la session**, l’archiver ou la supprimer pendant sa création, ou pendant qu’une de ses étapes attend une dépendance, abandonne cette création pour de bon. Les étapes suivantes ne partent plus seules, même si vous reprenez la session ensuite. Leur ligne affiche **Aucune tentative enregistrée pour cette copie** et **Lancer** reste proposé.

Si le journal de la session n’a pas encore enregistré sa création quand le démarrage est confirmé, Inser le relit quelques fois pendant 5 secondes au plus, lectures comprises : une lecture qui ne répond pas n’allonge pas ce délai, et une réponse arrivée au terme de ce délai ne compte plus. Il arrête s’il se reconnecte ou si la session est fermée, archivée ou en cours de suppression entre-temps. Sans réponse, rien ne part. Le panneau **Actions du projet** s’affiche alors avec le motif : **Le journal de la session ne dit toujours pas où se trouve cette copie : rien n’est parti seul. Inser le relit quand cet onglet est de nouveau affiché.** Inser relit le journal à l’ouverture d’un terminal de la session et chaque fois que son onglet Terminal est de nouveau affiché, y compris quand la colonne de droite est masquée puis réaffichée. Une fois la création enregistrée, la ligne affiche **Aucune tentative enregistrée pour cette copie**, et rien ne part seul.

Si Inser se reconnecte au harness pendant qu’une création attend encore une étape, ou pendant qu’il relit son journal, il abandonne cette création dès la reconnexion, pour de bon. Les étapes qui restaient ne partent plus seules. Leur ligne affiche aussitôt **Aucune tentative enregistrée pour cette copie**, ou l’état de leur dernière exécution, et **Lancer** reste proposé.

Rien ne part seul non plus si le journal de la création est coupé avant l’indication de travailleur, ce qui arrive avec un profil très chargé (beaucoup de règles ou de serveurs MCP). On ne sait pas alors s’il s’agit d’une session ordinaire ou d’un travailleur.

## Session sur place

Une session sur place travaille directement dans le dossier du projet, sans copie. Son panneau **Actions du projet** a ce dossier pour racine.

- Les actions se lancent à la main, comme ailleurs, dans le dossier du projet.
- C’est aussi le cas d’une session ouverte dans un worktree de `/wt` : l’agent y travaille sur place, et ses actions ont ce worktree pour racine.
- Aucune action `create` ni `close` ne part pour elle, et le message **Aucune tentative enregistrée pour cette copie** ne s’affiche jamais.
- Si le journal de la session se contredit (session sur place, mais avec un autre dossier de travail), ou s’il présente comme worktree le dossier du projet lui-même, Inser refuse d’ouvrir les actions et le panneau affiche le motif.

## Plusieurs fenêtres

Quand une autre fenêtre d’Inser ouvre la même copie pendant qu’une action tourne, elle l’affiche **Toujours en cours (retrouvé à la réouverture)**. La fenêtre qui a lancé l’action enregistre quand même sa fin. L’autre fenêtre affiche cette fin après le prochain geste qui écrit dans le journal, ou au redémarrage d’Inser.

## Au clavier

- Quand le focus est sur un geste du panneau, **Tab** et **Maj+Tab** passent d’un geste à l’autre. Après le dernier geste (ou avant le premier), ils quittent le panneau vers les contrôles voisins de la fenêtre, comme ailleurs. Le terminal n’est pas un arrêt de Tab : le focus n’y tombe pas par Tab.
- **Échap** dans le panneau rend le focus au terminal de l’onglet.
- Dans le terminal, Tab, Maj+Tab et Échap restent au shell (complétion, Échap des programmes), comme avant.

## Fermer et rouvrir

- Archiver, supprimer ou restaurer une session arrête d’abord les exécutions lancées depuis cette session. Celles d’une autre session du même dossier (sessions sur place) continuent, même dans la même fenêtre.
- **Nettoyage.** Une action `close` part seulement par « Libérer la copie », juste avant la libération. Fermer, archiver ou supprimer la tâche ne la lance pas. Cette commande n’est offerte que si le harness annonce les garanties nécessaires, ce que ni 0.6.1 ni 0.6.8 ne font : avec eux, lancez le nettoyage à la main depuis l’onglet Terminal.
- Un nettoyage annulé, en échec ou à vérifier conserve le dossier de la copie.
- Si Inser se ferme pendant une exécution, il la retrouve à la réouverture lorsqu’il peut confirmer qu’il s’agit du même processus, par son numéro, sa date de départ et son groupe. Sinon l’exécution passe **À vérifier**.
- Une exécution à vérifier n’est jamais relancée automatiquement. Contrôlez son effet, puis choisissez **Marquer comme vérifiée** pour pouvoir la relancer.

## Préparation jamais lancée

Si Inser se ferme entre le démarrage d’une session et le départ de ses actions « à la création », rien ne part au retour. Le panneau le dit, sans rien lancer.

- La ligne d’une action approuvée `create` qui n’avait aucune exécution enregistrée pour cette copie à la première ouverture du panneau dans cette fenêtre d’Inser affiche **Aucune tentative enregistrée pour cette copie**, à la place de l’état de la dernière exécution. Comme les autres lignes, elle montre l’état lu à l’ouverture : rien n’est relu ensuite, ni au retour du focus ni quand l’onglet réapparaît. Seul un panneau resté sans réponse du journal de la session est relu (voir plus haut).
- Ce message ne s’affiche pas pour une session sur place, un travailleur ou un chat latéral. Il ne s’affiche pas non plus pendant la création de la session dans cette fenêtre, ni pour une action approuvée dès la création qui attend encore une autre étape. Quand toutes ses dépendances ont réussi sans qu’elle soit partie dans cette fenêtre, par exemple parce qu’une autre fenêtre les a lancées, elle l’affiche, et elle ne part plus seule dans cette fenêtre. Une action approuvée après la création l’affiche : l’approuver ne la lance pas, **Lancer** le fait.
- Un départ refusé (programme introuvable, par exemple) compte comme une tentative : la ligne affiche **Non lancé** et son motif, et **Relancer** reste proposé.

Au clic sur **Lancer** de cette ligne, Inser lit d’abord le journal des exécutions, sans rien y écrire :

- s’il n’y trouve aucune exécution de cette action pour cette copie, l’action part comme d’habitude. Si le journal est illisible, les contrôles ordinaires s’appliquent et peuvent refuser le départ ;
- si une autre fenêtre d’Inser y a déjà enregistré une tentative, partie ou refusée, rien ne part. La ligne affiche **Tentative déjà enregistrée par une autre fenêtre d’Inser** et dit qu’un nouveau clic lance l’action quand même. Un second terminal de la même session garde son propre état ;
- au clic suivant, si cette exécution est toujours la dernière, l’action part comme d’habitude. Si elle tourne encore, le départ est refusé (**Déjà en cours dans cette copie**). Si une autre exécution est apparue entre-temps, rien ne part et la ligne le redit.

Les autres boutons **Lancer** et **Relancer** ne lisent rien de plus. Ce qu’une autre fenêtre d’Inser a fait depuis n’apparaît pas tout seul : il apparaît au redémarrage d’Inser, ou après un geste de cette fenêtre qui écrit dans le journal (accord, lancement).

Limites de ce message, qui ne repose que sur le journal des exécutions :

- Le journal reconnaît une copie à son chemin. Si une nouvelle session reprend le chemin d’une ancienne copie, les exécutions de l’ancienne comptent, et le message peut manquer.
- Si le journal des actions est effacé à la main dans les données d’Inser, ses accords disparaissent avec lui : les actions repassent **Non approuvée**, et une fois approuvées de nouveau, les actions `create` affichent le message, même déjà lancées.
- Si une autre fenêtre d’Inser crée la session au même moment, cette fenêtre peut afficher le message avant que l’autre ait lancé ses actions. Lancer à ce moment ne fait pas tourner l’action deux fois : si l’autre fenêtre l’a déjà lancée, le départ est refusé ou signalé ; sinon, l’autre fenêtre ne la lance plus.

## Confidentialité

- Inser transmet aux actions un environnement réduit à `PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`, `LC_CTYPE` et `TMPDIR`, plus les variables système indispensables sous Windows. Il n’y ajoute ni les variables de jetons ni la connexion à l’agent SSH. Le programme s’exécute avec les droits du compte local et peut lire les fichiers accessibles à ce compte.
- La sortie conservée est limitée aux derniers 64 Kio. Les valeurs qui ressemblent à des secrets y sont masquées (`token=`, `password:`, `Bearer …`, préfixes de jetons connus) avant d’être gardées.
- Le journal des exécutions est rangé hors du dépôt, avec les données d’Inser.

## Limites

- La vérification de l’identité d’un processus après réouverture et l’arrêt de tout son groupe sont disponibles sur macOS. Ailleurs, une exécution interrompue passe à vérifier, et l’arrêt vise le processus lancé.
- Un processus que l’action détache volontairement de son groupe n’est plus suivi par Inser.
- Les actions s’exécutent sur la machine locale uniquement.
