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
    // public_remark 公开（进 stats.json，首页名字旁显示；show_remark=false 时不显示）
    #[serde(default = "Default::default")]
    pub remark: String,
    #[serde(default = "Default::default")]
    pub public_remark: String,
    // 首页是否显示公开备注（默认显示）
    #[serde(default = "default_as_true")]
    pub show_remark: bool,
    // 首页是否显示三网延迟（默认显示；关掉后名字格不显示延迟行）
    #[serde(default = "default_as_true")]
    pub show_latency: bool,
    // [komari] 到期 / 价格 / 计费周期 / 隐藏
    #[serde(default = "Default::default")]
    pub expire: String,
    #[serde(default = "Default::default")]
    pub price: String,
    #[serde(default = "Default::default")]
    pub billing: String,
    #[serde(default = "bool::default")]
    pub hidden: bool,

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

    // [komari]
    #[serde(default = "Default::default")]
    pub expire: String,
    #[serde(default = "Default::default")]
    pub price: String,
    #[serde(default = "Default::default")]
    pub billing: String,
    #[serde(default = "Default::default")]
    pub remark: String,
    #[serde(default = "bool::default")]
    pub hidden: bool,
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
            expire: self.expire.clone(),
            price: self.price.clone(),
            billing: self.billing.clone(),
            // 分组备注是公开口径，进节点的 public_remark
            public_remark: self.remark.clone(),
            hidden: self.hidden,
            ..Default::default()
        }
    }
}

// [komari] 延迟监测任务, 通过一键安装脚本 /i 下发到客户端
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PingTask {
    pub name: String,
    // tcp: "host:port" ; icmp: "icmp:host"
    pub target: String,
}

fn default_history_interval() -> u64 {
    60
}
fn default_history_retention() -> u64 {
    72
}
fn default_history_file() -> String {
    "history.json".to_string()
}

// [komari] 历史负载 / 延迟记录
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HistoryConfig {
    #[serde(default = "default_as_true")]
    pub enabled: bool,
    // 采样间隔, 秒
    #[serde(default = "default_history_interval")]
    pub interval: u64,
    // 保留时长, 小时
    #[serde(default = "default_history_retention")]
    pub retention_hours: u64,
    #[serde(default = "default_history_file")]
    pub file: String,
}
impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: default_history_interval(),
            retention_hours: default_history_retention(),
            file: default_history_file(),
        }
    }
}

fn default_expire_days() -> Vec<i64> {
    vec![7, 3, 1, 0]
}
fn default_expire_hour() -> u32 {
    10
}
fn default_expire_tpl() -> String {
    "⏰ {{host.location}} {{host.alias}} {% if host.expire_days < 0 %}已过期 {{ -host.expire_days }} 天{% elif host.expire_days == 0 %}今天到期{% else %}还有 {{host.expire_days}} 天到期{% endif %}（{{host.expire}}{% if host.price %}，{{host.price}}{% endif %}{% if host.billing %}/{{host.billing}}{% endif %}）".to_string()
}

// [komari] 到期提醒
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExpireNotifyConfig {
    #[serde(default = "bool::default")]
    pub enabled: bool,
    // 剩余天数命中列表时提醒; 已过期(负数)每天提醒, 直到 overdue_days
    #[serde(default = "default_expire_days")]
    pub days: Vec<i64>,
    #[serde(default = "Default::default")]
    pub overdue_days: i64,
    // 每天几点(服务器本地时间)之后发送
    #[serde(default = "default_expire_hour")]
    pub hour: u32,
    #[serde(default = "default_expire_tpl")]
    pub tpl: String,
}
impl Default for ExpireNotifyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            days: default_expire_days(),
            overdue_days: 0,
            hour: default_expire_hour(),
            tpl: default_expire_tpl(),
        }
    }
}

fn default_web_theme() -> String {
    "default".to_string()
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
    // HTTPS（浏览器用）：https_addr 为空 = 不开；证书/私钥是 PEM 文件路径，
    // 后台可改，改完需重启服务端才生效。HTTP 监听（http_addr）不受影响，
    // 客户端继续走 HTTP 上报。
    #[serde(default = "Default::default")]
    pub https_addr: String,
    #[serde(default = "Default::default")]
    pub tls_cert: String,
    #[serde(default = "Default::default")]
    pub tls_key: String,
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

    // [komari] 新增
    // 首页主题: default (原版) | komari (卡片式面板 /dash)
    #[serde(default = "default_web_theme")]
    pub web_theme: String,
    #[serde(default = "Default::default")]
    pub site_name: String,
    #[serde(default = "Default::default")]
    pub ping_tasks: Vec<PingTask>,
    #[serde(default = "Default::default")]
    pub history: HistoryConfig,
    #[serde(default = "Default::default")]
    pub expire_notify: ExpireNotifyConfig,
    // 一键安装脚本的客户端下载地址(可选), 用于下发本改版客户端
    // 变量 {arch} 会被替换为 x86_64 / aarch64
    #[serde(default = "Default::default")]
    pub client_download_url: String,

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
            // 注意：alias 为空时不要在这里填成 name——空 alias 就是“没别名”，
            // 首页/统计层按 name 显示（stats.rs 补齐 + 后台 alias 为准）。
            // 之前这里会把清空的 alias 又写回 name，导致后台“去掉 alias 保存”
            // 在首页上看不出变化。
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
        if host.expire.is_empty() {
            host.expire = label_value(&host.labels, "ndd");
        }
        if host.monthstart < 1 || host.monthstart > 31 {
            host.monthstart = 1;
        }
        host.weight = 10000_u64 - idx as u64;
        o.hosts_map.insert(host.name.clone(), host.clone());
    }

    for (idx, group) in o.hosts_group.iter_mut().enumerate() {
        if group.expire.is_empty() {
            group.expire = label_value(&group.labels, "ndd");
        }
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

    // [komari] 后台保存配置后自动重启时, 沿用之前随机生成的账号密码
    if o.admin_user.as_ref().is_none_or(String::is_empty) {
        o.admin_user = env::var(crate::admin::RT_ADMIN_USER).ok().filter(|v| !v.is_empty());
    }
    if o.admin_pass.as_ref().is_none_or(String::is_empty) {
        o.admin_pass = env::var(crate::admin::RT_ADMIN_PASS).ok().filter(|v| !v.is_empty());
    }
    if o.jwt_secret.as_ref().is_none_or(String::is_empty) {
        o.jwt_secret = env::var(crate::admin::RT_JWT_SECRET).ok().filter(|v| !v.is_empty());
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

// labels = "os=centos;ndd=2022/11/25;" => label_value(labels, "ndd") = "2022/11/25"
pub fn label_value(labels: &str, key: &str) -> String {
    for kv in labels.split(';') {
        if let Some((k, v)) = kv.split_once('=') {
            if k.trim() == key {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

// [komari] 计算距离到期的天数, 支持 2025-01-31 / 2025/01/31 / 2025.01.31
pub fn expire_days(expire: &str) -> Option<i64> {
    let s = expire.trim();
    if s.is_empty() {
        return None;
    }
    let norm = s.replace(['/', '.'], "-");
    let date = chrono::NaiveDate::parse_from_str(&norm, "%Y-%m-%d").ok()?;
    let today = chrono::Local::now().date_naive();
    Some((date - today).num_days())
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
