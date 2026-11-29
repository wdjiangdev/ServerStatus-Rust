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
    'e.traffic_limit>0&&(e.online4||e.online6)&&(0,Be.jsx)("div",{style:{fontSize:"11px",'
    'color:p>=100?"#f87171":"#9ca3af",textAlign:"center"},'
    'children:Kb(u,1,e.si?1:0)+"/"+Kb(e.traffic_limit,1,e.si?1:0)+" · "+p+"%"})]})}'
)

# 注意：名字格与手机展开行里的公开备注显示已于 2026-11-29 去掉——用户澄清从没让加
# 节点的公开备注，他说的“备注”指带宽（月流量上限）、价格、到期这类后台信息字段，
# 那些已经分别在月流量格（已用/上限）和价格/到期列里显示。公开备注字段本身还留在
# 后台（admin 表单、/detail、/dash 仍在用），只是经典首页不再渲染。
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

# 表头锚点：硬盘 th + 最右侧三网 th（\u 转义是文件里的字面形态）
HDD_TH_XL_TH = (
    '(0,Be.jsx)("th",{children:"\\u786c\\u76d8"}),'
    '(0,Be.jsx)("th",{className:"hidden w-44 pr-5 pl-3 xl:table-cell",'
    'children:"\\u8054\\u901a | \\u7535\\u4fe1 | \\u79fb\\u52a8"})'
)
HDD_TH_XL_TH_NEW = (
    '(0,Be.jsx)("th",{children:"\\u786c\\u76d8"}),'
    '(0,Be.jsx)("th",{className:"hidden w-44 lg:table-cell",children:"\\u4ef7\\u683c/\\u5230\\u671f"}),'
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
    ("function uw(e,t,n){", PE_CELL_DEF + "function uw(e,t,n){"),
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
        't.has("ndd")&&(0,Be.jsxs)(Be.Fragment,{children:[(0,Be.jsx)("div",{children:(0,Be.jsx)(Zb,{className:"h-5 w-5 "})}),(0,Be.jsx)("div",{children:t.get("ndd")})]}),(0,Be.jsx)("a",{href:"/node?name="+encodeURIComponent(e.name),style:{fontSize:"12px",color:"#2563eb"},children:"\\\\u5386\\\\u53f2\\\\u66f2\\\\u7ebf \\\\u2192"})]})}',
    ),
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
