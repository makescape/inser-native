# Client Android · MOB-04

[DEV-INS-76](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-76) · [US45](../../docs/features/parite-agents/008-distance-partage/spec.md#us45) · [Contrat `inser.mobile/1`](../contract/README.md) · [Recette](RECETTE.md)

Compagnon Inser natif pour téléphone et tablette Android : Java, `Activity` et `View`, ressources Android, aucune dépendance, aucun Gradle. Paquet de développement `lab.inser.companion.dev`, minSdk 26, targetSdk 36.

Aujourd’hui, **aucun hôte réel ne sert le contrat mobile**. Au démarrage, l’application est vierge : état « Aucun hôte associé », aucune donnée, aucun appel. Un essai de développement se lance seulement à la main. Il interroge en lecture un double synthétique local construit sur `mobile/contract/v1/fixtures.json`, et un bandeau l’identifie en permanence : identifiant d’essai, appareil, compte, version du contrat.

## Contenu

| Chemin | Rôle |
|---|---|
| `app/java/lab/inser/companion/core/` | Cœur indépendant d’Android, compilable avec `javac` seul : JSON strict (`Json`, `Obj`), types et vérification du contrat (`Contract`, `Wire`), suivi du fil (`Timeline`), double en lecture (`DevDouble`), navigation et reprise (`Companion`, `Screen`, `Msg`, `Text`), états de capture (`Fixtures`) |
| `app/java/lab/inser/companion/app/` | Couche Android : `MainActivity` (bord à bord, insets, retour prédictif, un ou deux volets, accessibilité), `Holder` (survit aux recréations), `Labels` (libellés EN puis FR) |
| `app/res/` | Mises en page sans troncature, thèmes clair et sombre (tokens de `DESIGN.md`), chaînes `values/` (EN) et `values-fr/`, `two_pane` à partir de 720 dp, règles d’extraction et langues par application |
| `build.sh` | Construction locale de l’APK débogable signé avec une clé de test jetable |
| `test.sh` | Tests natifs du cœur sur JVM (rejeu de `cases.json` et `timeline.json`, navigation, reprise, refus, accessibilité) |
| `tests/android.test.ts` | Contrôles des vrais fichiers : manifeste, chaînes FR et EN, identifiants, mises en page, script de construction |

## Construire

Prérequis : `ANDROID_HOME` désigne un SDK local à plat contenant `platforms/android-36/android.jar` et `build-tools/36.0.0/` (`aapt2`, `d8`, `zipalign`, `apksigner`), et un JDK 17 (`JAVA_HOME` ou `PATH`). `ANDROID_JAR` et `ANDROID_BUILD_TOOLS` permettent de désigner ces outils autrement.

```sh
bash mobile/android/build.sh "/chemin/privé/hors dépôt/sortie-apk"
```

Le script accepte les chemins avec espaces et ne dépend pas du dossier courant. Il refuse une sortie dans le dépôt ou déjà remplie, la crée en `umask 077`, puis enchaîne `aapt2 compile`, `aapt2 link` (`--debug-mode`), `javac` (Java 8, `android.jar` comme classes d’amorçage), `d8`, `zip`, `zipalign`, `apksigner sign` et `apksigner verify`. La clé de test est créée dans la sortie puis effacée dès la signature : chaque construction a une signature différente. Aucun réseau, aucune installation, aucun `adb`.

Le contrat est embarqué **tel quel** : `mobile/contract/v1/{contract,fixtures,cases,timeline}.json` est copié dans `assets/contract/v1/` de l’APK et comparé octet par octet aux sources. Aucune copie n’est versionnée sous `mobile/android/`. Au lancement, `Contract.verify` compare `contract.json` aux types du client. En cas d’écart, l’essai est désactivé et l’erreur est affichée.

Sorties : `inser-companion-dev.apk`, `apksigner-verify.txt`, `badging.txt` (paquet, SDK, débogable, aucune permission), `work/` (intermédiaires).

## Tester

```sh
bash mobile/android/test.sh            # tous les tests du cœur, JDK 17
bash mobile/android/test.sh mob04_2    # filtre ; un filtre vide de résultat échoue
bun test ./mobile/android/tests/android.test.ts
```

Un succès sur le double ne remplace ni la vérification sur appareil ni celle du contrat réel. Voir [RECETTE.md](RECETTE.md).

## Règles tenues par le client

- **Démarrage vierge.** Rien n’est lu ni appelé avant une action délibérée. Les préférences ne contiennent que des identifiants de sélection, sont exclues de la sauvegarde et du transfert d’appareil, et sont effacées à la fin de l’essai.
- **Lecture seule.** Le client n’envoie que `mobile_hello`, `mobile_sessions`, `mobile_snapshot` et `mobile_events` (`Companion.ALLOWED`). Le double refuse de servir `mobile_decide` et `mobile_receipt`. Aucune file différée.
- **Identité de l’hôte.** Les deux hôtes s’appellent « Atelier ». Chaque ligne, titre et identifiant de test porte l’identifiant stable (`host-a`, `host-b`). Projets, sessions et demandes sont toujours qualifiés par l’hôte.
- **Une seule destination.** Une réponse tardive, d’une autre destination, d’un autre hôte, d’une autre session ou d’un essai terminé est ignorée. Un clic périmé ou un double appui n’ouvre rien de plus.
- **Reprise.** L’état sauvé (Bundle et préférences privées) se limite à `trial`, `device`, `account`, `dest`, `host`, `project` et `session`. Le fil reste en mémoire. Après recréation ou mort du processus, la sélection est revalidée par `mobile_hello` puis `mobile_sessions` avant tout affichage, puis le fil est relu par instantané et curseur. Un état altéré donne un démarrage vierge.
- **Refus.** `revoked` purge tout ce qui vient de l’hôte et quitte ses écrans. `not_paired` et `grant_expired` sortent de l’hôte avec un message. `not_found` ramène à la liste sans rien révéler. Un hôte injoignable laisse la vue en place, signale l’état et propose de réessayer. Rien n’est rejoué seul.
- **Fenêtres.** Bord à bord avec insets système, encoche et clavier. Retour prédictif sur Android 13 et plus (rappel inscrit seulement quand une destination précède). Téléphone : un volet. À partir de 720 dp : sessions et fil côte à côte, mêmes destinations. À une taille de texte supérieure à 130 %, un écran de moins de 480 dp de haut garde un seul volet pour le fil. Le bouton « Détails de l’essai » permet de montrer ou de masquer les identifiants en fenêtre étroite ou basse. Rotation, multi-fenêtre, taille de police et langue recréent l’activité, qui reprend la même destination.
- **Accessibilité.** Textes en `sp` sans troncature, cibles de 48 dp, titres marqués, région vivante pour l’état, action nommée et `resource-id` stable par ligne (`host.host-b`, `session.host-b.ses-1`, `event.host-b.ses-1.4`, `request.host-b.ses-1.req-1`), focus ramené au titre à chaque changement de destination.

## Extension MOB-05 à MOB-09

Ce qui est prêt, sans être branché :

| Ticket | Point d’entrée |
|---|---|
| MOB-05 | `Timeline` applique déjà les pages, la déduplication et les trous. `Companion` rattrape par curseur au retour au premier plan. Reste : pagination visible, date de dernière synchronisation, historique incomplet détaillé. |
| MOB-06 | `Companion.Store` sépare la persistance. Le brouillon devra être qualifié par compte, appareil, hôte, projet et session, comme `saveState`. |
| MOB-07 | `Wire.RequestView`, `Wire.Resolution` et `Wire.Refusal` décodent et réencodent la demande, le diff borné et les refus. Ajouter `mobile_request`, puis `mobile_decide` et `mobile_receipt` à `Companion.ALLOWED` exigera un emplacement de décision équivalent à `DecisionSlot` du contrat Rust. |
| MOB-08 | `Wire.alertPayload` n’accepte que `{ contract, alert }`. `Wire.AlertRef` décode `mobile_alert_open`. Aucune notification ni permission n’est déclarée. |
| MOB-09 | `Contract.Handling.PURGE` et `Companion.purgeHost` retirent déjà les données d’un hôte révoqué. Une copie hors ligne n’est pas effaçable à distance. |

## Limites

- Le seul hôte est le double synthétique local. Le contrat réel n’expose aucune méthode `mobile_*` (voir les divergences dans [le contrat](../contract/README.md#divergences-avec-le-contrat-réel-du-dépôt)).
- L’association réelle (MOB-02) n’existe pas : l’essai simule des appareils déjà associés.
- Les libellés passent par les ressources Android et non par `tr` et `tr_format` du bureau.
- Le cœur utilise son propre lecteur JSON strict plutôt que `org.json` : il refuse les clés en double et les nombres approximatifs, et il s’exécute aussi sur JVM pour les tests.
