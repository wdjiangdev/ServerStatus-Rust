// [komari] 轻量折线图 (无第三方依赖, 国内服务器也能直接用)
(function () {
  const COLORS = ['#6366f1', '#22c55e', '#f59e0b', '#ef4444', '#06b6d4', '#a855f7', '#ec4899', '#84cc16', '#14b8a6', '#f97316'];

  function css(name) { return getComputedStyle(document.documentElement).getPropertyValue(name).trim(); }

  function fmtTime(ts, span) {
    const d = new Date(ts * 1000);
    const p = (n) => String(n).padStart(2, '0');
    if (span > 86400) return (d.getMonth() + 1) + '/' + d.getDate() + ' ' + p(d.getHours()) + ':' + p(d.getMinutes());
    return p(d.getHours()) + ':' + p(d.getMinutes());
  }

  // opts: { ts: [], series: [{name, data: [], color}], fmt: (v)=>str, max: number|undefined, min: 0 }
  function LineChart(el, opts) {
    this.el = el;
    this.opts = opts;
    el.classList.add('chart');
    el.innerHTML = '';
    this.canvas = document.createElement('canvas');
    this.tip = document.createElement('div');
    this.tip.className = 'tip';
    el.appendChild(this.canvas);
    el.appendChild(this.tip);
    this.legend = document.createElement('div');
    this.legend.className = 'legend';
    el.parentNode.insertBefore(this.legend, el.nextSibling);
    this.hover = -1;
    this.canvas.addEventListener('mousemove', (e) => this.onMove(e));
    this.canvas.addEventListener('mouseleave', () => { this.hover = -1; this.tip.style.display = 'none'; this.draw(); });
    this.canvas.addEventListener('touchmove', (e) => { if (e.touches[0]) this.onMove(e.touches[0]); }, { passive: true });
    this.ro = new ResizeObserver(() => this.draw());
    this.ro.observe(el);
    this.setData(opts);
  }

  LineChart.prototype.setData = function (opts) {
    this.opts = Object.assign(this.opts, opts);
    this.opts.series.forEach((s, i) => { s.color = s.color || COLORS[i % COLORS.length]; });
    this.legend.innerHTML = this.opts.series.map((s) => '<span><i style="background:' + s.color + '"></i>' + s.name + '</span>').join('');
    this.draw();
  };

  LineChart.prototype.layout = function () {
    const r = this.el.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    this.w = Math.max(50, r.width); this.h = Math.max(50, r.height);
    this.canvas.width = this.w * dpr; this.canvas.height = this.h * dpr;
    const ctx = this.canvas.getContext('2d');
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.pad = { l: 58, r: 10, t: 8, b: 22 };
    return ctx;
  };

  LineChart.prototype.range = function () {
    const o = this.opts;
    let max = -Infinity, min = Infinity;
    o.series.forEach((s) => s.data.forEach((v) => {
      if (v == null || v < 0 || !isFinite(v)) return;
      if (v > max) max = v; if (v < min) min = v;
    }));
    if (!isFinite(max)) { max = 1; min = 0; }
    min = o.min != null ? o.min : 0;
    if (o.max != null) max = Math.max(o.max, 0);
    else max = max <= min ? min + 1 : max * 1.1;
    return [min, max];
  };

  LineChart.prototype.draw = function () {
    const ctx = this.layout();
    const o = this.opts, P = this.pad, W = this.w, H = this.h;
    const ts = o.ts || [];
    const grid = css('--border') || '#ddd', muted = css('--muted') || '#888';
    ctx.clearRect(0, 0, W, H);
    ctx.font = '11px sans-serif';
    const [min, max] = this.range();
    this.min = min; this.max = max;
    const iw = W - P.l - P.r, ih = H - P.t - P.b;
    const y = (v) => P.t + ih - ((v - min) / (max - min)) * ih;
    const n = ts.length;
    const x = (i) => P.l + (n <= 1 ? iw / 2 : (i / (n - 1)) * iw);
    this.x = x;

    // grid + y labels
    ctx.strokeStyle = grid; ctx.fillStyle = muted; ctx.lineWidth = 1;
    ctx.textAlign = 'right'; ctx.textBaseline = 'middle';
    for (let k = 0; k <= 4; k++) {
      const v = min + ((max - min) * k) / 4, yy = Math.round(y(v)) + 0.5;
      ctx.beginPath(); ctx.moveTo(P.l, yy); ctx.lineTo(W - P.r, yy); ctx.stroke();
      ctx.fillText(o.fmt ? o.fmt(v) : v.toFixed(1), P.l - 6, yy);
    }
    if (!n) {
      ctx.textAlign = 'center'; ctx.fillText('暂无数据', P.l + iw / 2, P.t + ih / 2);
      return;
    }
    // x labels
    ctx.textAlign = 'center'; ctx.textBaseline = 'top';
    const span = ts[n - 1] - ts[0];
    const ticks = Math.max(2, Math.floor(iw / 90));
    for (let k = 0; k < ticks; k++) {
      const i = Math.round((k * (n - 1)) / (ticks - 1));
      ctx.fillText(fmtTime(ts[i], span), x(i), H - P.b + 6);
    }
    // gap: 两点间隔 > 3 倍采样间隔视为断开
    const gap = (o.interval || 60) * 3;
    o.series.forEach((s) => {
      ctx.strokeStyle = s.color; ctx.lineWidth = 1.5; ctx.beginPath();
      let pen = false;
      for (let i = 0; i < n; i++) {
        const v = s.data[i];
        if (v == null || v < 0 || (i > 0 && ts[i] - ts[i - 1] > gap)) { pen = false; if (v == null || v < 0) continue; }
        const xx = x(i), yy = y(Math.min(v, max));
        if (!pen) { ctx.moveTo(xx, yy); pen = true; } else ctx.lineTo(xx, yy);
      }
      ctx.stroke();
    });
    // hover
    if (this.hover >= 0 && this.hover < n) {
      const xx = Math.round(x(this.hover)) + 0.5;
      ctx.strokeStyle = muted; ctx.setLineDash([3, 3]);
      ctx.beginPath(); ctx.moveTo(xx, P.t); ctx.lineTo(xx, P.t + ih); ctx.stroke(); ctx.setLineDash([]);
      o.series.forEach((s) => {
        const v = s.data[this.hover];
        if (v == null || v < 0) return;
        ctx.fillStyle = s.color; ctx.beginPath(); ctx.arc(xx, y(Math.min(v, max)), 3, 0, 7); ctx.fill();
      });
    }
  };

  LineChart.prototype.onMove = function (e) {
    const r = this.canvas.getBoundingClientRect();
    const mx = e.clientX - r.left;
    const n = (this.opts.ts || []).length;
    if (!n) return;
    const iw = this.w - this.pad.l - this.pad.r;
    let i = Math.round(((mx - this.pad.l) / iw) * (n - 1));
    i = Math.max(0, Math.min(n - 1, i));
    this.hover = i;
    this.draw();
    const o = this.opts;
    const d = new Date(o.ts[i] * 1000);
    let html = '<div style="margin-bottom:3px;color:var(--muted)">' + d.toLocaleString() + '</div>';
    o.series.forEach((s) => {
      const v = s.data[i];
      html += '<div><i style="display:inline-block;width:8px;height:8px;border-radius:50%;background:' + s.color +
        ';margin-right:5px"></i>' + s.name + ': <b>' + (v == null ? '-' : v < 0 ? '超时' : (o.fmt ? o.fmt(v) : v)) + '</b></div>';
    });
    this.tip.innerHTML = html;
    this.tip.style.display = 'block';
    const tx = this.x(i) + 12;
    this.tip.style.left = (tx + this.tip.offsetWidth > this.w ? this.x(i) - this.tip.offsetWidth - 12 : tx) + 'px';
    this.tip.style.top = '6px';
  };

  window.LineChart = LineChart;
})();
