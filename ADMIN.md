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

## 与他人 v2 版（Komari 功能合集）的合并（2026-11-29，用户让“把它的也包括进来”）

来源：用户给的包 `ssr-komari-20261129-v2.tar_0_uc8v.gz`（`~/workspace/user/files/`），
对方基于同一上游基线 485b2dd 改的。补丁 `source/komari-changes.patch` 对上游干净，
合进本 fork 时三个文件有冲突（client/src/main.rs、server/src/config.rs、
server/src/main.rs），手动解了；其余文件直接合入。

用户定的口径（2026-11-29 13:26）：
- 后台功能把对方的也包括进来，但 admin 的逻辑按我的（JWT + 热加载，不走对方的
  Basic 认证 + 保存重启；对方的 `/admin` 整页没要，原始配置编辑器并进我的 `/admin`
  做一个新区）。
- remark 做成首页可选显示（每节点一个“首页显示公开备注”开关）。
- 首页面板按我的（经典首页 + 分组页签 + 登录入口）；对方的卡片面板只作为附加页 `/dash`。

合进来的对方功能：
- 到期/价格/续费提醒：Host/HostGroup 加 `expire/price/billing/hidden`；`expire` 为空
  时沿用标签里的 `ndd=`；`[expire_notify]`（默认关闭，到期前 7/3/1/0 天、当天及过期后
  每天提醒，提醒文案走 `[expire_notify].tpl` 的 minijinja 模板，经 tgbot/wechat/
  email/log/webhook 发，webhook 脚本里可用 `expire_msg`）。到期检查在 stats 循环里
  每分钟跑一次（只在当天配置的 hour 之后发，每天每机只发一次）。
- 自定义延迟任务：客户端 `--ping-task "名称@host:port,名称2@icmp:1.1.1.1"` 与
  `--ping-task-interval`（默认 5 秒）；TCP 测建连耗时，ICMP 调系统 `ping` 命令
  （客户端上要有 `ping`）；结果经 proto 新消息 `PingResult`（`StatRequest.ping_results = 47`）
  上报；服务端 config 有 `ping_tasks = [{name, target}]`，`/i` 安装脚本默认带上。
- 历史负载曲线：`server/src/history.rs`，每 `history.interval` 秒（默认 60）对在线
  主机采样一次（CPU/内存/swap/磁盘/负载/上下行/TCP/UDP/进程数/三网延迟丢包/自定义任
  务），内存环形队列 + 每 5 分钟落盘 `history.file`（默认 `history.json`，相对路径
  按服务端启动目录解析，试跑配绝对路径）+ 退出前保存，启动自动加载；
  `GET /api/history/{name}?hours=24` 列式返回；`HistoryConfig.enabled` 默认 true，
  保留 `retention_hours` 默认 72 小时。`/node?name=xx` 详情页画 1h/6h/24h/3d 曲线。
- Komari 风格前端（`web/komari/*`，纯静态）：`/dash` 卡片面板（状态、CPU/内存/磁盘
  条、速率、月流量、价格、到期倒计时、延迟徽章、按类型分组、搜索、深色模式、汇总条），
  `/node` 详情页；`web_theme = "komari"` 时 `/` 走卡片面板，`web_theme` 默认仍是
  `"default"`（经典首页），`/classic` 永远是经典首页。`GET /api/site` 返回站点信息。
- 一键安装客户端下载地址：config 的 `client_download_url`（`{arch}` 替换为
  x86_64/aarch64），`/i` 优先从它下载客户端，解决上游 v1.8.2 发布缺失导致的 404。
  试跑用本 fork 的 GitHub Release 地址（见下）。

没按对方原样要的东西（有意的分歧，KOMARI_CHANGES.md 描述的是对方原版，以这里为准）：
- 对方的 `/admin`（Basic 认证 + 节点表格 inline 编辑 + 保存重启）没要；对方的
  `server/src/admin.rs` 没合（只抽了里面的 `validate` / 备份写回 / 重启逻辑重写进
  我的 `admin.rs`，走 JWT）。对方的 `web/komari/admin.html` 已删。
- 对方的 `remark` 是公开的（进 stats.json、/dash 显示）；我的 `remark` 是私密的、
  永不进 stats.json。合并口径：对方的 remark 一律映射到我的 `public_remark`；
  统计补齐、到期提醒、/dash 都读 `public_remark`。私密 `remark` 只在后台（节点表单、
  `/detail`）出现。
- 对方改任务要重装客户端（他们文档里自己写的已知限制）。本 fork 改了：客户端启动
  拉一次 `/api/ping-tasks`，之后每 5 分钟轮询，列表变了旧任务线程下一轮自动退出、
  新线程按新列表启动（`ping_task.rs` 的代次机制），不用重装；主控的列表是唯一事实
  来源（含空列表，拉不到才留启动参数）。`--disable-ping` 时不轮询。
- `toml_edit` 依赖没留：对方用它做 hosts 段落级写回；我的节点表格走 `apply_config`
  整文件重写，原始配置编辑器直接写原文，都不需要它。

新增的后台（我的 `/admin`，JWT + 热加载）：
- 节点表单加：到期日、价格、计费周期、隐藏、「首页显示公开备注」开关；节点表加
  到期（带剩余天数）、价格两列，告警/禁用格加隐藏标记；备注格在公开备注被关掉时标
  “首页不显示”。`show_remark` 默认 true；关掉后 stats.json 里 `public_remark`
  为空串（首页与 /dash 都不显示，备注本身还存在配置里，后台随时能看到能改）。
- 动态分组表单加：到期日、价格、计费周期、备注、隐藏；分组表加到期/价格/备注三列。
- 侧边栏新区「原始配置」：textarea 编辑整份 config.toml，校验 / 保存（热加载）/
  重新加载 / 仅重启。保存前校验（TOML 语法、name/gid 重复、空密码、到期日格式、
  监听地址格式），自动备份 `config.toml.bak.<时间戳>`（保留最近 10 个），写回原文
  保留注释；监听地址/TLS 变了会提示需点「重启服务端」。重启是原地 `exec` 自身
  （延迟 1 秒，先保存历史数据，随机管理员密码/jwt secret 经环境变量沿用，systemd
  下同一 PID 换新进程）。cloud 模式（环境变量配置）下不可编辑。
- 到期提醒、延迟任务（`ping_tasks`）、历史记录配置都在「原始配置」里改；
  到期提醒默认关闭。

发布与 /i 修复：
- Release 构建（musl 静态，x86_64 + aarch64）打 tag `v1.8.2-admin-panel` 发到本 fork
  的 GitHub Release，附 `client-x86_64-unknown-linux-musl.zip` 与
  `client-aarch64-unknown-linux-musl.zip`（zip 里是 `stat_client`）；试跑 config 的
  `client_download_url` 指到该 Release 地址，`/i` 从此不再 404。
- Release 服务端二进制也替换了试跑的 debug 版：release 版资源内嵌，不再需要把
  `web/` 拷到绿云主机上的编译期路径（之前 debug 版的临时办法）。

部署（2026-11-29，jpsbank 试跑已上线）：服务端换 release 版（musl 静态，
14,047,664 字节，sha256 0e86b6dd…）+ 5 台客户端全换 release 版（x86_64
fa0de571…、aarch64 18b5321c…）；`client_download_url`、`history.file`
（绝对路径 `/opt/ssr-trial/workspace/history.json`）、`[expire_notify]`
（enabled=false）写进试跑 config。旧 debug 二进制在各机旁留
`.bak-20261129-1400`。验证：5 台全在线、三网延迟正常、`/api/history` 有数、
`/dash` 200、原始配置编辑器 dry_run 与真实保存（热加载）都通、
show_remark 开关实测隐藏/恢复公开备注、`/i` 脚本已带新 GitHub 下载地址。
ping_tasks 下发验证通过（2026-11-29 14:11）：下发 test-1111（1.1.1.1:80）后
5 台 4 分钟内全部上报 ping_results（延迟/丢包/均值），全程没重装客户端；
任务随后已从主控清除，14:16 复核 5 台 ping_results 已全部清空。

部署踩的坑：往 config.toml 末尾追加 `client_download_url` 时，它落进了最后
一个 `[[hosts]]` 表里被静默忽略（TOML 里裸键值属于上一个表头），`/i` 仍走
coding.net 分支；后来一次 PUT 节点触发整文件重写，才把这行“洗掉”成空值。
教训：顶层键必须放在第一个 `[[hosts]]` 之前；原始配置编辑器只校验 TOML
语法与重复名，不会发现这种放错位置的顶层键。

## 后台显示节点 IP（2026-11-29，用户要的“跟 Komari 一样”）

背景：`/detail` 页本来就有“IP”列，但它读的是客户端 `--ip-info` 上报的
`ip_info.query`；试跑 5 台客户端都没开 `--ip-info`，所以那列全是
`xx.xx.xx.xx`，等于没有。Komari 后台的 IP 是服务端看到的连接来源地址。

实现（只改服务端，客户端不用动、不用重装）：
- `StatsMgr` 加 `last_ip: HashMap<name, ip>`：HTTP 上报时用 axum 的
  `ConnectInfo<SocketAddr>` 取 TCP 对端地址，gRPC 上报时用
  `request.remote_addr()`；每次上报成功后记一次（主控看到的就是节点
  公网 IP；直连时是真 IP，走代理/隧道时是代理出口 IP）。
- 只供后台用：`GET /api/admin/hosts` 给每个节点多带一个 `ip` 字段；
  `/detail` 的 IP 格优先用来源 IP，其次用 `ip_info.query`，都没有才显示
  `xx.xx.xx.xx`。IP 不进 `HostStat`、不进公开 `stats.json`、不在首页显示。
- 后台节点表加一列 IP（只显示，不可编辑；没上报过的节点为空）。
- 服务端启动时 `axum::serve` 要用
  `into_make_service_with_connect_info::<SocketAddr>()`，否则 ConnectInfo
  拿不到对端地址。

部署（2026-11-29 16:40，已验证）：只换了服务端 release 版（提交 62a4da7，
二进制 sha256 d1f61a57…，旧版备份 stat_server.bak-20261129-1640），客户端
不用动。验证：`/api/admin/hosts` 5 台 IP 全对（与已知公网 IP 一致），
`/detail` 0 个 `xx.xx.xx.xx` 占位，公开 stats.json 不含 ip 键。

## HTTPS 监听与后台证书设置（2026-11-29，用户：后台可以设置证书地址，用我自签的证书）

背景：服务端之前只有 HTTP（8080），浏览器自动把 http 升成 https 后打不开
（2026-11-28 用户遇到过）。上游只有 gRPC 有 TLS（tls_dir + grpc_tls），
HTTP 没有。

实现（服务端，`server/src/tls.rs` 新文件 + config/main/admin）：
- 新配置三项（老 config.toml 能直接加载，都为空 = 不开 HTTPS）：
  `https_addr`（如 0.0.0.0:8443）、`tls_cert`（PEM 证书链文件）、
  `tls_key`（PEM 私钥文件）。HTTP 监听（http_addr）不受影响，客户端
  继续走 HTTP 上报，不用重装。
- 启动时若 `https_addr` 非空：`load_tls_config()` 读 PEM（证书链用
  `CertificateDer::pem_slice_iter`，私钥用 `PrivateKeyDer::from_pem_slice`，
  支持 PKCS8/SEC1/RSA），`rustls::crypto::aws_lc_rs` 做 provider，TLS 1.3/1.2；
  `TlsListener` 实现 axum 0.8 的 `Listener` trait（TcpListener +
  tokio-rustls TlsAcceptor，握手失败只记日志、继续等下一个连接），同一套
  Router 再挂一个 HTTPS 监听。证书加载或绑定失败只记 error、HTTPS 不开，
  HTTP 照常跑，不会把服务搞挂。
- 后台新接口 `GET/PUT /api/admin/tls`（JWT）：PUT 先校验——地址能解析成
  SocketAddr、证书+私钥文件能加载通过——再保存；改了任何一项都提示需重启。
  `save_raw` 的需重启判定也加了这三项。
- 后台侧边栏新区「HTTPS 证书」：监听地址 / 证书文件 / 私钥文件 + 保存 +
  重启服务端按钮；保存反馈走行内状态行。

部署（2026-11-29 17:17，已验证，提交 676af85）：只换服务端 release 版
（二进制 sha256 5d0caf52…，旧版备份 stat_server.bak-20261129-1718），
再经新接口 `PUT /api/admin/tls` 写配置（接口本身先校验了证书加载），
重启后生效。验证：`https://jpsbank.6668800.xyz:8443/` 内外都 200、
证书域名校验通过；HTTP 8080 仍 200，5 台客户端照常上报、全在线；
后台页面已含「HTTPS 证书」区。试跑配置：`https_addr = 0.0.0.0:8443`、
`tls_cert = /root/cert.crt`、`tls_key = /root/private.key`。

## 首页直接显示三网延迟（2026-11-29，用户截图反馈“不显示三网延迟”）

原因：数据一直正常（stats.json 里 time_10010/time_189/time_10086 五台都有
数），但上游首页只在点开某行（展开行 fw(e)）后才显示
`延迟(联/电/移)` 和 `丢包(联/电/移)`；主表里没有延迟列，手机上不点开
就看不到。

实现：首页补丁第 6 处（tools/patch_homepage.py，LATENCY_LINE）：在名字格
（patch #3 的位置）追加一行 `延迟 联{time_10010} 电{time_189} 移{time_10086}ms`
（Math.round 取整，在线才显示，离线不显示 stale 值）。没做成独立列：
手机上表已经要横滑，再加一列延迟会被滑到屏幕外；在名字格里手机和桌面
都能直接看到。用空格分隔、11px 灰字；窄屏会换成两行（中文字符间可断行，极少数情况下
数字可能被断在两行，值本身没错）。
展开行里的延迟/丢包原样保留。
本地真数据预览截图确认后部署；部署（2026-11-29 17:45，已验证，提交 6c77276）：
只换服务端 release 版（二进制 sha256 b73fa8af…，旧版备份
stat_server.bak-20261129-1745），重启后生效；验证： served 的
main.*.js 含延迟行标记，HTTP 8080 与 HTTPS 8443 都在听，5 台全在线。

## 首页 bundle 缓存戳（2026-11-29，手机看不到延迟行之后补的）

问题：延迟行部署后手机上看不到，电脑上右侧有显示。电脑右侧那列是
上游原生的「联通 | 电信 | 移动」列（xl 宽屏才显示，格里是 Yb(e) 的三网
丢包率色条，不是延迟 ms），手机上这列本身就是隐藏的；手机要看延迟
只能靠名字格下的新行。手机看不到新行，是因为手机浏览器标签页一直开
着旧页面（React 每秒只拉 stats.json 更新数据，不重新加载 JS），而
bundle 文件名没变（main.32884401.js），手机直接用了缓存的旧文件。

处理：web/index.html 里 bundle 引用改成 `main.32884401.js?v=7`。
静态处理器只看 uri.path()，查询串不影响服务端取文件；浏览器则把带
查询串的当成新地址，刷新即重新下载。**规矩：以后每次改首页 bundle，
把 ?v= 数字加 1。**（另：服务端静态文件不发 Cache-Control/ETag，
按规范没 Last-Modified 就没有启发式新鲜期，但手机浏览器仍可能凭
启发式缓存旧文件，所以改名/加戳是最稳的办法。）
部署（2026-11-29 18:10，已验证，提交 faaad7d）：只换服务端 release 版
（二进制 sha256 1f6466ab…，旧版备份 stat_server.bak-20261129-1810），
重启后生效；验证：首页 HTML 含 `?v=7`，带戳的 JS 地址 200 且含延迟行
标记，5 台全在线。用户侧：手机关掉旧标签页、重新打开链接即可看到；
只切回旧标签页不刷新是看不到的。

## 展开行 spec 自动生成 + 后台 IP 显示 v6（2026-11-29）

### 问题
- 用户点开首页展开行，发现最下方那行信息没有：只有 `#序号 + 系统图标`，没有官网示例里的 `1C/2G/20G 📅 2027/03/05`。
- 原因：展开行最下方那行（`fw(e)`）只渲染 labels 里的四项：os 图标、gid、spec、ndd。试跑 5 台的服务端配置里 labels 是空的，只有服务端自动补的 `os=`，所以 spec/ndd 都没有。TCP/UDP/进程、时延那几行是统计字段，一直是有的，缺的只是 spec/ndd 这一行。
- 后台 IP 只有 v4：服务端记录的是上报连接的来源 IP，客户端连的是只有 A 记录的域名，所以永远是 v4；服务端的视角里拿不到客户端的 v6。

### spec 自动生成（服务端，stats.rs 补齐）
- 在 labels 补齐（os= 同一处）加：labels 里没有 `spec=` 时，按实测硬件自动补 `spec={cpu}C/{mem}G/{disk}G`。核数取 `sys_info.cpu_num`（客户端上报），内存 `memory_total`（单位 KB）÷1024÷1024 四舍五入，硬盘 `hdd_total`（单位 MB）÷1024 四舍五入。
- 配置里已写 `spec=` 的优先，不覆盖。试跑 5 台算出来：jpsbank 1C/2G/25G、kr2arm02 1C/4G/45G、us2amd 2C/1G/45G、sgparm01 1C/4G/45G、kr1arm02 1C/4G/45G。
- ndd（到期日）不自动生成：续费日期只有用户知道。填法：后台节点表单「到期日」字段（留空沿用标签里的 ndd），或原始配置里 labels 加 `ndd=2027-11-01`；填了之后展开行出现 📅 日期，`expire` 字段也随之有值（到期提醒与首页到期列都用它）。

### 后台 IP 显示 v6（客户端 + 服务端）
- proto 增加 `string ipv6 = 48`（StatRequest，`common/proto/server_status.proto`）。
- 客户端 `status::get_network` 在 v6 探测（TCP 连 ipv6.google.com:80）成功时，取该连接的本地地址，就是本机出站公网 v6，启动时一次，写进 `stat_base.ipv6`，随每次上报发给服务端。没 v6 的节点（如 kr2arm02，实查接口上无全局 v6）连不上，字段为空。
- 服务端 `StatsMgr` 加 `last_ipv6`（与 `last_ip` 同 pattern）：HTTP 与 gRPC 上报处理里收到非空 ipv6 即记录；`GET /api/admin/hosts` 每台附加 `ipv6`；后台节点表 IP 格 v4 下方第二行显示 v6；`/detail` 的 IP 格同样两行。
- 隐私边界不变：v6 只进后台，不进 stats.json / 首页。实查 5 台 v6：jpsbank `2a12:a304:4:e47::a`、us2amd `2603:c024:c01a:10aa:0:f266:ca88:4f81`、sgparm01 `2603:c024:450a:387e:c437:1a20:a77b:2f34`（另有 HE 隧道地址，以出站主用为准）、kr1arm02 `2001:470:fec1::2`（HE 隧道）等、kr2arm02 无。

### 构建坑
- 本机 `strip` 是 x86_64 的，认不出 aarch64 二进制（`Unable to recognise the format`），会让整条构建命令在最后一步失败（三个 cargo build 本身都已成功）。aarch64 客户端改用 Bootlin 工具链的 `aarch64-linux-strip`。

## 首页“价格/到期”单列（对标 Komari Mochi detailed 的 Price 列，2026-11-29）

### Mochi detailed 视图的 Price 列到底是什么
- 用户指的列是 Mochi 主题 detailed 视图（Modern/Compact/Classic/Detailed/Task/Earth 六种视图之一）表格里的 Price 列。云浏览器打不开用户的 Komari 首页（两个环境都是 ERR_CONNECTION_REFUSED；服务端本身正常，本机 curl /api/public 200、主题确认是 Mochi——是云浏览器那条网络到不了这个 IP:端口，不是服务挂了），改读了线上正在跑的主题代码（/assets/entry-index-*.js + chunk-Index-*.js + chunk-use-ping-summary-*.js），以此为准。
- Price 列是**一列**，由组件 Ga（定义在 chunk-use-ping-summary，TS）渲染，每行最多三组徽标（wrap 换行）：
  1. 价格徽标（紫）：`{currency}{price}/{周期}`，周期由 billing_cycle（天数）映射：27–32 月、87–95 季、175–185 半年、360–370 年、720–750 两年、1080–1150 三年、-1 一次性、其余 `{N} 天`。price=-1 显示 Free，price=0 则**整个格子只剩 tags**（无价格、无到期徽标）。
  2. 到期徽标（绿/橙/红）：天数 = ceil((expired_at - now)/天)；≤0 或 ≤7 天红、≤15 天橙、其余绿；≤0 显示“已过期”、>36500 天显示“长期”、其余“还剩 N 天”。只显示天数，不显示日期（日期在徽标 title 里）。
  3. tags 徽标（Tp）：tags 字段按 `;` 切分，每个一个彩色徽标，可写 `<颜色>` 后缀指定颜色（如截图里红色的“500 Mbps”就是 tag）。
- **备注不在这一列里**：detailed 视图的整份首页代码里没有 remark 字段。用户说的“备注的价格、到期日期”是指“后台备注栏里填的价格、到期日等信息”，不是备注文本本身。SSR 的公开备注继续显示在名字下方，不动。
- 免费节点在 Mochi 里 Price 格是空的（price=0）。SSR 没有 tags，为避免 4/5 行空白，免费节点显示“免费/长期”，这是有意的偏离。

### SSR 实现（补丁 #7，tools/patch_homepage.py）
- 表头与行里各插一列，位置在硬盘列之后、三网列之前，`hidden w-44 lg:table-cell`（桌面可见）。表头“价格/到期”。
- `peCell(e)` 两行：第一行价格（`price + "/" + billing`，空=免费）；第二行到期（`expire 日期 · 剩 N 天`，无 expire=长期；已过期/今天到期/≤7 天红，≤15 天橙）。Mochi 只显示天数，SSR 第二行同时显示日期（用户明确要“到期日期”）。
- 坑：上游样式表里**没有 `.flex-col`**（Tailwind 按需生成，源里没用过就不生成），`className="flex flex-col"` 会失效成横排，两行内容并排挤在一起还断字。布局必须用内联 `style:{display:"flex",flexDirection:"column"}`；两行再加 `whiteSpace:"nowrap"` 防断字；列宽 w-36 太窄改 w-44。
- 数据（后台已填，Komari 按 IPv4 核对）：jpsbank $25/年付/2027-11-01（expire_days 337）；其余 4 台价格/到期留空 → 显示免费/长期。填数坑：ssh heredoc 用不加引号的 `<<EOF` 会把 `$25` 里的 `$2` 当变量展开成 `5`，必须用 `<<'EOF'`。
- 部署（2026-11-29 18:34）：服务端 release（sha256 ab8b224d…，备份 stat_server.bak-20261129-1834），客户端不用动；公网验证：首页 ?v=8、JS 含 peCell、5/5 在线；本地真数据预览截图确认新列显示正常（jpsbank $25/年付 + 2027-11-01 · 剩337天，其余 免费/长期）。

## 名字格去掉分组 pill（2026-11-29）

- 用户要求（18:55，附首页截图）：节点名称里不用显示分组名称。
- 改动（补丁 #3/#4）：桌面名字格与手机展开行里的分组 pill 都去掉（GROUP_PILL 常量已删）；顶部的分组页签筛选保留，后台分组字段与分组管理不动。名字格剩三行：别名 + 公开备注 + 延迟行。
- bundle 缓存戳按规矩加 1：`?v=8` → `?v=9`。
- 部署（2026-11-29 18:59）：服务端 release（sha256 40e9bf4b…，备份 stat_server.bak-20261129-1859），客户端不用动；公网验证：首页 ?v=9、线上 JS 已无分组 pill 代码、备注/延迟/价格列/分组页签都在、5/5 在线。

## 名字格去掉公开备注（2026-11-29）

- 用户澄清（19:13、19:16）：从没让加节点的公开备注；他说的“备注”指带宽（月流量上限）、价格、到期这类后台信息字段；而且备注就算公开，也不是写在名字下面的。
- 改动（补丁 #3/#4 已删除，补丁 #6 重写）：经典首页名字格与手机展开行不再渲染公开备注；名字格现在只有别名 + 延迟行。带宽上限仍在月流量格（已用/上限 · %），价格/到期仍在价格/到期列——用户要的“备注”信息都在各自的列里，不丢。
- 公开备注字段本身还留在后台（admin 表单、/detail、/dash 仍在用），只是经典首页不再渲染；show_remark 开关仍控制 stats.json 里的 public_remark（影响 /dash）。
- bundle 缓存戳按规矩加 1：`?v=9` → `?v=10`。
- 部署（2026-11-29 19:17）：服务端 release（sha256 c060ac2a…，备份 stat_server.bak-20261129-1917），客户端不用动；公网验证：首页 ?v=10、线上 JS 已无 public_remark 渲染、延迟/价格列/分组页签都在、5/5 在线。

## 三网延迟目标改成苏州（2026-11-29）

- 用户要求：后台延迟按苏州的设置（与 Komari 的苏州 Ping 任务一致）。
- 新目标（PUT /api/admin/ping-targets，2026-11-29 19:17 生效，客户端 5 分钟内自动切，无需重装）：
  - 移动 cm = js-suzhou-cm-v4.ip.zstaticcdn.com:443（苏州移动）
  - 电信 ct = js-suzhou-ct-v4.ip.zstaticcdn.com:443（苏州电信）
  - 联通 cu = js-cu-v4.ip.zstaticcdn.com:80（Komari 没有苏州联通任务，用江苏联通）
- 坑：authorize 的用户名要用 "admin"；配置里第 47 行那个空 username 是邮件配置的，不是后台账号（后台账号是顶层 admin_user），空串登录返回 Missing credentials；密码仍读 /opt/ssr-trial/.admin_pass。

## 首页 Mochi 风格 chrome（2026-11-29）

- 用户要求：首页除节点展示部分，其他按 Komari Mochi 主题做；节点表格不动；Detailed 下拉不加（它是切换节点显示方式的）。
- 实现（全部在 web/index.html 内联脚本 + 样式，节点表格仍是上游 bundle）：
  - 顶栏：SERVER MONITORING + ServerStatus-Rust（蓝）+ GitHub 链接 + 登录按钮（原登录逻辑，按钮搬进顶栏）。
  - 统计卡片（5 张，数据来自 stats.json，每 2 秒刷新）：当前时间（本地时钟）、在线数 n/N + 百分比条、地区数（location 去重）、资产（CPU 核数取 labels 里 spec= 的 C 数求和、内存总量 memory_total 求和、硬盘总量 hdd_total 求和）、流量总览（↑ network_out 求和、↓ network_in 求和，累计值）。
  - 网速图：canvas 折线面积图，每 2 秒采一次在线节点的 network_tx/rx 求和，留最近 90 点（约 3 分钟），上行绿、下行红，下方显示当前 ↑/↓ 速率。注意：是实时滚动图，不是历史曲线（历史在 /api/history，按节点查）。
  - 搜索框：写 window.__ssrSearch，表格按补丁 #5 过滤（名字/别名/位置/分组/类型/labels 子串匹配，React 每秒重渲染，1 秒内生效）。
  - 分组页签：沿用原来的分段控制器，加 Group 标签，移到搜索框下方；总数行 “N servers total, M online”。
  - bundle 自带深色顶栏（#header，含暗色切换）用 CSS 隐藏，localStorage 强制浅色（Chakra 默认深色），#body 的负上边距清掉，避免双顶栏和深浅混搭。
- bundle 缓存戳按规矩加 1：`?v=10` → `?v=11`。
- 部署（2026-11-29 19:23）：服务端 release（sha256 d6bf54d0…，备份 stat_server.bak-20261129-1923），客户端不用动；公网验证：首页 ?v=11、线上 JS 含搜索过滤、5/5 在线；本地真数据预览截图确认顶栏/卡片/网速图/搜索/分组/总数显示正常。

## 旧默认三网目标的实际地点（2026-11-29 查证）

- 旧默认值 cm/ct/cu.tz.cloudcpp.com:80 并不是同一个地方：cm 是 CNAME 到 gd.10086.cn（广州，广东移动，211.139.145.129），ct 是 CNAME 到 sh.189.cn（上海，上海电信，101.95.52.34），cu 直接解析到 110.242.68.247（石家庄，河北联通）。即：移动测广州、电信测上海、联通测石家庄，三地分散。
- 现苏州目标：移动/电信都在苏州，联通用江苏联通（无苏州专线），三地集中在江苏。注意本机本地 DNS 对这几个域名返回的是 198.18.x.x 假地址，须经 DoH/代理查真实解析。

## 按主机开关三网延迟 + 安装命令区改动（2026-11-29）

- 用户要求：部分机器可以设置不显示三网延迟；安装命令区要先选已有主机才能生成，新机器没处选。
- show_latency（默认显示）：
  - Host 增加 show_latency: bool（serde default true）；HostInput 同名（default_true）；create/update 沿用。
  - HostStat 增加 show_latency（default_as_true），stats 补齐时从配置复制；不进历史、不影响探测（探测照常跑，只是不显示）。
  - 首页名字格延迟行（补丁 #6）按 e.show_latency!==false 渲染；缺字段的老数据默认显示。展开行里的延迟/丢包明细不受影响（仍显示）。
  - 后台节点表单加「首页显示三网延迟」复选框；节点表告警/禁用列加「不显示延迟」标记。
- 安装命令区：
  - 输出分三段标明：install_sh 是唯一要在新机器上跑的（推荐，一键安装）；direct_cmd 是备用手动命令；init_url 仅供参考（脚本地址）。
  - 新增「新主机名 + 创建主机并生成命令」：调 POST /api/admin/hosts（只传 name，密码服务端自动生成），成功后刷新下拉框、选中新主机并生成。
- 部署（2026-11-29 19:33）：服务端 release（sha256 70586bbe…，备份 stat_server.bak-20261129-1931），客户端不用动；公网验证：首页 ?v=12、5/5 在线；开关实测：kr2arm02 关掉后 stats.json show_latency=false、首页名字格延迟行消失、其余 4 台正常，测完已恢复全开；新建主机 API 实测：建 tmp-install-test 成功、删后恢复 5 台。

## 后台节点列表（Komari Node list）+ 安装命令对话框（2026-11-29 晚）

用户 2026-11-29 19:18 截图要求：后台节点列表按 Komari Node list 做，添加主机按 Komari Install command 逻辑做。

### 节点列表（web/admin.html 节点区）
- 搜索框：名字/别名/位置/分组/IP 子串匹配（与分组页签叠加过滤）。
- `+ Add`：清空表单、回到顶部、聚焦 name。
- 列：名字（name 加粗 + alias 灰色小字同格）/ **版本** / 分组 / 位置 / IP（v4+v6，各带「复制」按钮）/ 类型 / 月上限 / **账单**（价格/周期 + 到期日·剩 N 天一格，免费/长期）/ 备注 / 标签 / 告警·禁用 / 操作。
- 每行操作：安装（跳到安装命令区并选中该主机、生成）/ 编辑 / 账单（打开编辑并聚焦价格）/ 删除。无远程终端（用户 2026-11-29 明确不要）。
- 私密备注列：备注格同时显示公开（标「公开」）与私密（标「私密」）备注；私密备注从不进 stats.json。

### 客户端版本（服务端改动，无需重装客户端）
- 客户端每次上报都带 `StatRequest.version`（CARGO_PKG_VERSION，如 1.8.2），服务端之前直接丢掉了。
- `StatsMgr` 新增 `last_version`（与 last_ip/last_ipv6 同构，admin-only）：HTTP report 从 JSON 体的 "version" 取，gRPC report 从 `request.version` 取；`GET /api/admin/hosts` 每主机附加 `version`。公开 stats.json 不含版本。

### 安装命令对话框（web/admin.html 模态框）
- 打开：节点列表每行的「安装」，或安装命令区的「安装对话框」按钮（选中的是分组时提示用上面的生成）。
- 系统选项卡：Linux / Windows / macOS / Docker。fork 只提供 Linux 客户端（x86_64/aarch64 musl），其余三页如实说明并给 GitHub Release 链接，不编造命令。
- Linux 页选项（全部映射到真实的 /i 参数）：上报协议 HTTP/gRPC、base、采集间隔 interval、月流起始日 vnstat-mr、vnstat、禁用三网延迟探测（ping=0）、禁用 TCP/UDP/进程统计（tupd=0）、禁用额外信息（extra=0）、调试模式；高级：类型/位置/仅指定网卡/排除网卡/三网 cm/ct/cu（留空用后台目标）。
- 生成：调 `GET /api/admin/install`（同接口），显示 install_sh（主）+ direct_cmd（备用）+ 复制按钮。
- 服务端：`install_cmd` 除 cm/ct/cu 外，新增透传 interval/vnstat/vnstat-mr/ping/tupd/extra/debug/cn/weight/type/loc/iface/exclude-iface/ip-source/ping-task 到 init_url；透传值去掉 `" ' \ ` $ ; & | < >`，防注入进渲染出的安装脚本。安装目录与服务名仍由 /i 脚本按服务端 workspace 固定（stat_client.service），不是每机可选项。

### 部署记录（2026-11-29 晚）
- 构建：服务端 release `82e5a860da2923bc72bf2055f23ea93855b387fa51057c9d1978dd5115eb1396`；客户端未动（版本字段是服务端取现成上报）。
- 部署与验证（2026-11-29 19:40）：服务端 release `82e5a860da2923bc72bf2055f23ea93855b387fa51057c9d1978dd5115eb1396`，备份 `/opt/ssr-trial/stat_server.bak-20261129-1940`；客户端未动。验证：hosts API 5 台版本全是 1.8.2、IP/v6 全对；`/api/admin/install?name=jpsbank&interval=5&vnstat=1&ping=0&tupd=0&iface=eth0&type=kvm&loc=jp` 的 init_url 含全部选项；5/5 在线；/admin 含 h-search/+ Add/安装对话框/installDlg 标记。预览截图（本地桩数据）：节点列表与安装对话框均正常渲染。
- 事故：提交 e729c2b 时 `git add -A` 把 `web/static/js/main.32884401.js.orig` 也带进去了；已用 `git rm --cached` 撤出、.gitignore 补了该文件、另在 `~/workspace/ssr-fork/main.32884401.js.orig` 留了备份（提交 3e283dd）。教训：`.orig` 只放本地，提交前先 `git status` 看一眼。

## 首页入口 + /node 三网丢包 + 手机最右侧延迟列（2026-11-29 晚）

用户 2026-11-29 19:41 选了「入口和丢包图都加上」，同时截图说手机上还是看不到最右侧的延迟。

### 入口（补丁 #9，tools/patch_homepage.py）
- 首页展开行（fw(e)，点开行后那块）末尾加「历史曲线 →」链接，跳 `/node?name=主机名`（节点详情页）。

### /node 三网丢包 + 三网实时（web/komari/node.html）
- 新增「三网丢包 (%)」曲线图：数据是 history 已在记的 `isp[].loss`（与延迟同源，每分钟一采），上限 100%。
- 新增「三网实时」表（对标 Komari 截图的每路 当前/丢包/波动）：当前 ms 与丢包取实时 stats（每 3 秒刷新），平均与波动（标准差）取当前时间范围内的历史曲线；无自定义任务时也显示（Komari 的实时表只列自定义任务，三网这里单独一表）。
- 时间档仍是 1 小时/6 小时/24 小时/3 天（history 只留 72 小时，31 天那档没有）。

### 手机最右侧延迟列（补丁 #8）
- 上游最右侧「联通 | 电信 | 移动」列用 `hidden … xl:table-cell`，只在 ≥1280px 显示——手机上横滑也出不来。补丁去掉 hidden 与 xl 限制，td/th 本身默认就是 table-cell，全宽度可见；手机横滑到最右就能看到丢包条。价格/到期列仍是 lg+（用户只说了延迟那列，不动）。

### 部署记录（2026-11-29 晚）
- 构建：服务端 release `871499315995a5247a9c53df821d17e47c4174bebf7b5ccb6614520f1e631738`（第二次部署；第一次 779ac05e… 的「历史曲线」链接文字因转义多了一层反斜杠，页面上显示成 `\u5386…` 原文，已修好重发）；?v=12 → ?v=13（bundle 有改动）。
- 部署与验证（2026-11-29 19:50）：备份 `/opt/ssr-trial/stat_server.bak-20261129-1950`；首页 ?v=13、入口链接、取消隐藏的列、延迟行、价格列都在；/node 含 c-isploss/ispPanel/renderIsp；5/5 在线。预览截图（本地真数据）：/node 三网实时表 + 丢包曲线、手机展开行「历史曲线 →」链接、手机横滑后最右侧丢包列。
- 坑：补丁脚本里写 `\u` 转义要数清层数——Python 源码里 2 个反斜杠 → JS 文件里 1 个 → 浏览器认作转义；写成 4 个会原样显示 `\uXXXX`（本次链接文字就中招了）。另：上游 .gitignore 末行无换行符，`printf >>` 会粘连（tls + 路径粘成 tlsweb/...），补行前先加换行；这次是第二次把 .orig 误提交，已撤出（dc879f5）。

## 暗色模式 + 英文显示（2026-11-29 晚）

用户要求：暗色模式（跟随系统自动切 + 手动切）、英文显示选项（手动选）。范围是首页（经典首页 + 自写 chrome）；/node 与 /admin 这次没动（/admin 是另一套自写页面，/node 是 donor 的 komari 页自带主题逻辑），以后要再做。

### 暗色模式（web/index.html）
- 顶栏新按钮「跟随系统/深色/浅色」三态循环：auto → dark → light → auto，存 localStorage `ssr-theme`，点后刷新生效。
- auto 时按 `matchMedia('(prefers-color-scheme: dark)')` 定；系统配色变了且处于 auto 时监听 change 自动重载跟上。
- 实现分两层：bundle 的深色走 Chakra 原生（脚本在 bundle 执行前把 `chakra-ui-color-mode` 写成生效后的 dark/light——defer 脚本在解析后执行，body 末的内联脚本先跑）；自写 chrome 的深色是 `html[data-theme="dark"]` 覆盖（卡片/顶栏/搜索/分组/图表卡深色底）。
- 原来强制浅色那行已去掉。登录对话框本来就是深色底，不用改。

### 英文显示（手动，顶栏 EN/中文按钮）
- 存 localStorage `ssr-lang`（zh/en，默认 zh），写进 `window.__ssrLang`，点后刷新生效。
- chrome 部分：登录按钮、登录对话框、主题按钮文案走 `window.__ssrT()` 字典（卡片/搜索/分组/总数本来就是英文，不动）。
- 表格部分：补丁 #10（tools/patch_homepage.py，30 处）：13 个表头、8 个展开行标签、页脚「最后更新」、延迟行、价格格（免费/长期/已过期/今天到期/剩 N 天）、入口链接，全部改成 `window.__ssrLang==="en"?"EN":"中文"` 条件式。锚点都取补丁 #6/#7/#8/#9 之后的样子，必须排在它们后面；表头锚点取整段 th（含 className），区分展开行同名标签。
- 坑：补丁文件里存的是 repr 形态（每处 `\u` 是 2 个反斜杠），改锚点时要按 repr 形态搜，不要按构造时的单层搜；三网列的 className 是补丁 #8 改后的 `w-44 pr-5 pl-3`，不是上游原版。

### 部署记录（2026-11-29 晚）
- 构建：服务端 release `5b9d03b4a769bb5ed82c1b754317eee2dd5af67d2ebd0ce81341b8244ddeb309`（第二次部署；第一次 b72eaf7c… 的英文 uptime 列还显示中文 "4 天"，补丁 #11 修好重发）；?v=13 → ?v=14（bundle 有改动）。
- 部署与验证（2026-11-29 22:20）：备份 `/opt/ssr-trial/stat_server.bak-20261129-2220`；首页 ?v=14、33 处语言条件、主题/语言按钮都在；5/5 在线。预览截图（本地真数据）：深色+英文桌面（表头/Uptime/4 days/337 days left 全英文）、深色+英文手机（展开行英文标签）、浅色+中文手机（默认未变）。
- 注意：价格格里的 "年付" 是后台填的数据原文（jpsbank 的 billing 字段），切英文也不翻译；要英文得去后台把 billing 改成 Annual。/node 与 /admin 这次没动。

## 后台改账号密码 + 安装命令二合一（2026-11-30 上午）

### 改账号密码（GET/PUT /api/admin/account，/admin 侧边栏「账号安全」）
- 前端：侧边栏新分区 sec-account，表单为账号（进页时从服务端读入）+ 当前密码（必填，验身份）+ 新密码（留空只改账号）+ 确认新密码；新密码至少 6 位。保存成功后清掉本地 token、跳回登录页。
- 后端：update_account 先拿当前密码对 live config 做 admin_auth，错了 401「当前密码不对」，不改任何东西；通过后 apply_config 写 admin_user/admin_pass（持久化 + 热加载），**同时把 jwt_secret 轮换成新 UUID**——新登录立即用新账号密码，之前发出的所有 token 当场失效，不用重启。
- 关键改动在 jwt.rs：原来 `KEYS` 是 Lazy 静态，只在第一次用时从配置读一次密钥——改配置里的 jwt_secret 轮换了也影响不到它。现改成每次用都从 live config 现算 `keys()`（from_secret 只是存字节，开销可忽略），轮换才真正生效。admin.rs 顶部注释已同步改掉（原来写着「admin 凭证不可改，改了要重启」）。
- 注意：RT_ADMIN_USER/RT_ADMIN_PASS/RT_JWT_SECRET 环境变量只在配置值为空时兜底；已保存的非空值优先，重启也不丢。

### 安装命令二合一（节点页「安装」直接弹窗，不再跳转）
- 节点列表每行的「安装」按钮原来调 openInstall：切到安装命令区 + 预选主机 + 生成——用户说不要跳转。现直接调 openInstallDialog(name)，原地弹出 Komari 式安装对话框。
- 侧边栏「安装命令」也不再切区，同样直接开对话框（无参时默认选中第一台）。
- 对话框吸纳了旧安装命令区的全部功能：标题行多了主机下拉框（d-host-sel，带别名，切了自动按该主机的 type/loc 预填并重新生成）；底部多了「新主机名 + 创建主机并生成命令」（d-new-name/createDlgHost，密码自动生成，建完自动选中新主机并生成）；另补了一行提示「新机器上只跑上面那条 install_sh」。
- 旧安装命令区（sec-install）整个删掉：genInstall/copyInstall/createAndGenInstall/openInstall、i-host/i-proto/i-base/i-cm/i-ct/i-cu、installOut、st-install、lastInstall 全部清理，loadAll 里填 i-host 的那行也删了。注意：旧区下拉框支持的分组安装（g:）随之没了入口——对话框是按主机来的（与 Komari 一致），/api/admin/install 的 ?gid= 参数还在，要用可走接口。
- 预览截图里的「生成失败：HTTP 404」只是本地预览服务器没有 /api/admin/install 接口，线上接口实测正常。

### 部署记录（2026-11-30 10:01）
- 构建：服务端 release `639dcc142117f1dc6720aa568797243298ccb75a7c36a4b8e4babcee324c8018`（一次部署同时含两项：账号密码 08d5f55 + 安装二合一 e6cc3f4；?v 未变，首页 bundle 没动）。
- 部署与验证（2026-11-30 10:01）：备份 `/opt/ssr-trial/stat_server.bak-20261130-1001`；5/5 在线。账号往返验证 10 项全过（脚本在 greensbank 本地读 .admin_pass，不打印密码）：原账号登录、GET 账号、错当前密码 401、改账号+密码成功、旧账号密码 401、新账号密码登录成功、旧 token 调接口 403、改回原账号密码、原账号重新登录、GET 账号回到 admin。安装验证：线上 /api/admin/install?name=jpsbank 返回 install_sh（bash -c "$(curl …" 形式）+ direct_cmd；/i 脚本里含 fork 发布地址；线上 /admin 含新标记、旧 sec-install/genInstall 已无。预览截图：安装对话框（jpsbank 已选、选项与新建主机行齐全）、账号安全区。

### 跟进修正（2026-11-30 10:17）
- 改账号保存后跳回首页：saveAccount 原来 `location.href = '/admin'`（登录卡片），用户说应该回主界面，改成 `location.href = '/'`，提示文案同步改成「正在回首页…」。部署 `8f758fce4094023d2c2571d62622b62771705973acba499b0e97c51c1466804e`（备份 `/opt/ssr-trial/stat_server.bak-20261130-1017`），线上 /admin 已含新跳转，5/5 在线。
- 安装对话框主机下拉框只显示一个名字：原来选项是 `name (alias)` 两个名，现只显示 alias（没填别名时显示 name）；下拉框的 value 仍是 name，生成的命令不受影响（客户端用 `-u name` 登录）。部署同上，线上已验，预览截图里下拉框显示「SG-arm01」。

## 首页折叠 + 分组高亮修复 + alias 可清空 + 站点标题（2026-11-30 11:05）

### 首页上半部分可折叠（index.html）
- 统计卡片区 + 网速图包进 `<div id="ssr-info">`；顶栏新增「收起/展开」按钮（#ssr-collapse-btn，跟随系统/EN 按钮后），状态存 localStorage `ssr-info-collapsed`（'1'=收起），applyCollapse() 在进页时恢复；搜索框、分组页签、总数行、节点表收起时仍可见。I18N 键 collapseHide/collapseShow（收起/展开，en: Hide/Show）。

### 分组页签高亮不同步（index.html）
- 原因：renderTabs() 在分组列表没变时直接 early-return，点页签只改了 window.__ssrGroup（节点过滤正确），`on` class 没从 All 移走。
- 修：renderTabs 跟踪 lastSel，列表或选中变化都重渲染。

### alias 清掉保存后首页不变（admin.rs + stats.rs + config.rs，三层）
- 原因有三层：(1) update_host 原来 `if !input.alias.is_empty() { h.alias = input.alias; }`——空 alias 直接忽略，旧值还在；(2) stats.rs 补齐原来 `if !info.alias.is_empty() { stat_t.alias = info.alias; }`——配置 alias 为空时沿用客户端上报的 alias（各客户端启动参数里 --alias 是装机时写死的）；(3) config.rs rebuild_maps() 会把空 alias 回填成 name——apply_config 必走 rebuild_maps 再落盘，所以即使改了 (1)，空 alias 也会被写回 name。
- 修：(1) update_host 改成 `h.alias = input.alias.clone();`（只有 password 为空才保留旧值）；(2) stats.rs 补齐改成后台 alias 为准：`stat_t.alias = if info.alias.is_empty() { name } else { info.alias }`；(3) rebuild_maps 删掉空 alias 回填 name 的三行（空 alias 就是“没别名”，显示层按 name 兜底）。
- 本地端到端验证（新 binary + 真客户端/伪造上报，/tmp/aliastest*）：config alias 优先于客户端上报；PUT alias "" 落盘为空；清掉后再上报客户端 alias，stats.json 显示 name 而不是客户端 alias；三项全过。另发现：HostStat JSON 上报的字段名是 proto 名（tcp/udp/process/thread，不是 tcp_count…），custom 是 String 不是对象；真客户端在本机沙箱里启动即 panic（status.rs:313 can't get addr info，沙箱 DNS 问题），所以 stats 侧用伪造上报测。
- 注意：用户 10:48 那次清 alias 是在旧代码下点的，等于没存，旧 alias 还在配置里。等用户说清的是哪台，再直接改 config.toml（alias = ""）+ restart。

### 站点标题后台可改（复用 site_name）
- 首页左上角原来是 `SERVER MONITORING` + 副标题 `ServerStatus-Rust`。副标题整个去掉；标题改成从后端取：GET /api/site 新增 `site_title`（site_name 为空时默认 "SERVER MONITORING"，填了就用填的；原 `site_name` 字段不动，/dash 兼容）；首页进页时 fetch /api/site 写 h1#ssr-site-title 并同步 document.title；<title> 静态值也改成 SERVER MONITORING。
- 后台：GET/PUT /api/admin/site（admin.rs get_site/update_site，JWT；保存即生效，首页刷新就变，不用重启），/admin 侧边栏新增「站点设置」分区（s-name 输入框，留空恢复默认）。
- 注意：页脚（bundle 渲染的上游链接，文字 "ServerStatus-Rust"）和顶栏 GitHub 链接的仓库地址（wdjiangdev/ServerStatus-Rust）里还有这个字样，这次没动；页面源码 meta keywords/description 里也有。用户要改再说。

### 侧边栏「安装命令」入口去掉（admin.html）
- 侧边栏里 `<button onclick="openInstallDialog()">安装命令</button>` 删掉；安装对话框仍可从节点列表每行的「安装」按钮打开。sec-install 分区早在安装二合一时已删。

### 部署记录（2026-11-30 11:05）
- 构建：服务端 release `43c7cbee953ec5b3319183a8bb0f1348a9a3010351d7f6dcce4e8dabf4928079`（commit 89ddcd1，含折叠+分组高亮+alias 三层+站点标题+去掉安装命令入口；?v 未变，bundle 没动）。
- 部署与验证（2026-11-30 11:05）：备份 `/opt/ssr-trial/stat_server.bak-20261130-1105`；/api/site site_title=SERVER MONITORING；5/5 在线，alias 仍为 5 台原值；线上 /admin 含 sec-site/saveSite、侧边栏已无「安装命令」按钮；线上首页含 ssr-collapse-btn/ssr-site-title、<title>SERVER MONITORING。
- 真浏览器实测（用户要求：每次改动完上真站验过再汇报）：云浏览器两个环境都连不上 jpsbank:8443（ERR_CONNECTION_REFUSED，站本身是通的，curl 200；此前 8080 也一样，云浏览器到这台主机的非标准端口一直不通）。改用本机真 Chrome + 本地转发代理（/tmp/fwdproxy.py，把 egress 代理认证接过去，Chrome --proxy-server 指它）+ puppeteer-core CDP 驱动，跑 live 站：标题 SERVER MONITORING、页头无 ServerStatus-Rust；点「收起」卡片+网速图消失、按钮变「展开」、页签仍在，再点恢复；点 Oracle 页签高亮移到 Oracle、只剩 4 台 Oracle 节点（JP-greensbank 隐藏），点 All 回到 5 台。全部通过。截图：~/workspace/your_files/ssr-live-home.png、ssr-live-oracle.png。

## 节点改名（2026-11-30 11:23）

### 改名支持（admin.html + admin.rs update_host）
- 用户问 name 能不能改：以前 update_host 直接拒（renaming not supported），表单提示也写着“改名不支持，删了重建”。现支持：点“编辑”把一行填进表单，改 name 字段保存就是改名。
- 前端：新增 `editingName`（正在改的那台旧名）；editHost 置它，clearHostForm 清它；saveHost 有 editingName 时 PUT 到旧名（body 里带新名），否则 POST 新建；提示文案改成改名说明 + 客户端同步提醒。
- 后端：update_host 校验新名（不能为空、不能含空格或 /、不能撞上另一台主机的名，错了 400），通过后 `h.name = new_name` 再走 apply_config（rebuild_maps 按新名重建 hosts_map，不用重启）。【2026-11-30 晚改：空格已放开，只禁 `/`；撞名仍禁——见「拖拽排序与名字空格」一节】
- 关键后果（已过期，见下一节 UUID 身份）：2026-11-30 晚改成 UUID 身份后，改名不再影响客户端——客户端用固定 uuid 登录，改名只改显示名，统计行也跟着搬过去，不留旧名的离线行。旧名历史曲线留在 history.json 里 72 小时过期（history 仍按 name 存，改名后新名下重新开始记）。
- 本地端到端验证（新 binary，/tmp/renametest）：改名成功、旧名消失新名出现、alias 保留；重名/空格/空名全 400；旧名上报 401、新名上报 200、stats.json 里是新名带原 alias。全过。
- 部署：构建 `00bf082f59df05f236792a208b97a55ffd383ebf429564f39cb0b2d2371c4ded`（commit 11dea47），备份 `/opt/ssr-trial/stat_server.bak-20261130-1123`；线上 /admin 含 editingName 与新提示、旧提示已无；5/5 在线，5 台名字未变（没动任何一台的真名）。真浏览器复查首页：标题 SERVER MONITORING、11 行、5 台全在。

## UUID 身份（2026-11-30 晚，Komari 式）

### 为什么改
- 用户问“不能同步吗？komari 里是怎么实现的”。实测了 Komari：clients 表主键是 uuid，另有一列 token（唯一），name 只是显示字段；客户端启动只带 `-e 地址 -t token`，根本不知道自己的名字；后台改名只改库里 name 一列，客户端无感。
- 我们之前是 name + password 当登录身份，客户端 `-u 名字`，改名等于换登录名，必须手动改客户端。改成 Komari 那种：每个主机一个固定 uuid，客户端 `-u uuid` 登录，name 只做显示。

### 实现（server only，客户端二进制不用动）
- config.rs：Host 加 `uuid`（serde default ""，老配置读进来为空）；Config 加 `uuid_map: uuid -> name`（skip 序列化，rebuild_maps 里建）；`auth()` 先按 name 查，查不到再按 uuid_map 翻成 name 验密码（双登录兼容，老客户端/老安装命令照旧）；新增 `resolve_display_name(id)`（uuid 翻显示名，name/分组/未知原样返回）；新增 `ensure_uuids()`（给没 uuid 的主机补一个，只生成不写文件）。
- rebuild_maps：建 uuid_map；from_str 不再另写一份地图逻辑（改调 rebuild_maps），顺手修了从 from_str 里把空 alias 又填回 name 的问题——之前 alias 清掉保存后，重启会从 from_str 这条路被写回 name（rebuild_maps 那份 11:05 已修，from_str 这份漏了）。
- main.rs 启动回填：加载后 `ensure_uuids()`，有补的就 rebuild_maps + save_to_file 写回（只做一次，文件模式才写；云模式 uuid 只活在进程里）。
- apply_config：ensure_uuids + rebuild_maps（后台表单新建/编辑的主机，uuid 保存时写回）。create_host：新建直接发 `Uuid::new_v4()`。update_host：不碰 uuid（HostInput 也没有 uuid 字段，改不掉）；改名后调新增的 `StatsMgr::rename_stat(old, new)` 把统计行搬过去（stat_map 的 key + entry.name + last_ip/last_ipv6/last_version 都改名），不留旧名离线行；月流量计数在改名时按新名重新打基线（last_network_in==0 时只快照不计差值，不会炸出一个虚高值；kr2arm02 有 500GB 上限，改它名会丢当月已用显示，注意）。
- http.rs report()：json_data 的 name 是 uuid 时翻成当前显示名再往下走（set_ip/统计/历史都按显示名）。grpc.rs report() 同样处理（先取 peer IP 再 into_inner 翻名）。
- admin.rs install_cmd：登录名改用 uuid（`uid={uuid}`、`-u "{uuid}"`，grpc 的 `-a "grpc://{uuid}:{pass}@..."` 也一样）；还没 uuid 的老主机（原始配置手加、未重启）回退到 name。init_client 不用动（它直接用传进来的 uid 参数）。admin.html 节点表单加只读 uuid 字段（编辑时显示，清空时清掉；hostForm 不读它，保存改不了 uuid）。
- 注意：history 仍按 name 存（history.json），改名后新名下重新开始记，旧名曲线 72 小时过期——和 Komari 按 uuid 存不一样，这次没改。
- 注意：原始配置编辑器手加的主机，文件里没 uuid，内存里也没有；下次重启时 main 回填才有 uuid，重启前装客户端会拿到 `-u name`（回退逻辑），双登录兼容所以装完也能用，重启后 uuid 固定下来、再装才发 uuid。

### 本地验证（新 binary，/tmp/uuid_test.py，全过）
- 启动回填：没 uuid 的测试配置，启动后文件里 5 台全有 uuid（v4 格式，各不相同）。
- 双登录：name 登录上报 200；uuid 登录上报 200，stats.json 里是显示名 h1 不是 uuid。
- 改名：h1 → h1new 后 uuid 登录仍 200，stats 只有 h1new（rename_stat 生效，无旧名离线行），旧名登录 401，uuid 没变。
- 安装命令：h1new 的 direct_cmd 是 `-u "<uuid>"`、init_url 是 `uid=<uuid>`，不再含 name 当登录名。
- 新建 h3：自动发 uuid（201）。alias 清空后重启：文件里 alias 仍是 ""（from_str 的回填已修）。
- 另：真客户端在本机沙箱里启动即 panic（status.rs:313 can't get addr info，沙箱 DNS 问题），所以 stats 侧用伪造 JSON 上报测（字段名是 proto 名 tcp/udp/process/thread，custom 是 String）。

### 部署记录（2026-11-30 晚，待填）
- 构建：服务端 release `24f6ff24a1a69a15aabf5ae01e6ba7fd3c44776f739b9b4c1cbe389f43c9d46f`（待提交）。

## 对标 Komari / Mochi：待办清单（2026-11-30 调研）

调研方式：通读本 fork（ADMIN.md + web/ + server/src/）盘点已有功能；GitHub komari-monitor/komari 源码 + 只读查 azjp03 的 komari.db 表结构；GitHub svnmoe/komari-web-mochi 源码。只调研，未动手。
勘误：fork 已有上下线告警（Event::NodeUp/NodeDown，Telegram/微信/邮件/webhook/日志 5 通道）和到期提醒（[expire_notify]，到期前 7/3/1/0 天+当天及过期后每天），缺的是告警的精细化，不是从零开始。
落点说明：经典首页是上游 React bundle，只能走 tools/patch_homepage.py 打补丁（目前 41 处，改完升 ?v），贵且脆；/dash、/node、web/admin.html 是自有代码，改动便宜。
注意：Komari 上游已归档（2026-09-16，后续社区 fork 续命），对标的是归档前最后状态（约 1.5.0）；Mochi 仓库也已归档（svnmoe/komari-web-mochi，最后提交 2026-07-22，v1.1.8）。只借鉴设计，不跟进上游。Mochi 没有“三网延迟行”概念（延迟只在卡内 Ping 面板），我们的三网延迟行是自有特色，保留。

### P0 —— 最值得做
1. 告警精细化（Komari）：每节点单独开关 + grace_period 宽限期（过滤短暂抖动）；负载阈值告警（CPU/内存/磁盘/网络 + 阈值 + 窗口内超标比例才触发）；流量超限告警（到上限 80% 起报，之后每 +5% 再报）。现只有全局 offline_threshold/notify_interval。改 config.rs（Host 加字段，notify 开关位可复用）+ stats.rs 定时检查 + notifier（复用 5 通道）+ admin.html 节点表单。工作量中（约 1–2 天）。
2. 到期自动续期（Komari）：在线节点到期后按 billing_cycle 自动顺延 expired_at（严重逾期时修正基准时间防大面积回溯续期）。现只有提醒，没有顺延。改到期检查处（与 expire_notify 同一分钟级循环），config 加总开关默认关。工作量小（半天）。注意：5 台里只有 jpsbank 是付费年付，其余免费/长期，必须默认关、逐节点可关。
3. /dash 卡片升级成 Mochi Modern 风格（Mochi）：顶部 4px 状态条（在线绿→玉渐变）；卡片背景按负载 tint（>70% 偏橙、>90% 偏红）；离线卡 3px 红实线边框 + 红渐变底 + 45° 红斜纹 + 红辉光；进度条四档配色（≤50% 绿、≤70% 蓝、≤90% 琥珀、>90% 红，渐变填充+辉光）；卡内 Ping 面板 18 根迷你竖条同时表达延迟量级和丢包（纯 CSS，无图表库）。只改 web/komari/* 自有代码，不动 bundle。工作量中（1 天左右）。

### P1 —— 值得做
4. 首页视图切换器：经典表格 ↔ 卡片（Mochi）：Mochi 有 Modern/Compact/Classic/Detailed/Task/Earth 六视图，桌面和移动端默认视图不同、各记各的选择。现经典表格首页和 /dash 卡片是两个独立入口（web_theme 服务端切换），首页内无切换器。改 web/index.html 加切换按钮（跳 /dash 或反之）+ localStorage 记忆偏好。先只做“表格 ↔ 卡片”两档，别学六档。工作量小–中（半天到 1 天）。
5. 离线节点沉底 + 搜索增强（Mochi）：Mochi 默认离线节点排后面（主题设置可选前面/原位置/后面）；搜索框 `/` 聚焦、Esc 清空，匹配名字/OS/架构/地区/价格/在线状态关键词，搜索时计数行实时变“找到 N 个”。现首页按配置顺序排，离线混在中间；搜索框已有但无快捷键、无在线状态关键词、无实时计数。搜索增强只改自有部分（便宜）；离线沉底要动 bundle 排序（patch_homepage.py，约 1 天）。
6. 通知渠道扩展：Bark / ServerChan / Webhook 模板（Komari）：Komari 通知渠道工厂模式可插拔（Telegram、Email、Webhook 支持 GET/POST、自定义头、Basic Auth、body 模板、JS 自定义发送器、Bark、ServerChan），消息模板支持 {{event}}/{{message}}/{{client}}/{{time}} 占位符。现已有 Telegram/微信/邮件/webhook/日志；缺 Bark、ServerChan、Webhook 自定义 body 模板。改 server/src/notifier/。每个渠道半天。先看用户用什么收通知再加，先加其中一个即可。
7. 历史保留延长 + 滚动聚合（Komari）：Komari 指标库自动 rollup，历史视图 10 分钟到 30 天或任意范围。现历史只留 72 小时（/node 只有 1 小时/6 小时/24 小时/3 天四档）。改 history.rs（保留时长 + 聚合采样）+ node.html 加档位。工作量中（history.json 体积要控制）。先延长到 7 天，不急着上 30 天。
8. 私有站点模式 + 全局 API Key（Komari）：Komari private_site=true 时访客必须登录才能看任何数据；另有全局 API Key（Authorization: Bearer 调管理接口）和 agent 自动发现密钥（新 agent 自助注册）。现首页和 stats.json 完全公开；后台只有 JWT，没有 API Key。改 config.rs（加两项）+ http.rs（公开接口加守卫）+ admin.html（开关）。工作量小（半天–1 天）。私有模式对公开站有意义；API Key 对以后写脚本/自动化有用。

### P2 —— 可做，不急
9. StatusBar 统计卡可单独开关 + 30 秒网速迷你折线图（Mochi）：Mochi 首页顶部 6 张小卡（时间、在线数+百分比条、地区数、资产总量、流量总量、网速迷你折线图），右上角齿轮可逐个开关，状态存 localStorage。现已有 5 张固定统计卡 + 网速图（90 点约 3 分钟），但不能逐个开关。改 web/index.html 自有部分。半天。
10. 强调色切换 + 入场动画（Mochi）：Mochi 导航栏约 27 种 Radix 强调色切换 + 亮/暗/跟随系统；卡片错峰入场（420ms 上浮淡入，每张递增 28ms，prefers-reduced-motion 时禁用）。现暗色模式已有（三态），但无强调色切换；无入场动画。改 web/index.html + /dash 的 CSS 变量。半天。
11. Detailed 表格列可点击排序（Mochi）：Mochi Detailed 表格全部列头可点击排序（名字/OS/状态/CPU/内存/磁盘/价格/上下行），行可展开看 Ping 图。现经典首页表格是上游 bundle，无排序。改 patch_homepage.py（贵）或只在 /dash 的表格视图里做（便宜）。建议别动 bundle，等以后重做首页再说。
12. 2FA（Komari）：Komari 支持 TOTP/HOTP 双因素认证，登录和敏感操作都要验证码。现只有账号密码 + JWT 轮换。改 jwt.rs + admin.rs + admin.html 登录框。工作量中（1–2 天，含二维码生成）。单管理员自用、面板不对外暴露时优先级低；以后要把后台放公网再做。
13. 流量定期报告：日/周/月推送（Komari）：按节点开启日/周/月流量报告推送。现无。改 notifier/ + 定时任务，复用现有通道。半天。用户偏好“只在失败时通知”，定期报告可能反而打扰，先问一句再做。

### P3 —— 有就好，没也行
14. 节点 tags + weight 排序 + GeoIP 地区自动识别（Komari）：Komari 有 tags 标签、weight 控制首页排序、region 地区（GeoIP 自动识别，可选 ipinfo/mmdb/ip-api/geojs 提供方）。现分组和手动 location 已有；labels 字段已有但首页只用于搜索；无 weight 排序、无 GeoIP。5 台节点用不上，节点多了再说；GeoIP 不建议（多一个外部依赖）。
15. 登录通知 + 会话列表管理（Komari）：Komari 新会话登录可触发通知；会话存库（user_agent、IP、登录方式、过期时间），后台可查看在线会话、登出即删记录。现无登录通知；JWT 有失效机制但无会话列表。单人使用，意义不大。

### 不建议借鉴
- 远程终端 / 远程命令执行 / 远程文件管理器 / 共享剪贴板（Komari）：用户 2026-11-29 已明确不要远程终端；要的是只读监控，不是运维通道。
- 远程切换 agent 版本（Komari）：未逐源码核实；我们客户端靠 GitHub Release + 安装脚本管理版本，已够用。
- GPU 监控（Komari）：5 台全是无 GPU 的小 VPS，零收益。
- 插件系统 / 主题市场 + 自定义 head 注入 / JSON-RPC 2.0 统一后端重构 / 多数据库支持 / OAuth-OIDC 单点登录（Komari）：过度工程；单管理员自用面板不需要；自定义 head 是 XSS 面。
- MCP 端点：第三方 fork（ADA33333）的功能，不是 Komari 原生，对标时别追错对象。
- Earth 地球视图（Mochi）：依赖 world-atlas 从 jsdelivr CDN 拉数据，离线环境空白；纯炫技。
- Task 任务视图（Mochi）：单文件 2203 行，含截图导出、快照等重功能，与监控主线无关。
- 访客审计日志 / CLI 管理命令（Komari）：单人自用，意义不大；配置 + 网页后台已覆盖。

### 最划算的三件套（如果只做三件）
1. P0 告警精细化（每节点开关 + 宽限期 + 流量/负载阈值）；2. P0 到期自动续期；3. P1 /dash Mochi 风格卡片升级。前两件是功能缺口，第三件是用户已表态喜欢的视觉，且三件都不碰上游 bundle，风险低。

## P0 三件套（2026-11-30，Biden 交接，待办清单落地）

来源：上方「对标 Komari/Mochi 待办清单」的 P0 三项。实现分工：Pi 起了个头
（config/notifier/payload 的字段与事件骨架）后三档全限流，按既定规矩由 Trump
直接补完 stats 核心逻辑、后台表单与 /dash 全部改动并验收。

### P0-1 告警精细化
- Host 新字段（serde default，老配置直接可读）：grace_period_secs（离线宽限期秒，默认 0）、
  alert_cpu/alert_mem/alert_disk（百分比阈值，0=关）、alert_window_secs（默认 300）、
  alert_ratio（默认 80）、traffic_alert（默认开，仍受 notify 总开关约束）。
- NodeDown 宽限：timer 里离线须超过 offline_threshold + grace 才报 NodeDown（宽限期内
  不报、不置 disabled）；NodeUp 的间隔判定同样 +grace，过滤短暂抖动。
- 负载告警：timer 每 10 秒采样在线主机（CPU/内存/磁盘百分比），样本保留窗口时长；
  样本数≥3 且时间跨度≥窗口 80% 时算超标占比，达到 alert_ratio 才发 LoadAlert，
  占比回落后自动重新布防（可再报）。文案由 timer 组装进 HostStat.alert_detail
  （只写在发给 notifier 的克隆上，不进 stat_map 存量条目）。
- 流量告警：每分钟查一次，月用量（口径同后台 limitCell：max/sum）≥80% 起报，
  阶梯 step=80+floor((pct-80)/5)*5，每跨一个新阶梯报一次 TrafficAlert，每月重置。
- Event 加 LoadAlert/TrafficAlert；tgbot/wechat/email 特判走 title+render_alert
  （同 Expire 模式），webhook scope 加 alert_msg，log 走自身 tpl（host 序列化含 alert_detail）。
- 后台节点表单加宽限期/三阈值/窗口/占比/流量告警/自动续期字段，节点表状态列加
  「精细告警」「不自动续期」标记。

### P0-2 到期自动续期
- 总开关：[expire_notify] auto_renew（默认关）。逐节点 Host.auto_renew（默认允许，
  分组 HostGroup 同名字段经 inst_host 透传），后台节点表单有勾选，总开关只在原始配置里改。
- billing_cycle()：识别 两年/三年/半年/年/季/月 与 year/annual/quarter/month，
  纯数字（可带 天/d）按天数；-1/一次性/once/空 → None 不续。
  next_expire()：从 expire 起逐周期顺延直到 > 今天（上限 240 次），严重逾期同样
  逐周期补齐、不跳变基准。
- timer 每分钟查（不受 expire_notify.enabled 与 hour 门槛限制）：节点未禁用、
  auto_renew 开、expire_days<=0、billing 可解析、当前在线（latest 在 offline_threshold 内）
  才续；经 admin::renew_expire 走 apply_config 持久化+热加载；每机每天最多试一次
  （失败也不当日重试），info 日志记 old→new。
- 注意：试跑 5 台只有 jpsbank 是付费年付（$25/年付/2027-11-01），其余免费/长期；
  总开关保持关，部署不开启。

### P0-3 /dash Mochi Modern 风格（只改 web/komari/{index.html,komari.css,common.js}）
- 顶部状态条：卡片内顶部 4px 条（.statusbar 绝对定位），在线绿→玉渐变
  linear-gradient(90deg,#22c55e,#14b8a6)，离线红渐变。
- 负载 tint：card 按 max(cpu,内存%,硬盘%) 加 tint-warn（>70 橙）/tint-bad（>90 红）背景叠加。
- 离线卡：去掉旧 opacity .55，改 3px 红实线边框 + 45° 红斜纹 + 红渐变底 + 红辉光 box-shadow。
- 进度条四档：K.lvl 改 <=50 绿、<=70 蓝、<=90 琥珀、>90 红；CSS 四档均为渐变填充+同色辉光。
- 卡内 Ping 面板：客户端内存维护每主机每任务最近 18 个采样（load 每 2 秒 push，在线才采），
  每任务一行 18 根迷你竖条：高度=延迟/300ms（超时满格红），颜色按丢包/延迟分档
  （loss>=20 或超时红、lat>200 或 loss>=5 琥珀、其余绿），title 带 lat/loss。
  任务来源：三网（show_latency 关时不列）+ ping_results。原 .foot 的 ping 徽章保留。

### 部署记录（2026-11-30）
- 提交 d306b12（admin-panel，已 push，gh 核验远端一致）。
- 构建：沙箱本地 musl 静态构建（Bootlin x86-64 musl 工具链 + rustup stable，
  static-pie，17MB），cargo check 与 release 构建均过（仅存量 manifest 警告）。
- 本地端到端（临时文件模式 config + 伪造 JSON POST /report + log notifier）四项全过：
  ①宽限期：grace=90 的主机离线后 NodeDown 在 +122~132s 才报（≥30+90），且只报一次；
  ②负载告警：窗口 30s、CPU 99%>阈值 50%，约 40s 触发 LoadAlert，文案含占比；
  ③流量告警：上限 100MiB，用量 89% 报 step 85、升到 96% 再报 step 95；
  ④自动续期：在线且已过期的年付主机 expire 2026-11-29→2027-11-29 并落盘，
  离线主机不续；总开关关时不续（生产即此状态）。
  注：负载窗口须 ≥30s 才凑满采样（采样间隔 10s、需 ≥3 样本且跨度 ≥窗口 80%），
  alert_window_secs 设 10 不会触发，属预期行为。
- 部署：scp 到 greensbank /opt/ssr-trial，旧二进制备份 stat_server.bak-20261130-1407，
  systemctl restart ssr-server。验收：5/5 在线（JP-greensbank、kr2arm02、us2amd、
  sgparm01、kr1arm02）、/dash 含 statusbar/pingPanel 代码、/komari/komari.css 含
  pingbars 新样式、common.js 四档 lvl 生效、/admin 表单含宽限期/阈值/流量告警/
  自动续期字段、HTTPS 8443 与 HTTP 8080 均通、日志无 panic/error。
- 生产 config.toml 未写 auto_renew（总开关保持默认关），jpsbank 的 2027-11-01
  到期不会被自动续，需要时在原始配置 [expire_notify] 里加 auto_renew = true。

## 面板化批次（2026-11-30 下午，用户在群里定）
- 14:17 批次：计费周期改下拉选择（日付=「1天」/月付/年付，老值如 半年/季付 由
  setBilling 临时补「原值」选项不丢值）；节点表 uuid 放第一列、name 第二列
  （表单同步 uuid 第一、name 第二）；name 标签的「（唯一）」拿掉；
  name/alias 二选一留 name：alias 输入框下线，HostInput.alias 改 Option、
  不传=保留旧值（存量 alias 继续在首页优先显示），新建默认 alias=name。
- 首页入口：经典首页顶栏加「卡片面板」按钮跳 /dash（中英 i18n 跟随语言切换）；
  /dash 本就有「经典视图」回链，双向可达。站点设置里另可切换首页主题
  （default/komari），根路径 / 跟随主题。
- 到期总开关交互化（用户 14:53）：「告警」页新增「到期提醒与自动续期」块，
  GET/PUT /api/admin/expire-notify（enabled/auto_renew/days/overdue_days/hour/tpl），
  走 apply_config 落盘热加载，不再去原始配置里改。
- 全站面板化（用户 14:57「全站按这个改」）：告警页补齐企业微信/邮件/日志/
  webhook 总开关基础字段（模板 tpl 与 webhook 接收器脚本保留原值、不进面板）；
  探测页加 ping_tasks 逐行编辑（GET/PUT /api/admin/ping-tasks）；站点页加
  首页主题与历史记录（开关/采样间隔/保留小时，走 /api/admin/site 扩展）。
  原始配置改名「原始配置（高级）」，定位为兜底（tpl、接收器脚本、监听地址）。
- 部署记录：提交 0e489f5（admin-panel，gh 核验）；musl 构建后部署 greensbank
  （备份 stat_server.bak-20261130-1517），本地端到端先验：expire-notify
  GET/PUT 落盘、notify 多通道字段、site 主题/历史、ping-tasks 写入后公开
  接口可见、无 alias 更新主机保留旧 alias、/classic 含卡片面板按钮。
  真站验收：5/5 在线；/api/admin/expire-notify 返回 auto_renew=false
  （生产总开关保持关）；notify/site/ping-tasks 新接口均通；/admin 含
  到期总开关等新表单；/classic 含「卡片面板」入口；日志无 panic。

## 追加两件（2026-11-30 15:00/15:02，用户群里提）
- 后台机器排序：节点表表头可点排序——名字/分组/位置/类型/月上限（按已用
  占比）/账单（按到期日），再点反序，表头带 ▲▼，选择存 localStorage 保持。
- 首页进后台闪登录框：根因是 /admin 页初始 HTML 里登录卡默认可见、面板
  display:none，要等 body 末尾脚本读到 sessionStorage token 才切换，解析
  期间先把登录框画出来就成了「临时跳转的界面」。修法：<head> 内联脚本在
  首帧前给 <html> 打 authed 类，CSS 据此直接显示面板、隐藏登录框；token
  失效时 loadAll 失败走既有 logout 回登录页。不是多了一道校验，纯渲染时序。
- 部署记录（追加两件）：提交 5e78c84（admin-panel，gh 核验）；musl 构建
  部署 greensbank（备份 stat_server.bak-20261130-1520）。排序逻辑 node
  样本单测通过（到期升/降序、无到期最后、流量占比、名称/位置）；真站
  /admin 已含 authed 防闪 CSS 与可排序表头，5/5 在线。

## 首页统一批次（2026-11-30 15:19 用户四问 + 两个追加问题）
- #1 卡片并入原页面：首页只剩一个页面，上半部分 chrome 不变，下方节点区
  条状/卡片可切换（分组行右侧「视图」分段钮，选择存 localStorage ssr-view，
  URL ?view= 可直达）。服务端 home() 不再按 web_theme 选页面，web_theme 改作
  默认视图经 /api/site 下发；/dash 302 到 /classic?view=cards；后台「站点
  设置」改名「首页默认视图」。卡片渲染自 komari/index.html 移植进首页脚本，
  过滤口径与条状一致（__ssrGroup/__ssrSearch）。
- #2 语言统一：首页上半部分原先只有按钮有 i18n，卡片标签（Current Time 等）、
  网速图、搜索 placeholder、Group、All、总数行全是写死英文——已全部纳入
  I18N（zh/en），时钟格式随语言；卡片文案（内存/硬盘/本月/负载/到期/超时等）
  同样双语。/node 页 common.js 主题口径与首页对齐（auto 跟随系统）。
- #3 暗色：实测首页暗色本身是通的（无头 Chrome 点主题钮→整页含表格变暗，
  有截图）——但入口是三段循环小字钮、不显眼，且与卡片页 🌓 口径不一。已给
  主题钮加 🌓 前缀，卡片视图跟随同一 html[data-theme] 暗色，口径统一。
- #4 配色协调：卡片与 chrome 统一色板——底 #f8fafc、卡 #fff、边 #e5e7eb、
  圆角 10px、强调 #4f46e5；暗色底 #0f172a、卡 #1e293b、边 #334155。
  komari.css（/node 页）同步 retoken + 圆角 12→10px。
- 公开备注/自由标签不显示：数据一直在 stats.json 里，是经典首页名字格
  2026-11-29 按当时口径去掉渲染（补丁 #3/#4 删除）；用户 11-30 明确要显示，
  补丁 #12 加回：别名下方小字显示 public_remark + labels 中不带 = 的自由段
  （如 500 Mbps）；卡片 foot 同步加自由标签 tag。bundle 缓存戳 ?v=14→15。
- 到期模板文本框太挤：e-tpl rows 2→5 + line-height 1.5。
- 后台铺宽（用户同日截图反馈，对照 Komari 后台）：body max-width 1180→1760，
  IP 列 max-width 300px、标签列 180px 截断（title 看全文），1920 宽下节点表
  scrollWidth==容器宽、无横滚（无头 Chrome 实测）。

## 拖拽排序与名字空格（2026-11-30 晚，用户群里追加）
- 拖拽排序：POST /api/admin/hosts/reorder {uuids:[...]}，校验 uuid 集合与
  现有主机完全一致才重排 config hosts 数组并落盘；rebuild_maps 按位置算
  weight=10000-idx，首页按 weight 降序，所以拖后首页顺序随之变。前端
  tbody 行 draggable，dragover 按鼠标上下半区插行，松手后 POST 保存；
  仅在未表头排序、未分组筛选、未搜索时可拖（否则行顺序不是配置顺序），
  拖后清表头排序状态、顺序即配置顺序。
- 名字空格：update_host/create_host 去掉空白字符禁令，只禁 `/`（name 进
  URL 路径 /api/admin/hosts/:name 与 /node?name=，斜杠会破路由）。撞名仍
  400——核实过：uuid 只是登录身份，运行时统计 stat_map/hosts_map 与历史
  曲线 history.json 都按 name 索引（config.rs uuid_map 只做登录翻名），
  两台同名会把统计与历史合并成一行；要真支持重名须把统计层全改按 uuid
  索引（大改），本次不做，口径在报错与表单提示里写明。

## 首页铺宽 + 备注/标签移价格列（2026-11-30 晚，用户看 Komari 截图）
- 铺宽：.ssr-wrap 80rem→110rem；React 表格容器（container + max-w-7xl 双上限）
  在 index.html 里用 #root 作用域覆盖到 110rem，并给 #root table 加
  width:100%（原表按内容宽只有约 1630px）。1920 视口实测表宽 1760 与
  chrome 对齐。卡片视图 wrap 同步变宽。
- 公开备注 + 自由标签：撤补丁 #12（名字格注入），并入 PE_CELL_DEF 的
  peCell：价格/到期下方加备注小字 + 自由标签粉色 chip（#fce7f3/#be185d，
  对标 Komari 价格列的 tag）。坑：IIFE 里 `t.length && ...` 在无标签时
  会渲染出 "0"，须写三元 `t.length ? ... : null`。
- bundle 缓存戳升 ?v=16；补丁数 42→41。

## 备注单列 + 流量三列收窄（2026-11-30 晚，用户看真站截图）
- 备注单起一列：新增 rmCell（价格列右侧「备注」列，lg+ 可见），公开备注
  小字 + 自由标签粉 chip；peCell 恢复为价格+到期两行。位置沿革：名字格
  →价格格→独立列，以本节为准。
- 流量三列收窄：uw 整段替换为上下行版（↓in / ↑out 两行，原横排
  inline-grid "in | out"）；uwCap 的上限行拆成「已用/上限」「百分比」
  两行。三列宽约减半，整表 min-content 宽降下来，顺带治好 110rem 铺宽
  后左侧轻微溢出（表 min 宽超容器时居中溢出、左边缘被切）。
- bundle 缓存戳升 ?v=17；补丁数 43。

## 流量三列恢复横排 + 左侧留白加大（2026-11-30 晚，用户令，提交 5951a1c）
- uw 上下行版被用户否掉：撤 UW_ORIG→UW_STACKED 补丁，uw 恢复上游横排
  「in | out」；uwCap 上限行恢复单行「已用/上限 · 百分比」。备注独立列
  （rmCell）保留不动。补丁数 43→42。
- 左侧留白：.ssr-wrap 左 padding 16→44px；#root .container 加
  padding-left:44px（box-sizing:border-box）；表格首列 th/td 再加
  padding-left:14px；≤640px 时回 16px 不挤手机。1920 实测：无横滚，
  表 x=124（原 80），节点名与延迟行完整不贴边。
- bundle 缓存戳升 ?v=18；部署 md5 1c5667a4…，机上验 ?v=18、stats 5/5。
- e2e report.py 字段名教训：上报 JSON 用 tcp/udp/process/thread（不是
  *_count），错了服务端回 200 但日志报 missing field、数据不落。

## 左侧留白回调（2026-11-30 晚，用户看真站截图，提交 f2b2649）
- 44px 左距让左右留白不对称（左 ≈55、右 ≈30），用户令左侧调小：
  .ssr-wrap 与 #root .container 的 padding-left 44→20px（右侧 16px）。
  1920 实测标题左距 100、右距 96，近对称；表 x=100、右距 80，无横滚。
  表格首列 14px 内边距保留（只影响名字在格内的位置，不影响页面留白）。
