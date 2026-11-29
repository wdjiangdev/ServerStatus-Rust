// [komari] 历史负载 / 延迟记录
// 每隔 history.interval 秒对每台在线主机采样一次, 保存在内存环形队列中,
// 定期落盘到 history.file, 重启后自动加载.
#![allow(clippy::cast_precision_loss)]
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::sync::{Arc, LazyLock, Mutex};

use crate::config::HistoryConfig;
use crate::payload::HostStat;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Point {
    pub ts: u64,
    pub cpu: f64,
    pub mem: f64,
    pub swap: f64,
    pub hdd: f64,
    pub load1: f64,
    pub rx: u64,
    pub tx: u64,
    pub tcp: u32,
    pub udp: u32,
    pub process: u32,
    // 内置三网 tcp ping: [cu, ct, cm] 延迟(ms) 与丢包(%)
    pub isp_time: [f64; 3],
    pub isp_loss: [f64; 3],
    // 自定义延迟任务: name => (latency ms, loss %)
    #[serde(default)]
    pub ping: BTreeMap<String, (f64, f64)>,
}

fn pct(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        used as f64 * 100.0 / total as f64
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

impl Point {
    pub fn from_stat(ts: u64, s: &HostStat) -> Self {
        let mut ping = BTreeMap::new();
        for r in &s.ping_results {
            let name = if r.name.is_empty() { r.target.clone() } else { r.name.clone() };
            ping.insert(name, (round2(r.latency), round2(r.loss)));
        }
        Self {
            ts,
            cpu: round2(s.cpu),
            mem: round2(pct(s.memory_used, s.memory_total)),
            swap: round2(pct(s.swap_used, s.swap_total)),
            hdd: round2(pct(s.hdd_used, s.hdd_total)),
            load1: round2(s.load_1),
            rx: s.network_rx,
            tx: s.network_tx,
            tcp: s.tcp_count,
            udp: s.udp_count,
            process: s.process_count,
            isp_time: [s.time_10010, s.time_189, s.time_10086],
            isp_loss: [s.ping_10010, s.ping_189, s.ping_10086],
            ping,
        }
    }
}

#[derive(Default)]
pub struct History {
    pub data: HashMap<String, VecDeque<Point>>,
}

pub static G_HISTORY: LazyLock<Arc<Mutex<History>>> = LazyLock::new(|| Arc::new(Mutex::new(History::default())));

pub fn load(cfg: &HistoryConfig) {
    let Ok(contents) = fs::read_to_string(&cfg.file) else {
        return;
    };
    match serde_json::from_str::<HashMap<String, VecDeque<Point>>>(&contents) {
        Ok(data) => {
            let n: usize = data.values().map(VecDeque::len).sum();
            if let Ok(mut h) = G_HISTORY.lock() {
                h.data = data;
            }
            eprintln!("✨ history loaded from {}, {} points", cfg.file, n);
        }
        Err(err) => {
            warn!("ignore invalid history file {} => {err:?}", cfg.file);
        }
    }
}

pub fn save(cfg: &HistoryConfig) {
    let json = {
        let Ok(h) = G_HISTORY.lock() else { return };
        serde_json::to_string(&h.data).unwrap_or_default()
    };
    let tmp = format!("{}.tmp", cfg.file);
    if fs::write(&tmp, json).is_ok() {
        let _ = fs::rename(&tmp, &cfg.file);
        trace!("save history succ!");
    } else {
        error!("save history {} fail!", cfg.file);
    }
}

pub fn record(cfg: &HistoryConfig, now: u64, servers: &[Arc<HostStat>], offline_threshold: u64) {
    let keep_from = now.saturating_sub(cfg.retention_hours * 3600);
    let Ok(mut h) = G_HISTORY.lock() else { return };
    for s in servers {
        let online = s.latest_ts + offline_threshold >= now;
        if !online {
            continue;
        }
        let q = h.data.entry(s.name.clone()).or_default();
        q.push_back(Point::from_stat(now, s));
        while q.front().is_some_and(|p| p.ts < keep_from) {
            q.pop_front();
        }
    }
    // 清理很久没数据的主机
    h.data.retain(|_, q| q.back().is_some_and(|p| p.ts >= keep_from));
}

// 列式输出, 体积更小, 前端方便画图
pub fn query(name: &str, hours: u64, now: u64) -> Value {
    let from = now.saturating_sub(hours * 3600);
    let Ok(h) = G_HISTORY.lock() else {
        return json!({});
    };
    let empty = VecDeque::new();
    let q = h.data.get(name).unwrap_or(&empty);
    let pts: Vec<&Point> = q.iter().filter(|p| p.ts >= from).collect();

    let mut names: Vec<String> = Vec::new();
    for p in &pts {
        for k in p.ping.keys() {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
    }
    let mut ping = Map::new();
    for n in &names {
        let lat: Vec<Value> = pts
            .iter()
            .map(|p| p.ping.get(n).map_or(Value::Null, |v| json!(v.0)))
            .collect();
        let loss: Vec<Value> = pts
            .iter()
            .map(|p| p.ping.get(n).map_or(Value::Null, |v| json!(v.1)))
            .collect();
        ping.insert(n.clone(), json!({"latency": lat, "loss": loss}));
    }

    json!({
        "name": name,
        "hours": hours,
        "ts": pts.iter().map(|p| p.ts).collect::<Vec<_>>(),
        "cpu": pts.iter().map(|p| p.cpu).collect::<Vec<_>>(),
        "mem": pts.iter().map(|p| p.mem).collect::<Vec<_>>(),
        "swap": pts.iter().map(|p| p.swap).collect::<Vec<_>>(),
        "hdd": pts.iter().map(|p| p.hdd).collect::<Vec<_>>(),
        "load1": pts.iter().map(|p| p.load1).collect::<Vec<_>>(),
        "rx": pts.iter().map(|p| p.rx).collect::<Vec<_>>(),
        "tx": pts.iter().map(|p| p.tx).collect::<Vec<_>>(),
        "tcp": pts.iter().map(|p| p.tcp).collect::<Vec<_>>(),
        "udp": pts.iter().map(|p| p.udp).collect::<Vec<_>>(),
        "process": pts.iter().map(|p| p.process).collect::<Vec<_>>(),
        "isp": {
            "联通": {"latency": pts.iter().map(|p| p.isp_time[0]).collect::<Vec<_>>(), "loss": pts.iter().map(|p| p.isp_loss[0]).collect::<Vec<_>>()},
            "电信": {"latency": pts.iter().map(|p| p.isp_time[1]).collect::<Vec<_>>(), "loss": pts.iter().map(|p| p.isp_loss[1]).collect::<Vec<_>>()},
            "移动": {"latency": pts.iter().map(|p| p.isp_time[2]).collect::<Vec<_>>(), "loss": pts.iter().map(|p| p.isp_loss[2]).collect::<Vec<_>>()},
        },
        "ping": ping,
    })
}
