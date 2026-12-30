//! Un corpus de faux secrets : aucune valeur ne reste, et le texte ordinaire ne bouge pas.

use super::*;

/// (texte, valeur qui ne doit plus y être).
fn corpus() -> Vec<(String, String)> {
    let alnum = |n: usize| "aB3".repeat(n.div_ceil(3))[..n].to_owned();
    let mut cases: Vec<(String, String)> = [
        format!("ghp_{}", alnum(36)),
        format!("github_pat_{}", alnum(40)),
        format!("glpat-{}", alnum(20)),
        format!("xoxb-{}", alnum(24)),
        format!("sk-ant-api03-{}", alnum(40)),
        format!("sk_live_{}", alnum(24)),
        format!("rk_test_{}", alnum(24)),
        format!("whsec_{}", alnum(32)),
        format!("AKIA{}", "Z7".repeat(8)),
        format!("AIza{}", alnum(35)),
        format!("ya29.{}", alnum(40)),
        format!("npm_{}", alnum(36)),
        format!("hf_{}", alnum(34)),
        format!("pypi-{}", alnum(60)),
        format!("SG.{}.{}", alnum(22), alnum(43)),
        format!("eyJ{}.{}.{}", alnum(20), alnum(30), alnum(20)),
    ]
    .into_iter()
    .map(|token| (format!("Voici ({token}), merci."), token))
    .collect();
    let named = [
        "DB_PASSWORD=§",
        "export MYSQL_PASS=§",
        "password: §",
        "\"apiKey\": \"§\",",
        "curl -d \"{\\\"password\\\":\\\"§\\\"}\"",
        "token := §",
        "if (secret === '§') {}",
        "**Token** : §",
        "- **Mot de passe :** §",
        "Mot de passe\u{a0}: `§`",
        "mdp = §",
        "UID=app;PWD=§",
        "La clé d’API : §",
        "Jeton\u{202f}: §",
        "Authorization: Bearer §",
        "authorization: token §",
        "-H 'Authorization: Basic §'",
        "deploy --api-key § --force",
        "login --password '§'",
        "curl -s -u admin:§ https://exemple.test",
        "postgres://app:§@db.interne:5432/paie",
        "redis://:§@cache",
        "https://exemple.test/f?id=3&sig=§",
        "https://exemple.test/f?access_token=§",
        "https://discord.com/api/webhooks/123/§",
        "https://hooks.slack.com/services/T0/B0/§",
    ];
    cases.extend(named.iter().map(|line| (line.replace('§', "faux-Secret-42"), "faux-Secret-42".to_owned())));
    // Dans une phrase, des mots séparent le nom de sa valeur.
    let spoken = [
        "Le mot de passe de démonstration est : §. Garde-le pour la suite.",
        "Le mot de passe de la base est §, merci",
        "Mot de passe du compte admin : §",
        "Mot de passe (admin@demo.test) : `§`",
        "le mdp pour la base de test c'est §",
        "Utilise le mot de passe § pour la base.",
        "Connecte-toi avec le mot de passe « § »",
        "Le jeton du service de paie est : **§**",
        "La clé API de production = §",
        "La phrase de passe est §",
        "Les mots de passe de la recette sont : §",
        "The password for the demo database is §.",
        "Log in with password § and stop there",
        "The staging API_KEY we use is: §",
    ];
    cases.extend(spoken.iter().map(|line| (line.replace('§', "faux-Secret-42"), "faux-Secret-42".to_owned())));
    for kind in ["RSA PRIVATE KEY", "OPENSSH PRIVATE KEY", "PRIVATE KEY", "PGP PRIVATE KEY BLOCK"] {
        cases.push((format!("-----BEGIN {kind}-----\nMIIfauxcorps\n-----END {kind}-----\nfin"), "MIIfauxcorps".into()));
        // Coupée avant sa fin.
        cases.push((format!("-----BEGIN {kind}-----\nMIIfauxcorps"), "MIIfauxcorps".into()));
    }
    cases
}

#[test]
fn no_value_of_the_corpus_survives() {
    for (text, value) in corpus() {
        let (masked, n) = mask(&text);
        assert!(!masked.contains(&value) && n >= 1, "{text}\n→ {masked}");
        // Masquer de nouveau ne retire rien d'autre (une clé privée garde ses bornes, donc un compte).
        assert_eq!(mask(&masked).0, masked, "{text}");
        for with in ["[…]", "[secret]"] {
            let shared = &mask_together(&[&text], with)[0];
            assert!(!shared.0.contains(&value) && shared.1 >= 1, "{text}\n→ {}", shared.0);
            assert_eq!(mask_together(&[&shared.0], with)[0].0, shared.0, "{text}");
        }
    }
}

#[test]
fn ordinary_text_is_left_alone() {
    for text in [
        "a basic implementation, une carte de base",
        "max_tokens=4096, tokens: 15530",
        "fn login(password: &str, token: String) -> bool",
        "interface User { password: string; token?: string }",
        "Token::new() puis SecretKey::parse(x)",
        "password: required",
        "The token is: required. Le mot de passe est oublié.",
        "Le jeton est lu, les jetons aussi. Mot de passe oublié ?",
        "http://localhost:4873/@portee/paquet",
        "docker run -u 1000:1000 -v \"$PWD\":/src image",
        "- **Secrets** : le masquage passe avant la coupe. Token: the binary reads it.",
        "https://exemple.test/page?id=3&key_count=2",
        "-----BEGIN CERTIFICATE-----\nabc",
        "PASSWORD=\"\"",
        "L'option --token est lue.",
        "Le mot de passe est dans le fichier config2026.toml",
        "Le mot de passe de la base est oublié. Contacte support2026.",
        "Masquage des secrets du projet : DEV-INS-332",
        "Le secret du projet est décrit sur https://exemple.test/page2026",
        "CREATE TABLE u (password varchar(255), token_id bigint)",
        "if link.token().as_bytes() != rec.token_sha256 { return }",
        "\"cases/secret/config.toml\": \"39e344d95de27218827ed24541a5317b0cd68f58\"",
        "if let Some(tokens) = p[\"tokens\"].as_u64() {",
        "La clé API a changé le 2026-12-29, à 10h30",
        "TOKEN=***, déjà masqué",
        "API_KEY=[secret expurgé] et \"password\": \"[REDACTED]\"",
        "postgres://app:[secret expurgé]@db/paie",
    ] {
        assert_eq!(mask(text), (text.to_owned(), 0));
    }
}

#[test]
fn the_text_around_a_value_is_kept() {
    let (text, n) = mask("Authorization: Bearer abcdefgh12345678\nAPI_KEY=\"s3cr3t-valeur\"\nauthor: Jean\nok=true");
    assert_eq!((text.as_str(), n), ("Authorization: Bearer ***\nAPI_KEY=\"***\"\nauthor: Jean\nok=true", 2));
    let (text, n) = mask("postgres://app:faux42@db:5432/paie et https://exemple.test/f?sig=ab12&id=3");
    assert_eq!((text.as_str(), n), ("postgres://app:***@db:5432/paie et https://exemple.test/f?sig=***&id=3", 2));
    assert_eq!(mask("- **Mot de passe :** faux42\n- suite").0, "- **Mot de passe :** ***\n- suite");
    assert_eq!(mask("Le mot de passe est : faux42, merci").0, "Le mot de passe est : ***, merci");
    assert_eq!(mask("the API_KEY is: faux42").0, "the API_KEY is: ***");
    // Une seconde passe ne prend pas le mot qui suit le masque.
    let once = mask("TOKEN=abc \"note\" et suite").0;
    assert_eq!((once.as_str(), mask(&once)), ("TOKEN=*** \"note\" et suite", (once.clone(), 0)));
    assert_eq!(mask(r#"-d "{\"password\":\"faux42\"}""#).0, r#"-d "{\"password\":\"***\"}""#);
}

// Une valeur donnée une fois ne reste pas là où rien ne la signale.
#[test]
fn a_value_found_once_is_removed_from_every_text() {
    let texts = [
        "Connecte-toi avec faux-Secret-42",
        "Mot de passe : faux-Secret-42. Compte : admin",
        "J'ai utilisé `faux-Secret-42`, puis faux-Secret-42 encore.",
        "token: abc puis abc reste un mot",
    ];
    let masked = mask_together(&texts, "[…]");
    assert!(masked.iter().all(|(text, _)| !text.contains("faux-Secret-42")), "{masked:?}");
    assert_eq!(masked.iter().map(|(_, n)| *n).collect::<Vec<_>>(), [1, 1, 2, 1]);
    assert_eq!(masked[2].0, "J'ai utilisé `[…]`, puis […] encore.");
    assert_eq!(masked[3].0, "token: […] puis abc reste un mot");
}

// Ce qu'un texte a révélé quitte aussi ceux qui partent plus tard, sans se perdre en route.
#[test]
fn a_known_value_is_removed_from_later_texts() {
    let mut known = Vec::new();
    mask_known(&["Mot de passe : faux-Secret-42"], "[secret]", &mut known);
    assert_eq!(mask_known(&["Connexion avec faux-Secret-42", "rien"], "[secret]", &mut known), [
        ("Connexion avec [secret]".to_owned(), 1),
        ("rien".to_owned(), 0),
    ]);
    assert_eq!(known, ["faux-Secret-42"]);
}

// Une couleur au milieu d'un jeton ne le cache pas, et un texte sans séquence garde ses fins de ligne.
#[test]
fn a_colour_inside_a_token_does_not_hide_it() {
    let token = "ghp_0123456789abcdefghijABCDEFGHIJ";
    let coloured = format!("{}\u{1b}[31m{}", &token[..12], &token[12..]);
    let masked = mask_clean(&[&coloured, "a\r\nb"], "[secret]");
    assert_eq!(masked, [("[secret]".to_owned(), 1), ("a\r\nb".to_owned(), 0)]);
}

#[test]
fn controls_are_removed_without_touching_utf8() {
    assert_eq!(strip_controls("\u{1b}[31mérreur\u{1b}[0m : à\r\nfin\u{7}"), "érreur : à\nfin");
    assert_eq!(strip_controls("\u{1b}]0;titre\u{7}ok\u{1b}]8;;lien\u{1b}\\ici"), "okici");
    assert_eq!(strip_controls("a\tb\u{0}c"), "a\tbc");
}
