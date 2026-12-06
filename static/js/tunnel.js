/* 隧道管理 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  function statusCard(status) {
    const meta = CFT.tunnelMeta(status);
    const tone = meta.tone === 'success' ? 'ok' : (meta.tone === 'warn' ? 'warn' : (meta.tone === 'error' ? 'error' : ''));
    const edges = (status.connected_edges && status.connected_edges.length) ? status.connected_edges : (status.edges || []);
    return '<div class="topcoat-card__body tunnel-status-card">' +
      '<div class="tunnel-status-main">' +
        '<div class="tunnel-indicator tunnel-indicator--' + tone + '">' + CFT.icon('cloud') + '</div>' +
        '<div style="flex:1;min-width:0;">' +
          '<div class="tunnel-state"><span class="topcoat-status-dot ' + meta.dot + '"></span>' + meta.label +
            '<span class="topcoat-badge ' + (status.token_set ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '" style="margin-left:4px;">' + (status.token_set ? 'Token 已配置' : 'Token 未配置') + '</span>' +
          '</div>' +
          '<div class="tunnel-state-sub">' + (status.running
            ? 'cloudflared 进程运行中 · ' + CFT.fmt.num(status.connections || 0) + ' 条已建立连接'
            : (status.desired_running ? '守护进程正在尝试重新拉起隧道' : '隧道未运行' + (status.token_set ? '，点击下方按钮启动' : '，请先配置隧道 Token'))) + '</div>' +
        '</div>' +
        '<div class="text-right"><div class="fs-11 muted">请求总数</div>' +
          '<div class="mono" style="font-size:17px;color:var(--text);">' + (status.requests_total !== null && status.requests_total !== undefined ? CFT.fmt.num(status.requests_total) : '—') + '</div>' +
          '<div class="fs-11 muted mt-4">重启 ' + CFT.fmt.num(status.restarts || 0) + ' 次</div></div>' +
      '</div>' +
      (status.last_error ? '<div class="warning-banner" style="border-color:rgba(255,95,109,.28);background:var(--red-soft);color:var(--red);">' + CFT.icon('alert') + '<span>' + CFT.escape(status.last_error) + '</span></div>' : '') +
      '<div class="tunnel-detail-grid">' +
        '<div><div class="tunnel-detail__label">传输协议</div><div class="tunnel-detail__value">' + CFT.escape((status.protocol || 'http2').toUpperCase()) + '</div></div>' +
        '<div><div class="tunnel-detail__label">活动连接</div><div class="tunnel-detail__value">' + CFT.fmt.num(status.connections || 0) + '</div></div>' +
        '<div><div class="tunnel-detail__label">已连接边缘</div><div class="tunnel-detail__value mono" style="font-size:11.5px;">' + (edges.length ? CFT.escape(edges.join(', ')) : '自动选择') + '</div></div>' +
        '<div><div class="tunnel-detail__label">进程 PID</div><div class="tunnel-detail__value mono">' + (status.pid || '—') + '</div></div>' +
        '<div><div class="tunnel-detail__label">运行时长</div><div class="tunnel-detail__value">' + (status.running ? CFT.fmt.duration(status.uptime_secs) : '—') + '</div></div>' +
        '<div><div class="tunnel-detail__label">cloudflared 版本</div><div class="tunnel-detail__value mono">' + CFT.escape(status.binary_version || '未安装') + '</div></div>' +
        '<div><div class="tunnel-detail__label">启动时间</div><div class="tunnel-detail__value">' + (status.started_at ? CFT.fmt.time(status.started_at) : '—') + '</div></div>' +
        '<div><div class="tunnel-detail__label">自动优化</div><div class="tunnel-detail__value">' + (status.auto_optimize ? '已开启' : '已关闭') + '</div></div>' +
        '<div><div class="tunnel-detail__label">配置状态</div><div class="tunnel-detail__value">' + (status.enabled ? '模块启用' : '模块停用') + '</div></div>' +
      '</div>' +
      '<div class="tunnel-controls">' +
        (status.running
          ? '<button class="topcoat-button topcoat-button--danger" data-act="stop" type="button">' + CFT.icon('stop') + '停止隧道</button>' +
            '<button class="topcoat-button" data-act="restart" type="button">' + CFT.icon('restart') + '重启</button>'
          : '<button class="topcoat-button topcoat-button--cta" data-act="start" type="button" ' + (!status.token_set || !status.enabled ? 'disabled' : '') + '>' + CFT.icon('play') + '启动隧道</button>') +
        '<button class="topcoat-button" data-act="optimize" type="button" ' + (!status.running ? 'disabled' : '') + '>' + CFT.icon('zap') + '节点优化</button>' +
        '<button class="topcoat-button" data-act="token" type="button">' + CFT.icon('key') + 'Token 配置</button>' +
        '<div class="flex-1"></div>' +
        '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-act="install" type="button">' + CFT.icon('download') + '安装 / 更新 cloudflared</button>' +
      '</div>' +
    '</div>';
  }

  function paramsCard(status) {
    return '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('server') + '运行参数</div>' +
      '<a href="#/settings" class="topcoat-button topcoat-button--ghost topcoat-button--sm">前往设置</a></div>' +
      '<div class="topcoat-card__body">' +
        '<div class="info-pairs">' +
          '<div><div class="info-pair__label">传输协议</div><div class="info-pair__value">' + CFT.escape((status.protocol || 'http2').toUpperCase()) + '</div></div>' +
          '<div><div class="info-pair__label">连接数</div><div class="info-pair__value">' + CFT.fmt.num(status.configured_connections || status.connections || 0) + '</div></div>' +
          '<div><div class="info-pair__label">边缘节点注入</div><div class="info-pair__value">' + (status.edges && status.edges.length ? CFT.fmt.num(status.edges.length) + ' 个' : '自动') + '</div></div>' +
          '<div><div class="info-pair__label">自动优化</div><div class="info-pair__value">' + (status.auto_optimize ? '开启' : '关闭') + '</div></div>' +
          '<div><div class="info-pair__label">二进制版本</div><div class="info-pair__value mono">' + CFT.escape(status.binary_version || '未安装') + '</div></div>' +
          '<div><div class="info-pair__label">Token</div><div class="info-pair__value">' + (status.token_set ? '已加密保存' : '未配置') + '</div></div>' +
        '</div>' +
        '<hr class="topcoat-divider">' +
        '<div class="topcoat-kv">' +
          '<dt>二进制路径</dt><dd class="mono" style="font-size:11px;">' + CFT.escape(status.binary_path || '尚未下载') + '</dd>' +
          '<dt>边缘地址</dt><dd class="mono" style="font-size:11px;">' + (status.edges && status.edges.length ? CFT.escape(status.edges.join(', ')) : '由 cloudflared 自动选择') + '</dd>' +
        '</div>' +
        '<div class="safety-note mt-16">' + CFT.icon('info') + '<span>隧道 Token 在服务端以 AES-256-GCM 加密保存，并通过 <span class="topcoat-code">TUNNEL_TOKEN</span> 环境变量传递给子进程，不会出现在命令行或日志中。</span></div>' +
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
      return CFT.empty('暂无操作记录', '启动、停止、重启与节点切换操作会记录在这里', 'clock');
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
      let state = { status: null, logs: [], ops: [] };

      container.innerHTML =
        '<div class="page" id="tunnel-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">隧道管理</h1><span class="topcoat-badge topcoat-badge--muted" id="tunnel-header-badge">—</span></div>' +
            '<div class="page-subtitle">管控内置 cloudflared 进程、边缘节点热切换与运行日志</div></div>' +
            '<div class="page-actions">' +
              '<button class="topcoat-button topcoat-button--sm" data-act="refresh" type="button">' + CFT.icon('refresh') + '刷新</button>' +
            '</div>' +
          '</div>' +
          '<div class="tunnel-hero">' +
            '<div class="topcoat-card" id="tunnel-status-card">' + CFT.loading('读取隧道状态…') + '</div>' +
            '<div class="topcoat-card" id="tunnel-params-card">' + CFT.loading('读取运行参数…') + '</div>' +
          '</div>' +
          '<div class="dash-grid">' +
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
        root.querySelector('#tunnel-status-card').innerHTML = statusCard(status);
        root.querySelector('#tunnel-params-card').innerHTML = paramsCard(status);
        const meta = CFT.tunnelMeta(status);
        const badge = root.querySelector('#tunnel-header-badge');
        badge.className = 'topcoat-badge topcoat-badge--' + (meta.tone === 'success' ? 'success' : (meta.tone === 'warn' ? 'warn' : 'muted'));
        badge.innerHTML = '<span class="dot"></span>' + meta.label;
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
        if (!force) {
          const confirmed = await CFT.confirm({
            title: '安装 / 更新 cloudflared',
            message: '将从 Cloudflare 官方地址下载当前平台的 cloudflared 二进制（已存在则直接使用）。是否继续？',
            confirmText: '开始'
          });
          if (!confirmed) return;
        } else {
          const confirmed = await CFT.confirm({
            title: '重新下载 cloudflared',
            message: '将强制重新下载并覆盖现有二进制文件，下载期间隧道不会被停止。是否继续？',
            confirmText: '重新下载',
            danger: true
          });
          if (!confirmed) return;
        }
        const result = await runAction(button, '下载中…', () => api.tunnel.install(force), 'cloudflared 已就绪');
        if (result && result.version) CFT.toast('当前版本：' + result.version, 'info');
      }

      function openTokenModal() {
        const status = state.status || {};
        const modal = CFT.modal({
          title: '隧道 Token 配置',
          body: '<form id="tunnel-token-form" class="settings-form">' +
            '<div class="topcoat-field"><label class="topcoat-label">Cloudflare Tunnel Token</label>' +
              '<input class="topcoat-text-input topcoat-text-input--mono" name="token" type="password" placeholder="粘贴隧道 Token（eyJ...）" autocomplete="off">' +
              '<div class="topcoat-hint">在 Cloudflare Zero Trust → Networks → Tunnels 创建隧道后获取。Token 会先加密保存，不会回显。</div></div>' +
            '<label class="topcoat-checkbox"><input type="checkbox" name="restart" ' + (status.running ? 'checked' : '') + '><span class="topcoat-checkbox__box"></span><span>保存后立即重启隧道使 Token 生效</span></label>' +
            '<div class="login-error" data-error style="min-height:16px;"></div>' +
          '</form>',
          footer: '<button class="topcoat-button" data-act="cancel" type="button">取消</button>' +
            '<button class="topcoat-button topcoat-button--cta" data-act="save" type="button">加密保存</button>'
        });
        const form = modal.el.querySelector('#tunnel-token-form');
        const save = modal.el.querySelector('[data-act="save"]');
        const errorBox = modal.el.querySelector('[data-error]');
        modal.el.querySelector('[data-act="cancel"]').onclick = modal.close;
        save.onclick = async () => {
          const token = form.elements.token.value.trim();
          if (!token) {
            errorBox.textContent = '请输入隧道 Token';
            errorBox.classList.add('visible');
            return;
          }
          CFT.setBusy(save, true, '保存中…');
          try {
            const result = await api.tunnel.saveToken(token, form.elements.restart.checked);
            modal.close();
            CFT.toast(result.message || 'Token 已保存', 'success');
            await refresh(true);
          } catch (error) {
            errorBox.textContent = error.message;
            errorBox.classList.add('visible');
            CFT.setBusy(save, false);
          }
        };
        setTimeout(() => form.elements.token.focus(), 60);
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
          installBinary(action, true);
        } else if (act === 'token') {
          openTokenModal();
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
