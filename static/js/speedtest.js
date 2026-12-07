/* 域名路由跳点测试 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  function triggerDownload(url) {
    const link = document.createElement('a');
    link.href = url;
    link.download = '';
    document.body.appendChild(link);
    link.click();
    link.remove();
  }

  function sortNodes(nodes, key, asc) {
    const list = (nodes || []).slice();
    list.sort((a, b) => {
      let left = a[key];
      let right = b[key];
      if (key === 'download_mbps') {
        left = left === null || left === undefined ? -1 : left;
        right = right === null || right === undefined ? -1 : right;
      }
      if (typeof left === 'string' || typeof right === 'string') {
        const result = String(left || '').localeCompare(String(right || ''));
        return asc ? result : -result;
      }
      const result = (Number(left) || 0) - (Number(right) || 0);
      return asc ? result : -result;
    });
    return list;
  }

  function nodeTable(run, sortKey, sortAsc) {
    if (!run || !run.nodes || !run.nodes.length) {
      return CFT.empty('暂无节点数据', '点击右上角「节点测速」解析域名并探测 Cloudflare 边缘节点', 'gauge');
    }
    const nodes = sortNodes(run.nodes, sortKey || 'rank', sortAsc !== false);
    const header = (key, label, width) =>
      '<th class="sortable ' + (sortKey === key ? (sortAsc ? 'sort-asc' : 'sort-desc') : '') + '" data-sort="' + key + '"' + (width ? ' style="width:' + width + '"' : '') + '>' + label + '</th>';
    const rows = nodes.map((node) => {
      const rank = node.rank || 0;
      return '<tr class="rank-row ' + (rank === 1 ? 'rank-row--first' : '') + '">' +
        '<td><span class="rank-badge ' + (rank === 1 ? 'rank-badge--1' : (rank === 2 ? 'rank-badge--2' : (rank === 3 ? 'rank-badge--3' : ''))) + '">' + rank + '</span></td>' +
        '<td><div class="ip-cell"><span class="cell-mono">' + CFT.escape(node.ip) + '</span>' +
          '<button class="icon-btn copy-btn" data-copy="' + CFT.escape(node.ip) + '" title="复制 IP" type="button" style="width:24px;height:24px;">' + CFT.icon('copy') + '</button></div></td>' +
        '<td><span class="topcoat-badge topcoat-badge--info">' + CFT.escape(node.location || node.region || '未知') + '</span></td>' +
        '<td class="' + CFT.latencyClass(node.latency_avg) + ' cell-strong">' + CFT.fmt.ms(node.latency_avg) + '</td>' +
        '<td class="mono muted nowrap" style="font-size:11px;">' + CFT.fmt.msNumber(node.latency_min) + '/' + CFT.fmt.msNumber(node.latency_max) + ' ms</td>' +
        '<td>' + (node.loss_rate > 0 ? '<span style="color:var(--red)">' + CFT.fmt.pct(node.loss_rate, 1) + '</span>' : '<span class="muted">0%</span>') + '</td>' +
        '<td class="speed-cell">' + (node.download_mbps !== null && node.download_mbps !== undefined
          ? '<strong>' + Number(node.download_mbps).toFixed(1) + '</strong> Mbps'
          : '<span class="muted">—</span>') + '</td>' +
      '</tr>';
    }).join('');
    return '<div class="topcoat-table-wrap"><table class="topcoat-table">' +
      '<thead><tr>' + header('rank', '排名', '56px') + '<th>IP 地址</th><th style="width:130px;">地区</th>' +
      header('latency_avg', '平均延迟', '110px') + '<th style="width:140px;">最小 / 最大</th>' +
      header('loss_rate', '丢包', '90px') + header('download_mbps', '下载速度', '130px') + '</tr></thead>' +
      '<tbody>' + rows + '</tbody></table></div>';
  }

  window.Views.speedtest = {
    async render(container, ctx) {
      let disposed = false;
      let pollTimer = null;
      let loadToken = 0;
      let completedNotice = false;
      const state = {
        domains: [],
        groups: [],
        selectedId: null,
        latestRun: null,
        history: [],
        viewingHistory: null,
        routeTrace: null,
        routeBusy: false,
        routeError: '',
        running: false,
        progress: null,
        filter: '',
        group: '',
        sortKey: 'rank',
        sortAsc: true
      };

      container.innerHTML =
        '<div class="page" id="speedtest-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">域名路由跳点测试</h1><span class="topcoat-badge topcoat-badge--muted" id="speedtest-count">—</span></div>' +
            '<div class="page-subtitle">从当前设备解析域名并逐跳追踪网络路径，查看每一跳的节点 IP、延迟与可达性；边缘节点测速作为辅助保留</div></div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
              '<button class="topcoat-button topcoat-button--sm" data-act="run-all" type="button">' + CFT.icon('activity') + '<span data-run-label>全部节点测速</span></button>' +
              '<button class="topcoat-button topcoat-button--sm" data-act="add" type="button">' + CFT.icon('plus') + '添加域名</button>' +
              '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="route-trace" type="button">' + CFT.icon('route') + '跳点测试</button>' +
            '</div>' +
          '</div>' +
          '<div class="domain-layout">' +
            '<div class="topcoat-card domain-panel">' +
              '<div class="topcoat-card__header" style="padding:12px 13px;">' +
                '<div class="topcoat-card__title">' + CFT.icon('list') + '域名列表</div>' +
                '<div class="row gap-4">' +
                  '<button class="icon-btn" data-act="import" title="批量导入" type="button">' + CFT.icon('upload') + '</button>' +
                  '<button class="icon-btn" data-act="add" title="添加域名" type="button">' + CFT.icon('plus') + '</button>' +
                '</div>' +
              '</div>' +
              '<div style="padding:10px 11px 6px;display:flex;flex-direction:column;gap:7px;">' +
                '<div class="topcoat-search">' + CFT.icon('search') +
                  '<input class="topcoat-text-input" id="domain-search" type="search" placeholder="搜索域名或分组" autocomplete="off">' +
                '</div>' +
                '<select class="topcoat-select" id="domain-group-filter" style="height:31px;"><option value="">全部分组</option></select>' +
              '</div>' +
              '<div class="domain-list" id="domain-list">' + CFT.loading('加载域名…') + '</div>' +
              '<div class="domain-footer"><span id="domain-footer-count">—</span><span id="domain-footer-status" class="muted">空闲</span></div>' +
            '</div>' +
            '<div id="result-area">' + CFT.loading('加载测速结果…') + '</div>' +
          '</div>' +
        '</div>';

      const root = container.querySelector('#speedtest-page');
      const listEl = root.querySelector('#domain-list');
      const resultEl = root.querySelector('#result-area');
      const searchInput = root.querySelector('#domain-search');
      const groupSelect = root.querySelector('#domain-group-filter');

      function selectedDomain() {
        return state.domains.find((d) => d.id === state.selectedId) || null;
      }

      function filteredDomains() {
        const keyword = state.filter.trim().toLowerCase();
        return state.domains.filter((domain) => {
          if (state.group && domain.group !== state.group) return false;
          if (!keyword) return true;
          return domain.domain.toLowerCase().includes(keyword) || (domain.group || '').toLowerCase().includes(keyword);
        });
      }

      function renderDomainList() {
        const list = filteredDomains();
        if (!state.domains.length) {
          listEl.innerHTML = '<div class="domain-empty">还没有域名<br><button class="topcoat-button topcoat-button--sm mt-8" data-act="add" type="button">' + CFT.icon('plus') + '添加第一个域名</button></div>';
        } else if (!list.length) {
          listEl.innerHTML = '<div class="domain-empty">没有匹配的域名</div>';
        } else {
          listEl.innerHTML = list.map((domain) => {
            const active = domain.id === state.selectedId;
            const latency = domain.latest_latency_ms !== null && domain.latest_latency_ms !== undefined
              ? '<span class="' + CFT.latencyClass(domain.latest_latency_ms) + '">' + CFT.fmt.ms(domain.latest_latency_ms) + '</span>'
              : '<span>未测速</span>';
            return '<div class="domain-item ' + (active ? 'active' : '') + '" data-id="' + CFT.escape(domain.id) + '" role="button" tabindex="0">' +
              '<span class="topcoat-status-dot ' + (domain.enabled ? 'topcoat-status-dot--ok' : '') + '"></span>' +
              '<div class="domain-item__main">' +
                '<div class="domain-item__name" title="' + CFT.escape(domain.domain) + '">' + CFT.escape(domain.domain) + '</div>' +
                '<div class="domain-item__meta"><span>' + CFT.escape(domain.group || '默认') + '</span><span class="dot-sep">·</span>' + latency +
                  (domain.auto_dns ? '<span class="dot-sep">·</span><span style="color:var(--accent);">自动 DNS</span>' : '') +
                '</div>' +
              '</div>' +
              '<label class="topcoat-switch domain-item__action" title="' + (domain.enabled ? '停用域名' : '启用域名') + '" style="transform:scale(.82);">' +
                '<input type="checkbox" data-toggle="' + CFT.escape(domain.id) + '" ' + (domain.enabled ? 'checked' : '') + '>' +
                '<span class="topcoat-switch__track"><span class="topcoat-switch__thumb"></span></span>' +
              '</label>' +
            '</div>';
          }).join('');
        }
        const enabled = state.domains.filter((d) => d.enabled).length;
        root.querySelector('#speedtest-count').textContent = state.domains.length + ' 个域名';
        root.querySelector('#domain-footer-count').textContent = '共 ' + state.domains.length + ' 个 · 启用 ' + enabled + ' 个';
      }

      function renderGroupOptions() {
        const groups = state.groups.slice();
        if (state.group && groups.indexOf(state.group) < 0) groups.push(state.group);
        groupSelect.innerHTML = '<option value="">全部分组</option>' +
          groups.map((g) => '<option value="' + CFT.escape(g) + '"' + (g === state.group ? ' selected' : '') + '>' + CFT.escape(g) + '</option>').join('');
        const label = root.querySelector('[data-run-label]');
        if (label) label.textContent = state.group ? state.group + ' 分组节点测速' : '全部节点测速';
      }

      function routeCard(domain) {
        const trace = state.routeTrace && state.routeTrace.domain === domain.domain ? state.routeTrace : null;
        const hops = trace ? (trace.hops || []) : [];
        let body = '';
        if (state.routeBusy) {
          body = CFT.loading('正在逐跳追踪 ' + domain.domain + '，最多 14 跳…');
        } else if (state.routeError) {
          body = '<div class="warning-banner">' + CFT.icon('alert') + '<span>' + CFT.escape(state.routeError) + '</span></div>';
        } else if (!trace) {
          body = '<div class="section-note">尚未执行跳点测试。点击「开始跳点测试」查看从本机到目标域名的每一跳路径；不会修改 DNS 或测速配置。</div>';
        } else {
          const summary = '<div class="route-summary">' +
            '<div class="route-summary__item"><span>目标 IP</span><strong class="mono">' + CFT.escape((trace.target_ips || []).join(' / ') || '解析失败') + '</strong></div>' +
            '<div class="route-summary__item"><span>跳点数</span><strong>' + hops.length + ' 跳</strong></div>' +
            '<div class="route-summary__item"><span>状态</span><strong class="' + (trace.reached ? 'ok' : 'warn') + '">' + CFT.escape(trace.reached ? '已到达目标' : '未确认到达') + '</strong></div>' +
            '<div class="route-summary__item"><span>工具 / 耗时</span><strong class="mono">' + CFT.escape(trace.tool || '—') + ' · ' + CFT.fmt.msNumber(trace.elapsed_ms) + ' ms</strong></div>' +
            '</div>';
          const rows = hops.map(function (hop) {
            return '<tr class="' + (hop.ip ? '' : 'route-hop--empty') + '">' +
              '<td><span class="rank-badge">' + hop.ttl + '</span></td>' +
              '<td class="mono cell-strong">' + (hop.ip ? CFT.escape(hop.ip) : '<span class="muted">* * * 无响应</span>') + '</td>' +
              '<td class="' + (hop.latency_ms !== null && hop.latency_ms !== undefined ? CFT.latencyClass(hop.latency_ms) : 'muted') + ' cell-strong">' + (hop.latency_ms !== null && hop.latency_ms !== undefined ? CFT.fmt.ms(hop.latency_ms) : '—') + '</td>' +
              '<td class="route-hop__raw">' + CFT.escape(hop.raw || '') + '</td>' +
            '</tr>';
          }).join('');
          body = summary +
            (trace.ok && hops.length
              ? '<div class="topcoat-table-wrap" style="margin-top:10px;"><table class="topcoat-table route-table"><thead><tr><th style="width:58px;">跳</th><th>节点 IP</th><th style="width:100px;">延迟</th><th>原始响应</th></tr></thead><tbody>' + rows + '</tbody></table></div>'
              : '<div class="warning-banner">' + CFT.icon('alert') + '<span>' + CFT.escape(trace.message || '没有获取到有效跳点') + '</span></div>') +
            '<div class="fs-11 muted mt-8">' + CFT.escape(trace.message || '') + '</div>';
        }
        return '<div class="topcoat-card route-card">' +
          '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('route') + '路由跳点 <span class="count">从本机到 ' + CFT.escape(domain.domain) + '</span></div>' +
            '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="route-trace" type="button"' + (state.routeBusy ? ' disabled' : '') + '>' + CFT.icon('play') + (trace ? '重新追踪' : '开始跳点测试') + '</button></div>' +
          '<div class="topcoat-card__body">' + body + '</div></div>';
      }

      function summaryHtml(run) {
        const best = run && run.best;
        return '<div class="summary-strip">' +
          '<div class="summary-item"><div class="summary-item__label">最优 IP</div><div class="summary-item__value mono">' + (best ? CFT.escape(best.ip) : '—') + '</div></div>' +
          '<div class="summary-item"><div class="summary-item__label">平均延迟</div><div class="summary-item__value ' + (best ? CFT.latencyClass(best.latency_avg) : '') + '">' + (best ? CFT.fmt.ms(best.latency_avg) : '—') + '</div></div>' +
          '<div class="summary-item"><div class="summary-item__label">丢包率</div><div class="summary-item__value">' + (best ? CFT.fmt.pct(best.loss_rate, 1) : '—') + '</div></div>' +
          '<div class="summary-item"><div class="summary-item__label">下载速度</div><div class="summary-item__value">' + (best && best.download_mbps !== null && best.download_mbps !== undefined ? Number(best.download_mbps).toFixed(2) + ' <small>Mbps</small>' : '—') + '</div></div>' +
          '<div class="summary-item"><div class="summary-item__label">参与节点</div><div class="summary-item__value">' + (run ? CFT.fmt.num(run.node_count) : '—') + ' <small>个</small></div></div>' +
        '</div>';
      }

      function runHeader(domain, run) {
        return '<div class="topcoat-card__header" style="align-items:flex-start;flex-wrap:wrap;">' +
          '<div style="min-width:0;">' +
            '<div class="row gap-8 wrap"><span class="result-domain">' + CFT.escape(domain.domain) + '</span>' +
              '<span class="topcoat-badge">' + CFT.escape(domain.group || '默认') + '</span>' +
              (domain.auto_dns ? '<span class="topcoat-badge topcoat-badge--accent">自动 DNS</span>' : '') +
              (state.viewingHistory ? '<span class="topcoat-badge topcoat-badge--warn">历史快照</span>' : '<span class="topcoat-badge topcoat-badge--success">最新结果</span>') +
            '</div>' +
            '<div class="result-domain-meta">' +
              '<span>' + (domain.zone_name ? 'Zone ' + CFT.escape(domain.zone_name) : '未匹配 Zone') + '</span>' +
              '<span class="dot-sep">·</span><span>记录 ' + CFT.escape(domain.record_name || '@') + '</span>' +
              (run ? '<span class="dot-sep">·</span><span>测于 ' + CFT.fmt.time(run.finished_at) + '</span>' : '') +
            '</div>' +
          '</div>' +
          '<div class="page-actions" style="margin-left:auto;">' +
            '<select class="topcoat-select" id="history-select" style="width:186px;height:30px;" title="选择历史测速记录">' +
              '<option value="latest">最新结果</option>' +
              state.history.map((item) => '<option value="' + CFT.escape(item.id) + '"' + (state.viewingHistory && state.viewingHistory.id === item.id ? ' selected' : '') + '>' +
                CFT.fmt.shortTime(item.finished_at) + ' · ' + CFT.fmt.ms(item.best_latency_ms || 0) + '</option>').join('') +
            '</select>' +
            '<button class="topcoat-button topcoat-button--sm" data-act="export" type="button"' + (run ? '' : ' disabled') + '>' + CFT.icon('download') + 'CSV</button>' +
            '<button class="topcoat-button topcoat-button--sm" data-act="edit" type="button">' + CFT.icon('settings') + '设置</button>' +
            '<button class="topcoat-button topcoat-button--sm" data-act="route-trace" type="button">' + CFT.icon('route') + '跳点测试</button>' +
            '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="run" type="button">' + CFT.icon('activity') + '节点测速</button>' +
          '</div>' +
        '</div>';
      }

      function renderResult() {
        const domain = selectedDomain();
        if (!domain) {
          resultEl.innerHTML = '<div class="topcoat-card"><div class="topcoat-card__body">' +
            CFT.empty('请选择域名', state.domains.length ? '从左侧列表选择一个域名查看测速结果' : '先添加一个需要优化的域名，再开始测速', 'globe') +
            (!state.domains.length ? '<div class="text-center mt-8"><button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="add" type="button">' + CFT.icon('plus') + '添加域名</button></div>' : '') +
            '</div></div>';
          return;
        }
        const run = state.viewingHistory || state.latestRun;
        const progress = state.progress;
        const banner = state.running
          ? '<div class="run-progress" id="run-banner" style="border-radius:8px 8px 0 0;">' +
              '<span class="topcoat-spinner"></span>' +
              '<span data-run-label style="min-width:200px;">' + CFT.escape((progress && progress.stage) || '测速进行中') + ' · ' + CFT.escape((progress && progress.domain) || domain.domain) + ' · ' + ((progress && progress.done) || 0) + '/' + ((progress && progress.total) || 0) + '</span>' +
              '<div class="topcoat-progress"><div class="topcoat-progress__bar" style="width:' + ((progress && progress.total) ? Math.round((progress.done / progress.total) * 100) : 4) + '%;"></div></div>' +
            '</div>'
          : '';

        resultEl.innerHTML = routeCard(domain) +
          '<div class="topcoat-card" style="margin-top:14px;">' +
          runHeader(domain, run) +
          '<div class="topcoat-card__body topcoat-card__body--flush">' +
            '<div style="border-bottom:1px solid var(--border-soft);">' +
              banner +
              '<div class="result-hero">' + summaryHtml(run) +
                (run && run.warning ? '<div class="warning-banner">' + CFT.icon('alert') + '<span>' + CFT.escape(run.warning) + '</span></div>' : '') +
                (!run ? '<div class="mt-12 muted fs-12">该域名尚未测速。测速将解析域名的 Cloudflare 边缘 IP，执行 TCP 延迟与下载测试，并按规则生成推荐排序。</div>' : '') +
              '</div>' +
            '</div>' +
            '<div style="padding:12px 14px 4px;display:flex;align-items:center;justify-content:space-between;">' +
              '<div class="fw-500">边缘节点测速 <span class="topcoat-badge topcoat-badge--muted">辅助</span> <span class="muted fs-11" style="font-weight:400;">' + (run ? '按下载降序 → 丢包升序 → 延迟升序' : '') + '</span></div>' +
              (run ? '<span class="muted fs-11">' + CFT.fmt.duration((run.duration_ms || 0) / 1000) + ' · ' + (run.trigger === 'manual' ? '手动' : '调度') + '</span>' : '') +
            '</div>' +
            '<div id="node-table-container">' + nodeTable(run, state.sortKey, state.sortAsc) + '</div>' +
          '</div>' +
        '</div>';
      }

      function updateRunningUI() {
        root.querySelectorAll('[data-act="run"], [data-act="run-all"]').forEach((button) => {
          button.disabled = !!state.running;
        });
        const banner = root.querySelector('#run-banner');
        if (state.running && !banner) {
          renderResult();
          return;
        }
        if (banner) {
          const progress = state.progress || {};
          const label = banner.querySelector('[data-run-label]');
          if (label) {
            label.textContent = (progress.stage || '测速进行中') + ' · ' + (progress.domain || '') + ' · ' + (progress.done || 0) + '/' + (progress.total || 0);
          }
          const bar = banner.querySelector('.topcoat-progress__bar');
          if (bar) bar.style.width = (progress.total ? Math.round((progress.done / progress.total) * 100) : 4) + '%';
        }
        const footer = root.querySelector('#domain-footer-status');
        if (footer) footer.textContent = state.running ? '测速进行中' : '空闲';
      }

      async function refreshStatus() {
        let status;
        try {
          status = await api.speedtest.status();
        } catch (error) {
          return;
        }
        if (disposed) return;
        state.running = !!status.running;
        state.progress = status;
        updateRunningUI();
        if (!status.running) {
          stopPolling();
          if (!completedNotice) {
            completedNotice = true;
            CFT.toast('测速任务已完成', 'success');
          }
          await reloadAll(false);
        }
      }

      function startPolling() {
        if (pollTimer || disposed) return;
        pollTimer = setInterval(refreshStatus, 2000);
      }

      function stopPolling() {
        if (pollTimer) {
          clearInterval(pollTimer);
          pollTimer = null;
        }
      }

      async function reloadAll(keepSelection) {
        const token = ++loadToken;
        let data;
        try {
          data = await api.speedtest.domains();
        } catch (error) {
          if (token === loadToken) listEl.innerHTML = '<div class="domain-empty">' + CFT.escape(error.message) + '</div>';
          return;
        }
        if (token !== loadToken || disposed) return;
        state.domains = data.domains || [];
        state.groups = data.groups || [];
        state.running = !!data.running;
        state.progress = data.progress || null;
        if (!keepSelection || !state.domains.some((d) => d.id === state.selectedId)) {
          const firstEnabled = state.domains.find((d) => d.enabled) || state.domains[0];
          state.selectedId = firstEnabled ? firstEnabled.id : null;
        }
        renderGroupOptions();
        renderDomainList();
        if (state.running) startPolling();
        if (!state.selectedId) {
          renderResult();
          return;
        }
        await loadSelected(token);
        const selected = selectedDomain();
        if (selected && (!state.routeTrace || state.routeTrace.domain !== selected.domain)) {
          traceRoute(selected.id, true);
        }
      }

      async function loadSelected(token) {
        const domainId = state.selectedId;
        if (!domainId) return;
        state.viewingHistory = null;
        try {
          const results = await Promise.all([
            api.speedtest.latest(domainId),
            api.speedtest.history(domainId, 20)
          ]);
          if (disposed || (token && token !== loadToken) || state.selectedId !== domainId) return;
          state.latestRun = results[0];
          state.history = results[1] || [];
          renderResult();
          updateRunningUI();
        } catch (error) {
          if (!disposed) CFT.toast(error.message, 'error');
        }
      }

      async function traceRoute(domainId, silent) {
        const domain = state.domains.find((item) => item.id === domainId) || selectedDomain();
        if (!domain || state.routeBusy) return;
        state.routeBusy = true;
        state.routeError = '';
        renderResult();
        try {
          const trace = await api.speedtest.routeTrace({ domain_id: domain.id });
          if (disposed || state.selectedId !== domain.id) return;
          state.routeTrace = trace;
          if (!silent) CFT.toast(trace.reached ? '路由追踪已到达目标' : '路由追踪完成，目标可能限制探测', trace.reached ? 'success' : 'warn', 5000);
        } catch (error) {
          if (!disposed) {
            state.routeError = error.message;
            if (!silent) CFT.toast(error.message, 'error', 7000);
          }
        } finally {
          state.routeBusy = false;
          if (!disposed && state.selectedId === domain.id) renderResult();
        }
      }

      async function selectDomain(id) {
        if (state.selectedId === id) return;
        state.selectedId = id;
        state.viewingHistory = null;
        state.latestRun = null;
        state.history = [];
        state.routeTrace = null;
        state.routeError = '';
        renderDomainList();
        resultEl.innerHTML = CFT.loading('加载测速结果…');
        await loadSelected(++loadToken);
        if (!disposed) traceRoute(id, true);
      }

      async function run(domainId) {
        if (state.running) {
          CFT.toast('已有测速任务正在执行，请稍候', 'warn');
          return;
        }
        completedNotice = false;
        try {
          const payload = domainId ? { domain_id: domainId } : (state.group ? { group: state.group } : {});
          await api.speedtest.run(payload);
          const total = domainId
            ? 1
            : (state.group
              ? state.domains.filter((d) => d.enabled && d.group === state.group).length
              : state.domains.filter((d) => d.enabled).length);
          state.running = true;
          state.progress = { running: true, stage: '启动中', domain: '', done: 0, total: total };
          updateRunningUI();
          CFT.toast(state.group && !domainId ? '「' + state.group + '」分组测速已启动' : '测速任务已启动', 'success');
          startPolling();
        } catch (error) {
          CFT.toast(error.message, 'error');
        }
      }

      function openAddModal() {
        const groups = state.groups.map((g) => '<option value="' + CFT.escape(g) + '">' + CFT.escape(g) + '</option>').join('');
        const modal = CFT.modal({
          title: '添加域名',
          body: '<form id="add-domain-form" class="settings-form">' +
            '<div class="topcoat-field"><label class="topcoat-label">域名 <span class="req">*</span></label>' +
              '<input class="topcoat-text-input" name="domain" placeholder="例如：app.example.com" autocomplete="off" required></div>' +
            '<div class="form-grid">' +
              '<div class="topcoat-field"><label class="topcoat-label">分组</label>' +
                '<input class="topcoat-text-input" name="group" list="group-options" placeholder="默认" value="' + CFT.escape(state.group || '默认') + '">' +
                '<datalist id="group-options">' + groups + '</datalist></div>' +
              '<div class="topcoat-field"><label class="topcoat-label">自动 DNS</label>' +
                '<label class="topcoat-checkbox" style="height:34px;"><input type="checkbox" name="auto_dns" checked><span class="topcoat-checkbox__box"></span><span>测速后自动更新解析</span></label></div>' +
            '</div>' +
            '<div class="topcoat-hint">域名需托管在已同步的 Cloudflare Zone 中，添加后可在「DNS 更新」页维护解析。</div>' +
            '<div class="login-error" data-error style="min-height:16px;"></div>' +
          '</form>',
          footer: '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="submit" type="button">添加域名</button>'
        });
        const form = modal.el.querySelector('#add-domain-form');
        const submit = modal.el.querySelector('[data-act="submit"]');
        const errorBox = modal.el.querySelector('[data-error]');
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        const doSubmit = async () => {
          const domain = form.elements.domain.value.trim();
          if (!domain) {
            errorBox.textContent = '请输入域名';
            errorBox.classList.add('visible');
            return;
          }
          CFT.setBusy(submit, true, '添加中…');
          try {
            await api.speedtest.addDomain({
              domain,
              group: form.elements.group.value.trim(),
              auto_dns: form.elements.auto_dns.checked
            });
            modal.close();
            CFT.toast('域名已添加', 'success');
            await reloadAll(true);
          } catch (error) {
            errorBox.textContent = error.message;
            errorBox.classList.add('visible');
            CFT.setBusy(submit, false);
          }
        };
        submit.onclick = doSubmit;
        form.addEventListener('submit', (event) => { event.preventDefault(); doSubmit(); });
        setTimeout(() => form.elements.domain.focus(), 60);
      }

      function openImportModal() {
        const modal = CFT.modal({
          title: '批量导入域名',
          wide: true,
          body: '<form id="import-form" class="settings-form">' +
            '<div class="topcoat-field"><label class="topcoat-label">域名列表 <span class="req">*</span></label>' +
              '<textarea class="topcoat-textarea" name="text" rows="8" placeholder="每行一个域名，可附加分组：&#10;app.example.com&#10;api.example.com,生产&#10;img.example.com,CDN"></textarea>' +
              '<div class="topcoat-hint">支持逗号分隔「域名,分组」，单次最多导入 200 个；重复域名会自动跳过。</div></div>' +
            '<div class="form-grid">' +
              '<div class="topcoat-field"><label class="topcoat-label">默认分组</label><input class="topcoat-text-input" name="group" placeholder="默认" value="' + CFT.escape(state.group || '默认') + '"></div>' +
              '<div class="topcoat-field"><label class="topcoat-label">自动 DNS</label><label class="topcoat-checkbox" style="height:34px;"><input type="checkbox" name="auto_dns" checked><span class="topcoat-checkbox__box"></span><span>启用自动更新</span></label></div>' +
            '</div>' +
            '<div class="login-error" data-error style="min-height:16px;"></div>' +
          '</form>',
          footer: '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="submit" type="button">开始导入</button>'
        });
        const form = modal.el.querySelector('#import-form');
        const submit = modal.el.querySelector('[data-act="submit"]');
        const errorBox = modal.el.querySelector('[data-error]');
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        submit.onclick = async () => {
          const text = form.elements.text.value.trim();
          if (!text) {
            errorBox.textContent = '请粘贴至少一个域名';
            errorBox.classList.add('visible');
            return;
          }
          CFT.setBusy(submit, true, '导入中…');
          try {
            const result = await api.speedtest.importDomains({
              text,
              group: form.elements.group.value.trim(),
              auto_dns: form.elements.auto_dns.checked
            });
            modal.close();
            CFT.toast('已新增 ' + result.added + ' 个域名' + (result.skipped ? '，跳过 ' + result.skipped + ' 个' : ''), 'success');
            await reloadAll(true);
          } catch (error) {
            errorBox.textContent = error.message;
            errorBox.classList.add('visible');
            CFT.setBusy(submit, false);
          }
        };
        setTimeout(() => form.elements.text.focus(), 60);
      }

      function openEditModal() {
        const domain = selectedDomain();
        if (!domain) return;
        const sourceOptions = '<option value="">自身测速结果</option>' + state.domains
          .filter((item) => item.id !== domain.id)
          .map((item) => '<option value="' + CFT.escape(item.id) + '"' + (domain.source_domain_id === item.id ? ' selected' : '') + '>' + CFT.escape(item.domain) + '</option>')
          .join('');
        const modal = CFT.modal({
          title: '域名设置 · ' + domain.domain,
          body: '<form id="edit-domain-form" class="settings-form">' +
            '<div class="form-grid">' +
              '<div class="topcoat-field"><label class="topcoat-label">分组</label><input class="topcoat-text-input" name="group" value="' + CFT.escape(domain.group || '') + '"></div>' +
              '<div class="topcoat-field"><label class="topcoat-label">记录名（留空自动推断）</label><input class="topcoat-text-input" name="record_name" placeholder="@" value="' + CFT.escape(domain.record_name || '') + '"></div>' +
              '<div class="topcoat-field"><label class="topcoat-label">A 记录数量</label><input class="topcoat-text-input" name="record_count" type="number" min="0" max="10" placeholder="全局默认" value="' + CFT.escape(domain.record_count === null || domain.record_count === undefined ? '' : domain.record_count) + '"></div>' +
              '<div class="topcoat-field"><label class="topcoat-label">关联测速源</label><select class="topcoat-select" name="source_domain_id">' + sourceOptions + '</select></div>' +
            '</div>' +
            '<div class="checkline"><label class="topcoat-checkbox"><input type="checkbox" name="auto_dns" ' + (domain.auto_dns ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>测速后自动更新 DNS</span></label>' +
              '<label class="topcoat-checkbox"><input type="checkbox" name="enabled" ' + (domain.enabled ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>启用该域名</span></label></div>' +
            '<div class="topcoat-hint">Zone：' + CFT.escape(domain.zone_name || '未匹配') + ' · 记录：' + CFT.escape(domain.record_name || '@') + ' · A 记录数量留空或 0 表示使用全局默认</div>' +
          '</form>',
          footer: '<button class="topcoat-button topcoat-button--danger" data-act="delete" type="button" style="margin-right:auto;">删除域名</button>' +
            '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="save" type="button">保存设置</button>'
        });
        const form = modal.el.querySelector('#edit-domain-form');
        const save = modal.el.querySelector('[data-act="save"]');
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        save.onclick = async () => {
          CFT.setBusy(save, true, '保存中…');
          try {
            const countValue = form.elements.record_count.value.trim();
            await api.speedtest.updateDomain(domain.id, {
              group: form.elements.group.value.trim(),
              record_name: form.elements.record_name.value.trim(),
              record_count: countValue === '' ? 0 : Number(countValue),
              source_domain_id: form.elements.source_domain_id.value,
              auto_dns: form.elements.auto_dns.checked,
              enabled: form.elements.enabled.checked
            });
            modal.close();
            CFT.toast('域名设置已保存', 'success');
            await reloadAll(true);
          } catch (error) {
            CFT.toast(error.message, 'error');
            CFT.setBusy(save, false);
          }
        };
        modal.el.querySelector('[data-act="delete"]').onclick = async () => {
          const confirmed = await CFT.confirm({
            title: '删除域名',
            message: '将删除 ' + domain.domain + ' 的配置与本地测速历史，不会删除 Cloudflare 上的 DNS 记录。是否继续？',
            confirmText: '删除',
            danger: true
          });
          if (!confirmed) return;
          try {
            await api.speedtest.deleteDomain(domain.id);
            modal.close();
            CFT.toast('域名已删除', 'success');
            state.selectedId = null;
            await reloadAll(false);
          } catch (error) {
            CFT.toast(error.message, 'error');
          }
        };
      }

      root.addEventListener('click', async (event) => {
        const sortHeader = event.target.closest('[data-sort]');
        if (sortHeader) {
          const key = sortHeader.dataset.sort;
          if (state.sortKey === key) state.sortAsc = !state.sortAsc;
          else { state.sortKey = key; state.sortAsc = key === 'rank' || key === 'latency_avg' || key === 'loss_rate'; }
          const run = state.viewingHistory || state.latestRun;
          const wrap = root.querySelector('#node-table-container');
          if (wrap) wrap.innerHTML = nodeTable(run, state.sortKey, state.sortAsc);
          return;
        }
        const copyButton = event.target.closest('[data-copy]');
        if (copyButton) {
          CFT.copy(copyButton.dataset.copy);
          return;
        }
        if (event.target.closest('.topcoat-switch')) return;
        const item = event.target.closest('.domain-item');
        if (item) {
          await selectDomain(item.dataset.id);
          return;
        }
        const action = event.target.closest('[data-act]');
        if (!action) return;
        const act = action.dataset.act;
        if (act === 'add') openAddModal();
        else if (act === 'import') openImportModal();
        else if (act === 'edit') openEditModal();
        else if (act === 'refresh') {
          CFT.setBusy(action, true, '刷新中…');
          await reloadAll(true);
          CFT.setBusy(action, false);
        } else if (act === 'run') await run(state.selectedId);
        else if (act === 'run-all') await run(null);
        else if (act === 'route-trace') await traceRoute(state.selectedId, false);
        else if (act === 'export') {
          const runData = state.viewingHistory || state.latestRun;
          if (runData) {
            triggerDownload(api.speedtest.historyExportUrl(runData.id));
            CFT.toast('正在导出 CSV 文件…', 'info');
          }
        }
      });

      listEl.addEventListener('change', async (event) => {
        const input = event.target.closest('input[data-toggle]');
        if (!input) return;
        const id = input.dataset.toggle;
        input.disabled = true;
        try {
          const result = await api.speedtest.toggleDomain(id, input.checked);
          const domain = state.domains.find((d) => d.id === id);
          if (domain) domain.enabled = result.enabled;
          CFT.toast('域名已' + (result.enabled ? '启用' : '停用'), 'success');
          renderDomainList();
          renderResult();
        } catch (error) {
          input.checked = !input.checked;
          CFT.toast(error.message, 'error');
        } finally {
          input.disabled = false;
        }
      });

      listEl.addEventListener('keydown', (event) => {
        if (event.key !== 'Enter' && event.key !== ' ') return;
        const item = event.target.closest('.domain-item');
        if (item) {
          event.preventDefault();
          selectDomain(item.dataset.id);
        }
      });

      searchInput.addEventListener('input', CFT.debounce(() => {
        state.filter = searchInput.value;
        renderDomainList();
      }, 180));

      groupSelect.addEventListener('change', () => {
        state.group = groupSelect.value;
        renderGroupOptions();
        renderDomainList();
      });

      resultEl.addEventListener('change', async (event) => {
        if (event.target.id !== 'history-select') return;
        const value = event.target.value;
        const domain = selectedDomain();
        if (!domain) return;
        if (value === 'latest') {
          state.viewingHistory = null;
          await loadSelected(++loadToken);
          return;
        }
        try {
          const detail = await api.speedtest.historyDetail(value);
          if (disposed) return;
          state.viewingHistory = detail;
          state.sortKey = 'rank';
          state.sortAsc = true;
          renderResult();
        } catch (error) {
          CFT.toast(error.message, 'error');
        }
      });

      await reloadAll(false);
      if (state.running) startPolling();

      return function cleanup() {
        disposed = true;
        stopPolling();
      };
    }
  };
})();
