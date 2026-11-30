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
//! Listen address and gRPC TLS are NOT editable here: changing them needs
//! a restart. Admin credentials ARE editable here (GET/PUT
//! /api/admin/account): they are checked against the live config, so a
//! change applies to new logins at once without a restart, and the JWT
//! secret is rotated at the same time so every token issued before the
//! change stops working immediately.

use axum::{
    extract::{Path, Query},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use once_cell::sync::OnceCell;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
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
    // 没 uuid 的主机（比如原始配置编辑器手加的）在这里补一个，保存时写回文件。
    next.ensure_uuids();
    next.rebuild_maps();

    let path = crate::config_path();
    next.save_to_file(&path)
        .map_err(|e| format!("save config.toml failed: {e}"))?;

    Ok(push_config(next))
}

/// Push an already-built config into the running server without
/// re-persisting it (used by the raw-config editor, which writes the
/// raw text itself so comments are preserved).
fn push_config(next: Config) -> Config {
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
    next
}

fn gen_password() -> String {
    Uuid::new_v4().to_string().replace('-', "")[..16].to_string()
}

/// [P0-2] 到期自动续期：把某主机的 expire 改成新日期并持久化+热加载。
/// 由 stats timer 线程在锁外调用（apply_config 内部会 snapshot/save/push）。
/// 主机不存在或保存失败返回 false。
pub fn renew_expire(name: &str, new_expire: &str) -> bool {
    apply_config(|cfg| {
        let Some(h) = cfg.hosts.iter_mut().find(|h| h.name == name) else {
            return Err(format!("host `{name}` not found"));
        };
        h.expire = new_expire.to_string();
        Ok(())
    })
    .is_ok()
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
    // 首页是否显示公开备注（默认显示；关掉后 stats.json 里 public_remark 为空）
    #[serde(default = "default_true")]
    pub show_remark: bool,
    // 首页是否显示三网延迟（默认显示）
    #[serde(default = "default_true")]
    pub show_latency: bool,
    // [komari] 到期 / 价格 / 计费周期 / 隐藏
    #[serde(default)]
    pub expire: String,
    #[serde(default)]
    pub price: String,
    #[serde(default)]
    pub billing: String,
    #[serde(default)]
    pub hidden: bool,
    // [P0-1] 告警精细化
    #[serde(default)]
    pub grace_period_secs: u64,
    #[serde(default)]
    pub alert_cpu: f64,
    #[serde(default)]
    pub alert_mem: f64,
    #[serde(default)]
    pub alert_disk: f64,
    #[serde(default = "default_alert_window")]
    pub alert_window_secs: u64,
    #[serde(default = "default_alert_ratio")]
    pub alert_ratio: u64,
    #[serde(default = "default_true")]
    pub traffic_alert: bool,
    // [P0-2] 到期自动续期（逐节点）
    #[serde(default = "default_true")]
    pub auto_renew: bool,
}

fn default_alert_window() -> u64 {
    300
}
fn default_alert_ratio() -> u64 {
    80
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
    // Attach each host's last-seen report source IP (admin-only; the IP is
    // not part of the stored Host and never enters public stats.json).
    let hosts: Vec<Value> = cfg
        .hosts
        .iter()
        .map(|h| {
            let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
            if let Some(mgr) = crate::G_STATS_MGR.get() {
                let ip = mgr.get_ip(&h.name).unwrap_or_default();
                let ipv6 = mgr.get_ipv6(&h.name).unwrap_or_default();
                if let Some(o) = v.as_object_mut() {
                    o.insert("ip".to_string(), Value::String(ip));
                    o.insert("ipv6".to_string(), Value::String(ipv6));
                    let version = mgr.get_version(&h.name).unwrap_or_default();
                    o.insert("version".to_string(), Value::String(version));
                }
            }
            v
        })
        .collect();
    Json(json!({ "code": 0, "hosts": hosts }))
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
        // [komari] 新主机直接发固定 uuid，客户端用它登录，改名不影响客户端
        uuid: Uuid::new_v4().to_string(),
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
        show_remark: input.show_remark,
        show_latency: input.show_latency,
        expire: input.expire,
        price: input.price,
        billing: input.billing,
        hidden: input.hidden,
        grace_period_secs: input.grace_period_secs,
        alert_cpu: input.alert_cpu,
        alert_mem: input.alert_mem,
        alert_disk: input.alert_disk,
        alert_window_secs: input.alert_window_secs,
        alert_ratio: input.alert_ratio,
        traffic_alert: input.traffic_alert,
        auto_renew: input.auto_renew,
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

/// Admin account: read the current username (the password is never
/// returned). Changing the username and/or password requires the current
/// password. The new credentials apply to new logins at once (no
/// restart: auth checks the live config), and the JWT secret is rotated
/// in the same save so every token issued before the change stops
/// working immediately, including the caller's own.
#[derive(Deserialize)]
pub struct AccountInput {
    #[serde(default)]
    pub username: String,
    pub current_password: String,
    #[serde(default)]
    pub new_password: String,
}

pub async fn get_account(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "code": 0,
        "username": cfg.admin_user.clone().unwrap_or_default(),
    }))
}

pub async fn update_account(
    _claims: Claims,
    Json(input): Json<AccountInput>,
) -> Response {
    let cfg = crate::config_snapshot();
    let cur_user = cfg.admin_user.clone().unwrap_or_default();
    if !cfg.admin_auth(&cur_user, &input.current_password) {
        return err(StatusCode::UNAUTHORIZED, "当前密码不对");
    }
    let username = input.username.trim().to_string();
    if username.is_empty() {
        return err(StatusCode::BAD_REQUEST, "账号不能为空");
    }
    let new_password = input.new_password.trim().to_string();
    if !new_password.is_empty() && new_password.len() < 6 {
        return err(StatusCode::BAD_REQUEST, "新密码至少 6 位");
    }
    if username == cur_user && new_password.is_empty() {
        return Json(json!({ "code": 0, "message": "没有改动" })).into_response();
    }
    match apply_config(|next| {
        next.admin_user = Some(username);
        if !new_password.is_empty() {
            next.admin_pass = Some(new_password);
        }
        next.jwt_secret = Some(Uuid::new_v4().to_string());
        Ok(())
    }) {
        Ok(_) => Json(
            json!({ "code": 0, "message": "已保存，旧登录全部失效，请重新登录" }),
        )
        .into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

// GET/PUT /api/admin/site — 首页标题（config site_name）。留空 = 默认
// SERVER MONITORING；保存即生效，首页下次加载就用新标题，不用重启。
#[derive(Deserialize)]
pub struct SiteInput {
    #[serde(default)]
    pub site_name: String,
}

pub async fn get_site(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "code": 0,
        "site_name": cfg.site_name,
    }))
}

pub async fn update_site(
    _claims: Claims,
    Json(input): Json<SiteInput>,
) -> Response {
    let name = input.site_name.trim().to_string();
    match apply_config(|next| {
        next.site_name = name;
        Ok(())
    }) {
        Ok(_) => Json(json!({ "code": 0, "message": "已保存，首页标题已更新" })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

pub async fn update_host(
    _claims: Claims,
    Path(name): Path<String>,
    Json(input): Json<HostInput>,
) -> Response {
    // 改名：路径里的 name 是旧名，body 里的 name 是新名。校验：新名不能
    // 为空、不能含空格或 /、不能撞上另一台主机的名。客户端用固定 uuid
    // 登录，改名不影响客户端（不用改 -u、不用重启）；显示名一改，后台
    // 的统计行也跟着搬过去，不留旧名的离线行。
    let new_name = input.name.trim().to_string();
    if new_name.is_empty() {
        return err(StatusCode::BAD_REQUEST, "name 不能为空");
    }
    if new_name.contains(|c: char| c.is_whitespace() || c == '/') {
        return err(StatusCode::BAD_REQUEST, "name 不能含空格或 /");
    }
    {
        let cfg = crate::config_snapshot();
        if new_name != name && cfg.hosts.iter().any(|h| h.name == new_name) {
            return err(
                StatusCode::BAD_REQUEST,
                &format!("name `{new_name}` 已存在"),
            );
        }
    }
    match apply_config(|cfg| {
        let Some(h) = cfg.hosts.iter_mut().find(|h| h.name == name) else {
            return Err(format!("host `{name}` not found"));
        };
        h.name = new_name.clone();
        if !input.password.is_empty() {
            h.password = input.password;
        }
        // alias 为空 = 清掉（首页改显示 name）；只有 password 为空才保留旧值。
        h.alias = input.alias.clone();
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
        h.show_remark = input.show_remark;
        h.show_latency = input.show_latency;
        h.expire = input.expire;
        h.price = input.price;
        h.billing = input.billing;
        h.hidden = input.hidden;
        h.grace_period_secs = input.grace_period_secs;
        h.alert_cpu = input.alert_cpu;
        h.alert_mem = input.alert_mem;
        h.alert_disk = input.alert_disk;
        h.alert_window_secs = input.alert_window_secs;
        h.alert_ratio = input.alert_ratio;
        h.traffic_alert = input.traffic_alert;
        h.auto_renew = input.auto_renew;
        Ok(())
    }) {
        Ok(cfg) => {
            // 改名后把统计行也搬过去（uuid 身份不变，客户端无感）
            if new_name != name {
                if let Some(mgr) = crate::G_STATS_MGR.get() {
                    mgr.rename_stat(&name, &new_name);
                }
            }
            (StatusCode::OK, Json(json!({ "code": 0, "hosts": cfg.hosts }))).into_response()
        }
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
    // [komari] 到期 / 价格 / 备注 / 隐藏（分组备注是公开口径，进节点的 public_remark）
    #[serde(default)]
    pub expire: String,
    #[serde(default)]
    pub price: String,
    #[serde(default)]
    pub billing: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub hidden: bool,
    // [P0-2] 分组注册节点是否允许到期自动续期
    #[serde(default = "default_true")]
    pub auto_renew: bool,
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
        expire: input.expire,
        price: input.price,
        billing: input.billing,
        remark: input.remark,
        hidden: input.hidden,
        auto_renew: input.auto_renew,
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

// ---------------------------------------------------------------- TLS (HTTPS)

// GET /api/admin/tls — HTTPS listener settings (browsers only; clients keep HTTP).
pub async fn get_tls(_claims: Claims) -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "code": 0,
        "tls": {
            "https_addr": cfg.https_addr,
            "tls_cert": cfg.tls_cert,
            "tls_key": cfg.tls_key,
        }
    }))
}

#[derive(Debug, Deserialize)]
pub struct TlsInput {
    https_addr: Option<String>,
    tls_cert: Option<String>,
    tls_key: Option<String>,
}

// PUT /api/admin/tls — validate (address parses; cert/key load) then save.
// The HTTPS listener only (re)starts with the server, so the response
// always notes a restart is needed when anything changed.
pub async fn update_tls(_claims: Claims, Json(input): Json<TlsInput>) -> Response {
    let cur = crate::config_snapshot();
    let https_addr = input
        .https_addr
        .map(|v| v.trim().to_string())
        .unwrap_or(cur.https_addr.clone());
    let tls_cert = input
        .tls_cert
        .map(|v| v.trim().to_string())
        .unwrap_or(cur.tls_cert.clone());
    let tls_key = input
        .tls_key
        .map(|v| v.trim().to_string())
        .unwrap_or(cur.tls_key.clone());

    if !https_addr.is_empty() {
        if https_addr.parse::<std::net::SocketAddr>().is_err() {
            return err(
                StatusCode::BAD_REQUEST,
                "https_addr must be an address like 0.0.0.0:8443 (empty disables HTTPS)",
            );
        }
        if tls_cert.is_empty() || tls_key.is_empty() {
            return err(
                StatusCode::BAD_REQUEST,
                "tls_cert and tls_key are required when HTTPS is enabled",
            );
        }
        if let Err(e) = crate::tls::load_tls_config(&tls_cert, &tls_key) {
            return err(StatusCode::BAD_REQUEST, &format!("证书加载失败: {e:#}"));
        }
    }

    let changed = https_addr != cur.https_addr || tls_cert != cur.tls_cert || tls_key != cur.tls_key;
    match apply_config(|cfg| {
        cfg.https_addr = https_addr.clone();
        cfg.tls_cert = tls_cert.clone();
        cfg.tls_key = tls_key.clone();
        Ok(())
    }) {
        Ok(cfg) => {
            let mut msg = if https_addr.is_empty() {
                "HTTPS 已关闭".to_string()
            } else {
                format!("HTTPS 将监听 {https_addr}")
            };
            if changed {
                msg.push_str("；需点「重启服务端」生效（HTTP 8080 不受影响）");
            }
            (
                StatusCode::OK,
                Json(json!({
                    "code": 0,
                    "message": msg,
                    "tls": {
                        "https_addr": cfg.https_addr,
                        "tls_cert": cfg.tls_cert,
                        "tls_key": cfg.tls_key,
                    }
                })),
            )
                .into_response()
        }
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
    // 登录名：主机用固定 uuid（改名不影响客户端），分组用 gid；
    // 还没 uuid 的老主机（原始配置手加、未重启）先用 name 顶着。
    let (pass, login, _is_group) = if !gid.is_empty() {
        match cfg.hosts_group.iter().find(|g| g.gid == gid) {
            Some(g) => (g.password.clone(), gid.clone(), true),
            None => return err(StatusCode::NOT_FOUND, &format!("group `{gid}` not found")),
        }
    } else {
        match cfg.hosts.iter().find(|h| h.name == name) {
            Some(h) => (
                h.password.clone(),
                if h.uuid.is_empty() { h.name.clone() } else { h.uuid.clone() },
                false,
            ),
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
        format!("{base}/i?pass={pass}&uid={login}")
    };
    for key in ["cm", "ct", "cu"] {
        if let Some(v) = params.get(key) {
            if v.contains(':') {
                init_url.push_str(&format!("&{key}={v}"));
            }
        }
    }
    // 安装对话框的附加选项：透传给 /i（init_client 再解析）；去掉引号/反斜杠/
    // 美元符等危险字符，防注入进渲染出的安装脚本。
    for key in [
        "interval", "vnstat", "vnstat-mr", "ping", "tupd", "extra", "debug", "cn",
        "weight", "type", "loc", "iface", "exclude-iface", "ip-source", "ping-task",
    ] {
        if let Some(v) = params.get(key) {
            let clean: String = v
                .chars()
                .filter(|c| !matches!(c, '"' | '\'' | '\\' | '`' | '$' | ';' | '&' | '|' | '<' | '>'))
                .collect();
            if !clean.is_empty() {
                init_url.push_str(&format!("&{key}={clean}"));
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
        format!("./stat_client -a \"grpc://{login}:{pass}@{grpc_addr}\" -u \"{login}\"")
    } else {
        format!("./stat_client -a \"{report_url}\" -u \"{login}\" -p \"{pass}\"")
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

// ---------------------------------------------------------------- raw config
//
// [komari] 原始 config.toml 编辑器：校验、备份、写回原文（保留注释），
// 保存后热加载生效（监听地址 / TLS 除外，那几项需点「重启服务端」）。
// 认证走本页的 JWT，不走 Basic；节点表格仍用上面的 /api/admin/hosts
// （热加载），不在这里另起一套。

// 运行时环境变量：重启后沿用随机生成的管理员密码 / jwt secret
pub const RT_ADMIN_USER: &str = "SSR_RT_ADMIN_USER";
pub const RT_ADMIN_PASS: &str = "SSR_RT_ADMIN_PASS";
pub const RT_JWT_SECRET: &str = "SSR_RT_JWT_SECRET";

// 配置文件路径；cloud 模式（环境变量配置）下为空，不可在线编辑
pub static CONFIG_PATH: OnceCell<String> = OnceCell::new();

fn config_path() -> Option<&'static String> {
    CONFIG_PATH.get().filter(|p| !p.is_empty())
}

/// 校验配置内容，返回可读的错误
pub fn validate(content: &str) -> Result<Config, String> {
    let cfg = toml::from_str::<Config>(content).map_err(|e| format!("配置解析失败: {e}"))?;
    let mut names = HashSet::new();
    for h in &cfg.hosts {
        if h.name.trim().is_empty() {
            return Err("hosts 中存在空的 name".into());
        }
        if h.password.is_empty() {
            return Err(format!("主机 {} 的 password 不能为空", h.name));
        }
        if !names.insert(h.name.clone()) {
            return Err(format!("主机 name 重复: {}", h.name));
        }
        if !h.expire.is_empty() && crate::config::expire_days(&h.expire).is_none() {
            return Err(format!(
                "主机 {} 的到期日格式不对: {} (应为 2026-12-31)",
                h.name, h.expire
            ));
        }
    }
    let mut gids = HashSet::new();
    for g in &cfg.hosts_group {
        if g.gid.trim().is_empty() || g.password.is_empty() {
            return Err("hosts_group 中存在空的 gid 或 password".into());
        }
        if !gids.insert(g.gid.clone()) {
            return Err(format!("分组 gid 重复: {}", g.gid));
        }
    }
    if cfg.http_addr.parse::<std::net::SocketAddr>().is_err() {
        return Err(format!("http_addr 格式不对: {}", cfg.http_addr));
    }
    if cfg.grpc_addr.parse::<std::net::SocketAddr>().is_err() {
        return Err(format!("grpc_addr 格式不对: {}", cfg.grpc_addr));
    }
    Ok(cfg)
}

// 备份 + 写入（先写 .tmp 再 rename；只保留最近 10 个备份）
fn write_config(path: &str, content: &str) -> Result<String, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let bak = format!("{path}.bak.{ts}");
    fs::copy(path, &bak).map_err(|e| format!("备份失败 {bak}: {e}"))?;
    if let Some(dir) = std::path::Path::new(path).parent() {
        let dir = if dir.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            dir
        };
        let fname = std::path::Path::new(path)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Ok(rd) = fs::read_dir(dir) {
            let mut baks: Vec<_> = rd
                .filter_map(std::result::Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|f| f.to_string_lossy().starts_with(&format!("{fname}.bak.")))
                })
                .collect();
            baks.sort();
            while baks.len() > 10 {
                let _ = fs::remove_file(baks.remove(0));
            }
        }
    }
    let tmp = format!("{path}.tmp");
    fs::write(&tmp, content).map_err(|e| format!("写入失败: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("写入失败: {e}"))?;
    Ok(bak)
}

// 延迟 1 秒后重新执行自身，让配置生效（保存历史数据，沿用随机管理员密码）
pub fn schedule_restart() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(1000));
        let snap = crate::config_snapshot();
        if snap.history.enabled {
            crate::history::save(&snap.history);
        }
        restart_now();
    });
}

#[cfg(unix)]
fn restart_now() {
    use std::os::unix::process::CommandExt;
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            error!("restart: current_exe err {e:?}");
            std::process::exit(0);
        }
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(std::env::args_os().skip(1));
    let snap = crate::config_snapshot();
    if let Some(u) = &snap.admin_user {
        cmd.env(RT_ADMIN_USER, u);
    }
    if let Some(p) = &snap.admin_pass {
        cmd.env(RT_ADMIN_PASS, p);
    }
    if let Some(s) = &snap.jwt_secret {
        cmd.env(RT_JWT_SECRET, s);
    }
    eprintln!("♻️  config changed, restarting ...");
    let e = cmd.exec();
    // exec 失败则退出，交给 systemd / docker 重启
    error!("restart exec err {e:?}, exit");
    std::process::exit(0);
}

#[cfg(not(unix))]
fn restart_now() {
    // 非 unix 直接退出，交给服务管理器重启
    std::process::exit(0);
}

pub async fn get_raw(_claims: Claims) -> Json<Value> {
    let Some(path) = config_path() else {
        return Json(json!({ "code": 1, "message": "cloud 模式（环境变量配置）不支持在线编辑" }));
    };
    match fs::read_to_string(path) {
        Ok(content) => Json(json!({ "code": 0, "editable": true, "path": path, "content": content })),
        Err(e) => Json(json!({ "code": 1, "message": format!("读取 {path} 失败: {e}") })),
    }
}

#[derive(Debug, Deserialize)]
pub struct RawReq {
    content: String,
    #[serde(default)]
    dry_run: bool,
}

pub async fn save_raw(_claims: Claims, Json(req): Json<RawReq>) -> Response {
    let Some(path) = config_path() else {
        return err(StatusCode::BAD_REQUEST, "cloud 模式不支持在线编辑");
    };
    if let Err(e) = validate(&req.content) {
        return err(StatusCode::BAD_REQUEST, &e);
    }
    if req.dry_run {
        return (
            StatusCode::OK,
            Json(json!({ "code": 0, "message": "校验通过" })),
        )
            .into_response();
    }
    // validate 已过，from_str 不会 panic；走 from_str 拿 startup 同款规整
    //（ndd→expire 回填、admin 随机密码沿用），再热加载。
    let Some(mut next) = crate::config::from_str(&req.content) else {
        return err(StatusCode::BAD_REQUEST, "配置解析失败");
    };
    next.rebuild_maps();
    let cur = crate::config_snapshot();
    let need_restart = next.http_addr != cur.http_addr
        || next.grpc_addr != cur.grpc_addr
        || next.tls_dir != cur.tls_dir
        || next.https_addr != cur.https_addr
        || next.tls_cert != cur.tls_cert
        || next.tls_key != cur.tls_key;
    match write_config(path, &req.content) {
        Ok(bak) => {
            push_config(next);
            let mut msg = format!("已保存，旧配置备份为 {bak}，已热加载生效");
            if need_restart {
                msg.push_str("；监听地址已改，需点「重启服务端」生效");
            }
            (
                StatusCode::OK,
                Json(json!({ "code": 0, "message": msg })),
            )
                .into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

pub async fn restart(_claims: Claims) -> Response {
    schedule_restart();
    (
        StatusCode::OK,
        Json(json!({ "code": 0, "message": "服务端正在重启（约 2 秒），页面稍后自动恢复" })),
    )
        .into_response()
}
