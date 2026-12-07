/* 应用外壳：登录态、Hash 路由、全局隧道状态 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  const ROUTES = ['dashboard', 'speedtest', 'dns', 'tunnel', 'saas', 'logs', 'settings'];
  const TITLES = {
    dashboard: '仪表盘',
    speedtest: '域名路由跳点测试',
    dns: 'DNS 更新',
    tunnel: '内网穿透',
    saas: 'SaaS 加速',
    logs: '日志中心',
    settings: '系统设置'
  };

  let session = null;
  let cleanup = null;
  let statusTimer = null;

  function parseHash() {
    const raw = window.location.hash.replace(/^#\/?/, '');
    const [name, search] = raw.split('?');
    const page = ROUTES.indexOf(name) >= 0 ? name : 'dashboard';
    return { page, params: new URLSearchParams(search || '') };
  }

  function setActiveNav(page) {
    CFT.$$('.nav-link').forEach((link) => {
      link.classList.toggle('active', link.dataset.page === page);
    });
  }

  function errorPanel(message, retry) {
    const box = CFT.el(
      '<div class="topcoat-card" style="margin-top:8px;">' +
        '<div class="topcoat-card__body">' +
          '<div class="topcoat-empty">' + CFT.icon('alert') +
            '<div class="topcoat-empty__title">页面加载失败</div>' +
            '<div class="topcoat-empty__hint">' + CFT.escape(message) + '</div>' +
          '</div>' +
        '</div>' +
      '</div>'
    );
    if (retry) {
      const button = CFT.el('<button class="topcoat-button topcoat-button--sm" type="button" style="display:block;margin:0 auto;">重新加载</button>');
      button.onclick = () => render();
      box.querySelector('.topcoat-empty').appendChild(button);
    }
    return box;
  }

  async function render() {
    if (!session) return;
    const { page, params } = parseHash();
    if (typeof cleanup === 'function') {
      try { cleanup(); } catch (error) { /* ignore */ }
    }
    cleanup = null;
    setActiveNav(page);
    document.title = TITLES[page] + ' · CF 隧道加速工具';
    const modalRoot = document.getElementById('modal-root');
    if (modalRoot) modalRoot.innerHTML = '';

    const view = document.getElementById('view');
    if (!view) return;
    view.innerHTML = CFT.loading('正在加载' + TITLES[page] + '…');
    const module = window.Views && window.Views[page];
    if (!module || typeof module.render !== 'function') {
      view.innerHTML = '';
      view.appendChild(errorPanel('页面模块未加载，请刷新后重试'));
      return;
    }
    try {
      const result = await module.render(view, { params, session });
      if (typeof result === 'function') cleanup = result;
    } catch (error) {
      console.error('[page]', page, error);
      view.innerHTML = '';
      view.appendChild(errorPanel(error.message || '未知错误', true));
    }
    const content = document.getElementById('content');
    if (content) content.scrollTop = 0;
  }

  async function refreshGlobalStatus() {
    const dot = document.getElementById('global-dot');
    const text = document.getElementById('global-status-text');
    if (!dot || !text) return;
    try {
      const status = await api.tunnel.status();
      const meta = CFT.tunnelMeta(status);
      dot.className = 'topcoat-status-dot ' + meta.dot;
      text.textContent = meta.label;
      const edges = (status.connected_edges && status.connected_edges.length)
        ? status.connected_edges.join(', ')
        : (status.edges || []).join(', ');
      document.getElementById('global-status').title = edges
        ? '隧道' + meta.label + ' · 边缘 ' + edges
        : '隧道' + meta.label;
      window.CFT_STATE = window.CFT_STATE || {};
      window.CFT_STATE.tunnel = status;
    } catch (error) {
      dot.className = 'topcoat-status-dot topcoat-status-dot--error';
      text.textContent = '服务异常';
    }
  }

  function navigate(page) {
    if (window.location.hash === '#/' + page) {
      render();
    } else {
      window.location.hash = '#/' + page;
    }
  }

  async function logout() {
    const confirmed = await CFT.confirm({
      title: '退出登录',
      message: '退出后需要重新输入账号密码才能进入控制台，是否继续？',
      confirmText: '退出登录'
    });
    if (!confirmed) return;
    try {
      await api.auth.logout();
    } catch (error) {
      /* 会话可能已失效，直接跳转 */
    }
    window.location.href = '/login.html';
  }

  async function init() {
    CFT.initTheme();
    const themeButton = document.getElementById('theme-toggle');
    if (themeButton) themeButton.onclick = () => CFT.toggleTheme();
    const logoutButton = document.getElementById('logout-btn');
    if (logoutButton) logoutButton.onclick = logout;
    const alertButton = document.getElementById('alert-btn');
    if (alertButton) alertButton.onclick = () => navigate('logs');
    const statusPill = document.getElementById('global-status');
    if (statusPill) statusPill.onclick = () => navigate('tunnel');

    try {
      session = await api.auth.session();
    } catch (error) {
      if (error.status !== 401) {
        document.getElementById('view').innerHTML = '';
        document.getElementById('view').appendChild(errorPanel(error.message, false));
      }
      return;
    }

    if (session.onboarding_completed === false && window.SetupWizard) {
      window.SetupWizard.start(session);
      return;
    }

    const userNode = document.getElementById('current-user');
    if (userNode) userNode.textContent = session.username || 'admin';
    const versionNode = document.getElementById('brand-version');
    if (versionNode && session.version) versionNode.textContent = 'v' + session.version;
    const sidebarVersion = document.getElementById('sidebar-version');
    if (sidebarVersion && session.version) sidebarVersion.textContent = 'v' + session.version;
    try {
      if (!localStorage.getItem('cft-theme') && session.theme) CFT.setTheme(session.theme);
    } catch (error) { /* ignore */ }

    window.addEventListener('hashchange', render);
    await render();
    await refreshGlobalStatus();
    clearInterval(statusTimer);
    statusTimer = setInterval(refreshGlobalStatus, 15000);

    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) refreshGlobalStatus();
    });
  }

  window.CFTApp = {
    navigate,
    refreshGlobalStatus,
    getSession: () => session
  };

  document.addEventListener('DOMContentLoaded', init);
})();
