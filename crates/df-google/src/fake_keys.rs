//! Faithful fake of Google's published signing keys plus an RS256 signer for ID-token tests.
//! The two RSA keys are throwaway test keys that sign nothing outside tests.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use aws_lc_rs::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};

use df_customer::OAuthFailure;

use crate::{FetchedKeys, KeyCall, KeySource};

const KEY_A_PKCS8: &str = concat!(
    "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDA/4CFGlsk1SPP0d5SXjwLqicqOFD66XUDKJ4+",
    "BPkY3iJ8cJXutTZzDw228+YtCud9mG46Wh8zfNtDpBkVWYE2jTSAYOoVhATyqCxzag53yMVIEEDWVmfKOnxm3M0A",
    "csvQMLlpqBYWHqIOEOGtj80cdOfgu5rA+9OZsF9WtSZbKT4Fwq9g2GWmBJIniGmOmRUqPYCyqbPplhYTu+cD4VK3",
    "UFn0jSiMXpD4ccNzClaDNiMLZ4BqdN+SRE2RFRvrc1dUwKZ7/WvIHbpAGaZfExMbEsF+nDvC4/FZ/7Yt65X83Jq3",
    "rXKkPwz6blYEnamy/IYz231suYddGPcmO1Cv1K9RAgMBAAECggEAAiam2EpBqKCugD8IIbYL/cZKSZ8XOfYBou91",
    "igk/Uc63UYM7YeMc+v3N4D400HIzanPZNfxx+2ksFBjUsGdPDccCRjRY+jST4zTKyrOB0JseexiL8ceZ6wf+rHJ6",
    "tMNSxbHRUzM3dyIlb2TdRbRZVnSaw/ywnhorEtFY0qwnWV3l7pFtSNpKuEBNSj7mON7x6qyZYLVURe+PX8HbaFhB",
    "FtQ4GTe8VaeI876jppFLAm9UNRAp0g/0QmJVrCAPvshNj+p6xxJUkmu6g6O+j0d5MD6Bp6LdKt9EvAI3kQOndJFd",
    "u8mtUv79kY3z80iX2xYPppRuFOohPEU+/JVYyCZgRQKBgQDkq2ZeKxrunJWNzMUy3ZqHKfRi3RQJQAikrsXc1Bi8",
    "iUVh00ofrwBlqKSFg9AQ/H36u7EQAA9m4Lh2YrhQBl6pJW8IZJU6Kp3enpEtBDTRwOlqT9qnS6JwoGl7UwOodRbO",
    "1DC7bGSINxKVbIvsdFhXcPfdOYk7nhkMzqRO7dD9bQKBgQDYEKmIsWe+/OzqDS49V/EbNGopJYKhT5DH4dP0rY0H",
    "Ab6WxpLW16FsyJlvoX+GFOXJmfkhY8lzjSaH1uwSxtWlyLqbiFAbJ5Khs34QnDFcWdSPAXqHj6qNcyCOtxRGW+Dp",
    "a+LmtOVF+zlYPevHlF0vU0K5z4S1zX4s0Z3ybOD+9QKBgQDIXKbFvF9M1Eb2iIYBm8raxBguyCfWMxVftwQICo/i",
    "IyV4IfrA6EYgzTPbCTQ2rgZ0vCDZNDRKoH0Avl9hPzOSYgp4ACoBXXYWqjnqh9UANVhQnsen7s3WgbfrJ0H9SRtC",
    "/wn0L3WnJRpTc1jnRsphU8rbPJ7SbiTk4+t0fUyxwQKBgHDWctNyYs35ZPjunUFoFgCxJOgMMOZxmRjqNTlJEaeh",
    "H5m6ZqFQx3r6YDdOTj0F2OOqR9NKO8De7Epw0aUUtir4Y4wqajtkNU3BYYrnJ1glib6NdSIqw1VP1KbzseD0xsbg",
    "kwUNX9dmVhJhdCssrmWyw9wqJhKUGNrrNeOPPQmpAoGBAKZ0CbLeuzuoAB6u435ja4srxwFGGUILrX/IU9WY9o1h",
    "Z0U/0qbzrFFEWNWNaWKiaHwszcNVszqB+lu03mIyWern5V+EGsqm4BQPPs+C0+9SfDdcbm1heFJqEo5jfyfGB0bA",
    "QJAwD03dZanPpDMnM9//EgSRf8qupcKqvHL2ubqH",
);
const KEY_A_MODULUS: &str = concat!(
    "wP-AhRpbJNUjz9HeUl48C6onKjhQ-ul1AyiePgT5GN4ifHCV7rU2cw8NtvPmLQrnfZhuOlofM3zbQ6QZFVmBNo00",
    "gGDqFYQE8qgsc2oOd8jFSBBA1lZnyjp8ZtzNAHLL0DC5aagWFh6iDhDhrY_NHHTn4LuawPvTmbBfVrUmWyk-BcKv",
    "YNhlpgSSJ4hpjpkVKj2Asqmz6ZYWE7vnA-FSt1BZ9I0ojF6Q-HHDcwpWgzYjC2eAanTfkkRNkRUb63NXVMCme_1r",
    "yB26QBmmXxMTGxLBfpw7wuPxWf-2LeuV_Nyat61ypD8M-m5WBJ2psvyGM9t9bLmHXRj3JjtQr9SvUQ",
);
const KEY_B_PKCS8: &str = concat!(
    "MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQCx0g4W/npIPjCrRi5OU1BJJ4zcrIa+EJ9W4ksC",
    "410E3OkCmSAnztowqxraLXl7hOQSfkgnhrMYz5NlhqHwAncyVdgD56yDXrNGcGaralZ8/r3pi60JGiLoPUC+ui4n",
    "9NtVYWA15UNsqT0WRZgY6pdS/BiEQjdyT0A7RhXoz1cOyHMjAVsBajKjx5tRyoNC8uWTUsbaueDKjBX54Z5uxKo0",
    "NpKOjgkDsG43lrKtkK7KUta67TBPb61ka8raEF3jSDaGe73p7sQuyRzkmxb8w9cxkMZvyOSoWnfo20bvy/PZ53xT",
    "iUgo1d5s/J41Luj+0bOjDlEPkSLTxZo02yByaBl9AgMBAAECggEABW9JFPTUIe8cp69ubOBo/MNjr77qI1b4t7wU",
    "1NLEHgjuajDp5a2Rx5kDKhXnt5m5KsOHSwX35VM6ywiRXHeG0xgCkSP8hstXKVj4GlcWq51RipjFQhj1ZimxF+My",
    "0+/M4FAok50dMW3+uvaHjoNk+plP2oL3lNvNN8KNmt7zZzU19AAGJI7jGNBcw2v/z2CEKgESNmWtCQ+jWvO+wA56",
    "5ioe//S+LwE+Mw9K4vbosQqcr/iaRBPZySjx0ZVjr2YEHA/MDATVSqvN8f5+t3U5exbsjHodOHy/3TVvljXPXebi",
    "v+3h7EeWbHNfSxqOb1GZyYHQhcarKW6/Zq1ctIjoVQKBgQD5ebhcTcamjcU90r60V3DGtLw9R/LtcZOa9YqdIqpG",
    "uu65edBtttzxiY5vYSldl76xCTQUyTTslVXrlCSQQ4jq3r3zmCGZTsM3gf2OCd0juOCDmTO5Aend5i7D78Q27mwA",
    "ihjOgbA3Avu8Gq5+LPH6wqvdy4cPbttGrqQfLLWRiwKBgQC2eJfVmdFYvskIiAXmQsJ3gH23A2P4v8UtGzRoNVLi",
    "sDxTABGPEBAKw5Gp5UnWYVFWkf1TrE0szjmpRUFmgoRwU4cTEOPgroyG9ewL1J492QEVCBZsX0Ejywn3ORwdEYl1",
    "jEQlBepjiwELMmvFc6y2j+qP8nkmK0kNr8hm5JzSFwKBgGH4rC8LmCzGViReQ+g8wpw2VApY3AzlYosjTGlDOM2I",
    "EcIjFXhQrNnqJFaXOJB5zDhoHdzf23nhd5mJVwaUjwt1p/Em2GMFbGK7GOET/JVPwFPN8WMBXl93SvxFh6/u19kq",
    "Ym2Ovq4L7OJFNCt26RyKIMZ8bDDiXxiV8vwPKcrbAoGANRh2JgNyNT6exMq/3LbEW32aFyz3ZCR5PZzS7RfHHItn",
    "okc81MI5yMgLlMJRb/41atlkO3rBoi4H/UdXtnp4Cy9i+JtLk892uLbKjs65lQmWFQabb8Fv9PhZ2ARYN+UoeHnu",
    "Qk+sWnbSQO3VCkmUkjLicCyAMCkcQs1JpRcUwtUCgYBzC7Yw/kngmQqaX70Mw9IXMnpwDs4OyZvZuPw2iou7QI97",
    "bDSlNvPojaHgNlpeQlPo4qXSux7vmWSkkkUnR+mE7WZNdgTDs5gzD5SDfZiKI/0y+Fgi4KLlfd5fyrP2/4mJtR+f",
    "8kWZDzpPJknAknE4SOIJgoE90XiTAx99/gQolA==",
);
const KEY_B_MODULUS: &str = concat!(
    "sdIOFv56SD4wq0YuTlNQSSeM3KyGvhCfVuJLAuNdBNzpApkgJ87aMKsa2i15e4TkEn5IJ4azGM-TZYah8AJ3MlXY",
    "A-esg16zRnBmq2pWfP696YutCRoi6D1AvrouJ_TbVWFgNeVDbKk9FkWYGOqXUvwYhEI3ck9AO0YV6M9XDshzIwFb",
    "AWoyo8ebUcqDQvLlk1LG2rngyowV-eGebsSqNDaSjo4JA7BuN5ayrZCuylLWuu0wT2-tZGvK2hBd40g2hnu96e7E",
    "Lskc5JsW_MPXMZDGb8jkqFp36NtG78vz2ed8U4lIKNXebPyeNS7o_tGzow5RD5Ei08WaNNsgcmgZfQ",
);

/// One of two throwaway RSA test keys, so a test can sign with the key a fake publisher lists
/// or with one it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestKey {
    /// The first throwaway key; `FakeKeys::publishing` lists it in most tests.
    A,
    /// The second throwaway key, used for rotation and for "signed by a key nobody published".
    B,
}

impl TestKey {
    fn pair(self) -> RsaKeyPair {
        let pkcs8 = match self {
            Self::A => KEY_A_PKCS8,
            Self::B => KEY_B_PKCS8,
        };
        RsaKeyPair::from_pkcs8(&STANDARD.decode(pkcs8).expect("test key encoding"))
            .expect("test key")
    }

    fn modulus(self) -> &'static str {
        match self {
            Self::A => KEY_A_MODULUS,
            Self::B => KEY_B_MODULUS,
        }
    }

    fn jwk(self, kid: &str) -> Value {
        json!({"kid":kid,"kty":"RSA","alg":"RS256","use":"sig","n":self.modulus(),"e":"AQAB"})
    }

    /// A compact JWS over the JSON text `claims_json` under the JSON text `header_json`, signed
    /// by this key. Both are passed as text so a test can make them as hostile as it likes.
    pub fn sign(self, header_json: &str, claims_json: &str) -> String {
        let encode = |json: &str| URL_SAFE_NO_PAD.encode(json.as_bytes());
        let signing_input = format!("{}.{}", encode(header_json), encode(claims_json));
        let mut signature = vec![0; self.pair().public_modulus_len()];
        self.pair()
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signing_input.as_bytes(),
                &mut signature,
            )
            .expect("test signature");
        format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

struct Published {
    document: Vec<u8>,
    max_age_s: u64,
    failure: Option<OAuthFailure>,
}

/// Serves a mutable key document and counts fetches, so rotation and caching are observable.
///
/// A key publisher faithful to Google's: a JWKS body plus a reuse lifetime.
#[derive(Clone)]
pub struct FakeKeys {
    published: Arc<Mutex<Published>>,
    fetches: Arc<AtomicUsize>,
}

impl FakeKeys {
    /// A publisher listing `keys` as `(kid, key)` pairs for `max_age_s` seconds.
    pub fn publishing(keys: &[(&str, TestKey)], max_age_s: u64) -> Self {
        let fake = Self {
            published: Arc::new(Mutex::new(Published {
                document: Vec::new(),
                max_age_s,
                failure: None,
            })),
            fetches: Arc::default(),
        };
        fake.publish(keys);
        fake
    }

    /// Replaces the published keys (a rotation).
    pub fn publish(&self, keys: &[(&str, TestKey)]) {
        let keys: Vec<Value> = keys.iter().map(|(kid, key)| key.jwk(kid)).collect();
        self.published.lock().unwrap().document =
            serde_json::to_vec(&json!({"keys":keys})).expect("key document");
    }

    /// Replaces the published keys with `keys` plus entries a verifier must skip: an EC key, a
    /// symmetric key, an RSA key meant for encryption and an entry with no key material.
    pub fn publish_among_unusable_keys(&self, keys: &[(&str, TestKey)]) {
        let mut entries: Vec<Value> = vec![
            json!({"kid":"ec","kty":"EC","crv":"P-256","x":"AA","y":"AA","alg":"ES256"}),
            json!({"kid":"oct","kty":"oct","k":"c2VjcmV0"}),
            json!({"kid":"enc","kty":"RSA","use":"enc","n":TestKey::A.modulus(),"e":"AQAB"}),
            json!({"kid":"empty"}),
        ];
        entries.extend(keys.iter().map(|(kid, key)| key.jwk(kid)));
        self.published.lock().unwrap().document =
            serde_json::to_vec(&json!({"keys":entries})).expect("key document");
    }

    /// Replaces the published document with the raw JSON text `document`, for hostile-document
    /// tests.
    pub fn publish_document(&self, document: &str) {
        self.published.lock().unwrap().document = document.as_bytes().to_vec();
    }

    /// Makes every later fetch fail with `failure`.
    pub fn fail_fetches(&self, failure: OAuthFailure) {
        self.published.lock().unwrap().failure = Some(failure);
    }

    /// How many fetches the verifier has made.
    pub fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

impl KeySource for FakeKeys {
    fn fetch(&self) -> KeyCall<'_> {
        Box::pin(async move {
            self.fetches.fetch_add(1, Ordering::SeqCst);
            let published = self.published.lock().unwrap();
            if let Some(failure) = published.failure {
                return Err(failure);
            }
            Ok(FetchedKeys {
                body: published.document.clone(),
                max_age_s: published.max_age_s,
            })
        })
    }
}
