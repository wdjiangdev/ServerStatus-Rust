#![deny(warnings)]
#[macro_use]
extern crate log;
extern crate pretty_env_logger;
#[macro_use]
extern crate prettytable;

use clap::Parser;
use once_cell::sync::OnceCell;
use std::process;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::signal;

use axum::{
    http::{Method, Uri},
    response::IntoResponse,
    routing::{delete, get, post, put},
    Router,
};
use tower_http::cors::{Any, CorsLayer};

mod admin;
mod assets;
mod auth;
mod config;
mod grpc;
mod history;
mod http;
mod jinja;
mod jwt;
mod notifier;
mod payload;
mod stats;
mod tls;

static G_CONFIG: OnceCell<Arc<RwLock<crate::config::Config>>> = OnceCell::new();
static G_CONFIG_PATH: OnceCell<String> = OnceCell::new();
static G_NOTIFIERS: OnceCell<Arc<Mutex<Vec<Box<dyn notifier::Notifier + Send>>>>> = OnceCell::new();
static G_STATS_MGR: OnceCell<crate::stats::StatsMgr> = OnceCell::new();

pub fn config_snapshot() -> crate::config::Config {
    G_CONFIG
        .get()
        .map(|c| c.read().unwrap().clone())
        .unwrap_or_default()
}

pub fn config_path() -> String {
    G_CONFIG_PATH.get().cloned().unwrap_or_else(|| "config.toml".to_string())
}

pub fn rebuild_notifiers() {
    let snap = config_snapshot();
    let Some(notifiers) = G_NOTIFIERS.get() else {
        return;
    };
    let mut list: Vec<Box<dyn notifier::Notifier + Send>> = Vec::new();
    if snap.tgbot.enabled {
        let leaked: &'static notifier::tgbot::Config =
            Box::leak(Box::new(snap.tgbot.clone()));
        list.push(Box::new(notifier::tgbot::TGBot::new(leaked)));
    }
    if snap.wechat.enabled {
        let leaked: &'static notifier::wechat::Config =
            Box::leak(Box::new(snap.wechat.clone()));
        list.push(Box::new(notifier::wechat::WeChat::new(leaked)));
    }
    if snap.email.enabled {
        let leaked: &'static notifier::email::Config =
            Box::leak(Box::new(snap.email.clone()));
        list.push(Box::new(notifier::email::Email::new(leaked)));
    }
    if snap.log.enabled {
        let leaked: &'static notifier::log::Config = Box::leak(Box::new(snap.log.clone()));
        list.push(Box::new(notifier::log::Log::new(leaked)));
    }
    if snap.webhook.enabled {
        let leaked: &'static notifier::webhook::Config =
            Box::leak(Box::new(snap.webhook.clone()));
        list.push(Box::new(notifier::webhook::Webhook::new(leaked)));
    }
    if let Ok(mut guard) = notifiers.lock() {
        *guard = list;
    }
}

#[derive(Parser, Debug)]
#[command(author, version = env!("APP_VERSION"), about, long_about = None)]
struct Args {
    #[arg(short, long, default_value = "config.toml")]
    config: String,
    #[arg(short = 't', long, help = "config test, default:false")]
    config_test: bool,
    #[arg(long = "notify-test", help = "notify test, default:false")]
    notify_test: bool,
    #[arg(long = "cloud", help = "cloud mode, load cfg from env var: SRV_CONF")]
    cloud: bool,
}

fn create_app_router() -> Router {
    let cors_layer = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_origin(Any);

    Router::new()
        .route("/report", post(http::report))
        .route("/json/stats.json", get(http::get_stats_json))
        .route("/api/ping-targets", get(http::get_ping_targets))
        .route("/api/ping-tasks", get(http::get_ping_tasks))
        .route("/api/admin/authorize", post(jwt::authorize))
        .route("/api/admin/hosts", get(admin::list_hosts).post(admin::create_host))
        .route("/api/admin/hosts/reorder", post(admin::reorder_hosts))
        .route(
            "/api/admin/hosts/{name}",
            put(admin::update_host).delete(admin::delete_host),
        )
        .route("/api/admin/groups", get(admin::list_groups).post(admin::create_group))
        .route("/api/admin/groups/{gid}", delete(admin::delete_group))
        .route(
            "/api/admin/notify",
            get(admin::get_notify).put(admin::update_notify),
        )
        .route(
            "/api/admin/expire-notify",
            get(admin::get_expire_notify).put(admin::update_expire_notify),
        )
        .route(
            "/api/admin/ping-tasks",
            get(admin::get_ping_tasks_admin).put(admin::update_ping_tasks_admin),
        )
        .route(
            "/api/admin/ping-targets",
            get(admin::get_ping_targets).put(admin::update_ping_targets),
        )
        .route("/api/admin/tls", get(admin::get_tls).put(admin::update_tls))
        .route(
            "/api/admin/account",
            get(admin::get_account).put(admin::update_account),
        )
        .route("/api/admin/site", get(admin::get_site).put(admin::update_site))
        .route("/api/admin/install", get(admin::install_cmd))
        .route("/api/admin/{path}", get(http::admin_api))
        .route("/detail", get(http::get_detail))
        .route("/map", get(http::get_map))
        .route("/i", get(http::init_client))
        .route("/api/history/{name}", get(http::get_history))
        .route("/api/site", get(http::get_site_info))
        .route("/api/admin/raw-config", get(admin::get_raw).post(admin::save_raw))
        .route("/api/admin/restart", post(admin::restart))
        .route("/dash", get(assets::dash_redirect_handler))
        .route("/node", get(assets::komari_node_handler))
        .route("/classic", get(assets::index_handler))
        .route("/admin", get(assets::admin_index_handler))
        .route("/", get(http::home))
        .fallback(fallback)
        .layer(cors_layer)
}

async fn fallback(uri: Uri) -> impl IntoResponse {
    assets::static_handler(&uri)
}

#[allow(clippy::missing_panics_doc)]
pub async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c().await.expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    println!("signal received, starting graceful shutdown");
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    pretty_env_logger::init();
    // jsonwebtoken 10.x panics in authorize()/Claims ("could not determine
    // CryptoProvider") when neither rust_crypto nor aws_lc_rs is enabled.
    // Upstream ships jsonwebtoken with default features only, so /api/admin
    // login is broken upstream too; this fork enables the aws_lc_rs feature
    // in server/Cargo.toml so the provider is selected from crate features.
    let args = Args::parse();

    eprintln!("✨ {} {}", env!("CARGO_BIN_NAME"), env!("APP_VERSION"));

    if args.config_test {
        config::test_from_file(&args.config).unwrap();
        eprintln!("✨ the conf file {} syntax is ok", &args.config);
        eprintln!("✨ the conf file {} test is successful", &args.config);
        process::exit(0);
    }

    let loaded = if args.cloud {
        eprintln!("✨ run in cloud mode, load config from env");
        config::from_env()
    } else {
        eprintln!("✨ run in normal mode, load conf from local file `{}", &args.config);
        let _ = admin::CONFIG_PATH.set(args.config.clone());
        config::from_file(&args.config)
    };
    let Some(cfg) = loaded else {
        error!("can't parse config");
        process::exit(1);
    };
    // [komari] uuid 回填：老配置里没 uuid 的主机补一个固定 uuid，写回文件
    //（只做一次）。之后客户端切到 -u uuid，改名就不用再动客户端。
    // 云模式没文件可写，uuid 只活在本次进程里。
    let mut cfg = cfg;
    if cfg.ensure_uuids() {
        cfg.rebuild_maps();
        if !args.cloud {
            if let Err(e) = cfg.save_to_file(&args.config) {
                error!("can't save backfilled uuids to {}: {e:?}", &args.config);
            }
        }
    }
    debug!("{}", serde_json::to_string_pretty(&cfg).unwrap());
    let cfg_arc = Arc::new(RwLock::new(cfg));
    let _ = G_CONFIG.set(cfg_arc.clone());
    let _ = G_CONFIG_PATH.set(args.config.clone());

    http::init_jinja_tpl().unwrap();

    *notifier::NOTIFIER_HANDLE.lock().unwrap() = Some(Handle::current());
    let snap = cfg_arc.read().unwrap().clone();
    let notifies: Arc<Mutex<Vec<Box<dyn notifier::Notifier + Send>>>> =
        Arc::new(Mutex::new(Vec::new()));
    let _ = G_NOTIFIERS.set(notifies.clone());
    let leaked: &'static crate::config::Config = Box::leak(Box::new(snap.clone()));
    if snap.tgbot.enabled {
        let o = Box::new(notifier::tgbot::TGBot::new(&leaked.tgbot));
        notifies.lock().unwrap().push(o);
    }
    if snap.wechat.enabled {
        let o = Box::new(notifier::wechat::WeChat::new(&leaked.wechat));
        notifies.lock().unwrap().push(o);
    }
    if snap.email.enabled {
        let o = Box::new(notifier::email::Email::new(&leaked.email));
        notifies.lock().unwrap().push(o);
    }
    if snap.log.enabled {
        let o = Box::new(notifier::log::Log::new(&leaked.log));
        notifies.lock().unwrap().push(o);
    }
    if snap.webhook.enabled {
        let o = Box::new(notifier::webhook::Webhook::new(&leaked.webhook));
        notifies.lock().unwrap().push(o);
    }

    if args.notify_test {
        for notifier in &*notifies.lock().unwrap() {
            eprintln!("send test message to {}", notifier.kind());
            notifier.notify_test().unwrap();
        }
        thread::sleep(Duration::from_millis(7000));
        eprintln!("Please check for notifications");
        process::exit(0);
    }

    // [komari] 到期提醒模板 & 历史数据
    notifier::init_expire_tpl(&snap.expire_notify.tpl);
    if snap.history.enabled {
        history::load(&snap.history);
    }

    // init mgr
    let mut mgr = crate::stats::StatsMgr::new();
    mgr.init(cfg_arc.clone(), notifies)?;
    if G_STATS_MGR.set(mgr).is_err() {
        error!("can't set G_STATS_MGR");
        process::exit(1);
    }

    let grpc_cfg: &'static crate::config::Config = leaked;
    tokio::spawn(async move { grpc::serv_grpc(grpc_cfg).await });

    // HTTPS listener (optional, browsers only): same router on a separate
    // port; cert/key come from config. A bad cert only disables HTTPS —
    // the plain-HTTP service (clients) keeps running.
    if !snap.https_addr.is_empty() {
        match crate::tls::load_tls_config(&snap.tls_cert, &snap.tls_key) {
            Ok(tls_cfg) => match crate::tls::TlsListener::bind(&snap.https_addr, tls_cfg).await
            {
                Ok(tls_listener) => {
                    let tls_addr = snap.https_addr.clone();
                    eprintln!("🚀 listening on https://{tls_addr}");
                    tokio::spawn(async move {
                        if let Err(e) = axum::serve(tls_listener, create_app_router()).await {
                            error!("HTTPS server exited: {e:?}");
                        }
                    });
                }
                Err(e) => error!("can't bind HTTPS listener: {e:?}; HTTPS disabled"),
            },
            Err(e) => error!(
                "can't load TLS cert/key ({} / {}): {e:?}; HTTPS disabled",
                snap.tls_cert, snap.tls_key
            ),
        }
    }

    let http_addr = snap.http_addr.clone();
    eprintln!("🚀 listening on http://{http_addr}");

    let listener = TcpListener::bind(&http_addr).await.unwrap();
    axum::serve(
        listener,
        create_app_router().into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .unwrap();

    // [komari] 退出前保存历史数据
    if snap.history.enabled {
        history::save(&snap.history);
    }

    Ok(())
}
