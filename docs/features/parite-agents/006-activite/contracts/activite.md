# Contrats · Retrouver son travail et connecter ses outils

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **L** — logique locale dans Inser.
- **H** — garantie à valider ou à ajouter côté hôte.
- **E** — intégration à une plateforme ou à un outil tiers.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

<a id="us34"></a>

## [US34](../spec.md#us34) · Lot d’import · L+H

Lire en local les seules sources choisies via des lecteurs versionnés distincts. Prévisualiser les volumes et le mappage. Valider chaque enregistrement, isoler les fragments illisibles et enregistrer par conversation de façon atomique. Ni les préférences Tauri ni les identifiants internes de session ne servent de preuve de reprise native.

**Résultat et reprise** — Une source inconnue reste en lecture seule. La reprise native exige un identifiant réutilisable et l’accord explicite de l’hôte et du compte. Sinon proposer une copie d’extraits dans un nouveau brouillon. Une copie adoptée reste externe au cycle de suppression. Ne jamais modifier les fichiers importés.

[Tests de contrat](../quickstart.md#us34)

<a id="us35"></a>

## [US35](../spec.md#us35) · Tâche avant session · L+E

Créer localement ou lire un ticket autorisé en lecture seule. Une seule tâche active par origine qualifiée et projet sauf duplication volontaire. À la délégation, relire la source, proposer le texte, la copie et le moteur, puis réserver une identité de session avant départ. Rattacher un fil existant ne déclenche aucun tour.

**Résultat et reprise** — Une divergence distante impose de choisir quelle version reprendre. Si la tâche existe sans retour d’admission, consulter les sessions et le journal avant relance. Distinguer « Déléguée » et « Terminée ». Fermer localement ne ferme jamais un ticket externe.

[Tests de contrat](../quickstart.md#us35)

<a id="us36"></a>

## [US36](../spec.md#us36) · Élément à traiter · L+E

Projeter l’attention dans le Board, la palette et les fenêtres à partir de la même clé. Pour une échéance, conserver l’instant UTC et le fuseau choisi. Pour une autorisation, rouvrir l’élément courant avant toute décision. L’alerte système par défaut contient le minimum nécessaire.

**Résultat et reprise** — Lu, reporté et résolu sont distincts. Une permission bloquante reste visible même si son rappel est différé. Réconcilier le réveil et le lancement selon la dernière livraison connue. Sans service persistant, les échéances manquées se présentent à la réouverture.

[Tests de contrat](../quickstart.md#us36)

<a id="us37"></a>

## [US37](../spec.md#us37) · Connecteur et présence · L+K

Commencer par un catalogue local révisé avec champs requis et transport explicite. Réutiliser `harness_mcp_servers` et les opérations d’ajout et d’activation. Vérifier `harness_mcp_statuses` avec `taskId`, puis `harness_mcp_connect` ou `harness_mcp_disconnect` avec `taskId` et `name` si offerts.

**Résultat et reprise** — Distinguer connecté, en attente, désactivé, échec et autorisation requise. L’état d’une tâche ne réécrit pas le réglage global. Le statut seul ne prouve pas l’inventaire des outils. N’afficher que les données effectivement retournées par une découverte compatible et signaler le reste comme inconnu.

[Tests de contrat](../quickstart.md#us37)

<a id="us38"></a>

## [US38](../spec.md#us38) · Tentative de connexion et prompt · K

`harness_mcp_login` reçoit le nom et le contexte autorisé, tâche ou source selon le cas. Suivre `harness_mcp_login_status` par `login` et proposer `harness_mcp_login_cancel`. Distinguer `harness_mcp_logout` d’une déconnexion de tâche. Après succès, relire statut et `harness_mcp_prompts`.

**Résultat et reprise** — Pour `harness_mcp_prompt`, transmettre `taskId`, `server`, `name` et les seuls arguments fournis, après validation des obligatoires. Montrer le `text` retourné comme contenu externe. Un échec, un changement de tâche ou une révocation invalide la tentative, les réponses tardives et le cache de prompts.

[Tests de contrat](../quickstart.md#us38)
