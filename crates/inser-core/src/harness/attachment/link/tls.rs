//! La configuration TLS 1.3 des deux côtés. Aucun calcul cryptographique ici : la signature de la
//! poignée de main est vérifiée par rustls sur la clé présentée ; ce module décide seulement quelle
//! clé est attendue.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{AlwaysResolvesClientRawPublicKeys, Resumption};
use rustls::crypto::{verify_tls13_signature_with_raw_key, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage};
use rustls::version::TLS13;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig, SignatureScheme,
};

use super::super::ClientKind;
use super::keys::{id_of, Keys, Role};

/// Ce que le pair demande, négocié pendant la poignée de main et couvert par elle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Attach(ClientKind),
    /// Lire un fil partagé, sans association.
    Thread,
}

impl Purpose {
    const ALL: [Purpose; 4] = [
        Self::Attach(ClientKind::Desktop),
        Self::Attach(ClientKind::Web),
        Self::Attach(ClientKind::Mobile),
        Self::Thread,
    ];

    fn alpn(self) -> &'static [u8] {
        match self {
            Self::Attach(ClientKind::Desktop) => b"inser.attach.desktop",
            Self::Attach(ClientKind::Web) => b"inser.attach.web",
            Self::Attach(ClientKind::Mobile) => b"inser.attach.mobile",
            Self::Thread => b"inser.thread",
        }
    }

    pub(super) fn of(alpn: Option<&[u8]>) -> Option<Self> {
        Self::ALL.into_iter().find(|p| Some(p.alpn()) == alpn)
    }
}

/// `ring` est déjà le fournisseur du dépôt. rustls le déprécie faute d'échange de clés
/// post-quantique : sans objet ici, rien ne quitte la machine ni ne peut être enregistré en route.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn signed(
    provider: &CryptoProvider,
    message: &[u8],
    key: &CertificateDer<'_>,
    signature: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, Error> {
    verify_tls13_signature_with_raw_key(
        message,
        &SubjectPublicKeyInfoDer::from(key.as_ref()),
        signature,
        &provider.signature_verification_algorithms,
    )
}

fn only_tls13() -> Error {
    Error::General("TLS 1.3 only".into())
}

/// L'hôte accepte toute clé Ed25519 dont le pair **prouve** la possession. Ses droits se lisent
/// ensuite dans l'autorité : une clé inconnue ne peut que présenter une invitation.
#[derive(Debug)]
struct AnyProvenKey(Arc<CryptoProvider>);

impl ClientCertVerifier for AnyProvenKey {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        if intermediates.is_empty() && id_of(Role::Device, end_entity).is_some() {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(CertificateError::BadEncoding.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(only_tls13())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        signed(&self.0, message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// L'appareil n'accepte que la clé dont l'empreinte est l'hôte du ticket.
#[derive(Debug)]
struct PinnedHost {
    id: String,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedHost {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if intermediates.is_empty() && id_of(Role::Host, end_entity).as_deref() == Some(self.id.as_str()) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(only_tls13())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        signed(&self.provider, message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

pub(super) fn server(keys: &Keys) -> Result<Arc<ServerConfig>, String> {
    let provider = provider();
    let mut config = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&TLS13])
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(Arc::new(AnyProvenKey(provider)))
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(keys.certified())));
    config.alpn_protocols = Purpose::ALL.iter().map(|p| p.alpn().to_vec()).collect();
    // Chaque connexion refait la preuve : aucune reprise de session, aucune donnée anticipée.
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    config.max_early_data_size = 0;
    Ok(Arc::new(config))
}

pub(super) fn client(keys: &Keys, host_id: &str, purpose: Purpose) -> Result<Arc<ClientConfig>, String> {
    let provider = provider();
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedHost { id: host_id.into(), provider }))
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(keys.certified())));
    config.alpn_protocols = vec![purpose.alpn().to_vec()];
    config.resumption = Resumption::disabled();
    config.enable_sni = false;
    Ok(Arc::new(config))
}

/// Un nom de forme valable exigé par l'API ; il n'est ni envoyé ni vérifié, seule la clé compte.
pub(super) fn unused_name() -> ServerName<'static> {
    ServerName::IpAddress(std::net::Ipv4Addr::UNSPECIFIED.into())
}
