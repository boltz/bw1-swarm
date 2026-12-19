//! The contributor's side: talks to the coordinator and runs sweeps in the contributor's checkout.

use crate::job::Job;
use crate::variant::{self, Variant};
use serde_json::{json, Value};
use std::time::Duration;

pub const URL_VARIABLE: &str = "SWARM_URL";
pub const TOKEN_VARIABLE: &str = "SWARM_TOKEN";
pub const PLAIN_HTTP_VARIABLE: &str = "SWARM_ALLOW_PLAIN_HTTP";
pub const DEFAULT_URL: &str = "http://127.0.0.1:8787";
pub const REQUEST_SECONDS: u64 = 60;
const LOCAL_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

/// Why a token must not be sent to this address, if it must not.
pub fn url_problem(url: &str, allow_plain_http: bool) -> Option<String> {
    if url.starts_with("https://") {
        return None;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return Some(format!("{URL_VARIABLE} must start with https:// or http://"));
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority.rsplit_once(':').map_or(authority, |(host, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            host
        } else {
            authority
        }
    });
    if LOCAL_HOSTS.contains(&host) || allow_plain_http {
        None
    } else {
        Some(format!(
            "{url} is plain HTTP on another machine, so the token would cross the network unencrypted; \
             use https, or set {PLAIN_HTTP_VARIABLE}=1 on a network you trust"
        ))
    }
}

pub fn request_body(tool: &str, arguments: &Value) -> String {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })
        .to_string()
}

/// The tool's answer out of the coordinator's reply, or what it said went wrong.
pub fn parse_answer(reply: &str) -> Result<Value, String> {
    let reply: Value = serde_json::from_str(reply).map_err(|_| "the coordinator's reply is not JSON".to_string())?;
    if let Some(message) = reply.pointer("/error/message").and_then(Value::as_str) {
        return Err(message.to_string());
    }
    let text = reply.pointer("/result/content/0/text").and_then(Value::as_str).ok_or("the coordinator's reply has no result")?;
    if reply.pointer("/result/isError").and_then(Value::as_bool).unwrap_or(false) {
        return Err(text.to_string());
    }
    serde_json::from_str(text).map_err(|_| "the coordinator's result is not JSON".to_string())
}

pub struct Client {
    url: String,
    token: String,
}

impl Client {
    pub fn new(url: &str, token: &str, allow_plain_http: bool) -> Result<Self, String> {
        let url = url.trim_end_matches('/');
        if let Some(problem) = url_problem(url, allow_plain_http) {
            return Err(problem);
        }
        if token.is_empty() {
            return Err(format!("set {TOKEN_VARIABLE} to the token the maintainer gave you"));
        }
        Ok(Client { url: url.to_string(), token: token.to_string() })
    }

    pub fn call(&self, tool: &str, arguments: &Value) -> Result<Value, String> {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(REQUEST_SECONDS)).redirects(0).build();
        let sent = agent
            .post(&format!("{}/mcp", self.url))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Content-Type", "application/json")
            .send_string(&request_body(tool, arguments));
        match sent {
            Ok(response) => parse_answer(&response.into_string().map_err(|e| e.to_string())?),
            Err(ureq::Error::Status(401, _)) => Err("the coordinator refused the token".to_string()),
            Err(ureq::Error::Status(code, _)) => Err(format!("the coordinator answered HTTP {code}")),
            Err(ureq::Error::Transport(e)) => Err(format!("cannot reach {}: {}", self.url, e.kind())),
        }
    }

    pub fn jobs(&self) -> Result<Vec<Job>, String> {
        let answer = self.call("list_jobs", &json!({}))?;
        serde_json::from_value(answer.get("jobs").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("unreadable job list: {e}"))
    }

    /// The listed jobs in the maintainer's order, each with what the coordinator says about its steering.
    pub fn listing(&self) -> Result<Vec<(Job, Value)>, String> {
        let answer = self.call("list_jobs", &json!({}))?;
        let jobs: Vec<Job> = serde_json::from_value(answer.get("jobs").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("unreadable job list: {e}"))?;
        Ok(jobs
            .into_iter()
            .map(|job| {
                let direction = answer.pointer(&format!("/direction/{}", job.id)).cloned().unwrap_or(Value::Null);
                (job, direction)
            })
            .collect())
    }

    pub fn job(&self, id: &str) -> Result<Job, String> {
        self.jobs()?.into_iter().find(|job| job.id == id).ok_or(format!("no job {id:?}; run `swarm jobs`"))
    }

    /// The variants of a list nobody has tried on the job yet.
    pub fn untried(&self, job: &str, variants: &[Variant]) -> Result<Vec<Variant>, String> {
        let hashes: Vec<String> = variants.iter().map(|item| variant::edit_hash(&item.edits)).collect();
        let answer = self.call("filter_untried", &json!({ "job": job, "edit_hashes": hashes }))?;
        let untried: Vec<String> = serde_json::from_value(answer.get("untried").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("unreadable answer: {e}"))?;
        Ok(variants.iter().zip(&hashes).filter(|(_, hash)| untried.contains(hash)).map(|(item, _)| item.clone()).collect())
    }
}

/// One line on a job's steering, from the `direction` the coordinator sends with it.
pub fn direction_line(direction: &Value) -> String {
    let text = |name: &str| direction.get(name).and_then(Value::as_str).unwrap_or("open").to_string();
    let number = |name: &str| direction.get(name).and_then(Value::as_u64).unwrap_or(0);
    let assigned: Vec<&str> =
        direction.get("assigned").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let left = direction.get("functions_left").and_then(Value::as_array).map_or(0, Vec::len);
    let who = match (assigned.is_empty(), direction.get("yours").and_then(Value::as_bool).unwrap_or(true)) {
        (true, _) => "anyone".to_string(),
        (false, true) => format!("assigned to you ({})", assigned.join(", ")),
        (false, false) => format!("assigned to {}, not you", assigned.join(", ")),
    };
    format!("{}, priority {}, {who}, {left} function(s) and {} variant(s) of budget left", text("state"), number("priority"), number("budget_left"))
}

/// The local sweep, run in the contributor's checkout.
pub fn sweep_command(job: &Job, variants_path: &str, jobs: u32) -> Vec<String> {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let mut command = vec![python.to_string(), "tools/variant-sweep.py".into(), "--source".into(), job.source.clone()];
    for function in &job.functions {
        command.extend(["-f".into(), function.clone()]);
    }
    command.extend(["--variants".into(), variants_path.into(), "-j".into(), jobs.to_string()]);
    command
}

/// Reasons the contributor's checkout would give numbers the verifier will not reproduce.
pub fn checkout_problems(head: &str, status: &str, job: &Job) -> Vec<String> {
    let mut problems = Vec::new();
    if head.trim() != job.base_commit {
        problems.push(format!("this checkout is at {} but the job is based on {}", head.trim(), job.base_commit));
    }
    let dirty = status.lines().filter(|line| !line.trim().is_empty()).count();
    if dirty > 0 {
        problems.push(format!("{dirty} file(s) under src or include have local changes; variants apply to the job's commit"));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_only_sent_over_tls_or_to_this_machine() {
        assert!(url_problem("https://swarm.example", false).is_none());
        assert!(url_problem("http://127.0.0.1:8787", false).is_none());
        assert!(url_problem("http://localhost:8787/", false).is_none());
        assert!(url_problem("http://192.0.2.10:8787", false).is_some());
        assert!(url_problem("http://192.0.2.10:8787", true).is_none());
        assert!(url_problem("http://127.0.0.1.evil.example", false).is_some());
        assert!(url_problem("ftp://x", true).is_some());
        assert!(Client::new("http://127.0.0.1:8787", "", false).is_err());
    }

    #[test]
    fn reads_results_and_refusals() {
        let ok = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"recorded\":2}"}],"isError":false}}"#;
        assert_eq!(parse_answer(ok).unwrap()["recorded"], 2);
        let refused = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"no such job"}],"isError":true}}"#;
        assert_eq!(parse_answer(refused).unwrap_err(), "no such job");
        let broken = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no such method"}}"#;
        assert_eq!(parse_answer(broken).unwrap_err(), "no such method");
        assert!(parse_answer("<html>").is_err());
    }

    #[test]
    fn a_jobs_steering_reads_as_one_line() {
        let direction = json!({ "state": "paused", "priority": 7, "assigned": ["alice"], "yours": false, "functions_left": ["a", "b"], "budget_left": 40 });
        assert_eq!(direction_line(&direction), "paused, priority 7, assigned to alice, not you, 2 function(s) and 40 variant(s) of budget left");
        assert!(direction_line(&Value::Null).starts_with("open, priority 0, anyone"));
    }

    #[test]
    fn asks_for_one_tool_call() {
        let body: Value = serde_json::from_str(&request_body("job_status", &json!({ "job": "tree-draw" }))).unwrap();
        assert_eq!(body["method"], "tools/call");
        assert_eq!(body["params"]["name"], "job_status");
        assert_eq!(body["params"]["arguments"]["job"], "tree-draw");
    }
}
