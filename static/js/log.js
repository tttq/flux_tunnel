/* 日志中心 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  const CATEGORIES = [
    { key: '', label: '全部' },
    { key: 'speedtest', label: '测速' },
    { key: 'dns', label: 'DNS' },
    { key: 'tunnel', label: '隧道' },
    { key: 'saas', label: 'SaaS' },
    { key: 'system', label: '系统' }
  ];

  const CATEGORY_LABEL = { speedtest: '测速', dns: 'DNS', tunnel: '隧道', saas: 'SaaS', system: '系统' };

  function levelTag(level) {
    const value = String(level || 'info').toLowerCase();
    return '<span class="log-level log-level--' + (['info', 'warn', 'error', 'debug'].indexOf(value) >= 0 ? value : 'info') + '">' + CFT.escape(value.toUpperCase()) + '</span>';
  }

  function triggerDownload(url) {
    const link = document.createElement('a');
    link.href = url;
    link.download = '';
    document.body.appendChild(link);
    link.click();
    link.remove();
  }

  window.Views.logs = {
    async render(container) {
      let disposed = false;
      let timer = null;
      const state = {
        category: '',
        level: '',
        keyword: '',
        start: '',
        end: '',
        page: 1,
        pageSize: 30,
        total: 0
      };

      container.innerHTML =
        '<div class="page" id="logs-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">日志中心</h1><span class="topcoat-badge topcoat-badge--muted" id="logs-total">—</span></div>' +
            '<div class="page-subtitle">测速、DNS、隧道、SaaS 与系统事件统一检索，内存保留最近 3000 条并同步写入文件</div></div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
              '<button class="topcoat-button topcoat-button--sm" data-act="export" type="button">' + CFT.icon('download') + '导出日志</button>' +
            '</div>' +
          '</div>' +
          '<div class="topcoat-card">' +
            '<div class="topcoat-tabs" id="log-tabs">' +
              CATEGORIES.map((cat) => '<button class="topcoat-tab ' + (cat.key === '' ? 'active' : '') + '" data-category="' + cat.key + '" type="button">' + cat.label + '</button>').join('') +
            '</div>' +
            '<div class="filter-bar">' +
              '<select class="topcoat-select" id="log-level" title="日志级别">' +
                '<option value="">全部级别</option><option value="info">INFO</option><option value="warn">WARN</option><option value="error">ERROR</option><option value="debug">DEBUG</option>' +
              '</select>' +
              '<div class="topcoat-search search-grow">' + CFT.icon('search') +
                '<input class="topcoat-text-input" id="log-keyword" type="search" placeholder="搜索日志内容…" autocomplete="off">' +
              '</div>' +
              '<input class="topcoat-text-input" id="log-start" type="date" title="开始日期" style="width:132px;height:31px;">' +
              '<span class="muted fs-11">至</span>' +
              '<input class="topcoat-text-input" id="log-end" type="date" title="结束日期" style="width:132px;height:31px;">' +
              '<label class="topcoat-checkbox" style="margin-left:2px;"><input type="checkbox" id="log-auto"><span class="topcoat-checkbox__box"></span><span class="fs-11">自动刷新</span></label>' +
              '<div class="flex-1"></div>' +
              '<button class="icon-btn" data-act="refresh" type="button" title="刷新">' + CFT.icon('refresh') + '</button>' +
            '</div>' +
            '<div id="log-table">' + CFT.loading('正在读取日志…') + '</div>' +
            '<div class="pager">' +
              '<span id="log-page-info">—</span>' +
              '<div class="pager__pages">' +
                '<select class="topcoat-select" id="log-page-size" style="width:90px;height:28px;font-size:11px;">' +
                  '<option value="20">20 条/页</option><option value="30" selected>30 条/页</option><option value="50">50 条/页</option><option value="100">100 条/页</option>' +
                '</select>' +
                '<button class="topcoat-button topcoat-button--sm" data-act="prev" type="button">上一页</button>' +
                '<span class="mono" id="log-page-num" style="padding:0 4px;">1 / 1</span>' +
                '<button class="topcoat-button topcoat-button--sm" data-act="next" type="button">下一页</button>' +
              '</div>' +
            '</div>' +
          '</div>' +
        '</div>';

      const root = container.querySelector('#logs-page');
      const tableSlot = root.querySelector('#log-table');
      const keywordInput = root.querySelector('#log-keyword');
      const levelSelect = root.querySelector('#log-level');
      const startInput = root.querySelector('#log-start');
      const endInput = root.querySelector('#log-end');
      const autoInput = root.querySelector('#log-auto');
      const pageSizeSelect = root.querySelector('#log-page-size');

      function params() {
        return {
          category: state.category,
          level: state.level,
          keyword: state.keyword,
          start: state.start ? state.start + ' 00:00:00' : '',
          end: state.end ? state.end + ' 23:59:59' : '',
          page: state.page,
          page_size: state.pageSize
        };
      }

      function renderTable(data) {
        const items = data.items || [];
        state.total = data.total || 0;
        root.querySelector('#logs-total').textContent = CFT.fmt.num(state.total) + ' 条记录';
        if (!items.length) {
          tableSlot.innerHTML = CFT.empty('没有符合条件的日志', '调整分类、级别、关键词或时间范围后重试', 'terminal');
        } else {
          const rows = items.map((log) =>
            '<tr>' +
              '<td class="muted nowrap" style="white-space:nowrap;font-family:var(--mono);font-size:10.5px;">' + CFT.fmt.time(log.time) + '</td>' +
              '<td>' + levelTag(log.level) + '</td>' +
              '<td>' + CFT.badge(CATEGORY_LABEL[log.category] || log.category, log.category === 'dns' ? 'info' : (log.category === 'tunnel' ? 'accent' : 'muted')) + '</td>' +
              '<td><div class="log-msg">' + CFT.escape(log.message) + '</div></td>' +
            '</tr>').join('');
          tableSlot.innerHTML = '<div class="topcoat-table-wrap"><table class="topcoat-table log-table">' +
            '<thead><tr><th style="width:142px;">时间</th><th style="width:66px;">级别</th><th style="width:78px;">分类</th><th>内容</th></tr></thead>' +
            '<tbody>' + rows + '</tbody></table></div>';
        }
        const pages = Math.max(1, Math.ceil(state.total / state.pageSize));
        if (state.page > pages) state.page = pages;
        root.querySelector('#log-page-info').textContent = '共 ' + CFT.fmt.num(state.total) + ' 条，每页 ' + state.pageSize + ' 条';
        root.querySelector('#log-page-num').textContent = state.page + ' / ' + pages;
        root.querySelector('[data-act="prev"]').disabled = state.page <= 1;
        root.querySelector('[data-act="next"]').disabled = state.page >= pages;
      }

      async function load(showLoading) {
        if (showLoading) tableSlot.innerHTML = CFT.loading('正在读取日志…');
        try {
          const data = await api.logs.list(params());
          if (!disposed) renderTable(data);
        } catch (error) {
          if (!disposed) tableSlot.innerHTML = CFT.empty('日志加载失败', error.message, 'alert');
        }
      }

      function switchCategory(category) {
        state.category = category;
        state.page = 1;
        CFT.$$('#log-tabs .topcoat-tab', root).forEach((tab) => {
          tab.classList.toggle('active', tab.dataset.category === category);
        });
        load(true);
      }

      root.querySelector('#log-tabs').addEventListener('click', (event) => {
        const tab = event.target.closest('.topcoat-tab');
        if (tab) switchCategory(tab.dataset.category);
      });

      keywordInput.addEventListener('input', CFT.debounce(() => {
        state.keyword = keywordInput.value.trim();
        state.page = 1;
        load(true);
      }, 300));

      levelSelect.addEventListener('change', () => {
        state.level = levelSelect.value;
        state.page = 1;
        load(true);
      });

      function onDateChange() {
        state.start = startInput.value;
        state.end = endInput.value;
        state.page = 1;
        load(true);
      }
      startInput.addEventListener('change', onDateChange);
      endInput.addEventListener('change', onDateChange);

      pageSizeSelect.addEventListener('change', () => {
        state.pageSize = Number(pageSizeSelect.value) || 30;
        state.page = 1;
        load(true);
      });

      autoInput.addEventListener('change', () => {
        if (autoInput.checked) {
          timer = setInterval(() => {
            if (!document.hidden && !disposed) load(false);
          }, 10000);
        } else {
          clearInterval(timer);
          timer = null;
        }
      });

      root.addEventListener('click', (event) => {
        const action = event.target.closest('[data-act]');
        if (!action) return;
        const act = action.dataset.act;
        if (act === 'refresh') {
          load(false);
        } else if (act === 'prev' && state.page > 1) {
          state.page -= 1;
          load(true);
        } else if (act === 'next') {
          state.page += 1;
          load(true);
        } else if (act === 'export') {
          triggerDownload(api.logs.exportUrl({
            category: state.category,
            level: state.level,
            keyword: state.keyword,
            start: state.start ? state.start + ' 00:00:00' : '',
            end: state.end ? state.end + ' 23:59:59' : ''
          }));
          CFT.toast('正在导出日志文件…', 'info');
        }
      });

      load(true);

      return function cleanup() {
        disposed = true;
        if (timer) clearInterval(timer);
      };
    }
  };
})();
