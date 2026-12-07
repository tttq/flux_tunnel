/* Cloudflare for SaaS 回源 + 优选入口一键配置 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;
  let selectedSaasDomain = '';

  window.Views = window.Views || {};

  const PHASES = {
    draft: { label: '未配置', tone: 'muted' },
    applying: { label: '配置中', tone: 'warn' },
    waiting_activation: { label: '等待证书', tone: 'warn' },
    cutover: { label: '切流中', tone: 'warn' },
    verifying: { label: '验证中', tone: 'warn' },
    active: { label: '已启用', tone: 'success' },
    degraded: { label: '已回退', tone: 'warn' },
    failed_staged: { label: '验证阶段失败', tone: 'danger' },
    failed: { label: '失败', tone: 'danger' },
    interrupted: { label: '上次中断', tone: 'danger' },
    cancelled: { label: '已取消', tone: 'muted' },
    rolling_back: { label: '回滚中', tone: 'warn' },
    rolled_back: { label: '已回滚', tone: 'muted' },
    rollback_failed: { label: '回滚失败', tone: 'danger' }
  };

  function phaseMeta(phase) {
    return PHASES[phase] || { label: phase || '未知', tone: 'muted' };
  }

  function phaseBadge(phase) {
    const meta = phaseMeta(phase);
    return '<span class="topcoat-badge topcoat-badge--' + meta.tone + '">' + CFT.escape(meta.label) + '</span>';
  }

  function statusBadge(ok, labelOk, labelFail) {
    return '<span class="topcoat-badge topcoat-badge--' + (ok ? 'success' : 'danger') + '">' +
      CFT.escape(ok ? labelOk : labelFail) + '</span>';
  }

  function node(label, value, sub, tone) {
    return '<div class="saas-node saas-node--' + (tone || 'muted') + '">' +
      '<div class="saas-node__label">' + CFT.escape(label) + '</div>' +
      '<div class="saas-node__value mono">' + CFT.escape(value || '—') + '</div>' +
      (sub ? '<div class="saas-node__sub">' + CFT.escape(sub) + '</div>' : '') +
    '</div>';
  }

  function chainDiagram(status) {
    const cfg = status.config || {};
    const cf = status.cloudflare || {};
    const ch = cf.custom_hostname;
    const mode = cfg.acceleration_mode === 'a'
      ? ((cfg.preferred_ips || []).length + ' 个优选 IP')
      : (cfg.preferred_target || '未设置');
    return '<div class="saas-chain">' +
      node('访问域名', cfg.public_hostname, 'CNAME · DNS only', 'accent') +
      '<div class="saas-arrow">' + CFT.icon('chevronRight') + '</div>' +
      node('优选入口', cfg.acceleration_hostname, mode, 'blue') +
      '<div class="saas-arrow">' + CFT.icon('chevronRight') + '</div>' +
      node('回退源', cfg.fallback_origin, 'Proxied · cfargotunnel', 'purple') +
      '<div class="saas-arrow">' + CFT.icon('chevronRight') + '</div>' +
      node('Tunnel', cfg.tunnel_id ? cfg.tunnel_id.slice(0, 12) + '…' : '未选择', (status.verification && status.verification.tunnel) ? ('连接 ' + status.verification.tunnel.connections) : '—', 'green') +
      (ch ? '<div class="saas-chain__badge">' + statusBadge(ch.status === 'active', 'Hostname active', 'Hostname ' + (ch.status || 'unknown')) +
        ' ' + statusBadge((ch.ssl_status || '') === 'active', 'SSL active', 'SSL ' + (ch.ssl_status || 'unknown')) + '</div>' : '') +
    '</div>';
  }

  function verificationChecks(v) {
    if (!v) {
      return CFT.empty('还没有验证结果', '点击「重新验证」执行 DNS / TLS / HTTP / Cloudflare / Tunnel 五项检查', 'shield');
    }
    const rows = [
      ['DNS 链路', v.dns && v.dns.ok, v.dns && v.dns.message],
      ['TLS 证书', v.tls && v.tls.ok, v.tls && v.tls.message],
      ['HTTP 回源', v.http && v.http.ok, v.http && v.http.message],
      ['Cloudflare', v.cloudflare && v.cloudflare.ok, v.cloudflare && v.cloudflare.message],
      ['Tunnel', v.tunnel && v.tunnel.ok, v.tunnel && v.tunnel.message]
    ];
    return '<div class="saas-checks">' + rows.map(function (row) {
      return '<div class="saas-check ' + (row[1] ? 'is-ok' : 'is-bad') + '">' +
        '<span class="saas-check__icon">' + CFT.icon(row[1] ? 'check' : 'x') + '</span>' +
        '<div><div class="saas-check__title">' + CFT.escape(row[0]) + '</div>' +
        '<div class="saas-check__message">' + CFT.escape(row[2] || '—') + '</div></div>' +
      '</div>';
    }).join('') + '</div>' +
    (v.errors && v.errors.length ? '<div class="saas-errors">' + v.errors.map(function (err) {
      return '<div>' + CFT.icon('alert') + '<span>' + CFT.escape(err) + '</span></div>';
    }).join('') + '</div>' : '');
  }

  function recordRole(role) {
    return { fallback: '回退源', customer: '访问域名', acceleration: '加速入口', validation: '验证记录' }[role] || role || '—';
  }

  function recordTable(title, records, emptyHint) {
    if (!records || !records.length) {
      return '<div class="saas-record-block"><div class="section-title">' + CFT.escape(title) + '</div>' +
        '<div class="section-note">' + CFT.escape(emptyHint || '暂无记录') + '</div></div>';
    }
    return '<div class="saas-record-block"><div class="section-title">' + CFT.escape(title) +
      ' <span class="count">' + records.length + '</span></div>' +
      '<div class="topcoat-table-wrap"><table class="topcoat-table"><thead><tr>' +
      '<th>角色</th><th>类型</th><th>名称</th><th>值</th><th>代理</th><th>TTL</th></tr></thead><tbody>' +
      records.map(function (record) {
        return '<tr><td><span class="topcoat-badge topcoat-badge--muted">' + CFT.escape(recordRole(record.role)) + '</span></td>' +
          '<td><span class="topcoat-badge topcoat-badge--muted">' + CFT.escape(record.type || '') + '</span></td>' +
          '<td class="mono fs-11">' + CFT.escape(record.name || '') + '</td>' +
          '<td class="mono fs-11 saas-record-value">' + CFT.escape(record.content || '') + '</td>' +
          '<td>' + (record.proxied ? '<span class="topcoat-badge topcoat-badge--warn">Proxied</span>' : '<span class="topcoat-badge topcoat-badge--muted">DNS only</span>') + '</td>' +
          '<td class="mono fs-11">' + CFT.escape(String(record.ttl || '')) + '</td></tr>';
      }).join('') +
      '</tbody></table></div></div>';
  }

  function historyList(history) {
    if (!history || !history.length) {
      return CFT.empty('还没有变更记录', '一键配置、刷新优选和回滚都会记录在这里', 'clock');
    }
    return '<div class="timeline">' + history.map(function (change) {
      const tone = change.status === 'success' ? '' : 'timeline-dot--fail';
      const canRollback = (change.action === 'provision' || change.action === 'refresh') &&
        !change.rolled_back && change.status === 'success';
      return '<div class="timeline-item">' +
        '<span class="timeline-dot ' + tone + '"></span>' +
        '<div class="timeline-head"><span class="timeline-title">' +
          CFT.escape(change.action === 'provision' ? '一键配置' : change.action === 'refresh' ? '刷新优选' : change.action === 'rollback' ? '回滚' : change.action === 'auto_fallback' ? '自动回退' : change.action) +
          ' · ' + CFT.escape(change.status) + '</span>' +
          '<span class="timeline-time">' + CFT.fmt.time(change.created_at) + '</span>' +
          (change.rolled_back ? ' <span class="topcoat-badge topcoat-badge--muted">已回滚</span>' : '') +
        '</div>' +
        '<div class="timeline-body">' + CFT.escape(change.message || '') +
          (change.trigger ? ' · 触发：' + CFT.escape(change.trigger) : '') +
          (change.operator ? ' · 操作者：' + CFT.escape(change.operator) : '') +
        '</div>' +
        (canRollback ? '<div class="timeline-actions"><button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="rollback" data-id="' + CFT.escape(change.id) + '" data-delete="' + (change.can_delete_custom_hostname ? '1' : '0') + '" type="button">' + CFT.icon('restart') + '回滚到变更前</button></div>' : '') +
      '</div>';
    }).join('') + '</div>';
  }

  function configCard(status) {
    const cfg = status.config || {};
    const rows = [
      ['访问主机名', cfg.public_hostname, '客户 Zone CNAME，证书激活后切到优选入口'],
      ['SaaS Zone', status.zones && status.zones.saas ? status.zones.saas.name + ' · ' + status.zones.saas.id : '—', '承载 Custom Hostname / Fallback Origin'],
      ['客户 Zone', status.zones && status.zones.customer ? status.zones.customer.name + ' · ' + status.zones.customer.id : '—', '访问域名所在 Zone'],
      ['加速方式', cfg.acceleration_mode === 'a' ? 'A 记录优选 IP' : 'CNAME 优选域名', cfg.acceleration_mode === 'a' ? (cfg.preferred_ips || []).join(', ') : cfg.preferred_target],
      ['证书验证', cfg.ssl_method === 'http' ? 'HTTP' : 'TXT', 'Custom Hostname DV 证书'],
      ['验证目标', 'https://' + (cfg.public_hostname || '') + (cfg.verify_path || '/'), '期望 HTTP ' + (cfg.verify_expect_status || 200) + (cfg.verify_body_contains ? '，正文包含「' + cfg.verify_body_contains + '」' : '')],
      ['定时刷新', cfg.auto_refresh ? '开启' : '关闭', cfg.refresh_cron || '—'],
      ['失败回退', cfg.rollback_on_failure ? '开启' : '关闭', '切流验证失败自动指回回退源']
    ];
    return '<div class="saas-kv">' + rows.map(function (row) {
      return '<div class="saas-kv__row"><div class="saas-kv__label">' + CFT.escape(row[0]) + '</div>' +
        '<div class="saas-kv__value"><div>' + CFT.escape(row[1] || '—') + '</div>' +
        '<div class="saas-kv__hint">' + CFT.escape(row[2] || '') + '</div></div></div>';
    }).join('') + '</div>';
  }

  function addressTestCard(result, testing) {
    let body = '';
    if (testing) {
      body = CFT.loading('正在并发测试加速地址…');
    } else if (!result) {
      body = '<div class="section-note">自动测试客户访问域名、回退源、加速入口与优选目标，检查 DNS、Cloudflare 边缘和 HTTPS 响应；不会修改线上配置。</div>';
    } else {
      body = '<div class="saas-address-grid">' + (result.items || []).map(function (item) {
        const ok = item.dns_ok && item.cloudflare;
        return '<div class="saas-address-item saas-address-item--' + (ok ? 'ok' : 'bad') + '">' +
          '<div class="saas-address-item__head"><strong>' + CFT.escape(item.label) + '</strong>' +
            '<span class="mono fs-11">' + CFT.escape(item.hostname) + '</span>' +
            '<span class="topcoat-badge topcoat-badge--' + (ok ? 'success' : 'danger') + '">' + (ok ? 'CF 边缘' : '异常') + '</span></div>' +
          '<div class="saas-address-item__meta">' + CFT.escape(item.dns_ok ? (item.dns_ips || []).join(', ') : item.message) + '</div>' +
          '<div class="saas-address-item__meta">' +
            (item.http_status ? 'HTTP ' + item.http_status : 'HTTPS 未探测') +
            (item.latency_ms ? ' · ' + item.latency_ms + ' ms' : '') +
          '</div></div>';
      }).join('') + '</div>' +
        (result.warnings && result.warnings.length
          ? '<div class="saas-address-warnings">' + result.warnings.map(function (warning) {
              return '<div>' + CFT.icon('alert') + '<span>' + CFT.escape(warning) + '</span></div>';
            }).join('') + '</div>'
          : '') +
        '<div class="fs-11 muted mt-8">测试时间：' + CFT.escape(CFT.fmt.time(result.checked_at)) + '</div>';
    }
    return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('gauge') + '加速地址自动测试</div>' +
      '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="address-test" type="button"' + (testing ? ' disabled' : '') + '>' + CFT.icon('play') + (result ? '重新测试' : '开始测试') + '</button></div>' +
      '<div class="topcoat-card__body">' + body + '</div>';
  }


  function confirmRollback(canDelete, publicHostname) {
    return new Promise(function (resolve) {
      let settled = false;
      const finish = function (value) {
        if (settled) return;
        settled = true;
        resolve(value);
      };
      const modal = CFT.modal({
        title: '回滚 SaaS 变更',
        body: '<div class="section-note" style="margin-bottom:12px;">将把访问域名、加速入口、回退源与验证记录恢复到该变更前的快照；默认保留回退源链路，避免影响回源。</div>' +
          (canDelete
            ? '<label class="topcoat-checkbox"><input type="checkbox" data-rollback-delete><span class="topcoat-checkbox__box"></span><span>同时删除本次创建的自定义主机名（会撤销其证书，仅在确认没有其他站点使用时勾选）</span></label>' +
              '<div data-rollback-delete-confirm style="display:none;margin-top:8px;"><label class="topcoat-label">请输入完整访问主机名以确认删除证书</label>' +
              '<input class="topcoat-input mono" data-rollback-host placeholder="' + CFT.escape(publicHostname || 'oes.example.com') + '"></div>'
            : '<div class="section-note">本次变更没有新建 Custom Hostname，不需要删除证书。</div>') +
          '<label class="topcoat-checkbox" style="margin-top:10px;"><input type="checkbox" data-rollback-ingress><span class="topcoat-checkbox__box"></span><span>同时恢复 Tunnel ingress 到变更前（会删除本次新增的访问主机名路由）</span></label>',
        footer: '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
          '<button class="topcoat-button topcoat-button--danger" data-act="ok" type="button">回滚</button>',
        onClose: function () { finish(null); }
      });
      const deleteBox = modal.el.querySelector('[data-rollback-delete]');
      const deleteConfirm = modal.el.querySelector('[data-rollback-delete-confirm]');
      if (deleteBox && deleteConfirm) {
        deleteBox.onchange = function () {
          deleteConfirm.style.display = deleteBox.checked ? '' : 'none';
        };
      }
      modal.el.querySelector('[data-act="cancel"]').onclick = function () {
        finish(null);
        modal.close();
      };
      modal.el.querySelector('[data-act="ok"]').onclick = function () {
        const checkbox = modal.el.querySelector('[data-rollback-delete]');
        const ingress = modal.el.querySelector('[data-rollback-ingress]');
        const hostInput = modal.el.querySelector('[data-rollback-host]');
        const deleteCustomHostname = !!(checkbox && checkbox.checked);
        if (deleteCustomHostname) {
          if (!publicHostname) {
            CFT.toast('无法确认访问主机名，请到操作历史中回滚', 'error');
            return;
          }
          if (!hostInput || hostInput.value.trim().toLowerCase() !== publicHostname.toLowerCase()) {
            CFT.toast('请输入完整访问主机名后再删除 Custom Hostname', 'error');
            return;
          }
        }
        finish({
          ok: true,
          deleteCustomHostname: deleteCustomHostname,
          restoreTunnelIngress: !!(ingress && ingress.checked)
        });
        modal.close();
      };
    });
  }

  async function render(view) {
    let addressResult = null;
    let addressTesting = false;
    let [status, history, cfgResp, domainsResp] = await Promise.all([
      api.saas.status(selectedSaasDomain || undefined).catch(() => api.saas.status()),
      api.saas.history(30),
      api.saas.config().catch(() => ({ config: {} })),
      api.saas.domains().catch((error) => ({ domains: [], error: error.message }))
    ]);
    const domainItems = domainsResp.domains || [];
    let activeDomain = selectedSaasDomain;
    if (!activeDomain || !domainItems.some((item) => item.hostname === activeDomain)) {
      activeDomain = (status.config && status.config.public_hostname) || domainsResp.current || (domainItems[0] && domainItems[0].hostname) || '';
    }
    if (activeDomain && (!status.config || status.config.public_hostname !== activeDomain)) {
      try {
        status = await api.saas.status(activeDomain);
      } catch (error) {
        // 保留默认状态，页面仍可展示本地配置。
      }
    }
    selectedSaasDomain = activeDomain;
    const fullConfig = Object.assign({}, cfgResp.config || {}, status.config || {});
    status.config = fullConfig;
    const readonlyDomain = status.domain_source === 'cloudflare';
    const profileDomain = status.domain_source === 'profile';
    const inactiveDomain = status.current === false;
    const meta = phaseMeta(status.phase);
    const cf = status.cloudflare || {};
    const ch = cf.custom_hostname;
    const verification = status.verification;
    const warning = status.interrupted
      ? '<div class="warning-banner">' + CFT.icon('alert') + '<span><strong>上次配置被中断。</strong>请先点击「重新验证」确认当前链路，再决定继续配置或回滚。' +
        ' <button class="topcoat-button topcoat-button--sm" data-act="resume" type="button">继续配置（幂等重跑）</button></span></div>'
      : (status.last_error
        ? '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') + '<span>' + CFT.escape(status.last_error) + '</span></div>'
        : '');
    const cfError = cf.error ? '<div class="warning-banner">' + CFT.icon('alert') + '<span>Cloudflare 读取失败：' + CFT.escape(cf.error) + '</span></div>' : '';
    const readonlyNotice = readonlyDomain
      ? '<div class="warning-banner">' + CFT.icon('info') + '<span>当前查看的是 Cloudflare 上已有的 SaaS 配置。可点击「应用 / 重置加速」按该域名的现有配置重新下发 DNS 记录，或点击「一键配置」补齐参数；执行后会切换为该域名的本地配置。</span></div>'
      : (profileDomain
        ? '<div class="warning-banner">' + CFT.icon('info') + '<span>当前查看的是已保存域名配置，尚未切换为生效配置。点击「应用 / 重置加速」会重新预检并下发该域名的 DNS / Custom Hostname 配置。</span></div>'
        : (inactiveDomain
          ? '<div class="warning-banner">' + CFT.icon('info') + '<span>该域名来自 DNS 页面或 Tunnel ingress，尚未保存完整 SaaS 配置。点击「一键配置」补齐参数；保存后再用「应用 / 重置加速」下发。</span></div>'
          : ''));
    const sslExpire = ch && ch.expires_on ? CFT.fmt.date(ch.expires_on) : '—';
    const hasAddressConfig = !!(fullConfig.public_hostname && fullConfig.fallback_origin && fullConfig.acceleration_hostname);
    const historyCard = (readonlyDomain || inactiveDomain) ? '' :
      '<div class="topcoat-card" style="margin-top:14px;"><div class="topcoat-card__body">' +
        '<div class="section-title">操作历史 <span class="count">最近 ' + history.length + ' 条</span></div>' +
        historyList(history) +
      '</div></div>';
    const viewDomains = domainItems.slice();
    if (activeDomain && !viewDomains.some((item) => item.hostname === activeDomain)) {
      viewDomains.unshift({ hostname: activeDomain, status: 'local', source: status.domain_source || 'local' });
    }
    const domainStatusLabel = { configured: '已保存', saved: '待应用', dns_only: '仅 DNS', route_only: '仅隧道路由', disabled: '未启用', local: '本地配置' };
    const domainOptions = viewDomains.map(function (item) {
      const badges = [];
      if (item.status) badges.push(domainStatusLabel[item.status] || item.status);
      if (item.ssl_status) badges.push('SSL ' + item.ssl_status);
      if (item.current) badges.push('当前生效');
      else if (item.source === 'profile') badges.push('已保存域名');
      return '<option value="' + CFT.escape(item.hostname) + '"' + (item.hostname === activeDomain ? ' selected' : '') + '>' +
        CFT.escape(item.hostname) + (badges.length ? ' · ' + CFT.escape(badges.join(' · ')) : '') + '</option>';
    }).join('');
    const domainBar = '<div class="topcoat-card saas-domain-bar"><div class="topcoat-card__body">' +
      '<div class="saas-domain-bar__main"><div class="saas-domain-bar__label">' + CFT.icon('globe') + '<span>查看域名</span></div>' +
        (domainOptions
          ? '<select class="topcoat-select mono" id="saas-domain-select" aria-label="切换 SaaS 域名">' + domainOptions + '</select>'
          : '<span class="muted fs-12">尚未发现可查看的 SaaS 域名</span>') +
        '<button class="topcoat-button topcoat-button--sm" data-act="domain-sync" type="button">' + CFT.icon('refresh') + '同步状态</button>' +
        (readonlyDomain ? '<span class="topcoat-badge topcoat-badge--info">Cloudflare 现有配置</span>' : (profileDomain ? '<span class="topcoat-badge topcoat-badge--warn">已保存 · 未生效</span>' : (inactiveDomain ? '<span class="topcoat-badge topcoat-badge--warn">尚未应用</span>' : (activeDomain ? '<span class="topcoat-badge topcoat-badge--success">当前生效</span>' : '<span class="topcoat-badge topcoat-badge--muted">未配置</span>')))) +
      '</div>' +
      '<div class="saas-domain-bar__meta">' +
        (domainsResp.error ? 'Cloudflare 域名列表读取失败：' + CFT.escape(domainsResp.error) : (viewDomains.length ? '已同步本地保存域名、DNS 域名和 Cloudflare Custom Hostname；切换域名不会修改线上配置' : '尚未发现可配置域名；请先在内网穿透中添加应用路由，或完成一键配置')) +
        (status.synced_at ? ' · 同步于 ' + CFT.escape(CFT.fmt.time(status.synced_at)) : '') +
      '</div></div></div>';

    view.innerHTML =
      '<div class="page-header">' +
        '<div><div class="page-title-row"><div class="page-title">SaaS 加速</div>' +
          '<span class="topcoat-badge topcoat-badge--' + meta.tone + '">' + CFT.escape(meta.label) + '</span>' +
          (status.current === false
            ? (profileDomain
              ? '<span class="topcoat-badge topcoat-badge--info">该域名已保存</span>'
              : (readonlyDomain
                ? '<span class="topcoat-badge topcoat-badge--info">Cloudflare 现有域名</span>'
                : '<span class="topcoat-badge topcoat-badge--warn">该域名待应用</span>'))
            : (status.enabled ? '<span class="topcoat-badge topcoat-badge--success">总开关已启用</span>' : '<span class="topcoat-badge topcoat-badge--muted">总开关未启用</span>')) +
        '</div>' +
        '<div class="page-subtitle">Cloudflare for SaaS 回源 + 优选入口：先验证证书，再切流加速；内网穿透、测速与 DNS 更新保持独立。</div></div>' +
        '<div class="page-actions">' +
          '<button class="topcoat-button topcoat-button--cta" data-act="wizard" type="button">' + CFT.icon('zap') + '一键配置</button>' +
          '<button class="topcoat-button" data-act="domain-apply" type="button"' + (activeDomain ? '' : ' disabled') + '>' + CFT.icon('refresh') + '应用 / 重置加速</button>' +
          '<button class="topcoat-button" data-act="verify" type="button"' + (readonlyDomain || inactiveDomain ? ' disabled title="先应用 / 切换该域名后再验证"' : '') + '>' + CFT.icon('shield') + '重新验证</button>' +
          '<button class="topcoat-button" data-act="refresh" type="button" ' + (readonlyDomain || inactiveDomain || status.phase !== 'active' ? 'disabled' : '') + '>' + CFT.icon('refresh') + '刷新优选</button>' +
          '<button class="topcoat-button" data-act="tokens" type="button">' + CFT.icon('key') + '账号凭证</button>' +
          '<button class="topcoat-button topcoat-button--ghost" data-act="diag" type="button">' + CFT.icon('download') + '诊断</button>' +
        '</div>' +
      '</div>' +
      domainBar + warning + readonlyNotice + cfError +
      '<div class="topcoat-card" style="margin-top:14px;"><div class="topcoat-card__body">' +
        '<div class="section-title">加速链路 <span class="count">两阶段切换</span></div>' +
        chainDiagram(status) +
        '<div class="saas-chain-note">' + CFT.icon('info') + '<span>Cloudflare 边缘 IP 只允许写在独立加速入口；访问域名与加速入口必须 DNS only。切流失败会自动指回回退源，Custom Hostname 保留。</span></div>' +
        '<div class="saas-risk-list">' +
          '<div>' + CFT.icon('alert') + '<span>会修改 Cloudflare DNS 与 SSL/TLS 自定义主机名配置，可能影响线上访问。</span></div>' +
          '<div>' + CFT.icon('info') + '<span>加速入口和访问域名必须保持 DNS only（灰云），否则优选不会生效。</span></div>' +
          '<div>' + CFT.icon('shield') + '<span>回退源必须保持 Proxied（橙云），否则 SaaS 无法回源到 Tunnel。</span></div>' +
          '<div>' + CFT.icon('route') + '<span>验证阶段访问域名先指向回退源，证书激活后再切到优选入口，切换期间回退链路可用。</span></div>' +
          '<div>' + CFT.icon('layers') + '<span>访问域名与 SaaS 域名同账号时可能触发 O2O 限制，工具优先使用两阶段验证。</span></div>' +
        '</div>' +
      '</div></div>' +
      '<div class="stat-grid" style="margin-top:14px;">' +
        '<div class="stat-card"><div class="stat-label">' + CFT.icon('globe') + 'Custom Hostname</div>' +
          '<div class="stat-value stat-value--sm">' + (ch ? CFT.escape(ch.status || '—') : '未创建') + '</div>' +
          '<div class="stat-meta">' + (ch ? statusBadge((ch.ssl_status || '') === 'active', 'SSL active', 'SSL ' + (ch.ssl_status || 'unknown')) : '运行一键配置后创建') + '</div></div>' +
        '<div class="stat-card"><div class="stat-label">' + CFT.icon('shield') + '证书到期</div>' +
          '<div class="stat-value stat-value--sm mono">' + CFT.escape(sslExpire) + '</div>' +
          '<div class="stat-meta">' + (verification && verification.cloudflare ? CFT.escape(verification.cloudflare.message || '') : '等待验证') + '</div></div>' +
        '<div class="stat-card"><div class="stat-label">' + CFT.icon('check') + '最近验证</div>' +
          '<div class="stat-value stat-value--sm">' + (verification ? (verification.ok ? '全部通过' : '存在问题') : '未验证') + '</div>' +
          '<div class="stat-meta">' + (status.last_verified_at ? CFT.fmt.time(status.last_verified_at) : '—') + '</div></div>' +
        '<div class="stat-card"><div class="stat-label">' + CFT.icon('clock') + '下次刷新</div>' +
          '<div class="stat-value stat-value--sm">' + (status.next_refresh_at ? CFT.fmt.relative(status.next_refresh_at) : '未开启') + '</div>' +
          '<div class="stat-meta">' + (status.last_refresh_at ? '上次 ' + CFT.fmt.time(status.last_refresh_at) : '—') +
            (status.refresh_failures ? ' · <span class="bad">连续失败 ' + status.refresh_failures + '</span>' : '') + '</div></div>' +
      '</div>' +
      '<div id="saas-address-test-card" class="topcoat-card" style="margin-top:14px;' + (hasAddressConfig ? '' : 'display:none;') + '">' + addressTestCard(null, false) + '</div>' +
      '<div class="saas-two-col" style="margin-top:14px;">' +
        '<div class="topcoat-card"><div class="topcoat-card__body">' +
          '<div class="section-title">端到端验证</div>' + verificationChecks(verification) +
        '</div></div>' +
        '<div class="topcoat-card"><div class="topcoat-card__body">' +
          '<div class="section-title">当前配置</div>' + configCard(status) +
        '</div></div>' +
      '</div>' +
      '<div class="topcoat-card" style="margin-top:14px;"><div class="topcoat-card__body">' +
        '<div class="section-title">DNS 记录</div>' +
        '<div class="section-note" style="margin-bottom:10px;">访问域名、加速入口、回退源的关键记录；验证 TXT 由 Custom Hostname 详情接口返回后自动写入。</div>' +
        recordTable('回退源 · ' + (status.chain.fallback_origin || ''), cf.record_groups && cf.record_groups.fallback, '一键配置后自动创建 CNAME → cfargotunnel.com') +
        recordTable('加速入口 · ' + (status.chain.acceleration_hostname || ''), cf.record_groups && cf.record_groups.acceleration, 'CNAME 优选域名或优选 IP（DNS only）') +
        recordTable('访问域名 · ' + (status.chain.public_hostname || ''), cf.record_groups && cf.record_groups.customer, '证书激活前指向回退源，激活后指向加速入口') +
      '</div></div>' +
      historyCard;

    const action = async (button, label, fn) => {
      CFT.setBusy(button, true, label);
      try {
        await fn();
      } catch (error) {
        CFT.toast(error.message || '操作失败', 'error');
      } finally {
        CFT.setBusy(button, false);
      }
    };

    view.querySelector('[data-act="wizard"]').onclick = () => openWizard(selectedSaasDomain).catch((error) => CFT.toast(error.message, 'error'));
    const applyDomainButton = view.querySelector('[data-act="domain-apply"]');
    if (applyDomainButton) {
      applyDomainButton.onclick = async (event) => {
        const button = event.currentTarget;
        if (!selectedSaasDomain) {
          CFT.toast('请先选择一个域名', 'warn');
          return;
        }
        const confirmed = await CFT.confirm({
          title: '应用 / 重置 SaaS 加速',
          message: '将按 ' + selectedSaasDomain + ' 的保存配置重新预检，并下发访问域名、回退源、加速入口 DNS 记录与 Custom Hostname。该操作可能修改线上 DNS 和 Tunnel ingress，是否继续？',
          confirmText: '执行',
          danger: true
        });
        if (!confirmed) return;
        await action(button, '启动中…', async () => {
          const result = await api.saas.applyDomain(selectedSaasDomain);
          CFT.toast(result.message || '任务已启动', 'success');
          showProgress(result.job_id);
        });
      };
    }
    const domainSelect = view.querySelector('#saas-domain-select');
    if (domainSelect) {
      domainSelect.onchange = () => {
        selectedSaasDomain = domainSelect.value;
        render(view).catch((error) => CFT.toast(error.message, 'error'));
      };
    }
    const domainSync = view.querySelector('[data-act="domain-sync"]');
    if (domainSync) {
      domainSync.onclick = (event) => action(event.currentTarget, '同步中…', async () => {
        await render(view);
      });
    }

    function paintAddressTest() {
      const card = view.querySelector('#saas-address-test-card');
      if (!card) return;
      card.innerHTML = addressTestCard(addressResult, addressTesting);
      const button = card.querySelector('[data-act="address-test"]');
      if (button) button.onclick = () => runAddressTest(true);
    }

    async function runAddressTest(manual) {
      if (addressTesting) return;
      addressTesting = true;
      paintAddressTest();
      try {
        addressResult = await api.saas.addressTest(fullConfig);
        if (manual) CFT.toast(addressResult.ok ? '加速地址测试通过' : '部分地址存在问题，请查看测试结果', addressResult.ok ? 'success' : 'warn', 6000);
      } catch (error) {
        addressResult = { ok: false, items: [], warnings: [error.message], checked_at: new Date().toISOString() };
        if (manual) CFT.toast(error.message, 'error', 7000);
      } finally {
        addressTesting = false;
        paintAddressTest();
      }
    }

    paintAddressTest();
    if (fullConfig.public_hostname && fullConfig.fallback_origin && fullConfig.acceleration_hostname && fullConfig.saas_zone_id && fullConfig.customer_zone_id) {
      runAddressTest(false);
    }

    const resumeButton = view.querySelector('[data-act="resume"]');
    if (resumeButton) {
      resumeButton.onclick = () => openWizard(selectedSaasDomain).catch((error) => CFT.toast(error.message, 'error'));
    }
    view.querySelector('[data-act="verify"]').onclick = (event) => action(event.currentTarget, '验证中…', async () => {
      const result = await api.saas.verify(true);
      CFT.toast(result.ok ? '五项验证全部通过' : '验证未通过：' + (result.errors || []).join('；'), result.ok ? 'success' : 'error', 8000);
      await render(view);
    });
    const refreshButton = view.querySelector('[data-act="refresh"]');
    if (refreshButton) {
      refreshButton.onclick = (event) => action(event.currentTarget, '刷新中…', async () => {
        const result = await api.saas.refresh();
        CFT.toast(result.message || '优选入口已刷新', result.ok ? 'success' : 'warn');
        await render(view);
      });
    }
    view.querySelector('[data-act="diag"]').onclick = (event) => action(event.currentTarget, '导出中…', async () => {
      const data = await api.saas.diagnostics();
      CFT.downloadText('saas-diagnostics-' + new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-') + '.json', JSON.stringify(data, null, 2), 'application/json');
    });
    view.querySelector('[data-act="tokens"]').onclick = () => openTokens().catch((error) => CFT.toast(error.message, 'error'));
    CFT.$$('[data-act="rollback"]', view).forEach((button) => {
      button.onclick = async () => {
        const answer = await confirmRollback(button.dataset.delete === '1', (status.chain && status.chain.public_hostname) || '');
        if (!answer || !answer.ok) return;
        await action(button, '回滚中…', async () => {
          await api.saas.rollback({
            change_id: button.dataset.id,
            delete_custom_hostname: answer.deleteCustomHostname,
            restore_tunnel_ingress: answer.restoreTunnelIngress
          });
          CFT.toast(answer.deleteCustomHostname ? '已回滚，并删除本次创建的 Custom Hostname' : '已回滚到变更前配置', 'success');
          await render(view);
        });
      };
    });
    return null;
  }

  /* ---------------- 一键配置向导 ---------------- */

  async function openWizard(domain) {
    const target = domain || selectedSaasDomain;
    const [status, cfgResp, tunnelResp, zoneResp, domainResp] = await Promise.all([
      api.saas.status(target || undefined).catch(() => api.saas.status()),
      api.saas.config(),
      api.tunnel.cloudflareTunnels().catch(() => ({ tunnels: [] })),
      api.dns.domains().catch(() => ({ zones: [] })),
      api.speedtest.domains().catch(() => ({ domains: [] }))
    ]);
    const zones = (zoneResp.zones || []).filter((zone) => zone.enabled !== false);
    const tunnels = tunnelResp.tunnels || [];
    const domains = domainResp.domains || [];
    const saved = cfgResp.config || {};
    const current = status.config || {};
    const form = Object.assign({}, saved, current);
    if (target && !form.public_hostname) form.public_hostname = target;
    form.saas_zone_id = form.saas_zone_id || '';
    form.customer_zone_id = form.customer_zone_id || '';
    form.tunnel_id = form.tunnel_id || (tunnels[0] && tunnels[0].id) || '';
    form.acceleration_mode = form.acceleration_mode || 'cname';
    form.ssl_method = form.ssl_method || 'txt';
    form.ttl = form.ttl || 300;
    form.record_count = form.record_count || 2;
    form.verify_path = form.verify_path || '/';
    form.verify_expect_status = form.verify_expect_status || 200;
    form.activation_timeout_secs = form.activation_timeout_secs || 600;
    form.refresh_cron = form.refresh_cron || '0 55 */6 * * *';
    form.auto_refresh = form.auto_refresh !== false;
    form.rollback_on_failure = form.rollback_on_failure !== false;
    form.ingress_service = form.ingress_service || 'http://127.0.0.1:8080';
    form.allow_ingress_write = !!form.allow_ingress_write;

    const wizard = {
      step: 1,
      form: form,
      zones: zones,
      tunnels: tunnels,
      domains: domains,
      detail: null,
      detailLoading: false,
      manualHostname: false,
      preflight: null,
      plan: null,
      busy: false
    };

    const modal = CFT.modal({
      title: 'SaaS 一键配置向导',
      wide: true,
      closable: true,
      body: '<div id="saas-wizard-body"></div>',
      footer: '<button class="topcoat-button" data-wiz="prev" type="button">上一步</button>' +
        '<div class="flex-1"></div>' +
        '<button class="topcoat-button topcoat-button--ghost" data-wiz="cancel" type="button">取消</button>' +
        '<button class="topcoat-button topcoat-button--cta" data-wiz="next" type="button">下一步</button>'
    });
    const body = modal.el.querySelector('#saas-wizard-body');
    const prev = modal.el.querySelector('[data-wiz="prev"]');
    const next = modal.el.querySelector('[data-wiz="next"]');
    const cancel = modal.el.querySelector('[data-wiz="cancel"]');
    cancel.onclick = () => modal.close();

    const zoneById = (id) => zones.find((zone) => zone.id === id);
    const zoneName = (id) => (zoneById(id) || {}).name || '';

    function zoneForHostname(hostname) {
      const host = String(hostname || '').trim().toLowerCase().replace(/\.$/, '');
      if (!host) return null;
      return zones
        .filter((zone) => {
          const name = String(zone.name || '').toLowerCase();
          return host === name || host.endsWith('.' + name);
        })
        .sort((a, b) => String(b.name).length - String(a.name).length)[0] || null;
    }

    function deriveAutoConfig(forceNames, forceFallback) {
      // 表单变化后旧地址测试结果就失效，避免把上一个域名的回退源警告带到当前表单。
      if (wizard) wizard.addressTest = null;
      const publicHost = String(wizard.form.public_hostname || '').trim().toLowerCase();
      let customer = zoneForHostname(publicHost) || zoneById(wizard.form.customer_zone_id);
      if (!customer) customer = zones.find((zone) => zone.id !== wizard.form.saas_zone_id) || zones[0];
      let saas = zoneById(wizard.form.saas_zone_id);
      if (!saas || (customer && saas.id === customer.id)) {
        saas = zones.find((zone) => !customer || zone.id !== customer.id) || saas || zones[0];
      }
      if (customer) {
        wizard.form.customer_zone_id = customer.id;
        wizard.form.customer_zone_name = customer.name;
      }
      if (saas) {
        wizard.form.saas_zone_id = saas.id;
        wizard.form.saas_zone_name = saas.name;
      }
      const prefix = (publicHost.split('.')[0] || 'app').replace(/[^a-z0-9-]/gi, '').toLowerCase() || 'app';
      if (saas) {
        const fallback = String(wizard.form.fallback_origin || '').trim().toLowerCase();
        const fallbackInSaasZone = fallback === saas.name.toLowerCase() || fallback.endsWith('.' + saas.name.toLowerCase());
        // Fallback Origin 是 SaaS Zone 级别的共享配置，同一 Zone 的多个访问域名必须共用一个回退源。
        // 普通表单变化只校验，不反复重写；点「重新生成」才强制使用 fallback.<saas> 规范值。
        if (forceFallback || !fallbackInSaasZone) {
          wizard.form.fallback_origin = 'fallback.' + saas.name;
        }
        // 加速入口按当前访问域名前缀生成，保证两个域名各自有关联的加速入口；
        // 手动填写过则只在点「重新生成」时覆盖。
        const accel = String(wizard.form.acceleration_hostname || '').trim().toLowerCase();
        const accelInSaasZone = accel === saas.name.toLowerCase() || accel.endsWith('.' + saas.name.toLowerCase());
        // `js.<saas>` 是上一版所有域名共用的旧默认值，打开向导后按当前访问域名迁移为独立入口。
        if (forceNames || !accelInSaasZone || accel === 'js.' + saas.name.toLowerCase()) {
          wizard.form.acceleration_hostname = prefix + '.js.' + saas.name;
        }
      }
    }

    function underZone(host, zone) {
      const name = String(host || '').trim().toLowerCase().replace(/\.$/, '');
      const suffix = String(zone || '').trim().toLowerCase().replace(/\.$/, '');
      return !!suffix && (name === suffix || name.endsWith('.' + suffix));
    }

    function preferredCandidates() {
      const publicHost = String(wizard.form.public_hostname || '').trim().toLowerCase().replace(/\.$/, '');
      const saasZone = zoneName(wizard.form.saas_zone_id);
      const customerZone = zoneName(wizard.form.customer_zone_id);
      const excluded = new Set([
        publicHost,
        String(wizard.form.fallback_origin || '').trim().toLowerCase().replace(/\.$/, ''),
        String(wizard.form.acceleration_hostname || '').trim().toLowerCase().replace(/\.$/, '')
      ]);
      const seen = new Set();
      return domains
        .filter((domain) => domain.enabled !== false)
        .map((domain) => {
          const host = String(domain.domain || '').trim().toLowerCase().replace(/\.$/, '');
          const latency = Number(domain.latest_latency_ms);
          const loss = Number(domain.latest_loss_rate || 0);
          const nodes = Number(domain.node_count || 0);
          return { host: host, latency: latency, loss: loss, nodes: nodes, score: latency + loss * 400 };
        })
        .filter((item) => item.host && item.latency > 0 && !excluded.has(item.host) && !underZone(item.host, saasZone) && !underZone(item.host, customerZone))
        .filter((item) => seen.has(item.host) ? false : (seen.add(item.host), true))
        .sort((a, b) => (a.score - b.score) || (b.nodes - a.nodes))
        .slice(0, 8);
    }

    function autoPreferredTarget() {
      const candidates = preferredCandidates();
      return candidates.length ? candidates[0].host : 'www.cloudflare.com';
    }

    deriveAutoConfig(false);
    if (form.acceleration_mode === 'cname' &&
        (!String(form.preferred_target || '').trim() || String(form.preferred_target).toLowerCase() === 'www.visa.cn')) {
      // 旧版本把 www.visa.cn 当作默认值；它不是稳定的 Cloudflare CNAME 目标，自动迁移。
      form.preferred_target = autoPreferredTarget();
    }

    async function loadTunnel(id) {
      const previousTunnel = wizard.lastTunnelId;
      wizard.lastTunnelId = id;
      wizard.detailLoading = true;
      renderWizard();
      try {
        wizard.detail = id ? await api.tunnel.cloudflareTunnel(id) : null;
      } catch (error) {
        wizard.detail = { error: error.message, routes: [] };
      }
      wizard.detailLoading = false;
      const routes = (wizard.detail && wizard.detail.routes) || [];
      const hostnames = routes
        .filter((route) => !route.path || route.path === '/' || route.path === '')
        .map((route) => route.hostname)
        .filter(Boolean);
      const changed = !!previousTunnel && previousTunnel !== id;
      if (changed) {
        wizard.manualHostname = false;
        wizard.form.public_hostname = hostnames[0] || '';
        if (hostnames.length) wizard.form.allow_ingress_write = false;
        deriveAutoConfig(true);
      } else if (hostnames.length && !wizard.form.public_hostname) {
        wizard.manualHostname = false;
        wizard.form.public_hostname = hostnames[0];
        wizard.form.allow_ingress_write = false;
        deriveAutoConfig(true);
      } else {
        deriveAutoConfig(false);
      }
      renderWizard();
    }

    function stepDots() {
      const labels = ['隧道与入口', 'Zone 与域名', '优选与验证', '预检与执行'];
      return '<div class="wizard-steps">' + labels.map(function (label, index) {
        const number = index + 1;
        return '<div class="wizard-step ' + (wizard.step === number ? 'is-active' : (wizard.step > number ? 'is-done' : '')) + '">' +
          '<span class="wizard-step__number">' + (wizard.step > number ? '✓' : number) + '</span>' +
          '<span>' + CFT.escape(label) + '</span></div>';
      }).join('') + '</div>';
    }

    function hostComposeHtml(hostname) {
      if (!zones.length) return '';
      const host = String(hostname || '').trim().toLowerCase().replace(/\.$/, '');
      const matched = zoneForHostname(host);
      const selected = matched || zones[0];
      let prefix = '';
      if (matched) {
        const zoneName = String(matched.name || '').toLowerCase();
        prefix = host === zoneName ? '@' : host.slice(0, -(zoneName.length + 1));
      }
      const options = zones.map(function (zone) {
        return '<option value="' + CFT.escape(zone.id) + '"' + (zone.id === selected.id ? ' selected' : '') + '>' + CFT.escape(zone.name) + '</option>';
      }).join('');
      return '<div class="cf-host-compose saas-host-compose">' +
        '<input class="topcoat-input mono" data-public-prefix value="' + CFT.escape(prefix) + '" placeholder="前缀，例如 oes" autocomplete="off" aria-label="公网域名前缀">' +
        '<span class="cf-host-compose__dot">.</span>' +
        '<select class="topcoat-select mono" data-public-zone aria-label="公网域名主域名">' + options + '</select>' +
        '</div><div class="topcoat-hint">通过「前缀 + 主域名」自动拼接公网域名；也可以直接修改下方完整域名。</div>';
    }

    function step1() {
      const detail = wizard.detail;
      const routes = (detail && detail.routes) || [];
      const selectedTunnel = tunnels.find((tunnel) => tunnel.id === wizard.form.tunnel_id);
      const hostnames = routes
        .filter((route) => !route.path || route.path === '/' || route.path === '')
        .map((route) => route.hostname)
        .filter(Boolean);
      const currentHost = String(wizard.form.public_hostname || '').toLowerCase();
      const showManual = !hostnames.length || wizard.manualHostname || !hostnames.some(function (host) { return host.toLowerCase() === currentHost; });
      const tunnelOptions = tunnels.map(function (tunnel) {
        return '<option value="' + CFT.escape(tunnel.id) + '" ' + (tunnel.id === wizard.form.tunnel_id ? 'selected' : '') + '>' +
          CFT.escape(tunnel.name || '未命名隧道') + (tunnel.status ? ' · ' + CFT.escape(tunnel.status) : '') + '</option>';
      }).join('');
      return '<div class="form-grid">' +
        '<div class="topcoat-field form-span-2"><label class="topcoat-label">复用哪个 Tunnel</label>' +
          '<select class="topcoat-select" name="tunnel_id">' + (tunnelOptions || '<option value="">请先在「内网穿透」配置 Tunnel</option>') + '</select>' +
          '<div class="section-note">' +
            (selectedTunnel
              ? '状态：' + CFT.escape(selectedTunnel.status || '未知') + ' · 连接：' + CFT.escape(String(selectedTunnel.connections || 0)) + ' · 配置来源：' + CFT.escape(selectedTunnel.config_src || '未知') + '。'
              : '') +
            'SaaS 只改变入站 DNS 与 Custom Hostname，Tunnel 连接器本身不重启、不替换。</div></div>' +
        (wizard.form.tunnel_id ? '<div class="topcoat-field form-span-2"><label class="topcoat-label">公网主机名（来自 Tunnel ingress）</label>' +
          (wizard.detailLoading ? CFT.loading('正在读取 ingress…') :
            (hostnames.length
              ? '<select class="topcoat-select" name="public_hostname_pick"><option value=""' + (showManual ? ' selected' : '') + '>手动输入其他域名</option>' +
                hostnames.map(function (host) {
                  return '<option value="' + CFT.escape(host) + '"' + (!showManual && host.toLowerCase() === currentHost ? ' selected' : '') + '>' + CFT.escape(host) + '</option>';
                }).join('') + '</select>'
              : '') +
            (showManual ? '<input class="topcoat-input mono" name="public_hostname" style="' + (hostnames.length ? 'margin-top:6px;' : '') + '" value="' + CFT.escape(wizard.form.public_hostname || '') + '" placeholder="例如 oes.777171.xyz">' +
              (zones.length ? '<div style="margin-top:8px;">' + hostComposeHtml(wizard.form.public_hostname) + '</div>' : '') : '')) +
          '<div class="section-note">' + (detail && detail.error ? CFT.escape(detail.error) : (hostnames.length ? '已从该 Tunnel 的 ingress 自动加载 ' + hostnames.length + ' 个域名；选择后会自动识别客户 Zone 并生成回退源/加速入口。' : '该 Tunnel 暂无根路径 ingress；可以手动输入，或开启下方自动补全。')) + '</div></div>' : '') +
        '<div class="topcoat-field form-span-2"><label class="topcoat-checkbox"><input type="checkbox" name="allow_ingress_write" ' + (wizard.form.allow_ingress_write ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>允许自动补全 Tunnel ingress（写入 Cloudflare 远程配置）</span></label>' +
          '<div class="section-note">默认关闭；仅在缺少公网主机名时使用。会保留 catch-all，失败自动恢复原 ingress 快照。</div></div>' +
        '<div class="topcoat-field form-span-2" data-ingress-service style="' + (wizard.form.allow_ingress_write ? '' : 'display:none;') + '"><label class="topcoat-label">源站服务地址</label>' +
          '<input class="topcoat-input mono" name="ingress_service" value="' + CFT.escape(wizard.form.ingress_service || '') + '" placeholder="http://127.0.0.1:8080">' +
          '<div class="section-note">支持 http://、https://、tcp://、ssh://、unix:、http_status:。</div></div>' +
      '</div>';
    }

    function step2() {
      const customerZone = zoneById(wizard.form.customer_zone_id);
      const zoneOptions = zones.map(function (zone) {
        const isCustomer = !!customerZone && zone.id === customerZone.id;
        return '<option value="' + CFT.escape(zone.id) + '" data-name="' + CFT.escape(zone.name) + '" ' +
          (zone.id === wizard.form.saas_zone_id ? 'selected' : '') + (isCustomer ? ' disabled' : '') + '>' +
          CFT.escape(zone.name) + ' · ' + CFT.escape(zone.id.slice(0, 8)) + '…' +
          (isCustomer ? '（客户 Zone，不可选）' : '') + '</option>';
      }).join('');
      return '<div class="form-grid">' +
        '<div class="topcoat-field form-span-2"><div class="saas-auto-banner">' + CFT.icon('zap') +
          '<span>已按「' + CFT.escape(wizard.form.public_hostname || '访问域名') + '」自动识别客户 Zone，并生成回退源与加速入口。选择加速主域名后会重新推导。</span></div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">加速主域名（SaaS Zone）</label>' +
          '<select class="topcoat-select" name="saas_zone_id">' + zoneOptions + '</select>' +
          '<div class="section-note">必须已启用 Cloudflare for SaaS；回退源和加速入口会自动落在这个 Zone 下。</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">客户访问 Zone <span class="topcoat-badge topcoat-badge--success">自动识别</span></label>' +
          '<div class="auto-readonly mono">' + CFT.escape(customerZone ? customerZone.name : '等待访问域名匹配') + '</div>' +
          '<input type="hidden" name="customer_zone_id" value="' + CFT.escape(wizard.form.customer_zone_id || '') + '">' +
          '<div class="section-note">由访问域名后缀匹配；访问域名必须位于该 Zone，且不能与 SaaS Zone 相同。客户访问 Zone 会显示但不可选；同一 SaaS Zone 可承载多个访问域名。</div></div>' +
        '<div class="topcoat-field form-span-2"><label class="topcoat-label">访问主机名</label>' +
          '<input class="topcoat-input mono" name="public_hostname" value="' + CFT.escape(wizard.form.public_hostname || '') + '" placeholder="oes.777171.xyz">' +
          (zones.length ? '<div style="margin-top:8px;">' + hostComposeHtml(wizard.form.public_hostname) + '</div>' : '') +
          '<div class="section-note">来自 Tunnel ingress 的选择结果；也可以按「前缀 + 主域名」自动拼接，修改后会重新识别客户 Zone。</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">回退源主机名 <span class="topcoat-badge topcoat-badge--info">自动</span></label>' +
          '<div class="input-with-button"><input class="topcoat-input mono" name="fallback_origin" value="' + CFT.escape(wizard.form.fallback_origin || '') + '" placeholder="oes.e11.de5.net"><button class="topcoat-button topcoat-button--sm" data-wiz="auto-fallback" type="button">重新生成</button></div>' +
          '<div class="section-note">SaaS Zone 下，Proxied CNAME 到当前 Tunnel 的 cfargotunnel.com。</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">加速入口主机名 <span class="topcoat-badge topcoat-badge--info">自动</span></label>' +
          '<div class="input-with-button"><input class="topcoat-input mono" name="acceleration_hostname" value="' + CFT.escape(wizard.form.acceleration_hostname || '') + '" placeholder="js.e11.de5.net"><button class="topcoat-button topcoat-button--sm" data-wiz="auto-accel" type="button">重新生成</button></div>' +
          '<div class="section-note">SaaS Zone 下，DNS only；访问域名切流后 CNAME 到这里。</div></div>' +
        '<div class="form-span-2"><div class="warning-banner">' + CFT.icon('info') +
          '<span><strong>两阶段切换：</strong>先把访问域名 CNAME 到回退源，创建 Custom Hostname 并完成 TXT/HTTP 验证；证书 active 后才切到加速入口。O2O 场景不要先指向优选入口。</span></div></div>' +
      '</div>';
    }

    function addressTestRows() {
      const result = wizard.addressTest;
      if (wizard.addressTesting) return CFT.loading('正在解析并测试加速地址…');
      if (!result) return '<div class="section-note">测试会并发检查访问域名、回退源、加速入口与优选目标的 DNS、Cloudflare 边缘和 HTTPS 响应。</div>';
      return '<div class="saas-address-grid">' + (result.items || []).map(function (item) {
        const pending = !!item.expected_pending || (item.role === 'preferred' && (!item.dns_ok || !item.cloudflare));
        const tone = pending ? 'pending' : (item.dns_ok && item.cloudflare ? 'ok' : 'bad');
        const badge = pending
          ? (item.role === 'acceleration' ? '待创建' : '待确认')
          : (tone === 'ok' ? 'CF 边缘' : '异常');
        const http = item.http_status ? 'HTTP ' + item.http_status : (item.http_ok ? 'HTTPS 可达' : '未探测');
        return '<div class="saas-address-item saas-address-item--' + tone + '">' +
          '<div class="saas-address-item__head"><strong>' + CFT.escape(item.label) + '</strong>' +
            '<span class="mono fs-11">' + CFT.escape(item.hostname) + '</span>' +
            '<span class="topcoat-badge topcoat-badge--' + (tone === 'ok' ? 'success' : tone === 'pending' ? 'warn' : 'danger') + '">' + CFT.escape(badge) + '</span></div>' +
          '<div class="saas-address-item__meta"><span>' + CFT.escape(item.dns_ok ? (item.dns_ips || []).join(', ') : item.message) + '</span></div>' +
          '<div class="saas-address-item__meta"><span>' + CFT.escape(http) + (item.latency_ms ? ' · ' + item.latency_ms + ' ms' : '') + '</span></div>' +
          '</div>';
      }).join('') + '</div>' +
        (result.warnings && result.warnings.length ? '<div class="saas-address-warnings">' + result.warnings.map(function (warning) { return '<div>' + CFT.icon('alert') + '<span>' + CFT.escape(warning) + '</span></div>'; }).join('') + '</div>' : '') +
        (result.suggested_preferred_target
          ? '<div class="saas-address-fix"><button class="topcoat-button topcoat-button--sm" data-wiz="fix-preferred" type="button">' +
            CFT.icon('zap') + '使用自动验证的优选域名：' + CFT.escape(result.suggested_preferred_target) + '</button></div>'
          : '');
    }

    function addressTestPanel() {
      return '<div class="saas-address-test form-span-2">' +
        '<div class="saas-address-test__head"><div><strong>' + CFT.icon('gauge') + '加速地址自动测试</strong>' +
          '<div class="fs-11 muted">并发检查 DNS、Cloudflare 边缘与 HTTPS；不修改任何线上配置。</div></div>' +
          '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-wiz="test-addresses" type="button"' + (wizard.addressTesting ? ' disabled' : '') + '>' + CFT.icon('play') + (wizard.addressTest ? '重新测试' : '开始测试') + '</button></div>' +
        addressTestRows() + '</div>';
    }

    function step3() {
      const domainOptions = domains.map(function (domain) {
        return '<option value="' + CFT.escape(domain.id) + '" ' + (domain.id === wizard.form.source_domain_id ? 'selected' : '') + '>' +
          CFT.escape(domain.domain) + (domain.last_best_ip ? ' · ' + CFT.escape(domain.last_best_ip) : '') + '</option>';
      }).join('');
      const preferredList = preferredCandidates();
      const preferredOptions = preferredList.map(function (item) {
        return '<option value="' + CFT.escape(item.host) + '" ' + (item.host === wizard.form.preferred_target ? 'selected' : '') + '>' +
          CFT.escape(item.host) + ' · ' + CFT.escape((item.latency || 0).toFixed(0)) + ' ms · ' +
          CFT.escape(String(item.nodes || 0)) + ' 节点</option>';
      }).join('');
      const isA = wizard.form.acceleration_mode === 'a';
      return '<div class="form-grid">' +
        '<div class="topcoat-field"><label class="topcoat-label">加速方式</label>' +
          '<select class="topcoat-select" name="acceleration_mode">' +
            '<option value="cname" ' + (!isA ? 'selected' : '') + '>CNAME 优选域名（推荐，自动跟随）</option>' +
            '<option value="a" ' + (isA ? 'selected' : '') + '>A 记录优选 IP（固定 IP 池）</option>' +
          '</select><div class="section-note">CNAME 模式适合长期使用；A 模式写入测速优选 IP，需定时刷新。</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">证书验证方式</label>' +
          '<select class="topcoat-select" name="ssl_method">' +
            '<option value="txt" ' + (wizard.form.ssl_method !== 'http' ? 'selected' : '') + '>TXT（推荐）</option>' +
            '<option value="http" ' + (wizard.form.ssl_method === 'http' ? 'selected' : '') + '>HTTP</option>' +
          '</select><div class="section-note">TXT 名称与值以 Custom Hostname 详情接口返回为准，不猜测。</div></div>' +
        '<div class="topcoat-field form-span-2" data-mode="cname" style="' + (isA ? 'display:none;' : '') + '"><label class="topcoat-label">优选域名（CNAME 目标） <span class="topcoat-badge topcoat-badge--info">自动</span></label>' +
          '<div class="input-with-button"><input class="topcoat-input mono" name="preferred_target" value="' + CFT.escape(wizard.form.preferred_target || '') + '" placeholder="例如 www.cloudflare.com"><button class="topcoat-button topcoat-button--sm" data-wiz="auto-preferred" type="button">自动选择</button></div>' +
          (preferredOptions ? '<select class="topcoat-select" name="preferred_target_pick" style="margin-top:8px;"><option value="">从最近测速结果选择…</option>' + preferredOptions + '</select>' : '') +
          '<div class="section-note">默认按最近测速延迟 / 稳定性自动选择，可直接修改；必须是域名，不能是 IP。</div></div>' +
        '<div class="form-span-2" data-mode="a" style="' + (isA ? '' : 'display:none;') + '"><div class="form-grid">' +
          '<div class="topcoat-field"><label class="topcoat-label">测速源域名（可选）</label>' +
            '<select class="topcoat-select" name="source_domain_id"><option value="">不关联，使用下方 IP</option>' + domainOptions + '</select>' +
            '<div class="section-note">选择后从最新测速结果取前 N 个 IP；留空则使用手动 IP。</div></div>' +
          '<div class="topcoat-field"><label class="topcoat-label">写入 A 记录数量</label>' +
            '<input class="topcoat-input" type="number" min="1" max="10" name="record_count" value="' + CFT.escape(String(wizard.form.record_count || 2)) + '"></div>' +
          '<div class="topcoat-field form-span-2"><label class="topcoat-label">优选 IP（每行一个，可留空由测速结果填充）</label>' +
            '<textarea class="topcoat-textarea mono" name="preferred_ips" rows="4" placeholder="104.16.0.1&#10;104.17.0.1">' + CFT.escape((wizard.form.preferred_ips || []).join('\n')) + '</textarea>' +
            '<div class="section-note">只接受 Cloudflare 边缘 IPv4；普通 DNS 更新不允许写这些 IP，SaaS 加速入口例外。</div></div>' +
        '</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">TTL</label>' +
          '<input class="topcoat-input" type="number" min="60" max="86400" name="ttl" value="' + CFT.escape(String(wizard.form.ttl || 300)) + '">' +
          '<div class="section-note">建议 60～300 秒，便于回退与刷新。</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">激活超时（秒）</label>' +
          '<input class="topcoat-input" type="number" min="60" max="1800" name="activation_timeout_secs" value="' + CFT.escape(String(wizard.form.activation_timeout_secs || 600)) + '">' +
          '<div class="section-note">等待 Custom Hostname / 证书 active 的最长时间。</div></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">验证路径</label>' +
          '<input class="topcoat-input mono" name="verify_path" value="' + CFT.escape(wizard.form.verify_path || '/') + '" placeholder="/"></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">期望状态码</label>' +
          '<input class="topcoat-input" type="number" min="100" max="599" name="verify_expect_status" value="' + CFT.escape(String(wizard.form.verify_expect_status || 200)) + '"></div>' +
        '<div class="topcoat-field form-span-2"><label class="topcoat-label">正文包含（可选）</label>' +
          '<input class="topcoat-input" name="verify_body_contains" value="' + CFT.escape(wizard.form.verify_body_contains || '') + '" placeholder="例如 ok 或站点标题"></div>' +
        '<div class="topcoat-field"><label class="topcoat-label">刷新 cron</label>' +
          '<input class="topcoat-input mono" name="refresh_cron" value="' + CFT.escape(wizard.form.refresh_cron || '0 55 */6 * * *') + '"></div>' +
        '<div class="topcoat-field"><label class="topcoat-checkbox"><input type="checkbox" name="auto_refresh" ' + (wizard.form.auto_refresh ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>定时刷新加速入口</span></label>' +
          '<label class="topcoat-checkbox" style="margin-top:10px;"><input type="checkbox" name="rollback_on_failure" ' + (wizard.form.rollback_on_failure ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>切流验证失败自动回退</span></label></div>' +
        addressTestPanel() +
      '</div>';
    }

    function issueList(preflight) {
      if (!preflight) return '';
      const blocking = preflight.blocking || [];
      const warnings = preflight.warnings || [];
      return '<div class="saas-issues">' +
        (blocking.length ? '<div class="saas-issue saas-issue--bad"><div class="saas-issue__title">' + CFT.icon('x') + '阻断项 ' + blocking.length + '</div>' +
          blocking.map(function (issue) { return '<div class="saas-issue__item"><strong>' + CFT.escape(issue.code) + '</strong>：' + CFT.escape(issue.message) + (issue.hint ? '<div class="hint">' + CFT.escape(issue.hint) + '</div>' : '') + '</div>'; }).join('') + '</div>' : '') +
        (warnings.length ? '<div class="saas-issue saas-issue--warn"><div class="saas-issue__title">' + CFT.icon('alert') + '提醒 ' + warnings.length + '</div>' +
          warnings.map(function (issue) { return '<div class="saas-issue__item"><strong>' + CFT.escape(issue.code) + '</strong>：' + CFT.escape(issue.message) + (issue.hint ? '<div class="hint">' + CFT.escape(issue.hint) + '</div>' : '') + '</div>'; }).join('') + '</div>' : '') +
        (!blocking.length && !warnings.length ? '<div class="saas-issue saas-issue--ok">' + CFT.icon('check') + '<span>预检通过，没有阻断项或提醒。</span></div>' : '') +
      '</div>';
    }

    function planTable(plan) {
      if (!plan) return '<div class="section-note">点击「预检并生成计划」，确认将修改的资源后再执行。</div>';
      return '<div class="saas-plan">' + (plan.ok ? '' : '<div class="saas-issue saas-issue--bad" style="margin-bottom:10px;">' + CFT.icon('x') + '<span>计划未通过预检，不能执行；请先修复阻断项后重新预检。</span></div>') + plan.steps.map(function (step) {
        const risk = step.risk === 'high' ? 'danger' : step.risk === 'medium' ? 'warn' : 'muted';
        return '<div class="saas-plan__item">' +
          '<div class="saas-plan__head"><span class="topcoat-badge topcoat-badge--' + risk + '">' + CFT.escape(step.action) + '</span>' +
          '<strong>' + CFT.escape(step.title) + '</strong></div>' +
          '<div class="saas-plan__message">' + CFT.escape(step.message || '') + '</div>' +
          '<details><summary>查看 before / after</summary><pre class="saas-pre">' +
            CFT.escape(JSON.stringify({ before: step.before, after: step.after }, null, 2)) + '</pre></details>' +
        '</div>';
      }).join('') + '</div>' +
      '<div class="section-note" style="margin-top:8px;">计划指纹：<span class="mono">' + CFT.escape(plan.plan_hash) + '</span>；执行前若 DNS/证书状态变化，会拒绝执行并要求重新预检。</div>';
    }

    function step4() {
      return '<div class="saas-wizard-review">' +
        '<div class="saas-review-summary"><div><span class="muted">访问域名</span><strong class="mono">' + CFT.escape(wizard.form.public_hostname || '—') + '</strong></div>' +
          '<div><span class="muted">加速入口</span><strong class="mono">' + CFT.escape(wizard.form.acceleration_hostname || '—') + '</strong></div>' +
          '<div><span class="muted">回退源</span><strong class="mono">' + CFT.escape(wizard.form.fallback_origin || '—') + '</strong></div>' +
          '<div><span class="muted">加速方式</span><strong>' + (wizard.form.acceleration_mode === 'a' ? 'A 记录优选 IP' : 'CNAME 优选域名') + '</strong></div></div>' +
        '<div class="saas-address-review">' + addressTestRows() + '</div>' +
        '<div class="saas-review-actions"><button class="topcoat-button topcoat-button--cta" data-wiz="preflight" type="button" ' + (wizard.busy ? 'disabled' : '') + '>' + CFT.icon('search') + (wizard.plan ? '重新预检' : '预检并生成计划') + '</button></div>' +
        issueList(wizard.preflight) +
        (wizard.preflight && wizard.preflight.facts && Object.keys(wizard.preflight.facts).length
          ? '<details class="saas-facts"><summary>查看预检事实（Zone / Tunnel / 配额 / CAA）</summary><pre class="saas-pre">' +
            CFT.escape(JSON.stringify(wizard.preflight.facts, null, 2)) + '</pre></details>'
          : '') +
        planTable(wizard.plan) +
        '<label class="topcoat-checkbox" style="margin-top:14px;"><input type="checkbox" data-wiz="confirm" ' + (wizard.confirmed ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>我已知悉上述变更风险，并确认相关域名归我所有；操作会修改 Tunnel ingress（如勾选）、线上 DNS，并可能在 Cloudflare 创建 Custom Hostname。</span></label>' +
        '<div class="section-note" style="margin-top:6px;">执行过程中可随时取消；已完成的 DNS 修改会保留快照，可在历史中回滚。</div>' +
      '</div>';
    }

    function renderWizard() {
      body.innerHTML = stepDots() + (wizard.step === 1 ? step1() : wizard.step === 2 ? step2() : wizard.step === 3 ? step3() : step4());
      prev.disabled = wizard.step === 1 || wizard.busy;
      next.style.display = wizard.step === 4 ? 'none' : '';
      next.textContent = wizard.step === 3 ? '预览计划' : '下一步';
      next.disabled = wizard.busy;
      if (execButton) {
        execButton.style.display = wizard.step === 4 ? '' : 'none';
        execButton.disabled = wizard.busy || !wizard.plan || !wizard.plan.ok || !wizard.confirmed;
      }
      bindWizard();
    }

    function readForm() {
      CFT.$$('[name]', body).forEach(function (input) {
        if (input.name === 'public_hostname_pick') return;
        if (input.type === 'checkbox') {
          wizard.form[input.name] = input.checked;
        } else if (input.name === 'preferred_ips') {
          wizard.form.preferred_ips = input.value.split(/[\s,，]+/).map((value) => value.trim()).filter(Boolean);
        } else {
          wizard.form[input.name] = input.value.trim();
        }
      });
      if (wizard.form.record_count) wizard.form.record_count = Number(wizard.form.record_count) || 2;
      if (wizard.form.ttl) wizard.form.ttl = Number(wizard.form.ttl) || 300;
      if (wizard.form.verify_expect_status) wizard.form.verify_expect_status = Number(wizard.form.verify_expect_status) || 200;
      if (wizard.form.activation_timeout_secs) wizard.form.activation_timeout_secs = Number(wizard.form.activation_timeout_secs) || 600;
    }

    function updateZoneNames() {
      wizard.form.saas_zone_id = (body.querySelector('[name="saas_zone_id"]') || {}).value || wizard.form.saas_zone_id;
      wizard.form.customer_zone_id = (body.querySelector('[name="customer_zone_id"]') || {}).value || wizard.form.customer_zone_id;
    }

    function autoNames(forceFallback) {
      updateZoneNames();
      deriveAutoConfig(true, !!forceFallback);
      renderWizard();
    }

    function bindWizard() {
      const tunnelSelect = body.querySelector('[name="tunnel_id"]');
      if (tunnelSelect) {
        tunnelSelect.onchange = () => {
          wizard.form.tunnel_id = tunnelSelect.value;
          wizard.form.public_hostname = '';
          loadTunnel(tunnelSelect.value);
        };
      }
      const publicPick = body.querySelector('[name="public_hostname_pick"]');
      if (publicPick) {
        publicPick.onchange = () => {
          readForm();
          if (publicPick.value) {
            wizard.manualHostname = false;
            wizard.form.public_hostname = publicPick.value;
            wizard.form.allow_ingress_write = false;
            deriveAutoConfig(true);
            renderWizard();
          } else {
            wizard.manualHostname = true;
            wizard.form.public_hostname = '';
            deriveAutoConfig(true);
            renderWizard();
            setTimeout(function () {
              const input = body.querySelector('[name="public_hostname"]');
              if (input) input.focus();
            }, 30);
          }
        };
      }
      const publicPrefix = body.querySelector('[data-public-prefix]');
      const publicZone = body.querySelector('[data-public-zone]');
      if (publicPrefix && publicZone) {
        const publicHost = body.querySelector('[name="public_hostname"]');
        const composePublic = function () {
          const zone = zones.find(function (item) { return item.id === publicZone.value; });
          if (!zone || !publicHost) return;
          let prefix = publicPrefix.value.trim().toLowerCase().replace(/^\.+|\.+$/g, '');
          if (prefix === '@') prefix = '';
          publicHost.value = prefix ? prefix + '.' + zone.name : zone.name;
        };
        publicPrefix.oninput = composePublic;
        publicZone.onchange = function () {
          composePublic();
          readForm();
          deriveAutoConfig(true);
          renderWizard();
        };
      }
      const publicInput = body.querySelector('[name="public_hostname"]');
      if (publicInput) {
        publicInput.onchange = () => {
          readForm();
          deriveAutoConfig(true);
          renderWizard();
        };
      }
      const zoneSelect = body.querySelector('[name="saas_zone_id"]');
      if (zoneSelect) {
        zoneSelect.onchange = () => {
          wizard.form.saas_zone_id = zoneSelect.value;
          deriveAutoConfig(true);
          renderWizard();
        };
      }
      CFT.$$('[data-wiz="auto-fallback"]', body).forEach((button) => { button.onclick = () => autoNames(true); });
      CFT.$$('[data-wiz="auto-accel"]', body).forEach((button) => { button.onclick = () => autoNames(false); });
      CFT.$$('[data-wiz="auto-preferred"]', body).forEach((button) => {
        button.onclick = () => {
          const target = autoPreferredTarget();
          if (!target) {
            CFT.toast('暂无测速候选，请手动填写优选域名', 'warn');
            return;
          }
          wizard.form.preferred_target = target;
          wizard.addressTest = null;
          renderWizard();
          CFT.toast('已自动选择 ' + target, 'success');
        };
      });
      const preferredPick = body.querySelector('[name="preferred_target_pick"]');
      if (preferredPick) {
        preferredPick.onchange = () => {
          if (!preferredPick.value) return;
          readForm();
          wizard.form.preferred_target = preferredPick.value;
          wizard.addressTest = null;
          renderWizard();
        };
      }
      CFT.$$('[data-wiz="test-addresses"]', body).forEach((button) => {
        button.onclick = () => { runAddressTest(); };
      });
      const fixPreferred = body.querySelector('[data-wiz="fix-preferred"]');
      if (fixPreferred) {
        fixPreferred.onclick = () => {
          const target = wizard.addressTest && wizard.addressTest.suggested_preferred_target;
          if (!target) return;
          readForm();
          wizard.form.preferred_target = target;
          wizard.addressTest = null;
          renderWizard();
          runAddressTest();
        };
      }
      const allow = body.querySelector('[name="allow_ingress_write"]');
      if (allow) {
        allow.onchange = () => {
          const wrapper = body.querySelector('[data-ingress-service]');
          if (wrapper) wrapper.style.display = allow.checked ? '' : 'none';
        };
      }
      const mode = body.querySelector('[name="acceleration_mode"]');
      if (mode) {
        mode.onchange = () => {
          readForm();
          renderWizard();
        };
      }
      const preflightButton = body.querySelector('[data-wiz="preflight"]');
      if (preflightButton) preflightButton.onclick = () => runPreflight(preflightButton);
      const confirm = body.querySelector('[data-wiz="confirm"]');
      if (confirm) confirm.onchange = () => {
        wizard.confirmed = confirm.checked;
        execButton.disabled = wizard.busy || !wizard.plan || !wizard.plan.ok || !wizard.confirmed;
      };
    }

    async function runAddressTest() {
      if (wizard.addressTesting) return;
      readForm();
      if (!wizard.form.public_hostname || !wizard.form.fallback_origin || !wizard.form.acceleration_hostname) {
        if (!wizard.addressTest) CFT.toast('请先填写访问域名、回退源和加速入口', 'warn');
        return;
      }
      wizard.addressTesting = true;
      renderWizard();
      try {
        wizard.addressTest = await api.saas.addressTest(wizard.form);
      } catch (error) {
        wizard.addressTest = {
          ok: false,
          items: [],
          warnings: [error.message],
          checked_at: new Date().toISOString()
        };
        CFT.toast(error.message, 'error', 7000);
      } finally {
        wizard.addressTesting = false;
        renderWizard();
      }
    }

    async function runPreflight(button) {
      if (wizard.preflightRunning) return;
      readForm();
      wizard.preflightRunning = true;
      wizard.busy = true;
      wizard.confirmed = false;
      wizard.preflight = null;
      wizard.plan = null;
      const actionButton = button || body.querySelector('[data-wiz="preflight"]');
      CFT.setBusy(actionButton, true, '预检中…');
      try {
        const preflight = await api.saas.preflight(wizard.form);
        wizard.preflight = preflight;
        if (!preflight.ok) {
          wizard.plan = null;
          CFT.toast('预检未通过，请处理阻断项', 'error', 7000);
          return;
        }
        const plan = await api.saas.plan(wizard.form);
        wizard.plan = plan;
        wizard.preflight = preflight;
        if (plan.resolved_input) wizard.form = Object.assign(wizard.form, plan.resolved_input);
        CFT.toast(plan.ok ? '预检通过，计划已生成' : '计划不可执行，请检查阻断项', plan.ok ? 'success' : 'error');
      } catch (error) {
        wizard.preflight = { ok: false, blocking: [{ code: 'PREFLIGHT_FAILED', message: error.message }], warnings: [], facts: {} };
        CFT.toast(error.message, 'error', 7000);
      } finally {
        wizard.busy = false;
        wizard.preflightRunning = false;
        renderWizard();
      }
    }

    async function execute() {
      if (!wizard.plan) {
        CFT.toast('请先运行预检并生成计划', 'warn');
        return;
      }
      if (!wizard.confirmed) {
        CFT.toast('请勾选风险确认后再执行', 'warn');
        return;
      }
      wizard.busy = true;
      next.disabled = true;
      CFT.setBusy(execButton, true, '执行中…');
      renderWizard();
      try {
        const result = await api.saas.apply({
          plan_hash: wizard.plan.plan_hash,
          confirm_high_risk: true,
          input: wizard.plan.resolved_input || wizard.form
        });
        modal.close();
        showProgress(result.job_id);
      } catch (error) {
        CFT.toast(error.message, 'error', 8000);
        wizard.busy = false;
        CFT.setBusy(execButton, false);
        renderWizard();
      }
    }

    prev.onclick = () => {
      readForm();
      wizard.step = Math.max(1, wizard.step - 1);
      renderWizard();
    };
    next.onclick = async () => {
      readForm();
      if (wizard.step === 1) {
        if (!wizard.form.tunnel_id) { CFT.toast('请选择 Tunnel', 'warn'); return; }
        if (!wizard.form.public_hostname) { CFT.toast('请填写或选择公网主机名', 'warn'); return; }
        wizard.step = 2;
        renderWizard();
        return;
      }
      if (wizard.step === 2) {
        if (!wizard.form.saas_zone_id || !wizard.form.customer_zone_id) { CFT.toast('请选择 SaaS Zone 与客户 Zone', 'warn'); return; }
        if (wizard.form.saas_zone_id === wizard.form.customer_zone_id) { CFT.toast('SaaS Zone 与客户 Zone 不能相同', 'warn'); return; }
        if (!wizard.form.public_hostname || !wizard.form.fallback_origin || !wizard.form.acceleration_hostname) {
          CFT.toast('请填写访问域名、回退源与加速入口', 'warn');
          return;
        }
        wizard.step = 3;
        renderWizard();
        runAddressTest();
        return;
      }
      if (wizard.step === 3) {
        if (wizard.form.acceleration_mode === 'cname' && !String(wizard.form.preferred_target || '').trim()) {
          wizard.form.preferred_target = autoPreferredTarget();
        }
        if (wizard.form.acceleration_mode === 'cname' && !String(wizard.form.preferred_target || '').trim()) {
          CFT.toast('CNAME 模式需要填写优选域名', 'warn');
          return;
        }
        if (wizard.form.acceleration_mode === 'a' && !(wizard.form.preferred_ips || []).length && !wizard.form.source_domain_id) {
          CFT.toast('A 模式需要优选 IP 或测速源域名', 'warn');
          return;
        }
        wizard.step = 4;
        renderWizard();
        await runPreflight();
      }
    };

    const execButton = document.createElement('button');
    execButton.className = 'topcoat-button topcoat-button--cta';
    execButton.type = 'button';
    execButton.style.display = 'none';
    execButton.textContent = '执行配置';
    execButton.onclick = execute;
    modal.el.querySelector('.topcoat-modal__footer').appendChild(execButton);

    renderWizard();
    if (wizard.form.tunnel_id) await loadTunnel(wizard.form.tunnel_id);
    else renderWizard();
  }

  /* ---------------- 进度 ---------------- */

  function showProgress(jobId) {
    let timer = null;
    let failureActionsAdded = false;
    const modal = CFT.modal({
      title: 'SaaS 加速配置执行中',
      wide: true,
      closable: false,
      body: '<div class="saas-progress"><div class="saas-progress__bar"><span style="width:0%"></span></div>' +
        '<div class="saas-progress__meta"><span data-progress-text>准备中…</span><span class="mono" data-progress-pct>0%</span></div>' +
        '<div class="saas-job-steps" data-job-steps></div><div class="saas-job-actions" data-job-actions></div></div>',
      footer: '<button class="topcoat-button" data-act="background" type="button">后台运行</button>' +
        '<button class="topcoat-button topcoat-button--danger" data-act="cancel" type="button">取消任务</button>'
    });
    const bar = modal.el.querySelector('.saas-progress__bar span');
    const text = modal.el.querySelector('[data-progress-text]');
    const pct = modal.el.querySelector('[data-progress-pct]');
    const steps = modal.el.querySelector('[data-job-steps]');
    const cancel = modal.el.querySelector('[data-act="cancel"]');
    const background = modal.el.querySelector('[data-act="background"]');
    const closeButton = modal.el.querySelector('.topcoat-modal__close');
    if (closeButton) {
      closeButton.style.display = 'none';
      closeButton.onclick = null;
    }
    background.onclick = () => {
      clearInterval(timer);
      modal.close();
      CFT.toast('任务在后台继续，可稍后刷新页面查看结果', 'info');
    };
    cancel.onclick = async () => {
      cancel.disabled = true;
      try {
        await api.saas.cancel(jobId);
        CFT.toast('取消请求已发出', 'warn');
      } catch (error) {
        CFT.toast(error.message, 'error');
      }
    };

    function paint(job) {
      const progress = Math.max(0, Math.min(100, job.progress || 0));
      bar.style.width = progress + '%';
      pct.textContent = progress + '%';
      text.textContent = (job.error ? '失败：' + job.error : (job.status === 'success' ? '配置完成' : (job.phase || job.status)));
      steps.innerHTML = (job.steps || []).map(function (step) {
        const tone = step.status === 'success' ? 'ok' : step.status === 'failed' ? 'bad' : step.status === 'running' ? 'run' : step.status === 'skipped' ? 'skip' : '';
        return '<div class="saas-job-step saas-job-step--' + tone + '">' +
          '<span class="saas-job-step__dot">' + (step.status === 'success' ? '✓' : step.status === 'failed' ? '×' : step.status === 'running' ? '•' : '') + '</span>' +
          '<div><div class="saas-job-step__title">' + CFT.escape(step.title) + '</div>' +
          '<div class="saas-job-step__message">' + CFT.escape(step.message || '') + '</div></div></div>';
      }).join('');
    }

    function failureHint(text) {
      const value = String(text || '');
      if (/401|403|鉴权|permission|Unauthorized|Forbidden/i.test(value)) {
        return '检查 API Token 是否包含 Zone:Read、DNS:Edit、SSL and Certificates:Edit、Cloudflare Tunnel:Read/Write 权限。';
      }
      if (/429|rate limit|限流/i.test(value)) {
        return 'Cloudflare API 触发限流，请等待几分钟后重试；不要连续点击执行。';
      }
      if (/certificate|TLS|SSL|证书/i.test(value)) {
        return '检查访问域名是否已 CNAME 到回退源、验证 TXT 是否完整写入，以及证书验证方式是否正确。';
      }
      if (/CNAME|DNS|record|解析/i.test(value)) {
        return '检查访问域名 / 回退源 / 加速入口的记录类型、目标、Proxied 状态和 DNS 冲突。';
      }
      if (/ingress|catch-all|tunnel/i.test(value)) {
        return '检查 Tunnel 是否运行、ingress 是否包含访问主机名，必要时开启自动补全 ingress。';
      }
      return '可导出诊断 JSON，核对阶段、Cloudflare 错误、DNS/TLS/HTTP 验证结果后重试。';
    }

    function addFailureActions(errorText) {
      if (failureActionsAdded) return;
      failureActionsAdded = true;
      const box = modal.el.querySelector('[data-job-actions]');
      box.innerHTML =
        '<div class="section-note">失败阶段：' + CFT.escape(errorText || '未知') + '</div>' +
        '<div class="section-note" style="color:var(--text-2);">建议：' + CFT.escape(failureHint(errorText)) +
          ' <a href="https://dash.cloudflare.com/" target="_blank" rel="noopener">打开 Cloudflare 控制台</a></div>' +
        '<button class="topcoat-button topcoat-button--sm" data-act="job-retry" type="button">' + CFT.icon('restart') + '重试当前阶段</button>' +
        '<button class="topcoat-button topcoat-button--sm" data-act="job-rollback" type="button">' + CFT.icon('refresh') + '回滚本次变更</button>' +
        '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="job-diag" type="button">' + CFT.icon('copy') + '复制诊断 JSON</button>';
      box.querySelector('[data-act="job-retry"]').onclick = () => {
        modal.close();
        openWizard(selectedSaasDomain).catch((error) => CFT.toast(error.message, 'error'));
      };
      box.querySelector('[data-act="job-rollback"]').onclick = async (event) => {
        const button = event.currentTarget;
        CFT.setBusy(button, true, '读取历史…');
        try {
          const history = await api.saas.history(20);
          const target = (history || []).find((change) =>
            !change.rolled_back && (change.action === 'provision' || change.action === 'refresh')
          );
          if (!target) {
            CFT.toast('没有找到可回滚的变更记录', 'warn');
            return;
          }
          const latestStatus = await api.saas.status().catch(() => null);
          const hostname = latestStatus && latestStatus.chain ? latestStatus.chain.public_hostname : '';
          const answer = await confirmRollback(!!target.can_delete_custom_hostname, hostname || '');
          if (!answer || !answer.ok) return;
          CFT.setBusy(button, true, '回滚中…');
          await api.saas.rollback({
            change_id: target.id,
            delete_custom_hostname: answer.deleteCustomHostname,
            restore_tunnel_ingress: answer.restoreTunnelIngress
          });
          CFT.toast('已回滚本次变更', 'success');
          modal.close();
          window.CFTApp.navigate('saas');
        } catch (error) {
          CFT.toast(error.message, 'error', 8000);
        } finally {
          CFT.setBusy(button, false);
        }
      };
      box.querySelector('[data-act="job-diag"]').onclick = async (event) => {
        const button = event.currentTarget;
        CFT.setBusy(button, true, '导出中…');
        try {
          const data = await api.saas.diagnostics();
          const text = JSON.stringify(data, null, 2);
          if (navigator.clipboard && navigator.clipboard.writeText) {
            await navigator.clipboard.writeText(text);
            CFT.toast('诊断 JSON 已复制到剪贴板', 'success');
          } else {
            CFT.downloadText('saas-diagnostics-' + Date.now() + '.json', text, 'application/json');
          }
        } catch (error) {
          CFT.toast(error.message, 'error');
        } finally {
          CFT.setBusy(button, false);
        }
      };
    }

    async function poll() {
      try {
        const job = await api.saas.job(jobId);
        paint(job);
        if (job.status === 'success' || job.status === 'failed' || job.status === 'cancelled') {
          clearInterval(timer);
          cancel.style.display = 'none';
          modal.el.querySelector('.topcoat-modal__close').style.display = '';
          modal.el.querySelector('.topcoat-modal__close').onclick = () => modal.close();
          modal.el.setAttribute('data-done', '1');
          CFT.toast(job.status === 'success' ? 'SaaS 加速配置完成' : '任务结束：' + (job.error || job.status), job.status === 'success' ? 'success' : 'error', 8000);
          background.textContent = '关闭';
          background.onclick = () => { modal.close(); window.CFTApp.navigate('saas'); };
          if (job.status === 'success') {
            setTimeout(() => { modal.close(); window.CFTApp.navigate('saas'); }, 1800);
          } else if (job.status === 'failed') {
            addFailureActions(job.error || (job.steps || []).filter((step) => step.status === 'failed').map((step) => step.title + '：' + (step.message || '')).join('；'));
          }
        }
      } catch (error) {
        text.textContent = '读取进度失败：' + error.message;
      }
    }
    poll();
    timer = setInterval(poll, 1200);
  }

  /* ---------------- 独立 Token / 诊断 ---------------- */

  async function openTokens() {
    const [resp, cf] = await Promise.all([
      api.saas.config(),
      api.tunnel.cloudflare().catch(() => ({}))
    ]);
    const cfg = resp.config || {};
    const globalReady = !!(cf.api_token_set && (cf.account_id || cf.tunnel_token_set));
    const overrideReady = !!(cfg.saas_api_token_set && cfg.customer_api_token_set);
    const showFields = !(globalReady || overrideReady);
    const modal = CFT.modal({
      title: 'Cloudflare 账号凭证（复用）',
      body: '<div class="section-note" style="margin-bottom:12px;">默认复用「内网穿透」中保存的账号 API Token 与 Account ID，填写一次后无需在各页面重复输入。只有 SaaS Zone / 客户 Zone 属于不同 Cloudflare 账号时，才需要设置独立的覆盖 Token。</div>' +
        '<div class="credential-summary">' +
          '<div class="credential-summary__row"><span class="credential-summary__label">全局账号 API Token</span>' +
            '<span class="topcoat-badge ' + (cf.api_token_set ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '">' + (cf.api_token_set ? '已加密保存' : '未配置') + '</span>' +
            '<span class="fs-11 muted">' + (cf.api_token_set ? '内网穿透、SaaS、DNS 更新自动复用' : '请先到「内网穿透 → 凭证」填写') + '</span></div>' +
          '<div class="credential-summary__row"><span class="credential-summary__label">Account ID</span>' +
            '<span class="topcoat-badge ' + (cf.account_id ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '">' + (cf.account_id ? '已配置' : '未配置') + '</span>' +
            '<span class="fs-11 muted mono">' + CFT.escape(cf.account_id || '与全局凭证共用') + '</span></div>' +
          '<div class="credential-summary__row"><span class="credential-summary__label">SaaS Zone 独立 Token</span>' +
            '<span class="topcoat-badge ' + (cfg.saas_api_token_set ? 'topcoat-badge--success' : 'topcoat-badge--muted') + '">' + (cfg.saas_api_token_set ? '已覆盖' : '复用全局') + '</span></div>' +
          '<div class="credential-summary__row"><span class="credential-summary__label">客户 Zone 独立 Token</span>' +
            '<span class="topcoat-badge ' + (cfg.customer_api_token_set ? 'topcoat-badge--success' : 'topcoat-badge--muted') + '">' + (cfg.customer_api_token_set ? '已覆盖' : '复用全局') + '</span></div>' +
          (globalReady || overrideReady
            ? '<div class="credential-summary__actions"><button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="toggle-overrides" type="button">' + CFT.icon('settings') + '设置独立 Token（可选）</button></div>'
            : '') +
        '</div>' +
        '<div class="credential-fields"' + (showFields ? '' : ' style="display:none;margin-top:12px;"') + '>' +
          '<div class="topcoat-field"><label class="topcoat-label">SaaS Zone Token</label>' +
            '<input class="topcoat-input mono" data-token="saas" type="password" placeholder="' + (cfg.saas_api_token_set ? '已配置，留空保持不变' : '留空则复用全局 Token') + '">' +
            '<div class="section-note">需要 Zone:Read、DNS:Edit、SSL and Certificates:Edit。</div></div>' +
          '<div class="topcoat-field" style="margin-top:12px;"><label class="topcoat-label">客户 Zone Token</label>' +
            '<input class="topcoat-input mono" data-token="customer" type="password" placeholder="' + (cfg.customer_api_token_set ? '已配置，留空保持不变' : '留空则复用全局 Token') + '">' +
            '<div class="section-note">需要 Zone:Read、DNS:Edit；同一账号时保持留空。</div></div>' +
        '</div>',
      footer: '<button class="topcoat-button" data-act="close" type="button">关闭</button>' +
        '<button class="topcoat-button topcoat-button--cta" data-act="save" type="button">' + (showFields ? '保存覆盖 Token' : '完成') + '</button>'
    });
    const fields = modal.el.querySelector('.credential-fields');
    const toggle = modal.el.querySelector('[data-act="toggle-overrides"]');
    const save = modal.el.querySelector('[data-act="save"]');
    modal.el.querySelector('[data-act="close"]').onclick = () => modal.close();
    if (toggle) {
      toggle.onclick = () => {
        const hidden = fields.style.display === 'none';
        fields.style.display = hidden ? '' : 'none';
        save.textContent = hidden ? '保存覆盖 Token' : '完成';
      };
    }
    save.onclick = async (event) => {
      const button = event.currentTarget;
      if (fields.style.display === 'none') {
        modal.close();
        if (globalReady || overrideReady) CFT.toast('凭证已配置，后续无需重复填写', 'info');
        return;
      }
      CFT.setBusy(button, true, '保存中…');
      try {
        const payload = Object.assign({}, cfg);
        const saasToken = modal.el.querySelector('[data-token="saas"]').value.trim();
        const customerToken = modal.el.querySelector('[data-token="customer"]').value.trim();
        if (!saasToken && !customerToken) {
          modal.close();
          CFT.toast('未填写新 Token，继续复用现有凭证', 'info');
          return;
        }
        if (saasToken) payload.saas_api_token = saasToken;
        if (customerToken) payload.customer_api_token = customerToken;
        await api.saas.saveConfig(payload);
        CFT.toast('覆盖 Token 已加密保存', 'success');
        modal.close();
      } catch (error) {
        CFT.toast(error.message, 'error');
        CFT.setBusy(button, false);
      }
    };
  }

  window.Views.saas = { render };
})();
