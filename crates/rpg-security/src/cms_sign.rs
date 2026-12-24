//! Pure-Rust RFC 5652 CMS / PKCS#7 & PAdES-B-B (`ETSI.CAdES.detached`) detached signer.

use crate::cert_util::{DigestKind, OID_SHA256, OID_SHA384};
use crate::error::SecurityError;
use crate::identity::{SigningIdentity, SigningKey};
use cms::builder::{SignedDataBuilder, SignerInfoBuilder, create_signing_time_attribute};
use cms::cert::CertificateChoices;
use cms::signed_data::{EncapsulatedContentInfo, SignerIdentifier};
use const_oid::ObjectIdentifier;
use der::asn1::{OctetString, SetOfVec};
use der::{Any, Decode, Encode, Sequence};
use rpg_model::SignatureSubFilter;
use sha2::{Digest, Sha256};
use spki::AlgorithmIdentifierOwned;
use x509_cert::Certificate;
use x509_cert::attr::{Attribute, AttributeValue};
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::serial_number::SerialNumber;

/// RFC 5035 `id-aa-signingCertificateV2` (`1.2.840.113549.1.9.16.2.47`).
pub(crate) const OID_SIGNING_CERTIFICATE_V2: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.47");

/// RFC 2634 `id-aa-signingCertificate` (`1.2.840.113549.1.9.16.2.12`).
pub(crate) const OID_SIGNING_CERTIFICATE_V1: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.2.12");

#[derive(Sequence)]
struct EssIssuerSerial {
    issuer: Vec<GeneralName>,
    serial_number: SerialNumber,
}

#[derive(Sequence)]
struct EssCertIdV2Sha256 {
    // `hashAlgorithm` is DEFAULT id-sha256 in RFC 5035 §4 and MUST be omitted in DER.
    cert_hash: OctetString,
    issuer_serial: Option<EssIssuerSerial>,
}

#[derive(Sequence)]
struct SigningCertificateV2 {
    certs: Vec<EssCertIdV2Sha256>,
}

/// Choose the hash algorithm matched to `identity`'s key curve / strength.
pub(crate) fn digest_kind_for_identity(identity: &SigningIdentity) -> DigestKind {
    match identity.key {
        SigningKey::Rsa(_) | SigningKey::P256(_) => DigestKind::Sha256,
        SigningKey::P384(_) => DigestKind::Sha384,
    }
}

/// Build a DER-encoded RFC 5652 detached `ContentInfo(SignedData)` over `byte_range_digest`.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn build_detached_cms_signature(
    identity: &SigningIdentity,
    byte_range_digest: &[u8],
    sub_filter: SignatureSubFilter,
) -> Result<Vec<u8>, SecurityError> {
    let digest_kind = digest_kind_for_identity(identity);
    let digest_oid = match digest_kind {
        DigestKind::Sha384 => OID_SHA384,
        _ => OID_SHA256,
    };
    let digest_alg = AlgorithmIdentifierOwned {
        oid: digest_oid,
        parameters: None,
    };

    let encap = EncapsulatedContentInfo {
        econtent_type: const_oid::db::rfc5911::ID_DATA,
        econtent: None,
    };

    let sid = SignerIdentifier::IssuerAndSerialNumber(cms::cert::IssuerAndSerialNumber {
        issuer: identity.leaf_cert.tbs_certificate.issuer.clone(),
        serial_number: identity.leaf_cert.tbs_certificate.serial_number.clone(),
    });

    let mut extra_signed_attrs = Vec::new();
    let signing_time_attr = create_signing_time_attribute()
        .map_err(|e| SecurityError::Crypto(format!("signingTime attribute build failed: {e}")))?;
    extra_signed_attrs.push(signing_time_attr);

    if sub_filter == SignatureSubFilter::EtsiCadesDetached {
        extra_signed_attrs.push(build_signing_certificate_v2_attr(&identity.leaf_cert)?);
    }

    let mut builder = SignedDataBuilder::new(&encap);
    builder
        .add_digest_algorithm(digest_alg.clone())
        .map_err(|e| SecurityError::Crypto(format!("add digest alg failed: {e}")))?;
    builder
        .add_certificate(CertificateChoices::Certificate(identity.leaf_cert.clone()))
        .map_err(|e| SecurityError::Crypto(format!("add leaf cert failed: {e}")))?;
    for cert in &identity.chain {
        builder
            .add_certificate(CertificateChoices::Certificate(cert.clone()))
            .map_err(|e| SecurityError::Crypto(format!("add chain cert failed: {e}")))?;
    }

    match &identity.key {
        SigningKey::Rsa(priv_key) => {
            let signer = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new((**priv_key).clone());
            let mut si = SignerInfoBuilder::new(
                &signer,
                sid,
                digest_alg,
                &encap,
                Some(byte_range_digest),
            )
            .map_err(|e| SecurityError::Crypto(format!("RSA SignerInfo init failed: {e}")))?;
            for attr in extra_signed_attrs {
                si.add_signed_attribute(attr)
                    .map_err(|e| SecurityError::Crypto(format!("add signed attr failed: {e}")))?;
            }
            builder
                .add_signer_info::<_, rsa::pkcs1v15::Signature>(si)
                .map_err(|e| SecurityError::Crypto(format!("RSA CMS sign failed: {e}")))?;
        }
        SigningKey::P256(secret) => {
            let signer = p256::ecdsa::SigningKey::from(secret);
            let mut si = SignerInfoBuilder::new(
                &signer,
                sid,
                digest_alg,
                &encap,
                Some(byte_range_digest),
            )
            .map_err(|e| SecurityError::Crypto(format!("P-256 SignerInfo init failed: {e}")))?;
            for attr in extra_signed_attrs {
                si.add_signed_attribute(attr)
                    .map_err(|e| SecurityError::Crypto(format!("add signed attr failed: {e}")))?;
            }
            builder
                .add_signer_info::<_, p256::ecdsa::DerSignature>(si)
                .map_err(|e| SecurityError::Crypto(format!("P-256 CMS sign failed: {e}")))?;
        }
        SigningKey::P384(secret) => {
            let signer = p384::ecdsa::SigningKey::from(secret);
            let mut si = SignerInfoBuilder::new(
                &signer,
                sid,
                digest_alg,
                &encap,
                Some(byte_range_digest),
            )
            .map_err(|e| SecurityError::Crypto(format!("P-384 SignerInfo init failed: {e}")))?;
            for attr in extra_signed_attrs {
                si.add_signed_attribute(attr)
                    .map_err(|e| SecurityError::Crypto(format!("add signed attr failed: {e}")))?;
            }
            builder
                .add_signer_info::<_, p384::ecdsa::DerSignature>(si)
                .map_err(|e| SecurityError::Crypto(format!("P-384 CMS sign failed: {e}")))?;
        }
    }

    let content_info = builder
        .build()
        .map_err(|e| SecurityError::Crypto(format!("CMS SignedData build failed: {e}")))?;
    content_info
        .to_der()
        .map_err(|e| SecurityError::Crypto(format!("CMS ContentInfo DER encode failed: {e}")))
}

fn build_signing_certificate_v2_attr(leaf: &Certificate) -> Result<Attribute, SecurityError> {
    let cert_der = leaf
        .to_der()
        .map_err(|e| SecurityError::Certificate(format!("leaf DER encode failed: {e}")))?;
    let digest = Sha256::digest(&cert_der);
    let cert_hash = OctetString::new(digest.as_slice())
        .map_err(|e| SecurityError::Crypto(format!("ESSCertIDv2 hash wrap failed: {e}")))?;

    let issuer_serial = EssIssuerSerial {
        issuer: vec![GeneralName::DirectoryName(
            leaf.tbs_certificate.issuer.clone(),
        )],
        serial_number: leaf.tbs_certificate.serial_number.clone(),
    };
    let scv2 = SigningCertificateV2 {
        certs: vec![EssCertIdV2Sha256 {
            cert_hash,
            issuer_serial: Some(issuer_serial),
        }],
    };
    let scv2_der = scv2
        .to_der()
        .map_err(|e| SecurityError::Crypto(format!("SigningCertificateV2 DER failed: {e}")))?;
    let val = AttributeValue::from(
        Any::from_der(&scv2_der)
            .map_err(|e| SecurityError::Crypto(format!("SigningCertificateV2 Any failed: {e}")))?,
    );
    let mut values = SetOfVec::new();
    values
        .insert(val)
        .map_err(|e| SecurityError::Crypto(format!("SigningCertificateV2 set failed: {e}")))?;
    Ok(Attribute {
        oid: OID_SIGNING_CERTIFICATE_V2,
        values,
    })
}
