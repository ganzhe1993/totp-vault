//! Pure / mocked tests: nothing in this module opens a socket.

use super::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
struct Call {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

#[derive(Clone, Default)]
struct MockHttp {
    calls: Arc<Mutex<Vec<Call>>>,
    responses: Arc<Mutex<VecDeque<HttpResponse>>>,
}

impl MockHttp {
    fn with_responses(responses: Vec<HttpResponse>) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(responses.into())),
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn bodies(&self) -> Vec<Value> {
        self.calls()
            .iter()
            .map(|call| serde_json::from_str(call.body.as_ref().unwrap()).unwrap())
            .collect()
    }
}

impl Http for MockHttp {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, D1Error> {
        self.calls.lock().unwrap().push(Call {
            method: method.to_owned(),
            url: url.to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.map(str::to_owned),
        });
        Ok(self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| ok_response("[]")))
    }
}

fn ok_response(result_json: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: format!("{{\"success\":true,\"result\":{result_json},\"errors\":[]}}"),
    }
}

fn status_response(status: u16, headers: Vec<(String, String)>) -> HttpResponse {
    HttpResponse {
        status,
        headers,
        body: "{}".to_owned(),
    }
}

fn query_response(keys: &[&str]) -> HttpResponse {
    let rows: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "account_key": key }))
        .collect();
    ok_response(&json!([{ "results": rows }]).to_string())
}

fn client_with(mock: &MockHttp) -> D1Client {
    D1Client::with_http(
        "token".to_owned(),
        "acct".to_owned(),
        "db".to_owned(),
        Box::new(mock.clone()),
    )
    .with_backoff_base(1)
}

fn record_row(key: &str) -> Value {
    json!({
        "account_key": key,
        "vault_id": "vault",
        "rev": 1,
        "hlc_wall": 1_700_000_000_000i64,
        "hlc_ctr": 0,
        "hlc_dev": "dev",
        "deleted_at": 0,
        "state": 0,
        "purged_at": 0,
        "nonce": "bm9uY2U=",
        "ct": "Y3Q=",
        "created_at": 1,
        "updated_at": 2
    })
}

#[test]
fn push_sql_uses_ge_and_has_no_strict_greater_than() {
    assert!(SQL_PUSH_ROWS.contains(">="), "must use >=");
    let bytes = SQL_PUSH_ROWS.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'>' {
            assert_eq!(
                bytes.get(index + 1),
                Some(&b'='),
                "standalone '>' found at byte {index}"
            );
        }
    }
    assert!(SQL_PUSH_ROWS.contains("RETURNING account_key"));
    assert!(SQL_PUSH_ROWS.contains("excluded.hlc_ctr, excluded.hlc_dev"));
}

#[test]
fn batch_size_is_derived_from_the_parameter_budget() {
    assert_eq!(batch_size(12), 8);
    assert_eq!(batch_size(13), 7);
    assert_eq!(batch_size(14), 7);
    assert_eq!(batch_size(0), 0);
}

#[test]
fn classify_covers_every_branch() {
    assert!(matches!(classify(401, &[]), Some(D1Error::Auth)));
    assert!(matches!(classify(403, &[]), Some(D1Error::Forbidden)));
    assert!(matches!(classify(404, &[]), Some(D1Error::NotFound)));
    assert!(matches!(classify(500, &[]), Some(D1Error::Server(500))));
    assert!(matches!(classify(599, &[]), Some(D1Error::Server(599))));
    assert!(classify(200, &[]).is_none());
    assert!(classify(400, &[]).is_none());
    assert!(classify(499, &[]).is_none());

    // Mixed-case header names and both header spellings are accepted.
    assert!(matches!(
        classify(429, &[("Retry-After".into(), "12".into())]),
        Some(D1Error::RateLimited { retry_ms: 12_000 })
    ));
    assert!(matches!(
        classify(429, &[("ratelimit".into(), "30".into())]),
        Some(D1Error::RateLimited { retry_ms: 30_000 })
    ));
    // Clamped to the 5-minute global limit.
    assert!(matches!(
        classify(429, &[("retry-after".into(), "99999".into())]),
        Some(D1Error::RateLimited { retry_ms: 300_000 })
    ));
    assert!(matches!(
        classify(429, &[]),
        Some(D1Error::RateLimited { retry_ms: 0 })
    ));
}

#[test]
fn debug_output_never_contains_credentials() {
    let client = D1Client::new(
        "SUPER_SECRET_TOKEN".to_owned(),
        "ACCOUNT_ID_ABC".to_owned(),
        "DATABASE_ID_DEF".to_owned(),
    );
    let rendered = format!("{client:?}");
    for secret in ["SUPER_SECRET_TOKEN", "ACCOUNT_ID_ABC", "DATABASE_ID_DEF"] {
        assert!(
            !rendered.contains(secret),
            "{secret} leaked into Debug output: {rendered}"
        );
    }
    assert!(rendered.contains("D1Client"));
}

#[test]
fn push_rows_binds_user_text_instead_of_concatenating_it() {
    let evil = "evil'); DROP TABLE records; --";
    let row = record_row(evil);
    let mock = MockHttp::with_responses(vec![query_response(&["accepted-1"])]);
    let client = client_with(&mock);

    let accepted = client.push_rows(&[row]).unwrap();

    assert_eq!(accepted, vec!["accepted-1".to_owned()]);
    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "POST");
    assert_eq!(
        calls[0].url,
        "https://api.cloudflare.com/client/v4/accounts/acct/d1/database/db/query"
    );
    assert_eq!(
        calls[0]
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.as_str()),
        Some("Bearer token")
    );

    let body = &mock.bodies()[0];
    let sql = body["sql"].as_str().unwrap();
    assert_eq!(sql, SQL_PUSH_ROWS);
    assert!(!sql.contains("DROP TABLE"));
    assert!(!sql.contains(evil));
    let params = body["params"].as_array().unwrap();
    assert_eq!(params.len(), 13);
    assert_eq!(params[0].as_str(), Some(evil));
}

#[test]
fn push_rows_sends_one_statement_per_row() {
    let rows: Vec<Value> = (0..9)
        .map(|index| record_row(&format!("u{index}")))
        .collect();
    let mock = MockHttp::with_responses((0..9).map(|_| query_response(&[])).collect());
    let client = client_with(&mock);

    client.push_rows(&rows).unwrap();

    let bodies = mock.bodies();
    assert_eq!(
        bodies.len(),
        9,
        "one upsert per row: the VALUES clause binds a single row"
    );
    for body in &bodies {
        assert_eq!(body["sql"], json!(SQL_PUSH_ROWS));
        let params = body["params"].as_array().unwrap();
        assert_eq!(
            params.len(),
            13,
            "each statement binds exactly one row's columns"
        );
    }
}

#[test]
fn pull_uses_a_parameterized_composite_cursor_and_keeps_tombstones() {
    let rows = vec![
        json!({ "account_key": "a", "state": 1 }),
        json!({ "account_key": "b", "state": 0 }),
    ];
    let response = ok_response(&json!([{ "results": rows }]).to_string());
    let mock = MockHttp::with_responses(vec![response]);
    let client = client_with(&mock);

    let got = client
        .pull((100, 2, "devA".to_owned(), "u-1".to_owned()), 50)
        .unwrap();

    assert_eq!(got.len(), 2);
    assert_eq!(got[0]["state"], json!(1));
    let body = &mock.bodies()[0];
    assert_eq!(body["sql"].as_str().unwrap(), SQL_PULL);
    assert_eq!(
        body["params"],
        json!([100, 2, "devA", "u-1", 50]),
        "the cursor is the only filter: every install reads the same rows"
    );
    assert!(!SQL_PULL.contains("vault_id"));
    assert!(SQL_PULL.contains("> (?,?,?,?)"));
    assert!(SQL_PULL.contains("state, purged_at"));
    assert!(!SQL_PULL.contains("deleted,"));
}

#[test]
fn sql_retries_5xx_only_up_to_three_times() {
    let mock = MockHttp::with_responses(vec![
        status_response(503, vec![]),
        status_response(500, vec![]),
        status_response(502, vec![]),
        query_response(&["ok"]),
    ]);
    let client = client_with(&mock);

    let rows = client.sql("SELECT 1", &[]).unwrap();

    assert_eq!(rows, vec![json!({ "account_key": "ok" })]);
    assert_eq!(mock.calls().len(), 4);

    let mock = MockHttp::with_responses(vec![status_response(503, vec![]); 4]);
    let client = client_with(&mock);
    assert!(matches!(
        client.sql("SELECT 1", &[]),
        Err(D1Error::Server(503))
    ));
    assert_eq!(mock.calls().len(), 4);
}

#[test]
fn rate_limit_and_auth_errors_are_never_retried() {
    let mock = MockHttp::with_responses(vec![status_response(
        429,
        vec![("retry-after".to_owned(), "7".to_owned())],
    )]);
    let client = client_with(&mock);
    assert!(matches!(
        client.sql("SELECT 1", &[]),
        Err(D1Error::RateLimited { retry_ms: 7_000 })
    ));
    assert_eq!(mock.calls().len(), 1);

    let mock = MockHttp::with_responses(vec![status_response(401, vec![])]);
    let client = client_with(&mock);
    assert!(matches!(client.sql("SELECT 1", &[]), Err(D1Error::Auth)));
    assert_eq!(mock.calls().len(), 1);
}

#[test]
fn envelope_parsing_handles_accounts_databases_and_quota() {
    let mock = MockHttp::with_responses(vec![ok_response(r#"[{"id":"acct1","name":"Team"}]"#)]);
    let accounts = fetch::<Vec<Account>>("tok", &mock, "GET", "/accounts", None).unwrap();
    assert_eq!(
        accounts,
        vec![Account {
            id: "acct1".to_owned(),
            name: "Team".to_owned(),
        }]
    );
    let calls = mock.calls();
    assert_eq!(
        calls[0].url,
        "https://api.cloudflare.com/client/v4/accounts"
    );
    assert_eq!(
        calls[0]
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.as_str()),
        Some("Bearer tok")
    );

    // Cloudflare returns `uuid` for databases on some endpoints.
    let mock = MockHttp::with_responses(vec![ok_response(r#"[{"uuid":"db1","name":"vault"}]"#)]);
    let databases =
        fetch::<Vec<D1Database>>("tok", &mock, "GET", "/accounts/acct1/d1/database", None).unwrap();
    assert_eq!(databases[0].id, "db1");

    let mock = MockHttp::with_responses(vec![HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: "{\"success\":false,\"result\":null,\"errors\":[{\"code\":1,\"message\":\"daily quota exceeded\"}]}"
            .to_owned(),
    }]);
    assert!(matches!(
        fetch::<Vec<Account>>("tok", &mock, "GET", "/accounts", None),
        Err(D1Error::Quota)
    ));
}

#[test]
fn ensure_schema_only_creates_the_tables_and_indexes() {
    let mock = MockHttp::with_responses(vec![query_response(&[]); 6]);
    let client = client_with(&mock);

    client.ensure_schema().unwrap();

    let bodies = mock.bodies();
    assert_eq!(
        bodies.len(),
        6,
        "three tables + three indexes, no migration"
    );
    let statements: Vec<&str> = bodies
        .iter()
        .map(|body| body["sql"].as_str().unwrap())
        .collect();
    for expected in [
        "CREATE TABLE IF NOT EXISTS meta",
        "CREATE TABLE IF NOT EXISTS records",
        "CREATE TABLE IF NOT EXISTS devices",
        "CREATE INDEX IF NOT EXISTS idx_records_hlc",
        "CREATE INDEX IF NOT EXISTS idx_records_trash",
        "CREATE INDEX IF NOT EXISTS idx_records_state",
    ] {
        assert!(
            statements.iter().any(|sql| sql.contains(expected)),
            "missing statement: {expected}"
        );
    }
    assert!(
        !statements
            .iter()
            .any(|sql| sql.contains("ALTER TABLE") || sql.contains("UPDATE records")),
        "schema initialization must not migrate existing data"
    );
    for body in &bodies {
        assert_eq!(body["params"], json!([]));
    }
}

/// Import walks every database in the account: the probe must be one request and it
/// must not write anything into a database that turns out not to be ours.
#[test]
fn probe_meta_is_a_single_read_and_treats_a_missing_table_as_absent() {
    let missing = HttpResponse {
        status: 400,
        headers: Vec::new(),
        body: json!({
            "success": false,
            "result": null,
            "errors": [{ "code": 7500, "message": "no such table: meta" }]
        })
        .to_string(),
    };
    let mock = MockHttp::with_responses(vec![missing]);
    let client = client_with(&mock);
    assert_eq!(client.probe_meta().unwrap(), None);
    let bodies = mock.bodies();
    assert_eq!(bodies.len(), 1, "a probe must be a single round trip");
    assert_eq!(bodies[0]["sql"], SQL_GET_META);

    let mock = MockHttp::with_responses(vec![query_response(&[])]);
    assert_eq!(
        client_with(&mock).probe_meta().unwrap(),
        None,
        "an empty meta table is absent"
    );

    let mock = MockHttp::with_responses(vec![ok_response(
        &json!([{ "results": [{ "id": 1, "vault_id": "v" }] }]).to_string(),
    )]);
    let meta = client_with(&mock).probe_meta().unwrap().unwrap();
    assert_eq!(meta["vault_id"], "v");
}

#[test]
fn probe_meta_reports_real_failures_instead_of_swallowing_them() {
    let mock = MockHttp::with_responses(vec![status_response(403, Vec::new())]);
    assert!(matches!(
        client_with(&mock).probe_meta(),
        Err(D1Error::Forbidden)
    ));
}

#[test]
fn put_meta_uses_eight_placeholders_and_rejects_missing_fields() {
    let meta = json!({
        "id": 1,
        "app_tag": "totp-vault/4",
        "vault_id": "vault-uuid",
        "schema_ver": 1,
        "kdf_salt": "c2FsdA==",
        "key_epoch": 1,
        "created_at": 1,
        "updated_at": 2
    });
    let mock = MockHttp::with_responses(vec![query_response(&[])]);
    let client = client_with(&mock);

    client.put_meta(&meta).unwrap();

    let body = &mock.bodies()[0];
    assert_eq!(body["sql"].as_str().unwrap(), SQL_PUT_META);
    assert_eq!(body["params"].as_array().unwrap().len(), 8);
    assert_eq!(body["params"][1], json!("totp-vault/4"));

    assert!(matches!(
        client.put_meta(&json!({ "id": 1 })),
        Err(D1Error::Schema(_))
    ));
}

#[test]
fn put_device_stores_cursor_triplet_and_list_devices_uses_thirty_day_window() {
    let mock = MockHttp::with_responses(vec![
        query_response(&[]),
        ok_response(&json!([{ "results": [{ "device_id": "phone" }] }]).to_string()),
    ]);
    let client = client_with(&mock);

    client
        .put_device(
            "phone",
            "My Phone",
            999,
            (10, 2, "devA".to_owned(), "u".to_owned()),
        )
        .unwrap();
    let devices = client.list_devices().unwrap();

    assert_eq!(devices, vec!["phone".to_owned()]);
    let bodies = mock.bodies();
    assert_eq!(
        bodies[0]["params"],
        json!(["phone", "My Phone", 999, 10, 2, "devA"])
    );
    let cutoff = bodies[1]["params"][0].as_i64().unwrap();
    let now = now_ms();
    assert!(cutoff <= now - THIRTY_DAYS_MS);
    assert!(cutoff >= now - THIRTY_DAYS_MS - 5_000);
}

#[test]
fn purge_expired_clears_payload_but_keeps_the_tombstone_row() {
    let mock = MockHttp::with_responses(vec![query_response(&[])]);
    let client = client_with(&mock);

    client.purge_expired(1_234, 90 * 24 * 3600 * 1000).unwrap();

    let body = &mock.bodies()[0];
    let sql = body["sql"].as_str().unwrap();
    assert_eq!(sql, SQL_PURGE_EXPIRED);
    assert!(sql.contains("nonce = ''"));
    assert!(sql.contains("ct = ''"));
    assert!(sql.contains("state = 2"));
    assert!(sql.contains("purged_at"));
    assert!(sql.contains("state <> 0"));
    assert!(sql.contains("deleted_at < ?"));
    assert!(!sql.to_ascii_uppercase().contains("DELETE FROM"));
    assert_eq!(body["params"], json!([90 * 24 * 3600 * 1000i64, 1_234]));
}

#[test]
fn unsafe_ids_are_rejected_before_any_request_is_made() {
    let mock = MockHttp::default();
    let client = D1Client::with_http(
        "token".to_owned(),
        "acct/../../evil".to_owned(),
        "db".to_owned(),
        Box::new(mock.clone()),
    );

    assert!(matches!(
        client.sql("SELECT 1", &[]),
        Err(D1Error::BadResponse(_))
    ));
    assert!(mock.calls().is_empty());

    assert!(matches!(
        list_databases("tok", "acct/../../evil"),
        Err(D1Error::BadResponse(_))
    ));
}

/// The failure this app actually saw: a kept-alive connection the edge had already
/// closed, reported by the OS when the POST was written to it. That one is retried on a
/// fresh socket; a link that is genuinely down is not, so an offline phone does not pay
/// a second ten-second connect timeout for nothing.
#[test]
fn a_dead_kept_alive_socket_is_worth_one_fresh_connection() {
    assert!(connection_was_dead(
        "https://api.cloudflare.com/client/v4/accounts/c3dde466/query: \
         Network Error: Socket is not connected (os error 57)"
    ));
    assert!(connection_was_dead("https://api.cloudflare.com: Connection reset"));
    assert!(connection_was_dead("https://api.cloudflare.com: Broken pipe (os error 32)"));
    assert!(connection_was_dead("https://api.cloudflare.com: Network Error: unexpected EOF"));

    assert!(!connection_was_dead(
        "https://api.cloudflare.com: Network Error: dns error: failed to lookup address information"
    ));
    assert!(!connection_was_dead(
        "https://api.cloudflare.com: Network Error: timed out reading response"
    ));
    assert!(!connection_was_dead("https://api.cloudflare.com: Network Error: no route to host"));
}

#[test]
fn errors_implement_display() {
    assert_eq!(
        D1Error::Auth.to_string(),
        "authentication failed: token is invalid or expired"
    );
    assert_eq!(D1Error::Server(503).to_string(), "server error: HTTP 503");
    assert_eq!(
        D1Error::RateLimited { retry_ms: 1000 }.to_string(),
        "rate limited: retry after 1000 ms"
    );
    assert_eq!(
        D1Error::VaultMismatch("different".to_owned()).to_string(),
        "vault mismatch: different"
    );
}
