# Étude · Du code au brouillon de revue

[Spécification et références par US](spec.md) · [Plan du lot](plan.md) · [Comparatif du 15 décembre 2026](../../../reviews/2026-12-15-comparatif-agents.md)

## Observations

[Le compositeur](../../../../crates/inser-agents/src/compose/mentions.rs#L1-L4) insère le titre avec `@`. Le [brouillon](../../../../crates/inser-agents/src/compose/drafts.rs) sait déjà porter des pièces. Une [note de diff](../../../../crates/inser-agents-ui/src/review/diff_note.rs#L54-L101) pointe vers une seule ligne et un côté. [La lecture des changements](../../../../crates/inser-agents/src/harness/client.rs#L480-L484) couvre la base de session jusqu’au dernier point disponible. Les [lectures de fichiers](../../../../crates/inser-agents/src/review/files.rs#L1-L8) savent déjà écarter des réponses tardives.

## Arbitrages et hypothèses

- **US07 et US08** — [T3 Code](https://t3.codes/docs/composer) réunit plusieurs sources dans le message. [Synara](https://www.trysynara.com/docs/features/composer) associe références et extraits, [Paradev](https://docs.paradev.com/chat) rend une réponse citable. Garder une copie relue et un lien de provenance. Une URL seule ne prouve ni l’accès ni le contenu de la PR. Le plafond de 32 Kio proposé concerne le texte d’une pièce et reste soumis à la capacité de destination.
- **US09** — Les [portées de T3 Code](https://t3.codes/docs/diffs), la [comparaison Synara](https://www.trysynara.com/docs/features/workspace-editor) et la [présentation divisée Paradev](https://docs.paradev.com/diff-viewer) sont complémentaires. Une seule représentation des lignes alimente les deux présentations. Comparer les lignes sources, jamais leur simple position à l’écran.
- **US10** — Une [collecte multi-fichiers](https://t3.codes/docs/diffs) et les [plages de Paradev](https://docs.paradev.com/diff-viewer) permettent de conserver une remarque indépendante. Un lot privé reste local jusqu’à l’envoi. Une revue publique possède une autre destination, décrite dans [US16](../003-github/spec.md#us16).

## Vérification qui conditionne la livraison

Tester le round-trip d’un brouillon existant, un renommage et une perte du droit de lecture entre ajout et envoi. Les anciennes mentions textuelles restent littérales. Ne pas exiger les nouvelles portées Git pour accepter les remarques sur le diff de session actuel.
