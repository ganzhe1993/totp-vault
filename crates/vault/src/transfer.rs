//! Plaintext account transfer `TVT1` for this app's own QR format.
//!
//! `totpvault-transfer://v1?data=<base64url(json)>`. One QR carries up to
//! [`MAX_ACCOUNTS_PER_QR`] complete [`PlainRecord`]s, including `period` and
//! `algorithm`. The payload is base64url-encoded JSON only — **not encrypted** — so another
//! installation can scan a QR and import it without any key or second step.

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::v2::PlainRecord;

/// URI prefix. The version lives in the prefix so an older app fails before decoding.
pub const PREFIX: &str = "totpvault-transfer://v1?data=";
/// Hard limit from the product decision: at most eight accounts in one symbol.
pub const MAX_ACCOUNTS_PER_QR: usize = 8;
/// Keep the symbol scannable by a phone camera. Splitting below 8 is allowed, but
/// eight ordinary records (name, issuer, secret) must fit one symbol.
pub const MAX_URI_LEN: usize = 2_000;
/// Payload version stored inside the JSON as well, so a copied `data=` value is checked.
pub const VERSION: u32 = 1;

fn b64() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
}

/// One QR worth of accounts. `batch` and `total` are 1-based and only describe the
/// slideshow; every batch is independently importable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub v: u32,
    pub batch: usize,
    pub total: usize,
    pub accounts: Vec<PlainRecord>,
}

#[derive(Serialize, Deserialize)]
struct WireAccount {
    n: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    i: String,
    s: String,
    d: u32,
    p: i64,
    a: String,
}

impl From<&PlainRecord> for WireAccount {
    fn from(r: &PlainRecord) -> Self {
        Self {
            n: r.name.clone(),
            i: r.issuer.clone(),
            s: r.secret.clone(),
            d: r.digits,
            p: r.period,
            a: r.algorithm.clone(),
        }
    }
}

impl From<WireAccount> for PlainRecord {
    fn from(a: WireAccount) -> Self {
        Self {
            name: a.n,
            issuer: a.i,
            secret: a.s,
            digits: a.d,
            period: a.p,
            algorithm: a.a,
        }
    }
}

/// What a full export produced. `skipped_invalid` counts accounts that are not a valid
/// TOTP record, so the UI never silently drops one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    pub batches: Vec<String>,
    pub exported: usize,
    pub skipped_invalid: usize,
}

/// True when `text` claims to be this app's transfer format, even if malformed. The
/// add-account scanner uses this to show the transfer-specific error instead of the
/// generic "not a TOTP code".
pub fn looks_like(text: &str) -> bool {
    text.trim_start().starts_with("totpvault-transfer://")
}

/// Build QR strings from complete records. Invalid records are skipped and counted;
/// when nothing valid remains this returns an error instead of an empty slideshow.
pub fn build(records: &[PlainRecord]) -> Result<Export, Error> {
    let mut valid: Vec<PlainRecord> = Vec::with_capacity(records.len());
    let mut skipped_invalid = 0usize;
    for record in records {
        if record.account().is_err() {
            skipped_invalid += 1;
            continue;
        }
        valid.push(record.clone());
    }
    if valid.is_empty() {
        return Err(Error::BadPayload);
    }

    // Greedy packing by both count and encoded length. A long name may split below
    // eight so the printed symbol stays readable.
    let mut groups: Vec<Vec<PlainRecord>> = Vec::new();
    let mut current: Vec<PlainRecord> = Vec::new();
    for record in valid {
        let mut trial = current.clone();
        trial.push(record.clone());
        let len = encode_uri(&Batch {
            v: VERSION,
            batch: 1,
            total: 1,
            accounts: trial.clone(),
        })?
        .len();
        if !current.is_empty() && (current.len() >= MAX_ACCOUNTS_PER_QR || len > MAX_URI_LEN) {
            groups.push(std::mem::take(&mut current));
        }
        current.push(record);
    }
    if !current.is_empty() {
        groups.push(current);
    }

    let total = groups.len();
    let mut batches = Vec::with_capacity(total);
    let mut exported = 0usize;
    for (index, accounts) in groups.into_iter().enumerate() {
        exported += accounts.len();
        let uri = encode_uri(&Batch {
            v: VERSION,
            batch: index + 1,
            total,
            accounts,
        })?;
        // A single record that alone exceeds the scannable limit fails the export
        // instead of producing a QR that `parse_uri` would reject.
        if uri.len() > MAX_URI_LEN {
            return Err(Error::TooBig);
        }
        batches.push(uri);
    }
    Ok(Export {
        batches,
        exported,
        skipped_invalid,
    })
}

fn encode_uri(batch: &Batch) -> Result<String, Error> {
    let json = serde_json::to_vec(batch).map_err(|_| Error::BadPayload)?;
    Ok(format!("{PREFIX}{}", b64().encode(json)))
}

/// Parse one QR string. Fails closed on a wrong scheme, bad base64, bad JSON, an
/// unsupported version, an out-of-range batch, more than eight accounts, or any
/// record that is not a valid TOTP account.
pub fn parse_uri(text: &str) -> Result<Batch, Error> {
    let text = text.trim();
    let data = text.strip_prefix(PREFIX).ok_or(Error::BadFormat)?;
    if data.len() > MAX_URI_LEN {
        return Err(Error::TooBig);
    }
    let bytes = b64().decode(data).map_err(|_| Error::BadFormat)?;
    let batch: Batch = serde_json::from_slice(&bytes).map_err(|_| Error::BadPayload)?;
    if batch.v != VERSION
        || batch.accounts.is_empty()
        || batch.accounts.len() > MAX_ACCOUNTS_PER_QR
        || batch.batch == 0
        || batch.total == 0
        || batch.batch > batch.total
    {
        return Err(Error::BadFormat);
    }
    for account in &batch.accounts {
        account.account()?;
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str, secret: &str, period: i64) -> PlainRecord {
        PlainRecord {
            name: name.into(),
            issuer: "Issuer".into(),
            secret: secret.into(),
            digits: 6,
            period,
            algorithm: "SHA1".into(),
        }
    }

    const SECRETS: [&str; 9] = [
        "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
        "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
        "MFRGGZDFMZTWQ2LKMFRGGZDFMZTWQ2LK",
        "KRSXG5CTMVRXEZLUKRSXG5CTMVRXEZLU",
        "ONSWG4TFOQYTEMZUGU3DOOBZONSWG4TF",
        "NB2HI4B2F4XWK6DBNVSXG4TFOQYTEMZU",
        "NBSWY3DPEB3W64TMMQXC2LTPN5XGQZLS",
        "N5XC2LTPN5XGQZLSNBSWY3DPEB3W64TM",
        "NZXW6ZTFOJUXGIDUNBSWY3DPEHPK3PXP",
    ];

    #[test]
    fn one_to_eight_accounts_round_trip_with_every_field() {
        for n in 1..=MAX_ACCOUNTS_PER_QR {
            let records: Vec<_> = SECRETS[..n]
                .iter()
                .enumerate()
                .map(|(i, secret)| {
                    record(
                        &format!("user{i}@example.com"),
                        secret,
                        if i == 1 { 60 } else { 30 },
                    )
                })
                .collect();
            let export = build(&records).unwrap();
            assert_eq!(export.batches.len(), 1, "{n} accounts fit one QR");
            assert_eq!(export.exported, n);
            let parsed = parse_uri(&export.batches[0]).unwrap();
            assert_eq!(parsed.accounts, records);
        }
    }

    #[test]
    fn nine_accounts_split_into_two_independent_batches() {
        let records: Vec<_> = SECRETS
            .iter()
            .enumerate()
            .map(|(i, secret)| record(&format!("user{i}@example.com"), secret, 30))
            .collect();
        let export = build(&records).unwrap();
        assert_eq!(export.batches.len(), 2);
        let first = parse_uri(&export.batches[0]).unwrap();
        let second = parse_uri(&export.batches[1]).unwrap();
        assert_eq!((first.batch, first.total), (1, 2));
        assert_eq!((second.batch, second.total), (2, 2));
        assert_eq!(first.accounts.len(), MAX_ACCOUNTS_PER_QR);
        assert_eq!(second.accounts.len(), 1);
    }

    #[test]
    fn invalid_records_are_counted_not_silently_dropped() {
        let mut bad = record("bad", SECRETS[0], 30);
        bad.secret = "not-base32!!!".into();
        let good = record("good", SECRETS[1], 30);
        let export = build(&[bad, good.clone()]).unwrap();
        assert_eq!(export.exported, 1);
        assert_eq!(export.skipped_invalid, 1);
        assert_eq!(parse_uri(&export.batches[0]).unwrap().accounts, vec![good]);
        assert!(build(&[]).is_err());
    }

    #[test]
    fn malformed_transfer_codes_fail_closed() {
        let records = [record("user", SECRETS[0], 30)];
        let uri = &build(&records).unwrap().batches[0];
        assert!(parse_uri(uri).is_ok());

        let mut wrong_scheme = uri.replacen("totpvault-transfer://", "otpauth://", 1);
        assert!(parse_uri(&wrong_scheme).is_err());
        wrong_scheme = uri.replacen("v1", "v2", 1);
        assert!(parse_uri(&wrong_scheme).is_err());

        let data = uri.strip_prefix(PREFIX).unwrap();
        let mut tampered = data.to_string();
        tampered.push('A');
        assert!(parse_uri(&format!("{PREFIX}{tampered}")).is_err());
        assert!(parse_uri(PREFIX).is_err());

        // A decoded batch with nine accounts is rejected even if the text is valid.
        let nine: Vec<_> = SECRETS
            .iter()
            .enumerate()
            .map(|(i, secret)| record(&format!("u{i}"), secret, 30))
            .collect();
        let json = serde_json::to_vec(&Batch {
            v: VERSION,
            batch: 1,
            total: 1,
            accounts: nine,
        })
        .unwrap();
        let oversized = format!("{PREFIX}{}", b64().encode(json));
        assert!(parse_uri(&oversized).is_err());
    }

    #[test]
    fn long_labels_split_before_the_qr_gets_too_dense() {
        let records: Vec<_> = (0..8)
            .map(|i| record(&format!("{}-{i}", "x".repeat(180)), SECRETS[i], 30))
            .collect();
        let export = build(&records).unwrap();
        assert!(export.batches.len() > 1);
        for uri in &export.batches {
            assert!(uri.len() <= MAX_URI_LEN, "{} > {MAX_URI_LEN}", uri.len());
            assert!(parse_uri(uri).is_ok());
        }
    }

    #[test]
    fn looks_like_only_claims_the_scheme() {
        assert!(looks_like("totpvault-transfer://v1?data=x"));
        assert!(looks_like("  totpvault-transfer://v1?data=x"));
        assert!(!looks_like("otpauth-migration://offline?data=x"));
        assert!(!looks_like(
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        ));
    }
}
