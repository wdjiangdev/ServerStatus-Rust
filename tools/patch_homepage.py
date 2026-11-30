#!/usr/bin/env python3
"""给上游预编译首页 main.*.js 打补丁：分组页签过滤 + 月流量上限 + 三网延迟 + 价格/到期列。

用法：python3 tools/patch_homepage.py
- 对 web/static/js/main.*.js 做精确字符串替换，每处要求恰好出现 1 次，
  否则报错退出（上游 bundle 升级后锚点变了就不要静默打错补丁）。
- 打补丁前备份原文件为 main.*.js.orig（已存在则不覆盖）。
- 补丁内容见 ADMIN.md「Komari 三项对照实现」。
"""
import glob
import sys

JS = glob.glob("web/static/js/main.*.js")
assert len(JS) == 1, f"expected exactly one main.*.js, got {JS}"
path = JS[0]

with open(path, encoding="utf-8") as f:
    s = f.read()

UW_CAP_DEF = (
    'function uwCap(e,t,n){var u="sum"===e.traffic_limit_type?t+n:Math.max(t,n),'
    'p=e.traffic_limit>0?Math.round(100*u/e.traffic_limit):0;'
    'return (0,Be.jsxs)(Be.Fragment,{children:[uw(e,t,n),'
    # [2026-11-30 晚] 上限行也拆两行（已用/上限、百分比各一行），跟 uw 的
    # 上下行数值一起收窄月流量列（原来整列被这一行 95px+ 撑宽）。
    'e.traffic_limit>0&&(e.online4||e.online6)&&(0,Be.jsxs)("div",{style:{fontSize:"11px",'
    'color:p>=100?"#f87171":"#9ca3af",textAlign:"center",lineHeight:"1.4"},'
    'children:[(0,Be.jsx)("div",{children:Kb(u,1,e.si?1:0)+"/"+Kb(e.traffic_limit,1,e.si?1:0)}),'
    '(0,Be.jsx)("div",{children:p+"%"})]})]})}'
)

# [2026-11-30 晚] uw 改上下行：月流量/网络/总流量三列原来是「in | out」横排
# （inline-grid），整表被这三列撑宽、左侧还溢出。改成 ↓in / ↑out 上下两行，
# 每列宽约减半。dw（展开行用的 "/" 形式）不动。
UW_ORIG = (
    'function uw(e,t,n){return t<0&&(t=0),n<0&&(n=0),e.online4||e.online6?'
    '(0,Be.jsxs)("div",{className:"inline-grid grid-cols-11 items-center space-x-1",'
    'children:[(0,Be.jsx)("div",{className:"col-span-5 min-w-min text-right",'
    'children:Kb(t,1,e.si?1:0)}),(0,Be.jsx)("div",{children:"|"}),'
    '(0,Be.jsx)("div",{className:"col-span-5 min-w-min text-left",'
    'children:Kb(n,1,e.si?1:0)})]}):(0,Be.jsx)("div",{children:"-"})}'
)
UW_STACKED = (
    'function uw(e,t,n){return t<0&&(t=0),n<0&&(n=0),e.online4||e.online6?'
    '(0,Be.jsxs)("div",{style:{display:"flex",flexDirection:"column",lineHeight:"1.4"},'
    'children:[(0,Be.jsx)("div",{children:"\\u2193"+Kb(t,1,e.si?1:0)}),'
    '(0,Be.jsx)("div",{children:"\\u2191"+Kb(n,1,e.si?1:0)})]}):'
    '(0,Be.jsx)("div",{children:"-"})}'
)

# 注意：公开备注 + 自由标签（labels 里不带 = 的段，如“500 Mbps”）的显示位置：
# 2026-11-29 曾从名字格去掉；2026-11-30 先加回名字格（原补丁 #12）、又移到
# 价格格（peCell）；同日晚用户看真站截图定案：单起一列「备注」（RM_CELL_DEF
# 的 rmCell，价格列右边），备注小字 + 标签粉色 chip。名字格、价格格都不放。
LATENCY_LINE = (
    '(e.online4||e.online6)&&e.show_latency!==false&&(0,Be.jsx)("div",{style:{fontSize:"11px",color:"#6b7280"},'
    'children:["\\u5ef6\\u8fdf \\u8054"+Math.round(e.time_10010)+" \\u7535"'
    '+Math.round(e.time_189)+" \\u79fb"+Math.round(e.time_10086)+"ms"]})'
)

# 7. 价格/到期列（对标 Komari Mochi 主题 detailed 视图的 Price 列）：
#    一列两行：第一行价格（price + "/" + billing，空=免费），第二行到期
#    （expire 日期 + 剩 N 天；无 expire=长期；已过期/今天到期/≤7 天红色，≤15 天橙色）。
#    Mochi 原版：价格 0 的格子是空的（只有 tags）；SSR 没有 tags，免费节点
#    显示“免费/长期”而不是留空。Mochi 的到期徽标只显示天数不显示日期；
#    SSR 第二行同时显示日期（用户明确要“到期日期”）。
#    注意：上游样式表里没有 .flex-col（Tailwind 按需生成，源里没用过就不生成），
#    布局必须用内联 style 写 flexDirection，className 写法会失效成横排。
PE_CELL_DEF = (
    'function peCell(e){var p=e.price?e.price+(e.billing?"/"+e.billing:""):"\\u514d\\u8d39",'
    'x,c="#9ca3af";'
    'if(null==e.expire_days)x="\\u957f\\u671f";'
    'else if(e.expire_days<0){x="\\u5df2\\u8fc7\\u671f"+-e.expire_days+"\\u5929";c="#f87171"}'
    'else if(0===e.expire_days){x="\\u4eca\\u5929\\u5230\\u671f";c="#f87171"}'
    'else{x=(e.expire?e.expire+" \\u00b7 ":"")+"\\u5269"+e.expire_days+"\\u5929";'
    'if(e.expire_days<=7)c="#f87171";else if(e.expire_days<=15)c="#fb923c"}'
    'return (0,Be.jsxs)("div",{style:{display:"flex",flexDirection:"column"},children:['
    '(0,Be.jsx)("div",{style:{whiteSpace:"nowrap"},children:p}),'
    '(0,Be.jsx)("div",{style:{fontSize:"11px",color:c,whiteSpace:"nowrap"},children:x})]})}'
)

# [2026-11-30 晚] 独立「备注」列（用户看真站截图后定的）：公开备注 + 自由标签
# 不再塞进价格格，单起一列放价格列右边。备注小字一行、标签粉色 chip 一行，
# 两样都没有显示 "-"。曾放过名字格（原 #12）和价格格（上一版 peCell），均撤。
RM_CELL_DEF = (
    'function rmCell(e){var t=(e.labels||"").split(";").map(function(s){return s.trim()})'
    '.filter(function(s){return s&&s.indexOf("=")<0});'
    'if(!e.public_remark&&!t.length)return (0,Be.jsx)("div",{children:"-"});'
    'return (0,Be.jsxs)("div",{style:{display:"flex",flexDirection:"column",'
    'alignItems:"center",gap:"2px"},children:['
    'e.public_remark?(0,Be.jsx)("div",{style:{fontSize:"11px",color:"#6b7280",'
    'whiteSpace:"nowrap"},children:e.public_remark}):null,'
    't.length?(0,Be.jsx)("span",{style:{background:"#fce7f3",color:"#be185d",'
    'borderRadius:"999px",padding:"0 6px",fontSize:"11px",whiteSpace:"nowrap"},'
    'children:t.join(" \\u00b7 ")}):null]})}'
)

# 表头锚点：硬盘 th + 最右侧三网 th（\u 转义是文件里的字面形态）
HDD_TH_XL_TH = (
    '(0,Be.jsx)("th",{children:"\\u786c\\u76d8"}),'
    '(0,Be.jsx)("th",{className:"hidden w-44 pr-5 pl-3 xl:table-cell",'
    'children:"\\u8054\\u901a | \\u7535\\u4fe1 | \\u79fb\\u52a8"})'
)
HDD_TH_XL_TH_NEW = (
    '(0,Be.jsx)("th",{children:"\\u786c\\u76d8"}),'
    '(0,Be.jsx)("th",{className:"hidden w-44 lg:table-cell",children:"\\u4ef7\\u683c/\\u5230\\u671f"}),'
    '(0,Be.jsx)("th",{className:"hidden lg:table-cell",children:"\\u5907\\u6ce8"}),'
    '(0,Be.jsx)("th",{className:"hidden w-44 pr-5 pl-3 xl:table-cell",'
    'children:"\\u8054\\u901a | \\u7535\\u4fe1 | \\u79fb\\u52a8"})'
)

# 行锚点：硬盘 td + 最右侧三网 td
HDD_TD_XL_TD = (
    '(0,Be.jsx)("td",{className:"w-24 pl-2 pr-px lg:pr-0",children:qb(e,"hdd")}),'
    '(0,Be.jsx)("td",{className:"hidden w-44 pr-2 pl-2 xl:table-cell",children:Yb(e)})'
)
HDD_TD_XL_TD_NEW = (
    '(0,Be.jsx)("td",{className:"w-24 pl-2 pr-px lg:pr-0",children:qb(e,"hdd")}),'
    '(0,Be.jsx)("td",{className:"hidden w-44 lg:table-cell",children:peCell(e)}),'
    '(0,Be.jsx)("td",{className:"hidden lg:table-cell",children:rmCell(e)}),'
    '(0,Be.jsx)("td",{className:"hidden w-44 pr-2 pl-2 xl:table-cell",children:Yb(e)})'
)

PATCHES = [
    # 1. 在 uw 定义前插入 uwCap（月流量格：追加 已用/上限 · 百分比）
    ("function uw(e,t,n){", UW_CAP_DEF + "function uw(e,t,n){"),
    # 2. 月流量调用点改走 uwCap（实时流量、总流量两个 uw 调用点不动）
    (
        "uw(e,e.network_in-e.last_network_in,e.network_out-e.last_network_out)",
        "uwCap(e,e.network_in-e.last_network_in,e.network_out-e.last_network_out)",
    ),
    # 3./4. 已删除（2026-11-29）：原来在这里往桌面名字格和手机展开行里追加公开备注，
    # 用户澄清从没让加节点的公开备注，节点按一个名字显示；名字格现在只有别名 + 延迟行
    # （延迟行由补丁 #6 加）。分组 pill 也是在这里去的（同上一次修改）。
    # 5. 分组页签过滤 + 搜索过滤：按 window.__ssrGroup（空=全部）筛 servers，
    # 再按 window.__ssrSearch（空=不过滤）在名字/别名/位置/分组/类型/labels 里做子串匹配
    (
        "t.servers.map((",
        "t.servers.filter((function(e){return(!window.__ssrGroup||e.group===window.__ssrGroup)&&(!window.__ssrSearch||(e.name+e.alias+e.location+e.group+e.type+(e.labels||'')).toLowerCase().indexOf(window.__ssrSearch.toLowerCase())>=0)})).map((",
    ),
    # 6. 桌面/手机名字格：追加三网延迟行（原版只在点开展开行后才显示延迟；
    # 在线才显示，离线不显示 stale 值）。锚点是原版名字格整段，直接改成 jsxs
    # [别名， 延迟行]——名字格现在只有这两行，公开备注已去掉（见上）。
    (
        '(0,Be.jsx)("td",{className:"w-20 min-w-min",children:(0,Be.jsx)("div",'
        '{className:"mx-auto max-w-xs truncate pr-1",children:e.alias})})',
        '(0,Be.jsxs)("td",{className:"w-20 min-w-min",children:[(0,Be.jsx)("div",'
        '{className:"mx-auto max-w-xs truncate pr-1",children:e.alias}),'
        + LATENCY_LINE + "]})",
    ),
    # 7. 价格/到期列（对标 Mochi detailed 的 Price 列）：先插 peCell 定义，
    # 再在表头和行里各插一列（硬盘列之后，三网列之前；桌面 lg+ 可见）
    ("function uw(e,t,n){", PE_CELL_DEF + RM_CELL_DEF + "function uw(e,t,n){"),
    # 7b. uw 上下行（收窄流量三列）：整段替换原 uw 定义。必须排在 #1/#7
    # 之后（它们往 uw 前插了定义，但锚点 "function uw(e,t,n){" 仍在；
    # 本锚点是 uw 的完整原文，UW_CAP_DEF/PE_CELL_DEF 里都不含它）。
    (UW_ORIG, UW_STACKED),
    (HDD_TH_XL_TH, HDD_TH_XL_TH_NEW),
    (HDD_TD_XL_TD, HDD_TD_XL_TD_NEW),
    # 8. 手机最右侧延迟列：上游用 hidden … xl:table-cell 只在 ≥1280px 显示，
    # 用户手机上看不到（2026-11-29 19:41 截图反馈）。去掉 hidden 与 xl 限制，
    # td/th 本身默认就是 table-cell，全宽度可见，手机横滑到最右就能看到丢包条。
    # 注意：补丁 #7 刚把这两处重插了一遍，所以锚点是补丁 #7 之后的样子，必须排在 #7 后面。
    ("hidden w-44 pr-5 pl-3 xl:table-cell", "w-44 pr-5 pl-3"),
    ("hidden w-44 pr-2 pl-2 xl:table-cell", "w-44 pr-2 pl-2"),
    # 9. 首页展开行末尾加「历史曲线 →」入口，跳 /node?name=主机名（节点详情页，
    # 有三网延迟/丢包历史曲线）。锚点是展开行 fw(e) 里 ndd 那段的结尾。
    (
        't.has("ndd")&&(0,Be.jsxs)(Be.Fragment,{children:[(0,Be.jsx)("div",{children:(0,Be.jsx)(Zb,{className:"h-5 w-5 "})}),(0,Be.jsx)("div",{children:t.get("ndd")})]})]})}',
        't.has("ndd")&&(0,Be.jsxs)(Be.Fragment,{children:[(0,Be.jsx)("div",{children:(0,Be.jsx)(Zb,{className:"h-5 w-5 "})}),(0,Be.jsx)("div",{children:t.get("ndd")})]}),(0,Be.jsx)("a",{href:"/node?name="+encodeURIComponent(e.name),style:{fontSize:"12px",color:"#2563eb"},children:"\\u5386\\u53f2\\u66f2\\u7ebf \\u2192"})]})}',
    ),
    # 10. 英文模式：首页表格的中文全部改成按 window.__ssrLang==="en" 切的
    # 条件表达式（默认中文；index.html 里按 localStorage ssr-lang 设这个变量，
    # 切语言后刷新页面生效）。覆盖：13 个表头、8 个展开行标签、页脚、延迟行、
    # 价格格、入口链接。锚点都取补丁 #6/#7/#9 之后的样子，必须排在它们后面。
    ('(0,Be.jsx)("th",{children:"\\u8282\\u70b9"})',
     '(0,Be.jsx)("th",{children:window.__ssrLang==="en"?"Node":"\\u8282\\u70b9"})'),
    ('(0,Be.jsx)("th",{className:"hidden lg:table-cell",children:"\\u534f\\u8bae"})',
     '(0,Be.jsx)("th",{className:"hidden lg:table-cell",children:window.__ssrLang==="en"?"Protocol":"\\u534f\\u8bae"})'),
    ('(0,Be.jsx)("th",{className:"hidden w-20 lg:table-cell",children:"\\u5728\\u7ebf"})',
     '(0,Be.jsx)("th",{className:"hidden w-20 lg:table-cell",children:window.__ssrLang==="en"?"Uptime":"\\u5728\\u7ebf"})'),
    ('(0,Be.jsx)("th",{className:"w-11 min-w-min",children:"\\u4f4d\\u7f6e"})',
     '(0,Be.jsx)("th",{className:"w-11 min-w-min",children:window.__ssrLang==="en"?"Location":"\\u4f4d\\u7f6e"})'),
    ('(0,Be.jsx)("th",{className:"hidden w-20 lg:table-cell",children:"\\u7c7b\\u578b"})',
     '(0,Be.jsx)("th",{className:"hidden w-20 lg:table-cell",children:window.__ssrLang==="en"?"Type":"\\u7c7b\\u578b"})'),
    ('(0,Be.jsx)("th",{className:"w-20",children:"\\u8d1f\\u8f7d"})',
     '(0,Be.jsx)("th",{className:"w-20",children:window.__ssrLang==="en"?"Load":"\\u8d1f\\u8f7d"})'),
    ('(0,Be.jsx)("th",{className:"hidden md:table-cell lg:table-cell",children:"\\u6708\\u6d41\\u91cf \\u2193|\\u2191"})',
     '(0,Be.jsx)("th",{className:"hidden md:table-cell lg:table-cell",children:window.__ssrLang==="en"?"Monthly \\u2193|\\u2191":"\\u6708\\u6d41\\u91cf \\u2193|\\u2191"})'),
    ('(0,Be.jsx)("th",{children:"\\u7f51\\u7edc \\u2193|\\u2191"})',
     '(0,Be.jsx)("th",{children:window.__ssrLang==="en"?"Network \\u2193|\\u2191":"\\u7f51\\u7edc \\u2193|\\u2191"})'),
    ('(0,Be.jsx)("th",{className:"hidden md:table-cell lg:table-cell",children:"\\u603b\\u6d41\\u91cf \\u2193|\\u2191"})',
     '(0,Be.jsx)("th",{className:"hidden md:table-cell lg:table-cell",children:window.__ssrLang==="en"?"Total \\u2193|\\u2191":"\\u603b\\u6d41\\u91cf \\u2193|\\u2191"})'),
    ('(0,Be.jsx)("th",{children:"\\u5904\\u7406\\u5668"})',
     '(0,Be.jsx)("th",{children:window.__ssrLang==="en"?"CPU":"\\u5904\\u7406\\u5668"})'),
    ('(0,Be.jsx)("th",{children:"\\u5185\\u5b58"})',
     '(0,Be.jsx)("th",{children:window.__ssrLang==="en"?"Memory":"\\u5185\\u5b58"})'),
    ('(0,Be.jsx)("th",{children:"\\u786c\\u76d8"})',
     '(0,Be.jsx)("th",{children:window.__ssrLang==="en"?"Disk":"\\u786c\\u76d8"})'),
    ('(0,Be.jsx)("th",{className:"w-44 pr-5 pl-3",children:"\\u8054\\u901a | \\u7535\\u4fe1 | \\u79fb\\u52a8"})',
     '(0,Be.jsx)("th",{className:"w-44 pr-5 pl-3",children:window.__ssrLang==="en"?"Unicom | Telecom | Mobile":"\\u8054\\u901a | \\u7535\\u4fe1 | \\u79fb\\u52a8"})'),
    ('(0,Be.jsx)("th",{className:"hidden w-44 lg:table-cell",children:"\\u4ef7\\u683c/\\u5230\\u671f"})',
     '(0,Be.jsx)("th",{className:"hidden w-44 lg:table-cell",children:window.__ssrLang==="en"?"Price / Expiry":"\\u4ef7\\u683c/\\u5230\\u671f"})'),
    ('(0,Be.jsx)("th",{className:"hidden lg:table-cell",children:"\\u5907\\u6ce8"})',
     '(0,Be.jsx)("th",{className:"hidden lg:table-cell",children:window.__ssrLang==="en"?"Remark":"\\u5907\\u6ce8"})'),
    ('children:"\\u8d1f\\u8f7d:"',
     'children:window.__ssrLang==="en"?"Load:":"\\u8d1f\\u8f7d:"'),
    ('children:"\\u5185\\u5b58:"',
     'children:window.__ssrLang==="en"?"Memory:":"\\u5185\\u5b58:"'),
    ('children:"\\u4ea4\\u6362\\u5206\\u533a:"',
     'children:window.__ssrLang==="en"?"Swap:":"\\u4ea4\\u6362\\u5206\\u533a:"'),
    ('children:"\\u786c\\u76d8:"',
     'children:window.__ssrLang==="en"?"Disk:":"\\u786c\\u76d8:"'),
    ('children:"TCP/UDP/\\u8fdb/\\u7ebf:"',
     'children:window.__ssrLang==="en"?"TCP/UDP/Proc/Threads:":"TCP/UDP/\\u8fdb/\\u7ebf:"'),
    ('children:"\\u65f6\\u5ef6(\\u8054/\\u7535/\\u79fb):"',
     'children:window.__ssrLang==="en"?"Latency (Unicom/Telecom/Mobile):":"\\u65f6\\u5ef6(\\u8054/\\u7535/\\u79fb):"'),
    ('children:"\\u4e22\\u5305(\\u8054/\\u7535/\\u79fb):"',
     'children:window.__ssrLang==="en"?"Loss (Unicom/Telecom/Mobile):":"\\u4e22\\u5305(\\u8054/\\u7535/\\u79fb):"'),
    ('children:"\\u6708\\u6d41\\u91cf/\\u603b\\u6d41\\u91cf:"',
     'children:window.__ssrLang==="en"?"Monthly/Total:":"\\u6708\\u6d41\\u91cf/\\u603b\\u6d41\\u91cf:"'),
    ('children:["\\u6700\\u540e\\u66f4\\u65b0\\uff1a",r]',
     'children:[window.__ssrLang==="en"?"Last updated: ":"\\u6700\\u540e\\u66f4\\u65b0\\uff1a",r]'),
    ('children:["\\u5ef6\\u8fdf \\u8054"+Math.round(e.time_10010)+" \\u7535"+Math.round(e.time_189)+" \\u79fb"+Math.round(e.time_10086)+"ms"]',
     'children:window.__ssrLang==="en"?["Latency U "+Math.round(e.time_10010)+" \\u00b7 T "+Math.round(e.time_189)+" \\u00b7 M "+Math.round(e.time_10086)+" ms"]:["\\u5ef6\\u8fdf \\u8054"+Math.round(e.time_10010)+" \\u7535"+Math.round(e.time_189)+" \\u79fb"+Math.round(e.time_10086)+"ms"]'),
    (':"\\u514d\\u8d39"',
     ':(window.__ssrLang==="en"?"Free":"\\u514d\\u8d39")'),
    ('x="\\u957f\\u671f"',
     'x=window.__ssrLang==="en"?"Long term":"\\u957f\\u671f"'),
    ('x="\\u5df2\\u8fc7\\u671f"+-e.expire_days+"\\u5929"',
     'x=(window.__ssrLang==="en"?"Expired ":"\\u5df2\\u8fc7\\u671f")+(-e.expire_days)+(window.__ssrLang==="en"?" days":"\\u5929")'),
    ('x="\\u4eca\\u5929\\u5230\\u671f"',
     'x=window.__ssrLang==="en"?"Due today":"\\u4eca\\u5929\\u5230\\u671f"'),
    ('x=(e.expire?e.expire+" \\u00b7 ":"")+"\\u5269"+e.expire_days+"\\u5929"',
     'x=(e.expire?e.expire+" \\u00b7 ":"")+(window.__ssrLang==="en"?"":"\\u5269")+e.expire_days+(window.__ssrLang==="en"?" days left":"\\u5929")'),
    ('children:"\\u5386\\u53f2\\u66f2\\u7ebf \\u2192"',
     'children:window.__ssrLang==="en"?"History \\u2192":"\\u5386\\u53f2\\u66f2\\u7ebf \\u2192"'),
    # 12. 【已撤 2026-11-30 晚】名字格的公开备注 + 自由标签行：用户看截图后改口径
    # ——不要放节点名里，移到价格列跟价格放一起（Komari 式）。实现已并入
    # PE_CELL_DEF（补丁 #7 的 peCell），这里不再往别名格注入。
    # 11. 英文下 uptime 的 "N 天" 换成 "N days"（服务端 stat_t.uptime_str：
    # 天数>0 是 "N 天"，否则是 "HH:MM:SS"，后者无中文不用动）。
    ('(0,Be.jsx)("td",{className:"hidden w-24 min-w-min lg:table-cell",children:e.online4||e.online6?e.uptime:(0,Be.jsx)(Ub,{})})',
     '(0,Be.jsx)("td",{className:"hidden w-24 min-w-min lg:table-cell",children:e.online4||e.online6?(window.__ssrLang==="en"?e.uptime.replace(/(\\d+) \\u5929/,"$1 days"):e.uptime):(0,Be.jsx)(Ub,{})})'),
]

for old, new in PATCHES:
    n = s.count(old)
    if n != 1:
        print(f"PATCH FAILED: anchor appears {n} times (expected 1): {old[:80]!r}")
        sys.exit(1)
    s = s.replace(old, new)

import os

orig = path + ".orig"
if not os.path.exists(orig):
    os.rename(path, orig)
    print(f"backed up original to {orig}")
with open(path, "w", encoding="utf-8") as f:
    f.write(s)
print(f"patched {path} ({len(PATCHES)} replacements)")
