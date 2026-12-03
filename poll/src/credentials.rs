// The platform's credentials, read-only everywhere (#1): no secret in Config and no
// key in the service's hands. Its kernel-signed external token is exchanged through
// GCP workload identity federation (STS) for one service account's, and with that:
//
// - GitHub: Cloud KMS signs the tacplus-reader App's JWT with the App's private key
//   (imported non-exportable), and GitHub answers an installation token, asked for
//   with read permissions only, whatever the App holds;
// - GitLab: Secret Manager holds a read-only token, read by version.
//
// The cluster's is the pod's own service account token, bound to a read-only Role.
// Every token is cached until shortly before it expires and shared by every poll, so
// the calls that mint one are caused by no request. The flow is admiral's
// (admiral/src/filing/credentials.rs), for a reader.

use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::http::{Credential, Error};

pub const STS: &str = "https://sts.googleapis.com";
pub const IAM_CREDENTIALS: &str = "https://iamcredentials.googleapis.com";
pub const KMS: &str = "https://cloudkms.googleapis.com";
pub const SECRET_MANAGER: &str = "https://secretmanager.googleapis.com";

const CLOUD_PLATFORM: &str = "https://www.googleapis.com/auth/cloud-platform";
// A token is renewed this long before it expires.
const RENEW_BEFORE: i64 = 5 * 60;
// How long the GitLab token is held before it is read again.
const SECRET_FOR: i64 = 3600;

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// The names Config gives the credentials' sources.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sources {
    // `projects/<number>/locations/global/workloadIdentityPools/<pool>/providers/<provider>`.
    pub wif_provider: String,
    // The audience of the service's token the provider accepts; empty for its own.
    pub wif_audience: String,
    pub service_account: String,
    // `projects/<p>/locations/<l>/keyRings/<r>/cryptoKeys/<k>/cryptoKeyVersions/<v>`.
    pub github_app_key: String,
    pub github_app_id: i64,
    pub github_installation_id: i64,
    // `projects/<p>/secrets/<s>/versions/<n>`: a version, never `latest`.
    pub gitlab_token_secret: String,
}

impl Sources {
    // None when Config names none of them (the service reads GitHub and GitLab with
    // nothing, and shows them stale); an error when it names some but not all, or a
    // name that is not one of its kind.
    pub fn check(self) -> Result<Option<Sources>, String> {
        let names = [
            ("wif_provider", &self.wif_provider),
            ("service_account", &self.service_account),
            ("github_app_key", &self.github_app_key),
            ("gitlab_token_secret", &self.gitlab_token_secret),
        ];
        let missing: Vec<&str> = names.iter().filter(|(_, v)| v.is_empty()).map(|(n, _)| *n).collect();
        if missing.len() == names.len() && self.github_app_id == 0 && self.github_installation_id == 0 {
            return Ok(None);
        }
        if !missing.is_empty() {
            return Err(format!("the credentials name some sources but not {missing:?}"));
        }
        let shapes = [
            ("wif_provider", &self.wif_provider, ["projects/", "/workloadIdentityPools/", "/providers/"]),
            ("github_app_key", &self.github_app_key, ["projects/", "/cryptoKeys/", "/cryptoKeyVersions/"]),
            ("gitlab_token_secret", &self.gitlab_token_secret, ["projects/", "/secrets/", "/versions/"]),
        ];
        for (name, value, parts) in shapes {
            let shaped = value.starts_with(parts[0]) && parts[1..].iter().all(|p| value.contains(p));
            if !shaped || value.contains("//") || value.ends_with('/') || !is_name(value) {
                return Err(format!("{name}: not a resource name of its kind"));
            }
        }
        let version = self.gitlab_token_secret.rsplit('/').next().unwrap_or("");
        if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit()) {
            return Err("gitlab_token_secret: name its version by number, not latest".to_string());
        }
        if !self.service_account.contains('@') || !is_name(&self.service_account) {
            return Err("service_account: not a service account's email".to_string());
        }
        if self.github_app_id <= 0 || self.github_installation_id <= 0 {
            return Err("github_app_id, github_installation_id: the App's ids are needed".to_string());
        }
        let wif_audience = if self.wif_audience.is_empty() {
            format!("//iam.googleapis.com/{}", self.wif_provider)
        } else {
            self.wif_audience.clone()
        };
        Ok(Some(Sources { wif_audience, ..self }))
    }
}

// A name that may go in a URL's path as it is.
fn is_name(text: &str) -> bool {
    !text.contains("..") && text.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@/".contains(c))
}

// The service's own identity, for an off-cluster audience: the generated
// ServiceManager's in the binary.
#[async_trait::async_trait]
pub trait ExternalIdentity: Send + Sync {
    // A fresh kernel-signed token for `audience`; never cached.
    async fn token_for_external(&self, audience: &str) -> Result<String, Error>;
}

#[derive(Debug, Clone)]
pub struct Endpoints {
    pub sts: String,
    pub iam_credentials: String,
    pub kms: String,
    pub secret_manager: String,
    pub github: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            sts: STS.to_string(),
            iam_credentials: IAM_CREDENTIALS.to_string(),
            kms: KMS.to_string(),
            secret_manager: SECRET_MANAGER.to_string(),
            github: crate::GITHUB_API.to_string(),
        }
    }
}

#[derive(Default)]
struct Cache(Mutex<Option<(String, i64)>>);

impl Cache {
    fn get(&self) -> Option<String> {
        self.0.lock().unwrap().as_ref().filter(|(_, until)| now() < *until).map(|(t, _)| t.clone())
    }

    fn put(&self, token: &str, until: i64) {
        *self.0.lock().unwrap() = Some((token.to_string(), until));
    }

    fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }
}

pub struct GcpCredentials {
    identity: Arc<dyn ExternalIdentity>,
    endpoints: Endpoints,
    http: reqwest::Client,
    sources: RwLock<Option<Sources>>,
    google: Cache,
    github: Cache,
    gitlab: Cache,
}

impl GcpCredentials {
    // Credentials with no sources yet: every token fails until Config names them.
    pub fn new(identity: Arc<dyn ExternalIdentity>, endpoints: Endpoints) -> Self {
        GcpCredentials {
            identity,
            endpoints,
            http: reqwest::Client::new(),
            sources: RwLock::default(),
            google: Cache::default(),
            github: Cache::default(),
            gitlab: Cache::default(),
        }
    }

    // Sets the sources Config names; a change drops every cached token.
    pub fn configure(&self, sources: Option<Sources>) {
        let mut current = self.sources.write().unwrap();
        if *current != sources {
            *current = sources;
            self.google.clear();
            self.github.clear();
            self.gitlab.clear();
        }
    }

    pub fn configured(&self) -> bool {
        self.sources.read().unwrap().is_some()
    }

    // The tacplus-reader App's installation token, read-only.
    pub fn github(self: &Arc<Self>) -> Arc<dyn Credential> {
        Arc::new(GithubApp(self.clone()))
    }

    // The GitLab read-only token.
    pub fn gitlab(self: &Arc<Self>) -> Arc<dyn Credential> {
        Arc::new(GitlabToken(self.clone()))
    }

    fn sources(&self) -> Result<Sources, Error> {
        self.sources.read().unwrap().clone().ok_or_else(|| Error("the credentials are not configured (Config)".into()))
    }

    async fn call(&self, what: &str, request: reqwest::RequestBuilder) -> Result<Value, Error> {
        let response = request
            .header("User-Agent", "onscreen")
            .send()
            .await
            .map_err(|e| Error(format!("{what}: {}", e.without_url())))?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error(format!("{what}: {status}")));
        }
        response.json().await.map_err(|e| Error(format!("{what}: the answer is not JSON: {}", e.without_url())))
    }

    // The service account's access token: the service's external token through STS,
    // then the account's.
    async fn google_token(&self, sources: &Sources) -> Result<String, Error> {
        if let Some(token) = self.google.get() {
            return Ok(token);
        }
        let external = self.identity.token_for_external(&sources.wif_audience).await?;
        let audience = format!("//iam.googleapis.com/{}", sources.wif_provider);
        let exchange = [
            ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
            ("audience", audience.as_str()),
            ("scope", CLOUD_PLATFORM),
            ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
            ("subject_token", external.as_str()),
            ("subject_token_type", "urn:ietf:params:oauth:token-type:jwt"),
        ];
        // trace: unrelated: the token is cached and shared by every poll.
        let request = self.http.post(format!("{}/v1/token", self.endpoints.sts)).form(&exchange);
        let federated = self.call("sts", request).await?;
        let federated = federated["access_token"].as_str().ok_or_else(|| Error("sts: no access_token".into()))?;
        let url = format!(
            "{}/v1/projects/-/serviceAccounts/{}:generateAccessToken",
            self.endpoints.iam_credentials, sources.service_account
        );
        let body = json!({"scope": [CLOUD_PLATFORM], "lifetime": "3600s"});
        // trace: unrelated: the token is cached and shared by every poll.
        let account = self.call("iamcredentials", self.http.post(url).bearer_auth(federated).json(&body)).await?;
        let token = account["accessToken"].as_str().ok_or_else(|| Error("iamcredentials: no accessToken".into()))?;
        self.google.put(token, now() + 3600 - RENEW_BEFORE);
        Ok(token.to_string())
    }

    // The App's JWT (RS256), signed by KMS with the App's key: GitHub's ten minutes
    // at most, its clock allowed a minute.
    async fn app_jwt(&self, sources: &Sources) -> Result<String, Error> {
        let now = now();
        let header = json!({"alg": "RS256", "typ": "JWT"});
        let claims = json!({"iat": now - 60, "exp": now + 540, "iss": sources.github_app_id.to_string()});
        let signing_input =
            format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
        let digest = STANDARD.encode(&Sha256::digest(signing_input.as_bytes())[..]);
        let google = self.google_token(sources).await?;
        let url = format!("{}/v1/{}:asymmetricSign", self.endpoints.kms, sources.github_app_key);
        let body = json!({"digest": {"sha256": digest}});
        // trace: unrelated: the token it signs for is cached and shared by every poll.
        let signed = self.call("kms", self.http.post(url).bearer_auth(google).json(&body)).await?;
        let signature = signed["signature"]
            .as_str()
            .and_then(|s| STANDARD.decode(s).ok())
            .ok_or_else(|| Error("kms: no signature".into()))?;
        Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    async fn installation_token(&self) -> Result<String, Error> {
        if let Some(token) = self.github.get() {
            return Ok(token);
        }
        let sources = self.sources()?;
        let jwt = self.app_jwt(&sources).await?;
        let url = format!("{}/app/installations/{}/access_tokens", self.endpoints.github, sources.github_installation_id);
        // Read only, whatever the App was granted: the token carries these alone.
        let body = json!({"permissions": {"metadata": "read", "issues": "read", "pull_requests": "read", "contents": "read"}});
        let request = self
            .http
            .post(url)
            .bearer_auth(jwt)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .json(&body);
        // trace: unrelated: the token is cached and shared by every poll.
        let installation = self.call("github app", request).await?;
        let token = installation["token"].as_str().ok_or_else(|| Error("github app: no installation token".into()))?;
        // An installation token lives an hour.
        self.github.put(token, now() + 3600 - RENEW_BEFORE);
        Ok(token.to_string())
    }

    async fn gitlab_token(&self) -> Result<String, Error> {
        if let Some(token) = self.gitlab.get() {
            return Ok(token);
        }
        let sources = self.sources()?;
        let google = self.google_token(&sources).await?;
        let url = format!("{}/v1/{}:access", self.endpoints.secret_manager, sources.gitlab_token_secret);
        // trace: unrelated: the token is cached and shared by every poll.
        let secret = self.call("secretmanager", self.http.get(url).bearer_auth(google)).await?;
        let token = secret["payload"]["data"]
            .as_str()
            .and_then(|d| STANDARD.decode(d).ok())
            .and_then(|d| String::from_utf8(d).ok())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| Error("secretmanager: the secret holds no token".into()))?;
        self.gitlab.put(&token, now() + SECRET_FOR);
        Ok(token)
    }
}

struct GithubApp(Arc<GcpCredentials>);

#[async_trait::async_trait]
impl Credential for GithubApp {
    async fn header(&self) -> Result<(String, String), Error> {
        Ok(("Authorization".into(), format!("Bearer {}", self.0.installation_token().await?)))
    }
}

struct GitlabToken(Arc<GcpCredentials>);

#[async_trait::async_trait]
impl Credential for GitlabToken {
    async fn header(&self) -> Result<(String, String), Error> {
        Ok(("PRIVATE-TOKEN".into(), self.0.gitlab_token().await?))
    }
}

// The pod's own service account token (projected, rotated by the kubelet: read at
// each request), bound to the read-only Role.
pub struct ServiceAccount {
    pub token_path: String,
}

pub const SERVICE_ACCOUNT_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

#[async_trait::async_trait]
impl Credential for ServiceAccount {
    async fn header(&self) -> Result<(String, String), Error> {
        let token = std::fs::read_to_string(&self.token_path)
            .map_err(|e| Error(format!("the service account token {}: {e}", self.token_path)))?;
        Ok(("Authorization".into(), format!("Bearer {}", token.trim())))
    }
}

// The client for the cluster's API server: the Mozilla roots and the cluster's CA.
pub fn cluster_client(ca_path: &str) -> Result<reqwest::Client, Error> {
    let pem = std::fs::read(ca_path).map_err(|e| Error(format!("the cluster CA {ca_path}: {e}")))?;
    let ca = reqwest::Certificate::from_pem(&pem).map_err(|e| Error(format!("the cluster CA {ca_path}: {e}")))?;
    reqwest::Client::builder()
        .add_root_certificate(ca)
        .build()
        .map_err(|e| Error(format!("the cluster client: {e}")))
}
