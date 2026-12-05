#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use base64::Engine;
use microwave_client_auth::{
    canonical_path, canonical_string, fingerprint, load_private_key, public_pem, sign_request,
    CanonicalRequest,
};
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use serde_json::Value;
use sha2::Sha256;

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));
const KEY_PKCS8_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key-pkcs8.pem"
));

/// A real 1024-bit key: the size check must reject it without the test
/// generating one at run time.
const SMALL_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIICdgIBADANBgkqhkiG9w0BAQEFAASCAmAwggJcAgEAAoGBAKgvvA6SjEdjte59\n\
G0gWheXKiIyRK9t0LKByPDdB0MQ2tJU4V1oVrG1ugh+m+fMmHk3jHoYB3dqi8IrN\n\
Mk+fNX95a3XCYck02xmJ97KeE7i9Nm3gAifIGRkS3Z4xnKx5GMlOlnjf0DS76Pzs\n\
2QyXp1961D1JDxQZ3vXDJSzSqw8jAgMBAAECgYB2i/7v/pfmEgBAs+ow679Bc3rA\n\
KetR6hcymJKdGEUAqNasf2QC2VgKYmRRzy5LFskxeS8godwwqb0G+Q/HU58usHCU\n\
7TqCssIRhW5zKHjII3xG2T9ozorQ2QZoC6gunF10wQGyrewjxCTM2Ztxm0EvlkUN\n\
JEN1tcZRM74KKJPSIQJBAM+CeY8GGWpVVRh6WZrDxMAW46p9BrB9UUMs+OmQQHfR\n\
4m7cicDYd5282NBO3fHSblgG5GKNDYQ6FI092rRWoOsCQQDPfOOyFMM2unUqGYkq\n\
nYvvABJJQjd7RnCBhVjIDYSHuMT9D/TR8U/ab9WxLngSx7QOhsqwe5BnRQ5JoCzU\n\
W3ypAkBP4r0FcKWsJ/nAmKmSSTefc7Bl3AgNPdFg+RlCYYRQHH79iu2FTlCOaztU\n\
xmfvRsGwJccaoY7IjsuGrH9b2dXNAkBMFNBtOT3HsKFLuadZUAHCtnT+FeDAPDj+\n\
1UWTvZkuJytcW+B6pxCP2VgzKwXuZPn6JaTnB7gQlfrCNpCZoZ5ZAkEAusCFqzaW\n\
mI+biV2Dw/ywo4fVSKoINm25f4ViWFHSp/qpB2C9V6DMURDfd/MFHjHUjfzGNmQ4\n\
MkJ6TY2CESLvuw==\n\
-----END PRIVATE KEY-----\n";
const CASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/cases.json"
));

fn cases() -> Vec<Value> {
    serde_json::from_str::<Value>(CASES)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn field<'a>(case: &'a Value, name: &str) -> &'a str {
    case[name].as_str().unwrap()
}

fn authorization(case: &Value) -> Vec<String> {
    let headers = case["headers"].as_object().unwrap();
    let mut lines = Vec::new();
    for index in 1.. {
        let key = format!("X-Ops-Authorization-{index}");
        match headers.get(&key).and_then(|value| value.as_str()) {
            Some(value) => lines.push(value.to_string()),
            None => break,
        }
    }
    lines
}

#[test]
fn every_fixture_case_produces_the_reference_headers() {
    let key = load_private_key(KEY_PEM).unwrap();
    for case in cases() {
        let request = CanonicalRequest {
            method: field(&case, "method"),
            path: field(&case, "path"),
            body: field(&case, "body").as_bytes(),
            user_id: field(&case, "user_id"),
            timestamp: field(&case, "timestamp"),
            api_version: field(&case, "api_version"),
        };
        let headers = sign_request(&key, &request).unwrap();

        assert_eq!(
            headers.sign,
            case["headers"]["X-Ops-Sign"].as_str().unwrap()
        );
        assert_eq!(
            headers.user_id,
            case["headers"]["X-Ops-Userid"].as_str().unwrap()
        );
        assert_eq!(
            headers.timestamp,
            case["headers"]["X-Ops-Timestamp"].as_str().unwrap()
        );
        assert_eq!(
            headers.content_hash,
            case["headers"]["X-Ops-Content-Hash"].as_str().unwrap()
        );
        assert_eq!(headers.authorization, authorization(&case));
    }
}

#[test]
fn signature_verifies_with_the_public_key() {
    let key = load_private_key(KEY_PEM).unwrap();
    let request = CanonicalRequest {
        method: "GET",
        path: "/organizations/e2e/nodes/web1",
        body: b"",
        user_id: "pivotal",
        timestamp: "2026-12-01T12:34:56Z",
        api_version: "2",
    };
    let headers = sign_request(&key, &request).unwrap();
    let canonical = canonical_string(&request).unwrap();

    let joined = headers.authorization.concat();
    let signature_bytes = base64::engine::general_purpose::STANDARD
        .decode(joined)
        .unwrap();
    let signature = Signature::try_from(signature_bytes.as_slice()).unwrap();
    VerifyingKey::<Sha256>::new(key.to_public_key())
        .verify(canonical.as_bytes(), &signature)
        .unwrap();
}

#[test]
fn authorization_is_split_at_sixty_characters() {
    let key = load_private_key(KEY_PEM).unwrap();
    let request = CanonicalRequest {
        method: "GET",
        path: "/",
        body: b"",
        user_id: "pivotal",
        timestamp: "2026-12-01T12:34:56Z",
        api_version: "2",
    };
    let headers = sign_request(&key, &request).unwrap();
    assert_eq!(headers.authorization.len(), 6);
    for line in &headers.authorization[..5] {
        assert_eq!(line.len(), 60);
    }
    assert!(headers.authorization[5].len() <= 60);
}

#[test]
fn canonical_path_collapses_and_trims() {
    assert_eq!(canonical_path("/a//b/"), "/a/b");
    assert_eq!(canonical_path("/"), "/");
    assert_eq!(canonical_path("a/b"), "a/b");
}

#[test]
fn empty_body_hashes_to_the_known_value() {
    let request = CanonicalRequest {
        method: "GET",
        path: "/",
        body: b"",
        user_id: "pivotal",
        timestamp: "2026-12-01T12:34:56Z",
        api_version: "2",
    };
    let canonical = canonical_string(&request).unwrap();
    assert!(canonical.contains("X-Ops-Content-Hash:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="));
    assert!(canonical.contains("X-Ops-Sign:version=1.3"));
    assert!(canonical.contains("X-Ops-Server-API-Version:2"));
}

#[test]
fn loads_pkcs1_and_pkcs8_keys() {
    let pkcs1 = load_private_key(KEY_PEM).unwrap();
    let pkcs8 = load_private_key(KEY_PKCS8_PEM).unwrap();
    assert_eq!(public_pem(&pkcs1).unwrap(), public_pem(&pkcs8).unwrap());
    assert!(public_pem(&pkcs1)
        .unwrap()
        .starts_with("-----BEGIN PUBLIC KEY-----"));
}

#[test]
fn rejects_encrypted_and_small_keys() {
    let encrypted =
        "-----BEGIN ENCRYPTED PRIVATE KEY-----\nabc\n-----END ENCRYPTED PRIVATE KEY-----\n";
    let error = load_private_key(encrypted).unwrap_err();
    assert!(error.to_string().contains("encrypted"), "{error}");

    let error = load_private_key(SMALL_KEY_PEM).unwrap_err();
    assert!(error.to_string().contains("2048"), "{error}");
}

#[test]
fn fingerprint_is_colon_separated_sha1_hex() {
    let key = load_private_key(KEY_PEM).unwrap();
    let fingerprint = fingerprint(&key).unwrap();
    let parts: Vec<&str> = fingerprint.split(':').collect();
    assert_eq!(parts.len(), 20);
    assert!(parts
        .iter()
        .all(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_hexdigit())));
}
