# Contrats · Terminer une revue GitHub

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **L** — logique locale dans Inser.
- **E** — intégration à une plateforme ou à un outil tiers.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

<a id="us11"></a>

## [US11](../spec.md#us11) · Liaison de PR · L+E

Résoudre en premier le choix explicite sauvegardé, ensuite le lien vérifié de `changes.published` de cette tâche, enfin une suggestion Git basée sur le worktree exact. Comparer dépôt de base, propriétaire de la source et référence. Une URL de comparaison ne vaut pas PR.

**Résultat et reprise** — Un changement de compte invalide les lectures en cache. Une réponse vide autorisée, une forge indisponible, des droits manquants et plusieurs candidates sont quatre états distincts. Aucune hypothèse par simple nom de branche. Délier masque aussi la suggestion automatique jusqu’au prochain choix.

[Tests de contrat](../quickstart.md#us11)

<a id="us12"></a>

## [US12](../spec.md#us12) · Observation de contrôle · E

Collecter contrôles et statuts de commit paginés, distinguer test de tête et test de fusion provisoire. Recouper avec les règles connues. Une simple absence de résultat n’est pas une réussite. Un suivi est partagé par identité de PR et compte tant qu’un client le demande.

**Résultat et reprise** — Exiger une association prouvée au commit avant agrégation. Invalider sur nouveau commit ou nouvelle tentative, ignorer une réponse ancienne et dédupliquer par contrôle, tentative et transition. Respecter les délais de la forge, arrêter au retrait du suivi et limiter les extraits aux données choisies.

[Tests de contrat](../quickstart.md#us12)

<a id="us13"></a>

## [US13](../spec.md#us13) · Discussion de revue · E

Lire séparément commentaires généraux, revues, discussions de diff et état de fusion. Terminer toutes les pages avant de donner un décompte définitif. Résoudre un saut Editor uniquement sur racine et version vérifiées, sinon ouvrir le retour original.

**Résultat et reprise** — Un verdict remplacé, une discussion résolue et un commentaire sur une ancienne révision ne bloquent pas de la même façon. Conserver ces axes séparés. Si la forge ne donne pas les fichiers en conflit, indiquer uniquement le conflit connu. Une actualisation ne détruit pas les notes locales.

[Tests de contrat](../quickstart.md#us13)

<a id="us14"></a>

## [US14](../spec.md#us14) · Demande de correction privée · L+E

Construire une proposition sans effet externe depuis les entrées cochées. Placer les données de la forge dans des citations identifiées et bornées. Relire la tête, les droits et la sélection avant envoi. Réutiliser la file et le choix de session. Une nouvelle session impose son propre aperçu de démarrage.

**Résultat et reprise** — Une autorisation ultérieure de publier est séparée. Conserver les liens test initial, tentative de correction, vérification locale puis nouvelle CI. Ne déduire aucun succès distant du code de sortie local. Une admission incertaine suspend les départs concurrents jusqu’à rapprochement.

[Tests de contrat](../quickstart.md#us14)

<a id="us15"></a>

## [US15](../spec.md#us15) · Reçu de publication · K+E

Exiger la capacité et `changes.publish` pour `harness_publish_changes`. Relire le diff, le compte, les éventuels avertissements et la destination. Mapper le retour `Published` avec `branch`, `commit`, `base`, `checkpoint`, `remote`, `pullRequest` et `pullRequestError`. Vérifier la PR par lecture de la forge.

**Résultat et reprise** — `draft`, `compare` et absence de PR ont des sens différents. Si seule la création manque, rechercher d’abord la PR du couple de branches. Pour avancer une branche existante, exiger un chemin de publication distinct garantissant une avance sans réécriture. Sinon laisser la mise à jour indisponible. `changes.rebase` n’est jamais activé automatiquement.

[Tests de contrat](../quickstart.md#us15)

<a id="us16"></a>

## [US16](../spec.md#us16) · Intention de revue publique · E

Présenter l’aperçu public isolément du compositeur privé. Utiliser la révision relue pour la revue et les côtés et plages autorisés pour chaque note. Distinguer commentaire, approbation et demande de changements. Vérifier droits, auteur et possibilité de résoudre avant chaque action.

**Résultat et reprise** — Si la tête diverge, relire les ancrages. En cas de retour partiel, rapprocher les éléments réellement publiés de leurs identifiants. Une impossibilité de déterminer l’effet impose « À vérifier » et un lien vers la forge. Ne pas supprimer un commentaire public pour simuler un retour arrière.

[Tests de contrat](../quickstart.md#us16)

<a id="us17"></a>

## [US17](../spec.md#us17) · Confirmation de fusion · E

Actualiser PR, avis, exigences et règles du dépôt. En mode direct, utiliser l’API de fusion avec `sha` égal à la tête relue et `merge_method=squash`. En file obligatoire, utiliser seulement la voie autorisée de la forge si elle garantit le squash et la tête attendue. Présenter le message relu lorsqu’il est configurable.

**Résultat et reprise** — La condition sur la tête ne verrouille pas le commit de base. Si la politique exige une base immuable sans garantie serveur, bloquer la fusion directe. Refuser toute divergence détectée, conflit, règle inconnue ou capacité absente. Relire la PR après un délai ou une inscription en file. Aucun contournement administrateur ni suppression de branche.

[Tests de contrat](../quickstart.md#us17)

<a id="us18"></a>

## [US18](../spec.md#us18) · Couche de pile · E

Préférer une relation explicite de la forge. Autoriser une suggestion basée sur les branches qualifiées seulement si la parenté est unique. Une création enfant ou un changement de base demande son propre aperçu. Revalider chaque couche après le squash de son parent.

**Résultat et reprise** — Un blocage d’ancêtre se propage à ses descendants. Si une nouvelle base réintroduit des changements déjà intégrés ou exige une réécriture, arrêter et montrer la comparaison. Conserver les reçus acquis même en cas d’interruption. Aucun traitement en masse sous un seul consentement.

[Tests de contrat](../quickstart.md#us18)
