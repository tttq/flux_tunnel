/* 域名路由跳点测试 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  window.Views.speedtest = {
    async render(container, ctx) {
      let disposed = false;
      let loadToken = 0;
      const state = {
        domains: [],
        groups: [],
        selectedId: null,
        routeTrace: null,
        routeBusy: false,
        routeError: '',
        filter: '',
        group: ''
      };

      container.innerHTML =
        '<div class="page" id="speedtest-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">域名路由跳点测试</h1><span class="topcoat-badge topcoat-badge--muted" id="speedtest-count">—</span></div>' +
            '<div class="page-subtitle">从当前设备解析域名并逐跳追踪网络路径，查看每一跳的节点 IP、国家/城市与最小响应延迟；本页不执行边缘节点测速。</div></div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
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
            '<div id="result-area">' + CFT.loading('加载域名…') + '</div>' +
          '</div>' +
        '</div>';

      const root = container.querySelector('#speedtest-page');
      const listEl = root.querySelector('#domain-list');
      const resultEl = root.querySelector('#result-area');
      const searchInput = root.querySelector('#domain-search');
      const groupSelect = root.querySelector('#domain-group-filter');

      function selectedDomain() {
        return state.domains.find((item) => item.id === state.selectedId) || null;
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
            const route = domain.zone_name
              ? CFT.escape(domain.zone_name) + ' · ' + CFT.escape(domain.record_name || '@')
              : '未匹配 Zone';
            return '<div class="domain-item ' + (active ? 'active' : '') + '" data-id="' + CFT.escape(domain.id) + '" role="button" tabindex="0">' +
              '<span class="topcoat-status-dot ' + (domain.enabled ? 'topcoat-status-dot--ok' : '') + '"></span>' +
              '<div class="domain-item__main">' +
                '<div class="domain-item__name" title="' + CFT.escape(domain.domain) + '">' + CFT.escape(domain.domain) + '</div>' +
                '<div class="domain-item__meta"><span>' + CFT.escape(domain.group || '默认') + '</span><span class="dot-sep">·</span><span>' + route + '</span>' +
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
        const enabled = state.domains.filter((domain) => domain.enabled).length;
        root.querySelector('#speedtest-count').textContent = state.domains.length + ' 个域名';
        root.querySelector('#domain-footer-count').textContent = '共 ' + state.domains.length + ' 个 · 启用 ' + enabled + ' 个';
      }

      function renderGroupOptions() {
        const groups = state.groups.slice();
        if (state.group && groups.indexOf(state.group) < 0) groups.push(state.group);
        groupSelect.innerHTML = '<option value="">全部分组</option>' +
          groups.map((group) => '<option value="' + CFT.escape(group) + '"' + (group === state.group ? ' selected' : '') + '>' + CFT.escape(group) + '</option>').join('');
      }

      function routeCard(domain) {
        const trace = state.routeTrace && state.routeTrace.domain === domain.domain ? state.routeTrace : null;
        const hops = trace ? (trace.hops || []) : [];
        let body = '';
        if (state.routeBusy) {
          body = CFT.loading('正在逐跳追踪 ' + domain.domain + '，并查询每一跳的国家/城市…');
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
            const location = hop.ip ? (hop.location || '未知') : '—';
            const locationTitle = [hop.country, hop.region, hop.city].filter(Boolean).join(' · ');
            return '<tr class="' + (hop.ip ? '' : 'route-hop--empty') + '">' +
              '<td><span class="rank-badge">' + hop.ttl + '</span></td>' +
              '<td class="mono cell-strong">' + (hop.ip ? CFT.escape(hop.ip) : '<span class="muted">* * * 无响应</span>') + '</td>' +
              '<td>' + (hop.ip
                ? '<span class="topcoat-badge topcoat-badge--info"' + (locationTitle ? ' title="' + CFT.escape(locationTitle) + '"' : '') + '>' + CFT.escape(location) + '</span>'
                : '<span class="muted">—</span>') + '</td>' +
              '<td class="' + (hop.latency_ms !== null && hop.latency_ms !== undefined ? CFT.latencyClass(hop.latency_ms) : 'muted') + ' cell-strong">' + (hop.latency_ms !== null && hop.latency_ms !== undefined ? CFT.fmt.ms(hop.latency_ms) : '—') + '</td>' +
              '<td class="route-hop__raw">' + CFT.escape(hop.raw || '') + '</td>' +
            '</tr>';
          }).join('');
          body = summary +
            (trace.ok && hops.length
              ? '<div class="topcoat-table-wrap" style="margin-top:10px;"><table class="topcoat-table route-table"><thead><tr><th style="width:58px;">跳</th><th>节点 IP</th><th style="width:150px;">途径地区</th><th style="width:100px;">响应延迟</th><th>原始响应</th></tr></thead><tbody>' + rows + '</tbody></table></div>'
              : '<div class="warning-banner">' + CFT.icon('alert') + '<span>' + CFT.escape(trace.message || '没有获取到有效跳点') + '</span></div>') +
            '<div class="fs-11 muted mt-8">' + CFT.escape(trace.message || '') + '</div>';
        }
        return '<div class="topcoat-card route-card">' +
          '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('route') + '路由跳点 <span class="count">从本机到 ' + CFT.escape(domain.domain) + '</span></div>' +
            '<button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="route-trace" type="button"' + (state.routeBusy ? ' disabled' : '') + '>' + CFT.icon('play') + (trace ? '重新追踪' : '开始跳点测试') + '</button></div>' +
          '<div class="topcoat-card__body">' + body + '</div></div>';
      }

      function renderResult() {
        const domain = selectedDomain();
        if (!domain) {
          resultEl.innerHTML = '<div class="topcoat-card"><div class="topcoat-card__body">' +
            CFT.empty('请选择域名', state.domains.length ? '从左侧列表选择一个域名查看路由跳点' : '先添加一个需要追踪的域名，再执行跳点测试', 'globe') +
            (!state.domains.length ? '<div class="text-center mt-8"><button class="topcoat-button topcoat-button--cta topcoat-button--sm" data-act="add" type="button">' + CFT.icon('plus') + '添加域名</button></div>' : '') +
            '</div></div>';
          return;
        }
        resultEl.innerHTML = routeCard(domain);
        const footer = root.querySelector('#domain-footer-status');
        if (footer) footer.textContent = state.routeBusy ? '追踪中' : '空闲';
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
        if (!keepSelection || !state.domains.some((domain) => domain.id === state.selectedId)) {
          const firstEnabled = state.domains.find((domain) => domain.enabled) || state.domains[0];
          state.selectedId = firstEnabled ? firstEnabled.id : null;
        }
        renderGroupOptions();
        renderDomainList();
        renderResult();
        if (!state.selectedId) return;
        const selected = selectedDomain();
        if (selected && (!state.routeTrace || state.routeTrace.domain !== selected.domain)) {
          traceRoute(selected.id, true);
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
        state.routeTrace = null;
        state.routeError = '';
        renderDomainList();
        resultEl.innerHTML = CFT.loading('加载路由跳点…');
        renderResult();
        await traceRoute(id, true);
      }

      function openAddModal() {
        const groups = state.groups.map((group) => '<option value="' + CFT.escape(group) + '">' + CFT.escape(group) + '</option>').join('');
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
        } else if (act === 'route-trace') await traceRoute(state.selectedId, false);
      });

      listEl.addEventListener('change', async (event) => {
        const input = event.target.closest('input[data-toggle]');
        if (!input) return;
        const id = input.dataset.toggle;
        input.disabled = true;
        try {
          const result = await api.speedtest.toggleDomain(id, input.checked);
          const domain = state.domains.find((item) => item.id === id);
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

      await reloadAll(false);

      return function cleanup() {
        disposed = true;
      };
    }
  };
})();
