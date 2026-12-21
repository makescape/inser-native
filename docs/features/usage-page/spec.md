# Spec - Page « Usage » des réglages Agents

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4), et la page dit « journal du harness ». Voir le [README](../../../README.md#orcharness-en-développement).

- **Slug :** usage-page
- **Date :** 2026-11-30
- **Statut :** Approuvée (2026-11-30, décision de l'utilisateur) ; AC-1.7 et hypothèses ajustées le même jour par la révision 2 du design (risques corrigés)

## Contexte

inser montre déjà l'**instantané** des quotas d'abonnement : un compteur par compte au pied de la barre latérale du mode Agents (`crates/inser-agents-shell/src/usage_meters.rs`, lu par `harness_account`). Il ne montre pas **ce qui a été consommé dans le temps** : combien de tokens, de quel type, pour quel modèle, à quel coût, sur les dernières 24 heures ou les 90 derniers jours.

t3code (pingdotgg/t3code, `apps/web/src/components/usage/`) a une page Usage qui fait exactement cela :
- un choix de période et de mesure (Coût, Tokens ou Limites) ;
- un total par fournisseur et la répartition par type de tokens ;
- un tableau par modèle ou par jour.

On veut la même page dans inser, en version réduite, rangée dans les réglages du mode Agents.

**Contexte initial, avant US-5.** t3code relit les fichiers de session des CLI (`~/.claude/projects`, `~/.codex/sessions`) et compte donc tout, même un `claude` lancé à la main. inser compte **ce que le journal de termorcharness a enregistré**. Le journal compte un `budget.usage` par rapport de tokens d'un moteur, sous-agents compris. En contrepartie, l'usage hors termorcharness n'apparaît pas, et la page le dit.

## User stories

- **US-1** - En tant que développeur, je veux **voir ma consommation sur une période** (tokens et coût, par fournisseur), pour savoir où passent mes tokens.
- **US-2** - En tant que développeur, je veux **le détail par modèle et par jour (ou par heure)**, pour repérer le modèle ou le moment qui coûte.
- **US-3** - En tant que développeur, je veux **retrouver mes limites d'abonnement sur la même page**, pour juger ma consommation au regard de ce qu'il me reste.
- **US-4** - En tant que développeur, je veux **des chiffres honnêtes** : ce qui n'a pas de prix ou de source connue est signalé comme tel, jamais estimé en silence.
- **US-5** - En tant que développeur, je veux **le coût équivalent API de mes historiques locaux** (sessions Codex et Claude Code lancées hors termorcharness), pour que la carte « Coût API » de la section Activité reflète tout mon usage. Le calcul local couvre les modèles Codex de la table partagée et signale les tokens sans tarif, notamment ceux de Claude Code.

## Parcours utilisateur

```mermaid
flowchart TD
    open(["Réglages Agents → Usage<br/>ou clic sur un compteur (AC-1.6)"]) --> link{"Harness prêt ?"}
    link -- "non (AC-4.4)" --> off["Message : harness absent ou arrêté"]
    link -- "oui" --> load["Lecture de la période<br/>(défaut : 30 jours, Coût)"]
    load -- "harness ancien (AC-4.3)" --> old["Message : mettre à jour termorcharness<br/>(Limites restent visibles)"]
    load -- "erreur (AC-4.2)" --> err["Erreur du harness + Réessayer"]
    load -- "aucune activité (AC-1.5)" --> empty["« Aucune activité sur la période »"]
    load --> view["Totaux par fournisseur<br/>+ barres dans le temps (AC-1.1)"]
    view -- "période 24 h / 7 / 30 / 90 j (AC-1.2)" --> load
    view -- "mesure Coût ↔ Tokens (AC-1.3)" --> view
    view -- "mesure Limites (AC-3.1)" --> limits["Fenêtres de quota par compte"]
    view --> table["Tableau par modèle ou par jour (AC-2.1, AC-2.2)"]
    table -- "modèle non tarifé (AC-4.1)" --> unpriced["Badge « Sans prix », coût exclu du total"]
```

## Critères d'acceptation

### US-1 - Consommation sur une période

- **AC-1.1** - Vue par défaut
  - Given le harness prêt et des tâches ayant consommé dans les 30 derniers jours
  - When j'ouvre Réglages → Usage
  - Then la page affiche, pour la période « 30 jours » et la mesure « Coût » :
    - le total général ;
    - un total par fournisseur (icône, nom, part en barre) ;
    - des barres simples dans le temps (une par jour) ;
    - les totaux par type de tokens : entrée, entrée lue en cache, écriture en cache, sortie.
- **AC-1.2** - Choix de la période
  - Given la page ouverte
  - When je choisis 24 h, 7 jours, 30 jours ou 90 jours
  - Then les chiffres sont relus pour cette période. Les barres sont par heure pour 24 h et par jour au-delà. Jours et heures sont ceux du fuseau local, y compris lors d'un changement d'heure dans la période. Le choix est conservé à la réouverture de la page.
- **AC-1.3** - Choix de la mesure
  - Given la page ouverte
  - When je passe de « Coût » à « Tokens »
  - Then totaux, parts et barres s'expriment en tokens sans nouvelle lecture. Le choix est conservé à la réouverture.
- **AC-1.4** - Actualiser
  - Given la page ouverte
  - When je clique « Actualiser »
  - Then la période est relue ; les anciens chiffres restent visibles pendant la lecture avec un indicateur discret.
- **AC-1.5** - Période vide
  - Given aucune consommation enregistrée sur la période
  - When la lecture se termine
  - Then la page affiche « Aucune activité sur la période » à la place des totaux et du tableau, et non des zéros (« Aucune activité du fournisseur X sur la période » sur l'onglet d'un compte).
  - Pendant la première lecture, les sections des chiffres montrent des squelettes à leurs mesures, jamais des zéros.
- **AC-1.6** - Accès depuis les compteurs
  - Given un compteur d'usage dans la barre latérale
  - When je clique dessus (son survol montre la carte du compte)
  - Then les réglages s'ouvrent sur la page Usage, mesure « Limites ».
- **AC-1.7** - Provenance affichée
  - Given la page ouverte
  - When je la lis
  - Then une ligne indique que les chiffres viennent du journal de termorcharness. Elle précise que l'usage des CLI hors termorcharness n'y figure pas, que les tâches supprimées restent comptées (chiffres seuls, sans contenu), et que le coût est un équivalent API, même sur un abonnement, au prix de la table du harness en vigueur lors du tour.

### US-2 - Détail par modèle et dans le temps

- **AC-2.1** - Tableau par modèle
  - Given des consommations de plusieurs modèles
  - When je choisis « Par modèle »
  - Then chaque ligne montre le modèle, son fournisseur, ses tokens, son coût et sa part. Les lignes sont triées selon la mesure choisie, de la plus forte à la plus faible.
- **AC-2.2** - Tableau dans le temps
  - Given la page ouverte
  - When je choisis « Par jour » (« Par heure » pour 24 h)
  - Then chaque ligne est un jour (ou une heure) avec activité, du plus récent au plus ancien, avec tokens et coût.
- **AC-2.3** - Modèle inconnu
  - Given un rapport de tokens dont le moteur ne nomme pas le modèle
  - When il est affiché
  - Then il apparaît sous « Modèle non précisé » et ses tokens comptent dans tous les totaux.

### US-3 - Limites sur la même page

- **AC-3.1** - Mesure Limites
  - Given des comptes d'abonnement connectés (ceux qui ont un compteur dans la barre latérale)
  - When je choisis la mesure « Limites »
  - Then chaque compte montre son forfait, chacune de ses fenêtres (libellé, pourcentage, remise à zéro) et l'heure de la lecture. Ce sont les mêmes données et la même lecture (`harness_account`) que les compteurs, sans lecture en double.
- **AC-3.2** - Sans compte d'abonnement
  - Given aucun compte d'abonnement connecté
  - When je choisis « Limites »
  - Then la page dit qu'aucun compte d'abonnement n'est connecté et renvoie vers la page Agents.

### US-4 - Chiffres honnêtes et erreurs

- **AC-4.1** - Coût inconnu
  - Given des tokens d'un modèle absent de la table de prix du harness (par exemple un modèle `@fast` ou OpenRouter)
  - When la mesure est « Coût »
  - Then la ligne porte un badge « Sans prix ». Son coût n'est ni estimé ni compté. Le total général porte la mention « + N tokens sans prix ».
- **AC-4.2** - Erreur de lecture
  - Given le harness qui refuse ou échoue la lecture
  - When la page charge
  - Then le message du harness s'affiche tel quel avec un bouton « Réessayer » ; les derniers chiffres lus, s'il y en a, restent affichés.
- **AC-4.3** - Harness trop ancien
  - Given un harness qui répond « méthode inconnue » à la lecture d'usage
  - When la page charge
  - Then elle explique que cette version de termorcharness ne fournit pas l'historique d'usage. La mesure « Limites » reste disponible.
- **AC-4.4** - Harness absent ou arrêté
  - Given le harness absent ou arrêté
  - When j'ouvre la page
  - Then elle l'indique, sans chiffres, comme les autres pages de réglages.
- **AC-4.5** - Mock fidèle
  - Given inser branché sur le mock du contrat termorcharness
  - When j'ouvre la page
  - Then le mock répond à la nouvelle méthode avec des données plausibles et déterministes (plusieurs fournisseurs, un modèle sans prix, un jour vide) ; l'état « harness trop ancien » se rejoue par un drapeau du mock.

### US-5 - Équivalent API des historiques locaux et du profil Bash

La page distingue les fenêtres du forfait, l’équivalent API calculé et la facture de l’abonnement, inconnue. Les deux vues suivent le fournisseur choisi et regroupent tous ses comptes.

- **AC-5.1** — L’activité sur 53 semaines inclut le journal Kernel et les sessions du profil Bash contrôlé par Inser. L’interrupteur « Inclure les historiques locaux » ajoute les sessions autonomes de Codex et Claude Code à l’activité et au détail de la période. Le désactiver retire les deux historiques des deux vues.
- **AC-5.2** — Le calcul Codex emploie la table OpenAI datée d’Orcharness, répliquée à l’identique dans `crates/inser-core/src/openai-prices.json`. Le palier dépend du prompt de chaque requête, avant regroupement. Quand le niveau de service manque, Standard sert de référence explicite. Un niveau indiqué et inconnu reste sans prix.
- **AC-5.3** — Les tokens sans prix entrent dans le total de tokens, jamais dans le total en dollars. « Sans prix » indique l’absence de montant. « Partiel » et la couverture par source indiquent les exclusions. « ≈ » signale les estimations. Une couverture inconnue sur un ancien Kernel reste inconnue.
- **AC-5.4** — Le montant de l’activité donne sa période, ses sources, sa date de référence Codex et son rapport à la facture. Les jours, les modèles et les types du détail suivent les bornes reçues pour la période choisie.
- **AC-5.5** — L’absence de `costEstimated` dans une réponse RPC 4 reste compatible. Un coût enregistré par le Kernel est conservé. Une date manquante ou invalide est signalée. Si les sessions déjà gérées ne peuvent pas être identifiées, les historiques CLI restent exclus et la raison est affichée.
- **AC-5.6** — Le cache local version 2 garde les compteurs, les modèles reconnus et des empreintes d’identifiants. Il exclut les messages, chemins en clair et prix précalculés. Les anciens caches sont reconstruits à la première lecture demandée.

## Hors périmètre

- Saisie manuelle des prix des modèles ; mise à jour des tarifs depuis LiteLLM ou une autre source (la table de prix reste celle du harness).
- Lecture des historiques CLI sans activation dans les réglages, tarification locale de Claude Code et estimation des niveaux de service non documentés.
- Fusion de plusieurs environnements ou machines.
- Détail par tâche ou par projet, filtres par modèle, raccourcis clavier propres à la page.
- Graphique riche (zoom, sélection) : de simples barres suffisent ; le survol montre seulement une info-bulle (fournisseurs du point, total, part).
- Coût réellement facturé par un abonnement (seul l'équivalent API est connu).
- Modification de `harness_activity` (utilisée par Codescape).

## Hypothèses

- La consommation se lit dans les événements `budget.usage` du journal. Ils sont écrits à chaque rapport de tokens non vide, avec la consommation en delta par modèle (`models`) et le coût du delta (`added.usd`). Ils incluent les sous-agents et comptent chaque worker une seule fois si l'on exclut `budget.pool_usage`.
- Le fournisseur d'un rapport se déduit du moteur du tour, comme le fait `harness_activity`.
- Le coût par modèle est celui que le budget a compté (`Spend::add`, plancher compris), journalisé à l'écriture. Pour les événements plus anciens, le total est exact et sa répartition entre plusieurs modèles d'un même rapport est marquée « ≈ ».
- 90 jours de journal se lisent en moins de 200 ms grâce à un index `(kind, ts_ms)` (voir design).
- Une période de 90 jours au plus suffit pour la v1.

## Questions ouvertes

- [ ] Le coût « rapporté par Claude Code » (`costUsd`) doit-il primer sur le prix recalculé quand les deux existent (comme t3code avec `providerReported`) ? Proposition : non pour la v1, une seule source (la table du harness) pour que les fournisseurs soient comparables.
- [ ] Où ranger « Usage » dans la navigation des réglages ? Proposition : groupe « Tâches », juste après « Budgets ».
- [ ] La période par défaut : 30 jours (comme proposé) ou 7 jours ?
- [x] US-5 — Table OpenAI partagée, sans nouvelle méthode RPC de chiffrage.
