# Client Web dédié Inser Agents

US44 · Contrat `inser.attach/1` · [Documentation](../../docs/rattachement-agents.md)

Pages HTML rendues par Rust (`crates/inser-core/src/harness/attachment/web.rs`), sans script, sans ressource externe et sans webview dans Inser. Le client Web est un appareil `web` distinct, avec ses propres droits. Une autorisation donnée au poste ne lui sert pas.

| Fichier | Rôle |
|---|---|
| `agents.css` | Style inclus dans chaque page. Couleurs claires et sombres, focus visible, aucune police ni image distante |

## Ce qui manque pour le servir

Aucun serveur n’est livré : aucune écoute, aucun port, aucun secret. Le futur service devra :

1. authentifier l’appareil Web, puis en tirer `device` et `account`, jamais d’un champ du formulaire ;
2. servir `web::page` avec l’en-tête `Content-Security-Policy: <web::CSP>`, `X-Content-Type-Options: nosniff` et `Referrer-Policy: no-referrer` ;
3. transmettre chaque `POST send` à `web::submit` et, en cas de refus, réafficher la page avec le texte saisi et la raison ;
4. utiliser un transport `inser.attach/1` vers l’hôte nommé, sans repli sur une autre machine.
