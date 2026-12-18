//! Requests to a forge's API: answers kept by ETag, so asking again costs nothing when nothing changed, and waits on
//! rate limits.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{ETAG, HeaderMap, IF_NONE_MATCH, LINK, RETRY_AFTER};
use reqwest::{Method, StatusCode, Url};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::error::{AppError, AppResult};

const TIMEOUT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(20);
const KEPT_ANSWERS: usize = 200;

/// Answers by account and address, with the ETag they came with.
#[derive(Default)]
pub struct Kept {
    answers: Mutex<HashMap<String, (String, Value, Option<String>)>>,
}

pub struct Failure {
    pub status: StatusCode,
    pub message: Option<String>,
    /// When a rate limit ends, Unix seconds.
    pub reset: Option<i64>,
}

pub struct Client {
    http: reqwest::Client,
    token: Mutex<Option<Zeroizing<String>>>,
    /// Which account's answers these are, and whose token is refreshed when it's turned down.
    owner: String,
    user_agent: &'static str,
}

pub struct Page {
    pub body: Value,
    pub next: Option<String>,
}

pub struct Polled {
    pub unchanged: bool,
    pub body: Value,
    pub wait: Option<Duration>,
    pub last_modified: Option<String>,
}

fn next_link(headers: &HeaderMap) -> Option<String> {
    let link = headers.get(LINK)?.to_str().ok()?;
    link.split(',').find(|part| part.contains("rel=\"next\"")).and_then(|part| Some(part.split_once('<')?.1.split_once('>')?.0.to_string()))
}

fn header_number(headers: &HeaderMap, name: &str) -> Option<i64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

impl Client {
    pub fn new(token: Option<Zeroizing<String>>, owner: String, user_agent: &'static str) -> AppResult<Self> {
        let http = reqwest::Client::builder().timeout(TIMEOUT).build().map_err(|error| AppError::general(error.to_string()))?;
        Ok(Self { http, token: Mutex::new(token), owner, user_agent })
    }

    fn token(&self) -> Option<Zeroizing<String>> {
        self.token.lock().ok().and_then(|token| token.clone())
    }

    /// After a 401: whether the account has a new token to try with.
    async fn refreshed(&self, used: &Option<Zeroizing<String>>) -> bool {
        let (Some(used), false) = (used, self.owner.is_empty()) else { return false };
        let Some(fresh) = super::accounts::refreshed(&self.owner, used).await else { return false };
        self.token.lock().map(|mut token| *token = Some(fresh)).is_ok()
    }

    /// One page, from the kept answers when the forge says nothing changed.
    pub async fn send(&self, kept: &Kept, method: Method, url: &str, body: Option<&Value>) -> Result<Page, Failure> {
        let key = format!("{}\n{url}", self.owner);
        let cached = (method == Method::GET).then(|| kept.answers.lock().ok().and_then(|answers| answers.get(&key).cloned())).flatten();
        let mut waited = false;
        let mut retried = false;
        loop {
            let mut request = self.http.request(method.clone(), url).header("Accept", "application/vnd.github+json").header("User-Agent", self.user_agent);
            let token = self.token();
            if let Some(token) = &token {
                request = request.bearer_auth(token.as_str());
            }
            if let Some((etag, ..)) = &cached {
                request = request.header(IF_NONE_MATCH, etag);
            }
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await.map_err(|error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None })?;
            let status = response.status();
            let headers = response.headers().clone();
            if status == StatusCode::NOT_MODIFIED
                && let Some((_, body, next)) = cached.clone()
            {
                return Ok(Page { body, next });
            }
            if status == StatusCode::UNAUTHORIZED && !retried && self.refreshed(&token).await {
                retried = true;
                continue;
            }
            let limited = status == StatusCode::TOO_MANY_REQUESTS || (status == StatusCode::FORBIDDEN && (header_number(&headers, "x-ratelimit-remaining") == Some(0) || headers.contains_key(RETRY_AFTER)));
            if limited {
                let retry = header_number(&headers, RETRY_AFTER.as_str()).map(|seconds| Duration::from_secs(seconds.max(0) as u64));
                if !waited && let Some(retry) = retry.filter(|retry| *retry <= LONGEST_WAIT) {
                    waited = true;
                    tokio::time::sleep(retry).await;
                    continue;
                }
                let reset = header_number(&headers, "x-ratelimit-reset").or_else(|| retry.map(|retry| chrono_now() + retry.as_secs() as i64));
                return Err(Failure { status: StatusCode::TOO_MANY_REQUESTS, message: None, reset });
            }
            let text = response.text().await.unwrap_or_default();
            let parsed: Value = if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) };
            if !status.is_success() {
                let message = parsed.get("message").and_then(Value::as_str).map(str::to_string);
                return Err(Failure { status, message, reset: None });
            }
            let next = next_link(&headers);
            if method == Method::GET
                && let Some(etag) = headers.get(ETAG).and_then(|etag| etag.to_str().ok())
                && let Ok(mut answers) = kept.answers.lock()
            {
                if answers.len() >= KEPT_ANSWERS {
                    answers.clear();
                }
                answers.insert(key, (etag.to_string(), parsed.clone(), next.clone()));
            }
            return Ok(Page { body: parsed, next });
        }
    }

    /// Every page of a list, up to `pages` of them.
    pub async fn all(&self, kept: &Kept, url: &str, pages: usize) -> Result<Vec<Value>, Failure> {
        let mut found = Vec::new();
        let mut url = Some(url.to_string());
        for _ in 0..pages {
            let Some(current) = url.take() else { break };
            let page = self.send(kept, Method::GET, &current, None).await?;
            if let Value::Array(items) = page.body {
                found.extend(items);
            }
            url = page.next;
        }
        Ok(found)
    }

    fn request(&self, method: Method, url: &str, with_token: bool) -> reqwest::RequestBuilder {
        let request = self.http.request(method, url).header("User-Agent", self.user_agent);
        match self.token() {
            Some(token) if with_token => request.bearer_auth(token.as_str()),
            _ => request,
        }
    }

    async fn failure(response: reqwest::Response) -> Failure {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let message = serde_json::from_str::<Value>(&text).ok().and_then(|parsed| parsed.get("message").and_then(Value::as_str).map(str::to_string));
        Failure { status, message, reset: None }
    }

    /// A GraphQL query. Errors in the answer count as a failure, with the first one's message.
    pub async fn graphql(&self, url: &str, query: &str, variables: Value) -> Result<Value, Failure> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let page = self.send(&Kept::default(), Method::POST, url, Some(&body)).await?;
        if let Some(first) = page.body.get("errors").and_then(Value::as_array).and_then(|errors| errors.first()) {
            let message = first.get("message").and_then(Value::as_str).unwrap_or("The forge refused the query").to_string();
            let status = match first.get("type").and_then(Value::as_str) {
                Some("NOT_FOUND") => StatusCode::NOT_FOUND,
                Some("FORBIDDEN") => StatusCode::FORBIDDEN,
                Some("RATE_LIMITED") => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            return Err(Failure { status, message: Some(message), reset: None });
        }
        Ok(page.body.get("data").cloned().unwrap_or(Value::Null))
    }

    /// Text that may be large, like a job's log, following redirects. Past `limit` bytes only the end is kept.
    pub async fn text(&self, url: &str, limit: usize) -> Result<(String, bool), Failure> {
        let response = self.request(Method::GET, url, true).send().await.map_err(|error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None })?;
        if !response.status().is_success() {
            return Err(Self::failure(response).await);
        }
        let bytes = response.bytes().await.map_err(|error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None })?;
        let cut = bytes.len() > limit;
        let kept = if cut { &bytes[bytes.len() - limit..] } else { &bytes[..] };
        Ok((String::from_utf8_lossy(kept).into_owned(), cut))
    }

    /// A large answer to read as it comes, following redirects, which keep the token only on the same host. Only
    /// silence is limited, so a big file can take as long as it needs.
    pub async fn stream(&self, url: &str) -> Result<reqwest::Response, Failure> {
        let unreachable = |error: reqwest::Error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None };
        let http = reqwest::Client::builder().read_timeout(TIMEOUT).build().map_err(unreachable)?;
        let mut request = http.get(url).header("User-Agent", self.user_agent);
        if let Some(token) = self.token() {
            request = request.bearer_auth(token.as_str());
        }
        let response = request.send().await.map_err(unreachable)?;
        if !response.status().is_success() {
            return Err(Self::failure(response).await);
        }
        Ok(response)
    }

    /// A picture's type and bytes, up to `limit`. The token only goes along with `with_token`.
    pub async fn bytes(&self, url: &str, with_token: bool, limit: usize) -> Result<Option<(String, Vec<u8>)>, Failure> {
        let response = self.request(Method::GET, url, with_token).send().await.map_err(|error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None })?;
        if !response.status().is_success() {
            return Err(Self::failure(response).await);
        }
        let kind = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|kind| kind.to_str().ok()).unwrap_or_default().split(';').next().unwrap_or_default().trim().to_lowercase();
        if !kind.starts_with("image/") || response.content_length().is_some_and(|length| length as usize > limit) {
            return Ok(None);
        }
        let bytes = response.bytes().await.map_err(|error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None })?;
        Ok((bytes.len() <= limit).then(|| (kind, bytes.to_vec())))
    }

    /// A list asked with `If-Modified-Since`, which gives back when to ask again and the value to send next time.
    pub async fn poll(&self, url: &str, since: Option<&str>) -> Result<Polled, Failure> {
        let mut request = self.request(Method::GET, url, true).header("Accept", "application/vnd.github+json");
        if let Some(since) = since {
            request = request.header(reqwest::header::IF_MODIFIED_SINCE, since);
        }
        let response = request.send().await.map_err(|error| Failure { status: StatusCode::BAD_GATEWAY, message: Some(error.without_url().to_string()), reset: None })?;
        let headers = response.headers().clone();
        let wait = header_number(&headers, "x-poll-interval").map(|seconds| Duration::from_secs(seconds.max(0) as u64));
        let last_modified = headers.get(reqwest::header::LAST_MODIFIED).and_then(|value| value.to_str().ok()).map(str::to_string);
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(Polled { unchanged: true, body: Value::Null, wait, last_modified });
        }
        if !response.status().is_success() {
            return Err(Self::failure(response).await);
        }
        let body = response.json::<Value>().await.unwrap_or(Value::Null);
        Ok(Polled { unchanged: false, body, wait, last_modified })
    }

    pub async fn post_form(&self, url: Url) -> AppResult<Value> {
        let response = self
            .http
            .post(url)
            .header("Accept", "application/json")
            .header("User-Agent", self.user_agent)
            .send()
            .await
            .map_err(|error| AppError::general(format!("Couldn't reach the sign-in page: {}", error.without_url())))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() && parsed.get("error").is_none() {
            return Err(AppError::general(format!("Signing in failed with HTTP {status}")));
        }
        Ok(parsed)
    }
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or_default()
}
