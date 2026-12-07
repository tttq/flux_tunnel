# CF 隧道加速工具 · 部署说明

面向 `flux_tunnel` v1.3.4。程序为单二进制 + `static/` 静态资源目录；运行后首次启动会自动创建数据目录、生成配置文件与随机管理员密码。GitHub Release 同时提供 Linux / macOS / Windows 压缩包和飞牛 fnOS FPK 安装包，压缩包与 FPK 均内置对应平台的 cloudflared。项目技术名与发行包名为 `flux_tunnel`，界面显示名仍为「CF 隧道加速工具」。

## 1. 环境要求

- Linux amd64 / arm64（Docker 或裸机），也支持 Windows 本地运行。
- 出站网络可访问 Cloudflare API、Cloudflare DoH 与测速地址；仅在主动检查/更新 cloudflared 时需要访问 GitHub Releases。安装包已内置 cloudflared，首次启动不需要联网下载。
- 端口默认 `8710`；cloudflared 的 metrics 默认只监听 `127.0.0.1:47222`。
- 浏览器：Chrome / Edge / Firefox 等现代浏览器。

## 2. Docker Compose（推荐）

```bash
cd flux_tunnel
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
docker build -t flux_tunnel:1.3.4 .
docker run -d \
  --name flux_tunnel \
  --restart unless-stopped \
  -p 8710:8710 \
  -v "$PWD/data:/app/data" \
  -e CFT_ADMIN_PASSWORD='请替换为强密码' \
  -e CFT_WHITELIST='192.168.1.0/24' \
  flux_tunnel:1.3.4
```

## 4. 二进制部署

```bash
cargo build --release --locked
sudo mkdir -p /opt/flux_tunnel
sudo cp target/release/flux_tunnel /opt/flux_tunnel/
sudo cp -r static config /opt/flux_tunnel/
sudo mkdir -p /opt/flux_tunnel/data
sudo chown -R cft:cft /opt/flux_tunnel   # 需先创建 cft 用户
```

前台试运行：

```bash
sudo -u cft env \
  CFT_DATA_DIR=/opt/flux_tunnel/data \
  CFT_STATIC_DIR=/opt/flux_tunnel/static \
  CFT_PORT=8710 \
  /opt/flux_tunnel/flux_tunnel
```

### 后台运行与开机自启

v1.2.0 起，完成初始化后的交互式启动默认进入后台：父进程派生独立服务进程、打印控制台地址后退出，关闭终端窗口不会停止服务。控制台「系统设置 → 后台运行与开机自启」提供三个开关：

- **后台运行**：控制下次启动是否派生后台进程。首次启动因为要显示一次性初始密码，会保持前台；完成初始化并重新启动后默认后台。
- **开机自启**：Windows 写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 并生成隐藏 VBS 启动器；Linux 优先写入 `~/.config/systemd/user/flux-tunnel.service`，不可用时回退 `~/.config/autostart/flux-tunnel.desktop`；macOS 写入 `~/Library/LaunchAgents/com.fluxtunnel.agent.plist`。
- **启动后打开浏览器**：仅交互式启动派生后台进程时生效，自动打开 `http://127.0.0.1:<端口>`。

需要临时前台调试时使用：

```bash
./flux_tunnel --foreground
```

Docker、systemd 与 fnOS 包通过 `CFT_SERVICE=1` 跳过派生，始终由外部服务管理器托管；这些环境的开机自启请在 Docker restart policy、systemd 或 fnOS 应用中心配置。后台日志写入 `data/logs/background.out.log` 与 `background.err.log`。

### systemd

```bash
sudo cp deploy/flux_tunnel.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now flux_tunnel
sudo journalctl -u flux_tunnel -f
```

服务文件中的 `EnvironmentFile=-/etc/flux_tunnel.env` 可放置敏感变量，建议权限 `600`：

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
| `CFT_SERVICE` | 设为 `1` 时视为外部服务托管，禁止自动派生后台进程 | 未设置 |
| `CFT_FOREGROUND` | 设为 `1` 时强制前台运行（等价 `--foreground`） | 未设置 |
| `CFT_NO_BROWSER` | 设为 `1` 时后台启动不打开浏览器 | 未设置 |
| `CFT_FRAME_ANCESTORS` | iframe 允许的祖先 CSP source list；留空时按请求 Host 自动允许同主机任意端口 | `'self' + 当前 Host` |
| `CFT_CLOUDFLARED_MIRROR` | cloudflared 下载镜像前缀 | 官方 GitHub Releases |
| `CFT_CLOUDFLARED_PATH` | 强制指定 cloudflared 二进制路径 | 未设置（按内置/托管/系统顺序） |
| `CFT_CLOUDFLARED_VERSION_URL` | cloudflared 版本检查地址 | GitHub Releases API |
| `CFT_SECRET_KEY` | Base64 编码的 32 字节 AES 密钥 | 首次启动生成 `data/secret.key` |

> `CFT_SECRET_KEY` 用于解密配置中的 Token。迁移数据目录时必须同时迁移或保留原 `secret.key`，否则已保存凭证将无法解密。

## 6. 首次使用流程

1. 打开控制台，使用服务端控制台/容器日志中的初始密码登录。首次登录会强制进入初始化向导：
   - 设置正式管理员用户名与密码（至少 8 位，含字母和数字）。
   - 粘贴 Cloudflare Tunnel Token：Zero Trust → Networks → Tunnels → 选择隧道 → Configure → 安装命令中 `--token` 后的值，形如 `eyJ...`。
   - 粘贴 Cloudflare 账号 API Token：My Profile → API Tokens → Create Custom Token。最小权限为 `Account → Cloudflare Tunnel → Read`、`Zone → Zone → Read`、`Zone → DNS → Edit`；使用 Cloudflare for SaaS 时再增加 `Zone → SSL and Certificates → Edit`。不要使用 Global API Key。
   - 完成后旧会话失效，请用新的管理员账号重新登录；Token 均以 AES-256-GCM 密文保存，Zone 会自动同步。
2. 后续可在「DNS 更新」更换 API Token，在「内网穿透」更换 Tunnel Token；在「系统设置 → 后台运行与开机自启」按需开启后台驻留。
3. 在「域名测速」添加域名，执行一次测速；单域名可单独设置 A 记录数量，或选择其它域名的测速结果作为更新源。
4. 在「DNS 更新」更新解析；如需强制代理/二次校验会给出提示。
5. 在「内网穿透 → Cloudflare 凭证」同时粘贴 Tunnel Token（连接凭证）、Account ID（账号标识）与账号 API Token（管理凭证，至少 `Cloudflare Tunnel:Read`），保存后启动隧道。账号 API Token 与 DNS 更新共用同一份凭证。保存完成后在页面顶部点击「同步隧道」，即可看到账号下的隧道名称、状态、连接数；选择任一隧道可查看 Public Hostname / ingress 应用路由。「使用此隧道」会自动读取并保存 Tunnel Token，读取 Token 需要额外具备 `Cloudflare Tunnel:Write`；只有只读权限时请到 Cloudflare 手动复制 Token 后粘贴。
6. 在「系统设置 → 调度策略」确认测速、DNS 与隧道 Cron；默认每 6 小时测速、10 分钟后更新 DNS、再过 10 分钟处理隧道任务。定时任务只记录优选结果，不会为切换隧道边缘重启连接；Cron 按服务所在系统时区解释，容器内时区由 `TZ`（默认 `Asia/Shanghai`）控制。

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
- `data/saas_state.json`、`data/saas_history.json`、`data/saas_domains.json`：SaaS 运行状态、审计历史与多域名配置档案；迁移或备份数据目录时一并保留，否则需要重新从 Cloudflare 反查第二个域名。
- `data/bin/cloudflared*`：用户主动更新后的托管 cloudflared；安装包内置版本位于主程序同目录。

控制台「系统设置 → 配置管理」支持脱敏备份、完整备份、恢复与恢复默认。完整备份包含密文与密码哈希，请妥善保管。

## 9. 常见问题

**cloudflared 下载失败**：安装包应已内置 cloudflared，先确认它与主程序在同一目录且具有执行权限；如内置文件缺失，可设置 `CFT_CLOUDFLARED_MIRROR` 指向可访问的镜像目录，或手动把对应平台的二进制放到 `data/bin/cloudflared`（Linux/macOS）或 `data/bin/cloudflared.exe`（Windows）。

**隧道一直连不上 / 读取不到隧道名称或路由**：请在「内网穿透 → Cloudflare 凭证」同时配置 Tunnel Token 与账号 API Token，并填写 Account ID（或让程序从 Tunnel Token 解析）。Tunnel Token 只负责连接；读取隧道列表、名称和 ingress 配置还需要账号 API Token，权限至少包含 `Cloudflare Tunnel:Read`。若列表返回鉴权错误，检查 Account ID 是否与 Token 所属账号一致，以及 Token 是否包含 Account → Cloudflare Tunnel → Read。若修改了传输协议，保存后需要重启隧道生效。

**为什么不能指定隧道边缘 IP**：当前 cloudflared 已移除 `--edge` 与 `--connections` 参数。测速结果按平均延迟升序排序，延迟最低的节点用于 DNS A 记录；隧道边缘由 cloudflared 自动选择，定时任务不会为此重启隧道。

**应用路由为什么只能看不能改**：内网穿透页读取的是 Cloudflare 远程 ingress，用于确认 `hostname → service` 是否符合预期；新增、修改和删除仍在 Cloudflare Zero Trust → Networks → Tunnels → Public Hostname 完成，避免在本地误改线上入口。若「使用此隧道」提示没有返回 Token，请在该隧道的安装命令中复制 Tunnel Token 后手动粘贴。

**Docker 下 data 目录无写权限**：确认宿主机目录所有者是 UID/GID `10001`，或改用命名卷。

**登录提示 IP 不在白名单**：检查 `CFT_WHITELIST` 是否包含真实来源网段；使用反代时检查可信代理配置。

**健康守护没有自动轮换**：只有启用自动 DNS、已配置 Cloudflare Token 且域名 `auto_dns=true` 时才会轮换解析；隧道边缘巡检独立执行。

**下载速度显示为“节点级下载不可用”**：Cloudflare 官方测速域名只在自己的 Anycast 地址提供 `__down`，无法绑定候选边缘 IP。程序会退回一次全局参考下载并在结果 warning 中标注；如需稳定的单节点下载值，请把「测速 → 下载地址」改为目标域名自身可提供大文件的 URL。

## 10. 飞牛 fnOS FPK

Release 资产中的 `flux_tunnel-<版本>-fnos-x86.fpk` 与 `flux_tunnel-<版本>-fnos-arm.fpk` 分别对应 x86_64 与 ARM64 飞牛设备。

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
CFT_PORT=8710 ./flux_tunnel
```

`CFT_FRAME_ANCESTORS` 接受空格分隔的 CSP source list。只有在明确接受点击劫持风险时才使用 `*`。FPK 场景可以把覆盖项写入 fnOS 应用配置目录下的 `app.env`（生命周期脚本中的 `TRIM_PKGETC/app.env`），重启应用后生效，例如 `CFT_FRAME_ANCESTORS="https://nas.example.com:5667"`。

> 当前 FPK 的桌面入口使用 `http://NAS_IP:8710`。如果 fnOS 强制 HTTPS、且桌面页面本身是 HTTPS，浏览器会拦截 HTTP iframe（混合内容）。这种部署需要给应用配置 HTTPS 反向代理，并把 `packaging/fnos/app/ui/config` 的 `protocol` 改为 `https`、`port` 改为反代端口，或改用 fnOS 统一网关后再打包。
>
> iframe 的 CSP 与登录 Cookie 都按主机名判断。若 fnOS 桌面和应用使用不同主机名（而不只是不同端口），除了在 `app.env` 放行 `CFT_FRAME_ANCESTORS`，还需要浏览器允许第三方 Cookie；更稳妥的做法是统一使用同一个 NAS 主机名或反向代理域名。

## 11. GitHub Actions 与多平台产物

`.github/workflows/release.yml` 在推送 `v*` 标签时构建并发布：

- `flux_tunnel-<版本>-linux-amd64.tar.gz`
- `flux_tunnel-<版本>-linux-arm64.tar.gz`
- `flux_tunnel-<版本>-macos-amd64.tar.gz`
- `flux_tunnel-<版本>-macos-arm64.tar.gz`
- `flux_tunnel-<版本>-windows-amd64.zip`
- `flux_tunnel-<版本>-fnos-x86.fpk`
- `flux_tunnel-<版本>-fnos-arm.fpk`
- `SHA256SUMS`（所有发布资产的 SHA-256 校验值）

也可以在 Actions 页面手动运行 `Release`（`workflow_dispatch`），只生成 Actions Artifacts，不创建 GitHub Release。版本号默认读取 `Cargo.toml`；标签发布时使用标签中的版本（去掉前缀 `v`）。

macOS 压缩包未做 Apple 签名/公证，首次运行可能被 Gatekeeper 拦截；可在 Finder 中右键「打开」，或执行 `xattr -dr com.apple.quarantine flux_tunnel`。Windows 压缩包未做代码签名，SmartScreen 可能提示未知发布者。

FPK 默认生成未签名包，适合手动安装和本地调试；提交飞牛应用中心需要开发者证书。配置仓库 Secrets `FNOS_DEV_KEY` 与 `FNOS_DEV_CERT` 后，流水线会自动改用 `fnpack --key ... --cert ...` 签名。

本地打包命令：

```bash
# 多平台压缩包（--cloudflared 为对应平台的官方二进制）
python3 scripts/package_release.py \
  --binary target/release/flux_tunnel \
  --cloudflared vendor/cloudflared-linux-amd64 \
  --platform linux --arch amd64 --version 1.3.4 --output-dir dist

# fnOS FPK（需要 fnpack 1.3.4+）
python3 scripts/build_fnos_fpk.py \
  --binary target/release/flux_tunnel \
  --cloudflared vendor/cloudflared-linux-amd64 \
  --arch x86 --version 1.3.4 \
  --fnpack /usr/local/bin/fnpack --output-dir dist
```

Linux 产物在 Ubuntu 22.04 环境构建，以保留较旧的 glibc 兼容性；该 runner 镜像将在 2027 年 4 月退役。届时需要改用 Ubuntu 22.04 容器构建，或把最低支持范围提升到 Debian 12 之外的新基线。
