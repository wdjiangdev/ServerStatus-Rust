# SSR × Komari 增强版 改动说明

基于 ServerStatus-Rust 上游 `485b2dd`（v1.8.2），融合 Komari 的三项功能。所有新功能都可在 `config.toml` 中开关，旧配置文件不改也能直接运行；新客户端与旧服务端、旧客户端与新服务端均可互通（proto 只新增字段 47）。

## 1. 到期 / 价格 / 续费提醒
- `hosts` / `hosts_group` 新增可选字段：`expire`（到期日）、`price`、`billing`（计费周期）、`remark`（备注）、`hidden`（隐藏节点）。
- `expire` 不填时自动读取原 `labels` 里的 `ndd=`，老配置直接生效。
- 新增 `[expire_notify]`：剩余天数命中 `days`（默认 7/3/1/0）时，通过已启用的 tgbot / wechat / email / log / webhook 发送提醒；每台每天最多一次，过期后按 `overdue_days` 继续提醒。离线机器同样会提醒。
- webhook 脚本新增事件 `"Expire"` 和变量 `expire_msg`，示例配置的 Discord/Slack/企业微信/Bark 已加好分支。
- `hidden = true` 的节点不会出现在 `/json/stats.json`、卡片面板、历史接口中，管理接口仍可见。

## 2. 延迟监测（Komari Ping 任务）
- 客户端新增参数 `--ping-task "名称@host:port,名称2@icmp:8.8.8.8"`（环境变量 `SSR_PING_TASK`），`--ping-task-interval 5`（秒）。
  - TCP：测建连耗时；ICMP：调用系统 `ping` 命令。
  - 每个任务上报：当前延迟、最近 60 次的平均延迟和丢包率。
- 服务端 `ping_tasks = [{name, target}]`，一键安装脚本 `/i` 会自动把任务写进客户端启动参数（URL 加 `&ping-task=0` 可跳过）。
- 新增 `client_download_url`：让一键安装脚本下载本改版客户端，而不是官方 release（官方客户端没有 `--ping-task`）。

## 3. 历史负载曲线
- 服务端每 `history.interval` 秒（默认 60）记录每台在线机器的 CPU、内存、Swap、硬盘、Load1、网速、TCP/UDP/进程、三网延迟和丢包、自定义延迟任务。
- 默认保留 72 小时，每 5 分钟和退出时写入 `history.json`，重启后自动加载。
- 接口：`GET /api/history/{name}?hours=24`（列式 JSON）。

## 4. Komari 风格前端（纯静态，无 CDN 依赖）
- `/dash`：卡片面板（在线状态、CPU/内存/硬盘进度条、网速、本月流量、价格、到期倒计时、延迟徽章、按 type 分组、搜索、深色模式、汇总栏）。
- `/node?name=xx`：节点详情 + 1h/6h/24h/3d 历史曲线。
- `web_theme = "komari"` 时首页 `/` 显示卡片面板；原版界面固定在 `/classic`。
- 新增接口 `GET /api/site`。

## 5. 网页后台（在线改配置）
- 地址 `/admin`，用 config.toml 里的 `admin_user` / `admin_pass` 登录（浏览器弹窗）。没设置时用启动日志里打印的随机密码，后台重启后会沿用同一个密码。卡片面板右上角有「后台」入口。
- **节点管理**：表格里增删改节点，可改名称、密码、显示名、位置、类型、labels、到期日、价格、周期、备注、月流量起始日、通知、隐藏、禁用。页面会生成每台机器的一键安装命令。
- **原始配置**：直接编辑完整 config.toml，可改通知方式、延迟任务、历史记录、到期提醒、分组等任何配置。支持「校验」「保存并重启」「仅重启」。
- 保存前会做完整校验（TOML 语法、name/gid 重复、空密码、到期日格式、监听地址）；保存时把旧文件备份为 `config.toml.bak.时间戳`（保留最近 10 个），写入后服务端自动原地重启（约 2 秒）。重启前会保存历史数据，客户端自动重连。
- 节点表格保存时，只重写 `hosts = [...]` 这一段，其它配置和注释原样保留。数组内部的注释会丢失。
- 用 `--cloud`（环境变量配置）启动时，后台只读，不能保存。
- 接口：`GET/POST /api/komari/admin/config`、`GET/POST /api/komari/admin/hosts`、`POST /api/komari/admin/restart`，全部需要管理员认证。
- **安全建议**：务必设置强 `admin_pass`，并通过 HTTPS 反代访问，因为 Basic 认证是明文传输。

## 改动文件
- `common/proto/server_status.proto`：`PingResult`，`StatRequest.ping_results = 47`
- `client/src/ping_task.rs`（新增）、`client/src/main.rs`
- `server/src/history.rs`、`server/src/admin.rs`（新增）、`config.rs`、`payload.rs`、`stats.rs`、`http.rs`、`main.rs`、`assets.rs`、`notifier/*.rs`
- `web/komari/*`（新增）、`web/jinja/client-init.jinja.sh`
- `config.toml`：新增配置示例

## 未做 / 已知限制
- Python 版客户端（stat_client.py）未加延迟任务。
- 改延迟任务后，需要重新执行一键安装脚本或手动改客户端参数，客户端不会自动拉取。
- 网页终端、远程执行没有移植（涉及安全），需要的话可以再加。
