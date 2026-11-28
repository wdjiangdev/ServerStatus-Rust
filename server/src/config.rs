#![deny(warnings)]
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::env;
use std::fs;
use uuid::Uuid;

use crate::notifier;

fn default_as_true() -> bool {
    true
}
fn default_limit_type() -> String {
    "max".to_string()
}
fn default_grpc_addr() -> String {
    "0.0.0.0:9394".to_string()
}
fn default_http_addr() -> String {
    "0.0.0.0:8080".to_string()
}
fn default_workspace() -> String {
    "/opt/ServerStatus".to_string()
}
fn default_tls_dir() -> String {
    "tls".to_string()
}
fn default_ping_cm() -> String {
    "cm.tz.cloudcpp.com:80".to_string()
}
fn default_ping_ct() -> String {
    "ct.tz.cloudcpp.com:80".to_string()
}
fn default_ping_cu() -> String {
    "cu.tz.cloudcpp.com:80".to_string()
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Host {
    pub name: String,
    pub password: String,
    #[serde(default = "Default::default")]
    pub alias: String,
    #[serde(default = "Default::default")]
    pub location: String,
    #[serde(default = "Default::default")]
    pub r#type: String,
    #[serde(default = "u32::default")]
    pub monthstart: u32,
    #[serde(default = "default_as_true")]
    pub notify: bool,
    #[serde(default = "bool::default")]
    pub disabled: bool,
    #[serde(default = "Default::default")]
    pub labels: String,
    // 分组（Komari clients.group 对照）：自由字符串，首页页签按它筛
    #[serde(default = "Default::default")]
    pub group: String,
    // 月流量上限（字节，0=不限）+ 计量方式 max=上下行较大者 / sum=上下行之和
    #[serde(default = "u64::default")]
    pub traffic_limit: u64,
    #[serde(default = "default_limit_type")]
    pub traffic_limit_type: String,
    // 备注：remark 私密（只进 config 与后台 API，永不进 stats.json）；
    // public_remark 公开（进 stats.json，首页名字旁显示）
    #[serde(default = "Default::default")]
    pub remark: String,
    #[serde(default = "Default::default")]
    pub public_remark: String,

    #[serde(skip_serializing, skip_deserializing)]
    pub last_network_in: u64,
    #[serde(skip_serializing, skip_deserializing)]
    pub last_network_out: u64,

    // user data
    #[serde(skip_serializing, skip_deserializing)]
    pub pos: usize,
    #[serde(default = "Default::default", skip_serializing)]
    pub weight: u64,
    #[serde(default = "Default::default")]
    pub gid: String,
    #[serde(default = "Default::default", skip_serializing)]
    pub latest_ts: u64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct HostGroup {
    pub gid: String,
    pub password: String,
    #[serde(default = "Default::default")]
    pub location: String,
    #[serde(default = "Default::default")]
    pub r#type: String,
    #[serde(default = "default_as_true")]
    pub notify: bool,
    // user data
    #[serde(skip_serializing, skip_deserializing)]
    pub pos: usize,
    #[serde(default = "Default::default", skip_serializing)]
    pub weight: u64,
    #[serde(default = "Default::default")]
    pub labels: String,
}

impl HostGroup {
    pub fn inst_host(&self, name: &str) -> Host {
        Host {
            name: name.to_owned(),
            gid: self.gid.clone(),
            password: self.password.clone(),
            location: self.location.clone(),
            r#type: self.r#type.clone(),
            monthstart: 1,
            notify: self.notify,
            pos: self.pos,
            weight: self.weight,
            labels: self.labels.clone(),
            // 动态注册的节点自动带上注册组作为分组
            group: self.gid.clone(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Config {
    #[serde(default = "default_http_addr")]
    pub http_addr: String,
    #[serde(default = "default_grpc_addr")]
    pub grpc_addr: String,
    #[serde(default = "Default::default")]
    pub notify_interval: u64,
    #[serde(default = "Default::default")]
    pub offline_threshold: u64,
    #[serde(default = "Default::default")]
    pub grpc_tls: u32,
    #[serde(default = "default_tls_dir")]
    pub tls_dir: String,
    // admin user & pass
    pub admin_user: Option<String>,
    pub admin_pass: Option<String>,
    pub jwt_secret: Option<String>,

    #[serde(default = "Default::default")]
    pub tgbot: notifier::tgbot::Config,
    #[serde(default = "Default::default")]
    pub wechat: notifier::wechat::Config,
    #[serde(default = "Default::default")]
    pub email: notifier::email::Config,
    #[serde(default = "Default::default")]
    pub log: notifier::log::Config,
    #[serde(default = "Default::default")]
    pub webhook: notifier::webhook::Config,

    #[serde(default = "Default::default")]
    pub hosts: Vec<Host>,
    #[serde(default = "Default::default")]
    pub hosts_group: Vec<HostGroup>,
    #[serde(default = "Default::default")]
    pub group_gc: u64,
    // 三网延迟探测目标（host:port）：客户端启动拉取一次，之后每 5 分钟
    // 轮询 /api/ping-targets，目标变了自动切换、不重启客户端
    #[serde(default = "default_ping_cm")]
    pub ping_cm: String,
    #[serde(default = "default_ping_ct")]
    pub ping_ct: String,
    #[serde(default = "default_ping_cu")]
    pub ping_cu: String,

    // deploy
    #[serde(default = "Default::default")]
    pub server_url: String,
    #[serde(default = "default_workspace")]
    pub workspace: String,

    #[serde(skip_serializing, skip_deserializing)]
    pub hosts_map: HashMap<String, Host>,

    #[serde(skip_serializing, skip_deserializing)]
    pub hosts_group_map: HashMap<String, HostGroup>,
}

impl Config {
    pub fn auth(&self, user: &str, pass: &str) -> bool {
        if let Some(o) = self.hosts_map.get(user) {
            return pass.eq(o.password.as_str());
        }
        false
    }
    pub fn group_auth(&self, gid: &str, pass: &str) -> bool {
        if let Some(o) = self.hosts_group_map.get(gid) {
            return pass.eq(o.password.as_str());
        }
        false
    }
    pub fn admin_auth(&self, user: &str, pass: &str) -> bool {
        if let (Some(u), Some(p)) = (self.admin_user.as_ref(), self.admin_pass.as_ref()) {
            return user.eq(u.as_str()) && pass.eq(p.as_str());
        }
        false
    }

    pub fn to_json_value(&self) -> Result<Value> {
        serde_json::to_value(self).map_err(anyhow::Error::new)
    }

    /// Rebuild hosts_map / hosts_group_map from hosts / hosts_group.
    /// Same rules as from_str: alias defaults to name, monthstart clamped,
    /// weight derived from position.
    pub fn rebuild_maps(&mut self) {
        self.hosts_map = HashMap::new();
        for (idx, host) in self.hosts.iter_mut().enumerate() {
            host.pos = idx;
            if host.alias.is_empty() {
                host.alias = host.name.clone();
            }
            if host.monthstart < 1 || host.monthstart > 31 {
                host.monthstart = 1;
            }
            host.weight = 10000_u64 - idx as u64;
            // runtime counters must not leak into the saved file
            host.last_network_in = 0;
            host.last_network_out = 0;
            self.hosts_map.insert(host.name.clone(), host.clone());
        }
        self.hosts_group_map = HashMap::new();
        for (idx, group) in self.hosts_group.iter_mut().enumerate() {
            group.pos = idx;
            group.weight = (10000 - (1 + idx) * 100) as u64;
            self.hosts_group_map.insert(group.gid.clone(), group.clone());
        }
        if self.offline_threshold < 30 {
            self.offline_threshold = 30;
        }
        if self.notify_interval < 30 {
            self.notify_interval = 30;
        }
        if self.group_gc < 30 {
            self.group_gc = 30;
        }
    }

    /// Persist the current config to `path` as TOML.
    /// Writes a `.bak` copy first. Runtime maps/counters are skipped
    /// via serde attributes, so the file stays clean and re-loadable.
    pub fn save_to_file(&self, path: &str) -> Result<()> {
        let bak = format!("{path}.bak");
        let _ = fs::copy(path, &bak);
        let text = toml::to_string_pretty(self).map_err(anyhow::Error::new)?;
        fs::write(path, text).map_err(anyhow::Error::new)
    }

    // pub fn to_string(&self) -> Result<String> {
    //     serde_json::to_string(&self).map_err(anyhow::Error::new)
    // }
}

pub fn from_str(content: &str) -> Option<Config> {
    let mut o = toml::from_str::<Config>(content).unwrap();
    o.hosts_map = HashMap::new();

    for (idx, host) in o.hosts.iter_mut().enumerate() {
        host.pos = idx;
        if host.alias.is_empty() {
            host.alias = host.name.clone();
        }
        if host.monthstart < 1 || host.monthstart > 31 {
            host.monthstart = 1;
        }
        host.weight = 10000_u64 - idx as u64;
        o.hosts_map.insert(host.name.clone(), host.clone());
    }

    for (idx, group) in o.hosts_group.iter_mut().enumerate() {
        group.pos = idx;
        group.weight = (10000 - (1 + idx) * 100) as u64;
        o.hosts_group_map.insert(group.gid.clone(), group.clone());
    }

    if o.offline_threshold < 30 {
        o.offline_threshold = 30;
    }
    if o.notify_interval < 30 {
        o.notify_interval = 30;
    }
    if o.group_gc < 30 {
        o.group_gc = 30;
    }

    if o.admin_user.is_none() || o.admin_user.as_ref()?.is_empty() {
        o.admin_user = Some("admin".to_string());
    }
    if o.admin_pass.is_none() || o.admin_pass.as_ref()?.is_empty() {
        o.admin_pass = Some(Uuid::new_v4().to_string());
    }
    if o.jwt_secret.is_none() || o.jwt_secret.as_ref()?.is_empty() {
        o.jwt_secret = Some(Uuid::new_v4().to_string());
    }

    eprintln!("✨ admin_user: {}", o.admin_user.as_ref()?);
    eprintln!("✨ admin_pass: {}", o.admin_pass.as_ref()?);

    Some(o)
}

pub fn from_env() -> Option<Config> {
    from_str(
        env::var("SRV_CONF")
            .expect("can't load config from env `SRV_CONF")
            .as_str(),
    )
}

pub fn from_file(cfg: &str) -> Option<Config> {
    fs::read_to_string(cfg)
        .map(|contents| from_str(contents.as_str()))
        .ok()?
}

pub fn test_from_file(cfg: &str) -> Result<Config> {
    fs::read_to_string(cfg)
        .map(|contents| toml::from_str::<Config>(&contents))
        .unwrap()
        .map_err(anyhow::Error::new)
}
