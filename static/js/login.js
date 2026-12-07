/* 登录页逻辑 */
(function () {
  'use strict';

  const CFT = window.CFT;
  const api = window.api;

  CFT.initTheme();

  document.addEventListener('DOMContentLoaded', async () => {
    const form = document.getElementById('login-form');
    const button = document.getElementById('login-btn');
    const userInput = document.getElementById('username');
    const passwordInput = document.getElementById('password');
    const rememberInput = document.getElementById('remember');
    const errorBox = document.getElementById('login-error');
    const themeButton = document.getElementById('login-theme-toggle');

    if (themeButton) themeButton.onclick = () => CFT.toggleTheme();
    CFT.initTheme();

    const params = new URLSearchParams(window.location.search);
    if (params.get('expired') === '1') {
      showError('登录状态已过期，请重新登录');
    } else if (params.get('setup') === 'done') {
      errorBox.textContent = '初始化已完成，请使用新的管理员账号和密码登录';
      errorBox.classList.add('login-success', 'visible');
    }

    try {
      const saved = localStorage.getItem('cft-username');
      if (saved) userInput.value = saved;
    } catch (error) { /* ignore */ }

    function showError(message) {
      errorBox.textContent = message || '';
      errorBox.classList.remove('login-success');
      errorBox.classList.toggle('visible', !!message);
    }

    [userInput, passwordInput].forEach((input) => {
      input.addEventListener('input', () => showError(''));
    });

    try {
      const session = await api.auth.session();
      if (session && session.username) {
        window.location.replace('/');
        return;
      }
    } catch (error) {
      /* 未登录属正常情况 */
    }

    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      const username = userInput.value.trim();
      const password = passwordInput.value;
      if (!username) {
        showError('请输入用户名');
        userInput.focus();
        return;
      }
      if (!password) {
        showError('请输入密码');
        passwordInput.focus();
        return;
      }
      showError('');
      CFT.setBusy(button, true, '正在登录…');
      try {
        await api.auth.login(username, password, rememberInput.checked);
        try {
          if (rememberInput.checked) localStorage.setItem('cft-username', username);
          else localStorage.removeItem('cft-username');
        } catch (error) { /* ignore */ }
        button.innerHTML = CFT.icon('check') + '<span>登录成功，正在进入…</span>';
        setTimeout(() => window.location.replace('/'), 260);
      } catch (error) {
        CFT.setBusy(button, false);
        showError(error.message || '登录失败，请稍后重试');
        passwordInput.select();
      }
    });
  });
})();
