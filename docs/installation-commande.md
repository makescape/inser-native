# Installer Inser en une commande

Ticket : [DEV-INS-2](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-2).
Source : [`packaging/install.sh`](../packaging/install.sh), testée par
[`packaging/install.test.ts`](../packaging/install.test.ts).

## Destination

La commande `bun scripts-release.ts publish vX.Y.Z` place `install.sh` à côté des
catalogues sur Cloudflare R2 si son contenu a changé. Elle compare la copie publique
octet pour octet avec `packaging/install.sh` du commit publié. Au premier
déploiement, utiliser `--channel latest` jusqu’à la première promotion en Stable.
La série de préversions `0.0.X` suit le [guide de compilation locale](../README.md#local-preview).

Le script ne dépend d'aucun fichier de ce dépôt. Une nouvelle clé de catalogue, un autre domaine,
une autre cible ou un autre identifiant de bundle demandent de modifier la source, ses tests,
puis de la republier.

## Commandes

```sh
# Dernière version Stable
curl -fsSL https://inser-releases.pulseview.app/install.sh | sh

# Canal Dernière
curl -fsSL https://inser-releases.pulseview.app/install.sh | sh -s -- --channel latest

# Sans lancer l'app à la fin
curl -fsSL https://inser-releases.pulseview.app/install.sh | sh -s -- --no-launch
```

Codes de sortie : `0` installé, déjà à jour ou version installée plus récente gardée ; `1` refus
ou échec (l'Inser en place est conservé) ; `2` argument inattendu ; `130`, `143`, `129`
interruption (l'Inser en place est remis). Messages en anglais, en français si `LC_ALL`,
`LC_MESSAGES` ou `LANG` commence par `fr`.

## Déroulé

1. **Machine** : macOS (`uname -s`), Mac à puce Apple (`uname -m` = `arm64`, ou
   `hw.optional.arm64` = 1 pour un terminal sous Rosetta), utilisateur non root. Sinon refus.
2. **Reprise** : un dossier `.inser-install` laissé dans `/Applications` ou `~/Applications` par
   une installation arrêtée est repris (voir plus bas) avant toute autre chose.
3. **Catalogue** du canal sur `https://inser-releases.pulseview.app/` en 25 s au plus.
   Stable lit `inser-catalog.json` et Dernière lit `inser-catalog-latest.json`. Un 404
   indique un canal vide. Toute autre erreur réseau arrête l’installation. Enveloppe de
   256 Kio au plus (la publication la garde sous 64 Kio).
4. **Vérification du catalogue** par un vérificateur JavaScript embarqué dans le script, exécuté
   par `osascript -l JavaScript` (JavaScriptCore du système, présent sur tout macOS ;
   `/usr/bin/openssl` est LibreSSL, sans Ed25519) :
   - signature Ed25519 de la chaîne `catalog` par l'une des deux clés publiques **épinglées dans
     le script**, identiques à `PUBLIC_KEYS` de `crates/inser-core/src/catalog.rs` (le test le
     contrôle) ; SHA-512 et Ed25519 écrits sans dépendance, `s < L` exigé, comparaison de `R`
     octet pour octet comme ring ;
   - format de l'app (`app_update::parse`) : UTF-8 strict, JSON strict (clé en double refusée),
     `schema` 1, `product` `inser`, types exacts (`size` entier, `notes` liste de chaînes,
     `publishedAt` chaîne ou null), sélection de la plus récente version pour
     `aarch64-apple-darwin` (build `<version>+<7 hex>`, taille de 1 octet à 512 Mio, SHA-256).
     Des entrées pour la cible toutes invalides sont une erreur, aucune entrée un canal vide ;
   - l’adresse retenue doit correspondre exactement à la version et à la cible, soit
     `https://inser-releases.pulseview.app/vX.Y.Z/inser-aarch64-apple-darwin.tar.gz`.
     La version doit être canonique et le suffixe de build en minuscules.
     Chaque valeur est revérifiée par le shell.
5. **Cible** : le script conserve le nom existant, `Inser.app` ou `inser.app`, dans
   `/Applications` ou `~/Applications`. Il refuse si plusieurs copies coexistent, si la cible ou `~/Applications` est un lien symbolique, si ce n'est pas un dossier,
   si son identifiant n'est pas `dev.inser.app`, ou si sa version ne se compare pas. Même version,
   build présente dans l'exécutable, signature Developer ID intacte : « déjà à jour », rien n'est
   téléchargé ni lancé. Version installée plus récente : gardée.
6. **Inser fermé** : refus si un processus `…/Inser.app/Contents/MacOS/inser` ou son ancienne variante en minuscules tourne, si le
   remplacement de la mise à jour automatique (`app-update/swap.sh`) tourne, si un dossier
   `Inser.app.swap.*` ou `inser.app.swap.*` reste, ou si `ps` ne répond pas. Contrôlé avant le téléchargement et de
   nouveau juste avant de déplacer l'ancienne app.
7. **Archive** téléchargée dans un dossier temporaire privé (`mktemp -d`), `--max-filesize` à
   la taille signée ; taille et SHA-256 (`openssl dgst -sha256`) comparés au catalogue **avant
   toute extraction**.
8. **Structure** : noms listés (`tar -t`) avant extraction (tout sous `inser.app/`, ni `..`, ni
   `._*`, ni `\`, ni `:`, 100 000 entrées au plus), taille décompressée bornée à 2 Gio, puis
   extraction privée sans propriétaire, attributs étendus, ACL ni drapeaux ; refus de tout lien,
   lien dur, fichier spécial, setuid, setgid, droit d'écriture pour tous ou nom à saut de ligne ;
   `inser.app` seul à la racine.
9. **Identité** : `CFBundleIdentifier` `dev.inser.app`, `CFBundleShortVersionString` = version
   du catalogue, `CFBundleExecutable` `inser`, exécutable présent et exécutable, build du
   catalogue présente dans l'exécutable.
10. **Signature** : `codesign -dvvv` (pas ad hoc, identifiant, autorité Developer ID Application
    → Developer ID Certification Authority → Apple Root CA, `TeamIdentifier` égal à l'équipe du
    certificat, horodatage, runtime renforcé), `codesign --verify --deep --strict` avec
    l'exigence `anchor apple generic`, identifiant, OID Developer ID et équipe ; même équipe que
    l'Inser déjà installé quand celui-ci est signé Developer ID ; `spctl --assess --type execute`
    accepté, `source=Notarized Developer ID`, même équipe. L'équipe n'est pas épinglée : elle
    n'existe dans ce dépôt que dans l'environnement du propriétaire (`INSER_SIGN_IDENTITY`).
11. **Remplacement**, dans `<dossier>/.inser-install` (privé, sur le volume de la cible, verrou
    d'une installation à la fois) : copie (`ditto`, sans attributs) revérifiée, journal `swap`,
    ancienne app mise de côté, nouvelle app renommée en place puis revérifiée, journal `commit`,
    alors seulement l'ancienne est supprimée. `/Applications` si inscriptible, sinon
    `~/Applications` (créé) pour une première installation sous le nom `Inser.app`.
12. **Lancement** par `open`, sauf `--no-launch`. Avec `--channel latest`, le script rappelle que
    l'app suit ensuite son propre réglage (Stable par défaut) : choisir Dernière dans « Canal des
    mises à jour ».

Rien n'est fait à la quarantaine ni à Gatekeeper : `curl` n'en pose pas, l'extraction ne copie
aucun attribut, et l'app notarisée s'ouvre sans contournement.

## Échec, interruption, reprise

| Moment | Effet |
| --- | --- |
| Avant le journal `swap` (catalogue, téléchargement, contrôles, copie) | Rien n'a bougé dans la cible ; dossiers de travail retirés. |
| Échec de la vérification finale | La nouvelle app est retirée, l'ancienne remise (première installation : rien ne reste). |
| Ctrl-C, SIGTERM, SIGHUP | Idem, par le piège de sortie (code 130, 143 ou 129). |
| Processus tué (SIGKILL, coupure) après `swap` | La relance voit `.inser-install` (propriétaire disparu, journal `swap`), remet l'ancienne app, retire le dossier, puis reprend normalement. |
| `.inser-install` d'un processus vivant, d'un autre compte, lien, journal inconnu, état inattendu | Refus, rien n'est deviné ni effacé : examiner le dossier. |

Le dossier temporaire privé d'une exécution tuée par SIGKILL reste dans `$TMPDIR` : il n'est
jamais effacé par motif, il pourrait appartenir à une installation concurrente.

## Matrice de recette

**Automatisée** (`bun test ./packaging/install.test.ts`, hors ligne, sans secret, copie dérivée
du script dans un dossier temporaire neuf ; doubles pour curl, osascript, codesign, spctl, ps,
open, uname, sysctl et id ; tar, gzip, openssl, ditto, PlistBuddy et find du système sur des
fichiers synthétiques) :

| Domaine | Cas |
| --- | --- |
| Vérificateur | SHA-512 = node:crypto (0 à 300 octets, bords de bloc, 200 Kio) ; vecteur 1 de la RFC 8032 ; 24 paires node : acceptées, message, signature, clé altérés et `s + L` refusés ; clés épinglées valides |
| Catalogue | plus récente version, ordre quelconque, autre cible ignorée ; canal vide ; entrées toutes invalides ; entrée invalide écartée ; entrées douteuses ; signature invalide, autre clé, catalogue modifié, hex en majuscules ; source distribuée refusant une clé jetable ; UTF-8, BOM, clé en double, texte après, champ manquant, demi-paire, taille ; schéma, produit, types, nombres non entiers ; champs facultatifs |
| Source distribuée | clés = `catalog.rs` ; constantes = app et `Packager.toml` ; bloc d'épingles exact ; aucune variable d'environnement ni chemin de test ; `main "$@"` en dernière ligne ; curl HTTPS seul et `-q` ; ni sudo, xattr, quarantaine, chmod, launchctl… |
| Succès | machine vierge Stable, lancement ; relance « déjà à jour » (anglais, français) sans téléchargement ni modification ; `curl \| sh -s -- --channel latest` ; mise à jour même équipe ; installée plus récente gardée ; réparation d'une ad hoc ; `~/Applications` ; Rosetta |
| Refus sans modification | non arm64, autre système, root ; arguments ; 404 et canal vide ; signature invalide ; catalogue illisible, entrées invalides, douteuse, réseau coupé, 503 sans repli ; cible ambiguë, lien, autre app, version incomparable, `~/Applications` lié ; Inser ouvert, `swap.sh`, `inser.app.swap.*`, ps refusé ; SHA-256 et taille ; lien, lien dur, `..`, autre racine, `._*`, archive vide ; identifiant, version, build, exécutable ; ad hoc, cassée, autre identifiant, sans runtime, sans horodatage, non notarisée, autre équipe ; installation concurrente |
| Échec, reprise | vérification finale ratée (mise à jour, première installation) ; SIGTERM ; SIGKILL puis reprise et installation ; dossier abandonné ; journal inconnu |

**Manuelle, sur un Mac à puce Apple, après publication explicite** (non faite dans ce lot) :

| Cas | Attendu |
| --- | --- |
| Compte vierge, `curl … \| sh` | Dernière Stable dans `/Applications`, Inser s'ouvre sans alerte Gatekeeper, Réglages : « Installé depuis le catalogue signé ». |
| Relance | « déjà à jour », rien de téléchargé ni de lancé. |
| `--channel latest` alors que Dernière > Stable | La version Dernière est installée ; le message rappelle le réglage du canal. |
| Mise à jour de l'app après une publication | L'app propose puis applique la nouvelle version (preuve « se met à jour seule »). |
| Inser ouvert | Refus, l'app reste ouverte et intacte. |
| Compte standard sans droit sur `/Applications` | Installation dans `~/Applications`. |
| Catalogue invalide | Couvert par la recette automatisée ; le script distribué n'a aucun moyen de lire un autre catalogue, et publier un catalogue invalide est exclu. |
| Ctrl-C pendant le téléchargement puis pendant la vérification finale | L'Inser en place reste ou revient. |

## Limites

- Aucune exécution réelle dans ce lot : ni `osascript`, ni `codesign`, ni `spctl`, ni `curl`
  réseau, ni `/Applications`. La compatibilité du vérificateur avec JavaScriptCore via
  `osascript` (BigInt, sortie de `run`) est démontrée sous Bun avec le même code, pas sur macOS.
  Les sorties de `codesign -dvvv` et `spctl -vvvv` sont celles que `scripts-release.ts` analyse
  déjà, simulées ici.
- Un écart de format avec l'app reste possible sur des cas limites de serde_json non couverts ;
  l'installateur est plus strict (enveloppe de 256 Kio au lieu de 1 Mio, clés en double refusées
  partout, `._*` refusées au lieu d'ignorées). L'app et l'installateur exigent tous deux l'adresse
  exacte de l'archive sur `https://inser-releases.pulseview.app/`.
- L'équipe Developer ID n'est pas épinglée (absente du dépôt) : la confiance dans les octets vient
  de la signature Ed25519 du catalogue ; Developer ID, notarisation et même équipe que l'Inser
  installé sont vérifiés en plus.
- La détection d'un Inser ouvert repose sur `ps` ; un lancement entre le dernier contrôle et le
  renommage reste possible (fenêtre de quelques millisecondes).
- `spctl` peut interroger Apple si le ticket n'est pas agrafé (la publication l'agrafe).
- Le canal de l'app n'est pas réglé par l'installateur (aucune écriture dans le profil).
- Le dossier temporaire d'une exécution tuée par SIGKILL reste dans `$TMPDIR`.
- La bombe de décompression (plus de 2 Gio) n'a pas de test automatisé (archive trop lourde à
  produire en test) ; la borne est appliquée par `gzip -dc | head -c | wc -c` avant extraction.
