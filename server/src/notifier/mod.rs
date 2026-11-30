use anyhow::Result;
use once_cell::sync::Lazy;
use serde::Serialize;
use std::sync::Mutex;
use tokio::runtime::Handle;

use crate::payload::HostStat;

pub mod email;
pub mod log;
pub mod tgbot;
pub mod webhook;
pub mod wechat;

pub static NOTIFIER_HANDLE: Lazy<Mutex<Option<Handle>>> = Lazy::new(Default::default);

#[derive(Debug, Serialize, Clone)]
pub enum Event {
    NodeUp,
    NodeDown,
    Custom,
    // [komari] 到期提醒
    Expire,
    // [P0-1] 负载告警 / 流量告警
    LoadAlert,
    TrafficAlert,
}

fn get_tag(e: &Event) -> &'static str {
    match *e {
        Event::NodeUp => "NodeUp",
        Event::NodeDown => "NodeDown",
        Event::Custom => "Custom",
        Event::Expire => "Expire",
        Event::LoadAlert => "LoadAlert",
        Event::TrafficAlert => "TrafficAlert",
    }
}

// [komari] 到期提醒文案, 模板见 config.toml [expire_notify].tpl
pub const EXPIRE_KIND: &str = "expire_notify";
pub fn init_expire_tpl(tpl: &str) {
    crate::jinja::add_template(EXPIRE_KIND, "tpl", tpl.to_string());
}
pub fn render_expire(stat: &HostStat) -> String {
    crate::jinja::render_template(
        EXPIRE_KIND,
        "tpl",
        minijinja::context!(host => stat, ip_info => stat.ip_info, sys_info => stat.sys_info),
        true,
    )
    .unwrap_or_default()
}

// [P0-1] 负载/流量告警文案：直接取 alert_detail（由 timer 线程按规则组装）
pub fn render_alert(stat: &HostStat) -> String {
    stat.alert_detail.clone()
}

pub trait Notifier {
    fn kind(&self) -> &'static str;
    fn notify(&self, e: &Event, stat: &HostStat) -> Result<()>;
    // send notify impl
    fn send_notify(&self, content: String) -> Result<()>;
    fn notify_test(&self) -> Result<()> {
        self.send_notify("❗ServerStatus test msg".to_string())
    }
}
