//! Connexion facultative à Linear. Le fichier d'autorisation privé est lu par curl.
//! Aucune valeur d'en-tête dans les arguments, dans le journal ou dans les réglages.

use std::path::Path;

use super::*;

const URL: &str = "https://api.linear.app/graphql";
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const HEADERS_ENV: &str = "INSER_LINEAR_READ_HEADERS";

/// Ne lit que des requêtes typées et n'accepte ni redirection ni configuration curl implicite.
pub struct LinearHttp;

fn authorized_file(path: &Path) -> bool {
    if !path.is_absolute() || path.to_str().is_none_or(|value| value.contains(['\n', '\r'])) {
        return false;
    }
    let Ok(meta) = path.symlink_metadata() else { return false };
    if !meta.is_file() || !(1..=4096).contains(&meta.len()) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return false;
        }
    }
    true
}

fn read_request(curl: &str, headers: &str, query: &LinearQuery) -> Result<ExecRequest, TicketFailure> {
    let body = serde_json::to_vec(&query.body()).map_err(|_| malformed())?;
    if body.len() > 32768 {
        return Err(malformed());
    }
    let mut request = ExecRequest::new(curl, std::env::temp_dir()).args([
        "--disable", "--silent", "--globoff", "--proto", "=https", "--max-redirs", "0",
        "--max-time", "14", "--max-filesize", &MAX_RESPONSE.to_string(),
        "--header", &format!("@{headers}"), "--header", "Content-Type: application/json",
        "--data-binary", "@-", "--write-out", "\\n%{http_code}", "--url", URL,
    ]);
    request.stdin = Some(body);
    request.timeout = Some(DEADLINE);
    Ok(request)
}

fn unpack(out: &ExecOutput) -> Result<Value, TicketFailure> {
    if out.cancelled || out.timed_out || !out.success() || out.stdout.len() > MAX_RESPONSE + 4 {
        return Err(TicketFailure::Unavailable(tr("Linear request failed or timed out", "Échec ou délai dépassé pour Linear").into()));
    }
    let n = out.stdout.iter().rposition(|b| *b == b'\n').ok_or_else(malformed)?;
    match &out.stdout[n + 1..] {
        b"200" => {}
        b"401" | b"403" => return Err(TicketFailure::Forbidden(tr("Linear access denied", "Accès Linear refusé").into())),
        b"404" => return Err(TicketFailure::NotFound),
        b"429" => return Err(TicketFailure::Unavailable(tr("Linear read limit reached", "Limite de lecture Linear atteinte").into())),
        _ => return Err(malformed()),
    }
    let mut reply: Value = serde_json::from_slice(&out.stdout[..n]).map_err(|_| malformed())?;
    // Une réponse GraphQL HTTP 200 peut contenir à la fois des lignes et une erreur.
    if reply.get("errors").is_some_and(|e| !e.is_null() && e.as_array().is_none_or(|a| !a.is_empty())) {
        return Err(TicketFailure::Unavailable(tr("Linear could not return a complete response", "Linear n’a pas pu renvoyer de réponse complète").into()));
    }
    if !reply["data"].is_object() {
        return Err(malformed());
    }
    Ok(reply["data"].take())
}

#[async_trait]
impl LinearTransport for LinearHttp {
    async fn query(&self, query: &LinearQuery) -> Result<Value, TicketFailure> {
        let path = std::env::var(HEADERS_ENV).ok().filter(|s| authorized_file(Path::new(s)))
            .ok_or_else(|| TicketFailure::Unavailable(linear_unavailable()))?;
        let curl = crate::catalog::system_curl().map_err(TicketFailure::Unavailable)?;
        let request = read_request(curl.to_str().ok_or_else(malformed)?, &path, query)?;
        let out = LocalBackend.exec(&request, CancelToken::default()).await.map_err(|_| {
            TicketFailure::Unavailable(tr("Could not run curl for Linear", "Impossible de lancer curl pour Linear").into())
        })?;
        unpack(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origine_fixe_et_documents_de_lecture_seulement() {
        let header_file = std::env::temp_dir().join("fichier-de-test-inexistant");
        let p = header_file.to_str().unwrap();
        assert!(!authorized_file(Path::new("relatif")));
        for query in [
            LinearQuery::Viewer,
            LinearQuery::TeamIssues { team: "ENG".into(), first: 12, after: None },
            LinearQuery::Issue { id: "synthetic-10".into() },
        ] {
            let req = read_request("curl-test", p, &query).unwrap();
            assert_eq!(req.args.first().unwrap(), "--disable");
            assert_eq!(req.args.last().unwrap(), URL);
            assert!(!req.args.iter().any(|s| s.contains("location") || s.contains("Authorization")));
            let sent: Value = serde_json::from_slice(req.stdin.as_ref().unwrap()).unwrap();
            assert_eq!(sent, query.body());
            assert!(query.document().starts_with("query "));
        }
    }

    #[test]
    fn ni_retour_partiel_ni_texte_du_service_dans_une_erreur() {
        let response = |json: Value, status: u16| ExecOutput {
            stdout: format!("{json}\n{status}").into_bytes(),
            stderr: b"PRIVATE".to_vec(), code: Some(0), timed_out: false, cancelled: false,
        };
        let success = json!({"data":{"viewer":{"id":"a"}}});
        assert_eq!(unpack(&response(success.clone(), 200)).unwrap(), success["data"]);
        for code in [301, 401, 403, 404, 429, 500] {
            let err = unpack(&response(success.clone(), code)).unwrap_err();
            assert!(!err.to_string().contains("PRIVATE"));
        }
        let partial = json!({"data":{"viewer":{"id":"a"}},"errors":[{"message":"PRIVATE"}]});
        let err = unpack(&response(partial, 200)).unwrap_err();
        assert!(!err.to_string().contains("PRIVATE"));
    }
}
