// GET of a JSON API, read-only: every page of a list (the `Link: rel="next"` chain),
// with conditional requests, so a page GitHub answers 304 is the one read before
// and costs nothing of the hour's rate limit.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

// A source's credential: the header each request carries. Read-only by scope.
#[async_trait::async_trait]
pub trait Credential: Send + Sync {
    async fn header(&self) -> Result<(String, String), Error>;
}

// The rate limit GitHub reported on the last answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RateLimit {
    pub remaining: i64,
    // Unix seconds.
    pub reset: i64,
}

#[derive(Clone)]
struct Cached {
    etag: String,
    body: Value,
    next: Option<String>,
}

pub struct Http {
    client: reqwest::Client,
    cache: Mutex<HashMap<String, Cached>>,
    rate: Mutex<Option<RateLimit>>,
}

impl Http {
    pub fn new(client: reqwest::Client) -> Http {
        Http { client, cache: Mutex::new(HashMap::new()), rate: Mutex::new(None) }
    }

    pub fn rate_limit(&self) -> Option<RateLimit> {
        *self.rate.lock().unwrap()
    }

    // Every page of a list, concatenated, following `Link: <...>; rel="next"`.
    pub async fn list(&self, url: &str, cred: &dyn Credential) -> Result<Vec<Value>, Error> {
        let mut out = Vec::new();
        let mut next = Some(url.to_string());
        let mut pages = 0;
        while let Some(url) = next {
            pages += 1;
            if pages > 50 {
                return Err(Error(format!("GET {url}: more than 50 pages")));
            }
            let (body, more) = self.page(&url, cred).await?;
            match body {
                Value::Array(items) => out.extend(items),
                other => return Err(Error(format!("GET {url}: not a list: {}", kind(&other)))),
            }
            next = more;
        }
        Ok(out)
    }

    // One JSON document (a Kubernetes list is one object, its `items` inside).
    pub async fn get(&self, url: &str, cred: &dyn Credential) -> Result<Value, Error> {
        Ok(self.page(url, cred).await?.0)
    }

    async fn page(&self, url: &str, cred: &dyn Credential) -> Result<(Value, Option<String>), Error> {
        let (name, value) = cred.header().await?;
        let mut req = self
            .client
            .get(url)
            .header(name, value)
            .header("Accept", "application/json")
            .header("User-Agent", "onscreen");
        let cached = self.cache.lock().unwrap().get(url).cloned();
        if let Some(c) = &cached {
            req = req.header("If-None-Match", c.etag.clone());
        }
        let resp = req.send().await.map_err(|e| Error(format!("GET {url}: {e}")))?;
        let headers = resp.headers().clone();
        let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        if let (Some(remaining), Some(reset)) = (header("x-ratelimit-remaining"), header("x-ratelimit-reset")) {
            if let (Ok(remaining), Ok(reset)) = (remaining.parse(), reset.parse()) {
                *self.rate.lock().unwrap() = Some(RateLimit { remaining, reset });
            }
        }
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_MODIFIED {
            if let Some(c) = cached {
                return Ok((c.body, c.next));
            }
        }
        if !status.is_success() {
            return Err(Error(format!("GET {url}: {status}")));
        }
        let next = header("link").and_then(|l| next_link(&l));
        let body: Value = resp.json().await.map_err(|e| Error(format!("GET {url}: {e}")))?;
        if let Some(etag) = header("etag") {
            let c = Cached { etag, body: body.clone(), next: next.clone() };
            self.cache.lock().unwrap().insert(url.to_string(), c);
        }
        Ok((body, next))
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Object(_) => "an object",
        Value::String(_) => "a string",
        _ => "a scalar",
    }
}

// `<https://api.github.com/...&page=2>; rel="next", <...>; rel="last"`.
fn next_link(link: &str) -> Option<String> {
    link.split(',').find_map(|part| {
        let (url, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|p| p.trim() == "rel=\"next\"")
            .then(|| url.trim().trim_start_matches('<').trim_end_matches('>').to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::next_link;

    #[test]
    fn the_next_link_of_githubs_and_gitlabs_link_header() {
        let l = r#"<https://api.github.com/repositories/1/issues?page=2>; rel="next", <https://api.github.com/repositories/1/issues?page=5>; rel="last""#;
        assert_eq!(next_link(l).as_deref(), Some("https://api.github.com/repositories/1/issues?page=2"));
        let last = r#"<https://api.github.com/repositories/1/issues?page=1>; rel="prev""#;
        assert_eq!(next_link(last), None);
    }
}
