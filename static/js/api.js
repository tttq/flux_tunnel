/* API 客户端：统一响应解包、错误处理、鉴权跳转与文件下载 */
(function () {
  'use strict';

  const CFT = window.CFT;

  class ApiError extends Error {
    constructor(message, status, code) {
      super(message);
      this.name = 'ApiError';
      this.status = status || 0;
      this.code = code;
    }
  }

  async function request(path, options) {
    const opts = options || {};
    const method = (opts.method || 'GET').toUpperCase();
    const headers = Object.assign({ Accept: 'application/json' }, opts.headers || {});
    let body;
    if (opts.body !== undefined) {
      headers['Content-Type'] = 'application/json';
      body = JSON.stringify(opts.body);
    }
    if (method !== 'GET' && method !== 'HEAD') {
      headers['X-Requested-With'] = 'XMLHttpRequest';
    }

    let response;
    try {
      response = await fetch('/api' + path, {
        method,
        headers,
        body,
        credentials: 'same-origin',
        cache: 'no-store'
      });
    } catch (error) {
      throw new ApiError('无法连接后端服务，请检查服务是否运行', 0, 'network');
    }

    if (response.status === 401) {
      const onLogin = /\/login\.html$/.test(window.location.pathname);
      if (!onLogin && path !== '/auth/login') {
        window.location.href = '/login.html?expired=1';
      }
      throw new ApiError('登录状态已失效，请重新登录', 401, 'unauthorized');
    }

    const text = await response.text();
    let payload = null;
    if (text) {
      try {
        payload = JSON.parse(text);
      } catch (error) {
        throw new ApiError('服务返回了非 JSON 数据（HTTP ' + response.status + '）', response.status, 'bad_response');
      }
    }

    if (!response.ok || (payload && payload.code !== 0)) {
      const message = (payload && (payload.message || payload.error)) || ('请求失败（HTTP ' + response.status + '）');
      throw new ApiError(message, response.status, payload && payload.code);
    }
    return payload ? payload.data : null;
  }

  function parseFilename(disposition, fallback) {
    if (!disposition) return fallback;
    const utf8 = /filename\*=UTF-8''([^;]+)/i.exec(disposition);
    if (utf8) {
      try { return decodeURIComponent(utf8[1]); } catch (error) { /* ignore */ }
    }
    const plain = /filename="?([^";]+)"?/i.exec(disposition);
    return plain ? plain[1] : fallback;
  }

  async function download(path, options) {
    const opts = options || {};
    const method = opts.method || 'GET';
    const headers = {};
    if (method !== 'GET') headers['X-Requested-With'] = 'XMLHttpRequest';
    const response = await fetch('/api' + path, {
      method,
      headers,
      credentials: 'same-origin',
      cache: 'no-store'
    });
    if (response.status === 401) {
      const onLogin = /\/login\.html$/.test(window.location.pathname);
      if (!onLogin) {
        window.location.href = '/login.html?expired=1';
      }
      throw new ApiError('登录状态已失效，请重新登录', 401);
    }
    if (!response.ok) {
      let message = '下载失败（HTTP ' + response.status + '）';
      try {
        const data = await response.json();
        message = data.message || message;
      } catch (error) { /* ignore */ }
      throw new ApiError(message, response.status);
    }
    const blob = await response.blob();
    const filename = parseFilename(
      response.headers.get('Content-Disposition'),
      opts.fallbackName || 'download.txt'
    );
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = filename;
    document.body.appendChild(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
    return filename;
  }

  function query(params) {
    const search = new URLSearchParams();
    Object.keys(params || {}).forEach((key) => {
      const value = params[key];
      if (value !== undefined && value !== null && value !== '') search.set(key, value);
    });
    const text = search.toString();
    return text ? '?' + text : '';
  }

  const api = {
    request,
    get: (path) => request(path),
    post: (path, body) => request(path, { method: 'POST', body: body === undefined ? {} : body }),
    put: (path, body) => request(path, { method: 'PUT', body }),
    del: (path) => request(path, { method: 'DELETE' }),
    download,
    ApiError
  };

  api.auth = {
    login: (username, password, remember) =>
      request('/auth/login', { method: 'POST', body: { username, password, remember: !!remember } }),
    logout: () => request('/auth/logout', { method: 'POST', body: {} }),
    session: () => request('/auth/session'),
    changePassword: (oldPassword, newPassword) =>
      request('/auth/password', { method: 'POST', body: { old_password: oldPassword, new_password: newPassword } })
  };

  api.setup = {
    status: () => request('/setup/status'),
    complete: (payload) => request('/setup/complete', { method: 'POST', body: payload })
  };

  api.runtime = {
    status: () => request('/system/runtime'),
    update: (payload) => request('/system/runtime', { method: 'POST', body: payload })
  };

  api.dashboard = {
    overview: () => request('/dashboard/overview')
  };

  api.speedtest = {
    domains: () => request('/speedtest/domains'),
    addDomain: (payload) => request('/speedtest/domains', { method: 'POST', body: payload }),
    importDomains: (payload) => request('/speedtest/domains/import', { method: 'POST', body: payload }),
    updateDomain: (id, payload) => request('/speedtest/domains/' + encodeURIComponent(id), { method: 'PUT', body: payload }),
    deleteDomain: (id) => request('/speedtest/domains/' + encodeURIComponent(id), { method: 'DELETE' }),
    toggleDomain: (id, enabled) => request('/speedtest/domains/' + encodeURIComponent(id) + '/toggle', { method: 'POST', body: { enabled } }),
    run: (payload) => request('/speedtest/run', { method: 'POST', body: payload || {} }),
    routeTrace: (payload) => request('/speedtest/route-trace', { method: 'POST', body: payload || {} }),
    status: () => request('/speedtest/status'),
    latest: (domainId) => request('/speedtest/result/latest' + query({ domain_id: domainId })),
    history: (domainId, limit) => request('/speedtest/history' + query({ domain_id: domainId, limit: limit || 50 })),
    historyDetail: (id) => request('/speedtest/history/' + encodeURIComponent(id)),
    historyExportUrl: (id) => '/api/speedtest/history/' + encodeURIComponent(id) + '/export'
  };

  api.dns = {
    domains: () => request('/dns/domains'),
    saveToken: (token) => request('/dns/token', { method: 'POST', body: { token } }),
    sync: () => request('/dns/sync', { method: 'POST', body: {} }),
    update: (domainId, options) =>
      request('/dns/update', { method: 'POST', body: Object.assign({ domain_id: domainId }, options || {}) }),
    applyAll: () => request('/dns/apply-all', { method: 'POST', body: {} }),
    history: (limit) => request('/dns/history' + query({ limit: limit || 60 })),
    rollback: (id) => request('/dns/rollback/' + encodeURIComponent(id), { method: 'POST', body: {} })
  };

  api.tunnel = {
    status: () => request('/tunnel/status'),
    start: () => request('/tunnel/start', { method: 'POST', body: {} }),
    stop: () => request('/tunnel/stop', { method: 'POST', body: {} }),
    restart: () => request('/tunnel/restart', { method: 'POST', body: {} }),
    optimize: () => request('/tunnel/optimize', { method: 'POST', body: {} }),
    saveToken: (token, restart) =>
      request('/tunnel/token', { method: 'POST', body: { token, restart: !!restart } }),
    saveApiToken: (token, accountId) =>
      request('/tunnel/api-token', { method: 'POST', body: { token: token || '', account_id: accountId || '' } }),
    cloudflare: () => request('/tunnel/cloudflare'),
    cloudflareTunnels: () => request('/tunnel/cloudflare/tunnels'),
    cloudflareTunnel: (id) => request('/tunnel/cloudflare/tunnels/' + encodeURIComponent(id)),
    saveRoute: (id, payload) => request('/tunnel/cloudflare/tunnels/' + encodeURIComponent(id) + '/routes', { method: 'POST', body: payload }),
    deleteRoute: (id, payload) => request('/tunnel/cloudflare/tunnels/' + encodeURIComponent(id) + '/routes/delete', { method: 'POST', body: payload }),
    repairRouteDns: (id) => request('/tunnel/cloudflare/tunnels/' + encodeURIComponent(id) + '/routes/dns', { method: 'POST', body: {} }),
    useTunnel: (id) => request('/tunnel/cloudflare/use', { method: 'POST', body: { tunnel_id: id } }),
    logs: (limit) => request('/tunnel/logs' + query({ limit: limit || 200 })),
    ops: (limit) => request('/tunnel/ops' + query({ limit: limit || 50 })),
    install: (force) => request('/tunnel/install', { method: 'POST', body: { force: !!force } }),
    binary: () => request('/tunnel/binary')
  };

  api.logs = {
    list: (params) => request('/logs/list' + query(params)),
    exportUrl: (params) => '/api/logs/export' + query(params)
  };

  api.saas = {
    status: (hostname) => request('/saas/status' + (hostname ? query({ hostname }) : '')),
    domains: () => request('/saas/domains'),
    config: () => request('/saas/config'),
    saveConfig: (payload) => request('/saas/config', { method: 'POST', body: payload }),
    preflight: (input) => request('/saas/preflight', { method: 'POST', body: input }),
    addressTest: (input) => request('/saas/address-test', { method: 'POST', body: input }),
    plan: (input) => request('/saas/plan', { method: 'POST', body: input }),
    apply: (payload) => request('/saas/apply', { method: 'POST', body: payload }),
    applyDomain: (hostname) => request('/saas/domains/apply', { method: 'POST', body: { hostname, confirm_high_risk: true } }),
    job: (id) => request('/saas/jobs/' + encodeURIComponent(id)),
    cancel: (id) => request('/saas/jobs/' + encodeURIComponent(id) + '/cancel', { method: 'POST', body: {} }),
    verify: (deep) => request('/saas/verify', { method: 'POST', body: { deep: deep !== false } }),
    refresh: () => request('/saas/refresh', { method: 'POST', body: { force: true } }),
    rollback: (payload) => request('/saas/rollback', { method: 'POST', body: payload }),
    history: (limit) => request('/saas/history' + query({ limit: limit || 30 })),
    diagnostics: () => request('/saas/diagnostics')
  };

  api.config = {
    get: () => request('/config'),
    update: (patch) => request('/config', { method: 'POST', body: patch }),
    backup: (redacted) => download('/config/backup?redacted=' + (redacted ? 'true' : 'false'), {
      method: 'POST',
      fallbackName: 'flux_tunnel-config.json'
    }),
    restore: (value) => request('/config/restore', { method: 'POST', body: value }),
    reset: () => request('/config/reset', { method: 'POST', body: {} }),
    paths: () => request('/config/paths')
  };

  window.api = api;
})();
