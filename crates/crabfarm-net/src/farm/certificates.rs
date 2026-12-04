//! Certificate issuance, key validation and certified node identity.

use super::{ED25519_SPKI_PREFIX, Identity, MAX_NODE_NAME, NODE_ID_URI_PREFIX, unix_now};
use crate::proto::NodeId;
use anyhow::{Context, ensure};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ED25519, SanType, SubjectPublicKeyInfo,
};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

// ---------------------------------------------------------------- certs

/// Validate a machine name before a caller changes an existing identity.
pub fn validate_node_name(name: &str) -> anyhow::Result<()> {
    ensure!(!name.is_empty(), "node name is empty");
    ensure!(
        name.chars().count() <= MAX_NODE_NAME,
        "node name longer than {MAX_NODE_NAME} characters"
    );
    ensure!(
        !name.chars().any(char::is_control),
        "node name contains control characters"
    );
    Ok(())
}

fn validity_from_now(
    back_secs: i64,
    ahead_secs: i64,
) -> anyhow::Result<(time::OffsetDateTime, time::OffsetDateTime)> {
    let now = unix_now() as i64;
    Ok((
        time::OffsetDateTime::from_unix_timestamp(now - back_secs)?,
        time::OffsetDateTime::from_unix_timestamp(now + ahead_secs)?,
    ))
}

const TEN_YEARS_SECS: i64 = 10 * 365 * 24 * 3600;
/// Back-dated start tolerates clock skew between farm machines.
const SKEW_SECS: i64 = 24 * 3600;

pub(super) fn ca_params() -> anyhow::Result<CertificateParams> {
    let mut p = CertificateParams::new(Vec::<String>::new())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "crabfarm farm CA");
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    (p.not_before, p.not_after) = validity_from_now(SKEW_SECS, TEN_YEARS_SECS)?;
    Ok(p)
}

/// What a node certificate may be used for. Public only so integration tests can build deliberately
/// restricted certificates; signing needs the CA key, so this grants nothing.
pub struct NodeCertSpec<'a> {
    pub node_name: &'a str,
    pub node_id: NodeId,
    pub ekus: Vec<ExtendedKeyUsagePurpose>,
    pub not_before: time::OffsetDateTime,
    pub not_after: time::OffsetDateTime,
}

fn node_cert_params(spec: &NodeCertSpec<'_>) -> anyhow::Result<CertificateParams> {
    validate_node_name(spec.node_name)?;
    let mut p = CertificateParams::new(Vec::<String>::new())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, spec.node_name);
    p.distinguished_name = dn;
    let uri = format!("{NODE_ID_URI_PREFIX}{}", spec.node_id.to_hex());
    p.subject_alt_names = vec![SanType::URI(uri.try_into().context("node id SAN")?)];
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = spec.ekus.clone();
    p.not_before = spec.not_before;
    p.not_after = spec.not_after;
    Ok(p)
}

fn ed25519_spki(public_key: &[u8]) -> anyhow::Result<SubjectPublicKeyInfo> {
    ensure!(
        public_key.len() == 32,
        "public key must be a raw 32-byte Ed25519 key"
    );
    let mut der = ED25519_SPKI_PREFIX.to_vec();
    der.extend_from_slice(public_key);
    Ok(SubjectPublicKeyInfo::from_der(&der)?)
}

fn load_keypair(pkcs8: &[u8]) -> anyhow::Result<KeyPair> {
    Ok(KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(pkcs8),
        &PKCS_ED25519,
    )?)
}

pub fn sign_node_cert_with(
    id: &Identity,
    spec: &NodeCertSpec<'_>,
    public_key: &[u8],
) -> anyhow::Result<Vec<u8>> {
    let ca_key = id
        .ca_key_der
        .as_ref()
        .context("this node does not hold the farm CA key")?;
    let issuer = Issuer::from_ca_cert_der(
        &CertificateDer::from(id.ca_cert_der.as_slice()),
        load_keypair(ca_key)?,
    )?;
    let params = node_cert_params(spec)?;
    let cert = params.signed_by(&ed25519_spki(public_key)?, &issuer)?;
    Ok(cert.der().to_vec())
}

/// CA side: sign a node certificate for `public_key` (raw Ed25519, 32 bytes).
/// CN = node_name, SAN URI `crabfarm:node:<node id hex>`. 10-year validity.
/// Both server-auth and client-auth EKUs: every node is both.
pub fn sign_node_cert(
    id: &Identity,
    node_name: &str,
    node_id: NodeId,
    public_key: &[u8],
) -> anyhow::Result<Vec<u8>> {
    let (not_before, not_after) = validity_from_now(SKEW_SECS, TEN_YEARS_SECS)?;
    let spec = NodeCertSpec {
        node_name,
        node_id,
        ekus: vec![
            ExtendedKeyUsagePurpose::ServerAuth,
            ExtendedKeyUsagePurpose::ClientAuth,
        ],
        not_before,
        not_after,
    };
    sign_node_cert_with(id, &spec, public_key)
}

/// Extract the node id from a peer certificate (SAN URI).
pub fn node_id_from_cert(cert_der: &[u8]) -> anyhow::Result<NodeId> {
    use x509_parser::extensions::{GeneralName, ParsedExtension};
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| anyhow::anyhow!("parse certificate: {e}"))?;
    let mut found: Option<NodeId> = None;
    for ext in cert.extensions() {
        if let ParsedExtension::SubjectAlternativeName(san) = ext.parsed_extension() {
            for name in &san.general_names {
                if let GeneralName::URI(uri) = name
                    && let Some(h) = uri.strip_prefix(NODE_ID_URI_PREFIX)
                {
                    ensure!(found.is_none(), "certificate carries more than one node id");
                    let bytes = data_encoding::HEXLOWER
                        .decode(h.as_bytes())
                        .context("node id is not lowercase hex")?;
                    let arr: [u8; 16] = bytes
                        .try_into()
                        .map_err(|_| anyhow::anyhow!("node id is not 16 bytes"))?;
                    found = Some(NodeId(arr));
                }
            }
        }
    }
    found.context("certificate has no crabfarm node id")
}

/// CN of a certificate (the node name), for display only.
pub fn node_name_from_cert(cert_der: &[u8]) -> anyhow::Result<String> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| anyhow::anyhow!("parse certificate: {e}"))?;
    let cn = cert
        .subject()
        .iter_common_name()
        .next()
        .context("certificate has no common name")?
        .as_str()
        .map_err(|e| anyhow::anyhow!("common name: {e}"))?;
    Ok(cn.to_string())
}
