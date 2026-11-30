#![allow(unused)]
use anyhow::Result;
use chrono::{Datelike, Local, Timelike};
use once_cell::sync::OnceCell;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::sync_channel;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{ExpireNotifyConfig, HistoryConfig, Host, HostGroup};
use crate::notifier::{Event, Notifier};
use crate::payload::{HostStat, StatsResp};
use std::sync::RwLock;

const SAVE_INTERVAL: u64 = 60;
const OS_LIST: [&str; 10] = [
    "centos", "debian", "ubuntu", "arch", "windows", "macos", "pi", "android", "linux", "freebsd",
];

static STAT_SENDER: OnceCell<SyncSender<Cow<HostStat>>> = OnceCell::new();

pub struct StatsMgr {
    resp_json: Arc<Mutex<String>>,
    stats_data: Arc<Mutex<StatsResp>>,
    // Shared with the admin API: admin edits replace these maps in place,
    // so new hosts can report without a server restart.
    pub hosts_map: Arc<Mutex<HashMap<String, Host>>>,
    pub hosts_group_map: Arc<Mutex<HashMap<String, HostGroup>>>,
    // Shared config for hot-reloadable thresholds (offline_threshold,
    // notify_interval, group_gc). Threads read it each tick.
    pub config: Arc<RwLock<crate::config::Config>>,
    // Last-seen report source IP per host (from the TCP peer address of the
    // /report connection, i.e. the node's public IP as the server sees it).
    // Admin-only: never copied into HostStat / stats.json.
    last_ip: Arc<Mutex<HashMap<String, String>>>,
    // Last-seen client-reported outbound public IPv6 per host (the client
    // captures it from its own v6 probe connection; empty when the node
    // has no v6). Admin-only, like last_ip.
    last_ipv6: Arc<Mutex<HashMap<String, String>>>,
    // Last-seen client version per host (StatRequest.version, e.g. "1.8.2").
    // Admin-only, like last_ip.
    last_version: Arc<Mutex<HashMap<String, String>>>,
    // Latest report per host, keyed by display name (timer thread rebuilds
    // stats.json from it). Stored on the struct so a rename can move the
    // entry (rename_stat) instead of leaving a stale offline row.
    stat_map: Arc<Mutex<HashMap<String, Arc<HostStat>>>>,
}

impl StatsMgr {
    pub fn new() -> Self {
        Self {
            resp_json: Arc::new(Mutex::new("{}".to_string())),
            stats_data: Arc::new(Mutex::new(StatsResp::new())),
            hosts_map: Arc::new(Mutex::new(HashMap::new())),
            hosts_group_map: Arc::new(Mutex::new(HashMap::new())),
            config: Arc::new(RwLock::new(crate::config::Config::default())),
            last_ip: Arc::new(Mutex::new(HashMap::new())),
            last_ipv6: Arc::new(Mutex::new(HashMap::new())),
            last_version: Arc::new(Mutex::new(HashMap::new())),
            stat_map: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Record the source IP of a host's latest report (admin display only).
    pub fn set_ip(&self, name: &str, ip: String) {
        if let Ok(mut m) = self.last_ip.lock() {
            m.insert(name.to_string(), ip);
        }
    }

    /// Last-seen report source IP for one host, if any.
    pub fn get_ip(&self, name: &str) -> Option<String> {
        self.last_ip.lock().ok().and_then(|m| m.get(name).cloned())
    }

    /// Record a host's client-reported outbound public IPv6 (admin display only).
    pub fn set_ipv6(&self, name: &str, ipv6: String) {
        if let Ok(mut m) = self.last_ipv6.lock() {
            m.insert(name.to_string(), ipv6);
        }
    }

    /// Record a host's client version (admin display only).
    pub fn set_version(&self, name: &str, version: String) {
        if let Ok(mut m) = self.last_version.lock() {
            m.insert(name.to_string(), version);
        }
    }

    /// Last-seen client version for one host, if any.
    pub fn get_version(&self, name: &str) -> Option<String> {
        self.last_version.lock().ok().and_then(|m| m.get(name).cloned())
    }

    /// Last-seen client-reported outbound public IPv6 for one host, if any.
    pub fn get_ipv6(&self, name: &str) -> Option<String> {
        self.last_ipv6
            .lock()
            .ok()
            .and_then(|m| m.get(name).cloned())
    }

    /// Move a host's live stat entry (plus its admin-only IP/version) from
    /// the old display name to the new one, so a rename leaves no stale
    /// offline row and the next report lands on the same entry.
    /// History is keyed by name and restarts under the new name.
    pub fn rename_stat(&self, old: &str, new: &str) {
        if old == new {
            return;
        }
        if let Ok(mut m) = self.stat_map.lock() {
            if let Some(stat) = m.remove(old) {
                let mut s = (*stat).clone();
                s.name = new.to_string();
                m.insert(new.to_string(), Arc::new(s));
            }
        }
        for map in [&self.last_ip, &self.last_ipv6, &self.last_version] {
            if let Ok(mut m) = map.lock() {
                if let Some(v) = m.remove(old) {
                    m.insert(new.to_string(), v);
                }
            }
        }
    }

    /// Replace hosts/groups in place, preserving per-host runtime state
    /// (last_network_in/out, latest_ts) for hosts that already existed.
    pub fn sync_hosts(&self, hosts: Vec<Host>, groups: Vec<HostGroup>) {
        if let Ok(mut map) = self.hosts_map.lock() {
            let mut next: HashMap<String, Host> = HashMap::new();
            for mut h in hosts {
                if let Some(old) = map.get(&h.name) {
                    h.last_network_in = old.last_network_in;
                    h.last_network_out = old.last_network_out;
                    h.latest_ts = old.latest_ts;
                }
                next.insert(h.name.clone(), h);
            }
            *map = next;
        }
        if let Ok(mut gmap) = self.hosts_group_map.lock() {
            let mut next: HashMap<String, HostGroup> = HashMap::new();
            for g in groups {
                next.insert(g.gid.clone(), g);
            }
            *gmap = next;
        }
    }

    fn load_last_network(hosts_map: &mut HashMap<String, Host>) {
        let contents = fs::read_to_string("stats.json").unwrap_or_default();
        if contents.is_empty() {
            return;
        }

        if let Ok(stats_json) = serde_json::from_str::<serde_json::Value>(contents.as_str()) {
            if let Some(servers) = stats_json["servers"].as_array() {
                for v in servers {
                    if let (Some(name), Some(last_network_in), Some(last_network_out)) = (
                        v["name"].as_str(),
                        v["last_network_in"].as_u64(),
                        v["last_network_out"].as_u64(),
                    ) {
                        if let Some(srv) = hosts_map.get_mut(name) {
                            srv.last_network_in = last_network_in;
                            srv.last_network_out = last_network_out;

                            trace!("{} => last in/out ({}/{}))", &name, last_network_in, last_network_out);
                        }
                    } else {
                        error!("invalid json => {v:?}");
                    }
                }
                trace!("load stats.json succ!");
            }
        } else {
            warn!("ignore invalid stats.json");
        }
    }

    #[allow(clippy::too_many_lines)]
    #[allow(clippy::unnecessary_wraps)]
    pub fn init(
        &mut self,
        cfg: Arc<RwLock<crate::config::Config>>,
        notifies: Arc<Mutex<Vec<Box<dyn Notifier + Send>>>>,
    ) -> Result<()> {
        // Share the live config + maps with the admin API.
        self.config = cfg.clone();
        {
            let snap = cfg.read().unwrap();
            if let Ok(mut m) = self.hosts_map.lock() {
                *m = snap.hosts_map.clone();
            }
            if let Ok(mut g) = self.hosts_group_map.lock() {
                *g = snap.hosts_group_map.clone();
            }
        }
        let hosts_map_base = self.hosts_map.clone();
        let hosts_group_map_base = self.hosts_group_map.clone();

        // load last_network_in/out
        if let Ok(mut hosts_map_guard) = hosts_map_base.lock() {
            Self::load_last_network(&mut hosts_map_guard);
        }

        let (stat_tx, stat_rx) = sync_channel(512);
        STAT_SENDER.set(stat_tx).unwrap();
        let (notifier_tx, notifier_rx) = sync_channel(512);

        let stat_map = self.stat_map.clone();

        // stat_rx thread
        thread::spawn({
            let hosts_map = hosts_map_base.clone();
            let hosts_group_map = hosts_group_map_base.clone();
            let cfg_arc = cfg.clone();
            let stat_map = stat_map.clone();
            let notifier_tx = notifier_tx.clone();

            move || loop {
                while let Ok(mut stat) = stat_rx.recv() {
                    trace!("recv stat `{stat:?}");

                    let mut stat_t = stat.to_mut();

                    // group mode
                    if !stat_t.gid.is_empty() {
                        if stat_t.alias.is_empty() {
                            stat_t.alias = stat_t.name.clone();
                        }

                        if let Ok(mut hosts_map) = hosts_map.lock() {
                            let host = hosts_map.get(&stat_t.name);
                            if host.is_none() || !host.unwrap().gid.eq(&stat_t.gid) {
                                let group = hosts_group_map
                                    .lock()
                                    .ok()
                                    .and_then(|g| g.get(&stat_t.gid).cloned());
                                if let Some(group) = group {
                                    // 名称不变，换组了，更新组配置 & last in/out
                                    let mut inst = group.inst_host(&stat_t.name);
                                    if let Some(o) = host {
                                        inst.last_network_in = o.last_network_in;
                                        inst.last_network_out = o.last_network_out;
                                    }
                                    hosts_map.insert(stat_t.name.clone(), inst);
                                } else {
                                    continue;
                                }
                            }
                        }
                    }

                    //
                    if let Ok(mut hosts_map) = hosts_map.lock() {
                        let host_info = hosts_map.get_mut(&stat_t.name);
                        if host_info.is_none() {
                            error!("invalid stat `{stat_t:?}");
                            continue;
                        }
                        let info = host_info.unwrap();

                        if info.disabled {
                            continue;
                        }

                        // 补齐
                        if stat_t.location.is_empty() {
                            stat_t.location = info.location.clone();
                        }
                        if stat_t.host_type.is_empty() {
                            stat_t.host_type = info.r#type.clone();
                        }
                        stat_t.notify = info.notify && stat_t.notify;
                        stat_t.pos = info.pos;
                        stat_t.disabled = info.disabled;
                        stat_t.weight += info.weight;
                        stat_t.labels = info.labels.clone();
                        stat_t.group = info.group.clone();
                        stat_t.traffic_limit = info.traffic_limit;
                        stat_t.traffic_limit_type = info.traffic_limit_type.clone();
                        // 公开备注：show_remark=false 时不下发（首页可选显示）
                        stat_t.public_remark = if info.show_remark {
                            info.public_remark.clone()
                        } else {
                            String::new()
                        };
                        stat_t.show_latency = info.show_latency;

                        // [komari] 到期 / 价格
                        stat_t.expire = info.expire.clone();
                        stat_t.expire_days = crate::config::expire_days(&info.expire);
                        stat_t.price = info.price.clone();
                        stat_t.billing = info.billing.clone();
                        stat_t.hidden = info.hidden;

                        // !group
                        // 后台 alias 为准：填了就用填的，清空了就显示 name，不再沿用客户端上报的 alias。
                        stat_t.alias = if info.alias.is_empty() {
                            stat_t.name.clone()
                        } else {
                            info.alias.clone()
                        };

                        info.latest_ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
                        stat_t.latest_ts = info.latest_ts;

                        // last_network_in/out
                        if !stat_t.vnstat {
                            let local_now = Local::now();
                            if info.last_network_in == 0
                                || (stat_t.network_in != 0 && info.last_network_in > stat_t.network_in)
                                || (local_now.day() == info.monthstart
                                    && local_now.hour() == 0
                                    && local_now.minute() < 5)
                            {
                                info.last_network_in = stat_t.network_in;
                                info.last_network_out = stat_t.network_out;
                            } else {
                                stat_t.last_network_in = info.last_network_in;
                                stat_t.last_network_out = info.last_network_out;
                            }
                        }

                        // uptime str
                        let day = stat_t.uptime / (3600 * 24);
                        if day > 0 {
                            stat_t.uptime_str = format!("{day} 天");
                        } else {
                            stat_t.uptime_str = format!(
                                "{:02}:{:02}:{:02}",
                                stat_t.uptime / 3600,
                                (stat_t.uptime / 60) % 60,
                                stat_t.uptime % 60
                            );
                        }

                        info!("update stat `{stat_t:?}");
                        if let Ok(mut host_stat_map) = stat_map.lock() {
                            let mut notify_up = false;
                            if let Some(pre_stat) = host_stat_map.get(&stat_t.name) {
                                if stat_t.ip_info.is_none() {
                                    stat_t.ip_info = pre_stat.ip_info.clone();
                                }

                                let offline_threshold = cfg_arc
                                    .read()
                                    .map(|c| c.offline_threshold)
                                    .unwrap_or(30);
                                // [P0-1] 上线判定同样加宽限期：离线时长须超过
                                // offline_threshold + grace 才算真下过线，避免抖动误报上线
                                let grace = info.grace_period_secs;
                                if stat_t.notify && (pre_stat.latest_ts + offline_threshold + grace < stat_t.latest_ts) {
                                    notify_up = true;
                                }
                            }
                            let arc_stat = Arc::new(stat.into_owned());
                            if notify_up {
                                // node up notify
                                notifier_tx.send((Event::NodeUp, Arc::clone(&arc_stat)));
                            }
                            host_stat_map.insert(arc_stat.name.clone(), arc_stat);
                            //trace!("{:?}", host_stat_map);
                        }
                    }
                }
            }
        });

        // timer thread
        thread::spawn({
            let resp_json = self.resp_json.clone();
            let stats_data = self.stats_data.clone();
            let hosts_map = hosts_map_base.clone();
            let cfg_arc = cfg.clone();
            let stat_map = stat_map.clone();
            let notifier_tx = notifier_tx.clone();
            let mut latest_notify_ts = 0_u64;
            let mut latest_save_ts = 0_u64;
            let mut latest_group_gc = 0_u64;
            let mut latest_alert_check_ts = 0_u64;
            // [komari]
            let mut latest_history_ts = 0_u64;
            let mut latest_history_save_ts = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let mut expire_notified: HashMap<String, String> = HashMap::new();
            let mut latest_expire_check_ts = 0_u64;
            // [P0-1] 告警精细化状态
            let mut offline_since: HashMap<String, u64> = HashMap::new(); // name -> 首次离线时刻
            use std::collections::{VecDeque, HashSet};
            let mut load_samples: HashMap<String, VecDeque<(u64, bool)>> = HashMap::new(); // name -> (ts, breached)
            let mut load_triggered: HashSet<String> = HashSet::new(); // 已触发负载告警的主机
            let mut traffic_notified: HashMap<String, (String, u32)> = HashMap::new(); // name -> (YYYY-MM, max_step_reported)
            let mut latest_load_sample_ts = 0_u64;
            let mut latest_traffic_check_ts = 0_u64;
            // [P0-2] 到期自动续期状态
            let mut renew_tried: HashMap<String, String> = HashMap::new(); // name -> 已尝试日期
            let mut latest_renew_check_ts = 0_u64;
            move || loop {
                thread::sleep(Duration::from_millis(500));

                let mut resp = StatsResp::new();
                let now = resp.updated;
                let mut any_notified = false;
                // Hot-reloadable thresholds: read live config each tick.
                let (offline_threshold, notify_interval, group_gc, history_cfg, expire_cfg) =
                    cfg_arc
                        .read()
                        .map(|c| {
                            (
                                c.offline_threshold,
                                c.notify_interval,
                                c.group_gc,
                                c.history.clone(),
                                c.expire_notify.clone(),
                            )
                        })
                        .unwrap_or((
                            30,
                            30,
                            30,
                            HistoryConfig::default(),
                            ExpireNotifyConfig::default(),
                        ));

                // group gc
                if latest_group_gc + group_gc < now {
                    latest_group_gc = now;
                    //
                    if let Ok(mut hm) = hosts_map.lock() {
                        hm.retain(|_, o| o.gid.is_empty() || o.latest_ts + group_gc >= now);
                    }
                    //
                    if let Ok(mut sm) = stat_map.lock() {
                        sm.retain(|_, o| o.gid.is_empty() || o.latest_ts + group_gc >= now);
                    }
                }

                // [P0-1/P0-2] 本轮主机配置快照（宽限期/阈值/续期开关都从这里读）
                let hosts_cfg: HashMap<String, Host> = hosts_map
                    .lock()
                    .map(|m| m.clone())
                    .unwrap_or_default();

                if let Ok(mut host_stat_map) = stat_map.lock() {
                    for (_, stat) in host_stat_map.iter_mut() {
                        if stat.disabled {
                            resp.servers.push(Arc::clone(stat));
                            continue;
                        }
                        let notify_event = {
                            let o = Arc::make_mut(stat);
                            // 30s 下线
                            if o.latest_ts + offline_threshold < now {
                                o.online4 = false;
                                o.online6 = false;
                            }

                            // labels
                            if !o.labels.contains("os=") {
                                if let Some(sys_info) = &o.sys_info {
                                    let os_r = sys_info.os_release.to_lowercase();
                                    for s in &OS_LIST {
                                        if os_r.contains(s) {
                                            if o.labels.is_empty() {
                                                write!(o.labels, "os={s}");
                                            } else {
                                                write!(o.labels, ";os={s}");
                                            }
                                            break;
                                        }
                                    }
                                }
                            }

                            // spec（1C/2G/25G）：按实测硬件自动补，免得每台手动填
                            // labels；memory_total 单位 KB、hdd_total 单位 MB。
                            // 配置里已写 spec= 的优先，不覆盖。
                            if !o.labels.contains("spec=") {
                                if let Some(sys_info) = &o.sys_info {
                                    let cpu = sys_info.cpu_num;
                                    let mem_g =
                                        (o.memory_total as f64 / 1024.0 / 1024.0).round() as u64;
                                    let disk_g = (o.hdd_total as f64 / 1024.0).round() as u64;
                                    if cpu > 0 && mem_g > 0 && disk_g > 0 {
                                        if o.labels.is_empty() {
                                            write!(o.labels, "spec={cpu}C/{mem_g}G/{disk_g}G");
                                        } else {
                                            write!(o.labels, ";spec={cpu}C/{mem_g}G/{disk_g}G");
                                        }
                                    }
                                }
                            }

                            // determine notify event (o is dropped after this block)
                            // [P0-1] NodeDown 加宽限期：离线须超过 offline_threshold + grace
                            // 才报；宽限期内不报也不置 disabled。grace 按主机从 hosts_cfg 读。
                            if o.notify && latest_notify_ts + notify_interval < now {
                                if o.online4 || o.online6 {
                                    Some(Event::Custom)
                                } else {
                                    let grace = hosts_cfg
                                        .get(&o.name)
                                        .map(|h| h.grace_period_secs)
                                        .unwrap_or(0);
                                    if now >= o.latest_ts + offline_threshold + grace {
                                        o.disabled = true;
                                        Some(Event::NodeDown)
                                    } else {
                                        None
                                    }
                                }
                            } else {
                                None
                            }
                        };

                        // client notify — Arc::clone is O(1), no HostStat copy
                        if let Some(event) = notify_event {
                            notifier_tx.send((event, Arc::clone(stat)));
                            any_notified = true;
                        }

                        resp.servers.push(Arc::clone(stat));
                    }
                    if any_notified {
                        latest_notify_ts = now;
                    }
                }

                resp.servers.sort_by(|a, b| {
                    if a.weight != b.weight {
                        return a.weight.cmp(&b.weight).reverse();
                    }
                    if a.pos != b.pos {
                        return a.pos.cmp(&b.pos);
                    }
                    // same group
                    a.alias.cmp(&b.alias)
                });

                // last_network_in/out save /60s
                if latest_save_ts + SAVE_INTERVAL < now {
                    latest_save_ts = now;
                    if !resp.servers.is_empty() {
                        if let Ok(mut file) = File::create("stats.json") {
                            file.write_all(serde_json::to_string(&resp).unwrap().as_bytes());
                            file.flush();
                            trace!("save stats.json succ!");
                        } else {
                            error!("save stats.json fail!");
                        }
                    }
                }
                // [komari] 历史记录
                if history_cfg.enabled {
                    if latest_history_ts + history_cfg.interval.max(10) <= now {
                        latest_history_ts = now;
                        crate::history::record(&history_cfg, now, &resp.servers, offline_threshold);
                    }
                    if latest_history_save_ts + 300 < now {
                        latest_history_save_ts = now;
                        crate::history::save(&history_cfg);
                    }
                }

                // [komari] 到期提醒, 每分钟检查一次
                if expire_cfg.enabled && latest_expire_check_ts + 60 < now {
                    latest_expire_check_ts = now;
                    let local_now = Local::now();
                    if local_now.hour() >= expire_cfg.hour {
                        let today = local_now.format("%Y-%m-%d").to_string();
                        let hosts: Vec<Host> = hosts_map
                            .lock()
                            .map(|hm| hm.values().cloned().collect())
                            .unwrap_or_default();
                        let stats: HashMap<String, Arc<HostStat>> =
                            stat_map.lock().map(|m| m.clone()).unwrap_or_default();
                        for h in hosts {
                            if h.disabled {
                                continue;
                            }
                            let Some(days) = crate::config::expire_days(&h.expire) else {
                                continue;
                            };
                            let hit = expire_cfg.days.contains(&days)
                                || (days < 0 && -days <= expire_cfg.overdue_days);
                            if !hit || expire_notified.get(&h.name).is_some_and(|d| d.eq(&today)) {
                                continue;
                            }
                            expire_notified.insert(h.name.clone(), today.clone());
                            let mut st = stats.get(&h.name).map_or_else(
                                || HostStat {
                                    name: h.name.clone(),
                                    alias: h.alias.clone(),
                                    location: h.location.clone(),
                                    host_type: h.r#type.clone(),
                                    ..Default::default()
                                },
                                |o| (**o).clone(),
                            );
                            st.expire.clone_from(&h.expire);
                            st.expire_days = Some(days);
                            st.price.clone_from(&h.price);
                            st.billing.clone_from(&h.billing);
                            st.public_remark.clone_from(&h.public_remark);
                            if st.alias.is_empty() {
                                st.alias = h.name.clone();
                            }
                            info!("expire notify => {} {} days", h.name, days);
                            notifier_tx.send((Event::Expire, Arc::new(st)));
                        }
                    }
                }

                // [P0-1] 负载阈值告警：每 10 秒采样一次在线主机，窗口内超标
                // 样本占比达到 alert_ratio 才触发；占比回落后自动重新布防。
                if latest_load_sample_ts + 10 <= now {
                    latest_load_sample_ts = now;
                    for stat in &resp.servers {
                        let Some(h) = hosts_cfg.get(&stat.name) else {
                            continue;
                        };
                        if stat.disabled || !stat.notify || !(stat.online4 || stat.online6) {
                            continue;
                        }
                        if h.alert_cpu <= 0.0 && h.alert_mem <= 0.0 && h.alert_disk <= 0.0 {
                            load_samples.remove(&stat.name);
                            load_triggered.remove(&stat.name);
                            continue;
                        }
                        let mem_pct = if stat.memory_total > 0 {
                            stat.memory_used as f64 * 100.0 / stat.memory_total as f64
                        } else {
                            0.0
                        };
                        let disk_pct = if stat.hdd_total > 0 {
                            stat.hdd_used as f64 * 100.0 / stat.hdd_total as f64
                        } else {
                            0.0
                        };
                        let breached = (h.alert_cpu > 0.0 && stat.cpu > h.alert_cpu)
                            || (h.alert_mem > 0.0 && mem_pct > h.alert_mem)
                            || (h.alert_disk > 0.0 && disk_pct > h.alert_disk);
                        let window = h.alert_window_secs.max(10);
                        let dq = load_samples.entry(stat.name.clone()).or_default();
                        dq.push_back((now, breached));
                        while let Some((ts, _)) = dq.front() {
                            if *ts + window < now {
                                dq.pop_front();
                            } else {
                                break;
                            }
                        }
                        if dq.len() >= 3 {
                            let span = dq.back().unwrap().0 - dq.front().unwrap().0;
                            if span as f64 >= window as f64 * 0.8 {
                                let total = dq.len() as f64;
                                let bad = dq.iter().filter(|(_, b)| *b).count() as f64;
                                let ratio_pct = bad * 100.0 / total;
                                if ratio_pct >= h.alert_ratio as f64 {
                                    if load_triggered.insert(stat.name.clone()) {
                                        let th = |v: f64| {
                                            if v > 0.0 {
                                                format!("（阈值 {v:.0}%）")
                                            } else {
                                                String::new()
                                            }
                                        };
                                        let mut st = (**stat).clone();
                                        st.alert_detail = format!(
                                            "⚠️ {} {} 负载告警：CPU {:.1}%{}，内存 {:.1}%{}，磁盘 {:.1}%{}（窗口 {}s 内超标占比 {:.0}%，达到 {}% 才报）",
                                            st.location,
                                            if st.alias.is_empty() { st.name.clone() } else { st.alias.clone() },
                                            st.cpu,
                                            th(h.alert_cpu),
                                            mem_pct,
                                            th(h.alert_mem),
                                            disk_pct,
                                            th(h.alert_disk),
                                            window,
                                            ratio_pct,
                                            h.alert_ratio,
                                        );
                                        info!("load alert => {} ratio {:.0}%", st.name, ratio_pct);
                                        notifier_tx.send((Event::LoadAlert, Arc::new(st)));
                                    }
                                } else {
                                    load_triggered.remove(&stat.name);
                                }
                            }
                        }
                    }
                }

                // [P0-1] 流量超限告警：每分钟查一次，月用量 >=80% 起报，
                // 之后每跨 +5% 阶梯再报一次（每月重置阶梯记录）。
                if latest_traffic_check_ts + 60 <= now {
                    latest_traffic_check_ts = now;
                    let month_key = Local::now().format("%Y-%m").to_string();
                    for stat in &resp.servers {
                        let Some(h) = hosts_cfg.get(&stat.name) else {
                            continue;
                        };
                        if stat.disabled
                            || !stat.notify
                            || !h.traffic_alert
                            || h.traffic_limit == 0
                            || !(stat.online4 || stat.online6)
                        {
                            continue;
                        }
                        let used_in = stat.network_in.saturating_sub(stat.last_network_in);
                        let used_out = stat.network_out.saturating_sub(stat.last_network_out);
                        let used = if h.traffic_limit_type == "sum" {
                            used_in + used_out
                        } else {
                            used_in.max(used_out)
                        };
                        let pct = used as f64 * 100.0 / h.traffic_limit as f64;
                        if pct < 80.0 {
                            continue;
                        }
                        let step = 80 + ((pct - 80.0) / 5.0).floor() as u32 * 5;
                        let already = traffic_notified
                            .get(&stat.name)
                            .map(|(m, s)| if *m == month_key { *s } else { 0 })
                            .unwrap_or(0);
                        if step > already {
                            traffic_notified
                                .insert(stat.name.clone(), (month_key.clone(), step));
                            let mut st = (**stat).clone();
                            st.alert_detail = format!(
                                "📊 {} {} 流量告警：本月已用 {:.2} GiB / 上限 {:.2} GiB（{:.1}%，{} 计量），已跨过 {}% 阶梯",
                                st.location,
                                if st.alias.is_empty() { st.name.clone() } else { st.alias.clone() },
                                used as f64 / 1073741824.0,
                                h.traffic_limit as f64 / 1073741824.0,
                                pct,
                                h.traffic_limit_type,
                                step,
                            );
                            info!("traffic alert => {} {:.1}% step {}", st.name, pct, step);
                            notifier_tx.send((Event::TrafficAlert, Arc::new(st)));
                        }
                    }
                }

                // [P0-2] 到期自动续期：每分钟查一次（不受 expire_notify.enabled
                // 与 hour 门槛限制，只受总开关 auto_renew 约束）。条件：逐节点
                // auto_renew 开、未禁用、已到期/当天到期、billing 可解析、节点
                // 当前在线。动作经 admin::renew_expire 持久化+热加载（此处不持锁）。
                if expire_cfg.auto_renew && latest_renew_check_ts + 60 <= now {
                    latest_renew_check_ts = now;
                    let today_str = Local::now().format("%Y-%m-%d").to_string();
                    let today = Local::now().date_naive();
                    let hosts: Vec<Host> = hosts_map
                        .lock()
                        .map(|hm| hm.values().cloned().collect())
                        .unwrap_or_default();
                    let stats: HashMap<String, Arc<HostStat>> =
                        stat_map.lock().map(|m| m.clone()).unwrap_or_default();
                    for h in hosts {
                        if h.disabled || !h.auto_renew || h.expire.is_empty() {
                            continue;
                        }
                        if renew_tried.get(&h.name).is_some_and(|d| d.eq(&today_str)) {
                            continue;
                        }
                        let Some(days) = crate::config::expire_days(&h.expire) else {
                            continue;
                        };
                        if days > 0 {
                            continue;
                        }
                        let online = stats
                            .get(&h.name)
                            .map(|s| {
                                (s.online4 || s.online6)
                                    && s.latest_ts + offline_threshold >= now
                            })
                            .unwrap_or(false);
                        if !online {
                            continue;
                        }
                        let Some(new_expire) =
                            crate::config::next_expire(&h.expire, &h.billing, today)
                        else {
                            continue;
                        };
                        renew_tried.insert(h.name.clone(), today_str.clone());
                        if crate::admin::renew_expire(&h.name, &new_expire) {
                            info!("auto renew => {} {} -> {}", h.name, h.expire, new_expire);
                        } else {
                            warn!("auto renew failed => {}", h.name);
                        }
                    }
                }

                // [komari] 公开接口隐藏 hidden 主机
                if let Ok(mut o) = resp_json.lock() {
                    if resp.servers.iter().any(|s| s.hidden) {
                        let public = StatsResp {
                            updated: resp.updated,
                            servers: resp.servers.iter().filter(|s| !s.hidden).cloned().collect(),
                        };
                        *o = serde_json::to_string(&public).unwrap();
                    } else {
                        *o = serde_json::to_string(&resp).unwrap();
                    }
                }
                if let Ok(mut o) = stats_data.lock() {
                    *o = resp;
                }
            }
        });

        // notify thread
        thread::spawn(move || loop {
            while let Ok(msg) = notifier_rx.recv() {
                let (e, stat) = msg;
                let notify_list = &*notifies.lock().unwrap();
                trace!("recv notify => {e:?}, {stat:?}");
                for n in notify_list {
                    trace!("{} notify {:?} => {:?}", n.kind(), e, stat);
                    n.notify(&e, &stat);
                }
            }
        });

        Ok(())
    }

    pub fn get_stats(&self) -> Arc<Mutex<StatsResp>> {
        self.stats_data.clone()
    }

    pub fn get_stats_json(&self) -> String {
        self.resp_json.lock().unwrap().to_string()
    }

    #[allow(clippy::unused_self)]
    #[allow(clippy::unnecessary_wraps)]
    pub fn report(&self, data: serde_json::Value) -> Result<()> {
        static SENDER: LazyLock<SyncSender<Cow<'static, HostStat>>> =
            LazyLock::new(|| STAT_SENDER.get().unwrap().clone());

        match serde_json::from_value(data) {
            Ok(stat) => {
                trace!("send stat => {stat:?} ");
                SENDER.send(Cow::Owned(stat));
            }
            Err(err) => {
                error!("report error => {err:?}");
            }
        }
        Ok(())
    }

    // [komari] 是否为公开主机
    pub fn is_public_host(&self, name: &str) -> bool {
        self.stats_data
            .lock()
            .map(|d| d.servers.iter().any(|s| s.name == name && !s.hidden))
            .unwrap_or(false)
    }

    pub fn get_all_info(&self) -> Result<serde_json::Value> {
        let data = self.stats_data.lock().unwrap();
        let mut resp_json = serde_json::to_value(&*data)?;
        // for skip_serializing
        if let Some(srv_list) = resp_json["servers"].as_array_mut() {
            for (idx, stat) in data.servers.iter().enumerate() {
                if let Some(srv) = srv_list[idx].as_object_mut() {
                    srv.insert("ip_info".into(), serde_json::to_value(stat.ip_info.as_ref())?);
                    srv.insert("sys_info".into(), serde_json::to_value(stat.sys_info.as_ref())?);
                }
            }
        } else {
            // todo!()
        }

        Ok(resp_json)
    }
}
