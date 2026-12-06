//! Google Authenticator batch migration QR (`otpauth-migration://offline?data=...`).
//!
//! Unlike a single `otpauth://totp/...` link, the payload is a base64-encoded protobuf
//! holding **raw** secret bytes for a whole account list. The wire format is decoded by
//! hand so this crate stays dependency-light and, more importantly, so malformed input
//! fails closed: unknown wire types, truncation, oversized varints and bad strings are
//! errors, while individual accounts that cannot be represented (HOTP, MD5, bad secret)
//! are counted as skipped rather than silently dropped.
//!
//! Schema (Aegis / upstream reverse engineering):
//! ```text
//! message MigrationPayload {
//!   repeated OtpParameters otp_parameters = 1;
//!   int32 version = 2; int32 batch_size = 3; int32 batch_index = 4; int32 batch_id = 5;
//! }
//! message OtpParameters {
//!   bytes secret = 1; string name = 2; string issuer = 3;
//!   Algorithm algorithm = 4; DigitCount digits = 5; OtpType type = 6; int64 counter = 7;
//! }
//! Algorithm: 0 unspecified, 1 SHA1, 2 SHA256, 3 SHA512, 4 MD5.
//! DigitCount: 0 unspecified, 1 six, 2 eight.  OtpType: 1 HOTP, 2 TOTP.
//! ```

use data_encoding::{BASE32_NOPAD, BASE64, BASE64URL, BASE64URL_NOPAD};

use super::{Account, Error, ferr, normalize, percent_decode};

/// Upper bound on the whole URI. `qrimg` already caps decoded QR text at 8 KiB; keep
/// the same ceiling here so a pasted link cannot grow the work done per import.
const MAX_URI_LEN: usize = 8192;
/// A decoded protobuf larger than this is not a plausible account export.
const MAX_PAYLOAD: usize = 64 * 1024;
/// Cap on accounts in one QR, so a hostile payload cannot fill the vault.
const MAX_ACCOUNTS: usize = 256;
/// Raw secret bytes cap; `normalize` further bounds the base32 text.
const MAX_SECRET: usize = 256;
const MAX_STRING: usize = 512;

/// What one migration QR yielded. Counts are explicit so the UI can tell the user
/// exactly what was left behind instead of quietly importing only part of the export.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrationImport {
    /// Usable TOTP accounts, deduplicated by secret within this QR.
    pub accounts: Vec<Account>,
    pub skipped_hotp: usize,
    /// MD5 or out-of-range enum values this app cannot generate.
    pub skipped_unsupported: usize,
    /// Bad/empty secret or name, or a malformed submessage.
    pub skipped_invalid: usize,
    /// Same secret appeared again in the same QR.
    pub skipped_duplicate: usize,
    /// 1-based index and total reported by the QR (both 0 when absent).
    pub batch_index: usize,
    pub batch_size: usize,
}

impl MigrationImport {
    /// Everything in this QR that was not imported, for one-line UI summaries.
    pub fn skipped(&self) -> usize {
        self.skipped_hotp + self.skipped_unsupported + self.skipped_invalid + self.skipped_duplicate
    }
}

/// One QR of an outbound Google transfer. `index` is 0-based, matching Google's own
/// `batch_index` field; `accounts` is how many records this QR carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationBatch {
    pub uri: String,
    pub index: usize,
    pub accounts: usize,
}

/// What a full export produced. Counts are explicit because the Google format cannot
/// represent every account this app can store (notably a period other than 30 seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationExport {
    pub batches: Vec<MigrationBatch>,
    pub exported: usize,
    /// Period != 30: the protobuf has no period field and every importer assumes 30 s.
    pub skipped_period: usize,
    /// Invalid secret, or an issuer-less name containing ':' that would be re-split.
    pub skipped_invalid: usize,
}

impl MigrationExport {
    pub fn skipped(&self) -> usize {
        self.skipped_period + self.skipped_invalid
    }
}

/// Keep each QR comfortably scannable. `qrimg` decodes up to 8 KiB, but a dense QR with
/// thousands of modules is not reliably scanned by a phone camera; Google splits its own
/// exports long before that limit.
const MAX_EXPORT_URI_LEN: usize = 1000;
const MAX_EXPORT_ACCOUNTS_PER_QR: usize = 10;

/// Build Google Authenticator-compatible `otpauth-migration://` URIs from local accounts.
///
/// The format has no period field and no way to distinguish an issuer from a colon in a
/// bare name, so accounts in either shape are **skipped and counted**, never silently
/// rewritten. `batch_id` comes from the caller (this crate stays clock-free).
pub fn build_migration_export(
    accounts: &[Account],
    batch_id: i32,
) -> Result<MigrationExport, Error> {
    let mut otps: Vec<Vec<u8>> = Vec::with_capacity(accounts.len());
    let mut out = MigrationExport {
        batches: Vec::new(),
        exported: 0,
        skipped_period: 0,
        skipped_invalid: 0,
    };
    for a in accounts {
        if a.period != 30 {
            out.skipped_period += 1;
            continue;
        }
        // Without an issuer field, our own reader treats "a:b" as issuer=a, name=b.
        // Refuse to emit a code that would come back changed on a self-scan.
        if a.issuer.is_empty() && a.name.contains(':') {
            out.skipped_invalid += 1;
            continue;
        }
        match encode_otp(a) {
            Ok(o) => otps.push(o),
            Err(_) => out.skipped_invalid += 1,
        }
    }
    if otps.is_empty() {
        return Err(ferr(
            "no accounts can be exported as a Google transfer code",
        ));
    }

    // Greedy packing, measured on the real URI (not an estimate), with margin for the
    // batch_size/index fields that are only known once all batches are formed.
    let mut groups: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut current: Vec<Vec<u8>> = Vec::new();
    for otp in otps {
        let mut trial = current.clone();
        trial.push(otp.clone());
        let len = migration_uri(&trial, batch_id, 0, 1).len();
        if !current.is_empty()
            && (len > MAX_EXPORT_URI_LEN - 32 || current.len() >= MAX_EXPORT_ACCOUNTS_PER_QR)
        {
            groups.push(std::mem::take(&mut current));
        }
        current.push(otp);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    let batch_size = groups.len();
    out.exported = accounts.len() - out.skipped();
    for (index, group) in groups.into_iter().enumerate() {
        out.batches.push(MigrationBatch {
            uri: migration_uri(&group, batch_id, index, batch_size),
            index,
            accounts: group.len(),
        });
    }
    Ok(out)
}

fn encode_otp(a: &Account) -> Result<Vec<u8>, Error> {
    let secret = BASE32_NOPAD
        .decode(a.secret.as_bytes())
        .map_err(|_| ferr("invalid secret in export"))?;
    if secret.is_empty() || secret.len() > MAX_SECRET {
        return Err(ferr("invalid secret in export"));
    }
    // Google stores "issuer:name" in `name` and repeats the issuer in field 3.
    let name = if a.issuer.is_empty() {
        a.name.clone()
    } else {
        format!("{}:{}", a.issuer, a.name)
    };
    if name.len() > MAX_STRING || a.issuer.len() > MAX_STRING {
        return Err(ferr("account label too long in export"));
    }
    let algorithm = match a.algorithm.as_str() {
        "SHA1" => 1,
        "SHA256" => 2,
        "SHA512" => 3,
        _ => return Err(ferr("unsupported algorithm in export")),
    };
    let digits = match a.digits {
        6 => 1,
        8 => 2,
        _ => return Err(ferr("unsupported digit count in export")),
    };
    let mut b = Vec::with_capacity(name.len() + secret.len() + 24);
    put_bytes(&mut b, 1, &secret);
    put_bytes(&mut b, 2, name.as_bytes());
    if !a.issuer.is_empty() {
        put_bytes(&mut b, 3, a.issuer.as_bytes());
    }
    // The current Google Authenticator always writes algorithm, digits and type
    // explicitly, even at their default values. Proto3 would omit them here, leaving
    // algorithm = 0 (UNSPECIFIED), which real installations refuse to import — a QR
    // built from the documented gist sample is rejected as unrecognizable. Emit the
    // same three varints Google emits so a scan imports without complaint.
    put_varint(&mut b, 4 << 3);
    put_varint(&mut b, algorithm);
    put_varint(&mut b, 5 << 3);
    put_varint(&mut b, digits);
    put_varint(&mut b, 6 << 3);
    put_varint(&mut b, 2); // OTP_TYPE_TOTP
    Ok(b)
}

fn migration_uri(otps: &[Vec<u8>], batch_id: i32, index: usize, size: usize) -> String {
    let mut payload = Vec::new();
    for o in otps {
        put_bytes(&mut payload, 1, o);
    }
    put_varint(&mut payload, 2 << 3);
    put_varint(&mut payload, 1); // version
    put_varint(&mut payload, 3 << 3);
    put_varint(&mut payload, size as u64);
    put_varint(&mut payload, 4 << 3);
    put_varint(&mut payload, index as u64);
    put_varint(&mut payload, 5 << 3);
    put_varint(&mut payload, batch_id.max(0) as u64);
    // Google percent-encodes base64's '+' '/' '='; our reader accepts either spelling.
    let encoded = BASE64
        .encode(&payload)
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D");
    format!("otpauth-migration://offline?data={encoded}")
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    put_varint(out, ((field as u64) << 3) | 2);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// Decode an `otpauth-migration://offline?data=<base64>` URI into TOTP accounts.
pub fn parse_migration_uri(raw: &str) -> Result<MigrationImport, Error> {
    if raw.len() > MAX_URI_LEN {
        return Err(ferr("migration URI is too long"));
    }
    let raw = raw.trim();
    let rest = raw
        .strip_prefix("otpauth-migration://offline?")
        .ok_or_else(|| ferr("expected otpauth-migration://offline?data=... URI"))?;
    if rest.contains('#') || rest.contains(';') {
        return Err(ferr("invalid migration URI"));
    }
    let mut pairs = rest.split('&');
    let Some(pair) = pairs.next() else {
        return Err(ferr("migration URI has no data"));
    };
    if pairs.next().is_some() {
        // A batch is one QR with one data parameter; a second one is ambiguous.
        return Err(ferr("migration URI has extra parameters"));
    }
    let (key, value) = pair
        .split_once('=')
        .ok_or_else(|| ferr("invalid migration data"))?;
    if key != "data" {
        return Err(ferr("unsupported migration parameter"));
    }
    // Google percent-encodes '+', '/' and '='. Keep a literal '+' as '+': it is base64
    // alphabet here, not a space. Both standard and URL-safe alphabet are accepted.
    let encoded = percent_decode(value, false).map_err(|_| ferr("invalid migration data"))?;
    let bytes = decode_base64(&encoded)?;
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD {
        return Err(ferr("migration payload size is out of range"));
    }
    parse_payload(&bytes)
}

fn decode_base64(encoded: &[u8]) -> Result<Vec<u8>, Error> {
    for codec in [&BASE64, &BASE64URL, &BASE64URL_NOPAD] {
        if let Ok(out) = codec.decode(encoded) {
            return Ok(out);
        }
    }
    Err(ferr("invalid base64 in migration data"))
}

/// Minimal protobuf wire reader. `i32`/`int64` fields only need a varint; strings and
/// bytes are length-delimited. Group wire types (3/4) are obsolete and rejected.
struct Wire<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Wire<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut value = 0u64;
        for i in 0..10 {
            let b = *self
                .buf
                .get(self.pos)
                .ok_or_else(|| ferr("truncated protobuf"))?;
            self.pos += 1;
            if i == 9 && b > 1 {
                return Err(ferr("protobuf varint overflow"));
            }
            value |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(ferr("protobuf varint overflow"))
    }

    fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let len = self.varint()?;
        let end = self
            .pos
            .checked_add(len as usize)
            .ok_or_else(|| ferr("protobuf length overflow"))?;
        if len as usize > MAX_STRING || end > self.buf.len() {
            return Err(ferr("truncated protobuf"));
        }
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn skip(&mut self, wire: u8) -> Result<(), Error> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => {
                if self.buf.len().saturating_sub(self.pos) < 8 {
                    return Err(ferr("truncated protobuf"));
                }
                self.pos += 8;
            }
            2 => {
                self.bytes()?;
            }
            5 => {
                if self.buf.len().saturating_sub(self.pos) < 4 {
                    return Err(ferr("truncated protobuf"));
                }
                self.pos += 4;
            }
            _ => return Err(ferr("unsupported protobuf wire type")),
        }
        Ok(())
    }

    fn tag(&mut self) -> Result<(u32, u8), Error> {
        let tag = self.varint()?;
        let field = (tag >> 3) as u32;
        let wire = (tag & 7) as u8;
        if field == 0 || wire == 3 || wire == 4 || wire > 5 {
            return Err(ferr("invalid protobuf field"));
        }
        Ok((field, wire))
    }
}

fn parse_payload(bytes: &[u8]) -> Result<MigrationImport, Error> {
    let mut r = Wire::new(bytes);
    let mut out = MigrationImport::default();
    let mut seen = std::collections::HashSet::new();
    while !r.done() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => {
                let sub = r.bytes()?;
                if out.accounts.len() + out.skipped() >= MAX_ACCOUNTS {
                    return Err(ferr("migration payload has too many accounts"));
                }
                match parse_otp(sub)? {
                    Otp::Account(a) => {
                        if !seen.insert(a.secret.clone()) {
                            out.skipped_duplicate += 1;
                        } else {
                            out.accounts.push(a);
                        }
                    }
                    Otp::Hotp => out.skipped_hotp += 1,
                    Otp::Unsupported => out.skipped_unsupported += 1,
                    Otp::Invalid => out.skipped_invalid += 1,
                }
            }
            (2..=5, 0) => {
                let v = r.varint()? as usize;
                match field {
                    3 => out.batch_size = v,
                    4 => out.batch_index = v,
                    _ => {}
                }
            }
            // Unknown fields are skipped, never guessed at (protobuf forward compatibility).
            (_, w) => r.skip(w)?,
        }
    }
    if out.accounts.is_empty() {
        return Err(ferr("migration payload has no usable TOTP accounts"));
    }
    Ok(out)
}

enum Otp {
    Account(Account),
    Hotp,
    Unsupported,
    Invalid,
}

fn parse_otp(bytes: &[u8]) -> Result<Otp, Error> {
    let mut r = Wire::new(bytes);
    let mut secret: Option<Vec<u8>> = None;
    let mut name = String::new();
    let mut issuer = String::new();
    let mut algorithm = 0u64;
    let mut digits = 0u64;
    let mut otp_type = 0u64;
    while !r.done() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => secret = Some(r.bytes()?.to_vec()),
            (2, 2) => {
                name = String::from_utf8(r.bytes()?.to_vec())
                    .map_err(|_| ferr("invalid account name"))?
            }
            (3, 2) => {
                issuer =
                    String::from_utf8(r.bytes()?.to_vec()).map_err(|_| ferr("invalid issuer"))?
            }
            (4..=7, 0) => {
                let v = r.varint()?;
                match field {
                    4 => algorithm = v,
                    5 => digits = v,
                    6 => otp_type = v,
                    _ => {} // counter is meaningless for TOTP
                }
            }
            (_, w) => r.skip(w)?,
        }
    }
    // Type 0 (unspecified) is not emitted by Google's TOTP export; refuse to guess.
    if otp_type == 1 {
        return Ok(Otp::Hotp);
    }
    if otp_type != 2 {
        return Ok(Otp::Unsupported);
    }
    let algorithm = match algorithm {
        0 | 1 => "SHA1",
        2 => "SHA256",
        3 => "SHA512",
        4 => return Ok(Otp::Unsupported), // MD5 cannot be generated by this app
        _ => return Ok(Otp::Unsupported),
    };
    let digits = match digits {
        0 | 1 => 6,
        2 => 8,
        _ => return Ok(Otp::Unsupported),
    };
    let Some(secret) = secret else {
        return Ok(Otp::Invalid);
    };
    if secret.is_empty() || secret.len() > MAX_SECRET {
        return Ok(Otp::Invalid);
    }
    let (name, issuer) = split_issuer(&name, &issuer);
    if name.is_empty() || name.len() > MAX_STRING || issuer.len() > MAX_STRING {
        return Ok(Otp::Invalid);
    }
    let account = Account {
        name,
        issuer,
        secret: BASE32_NOPAD.encode(&secret),
        digits,
        period: 30,
        algorithm: algorithm.to_string(),
    };
    match normalize(account) {
        Ok(a) => Ok(Otp::Account(a)),
        Err(_) => Ok(Otp::Invalid),
    }
}

/// Google puts `Issuer:account` in `name` and often repeats the issuer in its own field.
/// Split once so the imported record matches one created from a single `otpauth` URI.
fn split_issuer(name: &str, issuer: &str) -> (String, String) {
    let name = name.trim();
    let issuer = issuer.trim();
    if issuer.is_empty() {
        if let Some((prefix, rest)) = name.split_once(':')
            && !prefix.is_empty()
            && !rest.is_empty()
        {
            return (rest.trim().to_string(), prefix.trim().to_string());
        }
        (name.to_string(), String::new())
    } else if let Some(rest) = name.strip_prefix(&format!("{}:", issuer)) {
        (rest.trim().to_string(), issuer.to_string())
    } else {
        (name.to_string(), issuer.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut n: u64, out: &mut Vec<u8>) {
        while n >= 0x80 {
            out.push((n as u8) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }

    fn field_varint(field: u32, v: u64, out: &mut Vec<u8>) {
        varint((field as u64) << 3, out);
        varint(v, out);
    }

    fn field_bytes(field: u32, b: &[u8], out: &mut Vec<u8>) {
        varint(((field as u64) << 3) | 2, out);
        varint(b.len() as u64, out);
        out.extend_from_slice(b);
    }

    fn otp(secret: &[u8], name: &str, issuer: &str, algo: u64, digits: u64, typ: u64) -> Vec<u8> {
        let mut b = Vec::new();
        field_bytes(1, secret, &mut b);
        field_bytes(2, name.as_bytes(), &mut b);
        field_bytes(3, issuer.as_bytes(), &mut b);
        field_varint(4, algo, &mut b);
        field_varint(5, digits, &mut b);
        field_varint(6, typ, &mut b);
        b
    }

    fn payload(otps: &[Vec<u8>], batch_index: u64, batch_size: u64) -> Vec<u8> {
        let mut b = Vec::new();
        for o in otps {
            field_bytes(1, o, &mut b);
        }
        field_varint(2, 1, &mut b);
        field_varint(3, batch_size, &mut b);
        field_varint(4, batch_index, &mut b);
        field_varint(5, 42, &mut b);
        b
    }

    fn uri(pb: &[u8]) -> String {
        format!("otpauth-migration://offline?data={}", BASE64.encode(pb))
    }

    const GIST: &str = "otpauth-migration://offline?data=CjEKCkhlbGxvId6tvu8SGEV4YW1wbGU6YWxpY2VAZ29vZ2xlLmNvbRoHRXhhbXBsZTAC";

    #[test]
    fn decodes_published_google_sample() {
        let got = parse_migration_uri(GIST).unwrap();
        assert_eq!(got.accounts.len(), 1, "{got:?}");
        let a = &got.accounts[0];
        assert_eq!(a.name, "alice@google.com");
        assert_eq!(a.issuer, "Example");
        assert_eq!(a.secret, BASE32_NOPAD.encode(b"Hello!\xde\xad\xbe\xef"));
        assert_eq!((a.digits, a.period, a.algorithm.as_str()), (6, 30, "SHA1"));
        assert_eq!(got.skipped(), 0);
    }

    #[test]
    fn maps_algorithms_and_digits_and_counts_skips() {
        let s1 = b"11111111111111111111";
        let s2 = b"22222222222222222222";
        let pb = payload(
            &[
                otp(s1, "A:one", "A", 2, 2, 2), // SHA256 / 8
                otp(s2, "B:two", "B", 3, 1, 2), // SHA512 / 6
                otp(s1, "hotp", "", 1, 1, 1),   // HOTP
                otp(s1, "md5", "", 4, 1, 2),    // MD5
                otp(s1, "dup", "A", 1, 1, 2),   // same secret as #1
                otp(b"", "empty", "", 1, 1, 2), // empty secret
            ],
            1,
            3,
        );
        let got = parse_migration_uri(&uri(&pb)).unwrap();
        assert_eq!(got.accounts.len(), 2, "{got:?}");
        assert_eq!(got.accounts[0].algorithm, "SHA256");
        assert_eq!(got.accounts[0].digits, 8);
        assert_eq!(got.accounts[0].name, "one");
        assert_eq!(got.accounts[0].issuer, "A");
        assert_eq!(got.accounts[1].algorithm, "SHA512");
        assert_eq!(got.accounts[1].digits, 6);
        assert_eq!(got.batch_index, 1);
        assert_eq!(got.batch_size, 3);
        assert_eq!(got.skipped_hotp, 1);
        assert_eq!(got.skipped_unsupported, 1);
        assert_eq!(got.skipped_duplicate, 1);
        assert_eq!(got.skipped_invalid, 1);
    }

    #[test]
    fn accepts_percent_encoded_standard_base64() {
        // Standard base64 with '+' and '/' and '=' — exactly what Google percent-encodes.
        let a = otp(b"12345678901234567890", "X:test", "X", 1, 1, 2);
        let pb = payload(&[a], 0, 0);
        let plain = BASE64.encode(&pb);
        assert!(plain.contains('+') || plain.contains('/') || plain.contains('='));
        let escaped = plain
            .replace('+', "%2B")
            .replace('/', "%2F")
            .replace('=', "%3D");
        let got =
            parse_migration_uri(&format!("otpauth-migration://offline?data={escaped}")).unwrap();
        assert_eq!(got.accounts.len(), 1);
        assert_eq!(got.accounts[0].name, "test");
    }

    #[test]
    fn rejects_broken_structure() {
        let good = url_from_otps(&[otp(b"12345678901234567890", "x", "", 1, 1, 2)]);
        let no_data = "otpauth-migration://offline?foo=bar";
        let extra = format!("{good}&x=1");
        let bad_scheme = good.replace("otpauth-migration", "otpauth");
        for raw in [
            no_data.to_string(),
            extra,
            bad_scheme,
            "otpauth-migration://offline?data=%%%".into(),
        ] {
            assert!(parse_migration_uri(&raw).is_err(), "accepted {raw}");
        }
        // Truncated varint and group wire type are hard errors, never partial imports.
        assert!(parse_migration_uri(&uri(&[0x80])).is_err());
        assert!(parse_migration_uri(&uri(&[0x0b])).is_err());
        assert!(parse_migration_uri(&uri(&[])).is_err());
        assert!(
            parse_migration_uri(&format!(
                "otpauth-migration://offline?data={}",
                "A".repeat(9000)
            ))
            .is_err()
        );
    }

    fn url_from_otps(otps: &[Vec<u8>]) -> String {
        uri(&payload(otps, 0, 0))
    }

    /// The three required directions: we scan Google (real samples below), Google scans
    /// us, and we scan ourselves (full round trip).
    #[test]
    fn decodes_the_documented_gist_sample_without_explicit_defaults() {
        // Older Google exports omitted algorithm/digits at their defaults. The reader
        // must keep accepting those even though the writer no longer emits that shape.
        let got = parse_migration_uri(GIST).unwrap();
        assert_eq!(got.accounts.len(), 1, "{got:?}");
        assert_eq!(got.accounts[0].algorithm, "SHA1");
        assert_eq!(got.accounts[0].digits, 6);
    }

    /// Byte-identical to what a current Google Authenticator emits. Taken from a real
    /// GA export (two SHA1/6-digit TOTP accounts, one with an empty issuer). Google
    /// writes algorithm, digits and type explicitly; omitting the first two made real
    /// installations reject our QR as unrecognizable.
    #[test]
    fn export_matches_current_google_authenticator_bytes() {
        let accounts = [
            Account {
                name: "totp@authenticationtest.com".into(),
                issuer: String::new(),
                secret: BASE32_NOPAD
                    .encode(&[0x47, 0xbb, 0x5a, 0x7d, 0x5d, 0xcc, 0x17, 0xfb, 0x07, 0x84]),
                digits: 6,
                period: 30,
                algorithm: "SHA1".into(),
            },
            Account {
                name: "test-account".into(),
                issuer: String::new(),
                secret: BASE32_NOPAD.encode(&[
                    0xe3, 0xad, 0x65, 0x1f, 0x88, 0x2b, 0x81, 0x1c, 0x80, 0x23, 0xfa, 0xbd, 0x18,
                    0x6d, 0x2f, 0x28, 0x4a, 0xb3, 0x8b, 0xa8,
                ]),
                digits: 6,
                period: 30,
                algorithm: "SHA1".into(),
            },
        ];
        // Each account's otp_parameters submessage, byte for byte, from the real export.
        let ga_bytes: [&[u8]; 2] = [
            &[
                0x0a, 0x0a, 0x47, 0xbb, 0x5a, 0x7d, 0x5d, 0xcc, 0x17, 0xfb, 0x07, 0x84, 0x12, 0x1b,
                b't', b'o', b't', b'p', b'@', b'a', b'u', b't', b'h', b'e', b'n', b't', b'i', b'c',
                b'a', b't', b'i', b'o', b'n', b't', b'e', b's', b't', b'.', b'c', b'o', b'm', 0x20,
                0x01, 0x28, 0x01, 0x30, 0x02,
            ],
            &[
                0x0a, 0x14, 0xe3, 0xad, 0x65, 0x1f, 0x88, 0x2b, 0x81, 0x1c, 0x80, 0x23, 0xfa, 0xbd,
                0x18, 0x6d, 0x2f, 0x28, 0x4a, 0xb3, 0x8b, 0xa8, 0x12, 0x0c, b't', b'e', b's', b't',
                b'-', b'a', b'c', b'c', b'o', b'u', b'n', b't', 0x20, 0x01, 0x28, 0x01, 0x30, 0x02,
            ],
        ];
        for (account, expected) in accounts.iter().zip(ga_bytes) {
            assert_eq!(encode_otp(account).unwrap(), expected);
        }
        // And the full export still parses back through our own reader.
        let export = build_migration_export(&accounts, 1).unwrap();
        let back = parse_migration_uri(&export.batches[0].uri).unwrap();
        assert_eq!(back.accounts, accounts);
    }

    #[test]
    fn export_round_trips_through_our_own_reader() {
        let accounts: Vec<Account> = ["SHA1", "SHA256", "SHA512"]
            .into_iter()
            .enumerate()
            .map(|(i, algo)| Account {
                name: format!("user{i}@example.com"),
                issuer: "Issuer".into(),
                secret: BASE32_NOPAD.encode(format!("secret-number-{i:02}").as_bytes()),
                digits: if i == 1 { 8 } else { 6 },
                period: 30,
                algorithm: algo.into(),
            })
            .collect();
        let export = build_migration_export(&accounts, 1234).unwrap();
        assert_eq!(export.exported, 3);
        assert_eq!(export.skipped(), 0);
        assert_eq!(export.batches.len(), 1);
        assert_eq!(export.batches[0].index, 0);
        assert_eq!(export.batches[0].accounts, 3);
        assert!(
            export.batches[0]
                .uri
                .starts_with("otpauth-migration://offline?data=")
        );
        let data = export.batches[0].uri.split_once("data=").unwrap().1;
        assert!(!data.contains('='), "no raw base64 padding in the URI");
        assert!(
            !data.contains('+') && !data.contains('/'),
            "no raw base64 specials"
        );

        let back = parse_migration_uri(&export.batches[0].uri).unwrap();
        assert_eq!(back.accounts, accounts);
        assert_eq!(back.skipped(), 0);
    }

    #[test]
    fn export_puts_at_most_ten_accounts_in_one_qr() {
        let account = |i: usize| Account {
            name: format!("u{i}"),
            issuer: String::new(),
            secret: BASE32_NOPAD.encode(format!("secret-{i:02}").as_bytes()),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        };
        let ten: Vec<_> = (0..10).map(account).collect();
        let export = build_migration_export(&ten, 1).unwrap();
        assert_eq!(export.batches.len(), 1);
        assert_eq!(export.batches[0].accounts, 10);

        let eleven: Vec<_> = (0..11).map(account).collect();
        let export = build_migration_export(&eleven, 1).unwrap();
        assert!(export.batches.len() > 1);
        assert!(export.batches.iter().all(|b| b.accounts <= 10));
    }

    #[test]
    fn export_batches_large_sets_and_counts_unrepresentable_accounts() {
        let raw: Vec<Account> = (0..25)
            .map(|i| Account {
                name: format!("user{i}@example.com"),
                issuer: "Long Issuer Name For Capacity".into(),
                secret: BASE32_NOPAD.encode(format!("secret-number-{i:03}").as_bytes()),
                digits: 6,
                period: 30,
                algorithm: "SHA1".into(),
            })
            .collect();
        let mut accounts = raw.clone();
        accounts.push(Account {
            name: "custom".into(),
            issuer: String::new(),
            secret: BASE32_NOPAD.encode(b"custom-period-secret"),
            digits: 6,
            period: 60,
            algorithm: "SHA1".into(),
        });
        accounts.push(Account {
            name: "a:b".into(),
            issuer: String::new(),
            secret: BASE32_NOPAD.encode(b"ambiguous-label-secret"),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        });
        let export = build_migration_export(&accounts, 77).unwrap();
        assert_eq!(export.exported, 25);
        assert_eq!(export.skipped_period, 1);
        assert_eq!(export.skipped_invalid, 1);
        assert!(
            export.batches.len() > 1,
            "25 accounts must not fit one scannable QR"
        );
        let size = export.batches.len();
        let mut seen = 0;
        for (i, b) in export.batches.iter().enumerate() {
            assert_eq!(b.index, i);
            assert!(
                b.uri.len() <= MAX_EXPORT_URI_LEN,
                "QR too dense: {}",
                b.uri.len()
            );
            let got = parse_migration_uri(&b.uri).unwrap();
            assert_eq!(got.batch_index, i);
            assert_eq!(got.batch_size, size);
            seen += got.accounts.len();
        }
        assert_eq!(seen, 25);
    }

    #[test]
    fn export_percent_encodes_base64_padding_and_specials() {
        // Secret with bytes that force '+' and '/' in standard base64, and a payload
        // length that forces '=' padding: all three must be percent encoded.
        let a = Account {
            name: "n".into(),
            issuer: String::new(),
            secret: BASE32_NOPAD
                .encode(&[0xfb, 0xff, 0xbf, 0xfe, 0xff, 0xef, 0xff, 0xfb, 0xfa, 0xff]),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        };
        let export = build_migration_export(std::slice::from_ref(&a), 1).unwrap();
        let uri = &export.batches[0].uri;
        let data = uri.split_once("data=").unwrap().1;
        assert!(!data.contains('='), "raw '=' in {uri}");
        assert!(
            !data.contains('+') && !data.contains('/'),
            "raw base64 specials in {uri}"
        );
        assert!(
            uri.contains("%2F") || uri.contains("%2B"),
            "expected encoded specials: {uri}"
        );
        let back = parse_migration_uri(uri).unwrap();
        assert_eq!(back.accounts[0].secret, a.secret);
    }

    #[test]
    fn export_refuses_when_nothing_is_representable() {
        let a = Account {
            name: "x".into(),
            issuer: String::new(),
            secret: BASE32_NOPAD.encode(b"12345678901234567890"),
            digits: 6,
            period: 45,
            algorithm: "SHA1".into(),
        };
        assert!(build_migration_export(&[a], 1).is_err());
    }

    /// Mutated protobuf bytes must fail closed and never panic.
    #[test]
    fn hostile_payloads_never_panic() {
        let mut state = 0x12345678_9abcdef0u64;
        let base = payload(
            &[otp(b"12345678901234567890", "A:alice", "A", 1, 1, 2)],
            1,
            1,
        );
        for _ in 0..300 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let mut b = base.clone();
            match state % 4 {
                0 => {
                    let p = (state as usize) % b.len();
                    b[p] = (state >> 8) as u8;
                }
                1 => b.truncate((state as usize) % b.len()),
                2 => b.push((state >> 16) as u8),
                _ => {
                    let p = (state as usize) % b.len();
                    b.insert(p, (state >> 24) as u8);
                }
            }
            let _ = parse_migration_uri(&uri(&b));
        }
    }
}
