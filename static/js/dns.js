/* Cloudflare DNS 更新 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  function ipChips(ips, limit, compare) {
    if (!ips || !ips.length) return '<span class="muted fs-11">—</span>';
    const shown = ips.slice(0, limit || 3);
    return '<div class="ip-chips">' + shown.map((ip) =>
      '<span class="ip-chip ' + (compare && compare.indexOf(ip) < 0 ? 'ip-chip--new' : '') + '">' + CFT.escape(ip) + '</span>'
    ).join('') + (ips.length > shown.length ? '<span class="ip-chip">+' + (ips.length - shown.length) + '</span>' : '') + '</div>';
  }

  function changeCard(change) {
    const success = change.status === 'success';
    const beforeIps = (change.before || []).map((r) => r.content);
    const afterIps = (change.after || []).map((r) => r.content);
    const triggerLabel = change.trigger === 'manual' ? '手动' : (change.trigger === 'rollback' ? '回滚' : '调度');
    return '<div class="timeline-item">' +
      '<span class="timeline-dot ' + (success ? '' : 'timeline-dot--fail') + '"></span>' +
      '<div class="timeline-head">' +
        '<span class="timeline-title">' + CFT.escape(change.fqdn) + ' ' + (success ? '更新成功' : '更新失败') + '</span>' +
        '<span class="topcoat-badge ' + (success ? 'topcoat-badge--success' : 'topcoat-badge--danger') + '">' + (success ? '成功' : '失败') + '</span>' +
        '<span class="topcoat-badge topcoat-badge--muted">' + triggerLabel + '</span>' +
        (change.rolled_back ? '<span class="topcoat-badge topcoat-badge--warn">已回滚</span>' : '') +
        '<span class="timeline-time">' + CFT.fmt.time(change.created_at) + '</span>' +
      '</div>' +
      '<div class="timeline-body">' + CFT.escape(change.message || '') + '</div>' +
      (success && (beforeIps.length || afterIps.length)
        ? '<div class="timeline-ips">' + ipChips(beforeIps, 2) + '<span class="arrow">→</span>' + ipChips(afterIps, 3) + '</div>'
        : '') +
      (success && !change.rolled_back
        ? '<div class="timeline-actions"><button class="topcoat-button topcoat-button--sm" data-rollback="' + CFT.escape(change.id) + '" type="button">' + CFT.icon('restart') + '回滚此变更</button></div>'
        : '') +
    '</div>';
  }

  window.Views.dns = {
    async render(container) {
      let disposed = false;
      let state = {};

      container.innerHTML =
        '<div class="page" id="dns-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">DNS 更新</h1><span class="topcoat-badge topcoat-badge--muted" id="dns-auto-badge">—</span></div>' +
            '<div class="page-subtitle">将测速优选出的 Cloudflare 边缘 IP 自动写入 A 记录，并强制开启代理</div></div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
              '<button class="topcoat-button topcoat-button--sm" data-act="sync" type="button">' + CFT.icon('refresh') + '同步 Zone</button>' +
              '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="apply-all" type="button">' + CFT.icon('zap') + '更新全部 DNS</button>' +
            '</div>' +
          '</div>' +
          '<div class="dns-grid">' +
            '<div class="col gap-16">' +
              '<div class="topcoat-card" id="token-card">' + CFT.loading('加载凭证状态…') + '</div>' +
              '<div class="topcoat-card" id="zone-card">' + CFT.loading('加载 Zone…') + '</div>' +
              '<div class="topcoat-card" id="policy-card">' + CFT.loading('加载策略…') + '</div>' +
            '</div>' +
            '<div class="col gap-16">' +
              '<div class="topcoat-card" id="dns-status-card">' + CFT.loading('查询解析状态…') + '</div>' +
              '<div class="topcoat-card" id="dns-history-card">' + CFT.loading('加载变更历史…') + '</div>' +
            '</div>' +
          '</div>' +
        '</div>';

      const root = container.querySelector('#dns-page');

      function tokenCard(data) {
        return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('key') + 'Cloudflare API Token</div>' +
          (data.token_set
            ? '<span class="topcoat-badge topcoat-badge--success"><span class="dot"></span>已配置</span>'
            : '<span class="topcoat-badge topcoat-badge--warn"><span class="dot"></span>未配置</span>') + '</div>' +
          '<div class="topcoat-card__body">' +
            (data.token_set
              ? '<div class="row between" style="padding:8px 10px;background:var(--panel-soft);border:1px solid var(--border-soft);border-radius:7px;"><span class="token-preview">' + CFT.escape(data.token_preview || '••••••••') + '</span><span class="muted fs-11">AES-256-GCM 加密存储</span></div>'
              : '<div class="warning-banner" style="margin-top:0;">' + CFT.icon('alert') + '<span>尚未配置 Token，DNS 状态无法查询，也无法写入解析。</span></div>') +
            '<form id="token-form" class="mt-12" style="display:flex;flex-direction:column;gap:8px;">' +
              '<label class="topcoat-label" for="dns-token">新的 API Token</label>' +
              '<div class="topcoat-input-group">' +
                '<input class="topcoat-text-input topcoat-text-input--mono" id="dns-token" type="password" placeholder="粘贴 Cloudflare API Token" autocomplete="off">' +
                '<button class="topcoat-button topcoat-button--cta" data-act="save-token" type="submit">保存并验证</button>' +
              '</div>' +
              '<div class="topcoat-hint">权限需包含 <span class="topcoat-code">Zone:Read</span> 与 <span class="topcoat-code">DNS:Edit</span>；如需在「内网穿透」读取隧道名称、路由与配置，再勾选 <span class="topcoat-code">Cloudflare Tunnel:Read</span>；直接增删改应用路由还需 <span class="topcoat-code">Cloudflare Tunnel:Write</span>（同一账号 API Token 可共用）。保存前会调用 Cloudflare 校验，验证通过后加密落盘。</div>' +
            '</form>' +
            '<div class="mt-12"><a href="https://dash.cloudflare.com/profile/api-tokens" target="_blank" rel="noopener" class="fs-11" style="display:inline-flex;align-items:center;gap:5px;">前往 Cloudflare 创建 Token' + CFT.icon('external', 'inline-icon') + '</a></div>' +
          '</div>';
      }

      function zoneCard(data) {
        const zones = data.zones || [];
        const rows = zones.map((zone) =>
          '<tr>' +
            '<td><span class="cell-strong">' + CFT.escape(zone.name) + '</span>' +
              (zone.enabled ? '' : ' <span class="topcoat-badge topcoat-badge--muted">停用</span>') + '</td>' +
            '<td>' + CFT.badge(zone.status || 'active', (zone.status || 'active') === 'active' ? 'success' : 'warn') + '</td>' +
            '<td><div class="ip-cell"><span class="mono muted fs-11">' + CFT.escape(String(zone.id || '').slice(0, 10)) + '…</span>' +
              '<button class="icon-btn copy-btn" data-copy="' + CFT.escape(zone.id) + '" type="button" title="复制 Zone ID" style="width:22px;height:22px;">' + CFT.icon('copy') + '</button></div></td>' +
            '<td class="muted fs-11">' + (zone.synced_at ? CFT.fmt.relative(zone.synced_at) : '—') + '</td>' +
          '</tr>').join('');
        return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('layers') + '托管 Zone' +
          '<span class="topcoat-card__subtitle">' + zones.length + ' 个</span></div>' +
          '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="sync" type="button">' + CFT.icon('refresh') + '同步</button></div>' +
          '<div class="topcoat-card__body topcoat-card__body--flush">' +
          (zones.length
            ? '<div class="topcoat-table-wrap" style="max-height:238px;"><table class="topcoat-table topcoat-table--compact"><thead><tr><th>域名</th><th style="width:76px;">状态</th><th style="width:102px;">Zone ID</th><th style="width:92px;">同步时间</th></tr></thead><tbody>' + rows + '</tbody></table></div>'
            : CFT.empty('尚未同步 Zone', data.token_set ? '点击右上角「同步」从 Cloudflare 拉取账号下的域名' : '配置 Token 后同步账号下的 Zone', 'globe')) +
          '</div>';
      }

      function policyCard(data) {
        return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('shield') + '更新策略</div>' +
          '<a href="#/settings" class="topcoat-button topcoat-button--ghost topcoat-button--sm">调整</a></div>' +
          '<div class="topcoat-card__body"><div class="info-pairs">' +
            '<div><div class="info-pair__label">自动更新</div><div class="info-pair__value">' + (data.auto_update ? '已开启' : '已关闭') + '</div></div>' +
            '<div><div class="info-pair__label">A 记录数量</div><div class="info-pair__value">' + CFT.fmt.num(data.record_count || 0) + ' 条 / 域名</div></div>' +
            '<div><div class="info-pair__label">TTL</div><div class="info-pair__value">' + CFT.fmt.num(data.ttl || 0) + ' 秒</div></div>' +
            '<div><div class="info-pair__label">代理状态</div><div class="info-pair__value">强制开启（橙云）</div></div>' +
          '</div>' +
          '<div class="safety-note mt-12">' + CFT.icon('shield') + '<span>更新后通过 Cloudflare API 回读记录校验；变更数量超过阈值时会先做二次连通性探测，失败则拒绝写入并回滚。</span></div></div>';
      }

      function statusCard(data) {
        const domains = data.domains || [];
        const rows = domains.map((domain) => {
          const meta = CFT.dnsStatusMeta(domain.status);
          const ips = domain.current_ips || [];
          return '<tr>' +
            '<td class="dns-domain-cell"><span class="cell-strong">' + CFT.escape(domain.domain) + '</span>' +
              '<div class="dns-domain-meta">记录 ' + CFT.escape(domain.record_name || '@') + ' · ' + CFT.escape(domain.group || '默认') + ' · ' + CFT.fmt.num(domain.record_count || 1) + ' 条' + (domain.auto_dns ? ' · 自动' : '') + '</div></td>' +
            '<td class="dns-ip-cell">' + ipChips(ips, 2) + (ips.length ? '<div class="mt-4">' + (domain.proxied ? CFT.badge('已代理', 'accent') : CFT.badge('未代理', 'warn')) + '</div>' : '') + '</td>' +
            '<td class="dns-state-cell">' + CFT.badge(meta.label, meta.tone) +
              (domain.message ? '<div class="dns-state-message" title="' + CFT.escape(domain.message) + '">' + CFT.escape(domain.message) + '</div>' : '') + '</td>' +
            '<td class="muted fs-11">' + (domain.updated_at ? CFT.fmt.relative(domain.updated_at) : '—') + '</td>' +
            '<td class="cell-actions">' +
              '<button class="topcoat-button topcoat-button--sm icon-only" data-update="' + CFT.escape(domain.id) + '" type="button" title="更新解析" ' +
                (!data.token_set || domain.status === 'no_zone' || !domain.enabled ? 'disabled' : '') + '>' + CFT.icon('refresh') + '</button>' +
            '</td>' +
          '</tr>';
        }).join('');
        return '<div class="topcoat-card__header" style="flex-wrap:wrap;gap:8px;">' +
          '<div class="topcoat-card__title">' + CFT.icon('globe') + '域名解析状态<span class="topcoat-card__subtitle">' + domains.length + ' 个域名</span></div>' +
          '<div class="row gap-6">' +
            '<span class="muted fs-11">' + (data.token_set ? '实时查询自 Cloudflare API' : '配置 Token 后显示') + '</span>' +
          '</div></div>' +
          '<div class="topcoat-card__body topcoat-card__body--flush">' +
          (domains.length
            ? '<div class="topcoat-table-wrap" style="max-height:520px;"><table class="topcoat-table dns-status-table"><thead><tr><th>域名 / 解析</th><th style="width:122px;">当前 IP</th><th style="width:156px;">状态</th><th style="width:84px;">更新时间</th><th style="width:46px;"></th></tr></thead><tbody>' + rows + '</tbody></table></div>'
            : CFT.empty('还没有可管理的域名', '先在「域名路由跳点测试」中添加域名，再回到这里更新解析', 'globe')) +
          '</div>';
      }

      function historyCard(history) {
        return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('clock') + '变更历史' +
          '<span class="topcoat-card__subtitle">最近 ' + history.length + ' 条</span></div>' +
          '<span class="muted fs-11">保留最近 200 条变更</span></div>' +
          '<div class="topcoat-card__body">' +
          (history.length
            ? '<div style="max-height:430px;overflow-y:auto;padding-right:4px;"><div class="timeline">' + history.map(changeCard).join('') + '</div></div>'
            : CFT.empty('暂无变更记录', '更新 DNS 解析后，变更明细与回滚入口会显示在这里', 'clock')) +
          '</div>';
      }

      function paint(data, history) {
        state = data;
        root.querySelector('#token-card').outerHTML = '<div class="topcoat-card" id="token-card">' + tokenCard(data) + '</div>';
        root.querySelector('#zone-card').outerHTML = '<div class="topcoat-card" id="zone-card">' + zoneCard(data) + '</div>';
        root.querySelector('#policy-card').outerHTML = '<div class="topcoat-card" id="policy-card">' + policyCard(data) + '</div>';
        root.querySelector('#dns-status-card').outerHTML = '<div class="topcoat-card" id="dns-status-card">' + statusCard(data) + '</div>';
        root.querySelector('#dns-history-card').outerHTML = '<div class="topcoat-card" id="dns-history-card">' + historyCard(history) + '</div>';
        const badge = root.querySelector('#dns-auto-badge');
        badge.className = 'topcoat-badge topcoat-badge--' + (data.auto_update ? 'success' : 'muted');
        badge.textContent = data.auto_update ? '自动更新已开启' : '自动更新已关闭';
      }

      async function load(showLoading) {
        if (showLoading) {
          root.querySelector('#dns-status-card').innerHTML = CFT.loading('正在查询 Cloudflare 解析状态…');
        }
        let data;
        let history;
        try {
          const results = await Promise.all([api.dns.domains(), api.dns.history(60)]);
          data = results[0];
          history = results[1] || [];
        } catch (error) {
          if (!disposed) CFT.toast(error.message, 'error');
          return;
        }
        if (disposed) return;
        paint(data, history);
        const tokenForm = root.querySelector('#token-form');
        if (tokenForm) {
          tokenForm.addEventListener('submit', (event) => {
            event.preventDefault();
            saveToken();
          });
        }
      }

      async function saveToken() {
        const input = root.querySelector('#dns-token');
        const button = root.querySelector('[data-act="save-token"]');
        if (!input.value.trim()) {
          CFT.toast('请输入 Cloudflare API Token', 'warn');
          input.focus();
          return;
        }
        CFT.setBusy(button, true, '验证中…');
        try {
          const result = await api.dns.saveToken(input.value.trim());
          CFT.toast('Token 已通过验证并加密保存', 'success');
          input.value = '';
          await load(false);
        } catch (error) {
          CFT.toast(error.message, 'error');
          CFT.setBusy(button, false);
        }
      }

      async function syncZones(button) {
        CFT.setBusy(button, true, '同步中…');
        try {
          const result = await api.dns.sync();
          CFT.toast(result.message || 'Zone 已同步', 'success');
          await load(false);
        } catch (error) {
          CFT.toast(error.message, 'error');
          CFT.setBusy(button, false);
        }
      }

      async function updateDomain(domainId, force) {
        const button = root.querySelector('[data-update="' + domainId + '"]');
        CFT.setBusy(button, true, '更新中…');
        try {
          const result = await api.dns.update(domainId, { force: !!force });
          if (result.skipped) {
            CFT.toast(result.message || '该主机名已由 CNAME 托管，A 记录更新已跳过', 'warn', 8000);
            await load(false);
            return true;
          }
          CFT.toast('解析已更新：' + (result.ips || []).join(', '), 'success', 5500);
          await load(false);
          return true;
        } catch (error) {
          if (!force && /强制|阈值|二次校验|校验失败/.test(error.message)) {
            const confirmed = await CFT.confirm({
              title: '需要强制更新',
              message: error.message + '\n\n确认这些 IP 可用并强制写入解析吗？',
              confirmText: '强制更新',
              danger: true,
              html: CFT.escape(error.message) + '<br><br><span style="color:var(--yellow);">确认这些 IP 可用并强制写入解析吗？</span>'
            });
            if (confirmed) {
              CFT.setBusy(button, false);
              return updateDomain(domainId, true);
            }
          } else {
            CFT.toast(error.message, 'error', 7000);
          }
          CFT.setBusy(button, false);
          return false;
        }
      }

      async function applyAll(button) {
        const confirmed = await CFT.confirm({
          title: '更新全部 DNS 解析',
          message: '将按每个启用域名的最新测速结果更新其 Cloudflare A 记录，并强制开启代理。是否继续？',
          confirmText: '全部更新'
        });
        if (!confirmed) return;
        CFT.setBusy(button, true, '批量更新中…');
        try {
          const result = await api.dns.applyAll();
          if (result.errors && result.errors.length) {
            CFT.toast(result.message + '；失败：' + result.errors.join('；'), 'warn', 8000);
          } else {
            CFT.toast(result.message || '全部 DNS 已更新', 'success');
          }
          await load(false);
        } catch (error) {
          CFT.toast(error.message, 'error');
          CFT.setBusy(button, false);
        }
      }

      async function rollback(changeId) {
        const confirmed = await CFT.confirm({
          title: '回滚 DNS 变更',
          message: '将把解析记录恢复到该次变更之前的状态，并重新校验。回滚操作同样会写入 Cloudflare，是否继续？',
          confirmText: '确认回滚',
          danger: true
        });
        if (!confirmed) return;
        try {
          const result = await api.dns.rollback(changeId);
          CFT.toast(result.message || '回滚完成', 'success');
          await load(false);
        } catch (error) {
          CFT.toast(error.message, 'error', 7000);
        }
      }

      root.addEventListener('click', async (event) => {
        const copy = event.target.closest('[data-copy]');
        if (copy) {
          CFT.copy(copy.dataset.copy);
          return;
        }
        const update = event.target.closest('[data-update]');
        if (update) {
          const domain = (state.domains || []).find((d) => d.id === update.dataset.update);
          if (!domain) return;
          const confirmed = await CFT.confirm({
            title: '更新 DNS 解析',
            message: '将使用 ' + domain.domain + ' 的最新测速结果更新 ' + (domain.fqdn || '') + ' 的 A 记录，并强制开启 Cloudflare 代理。是否继续？',
            confirmText: '立即更新'
          });
          if (confirmed) updateDomain(domain.id, false);
          return;
        }
        const rollbackButton = event.target.closest('[data-rollback]');
        if (rollbackButton) {
          rollback(rollbackButton.dataset.rollback);
          return;
        }
        const action = event.target.closest('[data-act]');
        if (!action) return;
        const act = action.dataset.act;
        if (act === 'refresh') {
          CFT.setBusy(action, true, '刷新中…');
          await load(true);
          CFT.setBusy(action, false);
        } else if (act === 'sync') {
          syncZones(action);
        } else if (act === 'apply-all') {
          applyAll(action);
        } else if (act === 'save-token') {
          saveToken();
        }
      });

      await load(true);

      return function cleanup() {
        disposed = true;
      };
    }
  };
})();
