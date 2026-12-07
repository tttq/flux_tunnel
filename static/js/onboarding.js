/* 首次登录初始化引导：管理员账号、Tunnel Token、Cloudflare API Token */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  const STEPS = [
    { key: 'account', label: '管理员账号' },
    { key: 'tunnel', label: 'Tunnel Token' },
    { key: 'cloudflare', label: 'API Token' }
  ];

  const state = {
    step: 0,
    username: 'admin',
    password: '',
    tunnelToken: '',
    cloudflareToken: '',
    accountId: '',
    result: null,
    busy: false,
    error: ''
  };

  let root = null;

  function stepHeader(index) {
    return STEPS.map((step, i) => {
      const tone = i < index ? 'done' : (i === index ? 'active' : '');
      return '<div class="setup-step ' + tone + '">' +
        '<span class="setup-step__dot">' + (i < index ? CFT.icon('check') : (i + 1)) + '</span>' +
        '<span class="setup-step__label">' + CFT.escape(step.label) + '</span>' +
      '</div>';
    }).join('');
  }

  function helpBox(title, body) {
    return '<div class="setup-help">' +
      '<div class="setup-help__title">' + CFT.icon('info') + CFT.escape(title) + '</div>' +
      '<div class="setup-help__body">' + body + '</div>' +
    '</div>';
  }

  function errorLine() {
    return state.error
      ? '<div class="setup-error" role="alert">' + CFT.icon('alert') + '<span>' + CFT.escape(state.error) + '</span></div>'
      : '';
  }

  function accountStep() {
    return '<div class="setup-content">' +
      '<div class="setup-kicker">STEP 1 / 3</div>' +
      '<h2 class="setup-title">创建正式管理员账号</h2>' +
      '<p class="setup-desc">当前使用的是首次启动自动生成的临时密码。请设置你自己的用户名和密码；完成后所有旧会话会失效，需要用新账号重新登录。</p>' +
      '<form id="setup-account-form" novalidate>' +
        '<div class="setup-form-grid">' +
          '<label class="topcoat-field"><span class="topcoat-label">管理员用户名</span>' +
            '<input class="topcoat-text-input" name="username" value="' + CFT.escape(state.username) + '" maxlength="64" autocomplete="username" placeholder="例如 admin">' +
          '</label>' +
          '<label class="topcoat-field"><span class="topcoat-label">新密码</span>' +
            '<input class="topcoat-text-input" name="password" type="password" autocomplete="new-password" placeholder="至少 8 位，包含字母和数字">' +
          '</label>' +
          '<label class="topcoat-field form-span-2"><span class="topcoat-label">确认新密码</span>' +
            '<input class="topcoat-text-input" name="confirm" type="password" autocomplete="new-password" placeholder="再次输入新密码">' +
          '</label>' +
        '</div>' +
        '<div class="setup-hint">用户名 1–64 个字符；密码至少 8 位，且同时包含字母与数字。密码使用 bcrypt 哈希保存，不会明文落盘。</div>' +
        errorLine() +
        '<div class="setup-actions"><span class="setup-actions__note">' + CFT.icon('shield') + ' 配置仅保存在本机数据目录</span>' +
          '<button class="topcoat-button topcoat-button--cta" type="submit">下一步：Tunnel Token</button></div>' +
      '</form>' +
    '</div>';
  }

  function tunnelStep() {
    return '<div class="setup-content">' +
      '<div class="setup-kicker">STEP 2 / 3</div>' +
      '<h2 class="setup-title">配置 Cloudflare Tunnel Token</h2>' +
      '<p class="setup-desc">Tunnel Token 是 cloudflared 连接器的身份凭证，用于把你的服务接入 Cloudflare 网络。它不是 Cloudflare API Token，两者用途不同。</p>' +
      '<form id="setup-tunnel-form" novalidate>' +
        '<label class="topcoat-field"><span class="topcoat-label">Tunnel Token</span>' +
          '<textarea class="topcoat-textarea topcoat-text-input--mono" name="tunnel_token" rows="5" spellcheck="false" placeholder="粘贴 eyJhIjoi... 开头的 Tunnel Token">' + CFT.escape(state.tunnelToken) + '</textarea>' +
          '<div class="topcoat-hint">通常是一段较长的 eyJ... 字符串；不要粘贴 API Token、Global API Key 或账号密码。</div>' +
        '</label>' +
        helpBox('在哪里获取', 
          '<ol class="setup-list">' +
            '<li>打开 <a href="https://one.dash.cloudflare.com/" target="_blank" rel="noopener">Cloudflare Zero Trust 控制台</a>，选择对应的账号。</li>' +
            '<li>进入 <b>Networks → Tunnels</b>，新建隧道或选择已有隧道。</li>' +
            '<li>在隧道详情页点击 <b>Configure</b>，选择运行环境（Windows / Linux / Docker 均可）。</li>' +
            '<li>安装命令中 <span class="topcoat-code">--token</span> 后面的值就是 Tunnel Token；复制整段值。</li>' +
          '</ol>' +
          '<div class="setup-note">Tunnel Token 只授予连接器接入该隧道的权限，不包含 Zone / DNS API 权限。请像密码一样保管，泄露后应在 Cloudflare 中重置隧道密钥。</div>'
        ) +
        errorLine() +
        '<div class="setup-actions"><button class="topcoat-button" data-act="back" type="button">上一步</button>' +
          '<button class="topcoat-button topcoat-button--cta" type="submit">下一步：API Token</button></div>' +
      '</form>' +
    '</div>';
  }

  function cloudflareStep() {
    return '<div class="setup-content">' +
      '<div class="setup-kicker">STEP 3 / 3</div>' +
      '<h2 class="setup-title">配置 Cloudflare 账号 API Token</h2>' +
      '<p class="setup-desc">API Token 用于读取 Zone、管理 DNS、同步隧道信息，以及后续的 Cloudflare for SaaS 配置。请使用最小权限的自定义 Token，不要使用 Global API Key。</p>' +
      '<form id="setup-cloudflare-form" novalidate>' +
        '<label class="topcoat-field"><span class="topcoat-label">Cloudflare API Token</span>' +
          '<input class="topcoat-text-input topcoat-text-input--mono" name="cloudflare_token" type="password" autocomplete="off" spellcheck="false" placeholder="粘贴自定义 API Token">' +
        '</label>' +
        '<label class="topcoat-field"><span class="topcoat-label">Cloudflare Account ID（可选）</span>' +
          '<input class="topcoat-text-input topcoat-text-input--mono" name="account_id" spellcheck="false" placeholder="留空则自动从 Tunnel Token 读取">' +
          '<div class="topcoat-hint">Account ID 可在 Cloudflare 控制台右侧栏或账号首页找到。Tunnel Token 内已包含账号 ID，通常无需填写。</div>' +
        '</label>' +
        helpBox('创建 Token 与所需权限',
          '<ol class="setup-list">' +
            '<li>打开 <a href="https://dash.cloudflare.com/profile/api-tokens" target="_blank" rel="noopener">My Profile → API Tokens</a>，点击 <b>Create Token</b>。</li>' +
            '<li>选择 <b>Create Custom Token</b>，按下表添加权限（只勾选需要的权限，不要给全账号写权限）。</li>' +
            '<li>Account Resources 选择你的账号；Zone Resources 选择需要管理的域名（或 All zones from an account）。</li>' +
            '<li>创建后立即复制 Token（只显示一次），回到本页粘贴。</li>' +
          '</ol>' +
          '<div class="setup-permissions">' +
            '<div class="setup-permissions__row setup-permissions__head"><span>范围</span><span>权限</span><span>级别</span><span>用途</span></div>' +
            '<div class="setup-permissions__row"><span>Account</span><span>Cloudflare Tunnel</span><span>Read / Edit</span><span>读取隧道列表与 Token；仅读取选 Read</span></div>' +
            '<div class="setup-permissions__row"><span>Zone</span><span>Zone</span><span>Read</span><span>同步域名 Zone</span></div>' +
            '<div class="setup-permissions__row"><span>Zone</span><span>DNS</span><span>Edit</span><span>更新 A / TXT / CNAME 记录</span></div>' +
            '<div class="setup-permissions__row"><span>Zone</span><span>SSL and Certificates</span><span>Edit</span><span>SaaS 自定义主机名与证书</span></div>' +
          '</div>' +
          '<div class="setup-note">如果暂时不使用 Cloudflare for SaaS，可先不勾选 SSL and Certificates；但 Zone:Read 与 DNS:Edit 是测速、DNS 更新和隧道接入的必需权限。Token 会以 AES-256-GCM 密文保存。</div>'
        ) +
        errorLine() +
        '<div class="setup-actions"><button class="topcoat-button" data-act="back" type="button">上一步</button>' +
          '<button class="topcoat-button topcoat-button--cta" type="submit">' + CFT.icon('check') + ' 完成初始化</button></div>' +
      '</form>' +
    '</div>';
  }

  function successStep() {
    const result = state.result || {};
    return '<div class="setup-content setup-success">' +
      '<div class="setup-success__icon">' + CFT.icon('check') + '</div>' +
      '<div class="setup-kicker">SETUP COMPLETE</div>' +
      '<h2 class="setup-title">初始化完成</h2>' +
      '<p class="setup-desc">管理员账号与 Cloudflare 凭证已加密保存。为保证安全，当前会话已失效，请使用新的账号密码重新登录。</p>' +
      '<div class="setup-summary">' +
        '<div><span>管理员账号</span><b>' + CFT.escape(result.username || state.username) + '</b></div>' +
        '<div><span>Cloudflare 账号</span><b class="mono">' + CFT.escape(result.account_id || state.accountId || '—') + '</b></div>' +
        '<div><span>已同步 Zone</span><b>' + CFT.fmt.num(result.zones || 0) + ' 个</b></div>' +
        '<div><span>账号内隧道</span><b>' + CFT.fmt.num(result.tunnels || 0) + ' 个</b></div>' +
      '</div>' +
      '<div class="setup-note">后续可在「系统设置 → 后台运行」中开启开机自启；在「DNS 更新」或「内网穿透」页可以随时更换 Token。</div>' +
      '<div class="setup-actions setup-actions--end"><button class="topcoat-button topcoat-button--cta" data-act="relogin" type="button">前往登录</button></div>' +
    '</div>';
  }

  function render() {
    if (!root) return;
    const body = root.querySelector('#setup-body');
    if (!body) return;
    root.querySelector('#setup-steps').innerHTML = stepHeader(state.step);
    body.innerHTML = state.result ? successStep() : [accountStep, tunnelStep, cloudflareStep][state.step]();
    bindStep();
  }

  function setError(message) {
    state.error = message || '';
    const body = root && root.querySelector('#setup-body');
    if (!body) return;
    const existing = body.querySelector('.setup-error');
    if (existing) existing.remove();
    const form = body.querySelector('form');
    if (form && state.error) {
      const holder = document.createElement('div');
      holder.innerHTML = errorLine();
      form.insertBefore(holder.firstChild, form.querySelector('.setup-actions'));
    }
  }

  function bindStep() {
    const body = root.querySelector('#setup-body');
    const form = body.querySelector('form');
    if (form) {
      const back = form.querySelector('[data-act="back"]');
      if (back) back.onclick = () => { state.step = Math.max(0, state.step - 1); state.error = ''; render(); };
      form.onsubmit = (event) => {
        event.preventDefault();
        if (state.busy) return;
        if (form.id === 'setup-account-form') submitAccount(form);
        else if (form.id === 'setup-tunnel-form') submitTunnel(form);
        else if (form.id === 'setup-cloudflare-form') submitCloudflare(form);
      };
    }
    const relogin = body.querySelector('[data-act="relogin"]');
    if (relogin) relogin.onclick = () => window.location.replace('/login.html?setup=done');
  }

  function value(form, name) {
    const el = form.elements[name];
    return el ? String(el.value || '').trim() : '';
  }

  function submitAccount(form) {
    const username = value(form, 'username');
    const password = form.elements.password.value;
    const confirm = form.elements.confirm.value;
    if (!username) return setError('请输入管理员用户名');
    if (username.length > 64) return setError('用户名不能超过 64 个字符');
    if (password.length < 8 || !/[A-Za-z]/.test(password) || !/[0-9]/.test(password)) {
      return setError('密码至少 8 位，且需同时包含字母与数字');
    }
    if (password !== confirm) return setError('两次输入的密码不一致');
    state.username = username;
    state.password = password;
    state.error = '';
    state.step = 1;
    render();
  }

  function submitTunnel(form) {
    const token = value(form, 'tunnel_token');
    if (!token) return setError('请粘贴 Cloudflare Tunnel Token');
    if (!/^eyJ[A-Za-z0-9_-]+/.test(token)) {
      return setError('格式看起来不是 Tunnel Token，应为 eyJ... 开头的连接器 Token');
    }
    state.tunnelToken = token;
    state.error = '';
    state.step = 2;
    render();
  }

  async function submitCloudflare(form) {
    const cloudflareToken = value(form, 'cloudflare_token');
    const accountId = value(form, 'account_id');
    if (!cloudflareToken) return setError('请粘贴 Cloudflare API Token');
    state.cloudflareToken = cloudflareToken;
    state.accountId = accountId;
    state.error = '';
    state.busy = true;
    const button = form.querySelector('button[type="submit"]');
    CFT.setBusy(button, true, '正在校验并保存…');
    try {
      const result = await api.setup.complete({
        username: state.username,
        password: state.password,
        confirm_password: state.password,
        tunnel_token: state.tunnelToken,
        cloudflare_token: state.cloudflareToken,
        account_id: state.accountId
      });
      state.result = result || {};
      state.step = STEPS.length;
      state.busy = false;
      render();
    } catch (error) {
      state.busy = false;
      CFT.setBusy(button, false);
      setError(error.message || '初始化失败，请检查 Token 与权限');
    }
  }

  function start(session) {
    if (root) return;
    state.username = (session && session.username) || 'admin';
    root = document.createElement('div');
    root.className = 'setup-overlay';
    root.id = 'setup-overlay';
    root.innerHTML =
      '<div class="setup-panel">' +
        '<div class="setup-brand">' +
          '<div class="setup-brand__mark">' + CFT.icon('shield') + '</div>' +
          '<div><div class="setup-brand__title">CF 隧道加速工具</div>' +
            '<div class="setup-brand__sub">首次初始化 · 约 2 分钟完成</div></div>' +
          '<span class="topcoat-badge topcoat-badge--warn">未初始化</span>' +
        '</div>' +
        '<div class="setup-steps" id="setup-steps"></div>' +
        '<div class="setup-body" id="setup-body"></div>' +
      '</div>';
    document.body.appendChild(root);
    document.body.classList.add('setup-open');
    render();
  }

  window.SetupWizard = { start };
})();
