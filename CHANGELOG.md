# Changelog

本项目遵循语义化版本。日期使用本地时区。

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
