use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};

/// Resolved connection parameters for a Huawei LocalCSE target.
#[derive(Debug, Clone)]
pub struct ConnectionSettings {
    pub id: String,
    pub name: String,
    pub logical_host: String,
    pub logical_port: u16,
    pub dial_host: String,
    pub dial_port: u16,
    pub scheme: String,
    pub api_prefix: String,
    pub project: String,
    pub domain: String,
    pub auth_type: String,
    pub username: String,
    pub password: String,
    pub token: String,
    pub timeout: Duration,
    pub insecure_tls: bool,
    pub read_only: bool,
}

#[derive(Debug, Default, Deserialize)]
struct LifecyclePayload {
    #[serde(default)]
    connection: ConnectionPayload,
    #[serde(default)]
    runtime: Option<RuntimeEndpoint>,
}

#[derive(Debug, Default, Deserialize)]
struct ConnectionPayload {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    host: String,
    #[serde(default, deserialize_with = "deserialize_opt_i64")]
    port: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    username: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    password: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    read_only: bool,
    #[serde(default)]
    external_config: Option<Map<String, Value>>,
    #[serde(default)]
    connection_secrets: Option<Map<String, Value>>,
}

#[derive(Debug, Default, Deserialize)]
struct RuntimeEndpoint {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    host: String,
    #[serde(default, deserialize_with = "deserialize_opt_i64")]
    port: i64,
}

pub(crate) fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_opt_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    })
}

pub fn parse_lifecycle(raw: &Value) -> Result<ConnectionSettings, String> {
    let payload: LifecyclePayload = serde_json::from_value(raw.clone())
        .map_err(|e| format!("invalid connection lifecycle payload: {e}"))?;
    settings_from_lifecycle(payload)
}

fn settings_from_lifecycle(payload: LifecyclePayload) -> Result<ConnectionSettings, String> {
    let conn = payload.connection;
    let empty = Map::new();
    let ext = conn.external_config.as_ref().unwrap_or(&empty);
    let secrets = conn.connection_secrets.as_ref().unwrap_or(&empty);

    let logical_host = conn.host.trim().to_string();
    let logical_port = conn.port;
    let mut dial_host = logical_host.clone();
    let mut dial_port = logical_port;

    if let Some(rt) = payload.runtime {
        let h = rt.host.trim();
        if !h.is_empty() {
            dial_host = h.to_string();
        }
        if rt.port > 0 {
            dial_port = rt.port;
        }
    }

    if dial_host.is_empty() {
        return Err("host is required".to_string());
    }
    if !(1..=65535).contains(&dial_port) {
        return Err("port must be between 1 and 65535".to_string());
    }
    let dial_port = dial_port as u16;
    let logical_port = if (1..=65535).contains(&logical_port) {
        logical_port as u16
    } else {
        0
    };

    let scheme = get_string(ext, "scheme", "http").trim().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "unsupported scheme {scheme:?} (expected http or https)"
        ));
    }

    let api_prefix = normalize_prefix(&get_string(ext, "api_prefix", "/api"));
    let project = {
        let p = get_string(ext, "project", "default");
        let p = p.trim();
        if p.is_empty() {
            "default".to_string()
        } else {
            p.to_string()
        }
    };
    let domain = {
        let d = get_string(ext, "domain", "default");
        let d = d.trim();
        if d.is_empty() {
            "default".to_string()
        } else {
            d.to_string()
        }
    };

    let auth_type = {
        let a = get_string(ext, "auth_type", "none")
            .trim()
            .to_ascii_lowercase();
        if a.is_empty() {
            "none".to_string()
        } else {
            a
        }
    };

    let token = {
        let secret_tok = get_string(secrets, "token", "");
        let secret_tok = secret_tok.trim();
        if !secret_tok.is_empty() {
            secret_tok.to_string()
        } else {
            get_string(ext, "token", "").trim().to_string()
        }
    };

    let mut timeout_secs = get_int(ext, "timeout_secs", 15);
    if timeout_secs <= 0 {
        timeout_secs = 15;
    }
    if timeout_secs > 120 {
        timeout_secs = 120;
    }

    let name = {
        let n = conn.name.trim();
        if n.is_empty() {
            join_host_port(&logical_host, logical_port)
        } else {
            n.to_string()
        }
    };

    Ok(ConnectionSettings {
        id: conn.id.trim().to_string(),
        name,
        logical_host,
        logical_port,
        dial_host,
        dial_port,
        scheme,
        api_prefix,
        project,
        domain,
        auth_type,
        username: conn.username.trim().to_string(),
        password: conn.password,
        token,
        timeout: Duration::from_secs(timeout_secs as u64),
        insecure_tls: get_bool(ext, "insecure_tls", false),
        read_only: conn.read_only,
    })
}

impl ConnectionSettings {
    /// Base URL for direct HTTP/HTTPS dialing (using `dial_host:dial_port`).
    pub fn base_url(&self) -> String {
        format!(
            "{}://{}",
            self.scheme,
            join_host_port(&self.dial_host, self.dial_port)
        )
    }

    /// Whether HTTPS TLS SNI should use `logical_host` while dialing `dial_host:dial_port`
    /// (for example when DBX connects through a local SSH tunnel).
    pub fn uses_https_tunnel(&self) -> bool {
        self.scheme == "https"
            && !self.logical_host.is_empty()
            && (self.dial_host != self.logical_host
                || (self.logical_port > 0 && self.dial_port != self.logical_port))
    }

    /// Base URL used when constructing HTTP requests. For tunneled HTTPS connections,
    /// keeps `logical_host:logical_port` so TLS SNI and the `Host` header match the target.
    pub fn request_base_url(&self) -> String {
        if self.uses_https_tunnel() {
            let port = if self.logical_port > 0 {
                self.logical_port
            } else {
                self.dial_port
            };
            format!("{}://{}", self.scheme, join_host_port(&self.logical_host, port))
        } else {
            self.base_url()
        }
    }

    pub fn display_endpoint(&self) -> String {
        let host = if self.logical_host.is_empty() {
            &self.dial_host
        } else {
            &self.logical_host
        };
        let port = if self.logical_port > 0 {
            self.logical_port
        } else {
            self.dial_port
        };
        format!(
            "{}://{}{}",
            self.scheme,
            join_host_port(host, port),
            self.api_prefix
        )
    }

    pub fn summary(&self) -> Value {
        json!({
            "connectionId": self.id,
            "name": self.name,
            "endpoint": self.display_endpoint(),
            "project": self.project,
            "domain": self.domain,
            "authType": self.auth_type,
            "readOnly": self.read_only,
        })
    }
}

pub fn join_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn normalize_prefix(prefix: &str) -> String {
    let p = prefix.trim();
    if p.is_empty() || p == "/" {
        return String::new();
    }
    let with_leading = if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    };
    with_leading.trim_end_matches('/').to_string()
}

pub fn value_to_plain_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn get_string(map: &Map<String, Value>, key: &str, fallback: &str) -> String {
    match map.get(key) {
        None | Some(Value::Null) => fallback.to_string(),
        Some(v) => value_to_plain_string(v),
    }
}

pub fn get_int(map: &Map<String, Value>, key: &str, fallback: i64) -> i64 {
    match map.get(key) {
        None | Some(Value::Null) => fallback,
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(fallback),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(fallback),
        _ => fallback,
    }
}

pub fn get_bool(map: &Map<String, Value>, key: &str, fallback: bool) -> bool {
    match map.get(key) {
        None | Some(Value::Null) => fallback,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => match s.trim() {
            "1" | "t" | "T" | "TRUE" | "true" | "True" => true,
            "0" | "f" | "F" | "FALSE" | "false" | "False" => false,
            _ => fallback,
        },
        _ => fallback,
    }
}
