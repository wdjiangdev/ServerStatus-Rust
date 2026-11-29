#!/usr/bin/env python3
"""给上游预编译首页 main.*.js 打补丁：分组页签过滤 + 月流量上限 + 公开备注 + 三网延迟。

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

GROUP_PILL = (
    'e.group&&(0,Be.jsx)("div",{style:{display:"inline-block",border:"1px solid #6b7280",'
    'borderRadius:"4px",padding:"0 4px",fontSize:"11px"},children:e.group})'
)
REMARK_LINE = (
    'e.public_remark&&(0,Be.jsx)("div",{style:{fontSize:"11px",color:"#9ca3af"},'
    'children:e.public_remark})'
)

LATENCY_LINE = (
    '(e.online4||e.online6)&&(0,Be.jsx)("div",{style:{fontSize:"11px",color:"#6b7280"},'
    'children:["\\u5ef6\\u8fdf \\u8054"+Math.round(e.time_10010)+" \\u7535"'
    '+Math.round(e.time_189)+" \\u79fb"+Math.round(e.time_10086)+"ms"]})'
)

PATCHES = [
    # 1. 在 uw 定义前插入 uwCap（月流量格：追加 已用/上限 · 百分比）
    ("function uw(e,t,n){", UW_CAP_DEF + "function uw(e,t,n){"),
    # 2. 月流量调用点改走 uwCap（实时流量、总流量两个 uw 调用点不动）
    (
        "uw(e,e.network_in-e.last_network_in,e.network_out-e.last_network_out)",
        "uwCap(e,e.network_in-e.last_network_in,e.network_out-e.last_network_out)",
    ),
    # 3. 桌面名字格：追加分组 pill + 公开备注
    (
        '(0,Be.jsx)("td",{className:"w-20 min-w-min",children:(0,Be.jsx)("div",'
        '{className:"mx-auto max-w-xs truncate pr-1",children:e.alias})})',
        '(0,Be.jsxs)("td",{className:"w-20 min-w-min",children:[(0,Be.jsx)("div",'
        '{className:"mx-auto max-w-xs truncate pr-1",children:e.alias}),'
        + GROUP_PILL + "," + REMARK_LINE + "]})",
    ),
    # 4. 手机展开行名字区 fw(e)：追加分组 pill + 公开备注
    (
        't.get("ndd")})]})]})}',
        't.get("ndd")})]}),'
        'e.group&&(0,Be.jsx)("span",{style:{border:"1px solid #6b7280",borderRadius:"4px",'
        'padding:"0 4px",fontSize:"11px"},children:e.group}),'
        'e.public_remark&&(0,Be.jsx)("span",{style:{fontSize:"11px",color:"#9ca3af"},'
        'children:e.public_remark})]})}',
    ),
    # 5. 分组页签过滤：按 window.__ssrGroup（空=全部）筛 servers
    (
        "t.servers.map((",
        "t.servers.filter((function(e){return!window.__ssrGroup||e.group===window.__ssrGroup})).map((",
    ),
    # 6. 桌面/手机名字格：追加三网延迟行（原版只在点开展开行后才显示延迟；
    # 在线才显示，离线不显示 stale 值）
    (
        REMARK_LINE + "]})",
        REMARK_LINE + "," + LATENCY_LINE + "]})",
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
