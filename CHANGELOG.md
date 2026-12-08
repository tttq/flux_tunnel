# Changelog

本项目遵循语义化版本。日期使用本地时区。

## [1.3.5] - 2026-12-08

### 修复

- 修复「更新解析」报 Cloudflare `HTTP 400` / `code 81054`（A CNAME record with that host already exists）：当目标主机名已存在 CNAME（尤其是 Tunnel 路由写入的 `<tunnel>.cfargotunnel.com`）时，不再盲目创建 A 记录，而是跳过本次 A 记录更新并在域名列表标注「CNAME 托管」，避免每轮定时任务重复失败。
- 修复 81054 的并发兜底：预检后若仍有其他进程并发写入 CNAME，写入失败会先回滚，再按「跳过」返回可读原因，不再上报为上游故障或触发告警。
- 修复失败回滚只查 A 记录的问题：快照恢复改为读取全部记录类型，避免同名 CNAME 存在时误判记录丢失、重复创建 A 记录再次触发 81054。
- 批量「更新全部 DNS」与守护轮换会区分「跳过」和「失败」，CNAME 托管域名不再计入失败数，也不会因为空 IP 列表触发数组越界。

### 变更

- 配置版本提升至 `1.3.5`，界面版本号同步为 `v1.3.5`。

## [1.3.4] - 2026-12-07

### 修复

- 修复 SaaS 地址预检把「本次执行才会创建的加速入口」误报为异常：加速入口 DNS 尚未生成时显示黄色「待创建」，并提示执行配置时会自动创建，不再计入阻断项，也不会出现在警告列表里。
- 修复优选域名默认值不可靠：移除 `www.visa.cn` 默认值；自动选择会逐个验证候选是否解析到 Cloudflare 边缘，验证通过才采用，内置默认改为 `www.cloudflare.com`，并保留 `cf.090227.xyz` 作为兜底。
- 优选目标未命中 Cloudflare 时不再只报错：地址测试会返回一个已验证可用的建议域名，界面显示「使用自动验证的优选域名」按钮，一键替换并重新测试；旧配置中的 `www.visa.cn` 会在打开向导时自动迁移。

### 新增

- 全局按钮点击反馈：所有普通按钮点击后立即进入加载态，带 `fetch` 的按钮会等请求结束再恢复，没有网络请求的按钮在 450ms 后自动恢复；显式 `setBusy` 的按钮仍由业务代码控制。
- SaaS「预检并生成计划」与「执行配置」按钮增加明确的「预检中… / 执行中…」加载文案和禁用态，避免点击后看起来没有响应。

### 变更

- 配置版本提升至 `1.3.4`，界面版本号同步为 `v1.3.4`。

## [1.3.3] - 2026-12-07

### 修复

- 修复内网穿透反复「重连中」：平滑切换时新旧 cloudflared 同时使用固定 metrics 端口 `127.0.0.1:47222`，新进程因 `bind: address already in use` 退出。现在从配置端口开始自动寻找空闲端口，并避开旧进程占用的端口；状态与健康检查使用实际 metrics 端口。
- 修复 cloudflared 的 `WRN ... error="..."` 警告被误标为 `[ERROR]`：日志级别按 token 识别 `ERR/FTL/WRN`，不再因为属性名包含 `error` 就升级。
- 修复 SaaS 向导「加速主域名（SaaS Zone）」只显示一个选项且没有解释：客户访问 Zone 现在显示为不可选项，并说明它不能作为 SaaS Zone；同一 SaaS Zone 仍可承载多个访问域名。
- 修复两个访问域名共用同一 SaaS Zone 时加速入口不跟随当前域名：加速入口按访问域名前缀生成（如 `web2.js.<saas>`），切换域名并重新生成后不再固定为旧值；Fallback Origin 保持 Zone 级共享，不会随访问域名反复重写。
- 修复 SaaS 向导切换域名/Zone 后仍显示上一个地址测试的回退源警告：表单变化时清空旧地址测试结果，下一步重新测试当前表单。

### 新增

- SaaS 向导的「优选域名（CNAME 目标）」默认按最近测速结果自动选择：优先延迟低、丢包少、节点多的已启用测速域名，排除访问域名、回退源、加速入口及 SaaS/客户 Zone 自身；没有测速数据时使用内置 `www.visa.cn`，输入框仍可手动编辑，并新增「自动选择」按钮与测速候选下拉。
- `GET /api/speedtest/domains` 新增 `latest_loss_rate`，用于前端按延迟/稳定性排序优选目标。

### 变更

- 配置版本提升至 `1.3.3`，界面版本号同步为 `v1.3.3`。

## [1.3.2] - 2026-12-07

### 修复

- 修复 SaaS「查看域名」只显示一个域名：`GET /api/saas/domains` 不再只扫描当前 SaaS Zone 并在命中一个 Custom Hostname 后提前结束；现在合并当前配置、本地多域名档案、DNS 页面域名、当前 Tunnel ingress 根域名与所有已同步 Zone 的 Custom Hostname，并按来源优先级去重。
- 修复新增 Tunnel 应用路由只写 ingress、不写公网 DNS 的问题：保存路由后自动创建/修正 `hostname → <tunnel_id>.cfargotunnel.com` 的 Proxied CNAME；DNS 失败时保留路由并返回明确告警，同时新增批量检查/修复入口。
- 修复不同 SaaS Zone 的两个域名在状态反查时沿用当前 Zone 导致 Custom Hostname / 回退源 / 加速入口查不到的问题；当前 Zone 无结果时会遍历其他已同步 Zone 反查。
- 修复手动保存 SaaS 配置时先覆盖当前域名、导致旧域名无法保留在多域名下拉框的问题。

### 新增

- 新增 `data/saas_domains.json` 多域名配置档案：切换域名时保留每个域名的 SaaS Zone、客户 Zone、Tunnel、回退源、加速入口、验证/刷新时间与启用状态；两个域名可独立切换查看。
- SaaS 页面新增「应用 / 重置加速」：按选中域名已保存的配置重新预检并执行完整 DNS / Custom Hostname / Fallback Origin / 证书验证 / 两阶段切流流程，成功后切换为该域名的本地生效配置。
- 新增 `POST /api/saas/domains/apply`；`GET /api/saas/status?hostname=...` 增加 `current` 与 `domain_source`（`local` / `profile` / `cloudflare` / `discovered`）。
- 新增 `POST /api/tunnel/cloudflare/tunnels/{tunnel_id}/routes/dns`，批量检查并修复当前 Tunnel 所有应用域名的 CNAME；前端新增「检查 / 修复 CNAME」按钮。
- Tunnel 路由自动 DNS 支持通配符主机名 `*.example.com`，批量修复按主机名去重，不再只处理根路径路由。

### 变更

- 配置版本提升至 `1.3.2`，界面版本号同步为 `v1.3.2`。
- SaaS 非当前域名会显示「已保存 · 未生效」「Cloudflare 现有配置」或「尚未应用」；重新验证/刷新优选需先应用切换，避免把当前域名的任务状态串到其他域名。

## [1.3.1] - 2026-12-07

### 修复

- 修复新增 Tunnel 应用路由时，Cloudflare `configurations` 返回的 `config` 不是对象（JSON 字符串、`null` 或顶层直接 `ingress`）导致「隧道配置不是对象，已拒绝覆盖以免损坏配置」的问题；现在只在能安全解析为对象时写回，其他类型继续拒绝。
- 域名路由跳点测试的响应延迟改为取该跳所有有效探测值的最小 RTT，避免只显示第一段测量值。

### 新增

- 新增应用路由「配置前缀 + 主域名」自动拼接：从 DNS 已配置域名自动带出前缀与 Zone，输入前缀后实时组成完整 hostname；SaaS 向导的访问主机名也支持同样的前缀组合。
- 「域名路由跳点测试」移除页面上的边缘节点测速入口、节点排行榜、测速历史和 CSV 导出，仅保留域名列表、路由跳点与逐跳结果。
- 路由跳点新增每一跳的国家/省份/城市信息；私网地址显示「局域网」，公网地址通过 IP 地理服务并发查询并缓存。
- SaaS 页面新增域名切换器：自动读取当前 SaaS Zone 下已有的 Custom Hostname，按域名实时同步 Custom Hostname、DNS、回退源与加速入口状态；本地未保存 SaaS Zone 时会从现有 Custom Hostname 反查所属 Zone。
- 新增 `GET /api/saas/domains`，`GET /api/saas/status` 支持 `hostname` 查询参数。

### 变更

- 配置版本提升至 `1.3.1`，界面版本号同步为 `v1.3.1`。
- 页面对 Cloudflare 现有域名提供只读同步视图，切换回本地配置域名后才允许重新验证、刷新优选和回滚。

## [1.3.0] - 2026-12-07

### 新增

- 内网穿透改为「应用路由工作台」：选择 Tunnel 后可直接新增、编辑、删除 Cloudflare 远程 ingress，支持 `http/https/tcp/ssh/rdp/smb/unix/http_status` 服务校验；保留其他规则与 catch-all，并拒绝覆盖 `config_src=local` 的隧道。
- 新增 `POST /api/tunnel/cloudflare/tunnels/{id}/routes` 与 `.../routes/delete`，写入需要 `Cloudflare Tunnel:Write`。
- SaaS 公网主机名支持直接选择当前 Tunnel ingress 中的根路径域名；选择 Tunnel 后自动加载域名，选择 SaaS 主域名后自动推导客户 Zone、回退源和加速入口，客户 Zone 显示为自动识别只读结果。
- 新增 SaaS 加速地址自动测试：并发检查访问域名、回退源、加速入口与 CNAME 优选目标的 DNS、Cloudflare 边缘和 HTTPS 响应；主页面自动执行，向导第 3 步也自动执行。
- 域名测速页升级为「域名路由跳点测试」：调用系统 `tracert` / `traceroute` 展示逐跳 IP 与延迟，失败回退到 `ping` TTL；Windows GBK 输出自动解码，边缘节点测速保留为辅助。
- 新增 `POST /api/saas/address-test`、`POST /api/speedtest/route-trace`。
- Tunnel 与 SaaS 凭证改为“已配置摘要 + 可选更换”：Tunnel Token、账号 API Token、Account ID 填写一次后，内网穿透、SaaS 与 DNS 更新自动复用；SaaS 独立 Token 仅在跨账号时作为覆盖项。

### 变更

- 内网穿透页面顺序调整为「应用路由工作台 → 运行状态/参数 → 日志与操作记录」，路由维护进入首屏。
- 配置版本提升至 `1.3.0`，界面版本号同步为 `v1.3.0`。

## [1.2.1] - 2026-12-07

### 修复

- 修复 Docker / systemd / fnOS 等服务托管环境中，设置页提交被禁用的「开机自启」开关导致保存失败的问题；托管环境现在只提交后台运行/浏览器偏好，自启继续由外部服务管理器控制。
- 初始化 API 在保存前增加 `Account → Cloudflare Tunnel → Read` 校验，Token 权限不足时会直接提示，而不是完成初始化后才发现隧道列表不可用。

## [1.2.0] - 2026-12-07

### 新增

- 新增后台驻留：交互式启动默认派生脱离终端的后台进程，关闭控制台窗口后 Web 服务继续运行；`--foreground` 可强制前台运行。
- 新增「系统设置 → 后台运行与开机自启」：后台运行、开机自启、启动后打开浏览器三个开关；Windows 使用 HKCU Run + 隐藏 VBS 启动器，Linux 使用 systemd user unit（失败回退 XDG autostart），macOS 使用 LaunchAgent。
- 新增首次登录初始化向导：依次设置管理员用户名/密码、Cloudflare Tunnel Token、Cloudflare 账号 API Token；向导内直接给出 Cloudflare 获取入口、权限清单和最小权限建议。
- 初始化接口完成后一次性加密保存凭证、同步 Zone 并注销旧会话；初始化完成前，除会话查询、退出和 setup 接口外的业务 API 全部返回 403。
- 新增 `/api/setup/status`、`/api/setup/complete`、`/api/system/runtime` 接口；配置新增 `runtime` 段和 `auth.onboarding_completed` 标记，旧配置自动迁移。

### 变更

- 配置版本提升至 `1.2.0`，界面版本号同步为 `v1.2.0`。
- Docker、systemd、fnOS 生命周期脚本显式设置 `CFT_SERVICE=1`，由外部服务管理器托管，避免后台派生导致容器/服务被判定退出。
- 首次启动若生成了一次性初始密码，会保持前台运行以便用户查看；完成初始化后的后续启动默认后台驻留。
- GitHub Actions Release 矩阵继续覆盖 Linux amd64/arm64、macOS amd64/arm64、Windows amd64 与 fnOS x86/arm；本版本用于实际触发多平台流水线。

## [1.1.0] - 2026-12-07

### 新增

- 新增「SaaS 加速」页面与四步一键配置向导：选择 Tunnel / Zone、生成回退源与加速入口、预检并生成计划、执行与实时进度。
- 新增 Cloudflare for SaaS 后端：Fallback Origin、Custom Hostname、TXT / DCV Delegation 验证记录自动补写、证书激活轮询、两阶段切流与端到端五项验证。
- 新增优选入口刷新：CNAME 优选域名与 A 记录优选 IP 两种模式，支持测速源域名、Cron 定时刷新、连续失败自动回退。
- 新增 SaaS 审计与回滚：每次配置/刷新保留 DNS、Tunnel ingress、Custom Hostname 快照，可按变更回滚；诊断 JSON 自动脱敏 Token 与 TXT 验证值。
- 新增 Guardian SaaS 守护：DNS / Custom Hostname / Tunnel 轻量巡检，失败告警、连续失败自动回退、恢复通知。
- 新增 13 个 `/api/saas/*` 接口，全部位于登录保护路由下。

### 变更

- 配置版本提升至 `1.1.0`，新增 `saas` 配置段；旧配置自动补齐默认值，现有内网穿透、测速与 DNS 更新功能保持独立。
- DNS 记录更新层支持 A / AAAA / CNAME / TXT 通用 ensure 语义与记录级回滚；普通 A 记录仍拒绝 Cloudflare 边缘 IP，仅 SaaS 加速入口显式放行。
- 仪表盘新增 SaaS 摘要卡片；系统设置告警事件新增 SaaS 配置/验证/刷新/回滚/恢复事件。
- 界面版本号统一为 `v1.1.0`。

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
