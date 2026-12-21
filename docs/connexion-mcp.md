# Autoriser un connecteur MCP et utiliser ses prompts

US38 · DEV-INS-62 · [Spécification](features/parite-agents/006-activite/spec.md#us38) · [Contrat du lot](features/parite-agents/006-activite/contracts/activite.md#us38) · Base US37 ([présence par session](features/parite-agents/006-activite/spec.md#us37))

Depuis **Réglages → Serveurs MCP → Dans les sessions**, on autorise dans le navigateur un serveur d’une session ouverte, on annule ou on révoque cette autorisation, puis on prévisualise un prompt du serveur et on l’insère volontairement dans le brouillon de la session. Rien n’est envoyé.

## État dans cette version

| Élément | État |
|---|---|
| Client typé (`crates/inser-agents/src/harness/client/mcp_auth.rs`) | Livré, testé sur le harness simulé |
| Tentative, invalidation, prompts (`crates/inser-agents/src/settings/mcp/auth.rs`) | Livré, testé sur doubles |
| Insertion annulable dans le brouillon (`crates/inser-agents/src/compose/prompts.rs`) | Livré, testé |
| Vue des réglages (`crates/inser-agents-settings/src/pages/mcp/authorize.rs`) | Livrée, tests GPUI sur double |
| Avis dans le compositeur (`crates/inser-agents-ui/src/thread/composer/prompt_insert.rs`) | Livré, test GPUI |
| Double hors ligne (`crates/inser-agents/src/settings/mcp/auth_fixture.rs`) | Installé seulement par un test ou par `INSER_MOCK_MCP=presence` avec la feature `automation` et `INSER_HARNESS=mock` |
| Serveur réel, navigateur réel | **Non exercés ici.** La validation sur un serveur de recette reste à faire par le coordinateur |
| Saisie du code de retour (`harness_mcp_login_paste`) | **Absente** volontairement : aucune saisie de secret |

## Contrat suivi (Kernel 0.6.1)

| Méthode | Paramètres | Réponse |
|---|---|---|
| `harness_mcp_login` | `{name, taskId}` ou `{name, source}`, jamais les deux. `name` : nom déclaré ou `mcp:` suivi de 40 hexadécimaux | `{login, server, url, redirectUri, registration, state:{status:"waiting"\|"done"\|"failed", error?}}` |
| `harness_mcp_login_status`, `harness_mcp_login_cancel` | `{login}` | même forme ; une annulation se lit `failed` |
| `harness_mcp_logout` | comme `login` | `{removed}` |
| `harness_mcp_prompts` | `{taskId}` | `[{server, name, command, description, arguments:[{name, required, description}]}]` |
| `harness_mcp_prompt` | `{taskId, server (nom affiché), name, arguments}` | `{text}` |

Les opérations ne sont proposées que si le harness connecté les annonce (`harness_methods`), lien prêt, hors session Bash et avec `harness_mcp_statuses`. Les réglages proxy Bash n’autorisent aucune opération de session.

## Parcours

1. Choisir une session : son état est relu (US37).
2. **Autoriser dans le navigateur** sur un serveur « autorisation requise » : une tentative démarre pour cette seule session.
3. **Ouvrir dans le navigateur** : seul geste qui ouvre le lien. Le lien n’est affiché que par son hôte et n’est jamais copié. Un lien de domaine réservé `.invalid` n’est jamais ouvert.
4. La tentative est relue toutes les deux secondes, ou par **Vérifier**. Terminée côté hôte, l’état de la session est relu : seul un serveur correspondant, relu et connecté vaut connexion. La liste des prompts est alors lue.
5. Choisir un prompt, remplir les arguments. Les obligatoires sont vérifiés avant tout appel. Seuls les arguments déclarés et remplis partent.
6. **Prévisualiser le texte** : le texte rendu s’affiche comme contenu externe, « pas une commande, non envoyé ».
7. **Insérer dans le brouillon de …** : le texte s’ajoute après le brouillon existant. Le compositeur de la session affiche un avis avec **Annuler l’insertion**, qui rend le brouillon exact, et **Garder**. Une retouche du brouillon retire l’avis sans rien écraser.
8. **Révoquer l’autorisation** (`harness_mcp_logout`) diffère de **Déconnecter de cette session** (`harness_mcp_disconnect`, US37).

## Refus, invalidation et reprise

- Une seule opération à la fois par session. Un second clic ne refait rien.
- Une annulation, une expiration (délai local de 10 minutes ou réponse de l’hôte) ou la réponse d’un autre serveur terminent la tentative. Le lien est oublié et le serveur relu. La tentative orpheline est annulée une fois, jamais relancée.
- Un changement d’hôte, de profil, de compte, de projet ou de tâche interrompt la tentative et écarte la liste et l’aperçu. Une réponse tardive est écartée.
- Une révocation pendant le rendu écarte l’aperçu et la liste. La réponse tardive est ignorée et le brouillon reste intact. Après révocation, la liste relue est vide.
- Un échec de rendu écarte la liste, qui doit être relue.
- Une réponse de forme inattendue donne un état explicite, sans recopier la valeur reçue.
- Un texte qui commencerait le brouillon par `/` serait lu comme une commande. Il est refusé.

## Ce qui n’apparaît jamais

L’URL de retour (`redirectUri`) n’est pas lue. Le lien d’autorisation reste en mémoire dans `AuthLink`, dont le `Debug` ne montre que l’hôte. Une erreur distante n’est gardée que par sa sorte (annulée, expirée, refusée). Les arguments saisis sont vidés à la fermeture du formulaire. La dernière insertion n’est gardée qu’en mémoire.

## Recette sur double

```sh
cargo test --locked --offline -p inser-agents -p inser-agents-settings --lib mcp
cargo test --locked --offline -p inser-agents --lib compose::prompts
cargo test --locked --offline -p inser-agents-ui --lib texte_de_prompt_insere
```

Dans l’application de recette (`INSER_HARNESS=mock`, `INSER_MOCK_MCP=presence`, feature `automation`), le double se pose au-dessus de `PresenceFixture` :

```rust
let presence = PresenceFixture::install(mock, &[ /* … */ ]);
inser_agents::settings::mcp::auth_fixture::AuthFixture::install(mock, &presence, &["desk-1795932000000-a41c09"]).complete_after(2);
```

La tentative se termine d’elle-même à la deuxième relecture, sans ouvrir de navigateur. Le serveur `fixture` offre alors le prompt `hello` (`topic` requis, `tone` facultatif), qui rend `Read <topic> locally.`.
