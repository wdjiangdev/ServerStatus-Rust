use crate::assets::Asset;
use axum::extract::{ConnectInfo, Path, Query};
use axum::{
    body::Bytes,
    http::{header, header::HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use minijinja::context;
use prettytable::Table;
use prost::Message;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;

use stat_common::{server_status::StatRequest, utils::bytes2human};

use crate::auth;
use crate::config_snapshot;
use crate::jinja;
use crate::jwt;
use crate::G_STATS_MGR;

const KIND: &str = "http";

pub async fn get_stats_json() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json")],
        G_STATS_MGR.get().unwrap().get_stats_json(),
    )
}

// [komari] 首页: 按 web_theme 选择原版或卡片面板
pub async fn home() -> Response {
    let theme = crate::config_snapshot().web_theme;
    if theme.eq_ignore_ascii_case("komari") {
        crate::assets::komari_index_handler().await.into_response()
    } else {
        crate::assets::index_handler().await.into_response()
    }
}

// [komari] 站点信息
pub async fn get_site_info() -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "site_name": if cfg.site_name.is_empty() { "ServerStatus" } else { cfg.site_name.as_str() },
        "site_title": if cfg.site_name.is_empty() { "SERVER MONITORING" } else { cfg.site_name.as_str() },
        "web_theme": cfg.web_theme,
        "history": {
            "enabled": cfg.history.enabled,
            "interval": cfg.history.interval,
            "retention_hours": cfg.history.retention_hours,
        },
        "ping_tasks": cfg.ping_tasks.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

// [komari] 历史数据 /api/history/{name}?hours=24
pub async fn get_history(Path(name): Path<String>, Query(params): Query<HashMap<String, String>>) -> Response {
    let cfg = crate::config_snapshot();
    if !cfg.history.enabled {
        return (StatusCode::NOT_FOUND, "history disabled").into_response();
    }
    let mgr = G_STATS_MGR.get().unwrap();
    if !mgr.is_public_host(&name) {
        return (StatusCode::NOT_FOUND, "404").into_response();
    }
    let hours = params
        .get("hours")
        .and_then(|h| h.parse::<u64>().ok())
        .unwrap_or(24)
        .clamp(1, cfg.history.retention_hours.max(1));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut v = crate::history::query(&name, hours, now);
    v["interval"] = json!(cfg.history.interval);
    Json(v).into_response()
}

#[allow(unused)]
pub fn get_site_config_json() -> impl IntoResponse {
    // TODO
    ([(header::CONTENT_TYPE, "application/json")], "{}")
}

/// GET /api/ping-tasks — public, no auth: clients poll it on start and
/// every 5 minutes for the custom latency tasks (config ping_tasks).
/// The client treats the server list as the source of truth, including
/// an empty list; flags/env are only the fallback when the fetch fails.
pub async fn get_ping_tasks() -> Json<Value> {
    let cfg = crate::config_snapshot();
    Json(json!({
        "code": 0,
        "ping_tasks": cfg.ping_tasks,
    }))
}

/// GET /api/ping-targets — public, no auth: clients poll it on start and
/// every 5 minutes for the probe targets set in the admin page.
pub async fn get_ping_targets() -> impl IntoResponse {
    let cfg = config_snapshot();
    Json(json!({ "code": 0, "cm": cfg.ping_cm, "ct": cfg.ping_ct, "cu": cfg.ping_cu }))
}

pub async fn admin_api(_claims: jwt::Claims, Path(path): Path<String>) -> Json<Value> {
    match path.as_str() {
        "stats.json" => {
            let resp = G_STATS_MGR.get().unwrap().get_all_info().unwrap();
            return Json(resp);
        }
        "config.json" => {
            let resp = config_snapshot().to_json_value().unwrap();
            return Json(resp);
        }
        _ => {
            //
        }
    }

    Json(json!({ "code": 0, "message": "ok" }))
}

#[allow(clippy::unnecessary_wraps)]
pub fn init_jinja_tpl() -> Result<(), anyhow::Error> {
    let detail_data = Asset::get("/jinja/detail.jinja.html").expect("detail.jinja.html not found");
    let detail_html: String = String::from_utf8(detail_data.data.into()).unwrap();
    jinja::add_template(KIND, "detail", detail_html);

    let map_data = Asset::get("/jinja/map.jinja.html").expect("map.jinja.html not found");
    let map_html: String = String::from_utf8(map_data.data.into()).unwrap();
    jinja::add_template(KIND, "map", map_html);

    let client_init_sh = Asset::get("/jinja/client-init.jinja.sh").expect("client-init.jinja.sh not found");
    let client_init_sh_s: String = String::from_utf8(client_init_sh.data.into()).unwrap();
    jinja::add_template(KIND, "client-init", client_init_sh_s);
    Ok(())
}

#[allow(clippy::too_many_lines)]
pub async fn init_client(uri: Uri, req_header: HeaderMap, Query(params): Query<HashMap<String, String>>) -> Response {
    // dbg!(&params);

    // query args
    let invalid = String::new();
    let pass = params.get("pass").unwrap_or(&invalid);
    let uid = params.get("uid").unwrap_or(&invalid);
    let gid = params.get("gid").unwrap_or(&invalid);
    let alias = params.get("alias").unwrap_or(&invalid);

    if pass.is_empty() || (uid.is_empty() && gid.is_empty()) || (uid.is_empty() && alias.is_empty()) {
        return (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED.to_string()).into_response();
    }

    // auth
    let auth_ok;
    {
        let cfg = config_snapshot();
        if gid.is_empty() {
            auth_ok = cfg.auth(uid, pass);
        } else {
            auth_ok = cfg.group_auth(gid, pass);
        }
    }
    if !auth_ok {
        return (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED.to_string()).into_response();
    }

    let mut domain = "localhost".to_string();
    let mut scheme = "http".to_string();
    let mut server_url = String::new();
    let mut workspace = String::new();
    let mut client_url = String::new();
    let mut ping_task_opt = String::new();

    // load deploy config
    {
        let cfg = config_snapshot();
        server_url.clone_from(&cfg.server_url);
        workspace.clone_from(&cfg.workspace);
        // [komari]
        client_url.clone_from(&cfg.client_download_url);
        let tasks: Vec<String> = cfg
            .ping_tasks
            .iter()
            .filter(|t| !t.target.is_empty())
            .map(|t| {
                let name: String = t.name.chars().filter(|c| !matches!(c, '"' | '\'' | ',' | '@' | '`' | '$')).collect();
                if name.is_empty() {
                    t.target.clone()
                } else {
                    format!("{name}@{}", t.target)
                }
            })
            .collect();
        ping_task_opt.clone_from(&tasks.join(","));
    }
    // build server url
    if server_url.is_empty() {
        if let Some(v) = uri.scheme() {
            scheme = v.to_string();
            debug!("Http Scheme => {scheme}");
        }
        req_header.get("x-forwarded-proto").map(|v| {
            v.to_str().map(|s| {
                debug!("x-forwarded-proto => {s}");
                scheme = s.to_string();
            })
        });

        req_header.get("Host").map(|v| {
            v.to_str().map(|host| {
                debug!("Http Host => {host}");
                domain = host.to_string();
            })
        });
        req_header.get("x-forwarded-host").map(|v| {
            v.to_str().map(|host| {
                debug!("x-forwarded-host => {host}");
                domain = host.to_string();
            })
        });
        server_url = format!("{scheme}://{domain}/report");
    }

    let debug = params.get("debug").is_some_and(|p| p.eq("1"));
    let vnstat = params.get("vnstat").is_some_and(|p| p.eq("1"));
    let disable_ping = params.get("ping").is_some_and(|p| p.eq("0"));
    let disable_tupd = params.get("tupd").is_some_and(|p| p.eq("0"));
    let disable_extra = params.get("extra").is_some_and(|p| p.eq("0"));
    let cn = params.get("cn").is_some_and(|p| p.eq("1"));
    let weight = params
        .get("weight")
        .map_or(0_u64, |p| p.parse::<u64>().unwrap_or(0_u64));
    let vnstat_mr = params
        .get("vnstat-mr")
        .map_or(1_u32, |p| p.parse::<u32>().unwrap_or(1_u32));
    let interval = params
        .get("interval")
        .map_or(1_u32, |p| p.parse::<u32>().unwrap_or(1_u32));

    let notify = params.get("notify").is_none_or(|p| !p.eq("0"));
    let host_type = params.get("type").unwrap_or(&invalid);
    let location = params.get("loc").unwrap_or(&invalid);

    // cm, ct, cu: query param wins, otherwise the server-stored targets
    // (so a new install carries the current admin-page values as flags;
    // the client also pulls /api/ping-targets at runtime).
    let (cfg_cm, cfg_ct, cfg_cu) = {
        let cfg = config_snapshot();
        (cfg.ping_cm, cfg.ping_ct, cfg.ping_cu)
    };
    let cm = params.get("cm").cloned().unwrap_or(cfg_cm);
    let ct = params.get("ct").cloned().unwrap_or(cfg_ct);
    let cu = params.get("cu").cloned().unwrap_or(cfg_cu);

    let iface = params.get("iface").unwrap_or(&invalid);
    let exclude_iface = params.get("exclude-iface").unwrap_or(&invalid);

    // build client opts
    let mut client_opts = format!(r#"-a "{server_url}" -p "{pass}""#);
    if debug {
        client_opts.push_str(" -d");
    }
    if vnstat {
        client_opts.push_str(" -n");
    }
    if 1 < vnstat_mr && vnstat_mr <= 28 {
        let _ = write!(client_opts, r" --vnstat-mr {vnstat_mr}");
    }
    if disable_ping {
        client_opts.push_str(" --disable-ping");
    }
    if disable_tupd {
        client_opts.push_str(" --disable-tupd");
    }
    if disable_extra {
        client_opts.push_str(" --disable-extra");
    }
    if weight > 0 {
        let _ = write!(client_opts, r" -w {weight}");
    }
    if !gid.is_empty() {
        let _ = write!(client_opts, r#" -g "{gid}""#);
        let _ = write!(client_opts, r#" --alias "{alias}""#);
    }
    if !uid.is_empty() {
        let _ = write!(client_opts, r#" -u "{uid}""#);
    }
    if !notify {
        client_opts.push_str(" --disable-notify");
    }
    if !host_type.is_empty() {
        let _ = write!(client_opts, r#" -t "{host_type}""#);
    }
    if !location.is_empty() {
        let _ = write!(client_opts, r#" --location "{location}""#);
    }
    if !cm.is_empty() && cm.contains(':') {
        let _ = write!(client_opts, r#" --cm "{cm}""#);
    }
    if !ct.is_empty() && ct.contains(':') {
        let _ = write!(client_opts, r#" --ct "{ct}""#);
    }
    if !cu.is_empty() && cu.contains(':') {
        let _ = write!(client_opts, r#" --cu "{cu}""#);
    }

    if !iface.is_empty() {
        let _ = write!(client_opts, r#" --iface "{iface}""#);
    }
    if !exclude_iface.is_empty() {
        let _ = write!(client_opts, r#" --exclude-iface "{exclude_iface}""#);
    }

    if interval > 0 {
        let _ = write!(client_opts, r" --interval {interval}");
    }

    // [komari] 延迟监测任务
    if !ping_task_opt.is_empty() && !params.get("ping-task").is_some_and(|p| p.eq("0")) {
        let _ = write!(client_opts, r#" --ping-task "{ping_task_opt}""#);
    }

    let ip_source = params.get("ip-source").unwrap_or(&invalid);
    if !ip_source.is_empty() {
        let _ = write!(client_opts, r#" --ip-source "{ip_source}""#);
    }

    jinja::render_template(
        KIND,
        "client-init",
        context!(
            pass => pass, uid => uid, gid => gid, alias => alias,
            vnstat => vnstat, weight => weight, cn => cn,
            domain => domain, scheme => scheme,
            server_url => server_url, workspace => workspace,
            client_opts => client_opts,
            client_url => client_url,
            pkg_version => env!("CARGO_PKG_VERSION"),
        ),
        false,
    )
    .map(|contents| {
        (
            [
                (header::CONTENT_TYPE, "text/x-sh"),
                (
                    header::CONTENT_DISPOSITION,
                    r#"attachment; filename="ssr-client-init.sh""#,
                ),
            ],
            contents,
        )
            .into_response()
    })
    .unwrap_or(
        //
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::INTERNAL_SERVER_ERROR.to_string(),
        )
            .into_response(),
    )
}

fn render_jinja_ht_tpl(tag: &'static str) -> Response {
    let o = G_STATS_MGR.get().unwrap().get_all_info().unwrap();

    jinja::render_template(KIND, tag, context!(resp => &o), false)
        .map(|contents| {
            //
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], contents).into_response()
        })
        .unwrap_or(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                StatusCode::INTERNAL_SERVER_ERROR.to_string(),
            )
                .into_response(),
        )
}

pub async fn get_map(
    // _claims: jwt::Claims
    _auth: auth::AdminAuth,
) -> Response {
    render_jinja_ht_tpl("map")
}

#[allow(clippy::too_many_lines)]
pub async fn get_detail(
    // _claims: jwt::Claims
    _auth: auth::AdminAuth,
) -> Response {
    let resp = G_STATS_MGR.get().unwrap().get_stats();
    let o = resp.lock().unwrap();
    let cfg = crate::config_snapshot();

    let mut table = Table::new();
    table.set_titles(row![
        "#",
        "Id",
        "节点名",
        "分组",
        "位置",
        "月流量上限",
        "备注",
        "在线时间",
        "IP",
        "系统信息",
        "IP信息",
        "磁盘信息"
    ]);
    for (idx, host) in o.servers.iter().enumerate() {
        // 月流量上限：已用（max/sum 口径）/ 上限 · 百分比；0=不限
        let month_in = host.network_in.saturating_sub(host.last_network_in);
        let month_out = host.network_out.saturating_sub(host.last_network_out);
        let month_used = if host.traffic_limit_type == "sum" {
            month_in + month_out
        } else {
            month_in.max(month_out)
        };
        let limit_str = if host.traffic_limit > 0 {
            format!(
                "{}/{} · {}%",
                bytes2human(month_used, 2, host.si),
                bytes2human(host.traffic_limit, 2, host.si),
                month_used * 100 / host.traffic_limit
            )
        } else {
            "不限".to_string()
        };
        // 备注（私密 remark 只从 config 取，stats.json 里没有）
        let remark_str = cfg
            .hosts
            .iter()
            .find(|h| h.name == host.name)
            .map(|h| {
                let mut parts: Vec<&str> = vec![];
                if !h.public_remark.is_empty() {
                    parts.push(h.public_remark.as_str());
                }
                if !h.remark.is_empty() {
                    parts.push(h.remark.as_str());
                }
                parts.join("\n")
            })
            .unwrap_or_default();

        let sys_info = host
            .sys_info
            .as_ref()
            .map(|o| {
                let mut s = String::new();
                let _ = writeln!(s, "version:        {}", o.version);
                let _ = writeln!(s, "host_name:      {}", o.host_name);
                let _ = writeln!(s, "os_name:        {}", o.os_name);
                let _ = writeln!(s, "os_arch:        {}", o.os_arch);
                let _ = writeln!(s, "os_family:      {}", o.os_family);
                let _ = writeln!(s, "os_release:     {}", o.os_release);
                let _ = writeln!(s, "kernel_version: {}", o.kernel_version);
                let _ = writeln!(s, "cpu_num:        {}", o.cpu_num);
                let _ = writeln!(s, "cpu_brand:      {}", o.cpu_brand);
                let _ = write!(s, "cpu_vender_id:  {}", o.cpu_vender_id);
                s
            })
            .unwrap_or_default();

        let mut di: String = String::new();
        if !host.disks.is_empty() {
            let mut t = Table::new();
            t.set_titles(row!["name", "mp", "fs", "total", "used", "free"]);
            for disk in &host.disks {
                t.add_row(row![
                    disk.name,
                    disk.mount_point,
                    disk.file_system,
                    bytes2human(disk.total, 2, host.si),
                    bytes2human(disk.used, 2, host.si),
                    bytes2human(disk.free, 2, host.si),
                ]);
            }
            di = t.to_string();
        }

        if let Some(ip_info) = &host.ip_info {
            let addrs = [
                ip_info.continent.as_str(),
                ip_info.country.as_str(),
                ip_info.region_name.as_str(),
                ip_info.city.as_str(),
            ]
            .iter()
            .map(|s| s.trim())
            .filter(|&s| !s.is_empty())
            .collect::<Vec<&str>>()
            .join("/");

            let isp = [
                ip_info.isp.as_str(),
                ip_info.org.as_str(),
                ip_info.r#as.as_str(),
                ip_info.asname.as_str(),
            ]
            .iter()
            .map(|s| s.trim())
            .filter(|&s| !s.is_empty())
            .collect::<Vec<&str>>()
            .join("\n");

            table.add_row(row![
                idx.to_string(),
                host.name,
                host.alias,
                host.group,
                host.location,
                limit_str,
                remark_str,
                host.uptime_str,
                // IP：优先用上报来源 IP（服务端看到的节点公网 IP），其次用客户端
                // --ip-info 上报的 ip_info.query，都没有才显示占位；有 v6 时第二行
                // 显示客户端上报的出站公网 v6。
                {
                    let v4 = crate::G_STATS_MGR
                        .get()
                        .and_then(|m| m.get_ip(&host.name))
                        .filter(|s| !s.is_empty())
                        .or_else(|| host.ip_info.as_ref().map(|i| i.query.clone()))
                        .unwrap_or_else(|| "xx.xx.xx.xx".to_string());
                    let v6 = crate::G_STATS_MGR
                        .get()
                        .and_then(|m| m.get_ipv6(&host.name))
                        .filter(|s| !s.is_empty());
                    match v6 {
                        Some(v6) => format!("{v4}\n{v6}"),
                        None => v4,
                    }
                },
                sys_info,
                format!("{addrs}\n{isp}"),
                di
            ]);
        } else {
            table.add_row(row![
                idx.to_string(),
                host.name,
                host.alias,
                host.group,
                host.location,
                limit_str,
                remark_str,
                host.uptime_str,
                crate::G_STATS_MGR
                    .get()
                    .and_then(|m| m.get_ip(&host.name))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "xx.xx.xx.xx".to_string()),
                sys_info,
                String::new(),
                di
            ]);
        }
    }
    // table.printstd();

    jinja::render_template(KIND, "detail", context!(pretty_content => table.to_string()), true)
        .map(|contents| {
            //
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], contents).into_response()
        })
        .unwrap_or(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                StatusCode::INTERNAL_SERVER_ERROR.to_string(),
            )
                .into_response(),
        )
}

// report
pub async fn report(
    _auth: auth::HostAuth,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req_header: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let mut json_data: Option<serde_json::Value> = None;

    let content_type_header = req_header.get(header::CONTENT_TYPE);
    let content_type = content_type_header.and_then(|value| value.to_str().ok());
    if let Some(content_type) = content_type {
        if content_type.starts_with("application/octet-stream") {
            if let Ok(stat) = StatRequest::decode(body) {
                match serde_json::to_value(stat) {
                    Ok(v) => {
                        json_data = Some(v);
                    }
                    Err(err) => {
                        error!("Invalid pb data! {err:?}");
                    }
                }
            }
        } else if content_type.starts_with("application/json") {
            match serde_json::from_slice(&body) {
                Ok(v) => {
                    json_data = Some(v);
                }
                Err(err) => {
                    error!("Invalid json data! {err:?}");
                }
            }
        } else {
            return StatusCode::UNSUPPORTED_MEDIA_TYPE;
        }
    }

    if json_data.is_none() {
        error!("{}", "Invalid json data!");
        return StatusCode::BAD_REQUEST;
    }

    // [komari] uuid 身份：客户端用 uuid 登录、上报的 name 也是 uuid，这里
    // 翻成当前显示名再往下走（set_ip/统计/历史都按显示名）。name 登录的
    // 老客户端、分组客户端照旧（uuid_map 里没有就原样返回）。
    {
        let cfg = crate::config_snapshot();
        if let Some(name) = json_data
            .as_ref()
            .and_then(|v| v.get("name"))
            .and_then(|n| n.as_str())
        {
            let display = cfg.resolve_display_name(name);
            if display != name {
                if let Some(v) = json_data.as_mut() {
                    v["name"] = serde_json::Value::String(display);
                }
            }
        }
    }

    if let Some(mgr) = G_STATS_MGR.get() {
        // Record the report source IP (admin-only display, like Komari's
        // backend IP column); the peer address is the node's public IP
        // as the server sees it.
        if let Some(name) = json_data
            .as_ref()
            .and_then(|v| v.get("name"))
            .and_then(|n| n.as_str())
        {
            mgr.set_ip(name, peer.ip().to_string());
            // 客户端上报的出站公网 v6（管理后台显示用；节点没 v6 时为空）
            if let Some(v6) = json_data
                .as_ref()
                .and_then(|v| v.get("ipv6"))
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
            {
                mgr.set_ipv6(name, v6.to_string());
            }
            // 客户端版本（StatRequest.version，如 1.8.2；管理后台显示用）
            if let Some(ver) = json_data
                .as_ref()
                .and_then(|v| v.get("version"))
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
            {
                mgr.set_version(name, ver.to_string());
            }
        }
        if mgr.report(json_data.unwrap()).is_err() {
            return StatusCode::BAD_REQUEST;
        }
    }

    StatusCode::OK
}
