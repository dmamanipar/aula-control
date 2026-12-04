//! CA del aula, certificados de equipo y TLS 1.3 mutuo.
//! Dueño: `seguridad-acceso`. Pendiente: alta en línea, revocación, reglas de acceso y LDAP.

#![cfg_attr(test, allow(clippy::unwrap_used))]

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use time::{Duration, OffsetDateTime};

/// Nombre que los agentes exigen en el certificado del servidor, sea cual sea su IP.
pub const SERVER_NAME: &str = "aula-servidor";
const ALPN: &[u8] = b"aula/1";

const CA_CERT: &str = "ca.pem";
const CA_KEY: &str = "ca.key";
const CERT: &str = "cert.pem";
const KEY: &str = "key.pem";

#[derive(Debug, thiserror::Error)]
pub enum PkiError {
    #[error("nombre de equipo no válido: use de 1 a 63 letras, números, '-' o '_'")]
    BadName,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("certificado: {0}")]
    Certificate(#[from] rcgen::Error),
    #[error("TLS: {0}")]
    Tls(#[from] rustls::Error),
    #[error("PEM no válido: {0}")]
    Pem(String),
    #[error("verificador de clientes: {0}")]
    Verifier(String),
}

// `ring` se marca obsoleto por no ofrecer algoritmos poscuánticos. Se mantiene porque
// `aws-lc-rs` complica la compilación en Windows; revisarlo en un ADR.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Comprueba que el nombre de equipo sirva como identidad y como nombre de carpeta.
pub fn check_host_name(name: &str) -> Result<(), PkiError> {
    let valid = (1..=63).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if valid {
        Ok(())
    } else {
        Err(PkiError::BadName)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Server,
    Agent,
}

/// Certificado, clave y CA en la que se confía.
#[derive(Debug)]
pub struct Identity {
    ca_pem: String,
    cert_pem: String,
    key_pem: String,
}

fn write_new(path: &Path, content: &str, private: bool) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private; // En Windows protege la carpeta con su ACL.
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()
}

fn certificate(pem: &str) -> Result<CertificateDer<'static>, PkiError> {
    CertificateDer::from_pem_slice(pem.as_bytes()).map_err(|e| PkiError::Pem(e.to_string()))
}

impl Identity {
    /// Guarda en `dir`. Nunca sobrescribe una identidad existente.
    pub fn save(&self, dir: &Path) -> Result<(), PkiError> {
        fs::create_dir_all(dir)?;
        write_new(&dir.join(CA_CERT), &self.ca_pem, false)?;
        write_new(&dir.join(CERT), &self.cert_pem, false)?;
        write_new(&dir.join(KEY), &self.key_pem, true)?;
        Ok(())
    }

    pub fn load(dir: &Path) -> Result<Self, PkiError> {
        Ok(Self {
            ca_pem: fs::read_to_string(dir.join(CA_CERT))?,
            cert_pem: fs::read_to_string(dir.join(CERT))?,
            key_pem: fs::read_to_string(dir.join(KEY))?,
        })
    }

    #[allow(clippy::type_complexity)]
    fn parts(
        &self,
    ) -> Result<
        (
            RootCertStore,
            Vec<CertificateDer<'static>>,
            PrivateKeyDer<'static>,
        ),
        PkiError,
    > {
        let mut roots = RootCertStore::empty();
        roots.add(certificate(&self.ca_pem)?)?;
        let key = PrivateKeyDer::from_pem_slice(self.key_pem.as_bytes())
            .map_err(|e| PkiError::Pem(e.to_string()))?;
        Ok((roots, vec![certificate(&self.cert_pem)?], key))
    }

    /// TLS del servidor: exige certificado de cliente firmado por la CA del aula.
    pub fn server_tls(&self) -> Result<ServerConfig, PkiError> {
        let (roots, chain, key) = self.parts()?;
        let provider = provider();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .map_err(|e| PkiError::Verifier(e.to_string()))?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        Ok(config)
    }

    /// TLS del agente: solo confía en la CA del aula y presenta su certificado.
    pub fn client_tls(&self) -> Result<ClientConfig, PkiError> {
        let (roots, chain, key) = self.parts()?;
        let provider = provider();
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, key)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        Ok(config)
    }
}

/// Autoridad de certificados de un aula.
pub struct Ca {
    cert_pem: String,
    issuer: Issuer<'static, KeyPair>,
}

impl std::fmt::Debug for Ca {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ca { .. }") // La clave no debe acabar en un registro.
    }
}

impl Ca {
    /// Crea una CA nueva en `dir`. Falla si ya hay una.
    pub fn create(dir: &Path) -> Result<Self, PkiError> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params
            .distinguished_name
            .push(DnType::CommonName, "Aula Control CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let now = OffsetDateTime::now_utc();
        params.not_before = now - Duration::days(1);
        params.not_after = now + Duration::days(3650);
        let cert_pem = params.self_signed(&key)?.pem();

        fs::create_dir_all(dir)?;
        write_new(&dir.join(CA_KEY), &key.serialize_pem(), true)?;
        write_new(&dir.join(CA_CERT), &cert_pem, false)?;
        Self::load(dir)
    }

    pub fn load(dir: &Path) -> Result<Self, PkiError> {
        let cert_pem = fs::read_to_string(dir.join(CA_CERT))?;
        let key = KeyPair::from_pem(&fs::read_to_string(dir.join(CA_KEY))?)?;
        let issuer = Issuer::from_ca_cert_pem(&cert_pem, key)?;
        Ok(Self { cert_pem, issuer })
    }

    /// Emite el certificado del servidor, válido dos años.
    pub fn issue_server(&self) -> Result<Identity, PkiError> {
        self.issue_for_two_years(Role::Server, SERVER_NAME)
    }

    /// Emite el certificado de un equipo; `host` será su identidad ante el servidor.
    pub fn issue_agent(&self, host: &str) -> Result<Identity, PkiError> {
        self.issue_for_two_years(Role::Agent, host)
    }

    fn issue_for_two_years(&self, role: Role, name: &str) -> Result<Identity, PkiError> {
        let now = OffsetDateTime::now_utc();
        self.issue(
            role,
            name,
            now - Duration::days(1),
            now + Duration::days(730),
        )
    }

    /// Emisión con validez explícita.
    pub fn issue(
        &self,
        role: Role,
        name: &str,
        not_before: OffsetDateTime,
        not_after: OffsetDateTime,
    ) -> Result<Identity, PkiError> {
        check_host_name(name)?;
        let key = KeyPair::generate()?;
        let san = match role {
            Role::Server => vec![SERVER_NAME.to_owned()],
            Role::Agent => Vec::new(),
        };
        let mut params = CertificateParams::new(san)?;
        params.distinguished_name.push(DnType::CommonName, name);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        // El uso extendido impide que un equipo se haga pasar por el servidor.
        params.extended_key_usages = vec![match role {
            Role::Server => ExtendedKeyUsagePurpose::ServerAuth,
            Role::Agent => ExtendedKeyUsagePurpose::ClientAuth,
        }];
        params.not_before = not_before;
        params.not_after = not_after;
        let cert_pem = params.signed_by(&key, &self.issuer)?.pem();
        Ok(Identity {
            ca_pem: self.cert_pem.clone(),
            cert_pem,
            key_pem: key.serialize_pem(),
        })
    }
}

/// Nombre de equipo de un certificado **ya verificado por TLS**.
pub fn peer_host_name(certificate_der: &[u8]) -> Option<String> {
    let (_, parsed) = x509_parser::parse_x509_certificate(certificate_der).ok()?;
    let name = parsed.subject().iter_common_name().next()?.as_str().ok()?;
    check_host_name(name).ok()?;
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_identity_survives_disk_and_names_the_host() {
        let dir = tempfile::tempdir().unwrap();
        Ca::create(dir.path()).unwrap();
        let ca = Ca::load(dir.path()).unwrap();
        let target = dir.path().join("pc-01");
        ca.issue_agent("pc-01").unwrap().save(&target).unwrap();
        let loaded = Identity::load(&target).unwrap();
        loaded.client_tls().unwrap();
        ca.issue_server().unwrap().server_tls().unwrap();
        let der = certificate(&loaded.cert_pem).unwrap();
        assert_eq!(peer_host_name(&der).as_deref(), Some("pc-01"));
    }

    #[test]
    fn never_overwrites_and_rejects_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        let ca = Ca::create(dir.path()).unwrap();
        assert!(Ca::create(dir.path()).is_err());
        assert!(matches!(ca.issue_agent("../x"), Err(PkiError::BadName)));
        assert!(matches!(ca.issue_agent(""), Err(PkiError::BadName)));
    }
}
