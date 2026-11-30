#![deny(warnings)]
#![allow(clippy::struct_excessive_bools)]
use serde::{Deserialize, Serialize};
use stat_common::server_status::{DiskInfo, IpInfo, PingResult, SysInfo};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn default_as_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostStat {
    pub name: String,
    #[serde(default = "Default::default")]
    pub alias: String,
    #[serde(rename = "type", default = "Default::default")]
    pub host_type: String,
    #[serde(default = "Default::default")]
    pub location: String,
    #[serde(default = "default_as_true")]
    pub notify: bool,
    #[serde(default = "bool::default")]
    pub vnstat: bool,

    #[serde(default = "default_as_true")]
    pub online4: bool,
    #[serde(default = "default_as_true")]
    pub online6: bool,

    #[serde(rename(deserialize = "uptime"), skip_serializing)]
    pub uptime: u64,
    #[serde(rename(serialize = "uptime"), skip_deserializing)]
    pub uptime_str: String,

    pub load_1: f64,
    pub load_5: f64,
    pub load_15: f64,

    pub ping_10010: f64,
    pub ping_189: f64,
    pub ping_10086: f64,
    pub time_10010: f64,
    pub time_189: f64,
    pub time_10086: f64,

    #[serde(rename(deserialize = "tcp"))]
    pub tcp_count: u32,
    #[serde(rename(deserialize = "udp"))]
    pub udp_count: u32,
    #[serde(rename(deserialize = "process"))]
    pub process_count: u32,
    #[serde(rename(deserialize = "thread"))]
    pub thread_count: u32,

    pub network_rx: u64,
    pub network_tx: u64,
    pub network_in: u64,
    pub network_out: u64,

    #[serde(default)]
    pub last_network_in: u64,
    #[serde(default)]
    pub last_network_out: u64,

    pub cpu: f64,
    pub memory_total: u64,
    pub memory_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub hdd_total: u64,
    pub hdd_used: u64,

    #[serde(skip_deserializing)]
    pub labels: String,
    #[serde(skip_deserializing)]
    pub custom: String,

    #[serde(skip_serializing)]
    pub ip_info: Option<IpInfo>,
    #[serde(skip_serializing)]
    pub sys_info: Option<SysInfo>,

    // group
    #[serde(default = "Default::default")]
    pub gid: String,
    #[serde(default = "Default::default")]
    pub weight: u64,
    // 分组 / 月流量上限 / 公开备注（随 stats.json 下发；私密 remark 不进这里）
    #[serde(default = "Default::default")]
    pub group: String,
    #[serde(default = "u64::default")]
    pub traffic_limit: u64,
    #[serde(default = "Default::default")]
    pub traffic_limit_type: String,
    #[serde(default = "Default::default")]
    pub public_remark: String,
    // 首页是否显示三网延迟（随 stats.json 下发；默认显示）
    #[serde(default = "default_as_true")]
    pub show_latency: bool,

    // user data
    #[serde(skip_deserializing)]
    pub latest_ts: u64,

    #[serde(skip_serializing, skip_deserializing)]
    pub pos: usize,
    #[serde(skip_serializing, skip_deserializing)]
    pub disabled: bool,

    // false: KiB (1024), true: KB (1000)
    #[serde(default = "Default::default")]
    pub si: bool,
    #[serde(default = "Default::default", skip_serializing)]
    pub disks: Vec<DiskInfo>,

    // [komari] 自定义延迟监测结果
    #[serde(default = "Default::default")]
    pub ping_results: Vec<PingResult>,
    // [komari] 到期 / 价格信息 (来自服务端配置)
    #[serde(skip_deserializing)]
    pub expire: String,
    #[serde(skip_deserializing)]
    pub expire_days: Option<i64>,
    #[serde(skip_deserializing)]
    pub price: String,
    #[serde(skip_deserializing)]
    pub billing: String,
    #[serde(skip_serializing, skip_deserializing)]
    pub hidden: bool,
    // [P0-1] 告警详情（仅在发给 notifier 的克隆上填写，绝不写进 stat_map 存量条目；
    // 序列化保留，与 expire 系列同口径，log/webhook 的 host 序列化能看到它）
    #[serde(default = "Default::default", skip_deserializing)]
    pub alert_detail: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StatsResp {
    pub updated: u64,
    pub servers: Vec<Arc<HostStat>>,
}
impl StatsResp {
    pub fn new() -> Self {
        Self {
            updated: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs(),
            servers: Vec::new(),
        }
    }
}
