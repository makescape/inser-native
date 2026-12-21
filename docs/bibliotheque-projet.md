# Bibliothèque de projet · US46

[Spécification](features/parite-agents/008-distance-partage/spec.md#us46) · [Contrat](features/parite-agents/008-distance-partage/contracts/partage.md#us46) · [Recette](features/parite-agents/008-distance-partage/quickstart.md#us46)

La bibliothèque conserve chaque version indépendamment du fil qui l’a produite.
La vue de bureau utilise une bibliothèque locale, distincte pour chaque profil.
Le contrat commun à plusieurs auteurs s’exerce avec deux instances sur le même
disque de test. L’application n’expose aucun service réseau de bibliothèque.

## Enregistrer et retrouver une réponse

Dans la fiche d’une session liée à un projet, choisis **Enregistrer dans la
bibliothèque**. La réponse affichée reste celle du formulaire même si le fil
avance. Si le message contient des images, le formulaire te laisse choisir
les pièces et le texte à conserver. Nomme le document, choisis sa catégorie
et vérifie son accès. La version est privée par défaut.

**Parcourir la bibliothèque** permet de chercher une version lisible, consulter
son historique, comparer deux versions successives et en restaurer une sous
un nouveau numéro. Ouvrir un document avant l’enregistrement rattache la
nouvelle version à sa dernière révision visible. Si un autre auteur est passé
avant toi, l’application propose une comparaison et la création d’une variante
selon tes droits. L’export crée un nouveau dossier. La copie obtenue reste
accessible après une révocation.

## Stockage et reprise

Le dossier local se situe sous `<data_dir>/library/<empreinte-du-profil>`.
La vue distingue également le projet, la session et la génération de connexion.
Les dossiers nouvellement créés sous Unix sont privés. Les données restent
en clair pour les utilisateurs ayant accès aux fichiers.

| Emplacement | Rôle |
|---|---|
| `profile.json` | Identité locale aléatoire |
| `projects/<projet>/members.json` | Propriétaire, auteurs et lecteurs |
| `projects/<projet>/objects/<aa>/<sha256>` | Contenus dont l’empreinte est contrôlée |
| `projects/<projet>/documents/<doc>/<n>.json` | Versions immuables, numéro sur au moins six chiffres |
| `projects/<projet>/staging/` | Temporaires et reçus de collision |
| `projects/<projet>/index.json` | Index local reconstructible |
| `projects/<projet>/write.lock` | Verrou des écritures |

Les manifestes des versions et le registre des membres font autorité. Les
opérations relisent les droits. Les recherches filtrent les versions avant
toute correspondance. Une identité en collision est écartée. Un registre
absent sur un projet déjà initialisé demande une réparation. Aucun nouveau
propriétaire n’est alors désigné. L’index est reconstruit lorsqu’il est
absent ou incohérent, même si les noms des fichiers concordent.

Un enregistrement contrôle les pièces avant de publier sa référence. La même
demande avec le même contenu retrouve la version existante. Une autre demande
sous la même clé échoue avec `requestReused`. Les limites sont de 32 pièces,
64 Mio par pièce et 256 Mio par version. Les métadonnées d’un manifeste sont
limitées à 1 Mio. Après interruption, les versions complètes restent lisibles.
Les objets devenus inutiles après un conflit sont conservés.

## Interfaces et vérification

- `inser_core::store::library` implémente la bibliothèque et le contrat `VersionAuthority`.
- `inser_agents::review::files::library` transforme une réponse en brouillon et fournit `LibrarySession`.
- `inser-agents-shell/src/session_panel/dashboard/library.rs` affiche la fiche et ses commandes.

Le test `library_view_renders_saves_searches_and_restores` emploie une
bibliothèque jetable et des réponses simulées. Les contrôles de concurrence
s’exécutent sur disque local. Windows, les volumes synchronisés et les
systèmes de fichiers réseau nécessitent une recette séparée. Deux chemins
locaux différents peuvent identifier deux projets différents.
