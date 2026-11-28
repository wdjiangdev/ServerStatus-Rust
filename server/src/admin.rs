//! Komari-style web admin for ServerStatus-Rust.
//!
//! All handlers require a JWT from POST /api/admin/authorize (admin_user /
//! admin_pass from config.toml). They edit the live config, persist it to
//! config.toml (with a `.bak` copy), and apply it without restarting:
//!   - hosts / groups: StatsMgr maps are replaced in place, so a new host
//!     can auth + report immediately;
//!   - notify settings: the notifier list is rebuilt;
//!   - offline_threshold / notify_interval / group_gc: timer threads read
//!     them from the live config each tick.
//!
//! Listen address, gRPC TLS and admin credentials are NOT editable here:
//! changing them needs a restart (and changing admin credentials would
//! invalidate existing JWTs).

use axum::{
    extract::{Path, Query},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use uuid::Uuid;

use crate::config::{Config, Host, HostGroup};
use crate::jwt::Claims;

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "code": 1, "message": msg }))).into_response()
}

/// Apply `mutate` to a clone of the live config, persist it, then push it
/// into the running server (G_CONFIG, StatsMgr maps/config, notifiers).
fn apply_config<F>(mutate: F) -> Result<Config, String>
where
    F: FnOnce(&mut Config) -> Result<(), String>,
{
    let mut next = crate::config_snapshot();
    mutate(&mut next)?;
    next.rebuild_maps();

    let path = crate::config_path();
    next.save_to_file(&path)
        .map_err(|e| format!("save config.toml failed: {e}"))?;

    // 1. live config
    if let Some(lock) = crate::G_CONFIG.get() {
        if let Ok(mut guard) = lock.write() {
            *guard = next.clone();
        }
    }
    // 2. StatsMgr maps + thresholds
    if let Some(mgr) = crate::G_STATS_MGR.get() {
        if let Ok(mut guard) = mgr.config.write() {
            *guard = next.clone();
        }
        mgr.sync_hosts(next.hosts.clone(), next.hosts_group.clone());
    }
    // 3. notifiers (tgbot/wechat/email/log/webhook)
    crate::rebuild_notifiers();
    Ok(next)
}

fn gen_password() -> String {
    Uuid::new_v4().to_string().replace('-', "")[..16].to_string()
}

// ---------------------------------------------------------------- hosts

#[derive(Debug, Deserialize)]
pub struct HostInput {
    pub name: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub location: String,
    #[serde(default, rename = "type")]
    pub host_type: String,
    #[serde(default = "default_monthstart")]
    pub monthstart: u32,
    #[serde(default = "default_true")]
    pub notify: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub labels: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub traffic_limit: u64,
    #[serde(default)]
    pub traffic_limit_type: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub public_remark: String,
}

fn normalize_limit_type(s: &str) -> String {
    if s == "sum" {
        "sum".to_string()
    } else {
        "max".to_string()
    }
}

fn default_monthstart() -> u32 {
    1
}
fn default_true() -> bool {
    true
}

pub async fn list_hosts(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({ "code": 0, "hosts": cfg.hosts }))
}

pub async fn create_host(
    _claims: Claims,
    Json(input): Json<HostInput>,
) -> Response {
    if input.name.trim().is_empty() {
        return err(StatusCode::BAD_REQUEST, "name is empty");
    }
    if input.name.contains(|c: char| c.is_whitespace() || c == '/') {
        return err(StatusCode::BAD_REQUEST, "name must not contain spaces or /");
    }
    let name = input.name.trim().to_string();
    let password = if input.password.is_empty() {
        gen_password()
    } else {
        input.password
    };
    let host = Host {
        name: name.clone(),
        password,
        alias: if input.alias.is_empty() {
            name.clone()
        } else {
            input.alias
        },
        location: input.location,
        r#type: input.host_type,
        monthstart: input.monthstart,
        notify: input.notify,
        disabled: input.disabled,
        labels: input.labels,
        group: input.group,
        traffic_limit: input.traffic_limit,
        traffic_limit_type: normalize_limit_type(&input.traffic_limit_type),
        remark: input.remark,
        public_remark: input.public_remark,
        ..Default::default()
    };
    match apply_config(|cfg| {
        if cfg.hosts.iter().any(|h| h.name == name) {
            return Err(format!("host `{name}` already exists"));
        }
        cfg.hosts.push(host);
        Ok(())
    }) {
        Ok(cfg) => (
            StatusCode::CREATED,
            Json(json!({ "code": 0, "hosts": cfg.hosts })),
        )
            .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

pub async fn update_host(
    _claims: Claims,
    Path(name): Path<String>,
    Json(input): Json<HostInput>,
) -> Response {
    if name != input.name && !input.name.trim().is_empty() {
        // Renaming a host would orphan its stats.json history; refuse.
        return err(
            StatusCode::BAD_REQUEST,
            "renaming a host is not supported (delete + create instead)",
        );
    }
    match apply_config(|cfg| {
        let Some(h) = cfg.hosts.iter_mut().find(|h| h.name == name) else {
            return Err(format!("host `{name}` not found"));
        };
        if !input.password.is_empty() {
            h.password = input.password;
        }
        if !input.alias.is_empty() {
            h.alias = input.alias;
        }
        h.location = input.location;
        h.r#type = input.host_type;
        h.monthstart = input.monthstart;
        h.notify = input.notify;
        h.disabled = input.disabled;
        h.labels = input.labels;
        h.group = input.group;
        h.traffic_limit = input.traffic_limit;
        h.traffic_limit_type = normalize_limit_type(&input.traffic_limit_type);
        h.remark = input.remark;
        h.public_remark = input.public_remark;
        Ok(())
    }) {
        Ok(cfg) => (StatusCode::OK, Json(json!({ "code": 0, "hosts": cfg.hosts }))).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, &e),
    }
}

pub async fn delete_host(_claims: Claims, Path(name): Path<String>) -> Response {
    match apply_config(|cfg| {
        let before = cfg.hosts.len();
        cfg.hosts.retain(|h| h.name != name);
        if cfg.hosts.len() == before {
            return Err(format!("host `{name}` not found"));
        }
        Ok(())
    }) {
        Ok(cfg) => (StatusCode::OK, Json(json!({ "code": 0, "hosts": cfg.hosts }))).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, &e),
    }
}

// ---------------------------------------------------------------- groups

#[derive(Debug, Deserialize)]
pub struct GroupInput {
    pub gid: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub location: String,
    #[serde(default, rename = "type")]
    pub host_type: String,
    #[serde(default = "default_true")]
    pub notify: bool,
    #[serde(default)]
    pub labels: String,
}

pub async fn list_groups(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({ "code": 0, "groups": cfg.hosts_group }))
}

pub async fn create_group(
    _claims: Claims,
    Json(input): Json<GroupInput>,
) -> Response {
    if input.gid.trim().is_empty() {
        return err(StatusCode::BAD_REQUEST, "gid is empty");
    }
    let gid = input.gid.trim().to_string();
    let password = if input.password.is_empty() {
        gen_password()
    } else {
        input.password
    };
    let group = HostGroup {
        gid: gid.clone(),
        password,
        location: input.location,
        r#type: input.host_type,
        notify: input.notify,
        labels: input.labels,
        ..Default::default()
    };
    match apply_config(|cfg| {
        if cfg.hosts_group.iter().any(|g| g.gid == gid) {
            return Err(format!("group `{gid}` already exists"));
        }
        cfg.hosts_group.push(group);
        Ok(())
    }) {
        Ok(cfg) => (
            StatusCode::CREATED,
            Json(json!({ "code": 0, "groups": cfg.hosts_group })),
        )
            .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

pub async fn delete_group(_claims: Claims, Path(gid): Path<String>) -> Response {
    match apply_config(|cfg| {
        let before = cfg.hosts_group.len();
        cfg.hosts_group.retain(|g| g.gid != gid);
        if cfg.hosts_group.len() == before {
            return Err(format!("group `{gid}` not found"));
        }
        Ok(())
    }) {
        Ok(cfg) => (
            StatusCode::OK,
            Json(json!({ "code": 0, "groups": cfg.hosts_group })),
        )
            .into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, &e),
    }
}

// ---------------------------------------------------------------- notify

#[derive(Debug, Serialize, Deserialize)]
pub struct NotifyView {
    pub notify_interval: u64,
    pub offline_threshold: u64,
    pub tgbot_enabled: bool,
    pub tgbot_bot_token: String,
    pub tgbot_chat_id: String,
    pub tgbot_title: String,
}

#[derive(Debug, Deserialize)]
pub struct NotifyInput {
    #[serde(default)]
    pub notify_interval: Option<u64>,
    #[serde(default)]
    pub offline_threshold: Option<u64>,
    #[serde(default)]
    pub tgbot_enabled: Option<bool>,
    #[serde(default)]
    pub tgbot_bot_token: Option<String>,
    #[serde(default)]
    pub tgbot_chat_id: Option<String>,
    #[serde(default)]
    pub tgbot_title: Option<String>,
}

pub async fn get_notify(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "code": 0,
        "notify": NotifyView {
            notify_interval: cfg.notify_interval,
            offline_threshold: cfg.offline_threshold,
            tgbot_enabled: cfg.tgbot.enabled,
            tgbot_bot_token: cfg.tgbot.bot_token,
            tgbot_chat_id: cfg.tgbot.chat_id,
            tgbot_title: cfg.tgbot.title,
        }
    }))
}

pub async fn update_notify(
    _claims: Claims,
    Json(input): Json<NotifyInput>,
) -> Response {
    match apply_config(|cfg| {
        if let Some(v) = input.notify_interval {
            cfg.notify_interval = v;
        }
        if let Some(v) = input.offline_threshold {
            cfg.offline_threshold = v;
        }
        if let Some(v) = input.tgbot_enabled {
            cfg.tgbot.enabled = v;
        }
        if let Some(v) = input.tgbot_bot_token {
            cfg.tgbot.bot_token = v;
        }
        if let Some(v) = input.tgbot_chat_id {
            cfg.tgbot.chat_id = v;
        }
        if let Some(v) = input.tgbot_title {
            cfg.tgbot.title = v;
        }
        Ok(())
    }) {
        Ok(cfg) => (
            StatusCode::OK,
            Json(json!({
                "code": 0,
                "notify": NotifyView {
                    notify_interval: cfg.notify_interval,
                    offline_threshold: cfg.offline_threshold,
                    tgbot_enabled: cfg.tgbot.enabled,
                    tgbot_bot_token: cfg.tgbot.bot_token,
                    tgbot_chat_id: cfg.tgbot.chat_id,
                    tgbot_title: cfg.tgbot.title,
                }
            })),
        )
            .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

// ---------------------------------------------------------------- ping targets

/// Three-network latency probe targets (host:port). The client pulls them
/// from GET /api/ping-targets on start and every 5 minutes, and switches
/// its ping threads without restarting. Saved via apply_config, so the
/// change is persisted + live immediately; new /i installs also carry the
/// current values as --cm/--ct/--cu flags (flags stay as client fallback).
#[derive(Debug, Serialize, Deserialize)]
pub struct PingTargetsView {
    pub cm: String,
    pub ct: String,
    pub cu: String,
}

#[derive(Debug, Deserialize)]
pub struct PingTargetsInput {
    #[serde(default)]
    pub cm: Option<String>,
    #[serde(default)]
    pub ct: Option<String>,
    #[serde(default)]
    pub cu: Option<String>,
}

fn valid_target(s: &str) -> bool {
    !s.trim().is_empty() && s.contains(':')
}

pub async fn get_ping_targets(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "code": 0,
        "ping_targets": PingTargetsView {
            cm: cfg.ping_cm,
            ct: cfg.ping_ct,
            cu: cfg.ping_cu,
        }
    }))
}

pub async fn update_ping_targets(
    _claims: Claims,
    Json(input): Json<PingTargetsInput>,
) -> Response {
    for (name, v) in [("cm", &input.cm), ("ct", &input.ct), ("cu", &input.cu)] {
        if let Some(v) = v {
            if !valid_target(v) {
                return err(
                    StatusCode::BAD_REQUEST,
                    &format!("{name} must be host:port, e.g. cm.tz.cloudcpp.com:80"),
                );
            }
        }
    }
    match apply_config(|cfg| {
        if let Some(v) = input.cm {
            cfg.ping_cm = v.trim().to_string();
        }
        if let Some(v) = input.ct {
            cfg.ping_ct = v.trim().to_string();
        }
        if let Some(v) = input.cu {
            cfg.ping_cu = v.trim().to_string();
        }
        Ok(())
    }) {
        Ok(cfg) => (
            StatusCode::OK,
            Json(json!({
                "code": 0,
                "ping_targets": PingTargetsView {
                    cm: cfg.ping_cm,
                    ct: cfg.ping_ct,
                    cu: cfg.ping_cu,
                }
            })),
        )
            .into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

// ---------------------------------------------------------------- install

/// GET /api/admin/install?name=h1&proto=http&cm=1.2.3.4:80&ct=...&cu=...
/// Returns the one-click install commands for one host (or one group).
/// `base` overrides the server base URL when server_url is not set in config.
pub async fn install_cmd(
    _claims: Claims,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let cfg = crate::config_snapshot();
    let name = params.get("name").cloned().unwrap_or_default();
    let gid = params.get("gid").cloned().unwrap_or_default();
    let proto = params.get("proto").cloned().unwrap_or_else(|| "http".to_string());
    let base = params
        .get("base")
        .cloned()
        .unwrap_or_else(|| cfg.server_url.clone());
    if name.is_empty() && gid.is_empty() {
        return err(StatusCode::BAD_REQUEST, "name or gid is required");
    }
    let (pass, _is_group) = if !gid.is_empty() {
        match cfg.hosts_group.iter().find(|g| g.gid == gid) {
            Some(g) => (g.password.clone(), true),
            None => return err(StatusCode::NOT_FOUND, &format!("group `{gid}` not found")),
        }
    } else {
        match cfg.hosts.iter().find(|h| h.name == name) {
            Some(h) => (h.password.clone(), false),
            None => return err(StatusCode::NOT_FOUND, &format!("host `{name}` not found")),
        }
    };
    if base.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "server_url is not set in config.toml; pass ?base=https://your-domain/report",
        );
    }
    let base = base.trim_end_matches("/report").trim_end_matches('/').to_string();
    // /i one-liner: the server renders a full client install script.
    let mut init_url = if !gid.is_empty() {
        format!("{base}/i?pass={pass}&gid={gid}&alias={name}")
    } else {
        format!("{base}/i?pass={pass}&uid={name}")
    };
    for key in ["cm", "ct", "cu"] {
        if let Some(v) = params.get(key) {
            if v.contains(':') {
                init_url.push_str(&format!("&{key}={v}"));
            }
        }
    }
    let install_sh = format!("bash -c \"$(curl -fsSL '{init_url}')\"");
    // Direct stat_client commands for reference.
    let report_url = format!("{base}/report");
    let direct = if !gid.is_empty() {
        format!("./stat_client -a \"{report_url}\" -g \"{gid}\" -p \"{pass}\" --alias \"{name}\"")
    } else if proto == "grpc" {
        let grpc_addr = cfg.grpc_addr.clone();
        format!("./stat_client -a \"grpc://{name}:{pass}@{grpc_addr}\" -u \"{name}\"")
    } else {
        format!("./stat_client -a \"{report_url}\" -u \"{name}\" -p \"{pass}\"")
    };
    (
        StatusCode::OK,
        Json(json!({
            "code": 0,
            "name": name,
            "gid": gid,
            "install_sh": install_sh,
            "direct_cmd": direct,
            "init_url": init_url,
        })),
    )
        .into_response()
}
