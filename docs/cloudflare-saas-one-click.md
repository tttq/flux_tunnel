# Cloudflare Tunnel SaaS 回源 + 优选入口 一键配置实现需求

> 文档版本：v1.0
> 编写日期：2026-12-07
> 目标版本：flux_tunnel v1.1.0（若 
>
> `tunnel_dns`
>
>  方案先落地，则本需求顺延至 v1.2.0）
> 参考文章：
>
> [Cloudflare Tunnel 配置 SaaS 回源 + 优选域名加速访问教程](https://blog.hiir.cn/article/000132.html)
> 关联文档：
>
> [Cloudflare Tunnel 与优选 IP 联动改造方案](./cloudflare-tunnel-dns-optimization.md)
> 适用范围：Cloudflare Tunnel + Cloudflare for SaaS（Custom Hostnames / Fallback Origin）+ 优选域名或优选 IP



***

## 0. 结论摘要

原文是一套**纯手工的 Cloudflare 控制台操作流程**：先让 Tunnel 的公网主机名可访问，再准备一个 “加速域名” 作为优选入口，然后用 Cloudflare for SaaS 的 \*\* 自定义主机名（Custom Hostname）\*\* 把访问域名接回 Tunnel，最后用 TXT 记录完成域名归属验证。

把它改造成 flux\_tunnel 的 “一键配置”，关键不是把 5 个控制台按钮串起来，而是把整条链路拆成**两个阶段**：



1. **验证阶段**：访问域名先 CNAME 到 SaaS 回退源，让 Custom Hostname 和证书完成激活；

2. **加速阶段**：验证通过后，再把访问域名 CNAME 到优选入口（优选域名或优选 IP），此时两条链路都可用，切换不中断。

当前项目已经具备 “按域名测速、Cloudflare DNS 更新、Tunnel 全生命周期管控” 三项能力，缺的是：



* Cloudflare for SaaS 的 Custom Hostname / Fallback Origin API 封装；

* 通用 DNS 记录写入（CNAME / TXT / DNS-only A 记录），现有 `DnsService` 只写 `proxied=true` 的 A 记录；

* 一键配置的任务状态机、预检、计划、断点续跑、端到端验证与回滚；

* 对应的向导页面、状态看板和审计记录。

推荐先做 **P0：CNAME 优选域名模式 + 同账号单 Token + TXT 验证 + 两阶段切换 + 自动回退**；P1 再补 **A 记录优选 IP 模式、定时刷新、健康守护、告警、跨账号 Token**。



***

## 1. 原文方案拆解

### 1.1 角色与术语



| 角色             | 原文示例              | 说明                                                      |
| -------------- | ----------------- | ------------------------------------------------------- |
| 主域名 / 客户域名     | `777171.xyz`      | 访问域名所在的 Cloudflare Zone，也是 Custom Hostname 的归属域         |
| 主域名下的访问主机名     | `oes.777171.xyz`  | 用户最终访问的地址，需要同时存在于 Tunnel ingress 和 SaaS Custom Hostname |
| 加速域名 / SaaS 域名 | `e11.de5.net`     | 已托管到 Cloudflare、并启用 Cloudflare for SaaS 的 Zone          |
| 加速入口           | `js.e11.de5.net`  | 指向优选域名或优选 IP 的 DNS-only 记录                              |
| 回退源主机名         | `oes.e11.de5.net` | SaaS Zone 内的 Proxied 记录，指向 Tunnel 的 `cfargotunnel.com`  |
| Tunnel 公网主机名   | `oes.777171.xyz`  | Tunnel ingress 中的 `hostname → service` 规则               |
| 优选域名           | `www.visa.cn`     | 示例优选域名；使用前必须验证它解析到 Cloudflare 边缘 IP                     |

> 说明：原文的 “主域名” 和 “加速域名” 都是示例，实际项目里应让用户从已同步的 Cloudflare Zone 中选择，而不是手工输入。

### 1.2 最终链路



```
用户浏览器
  → oes.777171.xyz（访问域名）
  → CNAME js.e11.de5.net（优选入口，DNS only）
  → www.visa.cn / 优选 IP（Cloudflare 边缘 IP）
  → Cloudflare Edge（按 SNI/Host 识别 Custom Hostname）
  → oes.e11.de5.net（SaaS 回退源，Proxied）
  → <tunnel_id>.cfargotunnel.com
  → cloudflared
  → 源站服务（http://127.0.0.1:8080 等）
```

这条链路里，**访问域名本身的 Tunnel CNAME 被替换成了优选 CNAME**，Tunnel 的 ingress 仍然保留 `oes.777171.xyz → service` 的映射，所以 Cloudflare 把请求送回 Tunnel 时，cloudflared 仍然知道该转发到哪个本地服务。

### 1.3 原文手工步骤逐条拆解



| 原文步骤     | 手工操作                                                      | 实际创建的 Cloudflare 资源                                                                  | 一键化对应动作                                                         |
| -------- | --------------------------------------------------------- | ------------------------------------------------------------------------------------ | --------------------------------------------------------------- |
| 1        | 在 Tunnel 配置中添加自定义域名 `oes.777171.xyz`                      | Tunnel Public Hostname（ingress 规则）+ DNS `CNAME <tunnel_id>.cfargotunnel.com`，Proxied | 读取现有 ingress；或按需补全 ingress（可选）                                  |
| 2        | 在加速域名 DNS 中添加 `js` CNAME → `www.visa.cn`，灰云               | `js.e11.de5.net CNAME www.visa.cn`，DNS only                                          | 创建 / 更新 “加速入口” 记录                                               |
| 3        | 在加速域名 SSL/TLS → 自定义主机名中设置回退源 `oes.e11.de5.net`            | Fallback Origin + 同 Zone 内一条 Proxied 的 `oes.e11.de5.net` 记录                          | 创建回退源 DNS 记录 + 调用 Fallback Origin API                           |
| 4        | 添加自定义主机名 `oes.777171.xyz`，选择默认配置                          | Custom Hostname（初始 `status=pending`）                                                 | 调用 Create Custom Hostname API                                   |
| 5        | 按提示在主域名添加 TXT 验证记录，刷新直到 “有效”                              | `_cf-custom-hostname.oes.777171.xyz TXT <value>`                                     | 自动创建 `ownership_verification` / `ssl.validation_records` 中的 TXT |
| 6（原文未明说） | 把 `oes.777171.xyz` 的 CNAME 从 Tunnel 目标改成 `js.e11.de5.net` | 客户域名 CNAME，DNS only                                                                  | `cutover` 阶段：验证通过后切换                                            |

### 1.4 原文没有明说、但实现时必须补齐的 6 个关键点



1. **第 1 步创建的不只是 “域名”**

   它同时创建了 Tunnel ingress 的 `hostname → service` 规则，以及一条 `CNAME <tunnel_id>.cfargotunnel.com` 的 DNS 记录。一键工具必须读取并校验 ingress，不能只改 DNS；否则 Cloudflare 会把请求送回 Tunnel，但 cloudflared 找不到对应的 hostname，直接返回 404/1033。

2. **第 3 步的回退源必须是 SaaS Zone 内的 Proxied 记录**

   Cloudflare 要求 Fallback Origin 是一条 `A / AAAA / CNAME` 且 `proxied=true` 的记录。推荐直接写成：



```
oes.e11.de5.net  CNAME  <tunnel_id>.cfargotunnel.com  Proxied
```

**不要**把回退源 CNAME 到 `oes.777171.xyz`。因为访问域名在加速阶段会指向 `js.e11.de5.net`，如果回退源再指回访问域名，就会形成 “回退源 → 访问域名 → 优选入口 → 回退源” 的回环，表现为 522 或死循环。



1. **原文第 6 步是隐含的**

   原文最终链路图写的是 “用户访问 → 优选域名 / CNAME → 自定义主机名 → 回退源 → Tunnel”，这要求访问域名 `oes.777171.xyz` 的 CNAME 最终指向 `js.e11.de5.net`。如果只做到第 5 步，访问域名仍然直接指向 Tunnel，优选不会生效。

2. **必须先验证、再切优选，不能反过来**

   如果访问域名一开始就 CNAME 到优选域名，Cloudflare 会认为该主机名 “已经在 Cloudflare 上”，并拒绝 TXT/HTTP 预验证，报错：



```
The hostname is using Cloudflare and cannot be activated with an TXT or HTTP validation token.
To activate the custom hostname, the DNS target needs to point to the SaaS zone.
```

正确顺序是：先把访问域名 CNAME 到 SaaS 回退源（`oes.e11.de5.net`），让 Custom Hostname 和证书激活；激活后再切到 `js.e11.de5.net`。



1. **三条记录的代理状态是硬约束**



| 记录                     | 类型                                     | 代理状态             | 原因                                    |
| ---------------------- | -------------------------------------- | ---------------- | ------------------------------------- |
| `oes.e11.de5.net`（回退源） | CNAME → `<tunnel_id>.cfargotunnel.com` | **Proxied（橙云）**  | 不代理则 SaaS 无法回源到 Tunnel                |
| `js.e11.de5.net`（加速入口） | CNAME → 优选域名，或 A → 优选 IP               | **DNS only（灰云）** | 开橙云会返回 Cloudflare 自己的 Anycast IP，优选失效 |
| `oes.777171.xyz`（访问域名） | CNAME → `js.e11.de5.net`               | **DNS only（灰云）** | 开橙云同样会绕过优选入口                          |



1. **TXT 记录名称不要硬编码**

   原文写的是 `_cf_custom_hostname`，实际 API 返回的通常是 `_cf-custom-hostname.<hostname>`（连字符）。证书 DCV 还可能是 `_acme-challenge.<hostname>`。一键工具必须以 API 返回的 `ownership_verification.name` 和 `ssl.validation_records[].txt_name` 为准，不能自己拼。

### 1.5 原文方案的典型失败模式



| 失败模式           | 触发条件                                              | 现象                                                     | 预防 / 处理                                  |
| -------------- | ------------------------------------------------- | ------------------------------------------------------ | ---------------------------------------- |
| Error 1000     | 把访问域名或回退源改成 A 记录指向 Cloudflare IP，且 `proxied=true` | `DNS points to prohibited IP`                          | 加速入口和访问域名必须 DNS only；不要改 Tunnel 主记录的代理状态 |
| 优选不生效          | `js` 或 `oes` 开了橙云                                 | 解析返回 Cloudflare Anycast IP，不是优选 IP                     | Apply 后校验 `proxied=false`，并在状态页高亮        |
| SaaS 验证失败（O2O） | 客户域名在 Cloudflare，且 CNAME 目标不是 SaaS Zone           | `hostname is using Cloudflare...`                      | 两阶段切换：先指回退源，再切优选                         |
| 回退源未激活         | 回退源记录不是 Proxied，或目标不是有效源站                         | `fallback origin status=pending_deployment` / `errors` | 预检记录类型、代理状态、目标；轮询 `active`               |
| 证书签发失败         | CAA 记录限制 CA、DCV TXT 未生效                           | `ssl.status=pending_validation` / `validation_errors`  | 自动写 TXT；提示检查 CAA；轮询并展示具体错误               |
| 切流后 522 / 1033 | Tunnel ingress 没有对应 hostname，或 cloudflared 未运行    | 522 / 1033 / 404                                       | 预检 ingress 与 Tunnel 健康；失败自动回退到回退源        |
| 回环             | 回退源 CNAME 到访问域名                                   | 522 / 死循环                                              | 强制回退源指向 `<tunnel_id>.cfargotunnel.com`   |
| 证书续期失败         | 验证 TXT 被删除                                        | 证书到期后 HTTPS 失败                                         | 保留 `_cf-custom-hostname` TXT；监控证书到期时间    |

> **与已有&#x20;**
>
> `tunnel_dns`
>
> **&#x20;/&#x20;**
>
> `edge_a`
>
> **&#x20;方案的区别**
> 已有的 
>
> `edge_a`
>
>  方案是直接把 Tunnel 域名的 CNAME 改成 DNS-only A 记录，实测触发 Cloudflare Error 1000，已判定不可用。本方案的 A 记录只写在
>
> **独立的加速入口**
>
>  
>
> `js.e11.de5.net`
>
>  上，访问域名和回退源仍然是 CNAME，Tunnel 主记录不被替换，因此不会触发 Error 1000。两者不要混用同一个域名。



***

## 2. 一键配置的目标与边界

### 2.1 “一键” 的定义

用户只需完成一次表单填写和一次变更确认，后续由程序自动完成：



1. 读取并校验 Tunnel、Zone、ingress、现有 DNS；

2. 生成变更计划（不写入）；

3. 创建 / 更新回退源记录；

4. 设置 Fallback Origin；

5. 创建 / 复用 Custom Hostname；

6. 自动写入 TXT 验证记录；

7. 轮询主机名与证书状态；

8. 两阶段切换访问域名；

9. 端到端验证；

10. 失败自动回退、记录审计、启动定时刷新。

“一键” 不等于 “零确认”。涉及线上入口切换的高风险步骤，前端必须展示变更计划并要求勾选确认。

### 2.2 最小输入



| 输入                   | 来源                            | 说明                                   |
| -------------------- | ----------------------------- | ------------------------------------ |
| Cloudflare API Token | 复用 `cloudflare.api_token_enc` | P0 同账号单 Token；P1 支持跨账号双 Token        |
| Account ID           | 复用 `cloudflare.account_id`    | 用于读取 Tunnel                          |
| Tunnel               | 从 Tunnel 列表选择                 | 必须是当前账号下、未删除的 Tunnel                 |
| Tunnel 公网主机名         | 从 ingress 列表选择                | 例如 `oes.777171.xyz`，必须属于客户 Zone      |
| SaaS Zone            | 从已同步 Zone 选择                  | 必须已启用 Cloudflare for SaaS            |
| 客户 Zone              | 从已同步 Zone 选择                  | 必须包含访问主机名                            |
| 访问主机名                | 用户输入或从 ingress 带出             | 例如 `oes.777171.xyz`                  |
| 回退源主机名               | 自动生成，可改                       | 默认 `oes.<saas_zone>`，必须在 SaaS Zone 下 |
| 加速入口主机名              | 自动生成，可改                       | 默认 `js.<saas_zone>`，必须在 SaaS Zone 下  |
| 加速方式                 | 单选                            | `cname`（优选域名）或 `a`（优选 IP）            |
| 优选目标                 | 用户输入 / 测速结果                   | CNAME 模式填域名；A 模式填 IP 或引用测速源          |
| 验证路径                 | 用户输入                          | 默认 `/`，用于端到端 HTTP 验证                 |

### 2.3 输出与验收

一次成功的 “一键配置” 应产生：



* `oes.e11.de5.net CNAME <tunnel_id>.cfargotunnel.com`，Proxied；

* Fallback Origin = `oes.e11.de5.net`，状态 `active`；

* Custom Hostname = `oes.777171.xyz`，状态 `active`，SSL 状态 `active`；

* `js.e11.de5.net` 的优选记录，DNS only；

* `oes.777171.xyz CNAME js.e11.de5.net`，DNS only；

* 必要的 TXT 验证记录；

* 端到端 HTTPS 验证通过；

* 审计记录、可回滚快照、下一次刷新时间。

### 2.4 不能自动化的部分

以下是一次性人工前置，工具只能检测并引导，不能代替用户完成：



1. **域名已经托管到 Cloudflare**，且 NS 生效；

2. **SaaS Zone 已启用 Cloudflare for SaaS**（SSL/TLS → Custom Hostnames → 启用）；

3. **Tunnel 已创建并运行**，已安装 cloudflared，Tunnel Token 已配置；

4. **用户拥有域名和源站**，并确认使用方式符合 Cloudflare 服务条款与当地法规；

5. **客户域名如果是外部 DNS**（不在 Cloudflare），TXT/CNAME 需要用户手工添加；P0 只支持 Cloudflare Zone。

### 2.5 非目标



* 不做通用的多租户 SaaS 平台，不支持批量管理成百上千个 Custom Hostname；

* 不自动注册域名、不自动修改 NS、不自动购买 Cloudflare 套餐；

* 不替代 Cloudflare 的证书签发与边缘调度；

* 不优化 cloudflared 的出站边缘选择（本项目已有独立机制）；

* 不绕过 Cloudflare 的 O2O、CAA、套餐配额等平台限制。



***

## 3. 当前项目现状审计

### 3.1 已有能力



| 模块                                | 现状                                                                  | 可复用点                                 |
| --------------------------------- | ------------------------------------------------------------------- | ------------------------------------ |
| `src/cloudflare_dns/client.rs`    | `CfClient` 封装了 Token 校验、Zone 列表、A 记录增删改查、Tunnel 列表 / 详情 /ingress 读取 | 复用 envelope 解析、错误映射、`CfRecord`       |
| `src/cloudflare_dns/records.rs`   | `DnsService::update_domain` 支持 A 记录写入、重试、阈值校验、审计、回滚                 | 复用审计 / 回滚思路；但需拆出通用记录写入               |
| `src/cloudflare_dns/validator.rs` | 写后回读 + 公网解析观测                                                       | 扩展为通用记录校验 + HTTPS 验证                 |
| `src/speedtest/`                  | 按域名解析 Cloudflare IP 池、TCP / 下载测速、Top N 排序、历史                        | A 模式直接复用 `best_ips` / `best_nodes`   |
| `src/tunnel/`                     | Tunnel 列表、详情、ingress 读取、进程管控、Token 解析                               | 复用 `CloudflareIngressRule`、Tunnel 状态 |
| `src/scheduler/`                  | 测速、DNS、Tunnel 三个 Cron + Guardian                                    | 增加 SaaS 刷新 Cron 和守护检查                |
| `static/js/`                      | 原生 JS + Topcoat 的单页控制台                                              | 新增 `saas.js` 页面和向导                   |
| `src/config/`                     | JSON 配置、AES-256-GCM 加密、原子写入                                         | 新增 `SaasConfig`，复用加密与持久化             |

### 3.2 与本需求的差距



| 差距                         | 现状                                             | 影响                              |
| -------------------------- | ---------------------------------------------- | ------------------------------- |
| 没有 Custom Hostname API     | `CfClient` 只有 Tunnel 读取，没有 `/custom_hostnames` | 无法创建 / 查询 / 激活自定义主机名            |
| 没有 Fallback Origin API     | 未封装 `/custom_hostnames/fallback_origin`        | 无法设置回退源                         |
| DNS 记录类型单一                 | 只封装 A 记录，`DnsService` 硬编码 `proxied=true`       | 无法写 CNAME/TXT，无法写 DNS-only A 记录 |
| `RecordSnapshot` 缺少类型      | 只有 id/name/content/proxied/ttl                 | 回滚无法区分 CNAME/TXT/A              |
| `validator` 只认 A + Proxied | 以 `proxied_all=true` 为成功条件                     | 无法验证 DNS-only 的加速记录             |
| 没有 SaaS 配置                 | `AppConfig` 无 `saas` 字段                        | 无法保存链路参数和状态                     |
| 没有任务状态机                    | 现有操作多为同步短任务                                    | 证书签发可能几分钟，HTTP 请求会超时            |
| 没有端到端验证                    | 只有 DNS / 隧道各自的状态                               | 无法判断 “整条链路是否真的可用”               |
| 没有 SaaS 审计 / 回滚            | DNS 有历史，Tunnel 有 ops，但没有 SaaS 快照               | 失败后无法安全恢复                       |
| 没有 SaaS 页面                 | 侧边栏 6 个页面                                      | 用户没有一键入口                        |

### 3.3 复用与改造原则



1. **不破坏现有 DNS 更新语义**：`DnsService::update_domain` 继续服务普通 A 记录；新增 `update_records_exact` 服务 SaaS。

2. **不自动修改 Tunnel ingress**：默认只读校验；只有用户显式开启 `allow_ingress_write` 才允许追加规则，并先备份原 ingress。

3. **不删除用户已有资源**：创建前先查重；回滚只恢复本次改动，不删除用户原有的 Custom Hostname。

4. **所有写操作可审计、可回滚**：每次 apply 保存 before/after 快照。

5. **先计划后执行**：`plan` 与 `apply` 分离，`apply` 校验 `plan_hash`，防止用户确认的变更与实际执行不一致。



***

## 4. 总体设计

### 4.1 目标链路



```mermaid
flowchart LR
    U["用户浏览器"] --> A["oes.777171.xyz<br/>访问域名"]
    A -->|"CNAME（DNS only）"| B["js.e11.de5.net<br/>加速入口"]
    B -->|"CNAME / A（DNS only）"| C["优选域名或优选 IP<br/>Cloudflare 边缘"]
    C --> D["Cloudflare Edge<br/>按 SNI/Host 识别 Custom Hostname"]
    D --> E["oes.e11.de5.net<br/>SaaS 回退源（Proxied）"]
    E --> F["tunnel_id.cfargotunnel.com"]
    F --> G["cloudflared"]
    G --> H["源站服务<br/>http://127.0.0.1:8080"]
```

### 4.2 两种加速模式



| 维度           | CNAME 优选域名模式（P0）               | A 记录优选 IP 模式（P1）              |
| ------------ | ------------------------------ | ----------------------------- |
| 加速入口 `js` 记录 | `CNAME → www.visa.cn`，DNS only | 多条 `A → 测速 Top N IP`，DNS only |
| 优选来源         | 第三方优选域名，零维护                    | flux\_tunnel 测速结果，动态更新        |
| 优点           | 实现简单、稳定、无需测速                   | 与项目核心能力联动、可量化、可自动切换           |
| 缺点           | 依赖第三方域名质量，无法自动调整               | 需要测速、健康检查、API 写入更频繁           |
| 适用           | 首次接入、快速验证                      | 已有稳定测速结果、追求极致延迟               |
| 风险           | 优选域名失效 / 被墙                    | 优选 IP 波动、Cloudflare IP 段变化    |

建议 P0 先做 CNAME 模式，把整条 SaaS 链路和状态机跑通；P1 再加 A 模式，复用现有测速与 Guardian。

### 4.3 两阶段切换（核心设计）



```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant CF as Cloudflare Edge
    participant S as SaaS Zone<br/>e11.de5.net
    participant T as Tunnel
    participant O as 源站

    Note over S: 阶段 A：验证阶段
    U->>CF: 访问 oes.777171.xyz
    Note right of U: DNS: CNAME oes.e11.de5.net<br/>DNS only
    CF->>S: 命中 Custom Hostname（pending/active）
    S->>T: Fallback Origin → cfargotunnel
    T->>O: 转发到本地服务

    Note over S: 写入 TXT + 等待证书
    S-->>S: hostname=active, ssl=active

    Note over S: 阶段 B：加速阶段
    U->>CF: 访问 oes.777171.xyz
    Note right of U: DNS: CNAME js.e11.de5.net<br/>DNS only
    CF->>S: 命中 Custom Hostname（active）
    S->>T: Fallback Origin → cfargotunnel
    T->>O: 转发到本地服务
```

**为什么两阶段是安全的：**



* 阶段 A 和阶段 B 的最终回源都是 `oes.e11.de5.net → cfargotunnel → Tunnel`，只是入口 IP 不同；

* 切换只改访问域名的 CNAME，TTL 内新旧解析并存，两条链路都能工作；

* 如果阶段 B 验证失败，把访问域名改回 `oes.e11.de5.net` 即可恢复，不需要动 Custom Hostname。

### 4.4 资源模型与命名约束

一次配置由以下键唯一确定：



```
customer_zone_id + public_hostname + saas_zone_id + acceleration_hostname
```

约束：



1. `saas_zone_id != customer_zone_id`，且两个 Zone 都必须在同一 Cloudflare 账号（P0）；

2. `public_hostname` 必须属于 `customer_zone`；

3. `fallback_origin` 和 `acceleration_hostname` 必须属于 `saas_zone`；

4. `fallback_origin != public_hostname`，`acceleration_hostname != public_hostname`，`fallback_origin != acceleration_hostname`；

5. 三个主机名都不能是 Zone 根域（Custom Hostname 不允许与 SaaS Zone 同名）；

6. 不支持通配符 `*`（P0）；

7. 同一套配置只管理一个 Custom Hostname（P0）；多主机名 P1。

### 4.5 状态机



```mermaid
stateDiagram-v2
    [*] --> draft
    draft --> preflight_failed: 预检阻断
    draft --> planned: 预检通过并生成计划
    planned --> applying: 用户确认计划
    applying --> ensuring_fallback_record
    ensuring_fallback_record --> ensuring_fallback_origin
    ensuring_fallback_origin --> ensuring_custom_hostname
    ensuring_custom_hostname --> writing_validation_records
    writing_validation_records --> waiting_activation
    waiting_activation --> cutover: hostname=active 且 ssl=active
    waiting_activation --> failed: 超时/验证错误
    cutover --> verifying
    verifying --> active: 端到端通过
    verifying --> degraded: 切流失败但回退源可用
    degraded --> rolling_back: 自动/手动回退
    failed --> rolling_back: 用户回退
    rolling_back --> rolled_back
    active --> degraded: 守护发现异常
    active --> applying: 重新配置
    rolled_back --> planned: 重新预检
```

状态说明：



| 状态                   | 含义                        | 用户可见                     |
| -------------------- | ------------------------- | ------------------------ |
| `draft`              | 已保存配置，未预检                 | 显示 “待配置”                 |
| `preflight_failed`   | 预检有阻断项                    | 显示阻断原因和修复指引              |
| `planned`            | 已生成变更计划                   | 显示计划、风险、确认按钮             |
| `applying`           | 正在执行                      | 显示阶段进度                   |
| `waiting_activation` | 等待 Custom Hostname/SSL 激活 | 显示 Cloudflare 当前状态、已等待时长 |
| `active`             | 链路已生效                     | 显示绿色状态、验证结果              |
| `degraded`           | 链路部分可用（回退源仍可用）            | 显示黄色状态、失败层、回退按钮          |
| `failed`             | 配置失败，未切流或已回退              | 显示红色状态、错误详情              |
| `rolled_back`        | 已回滚到变更前                   | 显示回滚结果                   |

### 4.6 幂等与断点续跑

每个阶段执行前都重新读取 Cloudflare 当前状态，按 “目标状态” 而不是 “操作序列” 判断：



* 回退源记录已存在且目标正确 → 跳过；

* Fallback Origin 已 `active` 且 origin 一致 → 跳过；

* Custom Hostname 已存在且 `active` → 跳过创建，只检查 SSL；

* TXT 已存在且值一致 → 跳过；

* 访问域名已经指向目标 → 跳过 cutover。

任务状态持久化到 `data/saas_state.json`。进程重启后：



* `applying` / `waiting_activation` 标记为 `interrupted`；

* 用户可选择 “继续”（从当前阶段幂等重跑）或 “回退”；

* 不自动删除任何资源，不自动执行 cutover。

### 4.7 回滚策略

回滚优先级从高到低：



1. **先恢复访问域名**：把 `oes.777171.xyz` CNAME 改回 `oes.e11.de5.net`（回退源），确保流量可用；

2. 恢复加速入口记录到变更前；

3. 恢复回退源记录到变更前；

4. 恢复 Fallback Origin 到变更前；

5. 恢复 TXT 记录；

6. 恢复 Tunnel ingress（仅当本次修改过）；

7. **不默认删除 Custom Hostname**：删除会撤销证书，可能影响其他仍在使用的主机名；只有用户显式勾选 “同时删除本次创建的自定义主机名” 才执行。

回滚后执行一次 “回退源链路验证”，确认 `oes.777171.xyz → oes.e11.de5.net → cfargotunnel → Tunnel` 可用。



***

## 5. 配置与数据模型

### 5.1 `SaasConfig`

在 `src/config/schema.rs` 新增：



```
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SaasConfig {
    /// 总开关，默认关闭，避免升级后自动改线上配置。
    pub enabled: bool,

    /// SaaS 加速域名 Zone（必须已启用 Cloudflare for SaaS）。
    pub saas_zone_id: String,
    pub saas_zone_name: String,

    /// 客户访问域名所在 Zone。
    pub customer_zone_id: String,
    pub customer_zone_name: String,

    /// 复用的 Tunnel ID。
    pub tunnel_id: String,
    pub tunnel_name: String,

    /// Tunnel 公网主机名，例如 oes.777171.xyz。
    pub public_hostname: String,

    /// 回退源主机名，必须位于 saas_zone 下，例如 oes.e11.de5.net。
    pub fallback_origin: String,

    /// 加速入口主机名，必须位于 saas_zone 下，例如 js.e11.de5.net。
    pub acceleration_hostname: String,

    /// cname | a
    pub acceleration_mode: String,

    /// CNAME 模式的优选域名，例如 www.visa.cn。
    pub preferred_target: String,

    /// A 模式的优选 IP；为空时从测速结果取。
    pub preferred_ips: Vec<String>,

    /// A 模式关联的测速源域名 ID（复用现有 DomainConfig）。
    pub source_domain_id: Option<String>,

    /// A 模式写入的 A 记录数量。
    pub record_count: usize,

    /// 加速入口 TTL，建议 60～300。
    pub ttl: u32,

    /// txt | http
    pub ssl_method: String,

    /// 是否允许自动补全 Tunnel ingress（默认 false）。
    pub allow_ingress_write: bool,

    /// 端到端验证路径与期望状态码。
    pub verify_path: String,
    pub verify_expect_status: u16,
    pub verify_body_contains: Option<String>,

    /// 等待 Custom Hostname / SSL 激活的最长秒数。
    pub activation_timeout_secs: u64,

    /// 定时刷新加速入口。
    pub auto_refresh: bool,
    pub refresh_cron: String,

    /// 切流验证失败时自动回退到回退源。
    pub rollback_on_failure: bool,

    /// P1：跨账号可选 Token（AES 加密）。
    pub saas_api_token_enc: String,
    pub customer_api_token_enc: String,

    /// 运行时状态，只读展示，由服务写回。
    pub last_state: String,
    pub last_verified_at: Option<DateTime<Utc>>,
    pub last_refresh_at: Option<DateTime<Utc>>,
}
```

默认值建议：



```
impl Default for SaasConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            saas_zone_id: String::new(),
            saas_zone_name: String::new(),
            customer_zone_id: String::new(),
            customer_zone_name: String::new(),
            tunnel_id: String::new(),
            tunnel_name: String::new(),
            public_hostname: String::new(),
            fallback_origin: String::new(),
            acceleration_hostname: String::new(),
            acceleration_mode: "cname".to_string(),
            preferred_target: String::new(),
            preferred_ips: Vec::new(),
            source_domain_id: None,
            record_count: 2,
            ttl: 300,
            ssl_method: "txt".to_string(),
            allow_ingress_write: false,
            verify_path: "/".to_string(),
            verify_expect_status: 200,
            verify_body_contains: None,
            activation_timeout_secs: 600,
            auto_refresh: true,
            refresh_cron: "0 55 */6 * * *".to_string(),
            rollback_on_failure: true,
            saas_api_token_enc: String::new(),
            customer_api_token_enc: String::new(),
            last_state: "draft".to_string(),
            last_verified_at: None,
            last_refresh_at: None,
        }
    }
}
```

在 `AppConfig` 中新增：



```
pub saas: SaasConfig,
```

### 5.2 配置示例



```
{
  "saas": {
    "enabled": true,
    "saas_zone_id": "023e105f4ecef8ad9ca31a8372d0c353",
    "saas_zone_name": "e11.de5.net",
    "customer_zone_id": "b1f2c3d4e5f6a7b8c9d0e1f2a3b4c5d6",
    "customer_zone_name": "777171.xyz",
    "tunnel_id": "6ff42ae2-765d-4adf-8112-31c55c1551ef",
    "tunnel_name": "fnos-tunnel",
    "public_hostname": "oes.777171.xyz",
    "fallback_origin": "oes.e11.de5.net",
    "acceleration_hostname": "js.e11.de5.net",
    "acceleration_mode": "cname",
    "preferred_target": "www.visa.cn",
    "preferred_ips": [],
    "source_domain_id": null,
    "record_count": 2,
    "ttl": 300,
    "ssl_method": "txt",
    "allow_ingress_write": false,
    "verify_path": "/",
    "verify_expect_status": 200,
    "verify_body_contains": null,
    "activation_timeout_secs": 600,
    "auto_refresh": true,
    "refresh_cron": "0 55 */6 * * *",
    "rollback_on_failure": true,
    "saas_api_token_enc": "",
    "customer_api_token_enc": "",
    "last_state": "draft",
    "last_verified_at": null,
    "last_refresh_at": null
  }
}
```

### 5.3 运行时状态

`data/saas_state.json`：



```
{
  "phase": "active",
  "job_id": "20261207T101500-a1b2c3",
  "resources": {
    "custom_hostname_id": "24c8c68e-bec2-49b6-868e-f06373780630",
    "fallback_origin": "oes.e11.de5.net",
    "fallback_record_id": "record-id",
    "customer_record_id": "record-id",
    "acceleration_record_ids": ["record-id-1", "record-id-2"],
    "validation_record_ids": ["record-id-3"]
  },
  "last_plan_hash": "sha256:...",
  "last_verified_at": "2026-12-07T10:20:00Z",
  "last_refresh_at": "2026-12-07T10:55:00Z",
  "interrupted": false,
  "last_error": null
}
```

`data/saas_history.json`：最近 100 条 `SaasChange`，包含 before/after 快照、步骤结果、操作人、触发来源、耗时、错误。

### 5.4 配置迁移



* `CONFIG_VERSION` 提升到 `1.1.0`（若 `tunnel_dns` 先用该版本，则本需求用 `1.2.0`）；

* `SaasConfig` 使用 `#[serde(default)]`，旧配置加载后自动得到默认值；

* 启动时如果 `version` 较旧，只补字段并原子写回，不改任何现有 DNS/Tunnel 配置；

* `config/config.default.json` 增加 `saas` 段；

* 敏感字段 `saas_api_token_enc` / `customer_api_token_enc` 复用 `SecretCrypto`，写入前加密，读取时解密，接口不回显密文。



***

## 6. 后端实现需求

### 6.1 模块划分

建议新增：



```
src/saas/
├── mod.rs          # SaasService：状态机、编排、对外接口
├── types.rs        # SaasInput / SaasPlan / SaasJob / SaasStatus / SaasVerification
├── client.rs       # CfClient 的 Custom Hostnames / Fallback Origin 扩展
├── preflight.rs    # 只读预检
├── planner.rs      # 变更计划与 plan_hash
├── apply.rs        # 分阶段执行、幂等、断点续跑
├── verify.rs       # DNS / TLS / HTTP / Tunnel 端到端验证
├── history.rs      # SaasChange 审计、快照、回滚
└── refresh.rs      # 定时刷新加速入口
```

`src/cloudflare_dns/client.rs` 的 `send` 改为 `pub(crate)`，让 `src/saas/client.rs` 可以写 `impl CfClient`，复用统一的 envelope 解析和错误映射。

`SaasService` 内部按需构造 `CfClient`：同账号复用 `cloudflare.api_token_enc`；跨账号时，SaaS Zone 使用 `saas_api_token_enc`，客户 Zone 使用 `customer_api_token_enc`。DNS 写入优先走 `DnsService::update_records_exact`，以便复用现有审计、重试和回滚。

### 6.2 `CfClient` 扩展

#### 6.2.1 通用 DNS 记录

现有 A 接口保留，新增：



```
pub async fn list_records(
    &self,
    zone_id: &str,
    record_type: Option<&str>,
    name: Option<&str>,
) -> AppResult<Vec<CfRecord>>;

pub async fn create_record(
    &self,
    zone_id: &str,
    record_type: &str,
    name: &str,
    content: &str,
    proxied: bool,
    ttl: u32,
    comment: Option<&str>,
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

pub async fn delete_record(
    &self,
    zone_id: &str,
    record_id: &str,
) -> AppResult<()>;
```

要求：



* `record_type` 支持 `A`、`AAAA`、`CNAME`、`TXT`；

* `list_records` 支持按 type/name 过滤，自动翻页；

* `CfRecord` 增加 `comment: Option<String>`，便于识别 `managed by flux_tunnel`；

* TXT 记录不要发送 `proxied` 字段（或按 API 要求传 `false`）；`proxied` 只对 A/AAAA/CNAME 有意义；

* 写操作保留 Cloudflare 原始错误信息，供 UI 展示；

* 遇到 404 时返回 “记录不存在”，不要当成 500。

#### 6.2.2 Custom Hostnames



```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfCustomHostname {
    pub id: String,
    pub hostname: String,
    pub status: String,
    #[serde(default)]
    pub verification_errors: Vec<String>,
    #[serde(default)]
    pub ownership_verification: Option<CfOwnershipVerification>,
    #[serde(default)]
    pub ownership_verification_http: Option<CfOwnershipVerificationHttp>,
    #[serde(default)]
    pub ssl: Option<CfCustomHostnameSsl>,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfCustomHostnameSsl {
    pub status: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub validation_errors: Vec<CfValidationError>,
    #[serde(default)]
    pub validation_records: Vec<CfValidationRecord>,
    #[serde(default)]
    pub dcv_delegation_records: Vec<CfValidationRecord>,
    pub expires_on: Option<DateTime<Utc>>,
}
```

方法：



```
pub async fn list_custom_hostnames(
    &self,
    zone_id: &str,
    hostname: Option<&str>,
) -> AppResult<Vec<CfCustomHostname>>;

pub async fn get_custom_hostname(
    &self,
    zone_id: &str,
    id: &str,
) -> AppResult<CfCustomHostname>;

pub async fn create_custom_hostname(
    &self,
    zone_id: &str,
    hostname: &str,
    ssl_method: &str,
    settings: Option<Value>,
) -> AppResult<CfCustomHostname>;

pub async fn patch_custom_hostname(
    &self,
    zone_id: &str,
    id: &str,
    ssl_method: &str,
    settings: Option<Value>,
) -> AppResult<CfCustomHostname>;

pub async fn delete_custom_hostname(
    &self,
    zone_id: &str,
    id: &str,
) -> AppResult<()>;
```

创建请求体示例：



```
{
  "hostname": "oes.777171.xyz",
  "ssl": {
    "method": "txt",
    "type": "dv",
    "settings": {
      "http2": "on",
      "tls_1_3": "on",
      "min_tls_version": "1.2"
    }
  }
}
```

`list_custom_hostnames` 优先使用 `hostname` 查询参数；如果当前 API 版本不支持，分页拉取后本地精确匹配。创建响应可能不包含 `ssl.validation_records`，以详情接口为准。

#### 6.2.3 Fallback Origin



```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfFallbackOrigin {
    pub origin: String,
    pub status: String,
    #[serde(default)]
    pub errors: Vec<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

pub async fn get_fallback_origin(&self, zone_id: &str) -> AppResult<Option<CfFallbackOrigin>>;
pub async fn update_fallback_origin(&self, zone_id: &str, origin: &str) -> AppResult<CfFallbackOrigin>;
```

#### 6.2.4 Tunnel 配置写入



```
pub async fn update_tunnel_configuration(
    &self,
    account_id: &str,
    tunnel_id: &str,
    config: Value,
) -> AppResult<Value>;
```

要求：



* 追加新 ingress 规则时，必须保留原规则顺序；

* catch-all（`service: http_status:404`）必须在最后；

* 写入前保存原配置快照；

* 只允许在 `allow_ingress_write=true` 时调用。

### 6.3 `SaasService` 接口



```
pub struct SaasService {
    config: ConfigManager,
    logs: Arc<LogStore>,
    dns: Arc<DnsService>,
    speedtest: Arc<SpeedtestService>,
    tunnel: Arc<TunnelManager>,
    alerts: Arc<AlertDispatcher>,
    http: reqwest::Client,
    state_path: PathBuf,
    history_path: PathBuf,
    job: RwLock<Option<SaasJob>>,
    lock: AsyncMutex<()>,
}

impl SaasService {
    pub async fn new(
        config: ConfigManager,
        logs: Arc<LogStore>,
        dns: Arc<DnsService>,
        speedtest: Arc<SpeedtestService>,
        tunnel: Arc<TunnelManager>,
        alerts: Arc<AlertDispatcher>,
    ) -> Arc<Self>;

    pub async fn preflight(&self, input: &SaasInput) -> AppResult<SaasPreflight>;
    pub async fn plan(&self, input: &SaasInput) -> AppResult<SaasPlan>;
    pub async fn apply(&self, input: &SaasInput, operator: &str) -> AppResult<String>;
    pub async fn status(&self) -> AppResult<SaasStatus>;
    pub async fn verify(&self, deep: bool) -> AppResult<SaasVerification>;
    pub async fn refresh(&self, trigger: &str) -> AppResult<SaasRefreshResult>;
    pub async fn rollback(&self, change_id: &str, operator: &str) -> AppResult<String>;
    pub async fn history(&self, limit: usize) -> AppResult<Vec<SaasChange>>;
    pub async fn diagnostics(&self) -> AppResult<Value>;
    pub async fn job(&self, id: &str) -> Option<SaasJob>;
    pub async fn cancel(&self, id: &str) -> AppResult<()>;
}
```

#### 6.3.1 核心 DTO



```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasInput {
    pub saas_zone_id: String,
    pub customer_zone_id: String,
    pub tunnel_id: String,
    pub public_hostname: String,
    pub fallback_origin: String,
    pub acceleration_hostname: String,
    pub acceleration_mode: String,
    pub preferred_target: String,
    pub preferred_ips: Vec<String>,
    pub source_domain_id: Option<String>,
    pub record_count: usize,
    pub ttl: u32,
    pub ssl_method: String,
    pub allow_ingress_write: bool,
    pub verify_path: String,
    pub verify_expect_status: u16,
    pub verify_body_contains: Option<String>,
}
```

> `SaasInput`
>
>  只包含向导动态字段；
>
> `activation_timeout_secs`
>
> 、
>
> `auto_refresh`
>
> 、
>
> `refresh_cron`
>
> 、
>
> `rollback_on_failure`
>
>  等从已保存的 
>
> `SaasConfig`
>
>  读取，避免每次 apply 重复传。



```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasJob {
    pub id: String,
    pub kind: String,       // provision / verify / refresh / rollback
    pub status: String,     // queued / running / success / failed / degraded / cancelled
    pub phase: String,
    pub progress: u8,
    pub steps: Vec<SaasStep>,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasStep {
    pub id: String,
    pub title: String,
    pub status: String,     // pending / running / success / failed / skipped
    pub message: String,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}
```



```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasPreflight {
    pub ok: bool,
    pub blocking: Vec<SaasIssue>,
    pub warnings: Vec<SaasIssue>,
    pub facts: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaasIssue {
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
}
```

### 6.4 预检（Preflight）

预检只读，不写任何 Cloudflare 资源。检查项：



| 检查                      | 方法                                            | 级别      | 失败提示                                                   |
| ----------------------- | --------------------------------------------- | ------- | ------------------------------------------------------ |
| Token 有效                | `GET /user/tokens/verify`                     | 阻断      | Token 无效或已过期                                           |
| SaaS Zone 存在且 active    | `GET /zones?name=`                            | 阻断      | Zone 不存在 / 未激活                                         |
| SaaS Zone 为 Full setup  | `zone.type`                                   | 警告      | Partial/CNAME 接入可能不支持 Custom Hostnames，建议改用 Full setup |
| 客户 Zone 存在且 active      | `GET /zones?name=`                            | 阻断      | Zone 不存在 / 未激活                                         |
| 两个 Zone 已同步到本地          | `cfg.cloudflare.zones`                        | 阻断      | 先到 “DNS 更新” 页同步 Zone 列表                                |
| SaaS Zone ≠ 客户 Zone     | 本地校验                                          | 阻断      | 两个 Zone 不能相同                                           |
| Cloudflare for SaaS 已启用 | `GET /zones/{id}/custom_hostnames?per_page=1` | 阻断      | 请在 SSL/TLS → Custom Hostnames 启用                       |
| Custom Hostname 配额      | `result_info.total_count`                     | 警告      | 接近套餐上限                                                 |
| Tunnel 存在               | `GET /accounts/{id}/cfd_tunnel/{tunnel_id}`   | 阻断      | Tunnel 不存在 / Token 权限不足                                |
| Tunnel 健康               | `TunnelManager::status()`                     | 警告      | Tunnel 未运行，配置后无法访问                                     |
| 公网主机名在 ingress 中        | `GET tunnel configurations`                   | 阻断 / 警告 | 先添加 Public Hostname，或开启自动补全                            |
| 公网主机名属于客户 Zone          | 本地后缀校验                                        | 阻断      | 主机名与客户 Zone 不匹配                                        |
| 回退源在 SaaS Zone 下        | 本地后缀校验                                        | 阻断      | 回退源必须是 SaaS Zone 的子域                                   |
| 加速入口在 SaaS Zone 下       | 本地后缀校验                                        | 阻断      | 加速入口必须是 SaaS Zone 的子域                                  |
| 三个主机名互不冲突               | 本地校验                                          | 阻断      | 不能相同 / 互为前缀                                            |
| 现有回退源记录                 | `list_records(CNAME, fallback_origin)`        | 信息      | 记录不存在则创建；存在但目标不同则更新                                    |
| 现有加速入口记录                | `list_records(None, acceleration_hostname)`   | 信息      | CNAME/A 冲突则计划替换                                        |
| 现有访问域名记录                | `list_records(None, public_hostname)`         | 信息      | 保存原值用于回滚                                               |
| 优选目标解析                  | DoH A 查询 + `is_cloudflare_ip`                 | 警告 / 阻断 | 未解析到 Cloudflare IPv4，优选可能无效                            |
| 优选 IP 合法性               | `IpAddr` + CF CIDR                            | 阻断      | 存在非 Cloudflare IP                                      |
| CAA 记录                  | `list_records(CAA, customer_zone)`            | 警告      | CAA 可能阻止证书签发，展示现有值                                     |
| 已有 Custom Hostname      | `list_custom_hostnames(hostname)`             | 信息      | 已激活则复用；pending 则继续等待                                   |
| 已有 Fallback Origin      | `get_fallback_origin`                         | 信息      | 已激活且一致则跳过                                              |
| 写入权限                    | 读取接口 + 权限清单                                   | 警告      | 写入阶段可能 403，展示所需权限                                      |

预检返回：



```
{
  "ok": false,
  "blocking": [
    {
      "code": "saas_not_enabled",
      "message": "SaaS Zone 尚未启用 Cloudflare for SaaS",
      "hint": "Cloudflare 控制台 → SSL/TLS → Custom Hostnames → 启用"
    }
  ],
  "warnings": [
    {
      "code": "preferred_target_not_cf",
      "message": "www.visa.cn 未解析到 Cloudflare IPv4，优选可能无效"
    }
  ],
  "facts": {
    "saas_zone": { "id": "...", "name": "e11.de5.net", "status": "active" },
    "customer_zone": { "id": "...", "name": "777171.xyz", "status": "active" },
    "tunnel": { "id": "...", "name": "fnos-tunnel", "status": "healthy", "config_src": "cloudflare" },
    "ingress": [
      { "hostname": "oes.777171.xyz", "service": "http://127.0.0.1:8080" }
    ],
    "existing": {
      "custom_hostname": null,
      "fallback_origin": null,
      "records": []
    }
  }
}
```

### 6.5 计划（Plan）

`plan` 在预检通过后生成，不写入。每个操作包含：



```
pub struct SaasPlanStep {
    pub id: String,
    pub title: String,
    pub resource_type: String, // dns_record / custom_hostname / fallback_origin / tunnel_ingress
    pub action: String,        // create / update / delete / skip
    pub risk: String,          // low / medium / high
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub depends_on: Vec<String>,
    pub message: String,
}
```

计划示例：



```
{
  "ok": true,
  "plan_hash": "sha256:9f2c...",
  "steps": [
    {
      "id": "fallback_record",
      "title": "写入回退源 DNS",
      "resource_type": "dns_record",
      "action": "create",
      "risk": "medium",
      "after": {
        "type": "CNAME",
        "name": "oes.e11.de5.net",
        "content": "6ff42ae2-765d-4adf-8112-31c55c1551ef.cfargotunnel.com",
        "proxied": true,
        "ttl": 1
      },
      "message": "回退源必须保持 Proxied"
    },
    {
      "id": "fallback_origin",
      "title": "设置 SaaS 回退源",
      "resource_type": "fallback_origin",
      "action": "update",
      "risk": "medium",
      "after": { "origin": "oes.e11.de5.net" },
      "depends_on": ["fallback_record"]
    },
    {
      "id": "custom_hostname",
      "title": "创建自定义主机名",
      "resource_type": "custom_hostname",
      "action": "create",
      "risk": "medium",
      "after": { "hostname": "oes.777171.xyz", "ssl_method": "txt" }
    },
    {
      "id": "validation_txt",
      "title": "写入验证 TXT",
      "resource_type": "dns_record",
      "action": "create",
      "risk": "low",
      "depends_on": ["custom_hostname"]
    },
    {
      "id": "acceleration_record",
      "title": "写入加速入口",
      "resource_type": "dns_record",
      "action": "create",
      "risk": "low",
      "after": {
        "type": "CNAME",
        "name": "js.e11.de5.net",
        "content": "www.visa.cn",
        "proxied": false,
        "ttl": 300
      }
    },
    {
      "id": "validation_cutover",
      "title": "验证阶段：访问域名指向回退源",
      "resource_type": "dns_record",
      "action": "update",
      "risk": "medium",
      "after": {
        "type": "CNAME",
        "name": "oes.777171.xyz",
        "content": "oes.e11.de5.net",
        "proxied": false
      }
    },
    {
      "id": "acceleration_cutover",
      "title": "加速阶段：访问域名指向优选入口",
      "resource_type": "dns_record",
      "action": "update",
      "risk": "high",
      "after": {
        "type": "CNAME",
        "name": "oes.777171.xyz",
        "content": "js.e11.de5.net",
        "proxied": false
      }
    }
  ]
}
```

`plan_hash` 为步骤列表的规范化 JSON 的 SHA-256。`apply` 请求必须带上 `plan_hash`；如果重新计算不一致，返回 `plan_changed`，要求用户重新确认。

`plan` 阶段必须把动态输入固化：CNAME 模式的 `preferred_target` 固定；A 模式的候选 IP 列表固定到 `preferred_ips`。`apply` 只使用计划中的值，不重新测速或重新解析，避免 `plan_hash` 与实际执行不一致。用户要更换优选目标，必须重新生成计划。

### 6.6 执行（Apply）

`apply` 返回 `202 Accepted` + `job_id`，由后台 `tokio::spawn` 执行，避免 HTTP 请求等待证书签发。

`apply` 开始时先把 `SaasInput` 合并进 `SaasConfig` 并原子写回（`enabled=true`），再启动任务。失败时保留配置和运行时状态，方便用户 “继续” 或 “回滚”，不把配置回退成空值。

执行顺序：



```
1. re-preflight
2. snapshot（保存所有 before 快照）
3. ensure_tunnel_ingress（可选）
4. ensure_fallback_record
5. ensure_fallback_origin（轮询 active）
6. ensure_acceleration_record
7. ensure_customer_validation_record（访问域名 → 回退源）
8. ensure_custom_hostname（创建/复用）
9. write_validation_records（TXT）
10. wait_activation（hostname=active && ssl=active）
11. cutover（访问域名 → 加速入口）
12. verify（端到端）
13. finalize / auto-rollback
```

#### 6.6.1 `ensure_fallback_record`



* 查询 `CNAME` + `fallback_origin`；

* 不存在：创建 `CNAME <tunnel_id>.cfargotunnel.com`，`proxied=true`，`ttl=1`（Auto）；

* 存在且 target 不同：`PATCH` 到正确 target；

* 存在但 `proxied=false`：`PATCH` 为 `proxied=true`；

* 存在其他类型（A/AAAA）：按计划删除或拒绝（需要确认）。

#### 6.6.2 `ensure_fallback_origin`



* `GET /zones/{saas_zone_id}/custom_hostnames/fallback_origin`；

* 不存在或 origin 不同：`PUT`，body `{ "origin": "oes.e11.de5.net" }`；

* 轮询 `status == "active"`，每 5 秒一次，最多 5 分钟；

* 如果返回 `errors` 包含 `Origin should be a proxied A/AAAA/CNAME dns record`，直接失败并提示修回退源记录；

* 如果 `status=pending_deployment`，继续等待；`deployment_timed_out` 失败。

#### 6.6.3 `ensure_acceleration_record`

CNAME 模式：



* 查询 `CNAME` + `acceleration_hostname`；

* 不存在：创建 `CNAME preferred_target`，`proxied=false`，`ttl=config.ttl`；

* 存在且 target 不同：`PATCH`；

* 存在但 `proxied=true`：`PATCH` 为 `false`；

* 同名存在 A/AAAA：先删除（保存快照），再创建 CNAME。

A 模式：



* 获取 IP 列表：


  * `preferred_ips` 非空 → 使用；

  * 否则 `source_domain_id` + `speedtest.best_ips()`；

  * 仍为空 → 失败，提示先测速；

* 校验每个 IP 是 IPv4 且在 Cloudflare CIDR 内；

* 查询 `A` + `acceleration_hostname`；

* 按顺序 patch 已有记录、创建缺失记录、删除多余记录；

* 全部 `proxied=false`，TTL 使用配置值；

* 同名存在 CNAME：先删除 CNAME，再创建 A。

#### 6.6.4 `ensure_customer_validation_record`



* 查询 `public_hostname` 的所有记录；

* 目标：`CNAME public_hostname → fallback_origin`，`proxied=false`，TTL 300；

* 如果存在 Tunnel CNAME：保存原 target，`PATCH` 为回退源；

* 如果存在 A/AAAA：保存并删除，创建 CNAME；

* 如果已经指向回退源：跳过；

* 注意：这一步会把访问域名的入口从 Tunnel 切到 SaaS 回退源，属于中等风险；但回退源本身仍然指向 Tunnel，所以链路可用。

#### 6.6.5 `ensure_custom_hostname`



* 查询 `GET /zones/{saas_zone_id}/custom_hostnames?hostname=oes.777171.xyz`；

* 不存在：`POST`，`ssl.method = config.ssl_method`，`ssl.type = "dv"`，`ssl.settings = {http2: "on", tls_1_3: "on", min_tls_version: "1.2"}`；

* 存在：


  * `status=active` 且 `ssl.status=active` → 复用，跳过；

  * `status=pending` → 复用，继续等待；

  * `ssl.method` 与配置不同 → `PATCH` 修改；

  * `verification_errors` 非空 → 记录错误，继续尝试写 TXT；如果错误是 O2O，按 6.10 处理；

* 保存 `custom_hostname_id` 到状态文件。

#### 6.6.6 `write_validation_records`

从 Custom Hostname 响应中提取：



* `ownership_verification`：`{ type: "txt", name, value }`；

* `ssl.validation_records[]`：`{ txt_name, txt_value }`；

* `ssl.dcv_delegation_records[]`：`{ cname, cname_target }`（如果使用 DCV Delegation）。

对每条 TXT：



* 查询 `TXT` + `name`；

* 不存在：创建 `TXT name value`，`proxied=false`，TTL 300；

* 存在但值不同：`PATCH`；

* 存在且值相同：跳过；

* 记录 ID 到状态文件，回滚时恢复。

注意：



* 创建 Custom Hostname 的 POST 响应可能不包含 `ssl.validation_records`，必须以 `GET /custom_hostnames/{id}` 详情为准；`wait_activation` 每轮补写新出现的记录；

* TXT 名称可能在客户 Zone，也可能在 SaaS Zone；按名称后缀匹配 `cfg.cloudflare.zones`，选择正确的 Zone；

* 如果找不到匹配 Zone，提示用户手工添加；

* TXT 值不是密钥，但 UI 只展示前后各 4 位，避免截图泄露过多信息。

#### 6.6.7 `wait_activation`

每 5 秒轮询一次：



```
GET /zones/{saas_zone_id}/custom_hostnames/{id}
```

判定：



* `status == "active"` 且 `ssl.status == "active"` → 通过；

* `status == "active"` 但 `ssl.status` 为 `pending_validation` / `pending_issuance` / `pending_deployment` → 继续等待；

* `ssl.status` 为 `validation_timed_out` / `issuance_timed_out` / `deployment_timed_out` → 失败，展示 `ssl.validation_errors`；

* `status` 为 `blocked` / `deleted` / `moved` → 失败；

* 超过 `activation_timeout_secs` → 失败，展示最后状态和建议。

每一轮轮询都重新检查 `ownership_verification` / `ssl.validation_records` / `ssl.dcv_delegation_records` 是否出现新记录；如果出现且尚未写入，立即补写 TXT/CNAME 并继续等待。证书 DCV 记录可能在主机名验证通过后才生成，不能只在创建时写一次。

前端进度条显示：



```
主机名：pending → active
证书：pending_validation → pending_issuance → pending_deployment → active
已等待：02:15 / 10:00
```

#### 6.6.8 `cutover`

前置条件：



* `custom_hostname.status == active`；

* `custom_hostname.ssl.status == active`；

* `acceleration_hostname` 解析到至少一个 Cloudflare IPv4；

* 回退源链路验证通过（`public_hostname → fallback_origin → cfargotunnel`）。

执行：



* `PATCH public_hostname` 的 CNAME 为 `acceleration_hostname`，`proxied=false`，TTL 300；

* 等待 DNS 生效：用多个 DoH 解析器查询，最多 5 分钟；

* 进入 `verify`。

如果 `cutover` 失败：



* 立即 `PATCH` 回 `fallback_origin`；

* 标记 `degraded`；

* 告警 `saas_cutover_failed`；

* 保留 Custom Hostname 和回退源，方便下次重试。

> **不要点 Cloudflare 的 “修复 DNS” 按钮**
> 切到 SaaS 链路后，Cloudflare Zero Trust 的 Public Hostname 页面可能提示 “DNS 记录未代理” 或 “与 Tunnel 不匹配”。这是预期现象：Tunnel ingress 仍在，入口由 SaaS 回退源接管。如果点击 Cloudflare 的 “修复 DNS”，它会把 
>
> `public_hostname`
>
>  改回 
>
> `CNAME <tunnel_id>.cfargotunnel.com`
>
> ，优选入口立即失效。前端应在状态页明确提示这一点。

#### 6.6.9 `verify`

见 6.7。

#### 6.6.10 `finalize`



* 保存 `last_state=active`、`last_verified_at`；

* 写入 `saas_history.json`；

* 记录日志 `saas` 分类；

* 调度器读取新的 `refresh_cron`；

* 如果 `auto_refresh=true`，下一次 Cron 自动刷新加速入口。

#### 6.6.11 记录写入的边界规则

这些规则决定 “一键配置” 是否安全，必须在 `update_records_exact` 和 SaaS 各阶段中落实：



1. **TXT 使用 ensure 语义，不使用 exact 语义**

   同一个 `_cf-custom-hostname` 或 `_acme-challenge` 名称下可能同时存在多条 TXT（不同验证值、不同 CA）。只确保本次需要的值存在，不删除其他 TXT 记录。

2. **A 记录只管理本工具创建的记录**

   A 模式刷新时，只 patch/delete 带 `comment = "managed by flux_tunnel"` 或在上次快照中的记录；用户手工添加的其他 A 记录保留，并在状态页提示 “存在未托管记录”。

3. **CNAME 与同名其他记录互斥**

   创建 CNAME 前，检查 `public_hostname` / `acceleration_hostname` 下是否存在 A、AAAA、MX、TXT 等其他记录。CNAME 不能与它们共存；计划中必须列出将删除的记录，并要求用户确认。只处理 A/AAAA/CNAME，不动 `_cf-custom-hostname`、`_acme-challenge`、MX、SPF 等无关记录。

4. **通配符记录只提示，不自动删除**

   如果 SaaS Zone 或客户 Zone 存在 `*.e11.de5.net`、`*.777171.xyz` 等通配符记录，可能与显式记录冲突。预检给出警告，让用户确认显式记录优先级；工具不自动删除通配符。

5. **TTL 与代理状态分离**

   `proxied` 只对 A/AAAA/CNAME 有意义；TXT 记录始终按 DNS only 处理。不要因为 TXT 的 `proxied=false` 而误判为配置错误。

6. **所有删除先快照**

   任何 delete 操作前保存完整记录（id、type、name、content、proxied、ttl、comment），回滚时按快照恢复；无法恢复的记录在回滚报告中列出。

### 6.7 端到端验证（Verify）



```
pub struct SaasVerification {
    pub ok: bool,
    pub checked_at: DateTime<Utc>,
    pub dns: DnsVerification,
    pub tls: TlsVerification,
    pub http: HttpVerification,
    pub cloudflare: CloudflareVerification,
    pub tunnel: TunnelVerification,
    pub errors: Vec<String>,
}
```

#### 6.7.1 DNS 验证



* 解析 `public_hostname` 的 CNAME 链，确认最终指向 `acceleration_hostname`（加速阶段）或 `fallback_origin`（验证阶段）；

* 解析 `acceleration_hostname` 的 A 记录，确认与期望一致（CNAME 模式比对 target 的 A；A 模式比对配置的 IP 集合）；

* 至少查询 3 个 DoH（AliDNS、Cloudflare、Google），2 个以上一致才判定通过；

* 如果解析未生效，每 5 秒重试，最多 5 分钟；

* 记录 TTL、解析耗时、实际 IP 列表。

#### 6.7.2 TLS / HTTP 验证

使用 `reqwest::ClientBuilder::resolve` 把 `public_hostname` 固定到解析出的 IP，保持 SNI/Host 为 `public_hostname`：



```
let client = reqwest::Client::builder()
    .resolve("oes.777171.xyz", SocketAddr::from((ip, 443)))
    .redirect(reqwest::redirect::Policy::none())
    .timeout(Duration::from_secs(15))
    .build()?;

let resp = client
    .get(format!("https://oes.777171.xyz{}", verify_path))
    .send()
    .await?;
```

判定：



* TLS 握手成功（证书校验通过）；

* HTTP 状态码等于 `verify_expect_status`，或属于配置的可接受集合；

* 如果配置了 `verify_body_contains`，响应体必须包含该字符串；

* 记录状态码、TTFB、总耗时、`server`、`cf-ray`、响应体前 256 字节（脱敏）；

* 对每个解析出的 IP 都测一次，至少一个通过；全部失败则判失败。

> P0 不解析证书 SAN / 到期时间，以 “TLS 握手成功 + 证书校验通过” 作为验收；P1 可增加证书详情展示。

#### 6.7.3 Cloudflare 侧验证



* Custom Hostname：`status=active`，`ssl.status=active`；

* Fallback Origin：`status=active`，`origin=fallback_origin`；

* DNS 记录：类型、content、proxied 与期望一致；

* 如果 `ssl.expires_on` 在 30 天内，发出 “证书即将到期” 警告。

#### 6.7.4 Tunnel 侧验证



* `TunnelManager::status()`：`running=true`、`healthy=true`、`connected_edges` 非空；

* 如果 `metrics_port > 0`，请求 `http://127.0.0.1:{metrics_port}/ready`，确认 `readyConnections > 0`；

* 如果 Tunnel 未运行，标记失败并提示先启动 Tunnel。

### 6.8 刷新（Refresh）

`refresh` 只更新加速入口，不动访问域名和 Custom Hostname：



* CNAME 模式：确保 `acceleration_hostname CNAME preferred_target`，`proxied=false`；

* A 模式：获取 `source_domain_id` 的 `best_ips()`，确保 `acceleration_hostname` 的 A 记录等于 Top N，`proxied=false`；

* 更新前保存旧记录；部分失败时恢复旧记录；

* 更新后验证 `acceleration_hostname` 解析；

* 不触发 Custom Hostname 重新验证，不影响已签发的证书；

* 记录 `SaasChange`（action=`refresh`），不写 `last_state` 为 `applying`。

刷新失败处理：



* 保留旧记录；

* 告警 `saas_refresh_failed`；

* 如果连续 3 次失败，状态标记 `degraded`，提示用户检查测速 / 优选目标。

### 6.9 回滚（Rollback）

`rollback(change_id)`：



1. 读取 `SaasChange` 的 `before` 快照；

2. 先恢复 `public_hostname` 的 CNAME 到 `fallback_origin`（或快照原值）；

3. 恢复 `acceleration_hostname` 的记录；

4. 恢复 `fallback_origin` 的记录；

5. 恢复 Fallback Origin 设置；

6. 恢复 TXT 记录；

7. 恢复 Tunnel ingress（仅当本次修改过且用户确认）；

8. 可选删除本次创建的 Custom Hostname（默认不删）；

9. 验证回退源链路；

10. 标记 `rolled_back`，写审计。

回滚失败：



* 不回滚已成功的步骤（避免来回抖动）；

* 标记 `rollback_failed`，展示失败步骤和当前状态；

* 提供诊断 JSON，提示用户手工处理。

### 6.10 错误映射



| Cloudflare 错误 / 现象                                            | 原因                             | 用户提示                                                                                      | 自动处理                  |
| ------------------------------------------------------------- | ------------------------------ | ----------------------------------------------------------------------------------------- | --------------------- |
| 401 / 403                                                     | Token 无效或权限不足                  | 检查 Token 是否包含 `Zone:Read`、`DNS:Edit`、`SSL and Certificates:Edit`、`Cloudflare Tunnel:Read` | 停止，展示权限清单             |
| `Unable to find zone`                                         | Zone ID 错误或 Token 不覆盖该 Zone    | 重新同步 Zone，确认 Token 作用域                                                                    | 停止                    |
| `DNS record already exists`                                   | 同名记录已存在                        | 复用并更新，不重复创建                                                                               | 查询后 PATCH             |
| `CNAME record is not allowed to coexist`                      | 同名存在 A/AAAA/TXT                | 计划中提示删除冲突记录                                                                               | 删除冲突记录（保存快照）          |
| `Origin should be a proxied A/AAAA/CNAME dns record`          | 回退源不是 Proxied                  | 把回退源改为 Proxied CNAME                                                                      | 自动修正后重试一次             |
| `The hostname is using Cloudflare and cannot be activated...` | O2O 预验证限制                      | 先指向 SaaS 回退源做实时验证，或使用非 Cloudflare 中间域名                                                    | 切到两阶段验证；仍失败则停止并给出手工方案 |
| `custom hostname does not CNAME to this zone`                 | 访问域名未指向 SaaS Zone              | 检查 `public_hostname` 的 CNAME                                                              | 自动修正为回退源              |
| `Fallback origin is not active`                               | 回退源未激活 / 记录错误                  | 检查回退源记录与目标                                                                                | 轮询；超时失败               |
| `CAA record ... prevents issuance`                            | 客户 Zone 的 CAA 不允许 CA           | 添加 / 调整 CAA 记录                                                                            | 停止，展示现有 CAA           |
| `custom hostname is already associated with another zone`     | 主机名已被其他 SaaS Zone 占用           | 更换主机名或删除旧 Custom Hostname                                                                 | 停止                    |
| 429 / rate limit                                              | API 限流                         | 稍后重试                                                                                      | 指数退避，最多 3 次           |
| `tunnel not found`                                            | Account ID/Tunnel ID/Token 不匹配 | 重新选择 Tunnel                                                                               | 停止                    |
| `ingress must have a catch-all rule`                          | 写入 ingress 时缺少兜底规则             | 保留 / 追加 `http_status:404`                                                                 | 自动补全后重试               |

### 6.11 并发、重试与限流



* `SaasService` 持有 `AsyncMutex<()>`，同一时间只允许一个 `apply` / `rollback`；

* `refresh` 与 `apply` 互斥；测速进行中允许 refresh 读取旧结果，但不触发新测速；

* 每个 Cloudflare API 调用最多重试 3 次，指数退避 500ms / 1s / 2s；

* 429 时读取 `Retry-After`，最多等待 30 秒；

* 轮询间隔 5 秒，避免触发限流；

* 单个 apply 总超时 20 分钟；超时后标记失败，保留现场，允许 “继续” 或 “回滚”。

### 6.12 日志与审计

新增日志分类 `saas`，记录：



* 预检结果（阻断 / 警告数量）；

* 计划生成（plan\_hash、步骤数）；

* 每个阶段的开始 / 结束 / 耗时；

* Cloudflare API 调用失败的状态码和错误信息（Token 脱敏）；

* Custom Hostname / SSL 状态变化；

* cutover 和 rollback 的操作人、时间、前后值；

* 验证结果（DNS/TLS/HTTP/Tunnel）。

审计文件 `data/saas_history.json` 保留最近 100 条；每条包含：



```
pub struct SaasChange {
    pub id: String,
    pub action: String,        // provision / refresh / rollback / verify
    pub status: String,        // success / failed / degraded / rolled_back
    pub phase: String,
    pub operator: String,
    pub trigger: String,       // manual / scheduler / guardian / rollback
    pub plan_hash: Option<String>,
    pub before: SaasSnapshot,
    pub after: SaasSnapshot,
    pub steps: Vec<SaasStepResult>,
    pub message: String,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}
```

`SaasSnapshot` 至少包含：



* `fallback_record`: `RecordSnapshot`；

* `customer_record`: `RecordSnapshot`；

* `acceleration_records`: `Vec<RecordSnapshot>`；

* `validation_records`: `Vec<RecordSnapshot>`；

* `custom_hostname`: `{ id, hostname, status, ssl_status, method }`；

* `fallback_origin`: `{ origin, status }`；

* `tunnel_ingress`: `Option<Value>`（仅当修改过）。

### 6.13 接线



* `src/main.rs`：创建 `SaasService`，注入 `AppState`；

* `src/web/mod.rs`：`AppState` 增加 `pub saas: Arc<SaasService>`；

* `src/web/router.rs`：注册 `/api/saas/*` 路由（放在 auth 中间件内）；

* `src/scheduler/mod.rs`：增加 `saas_job`，`ScheduleSnapshot` 增加 `saas_next`；

* `src/scheduler/guardian.rs`：增加 SaaS 链路检查；

* `src/config/loader.rs`：加载 / 保存 `saas` 配置，迁移旧版本；

* `static/index.html`：增加 `saas.js` 和导航项；

* `static/js/app.js`：`ROUTES` / `TITLES` 增加 `saas`；

* `static/js/api.js`：增加 `api.saas.*`。



***

## 7. API 接口规范

### 7.1 统一约定

沿用现有响应格式：



```
{
  "code": 0,
  "message": "success",
  "data": {}
}
```



* `code=0` 成功；非 0 失败；

* 所有接口都需要登录态（沿用 `auth_middleware`）；

* 所有写接口记录操作人和来源 IP；

* 长任务返回 `202` + `job_id`，前端轮询。

### 7.2 接口列表



| 方法   | 路径                           | 说明                            | 类型        |
| ---- | ---------------------------- | ----------------------------- | --------- |
| GET  | `/api/saas/config`           | 读取 SaaS 配置（Token 只返回是否已设置）    | 同步        |
| POST | `/api/saas/config`           | 保存 SaaS 配置（校验主机名 / Zone / 模式） | 同步        |
| POST | `/api/saas/preflight`        | 只读预检                          | 同步        |
| POST | `/api/saas/plan`             | 生成变更计划 + plan\_hash           | 同步        |
| POST | `/api/saas/apply`            | 开始一键配置                        | 异步        |
| GET  | `/api/saas/status`           | 当前链路状态；`?hostname=` 查看指定域名 | 同步        |
| GET  | `/api/saas/domains`          | 列出 Cloudflare 现有 SaaS 域名 | 同步        |
| GET  | `/api/saas/jobs/{id}`        | 任务进度                          | 同步        |
| POST | `/api/saas/jobs/{id}/cancel` | 取消任务（仅在阶段之间生效）                | 同步        |
| POST | `/api/saas/verify`           | 手动端到端验证                       | 异步 / 同步可选 |
| POST | `/api/saas/refresh`          | 手动刷新加速入口                      | 异步        |
| POST | `/api/saas/rollback`         | 回滚指定变更                        | 异步        |
| GET  | `/api/saas/history`          | 变更历史                          | 同步        |
| GET  | `/api/saas/diagnostics`      | 导出脱敏诊断 JSON                   | 同步        |

### 7.3 关键请求 / 响应

#### `POST /api/saas/preflight`

请求：



```
{
  "saas_zone_id": "023e105f4ecef8ad9ca31a8372d0c353",
  "customer_zone_id": "b1f2c3d4e5f6a7b8c9d0e1f2a3b4c5d6",
  "tunnel_id": "6ff42ae2-765d-4adf-8112-31c55c1551ef",
  "public_hostname": "oes.777171.xyz",
  "fallback_origin": "oes.e11.de5.net",
  "acceleration_hostname": "js.e11.de5.net",
  "acceleration_mode": "cname",
  "preferred_target": "www.visa.cn",
  "preferred_ips": [],
  "ssl_method": "txt",
  "allow_ingress_write": false,
  "verify_path": "/"
}
```

响应：见 6.4。

#### `POST /api/saas/plan`

请求同上，返回：



```
{
  "code": 0,
  "message": "success",
  "data": {
    "ok": true,
    "plan_hash": "sha256:9f2c...",
    "steps": [],
    "warnings": []
  }
}
```

#### `POST /api/saas/apply`

请求：



```
{
  "plan_hash": "sha256:9f2c...",
  "confirm_high_risk": true,
  "input": {
    "saas_zone_id": "...",
    "customer_zone_id": "...",
    "tunnel_id": "...",
    "public_hostname": "oes.777171.xyz",
    "fallback_origin": "oes.e11.de5.net",
    "acceleration_hostname": "js.e11.de5.net",
    "acceleration_mode": "cname",
    "preferred_target": "www.visa.cn",
    "preferred_ips": [],
    "ssl_method": "txt",
    "allow_ingress_write": false,
    "verify_path": "/"
  }
}
```

响应：



```
{
  "code": 0,
  "message": "accepted",
  "data": {
    "job_id": "20261207T101500-a1b2c3",
    "status": "queued"
  }
}
```

#### `GET /api/saas/jobs/{id}`



```
{
  "code": 0,
  "message": "success",
  "data": {
    "id": "20261207T101500-a1b2c3",
    "kind": "provision",
    "status": "running",
    "phase": "waiting_activation",
    "progress": 62,
    "steps": [
      { "id": "preflight", "title": "预检", "status": "success", "message": "通过" },
      { "id": "fallback_record", "title": "写入回退源 DNS", "status": "success", "message": "已创建" },
      { "id": "fallback_origin", "title": "设置回退源", "status": "success", "message": "status=active" },
      { "id": "custom_hostname", "title": "创建自定义主机名", "status": "success", "message": "pending" },
      { "id": "validation_txt", "title": "写入验证 TXT", "status": "success", "message": "已创建" },
      { "id": "wait_activation", "title": "等待主机名/证书生效", "status": "running", "message": "hostname=pending, ssl=pending_validation" },
      { "id": "cutover", "title": "切换到优选入口", "status": "pending" },
      { "id": "verify", "title": "端到端验证", "status": "pending" }
    ],
    "error": null,
    "started_at": "2026-12-07T10:15:00Z",
    "finished_at": null
  }
}
```

#### `POST /api/saas/rollback`



```
{
  "change_id": "20261207T102000-a1b2c3",
  "restore_tunnel_ingress": false,
  "delete_custom_hostname": false
}
```

#### `GET /api/saas/status`

返回链路各节点的实时状态。可附加 `?hostname=app.example.com` 查看 Cloudflare 上已有域名的只读同步视图；不传时返回本地当前配置。只读视图会额外返回 `domain_source: "cloudflare"` 与 `synced_at`。



```
{
  "code": 0,
  "message": "success",
  "data": {
    "enabled": true,
    "phase": "active",
    "chain": {
      "public_hostname": "oes.777171.xyz",
      "acceleration_hostname": "js.e11.de5.net",
      "acceleration_mode": "cname",
      "preferred_target": "www.visa.cn",
      "fallback_origin": "oes.e11.de5.net",
      "tunnel_id": "...",
      "tunnel_name": "fnos-tunnel"
    },
    "cloudflare": {
      "custom_hostname": { "id": "...", "status": "active", "ssl_status": "active", "method": "txt" },
      "fallback_origin": { "origin": "oes.e11.de5.net", "status": "active" },
      "records": [
        { "role": "fallback", "type": "CNAME", "name": "oes.e11.de5.net", "content": "...cfargotunnel.com", "proxied": true },
        { "role": "acceleration", "type": "CNAME", "name": "js.e11.de5.net", "content": "www.visa.cn", "proxied": false },
        { "role": "customer", "type": "CNAME", "name": "oes.777171.xyz", "content": "js.e11.de5.net", "proxied": false }
      ]
    },
    "tunnel": { "running": true, "healthy": true, "connections": 4 },
    "verification": {
      "ok": true,
      "dns_ok": true,
      "tls_ok": true,
      "http_status": 200,
      "latency_ms": 123,
      "checked_at": "2026-12-07T10:20:00Z"
    },
    "last_refresh_at": "2026-12-07T10:55:00Z",
    "next_refresh_at": "2026-12-07T16:55:00Z"
  }
}
```



***

## 8. 前端实现需求

### 8.1 导航与路由



* 侧边栏在 “内网穿透” 之后新增 “SaaS 加速”，`data-page="saas"`；

* `app.js` 的 `ROUTES` 增加 `saas`，`TITLES` 增加 “SaaS 加速”；

* 新增 `static/js/saas.js`，在 `index.html` 中引入；

* 页面支持 Hash 路由 `#/saas`，刷新后保持。

### 8.2 页面布局



```
┌────────────────────────────────────────────────────────────────────┐
│ SaaS 加速    [状态：已生效]      [一键配置] [立即验证] [刷新优选]    │
├────────────────────────────────────────────────────────────────────┤
│ 链路：oes.777171.xyz → js.e11.de5.net → oes.e11.de5.net → Tunnel → 源站 │
│ 每段：状态点 + 当前值 + 延迟                                        │
├──────────────────────────────┬─────────────────────────────────────┤
│ 配置摘要                     │ 最近验证 / 最近变更                  │
│ Tunnel：fnos-tunnel          │ 10:20 验证通过 200 / 123ms          │
│ 加速模式：CNAME 优选域名      │ 10:15 一键配置成功                   │
│ 优选目标：www.visa.cn        │ 09:55 定时刷新加速入口               │
├──────────────────────────────┴─────────────────────────────────────┤
│ 记录表：角色 / 类型 / 名称 / 目标 / 代理 / TTL / 状态                │
├────────────────────────────────────────────────────────────────────┤
│ 诊断与操作日志（可折叠）                                             │
└────────────────────────────────────────────────────────────────────┘
```

### 8.3 一键配置向导

分 4 步，用模态框或页面内步骤条：

**Step 1：选择 Tunnel 与公网主机名**



* 下拉选择 Tunnel（从 `/api/tunnel/cloudflare/tunnels`）；

* 展示 Tunnel 状态、连接数、配置来源；

* 下拉选择 ingress 中的 hostname（从 `/api/tunnel/cloudflare/tunnels/{id}`）；

* 如果 ingress 为空，提示先在 Cloudflare 添加 Public Hostname；如果开启 “自动补全 ingress”，展示将创建的路由；

* 自动带出 `public_hostname`。

**Step 2：选择 SaaS 域名与访问域名**



* 选择 SaaS Zone（从 `/api/dns/domains` 或 Zone 列表）；

* 选择客户 Zone；

* 自动生成 `fallback_origin` 和 `acceleration_hostname`，允许修改；

* 实时校验：不同 Zone、后缀匹配、主机名格式、互不冲突；

* 显示 “Cloudflare for SaaS 是否已启用” 的检测结果。

**Step 3：选择加速方式与优选目标**



* 单选：CNAME 优选域名 / A 记录优选 IP；

* CNAME：输入优选域名，展示解析结果和 Cloudflare IP 检测；

* A：选择测速源域名，展示最近一次 Top N；或手工输入 IP；

* 设置记录数量、TTL、验证路径、验证状态码；

* 显示风险提示：加速入口必须 DNS only。

**Step 4：预检与变更计划**



* 自动调用 `/api/saas/preflight`；

* 展示阻断项（红色）和警告（黄色）；

* 阻断项存在时禁用 “开始配置”；

* 展示变更计划表格：步骤、资源、动作、风险、当前值 → 目标值；

* 高风险步骤用红色标签；

* 勾选 “我已知晓上述变更，并确认域名归我所有”；

* 点击 “开始配置”，调用 `/api/saas/apply`。

### 8.4 进度与状态



* 任务开始后展示阶段时间线：



```
✓ 预检
✓ 写入回退源 DNS
✓ 设置回退源
✓ 创建自定义主机名
✓ 写入验证 TXT
● 等待主机名/证书生效（02:15）
○ 切换到优选入口
○ 端到端验证
```



* 每 1 秒轮询 `/api/saas/jobs/{id}`；

* 显示当前 Cloudflare 状态（hostname /ssl）和已等待时间；

* 成功后刷新页面状态，弹出 “配置成功”；

* 失败时展示失败阶段、错误码、原始错误（脱敏）、修复建议；

* 提供 “重试当前阶段”“回滚”“复制诊断 JSON” 三个操作。

### 8.5 风险提示与确认

必须在 UI 中固定展示：



* “此操作会修改 Cloudflare DNS 与 SSL/TLS 自定义主机名配置，可能影响线上访问。”

* “加速入口和访问域名必须保持 DNS only（灰云），否则优选不会生效。”

* “回退源必须保持 Proxied（橙云），否则 SaaS 无法回源到 Tunnel。”

* “验证阶段访问域名会先指向回退源，验证通过后再切换到优选入口；切换期间两条链路均可用。”

* “如果访问域名与 SaaS 域名在同一 Cloudflare 账号，可能触发 O2O 限制；工具会优先使用两阶段验证。”

高风险操作（cutover、rollback、删除 Custom Hostname）需要二次确认；删除类操作要求输入主机名确认。

### 8.6 错误与诊断



* 错误面板展示：


  * 阶段；

  * Cloudflare 错误码 / 消息；

  * 可能原因；

  * 建议操作（带控制台链接）；

  * “复制诊断 JSON” 按钮。

* 诊断 JSON 包含：


  * 配置（Token 脱敏）；

  * 预检 / 计划；

  * 任务步骤；

  * Cloudflare 资源状态；

  * DNS/TLS/HTTP 验证结果；

  * Tunnel 状态；

  * 最近 50 条 `saas` 日志。

* 不在前端展示 Token、TXT 完整值、完整 Cookie。

### 8.7 响应式与主题



* 沿用 Topcoat 的深色 / 浅色主题；

* 桌面端为主，窄屏下配置卡片纵向堆叠；

* 表格在小屏下横向滚动；

* 所有按钮有 loading/disabled 状态，防止重复提交。



***

## 9. 与现有模块联动

### 9.1 测速模块



* CNAME 模式不需要测速；但可以在预检中解析优选域名并展示其 Cloudflare IP 质量（可选）。

* A 模式复用 `SpeedtestService::best_ips(source_domain_id)`；

* `source_domain_id` 指向一个现有 `DomainConfig`，建议把 `public_hostname` 添加为测速域名（隐藏或标记为 “SaaS 专用”）；

* A 模式写入前校验 IP 在 `CF_V4_CIDRS` 内，复用 `resolver::is_cloudflare_ip`；

* 如果测速结果为空，回退到 `preferred_ips`；仍为空则失败并提示先测速。

### 9.2 DNS 模块

在 `src/cloudflare_dns/records.rs` 新增：



```
pub async fn update_records_exact(
    &self,
    zone_id: &str,
    fqdn: &str,
    record_type: &str,
    values: &[String],
    proxied: bool,
    ttl: u32,
    allow_cf_ip_content: bool,
    operator: &str,
    trigger: &str,
) -> AppResult<DnsUpdateResult>;
```

行为：



* 查询同名同类型记录；

* 按顺序 patch 已有、create 缺失、delete 多余；

* 部分失败时恢复旧快照；

* 记录 `DnsChange`，`RecordSnapshot` 带 `record_type`；

* 不强制 `proxied=true`，由调用方决定；

* 增加 `allow_cf_ip_content: bool`（或独立的 `SaasRecordPolicy`），仅 SaaS 加速入口的 A 模式传 `true`；普通 `update_domain` 仍按 `allow_cloudflare_ip_content=false` 拒绝 Cloudflare IP，避免误改 Tunnel 主记录；

* TXT 使用 ensure 语义：同名下允许多条 TXT，只确保目标值存在，不删除其他 TXT；

* `restore_snapshot` 支持 A/AAAA/CNAME/TXT；恢复 TXT 时只补缺失值，不删除其他 TXT；

* 用于 SaaS 的 `js` A 记录、CNAME、TXT。

`RecordSnapshot` 增加：



```
#[serde(default)]
pub record_type: String,
#[serde(default)]
pub comment: Option<String>,
```

旧历史记录缺少 `record_type` 时按 `A` 兼容。

### 9.3 Tunnel 模块



* 复用 `CloudflareTunnelSummary`、`CloudflareIngressRule`；

* 新增 `find_ingress(hostname) -> Option<CloudflareIngressRule>`；

* 新增 `ensure_ingress(hostname, service) -> AppResult<IngressChange>`（仅 `allow_ingress_write`）；

* 保留现有 “应用路由只读” 的安全策略，默认不改线上 ingress；

* 如果用户选择自动补全，先 `GET configurations` 备份，追加规则，确保 catch-all 在最后，再 `PUT`。

### 9.4 调度器

`src/scheduler/mod.rs`：



* 新增 `saas_job`，读取 `cfg.saas.refresh_cron`；

* `ScheduleSnapshot` 增加 `saas_next`；

* `apply_latest_all` 在 DNS 应用后调用 `state.saas.refresh("schedule")`；

* 如果 `saas.enabled=false` 或 `auto_refresh=false`，跳过；

* `refresh` 失败只告警，不影响 DNS / 隧道任务。

### 9.5 健康守护

`src/scheduler/guardian.rs` 增加：



* 每 `health_interval_secs` 检查 SaaS 链路：


  * `public_hostname` 是否仍解析到 `acceleration_hostname`；

  * `acceleration_hostname` 的 IP 是否可达；

  * Custom Hostname / SSL 是否仍 active；

  * Tunnel 是否 healthy；

* 如果加速入口 IP 全部不可达：


  * A 模式：触发 `refresh`，从测速结果选新 IP；

  * CNAME 模式：告警，提示优选域名异常；

* 如果访问域名解析异常，告警 `saas_verify_failed`；

* 不自动把访问域名切回回退源，除非连续失败 3 次且 `rollback_on_failure=true`；切换前记录审计。

### 9.6 告警

`AlertConfig.events` 新增：



* `saas_custom_hostname_inactive`

* `saas_ssl_expiring`

* `saas_fallback_down`

* `saas_verify_failed`

* `saas_cutover_failed`

* `saas_refresh_failed`

告警内容包含：主机名、当前阶段、失败原因、建议操作、控制台链接。

### 9.7 仪表盘

`/api/dashboard/overview` 增加：



```
{
  "saas": {
    "enabled": true,
    "phase": "active",
    "public_hostname": "oes.777171.xyz",
    "acceleration": "js.e11.de5.net → www.visa.cn",
    "custom_hostname_status": "active",
    "ssl_status": "active",
    "last_verified_at": "...",
    "next_refresh_at": "..."
  }
}
```

仪表盘增加一张 “SaaS 加速” 状态卡，点击跳转 `#/saas`。

### 9.8 日志中心

`LogStore` 新增分类 `saas`；日志中心顶部标签增加 “SaaS 日志”；支持按阶段、主机名、错误码筛选。



***

## 10. 安全需求

### 10.1 凭证与权限

最小权限矩阵：



| 用途                                | 权限                          | 作用域       |
| --------------------------------- | --------------------------- | --------- |
| 读取 Zone / DNS                     | `Zone:Read`                 | 两个 Zone   |
| 创建 / 修改 / 删除 DNS                  | `DNS:Edit`                  | 两个 Zone   |
| Custom Hostname / Fallback Origin | `SSL and Certificates:Edit` | SaaS Zone |
| 读取 Tunnel /ingress                | `Cloudflare Tunnel:Read`    | Account   |
| 自动补全 ingress（可选）                  | `Cloudflare Tunnel:Edit`    | Account   |
| 读取 Tunnel Token（可选）               | `Cloudflare Tunnel:Write`   | Account   |

要求：



* 不使用 Global API Key；

* P0 使用一个 Token，作用域覆盖两个 Zone + Account Tunnel Read；

* P1 跨账号时，`saas_api_token_enc` 和 `customer_api_token_enc` 分别保存，均 AES-256-GCM 加密；

* Token 只在后端解密使用，接口不返回明文 / 密文；

* 日志中 Token 统一替换为 `***`。

### 10.2 输入校验与 SSRF



* 主机名：小写、ASCII、最长 253、不得包含通配符 / 空格 / 路径；

* Zone ID：32 位十六进制；

* Tunnel ID：UUID；

* IP：`IpAddr` 解析，P0 仅 IPv4，必须在 Cloudflare CIDR 内；

* TTL：`1` 或 `60..=86400`；

* 验证路径：以 `/` 开头，禁止 `..`、`://`、换行；

* 优选域名：合法 FQDN，不允许 IP；

* 验证 HTTP 请求只允许配置的主机名和路径，不允许用户传入完整 URL；

* 解析优选域名使用 DoH，不访问任意 URL；

* 防止 DNS rebinding：验证时固定解析结果到 IP，并校验 IP 为公网 Cloudflare IP。

### 10.3 操作确认



* `apply` 必须带 `plan_hash` 和 `confirm_high_risk=true`；

* 前端展示变更计划和风险等级；

* 回滚、删除 Custom Hostname、修改 ingress 需要二次确认；

* 所有写操作记录操作人、来源 IP、User-Agent、时间。

### 10.4 日志脱敏



* Token、Cookie、Authorization 头：完全脱敏；

* TXT 验证值：只保留前后 4 位；

* 响应体：只记录前 256 字节，且过滤 `Set-Cookie`；

* 诊断 JSON 导出前再次脱敏。

### 10.5 合规



* 前端必须要求用户确认 “域名归我所有，使用方式符合 Cloudflare 服务条款和当地法律法规”；

* 不提供绕过 Cloudflare 限制、盗用域名、恶意加速的能力；

* 文档和 UI 中注明：本工具只优化自有域名与自有 Tunnel 的入口路径。



***

## 11. 非功能需求

### 11.1 性能



* 预检 ≤ 5 秒（不含外部 DNS 超时）；

* 计划生成 ≤ 1 秒；

* 一键配置在证书正常签发时 ≤ 5 分钟，最长 20 分钟；

* 状态接口 ≤ 300ms（缓存 Cloudflare 结果 10 秒）；

* 刷新加速入口 ≤ 10 秒；

* 端到端验证 ≤ 30 秒（不含 DNS 传播等待）；

* 内存占用增加 ≤ 10MB。

### 11.2 稳定性



* 任务在后台运行，不阻塞 Web 服务；

* 进程重启后能识别 `interrupted` 状态，不自动执行高风险操作；

* Cloudflare API 失败可重试，不产生重复记录；

* 部分失败保留现场，支持继续 / 回滚；

* 所有状态文件原子写入，避免断电损坏。

### 11.3 兼容性



* Linux amd64 /arm64，Docker 单镜像；

* 现有二进制部署方式不变；

* 现有配置、DNS 历史、Tunnel ops 向后兼容；

* 不要求新增系统依赖（纯 HTTP API）；

* 浏览器兼容 Chrome / Edge / Firefox 现代版本。

### 11.4 可观测性



* 日志分类 `saas`；

* 任务步骤耗时；

* Cloudflare API 调用次数 / 失败次数（可写入日志，P1 可加 metrics）；

* 证书到期时间；

* 最近一次验证的 DNS/TLS/HTTP 结果。



***

## 12. 验收标准

### 12.1 功能验收



| 编号 | 场景                | 预期                                                                       |
| -- | ----------------- | ------------------------------------------------------------------------ |
| F1 | 全新配置，CNAME 优选域名模式 | 一键执行后，回退源 active、Custom Hostname active、SSL active、访问域名指向 `js`、HTTPS 200 |
| F2 | 重复执行 apply        | 所有资源已存在时，跳过写入，30 秒内完成，不产生重复记录                                            |
| F3 | A 记录优选 IP 模式      | `js` 写入 Top N A 记录，DNS only，访问域名 CNAME 到 `js`，HTTPS 200                  |
| F4 | 手动刷新              | `js` 记录更新，访问域名和 Custom Hostname 不变，验证通过                                  |
| F5 | 手动验证              | 返回 DNS/TLS/HTTP/Tunnel 四层结果                                              |
| F6 | 手动回滚              | 访问域名恢复回退源，链路可用，历史记录标记 rolled\_back                                       |
| F7 | 配置导出 / 诊断         | 诊断 JSON 不含明文 Token，包含足够排查信息                                              |
| F8 | 页面向导              | 4 步可完成配置，进度实时刷新，错误可读                                                     |

### 12.2 异常验收



| 编号  | 场景                                   | 预期                                              |
| --- | ------------------------------------ | ----------------------------------------------- |
| E1  | Token 缺少 `SSL and Certificates:Edit` | 预检 / 执行给出明确权限提示，不产生半成品                          |
| E2  | SaaS Zone 未启用 Cloudflare for SaaS    | 预检阻断，提示启用路径                                     |
| E3  | 回退源记录未 Proxied                       | 自动修正；失败时给出明确错误                                  |
| E4  | 优选域名未解析到 Cloudflare IP               | 预检警告 / 阻断，不切流                                   |
| E5  | Custom Hostname 验证超时                 | 保持访问域名在回退源，状态 failed，可重试 / 回滚                   |
| E6  | O2O 验证失败                             | 提示两阶段 / 外部中间域名方案，不无限重试                          |
| E7  | 切流后 HTTPS 验证失败                       | 立即自动回退到回退源，受 DNS TTL 影响最长 5 分钟恢复；状态 degraded，告警 |
| E8  | Tunnel 停止                            | 预检警告；执行中停止则验证失败，自动回退                            |
| E9  | Cloudflare 429                       | 指数退避，最多 3 次，失败后保留现场                             |
| E10 | 任务执行中重启进程                            | 状态标记 interrupted，可继续或回滚，不自动 cutover             |
| E11 | CAA 阻止证书                             | 展示 CAA 记录和建议，不反复重试                              |
| E12 | 同名记录冲突                               | 计划中展示将删除 / 替换的记录，执行前需确认                         |

### 12.3 回归验收



* 现有域名测速、DNS A 记录更新、Tunnel 启停 / 重启、登录鉴权、IP 白名单、日志导出不受影响；

* 旧 `config.json` 能正常加载，新增 `saas` 默认关闭；

* `cargo test` 全部通过；

* Docker 构建和 `docker-compose` 启动正常；

* 现有 `docs/cloudflare-tunnel-dns-optimization.md` 中的 `tunnel_dns` 方案不被本需求修改或启用。

### 12.4 测试矩阵



| 维度   | 取值                                             |
| ---- | ---------------------------------------------- |
| 加速模式 | CNAME / A                                      |
| 账号关系 | 同账号 / 跨账号（P1）                                  |
| 验证方式 | TXT / HTTP（P1）                                 |
| 初始状态 | 全新 / 已有 Custom Hostname / 已有回退源 / 已有访问域名 CNAME |
| 失败注入 | 403 / 429 / 超时 / 证书失败 / CAA / O2O / Tunnel 停止  |
| 恢复   | 自动回退 / 手动回滚 / 进程重启续跑                           |



***

## 13. 实施计划

### 13.1 里程碑



| 阶段 | 内容                                                                        | 参考工作量  |
| -- | ------------------------------------------------------------------------- | ------ |
| M1 | `SaasConfig`、通用 DNS 记录、`CfClient` Custom Hostname / Fallback Origin、预检、计划 | 3～4 人日 |
| M2 | Apply 状态机、TXT 验证、轮询激活、CNAME 模式 cutover、端到端验证                              | 4～5 人日 |
| M3 | 回滚、审计、任务进度 API、前端向导和状态页                                                   | 3～4 人日 |
| M4 | A 模式、测速联动、调度 / 守护、告警、仪表盘                                                  | 3～4 人日 |
| M5 | 诊断、文档、E2E 测试、Docker 验证                                                    | 2～3 人日 |

> 工作量为参考估算，按 1 名熟悉 Rust/Axum 的工程师计算；不含 Cloudflare 账号审批和真实域名测试等待时间。

### 13.2 交付物



* `docs/cloudflare-saas-one-click.md`（本文档）；

* `src/saas/` 模块；

* `src/cloudflare_dns/client.rs` / `records.rs` / `validator.rs` 扩展；

* `src/config/schema.rs` / `loader.rs` 配置迁移；

* `src/web/handler/saas.rs` + 路由；

* `src/scheduler/` / `guardian.rs` / `alert.rs` 联动；

* `static/js/saas.js` + `index.html` / `app.js` / `api.js`；

* 单元测试 + Mock Cloudflare 集成测试；

* 更新 `Readme.md`、`CHANGELOG.md`、`config/config.default.json`。



***

## 14. 风险与待确认

### 14.1 技术风险



| 风险                            | 影响                   | 缓解                           |
| ----------------------------- | -------------------- | ---------------------------- |
| Cloudflare for SaaS 套餐 / 配额限制 | 无法创建 Custom Hostname | 预检检测；文档说明套餐要求                |
| O2O 验证限制                      | 同账号双 Zone 验证失败       | 两阶段验证；失败时提供外部 DNS 中间域名方案     |
| 证书签发时间不确定                     | 一键配置耗时较长             | 异步任务 + 轮询 + 进度展示；超时保留现场      |
| 回退源记录被外部修改                    | SaaS 回源失败            | 守护定期检查；告警；一键修复               |
| 加速入口 IP 波动                    | 访问质量下降               | A 模式定时刷新；CNAME 模式监控优选域名      |
| Cloudflare API 限流             | 执行失败                 | 退避重试；减少轮询；缓存                 |
| 用户误开橙云                        | 优选失效                 | UI 强提示；状态页高亮；验证时检测 `proxied` |
| 删除 Custom Hostname 导致证书丢失     | 其他主机名受影响             | 默认不删除；删除需二次确认                |

> **配额说明**
>
> ：Cloudflare for SaaS 在 Free 计划当前包含 100 个 Custom Hostname（具体以 Cloudflare 套餐页为准），超出后按用量计费；每个 SaaS Zone 只能设置一个 Fallback Origin。预检应读取 
>
> `result_info.total_count`
>
>  并展示已用 / 剩余额度，接近上限时警告。

### 14.2 产品决策待确认



1. **默认加速模式**：建议 P0 默认 CNAME，A 模式作为高级选项；

2. **是否允许自动补全 Tunnel ingress**：建议默认关闭，高级设置中显式开启；

3. **是否保留验证 TXT**：建议保留，避免证书续期失败；

4. **回滚是否删除 Custom Hostname**：建议默认不删；

5. **是否支持多个 Custom Hostname**：P0 单条，P1 再做多租户；

6. **是否支持外部 DNS 客户域名**：P0 只支持 Cloudflare Zone，外部 DNS 提供手工步骤；

7. **验证期望状态码**：默认 200，允许用户改为 204/301/302/401/403；

8. **是否把 SaaS 状态纳入仪表盘首屏**：建议纳入，作为第 5 张状态卡。

### 14.3 合规风险



* 用户必须拥有域名和源站，不能替他人配置；

* 优选域名必须是合法可访问的第三方域名，不能用于绕过服务限制；

* 使用 Cloudflare for SaaS 需遵守 Cloudflare 服务条款；

* 国内访问加速不改变内容合规责任，用户需自行确保内容合法。



***

## 附录 A：原文步骤 ↔ 一键化映射



| 原文步骤                 | 一键化阶段                                               | 关键 API                                                                 |
| -------------------- | --------------------------------------------------- | ---------------------------------------------------------------------- |
| 1. Tunnel 添加自定义域名    | `ensure_tunnel_ingress`（可选）/ 预检读取                   | `GET/PUT /accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations` |
| 2. 加速域名添加 `js` CNAME | `ensure_acceleration_record`                        | `GET/POST/PATCH /zones/{zone_id}/dns_records`                          |
| 3. 设置回退源             | `ensure_fallback_record` + `ensure_fallback_origin` | DNS records + `PUT /zones/{zone_id}/custom_hostnames/fallback_origin`  |
| 4. 添加自定义主机名          | `ensure_custom_hostname`                            | `POST /zones/{zone_id}/custom_hostnames`                               |
| 5. 添加 TXT 验证         | `write_validation_records`                          | `POST /zones/{zone_id}/dns_records`                                    |
| 6. 访问域名切优选（隐含）       | `cutover`                                           | `PATCH /zones/{zone_id}/dns_records/{record_id}`                       |

## 附录 B：Cloudflare API 清单



| API                                                            | 方法                   | 用途                           | 权限                                   |
| -------------------------------------------------------------- | -------------------- | ---------------------------- | ------------------------------------ |
| `/user/tokens/verify`                                          | GET                  | Token 有效性                    | 无                                    |
| `/zones?name={name}`                                           | GET                  | 查询 Zone                      | `Zone:Read`                          |
| `/zones/{zone_id}/dns_records`                                 | GET / POST           | 查询 / 创建 DNS 记录               | `DNS:Read` / `DNS:Edit`              |
| `/zones/{zone_id}/dns_records/{record_id}`                     | PATCH / DELETE       | 修改 / 删除 DNS 记录               | `DNS:Edit`                           |
| `/zones/{zone_id}/custom_hostnames`                            | GET / POST           | 查询 / 创建 Custom Hostname      | `SSL and Certificates:Read` / `Edit` |
| `/zones/{zone_id}/custom_hostnames/{id}`                       | GET / PATCH / DELETE | 查询 / 修改 / 删除 Custom Hostname | `SSL and Certificates:Read` / `Edit` |
| `/zones/{zone_id}/custom_hostnames/fallback_origin`            | GET / PUT            | 查询 / 设置 Fallback Origin      | `SSL and Certificates:Read` / `Edit` |
| `/accounts/{account_id}/cfd_tunnel/{tunnel_id}`                | GET                  | 查询 Tunnel                    | `Cloudflare Tunnel:Read`             |
| `/accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations` | GET / PUT            | 查询 / 修改 ingress              | `Cloudflare Tunnel:Read` / `Edit`    |
| `/accounts/{account_id}/cfd_tunnel/{tunnel_id}/token`          | GET                  | 读取 Tunnel Token              | `Cloudflare Tunnel:Write`            |
| `/ips`                                                         | GET                  | Cloudflare IP 段              | 无                                    |

## 附录 C：错误关键字与处理



| 错误关键字 / HTTP 状态                               | 处理                        |
| --------------------------------------------- | ------------------------- |
| `Authentication error` / `10000` / 401        | 检查 Token、权限、Account ID    |
| `Unable to find zone` / 404                   | 检查 Zone ID、Token 作用域      |
| `DNS record already exists` / 409             | 查询同名记录，改为 PATCH           |
| `CNAME record is not allowed to coexist`      | 删除同名 A/AAAA/TXT，再创建 CNAME |
| `Fallback origin is not active`               | 检查回退源记录是否 Proxied、目标是否正确  |
| `custom hostname does not CNAME to this zone` | 把访问域名 CNAME 指向回退源         |
| `hostname is using Cloudflare...`             | O2O 限制，改用两阶段或外部中间域名       |
| `CAA record ... prevents issuance`            | 调整客户 Zone 的 CAA           |
| `429` / `rate limit`                          | 指数退避，最多 3 次               |
| `ingress must have a catch-all rule`          | 保留 / 追加 `http_status:404` |

> 注：Cloudflare 错误码会随 API 版本变化，后端应以 
>
> `errors[].message`
>
>  为主、code 为辅，展示原始错误并给出可操作建议；上表中的数字仅为已知示例，联调时以实际返回为准。

## 附录 D：术语表



| 术语              | 含义                                                                    |
| --------------- | --------------------------------------------------------------------- |
| SaaS Zone       | 启用 Cloudflare for SaaS、承载 Custom Hostname 的 Zone                      |
| Customer Zone   | 访问域名所在的 Zone                                                          |
| Custom Hostname | Cloudflare for SaaS 中的自定义主机名，代表客户访问域名                                 |
| Fallback Origin | Custom Hostname 的默认回源主机名，必须是 SaaS Zone 内的 Proxied 记录                  |
| DCV             | Domain Control Validation，证书域名控制验证                                    |
| O2O             | Orange-to-Orange，客户域名也在 Cloudflare 并使用橙云代理的场景                         |
| DNS only        | 灰云，Cloudflare 只做 DNS 解析，不代理流量                                         |
| Proxied         | 橙云，Cloudflare 代理流量并提供 CDN/WAF/ 证书                                     |
| 优选域名            | 解析到 Cloudflare 边缘 IP、访问较快的第三方域名                                       |
| 优选 IP           | 测速选出的 Cloudflare 边缘 IPv4 地址                                           |
| 回退源链路           | `public_hostname → fallback_origin → cfargotunnel → Tunnel`，用于验证和故障兜底 |



***

## 附录 E：最小可行实现清单（P0）

如果时间有限，按以下顺序实现即可跑通 “一键配置”：



1. `CfClient` 增加 `list_records` / `create_record` / `patch_record` / `delete_record`（支持 CNAME/TXT/A）；

2. `CfClient` 增加 `list_custom_hostnames` / `create_custom_hostname` / `get_custom_hostname` / `get_fallback_origin` / `update_fallback_origin`；

3. `SaasConfig` + `AppConfig.saas` + 配置迁移；

4. `SaasService::preflight` / `plan` / `apply` / `status` / `verify` / `rollback`；

5. `SaasJob` 内存任务 + `data/saas_state.json` 持久化；

6. `POST /api/saas/preflight` / `plan` / `apply` / `GET jobs/{id}` / `status` / `verify` / `rollback`；

7. `static/js/saas.js` 向导 + 状态页；

8. CNAME 优选域名模式 + TXT 验证 + 两阶段切换 + 自动回退；

9. Mock Cloudflare 集成测试 + 真实测试域名 E2E；

10. 文档、日志、告警、配置示例。

P1 再加：A 模式、测速联动、定时刷新、Guardian、仪表盘、跨账号 Token、诊断导出、多主机名。