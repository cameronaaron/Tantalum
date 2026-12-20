//! Checks a Chromium NetLog for connections to Google.
//!
//! Run the app with a fresh profile and `--log-net-log=<file>`, then pass the
//! file to `tantalum-build netlog`. It fails if a Google host shows up that
//! `macos/netlog-allow.toml` doesn't explain. Hosts are read from any event's
//! parameters, and a log cut off by a crash is read up to its last event.

use serde::Deserialize;
use std::collections::BTreeMap;

/// The allowlist, relative to the repository.
pub const ALLOWLIST: &str = "macos/netlog-allow.toml";

#[derive(Debug, thiserror::Error)]
pub enum NetlogError {
    #[error("not a NetLog: {0}")]
    Format(String),
    #[error("{ALLOWLIST}: {0}")]
    Allowlist(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowed {
    /// An exact host, or `*.` and a domain for the domain and its subdomains.
    pub host: String,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowFile {
    #[serde(default, rename = "allow")]
    allow: Vec<Allowed>,
}

/// Parses `macos/netlog-allow.toml`.
///
/// # Errors
/// An entry without a reason, or a host pattern other than `name` or `*.name`.
pub fn parse_allowlist(text: &str) -> Result<Vec<Allowed>, NetlogError> {
    let file: AllowFile = toml::from_str(text).map_err(|e| NetlogError::Allowlist(e.to_string()))?;
    for a in &file.allow {
        let name = a.host.strip_prefix("*.").unwrap_or(&a.host);
        if name.is_empty() || name.contains('*') || !name.contains('.') || name != name.to_ascii_lowercase() {
            return Err(NetlogError::Allowlist(format!("{:?} is not a host or *.domain", a.host)));
        }
        if a.reason.trim().is_empty() {
            return Err(NetlogError::Allowlist(format!("{} gives no reason", a.host)));
        }
    }
    Ok(file.allow)
}

/// Whether `host` is Google's: one of its service, content and ad domains,
/// or `google.<tld>` in any country.
pub fn is_google(host: &str) -> bool {
    const DOMAINS: &[&str] = &[
        "google.com",
        "googleapis.com",
        "gstatic.com",
        "gvt1.com",
        "gvt2.com",
        "gvt3.com",
        "googleusercontent.com",
        "googlevideo.com",
        "ggpht.com",
        "youtube.com",
        "ytimg.com",
        "doubleclick.net",
        "googlesyndication.com",
        "googleadservices.com",
        "google-analytics.com",
        "googletagmanager.com",
        "googletagservices.com",
        "app-measurement.com",
        "withgoogle.com",
        "1e100.net",
        "chrome.com",
        "chromium.org",
        "android.com",
        "dns.google",
    ];
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if DOMAINS.iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) {
        return true;
    }
    // google.de, google.co.uk, www.google.com.au ...
    let labels: Vec<&str> = host.split('.').collect();
    labels.iter().enumerate().any(|(i, l)| {
        *l == "google" && {
            let tld = &labels[i + 1..];
            !tld.is_empty()
                && tld.len() <= 2
                && tld.iter().all(|t| t.len() <= 3 && t.chars().all(|c| c.is_ascii_alphabetic()))
        }
    })
}

/// Whether `pattern` (a host or `*.domain`) covers `host`.
pub fn matches(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(domain) => host == domain || host.ends_with(&format!(".{domain}")),
        None => host == pattern,
    }
}

/// The host in a URL or a `host[:port]`, `scheme://host:port` or
/// `[v6]:port` value; `None` for non-network schemes such as `chrome:` or
/// `data:`.
pub fn host_of(value: &str) -> Option<String> {
    let v = value.trim();
    let rest = match v.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
                return None;
            }
            rest
        }
        // `[v6]` or `[v6]:port`.
        None if v.starts_with('[') => v,
        // A bare IPv6 address.
        None if v.matches(':').count() >= 2 => {
            return v.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.').then(|| v.to_ascii_lowercase());
        }
        // `host:port`; anything else after one colon is a scheme (`data:`, `about:`).
        None if v.split_once(':').is_some_and(|(_, p)| !p.chars().all(|c| c.is_ascii_digit())) => return None,
        None => v,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_')))
        .then_some(host)
}

/// Reads a NetLog, tolerating a missing end.
///
/// # Errors
/// When the text is not a NetLog even after closing a cut-off event list.
pub fn parse(text: &str) -> Result<serde_json::Value, NetlogError> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        return check_shape(v);
    }
    // Cut off: keep complete events, close the list and the object.
    let events_at = text.find("\"events\"").ok_or_else(|| NetlogError::Format("no \"events\" list".into()))?;
    let mut cut = text.len();
    while cut > events_at {
        let head = text[..cut].trim_end().trim_end_matches(',');
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&format!("{head}]}}")) {
            return check_shape(v);
        }
        match text[..cut].rfind("\n{") {
            Some(i) if i > events_at => cut = i,
            _ => break,
        }
    }
    Err(NetlogError::Format("cannot be read, even as a cut-off log".into()))
}

fn check_shape(v: serde_json::Value) -> Result<serde_json::Value, NetlogError> {
    if v.get("events").is_some_and(serde_json::Value::is_array) {
        Ok(v)
    } else {
        Err(NetlogError::Format("no \"events\" list".into()))
    }
}

/// Every host named in the log's event parameters, with how many events
/// named it.
pub fn hosts(log: &serde_json::Value) -> BTreeMap<String, usize> {
    const KEYS: &[&str] = &["url", "original_url", "host", "hostname", "server_name"];
    fn walk(v: &serde_json::Value, found: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    match v {
                        serde_json::Value::String(s) if KEYS.contains(&k.as_str()) => {
                            found.extend(host_of(s));
                        }
                        _ => walk(v, found),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|i| walk(i, found)),
            _ => {}
        }
    }
    let mut counts = BTreeMap::new();
    for event in log["events"].as_array().into_iter().flatten() {
        let mut found = Vec::new();
        walk(&event["params"], &mut found);
        found.sort();
        found.dedup();
        for h in found {
            *counts.entry(h).or_insert(0) += 1;
        }
    }
    counts
}

/// A host seen in the log, and the allowlist entry that explains it if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub host: String,
    pub events: usize,
    pub google: bool,
    pub allowed_by: Option<String>,
}

/// Sorts the hosts of a log into Google and not, against the allowlist.
pub fn judge(hosts: &BTreeMap<String, usize>, allow: &[Allowed]) -> Vec<Seen> {
    hosts
        .iter()
        .map(|(host, &events)| Seen {
            host: host.clone(),
            events,
            google: is_google(host),
            allowed_by: allow.iter().find(|a| matches(&a.host, host)).map(|a| a.host.clone()),
        })
        .collect()
}

/// The Google hosts the allowlist does not explain.
pub fn unexplained(seen: &[Seen]) -> Vec<&Seen> {
    seen.iter().filter(|s| s.google && s.allowed_by.is_none()).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const LOG: &str = r#"{"constants": {"logEventTypes": {"URL_REQUEST_START_JOB": 2}},
"events": [
{"params":{"url":"https://update.googleapis.com/service/update2/json?cup2key=1"},"phase":1,"source":{"id":1,"type":1},"time":"1","type":2},
{"params":{"host":"accounts.google.com:443","dns_query_type":0},"phase":1,"source":{"id":2,"type":3},"time":"2","type":7},
{"params":{"url":"chrome://newtab/"},"phase":1,"source":{"id":3,"type":1},"time":"3","type":2},
{"params":{"url":"https://example.org/a?b=https://www.google.de/"},"phase":1,"source":{"id":4,"type":1},"time":"4","type":2},
{"params":{"address_list":["[2606:4700::1]:443"],"nested":{"server_name":"cdn.example.org"}},"phase":0,"source":{"id":5,"type":4},"time":"5","type":9},
{"params":{"host":"[2001:db8::1]:443"},"phase":0,"source":{"id":6,"type":4},"time":"6","type":9}
],
"polledData": {}}"#;

    fn allow() -> Vec<Allowed> {
        parse_allowlist("[[allow]]\nhost = \"update.googleapis.com\"\nreason = \"component updates\"\n").unwrap()
    }

    #[test]
    fn hosts_come_from_any_url_or_host_parameter() {
        let h = hosts(&parse(LOG).unwrap());
        let names: Vec<&str> = h.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            ["2001:db8::1", "accounts.google.com", "cdn.example.org", "example.org", "update.googleapis.com"]
        );
    }

    #[test]
    fn a_google_host_the_allowlist_does_not_explain_fails_the_log() {
        let seen = judge(&hosts(&parse(LOG).unwrap()), &allow());
        let bad: Vec<&str> = unexplained(&seen).iter().map(|s| s.host.as_str()).collect();
        assert_eq!(bad, ["accounts.google.com"]);
        let ok = seen.iter().find(|s| s.host == "update.googleapis.com").unwrap();
        assert_eq!(ok.allowed_by.as_deref(), Some("update.googleapis.com"));
        // A Google URL inside a query string is not a connection to Google.
        assert!(seen.iter().all(|s| s.host != "www.google.de"));
    }

    #[test]
    fn a_log_cut_off_mid_event_is_read_up_to_its_last_whole_event() {
        let cut = &LOG[..LOG.find("{\"params\":{\"host\":\"[2001").unwrap() + 20];
        let h = hosts(&parse(cut).unwrap());
        assert!(h.contains_key("cdn.example.org"));
        assert!(!h.contains_key("2001:db8::1"));
        let ended_with_comma = &LOG[..LOG.find("\n{\"params\":{\"host\":\"[2001").unwrap()];
        assert!(hosts(&parse(ended_with_comma).unwrap()).contains_key("cdn.example.org"));
        assert!(parse("not json").is_err());
        assert!(parse("{\"constants\": {}}").is_err());
    }

    #[test]
    fn google_domains_are_recognised_in_every_country() {
        for g in [
            "www.google.com",
            "google.de",
            "www.google.co.uk",
            "google.com.au",
            "clients2.google.com",
            "redirector.gvt1.com",
            "dns.google",
            "optimizationguide-pa.googleapis.com",
        ] {
            assert!(is_google(g), "{g}");
        }
        for not in ["example.org", "googleisnotme.org", "mygoogle.com", "google.example.org", "quad9.net"] {
            assert!(!is_google(not), "{not}");
        }
    }

    #[test]
    fn host_values_of_every_shape_are_read() {
        for (v, want) in [
            ("https://User@Example.org:8443/p?q", Some("example.org")),
            ("wss://chat.example.org/", Some("chat.example.org")),
            ("example.org:443", Some("example.org")),
            ("[::1]:443", Some("::1")),
            ("2001:db8::1", Some("2001:db8::1")),
            ("about:blank", None),
            ("example.org", Some("example.org")),
            ("chrome://settings", None),
            ("data:text/plain,x", None),
            ("blob:https://example.org/uuid", None),
        ] {
            assert_eq!(host_of(v).as_deref(), want, "{v}");
        }
    }

    #[test]
    fn allowlist_entries_need_a_reason_and_a_real_pattern() {
        assert!(matches("*.gvt1.com", "redirector.gvt1.com"));
        assert!(matches("*.gvt1.com", "gvt1.com"));
        assert!(!matches("*.gvt1.com", "evilgvt1.com"));
        assert!(!matches("update.googleapis.com", "x.update.googleapis.com"));
        for bad in [
            "[[allow]]\nhost = \"update.googleapis.com\"\nreason = \" \"\n",
            "[[allow]]\nhost = \"*\"\nreason = \"all\"\n",
            "[[allow]]\nhost = \"*.com\"\nreason = \"tld\"\n",
            "[[allow]]\nhost = \"a.*.com\"\nreason = \"mid\"\n",
            "[[allow]]\nhost = \"Update.GoogleAPIs.com\"\nreason = \"case\"\n",
        ] {
            assert!(parse_allowlist(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_repository_allowlist_is_valid_and_explains_only_component_updates() {
        let allow = parse_allowlist(include_str!("../../../macos/netlog-allow.toml")).unwrap();
        assert!(!allow.is_empty());
        for a in &allow {
            assert!(is_google(a.host.trim_start_matches("*.")), "{} is not Google's; it needs no entry", a.host);
            assert!(a.reason.contains("omponent"), "{}: only component updates are expected", a.host);
        }
    }
}
