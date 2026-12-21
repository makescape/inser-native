# Recette Developer ID et notarisation d'inser.app

Recette de [DEV-INS-1](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-1). Elle
prouve sur de vrais bundles ce que les tests sur doubles ne peuvent pas prouver : la signature
Developer ID, le ticket agrafé, l'ouverture après un téléchargement par Safari et la conservation
des autorisations macOS d'une version à l'autre. La chaîne elle-même est décrite dans
[RELEASE.md](../RELEASE.md) (prérequis, `build --notarize`, reprise et erreurs). Cette page ne la
remplace pas.

Tant qu'une ligne de la grille finale n'est pas remplie avec sa preuve, le critère reste **non
validé**. Un succès des tests sur doubles ne vaut pas validation.

## Qui fait quoi

| Étape | Où | Qui |
|---|---|---|
| 0. Tests sur doubles | Bac à sable du coordinateur | Coordinateur |
| 1 à 3. Builds notarisées et contrôles | Mac de publication | Propriétaire du certificat et du profil de notarisation |
| 4 et 5. Safari et autorisations | Session macOS de test dédiée, sur un second Mac si possible | Recetteur |

Le certificat, le profil `notarytool` et les identifiants restent dans le trousseau du Mac de
publication. Ils ne sont jamais copiés, cités ni joints à un rapport. Dans les preuves, remplacer
le nom et l'équipe par `<Nom>` et `<ÉQUIPE>` si le rapport sort de l'équipe.

## Ce que l'outillage garantit déjà

Les contrôles suivants arrêtent `build --notarize` et `publish` avant toute publication. Ils sont
couverts par `scripts-release.test.ts` avec de faux outils d'Apple.

- Une identité de la forme `Developer ID Application: <Nom> (<ÉQUIPE>)` et un profil de
  notarisation sont exigés. Rien n'est deviné.
- La signature produite doit avoir l'autorité Developer ID Application, la chaîne Apple, l'équipe
  configurée, l'horodatage sécurisé et le runtime renforcé.
- L'identifiant signé doit être `dev.inser.app`, celui de `packaging/Packager.toml`. Avec
  l'équipe, il forme l'exigence désignée à laquelle macOS (TCC) rattache les autorisations. Un
  autre identifiant arrête la build **avant** l'envoi à Apple.
- La notarisation n'est acquise qu'à l'état `Accepted`. Le ticket est ensuite agrafé et validé.
- La copie extraite de l'archive repasse `codesign --verify --deep --strict`, le ticket agrafé,
  `stapler validate`, `spctl` (source `Notarized Developer ID`, même équipe) et `syspolicy_check`.
- Une interruption reprend la même soumission. Un envoi d'issue inconnue n'est jamais refait sans
  `notarize-reconcile`. Une archive ad hoc n'est jamais publiée.

## 0. Tests sur doubles (coordinateur)

Depuis la racine du worktree, dans un bac à sable sans trousseau ni profil réel :

```sh
bun test ./scripts-release.test.ts -t "signature de distribution|notarisation reprise ou refusée"
bun test ./scripts-release.test.ts -t "identifiant signé de Packager.toml"
bun test ./scripts-release.test.ts
```

Sous macOS, ces tests lancent `/usr/bin/codesign --sign -` (ad hoc) sur des apps factices du dossier
temporaire. Ils exécutent aussi `scripts-release.ts notarize-reconcile` contre un dossier jetable.
Ils n'utilisent aucune identité, n'envoient rien à Apple et ne lisent aucun trousseau.

## 1. Deux builds notarisées dans un dossier dédié (propriétaire)

Le critère sur les autorisations demande **deux versions Developer ID successives**. Le passage de
la 0.1.2 (ad hoc) à la première version Developer ID change forcément l'exigence désignée : macOS
redemandera alors les autorisations **une fois**. Ce passage ne prouve rien pour le critère.

Utiliser un dossier de builds dédié pour ne pas toucher `target-release/`, puis deux versions de
test qui ne seront jamais publiées. Ces versions sont faites sur une branche jetable.

```sh
export INSER_RELEASE_DIR="$HOME/inser-recette-developer-id"   # dossier neuf, hors du dépôt
export INSER_SIGN_IDENTITY='Developer ID Application: <Nom> (<ÉQUIPE>)'
export INSER_NOTARY_PROFILE='<profil>'
git switch -c recette/developer-id
bun scripts-release.ts bump 0.98.0 && git commit -am "recette 0.98.0"
bun scripts-release.ts build --notarize          # version N
bun scripts-release.ts bump 0.98.1 && git commit -am "recette 0.98.1"
bun scripts-release.ts build --notarize          # version N+1
```

Pour chaque version, conserver la sortie de la commande, `build.json` et `notarization.json` de
`$INSER_RELEASE_DIR/dist/v0.98.x/`. Vérifier les points suivants :

- `build.json` porte `"signing": "developer-id"`, l'équipe attendue et l'identifiant de soumission.
- `notarization.json` porte ce même identifiant, la même build et l'état `Archived`.
- Aucun `notarization-submitting.json` ne reste.

Ne pas pousser la branche ni les tags. Ne lancer ni `publish` ni `promote`.

## 2. Contrôles sur la copie extraite (propriétaire)

Pour chacune des deux archives, dans un dossier neuf :

```sh
labo=$(mktemp -d "${TMPDIR:-/tmp}/inser-devid.XXXXXXXX") || exit 1
tar -xzf "$INSER_RELEASE_DIR/dist/v0.98.0/inser-aarch64-apple-darwin.tar.gz" -C "$labo"
app="$labo/inser.app"
codesign --verify --deep --strict --verbose=2 "$app"
codesign -dvvv "$app" 2>&1 | grep -E '^(Identifier|Authority|TeamIdentifier|Timestamp|CodeDirectory)'
codesign -d -r- "$app"
xcrun stapler validate "$app"
spctl --assess --type execute -vvvv "$app"
syspolicy_check distribution "$app"                  # macOS 14 et plus
plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist"
plutil -extract CFBundleVersion raw "$app/Contents/Info.plist"
```

Résultats attendus :

- `Identifier=dev.inser.app`.
- `Authority` vaut successivement `Developer ID Application: <Nom> (<ÉQUIPE>)`,
  `Developer ID Certification Authority`, puis `Apple Root CA`.
- `TeamIdentifier=<ÉQUIPE>`, `Timestamp=…` et `flags=…(runtime)` sont présents.
- `codesign -d -r-` affiche
  `designated => identifier "dev.inser.app" and anchor apple generic and … certificate leaf[subject.OU] = <ÉQUIPE>`.
  Cette ligne doit être **identique** pour N et N+1.
- `stapler validate` affiche `The validate action worked!`.
- `spctl` affiche `accepted`, `source=Notarized Developer ID` et `origin=Developer ID Application: <Nom> (<ÉQUIPE>)`.
- Les versions de `Info.plist` sont `0.98.0`, puis `0.98.1`. Aucune date n'y figure.

## 3. Reprise après interruption (propriétaire, facultatif mais recommandé)

À faire sur une troisième version de test (par exemple `0.98.2`) pour ne pas mélanger les reçus.

1. Lancer `build --notarize`, puis l'interrompre par Ctrl-C pendant l'attente
   (`attente de la notarisation …`).
2. Relancer la même commande. La sortie doit annoncer
   `soumission <id> reprise, … n'est ni recompilée ni resignée`.
3. `xcrun notarytool history --keychain-profile "$INSER_NOTARY_PROFILE"` ne doit montrer
   **qu'une** soumission `inser-notarize.zip` pour cette build.

Pendant `notarytool submit`, une interruption laisse `notarization-submitting.json`. La suite est
alors celle de [RELEASE.md, « Envoi d'issue inconnue »](../RELEASE.md#reprise-et-erreurs) :
retrouver la soumission dans l'historique, puis `notarize-reconcile`. Ne jamais relancer à
l'aveugle.

## 4. Téléchargement par Safari (recetteur)

Utiliser une session macOS de test dédiée, idéalement sur un second Mac où le certificat n'a jamais
été installé. Servir l'archive N depuis un dossier neuf qui ne contient qu'elle :

```sh
depot=$(mktemp -d "${TMPDIR:-/tmp}/inser-safari.XXXXXXXX") || exit 1
cp "<archive N>" "$depot/"
cd "$depot" && python3 -m http.server 8765 --bind 127.0.0.1
```

Sur le Mac de test, ouvrir `http://127.0.0.1:8765/` dans Safari (ou l'adresse du Mac de
publication sur le réseau local), puis télécharger `inser-aarch64-apple-darwin.tar.gz`.

1. `xattr -p com.apple.quarantine ~/Downloads/inser-aarch64-apple-darwin.tar.gz` doit afficher une
   valeur. Sans quarantaine, l'essai ne prouve rien.
2. Extraire l'archive par double-clic dans le Finder (Utilitaire d'archive), si Safari ne l'a pas
   déjà fait. Vérifier que `inser.app` extraite porte aussi `com.apple.quarantine`.
3. **Couper le réseau** (Wi-Fi et Ethernet), puis ouvrir `inser.app` par double-clic. Le seul
   message admis est « inser est une app téléchargée depuis Internet. Voulez-vous vraiment
   l'ouvrir ? ». Un message « ne peut pas être ouvert », « développeur non identifié » ou « Apple
   ne peut pas vérifier » fait échouer le critère. Aucun clic droit > Ouvrir, aucun passage par
   Réglages > Confidentialité, aucun `xattr -d` : ce seraient des contournements.
4. Rétablir le réseau, puis déplacer l'app dans `/Applications` et la relancer.

Vérifier le critère sur le `.tar.gz` et sur le `.dmg` que `build --notarize` produit : ouvrir
l'image, glisser `inser.app` sur Applications, éjecter l'image, puis lancer l'app.

## 5. Autorisations conservées de N à N+1 (recetteur)

Toujours dans la session de test dédiée, avec N installée dans `/Applications` par l'étape 4 :

1. Avec N, ouvrir un projet situé dans `~/Documents`, puis un autre dans `~/Desktop` et dans
   `~/Downloads`. Accorder chaque accès demandé et noter la liste des demandes.
2. Vérifier dans Réglages Système > Confidentialité et sécurité > Fichiers et dossiers que
   « inser » apparaît avec ces accès.
3. Quitter N. Télécharger N+1 par Safari comme à l'étape 4, extraire, puis **remplacer**
   `/Applications/inser.app` par N+1 au même emplacement.
4. Lancer N+1, puis rouvrir les trois projets. **Aucune** demande d'autorisation ne doit
   apparaître. Vérifier que « inser » n'apparaît qu'une fois dans Fichiers et dossiers.
5. Comparer `codesign -d -r- /Applications/inser.app` à la ligne relevée pour N à l'étape 2.

La mise à jour intégrée suit le même principe : même emplacement, même exigence désignée. Elle ne
peut être éprouvée qu'au premier vrai passage entre deux versions Developer ID publiées sur
Dernière, d'après [RELEASE.md](../RELEASE.md). Consigner alors le même contrôle.

Ne pas réinitialiser les autorisations (`tccutil`) dans une session personnelle. Pour recommencer,
utiliser une nouvelle session de test.

## Grille de résultats

À remplir par le recetteur. Joindre les sorties brutes, anonymisées si besoin.

| Critère | Preuve attendue | Résultat N | Résultat N+1 |
|---|---|---|---|
| `spctl --assess --type execute` accepte l'app | Étape 2 : `accepted`, `Notarized Developer ID`, même équipe | non validé | non validé |
| `stapler validate` réussit | Étape 2 | non validé | non validé |
| Identifiant et exigence désignée stables | Étape 2 : lignes `designated =>` identiques | non validé | non validé |
| Ouverture après téléchargement Safari, hors ligne, sans contournement | Étape 4 | non validé | non validé |
| Aucune autorisation redemandée de N à N+1 | Étape 5 | — | non validé |
| Reprise sans second envoi | Étape 3 | non validé | — |

## Limites connues

- La vérification faite par l'app avant une mise à jour (`codesign --verify --deep --strict` dans
  `crates/inser-core/src/app_update/`) n'exige pas encore l'équipe Developer ID. Une archive signée
  par une autre équipe passerait ce contrôle, puis macOS redemanderait les autorisations. Le ticket
  le laisse « à envisager ». Cette évolution relève d'inser-core, hors de cette recette.
- L'équipe n'est pas figée dans le script. Elle vient de `INSER_SIGN_IDENTITY`. Changer d'équipe
  entre deux publications ferait redemander les autorisations.
- L'app est signée avec le runtime renforcé et **sans entitlements**. Les étapes 4 et 5 doivent
  aussi lancer un harnais réel (Kernel ou Bash) pour vérifier qu'aucune fonction n'est bloquée.
