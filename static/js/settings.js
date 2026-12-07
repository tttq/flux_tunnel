/* 系统设置 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  window.Views = window.Views || {};

  function clone(value) {
    return JSON.parse(JSON.stringify(value === undefined ? null : value));
  }

  function field(label, control, hint, span) {
    return '<div class="topcoat-field ' + (span ? 'form-span-2' : '') + '">' +
      '<label class="topcoat-label">' + CFT.escape(label) + '</label>' + control +
      (hint ? '<div class="topcoat-hint">' + hint + '</div>' : '') + '</div>';
  }

  function input(name, value, options) {
    const opts = options || {};
    return '<input class="topcoat-text-input ' + (opts.mono ? 'topcoat-text-input--mono' : '') + '" name="' + CFT.escape(name) + '" type="' + (opts.type || 'text') + '"' +
      ' value="' + CFT.escape(value === null || value === undefined ? '' : value) + '"' +
      (opts.placeholder ? ' placeholder="' + CFT.escape(opts.placeholder) + '"' : '') +
      (opts.min !== undefined ? ' min="' + opts.min + '"' : '') +
      (opts.max !== undefined ? ' max="' + opts.max + '"' : '') +
      (opts.step !== undefined ? ' step="' + opts.step + '"' : '') +
      (opts.readonly ? ' readonly' : '') +
      (opts.disabled ? ' disabled' : '') + '>';
  }

  function numberInput(name, value, options) {
    return input(name, value, Object.assign({ type: 'number', step: '1' }, options || {}));
  }

  function select(name, value, options) {
    return '<select class="topcoat-select" name="' + CFT.escape(name) + '">' + options.map((option) => {
      const optionValue = typeof option === 'string' ? option : option.value;
      const label = typeof option === 'string' ? option : option.label;
      return '<option value="' + CFT.escape(optionValue) + '"' + (String(value) === String(optionValue) ? ' selected' : '') + '>' + CFT.escape(label) + '</option>';
    }).join('') + '</select>';
  }

  function textarea(name, value, rows, placeholder, span) {
    return '<textarea class="topcoat-textarea ' + (span ? 'form-span-2 form-span-3' : '') + '" name="' + CFT.escape(name) + '" rows="' + (rows || 4) + '"' +
      (placeholder ? ' placeholder="' + CFT.escape(placeholder) + '"' : '') + '>' + CFT.escape(value || '') + '</textarea>';
  }

  function switchRow(name, label, checked, hint) {
    return '<div class="topcoat-field"><span class="topcoat-label">' + CFT.escape(label) + '</span>' +
      '<label class="topcoat-switch"><input type="checkbox" name="' + CFT.escape(name) + '"' + (checked ? ' checked' : '') + '>' +
        '<span class="topcoat-switch__track"><span class="topcoat-switch__thumb"></span></span></label>' +
      (hint ? '<div class="topcoat-hint">' + hint + '</div>' : '') + '</div>';
  }

  function listText(value) {
    return Array.isArray(value) ? value.join('\n') : '';
  }

  function parseLines(value) {
    return String(value || '').split(/[\n,]+/).map((s) => s.trim()).filter(Boolean);
  }

  function parseNumbers(value) {
    return String(value || '').split(/[\s,]+/).map((s) => Number(s.trim())).filter((n) => !isNaN(n) && n > 0);
  }

  function parseArgLines(value) {
    return String(value || '').split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  }

  function channelRow(channel) {
    const item = channel || { id: '', name: '', kind: 'webhook', url: '', enabled: true };
    return '<div class="channel-row" data-channel data-id="' + CFT.escape(item.id || '') + '">' +
      '<input class="topcoat-text-input" data-field="name" placeholder="通道名称" value="' + CFT.escape(item.name || '') + '">' +
      '<select class="topcoat-select" data-field="kind">' +
        ['webhook', 'wecom', 'dingtalk', 'email'].map((kind) =>
          '<option value="' + kind + '"' + (item.kind === kind ? ' selected' : '') + '>' + ({ webhook: 'Webhook', wecom: '企业微信', dingtalk: '钉钉', email: '邮件' })[kind] + '</option>'
        ).join('') +
      '</select>' +
      '<input class="topcoat-text-input topcoat-text-input--mono" data-field="url" placeholder="Webhook URL 或邮箱地址" value="' + CFT.escape(item.url || '') + '">' +
      '<div class="row gap-6">' +
        '<label class="topcoat-checkbox" title="启用该通道"><input type="checkbox" data-field="enabled"' + (item.enabled ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span></label>' +
        '<button class="icon-btn" data-del-channel type="button" title="删除通道" style="width:26px;height:26px;">' + CFT.icon('trash') + '</button>' +
      '</div>' +
    '</div>';
  }

  window.Views.settings = {
    async render(container) {
      let disposed = false;
      let state = { config: null, paths: null, runtime: null };

      container.innerHTML =
        '<div class="page" id="settings-page">' +
          '<div class="page-header">' +
            '<div><div class="page-title-row"><h1 class="page-title">系统设置</h1><span class="topcoat-badge topcoat-badge--muted" id="settings-version">—</span></div>' +
            '<div class="page-subtitle">账号安全、调度策略、测速 / DNS / 隧道参数与配置备份</div></div>' +
            '<div class="page-actions"><button class="topcoat-button topcoat-button--sm" data-act="reload" type="button">' + CFT.icon('refresh') + '重新读取配置</button></div>' +
          '</div>' +
          '<div id="settings-body">' + CFT.loading('读取系统配置…') + '</div>' +
        '</div>';

      const root = container.querySelector('#settings-page');
      const body = root.querySelector('#settings-body');

      function runtimeDetail(runtime) {
        const rows = [
          ['运行状态', runtime.running_in_background ? '后台进程' : (runtime.service_managed ? '系统服务' : '前台进程')],
          ['开机自启', runtime.service_managed ? '由系统服务托管' : (runtime.autostart_installed ? '已安装' : '未安装')],
          ['进程 PID', runtime.pid ? String(runtime.pid) : '—'],
          ['自启位置', runtime.autostart_location || '—'],
          ['数据目录', runtime.data_dir || '—']
        ];
        return '<div class="runtime-status">' + rows.map(([label, value]) =>
          '<div class="runtime-status__item"><span>' + CFT.escape(label) + '</span><b class="mono">' + CFT.escape(value) + '</b></div>'
        ).join('') + '</div>';
      }

      function renderBody(config) {
        const server = config.server || {};
        const auth = config.auth || {};
        const speedtest = config.speedtest || {};
        const dns = config.dns || {};
        const tunnel = config.tunnel || {};
        const scheduler = config.scheduler || {};
        const alerts = config.alerts || {};
        const ui = config.ui || {};
        const runtimeCfg = config.runtime || {};
        const runtimeState = state.runtime || {};
        const schedule = config.schedule || {};
        const events = alerts.events || [];

        body.innerHTML =
          '<div class="settings-grid">' +
            /* 账号安全 */
            '<div class="topcoat-card">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('shield') + '账号安全</div>' +
                '<span class="topcoat-badge">' + CFT.escape(auth.username || 'admin') + '</span></div>' +
              '<form id="form-password">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid">' +
                    field('当前密码', input('old_password', '', { type: 'password', placeholder: '当前登录密码' })) +
                    field('新密码', input('new_password', '', { type: 'password', placeholder: '至少 8 位，含字母与数字' })) +
                    field('确认新密码', input('confirm_password', '', { type: 'password', placeholder: '再次输入新密码' }), '', true) +
                  '</div>' +
                  '<div class="topcoat-hint">修改密码后，除当前会话外的其他登录会话会立即失效。会话有效期 ' + CFT.fmt.num(auth.session_timeout_minutes || 0) + ' 分钟，记住登录 ' + CFT.fmt.num(auth.remember_days || 0) + ' 天。</div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">密码使用 bcrypt 哈希存储</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">修改密码</button></div>' +
              '</form>' +
            '</div>' +
            /* 界面 */
            '<div class="topcoat-card">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('sun') + '界面与外观</div></div>' +
              '<form id="form-ui">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid">' +
                    field('主题', select('theme', ui.theme || 'dark', [{ value: 'dark', label: '深色（默认）' }, { value: 'light', label: '浅色' }]), '切换后立即生效，并保存为默认主题') +
                    field('当前版本', '<input class="topcoat-text-input" value="v' + CFT.escape(config.version || '1.3.2') + '" readonly>') +
                  '</div>' +
                  '<div class="safety-note">' + CFT.icon('info') + '<span>控制台为 Topcoat 风格轻量页面，全部静态资源本地托管，不依赖外部 CDN 与字体，可在内网离线使用。</span></div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">主题同时保存在浏览器本地</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存偏好</button></div>' +
              '</form>' +
            '</div>' +
            /* 后台运行 */
            '<div class="topcoat-card settings-span">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('zap') + '后台运行与开机自启</div>' +
                '<span class="topcoat-badge ' + ((runtimeState.running_in_background || runtimeState.service_managed) ? 'topcoat-badge--success' : 'topcoat-badge--muted') + '">' +
                  CFT.escape(runtimeState.service_managed ? '由系统服务托管' : (runtimeState.running_in_background ? '后台进程运行中' : '前台进程')) + '</span></div>' +
              '<form id="form-runtime">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid form-grid--3">' +
                    switchRow('runtime_background', '后台运行', runtimeCfg.background !== false, '开启后交互式启动会派生独立进程；关闭终端或桌面窗口不会停止服务') +
                    switchRow('runtime_autostart', '开机自启', !!runtimeCfg.autostart, '登录系统后自动拉起后台服务；需要先启用后台运行') +
                    switchRow('runtime_open_browser', '启动后打开浏览器', runtimeCfg.open_browser !== false, '仅在交互式启动并派生后台进程时生效') +
                  '</div>' +
                  '<div id="runtime-detail">' + runtimeDetail(runtimeState) + '</div>' +
                  '<div class="safety-note">' + CFT.icon('info') + '<span>后台运行开关对下一次启动生效；当前进程不会被强制结束。Docker / systemd / fnOS 包由外部服务管理器托管，开机自启请在对应管理器中配置。</span></div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">Windows 写入 HKCU Run，Linux 使用 systemd user unit / XDG autostart，macOS 使用 LaunchAgent</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存运行设置</button></div>' +
              '</form>' +
            '</div>' +
            /* 访问控制 */
            '<div class="topcoat-card settings-span">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('globe') + '访问控制</div>' +
                '<span class="topcoat-badge topcoat-badge--muted">修改监听地址需重启服务</span></div>' +
              '<form id="form-server">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid">' +
                    field('监听地址', input('listen_display', server.listen || '0.0.0.0', { readonly: true, mono: true }), '由环境变量 CFT_LISTEN / CFT_PORT 或配置文件控制') +
                    field('监听端口', input('port_display', server.port || 8710, { readonly: true, mono: true }), '修改后需重启进程才能生效') +
                    field('对外访问地址', input('public_url', server.public_url || '', { placeholder: 'https://panel.example.com' }), '用于展示与告警中的控制台链接，可留空', true) +
                    field('IP 白名单（每行一个 CIDR）', textarea('whitelist', listText(server.whitelist), 4, '例如：\n192.168.1.0/24\n10.0.0.0/8'), '留空时仅允许回环与局域网地址访问；支持 IPv4 / IPv6 CIDR', true) +
                    field('可信反向代理网段', textarea('trust_proxy', listText(server.trust_proxy), 3, '例如：127.0.0.1/32'), '命中该网段时，从 X-Forwarded-For 提取真实客户端 IP；请仅填写你控制的反代地址', true) +
                  '</div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">访问控制在后端中间件强制执行</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存访问控制</button></div>' +
              '</form>' +
            '</div>' +
            /* 调度 */
            '<div class="topcoat-card settings-span">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('clock') + '调度策略</div>' +
                '<span class="topcoat-badge ' + (scheduler.enabled ? 'topcoat-badge--success' : 'topcoat-badge--muted') + '">' + (scheduler.enabled ? '调度运行中' : '调度已停止') + '</span></div>' +
              '<form id="form-scheduler">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid form-grid--3">' +
                    switchRow('scheduler_enabled', '启用定时调度', scheduler.enabled !== false) +
                    switchRow('guardian_enabled', '隧道健康守护', scheduler.guardian_enabled !== false, '每分钟检查节点与隧道连接，异常时自动轮换 / 重启') +
                    field('健康检查间隔（秒）', numberInput('health_interval_secs', scheduler.health_interval_secs || 60, { min: 10, max: 3600 })) +
                    field('测速 Cron', input('speedtest_cron', speedtest.cron || '', { mono: true, placeholder: '0 30 */6 * * *' }), '标准 6 段 Cron（秒 分 时 日 月 周），也兼容 5 段', true) +
                    field('DNS 更新 Cron', input('dns_cron', dns.cron || '', { mono: true, placeholder: '0 40 */6 * * *' }), '建议晚于测速任务 10 分钟执行', true) +
                    field('紧急测速退避（分钟）', input('emergency_backoff', listText(scheduler.emergency_backoff).replace(/\n/g, ', '), { mono: true }), '全部节点失效后按该序列指数退避触发紧急测速', true) +
                    switchRow('speedtest_enabled', '启用测速模块', speedtest.enabled !== false) +
                    switchRow('dns_enabled', '启用 DNS 模块', dns.enabled !== false) +
                    field('下次测速', input('next_speedtest', schedule.speedtest_next ? CFT.fmt.time(schedule.speedtest_next) : '—', { readonly: true }), '', true) +
                  '</div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">Cron 修改后自动热加载，无需重启</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存调度策略</button></div>' +
              '</form>' +
            '</div>' +
            /* 测速 */
            '<div class="topcoat-card">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('gauge') + '测速参数</div></div>' +
              '<form id="form-speedtest">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid">' +
                    field('并发线程数', numberInput('threads', speedtest.threads || 16, { min: 1, max: 64 }), '同时探测的 IP 数量') +
                    field('每个 IP 探测次数', numberInput('ping_count', speedtest.ping_count || 4, { min: 1, max: 10 })) +
                    field('探测超时（毫秒）', numberInput('timeout_ms', speedtest.timeout_ms || 2000, { min: 200, max: 10000, step: 100 })) +
                    field('探测端口', numberInput('probe_port', speedtest.probe_port || 443, { min: 1, max: 65535 })) +
                    field('Top N 节点', numberInput('top_n', speedtest.top_n || 5, { min: 1, max: 20 }), '结果展示与下载候选节点的数量上限') +
                    field('下载测速时长（秒）', numberInput('download_duration_secs', speedtest.download_duration_secs || 4, { min: 1, max: 30 })) +
                    field('下载测速 URL', input('download_url', speedtest.download_url || '', { mono: true }), 'Cloudflare 测速接口，可按网络情况替换', true) +
                    field('地区过滤（三字码，逗号分隔）', input('region_filter', (speedtest.region_filter || []).join(', '), { placeholder: 'HKG, NRT, SIN', mono: true }), '留空表示不过滤；地区来自目标域名 /cdn-cgi/trace', true) +
                    '<div class="topcoat-field"><span class="topcoat-label">开关</span><div class="checkline">' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="download_enabled"' + (speedtest.download_enabled !== false ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>下载测速</span></label>' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="cf_ip_filter"' + (speedtest.cf_ip_filter !== false ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>仅 CF IPv4 段</span></label>' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="meta_enabled"' + (speedtest.meta_enabled !== false ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>节点地区信息</span></label>' +
                    '</div></div>' +
                  '</div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">参数在下次测速时生效</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存测速参数</button></div>' +
              '</form>' +
            '</div>' +
            /* DNS */
            '<div class="topcoat-card">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('database') + 'DNS 参数</div></div>' +
              '<form id="form-dns">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid">' +
                    field('每域名 A 记录数', numberInput('record_count', dns.record_count || 2, { min: 1, max: 10 })) +
                    field('TTL（秒）', numberInput('ttl', dns.ttl || 300, { min: 60, max: 86400 })) +
                    field('变更阈值', numberInput('change_threshold', dns.change_threshold || 3, { min: 1, max: 10 }), '单次变更 IP 数超过阈值时触发二次连通性校验') +
                    field('失败重试次数', numberInput('retry_times', dns.retry_times || 3, { min: 1, max: 5 })) +
                    '<div class="topcoat-field form-span-2"><span class="topcoat-label">开关</span><div class="checkline">' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="auto_update"' + (dns.auto_update !== false ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>启用自动 DNS 更新（按 DNS Cron）</span></label>' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="proxied" checked disabled><span class="topcoat-checkbox__box"></span><span>强制代理（橙云）</span></label>' +
                    '</div><div class="topcoat-hint">安全策略固定开启代理，避免源站暴露并确保隧道入口生效。</div></div>' +
                  '</div>' +
                  '<div class="safety-note">' + CFT.icon('shield') + '<span>更新失败会自动回滚旧记录；连续失败会触发告警。变更记录保留最近 200 条，可在「DNS 更新」页回滚。</span></div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">Token 与 Zone 在「DNS 更新」页维护</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存 DNS 参数</button></div>' +
              '</form>' +
            '</div>' +
            /* 隧道 */
            '<div class="topcoat-card settings-span">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('cloud') + '隧道参数</div>' +
                '<span class="topcoat-badge ' + (tunnel.token_set ? 'topcoat-badge--success' : 'topcoat-badge--warn') + '">' + (tunnel.token_set ? 'Token 已配置' : 'Token 未配置') + '</span></div>' +
              '<form id="form-tunnel">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid form-grid--3">' +
                    field('传输协议', select('protocol', tunnel.protocol === 'http3' ? 'quic' : (tunnel.protocol || 'http2'), ['auto', 'http2', 'quic']), '修改后需重启隧道；UDP 不通时请选 http2/auto') +
                    '<div class="topcoat-field form-span-2"><div class="safety-note">' + CFT.icon('info') + '<span>当前 cloudflared 已不再支持自定义 <span class="topcoat-code">--edge</span> / <span class="topcoat-code">--connections</span>；边缘节点与连接数由 cloudflared 自动管理。测速结果按<strong>平均延迟升序</strong>排序，延迟最低的节点优先写入 DNS 解析。</span></div></div>' +
                    field('Metrics 端口', numberInput('metrics_port', tunnel.metrics_port || 47222, { min: 0, max: 65535 }), '0 表示关闭；用于统计请求数') +
                    field('日志级别', select('loglevel', tunnel.loglevel || 'info', ['debug', 'info', 'warn', 'error'])) +
                    field('切换超时（秒）', numberInput('switch_timeout_secs', tunnel.switch_timeout_secs || 20, { min: 5, max: 120 })) +
                    field('健康检查超时（毫秒）', numberInput('health_timeout_ms', tunnel.health_timeout_ms || 3000, { min: 500, max: 30000, step: 100 })) +
                    field('二进制版本', input('binary_version', tunnel.binary_version || 'latest', { mono: true, placeholder: 'latest' }), 'latest 或具体版本号') +
                    field('隧道巡检 Cron', input('tunnel_cron', tunnel.cron || '0 50 */6 * * *', { mono: true }), '标准 6 段（秒 分 时 日 月 周）；用于记录测速优选结果，不会为切换边缘重启隧道') +
                    field('自定义参数（每行一个）', textarea('custom_args', listText(tunnel.custom_args), 3, '例如：\n--retries=5'), '追加到 cloudflared 命令行；包含 token 的参数会被忽略', true) +
                    '<div class="topcoat-field"><span class="topcoat-label">自动化</span><div class="checkline" style="flex-direction:column;align-items:flex-start;gap:8px;">' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="auto_start"' + (tunnel.auto_start ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>启动时自动拉起隧道</span></label>' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="auto_optimize"' + (tunnel.auto_optimize ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>测速后记录优选结果（不重启隧道）</span></label>' +
                      '<label class="topcoat-checkbox"><input type="checkbox" name="auto_update"' + (tunnel.auto_update !== false ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>自动更新 cloudflared</span></label>' +
                    '</div></div>' +
                    field('模块开关', '<label class="topcoat-switch"><input type="checkbox" name="tunnel_enabled"' + (tunnel.enabled !== false ? ' checked' : '') + '><span class="topcoat-switch__track"><span class="topcoat-switch__thumb"></span></span></label>', '关闭后停止守护与自动启动') +
                  '</div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">修改隧道参数后需重启隧道生效；Tunnel Token 与账号 API Token 在「内网穿透」页配置</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存隧道参数</button></div>' +
              '</form>' +
            '</div>' +
            /* 告警 */
            '<div class="topcoat-card settings-span">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('bell') + '告警通知</div>' +
                '<span class="topcoat-badge ' + (alerts.enabled ? 'topcoat-badge--success' : 'topcoat-badge--muted') + '">' + (alerts.enabled ? '已启用' : '未启用') + '</span></div>' +
              '<form id="form-alerts">' +
                '<div class="topcoat-card__body settings-form">' +
                  '<div class="form-grid form-grid--3">' +
                    switchRow('alerts_enabled', '启用告警', !!alerts.enabled) +
                    field('静默期（分钟）', numberInput('silence_minutes', alerts.silence_minutes || 10, { min: 1, max: 1440 }), '同一事件在静默期内不重复推送') +
                    field('通道数量', '<span class="muted fs-12">' + CFT.fmt.num((alerts.channels || []).length) + ' 个已配置</span>') +
                  '</div>' +
                  '<div class="topcoat-field"><span class="topcoat-label">触发事件</span><div class="checkline">' +
                    [['node_switch', '节点切换'], ['tunnel_down', '隧道断开'], ['update_failed', '更新失败'], ['speedtest_error', '测速异常'], ['saas_provision_failed', 'SaaS 配置失败'], ['saas_verify_failed', 'SaaS 验证失败'], ['saas_refresh_failed', 'SaaS 刷新失败'], ['saas_rollback_failed', 'SaaS 回滚失败'], ['saas_rolled_back', 'SaaS 已回滚'], ['saas_recovered', 'SaaS 已恢复']].map(([value, label]) =>
                      '<label class="topcoat-checkbox"><input type="checkbox" name="alert-event" value="' + value + '"' + (events.indexOf(value) >= 0 ? ' checked' : '') + '><span class="topcoat-checkbox__box"></span><span>' + label + '</span></label>'
                    ).join('') +
                  '</div></div>' +
                  '<div class="topcoat-field"><div class="row between" style="margin-bottom:6px;"><span class="topcoat-label" style="margin:0;">通知通道</span>' +
                    '<button class="topcoat-button topcoat-button--ghost topcoat-button--sm" data-add-channel type="button">' + CFT.icon('plus') + '添加通道</button></div>' +
                    '<div class="col gap-8" id="alert-channels">' + ((alerts.channels || []).length ? alerts.channels.map(channelRow).join('') : '') + '</div>' +
                    '<div class="topcoat-hint">Webhook / 企业微信 / 钉钉通过 POST 推送；邮件通道暂仅记录配置，实际发送以服务端日志为准。</div>' +
                  '</div>' +
                '</div>' +
                '<div class="topcoat-card__footer form-actions"><span class="muted fs-11">告警消息包含域名、IP、错误原因与控制台链接</span>' +
                  '<button class="topcoat-button topcoat-button--cta" type="submit">保存告警设置</button></div>' +
              '</form>' +
            '</div>' +
            /* 配置管理 */
            '<div class="topcoat-card settings-span danger-zone">' +
              '<div class="topcoat-card__header"><div class="topcoat-card__title">' + CFT.icon('database') + '配置管理</div>' +
                '<span class="topcoat-badge topcoat-badge--muted">敏感字段 AES-256-GCM 加密</span></div>' +
              '<div class="topcoat-card__body settings-form">' +
                '<div class="form-grid">' +
                  '<div class="topcoat-field"><span class="topcoat-label">导出配置</span>' +
                    '<div class="row gap-8 wrap"><button class="topcoat-button topcoat-button--sm" data-act="backup-redacted" type="button">' + CFT.icon('download') + '脱敏备份</button>' +
                    '<button class="topcoat-button topcoat-button--sm" data-act="backup-full" type="button">' + CFT.icon('download') + '完整备份</button></div>' +
                    '<div class="topcoat-hint">脱敏备份不包含 Token 与密码哈希，可安全存档；完整备份包含加密密文，请妥善保管。</div></div>' +
                  '<div class="topcoat-field"><span class="topcoat-label">恢复配置</span>' +
                    '<div class="row gap-8"><input class="file-input-hidden" id="config-file" type="file" accept="application/json,.json">' +
                    '<button class="topcoat-button topcoat-button--sm" data-act="restore" type="button">' + CFT.icon('upload') + '选择备份文件</button>' +
                    '<span class="muted fs-11" id="config-file-name">未选择文件</span></div>' +
                    '<div class="topcoat-hint">恢复会覆盖当前全部配置并立即生效，建议先导出备份。</div></div>' +
                '</div>' +
                '<hr class="topcoat-divider">' +
                '<div class="topcoat-kv" id="config-paths">' +
                  '<dt>数据目录</dt><dd class="mono">' + CFT.escape(state.paths && state.paths.data_dir ? state.paths.data_dir : '读取中…') + '</dd>' +
                  '<dt>配置文件</dt><dd class="mono">' + CFT.escape(state.paths && state.paths.config_path ? state.paths.config_path : '读取中…') + '</dd>' +
                '</div>' +
                '<hr class="topcoat-divider">' +
                '<div class="row between wrap gap-12" style="padding:10px 12px;border:1px solid rgba(255,95,109,.26);border-radius:8px;background:var(--red-soft);">' +
                  '<div><div class="fw-500" style="color:var(--red);">恢复默认配置</div><div class="muted fs-11 mt-4">清空域名、Token、调度与告警配置，重新生成管理员密码并使所有会话失效。</div></div>' +
                  '<button class="topcoat-button topcoat-button--danger" data-act="reset" type="button">' + CFT.icon('alert') + '恢复默认配置</button>' +
                '</div>' +
              '</div>' +
            '</div>' +
          '</div>';

        root.querySelector('#settings-version').textContent = 'v' + (config.version || '1.3.2');
        bindThemePreview();
        const managed = !!(state.runtime && state.runtime.service_managed);
        const autostartInput = root.querySelector('input[name="runtime_autostart"]');
        if (autostartInput && managed) {
          autostartInput.disabled = true;
          autostartInput.checked = true;
        }
      }

      function bindThemePreview() {
        const themeSelect = root.querySelector('select[name="theme"]');
        if (!themeSelect) return;
        themeSelect.addEventListener('change', () => {
          const theme = themeSelect.value === 'light' ? 'light' : 'dark';
          try { localStorage.setItem('cft-theme', theme); } catch (error) { /* ignore */ }
          document.documentElement.setAttribute('data-theme', theme);
          CFT.initTheme();
        });
      }

      function currentForm(id) {
        return root.querySelector('#' + id);
      }

      function checked(form, name) {
        return !!(form.elements[name] && form.elements[name].checked);
      }

      function value(form, name) {
        const el = form.elements[name];
        return el ? String(el.value || '').trim() : '';
      }

      function numberOf(form, name, fallback) {
        const raw = value(form, name);
        if (raw === '') return fallback;
        const parsed = Number(raw);
        return isNaN(parsed) ? fallback : parsed;
      }

      async function savePatch(patch, button, label) {
        if (!button) return;
        const previous = clone(state.config);
        CFT.setBusy(button, true, label || '保存中…');
        try {
          const result = await api.config.update(patch);
          if (result.config) state.config = result.config;
          CFT.toast('配置已保存', 'success');
          if (result.restart_required) {
            CFT.toast('隧道参数已变更，请到「内网穿透」重启隧道使其生效', 'warn', 6500);
          }
          if (patch.server) {
            const oldServer = previous.server || {};
            const newServer = patch.server;
            if (oldServer.listen !== newServer.listen || oldServer.port !== newServer.port) {
              CFT.toast('监听地址 / 端口修改需重启服务生效', 'warn', 6000);
            }
          }
        } catch (error) {
          CFT.toast(error.message, 'error', 6500);
        } finally {
          CFT.setBusy(button, false);
        }
      }

      async function handleSubmit(form, submitter) {
        if (form.id === 'form-password') {
          const oldPassword = value(form, 'old_password');
          const newPassword = value(form, 'new_password');
          const confirmPassword = value(form, 'confirm_password');
          if (!oldPassword) return CFT.toast('请输入当前密码', 'warn');
          if (newPassword.length < 8 || !/[A-Za-z]/.test(newPassword) || !/[0-9]/.test(newPassword)) {
            return CFT.toast('新密码至少 8 位，且需同时包含字母与数字', 'warn');
          }
          if (newPassword !== confirmPassword) return CFT.toast('两次输入的新密码不一致', 'warn');
          CFT.setBusy(submitter, true, '修改中…');
          try {
            await api.auth.changePassword(oldPassword, newPassword);
            form.reset();
            CFT.toast('密码已修改，其他会话已失效', 'success');
          } catch (error) {
            CFT.toast(error.message, 'error');
          } finally {
            CFT.setBusy(submitter, false);
          }
          return;
        }

        if (form.id === 'form-ui') {
          const theme = value(form, 'theme') === 'light' ? 'light' : 'dark';
          await savePatch({ ui: { theme } }, submitter, '保存中…');
          return;
        }

        if (form.id === 'form-server') {
          const server = clone(state.config.server);
          server.public_url = value(form, 'public_url') || null;
          server.whitelist = parseLines(value(form, 'whitelist'));
          server.trust_proxy = parseLines(value(form, 'trust_proxy'));
          await savePatch({ server }, submitter, '保存中…');
          return;
        }

        if (form.id === 'form-scheduler') {
          const scheduler = clone(state.config.scheduler);
          scheduler.enabled = checked(form, 'scheduler_enabled');
          scheduler.guardian_enabled = checked(form, 'guardian_enabled');
          scheduler.health_interval_secs = numberOf(form, 'health_interval_secs', 60);
          const backoff = parseNumbers(value(form, 'emergency_backoff'));
          scheduler.emergency_backoff = backoff.length ? backoff : clone(state.config.scheduler.emergency_backoff);
          const speedtest = clone(state.config.speedtest);
          speedtest.cron = value(form, 'speedtest_cron');
          speedtest.enabled = checked(form, 'speedtest_enabled');
          const dns = clone(state.config.dns);
          dns.cron = value(form, 'dns_cron');
          dns.enabled = checked(form, 'dns_enabled');
          await savePatch({ scheduler, speedtest, dns }, submitter, '保存中…');
          return;
        }

        if (form.id === 'form-speedtest') {
          const speedtest = clone(state.config.speedtest);
          speedtest.threads = numberOf(form, 'threads', 16);
          speedtest.ping_count = numberOf(form, 'ping_count', 4);
          speedtest.timeout_ms = numberOf(form, 'timeout_ms', 2000);
          speedtest.probe_port = numberOf(form, 'probe_port', 443);
          speedtest.top_n = numberOf(form, 'top_n', 5);
          speedtest.download_duration_secs = numberOf(form, 'download_duration_secs', 4);
          speedtest.download_url = value(form, 'download_url');
          speedtest.region_filter = parseLines(value(form, 'region_filter')).map((s) => s.toUpperCase());
          speedtest.download_enabled = checked(form, 'download_enabled');
          speedtest.cf_ip_filter = checked(form, 'cf_ip_filter');
          speedtest.meta_enabled = checked(form, 'meta_enabled');
          await savePatch({ speedtest }, submitter, '保存中…');
          return;
        }

        if (form.id === 'form-dns') {
          const dns = clone(state.config.dns);
          dns.record_count = numberOf(form, 'record_count', 2);
          dns.ttl = numberOf(form, 'ttl', 300);
          dns.change_threshold = numberOf(form, 'change_threshold', 3);
          dns.retry_times = numberOf(form, 'retry_times', 3);
          dns.auto_update = checked(form, 'auto_update');
          await savePatch({ dns }, submitter, '保存中…');
          return;
        }

        if (form.id === 'form-tunnel') {
          const tunnel = clone(state.config.tunnel);
          tunnel.protocol = value(form, 'protocol');
          tunnel.metrics_port = numberOf(form, 'metrics_port', 47222);
          tunnel.loglevel = value(form, 'loglevel');
          tunnel.switch_timeout_secs = numberOf(form, 'switch_timeout_secs', 20);
          tunnel.health_timeout_ms = numberOf(form, 'health_timeout_ms', 3000);
          tunnel.binary_version = value(form, 'binary_version') || 'latest';
          tunnel.cron = value(form, 'tunnel_cron') || '0 50 */6 * * *';
          tunnel.custom_args = parseArgLines(value(form, 'custom_args'));
          tunnel.auto_start = checked(form, 'auto_start');
          tunnel.auto_optimize = checked(form, 'auto_optimize');
          tunnel.auto_update = checked(form, 'auto_update');
          tunnel.enabled = checked(form, 'tunnel_enabled');
          tunnel.token_enc = '';
          delete tunnel.token_set;
          delete tunnel.token_preview;
          await savePatch({ tunnel }, submitter, '保存中…');
          return;
        }

        if (form.id === 'form-runtime') {
          CFT.setBusy(submitter, true, '保存中…');
          try {
            const payload = {
              background: checked(form, 'runtime_background'),
              open_browser: checked(form, 'runtime_open_browser')
            };
            // 服务托管时开机自启由 Docker/systemd/fnOS 管理，不能把禁用开关的值提交给后端。
            if (!(state.runtime && state.runtime.service_managed)) {
              payload.autostart = checked(form, 'runtime_autostart');
            }
            const result = await api.runtime.update(payload);
            if (result.status) {
              state.runtime = result.status;
              state.config.runtime = {
                background: result.status.background,
                autostart: result.status.autostart,
                open_browser: result.status.open_browser
              };
            }
            CFT.toast(result.message || '运行设置已保存', 'success');
            renderBody(state.config);
          } catch (error) {
            CFT.toast(error.message, 'error', 7000);
          } finally {
            CFT.setBusy(submitter, false);
          }
          return;
        }

        if (form.id === 'form-alerts') {
          const alerts = clone(state.config.alerts);
          alerts.enabled = checked(form, 'alerts_enabled');
          alerts.silence_minutes = numberOf(form, 'silence_minutes', 10);
          alerts.events = CFT.$$('input[name="alert-event"]:checked', form).map((el) => el.value);
          alerts.channels = CFT.$$('[data-channel]', form).map((row) => ({
            id: row.dataset.id || '',
            name: (row.querySelector('[data-field="name"]').value || '').trim(),
            kind: row.querySelector('[data-field="kind"]').value,
            url: (row.querySelector('[data-field="url"]').value || '').trim(),
            enabled: row.querySelector('[data-field="enabled"]').checked
          })).filter((channel) => channel.name || channel.url);
          const invalid = alerts.channels.find((channel) => !channel.url);
          if (invalid) {
            CFT.toast('请填写通道「' + (invalid.name || '未命名') + '」的 URL', 'warn');
            return;
          }
          alerts.channels.forEach((channel) => {
            if (!channel.name) channel.name = channel.kind;
          });
          await savePatch({ alerts }, submitter, '保存中…');
        }
      }

      async function backup(redacted) {
        if (!redacted) {
          const confirmed = await CFT.confirm({
            title: '导出完整配置',
            message: '完整备份包含加密后的 Cloudflare / 隧道 Token 密文与管理员密码哈希。请妥善保管，避免泄露。',
            confirmText: '继续导出',
            danger: true
          });
          if (!confirmed) return;
        }
        try {
          const filename = await api.config.backup(redacted);
          CFT.toast('已导出：' + filename, 'success');
        } catch (error) {
          CFT.toast(error.message, 'error');
        }
      }

      async function restoreFromFile(file) {
        if (!file) return;
        let value;
        try {
          value = JSON.parse(await file.text());
        } catch (error) {
          CFT.toast('无法解析备份文件：不是有效的 JSON', 'error');
          return;
        }
        if (value && value.config && typeof value.config === 'object') value = value.config;
        if (!value || (!value.version && !value.server)) {
          CFT.toast('备份文件缺少必要字段（version / server）', 'error');
          return;
        }
        const confirmed = await CFT.confirm({
          title: '恢复配置',
          message: '将使用备份文件覆盖当前全部配置（版本 ' + (value.version || '未知') + '），恢复后页面会重新加载。是否继续？',
          confirmText: '恢复配置',
          danger: true
        });
        if (!confirmed) return;
        try {
          await api.config.restore(value);
          CFT.toast('配置已恢复，正在重新加载…', 'success');
          setTimeout(() => window.location.reload(), 900);
        } catch (error) {
          CFT.toast(error.message, 'error', 7000);
        }
      }

      async function resetConfig() {
        const confirmed = await CFT.confirm({
          title: '恢复默认配置',
          message: '此操作将清空所有域名、Token、调度与告警配置，重新生成管理员密码，并使全部登录会话失效。该操作不可撤销，建议先导出备份。',
          confirmText: '确认恢复默认',
          danger: true
        });
        if (!confirmed) return;
        try {
          const result = await api.config.reset();
          const modal = CFT.modal({
            title: '配置已恢复默认',
            closable: false,
            body: '<div style="font-size:13px;line-height:1.7;color:var(--text-2);">系统已恢复默认配置，所有会话已失效。新的管理员初始密码如下（仅显示一次）：</div>' +
              '<div style="margin-top:14px;padding:12px;background:var(--input-bg);border:1px solid var(--accent-line);border-radius:8px;text-align:center;">' +
                '<span class="mono" style="font-size:17px;letter-spacing:1px;color:var(--accent);">' + CFT.escape(result.initial_password || '') + '</span></div>' +
              '<div class="topcoat-hint mt-8">请立即复制并妥善保存，登录后到「系统设置」修改密码。</div>',
            footer: '<button class="topcoat-button" data-copy-password type="button">' + CFT.icon('copy') + '复制密码</button>' +
              '<button class="topcoat-button topcoat-button--cta" data-relogin type="button">前往登录</button>'
          });
          modal.el.querySelector('[data-copy-password]').onclick = () => CFT.copy(result.initial_password || '');
          modal.el.querySelector('[data-relogin]').onclick = () => { window.location.href = '/login.html'; };
        } catch (error) {
          CFT.toast(error.message, 'error');
        }
      }

      root.addEventListener('submit', (event) => {
        event.preventDefault();
        handleSubmit(event.target, event.submitter || event.target.querySelector('button[type="submit"]'));
      });

      root.addEventListener('click', (event) => {
        const action = event.target.closest('[data-act]');
        if (action) {
          const act = action.dataset.act;
          if (act === 'reload') {
            load(true);
          } else if (act === 'backup-redacted') {
            backup(true);
          } else if (act === 'backup-full') {
            backup(false);
          } else if (act === 'restore') {
            root.querySelector('#config-file').click();
          } else if (act === 'reset') {
            resetConfig();
          }
          return;
        }
        if (event.target.closest('[data-add-channel]')) {
          const list = root.querySelector('#alert-channels');
          if (list) list.insertAdjacentHTML('beforeend', channelRow(null));
          return;
        }
        const del = event.target.closest('[data-del-channel]');
        if (del) {
          const row = del.closest('[data-channel]');
          if (row) row.remove();
        }
      });

      root.addEventListener('change', (event) => {
        if (event.target.id !== 'config-file') return;
        const file = event.target.files && event.target.files[0];
        const label = root.querySelector('#config-file-name');
        if (label) label.textContent = file ? file.name : '未选择文件';
        restoreFromFile(file);
        event.target.value = '';
      });

      async function load(showLoading) {
        if (showLoading) body.innerHTML = CFT.loading('读取系统配置…');
        try {
          const [config, runtime] = await Promise.all([
            api.config.get(),
            api.runtime.status().catch(() => null)
          ]);
          if (disposed) return;
          state.config = config;
          state.runtime = runtime;
          renderBody(config);
          api.config.paths().then((paths) => {
            if (disposed) return;
            state.paths = paths;
            const slot = root.querySelector('#config-paths');
            if (slot) {
              slot.innerHTML = '<dt>数据目录</dt><dd class="mono">' + CFT.escape(paths.data_dir || '—') + '</dd>' +
                '<dt>配置文件</dt><dd class="mono">' + CFT.escape(paths.config_path || '—') + '</dd>';
            }
          }).catch(() => {});
        } catch (error) {
          if (!disposed) body.innerHTML = CFT.empty('配置加载失败', error.message, 'alert');
        }
      }

      await load(true);

      return function cleanup() {
        disposed = true;
      };
    }
  };
})();
