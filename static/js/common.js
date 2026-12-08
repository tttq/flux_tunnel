/* 通用工具、图标库、Toast / Modal / 主题 */
(function () {
  'use strict';

  const CFT = (window.CFT = {});

  CFT.$ = (selector, root) => (root || document).querySelector(selector);
  CFT.$$ = (selector, root) => Array.from((root || document).querySelectorAll(selector));

  CFT.escape = function (value) {
    if (value === null || value === undefined) return '';
    return String(value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  };

  CFT.el = function (html) {
    const template = document.createElement('template');
    template.innerHTML = html.trim();
    return template.content.firstElementChild;
  };

  /* ---------------- icons ---------------- */
  const ICONS = {
    play: '<polygon points="6 4 20 12 6 20 6 4"/>',
    stop: '<rect x="6" y="6" width="12" height="12" rx="1.4"/>',
    restart: '<path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/>',
    zap: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>',
    refresh: '<polyline points="23 4 23 10 17 10"/><polyline points="1 20 1 14 7 14"/><path d="M3.5 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.65 4.36A9 9 0 0 0 20.5 15"/>',
    plus: '<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>',
    upload: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/>',
    download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/>',
    trash: '<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><line x1="10" y1="11" x2="10" y2="17"/><line x1="14" y1="11" x2="14" y2="17"/>',
    copy: '<rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
    search: '<circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.2" y2="16.2"/>',
    globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18z"/>',
    shield: '<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/><polyline points="9 12 11 14 15 10"/>',
    cloud: '<path d="M17.5 19a4.5 4.5 0 0 0 .5-8.96A6 6 0 0 0 6.2 9.2A4 4 0 0 0 6 17h11.5z"/>',
    server: '<rect x="3" y="3" width="18" height="7" rx="2"/><rect x="3" y="14" width="18" height="7" rx="2"/><line x1="7" y1="6.5" x2="7.01" y2="6.5"/><line x1="7" y1="17.5" x2="7.01" y2="17.5"/>',
    clock: '<circle cx="12" cy="12" r="9"/><polyline points="12 7 12 12 15.5 14"/>',
    activity: '<polyline points="22 12 18 12 15 21 9 3 6 12 2 12"/>',
    check: '<polyline points="20 6 9 17 4 12"/>',
    x: '<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>',
    alert: '<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>',
    info: '<circle cx="12" cy="12" r="9"/><line x1="12" y1="11" x2="12" y2="16"/><line x1="12" y1="8" x2="12.01" y2="8"/>',
    save: '<path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z"/><polyline points="17 21 17 13 7 13 7 21"/><polyline points="7 3 7 8 15 8"/>',
    key: '<circle cx="7.5" cy="15.5" r="4.5"/><path d="m21 2-9.6 9.6"/><path d="m15.5 7.5 3 3L22 7l-3-3"/>',
    database: '<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14a9 3 0 0 0 18 0V5"/><path d="M3 12a9 3 0 0 0 18 0"/>',
    file: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>',
    terminal: '<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>',
    gauge: '<path d="M4.2 18a9 9 0 1 1 15.6 0"/><path d="M12 12l4.2-3.2"/><circle cx="12" cy="12" r="1.3"/>',
    list: '<line x1="8" y1="6" x2="21" y2="6"/><line x1="8" y1="12" x2="21" y2="12"/><line x1="8" y1="18" x2="21" y2="18"/><line x1="3" y1="6" x2="3.01" y2="6"/><line x1="3" y1="12" x2="3.01" y2="12"/><line x1="3" y1="18" x2="3.01" y2="18"/>',
    layers: '<polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/><polyline points="2 12 12 17 22 12"/>',
    filter: '<polygon points="22 3 2 3 10 12.5 10 19 14 21 14 12.5 22 3"/>',
    chevronDown: '<polyline points="6 9 12 15 18 9"/>',
    chevronLeft: '<polyline points="15 18 9 12 15 6"/>',
    chevronRight: '<polyline points="9 18 15 12 9 6"/>',
    more: '<circle cx="5" cy="12" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="19" cy="12" r="1.3"/>',
    link: '<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>',
    bell: '<path d="M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9"/><path d="M10.3 21a1.9 1.9 0 0 0 3.4 0"/>',
    sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>',
    moon: '<path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/>',
    external: '<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/>',
    route: '<circle cx="6" cy="19" r="3"/><circle cx="18" cy="5" r="3"/><path d="M9 19h6a4 4 0 0 0 0-8H9a4 4 0 0 1 0-8h6"/>'
  };

  CFT.icon = function (name, className) {
    const path = ICONS[name] || ICONS.info;
    return '<svg class="' + (className || '') + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + path + '</svg>';
  };

  /* ---------------- format ---------------- */
  function pad(n) { return String(n).padStart(2, '0'); }
  function toDate(value) {
    if (!value) return null;
    if (value instanceof Date) return value;
    const date = new Date(value);
    return isNaN(date.getTime()) ? null : date;
  }

  CFT.fmt = {
    time(value) {
      const date = toDate(value);
      if (!date) return '—';
      return date.getFullYear() + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate()) +
        ' ' + pad(date.getHours()) + ':' + pad(date.getMinutes()) + ':' + pad(date.getSeconds());
    },
    shortTime(value) {
      const date = toDate(value);
      if (!date) return '—';
      return pad(date.getMonth() + 1) + '-' + pad(date.getDate()) + ' ' + pad(date.getHours()) + ':' + pad(date.getMinutes());
    },
    date(value) {
      const date = toDate(value);
      if (!date) return '—';
      return date.getFullYear() + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate());
    },
    relative(value) {
      const date = toDate(value);
      if (!date) return '—';
      const diff = (date.getTime() - Date.now()) / 1000;
      const abs = Math.abs(diff);
      const suffix = diff >= 0 ? '后' : '前';
      if (abs < 45) return diff >= 0 ? '即将' : '刚刚';
      if (abs < 3600) return Math.round(abs / 60) + ' 分钟' + suffix;
      if (abs < 86400) return Math.round(abs / 3600) + ' 小时' + suffix;
      if (abs < 86400 * 7) return Math.round(abs / 86400) + ' 天' + suffix;
      return CFT.fmt.date(date);
    },
    duration(seconds) {
      const secs = Math.max(0, Number(seconds) || 0);
      if (!secs) return '—';
      if (secs < 60) return Math.round(secs) + ' 秒';
      if (secs < 3600) return Math.floor(secs / 60) + ' 分 ' + Math.round(secs % 60) + ' 秒';
      if (secs < 86400) return Math.floor(secs / 3600) + ' 小时 ' + Math.floor((secs % 3600) / 60) + ' 分';
      return Math.floor(secs / 86400) + ' 天 ' + Math.floor((secs % 86400) / 3600) + ' 小时';
    },
    ms(value) {
      if (value === null || value === undefined || isNaN(value)) return '—';
      return (Math.round(value * 10) / 10).toFixed(1) + ' ms';
    },
    msNumber(value) {
      if (value === null || value === undefined || isNaN(value)) return '—';
      return String(Math.round(value));
    },
    speed(value) {
      if (value === null || value === undefined || isNaN(value)) return '—';
      const mbps = Number(value);
      if (mbps >= 100) return mbps.toFixed(1) + ' Mbps';
      return mbps.toFixed(2) + ' Mbps';
    },
    pct(value, digits) {
      if (value === null || value === undefined || isNaN(value)) return '—';
      return (Number(value) * 100).toFixed(digits === undefined ? 2 : digits) + '%';
    },
    num(value, digits) {
      if (value === null || value === undefined || isNaN(value)) return '—';
      return Number(value).toLocaleString('zh-CN', { maximumFractionDigits: digits || 0 });
    },
    bytes(value) {
      if (!value) return '0 B';
      const units = ['B', 'KB', 'MB', 'GB', 'TB'];
      let n = Number(value);
      let i = 0;
      while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
      return n.toFixed(i === 0 ? 0 : 1) + ' ' + units[i];
    }
  };

  CFT.latencyClass = function (ms) {
    if (ms === null || ms === undefined) return '';
    if (ms <= 80) return 'latency-good';
    if (ms <= 180) return 'latency-mid';
    return 'latency-bad';
  };

  /* ---------------- feedback ---------------- */
  CFT.toast = function (message, type, timeout) {
    const root = document.getElementById('toast-root');
    if (!root) return;
    const tone = type || 'info';
    const icons = { success: 'check', error: 'alert', warn: 'alert', info: 'info' };
    const node = document.createElement('div');
    node.className = 'topcoat-toast topcoat-toast--' + tone;
    node.innerHTML = CFT.icon(icons[tone] || 'info') +
      '<div class="topcoat-toast__content">' + CFT.escape(message) + '</div>' +
      '<button class="topcoat-toast__close" type="button" aria-label="关闭">×</button>';
    root.appendChild(node);
    const remove = () => {
      node.style.opacity = '0';
      node.style.transform = 'translateX(10px)';
      node.style.transition = 'all .18s ease';
      setTimeout(() => node.remove(), 190);
    };
    node.querySelector('.topcoat-toast__close').onclick = remove;
    setTimeout(remove, timeout || (tone === 'error' ? 6000 : 4200));
  };

  CFT.modal = function (options) {
    const root = document.getElementById('modal-root');
    if (!root) return { el: document.createElement('div'), close() {} };
    const backdrop = document.createElement('div');
    backdrop.className = 'topcoat-modal-backdrop';
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      backdrop.remove();
      document.removeEventListener('keydown', onKey);
      if (options.onClose) options.onClose();
    };
    const onKey = (event) => {
      if (event.key === 'Escape' && options.closable !== false) close();
    };
    backdrop.innerHTML =
      '<div class="topcoat-modal ' + (options.wide ? 'topcoat-modal--wide' : '') + '" role="dialog" aria-modal="true">' +
        '<div class="topcoat-modal__header">' +
          '<div class="topcoat-modal__title">' + CFT.escape(options.title || '') + '</div>' +
          '<button class="topcoat-modal__close" type="button" aria-label="关闭">' +
            '<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>' +
          '</button>' +
        '</div>' +
        '<div class="topcoat-modal__body">' + (options.body || '') + '</div>' +
        (options.footer ? '<div class="topcoat-modal__footer">' + options.footer + '</div>' : '') +
      '</div>';
    root.appendChild(backdrop);
    const el = backdrop.querySelector('.topcoat-modal');
    backdrop.querySelector('.topcoat-modal__close').onclick = close;
    backdrop.addEventListener('mousedown', (event) => {
      if (event.target === backdrop && options.closable !== false) close();
    });
    document.addEventListener('keydown', onKey);
    return { el, close, backdrop };
  };

  CFT.confirm = function (options) {
    return new Promise((resolve) => {
      let settled = false;
      const finish = (value) => {
        if (settled) return;
        settled = true;
        resolve(value);
      };
      const modal = CFT.modal({
        title: options.title || '请确认',
        body: '<div style="padding:4px 0 8px;color:var(--text-2);font-size:13px;line-height:1.7;">' +
          (options.html || CFT.escape(options.message || '')) + '</div>',
        footer:
          '<button class="topcoat-button" data-act="cancel" type="button">' + (options.cancelText || '取消') + '</button>' +
          '<button class="topcoat-button ' + (options.danger ? 'topcoat-button--danger' : 'topcoat-button--cta') + '" data-act="ok" type="button">' +
          CFT.escape(options.confirmText || '确认') + '</button>',
        onClose: () => finish(false)
      });
      modal.el.querySelector('[data-act="cancel"]').onclick = () => { finish(false); modal.close(); };
      modal.el.querySelector('[data-act="ok"]').onclick = () => { finish(true); modal.close(); };
    });
  };

  CFT.setBusy = function (button, busy, label) {
    if (!button) return;
    if (busy) {
      // 显式 busy 由调用方负责结束，取消通用点击反馈的自动收尾，避免抢状态。
      delete button.dataset.autoBusy;
      if (!button.dataset.originalHtml) button.dataset.originalHtml = button.innerHTML;
      button.dataset.originalDisabled = button.disabled ? '1' : '';
      button.classList.add('topcoat-button--loading');
      button.disabled = true;
      if (label) {
        button.innerHTML = '<span>' + CFT.escape(label) + '</span>';
        button.classList.add('topcoat-button--loading');
      }
    } else {
      if (button.dataset.originalHtml) {
        button.innerHTML = button.dataset.originalHtml;
        delete button.dataset.originalHtml;
      }
      button.classList.remove('topcoat-button--loading');
      button.disabled = button.dataset.originalDisabled === '1';
      delete button.dataset.originalDisabled;
    }
  };

  CFT.copy = async function (text) {
    try {
      await navigator.clipboard.writeText(text);
    } catch (error) {
      const area = document.createElement('textarea');
      area.value = text;
      area.style.position = 'fixed';
      area.style.opacity = '0';
      document.body.appendChild(area);
      area.select();
      document.execCommand('copy');
      area.remove();
    }
    CFT.toast('已复制：' + text, 'success', 1800);
  };

  CFT.loading = function (text) {
    return '<div class="topcoat-loading-block"><span class="topcoat-spinner"></span><span>' +
      CFT.escape(text || '加载中…') + '</span></div>';
  };

  CFT.empty = function (title, hint, icon) {
    return '<div class="topcoat-empty">' + CFT.icon(icon || 'database') +
      '<div class="topcoat-empty__title">' + CFT.escape(title) + '</div>' +
      (hint ? '<div class="topcoat-empty__hint">' + CFT.escape(hint) + '</div>' : '') +
      '</div>';
  };

  CFT.downloadText = function (filename, content, mime) {
    const blob = new Blob(['\ufeff' + content], { type: mime || 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = filename;
    document.body.appendChild(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1500);
  };

  CFT.debounce = function (fn, delay) {
    let timer = null;
    return function (...args) {
      clearTimeout(timer);
      timer = setTimeout(() => fn.apply(this, args), delay || 250);
    };
  };

  CFT.sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  CFT.badge = function (text, tone) {
    return '<span class="topcoat-badge topcoat-badge--' + (tone || 'muted') + '">' + CFT.escape(text) + '</span>';
  };

  CFT.dnsStatusMeta = function (status) {
    switch (status) {
      case 'ok': return { label: '已生效', tone: 'success' };
      case 'partial': return { label: '记录不足', tone: 'warn' };
      case 'cname': return { label: 'CNAME 托管', tone: 'muted' };
      case 'empty': return { label: '待创建', tone: 'warn' };
      case 'no_zone': return { label: '未匹配 Zone', tone: 'warn' };
      case 'no_token': return { label: '未配置 Token', tone: 'muted' };
      case 'error': return { label: '同步异常', tone: 'danger' };
      default: return { label: '待更新', tone: 'muted' };
    }
  };

  CFT.tunnelMeta = function (status) {
    if (!status) return { label: '未知', tone: 'muted', dot: '' };
    if (status.running && status.healthy) return { label: '运行中', tone: 'success', dot: 'topcoat-status-dot--ok topcoat-status-dot--pulse' };
    if (status.running) return { label: '连接中', tone: 'warn', dot: 'topcoat-status-dot--warn' };
    if (status.desired_running) return { label: '重连中', tone: 'warn', dot: 'topcoat-status-dot--warn' };
    return { label: '已停止', tone: 'muted', dot: '' };
  };

  /* ---------------- 按钮点击反馈 / 网络活动 ---------------- */
  (function initButtonFeedback() {
    if (!window.fetch || window.__cftFetchInstrumented) return;
    window.__cftFetchInstrumented = true;
    let inflight = 0;
    const nativeFetch = window.fetch.bind(window);
    window.fetch = function () {
      const args = arguments;
      inflight += 1;
      document.dispatchEvent(new Event('cft:fetch-start'));
      let request;
      try {
        request = nativeFetch.apply(window, args);
      } catch (error) {
        inflight = Math.max(0, inflight - 1);
        if (inflight === 0) document.dispatchEvent(new Event('cft:fetch-idle'));
        throw error;
      }
      return request.finally(() => {
        inflight = Math.max(0, inflight - 1);
        if (inflight === 0) document.dispatchEvent(new Event('cft:fetch-idle'));
      });
    };

    document.addEventListener('click', function (event) {
      const button = event.target && event.target.closest ? event.target.closest('button') : null;
      if (!button || button.disabled || button.dataset.autoBusy === '1') return;
      if (button.matches('.topcoat-modal__close, .topcoat-toast__close, [data-no-auto-busy]')) return;
      // 显式 setBusy 的按钮会自己管理状态；这里只兜底没有加载反馈的按钮。
      if (button.dataset.originalHtml) return;

      const baseInflight = inflight;
      const startedAt = Date.now();
      let sawFetch = false;
      button.dataset.autoBusy = '1';
      button.classList.add('topcoat-button--loading');
      button.setAttribute('aria-busy', 'true');

      const finish = function () {
        if (button.dataset.autoBusy !== '1') return;
        delete button.dataset.autoBusy;
        button.classList.remove('topcoat-button--loading');
        button.removeAttribute('aria-busy');
      };

      const timer = setInterval(function () {
        if (inflight > baseInflight) sawFetch = true;
        if (sawFetch && inflight <= baseInflight) {
          clearInterval(timer);
          setTimeout(finish, 120);
          return;
        }
        if (!sawFetch && Date.now() - startedAt > 450) {
          clearInterval(timer);
          finish();
          return;
        }
        if (Date.now() - startedAt > 20000) {
          clearInterval(timer);
          finish();
        }
      }, 100);
    }, true);
  })();

  /* ---------------- theme ---------------- */
  const THEME_KEY = 'cft-theme';

  function applyTheme(theme) {
    document.documentElement.setAttribute('data-theme', theme);
    const button = document.getElementById('theme-toggle') || document.getElementById('login-theme-toggle');
    if (button) {
      button.innerHTML = CFT.icon(theme === 'dark' ? 'sun' : 'moon');
      button.title = theme === 'dark' ? '切换浅色主题' : '切换深色主题';
    }
  }

  CFT.initTheme = function () {
    let theme = 'dark';
    try {
      theme = localStorage.getItem(THEME_KEY) || 'dark';
    } catch (error) { /* ignore */ }
    applyTheme(theme === 'light' ? 'light' : 'dark');
  };

  CFT.setTheme = function (theme) {
    const next = theme === 'light' ? 'light' : 'dark';
    try { localStorage.setItem(THEME_KEY, next); } catch (error) { /* ignore */ }
    applyTheme(next);
    return next;
  };

  CFT.toggleTheme = function () {
    const current = document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
    const next = current === 'dark' ? 'light' : 'dark';
    try { localStorage.setItem(THEME_KEY, next); } catch (error) { /* ignore */ }
    applyTheme(next);
    return next;
  };

  CFT.initTheme();
})();
