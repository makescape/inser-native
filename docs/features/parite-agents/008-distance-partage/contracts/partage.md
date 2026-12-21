# Contrats · Continuer ailleurs et partager un résultat

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **S** — service ou client supplémentaire à concevoir.
- **E** — intégration à une plateforme ou à un outil tiers.
- **L** — logique locale dans Inser.

<a id="us44"></a>

## [US44](../spec.md#us44) · Appareil associé et hôte · S

Définir un rattachement Agents avec consentement sur le poste, liste des capacités et lecture d’un instantané avant événements. Distinguer accès desktop et client web dédié. L’accès SSH de l’éditeur ne confère aucun droit Agents. Une commande désigne l’hôte, la génération, la tâche et la version attendue.

**Résultat et reprise** — Une rupture rend les mutations indisponibles. Reprendre par curseur ou demander un nouvel instantané en cas de trou. Sur changement de propriétaire ou de droits, invalider l’ancienne génération et les demandes en attente. Aucun report automatique vers un autre hôte, y compris le poste local.

[Tests de contrat](../quickstart.md#us44)

<a id="us45"></a>

## [US45](../spec.md#us45) · Décision mobile · S+E

Le client installé rouvre la demande en ligne, récupère le contexte et le diff borné puis confirme une réponse ponctuelle liée à la révision relue. Inclure prise en charge du téléphone et de la tablette, tailles de texte système, navigation assistée, rotation et retour d’arrière-plan.

**Résultat et reprise** — Une alerte expirée, un diff incomplet pour une décision sensible ou une absence de réseau interdisent de confirmer à l’aveugle. Aucun envoi différé de décision. Après révocation, exclure l’appareil des notifications et purger les caches privés à la prochaine communication. Ne pas promettre l’effacement d’une copie hors ligne.

[Tests de contrat](../quickstart.md#us45)

<a id="us46"></a>

## [US46](../spec.md#us46) · Document et révision · L+S

Créer d’abord la bibliothèque locale par projet. Vérifier les pièces et écrire le contenu complet avant de publier sa référence. Modifier sous condition de version parente. Pour plusieurs auteurs, utiliser ensuite une autorité de versions commune avec contrôle des droits à la lecture et à l’écriture.

**Résultat et reprise** — Une collision de versions présente les deux variantes. Une pièce manquante ou un stockage plein laisse la version antérieure active. L’index est reconstructible et filtré par droit avant toute recherche. Une suppression de temporaire ne vise jamais un contenu référencé par une autre version.

[Tests de contrat](../quickstart.md#us46)

<a id="us47"></a>

## [US47](../spec.md#us47) · Vue de document · L

Proposer un format déclaratif à blocs typés pour texte, images, tableaux, séries et formulaires bornés. Valider tailles et types avant rendu GPUI, fournir une représentation statique. Un formulaire ne peut produire qu’une demande à examiner dans le flux normal d’autorisation.

**Résultat et reprise** — Le contenu reçu ne charge aucun code actif, n’hérite d’aucun accès aux outils et n’acquiert pas de droit de publication. Un bloc inconnu est isolé avec motif. L’export précise version et filtres sans conserver les valeurs privées non sélectionnées.

[Tests de contrat](../quickstart.md#us47)

<a id="us48"></a>

## [US48](../spec.md#us48) · Partage et annotation · S

Créer une projection invitée expurgée et consultable avant partage. Le propriétaire choisit le droit et l’échéance. Le lien est remis à l’utilisateur pour copie volontaire. Contrôler chaque lecture de page, pièce, miniature et chaque commentaire sur la version autorisée.

**Résultat et reprise** — Une nouvelle version n’élargit pas un lien. Refuser tout accès après expiration ou révocation, dédupliquer une annotation répétée et préserver l’historique des commentaires admis. Une copie déjà téléchargée ne peut être retirée à son lecteur. Aucune association implicite au poste ou au projet.

[Tests de contrat](../quickstart.md#us48)
