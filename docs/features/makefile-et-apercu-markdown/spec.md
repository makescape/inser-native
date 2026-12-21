# Spec - Coloration des Makefile et aperçu Markdown

- **Slug :** makefile-et-apercu-markdown
- **Date :** 2026-11-29
- **Statut :** Approuvée

## Contexte

Un `Makefile` s'ouvre aujourd'hui en « Texte brut » : cibles, variables et recettes se confondent. `crates/inser-editor/src/languages.rs` ne choisit un langage que d'après l'extension, et `Makefile` n'en a pas.

Un fichier `.md` est coloré, mais ne se lit que sous sa forme source. Pour relire un README ou une spec, il faut quitter inser.

## User stories

- **US-1** - En tant que développeur, je veux que **mes Makefile soient colorés**, pour repérer d'un coup d'œil les cibles, les variables et les recettes.
- **US-2** - En tant que développeur, je veux **voir l'aperçu mis en forme d'un fichier Markdown**, pour le lire sans quitter l'éditeur.
- **US-3** - En tant que développeur, je veux **voir l'aperçu à côté de la source, à jour pendant que j'écris**, pour corriger la mise en forme au fil de la saisie.

## Parcours

```mermaid
flowchart TD
    open(["Ouverture d'un fichier"]) --> kind{"Type de fichier ?"}
    kind -- "Makefile, *.mk (AC-1.1, AC-1.2)" --> color["Source colorée, « Makefile » en barre d'état"]
    kind -- "autre" --> plain["Comportement actuel (AC-2.8)"]
    kind -- "*.md, *.markdown" --> source["Source Markdown + bouton « Aperçu »"]
    source -- "bouton ou Ctrl+K V (AC-3.1)" --> side["Onglet d'aperçu dans un groupe à droite"]
    source -- "Ctrl+Maj+V (AC-2.1)" --> same["Onglet d'aperçu dans le même groupe"]
    side --> edit["Saisie dans la source : aperçu à jour (AC-3.2)"]
    same --> content{"Contenu"}
    side --> content
    content -- "Markdown courant (AC-2.2)" --> html["Mise en forme"]
    content -- "HTML ou script (AC-2.5)" --> inert["Affiché comme texte, rien ne s'exécute"]
    content -- "fichier vide (AC-2.7)" --> empty["Message « Rien à afficher »"]
    html -- "clic sur un lien (AC-2.4)" --> link["Fichier ouvert dans inser ou adresse copiable"]
```

## Critères d'acceptation

### US-1 - Makefile

- **AC-1.1** - Fichiers reconnus
  - Étant donné un fichier nommé `Makefile`, `makefile`, `GNUmakefile`, `Makefile.<suffixe>` ou `*.mk`, local ou distant
  - Quand je l'ouvre
  - Alors la barre d'état affiche « Makefile » et la source est colorée
- **AC-1.2** - Éléments colorés
  - Étant donné un Makefile ouvert
  - Alors se distinguent : commentaires, cibles (dont `.PHONY`), noms de variables et opérateurs d'affectation (`=`, `:=`, `::=`, `?=`, `+=`), références `$(VAR)`, `${VAR}`, `$@`, `$<`, `$^`, directives (`include`, `ifeq`, `ifdef`, `else`, `endif`, `define`, `export`…), fonctions (`$(shell …)`, `$(wildcard …)`, `$(patsubst …)`…) et chaînes entre guillemets
- **AC-1.3** - Recettes
  - Étant donné une ligne de recette commençant par une tabulation
  - Alors elle n'est pas lue comme une cible ou une affectation, même si elle contient `:` ou `=` ; `$(VAR)`, `$$` et les préfixes `@` et `-` restent reconnus ; la continuation `\` prolonge la recette
- **AC-1.4** - Tabulations préservées
  - Étant donné un Makefile ouvert
  - Quand j'indente une ligne (Tab ou retour à la ligne dans une recette)
  - Alors l'indentation insérée est une tabulation, pas des espaces
- **AC-1.5** - Saisie incomplète
  - Étant donné une référence non fermée (`$(VAR`) ou une syntaxe invalide
  - Alors l'éditeur reste utilisable et la coloration reprend aux lignes suivantes

### US-2 - Aperçu Markdown

- **AC-2.1** - Ouvrir et fermer
  - Étant donné un fichier `.md` ou `.markdown` actif
  - Quand j'utilise « Ouvrir l'aperçu » (Ctrl+Maj+V, ou la palette)
  - Alors un onglet « Aperçu » de ce fichier s'ouvre dans le groupe ; il se ferme, se déplace et se glisse comme un autre onglet ; relancer la commande réactive l'onglet existant
- **AC-2.2** - Éléments rendus
  - Alors sont mis en forme : titres 1 à 6, paragraphes, gras, italique, barré, code en ligne, blocs de code colorés selon leur langage, listes imbriquées et numérotées, cases à cocher (en lecture seule), citations, tableaux, règles horizontales et liens
- **AC-2.3** - Apparence et lecture
  - Alors l'aperçu suit la charte (`DESIGN.md`), défile, permet de sélectionner et copier le texte, et les blocs ou tableaux larges défilent horizontalement sans élargir le panneau
- **AC-2.4** - Liens
  - Quand je clique un lien relatif vers un fichier du dossier, il s'ouvre dans inser ; une ancre `#titre` fait défiler jusqu'au titre ; une adresse `http(s)` n'est jamais chargée dans la fenêtre d'inser : elle est copiée dans le presse-papiers, avec un message
- **AC-2.5** - Sécurité
  - Étant donné un fichier contenant du HTML, un `<script>`, un attribut `onerror` ou un lien `javascript:`
  - Alors rien ne s'exécute : le HTML est affiché comme texte et le lien dangereux est inactif
- **AC-2.6** - Images
  - Étant donné une image dans le Markdown
  - Alors son texte alternatif et son chemin sont affichés à sa place ; aucune requête réseau ne part
- **AC-2.7** - Fichier vide ou indisponible
  - Étant donné un fichier vide, l'aperçu affiche « Rien à afficher » ; si le fichier est illisible ou la machine distante hors ligne, il l'indique
- **AC-2.8** - Autres fichiers
  - Étant donné un fichier qui n'est pas du Markdown
  - Alors ni le bouton ni les commandes d'aperçu ne sont proposés

### US-3 - Côte à côte

- **AC-3.1** - Aperçu à droite
  - Étant donné un fichier Markdown actif
  - Quand je clique le bouton « Aperçu » de l'en-tête du groupe, ou Ctrl+K puis V
  - Alors l'aperçu s'ouvre dans un groupe à droite (réutilisé s'il existe) et la source garde le focus
- **AC-3.2** - En direct
  - Quand je modifie la source, ou que le fichier change sur le disque
  - Alors l'aperçu se met à jour en moins d'une demi-seconde, sans enregistrement, en gardant sa position de défilement
- **AC-3.3** - Restauration
  - Étant donné un onglet d'aperçu ouvert à la fermeture du workspace
  - Quand je le rouvre
  - Alors l'onglet d'aperçu est restauré à sa place

## Hors périmètre

- Affichage des images (locales ou distantes).
- HTML intégré au Markdown, Mermaid, formules mathématiques, notes de bas de page.
- Défilement synchronisé entre la source et l'aperçu.
- Édition depuis l'aperçu, export HTML ou PDF.
- Ouverture des liens dans le navigateur du système.
- Serveur de langage ou complétion pour les Makefile.

## Hypothèses

- L'aperçu est un **onglet**, comme un diff, et non un mode qui remplace l'éditeur.
- Les raccourcis reprennent ceux de VS Code.

## Questions tranchées

- [x] Images : pas d'affichage dans cette version (il faudrait lire des fichiers binaires, y compris à distance).
- [x] Liens web : l'adresse est copiée ; pas de greffon Tauri `opener` (natif : presse-papiers GPUI, aucune ouverture de navigateur).
