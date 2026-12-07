# Cloudflare Tunnel 与优选 IP 联动改造方案

> 版本：v0.2（P0 验证失败，方案已调整）  
> 日期：2026-12-06  
> 目标版本：待定  
> 适用范围：Cloudflare Tunnel + Cloudflare DNS A/AAAA 动态切换 + 按域名测速优选

## 1. 背景与目标

当前访问链路：

```text
浏览器
  → 域名 DNS
  → Cloudflare Anycast Edge
  → Cloudflare Tunnel
  → fnOS 本地服务（含指定路径）
```

实际使用中出现的问题是：Cloudflare Edge 可能被调度到较远的数据中心（例如 LAX），导致 `Cloudflare Edge → fnOS` 的 Tunnel 回程绕路，访问 fnOS 指定路径时延迟明显。

目标是增加一套可选的 **A/AAAA DNS-only 优选模式**，把“测速得到的最优 Cloudflare 入口 IP”与“Cloudflare Tunnel 的 Public Hostname / ingress 路径”关联起来：

1. 从 Cloudflare Tunnel 读取公网主机名、ingress 路径和目标服务；
2. 对该主机名的候选 Cloudflare 边缘 IP 做真实 HTTPS 探测；
3. 选出延迟最低且能正确访问 Tunnel 路径的 IP；
4. 动态修改该主机名的 Cloudflare A/AAAA 记录；
5. 定时复测、切换、失败回滚，并始终保留原 Tunnel 记录作为恢复点。

### 1.1 必须明确的技术边界

A/AAAA 记录只有在 **DNS-only（灰云、`proxied=false`）** 时才会直接返回给客户端。若保持 `Proxied`（橙云），Cloudflare 会返回自己的 anycast IP 集合，A/AAAA 的 content 不会成为访客入口，动态修改不会改变访问线路。

同时，Cloudflare Tunnel 的官方 DNS 记录形式是：

```text
<hostname>  CNAME  <UUID>.cfargotunnel.com  proxied=true
```

把这条记录改为 A/AAAA 属于“替换 Tunnel 记录”。因此本方案必须满足以下三个前置条件，缺一不可：

1. Cloudflare API 接受该 A/AAAA 记录，且值为 Cloudflare 边缘 IP；
2. `proxied=false` 后，公网 DNS 确实返回该 IP；
3. 客户端访问该 IP 时，Cloudflare Edge 仍能按 Host/SNI 将请求路由到原 Tunnel，并且指定路径正常。

> 以上三点必须以测试域名的实测结果为准。  
> 本方案不把“Cloudflare 控制台能点保存”当作“配置已生效”。

如果测试失败，则本方案不能上线；应退回“保持 Tunnel CNAME + 本地 DNS/cloudflared 端点优选”或“A/AAAA 指向中转服务器 IP”的方案。

### 1.1.1 实测结论（2026-12-06，阻断）

在 `oss.silvanest.ccwu.cc` 等 Tunnel 记录上改为 A 记录、填入 `104.21.4.67`（Cloudflare 入口 IP，`proxied=true`）后：

- `oss.silvanest.ccwu.cc`、`silvanest.ccwu.cc`、`rustfs.silvanest.ccwu.cc` 均返回 Cloudflare **Error 1000：DNS points to prohibited IP**；
- 页面无法访问，Tunnel 的 Public Hostname 关联被替换；
- 这不是限速或路由问题，而是 A/AAAA 指向 Cloudflare IP 后，Cloudflare 判定为 prohibited IP，直接拒绝服务。

结论：**A/AAAA 指向 Cloudflare 边缘 IP 的方案不可用，`edge_a` / `edge_aaaa` 不进入实现。** 本文档保留为验证记录；后续改为：

1. 保持 Tunnel CNAME，不动公网 DNS；
2. 通过本地 DNS 覆盖优化 cloudflared 出站端点；
3. 或使用 A/AAAA 指向真正的中转/源站 IP，而不是 Cloudflare 边缘 IP。

### 1.2 非目标

本次改造不包含：

- 在线新增、修改、删除 Cloudflare Tunnel ingress；
- 自动创建中转 VPS 或 WireGuard/Tailscale 网络；
- 在保持 `Proxied` 的情况下指定 Cloudflare 边缘 IP；
- 把 Cloudflare 边缘 IP 用作普通源站 A/AAAA 的通用能力；
- 多用户、多租户 DNS 管理。

## 2. 现有实现审计

### 2.1 已有能力

| 模块 | 现状 |
|---|---|
| `src/cloudflare_dns/client.rs` | `CfRecord` 已包含 `record_type`，但查询/创建/修改接口只封装了 A 记录 |
| `src/cloudflare_dns/records.rs` | `DnsService::update_domain` 支持测速结果写 A 记录、失败重试、阈值校验、审计、回滚 |
| `src/cloudflare_dns/validator.rs` | 写后回读 Cloudflare API 记录，并观测公网解析；判定要求所有记录 `proxied=true` |
| `src/speedtest/resolver.rs` | 通过公共 DoH 解析域名 A 记录，支持 Cloudflare IPv4 段过滤 |
| `src/speedtest/mod.rs` | `best_ips` 按测速节点顺序取前 N 个 IP |
| `src/tunnel/mod.rs` | 已能读取 Cloudflare Tunnel 列表、详情、ingress 路由，并支持“使用此隧道” |
| `src/tunnel/process.rs` | `TunnelProcess::spawn` 当前忽略 `_edges`，`build_args(cfg, &[])` 未注入边缘节点 |
| `src/scheduler/mod.rs` | 定时任务把测速结果直接交给 `update_domain` |
| `src/scheduler/guardian.rs` | 健康检查后调用 `update_domain`，当前针对 A 记录 |
| `static/js/tunnel.js` | 已展示 Tunnel 列表、ingress 路由，但“节点优化”没有真正改变 cloudflared 出口 |
| `static/js/dns.js` | 文案仍按“A 记录 + 强制代理”描述 |

### 2.2 与本需求的差距

- `DnsService` 只认 A 记录，无法读取/备份/恢复 Tunnel 的 CNAME 记录；
- `proxied` 在 `patch_retry`、`create_retry`、`restore_snapshot` 中硬编码为 `true`，无法实现 DNS-only；
- `RecordSnapshot` 没有 `record_type`，回滚无法还原 CNAME/Tunnel；
- `validator` 以 `proxied_all=true` 为成功条件，无法验证 DNS-only；
- 测速只测 TCP 443 延迟，没有验证 Host/SNI/路径，可能选中“延迟低但打不开 Tunnel”的 IP；
- 域名配置没有 `tunnel_id`、`public_hostname`、`ingress_path` 等绑定信息；
- 调度器和守护进程没有“Tunnel 不健康时禁止改 DNS”的门禁；
- 当前 `switch_edges` 虽传入 `edges`，但 `TunnelProcess::spawn` 未使用，属于“只重启、不换节点”的占位实现。

## 3. 总体设计

### 3.1 模式定义

在配置中新增模式，默认保持现状：

```text
tunnel_cname  默认，保持 Cloudflare Tunnel 的 CNAME/Tunnel 记录，不做 A/AAAA 切换
edge_a        实验模式，DNS-only A 记录指向测速优选 IP
edge_aaaa     实验模式，DNS-only AAAA 记录指向测速优选 IPv6
relay_a       预留，A/AAAA 指向中转/源站 IP（不属于边缘 IP 优选）
```

本方案原计划先实现 `edge_a`，`edge_aaaa` 在 IPv6 探测链路验证后开放。`relay_a` 仅作为后续扩展，不纳入本次范围。

> **状态更新：P0 实测已失败。** `edge_a` / `edge_aaaa` 触发 Cloudflare Error 1000，以下 3.x～6.x 仅保留为设计记录；实际实施应直接跳到“保持 Tunnel CNAME + 本地 DNS/cloudflared 端点优选”或 `relay_a`。

### 3.2 架构

```text
                         ┌────────────────────────────┐
测速候选 IP ────────────▶│ EdgeProbe                   │
                         │ HTTP + Host/SNI + path     │
                         └─────────────┬──────────────┘
                                       │ 选中 IP
                                       ▼
┌──────────────┐   绑定/备份   ┌────────────────────┐
│ Tunnel 详情  │──────────────▶│ TunnelDnsBinding   │
│ ingress/path │               │ 域名 + tunnel_id   │
└──────────────┘               └─────────┬──────────┘
                                         │
                                         ▼
                              ┌─────────────────────┐
                              │ Cloudflare DNS API  │
                              │ A/AAAA，proxied=false│
                              └─────────┬───────────┘
                                        │
                                        ▼
                              公网 DNS + HTTPS 验证
                                        │
                             成功 ──────┴────── 失败
                              │                  │
                              ▼                  ▼
                         保持新记录         恢复 Tunnel CNAME
```

### 3.3 关联关系

一个绑定由以下键唯一确定：

```text
domain_id + zone_id + fqdn + tunnel_id + ingress_hostname + ingress_path
```

绑定必须从现有 Tunnel 详情中读取，不允许用户随意填写一个与 Tunnel 无关的域名。

建议新增：

```rust
pub enum TunnelDnsMode {
    TunnelCname,
    EdgeA,
    EdgeAaaa,
}

pub struct TunnelDnsBinding {
    pub id: String,
    pub domain_id: String,
    pub zone_id: String,
    pub fqdn: String,
    pub tunnel_id: String,
    pub tunnel_name: String,
    pub ingress_hostname: String,
    pub ingress_path: Option<String>,
    pub service: String,
    pub mode: TunnelDnsMode,
    pub record_type: String,       // A / AAAA
    pub current_ip: Option<String>,
    pub current_colo: Option<String>,
    pub last_probe_at: Option<DateTime<Utc>>,
    pub last_switch_at: Option<DateTime<Utc>>,
    pub status: String,            // unbound / preflight / active / degraded / rolled_back
    pub message: Option<String>,
}

pub struct RecordBackup {
    pub id: String,
    pub record_type: String,       // CNAME / A / AAAA / Tunnel
    pub name: String,
    pub content: String,
    pub proxied: bool,
    pub ttl: u32,
    pub comment: Option<String>,
}
```

`RecordBackup` 必须持久化到 `data/tunnel_dns_state.json`，不能只放内存。应用重启后仍要能恢复原 Tunnel 记录。

### 3.4 状态机

```text
unbound
  └─ 绑定 Tunnel/域名 → preflight
preflight
  ├─ 测试失败 → disabled（保留 Tunnel CNAME）
  └─ 测试通过 → active
active
  ├─ 当前 IP 健康 → active
  ├─ 单次探测失败 → degraded（重试）
  ├─ 连续失败 → 切换候选
  └─ 全部失败/Tunnel 停止 → rolled_back（恢复 CNAME）
rolled_back
  └─ 人工确认后可重新 preflight
```

## 4. 配置设计

### 4.1 全局配置

建议新增独立的 `tunnel_dns` 配置，避免继续污染 `dns` 的普通 A 记录语义：

```json
{
  "tunnel_dns": {
    "enabled": false,
    "mode": "tunnel_cname",
    "record_type": "A",
    "ttl": 60,
    "probe_path": "/",
    "probe_count": 3,
    "switch_min_improvement_ms": 30,
    "cooldown_secs": 600,
    "verify_timeout_secs": 60,
    "max_candidates": 64,
    "require_preflight": true,
    "allow_cloudflare_ip_content": false
  }
}
```

字段说明：

- `enabled`：总开关，默认关闭；
- `mode`：`tunnel_cname` / `edge_a` / `edge_aaaa`；
- `ttl`：DNS-only 记录 TTL，建议 60～120 秒；
- `probe_path`：默认探测路径；具体绑定可覆盖；
- `probe_count`：每个候选连续探测次数，至少 2 次；
- `switch_min_improvement_ms`：新 IP 至少比当前快多少才切换，避免抖动；
- `cooldown_secs`：两次切换之间的最小间隔；
- `verify_timeout_secs`：切换后等待公网 DNS 生效的最长时间；
- `max_candidates`：候选 IP 上限，防止 API/探测压力；
- `require_preflight`：必须通过预检才能启用；
- `allow_cloudflare_ip_content`：允许 A/AAAA content 为 Cloudflare IP 的实验开关。默认 `false`；只有测试通过后才允许打开。

### 4.2 域名绑定配置

`DomainConfig` 增加：

```rust
pub tunnel_id: Option<String>,
pub tunnel_name: Option<String>,
pub tunnel_dns_mode: String,      // tunnel_cname / edge_a / edge_aaaa
pub tunnel_ingress_hostname: Option<String>,
pub tunnel_ingress_path: Option<String>,
pub tunnel_probe_path: Option<String>,
```

也可以把绑定信息全部放在 `data/tunnel_dns_state.json`，`DomainConfig` 只保留 `binding_id`。建议采用后者，避免用户配置与运行状态混在一起；但 UI 需要能读到绑定摘要。

### 4.3 配置版本

- `CONFIG_VERSION` 从 `1.0.2` 提升到 `1.1.0`；
- 新字段全部 `#[serde(default)]`；
- 旧配置升级后 `tunnel_dns.enabled=false`、`mode=tunnel_cname`；
- 不自动把任何现有 Tunnel 域名改成 A/AAAA。

## 5. 核心流程

### 5.1 预检（Preflight）

预检不修改 DNS，只做验证。

1. 读取 Tunnel 详情与 ingress，确认 `hostname`、`path`、`service`；
2. 校验域名属于当前 Cloudflare Zone，且用户有 DNS Edit 权限；
3. 读取当前记录（不限定 type），保存 `RecordBackup`；
4. 生成候选 IP：
   - 当前公网 A/AAAA；
   - Cloudflare 官方 IPv4/IPv6 段中的可测试地址；
   - 用户手工添加的候选（必须通过 Cloudflare CIDR 校验）；
5. 对每个候选执行真实 HTTPS 探测：
   - `Host` 和 TLS SNI 使用绑定域名；
   - 请求路径使用 ingress path 对应的真实路径；
   - 自定义 DNS 解析到候选 IP（Rust 侧可用 `reqwest::ClientBuilder::resolve` 或等价连接器）；
   - 记录状态码、TTFB、总耗时、`CF-RAY` 所在 colo；
   - 失败/超时/证书错误/404/5xx 直接淘汰；
6. 返回候选表、推荐 IP、警告和“是否允许应用”的结论。

预检必须至少覆盖：

- 公网 DNS 当前解析结果；
- 一个与当前不同网段的候选 IP；
- `proxied=false` 的 DNS-only 结果；
- 指定路径的 HTTP 200/预期内容。

### 5.2 应用（Apply）

1. 获取域名级锁，避免测速、定时任务、守护进程同时修改；
2. 重新读取 Tunnel 状态，确认当前 Tunnel 正在运行且 ID 匹配；
3. 读取 fqdn 的全部记录并备份；
4. 删除/替换原 Tunnel CNAME 或旧 A/AAAA；
5. 创建/修改 A/AAAA：
   - `proxied=false`；
   - TTL 使用配置值；
   - comment 写入 `managed by flux_tunnel; mode=edge_a; tunnel_id=...`；
6. 通过至少 3 个 DoH 解析器查询公网 DNS，直到返回目标 IP 或超时；
7. 使用目标 IP 对绑定路径执行 HTTPS 验证；
8. 全部通过 → 标记 `active`，记录审计；
9. 任一步失败 → 恢复 `RecordBackup`，标记 `rolled_back`，发出告警。

### 5.3 定时切换

- 独立 Cron，例如 `tunnel_dns.cron`，不要复用普通 DNS 的 `dns.cron`；
- 仅处理 `mode=edge_a/edge_aaaa` 且 `status=active` 的绑定；
- 重新执行候选探测；
- 只有新 IP 比当前 IP 快 `switch_min_improvement_ms` 以上，且连续两次探测成功，才切换；
- 两次切换之间至少间隔 `cooldown_secs`；
- 切换失败自动回滚，并保留旧记录。

### 5.4 守护与回滚

守护进程每秒/每分钟检查：

- Tunnel 进程是否运行、是否 healthy、当前 Tunnel ID 是否匹配；
- 当前选中 IP 的 HTTPS 路径是否可用；
- 公网 DNS 是否仍返回当前 IP；
- 当前记录是否被其他系统改动。

触发回滚：

- Tunnel 停止、Token 失效、Tunnel 被切换；
- 当前 IP 连续 2 次不可达；
- 公网 DNS 不再返回当前 IP；
- 记录被外部修改为 CNAME/Tunnel 或其他 IP；
- 全部候选不可用。

回滚动作：

1. 删除本应用创建的 A/AAAA（只删除带 `managed by flux_tunnel` comment 或记录 ID 匹配的记录）；
2. 按 `RecordBackup` 恢复原 CNAME/Tunnel 记录；
3. 验证 Cloudflare API 和公网解析；
4. 标记 `rolled_back` 并告警。

## 6. 代码改造清单

### 6.1 Cloudflare DNS 客户端

`src/cloudflare_dns/client.rs`

新增通用记录接口，保留现有 A 接口作为兼容层：

```rust
pub async fn list_records(
    &self,
    zone_id: &str,
    fqdn: &str,
    record_type: Option<&str>,
) -> AppResult<Vec<CfRecord>>;

pub async fn create_record(
    &self,
    zone_id: &str,
    record_type: &str,
    name: &str,
    content: &str,
    proxied: bool,
    ttl: u32,
) -> AppResult<CfRecord>;

pub async fn patch_record(
    &self,
    zone_id: &str,
    record_id: &str,
    record_type: &str,
    content: &str,
    proxied: bool,
    ttl: u32,
) -> AppResult<CfRecord>;
```

要求：

- 查询时不带 `type` 或显式查 `A`/`AAAA`/`CNAME`；
- `CfRecord.record_type` 必须写入 `RecordSnapshot`；
- 兼容 Cloudflare Dashboard 显示为 `Tunnel`、API 返回为 `CNAME` 的记录；
- 识别 `content.ends_with(".cfargotunnel.com")`；
- 所有写操作保留原始错误信息，便于 UI 展示 Cloudflare 的具体拒绝原因。

### 6.2 DNS 服务

`src/cloudflare_dns/records.rs`

拆分现有 `update_domain`：

```text
update_origin_a()          普通 A 记录，保留给非 Tunnel 域名
update_tunnel_edge()       A/AAAA DNS-only 优选，本方案新增
restore_tunnel_record()    从 RecordBackup 恢复 CNAME/Tunnel
preflight_tunnel_edge()    只探测，不写 DNS
```

关键修改：

- `RecordSnapshot` 增加 `record_type`、`comment`；
- `DnsChange` 的 `before/after` 使用完整记录快照；
- `patch_retry/create_retry` 增加 `record_type` 和 `proxied` 参数，不再硬编码 `true`；
- `restore_snapshot` 支持 CNAME/Tunnel；
- `update_domain` 增加记录类型守卫：
  - 发现 `CNAME → *.cfargotunnel.com` 且当前不是显式 `edge_a` 模式 → 拒绝；
  - 发现 A/AAAA content 是 Cloudflare IP 且 `allow_cloudflare_ip_content=false` → 拒绝；
  - 发现目标记录与 Tunnel 绑定不匹配 → 拒绝。

### 6.3 校验器

`src/cloudflare_dns/validator.rs`

新增两种校验：

```text
verify_origin_records()    原有 A + proxied 校验
verify_edge_records()      DNS-only + 公网解析 + HTTPS 路径校验
```

`verify_edge_records` 必须：

- 记录类型匹配 A/AAAA；
- `proxied=false`；
- 公网 DoH 返回目标 IP；
- 目标 IP 的 HTTPS 请求返回预期状态码/内容；
- 不能只以 Cloudflare API 回读作为成功依据。

### 6.4 测速模块

`src/speedtest/resolver.rs`

- 增加 AAAA 查询；
- 增加 `resolve_domain_with_type`；
- 保留 Cloudflare CIDR 过滤；
- 对 `edge_a/edge_aaaa` 模式，候选 IP 必须来自 Cloudflare 段。

`src/speedtest/mod.rs`

- 新增 `probe_edge_candidates()`：
  - 对每个候选 IP 发起真实 HTTPS 请求；
  - 使用绑定域名的 Host/SNI；
  - 使用 ingress 对应路径；
  - 记录 TTFB、总耗时、状态码、`CF-RAY`、colo；
- `NodeResult` 增加字段：
  ```rust
  pub http_status: Option<u16>,
  pub ttfb_ms: Option<f64>,
  pub cf_colo: Option<String>,
  pub path_ok: bool,
  ```
- `best_ips` 仅供普通 A 记录使用；`edge_a` 模式不要直接复用，必须使用 `probe_edge_candidates` 的结果。

### 6.5 Tunnel 关联

`src/tunnel/mod.rs`

- 新增 `find_ingress_for_domain(&self, domain: &str) -> Option<CloudflareIngressRule>`；
- 新增 `validate_binding(binding) -> AppResult<()>`：
  - Tunnel ID 存在；
  - ingress hostname 与域名匹配；
  - path 与用户配置一致；
  - 当前 Tunnel Token 指向同一 Tunnel；
- 绑定列表接口返回 tunnel name、ingress path、service、当前连接数。

`src/tunnel/process.rs`

- 修复 `_edges` 被忽略的问题：
  - 如果保留“Tunnel 回程优选”，必须真正注入端点；
  - 如果暂不实现，删除/禁用“节点优化”按钮，避免继续误导；
- 本方案的 A/AAAA 模式不依赖 `switch_edges`，但两者不能共用一个“优化”按钮。

### 6.6 调度与守护

`src/scheduler/mod.rs`

- `apply_latest_all` 拆成：
  - `apply_origin_dns()`：现有普通 A 记录；
  - `apply_tunnel_edge_dns()`：本方案；
- `apply_runs` 对 `tunnel_dns.mode=tunnel_cname` 的域名不调用 `update_domain`；
- 新增 `tunnel_dns.cron` 配置。

`src/scheduler/guardian.rs`

- 普通 A 记录继续按现有逻辑；
- Tunnel DNS 绑定单独检查：
  - Tunnel 健康；
  - 当前 IP 的 HTTPS 路径；
  - 公网 DNS 是否返回当前 IP；
  - 失败时切换候选或恢复 CNAME；
- 恢复 CNAME 时暂停该绑定的自动切换，等待人工确认。

### 6.7 配置与迁移

`src/config/schema.rs`、`src/config/loader.rs`

- 新增 `TunnelDnsConfig`；
- `DomainConfig` 增加绑定字段或 `binding_id`；
- `CONFIG_VERSION` 提升到 `1.1.0`；
- 校验 `mode`、`record_type`、TTL、候选上限、探测路径；
- 敏感字段仍按现有 AES 机制保存，不把 API Token 写入绑定文件。

迁移：

- 启动时读取旧配置，默认 `tunnel_dns.enabled=false`；
- 扫描 `auto_dns=true` 的域名，如果检测到 Tunnel CNAME，标记 `needs_review=true`，暂停自动 A 更新；
- 不自动删除/替换任何现有记录；
- 旧 `dns_history` 中缺少 `record_type` 的记录按 A 兼容，但回滚时提示“旧记录无法恢复 CNAME”。

### 6.7.1 权限要求

| 操作 | Cloudflare 权限 |
|---|---|
| 读取 Zone / DNS 记录 | `Zone:Read` |
| 创建/修改/删除 A/AAAA | `DNS:Edit` |
| 读取 Tunnel 列表、详情、ingress | `Cloudflare Tunnel:Read` |
| 一键读取 Tunnel Token / 切换 Tunnel | `Cloudflare Tunnel:Write`（本方案的 DNS 切换不需要） |

绑定预检必须在缺少 `DNS:Edit` 或 `Tunnel:Read` 时给出明确错误，而不是等到写入阶段才失败。

### 6.8 API

建议新增：

```text
GET    /api/tunnel/dns-bindings
POST   /api/tunnel/dns-bindings
PUT    /api/tunnel/dns-bindings/{id}
DELETE /api/tunnel/dns-bindings/{id}
POST   /api/tunnel/dns-bindings/{id}/preflight
POST   /api/tunnel/dns-bindings/{id}/apply
POST   /api/tunnel/dns-bindings/{id}/restore
GET    /api/tunnel/dns-bindings/{id}/status
```

`POST /preflight` 请求示例：

```json
{
  "domain_id": "dom_xxx",
  "tunnel_id": "b137a25a-eb7d-493e-b5a7-be99a3d7ce78",
  "ingress_hostname": "oss.silvanest.ccwu.cc",
  "ingress_path": "/",
  "record_type": "A",
  "probe_path": "/"
}
```

响应示例：

```json
{
  "ok": false,
  "reason": "未通过 DNS-only 路径验证",
  "current": {
    "type": "CNAME",
    "content": "b137a25a-eb7d-493e-b5a7-be99a3d7ce78.cfargotunnel.com",
    "proxied": true
  },
  "candidates": [
    {
      "ip": "162.159.140.1",
      "http_status": 200,
      "ttfb_ms": 42.1,
      "cf_colo": "HKG",
      "path_ok": true
    }
  ],
  "warnings": [
    "该模式会关闭 Cloudflare 代理",
    "该模式会替换 Tunnel DNS 记录"
  ]
}
```

`POST /apply` 必须再次执行 preflight，不能只信任前端传来的 IP。

### 6.9 前端

`static/js/tunnel.js`

- Tunnel 详情中的每条 ingress 增加“绑定 DNS 优选”按钮；
- 绑定弹窗：
  - 域名选择；
  - A/AAAA；
  - 探测路径（默认取 ingress path）；
  - TTL；
  - 预检按钮；
  - 预检结果表格；
  - “确认替换 Tunnel 记录并应用”二次确认；
- 绑定列表卡片：
  - 当前 IP、CF colo、TTFB；
  - 模式、状态、最后探测时间；
  - “重新预检”“恢复 Tunnel”按钮；
- 明确提示：
  - `Proxied` 必须关闭；
  - 会替换 Tunnel DNS 记录；
  - 会失去 Cloudflare 代理/WAF；
  - 属于实验模式。

`static/js/dns.js`

- 对 `tunnel_dns_mode != tunnel_cname` 的域名显示“Tunnel DNS 优选托管”；
- 禁止在普通 DNS 页面直接修改这类域名；
- 删除“边缘 IP 自动写入 A 记录并强制代理”这类不准确文案。

`static/js/api.js`

新增绑定、预检、应用、恢复接口封装。

## 7. 调度与状态展示

Tunnel 页新增“DNS 优选状态”：

```text
域名: oss.silvanest.ccwu.cc
Tunnel: db.fnos
Ingress: / -> http://127.0.0.1:5666
模式: edge_a
当前 IP: 162.159.140.1
CF Colo: HKG
TTFB: 42 ms
状态: active
最后切换: 2026-12-06 15:40:00
```

同时展示：

- 当前 DNS 记录类型/内容/proxied；
- 候选 IP 排名；
- 最近一次失败原因；
- 恢复 Tunnel 的按钮。

## 8. 安全、风险与限制

1. **官方支持风险**：Cloudflare 文档要求 A/AAAA content 为源站地址，不是 Cloudflare IP。该模式属于实验性用法，Cloudflare 可能拒绝保存或在后续变更中失效。
2. **代理关闭**：`proxied=false` 后失去 Cloudflare WAF、缓存、DDoS 防护等能力。
3. **Tunnel 关联风险**：替换 Tunnel CNAME 后，Cloudflare Edge 是否仍按 Host 路由到 Tunnel 必须实测；失败则不能使用。
4. **Anycast 不确定性**：同一 IP 对不同客户/地区可能落到不同 colo，测速只代表当前网络位置。
5. **DNS 传播**：TTL、递归缓存、DoH 缓存会造成切换延迟；必须用多解析器验证。
6. **记录冲突**：A/AAAA 与 CNAME 不能同名共存；必须备份并处理替换。
7. **误删风险**：只能删除本应用创建/标记的记录，不能删除用户其他记录。
8. **API 限制**：Cloudflare DNS API 有速率限制，切换要有冷却时间和每日上限。
9. **Tunnel 停机**：Tunnel 停止时不要继续改 DNS；应恢复 CNAME 并告警。
10. **配置丢失**：`RecordBackup` 必须持久化，应用重启后可恢复；备份缺失时禁止自动切换。

## 9. 测试与验收

### 9.1 P0 可行性测试（必须先做）

使用测试域名，不使用生产 `oss.silvanest.ccwu.cc`：

1. 在 Tunnel 中配置测试 hostname 和路径，确认 CNAME 模式正常；
2. 将 DNS 改为 A/AAAA，`proxied=false`，填入候选 Cloudflare IP；
3. 通过 1.1.1.1、8.8.8.8、阿里 DoH 查询，确认返回目标 IP；
4. 使用 `curl`/浏览器访问指定路径，确认 200 和正确内容；
5. 检查 `CF-RAY` 是否落到预期 colo；
6. 换另一个候选 IP 重复；
7. 若 Cloudflare API 拒绝 A/AAAA 为 Cloudflare IP，停止本方案。

### 9.2 单元测试

- 记录类型识别：Tunnel/CNAME/A/AAAA；
- 备份/恢复 CNAME；
- `proxied=false` 写入；
- Cloudflare IP 内容守卫；
- 候选 IP 过滤；
- HTTP 探测超时/404/证书错误；
- 迟滞切换和冷却；
- 回滚失败告警；
- 旧配置迁移。

### 9.3 集成测试

- Mock Cloudflare API 返回 Tunnel CNAME，验证 `update_tunnel_edge` 拒绝误改；
- Mock DNS 解析返回目标 IP，验证公网校验；
- Mock HTTP 服务验证路径；
- 真实 fnOS + 测试 Tunnel 验证热切换/回滚。

### 9.4 验收标准

- 绑定关系正确指向 Tunnel ID 和 ingress path；
- 公网 DNS 在 DNS-only 模式下返回目标 IP；
- 指定路径 200，内容正确；
- 目标 IP 的 TTFB/总耗时优于原线路，或有明确收益；
- Tunnel 进程保持健康，连接数不异常；
- 失败自动恢复 Tunnel CNAME；
- 普通 `tunnel_cname` 域名完全不受影响；
- UI 明确显示实验性、代理关闭、备份状态；
- 审计记录包含完整 before/after。

## 10. 实施阶段

### 10.0 当前结论

P0 已验证：把 Tunnel 的 CNAME/Tunnel 记录改成 A/AAAA 并填入 Cloudflare 入口 IP，会触发 **Error 1000: DNS points to prohibited IP**，页面不可访问。`edge_a` / `edge_aaaa` 方案取消，不再按本文档的 3.x～6.x 实施。

后续只在两个方向中选一个：

1. **保持 Tunnel CNAME**，用本地 DNS 覆盖优化 cloudflared 出站端点；
2. **A/AAAA 指向中转/源站 IP**（`relay_a`），不指向 Cloudflare 边缘 IP。

### P0：可行性验证（已完成，失败）

- 测试域名 A/AAAA DNS-only 验证：失败；
- Cloudflare API 接受 A/AAAA 内容为 CF IP：即使保存，Cloudflare 也返回 Error 1000；
- Edge 是否仍路由到 Tunnel：失败，Tunnel 关联被替换；
- 结论：**no-go**，停止 A/AAAA 边缘 IP 方案。

### P1：安全与恢复（仍需做）

即使不实现 A/AAAA 优选，现有项目也需要防止用户再次误操作：

- 通用 DNS 记录读取，识别 `CNAME → *.cfargotunnel.com`；
- 检测到 Tunnel 域名时禁止 A/AAAA 更新；
- `RecordSnapshot` 增加 `record_type`，支持 CNAME/Tunnel 备份与恢复；
- 增加“恢复 Tunnel CNAME”工具；
- 修正 README/UI 文案；
- 发布 1.0.3（不改变默认行为，只加保护）。

### P2：Tunnel 回程优选（建议）

- 保持公网 DNS 为 Tunnel CNAME；
- 从 `region1/2.v2.argotunnel.com` 获取候选边缘 IP；
- 在 fnOS 本机对 7844 做 TCP/QUIC 探测；
- 用本地 DNS 覆盖 + `--dns-resolver-addrs` 注入 cloudflared；
- 失败回退自动选择。

### P3：中转 A/AAAA（可选）

- 如果必须让所有访客使用固定 IP，部署中转 VPS；
- A/AAAA 指向中转公网 IP，由中转转发到 fnOS；
- 这条路线可以动态改 A/AAAA，但不再是 Cloudflare 边缘 IP 优选。

## 11. 需要同步修改的文档

- `Readme.md`
  - 重写 2.1 流程图：区分“公网入口”和“A/AAAA DNS-only 实验模式”；
  - 3.2 明确 A/AAAA content 约束；
  - 3.3.4 删除“A 记录直接决定访客入口”的错误表述；
  - 增加“支持边界”和“实验模式”章节。
- `DEPLOYMENT.md`
  - 增加 DNS Edit / Tunnel Read 权限说明；
  - 增加测试域名验证步骤；
  - 增加关闭代理的影响和回滚步骤。
- `CHANGELOG.md`
  - 记录 1.1.0 的模式、配置、API、迁移。
- `static/js/dns.js`、`tunnel.js`
  - 修正 UI 文案，增加预检与恢复入口。

## 12. 待确认事项

1. 生产域名是否已经恢复为 Tunnel CNAME，且 `oss`、根域名、`rustfs` 均可访问？
2. 是否接受“保持 Tunnel CNAME，只优化 cloudflared 出站端点”的方案？
3. 如果必须让所有访客使用固定 IP，是否已有可用的中转 VPS/公网源站？
4. 恢复 Tunnel CNAME 时使用的 Tunnel ID 是否仍为 `db.fnos` 对应的 ID？
5. 是否需要同时支持 AAAA，以及 fnOS 是否有稳定 IPv6 出口？

---

**结论：**  
P0 实测已失败：把 Tunnel 的 CNAME/Tunnel 记录改成 A/AAAA 并填入 Cloudflare 入口 IP，会触发 **Error 1000: DNS points to prohibited IP**，Tunnel 关联丢失，网页不可访问。

因此 **A/AAAA 指向 Cloudflare 边缘 IP 的方案不采用**，不能作为本项目功能上线。当前首要任务是恢复原 Tunnel CNAME；后续只做“保持 Tunnel CNAME + cloudflared 回程端点优选”或“A/AAAA 指向中转/源站 IP”两种方案。
