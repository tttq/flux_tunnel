# CF 隧道加速工具 · 部署说明

面向 `cf-tunnel-optimizer` v1.0.0。程序为单二进制 + `static/` 静态资源目录；运行后首次启动会自动创建数据目录、生成配置文件与随机管理员密码。GitHub Release 同时提供 Linux / macOS / Windows 压缩包和飞牛 fnOS FPK 安装包。

## 1. 环境要求

- Linux amd64 / arm64（Docker 或裸机），也支持 Windows 本地运行。
- 出站网络可访问 Cloudflare API、Cloudflare DoH、测速地址与 GitHub Releases（下载 cloudflared）。
- 端口默认 `8710`；cloudflared 的 metrics 默认只监听 `127.0.0.1:47222`。
- 浏览器：Chrome / Edge / Firefox 等现代浏览器。

## 2. Docker Compose（推荐）

```bash
cd cf-tunnel-optimizer
mkdir -p data
# 数据目录需要给容器内 UID 10001 写权限
sudo chown -R 10001:10001 data

# 可选：设置初始管理员密码与白名单
export CFT_ADMIN_PASSWORD='请替换为强密码'
export CFT_WHITELIST='192.168.1.0/24'

docker compose up -d --build
docker compose logs -f
```

首次启动日志会打印访问地址；如果未设置 `CFT_ADMIN_PASSWORD`，日志中会打印一次随机初始密码。打开 `http://<主机IP>:8710` 登录后立即修改密码。

> 默认白名单为空时仅允许回环与局域网来源访问。若从公网或反向代理访问，必须通过 `CFT_WHITELIST` 或控制台「系统设置 → 访问控制」加入实际来源网段；反向代理场景还需配置可信代理网段，避免 X-Forwarded-For 被伪造。回环地址始终保留访问权限，供本机健康检查使用。

Docker 镜像默认设置 `TZ=Asia/Shanghai`，容器内日志与“下次测速时间”按中国时区显示。

停止与升级：

```bash
docker compose down
docker compose up -d --build
```

`./data` 挂载了配置、日志、测速历史与 cloudflared 二进制，升级不会丢失。

## 3. Docker 直接运行

```bash
docker build -t cf-tunnel-optimizer:1.0.0 .
docker run -d \
  --name cf-tunnel-optimizer \
  --restart unless-stopped \
  -p 8710:8710 \
  -v "$PWD/data:/app/data" \
  -e CFT_ADMIN_PASSWORD='请替换为强密码' \
  -e CFT_WHITELIST='192.168.1.0/24' \
  cf-tunnel-optimizer:1.0.0
```

## 4. 二进制部署

```bash
cargo build --release --locked
sudo mkdir -p /opt/cf-tunnel-optimizer
sudo cp target/release/cf-tunnel-optimizer /opt/cf-tunnel-optimizer/
sudo cp -r static config /opt/cf-tunnel-optimizer/
sudo mkdir -p /opt/cf-tunnel-optimizer/data
sudo chown -R cft:cft /opt/cf-tunnel-optimizer   # 需先创建 cft 用户
```

前台试运行：

```bash
sudo -u cft env \
  CFT_DATA_DIR=/opt/cf-tunnel-optimizer/data \
  CFT_STATIC_DIR=/opt/cf-tunnel-optimizer/static \
  CFT_PORT=8710 \
  /opt/cf-tunnel-optimizer/cf-tunnel-optimizer
```

### systemd

```bash
sudo cp deploy/cf-tunnel-optimizer.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now cf-tunnel-optimizer
sudo journalctl -u cf-tunnel-optimizer -f
```

服务文件中的 `EnvironmentFile=-/etc/cf-tunnel-optimizer.env` 可放置敏感变量，建议权限 `600`：

```ini
CFT_ADMIN_PASSWORD=请替换为强密码
CFT_WHITELIST=192.168.1.0/24
```

## 5. 环境变量

| 变量 | 说明 | 默认 |
| --- | --- | --- |
| `CFT_DATA_DIR` | 数据目录（配置、密钥、日志、历史、cloudflared） | `./data` |
| `CFT_STATIC_DIR` | 前端静态资源目录 | `./static` |
| `CFT_LISTEN` | Web 监听地址 | `0.0.0.0` |
| `CFT_PORT` | Web 监听端口 | `8710` |
| `CFT_USERNAME` | 管理员用户名 | `admin` |
| `CFT_WHITELIST` | 逗号分隔的 CIDR 白名单 | 空（仅回环/局域网） |
| `CFT_ADMIN_PASSWORD` | 首次启动管理员密码 | 随机生成并打印 |
| `CFT_FRAME_ANCESTORS` | iframe 允许的祖先 CSP source list；留空时按请求 Host 自动允许同主机任意端口 | `'self' + 当前 Host` |
| `CFT_CLOUDFLARED_MIRROR` | cloudflared 下载镜像前缀 | 官方 GitHub Releases |
| `CFT_SECRET_KEY` | Base64 编码的 32 字节 AES 密钥 | 首次启动生成 `data/secret.key` |

> `CFT_SECRET_KEY` 用于解密配置中的 Token。迁移数据目录时必须同时迁移或保留原 `secret.key`，否则已保存凭证将无法解密。

## 6. 首次使用流程

1. 打开控制台并登录，立即在「系统设置 → 账号安全」修改密码。
2. 在「DNS 更新」粘贴 Cloudflare API Token（权限：`Zone:Read` + `DNS:Edit`），保存并同步 Zone。
3. 在「域名测速」添加域名，执行一次测速；单域名可单独设置 A 记录数量，或选择其它域名的测速结果作为更新源。
4. 在「DNS 更新」更新解析；如需强制代理/二次校验会给出提示。
5. 在「隧道管理」粘贴 Cloudflare Tunnel Token，启动隧道；可在「系统设置 → 隧道参数」开启自动拉起、节点优化与自动更新。
6. 在「系统设置 → 调度策略」确认测速、DNS 与隧道 Cron；默认每 6 小时测速、10 分钟后更新 DNS、再过 10 分钟优化隧道。定时测速只产出结果，DNS / 隧道任务复用最新结果，因此三者频率可独立调整。Cron 按服务所在系统时区解释，容器内时区由 `TZ`（默认 `Asia/Shanghai`）控制。

## 7. 反向代理与 HTTPS

将反代出口地址加入「可信反向代理网段」，并确保反代传递 `X-Forwarded-For` 与 `X-Forwarded-Proto`。推荐 Nginx：

```nginx
location / {
    proxy_pass http://127.0.0.1:8710;
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

反代来源是公网地址时，白名单必须包含该反代出口或真实客户端网段，否则会返回 403。

## 8. 数据与备份

- `data/config.json`：生效配置，敏感字段为 `enc:v1:` 密文。
- `data/secret.key`：AES 密钥，务必与配置一起备份。
- `data/logs/`：滚动日志。
- `data/history/speedtest/`：测速历史。
- `data/dns_history.json`、`data/tunnel_ops.json`：变更与操作审计。
- `data/bin/cloudflared*`：自动下载的 cloudflared。

控制台「系统设置 → 配置管理」支持脱敏备份、完整备份、恢复与恢复默认。完整备份包含密文与密码哈希，请妥善保管。

## 9. 常见问题

**cloudflared 下载失败**：设置 `CFT_CLOUDFLARED_MIRROR` 指向可访问的镜像目录，或手动把对应平台的二进制放到 `data/bin/cloudflared`（Linux/macOS）或 `data/bin/cloudflared.exe`（Windows）。

**Docker 下 data 目录无写权限**：确认宿主机目录所有者是 UID/GID `10001`，或改用命名卷。

**登录提示 IP 不在白名单**：检查 `CFT_WHITELIST` 是否包含真实来源网段；使用反代时检查可信代理配置。

**健康守护没有自动轮换**：只有启用自动 DNS、已配置 Cloudflare Token 且域名 `auto_dns=true` 时才会轮换解析；隧道边缘巡检独立执行。

**下载速度显示为“节点级下载不可用”**：Cloudflare 官方测速域名只在自己的 Anycast 地址提供 `__down`，无法绑定候选边缘 IP。程序会退回一次全局参考下载并在结果 warning 中标注；如需稳定的单节点下载值，请把「测速 → 下载地址」改为目标域名自身可提供大文件的 URL。

## 10. 飞牛 fnOS FPK

Release 资产中的 `cf-tunnel-optimizer-<版本>-fnos-x86.fpk` 与 `cf-tunnel-optimizer-<版本>-fnos-arm.fpk` 分别对应 x86_64 与 ARM64 飞牛设备。

安装步骤：

1. 打开飞牛「应用中心 → 手动安装」，上传对应架构的 `.fpk`。
2. 安装向导会要求设置 Web 控制台管理员密码（至少 8 位）。
3. 安装完成后，桌面图标「CF 隧道加速工具」默认以 **iframe 窗口** 打开，不再跳转新标签页。

FPK 固定使用 `8710` 端口，桌面入口配置为 `app/ui/config` 中的 `type: iframe`。应用数据保存在 fnOS 应用数据目录（`TRIM_PKGVAR`），日志为其中的 `app.log`；如果安装时没有填写密码，首次启动生成的随机密码会写入该日志。

若 `8710` 已被占用，需要同时修改 `packaging/fnos/manifest` 的 `service_port` 与 `packaging/fnos/app/ui/config` 的 `port`，再重新打包，不能只改其中一处。

### iframe 与安全响应头

为了让 fnOS 桌面跨端口嵌入应用，服务端已移除 `X-Frame-Options`，改用 CSP `frame-ancestors`：

- 默认按请求的 `Host` 生成 `'self' http://<主机>:* https://<主机>:*`，允许同一台 NAS 上的 fnOS 管理端口嵌入，同时不放开任意外部站点。
- 反向代理或 fnOS 使用不同域名时，可显式设置 `CFT_FRAME_ANCESTORS`，例如：

```bash
CFT_FRAME_ANCESTORS="https://nas.example.com:5667" \
CFT_PORT=8710 ./cf-tunnel-optimizer
```

`CFT_FRAME_ANCESTORS` 接受空格分隔的 CSP source list。只有在明确接受点击劫持风险时才使用 `*`。FPK 场景可以把覆盖项写入 fnOS 应用配置目录下的 `app.env`（生命周期脚本中的 `TRIM_PKGETC/app.env`），重启应用后生效，例如 `CFT_FRAME_ANCESTORS="https://nas.example.com:5667"`。

> 当前 FPK 的桌面入口使用 `http://NAS_IP:8710`。如果 fnOS 强制 HTTPS、且桌面页面本身是 HTTPS，浏览器会拦截 HTTP iframe（混合内容）。这种部署需要给应用配置 HTTPS 反向代理，并把 `packaging/fnos/app/ui/config` 的 `protocol` 改为 `https`、`port` 改为反代端口，或改用 fnOS 统一网关后再打包。
>
> iframe 的 CSP 与登录 Cookie 都按主机名判断。若 fnOS 桌面和应用使用不同主机名（而不只是不同端口），除了在 `app.env` 放行 `CFT_FRAME_ANCESTORS`，还需要浏览器允许第三方 Cookie；更稳妥的做法是统一使用同一个 NAS 主机名或反向代理域名。

## 11. GitHub Actions 与多平台产物

`.github/workflows/release.yml` 在推送 `v*` 标签时构建并发布：

- `cf-tunnel-optimizer-<版本>-linux-amd64.tar.gz`
- `cf-tunnel-optimizer-<版本>-linux-arm64.tar.gz`
- `cf-tunnel-optimizer-<版本>-macos-amd64.tar.gz`
- `cf-tunnel-optimizer-<版本>-macos-arm64.tar.gz`
- `cf-tunnel-optimizer-<版本>-windows-amd64.zip`
- `cf-tunnel-optimizer-<版本>-fnos-x86.fpk`
- `cf-tunnel-optimizer-<版本>-fnos-arm.fpk`
- `SHA256SUMS`（所有发布资产的 SHA-256 校验值）

也可以在 Actions 页面手动运行 `Release`（`workflow_dispatch`），只生成 Actions Artifacts，不创建 GitHub Release。版本号默认读取 `Cargo.toml`；标签发布时使用标签中的版本（去掉前缀 `v`）。

macOS 压缩包未做 Apple 签名/公证，首次运行可能被 Gatekeeper 拦截；可在 Finder 中右键「打开」，或执行 `xattr -dr com.apple.quarantine cf-tunnel-optimizer`。Windows 压缩包未做代码签名，SmartScreen 可能提示未知发布者。

FPK 默认生成未签名包，适合手动安装和本地调试；提交飞牛应用中心需要开发者证书。配置仓库 Secrets `FNOS_DEV_KEY` 与 `FNOS_DEV_CERT` 后，流水线会自动改用 `fnpack --key ... --cert ...` 签名。

本地打包命令：

```bash
# 多平台压缩包
python3 scripts/package_release.py \
  --binary target/release/cf-tunnel-optimizer \
  --platform linux --arch amd64 --version 1.0.0 --output-dir dist

# fnOS FPK（需要 fnpack 1.3.4+）
python3 scripts/build_fnos_fpk.py \
  --binary target/release/cf-tunnel-optimizer \
  --arch x86 --version 1.0.0 \
  --fnpack /usr/local/bin/fnpack --output-dir dist
```

Linux 产物在 Ubuntu 22.04 环境构建，以保留较旧的 glibc 兼容性；该 runner 镜像将在 2027 年 4 月退役。届时需要改用 Ubuntu 22.04 容器构建，或把最低支持范围提升到 Debian 12 之外的新基线。

