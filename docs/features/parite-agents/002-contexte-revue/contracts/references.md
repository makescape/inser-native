# Contrats · Du code au brouillon de revue

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **L** — logique locale dans Inser.
- **E** — intégration à une plateforme ou à un outil tiers.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

<a id="us07"></a>

## [US07](../spec.md#us07) · Extrait de travail · L

Proposer une action additive dans `inser-ui`. L’émetteur capture uniquement la sélection rendue, sans séquences de contrôle du terminal. Le destinataire confirme la tâche et compare la version du brouillon. Une racine SSH reste identifiée par sa machine.

**Résultat et reprise** — Afficher la taille après masquage, puis appliquer le plus petit plafond connu du moteur et du produit. Sans plafond fournisseur, annoncer seulement la limite locale proposée de 32 Kio de texte par extrait. Refuser plutôt que couper en silence. Un refus de persistance conserve le brouillon en mémoire et empêche de promettre la reprise.

[Tests de contrat](../quickstart.md#us07)

<a id="us08"></a>

## [US08](../spec.md#us08) · Référence consultable · L+E

Résoudre les mentions dans le sélecteur du compositeur et réserver la recherche `#` de la palette à son usage courant. La saisie d’une URL valide peut produire une référence simple. Enrichir les données de PR uniquement après lecture autorisée et confirmation de la sélection, indépendamment de la fiche du lot 03.

**Résultat et reprise** — Valider l’accès avant ajout et avant envoi. Un contenu révoqué reste exclu, même si une copie a été mise en cache. Un changement d’origine ou de version invalide le consentement au transfert. Réouvrir une référence n’injecte jamais l’historique complet.

[Tests de contrat](../quickstart.md#us08)

<a id="us09"></a>

## [US09](../spec.md#us09) · Comparaison de révisions · L+K

Pour la session, conserver `harness_changes`. Pour le dernier tour, obtenir ses points avant et après. Pour une branche, comparer depuis l’ancêtre commun avec la tête choisie. Pour un commit explicite, comparer cet identifiant à la tête choisie. Pour le local, nommer séparément index, modifications et fichiers non suivis. Résoudre via le backend propriétaire du dossier.

**Résultat et reprise** — Le mode unifié et le mode côte à côte consomment les mêmes lignes. Si un point manque, une racine est inaccessible ou une limite est atteinte, rendre un état partiel avec son motif. Une réponse de génération ancienne est écartée, même si le chemin affiché est identique.

[Tests de contrat](../quickstart.md#us09)

<a id="us10"></a>

## [US10](../spec.md#us10) · Note de revue · L

Normaliser le sens d’une sélection sur un seul côté. Conserver l’ancrage à la version et au contenu, pas au numéro de ligne visuel. Une note et un extrait de terminal sont deux pièces du même brouillon. Produire une seule demande privée dans l’ordre relu.

**Résultat et reprise** — Au rechargement, comparer les versions et signaler toute divergence. Le rattachement exige un choix explicite. Une ancienne note en texte libre reste lisible. Tant qu’un envoi est incertain, ne retirer ni les pièces ni leur ordre. Aucune opération GitHub n’est implicite.

[Tests de contrat](../quickstart.md#us10)
