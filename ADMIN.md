# 后台管理（Komari 式，fork 新增）

基于上游 ServerStatus-Rust，在保留原有功能的前提下加了一套网页后台：
首页三网延迟、vnstat 月流量、stats.json、无数据库都不动。

## 打开方式

服务端启动后访问：

```
http://<主控>:8080/admin
```

用 `config.toml` 里的 `admin_user` / `admin_pass` 登录。
登录接口 `POST /api/admin/authorize`，返回 JWT（7 天），存在
`sessionStorage`，之后所有管理接口都带 `Authorization: Bearer <token>`。

## 能做什么

- **节点**：列表、新增、编辑、删除。新增不填密码自动生成 16 位。
  改完写回 `config.toml`（先存 `.bak`），并热加载：新节点不用重启
  就能用密码上报（HTTP `/report` 与 gRPC 鉴权都走同一份 live 配置）。
  改名不支持，删了重建。删节点不删历史曲线。
- **动态分组**：新增、删除。客户端用同一条命令自动注册。
- **告警**：改 `notify_interval` / `offline_threshold`（≥30 秒）、
  Telegram 开关 / `bot_token` / `chat_id` / `title`，保存后热加载，
  不用重启。微信 / 邮件 / webhook 仍改 `config.toml` 后重启。
- **一键安装命令**：选节点 → 生成 `install_sh` 与 `direct_cmd`。
  `install_sh` 是服务端 `/i` 渲染的完整安装脚本（自动下载客户端、
  写 systemd）；`direct_cmd` 是直接跑 `stat_client` 的命令。
  透传 `cm` / `ct` / `cu` 可换三网延迟测速 IP，例如
  `/api/admin/install?name=h1&cm=1.2.3.4:80&ct=...&cu=...`。

## API（都要 JWT）

```
GET    /api/admin/hosts
POST   /api/admin/hosts            {name, password?, alias, location, type, monthstart, notify, disabled, labels}
PUT    /api/admin/hosts/{name}     同上（password 留空保持不变）
DELETE /api/admin/hosts/{name}
GET    /api/admin/groups
POST   /api/admin/groups           {gid, password?, location, type, notify, labels}
DELETE /api/admin/groups/{gid}
GET    /api/admin/notify
PUT    /api/admin/notify           {notify_interval?, offline_threshold?, tgbot_enabled?, tgbot_bot_token?, tgbot_chat_id?, tgbot_title?}
GET    /api/admin/install?name=h1&proto=http|grpc&base=https://...&cm=..&ct=..&cu=..
```

原有 `GET /api/admin/config.json` / `stats.json` 仍可用。

## 实现说明

- `server/src/main.rs`：`G_CONFIG` 由 `OnceCell<Config>` 改成
  `OnceCell<Arc<RwLock<Config>>>`，加 `config_snapshot()` /
  `rebuild_notifiers()`；路由加 `/admin` 与 `/api/admin/*`。
- `server/src/stats.rs`：`StatsMgr` 持有共享的 `hosts_map` /
  `hosts_group_map` / live config；`sync_hosts()` 原地替换并保留
  `last_network_in/out`、`latest_ts`；定时线程每 500ms 从 live
  配置读 `offline_threshold` / `notify_interval` / `group_gc`。
- `server/src/admin.rs`：上面所有接口；`apply_config()` 先改内存、
  `rebuild_maps()`、写盘、再同步 `G_CONFIG` / `StatsMgr` /
  重建 notifier。
- `server/src/config.rs`：`Config` / `HostGroup` 加 `Clone` /
  `Default`；`hosts_map` 等运行时字段不再序列化进文件；
  新增 `rebuild_maps()` / `save_to_file()`。
- `server/src/notifier/*.rs`：`tgbot` / `wechat` / `email` / `log`
  的 `Config` 加 `Clone`，供重建 notifier 时 `Box::leak` 一份克隆
  （每次保存漏几 KB，可接受）。
- `web/admin.html`：独立管理页（不用改 React 打包产物），
  由 `rust-embed` 随服务端一起编译进二进制，访问 `/admin` 即可。

## 顺带修的上游 bug

上游原版 `POST /api/admin/authorize` 登录是坏的：`jsonwebtoken`
默认 feature 没开 `rust_crypto` / `aws_lc_rs`，一点登录就 panic
（`could not determine CryptoProvider`）。本 fork 在
`server/Cargo.toml` 给 `jsonwebtoken` 开了 `aws_lc_rs`，登录已实测通过。

注意：后台保存会把 `config.toml` 按 TOML 重新排版，注释会丢，
保存前会先存一份 `config.toml.bak`。`latest_ts` 等运行时字段不写入文件。

## 不热加载的东西

监听地址（`http_addr` / `grpc_addr`）、gRPC TLS、
`admin_user` / `admin_pass` / `jwt_secret`：改了要重启服务端。
`server_url` 改了只影响新生成的安装命令，不用重启。

## 构建验证

```bash
cargo check -p stat_server
cargo build --release -p stat_server
./target/release/stat_server -c config.toml
# 再开一个终端：curl 上报或跑 stat_client，看 /admin 新增节点后能否上线
```

## Komari 三项对照实现（2026-11-28，用户要的分组/月流量上限/备注）

Komari 侧的事实（直读 azjp03 `/opt/komari/data/komari.db`）：
- `clients.group`：自由字符串，首页页签按它筛（Azure/Alice/Oracle/WAP）
- `clients.traffic_limit`（字节，0=不限）+ `traffic_limit_type`（max 取上下行较大者 / sum 取和）
- `clients.remark`（私密）+ `clients.public_remark`（公开）
- 延迟是 `ping_tasks` 5 个 TCP 任务（江苏/苏州三网，60 秒），与这三项无关

SSR 侧实现（本 fork）：
- `Host` 新增字段：`group: String`（默认 ""）、`traffic_limit: u64`（字节，0=不限）、
  `traffic_limit_type: String`（"max"/"sum"，默认 "max"）、`remark: String`（私密）、
  `public_remark: String`（公开）。`HostStat` 同样加前四项（`remark` 除外，永不进 stats.json）。
- 月用量沿用现成的 `network_in - last_network_in`（monthstart 1 号重置），上限百分比由
  展示层算：max 取上下行较大者，sum 取上下行之和。超限只显示，不自动告警。
- 动态注册的组（`hosts_group`）仍走 `gid`；`inst_host` 时把新主机 `group` 设为 `gid`，
  这样一键注册的节点自动带上分组。
- **不要复用 `gid` 做分组展示**：`gid` 是动态注册的鉴权分组，上报的 `stat_t.gid`
  对不上主机 `gid` 时服务端会丢弃该次上报。

### 首页（React 打包产物）的改法

首页 `web/static/js/main.*.js` 是上游预编译产物、无源码，三项显示靠打补丁
（脚本 `tools/patch_homepage.py`，对原文做精确字符串替换，匹配不到就报错退出，
不静默跳过；打补丁前备份原文件为 `main.*.js.orig`）：
- 月流量格：月流量调用点 `uw(e,e.network_in-e.last_network_in,e.network_out-e.last_network_out)`
  改为 `uwCap(...)`，`uwCap` 在 `uw` 定义前插入：原样调 `uw` 再追加一行
  `已用/上限 · 百分比`（仅 `e.traffic_limit>0` 时显示）。实时流量与总流量两个 `uw` 调用点不动。
- 名字格：`fw(e)` 末尾追加分组小 pill（`e.group` 非空时）与公开备注小字
  （`e.public_remark` 非空时）。
- 分组页签：`t.servers.map((` 前加 filter，读 `window.__ssrGroup`（空=全部）；
  `web/index.html` 注入页签脚本：fetch `json/stats.json` 取分组列表渲染页签，
  点击改全局变量，React 每秒轮询重渲染即生效。未分组的节点归到“未分组”。
