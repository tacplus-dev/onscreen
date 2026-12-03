// The platform's credentials against fakes of STS, IAM Credentials, KMS, Secret
// Manager and GitHub: the service's external token becomes the service account's,
// KMS signs the App's JWT, GitHub's installation token is asked for read-only, the
// GitLab token is read by version, and each is cached.

mod fake;

use std::sync::Arc;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use fake::{Answer, Api, Seen};
use onscreen_poll::credentials::{Endpoints, ExternalIdentity, GcpCredentials, Sources};
use onscreen_poll::http::Error;
use serde_json::{json, Value};

struct Kernel;

#[async_trait::async_trait]
impl ExternalIdentity for Kernel {
    async fn token_for_external(&self, audience: &str) -> Result<String, Error> {
        Ok(format!("kernel-token-for:{audience}"))
    }
}

fn sources() -> Sources {
    Sources {
        wif_provider: "projects/1038314073791/locations/global/workloadIdentityPools/tacplus/providers/kernel".into(),
        wif_audience: String::new(),
        service_account: "onscreen-reader@tacplus-ci.iam.gserviceaccount.com".into(),
        github_app_key: "projects/tacplus-ci/locations/global/keyRings/github/cryptoKeys/tacplus-reader/cryptoKeyVersions/1"
            .into(),
        github_app_id: 2219021,
        github_installation_id: 95553311,
        gitlab_token_secret: "projects/tacplus-ci/secrets/onscreen-gitlab-reader/versions/3".into(),
    }
}

fn answer(seen: &Seen) -> Answer {
    let body = if seen.path == "/v1/token" {
        json!({"access_token": "federated", "token_type": "Bearer"})
    } else if seen.path.ends_with(":generateAccessToken") {
        json!({"accessToken": "service-account", "expireTime": "2026-11-30T21:00:00Z"})
    } else if seen.path.ends_with(":asymmetricSign") {
        json!({"signature": STANDARD.encode(b"kms-signature")})
    } else if seen.path == "/app/installations/95553311/access_tokens" {
        json!({"token": "installation", "expires_at": "2026-11-30T21:00:00Z"})
    } else if seen.path.ends_with(":access") {
        json!({"payload": {"data": STANDARD.encode(b"glpat-reader\n")}})
    } else {
        return Answer::status(404);
    };
    Answer::json(body.to_string())
}

async fn credentials(api: &Api) -> Arc<GcpCredentials> {
    let e = Endpoints {
        sts: api.base.clone(),
        iam_credentials: api.base.clone(),
        kms: api.base.clone(),
        secret_manager: api.base.clone(),
        github: api.base.clone(),
    };
    let c = Arc::new(GcpCredentials::new(Arc::new(Kernel), e));
    c.configure(sources().check().unwrap());
    c
}

#[tokio::test]
async fn githubs_token_is_the_apps_installation_token_asked_for_read_only() {
    let api = Api::start(answer).await;
    let c = credentials(&api).await;
    let (name, value) = c.github().header().await.unwrap();
    assert_eq!((name.as_str(), value.as_str()), ("Authorization", "Bearer installation"));

    let seen = api.seen();
    let sts = seen.iter().find(|s| s.path == "/v1/token").unwrap();
    assert!(sts.body.contains("subject_token=kernel-token-for%3A%2F%2Fiam.googleapis.com%2Fprojects%2F1038314073791"), "{}", sts.body);
    let account = seen.iter().find(|s| s.path.ends_with(":generateAccessToken")).unwrap();
    assert_eq!(account.path, "/v1/projects/-/serviceAccounts/onscreen-reader@tacplus-ci.iam.gserviceaccount.com:generateAccessToken");
    assert_eq!(account.authorization, "Bearer federated");
    let sign = seen.iter().find(|s| s.path.ends_with(":asymmetricSign")).unwrap();
    assert_eq!(sign.authorization, "Bearer service-account");

    let install = seen.iter().find(|s| s.path.ends_with("/access_tokens")).unwrap();
    // The JWT KMS signed: the App is its issuer, the signature KMS's.
    let jwt = install.authorization.strip_prefix("Bearer ").unwrap();
    let parts: Vec<&str> = jwt.split('.').collect();
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert_eq!(claims["iss"], "2219021");
    assert_eq!(URL_SAFE_NO_PAD.decode(parts[2]).unwrap(), b"kms-signature");
    let asked: Value = serde_json::from_str(&install.body).unwrap();
    let permissions = asked["permissions"].as_object().unwrap();
    assert!(!permissions.is_empty());
    assert!(permissions.values().all(|v| v == "read"), "{permissions:?}");
}

#[tokio::test]
async fn gitlabs_token_is_read_from_secret_manager_by_version() {
    let api = Api::start(answer).await;
    let c = credentials(&api).await;
    let (name, value) = c.gitlab().header().await.unwrap();
    assert_eq!((name.as_str(), value.as_str()), ("PRIVATE-TOKEN", "glpat-reader"));
    let read = api.seen().into_iter().find(|s| s.path.ends_with(":access")).unwrap();
    assert_eq!(read.method, "GET");
    assert_eq!(read.path, "/v1/projects/tacplus-ci/secrets/onscreen-gitlab-reader/versions/3:access");
}

#[tokio::test]
async fn each_token_is_cached_and_shared() {
    let api = Api::start(answer).await;
    let c = credentials(&api).await;
    c.github().header().await.unwrap();
    c.gitlab().header().await.unwrap();
    let once = api.seen().len();
    c.github().header().await.unwrap();
    c.gitlab().header().await.unwrap();
    assert_eq!(api.seen().len(), once);
    // One service account token for both.
    assert_eq!(api.seen().iter().filter(|s| s.path == "/v1/token").count(), 1);
}

#[tokio::test]
async fn unconfigured_credentials_fail_and_call_nothing() {
    let api = Api::start(answer).await;
    let c = Arc::new(GcpCredentials::new(Arc::new(Kernel), Endpoints::default()));
    assert!(!c.configured());
    let err = c.github().header().await.unwrap_err();
    assert!(err.0.contains("not configured"), "{err}");
    assert!(api.seen().is_empty());
}

#[test]
fn config_names_all_the_sources_or_none() {
    assert_eq!(Sources::default().check(), Ok(None));
    let all = sources().check().unwrap().unwrap();
    assert_eq!(all.wif_audience, format!("//iam.googleapis.com/{}", sources().wif_provider));

    let some = Sources { gitlab_token_secret: String::new(), ..sources() };
    assert!(some.check().unwrap_err().contains("gitlab_token_secret"));
    let latest = Sources { gitlab_token_secret: "projects/p/secrets/s/versions/latest".into(), ..sources() };
    assert!(latest.check().unwrap_err().contains("by number"));
    let bad = Sources { github_app_key: "projects/p/../keys".into(), ..sources() };
    assert!(bad.check().is_err());
    let no_app = Sources { github_app_id: 0, ..sources() };
    assert!(no_app.check().is_err());
}
