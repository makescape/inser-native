# Publier Inser

Inser et Orcharness sortent sous le même numéro, Orcharness en premier. Suivre la
[règle de versionnement](.claude/rules/versioning.md)
et [préparer le numéro commun](#versions-locales-sur-main) avant la distribution signée ci-dessous.

## Distribution signée

Cloudflare R2 héberge les fichiers dans le bucket dédié `inser-releases` (Europe de l’Ouest).
Le domaine public est `https://inser-releases.pulseview.app/`. Le tag annoté et la page de
version restent sur [makescape/inser-native](https://github.com/makescape/inser-native/releases).
La page donne les notes et les liens R2 avec leurs SHA-256, sans pièce jointe.

| Canal | Catalogue | Écrit par |
| --- | --- | --- |
| Dernière | `inser-catalog-latest.json` | `publish` |
| Stable | `inser-catalog.json` | `promote` |

L’archive de mise à jour est
`https://inser-releases.pulseview.app/vX.Y.Z/inser-aarch64-apple-darwin.tar.gz`,
avec `inser.app/` à la racine, signée Developer ID Application (runtime renforcé, horodatage
sécurisé), notarisée par Apple avec son ticket agrafé, ses avis de tiers dans
`Contents/Resources/`, sans attributs étendus (ni quarantaine, ni `._*`). Une archive ad hoc
(`build`, `make release`) sert aux essais locaux et n'est jamais publiée.

Pour une première installation d’une version de distribution, ouvrir le fichier
`inser.dmg` référencé dans ses notes, glisser `Inser.app` sur Applications et éjecter l’image.
Le nom affiché est **Inser**. La racine `inser.app/` du `.tar.gz` reste en minuscules pour
les mises à jour des versions déjà distribuées. L’exécutable `inser` et l’identifiant
`dev.inser.app` restent inchangés.
Pour installer Stable depuis le Terminal, voir [les contrôles et les options](docs/installation-commande.md).

```sh
curl -fsSL https://inser-releases.pulseview.app/install.sh | sh
```

La première publication initialise Stable avec un catalogue vide signé jusqu’à la
première promotion. Utiliser `sh -s -- --channel latest` à la place de `sh` pour essayer Dernière.

| Clé dans le bucket | Content-Type | Cache-Control |
| --- | --- | --- |
| `inser-catalog.json`, `inser-catalog-latest.json` | `application/json` | `no-cache` |
| `install.sh` | `text/x-shellscript` | `no-cache` |
| `vX.Y.Z/inser-aarch64-apple-darwin.tar.gz` | `application/gzip` | `public, max-age=31536000, immutable` |
| `vX.Y.Z/inser.dmg` | `application/x-apple-diskimage` | `public, max-age=31536000, immutable` |

## Accès à R2

Avant la première publication, vérifier le rattachement HTTPS du domaine au bucket et
les droits de lecture et d’écriture du Mac de publication. Conserver les règles de
cache ci-dessus sur le domaine. `publish` et `promote` vérifient la session existante avec
`bunx wrangler whoami` avant tout envoi. Aucun jeton dans le dépôt ou en argument.
Le script lit l’état du bucket via `bunx wrangler r2 object get` avec `--remote`.
Seule une clé explicitement absente autorise la création d’un objet versionné.
Pour chaque écriture, il exécute la commande suivante avec un fichier privé.

```sh
bunx wrangler r2 object put "inser-releases/$cle" --file "$fichier" --content-type "$type" --cache-control "$cache" --remote
```

## Passerelle pour les installations 0.1.0 à 0.1.3

Garder l’accès en écriture à `makescape/inser-releases` pendant la transition.
Ces installations ne lisent que les catalogues de ce dépôt sur la branche `main`
(0.1.3 : l’API GitHub de ce dépôt puis le CDN en repli ; 0.1.0 à 0.1.2 : le CDN
`https://raw.githubusercontent.com/makescape/inser-releases/main/<fichier>` seulement) et n’acceptent
que les archives sous `https://github.com/makescape/inser-releases/releases/download/`.
Une installation qui a essayé la passerelle puis est revenue en arrière (la nouvelle version n’a
pas démarré à temps) rejette durablement cette build : elle ne rejoint le nouveau canal que par
une réinstallation, avec le `.dmg` ou la commande d’installation, ou par une passerelle suivante.
Ne pas figer l’ancien dépôt avant de l’avoir vérifié.
Utiliser **`--legacy` sur publish, promote et verify**. R2 passe en premier.
L’ancien dépôt reçoit le même `.tar.gz` sous le même tag et une entrée signée avec l’ancienne
adresse, la même build, la même taille et le même SHA-256. Le `.dmg` reste sur R2.
La promotion reprend les entrées de Dernière sans recompiler. Si l’ancienne entrée manque,
relancer d’abord `publish` avec `--legacy`. Après installation, la version
passerelle consulte directement `https://inser-releases.pulseview.app/`.

Quand la passerelle est en **Stable depuis assez longtemps** pour que les installations
occasionnelles aient pu la recevoir, retirer `--legacy` des trois commandes et **archiver
`makescape/inser-releases` sans le supprimer**. Garder ses catalogues et ses archives publics
pour les anciens clients qui reviennent plus tard. Sans cette option, aucune lecture ni
écriture dans l’ancien dépôt.

## Dossiers de travail

Les deux modes ne partagent aucun dossier : ad hoc, l'app dans `target-release/packager-adhoc/` et
l'archive dans `target-release/adhoc/vX.Y.Z/` ; Developer ID, l'app dans
`target-release/packager/vX.Y.Z/` et les deux fichiers de distribution, `build.json`,
`notarization.json` et le dossier `dmg/` dans
`target-release/dist/vX.Y.Z/`. Une build ad hoc (y compris `publish --dry-run`), ou la build
Developer ID d'une autre version, ne touche donc jamais l'app signée d'une notarisation en cours ni
l'archive notarisée.

Tout passe par `scripts-release.ts` (bun), calqué sur celui du dépôt historique du harness (ex-termorcharness), sur le Mac du
propriétaire : lui seul détient la clé de signature des catalogues, le certificat Developer ID et
le profil de notarisation.

## Prérequis de la signature de distribution

Une fois par Mac, rien de tout cela n'est fourni ni deviné par le script :

1. Le certificat **Developer ID Application** de l'équipe et sa clé privée dans le trousseau de
   session (créé depuis le compte Apple Developer, rôle Account Holder). Le nom exact se lit avec
   `security find-identity -v -p codesigning` : `Developer ID Application: <Nom> (<ÉQUIPE>)`.
2. Un **profil de trousseau notarytool**, créé une fois avec
   `xcrun notarytool store-credentials <profil> --apple-id <identifiant Apple> --team-id <ÉQUIPE>`
   (mot de passe d'app demandé de façon interactive) ou avec une clé d'API App Store Connect
   (`--key`, `--key-id`, `--issuer`). Les secrets restent dans le trousseau.
3. Dans l'environnement de la commande (jamais commités) :

   ```sh
   export INSER_SIGN_IDENTITY='Developer ID Application: <Nom> (<ÉQUIPE>)'
   export INSER_NOTARY_PROFILE='<profil>'
   ```

Le script refuse une identité qui n'a pas cette forme (ad hoc `-`, Apple Development, Developer ID
Installer…) et un profil absent. Il ne passe aucun mot de passe en argument et n'en lit aucun.
Xcode 13 ou plus récent (`notarytool`, `stapler`) ; `syspolicy_check` (macOS 14 et plus) est
employé s'il existe.

## Versions locales sur main

La série commune à Inser et Orcharness part de `0.1.5`. La commande `bun packaging/preview-macos.ts`
inscrit `0.1.X+<révision Inser>` dans le binaire si les deux sources sont propres.
Pour une copie de travail modifiée, elle conserve `0.1.X+dev`. Le manifeste du
paquet embarqué identifie séparément la révision Orcharness. Le numéro court de
macOS reste la version numérique d’Inser.

Le numéro suivant se prépare depuis Orcharness, pour les deux dépôts à la fois. Vérifier
`bun scripts-release.ts bump dev --inser ../inser-native --dry-run`, puis relancer sans
`--dry-run`, une seule fois. La commande incrémente le dernier nombre sans zéro en tête, de
`0.1.9` à `0.1.10` puis de `0.1.99` à `0.1.100`, et s'arrête à `0.1.999`. Si les deux arbres
n'ont pas le même numéro, donner le numéro voulu à la place de `dev`. Elle ne crée ni commit,
ni tag, ni publication.

Publier d'abord Orcharness sous `v0.1.X`, puis [changer l'épingle](#kernel-orcharness-épinglé)
et publier Inser sous le même tag. `publish` et le workflow Linux refusent une épingle d'un
autre numéro. Le binaire Mac signé ad hoc reste sur la machine qui le compile.

Les fichiers Cargo et Packager gardent la version numérique. Pour compiler l'arbre de
travail avec le suffixe `+dev`, utiliser `env -u INSER_BUILD cargo build --release --locked -p inser-app`.
La commande de distribution `build` ci-dessous compile le commit HEAD et identifie la
version par son empreinte Git.

### Paquet Linux expérimental

Exécuter `bash packaging/linux-build-id.test.sh`. Le workflow Linux compare la version Cargo
au tag et au paquet Debian. Il vérifie que le binaire installé contient la révision exacte
sous la forme `0.1.X+abcdef0`, puis contrôle son démarrage sous Xvfb. Pour la release
GitHub, utiliser uniquement le paquet du workflow réussi sur le tag signé. Vérifier son
empreinte après publication. Ce paquet ne fait pas partie des catalogues de distribution.

### Préversion locale isolée sur Mac Apple Silicon

La [procédure du README](README.md#local-preview) construit le répertoire
`Inser.app` dans une nouvelle destination, à partir de l’arbre de travail.
La préversion ignore la détection des anciens profils termorcharness.
Elle demande le paquet décompressé produit par `scripts-package.ts`. Le script
vérifie la même version numérique dans Cargo, Packager et le manifeste,
RPC 4, les deux hôtes, le pont Claude, les licences et les empreintes des fichiers.
Il vérifie le paquet une seconde fois après la copie et après la signature ad hoc.
L’empreinte du manifeste est intégrée au binaire Rust. Une divergence interrompt
le lancement du harness sans téléchargement automatique.

Le bundle `dev.inser.app.preview` a son propre profil. Les sessions du profil
`dev.inser.app` restent dans l’application installée. Une variable explicite de
chemin de profil ou de paquet prime sur cette isolation. Le canal Stable ou
Dernière et le remplacement manuel ne sont pas proposés pour le paquet intégré.
Pour revenir à la version installée, quitter la préversion et ouvrir
`/Applications/Inser.app`. Conserver les données de la préversion pour la reprendre.

## Étapes

Exemple pour la première version passerelle si la prochaine version est 0.1.4.
Ne pas réutiliser le tag 0.1.3 déjà publié. Les commandes de distribution supposent le
trousseau et l’environnement ci-dessus, Git et gh autorisés sur les deux dépôts et Wrangler connecté.

```sh
bun scripts-release.ts bump 0.1.4
make check-mvp
make check-kernel
git status --short
# Intégrer la version, les notes docs/releases/0.1.4.txt et les sources sur main.
# Repartir du commit propre déjà poussé sur origin.
bun scripts-release.ts publish v0.1.4 --legacy --dry-run
# Relire release.md et traiter les avertissements.
bun scripts-release.ts build --notarize
bun scripts-release.ts publish v0.1.4 --legacy
bun scripts-release.ts verify v0.1.4 --legacy
# Éprouver le .dmg et la mise à jour depuis Dernière sur une ancienne installation.
bun scripts-release.ts promote v0.1.4 --legacy
bun scripts-release.ts verify --legacy
```

- **`bump X.Y.Z`** écrit la version du workspace (`[workspace.package]`) et celle de
  `packaging/Packager.toml` (d'où vient `CFBundleShortVersionString`), puis met à jour les
  membres du workspace dans `Cargo.lock` (`cargo update --workspace --offline`). Sans effet si
  tout y est déjà.
- **`build`** (ou `make release`) compile HEAD, jamais l'arbre de travail : un worktree détaché
  gardé dans `target-release/tree`, une cible cargo à part (`target-release/cargo`, pour ne pas
  bloquer `target/`), `cargo build --release --locked -p inser-app` avec
  `INSER_BUILD=<version>+<7 caractères du commit>`. Ensuite, cargo-packager crée `Inser.app`
  (`Packager.toml` du commit, format `app`). Le script prépare l’archive sous le nom
  `inser.app`, vérifie `CFBundleName` et `CFBundleDisplayName` et copie les avis de tiers dans
  `Contents/Resources/` **avant** la signature, qui les scelle. Le guide
  `GETTING_STARTED.md`, les avis `THIRD_PARTY_NOTICES.md`, `assets/file-icons/LICENSE`,
  `assets/licenses/LICENSE-LUCIDE` (Lucide et Feather), `assets/licenses/LICENSE-APACHE`
  et `assets/fonts/Geist-OFL.txt` sont contrôlés aux chemins cités. Seuls les
  installateurs hors macOS embarquent les polices Geist.
  La préparation de l’archive locale enchaîne `xattr -cr`,
  `codesign --force --sign -`, `codesign --verify --deep --strict`, l'archive
  (`COPYFILE_DISABLE=1`, `tar --no-xattrs --no-mac-metadata`) dans `target-release/adhoc/vX.Y.Z/`,
  et ses contrôles sur une copie extraite : tout sous `inser.app/`, aucun `._*`, signature valide et
  du mode attendu, version de l'`Info.plist`, build id présent dans le binaire, avis présents,
  fichiers ordinaires, lisibles et identiques à ceux du commit. Les contrôles portent sur un
  instantané privé de l'archive, lu une fois puis listé, extrait et haché : c'est cet instantané
  vérifié qui remplace l'archive précédente, et seulement une fois tous les contrôles passés.
  `build.json` à côté (remplacé ensuite, de façon atomique) garde taille, SHA-256 et mode de
  signature. Sans option, rien ne sort de la machine.
- **Le worktree `target-release/tree`** n'est jamais nettoyé de force (ni `git clean`, ni
  `checkout --force`, ni `git worktree prune`) : s'il porte un changement (fichier modifié, non
  suivi ou ignoré), la build s'arrête et le liste ; le sauvegarder, puis
  `git worktree remove --force target-release/tree`. Un dossier `tree` qui n'est pas un worktree de
  ce dépôt n'est pas supprimé non plus (le déplacer ou le vider). Seule la configuration que le
  script y écrit (`packaging/inser-release.packager.json`) est retirée d'office.
- Sur Mac, l'app contient aussi `inser-voice`, le programme d'écoute de la dictée, et
  `inser-speech`, celui de la lecture à voix haute. Ils sont signés avant elle, chacun sous son
  identifiant (`dev.inser.app.voice`, `dev.inser.app.speech`) et avec sa seule autorisation : le
  micro pour le premier (`packaging/inser-voice.entitlements`), ouvrir une bibliothèque téléchargée
  pour le second (`packaging/inser-speech.entitlements`). Une identité différente arrête la build.
  L'aperçu (`packaging/preview-macos.ts`) les embarque et les signe de la même façon. `make run` et
  `make build` les compilent à côté d'inser, et `make package` les met dans l'app :
  `tools/voice.sh` les signe alors sur place, sous le même identifiant. Sans runtime renforcé,
  aucune autorisation n'est à demander.
- **`build --notarize`** fait de même en signant Developer ID : refuse tout autre code Mach-O imbriqué
  (la signature n'emploie pas `--deep`), `codesign --force --options runtime --timestamp --sign
  "$INSER_SIGN_IDENTITY"`, vérifie autorité, chaîne Apple, équipe, horodatage et runtime ; zippe
  l'app (`ditto -c -k --keepParent`), l'envoie avec `xcrun notarytool submit --keychain-profile
  "$INSER_NOTARY_PROFILE"` (marqueur `notarization-submitting.json` posé avant, voir Reprise), note l'identifiant de soumission dans
  `target-release/dist/vX.Y.Z/notarization.json`, attend (`notarytool wait`, 2 h au plus), exige
  `Accepted` (`notarytool info`), puis `xcrun stapler staple` et `stapler validate`. La copie
  extraite de l'archive repasse codesign, le ticket agrafé (`stapler validate`),
  `spctl --assess --type execute` (« source=Notarized Developer ID » de la même équipe) et
  `syspolicy_check distribution`. Tout se passe dans `target-release/packager/vX.Y.Z/` et
  `target-release/dist/vX.Y.Z/`. `--notarize --dry-run` est refusé.
  Après l’archive, `ditto` copie la même app agrafée à côté d’un lien vers `/Applications`.
  `hdiutil` crée l’image compressée, signée Developer ID avec horodatage, puis envoyée à
  Apple avec le même profil. Après acceptation, le script agrafe une copie, vérifie
  `codesign --verify`, `stapler validate` et
  `spctl --assess --type open --context context:primary-signature`, monte en lecture seule,
  contrôle le lien, la signature, le CDHash et tous les fichiers de l’app, puis démonte.
  `build.json` conserve `dmg.size`, `dmg.sha256` et `dmg.notarization`. La build ad hoc
  reste limitée au tar.gz.
- **`publish vX.Y.Z`** refuse, avant tout accès réseau, une signature Developer ID non configurée ;
  puis un arbre modifié, un HEAD non poussé, une version de HEAD qui n'est pas X.Y.Z, un tag
  `vX.Y.Z` ailleurs que sur HEAD ou léger (ici comme sur origin, avant toute build ou
  notarisation), une version plus ancienne ou déjà prise par une autre build, et un binaire qui ne contient
  pas son build id. Il reprend l'archive du cache si elle est de ce commit, intacte, **signée
  Developer ID par l'équipe configurée et notarisée** et repasse tous les contrôles d'extraction ;
  une archive ad hoc du cache (ou un `build.json` qui le prétend sans l'être) n'est jamais
  publiée : elle est refaite signée et notarisée, ce qui l'envoie à Apple (`--rebuild` pour tout
  refaire). Il signe le nouveau catalogue avec la taille et le SHA-256 de l'instantané vérifié,
  copie ces octets-là dans un dossier temporaire privé (refus si l'archive du cache a changé
  depuis). Il pousse le tag annoté `vX.Y.Z` sur inser-native, dépose le tar.gz et le
  `.dmg` sur R2 et contrôle la taille et le SHA-256 de chacun via son URL publique.
  Il crée la page GitHub, initialise Stable si nécessaire et met à jour `install.sh`
  si ses octets diffèrent de `packaging/install.sh` du commit du tag. Il vérifie la
  copie publique octet pour octet avant de publier Dernière. Seul le tar.gz figure
  dans le catalogue. La relecture publique de chaque catalogue écrit doit donner
  la signature Ed25519 valide et le contenu prévus.
- **`promote vX.Y.Z`** copie l’entrée de Dernière dans Stable sur R2, sans recompiler.
  Il relit et vérifie Stable même à la reprise, sans réécrire une entrée identique.
  Il refuse une version dépassée. Ne promouvoir une version qu’après l’avoir installée
  et lancée depuis le canal Dernière.
- **`verify [vX.Y.Z] [--local <dossier>]`** n'a besoin que de la clé publique : signature et format
  des deux catalogues, chaque entrée, puis taille et SHA-256 de chaque archive téléchargée.
  Pour chaque version R2, le script lit la page via l’API publique de GitHub, vérifie
  le lien canonique du `.dmg`, télécharge l’image depuis R2 et compare taille et SHA-256
  aux valeurs affichées. Les mesures de l’image viennent de la page GitHub et ne sont
  pas signées par le catalogue. `--legacy` contrôle aussi la correspondance des entrées
  avec l’ancien dépôt. `--local` vérifie la sortie d’un essai à blanc.
- **`--dry-run`** (publish, promote) compile, vérifie et signe le catalogue, l'écrit à côté de
  l'archive qu'il décrit (`target-release/dist/vX.Y.Z/`, ou `target-release/adhoc/vX.Y.Z/` pour une
  ad hoc), et ne touche ni Wrangler, ni R2, ni GitHub, ni les tags, ni Apple :
  `publish --dry-run` prend l'archive Developer ID du cache (vérifiée pour l'équipe de
  `INSER_SIGN_IDENTITY` si elle est configurée, même sans `INSER_NOTARY_PROFILE`, sinon celle de
  son `build.json` ; ticket agrafé présent, mais sans
  `stapler validate`, `spctl` ni `syspolicy_check`, qui interrogent Apple et que `publish` refait
  pour de vrai), sinon l'ad hoc du cache, sinon en fait une ad hoc dans ses propres dossiers ; il
  signale ce qui bloquerait pour de vrai (signature non configurée, archive ad hoc) et refuse ce
  qui bloquera de toute façon (tag local léger ou ailleurs, équipe différente).
  Cargo travaille hors ligne. Aucune actualisation des références Git ni consultation
  des versions distantes. À blanc, `publish` simule le catalogue de cette version seule,
  `promote` lit les catalogues locaux produits par `publish` (dist puis adhoc). Avec
  `--legacy`, le sous-dossier `legacy/` contient les catalogues et la page de l’ancien
  dépôt. Les octets de l’archive sont partagés. `verify --dry-run` exige `--local <dossier>`.

## Reprise et erreurs

Une exécution interrompue se relance telle quelle.

- **R2 puis passerelle**. Garder les sorties de la build, relancer la même commande
  avec `--legacy`, sans `--rebuild`. Les fichiers versionnés déjà présents sont
  comparés au cache, jamais remplacés. En cas de divergence, restaurer les fichiers
  publiés et leur `build.json` dans `target-release/dist/vX.Y.Z/` ou changer de version.
  En cas de 404 en cache chez Cloudflare ou d’erreur réseau, le script relit l’URL publique
  du tar.gz, du `.dmg` ou de `install.sh` toutes les 15 s pendant 6 min au plus par fichier.
  Si l’erreur persiste, vérifier le domaine et le cache puis relancer la même commande.
  Si seule la passerelle manque, le script recontrôle R2 et
  complète l’ancien dépôt sans dupliquer la page, l’archive ou l’entrée de catalogue.
- **Image disque**. Dans `dist/vX.Y.Z/dmg/`, le reçu `notarization.json` est lié à la
  soumission de l’app. L’image signée originale y reste intacte. La reprise utilise son
  CDHash et son reçu. En cas de marqueur `dmg/notarization-submitting.json`, suivre la
  procédure ci-dessous pour l’image (chercher le nom du .dmg et son SHA-256), puis
  `bun scripts-release.ts notarize-reconcile v0.1.4 --dmg "$SUBMISSION_ID"` ou, uniquement
  si l’absence d’envoi est établie, `bun scripts-release.ts notarize-reconcile v0.1.4 --dmg none`.
  Relancer sans `--rebuild`. Si le démontage échoue, fermer les fichiers ouverts sur le
  volume puis relancer `hdiutil detach` sur le chemin indiqué.
- **Notarisation** : une soumission se reconnaît à ses preuves gardées, `notarization.json` et
  `inser.app` de `target-release/packager/vX.Y.Z/` au CDHash noté. Une soumission faite avant les
  dossiers par version se reprend depuis l'ancien `target-release/packager/inser.app` si son
  CDHash est celui du reçu ; cette app n'est jamais effacée ni réécrite. Tant que les preuves
  concordent, `build --notarize` ou `publish` reprend la soumission (attente, `Accepted`, agrafe)
  sans recompiler, resigner ni renvoyer ; une soumission déjà archivée (`Archived`) est reprise de
  même si l'archive est à refaire. Un `notarization.json` illisible ou incomplet, un état inconnu
  (ni `Submitted`, `In Progress`, `Accepted`, `Archived`, ni `Invalid`/`Rejected`), ou une
  soumission `Submitted`/`Accepted` dont aucune app ne concorde, arrête tout avec un diagnostic,
  sans renvoyer quoi que ce soit à Apple ni effacer le reçu : vérifier avec
  `xcrun notarytool history --keychain-profile <profil>`, restaurer l'app ou le fichier, ou
  `--rebuild` (nouvelle soumission). Un état inconnu rendu par `notarytool info` n'est pas noté :
  le reçu reste `Submitted` et la même commande reprend cette soumission. Avant toute nouvelle
  soumission, le reçu précédent est gardé dans `notarization-<identifiant>.json` (suffixe `-1`,
  `-2`… plutôt qu'écraser). Un `--rebuild` interrompu après son envoi laisse l'archive précédente
  et son `build.json` intacts : `publish` sans `--rebuild` ne les reprend pas tant que
  `notarization.json` porte, pour la même build, une autre soumission que celle du `build.json`
  (en cours, `Accepted` non archivée, ou état inconnu) ; il reprend cette soumission (ou s'arrête
  sur son diagnostic), et l'archive précédente n'est remplacée qu'une fois la nouvelle vérifiée.
  `publish --dry-run` écarte alors l'archive Developer ID sans interroger Apple ; un reçu
  illisible arrête `publish` et fait seulement écarter cette archive à blanc. Une fois l'archive
  vérifiée, seul le reçu de sa soumission (même identifiant, build, cible et CDHash, `Accepted`)
  passe `Archived` ; tout autre reçu reste tel quel et sa soumission reste reprise ou diagnostiquée.
  « toujours en cours » : relancer plus tard. Seuls `Invalid` ou
  `Rejected` laissent partir une nouvelle soumission ; le journal d'Apple de cette soumission est écrit dans
  `target-release/dist/vX.Y.Z/notarization-log-<identifiant>.json` ; s'il n'a pas pu être
  récupéré (réseau, profil), l'erreur le dit et donne la commande `xcrun notarytool log
  <identifiant>` à relancer à la main. Corriger puis relancer (nouvelle soumission). Une erreur de
  `codesign` (identité introuvable dans le trousseau, trousseau verrouillé) ou de `notarytool`
  (profil inconnu : le recréer avec `store-credentials`) s'affiche telle quelle.
- **Envoi d'issue inconnue** : avant `notarytool submit`, `target-release/dist/vX.Y.Z/notarization-submitting.json`
  (build, cible, CDHash, SHA-256 de `inser-notarize.zip`, heure) est écrit et synchronisé sur
  disque ; il n'est retiré qu'une fois l'identifiant noté dans `notarization.json`. S'il reste
  (refus ou délai dépassé de `submit`, processus tué, réponse sans identifiant, reçu non écrit),
  Apple a peut-être la soumission : `build --notarize`, `build --notarize --rebuild` et `publish`
  s'arrêtent avant de recompiler ou de renvoyer, et l'archive Developer ID du cache n'est pas
  reprise (écartée à blanc). L'app et le zip envoyés restent en place. Suivre la
  [procédure Apple pour retrouver une soumission](https://developer.apple.com/documentation/technotes/tn3147-migrating-to-the-latest-notarization-tool).

  Retrouver `inser-notarize.zip` dans l'historique de l'équipe à l'heure indiquée. Comparer
  l'état avec `info` puis, une fois le traitement terminé, le SHA-256 du zip et le CDHash
  de l'app avec le journal d'Apple. Un journal indisponible ou un traitement en cours
  ne permet pas de conclure à l'absence de soumission.

  ```sh
  xcrun notarytool history --keychain-profile "$INSER_NOTARY_PROFILE"
  # Définir SUBMISSION_ID avec l'identifiant lu dans l'historique.
  xcrun notarytool info "$SUBMISSION_ID" --keychain-profile "$INSER_NOTARY_PROFILE"
  xcrun notarytool log "$SUBMISSION_ID" --keychain-profile "$INSER_NOTARY_PROFILE"
  # Uniquement après identification de cet envoi. Adapter la version au dossier concerné.
  bun scripts-release.ts notarize-reconcile v0.1.4 "$SUBMISSION_ID"
  ```

  L'identifiant est noté `Submitted` pour la build, la cible et le CDHash du marqueur. La relance
  demande son état à Apple, et l'agrafe échoue si son ticket n'est pas celui de l'app.
  **Si l'absence de soumission est établie**, utiliser à la place
  `bun scripts-release.ts notarize-reconcile v0.1.4 none`. Cette décision
  garde le marqueur dans `notarization-submitting-abandoned[-n].json` et laisse partir un nouvel
  envoi. Un `notarization.json` présent est gardé à côté (`notarization-<identifiant>.json`), jamais
  écrasé ; celui qui note déjà la soumission de cet envoi règle le marqueur de lui-même.
  `notarize-reconcile` prend le verrou des builds et n'interroge pas Apple.
- **Archive** : celle du cache n'est remplacée qu'une fois la nouvelle vérifiée ; une build
  interrompue laisse la précédente et son `build.json` intacts. L'archive, le `.dmg` et
  `build.json` sont remplacés l'un après l'autre : une coupure entre deux renommages peut laisser
  le nouveau `.dmg` à côté de l'ancienne archive. `publish` le voit (empreintes de `build.json`)
  et refuse ; relancer `build --notarize`, qui reprend les soumissions par leurs reçus. Une archive du cache remplacée
  pendant sa vérification, ou entre sa vérification et l'envoi (une autre build en cours), arrête
  `publish` : relancer une fois l'autre build finie.
- **Builds concurrentes** : une seule build (`build`, ou celle que lance `publish`) travaille à la
  fois dans `target-release` (worktree, cible cargo, apps, archives, reçus). Chacune s'y inscrit
  (`target-release/build-locks/<pid>-<jeton>`) avant de regarder les autres : une seconde, par
  exemple deux `--rebuild` lancés ensemble, s'arrête avant de compiler, signer ou envoyer quoi que
  ce soit, en nommant le processus en cours ; lancées au même instant, les deux peuvent s'arrêter,
  jamais passer ensemble. Relancer une fois l'autre finie. L'inscription d'une build tuée ou
  plantée (processus disparu) est retirée par la suivante ; si le processus nommé n'est pas une
  build (numéro réattribué), retirer le fichier indiqué. `publish` (à blanc comme pour de vrai)
  tient ce verrou du choix de l'archive, cache compris (lecture des reçus), jusqu'à la fin de sa
  copie privée : un `build --notarize --rebuild` lancé entre-temps s'arrête avant toute soumission,
  et une build déjà en cours arrête `publish` avant ce choix. Le verrou est libéré ensuite, même sur
  erreur ; le tag, la release et le catalogue ne le tiennent pas.
- **Tag** : lu sur origin avec `git ls-remote origin refs/tags/vX.Y.Z refs/tags/vX.Y.Z^{}` (la ligne
  `^{}` donne le commit d'un tag annoté). Déjà poussé sur HEAD : gardé, rapatrié s'il manque ici, et
  pas renvoyé (même si le tag local est un autre objet sur le même commit). Posé ici seulement :
  poussé. Sur un autre commit, ou léger : refus, rien n'est réécrit.
- **Écritures concurrentes**. Réserver les écritures à un seul Mac et un seul compte
  utilisateur. Un verrou local dans `$TMPDIR/inser-releases/` sérialise `publish` et
  `promote` entre les worktrees. Le script relit le catalogue juste avant l’envoi et
  refuse un changement. Les opérations `get` et `put` sont distinctes, sans verrou
  distribué. Ne pas écrire en parallèle depuis une autre machine ou la console.
- **GitHub**. Une page déjà publique doit correspondre à celle attendue. Un brouillon
  historique peut être complété. La branche `main` de l’ancien dépôt avance uniquement
  par avance rapide.

## Format

Un catalogue est `{"catalog": "<JSON en chaîne>", "signature": "<hex Ed25519 des octets de la
chaîne>"}`. La chaîne est `{"schema": 1, "product": "inser", "releases": [{"version", "build",
"target", "size", "sha256", "url", "notes", "publishedAt"}]}`, la plus récente version en tête :
`build` vaut `<version>+<7 hex>`. Les notes de `docs/releases/X.Y.Z.txt` sont publiques,
une par ligne. En l’absence du fichier, les sujets des commits depuis le tag précédent
servent de notes (20 au plus, 200 octets chacun). La page GitHub reprend le guide bilingue
du commit, la cible, la build, le lien et le SHA-256. Relire le fichier `release.md` à côté
de l’archive lors de l’essai à blanc. `publishedAt` est une date RFC 3339. Un catalogue garde
les 8 versions les plus récentes et reste sous 64 Kio ; la signature de l'existant est vérifiée
avant de le réécrire.

## Fraîcheur des catalogues servis

L’app lit un seul fichier sur le domaine R2, en 25 s au plus. Un 404 indique un canal
vide. Une panne reste une erreur. Sur 429 ou 503 avec `Retry-After`, le téléchargement
est différé pour cette URL pendant le délai demandé, tant que l’app reste ouverte.
L’adresse de l’archive doit correspondre exactement à la version et à la cible signées.

Seul le catalogue historique du harness conserve la lecture de l’API GitHub puis du
CDN en repli sur `makescape/termorcharness-releases`, branche `main`. Pour les anciennes
installations d’Inser, `--legacy` conserve la vérification de l’API et du CDN de
`makescape/inser-releases`. Le CDN peut servir l’ancienne copie cinq minutes.
Après un commit historique, le script attend la confirmation de l’API jusqu’à 60 s,
puis prévient s’il faut relancer `verify --legacy`.

## La clé

`INSER_RELEASE_KEY`, sinon `~/.config/codeharness/release-signing-key.pem` (Ed25519, PKCS8 PEM),
la même que celle du harness ; sa moitié publique, `release-signing-public.pem` à côté (ou
`INSER_RELEASE_PUBLIC_KEY`), doit lui correspondre et être une des clés de catalogue de l'app. Le
script ne fait que la lire pour signer : ne jamais la copier ailleurs, l'afficher ni la commiter.

Pour vérifier une signature à la main (`/usr/bin/openssl` est LibreSSL, sans Ed25519) :

```sh
f=target-release/dist/v0.1.0/inser-catalog-latest.json
bun -e "const e=JSON.parse(await Bun.file('$f').text());await Bun.write('/tmp/c',e.catalog);await Bun.write('/tmp/s',Buffer.from(e.signature,'hex'))"
/opt/homebrew/opt/openssl@3/bin/openssl pkeyutl -verify -pubin -inkey ~/.config/codeharness/release-signing-public.pem -rawin -in /tmp/c -sigfile /tmp/s
```

## Kernel Orcharness épinglé

Décision de [DEV-INS-15](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-15) :
le Kernel **évolue avec Inser**. Chaque version d'Inser embarque une épingle par cible couverte
(`pinned_kernel_for` dans `crates/inser-core/src/harness/package.rs`, avec `KERNEL_BUILD` et
`KERNEL_RELEASE_URL`) : URL d'une release publique du dépôt officiel, taille et SHA-256 de
l'archive. Stable et Dernière proposent la même épingle. Il n'y a ni catalogue autonome du
Kernel, ni lecture de l'API GitHub, ni résolution de « latest » : aucune requête dynamique, donc
pas de plafond d'API à gérer. Une archive inaccessible (HTTP 403) et une limite
de requêtes (HTTP 429) ont des messages distincts. Avec curl 7.84 ou ultérieur,
[`%header{retry-after}`](https://curl.se/docs/manpage.html#-w) fournit le
[délai en secondes ou la date HTTP](https://www.rfc-editor.org/rfc/rfc9110.html#section-10.2.3).
Sur 403, 429 ou 503, Inser diffère les autres essais pour cette URL pendant le délai
demandé, tant que l’application reste ouverte. Les versions antérieures de curl
ne transmettent que le code HTTP. Le téléchargement ne se relance pas en boucle.

| Cible | Archive (tag `v0.1.7`) | Octets | SHA-256 | Contenu |
| --- | --- | ---: | --- | --- |
| `aarch64-apple-darwin` | `orcharness-kernel-aarch64-apple-darwin.tar.gz` | 61 616 871 | `6dfe13d8f5706d5ee8d6b5df0c60488ba98f0b99e8e7395ee22d90ab068a91d0` | Kernel et Bash |
| `x86_64-unknown-linux-gnu` | `orcharness-kernel-x86_64-unknown-linux-gnu.tar.gz` | 74 115 445 | `1aa995c9384c70e4c3e01500067e863b77ca979d41f93679cdd9a9a69dc39962` | Kernel et Bash |
| `x86_64-pc-windows-msvc` | `orcharness-kernel-x86_64-pc-windows-msvc.tar.gz` | 69 501 607 | `27761b5ce8bc08433f0e1b7a73d2fb74b3aaeb41143c799f5973c33d5a581972` | Kernel |

[Préversion Orcharness v0.1.7](https://github.com/makescape/orcharness/releases/tag/v0.1.7),
build `0.1.7+5e09c64`, [révision source](https://github.com/makescape/orcharness/commit/5e09c64dd5277a97a895ac2adb77318635940789).
Les trois archives partagent le protocole RPC 4. Les tailles, le fichier `SHA256SUMS`,
les manifestes et les fichiers internes ont été contrôlés. Les autres cibles gardent
une installation manuelle. Seul le binaire macOS validé sur une copie de profil
peut servir à la reprise de cette série.

Avant qu'une épingle ne remplace quoi que ce soit : URL sous
`https://github.com/makescape/orcharness/releases/download/`, taille, SHA-256 de l'archive,
cible, protocole du manifeste (4 ; plus récent : « mets Inser à jour »), chaque fichier épinglé,
Bash présent sur Mac et Linux, puis réponse du Kernel à `--rpc-protocol` dans un dossier jetable (le
daemon actif n'en voit rien). Un candidat refusé laisse `current.txt`, `fallback.txt` et les
dossiers tels quels. Une épingle acceptée est posée à côté et prise au prochain démarrage ; si
elle ne démarre pas, Inser revient au dernier paquet démarré de la même famille. Un paquet
choisi à la main (`tiers.txt`) reste prioritaire sur les deux canaux, y compris un Kernel sans
Bash.

Changer d'épingle, dans une nouvelle version d'Inser :

1. Utiliser le tag signé d’Orcharness qui porte le numéro de cette version d’Inser, avec sa
   release GitHub publiée. Refuser un brouillon.
2. Relever taille et SHA-256 dans les métadonnées **et** le `SHA256SUMS` de ce même tag,
   télécharger chaque archive couverte, vérifier ses octets et son `harness.json` (RPC 4, cible,
   Bash épinglé sur Mac et Linux, aucun `--data`).
3. Sur Mac, essayer l'archive extraite avec `INSER_HARNESS_PACKAGE` dans un profil jetable.
4. Mettre à jour `pinned_kernel_for`, `KERNEL_BUILD`, `KERNEL_RELEASE_URL` et le test
   `each_covered_target_has_one_official_pin_shared_by_both_channels`, puis vérifier la procédure de publication d’Inser.
5. Reprise d'un profil termorcharness : elle n'accepte un Kernel que si le SHA-256 de son
   binaire figure dans `verified_kernels` (`crates/inser-core/src/harness/recovery/start.rs`).
   Une recompilation du même commit change cette empreinte. Y ajouter celle de
   `bin/orcharness-kerneld` de l'archive extraite, puis rejouer le contrôle réel, et ne garder
   l'entrée que s'il passe :
   `INSER_REAL_KERNEL=<dossier extrait> cargo test --locked -p inser-core --lib real_kernel_opens -- --ignored`.

Une ancienne version d’Inser retrouve son paquet s’il fonctionne. Une mise à jour ou une
réparation automatique passe de `0.0.X` à `0.1.X`, mais ne franchit pas la frontière avec les
versions historiques, aux numéros plus élevés. Une distribution autonome du Kernel (indépendante d'Inser) reste une demande
ouverte, à décider avant tout catalogue Orcharness.

**Ancien catalogue (ex-termorcharness, `makescape/termorcharness-releases`).** Il ne sert plus
qu'aux profils historiques (RPC 1 et 2) :
réparation et mise à jour dans leur famille, jamais de bascule seule vers le Kernel. Ne pas le
retirer avant que la reprise coordonnée de
[DEV-INS-13](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-13) soit livrée et
prouvée, et qu'une version d'Inser garde le démarrage hors ligne des paquets historiques déjà
installés sans lui.

[Le contrôle natif](.github/workflows/package-pin.yml) doit réussir sur Mac Apple Silicon,
Linux x64 et Windows x64 pour chaque tag. Il vérifie la récupération de l’archive officielle
dans un répertoire vierge sur les deux canaux, le protocole RPC 4 et la réutilisation hors
ligne. Les tests de transition utilisent des paquets de test pour reproduire une panne,
un changement concurrent et un retour au dernier paquet sain.

Si le contrôle Mac est annulé avec « The job was not acquired by Runner », GitHub n’avait
pas de Mac libre : rien n’a été testé. Le relancer, ou désigner un autre Mac par la variable
GitHub `MACOS_RUNNER` du dépôt, par exemple `blacksmith-6vcpu-macos-15` une fois
l’application Blacksmith installée sur ce dépôt. Supprimer la variable revient au Mac de
GitHub. Le paquet natif d’Orcharness lit une variable du même nom, à régler dans son dépôt.

Pour qualifier l’application Windows complète, essayer aussi la mise à jour et le retour
au paquet précédent depuis l’interface, puis le nettoyage avec un fichier encore ouvert
par le daemon. Installer une archive vérifiée depuis Réglages › Application ou désigner
un dossier avec `INSER_HARNESS_PACKAGE` si l’installation automatique échoue.

### Recette des appareils associés

Pour [MOB-02](docs/association-appareils.md), vérifier le refus de production sans transport et la simulation isolée D39. Toute distribution doit conserver la simulation désactivée. Les tests de l’hôte en mémoire ne certifient ni un transport distant ni un appareil physique.

## Tests

`bun test ./scripts-release.test.ts ./packaging/install.test.ts ./e2e/run.test.ts`
couvre le cache et le type de chaque objet, la copie de l’installateur, les contrôles
publics, le refus d’une archive différente et la reprise de `publish --legacy` entre
R2 et l’ancien dépôt. Wrangler, le domaine public, GitHub et les outils Apple sont
simulés. Le test vérifie les deux soumissions de notarisation et l’absence de doublon
à la reprise, y compris si l’interruption précède la création de la page GitHub.

`bun test ./scripts-release.test.ts` vérifie les règles des catalogues, la lecture et l’écriture
des versions, `promote` sur R2 simulé et `verify --local`, avec
une clé jetable ; la configuration de signature, les sorties de codesign, spctl et notarytool,
le refus d'une archive ad hoc (app factice signée ad hoc, extraite), les avis embarqués, la reprise
du tag annoté et le refus d'un tag léger avant notarisation contre des dépôts nus temporaires, et
le plan de la release. S'y ajoutent l'instantané vérifié (archive remplacée pendant ses contrôles)
et la copie privée envoyée, les contrôles d'une archive Developer ID à blanc (sans Apple) et pour
de vrai, l'équipe configurée (même sans profil de notarisation), la reprise et le diagnostic de
`notarization.json` (états inconnus refusés, reprise depuis l'ancien dossier commun, dossier d'app
par version, reçu précédent gardé, archive du cache écartée tant qu'une soumission plus récente
de la même build attend, seul le reçu de l'archive vérifiée noté `Archived`), l'envoi d'issue
inconnue (refus, réponse sans identifiant, processus tué par SIGKILL, reçu non écrit : marqueur
gardé, aucun renvoi, cache écarté, `notarize-reconcile`), le journal de rejet
non récupéré, une seule build à la fois (builds simulées dans d'autres processus : seconde
build refusée, build tuée reprise, lancements simultanés jamais superposés, `--rebuild` refusé
pendant le choix et la copie de `publish`, verrou libéré après la copie ou une erreur), et le worktree de build
jamais nettoyé de force (dépôts temporaires). Les
outils d'Apple y sont de faux scripts en tête de `PATH`, vérifiés par une sonde avant usage. Ils
ne signent rien avec une identité, n'envoient rien à Apple ni à GitHub, et refusent tout Git autre
que local.

### Remplacement sur deux volumes sous macOS

Recette de [DEV-INS-4](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-4).
Depuis la racine, dans un shell de test dédié, prendre deux bundles de test signés `A` et `B`
dont les chemins absolus se terminent par `inser.app`. Affecter à `ancienne` et `nouvelle`
leurs identifiants `INSER_BUILD` respectifs. Pour chaque ligne, repartir d’un dossier neuf,
avec `taille`, `attendue` et `delai` choisis dans le tableau.

| Cas | Taille de l’image | Build attendue par le script | Délai en secondes | Résultat à contrôler |
|---|---|---|---|---|
| Copie | `610m` | `$nouvelle` | 25 | Code 0, démarrage de B, disparition de la copie de A. |
| Mauvais démarrage | `610m` | Un autre identifiant plus récent que B | 8 | Code 1, B écrit son propre identifiant, puis A revient et redémarre. Le reçu indique `rejected=yes`. |
| Cible pleine | `270m` | `$nouvelle` | 25 | Code 1, `ditto` signale le manque de place, A reste intacte et redémarre. Le reçu indique `rejected=no`. B reste prête. |

Adapter les tailles aux bundles. Pour le dernier cas, l’image seule doit avoir la place pour
A et trop peu pour A et B ensemble. Laisser les données et le bundle préparé sur le disque du Mac.

```sh
: "${A:?}" "${B:?}" "${ancienne:?}" "${nouvelle:?}" "${taille:?}" "${attendue:?}" "${delai:?}"
labo=$(mktemp -d "${TMPDIR:-/tmp}/inser-recette.XXXXXXXX") || exit 1
volume="$labo/volume"
app="$volume/Applications/inser.app"
donnees="$labo/profil/local/app-update"
candidate="$donnees/$(printf '%s' "$attendue" | tr '+' '_')/inser.app"
mkdir -p "$volume" "$donnees" || exit 1
hdiutil create -size "$taille" -fs HFS+ -volname InserTest "$labo/test.dmg" || exit 1
hdiutil attach -nobrowse -noautoopen -mountpoint "$volume" "$labo/test.dmg" || exit 1
if [ "$(stat -f %d "$volume")" = "$(stat -f %d "$donnees")" ] ||
   ! ditto "$A" "$app" || ! ditto "$B" "$candidate"
then
  hdiutil detach "$volume"
  exit 1
fi
df -k "$volume"
export HOME="$labo" CFFIXED_USER_HOME="$labo" INSER_DATA_DIR="$labo/profil" INSER_HARNESS=mock
export TERMORCHARNESS_DATA="$labo/harness" ORCHARNESS_KERNEL_DATA="$labo/orcharness"
export ORCHARNESS_BASH_DATA="$labo/orcharness-bash"
```

Lancer A avec `"$app/Contents/MacOS/inser" --agents & pid=$!` et attendre
`$donnees/started.txt` égal à `$ancienne`. Fermer cette instance, puis déplacer le marqueur
initial pour prouver qu’une relance en produit un nouveau. Observer `rollback.txt` **pendant**
le remplacement. Si B n’a pas été lancée, [A lit et retire ce fichier](crates/inser-core/src/app_update/mod.rs#L628-L650)
dès sa relance. Le journal conserve la cause.

```sh
: "${pid:?}"
mv "$donnees/started.txt" "$labo/demarrage-initial.txt" || exit 1
(
  i=0
  while [ "$i" -lt 2000 ] && [ ! -f "$donnees/rollback.txt" ]; do
    [ "$attendue" = "$nouvelle" ] && [ -f "$donnees/started.txt" ] && exit 0
    sleep 0.02
    i=$((i + 1))
  done
  cp "$donnees/rollback.txt" "$labo/diagnostic.txt"
) &
observateur=$!
code=0
INSER_SWAP_PARENT="$pid" /bin/sh crates/inser-core/src/app_update/swap.sh \
  "$pid" "$app" "$candidate" "$ancienne" "$attendue" "$donnees" 10 "$delai" --agents \
  >"$donnees/swap.log" 2>&1 || code=$?
printf 'Code de sortie %s\n' "$code"
wait "$observateur"
codesign --verify --deep --strict "$app"
```

Attendre le nouveau marqueur, comparer les SHA-256 des fichiers installés à ceux du bundle
attendu et vérifier l’absence de `inser.app.swap.*`, `swap.transaction` et `swap.lock`.
Fermer uniquement l’instance de test, puis exécuter `hdiutil detach "$volume"`, y compris si
un contrôle échoue. [Résultats sur Mac avec puce Apple](docs/reviews/2026-12-15-revue-opentrack-inser.md).
