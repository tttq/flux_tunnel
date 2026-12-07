/* 仪表盘 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  function trendChart(trend) {
    const points = Array.isArray(trend) ? trend : [];
    const latencies = points.map((p) => p.latency).filter((v) => v !== null && v !== undefined);
    const downloads = points.map((p) => p.download).filter((v) => v !== null && v !== undefined);
    if (!latencies.length && !downloads.length) {
      return '<div class="chart-empty">暂无近 7 天测速数据，执行一次测速后即可查看趋势</div>';
    }

    const width = 760;
    const height = 222;
    const pad = { left: 44, right: 44, top: 16, bottom: 26 };
    const innerW = width - pad.left - pad.right;
    const innerH = height - pad.top - pad.bottom;
    const maxLatency = Math.max(100, Math.ceil(Math.max.apply(null, latencies.concat([1])) / 50) * 50);
    const maxDownload = Math.max(20, Math.ceil(Math.max.apply(null, downloads.concat([1])) / 20) * 20);

    const xAt = (index) => pad.left + (points.length <= 1 ? innerW / 2 : (innerW * index) / (points.length - 1));
    const yLatency = (value) => pad.top + innerH - (Math.min(value, maxLatency) / maxLatency) * innerH;
    const yDownload = (value) => pad.top + innerH - (Math.min(value, maxDownload) / maxDownload) * innerH;

    let grid = '';
    for (let i = 0; i <= 4; i++) {
      const y = pad.top + (innerH * i) / 4;
      const latLabel = Math.round(maxLatency - (maxLatency * i) / 4);
      const downLabel = Math.round(maxDownload - (maxDownload * i) / 4);
      grid += '<line class="chart-grid-line" x1="' + pad.left + '" y1="' + y.toFixed(1) + '" x2="' + (width - pad.right) + '" y2="' + y.toFixed(1) + '"/>';
      grid += '<text class="chart-axis-label" x="' + (pad.left - 8) + '" y="' + (y + 3).toFixed(1) + '" text-anchor="end">' + latLabel + '</text>';
      grid += '<text class="chart-axis-label" x="' + (width - pad.right + 8) + '" y="' + (y + 3).toFixed(1) + '" text-anchor="start">' + downLabel + '</text>';
    }

    const valid = points.map((p, index) => ({ p, index })).filter(({ p }) => p.latency !== null && p.latency !== undefined);
    let latencyPath = '';
    if (valid.length) {
      latencyPath = valid.map(({ p, index }, i) => (i === 0 ? 'M' : 'L') + xAt(index).toFixed(1) + ' ' + yLatency(p.latency).toFixed(1)).join(' ');
    }
    const areaPath = valid.length
      ? latencyPath + ' L' + xAt(valid[valid.length - 1].index).toFixed(1) + ' ' + (pad.top + innerH) +
        ' L' + xAt(valid[0].index).toFixed(1) + ' ' + (pad.top + innerH) + ' Z'
      : '';

    const downloadValid = points.map((p, index) => ({ p, index })).filter(({ p }) => p.download !== null && p.download !== undefined);
    const downloadPath = downloadValid.length
      ? downloadValid.map(({ p, index }, i) => (i === 0 ? 'M' : 'L') + xAt(index).toFixed(1) + ' ' + yDownload(p.download).toFixed(1)).join(' ')
      : '';

    let dots = '';
    valid.forEach(({ p, index }) => {
      dots += '<circle cx="' + xAt(index).toFixed(1) + '" cy="' + yLatency(p.latency).toFixed(1) + '" r="3.4" fill="#f6821f" stroke="var(--panel)" stroke-width="1.6">' +
        '<title>' + CFT.escape(p.date + ' · ' + CFT.fmt.ms(p.latency) + ' · ' + (p.runs || 0) + ' 次测速') + '</title></circle>';
    });

    const labels = points.map((p, index) =>
      '<text class="chart-axis-label" x="' + xAt(index).toFixed(1) + '" y="' + (height - 8) + '" text-anchor="middle">' + CFT.escape(p.date) + '</text>'
    ).join('');

    return '<div class="chart-wrap"><svg class="chart-svg" viewBox="0 0 ' + width + ' ' + height + '" preserveAspectRatio="none" role="img" aria-label="近 7 天延迟与下载趋势">' +
      '<defs><linearGradient id="latencyArea" x1="0" y1="0" x2="0" y2="1">' +
        '<stop offset="0%" stop-color="#f6821f" stop-opacity="0.22"/>' +
        '<stop offset="100%" stop-color="#f6821f" stop-opacity="0"/>' +
      '</linearGradient></defs>' +
      grid +
      (areaPath ? '<path d="' + areaPath + '" fill="url(#latencyArea)"/>' : '') +
      (latencyPath ? '<path d="' + latencyPath + '" fill="none" stroke="#f6821f" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>' : '') +
      (downloadPath ? '<path d="' + downloadPath + '" fill="none" stroke="#5aa2ff" stroke-width="1.8" stroke-dasharray="5 4" stroke-linecap="round"/>' : '') +
      dots + labels +
    '</svg></div>';
  }

  function topNodesTable(nodes) {
    if (!nodes || !nodes.length) {
      return CFT.empty('暂无测速节点', '在「域名路由跳点测试」中执行一次测速，即可得到按延迟与下载排序的节点列表', 'gauge');
    }
    const rows = nodes.map((node, index) => {
      const rank = index + 1;
      return '<tr class="rank-row ' + (rank === 1 ? 'rank-row--first' : '') + '">' +
        '<td><span class="rank-badge ' + (rank === 1 ? 'rank-badge--1' : (rank === 2 ? 'rank-badge--2' : (rank === 3 ? 'rank-badge--3' : ''))) + '">' + rank + '</span></td>' +
        '<td><span class="cell-mono">' + CFT.escape(node.ip) + '</span></td>' +
        '<td><span class="topcoat-badge topcoat-badge--info">' + CFT.escape(node.location || node.region || '未知') + '</span></td>' +
        '<td class="' + CFT.latencyClass(node.latency_avg) + ' cell-strong">' + CFT.fmt.ms(node.latency_avg) + '</td>' +
        '<td>' + (node.loss_rate > 0 ? '<span style="color:var(--red)">' + CFT.fmt.pct(node.loss_rate, 1) + '</span>' : '<span class="muted">0%</span>') + '</td>' +
        '<td class="speed-cell">' + (node.download_mbps ? '<strong>' + Number(node.download_mbps).toFixed(1) + '</strong> Mbps' : '<span class="muted">—</span>') + '</td>' +
      '</tr>';
    }).join('');
    return '<div class="topcoat-table-wrap"><table class="topcoat-table">' +
      '<thead><tr><th style="width:56px;">排名</th><th>IP 地址</th><th>地区</th><th>平均延迟</th><th>丢包</th><th>下载速度</th></tr></thead>' +
      '<tbody>' + rows + '</tbody></table></div>';
  }

  function statsHtml(data) {
    const best = data.best_node;
    const tunnel = data.tunnel || {};
    const tunnelMeta = CFT.tunnelMeta(tunnel);
    const dns = data.dns || {};
    const schedule = data.schedule || {};

    let dnsValue = '待更新';
    let dnsMeta = '等待首次测速与 DNS 更新';
    let dnsTone = 'muted';
    if (!dns.token_set) {
      dnsValue = '未配置';
      dnsMeta = '配置 API Token 后可管理解析';
    } else if (dns.status === 'error') {
      dnsValue = '更新异常';
      dnsMeta = dns.last_change ? '最近一次更新失败，请查看日志' : 'Cloudflare API 返回异常';
      dnsTone = 'danger';
    } else if (dns.status === 'ok') {
      dnsValue = '已生效';
      dnsMeta = CFT.fmt.num(dns.verified_count || 0) + ' / ' + CFT.fmt.num(dns.auto_count || 0) + ' 个域名 · ' + CFT.fmt.num(dns.zone_count || 0) + ' 个 Zone';
      dnsTone = 'success';
    } else if (!dns.auto_count) {
      dnsValue = '未启用';
      dnsMeta = '尚未添加自动 DNS 域名';
    } else {
      dnsMeta = CFT.fmt.num(dns.auto_count || 0) + ' 个域名等待写入解析';
    }

    const nextText = !schedule.enabled
      ? '已停用'
      : (data.speedtest_running ? '测速中' : (schedule.speedtest_next ? CFT.fmt.relative(schedule.speedtest_next) : '待计算'));
    const nextMeta = !schedule.enabled
      ? '定时调度已关闭，可在系统设置开启'
      : (schedule.speedtest_next ? CFT.fmt.time(schedule.speedtest_next) : '等待调度器计算下一次时间');

    return '' +
      '<div class="stat-card">' +
        '<div class="stat-icon stat-icon--green">' + CFT.icon('activity') + '</div>' +
        '<div class="stat-label">当前最优节点</div>' +
        '<div class="stat-value stat-value--mono" style="font-size:17px;">' + (best ? CFT.escape(best.ip) : '—') + '</div>' +
        '<div class="stat-meta">' + (best
          ? '<span class="topcoat-badge topcoat-badge--info" style="height:18px;">' + CFT.escape(best.location || best.region || '未知') + '</span><span class="good">' + CFT.fmt.ms(best.latency_avg) + '</span>'
          : '<span>尚未执行测速</span>') + '</div>' +
      '</div>' +
      '<div class="stat-card">' +
        '<div class="stat-icon stat-icon--purple">' + CFT.icon('cloud') + '</div>' +
        '<div class="stat-label">隧道运行状态</div>' +
        '<div class="stat-value stat-value--sm" style="display:flex;align-items:center;gap:8px;"><span class="topcoat-status-dot ' + tunnelMeta.dot + '"></span>' + tunnelMeta.label + '</div>' +
        '<div class="stat-meta">' + (tunnel.running
          ? '<span class="good">' + CFT.fmt.num(tunnel.connections || 0) + ' 条连接</span><span>·</span><span>已运行 ' + CFT.fmt.duration(tunnel.uptime_secs || 0) + '</span>'
          : '<span>' + (tunnel.token_set ? 'Token 已配置，等待启动' : '尚未配置隧道 Token') + '</span>') + '</div>' +
      '</div>' +
      '<div class="stat-card">' +
        '<div class="stat-icon stat-icon--blue">' + CFT.icon('shield') + '</div>' +
        '<div class="stat-label">DNS 生效状态</div>' +
        '<div class="stat-value stat-value--sm" style="display:flex;align-items:center;gap:8px;">' +
          '<span class="topcoat-status-dot ' + (dnsTone === 'success' ? 'topcoat-status-dot--ok' : (dnsTone === 'danger' ? 'topcoat-status-dot--error' : 'topcoat-status-dot--warn')) + '"></span>' + dnsValue +
        '</div>' +
        '<div class="stat-meta"><span>' + CFT.escape(dnsMeta) + '</span></div>' +
      '</div>' +
      '<div class="stat-card">' +
        '<div class="stat-icon stat-icon--accent">' + CFT.icon('clock') + '</div>' +
        '<div class="stat-label">下次测速时间</div>' +
        '<div class="stat-value stat-value--sm">' + CFT.escape(nextText) + '</div>' +
        '<div class="stat-meta"><span>' + CFT.escape(nextMeta) + '</span></div>' +
      '</div>';
  }

  function saasCard(data) {
    const saas = data.saas || {};
    if (!saas.public_hostname && (saas.phase === 'draft' || !saas.phase)) {
      return '<div class="topcoat-card">' +
        '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('zap') + 'SaaS 加速</div>' +
          '<a href="#/saas" class="topcoat-button topcoat-button--ghost topcoat-button--sm">配置</a></div>' +
        '<div class="topcoat-card__body"><div class="section-note">尚未配置 Cloudflare for SaaS 回源与优选入口。一键配置会在证书激活后自动切流，不影响现有内网穿透。</div></div></div>';
    }
    const phaseMap = { active: ['已启用', 'ok'], degraded: ['已回退', 'warn'], failed: ['失败', 'error'], failed_staged: ['验证失败', 'error'], applying: ['配置中', 'warn'], waiting_activation: ['等待证书', 'warn'], verifying: ['验证中', 'warn'], interrupted: ['已中断', 'error'] };
    const phase = phaseMap[saas.phase] || [saas.phase || '未配置', 'warn'];
    return '<div class="topcoat-card">' +
      '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('zap') + 'SaaS 加速</div>' +
        '<a href="#/saas" class="topcoat-button topcoat-button--ghost topcoat-button--sm">管理</a></div>' +
      '<div class="topcoat-card__body">' +
        '<div class="row between" style="align-items:center;">' +
          '<div><div class="mono" style="font-size:14px;color:var(--text);">' + CFT.escape(saas.public_hostname || '—') + '</div>' +
            '<div class="fs-11 muted" style="margin-top:4px;">' + CFT.escape(saas.acceleration || '未设置加速入口') + '</div></div>' +
          '<span class="topcoat-status-dot topcoat-status-dot--' + phase[1] + '" title="' + CFT.escape(phase[0]) + '"></span>' +
        '</div>' +
        '<div class="info-pairs mt-16">' +
          '<div><div class="info-pair__label">状态</div><div class="info-pair__value">' + CFT.escape(phase[0]) + '</div></div>' +
          '<div><div class="info-pair__label">Custom Hostname</div><div class="info-pair__value mono">' + CFT.escape(saas.custom_hostname_status || '—') + '</div></div>' +
          '<div><div class="info-pair__label">SSL</div><div class="info-pair__value mono">' + CFT.escape(saas.ssl_status || '—') + '</div></div>' +
          '<div><div class="info-pair__label">下次刷新</div><div class="info-pair__value">' + (saas.next_refresh_at ? CFT.fmt.relative(saas.next_refresh_at) : '未开启') + '</div></div>' +
        '</div>' +
      '</div></div>';
  }

  function tunnelCard(data) {
    const tunnel = data.tunnel || {};
    const meta = CFT.tunnelMeta(tunnel);
    const tone = meta.tone === 'success' ? 'ok' : (meta.tone === 'warn' ? 'warn' : (meta.tone === 'danger' ? 'error' : ''));
    const edges = (tunnel.connected_edges && tunnel.connected_edges.length) ? tunnel.connected_edges : (tunnel.edges || []);
    return '<div class="topcoat-card">' +
      '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('cloud') + '隧道概览</div>' +
        '<a href="#/tunnel" class="topcoat-button topcoat-button--ghost topcoat-button--sm">管理</a></div>' +
      '<div class="topcoat-card__body">' +
        '<div class="tunnel-status-main">' +
          '<div class="tunnel-indicator tunnel-indicator--' + tone + '">' + CFT.icon('cloud') + '</div>' +
          '<div style="flex:1;min-width:0;">' +
            '<div class="tunnel-state"><span class="topcoat-status-dot ' + meta.dot + '"></span>' + meta.label + '</div>' +
            '<div class="tunnel-state-sub">' + (tunnel.running
              ? '已连接 ' + CFT.fmt.num(tunnel.connections || 0) + ' 条 · 协议 ' + CFT.escape((tunnel.protocol || 'http2').toUpperCase())
              : (tunnel.token_set ? 'Token 已配置，可手动启动隧道' : '尚未配置隧道 Token')) + '</div>' +
          '</div>' +
          '<div class="text-right"><div class="fs-11 muted">请求总数</div><div class="mono" style="font-size:14px;color:var(--text);">' + (tunnel.requests_total !== null && tunnel.requests_total !== undefined ? CFT.fmt.num(tunnel.requests_total) : '—') + '</div></div>' +
        '</div>' +
        (tunnel.last_error ? '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') + '<span>' + CFT.escape(tunnel.last_error) + '</span></div>' : '') +
        '<div class="info-pairs mt-16">' +
          '<div><div class="info-pair__label">运行时长</div><div class="info-pair__value">' + (tunnel.running ? CFT.fmt.duration(tunnel.uptime_secs) : '—') + '</div></div>' +
          '<div><div class="info-pair__label">重启次数</div><div class="info-pair__value">' + CFT.fmt.num(tunnel.restarts || 0) + ' 次</div></div>' +
          '<div><div class="info-pair__label">cloudflared</div><div class="info-pair__value mono">' + (tunnel.binary_version || '未安装') + '</div></div>' +
          '<div><div class="info-pair__label">边缘节点</div><div class="info-pair__value mono">' + (edges.length ? CFT.escape(edges.join(', ')) : '自动选择') + '</div></div>' +
        '</div>' +
      '</div></div>';
  }

  function logsCard(data) {
    const logs = data.recent_logs || [];
    const items = logs.length
      ? logs.map((log) => '<div class="mini-list__item">' +
          '<span class="mini-list__time">' + CFT.escape(CFT.fmt.shortTime(log.time)) + '</span>' +
          '<span class="mini-list__text">' + CFT.escape(log.message) + '</span>' +
          '<span class="topcoat-badge topcoat-badge--' + (log.level === 'error' ? 'danger' : (log.level === 'warn' ? 'warn' : 'muted')) + '" style="height:17px;font-size:10px;">' + CFT.escape(String(log.level || '').toUpperCase()) + '</span>' +
        '</div>').join('')
      : CFT.empty('暂无系统日志', '', 'terminal');
    return '<div class="topcoat-card">' +
      '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('terminal') + '最近动态</div>' +
        '<a href="#/logs" class="topcoat-button topcoat-button--ghost topcoat-button--sm">全部日志</a></div>' +
      '<div class="topcoat-card__body" style="padding-top:6px;padding-bottom:8px;"><div class="mini-list">' + items + '</div></div></div>';
  }

  function scheduleText(data) {
    const schedule = data.schedule || {};
    if (!schedule.enabled) return '调度已停用';
    if (data.speedtest_running) return '测速进行中…';
    return schedule.speedtest_next ? '下次自动测速 ' + CFT.fmt.relative(schedule.speedtest_next) : '等待调度计算';
  }

  window.Views.dashboard = {
    async render(container, ctx) {
      let disposed = false;
      let timer = null;

      container.innerHTML =
        '<div class="page" id="dashboard-page">' +
          '<div class="page-header">' +
            '<div>' +
              '<div class="page-title-row"><h1 class="page-title">仪表盘</h1><span class="topcoat-badge topcoat-badge--success" id="dash-live"><span class="dot"></span>实时</span></div>' +
              '<div class="page-subtitle">Cloudflare 边缘优选、DNS 自动更新与隧道运行状态总览</div>' +
            '</div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
              '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="run" type="button">' + CFT.icon('play') + '立即测速</button>' +
            '</div>' +
          '</div>' +
          '<div id="dash-body">' + CFT.loading('正在汇总运行数据…') + '</div>' +
        '</div>';

      const root = container.querySelector('#dashboard-page');
      const body = container.querySelector('#dash-body');

      async function startRun() {
        const buttons = root.querySelectorAll('[data-act="run"]');
        buttons.forEach((b) => CFT.setBusy(b, true, '启动中…'));
        try {
          await api.speedtest.run({});
          CFT.toast('测速任务已启动，正在并发探测边缘节点', 'success');
          await load(false);
          await pollRun();
        } catch (error) {
          CFT.toast(error.message, 'error');
        } finally {
          buttons.forEach((b) => CFT.setBusy(b, false));
        }
      }

      async function pollRun() {
        while (!disposed) {
          await CFT.sleep(1800);
          if (disposed) return;
          let status;
          try {
            status = await api.speedtest.status();
          } catch (error) {
            return;
          }
          const bar = root.querySelector('#dash-run-progress');
          if (bar) {
            const pct = status.total ? Math.round((status.done / status.total) * 100) : 5;
            bar.querySelector('.topcoat-progress__bar').style.width = pct + '%';
            const label = bar.querySelector('[data-run-label]');
            if (label) label.textContent = status.running
              ? (status.stage || '测速中') + ' · ' + (status.domain || '') + ' · ' + status.done + '/' + status.total
              : '测速完成，正在刷新数据…';
          }
          if (!status.running) break;
        }
        if (!disposed) {
          await load(false);
          CFT.toast('测速完成，仪表盘数据已更新', 'success');
        }
      }

      async function applyAllDns() {
        const confirmed = await CFT.confirm({
          title: '更新全部 DNS 解析',
          message: '将按每个域名的最新测速结果，写入最优 Cloudflare 边缘 IP，并强制开启代理（橙云）。是否继续？',
          confirmText: '开始更新'
        });
        if (!confirmed) return;
        const button = root.querySelector('[data-act="dns-all"]');
        CFT.setBusy(button, true, '更新中…');
        try {
          const result = await api.dns.applyAll();
          if (result.errors && result.errors.length) {
            CFT.toast(result.message + '，' + result.errors.length + ' 个失败：' + result.errors[0], 'warn', 7000);
          } else {
            CFT.toast(result.message || 'DNS 已更新', 'success');
          }
          await load(false);
        } catch (error) {
          CFT.toast(error.message, 'error');
        } finally {
          CFT.setBusy(button, false);
        }
      }

      async function restartTunnel() {
        const confirmed = await CFT.confirm({
          title: '重启隧道',
          message: '将重新启动 cloudflared 进程，期间通过隧道的访问会短暂中断。是否继续？',
          confirmText: '重启隧道'
        });
        if (!confirmed) return;
        const button = root.querySelector('[data-act="restart"]');
        CFT.setBusy(button, true, '重启中…');
        try {
          await api.tunnel.restart();
          CFT.toast('隧道已重启', 'success');
          if (window.CFTApp) window.CFTApp.refreshGlobalStatus();
          await load(false);
        } catch (error) {
          CFT.toast(error.message, 'error', 7000);
        } finally {
          CFT.setBusy(button, false);
        }
      }

      root.addEventListener('click', (event) => {
        const button = event.target.closest('[data-act]');
        if (!button || !root.contains(button)) return;
        const action = button.dataset.act;
        if (action === 'refresh') {
          button.classList.add('topcoat-button--loading');
          load(false).finally(() => button.classList.remove('topcoat-button--loading'));
        } else if (action === 'run') {
          startRun();
        } else if (action === 'dns-all') {
          applyAllDns();
        } else if (action === 'restart') {
          restartTunnel();
        }
      });

      async function load(initial) {
        let data;
        try {
          data = await api.dashboard.overview();
        } catch (error) {
          if (initial) {
            body.innerHTML = CFT.empty('仪表盘加载失败', error.message, 'alert');
          }
          return;
        }
        if (disposed) return;
        const running = !!data.speedtest_running;
        const progress = data.progress || {};
        const pct = progress.total ? Math.round((progress.done / progress.total) * 100) : 0;
        const latest = data.latest_run;

        body.innerHTML =
          (running
            ? '<div class="quick-strip" id="dash-run-progress" style="margin-top:0;margin-bottom:14px;">' +
                '<span class="topcoat-spinner"></span>' +
                '<span data-run-label style="min-width:220px;">' + CFT.escape((progress.stage || '测速中') + ' · ' + (progress.domain || '') + ' · ' + (progress.done || 0) + '/' + (progress.total || 0)) + '</span>' +
                '<div class="topcoat-progress" style="max-width:420px;"><div class="topcoat-progress__bar" style="width:' + pct + '%;"></div></div>' +
                '<span class="mono muted">' + pct + '%</span>' +
              '</div>'
            : '') +
          '<div class="stat-grid">' + statsHtml(data) + '</div>' +
          '<div class="quick-strip">' +
            '<span class="quick-strip__label">快捷操作</span>' +
            '<button class="topcoat-button topcoat-button--sm" data-act="run" type="button">' + CFT.icon('play') + '立即测速</button>' +
            '<div class="quick-strip__sep"></div>' +
            '<button class="topcoat-button topcoat-button--sm" data-act="dns-all" type="button">' + CFT.icon('globe') + '同步 DNS</button>' +
            '<div class="quick-strip__sep"></div>' +
            '<button class="topcoat-button topcoat-button--sm" data-act="restart" type="button">' + CFT.icon('restart') + '重启隧道</button>' +
            '<div class="flex-1"></div>' +
            '<span class="muted fs-11" style="display:flex;align-items:center;gap:6px;">' + CFT.icon('clock', 'inline-icon') + CFT.escape(scheduleText(data)) + '</span>' +
          '</div>' +
          '<div class="dash-grid">' +
            '<div class="dash-col">' +
              '<div class="topcoat-card">' +
                '<div class="topcoat-card__header">' +
                  '<div class="topcoat-card__title">' + CFT.icon('activity') + '延迟与下载趋势<span class="topcoat-card__subtitle">近 7 天</span></div>' +
                  '<div class="chart-legend">' +
                    '<span class="chart-legend__item"><span class="chart-legend__swatch" style="background:#f6821f;"></span>平均延迟 (ms)</span>' +
                    '<span class="chart-legend__item"><span class="chart-legend__swatch" style="background:#5aa2ff;"></span>下载 (Mbps)</span>' +
                  '</div>' +
                '</div>' +
                '<div class="topcoat-card__body" style="padding:12px 14px 8px;">' + trendChart(data.trend) + '</div>' +
              '</div>' +
              '<div class="topcoat-card">' +
                '<div class="topcoat-card__header">' +
                  '<div class="topcoat-card__title">' + CFT.icon('list') + '最优节点 Top 5' +
                    (latest ? '<span class="topcoat-card__subtitle">' + CFT.escape(latest.domain) + ' · ' + CFT.fmt.relative(latest.finished_at) + '</span>' : '') +
                  '</div>' +
                  '<a href="#/speedtest" class="topcoat-button topcoat-button--ghost topcoat-button--sm">查看全部</a>' +
                '</div>' +
                '<div class="topcoat-card__body topcoat-card__body--flush">' + topNodesTable(data.top_nodes) + '</div>' +
                (latest && latest.warning ? '<div class="topcoat-card__footer" style="padding:9px 16px;"><div class="warning-banner" style="margin-top:0;">' + CFT.icon('alert') + '<span>' + CFT.escape(latest.warning) + '</span></div></div>' : '') +
              '</div>' +
            '</div>' +
            '<div class="dash-col">' +
              tunnelCard(data) +
              saasCard(data) +
              logsCard(data) +
            '</div>' +
          '</div>';

        const live = root.querySelector('#dash-live');
        if (live) {
          const tunnelMeta = CFT.tunnelMeta(data.tunnel || {});
          live.className = 'topcoat-badge topcoat-badge--' + (tunnelMeta.tone === 'success' ? 'success' : (tunnelMeta.tone === 'warn' ? 'warn' : 'muted'));
          live.innerHTML = '<span class="dot"></span>' + tunnelMeta.label;
        }
        const progressBar = root.querySelector('#dash-run-progress .topcoat-progress__bar');
        if (progressBar && running) progressBar.style.width = pct + '%';
      }

      await load(true);
      timer = setInterval(() => {
        if (!document.hidden && !disposed) load(false);
      }, 30000);

      return function cleanup() {
        disposed = true;
        clearInterval(timer);
      };
    }
  };
})();
