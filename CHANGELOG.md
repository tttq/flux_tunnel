# Changelog

本项目遵循语义化版本。日期使用本地时区。

## [1.0.2] - 2026-12-06

### 新增

- 新增「内网穿透 · Cloudflare 隧道与应用路由」面板：从 Cloudflare 账号读取隧道列表，展示隧道名称、ID、状态、连接数、配置来源和是否为当前隧道。
- 新增 Cloudflare **Account ID** 配置项：可在凭证弹窗中单独保存，也可从 Tunnel Token 自动解析；列出账号隧道不再强制依赖当前 Tunnel Token。
- 新增应用路由（ingress / Public Hostname）只读视图：选择隧道后展示 `hostname → path → service`，并标注 `originRequest` 与默认 catch-all 规则。
- 新增「使用此隧道」操作：调用 Cloudflare Tunnel Token 接口读取 Token 并加密保存为当前连接凭证；读取 Token 需要 `Cloudflare Tunnel:Write`，只读账号会提示手动复制。隧道运行中会提示并在保存后重启生效。
- 新增三种接口：`GET /api/tunnel/cloudflare/tunnels`、`GET /api/tunnel/cloudflare/tunnels/{id}`、`POST /api/tunnel/cloudflare/use`。

### 变更

- 侧边栏与页面标题「隧道管理」调整为「内网穿透」，Cloudflare 配置与隧道列表置于页面首屏。
- `TunnelCloudflareInfo` 的 `account_id` 优先读取配置中的 Account ID，不再只从 Tunnel Token 解析。
- 凭证弹窗升级为「Cloudflare 凭证与 Account ID」，保存账号 API Token 时同步接受可选的 Account ID。

### 说明

- 应用路由当前为只读展示，新增、修改或删除请到 Cloudflare Zero Trust → Networks → Tunnels → Public Hostname；本程序不会改动线上 ingress。
- 「使用此隧道」走 Cloudflare 独立的 `/cfd_tunnel/{id}/token` 接口，需要 `Cloudflare Tunnel:Write`；如果账号只有只读权限，界面会提示手动复制 Tunnel Token，而不是静默失败。

## [1.0.1] - 2026-12-06

### 新增

- 隧道页新增「Cloudflare 凭证」弹窗，同时维护 Tunnel Token（连接凭证）与账号 API Token（管理凭证），并说明两者用途和最小权限；账号 API Token 复用 DNS 更新凭证，至少需 `Cloudflare Tunnel:Read`。
- 新增 Tunnel Token 结构校验：保存前解析 base64url JSON 中的账号 ID 与隧道 ID，误填 API Token 时直接给出明确提示。
- 新增隧道 Cloudflare 信息接口：通过账号 API 读取隧道名称、状态、连接数与远程 ingress 规则，并在隧道页展示。
- 隧道页新增「运行参数」弹窗，可直接切换 `auto` / `HTTP/2` / `QUIC（HTTP/3）` 与日志级别，保存后可立即重启生效。
- 各平台发行包与 fnOS FPK 内置对应架构的 cloudflared；首次启动不再依赖 GitHub 下载。
- 新增 cloudflared 版本检查与更新提示：显示当前版本、来源（内置/托管/系统/自定义）和最新版本；发现新版可直接更新，隧道运行中会先停止并在完成后自动拉起。
- 新增二进制来源优先级：`CFT_CLOUDFLARED_PATH` > 数据目录托管版本 > 安装包内置版本 > 系统 PATH。

### 变更

- 测速排序改为 **平均延迟升序 > 丢包率升序 > 下载速度降序 > IP**，DNS 更新优先选择延迟最低的节点；下载速度不再压过延迟。
- 隧道启动参数重写为 `cloudflared tunnel --no-autoupdate [--protocol ...] [--loglevel ...] [--metrics ...] run`，父命令参数严格位于 `run` 之前。
- 当前 cloudflared 已移除 `--edge` / `--connections`，程序不再注入这两个参数；边缘节点和连接数由 cloudflared 自动管理。
- 定时测速后的隧道任务只记录优选结果，不再为“切换边缘”重启隧道，避免周期性断线；隧道页相应移除节点优化入口。
- 界面版本号、侧边栏标识与登录页品牌统一为 `flux_tunnel` / v1.0.1。

### 修复

- 修复 cloudflared 参数顺序错误导致进程启动即退出（`flag provided but not defined: -loglevel`），以及 `--connections`、`--edge` 被当前版本拒绝的问题。
- 修复隧道未配置 Token 时错误提示“检查账号 API”的误导性按钮；未配置凭证时现在直接提示两类 Token 的用途并提供配置入口。
- 修复「安装 / 更新 cloudflared」按钮误用强制重下载、隧道运行中更新必然失败的问题；更新流程会按需停止并自动恢复隧道。

## [Unreleased]

### 新增

- GitHub Actions：`Release` 流水线构建 Linux amd64/arm64、macOS amd64/arm64、Windows amd64，并生成 fnOS x86/ARM FPK；推送 `v*` 标签时自动创建 GitHub Release。
- 新增 `packaging/fnos/` 飞牛 FPK 工程：manifest、权限与资源声明、生命周期脚本、安装向导、桌面图标，以及可复用的 `scripts/build_fnos_fpk.py`。
- 新增 `scripts/package_release.py`，为各平台生成带 `static/`、默认配置、部署文档和许可证的发布压缩包。
- `CI` 流水线：Rust 格式、Clippy、测试，以及 fnOS 配置和 Shell 脚本语法校验。

### 变更

- 项目技术名与发布包统一为 `flux_tunnel`：Cargo 包/二进制、systemd、Docker、fnOS 应用标识、压缩包与 FPK 文件名均使用该名称；界面显示名仍为「CF 隧道加速工具」。
- 飞牛桌面入口改为 `type: iframe`，应用在 fnOS 桌面窗口内打开。
- 安全响应头移除 `X-Frame-Options: DENY`，改为按请求 Host 生成 `frame-ancestors 'self' http://<host>:* https://<host>:*`，并支持 `CFT_FRAME_ANCESTORS` 覆盖。
- 部署文档补充 fnOS FPK 安装、iframe/HTTPS 注意事项、GitHub Actions 与多平台产物说明。

### 修复

- 修复 Windows 下未签名 FPK 重打包时丢失外层 gzip 压缩，导致 fnOS 安装时报「不是有效的 fpk 文件」。

## [1.0.0] - 2026-12-06

### 新增

- Rust + Tokio + Axum 全栈控制台，单二进制运行，内嵌 Topcoat 风格深/浅色 Web UI。
- 按域名定向测速：AliDNS / Cloudflare / Google DoH 与系统解析，Cloudflare IPv4 段过滤，TCP 延迟/丢包并发探测，下载测速，地区信息与 Top N 排序。
- 单域名可覆盖 A 记录数量、关联其它域名的测速结果作为解析更新源；手动、定时与守护轮换共用同一套优选逻辑。
- 测速历史：每域名保留最近 20 次，支持详情、趋势、CSV 导出；内存环形日志保留 3000 条并落盘。
- Cloudflare DNS 自动更新：Token 加密保存与校验、Zone 同步、A 记录创建/更新/清理、强制 `proxied=true`、变更阈值二次连通性校验、失败重试与回滚、变更审计（最近 200 条）。
- 内置 cloudflared 隧道管控：二进制下载/版本检测、Token 环境变量传递、启动/停止/重启、热切换、健康检查、指标采集、自动拉起与 supervisor。
- 调度与健康守护：6/5 段 Cron、测速→DNS→隧道周期、每分钟节点/边缘巡检、紧急测速指数退避、Webhook / 企业微信 / 钉钉告警。测速、DNS 与隧道优化使用独立 Cron，可分别配置频率；定时测速只产出结果，由 DNS / 隧道任务解耦应用。Cron 按服务所在系统时区解释。
- 安全：bcrypt 密码、登录失败递增延迟与锁定、HttpOnly + SameSite=Strict 会话 Cookie、CSRF 校验头、CIDR 白名单、可信反代 XFF、AES-256-GCM 敏感字段加密、配置原子写入、日志脱敏；CSP / X-Frame-Options / nosniff / Referrer-Policy 等安全响应头。
- 部署：Dockerfile 多阶段构建、docker-compose、systemd 模板、默认配置模板；SIGTERM / Ctrl+C 优雅退出并停止 cloudflared 子进程。

### 已知边界

- cloudflared 的 Prometheus 指标不提供累计流量字节数，控制台展示请求总数与连接数作为运行观测指标。
- 官方 `speed.cloudflare.com/__down` 只在自己的 Anycast 地址提供服务，绑定目标域名边缘 IP 会返回 HTTP 1034；节点级下载失败时会退回一次全局参考下载，并在结果 warning 中明确标注。
- 邮件告警通道当前仅记录配置与发送日志，实际投递需接入外部邮件服务。
