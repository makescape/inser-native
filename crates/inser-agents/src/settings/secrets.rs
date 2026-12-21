//! Port de `settings/secrets.ts` — page « Secrets » (pur). Les identités du courtier de secrets
//! (`secret-identities.json`, `harness_secret_identities`) : nom, hôtes autorisés, en-tête qui
//! porte la valeur. De la valeur, la fenêtre ne sait que sa présence (`stored`) : elle part au
//! coffre de la machine (`harness_secret_value_set`) et n'en revient jamais.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{SecretIdentityEntry, SecretIdentityView, Vault};

/// L'en-tête proposé pour une nouvelle identité.
pub const DEFAULT_HEADER: &str = "Authorization: Bearer {secret}";

/// Où le coffre de la machine garde les valeurs.
pub fn vault_label(vault: Vault) -> &'static str {
    match vault {
        Vault::Keychain => tr("system keychain", "trousseau de la machine"),
        Vault::File => tr("private files on this machine", "fichiers privés de la machine"),
    }
}

/// Le nom de l'en-tête d'un modèle `Nom: texte{secret}texte`.
pub fn header_name(header: &str) -> &str {
    header.split(':').next().unwrap_or(header).trim()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueTone {
    Ok,
    Missing,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueState {
    pub tone: ValueTone,
    pub label: String,
}

/// Ce que la page dit de la valeur d'une identité : jamais la valeur, seulement sa présence.
pub fn value_state(stored: bool, vault_error: Option<&str>) -> ValueState {
    if let Some(e) = vault_error.filter(|e| !e.is_empty()) {
        return ValueState { tone: ValueTone::Error, label: tr_format!("Could not read the vault: {e}", "Coffre illisible : {e}") };
    }
    if stored {
        ValueState { tone: ValueTone::Ok, label: tr("Value saved", "Valeur enregistrée").into() }
    } else {
        ValueState {
            tone: ValueTone::Missing,
            label: tr("No value stored. Even approved requests will be denied.", "Aucune valeur : un appel autorisé sera refusé à l'agent")
                .into(),
        }
    }
}

/// Les entrées telles qu'elles s'envoient (`harness_secret_identities_save` remplace tout le fichier).
pub fn entries_of(identities: &[SecretIdentityView]) -> Vec<SecretIdentityEntry> {
    identities.iter().map(|i| i.entry.clone()).collect()
}

/// Une identité remplacée (par son nom d'avant, par défaut le sien) ou ajoutée en dernier.
pub fn with_identity(entries: &[SecretIdentityEntry], entry: SecretIdentityEntry, previous_name: Option<&str>) -> Vec<SecretIdentityEntry> {
    let previous = previous_name.unwrap_or(&entry.name).to_string();
    let mut out = entries.to_vec();
    match out.iter().position(|e| e.name == previous) {
        Some(at) => out[at] = entry,
        None => out.push(entry),
    }
    out
}

pub fn without_identity(entries: &[SecretIdentityEntry], name: &str) -> Vec<SecretIdentityEntry> {
    entries.iter().filter(|e| e.name != name).cloned().collect()
}

/// Un hôte ajouté à une identité, tel que tapé (le harness le vérifie et l'écrit à sa façon).
pub fn with_host(entries: &[SecretIdentityEntry], name: &str, host: &str) -> Vec<SecretIdentityEntry> {
    entries
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if e.name == name {
                e.hosts.push(host.trim().into());
            }
            e
        })
        .collect()
}

pub fn without_host(entries: &[SecretIdentityEntry], name: &str, host: &str) -> Vec<SecretIdentityEntry> {
    entries
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if e.name == name {
                e.hosts.retain(|h| h != host);
            }
            e
        })
        .collect()
}

/// Les hôtes d'une saisie libre : séparés par des virgules, des espaces ou des retours à la ligne.
pub fn hosts_of(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Un hôte déjà déclaré pour cette identité, à la casse et au port 443 près.
pub fn already_listed(hosts: &[String], host: &str) -> bool {
    let norm = |h: &str| {
        let h = h.trim().to_lowercase();
        h.strip_suffix(":443").map(str::to_string).unwrap_or(h)
    };
    hosts.iter().any(|h| norm(h) == norm(host))
}

/// Ce que fait le retrait d'une identité, dit avant de confirmer.
pub fn remove_identity_warning(name: &str, stored: bool) -> String {
    let value = if stored {
        tr(" and its value will be removed from this machine’s vault", " et sa valeur est retirée du coffre de la machine")
    } else {
        ""
    };
    tr_format!(
        "The declaration for {name} will be removed from secret-identities.json{value}. Agents will no longer be able to call services with this identity.",
        "La déclaration de {name} est retirée de secret-identities.json{value}. Un agent ne pourra plus appeler de service sous cette identité."
    )
}

/// Ce que fait le retrait d'une valeur (`harness_secret_value_remove`).
pub fn remove_value_warning(name: &str) -> String {
    tr_format!(
        "The value for {name} will be removed from this machine’s vault. Even approved requests using this identity will be denied until a new value is stored.",
        "La valeur de {name} quitte le coffre de la machine. Tant qu'aucune autre n'est enregistrée, un appel sous cette identité, même autorisé, sera refusé à l'agent."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, hosts: &[&str], header: &str) -> SecretIdentityEntry {
        SecretIdentityEntry { name: name.into(), hosts: hosts.iter().map(|h| h.to_string()).collect(), header: header.into() }
    }
    fn gh() -> SecretIdentityEntry {
        entry("gh", &["api.github.com"], "Authorization: Bearer {secret}")
    }
    fn corp() -> SecretIdentityEntry {
        entry("corp", &["api.corp.example:8443"], "X-Api-Key: {secret}")
    }

    /// « secrets : présence de la valeur, jamais la valeur ; coffre illisible »
    #[test]
    fn presence_de_la_valeur() {
        assert_eq!(value_state(true, None), ValueState { tone: ValueTone::Ok, label: "Value saved".into() });
        assert_eq!(value_state(false, None).tone, ValueTone::Missing);
        assert_eq!(
            value_state(false, Some("trousseau verrouillé")),
            ValueState { tone: ValueTone::Error, label: "Could not read the vault: trousseau verrouillé".into() }
        );
        assert_eq!(header_name(&gh().header), "Authorization");
    }

    /// « secrets : la liste entière se renvoie, une identité ou un hôte changé à sa place »
    #[test]
    fn liste_entiere() {
        let entries = entries_of(&[
            SecretIdentityView { entry: gh(), stored: true, vault_error: None },
            SecretIdentityView { entry: corp(), stored: false, vault_error: None },
        ]);
        assert_eq!(entries, [gh(), corp()]);
        assert_eq!(with_host(&entries, "gh", "  uploads.github.com ")[0].hosts, ["api.github.com", "uploads.github.com"]);
        assert!(without_host(&entries, "corp", "api.corp.example:8443")[1].hosts.is_empty());
        let changed = SecretIdentityEntry { header: "X-Token: {secret}".into(), ..gh() };
        assert_eq!(with_identity(&entries, changed, None)[0].header, "X-Token: {secret}");
        let meteo = entry("meteo", &["a.example"], "X: {secret}");
        assert_eq!(with_identity(&entries, meteo, None).iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["gh", "corp", "meteo"]);
        assert_eq!(without_identity(&entries, "gh"), [corp()]);
        assert_eq!(entries[0], gh());
    }

    /// « secrets : saisie des hôtes, doublon à la casse et au port 443 près »
    #[test]
    fn saisie_des_hotes() {
        assert_eq!(hosts_of("api.github.com, uploads.github.com\nx.example"), ["api.github.com", "uploads.github.com", "x.example"]);
        assert!(already_listed(&["api.github.com".into()], "API.GitHub.com:443"));
        assert!(!already_listed(&["api.corp.example:8443".into()], "api.corp.example"));
    }

    /// « secrets : les confirmations disent la conséquence réelle »
    #[test]
    fn confirmations() {
        assert_eq!(
            remove_identity_warning("gh", true),
            "The declaration for gh will be removed from secret-identities.json and its value will be removed from this machine’s vault. Agents will no longer be able to call services with this identity."
        );
        assert!(!remove_identity_warning("corp", false).contains("vault"));
        assert!(remove_value_warning("gh").contains("The value for gh will be removed from this machine’s vault"));
    }
}
