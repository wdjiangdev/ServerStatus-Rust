// [komari] 公共工具函数
(function () {
  const K = (window.K = {});

  // 主题（与首页 chrome 同口径：ssr-theme 为 auto/未设时跟随系统）
  K.initTheme = function () {
    const saved = localStorage.getItem('ssr-theme');
    const dark = saved && saved !== 'auto' ? saved === 'dark' : window.matchMedia('(prefers-color-scheme: dark)').matches;
    document.documentElement.classList.toggle('dark', dark);
  };
  K.toggleTheme = function () {
    const dark = !document.documentElement.classList.contains('dark');
    document.documentElement.classList.toggle('dark', dark);
    localStorage.setItem('ssr-theme', dark ? 'dark' : 'light');
    if (K.onTheme) K.onTheme();
  };
  K.initTheme();

  K.esc = function (s) {
    return String(s == null ? '' : s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  };

  K.bytes = function (n, si, digits) {
    n = Number(n) || 0;
    const base = si ? 1000 : 1024;
    const units = si ? ['B', 'KB', 'MB', 'GB', 'TB', 'PB'] : ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
    let i = 0;
    while (n >= base && i < units.length - 1) { n /= base; i++; }
    return n.toFixed(i === 0 ? 0 : digits == null ? 2 : digits) + ' ' + units[i];
  };
  K.speed = function (n, si) { return K.bytes(n, si, 1) + '/s'; };

  K.pct = function (used, total) { return total > 0 ? (used * 100) / total : 0; };
  // [P0-3 Mochi Modern] 进度条四档：<=50 绿、<=70 蓝、<=90 琥珀、>90 红
  K.lvl = function (p) { return p > 90 ? 'bad' : p > 70 ? 'warn' : p > 50 ? 'blue' : ''; };

  K.label = function (labels, key) {
    const m = String(labels || '').split(';').map((x) => x.split('=')).find((kv) => kv[0] && kv[0].trim() === key);
    return m ? (m[1] || '').trim() : '';
  };

  K.flag = function (loc) {
    loc = String(loc || '').trim();
    if (/^[a-zA-Z]{2}$/.test(loc)) {
      return '<img class="flag" src="/static/flags/4x3/' + loc.toLowerCase() + '.svg" alt="' + K.esc(loc) + '">';
    }
    return loc ? '<span class="emoji">' + K.esc(loc) + '</span>' : '';
  };

  K.online = function (s) { return !!(s.online4 || s.online6); };

  // 本月流量: vnstat 模式下 network_in 已是月流量
  K.monthTraffic = function (s) {
    const inn = Math.max(0, (s.network_in || 0) - (s.last_network_in || 0));
    const out = Math.max(0, (s.network_out || 0) - (s.last_network_out || 0));
    return [inn, out];
  };

  K.expireTag = function (s) {
    if (s.expire_days === null || s.expire_days === undefined) return '';
    const d = s.expire_days;
    let cls = 'ok', txt;
    if (d < 0) { cls = 'bad'; txt = '已过期 ' + -d + ' 天'; }
    else if (d === 0) { cls = 'bad'; txt = '今天到期'; }
    else { cls = d <= 7 ? 'warn' : 'ok'; txt = '剩余 ' + d + ' 天'; }
    return '<span class="tag ' + cls + '" title="到期 ' + K.esc(s.expire) + '">' + txt + '</span>';
  };

  K.priceTag = function (s) {
    if (!s.price) return '';
    return '<span class="tag">' + K.esc(s.price) + (s.billing ? ' / ' + K.esc(s.billing) : '') + '</span>';
  };

  K.site = async function () {
    try {
      const r = await fetch('/api/site');
      return await r.json();
    } catch (e) { return { site_name: 'ServerStatus' }; }
  };
})();
