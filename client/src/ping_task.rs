// [komari] 自定义延迟监测任务
// --ping-task "名称@host:port,名称2@icmp:1.1.1.1"
//   tcp : 名称@host:port      (默认, 测 TCP 建连耗时)
//   icmp: 名称@icmp:host       (调用系统 ping 命令)
#![allow(clippy::cast_precision_loss)]
use std::collections::VecDeque;
use std::net::{TcpStream, ToSocketAddrs};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use stat_common::server_status::PingResult;

const WINDOW: usize = 60;
const TIMEOUT_MS: u64 = 2000;

#[derive(Debug, Clone)]
struct Task {
    name: String,
    target: String,
    icmp: bool,
}

#[derive(Debug, Default)]
struct TaskState {
    name: String,
    target: String,
    last: f64,
    window: VecDeque<Option<f64>>,
}

static G_TASKS: LazyLock<Mutex<Vec<Arc<Mutex<TaskState>>>>> = LazyLock::new(|| Mutex::new(Vec::new()));
// 任务列表的代次：apply_specs 每次 +1，旧线程下一轮看到代次变了就退出。
// 这样主控改了 ping_tasks 后客户端不用重装，轮询拉到新列表直接换线程。
static G_TASK_GEN: AtomicU64 = AtomicU64::new(0);
static G_CURRENT_SPECS: LazyLock<Mutex<Vec<String>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub fn current_specs() -> Vec<String> {
    G_CURRENT_SPECS.lock().map(|l| l.clone()).unwrap_or_default()
}

fn parse(spec: &str) -> Option<Task> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    let (name, target) = match spec.split_once('@') {
        Some((n, t)) => (n.trim().to_string(), t.trim().to_string()),
        None => (spec.to_string(), spec.to_string()),
    };
    if let Some(host) = target.strip_prefix("icmp:") {
        return Some(Task {
            name,
            target: host.to_string(),
            icmp: true,
        });
    }
    let target = target.strip_prefix("tcp:").unwrap_or(&target).to_string();
    if !target.contains(':') {
        // 没写端口默认 80
        return Some(Task {
            name,
            target: format!("{target}:80"),
            icmp: false,
        });
    }
    Some(Task {
        name,
        target,
        icmp: false,
    })
}

fn probe_tcp(target: &str) -> Option<f64> {
    let addr = target.to_socket_addrs().ok()?.next()?;
    let t = Instant::now();
    match TcpStream::connect_timeout(&addr, Duration::from_millis(TIMEOUT_MS)) {
        Ok(s) => {
            let _ = s.shutdown(std::net::Shutdown::Both);
            Some(t.elapsed().as_secs_f64() * 1000.0)
        }
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => Some(t.elapsed().as_secs_f64() * 1000.0),
        Err(_) => None,
    }
}

fn probe_icmp(host: &str) -> Option<f64> {
    let out = Command::new("ping").args(["-c", "1", "-W", "2", host]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    // time=12.3 ms
    let idx = s.find("time=")?;
    let rest = &s[idx + 5..];
    let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    num.parse::<f64>().ok()
}

pub fn start(specs: &[String], interval: u64) {
    apply_specs(specs, interval);
}

/// 换掉整套任务：旧线程下一轮自动退出，新线程按新列表启动。
/// 同一份列表重复调用是 no-op（watcher 先比对过才调这里）。
pub fn apply_specs(specs: &[String], interval: u64) {
    let gen = G_TASK_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut l) = G_CURRENT_SPECS.lock() {
        *l = specs.to_vec();
    }
    if let Ok(mut l) = G_TASKS.lock() {
        l.clear();
    }
    let interval = interval.max(1);
    for spec in specs {
        let Some(task) = parse(spec) else { continue };
        eprintln!("ping task: {} => {}{}", task.name, if task.icmp { "icmp:" } else { "" }, task.target);
        let state = Arc::new(Mutex::new(TaskState {
            name: task.name.clone(),
            target: task.target.clone(),
            ..Default::default()
        }));
        if let Ok(mut l) = G_TASKS.lock() {
            l.push(state.clone());
        }
        thread::spawn(move || loop {
            if G_TASK_GEN.load(Ordering::SeqCst) != gen {
                break;
            }
            let t = Instant::now();
            let r = if task.icmp {
                probe_icmp(&task.target)
            } else {
                probe_tcp(&task.target)
            };
            if let Ok(mut st) = state.lock() {
                st.last = r.unwrap_or(-1.0);
                st.window.push_back(r);
                while st.window.len() > WINDOW {
                    st.window.pop_front();
                }
            }
            let cost = t.elapsed();
            let period = Duration::from_secs(interval);
            if cost < period {
                thread::sleep(period - cost);
            }
        });
    }
}

pub fn results() -> Vec<PingResult> {
    let Ok(l) = G_TASKS.lock() else { return Vec::new() };
    l.iter()
        .filter_map(|s| s.lock().ok().map(|st| {
            let total = st.window.len();
            let ok: Vec<f64> = st.window.iter().filter_map(|v| *v).collect();
            let loss = if total == 0 {
                0.0
            } else {
                (total - ok.len()) as f64 * 100.0 / total as f64
            };
            let avg = if ok.is_empty() { -1.0 } else { ok.iter().sum::<f64>() / ok.len() as f64 };
            PingResult {
                name: st.name.clone(),
                target: st.target.clone(),
                latency: (st.last * 100.0).round() / 100.0,
                loss: (loss * 100.0).round() / 100.0,
                avg: (avg * 100.0).round() / 100.0,
            }
        }))
        .collect()
}
