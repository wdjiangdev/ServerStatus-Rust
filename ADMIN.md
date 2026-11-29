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
GET    /api/admin/ping-targets
PUT    /api/admin/ping-targets     {cm?, ct?, cu?}（host:port，留空的字段保持不变）
GET    /api/admin/install?name=h1&proto=http|grpc&base=https://...&cm=..&ct=..&cu=..
```

公开接口（不要 JWT，客户端用）：`GET /api/ping-targets` → `{"cm","ct","cu"}`。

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

## 三网延迟探测目标后台设置（2026-11-28，用户要的“后台能改三网目标”）

原来：探测目标是客户端启动参数 `--cm/--ct/--cu`（默认 `cm/ct/cu.tz.cloudcpp.com:80`），
`PingData.probe_uri` 只在 ping 线程启动时解析一次，改目标必须重起客户端。

现在（本 fork）：
- 服务端 `Config` 新增 `ping_cm/ping_ct/ping_cu`（host:port，默认仍是 tz.cloudcpp.com 三个），
  存 config.toml，`GET/PUT /api/admin/ping-targets`（要 JWT）读写，`apply_config` 热加载。
- 公开接口 `GET /api/ping-targets`（无鉴权，返回 `{"cm","ct","cu"}`）：客户端启动拉一次，
  之后每 5 分钟轮询；拉不到（主控挂了/旧版服务端）就用启动参数/默认值。
- 客户端 `status.rs`：ping 线程每轮（1 秒）读一次共享 `probe_uri`，变了就重新解析并
  切换目标、丢包窗口重算，不重启线程；`start_ping_targets_watcher` 每 5 分钟拉取并
  更新三路 `probe_uri`。`--disable-ping` 时不拉取。
- 新装客户端：`/i` 的 `init_client` 在 query 参数没给 cm/ct/cu 时，默认带上主控当前存的
  三个值作 `--cm/--ct/--cu`（启动参数仍是兜底）。
- 交叉构建 aarch64 musl 客户端：musl.cc 的工具链是 32 位二进制，在本机段错误跑不起来；
  改用 Bootlin 64 位工具链（`~/.local/musl-cross/aarch64--musl--stable-2024.02-1`），
  `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER` / `CC_aarch64_unknown_linux_musl` /
  `AR_aarch64_unknown_linux_musl` 指向它的 `aarch64-linux-gcc/ar`。

## Komari 式进后台与设置交互（2026-11-29，用户要的“跟 Komari 一样”）

Komari 侧的事实（直读 komari-web 源码 `main` 分支）：
- 每页顶部导航栏，右边一个「登录」按钮，点开是登录对话框（用户名/密码，错了在框里
  显示），登录成功直接跳 `/manage`；已登录时按钮变齿轮进 `/manage`，在管理页里
  变成退出 + 回首页两个图标。
- `/manage` 是左侧边栏 + 右边内容区布局，节点表、设置（站点/SSO/通用分开的子页）、
  会话、账号各是一页，不是全堆在一页上滚动。

SSR 侧实现（本 fork，只改 `web/` 静态文件，服务端不用动）：
- 首页 `web/index.html` 注入登录入口脚本（与分组页签同款注入方式）：右上角固定按钮，
  未登录显示「登录」，点开对话框（用户名/密码，Enter 提交，错了框里显示），成功后
  token 存 `sessionStorage['ssr_token']` 并跳 `/admin`；已有有效 token 时（启动时调
  一次 `GET /api/admin/hosts` 验）按钮变「进入后台」，直跳 `/admin`。
- 后台 `web/admin.html` 改成侧边栏切页：左边栏（节点/动态分组/告警/探测目标/安装命令）
  + 右边一次只显示一个区（`showSection`），顶部有「← 回首页」与退出登录；登录卡片
  保留，作为直接访问 `/admin` 且无 token 时的兜底。
- 保存反馈不再用 `alert` 弹窗：每区一个行内状态行（`setStatus`，绿字已保存/红字失败
  原因）；删除改二次确认（点一次变「确认删除？」，4 秒内再点才执行），提示文字保留
  在状态行里；复制 install_sh 失败时仍用 `prompt` 兜底。
- 视觉打磨（2026-11-29，用户嫌丑，本地 headless Chrome 截图核对后改）：
  后台改浅灰底 + 白卡片 + 圆角阴影；侧边栏是无边框导航项（hover/选中浅灰）；
  节点表单改三列带标签格子；表格去竖线、只留底边，包一层横向滚动不再挤断字；
  保存类按钮蓝色主按钮。首页分组页签改浅色分段控制器（灰胶囊底、选中白底带阴影），
  登录按钮挂进同一行右侧（白底细边框），不再是悬浮深灰药丸。
