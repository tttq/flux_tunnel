/* 隧道管理 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  let cfUi = {
    cf: null,
    tunnels: [],
    loaded: false,
    busy: false,
    error: '',
    selectedId: null,
    detail: null,
    detailBusy: false,
    detailError: ''
  };

  window.Views = window.Views || {};

  function protocolLabel(protocol) {
    if (protocol === 'auto') return '自动（优先 QUIC）';
    if (protocol === 'quic' || protocol === 'http3') return 'QUIC（HTTP/3）';
    return 'HTTP/2';
  }

  function statusCard(status, cf, binary) {
    const meta = CFT.tunnelMeta(status);
    const tone = meta.tone === 'success' ? 'ok' : (meta.tone === 'warn' ? 'warn' : (meta.tone === 'error' ? 'error' : ''));
    const edges = (status.connected_edges && status.connected_edges.length) ? status.connected_edges : (status.edges || []);
    const tunnelName = cf && cf.tunnel_name ? cf.tunnel_name : '';
    const tunnelLabel = tunnelName
      ? '隧道：' + CFT.escape(tunnelName) + (cf.tunnel_id ? ' · ' + CFT.escape(String(cf.tunnel_id).slice(0, 8)) + '…' : '')
      : (status.running ? '隧道已连接，名称待读取' : '尚未读取 Cloudflare 隧道名称');
    const hasTunnelToken = !!(cf && cf.tunnel_token_set);
    const needsApiToken = hasTunnelToken && !cf.api_token_set;
    const missingCredentials = !!(cf && !hasTunnelToken);
    const cfError = cf && cf.error && hasTunnelToken && cf.api_token_set ? cf.error : '';
    return '<div class="topcoat-card__body tunnel-status-card">' +
      '<div class="tunnel-status-main">' +
        '<div class="tunnel-indicator tunnel-indicator--' + tone + '">' + CFT.icon('cloud') + '</div>' +
        '<div style="flex:1;min-width:0;">' +
          '<div class="tunnel-state"><span class="topcoat-status-dot ' + meta.dot + '"></span>' + meta.label +
            '<span class="topcoat-badge ' + (status.token_set ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '" style="margin-left:4px;">' + (status.token_set ? 'Tunnel Token 已配置' : 'Tunnel Token 未配置') + '</span>' +
            '<span class="topcoat-badge ' + (cf && cf.api_token_set ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '" style="margin-left:4px;">' + (cf && cf.api_token_set ? '账号 API 已配置' : '账号 API 未配置') + '</span>' +
          '</div>' +
          '<div class="tunnel-state-sub">' + tunnelLabel + ' · ' + (status.running
            ? 'cloudflared 进程运行中 · ' + CFT.fmt.num(status.connections || 0) + ' 条已建立连接'
            : (status.desired_running ? '守护进程正在尝试重新拉起隧道' : '隧道未运行' + (status.token_set ? '，点击下方按钮启动' : '，请先配置 Tunnel Token'))) + '</div>' +
        '</div>' +
        '<div class="text-right"><div class="fs-11 muted">请求总数</div>' +
          '<div class="mono" style="font-size:17px;color:var(--text);">' + (status.requests_total !== null && status.requests_total !== undefined ? CFT.fmt.num(status.requests_total) : '—') + '</div>' +
          '<div class="fs-11 muted mt-4">重启 ' + CFT.fmt.num(status.restarts || 0) + ' 次</div></div>' +
      '</div>' +
      (missingCredentials ? '<div class="warning-banner">' + CFT.icon('key') + '<span><strong>还没有配置 Cloudflare 凭证。</strong>这里需要两个不同的 Token：<strong>Tunnel Token</strong> 负责让 cloudflared 建立连接；<strong>账号 API Token</strong> 负责读取隧道名称、状态和 ingress 配置。两者都在同一弹窗中填写。</span><button class="topcoat-button topcoat-button--sm" data-act="token" type="button">配置凭证</button></div>' : '') +
      (needsApiToken ? '<div class="warning-banner">' + CFT.icon('key') + '<span><strong>还差 Cloudflare 账号 API Token。</strong>Tunnel Token 只用于 cloudflared 建立连接；读取隧道列表、应用路由并直接写入路由，需要配置具备 <span class="topcoat-code">Cloudflare Tunnel:Read</span> 与 <span class="topcoat-code">Cloudflare Tunnel:Write</span> 权限的账号 API Token。</span><button class="topcoat-button topcoat-button--sm" data-act="token" type="button">配置账号 API</button></div>' : '') +
      (cfError ? '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') + '<span>' + CFT.escape(cfError) + '</span><button class="topcoat-button topcoat-button--sm" data-act="token" type="button">检查账号 API</button></div>' : '') +
      (binary && binary.update_available ? '<div class="warning-banner">' + CFT.icon('download') + '<span>cloudflared 有新版本：当前 <span class="mono">' + CFT.escape(binary.version || '未知') + '</span> → 最新 <span class="mono">' + CFT.escape(binary.latest_version || '') + '</span>。建议更新后重启隧道。</span><button class="topcoat-button topcoat-button--sm" data-act="update-binary" type="button">立即更新</button></div>' : '') +
      (status.last_error ? '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') + '<span>' + CFT.escape(status.last_error) + '</span></div>' : '') +
      '<div class="tunnel-detail-grid">' +
        '<div><div class="tunnel-detail__label">传输协议</div><div class="tunnel-detail__value">' + CFT.escape(protocolLabel(status.protocol)) + '</div></div>' +
        '<div><div class="tunnel-detail__label">活动连接</div><div class="tunnel-detail__value">' + CFT.fmt.num(status.connections || 0) + '</div></div>' +
        '<div><div class="tunnel-detail__label">已连接边缘</div><div class="tunnel-detail__value mono" style="font-size:11.5px;">' + (edges.length ? CFT.escape(edges.join(', ')) : '自动选择') + '</div></div>' +
        '<div><div class="tunnel-detail__label">进程 PID</div><div class="tunnel-detail__value mono">' + (status.pid || '—') + '</div></div>' +
        '<div><div class="tunnel-detail__label">运行时长</div><div class="tunnel-detail__value">' + (status.running ? CFT.fmt.duration(status.uptime_secs) : '—') + '</div></div>' +
        '<div><div class="tunnel-detail__label">cloudflared 版本</div><div class="tunnel-detail__value mono">' + CFT.escape(status.binary_version || '未安装') + (status.binary_source === 'bundled' ? ' · 内置' : '') + '</div></div>' +
        '<div><div class="tunnel-detail__label">启动时间</div><div class="tunnel-detail__value">' + (status.started_at ? CFT.fmt.time(status.started_at) : '—') + '</div></div>' +
        '<div><div class="tunnel-detail__label">测速优选</div><div class="tunnel-detail__value">延迟最低优先</div></div>' +
        '<div><div class="tunnel-detail__label">配置状态</div><div class="tunnel-detail__value">' + (status.enabled ? '模块启用' : '模块停用') + '</div></div>' +
      '</div>' +
      '<div class="tunnel-controls">' +
        (status.running
          ? '<button class="topcoat-button topcoat-button--danger" data-act="stop" type="button">' + CFT.icon('stop') + '停止隧道</button>' +
            '<button class="topcoat-button" data-act="restart" type="button">' + CFT.icon('restart') + '重启</button>'
          : '<button class="topcoat-button topcoat-button--cta" data-act="start" type="button" ' + (!status.token_set || !status.enabled ? 'disabled' : '') + '>' + CFT.icon('play') + '启动隧道</button>') +
        '<button class="topcoat-button" data-act="params" type="button">' + CFT.icon('server') + '运行参数</button>' +
        '<button class="topcoat-button" data-act="token" type="button">' + CFT.icon('key') + 'Cloudflare 凭证</button>' +
        '<div class="flex-1"></div>' +
        '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="install" type="button">' + CFT.icon('download') + '安装 / 更新 cloudflared</button>' +
      '</div>' +
    '</div>';
  }

  function cfStatusBadge(status) {
    const value = String(status || '').toLowerCase();
    if (value === 'healthy') return '<span class="topcoat-badge topcoat-badge--success">健康</span>';
    if (value === 'degraded' || value === 'inactive') return '<span class="topcoat-badge topcoat-badge--warn">' + (value === 'degraded' ? '降级' : '未连接') + '</span>';
    if (value === 'down') return '<span class="topcoat-badge topcoat-badge--danger">离线</span>';
    return '<span class="topcoat-badge topcoat-badge--muted">' + CFT.escape(status || '未知') + '</span>';
  }

  function cfSourceLabel(source) {
    if (source === 'cloudflare') return 'Cloudflare 远程配置';
    if (source === 'local') return '本地配置文件';
    return '未知来源';
  }

  function cfConsoleUrl() {
    const accountId = cfUi.cf && cfUi.cf.account_id ? cfUi.cf.account_id : '';
    return accountId
      ? 'https://one.dash.cloudflare.com/' + encodeURIComponent(accountId) + '/networks/tunnels'
      : 'https://one.dash.cloudflare.com/';
  }

  function cfTunnelOptions() {
    return cfUi.tunnels.map(function (tunnel) {
      return '<option value="' + CFT.escape(tunnel.id) + '"' + (tunnel.id === cfUi.selectedId ? ' selected' : '') + '>' +
        CFT.escape(tunnel.name || '未命名隧道') + (tunnel.is_current ? ' · 当前使用' : '') +
        (tunnel.status ? ' · ' + CFT.escape(tunnel.status) : '') + '</option>';
    }).join('');
  }

  function cfRouteRows(detail) {
    if (!detail || !detail.routes || !detail.routes.length) {
      return '<div class="cf-empty-inline">' + CFT.icon('route') +
        '<div><strong>这个隧道还没有应用路由</strong><div class="fs-11 muted mt-4">添加一条「公网域名 → 本地服务」，Cloudflare 边缘收到请求后会转发到 cloudflared。</div></div>' +
        '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="cf-route-add" type="button">' + CFT.icon('plus') + '新增路由</button></div>';
    }
    const rows = detail.routes.map(function (route, index) {
      const isCatchAll = !route.hostname;
      const host = isCatchAll
        ? '<span class="muted">*（catch-all 默认规则）</span>'
        : '<span class="mono">' + CFT.escape(route.hostname) + '</span>';
      const path = route.path ? '<span class="mono fs-11">' + CFT.escape(route.path) + '</span>' : '<span class="muted">/</span>';
      const extra = route.origin_request
        ? ' <span class="topcoat-badge topcoat-badge--muted" title="' + CFT.escape(JSON.stringify(route.origin_request)) + '">originRequest</span>'
        : '';
      const actions = isCatchAll
        ? '<span class="fs-11 muted">保留规则</span>'
        : '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="cf-route-edit" data-index="' + index + '" type="button">编辑</button>' +
          '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm cf-route-delete" data-act="cf-route-delete" data-index="' + index + '" type="button">删除</button>';
      return '<tr' + (isCatchAll ? ' class="cf-route-catchall"' : '') + '><td>' + host + '</td><td>' + path + '</td>' +
        '<td><span class="mono fs-11">' + CFT.escape(route.service) + '</span>' + extra + '</td>' +
        '<td class="cell-actions">' + actions + '</td></tr>';
    }).join('');
    return '<div class="topcoat-table-wrap"><table class="topcoat-table cf-route-table"><thead><tr>' +
      '<th>公网域名（hostname）</th><th>路径</th><th>本地服务（service）</th><th style="width:150px;">操作</th>' +
      '</tr></thead><tbody>' + rows + '</tbody></table></div>';
  }

  function cfWorkspace() {
    if (!cfUi.tunnels.length) return '';
    const detail = cfUi.detail;
    const selected = cfUi.tunnels.find((tunnel) => tunnel.id === cfUi.selectedId);
    const summary = detail && detail.tunnel ? detail.tunnel : selected;
    const current = summary && summary.is_current;
    const canWrite = !!(summary && summary.config_src !== 'local');
    return '<div class="cf-workspace">' +
      '<div class="cf-workspace-head">' +
        '<div class="cf-workspace-picker"><label class="topcoat-label">选择 Tunnel</label>' +
          '<select class="topcoat-select" data-act="cf-select">' + cfTunnelOptions() + '</select></div>' +
        '<div class="cf-workspace-meta">' +
          (summary
            ? cfStatusBadge(summary.status) +
              '<span class="fs-11 muted">连接 ' + CFT.fmt.num(summary.connections || 0) + '</span>' +
              '<span class="fs-11 muted">' + CFT.escape(cfSourceLabel(summary.config_src)) + '</span>' +
              (current ? '<span class="topcoat-badge topcoat-badge--info">当前使用</span>' : '')
            : '') +
        '</div>' +
        '<div class="cf-workspace-actions">' +
          '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="cf-dns-repair" type="button"' + (cfUi.busy ? ' disabled' : '') + '>' + CFT.icon('shield') + '检查/修复 CNAME</button>' +
          '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="cf-refresh" type="button"' + (cfUi.busy ? ' disabled' : '') + '>' + CFT.icon('refresh') + '同步</button>' +
          '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="cf-route-add" type="button"' + (canWrite ? '' : ' disabled title="本地配置隧道不支持远程写入"') + '>' + CFT.icon('plus') + '新增路由</button>' +
        '</div>' +
      '</div>' +
      (summary ? '<div class="cf-workspace-mono"><span class="mono">' + CFT.escape(summary.id) + '</span>' +
        (!current ? '<button class="topcoat-button topcoat-button--sm" data-act="cf-use" data-id="' + CFT.escape(summary.id) + '" type="button"' + (detail && !detail.token_available ? ' disabled title="Cloudflare 未返回该隧道的 Token"' : '') + '>设为当前隧道</button>' : '') +
        '</div>' : '') +
      (summary && summary.config_src === 'local' ? '<div class="warning-banner">' + CFT.icon('alert') + '<span>该隧道使用 <strong>本地配置文件</strong>，Cloudflare 远程 ingress 不会生效。请先在 Tunnel 侧改用远程配置。</span></div>' : '') +
      (cfUi.detailBusy ? CFT.loading('读取隧道 ingress…') :
        cfUi.detailError
          ? '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') + '<span>' + CFT.escape(cfUi.detailError) + '</span><button class="topcoat-button topcoat-button--sm" data-act="cf-detail" data-id="' + CFT.escape(cfUi.selectedId || '') + '" type="button">重试</button></div>'
          : cfRouteRows(detail)) +
      '<div class="cf-workspace-foot">' + CFT.icon('info') +
        '<span>路由直接写入 Cloudflare 远程 ingress，并自动创建/修正 Proxied CNAME → 当前 Tunnel。支持 http/https/tcp/ssh/rdp/smb/unix/http_status。catch-all 固定保留在最后。写入需要 <span class="topcoat-code">Cloudflare Tunnel:Write</span> 与 <span class="topcoat-code">DNS:Edit</span> 权限。</span></div>' +
    '</div>';
  }

  function cloudflareCard() {
    const header = '<div class="topcoat-card__header"><div>' +
        '<div class="topcoat-card__title">' + CFT.icon('route') + '应用路由工作台</div>' +
        '<div class="fs-11 muted mt-4">选择 Tunnel，直接维护 Cloudflare 远程 ingress：公网域名 → 本地服务</div>' +
      '</div><div class="row gap-8" style="align-items:center;">' +
        (cfUi.cf && cfUi.cf.api_token_set
          ? '<span class="topcoat-badge topcoat-badge--success">账号 API 已配置</span>'
          : '<span class="topcoat-badge topcoat-badge--warn">账号 API 未配置</span>') +
        '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="cf-refresh" type="button"' + (cfUi.busy ? ' disabled' : '') + '>' + CFT.icon('refresh') + '同步隧道</button>' +
        '<button class="topcoat-button topcoat-button--sm" data-act="token" type="button">' + CFT.icon('key') + '凭证</button>' +
      '</div></div>';

    if (!cfUi.cf) {
      return header + '<div class="topcoat-card__body">' + CFT.loading('读取 Cloudflare 配置…') + '</div>';
    }

    const cf = cfUi.cf;
    let body = '';
    if (!cf.api_token_set) {
      body = '<div class="warning-banner">' + CFT.icon('key') +
        '<span><strong>这里就是 Cloudflare 内网穿透的配置入口。</strong>要读取账号下的隧道列表、应用路由并直接写入路由，需要填写 <strong>Account ID</strong> 与具备 <span class="topcoat-code">Cloudflare Tunnel:Read</span> 和 <span class="topcoat-code">Cloudflare Tunnel:Write</span> 权限的 <strong>账号 API Token</strong>。Tunnel Token 只负责连接，不能列出账号隧道。</span>' +
        '<button class="topcoat-button topcoat-button--sm" data-act="token" type="button">配置账号 API</button></div>' +
        '<div class="cf-config-steps">' +
          '<div class="cf-config-step"><b>1</b><div><strong>获取 Account ID</strong><div class="fs-11 muted">Cloudflare 控制台右侧栏或任意域名 Overview 页面底部可复制 32 位 Account ID。</div></div></div>' +
          '<div class="cf-config-step"><b>2</b><div><strong>创建 API Token</strong><div class="fs-11 muted">My Profile → API Tokens → Create Token，权限至少包含 Account → Cloudflare Tunnel → Read。</div></div></div>' +
          '<div class="cf-config-step"><b>3</b><div><strong>回到这里同步</strong><div class="fs-11 muted">保存后点击「同步隧道」，即可看到隧道名称、状态、连接数和 Public Hostname 路由。</div></div></div>' +
        '</div>';
    } else if (!cf.account_id && !cf.tunnel_token_set) {
      body = '<div class="warning-banner">' + CFT.icon('key') +
        '<span><strong>还缺 Account ID。</strong>账号 API Token 已经保存，但列表接口需要知道账号。填写 Account ID 后即可同步隧道；如果已有 Tunnel Token，也可以从 Token 自动解析。</span>' +
        '<button class="topcoat-button topcoat-button--sm" data-act="token" type="button">填写 Account ID</button></div>';
    } else if (cfUi.busy && !cfUi.loaded) {
      body = CFT.loading('正在从 Cloudflare 同步隧道…');
    } else if (cfUi.error) {
      body = '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') +
        '<span><strong>同步隧道失败：</strong>' + CFT.escape(cfUi.error) + '</span>' +
        '<button class="topcoat-button topcoat-button--sm" data-act="cf-refresh" type="button">重试</button></div>';
    } else if (!cfUi.loaded) {
      body = '<div class="cf-sync-prompt">' + CFT.icon('cloud') +
        '<div><strong>已就绪，可以读取 Cloudflare 账号下的隧道</strong><div class="fs-11 muted mt-4">同步后会列出隧道名称、状态、连接数和配置来源，并可查看每条隧道的 Public Hostname。</div></div>' +
        '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="cf-refresh" type="button">' + CFT.icon('refresh') + '从 Cloudflare 同步隧道</button></div>';
    } else if (!cfUi.tunnels.length) {
      body = CFT.empty('账号下没有找到隧道', '请确认 Account ID 正确、API Token 具备 Cloudflare Tunnel:Read 权限（维护路由还需 Tunnel:Write），或先到 Cloudflare 创建 Tunnel', 'cloud') +
        '<div class="text-center mt-8"><a class="topcoat-button topcoat-button--ghost topcoat-button--sm" href="' + cfConsoleUrl() + '" target="_blank" rel="noopener">' + CFT.icon('external') + '打开 Cloudflare 创建隧道</a></div>';
    } else {
      body = '<div class="cf-account-line"><span class="fs-11 muted">Account ID</span> <span class="mono fs-11">' + CFT.escape(cf.account_id || '从 Tunnel Token 解析') + '</span>' +
        '<span class="fs-11 muted">共 ' + CFT.fmt.num(cfUi.tunnels.length) + ' 条隧道</span>' +
        '<a class="cf-link" href="' + cfConsoleUrl() + '" target="_blank" rel="noopener">' + CFT.icon('external') + 'Cloudflare 控制台</a></div>' +
        cfWorkspace();
    }

    return header + '<div class="topcoat-card__body">' + body + '</div>';
  }

  function paramsCard(status, cf, binary) {
    const sourceLabel = binary && binary.source === 'bundled' ? '安装包内置'
      : (binary && binary.source === 'managed' ? '数据目录（已更新）'
      : (binary && binary.source === 'system' ? '系统 PATH'
      : (binary && binary.source === 'custom' ? '自定义路径' : '未知')));
    return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('server') + '运行参数</div>' +
      '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="params" type="button">修改</button></div>' +
      '<div class="topcoat-card__body">' +
        '<div class="info-pairs">' +
          '<div><div class="info-pair__label">传输协议</div><div class="info-pair__value">' + CFT.escape(protocolLabel(status.protocol)) + '</div></div>' +
          '<div><div class="info-pair__label">连接数</div><div class="info-pair__value">cloudflared 自动</div></div>' +
          '<div><div class="info-pair__label">边缘节点</div><div class="info-pair__value">自动选择</div></div>' +
          '<div><div class="info-pair__label">测速优选</div><div class="info-pair__value">延迟最低优先</div></div>' +
          '<div><div class="info-pair__label">二进制版本</div><div class="info-pair__value mono">' + CFT.escape(status.binary_version || '未安装') + '</div></div>' +
          '<div><div class="info-pair__label">二进制来源</div><div class="info-pair__value">' + CFT.escape(sourceLabel) + '</div></div>' +
          '<div><div class="info-pair__label">Tunnel Token</div><div class="info-pair__value">' + (status.token_set ? '已加密保存' : '未配置') + '</div></div>' +
          '<div><div class="info-pair__label">账号 API Token</div><div class="info-pair__value">' + (cf && cf.api_token_set ? '已配置' : '未配置') + '</div></div>' +
          '<div><div class="info-pair__label">Account ID</div><div class="info-pair__value mono" style="font-size:11px;">' + CFT.escape((cf && cf.account_id) || '—') + '</div></div>' +
          '<div><div class="info-pair__label">远程配置</div><div class="info-pair__value">' + (cf && cf.configuration_loaded ? '已读取 · ' + CFT.fmt.num(cf.ingress_rules || 0) + ' 条规则' : '待读取') + '</div></div>' +
        '</div>' +
        '<hr class="topcoat-divider">' +
        '<div class="topcoat-kv">' +
          '<dt>二进制路径</dt><dd class="mono" style="font-size:11px;">' + CFT.escape(status.binary_path || (binary && binary.path) || '尚未安装') + '</dd>' +
          '<dt>隧道名称</dt><dd class="mono" style="font-size:11px;">' + CFT.escape((cf && cf.tunnel_name) || '待配置账号 API 后读取') + '</dd>' +
          '<dt>隧道 ID</dt><dd class="mono" style="font-size:11px;">' + CFT.escape((cf && cf.tunnel_id) || '—') + '</dd>' +
          '<dt>边缘地址</dt><dd class="mono" style="font-size:11px;">由 cloudflared 自动选择（测速节点用于 DNS 优选）</dd>' +
        '</div>' +
        '<div class="safety-note mt-16">' + CFT.icon('info') + '<span>Tunnel Token 在服务端以 AES-256-GCM 加密保存，并通过 <span class="topcoat-code">TUNNEL_TOKEN</span> 环境变量传递给子进程，不会出现在命令行或日志中。账号 API Token 与 DNS 更新共用，读取隧道需要 <span class="topcoat-code">Cloudflare Tunnel:Read</span>，直接维护应用路由还需要 <span class="topcoat-code">Cloudflare Tunnel:Write</span>。</span></div>' +
      '</div>';
  }

  function logConsole(logs) {
    if (!logs || !logs.length) {
      return '<div class="log-console" id="tunnel-log-console"><div class="log-console__empty">暂无隧道日志，启动 cloudflared 后日志将实时输出到这里</div></div>';
    }
    const lines = logs.map((log) => {
      const level = String(log.level || 'info').toLowerCase();
      return '<div class="log-console__line ' + CFT.escape(level) + '">' +
        '<span class="t">' + CFT.escape(CFT.fmt.time(log.time)) + '</span> ' +
        '<span style="color:#5d6b82;">[' + CFT.escape(level.toUpperCase()) + ']</span> ' +
        CFT.escape(log.message) + '</div>';
    }).join('');
    return '<div class="log-console" id="tunnel-log-console">' + lines + '</div>';
  }

  function opsList(ops) {
    if (!ops || !ops.length) {
      return CFT.empty('暂无操作记录', '启动、停止、重启与 cloudflared 更新操作会记录在这里', 'clock');
    }
    return '<div class="ops-list">' + ops.map((op) => {
      const success = op.result === 'success';
      return '<div class="ops-item">' +
        '<span class="ops-time">' + CFT.escape(CFT.fmt.shortTime(op.time)) + '</span>' +
        '<div class="ops-main"><div class="ops-title">' + CFT.escape(op.action) + '</div><div class="ops-detail">' + CFT.escape(op.detail) + '</div></div>' +
        '<span class="ops-result">' + CFT.badge(success ? '成功' : '失败', success ? 'success' : 'danger') + '</span>' +
      '</div>';
    }).join('') + '</div>';
  }

  window.Views.tunnel = {
    async render(container) {
      let disposed = false;
      let timer = null;
      let busy = false;
      let lastError = '';
      let state = { status: null, logs: [], ops: [], binary: null };
      let cfLoaded = false;
      let binaryLoaded = false;
      cfUi = {
        cf: null,
        tunnels: [],
        loaded: false,
        busy: false,
        error: '',
        selectedId: null,
        detail: null,
        detailBusy: false,
        detailError: ''
      };

      container.innerHTML =
        '<div class="page" id="tunnel-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">内网穿透</h1><span class="topcoat-badge topcoat-badge--muted" id="tunnel-header-badge">—</span></div>' +
            '<div class="page-subtitle">统一管理 cloudflared 连接、Tunnel 选择与 Cloudflare 应用路由</div></div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
            '</div>' +
          '</div>' +
          '<div class="topcoat-card" id="tunnel-cloudflare-card">' +
            cloudflareCard() +
          '</div>' +
          '<div class="tunnel-hero" style="margin-top:16px;">' +
            '<div class="topcoat-card" id="tunnel-status-card">' + CFT.loading('读取隧道状态…') + '</div>' +
            '<div class="topcoat-card" id="tunnel-params-card">' + CFT.loading('读取运行参数…') + '</div>' +
          '</div>' +
          '<div class="dash-grid" style="margin-top:16px;">' +
            '<div class="topcoat-card">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('terminal') + '实时日志' +
                '<span class="topcoat-card__subtitle" id="tunnel-log-count"></span></div>' +
                '<div class="row gap-6"><span class="topcoat-status-dot topcoat-status-dot--ok topcoat-status-dot--pulse"></span><span class="muted fs-11">5 秒刷新</span>' +
                '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="refresh-logs" type="button">' + CFT.icon('refresh') + '刷新</button></div></div>' +
              '<div id="tunnel-log-slot">' + logConsole([]) + '</div>' +
            '</div>' +
            '<div class="topcoat-card">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('list') + '操作记录</div>' +
                '<span class="muted fs-11">最近 50 条</span></div>' +
              '<div id="tunnel-ops-slot">' + CFT.loading('加载操作记录…') + '</div>' +
            '</div>' +
          '</div>' +
        '</div>';

      const root = container.querySelector('#tunnel-page');

      function paintStatus(status) {
        state.status = status;
        root.querySelector('#tunnel-status-card').innerHTML = statusCard(status, cfUi.cf, state.binary);
        root.querySelector('#tunnel-params-card').innerHTML = paramsCard(status, cfUi.cf, state.binary);
        const meta = CFT.tunnelMeta(status);
        const badge = root.querySelector('#tunnel-header-badge');
        badge.className = 'topcoat-badge topcoat-badge--' + (meta.tone === 'success' ? 'success' : (meta.tone === 'warn' ? 'warn' : 'muted'));
        badge.innerHTML = '<span class="dot"></span>' + meta.label;
      }

      function paintCloudflare() {
        const card = root.querySelector('#tunnel-cloudflare-card');
        if (card) card.innerHTML = cloudflareCard();
      }

      async function refreshCloudflare() {
        try {
          cfUi.cf = await api.tunnel.cloudflare();
        } catch (error) {
          cfUi.cf = { tunnel_token_set: false, api_token_set: false, error: error.message };
        }
        cfLoaded = true;
        if (state.status) paintStatus(state.status);
        paintCloudflare();
      }

      async function loadTunnelDetail(tunnelId, silent) {
        cfUi.selectedId = tunnelId;
        cfUi.detail = null;
        cfUi.detailError = '';
        cfUi.detailBusy = true;
        if (!silent) paintCloudflare();
        try {
          cfUi.detail = await api.tunnel.cloudflareTunnel(tunnelId);
        } catch (error) {
          cfUi.detailError = error.message;
        } finally {
          cfUi.detailBusy = false;
          if (!disposed) paintCloudflare();
        }
      }

      async function syncCloudflareTunnels() {
        if (cfUi.busy) return;
        if (!cfUi.cf || !cfUi.cf.api_token_set) {
          CFT.toast('请先配置 Cloudflare 账号 API Token 与 Account ID', 'warn');
          openTokenModal(true);
          return;
        }
        if (!cfUi.cf.account_id && !cfUi.cf.tunnel_token_set) {
          CFT.toast('请先填写 Cloudflare Account ID，或配置 Tunnel Token 以便自动解析', 'warn');
          openTokenModal(true);
          return;
        }
        cfUi.busy = true;
        cfUi.error = '';
        paintCloudflare();
        try {
          const data = await api.tunnel.cloudflareTunnels();
          if (disposed) return;
          cfUi.tunnels = data.tunnels || [];
          if (data.account_id && cfUi.cf) cfUi.cf.account_id = data.account_id;
          const stillThere = cfUi.selectedId && cfUi.tunnels.some((item) => item.id === cfUi.selectedId);
          if (stillThere) {
            await loadTunnelDetail(cfUi.selectedId, true);
          } else if (!cfUi.selectedId && cfUi.tunnels.length) {
            // 首次同步时优先展开当前隧道，直接看到应用路由。
            const preferred = cfUi.tunnels.find((item) => item.is_current) || cfUi.tunnels[0];
            await loadTunnelDetail(preferred.id, true);
          } else {
            cfUi.selectedId = null;
            cfUi.detail = null;
            cfUi.detailError = '';
          }
        } catch (error) {
          if (!disposed) {
            cfUi.error = error.message;
            cfUi.tunnels = [];
          }
        } finally {
          cfUi.busy = false;
          cfUi.loaded = true;
          if (!disposed) paintCloudflare();
        }
      }

      async function useCloudflareTunnel(button, tunnelId) {
        const tunnel = cfUi.tunnels.find((item) => item.id === tunnelId);
        const detail = cfUi.detail && cfUi.detail.tunnel.id === tunnelId ? cfUi.detail : null;
        if (detail && !detail.token_available) {
          CFT.toast('Cloudflare 没有返回该隧道的 Token，请手动复制 Tunnel Token 后粘贴', 'error', 8000);
          return;
        }
        const name = tunnel ? (tunnel.name || tunnel.id) : tunnelId;
        const confirmed = await CFT.confirm({
          title: '使用此 Cloudflare 隧道',
          message: '将把当前 Tunnel Token 替换为「' + name + '」的 Token。' +
            (state.status && state.status.running ? '保存后会重启隧道使新 Token 生效，连接会短暂中断。' : '当前隧道未运行，保存后请手动启动。') +
            '是否继续？',
          confirmText: '使用此隧道'
        });
        if (!confirmed) return;
        CFT.setBusy(button, true, '切换中…');
        try {
          await api.tunnel.useTunnel(tunnelId);
          CFT.toast('Tunnel Token 已保存：' + name, 'success');
          if (state.status && state.status.running) {
            await api.tunnel.restart();
            CFT.toast('隧道已使用新 Token 重启', 'success');
          }
          await refreshCloudflare();
          await syncCloudflareTunnels();
          await refresh(true);
        } catch (error) {
          CFT.toast(error.message, 'error', 8000);
          if (button && button.isConnected) CFT.setBusy(button, false);
        }
      }

      async function refreshBinary(force) {
        if (binaryLoaded && !force) return;
        try {
          state.binary = await api.tunnel.binary();
        } catch (error) {
          state.binary = { error: error.message, source: 'unknown' };
        }
        binaryLoaded = true;
        if (state.status) paintStatus(state.status);
      }

      function paintLogs(logs) {
        const slot = root.querySelector('#tunnel-log-slot');
        const current = root.querySelector('#tunnel-log-console');
        const atBottom = !current || (current.scrollHeight - current.scrollTop - current.clientHeight < 40);
        const changed = !state.logs || state.logs.length !== (logs || []).length ||
          (logs.length && state.logs.length && logs[logs.length - 1].id !== state.logs[state.logs.length - 1].id);
        state.logs = logs || [];
        root.querySelector('#tunnel-log-count').textContent = state.logs.length ? state.logs.length + ' 行' : '';
        if (!changed) return;
        slot.innerHTML = logConsole(state.logs);
        const box = root.querySelector('#tunnel-log-console');
        if (box && atBottom) box.scrollTop = box.scrollHeight;
      }

      function paintOps(ops) {
        state.ops = ops || [];
        root.querySelector('#tunnel-ops-slot').innerHTML = opsList(state.ops);
      }

      async function refresh(silent) {
        if (busy) return;
        try {
          const results = await Promise.all([
            api.tunnel.status(),
            api.tunnel.logs(200),
            api.tunnel.ops(50)
          ]);
          if (disposed) return;
          lastError = '';
          paintStatus(results[0]);
          paintLogs(results[1] || []);
          paintOps(results[2] || []);
          if (!cfLoaded) {
            await refreshCloudflare();
            if (cfUi.cf && cfUi.cf.api_token_set && (cfUi.cf.account_id || cfUi.cf.tunnel_token_set) && !cfUi.loaded) await syncCloudflareTunnels();
          }
          if (!binaryLoaded) await refreshBinary(false);
          if (window.CFTApp) window.CFTApp.refreshGlobalStatus();
        } catch (error) {
          if (disposed) return;
          if (!silent && error.message !== lastError) {
            lastError = error.message;
            CFT.toast(error.message, 'error');
          }
        }
      }

      async function runAction(button, label, action, successMessage) {
        if (busy) return;
        busy = true;
        CFT.setBusy(button, true, label);
        try {
          const result = await action();
          CFT.toast(successMessage || '操作已完成', 'success');
          busy = false;
          await refresh(true);
          return result;
        } catch (error) {
          CFT.toast(error.message, 'error', 7000);
          busy = false;
          if (button && button.isConnected) CFT.setBusy(button, false);
          return null;
        }
      }

      async function startTunnel(button) {
        await runAction(button, '启动中…', () => api.tunnel.start(), '隧道已启动');
      }

      async function stopTunnel(button) {
        const confirmed = await CFT.confirm({
          title: '停止隧道',
          message: '停止后所有通过该隧道的域名将无法访问，直到再次启动。是否继续？',
          confirmText: '停止隧道',
          danger: true
        });
        if (!confirmed) return;
        await runAction(button, '停止中…', () => api.tunnel.stop(), '隧道已停止');
      }

      async function restartTunnel(button) {
        const confirmed = await CFT.confirm({
          title: '重启隧道',
          message: '将重新启动 cloudflared 进程，期间连接会短暂中断。是否继续？',
          confirmText: '重启'
        });
        if (!confirmed) return;
        await runAction(button, '重启中…', () => api.tunnel.restart(), '隧道已重启');
      }

      async function optimizeTunnel(button) {
        const confirmed = await CFT.confirm({
          title: '节点优化',
          message: '将使用最新测速结果中最优的 Cloudflare 边缘节点，通过热切换方式重建隧道连接。需要先完成测速。是否继续？',
          confirmText: '开始优化'
        });
        if (!confirmed) return;
        const result = await runAction(button, '优化中…', () => api.tunnel.optimize(), '节点优化完成');
        if (result && result.edges && result.edges.length) {
          CFT.toast('当前边缘：' + result.edges.join(', '), 'info');
        }
      }

      async function installBinary(button, force) {
        const wasRunning = !!(state.status && state.status.running);
        if (!force) {
          const confirmed = await CFT.confirm({
            title: '安装 / 更新 cloudflared',
            message: '安装包已内置 cloudflared，正常情况下无需下载；如内置文件缺失，将从 Cloudflare 官方地址下载当前平台的二进制。是否继续？',
            confirmText: '开始'
          });
          if (!confirmed) return;
        } else {
          const confirmed = await CFT.confirm({
            title: '更新 cloudflared',
            message: '将重新下载并覆盖现有 cloudflared' + (wasRunning ? '，更新期间会短暂停止隧道，完成后自动重启' : '') + '。是否继续？',
            confirmText: '立即更新',
            danger: true
          });
          if (!confirmed) return;
        }
        CFT.setBusy(button, true, force ? '更新中…' : '检查中…');
        try {
          if (wasRunning) await api.tunnel.stop();
          const result = await api.tunnel.install(force);
          if (result && result.version) CFT.toast('cloudflared 已就绪：' + result.version, 'success');
          else CFT.toast('cloudflared 已就绪', 'success');
          if (wasRunning) await api.tunnel.start();
          await refresh(true);
          await refreshBinary(true);
        } catch (error) {
          CFT.toast(error.message, 'error', 8000);
          if (wasRunning && !(state.status && state.status.running)) {
            try { await api.tunnel.start(); } catch (restartError) { /* 保留原始错误 */ }
          }
          if (button && button.isConnected) CFT.setBusy(button, false);
        }
      }

      async function openRouteModal(route) {
        if (!cfUi.selectedId) {
          CFT.toast('请先选择一个 Tunnel', 'warn');
          return;
        }
        const editing = !!route;
        const dnsData = await api.dns.domains().catch(function () { return null; });
        const zones = (dnsData && dnsData.zones) || [];
        const presets = ((dnsData && dnsData.domains) || []).filter(function (item) { return item && item.fqdn; });
        const initialHost = route && route.hostname ? String(route.hostname).toLowerCase() : '';
        function zoneFor(host) {
          host = String(host || '').toLowerCase().replace(/\.$/, '');
          return zones.filter(function (zone) {
            const name = String(zone.name || '').toLowerCase();
            return host === name || host.endsWith('.' + name);
          }).sort(function (a, b) { return String(b.name).length - String(a.name).length; })[0] || null;
        }
        function prefixFor(host, zone) {
          if (!zone) return '';
          host = String(host || '').toLowerCase().replace(/\.$/, '');
          const name = String(zone.name || '').toLowerCase();
          if (host === name) return '@';
          return host.slice(0, -(name.length + 1));
        }
        const initialZone = zoneFor(initialHost);
        let initialPrefix = prefixFor(initialHost, initialZone);
        let initialZoneId = initialZone ? initialZone.id : '';
        if (!editing) {
          const preset = presets.find(function (item) { return (item.record_name || '') !== '@'; }) || presets[0];
          if (preset) {
            initialPrefix = preset.record_name === '@' ? '@' : (preset.record_name || '');
            initialZoneId = preset.zone_id || ((zoneFor(preset.fqdn) || {}).id || '');
          } else if (zones.length) {
            initialPrefix = 'app';
            initialZoneId = zones[0].id;
          }
        }
        const zoneOptions = '<option value="">手动输入完整域名</option>' + zones.map(function (zone) {
          return '<option value="' + CFT.escape(zone.id) + '"' + (zone.id === initialZoneId ? ' selected' : '') + '>' + CFT.escape(zone.name) + '</option>';
        }).join('');
        const presetOptions = '<option value="">选择已配置域名自动带出</option>' + presets.map(function (item) {
          return '<option value="' + CFT.escape(item.fqdn) + '">' + CFT.escape(item.fqdn) + (item.record_name && item.record_name !== '@' ? ' · 前缀 ' + CFT.escape(item.record_name) : '') + '</option>';
        }).join('');
        const modal = CFT.modal({
          title: editing ? '编辑应用路由' : '新增应用路由',
          body: '<form id="cf-route-form" class="settings-form">' +
            '<div class="topcoat-field"><label class="topcoat-label">公网域名（hostname）</label>' +
              '<input class="topcoat-input mono" name="hostname" value="' + CFT.escape(initialHost) + '" placeholder="app.example.com" autocomplete="off" required>' +
              '<div class="topcoat-hint">客户访问的完整域名，必须已托管在当前 Cloudflare 账号。</div></div>' +
            (zones.length ? '<div class="topcoat-field"><label class="topcoat-label">通过配置前缀自动拼接</label>' +
              '<div class="cf-host-compose">' +
                '<input class="topcoat-input mono" name="host_prefix" value="' + CFT.escape(initialPrefix) + '" placeholder="app" autocomplete="off" aria-label="域名前缀">' +
                '<span class="cf-host-compose__dot">.</span>' +
                '<select class="topcoat-select mono" name="host_zone" aria-label="主域名">' + zoneOptions + '</select>' +
              '</div>' +
              '<div class="cf-host-compose__preview" data-host-preview></div>' +
              (presets.length ? '<div class="cf-host-preset"><label class="topcoat-label">从已配置域名自动带出</label><select class="topcoat-select" name="host_preset">' + presetOptions + '</select></div>' : '') +
              '<div class="topcoat-hint">填写前缀并选择主域名，完整 hostname 会自动拼接；修改上方完整域名也会反推前缀。</div></div>' : '') +
            '<div class="topcoat-field"><label class="topcoat-label">路径（可选）</label>' +
              '<input class="topcoat-input mono" name="path" value="' + CFT.escape(route && route.path ? route.path : '') + '" placeholder="/ 或 /api/*" autocomplete="off">' +
              '<div class="topcoat-hint">留空或 / 表示该域名根路径；同域名可配置多条路径规则。</div></div>' +
            '<div class="topcoat-field"><label class="topcoat-label">本地服务（service）</label>' +
              '<input class="topcoat-input mono" name="service" value="' + CFT.escape(route && route.service ? route.service : '') + '" placeholder="http://127.0.0.1:8080" autocomplete="off" required>' +
              '<div class="topcoat-hint">支持 http://、https://、tcp://、ssh://、rdp://、smb://、unix:、http_status:404。</div></div>' +
            '<div class="safety-note">' + CFT.icon('alert') + '<span>会读取并覆盖 Cloudflare 远程 ingress，其他路由和 catch-all 会保留；同时自动把公网域名 CNAME 指向当前 Tunnel（Proxied）。写入需要 <span class="topcoat-code">Cloudflare Tunnel:Write</span> 与 <span class="topcoat-code">DNS:Edit</span> 权限。</span></div>' +
            '<div class="login-error" data-error style="min-height:16px;"></div>' +
          '</form>',
          footer: '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="save" type="button">' + (editing ? '保存修改' : '添加路由') + '</button>'
        });
        const form = modal.el.querySelector('#cf-route-form');
        const save = modal.el.querySelector('[data-act="save"]');
        const errorBox = modal.el.querySelector('[data-error]');
        const hostInput = form.elements.hostname;
        const prefixInput = form.elements.host_prefix;
        const zoneSelect = form.elements.host_zone;
        const presetSelect = form.elements.host_preset;
        const preview = form.querySelector('[data-host-preview]');
        function syncPreview() {
          const zone = zoneSelect && zones.find(function (item) { return item.id === zoneSelect.value; });
          const value = hostInput.value.trim().toLowerCase();
          if (preview) {
            preview.innerHTML = value
              ? CFT.icon('route') + '<span>将写入 <span class="mono">' + CFT.escape(value) + '</span>' + (zone ? ' <span class="muted">· ' + CFT.escape(zone.name) + '</span>' : '') + '</span>'
              : '<span class="muted">填写前缀或完整域名后预览</span>';
          }
        }
        function composeHost() {
          if (!prefixInput || !zoneSelect) return;
          const zone = zones.find(function (item) { return item.id === zoneSelect.value; });
          if (!zone) return;
          let prefix = prefixInput.value.trim().toLowerCase().replace(/^\.+|\.+$/g, '');
          if (prefix === '@') prefix = '';
          hostInput.value = prefix ? prefix + '.' + zone.name : zone.name;
          syncPreview();
        }
        function parseHost() {
          if (!prefixInput || !zoneSelect) return;
          const host = hostInput.value.trim().toLowerCase().replace(/\.$/, '');
          const zone = zoneFor(host);
          zoneSelect.value = zone ? zone.id : '';
          prefixInput.value = zone ? prefixFor(host, zone) : '';
          syncPreview();
        }
        if (prefixInput) {
          prefixInput.addEventListener('input', composeHost);
          zoneSelect.addEventListener('change', composeHost);
          hostInput.addEventListener('input', parseHost);
          if (presetSelect) {
            presetSelect.addEventListener('change', function () {
              const preset = presets.find(function (item) { return item.fqdn === presetSelect.value; });
              if (!preset) return;
              hostInput.value = preset.fqdn;
              parseHost();
              presetSelect.value = '';
            });
          }
        }
        syncPreview();
        if (!initialHost && prefixInput && zoneSelect && zoneSelect.value) composeHost();
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        save.onclick = async () => {
          const hostname = hostInput.value.trim().toLowerCase();
          const path = form.elements.path.value.trim();
          const service = form.elements.service.value.trim();
          if (!hostname || !service) {
            errorBox.textContent = '请填写公网域名和本地服务地址';
            errorBox.classList.add('visible');
            return;
          }
          if (!/^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/.test(hostname)) {
            errorBox.textContent = '公网域名格式不正确，例如 app.example.com';
            errorBox.classList.add('visible');
            return;
          }
          CFT.setBusy(save, true, '写入中…');
          errorBox.classList.remove('visible');
          try {
            const result = await api.tunnel.saveRoute(cfUi.selectedId, {
              hostname,
              path,
              service,
              original_hostname: editing ? route.hostname : null,
              original_path: editing ? (route.path || '') : null
            });
            cfUi.detail = (result && result.detail) || cfUi.detail;
            modal.close();
            CFT.toast((result && result.message) || (editing ? '应用路由已更新' : '应用路由已添加'), result && result.dns_error ? 'warn' : 'success', result && result.dns_error ? 10000 : 4000);
            paintCloudflare();
            await refreshCloudflare();
            await refresh(true);
          } catch (error) {
            errorBox.textContent = error.message;
            errorBox.classList.add('visible');
            CFT.setBusy(save, false);
          }
        };
        setTimeout(() => (prefixInput || hostInput).focus(), 60);
      }

      async function repairRouteDns(button) {
        if (!cfUi.selectedId) {
          CFT.toast('请先选择 Tunnel', 'warn');
          return;
        }
        CFT.setBusy(button, true, '检查中…');
        try {
          const result = await api.tunnel.repairRouteDns(cfUi.selectedId);
          const errors = result.errors || [];
          const repaired = result.repaired || [];
          if (errors.length) {
            const modal = CFT.modal({
              title: 'CNAME 检查结果',
              body: '<div class="section-note">' + CFT.escape(result.message || '') + '</div>' +
                '<div class="saas-errors">' + errors.map(function (item) {
                  return '<div>' + CFT.icon('alert') + '<span>' + CFT.escape(item) + '</span></div>';
                }).join('') + '</div>',
              footer: '<button class="topcoat-button" data-act="close" type="button">关闭</button>'
            });
            modal.el.querySelector('[data-act="close"]').onclick = modal.close;
            CFT.toast(result.message || '部分 CNAME 修复失败', 'warn', 8000);
          } else {
            CFT.toast(result.message || ('已检查 ' + repaired.length + ' 条 CNAME'), 'success');
          }
          await refreshCloudflare();
        } catch (error) {
          CFT.toast(error.message, 'error', 8000);
        } finally {
          if (button && button.isConnected) CFT.setBusy(button, false);
        }
      }

      async function deleteRoute(button, index) {
        const route = cfUi.detail && cfUi.detail.routes ? cfUi.detail.routes[index] : null;
        if (!route || !route.hostname) {
          CFT.toast('默认 catch-all 规则不能删除', 'warn');
          return;
        }
        const confirmed = await CFT.confirm({
          title: '删除应用路由',
          message: '将从 Cloudflare 远程 ingress 删除「' + route.hostname + (route.path || '/') + ' → ' + route.service + '」。删除后该域名立即无法通过此隧道访问。是否继续？',
          confirmText: '删除路由',
          danger: true
        });
        if (!confirmed) return;
        CFT.setBusy(button, true, '删除中…');
        try {
          const result = await api.tunnel.deleteRoute(cfUi.selectedId, {
            hostname: route.hostname,
            path: route.path || ''
          });
          cfUi.detail = (result && result.detail) || cfUi.detail;
          CFT.toast((result && result.message) || '应用路由已删除', 'success');
          paintCloudflare();
          await refresh(true);
        } catch (error) {
          CFT.toast(error.message, 'error', 8000);
          if (button && button.isConnected) CFT.setBusy(button, false);
        }
      }

      function openParamsModal() {
        const status = state.status || {};
        const configured = status.protocol || 'http2';
        const protocol = configured === 'http3' ? 'quic' : configured;
        const modal = CFT.modal({
          title: '隧道运行参数',
          body: '<form id="tunnel-params-form" class="settings-form">' +
            '<div class="topcoat-field"><label class="topcoat-label">传输协议</label>' +
              '<select class="topcoat-select" name="protocol">' +
                '<option value="auto"' + (protocol === 'auto' ? ' selected' : '') + '>auto（优先 QUIC，UDP 不通时回退 HTTP/2）</option>' +
                '<option value="http2"' + (protocol === 'http2' ? ' selected' : '') + '>HTTP/2（TCP，兼容性最好）</option>' +
                '<option value="quic"' + (protocol === 'quic' ? ' selected' : '') + '>QUIC（HTTP/3，UDP，延迟更低）</option>' +
              '</select>' +
              '<div class="topcoat-hint">修改后会重新启动 cloudflared 生效。若防火墙未放行 UDP 7844，请选择 HTTP/2 或 auto。</div></div>' +
            '<div class="topcoat-field"><label class="topcoat-label">日志级别</label>' +
              '<select class="topcoat-select" name="loglevel">' +
                ['info', 'warn', 'error', 'debug'].map((level) => '<option value="' + level + '"' + ((status.loglevel || 'info') === level ? ' selected' : '') + '>' + level + '</option>').join('') +
              '</select></div>' +
            '<div class="safety-note">' + CFT.icon('info') + '<span>当前 cloudflared 已移除自定义 <span class="topcoat-code">--edge</span> 与 <span class="topcoat-code">--connections</span> 参数，边缘节点和连接数由 cloudflared 自动管理。测速结果按<strong>平均延迟升序</strong>排序，延迟最低的节点优先写入 DNS A 记录；切换 DNS 不会重启隧道。</span></div>' +
            '<label class="topcoat-checkbox"><input type="checkbox" name="restart" ' + (status.running ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>保存后立即重启隧道</span></label>' +
            '<div class="login-error" data-error style="min-height:16px;"></div>' +
          '</form>',
          footer: '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="save" type="button">保存参数</button>'
        });
        const form = modal.el.querySelector('#tunnel-params-form');
        const save = modal.el.querySelector('[data-act="save"]');
        const errorBox = modal.el.querySelector('[data-error]');
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        save.onclick = async () => {
          CFT.setBusy(save, true, '保存中…');
          errorBox.classList.remove('visible');
          try {
            const config = await api.config.get();
            const tunnel = Object.assign({}, config.tunnel || {});
            delete tunnel.token_enc;
            delete tunnel.token_set;
            delete tunnel.token_preview;
            tunnel.protocol = form.elements.protocol.value;
            tunnel.loglevel = form.elements.loglevel.value;
            await api.config.update({ tunnel });
            if (form.elements.restart.checked && status.running) {
              await api.tunnel.restart();
            }
            modal.close();
            CFT.toast('运行参数已保存' + (form.elements.restart.checked && status.running ? '，隧道已重启' : ''), 'success');
            await refresh(true);
            await refreshCloudflare();
          } catch (error) {
            errorBox.textContent = error.message;
            errorBox.classList.add('visible');
            CFT.setBusy(save, false);
          }
        };
      }

      function openTokenModal(focusApi) {
        const status = state.status || {};
        const cf = cfUi.cf || {};
        const hasTunnel = !!status.token_set;
        const hasApi = !!cf.api_token_set;
        const hasAccount = !!cf.account_id;
        const hasAny = hasTunnel || hasApi || hasAccount;
        const showFields = !hasAny || (focusApi && !hasApi);
        const credentialSummary =
          '<div class="credential-summary">' +
            '<div class="credential-summary__row"><span class="credential-summary__label">Tunnel Token</span>' +
              '<span class="topcoat-badge ' + (hasTunnel ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '">' + (hasTunnel ? '已加密保存' : '未配置') + '</span>' +
              '<span class="fs-11 muted mono">' + CFT.escape(cf.tunnel_token_preview || (hasTunnel ? '已配置，无需重复填写' : '用于 cloudflared 建立连接')) + '</span></div>' +
            '<div class="credential-summary__row"><span class="credential-summary__label">账号 API Token</span>' +
              '<span class="topcoat-badge ' + (hasApi ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '">' + (hasApi ? '已加密保存' : '未配置') + '</span>' +
              '<span class="fs-11 muted">' + (hasApi ? '读取隧道、ingress 与 DNS 时自动复用' : '用于读取隧道列表与应用路由') + '</span></div>' +
            '<div class="credential-summary__row"><span class="credential-summary__label">Account ID</span>' +
              '<span class="topcoat-badge ' + (hasAccount ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '">' + (hasAccount ? '已配置' : '未配置') + '</span>' +
              '<span class="fs-11 muted mono">' + CFT.escape(cf.account_id || '填写一次后自动复用') + '</span></div>' +
            (hasAny ? '<div class="credential-summary__actions"><span class="fs-11 muted">内网穿透与 SaaS 共用这份凭证，保存后所有页面自动复用。</span><button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="toggle-credentials" type="button">' + CFT.icon('settings') + (showFields ? '收起' : '更换凭证或账号') + '</button></div>' : '') +
          '</div>';
        const modal = CFT.modal({
          title: 'Cloudflare 凭证与 Account ID',
          body: '<form id="tunnel-token-form" class="settings-form">' +
            credentialSummary +
            '<div class="credential-fields"' + (showFields ? '' : ' style="display:none;"') + '>' +
            '<div class="topcoat-field"><label class="topcoat-label">Cloudflare Tunnel Token（连接凭证）</label>' +
              '<input class="topcoat-text-input topcoat-text-input--mono" name="token" type="password" placeholder="' + (hasTunnel ? '已配置，留空保持不变' : '粘贴隧道 Token（eyJ...）') + '" autocomplete="off">' +
              '<div class="topcoat-hint">在 Cloudflare Zero Trust → Networks → Tunnels 创建隧道后获取。它只负责让 cloudflared 建立连接，不能读取隧道名称或配置。</div></div>' +
            '<div class="topcoat-field"><label class="topcoat-label">Cloudflare Account ID</label>' +
              '<input class="topcoat-text-input topcoat-text-input--mono" name="account_id" value="' + CFT.escape(cf.account_id || '') + '" placeholder="32 位十六进制 Account ID" autocomplete="off">' +
              '<div class="topcoat-hint">用于列出账号下的隧道。可在 Cloudflare 控制台右侧栏或域名 Overview 页面底部复制；只需填写一次。</div></div>' +
            '<div class="topcoat-field"><label class="topcoat-label">Cloudflare 账号 API Token（管理凭证）</label>' +
              '<input class="topcoat-text-input topcoat-text-input--mono" name="api_token" type="password" placeholder="' + (hasApi ? '已配置，留空保持不变' : '粘贴 Cloudflare API Token（读取和写入隧道/路由所需）') + '" autocomplete="off">' +
              '<div class="topcoat-hint">用于读取隧道列表、名称、状态和 ingress，以及写入应用路由。权限至少包含 <span class="topcoat-code">Cloudflare Tunnel:Read</span>，直接维护应用路由还需要 <span class="topcoat-code">Cloudflare Tunnel:Write</span>。如同时用于 DNS 更新，再勾选 <span class="topcoat-code">Zone:Read</span> 与 <span class="topcoat-code">DNS:Edit</span>。与 DNS 更新页、SaaS 页共用同一份 Token。</div>' +
              '<div class="mt-8"><a href="https://dash.cloudflare.com/profile/api-tokens" target="_blank" rel="noopener" class="fs-11" style="display:inline-flex;align-items:center;gap:5px;">前往 Cloudflare 创建 API Token' + CFT.icon('external', 'inline-icon') + '</a></div></div>' +
            '<label class="topcoat-checkbox"><input type="checkbox" name="restart" ' + (status.running ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>更换 Tunnel Token 后立即重启隧道使其生效</span></label>' +
            '</div>' +
            '<div class="login-error" data-error style="min-height:16px;"></div>' +
          '</form>',
          footer: '<button class="topcoat-button" data-act="cancel" type="button">关闭</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="save" type="button">' + (showFields ? '验证并加密保存' : '完成') + '</button>'
        });
        const form = modal.el.querySelector('#tunnel-token-form');
        const save = modal.el.querySelector('[data-act="save"]');
        const errorBox = modal.el.querySelector('[data-error]');
        const fields = modal.el.querySelector('.credential-fields');
        const toggle = modal.el.querySelector('[data-act="toggle-credentials"]');
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        if (toggle) {
          toggle.onclick = () => {
            const hidden = fields.style.display === 'none';
            fields.style.display = hidden ? '' : 'none';
            toggle.innerHTML = CFT.icon('settings') + (hidden ? '收起' : '更换凭证或账号');
            save.textContent = hidden ? '验证并加密保存' : '完成';
          };
        }
        save.onclick = async () => {
          const editing = !!fields && fields.style.display !== 'none';
          if (!editing) {
            modal.close();
            if (hasAny) CFT.toast('凭证已配置，后续无需重复填写', 'info');
            return;
          }
          const token = form.elements.token.value.trim();
          const apiToken = form.elements.api_token.value.trim();
          const accountId = form.elements.account_id.value.trim();
          const accountChanged = !!accountId && accountId !== (cf.account_id || '');
          if (!token && !apiToken && !accountChanged) {
            errorBox.textContent = hasAny ? '没有填写新内容；现有凭证会继续复用' : '请至少填写 Tunnel Token、Account ID 或账号 API Token';
            errorBox.classList.add('visible');
            return;
          }
          CFT.setBusy(save, true, '验证中…');
          errorBox.classList.remove('visible');
          try {
            if (apiToken || accountChanged) await api.tunnel.saveApiToken(apiToken, accountId);
            if (token) {
              await api.tunnel.saveToken(token, form.elements.restart.checked);
            }
            modal.close();
            const saved = [];
            if (token) saved.push('Tunnel Token');
            if (apiToken) saved.push('账号 API Token');
            if (accountChanged) saved.push('Account ID');
            CFT.toast(saved.join('、') + ' 已保存，后续自动复用', 'success');
            await refresh(true);
            await refreshCloudflare();
            if (cfUi.cf && cfUi.cf.api_token_set) await syncCloudflareTunnels();
            await refreshBinary(true);
          } catch (error) {
            errorBox.textContent = error.message;
            errorBox.classList.add('visible');
            CFT.setBusy(save, false);
          }
        };
        setTimeout(() => {
          if (fields.style.display === 'none') return;
          (focusApi && !hasApi ? form.elements.api_token : form.elements.token).focus();
        }, 60);
      }

      root.addEventListener('click', async (event) => {
        const action = event.target.closest('[data-act]');
        if (!action) return;
        const act = action.dataset.act;
        if (act === 'refresh') {
          await refresh(false);
        } else if (act === 'refresh-logs') {
          CFT.setBusy(action, true);
          await refresh(true);
          CFT.setBusy(action, false);
        } else if (act === 'start') {
          startTunnel(action);
        } else if (act === 'stop') {
          stopTunnel(action);
        } else if (act === 'restart') {
          restartTunnel(action);
        } else if (act === 'optimize') {
          optimizeTunnel(action);
        } else if (act === 'install') {
          installBinary(action, false);
        } else if (act === 'update-binary') {
          installBinary(action, true);
        } else if (act === 'params') {
          openParamsModal();
        } else if (act === 'cf-dns-repair') {
          await repairRouteDns(action);
        } else if (act === 'cf-refresh') {
          await syncCloudflareTunnels();
        } else if (act === 'cf-detail') {
          await loadTunnelDetail(action.dataset.id);
        } else if (act === 'cf-use') {
          await useCloudflareTunnel(action, action.dataset.id);
        } else if (act === 'cf-route-add') {
          openRouteModal(null);
        } else if (act === 'cf-route-edit') {
          const route = cfUi.detail && cfUi.detail.routes ? cfUi.detail.routes[Number(action.dataset.index)] : null;
          if (route) openRouteModal(route);
        } else if (act === 'cf-route-delete') {
          await deleteRoute(action, Number(action.dataset.index));
        } else if (act === 'token') {
          openTokenModal(false);
        } else if (act === 'api-token') {
          openTokenModal(true);
        }
      });

      root.addEventListener('change', async (event) => {
        if (event.target.matches('[data-act="cf-select"]')) {
          await loadTunnelDetail(event.target.value);
        }
      });

      await refresh(false);
      timer = setInterval(() => {
        if (!document.hidden) refresh(true);
      }, 5000);

      return function cleanup() {
        disposed = true;
        clearInterval(timer);
      };
    }
  };
})();
