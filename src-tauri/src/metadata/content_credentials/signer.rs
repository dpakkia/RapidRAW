//! Local signing identity: a private CA and an ES256 end-entity certificate.
//!
//! The chain is generated on this machine and is not on any trust list, so
//! validators report "valid signature, unrecognised signer". It follows the C2PA
//! certificate profile (v3, CA-issued end entity, digitalSignature key usage,
//! emailProtection + C2PA claim-signing EKUs, AKI/SKI), which c2pa-rs enforces.
//!
//! The claim signer identifies the *product*, not the author: validators show its
//! subject as the app or device used. The subject is therefore fixed and never
//! contains the user's name (the author goes into a `cawg.metadata` assertion).

use chrono::{Datelike, Duration, Utc};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SerialNumber, date_time_ymd,
};

pub const SIGNER_NAME: &str = "RapidRAW local signer";
const ORGANIZATION: &str = "RapidRAW (local, unverified)";
const VALIDITY_YEARS: i32 = 10;
/// id-kp-c2pa-claim-signing (1.3.6.1.4.1.62558.2.1)
const C2PA_CLAIM_SIGNING_EKU: &[u64] = &[1, 3, 6, 1, 4, 1, 62558, 2, 1];

/// PEM material for signing. `chain_pem` holds the end-entity certificate
/// followed by the CA certificate; `key_pem` is the end-entity PKCS#8 key.
#[derive(Clone)]
pub struct SignerMaterial {
    pub name: String,
    pub chain_pem: String,
    pub key_pem: String,
}

impl std::fmt::Debug for SignerMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignerMaterial")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn random_serial() -> Result<SerialNumber, String> {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| "Could not generate a certificate serial number".to_string())?;
    bytes[0] &= 0x7f; // keep it positive
    Ok(SerialNumber::from_slice(&bytes))
}

fn dn(common_name: &str) -> DistinguishedName {
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, common_name);
    dn.push(DnType::OrganizationName, ORGANIZATION);
    dn
}

/// Generates a fresh CA + end-entity chain with the fixed product subject. The CA
/// key is discarded after issuing the end-entity certificate.
pub fn generate() -> Result<SignerMaterial, String> {
    let name = SIGNER_NAME;
    let err = |e: rcgen::Error| format!("Could not create the signing certificate: {e}");
    let start = Utc::now() - Duration::days(1);
    let not_before = date_time_ymd(start.year(), start.month() as u8, start.day() as u8);
    let not_after = date_time_ymd(
        start.year() + VALIDITY_YEARS,
        start.month() as u8,
        start.day().min(28) as u8,
    );

    let ca_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(err)?;
    let mut ca = CertificateParams::default();
    ca.distinguished_name = dn(&format!("{name} CA"));
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    ca.not_before = not_before;
    ca.not_after = not_after;
    ca.serial_number = Some(random_serial()?);
    let ca_cert = ca.self_signed(&ca_key).map_err(err)?;

    let ee_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(err)?;
    let mut ee = CertificateParams::default();
    ee.distinguished_name = dn(name);
    ee.is_ca = IsCa::ExplicitNoCa;
    ee.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    ee.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::EmailProtection,
        ExtendedKeyUsagePurpose::Other(C2PA_CLAIM_SIGNING_EKU.to_vec()),
    ];
    ee.use_authority_key_identifier_extension = true;
    ee.not_before = not_before;
    ee.not_after = not_after;
    ee.serial_number = Some(random_serial()?);
    let issuer = Issuer::new(ca, ca_key);
    let ee_cert = ee.signed_by(&ee_key, &issuer).map_err(err)?;

    Ok(SignerMaterial {
        name: name.to_string(),
        chain_pem: format!("{}{}", ee_cert.pem(), ca_cert.pem()),
        key_pem: ee_key.serialize_pem(),
    })
}

/// Result of looking up the stored private key in the credential store.
pub enum StoredKey {
    Found(String),
    /// No key stored yet (the credential store reported "no entry").
    Missing,
    /// The store failed for another reason (access denied, locked...).
    Unavailable(String),
}

/// What to do with the local signing identity.
#[derive(Debug, PartialEq, Eq)]
pub enum IdentityPlan {
    /// Use the stored chain with this key.
    Reuse(String),
    /// Create a new chain and key (replacing any stored ones).
    Create,
}

/// Decides whether to reuse or create the identity. Only a missing key (or a
/// missing / outdated chain) leads to a new identity; a credential-store error
/// is reported and must not overwrite the existing key.
pub fn plan_identity(chain_matches: bool, key: StoredKey) -> Result<IdentityPlan, String> {
    match key {
        StoredKey::Unavailable(e) => Err(format!(
            "Could not read the Content Credentials signing key from the credential store \
             ({e}). Unlock it or allow access, then export again."
        )),
        StoredKey::Found(key_pem) if chain_matches => Ok(IdentityPlan::Reuse(key_pem)),
        StoredKey::Found(_) | StoredKey::Missing => Ok(IdentityPlan::Create),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_key_creates_an_identity() {
        let found = || StoredKey::Found("pem".to_string());
        assert_eq!(
            plan_identity(true, found()),
            Ok(IdentityPlan::Reuse("pem".to_string()))
        );
        assert_eq!(plan_identity(false, found()), Ok(IdentityPlan::Create));
        assert_eq!(
            plan_identity(true, StoredKey::Missing),
            Ok(IdentityPlan::Create)
        );
        assert!(plan_identity(true, StoredKey::Unavailable("denied".into())).is_err());
        assert!(plan_identity(false, StoredKey::Unavailable("locked".into())).is_err());
    }

    #[test]
    fn generates_two_certificate_chain() {
        let m = generate().unwrap();
        assert_eq!(m.name, SIGNER_NAME);
        assert_eq!(m.chain_pem.matches("BEGIN CERTIFICATE").count(), 2);
        assert!(m.key_pem.contains("PRIVATE KEY"));
    }
}
