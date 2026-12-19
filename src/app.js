'use strict';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const HIST = 60; // titik riwayat grafik
const $ = (s) => document.querySelector(s);
const $$ = (s) => Array.from(document.querySelectorAll(s));

const S = {
  info: null,
  snap: null,
  settings: null,
  log: [],
  page: 'overview',
  topMode: 'ram',
  procSort: 'memory',
  procQuery: '',
  expanded: new Set(),
  pointerBusy: 0,
  hist: { cpu: [], mem: [], gpu: [], rx: [], tx: [], dr: [], dw: [], pg: [], ts: [], cores: [] },
  events: [],
  evFilter: 'all',
  leaks: [],
  battery: { loading: false, data: null, err: null },
  hangDismiss: new Set(),
  thr: [], // status throttle 6 sampel terakhir (cek kesehatan hanya bereaksi kalau menetap)
  focusBusy: false,
  cleanMode: 'quick',
  space: { summary: null, path: null, entries: [], busy: false, loading: false, progress: null, dism: false },
  hover: {},
  cleanup: null,
  cleanSel: new Set(),
  startup: null,
  plans: null,
};

// ================================================================ format
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
function fmtBytes(b, d = 1) {
  if (b == null || isNaN(b)) return '–';
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
  return `${b.toFixed(i === 0 ? 0 : d)} ${u[i]}`;
}
const fmtRate = (b) => `${fmtBytes(b)}/s`;
const pct = (a, b) => (b > 0 ? (a / b) * 100 : 0);
const locale = () => (LANG === 'en' ? 'en-US' : 'id-ID');
function fmtUptime(s) {
  const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  return d ? t('uptime', { d, h, m }) : t('uptimeShort', { h, m });
}
const fmtTime = (ts) => new Date(ts).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit', second: '2-digit' });
function agoText(ts) {
  const s = Math.round((Date.now() - ts) / 1000);
  if (s <= 1) return t('ago.now');
  if (s < 60) return t('ago.s', { n: s });
  if (s < 3600) return t('ago.m', { n: Math.round(s / 60) });
  return t('ago.h', { n: Math.round(s / 3600) });
}
/** Kelas status untuk bar pemakaian (selalu tampil bersama angka). */
function level(p) {
  if (p >= 90) return 'crit';
  if (p >= 80) return 'serious';
  if (p >= 65) return 'warn';
  return 'good';
}
const icon = (name, cls = '') => iconSvg(name).replace('class="ic"', `class="ic ${cls}"`);

// ================================================================ toast / tooltip
let toastTimer;
function toast(msg, err = false) {
  const el = $('#toast');
  el.textContent = msg;
  el.className = `toast show${err ? ' err' : ''}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (el.className = 'toast'), 3400);
}
async function call(cmd, args, okMsg) {
  try {
    const r = await invoke(cmd, args);
    if (okMsg) toast(typeof okMsg === 'function' ? okMsg(r) : okMsg);
    return r;
  } catch (e) {
    toast(tErr(e), true);
    throw e;
  }
}
const tip = {
  show(text, e) {
    const el = $('#tooltip');
    el.textContent = text;
    el.classList.add('show');
    const x = Math.min(e.clientX + 14, window.innerWidth - el.offsetWidth - 8);
    const y = Math.max(8, e.clientY - el.offsetHeight - 10);
    el.style.left = `${x}px`;
    el.style.top = `${y}px`;
  },
  hide() { $('#tooltip').classList.remove('show'); },
};

// ================================================================ theme & language
const darkMQ = window.matchMedia('(prefers-color-scheme: dark)');
function applyTheme() {
  const pref = S.settings?.theme || 'system';
  const resolved = pref === 'system' ? (darkMQ.matches ? 'dark' : 'light') : pref;
  document.documentElement.dataset.theme = resolved;
  $$('[data-theme]').forEach((b) => b.tagName === 'BUTTON' && b.classList.toggle('active', b.dataset.theme === pref));
}
darkMQ.addEventListener('change', () => { applyTheme(); renderAll(); });

function applyLang() {
  LANG = S.settings?.language === 'en' ? 'en' : 'id';
  $$('[data-lang]').forEach((b) => b.classList.toggle('active', b.dataset.lang === LANG));
  applyI18n();
}

function setTheme(theme) {
  S.settings.theme = theme;
  applyTheme();
  renderAll();
  saveSettingsSoon();
}
function setLang(lang) {
  S.settings.language = lang;
  applyLang();
  if (S.info) applyInfo(S.info);
  renderAll();
  saveSettingsSoon();
}

// ================================================================ charts
const COLORS = { cpu: 'var(--s1)', mem: 'var(--s3)', gpu: 'var(--s2)' };

/** Grafik garis utama (CPU, RAM, GPU dalam %), satu sumbu 0–100%. */
function drawPerf() {
  const el = $('#perfChart');
  const w = el.clientWidth, h = el.clientHeight;
  if (!w || !h) return;
  const padL = 40, padR = 10, padT = 8, padB = 22;
  const iw = w - padL - padR, ih = h - padT - padB;
  const y = (v) => padT + (1 - Math.min(100, Math.max(0, v)) / 100) * ih;
  const x = (i, len) => padL + ((i + (HIST - len)) / (HIST - 1)) * iw;

  let out = '<g class="grid axis">';
  for (const v of [0, 25, 50, 75, 100]) {
    out += `<line x1="${padL}" x2="${w - padR}" y1="${y(v)}" y2="${y(v)}"/><text x="${padL - 8}" y="${y(v) + 4}" text-anchor="end">${v}%</text>`;
  }
  const span = Math.round((HIST * (S.settings?.refreshMs ?? 2000)) / 1000);
  out += `<text x="${padL}" y="${h - 4}">−${span}s</text><text x="${w - padR}" y="${h - 4}" text-anchor="end">${esc(t('ago.now'))}</text></g>`;

  const series = [
    { key: 'cpu', name: 'CPU', values: S.hist.cpu },
    { key: 'mem', name: 'RAM', values: S.hist.mem },
  ];
  if (S.snap?.gpu) series.push({ key: 'gpu', name: 'GPU', values: S.hist.gpu });
  for (const s of series) {
    if (s.values.length < 2) continue;
    const pts = s.values.map((v, i) => `${x(i, s.values.length).toFixed(1)},${y(v).toFixed(1)}`).join(' L');
    out += `<path d="M${pts}" fill="none" stroke="${COLORS[s.key]}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>`;
  }
  const hv = S.hover.perf;
  const len = S.hist.cpu.length;
  if (hv != null && len) {
    const i = Math.max(0, Math.min(len - 1, hv));
    const cx = x(i, len);
    out += `<line class="cross" x1="${cx}" x2="${cx}" y1="${padT}" y2="${padT + ih}"/>`;
    for (const s of series) {
      if (s.values[i] != null) out += `<circle cx="${cx}" cy="${y(s.values[i])}" r="4" fill="${COLORS[s.key]}" stroke="var(--surface)" stroke-width="2"/>`;
    }
  }
  el.innerHTML = `<svg viewBox="0 0 ${w} ${h}" role="img" aria-label="CPU, RAM, GPU">${out}</svg>`;
  el._geom = { padL, iw, series };
}

function bindPerfHover() {
  const el = $('#perfChart');
  el.addEventListener('mousemove', (e) => {
    const g = el._geom;
    const len = S.hist.cpu.length;
    if (!g || !len) return;
    const r = el.getBoundingClientRect();
    const fx = (e.clientX - r.left - g.padL) / g.iw;
    const i = Math.max(0, Math.min(len - 1, Math.round(fx * (HIST - 1)) - (HIST - len)));
    S.hover.perf = i;
    drawPerf();
    const lines = g.series.map((s) => `${s.name.padEnd(4)} ${s.values[i] != null ? s.values[i].toFixed(1) : '–'}%`);
    lines.push(agoText(S.hist.ts[i]));
    tip.show(lines.join('\n'), e);
  });
  el.addEventListener('mouseleave', () => { delete S.hover.perf; drawPerf(); tip.hide(); });
}

/** Sparkline kecil dua seri (jaringan/disk). */
function sparkSvg(id, series, max) {
  const w = 300, h = 46, pad = 3;
  const x = (i, len) => ((i + (HIST - len)) / (HIST - 1)) * w;
  const y = (v) => h - pad - (Math.min(v, max) / max) * (h - pad * 2);
  let out = '';
  series.forEach((s, si) => {
    const vals = s.values;
    if (vals.length < 2) return;
    const line = `M${vals.map((v, i) => `${x(i, vals.length).toFixed(1)},${y(v).toFixed(1)}`).join(' L')}`;
    if (si === 0) {
      out += `<defs><linearGradient id="g-${id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${s.color}" stop-opacity=".2"/><stop offset="1" stop-color="${s.color}" stop-opacity="0"/></linearGradient></defs>`;
      out += `<path d="${line} L${w},${h} L${x(0, vals.length).toFixed(1)},${h} Z" fill="url(#g-${id})"/>`;
    }
    out += `<path d="${line}" fill="none" stroke="${s.color}" stroke-width="2" stroke-linejoin="round" vector-effect="non-scaling-stroke"/>`;
  });
  const hv = S.hover[id];
  const len = series[0].values.length;
  if (hv != null && len) {
    const i = Math.max(0, Math.min(len - 1, hv));
    const cx = x(i, len);
    out += `<line class="cross" x1="${cx}" x2="${cx}" y1="0" y2="${h}" vector-effect="non-scaling-stroke"/>`;
  }
  return `<svg viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">${out}</svg>`;
}

const SPARKS = {
  sparkNet: () => ({
    series: [
      { name: () => t('io.down'), values: S.hist.rx, color: 'var(--s1)' },
      { name: () => t('io.up'), values: S.hist.tx, color: 'var(--s2)' },
    ],
    max: Math.max(64 * 1024, ...S.hist.rx, ...S.hist.tx),
  }),
  sparkPg: () => ({
    series: [{ name: () => 'Paging', values: S.hist.pg, color: 'var(--s2)' }],
    max: Math.max(4 * 1024 * 1024, ...S.hist.pg),
  }),
  sparkDisk: () => ({
    series: [
      { name: () => t('io.read'), values: S.hist.dr, color: 'var(--s1)' },
      { name: () => t('io.write'), values: S.hist.dw, color: 'var(--s2)' },
    ],
    max: Math.max(1024 * 1024, ...S.hist.dr, ...S.hist.dw),
  }),
};
function drawSpark(id) {
  const spec = SPARKS[id]();
  document.getElementById(id).innerHTML = sparkSvg(id, spec.series, spec.max);
}
function bindSparkHover() {
  Object.keys(SPARKS).forEach((id) => {
    const el = document.getElementById(id);
    el.addEventListener('mousemove', (e) => {
      const spec = SPARKS[id]();
      const len = spec.series[0].values.length;
      if (!len) return;
      const r = el.getBoundingClientRect();
      const i = Math.max(0, Math.min(len - 1, Math.round(((e.clientX - r.left) / r.width) * (HIST - 1)) - (HIST - len)));
      S.hover[id] = i;
      drawSpark(id);
      const lines = spec.series.map((s) => `${s.name().padEnd(6)} ${fmtRate(s.values[i])}`);
      lines.push(agoText(S.hist.ts[i]));
      tip.show(lines.join('\n'), e);
    });
    el.addEventListener('mouseleave', () => { delete S.hover[id]; drawSpark(id); tip.hide(); });
  });
}

/** Heatmap beban per thread: baris = thread, kolom = waktu, warna = biru sequential. */
function drawHeat() {
  const el = $('#heatmap');
  const w = el.clientWidth, avail = el.clientHeight;
  const rows = S.hist.cores;
  const n = rows.length ? rows[rows.length - 1].length : 0;
  if (!w || !n) return;
  const gap = n > 16 ? 1 : 2, labelW = 32;
  // isi tinggi tile yang tersedia (tanpa scroll), dibatasi supaya sel tidak terlalu gepeng/tinggi
  const fit = avail ? Math.floor((avail - gap * (n - 1)) / n) : 0;
  const rowH = fit ? Math.max(3, Math.min(22, fit)) : n <= 8 ? 16 : n <= 16 ? 10 : 6;
  const h = n * (rowH + gap) - gap;
  const cellW = (w - labelW) / HIST;
  const off = HIST - rows.length;
  let out = '<g class="axis">';
  for (let i = 0; i < n; i++) {
    if (rowH < 9 && i % (rowH < 6 ? 4 : 2)) continue;
    out += `<text x="0" y="${(i * (rowH + gap) + rowH / 2 + 3.5).toFixed(1)}">T${i}</text>`;
  }
  out += '</g>';
  rows.forEach((cores, j) => {
    const cx = labelW + (j + off) * cellW;
    cores.forEach((v, i) => {
      const k = v < 4 ? 0 : Math.min(7, Math.ceil((v / 100) * 7));
      out += `<rect x="${cx.toFixed(1)}" y="${i * (rowH + gap)}" width="${Math.max(1, cellW - 1).toFixed(1)}" height="${rowH}" rx="1.5" fill="var(--h${k})"/>`;
    });
  });
  const hv = S.hover.heat;
  if (hv) {
    out += `<rect class="hl" x="${(labelW + (hv.j + off) * cellW).toFixed(1)}" y="${hv.i * (rowH + gap)}" width="${Math.max(1, cellW - 1).toFixed(1)}" height="${rowH}" rx="1.5"/>`;
  }
  el.innerHTML = `<svg viewBox="0 0 ${w} ${h}" height="${h}" role="img" aria-label="${esc(t('heat.title'))}">${out}</svg>`;
  el._geom = { labelW, cellW, rowH, gap, off, n };
}
function bindHeatHover() {
  const el = $('#heatmap');
  el.addEventListener('mousemove', (e) => {
    const g = el._geom;
    if (!g) return;
    const r = el.getBoundingClientRect();
    const j = Math.floor((e.clientX - r.left - g.labelW) / g.cellW) - g.off;
    const i = Math.floor((e.clientY - r.top) / (g.rowH + g.gap));
    const row = S.hist.cores[j];
    if (!row || i < 0 || i >= g.n) { delete S.hover.heat; drawHeat(); tip.hide(); return; }
    S.hover.heat = { i, j };
    drawHeat();
    tip.show(`T${i} · ${row[i].toFixed(0)}% · ${agoText(S.hist.ts[j])}`, e);
  });
  el.addEventListener('mouseleave', () => { delete S.hover.heat; drawHeat(); tip.hide(); });
}

// ================================================================ navigation
function go(page) {
  S.page = page;
  $$('.tab').forEach((b) => b.classList.toggle('active', b.dataset.page === page));
  $$('.page').forEach((p) => p.classList.toggle('active', p.id === `page-${page}`));
  $('#main').scrollTop = 0;
  if (page === 'cleanup' && !S.cleanup) scanCleanup();
  if (page === 'startup' && !S.startup) loadStartup();
  if (page === 'guard') { renderRules(); renderLog(); }
  if (page === 'diag') {
    renderEvents();
    renderLeaks();
    if (!S.battery.data && !S.battery.loading) loadBattery();
    else renderBattery();
  }
  if (page === 'cleanup' && S.cleanMode === 'space') initSpace();
  renderPage();
}

// ================================================================ snapshot
function pushHist(s) {
  const h = S.hist;
  if (h.ts.length && h.ts[h.ts.length - 1] === s.ts) return;
  const push = (k, v) => { h[k].push(v); if (h[k].length > HIST) h[k].shift(); };
  push('cpu', s.cpuUsage);
  push('mem', pct(s.memUsed, s.memTotal));
  push('gpu', s.gpu ? s.gpu.usage : 0);
  push('rx', s.netRx);
  push('tx', s.netTx);
  push('dr', s.diskRead);
  push('dw', s.diskWrite);
  push('pg', s.paging);
  push('ts', s.ts);
  push('cores', s.perCore);
}
function onSnapshot(s) {
  S.snap = s;
  if (S.thr[S.thr.length - 1]?.ts !== s.ts) {
    S.thr.push({ ts: s.ts, v: s.throttle });
    if (S.thr.length > 6) S.thr.shift();
  }
  pushHist(s);
  renderPage();
}
function renderPage() {
  renderGuardChip();
  const s = S.snap;
  if (!s) return;
  renderFocus(s);
  renderHang(s);
  if (S.page === 'overview') renderOverview(s);
  else if (S.page === 'processes') renderProcesses(s);
  else if (S.page === 'guard') renderRuleUsage(s);
  else if (S.page === 'diag') renderDiag(s);
  else if (S.page === 'cleanup') renderDrives(s, '#diskListFull', true);
}
/** Render ulang semua yang bergantung pada bahasa/tema. */
function renderAll() {
  renderPage();
  if (S.page === 'guard') { renderRules(); renderLog(); }
  if (S.cleanup) renderCleanup();
  if (S.page === 'diag') { renderEvents(); renderLeaks(); renderBattery(); }
  if (S.page === 'cleanup' && S.cleanMode === 'space') renderSpace();
  if (S.startup) renderStartup();
  bindSettingsForm();
}
function renderGuardChip() {
  const on = !!S.settings?.guardEnabled;
  $('#guardChip').classList.toggle('off', !on);
  $('#guardChipText').textContent = t(on ? 'chip.guardOn' : 'chip.guardOff');
}

// ================================================================ overview
function greeting() {
  const h = new Date().getHours();
  const k = h < 11 ? 'greet.morning' : h < 15 ? 'greet.noon' : h < 18 ? 'greet.afternoon' : 'greet.evening';
  return S.info?.user ? `${t(k)}, ${S.info.user}` : t(k);
}

function computeHealth(s) {
  const checks = [];
  let score = 100;
  const memP = pct(s.memUsed, s.memTotal);
  // Status memori dari tekanan memori (RAM tersedia + paging + commit), bukan persen RAM saja:
  // Windows sengaja mengisi RAM kosong dengan cache, jadi 80% belum tentu lambat.
  const mpSt = ['ok', 'warn', 'crit'][s.memPressure] || 'ok';
  const ramVal = s.paging >= 1048576
    ? `${memP.toFixed(0)}% · ${t('check.paging', { v: fmtRate(s.paging) })}`
    : t('check.ramVal', { p: memP.toFixed(0) });
  checks.push({ icon: 'memory', name: t('check.ram'), val: ramVal, st: mpSt });
  if (mpSt === 'crit') score -= 25;
  else if (mpSt === 'warn') score -= 10;
  if (memP > 85) score -= (memP - 85) * 0.8;

  const recent = S.hist.cpu.slice(-10);
  const cpuAvg = recent.length ? recent.reduce((a, b) => a + b, 0) / recent.length : s.cpuUsage;
  let cpuSt = cpuAvg >= 92 ? 'crit' : cpuAvg >= 80 ? 'warn' : 'ok';
  let cpuVal = t('check.cpuVal', { p: cpuAvg.toFixed(0) });
  const thrN = S.thr.filter((x) => x.v >= 1).length;
  if (thrN >= 4) {
    cpuVal = `${cpuAvg.toFixed(0)}% · ${t('check.throttle')}`;
    if (cpuSt === 'ok') cpuSt = 'warn';
    score -= S.thr.filter((x) => x.v >= 2).length >= 4 ? 10 : 4;
  }
  checks.push({ icon: 'cpu', name: t('check.cpu'), val: cpuVal, st: cpuSt });
  if (cpuAvg > 70) score -= (cpuAvg - 70) * 0.8;

  const drives = s.disks.filter((d) => !d.removable && d.total);
  if (drives.length) {
    const worst = drives.map((d) => ({ d, p: pct(d.total - d.available, d.total) })).sort((a, b) => b.p - a.p)[0];
    checks.push({
      icon: 'hdd', name: t('check.disk'),
      val: t('check.diskVal', { d: worst.d.mount.replace(/\\$/, ''), p: worst.p.toFixed(0) }),
      st: worst.p >= 95 ? 'crit' : worst.p >= 85 ? 'warn' : 'ok',
    });
    if (worst.p > 80) score -= (worst.p - 80) * 1.5;
  }
  const b = s.battery;
  if (b && b.present) {
    const st = !b.ac && b.percent <= 15 ? 'crit' : !b.ac && b.percent <= 30 ? 'warn' : 'ok';
    checks.push({ icon: 'battery', name: t('check.battery'), val: b.ac ? `${b.percent}% · AC` : t('check.batteryVal', { p: b.percent }), st });
    if (st === 'crit') score -= 15; else if (st === 'warn') score -= 5;
  }
  const g = S.settings;
  if (g) {
    const n = g.rules.filter((r) => r.enabled && r.process).length;
    checks.push({ icon: 'shield', name: t('check.guard'), val: g.guardEnabled ? tn('check.guardOn', n) : t('check.guardOff'), st: g.guardEnabled ? 'ok' : 'warn' });
    if (!g.guardEnabled) score -= 5;
  }
  // Windows yang menyala > 7 hari: memori terfragmentasi & update menumpuk.
  const days = Math.floor(s.uptime / 86400);
  if (days >= 7) {
    checks.push({ icon: 'refresh', name: t('check.uptime'), val: t('check.uptimeVal', { d: days }), st: 'warn' });
    score -= 5;
  }
  score = Math.round(Math.max(0, Math.min(100, score)));
  const lvl = score >= 80 ? 'good' : score >= 55 ? 'fair' : 'poor';
  return { score, lvl, checks, issues: checks.filter((c) => c.st !== 'ok').length };
}

function renderHealth(s) {
  const H = computeHealth(s);
  const color = { good: 'var(--good)', fair: 'var(--warn)', poor: 'var(--critical)' }[H.lvl];
  const r = 46, c = 2 * Math.PI * r;
  $('#healthRing').innerHTML = `<svg viewBox="0 0 108 108"><circle cx="54" cy="54" r="${r}" fill="none" stroke="var(--track)" stroke-width="10"/>
    <circle cx="54" cy="54" r="${r}" fill="none" stroke="${color}" stroke-width="10" stroke-linecap="round" stroke-dasharray="${(c * H.score) / 100} ${c}"/></svg>
    <div class="ring-val"><div>${H.score}<small>/100</small></div></div>`;
  const lbl = $('#healthLabel');
  lbl.className = `health-label ${H.lvl}`;
  lbl.innerHTML = `${icon(H.lvl === 'good' ? 'check-circle' : 'alert-tri')}${esc(t(`health.${H.lvl}`))}`;
  $('#healthHint').textContent = H.issues ? tn('health.hintIssues', H.issues) : t('health.hintOk');
  const stIcon = { ok: 'check-circle', warn: 'alert-tri', crit: 'alert-tri' };
  $('#checks').innerHTML = H.checks
    .map((k) => `<li class="${k.st}">${icon(stIcon[k.st])}<span class="c-name">${esc(k.name)}</span><span class="c-val">${esc(k.val)}<span class="c-state">${esc(t(`state.${k.st}`))}</span></span></li>`)
    .join('');
}

function renderOverview(s) {
  const info = S.info;
  $('#greet').textContent = greeting();
  $('#factUp').textContent = t('fact.up', { v: fmtUptime(s.uptime) });
  $('#factProcs').textContent = t('fact.procs', { n: s.processCount });
  const b = s.battery;
  $('#factBattery').textContent = !(b && b.present)
    ? t('fact.ac')
    : b.charging
      ? t('fact.charging', { p: b.percent })
      : b.ac
        ? `${b.percent}% · AC`
        : t('fact.battery', { p: b.percent });

  renderHealth(s);

  // readout performa
  const memP = pct(s.memUsed, s.memTotal);
  $('#rdCpu').textContent = `${s.cpuUsage.toFixed(1)}%`;
  $('#rdCpuSub').textContent = s.cpuFreq ? `${(s.cpuFreq / 1000).toFixed(2)} GHz` : '–';
  $('#rdMem').textContent = `${memP.toFixed(1)}%`;
  $('#rdMemSub').textContent = `${fmtBytes(s.memUsed)} / ${fmtBytes(s.memTotal)}`;
  if (s.gpu) {
    $('#rdGpu').textContent = `${s.gpu.usage.toFixed(0)}%`;
    $('#rdGpuSub').textContent = `${fmtBytes(s.gpu.memUsed, 0)} / ${fmtBytes(s.gpu.memTotal, 0)}`;
  } else {
    $('#rdGpu').textContent = '–';
    $('#rdGpuSub').textContent = t('gpu.none');
  }
  const spanS = Math.round((HIST * (S.settings?.refreshMs ?? 2000)) / 1000);
  $('#perfRange').textContent = spanS >= 120 ? t('perf.range', { m: Math.round(spanS / 60) }) : t('perf.rangeS', { s: spanS });
  drawPerf();

  // jaringan & disk
  $('#netRx').textContent = fmtRate(s.netRx);
  $('#netTx').textContent = fmtRate(s.netTx);
  $('#diskR').textContent = fmtRate(s.diskRead);
  $('#diskW').textContent = fmtRate(s.diskWrite);
  Object.keys(SPARKS).forEach(drawSpark);

  renderTop(s);
  renderHardware(s, info);
  drawHeat();
  renderDrives(s, '#diskList', false);
  renderGuardSummary(s);
}

function renderTop(s) {
  const byCpu = S.topMode === 'cpu';
  const list = s.apps.filter((a) => a.key !== 'system idle process' && a.key !== 'idle');
  list.sort((a, b) => (byCpu ? b.cpu - a.cpu : b.memory - a.memory));
  const rules = new Map((S.settings?.rules || []).filter((r) => r.enabled && r.process).map((r) => [normName(r.process), r]));
  const box = $('#topList');
  const rowH = box.firstElementChild?.offsetHeight || 40;
  const max = box.clientHeight ? Math.max(3, Math.floor(box.clientHeight / rowH)) : 6;
  box.innerHTML = list
    .slice(0, max)
    .map((a) => {
      const share = byCpu ? a.cpu : pct(a.memory, s.memTotal);
      const val = byCpu ? `${a.cpu.toFixed(1)}%` : fmtBytes(a.memory);
      const rule = !byCpu && rules.get(a.key);
      const limitB = rule ? rule.limitMb * 1048576 : 0;
      const tick = rule ? `<span class="limit" style="left:${Math.min(100, pct(limitB, s.memTotal))}%" title="${esc(t('top.limit', { v: fmtBytes(limitB, 0) }))}"></span>` : '';
      const lim = rule ? ` <small class="muted">· ${esc(t('top.limit', { v: fmtBytes(limitB, 0) }))}</small>` : '';
      const pi = procInfo(a.key);
      return `<div class="top-row"${pi ? ` title="${esc(pi.text)}"` : ''}><span class="avatar">${esc(a.name.charAt(0).toUpperCase())}</span><div>
        <div class="top-meta"><span class="n">${esc(a.name)}${a.count > 1 ? `<small>×${a.count}</small>` : ''}</span><span class="v">${val}${lim}</span></div>
        <div class="bar ${byCpu ? 'cpu' : ''}"><i style="width:${Math.min(100, share)}%"></i>${tick}</div></div></div>`;
    })
    .join('');
  $('#procLink').textContent = t('top.more', { n: s.processCount });
}

function renderHardware(s, info) {
  if (!info) return;
  const rows = [
    [t('hw.cpu'), info.cpuBrand.replace(/\(R\)|\(TM\)|CPU/g, '').replace(/\s+/g, ' ').trim(), false, info.cpuBrand],
    ['', t('hw.cores', { p: info.physicalCores, l: info.logicalCores }), false],
    [t('hw.clock'), s.cpuFreq ? `${(s.cpuFreq / 1000).toFixed(2)} GHz` : '–', true],
    [t('hw.ram'), `${fmtBytes(s.memUsed)} / ${fmtBytes(s.memTotal)}`, true],
    [t('hw.pagefile'), `${fmtBytes(s.pagefileUsed)} / ${fmtBytes(s.pagefileTotal)}`, true, t('hw.pagefileTip')],
    [t('hw.commit'), `${fmtBytes(s.commitUsed)} / ${fmtBytes(s.commitLimit)}`, true, t('hw.commitTip')],
    [t('hw.gpu'), info.gpu ? info.gpu.name : t('gpu.none'), false, info.gpu?.name],
    [t('hw.gpuMem'), s.gpu ? `${fmtBytes(s.gpu.memTotal, 0)} ${s.gpu.dedicated ? 'VRAM' : 'shared'}` : '–', true],
  ];
  $('#hwList').innerHTML = rows.map(([k, v, mono, title]) => `<dt>${esc(k)}</dt><dd class="${mono ? 'mono' : ''}" title="${esc(title || '')}">${esc(v)}</dd>`).join('');
}

function renderDrives(s, sel, full) {
  const disks = s.disks.filter((d) => d.total > 0);
  $(sel).innerHTML = disks.length
    ? disks
        .map((d) => {
          const used = d.total - d.available;
          const p = pct(used, d.total);
          if (!full) {
            return `<div class="drive compact" title="${esc(t('storage.used', { v: fmtBytes(used) }))} · ${esc(t('storage.freeOf', { v: fmtBytes(d.available), t: fmtBytes(d.total) }))}">
            <div class="drive-head"><span class="drive-letter">${esc(d.mount.replace(/\\$/, ''))}</span><span>${esc(d.label || 'Local Disk')}</span>
              <span class="tag">${esc(d.kind)}</span><span class="free">${esc(t('storage.free', { v: fmtBytes(d.available) }))}</span><b>${p.toFixed(0)}%</b></div>
            <div class="bar ${level(p)}"><i style="width:${p}%"></i></div></div>`;
          }
          return `<div class="drive">
            <div class="drive-head"><span class="drive-letter">${esc(d.mount.replace(/\\$/, ''))}</span><span>${esc(d.label || 'Local Disk')}</span>
              <span class="tag">${esc(d.kind)}</span>${full ? `<span class="tag">${esc(d.fs)}</span>` : ''}<b>${p.toFixed(0)}%</b></div>
            <div class="bar thick ${level(p)}"><i style="width:${p}%"></i></div>
            <div class="drive-foot">${
              full
                ? `<span>${esc(t('storage.used', { v: fmtBytes(used) }))}</span><span>${esc(t('storage.freeOf', { v: fmtBytes(d.available), t: fmtBytes(d.total) }))}</span>`
                : `<span>${esc(t('storage.used', { v: fmtBytes(used) }))}</span><span>${esc(t('storage.free', { v: fmtBytes(d.available) }))}</span>`
            }</div></div>`;
        })
        .join('')
    : `<div class="empty">${esc(t('storage.none'))}</div>`;
}

const groupByKey = (s, key) => s.apps.find((a) => a.key === key);
function normName(n) {
  n = (n || '').trim().toLowerCase();
  return n && !n.includes('.') ? `${n}.exe` : n;
}

function ruleState(g, limit) {
  if (!g) return `<span class="state-txt idle">${esc(t('st.idle'))}</span>`;
  if (g.memory > limit) return `<span class="state-txt over">${icon('alert-tri')}${esc(t('st.over'))}</span>`;
  return `<span class="state-txt ok">${icon('check-circle')}${esc(t('st.ok'))}</span>`;
}

function renderGuardSummary(s) {
  const st = S.settings;
  if (!st) return;
  const pill = $('#guardStatus');
  pill.className = `status-pill ${st.guardEnabled ? 'on' : 'off'}`;
  pill.innerHTML = st.guardEnabled ? `${icon('shield-check')}${esc(t('on'))}` : esc(t('off'));
  const rules = st.rules.filter((r) => r.enabled && r.process);
  let html = rules.length
    ? rules
        .slice(0, 3)
        .map((r) => {
          const g = groupByKey(s, normName(r.process));
          const limit = r.limitMb * 1048576;
          const p = pct(g ? g.memory : 0, limit);
          return `<div class="gmini"><div class="gmini-head"><span>${esc(r.process)}</span>${ruleState(g, limit)}</div>
            <div class="bar ${level(Math.min(p, 100))}"><i style="width:${Math.min(100, p)}%"></i></div>
            <div class="drive-foot"><span>${fmtBytes(g ? g.memory : 0)}</span><span>${esc(t('top.limit', { v: fmtBytes(limit, 0) }))}</span></div></div>`;
        })
        .join('')
    : `<div class="empty">${esc(t('guardt.none'))}</div>`;
  if (st.autoOptimize) html += `<div class="muted small">${esc(t('guardt.auto', { t: st.autoThreshold }))}</div>`;
  const last = S.log.slice(0, 2);
  if (last.length) html += `<div class="mini-log">${last.map((l) => `<div><span class="mono muted">${fmtTime(l.ts)}</span> ${esc(logApp(l))}: ${esc(logMsg(l))}</div>`).join('')}</div>`;
  $('#guardSummary').innerHTML = html;
}

// ================================================================ processes
function renderProcesses(s) {
  if (Date.now() - S.pointerBusy < 600) return; // jangan ganti DOM saat pengguna sedang klik
  const q = S.procQuery.toLowerCase();
  const list = s.apps.filter((a) => !q || a.key.includes(q) || (a.exe || '').toLowerCase().includes(q));
  const sorters = {
    memory: (a, b) => b.memory - a.memory,
    cpu: (a, b) => b.cpu - a.cpu,
    count: (a, b) => b.count - a.count,
    disk: (a, b) => b.disk - a.disk,
    name: (a, b) => a.key.localeCompare(b.key),
  };
  list.sort(sorters[S.procSort]);
  const maxMem = Math.max(1, ...list.map((a) => a.memory));
  const rows = [];
  for (const a of list) {
    const open = S.expanded.has(a.key);
    const eco = a.eco ? `<span class="eco-mark" title="${esc(t('tt.ecoOn'))}">${icon('leaf')}</span>` : '';
    const pi = procInfo(a.key);
    const piTag = pi && pi.lv !== 'app' ? `<span class="pi-tag ${pi.lv}" title="${esc(t(`pi.${pi.lv}`))}">${icon('shield')}</span>` : '';
    const sub = pi
      ? `<div class="path desc" title="${esc(pi.text + (a.exe ? `\n${a.exe}` : ''))}">${esc(pi.text)}</div>`
      : a.exe ? `<div class="path">${esc(a.exe)}</div>` : '';
    rows.push(`<tr class="grp" data-key="${esc(a.key)}">
      <td><div class="app-name ${open ? 'open' : ''}">${a.count > 1 ? icon('chevron', 'chev') : '<span style="width:16px"></span>'}
        <span class="avatar">${esc(a.name.charAt(0).toUpperCase())}</span>
        <div style="min-width:0"><div>${esc(a.name)} ${piTag}${eco}</div>${sub}</div></div></td>
      <td class="num">${a.count}</td>
      <td class="num">${a.cpu.toFixed(1)}%</td>
      <td class="num"><div class="cell-mem"><span>${fmtBytes(a.memory)}</span><div class="bar"><i style="width:${(a.memory / maxMem) * 100}%"></i></div></div></td>
      <td class="num ${a.disk < 1024 ? 'muted' : ''}">${a.disk < 1024 ? '0' : fmtRate(a.disk)}</td>
      <td class="act">
        <button class="btn btn-sm" data-act="trim" title="${esc(t('tt.trim'))}">${esc(t('btn.trim'))}</button>
        <button class="btn btn-sm ${a.eco ? 'on' : ''}" data-act="eco" title="${esc(t('tt.eco'))}">${icon('leaf')}</button>
        ${a.exe ? `<button class="btn btn-sm" data-act="loc" title="${esc(t('tt.loc'))}">${icon('folder')}</button>` : ''}
        <button class="btn btn-sm btn-danger" data-act="kill" title="${esc(t('tt.end'))}">${esc(t('btn.end'))}</button>
      </td></tr>`);
    if (open && a.count > 1) {
      for (const p of a.procs.slice(0, 80)) {
        rows.push(`<tr class="child" data-pid="${p.pid}" data-key="${esc(a.key)}">
          <td>PID ${p.pid}${p.parent ? ` <span class="muted">· ${esc(t('proc.parent', { p: p.parent }))}</span>` : ''}</td><td></td>
          <td class="num">${p.cpu.toFixed(1)}%</td><td class="num">${fmtBytes(p.memory)}</td><td></td>
          <td class="act"><button class="btn btn-sm" data-act="ptrim">${esc(t('btn.trim'))}</button><button class="btn btn-sm btn-danger" data-act="pkill">${esc(t('btn.end'))}</button></td></tr>`);
      }
    }
  }
  $('#procBody').innerHTML = rows.join('') || `<tr><td colspan="6" class="empty">${esc(t('proc.empty'))}</td></tr>`;
}

async function onProcClick(e) {
  const btn = e.target.closest('button[data-act]');
  const row = e.target.closest('tr');
  if (!row) return;
  const key = row.dataset.key;
  const g = S.snap && groupByKey(S.snap, key);
  if (!btn) {
    if (row.classList.contains('grp')) {
      S.expanded.has(key) ? S.expanded.delete(key) : S.expanded.add(key);
      S.pointerBusy = 0;
      renderProcesses(S.snap);
    }
    return;
  }
  e.stopPropagation();
  const pid = Number(row.dataset.pid);
  const name = g ? g.name : key;
  try {
    switch (btn.dataset.act) {
      case 'trim':
        await call('trim_group', { name: key }, (f) => t('toast.trimmed', { name, v: fmtBytes(f) }));
        break;
      case 'eco': {
        const on = !(g && g.eco);
        await call('set_eco_group', { name: key, on }, (n) => t(on ? 'toast.ecoOn' : 'toast.ecoOff', { name, n }));
        break;
      }
      case 'loc':
        await call('open_location', { path: g.exe });
        break;
      case 'kill':
        if (procInfo(key)?.lv === 'system' && !confirm(t('proc.confirmSystem', { name }))) return;
        if (!confirm(t('confirm.killGroup', { name }))) return;
        await call('kill_group', { name: key }, (n) => t('toast.killed', { name, n }));
        break;
      case 'ptrim':
        await call('trim_process', { pid }, (f) => t('toast.pidTrim', { pid, v: fmtBytes(f) }));
        break;
      case 'pkill':
        if (procInfo(key)?.lv === 'system' && !confirm(t('proc.confirmSystem', { name }))) return;
        if (!confirm(t('confirm.killPid', { pid, name }))) return;
        await call('kill_process', { pid }, t('toast.pidKill', { pid }));
        break;
    }
  } catch (_) { /* toast sudah tampil */ }
}

// ================================================================ guard
let saveTimer;
function saveSettingsSoon(rerenderRules = false) {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(async () => {
    try {
      const saved = await invoke('save_settings', { settings: S.settings });
      // pertahankan pilihan UI yang mungkin berubah selama request berjalan
      S.settings = { ...saved, language: S.settings.language, theme: S.settings.theme };
      if (rerenderRules) renderRules();
      renderGuardChip();
    } catch (e) {
      toast(tErr(e), true);
    }
  }, 350);
}

const ACTIONS = ['trim', 'trim_eco', 'kill_largest', 'notify'];

function renderRules() {
  const st = S.settings;
  if (!st) return;
  $('#guardEnabled').checked = st.guardEnabled;
  $('#autoOpt').checked = st.autoOptimize;
  $('#autoThr').value = st.autoThreshold;
  $('#autoThrVal').textContent = `${st.autoThreshold}%`;
  $('#protectFg').checked = st.protectForeground;
  if (S.snap) $('#appNames').innerHTML = S.snap.apps.slice(0, 120).map((a) => `<option value="${esc(a.key)}">`).join('');
  $('#rulesList').innerHTML = st.rules.length
    ? st.rules
        .map(
          (r) => `<div class="rule" data-id="${esc(r.id)}">
        <label class="switch"><input type="checkbox" data-f="enabled" ${r.enabled ? 'checked' : ''}/><span></span></label>
        <input type="text" data-f="process" list="appNames" value="${esc(r.process)}" placeholder="${esc(t('guard.ph'))}" spellcheck="false"/>
        <div class="limit-field"><input type="number" data-f="limitMb" min="64" step="256" value="${r.limitMb}"/><span>MB</span></div>
        <select data-f="action">${ACTIONS.map((v) => `<option value="${v}" ${r.action === v ? 'selected' : ''}>${esc(t(`act.${v}`))}</option>`).join('')}</select>
        <div class="rule-usage" id="ru-${esc(r.id)}"><span class="muted">–</span></div>
        <button class="del-btn" data-del title="${esc(t('guard.del'))}">${icon('trash')}</button>
      </div>`
        )
        .join('')
    : `<div class="empty">${esc(t('guard.empty'))}</div>`;
  if (S.snap) renderRuleUsage(S.snap);
}

function renderRuleUsage(s) {
  if (!S.settings) return;
  for (const r of S.settings.rules) {
    const el = document.getElementById(`ru-${r.id}`);
    if (!el) continue;
    const g = groupByKey(s, normName(r.process));
    const limit = r.limitMb * 1048576;
    if (!g) { el.innerHTML = ruleState(null, limit); continue; }
    const p = pct(g.memory, limit);
    el.innerHTML = `<div class="rule-usage-top"><span class="mono">${fmtBytes(g.memory)} <span class="muted">· ${esc(tn('guard.procs', g.count))}</span></span>
      <span class="state-txt ${g.memory > limit ? 'over' : 'ok'}">${icon(g.memory > limit ? 'alert-tri' : 'check-circle')}${p.toFixed(0)}%</span></div>
      <div class="bar ${level(Math.min(p, 100))}"><i style="width:${Math.min(100, p)}%"></i></div>`;
  }
}

function onRuleInput(e) {
  const row = e.target.closest('.rule');
  const f = e.target.dataset.f;
  if (!row || !f) return;
  const rule = S.settings.rules.find((r) => r.id === row.dataset.id);
  if (!rule) return;
  if (f === 'enabled') rule.enabled = e.target.checked;
  else if (f === 'limitMb') rule.limitMb = Math.max(64, Number(e.target.value) || 64);
  else rule[f] = e.target.value;
  if (S.snap) renderRuleUsage(S.snap);
  saveSettingsSoon(false);
}

const logApp = (l) => l.app || (l.pid && !l.app ? `PID ${l.pid}` : t('log.system'));
function logMsg(l) {
  return t(`msg.${l.kind}`, {
    used: fmtBytes(l.used), limit: fmtBytes(l.limit, 0), count: l.count, pid: l.pid, pct: Math.round(l.pct), threshold: l.threshold,
  });
}
function renderLog() {
  $('#guardLog').innerHTML = S.log.length
    ? S.log
        .slice(0, 150)
        .map(
          (l) => `<div class="log-row"><span class="time">${fmtTime(l.ts)}</span><span class="kind ${esc(l.kind)}">${esc(t(`kind.${l.kind}`))}</span>
        <span>${esc(logApp(l))}</span><span>${esc(logMsg(l))}</span><span class="freed">${l.freed ? `−${fmtBytes(l.freed)}` : ''}</span></div>`
        )
        .join('')
    : `<div class="empty">${esc(t('log.empty'))}</div>`;
}

// ================================================================ cleanup
async function scanCleanup() {
  $('#cleanList').innerHTML = `<div class="empty">${esc(t('clean.scanning'))}</div>`;
  $('#btnScan').disabled = true;
  try {
    S.cleanup = await invoke('scan_cleanup');
    S.cleanSel = new Set(S.cleanup.filter((x) => x.selected && (!x.admin || S.info?.isAdmin)).map((x) => x.id));
    renderCleanup();
  } catch (e) {
    toast(tErr(e), true);
  } finally {
    $('#btnScan').disabled = false;
  }
}
function renderCleanup() {
  const list = S.cleanup || [];
  $('#cleanList').innerHTML = list
    .map(
      (x) => `<label class="clean-row"><input type="checkbox" data-id="${x.id}" ${S.cleanSel.has(x.id) ? 'checked' : ''}/>
      <div><div class="t">${esc(t(`t.${x.id}`))} ${x.admin && !S.info?.isAdmin ? `<span class="tag">${esc(t('clean.needAdmin'))}</span>` : ''}</div><div class="d">${esc(t(`d.${x.id}`))}</div></div>
      <div class="sz">${fmtBytes(x.size)}<small>${esc(tn('clean.items', x.files).replace(String(x.files), x.files.toLocaleString(locale())))}</small></div></label>`
    )
    .join('');
  const total = list.filter((x) => S.cleanSel.has(x.id)).reduce((a, x) => a + x.size, 0);
  $('#cleanTotal').textContent = t('clean.selected', { v: fmtBytes(total) });
}
async function runCleanup() {
  const ids = [...S.cleanSel];
  if (!ids.length) return toast(t('clean.none'), true);
  if (ids.includes('recycle') && !confirm(t('clean.confirmRecycle'))) return;
  const btn = $('#btnClean');
  btn.disabled = true;
  $('#btnCleanText').textContent = t('clean.running');
  try {
    const r = await invoke('run_cleanup', { ids });
    toast(t('clean.done', { v: fmtBytes(r.freed), n: r.deleted }) + (r.skipped ? t('clean.skipped', { n: r.skipped }) : ''));
    await scanCleanup();
  } catch (e) {
    toast(tErr(e), true);
  } finally {
    btn.disabled = false;
    $('#btnCleanText').textContent = t('clean.run');
  }
}

// ================================================================ diagnosa
const MP_LEVELS = ['ok', 'warn', 'crit'];
function renderDiag(s) {
  const lv = MP_LEVELS[s.memPressure] || 'ok';
  const pill = $('#mpState');
  pill.className = `state-pill ${lv}`;
  pill.innerHTML = `${icon(lv === 'ok' ? 'check-circle' : 'alert-tri')}${esc(t(`state.${lv}`))}`;
  $('#mpLead').textContent = t(`mp.lead.${lv}`);
  const usedP = 100 - pct(s.memAvailable, s.memTotal);
  const commitP = pct(s.commitUsed, s.commitLimit);
  const pfP = pct(s.pagefileUsed, s.pagefileTotal);
  const metric = (label, val, sub, p) => `<div class="mp-m">
      <div class="mp-m-top"><span>${esc(label)}</span><b class="mono">${esc(val)}</b></div>
      ${p == null ? '' : `<div class="bar ${level(p)}"><i style="width:${Math.min(100, p).toFixed(1)}%"></i></div>`}
      <div class="muted small">${esc(sub)}</div></div>`;
  $('#mpMetrics').innerHTML = [
    metric(t('mp.avail'), fmtBytes(s.memAvailable), t('mp.availSub', { p: (100 - usedP).toFixed(0) }), usedP),
    metric(t('mp.commit'), `${fmtBytes(s.commitUsed)} / ${fmtBytes(s.commitLimit)}`, t('mp.commitSub'), commitP),
    metric(t('mp.pagefile'), `${fmtBytes(s.pagefileUsed)} / ${fmtBytes(s.pagefileTotal)}`, t('mp.pagefileSub'), pfP),
    metric(t('mp.paging'), fmtRate(s.paging), t('mp.pagingSub'), null),
  ].join('');
  $('#mpPagingNow').textContent = fmtRate(s.paging);
  drawSpark('sparkPg');
  renderCpu(s);
}

const pill = (el, lv, text) => {
  el.className = `state-pill ${lv}`;
  el.innerHTML = `${icon(lv === 'ok' ? 'check-circle' : 'alert-tri')}${esc(text)}`;
};
const diagMetric = (label, val, sub, p, cls) => `<div class="mp-m">
    <div class="mp-m-top"><span>${esc(label)}</span><b class="mono">${esc(val)}</b></div>
    ${p == null ? '' : `<div class="bar ${cls || level(p)}"><i style="width:${Math.max(0, Math.min(100, p)).toFixed(1)}%"></i></div>`}
    <div class="muted small">${esc(sub)}</div></div>`;

function renderCpu(s) {
  const lv = ['ok', 'warn', 'crit'][s.throttle] || 'ok';
  const reason = s.throttle ? s.throttleReason || 'unknown' : '';
  pill($('#cpState'), lv, s.throttle ? t(`cp.reason.${reason}`) : t('state.ok'));
  const idle = !s.throttle && s.cpuUsage < 25 && s.cpuPerf > 0 && s.cpuPerf < 80;
  $('#cpLead').textContent = t(reason ? `cp.lead.${reason}` : idle ? 'cp.lead.idle' : 'cp.lead.ok');
  const b = s.battery;
  const powerVal = !(b && b.present) || b.ac ? t('cp.ac') : t('cp.batt', { p: b.percent });
  const perfCls = (v) => (v >= 80 ? 'good' : v >= 50 ? 'warn' : 'crit');
  const limCls = (v) => (v < 10 ? 'good' : v < 50 ? 'warn' : 'crit');
  const tempCls = (v) => (v >= 90 ? 'crit' : v >= 80 ? 'serious' : v >= 70 ? 'warn' : 'good');
  $('#cpMetrics').innerHTML = [
    diagMetric(t('cp.speed'), s.cpuFreq ? `${(s.cpuFreq / 1000).toFixed(2)} GHz` : '–', s.cpuPerf ? t('cp.speedSub', { p: s.cpuPerf.toFixed(0) }) : '–', s.cpuPerf || null, perfCls(s.cpuPerf)),
    s.cpuPerf >= 100 && s.perfLimit >= 10
      ? diagMetric(t('cp.limit'), `${s.perfLimit.toFixed(0)}%`, t('cp.limitTurbo'), s.perfLimit, 'good')
      : diagMetric(t('cp.limit'), `${s.perfLimit.toFixed(0)}%`, t('cp.limitSub'), s.perfLimit, limCls(s.perfLimit)),
    s.temp != null
      ? diagMetric(t('cp.temp'), `${s.temp.toFixed(0)} °C`, t('cp.tempSub'), s.temp, tempCls(s.temp))
      : diagMetric(t('cp.temp'), '–', t('cp.tempNone'), null),
    diagMetric(t('cp.power'), powerVal, [s.powerMode ? t(`pm.${s.powerMode}`) : '', b && b.present && b.saver ? t('cp.saverOn') : ''].filter(Boolean).join(' · '), null),
  ].join('');
  const tips = t(`cp.tip.${reason || 'ok'}`).split('|');
  if (s.powerMode === 'efficiency' && reason !== 'power') tips.unshift(t('cp.tip.efficiency'));
  $('#cpTips').innerHTML = tips.map((x) => `<li>${esc(x)}</li>`).join('');
}

function fmtRuntime(sec) {
  if (!sec) return '–';
  const h = Math.floor(sec / 3600), m = Math.round((sec % 3600) / 60);
  return h ? `${h}${LANG === 'en' ? 'h' : ' j'} ${m}${LANG === 'en' ? 'm' : ' mnt'}` : `${m}${LANG === 'en' ? 'm' : ' mnt'}`;
}
async function loadBattery() {
  if (S.battery.loading) return;
  S.battery.loading = true;
  renderBattery();
  try {
    S.battery.data = await invoke('battery_health');
    S.battery.err = null;
  } catch (e) {
    S.battery.err = String(e);
    S.battery.data = null;
  } finally {
    S.battery.loading = false;
    renderBattery();
  }
}
function renderBattery() {
  const B = S.battery;
  const box = $('#btBody');
  const st = $('#btState');
  $('#btRefresh').disabled = B.loading;
  if (B.loading && !B.data) {
    st.hidden = true;
    box.innerHTML = `<div class="empty">${esc(t('bt.loading'))}</div>`;
    return;
  }
  if (!B.data) {
    st.hidden = true;
    box.innerHTML = `<div class="empty">${esc(B.err === 'ERR_NO_BATTERY' ? t('bt.none') : tErr(B.err || 'ERR_BATTERY_REPORT'))}</div>`;
    return;
  }
  const d = B.data;
  const health = d.design ? Math.min(100, (d.full / d.design) * 100) : 0;
  const lv = health >= 80 ? 'ok' : health >= 60 ? 'warn' : 'crit';
  st.hidden = false;
  pill(st, lv, t(`state.${lv}`));
  const barCls = { ok: 'good', warn: 'warn', crit: 'crit' }[lv];
  const wh = (mwh) => `${(mwh / 1000).toFixed(1)} Wh`;
  const rows = [
    [t('bt.design'), wh(d.design)],
    [t('bt.full'), wh(d.full)],
    [t('bt.cycles'), d.cycles != null ? d.cycles.toLocaleString(locale()) : '–'],
  ];
  if (d.runtimeFull) rows.push([t('bt.runtime'), d.runtimeDesign ? t('bt.runtimeVal', { now: fmtRuntime(d.runtimeFull), design: fmtRuntime(d.runtimeDesign) }) : fmtRuntime(d.runtimeFull)]);
  const ident = [d.manufacturer, d.name, d.chemistry].filter(Boolean).join(' · ');
  box.innerHTML = `<div class="bt-top"><div class="bt-big mono">${health.toFixed(0)}<small>%</small></div>
      <div class="bt-side"><div class="small">${esc(t('bt.health'))}</div><div class="bar thick ${barCls}"><i style="width:${health.toFixed(1)}%"></i></div>${ident ? `<div class="muted small">${esc(ident)}</div>` : ''}</div></div>
    <p class="mp-lead">${esc(t(`bt.lead.${lv}`))}</p>
    <dl class="kv">${rows.map(([k, v]) => `<dt>${esc(k)}</dt><dd class="mono">${esc(v)}</dd>`).join('')}</dl>
    <p class="hint">${esc(t('bt.tips'))}</p>`;
}

function leakSpark(series) {
  const W = 120, H = 30;
  if (!series || series.length < 2) return '';
  const lo = Math.min(...series), hi = Math.max(...series), span = Math.max(1, hi - lo);
  const pts = series.map((v, i) => `${((i / (series.length - 1)) * W).toFixed(1)},${(H - 3 - ((v - lo) / span) * (H - 6)).toFixed(1)}`).join(' ');
  return `<svg class="lk-spark" viewBox="0 0 ${W} ${H}" preserveAspectRatio="none"><polyline points="${pts}" fill="none" stroke="var(--s2)" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" vector-effect="non-scaling-stroke"/></svg>`;
}
function renderLeaks() {
  $('#lkInfo').textContent = t('lk.info');
  const list = S.leaks || [];
  $('#lkList').innerHTML = list.length
    ? list
        .map((l) => `<div class="lk-row" data-pid="${l.pid}">
        <span class="avatar">${esc(l.name.charAt(0).toUpperCase())}</span>
        <div class="lk-name"><div class="n">${esc(l.name)} <span class="muted small">PID ${l.pid}</span></div>
          <div class="muted small mono">${esc(t('lk.grow', { low: fmtBytes(l.low), now: fmtBytes(l.now) }))} · ${esc(t('lk.rate', { v: fmtBytes(l.perHour, 0), m: l.minutes }))}</div></div>
        <span title="${esc(t('lk.grow', { low: fmtBytes(l.low), now: fmtBytes(l.now) }))}">${leakSpark(l.series)}</span>
        <b class="mono lk-growth">+${fmtBytes(l.growth)}</b>
        <div class="lk-act"><button class="btn btn-sm" data-lact="trim" title="${esc(t('tt.trim'))}">${esc(t('btn.trim'))}</button>
          ${l.exe ? `<button class="btn btn-sm" data-lact="loc" title="${esc(t('tt.loc'))}">${icon('folder')}</button>` : ''}
          <button class="btn btn-sm btn-danger" data-lact="kill" title="${esc(t('tt.end'))}">${esc(t('btn.end'))}</button></div></div>`)
        .join('')
    : `<div class="empty">${esc(t('lk.empty'))}</div>`;
}
async function onLeakClick(e) {
  const act = e.target.closest('[data-lact]')?.dataset.lact;
  const row = e.target.closest('.lk-row');
  if (!act || !row) return;
  const l = S.leaks.find((x) => x.pid === Number(row.dataset.pid));
  if (!l) return;
  try {
    if (act === 'trim') await call('trim_process', { pid: l.pid }, (f) => t('toast.pidTrim', { pid: l.pid, v: fmtBytes(f) }));
    else if (act === 'loc') await call('open_location', { path: l.exe });
    else if (act === 'kill') {
      if (!confirm(t('lk.confirmKill', { name: l.name, pid: l.pid }))) return;
      await call('kill_process', { pid: l.pid }, t('toast.pidKill', { pid: l.pid }));
      S.leaks = S.leaks.filter((x) => x.pid !== l.pid);
      renderLeaks();
      updateDiagBadge();
    }
  } catch (_) { /* toast sudah tampil */ }
}

// ================================================================ mode fokus & aplikasi macet
function renderFocus(s) {
  $('#focusChip').hidden = !s.focus;
  const btn = $('#qaFocus');
  btn.classList.toggle('on', !!s.focus);
  $('#qaFocusText').textContent = t(s.focus ? 'qa.focusOn' : 'qa.focus');
}
async function toggleFocus(on) {
  if (S.focusBusy) return;
  S.focusBusy = true;
  $('#qaFocus').disabled = true;
  try {
    const r = await invoke('set_focus', { on });
    if (S.snap) { S.snap.focus = r.active; renderFocus(S.snap); }
    toast(r.active
      ? t('focus.on', { n: r.processes, v: fmtBytes(r.freed) }) + (r.overlayChanged || r.planChanged ? t('focus.onPlan') : '')
      : t('focus.off', { n: r.processes }));
  } catch (e) {
    toast(tErr(e), true);
  } finally {
    S.focusBusy = false;
    $('#qaFocus').disabled = false;
  }
}
function renderHang(s) {
  const bar = $('#hangBar');
  const live = new Set(s.hung.map((h) => h.pid));
  for (const pid of S.hangDismiss) if (!live.has(pid)) S.hangDismiss.delete(pid);
  const list = s.hung.filter((h) => !S.hangDismiss.has(h.pid));
  bar.hidden = !list.length;
  if (!list.length) { bar.innerHTML = ''; return; }
  bar.innerHTML = list
    .slice(0, 3)
    .map((h) => {
      const name = h.name || `PID ${h.pid}`;
      const sys = procInfo(name)?.lv === 'system';
      return `<div class="hang-row" data-pid="${h.pid}" data-name="${esc(name)}">${icon('alert-tri')}
        <div class="hang-txt"><b>${esc(t('hang.msg', { name }))}</b><span class="muted">${h.title ? `“${esc(h.title)}” · ` : ''}${esc(t('hang.since', { s: h.secs }))}</span></div>
        ${sys ? '' : `<button class="btn btn-sm btn-danger" data-hact="kill">${esc(t('hang.kill'))}</button>`}
        <button class="btn btn-sm" data-hact="wait">${esc(t('hang.wait'))}</button></div>`;
    })
    .join('');
}
async function onHangClick(e) {
  const act = e.target.closest('[data-hact]')?.dataset.hact;
  const row = e.target.closest('.hang-row');
  if (!act || !row) return;
  const pid = Number(row.dataset.pid);
  const name = row.dataset.name;
  if (act === 'wait') {
    S.hangDismiss.add(pid);
    if (S.snap) renderHang(S.snap);
    return;
  }
  if (!confirm(t('hang.confirm', { name }))) return;
  try {
    await call('kill_process', { pid }, t('hang.killed', { name }));
    S.hangDismiss.add(pid);
    if (S.snap) renderHang(S.snap);
  } catch (_) { /* toast sudah tampil */ }
}

function fmtDur(ms) {
  const sec = Math.max(1, Math.round(ms / 1000));
  return sec < 60 ? t('dur.s', { s: sec }) : t('dur.m', { m: Math.floor(sec / 60), s: sec % 60 });
}
function evCulprits(e) {
  return e.culprits
    .map((c) => {
      if (e.kind === 'cpu' || e.kind === 'throttle') return `${c.name} ${c.value.toFixed(0)}%`;
      if (e.kind === 'hang') return c.name;
      if (e.kind === 'mem') return `${c.name} ${fmtBytes(c.value)}`;
      const ops = t('ev.ops', { n: Math.round(c.value).toLocaleString(locale()) });
      return `${c.name} ${ops}${c.rate >= 1048576 ? ` (${fmtRate(c.rate)})` : ''}`;
    })
    .join(' · ');
}
function renderEvents() {
  const day = Date.now() - 86400000;
  const recent = S.events.filter((e) => e.start >= day);
  $('#evSum').innerHTML = ['cpu', 'disk', 'mem', 'throttle', 'hang']
    .map((k) => `<div class="ev-stat"><span class="kind ev-${k}">${esc(t(`ev.k.${k}`))}</span><b class="mono">${recent.filter((e) => e.kind === k).length}</b></div>`)
    .join('') + `<div class="ev-sum-cap muted small">${esc(t('ev.last24'))}</div>`;
  const list = S.events.filter((e) => S.evFilter === 'all' || e.kind === S.evFilter).slice(0, 120);
  let html = '';
  let lastDay = '';
  for (const e of list) {
    const d = new Date(e.start).toLocaleDateString(locale(), { weekday: 'long', day: 'numeric', month: 'long' });
    if (d !== lastDay) {
      html += `<div class="ev-day">${esc(d)}</div>`;
      lastDay = d;
    }
    const hang = e.kind === 'hang';
    const peakKey = { mem: 'ev.peakMem', throttle: 'ev.peakPerf' }[e.kind] || 'ev.peak';
    const meta = [e.ongoing ? t('ev.ongoing') : fmtDur(e.end - e.start)];
    if (!hang) meta.push(t(peakKey, { p: e.peak.toFixed(0) }));
    const msg = hang
      ? t('ev.msg.hang', { name: e.culprits[0]?.name || '?' })
      : t(`ev.msg.${e.kind}`, { r: t(`cp.reason.${e.reason || 'unknown'}`) });
    const cause = hang
      ? (e.reason ? `${t('ev.window')} “${e.reason}”` : '')
      : e.culprits.length ? `${t('ev.cause')} ${evCulprits(e)}` : t('ev.noCause');
    html += `<div class="ev-row ${e.ongoing ? 'live' : ''}"><span class="time">${fmtTime(e.start)}</span><span class="kind ev-${e.kind}">${esc(t(`ev.k.${e.kind}`))}</span>
      <div class="ev-main"><div>${esc(msg)} <span class="muted">· ${esc(meta.join(' · '))}</span></div>${cause ? `<div class="ev-cause">${esc(cause)}</div>` : ''}</div></div>`;
  }
  $('#evList').innerHTML = html || `<div class="empty">${esc(t('ev.empty'))}</div>`;
}
function updateDiagBadge() {
  const n = S.events.filter((e) => e.start >= Date.now() - 86400000).length + S.leaks.length;
  const b = $('#diagBadge');
  b.hidden = !n;
  b.textContent = n > 99 ? '99+' : String(n);
  b.title = t('ev.badge', { n });
}

// ================================================================ analisis ruang
function setCleanMode(m) {
  S.cleanMode = m;
  $$('#cleanMode button').forEach((b) => b.classList.toggle('active', b.dataset.mode === m));
  $('#cleanQuick').hidden = m !== 'quick';
  $('#cleanSpace').hidden = m !== 'space';
  $$('.quick-only').forEach((b) => (b.hidden = m !== 'quick'));
  if (m === 'space') initSpace();
}
async function initSpace() {
  const sel = $('#spaceRoot');
  if (!sel.options.length && S.snap) {
    sel.innerHTML = S.snap.disks
      .filter((d) => d.total > 0)
      .map((d) => `<option value="${esc(d.mount)}">${esc(d.mount.replace(/\\$/, ''))} ${esc(d.label || '')} · ${fmtBytes(d.total - d.available)} / ${fmtBytes(d.total)}</option>`)
      .join('');
  }
  if (!S.space.summary && !S.space.busy) {
    const sum = await invoke('space_summary').catch(() => null);
    if (sum) {
      S.space.summary = sum;
      sel.value = sum.root;
      await spaceOpen(sum.root);
      return;
    }
  }
  renderSpace();
}
async function spaceScan() {
  if (S.space.busy) {
    invoke('space_cancel');
    return;
  }
  const root = $('#spaceRoot').value;
  if (!root) return;
  Object.assign(S.space, { busy: true, progress: null, path: null, entries: [] });
  renderSpace();
  try {
    const sum = await invoke('space_scan', { root });
    S.space.summary = sum;
    S.space.busy = false;
    await spaceOpen(sum.root);
    toast(t(sum.method === 'mft' ? 'sp.doneMft' : 'sp.done', { v: fmtBytes(sum.size), s: (sum.elapsedMs / 1000).toFixed(1) }));
  } catch (e) {
    S.space.busy = false;
    if (String(e) !== 'ERR_CANCELLED') toast(tErr(e), true);
    renderSpace();
  }
}
async function spaceOpen(path) {
  S.space.loading = true;
  S.space.path = path;
  renderSpace();
  try {
    S.space.entries = await invoke('space_list', { path });
  } catch (e) {
    S.space.entries = [];
    toast(tErr(e), true);
  } finally {
    S.space.loading = false;
    renderSpace();
  }
}
async function spaceDelete(path, name, size) {
  if (!confirm(t('sp.confirmDel', { name, v: fmtBytes(size) }))) return;
  try {
    const freed = await invoke('space_delete', { path });
    toast(t('sp.deleted', { name, v: fmtBytes(freed) }));
    S.space.summary = (await invoke('space_summary')) || S.space.summary;
    if (S.space.path) await spaceOpen(S.space.path);
    else renderSpace();
  } catch (e) {
    toast(tErr(e), true);
  }
}
async function onInsightClick(e) {
  const b = e.target.closest('[data-iact]');
  if (!b) return;
  const path = b.dataset.path;
  try {
    switch (b.dataset.iact) {
      case 'view':
        spaceOpen(path);
        break;
      case 'folder':
        await call('open_folder', { path });
        break;
      case 'cleanmgr':
        await call('open_cleanmgr', {});
        break;
      case 'hib':
        if (!confirm(t('sp.confirmHib'))) return;
        await call('hibernate_off', {}, t('sp.hibDone'));
        S.space.summary = (await invoke('space_summary')) || S.space.summary;
        renderSpaceSide();
        break;
      case 'dism':
        if (!confirm(t('sp.confirmDism'))) return;
        S.space.dism = true;
        renderSpaceSide();
        try {
          await call('component_cleanup', {}, t('sp.dismDone'));
        } finally {
          S.space.dism = false;
          renderSpaceSide();
        }
        break;
    }
  } catch (_) { /* toast sudah tampil */ }
}
function renderSpaceStatus() {
  const sp = S.space;
  $('#spaceScanText').textContent = t(sp.busy ? 'sp.cancel' : sp.summary ? 'sp.rescan' : 'sp.scan');
  $('#spaceScan').classList.toggle('btn-primary', !sp.busy);
  let txt;
  if (sp.busy) {
    const p = sp.progress;
    txt = p ? t('sp.progress', { n: p.files.toLocaleString(locale()), v: fmtBytes(p.bytes) }) : t('sp.starting');
  } else if (sp.summary) {
    const s = sp.summary;
    txt = t('sp.info', { v: fmtBytes(s.size), n: s.files.toLocaleString(locale()), ago: agoText(s.scannedAt) });
    txt += ` · ${t(s.method === 'mft' ? 'sp.viaMft' : 'sp.viaWalk', { s: (s.elapsedMs / 1000).toFixed(1) })}`;
    if (s.denied) txt += ` · ${tn('sp.denied', s.denied)}`;
  } else txt = t('sp.idle');
  $('#spaceStatus').textContent = txt;
  // Mode kilat (MFT) hanya bisa sebagai Admin: tawarkan restart kalau belum.
  $('#spaceAdmin').hidden = !!S.info?.isAdmin || sp.busy;
}
function crumbs(path) {
  const segs = path.replace(/\\+$/, '').split('\\');
  const out = [];
  let acc = '';
  segs.forEach((seg, i) => {
    acc = i === 0 ? `${seg}\\` : `${acc.endsWith('\\') ? acc : `${acc}\\`}${seg}`;
    out.push({ name: seg, path: acc });
  });
  return out;
}
function renderSpace() {
  renderSpaceStatus();
  const sp = S.space;
  $('#spaceCrumbs').innerHTML = sp.path
    ? crumbs(sp.path)
        .map((c, i, a) => `<button class="crumb" data-path="${esc(c.path)}" ${i === a.length - 1 ? 'disabled' : ''}>${esc(c.name)}</button>`)
        .join('<span class="crumb-sep">›</span>')
    : '';
  const list = $('#spaceList');
  const live = sp.busy && sp.progress?.top?.length ? sp.progress : null;
  if (live) {
    // Hasil sementara: folder level 1 dengan ukuran yang terus bertambah.
    const total = live.top.reduce((a, e) => a + e.size, 0) || 1;
    list.innerHTML = `<div class="sp-live muted small">${esc(t('sp.liveHint'))}</div>` + live.top
      .map((e) => {
        const share = (e.size / total) * 100;
        return `<div class="sp-row live">
        <span class="sp-ic">${icon(e.dir ? 'folder' : 'file')}</span>
        <div class="sp-name"><div class="n" title="${esc(e.path)}">${esc(e.name)}${e.done ? '' : ` <span class="tag counting">${esc(t('sp.counting'))}</span>`}</div><div class="bar"><i style="width:${share.toFixed(1)}%"></i></div></div>
        <span class="sp-pct mono muted">${share.toFixed(1)}%</span>
        <span class="sp-size mono">${fmtBytes(e.size)}</span>
        <span class="sp-files muted small">${e.dir ? esc(tn('clean.items', e.files).replace(String(e.files), e.files.toLocaleString(locale()))) : ''}</span>
        <span class="sp-act"></span></div>`;
      })
      .join('');
  } else if (!sp.path || sp.loading) {
    list.innerHTML = `<div class="empty">${esc(t(sp.busy ? 'sp.scanning' : sp.loading ? 'sp.loading' : 'sp.empty'))}</div>`;
  } else if (!sp.entries.length) {
    list.innerHTML = `<div class="empty">${esc(t('sp.emptyFolder'))}</div>`;
  } else {
    const total = sp.entries.reduce((a, e) => a + e.size, 0) || 1;
    list.innerHTML = sp.entries
      .map((e) => {
        const share = (e.size / total) * 100;
        return `<div class="sp-row ${e.dir ? 'dir' : ''}" data-path="${esc(e.path)}">
        <span class="sp-ic">${icon(e.dir ? 'folder' : 'file')}</span>
        <div class="sp-name"><div class="n" title="${esc(e.path)}">${esc(e.name)}</div><div class="bar"><i style="width:${share.toFixed(1)}%"></i></div></div>
        <span class="sp-pct mono muted">${share.toFixed(1)}%</span>
        <span class="sp-size mono">${fmtBytes(e.size)}</span>
        <span class="sp-files muted small">${e.dir ? esc(tn('clean.items', e.files).replace(String(e.files), e.files.toLocaleString(locale()))) : ''}</span>
        <span class="sp-act"><button class="btn btn-sm" data-sact="open" title="${esc(t(e.dir ? 'sp.act.folder' : 'tt.loc'))}">${icon('folder')}</button>${e.protected ? '' : `<button class="btn btn-sm btn-danger" data-sact="del" title="${esc(t('sp.act.del'))}">${icon('trash')}</button>`}</span>
      </div>`;
      })
      .join('');
  }
  renderSpaceSide();
}
const INSIGHT_ACT = { hiberfil: 'hib', winsxs: 'dism', windows_old: 'cleanmgr', node_modules: null };
function renderSpaceSide() {
  const sp = S.space;
  if (sp.busy) {
    const p = sp.progress;
    $('#spaceInsights').innerHTML = p && p.nmSize > 0
      ? `<div class="ins"><div class="ins-top"><b>${esc(t('ins.node_modules'))}</b><span class="mono">${fmtBytes(p.nmSize)}</span></div>
          <div class="muted small">${esc(t('sp.nmLive', { n: p.nmCount.toLocaleString(locale()) }))}</div></div>`
      : `<div class="empty">${esc(t('sp.insLater'))}</div>`;
    $('#spaceBig').innerHTML = `<div class="empty">${esc(t('sp.bigLater'))}</div>`;
    return;
  }
  const sum = sp.summary;
  if (!sum) {
    $('#spaceInsights').innerHTML = $('#spaceBig').innerHTML = `<div class="empty">${esc(t('sp.needScan'))}</div>`;
    return;
  }
  $('#spaceInsights').innerHTML = sum.insights.length
    ? sum.insights
        .map((x) => {
          const act = x.id in INSIGHT_ACT ? INSIGHT_ACT[x.id] : 'open';
          const admin = (act === 'hib' || act === 'dism') && !S.info?.isAdmin ? `<span class="tag">${esc(t('clean.needAdmin'))}</span>` : '';
          let btns = '';
          if (act === 'hib') btns = `<button class="btn btn-sm" data-iact="hib">${esc(t('sp.act.hib'))}</button>`;
          else if (act === 'dism') btns = `<button class="btn btn-sm" data-iact="dism" ${S.space.dism ? 'disabled' : ''}>${esc(t(S.space.dism ? 'sp.act.dismRunning' : 'sp.act.dism'))}</button>`;
          else if (act === 'cleanmgr') btns = `<button class="btn btn-sm" data-iact="cleanmgr">${esc(t('sp.act.cleanmgr'))}</button>`;
          else if (act === 'open')
            btns = `<button class="btn btn-sm" data-iact="view" data-path="${esc(x.path)}">${esc(t('sp.act.view'))}</button><button class="btn btn-sm" data-iact="folder" data-path="${esc(x.path)}" title="${esc(t('sp.act.folder'))}">${icon('folder')}</button>`;
          return `<div class="ins"><div class="ins-top"><b>${esc(t(`ins.${x.id}`))}</b>${admin}<span class="mono">${fmtBytes(x.size)}</span></div>
            <div class="muted small">${esc(tn(`insd.${x.id}`, x.count))}</div>${btns ? `<div class="ins-act">${btns}</div>` : ''}</div>`;
        })
        .join('')
    : `<div class="empty">${esc(t('sp.noInsights'))}</div>`;
  $('#spaceBig').innerHTML = sum.big.length
    ? sum.big
        .slice(0, 15)
        .map(
          (b) => `<div class="big-row" data-path="${esc(b.path)}"><span class="sp-ic">${icon('file')}</span><div class="big-name"><div class="n">${esc(b.name)}</div><div class="p" title="${esc(b.path)}">${esc(b.path)}</div></div>
          <span class="mono">${fmtBytes(b.size)}</span><span class="sp-act"><button class="btn btn-sm" data-bact="loc" title="${esc(t('tt.loc'))}">${icon('folder')}</button>${b.protected ? '' : `<button class="btn btn-sm btn-danger" data-bact="del" title="${esc(t('sp.act.del'))}">${icon('trash')}</button>`}</span></div>`
        )
        .join('')
    : `<div class="empty">${esc(t('sp.noBig'))}</div>`;
}

// ================================================================ startup
async function loadStartup() {
  $('#startupBody').innerHTML = `<tr><td colspan="4" class="empty">${esc(t('su.loading'))}</td></tr>`;
  try {
    S.startup = await invoke('list_startup');
    renderStartup();
  } catch (e) {
    toast(tErr(e), true);
  }
}
function renderStartup() {
  const items = S.startup || [];
  $('#startupBody').innerHTML = items.length
    ? items
        .map(
          (i) => `<tr><td><b>${esc(i.name)}</b></td><td class="muted small">${esc(t(`src.${i.source}`))}</td>
        <td><div class="cmd" title="${esc(i.command)}">${esc(i.command)}</div></td>
        <td class="act"><label class="switch"><input type="checkbox" data-sid="${esc(i.id)}" ${i.enabled ? 'checked' : ''}/><span></span></label></td></tr>`
        )
        .join('')
    : `<tr><td colspan="4" class="empty">${esc(t('su.empty'))}</td></tr>`;
}

// ================================================================ settings
function bindSettingsForm() {
  const st = S.settings;
  if (!st) return;
  $('#setTray').checked = st.closeToTray;
  $('#setAutostart').checked = st.startWithWindows;
  $('#setNotify').checked = st.notify;
  $('#setRefresh').value = String(st.refreshMs);
}
async function loadPowerPlans() {
  try {
    const plans = await invoke('list_power_plans');
    $('#powerPlan').innerHTML = plans.map((p) => `<option value="${p.guid}" ${p.active ? 'selected' : ''}>${esc(p.name)}</option>`).join('');
  } catch (_) {
    $('#powerPlan').innerHTML = '<option>–</option>';
  }
}

function applyInfo(info) {
  S.info = info;
  $('#osLine').textContent = [info.os, info.kernel && `Build ${info.kernel}`, info.host].filter(Boolean).join(' · ');
  $('#aboutLine').textContent = `PC Manager v${info.appVersion}`;
  $('#btnAdmin').style.display = info.isAdmin ? 'none' : '';
  const rows = [
    [t('set.host'), info.host],
    [t('set.user'), info.user],
    [t('set.priv'), t(info.isAdmin ? 'set.admin' : 'set.standard')],
    [t('hw.os'), info.os],
    [t('set.version'), info.appVersion],
  ];
  $('#sysList').innerHTML = rows.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v || '–')}</dd>`).join('');
}

// ================================================================ wiring
function wire() {
  $$('.tab').forEach((b) => b.addEventListener('click', () => go(b.dataset.page)));
  $$('[data-goto]').forEach((b) => b.addEventListener('click', () => go(b.dataset.goto)));
  $$('[data-lang]').forEach((b) => b.addEventListener('click', () => setLang(b.dataset.lang)));
  $$('button[data-theme]').forEach((b) => b.addEventListener('click', () => setTheme(b.dataset.theme)));
  $('#btnTray').addEventListener('click', () => invoke('hide_to_tray'));

  $('#topSeg').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    S.topMode = b.dataset.mode;
    $$('#topSeg button').forEach((x) => x.classList.toggle('active', x === b));
    if (S.snap) renderTop(S.snap);
  });

  $('#qaBoost').addEventListener('click', async () => {
    const btn = $('#qaBoost');
    btn.disabled = true;
    try {
      const r = await invoke('optimize_memory');
      toast(t('toast.optimized', { n: r.processes, v: fmtBytes(Math.max(0, r.availableAfter - r.availableBefore)) }));
    } catch (e) {
      toast(tErr(e), true);
    } finally {
      btn.disabled = false;
    }
  });
  $('#qaClean').addEventListener('click', () => { S.cleanup = null; go('cleanup'); });
  $('#qaFocus').addEventListener('click', () => toggleFocus(!S.snap?.focus));
  $('#focusChip').addEventListener('click', () => toggleFocus(false));
  $('#hangBar').addEventListener('click', onHangClick);
  $('#qaDns').addEventListener('click', () => call('flush_dns', {}, t('toast.dns')).catch(() => {}));
  $('#powerPlan').addEventListener('change', (e) =>
    call('set_power_plan', { guid: e.target.value }, t('toast.power', { name: e.target.selectedOptions[0].textContent })).catch(loadPowerPlans)
  );

  bindPerfHover();
  bindSparkHover();
  bindHeatHover();
  window.addEventListener('resize', () => { if (S.page === 'overview' && S.snap) renderOverview(S.snap); });

  // proses
  const body = $('#procBody');
  body.addEventListener('pointerdown', () => (S.pointerBusy = Date.now()));
  body.addEventListener('click', onProcClick);
  $('#procSearch').addEventListener('input', (e) => { S.procQuery = e.target.value.trim(); S.pointerBusy = 0; renderProcesses(S.snap); });
  $$('#procTable th[data-sort]').forEach((th) =>
    th.addEventListener('click', () => {
      S.procSort = th.dataset.sort;
      $$('#procTable th').forEach((x) => x.classList.toggle('sorted', x === th));
      S.pointerBusy = 0;
      if (S.snap) renderProcesses(S.snap);
    })
  );

  // guard
  $('#guardEnabled').addEventListener('change', (e) => { S.settings.guardEnabled = e.target.checked; renderGuardChip(); saveSettingsSoon(); });
  $('#autoOpt').addEventListener('change', (e) => { S.settings.autoOptimize = e.target.checked; saveSettingsSoon(); });
  $('#protectFg').addEventListener('change', (e) => { S.settings.protectForeground = e.target.checked; saveSettingsSoon(); });
  $('#autoThr').addEventListener('input', (e) => {
    S.settings.autoThreshold = Number(e.target.value);
    $('#autoThrVal').textContent = `${e.target.value}%`;
    saveSettingsSoon();
  });
  $('#addRule').addEventListener('click', () => {
    S.settings.rules.push({ id: `r${Date.now().toString(36)}`, process: '', limitMb: 2048, action: 'trim_eco', enabled: true });
    renderRules();
    const inputs = $$('#rulesList input[data-f="process"]');
    inputs[inputs.length - 1]?.focus();
  });
  $('#rulesList').addEventListener('input', onRuleInput);
  $('#rulesList').addEventListener('change', (e) => {
    if (e.target.dataset.f === 'process') {
      e.target.value = normName(e.target.value);
      onRuleInput(e);
    }
  });
  $('#rulesList').addEventListener('click', (e) => {
    const del = e.target.closest('[data-del]');
    if (!del) return;
    const id = del.closest('.rule').dataset.id;
    S.settings.rules = S.settings.rules.filter((r) => r.id !== id);
    renderRules();
    saveSettingsSoon();
  });
  $('#clearLog').addEventListener('click', async () => { await invoke('clear_guard_log'); S.log = []; renderLog(); });

  // cleanup
  $('#btnScan').addEventListener('click', scanCleanup);
  $('#btnClean').addEventListener('click', runCleanup);
  $('#cleanList').addEventListener('change', (e) => {
    const id = e.target.dataset.id;
    if (!id) return;
    e.target.checked ? S.cleanSel.add(id) : S.cleanSel.delete(id);
    renderCleanup();
  });

  // diagnosa
  $('#evSeg').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    S.evFilter = b.dataset.k;
    $$('#evSeg button').forEach((x) => x.classList.toggle('active', x === b));
    renderEvents();
  });
  $('#btRefresh').addEventListener('click', loadBattery);
  $('#lkList').addEventListener('click', onLeakClick);
  $('#clearEvents').addEventListener('click', async () => {
    if (!confirm(t('ev.confirmClear'))) return;
    await invoke('clear_events');
    S.events = [];
    renderEvents();
    updateDiagBadge();
  });

  // analisis ruang
  $('#cleanMode').addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (b) setCleanMode(b.dataset.mode);
  });
  $('#spaceScan').addEventListener('click', spaceScan);
  $('#spaceAdmin').addEventListener('click', () => call('restart_as_admin', {}).catch(() => {}));
  $('#spaceCrumbs').addEventListener('click', (e) => {
    const b = e.target.closest('[data-path]');
    if (b && !b.disabled) spaceOpen(b.dataset.path);
  });
  $('#spaceList').addEventListener('click', (e) => {
    const row = e.target.closest('.sp-row');
    if (!row) return;
    const entry = S.space.entries.find((x) => x.path === row.dataset.path);
    const act = e.target.closest('[data-sact]')?.dataset.sact;
    if (act === 'open') call(entry.dir ? 'open_folder' : 'open_location', { path: entry.path }).catch(() => {});
    else if (act === 'del') spaceDelete(entry.path, entry.name, entry.size);
    else if (entry?.dir) spaceOpen(entry.path);
  });
  $('#spaceBig').addEventListener('click', (e) => {
    const row = e.target.closest('.big-row');
    const act = e.target.closest('[data-bact]')?.dataset.bact;
    if (!row || !act) return;
    const b = S.space.summary.big.find((x) => x.path === row.dataset.path);
    if (act === 'loc') call('open_location', { path: b.path }).catch(() => {});
    else spaceDelete(b.path, b.name, b.size);
  });
  $('#spaceInsights').addEventListener('click', onInsightClick);

  // startup
  $('#btnStartupRefresh').addEventListener('click', loadStartup);
  $('#startupBody').addEventListener('change', async (e) => {
    const id = e.target.dataset.sid;
    if (!id) return;
    const on = e.target.checked;
    try {
      await call('set_startup', { id, enabled: on }, t(on ? 'su.on' : 'su.off'));
      const item = S.startup.find((i) => i.id === id);
      if (item) item.enabled = on;
    } catch (_) {
      e.target.checked = !on;
    }
  });

  // settings
  $('#setTray').addEventListener('change', (e) => { S.settings.closeToTray = e.target.checked; saveSettingsSoon(); });
  $('#setAutostart').addEventListener('change', (e) => { S.settings.startWithWindows = e.target.checked; saveSettingsSoon(); });
  $('#setNotify').addEventListener('change', (e) => { S.settings.notify = e.target.checked; saveSettingsSoon(); });
  $('#setRefresh').addEventListener('change', (e) => { S.settings.refreshMs = Number(e.target.value); saveSettingsSoon(); });
  $('#btnAdmin').addEventListener('click', () => call('restart_as_admin', {}).catch(() => {}));
}

async function main() {
  hydrateIcons();
  const [info, settings, log, hist, events, leaks] = await Promise.all([
    invoke('get_info'),
    invoke('get_settings'),
    invoke('get_guard_log'),
    invoke('get_history'),
    invoke('get_events'),
    invoke('get_leaks'),
  ]);
  S.events = events;
  S.leaks = leaks;
  S.settings = settings;
  applyTheme();
  applyLang();
  applyInfo(info);
  S.log = log;
  for (const p of hist) {
    for (const k of ['cpu', 'mem', 'gpu', 'rx', 'tx', 'dr', 'dw', 'pg', 'ts', 'cores']) S.hist[k].push(p[k] ?? 0);
  }
  wire();
  bindSettingsForm();
  renderGuardChip();

  await listen('snapshot', (e) => onSnapshot(e.payload));
  await listen('guard-log', (e) => {
    S.log.unshift(e.payload);
    S.log.length = Math.min(S.log.length, 300);
    if (S.page === 'guard') renderLog();
  });
  await listen('lag-event', (e) => {
    const ev = e.payload;
    const i = S.events.findIndex((x) => x.id === ev.id && x.kind === ev.kind);
    if (i >= 0) S.events[i] = ev;
    else S.events.unshift(ev);
    updateDiagBadge();
    if (S.page === 'diag') renderEvents();
  });
  await listen('leaks', (e) => {
    S.leaks = e.payload;
    updateDiagBadge();
    if (S.page === 'diag') renderLeaks();
  });
  await listen('space-progress', (e) => {
    S.space.progress = e.payload;
    if (S.page === 'cleanup' && S.cleanMode === 'space' && S.space.busy) renderSpace();
  });
  updateDiagBadge();
  const snap = await invoke('get_snapshot');
  if (snap) onSnapshot(snap);
  loadPowerPlans();
}

main().catch((e) => toast(t('err.boot', { e }), true));
