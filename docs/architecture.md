# 架构

本文说明落樱（Petalfall）的代码怎样分层、各层之间如何通信，以及数据落在磁盘上的哪些位置。功能与构建命令见根目录的 [README](../README.md)。

## 总览

```
React 前端（app/src，运行在 WebView2）
  pages / flows -> state -> ipc/bridge.ts
        |
        |  invoke 命令 / listen 事件（Tauri IPC）
        v
petalfall-tauri（app/src-tauri）
  commands/<领域>：参数校验、实例互斥、长任务登记、错误转码
  facade / tasks / events / textures / logging / window
        |
        v
petalfall-core（门面）：组合下层 crate，持有配置与事件通道
        |
        v
petalfall-launch / petalfall-install / petalfall-instance / petalfall-modplatform / ...
```

前端只通过 `ipc/bridge.ts` 和后端打交道。后端的业务逻辑都在 `crates/` 下，`petalfall-tauri` 本身不含业务规则，只负责把门面 API 包装成 IPC 命令。

## Rust workspace

### 分层与依赖方向

依赖只能自上而下。同层的 crate 之间可以有依赖，但不能成环。外壳与 CLI 只依赖 `petalfall-core`（另外依赖 `petalfall-base`，用来取品牌常量和定位数据目录）。版本先后、发布通道、数据格式号这些发布规则只在 `petalfall-release` 里实现一份，系统显示语言对应哪种界面语言也放在那里；`petalfall-core` 把它整个转出（`petalfall_core::release`），读更新包的载荷头也经 core（`petalfall_core::data_format::package_info`），外壳不直接依赖 `petalfall-release` 与 `petalfall-setup-payload`。这两个 crate 只带不碰系统接口的依赖：打包工具在 Linux 上跑，安装引导程序（`app/src-tauri-setup`，直接依赖这两个 crate）在 Windows 上跑，与启动器用的是同一份规则。

| 层 | crate | 职责 | 依赖 |
| --- | --- | --- | --- |
| L0 | `petalfall-base` | reqwest + rustls 客户端工厂（含联网代理与公共 DNS 兜底）、官方域名到 BMCLAPI 与高校镜像站联合（MirrorZ）的镜像改写、流式 sha1 校验与原子写入（写完先 flush 再 sync，后台写失败照实报错，不把半截的临时文件改名成正式文件）、数据目录定位、指数退避重试、品牌常量、minisign 验签与公钥指纹（`sign`）、第三方文字过滤（`screen`） | 无 |
| L0 | `petalfall-release` | 发布规则的唯一实现：版本先后（标准 semver 优先级，`order`）、版本所属的发布通道与通道快慢、数据格式号与记号文件的读法（`data_format`）、安装引导程序的判定表（`install_policy`）、换通道交接记录的格式（`handoff`）；另有界面语言与系统语言标签的对应（`ui_language`）。全是不碰磁盘与系统接口的纯函数，启动器、安装引导程序与打包工具共用 | 无 |
| L1 | `petalfall-setup-payload` | 首装引导程序的载荷格式：载荷头 `PFSETUP2` 的读写与定位（`locate`，`PFSETUP1` 只读），打包工具 `pack-setup` 与只读的 `inspect-setup` | release |
| L1 | `petalfall-version` | 版本清单与版本 JSON 的模型、规则求值、`inheritsFrom` 继承合并、加载器识别；纯解析，不联网也不读写磁盘 | 无 |
| L1 | `petalfall-auth` | 微软登录（设备码、XBL、XSTS、Minecraft 令牌）、离线账户、Yggdrasil 外置登录、DPAPI 凭据存储 | base |
| L1 | `petalfall-java` | 本机 Java 探测（托管目录、手动添加、注册表 HKLM 与 HKCU、JAVA_HOME、常见目录、PATH）与识别缓存、单次 `java -version` 限时 10 秒、运行时完整性检查、按主版本挑选（跳过不完整的，版本按五段比）、Mojang 托管运行时的清单、清单上各主版本的版本与安装计划 | base |
| L1 | `petalfall-download` | 单文件下载引擎（Range 分块、分片续传、按源重试）、批量并发池（同主机多连接）、换源调度、测速、主机熔断、吞吐看门狗、带作用域的下载凭据、取消令牌 | base |
| L2 | `petalfall-instance` | 实例发现、命名规则、实例设置、未完成标记、版本隔离判定、存档与资源包读取、资源包与光影包的图标、说明与按内容认种类（`packs.rs`）、游戏设置里启用的资源包与当前光影的改写（`pack_settings.rs`）、存档备份的文件层（打包、清单、保留策略、恢复、改名搬运）、移入回收站；只读写本地文件 | base, version |
| L2 | `petalfall-install` | 原版、Fabric、Quilt、Forge、NeoForge 安装（含 Forge 处理器子进程），库、资源与 natives 补全 | base, version, download |
| L2 | `petalfall-modplatform` | Modrinth v2（组织信息走 v3 的 `/organizations`，v2 没有组织路由）与 CurseForge v1 客户端、聚合搜索、本地 Mod 扫描与元数据缓存、已装 Mod 的依赖体检（`depcheck.rs`）与版本约束判定（`version_req.rs`）、CurseForge 的 CDN 下载凭据与文件指纹、平台不给下载地址的 CurseForge 文件按编号与文件名拼出 CDN 地址并探测能否下载 | base, download |
| L2 | `petalfall-modpack` | 按内容认出整合包格式（Modrinth、CurseForge、MCBBS、HMCL，以及 MultiMC 实例与带启动器的压缩包），读成统一的一份清单；把覆盖文件安全地解压到实例目录；把导出清单写成 `.mrpack` 并回读校验 | instance, version |
| L3 | `petalfall-launch` | 启动命令拼装（参数、classpath、natives、authlib-injector、Quick Play）、游戏进程管理、会话日志、崩溃判定与退出码对照、启动前提醒的判断、分享前的脱敏规则（`redact`） | base, auth, version, instance |
| L3 | `petalfall-plugin` | 插件的契约与沙箱运行时：清单与权限、接口级别与能力表、界面描述的校验，以及在 wasmi 里跑内置 JS 引擎的运行时（见「插件运行时」），宿主能力由上层实现 `HostServices` 提供；插件系统的总入口 `PluginSystem`：可用性判定、登记表、概览与各部分的接线（见「插件系统」），启动器一侧的能力由上层实现 `LauncherServices` 提供。包内路径的校验取 modpack 的 `validate_relative_path` | base, release, modpack |
| L4 | `petalfall-core` | 门面 `Petalfall`：配置、实例、安装、下载源计划、整合包导入与导出、从其他启动器导入实例与读取 PCL、HMCL 的版本设置、受限文件认领与自动下载（默认关闭的设置）、Mod 与历史、发现、Java、账户、启动、崩溃诊断、诊断包导出、存档备份、新实例默认设置与开局 Mod、游玩统计、新闻、服务器状态、外观、自更新包的选源、更新通道偏好与见过的最高版本的存取、数据格式号的把关（数据目录、游戏目录、更新包的载荷头） | 以上全部（含 release、setup-payload） |
| 外层 | `petalfall-cli` | 命令行：端到端冒烟，以及给脚本与 AI 助手发布自托管签名整合包的 `pack` 命令。随安装包分发，和 `Petalfall.exe` 装在同一个文件夹 | core, base |
| 外层 | `petalfall-tauri` | 桌面外壳 | core, base |

### 错误处理

每个 crate 只对外暴露一个 `Error` 枚举，下层错误通过 `#[from]` 往上传，原样保留原因链。业务函数不吞错误，也不用默认值掩盖缺失。错误只在命令边界统一转换一次（见下文「错误形状」）。可重试性由各层的错误类型自己判断（`RetryableError`），重试统一交给 `petalfall-base` 的退避包装。要把错误连同原因链作为文本显示给人看（界面上「读不出」的说明、日志）时走 `petalfall_base::error_with_causes`，它用「：」接起每一层原因：真正的原因（系统错误、JSON 的行列）常在第二层。

### 门面快照与取消

`petalfall-tauri` 用读写锁持有一个常驻的 `Petalfall` 实例（`facade.rs`）。命令按需要选择三种用法：

- `read`：只在内存里读配置，拿到锁就用，用的过程中不跨任何慢 await。
- `update`：修改配置。改动落在门面的副本上，落盘成功才换进门面；落盘失败或改到一半报错时门面原样不动，失败的修改不会留在内存里，也不会被下一次无关的保存捎带写进文件。`update_if_changed` 在配置没有变化时不落盘。没有直接拿写锁改配置的入口。
- `snapshot`：要联网、扫描磁盘或运行子进程时，先克隆一份门面再放锁，在副本上执行。门面的克隆开销很小。

长任务在快照上挂取消令牌（`Petalfall::with_cancel`），常驻门面上从不挂令牌。令牌会传到下载池、整合包解压、Forge 处理器与安装用的元数据抓取（版本清单、版本 JSON、Fabric / Quilt meta、Forge / NeoForge 的 Maven 元数据与 installer 的 `.sha1`）：下载在文件粒度停下并清理临时文件；处理器子进程被结束，并等它真正退出后才返回；元数据只进内存，取消后 1 秒内直接丢下请求以 `cancelled` 返回，不换源、加载器列表也不退回缓存。安装一侧的令牌挂在 `petalfall_install::InstallContext` 上（`with_cancel`），与下载池上的是同一个；门面造上下文时必须给出令牌（`make_context` 的必填参数）。

快照之间共享的磁盘资源另有进程级的排队：下载引擎按目标路径加锁，同一目标的并发下载排队，后到的一方等前一方落位后按 sha1 认出已就绪直接跳过；Forge 与 NeoForge 安装整个进程同时只跑一个（处理器的产物直接写进共享的 libraries），排队排在准备 Java 之前：调用方经 `ForgeTurn::acquire` 先报 `loader_queue` 一步、轮到之后再进 Java，凭据经 `with_turn` 交给安装器，安装器不再自己排（锁不可重入）；natives 目录与旧版资源（virtual、map_to_resources 布局，1.7.2 及更早）的展开目录由 `petalfall-install` 的 `dir_lock` 按目录串行：这两处就地写文件，不走下载引擎「写临时文件再改名」的落位，几个以同一个原版为基底的实例、几个用同一份资源索引的旧版实例会写到同一个目录。键不分大小写（`inheritsFrom` 写的大小写可以与目录名不同），后到的一方排到时目录已写完，经戳记（natives）或大小比对（资源）直接跳过。三处等待期间都响应取消；natives 解压与资源展开一旦开始就做完为止，不看令牌，不留半截的目录。

`update` 的闭包里不碰磁盘：切换游戏目录先在快照上限时探测当前目录在不在（`Petalfall::probe_current_game_dir`，2 秒，跑在阻塞线程池），写锁里只看探测结果。当前目录在断开的网络盘上时，读配置的命令不会排在写锁后面等几十秒。

门面构造时 HTTP 客户端的 User-Agent 用的是 `petalfall-base` 的 crate 版本；外壳在 setup 里用 `Petalfall::with_app_version` 按应用版本重建客户端（连同带凭据的下载用的 `http_manual`、更新用的 `http_update` 与下载池轮流用的两组客户端，由 `SharedClients` 一起建、一起换），之后的请求与快照都带 `Petalfall/<应用版本> (<仓库地址>)`。

应用版本只有一处来源：`app/src-tauri/tauri.conf.json` 的 `version`，发布流水线按它定版本号。各 crate 的 `Cargo.toml` 版本一直是 `0.1.0`，不随发布改，所以用 crate 版本的地方看不出是哪一次发布：只剩上面说的、重建客户端之前的兜底 User-Agent（`petalfall-base` 的 `USER_AGENT`），它在桌面应用里到 setup 就被换掉，为它同步版本号不值得，有意保持这样。命令行 `petalfall-cli` 随安装包分发，由它的 `build.rs` 在编译时从 `tauri.conf.json` 取版本，`--version`、User-Agent（同样经 `with_app_version`）与交给游戏的 `${launcher_version}` 都是应用版本。

### 联网代理

联网代理在 `petalfall-base` 的 `proxy.rs`，配置项 `proxy_mode` 分四档：

- `system`（默认）：设了 `ALL_PROXY`、`HTTPS_PROXY`、`HTTP_PROXY`（大小写皆可）时交给 reqwest 按环境变量走。没设时读 `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` 的 `ProxyEnable`、`ProxyServer`、`ProxyOverride`，Clash 一类工具开「系统代理」时写的就是这几项。
  - 每新建一条连接查一次，读数缓存 2 秒（`SYSTEM_PROXY_TTL`）：启动器开着时打开或关掉系统代理，之后的新连接就跟上。
  - 不用 reqwest 的 `system-proxy` 特性：hyper-util 读绕过列表时把 `127.*`、`192.168.*` 这类通配当域名比对，`<local>` 也不认，局域网地址会被送进代理。这里按 WinINet 的规则对主机名做通配比对。
  - 只认手动填写的代理服务器。「自动检测设置」与 PAC 脚本（`AutoConfigURL`）不读，只开了这两样时按直连。
  - 读注册表出错时记 warn、按直连，不让联网整个失败。
- `none`：一律直连，环境变量也不看。
- `http`、`socks5`：经 `proxy_host`、`proxy_port` 指定的代理。SOCKS5 以 `socks5h` 连，域名交给代理解析。

哪一档都不代理回环地址（localhost、127.0.0.0/8、::1）。这项设置只管启动器自己联网：共享客户端、下载池，以及更新插件的客户端与通道探测（外壳经 `petalfall_base::proxy::apply` 装上同一份设置）；不传给游戏进程。

改设置走 `Petalfall::set_proxy`：
- 指定代理却缺主机或端口报 `ProxyIncomplete`，主机拼不成代理地址报 `InvalidProxy`，命令层都是 `invalid_argument`（`detail.reason` 见「错误形状」），设置与客户端都不动。
- 成功后按新设置重建全部共享客户端：之后取客户端的请求立刻按新代理走，已在跑的长任务拿的是快照，照旧用开始时的客户端。外壳门面另存一份当前设置（`Facade::proxy_setting`）给更新插件用，只在配置提交成功后跟着换。外壳托管的材质服务（远程皮肤、披风与缩略图的下载）是启动时按门面当时的客户端建的，`update_config` 改代理成功后经 `Petalfall::refresh_texture_client` 换上门面的新客户端。

读配置时宽松（`PetalfallConfig::proxy_setting`）：手改的配置里指定代理却缺主机或端口、或主机不合法，按跟随系统处理并记 warn，不让启动器因此起不来。

### 公共 DNS 兜底

有的网络把下载源的域名解析到坏节点或劫持的地址上，连接在 TLS 握手时就被重置。共享客户端（`build_client_with`、`build_manual_redirect_client_with`、`build_https_redirect_client_with` 建出的）遇到这种情况改用公共 DNS 再查一次，在 `petalfall-base` 的 `dns_fallback.rs`。不默认使用公共 DNS：不少玩家用假 IP 的透明代理，系统 DNS 给出的正是代理认得的地址，绕开系统 DNS 就绕开了他们的代理。

每个主机都先用系统 DNS，之后按结果走：

- 系统 DNS 解析失败（出错或没有地址）：当场改查公共 DNS，查到就用，10 分钟内这个主机的新连接都直接用这份结果。
- 系统 DNS 给了地址，但建连失败（TCP 连不上、TLS 握手失败、超时）：这一次照常报错，10 分钟内这个主机的新连接改用公共 DNS 的地址。这里不加重试，下一次连接由下载引擎与元数据抓取原有的重试和换源带出来。
- 公共 DNS 给的地址也连不上：撤回到系统 DNS，10 分钟内不再为这个主机查公共 DNS。公共 DNS 自己查不通时同样撤回，但只停 1 分钟：查不通多半是整个断了网，恢复联网后不该久等。
- 一路地址在 10 分钟内连成过，个别连接失败就不换：几十条连接并发时偶尔断一条是线路抖动。断掉的往往比连成的先出结果，已经因此换走的，等同一批里有连成的再换回来；公共 DNS 的地址已经连成过时不换回系统 DNS。
- 超时的判法：reqwest 的建连超时与调用方自己的时限都是直接丢掉请求，建连那一层收不到错误，只能看丢掉时等了多久。等满 4 秒（客户端的建连超时更短时按建连超时）算连不上，不到就丢掉的按取消处理，不记。公共 DNS 给的地址从开始连它时算起，前面等系统 DNS 报错、等公共 DNS 应答的时间不算在它头上。取 4 秒是因为元数据抓取对非末位的源只等 5 秒响应头。

不参与的情形：
- 连接目标是代理服务器自己。HTTP 代理与 `socks5h` 生效时目标域名由代理解析，也不经过这里。
- 不带点的主机名，以及 `localhost`、`.local`、`.lan`、`.home.arpa`、`.internal` 这类只在本地有意义或保留的后缀（`PRIVATE_SUFFIXES`）：不把内网的主机名发出去。
- 受守卫客户端与钉住地址的客户端：它们的地址要先核对才能连。自托管整合包与介绍、更新日志里的配图，下载都走受守卫客户端，所以也不参与上面几条。更新插件自己的客户端不经工厂，也没有这一层。

受守卫客户端只有一种情形改问公共 DNS：系统 DNS 给公网主机的地址全是未指定地址（`0.0.0.0`、`::`）或本机地址。有的网络把封锁的域名（例如图床 `raw.githubusercontent.com`）解析成这两类地址，不改问的话这类下载一律当成局域网地址拒掉。受守卫客户端的解析器与发请求前的本地核对（`check_host_not_lan`，走代理时也做）都这样处理（`DnsFallback::resolve_for_guard`）；公共 DNS 给的地址照样逐个核对，任一属于局域网或本机就整次拒绝。混进了别的地址、指向私网段的、上面那些本地后缀的主机名、代理服务器自己都不改问，照系统 DNS 的结果拒掉或放行。改问的结论只记在受守卫客户端自己的记录里，解析器与本地核对共用：一次切换只查一次，10 分钟内这个主机都用这份结果，公共 DNS 查不通时 1 分钟内不再为这个主机问。共享客户端不跟着换：系统 DNS 给的本机地址可能正是 hosts 文件指给本机加速工具的，共享客户端连得上就照旧用它。

公共 DNS 用 HTTPS 的 JSON 接口，先问阿里公共 DNS（`223.5.5.5`），不行再问 DNSPod（`1.12.12.12`），各限 3 秒，只查 IPv4。地址直接写 IP，查询前不用再过一遍系统 DNS；查询不走代理。一次切换只查一次，同时来的连接等同一个结果，之后每条连接打乱地址顺序再用，免得都压在同一个节点上。

各主机的记录放在 `HttpConfig::dns_fallback` 里，克隆出来的配置共用同一份：门面用一份配置建出全部共享客户端与 32 个下载客户端，结论因此共用；改代理设置会重建配置，记录随之清空。改用公共 DNS、公共 DNS 查不到、公共 DNS 的地址也连不上时各记一条 info，带主机名、前后两边的地址与失败原因。

### 下载源与下载引擎

下载源分三档（`DownloadSourcePolicy`）：`OfficialFirst`、`MirrorFirst` 是静态顺序，`Auto`（默认）按实测快慢排序。文件下载源（`download_source`）与版本列表源（`version_list_source`）各选一档，实际顺序都由门面的源计划给出（`petalfall-core` 的 `sources.rs`：`source_order`、`source_plan`）。

- 测速共享：`petalfall-download` 的 `speed.rs`，`SourceSpeedCache` 对各源的版本清单地址发 `Range: bytes=0-0` 的探针，按首字节时间排序。单源探针超时 3 秒，结论保留 10 分钟，只在进程内，不落盘（玩家会换网络）。改代理设置时换上一份空的（`SourceSpeedCache::renewed`），之后开始的任务重测；改之前开始的任务仍用旧客户端与原来那份结论。缓存经 `Arc` 挂在门面上（`source_speed`），随快照共享，同一时刻只测一轮：一次装机里各处共用一份结论，有效期内不再发探针。只有下载 Mojang 产物的长任务入口才测（`Petalfall::prepare_sources`：装版本、新建与补全实例、装与更新 Java、启动前补文件），检查 Java 更新也测，好与随后的更新读同一个源的清单；元数据与界面列表只读缓存，新建实例页这类首屏不等探针。没有未过期的结论时取兜底顺序，`Auto` 的兜底是镜像在前：两个源都探不通多半是网络整体不佳，这时镜像的成功率更高。两个源都测不出时不写缓存。测速途中取消立即返回，丢下的那一轮不写缓存。
- 同主机多连接：hyper-util 的连接池对一个 HTTP/2 主机只建一条连接，64 路下载全挤在一条 TCP 上。跨境线路上单条连接很慢，2026-11-28 直连实测 Modrinth 一条连接只有 0.02 MiB/s。所以门面给下载池一组 64 个客户端（`DOWNLOAD_LANES`，第一个就是共享客户端；带凭据的下载另有一组不跳转的，带主机策略的下载也就是服务器整合包的文件，按放不放行局域网再各有一组受守卫的），每个客户端有自己的连接池。引擎每发一个请求（每个文件、每个分片）先在下载闸上占一个名额，名额带号（此刻没人用的最小号，放下时归还），按「号 % 组内个数」选那一组里的客户端，跳转链全程用这一个（`Downloader::with_lanes`、`with_guarded`）。闸一个进程只有一个，同时在途的请求号各不相同；默认同时最多 64 个请求，64 个客户端时各占一条连接，新请求不落到正忙的连接上，否则新响应的头要排在对方已缓冲的几 MB 数据后面，慢线路上等几十秒。请求少时号都小，只用到前几个客户端，不多建连接。主机白名单与局域网检查逐个请求做，与用哪个客户端无关，同一个 HTTP/2 主机最多分到 64 条连接。HTTP/1.1 主机本来就是一路一条连接，不受影响。
  分片只在有富余时多开：一个文件没有在下的分片时下一片照常派；已有在下的，要多开一路得先从下载闸拿到富余名额（`DownloadGate::spare`），全部下载合计的在途请求低于 `ChunkConfig::split_below_requests`（默认 64，`SPLIT_BELOW_REQUESTS`）才给，拿到的名额直接交给那一路的请求用，限速时再按连接上限封顶；没有富余时一片接一片地下。文件够多时线路已经占满，多开分片不会更快，只会让几路挤进同一条连接，排在后面的响应头等过读超时。等富余不挡正常请求的名额、不算排队等名额（看门狗照常判），暂停与取消时出队。闸看不到正处在两个请求之间的文件，那一刻给出的富余会与它们的下一片叠起来，合计最多超出上限「同时下的文件数减一」路。
- 主机熔断：`SourceHealth` 按主机与端口记连续失败，连续 3 次熔断 60 秒。熔断期间这个主机的候选排到末尾而不是剔除（全都熔断时仍要有东西可试），到期放行一次试探，任何一次成功清零。排到末尾与恢复各记一行 INFO，带主机与连续失败次数；已经在末尾的再失败只顺延冷却，不再记。引擎对每个文件都按它重排候选，与测速顺序自然叠加。只有主机故障才记账：传输层失败、5xx、408、429 算，其余 4xx 只说明这个源没有这个文件，取消与下载密钥被拒也不算。健康表挂在门面上，跨池、跨任务共享。元数据请求（见下一条）也经 `SourcePlan::record_success` / `record_failure` 向这张表报告：成功清零，失败按同一条规则只记主机故障（迟迟不回响应头的 `NoResponse` 也算）；404 与内容读不懂只说明这个源没有这份文件或这一份报文坏了，不记。
- BMCLAPI 的副本：`libraries.minecraft.net`、`maven.minecraftforge.net`、`maven.neoforged.net/releases/`、`maven.fabricmc.net` 上的文件，候选里紧跟 BMCLAPI 再加一个高校镜像站联合（MirrorZ）的地址 `https://mirrors.cernet.edu.cn/bmclapi/<Maven 路径>`（`petalfall-base` 的 `mirrorz_url`，经 `SourceResolver::backup` 进候选），入口按访问者的网络 302 到某所学校的镜像。它不是单独的源：三档策略里都跟着 BMCLAPI 走，不参与测速，也不出现在设置里；BMCLAPI 熔断沉底时它留在原位顶上。MirrorZ 只有库与加载器文件，资源文件、客户端 jar、版本清单与版本 JSON、Fabric meta 都是 404，Mojang 自己的库（`com/mojang/` 下）各校也都没有，这些地址不加；刚发布的加载器可能还没同步到，404 照常换下一个候选、不记主机故障。全部失败时报的仍是最后一个源的原因，它回 404 或连不上都不顶替（写不了本机磁盘除外）：顶替掉的话，源连不上会被说成 404，启动时认不出离线，批量池也不再收尾重试。`maven-metadata.xml` 它有，但那是同步时的快照，列不出之后发布的加载器版本，所以也不加，BMCLAPI 取不到时直接问官方。Fabric 加载器与 intermediary、部分旧版 Forge 的库、取不到 `.sha1` 的 installer 不带哈希，同样可以从 MirrorZ 取：内容与 BMCLAPI 是同一份，BMCLAPI 自己也会把请求转到这些学校的镜像。
- OptiFine 只从 BMCLAPI 取：官方站点只有带跳转的下载页，MirrorZ 也没有这些文件，所以不看下载源设置，没有备用源。版本列表取 `/optifine/versionList`，文件取 `/maven/com/optifine/<列表里的 mcversion>/<文件名>`（列表把 1.8、1.9 写成 `1.8.0`、`1.9.0`，地址照列表写，认游戏版本时去掉 `.0`）。列表不带哈希：下载前不跟随跳转发一个 HEAD，读入口在 302 上给的 `x-bmclapi-hash`，40 位按 sha1、32 位按 md5 校验，旧版本的文件只给 md5，下载任务因此另有 `md5` 一项，已就绪判定与落位校验同 sha1；头不在时只核对 jar 里的版本。有的节点回 200 加一页验证页面，哈希对不上照常重试；下好后读 jar 里 OptiFine 自己写的版本号（`Config` 类里的 `OptiFine_<mc>_<版本号>`），对不上时删掉报 `OptiFineJarMismatch`。
- 元数据回退：版本清单、版本 JSON、Fabric / Quilt meta、Forge / NeoForge 的 Maven 元数据经 `petalfall-install` 的 `get_json_from`、`get_decoded_from` 按源计划逐个候选尝试。连接失败、5xx 与解析失败都换下一个：镜像偶尔回 200 加一页错误提示。换源的代价要小：后面还有候选可换时，非末位候选只试一次、不退避重试，响应头限时 5 秒，超时报 `NoResponse` 换下一个；只限响应头，响应体慢是线路慢而不是不通，不换走；末位候选没得换，保留完整的退避重试。取消不换源，也不进错误汇总。全部失败时，两个及以上候选报 `AllSourcesFailed`（按尝试顺序带上每个候选的失败原因），只有一个候选时原样报它的错误。Java 运行时清单同样按源回退，`petalfall-java` 有自己的 `AllSourcesFailed`。
- 吞吐看门狗（`petalfall-download` 的 `watchdog.rs`）：HTTP 客户端只有连接超时与读间隔超时，一个每秒只吐几 KB 的终点触发不了它们。看门狗盯声明大小超过 1 MiB 的文件（`WATCHDOG_MIN_FILE_SIZE`；大小未知的不盯），只管网络传输段，合并、校验、落位不计时。每秒采样一次（`WATCHDOG_TICK`），观察满 15 秒的窗口（`SLOW_WINDOW`）才可能判慢。判慢要同时满足两条：
  1. 本传输的窗口平均速度严格低于 32 KiB/s（`SLOW_BYTES_PER_SEC`）。这只是必要条件：默认 64 并发时，总速率约 2 MiB/s 就会把每条摊到它以下。
  2. 这笔账算得到谁头上（`Tally::blame`）。窗口里只有这一个传输的连接时算终点；总速率严格低于 128 KiB/s（`LINK_FLOOR_BYTES_PER_SEC`，约 1 Mbit/s）时算链路（`SlowCause::Link`），这种线路上份额抖得厉害，先于份额判定；总速率正常而本传输不到公平份额的一半时算终点（`SlowCause::Endpoint`）；其余情况是带宽被大家分走了，不判慢。

  份额按连接数分，本传输独占几条连接就算几份：TCP 公平的单位是连接，按文件数算时，开八条连接的大文件旁边的单连接文件永远拿不到一半。连接按真实的 TCP 连接数：连接池不报告连接数，按 hyper-util 的建连规则推（`Carrier::of`）。HTTP/1.1 的连接同一时刻只答一个请求，在读的响应体一路一条；HTTP/2 下同一个客户端发往同一个源站的请求共用一条连接，由客户端序号加源站认出，不论跑着几路都只算一条。与别的传输共用的连接只算进链路的连接总数，不给本传输记份额：同一条连接上几路怎么分带宽由服务端调度，RFC 9218 建议同一紧急度的非增量响应一个接一个发，不带优先级信号的请求默认就是这一级，排在后面的那一路可能整个窗口都拿不到字节，终点却一直在满速给同一条连接上的别人送数据。只跑着本传输自己几路的连接整条归它。代价是：慢的 HTTP/2 源站上，一个传输的几路全挤在共用连接上时，份额判定不到它头上，只剩总速率见底按链路判慢这一条。连接数在窗口内累加：别的文件在窗口后半段下完时当前连接数已经掉下去，用它算份额会虚高。计量（`LinkMeter`）放在 `SourceHealth` 上：门面每批新装配一个下载池但共用一张健康表，同时跑的几个池算同一条链路。

  判慢后放弃当前终点，向原地址重新取一个终点（BMCLAPI 这类分发入口每次都可能跳到不同节点），已完整的分片保留，只续传没下完的。每个源每次尝试最多换 2 次（`MAX_ENDPOINT_SWITCHES`），计数按源持有，重试与分片回退都不清零。额度用完、或原地址跳回同一个节点时报 `SlowEndpoint` 交给换源；重新取终点本身失败时原样报那个错误。已是最后一个源、送数据的终点又与原地址同一个节点（CurseForge、Modrinth 的 CDN 这类不跳转的源）时，判慢换不来任何东西，这次传输不武装看门狗：分片路径解完跳转就定，单流路径响应头到了才定，定了就连同令牌撤掉。已是最后一个源时关掉看门狗在当前终点上续传；后面的源都失败时（镜像还没同步到的新文件回 404 就是这样）回到先前判慢的源，关掉看门狗下完，慢也装上。`SlowCause::Link` 的判慢同样换源，但不记主机的账（`Error::is_host_fault`），正常的主机不会被熔断沉底。

  窗口里有读取在下载闸前等过（见下一条），或本文件所在的任务暂停过（见下面的暂停），或本文件一路也没在读、又有请求在排队等连接名额，这个窗口不判慢：限速占满时总速率本来就到不了链路下限，各条的份额也由闸上的排队决定，哪一条都算不到终点或链路头上；暂停期间本来就没有字节；排队等名额时等的是落樱自己的名额。闸是全局的，别的批次在闸前等也算，宁可少判；排队等名额只看本文件自己，别的文件在排队时，占着名额却一个字节都收不到的那几条照常判。

  文件级看门狗没武装（终点换不出去，或文件不到 1 MiB）时，慢的可能只是那一条连接，由读响应体的循环按 `StreamPace` 盯每条响应流：最近 15 秒平均低于 32 KiB/s，且不到线路每条连接分到的速度（`LinkMeter::share_peak`，总速率除以在读的连接数、抹平几秒后取最近 3 分钟的峰值）的一半，就丢下这条连接，经 `Resume::reopen` 从断点另起一条，已写的字节与摘要接着用。整条线路都慢时人人都分不到多少，峰值的一半也低，因此不折腾；照现在的速度 5 秒内读得完的、窗口里在闸前等过或暂停过的、大小未知的都不换，每条响应流最多换 8 次，服务器不给分段要从头来的换一次就不再换。续传的那个请求用现建的客户端发（`Downloader::with_fresh_clients`：普通与带凭据的请求各一个工厂，门面用共享客户端的同一份 `HttpConfig` 建，代理与 UA 一致；受守卫的按 `with_guarded` 装入的配置与是否放行局域网现建，主机策略与凭据作用域照样逐跳核对），只给这条流用，流读完随它丢掉，再换再建。名额照样在闸上占，合计在途请求数不变，只是不按号选客户端；看门狗把它认作一条独立的连接（`LaneGroup::Fresh`，各有编号），不与组内哪一条混为一谈。不换到组内别的客户端：组内的连接有快有慢，按号换过去的可能又是一条慢的，现建的才确定是一条新连接。没装工厂（直接用引擎的测试）时照旧按名额的号选组内客户端；现建失败不算下载失败，记一条警告，这一次改用组内的客户端。门槛都在 `WatchdogConfig`。
- 下载闸与限速（`petalfall-download` 的 `gate.rs`）：设置里的「限制下载速度」（`limit_download_speed`、`download_speed_limit`，字节/秒，默认关、上限 4 MiB/s，关着时上限照存）。全部下载读响应体之前都过同一个 `DownloadGate`：门面持有一个（`Petalfall::download_gate`），装配下载池时经 `Downloader::with_gate` 装上，随快照共享；`set_download_speed_limit` 只改配置，存盘成功、换进门面之后由 `sync_download_gate` 改这一个闸（在副本上就改的话，存盘失败时界面退回原值，下载却按没存进去的设置限速），正在跑的下载下一块就按新限额排，改成不限速时在等的立刻放行。`stream_to_file` 每读一块之前 `GateTicket::admit`，读到即 `charge`：先读后付，记账后的总数就是这一路的号，额度涨到它才放下一块，各路按号轮流；新开的一路以发票那一刻的总账为号，第一块同样排队，否则一块就读完的小文件成批下载时不受限；额度最多攒一秒。读取超时只在等下一块时计时，在闸前等不算。闸前有读取在等的累计时长记在 `DownloadGate::held`，看门狗与批量池的停滞截止（`with_stall_cutoff`，闸前在等不算没有进展）凭它认出慢是自己限的。元数据、测速探针与清单这类小请求不过闸。

  限得低时同时占着的连接也跟着压：上限是限额除以每条连接的最低速度 32 KiB/s（`CONNECTION_FLOOR_BYTES_PER_SEC`），至少 1 条，设置页最低的 0.1 MB/s 只剩 3 条。限速本来就是瓶颈，总速度不变；不压的话几十路分一点额度，HTTP/1.1 下被拦住的读取一次能读约 400 KB（hyper 的读缓冲上限），同一条连接要隔几分钟才读一次，会被服务器按发送超时断开，自更新包的下载也要在闸前排很久。上限按请求算名额：引擎每发一个请求（解终点、整文件、每个分片、暂停后的续传）之前先在闸上占一个（`Route::get` 里的 `DownloadGate::seat`），名额跟着响应走，响应体读完或中途放下时让出。同一个闸上的全部任务合计：分片下载的大文件每片各算一条，下载队列同时跑着几个任务也不会成倍。名额按来的先后发，后来的不插队，等着的被取消时让出位置。暂停的任务不占名额：`Route::get` 等到继续才去占，等名额时暂停了就不等了，`stream_to_file` 一暂停就连同名额一起放下。不限速时名额照记不拦，转为限速时已经占着的照样算数，让出到上限以下才再发；限额改低时同样不收回已占的名额，改高或取消限速时等着的立刻按新上限放行。同一个文件的几路一路一路地占，不会占着一个再等另一个，各文件、各任务之间不会互相卡死。等名额的时长不计入 `DownloadGate::held`：占着名额的连接在按限额读时闸前本来就有读取在等，它们一个字节都收不到（线路挂着）时排队的再多也不是限速造成的，算进去的话只要有请求在排队，停滞截止、自更新的 `StallWatch` 与看门狗就都不判。看门狗另按文件看排队（`FileProgress::queued_for_seat`），见上一条。自更新包由插件自己读，只过闸不占名额，限速时最多比上限多这一条。

  批量池派文件时另按同一个数封顶（`DownloadGate::capped_concurrency`），排着等名额的文件不必一下子派出几十个：每派一个文件之前按闸此刻的限额算，限额在一批下到一半时改低，等在下的文件减下来再派；改高或取消限速，立刻多派。这个数只管各个批量池自己派几个文件，连接的上限以名额为准。
- 下载组（`petalfall-download` 的 `group.rs`、`merge.rs`）：装一个实例时游戏本体、资源、加载器、Java 与整合包的文件同时下，各是各的一批（失败各算各的、各自收尾重试），批量池经 `DownloadPool::with_group` 加入同一个 `DownloadGroup`。组管两件事：
  - 文件名额合用：同时在下的文件合计不超过一批该有的数（组的并发与这一批自己的并发取小，再按闸的限额封顶，见上一条），不因为分成几批就成倍。名额按档发（`BatchPriority`）：`Blocking` 是有后续步骤等着它下完的（客户端 jar、库、加载器安装器、Java），`Assets` 是资源文件，`Bulk` 是下完就完了的（整合包的 Mod）；在下的总数低于上限、又没有更靠前的档在等才放行，同一档里先来先得。资源排在 `Bulk` 前面：几千个小文件一下就完，跟几百个大文件轮流拿名额反而要陪到最后。后面还有步骤等着的一路开工时另占一个预留（`DownloadGroup::reserve`，`StageHold::reserve`），留出四分之一的名额，预留在时 `Bulk` 占不到：批量池按文件从大到小派，Mod 那一批先开工就会占满全部名额，线路慢时一占几分钟，加载器的处理器就跟着干等。
  - 进度合成一份：每批照旧各自累加、各起采样器，推送时由组把全部成员重新加一遍、经组的观察者发出；下完的批留在组里，计数不再变、照算，进度条不会在某一批下完时倒退。`seal`（「下载所需文件」一步过去时调，见「长任务」）之后才开始的批不再并进来、各报各的：那时界面已在下一步，这一步的进度不该再动；已经并进来的照旧算；名额 seal 之后照旧合用。
- 一路失败另一路停下（`petalfall-download` 的 `join.rs`，`join_or_stop`）：几路同时下时，一路失败就触发只管这几路的子令牌，再等另一路自己收尾，不直接丢下它的 future：停下的下载要清掉临时文件。两路都失败时交出先失败的那一个；因叫停而停下的取消不算失败原因，被叫停的一路收尾时撞上真错误也报真错误，只有两路都是取消（玩家取消了任务）才报取消。子令牌不能换成整个任务的令牌：失败也会触发它，任务后面的步骤就都停了。整个任务取消时子令牌跟着取消。
- 分片从断点续传（`engine.rs` 的 `resume_point`）：网络中断、换终点或重跑时，没下完的分片按分片文件的实际长度从断点发 Range 接着下（写盘缓冲里没落下去的字节失败时已丢，本就不在文件里）。只有带校验值的任务才接：接错了由合并后的校验认出，校验不过时清掉全部分片从头来；没有任何校验值的任务接错了没有东西认得出来，没下完的分片从头下。分片文件不在、已经写满或长出分片的同样从头下。
- 暂停（`petalfall-download` 的 `pause.rs`）：每个任务一个 `PauseSwitch`，命令层随任务登记，经 `Petalfall::with_pause` 挂到快照上，装配下载池时经 `Downloader::with_pause` 装上。暂停期间批量池不派新文件（连本地已有文件的校验都不做），`Route::get` 不发请求、发出去还没回响应头的那一次作废，`stream_to_file` 读每一块时与暂停赛跑，一暂停就丢掉响应、断开连接，已写下的字节留在临时文件与分片文件里。继续后从断点接着取：在原终点上发 `Range: bytes=<断点>-<末尾>`，回 206 接着写；原终点不再接受（带签名的节点地址过期、节点下线）就向原地址重新解一次终点再发；整文件的终点回 200（服务器不给分段）时清空已写的，摘要与已计入的有效字节一并作废，从头再写；分片回 200 报 `RangeUnsupported`，照常回退整文件。暂停不是失败：不算重试，不换源，看门狗与停滞截止凭 `PauseSwitch::held`（暂停累计时长，与 `DownloadGate::held` 相加）把暂停的窗口当作没有判据；取消照常，等着继续时同样响应。不下载的步骤（执行加载器安装器、解压、落位）不看开关，照常做完，到下一次下载前停住；所以暂停着的任务也可能就此做完。限速闸只让读取排队，暂停要断开连接，两者分开实现。
- 按声明大小截断（`engine.rs` 的 `stream_to_file`）：声明了大小的任务，响应体超过声明值即中止，超出的那一段不写盘、不计进进度，已写的部分随即删掉，报 `SizeMismatch`。分片按请求的范围长度截断，服务端不认 Range、回整个文件时按声明的大小截断。分片之前先解终点（`probe_final_url`）：发 `Range: bytes=0-0` 照常跟随跳转，206 即终点且认分段，各分片一视同仁、完整的跳过；200 即终点不认分段，整个文件一次取。不用不带 Range 的完整 GET 解：服务器回响应头时已往连接里塞了最多一个流窗口的文件内容，丢掉全是废数据，HTTP/2 下复用这条连接的分片还要排在它后面。带 Range 回 4xx（401、416 除外）时对这一轮起点发一次不带 Range、不跟随跳转的 GET（自动跳转的任务借不跳转的那组客户端），3xx 取 Location 再解，2xx 即地址可用、不认分段；CurseForge 的 `edge.forgecdn.net` 对带 Range 的请求直接回 404、不跳转，靠的就是这一步。删掉已写的部分是因为超长的分片可能恰好已写满整片长度，留着会被续传当成完整的分片复用。不分主机，凡声明了大小的任务都截断：超长的响应体原本也会在下完之后比大小时报 `SizeMismatch`、产物删掉，截断只是把这个必然的失败提前到多写之前，成功路径不变。没声明大小的任务不截断。
- 带作用域的下载凭据（`petalfall-download` 的 `credential.rs`）：平台给出的 CurseForge CDN 地址，落樱下载时带上与 API 相同的 `x-api-key`。任务经 `DownloadTask::with_credential` 挂上 `DownloadCredential`，凭据自带作用域（`CredentialScope`）：`curseforge_cdn()` 只认 https 下的 `forgecdn.net` 及其全部子域。资源与平台整合包本体、Mod、整合包里的文件三条下载路径都挂这份凭据（`Petalfall::curseforge_credential`），只有一个例外：按文件编号拼出的地址探测与下载都不带 `x-api-key`（见下文「拼出的 CurseForge 地址」一条）。文件对象没给地址时补到的地址经 `FallbackUrl::into_task` 建任务，凭据按地址的来源挂：download-url 端点给的（`FallbackUrl::Endpoint`）与文件对象自带的地址同等对待、照常挂，拼出的（`FallbackUrl::Derived`）不挂。
- 逐跳跳转：reqwest 跨主机跳转时只摘掉 Authorization、Cookie 等标准敏感头，自定义的 `x-api-key` 会被原样带到下一跳。所以带凭据的任务换用不自动跟随跳转的客户端（`petalfall_base::http::build_manual_redirect_client`，门面的 `http_manual`），由引擎逐跳跟随 301、302、303、307、308，最多 10 跳（`follow_redirects`）。每一跳、每个候选源各自判定带不带头，跳到作用域外的主机、改写到镜像时都不带。带了凭据的那一跳回 401 时报 `CredentialRejected`：不重试、不换源、不回退整文件、不记健康账，命令层报 `curseforge_key_rejected`。没带凭据的那一跳回 401 按普通状态码处理。整合包摘要的范围读取走同一套规则（`credentialed_get`）。
- 拼出的 CurseForge 地址（`petalfall-modplatform` 的 `CurseForgeClient::derived_download_url`、`probe_derived_download`，`petalfall-core` 的 `resources.rs` 里的 `curseforge_fallback_url`）：作者关掉了第三方分发的文件，文件对象与 download-url 端点都不给地址，文件却仍在 CDN 上。设置 `download_restricted_curseforge_files` 开着时（默认关），端点也拿不到地址（403、404、空串或纯空白）才按 `https://edge.forgecdn.net/files/{编号整除 1000}/{编号除以 1000 的余数}/{转义后的文件名}` 拼出地址：余数不补零（9752012 落在 `9752/12`），不是取编号的前几位；文件名按 UTF-8 逐字节写成小写十六进制的 `%xx`，只有字母数字与 `-_.!*()` 原样保留，空格是 `%20`、加号是 `%2b`。编号小于 1000，或文件名为空、是 `.` / `..`、含 `/`、`\` 或控制字符时不拼，照旧报受限。这套规律是拿平台给出的地址逐字节核对出来的，平台没有承诺过，所以拼出的地址只是候选：下载前先探测，建任务时与端点给的地址同一个建法，照样带上大小与 sha1（资源与整合包两条路径经 `task_for_file_url` 取文件对象里的，Mod 那条经 `ModVersionInfo::task_for_url` 取版本信息里的），下载后的校验不变。开关关着时不拼地址、不发探测请求，行为与没有这项设置时相同。
  - 探测发一个 HEAD，跟随跳转看最终状态：2xx 算能下；401、403、404、410 算不能下，照旧报 `distribution_blocked`，走手动下载与认领；其余状态报 `Status`、传输失败报 `Http`，照常冒泡，不当成不能下：否则一次网络抖动就会让用户去手动下载本来能自动下的文件。可重试的（5xx、429、408、超时与连接类）照样退避重试，但比别的请求收得紧：每次尝试限时 10 秒，最多试 2 次。探测只取响应头，用不着长时限；它又挡在预览与导入前面，CDN 不应答时要尽快报错，不让用户干等。探测打的是 CDN，不经元数据请求的节流闸。用 HEAD 而不是带 Range 的 GET：`edge.forgecdn.net` 对带 Range 的请求回 404，会把能下的文件判成不能下。
  - 探测交回跟随跳转后的最终地址（`FallbackUrl::Derived` 装的就是它），之后的下载与整合包摘要的范围读取都对它发，不再碰拼出的地址：第一跳 `edge.forgecdn.net` 对带 Range 的请求直接回 404、不跳转，拿拼出的地址做范围读取要先被拒一次、再问一次跳转；跳转后的 `mediafilez.forgecdn.net` 对范围请求正常回 206。最终地址交回前先查主机：须在 https 下的 `forgecdn.net` 及其子域之内（与 `CredentialScope::curseforge_cdn()` 同一个范围）；与拼地址用的 CDN 根同源的也放行，这一条只在测试把 CDN 根换成本地服务器时用得上。跳到别处时报 `Status`（地址是跳到的那一个），不把用户的下载带到平台之外的主机。
  - 探测与下载都不带 key：这些文件的作者没有开放第三方分发，不该以落樱那把 key 的名义去取。任务不挂凭据，走共享客户端；探测时由 reqwest 自动跟随 `edge.forgecdn.net` 到 `mediafilez.forgecdn.net` 的跳转；reqwest 跟随跳转时不摘自定义头，请求上本来就没有这个头，也就不会被带到下一跳。平台整合包摘要读这样的包本体时，范围读取同样走共享客户端、不带 key。
- 排查日志：启动器日志默认只记 INFO 及以上（`logging.rs` 的 `petalfall=info`），诊断包里查下载失败只能靠这一级的几行，所以：
  - 测速得出结论时记一行 INFO「下载源测速完成，按首字节时间排定先后」：`probes` 是各源按探测先后的时延（测不出为 `None`），`order` 是排定的先后；各源都测不出时那条 WARN 带上兜底顺序 `order`。读缓存不记。测不出的源各记一行 INFO 说明原因：非 2xx（状态码，以及对端地址与类别，见下）、请求失败（原因链）、超时（时限）。一轮测速只有几个源，不是逐文件。
  - 换源、确定性终止、回到慢源后仍失败、分片失败、分片回退与整文件回退、探测最终地址失败这几条日志的 `error` 经 `error_with_causes` 带上整条原因链：连接被重置、连接超时这类系统错误（`os error 10054`、`10060`）在里层，只记最外层时只看得到「HTTP 请求失败」。元数据与 Java 运行时清单的换源告警同样带原因链。
  - 出错的连接拿得到对端地址时，这几条日志另带 `remote`（地址）与 `remote_kind`（类别）。对端地址存在 `Error::Request` 的 `remote` 里，不进 Display，界面与命令层的原因链不变；只有响应头已到、读响应体时断开才有，连不上、TLS 握手失败时 reqwest 不给地址，两个字段都不出现。直连时是下载服务器，走代理时是代理。诊断包按脱敏规则 12 把回环以外的地址换成 `<IP>`，类别里不含地址、留得下来，凭它分清连接落在了哪里（`peer_kind`）：`loopback` 是本机的代理；`private` 判定同 `net_guard::is_lan_ip`，是局域网里的代理或路由器；`fake_ip_range` 是 `198.18.0.0/15`，这一段不在公网上路由，假 IP 模式的代理默认把域名都解析到这里；其余为 `public`。IPv4 映射的 IPv6 地址按 IPv4 归类。
  - 每批结束记一行 INFO「批量下载结束」：文件数、成功、失败、救回、收尾重试轮数、有效与实传字节、耗时（`elapsed_ms`）。单个文件成功不记 INFO。

### 账户续期

启动前与账户页手动刷新共用一套续期：微软账户的 Minecraft 令牌过期才用 refresh token 重走令牌链，外置账户先校验令牌、无效再刷新。同一账户的续期按账户排队（`core/auth.rs` 的续期闸，键是数据目录加账户 uuid，不同凭据库的同名账户互不等待），进队后以账户库里此刻的凭据为准，两边不会拿同一份旧令牌各刷一次、后到的一方被服务器拒掉。服务器判定凭据失效时，只有库里仍是被拒的那一份才把账户落成 `expired`：等回音期间用户重新登录过，新凭据不受影响。

手动刷新外置账户时先校验令牌：仍有效就只从会话服务器更新角色名、皮肤与披风、记一次验证时刻，不轮换令牌（刷新会让正在运行的游戏手里的旧令牌当场作废）；失效才刷新。校验本身遇到服务故障（`ServiceUnavailable`）时照实报错，不接着刷新，令牌与账户库都不动。档案取不到（连不上、服务器出错）时角色名、皮肤与披风保持原样，角色在服务器上已不存在（204）时才把皮肤与披风一起清掉，刷新令牌那条路同样如此。

续期联网的部分跑在独立任务里（`Petalfall::renew_detached`）：排闸、读库、联网、落盘一口气做完，续期闸也由任务持有。调用方被取消（快照上的取消令牌触发，或 future 被丢弃）时立刻以 `cancelled` 返回，续期照样跑完落盘：外置刷新与微软令牌链一发出请求，服务器那边的旧凭据就可能作废，新凭据只在回音里。所以续期用的微软令牌链不挂取消令牌（设备码登录仍挂）；已经取消了才来的续期不开始。服务故障的退避重试同样在这个任务里跑完，调用方取消时不等它，排在后面的续期等它结束才读库。

新凭据一到手先落盘，再做后面的联网：微软 refresh token 换出来就写库，令牌链后面（XBL、XSTS）失败也不丢；外置刷新成功后先写令牌，再查会话服务器的角色档案。这两处写回都以库里还是换出它的那一份为条件，等回音期间用户重新登录过的话新登录优先。

启动器开着时还会在后台提前续期（`Petalfall::renew_current_ahead`，由外壳的 `renew_ahead_in_background` 驱动）：打开时查一次，之后每 15 分钟查一次，当前账户是微软账户、没被判定要重新登录、Minecraft 令牌 30 分钟内到期时就续。令牌只有一天的有效期，令牌链又是串行的几次 HTTPS 往返，不提前续的话一天玩一次的人每次点启动都要先等几秒。外置账户不提前续：令牌有没有失效在本地看不出来，启动时无论如何要校验一次。后台续期与启动前、手动刷新排同一把续期闸，点启动时后台正在续，启动等它落盘后直接用新令牌；后台续不了只记日志，启动时照常再续，失败按上面的失败码报给玩家。提前量（`RENEW_AHEAD_WITHIN`）与检查间隔（`RENEW_AHEAD_CHECK_EVERY`）都在 `core/auth.rs`，编译期断言提前量大于间隔，两次检查之间令牌才不会过期；两边的判定都扣同一个 60 秒余量，互相抵消。

后台改写了账户记录之后，门面发一条账户变更通知（`core/auth.rs` 的 `AccountChanges`，广播通道挂在门面上随快照共享），外壳开机时在任何后台续期之前订阅，转成 `petalfall://account-changed` 推给前端，负载是改了的账户 uuid（`events.rs` 的 `forward_account_changes`）；通知积压、有几条被挤掉时负载的 uuid 为 null，前端整份重读账户列表，所有账户的皮肤查询都失效重取。发通知的是界面不知情的三处：后台提前续期续成了，或把账户判成要重新登录；启动前的验证与续期联网改写了记录（续出新令牌、名字、皮肤与披风，记下验证时刻，或落成失效）；启动时外置令牌校验有效，在后台顺带取一次角色档案，名字、皮肤或披风有一样变了才发。账户页的刷新、登录、切换与删除由界面发起，做完就重读，不发。前端收到后重读账户列表，并让这个账户的 `skin:<uuid>` 失效重取，档案后来取到的皮肤、披风与改过的名字不必等手动刷新、重新登录或重启。

启动时的那次档案同步（`sync_authlib_profile_in_background`）不在启动的关键路径上：校验通过、记下验证时刻就往下走，同步在独立任务里跑，取不到档案、写不回去都只记 warn。校验有效时不刷新令牌，不顺带取的话，登录时没取到档案的外置账户要等令牌失效才换上真皮肤。同步只改名字、皮肤与披风，不碰状态与验证时刻：同步期间别处的刷新判了令牌失效，也不会被它改回正常。同一账户同一时刻只跑一份（`PROFILE_SYNCS`，键与续期闸相同），连着点几次启动不会叠出几个档案请求；它不排续期闸，慢吞吞的档案接口挡不住下一次启动。

后台续期因网络或登录服务故障（`Http`、`ServiceUnavailable`）失败时，原错误留在进程里，排在它后面等闸的启动拿到闸后取走直接报，不再从头重试一轮：网络卡住时一轮带退避重试的令牌链要跑上一分钟，再来一轮玩家就要等两分钟，结论多半一样。只认启动开始排队之后才失败的那一次，更早的失败那时没人在等，启动照常自己续。排队期间被取消的启动，它留在闸前的那次续期拿到闸也不开始，不取走这个错误，留给后面还在等的启动。其余失败（凭据失效等）照常返回给外壳记日志。

退出前（`RunEvent::Exit`，以及 Windows 上自更新拉起安装程序之前，两处都经 `exit::persist_before_exit`）关上外置令牌轮换的闸，再最多等 3 秒，让进行中的轮换落盘（`RotationGate::stop`）。闸挂在门面上随快照共享，外壳在常驻门面旁另留一份（`Facade::rotation_gate`），关闸不经门面锁。关闸与登记在同一把锁里改：一次外置刷新要么在关闸前登记，退出等它落盘；要么在关闸后被拒，根本不发刷新请求，旧令牌原样留着，下次再续。校验令牌那一程不改凭据、不登记，退出不等它；只计数不关闸的话，还在校验的续期没被计入，退出读到 0 就往下走，随后发出的刷新让旧令牌作废，新令牌赶不上进程退出。登记从发刷新请求之前开始，新令牌一落盘就注销，不等其后的档案查询。拉起安装程序失败、进程接着跑时撤销自更新那一次关闸（`RotationGate::resume`）：关闸按次数记，每次都撤销了才重新开闸，正常退出已经关上的闸不会被它打开。只管外置刷新：它会让旧令牌当场作废，新令牌没落盘就要重新登录。微软换发新令牌时不作废旧的 refresh token，打断了也只是下次再续一遍，不让退出等它：退出拖得越久，期间再次打开落樱的人就要等得越久（新进程等这个进程退出后才接手，见 `single_instance.rs`）。不为此弹关窗确认。

启动时账户验证单列为第 0 阶段「验证账户」。要联网时（微软令牌已过期，或外置账户）会话日志先写一行在续期或在校验，结束时把排队等别的续期与自己联网分开写用时，没完成的写「账户验证未完成」；沿用了后台刚失败的结果时写明没有再联网。令牌链每一步的用时、要退避重试的失败记在启动器日志里，是否重试由重试机制回调告知（`retry_async_notify`），日志里不出现令牌。

微软令牌端点回 `interaction_required` / `consent_required` 等需要用户在浏览器里操作的错误判为需要重新登录，回 `temporarily_unavailable` 按退避重试，退避用完报 `ServiceUnavailable`。外置账号密码认证回 429 时，带 Yggdrasil 错误体的原样报出且不重试（登录弹窗要原位显示服务器的说明），没有错误体的才算服务故障；刷新、校验的 429 一律算服务故障。启动前续期的失败只有五种给启动失败码：凭据失效（`ReloginRequired`）给 `account_relogin`，连不上（`Http`）给 `account_refresh_network`，登录服务故障（`ServiceUnavailable`：微软或外置验证服务器回 5xx、429，退避重试过仍不行）给 `account_service_down`，应用未获批准（`AppNotApproved`）给 `account_app_not_approved`，这个版本没有 `client_id`（`MsaClientIdMissing`）给 `account_client_id_missing`；`account_refresh_network`、`account_service_down` 不碰账户库，账户还是好的，可以稍后重试或先以离线方式进单人；`account_app_not_approved`、`account_client_id_missing` 同样不碰账户库，但换一个已获批准的 `client_id` 或填上一个才能解决，重试多少次都一样，也不放行以离线方式进单人。封禁、未购买、响应解析不了、凭据库读写失败、取消都不是重新登录能解决的，按账户错误码与原文原样报出。读外置验证服务器元数据失败时同理：连不上给 `account_refresh_network`，根地址回 5xx、429 报 `ServiceUnavailable`，给 `account_service_down`，都记进账户失败、可以以离线方式进单人；回别的非 2xx 或内容不对是 `NotYggdrasilServer`，按账户错误码原样报出。查 authlib-injector 最新构建与预取元数据不走下载池，各自包上取消令牌，点取消不用等连接超时。

### 更换皮肤

微软与外置登录账户可以在账户页换皮肤：上传一张本机 PNG，或恢复默认皮肤（外置登录是清除皮肤）。离线账户没有可写的档案服务，游戏按 UUID 自己定默认皮肤，不出入口；已失效的账户要先重新登录，同样不出。门面再查一次，这两类报 `SkinChangeRefused`，命令层给 `invalid_argument`，`detail` 为 `{ field: "accountUuid", reason, uuid }`，`reason` 取 `offline`、`expired`。

写接口在 `petalfall-auth`，两边共用的部分在 `texture.rs`：

- 正版：`POST {minecraft_base}/minecraft/profile/skins`，multipart 两段 `variant`（`classic` / `slim`，`skin_variant` 与读档案的体型映射互逆）与 `file`；恢复默认是 `DELETE {minecraft_base}/minecraft/profile/skins/active`。Bearer 为 Minecraft 令牌。
- 外置：`PUT {API 根地址}api/user/profile/{无连字符的 uuid}/skin`，multipart 两段 `model`（细臂 `slim`、宽臂空串）与 `file`；清除是对同一路径 `DELETE`。Bearer 为 access token。
- 文件段固定文件名 `skin.png`、`Content-Type: image/png`（`png_part`）：规范允许服务器拿文件名当备注（有的皮肤站用作衣柜里的材质名），本地文件名常带真名，不发。请求体用 reqwest 的 `multipart` 特性拼，不手写。
- 回音（`WriteReply`）：2xx 且正文是档案（只有正版给）为 `Profile`，带整份档案（`MinecraftProfile`：此刻启用的皮肤与披风，以及拥有的全部披风）；2xx 而正文不是档案（外置规范的 204，正版的空正文）为 `Accepted`；401 为 `Unauthorized`。其余走错误：发送失败与超时为 `Http`；429 为 `RateLimited`，先于 5xx 判，不并进 `ServiceUnavailable`；5xx 为 `ServiceUnavailable`；正版 403 且正文含 Invalid app registration 为 `AppNotApproved`（与 Xbox 登录那一步同一认法），别的非 2xx 正文带 `errorMessage` 或 `error` 为 `TextureRejected`（带服务器原文），都没有为 `Response`（`HTTP {状态码}`）；外置的非 2xx 正文是 Yggdrasil 错误格式时为 `Yggdrasil`，否则为 `Response`。

写请求只发一次：不经 `retry_async`，也不经令牌链的退避重试。皮肤接口没有事务，重发就是再换一次，外置站点可能再扣一次积分、往衣柜里再存一张；对 Mojang 成批地收 429 还可能被临时封禁。每次写请求另设 30 秒的整体时限（`SKIN_WRITE_TIMEOUT`）：共享客户端只限连接与两次读取的间隔，服务器一点点回字节时请求可以一直不结束，而写请求占着这个账户的续期闸。401 时至多再发一次：正版用 refresh token 重走一次令牌链后重发，第二次仍是 401 报 `Response`，detail 为 `HTTP 401`；外置先校验令牌，仍有效时报 `Response`，detail 为「验证服务器拒绝了令牌（HTTP 401）」，不刷新：刷新会让正在运行的游戏手里的旧令牌当场作废；失效才刷新后重发，第二次仍是 401 同样报它。这几处 `Response` 的 context 按动作写「更换皮肤」或「恢复默认皮肤」。

`Petalfall::change_skin`（`core/auth/skin_change.rs`）与续期排同一把闸：和续期一样在独立任务里跑（`renew_detached`），排这个账户的续期闸（键同样是数据目录加账户 uuid），进闸后先看冷却（见下文），再读库、确保令牌、发写请求、读回、写回一口气做完。确保令牌照续期的做法：正版的 Minecraft 令牌过期才重走令牌链；外置先校验，无效才刷新，刷新照常经外置令牌轮换的闸登记，退出已关闸时报 `cancelled`。同一账户的启动、后台提前续期与手动刷新都排在它前后，不会拿同一份令牌各刷一次；调用方被取消时同续期一样先以 `cancelled` 返回，任务照样跑完写回。闸内的续期遇到凭据失效照续期的规矩把账户落成 `expired` 并报 `ReloginRequired`；写请求本身的失败一律不判令牌失效，不走被拒令牌的判定与落 `expired`：外置站点积分不够时也回 403 `ForbiddenOperationException`，原样报 `Yggdrasil` 错误，账户状态仍是正常。换皮肤的失败也不记进后台续期留给启动取走的失败（`AHEAD_FAILURES`），之后的启动照常自己续。换皮肤由界面发起，不发 `petalfall://account-changed`。

外置账户上传前再读一次会话档案，`uploadableTextures` 不含 `skin` 时报 `TextureUploadNotAllowed`，不发写请求；清除不查。`skin_upload_options` 回答这个账户能传什么，不排续期闸：正版恒为 `{ skin: true, cape: false }`，不联网（Mojang 没有上传披风的接口，正版只能在已拥有的披风里切换，见「披风」）；外置读一次会话档案的 `uploadableTextures`（逗号分隔的 `skin`、`cape`，属性不存在时按规范是都不能传），角色不存在时两项都为 false。

429 之后按账户冷却。`RateLimited` 的 `retry_after` 只认 `Retry-After` 的非负整数秒（`retry_after_secs`），HTTP 日期写法与缺省为 null。门面收到后给这个账户（键同续期闸）记一段冷却，服务器给了秒数按它，没给按 120 秒（`SKIN_COOLDOWN_DEFAULT`）；冷却期内再换直接报 `RateLimited`，`retry_after` 是剩下的秒数（向上取整，界面不会在到期前放开按钮），`step` 按这次的动作写「更换皮肤」或「恢复默认皮肤」，一个请求都不发。冷却在拿到续期闸之后才看：排在一次被限流的写请求后面的那次，拿到闸时冷却已经记下，同样不发。冷却表只在内存，重开即清：它只为限流期间不再撞上去，丢了的代价是多收一次 429，不值得落盘。前端在 `changeSkin` 收到 `RateLimited` 时按同一个默认值算出到期时刻（`state/skin-change.ts` 的 `rateLimitedUntil`），按账户记在状态层（`useSkinCooldownUntil`），这个账户换成功一次即清；弹窗关掉再打开、或从通知里换回上一张时撞上限流，到期之前弹窗的「上传」与「恢复默认皮肤」都不可用，写着剩余秒数。

结果按读回的档案判定，回音是档案时直接拿它判，`Accepted` 与超时、断开（`Http`）都读回一次档案（正版 `GET /minecraft/profile`，经令牌链同样的重试；外置读会话档案）。上传算已生效：读回的地址非空且不同于换之前，或地址相同而草稿与旧皮肤缓存的像素相同（同一张图再传一次；规范要求材质地址按内容取名，换图必换地址）。恢复默认算已生效：读回没有皮肤，或地址不同于换之前。

- 回音是档案或 `Accepted`：已生效就写回账户记录；没生效或读回失败照样报成功并带 `stale`，记录里的皮肤不动，结果里的账户从库里重读一次（这期间账户被删时为空，`notes` 同时带 `stale` 与 `account_removed`）。服务器已经收下了图，只是读回的档案落后，或站点没按规范换地址，下次刷新或续期自然换上；前端另弹一条说明。
- 回音是 `Http`：读回确认已生效就报成功，否则报 `Http`，context 改成「更换皮肤：未能确认是否已更换，已重新读取档案」（恢复默认时为「恢复默认皮肤：未能确认是否已恢复，已重新读取档案」），原因链沿用原来那个网络错误，`detail.network` 照常。
- 收到 `RateLimited` 时记下冷却再原样报出；其余错误原样报出。

写回用 `update_credential_account`，外置连同角色名一起按读回的会话档案更新。等回音期间账户被删时不写回、不报错，结果里的账户为空，库里不会冒出一个复活的账户。启动时的外置档案同步（`sync_authlib_profile_in_background`）不排续期闸，与上传撞在一起时可能把它先读到的旧皮肤写回去；下次刷新或同步就恢复，不为它另加机制。

本机图片先由 `prepare_skin_file`（`petalfall-core` 的 `art/skin_file.rs`）做成草稿，上传只发草稿的字节：

- 大小先看文件元数据，超过 1 MB（`MAX_SKIN_FILE_BYTES`，与下载远程皮肤的上限相同）不读就拒；读时多读到一个字节也按超限拒。
- 格式按文件头认，不是 PNG 报 `unsupported_format`，改了扩展名的 JPEG、WebP 在这里拦下；尺寸只读头部，不是 64 × 64 或 64 × 32 报 `bad_size`，不解码：头部可以声明任意大的尺寸。
- 在 64 × 64、1 MB 的解码限额内解码，转成 RGBA8 后重新编码，产物只有 IHDR、IDAT、IEND，图片里的文字块、EXIF、ICC 这类附加信息不会发出去。
- 给界面的体型建议：64 × 32 是旧格式，恒为宽臂；64 × 64 看宽臂才有、细臂用不到的那几块手臂像素，有不完全不透明的或全是纯黑时判细臂，否则宽臂。头像叠不叠帽子层的规则同远程皮肤。

草稿登记在外壳托管的材质服务里（`TextureService::register_draft`），键是 PNG 字节的 SHA-1，只留最近 8 张，同一张再登记挪到最新。换完之后命令层把换下的那张从皮肤缓存（`skins/<sha1(地址)>.png`）原样登记成这个账户的「上一张」（`hold_previous`）：每个账户一格，不进草稿的轮换，键同样是字节的 SHA-1，换回上一张就是把这个键交回 `upload_skin`。旧地址的缓存要到下次启动的清理（只留各账户此刻的皮肤地址）才删，换完再读与换之前读是同一份，门面因此不用持有外壳那份材质服务。草稿表、上一张、冷却与外置的上传能力都只在内存：不落盘、不新增文件或目录，账户记录的形状与数据格式号都不变；进程退出即失效，换回上一张只在本次运行内可用。

材质协议的 `/draft/<40 位小写十六进制>.png` 答草稿表与各账户的上一张：认得的键回 200 `image/png`，不认得 404，键不合规 400。键是字节的哈希，同一个键永远是同一张图，沿用协议统一的 immutable 缓存头。页面拿不到图片字节，预览经这条路径取；命令只收草稿键，页面无法把任意本机文件发往远端。

命令（`commands/skins.rs`）：

| 命令 | 出参 |
| --- | --- |
| `prepare_skin_file(path)` | `{ key, format, suggested_model, hat }`，`format` 取 `modern`、`legacy`，`suggested_model` 取 `wide`、`slim` |
| `skin_upload_options(accountUuid)` | `{ skin, cape }` |
| `upload_skin(accountUuid, draftKey, model)` | `{ skin, previous, notes }` |
| `reset_skin(accountUuid)` | 同 `upload_skin` |

`skin` 是换完之后这个账户画哪张，规则同 `skin_info`（这一步顺带把新皮肤下进缓存，下次再换时它就能当上一张），账户已被删时为 null。`previous` 按 `kind` 分三种：`skin`（带 `key` 与 `model`，可以换回）、`default`（之前没有皮肤，换回就是恢复默认）、`unavailable`（旧皮肤的缓存不在或不合规，只能恢复默认）。`notes` 取 `stale`（服务器收下了，读回的档案还不是新皮肤）与 `account_removed`（换好了，账户在等回音期间被删，没有写回）。

参数错误都是 `invalid_argument`，`detail` 为 `{ field, reason }`：

| `field` | `reason` |
| --- | --- |
| `path` | `not_absolute`（命令层判）；`unreadable`、`too_large`、`unsupported_format`、`bad_size`（另带 `width`、`height`）、`decode_failed` |
| `draftKey` | `unknown_draft`：草稿表与这个账户的上一张里都没有这个键 |
| `model` | `slim_needs_modern`：64 × 32 的旧格式配了细臂，前后端都拒，不去试探服务器 |
| `accountUuid` | `offline`、`expired`（另带 `uuid`）：`skin_upload_options`、`upload_skin`、`reset_skin` 三条都会报 |

重新编码失败是启动器自己的问题，报 `internal`，`detail.reason` 为 `encode_failed`，不带 `field`。账户不存在报 `AccountNotFound`。新增的三个账户错误码都不重试：

| 码 | 什么时候报 | `detail` |
| --- | --- | --- |
| `RateLimited` | 写接口回 429，或这个账户还在冷却期内 | `{ step, retry_after }`，`retry_after` 是秒数或 null；不带 `detail.network`：这是服务器在拒绝，不是本机连不上网 |
| `TextureRejected` | 正版材质服务拒绝了这次更换皮肤或披风（非 2xx 且正文带 `errorMessage` 或 `error`，例如切换一件这个账户没有的披风） | `{ status, error, error_message }`，`error` 可为 null，`message` 带服务器原文 |
| `TextureUploadNotAllowed` | 外置验证服务器的 `uploadableTextures` 不允许从落樱上传这种材质 | `{ texture }`，取 `skin` 或 `cape` |

前端经 `state/skin-change.ts` 碰后端，不进 `store.ts`：`changeSkin` 换好后让 `skin:<uuid>` 失效，账户页舞台、标题栏账户胶囊与主页问候卡各自重取、交叉淡化换上新皮肤，发起的弹窗已关也照做；`ReloginRequired`、`AppNotApproved`、`MsaClientIdMissing` 与刷新账户信息同样分流（前者关弹窗并重读账户列表，后两者弹带「打开设置」的通知），其余失败原样抛给弹窗。`useSkinChanging` 给入口按钮的进行中状态。立绘的皮肤来源多一种 `draft`（`art/skin/layout.ts`），地址由 `mc/art.ts` 的 `draftSkinUrl` 拼出。

### 披风

账户记录多一个可选字段 `cape`（`CapeRef { url }`：档案里此刻启用的披风），登录、续期、手动刷新与外置档案同步时和皮肤一起从档案重新算出：正版取档案 `capes[]` 里第一件 `state` 为 `ACTIVE` 的，外置取 `textures` 属性里的 `CAPE`；档案里没有披风时为 None。一次读档案得到的皮肤与披风在认证层与门面之间以 `ProfileTextures` 传，写回时两样一起更新。离线账户没有披风，不查，也没有任何披风入口。

`cape` 带 `#[serde(default)]`、为 None 时不写出。号为 1、不认识它的版本读得了新凭据库，保存一次会丢掉它，下次读档案时补回（正版在续期或手动刷新时，外置在启动时的档案同步或手动刷新时），这段时间立绘不画披风。它丢了能从远端重新取回，按「数据格式号」的判定不加号，快照样本照新形状更新。`petalfall-auth` 的 `data_format_snapshot.rs` 里留着一份加披风之前的结构，`credentials_written_now_are_read_by_versions_without_cape` 证明它读得了现在写出的凭据库，再序列化一次（模拟旧版本保存）之后现在的版本照常读出、`cape` 为 None、其余字段不变。

写接口在 `petalfall-auth`，与换皮肤共用同一个写请求助手：只发一次、整体时限 `SKIN_WRITE_TIMEOUT`、回音与错误映射同换皮肤（见「更换皮肤」）。

- 正版：Mojang 没有上传披风的接口，只能在这个账户已拥有的几件里切换。显示一件是 `PUT {minecraft_base}/minecraft/profile/capes/active`，JSON 正文 `{"capeId": <id>}`（`show_cape`）；不显示披风是对同一路径 `DELETE`（`hide_cape`）。Bearer 为 Minecraft 令牌，2xx 回整份档案。切换一件这个账户没有的披风时 Mojang 回 400，报 `TextureRejected` 带原文。
- 读拥有的披风：`fetch_minecraft_profile` 读一次完整档案（`MinecraftProfile`：名字、此刻的皮肤与披风、拥有的全部披风 `OwnedCape { id, alias, url, active }`），与令牌链的「获取游戏档案」同一请求、重试与错误映射。`state` 既不是 `ACTIVE` 也不是 `INACTIVE` 的照样列出，算没在穿，记一条 warn。
- 外置：`PUT {API 根地址}api/user/profile/{无连字符的 uuid}/cape`，multipart 只有 `file` 一段，文件名固定 `cape.png`、`Content-Type: image/png`，理由同皮肤的 `skin.png`；清除是对同一路径 `DELETE`。规范规定成功回 204。

门面的 `set_cape`（正版）、`upload_cape`、`reset_cape`（外置）与换皮肤走同一套流程：排这个账户的续期闸，进闸后看冷却，读库并拒离线与已失效，再拒账户类型对不上的（`SkinChangeRefusal::UnsupportedAccount`：正版没有上传、清除披风的接口，外置没有拥有的披风可选），确保令牌，写请求只发一次，401 至多再发一次，回音是 `Accepted` 或超时、断开时读回档案判定，写回用 `update_credential_account`，等回音期间账户被删时不写回、结果带 `account_removed`。写请求的失败同样不判令牌失效：外置站点积分不够时回的 403 `ForbiddenOperationException` 原样报出。冷却与换皮肤共用这个账户的同一格：披风收到 429 之后，冷却期内同一账户换皮肤也一个请求都不发，反过来同样，否则换个材质就能再撞一次限流。判定：

- 切换：回音或读回的档案里，此刻启用的那件的 id 等于所求算已生效；不显示披风时，档案里没有启用的披风算已生效。
- 上传：进闸后再读一次会话档案，`uploadableTextures` 不含 `cape` 时报 `TextureUploadNotAllowed`（`texture` 为 `cape`），一个写请求都不发。204 之后读回会话档案：披风地址非空且不同于换之前算已生效；「换之前」取这次查 `uploadableTextures` 时读到的那件，不取库里记的（库里的可能为空或已过时，拿它比会把读回的旧披风当成新换上的）；地址没变时拿草稿与旧披风缓存比像素，相同（同一张图再传一次）算已生效，不同带 `stale`。
- 清除：不查 `uploadableTextures`；读回的档案仍有披风时带 `stale`。

正版拥有的披风由单独的命令 `list_owned_capes` 读，不扩 `skin_upload_options` 的形状：它要联网读档案、还要下预览图，分开之后弹窗的皮肤区先出来，披风区自己显示加载。它只读：令牌过期时先经 `ensure_account_fresh` 续期，读一次档案，不写回账户，账户上的 `cape` 仍由续期与刷新更新。

远程披风的取用与皮肤同一套做法：材质服务按地址的 SHA-1 缓存在 `cache/capes/<sha1>.png`（`TextureService::cape_info`，下载时限与大小上限同皮肤，原子落盘），登记给材质协议的 `/cape/<40 位小写十六进制>.png`：认得的键回 200 `image/png`，没登记 404，键不合规 400，沿用协议统一的 immutable 缓存头。只认 64 × 32（`image_rules::validate_cape`）：高清披风、22 × 17 的旧披风与动画披风不画，记 warn。下载、校验、落盘任何一步失败都记 warn，这次回答不带披风，界面就不画；原版没有默认披风，不兜底。拥有的披风的预览经 `cape_infos` 并发准备，进同一个目录。启动时的缓存清理（`prune_capes`）只留各账户 `cape.url` 对应的文件和本次运行里已登记过的文件，拥有但没在穿的那几件的预览在下次启动时删掉，下次打开弹窗再下：清理排在选材质源之后，这几秒里打开弹窗登记的预览，前端已经拿着键，删了文件取图就是 404。准备披风持 `capes_io` 的读锁、清理持写锁，免得一张刚落盘还没登记的披风被当成没人用的删掉；账户库读不了时皮肤与披风的缓存都不清。磁盘占用卡的清理缓存（`clean_launcher_cache`）把皮肤、披风与缩略图的缓存文件一起删掉，成功后材质服务清空这三样的登记表（`forget_remote_images`），否则表里指着的文件已经不在，取图只会 404；前端同时经 `onLauncherCacheCleaned` 作废记着的缩略图登记（`mc/art.ts` 的 `forgetThumbs`），并让 `skin` 与 `capes` 开头的键失效，下次取图时重新登记、下载。

本机披风图由 `prepare_cape_file` 做成草稿，与 `prepare_skin_file` 同一条管线（先看大小、按文件头认格式、只读头部尺寸、在限额内解码、转 RGBA8 重新编码），尺寸只收 64 × 32，报错原文写「披风」。草稿进与皮肤同一张草稿表，不打种类标签：64 × 32 的图既是合法的旧格式皮肤也是合法的披风。上传时 `cape_draft_bytes` 按登记时记下的尺寸再核一次，不解码：认不出键报 `unknown_draft`，不是 64 × 32（例如拿 64 × 64 的皮肤草稿来传披风）报 `bad_size`。预览同样经 `/draft/` 取。披风没有「换回上一张」：正版切换本身一次点击就能换回，外置清除前有二次确认。

命令（`commands/capes.rs`）：

| 命令 | 出参 |
| --- | --- |
| `list_owned_capes(accountUuid)` | `[{ id, alias, active, preview }]`，`alias` 档案没给时为 null，`preview` 为 `{ sha1 }`，预览没下下来时为 null |
| `set_cape(accountUuid, capeId)` | `{ notes }`，`capeId` 为 null 即不显示披风 |
| `prepare_cape_file(path)` | `{ key }` |
| `upload_cape(accountUuid, draftKey)` | `{ notes }` |
| `reset_cape(accountUuid)` | `{ notes }` |

`notes` 的取值同换皮肤。结果不带皮肤信息：前端成功后让 `skin:<uuid>` 与 `capes:<uuid>` 失效，立绘按重取的皮肤信息换上新披风，命令层不必拼装 `skin_info`。

参数错误同样是 `invalid_argument`，`detail` 为 `{ field, reason }`：

| `field` | `reason` |
| --- | --- |
| `accountUuid` | `offline`、`expired`（同换皮肤）；`unsupported_account`：账户类型不对，`list_owned_capes`、`set_cape` 只收正版，`upload_cape`、`reset_cape` 只收外置。三者都由门面的 `SkinChangeRefused` 报出，另带 `uuid` |
| `draftKey` | `unknown_draft`；`bad_size`（另带 `width`、`height`）：草稿不是 64 × 32 |
| `path` | 同 `prepare_skin_file`，`bad_size` 指不是 64 × 32 |

账户不存在报 `AccountNotFound`，账户与服务的失败（`RateLimited`、`TextureRejected`、`TextureUploadNotAllowed` 等）同换皮肤。

前端：「更换皮肤」弹窗在皮肤区下方挂披风区（`pages/accounts/CapeSection.tsx`），披风与皮肤各自生效，不绑在同一次确认里。正版列出拥有的披风（`art/skin/CapeSwatch.tsx` 画的正面小图加名字，当前那件标出）和「不显示披风」，点一项发一次 `set_cape`；列表由 `state/queries/capes.ts` 的 `useOwnedCapes` 读，键 `capes:<uuid>`。外置按 `skin_upload_options` 的 `cape` 决定：不许时整区置灰并写明原因；许时给「选择图片」（`FILE_KINDS.cape`，弹窗的文件拖放归皮肤，披风只走选择）、草稿小图、「上传披风」与要二次确认的「清除披风」。账户类错误的分流与 429 冷却的显示同换皮肤。

换皮肤、换披风、读披风列表与读 `skin_upload_options` 遇到 `ServiceUnavailable` 时，界面写的是「皮肤服务暂时不可用」：这个错误码与登录共用，后端原文说的是登录服务，所以由 `state/skin-change.ts` 与 `state/queries/capes.ts` 经 `state/errors.ts` 的 `asSkinServiceError` 记下是这一类操作，`describeError` 据此取句。错误码、原文与 `detail` 不变，「复制错误信息」里仍是后端原文。

立绘（`AccountFigure`，账户页舞台与主页问候卡）画披风，头像（`AccountAvatar`）不画，也不请求 `/cape/`；人偶身上不画披风。披风是身后一个 10 × 16 × 1 的盒子，按 64 × 32 的披风图取 UV。它垂直挂着，不画游戏里静止时约 6 度的后倾，并比游戏里往后挪 0.25 像素让开外层衣服：这样 z = -2.25 这个平面恰好把披风与身体、四肢分开，看到背面时披风画在身体与四肢之后、头之前，否则最先画，不用逐面排序。披风位图与皮肤一起落定，只交叉淡化一次；取不到或不是 64 × 32 时不画，同一地址只告警一次。

### 安装、补全与启动的约定

- 库的校验契约：带 `downloads` 的按 sha1 与大小校验；Fabric meta 写在库条目顶层的 sha1 与大小同样带上；既无 sha1 也无大小的条目（旧版 Forge 的通用 jar 等）盘上已有即算就绪，不按坐标重拉。没写仓库地址的库按官方启动器的约定从 `https://libraries.minecraft.net/` 取。Forge installer 自带、下载地址为空的库从 installer 的 `maven/` 里解出并按 sha1 校验，盘上已就绪的不重写。
- 已知有问题的库在内存里换掉：Mojang 修库靠改写已经发布的版本 JSON，本机装好的那份不会跟着变，按它补全与启动用的一直是旧库。`petalfall-version` 的 `replace.rs` 按库坐标留一张对照表，`replace_libraries` 作用于合并后的版本 JSON，磁盘上的那份不改写。启动（`read_version_chain`）、安装与补全（`ensure_complete`）、移动实例带文件（`plan_dependencies`）与清理不再使用的文件（`clean_unused_files`）都先换再算文件，几处算出的才是同一批（后两处共用 `version_files.rs` 的 `read_chain` 与 `shared_files`，列文件用的是与安装同一组 `plan` 函数）；启动时换了库就在会话日志里写一行。现有的规则：
  - `lwjgl-freetype` 3.4.1（26.1 到 26.3 的前几个快照）与 3.4.3（26.3 的后几个测试版到 26.4 的第一个预发布版）换成 Mojang 修过字体漏洞的构建，主件与 Windows 的 x64、x86、arm64 本地库一起换。1.20.5 到 1.21.11 的 3.3.3 Mojang 没有换，这里也不换。
  - `lwjgl` 3.4.1 的主件换成同版本的 `unsafe` 构建，避开它在 Java 25 上的掉帧，只限 26.1、26.1.1、26.1.2（26.2 起 Mojang 自己换了）。版本按客户端 jar 的 sha1 认：有的启动器合并出来的版本 JSON 以实例名为 id，也不写 `clientVersion`。`unsafe` 带 classifier，去重时与原坐标不是同一个键：加载器另外指定了 `lwjgl` 的别的版本时不换，否则两份都会进 classpath。
- 版本继承合并时 `logging` 按 `client` 逐键继承，子版本空的 `"logging": {}` 不盖掉原版的日志配置。
- 资源索引读入时校验：对象的 hash 必须是 40 位十六进制，逻辑名不能为空、不能是绝对路径、不能含 `.` / `..` 段、空段、盘符或反斜杠，段尾也不能是点或空格（Windows 落盘时会去掉它们），不合格时整份索引按解析失败报错。hash 与逻辑名都会拼进落点，索引又可能来自第三方镜像。规则在 `petalfall-version` 的 `relpath`（`check_relative_path` / `check_path_segment`）里，`petalfall-java` 为守住分层另写一份同样的规则。
- 远端给的相对路径在算落点时一律逐段校验，sha1 与路径出自同一份远端文件、下载校验拦不住越界：库的 `downloads.*.path` 与由 maven 坐标算出的路径（group 每一节、artifact、version、classifier、扩展名）、旧式 natives 的 classifier、资源 hash、索引 id、日志配置名、客户端 jar 的版本 id，Forge installer 自带库的解出落点与 natives 解压时定位的 jar，以及原样拼进 `versions/<id>/` 的版本 id（版本清单条目、Fabric / Quilt meta 的 profile、Forge install_profile 的版本与游戏版本、旧版 versionInfo）。越界报 `install_unsafe_path`（`detail` 带 `entry`、`path` 与原因链），什么都不写、也不发请求；坐标缺段报坐标非法，natives 不再因此悄悄跳过。Java 运行时清单里的文件键与符号链接目标同样校验，越界仍归 `java_failed`。启动在拼 classpath 之前已经过同一份下载计划，越界的库在那里就被拒掉。
- 启动层拼 classpath 与日志配置参数时（`petalfall-launch` 的 `classpath.rs`、`command.rs`）按下载计划的同一判据再校验一次：库路径走 `check_relative_path`，maven 坐标逐段走 `check_path_segment`，日志配置名按单段校验，越界报 `LaunchError::UnsafePath`，门面归入 `version_broken`。原先的路径拆分会悄悄丢掉空段，同一份版本 JSON 补全时被拒、拼 classpath 时却被改写放行。
- 加载器版本号来自远端版本列表或导入的整合包，原样拼进安装器地址、缓存文件名与实例记录，进入安装流程前按单个路径段校验（URL 解析会规整掉反斜杠与 `..`，请求落到 maven 的别的路径上）。读整合包清单时（Modrinth 的 `dependencies`、CurseForge 的 `minecraft.modLoaders[].id`）不合格报 `modpack_manifest_invalid`，预览就能看到；新建与补全的 `InstanceRequest::validate` 报 `install_unsafe_path`，`entry` 写明是哪种加载器的版本号，不建目录、不发请求。
- 整合包清单里的游戏版本号（Modrinth 的 `dependencies.minecraft`、CurseForge 的 `minecraft.version`）同样按单个路径段校验，不合格报 `modpack_manifest_invalid`：它原样拼成 `versions/<版本号>/<版本号>.json`，导入的准备阶段就按这条路径读盘。绝对路径拼上去会把前面的游戏目录整个换掉，写成网络路径（`\\主机\共享\x`）的读一下就连到别人的机器上；带 `..` 的走出游戏目录。版本号里的空格不拦（1.14 的几个预发布版与愚人节版本有）。
- OptiFine 是新建实例时的附加项，不是 `LoaderChoice` 的一种（`petalfall-install` 的 `optifine.rs`，门面在 `instance_install.rs`）。`InstanceRequest.optifine` 带 BMCLAPI 版本列表里的版本号（如 `HD_U_I6`），只收正式版（`type` 为 `HD_U`），列表按版本号新的在前；版本号只能由字母、数字与下划线组成。
  - 没有加载器时单独安装，照官方安装器的做法：OptiFine 与原版文件同时下好后，用它自带的 `optifine.Patcher` 对照实例的客户端 jar 生成 `libraries/optifine/OptiFine/<mc>_<版本号>/OptiFine-<mc>_<版本号>.jar`；launchwrapper 从 OptiFine jar 里的 `launchwrapper-of-<v>.jar` 解出（坐标 `optifine:launchwrapper-of:<v>`，`v` 取 jar 里的 `launchwrapper-of.txt`），没有这两样的旧版本（1.7.10）用官方库的 `net.minecraft:launchwrapper:1.12`。生成的版本 JSON 主类是 `net.minecraft.launchwrapper.Launch`，游戏参数加 `--tweakClass optifine.OptiFineTweaker`，两个库按上一条的「安装器自带的库」写（地址留空、带 sha1 与大小），合并进实例的版本 JSON，之后的识别、补全与启动都照加载器版本走。补丁程序写出的 jar 条目不带时间，同样的输入每次生成的字节都不同，所以库目录里已有、jar 里写的版本对得上的那份直接复用，生成按进程内的路径锁排队，先写临时名再改名。补丁程序用与游戏同一主版本的 Java。下载的 OptiFine jar 暂放在实例的元数据目录里，装好即删：不放共用的缓存目录，两个实例同时装同一版时，先装完的会删掉后一个还要读的那份。安装记录照常记 `optifine`。
  - 加载器是 Forge 或 NeoForge 时，加载器装好、校验过后把 OptiFine jar 原样放进实例工作目录的 `mods`：旧版 Forge 按清单里的 `TweakClass` 加载它，1.14 起由 ModLauncher 的 `ITransformationService` 加载。能不能一起装看列表里的 `forge` 一项（NeoForge 的要求也写在这一项里，26.3 起的版本写的是它），在下载游戏文件与加载器之前判：写构建号的（`Forge #2847`、`NeoForge #119`）与所选加载器版本号 `-` 之前的第四段比，写版本号的（`Forge 47.2.18`）按版本号比，所选版本不低于它才装。一版只写一种加载器，写着 Forge 的不能与 NeoForge 一起装，反过来也一样；`Forge N/A`、没写或写法认不出的两种都不能一起装。合不来时报 `OptiFineLoaderIncompatible`。此时 OptiFine 只是一个 Mod，安装记录不记它，重新安装加载器也不碰 mods。Fabric、Quilt 不能与 OptiFine 一起装，`InstanceRequest::validate` 报 `OptiFineLoaderUnsupported`。
  - 步骤：单独安装是 `metadata`、`downloads`、`optifine_patch`、`verify`，OptiFine jar 与原版文件、Java 在 `downloads` 一步里同时下；与 Forge、NeoForge 一起装时是加载器的各步（`metadata`、`downloads`、`loader_queue`、`loader_processors`、`verify`）之后加 `optifine_download`（在 `template` 之前）：`mods` 在哪要看实例隔离不隔离，加载器装好、版本 JSON 写好之后才定得下来。
  - 新建向导里它是确认步的开局选项「同时安装 OptiFine」，只在原版、Forge 与 NeoForge 时出现，默认不勾；勾上时装的是 `list_optifine_builds(mcVersion, loader, loaderVersion)` 列出的第一个能装的版本，Forge 与 NeoForge 时这个命令按所选加载器版本给每个版本标上 `loader_fit`（`fits`、`needs_newer`、`unsupported`），原版时后两个参数与 `loader_fit` 都是 null，都装不了时选项带原因禁用。列表经门面的 `fetch_or_cached` 缓存（键 `optifine-builds`），取不到时用上次的那份。
  - 复制照常复制；导出整合包与升级游戏版本照旧拦下装着 OptiFine 的实例（整合包格式不支持它，升级会把它丢掉）。
- 加载器安装器自带的库（版本 JSON 里声明了下载件、地址留空）只在安装加载器时从 installer 里解出或由处理器生成：补全时先在本地按大小与 sha1 认（与下载引擎的已就绪判据一致），完好则不进批次，缺失或损坏报 `loader_library_missing`（`detail.path` 为完整路径，正文只写文件名），提示重新安装加载器；启动前补全只按存在与大小认，不把空地址交给下载池，查出缺失时不再走这个普通错误码，而收敛成启动失败码 `loader_library_missing`（`FailureCode::LoaderLibraryMissing`，与命令错误码同一个字符串；`detail.path` 仍是完整路径，另带 `causes`）。处理器在本机生成、不在库清单里的产物（补丁后的客户端 jar 与反混淆目录）由 `petalfall-install` 的 `plan::processor_outputs` 按合并后版本 JSON 的 `--fml.*` 启动参数推出（移动实例带文件也用它）：Forge 这套参数的补丁 jar 落在 `--fml.forgeGroup` 给的组下，没写时看版本带的是哪一家的 FML，库清单里有 `net.neoforged.fancymodloader` 的（1.20.1 的 NeoForge，它的 FML 没有这个参数）是 `net.neoforged`，否则是 `net.minecraftforge`；另推出不带 mcp 版本号的 `net/minecraft/client/<游戏版本>` 目录（1.13 到 1.15 的 Forge 把 extra、slim 生成在那里），只给移动实例带文件用，启动前不查。`--fml.neoForgeVersion` 一系的补丁 jar 在 `net/neoforged/neoforge/<NeoForge 版本>/` 下；头一批 20.2 测试版（20.2.3-beta 到 20.2.43-beta，`--fml.fmlVersion` 早于 1.0.10）的目录与文件名前面还带游戏版本，是 `1.20.2-20.2.3-beta` 这样，按 FML 版本分辨。启动前补全库文件时紧接着上面这项检查、下载之前经 `complete::reject_missing_processor_outputs` 核对，补全实例（`repair_instance` 按版本 JSON 补全的那条路）在测速与任何下载之前也核对一次（核对只看本地文件，注定失败的补全不先发测速探针），缺了就不报补全成功，失败码记进未完成标记后下一次补全自动改走重新安装加载器：补丁 jar 不在，或反混淆目录不在、是空的，同样收敛成 `loader_library_missing`；目录只查到目录这一级，缺失时错误是 `LoaderOutputDirMissing`（命令层同一个码），正文说目录、不说库。只查对过文件名的游戏版本：Forge 的参数（含 1.20.1 的 NeoForge）查 1.13 到 1.20.1，`--fml.neoForgeVersion` 一系查 1.20.2 到 1.21.1；没有 `--fml.*` 参数的原版、Fabric、Quilt 与旧式 Forge 不查。修复路径：`repair_instance` 带 `reinstall_loader`，把版本 JSON 里读出的加载器原样重装一遍，见「实例补全」。
- 安装的先后：元数据（版本清单、版本 JSON、加载器的 meta）取完之后，原版补全、加载器的下载与 Java 同时进行，在一个下载组里合用名额（见「下载源与下载引擎」的下载组）。原版补全分两路（`complete::ensure_complete_signalling`）：客户端 jar、库与日志配置下完、natives 解压好时往 `ready` 发一声，资源那一路（资源索引与它列的对象）接着下；库那一路失败时 `ready` 随它一返回就放下，不跟着资源那一路收尾，等它的一方凭此知道不必再等。原版经 `VanillaInstaller::begin` 开工，交出的 `VanillaInstall` 在成功时 `finish`、失败时 `abandon`；Fabric / Quilt 的库经 `LoaderInstaller::download` 下好，原版就绪后 `LoaderDownloads::commit` 落版本 JSON；Forge / NeoForge 经 `download_forge` 下 installer 与它声明的库（自带的从 installer 解出），交出 `ForgeDownloads`，再由 `ForgeInstaller::finish` / `finish_for_instance` 排队、跑处理器。处理器等什么看场合：新建实例时只等 `ready`（客户端 jar、库与 natives），不等资源文件，资源多、线路慢时处理器不必陪着干等；导入整合包时等整个原版装完。
  - Forge 的下载不排队：下载引擎对同一目标串行落位，自带库解出时是原子写，并发写同一文件只会落下同样的字节。排队（`FORGE_INSTALL`，步骤 `loader_queue`）只管执行处理器：同一时刻只跑一组。
  - installer 缓存在游戏目录下的共享位置，下载又不排队，先装完的一方删掉它时另一方可能正要读，所以进程内按路径记占用计数（`forge.rs` 的 `INSTALLER_HOLDS`、`InstallerHold`）。安装成功放下占用时，没有别人占着才删 installer 与空了的缓存目录，有人占着就留给他；判断与删除都在锁里做，放锁之后才占上的安装看到文件已经没了会自己重下，不会读到删了一半的。删不掉不影响安装结果，只记日志。调用方自带的 installer 不归安装器删。
- Forge / NeoForge 处理器的缓存照官方 installer：声明了 `outputs` 的处理器，每一项产物都在盘上且 sha1 吻合才跳过（不读处理器 jar、不起 java，也不计入 `ForgeSummary.processors`）；有一项缺失或对不上就重跑，对不上的旧产物先删掉。期望 sha1 为空的产物算未就绪但不删，交给处理器覆盖。处理器的 stdout / stderr 在 Windows 上按系统代码页解码（JVM 往管道写时用 `native.encoding`，与 `file.encoding` 无关，简体中文系统上是 GBK；不先试 UTF-8，GBK 的「目录」恰好是合法 UTF-8），按到达顺序只留最后 200 行，单行只留开头 16 KiB，超出的在行尾写明略去的字节数；失败时以 warn 整段写进启动器日志并挂在错误的原因链上；子进程退出后 stdout 与 stderr 共用一个 2 秒时限读完管道（管道被还活着的孙进程占着时放弃剩下的），取消时不等。要写的文件正被别的进程占着（多半是同一加载器版本的游戏正在运行）时报 `ProcessorOutputLocked`；旧版 Forge 的通用 jar 不经处理器、由安装器直接解出，替换失败后查到被占用时报 `LibraryFileLocked`。两者命令层都归 `install_failed`，正文说明关掉那个游戏后再试。处理器默认用游戏要求的 Java 跑；跑完后产物与安装器声明的 sha1 对不上、且游戏要求的 Java 低于 17 时，另取一个 Java（处理器只是安装期的工具，不看设置里固定的 Java：本机有 17 用 17，没有 17 有 21 用 21，都没有才下 Mojang 的 Java 17，关着自动下载就算取不到），删掉对不上的产物用它把这个处理器重跑一次，本次安装余下的处理器也用它：旧版工具在老的 Java 8 上生成的 jar 字节与声明的不同（Forge 1.13.2 的 jarsplitter 1.1.0 在 Mojang 运行时的 1.8.0_51 上拆出的 slim、extra 都对不上，换 16、17、21 就一致），校验本身不放宽，官方 installer 对不上同样判失败。游戏要求的 Java 已不低于 17（不换、直接报）、重跑后仍对不上、取不到备用 Java 或取回的还是同一个 Java（按识别缓存的口径认，同一个可执行文件换了大小写或经符号链接也算同一个，不重跑）时报 `ProcessorOutputMismatch`（命令层同归 `install_failed`）。正文先写结论：哪个处理器用哪个 Java（只写主版本，不知道时写可执行文件的文件名）生成的哪个文件不符；重跑过的接着写又换了哪个 Java（与先用的写法相同时写成「已换用另一个 Java 17」，不读成拿同一个 Java 白跑一遍），取不到备用 Java 的接着写取不到的原因，另两种情形不写为什么没换；产物的完整路径、两边的 sha1 与用过的 Java 的完整路径用分号另起放在最后，单行显示时截掉的只是这些细节。
- 网络读响应体途中断开（reqwest 把读体失败一律归为 decode 类）按瞬时故障在同一个源上重试，元数据抓取与文件下载都如此。工作区开着 gzip 解压，坏掉的压缩流也落在这一类，重试有次数上限。
- 远端正文的读取上限：响应声明的长度超限时不读正文直接拒，没有声明或声明不实的按块累计、一超限就中止，不整包读进内存。
  - 缩略图 20 MB（`THUMB_MAX_BYTES`，介绍与更新日志里的配图同此），皮肤 1 MB（`SKIN_MAX_BYTES`，超限时界面回落，不落缓存）。缩略图与配图落缓存之前还读一遍图片头里的宽高（不解码像素；GIF 取逻辑屏幕与第一帧范围（偏移加宽高）中较大的宽高，页面解 GIF 时画布会扩到第一帧的范围）：页面要整张解码再缩小，宽或高超过 8192 像素（`THUMB_MAX_SIDE`）的不收，读不出宽高的按不是图片处理，命令层都归 `download_failed`，界面照取图失败回落。
  - 资讯与 GitHub 发布列表 16 MB（`FEED_MAX_BYTES`）：超限报 `CoreError::FeedTooLarge`，命令层与内容认不出同归 `feed_invalid`，`detail.url` 带地址。
  - authlib-injector 构建信息 1 MB（`RELEASE_MAX_BYTES`）：超限报 `LatestLookupError::TooLarge`，启动时与非离线的取不到同样处理。
  - 平台整合包摘要的范围读取（`modpack_summary.rs`）：正文上限是这次请求的范围长度。中央目录与条目的长度出自包本身，可以写成任意值，所以单次范围另设 64 MB 的上限（`RANGE_MAX_BYTES`），超出时不发请求，报 `remote_pack_unreadable`。`RangeClient` 的两种客户端（共享客户端、带下载凭据的逐跳客户端）共用这条规则。尾部不用 `bytes=-n`：Modrinth 的 CDN（Fastly）一律回 501 拒绝尾部范围，所以先用 `bytes=0-0` 问出总长，再按明确的起止取包尾；一次摘要因此比原来多一个请求（总长、包尾、清单条目的本地头、清单数据各一次）。平台给出的地址只管跳转时另有一步（`locate`）：CurseForge 的 `edge.forgecdn.net` 对带 Range 的请求直接回 404、不跳转，不带 Range 才 302 到存文件的 `mediafilez.forgecdn.net`。问总长的范围请求被错误状态拒绝后，不带 Range 再发一个 GET、跟随跳转看它停在哪（`redirect_target`，做法同引擎分片前的 `probe_final_url`，不读正文；带凭据时逐跳按作用域带密钥），停在了别处就改对那个地址问总长，之后的范围读取与报错里的地址都是它；跳到了别处而终点回 4xx、5xx 时带着终点的地址报错，不再对它发范围请求；没有跳转就照实报第一次的失败。问跳转这一步自己失败时报后来的错误，第一次的拒绝记一条 WARN。能直接范围读的地址（Modrinth 的 CDN、探测交回的最终地址）不发这个请求；带了密钥的请求回 401 是密钥被拒，也不走这一步。
- 实例设置的 JVM 参数按空白切分，双引号括起来的部分不切开、引号不传给 JVM（`petalfall_launch::split_args`）。
- 安全参数每次启动都由启动器加：`-Dlog4j2.formatMsgNoLookups=true`（Log4Shell）；这次实际使用的 Java 是 17 及以上时另加 `-XX:+UnlockDiagnosticVMOptions` 与 `-XX:-UseBASE64Intrinsics`（CVE-2026-114938，`args::base64_flaw_args`）。Mojang 的版本 JSON 把后两条挂在 `os.arch` 为 x86 的条件下，64 位环境不命中，装得早的版本 JSON 里也没有，所以不靠它。版本 JSON 或实例设置里已经写了 `UseBASE64Intrinsics`（开或关）时以那一条为准，不重复。
- 1.12.2 及更早（`minecraftArguments`）的版本按设置补上 `--width` / `--height`，但只对发布时间不早于 13w25a 的版本追加：更早的快照遇到未知选项直接退出，默认分辨率也会让它们起不来；13w24b 的模板与 1.6 已经一样，只能按发布时间分；没有发布时间的自定义版本 JSON 按认处理。Windows 上补上新式版本 JSON 自带的 `HeapDumpPath` 驱动识别参数。旧版基座（`HeapDumpPath`、`java.library.path`、启动器 brand 与 version、`-cp`）的判据是版本 jvm 参数展开条件块之后有没有 `${classpath}`：没有就补，排在版本 jvm 参数之前，与新式版本合并后「原版参数在前、加载器参数在后」的顺序一致。Legacy Fabric 这类 `minecraftArguments` 与非空 `arguments.jvm`（里面只有加载器自己的 `-D`）并存的版本走这条，不按 `arguments.jvm` 是否为空判断。`options.txt` 的 `resourcePacks` 里一个带 `file/` 前缀的都没有时（1.12.2 及更早的写法），整份按文件名识别。
- 会话日志读尾部时丢掉最后一段没有换行的半行：游戏运行中日志按块落盘，文件常停在半行。
- 游戏输出单行最多保留 64 KB（`petalfall_launch::process::MAX_LINE_BYTES`），超出部分丢弃，并在这一行末尾注明丢了多少字节；会话日志、崩溃判定缓存与界面三处同源。切在 UTF-8 字符中间时退到字符前。
- 游戏 stdout 上的 log4j XML 事件在读取端逐行还原成普通日志行：`petalfall-launch` 的 `process.rs` 的读取循环把 stdout 的每一行交给 `log4j_xml.rs` 的 `Log4jXmlDecoder`，边读边吐，不等事件结束（游戏随时可能死在事件中间）。版本 JSON 的 `logging.client` 配置让控制台走 XML 布局，同一份配置带着 Log4Shell 的缓解，不能去掉，只能在读取端解开，否则日志页满屏是标记、级别也读不出（级别写在事件属性里）。一条事件的消息还原成 `[线程/级别]: 正文`，与 `logs/latest.log` 同形，级别推断与崩溃规则都认它；事件的时间不还原，每行本来就带读到它的时刻。不走 XML 布局的输出（Forge 自带的日志配置、JVM 或 Mod 直接往 stdout 打的行）原样通过。stderr 不解码。会话日志、崩溃判定缓存与界面三处拿到的都是还原后的文本。
- 游戏进程的 `PATH` 前面依次是 java 所在的目录与本版本的 natives 目录：LWJGL 2 用 `String.getBytes()` 把 OpenAL 的绝对路径交给 `LoadLibraryA`，而启动器传 `-Dfile.encoding=UTF-8`，路径含中文就对不上系统代码页，它最后才按裸文件名走系统的 DLL 搜索路径；这条路也没有的话游戏不报错，直接进无声模式。
- 加载器版本复用继承链根的 natives 目录（`versions/<链根>/<链根>-natives`，外壳经门面的 `natives_dir_for` 取得），以同一个原版为基底的几个实例可以同时运行，共用这一个目录。第 5 阶段「解压本地库」先看它是否正被另一局用着（`LaunchRequest::others` 的 `natives_holder`，按 `same_path` 比）：没有时照常 `extract_all_natives`；有时改调只判不写的 `natives_reusable`（与解压一样经 `dir_lock` 按目录排队，等待期间响应取消），戳记与清单都对得上就沿用、不解压，要重新解压时报启动失败码 `natives_in_use`（参数 `instance` 是在用的那一局、`dir` 是这个目录），目录里一个文件都不动：那一局的游戏映射着其中的动态库，覆盖会写到一半失败。在跑名单是调 core 之前取的，那一局恰在这次加载期间退出时仍会报它，重试即过。
- 少量资源文件没下完不算失败（`petalfall-install` 的 `missing_assets.rs`）。安装、补全、导入整合包、升级与启动前补全都按同一个判据 `MissingAssets::tolerate` 决定放不放过：
  - 一批里失败的全是资源对象（`assets/objects/` 下的文件），个数不超过这个版本资源文件总数（去重后）的一成，并且每个都是没能从下载源拿到（请求失败、状态码、正文不完整、大小或 sha1 不符等，`petalfall_download::Error::is_source_fault`）才放过。客户端 jar、库、资源索引、加载器产物有一个失败就照旧失败；取消、磁盘满、写不进去照旧报错。多源耗尽时一般报最后一个源的错误，有源的内容因磁盘写满落不了盘时报那一次，不被排在后面、连不上的源盖掉。分母取总数而不是这一批的个数：补全只下缺的几个，按批次算的话剩一个下不来就超过一成。
  - 放过时记一条 WARN：个数、总数、头几个文件与各自的原因链。安装类任务照常完成，结果带 `missing_assets`（没下完的个数；一个都没缺时不带这个键），前端在完成通知之后补一条「有 N 个资源文件未下载完」（`state/store.ts` 的 `reportMissingAssets`）。实例不记「缺文件」的状态，也不留未完成标记。安装时按 sha1 校验，盘上那份坏了又没能重新下载的，放过时把旧文件删掉：启动前只比大小，留着就当它已就绪、再也不补了。
  - 启动前的检查每次都按存在与大小查全部资源文件，所以放过的会在下一次启动前重新下载。补过之后仍缺的不超过一成时不拦启动，记一条启动提醒 `assets_incomplete`（见「崩溃诊断与启动提醒」）；超过一成照旧报 `files_failed` 或 `files_offline`。这个判断排在区分断网之前：断网时只缺一成以内的资源文件，同样带提醒启动。
  - 启动前补文件有耐心上限：还没下完的只剩放得过的资源文件（`missing_assets::may_leave`，与上面同一条一成的线），又连续 20 秒（`launch.rs` 的 `ASSET_PATIENCE`）没有任何下载进展时不再等，带着同一条提醒照常启动。线路挂着不回应时，一个文件要把每个源上的建连超时与重试都耗完才算失败，一波约两分钟，每次启动都等一遍不值得。进展指网络上读到了字节或有文件下完，下载闸前有读取在等（限速限住了）也算，还在往下走的不打断；还没下完的里面有客户端 jar、库、资源索引，或资源文件超过一成时照常等。由批量池的 `DownloadPool::with_stall_cutoff` 实现：停下的文件报 `Stalled`，算没能从下载源拿到，不进收尾重试。20 秒比一个挂着不回应的源把重试用完的时间短，所以这一批里放得过的资源文件在每个源上只试一次（`DownloadTask::one_try_per_source`），失败就换下一个，后面能用的源才轮得到；缺得多、放不过时照常重试。只有启动前的这一批这样，安装与补全不设。
  - 缺了一个就波及整局的几样（`petalfall-core` 的 `asset_effect.rs`，按资源索引里的逻辑名认）照样放过，但要说清后果：`font/unifont.zip` 与引用它的 `font/include/unifont.json` 是 `glyphs`（中文显示为方块），当前语言的语言文件或列着全部语言的 `pack.mcmeta` 是 `language`（界面变为英文，这一局本来就用英文时不算），`sounds.json` 是 `sound`（没有声音）。当前语言照补全 options.txt 的口径推（`game_lang::upcoming_language`）：options.txt 或等着铺过去的模组默认设置写了就用它，没写的按系统语言。启动前补过之后仍缺时，启动日志那条提醒写明后果，`launch_game` 的出参带 `asset_effects`（没有波及整局时不带这个键），前端在游戏起来后弹一条通知。推不出来时只记 WARN，提醒用笼统的那句。安装后的通知不写后果：启动前还会再补一次。
- 第 4 阶段「下载缺失文件」失败、原因链里有系统的共享冲突或锁冲突（`io::Error` 的 `raw_os_error` 为 32 或 33，沿原因链找的写法同 `is_storage_full`），并且有别的局在跑时，`files_failed` 另带参数 `other_games`（在跑的局数），失败卡在正文后说明文件可能正被同时运行的游戏占用、请先结束其他游戏再重试。没有别的局时不带这个参数，也不另加占用检测。
- `files_failed`、`files_offline` 的参数 `reason` 与 `spawn_failed` 的参数 `message` 是对象 `{ kind, message, ... }`（`petalfall-core` 的 `launch_cause.rs`）：`message` 是中文原文，日志、命令行与简体中文界面用它；`kind` 与其余参数说明是哪一种（HTTP 状态码、大小或哈希不符、读写失败、压缩包读不出来、刚下载的 Java 跑不起来、系统没能拉起进程等），别的语言据此写句子（`copy/backend-errors.ts` 的 `launchCauseText`）。多源耗尽、分片回退这类组合错误按最后那次真实的失败归类；哪一种都不是的归 `other`，别的语言只请玩家看完整日志。
- 离线令牌（`accessToken` 为 `0`）配 `com.mojang:authlib:2.1.x` 的版本（1.16.4、1.16.5）时，JVM 参数里把 `minecraft.api.auth.host`、`account`、`session`、`services` 四个主机指到解析不了的 `https://invalid.invalid`：authlib 2.1 拿占位令牌问权限接口，被拒后把多人游戏整个关掉（标题画面的按钮是灰的，局域网和第三方服务器都进不去），接口连不上时才按离线处理。之后的版本连上被拒也按离线走，不用绕，留着真实地址才拿得到校验别人皮肤签名的公钥；带真实令牌的账户不改。
- 交给 java.exe 命令行的路径（客户端 jar、natives 目录、工作目录）在校验游戏文件阶段、下载之前检查：Windows 的 java.exe 按系统代码页读命令行，表示不了的字符（只能近似映射的也算）变成问号，classpath 指向不存在的文件，游戏只会报找不到主类。路径里有这样的字符时报启动失败码 `path_unsupported`，参数 `char`（第一个表示不了的字符）与 `path`；系统代码页是 UTF-8 时不查。失败卡给「重命名实例」（带 `open: "rename"` 进实例页，头图直接进入改名）与「更换游戏目录」（设置页的游戏一栏）两个按钮，字符落在游戏目录那一段时以后者为主按钮，否则以前者为主；主按钮是重命名时，改名成功后失败卡撤下。
- 起名时按同一条规则先查，免得装完才发现启动不了。名字落在上述路径上的不收，规则码 `unreadable`，`detail` 另带 `char`：新建、导入整合包、从其他启动器导入、自托管订阅与升级时另存的副本一律如此（版本文件都在以实例名命名的文件夹里，或强制开启版本隔离）；改名与复制看现有实例（`InstanceVersion::name_is_on_java_path`：版本 JSON 没有 `inheritsFrom`，或工作目录是自己的版本目录，列表里是 `name_on_java_path`）。名字没落在路径上的实例照收，界面提示开启版本隔离后将无法启动，开启之后的启动仍由上一条拦下；损坏的、设置读不出的说不准布局，同样照收，免得堵死靠改名恢复的办法，界面提示可能无法启动。自托管订阅给出的建议名称先去掉这些字符。后端在落盘前查，前端用同一份结果同步查：`get_name_charset` 给出除 ASCII 外读得了的全部字符（由启动前检查所用的同一个函数逐字算出，不限制时为 null），入口在首帧前读一次（`ipc/instances` 的 `loadNameCharset`）；默认名称的整理与新建流程的建议名称也按它去掉读不了的字符。
- 旧版（pre-1.6 索引，`map_to_resources` 布局）的资源铺在工作目录的 `resources/` 下，`--assetsDir` 也指向它：游戏只读工作目录下的这一份，隔离实例的工作目录是实例自己，共享根目录那份它读不到。展开目录里缺的文件在启动时按逻辑名从 `assets/objects` 补回（隔离实例第一次启动、玩家删过资源目录时走到），不重新校验别的文件。没下完、先放过的对象不展开，补上之后的那次启动再铺。
- 版本库的选择与去重：带 `natives` 映射的条目与同坐标的主件条目分开去重，1.13 到 1.18 的版本 JSON 就把同一坐标写成这两条，并掉本地库游戏就起不来（`Failed to locate library`）；同样是 natives 映射的仍按先出现者去重。是否由启动器解压、是否进 classpath 统一由 `VersionJson::extracts_native` 判定，安装与启动两边用同一个判据：`java.library.path` 指向 `${natives_directory}/` 子目录的版本（26.2 起）由游戏自己从 classpath 上的 natives jar 解压，新式 `natives-<os>` 条目留在 classpath、启动器不解压；旧式 `natives` 映射的 classifier 件始终解压、不进 classpath。体积统计与下载计划里，主件条目与 natives 条目声明的同一个主件只算一次。
- 加载器识别（`petalfall-version` 的 `detect_loaders`）：NeoForge 的版本号不剥前缀，`-beta` 是版本号的一部分；1.20.1 的 NeoForge（47.x）沿用 Forge 的坐标名与 `--fml.forgeVersion` 一套参数，认出它凭三样里的任一样：`net.neoforged:forge` 坐标、`--fml.forgeGroup net.neoforged`，或者用着 `--fml.forgeVersion` 而库清单里是 NeoForge 自己的 FML（`net.neoforged.fancymodloader`，见 `carries_neoforged_fml`；它的安装器实际写出的版本 JSON 只有这一样）。认出后只报 NeoForge、不报 Forge，版本号取自那个坐标（剥游戏版本前缀）或 `--fml.forgeVersion`；认成 Forge 的话重新安装加载器会去 Forge 的仓库找安装器。两者都命中的版本，界面与重装按 NeoForge 排在 Forge 前面取主加载器。`net.minecraftforge` 这个组名只在没有 `net.neoforged` 库时才算 Forge 的证据：NeoForge 自身依赖这个组的工具库（`srgutils`、`unsafe`），库本体坐标、`--fml.forgeVersion` 与 FMLTweaker 特征仍照常算；1.20.1 的 NeoForge 能用只标 forge 的 Mod，由兼容判断放行而不是把它报成 Forge，见下文讲 `match_instances` 那段的 `runnable_loaders`。
- 加载器版本列表（`petalfall-install` 的 `list_loaders`）：`stable` 一律由版本号文本里有没有预发布标记（beta / alpha / rc / pre）推断，不用 meta 给的字段：Fabric meta 的 `stable` 其实是「是不是当前推荐的那一个」，除了最新版全是 false，照搬会把正式版全标成测试版；Quilt meta 不给这个字段。Fabric 与 Quilt 的列表都在本地按版本号从新到旧排序（Quilt meta 的这个端点不按版本排序，1.20.1 排在最前的是 0.20.0-beta.9），下游的「最新」「推荐」都靠这个顺序：推荐是最新的稳定版，没有稳定版取列表首个。版本号比较先按预发布标记之前的数字逐段比，相同时不带标记的更新，再比标记后面的序号（`0.30.2-beta.1` 是 `0.30.2` 发布之前的版本，不是它的第四段）。新建实例向导里的「最新发布」跟着推荐版走，不看行号：列表第一行可能是比推荐版还新的测试版。
- 传统布局的版本列表只凭 `versions/<id>/<id>.json` 认版本，所以这个文件最后才就位：原版、Fabric / Quilt、Forge / NeoForge（现代与旧版两条路）都等全部文件就绪才让它出现，失败或取消时这个版本就是没装上，版本列表里不留看起来已安装的半成品。原版的版本 JSON 先下到版本目录里的临时名 `.petalfall-version-<随机>.json.part`（带随机后缀，并行安装同一版本时先装完的一方不能把后来者的文件改走），补全成功后改回正式名；目录是这次建的，失败时整个删掉，目录原本就在则只收走临时文件，并行的另一个安装已把版本 JSON 落了位时目录也不删。Fabric / Quilt 的版本 JSON 在加载器库下完之后才原样落盘；Forge 现代路径在处理器全部跑完之后、旧版路径在通用 jar 解出且库就绪之后落盘。加载器失败时已经装好的原版留着。Forge 传统布局的处理器临时目录（`.petalfall-forge-tmp`）放在游戏目录下的 installer 缓存目录（`.petalfall-cache`）里，不放进版本目录：它在版本 JSON 就位之前不该出现，安装的 future 被整个丢弃时来不及清，会在版本列表里留下一行；按实例安装的仍在实例目录里。
- 实例 Java 跟随全局、全局固定了默认 Java 时按固定路径启动，找不到或版本不够同样报 `java_pinned_missing` / `java_too_old`。这两个失败码带参数 `pinned_by`（`instance` / `global`），前端据此给出修复：`global` 时修复按钮把默认 Java 改回自动选择再启动（`auto_default_java`），第二个按钮去实例设置单独指定；`instance` 时把实例改回自动选择。
- 实例 id 不能以点或空格结尾：Windows 会把 `versions/abc.` 解析成 `versions/abc`，实例锁却按字面区分。

### 启动前后命令与环境变量

实例设置里可以填启动前命令、退出后命令与传给游戏进程的环境变量。存在实例的 `.petalfall/launch-hooks.json`（`petalfall-instance` 的 `launch_hooks.rs`，`LaunchHooks`），与 `settings.json` 分开：命令会在玩家的电脑上执行，只能由玩家本人在实例设置里填。整合包的覆盖文件写不进元数据目录，导出整合包跳过元数据目录，从其他启动器导入只搬游戏文件、来源里的命令与变量列为不迁移（原因 `enter_manually`，见「从其他启动器导入」），复制实例不带这一份（`excluded_from_clone`）；改名与移动实例时随目录走。什么都没设时不留文件。命令外壳是 `get_launch_hooks`、`set_launch_hooks`（`commands/instances.rs`，写入与实例设置一样以 `modifying` 占住实例），门面是 `Petalfall::launch_hooks`、`set_launch_hooks`。

- 校验（`LaunchHooks::validate`，写入前调用，不合法报 `invalid_argument`，`detail.field` 为 `pre_launch`、`post_exit` 或 `env`）：命令是单行文本，没有命令时为 `null`、不收空串；变量名是字母或下划线开头、其后为字母数字下划线，不分大小写重名的拒收（Windows 的变量名不分大小写）；值可以为空、不能含换行与 NUL。`PATH`、`JAVA_TOOL_OPTIONS`、`_JAVA_OPTIONS`、`JDK_JAVA_OPTIONS` 不让设：`PATH` 里落樱要放 Java 与 natives 目录；后三个是 JVM 自己读的参数变量，写在那里的 `-Xmx`、`-javaagent` 落樱看不到，内存提醒与崩溃诊断会说错，参数应写在 JVM 参数里。
- 执行（`petalfall-launch` 的 `hooks.rs`）：交给 `cmd.exe /d /s /c "<命令>"`，工作目录是游戏的工作目录，不弹控制台窗口，标准输入为空。环境变量 `INST_NAME`、`INST_ID`（都是实例 id）、`INST_DIR`（实例目录）、`INST_MC_DIR`（工作目录）、`INST_JAVA`（这一局的 java 可执行文件）传给命令，命令文本里的 `$INST_X` 与 `${INST_X}` 也换成值（只认这五个名字）。进程树放进不设「句柄关闭即结束」的作业对象，只用来在取消或结束时整棵结束；命令用 `start` 拉起的程序在命令正常结束后照常运行。输出逐行读，合法 UTF-8 照用，否则按 OEM 代码页解码；命令退出后再等 2 秒把输出读完，仍有程序占着管道就不再记录。命令原文不进任何日志。
- 启动前命令在第 2 阶段「校验游戏文件」建好工作目录之后、扫描 Mod 之前执行，同步整合包一类的命令写下的 Mod 能被依赖提醒与自动内存看到；本机没有所需的 Java 时先在这里下载，好让 `INST_JAVA` 可用（这时的下载进度不进第 4 阶段的进度条）。「等它执行完再启动」（`wait_pre_launch`，默认开）时输出以 `[启动前命令]` 开头逐行写进会话日志与实时日志，非 0 退出或拉不起来报启动失败码 `pre_launch_failed`（参数 `exit_code`，拉不起来时为 `null`），失败卡的修复按钮是「本次跳过」（`skip_pre_launch_once`），按此刻的当前账户重新启动、只这一局不执行（`launch_game` 的 `skipPreLaunch`，即 `LaunchRequest::skip_pre_launch`），取消启动时整棵进程树随之结束。不等时拉起就往下走，不论结果如何都不挡启动，拉不起来同样报 `pre_launch_failed`；它的输出先攒着，游戏拉起之后连同结局（退出码非 0 记 warn）经这一局的 `LogMarker` 接着写进会话日志（`launch.rs` 的 `follow_background_pre_launch`），会话已经收尾时改记启动器日志；拉起命令之后启动失败或被取消时命令照样执行，同样跟到它结束，输出与结局记进启动器日志（`BackgroundPreLaunch` 放掉时交出去）。崩溃排查的试跑不执行启动前命令。
- 退出后命令在游戏进程退出之后、会话日志写结局之前执行（`session.rs` 的 `run_post_exit`），输出以 `[退出后命令]` 开头写进这一局的会话日志；游玩时长按游戏进程退出的时刻算，不含命令执行的时间。崩溃诊断读会话日志尾部时只读到命令开始写之前的位置（`SessionLog::byte_len`，经 `read_log_tail_before` 读），命令输出再多也不会把游戏自己的崩溃行挤出读取范围。执行期间界面仍显示游戏在运行、实例仍被占着，玩家点「结束游戏」经同一个 `KillSwitch` 结束这条命令（`SessionEnd::kill_requests`）；命令开始之前就排着的结束请求是冲游戏来的（游戏自己退出的同一刻点下的），按游戏已经退出作答（`KillRequests::dismiss_queued`，`kill` 得到 `false`），不结束命令。命令以非 0 退出只记 warn，不改这一局的结局。落樱关闭时在跑、重新打开后接回的游戏退出时同样执行；没能接回的不执行。试跑不执行。
- 环境变量在继承来的环境之上设给游戏进程（`LaunchCommand::env`），试跑也带上。会话日志只写变量名（「传给游戏的环境变量：A、B」），`EnvVar` 的调试输出也不写值；诊断包「本实例」一节只写命令设没设、变量叫什么。
- 界面（`pages/instance/LaunchHooksCards.tsx`）：实例设置在「版本隔离与窗口」之后放「启动前后执行的命令」「环境变量」两张卡，查询键 `settings:<id>:hooks`（随 `settings:<id>` 一起失效）。两张卡与 JVM 参数一样显式保存，各自只提交自己那几项（`actions.updateLaunchHooks` 读出整份、合上补丁再写回，与实例设置排同一条读改写链），草稿只跟着自己那几项的值换。环境变量框的解析与逐行检查在 `domain/launch-hooks.ts`，规则与后端一致。

### 全局启动默认值

设置页「游戏」分区给全部实例设默认的窗口、JVM 参数与环境变量，存在 `config.json`（字段见「数据目录」），第 1 阶段「检查 Java」开头与实例设置合并，崩溃排查的试跑同样合并。合并只在内存里做，不写回实例设置：

- 窗口（`launch.rs` 的 `effective_settings`）：尺寸与全屏是一组，要么都用全局的，要么都用实例的，由实例 `settings.json` 的 `window_follows_global` 定。`true` 跟随全局，实例里存着的尺寸与全屏不生效，全局没设尺寸时用 1280×720；`false` 用实例自己的，哪怕它恰好等于默认值。没有这一项（`null`）的是旧文件，它们总写着具体尺寸、分不出玩家改没改过，未全屏且尺寸为 1280×720 的按跟随（`VersionSettings::follows_global_window`）。
- JVM 参数：全局的排在实例的前面，同一个参数两边都写时 JVM 取后一个，即以实例的为准。内存提醒与生成命令行读的是同一份合并结果。
- 环境变量（`launch.rs` 的 `merged_env`）：实例里有同名的用实例的，变量名不分大小写；其余全局的照样传给游戏。
- 校验与实例设置共用一套规则（`validate_launch_defaults`），`update_config` 收到不合法的值报 `invalid_argument`，`detail.field` 为字段名；读配置时同样核对，手改成不合法的值时整份 `config.json` 按解析失败处理（见「启动提示」）。

### 实例补全

`repair_instance(task_id, id, reinstall_loader?)` 是长任务，可取消，占 `repairing` 连同继承链上的基底（见「实例互斥」；链由 `repair_chain` 读：实例自己的版本 JSON 读盘出错时链无从读起，在这一步就以不可补全结束，报 `instance_failed`，原因与列表的 `unrepairable` 是同一个（整合包没导入完的是重新导入那句，其余是「无法读取版本 JSON：」后接这一次读盘的错误）；不能只占实例本身放行到定方案那一步：那里的探测走带缓存的 `probe_version`，文件被占用时仍可能拿到上次解析的结果，补全就会在基底没占住时写基底目录。基底的版本 JSON 读盘出错照实报错）；结局写进未完成标记，成功即清除。`reinstall_loader`（前端的 `reinstallLoader`）可缺省：旧任务表里重放的补全任务没有这个键，按 false。方案由 `Petalfall::begin_repair` 与 `begin_loader_reinstall`（同一个 `plan_repair`）看未完成标记定：

- 标记是 `install`：照标记记下的内容重装，只是版本 JSON 读不出来时与下一条一样直接报不可补全（照标记重装最后同样要把版本 JSON 写回那个位置）；是 `modpack`：报不可补全并提示重新导入（`instance_failed`），版本 JSON 读不读得出都是这一句。
- 标记是 `repair`、没有标记或标记文件读不出来（写坏了、这一版不认识的格式、读盘出错）：读版本 JSON。读得出时，显式带了 `reinstall_loader`，或上次败在 `loader_library_missing` 且加载器能装回，就重装；否则按版本 JSON 补齐缺失的文件。上次败在加载器自带的库、补全补不回来，所以再点一次补全（修复实例、修复并启动、任务重试）也走重装，不会原样再败一遍；装不回的照旧补全，玩家可能已经把文件放回去了，这是清掉标记的唯一办法，没放回去时照样报缺失。标记读不出来时，按版本 JSON 补齐之前还要对一眼安装记录：版本 JSON 里一个加载器都探不出（OptiFine、LiteLoader 也算探得出）、记录里却记着加载器，就照记录重装，重装 Forge、NeoForge 途中被打断时盘上是只合并了原版的那份，照它补齐会把实例补成原版；版本 JSON 里探得出加载器的不是那种现场，多半是玩家自己换的文件，与没有记录、记录读不出或记录里的加载器认不出来时一样照旧按版本 JSON 补齐；没有标记时不看记录。缺失或损坏时，有 `.petalfall/install-record.json` 就照它重装，没有记录才报不可补全。读不出来（被占用、没有权限、那个位置是个目录）时不看记录，直接报不可补全，原因是「无法读取版本 JSON：」后接读盘错误连同系统给的原因：照记录重装最后也要把版本 JSON 写回这个位置，读不出的位置多半也写不进去，白下一遍文件；补全现探版本 JSON 时 `probe_version` 报出的读盘错误照全量扫描的口径（`error_with_causes`）换成这句。没有记录、缺的又是版本 JSON 时，实例目录顶层恰好有一份能解析成版本 JSON、`id` 又等于自己文件名的文件（别人打包时改了目录名，版本 JSON 还叫原来的名字），原因后面点出它的名字，说把实例改名成它就能认出来；没有或不止一份时不提，实例改不成这个名字时也不提：改名时的校验（`check_instance_name`，命名规则加上与 `versions/` 下别的目录不分大小写重名）过不了的，比如太长、段尾带点或空格、是 Windows 保留名、以点开头，玩家照做只会被改名拒绝；名字带首尾空白（含全角空格、不换行空格与 U+FEFF）的也不提，界面提交改名前照 JavaScript 的 `trim` 去掉首尾空白，照提示输进去的名字到后端已经是另一个。只读不改。
- 按标记、版本 JSON 与安装记录定方案的这一步（`decide_repair`）不写盘，实例列表的 `unrepairable` 也经它算，所以列表上的原因与补全报的是同一个：两边都给种类与参数，句子由前端按界面语言写；补全错误的 `message` 是中文原文，简体界面上与列表那句逐字相同。读不出来的那句只有系统给的原因可能差开：列表用的是扫描那一次读到的，补全时再读一次，这一刻被占用、下一刻没有权限时两次不同，照实给出，不为凑成一句丢掉它。
- 重装时标记记成 `install`，内容是这一次定下的那一份：中途失败或取消后，普通补全照着标记接着重装。游戏版本、加载器与它的版本号照现有版本 JSON 原样装回（游戏版本号看继承链根的 `clientVersion`：改过名的原版基底 id 是玩家起的名字），不请求套默认设置，实例里的 Mod、配置与存档都不碰。
- 单独安装的 OptiFine 正式版（版本 JSON 里探出的加载器只有它一个，版本号形如 `1.20.1_HD_U_I6`）照第一个下划线拆出游戏版本与 OptiFine 版本号，按原版加同一版 OptiFine 重装，与新建时同一条路；它自带的两个库缺失或损坏时补全报 `loader_library_missing`，再点补全同样走重装。
- 装不回的情形在写标记之前拒绝，报 `instance_failed`，标记不动：没有装加载器（原版）；叠在别的加载器上的 OptiFine、LiteLoader，或读不出版本号的 OptiFine（外部安装器写进版本 JSON 的，这里装不了，重装还会把它们丢掉）；OptiFine 预览版（`1.20.1_HD_U_I7_pre1` 这样，安装只从列表里找正式版，照它重装注定失败，实例会一直留着重装没完成的标记）；读不出加载器的版本号（Fabric / Quilt 缺版本号时安装器会改装推荐版，版本号就变了）；读不出游戏版本号。同时装着几个加载器时 NeoForge 排在 Forge 前面取主加载器。版本号来自本地版本 JSON，同样会拼进安装器地址，不是单个安全路径段的同样在写标记之前拒绝，报 `install_unsafe_path`。
- 补全与重新安装加载器被拒时 `instance_failed` 的 `detail` 是 `{ id, reason }`，`reason` 是种类加参数（核心的 `RepairRefusal`）：`unrepairable`（带 `unrepairable` 与 `broken_reason`，形状同实例列表的两个同名字段；判定用不上版本 JSON 时 `broken_reason` 为 null）、`external_loader`（装着装不回的 OptiFine 或 LiteLoader，带 `loader`）、`no_loader`、`loader_version`（带 `loader`）、`game_version`。同一个码的其余失败不带这种 `reason`。
- `install-record.json`（实例元数据目录）在实例装好时写下，内容是 `InstallSpec`：实际装上的游戏版本、加载器与加载器版本。Fabric / Quilt 没指定版本时装的是当时的推荐版，日后修复时推荐版可能已经变了，所以记装上的而不是请求的；不记 `use_template`，重装时实例里已经有玩家自己的设置。版本 JSON 被手工删掉或写坏时，这时已经没有未完成标记，只有这份记录说得出该重装什么。
- 前端：重装的任务命令参数里带 `reinstallLoader`，重试与重启后恢复都原样带着；启动失败卡（失败码 `loader_library_missing`）、实例管理卡与修复横幅上的按钮都叫「重新安装加载器」。

### 资源的中文名

模组与整合包的中文名来自对照表 `crates/petalfall-modplatform/data/mcmod-names.tsv`，内容整理自 MC 百科（mcmod.cn）的模组与整合包条目。表由 `.github/scripts/mod-names.mjs` 生成，不要手改。公开仓库不存放 `mcmod-names.tsv` 本体（已列入 `.gitignore`），只存放其 64 位小写十六进制摘要 `crates/petalfall-modplatform/data/mcmod-names.sha256`：官方构建在编译前由 `.github/scripts/fetch-mod-names.mjs` 用只读 RAM 凭据（`PETALFALL_MOD_NAMES_KEY`）从私有桶 `petalfall-private` 拉取 `mcmod-names/<sha256>.tsv`，核对 SHA-256 与 TSV 格式后落盘；`crates/petalfall-modplatform/build.rs` 把它拷进 `OUT_DIR` 供 `zh_names` 模块经 `include_str!` 内嵌（设了 `PETALFALL_OFFICIAL_BUILD` 时缺失或为空表直接在编译期报错，打包后还在 `Petalfall.exe` 里核对内嵌表头；外部贡献者或干净克隆未放置该文件时，`build.rs` 写出只含注释的空表，启动器以空索引运行，不做中文改写与挂名）。第一次用到时解析成索引（`zh_names::embedded`）；表里有不合格的行按构建缺陷报错（`ZhTableError`，带行号）。

格式：

- UTF-8，换行用 LF。`#` 开头的行是注释，文件头的注释写明来源、生成时间、各种类条数、脚本版本与列名。
- 其余每行恰好 7 列，以制表符分隔：`kind`、`mcmod_id`、`cf`、`mr`、`zh`、`en`、`abbr`。
  - `kind`：`m`（模组）或 `p`（整合包）。`mcmod_id`：MC 百科条目号，十进制正整数，无前导零，在 u32 范围内。
  - `cf`：CurseForge slug，可空，非空时匹配 `^[a-z0-9][a-z0-9_-]{0,127}$`。`mr`：Modrinth slug 或项目 id，可空，非空时匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`。两列不能同时为空。
  - `zh`：中文名，多个名字以 `/` 分隔，第一个是主名。每个名字非空、不超过 128 个字符（按码位计），名字本身带的 `/` 写成全角「／」。主名必须含汉字，汉字按码位判定，与 `zh_names::is_han` 相同：U+3400–4DBF、4E00–9FFF、F900–FAFF、20000–2A6DF、2A700–2EBEF、2F800–2FA1F、30000–3134F、31350–323AF。
  - `en`、`abbr`：英文名与缩写，可空，不超过 128 个字符。
  - 任何字段不含控制字符。同一 `kind` 内 `cf`、`mr`、`mcmod_id` 各自不重复。
- 数据行按 `kind`（`m` 在前）再按条目号升序排列，重新生成时 diff 只落在变了的条目上。

更新这份表由维护者在本机跑脚本，CI 不跑：

1. 抓取：`node .github/scripts/mod-names.mjs crawl --kind m --out <raw-m.jsonl>`，整合包换成 `--kind p`。逐个读条目页（模组 `https://www.mcmod.cn/class/<条目号>.html`，整合包 `https://www.mcmod.cn/modpack/<条目号>.html`），每个条目往 raw 文件追加一行 JSON，不存在的条目也记一行。
   - 每秒最多 1 个请求，User-Agent 固定为 `PetalfallModNames/<脚本版本> (+https://petalfall.org)`；开始前读 robots.txt，要读的路径不被允许就退出。429、5xx 与超时退避重试，同一条目 5 次都失败就停下，以非零退出。
   - 可以断点续跑：raw 里已有的条目号跳过，不给 `--from` 时从同种类最大的条目号往后接；不给 `--to` 时连续 1000 个条目号都不存在就算到头。全量约 3.3 万页、9 小时，进程自降为低优先级，控制台每分钟一行进度、总共不超过 1000 行，适合放在后台跑。
   - raw 只存标题区的原文（中文名、英文名、缩写）与「相关链接」里指向两个平台的地址，清洗与取 slug 都在下一步做，规则改了不用重新抓取。
2. 生成：`node .github/scripts/mod-names.mjs build --raw <raw-m.jsonl> <raw-p.jsonl> --out crates/petalfall-modplatform/data/mcmod-names.tsv --report <报告文件>`。
   - 名字先清洗：解 HTML 实体，去零宽字符与 emoji，全角括号改半角并在前面补一个空格，连续空白合成一个并去掉首尾。
   - 从地址取 slug：CurseForge 认 `/minecraft/<分区>/<slug>` 与旧站的 `/projects/<slug>`，Modrinth 认 `/<类型>/<slug 或 id>`，分区与类型要和条目种类对得上。每个平台取页面上第一个合格的地址，不合格的丢掉并记进报告。
   - 不收主名不含汉字的条目，也不收两个平台都没有合格地址的条目。同一种类里一个 slug 对应多个条目时归条目号最小的，其余条目的那一列留空并记进报告。
   - 写完按上面的格式把整张表重新校验一遍，任何一行不合格就报出行号并以非零退出；`node .github/scripts/mod-names.mjs check --tsv <文件>` 单独做这一步。
3. 看过报告与 diff 后，算好 `mcmod-names.tsv` 的 SHA-256，按对象键 `mcmod-names/<sha256>.tsv` 传进私有桶 `petalfall-private`（桶开了阻止公共访问与 `mcmod-names/` 前缀禁止覆盖写），再更新 `crates/petalfall-modplatform/data/mcmod-names.sha256` 提交。

运行时只读这份内嵌的表，不发任何新的网络请求。表有两个用途：

- 中文查询：搜索模组、数据包或整合包时（`zh_names::zh_kinds`），查询含汉字就先在表里匹配，换成匹配条目的英文关键词再发给 Modrinth 与 CurseForge。改写情况随搜索结果返回（`zh_query`：实际发出的关键词、按哪个条目改写、其余候选）；`search_resources` 的 `zh` 参数默认 `auto`，可以改选候选（`pick:<mod|modpack>:<条目号>`）或按原文搜（`raw`）。
- 挂中文名：按平台 slug（Modrinth 一侧也认项目 id）在表里反查，给搜索结果与工程详情挂上中文名（`zh_name`），附 MC 百科条目页地址。资源包、光影、插件与地图不挂。

### 插件运行时

`petalfall-plugin` 把内置的 JS 引擎关在 WASM 沙箱里：每个插件一个 wasmi 实例（一个 `Store`），里面跑由 QuickJS-NG 编成的模块 `petalfall-js.wasm`，插件只能经模块的 4 个导入找宿主做事。给插件作者的契约是 `crates/petalfall-plugin/contract/petalfall.d.ts`；宿主与模块之间的二进制接口在 `abi.rs`，两侧随同一份源码编译、一起发布，可以随时改，不对外承诺。

- 二进制接口（`abi.rs`）：
  - 导入模块名 `petalfall`，恰好 4 个函数：`host_call`（把一次宿主调用排进队列）、`interrupt`（QuickJS 的中断回调）、`now_ms`（墙钟）、`log`（console 输出）。模块不带任何 WASI 导入：wasi-libc 用到的系统接口由 `plugin-runtime/glue/wasi-stubs.c` 就地定义，时钟转到 `now_ms`，写文件描述符一律丢弃，随机数由启动配置里的种子派生。
  - 导出：`_initialize`、`pf_alloc`、`pf_free`、`pf_boot`（建引擎、设堆上限与中断回调、求值 `prelude.js`）、`pf_load`（把 `main.js` 作为 ES 模块求值，等 `activate(ctx)` 落定；不许 `import` 别的模块）、`pf_dispatch`（面板渲染、面板事件、命令）、`pf_resolve`（落定一次宿主调用）、`pf_output_ptr`、`pf_output_len`，以及线性内存 `memory`。`RuntimeModule::load` 核对导入恰好是这 4 个、导出与签名齐全，对不上报 `ModuleError`。
  - 缓冲区的归属：宿主写进模块的数据用 `pf_alloc(len)` 申请，模块多给 1 字节、在末尾补 NUL 后就地交给 `JS_Eval` 与 `JS_ParseJSON`；导出函数不接管它，宿主在调用返回后自己 `pf_free`，不是 `pf_alloc` 得来的指针不得传入。输出缓冲区归模块，在下一次调用导出函数之前有效，宿主不释放。
  - 宿主调用走「排队加落定」：JS 经 `host_call` 排队，顶层调用返回 `PENDING`；宿主在异步一侧对每个调用依次做 `HostCall::from_wire`、`Grants::check` 与限频，`settings.get` 与 `settings.all` 由运行时用 `LoadedPlugin.settings` 直接回答，其余并发交给 `HostServices::call`，结果经 `pf_resolve` 落定回去，直到顶层调用落定。每一步都是一次普通的同步调用，不靠引擎把执行停在导入里，换引擎时调用循环不用改。只有至少一个宿主调用没落定时才返回 `PENDING`；顶层 Promise 已不可能落定时报脚本异常。JS 没有 await 的宿主调用（例如不 await 的 `petalfall.notify`）在顶层调用落定后照常交给宿主执行完，结果不再交回 JS。
  - 状态码：`SETTLED_OK`（输出是处理函数返回值的 JSON）、`SETTLED_ERR`（输出 `{message, stack}`）、`PENDING`、`INTERRUPTED`、`OUT_OF_MEMORY`、`PROTOCOL`（插件没登记处理函数时 `reason` 为 `handler_missing`，另带 `kind` 与 `id`）。`INTERRUPTED` 与 `OUT_OF_MEMORY` 报过一次就粘住，引擎状态不再可信，之后所有导出调用原样返回它。
- 模块的构建与钉版本（`plugin-runtime/`）：
  - `bash plugin-runtime/build.sh` 编出 `plugin-runtime/out/petalfall-js.wasm` 与同名的 `.sha256`，只在 Linux 与 Windows 的 Git Bash 上跑。工具与源码钉在 `versions.env`：wasi-sdk 34（自带的 clang 报告的版本是 23.1.0-rc3）的 Linux、Windows 两个发行包，与 QuickJS-NG v0.18.0 的源码包，各带 SHA-256，升级时两者同时改。下载缓存在 `plugin-runtime/.cache/`，缓存里的文件每次构建也照样核对。
  - 只编引擎本体（该 tag 的 `CMakeLists.txt` 里 `qjs_sources` 那一份，不含标准库 `quickjs-libc.c`），加 `glue/runtime.c`、`glue/wasi-stubs.c` 与用 `#embed` 嵌进去的 `prelude.js`。两个平台要编出逐字节相同的模块：源码先统一成 LF，`-ffile-prefix-map` 与 `-ffile-reproducible` 抹掉绝对路径与路径分隔符的差异。C 栈 1 MiB 放在线性内存最前面（`--stack-first`），栈溢出越过地址 0 即陷入，不会悄悄改写静态数据。脚本最后解析导入段，不是恰好 4 个 `petalfall.*` 函数即失败。
  - 模块不随 cargo 自动重编，改了 `plugin-runtime/` 要重跑脚本。`crates/petalfall-plugin` 的测试读环境变量 `PETALFALL_JS_RUNTIME` 指的文件，没设时读上面的产物；探针插件的目录可由 `PETALFALL_PLUGIN_PROBES` 换掉，把测试程序拷到别的机器上跑门槛时用。
  - 编进模块的第三方代码是 QuickJS-NG 与 wasi-libc，cargo 与 npm 的依赖树里没有它们，`app/scripts/third-party-licenses.mjs` 另从 `versions.env` 读它们的版本，补进第三方许可清单。
- 限额与时长（`limits.rs`，运行时、宿主与清单、界面的校验都从这里取值，不各写一份）：
  - 内存：每个实例的线性内存上限 64 MiB（`MEMORY_LIMIT_BYTES`，由 `StoreLimits` 执行），JS 堆上限 56 MiB（`JS_HEAP_LIMIT_BYTES`），低一截好让内存不足先在 JS 里抛出。堆上限在 QuickJS 的分配函数这一层执行（`JS_NewRuntime2` 带自己的分配函数），不用 `JS_SetMemoryLimit`：QuickJS 按上限拒绝时不经过分配函数，堆满到连错误对象都建不出来时抛出的是 `null`，内存不足的错误又可能不带说明文字，只有在分配函数里看到拒绝才分得清内存不足与插件自己 `throw null`。因此计的是 malloc 实际交出的字节（`malloc_usable_size`），不是 QuickJS 按块记的账。QuickJS-NG 0.18 把所有 InternalError 设为不可捕获，内存不足时抛的就是它，插件接不住，落到顶层报 `OUT_OF_MEMORY`；堆满到建不出错误对象时抛的 `null` 插件接得住，接住了就按它的返回值算。
  - 时长：面板渲染与面板事件 2 秒（`RENDER_BUDGET`）、命令 10 秒（`COMMAND_BUDGET`）、激活 2 秒（`ACTIVATE_BUDGET`），按沙箱内的执行时间计，不含等宿主 I/O 的时间：按墙钟算的话，事件处理里等一次联网请求就会超出渲染预算。整次调用另有 60 秒的墙钟上限（`CALL_WALL_LIMIT`），兜住链式等待。超限报 `Timeout { limit_ms }`。
  - 打断执行有两条路。主路是 `interrupt` 导入：QuickJS 每执行一定数量的字节码调一次，宿主在这里看预算与取消。它按字节码条数计、不按时间计，循环体里是一次很重的 C 内置函数（大对象的 JSON 序列化、垃圾回收）时，两次回调之间实测隔了十分钟以上。兜底的是燃料：导出函数走 wasmi 的可恢复调用，每片 5000 万燃料（`FUEL_SLICE`），一片用完回到宿主查一次预算、墙钟与取消，没到限就续一片。不按「每毫秒燃料乘预算」给一个总量：wasmi 按块计费，release 构建下 JS 解释器每毫秒约耗 6 亿燃料，几乎全在 C 代码里的 JSON 往返约 460 万，差一百多倍，单一总量兜不住两类代码。按现在的片大小，解释器每片八十多微秒，C 代码超限后最多多跑十毫秒上下。
  - 限频：联网每分钟 60 次（`FETCH_PER_MINUTE`）、通知每分钟 3 次（`NOTIFY_PER_MINUTE`），窗口按插件 id 挂在运行时上，不随实例走：实例作废重建后次数照算，插件不能靠让自己崩溃来重置。同时在等的宿主调用至多 64 个（`MAX_PENDING_HOST_CALLS`），单次请求 JSON 至多 `HOST_CALL_MAX_BYTES`，超了 JS 侧立即拒绝，不交给宿主。
  - 失败的归类（`CallError::counts_as_crash`）：`Timeout`、`OutOfMemory`、`Trap`、`Protocol` 计为崩溃，实例作废并立即释放 `Store`；`Cancelled` 作废实例但不计崩溃，在途的宿主调用随 future 一起丢弃；`Script`、`InvalidView`、`HandlerMissing` 不作废实例。还没进沙箱就已取消的调用直接返回 `Cancelled`，不碰实例。崩溃计数与停用（`CRASH_LIMIT`、`CRASH_WINDOW`）、空闲释放（`IDLE_RELEASE`）由接入方的插件管理实现。
  - 界面：渲染与事件的输出先过 `validate_view`（512 KiB、2000 个节点、深 12 层、单个字符串 4 KiB、事件负载 4 KiB，`openUrl` 的主机须落在清单 `open_url` 权限声明的范围内），不合格报 `InvalidView`。嵌套超过约 63 层时 serde_json 自带的递归上限先拦下，报 `Malformed` 而不是 `TooDeep`，宿主进程不会因此爆栈。
- 引擎与版本：wasmi 2.0.5，关掉默认特性，只开 `std`、`validate`、`auto-dispatch`：`Module::new` 只在开了 `validate` 时存在；不开 `auto-dispatch` 会无条件走尾调用分派，不优化的测试构建里深调用有爆原生栈的风险。优化构建里尾调用分派同样依赖代码生成：发行构建关掉了 LTO（根目录 `Cargo.toml` 的 `[profile.release]`），wasmi 照默认分成多个代码生成单元时，门槛测试在插件首次激活就栈溢出，所以 `wasmi`、`wasmi_core`、`wasmi_ir`、`wasmi_collections` 四个 crate 在发行构建里各编成一个代码生成单元。编译模式用默认的惰性翻译，加载时只校验，函数第一次被调用时才翻译。wasmi 是纯 Rust，没有 C 代码与调外部工具的 build.rs，cargo-xwin 交叉编译不用额外准备。门槛测试（见「测试与守卫」）不过时，依次试模块改用 `-O2`、换 wasmi 的编译模式、prelude 预编译成字节码、构建期预初始化 JS 运行时，仍不过再换 wasmtime 预编译，不留双引擎。参考机（Windows）与 CI 上测得的门槛数字写在引入 `petalfall-plugin` 的那个 PR 的说明里。
  - 根 `Cargo.toml` 给 `wasmi`、`wasmi_core`、`wasmi_ir`、`wasmi_collections` 在 dev 配置下开 `opt-level = 3`，测试配置随之继承。不优化时解释器跑内置 JS 引擎慢一个数量级：debug 测试里激活一个插件要 1.6 至 1.8 秒、一次面板事件往返约 2 秒，贴着 2 秒的沙箱预算，CI 运行机稍慢就判超时；开了之后分别约 50 毫秒与 45 毫秒。别的依赖照旧不优化。

### 插件系统

`petalfall-plugin` 的 `system.rs` 是插件系统的总入口 `PluginSystem`：可用性判定、登记表、概览，以及运行时、联网出口、安装与索引之间的接线。外壳在 setup 的 `-- plugins --` 块里打开它并托管，命令在 `commands/plugins.rs` 与它下面的子模块里。启动器一侧的能力经 `LauncherServices`（`launcher.rs`，外壳的 `plugin_host.rs` 实现）交给它：实例概况（门面的 `plugin_instances`、`plugin_instance_detail`，只有 id、游戏版本、加载器与 Mod 的公开信息，不带路径）、实例里的私有键值目录、推事件与当前的代理设置。它与运行时的 `HostServices` 方向相反：那边是插件发出的调用交给宿主，这边是插件系统向启动器取数据。落点一律经 `paths.rs` 的 `PluginPaths` 拼，插件 id 与版本只收校验过的类型。

- 可用性：`gate(版本, 是否官方构建)`。官方构建（编译时设了 `PETALFALL_OFFICIAL_BUILD`，即 `petalfall_core::plugins::OFFICIAL_BUILD`）只有预发布段是 `dev.N` 的预览版有插件系统，本机与 fork 构建都有；实验接口同一判定。前端的 `pluginsAvailable(buildInfo())` 是同一条规则。不可用的构建不读登记表：概览返回 `available: false`、列表为空，其余命令报 `plugin_unavailable`，`update_registry` 一律拒绝，登记表一个字节都不改（坏表也不改名），换回预览版自动恢复。
- 默认关闭：登记表的 `system_enabled` 默认 `false`。关着时不激活、不联网，除 `plugin_overview` 与 `set_plugin_system` 外的命令都报 `plugin_system_disabled`，远程开关关了报 `plugin_runtime_off`（各入口先调 `ensure_running`）。开发者模式也记在登记表里（`developer_mode`），不进 `config.json`；关掉时文件夹来源的插件写上停用原因 `developer_mode_off`。
- 登记表（`registry.rs`）：启动时只读它一次，会话日志记读表耗时；不初始化引擎、不跑插件代码、不联网。读不懂（不是合法 JSON、类型不对、`registry_version` 不是 1）时改名为 `plugins.json.broken-<本地时间>` 留作现场、按空表继续，概览的 `registry_recovered` 为真；读盘本身失败照样冒泡终止，与 `config.json` 一致。改登记表一律经 `update_registry`：在锁内的副本上改、原子落盘成功才换进内存，随后广播 `Change`（运行时据此丢掉相关实例，自动更新在 `IndexRefreshed` 后跑）并推 `registry_changed`。来源（`index`、`package`、`folder`）与停用原因（`crashed`、`revoked_malicious`、`revoked_defect`、`needs_newer_launcher`、`developer_mode_off`）存字符串，不认识的取值原样写回、按停用处理，来源不认识的插件不进概览。授权按种类存 `{ kind, hosts }`，经 `grants_from_records` 换成运行时的 `Grants`，不认识的种类与解析不了的主机不算授予；前端收回、重新授予权限用权限键（`network:<主机模式>`、`open_url:<主机模式>`、`instances.read`、`notify`）。
- 概览：读各插件当前版本（或文件夹）的清单合成状态（先看停用原因，再看远程开关、开发者模式、用户自己的开关，最后看接口兼容）、按主机逐项列出权限、取索引缓存里本机够得着的更高版本、取 `cache/shapes.json` 里记下的面板行数给首帧占位。作者写的权限理由命中设备码过滤时不显示。清单读不出的插件名字用 id 顶替、`description` 为空，原因放在 `manifest_error`；前端读概览时（`state/queries/plugins` 的 `readPluginOverview`）在简介的位置换成当前语言的说明。
- 接线：跨模块的依赖只经 `PluginNet`（联网出口）、`PluginIndex`（索引）两个 trait 与 `subscribe` 的变更广播。外壳 setup 里经 `install_net`、`install_index` 装上，漏装时第一次取用即 panic。
- 激活与限额：`runtime_manager.rs` 的 `PluginRuntimeManager` 由外壳在 setup 里托管，`commands/plugins/runtime.rs` 的五条命令（渲染面板、面板事件、执行命令，以及开发者模式下的界面校验与插件日志）都经它。第一次渲染面板或执行带代码的命令时激活，内置运行时模块也在那时才读盘编译（调试构建读 `plugin-runtime/out/petalfall-js.wasm`，发行构建读资源目录下的 `plugin-runtime/petalfall-js.wasm`）；10 分钟无调用释放，同一插件的调用串行。每次调用拿到实例锁后按此刻的登记表核对，激活时的登记项变了或文件夹来源的清单、`main.js` 改了就重新激活。收到 `Change` 时拿此刻的登记表去比：按旧登记项在跑的调用经取消令牌返回，对不上的闲置实例释放；不是见到变更就丢，广播异步送达，变更之后才开始的调用不该被它取消。限额与失败归类见上节。5 分钟内崩溃 3 次写停用原因 `crashed` 并推 `disabled`，要用户手动重新启用；崩溃在释放实例锁之前记下，排在后面的调用读到的是记过崩溃的登记表。插件自己的输出与每次失败的原因写 `logs/<id>.log`（单份写到 512 KiB 改名为 `.log.1`、替换上一份，再写新的，两份合计不超过 1 MiB），会话日志只记激活、崩溃（含超时与内存超限）、停用、存储超额与限频命中；通知与联网超过每分钟上限时，连着被拒的头一次在会话日志与插件日志各记一行，之后连着被拒的不再记。
- 界面的收尾（`views.rs`）：运行时校验过的界面再走三步才交给前端：说明块里的链接与按钮的 `openUrl` 同一规矩（https、主机在清单 `open_url` 声明的范围内，否则整份界面无效）；逐节点过文字过滤，疑似设备码的清空文字、标 `screened: "device_code"`，提到运行命令的保留原文、标 `screened: "run_command"`；数出大约占几行写进 `cache/shapes.json`，行数没变不写盘。开发者模式的界面校验工具走同样几步，逐条列出问题。
- 联网出口：只收 https，不收 IP 字面量与带用户名、口令的网址，主机按授予的模式匹配（`*.example.net` 匹配子域、不匹配它本身）。先在本机解析，任一地址落在回环、私网（含 IPv6 ULA）、链路本地、CGNAT、未指定、组播或广播即拒，198.18.0.0/15 不拒（许多代理工具用它做假 IP）。跟随用户的代理设置：直连时把连接钉在这次解析出的地址上，防 DNS 重绑定；走代理时由代理解析，这一层防护变弱。跳转手动跟、每跳重判，至多 5 跳；不带 Cookie 与落樱的任何凭据，User-Agent 固定为 `Petalfall/<版本> plugin/<插件 id>`。客户端同样从 `petalfall_base::http` 取：`build_pinned_client` 每一跳建一个，只钉这一跳的主机、不跟跳转；是否经了代理按响应的对端地址是不是钉住的地址判，经代理时记一句「经代理，未钉地址」。实现在 `net.rs` 的 `NetGate`：响应体边读边计、超过 16 MiB 中止，整次请求（含各跳）不超过请求给的时限，调用被丢弃时立即中止；跳转按浏览器的规矩改方法（303 改 GET，301、302 只把 POST 改 GET），换了主机不再带 `Authorization`。主机、地址或跳转被拒时插件拿到 `permission_denied`，联网失败拿到 `network`，`kind` 为 `dns`、`connect`、`timeout`、`too_many_redirects`、`response_too_large`、`redirect`、`cancelled` 或 `transport`。拒绝与失败的原因、「经代理」那一句都交给构造时给的日志闭包（`NetLog`，签名同运行时的 `HostServices::log`），按插件 id 写出。外壳给的闭包经 `api::append_plugin_log` 写进插件自己的日志 `logs/<id>.log`，不写会话日志。次数上限由运行时在交给出口之前判，出口不另记。
- 索引与吊销：索引在 `https://petalfall.org/plugins/v1/index.json` 与 cn 桶的同名路径，各带 `.minisig`，用编进程序的公钥验签，可信注释带单调递增的 `serial`，低于缓存的不用；验过的缓存在 `plugins/cache/`，读时重验。系统开着时启动 60 秒后在后台拉一次（缓存超过 12 小时才真去取），之后每 12 小时一次，打开「插件」分区时缓存超过 10 分钟也刷新。包只从编进程序的主机白名单取、只收 https、不跟跳转、按 sha256 与大小核对，大小超过 8 MiB 的不下。索引客户端是 `index.rs` 的 `IndexClient`，公钥表 `INDEX_PUBLIC_KEYS` 任一把验过即可（给备用钥留位置），空着时不联网、浏览索引报 `plugin_index_unavailable`；现在编进的一把密钥号 `D4C1ECB472573FE1`，与索引仓库的 `keys/index.pub` 是同一把。维护者吊销列表有四个插件种类：`plugin_version`、`plugin_publisher`（按公钥的 SHA-256 匹配）、`plugin_package`（按包的 sha256 匹配）与远程开关 `plugin_switch`（运行时整体停用）；标为恶意的写 `revoked_malicious`、不可重新启用，标为缺陷的写 `revoked_defect`。
- 插件用的吊销列表在 `petalfall-core` 的 `plugin_revocation.rs`（整合包用的在 `revocation.rs`，签名与公钥都另有一套，见「整合包启动前自动对齐、平台链接与吊销列表」）：顶层是格式名 `petalfall-revocations`、单调递增的 `serial`、签发时刻与条目数组，放在自更新清单所在的几处（`petalfall.org/updates/revocations/`、cn 桶的 `revocations/`、GitHub 的 `revocations` 发布），各带 `.minisig`，用编进程序的吊销公钥 `REVOCATION_PUBLIC_KEYS` 验签（空着时不取，现在就是空的），可信注释的 `serial` 与正文一致；编号低于本机缓存的不用。不认识的种类整条跳过并记日志，认识的种类里不认识的动作按最严处理（撤回按恶意，开关按停用），写法不对的条目整条跳过。插件条目的读法、匹配与处置在 `petalfall-plugin` 的 `revocations.rs`：`apply_plugin_revocations` 按 id 与版本、发布者公钥、包的 sha256 匹配（文件夹来源只按 id 与版本），恶意的每次都处置，缺陷的只在取到编号更高的列表时处置一次（用户自担风险重新启用后，同一份列表不再把它停掉）；没有要改的不写盘、不广播。这次列表里标为恶意的条目同时记在内存里：安装、接受更新、自动更新与回退在改登记表的同一步按同一套规则核对即将落下的版本，命中报 `plugin_revoked`（`malicious: true`），什么都不落；标为缺陷的不拦。远程开关只记在内存里：系统开着时，后台任务一起来先按本机缓存恢复它（只读盘），之后与索引同一节拍补取列表，缓存超过 24 小时才真去取，取不到用缓存，不拦任何东西；开关关上时运行时整体停用，原本能运行的插件各推一条原因为 `runtime_off` 的 `disabled`。外壳的接线在 `commands/plugins/index.rs`。
- 签名：插件包、索引与吊销列表共用 `petalfall_base::sign`：只认 minisign 的预哈希签名，可信注释按「键:值」取要的字段，不认识的键忽略；吊销匹配与给人看的指纹（前 128 位，4 位一组）用公钥 32 字节的 SHA-256，不用 8 字节的密钥号。自更新的验签另有一份（外壳的 `update_head.rs`），不共用。
- 宿主函数（第 1 级，宿主一侧在 `api.rs` 的 `PluginApi`）：`has`、`console`（写插件日志）、`notify`（权限 `notify`，每分钟 3 条，通知标题固定为「插件「名称」」，正文过 `petalfall_base::screen` 的文字过滤，疑似设备码的正文不交前端）、`storage` 与 `storage.forInstance(id)`（全局 1 MiB、每实例 256 KiB，`storage.rs`；实例存储只许当前面板的实例，或有 `instances.read`）、`settings.get`、`instances.list` 与 `instances.get`（权限 `instances.read`）、`net.fetch`（权限 `network`，经 `PluginNet`）。每个入口先判权限，被拒返回「权限被拒绝」，插件可以降级。没有让插件代码主动打开网址的宿主函数，能力表里也没有这一项（`has("open_url")` 为假）：那要在调用中途弹确认框等用户回答，前端没有这条路。`open_url` 只是权限，管的是界面里带 `openUrl` 的按钮、说明块里的链接与清单里的网址命令。界面由宿主代绘，插件只交界面描述；插件给的链接一律先弹确认框显示完整网址，再由 Rust 核对 https 与 `open_url` 授权后用系统浏览器打开。
- 包（`package.rs`）：`.pfplugin` 是 zip，文件本身与解开后的合计都不超过 8 MiB、至多 256 项（目录也算），不许符号链接与加密条目；包内路径过整合包的 `validate_relative_path`，不分大小写不得重名；扩展名或文件头属于可执行文件、压缩包或脚本的整包拒收。根目录必须有清单与 `LICENSE`，`main` 不超过 2 MiB，`assets/` 下只放 PNG（每张不超过 256 KiB、256x256，合计 4 MiB）。签名是盖住 zip 全部字节的 minisign 分离签名，可信注释的 `id`、`version`、`api` 与清单逐项相等。开发者模式下未打包的文件夹走同一套规则、不验签。图标解码后重新编码成只含像素的 PNG，经 `plugin_icon` 以原始字节交给前端。
- 安装与更新（`install.rs`）：分两步。预览取包、校验、解到 `staging/<token>/`，算出相对已授予集合新增的权限；用户确认后凭 token（10 分钟有效、只能用一次）落盘，新装授予预览里列出的全部权限。发布者公钥在第一次安装时固定：索引来源取索引条目里的公钥；旁加载的包旁边有同名 `.minisig` 时用已固定或索引里的公钥验签，两处都没有就按未签名处理。之后同一 id 换了钥一律拒装（`plugin_publisher_changed`），已装的停在旧版本，不做换钥交接。`packages/<id>/` 只留当前、上一版与待确认的那一版，可回退到上一版（授权只留那一版声明过的）；卸载删包、图标、全局键值与日志，实例里的私有键值随实例保留。自动更新在每次索引刷新后跑，只管索引来源的插件：同一把发布者钥、权限是已授予集合的子集、该版本在索引里发布满 24 小时，三条同时成立才装；只差权限一条的把包解好记进 `pending_update`，旧版本照常工作，`accept_plugin_update` 授予新增权限后切换；回退过的不会被自动装回不高于回退前的版本。安装、更新与卸载都不登记任务、不写 `tasks.json`。
- 检查工具 `petalfall-plugin-check`（`src/bin/`）：`check <包> [--sig <签名文件> --pubkey <公钥>]` 用安装时的同一套代码查包，`capabilities` 按 JSON 打出能力表；插件索引的 CI 与插件 SDK 用它。
- 安装、更新与卸载不登记任务、不写 `tasks.json`。

## Tauri 外壳（app/src-tauri）

| 模块 | 职责 |
| --- | --- |
| `lib.rs` | 装配：日志、panic 钩子、插件、managed state、命令注册（按领域分块）。panic 钩子在日志初始化之后装上，把负载、位置、线程与回溯以 error 写进启动器日志再交回原钩子：setup 失败时 Tauri 把错误转成 panic，GUI 程序的 stderr 没人看得到 |
| `commands/<领域>.rs` | 一个领域一个文件：accounts、appearance、art、capes、config、crash_bisect、diagnostics、discover、foreign、history、instances、java、launch、mods、modpack、news、servers、shortcuts、skins、system、tasks、updater、window |
| `commands/system.rs` 的 `StartupNotices` | 启动时遇到、但不妨碍继续运行的问题（见下文「启动提示」），setup 时装进 managed state |
| `commands/error.rs` | 门面错误到 `{ code, message, detail? }` 的映射与错误码表 |
| `commands/update_stall.rs` | 自更新下载的卡死判定：插件的逐块回调里记字节，`commands/updater.rs` 另起定时器来问，看满一个观察窗口后窗口内收到的字节低于下限即判卡住。卡死的连接不再触发回调，所以判定靠定时器，不靠回调 |
| `commands/update_sources.rs` | 自更新包的多源下载规则：从清单平台条目的扩展字段 `x-sources`、`x-size` 解析候选源与大小上限（`package_plan`，含 https、主机白名单 `ALLOWED_SOURCE_HOSTS`、`github.com` 上本仓库 Releases 附件的路径前缀、源名、去重与条数上限的校验，大小压在与清单无关的硬上限 `MAX_PACKAGE_SIZE` 以内），判定一个源失败后记成哪一类、换不换源（`judge`），汇总全部已试源的失败（`sources_failed`）。逐个源下载的循环在 `commands/updater.rs`，排先后在 `petalfall-core` 的 `launcher_update.rs`，见下文「自更新的清单与下载源」 |
| `commands/update_channels.rs` | 更新通道的纯判定：两把公钥的钥表（`channel_pubkey`，两个 `.pub` 文件经 `include_str!` 编进所有构建）、按偏好要问的通道（`followed_channels`）、生效的偏好与它和本包通道的关系、一个端点与一个通道的结果、整次检查的结论与跟随规则（`conclude`）、挑中别的通道的候选之前要不要先写下偏好（`must_save_preference`）。不发请求、不读配置 |
| `commands/update_head.rs` | 清单头核验：不下载安装包，按通道的公钥验清单里签名串的全局签名与可信注释里的版本（`verify_head`）；config.json 里记下的见过的最高版本按通道逐项重验（`read_seen_entry`） |
| `commands/update_slot.rs` | 自更新在一次会话里的槽位：各通道最近一次取清单的结果、候选、下好的包（记着用意：普通更新包或切换包，检查之后按用意定去留）、本次会话被拒的版本、退出时安装、偏好代号与忙碌标记。只管内存里的状态与规则，拒绝时交回原因，错误码在 `commands/updater.rs` 定 |
| `commands/update_package.rs` | 下好并验过签的更新包能不能交给安装程序：读载荷头，头读不出或头里的版本不是清单给的那一版按签名无效报，包认得的数据格式号比本版的小报 `update_data_too_new` 并记进被拒的版本（`judge_package`、`vet_download`）；立即切换的包在这之间多看一项能力位（`judge_switch_package`、`vet_switch_download`） |
| `commands/update_switch.rs` | 立即切换到更慢的通道：出厂底线的读取与解析（`release_floors`、`parse_floors`），判定（`judge_switch`，纯函数，只读槽位与配置、不发请求），外壳里唯一关掉装完重开、配了 `installer_args` 的检查器 `switch_checker`，以及 `prepare_channel_switch`、`download_channel_switch`、`cancel_channel_switch` 三条命令。判定与命令返回的 DTO 在 `commands/updater.rs`：`updater_info` 也带判定，字段类型要与它同样公开。见下文「自更新的清单与下载源」的立即切换 |
| `facade.rs` | 门面的读写锁与快照规矩 |
| `tasks.rs` | 长任务登记与取消（`TaskRegistry`）、前端任务表的持久化（`TaskJournal`） |
| `events.rs` | 门面事件转发成 Tauri 事件 |
| `textures.rs` | 自定义协议 `petalfall-tex`：从游戏 jar 读取原版材质给前端，不经过门面锁 |
| `packs.rs` | 实例页「资源」标签：资源包与光影的列表（图标登记到材质协议）、启停与排序、切换光影、移至回收站、从本地添加、认出平台来源与检查更新 |
| `logging.rs` | tracing subscriber，每次启动写一个日志文件 |
| `window.rs` | 主窗口兜底显示；自更新安装程序没拉起来时重新显示主窗口（插件拉起之前已把窗口藏起）；生产构建关闭 WebView2 浏览器快捷键；装上原生拖放、渲染进程故障后的自动重载、页面可见性同步与标题栏拖动的收尾 |
| `window_state.rs` | 主窗口记住大小、位置与是否最大化，存在 `<数据目录>/window-state.json`：记常态时客户区的屏幕物理矩形与当时的缩放比例，最小化期间的变化不记。启动时在窗口隐藏期间摆回去：落到与记下的矩形重叠最多的那块屏，尺寸按逻辑像素换到那块屏现在的缩放，再整个夹进它的工作区；哪块屏都不重叠就居中到主屏。最小尺寸以窗口配置为底、按界面缩放放大（见 `ui_scale.rs`），摆位与运行中改缩放后的夹回都用放大后的值。上次是最大化的，隐藏期间先撑到工作区大小，前端首帧后经 `reveal_main_window` 一次 `SetWindowPlacement(SW_SHOWMAXIMIZED)` 直接最大化地显示，还原矩形设成记下的常态矩形；不在隐藏时调 tao 的最大化：它对隐藏的窗口只记下标志，到显示时才真的最大化，首帧会按常态的尺寸排版，先撑到工作区大小再调又会让还原矩形变成工作区大小。窗口停止变化 1 秒后原子写一次，退出时再补一次；文件读不出按首次启动处理并记 warn，不拦启动 |
| `ui_scale.rs` | 界面缩放：把外观的 `ui_scale` 经 `WebviewWindow::set_zoom` 设到 WebView 上，主窗口的最小客户区按同一倍率放大。启动时在 setup 里、摆位与前端加载之前设好，首帧即为最终缩放；WebView2 的缩放跨导航保留，渲染进程重载后仍在。`set_appearance` 带 `ui_scale` 时，落盘之前按窗口所在屏（取不到用主屏）的工作区检查，放大后的最小尺寸放不下报 `invalid_argument`（`detail.reason` 为 `scale_too_large`，`percent` 是被拒的那档）、什么都不改，100% 不查；落盘之后在 UI 线程上按门面此刻的值设到窗口，模块内的串行锁保证连续切换时最后设上的是最后落盘的那档，等 UI 线程时不持门面锁（UI 线程上的退出流程要拿它）。窗口比新的最小尺寸小时由系统撑大，撑出工作区的部分按摆位的规则夹回所在屏（`window_state::keep_inside_work_area`）；窗口最大化或最小化着时只设缩放，最小尺寸等回到常态再补设，因为 tao 设最小尺寸会把最大化的窗口还原。不走前端的 `setZoom`：摆位时就要用放大后的最小尺寸，那时前端还没加载，也不必给 WebView 多授一项权限 |
| `page_visibility.rs` | 主窗口最小化时把 WebView2 的 `IsVisible` 设为假，还原时设回真：WebView2 收不到顶层窗口的这两个消息，不告诉它就一直按可见出帧。只在状态翻转时才碰 controller，JS 与事件在隐藏期间照常运行 |
| `window_drag.rs`（仅 Windows） | 标题栏拖动的收尾：拖动请求到窗口层时鼠标已经松开（触控板轻点、界面正忙），系统不进移动循环，窗口层的「正在拖」标志就一直留着，之后标题栏拖不动。在窗口过程里于 `WM_NCLBUTTONDOWN` 处理完后补一条 `WM_EXITSIZEMOVE` 清掉它。安装引导程序的窗口同样处理（`app/src-tauri-setup/src/boot.rs` 的 `end_drags`） |
| `drop.rs` | 主窗口原生拖放：在 WebView2 的子窗口上注册自己的 `IDropTarget`，读拖入的文件列表与 authlib-injector 服务器链接，经 `petalfall://window-drop` 推给前端 |
| `renderer.rs` | 主窗口 WebView2 渲染进程退出或无响应时自动重载页面，60 秒内最多 2 次；用完即停下并记 error，之后安静满 60 秒才重新计数。停下后网页里的标题栏与关闭键都没了，关闭请求（Alt+F4、任务栏）由后端直接销毁窗口 |
| `exit.rs` | 正常退出（`RunEvent::Exit`）时的收尾：有游戏还在跑时先让各局的会话日志落盘（`commands/launch.rs` 的 `mark_on_exit`，各局并行写，共用一个 2 秒时限，局数多了也不拉长退出），再停下进行中的崩溃排查（`crash_bisect::stop_on_exit`，最多 3 秒，见「崩溃排查（Mod 二分）」），再关上外置令牌轮换的闸、等进行中的轮换落盘（限时 3 秒），补写游玩记录里待补的改动（限时 3 秒）与主窗口状态（限时 1 秒），最后按需拉起更新安装程序。中间的令牌与游玩记录两步是 `persist_before_exit`，自更新拉起安装程序之前也走它 |
| `data_gate.rs` | 启动时的数据目录关卡：读配置之前调 core 的 `check_data_root`，数据被更新的版本用过、记号读不懂或没能记下时，在建窗口之前按系统显示语言弹对话框说明（简体、英文、繁体），`run()` 随即返回（见「磁盘布局」下的「数据格式号」） |
| `channel_handoff.rs` | setup 里门面就位之后，消费一次安装引导程序留下的换通道交接记录，把更新通道偏好对上（见「自更新的清单与下载源」）。只在支持自更新的构建里做 |
| `gpu.rs` | 经 DXGI 列出本机硬件显卡，看出 Windows 按高性能与省电偏好各挑哪一块（`gpu_adapters` 命令用）；Windows 10 1803 之前没有按偏好枚举，退回系统顺序且不标首选；非 Windows 为空 |
| `single_instance.rs`（仅 Windows） | 同一数据目录只跑一个启动器：再次启动时把已有窗口叫到前台（`window.rs` 的 `front_on_second_launch`：先还原最小化，再取得焦点），新进程随后退出。占位与唤醒是同一个具名事件 `Local\Petalfall-<小写且反斜杠换成斜杠的数据目录>`：由系统保证只有一个进程创建成功，进程退出（包括崩溃）后系统回收，下一次启动不会被残留挡住；后来者对它 `SetEvent`，先来者的监听线程醒来叫窗口，事件自动复位，先来者还没开始监听时的那次唤醒留到开始监听时生效。叫到了前台，先来者再置应答事件（占位名后加 `|answer`，手动复位，在等的后来者都看得到），后来者看到才退出。还原与取得焦点是投递给事件循环的消息，窗口已销毁时照样报成功，所以叫完再读一次可见性，读到了才应答。先来者正在退出时（窗口已关，退出收尾还要落几秒盘）不应答，后来者每 100 毫秒看一次应答、试一次占位，等它退出、占位被系统回收后自己接手，启动器日志记下等了多久；先来者退出之前不接手，两个进程不能同时写一份数据。后来者只唤醒一次，不会应答的旧版本每收到一次唤醒都会抢一次焦点；唤醒前先清掉上一回的应答，先来者放行过时不清。等着的后来者里有一个接手后也置上应答，其余的由它的窗口兑现，不在它关掉之后各开一个。先来者要拉起安装程序时（「退出时安装」与「立即安装」），在更新插件的退出前钩子里（`commands/updater.rs` 的 `before_installer_launch`，插件把包解成了才调它，随后拉起安装程序）放行：置上放行事件（占位名后加 `|released`，手动复位）与应答，打发走在等的后来者，放行之后、先来者退出之前才到的后来者看到放行同样退出，后来者不清放行事件，只有新占到占位的进程清掉上一代留下的，安装完由安装程序重新打开落樱；解包失败、没过安装前的关卡时不置，「退出时安装」照常退出，后来者照常接手；后来者占到占位之后还要复查一次应答，免得先来者刚放过行就退出时被它抢先接手、挡住安装程序替换文件。先来者 18 秒（`TAKEOVER_WAIT`，用例核对它盖住退出收尾各段时限之和）内既不应答也不退出时，后来者同样退出，不留日志。后来者带着启动请求（从桌面快捷方式打开）时，事件带不了内容：唤醒之前先把请求写成交接文件（见下一行 `external_launch.rs`），先来者叫到了窗口才读，读完再应答，叫不到时不读，留给接手的那个进程。按数据目录而不是按应用标识占位，两份便携版的数据互不相干，可以各开各的。占位在日志初始化之前执行（每次启动都开一份新日志、清掉最旧的，连点几下图标会把正在用的那份挤掉）；占位失败只记 error 日志、不拦启动，拦下来就是双击后什么都没有，而这只是少了一层防重复打开 |
| `external_launch.rs` | 从落樱外面来的启动请求（桌面快捷方式，见「桌面快捷方式」）。启动参数只有一种写法 `--launch <实例名> --game-dir <游戏目录> [--world <存档文件夹名> \| --server <服务器地址>]`，只表达启动某个游戏目录里的某个实例：名字与值成对、不看先后，缺了、重了、空着、多出认不得的都算无效（`ExternalLaunch::from_args`）；无效的也交给前端说明，不静默打开主窗口。占到数据目录的进程把自己带来的请求放进 managed state `ExternalLaunches`；落樱已开着时，新进程在唤醒它之前把请求原子写成 `<数据目录>/cache/launch-requests/<unix 毫秒>-<pid>.json`（`{ created_at, launch }`，先写临时名再改名，读的一方只认 `.json`，看不到半份）。占到数据目录的进程启动时（排在数据目录关卡之后）、之后每次叫到窗口时读出全部请求并逐个删掉，按文件名即先后排；60 秒（`HANDOFF_TTL`）没人取的作废删掉，不会隔很久突然启动游戏；内容认不得的按无效交出。叫到窗口时读到了请求就推 `petalfall://external-launch`，前端调 `take_external_launches` 取走。框架登记的启动参数只留程序自己（`env_without_launch_args`）：更新插件把那里的参数原样交给安装程序，装完重开时带回来就会把游戏再启动一遍 |

### 自更新的清单与下载源

每个通道一份权威清单，放在香港机的 `/srv/petalfall/updates/<通道>/latest.json`，经公网 HTTPS 对外。版本号的形状与通道一一对应，版本属于哪个通道由 `petalfall-release` 的 `Channel::of` 判出：没有预发布标识的是正式版，预发布标识的第一段是 `dev` 或 `beta`（后面只跟数字，不分大小写）的分别是预览版与测试版。启动器与安装引导程序用的是同一份规则。

| 通道 | 界面上叫 | 端点（通道内按顺序问） | 哪些版本 | 验签公钥 |
| --- | --- | --- | --- | --- |
| dev | 预览版 | `https://petalfall.org/updates/dev/latest.json`（`DEV_ENDPOINT`），再是 GitHub 滚动预发布 `dev-build` 上的 `latest.json`（`dev_endpoint()`） | 预发布标识第一段是 `dev` 的版本，形如 `1.0.0-dev.42` | `.github/dev-updater.pub` |
| beta | 测试版 | `https://petalfall.org/updates/beta/latest.json`（`BETA_ENDPOINT`），只有这一个 | 预发布标识第一段是 `beta` 的版本，形如 `1.0.0-beta.3` | `.github/release-updater.pub` |
| stable | 正式版 | `https://petalfall.org/updates/stable/latest.json`（`PRIMARY_ENDPOINT`），只有这一个 | 没有预发布标识的版本，形如 `1.0.0` | `.github/release-updater.pub` |

- 快慢次序是 dev 最快、beta 其次、stable 最慢（`Channel::is_faster_than`）。版本号的基础号取自 `app/src-tauri/tauri.conf.json` 的 `version`，dev 与 beta 的发布流水线要求它形如 X.Y.0、主版本至少为 1，补丁段只有正式版补丁用；同一基础号下 semver 恒有 `X.Y.0-beta.M < X.Y.0-dev.N < X.Y.0`：预发布标识按字母比，beta 排在 dev 前面，后面的序号再大也没用。所以「预览版不低于测试版、测试版不低于正式版」不会自然成立，靠发布流水线的版本先后检查挡住违规的构建（见下文的发布链路），客户端另有跟随规则兜底（见下文）。
- 预发布标识的第一段既不是 `dev` 也不是 `beta`（`rc`、`alpha` 等）时认不出通道，判为不支持自更新，原因是 `unknown_channel`（见「装配与状态」的启动器更新一条），一个端点都不问。认不出就关掉，不落到 stable：落到 stable 的话，这样的包会去问正式版的清单。关于页的通道标签另由 `app/scripts/build-info.mjs` 推出，预发布标识同样只认 `dev`、`beta`，别的标识在构建时直接报错，所以 CI 出不了这种包，`unknown_channel` 只是兜底；没设 `PETALFALL_OFFICIAL_BUILD` 的本机与 fork 构建标成 `local`，关于页写「本机构建」，不按版本号推。
- 清单端点不探测，也不看「文件下载源」设置：清单只有几百字节，测速省不下时间，反倒多一轮请求。dev 清单先问香港机，国内连 GitHub 常常不通。
- dev 清单在香港机与 GitHub 两处发布，是同一个文件、字节相同：dev.35 及更早的客户端只认 GitHub 那一份。
- beta 清单只认香港机这一处，不设 GitHub 后备。清单本身不签名，而 GitHub Releases 能被 dev 的 `publish` 作业与 CLA 作业改写（两者都有 `contents: write`）；只有一个来源时，香港机挂了只是暂时收不到更新，不影响启动和游戏，出了坏版本也只要撤这一处。这个地址编进了每个测试版，要长期保持可用。每版的预发布 `v<版本>` 上也附一份 `latest.json`，客户端不读它。stable 清单同样只认香港机这一处，理由相同，每版的 Release `v<版本>` 上也附一份。
- 三个通道都由 CI 发布（见下文的发布链路），各由推送一个分支触发：dev 经 `.github/workflows/dev-build.yml`，beta 经 `.github/workflows/beta-release.yml`，stable 经 `.github/workflows/stable-release.yml`（推送 main）。

**按偏好问哪几个通道。** 本机存一个更新通道偏好（存法见下文「通道偏好与交接记录」），没选过时等于安装包自己的通道。每次检查只问偏好通道和比它慢的通道（`followed_channels`），各通道的清单与安装包只用这个通道的公钥验：

| 偏好 | 问哪些清单 | 验签公钥 |
| --- | --- | --- |
| dev | dev（先香港机，再 GitHub `dev-build`）、beta、stable | dev 清单用 `.github/dev-updater.pub`，beta、stable 清单用 `.github/release-updater.pub` |
| beta | beta、stable | `.github/release-updater.pub` |
| stable | stable | `.github/release-updater.pub` |

- 比偏好快的通道一律不问：偏好是用户要的最快那条线，更快通道的版本不该自己找上门来。更慢的通道都问：正式版发布时测试版用户要拿得到它；快通道停发或撤回、慢通道有更高的版本时也要跟得过去。
- 两把公钥由 `commands/update_channels.rs` 的钥表（`channel_pubkey`）经 `include_str!` 无条件编进所有构建，不加构建开关。每个检查器都显式设上所问通道的那一把，插件下载后验签用的也是它，不沿用插件配置里注入的那一把：注入的只属于本包的通道，跟随别的通道时拿它验必然对不上。发布钥同时管测试版与正式版，所以偏好预览版的用户也会用它验跟随来的测试版、正式版的包。
- 能不能自更新多一条判断：注入的 `plugins.updater.pubkey` 去掉首尾空白后必须等于钥表给本包通道的那一把，否则判为不支持，原因是 `pubkey_mismatch`。fork 构建注入了自己的公钥、却没换两个 `.pub` 文件时就是这样；本机构建不注入公钥，照旧是 `missing_pubkey`。编进去的两把都不会让它们能自更新。

**清单头核验**（`commands/update_head.rs` 的 `verify_head`）。清单本身不签名，但本平台条目的 `signature` 是安装包的 minisign 签名，其中的「全局签名」只盖住 64 字节的文件签名与可信注释，不盖安装包，凭公钥就能验；CI 签名时把版本写进可信注释（见下文的发布链路）。所以每个给出清单的端点都当场核验它的清单头（清单的 `version` 加本平台条目的签名串），不用下载安装包：

1. 形状：`version` 按通道规则判出的通道就是所问的通道。测试版与正式版共用一把钥，只看签名分不出别的通道的合法包被放进了这份清单。
2. 签名：签名行的密钥号等于这个通道公钥的密钥号；用这把公钥验得过全局签名；验过之后，可信注释里恰好有一个 `version:` 字段，按 semver 等于清单的 `version`。

任何一条不过，这个端点算清单异常，记 error 日志，问通道内的下一个端点。验过的清单头说明这个版本号确实由这个通道的钥签发过、形状又属于这个通道：伪造的高版本号进不了界面，也记不进见过的最高版本。清单里的 `notes`、`pub_date` 仍未签名，只作显示。

**见过的最高版本。** 每次取清单结束，某个通道验过的清单头高于本机记录（或记录缺失、作废）时，记进 `config.json` 的顶层键 `seen_update_versions`，形如 `{"beta": {"version": "1.0.0-beta.4", "signature": "<清单里原样的签名串>"}}`，没见过的通道不写。每次检查只读这次要问的那几个通道的项，逐项按上面两条重验（`read_seen_entry`）：某一项不过只废这一项，当这个通道没有记录、记 error 日志，下次取到这个通道的清单时覆盖；整个值不是对象时当作都没有记录，同样记 error 日志，下次写入时换成新对象；不认识的通道键与这次没问的通道的项原样写回。所以本机程序只能把记录删掉或改低，改不高。写不进去只记 error 日志，不挡检查与下载，这次照样用内存里验过的清单头判定。正在运行的版本不并进这份记录：手动安装的包没经过更新公钥校验，一个带官方公钥、版本号夸大的非官方构建跑一次，就会把真实的更新全部冻住。

**端点与通道的结果**（`EndpointOutcome`、`ChannelOutcome`）。验过的清单头低于这个通道见过的最高版本时，多半是回放的旧清单：这个端点判为旧于本机记录，记 warn 日志，接着问通道内的下一个端点。回放旧清单压不低本机记录，也就引不到更旧的版本；等于记录的照常可用。一个通道这次的结果是下面四种之一，连同验过的版本与清单里的发布时间记进 `updater_info` 的 `channel_heads`（整次检查失败时也记）：

| 结果 | 什么时候 |
| --- | --- |
| `published` | 某个端点给出了验过、且不低于本机记录的清单头，以第一个为准 |
| `not_published` | 所有端点都确认 404：这个通道还没有发布。正式版首发之前就是这样，不算失败 |
| `stale` | 每个端点都给出了清单头，且全都低于本机记录 |
| `failed` | 其余情形，含清单异常；有端点失败或 404、其余端点低于本机记录的也算，没给出清单的那个端点上说不定有更新的版本 |

**整次检查的结论**（`conclude`）：

- 偏好通道 `failed` 报 `update_check_failed`（`detail` 的形状见下文的检查清单）；偏好通道 `stale` 报 `update_source_stale`，`detail` 是 `{ channel, offered: [{ endpoint, version }], seen }`，界面不说已是最新。两种都是整次失败，候选与已下好的包不动，也不看更慢的通道：偏好通道的清单被挡住时拿慢通道的结果顶上，挡清单的人就能把用户带去慢通道。
- 更慢通道的 `failed`、`stale` 只记 warn 日志，那个通道这次没有候选。
- 其余情形在 `published` 的通道里挑候选：要严格新于当前版本、不低于本机记下的那个通道的最高版本、满足下文的跟随规则、不在本次会话被拒的版本里，取余下里版本最大的那个；不同通道的版本号形状不同，不会并列。挑不出时，偏好通道 `published` 为已是最新，`not_published` 为还没有发布（不算失败，处理同下文检查清单里的 404）。

**跟随与「等它追上来」。** 生效的偏好与本包通道的关系（`updater_info` 的 `relation`）有三种：`same`，偏好就是本包的通道；`waiting`，偏好更慢，例如预览版用户选了测试版；`following`，偏好更快，例如测试版用户跟随装上了正式版的包。

- 跟随须核心号前进：关系是 `same` 或 `following`、而候选来自比本包更慢的通道时，它的核心号（去掉预发布段的 X.Y.Z）必须大于当前版本的核心号，否则不当候选，记 warn 日志。同一基础号下正式版按 semver 最大，没有这一条，预览版清单被冻住、或发版漏了先抬基础号时，偏好预览版的用户会被「升级」到核心号相同、内容却更旧的正式版。例外是测试版跟随同号正式版：正式版与本基础号最后一个测试版的源码相同。
- 等它追上来（`waiting`）不受这一条约束：用户已经选了接受慢通道的内容。后台照常按偏好检查，不问本包所在的更快通道，不下载、不重装、不动数据。同一基础号下测试版总低于预览版（`1.0.0-beta.999 < 1.0.0-dev.1`），所以从 `1.0.0-dev.N` 换到测试版的人，要等到正式版 `1.0.0` 发布才会收到候选，期间收不到任何更新；装上之后本包的通道变成慢通道，等待自然结束。
- 候选来自别的通道、而偏好是缺省（键不存在、为 `null` 或认不出）时，同一次检查里先把偏好写成本包当时的通道，再报有更新（`must_save_preference`）：不写的话，测试版用户跟随装上正式版之后本包的通道变成正式版，缺省的偏好跟着变，他会悄悄成为正式版用户，再也收不到下一班测试版。写之前在门面的写锁里确认偏好仍是缺省，检查期间用户选过就不写；写不进去时把这一版记进本次会话被拒的版本（原因 `preference_unsaved`），在其余候选里再挑；同一次检查里不再重写，再挑出别的通道的候选也照样记进被拒的版本，最后挑出的要么来自本包的通道，要么没有候选。

**代号与忙碌标记**（`commands/update_slot.rs`）。`set_update_channel` 只收 `dev`、`beta`、`stable`，别的报 `invalid_argument`；有下载或安装在进行时报 `update_busy`，什么都不写。它先把偏好写进配置，写成之后生效值变了才动槽位：偏好代号加一，清掉按旧偏好得来的候选、已下好的包、`channel_heads` 与原因为 `preference_unsaved` 的被拒记录，关掉「退出时安装」。生效值没变时只写盘；写不进配置时报错，槽位不动。先清槽位再写配置的话，夹在两步之间开始的检查会拿着新号读到旧偏好。检查与下载开始时取号，落槽位时号变了就什么都不落，报 `update_superseded`，前端据此作废这次检查。下载与安装进行中置上忙碌标记，这期间再开一次下载、立即安装、改偏好以及立即切换的三条命令都报 `update_busy`；退出时安装占不到这个标记（「立即安装」正在落盘，或还在下载）就不装，只记 warn 日志。立即安装与退出时安装都先过同一道关卡（`installable`），按包的用意与安装路径分：普通更新包要严格新于正在运行的版本；切换包只能立即安装，条件见下文的立即切换。没过报 `update_not_ready`，不交给安装程序；退出路径上没有前端，没过只记 error 日志。

**下载验签之后读包头**（`commands/update_package.rs`）。插件下载并验签、交回字节之后，收进槽位之前，经 core 的 `package_info` 读包里的载荷头（格式见「装配与状态」的启动器更新一条）。更新包就是引导程序本身，载荷头在签名的覆盖范围里，读出的内容可信：

- 头读不出，或头里的版本不是清单给的那一版：报 `update_signature_invalid`，立即停。字节已验过签，换个源下到的也是同一份。
- 包认得的数据格式号比本版的 `DATA_FORMAT` 小（不带这个号的旧包按 0 算）：装上读不了现有数据。丢掉字节，报 `update_data_too_new`，`detail` 是 `{ version, channel }`；本次会话把这一版记进被拒的版本（原因 `data_too_new`），之后的检查不再把它当候选。

两种都要在交给安装程序之前判：交出去之后插件会拉起引导程序并结束启动器，引导程序再拦下，用户回到落樱，下一轮检查又是同一版，绕成一个圈。清单里没有数据格式号，被挡只能在下载验签之后才知道，所以被挡的版本每个会话会白下一次包；按发版规矩正常发出的版本不会撞上这道关。

**立即切换到更慢的通道**（`commands/update_switch.rs`）。关系是 `waiting`（偏好 P 比本包的通道慢）时，用户可以不等 P 追上来，直接装上 P 的清单上此刻的版本 h。P 只会是 beta 或 stable，各只有一个香港端点；目标永远是 h，不能挑任意旧版本。h 严格旧于正在运行的版本，自动更新那条路只认严格更新的版本，碰不到它，所以判定、取包、核包、收包与安装各有自己的关卡。新增的状态（被拒的切换目标、下好的切换包）都只在内存里，`config.json` 不加键，数据格式号不变。

- `prepare_channel_switch`：与 `check_update` 做同一次检查（各通道结果、结论与见过的最高版本照常落），再判定，返回 `{ judgment, candidate }`。判定为 `ready` 时 `candidate` 是 h 的 `UpdateDto`：`switch` 为 true，`channel` 为 P，`notes` 与 `date` 取自清单（未签名，只作显示）；其余判定为 null。判定结果不当错误报；不支持报 `updater_unsupported`，有下载或安装在进行报 `update_busy`，关系不是 `waiting` 报 `update_not_available`，检查本身的失败照 `check_update` 报（`update_check_failed`、`update_source_stale`、`update_superseded`）。它不下载，也不把 h 放进 `available`。
- `download_channel_switch(task_id, expected_version)`：长任务，忙碌标记、任务登记、取号、进度与换源事件、取消都同 `download_update`。开头整套重查、再判一次，不是 `ready` 按下表报错；h 不等于 `expected_version`（用户在面板上看到的那一版）报 `update_not_available`。之后取包、按同一套多源计划下载、核包、收包，返回 `switch` 为 true 的 `UpdateDto`。不复用 `download_update`：它按自动更新的规则挑候选，挑不出比当前新的版本就没有东西可下。
- `cancel_channel_switch`：丢掉已下好、还没安装的切换包（普通更新包不动），返回之后的 `updater_info`；没有切换包时什么都不做。它占忙碌标记，占不到报 `update_busy`；进行中的下载照旧用 `cancel_task` 取消。

判定（`judge_switch`）按下表的先后，命中即停。版本一律按 semver 优先级比（`compare_versions`），只差构建元数据的算同一版。`updater_info.switch` 在关系为 `waiting` 时按本次会话最近一次取清单的结果算出同一个判定，界面在用户点之前就知道那一行怎么说，其余关系为 null；`prepare_channel_switch` 拿新取的清单再判一次。

| 判定 | 条件 | 下载开头报 |
| --- | --- | --- |
| `unknown` | 槽位里没有 P 的结果：本次会话还没取过清单，或改偏好之后还没取过 | 下载开头刚取过清单，不会走到；走到即调用方违约，记 error 日志，报 `update_not_available` |
| `check_failed` | P 这次是 `failed` 或 `stale` | 失败已照检查报错；走到同上 |
| `not_published` | P 的端点都答 404：还没有发布，或撤回期间 | `update_not_available` |
| `caught_up` | h 不严格旧于当前版本，或这次检查挑出了自动更新候选：走普通更新 | `update_not_available` |
| `below_floor` | 出厂底线读不出；h 低于 P 的出厂底线；h 低于 P 见过的最高版本 | `update_below_floor` |
| `data_too_new`、`target_unsupported` | 本次会话因读不了本机数据、或因载荷头没有切换能力拒过 (h, P) | `update_data_too_new`、`update_switch_target_unsupported`，`detail` 是 `{ version, channel }` |
| `ready` | 其余 | |

取包分两步。下载开头的重查与 `check_update` 完全相同，每个端点照旧用 `check_checker`，结论照常落槽位。`check_checker` 的比较器只为严格新于当前的版本造出插件的 `Update`，h 拿不到，所以判定为 `ready` 之后，再用 `switch_checker` 按 P 的端点先后单独问一次（几百字节），取到版本等于 `expected_version` 的 `Update` 为止；取不到报 `update_not_available`，插件出错报 `update_check_failed`。两次之间清单换了版本时这里对不上，界面让用户重看，不会装错版本。

`switch_checker` 只由 `download_channel_switch` 调：经 `channel_builder` 起步（设上 P 的公钥），比较器在清单版本严格旧于当前版本时才为真（返回之前同样记下清单头，与 `check_checker` 对称），另设 `restart_after_install(false)` 与 `installer_args(["/R", "/CHANNELSWITCH"])`。插件 2.12.0 关掉装完重开时整串到 `/UPDATE` 为止，再接上追加的参数，拉起的是 `/P /UPDATE /R /CHANNELSWITCH`：引导程序据此判为启动器替用户发起的换通道安装，无人值守装完照 `/R` 重开落樱；不带 `/ARGS`，启动器参数不带回（见「装配与状态」的启动器更新一条）。自动更新路上的 `Update` 都出自 `check_checker`，带不出这个开关。全仓库的比较器只有这两处，`installer_args` 与 `restart_after_install` 只出现在 `switch_checker` 里，`commands/updater.rs` 与 `commands/update_switch.rs` 的单测按源码钉住。

插件按 P 的公钥验过签（签名里的版本等于 h）之后、收包之前核包（`commands/update_package.rs` 的 `judge_switch_package`、`vet_switch_download`），先后不能换：

1. 头读不出，或头里的版本不是 h：报 `update_signature_invalid`，说法与普通更新相同，不记被拒。
2. 载荷头的 `caps` 没有第 0 位 `CAP_CHANNEL_SWITCH`（`PFSETUP1` 的旧包没有能力位，也算这一种）：这个包的引导程序不认得 `/CHANNELSWITCH`，不能把换通道的安装交给它。丢掉字节，报 `update_switch_target_unsupported`。只看能力位，不设任何版本号常量。
3. 包认得的数据格式号比本版的小：丢掉字节，报 `update_data_too_new`。

后两种的 `detail` 都是 `{ version, channel }`，并把 (h, P) 记进本次会话被拒的版本：`refused` 里 `intent` 为 `switch`，原因 `target_unsupported` 或 `data_too_new`（普通更新被拒的 `intent` 为 `update`）。之后同一会话里判定直接给出，不再白下一次包；改偏好时这两种记录留着，与普通更新的 `data_too_new` 相同。

槽位按用意（`commands/update_slot.rs`）。下好的包记着用意，`updater_info` 的 `downloaded_intent` 报 `update` 或 `switch`。收切换包之前，以及下载中每次换源之前，确认号没变（否则 `update_superseded`）、槽位里也没冒出自动更新候选（否则 `update_not_available`）；收下时替换掉更早的切换包，退出时安装置否。之后的检查按用意定去留：

- 挑出了自动更新候选：切换包丢掉，已有比当前新的版本，再装旧版本没有意义；普通更新包照旧只在与候选同一版时保留。
- 已是最新：普通更新包照旧丢掉；切换包保留，除非这次 P 已发布、版本严格高于包的版本，那时目标变了，要重新切换。
- 还没有发布、整次检查失败：都不动。改偏好：照旧丢掉任何下好的包。

安装关卡（`installable`）对切换包另有一条：只在立即安装（`install_update`）时放行，并且要严格旧于当前版本、槽位里没有自动更新候选，否则报 `update_not_ready`。`set_install_on_exit(true)` 遇切换包报 `update_not_ready`（「切换通道的安装包只能立即安装」）；`install_on_exit` 遇切换包不装，记 error 日志：换到更旧的版本要用户当场确认，不能在关掉落樱时悄悄装上。`download_update` 只下槽位里的候选，候选恒为普通更新，碰不到切换包。

出厂底线是构建时由流水线写进包里的编译期变量 `PETALFALL_RELEASE_FLOORS`：一行 JSON，键恰好是比本包通道慢的那几个通道（dev 包为 `beta`、`stable`，beta 包为 `stable`，stable 包没有更慢的通道，恒为 `{}`），值是该通道构建时验过签的最高版本，还没有发布为 null，形如 `{"beta":"1.0.0-beta.5","stable":null}`。值出自 `release-heads.mjs read` 的结果，只采信验过签的清单与 Release 附件，由 `release-heads.mjs floors` 写成这一行（见下文的发布链路）。

- 外壳非测试代码里只有 `update_switch.rs` 的一处 `option_env!` 读它，第一次用到时解析一次（`release_floors`）：键集合必须恰好是比本包慢的通道，每个值是 null 或按通道规则属于这个键的版本号，不符合就当读不出，记 error 日志。
- 读不出或没有时，立即切换一律判 `below_floor`。设了 `PETALFALL_OFFICIAL_BUILD` 的官方构建缺这个变量编译不过（写法同 `petalfall-core` 的 `auth.rs` 对 client_id 的编译期断言），所以没有底线的只有本机与 fork 构建；界面对它们同样说「更新源尚未同步」，不另设状态。
- 只用在 `below_floor` 那一格：h 不能低于底线[P]，null 表示这一份不设下限。见过的最高版本是主力，等待期间每次检查都把它推到当时验过的最新版；出厂底线只补「装上这个包之后、第一次检查之前」那一段，那时见过的版本可能还是空的，回放更早的合法清单就能把用户引到比构建时已发布的更旧的版本。底线不并进见过的版本：它来自构建时读到的东西，万一被投毒，并进去就一直留在这台电脑上。
- 已知窗口：测试版 Release 已转正、香港 beta 清单还没推上去时构建的 dev 包，底线高于清单，立即切换判 `below_floor`，直到香港清单推上去，只让功能暂时不可用。装上之后、第一次检查之前，回放底线与真实最新之间的合法旧清单仍会被接受，要等清单签名才挡得住。

前端：更新卡（「设置 · 关于」）在等待中、`switch` 不为 null 且不是 `caught_up`、当前阶段也不是普通更新时，在通道块之后多一行「立即切换到{通道}」，说明与按钮按判定给出，`data_too_new` 时按钮改为「更改为{本包的通道}」。点「切换到{通道}…」调 `prepare_channel_switch`，`ready` 时进入带 `switch` 的可切换阶段、打开更新面板的切换版。状态机（`state/updater/`）里带 `switch` 的可切换阶段不能检查（`CHECKABLE` 不含它），自动检查的新版本通知不为切换目标弹；提示点在切换目标可切换、下载中与下载失败时不亮，切换包下好之后（`ready`、`installing`）才亮，那时设置导航「关于」的说明行与侧栏「设置」的读屏名写「等待切换到{通道}」，不说有新版本；关面板即放弃，回到点之前的阶段；已下载的切换包只有「重启并切换」与「取消切换」（调 `cancel_channel_switch`），没有退出时安装。

**通道偏好与交接记录。** 偏好存在 `config.json` 的顶层键 `update_channel`，取值 `dev`、`beta`、`stable`，键不存在表示按安装包自带的通道。它与 `seen_update_versions` 都按原样的 JSON 值收下（`PetalfallConfig` 里是 `Option<serde_json::Value>`，缺省时不写出），不登记进 `ENUM_FIELDS`：整份配置按类型严格解析，声明成有类型的字段的话，值写成数字、对象这类对不上的类型，整份 `config.json` 就会被改名重置，游戏目录登记和首次启动状态跟着丢。所以值认不出只影响这一项：本次按安装包的通道走，记 warn 日志，原值留在配置里随整份写回。读写都经 core 的 `update_prefs` 模块，不走 `update_config`。偏好只在三种时候写：

- 用户在「设置 · 关于」的更新卡上选，经命令 `set_update_channel`；
- 检查挑中别的通道的候选、偏好又是缺省时（见上文的跟随）；
- 消费安装引导程序留下的交接记录。

不在启动时顺手写：首次运行时还没有 `config.json`，启动就写会提前把它建出来，而引导程序判断卸载留下的目录算不算数据，看的正是它在不在。卸载时勾了「删除应用程序数据」，偏好随 `config.json` 一起删。

交接记录让偏好跟上手动换通道的安装：用户在安装引导程序的「切换到{通道}」页上亲手确认时，引导程序写 `%LOCALAPPDATA%\Petalfall-Setup\channel-handoff.json`，内容形如 `{"channel": "beta", "version": "1.0.0-beta.5", "written_at": 1794000000}`（`written_at` 是 Unix 秒，只进日志）；结构与文件名在 `petalfall-release` 的 `handoff`，读写两端用同一份。启动器在 setup 里、门面就位之后同步消费一次（`channel_handoff.rs`），只在支持自更新的构建里做，开发构建不碰这台机器上正式安装留下的记录：

| 记录 | 动作 |
| --- | --- |
| 不存在 | 什么都不做 |
| 读不懂：不是约定形状的 JSON，`channel` 不是三个通道名之一，或 `version` 不是合法版本号 | 删掉，记 warn 日志 |
| `version` 与本程序的版本不同 | 删掉，记 info 日志：装失败，或之后又装了别的版本，记录自然作废 |
| `version` 与本程序的版本相同 | 偏好写成 `channel`（覆盖任何已有的值），写成之后删掉记录；写不进去时留着记录、记 error 日志，下次启动再试 |
| 读不出来（被占用、没有权限） | 留着，下次启动再看 |

删不掉只记 warn 日志，下次启动再处理。哪一步出错都不拦启动：最坏是偏好没跟上，用户还能在设置里自己选。

检查清单（`commands/updater.rs` 的 `fetch_conclusion`，`check_update`、下载前的重查与立即切换的检查共用）：

- 要问的几个通道同时问，通道内按上表的先后逐个问端点。每个端点各建一个只问它的检查器（`check_checker`）；外壳代码里只有它与立即切换的 `switch_checker` 底下共用的 `channel_builder` 调插件的 `updater_builder()`，设上所问通道的公钥，沿用插件客户端的配置与单端点的时限，比较器也只设在这两个检查器上（`commands/updater.rs` 的单测按源码钉住）。比较器按 semver 优先级比（`compare_versions`，与挑候选时判「比当前新」是同一个比较），清单版本严格新于当前版本才为真，只差构建元数据的两个版本算同一版；返回之前把插件交来的清单记下：插件只为比较器返回真的版本造出更新，自动更新这条路上仍然只认比当前新的版本；比当前旧的清单头也拿得到，用于核验、见过的最高版本与等待中的显示。`requireSignedVersion` 照旧由插件状态带上。不把几个端点一次性交给插件：插件 2.12.0 遇到 2xx 而正文读不出（不是 JSON、读到一半断开、撞上总时限）时直接返回错误，清单里没有本平台的条目时也不再问下一个端点；非 2xx 只打一行不带地址与状态码的日志、不记成错误，最后只报最近记下的那一个错误。那样香港机的清单一坏，GitHub 上字节相同的那份就问不到，香港机回的状态码也进不了 `detail`。
- 某个端点给出了验过、且不低于本机记录的清单头就以它为准，这个通道后面的端点不再问，前面没给出清单的端点也不再追问状态码。插件回「没有更新」时分两种：比较器记下了清单（清单版本不比当前新），照常核验；没记下，是端点回了 204：插件不读正文、也不调比较器，记成这个端点失败（`status` 为 204），问下一个。
- 其余结果都记下、接着问下一个：检查器建不起来、连不上、超时（每个端点的总时限是 `CHECK_TIMEOUT`，10 秒）、非 2xx、2xx 而正文读不出、清单不成形、没有本平台的条目、清单头核验不过、旧于本机记录。
- 一个通道的端点都没给出可用的清单头时，回了非 2xx 的端点各再 GET 一次读状态码：插件把非 2xx 报成不带状态码的 `ReleaseNotFound`，503、403 这类服务器故障也是这个样子。这次 GET 用 `petalfall_base` 的 HTTP 客户端，不经插件，只读状态码。全部端点都答 404 才算这个通道还没有发布，不算失败（见「装配与状态」的启动器更新一条）；否则这个通道算 `failed`，是偏好通道时报 `update_check_failed`。
- `update_check_failed` 说的是偏好通道，`detail` 总有 `channel`（偏好通道）、`endpoints`（问的先后）与 `attempts`。`attempts[i]` 是 `{ endpoint, status?, network?, message, causes? }`：`status` 只出现在回了 204 的端点（直接记 204）与回了非 2xx、再 GET 问出了状态码的端点上，答 404 时 `message` 是「更新服务器上未找到此清单」，其余状态（含 204）是「更新服务器返回了异常状态」；`network` 是败在网络层的种类；`causes` 是原因链，为空时不写。
- 偏好通道只有一个端点（beta、stable）时，除了多出 `channel` 与 `attempts`，形状与逐端点检查之前一致：`message` 是那个端点的原文，状态码在 `detail.status`，原因链在 `detail.causes`。有多个端点（dev）时 `message` 逐行写成「端点：原文」，问出状态码的那行末尾带「（状态码）」，顶层不放 `status` 与 `causes`：前端 `describeError` 会把 `detail.status` 补在整段 `message` 的末尾，多个端点时分不清是哪个的。
- `detail.network` 只在所有端点都败在网络层时才给：全是超时为 `timeout`，否则为 `connect`；再 GET 一次时连不上也算败在网络层。有一个端点回了状态码，或败在正文与格式上，就不给。
- 检查器是每个端点各建一个，建不起来（本机的问题）只记成那一个端点失败，进 `attempts`，接着问下一个端点；所有端点都没给出可用的清单头时照上面的规则报错。

清单是插件 2.12.0 的标准格式，平台条目里多两个扩展字段；插件和旧客户端都忽略多余的键（插件的清单结构没有 `deny_unknown_fields`）。以 dev 通道为例（`<VERSION>` 是版本号，`<RUN_ID>` 与 `<RUN_ATTEMPT>` 是 CI 这次运行的运行号 `GITHUB_RUN_ID` 与重跑序号 `GITHUB_RUN_ATTEMPT`）：

```json
{
  "version": "1.0.0-dev.N",
  "notes": "...",
  "pub_date": "...",
  "platforms": {
    "windows-x86_64": {
      "signature": "<tauri .sig 的 base64>",
      "url": "https://github.com/ShinoyukiMiyako/Petalfall/releases/download/dev-build/Petalfall-Installer-<VERSION>-x64.exe",
      "x-size": 22846361,
      "x-sources": [
        { "name": "cn", "url": "https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/dev/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/Petalfall-Installer-<VERSION>-x64.exe" },
        { "name": "hk", "url": "https://petalfall-dl.oss-cn-hongkong.aliyuncs.com/dev/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/Petalfall-Installer-<VERSION>-x64.exe" },
        { "name": "global", "url": "https://dl.petalfall.org/dev/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/Petalfall-Installer-<VERSION>-x64.exe" },
        { "name": "github", "url": "https://github.com/ShinoyukiMiyako/Petalfall/releases/download/dev-build/Petalfall-Installer-<VERSION>-x64.exe" }
      ]
    }
  }
}
```

- `url` 是 dev.35 及更早的客户端唯一的源，等于 `github` 那一条：三个桶里 `dev/` 下的对象 30 天后被生命周期规则删除，dev 停更超过 30 天时，指向桶的 `url` 会让旧客户端一直 404；`github` 的附件跟着当前的滚动预发布走，预发布不重建就一直在，不会过期。新客户端按 `x-sources` 换源，`url` 取哪个源不影响它们。`x-sources` 是完整的候选表，含 `url` 本身；桶源只列这次传上并读回过的（dev 上 `cn` 没传上时就没有它），客户端只在清单列出的源之间换。
- beta 清单的形状相同，只差两处：对象键的前缀是 `beta/`；`github` 源（`url` 同样等于它）是这一版自己的预发布 `v<版本>` 上的附件。这个预发布每版一个、永久保留，附件地址一直有效。stable 清单与 beta 的规矩相同，对象键的前缀是 `stable/`，`github` 源在这一版的 Release `v<版本>` 上，它不是预发布。
- `x-size` 是更新包的字节数，下载时作上限。它之上另有一道与清单无关的硬上限 `MAX_PACKAGE_SIZE`，256 MiB（268435456 字节）：`x-size` 缺失或比它大时一律按它算。插件把整个包读进内存，清单又不签名，不能让改得了清单的人决定每次点下载读进多少；现在的包约 22 MB。CI 的 `validate` 与香港机的 `put-manifest` 用同一个取值，包真涨到这个量级时三处一起调大。
- 清单本身不签名，扩展字段谁都能改，所以只信它给的下载地址与大小上限：签名与签名版本仍由插件按标准字段 `signature`、`version` 校验，绝不从扩展字段取。真去下载的每个地址都过同一道校验（`check_source_url`）：`x-sources` 的每一条如此，退回时用的插件选中地址也如此，要求 https、主机在白名单里、不带端口与用户信息；主机是 `github.com` 的，路径还必须以本仓库 Releases 附件的前缀 `/ShinoyukiMiyako/Petalfall/releases/download/` 开头。
- 这个前缀按主机认、不按源名认，与 `dev_endpoint()` 从同一个 `petalfall_base::brand::REPO_URL` 推出；比的是 `Url` 解析之后的路径，`..` 与 `%2e%2e` 在解析时已经消掉，绕不到别的仓库。三个桶都是自己的，`github.com` 上却谁都能建仓库传附件：只比主机的话，改得了清单就能让客户端把任意仓库里的大文件整份读进内存。
- 其余三台主机只比主机、不比路径。白名单主机回的跳转照跟（`github` 的附件地址会跳到 githubusercontent 的主机），但只跟到 https（见下文「下载与换源」的插件客户端），所以这道校验只限住清单能把客户端直接引到哪些主机；包的完整性靠插件验签，字节对不上签名照样被拒。

源名只有四个，分国内与海外两组。主机白名单编译进客户端（`commands/update_sources.rs` 的 `ALLOWED_SOURCE_HOSTS`，源名与地区在 `SOURCE_REGIONS`，两张表一一对应），香港机上的推送脚本按同一张表校验，一律要求 https：

| 源名 | 组 | 主机 | 存放 |
| --- | --- | --- | --- |
| `cn` | 国内 | `petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com` | 阿里云 OSS 杭州的桶 `petalfall-dl-cn` |
| `hk` | 国内 | `petalfall-dl.oss-cn-hongkong.aliyuncs.com` | 阿里云 OSS 香港的桶 `petalfall-dl` |
| `global` | 海外 | `dl.petalfall.org` | Cloudflare R2 的桶 `petalfall-dl` |
| `github` | 海外 | `github.com` | dev：滚动预发布 `dev-build` 的附件，随预发布每次重建而换掉；beta、stable：每版一个的 Release `v<版本>` 的附件（beta 的是预发布），永久保留 |

三个桶里的对象路径带通道、版本与运行标识（`dev/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/`、`beta/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/`、`stable/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/`）。三个前缀下的对象都不能覆盖（见下），一个键只能写一次：运行次数让同一次运行的重跑换一个目录；运行号是为 beta 与 stable 带的，beta 序号取已发布 tag 里最大的加 1，传完包、建 tag 之前失败的运行不占号，下一次运行会算出同一个版本号，运行次数又从 1 起，只带运行次数的话键与上次留在 `beta/` 下的对象相同，`put-object` 写不进去、读回的字节也对不上，这次运行白白用掉一次签名审批；stable 的版本号直接取自提交里的 `tauri.conf.json`，失败后再发一次更是同一个。dev 的版本号带运行序号，用不着运行号，三个通道仍用同一套键规则。`dev/` 前缀下的对象 30 天后由桶的生命周期规则自动删除。`beta/` 前缀不设生命周期规则，对象长期保留：测试版可能几周不更新，对象过期的话，三个桶源就一直 404。`stable/` 前缀与 `beta/` 相同，下面几条里说 `beta/` 的都一样适用于它，各桶上给它的规则要在首个正式版之前配好。对象能不能被改写，各桶对各前缀的保护不一样：

- 两个 OSS 桶：`dev/`、`beta/` 前缀各有一条对所有人生效的禁止覆盖写规则。两个通道各有一个 CI 的 RAM 子用户，都只有 `oss:PutObject`，资源各限两个桶里本通道的前缀（`dev/*` 或 `beta/*`），删不了对象，也写不进别的前缀。
- R2 桶：没有禁止覆盖写，靠保留锁。`dev/` 锁 25 天，锁期内的对象不能覆盖、不能删除；生命周期第 30 天才删，所以第 25 到 30 天之间，`dev/` 下的对象可以被覆盖或删除。`beta/` 的锁没有期限，放进去的对象不能覆盖，也删不掉（要先撤掉锁规则）。两个通道各有一把 CI 的 R2 凭据，都只限这一个桶，但不限前缀，能写整个桶，也能删锁外的对象。
- 所以哪个通道的 R2 凭据泄露，客户端的验签都挡得住被换掉的包，挡不住另外三件事：`dev/`、`beta/` 以外的键既不受锁、也不受生命周期管，写进去的任意文件经 `dl.petalfall.org` 长期公开，而这个主机就在客户端的白名单里；`beta/` 下没用过的键照样写得进去，写进去就被锁住，同样长期公开；dev 停更超过 25 天时，当前版本的对象可以被换成等长的垃圾，海外在前的用户每次都先白下一遍、验签失败才换源。

读扩展字段（`commands/update_sources.rs` 的 `package_plan`）：

- 平台条目在 `Update.raw_json` 的 `platforms` 里找 `url` 与 `signature` 都等于插件选中值的那一条，不按 `Update.target`：它只是操作系统名（`windows`），插件实际依次找 `windows-x86_64-nsis` 与 `windows-x86_64`，只有地址与签名能确定扩展字段与插件要校验的是同一个包。找不到时打 warn，只用插件选中的地址，大小上限取硬上限 `MAX_PACKAGE_SIZE`。
- `x-sources` 逐条校验、保持清单里的先后，不合法的那条跳过并打 warn：没有源名或源名不在四个之列、没有地址或不是合法 URL、不是 https、主机不在白名单、带端口或用户信息、`github.com` 上的地址不是本仓库 Releases 的附件、与前面的源重名或地址相同（同一个源不重试，列两遍只会把同一次失败再等一遍）。只看前 6 条（`MAX_SOURCES`），多出的打 warn 不用。
- `x-sources` 整段缺失（扩展字段上线前发的清单，只记 info）、不是数组或一条都不剩时，退回只有一个源：`{ name: "default", url: 插件选中的 url }`。
- 退回插件选中的 `url` 时（上面两种情形都是）也过同一道校验（https、主机白名单、不带端口与用户信息、`github.com` 的仓库前缀）：它同样出自不签名的清单，插件自己只校验清单端点、不校验下载地址。不过就一个源都不试、立即停，报 `update_download_failed`，`detail.sources` 是一条 `source` 为 `default`、`failure` 为 `other` 的记录，`message` 与 `own_reason` 写明是哪个地址、为什么被拒。
- `x-size` 缺失、不是非负整数或超过 `MAX_PACKAGE_SIZE` 时打 warn，按 `MAX_PACKAGE_SIZE` 截断。下载时的大小上限因此总有值，不会不设限。

选源顺序（`petalfall-core` 的 `launcher_update.rs`：`Petalfall::package_sources` 按需探测，排序是纯函数 `order_package_sources`）复用「文件下载源」设置（`DownloadSourcePolicy`），不另设开关：

- 两张规范顺序：国内在前 `cn, hk, global, github`；海外在前 `global, github, hk, cn`，国内组倒过来接在后面，香港离海外网络比杭州近。候选表里缺的源略过，余下的照表里的先后。清单里 `x-sources` 的先后不影响选源顺序，客户端只按源名排成规范顺序。
- `MirrorFirst` 用国内在前，`OfficialFirst` 用海外在前，都不探测。
- `Auto` 对全部候选并发发 `Range: bytes=0-0` 探针（`probe_latency`，每个限时 `UPDATE_PROBE_TIMEOUT`，1.5 秒），2xx 记下时延，连不上、非 2xx 与超时算测不出。比国内组与海外组各自最快的那个：海外更快、或只有海外测得出时用海外在前；一样快、只有国内测得出或全都测不出时用国内在前（国内网络连不上海外源的情况远比反过来常见）。测不出的源在选定的顺序里稳定地沉到末尾。时延只用来判国内还是海外，组内不按快慢重排：一个字节的探测只看得出首包时延，看不出吞吐。只有一个候选时不探测。

下载与换源（`commands/updater.rs` 的 `download_update` 与 `download_with_progress`）：

- 插件的 `Update` 可以克隆，`download_url` 是公开字段：对每个候选克隆一份、只改 `download_url`（`with_download_url`），再调插件的 `download()`，验签与签名版本的核对仍由插件做。
- 插件检查清单与下载更新包共用一份客户端配置（`plugin_client`，经插件的 `configure_client`）：连接与读取超时，外加 reqwest 的 `https_only`。插件沿用 reqwest 默认的跳转策略（最多跟 10 跳），不打开这一项时，清单端点或白名单下载源回一个指向 http 的跳转，后面的请求就成了明文：链路上的人看得到在下哪个版本，能替换包的字节，清单端点被跳过去时还能直接改写清单。打开后请求地址与跟的每一跳都必须是 https，跳到 http 时报 reqwest 的跳转错误：下载时按下表记 `http`、换下一个源，检查时算这个端点没给出清单。
- 重查清单（`fetch_conclusion`）与解析、排序候选源（`download_plan`，自动档要探测）在 `TaskHandle::run` 之外，各包一层 `unless_cancelled`：令牌已经置位就不开始，跑到一半置位就丢下它、报 `cancelled`。不包的话，dev 通道两个清单端点各等满 10 秒、再各问一次状态码，加上自动档的探测，用户点了取消，界面要停在下载中好几十秒。
- 每个源开始前先看令牌，已取消就报 `cancelled`，不再推换源事件；没取消就推一条 core-event `kind: "source"`（第一个源也有，见「事件」），各用一份新的 `DownloadMeter` 与 `StallWatch`：换源后从头下，进度与卡死检测的窗口都从头算，沿用上一个源的会把新源还没开始的那几秒算成没有进展。
- 逐块回调里累计字节，一超过大小上限（`x-size`，压在 `MAX_PACKAGE_SIZE` 以内）就丢掉这个源的下载、连接随之关闭，记 `too_large`：插件把整个包读进内存、读到连接结束为止，一个不停吐数据的源能把内存吃满。上限就是硬上限本身时，原文写「超过更新包大小的硬上限」，不说成清单声明的：清单可能根本没给大小。
- 限速：插件自己读响应体，接不进下载引擎，所以拿门面的下载闸（见「下载源与下载引擎」的下载闸与限速）发一张票，逐块回调里记账，下载的 future 包一层 `GateTicket::pace`，每次推进之前先过闸。插件手头有数据时一次推进会连读几块，比经引擎读的下载更容易先多读一点，长期平均不超过限额。最近一个卡死窗口里闸前有读取在等过时，`StallWatch` 不判卡死。插件的读取超时在闸前等着时也在走，等满 30 秒会按超时换源。限得低时全部下载同时占着的连接已按限额封顶（分片与下载队列里同时跑着的任务合计，见下载闸与限速），排在前面的读取最多是这几条连接各一块，按每条连接至少 32 KiB/s 算十几秒内轮得到，通常等不满。
- 同一个源不重试。换下一个源之前先问一次会话里记着的检查结果（`ensure_current`）：下载期间又检查了一次、换了版本或已无更新时立即停，报 `update_not_available`，不必再从下一个源白下一遍。

一个源失败之后（`judge`）：

| 失败 | 记作 | 接下来 |
| --- | --- | --- |
| 卡死（`StallWatch`，见 `commands/update_stall.rs`） | `timeout` | 换下一个源 |
| 累计字节超过大小上限 | `too_large` | 换下一个源 |
| 插件的 `Reqwest` 错误，在网络层（连不上、超时） | `connect` 或 `timeout` | 换下一个源 |
| 插件的 `Reqwest` 错误，不在网络层、也不是构建错误（如回了响应头之后正文传到一半断掉，或跳转到 http 被 `https_only` 拒绝） | `http` | 换下一个源 |
| 插件的 `Reqwest` 错误，`is_builder` 为真且带地址：这个源的地址或它回的跳转建不成请求（跳到 http、https 以外的协议，地址超出 `http::Uri` 的长度上限） | `other` | 换下一个源：换一个源就可能好，判立即停的话重试时排序不变，次次卡在这个源上 |
| `Network`（非 2xx） | `http` | 换下一个源 |
| `Minisign` 里的 `InvalidSignature`（字节对不上签名） | `signature` | 换下一个源：签名对得上别的源下来的包，单单这个源的文件被换过或已损坏。盖住可信注释的全局签名不过也是这个错误，分不出来，多试几个源最后照样全是 `signature` |
| 插件将来新增的变体，以及下载时本不会出现的既有变体 | 认得出网络层的记 `connect` 或 `timeout`，其余 `other` | 换下一个源：说不清是不是这个源的问题，换源总比直接放弃强 |
| `Minisign` 的其余错误（密钥号不符、算法不认、编码坏等） | `signature` | 立即停：与源无关，出在清单的签名或客户端的公钥，换源只会对着同一个签名再失败一次 |
| `Base64`（签名串本身不是合法的 base64）、`SignatureUtf8`、`SignedVersionMismatch`、`MissingSignedVersion` | `signature` | 立即停：问题出在清单，换哪个源都是同一个签名 |
| `Reqwest` 里 `is_builder` 为真且不带地址（客户端本身建不起来：TLS 后端、代理配置）、`Http`、`InvalidHeaderValue`、`InvalidHeaderName` | `other` | 立即停：本机这边建不起请求，换源也一样 |
| 用户取消 | 不记 | 立即停，报 `cancelled` |

每次失败都打一条 warn。判换下一个源的写上源名与地址（「更新包下载源失败」）；判立即停的不写源名与地址，写成「更新包下载失败，与下载源无关，不再换源」：立即停的失败换哪个源都一样（签名本身、内置公钥、本机建不起请求），点名源只会把排查引向它。`InvalidSignature` 另打一条写上源名与地址的 warn，便于事后去查那个源上的文件。

源都试完、或判定立即停时，按全部已试的源汇总成一个错误（`sources_failed`）：

- 已试的源全是 `signature`，或最后一个源是判定立即停的 `signature`（签名本身出了与源无关的问题，前面的源败在哪都不改变「包被拒」的结论），报 `update_signature_invalid`；否则报 `update_download_failed`。
- `detail.sources` 总是带上，按尝试顺序列出每个已试源的 `{ source, failure, message, own_reason, causes }`，`failure` 取 `connect`、`timeout`、`http`、`signature`、`too_large`、`other`，`own_reason` 只在由落樱自己判定的失败上带（长时间无进展 `stalled`、超过硬上限 `over_hard_limit`、超过清单声明的大小 `over_declared_size`、地址没过校验 `url_rejected`，各带参数），界面按它写当前语言的句子，插件报的失败照写 `message` 原文；`causes` 是插件错误的原因链，为空时不写这个键；前端经 `state/errors.ts` 的 `sourceFailuresOf` 读取。
- 已试的源全败在网络层（`connect` 或 `timeout`）时给 `detail.network`：全是 `timeout` 报 `timeout`，否则报 `connect`；有一个源败在别处就不给。
- 只试了一个源时 `message` 就是那个源的原文，原因链另放一份在 `detail.causes`（为空不写），与多源下载上线前相同；试了多个时 `message` 逐行写成「cn：原文」，不写 `detail.causes`，原因链各自留在 `detail.sources[i].causes`，混在一起就分不清是哪个源的底层原因。

三条流水线都在编译之前读出各通道真正发布过的最高版本，据此做版本先后检查与数据格式号的检查，构建之后再从产物读回载荷头与内嵌的公钥核对。共用的脚本是 `.github/scripts/release-heads.mjs`，只用 node 自带模块、全局 `fetch` 与 `git`，取网络与跑 git 的函数可以注入，测试不联网；给 shell 读的输出一行一条、字段用 tab 分隔，检查不过时打 `::error::` 并以非零退出。子命令：

- `read`：读出各通道已发布的最高版本，写成 heads 文件，形如 `{"dev": {"version": "1.0.0-dev.57", "source": "hk"}, "beta": {"version": "1.0.0-beta.3", "source": "release:v1.0.0-beta.3"}, "stable": null}`，`source` 取 `hk`、`dev-build` 或 `release:<tag>`。只采信用该通道公钥验得过签名的清单或 Release 附件，tag 名只用来定位。一份清单算验过：取 `platforms.windows-x86_64.signature`，签名的密钥号等于该通道公钥的，全局签名验得过，可信注释里恰好一个 `version` 与一个 `file`；`version` 是该通道的形状、等于清单正文的 `version`，来自 `v*` Release 时还等于 tag 去掉开头的 `v`；`file` 等于 `Petalfall-Installer-<version>-x64.exe`。先读香港清单（dev 再加 `dev-build` 上那一份），得到香港这一处验过的版本；beta、stable 再用匿名的 `git ls-remote` 列出本通道形状（主版本至少为 1）、高于它的 `v*` tag，从高到低取那个 Release 上的 `latest.json`，取到第一个验过的就停，正常情况下一个 Release 都不用取。伪造的 tag、乱写的清单都抬不高也压不低结果，最多让构建失败。香港清单 404、Release 上没有 `latest.json` 算这一处没有；Release 上的附件验不过、或正文超过 64 KiB，记 warning 跳过，接着取下一个。其余取不到的情形都让构建失败：香港清单回了 200 却验不过或超过 64 KiB（与 `put-manifest` 收清单的上限相同），回了 404 以外的非 2xx，重试 3 次仍连不上；Release 下载回了 404 以外的非 2xx 或连不上；某个通道有来源回了清单，却一处都验不过。跳过会让结果偏低，低出来的结果会放行本该挡住的版本。
- `gate`：版本先后检查。预览版的包：基础号形如 X.Y.0、主版本至少为 1；高于已发布的测试版与正式版；核心号等于三个通道已发布的最高核心号，或者是它的后继 X.(Y+1).0、(X+1).0.0。基础号一次只能抬一格：把 1.1.0 手误写成 1.10.0 的版本一发出，所有更快通道的用户都会接收，只能往前修；补丁段留给正式版补丁。测试版的包：低于已发布的预览版（预览版还没有验得过的发布时不比，打 notice）；核心号高于已发布的正式版；基础号形如 X.Y.0、主版本至少为 1。正式版的包：形如 X.Y.Z、主版本至少为 1；低于已发布的预览版（还没有验得过的预览版时不比，打 notice），所以 dev 要先抬到下一个基础号、发出预览版，X.Y.0 才发得出去，否则偏好预览版的用户会停在比正式版旧的包上；高于已发布的正式版。不与测试版比：下一个基础号的测试版已经发出之后，旧基础号的补丁 X.Y.Z 照样要发得出去。
- `data-format`：数据格式号不倒退。`crates/petalfall-release/src/data_format.rs` 里的 `DATA_FORMAT` 不能小于本通道上一次发布的那个提交里的值：dev 取 `dev-build` tag 所指的提交，beta 取 `v<已发布的最高测试版>`、stable 取 `v<已发布的最高正式版>` 所指的提交；tag 不存在、或那个提交里还没有这个文件时跳过，打 notice。测试版与正式版另查一条：dev 第一父链上第一次把号改成现在这个值的提交，必须是 HEAD 的祖先，dev 上找不到这个提交同样失败。加号的提交只能随晋级合并进入测试版与正式版：单独摘进 beta 或补丁分支的是摘出来的新提交，dev 上那个提交不在 HEAD 的历史里。晋级也因此只能用 merge commit，压成一笔或变基都会换掉原来的提交。
- `payload`：核对 `inspect-setup` 从引导程序读回的载荷头：magic 是 `PFSETUP2`，版本等于本包，`data_format` 等于源码里的 `DATA_FORMAT`，`caps` 第 0 位为 1。源码里的常量按行匹配 `pub const DATA_FORMAT: u32 = <正整数>;` 这种写法，必须恰好命中一行：改了写法 CI 会挂，不会悄悄跳过。
- `floors <dev|beta|stable> <heads 文件>`：按 `read` 写出的 heads 文件算出本包的出厂底线（见上文的立即切换），在标准输出打一行不带空白的 JSON，键按固定先后：dev 包为 `{"beta":…,"stable":…}`，beta 包为 `{"stable":…}`，值是 heads 里该通道的版本，没有为 null；stable 包恒为 `{}`。只取 heads，不另读网络，所以底线同样只采信验过签的版本。heads 文件不成形时失败，用法错误与其它子命令一样退出 2。

这些都是防手误的闸，不是安全边界。真正挡住读不了本机数据的包的，是启动器下载验签之后读包头，与安装引导程序的数据格式关。

dev 的发布链路在 `.github/workflows/dev-build.yml` 里：先在 GitHub 托管机（`ubuntu-24.04`）上跑 `release-heads` 作业，算出 dev 版本号（基础号加 `-dev.<运行序号>`），依次跑 `read`、`gate dev`、`data-format dev`，再由 `floors dev` 算出本包的出厂底线，作为作业输出 `floors` 交出（命令替换与写输出分两行，算不出时这一步失败）。它只读、不挂环境、不引用任何机密与仓库令牌，时限 10 分钟：检查不过时不用先白编十几分钟，也不放在内网自托管机上，那台机器不该多一条外网依赖。dev 每次推送都发布，没有只打 notice 的演练。`build` 要等它通过，把它交出的版本号与出厂底线原样写进安装包，发出去的就是查过的那一个：底线放在 `build` 的作业级环境变量 `PETALFALL_RELEASE_FLOORS` 里，与 client_id 同理，每一步编译看到的是同一个值，缓存不会来回失效。自托管机上的 `build` 只构建：打包启动器之后在 `Petalfall.exe` 里核对没有编进 aws-lc 的 CPU 抖动熵源（它初始化失败时直接终止进程，由仓库根的 `.cargo/config.toml` 关掉；在 exe 里找到 `jent_entropy_collector_alloc` 就失败）；构建首装引导程序时 Rust 测试跑 `-p petalfall-setup-payload -p petalfall-release`，之后紧接着无条件「核对载荷头」（`inspect-setup` 读回四项，交给 `release-heads.mjs payload`）与「核对内嵌的更新公钥」（在 `Petalfall.exe` 里逐把找两个 `.pub` 文件去掉首尾空白后的内容，缺一把就失败：构建缓存里旧的编译产物没随 `.pub` 文件重编时，包里缺了哪一把，偏好那个通道的用户就收不到更新。同一步再先判出厂底线不为空、再在 `Petalfall.exe` 里 `grep -F` 这一串：缓存没随环境变量重编时，包里的底线是上一次构建的）。之后是同一类自托管机上的 `upload-cn`，只把两个包传进 `cn`（见下文的国内上传 cn），再拆成 `publish` 与 `publish-hk` 两个作业，都跑在 GitHub 托管机（`ubuntu-24.04`）上。自托管机上的作业只拿得到一样发布凭据：`upload-cn` 那一对只能往 `cn` 本通道前缀写的 OSS 凭据；签名私钥、`hk` 与 `global` 的凭据、香港推送钥都不进那台跨任务常驻的机器。`publish` 取 `build` 传出的引导程序与 NSIS 包，依次：

1. 版本号不倒退：GitHub 与香港机上已发布的清单都要比，新客户端先读香港那份；预发布上还没有 `latest.json`、香港机上还没有清单（404）时各自跳过，读香港清单连不上或回了 200、404 以外的状态时失败（见下文的停发）。这一步排在签名与上传之前：会在这里失败的运行（运行序号被重数，或整体重跑了已发布的运行）不该先往三个桶各传两个包、再跨境读回一遍，传上去的对象还会留在一个新目录里。`upload-cn` 却排在这一步之前（为什么挪不到后面见下文的国内上传 cn）：这样的运行已经往 `cn` 的 `dev/` 下写了一个目录，30 天后随生命周期规则删掉。检查之后要隔着上传与读回才重建预发布，这段时间别的运行改不了预发布：重建只在 `publish` 里做，各运行的 `publish` 在同一个并发组里串行（见下文的并发）。与已发布的版本相同也在这里停下，报错按情形给出走得通的补法：
   - GitHub 上已是这个版本，而这是本运行的第一次尝试：发布它的是另一个同号的运行，运行序号被重数了（工作流改名或重建），dev 包不会更新过去。
   - GitHub 上已是这个版本，不是第一次尝试，香港也已是这个版本：本运行在之前的尝试里已经发布完，这次整体重跑（Re-run all jobs）多余，不用再补。
   - GitHub 上已是这个版本，不是第一次尝试，香港落后或还没有清单：之前那次尝试重建了预发布、没推上香港，接着被整体重跑。`build` 已重编并覆盖了引导程序产物，`publish-hk` 读回 GitHub 一般会对不上；这次尝试里失败的又是 `publish`，再点 Re-run failed jobs 也只会在这里再停一次。这次运行补不了香港：往 dev 推新提交出新版本，或者手工把发布过的那次尝试留下的 `latest.json` 产物（与预发布上的 `latest.json` 字节相同，产物保留 14 天）推到香港。
   - 只有香港上已是这个版本：运行序号被重数，或推送香港之后预发布被手工删改过。
2. 给引导程序签名，再按仓库里的公钥验签。签名用的 Tauri CLI 按锁文件取：`.github/scripts/locked-cli.mjs` 从 `app/pnpm-lock.yaml` 读出锁定版本的 `@tauri-apps/cli` 与 Linux 原生绑定 `cli-linux-x64-gnu` 两条 integrity，只下这两个 tarball，核对 integrity 后直接解开，不执行任何脚本；这一步不拿私钥。之后才在持钥的那一步跑 `signer sign --app-version`。持钥的作业里不跑 `npm exec`、`pnpm install` 这类包管理器：它们按 registry 当下给的元数据取包，还会跑安装脚本，拿到的不一定是锁文件里那一份。beta 的 `sign` 作业用同一个脚本取 CLI。
3. 上传：引导程序与 NSIS 包按同一个对象键 `dev/<VERSION>-<RUN_ID>-<RUN_ATTEMPT>/<文件名>` 传进三个桶（`.github/scripts/upload-to-mirrors.sh`，aws-cli 2 的 `s3api put-object`，带 `Content-MD5`，`Cache-Control` 标一年、immutable）。键里带运行号与运行次数（工作流传 `$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT`）：`dev/` 下的对象不能覆盖（各桶的保护范围见上文），重跑时运行次数加一、换一个目录，不会撞上上次传了一半的对象；运行号对 dev 不是必需的，是与 beta 共用的键规则（见上文）。每传完一个桶就不带凭据、按客户端会用的公网地址匿名读回（经 `check-download.sh`，见下文），大小与 sha256 和本地一致才算传上：公共读没开、自定义域名配错时上传照样成功，只有读回看得出来。`put-object` 报错时（例如服务端已经写成、响应却在跨境路上丢了，aws-cli 自动重试同一个键，撞上不能覆盖的对象）照样读回，一致就算已传上，否则失败：不靠凭据去查，OSS 的凭据只能写，OSS 的 S3 兼容层与 R2 对「已存在」各报什么码也核实不了，比字节不依赖错误码。每个桶每个文件的上传加读回共用 600 秒，其中至少留 120 秒给最后一次读回：一次 `put-object` 外套 `timeout --kill-after=10 <秒>`，最多 90 秒，到时限（退出码 124，补发 KILL 后是 137）按超时处理；每次之后都读回，读回的时限就是剩下的秒数。读回对不上、`put-object` 又没报成功时重传，最多试 4 次，剩下的上传时间不到 30 秒就不再试；`put-object` 报了成功读回却对不上是公共读或域名的配置问题，不重传。之后还会重传的那几次读回失败只打警告，后面传上了作业就不挂错误注解。单次请求的连接与读超时管不住时快时慢的跨境链路，托管机到杭州 OSS 慢起来时一个包能传二十多分钟，aws-cli 的重试又让它一直传下去，直到作业时限把整个 `publish` 掐掉；跨境连接还会整个卡死，同一个包这次卡满时限、掐断重来几秒就传完，所以一次只等 90 秒（平时几秒，见过最慢的一次 46 秒）。排在签名之后，传上去的就是最终发出去的字节。`cn` 已由 `upload-cn` 在这一次尝试里传过时，上传那一步给脚本加 `--readback-only cn`：不往 `cn` 传、不用 `cn` 的凭据，只按公网地址读回 `cn`，600 秒都给这一次读回、不重传，一致才记 `ok`，对不上与上传失败一样按 `cn` 在本通道的规矩处理；其余情形照旧从这里往 `cn` 传（见下文的国内上传 cn）。
4. 上传记录：工作流给上传脚本传一个记录文件 `$RUNNER_TEMP/mirror-record.tsv`，每个桶每个文件记一行「源名、`ok` 或 `failed`、对象键」，`ok` 是读回与本地一致。各通道上传不上也照样发版的桶写在 `dev-distribution.mjs` 的 `OPTIONAL_MIRRORS`：dev 只有 `cn`，beta 与 stable 没有。dev 上 `cn` 传不上（含超过时限）只打警告、写进作业摘要、记为 `failed`，同一次运行里后面的文件不再传它（链路慢起来多半一阵子都慢，不再白等一轮时限），清单不列 `cn`、其余源照发：少一个源只是让大陆用户改走 `hk`，为它停发的话所有客户端都收不到这一版。`hk`、`global` 传不上照样让 `publish` 失败。分发试跑不传记录，三个桶都必须过。只读回的 `cn` 照样每个文件记一行，格式不变，`ok` 同样只表示公网读回与本地一致；同一份记录里它读回失败过之后，后面的文件也不再读回它。
5. 生成清单并从文件读回校验（`.github/scripts/dev-distribution.mjs` 的 `build` 与 `validate`）：键集合一字不差（拼错的键插件只会忽略，不会在任何地方报错）；`x-sources` 只列上传记录里传上了引导程序的桶，再加 `github`：`build` 按记录生成，`validate` 要求清单与记录一致、本通道不许缺的桶一个不少、`github` 必在，多列的桶源没有从公网核对过字节，客户端会先去试一个可能 404 的地址；源不重复，每个源名只认自己那台主机（比白名单更严）；https、规范形式的地址、带版本的路径；`url` 等于 `github`（旧客户端只认它，桶里的对象 30 天后过期，见上文）；`x-size` 等于引导程序的实际字节数，且不超过 256 MiB；`pub_date` 与 `toISOString` 往返后逐字相等，即 `build` 写出的 `YYYY-MM-DDTHH:mm:ss.sssZ` 形状、真实存在的 UTC 时刻（插件按 RFC 3339 严格解析，2 月 30 日、24 点这类会让整份清单作废，`Date.parse` 却把它们滚到下一天）。`github` 源的地址按工作流传入的 `$GITHUB_REPOSITORY` 拼出，`validate` 只要求它等于这样拼出的地址，没有另外钉死仓库前缀，在本仓库里跑时与客户端、`put-manifest` 钉的前缀相同。桶、端点、公网主机、对象键与清单里的地址都出自这个脚本的同一张表，传进哪个桶、从哪里读回、清单写哪个地址不会各算各的。
6. 从写好的清单里取出 `version` 与 `signature` 按公钥再验一次：客户端从哪个源下载，验的都是这一对。
7. 把写好的清单作为产物 `latest.json` 上传，交给 `publish-hk`。排在重建预发布之前：这一步失败时预发布还没动。
8. 重建滚动预发布 `dev-build`，附件是引导程序、NSIS 包和同一份 `latest.json`。这是 `publish` 的最后一步，之后不再有会失败的步骤。

源名与主机的表有三份：客户端的 `ALLOWED_SOURCE_HOSTS`（连同 `SOURCE_REGIONS` 的地区划分）、`dev-distribution.mjs`、香港机上的 `put-manifest`，改一处要三处一起改。前两份由客户端用例 `the_source_table_matches_the_ci_script` 逐一比对源名、主机与地区；`put-manifest` 不在这个仓库里，只能人工核对，它与 CI 对不上时要到 `publish-hk` 推送时才被拒，那时预发布已经重建。

读回（`check-download.sh`，`upload-to-mirrors.sh` 每传完一个桶读回、`publish-hk` 读回 GitHub 与试跑都用它）自己重试，不用 curl 的 `--retry`：curl 只把超时和 408、429、500、502、503、504、522、524 当作暂时性错误，跨境链路上更常见的传到一半被重置（退出码 56）、握手被重置（35）、对端提前断开（18）、一个字节都没回（52）、HTTP/2 流被对端复位（92）都不重试，而且 `--max-time` 每次重试都重新计时，压不住总时长。

- 对上面几个退出码、超时（28），以及 `--fail` 下（退出码 22）回了上面那几个 HTTP 状态的，最多试 4 次，间隔 5 秒；其余失败立即退出，包括 404、403 这类状态、解析不了主机名和连接被拒。
- 整次调用共用一个时限，默认 600 秒；上传脚本传的是每个桶 600 秒里剩下的秒数，拒收 0（curl 的 `--max-time 0` 是不限时）。每次的 `--max-time` 按剩下的时间给，等完间隔后剩不到 60 秒就不再试。
- 末位可选参数是失败时打的注解级别，默认 `error`：允许缺的桶读回失败时作业照样往下走，打成 `error` 会让一次成功的运行挂着错误注解，上传脚本对它们传 `warning`。另设 `--connect-timeout 30`；每秒不到 1 KiB 持续 60 秒也按超时结束这次尝试，换一条连接重来，不把时限耗在一条死连接上。
- 每次尝试前清空输出文件，上一次失败留下的残片不混进比对。

国内上传 cn：从 GitHub 托管机往杭州 OSS 跨境上传常整个挂住，掐断重传几次也一样，托管机按公网地址读杭州却一直正常，所以 `cn` 改由国内的自托管机传，`publish` 只读回核对。`upload-cn` 作业：

- 排在 `build` 之后，跑在同一类自托管机 `[self-hosted, Linux, X64, petalfall]` 上，挂单独的环境 `updates-dev-cn`，权限只有 `contents: read`，不引用仓库令牌与变量。凭据只有这个环境里的 `OSS_CN_ACCESS_KEY_ID`、`OSS_CN_ACCESS_KEY_SECRET`，只进「检查国内上传凭据」与「上传到 cn」两步，后一步以 `OSS_CI_ACCESS_KEY_ID`、`OSS_CI_ACCESS_KEY_SECRET` 的名字交给脚本。工作流只由推送 dev 触发，fork 的 PR 跑不到这台机器。这台机器上要装 aws-cli 2，`upload-to-mirrors.sh` 照样核对大版本。
- 先查凭据：两个都为空时（环境或机密不存在，表达式取到的也是空串）只打一条 `::warning::`、写进作业摘要，作业成功结束，后面几步都跳过；只配了一个时作业失败。配了才检出、下载两个包，按与 `publish` 相同的对象键调 `upload-to-mirrors.sh --only cn <对象键> <文件> "$RUNNER_TEMP/cn-record.tsv"`。检出是完整检出，与 `build` 相同：这台机器的工作区跨作业保留，不在里面留下稀疏检出的设置。
- `--only cn` 只处理 `cn`，只要 OSS 那一组凭据，不要 R2 的任何变量。给记录是为了按通道的规矩处理 `cn`：dev 上传不上只打警告、写进作业摘要，beta 与 stable 上让作业失败；这份记录里只有 `cn`，只留在这个作业里，不拿去生成清单。两个包都处理完才写作业输出 `cn-run`，值是这一次的 `$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT`；脚本以 1 退出时这一步就此失败，`cn-run` 是空的。
- `publish` 上传那一步拿 `cn-run` 和自己的运行标识比：相等时只读回 `cn`。`upload-cn` 没配凭据（`cn-run` 为空、作业成功）、失败了，或 `cn-run` 是上一次尝试的（只重跑了 `publish` 时 `upload-cn` 不跟着重跑，保留上一次的输出，对象在另一个目录）时，照旧从托管机往 `cn` 传，后两种打警告。所以凭据配好之前推上 dev 的代码照旧发布；配好之后 `updates-dev` 里托管机用的 OSS 子用户仍要留着 `petalfall-dl-cn/dev/*` 的写权限，退回时要用。dev 上 `upload-cn` 传不上 `cn` 只降级，照样交出 `cn-run`，`publish` 读回同样对不上，清单不列 `cn`。
- `publish` 的条件是 `!cancelled() && needs.build.result == 'success'`：`upload-cn` 失败不挡发布，dev 上 `cn` 本来就允许缺。`publish-hk` 的条件另写成 `!cancelled() && needs.build.result == 'success' && needs.publish.result == 'success'`：不写时默认要求整条依赖链上的作业都成功，`upload-cn` 失败而 `publish` 已重建预发布时它会被跳过，香港停在旧版。
- 排在 `publish` 的版本号不倒退检查之前，`release-heads` 的版本先后检查之后。那个检查要和重建预发布一起在 `dev-publish` 组里串行，挪不出 `publish`；`upload-cn` 也进不了那个组（见下文的并发）。代价是会在那个检查处失败的运行先往 `cn` 的 `dev/` 下写了一个目录，30 天后随生命周期规则删掉。
- 自托管机只有一台时，`upload-cn` 和下一次推送的 `build` 排同一台机器，`publish` 会跟着等它。

`publish-hk` 排在 `publish` 之后，取 `build` 传出的引导程序与 `publish` 交来的 `latest.json`，依次：

1. 读回 GitHub 源：`github` 源只在预发布重建后才存在，这里按清单里的 `github` 地址下载引导程序，再按旧客户端用的地址下载预发布上的 `latest.json`，都与本地字节相同才往下走。更新的运行要是已经重建了预发布，这里对不上而失败，不会把旧清单推到香港。
2. 推送香港清单（`.github/scripts/push-hk-manifest.sh`）：经 ssh 把清单从 stdin 送给香港机上用户 `petalfall-pub` 的强制命令 `/usr/local/lib/petalfall/put-manifest`，不传远程命令；写哪个通道由香港机 `authorized_keys` 里这把公钥那一行绑定。每个通道一把推送钥匙、各占一行：dev 的钥匙（环境 `updates-dev`）只能替换 dev 清单，beta 的钥匙（环境 `updates-beta`）只能替换 beta 清单，发正式版时也用这把（见下文的正式版）。按通道分开，dev 链路出了问题也碰不到测试版用户读的清单。`put-manifest` 按同一张源表、同一个 256 MiB 上限与同一个 GitHub 仓库前缀校验，通过后原子替换 `/srv/petalfall/updates/<通道>/latest.json`，在 stdout 只打新文件的 sha256（字节相同的清单视为无变化，照样成功并回显），CI 核对它与本地清单一致。主机公钥钉在 `.github/petalfall-hk.known_hosts`，不信任首次连接，也不读机器上全局的 known_hosts。
   - 只在 ssh 自身出错（退出码 255：连不上、会话中途断开，认证失败与主机公钥对不上也是它）时重试，最多 3 次，间隔 5 秒，每次从清单文件重新接 stdin，私钥在最后一次尝试之后才删。重推是安全的：上一次其实已经写入、只是回显丢在路上时，字节相同的清单视为无变化，照样回显。
   - 别的非零退出码来自 `put-manifest` 本身，立即失败、不重试：1 是拒收，2 是参数错误，3 是 30 秒内没读完并处理完清单（现有文件未动）。
   - ssh 另设 `ServerAliveInterval=15`、`ServerAliveCountMax=4`：`ConnectTimeout` 只管建连，连上之后线路断掉的会话约一分钟内以 255 报错，不挂到作业时限。
3. 经公网 HTTPS 回读 `https://petalfall.org/updates/dev/latest.json`：sha256 与本地清单一致、`Content-Type` 是 JSON 才算生效，最多试 5 次，都不符就让作业失败，这时新客户端读到的还是旧清单。

这几步各自都有时限：两次读回各最多 10 分钟，加上推送与回读，`publish-hk` 的作业时限按这个最坏情况放到 30 分钟。

并发组按作业分，不设工作流级的：工作流级的取消会把已经重建预发布、还没推完香港的运行整个掐掉，香港停在旧版，新客户端先查香港、拿到 2xx 就不再问 GitHub。

| 作业 | 并发组 | 取消正在跑的 | 为什么 |
| --- | --- | --- | --- |
| `build` | `dev-build` | 取消 | 新推送只取消还在构建的旧运行：滚动预发布只留最新一个包，旧构建做完也会被覆盖。运行过了这个作业就不再受新推送影响。反过来，重跑旧运行的 `build` 同样会取消新运行正在跑的构建 |
| `upload-cn` | 不进组 | 不取消 | 只往本次运行独有的目录写，不碰预发布和清单，运行之间没有要串行的东西，版本检查到重建之间也碰不到。进了组反而会被同组后排进来的作业顶掉：自成一组时，重跑旧运行会把新运行排着的 `upload-cn` 顶掉，新运行的 `publish` 只好退回跨境上传；进 `dev-publish` 更糟，会顶掉别的运行排着的 `publish`；进 `dev-build` 的话，旧运行的 `upload-cn` 一排进去就会取消新运行正在跑的构建。也不随新推送取消：它很快做完，取消了，旧运行的 `publish` 反倒要跨境上传 |
| `publish` | `dev-publish` | 不取消 | 重建预发布是先删后建，掐在中间 GitHub 上就没有预发布，旧客户端检查更新只剩 404。不取消也让各运行的 `publish` 串行，版本检查到重建之间不会有别的运行改预发布 |
| `publish-hk` | `dev-publish-hk` | 不取消 | 推送、回读做到一半被掐，香港会停在旧版。不和 `publish` 共用一个组：同组只留一个排队者，共用时这里排进去会顶掉别的运行排着的 `publish`，那一版就没人发了。和别的运行的 `publish` 并行是安全的：那边先重建了预发布，这里读回 GitHub 不符就失败、拒推；读回之后那边才重建的，那个运行的 `publish-hk` 在这个组里排在后面，接着推上新版 |

同组只留一个排队者，后排进来的顶掉先排着的，被顶掉的作业显示取消。更新运行的同名作业顶掉旧运行的，不用补：旧版反正要被新的覆盖。反过来要当心：手工重跑旧运行的 `publish-hk` 时，要是更新运行的 `publish-hk` 正排在这个组里，会被它顶掉，旧的随后读回 GitHub 不符而失败，香港停在更早的版本；重跑之前先看一眼这个组里有没有排着的作业。

重跑：

- 重建预发布之前失败（`publish` 里重建之前的任何一步）：用 Re-run failed jobs 重跑，`publish` 与依赖它的 `publish-hk` 一起重跑。运行号不变、运行次数照样加一，对象换一个目录，不会撞上上次传了一半的对象；GitHub 与香港上都还是旧版，版本检查照常放行。不要整体重跑（Re-run all jobs）：它会重跑 `build`，有新运行正在构建时会把它取消（两者在同一个 `dev-build` 组里）。
- 重建预发布之后失败（`publish-hk` 里的任何一步）：用 Re-run failed jobs 只重跑 `publish-hk`。推的是 `publish` 交来的同一份字节，香港机落后时照常替换，已经写进去时视为无变化。不能整体重跑：`build` 会重编并覆盖引导程序产物，`publish` 又会在版本检查处停下，这次运行就补不了香港了（见上文版本检查的第三种报错）。香港停在旧版期间，新客户端先查香港、拿到 2xx 就不再问 GitHub，一直看不到这次更新。
- `put-manifest` 以 1 拒收时（清单内容过不了它的校验，例如三份源表对不上），重跑也一样被拒，要先改好香港机上的脚本或 CI 再发版。
- `publish-hk` 读回 GitHub 时发现预发布已被更新的运行重建、因此失败的，不用补：那个运行的 `publish-hk` 会推上更新的版本。
- 用 Re-run failed jobs 只重跑 `publish` 时，`upload-cn` 不跟着重跑，交来的还是上一次尝试的 `cn-run`，`publish` 照旧从托管机往 `cn` 传。要让国内机重传，在这次运行上单独重跑 `upload-cn`（Re-run 这一个作业），依赖它的 `publish`、`publish-hk` 跟着重跑。
- `upload-cn` 失败、`publish` 与 `publish-hk` 照样发完的运行显示失败，但不用补：再点 Re-run failed jobs 会连 `publish` 一起重跑，在版本检查处停下（GitHub 上已是这个版本），只多往 `cn` 写一个目录。

停发：除 dev 上的 `cn` 之外，任一镜像传不上或读回失败（重试用完、或每桶 600 秒的时限用完），或读不到香港清单（连不上，或回了 200、404 以外的状态）时，`publish` 在重建预发布之前就失败，这一版哪里都不发，GitHub 预发布与香港清单都停在上一版。beta 与 stable 没有允许缺的桶，三个桶都要过。`cn` 由 `upload-cn` 传过、`publish` 只读回时同样按这条：读回对不上在 dev 上降级，在 beta 与 stable 上停发。这是有意的取舍：

- 发出去的清单里列的每个源，都在发布前从公网核对过字节。读不回的镜像多半是配置坏了（公共读被关、自定义域名或证书失效），把它从 `x-sources` 里悄悄去掉、清单照发的话，坏掉的源就一直没人发现；所以只有 dev 的 `cn` 能这样降级，并且每次都打警告、写进作业摘要，其余桶一律不许缺，`validate` 也按本通道不许缺的桶检查。
- 读不到香港清单就比不了版本号，而 `publish-hk` 推送之后同样要经公网回读这个地址。放行的话，预发布重建之后 `publish-hk` 多半也过不了，香港落后于 GitHub，新客户端先查香港、拿到旧清单的 2xx 就不再问 GitHub。

代价是：客户端本来容得下单个源的故障（换下一个源就是），发布这一侧却会因为一个桶或香港机出问题挡下整次发版，所有客户端都收不到这一版，dev.35 及更早只读 GitHub 的也一样，要等修好再重跑。

dev 的发布凭据放在 GitHub 环境 `updates-dev` 里，`publish` 与 `publish-hk` 两个作业都声明了这个环境才拿得到，每样只进用到它的那一步：存储桶凭据只进 `publish` 的上传，`HK_MANIFEST_SSH_KEY` 只进 `publish-hk` 的推送。环境的部署分支限制必须只放行 dev，挡住别的分支拿机密靠的是它。dev 的更新签名私钥 `DEV_UPDATER_PRIVATE_KEY` 与它的口令 `DEV_UPDATER_KEY_PASSWORD` 也放在环境 `updates-dev` 里，只进 `publish` 的「给更新包签名」那一步，不建仓库级的同名机密：仓库级的机密任何分支的工作流都拿得到，而每个官方包都认 dev 钥（偏好为预览版时用它验包）。`cn` 的国内上传凭据放在另一个环境 `updates-dev-cn` 里，只有 `upload-cn` 声明它，部署分支同样必须只放行 dev：它跑在自托管机上，`updates-dev` 里的东西一样都不能进那台机器。

beta 的发布链路（`.github/workflows/beta-release.yml`）把签名与发布分进两个环境，发布凭据（签名私钥、桶凭据、香港推送钥）都放在环境里，不建仓库级的：仓库级的机密任何分支的工作流都拿得到。

| 环境 | 放什么 | 部署分支 | 审批 |
| --- | --- | --- | --- |
| `release-signing` | 只放发布签名私钥 `RELEASE_UPDATER_PRIVATE_KEY`，这把钥不设口令 | beta、main | 必需审批人是维护者，关闭管理员绕过 |
| `updates-beta` | beta 专用的存储桶凭据、beta 的香港推送钥匙，以及变量 `R2_ACCOUNT_ID`，名称见下表 | beta，发正式版还要放行 main | 不设审批，关闭管理员绕过 |
| `updates-beta-cn` | 只放 beta 的 `cn` 国内上传凭据 `OSS_CN_ACCESS_KEY_ID`、`OSS_CN_ACCESS_KEY_SECRET`，名称见下表 | beta，发正式版还要放行 main | 不设审批，关闭管理员绕过 |

- 只有签名的作业挂 `release-signing`，这个作业里没有任何上传或推送凭据；传桶、建 Release 与推送香港的作业挂 `updates-beta`；自托管机上的 `upload-cn` 只挂 `updates-beta-cn`；构建作业不挂环境，拿不到任何发布凭据，只读要编进包里的仓库级机密 `PETALFALL_CURSEFORGE_API_KEY` 与仓库变量 `PETALFALL_MSA_CLIENT_ID`，和 dev 构建相同。
- 前端质量门（`pnpm typecheck`、`pnpm lint:tokens`、`pnpm test`）与 `.github/scripts` 下的 node 测试不在构建作业里跑，而在作业 `gate` 里：另一台一次性托管机，与构建并行，不挂环境、只读权限、不引用任何机密。`sign` 写成 `needs: [build, gate]`，两个都成功才签名，质量门没过的版本不签。
- 每发一版，在签名之前审批一次。更新签名是分离的 `.sig` 文件，批准之前从构建产物里下载到的引导程序就是最终发出去的字节，可以先装一遍再批。不开 Prevent self-review（禁止自审）：只有一个维护者，批准人就是触发人。
- 发布签名钥不复用 dev 那把，公钥是 `.github/release-updater.pub`，打包时注入，编进每个测试版。这把钥由维护者在首个测试版之前生成，`.github/scripts/beta-release-contract.test.mjs` 钉住了它的密钥号：首个测试版发出之后，已装的用户只认这把，换钥必须是有意的，连测试一起改。正式版与测试版共用这把钥。
- `updates-beta` 里的名称沿用 dev 的，`upload-to-mirrors.sh` 与 `push-hk-manifest.sh` 两个通道共用，不用改变量名；值是另一套，不复用 `updates-dev` 的：OSS 子用户按通道限前缀，复用就等于让 dev 链路能往 `beta/` 传包；R2 凭据本来就不限前缀，分开只是让两个通道的凭据各自轮换、泄露时各自吊销，挡不住 dev 的 R2 凭据往 `beta/` 写没用过的键（已有的对象有锁）。
- `stage` 作业传桶的做法与 dev 的 `publish` 相同（见上文的上传、上传记录与读回）：`upload-to-mirrors.sh` 每个桶每个文件 600 秒、传完即读回，工作流里没有单独的读回步骤；上传、生成清单、校验清单读同一份 `$RUNNER_TEMP/mirror-record.tsv`。beta 没有允许缺的桶，哪个桶传不上都让 `stage` 失败，重跑这个作业；清单三个桶源与 `github` 一个不少。
- `cn` 同样由国内的自托管机上传（见上文的国内上传 cn），作业 `upload-cn` 在 beta 上只在 beta 分支跑，`needs: [build, sign]`：排在签名审批之后，被拒批的版本不该往 `beta/` 写删不掉的对象。它往 `cn` 传之前先跑与 `stage` 相同的版本号检查（`.github/scripts/check-beta-version.sh`：比香港 beta 清单与所有 `v*` tag，`stage` 上传之前照样再跑一遍），再按审批时记下的 sha256 核对两个包，会在这两处失败的运行不在 `cn` 留下删不掉的目录；这台机器因此要读香港 beta 清单与 GitHub 上的 tag。这台机器跨任务常驻，被污染时最多传错字节或在 `cn` 的 `beta/` 下多写对象，让这一版发不出去：`stage` 读回对不上就失败，签名验不过的包客户端也不会装。`upload-cn` 失败时 `stage` 跟着跳过，这一版不发；没配凭据时它只打警告，`stage` 照旧自己往 `cn` 传。`stage` 只读回 `cn` 还是自己传的判法与 dev 的 `publish` 相同。`stage` 在转正之前失败、`cn` 已由 `upload-cn` 传过时，在这次运行上单独重跑 `upload-cn`（`stage`、`publish-hk` 跟着重跑）：只重跑 `stage` 时 `upload-cn` 交来的是上一次尝试的目录，`stage` 只能退回托管机往 `cn` 跨境上传。`upload-cn` 不另设并发组，beta 同一分支的运行由工作流级的组整个串行。
- 构建作业在「确定版本号」之后、编译之前跑「读出各通道已发布的版本」：`release-heads.mjs` 的 `read`、`gate beta`、`data-format beta`（见上文），这一步末尾再由 `floors beta` 算出本包的出厂底线（`{"stable":…}`），写进 `$GITHUB_ENV` 的 `PETALFALL_RELEASE_FLOORS` 与这一步的输出 `floors`；它排在「写入发布更新公钥」之前，注入与打包两步仍紧挨着。测试版低于预览版、核心号高于已发布的正式版都在这里查，正式版有没有发布同样只采信验得过签名的清单，不再读未验签的正式版清单。不在 beta 分支上的手动演练（`workflow_dispatch`）照常读取、照常验签，读取出错照样失败，检查不过只打 notice：演练的包本来就不发布。打包启动器之后同样在 `Petalfall.exe` 里核对没有编进 CPU 抖动熵源；构建首装引导程序之后同样无条件核对载荷头与内嵌的更新公钥，核对公钥那一步同样 `grep -F` 出厂底线；载荷头的 magic、数据格式号与能力位，上一个测试版的数据格式号（不倒退的检查跳过时照实写跳过）、各通道已发布的版本与出厂底线（编进包里的原样，`build-info.json` 的 `releaseFloors`）写进签名前审批看的 job summary，同一份内容存成 `build-info.json` 随 Release 发出去留档。
- Release 的正文由 `.github/scripts/release-body.mjs` 拼出，测试版与正式版共用：以更新说明开头（启动器资讯的摘要取正文第一行），之后是该下哪个包、两个包的 SHA-256 与核对命令、SmartScreen 的放行办法，说法与 `SECURITY.md` 一致。

正式版的发布链路（`.github/workflows/stable-release.yml`）由推送 main 触发，作业划分、先后与凭据隔离同 beta，`beta-release-contract.test.mjs` 用同一组断言核对两份工作流。不在 main 上手动跑（`workflow_dispatch`）只演练构建与 `gate`，挂环境的作业一律跳过。与 beta 不同的几处：

- 版本号原样取提交里 `tauri.conf.json` 的 `version`，流水线不改它、不带序号：X.Y.0 随晋级从 beta 带进来，补丁 X.Y.Z 在补丁分支上先改好。同名 tag 已经存在时，构建作业在「确定版本号」那一步就失败。上传之前的版本号检查是 `.github/scripts/check-stable-version.sh`：比香港 stable 清单，tag 只比正式版形状的，理由同 `gate` 不与测试版比。
- 不另建环境，沿用 `release-signing`、`updates-beta` 与 `updates-beta-cn`：签名要同一把发布钥，同样每版在签名之前审批一次；桶凭据与香港推送钥也是测试版那几份。所以后两个环境的部署分支要放行 main，两个 OSS 子用户要加上各自那几个桶的 `stable/*`，香港机上 beta 那把推送钥要放行 stable 清单，按清单的版本号决定写哪个通道。哪一样没配好，正式版都在相应的作业失败，碰不到测试版。
- 出厂底线恒为 `{}`，照样写进 `PETALFALL_RELEASE_FLOORS`（官方构建缺它编译不过），但不在 `Petalfall.exe` 里找，也不写进 `build-info.json`：两个字符处处找得到，找到了说明不了什么。`build-info.json` 与 job summary 由 `.github/scripts/stable-build-info.mjs` 写，上一版的数据格式号记在 `previousStableDataFormat`。
- Release 不是预发布，在草稿转正的同一次请求里标成 latest。
- 安装包在 `sign` 之前定稿。`sign` 只产出分离的 `.sig`，之后的作业都按 `build` 记下的 sha256 核对同一份字节；要改安装包字节的步骤只能排在它前面。

各环境里同名的几样：

| 名称 | 类型 | 用途与权限 |
| --- | --- | --- |
| `OSS_CI_ACCESS_KEY_ID`、`OSS_CI_ACCESS_KEY_SECRET` | 机密 | 阿里云 RAM 子用户，只有 `oss:PutObject`，资源只限本通道的前缀：`updates-dev` 里的限 `petalfall-dl-cn/dev/*` 与 `petalfall-dl/dev/*`，`updates-beta` 里的限这两个桶的 `beta/*`，发正式版还要加上 `stable/*`。`cn` 那一半要留着：国内凭据没配、`upload-cn` 失败或只重跑了发布作业时，`cn` 退回从托管机传 |
| `OSS_CN_ACCESS_KEY_ID`、`OSS_CN_ACCESS_KEY_SECRET` | 机密 | 只在 `updates-dev-cn`、`updates-beta-cn` 里，给自托管机上的 `upload-cn`。阿里云 RAM 子用户，每个通道一个，只有 `oss:PutObject`，资源只限 `petalfall-dl-cn` 一个桶里本通道的前缀（`petalfall-dl-cn/dev/*` 或 `petalfall-dl-cn/beta/*`，后者发正式版还要加上 `petalfall-dl-cn/stable/*`），碰不到 `hk`，dev 与另外两个通道互相也碰不到 |
| `R2_CI_ACCESS_KEY_ID`、`R2_CI_SECRET_ACCESS_KEY` | 机密 | R2 的 S3 凭据，只授 `petalfall-dl` 一个桶，但不限前缀：能写整个桶，也能删对象（保护范围见上文）。两个环境各用一把，可以单独吊销 |
| `HK_MANIFEST_SSH_KEY` | 机密 | 推送香港清单的 ed25519 私钥，两个环境各一把，只能替换本通道的清单，`updates-beta` 那把发正式版时也用来推 stable 清单；脚本写到 `$RUNNER_TEMP`、权限 600，用完即删 |
| `R2_ACCOUNT_ID` | 变量 | 拼 R2 的 S3 端点。它是环境变量，不是仓库变量，两个环境各配一份 |

发版前可以在 dev 分支上手动跑 `.github/workflows/dist-trial.yml` 空跑分发链路：用同一套脚本往三个桶各传一个 1 MiB 的随机文件（放在 `dev/trial-<运行号>-<运行次数>/` 下，即 `GITHUB_RUN_ID` 与 `GITHUB_RUN_ATTEMPT`：重跑时运行号不变，`dev/` 下的对象又不能覆盖；随 `dev/` 前缀 30 天后删掉）并读回（脚本每传完一个桶就读回，不传上传记录：发版时 dev 的 `cn` 传不上只降级，试跑却要三个桶都过，哪个桶坏了在这里直接失败），再把香港机上现有的 dev 清单原样重推一次（字节相同，`put-manifest` 视为无变化），验凭据、跨境上传和香港机的 22 端口，不改客户端会读到的任何内容。香港机上还没有 dev 清单时（装好香港机之后、第一次 `publish-hk` 成功之前，正是发版前最想试跑的时候），重推这一步读到 404 只打一条 notice 就跳过，整个试跑照样显示成功：`HK_MANIFEST_SSH_KEY`、香港机 `authorized_keys` 里的强制命令、钉住的主机公钥和 22 端口都没验到，要等第一次 `publish-hk` 才第一次用上，那时 GitHub 预发布已经重建。

### 发出后不能改的格式

装在用户电脑上的落樱只按它发出时的规则取清单、验签、收更新包、拉起安装程序，也只按那时的规则读本机留下的记录。下面这些格式一改，已装的版本就收不到更新、装不上更新包或者读不了数据，只能让用户手动重装，所以只能由以后的发布去迁就已发出的包：要么不动，要么只做已装的版本会忽略的加法。规则本身多半已在上文与「磁盘布局」里，这里按不能动与只能加归拢，写明改之前看哪条测试；没有测试钉住的也照实写出。

**版本号。** 形如 `X.Y.Z`、`X.Y.Z-dev.N`、`X.Y.Z-beta.N`，先后一律按标准 semver（`petalfall-release` 的 `order`，见「自更新的清单与下载源」开头）。已发出的启动器与引导程序按这套规则认通道，它们与更新插件都按 semver 比新旧，换一种比法就和它们各判各的；新的预发布标识它们一律认不出，带它的包判为 `unknown_channel`，放进哪份清单都过不了清单头核验。几处实现按共用版本向量对拍，见「测试与守卫」。

**清单的地址。**

- 三个香港机端点（`commands/updater.rs` 的 `PRIMARY_ENDPOINT`、`BETA_ENDPOINT`、`DEV_ENDPOINT`）的域名、路径与 https 不改；dev 在 GitHub 上的那份，tag 名 `dev-build`（`DEV_RELEASE_TAG`）与文件名 `latest.json` 不改：每个包只问编进去的这几个地址。`commands/updater.rs` 的用例 `endpoints_are_https_on_brand_domains`、`dev_endpoint_is_where_ci_uploads_the_manifest` 把它们钉成字面量，`release-heads.test.mjs` 另读这几个常量。
- 「还没有发布」只用 404 表示：一个通道的端点全都答 404 才算没有发布、不算失败（见「自更新的清单与下载源」的端点与通道的结果）。要撤下一个通道的版本，就让它的清单地址回 404；还没有发布的通道（正式版首发之前的 stable，偏好预览版、测试版的包每次检查都问它）也一直回 404。回 403、503、204 或一张网页时，偏好这个通道的用户检查失败，三条流水线的 `release-heads.mjs read` 也让构建失败。也不拿更低版本的清单顶替：见过更高版本的客户端判这个通道为 `stale`，偏好它的报 `update_source_stale`。

**清单的格式。** 清单由更新插件解析。已发出的包里有插件 2.10.1 与 2.12.0 两个版本，下面前四条两者相同（插件 `updater.rs` 里 `RemoteRelease` 的反序列化与 `get_urls`），违反了，读到这份清单的已装版本就整份解析失败或整次检查报错：

- 顶层只写 `version`、`notes`、`pub_date`、`platforms`。`name` 是 `version` 的别名，两个同时出现整份作废；顶层的 `url`、`signature` 是没有 `platforms` 时的单平台写法。这三个键都不往顶层加。
- `notes` 只写字符串或 `null`；`pub_date` 可以不写，写了就必须是合法的 RFC 3339（CI 怎么写、怎么查见上文 dev 发布链路的第 5 步）。
- `platforms` 里的每一条，别的平台的也算，都要有合法的 `url` 与字符串 `signature`。
- 每一份会被读到的清单都要有 `windows-x86_64` 条目：插件不管版本新旧都要找本平台的条目，找不到整次检查报错；启动器核验清单头时（`commands/updater.rs` 的 `manifest_signature`）照同样的顺序找。偏好预览版、测试版的包每次都问更慢通道的清单，正式版清单同样要带它。
- 不加 `windows-x86_64-nsis` 条目，真要加就与 `windows-x86_64` 写同一个 `url` 与 `signature`：插件与 `manifest_signature` 都先找它，CI（`dev-distribution.mjs`、`release-heads.mjs`）只写、只读 `windows-x86_64`。
- 新内容只放进 `x-` 开头的键：插件的清单结构收下多余的键不报错，不带前缀的键却可能撞上插件已有的字段（顶层的 `name`、`url`、`signature` 就是）。以后的客户端读新键时照 `x-sources` 的先例，缺这个键就按加键之前的行为走（`listed_sources` 对缺失的 `x-sources` 只记 info）：已发出的清单都没有它。`dev-distribution.mjs` 的 `validate` 要求键集合一字不差，加键时先改它。数据格式号不进清单（见「数据格式号」）。
- `x-sources`、`x-size` 照上文「读扩展字段」的读法写：只写在插件选中的那个平台条目里；`x-sources` 的源名只用四个之一，不超过 6 条（`MAX_SOURCES`，多出的已发出的版本不看）。`x-size` 是下载时的字节上限，不能小于更新包的真实大小：写小了，读它的客户端在每个源上都以 `too_large` 失败。
- 每份清单只放本通道的版本（见「自更新的清单与下载源」的清单头核验第 1 条）；dev 的两份清单字节相同，`url` 等于 `github` 源（见上文）。

**签名与公钥。**

- 签名照「自更新的清单与下载源」的清单头核验与「装配与状态」的启动器更新一条：CI 用 `tauri signer sign --app-version` 签，签进可信注释的版本与清单的 `version` 逐字相同，可信注释里恰好一个 `version:` 字段；`requireSignedVersion` 为 true，不打开 `allowDowngrades`。签名之后 `.github/scripts/verify-update-signature.mjs` 按这几条硬查，`dev-build-contract.test.mjs` 与 `beta-release-contract.test.mjs`（后一份管 beta 与 stable 两条工作流）钉住签名命令带 `--app-version`。升级 `app/pnpm-lock.yaml` 里锁定的 `@tauri-apps/cli` 时，先确认这一步照样通过。
- 两把公钥（`.github/dev-updater.pub`、`.github/release-updater.pub`）不换：已装的版本只认编进去的那一把，签名行的密钥号必须等于它。密钥号由 `update_head.rs` 的 `key_ids_of_the_shipped_and_test_public_keys` 与上面两份契约测试钉住。
- 正式版与测试版共用发布钥：偏好预览版、测试版的包问 stable 清单时用发布钥验（`channel_pubkey` 给 beta 与 stable 的是同一把），正式版的清单与安装包也要用这把钥签；另起一把的话，已发出的包都跟不上正式版。

**下载源。**

- 现有四个源名与它们的主机不删、不改（`commands/update_sources.rs` 的 `ALLOWED_SOURCE_HOSTS`、`SOURCE_REGIONS` 编在每个包里）：已发出的版本跳过认不得的源名与主机，`github` 源还只认编进去的仓库前缀（见上文）。以后的清单至少要留一个它们认得的源，否则这些版本下不了包；新增的源名只对认得它的新包有用。源表有三份，一起改（见上文）。
- 更新包不超过 256 MiB（`MAX_PACKAGE_SIZE`）。这个硬上限编在每个已发出的版本里、与清单无关，调大只对新包生效；包超过它时，已发出的版本在每个源上都以 `too_large` 失败。

**更新包。**

- 更新包永远是带 `PFSETUP2` 载荷头的引导程序，不换成单独的 NSIS 包、MSI 或别的形态：启动器下载验签之后读载荷头（`commands/update_package.rs` 的 `judge_package`），读不出就报 `update_signature_invalid`，不带数据格式号的旧头按 0 算（见上文「下载验签之后读包头」）。头里的版本与清单的 `version` 按 semver 相等，不超过 48 字节（版本字段定长，`pack-setup` 写不下时报错）。
- 头的格式只能加能力位：magic、各字段的偏移、144 字节的头长与 `caps` 第 0 位（`CAP_CHANNEL_SWITCH`）的含义都不改。不发 `PFSETUP3`：已发出的版本认不得新 magic，读头失败。新增的能力只占 `caps` 里还没定义的位，读者忽略认不得的位；读者按 magic 定头长，magic 不变时加长的部分已发出的版本看不到。偏移由 `petalfall-setup-payload` 的编译期断言钉住，启动器怎么读头由 `update_package.rs` 的用例钉住（`a_v1_package_counts_as_format_zero`、`header_versions_match_like_signed_versions` 等）。

**安装程序的命令行。**

- 以后每一版引导程序都要认更新插件 2.12.0 与 2.10.1 的两种拼法，`/ARGS` 之后的参数原样带回启动器（见「装配与状态」的启动器更新一条）：用旧插件的已装版本照样会拉起新包。`app/src-tauri-setup/src/cli.rs` 的用例钉住两种（`relaunch_after_update_is_recognised_like_the_old_order` 等）。
- `/CHANNELSWITCH` 的名字与规则（不带值、整个记号相等才算、只认 `/ARGS` 之前的、只在带 `/UPDATE` 时生效）不改：换到更慢的通道时要拉起的是那个通道上版本更低的包，多半是更早发出的引导程序，它们都按这套规则认它。`cli.rs` 里名字带 `channel_switch` 的用例钉住这几条。
- 检查器里只有立即切换用的 `switch_checker`（`commands/update_switch.rs`）关掉装完重开、配 `installer_args(["/R", "/CHANNELSWITCH"])`，自动更新用的 `check_checker` 两样都不设；`tauri.conf.json` 与流水线的公钥注入行不出现 `installerArgs`：插件会把它抄进每一个检查器，普通更新也就带上了这个开关（见「装配与状态」的启动器更新一条，由 `commands/updater.rs`、`commands/update_switch.rs` 的单测与 `release-heads.test.mjs` 钉住）。带立即切换的版本一经发出，就一直以 `/P /UPDATE /R /CHANNELSWITCH` 拉起更慢通道的包：每一版引导程序都要认这串、装完照 `/R` 重开，每个测试版、正式版的包也都可能成为切换目标，启动器只凭载荷头 `caps` 第 0 位认它能不能接这次安装（见上文「更新包」）。

**单实例与安装身份。**

- 单实例的事件名不改：启动器的占位名、应答名与放行名见上文 `single_instance.rs` 一行（`event_name`、`answer_name`、`released_name`），引导程序是 `Local\Petalfall-Setup`（`boot.rs` 的 `INSTANCE_EVENT`）。不同版本之间靠同一个名字互斥：启动器的名字换了，新旧两个版本就可能在同一个数据目录上同时运行、同时写一份数据。换用别的单实例实现也要沿用这两个名字。引导程序的名字由 `the_real_event_name_is_in_the_session_namespace` 钉成字面量，启动器的占位名、应答名与放行名由 `the_name_is_spelled_the_way_released_versions_spell_it` 钉成字面量。
- 卸载项与安装身份不改：卸载项 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Petalfall` 与其中的 `InstallLocation`、`DisplayVersion`，记安装目录的 `Software\Shinoyuki_Miyako\Petalfall` 与 dev.10 及更早的包写的 `Software\petalfall\Petalfall`，主程序名 `Petalfall.exe`，以及拼出这些名字的 `productName`、`mainBinaryName`、`publisher`、`identifier` 与 currentUser 安装模式。引导程序凭卸载项与目录键认出已装的版本和目录，凭 `Petalfall.exe` 认程序文件、判断落樱开着没有（`existing.rs`、`launcher.rs`）；卸载项改了，它就找不到已装的版本，按首装处理。引导程序的 `registry_paths_match_what_the_nsis_template_writes`、启动器的 `product_name_is_consistent_across_config_html_and_frontend` 与 `app/scripts/build-target.test.ts` 连起来钉住这些值，安装模式由 `installer-hooks.nsh` 在编译期检查。卸载项与目录键实际由 Tauri CLI 内嵌的 NSIS 模板写，这些用例只钉得住仓库这一侧：升级 `@tauri-apps/cli` 时要对照新模板核对一遍。
- 桌面快捷方式的启动参数不改（见上文 `external_launch.rs` 一行）：建好的快捷方式留在用户桌面上，跨过多少个版本都要认得。`--launch`、`--game-dir`、`--world`、`--server` 的名字与含义不改，存档写文件夹名，只能加新的参数名；`external_launch.rs` 的用例 `shortcuts_already_on_desktops_keep_working` 把这几种写法钉成字面量。
- 启动请求的交接文件 `<数据目录>/cache/launch-requests/<unix 毫秒>-<pid>.json` 的位置、名字的写法与 `created_at`、`launch` 两个键不改：写的是新打开的进程，读的是已经开着的那个，两边可能是不同版本。`launch` 的形状与 `take_external_launches` 给前端的相同，只能加变体与带默认值的字段；读的一方遇到认不得的内容按参数无效交给界面说明。没有专门的用例钉住键名。

**本机的数据与记录。**

- 数据目录的选法：启动器（`petalfall-base` 的 `choose_data_root`）与引导程序（`app/src-tauri-setup/src/datamark.rs`）各一份，两边一起改、不单边改（见「数据目录」与「数据格式号」的四处把关）。已发出的引导程序那一份改不了，启动器单边换了规则，它们就会读错数据目录、漏看记号。`datamark.rs` 的 `the_data_gate_keeps_the_registered_dir_exactly_where_the_launcher_does` 按几类目录核对两边的结论。
- 数据格式号：只升不降、不跳号，`DATA_FORMAT` 那一行的写法固定，加号的提交只随 dev 整体晋级，关卡不给「仍然打开」、不自动重置，引导程序从不写记号，都见「数据格式号」。记号的文件名与两处位置、没有记号算 1、不带号的旧包算 0 是已发出的版本的读法，不改；记号只能加键（`STAMP_FILE` 由 `stamp_file_name_is_fixed` 钉住）。
- 换通道交接记录 `%LOCALAPPDATA%\Petalfall-Setup\channel-handoff.json`（格式见「自更新的清单与下载源」的通道偏好与交接记录）：位置与 `channel`、`version`、`written_at` 三个键的名字和含义不改，`channel` 的取值就是通道名；只能加键，读的一方忽略多出来的键。`petalfall-release` 的 `handoff.rs` 的用例 `file_location_is_fixed`、`writes_exactly_the_three_keys`、`extra_keys_are_ignored` 钉住这几条，引导程序的 `the_handoff_lands_where_the_launcher_looks_for_it` 核对两边拼出的目录相同。
- 更新记录 `%LOCALAPPDATA%\Petalfall-Setup\update-attempt.json`：启动器拉起安装程序之前写下 `from`（正在运行的版本）与 `to`（要装的版本），引导程序一启动就删掉，不论是不是更新拉起的；启动器下次启动时记录还在、运行的又还是 `from` 那一版，就在更新卡上说明安装程序没起来。写的一方与删的一方可能是不同版本，位置与文件名不改（启动器 `update_attempt.rs` 的 `ATTEMPT_FILE` 与引导程序 `launcher.rs` 的 `UPDATE_ATTEMPT_FILE` 必须相同）；不带删除这一步的旧版引导程序装上时记录会留下，只会多报一次。
- 半装记录 `%LOCALAPPDATA%\Petalfall-Setup\journal.json`：引导程序下次运行时读它认出上次没装完的安装，下次运行的可能是别的版本。现有五个键 `instdir`、`was_fresh`、`version`、`payload_pid`、`started_at` 不改名、不删、不改类型，只能加带 `#[serde(default)]` 的可选字段：加一个不带默认值的字段，已发出的引导程序留下的记录就读不出，被当成读不懂删掉，认不出上次的半装（`journal.rs` 的 `a_switch_install_writes_the_same_five_fields`）。
- `config.json` 的 `update_channel` 与 `seen_update_versions`：键名、取值与形状不改，按原样的 JSON 值收下、不登记 `ENUM_FIELDS`，启动时不顺手写偏好（见「自更新的清单与下载源」的通道偏好与交接记录、见过的最高版本）。
- 凭据库 `credentials.bin` 的 DPAPI 参数（按当前用户加密、不带 entropy，`petalfall-auth` 的 `dpapi.rs`）不改：已发出的版本解不开换了参数加密的凭据库，会把它改名留存（见「启动提示」），这台电脑上的账户都要重新登录。这是号更低的版本读不了的改动，按「数据格式号」的规则处理；快照比对的是加密之前的明文，抓不到它。

**插件的公开格式。** 插件系统现在只在预览版里有，预览版随推送自更新，下面这些在第一个带插件的测试版发出之前还能改；发出之后只能加，不能改名、删除或改含义（见「插件系统」）：插件清单 `petalfall-plugin.json` 的字段、`.pfplugin` 包的结构与签名可信注释的键（`id`、`version`、`api`）、索引地址（`https://petalfall.org/plugins/v1/index.json` 与 cn 桶的同名路径）与索引格式、索引可信注释的 `serial`、编进程序的索引公钥、维护者吊销列表的四个插件种类与字段（`plugin_version`、`plugin_publisher`、`plugin_package`、`plugin_switch`）、第 1 级接口的语义与界面节点、权限名与权限键的写法。登记表与键值文件自带格式版本 1、永不升（见「数据格式号」）。`petalfall://plugin` 事件只在本机，不算公开格式。

## IPC 约定

### 命令

- 命令名用 snake_case（如 `list_instances`）。前端传参的键用 camelCase，Tauri 会映射到 Rust 的 snake_case 形参。返回的 DTO 字段一律用 snake_case。
- 命令一律是 async。命令内先校验全部参数再登记任务，参数不合法的调用不占用任务 id。
- DTO 在命令层定义，与门面类型分开。字符串枚举使用核心类型的 serde 名，入参解析与出参序列化共用同一套名字。

### 错误形状

命令失败时返回 `{ code, message, detail? }`：

- `code` 是稳定的机器码，前端按它分支，例如 `cancelled`、`invalid_argument`、`instance_busy`、`mod_file_busy`、`local_mod_refused`（本地 jar 加不进实例，见 `add_local_mods`）、`local_pack_refused`（本地文件加不成资源包或光影，见 `add_local_packs`）、`pack_settings_missing`（游戏或光影 Mod 还没写出设置文件，改不了启用状态，见「资源标签」）、`version_not_installed`、`play_records_failed`（改名、删除已做完、只差游玩记录，前端照成功处理再提示）、`install_unsafe_path`（远端给的路径会落到游戏目录之外）、`loader_library_missing`（加载器自带的库缺失或损坏，需要重装加载器；它同时是启动失败码，前端在失败卡上给「重新安装加载器」）。账户错误取 `petalfall-auth` 错误枚举的变体名。
- `message` 是中文原文，直接作为提示正文显示。
- `detail` 放分支需要的结构化参数（如 `field`、`rule`、`activity`、`path`）和完整原因链，用于「复制错误原文」和排查问题。
- 要按界面语言写成句子的原因，后端只给种类与参数（`{ kind, ... }`），不给写好的句子。目前有：`foreign_instance_invalid`、`foreign_instance_unsupported`、`data_format_unreadable` 的 `reason`，补全被拒时 `instance_failed` 的 `reason`，实例列表的 `play_error`、`dir_error`、`modpack_error`、`settings_error`、`last_crash_error`，移动拦截项 `data_format_unreadable` 的 `reason`，`move_instance` 结果里各跟进项（`follow_ups`）的 `reason`，从其他启动器导入的 `ignored`、`unsupported` 与 `broken`，`rollback_checks` 里不可回滚的 `reason`（`RollbackBlock`），升级预检里 `lookup_failed` 的 `reason`，以及发布签名整合包的进度事件（`petalfall://core-event` 的 `publish`）。后端一侧是枚举，`Display` 给出简体中文的那一句，用在 `message`、日志与命令行里；前端的形状在 `ipc/backend-reasons.ts`，各语言的说法在 `copy/backend-reasons.ts` 的三份表里，由 state 层与 `domain/adapt.ts` 换成字符串再交给组件。简体中文的表与 `Display` 逐字相同，加一种原因时两边一起加；后端自己用不到那一句的（`RollbackBlock`、升级预检的 `LookupFailure`）没有 `Display`，句子只在前端的表里。原因本身就是一个错误时，给与命令错误同形状的 `{ code, message, detail? }`，前端按错误码取译文：`preview_pack_publish` 的 `blocked`（`modpack_export_unsupported`）、升级预检里查询报错的 `error`。`StampProblem` 的说法另有两处，也要一起加：窗口出现之前的系统对话框用 `StampProblem::text`，安装引导程序的界面用 `setup/copy.ts` 的 `stampProblemText`。参数里的 `error`、`text` 是系统、解析库或后端的原文，不翻译。一次失败的原因统一是 `FailureReason`（`petalfall-core` 的 `failure.rs`）：认得出的读写失败、读不懂的文件、不认识的记录格式版本等各一种，其余错误归 `other`，带整条原因链的原文；原文多是中文，只有简体界面照写，英文与繁体界面写成请用户看启动器日志，所以交出它的地方都要把原因写进日志。启动失败的原因（见「安装、补全与启动的约定」）另带中文原文 `message`，简体中文界面直接用它，没有简体表。
- 网络层失败另在 `detail.network` 里标明是哪一种：`connect`（DNS 解析失败、连接被拒、TLS 握手失败）或 `timeout`。命令层沿原因链找到 HTTP 客户端的错误后判定（`petalfall_base::http::network_failure`），不靠错误文本匹配。前端统一经 `state/errors.ts` 的 `networkFailureOf` 读取这个标记，联网状态判定与更新卡的主句共用它。
- `install_failed` 里，版本清单、加载器列表、版本 JSON 这类元数据没取到的，`detail.stage` 为 `metadata`：列版本时也会报这个码，那时没有在安装什么，译文不能写成「安装未完成」。OptiFine 装不上的五种原因也归这个码，`detail.reason` 分出是哪一种并带上句子要的参数：`optifine_build_not_found`（`mc_version`、`edition`）、`optifine_loader_unsupported`（`loader`）、`optifine_loader_incompatible`（`edition`、`loader`、`loader_version`）、`optifine_jar_mismatch`（`expected`，`found` 读不出时为 null）、`optifine_patch_failed`（`exit_code`，没有时为 null）。`list_manifest` 的出参里，拉不到的加载器（`loader_errors`）与退回缓存的原因（`fetch_error`）也带着与命令错误同形状的 `code`、`message`、`detail`，前端由 `domain/game-versions.ts` 的 `manifestFromWire` 写成当前语言的一句。

功能相关的错误码与它们的 `detail`（账户错误与启动失败码见「账户续期」，换皮肤的参数错误与新增的账户错误码见「更换皮肤」，换披风的参数错误见「披风」）：

| 码 | 什么时候报 | `detail` |
| --- | --- | --- |
| `curseforge_key_missing` | 用到 CurseForge 却没配 API 密钥（环境变量 `PETALFALL_CURSEFORGE_API_KEY` 与构建时内嵌的值都没有）；导入 `.mrpack` 时包里有文件只有 CurseForge CDN 地址、没有别的地址可换（落点被覆盖文件盖住、导入时不下载的不算），也在准备阶段就报，不先装完游戏再告诉用户装不完 | 无 |
| `curseforge_key_rejected` | CurseForge 拒绝了下载密钥（带密钥的那一跳回 401） | `{ realm: "curseforge", url, status }`，`url` 是被拒的那一跳 |
| `distribution_blocked` | 作者不允许第三方下载的文件，download-url 端点也不给地址，又没有认领过的副本，要到网页手动下载；设置 `download_restricted_curseforge_files` 开着时，还要拼出的 CDN 地址也下不了（拼不出，或探测回 401、403、404、410）才报（见「下载源与下载引擎」的拼出的 CurseForge 地址） | `{ files }`，元素形状同 `claim_blocked_files` 的入参 |
| `modpack_unsupported_compression` | 要解的条目用了不支持的压缩方式 | `{ path, entry, method }` |
| `modpack_base_occupied` | 整合包要用的原版或加载器的版本目录名下已经有一个别的版本，装了会换掉它的版本 JSON；前端显示后端原文，原文里写着是哪个版本、它是什么、怎么才能导入：没有要玩家先处理的版本继承它时先给它改名；有的话它改不了名，先把那些版本移走或删掉，目录是玩家的还要再改名 | `{ id, inherited_by }`，`inherited_by` 是经 `inheritsFrom` 直接继承它、要玩家先处理的版本（`blocking_dependents`：启动器自己落下、没人用的依赖版本目录不算），没有时为空数组；原文最多点出前三个，超过时写明总数 |
| `modpack_export_unsupported` | 这个实例写不成 `.mrpack` | `{ id, reason, loader? }`，`reason` 取 `version_unknown`、`loader_unsupported`、`loader_version_unknown`、`multiple_loaders`、`incomplete` |
| `modpack_export_check_failed` | 导出的包没通过回读校验，产物已删除 | `{ path, reason }` |
| `template_source_empty` | 实例工作目录里没有可保存的设置文件 | `{ id, files }`，`files` 为白名单 |
| `server_list_invalid` | 把游戏设置应用到其他实例并选了服务器列表时，来源或某个目标的 `servers.dat` 解析不了；什么都没写 | `{ path }` |
| `game_settings_backup_missing` | 要恢复游戏设置的实例没有应用之前留下的备份 | `{ id }` |
| `world_backup_not_found` | 要恢复、导出或删除的备份不在清单里，或已不在盘上 | `{ id, world, file }` |
| `world_backup_corrupt` | 备份读不出、有越界或符号链接条目、解出来没有可读的 level.dat；现在的存档没动 | `{ path, reason, entry? }` |
| `world_in_use` | 存档正被游戏打开（`session.lock` 被占着） | `{ path }` |
| `level_dat_unreadable` | 读写数据包的启用状态时，存档的 level.dat 读不懂，或里面没有这份记录（存档没被 1.13 及以后的版本打开过） | `{ path, reason }` |
| `world_restore_incomplete` | 原存档已进回收站，恢复出的副本没能放到位 | `{ path, staged }`，`staged` 是唯一解出来的副本，不删 |
| `world_backups_not_moved` | 改名已完成，只差存档备份没挪过去，前端照成功处理再提示 | `{ id, renamed_to, path }`，`path` 是留在旧名下的备份目录 |
| `world_unusable` | 要导入或复制的存档用不了：压缩包读不了、来源里没有存档、level.dat 读不懂、有不安全的条目、选中的已经不在；目标里什么都没留下 | `{ path, problem, reason?, world?, entry?, rule? }`，`problem` 取 `archive`、`no_world`、`level`、`entry`、`gone` |
| `world_entry_unpackable` | 要备份或导出的存档里有打不进包的项：符号链接、目录联接，或名字不是合法的 Unicode（包括存档文件夹自己的名字）；什么都没写 | `{ path, entry, rule }`，`path` 是存档文件夹，`entry` 相对它（认不出的字换成替换字符），`rule` 取 `symlink`、`not_unicode`；存档文件夹自己的名字不合法时 `path` 是它所在的文件夹，`entry` 是文件夹名 |
| `server_not_pinned` | 要改的服务器不在固定列表里 | `{ address }` |
| `quick_play_unsupported` | 实例的版本不支持这种直达方式 | `{ version_id, mode }`，`mode` 取 `singleplayer`、`multiplayer` |
| `busy` | `launch_game` 此刻不收这次启动：另一局正在加载、另一局占着同一个工作目录（同一游戏目录里两个不隔离的实例）、开机接回上次的游戏还没做完，或同时加载与运行的局数到了上限（只在退回单开时出现；见「实例互斥」里 `launch_game` 的占用顺序与准入规则）；被拒的启动不登记任务，已占下的实例与基底一并放开。同一个 `task_id` 已登记过一局时另报 `invalid_argument`，`detail.field` 为 `taskId` | `{ reason, version_id, phase }`，`reason` 取 `loading`、`working_dir`、`reattaching`、`limit`；`version_id` 是挡住它的那一局的实例，`phase` 是那一局此刻的 `loading` 或 `running`；`reattaching` 时这两项为 null |
| `game_dir_changed` | 按实例名动手的任务命令带来的 `game_dir`（入队那一刻的游戏目录）已经不是当前目录，什么都没动（见「长任务」）；`set_sidebar_pins` 在快照上校验完、写入前切换了游戏目录也报它，什么都没写 | `{ expected, current }`：`expected` 是命令带来的目录（写固定时是校验时的目录），`current` 是此刻的当前目录 |
| `game_dir_cleaning` | 当前游戏目录正在清理不再使用的库文件与资源文件（见「实例互斥」里的 `ScopedLocks::sweep`），安装、补全、启动、改名、删除、移动、复制、升级这个目录里的实例都被拒；另一次清理同样被拒 | 无 |
| `java_path_invalid` | 手动添加的路径不是可用的 java 可执行文件 | `{ path, reason }` |
| `java_runtime_incomplete` | 手动添加的 Java 缺运行时文件 | `{ path, missing }` |
| `gpu_query_failed` | 枚举显卡失败 | `{ hresult, causes }` |
| `feed_invalid` | 资讯内容认不出，或正文超过读取上限（`FeedTooLarge`） | `{ url }` |
| `game_dir_data_too_new` | 游戏目录的数据格式记号比这一版的号大：这个目录被更新的落樱用过，没有打开它（见「数据格式号」） | `{ path, found, supported, written_by, written_by_channel }`：`path` 是游戏目录，`found`、`supported` 是记号里的与这一版的号；`written_by` 只给经 `trusted_written_by` 认可的版本号，记号里没写或形状不对时为 null，`written_by_channel` 是它所属的通道（`dev`、`beta`、`stable`），同时为 null。界面不显示号码 |
| `data_format_unreadable` | 游戏目录的数据格式记号读不懂，为了不弄坏里面的实例，没有打开它 | `{ path, reason }`，`path` 是游戏目录，`reason` 是读不懂的原因，种类加参数（`petalfall-release` 的 `StampProblem`；只描述出了什么错，不照抄文件内容） |
| `update_busy` | 已有更新包正在下载或安装，这时开始下载、立即安装、设置更新通道以及立即切换的三条命令都报它 | 无 |
| `update_superseded` | 检查或下载开始之后更新通道的生效值改过，这次的结果作废、没有落下（见「自更新的清单与下载源」的代号） | 无 |
| `update_source_stale` | 偏好通道的每个端点都给出了验过的清单头，版本却全都低于这台电脑记下的这个通道见过的最高版本 | `{ channel, offered: [{ endpoint, version }], seen }`，前端读 `channel` |
| `instance_clone_blocked` | 复制被预检拦下：执行前重新预检，遇到的第一个问题；什么都没动 | `{ id, blocker }`，`blocker.kind` 取 `not_ready`（带 `reason`：版本 JSON 用不了时与实例列表的 `broken_reason` 同形，只有未完成标记时为 `{ kind: "incomplete", incomplete }`，`incomplete` 与实例列表的同形）、`links`（带 `paths`，相对实例目录）、`insufficient_space`（带 `needed`、`available`，`needed` 已含 256 MiB 余量） |
| `instance_upgrade_blocked` | 升级被拦下：执行前重新判定（不联网），遇到的第一个问题；什么都没动 | `{ id, blocker }`，`blocker.kind` 取 `not_ready`（带 `reason`，同上）、`not_isolated`、`has_dependents`（带 `dependents`）、`external_loader`（带 `name`，加载器显示名）、`current_unknown`（带 `reason`：与 `broken_reason` 同形，或 `{ kind: "loader_version", loader }`、`{ kind: "game_version" }`）、`same_as_current` |
| `upgrade_not_revertible` | 回滚升级的前提不满足（没有升级记录、升级之后游戏版本或加载器又改过、本次更新的 Mod 之后又有改动），或升级记录读不懂 | `{ id, reason }`，`reason` 是一句原因 |
| `update_data_too_new` | 下载并验过签的更新包认得的数据格式号比正在运行的这一版小（不带这个号的旧包按 0 算），装上读不了现有数据；包已丢弃，这一版记进 `updater_info` 的 `refused` | `{ version, channel }` |
| `update_below_floor` | 立即切换的目标低于本包的出厂底线或这台电脑记下的这个通道见过的最高版本，或这个构建读不出出厂底线；不下载（见「自更新的清单与下载源」的立即切换） | 无 |
| `update_switch_target_unsupported` | 立即切换的目标包载荷头没有切换能力位（引导程序不认得 `/CHANNELSWITCH`），包已丢弃，这一版记进 `refused`；本次会话再切换到它时下载前就报 | `{ version, channel }` |
| `foreign_instance_invalid` | 其他启动器的实例或数据读不懂：`instance.cfg`、`mmc-pack.json`、`minecraftinstance.json`、Modrinth App 的库（打不开、认不出库形）、官方启动器的 `launcher_profiles.json` 与版本 JSON，PCL 的 `Setup.ini`、HMCL 的版本设置（见「从其他启动器导入」） | `{ path, reason }`：`path` 是读不懂的那份文件或目录，`reason` 是出了什么错，种类加参数（`ForeignInvalidReason`），不整段照抄文件内容（版本号无效时带上那个版本号） |
| `foreign_instance_unsupported` | 读得懂但导入不了：加载器不支持、缺游戏版本、实例在来源里还没装完、官方启动器的配置文件里已没有这个安装配置、来源游戏文件夹里有与新实例版本文件同名的项；`scan_foreign_folder` 选的文件夹里认不出实例、或选的是 PCL、HMCL 这类启动器的游戏目录（是落樱当前的或已添加的游戏目录时另有原因）也报它 | `{ dir, reason }`：`dir` 是实例文件夹或选的文件夹，`reason` 是种类加参数（`ForeignUnsupportedReason`） |
| `plugin_unavailable` | 此构建不含插件系统（测试版与正式版的官方构建），`plugin_overview` 之外的插件命令都报它 | 无 |
| `plugin_system_disabled` | 插件系统没开，`plugin_overview`、`set_plugin_system` 之外的插件命令都报它 | 无 |
| `plugin_runtime_off` | 维护者的远程开关停用了插件运行时 | 无 |
| `plugin_developer_mode_required` | 旁加载、界面校验、插件日志与重新启用文件夹来源的插件要先开开发者模式 | 无 |
| `plugin_not_found` | 没装这个插件 | `{ id }` |
| `plugin_disabled` | 插件已停用 | `{ id, reason }`，`reason` 是停用原因，用户自己关的为 null |
| `plugin_permission_denied` | 插件没有获得这项权限（含打开不在 `open_url` 授权内的网址） | `{ id, permission }`，`permission` 是权限键 |
| `plugin_package_invalid` | 插件包或已装插件的文件不合规 | `{ reason }` |
| `plugin_signature_invalid` | 插件包、索引或吊销列表的签名验不过 | `{ reason }` |
| `plugin_publisher_changed` | 同一插件换了发布者密钥，拒装 | `{ id }` |
| `plugin_needs_newer_launcher` | 插件要更高的接口级别、本构建不认的实验接口或不认识的贡献种类与权限 | `{ reason }` |
| `plugin_revoked` | 插件已被撤回，恶意撤回的不能重新启用 | `{ id, malicious }` |
| `plugin_call_failed` | 插件调用失败 | `{ id, failure }`，`failure` 取 `timeout`、`memory`、`exception`、`crashed`、`cancelled` |
| `plugin_invalid_view` | 插件给出的界面描述无效 | `{ id, reason }` |
| `plugin_index_unavailable` | 取不到插件索引，也没有缓存 | `{ reason }` |

插件错误的参数无效归 `invalid_argument`，读写与底层失败走门面错误的映射（`io` 等），与别处同一种失败同一个码。

`invalid_argument` 多数是界面传错了参数，属于程序缺陷，其他语言的界面只给笼统的一句。用户填的、选的用不了时，`detail.reason` 写明是哪一种，英文与繁体界面按它取句（`copy/backend-errors` 的两份译表），简体界面照旧显示 `message`。填写规则不合的带 `detail.rule`，实例名、导出与发布的各项用着同名的规则，译表先按 `detail.field` 分开：`name` 是实例名，导出整合包的名称是 `pack_name`，`too_long` 另带上限 `max`。除「更换皮肤」「披风」两节列过的，`reason` 还有：

| `reason` | 什么时候报 | 另带 |
| --- | --- | --- |
| `scale_too_large` | 界面缩放放大后的最小窗口放不进当前屏 | `percent` |
| `bad_auth_server` | 外置登录的服务器地址不是 http 或 https 网址 | `url`，原样的输入 |
| `bad_proxy_host`、`bad_proxy_port` | 代理的主机不是主机名或 IP，端口不在 1 到 65535 之间 | `host`；`port` |
| `proxy_incomplete`、`bad_proxy_address` | 指定代理时缺主机或端口；主机与端口拼不成代理地址 | 无；`url` |
| `java_missing` | 选作默认的 Java 已不在盘上 | `path` |
| `world_missing` | 打开文件夹的存档已不在盘上 | `world` |
| `not_launcher_output` | 要定位的文件不是启动器写出的，或备份目录已不在 | 无 |
| `dest_parent_missing`、`dest_inside_world` | 导出存档的位置：上一级文件夹不在；落在这个存档自己的文件夹里，导出已有的备份时则是落在备份区里 | 无 |
| `plugin_preview_expired`、`plugin_changed` | 插件的安装预览过了保留时间；动手之前这个插件被别的操作改过 | 无；`id` |

前端的 `ipc/errors.ts` 把所有 rejection 统一成 `IpcError`。Tauri 自身产生的纯字符串错误归为 `unknown`。

`download_update` 在两种情况下报 `update_not_available`：还没检查到更新；下载期间又检查了一次、换了版本或已无更新（`message` 写明新旧版本）。后者这次下载的包已丢弃，不会配着新版本的信息在退出时或立即安装时装上旧包，按最新的检查结果重新下载即可。一个下载源失败、要换下一个源之前也先查一次，是后者就不再换源，直接报它。

### 长任务

需要较长时间的命令（新建实例、补全、导入与导出整合包、从其他启动器导入、装 Mod 与资源、把资源另存到文件夹、更新 Mod、装 Java、备份、恢复、导出、导入与复制存档、移动、复制与升级实例、启动游戏）都带一个由前端分配的 `task_id`。启动游戏的 `task_id` 只作为加载阶段的取消句柄使用，不进入前端的下载队列，阶段进度经 `petalfall://launch-phase` 推送。它同时是这一局的会话 id：游戏日志、游戏退出与自动备份三个事件的 `session_id` 就是它，`stop_game(session_id)` 凭它结束这一局（加载中的启动照旧用 `cancel_task` 取消）。开机接回的局没有 `task_id`，会话 id 由后端按 `reattach-<pid>-<进程创建时刻>` 给出，经 `running_game` 交给前端。

按实例名动手的任务命令（新建、补全与重装加载器、导入与导出整合包、从其他启动器导入、装 Mod 与资源、更新 Mod、备份、恢复与导出存档）另带必填的 `game_dir`：前端入队那一刻的游戏目录。任务记录只存实例名，同名实例在别的游戏目录里是另一个实例，切换目录之后重试就会作用到它身上。命令取快照之后、占锁与登记任务之前，用同一份快照按 `same_path` 比对（`commands::tasks::ensure_game_dir`），对不上报 `game_dir_changed`，什么都不动；再取一份快照来比的话，两次之间切换了目录就漏过去。前端重试前已按同一口径比对（`state/tasks.ts` 的 `retryGameDirReason`，`domain/paths.ts` 的 `sameGameDir`），目录对不上或不知道（旧任务日志）的不进「全部重试」与断网恢复的计数，单条重试拒绝并写明发起于哪个目录；后端这道核对兜的是切换与重试撞在一起的窗口。重试「全部更新」前按工程重新对一遍的检查更新（`check_updates`）也带上任务的 `game_dir`，同样先核对再占锁：它按名字查、还会给反查到身份的文件写卷宗，不核对的话排队期间切了目录就读写到新目录里的同名实例，那边没有可更新的时组合任务零项做完、原任务被误记为完成；Mod 页的检查更新不带，查当前目录。移动实例另有 `source`，执行时它已不是当前目录就报 `instance_move_blocked`（拦截项 `source_changed`）；装 Java 与另存资源（`save_resource_file`）与游戏目录无关，不带。移动与同一实例上的一切互斥，移动期间排进来的任务都等在它后面；移动成功时实例已不在发起时的目录里，这些任务一开工就报 `version_not_installed`，切到目标目录又因 `game_dir` 对不上不能重试，所以前端在把移动记为完成的同一次更新里把它们记为取消（`state/tasks.ts` 的 `strandedByMove`，新建与导入不算），随后补一条通知列出它们；移动失败或取消时它们照常开工。同一次更新里，这个实例上已结束的失败与取消任务（连同刚取消的这些）把 `game_dir` 换成目标目录（`followMove`，与改名时迁移任务参数同一个思路），切到目标目录就能照常重试，命令带的也是目标目录；只迁已知发起于源目录的，新建与导入、移动本身（参数自带 `source`）、已完成的与不知道目录的旧记录不迁。移动进行期间（排着的移动也算），挂在这个实例上的失败任务不让重试：单条重试与通知上的重试拒绝并说明，任务行的重试置灰，「全部重试」与断网恢复的计数跳过它们（`retryBlockedReason`，先看原样重试是不是必然同样失败，再看目录，最后看移动），免得排进去又在移动成功时被取消。原样重试必然同样失败的（`retryRepeatsReason`，按错误码认：`modpack_unsafe_path`、`modpack_manifest_missing`、`modpack_unsupported_extension`、`modpack_unsupported_compression`，都只有导入整合包会报，结果只取决于包的字节与实例名，平台的包重新下载后核对过大小与哈希、还是同一份字节；`foreign_instance_unsupported`，任务里只有从其他启动器导入会报，重试按同一份来源引用与实例名重读来源，来源原样时结论相同；整合包就地更新另有十个 `modpack_sync_` 码，见前端的「整合包就地更新」；`modpack_manifest_invalid` 导出也会报、`modpack_corrupt` 读盘的暂时故障也会报，不算）同样不让重试、不进「全部重试」与断网恢复的计数，失败通知不带重试、改带「查看」转去失败筛选（出路写在原因末尾，通知正文最多三行会截掉），实例页的失败说明里重试置灰，发现页的整合包安装面板不给重试，表单与取消后一样放开、改好再「重新安装」；它在哪个目录都成立，排在目录前面，免得玩家照着「请切换回该目录后重试」切回去之后重试仍然点不了。

1. 命令开头调用 `TaskRegistry::register`。同一个 id 已在运行时报 `task_conflict`。
2. 进度通过 `petalfall://core-event` 推送，负载里带 `task_id`，前端的下载队列据此把进度归到对应任务。作为组合任务的一项调用时（见下文），命令另收可选参数 `step`（第几项，从 0 计），原样标在这次调用的每条事件上。新建实例、补全、导入整合包、从其他启动器导入、移动实例、复制实例、升级游戏版本、导出整合包与恢复存档备份另报步骤（`kind: "phase"`）：门面开工时排好整份步骤表，每进一步发一条 `{ plan, index }`，`index` 严格变大。下载池的进度按 100 ms 节流转发（`PROGRESS_EVENT_INTERVAL`，只留最新一份），池用完放下时补发还没转出去的那份、停掉转发（`facade.rs` 的 `ReportingPool`）：放下之后才发的步骤事件、别的池与本地复制的进度都排在它后面。同一个池里前一批的最后一份仍可能晚于下一步的步骤事件才到，它已下完，前端不算进新的一步。装一个实例的几路下载（游戏本体、资源、加载器、Java、整合包的文件）只报一步 `downloads`（「下载所需文件」）、一份进度（`petalfall-core` 的 `download_stage.rs`）：`Petalfall::group_downloads` 交出挂着同一个下载组与子取消令牌的门面快照，几路都用它装配下载池，放下时补发合并进度的最后一份；`DownloadStage` 管这一步何时报、何时算完。每一路开工时 `hold` 一个守卫，第一个守卫报出 `downloads`，之后再有一路开工不再报；几路的守卫要在任何一路开跑之前拿好，先开跑的一路转眼就完的话这一步会提前过去。最后一个守卫放下才算这一步完，组随之 `seal`。下载还在跑时别的步骤（`loader_queue`、`loader_processors`）进来先记着，最后一路放下时只报最近的那一步：步骤表是一步接一步的，这时拖着整个任务的是下载；下载都完了之后进来的步骤当场报。还没有哪一路开工时（`DownloadStage::idle`），嵌在别的任务里的安装据此自己报元数据那一步。一路失败时经 `join_or_stop` 停下另几路，报先出的真错误（见「下载源与下载引擎」）。导出整合包（读取 Mod 文件、向 Modrinth 查询、打包、校验）与恢复存档备份（校验、解压、换上）的表是固定的。从其他启动器导入在准备阶段就读完来源、知道游戏版本与加载器，表开工时就是确切的，不改写：`foreign_read`（读取来源实例、定实例名）、`metadata`、`downloads`（Forge / NeoForge 再加 `loader_queue`、`loader_processors`）、`foreign_copy`（复制来源的游戏文件），开着新实例默认设置时再加 `template`。导入整合包开工时还没读到包（平台整合包要先下载），加载器、有没有远程文件与包内自带的文件都还不知道，先预排一份（读包的各步加上 `downloads` 与 `modpack_overrides`），读完包再把还没走到的步骤改写成确切的：`[modpack_download]`、`modpack_read`、`downloads`、Forge / NeoForge 的 `loader_queue` 与 `loader_processors`、包里有覆盖文件时的 `modpack_overrides`、开着默认设置时的 `template`；没有 `metadata` 一步，清单在下载那一步里与 Mod 同时取，已经走过的步骤不变；改了已经走过的步骤、下标没有变大，都是后端的契约错误，前端直接报错（`state/tasks.ts` 的 `applyTaskPhase`）。前端据此在下载任务页的任务行画两条进度条：上面是按各步权重折出的整体进度（`PHASE_WEIGHT`，只进不退），下面是当前这一步认下的那批进度快照走了多少（`stageProgress`），这一步还没认下批次、或认下的只是一个没声明大小的文件（按文件数算，下完之前只能是 0），就给不出进度（解压本地库、执行加载器安装器、向 Modrinth 查询之类通常全程如此），等过全站加载态的延迟（`lib/loading-gate`）仍给不出就画不定进度；并行通道（下载任务页的卡，窗口在 `regular` 与 `wide` 档时才画，`compact` 档换成一行占用与排队数）、标题栏的下载快览与实例页的横幅只画整体那一条，其中下载快览、实例页横幅与启动胶囊的文字写当前在第几步、在做什么。备份与导出存档、装 Mod、装资源、另存资源、装 Java 只有一段，不报步骤，任务行仍是一条进度条。
3. `cancel_task(taskId)` 触发令牌，命令必须在 1000 ms（`CANCEL_DEADLINE`）内以 `cancelled` 返回。个别不观察令牌的阶段，由 `TaskHandle::run` 在宽限期满后放弃。失败或被放弃的整合包导入由命令层清理半成品（`discard_modpack_import`；从其他启动器导入走同一套，见「从其他启动器导入」），清不清只看这次导入有没有建出实例目录：建目录是原子的一步，成功才置位一个记号（`InstanceDirCreated`），命令层在交出准备结果之前取走一份，导入的 future 被丢弃后仍凭它判断。记号没置位时（建目录之前就失败了；或建的时候撞上已有的目录，包括 8.3 短名、文件系统折叠成同名的写法这类查重认不出的别名，以及查重与建目录之间被别的程序抢先建出的目录）名下的目录、它的未完成标记与配置里对这个名字的引用都不动，占住了名字、查过重都不算数。导入失败时自己会把建出来的目录删掉，删成了就在记号上再记一笔，命令层见到它不再看盘：那之后名下再出现的目录不是这次的（别的命令把实例改名或移到了这个名字的另一种写法下，占住名字的守卫按字面比，挡不住）。记号停在「建了」时（导入的 future 被丢弃，或导入自己没删掉）按名字删，不看未完成标记里记的是哪个任务，标记没来得及写下的也删。不论哪一方删，删之前都先把这次已经下好的远程文件留进重试位（登记在同一个记号上，见「磁盘布局」数据目录 `cache/` 一行），两方各留一次也不会重复：取回与留存在阻塞线程上串行，被丢弃的那一步挪完之前命令层的留存与删除等着；删不掉时把标记落成 `failed` 或 `cancelled`（`settle_modpack_import`），不留 `pending`。这次建的半成品目录已不在（这里删掉了，或导入自己的失败路径删过了）时，命令层趁占住这个名字的守卫还在，在门面上按导入所在的游戏目录去掉配置里对这个名字的引用：那个目录仍是当前目录时去掉侧栏固定、当前选中与固定服务器记住的实例，已切走时只改它收起的固定与选中（`forget_moved_instance`，与移走实例同一个规则）。守卫还占着，别的命令不能用这个名字新建实例，清掉的只会是旧引用；按导入所在的目录清，是因为后端不拦导入途中切换当前目录。去不掉只记日志，返回给前端的仍是导入本身的错误。没建出实例目录就失败的导入不碰任何实例，也不碰配置。
   `pause_task(taskId)` / `resume_task(taskId)` 拨这个任务的暂停开关（见「下载源与下载引擎」的暂停），返回它此刻是否在运行。登记表按 id 记着暂停着的任务（最近 64 个，`PAUSED_MEMORY`）：组合任务逐项调命令、两项之间没有登记，暂停先于登记到达也一样，下一次同 id 登记直接拿到暂停着的开关。挂开关的是下载队列里会下载的命令：新建实例、补全、导入整合包、从其他启动器导入、自托管订阅、整合包的就地更新、回滚与改用整合包的配置、装 Mod 与补装前置、装资源与另存资源、更新 Mod、装 Java 与更新 Java、升级游戏版本；启动游戏（玩家正等着的补文件）与只做本地读写的命令不挂，暂停对它们不起作用。暂停只在本次运行内有效，不进任务日志。
4. 前端任务表通过 `save_task_journal` / `load_task_journal` 整份原子写入 `<数据目录>/tasks.json`。后端不解读任务表本身，只比序号：`save_task_journal` 带从 1 起单调递增的 `seq`，后端在写锁内读盘上那份的序号，不比它大的丢弃（仍返回成功，`seq` 为 0 报 `invalid_argument`），两次几乎同时到达的写入不会让较早的那份盖掉较新的。`load_task_journal` 返回 `{ seq, tasks }`，与写入共用一把锁，前端从读到的序号之后接着编（取它与内存序号的较大者，不倒退）。读回时还在进行的导出任务按落点调一次 `discard_export_leftovers`：进程没了收尾代码跑不到，写到一半的临时文件留在玩家选的目录里，这个命令只删导出自己的命名。没有 `seq` 的旧文件按 0 读；盘上文件损坏或版本不符时其中的序号按 0 处理，前端照常写回覆盖。任务记录里的 `detail` 仍是任务行显示的整句文案；实例改名时只替换其中写实例名的那一段（「<名字>」），字段含义和任务日志的格式版本都不变。不按新名字重新生成，是因为版本号与前置数没有全都留在命令参数里，重启后恢复的任务也没有入队上下文。任务记录另有可缺的 `transferred_bytes`（这一次尝试网络上实际读到的字节，含重传），较早写入的记录没有这一项，读回为 null，完成行不写量；后端不解读这个字段，任务日志的格式版本不变。可缺的 `game_dir` 同理：入队那一刻的游戏目录，较早写入的记录没有它，读回为 null（不知道发起于哪个目录，不拿开机时的目录去补），这样的任务不能重试；旧记录里的移动按 `source` 认发起时的目录。

新的长任务复用现有的任务类别（`app/src/domain/types.ts` 的 `TASK_KINDS`），用新的命令名区分。前端读任务日志时按封闭的取值认类别（`domain/adapt.ts` 的 `taskFromRecord`），读到不认识的类别整份任务日志读不出，加一个类别就要加数据格式号（见「数据格式号」的判断表），所以不为新任务加类别。步骤（`kind: "phase"`）不写进任务日志，可以按需新增。重启后恢复的任务没有入队上下文，前端按命令名从参数推出（`state/store.ts` 的 `metaFromSpec`）：新命令要有自己的分支，不能落进导入整合包（`install_modpack`）的分支，那一支推出的是新建实例的上下文，实例库会为它生出一个占位实例。

复制实例（`clone_instance`）与升级游戏版本（`upgrade_instance`）同样带 `game_dir`，开工前核对。复制的步骤是 `clone_copy`、`clone_commit`；升级是 `upgrade_carry`（带着共用存档转隔离时）、`upgrade_backup`（就地升级且有存档时）、目标版本的安装步骤与 `upgrade_mods`（有要更新或停用的 Mod 时）。两者都不走 `TaskHandle::run`，自己在关键处看令牌：复制在换位提交开始之后不再理会取消，做完才返回；升级取消时先按升级记录退回，再报 `cancelled`。它们是「不为新任务加类别」的例外：前端各有一个类别（`instance_clone`、`instance_upgrade`），写进任务日志时折成旧类别，见「复制实例与升级游戏版本」。

### 实例互斥

凡是会改动实例目录的命令，都要经过 `InstanceLocks` 占住实例，冲突时报 `instance_busy`，`detail.activity` 说明正在进行的操作。锁的键不区分大小写，每份占用还记着它所在的游戏目录（`InstanceLocks::in_dir`，目录按 `same_path` 比）：同名实例在不同游戏目录里互不阻挡，启动与接回按那一局自己的游戏目录占，所以另一个目录里接回的那一局不挡当前目录的同名实例；移动另外以同一个名字占住目标目录。还没交出游戏目录的调用方（Mod、发现页、整合包导入、游玩历史）经不带目录的方法占，与每个目录里的同名实例都相交，行为同以前。

| 活动 | 持有者 | 兼容 |
| --- | --- | --- |
| `installing` | 新建实例、导入整合包、从其他启动器导入（实例名确定后、建目录前就占住，直到半成品清理完） | 互斥 |
| `repairing` | 补全实例 | 互斥 |
| `renaming` / `deleting` | 改名（新旧两个名字都占）、删除、清理依赖版本（`delete_hidden_version`，占被清理的那个版本） | 互斥 |
| `moving` | 移到其他游戏目录（`move_instance`），继承链上的基底一并以只读的 `inherited` 占住：只读它们的版本 JSON 与客户端 jar 补到目标里，所以基底自己的游戏在 `running` 时也能移，基底还在 `launching`（启动可能重下客户端 jar）时不行；移动期间基底的删除、改名、补全、移动与启动照样被拒 | 互斥 |
| `cloning` | 复制实例（`clone_instance`）：整份读实例目录，新名字另以 `installing` 占住（与源同键时由名字校验报错，不另占）；不占基底 | 只与另一份 `cloning`、`inherited` 兼容 |
| `upgrading` | 升级游戏版本（`upgrade_instance`）与回滚升级（`revert_instance_upgrade`）：重写版本 JSON、客户端 jar 与 Mod；只占实例本身，不占基底 | 互斥 |
| `launching` -> `running` | 启动命令（Quick Play 直达同样走 `launch_game`），从启动一直持有到游戏退出 | 只与 `modifying` 兼容 |
| `backing_up` | 备份、导出、恢复、导入存档，存档改名与移到回收站，复制存档（源与目标两个实例都占）（都不占基底，基底的删除、改名由依赖检查挡着）；开着自动备份时，游戏退出后由启动命令把 `running` 转成它，基底当即放开（备份只读实例自己的版本 JSON、设置与存档，不碰基底的目录），备份做完才放开实例 | 只与 `modifying`、`inherited` 兼容 |
| `modifying` | 装、删、启停、更新、回滚 Mod，批量启停、添加本地 Mod、更新检查设置，装资源包、光影、数据包与地图，添加、移除与启停存档里的数据包，写实例设置，检查 Mod 更新（会回写卷宗），打开文件夹时创建缺失的工作子目录，导出整合包，导出或删除来自这个实例的存档备份，把实例存为新实例的默认设置，把游戏设置应用到其他实例（来源与每个目标都占）、恢复应用前的游戏设置，写入 PCL、HMCL 的版本设置（逐个实例占） | 与自身、`launching`、`running`、`backing_up`、`inherited` 兼容 |
| `inherited` | 继承链上的基底版本：别的实例启动到游戏退出（之后的自动备份不再占）、补全、移到其他游戏目录、导入整合包与从其他启动器导入期间（导入时占将要继承的原版与要写的加载器自然版本目录），以那个实例的名义占住 | 与 `backing_up`、`modifying`、`cloning` 及别的 `inherited` 兼容，与基底自己的 `launching`、`running` 互斥：游戏映射着 natives，补全或导入要重写它们时会中途报 IO 错误，提前报 `instance_busy` 比让任务半路失败好 |

写成集合就是五条：`modifying` 与 `{modifying, launching, running, backing_up, inherited}` 兼容；`inherited` 与 `{modifying, backing_up, inherited, cloning}` 兼容，移动占的只读 `inherited` 另与基底自己的 `running` 兼容；`backing_up` 与 `{modifying, inherited}` 兼容；`cloning` 与 `{cloning, inherited}` 兼容（基底占用只在启动、补全、导入时写 natives 与客户端 jar，natives 不随复制，客户端 jar 写到一半时副本启动会照常核对并补下）；`launching`、`running` 只与 `modifying` 兼容；`installing`、`repairing`、`renaming`、`deleting`、`moving`、`upgrading` 与一切互斥。这张表在后端（`InstanceActivity::compatible_with`）、前端的禁用判断（`domain/instance-locks.ts` 的 `instanceLocks`）与模拟后端（`ipc/mock/handlers/instances.ts` 的 `compatible`）三处保持一致。

游戏运行时仍然可以改动 Mod。被游戏占用的文件由门面在动手前检测，检测到时报 `mod_file_busy`。`list_instances` 返回的 `activity` 就来自这张表，前端刷新之后也能据此知道哪个实例正在安装；几件事并行时按 `report_rank` 报排在最前的那件：实例自己的事 0，`modifying` 1，`inherited` 2。

`instance_busy` 的冲突优先级与列表一致：一次占用与几份占用都冲突时，报不兼容的那几份里排在最前的，不随哪份占用先到而变（`InstanceLocks::hold`）。所以基底自己在备份时，被拒的删除报 `backing_up`，不说成「正在被别的实例使用」。实例列表与删除预览经 `InstanceLocks::occupancy` 在同一次查表里取出 `activity` 与 `used_by`，分两次查的话，中间别的命令占上或放开基底，就会报出 `inherited` 却没有 `used_by` 这类对不上的一对。`used_by` 非空时 `activity` 不一定是 `inherited`：基底自己可能正在备份或改动，界面不能这样假设。

备份、导出与恢复存档只碰 saves 下的一个存档与游戏目录里的备份区，和 Mod 改动、基底占用都不相交，所以兼容；游戏开着时存档随时在写，所以与启动、运行互斥。恢复开始换存档之后不再响应取消，换完才返回，结果按实际报；解压阶段仍在时限内响应取消。

导出整合包对外是 `modifying`，没勾存档时不碰 saves，与运行、备份都兼容。勾了存档时要等存档安定下来：实例在启动、运行或报着 `backing_up` 时导出报 `instance_busy`（备份与恢复都是 `backing_up`，分不清只读与替换，一律等）；导出记下「存档正被读走」（`InstanceLocks::read_saves`），恢复与启动在读完之前报 `instance_busy`（`activity` 为 `modifying`，正文写明在导出），只读存档的备份与导出存档不受影响。前端在启动、运行与备份时只禁用导出弹窗里的存档这一项并写明原因（`exportSavesReason`），其余内容照常导出；共用存档时别的实例挡住要看隔离，仍由后端报。

装数据包与地图同样对外是 `modifying`，但往 `saves` 里写（数据包写进 `saves/<存档>/datapacks`，地图添一个新存档），和备份、恢复、读存档的导出都相交。它记下「存档正被写」（`InstanceLocks::write_saves`）：实例报着 `backing_up` 或存档正被读进整合包时报 `instance_busy`，备份、恢复、导出存档与带存档的导出整合包在写完之前报 `instance_busy`（`activity` 为 `modifying`，正文写明在装数据包或地图）。游戏退出后的自动备份不看这份记录，撞上时那个存档记为备份失败，下一次再备。这些记录两边都先写自己的再查对方，同时发起时至少挡下一方。

不隔离的实例共用游戏目录的 saves，实例锁只管自己这个实例，所以这些检查还要看共用同一份存档的别的实例：别的实例正开着游戏时备份、导出或恢复这份存档，或者带存档导出整合包；别的实例占着 `backing_up` 时启动、带存档导出整合包、装数据包或地图；别的实例正把存档读进整合包时恢复或启动；别的实例正在装数据包或地图时备份、导出或恢复，都报 `instance_busy`，`detail.id` 指向挡路的那个实例。

装资源包、光影、数据包虽然对外是 `modifying`，要换掉旧文件时却得等游戏关掉：开着的游戏占着启用中的包，又会按内存里的状态重写 `options.txt` 与光影设置，换了也留不住。这时本实例，或与它一样不隔离、共用工作目录的实例在启动、运行中就报 `instance_busy`（`commands/instances.rs` 的 `ensure_game_closed`，下载前与换文件前各查一次），文件与设置都不动；只新增文件时照旧不受游戏限制。前端在安装目标里提前把运行中的实例标成不可用并写明原因（`pages/discover/verdict.ts` 的 `heldByGame`），共用工作目录的别的实例挡住仍由后端报。实例页「资源」标签的启停、排序、切换光影与移除同样先查 `ensure_game_closed`，从本地添加只新增文件，不查。

前端的 `instanceLocks(busy, installing, modifying, usedBy, backingUp, baseBusy, moving, cloning)` 八个参数都必填，按这个顺序给出禁用原因：运行 > 安装中（删除除外）> 移到其他游戏目录（`moving`）> 复制（`cloning`，排着的复制任务也算）> 本实例的活动（备份优先于改动）> 被别的实例当作基底 > 依赖的实例正忙（`baseBusy`）。最后一项只进补全、移动与启动的锁（补全、重新安装加载器、移动与启动要占基底，改名、删除与 Mod 操作都不碰基底），排在最后是因为后端先占实例自己、再占基底，报的顺序也是这样。启动经 `reserve_launch` 同样以 `inherited` 占住基底，`baseBusy` 非空时（基底在安装、补全、改名、删除、启动、运行或移动）启动必被后端报 `instance_busy`（`detail.id` 是那个基底），所以启动锁也看它：基底自己在跑时，以它为基底的实例的启动键提前禁用并写明是哪个实例在忙。备份与改动都不挡 Mod 操作，只挡改名、补全、移动、删除。被别的实例当作基底另外挡启动：返回值里的 `launch` 只有 `moving`、`cloning`、被当作基底与依赖的实例正忙（`base_busy`）四种原因会让它非空，按这个次序取，存档正忙另由 `savesBusy` 判定。前端的 `usedBy` 只来自 `list_instances`，而占用只有后端知道，所以任务开工后要主动重扫：启动在第一条 `petalfall://launch-phase` 阶段事件到达时重扫一回（下载进度也走这个事件，一次启动只扫一回）；补全与导入整合包的每条阶段事件都重扫一回（导入下载整合包的那几条阶段早于占住基底，只扫第一条会漏）；任务结束、启动被拒或取消时经 `rescanHeld` 再读一遍，把放开的占用读回来。`base_busy`（见下文）随基底启动、结束时已有的 `list_instances` 重扫更新，不另加刷新。

基底占用只经 `InstanceLocks::acquire_with_bases` 与 `acquire_with_chain` 建立，`acquire` 不收 `inherited`。两者都先占实例自己、再依次占基底，与实例同名或彼此只差大小写的只占一次，任何一处冲突时已占到的一并放开，得到的 `ChainGuard` 把实例自己与基底的占用一起持有、一起放开。`acquire_with_chain` 给基底要读盘才知道的场合用（启动的 `reserve_launch`、接回游戏的 `hold_reattached`、`repair_instance`、`move_instance`）：占住实例自己之后才读继承链：`repair_instance`（连同重新安装加载器）读 `Petalfall::repair_chain`，其余读 `Petalfall::inheritance_chain`（只沿链读各环的版本 JSON；断在哪一环就停在那里，原因交给启动与补全照原有失败码报出；两者唯一的差别是实例自己的版本 JSON 读盘出错时，`repair_chain` 在这一步就以不可补全结束，报 `instance_failed`，原因与列表上的同一句（见「实例补全」），`inheritance_chain` 照实报读盘错误；移动的预检要合并出完整的版本 JSON，自己沿链再读一遍，缺环、版本 JSON 坏了或成环报 `version_json_invalid`，超过 16 层报 `instance_failed`，原件不动）。实例正被安装、补全、改名、删除或移走时它的版本 JSON 可能正被替换或挪走，先读的话报出来的会是读文件的错误，而不是 `instance_busy`。接回游戏时记录里的游戏目录不是当前目录、读继承链报错（读文件本身出错、id 不能拼进路径），或连同基底占不住，就只占实例自己。导入整合包时实例的版本 JSON 还没写出来，用 `acquire_with_bases` 占 `PreparedModpack::natural_versions()` 给出的原版与加载器自然版本（id 由 `LoaderChoice::natural_version_id` 按各加载器写法提前算出，早期 Forge 的 legacy 安装器可能算不中，那时占的名字不对应任何目录，无碍）。基底被占时对它的启动、删除、改名、补全、移动报 `instance_busy`，正文为「实例 <id> 正在被实例 <使用者> 使用，请稍后重试」，`detail` 为 `{ id, activity: "inherited", used_by }`；其余活动的 `detail` 不带 `used_by`。实例列表与删除预览的 `used_by` 给出正以它为基底的实例（几个时取最早占到的那个，与报错的是同一个），前端据此提前禁用启动、改名、补全、移动、删除并写明是谁在用。依赖版本记录里的基底（见下文 `hide_base_versions`）不列在实例库里，占用照算，只是实例库里没有地方显示这条提示；设置页的依赖版本卡（见下文）只标正在使用，不写是谁在用。反方向同样互斥：基底自己启动或运行时，补全或移动它上面的实例、导入以它为基底的整合包也报 `instance_busy`，`detail` 为 `{ id: 基底, activity }`（`activity` 取 `launching` 或 `running`），导入在建目录之前就被拒；导入要写的加载器版本自己正在运行时同样被拒，`detail.id` 是那个加载器版本。基底与以它为基底的实例同开由这张表本身挡住（`inherited` 与 `launching`、`running` 不兼容），与同时跑几局无关；以同一个基底启动的两个实例都以 `inherited` 占它，彼此兼容，可以同开，它们共用的 natives 目录由启动时只判不写的检查兜住（见「安装、补全与启动的约定」）；移动只读基底的版本 JSON 与客户端 jar，被挡是因为它同样以 `inherited` 占基底。新建实例是合并后的自包含版本 JSON（不继承原版），不占基底。

`used_by` 只说谁在以这个实例为基底；基底自己在运行时，它上面那个实例的 `used_by` 是空的，界面反查不出补全这个实例会撞上谁，所以实例列表另带 `InstanceDto.base_busy`：继承链上第一个此刻容不下基底占用的基底与它的活动，形状同这时 `instance_busy` 的 `detail`（`{ id, activity }`）；版本 JSON 用不了的实例读不出链，补全与移动也不占基底，为 null。判定入口是 `InstanceLocks::blocking_base`，与占用共用 `compatible_with` 这张表，所以基底被补全、改名时也算，不只是运行；补全、重新安装加载器与移动沿继承链依次占基底时停在它上面报 `instance_busy`，报的就是这一份，前端补全与移动的锁都据它提前禁用。链由核心的列表按这次扫描结果算（`ReadyVersion::bases`，除实例自己以外的版本 id，由近及远），口径同 `Petalfall::inheritance_chain`：不分大小写判环，断在哪一环就停在哪一环，那一环的 id 也收进结果；列表走的是热路径，不为每个实例再逐个读版本 JSON。

`set_activity` 不重新检查冲突，只用于转向兼容集合不比原来窄的事，这时不会新出冲突：进程起来后 `launching` 转 `running`（集合相同），游戏退出后 `running` 转 `backing_up`（集合变宽）。`ChainGuard::set_activity` 只改实例自己那一份。转备份改走 `ChainGuard::into_backup`：实例自己原地转成 `backing_up`，基底的 `inherited` 当即放开；自动备份只读实例自己的版本 JSON、设置与存档，基底留到备份做完的话，这段时间里基底启动不了。

清理不再使用的库文件与资源文件（`clean_unused_files`）不占某个实例，而是经 `ScopedLocks::sweep` 占住整个游戏目录，得到的 `SweepGuard` 丢弃即放开。占的时候这个目录里有 `modifying`、`backing_up` 以外的占用（安装、补全、改名、删除、启动、运行、移动、复制、升级，以及以它们的名义占着的 `inherited`）就报 `instance_busy`，挑哪一份同上面的冲突优先级；已有一次清理在做时报 `game_dir_cleaning`。占住期间，同一目录里新来的这类占用（`InstanceLocks::hold`，含 `acquire_with_bases`、`acquire_with_chain`）一律报 `game_dir_cleaning`，不带 detail，什么都没占下；`modifying` 与 `backing_up` 只碰实例目录与存档，不写共用的库文件与资源文件，也不改 `versions/` 下有哪些版本、版本 JSON 写着什么，照常放行。别的游戏目录不受影响，不带目录的占用与每个目录相交。前端另在有游戏在加载或运行、或有排队与进行中的任务会碰共用文件与版本目录时禁用「清理」（`unusedCleanupBusy`）：装、更新 Mod 与资源，导出与发布整合包，存档任务，以及与游戏目录无关的 Java 下载与另存为不算，与这里放行的占用同一口径。更改与切换游戏目录的各个入口（设置页的「更改」与「切换」、实例库的目录选择与空状态、主页、移动完成的通知、快捷方式启动时的切换）都按有游戏在加载或运行、或有排队与进行中的任务要读写游戏目录（`gameDirInUse`），Java 下载与另存为不挡。

`launch_game` 的占用顺序：先等开机接回做完（`REATTACH_WAIT`，最多等 5 秒，到点报 `busy`，`detail.reason` 为 `reattaching`，不登记任务），再取快照，再 `reserve_launch`（先以这次的 `task_id` 在会话表 `GameSessions` 里登记一局加载中的，再 `acquire_with_chain`：占住实例自己之后先过游戏目录的数据格式关卡，过了才读继承链，读到的链同时定下链根，链为空时链根是实例自己），然后解析工作目录（`Petalfall::resolve_launch_working_dir`，要读实例设置与版本 JSON，所以排在数据格式关卡之后；继承链读到断处就停、不报错，版本 JSON 不在或写坏时这里是第一处失败，报的码与 core 启动读继承链时相同：不在报 `version_not_installed`，写坏报 `version_broken`，不走 `resolve_working_dir` 报实例列表口径的 `instance_failed`）并登记到会话表（`SessionReservation::bind_working_dir`），登记链根的 natives 目录（`set_natives_dir`，路径取门面的 `natives_dir_for`），再 `ensure_saves_free_for_launch`（先 `ensure_shared_worlds_settled`，再查存档有没有正被读进整合包），最后登记任务。调 core 之前取出此刻已跑起来的别的局（`GameSessions::others`：不含加载中的与这一局自己，按开局先后，带各局的最大堆与 natives 目录），连同解析好的隔离结果一起交进 `LaunchRequest`（`others`、`resolved_isolation`；命令行不经会话表，两项传空，第 2 阶段照旧自己解析）。工作目录在占住实例之后解析，core 第 2 阶段照用这一份、不再自己解析：加载期间实例设置可以改（改动与启动兼容），两处各解析一次会对不上，而工作目录互斥按的是登记进表的这一份。

会话表取代了原先只装一局的占用槽，加载中与运行中的局都在表里。准入规则：

- 不设局数上限：`SESSION_LIMIT` 为 `None`。参数保留，退回单开只把它改回 `Some(1)`，落盘与 IPC 都不用跟着退，第二局以 `busy`（`reason` 为 `limit`）被拒。
- 同一时刻只放一局加载：另一局正在加载时报 `busy`（`reason` 为 `loading`），与游戏目录无关。两局同时走加载阶段会争同一批文件的下载。
- 两局不能用同一个工作目录：同一游戏目录里两个不隔离的实例（工作目录都是游戏目录）不能同开，它们会写同一份存档、配置与日志。`bind_working_dir` 与表里登记过工作目录的各局（加载中、运行中、接回的）逐个按 `same_path` 比，撞上报 `busy`（`reason` 为 `working_dir`，`version_id` 是按登记先后第一个占着它的那一局），这一局的预留与实例、基底的占用随返回值一起放开，被拒的实例当即可以改名、补全。
- 同一实例不能同开，基底与以它为基底的实例互斥：都由上面的实例锁表报 `instance_busy`，会话表不另判。只放一局时会话表先拦下第二局，这两条走不到；不设上限之后才真正由锁表报出。
- 以同一个基底启动的两个加载器实例可以同开：natives 戳记一致时照常沿用，要重写时在动文件之前报 `natives_in_use`（见「安装、补全与启动的约定」）。
- 两局用同一个微软或外置账户时后端不挡，只由前端在启动前确认一次（见「装配与状态」的启动会话）。
- 开机接回的局直接记为运行中（`adopt`），不经以上任何一条：游戏已经在跑，拒收也停不下它。它照样登记工作目录（取自接回记录）、natives 目录（读得出继承链时按链根算，读不出为空）与最大堆，之后的启动按它们判。

进程起来后在表锁里定这一局的接回记录写在旧位置还是 `running-games/`（`claim_record_slot`，见「数据目录」），写下记录，再把这一局转为运行中（`occupy`，工作目录与生效的最大堆随运行快照一起登记，之后的启动按在跑各局的最大堆之和给内存合计提醒，见「崩溃诊断与启动提醒」）。先等接回再进表：接回的局还没登记时，点同一个实例的启动会先占住实例锁，接回随之占不住、记录留着，新一局又把旧位置的记录盖掉，同一实例就有两个进程、其中一个界面看不见。不隔离的实例先占住自己再查别的实例有没有在备份共用存档，查完之后别的实例再想备份，会被会话表那一侧的 `ensure_shared_world_free` 挡住：它遍历会话表里的各局（含加载中的），跳过自己，也跳过启动时游戏目录不是当前目录的局，任一共用这份存档的局在加载或运行就报 `instance_busy`。

`list_instances` 只有 `versions/` 目录本身读不出才整体失败；单个实例的附属文件（设置、未完成标记、整合包信息、崩溃记录、游玩记录）、工作目录、实例目录、版本 JSON 读不出都只标在该实例上，一个实例不该让整张列表打不开。`InstanceDto` 为此带原因字段（`play_error`、`dir_error`、`modpack_error`、`settings_error`、`last_crash_error` 都是 `FailureReason`，种类加参数），界面据此写「无法读取」而不是 0 或空：

- `play_error`：`playtime.json` 读不懂（解析失败、格式版本比本版本新）时，每个实例都带它，`playtime_min`（可空）与 `last_played_at` 为 null；文件修好后下一次列表恢复。没玩过仍是 `playtime_min` 为 0。
- `dir_error`：实例目录读不出时 `created_at` 为 null；工作目录读不出（`mods/`、`saves/`、`resourcepacks/` 打不开）时 `mod_count`、`world_count`、`resource_pack_count`、`isolated` 为 null。原因同时写 warn 日志。
- 版本发现：`discover_versions` 把单个版本 JSON 的 IO 故障（被占用、没有权限）记成 `BrokenReason::Unreadable`，实例在列表里是损坏项，界面写「无法读取版本 JSON：…」；`probe_version`、`discover_version` 要回答的就是那一个版本，仍向上报错。连带口径：改名、删除判依赖时看不到读不出的实例，与 JSON 损坏的实例相同。损坏的原因 `broken_reason` 是种类加参数：`missing_json`、`parse`（带 `message`、`cause`）、`unreadable`（带 `message`、`path`、`cause`）；`message` 是中文原文，`cause` 是系统或解析器给的那一层。损坏项另带 `unrepairable`，说补全为什么会被拒绝（见「实例补全」），修得好的损坏项与 `ready` 的实例为 null；只有损坏项才为它多读一次安装记录，完好的实例不多读。它的 `kind` 取 `modpack`（未完成标记是 `modpack`，整合包没有导入完，先于其余几种）、`unreadable`（版本 JSON 读盘出错，不论标记是不是 `install`、有没有安装记录；文件可能完好，放开占用或修好权限后重新扫描就恢复）、`no_record`（版本 JSON 缺失或损坏，又没有安装记录可照着重装；带 `rename_to`，目录里有一份名字对不上的版本 JSON、改个名就认得出来时是要改成的名字，否则为 null）、`unknown_loader`（记录里的加载器这一版认不出来；带 `source`，取 `marker` 或 `record`，与 `loader`，界面上的出路与 `no_record` 相同）。判断都在核心的 `instance_install::Unrepairable`，前端只按种类与改名目标分支。未完成标记读不出来时 `incomplete.error` 的 `code` 为 `marker_unreadable`，`detail` 带 `path` 与 `cause`。这几处的句子由前端按界面语言写（`copy/instance-state.ts`），简体与后端的中文原文逐字相同，后者用在错误消息、日志与诊断包里。

`list_instances` 与 `match_instances` 不列玩家没建过的依赖版本目录（`hide_base_versions`）：安装器把加载器装在自己的版本目录里（`neoforge-21.1.265`），整合包导入也会落下原版与加载器的版本目录，这些层玩家没建过，列出来就像凭空多了一个实例。两种目录算这一类：一是依赖版本记录里的，记录是游戏目录元数据区的 `.petalfall/base-versions.json`（内容 `{"versions": [...]}`，见「磁盘布局」），没人用了也算；二是记录之外的加载器版本：继承着别的版本、目录名里带着加载器的版本号、又被别的版本继承；没有实例继承它的照常列出（别的启动器的游戏目录里，这样的目录就是玩家在玩的版本）。两种都要求目录上没有实例痕迹：没有 `.petalfall` 元数据目录，也没有 `mods`、`saves` 里的本地数据（与隔离判定的强制隔离同一口径），记录里的名字日后被玩家拿来建了实例就不再隐藏。这只改这一次的扫描结果：目录不删，继承链、依赖检查、实例占用与重名检查都照常看得到它。依赖检查里面向玩家的几处只拦要玩家先处理的继承者（`blocking_dependents`）：改名、删除与它的预览、移到别的游戏目录之前，与导入整合包要换掉一个版本之前，依赖版本记录里、没有实例痕迹的目录不算，只要挂在它下面的各层也都是这样的目录。玩家在实例库里找不到它们，算上的话就成了挪不开的拦路项（导入过带加载器的整合包之后，原版那个实例就再也改不了名、删不掉）；也没有实例靠它们运行：导入出的实例各有一份版本 JSON 的副本，移动实例带过来的基底在那个实例走了之后没人用。它们继承的版本改名、删掉或移走之后悬空着，下次导入用到时原版与加载器都重新装上。下面挂着玩家的版本的、被当实例玩过的照算，记录或痕迹读不出来时也照算；这样的继承者自己可能不列在实例库里，报错点了它的名，要先处理挂在它下面的版本。

写这份记录的有两处：导入整合包（从其他启动器导入共用这一段，`install_instance_base`）与移动实例。导入先记后装：安装之前把这次新落下的原版与加载器版本目录记上（盘上已有的不记，目录名不分大小写），下载途中的目录不露出来，装到一半被杀、导入被放弃时也没有人再来补记；安装结束后成败都核对一遍，收回这次记上、目录却没落下的（装失败，或早期 Forge 的 legacy 安装器没按算出的 id 落目录），成功后再按安装结果里的实际 id 补记。移动实例把这次带过去、目标里原本没有的基底版本记进目标游戏目录的记录（`instance_move.rs` 的 `copy_dependencies`），同样先记后复制，复制到一半时它们也不会被当成实例列出来；移动被放弃时从目标的记录里收回没落下的，提交后的收尾再从目标的记录里去掉实例自己的名字（那边陈旧的同名记录会把移过去的实例藏起来）。记录只管启动器落下的目录：缺版本 JSON 的记录目录一样隐藏（导入下载途中和进程被杀后都是这个样子）。记录读不出来时只有记录这一条不生效，记 warn，上面第二种照旧判；读不出实例痕迹的目录照常列出，同样记 warn；改写记录时读不懂的旧内容作废重记，记录只管显示与能不能清理，不让导入失败。实例的 Java 与直达方式先算完再隐藏，隐藏的加载器版本可能正是继承链上的一环。

设置页「存储与目录」分区的依赖版本卡列出这些目录，并让玩家把启动器自己落下、没有实例在用的那批移至回收站。`list_hidden_versions` 列的与实例库藏掉的是同一批：两边共用 `hidden_base_version_ids` 这一份判定（`hide_base_versions` 拿它从扫描结果里去掉），两种都列，按 id 不分大小写升序；先以「使用」方式核对游戏目录的数据格式记号，游戏目录不存在时为空列表。每项带原版号与加载器（版本 JSON 缺失或用不了时 `broken` 为 true，这两项为空）、`size_bytes`（只计 `versions/<id>` 这一个文件夹，口径同 `dir_footprint`，不含共用的 `libraries/` 与 `assets/`；算不出来时整张列表照实报错）、`recorded`（在依赖版本记录里）、`used_by`、`removable` 与 `activity`。`used_by` 只给显示用：从这个 id 沿 `inheritsFrom` 往下走整棵子树（不分大小写判环），收集不在隐藏集合里的版本，也就是实例库里看得见、靠它运行的实例，隔着隐藏的版本间接继承的也算。`removable` 是 `recorded` 且 `blocking_dependents` 为空：只有记录里的才可清理，隐藏集合里的记录项已经保证目录上没有实例痕迹；第二种（记录之外的加载器版本，多是别的启动器装的）只列不删。记录读不出来时与隐藏判定一样按空记录算、记 warn，这时记录里的目录照常列在实例库，卡上只剩第二种，都不可清理。`activity` 由命令层在同一个游戏目录的占用表上取（`InstanceLocks::in_dir(..).occupancy(id)` 的第一项），含义同实例列表的 `activity`：正被导入、启动、补全或移动当作基底占着的版本，卡上标「正在使用」。前端的清理名单只收 `removable` 且 `activity` 为空的，按名单顺序逐个调 `delete_hidden_version`，遇到第一个失败就停、后面的不再调，结束后重读列表。

`delete_hidden_version(id)` 一次清理一个版本，出参 `{ existed }`。命令层先校验 id（拼不进路径报 `invalid_argument`，`detail.reason` 为 `unsafe_id`，占用表里不留行），再在当前游戏目录里以 `deleting` 占住这个版本：`deleting` 与一切互斥，此刻以 `inherited` 占着它的导入、启动、补全与移动都会让清理报 `instance_busy`，占住之后它们也进不来。占住之后门面（`Petalfall::delete_hidden_version_files`）先以「使用」方式核对数据格式记号，再重判一遍：`versions/<id>` 不在时只从记录里去掉这个名字，`existed` 为 false；不是目录、不在记录里、目录上有实例痕迹报 `invalid_argument`（`CoreError::NotHiddenVersion`，`detail` 为 `{ field: "id", reason: "not_hidden_version", id }`），什么都不动；记录读不出来照实报错，不删，确认不了是启动器落下的；有要玩家先处理的继承者报 `instance_has_dependents`（`detail` 为 `{ id, dependents }`，口径同删除实例的 `ensure_no_dependents`），所以命令层要经 `instance_error` 映射，否则会落成 `instance_failed`。都过了才把目录交给 `Disposer`（生产是系统回收站，与删除实例同一机制，可以从回收站还原；移不进回收站报 `instance_failed`，`detail` 带 `path` 与 `reason`），再从记录里去掉这个名字（`forget_departed_base_version`，去不掉只记 warn，目录已经移走，不让清理报失败），`existed` 为 true。成功后命令层调 `textures::refresh_on_success` 重选原版材质源：被清理的可能正是材质源取用客户端 jar 的那个原版。从回收站还原的目录已不在记录里，会作为普通版本列在实例库里；清理掉的原版与加载器版本，下次导入用到它们的整合包时重新下载。

设置页「存储与目录」分区的磁盘占用卡统计当前游戏目录与数据目录各占多少，并清理没有任何版本在用的库文件与资源文件。`disk_usage` 只读、不占锁，先以「使用」方式核对数据格式记号，游戏目录不存在时游戏目录各项为 0。游戏目录按顶层的项归类：`versions/` 下的版本文件夹按 `hidden_base_version_ids` 分成实例（各算各的，按占用从大到小）与依赖版本，`libraries/`、`assets/` 各计一项，元数据区里的 `backups/` 计入存档备份、`modpacks/`（整合包重试位）计入缓存，其余都算其他文件（不隔离的实例共用的存档与 Mod 在这里）。数据目录里的 `runtime/` 与 `runtime-update/` 计入 Java，`cache/` 计入缓存；设了缓存目录时再加上那里的 `modpacks/` 与 `meta/`，那个文件夹里别的文件不算。玩家认领的受限文件（这两处的 `modpacks/claims/`）与手动下载的原版材质（`cache/vanilla-art/.download-cache/`）不计入缓存，清理缓存时也留着：落樱不会自己重新下载它们，清掉就得再手动下一次。字节数的口径同 `dir_footprint`，不顺着符号链接与目录联接走；`libraries/` 与 `assets/` 以外硬链接到同一份内容的几个文件只计一次，资源库共享池里有的计入其他文件，只在实例之间共用的计入名字在前的那个。

「在用」与启动、补全、移动实例算文件是同一份规则：`versions/` 下每个读得出版本 JSON 的版本都算，不论实例库列不列它、是不是别的启动器装的，以目录联接或符号链接放进来、指向文件夹的版本也算（实例库不列它们，`discover_versions` 不扫，另经 `discover_linked_versions` 读）；经继承链合并、换掉有问题的库之后，`shared_files` 列出它的库文件（含本平台的 natives）、日志配置、资源索引与索引里的对象（索引 id 取 `assetIndex`，只写了 `assets` 的旧式版本 JSON 取 `assets`，与启动时传 `--assetIndex` 同一规则），加载器处理器产物所在的库目录整目录算在用，旧版资源展开的 `assets/virtual/<索引 id>` 跟着资源索引算。比较时路径各段转小写。有版本的 JSON 读不出来或解析不了（`BrokenReason::Parse`、`Unreadable`），或读得出却合并不了、资源索引读不懂、库路径不安全，就推不出它要什么：统计里可清理的为 null，`unresolved` 列出这些版本（`reason` 为 `version_json`、`missing_parent` 或 `files`，`missing_parent` 是继承链上有版本不在 `versions/` 里，多半是依赖版本的父版本已被删除；`kind` 为 `instance`、`base_version`、`base_version_in_use` 或 `linked`，说它是实例库列出的实例、依赖版本卡列出并清理得了的依赖版本（判据同卡上的 `removable`）、依赖版本卡列出却清理不了的依赖版本（不在依赖版本记录里，或有要玩家先处理的继承者；判谁继承着它时同依赖版本卡，不算联接进来的版本），还是以目录联接或符号链接放进来、两处都不列的版本，界面据此指向实例库、依赖版本卡、实例库里继承它的实例或 `versions` 文件夹），清理什么都不删、交回同样的名单。没有版本 JSON 的目录不声明任何文件，不拦；目录名不能安全拼进路径（`is_safe_instance_id` 不收，如以点或空格结尾）的版本不按名字读继承链，只按扫描读到的它自己的版本 JSON 算，也不拦。清理范围只有 `libraries/` 与 `assets/` 下的 `objects`、`indexes`、`log_configs`、`virtual`，游戏自己写在 `assets/` 下的（如 `skins/`）不碰；目录联接与符号链接不顺着走、也不删。反过来，别的游戏目录把自己的 `libraries/`、`assets/` 联接到这里时，那边的版本用到哪些文件从这里查不出，确认框写明这些文件同样会被删除。

`clean_unused_files` 先在当前游戏目录上占住整张占用表（`ScopedLocks::sweep`，见「实例互斥」），门面再以「使用」方式核对数据格式记号、按此刻的盘面重算一遍，不沿用统计时的结果。文件直接删除，不移至回收站：这些文件都能重新下载，数量常常上万，逐个交给回收站要很久，超过回收站容量时系统也会直接删除。已经不在的跳过；删不掉的（多半正被别的程序占用）计入 `failed_files` 并记 warn（只逐条记前 10 个），其余照删；删空的目录逐层往上删到清理范围的根为止。出参 `{ deleted_files, deleted_bytes, failed_files, unresolved }`，前端结束后重新统计。

`clean_launcher_cache` 清理磁盘占用卡统计的缓存，范围与统计一致：数据目录的 `cache/`，设了缓存目录时那里的 `modpacks/` 与 `meta/`，以及当前游戏目录元数据区里的 `modpacks/`；缓存根目录、认领到的受限文件（`modpacks/claims/`）与手动下载的原版材质（`vanilla-art/.download-cache/`）留着，后两样落樱不会自己重新下载，统计时也不算。占用同 `clean_unused_files`。数据目录、自定义缓存目录与游戏目录本身可以在联接后面，照常清理；它们以下的层级是联接的跳过，与实例、存档、备份、日志、账户、托管 Java 等目录互相包含的也跳过（缓存目录由玩家指定，可能就选在实例里）。删不掉的文件（正被别的程序占用等）跳过并计入 `failed_files`，其余照删，日志最多逐条记前 10 个。出参 `{ files, bytes, failed_files, skipped }`，`skipped` 的每项为 `{ path, reason }`，`reason` 取 `linked` 或 `protected`。

改名在目录、版本 JSON、jar 与 natives 都换成新名字之后，才删暂存的旧 JSON（旧 JSON 先挪到元数据目录里暂存，只改大小写时新旧文件名在 Windows 上指向同一个文件，先挪开才不会互相覆盖）。这一步删不掉只记 warn，改名照成功走：到这里已经回滚不了也不该回滚，报错的话调用方就不再同步游玩记录、备份与配置引用，它们全都还指着旧名字。留下的暂存文件在元数据目录里，不影响实例，下次改名时被覆盖。

`install_resource` 只装资源包、光影、数据包与地图（类型 `world`），对 Mod 报 `invalid_argument`：Mod 一律走 `install_mod`，才会登记卷宗、带上前置并写进历史。地图是压缩包，下载到缓存目录下的临时目录，里面的存档全部导入实例的 `saves`（`resources/world.rs`），查找存档、路径校验与重名加序号同 `import_worlds`；不换掉已有的存档，再装一次同一张地图是另一份新存档。它与装数据包一样占 `modifying`，游戏开着也能装。出参的 `file_name` 是导入后的存档文件夹名，`path` 是这个文件夹；一个包里有几个存档时，`file_name` 用顿号连起各个文件夹名，`path` 是存档目录。包里没有存档、压缩包读不了时报 `world_unusable`，`detail.path` 只写文件名。CurseForge 文件的来源按这个顺序取：文件对象自带的 `downloadUrl`（空白的按缺失处理）、download-url 端点、设置 `download_restricted_curseforge_files` 开着时拼出并探测过的 CDN 地址（见「下载源与下载引擎」的拼出的 CurseForge 地址）、认领过的暂存副本；都没有时装 Mod、装资源与导入整合包都报 `distribution_blocked`（`detail.files` 列出每个文件，认领见「导入与导出整合包」）。资源与平台整合包本体（`resources.rs` 的 `platform_file_task`）、Mod（`mods.rs` 的 `fallback_download_task`）、整合包里的文件（`modpack.rs` 的 `curseforge_downloads`）三处下载，连同整合包预览判定哪些文件要手动下载（`modpack.rs` 的 `curseforge_remote_facts`），是同一个顺序，兜底地址都经 `curseforge_fallback_url` 取。开关开着且拼出的地址能下时，不再用认领过的副本。

`save_resource_file` 是发现页的「另存为…」：把一个 Mod、资源包、光影、数据包或地图版本的主文件存到玩家选的文件夹（`folder`，绝对路径，否则报 `invalid_argument`），不装进实例，Mod 也只存它自己、不带前置，地图存的是没有解开的压缩包。不占实例、不核对游戏目录与它的数据格式记号；取文件、下载池的大小与 sha1 契约、CurseForge 文件来源的顺序与受限时的 `distribution_blocked` 都与 `install_resource` 同一套（`resources.rs` 的 `save_platform_file`）。文件夹里已有同名文件时不覆盖：就是平台给的这一个（大小与 sha1 都对得上）就不再下载，是别的文件就在扩展名前加 ` (1)`、` (2)`……取第一个空着的名字，出参 `{ file_name, path }` 写实际落盘的名字。前端按资源类型记任务类别、不挂实例（`state/tasks.ts` 的 `SAVE_RESOURCE_COMMAND`，与装 Java 同列在 `GAME_DIR_FREE_COMMANDS` 里）。

目标目录里已有同一工程的旧版本时，`install_resource` 换掉旧文件，不把两份并排留着。旧版本与 `match_instances` 用同一个办法认：拿工程的版本列表对文件名与大小，几个版本都对得上时再对 sha1（`compat.rs` 的 `recognize_packs`），平台标明是别种资源的版本与挑版本时一样不算（同一工程常有资源包、数据包几种并存）；改过名、改过内容的认不出，留着不动，这次就只是新增。不隔离的实例共用资源包与光影目录，不少工程又按 MC 版本分文件：旧文件支持的 MC 版本里有共用目录的另一个实例那一版、新文件却不支持它时，旧文件是那个实例在用的，不算旧版本，同样留着（`compat.rs` 的 `needed_elsewhere`）。其余的，资源包与光影换掉认得出的里面游戏设置指着的那些，一个都没指着时只换发布最新的那个，其余闲置的版本留着；数据包放进存档就生效，认得出的旧版本全换。与新文件同名的旧文件不论认不认得出都先移走，不直接覆盖。新文件先在同一目录落成 `<文件名>.new`，校验过才换上；随后资源包改 `options.txt` 的 `resourcePacks` 与 `incompatibleResourcePacks`，光影改 `config/iris.properties`、`config/oculus.properties` 与 `optionsshaders.txt` 的 `shaderPack`，只把指着旧文件的那一项换成新文件名、顺序不变，没启用的不替玩家启用；最后旧文件移入回收站。下载失败、取消或游戏开着时旧文件与设置都原样。同一工程装进同一目录的几次安装依次进行：共用目录的几个实例一起更新时，后一个看到新文件已经在位就直接成功。数据包的启用状态记在存档的 `level.dat`（`Data.DataPacks` 的 `Enabled` 与 `Disabled`，包 id 写作 `file/<文件名>`），换版本时同样只改指着旧文件的项：旧版本有启用着的，新文件落在其中最靠后那一项的位置上，都停用着的就记成停用，其余的旧项去掉；一项都没记着（首次装进来，或存档还没被游戏打开过）时不写，由游戏在载入世界时启用新出现的包。出参的 `replaced` 是换下来的文件名，`active` 是新文件此刻在不在用（数据包为 null），通知的文案照这两项写。

聚合搜索某个平台这一页请求失败时，下一页游标里这个平台原地不动，先前记下的吸收项（已并进合并卡、还排在偏移之后的工程 id）照旧带着，重试那一页时这些工程不会作为单平台条目再出现一次。只选了地图时不搜 Modrinth：它没有这个类型，照发搜出来的是不限类型的结果；出参的 `skipped` 里它的原因记 `filtered`，与玩家筛掉这个平台时相同。

`match_instances` 给出某工程对实例库里的全部实例的落位矩阵，实例的范围与 `list_instances` 同一过滤（不含依赖版本记录里的版本目录，也不含只给别的实例当基底的加载器版本），入参带资源类型：Mod 看加载器与 MC 版本，资源包、光影、数据包、地图只看 MC 版本。同一工程下常有几种资源并存（数据包工程另发 Mod 版本，资源包与数据包各发一份）：Modrinth 把种类写在版本的 `loaders` 里（资源包 `minecraft`，数据包 `datapack`，光影 `iris` 这类光影加载器，Mod 是 Mod 加载器），`ModVersionInfo.kinds` 记下归出的资源类型，标了种类却不含所求那种的版本既不是候选，也不拿来认盘上的文件、不算能用的原生构建；CurseForge 的一个工程只有一种资源，文件不标种类，不排除。Quilt 能加载 Fabric 的 Mod，而平台上大量 Fabric Mod 从不标 quilt，所以装着 Quilt、没装 Fabric 的实例同时接受只标 fabric 的版本。1.20.1 的 NeoForge 同理：它从 Forge 47.1 分出来，与同版本的 Forge 二进制兼容，能加载为 Forge 1.20.1 写的 Mod（两家从 20.2 起才分道），而平台上大量 1.20.1 的 Mod 只标 forge，所以装着 NeoForge、没装 Forge、认出的 MC 版本恰好是 1.20.1 的实例同时接受只标 forge 的版本；认不出 MC 版本的、20.2 以后的 NeoForge 都不放行。两条在后端都在 `compat.rs` 的 `runnable_loaders`，判定与向平台下推过滤共用这一处（下推时实例自己装的加载器在前、借来的在后）；前端的 `app/src/domain/runnable-loaders.ts`（发现页适配实例时下推的加载器、版本行判不判得进实例）与假后端 `app/src/ipc/mock/handlers/mods.ts` 的 `runnableKinds` 照同一条规则各写了一份，改规则要三处一起改，否则落位矩阵放行的 Mod 在搜索里被平台先筛掉，或版本行与落位矩阵判得不一样；不兼容的原因仍只说实例真正装的加载器。不兼容与拿不准的原因是种类加参数（`compat::CompatReason`，例如 `{ kind: "loader_mismatch", needed, installed }`），句子由前端按界面语言写（`copy/compat-reasons.ts`）。同一发布（版本号先去掉末尾的 `.jar`，再去掉这两家的字样后各段相同，且剩下的段里至少有一段像 Mod 自己的版本号：以数字开头、含点号，又不是这两份构建声明的 MC 版本或它按点号截出的前缀；文件名里不写 Mod 版本号的 CurseForge 文件，如 `examplemod-1.20.1-neoforge.jar` 与 `examplemod-1.20.1-forge.jar`，认不出是不是同一发布，按发布时间照常比；两份构建声明的 MC 版本还要有交集，有一份没声明时不拿这条挡，版本号不带 MC 版本的工程里只支持 1.21.1 的 `2.0.0-neoforge` 与回移到 1.20.1 的 `2.0.0-forge` 不是同一发布）里有给实例那一家传的构建时取那一份：Quilt 实例取 quilt 构建，1.20.1 的 NeoForge 实例取 neoforge 构建，落位矩阵、依赖计划与更新检查同一口径。新旧按发布的时间比，一个发布的时间取它各家构建里最早传上来的那份：作者先发了新版、回头给旧发布补传另一家的构建时，补传那份排回它的自家构建后面，不把旧发布提到更新的发布前面。算发布的时间时两家构建要一对一配：一份构建在列表里能配上另一家的不止一份（版本号跨发布不变，或作者用同一个版本号重传了修正构建）时，版本号认不出哪两份是同一发布，这几份都不配，各按自己的上传时间比；别的 MC 版本上的同号构建配不上，不算在内。更新检查在版本列表上挑更新用的是同一份配对：配成同一发布的两份时间相同，互相不算更新。不是带实例那一家标的一律优先，不少 Mod 后来不再标 quilt，一律优先会把 Quilt 玩家钉在旧版上。整合包与插件不装进已有实例，报 `invalid_argument`。候选版本整场只拉一次：Modrinth 的版本列表不分页，一次即全量；CurseForge 的文件列表按 `index` / `pageSize` 翻页取全，最多 10 页（500 个文件），翻不完时标 `truncated`。只有不过滤的列表截断时，才再按实例用到的每个 MC 版本各拉一份（`gameVersion` 过滤，最多 4 个请求同时在途），按版本 id 去重合并。缓存里有完整（没截断）的不过滤列表时，带过滤的查询直接在它上面本地过滤，不再请求。结果都进 5 分钟的版本列表缓存。`list_mod_versions` 的出参是 `{ versions, truncated }`；入参可带资源类型（`resource_type`，整合包与插件报 `invalid_argument`），带了就照同一个 `fits_kind` 只留能当这种资源装的版本（`modversions.rs` 的 `ModVersionList::of_kind`）。资源详情的版本标签与版本下拉按详情的类型带上它（整合包不带）：同一工程下几种资源并存时，界面上选不到别种资源的版本，指定了版本的落位矩阵因此不另判种类。资源详情的版本标签与版本下拉照落位矩阵的做法补全：不过滤的列表截断时，前端再按实例用到的每个 MC 版本各调一次 `list_mod_versions`，按版本 id 去重并入（整合包不补），补过仍说明列表不全。资源包、光影、数据包没有卷宗，盘上同时留着几个版本时认发布最新的那个。地图恒不算已装，`installed` 为 null：它导入后就是普通存档，文件夹名与内容都会变，存档里也不记来自哪个工程。数据包按存档各认各的：矩阵每行另给 `world_copies`，列出每个装着它的存档里认出的那一份（按存档文件夹名排序，哪个存档都没装时为空数组；恢复与导入留下的以 `.petalfall-restore` 结尾的暂存目录与存档列表一样不算存档），`installed` 取其中第一份；其他资源类型这一项为 null。安装面板据此逐个存档判断，可以一次勾选几个存档，每个存档排一个安装任务。光影的矩阵每行另给 `shader_loader`：实例的版本带着 OptiFine，或 mods 目录里启用着 mod_id 为 `iris`、`oculus`、`optifabric` 的 Mod（`compat.rs` 的 `SHADER_LOADER_MOD_IDS`，按 mod_id 认，CurseForge 装的、手动放的、整合包自带的都算），或者装着 Forge 或 NeoForge、mods 目录里启用着 OptiFine 的 jar（与加载器一起安装的或手动放的；1.20.1 这类新版带着 mod_id 为 `optifine` 的 mods.toml，按它认，1.12.2 这类老版没有描述文件，按 jar 里 OptiFine 写的版本号认；Fabric 实例读同一个 jar 也读得出这个 mod_id，但 Fabric 不加载它，不算），前端据此判光影目标缺不缺加载器；其他资源类型这一项为 null。

`skin_info` 回答账户的皮肤：远程皮肤就绪时给取图键与模型；拿不到时（离线账户永远如此，正版与外置账户档案里没有皮肤、档案没取到或皮肤下载失败）给它进游戏后显示的原版默认皮肤（`petalfall-core` 的 `art::default_skin`：按 Java 的 `UUID.hashCode` 选，材质源是 1.19.3 起的 18 款时对 18 取非负余数，先 9 套细臂、后 9 套宽臂，更早的材质源按最低位在 steve 与 alex 里选），经材质协议从本机游戏文件读，本机没有材质源时界面画人偶。默认皮肤只是这一次的回答，不写回账户：档案后来取到皮肤、下载后来成功时，下一次查询就是真实皮肤。后台改写了账户记录（`petalfall://account-changed`）时前端让这个账户的 `skin:<uuid>` 失效，换上的档案皮肤随即重查。断网恢复时前端让全部 `skin` 查询失效重查一次（`state/store.ts` 的 `onNetworkRecovered`）：后端不记下载失败，断网时没下下来、画着默认皮肤的正版与外置账户这时再下；远程皮肤按地址的 SHA-1 缓存在缓存目录的 `skins/` 下，已经拿到真皮肤的账户重查只读本机缓存，不重新下载。正版与外置账户的 UUID 不是 32 位十六进制时为 null（画人偶），离线账户则报 `internal`。外置登录待选角色的皮肤按同一规则给。换皮肤弹窗里还没上传的草稿与换下的上一张不经 `skin_info`：命令给出键，前端经材质协议的 `/draft/` 取图（见「更换皮肤」）；换完之后 `skin_info` 照旧回答新皮肤。

`skin_info` 的结果同时带披风：账户记录里有 `cape` 时，命令层把皮肤与披风并发准备，披风就绪时结果多一个 `cape: { sha1 }`，前端经材质协议的 `/cape/<sha1>.png` 取图；远程皮肤与默认皮肤两种回答都可以带。没有披风、记录里还没取到、下载失败或不是 64 × 32 时整个 `cape` 键不出现，界面不画披风，不拿任何默认图兜底：「不出现」就是「没有披风可画」。离线账户不查披风，外置登录待选角色的皮肤也不带。披风不另开查询：账户变更通知、手动刷新、断网恢复与换皮肤都只让 `skin:<uuid>` 失效，另开一条就得每处补一遍，漏一处就留着旧披风。见「披风」。

人偶是前端在内存里按账户色相生成的 64 × 64 标准布局皮肤（`app/src/art/skin/mannequin.ts`），不落盘、不进素材清单，也不来自任何游戏文件。皮肤图读不到（本机没有材质源、图被删、尺寸不对、下载失败）、皮肤信息为 null、或还在读又没有上一张可留时，头像与立绘都画它；它和真皮肤走同一条头像与立绘管线，在立绘可以拖动的位置同样能转身，换成真皮肤时沿用同一套交叉淡化。人偶身上不画披风。

`list_news` 带必填参数 `retry`。启动器资讯（GitHub Releases）取不到之后按 1、5、15、60 分钟退避，之后一直 60 分钟：退避期内不请求，有上次取到的发布就给它并标 `offline`，没有就给上次那次失败；取到一次即清零，官方资讯不受它拖累。`retry` 为 true 时不等退避期满立即重取一次，主页资讯卡的「重试」与恢复联网后的重取这样调，首挂与失效重取不带。标签是 `revocations` 的 Release 只存放吊销列表，不是启动器的发布，各通道都不收进资讯。

安装 Mod 的依赖解析沿用实例里已装的前置时，那一版在平台上下架（`mod_version_not_found`）不再让整个计划失败：按已满足处理，计划项带 `delisted: true`，版本视图由卷宗拼出（版本 id、工程、平台、文件名、版本号可信，其余平台元数据为空），下层前置不展开，也不去平台另挑一版顶替；钉了版本、实例装的正是那一版时同样处理，装的是别的版本时仍报指定的版本已不存在。已装的前置不论来自哪个平台、有没有来源记录都算：卷宗里没有本平台的记录时，计划拿 mods 目录里没有本平台身份的文件去对这个工程的版本列表，文件名相同、或卷宗记着的 SHA-1 相同就是那一版，按它算已满足，玩家的更新设置与下面的防降级也照它判；认出的身份只记在这份计划手里的卷宗拷贝上，不写盘，没有这样的文件时不多发请求。平台的版本信息里没有 Mod 标识，文件对不上的仍列为要安装，下载后、落位前（`mods.rs` 的 `kept_copy`）再按 jar 里的 Mod 标识认：是前置、实例里又已有同一个 Mod 的，保留原来那份，新下的随暂存区删掉，不写卷宗与历史；作者钉了版本的同样不换（比不出新旧），结果的 `skipped` 里多一条 `kept_existing`。换掉现有文件的只有两种：玩家点名安装或更新的那个 Mod，以及作者钉的版本更新、计划项带 `replaces`（要换掉的旧文件名）的前置。升级游戏版本时更新 Mod（`update_mod_for_upgrade`）例外：计划认不出的同一个前置换成计划里的版本，原来那份是升级前的游戏版本用的，没有适配版本的随后还会被停用，留着它刚更新好的 Mod 就缺前置。Quilt 实例有没有 Fabric API 本体，没有本平台记录时按 Mod 标识（`fabric-api`、早年的 `fabric`）认。作者在依赖声明里钉的前置 `version_id` 不再无条件采用：它是作者发版时用的版本，不是「只能用这一版」。实例里已经是钉的那一版时照旧；否则钉的版本明确不适配实例（旧版 AppleSkin 钉的 Fabric API 0.83.0+1.20 只认 1.20，装进 1.20.1 实例后加载器直接拒绝启动），或实例里已有的同工程版本不比它旧（前置是全实例共用的，往回换会让别的 Mod 要求的版本不再满足；已装的那一版在平台上找不到时比不出先后，同样不换）时拒绝，回退到没钉版本时的正常解析，并在计划的 `skipped` 里写明原因。`skipped` 的每一条是种类加参数（`deps::SkipNote`，例如 `{ kind: "held_back", project, file_name }`；`project` 是工程标题，取不到标题时是工程标识），句子由前端按界面语言写（`copy/dep-notes.ts`），更新 Mod 与补装前置的结果里同此。回退后什么都没选上时，跳过说明已经说清，不再补「已改用适配的版本」。Quilt 实例上，必需前置里的 Fabric API 按 QFAPI 解析：QFAPI 声明自己提供 fabric-api，而 Quilt 实例放行只标 fabric 的版本，原样解析会把 Fabric API 本体装进来，所以在解析之前换成 QFAPI。只限 Modrinth 工程（工程 id 只记了 Modrinth 的）；作者钉的 Fabric API 版本对 QFAPI 没有意义，一并丢弃；实例里已经装着 Fabric API 时不替换，再添一份 QFAPI 只会重复加载；实例里已有 QFAPI 的算已满足。借着别家跑的实例向平台下推两家加载器，自己装的在前：Quilt 实例是 quilt 与 fabric，1.20.1 的 NeoForge 实例是 neoforge 与 forge。Modrinth 的版本列表收多值数组，一次下推；CurseForge 文件列表的 `modLoaderType` 与 `gameVersion` 都只收单值，所以先发一次不带 `modLoaderType` 的首页，一页就取完时直接用它，首页之后还有时才两家各翻一套带 `modLoaderType` 的，与首页按文件 id 去重合并，哪一家截断了合并结果就标截断（下推了加载器的请求，平台会筛掉没标加载器的文件，与只装一家的实例同一口径），MC 版本恰好一个取值时照常下推，最终口径仍由本地过滤定；挑版本时同一发布里有实例那一家的构建就取那一份（quilt 构建、neoforge 构建）。其余平台错误与网络故障照常冒泡。没有 CurseForge API key 时 `check_updates` 跳过 CurseForge 来源的那一段，照常给出 Modrinth 部分的结果。扫描 mods 目录时读不了的 jar（被占用、打开失败等瞬时 IO 错误）不把「无元数据」写进缓存，下一轮重新解析；CRC 不符、压缩流损坏、文件截断这类同一份字节每次都失败的照常缓存。

`launch_game` 带必填参数 `offlineFallback` 与 `quickPlay`（普通启动传 false 与 null，`quickPlay` 见「直达游戏」），出参为 `{ pid, offline, asset_effects?, screenshots_not_shared? }`（`asset_effects` 见「安装、补全与启动的约定」里少量资源文件没下完那一条；`screenshots_not_shared` 只在开着共用截图文件夹但没用上时带，值为 true，见「资源库」）。`offlineFallback` 为 true 时以离线方式进单人：不刷新也不校验登录，不下载、不注入 authlib-injector，用账户上次登录时的档案名与 uuid 加离线令牌（`accessToken` 为 `0`，`userType` 为 `legacy`）进游戏，只保证单人游戏，账户库不写；启动器日志记一条警告。能否放行由门面凭自己记下的「这个账户最近一次账户类启动失败」判定，不信前端：记录挂在 `Petalfall` 的共享句柄上，只在内存里，快照共用、重开门面即清空，判定时取出即消耗，经验证跑起来的一局清掉它；只记 `account_relogin`、`account_refresh_network`、`account_service_down` 三种失败码，续期原样报出的账户错误、取消、文件或 Java 失败，以及 `account_app_not_approved`、`account_client_id_missing` 都不动它（这两种不放行以离线方式进单人，记下只会盖掉上一次服务或网络故障）。上次是 `account_service_down` 或 `account_refresh_network` 才放行；离线账户、已失效账户、上次是 `account_relogin` 或没有记录时报 `invalid_argument`，`detail` 为 `{ field: "offlineFallback", reason, account }`，`reason` 取 `offline_account`、`relogin_required`、`no_recent_failure`。降级启动与普通启动走同一条阶段链路，取消与实例互斥不变。

微软登录链各步（设备码、轮询、刷新令牌、XBL、XSTS、Minecraft 登录、档案）与外置验证服务器的认证、刷新、校验、登出遇到 5xx、429 或故障页时，先判状态码再解析响应体，按退避重试过仍不行就报 `ServiceUnavailable`，`detail` 为 `{ step, status }`；它的原因链上没有 HTTP 客户端错误，不带 `detail.network`，不触发连通性探测。启动续期遇到它时失败码为 `account_service_down`，账户库不动；只有服务器明确判定凭据失效（`account_relogin`）才把账户标成需要重登。Minecraft 服务以 403 且响应体含 Invalid app registration 拒绝启动器所用的微软应用时报 `AppNotApproved`，不重试、不带 `detail`；重新登录解决不了，启动续期遇到它时失败码为 `account_app_not_approved`，参数 `account`，账户库不动；前端的修复动作打开设置的常规分区（换已获批准的 `client_id` 的地方），不给「重试」，也不给以离线方式进单人。配置、运行期环境变量、构建时内嵌三处都没有 `client_id` 时（fork 与自行构建的默认情况），登录与续期在发出任何请求之前报 `MsaClientIdMissing`，不重试；`get_config` 的 `microsoft_login_available` 为 false，前端把添加微软账户的入口（账户页、无账户弹窗、首次启动向导）置灰并写明去设置里填，命令面板里的这一项改为直接打开设置；登录弹窗和账户页的手动刷新遇到它时同样只给打开设置。首次启动向导期间外壳只挂向导、设置页去不了，登录失败卡（这条与 `AppNotApproved` 都是）去掉「打开设置」，只给关闭，正文补一句先走完向导再去设置；向导的账户步本身也把微软登录置灰。启动前续期遇到它时失败码为 `account_client_id_missing`，参数 `account`，账户库不动，修复动作同样打开设置的常规分区。

`set_mods_enabled` 批量启停一组 Mod：整批只占一次 `modifying`、只拿一次 mods 目录写锁，按入参顺序逐项返回 `{ status: "ok", file_name, path }` 或 `{ status: "error", file_name, error }`，单个文件被占用（`mod_file_busy`）、改名冲突（`mod_state_conflict`）或不在盘上只让那一项失败；空数组、空文件名和重复文件名在占锁前以 `invalid_argument` 拒绝。批量启停有失败项时前端发一条告警通知：各项失败的原因只有一种时正文照写那一种，不止一种时写「原因各不相同」，不挑一条代表全部。一项的原因这样取：错误正文是「文件 IO 失败: 路径」时取 `detail.causes`（多层用「：」接起），否则取正文。路径逐项不同，按正文比较时同一种原因也成了各不相同，而后端借 IO 错误带出的拒绝原因和系统错误在原因链里；不按错误码判，启停改名失败报的是 `mod_platform_failed`，同一个码下还有 HTTP、JSON 这些正文说得清的失败。批量添加本地 Mod、批量移除失败时的通知正文取法相同。`set_mod_update_hold` 写卷宗里的更新检查设置：`{ kind: "ignored" }` 忽略更新，`{ kind: "pinned", version_id }` 只接受不晚于该版本的更新，`null` 恢复检查，与 `list_mods` 出参的 `update_hold` 同形；它只改记录、不碰 jar，游戏运行中也能用，文件不在或没有平台来源时报 `io`。Mod 页「锁定当前版本」写的就是锁在当前版本上的 `pinned`；更新、更换版本（也走 `update_mod`）与回滚换掉的正是锁定的那个版本时，锁定跟到换上的版本，锁在别的版本上的、忽略的原样保留，所以锁定之后换版本不会留下一个比当前版本还旧的上限。`check_updates` 返回 `{ checked, candidates }`：`checked` 是这次查过的 Mod 文件（检查那一刻 mods 目录里扫到的，按启用态文件名，认不出来源的、忽略更新的、受签名整合包管的也在里面；实例没有 Mod 加载器或认不出游戏版本时不扫目录，为空），前端据此分清还没查过与查过、没有更新：切到 Mod 标签重读列表时，列表里有 `checked` 之外的文件（在资源管理器里放进来的，打开实例页之后、第一次进这个标签之前放进来的也算）就后台重查一次，重查回来仍不在 `checked` 里的不再为它重查。`candidates` 是可更新项：忽略的 Mod 与锁在当前版本上的 Mod 都不进任何查询；锁在别的版本上的走版本列表在本地挑，不报比锁定版本新的候选；候选只取与当前版本同一发布通道或更稳定的（正式版只报正式版，测试版报正式版与测试版，预览版三种都报，当前通道认不出时按正式版）。Modrinth 侧按当前通道分组下推 `version_types`，全是正式版时只有两次请求（借着别家跑的实例每组至多再多一次批量请求，有待报的更新、又有自家构建的 Mod 另取一次版本列表，见下）。借着别家跑的实例（Quilt 实例、1.20.1 的 NeoForge 实例）的批量查询带两家加载器（quilt 与 fabric、neoforge 与 forge）；端点按时间只给每个文件一个结果，分不出同一发布里给实例那一家传的构建，所以拿到只标被借那一家的结果（只标 fabric、只标 forge）时，把这些文件的哈希在同一通道组里按实例自己那一家（只下推 quilt 或 neoforge）再批量问一次，这一次只用来分辨这个 Mod 在这个 MC 版本与通道下有没有自家构建。没有的占绝大多数（只标 forge、只标 fabric 的 Mod），不逐个走版本列表，直接用借来那份，它是当前版本同一发布的另一份构建（装着 quilt 构建时晚传的 fabric 构建、装着 neoforge 构建时晚传的 forge 构建）时不算更新，换过去什么都没更新。有自家构建的改走这个工程的版本列表（每个这样的 Mod 多一次请求，并发与下架跳过同版本列表那一路）：只凭借来那份与自家最新那份两份构建看不到夹在中间的发布，给旧发布补传的构建会挡住真更新或冒充更新。带两家加载器的那次批量回的本身标着实例那一家、又比当前版本新时，这个 Mod 显然有自家构建，同样改走版本列表：这一份是两家里传得最晚的，可能是给旧发布补传的自家构建（装着 1.6.0-forge 时补传的 1.5.0-neoforge，换过去是降级），也可能只是当前版本同一发布的另一份构建；回的就是当前版本（已是最新）的不取版本列表，没借的实例照旧直接用批量结果。装着的正好是两家里最新传上来的那一份时（例如补传的 1.5.0-forge），批量端点回的就是当前版本，比它发布更新、却传得更早的 1.6.0-neoforge 报不出来：要报得出就得每次检查给每个 Mod 都取一遍版本列表，请求量撑不住，这里接受这个漏报。版本列表上挑更新比的是所属发布的时间：候选所属的发布要严格晚于当前版本所属的发布，当前版本同一发布的另一份构建不算，锁定的上限也按所属发布算。当前版本取自按哈希查回的那一份，不要求它标了实例的 MC 版本：版本列表里没有它时补进去再比。扫描 mods 目录与算哈希之间隔着时间，文件可能没了（玩家在资源管理器里删了，或并发的移除抢了先）：算哈希时读到 `NotFound` 只跳过这一个文件，它不进任何查询，其余照常；占用、权限等读取失败文件还在，漏查了玩家不会知道，照常冒泡。`update_mod` 的出参 `{ file_name, path, platform, skipped }` 里 `skipped: string[]` 是新版本要的必需前置里没有照办的，每条一句给玩家看的说明：按更新设置保留现有版本、已下架、没有适配版本、依赖声明没给工程标识无从解析这几类；可选、内嵌、工具类与不兼容声明每次更新都在，不算，混进来玩家就学会了无视这条通知。更新不走确认计划，只有这里说得上；`plan_install` 的 `skipped` 仍列全。`plan_install` 的末参 `optional: string[]` 是玩家勾选的可选前置（工程标识），出参 `{ items, optional, skipped }` 里的 `optional` 是计划里各项声明的可选前置 `{ project_id, title, declared_by }`：与必需前置一样先做顶替（桥接时 Fabric API 换成 FFAPI、Quilt 实例上换成 QFAPI），已在计划里或实例里已装的不列，其余按工程去重、先声明的在前，不再在 `skipped` 里写「未自动安装」，只有没给工程标识的可选声明照旧写一句。勾选了的与必需前置走同一条解析路径进 `items`（同一套择优、已装判定与钉版本处理），`required_by` 是声明它的那一项，它自己的必需前置照常带出，不提供选版本；解析不出版本时说明照必需前置的写法进 `skipped`，它仍留在 `optional` 里。没勾选、却因为别的项的必需声明进了计划的，从 `optional` 里去掉；对不上任何一条可选声明的标识不起作用，不报错。没有勾选时 `items` 与只看必需前置时相同，也不多发请求。安装、补装与更新在后端重算计划时都不带勾选。`mod_update_changelog` 取某个 Mod 某个平台版本的更新日志 `{ version_id, format, body }`（Modrinth 为 `markdown`，CurseForge 为 `html`，作者没写为 `null`），只读、不占实例锁、不缓存；版本不属于这个工程时报 `mod_version_not_found`。`list_mods` 来源里的 `installed_at` 是这个 Mod 装进实例的时刻（UNIX 秒），更新与回滚都沿用原值，哈希反查补身份时取文件修改时刻。

`add_local_mods(versionId, paths)` 把玩家拖进来的本地 jar 复制进实例的 mods 目录：以 `modifying` 占住实例、拿一次 mods 目录写锁，每个文件先进暂存区再移入 `mods/`，按入参顺序逐项返回 `{ status: "ok", source, file_name }` 或 `{ status: "error", source, error }`（`error` 与命令错误同形）。重名（启用或停用态都算）、同一个 `mod_id` 已装（停用态与同批先落盘的都算）、不是 `.jar`、空文件、不是文件，都只让那一项失败，错误码 `local_mod_refused`，`detail.path` 为被拒的文件，`detail.reason` 写明是哪一种（`name_taken`、`mod_installed`、`not_jar`、`empty`、`not_file`，以及文件名不能放进 mods 目录的 `unusable_name`）；`mod_installed` 另带 `existing`（实例里那个文件的名字），其余带 `file_name`；源文件读不出（已被删等）的那一项照 IO 错误报。不判加载器对不对得上：描述文件只说明这个 jar 最先被哪种读法认出来，Quilt 读 Fabric 的 jar、一个 jar 打多个加载器的描述文件都是常态，与手动放进 mods 文件夹同一口径。本地文件没有平台版本可记，所以不写卷宗（列表里它是「本地文件」，之后检查更新按哈希反查能补上身份），也不顶替已有文件，要换就先移除旧的；历史记一条安装事件，一个都没加成时不写。扩展名落盘一律改成小写 `.jar`，列表与启停只认这个写法；文件逐字节写成新文件而不用系统复制，免得源文件的修改时刻被带过来，本地 Mod 的安装时间取的就是落盘时刻。空数组与空路径在占锁前以 `invalid_argument` 拒绝；实例被占（如正在改名）时整次报 `instance_busy`，一个文件都不动。后端不挡游戏运行中添加，界面按其它 Mod 文件操作的同一条规则禁用。

**资源标签**（`commands/packs.rs`、`crates/petalfall-core/src/packs.rs`、`crates/petalfall-instance/src/packs.rs`、`app/src/pages/instance/ResourcesTab.tsx`）：实例页在 Mod 与设置之间的「资源」标签管理工作目录里的资源包与光影。

- `list_packs(id)` 只读、不占实例锁，给出两张表与两个开关：资源包带 `load_order`（游戏里的加载顺序，从 1 起，越大越优先，未启用为 null），光影带 `active`；每项另带 `description`（`pack.mcmeta` 的 `pack.description` 拼成纯文本、去掉 `§` 格式代码，与 `list_data_packs` 同一套解析：翻译键取 `fallback`，没有时显示键本身）与 `icon`（包里 `pack.png` 在材质协议上的键）。图标超过 1 MiB、`pack.mcmeta` 超过 64 KiB 不读，包信息读不出时只让那一项没有图标与说明，`pack.mcmeta` 读不懂时只没有说明，都记一条警告。`resource_settings` 为 `options.txt` 在不在，`shader_settings` 为 Iris、Oculus、OptiFine 的光影设置有没有一份在。
- `set_resource_packs(id, enabled)` 把 `options.txt` 的启用列表整份换成 `enabled`（按加载顺序，先加载的在前）。列表里不是本地文件的内置包（`vanilla`、加载器自带的 `fabric`、`mod_resources` 等）保持原样：排在第一个本地包之前的仍在最前，其后的接在启用的本地包后面。经符号链接或目录联接放进 `resourcepacks/` 的包不在 `list_packs` 里，界面启停不到，在列表里时同样保持原样，「仍要使用」里的那一项也留着。现有列表里有带 `file/` 前缀的项或 `vanilla` 时按新写法加前缀，否则（1.12.2 及更早，或还没有这一行）只写文件名。启用的包同时写进 `incompatibleResourcePacks`，与玩家在游戏里确认「仍要使用」相同，为别的游戏版本制作的包也留得住；与当前版本相容的包，游戏读到时自己从这一项里去掉。
- `select_shader(id, fileName)` 切换光影，`null` 为关闭：只改已经在的设置文件。Iris 与 Oculus 选用时写 `enableShaders=true` 与 `shaderPack`，关闭时只把 `enableShaders` 置为 `false`；OptiFine 写 `shaderPack`，关闭时写 `OFF`。缺的项补在文件末尾。
- 这两条在设置文件不在时报 `pack_settings_missing`（`detail.kind` 为 `resource_pack` 或 `shader`），不新建：游戏或光影 Mod 第一次运行才写出它们，提前新建一份 `options.txt` 会让整合包里默认设置模组要铺的那份不再生效（见启动前补全 `options.txt` 的一段）。
- `remove_pack(id, kind, fileName)` 把一个包（文件或文件夹）移至回收站，游戏设置里指着它的那一项不改，游戏读设置时自己去掉已经不在的包；文件被别的程序占着时报 `mod_file_busy`。
- `add_local_packs(id, paths)` 把本地 `.zip` 与文件夹按内容放进 `resourcepacks/` 或 `shaderpacks/`：根上有 `shaders/` 是光影；有 `pack.mcmeta` 是资源包，但只有 `data/`、没有 `assets/` 的是数据包，拒绝。只有 `modrinth.index.json` 或 `manifest.json` 的是整合包，拒绝。逐项返回 `{ status: "ok", source, file_name, kind }` 或 `{ status: "error", source, error }`，被拒的错误码 `local_pack_refused`，`detail.reason` 为 `not_pack`、`data_pack`、`modpack`、`unreadable`、`unusable_name`、`name_taken`，都带 `file_name`，后两种另带 `folder`。每项先复制进暂存区再改名落位，文件夹逐层复制、不跟随链接；同名的不覆盖，不替玩家启用。
- `check_pack_updates(id)` 只读、不占实例锁，认出资源包与光影各自来自哪个平台的哪一版，并给出适合本实例的新版本。没有卷宗，与数据包一样按文件哈希反查：先 Modrinth（SHA-1），认不出的再问 CurseForge（指纹）。只看 `.zip`，文件夹形式的包、哪个平台都认不出的、盘上文件名与平台文件名不一致的（更新按文件名认旧文件，改过名的认不出）都不列。返回 `{ checked, origins }`：`checked` 是这次查过的文件（两个文件夹里的 `.zip`，逐项 `{ kind, file_name }`，认不出来源的也在里面），前端据此分清还没查过与查过、认不出；`origins` 逐项是 `{ kind, file_name, platform, project_id, title, current, latest, keeps_current, enabled }`，`enabled` 是检查时这份在不在用（资源包在启用列表里，光影是当前光影，口径同列表），在读设置挑哪份报新版本之前读；`latest` 取发现页安装面板对这个实例挑的那个版本，且只认标明支持实例游戏版本的，比装着的旧或相同、或它的文件已在同一个文件夹里（共用目录的另一个实例装的）时为 null。「已在」与安装时同一个判定：文件名只差大小写的算作同一个文件，内容还要对得上新版本的大小与 sha1；平台上新版本沿用旧文件名时，占着这个名字的是旧版本，`latest` 照给，装上换掉的就是它。同一工程在文件夹里并排放着几份（高清、轻量几种文件，或共用目录时各 MC 版本一份）时，点哪一份的更新换下的都是同一批，按上文 `install_resource` 换掉旧版本的同一个认法挑：游戏设置指着的，一份都没指着时发布最新的那份，共用目录的另一个实例在用的除外；`latest` 只给这一批，其余几份为 null。工程只有一份时同样按这个认法：换不下它（比如它是平台标明的别种资源的版本，认不出是旧版本）时 `latest` 为 null。例外是一份都换不下、而并排的几份（或唯一一份）是共用目录的另一个实例在用的：`latest` 照给在其中一份上（启用着的那份，都没启用时发布最新的那份；装着的比新版本还新的不挑），`keeps_current` 为 true：装上只是在旁边另放一份新版本，这几份都留着。其余情形 `keeps_current` 为 false。更新不另设命令，前端照发现页安装排 `install_resource`：旧文件移至回收站，启用列表与光影设置改指新文件（见上文 `install_resource` 换掉旧版本的一段）。
- 四条写命令都以 `modifying` 占住实例，并按工作目录与平台安装换版本时改设置的那一步依次进行（`resources.rs` 的 `SETTINGS_LOCKS`），不隔离的几个实例共用同一份 `options.txt` 与同一个资源包文件夹。除添加外都先查 `ensure_game_closed`。
- 前端：资源包照游戏资源包界面的样子排，启用的在前、越靠上越优先，未启用的在后按名称；启用一个时它排到最上面，上移、下移在行尾的更多菜单里，发给后端前反转成加载顺序。光影同一时刻最多启用一个。查询键是 `content:<id>:packs`，与 `content:<id>` 一起失效；写完后不隔离时连同别的不隔离实例的 `content:` 一起失效。启停、排序、切换与移除在本实例或共用工作目录的不隔离实例游戏中时禁用并挂横幅说明（`state/selectors.ts` 的 `sharedWorkingDirGame`），添加只看实例有没有被任务占着。停在这个标签时拖进窗口、认出是资源包或光影的 `.zip` 直接添加到这个实例（见「窗口拖放」）。概览的「资源包与光影」卡保留为摘要，页头的「管理」跳到这个标签。
- 前端的检查更新：与 Mod 一样在打开实例页时查一次，查询键 `pack-updates:<id>`，添加、移除与资源包或光影的平台安装落地时连同共用工作目录的不隔离实例一起失效；新版本按实例的游戏版本挑，实例升级、升级退回与整合包更新、回滚落地或中途停下时也失效，并属于随游戏目录与实例改名失效的那一批。切到「资源」标签重读列表时，列表里有检查结果 `checked` 之外的文件（在资源管理器里放进来的，打开实例页之后、第一次进这个标签之前放进来的也算；文件夹形式的包不查来源，不算）也后台重查一次，重查回来仍不在 `checked` 里的不再为它重查；同一工程并排的几份里，重读出的列表的启用状态与检查结果里的 `enabled` 对不上（在这一页启停，或在游戏里换过，打开实例页之后、第一次进这个标签之前换的也算），同样重查一次，「可更新到 x」与「更新」跟着挪到会被换下的那一行；每读一次列表只为此重查一次，列表没重读、检查之后游戏里又换过时不一直查下去。检查进行中时认不出来源的行写「正在识别」，不说认不出。有新版本时「资源」标签挂「N 更新」，行标题后跟「可更新到 x」、行尾给「更新」，卡头的「检查更新」换成「全部更新 · N」（只排这张卡里的，已在排队的不再排）；N 与标签上的「N 更新」按工程计，同一工程并排几份都会被换下时只算一个。`keeps_current` 的行标「可另装 x」（悬停说明旧文件留给共用目录的其他实例）、行尾给「另装」，点了先弹确认，写明旧文件保留、新版本另装一份；它不算更新，不进「全部更新」、标签上的「N 更新」与查完有没有更新的提示（`pages/instance/model.ts` 的 `updatablePacks`）。更新照发现页安装排 `install_resource`，同一工程的几个文件只排一次，排上之后到装好前这一行转圈（`state/tasks.ts` 的 `packProjectsBeingInstalled`），禁用条件与移除相同。行菜单的「查看详情」到发现页打开这个工程并选好当前实例，换版本在那里选；认不出来源的带原因禁用。

`installed_sources` 一次给出全部实例已装 Mod 的平台来源（卷宗与 mods 目录的文件名 join，禁用态也算），只读、不占实例锁；某个实例读不出时只让那一项带上错误。发现页的「已安装到 n 个实例」用它，不再逐个实例调 `list_mods`。

`mod_dependency_report(versionId)` 是 Mod 页依赖检查的数据源：只读本地（重扫 mods 目录、读卷宗），与 `list_mods` 一样不占实例，先以「使用」核对游戏目录记号（重扫会写元数据缓存），没装的实例报 `version_not_installed`。出参 `{ nodes, issues, orphans }`。`nodes` 与扫描结果同序，每项 `{ file_name, enabled, mod_id, requires, required_by, dependency_of }`：`requires` 是提供它的必需前置的已装文件，`required_by` 是以它为必需前置的已装文件（启用与停用都算，由自己内嵌提供的不列，文件名排序去重），`dependency_of` 取卷宗的 `installed_as_dependency_of`。`issues` 按 `kind` 分三类，缺前置在前（按 id）、版本不符其次（按要求方文件名与 id）、重复在后（按 id）：`missing`（`{ id, required_by, disabled_providers }`，已启用的 Mod 需要的前置没有已启用的文件提供，`disabled_providers` 是能提供它、但已停用的文件）、`version_unsatisfied`（`{ id, version, found, provider, required_by }`，约束与每个已启用提供方的版本都读得懂、且都不满足，`provider` 取第一个提供方，内嵌的取外层文件名）、`duplicate`（`{ id, files }`，同一个 id 由两个及以上已启用的文件在顶层提供，不看内嵌）。`orphans` 是孤儿前置：有 mod id、卷宗记为随别的 Mod 带入、此刻已没有文件以它为必需前置，也没有别的文件的代码用到它（见下文「字节码引用」），按文件名排序。判定在 `petalfall-modplatform` 的 `depcheck.rs`，纯函数、不读盘，启动前的依赖提醒（见「崩溃诊断与启动提醒」）用的是同一份：缺前置与版本不符都只看已启用的要求方，停用的 Mod 不会被加载；一个 id 由谁提供，看每个文件顶层的 `mod_id`、`provides` 与 `aliases`（见下文），再加它内嵌的各个 Mod（fabric-api 的子模块、Forge 的 Jar-in-Jar 由外层文件带上，玩家不用另装）；元数据里记着语言加载器（见下文 `language_loader`）的文件，有别的文件提供这个 id 时与必需前置一样连边：不少 Kotlin Mod 只在文件头写 `modLoader="kotlinforforge"`、依赖表里不声明，靠这条边 Kotlin for Forge 的 `required_by` 才不为空、不被当成孤儿；没有任何文件提供时不报缺失（语言加载器的名字不一定是 Mod id），提供方只是停用了的照必需前置报缺失；加载器与游戏自己提供的 id（`PLATFORM_IDS`：`minecraft`、`java`、`fabricloader`、`quilt_loader`、`forge`、`neoforge`、`fml`、`javafml`、`mixinextras`）不当成前置、不比版本、不算重复；id 一律按小写输出与聚合。版本判定在 `version_req.rs`，按要求方的描述文件格式分两种写法：Fabric 与 Quilt 用 Fabric 的谓词（`~`、`^` 与通配的上下界只比数字核心，与 Fabric 比较主次版本的语义一致），Forge 与 NeoForge 用 Maven 区间。读得懂的版本只有 `数字(.数字)*` 加可选的预发布标识（`-` 后以字母开头）与构建信息（`+` 之后，不参与比较）；约束或版本读不懂时（`${file.jarVersion}` 这类没替换的占位符、`1.20.1-1.3.2` 这类 `-` 后接数字的写法、`release` 这类非数字版本）一律判未知、不报。Maven 写法下数字核心相同、只差预发布标识的（`[1.0,)` 对 `1.0-forge`）同样判未知：Maven 把不认识的限定词排在正式版之后，与预发布语义相反，硬比会误报不满足。宁可漏报，不误报。

`plan_dependency_repair(versionId)` 给出「安装缺少的前置」的补装计划：联网、只读，与 `plan_install` 一样不占实例。只收提供方全都不在的缺前置：提供方只是停用了的，该做的是启用它，不是再装一份。对每个缺前置的要求方，按它在卷宗里的平台身份与当前版本重跑一次 `plan_install`，同一个平台版本的几份拷贝只算一次。要求方的当前版本已装，计划主项恒为已满足，剩下没装的就是它在平台上声明、实例里没有的必需前置；描述文件里的 mod id 与平台工程标识对不上，这样不用另建一张对照表。出参 `{ targets, items, skipped, unresolved }`：`targets` 是要按当前版本重装的要求方（`{ platform, project_id, version_id, file_name, title, download_bytes }`，按文件名排序，`download_bytes` 是它要补的前置的下载总量，有一项平台没给大小时为 null）；`items` 是要装的前置，按平台与工程去重，`required_by` 是带它进来的要求方工程；`skipped` 是各计划里没有照办的必需前置说明，去重，要求方能不能成为补装目标都收，玩家要知道是哪个前置卡住了；`unresolved` 是不能自动补装的前置 `{ id, required_by, reason }`，按（id，原因）聚合、按 id 排序，同一个 id 下 `local_dependent` 排在平台类原因前面。`reason` 取 `local_dependent`（要求方没有平台来源）、`not_declared`（要求方的平台版本没给出可装的必需前置）、`version_gone`（要求方当前的版本在平台上已不存在）、`curseforge_key_missing`（要求方来自 CurseForge，构建没有 CurseForge API key）。断网、限流、5xx 照常冒泡：那是查不到，不是装不了。前端（`LauncherActions.repairModDependencies`）把 `targets` 排成一个组合任务（`install_mods`，参数带 `depRepair: true`，任务类型 `dep_repair`），每项按要求方当前版本调一次 `install_missing_dependencies`（参数与 `install_mod` 相同，长任务，以「改动 Mod 与资源」占住实例，出参 `{ skipped }`）：要求方仍装着这一版时主项已满足，只装它缺的前置，前置以要求方工程记进卷宗；任务排队期间要求方被更新、换了版本或移除时，这一版已不在实例里，这一项什么都不装，只在 `skipped` 里说明，不像 `install_mod` 那样把它换回计划时的版本或当成新装重新装回来；下载量按 `items` 去重后的大小合计，不把各 `targets` 的 `download_bytes` 相加，两个要求方缺同一个前置时会重复计入。执行时按要求方重算的计划可能与确认时不同，没有照办的前置以执行这一次的为准：完成后发一条成功通知，有没照办的前置时另发一条说明。前端的入口有两处，共用 `pages/instance/useDependencyRepair.tsx`：Mod 页的依赖检查卡，以及崩溃页「缺少前置」线索的一键尝试；从崩溃页进来时算不出能装什么（计划失败或 `targets` 为空），确认键换成去发现页查找日志点名的前置。缺少语言支持库不在依赖检查的口径里，崩溃页对它仍是去发现页搜索。

体检用到的 jar 元数据（`local.rs` 的 `ModMetadata`）另有五项，都为空时不随 `list_mods` 输出，前端要依赖关系用 `mod_dependency_report`，不读 `list_mods` 的元数据。`requires` 是必需依赖与版本约束原文，口径同 `depends`：Forge 与 NeoForge 另去掉 `side = "SERVER"` 的项，Quilt 另去掉「任选其一」的嵌套依赖组（拆平成全部必需的话，装了其中一个也会把没装的候选报成缺前置）。`provides` 是这个 jar 额外提供的 id：Fabric 的 `provides`、Quilt 的 `quilt_loader.provides`（字符串或 `{id, version}` 对象，取 id）、Forge 与 NeoForge 同一 mods.toml 里首个之外的 `[[mods]]` modId。`aliases` 是 Forge 与 NeoForge 的主 Mod 在 `[[mods]]` 的 `provides` 里声明的别名（Forgified Fabric API 写的 `fabric`、`fabric-api`），经 Sinytra Connector 运行的 Fabric Mod 靠它找到前置；Forge 与 NeoForge 自己不读这一项，所以体检只用它找提供方，不用它判重复。`nested` 是内嵌的 Mod（它的 `provides` 含别名）：Fabric 与 Quilt 按描述文件的 `jars`，Forge 与 NeoForge 按 Jar-in-Jar 清单 `META-INF/jarjar/metadata.json`，递归展开最多 3 层，单个内嵌 jar 解压后超过 32 MiB 的跳过。`language_loader` 是 Forge 与 NeoForge 描述文件头 `modLoader` 声明的语言加载器，`javafml`、`lowcodefml`、`minecraft`（不分大小写）由加载器自带、记为空，Fabric 与 Quilt 恒为空。磁盘上外层没有描述文件、只有 Jar-in-Jar 清单的 jar（Kotlin for Forge 这类，外层是 `FMLModType: LIBRARY` 的壳，modId 只写在内嵌的 jar 里）以清单里第一个读得出描述文件的内嵌 Mod 作为自己的元数据（`icon` 为空，图标不在外层 jar 里），其余的照旧记为内嵌，一个都读不出时仍不是 Mod；加载器照样按清单加载这些内嵌 Mod，不认的话依赖它们的 Mod 会被报成缺前置。Sinytra Connector 的 1.20.1 版连清单也没有，内嵌的 Mod 写在 MANIFEST 的 `Embedded-Dependencies-Mod` 里，同样照这一条取；NeoForge 各版有清单或外层的描述文件。Forge 与 NeoForge 的版本写成 `${file.jarVersion}` 时换成同一 jar 的 MANIFEST 里的 `Implementation-Version`。一个 jar 同时带 `META-INF/mods.toml` 与 `META-INF/neoforge.mods.toml` 时，两份写的依赖不一定相同，按实例的加载器取（`compat::forge_descriptor`）：Forge 与 1.20.4 及更早的 NeoForge 读前者，1.20.5 起的 NeoForge 读后者，内嵌的 jar 同样处理；要读的那份解析不了或没有 `[[mods]]` 时取另一份。描述文件里不是 UTF-8 的字节换成替换字符再解析；Forge 与 NeoForge 的依赖除 `[[dependencies.<modid>]]` 外也认不带 Mod id 的 `[[dependencies]]`，算主 Mod 的。Jar-in-Jar 清单读不懂时只记 warn、按没有内嵌处理，主 Mod 的元数据照常读出；读内嵌 jar 遇到暂时性读盘故障照常冒泡，不把缺了内嵌的结果写进缓存，其余失败只记日志、跳过这一个。工作目录元数据目录下的 Mod 元数据缓存格式号是 6（`CACHE_SCHEMA`）：加 `requires`、`provides`、`nested` 时从 2 升到 3，认出 Jar-in-Jar 壳并加 `language_loader` 时升到 4，NeoForge 的描述文件损坏时改读 mods.toml 时升到 5，认出 Connector 的 1.20.1 版时升到 6。号对不上就整份作废、全量重解析一轮，旧缓存里的条目没有新字段、壳也记成了无元数据，照常命中的话体检会一直看不到依赖。两份描述文件都带的 jar 另记着照哪一份读的，加载器读的是另一份时只重读这些 jar：未隔离的实例共用一份缓存，装的加载器可以不同。

字节码引用（`petalfall-modplatform` 的 `classrefs.rs`）：不少 Mod 不在描述文件里声明依赖，直接调用前置的类（Tide 与 IMBlocker 不加判断就调 Cloth Config 的 `AutoConfig.register`），只看声明的话这样的前置会被当成孤儿，删掉之后这些 Mod 加载时报 `NoClassDefFoundError`。所以按声明挑出孤儿的候选之后（没有候选就到此为止，不读 jar），`mod_dependency_report` 再给 mods 目录里每个 jar 建一份索引：它的 class 所在的包，与 class 常量池里引用到、不由它自己定义的包（类常量的类名，加上所有 Utf8 常量里的类型描述符 `L…;`，方法描述符、泛型签名与注解里的类型都在其中）。内嵌 jar 按目录约定找 `META-INF/jarjar/` 与 `META-INF/jars/` 下的 `.jar`，与元数据扫描一样最多展开 3 层、单个解压后 32 MiB 封顶，算作外层 jar 自己的类；多版本 jar 里 `META-INF/versions/<n>/` 下的 class 按去掉这段前缀的包算。候选算「仍在用」的条件是：别的文件（启用与停用都算，与 `required_by` 同一口径）引用了它定义的某个包，而这个包没有由候选之外的已启用文件另外提供。别的 Mod 自带了同一份库时删掉候选这个包也还在，照样是孤儿；两个候选定义同一个包（同一个库装了两份）时互相不算另外提供，两份都留下。粒度是包：包名足以区分一个库，缓存也小。按字符串反射取的类（`Class.forName`）读不出，这类调用一般带着「装了才用」的判断；KubeJS 这类脚本与数据包里的引用不在 jar 里，同样看不到，所以界面把这一组叫「可能不再需要的前置」。有文件这一轮读不出索引（打不开文件这类暂时性读盘故障）时整份不报孤儿，记 warn；不是合法 zip 的文件记成空索引，单个 class 或内嵌 jar 的数据坏掉只跳过它，游戏同样加载不了它们。索引缓存在工作目录元数据目录下的 `mod-class-index.json`，判据与元数据缓存相同（文件名、大小、修改时间），格式号 1（`CACHE_SCHEMA`），号对不上整份重读；它与元数据缓存一样是派生数据，读不懂就重建，不进数据格式快照，不影响数据格式号。实测一个 94 个 jar 的 Forge 整合包首次建索引约 1 秒（调试构建），之后命中缓存约 35 毫秒。

Mod 页的移除（单个、批量与「移除这些前置」）都调 `remove_mod`，命令层把文件交给 `RecycleBin`，与删除实例同一机制，可以从回收站还原；卷宗条目照常摘掉，历史照常记一条移除事件。升级回滚撤掉启动器在那次升级里自己装进来的前置时用 `Unlink` 直接删。

检查更新（`check_updates`）顺带给卷宗回填来源：哈希反查只认得出文件是谁，`installed_as_dependency_of` 一律记 null，整合包导入或手动放进来的库因此都算成玩家主动装的，孤儿前置清理对它们无效。回填只看卷宗记为玩家主动装、又被卷宗里有身份的已启用或停用 Mod 当作必需前置的条目（只被本地文件依赖的不算候选，已有来源的不覆盖），问一次它们的工程信息，平台归为库的（Modrinth 的 `categories` 含 `library`，CurseForge 的分类含「API and Library」，id 421）回填为依赖方里磁盘文件名最小的有身份者的工程；不是库的（被 Iris 依赖的 Sodium）不补。Modrinth 只看 `categories`，只把 `library` 标在附加分类里的工程不回填。没有 CurseForge API key 时只跳过 CurseForge 来源的候选、记一条 info，与指纹反查同一约定，不连累整个检查。锁外联网、锁内只写：持着锁再看一眼，问平台期间文件已被移除、或来源已被别的操作写上的都不动。

前端的任务表里，新建实例、导入整合包、从其他启动器导入、补全实例与整合包的就地更新（含回滚与中断后的收尾）期间实例算「安装中」；其余挂在实例上的任务（装、更新 Mod 与资源，导出整合包）只算「改动中」，不挡启动。备份、导出与恢复存档的任务同样算「改动中」，但排队或进行中时挡启动（`state/selectors.ts` 的 `savesBusy`）：后端这期间占着 `backing_up`，与启动互斥。

前端调度（`state/tasks.ts` 的 `tasksToStart`）最多同时跑 3 个任务，并照后端的实例锁避开必然失败的组合：新建、导入、补全与同一实例（不分大小写）上的任何别的任务互斥，与运行中的、或排在它前面的任务互斥的留在队里，先到先做；装 Mod 与装资源彼此照常并行。同一实例上，存档任务（备份、导出、恢复）彼此互斥，存档任务与导出整合包也排开（后端只拒勾了存档的导出，这里不拆开导出参数，一律排开）；装数据包与装地图都往存档目录里写，与存档任务、导出整合包同样排开，彼此照常并行。`tasksToStart(tasks, sharedSaves)` 另收共用存档的实例集合（`sharedSavesKeys`，由实例列表里隔离结果为否的实例现取：实例的隔离随时能改，从任务日志恢复的任务也没有入队时的实例列表；隔离结果读不出的不算，拿不准时不排，撞上了后端照样拒绝，按 `instance_busy` 失败、可以重试）。共用存档的两个不同实例上，存档任务、导出整合包、装数据包或地图这三类之间同样排开（实例锁只管各自的实例，后端另外看共用存档的实例有没有在备份、恢复或读存档），两个备份不排开。带着共用存档转成隔离的升级（参数里有 `carryWorlds`）在这里按存档任务算：共用存档的别的实例装数据包或地图、导出整合包等它做完。「全部更新」剔掉这个实例上已有更新任务正在换的 Mod 文件（`modFilesBeingUpdated`，单个与组合任务都算，Mod 页「更换版本…」入队的也是 `update_mod`，同样算），一个都不剩时提示已在下载队列里。一次装进几个实例时，某个实例的安装计划失败不挡其余实例：排得上的照常排上并通知，最后再报出没排上的（只有一个时原样抛出它的错误）。装地图与另存地图的任务类别是 `world`，写进任务日志时折成 `world_restore`，读回时按命令（`install_resource`、`save_resource_file`）认回，道理同「复制实例与升级游戏版本」里的任务种类折叠。

运行中的下载类任务可以暂停（`state/tasks.ts` 的 `canPause`：`DOWNLOADS_WHEN_RUNNING` 为真的类别，整合包中断后的收尾除外，它只换回文件）。暂停着的任务状态是 `paused`：命令还在跑，照样占着并行名额与实例锁（`isStartedTask`），调度、实例的安装中与改动中、取消与关闭确认都把它当进行中；进度事件照收、速度记 0，命令可能就此返回（不下载的步骤照常做完），完成与失败照常落态。完成行的「用时」扣掉暂停的时长：任务记着已结束的各段暂停共计多久（`pausedMs`）与正在暂停的这一段的起点（`pausedAt`），继续、或暂停着就此结束（完成、失败、取消）时把这一段并进去；暂停时长随任务日志落盘（`paused_ms`，较早的日志没有这一项，读回为 0），起点不落盘。下载任务页、标题栏的下载快览、并行通道、实例概览的横幅与发现页的整合包面板把它的进度条画成 warn 色调，元信息与快览的速度位写「已暂停」，并行通道（compact 档不画这张卡，暂停与否看下面的列表行）在百分数前写「已暂停」、进度条的读屏名称也带上这一状态，整合包面板的进度行写「已暂停」加百分比，快览入口的读屏名称把暂停着的单列为几个已暂停、不算进「进行中」（角标数的仍是两者之和）；挂在实例上的安装、整合包更新与回滚暂停着时，侧栏固定实例的副行、主页最近卡的进度环（同样换成 warn 色调）、实例头图的安装标签、实例库卡片底栏与启动胶囊的标题写「已暂停」加百分比，不再写安装中，头图标签、卡片底栏的进度条、侧栏与卡片头像的进度环（同一枚环只换色调）和启动胶囊的进度填充同样换成 warn 色调；下载任务页的吞吐卡在开始了的都暂停着时标签写「下载已暂停」，入口的总进度环同理换色调。关闭确认在任务那句后面补一句其中几个已暂停（全都暂停着时不写「其中」）、暂停在关闭后不保留。暂停只在本次运行内有效：写任务日志时 `paused` 记为 `running`（`domain/adapt.ts` 的 `taskToRecord`，日志的取值不变，旧版本照样读得了），重启后与别的进行中任务一样按「关闭时中断」处理。组合任务逐项调命令，后端按 id 记着暂停（见「长任务」），下一项开始时直接暂停着。

批量装 Mod（`install_mods`）与批量更新 Mod（`update_mods`）是前端的组合任务，逐项调用 `install_mod`（补装缺少的前置时为 `install_missing_dependencies`）/ `update_mod`，在任务表里只占一行；逐项调用时带上项序号 `step`，前端按事件的 `step` 分项累计进度与字节，上一项晚到的进度只补那一项的字节，不推整体进度、不改速度，不带 `step` 或越界的进度直接报错。`install_mods` 的每项带 `asDependency`：安装计划带进来的前置为真，主项与带 `replaces` 的前置为假；`install_mod` 收到真时这一项也按前置落位，实例里已有同一个 Mod 就不装。`install_mod` 的出参 `kept` 列出因此没装的工程，前端不再单独装这几项，完成通知与任务详情也不把它们算进已安装的前置；一项都没装时改报已安装在实例中。批量更新按文件名逐项做，前面的 Mod 更新时会把它钉了版本的前置一并换掉（更新 Iris 时换掉 Sodium），所以 `update_mod` 带着 `step` 调用而 `file_name` 已不在 mods 目录里时不报错，返回 null，这一项跳过、不计入更新数，后面的照常更新。重试时先重查一次可更新项，按工程换成现在的文件名；装着的已是目标版本，或已不是入队时记的那一版（`fromVersionId`），同样跳过，不把随别的 Mod 换上的版本再往上更新。批量更新逐项累计各项 `update_mod` 返回的 `skipped`（新版本要的必需前置里没有照办的说明），去重后在完成时补一条 `warning` 通知（标题写实例名与前置条数，正文是各条说明，一条一句，带去下载任务页的「查看」动作），全文同时追加到任务详情：通知正文最多三行还会消失，详情里留一份；几项撞上同一个前置只说一次。中途失败或取消时前面已换好的几项的说明同样在停下时报出。单个 `update_mod` 任务完成后同样报出。后端不记运行中被取消的任务 id，所以组合任务的取消由前端在每开始一项前检查：已请求取消即以 `cancelled` 结束，停下前做完的几项已经落盘，相关缓存一并失效。整体进度在各项声明大小都已知时按字节折算（已做完各项的声明大小加当前项实际下载的字节），有一项大小未知时按项数折算，只进不退。单个任务连跑几批下载时每批从 0 计起，凡是画任务进度的地方（下载任务页、下载速览、启动胶囊、侧栏与卡片的进度环、实例概览）都用 `state/tasks.ts` 的 `progressTrack`（尝试 id 加批次总量）做进度平滑的标识：同一批内只进不退，换批或重试直接跳到新值。

新建与导入任务在实例目录装好之前，实例列表里是按入队上下文生成的占位项；任务结束（完成、失败或取消）后占位项留到这次结束触发的那次重扫落定，与扫描结果在同一次更新里交接：盘上有同名实例就由扫描项接替，没有就移除。否则实例先从列表里消失，外壳会把指向它的实例页路由剪掉。装到一半被重扫扫到的半成品目录还没写下版本 JSON 时，扫描项沿用入队时的版本与加载器。新建时单独安装的 OptiFine，占位项与安装中的扫描项同样按入队时的内容带上它的标签（写法同扫描结果，`1.20.1_HD_U_I6`）；与 Forge 一起装的放进 `mods`，装好后扫不出，安装期间也不给。装 Forge、NeoForge 加载器期间目录里有版本 JSON，但只合并了原版：有的老安装器处理器要从客户端 jar 旁边的版本 JSON 里读原版的库清单，这期间实例目录里的版本 JSON 一律换成只合并了原版的那份，扫到的是带安装标记的原版项；装成后由合并结果盖掉，没装成时还原成之前的样子（之前没有就删掉）。失败的新建在盘上留下带安装标记的目录时，「重试」改排补全（`repair_instance`）接替那一行：照原样重跑 `install_version` 会被重名检查拦下。重启后重试上次关闭时中断的新建或导入，入队上下文按命令参数补上，与当初入队时的一致。

`open_folder` 的目标里，`game_dir`、`data_dir`（数据目录）、`launcher_logs`（启动器日志目录）与 `downloads_dir`（系统的下载文件夹，找不到时报 `io`）不属于任何实例，`id` 传 `null`；其余目标都要实例 id。`logs` 是游戏自己写的日志目录；`session_logs`（`<实例>/.petalfall/logs`）是启动器记下的每局会话日志，崩溃页列的日志路径在这里。缺了就建出来，所以和打开工作子目录一样先占 `modifying`，实例正在改名或删除时报 `instance_busy`，不会建进即将被挪走的目录。`world` 与 `world_datapacks` 另带存档文件夹名，存档必须已存在；`world_datapacks` 是这个存档的 `datapacks` 文件夹，缺了同样占住实例建出来。

`detect_java` 的来源取 `managed`、`manual`、`registry`、`java_home`、`common_dir`、`path`，同一个可执行文件只按排在前面的来源出现一次。`missing_files` 列出缺失的运行时文件（相对 Java 根目录：`release`，Java 9 起的 `lib/modules`，Java 8 的 `lib/rt.jar`），非空的不参与自动选择；缺文件的托管运行时交给自动下载，已就绪的文件按 sha1 跳过，等于补齐。设置或实例里固定的 Java 不完整时照用，启动日志里警告一句。`add_java_path` 只收 java.exe 或 javaw.exe（javaw 按同目录的 java.exe 记，游戏由 java.exe 拉起），识别一次后拒绝缺运行时文件的（`java_runtime_incomplete`），其余问题报 `java_path_invalid`，`detail.reason` 区分；通过后记进 `config.json` 的 `extra_java_paths`，同一路径再加不落盘。`remove_java_path` 只删记录，被移除的正是默认 Java 时默认改回自动选择（`default_reset`）。`gpu_adapters` 经 DXGI 列出硬件显卡，标出 Windows 按高性能与省电偏好各挑哪一块，`switchable` 表示两者不是同一块；枚举失败报 `gpu_query_failed`。这三个命令都不碰实例目录，不经实例锁，也不带 `task_id`。

`check_java_updates` 比较托管目录 `runtime/<主版本>/` 里的各个运行时（取 `java -version` 答的版本）与 Mojang 运行时总清单上同一主版本的版本，列出清单上更新的。版本按五段比：主版本、次版本、安全更新号、紧急修复号、构建号，`21.0.13.1` 新于 `21.0.13`；清单的写法归一到同样五段，`21.0.13.1-1` 末尾是打包修订号、不参与比较，`16.0.1.9.1` 的第四段是构建号，`8u51` 即 `1.8.0_51`。没有托管运行时时不联网；有的话与 `update_java` 一样先确保持有未过期的测速结论（`prepare_sources`，有效期内不再测）再取总清单：只读已有结论时，结论一过期检查就按兜底顺序取清单，更新却现测一轮，两边可能落到不同的源，清单滞后的那个源会让更新答 `current`。`update_java` 是长任务（带 `task_id`）：新版本整份下载到数据目录的 `runtime-update/<主版本>/`，`java -version` 答得出、文件齐全后，把旧目录移到 `runtime-update/<主版本>.old-<Unix 毫秒>/`、新目录移进 `runtime/<主版本>/`，再删旧目录，路径不变，固定了这个 Java 的实例与显卡偏好照常有效。下载或验证失败时旧版本原样留着；有进程正从旧目录运行时（按进程的映像路径查，游戏、加载器安装器的处理器与落樱之外的程序都算）不替换，返回 `deferred`，已下载的文件留给下一次、按 sha1 跳过；已是清单上的版本时返回 `current`。系统里别处装的 Java 不碰。同一主版本的更新、下载（设置里手动下载、安装器取 Java）与启动时补齐按运行时目录排队（`java.rs` 的 `RUNTIME_TURNS`），一件做完另一件才动手，等的时候响应取消：补齐直接写进 `runtime/<主版本>/`，与更新交错时换目录那一步会失败，或者把补到一半的目录换走。前端在「自动下载 Java」开着时，启动 1 分钟后、之后每隔 12 小时与每次游戏全部退出后检查一次，没有游戏运行时把查到的新版本排成更新任务；设置的 Java 分区打开时（联网时）也检查一次，有新版本给「更新」按钮；开关关着时只有这一处检查。

`prefer_dedicated_gpu` 开着时，启动在定下 Java 之后、拉起游戏之前（`petalfall-core` 的 `gpu.rs`），把这次用的 java 可执行文件写进当前用户的 `Software\Microsoft\DirectX\UserGpuPreferences`（Windows 图形设置记按程序显卡偏好的位置）：值名是完整路径，取值里的 `GpuPreference` 改成 `2`（高性能），其余片段原样保留，已经是高性能时不写。写不进去只在启动日志里记一条警告，游戏按 Windows 默认的显卡启动；关掉开关不撤销已写的值。

启动前还会补全工作目录里的 `options.txt`（`petalfall-core` 的 `game_lang.rs`）：按 `follow_system_game_language` 让游戏语言跟随系统显示语言，并按 `skip_accessibility_onboarding` 跳过 Minecraft 第一次进游戏的无障碍引导。游戏自己不看系统语言，没有 `options.txt` 就是英文，现代版本第一次进游戏还要先走一遍引导。每一局启动都过这一步，所以新建、导入、补全出来的实例都覆盖；写的是实例实际的工作目录（隔离实例是 `versions/<实例名>`，不隔离的是游戏目录）。它放在启动流程里最后一个可取消的点之后、拉起 java 之前：取消或中途失败的启动不碰玩家的设置，这时资源索引也一定在本地了。

- 只补缺行：`lang:` 与 `onboardAccessibility:` 各自缺哪行补哪行，其余内容逐字节保留（文件不一定是 UTF-8，按字节处理），换行风格跟随原文件。已有的行是玩家、整合包或默认设置定下的，意思不动；唯一的例外是已有 `lang:` 的大小写要跟着这一局的版本走（见下）。整合包带来的游戏默认语言不在启动前改，在导入时处理（见下）。玩家在实例里建的符号链接与目录联接不跟随：`options.txt` 本身是链接时整份不动，也不去补模组的默认设置，启动日志里记一条说明；模组默认设置在工作目录之下的路径上有一级是链接时，链接后面的这份文件不往上写：有内容的、或那个位置上是个目录的，按下面「读不了」处理（不新建 `options.txt`），空的照样算进下面「在场的几份全是空的」，另有一份有内容时它在链接后面补不了；不新建 `options.txt` 时链接后面的每一份记一条说明而不记 warn；透过链接去看时读盘出错的不在此列，照普通的读不了记 warn；后面没有就当它不在；工作目录本身或它的上级是链接不算，硬链接认不出来，照普通文件补。
- 语言码：系统显示语言经 `sys-locale` 读出，再查这个版本的资源索引，不按版本号判断；写的是索引里的原样写法。索引里的语言文件在 `minecraft/lang/`（`legacy` 索引是 `lang/`），`realms/lang/` 不算，那是 Realms 界面的翻译，有它不等于游戏有这门语言。中文按简繁分：简体（`zh-Hans`、`zh-CN`、`zh-SG`）写 `zh_cn`，繁体（`zh-Hant`、`zh-TW`）写 `zh_tw`，`zh-HK`、`zh-MO` 先找 `zh_hk`、索引里没有就退 `zh_tw`。其余语言先试「语言加地区」，没有再退到一张语言默认地区表（只写把握大的，表外的语言猜一个地区不如保持英文）。落到游戏默认语言 `en_us` 的不写；读不出系统语言、版本没有资源索引、索引里没有这门语言时也不写，游戏保持英文，原因记进启动日志。pre-1.6 的版本语言在客户端 jar 里，索引查不到，同样归这一类。
- 大小写跟着版本走：默认隔离策略下原版实例共用一份 `options.txt`，而语言码的大小写 1.11 起从 `zh_CN` 变成 `zh_cn`。新版留下的 `zh_cn` 老版不认，老版写法的 `zh_CN` 碰上文件里新版的 `version:` 也不走游戏自己的小写迁移，两头都退回英文。所以已有的 `lang:` 只差大小写时换成这个版本索引里的写法，语言本身不变；这个版本没有的语言、非 UTF-8 的值原样留着。默认语言 `en_us` 不读索引，英文玩家的启动开销不变。
- 无障碍引导：`skip_accessibility_onboarding` 开着（默认）且缺 `onboardAccessibility:` 行时补 `onboardAccessibility:false`；关掉时不写，也不改已有的值。不认识这个键的旧版本会忽略这一行，所以不按版本区分。
- 关掉 `skip_accessibility_onboarding`、`options.txt` 又不存在或是空的（只有空白；开头的一个 UTF-8 BOM 不算内容，只有 BOM 或 BOM 加空白的也算空，下同）而要写语言时，语言前面多一行 `version:3319`：游戏的无障碍引导修复挂在数据版本 3319 上，加载 `options.txt` 时数据版本比它低的文件一律把引导标成走过，没有 `version:` 行按 0 算，只写了语言的新文件也在内，不写这一行的话关掉开关引导依然不弹，设置等于没用。比这个版本老的游戏遇到更高的声明版本什么也不做。空的已有文件与新文件一样处理，里面同样没有要迁移的内容。关着开关时，凡是会让游戏读到一份空设置文件的情形，没有语言可写也写上这一行：`options.txt` 已经在而是空的，就写进它；在场的模组默认设置全是空的，就新建一份只有这一行的 `options.txt` 挡在前面，不然模组会把空文件铺过去；启动日志里记一条说明。`options.txt` 不存在、也没有东西会被铺过来时不为这一行新建文件，游戏没有设置文件时自己会弹引导。有内容的已有文件不加这一行：声明版本会让它跳过自己需要的迁移，引导弹不弹由它自己的版本决定。
- 模组的默认设置：`options.txt` 不存在、但 `config/yosbr/options.txt`（YOSBR）、`config/defaultoptions/options.txt` 或 `config/defaultoptions/extra/options.txt`（Default Options）存在时，不新建 `options.txt`，缺的行按上面同一套规则补进模组那份文件（有几份就各补各的），并记一条 info。这两个模组只在 `options.txt` 不存在时才把默认设置铺过去，启动器抢先写一份，整合包作者调好的设置就全作废了；补进模组那份文件，语言就随作者的设置一起铺进 `options.txt`。那份文件算已有的文件，有内容的不加 `version:3319`，空的那份照上一条加。在场的几份全是空的（只有空白的）才算没有：YOSBR 每次启动都会建一份空的 `config/yosbr/options.txt`，整合包常把它原样带进来，里面没有作者的设置，模组铺过去的也只是一份空文件，这时与没有它一样照常新建 `options.txt`，空文件不动；整合包的默认设置里只有一行游戏默认语言、导入时被去掉后成了空文件的，也是这样。只要有一份有内容，在场的每一份连同空的都补：哪一份先被铺成 `options.txt` 由模组说了算（YOSBR 在加载器初始化时就铺，早于 Default Options），漏掉先铺的那份，铺出来的 `options.txt` 里就没有语言。Default Options 的 `extra/` 是它 1.18 起的目录，里面的文件按相对路径整份铺到游戏目录，同样是目标不存在才铺；它与模组自己的 `options.txt` 谁先铺随模组版本而变，先铺的那份成为 `options.txt`，所以两份都补。只认这三个路径：别的模组放在 `config/<模组>/options.txt` 的是它自己的配置，不是游戏设置。模组那份文件读不了时照下面的做法记 warn，不当成没有而去新建 `options.txt`；说不清它有没有内容，按有算，读得了的其余几份照补。某一份写不进去时同样只记这一份的 warn，其余几份照补。补进这几份文件的行是按本机的系统语言与启动器设置补的，逐字的整行（不含行尾，`version:3319` 也在内）按文件记进工作目录元数据目录里的 `filled-options.json`（`FilledLines`，内容形如 `{"files": {"config/yosbr/options.txt": ["lang:zh_cn", "onboardAccessibility:false"]}}`；隔离实例在 `versions/<实例名>/.petalfall/`，不隔离的在游戏目录的 `.petalfall/`，与那几份文件同在一个工作目录），供导出整合包时去掉（见「导入与导出整合包」）。同一份文件以后又补了行就并进去，已记的不重复记；什么都没补时不建也不改写这个文件，补进 `options.txt` 的行不记。记账读不懂或写不进去只记 warn，读不懂的不覆盖，补上的行也不撤回。
- 整合包自带的默认语言：导入整合包时（`modpack.rs`，解出覆盖文件之后、套默认设置之前），`options.txt` 与上面三份模组默认设置里的 `lang:` 行如果写的全是游戏默认语言 `en_us`（不分大小写），就把这些行去掉，其余字节不动（`drop_pack_default_language`）。整合包里的 `lang:en_us` 多半是作者把自己的 `options.txt` 整份带进来的，不是特意让玩家用英文；缺 `lang:` 时游戏用的就是默认语言，去掉它不改变游戏读到的结果，只是让启动前的补全按系统语言来。写着别的语言的是作者有意选的，原样保留；默认语言与别的语言并存的文件也不动，游戏取后一行，去掉哪行都可能改变结果。只在导入的那一刻做：这时文件一定来自整合包，之后再出现的 `lang:en_us` 可能是玩家自己在游戏里选的，启动前一律不改。默认设置（模板）里的 `options.txt` 是玩家自己存下的，在这一步之后才补进实例，不在此列。紧接着这一步，整合包带来的 `options.txt` 是空的（只有空白）就整份删掉（`remove_blank_options_file`），本来就空的、去掉这些行后变空的都算，所以不看语言开关：空文件留着，游戏把它当老设置、直接把无障碍引导标成走过，模组见它已经在就不铺默认设置，套默认设置也当它是包里自带的；模组那三份照旧留成空文件，补全与套默认设置都按空的处理。位置上不是普通文件的（整合包在那里放了个目录）没有行可去，跳过。这一步的读写失败与导入的其他步骤一样让导入失败。
- 语言开关：`follow_system_game_language` 关掉后，启动前不补 `lang:`（启动日志里记一条说明），导入时也不去掉默认语言行。引导那一行与大小写改写照旧：改写只是让文件里已有的语言在这一局的版本继续生效，不是替玩家选语言。
- 写不进去不拦启动：读写 `options.txt` 失败、资源索引读不出来都只在启动日志里记一条 warn（带完整原因链），按现有设置启动。索引读不出来只算语言这一项没做成，引导那一行照写。这是省玩家改一次语言、走一遍引导的便利项，不值得为它让这一局起不来。落盘走原子写入。

### 复制实例与升级游戏版本

复制实例（`preview_instance_clone`、`clone_instance`）在同一游戏目录内整份复制实例目录：先复制到 `<游戏目录>/.petalfall/cloning/<token>/instance`，在暂存里把 `<id>.json` 的版本 id 改成新名字并改名为 `<新名字>.json`、`<id>.jar` 改名为 `<新名字>.jar`，把暂存目录的创建时间改成此刻（实例库按复制时刻排序），再以不覆盖的改名换位到 `versions/<新名字>`。卷宗、Mod 历史、实例设置、封面与整合包记录随目录复制。不随复制的全部规则在 `instance_clone::excluded_from_clone`：`<id>-natives`（启动时重建）、`.petalfall/logs`、`.petalfall/last-crash.json`、`.petalfall/incomplete.json`、`.petalfall/staging`、`.petalfall/vanilla.json`（安装暂存）、`.petalfall/upgrade.json` 与 `.petalfall/upgrade/`（升级记录与快照只属于原实例）、`.petalfall/launch-hooks.json`（启动前后命令与环境变量只由玩家为这个实例亲手填写，复制出的实例要另填）、`.petalfall/settings-backup/`（应用游戏设置前留的备份只属于原实例），以及以改名暂存后缀结尾的条目。游玩记录与存档备份在实例目录之外，同样不随复制。预检列出拦截项：实例未就绪（有未完成标记或版本 JSON 读不出来）、要复制的部分里有符号链接或目录联接（共用截图的联接除外，它也不随复制，见「资源库」）、游戏目录所在盘剩余空间不够（含 256 MiB 余量）。未隔离的实例也能复制，副本与原实例共用游戏目录根下的 mods 与 saves。复制失败或取消时删掉暂存，`versions/` 下不留新目录；进程被硬杀留下的暂存在下一次复制开工时清掉。复制成功后去掉配置里与新名字同名的旧侧栏固定。

升级游戏版本（`preview_instance_upgrade`、`upgrade_instance`）把实例就地换成新的游戏版本或加载器（含原版与加载器互换），并按玩家的选择更新、停用 Mod。预检先判不联网的拦截项（未就绪、未隔离、有别的实例以它为基底、装着 OptiFine 或 LiteLoader、读不出当前的版本、目标与当前完全相同），再逐个 Mod 向平台查目标上的版本（`mod_migration::plan_mod_migration`）；不隔离的实例不查，共用的 mods 不属于它；游戏版本与加载器种类都不变、只换加载器版本时不查，全部保持不变：已装的 Mod 就是在这上面跑着的，而经 Connector 运行的 Fabric Mod、平台上只标了相近游戏版本的 Mod 按目标筛不出来，会判成未适配、默认停用。结论分保持不变、更新到某版本（不完全匹配时标未核实）、未适配、无法识别（卷宗里没有来源）与查询失败。mods 里的 OptiFine（与 Forge 或 NeoForge 一起安装的、手动放进来的）没有来源，按 jar 的内容认（`compat::is_optifine_jar`：mods.toml 的 mod_id，老版没有描述文件时看 jar 里 OptiFine 自己写的版本号，改过文件名也认得出），预检的每一行带 `optifine` 标明；换了游戏版本时它判未适配、默认停用，界面在这一行写明需另行安装适用于目标版本的 OptiFine，游戏版本不变时照旧判无法识别（只换加载器版本时与其他 Mod 一样保持不变）。单个 Mod 查询失败不让整次失败，原因是 `{ kind: "truncated" }`（平台上的版本过多，未能全部读取，读到的部分里没有适配目标的）或 `{ kind: "error", error }`（查询报错，`error` 与命令错误同形状）。界面默认「在副本上升级」：前端先入队复制、再在副本名上入队升级，升级与复制互斥、排在它后面，复制失败或取消时随之取消（`state/tasks.ts` 的 `strandedByClone`）。实例不隔离时，弹窗与安装加载器一样列出共用的存档（默认全选），两种升级方式都带着勾选的存档先转成隔离再升级（`carry_worlds`，见下一段），「未隔离」不再拦着；在副本上升级时副本复制出来同样不隔离，转的是副本，原实例不动。从崩溃页的「更新加载器」打开时，目标预选为当前游戏版本与推荐的加载器版本，并改为就地升级。就地升级时（`backup_worlds` 为 true）开工前逐个存档做一份手动种类的备份，任一失败整次不开工、什么都没改。

原版实例的 Mod 页与概览的 Mod 卡上有「安装加载器」（`pages/instance/AddLoaderModal.tsx`）：选加载器与它的版本（默认推荐版），目标是当前游戏版本加这个加载器，入队的是同一套升级任务（默认就地，也可以在副本上），界面不另做一套。被别的实例当作基底时就地安装被「有依赖」拦下，弹窗里有与升级相同的「在副本上安装」（默认关）：先复制、再为副本安装，原实例与依赖它的实例都不动，被依赖不再拦着。任务参数另带 `addLoader: true`（后端不读，在副本上安装时同样带）：任务行的标题、详情与类别（归在「加载器」）和失败通知据此写成安装加载器，与开始、完成通知一致，改名与从任务日志恢复的任务照样认得。不隔离的实例（默认档位下的原版正式版）存档、Mod 与设置都在游戏目录根下，与别的实例共用，升级的拦截项里有「未隔离」。`upgrade_instance` 带上 `carry_worlds`（要带走的共用存档文件夹名，可以为空）时先转成隔离再升级（`upgrade_carry.rs`）：选中的存档从游戏目录的 saves 复制进实例自己的 saves（与复制存档同一套，期间与这些存档的备份、恢复、导出排队，不复制 `session.lock`，重名加序号），游戏目录根下的游戏设置文件复制进实例目录（与切换隔离同一张白名单 `TEMPLATE_FILES`：`options.txt`、`servers.dat` 与 OptiFine 的 `optionsof.txt`、`optionsshaders.txt`，没有的不带；实例目录里原有的先留在内存里），实例设置的隔离改为开启，然后照常升级，开工时跳过「未隔离」这一项。共用目录里的原件不动，所以这时不另做存档备份。升级失败或取消时，按升级记录退回之后再撤掉转隔离：删掉复制进来的存档（实例的 saves 是这一步建的就一并删掉），带过去的设置文件放回原样或删掉，隔离设回原值，再报原错；撤不干净时报错里写明原错与没撤完的那一步。进程在中途被结束时不撤：实例停在已隔离、带着副本的状态，照样能用，原件都在。升级成功后隔离保持开启，回滚升级也不改回。带 `carry_worlds` 时命令占住实例之后先查共用存档此刻能读：共用这份存档的别的实例正开着游戏，或正往存档里装数据包时报 `instance_busy`（`ensure_shared_saves_readable`，与备份存档同一口径）；反过来，复制期间共用这份存档的别的实例启动、往存档里装数据包、带存档导出整合包也报 `instance_busy`，`detail.activity` 为 `upgrading`（`ensure_shared_worlds_settled` 把还不隔离、在升级的实例与在备份的同样看待）。已经隔离的实例给 `carry_worlds` 时忽略它，照常就地升级。前端在弹窗里列出共用的存档（默认全选，与升级弹窗共用 `pages/instance/CarryWorlds.tsx`），写明哪些一并复制、共用文件夹里的 Mod、资源包、光影与 config 不会复制，装好后通知带「去发现」，Mod 页随实例重扫换成 Mod 列表；入口在实例忙时与升级同样不可用，读不出游戏版本时也不可用。单独装着 OptiFine 或 LiteLoader 的实例主加载器同样算原版，但预检必定按 `external_loader` 拦下：入口不等预检直接不可用，原因与那条拦截项同一句（`AddLoaderModal.tsx` 的 `addLoaderReason`），Mod 页与概览 Mod 卡的说明换成已安装什么、请新建带加载器的实例；头图菜单的「升级游戏版本」与崩溃页的「更新加载器」同样不等预检（`ops.tsx` 的 `upgradeEntryReason`），回滚升级不受这一条限制。

升级的执行顺序：重新判拦截项，备份存档，写升级记录并把 `<id>.json`、`<id>.jar`、`.petalfall/install-record.json` 存进快照，写 `Install` 种类的未完成标记（规格是升级前的：进程被硬杀时补全按它装回，Mod 还没动，两边一致），按目标装进同一目录（`install_instance_reporting`，与新建同一套步骤），清标记、记录改为 `migrating`，逐个更新 Mod（更新失败的停用并计入失败），停用玩家选的，记下这次写进历史的事件 id，记录改为 `done`。安装失败或取消时按记录退回：三样文件从快照放回、开工前没有的删掉，Mod 未动，清掉标记与记录，再报原错（取消报 `cancelled`）。迁移阶段每做完一个 Mod 就保存一次记录，中途被杀时「回滚升级」照记录里已做的部分退回。升级不走 `TaskHandle::run`：退回必须做完，宽限期满丢掉 future 会留下装了一半的实例。

升级记录在 `.petalfall/upgrade.json`（`UpgradeRecord`，自带 `version: 1`，读到别的值按读不懂处理），快照在 `.petalfall/upgrade/`（`version.json`、`client.jar`、`install-record.json`，文件名不带实例 id，实例改名后照样对得上）。只保留最近一次升级：下一次升级开工时删掉旧的记录与快照。每个迁移的 Mod 在历史里是一条普通的更新事件，可在 Mod 历史里单条回滚。整次回滚（`get_upgrade_record`、`revert_instance_upgrade`，普通命令，以 `upgrading` 占住实例）的前提：有记录；记录为 `done` 时，当前安装记录的游戏版本、加载器与加载器版本与记录的目标一致；本次的更新事件之后没有再被改动（`rollback_checks`）。记录不是 `done`（升级途中进程被杀）时不比当前版本，直接退回。满足时按事件倒序回滚更新、删掉随更新装进来的依赖、重新启用这次停用的 Mod，放回三样快照，删记录与快照；不满足报 `upgrade_not_revertible`。存档不回滚：被新版本游戏打开过的世界已升级格式，就地升级前的备份是唯一退路，界面在升级弹窗与回滚确认框里写明。资源包、光影与数据包不随升级更新。

任务种类折叠：前端为两者各加一个类别（`instance_clone`、`instance_upgrade`），写进任务日志时折成旧类别（复制折成 `instance_move`，升级折成 `repair`，`domain/adapt.ts` 的 `JOURNAL_KIND`），读回时按命令认回；命令与记录里的类别对不上时报错，按契约破了处理。旧版本照常读这份日志，只是把这两类任务显示成移动、补全，重试时报不可重放的命令，所以不为任务日志加数据格式号。

### 存档备份

备份放在游戏目录的元数据区（路径见「磁盘布局」），不放进实例目录：删除实例、重装启动器都不会带走备份，而且与存档同盘。`petalfall-instance` 的 `world_backup` 只做文件操作，`petalfall-core` 的 `world_backup.rs` 负责解析存档归属、进程内排队、进度与取消。快照之间共享两把锁：按存档备份目录的锁在整个备份、恢复、导出、删除期间持有，备份根的锁在清单读改写与清理期间持有。导出已有的备份（`export_world_backup_archive`）只在核对清单、打开压缩包时持有这两把锁，复制期间都不占：复制到慢盘要几分钟，不能让同一游戏目录里的其他备份一直等着；期间这份备份被删除或清理，导出的仍是完整内容。从别处找回要同时持来源与目标两个存档备份目录的锁，按路径排序后再拿，两次找回互以对方为来源时不会互等。不隔离的实例共用同一份存档，靠它们排队，等锁期间响应取消。

| 命令 | 长任务 | 占用 | 说明 |
| --- | --- | --- | --- |
| `backup_world` | 是 | `backing_up` | 手动备份 `saves/<world>`，出参 `{ backup, pruned }` |
| `list_world_backups` | 否 | 不占 | 新的在前；存档文件夹已经不在也照常列出；`scope` 为 `instance` 或 `shared` |
| `list_all_world_backups` | 否 | 不占 | 当前游戏目录下全部来源的备份，不要求有可用的实例；出参 `{ backups_dir, worlds, unreadable }`，按最近一份备份从新到旧，同名存档按来源分开。每项带 `source`（形状同 `list_recoverable_worlds`）、`source_exists`（来源实例此刻在不在实例库里，共用存档恒为真）与备份表；清单无法解析的存档目录记进 `unreadable` |
| `open_world_backups_dir` | 否 | 不占 | 打开当前游戏目录的备份根，缺了就建出来；不收路径，系统打不开报 `open_failed` |
| `list_recoverable_worlds` | 否 | 不占 | 实例能找回的存档：它那份存档里文件夹已经不在的（`missing`）在前，其余实例（含已删除的，`instance_deleted`）与共用存档的在后，两组各按最近一份备份从新到旧；每项带 `source`（`{ scope: "instance", id }` 或 `{ scope: "shared" }`）与备份表。清单无法解析的存档目录记进 `unreadable`，不拦住其余的 |
| `restore_world_backup` | 是 | `backing_up` | 用一份备份替换现在的存档，出参 `{ world, previous_in_recycle_bin }`。带可选的 `source`（照抄 `list_recoverable_worlds` 的来源）时改为找回：`world` 与 `file` 指来源名下的那份备份，恢复成实例 `id` 的新存档，从不替换已有的存档；已有同名存档文件夹时按游戏的写法另起「world (1)」，出参的 `world` 是实际的文件夹名。来源是别的隔离实例时另以 `modifying` 占住它，挡开它的改名、删除与移动，不挡它的游戏 |
| `delete_world_backup` | 否 | `modifying` | zip 移入回收站再从清单摘掉；只碰备份区，与同一存档的备份、恢复由门面排队 |
| `delete_source_world_backup` | 否 | 来源实例 `modifying`，共用存档不占 | 按来源（`source`、`world`、`file`）删除一份备份，做法同 `delete_world_backup`；来源实例已删除也能删，照样占住它的名字 |
| `export_world` | 是 | `backing_up` | 打包到系统保存对话框选的 `.zip`，已存在则覆盖；出参 `{ path, size_bytes }`，写成的路径记进 `ExportedFiles`，「打开所在文件夹」才放行 |
| `export_world_backup_archive` | 是 | 来源实例 `modifying`，共用存档不占 | 把一份已有的备份原样复制到系统保存对话框选的 `.zip`，已存在则覆盖；入参 `taskId`、`gameDir`、`source`、`world`、`file`、`destination`，出参 `{ path, size_bytes }`，写成的路径同样记进 `ExportedFiles`。不读存档，来源实例已删除或游戏开着都能导出；先写同目录的临时文件，写完才换上，取消或失败时删掉临时文件，原有的文件不变。`destination` 落在备份区里报 `invalid_argument`（`reason` 为 `dest_inside_world`） |

`backup_world`、`restore_world_backup` 与 `export_world` 开头相同（`begin_world_task`）：占住 `backing_up`，查共用存档有没有被别的实例的游戏占着，恢复还要查有没有导出整合包在读存档，最后登记任务。被拒的调用不占任务 id。

- 打包：一层存档文件夹加其内容，deflate 压缩，跳过 `session.lock`（游戏持有排他锁，读不出来，恢复后游戏也会重建）。存档里有符号链接、目录联接或名字不是合法 Unicode 的项（存档文件夹自己的名字也算）时拒绝打包，报 `world_entry_unpackable`（`rule` 分别为 `symlink`、`not_unicode`），什么都不写；写 zip 失败（包括 zip 库自己报的错）按读写失败报，不报 `world_backup_corrupt`。备份先写 `.part`，打包前先确认清单读得懂，打完记不进清单时删掉刚打好的 zip 再报错。存档是否被游戏打开靠试拿 `session.lock` 的排他锁判断（`world_in_use`）：1.16 起游戏持有这把锁，更早的版本探测不到，靠实例互斥兜底。
- 恢复：先把条目全部校验一遍（越界、绝对路径、盘符、符号链接、以点或空格结尾或含 Windows 不允许字符的名字、这台机器的系统会当成设备的名字、多个顶层目录都拒绝，报 `world_backup_corrupt`；设备名问系统而不按写死的名单，较新的 Windows 11 上 aux.lua、con.txt 都是普通文件），解到同级临时目录 `<saves>/<存档>.petalfall-restore`，确认 level.dat 读得出，再把现在的存档交给回收站，最后改名就位。取消或失败时现在的存档原样不动。原存档已进回收站、改名失败时报 `world_restore_incomplete`，临时目录保留。
- 自动备份：`world_backup.auto` 开着时，游戏退出后监控任务经 `ChainGuard::into_backup` 把实例的 `running` 原地转成 `backing_up`（基底当即放开），从会话表放开这一局，推 `petalfall://game-exit`，再备份这一局进过的存档（level.dat 修改时刻晚于会话开始，`auto_backup_after_session`），做完才放开实例，推 `petalfall://world-backup`。备份由监控任务在落樱进程里做，所以「游戏启动后」选了关闭落樱、且进程已退出时不会发生（有进行中的任务时关闭降级为最小化，那一局仍会备份，前端按不会算：说少了只是多一句提醒，说多了玩家就没了备份；判定数的是全部活动任务，打包、备份这类本地任务也算）；前端用 `domain/rules.ts` 的 `autoBackupOutcome` 区分 `runs` / `off` / `skipped`，设置页与存档页的说法都按它分支。这条事件每局都推，没进过存档时两个列表都空：前端靠它知道实例已放开。自动备份不是前端发起的任务，不挂取消令牌。单个存档失败只进 `failed`，整场没能开始时 `world` 为 `*`，都记 error 日志。
- 保留策略（`plan_prune`）：只在自动备份开着时清理，只删自动备份。先按每个存档留最新的 `keep_per_world` 份，全部备份（含手动）总量仍超过 `max_total_gb` 时，按时间从旧到新继续删自动备份，直到不超或没有可删的。刚写成的那一份不删。清理失败只发一条告警，下次再试。`update_config` 收 `worldBackup` 时校验 `keep_per_world` 为 1 到 50、`max_total_gb` 为 1 到 1000，超出报 `invalid_argument`（`detail` 为 `{ field, value }`）。
- 改名与删除：隔离实例改名时 `instances/<旧名>` 并进 `instances/<新名>`（`merge_scope_dir`，撞名时毫秒加 1），共用存档的备份不动。没挪成报 `world_backups_not_moved`。删除实例不删备份，`preview_instance_deletion` 带上 `backups_dir` 与 `backup_count`；这些备份之后经 `list_recoverable_worlds` 列给别的实例，可以找回。
- 备份路径里的链接（`check_backup_path`）：`.petalfall` 与 `.petalfall/backups` 可以是目录联接，玩家会这样把备份挪到别的盘；联接指向的位置不存在（那块盘没接上）时，`list_all_world_backups`、`open_world_backups_dir`、删除备份与导出已有的备份都按读写失败报，不当成没有备份。备份根以下的各级文件夹、清单与 zip 有一处是联接或符号链接，删除与导出已有的备份就拒绝，同样按读写失败报。

设置页的「管理全部备份…」弹窗（`pages/settings/sections/GlobalBackupsModal.tsx`）列出 `list_all_world_backups` 的结果，导出与删除走 `export_world_backup_archive`、`delete_source_world_backup`，恢复走带 `source` 的 `restore_world_backup`。前端的任务类型是 `world_backup`（备份存档、导出存档与导出已有的备份）与 `world_restore`。

### 存档的导入、复制、改名与移到回收站

文件层在 `petalfall-instance` 的 `world_source.rs`（找存档、暂存、就位）与 `level.rs`（改 LevelName），门面在 `petalfall-core` 的 `worlds.rs`，命令在外壳的 `commands/worlds.rs`。

| 命令 | 长任务 | 占用 | 说明 |
| --- | --- | --- | --- |
| `find_importable_worlds` | 否 | 不占 | `source` 是 `.zip` 或文件夹的绝对路径；列出 level.dat 所在的那一层（压缩包里 level.dat 的大小写不论，外面套几层都认，最深 5 层），一个包里几个都列；出参每项 `{ path, folder, name, mode, last_played, game_version, size_bytes }`，`path` 是来源里的位置，来源本身就是存档时为空串 |
| `import_worlds` | 是 | `backing_up` | 把选中的几个（`worlds` 为 `path` 的列表）放进实例的 saves，出参 `{ folders }`，与传入一一对应 |
| `copy_worlds` | 是 | 两边都 `backing_up` | 把实例的几个存档（文件夹名）复制到 `target`（可以就是它自己），出参 `{ folders }` |
| `rename_world` | 否 | `backing_up`，要换掉存档 | 只改 level.dat 的 `Data.LevelName`（没有时补上），存档文件夹名不动；名字去掉首尾空白后不能为空、不超过 128 个 UTF-16 码元、不含控制字符，否则报 `invalid_argument`（`field` 为 `level_name`，`reason` 为 `empty`、`too_long`、`control_char`） |
| `trash_world` | 否 | `backing_up`，要换掉存档 | 存档文件夹交给回收站，它的备份不动 |
| `preview_isolation_switch` | 否 | 不占 | 把实例的隔离设置改成 `isolation`（`follow_global`、`enabled`、`disabled`）会不会换工作目录：不换为 null，换了给 `{ from_saves, to_saves, worlds, settings_files }`，`worlds` 是原位置的存档（同 `list_instance_content` 的存档项），`settings_files` 是原位置有的游戏设置文件（模板白名单里的那几个） |
| `switch_isolation` | 是 | `backing_up` | 先把选中的存档（`worlds`，文件夹名）从原位置复制到新位置，`carry_settings` 为真时把原位置的游戏设置文件一并复制（覆盖新位置的同名文件），都成了才写隔离设置；复制失败时设置不动。出参 `{ folders }` |

- 导入与复制都先写暂存目录 `<目标 saves>/import-<毫秒>.petalfall-restore`（存档列表藏起以这个后缀结尾的条目），全部写完再逐个改名就位。目标里已有同名的（不分大小写，查不了的也算占用）时依次试 `<名字> (1)`、`<名字> (2)`，不覆盖。暂存目录不论成败都删掉；就位到一半失败时已放好的留着。取消在写暂存期间生效。
- 压缩包的条目沿用恢复备份的校验（越界、绝对路径、盘符、符号链接、Windows 不允许的名字），条目名按整合包导入的同一套解码认出 GBK 等旧编码。文件夹来源逐段校验路径，存档被游戏打开着报 `world_in_use`，存档里有符号链接、或名字不是合法 Unicode 的项，按条目不安全拒绝（`rule` 分别为 `symlink`、`not_unicode`）。`session.lock` 一律不带过去。
- 来源用不了报 `world_unusable`，`detail.problem` 为 `archive`（压缩包读不了）、`no_world`（没有 level.dat）、`level`（level.dat 读不懂）、`entry`（有不安全的条目）、`gone`（选中的已经不在）。
- `Petalfall::copy_worlds(from_saves, worlds, to_saves, events)` 是公开的复制接口，只做文件复制、不占实例，调用方自己占锁；`copy_worlds` 命令经 `copy_worlds_between` 调它。
- 切换隔离：只有从共用的 `.minecraft` 换到实例自己的文件夹时原位置才可能有存档（隔离着的实例文件夹里有存档时强制隔离，换不回去）。原位置的存档与设置文件只复制、不删。设置在复制完之后重读，只改 `isolation` 一项。实例列表的 `InstanceDto.isolation` 是设置里的值（不是生效值，生效值见 `isolated`），设置读不出时为 null。
- 前端：概览存档卡头的「导入存档」可选压缩包或文件夹，存档行菜单加「复制存档」「重命名」「移到回收站」。导入与复制是下载任务里的 `world_import`、`world_copy`（切换隔离的 `switch_isolation` 也记作 `world_copy`），写进任务日志时分别折成 `world_restore`、`world_backup`，读回时按命令认回。实例设置的版本隔离一行改成会换到实例自己文件夹的值、而共用处有存档或游戏设置文件时，先弹窗写出两处位置，勾选要复制的存档与是否带上游戏设置（实例列表里存档数为 0 时先读一次 `preview_isolation_switch`，两样都没有才直接写设置），「复制并切换」走 `switch_isolation`，「直接切换」只写设置；任务排着或在跑时这一行不可改。全局隔离档位改动会让跟随全局、此刻共用存档且共用处有存档的实例换到自己的文件夹，或让跟随全局、此刻按档位隔离且实例文件夹的 mods 与 saves 里都没有内容的实例换回共用目录时，先确认并分别写出两种实例的个数（换回共用的说明它们文件夹里的 config 与游戏设置将不再生效），不替它们搬存档与设置。勾选存档的共用件是 `pages/shared/world-picker`。存档的 level.dat 里写着更新的游戏版本、目标实例较旧时，导入与复制的弹窗给一句提醒（按版本清单的先后比，任一方不在清单里不提醒）。复制的目标与本实例都不隔离时，复制进的就是同一个存档文件夹：弹窗按复制到本实例处理，不给版本提醒，另说明两者共用存档。

### 实例截图

截图在实例此刻工作目录的 `screenshots/` 下（不隔离的实例共用游戏目录里那一份），只看这一层的 png、jpg、jpeg 文件（`petalfall-instance` 的 `screenshots.rs`），按修改时刻新的在前，同一时刻按文件名倒序；目录不在时为空。前端只传实例 id 与文件名，文件名不是单段图片文件名（`is_screenshot_file_name`）时报 `invalid_argument`（`field` 为 `file_name`，`reason` 为 `unsafe`）；列表之后截图已被删掉或改名时，定位、复制与设为卡面背景报 `invalid_argument`（`reason` 为 `screenshot_missing`，`detail.file_name` 为文件名）。

| 命令 | 长任务 | 占用 | 说明 |
| --- | --- | --- | --- |
| `list_screenshots` | 否 | 不占 | 每张给 `{ file_name, size_bytes, taken_at, key, width, height }`；宽高只读文件头，读不懂（坏文件、游戏还没写完）时为 null |
| `reveal_screenshot` | 否 | 不占 | 在资源管理器里定位并选中；系统打不开报 `open_failed` |
| `copy_screenshot` | 否 | 不占 | 解码后以 `CF_DIB` 放进系统剪贴板，原文件是 PNG 时另放一份原样的 `PNG` 格式；解码限额与报错同卡面图片的导入，剪贴板被别的程序占着、写不进去报 `clipboard_failed` |
| `set_screenshot_as_cover` | 否 | `modifying` | 走 `import_cover_image` 的背景位 |
| `trash_screenshots` | 否 | `modifying` | 移至回收站，返回实际移走的张数，已经不在的跳过；文件名有一个不合规就什么都不动 |

列截图时把每张登记给材质协议：键是 `sha1(路径、大小、修改时刻)`，文件改过键就跟着变，缓存不会给出旧图。`/shot/<键>` 原样给文件；`/shot-thumb/<键>` 给长边 480 的 JPEG，第一次取时生成：PNG 逐行解码、边解边按面积平均缩小，不整幅解码，也不受卡面图片 8192 像素的边长上限；JPEG 用 `jpeg-decoder` 在解码时就按 1/2、1/4、1/8 缩小（取长边仍不短于 480 的最小一档），再按面积平均缩到位，同样不受边长上限，只看解码要的内存：各分量平面与输出按缩小后的尺寸、渐进式另加原尺寸的系数，合计不超过卡面图片导入的 256 MiB，无损 JPEG 不支持；这样解不了的 JPEG（文件截断或缺结尾标记，`jpeg-decoder` 读到末尾即报错；估出的内存超限）退回 image 整幅解码，限额同卡面图片的导入，截断的部分由 image 的解码器补齐；隔行扫描的 PNG 整幅解码，限额同卡面图片的导入。缓存在数据目录的 `cache/shots/`，同时现做的张数取核数的一半、限在 1 到 4。启动时与远程缩略图一样清理：30 天没取过的删掉，总量超过 256 MB 时从最久没用的删起。文件头的尺寸并行读，读过的随登记表留在内存里。前端按 `content:<id>:shots` 缓存列表，游戏退出时随实例内容一起失效，打开截图窗口时重读一次；网格是虚拟列表，缩略图在视口附近停够 150 ms 才取，快速滚过的格子不排进生成的队列，格子卸载时没取完的请求随之中止。截图窗口标题行右侧的「选择」进入多选、「完成」退出，直接勾选缩略图上的复选框同样进入多选；批量移至回收站成功后自动退出多选。

### 资源库

侧栏的「资源库」把当前游戏目录下全部实例的资源包、光影与截图合在一起管理。命令在 `commands/resource_hub.rs`，门面在 `petalfall-core` 的 `resource_hub.rs` 与它的 `catalog`（归并）、`edits`（改动）、`storage`（硬链接）三个子模块。

| 命令 | 占用 | 说明 |
| --- | --- | --- |
| `list_global_packs(kind)` | 不占 | 共享池与全部实例的资源包或光影，出参 `{ items, total_items, pooled_items, total_reclaimable_bytes, shared_folders, unreadable }` |
| `import_shared_packs` | `modifying` | 把本地 `.zip` 复制进共享池，再挂载到选中的实例 |
| `promote_pack_to_shared` | `modifying` | 把某个实例的包收进共享池，再挂载到选中的实例 |
| `set_shared_pack_instances` | `modifying` | 按给出的名单调整一个包挂载到哪些实例，不在名单里的移除 |
| `deduplicate_packs_to_shared` | `modifying` | 把内容相同的包并成一份，出参 `{ merged_packs, replaced_copies, reclaimed_bytes }` |
| `remove_global_pack` | `modifying` | 把点名的实例里的包、共享池里的主文件移至回收站 |
| `list_all_screenshots` | 不占 | 全部实例与游戏目录根的截图，新的在前，出参 `{ items, unreadable }`；同一个截图文件夹只列一次 |
| `reveal_global_screenshot`、`copy_global_screenshot` | 不占 | 定位与复制一张截图，规则同「实例截图」 |
| `trash_global_screenshots` | `modifying` | 移至回收站，返回实际移走的张数；几个实例指向同一张时只移一次 |

两个列表遇到设置或包读不出的实例时跳过它，记进 `unreadable`（`{ instance_id, reason }`），其余照常列出；改动点名到这样的实例时照原因报错。

- 归并：`.zip` 按 SHA-1 加大小认作同一个包，不看文件名；长度不同内容必然不同，只有与别的文件一样长的才读内容算 SHA-1，结果按文件编号、长度与修改时刻留在进程里。文件夹形式的包各列各的，不进共享池；包文件夹就是共享池的实例除外，它里面的文件夹包与池里的是同一个，并成一项。
- 挂载：共享池是 `<游戏目录>/.petalfall/shared/` 下的 `resourcepacks/` 与 `shaderpacks/`，池里放主文件，挂载就是在实例的同名文件夹里建一个指向它的硬链接，游戏看到的是普通文件。池所在的盘不支持硬链接（exFAT、FAT32），或实例的文件夹在另一块盘上时，改为复制一份，去重与可释放大小也不算这样的副本。挂载不改启用项，也不替玩家启用。
- 取消勾选：把实例里内容相同的那份移至回收站，并从 `options.txt` 或光影设置里去掉它，不论它是硬链接还是独立副本。池里的主文件只由 `remove_global_pack` 移走，移走后各实例的硬链接照样有完整内容。
- 玩家可以把实例的包文件夹直接联接到共享池，这样的实例按真实路径认出：挂载算已满足，不再放一份，也不占用实例；取消勾选、只从实例移除、在实例页移除（`remove_pack`）都会移走池里的主文件，所以整次报 `pack_folder_is_pool`（`detail` 为 `{ instances, kind }`），不改动任何实例；从共享池移除时主文件只移一次，没点名的这类实例也一起占用并清理启用项。
- 共用同一个包文件夹的实例（不隔离的实例，或 `resourcepacks/`、`shaderpacks/` 联接到同一处的）按文件夹的真实路径归成一组，列在 `shared_folders`：组里有一个勾选就保留，新增与移除只做一次，启用项仍按各自的设置文件清理。
- 占用：先排出改动清单，只占真正要改动的实例，占齐之后再动文件；其中有实例在启动或运行游戏时整次报 `instance_busy`。保持勾选、手里却是独立副本的实例，换成硬链接只为省空间，游戏开着时留着原样，不拦对其他实例的改动；去重整个跳过它们。
- **硬链接的约束**：池与各实例的几个文件名是同一份数据，就地改写其中一个，其他的跟着变。改包的内容一律先写新文件再改名换上（更新资源走的就是这条），换上后这个实例的包成为独立副本。复制实例得到的是独立副本；移动实例同卷是改名，仍与原游戏目录共着那份数据，跨卷则是新的一份。

共用截图文件夹由截图页签的「隔离实例共用截图文件夹」开关控制（`shared_screenshots`，默认关），只对隔离的实例、只在 Windows 上起作用，每个实例下次启动时生效：

- 开着时，启动在建好工作目录之后、启动前命令之前，把实例的 `screenshots` 换成指向 `<游戏目录>\screenshots` 的目录联接（`launch/screenshots.rs`）。实例里已有的截图先移进共用文件夹，重名的加「 (1)」，不覆盖。`<游戏目录>\screenshots` 自己可以是玩家联到别处的联接，实例的联接仍指向它这一层；它联到别的盘时，移进去改为复制后删除原件。
- 建不成（盘不支持联接、截图文件夹里有链接、截图文件夹是玩家自己联到别处的联接等）不拦启动，也不动玩家的联接，截图仍存到原来的位置：会话日志记一条带原因的提醒，`launch_game` 的出参带 `screenshots_not_shared`，前端据此弹通知。
- 关掉后，下次启动时解除指向本游戏目录 `screenshots`、或目标已不存在且末级名为 `screenshots`（整个游戏目录改名、搬动后留下的旧位置）的联接，并建回普通文件夹，已移过去的截图不移回来；开着时遇到后一种联接，改指现在的 `screenshots`。其他联接不论开关都不动，目标暂时不在（外接盘没插）也一样。
- 这个联接只是本机布局，每次启动按开关重建。复制与移动实例按联接里记的路径认出它（`screenshots.rs` 的 `is_shared_screenshots_link`），不算拦截项，也不带走：同卷移动提交时先把它收进旧目录，失败或中断回滚时放回。指向别处的联接照旧拦下。按实例目录删除、清理或盘点文件的代码不能顺着它走，另一头是所有实例的截图。

### 存档里的数据包

存档行菜单的「数据包…」管理 `saves/<world>/datapacks`（`commands/data_packs.rs`，门面在 `petalfall-core` 的 `data_packs.rs`，读写 level.dat 在 `petalfall-instance` 的 `data_packs.rs`）。包是 `.zip` 文件或文件夹，与游戏认的一样。

| 命令 | 占用 | 说明 |
| --- | --- | --- |
| `list_data_packs` | 不占 | 出参 `{ recorded, packs }`，包按文件名排序；每个包带 `enabled`、包里 pack.mcmeta 的说明（`meta.kind` 为 `read`、`missing`、`unreadable`，文本组件只取文字、去掉 `§` 格式代码）与 pack.png（256 KB 以内、确是 PNG 时给 `data:image/png;base64,…`） |
| `add_data_packs` | `modifying` | 本地 `.zip` 先全部核对，再逐个复制进来；同名的换掉，旧文件移入回收站；出参是落盘的文件名 |
| `trash_data_pack` | `modifying` | 文件或文件夹移入回收站，level.dat 不动，游戏下次打开存档时自己去掉那一项 |
| `set_data_pack_enabled` | `modifying` | 改 level.dat 的 `Enabled` 与 `Disabled`：启用的排到最后（游戏对新包也这样排），停用的移进停用列表；没有这份记录时报 `level_dat_unreadable` |
| `check_data_pack_updates` | 不占 | 按 sha1 向 Modrinth、按指纹向 CurseForge 反查存档里的 `.zip`，盘上文件名与平台记的文件名相同的才算认出，再按落位矩阵的同一口径挑这个实例能用的最新版本，与资源包、光影一样只认标明支持实例游戏版本的；更新走 `install_resource` |

改动的三个命令与装数据包同一套占用：以 `modifying` 占住实例，记下「存档正被写」，游戏开着这个实例或共用这份存档的实例时报 `instance_busy`：开着的游戏会按内存里的状态重写 level.dat。改写 level.dat 只替换两个列表的字节，其余逐字节保留，压回 gzip 后原子写入；同一存档的几次改写在进程内排队。

### 新实例的默认设置与开局 Mod

默认设置（模板）放在 `<数据目录>/templates/default/`，只认白名单里的文件（`TEMPLATE_FILES`：`options.txt`、`servers.dat`、`optionsof.txt`、`optionsshaders.txt`），手放的别的东西不会带进实例。

- `save_instance_as_template(id)` 占 `modifying`，从实例工作目录复制白名单文件，一个都没有时报 `template_source_empty`。文件先写暂存目录、再整体换下旧目录，中途失败时旧模板完好，上次中断留下的半成品下次读写时恢复。
- `template_info` 给出 `{ present, files, source_instance, saved_at, enabled }`，`clear_template` 清空，两者与保存都返回这个形状。
- 套用（`Petalfall::apply_template`）只补缺：实例里已有的文件原样不动，键位也不逐行合并。`install_version` 带 `useTemplate: true` 时在实例装好后套用，结果在出参的 `template` 里；缺省按 false，旧任务表里重放的新建任务没有这个键。整合包导入在解出覆盖文件之后套一次，包里自带的 `options.txt` 以包为准（`follow_system_game_language` 开着时，其中写着游戏默认语言的那一行在这之前已经去掉，见启动前补全 `options.txt` 的一段），缺的文件由模板补上。整合包经模组带来的默认文件同样以包为准：实例里还没有某个白名单文件、但 `config/yosbr/`、`config/defaultoptions/` 或 `config/defaultoptions/extra/` 下有同名且不是空的文件时，模板的那份不补，留给模组第一次启动时去铺（结果的 `left_to_mods` 一栏；导入时只要补了文件或有文件留给了模组，进度里就写一条，写明哪些留给了模组）。同名文件全是空的（只有空白的；开头的一个 UTF-8 BOM 不算内容，只有 BOM 或 BOM 加空白的也算空）不算，模板的那份照补：它多半是 YOSBR 自动建的占位，为它让路只会让模板白白落空；这几个目录下只要有一份有内容，就照旧留给模组。这两个模组只在目标不存在时才铺默认设置，先把模板的补进去，作者的那份就整份作废了；只看同名文件在不在、有没有内容，不管这个版本的模组认不认它。不隔离的实例共用游戏目录根下的设置，跳过；`new_instance_template` 关掉时一律跳过。

`starter_mods(loader, mcVersion)` 按 `starter.rs` 里每个加载器一张的小表（前置 API 与性能优化，只记 Modrinth 工程 id）逐项查适配版本，出参 `{ loader, mc_version, available, missing }`，两张表都按开局表的顺序。版本走 5 分钟的版本缓存，只收兼容判定为确凿匹配的版本。列表只按实例自己的加载器过滤，Quilt 实例不收只标 fabric 的版本，比发现页严一档：开局 Mod 是替玩家决定要装的，不因为跑得起来就放宽。工程在平台上不存在（404）或没有适配版本时进 `missing` 并写明原因；其他失败让整个调用失败，不交回半张表。认不出的加载器、LiteLoader 与空的 MC 版本报 `invalid_argument`。勾选的开局 Mod 在实例就绪后由组合任务 `install_mods` 安装，这一步失败不影响实例本身。

### 把游戏设置应用到其他实例

实例菜单的「将游戏设置应用到其他实例…」把一个实例工作目录里的游戏设置写进别的实例（`game_settings.rs`）。玩家勾选几部分与目标实例，一次写完。与默认设置（模板）不同：模板只在新实例装好时整份补缺，这里写进已经玩过的实例，所以按行合并。

- `game_settings_plan(id)` 只读、不占实例，给出 `{ parts, servers_unreadable, targets }`：`parts` 是来源里有内容可带的部分（`keys`、`video`、`sound`、`servers`）；来源的 `servers.dat` 解析不了时 `servers_unreadable` 为 true、`parts` 里没有 `servers`，界面上服务器列表一项不可选并写明无法读取，其余几部分照常；`targets` 是能选的实例与各自的 `keys`（`same`、`different`、`unknown`）。版本 JSON 用不了、隔离生效值定不下来的实例不列；与来源共用工作目录的不列（来源不隔离时，其他不隔离的实例都是它自己）。
- `options.txt` 按键名合并，不整份覆盖：来源里属于所选部分的行换掉目标里同名的行（来源里一个键写了几行时取最后一行，与游戏读法一致），目标没有的按来源的顺序追加在末尾，换行跟随目标文件；目标独有的行原样留着。键位是 `key_` 开头的行，声音是 `soundCategory_` 开头的行与 `soundDevice`、`showSubtitles`、`directionalAudio`、`musicFrequency`、`musicToast`、`showNowPlayingToast`，其余都归视频、界面与其他设置。与实例绑定的键不带：`version`、`resourcePacks`、`incompatibleResourcePacks`、`lastServer`、`startedCleanly`。目标没有声明数据版本（文件不在、是空的或没有这一行）时带上来源的 `version:` 行：游戏按声明的版本迁移旧写法，不声明的按最老的版本算。按字节读写，老版本按系统代码页写这份文件。
- 键位只在写法相同时带：17w43a（1.13）起写按键名（`key.keyboard.space`），之前写按键编号。写法先看目标文件里已有的键位行（升级过游戏版本、还没启动过的实例仍是旧写法），没有再按游戏版本推断；认不出的不带。写法不同或认不出的目标只是不带键位，别的部分照带，界面在目标行上写明。
- 服务器列表按地址合并：来源里地址（主机不分大小写，没写端口按 25565）不在目标里的服务器，按原字节追加到目标列表末尾，图标与资源包选项随行；目标已有的不动也不删。两边都只看多人游戏列表里显示的条目：游戏把直连与快速加入过的地址记成带 `hidden` 标记的隐藏条目，来源的不带过去，目标的也不算已有。选了服务器列表而任何一边的 `servers.dat` 解析不了时报 `server_list_invalid`，什么都不写，不当成空列表写掉里面的服务器；没选服务器列表时两边的都不解析。
- `apply_game_settings(source, targets, parts)` 以 `modifying` 占住来源与每个目标；目标或与它共用工作目录的不隔离实例在启动或运行时报 `instance_busy`（开着的游戏退出时会按内存里的状态重写这两份文件），来源开着游戏可以。几个不隔离的目标共用游戏目录根下的一份设置，只写一次；键位要所有落在那里的目标都能带才带。出参 `{ changed, backed_up, unchanged }`：`backed_up` 是每份写过的设置取一个目标，撤销时逐个恢复它们。目标为空、部分为空、目标里有来源自己或重复的实例、目标与来源共用工作目录都报 `invalid_argument`。同一时刻只做一次应用或恢复。
- 写之前把目标原来的文件存进工作目录元数据目录下的 `settings-backup/`：改了的那份原样拷进去，记录 `backup.json`（`{ applied_at, source, saved, absent }`，`saved` 是拷进去的文件、`absent` 是应用时新建的文件，取值 `options`、`servers`）最后写。只留最近一次：再应用一次且真有改动时整份换掉，所选内容已与来源一致的目标什么都不写，备份也不动。`game_settings_backup(id)` 给出 `{ applied_at, source }` 或 null。`restore_game_settings(id)` 同样占 `modifying`、游戏开着时拒绝，把拷进去的文件写回、删掉应用时新建的，再删备份；没有备份报 `game_settings_backup_missing`。中途失败时备份还在，再做一次结果相同。复制实例时备份不随复制，导出整合包随元数据目录一起跳过。
- `set_graphics_backend(id, backend)` 只改 `options.txt` 的 `preferredGraphicsBackend` 一行，取值 `default`、`opengl`、`vulkan`，未知取值报 `invalid_argument`。崩溃诊断页的「改用 OpenGL」用它：显卡驱动的 Vulkan 支持有问题时游戏一启动就崩，进不了视频设置。以 `modifying` 占住实例，它或与它共用工作目录的不隔离实例在启动或运行时报 `instance_busy`。已有这一行就地换掉，没有就追加在末尾，没有文件时新建，其余的行不动。返回原来的取值（没写过的为 `default`），不留备份，也不动上面那份：按返回的取值再写一次就改回去了。

### 直达游戏（Quick Play）

`launch_game` 的参数 `quickPlay` 让游戏起来后直接进入存档或加入服务器，取值为 `{ kind: "singleplayer", world_dir_name }`、`{ kind: "multiplayer", address }`，普通启动传 `null`；多余的字段直接报错。`world_dir_name` 是 `saves/` 下的文件夹名，不是存档里写的显示名。

- 支持与否只看版本 JSON（`petalfall-launch` 的 `quickplay.rs`，`quick_play_support`），不按版本号判断：`arguments.game` 里有以 `is_quick_play_singleplayer`、`is_quick_play_multiplayer` 为条件的参数块就置上对应 feature 并填入占位符。Realms 与记录路径两个 feature 永远不置。实例列表的 `quick_play`（`{ singleplayer, multiplayer }`，继承链断了或损坏时为 null）让前端提前禁用入口。
- 没有这些块、但启动参数是 joptsimple 形式的版本（新式 `arguments.game`，或旧式参数里有 `--username`），多人改为追加 `--server <host> --port <port>`（`legacy_server_args`）。1.16.5 及更早的版本拿到这组参数就直接连，不查 SRV 记录，所以传过去的是启动器查好的主机与端口；有参数块的版本拿到的是地址原文，由游戏自己解析。`minecraftArguments` 的版本先拼 `--width` / `--height`，后拼 `--server` / `--port`，都在玩家自定义参数之前。单人报 `quick_play_unsupported`；更早的位置参数式版本两种都不支持。
- 校验放在校验游戏文件阶段：版本不支持报 `quick_play_unsupported`，存档不在报 `world_not_found`，存档文件夹名过不了系统代码页报 `world_name_unencodable`（`detail` 为 `version_id`、`world`、`char`，`message` 直接给玩家看，说清是哪个字符、请启动游戏后在单人列表里进入或把文件夹改名），地址写错报 `invalid_argument`（`detail.address`），不会先下载一堆文件再告诉玩家进不去。`world_name_unencodable` 的原因：java.exe 在 Windows 上按系统代码页读命令行，`--quickPlaySingleplayer` 的值里表示不了的字符（只能近似映射的也算）变成 `?`，游戏找不到存档、只在窗口里报一句世界标识符无效；参数文件与 `sun.jnu.encoding` 都绕不过去，所以提前拒绝。
- 主页固定的服务器可以记住「加入」用的实例（`PinnedServer.instance`）。`set_pinned_server_instance(address, instance)` 按地址的身份找固定项（没写端口等于 25565），只改配置、不占实例，返回整份固定列表；不在列表里报 `server_not_pinned`，实例不存在报 `version_not_installed`。实例改名时绑定跟着改，删除时清空。
- 服务器的 SRV 记录（`servers/srv.rs`）：主页查服务器状态与旧版本直达共用。规则照游戏自己的来：端口是 25565（没写也算）且主机是域名时，用系统的 DNS（`DnsQuery_W`）查 `_minecraft._tcp.<域名>`，查到就连记录指向的主机与端口，多条时取优先级数字最小、同级权重最大的一条；没有记录、查询出错或 1.5 秒内没有结果，照原地址连。查状态时握手里报的仍是玩家写的地址。

`offlineFallback` 与 `quickPlay` 可以同时传。前端以离线方式进单人时沿用失败那一局的单人直达目标，服务器目标丢掉，按普通启动进标题画面：离线方式只保证单人游戏。

### 桌面快捷方式

实例头图与实例库卡片的菜单、存档行的菜单、主页固定服务器的菜单各有「创建桌面快捷方式」，双击快捷方式由落樱启动那个实例，存档与服务器的直接进入（同上一节的 `quickPlay`）。

- `create_desktop_shortcut(versionId, quickPlay, name)` 先核对实例在当前游戏目录里（不在报 `version_not_installed`），要进的存档在它的工作目录里（不在报 `world_not_found`），服务器地址不为空，再经系统的 ShellLink 在桌面（已知文件夹 `Desktop`）写 `.lnk`：目标是正在运行的这个程序（`current_exe`），参数照外壳 `external_launch.rs` 的写法带上实例名、当前游戏目录与直达目标，图标取程序自己的第一个图标，起始位置是程序所在的文件夹。安装版更新时原地替换程序文件，路径不变，快捷方式一直有效。`name` 是界面给的显示名（存档与服务器写成「实例名 - 存档名」「实例名 - 服务器名」），文件名里不能有的字符换成下划线、截到 80 个字符；桌面上已有同名文件时依次加「 (2)」「 (3)」，不覆盖。返回快捷方式的完整路径。存档行的入口在版本不支持直接进入存档时禁用，服务器行用「加入」会用的那个实例，还没选或记住的已不能用时先在选择面板里选；游戏运行、备份这类一时的占用不挡：快捷方式要等双击时才启动。
- 不注册文件关联与网址协议，参数只认上面那一种写法。
- 前端取请求的时机：外壳挂在使用须知之后，等首次启动向导走完、设置、账户与实例首查都已读到再调 `take_external_launches`，之后每收到 `petalfall://external-launch` 再取（`shell/external-launch.ts`）。每条交给状态层的 `launchFromShortcut`：参数无效时以通知说明；快捷方式记下的游戏目录不是当前的，先切过去（有游戏或下载在进行时不切，说明原因），因为几个游戏目录里可以有同名实例；实例已不在（删除、改名或移到别的游戏目录）时说明并请玩家重新创建，为找它切过了目录的先切回原来的目录，失效的快捷方式不换掉当前的游戏目录；之后与界面上的启动入口走同一条拦截链：没有账户先登录、启动前整合包检查、同号确认、准入规则都照常。

### 导入与导出整合包

导入：

- 格式（`petalfall-modpack` 的 `identify.rs`，`petalfall-core` 的 `modpack_open.rs`）：只看内容不看扩展名，扩展名只收 `.mrpack` 与 `.zip`。先找根目录，再找下一层的每个文件夹（外面多套一层文件夹的包，那一层当根目录），同一处依次认 `mcbbs.packmeta`（MCBBS）、`instance.cfg` 加 `mmc-pack.json`（MultiMC 与 Prism Launcher 导出的实例）、`modrinth.index.json`、`manifest.json`（带 `addons` 的是 MCBBS，否则是 CurseForge）、`modpack.json`（HMCL 旧格式，加载器从 `minecraft/pack.json` 的库里认），最后是带启动器的压缩包里的 `modpack.mrpack`、`modpack.zip`（直接在这一处，或在其下的 `.hmcl/modpack/` 里）。带启动器的包把里层的包取到下载缓存目录下的 `modpacks/unwrap-*` 临时目录再读，只取一层，导入结束即删；归属账本仍按用户给的文件记哈希。MCBBS 按 CurseForge 格式读，HMCL 与 MultiMC 按 Modrinth 格式读且没有远程文件；实例里的整合包信息 `format` 记的是借用的这层形状，包实际的格式另记在可选字段 `source_format`（`mcbbs`、`hmcl`、`multimc`，平台的两种格式不写出），诊断包按它写格式；就地更新照新版本的包改写它（按范围读的 CurseForge 包根目录带 `mcbbs.packmeta` 的同样记 `mcbbs`），作者改用普通 CurseForge 格式发布后就不再写 MCBBS。旧版本只在认出平台来源与就地更新时重写 `modpack.json`：HMCL 与 MultiMC 的包两样都碰不上；MCBBS 包从 CurseForge 装来或导入时认出了 CurseForge 来源的，经旧版本就地更新会丢掉这个字段，之后诊断包写成 CurseForge 格式，别的不受影响，所以不加数据格式号。MultiMC 实例借从其他启动器导入的解析读组件，游戏文件夹整个作为覆盖文件。包里的 JVM 参数、游戏参数、启动前后的命令、服务器自动更新地址与装不了的组件不导入，`preview_modpack` 的 `left_out` 逐项列出（`{ kind }`，组件另带 `name`）；MCBBS 的 `fabric-api`、`quilt-api` 是当 Mod 装进 `mods/` 的组件，列出时写作 Fabric API、Quilted Fabric API，覆盖层 `mods/` 里已带着它的 jar（文件名是 `fabric-api`，或 `quilt-api`、`quilted-fabric-api`、`qfapi`、`qsl`，后接 `-` 与版本号）时不列；MCBBS 里落樱装不了的加载器（Cleanroom、Legacy Fabric）报 `modpack_manifest_invalid`；MultiMC 与 Prism 导出的实例借用 Forge、Fabric 的组件装这类加载器（Cleanroom、Legacy Fabric、Ornithe、Babric），按补丁认出后报 `foreign_instance_unsupported`（见「从其他启动器导入」的 Prism 一行），同样整包拒收。都认不出报 `modpack_manifest_missing`。
- `preview_modpack` 除清单概况外列出 `mods`（导入后落进 `mods/` 的每个文件）、`optional_extras`（不直接落进 `mods/` 的可选文件）与 `blocked_files`（拿不到能下的地址、又还没认领到的受限文件：download-url 端点不给地址，设置 `download_restricted_curseforge_files` 开着时拼出的地址也下不了）。Modrinth 清单里 `env.client` 为 `optional` 的文件算可选。`install_modpack` 的可选参数 `excludedOptional` 列出取消勾选的文件（取预览给的 `path`），它们不进下载计划；列的不是可选文件时报 `invalid_argument`，清单不变。
- 随包自带的 jar：`preview_modpack` 与平台整合包摘要 `summarize_platform_modpack` 各带 `bundled_jars: [{ path, size, loaded }]`，即覆盖层里落点以 `.jar` 结尾的文件（不论深度，扩展名不分大小写），按落点去重、上层覆盖层胜出，按落点不分大小写排序。`loaded` 标出直接落在 `mods/` 下、会被加载器加载的那些；`mods/` 之外的 jar 加载器不读，但同样未经平台验证、会落进实例目录，所以一并列出。两条路径共用同一个筛选函数：本地预览与认领副本取读包时的条目大小，范围读取的摘要取中央目录里的解压后大小，同一个包给出同一份清单。只在 IPC 里出现、不落盘，原有 `mods` 与 `mod_files` 的口径不变。界面上，本地导入的确认步在「包内 Mod」之后单独成节，节首说明未经平台验证，不在 `mods/` 直下的行标「不在 mods 目录」；平台整合包面板在清单下方另放一行未经平台验证的提醒，「查看」打开同样的清单弹窗，这一行不进安装前提醒的排序，开始安装后也保留。
- 条目名解码（`petalfall-modpack` 的 `archive.rs`）：依次按 UTF-8、GBK、CP437 解。zip 库只看 UTF-8 标志，没有标志就按 CP437 解，而中文系统上的老打包工具（资源管理器的压缩文件夹、旧版 WinRAR）不设标志、写的是 GBK。解码后才判重，同一层里解码后同名的条目报 `modpack_manifest_invalid`，不互相覆盖。平台整合包摘要自己读中央目录，用同一个 `decode_entry_name`，数出来的 Mod 与本地读包一致。
- 落点（`petalfall-modpack` 的 `path.rs`，`petalfall-core` 的 `modpack.rs` 与 `pack_landing.rs`）：覆盖文件的条目名与 Modrinth 清单的 `files[].path` 都要过 `SafeRelativePath`，挡掉走出实例目录的写法与启动器的元数据目录 `.petalfall`，不过的报 `modpack_unsafe_path`。实例名定下之后再查一道（`ensure_pack_spares_instance_files`，对每个远程落点与覆盖文件调共用判定 `protected_landing`）：落点的第一段不能是与实例同名的版本 JSON、主 jar 或 natives 目录（不分大小写；`fold_case` 逐个字符先转大写再转小写着比：文件系统折叠大小写不看上下文，整串转小写会把词尾的「Σ」写成「ς」，包里写成「σ」的同一个文件就比不上了；各个卷的折叠表不一样，所以往宽里折，「ς」与「Σ」这类有的卷认、有的卷不认的一律当成同名）。导入先写版本 JSON、后下清单文件并解覆盖文件，放行的话包里那份会把它盖掉，实例从此按包里的 JSON 启动。撞上时整包拒收，同样报 `modpack_unsafe_path`，原文里写着换一个实例名再导入（前端对这个错误码没有统一说法，显示的就是原文；重试用的还是同一个包、同一个实例名，必然同样失败，前端的重试置灰）；这一步在动游戏目录之前。CurseForge 清单里的文件落在按类型定的子目录里，到不了实例目录这一层。受保护的落点在 `pack_landing.rs` 里分两类（`ProtectedLanding`），导入与就地更新共用这一份判定：启动器自己的文件（`LauncherOwned`，即上面这三样）两边都整包拒收；玩家的数据（`PlayerData`，第一段是 `saves`、`screenshots`、`logs`、`crash-reports`）只有就地更新已有实例时不写，导入照旧放行：导入写进的是这次新建的实例目录，里面还没有玩家的数据，地图类整合包本来就自带存档，落樱自己的导出也能勾选 `saves`，导入拒收存档就等于拒收这些包。`.petalfall/` 已被 `SafeRelativePath` 挡下，判定里不再列它。就地写入已有目录之前另要逐级查链接（`link_guard.rs` 的 `first_link_level`）：从实例目录往下逐级看落点路径的每一级（实例目录本身及上级不看），交回第一个是符号链接或目录联接的那一级，玩家可能把其中某一级做成了指向别处的联接；硬链接认不出。导入只解进这次新建的目录，不用它。
- 原版与加载器的落点（`modpack.rs` 的 `ensure_natural_versions_usable`）：整合包要用的原版装在 `versions/<游戏版本>`，加载器装在它自然的版本 id 下，安装时目录已经在就直接往里写、换掉版本 JSON。准备阶段、以及落盘一步建实例目录之前，各看一遍这两个名字下现在是什么（准备阶段查过之后还要解析远程文件、再由命令层占名字，这期间别的命令可能把一个实例改名或移到这个名字下；落盘时命令层已经占住这几个名字，改名、新建、删除这些命令进不来）：原版的位置上装着加载器或继承着别的版本，加载器的位置上探得到的加载器不是要装的那一种、或除了它还装着别的，就报 `modpack_base_occupied`，什么都不装。玩家给一个装了加载器的实例起游戏版本号当名字是常见的（别的启动器的默认名），不拦的话导入一个同游戏版本的整合包就把它的加载器换没了。只在认得出是别的东西时才拦：目录不在、缺版本 JSON、JSON 读不懂、加载器位置上一个加载器都探不出来的照常装；记在依赖版本记录里、又没有实例痕迹的目录是落樱自己落下的，装着什么都照常重装（加载器的位置上，导入出的实例各有一份版本 JSON 的副本；原版的位置上实例直接继承它，重装等于还原成这些实例本来要的原版）。记录里有、玩家却拿它当实例玩过的照样拦；加载器的位置上有别的版本直接继承着它、要玩家先处理的（别的启动器建的叠加版本，或移动实例时带过来、上面还挂着实例的基底）也照样拦，换掉它就换了那个版本的底；继承它的只有启动器自己落下、没人用的依赖版本目录时照常重装。依赖版本记录或实例痕迹读不出来时按玩家的算；查有没有人继承时只算版本 JSON 读得懂的，版本目录扫不出来的以读盘错误失败。拒收之前都扫一遍谁直接继承着它、要玩家先处理（`blocking_dependents`，见「实例互斥」里讲 `hide_base_versions` 的一段），名单放进 `detail.inherited_by`：没人继承时原文让先给它改名；有人继承时改名会被拒，原文最多点出前三个、超过时写明总数，出路换成先把继承它的版本移走或删掉。那之后目录是玩家的（不在依赖版本记录里，或当实例用过）导入照样拒收，还要改名，原文把两步一起写；启动器落下的没人继承了就照常重装，原文不提改名。没覆盖到的：点出的继承者下面还挂着玩家的版本时，它自己可能不列在实例库里（`hide_base_versions` 藏起来的两类都可能），要先处理挂在它下面的各层，原文没说这些；原版与加载器两个位置都被占时只报先查到的那一个；原版位置上没有加载器、也不继承别的版本的一律当原版重装，改过版本 JSON 或客户端 jar 的会被换回官方的；原版位置上记录里的目录不看有没有人继承，移动实例带过来的、名字是游戏版本号却装着加载器的基底会被还原成原版；早期 Forge 的安装器落的目录名与算出的自然 id 不同，那个目录不经这道检查；读版本 JSON 时遇到磁盘故障的，导入以读盘错误失败。
- 压缩方式：`zip` 依赖只开纯 Rust 后端（deflate、deflate64、bzip2、lzma、xz、ppmd、shrink / reduce / implode），不开 zstd（要编 C）。列条目时用 `by_index_raw`，不建解压器：不在覆盖层里的条目用什么压缩方式都与安装无关。真正要解的条目在读包时先打开一次，不支持的方式报 `modpack_unsupported_compression`，不拖到装到一半，也不再说成文件损坏。
- 受限文件（`petalfall-core` 的 `blocked.rs`）：作者不允许第三方下载的文件在本地预览阶段就查出来列进 `blocked_files`，`distribution_blocked` 的 `detail.files` 给出同样的清单（`project_id`、`file_id`、`file_name`、`web_url`、`destination`、`sha1`、`fingerprint`、`size`）。预览与导入是同一口径，取地址都经 `curseforge_fallback_url`（预览在 `modpack.rs` 的 `curseforge_remote_facts`，导入在 `curseforge_downloads`）。文件对象有没有给地址，两边按同一条规则判：`downloadUrl` 缺失、空串、纯空白都算没给，才去问 download-url 端点。设置 `download_restricted_curseforge_files` 开着时，预览对 download-url 端点也不给地址的文件逐个探测拼出的 CDN 地址（见「下载源与下载引擎」的拼出的 CurseForge 地址），探得到的不列进 `blocked_files`，导入时直接下载、不挂凭据，也不改用认领过的副本；所以开着时预览除了问 download-url 端点，还要向 CDN 发 HEAD 请求，探测出错照常报错、预览失败。开关关着时预览不发探测请求。落点被包内覆盖文件盖住的受限文件（覆盖文件在下载之后解出，反正会把它盖掉）不列进 `blocked_files`，也不用认领；导入时落点被覆盖文件盖住的远程文件不论受不受限一律跳过（Modrinth 包也一样）：不问 download-url 端点、不拼地址、不发探测，也不下载，与就地更新一致，免得白下一遍再被盖掉，下载失败还拖垮整次导入；预览与平台整合包摘要报的下载量（`remote_bytes`）与要下载的文件数（`remote_files`）同样不算它们，`.mrpack` 要不要 CurseForge 下载密钥也只看要下载的文件。用户到网页下载后，`claim_blocked_files(folder, files)` 从所选文件夹认领：只看顶层的普通文件，文件名相同（不分大小写）或大小正好相同的才算候选（浏览器会把重名下载改成 `foo (1).jar`），按 sha1、没有 sha1 时按 fingerprint 校验，校验过的副本复制进暂存位，用户文件夹里的原文件不动，不联网、不占实例。出参 `{ claimed, missing }`。暂存位按文件 id 分、不按整合包分，导入后也不删，同一个文件在别的整合包里能直接用。`downloads_folder` 给出系统下载文件夹作为默认位置。设置 `watch_downloads_for_curseforge_files` 开着时，清单弹窗打开期间前端立即、之后每 2 秒调一次 `claim_blocked_files_from_downloads(files)`（门面上是 `claim_listed_from_downloads`），自动从系统下载文件夹认领。与手动认领的差别：文件夹由后端自己取（与 `downloads_folder` 同一来源），前端不传；候选只认文件名，与清单不分大小写相同，或是浏览器给重名下载加了编号的样子（Chromium 系写成 `foo (1).jar`，Firefox 写成 `foo(1).jar`，编号为 1 到 4 位十进制数，插在最后一个点之前，没有点时接在末尾），只凭大小相同不算候选，名字对不上的文件不读；平台给了大小时大小不符的不读，Firefox 下载中留下的 0 字节占位文件因此不算。校验、暂存位与原文件不动都同手动认领；暂存位里已有校验通过的副本时直接算认领，来源给暂存路径。入参校验同 `claim_blocked_files`；设置关着报 `invalid_argument`，不读下载文件夹；找不到或读不了系统下载文件夹报 io。每认领到一个来自下载文件夹的新文件记一条 info 日志。前端每拍只传状态还不是「已找到」的文件，所以回来的 `claimed` 都是新找到的，「认领到文件就让 `modpack-summary` 失效」不会每拍触发；手动检查进行中或上一拍还没回来时跳过这一拍；一次出错报一条错误通知，这次打开期间不再自动检查，手动检查照常可用；全部找到、弹窗关闭、设置关掉时停下，换了清单按新清单重来。全部找到后不自动继续导入或重装。不用文件系统事件、不起后台任务：只在弹窗开着时轮询，读一次目录顶层的代价可以忽略，生命周期跟着组件的 effect 走，关掉弹窗即停。认领后重走导入；单装的 Mod 与资源认领过时同样改用暂存副本。候选按 sha1 校验，没有 sha1 时按 fingerprint：只有 fingerprint 时走 `hash_mod_file` 两趟流式读（指纹的初值要剔除空白后的总长度，所以要读两趟），峰值内存是一个读缓冲，不再把整个文件读入内存。平台整合包的摘要（`summarize_platform_modpack`）同样看暂存位：包本体受限时，开关开着且拼出的地址探得到就按探测交回的最终地址读（范围读取不带 key，导入同样从它下载）；否则认领过时读暂存副本（与预览本地文件一样读，不发范围请求，导入读的也是它），都没有时报 `distribution_blocked`，`detail.files` 里只有这个包，用户在安装前就能到网页手动下载；前端认领成功后让 `modpack-summary` 缓存失效，之前读不出的摘要这时读得到了；切换 `download_restricted_curseforge_files` 时同样让它失效，摘要读不读得出跟着开关变。
- 导入时建账（`petalfall-core` 的 `pack_sync/import_ledger.rs`，在 `populate_instance` 里）：套完默认设置之后、写 `modpack.json` 之前，按此刻盘上的样子写下归属账本 `sync-state.json`（格式与比较口径见「整合包就地更新」），平台与本地文件、Modrinth 与 CurseForge 格式都建。建账失败即导入失败，与别的失败一样删掉半成品，不留有整合包信息却没有账本的实例。校验值能从包里拿的都从包里拿，不为远程文件再读一遍盘：远程文件的 `pack` 与 `written` 取清单或平台声明的 sha1（下载时已按它核过），Modrinth 文件另记清单里的 sha512；覆盖文件取中央目录里的 CRC32 与大小，`.jar` 与 `.zip`（停用名同样算，与对盘快照同一口径 `disk::is_archive`）另读盘算 sha1。导入改写过的文件（去掉默认语言行的 `options.txt` 与三份模组默认设置）按盘上改写后的字节重算 `written`：判「玩家改没改过」比的是落樱写下的样子。导入时删掉的空 `options.txt`、默认设置补进来的文件不是整合包的，不入账。包记录的 sha512 算自包文件；每条记下大小与修改时刻（Unix 毫秒，与对盘快照的 `disk::mtime_ms` 同一口径，快路径才对得上），`established` 为 `import`，`hash_source` 为 `computed`，`provenance` 一律 `unknown`（哪些是平台上的工程推到第一次更新时批量查）；本地文件导入时认出了平台来源的（见下一条），包记录与逐文件的来源版本记得与平台装来的一样，认不出的没有平台、工程与版本，平台答复过没有这个文件的在包记录里另记 `unmatched: true`。CurseForge 文件名只过 `is_safe_platform_file_name`，拼出的落点过不了 `SafeRelativePath`（`con.jar` 这类设备名）时导入照常完成，这个文件不入账，记一条 warn。
- 认出本地文件的平台来源（`petalfall-core` 的 `pack_identify.rs`）：从本地文件导入时，准备阶段读完包就按清单格式问一次平台：`.mrpack` 算包文件的 SHA-512 问 Modrinth（`POST /version_files`，`algorithm: sha512`），只认这个哈希正是某个版本主文件的；CurseForge 的包算指纹问 CurseForge（`POST /v1/fingerprints`），指纹只有 32 位，命中的文件再比平台给的 SHA-1，没给 SHA-1 时比大小。HMCL 与 MultiMC 的包不是平台收的格式，导入时不问，之后也不补认。认出来的整合包信息与账本写得与从平台装来的一样，此后照常检查更新、就地更新与回到上一版。只问一次、不退避重试，连同等待共 10 秒封顶；断网、平台出错、超时、没配 CurseForge API key 都只记一条 warn，照本地文件导入，不影响导入成败；平台答复没有这个文件时在账本里记下（见上一条）。之前从 `.mrpack` 导入、账本记着包 sha512 的实例由命令 `identify_modpack_origin(id)` 补认：整合包卡打开时调，账本记着包 sha512、平台没答复过没有、来源未知时问一次 Modrinth，认出来就以 `modifying` 占住实例、重读一遍确认还是同一个包再改写账本与 `modpack.json`（`modpack.json` 最后写，中途失败下次照样重认），平台答复没有时只在账本记一笔，以后不再问；问平台时不占实例。返回这次有没有写下来源，前端据此重读实例列表。CurseForge 的包导入之后没有包文件可算指纹，不补认。

导出（`petalfall-core` 的 `export.rs`、`petalfall-modpack` 的 `writer.rs`）：

- `preview_modpack_export(id)` 只读，不占实例、不登记任务，要联网问 Modrinth；给出能不能导出、默认名称与版本、哪些 Mod 走索引、哪些要打包、各额外项的大小。导出总是按此刻的盘面重新规划，不信任前端带回的清单。`mod_skipped` 只列 mods 目录里启用的、名字不能安全写进整合包的 jar，不看勾选，导出时总会跳过；新字段 `disabled_skipped` 列停用的这类 jar：没带上停用的 Mod 时它们本来就不进包，不算跳过，只有 `include_disabled` 为真时才并进导出结果的 `skipped`。
- `export_modpack(taskId, id, options)` 是长任务，任务类型 `modpack_export`，占 `modifying`，进度经 `petalfall://core-event`。`options` 的键用 snake_case（`destination`、`name`、`version`、`summary`、`extras`、`include_disabled`），写错的键直接失败，`destination` 须是扩展名为 `.mrpack` 的绝对路径。
- Mod 的去向：mods 目录直接子项里启用的 jar 逐个算 sha1。卷宗记为 Modrinth 的先按版本 id 取回版本、在文件里认 sha1，认不出的、卷宗没有的、卷宗是 CurseForge 的再按哈希反查。查到、且平台给的 sha512、大小与下载地址都能写进清单的只写索引，其余的原样打包进 `overrides/`，并在结果里列出来。清单里的下载地址只收 Modrinth 格式约定的四个主机，CurseForge 的地址不写。停用的 Mod 由 `include_disabled` 决定，带上时以停用状态打包。
- 额外项（`extras`）只从白名单收集：`config`、`defaultconfigs`、`kubejs`、`scripts`、`datapacks`、`resourcepacks`、`shaderpacks`、`tacz`、`options`、`saves`，有文件的默认勾选，存档默认不选。`datapacks` 是实例根下给全局数据包类 Mod 加载的那一个，存档自己的数据包随存档走。`tacz` 只收直接放在目录下的 zip 枪包（不分大小写），与发布服务器整合包共用 `pack_sync::policy::is_gun_pack_path`：TaCZ 自己写的默认枪包文件夹、`.export-state.json` 与 `tacz-pre.toml` 启动或升级时会重写，不收；其余目录整个收。跳过启动器元数据目录、`.old` 备份、`session.lock`、下载没完成留下的续传分块与合并临时文件（`<文件名>.petalfall-partN`、`<文件名>.petalfall-tmp`，由 `petalfall-download` 的 `is_download_scratch` 认）、存档根下恢复备份没完成留下的临时目录（`<存档>.petalfall-restore`）、符号链接与目录联接；日志、崩溃报告、natives、版本 jar 与 JSON 不在白名单里，结构上进不了包。启动前补进模组默认设置的行不随包带走：`config` 里那三份模组默认设置在记账（工作目录的 `.petalfall/filled-options.json`，见启动前补全 `options.txt` 的一段）里有记录时，包里写的是去掉记着的、此刻仍原样是完整一行的那几行之后的内容（每条最多去掉一行，连同行尾，同样的行有几处时去掉最后一处），其余字节原样，盘上的文件不动；记账里没有的行（作者自己写的 `lang:zh_cn`）与已被人改掉的行都不动，`options.txt` 不过滤。预览报的配置大小按去掉之后算，与写进包里的一致。记账读不懂（或读盘报了不存在以外的错）时，带配置的导出照实报错（读不懂报 `json_file_invalid`，`detail.path` 是记账文件），不当成没记过，免得补的行随包带走；预览只报统计，不为它失败，按没有记账统计（配置大小按盘上的原样算）并记一条 warn（带记账的路径与原因），不然导出弹窗出不来，连不带配置的导出也发不出去；不带配置的导出不读它。
- 落位：先写到目标旁边的临时文件，用读包的同一套代码读回来逐项比对，通过后才改名到目标位置；回读不过报 `modpack_export_check_failed`。失败或取消时临时文件已删，目标文件不动，取消宽限期满时由命令层在任务之外清掉（`ModpackExportTarget::discard`）。写成的路径记进 `ExportedFiles`。

新版本检查（`petalfall-core` 的 `modpack_follow.rs`，命令 `check_modpack_update(versionId)`）：

- 范围：查从平台（Modrinth、CurseForge）装来的整合包实例，按来源平台分派。没有 `modpack.json`、从本地文件导入而认不出来源、记录缺工程或版本 id、CurseForge 的工程或文件 id 不是数字的回 `{ "kind": "not_checked" }`，不发任何请求；前端对前三种连命令也不调，占位实例与没装好的实例同样不查（`state/queries/modpack-follow.ts` 的 `checksModpackUpdate`）。下面的请求、口径与出错几条说的是 Modrinth；CurseForge 的列表拉取、可见性与候选口径见「整合包跟随的 CurseForge 适配」，它把平台请求的失败归成 `unreachable`、检出恶意归成 `platform_malware`，不报 `mod_platform_failed`。不占实例、不登记任务；只写实例的 `subscription.json`（见下面的「记下的事」），其余文件一概不写。
- 时机：打开实例页时由头图订阅 `modpack-update:<实例 id>`，与 Mod 更新检查（`mod-updates:<实例 id>`）同一时刻发起；整合包卡订阅同一个 key，不重复请求。跟随级别为「不跟随」时打开页面不发，要先读到整合包状态（见前端的「整合包就地更新」）。结果留在前端的资源缓存里，同一会话里再打开这个实例页不再请求（条目按最久未用被淘汰后除外），换游戏目录或这个 id 落到新实例上时丢掉（`store.ts` 的 `GAME_DIR_SCOPED_RESOURCES`、`INSTANCE_SCOPED_RESOURCES`）。整合包卡上的「检查更新」走 `reload`，总是现查。实例库卡片上的标记只看已有的结果，不为它发请求。头图另订阅 `modpack-sync-status:<实例 id>`，当前版本被平台标记为恶意或被撤下时在标签行亮危险色标签，恶意优先（`modpack/card-model.ts` 的 `packAlert`）：恶意取已知的检查结果，`version_id` 要与当前版本相同；撤下只认状态里记着的 `delisted`。重查期间与重查失败时照留上一次的结论。
- 请求：一次 `GET /project/<id>/version` 取全量原始列表，不带 `loaders`、`game_versions` 过滤：平台的标签只作预筛，没贴标签的版本不能先被平台筛掉。当前版本按 id 在列表里找；不在列表里、或在列表里而 `status` 不是 `listed` 时，经 `pack_sync/delist.rs` 的 `classify_current` 分清三种情形：按 id 直查一次（`GET /version/<id>`），取得到且属于这个工程是作者收起了，照常比较；取不到（或属于别的工程）再查一次工程（`GET /project/<id>`），工程在是这个版本没了，工程也 404 是整个工程没了，两种都回 `{ "kind": "current_missing", "checked_at_ms": … }`。版本列表本身回 404 时同样按整个工程没了处理、回 `current_missing`，不报错。404 以外的失败照实报错。只走 Modrinth 的官方接口，不接镜像。
- 口径：候选要平台状态 `status` 为 `listed`（响应里没有这一项的不算）、带文件（转得成 `ModVersionInfo`）、发布类型被当前版本放行（`ReleaseChannel::admits`，只推同一类型或更稳定的；当前版本的类型认不出时按正式版，与 Mod 更新检查的 `current_channel` 同一口径）、发布时刻非空且严格晚于当前版本（按字符串比，与 Mod 更新检查同一口径）。当前版本的发布时刻为空时不猜，两项都为空。候选的 `game_versions` 为空或含整合包记录里的游戏版本，并且 `loaders` 为空或含实例的加载器（实例没有加载器时要求候选的 `loaders` 为空），算同一条版本线。出参 `{ "kind": "checked", "checked_at_ms": …, "newer": …, "other_line": …, "current_listed": … }`：`newer` 是线上最新的一个，`other_line` 是线外最新的一个，换了游戏版本或加载器的版本只作提示，不算这个实例的更新；版本对象是 `ModpackVersionBrief`，没有时为 null；`current_listed` 在当前版本就在列表里且 `status` 为 `listed` 时为真，只靠直查取到、或在列表里而状态不是 `listed` 时为假。
- 记下的事（经 `pack_sync/delist.rs` 的 `record_visibility`，写进 `subscription.json`）：版本没了、整个工程没了时记下架信号（`delisted`：种类 `version` 或 `project`、版本 id、第一次看到的时刻），还没暂停时同时写暂停（`paused.reason` 为 `delisted`）；已经暂停着（不论原因）不改暂停，同一个信号已记着不刷新时刻。当前版本又是 `listed`、或作者收起而直查取得到时，清掉指向它的信号，暂停留着等玩家恢复。当前版本取得到、实例有账本、而平台此刻给的主文件 sha512 与账本记的包 sha512 不同时，记进 `modified_versions`（同一份差异记过不再写，同一版本又换了内容时换成新看到的那份）。没有要改的就不写文件，版本正常、没有订阅文件的实例不会因为检查多出这个文件。
- 不进 5 分钟的版本列表缓存（`modversions.rs`）：缓存里存的是归一后的 `ModVersionInfo`，没有平台状态，按 `status` 过滤只能取原始的 `ModrinthVersion`。
- 出错：实例不存在报 `version_not_installed`，`modpack.json` 读不懂报 `json_file_invalid`，平台请求失败报 `mod_platform_failed`，网络层失败另带 `detail.network`，整合包卡据此写明上次检查没连上平台。

### 从其他启动器导入

`petalfall-core` 的 `foreign` 模块（`foreign.rs` 与 `foreign/` 下按来源分的文件）做两件事：把 Prism Launcher、MultiMC、Modrinth App、CurseForge 客户端里的实例与官方启动器（Minecraft Launcher）的安装配置读成「游戏版本 + 加载器 + 游戏文件夹 + 启动设置」，复用整合包导入的落盘流程装成新实例；把 PCL、HMCL 为各版本单独保存的设置写进当前游戏目录里同名实例的 `settings.json`。来源启动器的文件只读：任何情况下都不改、不删、不移动来源目录里的东西。原版与加载器照常从落樱的下载源装，不复用来源已下载的 libraries 与 assets。

| 命令 | 做什么 |
| --- | --- |
| `scan_foreign_launchers` | 扫各家的默认位置（不存在的跳过），每个来源一项 `{ launcher, root, instances, broken }`，`launcher` 取 `prism`、`multimc`、`modrinth_app`、`curseforge`、`official`，实例按显示名不分大小写排序。各来源在阻塞线程上并发读、互不牵连：一个来源整体读不出（库打不开、cfg 读不懂）时照样返回，`instances` 为空，`broken` 里一条记根目录与原因，不让整次失败；读不出的单个实例同样进 `broken`（原因取完整原因链），不静默丢掉。官方启动器的条目另带 `profile`（见下文），别的来源为 null |
| `scan_foreign_folder(path)` | 读玩家选的文件夹，按下面的顺序认；认不出报 `foreign_instance_unsupported`，列不出子文件夹以读盘错误失败；`path` 为空或不是绝对路径报 `invalid_argument` |
| `preview_foreign_import(source, skipSaves?)` | 导入前确认：按来源重读实例，给出将复制的普通文件数与字节、不复制的链接（`links`）、映射后的设置（`mapped`，含不迁移的项）。`skipSaves` 可省，为真时不算 `saves`，与导入同一口径。只读 |
| `import_foreign_instance(taskId, gameDir, source, name, skipSaves?)` | 长任务，导入为新实例，见下文。`skipSaves` 为真时不复制 `saves`；可省，旧任务没有这个键时按假 |
| `preview_launcher_settings` | 当前游戏目录里各实例的 PCL、HMCL 版本设置：每个实例将写入的项（`changes`）、因已在落樱里改过而保留的项（`kept`）、读不出的文件（`broken`）。只读，不占锁 |
| `apply_launcher_settings(gameDir, ids)` | 按此刻的盘面重算这些实例并写入，返回 `{ applied }`：实际有改动的 id，按入参顺序 |

`source` 是 `{ kind: "folder", launcher, dir }`（`launcher` 只收 `prism`、`multimc`、`curseforge`）、`{ kind: "modrinth_app", data_dir, profile }` 或 `{ kind: "official", data_dir, file, profile }`，嵌套的键用 snake_case。`dir`、`data_dir` 去首尾空白后须非空且为绝对路径；Modrinth App 的 `profile` 是 `profiles` 下的一个文件夹名，须过 `is_safe_file_name`；官方启动器的 `file` 只收 `standard`（`launcher_profiles.json`）与 `microsoft_store`（`launcher_profiles_microsoft_store.json`），`profile` 是配置文件里 `profiles` 下的键，只用来查找、不拼路径，须非空；不合格报 `invalid_argument`，`detail` 为 `{ field, reason }`。预览与导入都按引用重读来源，不信任前端带回的解析结果。

选的文件夹按这个顺序认（`foreign.rs` 的 `classify_folder`）：含 `instance.cfg` 是 Prism 系的单个实例；含 `minecraftinstance.json` 是 CurseForge 的单个实例；含 `app.db` 是 Modrinth App 的设置目录；含 `prismlauncher.cfg` 或 `polymc.cfg` 是 Prism 的数据目录，含 `multimc.cfg` 是 MultiMC 的（两种都有算 Prism）；含 `Instances` 子文件夹、或子文件夹里有 `minecraftinstance.json` 是 CurseForge；子文件夹里有 `instance.cfg` 是 Prism 系放实例的文件夹（上一级是 MultiMC 的数据目录时算 MultiMC）；含 `launcher_profiles.json` 或 `launcher_profiles_microsoft_store.json` 是官方启动器的 `.minecraft`。官方启动器排在最后：别的启动器也会在自己的 `.minecraft` 里放一份只有占位配置的 `launcher_profiles.json`（给 Forge 安装器认）。没有微软商店版的文件，且 `launcher_profiles.json` 一个配置也没有，或带着 PCL（键与名字都是 `PCL`、类型 `latest-release`）、HMCL（键与名字都是 `(Default)`、没有类型与 `lastVersionId`）的占位配置、此外只有在里面跑过的 Forge、NeoForge 安装器加的配置（键与名字都是 `forge`、`NeoForge`）时（`official.rs` 的 `holds_placeholder_profiles`；还有别的配置时是后来装了官方启动器、与它共用这个 `.minecraft`，按官方启动器读），这是那个启动器的游戏目录，报 `foreign_instance_unsupported`（`game_directory`），请玩家在「游戏目录」中切换到或添加它：那里的版本按游戏目录直接是实例，PCL、HMCL 的版本设置也只在当前游戏目录里迁移。这份文件读不出、读不懂时仍按官方启动器读，由读配置的一步报错。两种配置文件都没有、`versions/` 下却有版本（子文件夹里有同名的版本 JSON）时同样按游戏目录报：PCL 只在装 Forge 或用微软账户启动时才写 `launcher_profiles.json`，新版 HMCL 已不写，官方启动器则总会写。这样认成游戏目录的文件夹就是落樱当前的游戏目录时原因改为 `current_game_directory`（其中的版本已在实例库里），是设置里已添加的游戏目录时改为 `added_game_directory`（切换过去即可），不称作其他启动器的；路径按 `same_path` 比。弹窗对这三种原因不按读取失败报错，改用提示说明去处：`game_directory` 与 `added_game_directory` 带「前往游戏目录」按钮（关掉弹窗、到设置的游戏分区），`current_game_directory` 只说明，没有按钮。

**各家的格式**：

| 来源 | 默认位置 | 实例与游戏文件夹 | 游戏版本与加载器 | 读的设置 |
| --- | --- | --- | --- | --- |
| Prism Launcher、MultiMC | Prism 是 `%APPDATA%\PrismLauncher`；便携版的数据在程序所在目录（含 `portable.txt`），要选文件夹。MultiMC 是便携程序，依次看 `%USERPROFILE%\MultiMC`、桌面与下载文件夹里的 `MultiMC`、`C:\MultiMC`、`Program Files` 下的 `MultiMC`。含全局设置文件（`prismlauncher.cfg`，旧名 `polymc.cfg`、`multimc.cfg`）的才算，实例目录取其中的 `InstanceDir`（默认 `instances`，可以相对数据目录） | 实例文件夹里 `instance.cfg` 与 `mmc-pack.json` 都在且读得懂。游戏文件夹：`.minecraft` 在且 `minecraft` 不在时用 `.minecraft`，否则用 `minecraft`；实例从未启动过时两个都还没有，仍指向 `minecraft`，按空文件夹导入 | `mmc-pack.json` 只认 `formatVersion` 1，必须有 `net.minecraft`。加载器组件 `net.fabricmc.fabric-loader`、`org.quiltmc.quilt-loader`、`net.minecraftforge`、`net.neoforged`，两个以上报不支持；`disabled` 的组件跳过；随原版与加载器带上的 `net.fabricmc.intermediary`、`org.quiltmc.hashed`（较早的 Quilt 实例用它）、`org.lwjgl`、`org.lwjgl3` 不提；其余组件列为不导入的组件（`unsupported`，名字取 `cachedName`，没有时用 uid）。原版、加载器与随附组件有 `patches/<uid>.json` 时以「<名字> 的自定义修改」列入 `unsupported`；组件清单里没有的、已停用组件的补丁不列。加载器与随附组件的补丁加进的库属于 `com.cleanroommc`（Cleanroom 的实例模板写成对 `net.minecraftforge` 的补丁）、`net.legacyfabric`（Legacy Fabric）、`net.ornithemc`（Ornithe 安装器生成的实例，配 Fabric 或 Quilt）或 `babric`（Babric）组时（后三种把 `net.fabricmc.intermediary` 换成自己的库），以及没停用的组件里有 `babric.intermediary`（2025 年 1 月以前的 Babric 实例模板把中间映射写成这个独立组件）时，按落樱装不了的加载器报不支持（`prism_loader`，`name` 为 Cleanroom、Legacy Fabric、Ornithe 或 Babric），补丁读不懂报 `foreign_instance_invalid`。`InstanceType` 不是 `OneSix`（缺省或为空按 `OneSix`）报不支持 | 对应的 `Override*` 开关为真时才取：`MaxMemAlloc`（缺主名时读旧名 `MaxMemoryAlloc`）、`JavaPath`（`AutomaticJava` 为真时不取；相对路径按数据目录解析，实例不在「数据目录\实例目录\实例」这种布局里、上两级没有全局设置文件时认不出数据目录，路径原样保留，映射时按不是绝对路径不迁移）、`JvmArgs`、`MinecraftWinWidth` 与 `MinecraftWinHeight`；`LaunchMaximized` 为真、`MinMemAlloc` 有覆盖、`OverrideCommands` 开着时非空的 `PreLoadCommand`、`PreLaunchCommand`、`WrapperCommand`、`PostExitCommand`、`OverrideEnv` 开着时不是空对象的 `Env` 列为不迁移。单个值无效（开关不是 `true`、`false`，数值读不出）只把这一项列为不迁移，原因为「取值无效」，不让整个实例导入不了。`notes` 作介绍，`name` 作默认实例名（缺省用文件夹名） |
| CurseForge | `%USERPROFILE%\curseforge\minecraft\Instances`；在客户端里改过实例根目录的，要选文件夹 | `Instances\<文件夹>\minecraftinstance.json`，游戏文件直接在实例文件夹里，复制时跳过 `minecraftinstance.json` | `gameVersion`，缺了报不支持；`baseModLoader.name`（如 `forge-36.2.22`）按第一个连字符切成加载器与版本，加载器只认 `forge`、`neoforge`、`fabric`、`quilt`，别的报不支持；版本两端的 `-<游戏版本>` 去掉后不能为空；`baseModLoader` 为 null 是原版。加载器缺版本号、`baseModLoader.name` 为空、JSON 读不懂报 `foreign_instance_invalid` | `isMemoryOverride` 为真时取 `allocatedMemory`；`javaArgsOverride`；`javaDirOverride`：是名为 `java.exe`、`javaw.exe` 的文件就用，是目录依次找 `bin\javaw.exe`、`bin\java.exe`；目录里找不到、或是别的文件时列为不迁移（键名 `javaDirOverride`）；相对路径与不存在的路径原样交给映射，按不是绝对路径或未找到不迁移 |
| 官方启动器 | `%APPDATA%\.minecraft`（`petalfall_instance::official_minecraft_dir`），含两种配置文件之一、且不是上文别的启动器放的占位文件的才算。两份都在时读修改时间较新的一份（装过一种启动器又换了另一种，旧的那份不再更新），一样新时读普通版 | `profiles` 下每个键一个安装配置，各导入成一个实例；`profiles` 缺省的文件（别的启动器放的占位文件）一个也没有。游戏文件夹是 `gameDir`（去空白后为空或缺省时是 `.minecraft` 本身，相对路径按 `.minecraft` 解析）。复制时跳过官方启动器自己的东西：`versions`、`libraries`、`assets`、`runtime`、`bin`、`webcache`、`webcache2`，以及读时游戏文件夹顶层名为 `launcher`、以 `launcher_` 或 `launcher.` 开头的项（设置、日志、账户与凭据）与 `treatment_tags.json`；别的配置的游戏文件夹套在这个游戏文件夹里面时（如设在 `.minecraft\installations\<名字>`），它所在的顶层项归那个配置，也跳过（路径按成分比，不分大小写）。名字（`name`，去空白）可以为空，默认的两个就是，前端按类型称呼 | `type` 为 `latest-release`、`latest-snapshot`，或 `lastVersionId` 是这两个值之一时，按版本清单的最新正式版、最新快照定版本，原版、没有加载器；清单取不到时扫描把这些配置列进 `broken`，指定了版本的照常列出，预览与导入报那个错误。取清单（`foreign.rs` 的 `latest_versions`）只问一次、不重试，连接与首字节各等 3 秒（用启动前门禁那个客户端）：扫描要等各来源一起返回，离线时按默认的几轮退避重试会把别的来源一起拖住。取到的结论在门面上留 5 分钟（`official_latest`），扫描、选文件夹、预览与导入共用，取不到的不留。别的取 `lastVersionId`（缺了报不支持），读 `versions/<id>/<id>.json`：不存在是还没下载过的原版；存在时顺着 `inheritsFrom` 向上读（最多 8 层），各层用 `detect_loaders` 认加载器，到没有父版本的一层：没认出加载器的以目录名为游戏版本，认出的（旧版 Forge 写出的完整 JSON）按内容认游戏版本；父版本的 JSON 不在时父版本号就是游戏版本。1.20.1 的 NeoForge 同时命中 Forge 时只算 NeoForge；OptiFine、LiteLoader 列为不导入的组件；剩下两个以上报不支持，缺版本号报 `foreign_instance_invalid`。扫描结果另带 `profile: { kind, last_used }`（`kind` 取 `latest_release`、`latest_snapshot`、`custom`，`last_used` 原样给），读不出的条目带 `profile: { id, name, kind }` 指认是哪个配置 | `javaArgs` 原样作 JVM 参数（其中的 `-Xmx` 排在落樱的内存参数之后，照样生效，不拆成内存设置）；`javaDir` 同 CurseForge 的 `javaDirOverride`（键名 `javaDir`）；`resolution` 的 `width` 与 `height` 都有才取，缺一个列为不迁移。`icon`、`created`、`logConfig` 与根上的 `settings`、账户信息不读 |
| Modrinth App | `%APPDATA%\ModrinthApp`，设了环境变量 `THESEUS_CONFIG_DIR` 时也看它，含 `app.db` 的才算。旧版的 `%APPDATA%\com.modrinth.theseus`（每个实例一份 `profile.json`）不支持，新版启动时自己会转换 | `<config_dir>\profiles\<path>`：`config_dir` 是设置表里的 `custom_dir`，没设时就是设置目录。实例文件夹不在、`install_stage` 不是 `installed` 的列为读不出（另有的取值是 `minecraft_installing`、`pack_installed`、`pack_installing`、`not_installed`） | 新库（有 `instances` 表）从 `instance_content_sets`（经 `applied_content_set_id`）取 `game_version`、`loader`、`loader_version`；旧库（只有 `profiles` 表）从 `profiles` 取。加载器按小写的 `vanilla`、`forge`、`fabric`、`quilt`、`neoforge` 比，`vanilla` 是原版，别的值列为读不出 | 新库读 `instance_launch_overrides.overrides`（`java_path`、字符串数组 `extra_launch_args`、`memory.maximum`、`force_fullscreen`、`[宽, 高]` 形式的 `game_resolution`），旧库读 `profiles` 上对应的 `override_*` 列。环境变量非空、`hooks` 的三条命令（存成字符串，没设时是空串）去空白后非空时列为不迁移，两种库形的键名都写 `custom_env_vars`、`hooks.pre_launch`、`hooks.wrapper`、`hooks.post_exit` |

- `instance.cfg` 与全局设置文件有两种写法：有 `ConfigVersion` 的是 QSettings 的 INI（`[General]` 段与无段都认，两端的双引号去掉，反转义 `\\`、`\n`、`\t`、`\"` 与 `\xHHHH`），没有的是旧 MultiMC 的逐行 `键=值`（反转义 `\n`、`\t`、`\#`，值含 `;`、`=`、`,` 且两端是双引号时去掉引号）。布尔认 `true`、`false`。各家的加载器版本号照样过一遍 `strip_minecraft_prefix`。
- 游戏与加载器的版本号会拼成 `versions/<版本号>` 去读盘、装原版，也会拼进安装器的下载地址：各来源读取时都用 `petalfall_version::check_path_segment` 校验，不是单个安全路径段的报 `foreign_instance_invalid`，与整合包清单同一条规则。
- JSON 读不懂（`mmc-pack.json`、`minecraftinstance.json`、Modrinth App 库里的启动设置、HMCL 的版本设置）时，`foreign_instance_invalid` 的原因只说出错的种类与行列（`foreign.rs` 的 `json_problem`），不带文件里的取值：serde_json 的报文在类型不对时会把读到的值整段引出，可能是路径之类的私人内容，而原因会显示在界面上、写进日志。
- 依据：各家公开的源码与公开仓库里的真实文件。官方启动器没有公开源码，按 Minecraft Wiki 的 `launcher_profiles.json` 条目、开源库 minecraft-launcher-lib 读这份文件的代码与 Fabric、Forge 安装器写入的配置核对；微软商店版改写 `launcher_profiles_microsoft_store.json` 见于公开的启动器日志与问题报告。Prism 的 `MinecraftInstance.cpp`（`gameRoot()`、`registerOverride`）、`PackProfile.cpp`、`BaseInstance.cpp`、`settings/INIFile.cpp`、`Application.cpp`；Modrinth App 的 `tauri.conf.json`、`state/dirs.rs`、`state/db.rs`、`state/instances/model/launch.rs`、`migrations/` 下的迁移文件，以及它自己导入 Prism 系与 CurseForge 实例的代码（`api/pack/import/` 的 `is_valid_mmc`、`find_multimc_path`、`parse_mod_loader`）；公开整合包仓库里的真实 `minecraftinstance.json`。PCL、HMCL 的出处在下文各自那一条。
- 没能核实的按保守做法处理：QSettings 在 Qt 5 与 Qt 6 下写非 ASCII 字符的方式（`\xHHHH` 与直接写 UTF-8 都认）；Prism 与 Modrinth App 存的加载器版本号带不带游戏版本前缀（照样去一遍）；`JavaPath` 的相对路径（按数据目录解析，解析后不在就不迁移）；`javaDirOverride` 是文件还是目录（两种都认）；`custom_dir` 后来有没有挪走（先看列在不在）；CurseForge 改过的实例根目录记在哪里（不找，靠选文件夹）。

**导入流程**（`foreign/import.rs`，命令层在 `commands/foreign.rs`）：

- 命令层照 `install_modpack` 写：先校验参数再登记任务，`ensure_game_dir` 核对 `game_dir`；任务里以「使用」方式核对游戏目录 → 准备（`prepare_foreign_import`）→ 以 `installing` 占住实例名、以 `inherited` 占住原版与加载器的自然版本目录（`acquire_with_bases`）→ 再查一次重名 → 记下名字、守卫与 `InstanceDirCreated` → 落盘（`import_foreign_instance`）。成功与失败的收尾同 `install_modpack`。
- 准备不动游戏目录：按引用重读来源；校验实例名（`validate_instance_name`，与游戏版本同名按重名报）并查重（`ensure_modpack_name_free`）；来源游戏文件夹顶层有 `<实例名>.json`、`<实例名>.jar` 或 `<实例名>-natives` 时报 `foreign_instance_unsupported`，原文请玩家换一个实例名，否则复制会盖掉新实例自己的版本文件；原版与加载器的落点按导入整合包同一条规则查（`ensure_bases_usable`，被占着时报 `modpack_base_occupied`）；映射设置、排步骤表。
- 落盘：核对游戏目录（原本不在时建好 `versions/` 后补核）→ 再查一次原版与加载器的落点 → 原子建实例目录（置位 `InstanceDirCreated`）→ 清同名的旧游玩记录 → 写未完成标记 → 记依赖版本、装原版与加载器、写以实例名为 id 的版本 JSON（`install_instance_base`，与导入整合包共用）→ 写实例设置 → 复制游戏文件 → 删掉空的 `options.txt`，不去掉其中写着游戏默认语言的行（来源的 `options.txt` 是玩家自己的设置，不是整合包作者的）→ 套新实例的默认设置（与导入整合包同一个开关，只补缺）→ 清未完成标记。
- 实例设置：版本隔离一律 `enabled`，其余按下面的映射规则写。`mods/` 不预先建：实例已写成隔离，来源有 `mods` 时由复制建出，预先建好会让复制撞上已存在的目录。
- 来源游戏文件夹不存在时（实例从未启动过，来源启动器还没建它）按空计划处理，复制 0 个文件，不报错。复制只看来源游戏文件夹的顶层：跳过 `logs`、`crash-reports`、`.petalfall` 与来源自己的跳过项（CurseForge 的 `minecraftinstance.json`，官方启动器的见上表），`skip_saves` 为真时再跳过 `saves`，不分大小写；目录用 `move_copy.rs` 的 `scan_tree` 盘点、`copy_tree` 复制到实例目录下的同名处（每个文件 `sync_all`，不跟随链接），文件用 `copy_file`。符号链接与目录联接（含顶层本身就是链接的）不复制，相对来源游戏文件夹、用正斜杠的路径列进预览的 `links` 与结果的 `skipped_links`。预览与导入用同一个函数算复制计划，数出的文件与字节一致。进度按字节经 `petalfall://core-event` 报，与移动实例的复制同一形状。来源启动器正开着这个实例时，被占用的文件让复制失败并报出路径，不探测占用；不查剩余空间，空间不够时以读写错误失败，半成品照样删掉。
- 清理与导入整合包同一套（见「长任务」第 3 条）：落盘任何一步失败都删掉建出的实例目录，并在 `InstanceDirCreated` 上记一笔；导入的 future 被丢弃或自己没删掉时，命令层沿用 `commands/modpack.rs` 的 `discard_failed_import` 与 `forget_discarded_import` 兜底。未完成标记沿用 `IncompleteKind::Modpack { task_id }`，半成品删不掉时实例库按「整合包导入未完成」显示，处理办法相同（删除后重新导入）。
- 结果 `{ version_id, version_dir, launcher, copied_files, copied_bytes, skipped_links, ignored, missing_assets? }`：`ignored` 是没迁移的设置；不导入的组件（`unsupported`，每项 `{ kind, name }`：`component` 是组件本身不导入，`customized` 是只有对它的自定义修改不导入）只在预览里列，不并进来。
- 不迁移的：来源的图标（封面按落樱的默认规则推导）、游玩时长、账户、来源的全局设置（只迁移实例级的覆盖项）；不写 `modpack.json`，导入的实例不算整合包实例；Mod 的来源记录（Prism 的 `mods/.index`、Modrinth App 的内容库、CurseForge 的 `installedAddons`）不转成落樱的 Mod 卷宗。Prism 系特有的组件（OptiFine 的 jar 修改、LiteLoader、自定义 patches）不导入，只在预览里列出，这类实例导入后可能缺功能。
- 前端：任务的 `kind` 仍是 `modpack`（加类别要加数据格式号，见「长任务」），命令名 `import_foreign_instance`，去重键 `import_foreign_instance|<小写实例名>`，`metaFromSpec` 有自己的分支，`foreign_instance_unsupported` 进原样重试必然同样失败的码表。入口在实例库页头的「从其他启动器导入」；查询 key 是 `foreign:scan`、`foreign:folder:<路径>`、`foreign:preview:<来源引用的 JSON>`、`foreign:batch:<各项来源引用与 skipSaves 的 JSON>`；官方启动器的安装配置在列表里勾选，进批量确认后逐个入队，几个已勾选的配置共用同一个游戏文件夹（路径不分大小写、去掉末尾分隔符后相同）时存档只随其中最近游玩（`last_used` 最新，没有的最低，一样时取列表里靠前的）的那个导入，其余的带 `skipSaves`，任务参数里只在为真时写这个键；选文件夹经外壳的 `pickFolder`，浏览器预览里没有这个对话框，如实拒绝。

**设置映射**（`foreign.rs` 的 `map_settings`、`apply_mapped`，导入与 PCL、HMCL 迁移共用）：

| 项 | 规则 |
| --- | --- |
| 最大内存 | 0 不迁移；否则按 512 MB 取最近的倍数（正好居中时向上），至少 1024：800 → 1024，1280 → 1536，4000 → 4096，7008 → 7168 |
| Java | 必须是绝对路径且是存在的文件，否则不迁移 |
| JVM 参数 | 去首尾空白，空串不迁移。数组形式的来源（Modrinth App）经 `join_jvm_args` 拼成落樱的写法：含空白、双引号、反斜杠或为空的参数用双引号括起，内部的 `\` 写成 `\\`、`"` 写成 `\"`，`petalfall_launch::split_args` 能原样切回 |
| 窗口 | 宽高都在 `RESOLUTION_WIDTH`、`RESOLUTION_HEIGHT` 范围内才迁移，超出的不迁移；写着 1280 × 720 的也迁移。写入尺寸或全屏后，实例记为单独设置窗口，不再跟随全局 |
| 全屏 | 来源写了的都迁移，全屏与不全屏一样 |
| 版本隔离 | 只有 PCL、HMCL 有：隔离为 `enabled`，不隔离为 `disabled`；导入新实例时不用这一项（一律 `enabled`） |
| 介绍 | 去首尾空白，空串不迁移 |

- 来源明确写了窗口尺寸或不全屏时，等于落樱默认值（1280 × 720、不全屏）的也写成实例自己的设置（`window_follows_global` 为 `false`），否则实例会用上全局的窗口，与来源不符；来源没写的跟随全局。
- 映射时丢下的（内存为 0、Java 不在或不是绝对路径、窗口超出范围）与各家读到却不迁移的（最小内存、以最大化窗口启动、游戏参数、环境变量、启动前后命令与包装命令、PCL 强制指定的 Java、HMCL 的自定义运行目录等）都进 `ignored`。启动前命令、退出后命令与环境变量落樱有对应的设置项，但只由玩家本人填写（见「启动前后命令与环境变量」），原因是 `enter_manually`，界面提示可在实例设置中自行填写；游戏参数、包装命令与 Prism 的 `PreLoadCommand` 仍是 `no_counterpart`。`ignored` 的每项 `{ key, reason }`：`key` 是来源里的键名，映射时才丢下的用落樱的字段名（`SettingField` 的 serde 名：`memory_mb`、`java`、`jvm_args`、`resolution`、`fullscreen`、`isolation`、`description`）；`reason` 是种类加参数（`IgnoredReason`），前端按当前语言写成句子。
- `apply_mapped(settings, mapped, only_defaults)`：`only_defaults` 为真时只改落樱这边仍是默认值的项（内存未设、Java 自动、JVM 参数为空或只有空白、窗口等于默认、不全屏、隔离跟随全局、没有介绍），返回因已自定义而保留的项；写入前调用方照常 `validate()`。窗口有 `window_follows_global` 标记的以标记为准：跟随全局时尺寸与全屏都算默认，单独设置时都算自定义。写入尺寸或全屏后标记改为 `false`；原来跟随全局的，存着却不生效的尺寸与全屏先归为默认，只迁移其中一项时另一项不会跟着变成实例自己的设置。

**PCL、HMCL 的版本设置**（`foreign/pcl.rs`、`foreign/hmcl.rs`、`foreign/settings_migrate.rs`）：只针对当前游戏目录，从设置页「游戏目录」卡的「读取 PCL、HMCL 版本设置」进入；收下游戏目录、切换目录时都不自动做。

- PCL：`versions\<id>\PCL\Setup.ini`，每行 `键:值`（按第一个冒号切开），没有段，重复键后者生效；按 UTF-8 读、容忍 BOM，不是合法 UTF-8 时整份算读不出。内存：`VersionRamType` 为 1（自定义）时把滑杆刻度 `VersionRamCustom` 换成 GB（刻度 ≤ 12 为 `刻度 × 0.1 + 0.3`，≤ 25 为 `(刻度 − 12) × 0.5 + 1.5`，≤ 33 为 `刻度 − 25 + 8`，其余为 `(刻度 − 33) × 2 + 16`），乘 1024 四舍五入成 MB，没有 `VersionRamCustom` 时用 PCL 的默认刻度 15（3072 MB）；0（自动）与 2（跟随全局，缺省值）不迁移。版本隔离先看 `VersionArgumentIndieV2`（`True`、`False`），没有再看旧键 `VersionArgumentIndie`（1 开、2 关，其余不迁移）。Java：`VersionArgumentJavaV2` 为 3（强制指定，PCL 存在别的文件里）列为不迁移，为 0、1、2（按规则自动挑）时不迁移也不列；没有这个键、旧键 `VersionArgumentJavaSelect` 以 `{` 开头时取其中 JSON 的 `Path`。`Path` 是 `java.exe` 所在的文件夹（`ModJava.vb` 去掉了文件名），先认它本身是文件，再依次找文件夹里的 `javaw.exe`、`java.exe`，都没有时交出 `<文件夹>\javaw.exe`，由映射报未找到。JVM 参数取 `VersionAdvanceJvm`，按追加理解，与 `jvm_args` 同义；`VersionAdvanceGame`、`VersionAdvanceRun`（启动前执行的命令）非空列为不迁移。整数或布尔值写得不合法、`VersionArgumentJavaSelect` 的 JSON 读不懂或没有路径时整份算读不出，原因写明是哪个键。PCL 没有版本级的窗口设置。依据：PCL 源码的 `Settings.vb`、`ModBase.vb`（`IniGetContent`）、`PageInstanceSetup.xaml.vb`（`GetRam`）、`ModMinecraft.vb`、`ModJava.vb`；文件编码与 `VersionAdvanceJvm` 是追加还是替换没有核实。
- HMCL：新格式 `versions\<id>\.hmcl\config\instance-game-settings.json` 优先（HMCL 读到旧文件会迁移成它），否则读旧格式 `versions\<id>\hmclversion.cfg`；修改时间取所用的那一份。新格式只取 `overrideProperties` 里列出的属性，继承自预设的值不读（预设文件的位置没核实），不在集合里的版本隔离同样不迁移：`maxMemory`（`autoMemory` 同在集合里且为真时不迁移）、`javaType` 为 `CUSTOM` 且 `customJavaPath` 也在集合里时的路径（只切到自定义、没改路径时用的是预设里的路径，读不到；`DETECTED`、`VERSION` 列为不迁移）、`jvmOptions`、`windowType`（`FULLSCREEN` 为全屏，`MAXIMIZED` 列为不迁移）、`width` 与 `height`（两个都在集合里才迁移，四舍五入取整）、`runningDirectory`（为空即隔离，有值是自定义运行目录，列为不迁移）；`minMemory`、`gameArguments`、`environmentVariables`、`commandWrapper`、`preLaunchCommand`、`postExitCommand` 在集合里且非空时列为不迁移。旧格式：`usesGlobal` 为真时整份不迁移（仍算有设置文件）；`gameDirType`（名字或序号）为 `VERSION_FOLDER` 隔离、`ROOT_FOLDER` 不隔离、`CUSTOM` 列为不迁移；Java 认 `javaVersionType`（名字或序号）与更早的 `java` 两种写法：自定义取 `javaDir`，`DETECTED` 与 `java` 里写的具体版本号取 `defaultJavaPath`（HMCL 记下的所选 Java 的路径），它为空时列为不迁移，`VERSION` 列为不迁移；`autoMemory`（缺省为真）为假时取 `maxMemory`；`javaArgs`；`fullscreen`、`width`、`height`（0 当作没设）；`minMemory`、`minecraftArgs`、`environmentVariables`、`wrapper`、`precalledCommand`、`postExitCommand` 非空列为不迁移。两种格式里内存不大于 0 都视为没设（HMCL 改用自己估算的值）。认不出的枚举取值（`javaType`、`windowType`、`gameDirType`、`javaVersionType`）只把这一项列为不迁移，原因为「无法识别 HMCL 中的取值 X」；JSON 类型不对（如 `maxMemory` 写成字符串、`overrideProperties` 不是字符串数组）才整份算读不出。版本目录里有 `modpack.cfg` 的整合包实例在 HMCL 中总是隔离运行，这里不特殊处理，隔离只看上面的键。依据：HMCL 源码的 `LegacyGameSettingsMigrator.java`、`GameSettings.java`、`JavaVersionType.java`、`GameWindowType.java`、`HMCLGameRepository.java`。
- 一个版本目录两家都有时取修改时间较新的一份，一样新时取 PCL；任一份读不出，这个实例整个算读不出（`read_launcher_settings`）。
- 预览：以「使用」方式核对游戏目录后逐个实例读，只列有设置文件的，按 id 不分大小写排序。每个实例把映射结果以 `only_defaults = true` 套到当前设置的副本上，得出 `kept` 与 `changes`（去掉保留项后的映射结果；一项要改的都没有即无需写入，前端不提交它）；读不出的（来源的设置文件读不懂、读盘出错，以及这个实例自己的 `settings.json` 损坏或读不了）进 `broken`，`path` 取出问题的那个文件，原因取完整原因链，不让一个实例拖垮整份预览；其余错误（实例目录不见了、阻塞任务异常结束等）照常报出。只读，不占锁。
- 写入：`ids` 为空或有空白项报 `invalid_argument`；`ensure_game_dir` 核对后逐个实例在 `game_dir` 下以 `modifying` 占住，按此刻的盘面重算（不信任预览结果），有改动才 `validate()` 后写 `settings.json`。遇到第一个错误即停并报错，已写的保留：重跑时那些项已不是默认值，不会重复改。PCL 里关了版本隔离的版本写成 `disabled` 后按不隔离启动，读的是游戏目录根下的 `mods`。前端写完让这些实例的设置查询失效、重读实例列表；预览的查询 key `foreign:launcher-settings` 写完失效，也随切换游戏目录失效（`GAME_DIR_SCOPED_RESOURCES`）。

**Modrinth App 的库**（`foreign/modrinth_app.rs`）：`app.db` 是 SQLite（WAL 模式），用 `rusqlite` 只读打开。只读打开 WAL 库时 SQLite 会在库旁建出 `app.db-wal`、`app.db-shm`，关闭后也不删，所以分两种情形：库旁没有 `app.db-wal`（Modrinth App 没在运行）时用 `file:` URI 加 `immutable=1` 打开，不加锁、不建任何文件；有 `-wal`（它在运行）时按 `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` 打开、`busy_timeout` 2 秒，这时两个文件本来就在，不会新建，读取时照常更新 `-shm` 的内容。检查与打开之间恰好启动 Modrinth App 时可能读到旧数据或读取报错，报错时整个来源列为读不出。依赖开 `bundled`，自带一份 SQLite：系统里没有可依赖的 SQLite，库里的 JSONB 列要 3.45 以上才读得懂（经 `json()` 取文本）；工作区本来就在编 `aws-lc-sys`、`ring` 的 C 源码，多一份不改变构建前提，第三方许可清单照常从 `cargo metadata` 生成。

- 按 `sqlite_master` 认库形：有 `instances` 表是新库（2026 年 6 月起），只有 `profiles` 表是旧库，都没有报 `foreign_instance_invalid`（无法识别 Modrinth App 的数据格式）。`settings.custom_dir` 先用 `PRAGMA table_info(settings)` 看这一列在不在再读。
- 只查上面列出的实例相关的表与列。库里另有账户表（含登录令牌），代码不查它。
- Modrinth App 开着时库可能正被写或被锁，打不开时报 `foreign_instance_invalid`，原因末尾请玩家关闭 Modrinth App 后重试；锁冲突实际多发生在查询时，查询遇到 `SQLITE_BUSY`、`SQLITE_LOCKED`、`SQLITE_CANTOPEN` 同样带这句，不是 SQLite 库、表结构对不上的报错不带。它的库形在 2026 年改过两次（6 月删掉 `profiles` 表、改成 `instances` 等三张表，9 月加了共享的内容库），之后还可能再改：读不懂时整个来源列为读不出并写明原因，不静默跳过，要跟着维护。内容库里的文件在实例文件夹里可能是硬链接或 reflink，复制按内容读，不受影响。

**数据与隐私**：不加数据格式号。实例设置只写已有字段的已有取值，窗口另写 `window_follows_global`，它是带默认值的可选字段，不需要加号；未完成标记与任务的 `kind` 都沿用 `modpack`；新命令名 `import_foreign_instance` 只在旧版本里点「重试」时被拒（任务日志里有不可重放的命令），读任务日志不受影响；不写 `modpack.json`，不新增落盘文件。没有新的联网地址；读其他启动器的本机文件只在玩家发起时发生，读到的内容不外传。

### 整合包就地更新

把从平台（Modrinth、CurseForge）导入的整合包实例对齐到平台上的另一个版本（`petalfall-core` 的 `pack_sync/`，命令在外壳的 `commands/modpack_sync.rs`）。只动归属账本里记着的文件，账本外的文件一个字节不改。一次更新分四段：计划（目标版本、账本与盘上三方逐个落点合并，按目录的策略定下每个文件怎么处理）、暂存（下载与解出到实例的 `.petalfall/sync-staging/` 并校验）、应用（先写应用日志，再逐步同卷改名）、收尾（写账本、`modpack.json` 与更新记录，删日志）。期望状态、平台归属、回到上一版的可见性核对这些问平台的环节按来源平台分派，下面写的是 Modrinth 一侧，CurseForge 一侧见「整合包跟随的 CurseForge 适配」。

前置（计划与更新共用，`task.rs` 的 `preflight`）：游戏目录以「使用」方式核对；实例要有 `modpack.json` 且来源是平台（Modrinth 或 CurseForge），没有或是本地文件导入的报 `modpack_sync_not_platform`；实例要隔离着（`resolve_working_dir` 给出 `isolated` 且工作目录就是实例目录），否则报 `modpack_sync_isolation_off`：工作目录是共用的游戏目录时，改的是别的实例也在用的文件；带着应用日志报 `modpack_sync_pending`。没有日志这一条排在问平台之前，这之前不写实例目录。

**落盘**（都在实例的 `.petalfall/` 下，随实例移动与改名；导出整合包时整个元数据目录本来就跳过）：

| 文件 | 内容 |
| --- | --- |
| `subscription.json` | 跟随级别（`none`、`prompt`；`auto` 只定义，这一版不收）、暂停（`paused.reason` 为 `rollback`、`downgrade` 或 `delisted`）、下架信号、发布后被改过的版本、见过的最晚发布时刻。没有这个文件的平台实例按「提示」，本地文件导入的按「不跟随」 |
| `sync-state.json` | 归属账本：包记录（平台、工程、版本、包 sha512、怎么建的）与整合包里每个文件的记录 |
| `sync-journal.json` | 应用日志：逐步的前后样子、移出与移入的位置、前后两份账本与 `modpack.json`、收尾要追加的更新记录；只在应用中途存在 |
| `sync-history.json` | 更新记录，追加在末尾，只留最近 50 条（`HISTORY_KEEP`）；命令按新的在前交出 |
| `sync-backups/<备份 id>/backup.json` | 一份备份的记录；换下来的文件改名存成同目录下的 `blobs/<序号>.bak`，不以 `.jar` 结尾，加载器与资源包扫描读不到 |

五种都是新文件，旧版本不读，不加数据格式号。各自带格式号（`SUBSCRIPTION_FORMAT`、`SYNC_STATE_FORMAT`、`SYNC_JOURNAL_FORMAT`、`SYNC_HISTORY_FORMAT`、`SYNC_BACKUP_FORMAT`），永远是 1，要做旧版本读不了的改动就换文件名。为了以后只做加法：顶层与逐条记录都原样保留不认识的键；引擎自己的枚举存成字符串，认不出的取值（更新的版本写的）原样写回（`store.rs` 的 `Lenient`），对外的 DTO 报 `unknown`，跟随级别例外报 `prompt`（它决定要不要打扰玩家，取保守的一档）。读不懂照实报 `json_file_invalid`，不当成没有。时刻字段（`at`、`created_at`、`seen_at`、`established_at`）一律 Unix 毫秒。`subscription.json` 在进程内按路径排队改写：实例页的新版本检查不占实例，可能与更新任务同时改它。

**账本与比较口径**（`store.rs`、`hash.rs`、`disk.rs`）：校验值写成 `sha1:<40 位>`、`sha512:<128 位>`、`crc32:<8 位>`（十六进制小写），按整串比；前缀认不出时原样写回，对盘时改按 sha1 算（对不上就按改过处理）。每个文件记两组值：`pack` 与 `pack_size` 是整合包声明的（远程文件的 sha1，覆盖文件的 CRC32），`written` 与 `size` 是落樱落盘后的样子；另有修改时刻 `mtime_ms`、`.jar` 与 `.zip` 的 sha1、Modrinth 文件的 sha512、工程与版本 id、来历（`provenance`：`platform`、`bundled`、`unknown`）、策略与玩家选了保持不要的 `kept_away`。落樱自己改写的文件（改写集合：根目录的 `options.txt` 与三份模组默认设置，导入与就地更新都经 `game_lang::rewrite_pack_bytes` 按设置 `follow_system_game_language` 去掉默认语言行）记改写后的值；改写后成了空文件的不放、不入账，账本里原有它时也移出，盘上那份不动。启动前往模组默认设置补的行不算玩家的改动：算这三份的校验值之前，先按工作目录 `filled-options.json` 去掉记着的行（`game_lang::without_lines`），记账读不懂照实报错；更新换上新的这三份之后，记账里对应的补行记录随之去掉（`forget_filled_lines`）。

对盘快照（`disk::snapshot`）对账本与目标里的每个落点按盘上实际的写法找：逐级列目录、按 `fold_case` 不分大小写地配，先看原名再看 `<原名>.disabled`。大小与修改时刻都等于账本记的时直接取账本的 `written`，不读文件；否则读文件算。账本一方与快照用同一个毫秒口径（`disk::mtime_ms`），口径不同时只会让快路径失效。补账时玩家改过的文件 `size` 记应有大小、`mtime_ms` 记空，免得同样大小的改动被快路径当成没改。进每个目录前查 `link_guard::first_link_level`，文件本身是链接同样拦下，报 `modpack_sync_alias`：之后要在这些位置上改名，穿过链接就改到实例以外去了。`extra_mods` 数的是 `mods/` 顶层账本与目标之外的文件。

**按目录的策略**（`policy.rs` 的 `policy_for`，第一段按 `fold_case` 比；是落樱内部的规则，不是发出去的格式）：

| 路径 | 策略 | 含义 |
| --- | --- | --- |
| `mods/**`、`kubejs/**`、`scripts/**`，以及直接位于 `tacz/` 下的 `*.zip` | `managed` | 以整合包为准：玩家改过的进玩家备份后换回 |
| `config/**`、`defaultconfigs/**`、`resourcepacks/**`、`shaderpacks/**` | `soft` | 玩家优先：玩家改过的保留，摘要里提「整合包有新版」 |
| 根目录的 `options.txt`、`optionsof.txt`、`optionsshaders.txt`、`servers.dat` | `seed` | 只在盘上没有时放下，从不覆盖、从不删除 |
| 其余 | `other` | 只补盘上没有的新文件，不覆盖、不删除；可执行类的不放 |

`tacz/` 是 TaCZ 放枪包的目录，受管的只有直接放在它下面、以 `.zip` 结尾的枪包（`is_gun_pack_path`，扩展名不分大小写）：服务端只下发枪械数据，模型、贴图与音效要客户端本地有同一份枪包，所以以整合包为准。枪包是带 Lua 脚本的 zip，不算下文规则 3 的包目录，照规则 2 命中 `binary_header`，受管策略下的后果是先问再放。`tacz/` 下的其余路径仍是 `other`：TaCZ 自己往这里写默认枪包文件夹、`.export-state.json` 与 `tacz-pre.toml`，并在启动或 Mod 升级时重写，整合包把整个目录打进覆盖层时，这些文件按受管处理会与它来回覆盖；文件夹形式的枪包与它们分不开，一并按 `other`。发布服务器整合包时纳入的范围用的是同一条规则。

账本里记的策略认不出时按 `other`，最不会伤到玩家的文件；记成 `other` 的按现行的 `policy_for` 再判一次（`LedgerFile` 的判定用策略，撤下文件的处理与启动前查缺失的受管文件都用它）：目录规则后来把某个位置收进受管时，旧版本写下的账本还记着 `other`，照它判，整合包删掉的旧枪包会留在盘上并移出账本，与新版并存。目标的任何落点被 `pack_landing::protected_landing` 认作受保护时整次拒收、不跳过，报 `modpack_sync_protected_path`（`detail.path` 是包里的落点）：就地更新两类都拒，实例自己的版本 JSON、主 jar、natives 目录，与 `saves`、`screenshots`、`logs`、`crash-reports` 下的玩家数据。

**三方合并**（`planner.rs`）。D 是目标版本里的文件，L 是账本，K 是盘上；策略取 D 的，D 没有时取 L 的。「K 等于 D」比盘上与 D 落地后应有的校验值和大小（改写集合取改写之后的）；「K 改过」比 K 与 L 的 `written`、`size`；「D 变了」比 D 与 L 的 `pack`、`pack_size`。落盘写法：K 有用 K 的，否则 L 的，否则 D 的，大小写不同的同一文件既不删也不增。

| 情形 | `managed` | `soft` | `seed` | `other` |
| --- | --- | --- | --- | --- |
| D 有，L 无，K 无 | 放入 | 放入 | 放入 | 放入；命中文件头或可执行扩展名的不放 |
| D 有，L 无，K 有且等于 D | 只入账 | 只入账 | 只入账 | 不动，不入账 |
| D 有，L 无，K 有且不同 | 玩家的进玩家备份，换上整合包的 | 留着，以 D 作基线入账，提「整合包有新版」；玩家选了改用整合包的（`adopt_pack`）才换 | 留着，以 D 作基线入账 | 不动，不入账 |
| D 有，L 有，K 无（玩家删了） | 补回；选了保持不要（`kept_away`）的不补 | 同左 | 同左 | 同左，可执行类不放 |
| D 有，L 有，K 未改，D 变了 | 旧的进整合包备份，换新的；停用着的照停用名落地 | 同左 | 不动，账本的 `pack` 换成新值 | 同左 |
| D 有，L 有，K 未改，D 没变 | 不动 | 不动 | 不动 | 不动 |
| D 有，L 有，K 改过 | 玩家的进玩家备份，换上整合包的 | D 变了时留着玩家的、提「整合包有新版」，玩家选了改用整合包的（`adopt_pack`）才换；D 没变时不动 | 不动 | 不动 |
| D 无，L 有，K 无 | 移出账本 | 同左 | 同左 | 同左 |
| D 无，L 有，K 未改 | 进整合包备份（删除） | 同左 | 留在原处，移出账本 | 同左 |
| D 无，L 有，K 改过 | 留在原处，移出账本 | 同左 | 同左 | 同左 |

停用状态跟着走：同一次被删掉或移出账本的旧文件在盘上是停用名，而新放入的文件与它属于同一个平台工程（取账本的 `project_id` 或这次的平台归属），新文件以停用名落地；旧文件的工程查不到时，同目录里本次新放入、没能和删掉的启用文件按工程配上的文件，在摘要里提「可能被重新启用」。放入或换上的平台文件与它替下的那个（同一落点的旧文件，或这次删掉、移出账本的同工程文件，Mod 换版本时文件名多半跟着变）都查得到归属、属于同一工程而发布得更早的，记为较旧，降级理由里列的就是 `mods/` 顶层这类 Mod 的名字。

**平台归属**（`source_modrinth.rs` 的 `modrinth_attribute`）：要放入或换上的文件，与这次要换下、删除的账本文件（以及停用着、缺工程记录的），按 SHA-512 批量反查属于平台上的哪个工程（`POST /version_files`，每批 500 个），再按查到的工程 id 批量取名称（每批 100 个）。只有下载地址全是 `https://cdn.modrinth.com` 的文件才算平台文件、才发出它的哈希；有一个地址指向别处（GitHub、GitLab 等）就按整合包自带处理，查得到也不算。账本一侧没有地址，凡来历不是 `bundled` 的都发。任一请求没有完整成功、响应缺了要用的字段，整次报 `modpack_sync_unverified`：归属决定了哪些文件要先问玩家，查不全时不能当成「都是平台文件」放行。

**需要先问的四条**（`policy.rs` 的 `GateRule`，`sniff.rs`、`probe.rs`）：放入或换上的文件里不是平台文件的，依次看：

1. `mods_dir`：`mods/` 下任意深度，不论扩展名。
2. `binary_header`：文件头是 zip（`PK\x03\x04`、`PK\x05\x06`、`PK\x07\x08`）或 Windows 可执行文件（`MZ`），且不在 `resourcepacks/`、`shaderpacks/` 下。
3. `code_in_pack`：`resourcepacks/`、`shaderpacks/` 下的压缩包里有 `.class`、`.jar` 或 `META-INF/MANIFEST.MF`。
4. `executable_ext`：去掉一段 `.disabled` 之后的扩展名属于可执行一类（`jar exe dll bat cmd com ps1 psm1 vbs vbe js jse wsf wsh hta lnk url msi msp scr cpl reg pif`），且不在 `kubejs/`、`scripts/` 下。

命中的各出一条确认理由；`other` 策略里命中第 2、4 条的直接不放。第 1、4 条只看路径；第 2、3 条要读字节：计划时从远端按范围读（覆盖文件经 `RemotePackReader::read_entry_head` 只取条目开头，同时最多 8 个；平台反查不到的清单远程文件对它的地址发 `Range: bytes=0-7`，落在资源包、光影目录且开头是压缩包的整份下到暂存区，暂存那一步直接复用），要读的覆盖文件超过 32 个、或其中有资源包与光影目录下的条目时，先把整包下到暂存区再从本地读。资源包与光影的压缩包解进内存列目录，上限 64 MiB，超过按读取没有完整成功处理：整合包自带超过 64 MiB 的资源包或光影时这次更新报 `modpack_sync_unverified`，重试也一样。更新开工复核计划时一律先下整包、从本地读。任一读取没有完整成功，整次报 `modpack_sync_unverified`，不当成没命中放行。

**确认理由与计划指纹**（`summary.rs`）：理由依次是逐个文件的内容理由（`content:<落点比较键>`）、删除过半（这次删掉加移出账本的条目数的两倍超过更新前账本里的条目数，`mass_delete`）、要下载的远程文件超过 1 GiB（`large_download`）、换了版本线（`line_change`）、降级（目标的发布时刻早于当前，`downgrade`，带降级的 Mod 名）、目标版本发布后被改过（目标在 `modified_versions` 里，`modified_after_publish`）。计划指纹 `digest` 是一段规范化 JSON 的 sha256 十六进制，只取决定盘上结果的部分：目标版本 id、包 sha512、版本线变化、玩家的三组选择（各自排序）、按落点排序的每个条目（落点、动作、进哪类备份、是否停用名落地、落地后应有的校验值），不含提示与理由，所以内容核对从「下载前」挪到「下载后」指纹不变；默认语言开关在计划与更新之间变了，改写集合落地后的样子跟着变，指纹也变。摘要里 Mod 只数 `mods/` 顶层的 jar（停用的也算），同一落点换新的、以及同一次里删掉的与新放入的属于同一工程的配成「更新」，配上的不再出现在新增与移除里；整合包自带而改了的文件计数里不含这些 Mod 与 `kubejs/`、`scripts/` 下的脚本（脚本另有计数，只数新增与换新的），免得同一个文件出现两次。

**补账**（`backfill.rs`）：导入时还没有账本的老实例，第一次计划时取当初导入的那一版的期望状态逐个比盘：与应有值相同的记为没改过，不同的同样以应有值为基线入账（之后按「玩家改过」处理），盘上没有的列出来，由玩家选补回（`restore_missing`，两边都没选时也补回）还是保持不要（`keep_missing`，入账并记 `kept_away`）。只看那一版里有的文件，账本外的文件不碰、不记；`established` 为 `backfill`，`hash_source` 为 `platform_now`。补出的账本先只在内存里，更新任务在暂存之前落盘。那一版平台上已取不到时报 `modpack_sync_backfill_unavailable`，只能重新导入为新实例。

**加载器与版本线**（`loader.rs`）：`line_change` 比账本的包记录与目标：游戏版本与加载器种类都同、只有加载器版本不同时随更新自动升（`LineChange::LoaderVersion`，不单独问）；种类或游戏版本不同算换线（`LineChange::Line`），出一条确认理由。加载器版本对外报去掉游戏版本前缀之后的写法（Forge 报 `47.2.0`，不报 `1.20.1-47.2.0`）。要换时在暂存之后按导入的口径装目标的原版与加载器（先记依赖版本、装完核对，`ensure_natural_versions_usable` 照样拦被占用的目录，报 `modpack_base_occupied`），把生成的实例版本 JSON 写进暂存区的 `instance.json`，由应用日志的最后一步换上。就地更新时实例目录已经在，照装会把原版或加载器的 JSON 写进实例目录盖掉它的版本 JSON，所以安装前就按算出来的自然版本 id 拒收与实例同名的（`instance_name_invalid`，`rule` 为 `duplicate`），装完再按实际落下的 id 核一遍。

**暂存与应用日志**（`staging.rs`、`apply.rs`、`steps.rs`）：暂存目录是 `sync-staging/<版本 id>-<包 sha512 前 8 位>/`，里面是 `pack.mrpack` 与按落点比较键 sha1 前 16 位扁平命名的 `files/<…>.bin`：路径短，也不会被加载器或资源包扫描读到；与实例在同一个卷上，落地全靠同卷改名。同一目录在进程内排队，计划命令与更新任务共用同一份包，已有且对得上的文件不重下；每次算计划时清掉 7 天没动过的暂存目录（以目录自身的修改时刻判，带着应用日志时不清），更新成功后删掉这次的。整包按平台给的大小（有 sha1 时连同 sha1）下载，落盘后另核 sha512，不符报 `modpack_sync_pack_mismatch` 并删掉这份；远程文件带 sha1 与大小下载，失败换下一个地址，有 sha512 的落盘后另核；覆盖文件从暂存包按条目序号解出（`extract_entries_to`），解完核 CRC32 与大小；改写集合里的文件改写后覆盖暂存那份，计划之后改写结果变成「删掉」的报 `modpack_sync_unverified`。下载前按要放入的字节数核对剩余空间（`backups::ensure_space`，留 64 MiB 余量），不够时从旧到新删整合包备份、最多删到只剩一份，仍不够报 `modpack_sync_disk_space`。

应用：`build_journal` 先排要删的旧文件移进备份，再换文件，再放新文件，实例版本 JSON 一步（目标写作 `:instance-json`）排在最后；删在前，整合包把某个文件换成同名目录时目录才建得出来。每步记应用前与应用后的样子（sha1 与大小）、旧文件移去的位置（`stash`）与新文件从哪来（`staged`），都相对 `.petalfall`。计划之后盘上又变了时按此刻的样子记：要删的文件已经不在就不排；要放新文件的位置上此刻有文件，照样先移进备份（计划没料到的那份进玩家备份），不直接覆盖。落地后的账本在排日志时就从暂存文件补齐 `written`、大小、sha1 与修改时刻（同卷改名不改内容与修改时刻），日志因此自带完整的 `ledger_after`；没放进来的文件（采纳、保留、未变的）不刷新记录。`run_journal` 先查全部目标的路径上有没有联接或链接，有就整次不动；再写备份记录、写日志，然后逐步改名：全程只用同卷改名，不对已有文件打开写入，每一步可以重入。收尾写 `sync-state.json` 与 `modpack.json`（改写版本 id、版本号、游戏版本、加载器、两个计数、推荐内存与 `source_format`，导入时刻等其余字段照旧）、追加更新记录，最后删日志。之后更新任务改订阅（降级时写暂停 `downgrade`，免得之后的检查把玩家刚选的旧版本推回新版；下架信号指向别的版本时清掉；见过的最晚发布时刻取较晚的）、轮换备份。

**续做与撤回**（`resume.rs`）：日志写下之后中断（进程被结束、出错），日志留着，实例进入「未完成」：启动被拒（外壳 `reserve_launch` 在核对游戏目录之后、读继承链之前调 `ensure_no_pending_apply`，报 `modpack_sync_pending`，`detail` 带 `id` 与 `to_version`），计划、更新、回到上一版与清备份同样报这个码。`finish_modpack_update` 逐步核对此刻做到了哪里：没开始、已完成、只做了前一半（换文件的一步断在两次改名之间：旧文件已进备份、新文件还在暂存处），或两次核对都对不上（`diverged`，多半是中断后被玩家改过）。`complete` 顺着做完，`revert` 倒序移回，已经到位的跳过；对不上的那一步不碰，落点移出账本，记进结果与更新记录的 `unlinked`（版本 JSON 写成 `<实例名>.json`）。`complete` 照应用的收尾写账本、`modpack.json` 与一条 `finish` 记录（中断的是改用配置时仍记 `adopt`，记录照改用配置说，不说成继续完成）；`revert` 写回日志里更新前的账本（没有就删掉 `sync-state.json`，回到未建账）与 `modpack.json`，删掉这次的备份，记一条 `revert` 记录（中断的是改用配置时两端是同一版，整合包卡的更新记录里两端相同的记录只写那一版）。收尾中途再断时日志还在，下次从头核对得到同样的结果，同一 id 的记录不重复追加。完成或撤回之后都轮换一次备份；完成的是一次中断的回到上一版时，同样写下暂停 `rollback`。

**两类备份与轮换**（`backups.rs`）：一次更新最多写两份备份，id 为 `<更新 id>-pack` 与 `<更新 id>-player`（更新 id 是开工时刻的 Unix 毫秒）。整合包那份收要删的与整合包换新的旧文件，总会生成：它带着更新之前的账本（`ledger_before`）、`modpack.json`（`modpack_before`）、版本 JSON 的副本（`instance_json_blob`）与这次新放入的落点（`added`），回到上一版靠它，哪怕这次只加了文件；玩家那份收玩家改过而被换回的文件，没有文件就不生成。改用整合包的配置只写玩家那份（`origin` 为 `adopt`，`replaced_by` 是当时的版本），换下的模组默认设置的补行记账记在这一份上。记录里文件的 `path` 与 `added` 是账本写法（不含 `.disabled`），盘上是不是停用名看 `disabled`。轮换（`rotate_backups`）：blob 已全部移回实例的（回到上一版用掉的）删掉；整合包那类按创建时刻只留最新两份（回到上一版时写的也算一份），玩家那类放满 90 天删。自托管签名整合包照已应用的同一版重新对齐（改选可选组、补下缺的文件）留下的整合包那份不算一版：它新放入的落点并进换成这一版的那份的 `added`，然后删掉（`fold_realigns`），否则更新之后改选两次可选组就把真正的上一版挤掉。占用按份累计 blob 大小，整合包那类按版本列出、玩家那类只给合计；`clear_modpack_backups` 可清整合包、玩家或全部（全部连同认不出类别的与没写下记录的残留目录）。

**回到上一版**（`backups.rs` 的 `rollback_target`、`rollback_journal`，`admin.rs` 的 `rollback_modpack`）：目标是换成当前版本的那次更新留下的整合包备份里最新的一份，连同同一次的玩家备份，两份的 blob 都得齐（在盘上、大小与记录相符）才给出；那次更新之后在当前版本上改用整合包的配置留下的玩家备份（`origin` 为 `adopt`、`replaced_by` 是当前版本、不早于那份整合包备份、blob 齐的）从旧到新一并带上，排在那次更新的两份之后，同一落点已经排过的不再排，回去的是更新之前的那一份；传入的 `backupId` 不是它报 `modpack_sync_no_backup`。`allowUnlisted` 不为真时先向平台核对上一版还看得见（取得到、属于这个工程、状态为 `listed`），看不见报 `modpack_sync_rollback_unlisted`，请求失败照实报错；为真时不发请求，离线也能回去。回去走同一套应用日志：备份里的每个文件排成「盘上此刻那份移进新写的回滚备份、备份那份移回原处」，盘上已是备份那份的不排；那次新放入、此刻仍在账本里的落点排成移走；版本 JSON 在最后；收尾写回备份记着的账本与 `modpack.json`。换下来的文件按此刻的账本分类：与账本 `written` 相同的进整合包类、其余进玩家类，两份新备份的 `origin` 为 `rollback`。做完写下暂停 `rollback`、轮换备份。已知局限：那次更新已去掉的模组默认设置补行记录补不回来，之后对盘这几份可能被判成玩家改过，结果是保留不覆盖。

**改用整合包的配置**（`adopt.rs` 的 `adoptable_pack_files`、`adopt_pack_files`）：soft 策略的配置被玩家改过、整合包又出了新版时，更新保留玩家那份，账本的 `pack` 换成新值而 `written` 不动，之后的计划判为没有变化，不再给改用的机会。差异摘要里可以逐个勾选改用（`adopt_pack`）；事后改用走这一条，自动更新与签名整合包启动前的更新不出差异摘要，只有这一个入口。可改用的是在某条更新记录的 `soft_kept` 里出现过、此刻仍在账本里、是 soft 策略、不是保持不要、盘上与 `written` 不同（玩家改过）、也与 `pack` 不同的落点；带着应用日志、还没建账，或签名整合包缓存的已验签清单不是当前这一版（回到上一版之后、查到新版还没更新）时为空，只读本机。改用取整合包当前版本的期望状态：平台整合包要求账本的版本就是 `modpack.json` 记的版本，按它重取；签名整合包取缓存的已验签清单，它已不是当前这一版时拒绝。传来的每个路径都要在账本里、在当前版本里且是 soft 策略、改写后不是「不该放下」，盘上也还在，否则整次报 `modpack_sync_adopt_unavailable`，什么都不动。盘上已与整合包那份相同的只把账本记成整合包写下的样子，其余排成换掉（玩家那份进玩家备份）；覆盖文件只在整合包本体里，暂存区里没有核对得上的一份就重新下载。排同一套应用日志（`kind` 为 `adopt`），两端都是当前版本，收尾把这些落点的 `written`、大小、修改时刻记成落地后的样子，`modpack.json` 不变，追加一条 `adopt` 记录（`player_backed_up` 列换下的文件），签名整合包不结算绑定。中断后的续做与撤回同更新，完成时不结算绑定。

**占用与取消**：四个长任务（更新、回到上一版、处理中断的更新、改用整合包的配置）都以「安装中」（`InstanceActivity::Installing`）占住实例，连同继承链与要换上的基底一并占住（`acquire_with_chain`）：更新取 `begin_modpack_update` 算出的目标原版与加载器的自然版本 id，回到上一版取 `rollback_bases`（还原后的版本 JSON 继承的），处理中断取 `pending_bases`（日志前后两份 `modpack.json` 各自的），改用配置不换版本，只占继承链。期间启动、改名、删除、补全与改 Mod 都报 `instance_busy`。任务类别都是现有的 `modpack`，`TASK_KINDS` 不加取值。更新、回到上一版与改用配置在应用日志写下之前随时可以取消，1 秒内以 `cancelled` 返回，实例不动，暂存区留给下次接着用；日志写下之后不看取消，做完照常返回，中途出错报错误本身、日志留给 `finish_modpack_update`（命令层走 `run_until_applied`，不用 `TaskHandle::run` 在宽限期满后丢下主体，免得改名做到一半被截断）。处理中断的更新从一开始就有日志，全程不看取消。计划命令占「修改中」（与游戏运行兼容），登记任务只为能取消，只在要先把整包下到暂存区时推下载快照，不推步骤。清备份与设跟随级别占「修改中」、不登记任务；状态、版本表、更新记录与可改用的配置不占实例。

**命令**（`lib.rs` 的 `generate_handler!` 里 `// -- modpack sync --` 一块；`id` 是实例名，`versionId` 是平台上整合包的版本 id，嵌套对象的键与出参都是 snake_case）：

| 命令 | 入参 | 出参 | 说明 |
| --- | --- | --- | --- |
| `modpack_sync_status` | `{ id }` | 整合包卡要的本机状态 | 不联网。绑定、当前版本、跟随级别、暂停、下架信号、未完成的更新（种类与前后版本）、回到上一版的目标、备份占用、受管 Mod（账本里 `mods/` 顶层、不是保持不要、盘上在的，经快照的快路径判改没改过；有日志时为空）。本地文件导入的照常返回，级别为 `none`；`managed_mods` 走对盘快照，`mods/` 下有联接时整条命令报 `modpack_sync_alias` |
| `list_modpack_versions` | `{ id }` | 版本下拉，发布时刻新到旧 | 取全量原始列表（同新版本检查，不进 5 分钟缓存），只留 `listed` 且有主文件的；标出当前、同线、更新与发布后被改过的 |
| `plan_modpack_update` | `{ taskId, id, versionId, choices? }` | 计划：条目、摘要、理由、指纹、补账结果 | 目标版本取不到报 `modpack_sync_version_unavailable`，不属于绑定的工程报 `modpack_sync_version_mismatch`，主文件缺 sha512 报 `modpack_sync_unverified` |
| `update_modpack` | `{ taskId, gameDir, id, versionId, planDigest, confirmed, choices? }` | 结果 | 开工时照计划命令重算（内容核对一律先下整包），指纹不同或有理由没在 `confirmed` 里报 `modpack_sync_plan_changed`（`detail` 带新指纹与没确认的理由），不改用「此刻的最新」 |
| `rollback_modpack` | `{ taskId, gameDir, id, backupId, allowUnlisted? }` | 结果 | 见上面的回到上一版 |
| `finish_modpack_update` | `{ taskId, gameDir, id, mode }`，`mode` 为 `complete` 或 `revert`（前端另带 `pendingKind`，后端不读） | 结果，含 `unlinked` | 没有日志报 `modpack_sync_nothing_pending` |
| `modpack_update_history` | `{ id }` | 更新记录，新的在前 | 没有记录文件时为空 |
| `modpack_adoptable_files` | `{ id }` | 可改用整合包版本的配置（盘上写法），按比较键排 | 见上面的改用整合包的配置；不联网 |
| `adopt_modpack_files` | `{ taskId, gameDir, id, paths }` | 结果 | `paths` 为空报 `invalid_argument`；远程开关与签名者吊销同 `update_modpack`，当前版本被吊销同样拒绝 |
| `clear_modpack_backups` | `{ id, which }`，`which` 为 `pack`、`player` 或 `all` | 清完之后的占用 | 带着日志报 `modpack_sync_pending`：日志的移出位置就在备份区里，清掉就撤不回去了 |
| `set_modpack_follow_level` | `{ id, level }` | `null` | 这一版只收 `none` 与 `prompt`，本地文件导入的只收 `none`；设为 `prompt` 时同时解除暂停（启动前门禁与后台检查只对「自动」看暂停，选「提示」即恢复跟随，整合包卡上「提示」级别暂停时的「恢复跟随」就走这条），`none` 保留暂停，此时卡上不显示暂停行，改选别的级别再照上面处理 |

`mode`、`which`、`level` 认不出，以及 `auto` 与本地文件导入的实例设 `prompt`，都报 `invalid_argument`（`detail { field, value }`）。四个任务命令带 `gameDir`，开工时当前游戏目录已不是它报 `game_dir_changed`。新版本检查 `check_modpack_update` 仍在 `// -- modpack --` 一块，见「导入与导出整合包」。

**错误码**（core 的 `SyncError` 经 `CoreError::PackSync` 到命令边界，`commands/error.rs` 的 `code` 模块各有一个常量；原文不嵌整合包给出的文字，要点名时放 `detail`）：

| 码 | 什么时候 | `detail` |
| --- | --- | --- |
| `modpack_sync_not_platform` | 没有 `modpack.json`；或版本表、计划、更新遇上本地文件导入的实例 | `{ id }` |
| `modpack_sync_platform_unsupported` | 来源平台不支持就地更新；Modrinth 与 CurseForge 都已支持，现在没有路径报它，码与映射留着 | `{ platform }` |
| `modpack_sync_isolation_off` | 实例没隔离 | `{ id }` |
| `modpack_sync_alias` | 落点路径上有目录联接或符号链接 | `{ path }`（本机绝对路径） |
| `modpack_sync_protected_path` | 目标要写受保护的落点 | `{ path }`（包里的落点） |
| `modpack_sync_pending` | 带着应用日志 | `{ id, to_version }` |
| `modpack_sync_plan_changed` | 更新开工时计划与确认时不同 | `{ digest, unconfirmed }` |
| `modpack_sync_unverified` | 平台归属、内容核对、包或设置文件的读取没有完整成功 | `{ what }` |
| `modpack_sync_version_mismatch` | 版本不属于绑定的工程 | `{ version_id, project_id }` |
| `modpack_sync_version_unavailable` | 平台上取不到这个版本 | `{ version_id }` |
| `modpack_sync_pack_mismatch` | 下载的整包与平台给的 sha512 不符 | `{ expected, actual }` |
| `modpack_sync_backfill_unavailable` | 补账要的当初那一版取不到 | `{ version_id }` |
| `modpack_sync_no_backup` | 没有可以回到的上一版，或传入的不是此刻的目标 | 无 |
| `modpack_sync_rollback_unlisted` | 上一版在平台上看不见 | `{ version_id }` |
| `modpack_sync_disk_space` | 删到只剩一份整合包备份仍不够 | `{ needed, available }` |
| `modpack_sync_nothing_pending` | 处理中断时没有日志 | `{ id }` |
| `modpack_sync_adopt_unavailable` | 要改用的配置有一个对不上此刻可改用的文件，或取不到整合包当前版本的内容 | 无 |

**步骤键**（`petalfall-install` 的 `InstallPhase`；前端 `INSTALL_PHASES`、`PHASE_WEIGHT`、`INSTALL_PHASE_LABEL` 三处同加，否则前端读到事件就抛错）：

| 键 | 出现在 | 权重 |
| --- | --- | --- |
| `modpack_sync_plan` | 更新：复核计划（含把整包下到暂存区与内容核对） | 1 |
| `modpack_sync_fetch` | 更新：下载与解出到暂存区 | 10 |
| `modpack_sync_apply` | 更新：替换实例里的文件 | 2 |
| `modpack_sync_restore` | 回到上一版 | 2 |
| `modpack_sync_resume` | 完成或撤回中断的更新 | 2 |
| `modpack_sync_adopt` | 改用整合包的配置：取出这些文件（覆盖文件要先把整包下到暂存区） | 10 |

更新开工按不换加载器预排 `[modpack_sync_plan, modpack_sync_fetch, modpack_sync_apply]`；复核出版本线或加载器版本变了时，新版本的文件与新的原版、加载器同时下，经 `PhaseAnnouncer::revise` 把 `modpack_sync_fetch` 换成 `downloads`，Forge / NeoForge 再加 `loader_queue`、`loader_processors`（`pack_sync/task.rs` 的 `update_phases`）。回到上一版只报 `modpack_sync_restore`，处理中断只报 `modpack_sync_resume`，改用整合包的配置报 `[modpack_sync_adopt, modpack_sync_apply]`。

### 整合包跟随的 CurseForge 适配

将从 CurseForge 导入的整合包实例接入新版本检查、版本列表、就地更新与回到上一版。状态定义与解析在 `petalfall-modplatform` 的 `curseforge.rs`，核心适配在 `petalfall-core` 的 `pack_source_curseforge.rs`、`pack_desired_curseforge.rs`、`pack_fetch_curseforge.rs`，由 `modpack_follow.rs` 与 `pack_sync/` 按来源平台分派。服主侧导出仍只支持 `.mrpack`、不接社区镜像、清单中 `required: false` 的可选文件维持不装；Mod 页与发现页的 CurseForge 版本列表继续走 `to_version_info`，下面的状态判定只用于整合包跟随。

**状态判定表**（`petalfall-modplatform` 的 `curseforge.rs`：`file_status` 常量、`CLASS_MODPACKS = 4471`、`CurseForgeFileState`、`CurseForgeFile::state()`）：`CurseForgeFile` 解析 `fileStatus` 与 `isAvailable`，`CurseForgeMod` 解析 `status` 与 `isAvailable`（工程级只看 404 与 `isAvailable`，不按工程状态码分支）。数值按 CurseForge 官方 `FileStatus` 定义写入，其中检出恶意、已删除、已归档与审核中等野外罕见状态尚未在真实接口实测，字段缺失一律按不可用兜底。判定按以下优先顺序执行：

| `fileStatus` | `isAvailable` | `CurseForgeFileState` | 用途 |
| --- | --- | --- | --- |
| `6`（`MALWARE_DETECTED`，检出恶意） | 任意（含缺失） | `Malware` | 按吊销处理，单列报告，不当候选 |
| `7`（`DELETED`，已删除）或 `8`（`ARCHIVED`，已归档） | 任意（含缺失） | `Withdrawn` | 下架信号，不当候选 |
| `4`（`APPROVED`，已批准）或 `10`（`RELEASED`，已发布） | `Some(true)` | `Usable` | 正常可用，可作候选与平台引用 |
| 其余取值或字段缺失（含 `4`/`10` 但 `isAvailable` 不为 `Some(true)`） | 任意 | `Unusable` | 不当候选，也不算下架 |

**新版本检查与版本列表（不下推加载器）**（`pack_source_curseforge.rs`、`modpack_follow.rs`、`pack_sync/admin.rs`、`pack_sync/delist.rs`）：

- 列表拉取：首轮调用 `client.mod_files(mod_id, None, None)`，不下推加载器与游戏版本，避免平台筛掉未贴标签的版本（每页 50、最多翻 10 页）。结果被截断（`truncated`）时，改按当前版本线的游戏版本再取一次 `mod_files(mod_id, None, Some(游戏版本))`（仍不下推加载器）；仍截断则归类为连不上（`UnreachableReason::Incomplete`）。原始列表按 `(base_url, mod_id)` 在进程内缓存 5 分钟（`PACK_LIST_TTL`），不复用 `modversions.rs` 那份不含状态的 `ModVersionInfo` 缓存。
- 当前版本可见性：列表请求回 404 视作整个工程已撤下；当前文件在列表里时看其 `state()`，不在列表里时经 `client.mod_file(mod_id, current)` 按文件 id 直查一次——取不到或为 `Withdrawn` 算版本下架，为 `Malware` 返回 `PlatformMalware`（整合包卡显示停用说明），其余状态视作作者收起了旧版本（不算下架，照常比较新版本）。
- 候选筛选：只收 `state() == Usable` 的文件；发布类型不比当前版本更不稳定（1 为 Release、2 为 Beta、3 为 Alpha，缺失按 Alpha）；按 `fileDate` 用 RFC 3339 解析时间戳比新旧（不比文件名，解析失败的不当候选；同一发布时刻取文件 id 较大的）；经 `normalize_curseforge_game_versions` 拆出游戏版本与加载器标签做版本线预筛（某维标签为空时不排除），标签对不上的较新文件记为 `other_line`（只作提示）。

**清单归一与补账**（`pack_desired_curseforge.rs`、`pack_sync/task.rs`、`pack_sync/backups.rs`、`pack_sync/model.rs`）：

- 目标整合包本体：先经 `mod_file` 查文件对象的 `state()`，更新目标用途（`DesiredPurpose::Target`）要求 `Usable`，检出恶意或其余非可用状态直接报 `pack_file_unavailable`，不转为先问玩家。本体下载地址沿用导入路径（文件对象直链、download-url 端点、开关打开时探测拼出的 CDN 地址，都拿不到时查认领副本，仍缺报 `distribution_blocked`），经远端范围读取读包尾中央目录与 `manifest.json`，由 `PackManifest::parse_curseforge` 解析版本线与推荐内存。覆盖层条目按中央目录里的 CRC32 与大小入期望状态（来源类别为整合包自带，覆盖层里的 `.jar` 与 `.zip` 标记待算 SHA-1）。
- 清单引用文件：经 `CurseForgeIndex::fetch`（已在 `modpack.rs` 放开为 `pub(crate)`）每批 200 调用 `POST /v1/mods/files` 与 `POST /v1/mods`，按工程大类经 `locate` 定落点，连同大小、SHA-1 与 `FileFetch::CurseForge` 写入期望状态。CurseForge 接口不提供 SHA-512，暂存下载校验完成后本地计算 SHA-512 写入账本。
- 引用状态按用途区分：`DesiredPurpose::Target` 下，任何非 `Usable` 的被引用文件一律报 `pack_file_unavailable` 使计划失败、实例不动；补账用途（`DesiredPurpose::Backfill`）容忍已被归档或不可用的历史引用文件（文件已在盘上，照常入账），但检出恶意仍失败、批量响应缺该文件报 `missing`。回到上一版的可见性核对（`backups.rs` 的 `target_visible`）按平台分派，CurseForge 侧检查目标文件仍可用。

**受限文件接进更新任务（更新任务只认 SHA-1）**（`pack_fetch_curseforge.rs`、`pack_sync/staging.rs`）：

- 下载阶段对 `FileFetch::CurseForge` 调用 `curseforge_fetch_plan`：落点被整合包覆盖层同名盖住的直接跳过，不拼地址也不探测；文件对象自带直链或 download-url 端点给的地址照常挂 CurseForge CDN 凭据；设置 `download_restricted_curseforge_files` 开着时，经 `curseforge_fallback_url` 拼出并探测的 CDN 地址不挂凭据。
- 上述途径都拿不到地址时查询认领副本：与导入允许退回 32 位文件指纹不同，**更新任务只在平台给出了 SHA-1 时接受认领副本**，没有 SHA-1 的受限文件不查认领副本、直接进入受限清单。仍有缺漏时整批报 `distribution_blocked`（实例不动）；已认领的副本经 `place_claimed` 复制进 `.petalfall/sync-staging/` 暂存区，不直接写入实例目录。
- 前端手动下载与认领弹窗（`BlockedFilesModal`）新增「从失败的整合包更新任务打开」来源，底栏按钮改为「重新更新」，认领完成后按原参数重排更新任务。

**错误归类与前端提示**（`modpack_follow.rs`、`commands/error.rs`、`app/src/copy/pack-source.ts`）：

- API 侧的密钥缺失、被拒与平台故障由适配归类为 `UnreachableReason` 随检查结果返回（`ModpackUpdateCheck::Unreachable { checked_at_ms, reason }`），不改既有全局错误码：

| 来源失败 | `UnreachableReason` |
| --- | --- |
| `CurseForgeKeyMissing`（无 API 密钥） | `key_missing` |
| API 主机返回 HTTP 401 或 403 | `key_rejected` |
| API 主机返回 HTTP 429 | `rate_limited` |
| API 主机返回 HTTP 5xx | `server_error` |
| 传输层失败与超时（`Http`） | `network` |
| 响应解析失败（`Json`）或按游戏版本重取后仍截断 | `incomplete` |

- 当前版本在平台被标为检出恶意时返回 `ModpackUpdateCheck::PlatformMalware { checked_at_ms, version_id }`。
- 新增错误码 `pack_file_unavailable`（`CoreError::PackFileUnavailable`，`detail` 为 `{ platform, project_id, file_id, state }`，`state` 取 `malware`、`withdrawn`、`unusable`、`missing`），用于目标或引用文件不可用时阻断更新计划。
- 前端放开 CurseForge 实例的整合包卡与版本检查，文案集中在 `app/src/copy/pack-source.ts`：`key_missing` 与 `key_rejected` 统一提示未能连接 CurseForge、更新落樱后可能恢复（未内嵌密钥的构建打开 CurseForge 实例正常显示该提示，不报错不崩溃）；`pack_file_unavailable` 说明该版本引用了平台上已经不可用的文件；`platform_malware` 在整合包卡上显示停用说明。

### 整合包启动前自动对齐、平台链接与吊销列表

在整合包就地更新基础上，接入启动前自动检查与对齐、「自动」跟随级别、平台链接订阅与维护者吊销列表。本节涵盖的新文件与可选字段均不增加数据格式号。

**启动入口的「检查中」状态与会话之前的卡**（`app/src/launch/launchView.ts`、`app/src/state/store.ts`、`app/src/state/pack-gate.ts`、`app/src/launch/useLaunch.ts`、`app/src/launch/PackGateDialog.tsx`）：

- 启动视图：`LaunchView` 新增 `{ kind: "checking"; since: number }`，在 `launchView()` 中排在多会话分支（`sessionOf`）之后、`installing` 之前；接进全部按 `kind` 分支的入口与页面组件（`LaunchCapsule`、`InstanceAvatar`、`Sidebar`、`CommandPalette`、`CardStatus`、`Hero`、`OverviewTab`、`CrashTab`、`pages/instance/model.ts`、`pages/instance/index.tsx` 与 `useLaunch.ts`）。`LaunchEntry` 补 `skipCheck()`、`cancelCheck()` 与 `hint: string | null`。
- 状态编排：`LauncherState` 新增 `packChecks` 与 `packEntryHints`（检查不是游戏会话，不占游戏进程）。`requestLaunch` 在多开准入与账户检查之后、`startLaunch` 之前，对带有平台与工程 id 的整合包实例写入 `packChecks[id]` 并调用 `pack_gate_check(id, "full")`；同一实例已在检查中直接返回（重入保护），取消或跳过检查（`skipPackCheck` 改调 `local_only`）靠递增 token 丢弃过期回音。
- 预取与联网记忆：首次实例列表读到后与打开实例页时由 `pack_gate_prefetch` 后台预查「自动」实例（只做 latest、不出计划，并顺带补取过期的吊销列表）；外壳 `PackGateCache` 保留 10 分钟（`PREFETCH_FRESH`）预取结果与 20 分钟（`UNREACHABLE_MEMO`）平台连不上记忆；网络由离线恢复在线时调 `pack_gate_forget_unreachable` 清空记忆；平台连不上的通知按平台每次运行只发一次。
- 门禁判定与预算（`crates/petalfall-core/src/pack_gate.rs`）：首字节预算 3 秒（`GATE_FIRST_BYTE_BUDGET`）、latest 总计 5 秒（`GATE_LATEST_BUDGET`，单次请求不退避重试 `max_attempts: 1`）、有新版本后的计划与来源信号核对总计 15 秒（`GATE_PLAN_BUDGET`，超时按「没能核对」照常启动当前版本）。判定按固定优先顺序执行：吊销命中或已记平台检出恶意 → `Blocked`；下架未确认或超过 7 天确认期（`TAKEDOWN_ACK`）→ `Takedown`；确认期内 → `Proceed(TakedownAcknowledged)` 并在入口下方留一行提示；非「自动」、已暂停或远程开关生效 → `Proceed`（开关生效带 `UpdatesPaused`）；`LocalOnly` 模式到此为止；否则按缓存、记忆期或限时拉取检查新版本、24 小时发布延迟（`DEFER_AFTER_PUBLISH`）、计划与来源信号。放行时在 `subscription.json` 记下 `launched_version_id`。
- 会话之前的卡与续接：`state/pack-gate.ts` 外部小容器（`askPackGate`）同一时刻只挂一张卡，挂载在 `AppShell.tsx` 的 `CreateInstanceMount` 旁，绘制三种卡：`confirm`（展示确认理由与差异摘要，可选更新并启动、按当前版本启动或取消）、`takedown`（按是否用该版本启动过 `launched_version_id` 区分普通警告与带微软账户安全页链接的安全提示，选「仍然按现有文件启动」调 `pack_gate_acknowledge_takedown` 记 7 天）、`blocked`（**不提供「仍然启动」**；版本吊销且可回滚时允许回到上一版，工程吊销只能转成普通实例）。结论为 `Update` 或玩家确认更新时排更新任务并在 `TaskMeta` 带上 `launchAfter`（保留 `quickPlay` 直达目标），任务落地后以 `local_only` 复核并接着启动；更新任务失败通知提供「重试」「按当前版本启动」「查看详情」。卡片带着来源 `purpose`：启动前检查挂的是 `launch`；自托管整合包卡上「立即更新」挂的是 `update`，这时 `allowedPackGateChoices` 去掉「按当前版本启动」「仍然启动」这类启动类选择，主按钮写「更新」，排的任务不带 `launchAfter`。

**「自动」级别、来源信号与转成普通实例**（`crates/petalfall-core/src/pack_signals.rs`、`pack_follow.rs`、`pack_detach.rs`、`pack_sync/store.rs`）：

- 绑定扩展字段：沿用 `Subscription` 既有的 `auto_consent`、`delay_24h` 与 `extra`，为 `AutoConsent` 补 `author_ids: Vec<u32>`（CurseForge 作者 id 升序）并与 `OwnerSnapshot` 桥接，为 `Subscription` 补可选字段 `takedown_ack_until_ms`、`launched_version_id`、`platform_malware_version_id`。
- 开启「自动」确认页（`app/src/pages/instance/follow/`）：由 `auto_follow_preview` 返回工程事实、归属、版本、按来源类别分开统计的文件数、先问项与规范化 JSON 的 SHA-256 `digest`。确认页由宿主绘制、不可跳过、没有「以后不再询问」，展示风险说明与「新版本发布满 24 小时再自动应用」勾选项；`enable_auto_follow` 重算预览核对 `digest`，不符报 `pack_preview_stale`，通过后落盘确认时刻、归属快照与延迟选项。
- 来源信号（`pack_signals.rs`）：自动更新核对计划时追加三项判定——新引入依赖工程创建不足 `NEW_PROJECT_DAYS`（30 天）或下载量低于 `SMALL_DOWNLOADS`（1000）出 `ConfirmReason::NewDependency`；Modrinth 新版本 `author_id` 未在更早版本上传者中出现出 `ConfirmReason::NewUploader`；归属（Modrinth 的 `team`/`organization`，CurseForge 的 `author_ids` 集合）与快照不同或老绑定缺快照时，直接将跟随级别降回「提示」并报 `OwnershipChanged`。任一核对请求未完整成功按「没能核对」放行当前版本。
- 转成普通实例（`pack_detach.rs`）：在实例 `modifying` 锁内先停用账本里的受管 Mod（`set_mods_enabled`），再将 `modpack.json`、`subscription.json` 与账本文件移进 `<实例目录>/.petalfall/detached/<Unix 毫秒>/`（移动中途失败把已移文件移回）；完成后实例不再识别为平台整合包。

**维护者吊销列表与远程总开关**（`crates/petalfall-core/src/revocation.rs`、`app/src-tauri/src/revocation.rs`、`.github/workflows/revocations.yml`）：

- 格式与兼容读法：UTF-8 JSON 文件 `revocations.json`（上限 1 MiB，`REVOCATION_MAX_BYTES`）配同名签名 `revocations.json.sig`（两层 base64 包装的 minisign 签名，上限 4 KiB，`REVOCATION_SIGNATURE_MAX_BYTES`）。顶层需满足 `format == "petalfall-revocations"`、`serial` 为正整数、`issued_at` 与 `entries` 数组（忽略不认识的顶层键，顶层不合规则整份拒收并沿用缓存）。条目支持 `project`、`version`、`file`（`sha1`、`sha512` 至少一栏，任一匹配即命中）与 `switch`（`stop_auto`、`stop_apply`、`stop_source` 须带 `platform`，按语义化版本闭区间 `[from, to]` 生效，省略或解析不了的版本端按不设限）。不认识的 `kind` 整条跳过并记 warn；认识种类里不认识的 `action` 按最严处理（`project`/`version`/`file` 按 `block`，`switch` 按 `stop_apply`）；缺必需字段或畸形哈希跳过并记 warn。匹配先后为工程、版本、文件哈希。
- 三级远程开关：`stop_auto` 停「自动」级别与开启自动跟随；`stop_apply` 停一切新的计划、更新与续做完成（报 `pack_updates_suspended`），回滚照常可用（目标被吊销时仍拒绝），中断续做只允许「移回」；`stop_source` 按平台停用该来源适配的检查与应用。
- 公钥、验签与防回放：所有通道共用测试版与正式版的发布公钥（`.github/release-updater.pub`，密钥号 `aeeab33bdc36d624`，`revocation_public_key()` 取 `channel_pubkey(Channel::Stable)`），使用 `minisign_verify::PublicKey::verify` 同时校验正文与全局签名（接受 `Ed` 与 `ED` 算法标记），不复用只验头部的 `verify_head`。签发命令不带 `--app-version`，可信注释按 tab 分隔的 `键:值` 解析（忽略未知键），要求 `file` 键恰好出现一次且等于 `revocations.json`——与自更新清单签名要求恰好一个 `version:` 互相隔离。本机保存见过的最高 `serial` 的原始字节与签名，首次加载重验；新取到的 `serial` 低于缓存则按回放拒收并记日志，等于缓存只刷新拉取时刻。
- 分发地址与拉取时机：按顺序问三处地址（`REVOCATION_ENDPOINTS`），签名在同名加 `.sig`，任一处取到并验过即止：
  - `https://petalfall.org/updates/revocations/revocations.json`
  - `https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/revocations/revocations.json`
  - `https://github.com/ShinoyukiMiyako/Petalfall/releases/download/revocations/revocations.json`
  拉取共用门面 HTTP 客户端并跟随联网代理，不受自更新 `check_updates` 开关控制；缓存超过 24 小时（`REVOCATION_REFRESH_AFTER`）时在启动前检查或预取中限时 3 秒（`REVOCATION_FETCH_BUDGET`）补取，取不到时沿用缓存。「设置 · 关于」通过 `revocation_status` 展示安全列表更新日期。发布流水线 `.github/workflows/revocations.yml` 配合 `.github/scripts/revocations.mjs` 与契约测试 `.github/scripts/revocations.test.mjs`，校验 `serial` 严格递增、签名不含 `--app-version`、仅在 `release-signing` 环境拿私钥且三处地址与客户端逐字一致。脚本对待签发的条目比客户端严：客户端会跳过或按最严处理的写法（不认识的 `kind` 或 `action`、多余或缺少的字段、畸形哈希、解不开的 `signer_key` 公钥）一律拒签，免得列表发出去了却有条目不生效。GitHub 那一处是固定标签 `revocations` 的 Release，第一次发布时新建，标成预发布、不占 Latest，之后只替换附件与正文。

**平台链接订阅、包哈希校验与窗口拖放**（`crates/petalfall-core/src/pack_link.rs`、`crates/petalfall-core/src/modpack.rs`、`app/src-tauri/src/drop.rs`、`app/src/shell/file-drop.ts`）：

- 链接解析与校验：`parse_pack_link` 只认 `https://` 下的 `modrinth.com`、`www.modrinth.com`、`curseforge.com`、`www.curseforge.com` 整合包工程页与版本/文件页路径（非整合包路径报 `not_modpack`）；平台主机用 http 报 `not_https`，其他主机不论 http 还是 https 都报 `unknown_host`（缺了 `#petalfall-key=` 的服务器整合包订阅链接，包括局域网 http 地址，也落在这里，界面据此提示向服主索取完整链接），http 与 https 以外的协议报 `not_https`。识别片段 `#petalfall-pack=<32 位十六进制>`（包文件 SHA-512 前 16 字节，`PACK_HASH_PREFIX_BYTES = 16`），格式不对报 `bad_pack_hash`；带 `#petalfall-key=` 的 http 或 https 链接（含带端口的局域网地址）先于主机与端口判定识别为签名订阅，报 `signed_subscription`（订阅弹窗据此转到签名订阅的确认页）；其余片段忽略。`resolve_pack_link` 解析工程与版本事实（Modrinth 走 `project` / `project_version`，CurseForge 走 `mod_by_slug(CLASS_MODPACKS, slug)` / `mod_file`），短名解析出的标 `resolved_from_slug`（界面提示「请与服主核对」）。`pack_version_link` 为整合包卡生成版本链接，账本有包 SHA-512 时附带 `#petalfall-pack=` 片段。`install_modpack` 新增可选参数 `expectedPackHash`，下载整包后、写任何实例文件前核对 SHA-512 前缀，不符报 `pack_hash_mismatch` 并删缓存；Modrinth 在预览阶段即先算出 `pack_hash_matches`，不符时直接停下并禁用安装。
- 订阅入口与窗口拖放：实例库页头新增「订阅整合包」按钮，打开 `SubscribeDialog`；已有同工程实例时提供「让现有实例跟随」与「另建一个」二选一，新装一律先开发现页详情并挂载 `SubscribeFacts` 展示工程 id、创建时刻、下载量、团队/组织与完整网址（整合包安装面板的「启动前自动更新」从工程链接进来时预先勾上，版本链接与普通浏览不勾；勾着装完通知引导开启「自动」，不勾保持「提示」）。路由 `library` 新增 `subscribe?: string`，`discover` 新增 `subscribe` 上下文。窗口拖放 `DropContent` 新增 `PackLink { url }`（非文件、非外置登录链接，去空白后为允许四个主机的 `https://` 链接，或服务器整合包的订阅链接），拖入提示「松开以订阅整合包」，松开后路由至 `{ page: "library", subscribe: url }`。订阅链接缺了 `#petalfall-key=` 或密钥不完整时照样接住：路径以 `.json` 结尾的 http 或 https 网址（不含用户信息）都算，别的网页不算，鼠标显示不可放置；缺密钥的打开订阅弹窗，弹窗一打开就给出与粘贴后提交时相同的提示（向服主索取完整链接）。

**发出后不能改的格式与磁盘布局补充**（接「发出后不能改的格式」与「磁盘布局」，均不加数据格式号）：

- 发出后不能改的格式新增两项：吊销列表格式 `petalfall-revocations`、三个分发地址（`REVOCATION_ENDPOINTS`）、签名规则（不带 `--app-version`、可信注释 `file` 键唯一且等于 `revocations.json`）与验签公钥（复用发布公钥 `aeeab33bdc36d624`）；版本链接片段 `#petalfall-pack=<32 位十六进制>`。
- 数据目录新增 `<数据目录>/revocations/`：`list.json`（原样字节）、`list.json.sig`（原样签名）、`fetched.json`（`{"fetched_at_ms": <Unix 毫秒>}`），原子写。
- 游戏目录的实例 `.petalfall/` 新增 `detached/<Unix 毫秒>/`：转成普通实例时移出的 `modpack.json`、`subscription.json` 与账本文件。

**IPC 命令、错误码与禁词守卫**（命令在 `app/src-tauri/src/lib.rs` 分为 `// -- pack_gate --`、`// -- pack_follow --`、`// -- revocation --` 三块，前端封装在 `app/src/ipc/pack-gate.ts`，假后端在 `app/src/ipc/mock/handlers/pack-gate.ts`）：

| 命令 | 分块 | 职责与占用 |
| --- | --- | --- |
| `pack_gate_check(id, mode)` | `pack_gate` | 补取过期吊销列表，结合缓存、记忆期与门禁规则返回 `PackGateVerdict` |
| `pack_gate_prefetch(ids?)` | `pack_gate` | 后台预查「自动」实例（`ids` 为空时查当前游戏目录全部「自动」实例）并顺带补取吊销列表 |
| `pack_gate_forget_unreachable()` | `pack_gate` | 清空平台连不上记忆期（网络由离线转在线时调用） |
| `pack_gate_acknowledge_takedown(id)` | `pack_gate` | 记下 7 天下架确认期并返回到期 Unix 毫秒 |
| `revocation_status()` | `revocation` | 返回当前本机已验签安全列表的 `serial`、`issued_at`、`fetched_at_ms` |
| `resolve_pack_link(url)` | `pack_follow` | 解析并向平台核对整合包工程/版本链接，返回 `PackLinkPreview` |
| `pack_version_link(id)` | `pack_follow` | 生成带可选 `#petalfall-pack=` 片段的版本链接 |
| `auto_follow_preview(id)` | `pack_follow` | 返回开启「自动」确认页所需的工程事实、先问项与摘要 `digest` |
| `enable_auto_follow(id, digest, delay24h)` | `pack_follow` | 核对 `digest` 与 `stop_auto` 开关后开启「自动」级别并记归属快照 |
| `set_auto_follow_delay(id, delay24h)` | `pack_follow` | 切换「新版本发布满 24 小时再自动应用」开关 |
| `detach_modpack(id)` | `pack_follow` | 占实例 `modifying` 锁，停用受管 Mod 并将整合包记录移入 `.petalfall/detached/` |

| 新增错误码 | 触发时机 | `detail` |
| --- | --- | --- |
| `pack_link_invalid` | 整合包链接不合法、非整合包路径或进阶档链接 | `{ url, reason }`（`not_url` / `not_https` / `unknown_host` / `not_modpack` / `unrecognized` / `bad_pack_hash` / `signed_subscription`） |
| `pack_hash_mismatch` | 导入时下载的整包 SHA-512 前缀与链接片段不符 | `{ expected, actual }` |
| `pack_updates_suspended` | 远程开关暂停自动更新、更新应用或对应来源平台 | `{ scope, platform }`（`scope` 为 `auto` / `apply` / `source`） |
| `pack_preview_stale` | 开启「自动」时确认的预览与当前远端状态不同 | `{ id }` |
| `pack_revoked` | 更新或回滚目标命中维护者吊销列表 | `{ id, scope }`（`project` / `version` / `file`） |

文案守卫（`app/src/copy/copy-lint.test.ts`）同时限定 `AUTO_FOLLOW_COPY`、`PACK_LINK_COPY` 与 `PACK_GATE_COPY.confirm*` 中不得出现「已过审」「已验证」「安全」（下架安全提示与吊销拦截卡涉及账户安全，不在此列）。

### 整合包订阅进阶档：自托管签名清单

在平台整合包对齐引擎与启动前门禁之上，增加由服主自托管并签名的整合包来源（`petalfall-sync`）及内置发布工具。引擎复用既有 `pack_sync/` 对齐流程、`modpack` / `modpack_export` 任务类别与实例 `Installing` / `Modifying` 占用，不新增 `Syncing` 占用、不改动九阶段启动表、不修改外壳自更新验签（`app/src-tauri/src/commands/update_head.rs`），也不增加数据格式号。

**公开格式定稿（接「发出后不能改的格式」，发出后不可撤回）**：以下格式面向服主托管空间、订阅链接与密钥备份文件，已发出的客户端按发出时的规则解析，后续只能做旧版本忽略的加法或靠能力名引入新语义（实现见 `crates/petalfall-base/src/minisign.rs`、`crates/petalfall-modpack/src/sync_manifest.rs`、`crates/petalfall-core/src/pack_signed/{link,publisher_store}.rs` 与 `crates/petalfall-core/src/revocation.rs`）。

- 清单 `manifest.json`：UTF-8 JSON 对象，整份上限 `MAX_MANIFEST_BYTES`（8 MiB）；不认识的键一律忽略，新能力只通过 `requires` 声明。违反以下任意一条时整份拒收：
  - 顶层必填：`format` 恒为 `"petalfall-sync"`；`requires` 为非空字符串数组且必须含 `"sync@1"`（当前版本认识 `sync@1` 与 `tacz@1`，见 `SYNC_CAPABILITIES`；出现不认识的能力名时整份不应用，报 `NeedsNewerLauncher { capabilities }`）；`pack.id` 须匹配 `^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$`，`pack.name` 为 1 到 64 字符且不含控制字符；`release.epoch` 与 `release.serial` 为 `1..=9007199254740991`（2^53 - 1）整数，比较版本先后先比纪元再比序号；`game.minecraft` 为单个安全路径段；`files` 为数组（允许为空）。
  - 顶层可选：`pack.summary`（不超过 500 字符）、`pack.homepage`（http/https、无用户信息，只展示不访问）；`release.version`（不超过 64 字符）、`release.published_at` 与 `release.valid_until`（RFC 3339；过期时不应用本清单变化，按本地版本启动并提示）、`release.notes`（不超过 4000 字符）；`game.loader`（`fabric` / `quilt` / `forge` / `neoforge` 加安全路径段版本）；`recommended.memory_mb`（1 到 262144）与 `recommended.java_major`（8 到 64），**不接收任何 JVM 参数文本**；`hosts`（不超过 32 个小写主机名或 IP 字面量，不带协议、端口与路径）；`files_base`（http/https、无用户信息/查询串/片段，路径以 `/` 结尾）；`groups`（不超过 32 项，`id` 匹配 `^[a-z0-9-]{1,32}$` 且不重复，`name` 1 到 32 字符，`summary` 不超过 200 字符，`default` 默认 `false`）；`servers`（不超过 16 项，`name` 1 到 64 字符，`address` 须通过 `parse_server_address`）；`backup_keys`（不超过 4 个公钥）；`next_key`（单个公钥）；`retired`（布尔，默认 `false`）；`moved_to`（http/https、无用户信息与片段）；`offline`（`"launch"` 默认或 `"ask"`，读自最近一份验过的清单，用于控制离线取不到清单时直接按本地启动或先问玩家，不允许禁止启动）。
  - `files[]` 每项：`path` 须通过 `SafeRelativePath`、核心受保护路径判定（`pack_landing::protected_landing`）且按大小写折叠（`fold_case`）不可重复；第一段属于 `SYNC_ROOT_DIRS`（`mods`、`config`、`defaultconfigs`、`kubejs`、`scripts`、`resourcepacks`、`shaderpacks`、`tacz`）时至少两段，其中 `tacz/` 下的路径还要求 `requires` 声明 `tacz@1`，没声明的拒收（`DIR_CAPABILITIES`；`tacz` 是后加进白名单的，更早的版本不认识它，声明了能力它们才报 `NeedsNewerLauncher`，而不是把清单判成不合规）；整条路径恰为 `SYNC_ROOT_FILES`（`options.txt`、`optionsof.txt`、`optionsshaders.txt`、`servers.dat`）之一时只能一段且 `policy` 必须显式写为 `soft` 或 `seed`；其余路径一律拒收。`sha256` 必填（64 位小写十六进制），`sha1` 可选（40 位小写十六进制），`size` 必填（`0..=4294967296`），`downloads` 最多 4 个（http/https、无用户信息，主机须落在「清单自身主机 ∪ `hosts` ∪ 平台主机」内，为空时必须有 `files_base`），`policy` 默认 `managed`，`group` 须引用 `groups` 中存在的 `id`。`curseforge` 可选，为对象 `{ project, file, restricted }`：`project` 与 `file` 是 CurseForge 的工程号与文件号（至少为 1 的整数），`restricted` 缺省为 `false`、为 `false` 时不写出，为 `true` 表示作者不允许第三方分发、下载地址是按文件编号拼出的；带 `curseforge` 的文件必须有非空的 `downloads`。这个键是后加的，没有它的旧版本按「不认识的键」忽略，不为它声明新的能力。
- 签名与可信注释：签名地址为清单地址路径末尾加 `.minisig` 并保留原查询串；正文为 minisign 原生四行文本，上限 `MAX_SIGNATURE_TEXT`（4096 字节），签清单原始字节；**只接受预哈希签名（算法标记 `ED`），旧式 `Ed` 签名一律拒收**（`SignatureError::LegacyAlgorithm`）。不可信注释固定为 `untrusted comment: petalfall-sync signature`（私钥文件为 `untrusted comment: petalfall-sync secret key`）。可信注释写成 tab 分隔的 `键:值`：`format:petalfall-sync\tpack:<pack.id>\tepoch:<纪元>\tserial:<序号>`；解析端经 `trusted_fields` 按键读取，任一键重复或任一段不含冒号即报错，上述四键必须齐备且与验签后的清单逐字相等，忽略其余未知键。
- 文件内容寻址：服主自托管文件地址为 `files_base` + `sha256` 前两位 + `/` + 完整 `sha256`。新旧版本文件共存，发布顺序固定为先上传 `files/`、最后上传 `manifest.json` 与 `manifest.json.minisig`。
- 订阅链接与公钥写法：公钥采用 minisign `.pub` 第二行的 42 字节标准 base64（56 字符：2 字节 `Ed` + 8 字节密钥号 + 32 字节 Ed25519 公钥）。订阅链接形如 `<清单地址>#petalfall-key=<公钥>`，片段按 `&` 切分，要求 `petalfall-key` 恰好出现一次（先百分号解码再解析），忽略未知片段键；清单地址须为 http 或 https、无用户信息、路径不以 `/` 结尾；缺少公钥一律拒收，不做首次信任。确认页展示的指纹为 32 字节公钥 SHA-256 前 8 字节小写十六进制每 4 位空格分隔；身份相等与哈希（`SignerKey`）只比较 32 字节公钥，密钥号仅用于错误提示。
- 服主备份文件（`.petalfall-keys`）：UTF-8 JSON，包含 `format: "petalfall-sync-keys"`、`version: 1`、`pack_id`、`created_at`（RFC 3339）、`signer` 与 `backup`（两把私钥共用同一口令以 minisign 原生格式加密，使用 `minisign` 0.10.0 的 scrypt KDF，不走 DPAPI，KDF 放进 `spawn_blocking`）。不认识的 `version` 拒绝导入并提示更新落樱。
- 平台主机与来源分类：`SIGNED_PLATFORM_HOSTS` 包含 `cdn.modrinth.com`、`edge.forgecdn.net`、`mediafilez.forgecdn.net`、`github.com`、`raw.githubusercontent.com`、`gitlab.com`；逐跳校验另在 `SIGNED_REDIRECT_HOSTS` 中放行 GitHub 发布附件跳转主机（`release-assets.githubusercontent.com` 是现在跳到的主机，`objects.githubusercontent.com` 是以前用的，一并留着）。确认页计数时，两类文件算 `platform`：位于 `cdn.modrinth.com`、带 `sha1` 且向 Modrinth 按 SHA-1 反查到可见版本并核对同 SHA-1 文件地址主机一致的；带 `curseforge` 标记与 `sha1`、下载地址全部在 `edge.forgecdn.net` 或 `mediafilez.forgecdn.net`，且按文件号向 CurseForge 取到的文件对象工程号、状态、SHA-1、大小都相符，清单的每个地址等于平台给的地址，或等于按文件编号拼出的规范地址（`CurseForgeClient::canonical_download_url`，主机换成这两台 CDN 主机中的另一台也认）的。其余（含 GitHub、GitLab 分发主机与没有标记的 CurseForge 地址）一律计为 `owner`（服主自供）并逐个列名 jar。两个平台各自核对、互不连累：某一侧连不上、报错、没有 key 或 CurseForge 一侧超过 5 秒时，那一侧的候选计为 `owner` 并置 `platform_checked = false`。
- 受限的 CurseForge 文件：`curseforge.restricted` 为 `true` 的文件，订阅端下载它依赖设置 `download_restricted_curseforge_files`。判定只看清单标记与所选内容（不属于任何可选组的文件，加上选中可选组里的文件），不依赖联网核对。设置关着而所选内容里有这类文件时：首次订阅在建实例目录之前报 `SignedSyncError::RestrictedFilesDisabled { count }`（`signed_restricted_files_disabled`，确认页据预览里的计数先询问是否开启）；所有同步路径在 `build_signed_desired` 报同一个错误；启动前检查在计算更新计划之前返回阻断项 `SignedBlock::RestrictedFilesDisabled { count }`，门禁卡给「开启并更新」（写设置后重跑检查）、「按上次的内容启动」与「取消」。这类文件的下载走受守卫路由，不带 CurseForge 密钥。
- 只给了 http 地址的文件：HTTPS 清单下 http 地址不会被请求，所选内容里有文件去掉 http 地址后一个可用地址都不剩时（`classify::first_http_only_file`，所选内容的口径同上），确认主机也下载不了，所以不弹主机确认、直接拦下：首次订阅的预览（只看不属于任何可选组的文件）与建实例目录之前的检查（看所选内容）报 `SignedSyncError::HttpOnlyDownloads { path }`（`signed_http_only_downloads`）；所有同步路径在 `build_signed_desired` 报同一个错误；启动前检查在计算更新计划之前、先于受限文件返回阻断项 `SignedBlock::HttpOnlyDownloads { path }`，门禁卡只给「按上次的内容启动」与「取消」。同时给了 https 地址的文件照常可用，只是不请求其中的 http 地址。
- 吊销列表新增 `signer_key` 类：条目 `{ "kind": "signer_key", "public_key": "<42 字节 base64 公钥>", "action": ... }`，按 32 字节公钥匹配。命中当前签名者时不同步、不启动且界面不提供「仍然启动」，只给「取消订阅，并停用整合包的 Mod」；命中 `next_key` 或 `backup_keys` 时拒绝换到该钥。已发出的旧版本按既定兼容规则跳过不认识的 `kind`。
- 改前需核对的测试：`petalfall-base` 的 `minisign` 与 `net_guard` 单测、`petalfall-modpack` 的 `sync_manifest` 单测、`petalfall-core` 的 `pack_signed::` 与 `data_format_snapshot` 单测、`petalfall-download` 的 `tests/guarded.rs`。

**验签、身份固定、换钥与隐私边界**（`crates/petalfall-base/src/minisign.rs`、`crates/petalfall-core/src/pack_signed/{identity,source,subscribe,publisher_keys,publish}.rs`、`crates/petalfall-core/src/pack_gate.rs`）：

- 身份裁决与换钥：候选公钥按「当前 `signer` → `next_key` → `backup_keys`」顺序逐一做完整验签（文件签名加全局签名），首个通过者为签名者。当前钥签出的清单纪元须等于绑定纪元、序号严格大于见过的最高版本（落盘于 `pack-sync-signed/seen.json` 与 `seen.json.minisig`，读时用当前 `signer` 重验，验不过记 warn 视作无）；背书钥签出的清单纪元须严格大于绑定纪元，有背书的换钥无感生效并在更新记录与通知中写明新指纹，换钥后旧钥即使带更大序号也一律拒收；无背书新钥报 `UnknownSigner` 并彻底拦下，任何卡片上都没有「信任新的签名」按钮。两把钥均丢失时，只能由玩家在整合包卡粘贴新链接走「用新链接重新订阅」（确认页并排显示旧与新签名者，保留实例与归属账本）。
- 引擎、门禁与实例接入：签名档适配接入 `pack_sync/`（`ChecksumAlgo::Sha256`、`VersionKey::Signed { epoch, serial }`）与 `pack_gate`（检查结果附 `signed: SignedCheckDto | null`）。确认项封闭集合为：新增主机（含 `moved_to` 目标主机）、游戏版本或加载器变化、单次删除超账本一半、单次下载超阈值、`ask` 模式下的新序号，以及 `ask` 模式下改选的可选组。门禁卡上列出新增主机（迁址目标也算在内）、玩家点了更新时，前端在 `update_modpack` 的 `confirmed` 里带上 `signed_new_hosts`（`state/pack-gate.ts` 的 `packGateConfirmedKeys`）：检查时登记的主机确认在任务开工时就用掉，靠它重试时不再报计划已变化。签名档实例不写 `modpack.json`，以 `.petalfall/pack-sync-signed.json` 存在驱动 `InstanceSummary.signed_pack: bool`；订阅新建实例强制写入 `IsolationOverride::Enabled`，勾选的固定服务器写入 `pinned_servers` 并指向该实例；推荐内存与推荐 Java 下限分别接入 `memory.rs` 与 `launch.rs`；账本受管 Mod 标「由整合包管理」并在 `updates.rs` 中一律跳过更新检查。
- 改选可选组：`set_signed_groups` 只写下选择。服主没发新版时，下一次启动前检查（或整合包卡上的「立即更新」）拿已应用的那一版清单加所选组与账本比（`pending_group_changes`：对齐之后账本里恰是不分组的文件加选中各组的文件），有差异就照这一版重新对齐，补下新选中的组、移除取消选择的组；`ask` 模式给 `SignedConfirmReason::GroupsChanged { added, removed }`（组名），不再说有新版本；自动模式直接应用，只在另有确认理由时一并列出。卡上这时的状态是 `groups_pending`，排在「有新版本」之后。停服、过期、暂停与连不上服务器时照旧不应用，选择留到之后的启动。
- 手动「检查更新」与启动前检查走同一条 `pack_gate_check`。结论说不出有没有新版本的三种情形，整合包卡在原位各写一句说明：本机暂停中（后端不取清单直接放行，卡片按 `SignedStatusDto.paused` 认）、取到清单但没能核对（`not_verified`）、远程开关暂停更新（`updates_paused`）。改了更新模式或可选组、恢复更新，以及实例开始更新或启动之后，上一次检查的结果收起。
- 整合包卡的「立即更新」（`store` 的 `updateSignedPackNow`）：卡片状态为有新版本、改了可选组或迁址时出现，不能更新的原因与「回到上一版」相同。它重新做一次完整的 `pack_gate_check`，判定、确认卡与更新任务都与启动前相同，只是更新完不启动游戏；确认卡上除了取消没有别的可选时（签名验不过、签名者未获背书、需要更新应用、离线时先问）不挂卡，与放行一样把结论交回卡上显示，在确认卡上取消时也交回。「检查更新」查出要确认的，提示块里的「查看并更新」照这次的结论挂同一张确认卡，不再联网；缺「自动下载受限的 CurseForge 文件」时，拦截提示块里的「开启并更新」先写设置，再走一次立即更新。
- 服主的更新说明：有比已应用版本新的发布时（`source::is_newer_release`），`release.notes` 经 `sanitize_multiline` 过滤（含登录地址、设备码或系统命令的整段隐藏，冒充字样遮字，换行保留）后放进 `SignedStatusDto.update_notes`、门禁结论的 `SignedCheck.update_notes` 与应用用的 `SignedDesired.update_notes`；照已应用的版本重新对齐时为空。更新落地时写进那一条更新记录（`sync-history.json` 逐条的 `update_notes`，缺省为空）。前端按第三方文字的 `notes` 字段再过滤一遍（只在行内合并空白，换行保留），整合包卡、确认卡正文的最后、更新记录的详情与首次订阅确认页共用 `launch/UpdateNotes`：先收起到四行，放不下时才给「展开全文」，链接不做成可点。
- 隐私铁律：仅在点启动、手动「检查更新」与「立即更新」时请求清单与签名；**`pack_gate_prefetch` 绝对跳过签名档实例**，不预取、不后台轮询、不发 `ETag` 与 `If-None-Match`，复用 `Petalfall/<版本号>` User-Agent。明文 `http://` 清单在签名有效时允许使用，这样的清单里 http 的文件地址照常请求，确认页如实标明「传输不加密」；HTTPS 清单绝不降级：其中的 http 下载地址与 http 的 `files_base` 一律不请求，也不进主机确认与确认页的主机列表（`classify::usable_download_urls`，主机确认、`confirmed_hosts`、下载列表与 `HostPolicy` 都按它算）。
- 发布工具与密钥安全：首次发布前须经 `create_publisher_key` 生成主钥与备用钥并导出 `.petalfall-keys`，必须读回备份文件并用口令解开两把私钥核对公钥一致后才将主私钥落本机（`backup_exported_at` 置位），失败不留残件；备用钥私钥从不落本机。生成成功后随即把当时的发布选项写进实例的 `publish.json`（实例不存在时不生成密钥），发布预览与 `get_publisher_for_instance` 都经它认发布者，生成后没发布就关掉弹窗，再打开仍认得出这把密钥、带回当时的配置。从备份文件恢复（`import_publisher_backup`）成功后同样把当时的发布选项写进 `publish.json`，标识取备份里的 `pack_id`，实例不存在时不恢复。发布复用 `export.rs` 的扫描与 Modrinth 反查逻辑（同时反查 `resourcepacks/`、`shaderpacks/` 与 `tacz/` 中的 zip）。`tacz` 默认策略为 `managed`，只纳入直接位于 `tacz/` 下、以 `.zip` 结尾的枪包（`is_published_tacz_file`，与 `policy.rs` 的 `is_gun_pack_path` 同一条规则）：子文件夹与其余文件不纳入，因为 TaCZ 自己往这里写默认枪包文件夹、`.export-state.json` 与 `tacz-pre.toml`，文件夹里分不清哪些是它生成、会被它重写的。`mods` 除启用的 jar 外还纳入 `mods/mcef-libraries/` 下 MCEF 的 Chromium 运行库（`collect_mcef_libraries`）：MCEF 在游戏启动后才从自己的地址下载它们，先落校验和再下压缩包，一次没下完就不再重试；下载途中留下的 `.tar.gz` 与 `.temp` 不纳入，`mcef-cache` 等 `mods` 下其余子目录也不纳入。清单的 `requires` 由 `required_capabilities` 按实际写进清单的文件算，没有 `tacz/` 文件的清单只声明 `sync@1`。Modrinth 没认出的启用 jar 与这几类 zip 再向 CurseForge 认（`pack_signed/publish_curseforge.rs`）：按指纹查到、SHA-1 与大小相符且状态可用的，平台给地址（文件对象或 download-url 端点）就写平台地址，都不给时按文件编号拼出地址并探测，探到就写规范地址并标 `restricted`；认出的文件写 `curseforge` 标记、不输出到 `files/`。没有 key、平台报错或探测失败时这些文件照旧由服主托管，发布不因此失败。发布选项 `self_host_all`（「所有文件都由自己托管」，默认关）打开时整步不认平台，所有文件都写成服主托管、不带 `downloads`：签名档的下载不做镜像改写，玩家连不上平台地址时只能等平台失败后才落到 `files_base`。清单地址是 HTTPS 时 `files_base` 也须是 HTTPS，否则拒绝发布：订阅端只按清单的协议决定允不允许 http。清单有效期默认不设，开启时有效天数只收 1 到 3650，弹窗原位说明、后端同样拒绝（`valid_days`）。目标目录必须不存在或为空，仅向 `files/` 输出 `published_files` 中尚未托管的新文件并自增序号，写出清单后回读自校验再签名。清单旁边另写订阅链接与上传说明两份文本（`pack_signed/publish_notes.rs`），文件名与正文都按发布那一刻的界面语言写，有简体、英文、繁体三种；发布弹窗的说明里写着这两个文件名，要一起改。口令只经 IPC 或 `petalfall-cli pack authorize` 的终端输入传入，不进日志、不进错误 `detail`、不落盘。
- 命令行发版与免密授权（`crates/petalfall-cli/src/pack.rs`、`pack_signed/publisher_grant.rs`）：`petalfall-cli pack preview | authorize | revoke | publish` 让脚本与 AI 助手发布新版，与发布弹窗走同一套扫描、签名与回读校验。结果写 stdout（`--json` 时是一个 JSON 对象），进度写 stderr。首次建钥仍在界面里做，命令行沿用 `publish.json` 里的发布选项，版本号与更新说明每次重新给，不沿用上一版的；上传不归命令行管。`authorize` 由服主本人输一次口令，把解开后的主私钥用 DPAPI(CurrentUser) 加密存进数据目录 `publish-grants/<pack_id>.bin`，之后 `publish` 凭它签名（`publish_pack_with_grant`），不再要口令。口令只从终端读，标准输入不是终端时直接报错，不收参数、环境变量与管道，免得经过 AI 助手。存主私钥而不存口令，是因为备份文件里的备用钥用的是同一个口令：授权被滥用最多签出新的发布，服主仍能用备用钥换钥收回。换钥与从备份文件恢复时删掉旧授权；授权的不是现在这把主钥，或换了电脑、换了 Windows 用户解不开时，按没有授权处理。命令行随安装包分发：三条发布流水线的「构建命令行」一步编出 `petalfall-cli.exe`，打包前写进 `bundle.resources`，装在安装目录根下，按自己所在的位置就能找到数据目录；仓库里的 `tauri.conf.json` 不列它，本机打的包里没有。它带进来的第三方依赖一并列进第三方许可清单（`app/scripts/build-target.mjs` 的 `rootPackages`）。

**下载引擎：SHA-256、逐跳主机与内网 IP 守卫（接「下载源与下载引擎」）**（`crates/petalfall-base/src/{net_guard,fs,http}.rs`、`crates/petalfall-download/src/{task,error,engine}.rs`）：

- 主机与局域网判定（`net_guard.rs`）：`HostPolicy` 约束协议（默认仅 `https`，`allow_http` 为真时允许 `http`）、禁止 URL 用户凭据、校验归一化主机名在白名单内，并在 `allow_lan` 为假时拒绝局域网 IP 字面量。`is_lan_ip` 覆盖回环、`10/8`、`172.16/12`、`192.168/16`、`169.254/16`、`100.64/10`、`0.0.0.0/8`、组播、广播、`::1`、`::`、`fc00::/7`、`fe80::/10` 及映射到前述 IPv4 的 IPv6；**故意排除 `198.18.0.0/15`**，避免假 IP 模式代理把域名解析到该段时误杀全部订阅。
- `DownloadTask` 与流式校验：`petalfall-base::fs` 新增 `Sha256Hasher` 与 `verify_sha256`；`DownloadTask` 新增 `sha256`、`host_policy`、`size_limit`（与 `credential` 互斥，同时设置报 `PolicyConflict`），下载错误新增不可重试终态 `HostRefused`、`TooLarge`、`PolicyConflict`。`Landing` 边写边算 SHA-256（同时提供 SHA-1 与 SHA-256 时两者皆验）；`size_limit` 用于大小未知的清单与签名文件，流式写入超限即中止并删临时文件、报 `TooLarge`。不设上述字段的既有下载任务行为保持不变。
- `Route::Guarded` 与代理局限：设了 `host_policy` 的任务走 `Route::Guarded`，使用不自动跟随跳转的受保护客户端（`build_guarded_client_with`）逐跳跟随 3xx（上限沿用 `MAX_REDIRECTS`），每跳先过 `HostPolicy::admits`；客户端安装自定义 DNS 解析器，解析结果含 `is_lan_ip` 且不放行局域网时整次拒绝（防 SSRF 与 DNS 重绑定；订阅地址本身为局域网地址时设 `allow_lan = true` 放行）；系统 DNS 给的地址全是未指定地址或本机地址时改问公共 DNS，查来的地址照样核对（见「公共 DNS 兜底」）。**代理下的局限**：代理生效时 DNS 解析在代理端完成，本地解析器不可见，仅能对主机名做一次尽力而为的本地解析检查。

**磁盘布局与数据格式号补充（接「磁盘布局」与「数据格式号」，不增加 `DATA_FORMAT`）**：

- 数据目录新增 `sync-publisher/<pack_id>/`：`state.json`（`PublisherState`）与 `signer.key`（口令加密主私钥，minisign 原生格式，不用 DPAPI）；备用钥私钥不落本机，仅写入服主导出的 `.petalfall-keys`。
- 数据目录新增 `publish-grants/<pack_id>.bin`：命令行免密发版的授权，内容是解开后的主私钥，整份用 DPAPI(CurrentUser) 加密。
- 游戏目录的实例 `versions/<实例名>/.petalfall/` 新增三项：
  - `pack-sync-signed.json`：签名档订阅绑定（`SignedBinding`，`BINDING_SCHEMA = 1`，独立于平台 `subscription.json`）。其中 `checked_at_ms` 是最近一次检查时整合包服务器有回应的时刻，只供整合包卡显示，没有时按还没检查过；连不上、暂停中与远程暂停时都不更新它。
  - `pack-sync-signed/`：`seen.json`、`seen.json.minisig`（见过的最高清单与签名原件）与 `incoming/`（拉取暂存目录，读入内存后删除）。
  - `publish.json`：实例最近一次保存的发布选项（`InstancePublish`），为实例生成发布密钥成功、从备份文件恢复发布密钥成功或发布成功时写入。
- 数据格式号保持 `DATA_FORMAT = 1` 不变：上述文件旧版本均不读取，订阅建实例的未完成标记复用 `IncompleteKind::Modpack`，不写 `modpack.json` 也不向 `PackFormat` 加枚举，不改动平台 `subscription.json` 受控枚举。`crates/petalfall-core/src/data_format_snapshot.rs` 与 `crates/petalfall-core/testdata/data-format/current/` 新增 3 份快照样本：`pack-sync-signed.json`、`sync-publisher-state.json`、`instance-publish.json`。

**IPC 命令、长任务与错误码（接「IPC 约定」）**：15 条命令分置于 `app/src-tauri/src/commands/{pack_signed,pack_publish_keys,pack_publish}.rs`，统一注册于 `app/src-tauri/src/lib.rs` 的 `// -- pack_signed --` 块；前端封装在 `app/src/ipc/pack-signed.ts`，模拟后端分置于 `app/src/ipc/mock/handlers/{pack-signed,pack-signed-card,pack-publish}.ts`。窗口拖放复用 `DropContent::PackLink`（支持 `http://` 与 `https://` 带 `#petalfall-key=` 链接）并在前端订阅入口分流到签名档确认页。

| 命令 | 入参（前端 camelCase） | 出参 | 所在模块 | 实例锁占用 |
| --- | --- | --- | --- | --- |
| `preview_signed_subscription` | `link` | `SignedPreviewDto` | `commands/pack_signed.rs` | 无 |
| `subscribe_signed`（长任务，`modpack`） | `taskId, gameDir, link, digest, name, groups, pinServers, mode` | `{ instance_id, missing_assets? }` | `commands/pack_signed.rs` | 新实例名 `Installing` |
| `preview_signed_resubscribe` | `id, link` | `SignedResubscribePreviewDto` | `commands/pack_signed.rs` | 无 |
| `resubscribe_signed` | `id, link, digest` | `SignedStatusDto` | `commands/pack_signed.rs` | `Modifying` |
| `get_signed_status` | `id` | `SignedStatusDto \| null` | `commands/pack_signed.rs` | 无 |
| `set_signed_mode`（切到 `auto` 同时解除暂停；切到 `ask` 暂停保留） | `id, mode` | `SignedStatusDto` | `commands/pack_signed.rs` | `Modifying` |
| `resume_signed_updates`（整合包卡的「恢复更新」：解除回到上一版留下的暂停，模式不变） | `id` | `SignedStatusDto` | `commands/pack_signed.rs` | `Modifying` |
| `set_signed_groups` | `id, groups` | `SignedStatusDto` | `commands/pack_signed.rs` | `Modifying` |
| `unsubscribe_signed` | `id, disablePackMods` | `null` | `commands/pack_signed.rs` | `Modifying` |
| `get_publisher_for_instance` | `id` | `PublisherDto \| null` | `commands/pack_publish_keys.rs` | 无 |
| `create_publisher_key` | `id, options, passphrase, backupDestination` | `PublisherDto` | `commands/pack_publish_keys.rs` | `Modifying` |
| `import_publisher_backup` | `id, options, path, passphrase, link` | `PublisherDto` | `commands/pack_publish_keys.rs` | `Modifying` |
| `rotate_publisher_key` | `packId, backupPath, passphrase, newBackupDestination` | `PublisherDto` | `commands/pack_publish_keys.rs` | 无 |
| `preview_pack_publish` | `id` | `PublishPreviewDto` | `commands/pack_publish.rs` | 无 |
| `publish_pack`（长任务，`modpack_export`） | `taskId, gameDir, id, options, passphrase, destination` | `PublishOutcomeDto` | `commands/pack_publish.rs` | `Modifying` |

- 长任务登记（`app/src/state/tasks.ts`、`app/src/pages/instance/model.ts`）：`subscribe_signed` 复用 `modpack` 类别，登记在 `INSTANCE_TASK_COMMANDS`、`PHASED_TASK_COMMANDS`、`CREATES_INSTANCE` 与 `CREATE_COMMANDS`；`publish_pack` 复用 `modpack_export` 类别，登记在 `PHASED_TASK_COMMANDS` 并在 `exportDestination` 中读取 `destination`。两条长任务均带 `taskId` 与 `gameDir`。
- 错误码（`app/src-tauri/src/commands/error.rs`、`app/src/ipc/pack-signed.ts`、`app/src/copy/tasks.ts`）：新增 21 个机器码，隔离关闭复用既有 `modpack_sync_isolation_off`（不另起 `signed_isolation_off`），备份文件路径为空复用 `invalid_argument`，系统时间超出可表示范围复用 `system_clock`。其中标 `*` 的 10 个加入 `REPEATS_ON_RETRY_CODES`（原样重试必然同样失败，任务重试置灰）：

| 机器码 | 触发时机 |
| --- | --- |
| `signed_link_invalid` * | 订阅链接格式不合法、缺少公钥、带用户信息或路径以 `/` 结尾 |
| `signed_manifest_unreachable` | 清单或签名连不上、超时或返回 4xx / 5xx |
| `signed_manifest_invalid` | 清单超过上限、JSON 损坏、违反上述清单字段/路径规则或可信注释与清单不一致；发布时服主填的、选的内容写不进清单也报它，发布弹窗拦不住的几种由 `detail.reason` 写明（`PublishRefusal`）：`text_length`、`control_char`（`field` 为 `pack_name`、`group_name`、`server_name`）、`valid_days`、`server_address`、`file_too_large`、`file_changed`，弹窗显示具体原因而不是给玩家看的「请联系服主」 |
| `signed_needs_newer_launcher` * | 清单 `requires` 含当前版本不认识的能力名 |
| `signed_signature_invalid` | 签名超长、格式不对、使用旧式 `Ed` 算法或密码学验签失败 |
| `signed_unknown_signer` | 签名者既非当前公钥也非已背书的 `next_key` / `backup_keys` |
| `signed_signer_revoked` * | 签名公钥命中维护者吊销列表 `signer_key` |
| `signed_preview_stale` * | 订阅或重新订阅执行时重取清单的摘要与预览确认的 `digest` 不符 |
| `signed_host_refused` * | 请求或跳转目标违反 `HostPolicy`（协议、凭据、表外主机或局域网地址） |
| `signed_not_subscribed` * | 目标实例不存在有效的签名档订阅绑定 |
| `signed_restricted_files_disabled` | 所选内容里有受限的 CurseForge 文件，而设置 `download_restricted_curseforge_files` 关着（`detail` 带 `count`）；开启设置后原样重试即可，所以不进 `REPEATS_ON_RETRY_CODES` |
| `signed_http_only_downloads` | 清单使用 HTTPS，所选内容里却有文件只给了 http 下载地址（`detail` 带 `path`）；服主改好清单后原样重试即可，所以不进 `REPEATS_ON_RETRY_CODES` |
| `publisher_passphrase_wrong` * | 解开主私钥或备份私钥的口令不正确 |
| `publisher_backup_required` * | 尚未生成发布密钥或未成功导出并回读验通备份文件 |
| `publisher_backup_invalid` * | `.petalfall-keys` 备份文件格式不对或版本不被当前落樱识别 |
| `publisher_key_mismatch` * | 导入备份时链接对应清单的签名者与备份主私钥不匹配，或换钥备份中的备用钥不在当前登记表内 |
| `publisher_exists` | 生成发布密钥时本机已有同一整合包标识的发布密钥（`detail` 带 `pack_id`） |
| `publisher_epoch_exhausted` | 换钥时纪元已到公开格式上限（2^53 - 1） |
| `publisher_key_failed` | 发布密钥运算本身出错：生成时的随机数与 scrypt、签名，或解开私钥时口令与格式之外的失败 |
| `publisher_signer_corrupt` | 发布时本机保存的主私钥 `signer.key` 无法解析 |
| `publish_destination_not_empty` | 发布输出目标目录已存在且非空 |
| `modpack_sync_isolation_off`（复用） | 签名档订阅或同步时实例未开启版本隔离 |
| `invalid_argument`（复用） | 生成、导入或换钥时备份文件路径为空 |
| `system_clock`（复用） | 写备份文件创建时间时系统时间超出可表示范围 |

### 崩溃诊断与启动提醒

诊断不只看会话日志，还扫这一局留下的两份文件（`crashdiag.rs`）：工作目录下 pid 对得上、修改时间不早于会话开始的 `hs_err_pid<pid>.log`，以及 `crash-reports/` 下会话开始后最新的一份崩溃报告。Forge 崩溃报告的 Suspected Mods 段并入可疑 Mod，对到 mods 目录里的文件。文件损坏线索（`corrupted_jar`）的命中行里写着路径时同样：路径落在 mods 目录下、且文件名紧跟在路径分隔符之后对得上已装文件的（不分大小写，停用态的文件也认；子串匹配会把 `pfbad-1.0.0.jar` 认成 `bad-1.0.0.jar`，所以文件名要紧跟分隔符；盘上没有的不猜），该文件也并入可疑 Mod 并排在最前，已被点名并对上同一个文件时不重复；点名为空时也去 mods 目录认，损坏的 jar 读不出 mod id，日志本身点不了它的名。这样的 jar 没有元数据时 `mod_id` 用去掉 `.jar` 后缀的文件名。`last_crash` 的报告带 `exit_code_note`（退出码对照：`0xC0000005`、`0xC0000409` 与 1，表外的码为 null）与 `scanned_files`（参与扫描的文件），线索带来源。规则一条都没命中时按顺序兜底：先看 JVM 致命错误头（`#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at …`，`jvm_exception_clue`）。JVM 自己接住原生异常时写完 hs_err 就以退出码 1 结束，退出码看不出它死在原生代码里，异常码只留在错误头里，所以给出类别 `native_crash` 的线索，`detail` 是十六进制异常码并指到那一行；没有错误头再看退出码，是访问冲突或紧急中止时给出同一类别的线索；退出码 1 太笼统，只给说明不给线索。规则表的写法：每条规则取第一条命中、且没被更高优先级规则占用的行，并占下它命中的全部行，免得 Fabric 一次版本不符报错的好几行再被算成一条「缺少前置」；新增类别 `jvm_args_invalid`（Java 不接受自定义的 JVM 参数，虚拟机没能起来；一个开关没写 `-` 时 Java 把它当成主类，报的是找不到主类，主类名不带点的才算，真缺主类是文件问题）；新增类别 `loopback_unavailable`（Java 建不起本机回环连接，用到网络选择器的 Mod 起不来）：Windows 上 NIO 的 Selector 靠 TEMP 下的 AF_UNIX 套接字建回环管道，TEMP 缺失、不可写或路径过长时绑定失败，JDK 退回 TCP，不会走到这条报错；产生它的是绑定成功、连接失败（`Invalid argument: connect`），来自带文件系统写虚拟化的打包应用把写进 AppData 的套接字文件重定向了，它的子进程都一样。所以建议指向启动方式（从开始菜单直接打开，或把 TEMP 改到 AppData 之外），不让玩家去查 TEMP 存不存在。Fabric Loader 给玩家看的说明按系统语言翻译，规则认不出，所以也认它同一次失败写的不翻译的原因行（`HARD_DEP_INCOMPATIBLE_PRESELECTED sodium 0.8.13 {depends minecraft @ …}`）：依赖方是游戏或加载器的归版本不符，是 Java 的归 Java 版本不匹配，Mod 之间版本不对的归 `dependency_version_mismatch`，没装的归缺少前置；另认 Fabric 现行的措辞（`Incompatible mods found!`、`Some of your mods are incompatible`，说不清是哪一类不兼容时它们是唯一的线索）、中文系统上的详情行（`模组 'X' (id) 需要 …`）与入口崩溃时的 `provided by 'id'`，后者用来点名 Mod。Forge 与 NeoForge 的 Mod 构造抛异常时写的 `Failed to create mod instance. ModID: id` 同样只用来点名，不算一类线索。Fabric Loader 的 `HARD_DEP_NO_CANDIDATE` 在没装和版本不对时写法相同，要看同一次失败的 `Fix:` 行：`add` 是没装，`replace` 且被原因行点名的才是版本不对，这两行都不翻译。`Incompatible mod set`、`Missing or unsupported mandatory dependencies` 和加载不了的连带行，在已有版本线索时让位，不再算一条缺少前置。Quilt Loader 把加载器版本不够也写成 `requires version … of quilt_loader, which is missing`，归为版本不符，不当成缺少前置。Forge 的依赖报错里 `Mod ID: 'fml'` 与 `forge`、`neoforge`、`minecraft` 一样是平台自己，要求没满足归版本不符（加载器版本不够，到发现页搜不到，不是缺前置；没登记成 Mod 时实际版本写 `[MISSING]`，同样如此）；要求方（`Requested by`）是平台 id 时线索不点名它，点名了界面就会让玩家去找 Minecraft 这个 Mod 的新版本，往下取得到 Mod 就取，取不到 `detail` 为空。同一次报错里既要求别的加载器版本、又要求别的游戏版本时，版本不符的线索指到要求游戏版本的那一行：Mod 做给别的游戏版本时 Forge 先列加载器再列游戏，只换加载器解决不了。界面据此按命中行分清要求的是哪一种（`domain/rules.ts` 的 `requiresLoaderVersion`）：只要求加载器版本时，崩溃页给「更新加载器」，打开升级弹窗（见「复制实例与升级游戏版本」），不再让人停用或更新提出要求的 Mod；NeoForge 上 `forge` 写着 `[MISSING]` 是 Mod 做给另一种加载器的，不算；Forge 的主版本、NeoForge 的前两段对应游戏版本，要求的与实际的这几段不同时 Mod 是做给别的游戏版本的，当前游戏版本下没有能换的加载器，也不算。缺少前置的 `which is missing` 只认 `requires`：Fabric Loader 解析成功之后打的 `recommends` 警告（`Warnings were found!`）游戏照常启动，没装的推荐项不算缺少前置，提取 `detail` 时跳过它，也不会被当成日志指向的 Mod，别的原因崩溃时同样不会因此多出一条缺少前置。Fabric 的 `Mod 'X' (id)` 与中文系统上的 `模组 'X' (id)` 里显示名可能带撇号（`Xaero's Minimap`），点名用懒惰匹配，一行里的依赖方和前置都取得到，不因前置的显示名带撇号让线索消失。崩溃判定（`detect_crash`）里，退出码 1 且输出里有 `Someone is closing me!` 的算玩家关窗，不算崩溃：1.5.2 这一代的窗口关闭回调打这一行再 `System.exit(1)`；日志里另有明确的崩溃标记（崩溃画面关闭时也打这一行）或退出码不是 1 时不开脱。`CrashReport.max_memory_mb` 是这一局实际生效的最大堆，不再是内存设置：自定义 JVM 参数排在启动器的内存参数之后，同一参数 JVM 取最后一次，所以取自定义参数里最后一个写法合法的 `-Xmx`，没写才用内存设置（`effective_max_heap_mb`），启动日志里的「最大内存」同口径，诊断解释内存耗尽时说的是这一局真正用上的数。`last-crash.json` 的格式版本是 2，旧的 1 版照常读。

启动前的几项判断只提醒、不阻断（`petalfall_launch::precheck`），写进启动日志，也记进这一局的崩溃报告（`warnings`）：`game_path`（游戏目录含 `!`，或含非 ASCII 且实例是 1.17 之前的 Forge）、`instance_name`（实例名含同样的字符，且名字落在路径上：隔离实例的工作目录 `versions/<实例名>`，以及继承链根的 client jar 与 natives；不隔离的实例工作目录就是游戏目录，路径上只剩继承链根的名字）、`onedrive_folder`、`icloud_folder`（工作目录在同步文件夹里）、`long_player_name`（角色名超过 16 个字符而游戏是 1.20.3 或更新）、`player_name_chars`（角色名含码值 32 及以下或 127 及以上的字符，即空格与非 ASCII 字符，而游戏是 1.20.2、1.20.3 或它们的预发布与 RC；周快照与 1.20.4 起不算）、`jvm_memory_unit`、`jvm_min_over_max`、`jvm_max_too_low`（自定义 JVM 参数里 `-Xmx` / `-Xms` 的写法不对、最小堆大于最大堆、最大堆低于 512 MB）。`player_name_chars` 是数据格式号为 1 之后新增的取值，落盘时另存在 `added_warnings`，见「数据格式号」的启动提醒另存约定。另有 `auto_memory_short`：内存交给自动分配、估算出的需求被上限封顶或超过空闲内存时记一条（两种情况合成一条，具体数字只进日志），由 `petalfall_core::launch` 在算好内存之后加入，同样是号为 1 之后新增的取值，另存在 `added_warnings`。`jvm_memory_unit` 等三项只看堆参数：`-Xmx` / `-Xms` 后紧跟字母的（OpenJ9 的线程栈大小 `-Xmso`）是另一个选项，不参与检查，既不当成写错单位的堆参数，也不把它的值算进最小堆；后面不是字母的（如 `-Xmx=4g`）仍按写错了的堆参数报。

Mod 依赖的三项提醒由 `petalfall_core::launch` 在校验游戏文件阶段加入：`mod_missing_dependency`（已启用的 Mod 缺必需前置，或能提供它的文件都已停用）、`mod_dependency_version`（前置的版本不满足要求方的约束）、`mod_duplicate`（同一个 mod id 有两个及以上已启用的文件）。只对装了 Mod 加载器的实例检查（`LoaderClass::of(&chain.target.loaders) == LoaderClass::Modded`），不用 `has_mod_loader()`：它对只装 OptiFine 的实例也为真，而原版与只装 OptiFine 的实例游戏不读 mods 目录，扫了只会误报。按这一局的工作目录扫 mods 目录（`memory::scan_loaded_mods`，走元数据缓存，没装加载器时不扫、得到空表），判定交给 `petalfall_modplatform::depcheck::check_dependencies`，与 Mod 页的依赖检查（`mod_dependency_report`，见「实例互斥」）同一份。只提醒、不阻断：判定是近似的，误报时挡下一局本来进得去的游戏，代价比漏报大。每个问题逐条写进启动日志（警告级），同一种提醒在 `warnings` 里只记一条，崩溃页一种问题只占一张卡。三项都是号为 1 之后新增的取值，另存在 `added_warnings`。生成启动参数时的自动内存用的是这一次的扫描结果，不再扫第二次；启动期间 Mod 仍可改动（`modifying` 与 `launching` 兼容），再扫也只是换个时刻的快照。

`assets_incomplete`（有资源文件没下完，不超过总数的一成，见「安装、补全与启动的约定」）由 `petalfall_core::launch` 在第 4 阶段「下载缺失文件」加入，启动日志写明缺几个，波及整局的写明后果。它也是号为 1 之后新增的取值，另存在 `added_warnings`。崩溃页上它的按钮直接开始补全这个实例。

路径提醒的两项分开报，因为玩家要改的地方不同：游戏目录里的字符要换游戏目录才消得掉，实例名里的字符改个名就够了；两处都有就各报一条，只改一处另一处下一局还会冒出来。`instance_name` 只看真正落在路径上的名字，没落在路径上的改了也不起作用。非 ASCII 字符只对 1.17 之前的 Forge 提醒（版本号解析不出、含周快照时不提醒），`!` 与加载器无关，Java 的 jar URL 解析会把路径段末尾的它当成分隔符。系统代码页表示不了的字符不走这两条提醒，起名时就不收，启动前以 `path_unsupported` 拦下（见「安装、补全与启动的约定」）。

内存合计提醒：有别的局在跑时，第 6 阶段「生成启动参数」在自动内存那段之后，不论这一局是自动还是手动内存，把它生效的最大堆与在跑各局的最大堆（`LaunchRequest::others` 的 `heap_mb`）相加，超过本机物理内存总量的四分之三时写一条启动器 warn 日志，写明局数、合计与物理内存（`petalfall_core::memory` 的 `combined_heap_warning`）；没有别的局或没超过时一条都不写。它只进启动日志与会话日志，前端照加载期间收到的启动器 warn 把这一阶段的提醒数加一（`state/session.ts` 的 `stageWarnings`）。它不是 `LaunchWarning` 的取值，不进崩溃报告与接回记录的 `warnings`，不动任何落盘格式。物理内存总量用自动内存已经读到的那一份；手动内存时另读一次本机内存，读不出与自动内存一样让这次启动失败。

### 崩溃排查（Mod 二分）

实例的「崩溃诊断」页右栏的排查卡：在实例的副本上分批停用 Mod、反复试跑，找出引起这次启动崩溃的最小一组 Mod。不需要模型，也不把崩溃信息发给任何服务，全程不碰原实例，结论交给玩家确认后才落回原实例。门面是 `petalfall-core` 的 `bisect` 模块（`Petalfall::crash_bisect`；`sandbox.rs` 副本、`judge.rs` 判定、`plan.rs` 计划、`run.rs` 编排），命令层是 `commands/crash_bisect.rs`。只排查启动阶段的崩溃：副本里没有存档，试跑撑到判定时限就算通过，进存档、进服务器或玩了一阵才崩的问题复现不出来；每种组合只跑一次，偶发崩溃可能误判，复跑确认轮只挡得住一部分。配置文件、资源包、JVM 参数与 Java 版本不参与二分，`mods/` 子目录里的 jar、旧 Forge 的 `.zip` Mod 与 jar 内嵌的子 Mod 不作为候选。不限制试跑游戏的联网（不提权做不到；副本里没有落樱的令牌，联网与玩家自己玩时相同）。结论不跨重启保留；排查不进前端的下载队列与任务日志，不加任务类别。

副本（`Sandbox`）：

- 位置：`<游戏目录>/.petalfall/bisect`（`Sandbox::root_in`），工作目录 `work/`，第 n 轮的会话日志目录 `trials/<n>/`。同一时间整台机器只有一次排查，开始时先删掉整个 `bisect/` 再建。
- 复制源是原实例此刻的工作目录（`resolve_working_dir`：隔离实例是 `versions/<id>/`，不隔离的就是游戏目录本身）。不复制的（顶层名不分大小写比较）：`.petalfall`（不隔离时它还是 `bisect` 自己的上级）、`saves`、`logs`、`crash-reports`、`screenshots`、`backups`、`versions`、`libraries`、`assets`、`<id>.jar`、`<id>.json`、`<id>-natives`、名字形如 `hs_err_pid*.log` 的文件；`mods/` 下以 `.disabled` 结尾的文件；符号链接与目录联接（`scan_tree` 单列，不跟随也不复制）。其余照抄，包括 `config`、`defaultconfigs`、`kubejs`、`resourcepacks`、`shaderpacks`、`options.txt` 与整合包自带的任意目录：启动崩溃常与它们有关，按白名单复制会漏。
- 复制前按过滤后的总字节加 512 MiB 余量与 `available_space(游戏目录)` 比，不够报 `bisect_no_space`。逐个文件 `std::fs::copy`，每个文件之后看一次取消、报一次进度；不算哈希、不读回比对，副本用完即删，用不着移动实例那套校验。排查只占 `modifying`，复制期间玩家照样能启停、删除、更新 Mod：盘点之后从原实例里消失的文件（复制报找不到、回头看源也不在）跳过，不让整次排查失败，副本照原实例此刻的样子。
- 候选：复制完扫 `work/mods`（`scan_mods_dir`，不带缓存），启用的 jar 全是候选（停用的没复制进来）。每轮的启停只改候选，只在 `work/mods` 里改名（`a.jar` 与 `a.jar.disabled` 互换，幂等，`apply_enabled`），原实例一个字节都不动。
- 清理：无论怎样结束（含出错与取消）都删 `work/`；`trials/` 留给玩家查看，下次排查开始或落樱下次打开时删掉（`discard_bisect_leftovers`，开机由 `crash_bisect::sweep_in_background` 在后台调，失败只记 warn）。退出时没等完、或落樱被强行结束时留下的副本也由它删。清扫与排查都整棵树地删、建，`CrashBisectSlot` 管着 `bisect/` 的使用权：清扫在 setup 里同步占住、删完放开，清扫没删完时开始的排查登记任务后先等它（等的时候照样能取消），免得两边撞上对方刚删掉的项、或清扫删掉新副本里刚复制进去的文件。副本没建成（复制失败或中途取消）时调用方拿不到 `Sandbox`，编排改删整个 `bisect/`（`Sandbox::remove_all`）：开始时已清掉上一次留下的，里面只有这一次的半成品。得出结论之后删 `work/` 失败只记 warn，报告照常交回，不为删不掉的副本丢掉结论。`bisect/` 是临时目录，旧版本打开这个游戏目录时不读它，不加数据格式号。

试跑（`launch.rs` 的 `TrialLaunch` 与 `launch_trial`，`session.rs` 的 `TrialRun`）沿用玩家启动的整条编排：版本链、实例设置、内存、Java、补文件、补语言、显卡偏好都照旧，只换三样：工作目录是副本的 `work/`；会话日志目录是 `trials/<n>/`；身份固定为离线角色 `bisect::TRIAL_PLAYER_NAME`（品牌常量 `APP_NAME_EN`），调用方给不了账户，命令行里只有离线的占位令牌，这个离线身份也不进离线账户列表。不带直达存档或服务器。工作目录里没有实例名，路径提醒的 `instance_name` 只看继承链根的名字；启动日志写明这一局跑在排查副本里。收尾另走一条（`TrialRun::finish`）：写会话日志的结局；判为崩溃时按与玩家那一局同一套来源（会话日志、副本里的 `crash-reports/`、`hs_err_pid*.log`）诊断，报告只交回编排。不记游玩时长，不写 `last-crash.json`，不进原实例 `.petalfall/logs` 的轮换（五轮试跑就会把玩家那一局的日志挤掉），不写接回记录。试跑的游戏输出交给判定，并写进那一轮的会话日志。内存照实例设置走：设成自动时按工作目录里启用的 Mod 估算，试跑的工作目录是副本，二分中启用 Mod 少的轮次分到的内存比玩家那一局少；基准轮启用的与原实例相同，内存也相同。

判定（`TrialJudge`，纯函数，时刻都按这一局的会话时钟）：

- 就绪标记 `READY_MARKERS` 目前只有 `sound engine started`（不分大小写的子串）。它只用来提前判通过，从不用来判复现：某个版本没有这一行时只是多等，不会判错。
- 基准轮没有标尺：崩了即复现；活过 `baseline_cap`（10 分钟）判通过，排查以「没复现」结束。基准复现后记下标尺 `Calibration`：`crash_after_ms`（进程起来到退出）、`crashed_before_ready`（崩之前没见到就绪标记）与线索类别。
- 之后各轮活着时，满足任一即由启动器结束进程、判通过：已活过 `max(2 × crash_after_ms, crash_after_ms + min_margin)`（`min_margin` 60 秒）；或标尺的 `crashed_before_ready` 为真，且这一轮见到就绪标记后又活了 `ready_grace`（15 秒）。基准在就绪之前就崩，说明崩溃点在加载序列里早于这个标记，这一轮已经走过它；基准在就绪之后才崩（例如 1.12.2 的 Forge 在模组初始化阶段崩，声音引擎更早就起来了）时不用这一条，只按时间。没有新输出时按 `tick`（1 秒）复查时限。
- 之后各轮崩了：线索类别里多出基准没有的依赖类（`missing_dependency`、`dependency_version_mismatch`、`missing_language_provider`），或基准有线索、这一轮与基准一个都不重合，判 `other_failure`（多半是停用造成的连带，计划按没复现处理）；其余判复现。基准没有线索时，这一轮只要没多出依赖类线索（含同样没有线索）就算复现。
- 被启动器结束的判通过；结束请求与进程自己崩溃撞在一起时，以退出报告的 `terminated_by_launcher` 为准。正常退出（不是崩溃、也不是启动器结束，多半是玩家关了窗口）时排查停在这里，结论 `window_closed`。

算法（`ModGraph` 与 `BisectPlanner`）：

- 依赖图：节点是候选文件名，边取 jar 元数据里的必需依赖（`ModMetadata.depends`），按 `mod_id` 对到候选；对不上的（`minecraft`、`java`、加载器这类平台 id，jar 内嵌的库）忽略。唯一的例外：Fabric API 的子模块 id 以 `fabric-` 开头、打在 `fabric-api` 本体里，这类 id 没有直接对上的候选时，对到 `mod_id` 为 `fabric-api`（旧名 `fabric`）的候选；依赖 id 本身是 `fabric-api` 或 `fabric` 而对不上时同样归到本体，新旧两个名字互认。直接对上 `mod_id` 的优先，例如 `fabric-language-kotlin` 在场时不会被归到 Fabric API。`closure(子集)` 是子集加上它们传递依赖到的候选，`dependents(of)` 是传递依赖于 `of` 的候选，都按文件名排序。
- 候选顺序：按无向依赖图的连通分量分组，分量按大小降序、再按最小文件名。分量内被依赖的排在依赖它的前面，能同时排的按文件名，依赖成环时取剩下的里文件名最小的先放。二分切的是连续段，一个 Mod 和它的库多半落在同一边，补全依赖时不会把另一半拖进来。库排在前面是为了元凶是库时收敛到库本身：每轮启用的是子集的依赖闭包，库若排在依赖方后面，ddmin 会收敛到某个依赖方，停用它之后库仍被别的 Mod 拉起来，复跑过不了；库在前时收敛到库，`disable` 带上它的全部依赖方。
- 四段：基准（启用全部候选），复现进下一段，否则结论 `not_reproduced`；全部停用，仍复现结论 `not_mod_related`，否则以全部候选为嫌疑范围、按两段进二分；二分是 ddmin（每种组合只判一次）：嫌疑范围按候选顺序切成 n 段，先依次试各段，复现即缩到那一段、回到两段重切；n 大于 2 时再依次试各段的补集，复现即缩到那个补集、n 减一（不少于 2）重切；都没复现时 n 小于嫌疑个数就加倍（不超过嫌疑个数）重切，否则嫌疑范围已是最小；嫌疑范围只剩一个或已是最小时进复跑确认：`disable` 为嫌疑范围加上 `dependents(嫌疑范围)`，启用 `closure(全部候选 - disable)` 跑一轮，结论 `found { culprits, disable, verified }`，`verified` 为这一轮是否通过。
- 每一轮实际启用的是 `closure(子集)`。判定按启用集合缓存，命中缓存的组合不出试跑、不占轮次号、不计轮数。二分用满 `MAX_SEARCH_TRIALS`（24）轮还没收敛时结论 `narrowed { suspects }`，不跑复跑确认。单个候选时只跑两轮（复跑确认命中全部停用那一轮的缓存）；单个元凶时总轮数不超过 `3 + 2⌈log2 n⌉`，300 个 Mod 约 16 轮，界面按这个式子预估。两个 Mod 同时在才崩的组合轮数多得多（8 个互不依赖的候选已要 22 轮二分），候选再多时多半以 `narrowed` 收场。

占用、互斥与取消：

- `start_crash_bisect` 的占用顺序：排查独占（`CrashBisectSlot`，已有一次在进行报 `bisect_busy`）；游戏占用：以这次的 `task_id` 在会话表登记一局加载中的（`running.sessions().reserve_loading(task_id, version_id, 游戏目录)`，被拒与 `launch_game` 同一映射：报 `busy`，`task_id` 与已登记的一局重复报 `invalid_argument`）；实例锁：`acquire_with_chain`，原实例 `modifying`、继承链上的基底 `inherited`，与 `reserve_launch` 同一写法；最后登记任务（`task_conflict`）。占用阶段被拒的不登记任务、不推事件。core 不碰会话表与实例锁。
- 整次排查只占会话表里这一条加载中的，从不转成运行中，排查结束才拿掉。所以排查期间点启动收到现有的 `busy`（另一局正在加载，或到了上限），游戏在加载或运行时开始排查同样报 `busy`（上限为 1 时运行中的局也占满名额）；状态岛、`running_game`、接回记录与退出时的 `mark_on_exit` 都看不到试跑。共用存档的检查（`ensure_shared_world_free`）把这一条当成一局在加载：不隔离的实例排查期间，共用同一份存档的别的实例备份、恢复存档或带存档导出会报 `instance_busy`（活动为启动），副本里其实没有存档，这一拦是多余的。
- 实例锁用 `modifying`：试跑要读原实例的版本 JSON、客户端 jar 与 natives，排查期间不能改名、删除、移动、补全或重装；原实例的 Mod 改动与存档备份照常（副本独立，不受影响）。代价是别处被挡时的说明写的是「改动」。
- 取消：`cancel_task(taskId)` 触发令牌。排查不走 `TaskHandle::run`（宽限期满就丢下主体，会把游戏与副本留在那里），命令一直等门面：试跑中就结束游戏、等收尾（输出最多再读 2 秒）、删 `work/`（推清理阶段），然后报 `cancelled`。所以它不受 1000 ms 的 `CANCEL_DEADLINE` 约束，前端停止按钮在这段时间显示「正在停止」。
- 出错：先尽力删 `work/`（删不掉只记日志），再原样交出原错误；某一轮起不来时交出那次启动失败，命令层经 `launch_error` 转成启动失败码。收尾中遇到的问题（`TrialFinished.problems`）只记日志，不影响判定。
- 退出：`exit.rs` 在 `mark_on_exit` 之后调 `crash_bisect::stop_on_exit`：有排查就取消它，最多等 `EXIT_STOP_DEADLINE`（3 秒），让试跑中的游戏被结束；没等完的副本留给下次打开时清掉。排查还在占用阶段、取消令牌还没挂上时先记下停止请求，挂上令牌时立即取消，免得退出途中又起一局试跑。
- 窗口被正常关闭的那一轮与被取消的那一轮都不进报告的 `trials`，也不推 `TrialFinished`：判定没有表示关闭的取值，界面的各轮记录里不会出现这两种轮次。

命令与事件：

| 命令 | 出参 |
| --- | --- |
| `start_crash_bisect(taskId, versionId)` | 排查结束时返回报告 `{ game_dir, version_id, candidates, conclusion, trials, logs_dir }`：`game_dir` 是开始时的游戏目录（与配置的 `game_dir` 同一写法，不同游戏目录里可以有同名实例），`candidates` 是候选个数，`logs_dir` 是 `trials/` 的路径；`trials` 的元素 `{ index, kind, enabled_count, verdict, duration_ms, categories, session_log }`，`index` 从 1 起，`categories` 用崩溃诊断的类别名，没崩为空数组，`session_log` 没建成为 null |
| `crash_bisect_status()` | 进行中的排查此刻的快照，没有为 null；渲染进程重载后前端靠它找回。排查独占一登记就有快照：推出第一条进度之前（含占用阶段）是复制阶段的空快照（`copy`、`current` 为 null，`trials` 为空） |

事件 `petalfall://crash-bisect` 以 `state` 区分四种负载：

- `running`：`{ snapshot }`。快照 `{ task_id, game_dir, version_id, phase, copy, current, trials }`（`game_dir` 同报告），每条都带整份，前端直接替换。复制进度逐文件上报，中途的复制快照按 100 ms 节流推送（`COPY_EMIT_INTERVAL`，与移动实例、存档备份的进度间隔相同），复制完的那一条与其余各种进度每条都推；登记里的快照每条都折进去，`crash_bisect_status` 读到的始终是最新一份。按门面的进度事件折出：复制时 `phase` 为 `copying`，`copy` 为 `{ copied_bytes, total_bytes }`；一轮开始时 `phase` 为 `trial`，`copy` 为 null，`current` 为 `{ index, kind, enabled_count, suspects, running: false }`（`suspects` 是此刻的嫌疑范围大小）；游戏进程起来后 `current.running` 为 true；一轮判定后追加进 `trials`，`current` 回到 null；删除副本时 `phase` 为 `cleaning`。
- `finished`：`{ task_id, report }`，`report` 同 `start_crash_bisect` 的出参。
- `failed`：`{ task_id, game_dir, version_id, error: { code, message, detail? } }`。登记任务之后的失败都推它，包括实例不存在与不能排查。
- `cancelled`：`{ task_id, version_id }`。

结局事件推出时任务已注销、占用已放开，`crash_bisect_status` 已是 null。枚举都是 snake_case 字符串：`kind` 取 `baseline`、`no_mods`、`search`、`verify`；`verdict` 取 `reproduced`、`passed`、`other_failure`；`phase` 取 `copying`、`trial`、`cleaning`。结论带 `kind` 标签：`{ "kind": "found", "culprits": [...], "disable": [...], "verified": true }`、`{ "kind": "narrowed", "suspects": [...] }`，`not_reproduced`、`not_mod_related`、`window_closed` 只有 `kind`；`culprits`、`disable` 按文件名排序，`suspects` 按候选顺序。两条命令与这个事件只在同一份构建的前后端之间对拍，不在「发出后不能改的格式」之列。

| 码 | 什么时候报 | `detail` |
| --- | --- | --- |
| `bisect_busy` | 已有一次排查在进行，同一时间只进行一次 | `{ task_id, version_id }`，是进行中的那一次的 |
| `bisect_unsupported` | 原版实例（没装加载器），或工作目录的 mods 里没有启用的 jar | `{ id, reason }`，`reason` 取 `no_loader`、`no_enabled_mods` |
| `bisect_no_space` | 游戏目录所在磁盘放不下副本 | `{ path, needed, available }`，单位字节，`needed` 已含 512 MiB 余量 |

另外：实例不存在报 `version_not_installed`，某一轮起不来报那次启动失败的码，取消报 `cancelled`，占用阶段的 `busy`、`instance_busy`、`task_conflict` 见上文。

前端：状态在 `state/crash-bisect.ts`（第一次被用到时订阅事件并问一次 `crash_bisect_status`；任务 id 形如 `bisect-<时间 36 进制>-<序号>`；进行中的排查与结局都按游戏目录与实例 id 认，目录按 `sameGameDir` 的口径比，排查中途或之后切换游戏目录，那边的同名实例既不算在排查、也看不到这里的结论，排查进行中那边的开始按钮写明是其他游戏目录在排查；实例被删除、改名或移出目录时 store 丢掉它的结局，之后再建同名实例不会挂上），卡片是 `pages/instance/BisectCard.tsx`（文案在同目录 `copy.ts` 的 `BISECT_COPY`），放在崩溃页右栏 `SuspectsCard` 之下，只在实例装了加载器、且不是手动触发的崩溃时出现。有游戏在加载或运行（任一实例，与启动同一条「同时只放一局」的规矩）、别的实例在排查、实例被占时按钮置灰，由前端按自己的状态判断，后端照样会拒，拒绝原文记成失败结局。排查期间本实例的启动入口不置灰，点了由后端以现有的 `busy` 拒绝。上次崩溃距会话开始超过 5 分钟（`report.at - report.session_started_at`）时，卡上先说明只能复现启动阶段的崩溃。结论是 `found` 且 `verified` 时卡上给「停用这些 Mod」，确认后经 `actions.toggleMods(实例 id, disable, false)`（即 `set_mods_enabled`）落回原实例，照崩溃页现有的做法给撤销（已停用的状态与撤销只在这次停留在本页时有效，离开再回来按钮恢复原样）。`toggleMods` 交回逐个文件的结果，卡上按它只记真正停用了的文件：逐个失败的（例如玩家已在别处停用过）由 `toggleMods` 发 warning 通知，不算进「已停用 N 个」，撤销也只启用回这次停用了的，一个都没停用成时不进完成态；没通过复跑的只列名单与说明，不给一键停用；`narrowed` 列出嫌疑范围并带去 Mod 页；任一轮的线索里有 `out_of_memory` 时另加一句：停用任意较大的 Mod 都可能让内存不足类崩溃暂时不出现，请先按线索调整内存。模拟后端在 `ipc/mock/handlers/crash-bisect.ts`：测试可换剧本（`setMockBisectScript`）、让每一轮停在运行中逐轮放行（`setMockBisectHold`、`releaseMockBisectTrial`）；它不模拟会话表，游戏运行时开始排查、排查期间启动游戏都不报 `busy`。

### 会话日志的读取与定位

每局的会话日志在 `<实例>/.petalfall/logs/`：本局写 `latest.log`，开新的一局时上一份改名为 `<开始时刻的 Unix 毫秒>.log`，连同 `latest.log` 只留 5 份（`logfile.rs` 的 `KEEP_SESSIONS`）。日志页读这几份用下面四个命令，都只读、不占实例锁；实例不存在报 `version_not_installed`。

| 命令 | 说明 |
| --- | --- |
| `last_launch_log(versionId)` | 最近一次启动（`latest.log`）的末尾，最多 5000 行；从没启动过为 null |
| `list_launch_logs(versionId)` | 保留着的各局 `{ started_at, ended, latest }`，新的在前，`latest` 标出 `last_launch_log` 读的那一局（`latest.log`）。`ended` 与 `last_launch_log` 出参里的同形，只读每份的头部与末尾 4 KiB 里最后一个完整的行；会话还在进行、或落樱在会话中途退出时为 null。`latest.log` 不存在（建会话日志失败）时不列它，头部读不懂时也跳过它并记一条 warn，这两种情况下第一项是一份归档 |
| `launch_log(versionId, startedAt)` | 开始于 `startedAt` 的那一局，出参同 `last_launch_log`；已被轮换淘汰时为 null |
| `reveal_launch_log(versionId, startedAt)` | 在资源管理器里定位并选中那一份，`startedAt` 为 null 时是 `latest.log`。路径只按实例 id 与开始时刻在会话日志目录里算，前端不传路径；已不再保留报 `invalid_argument`（`field` 为 `started_at`，`reason` 为 `launch_log_missing`），系统打不开报 `open_failed` |

前端按 `log:<id>`（最近一次）、`log:<id>:sessions`（列表）与 `log:<id>:<started_at>`（以前的某一局）缓存，同一前缀整批失效：一局的第一条阶段事件到达时（后端已建好这一局的日志，上一局已归档）、启动被拒（失败与取消也写下了结局）与游戏退出时。日志页的对局选择默认是在跑的这一局或最近一次启动，开了新的一局就回到默认；选中的那一局被轮换淘汰时同样回到默认。有在跑的一局时默认项写这一局的开始时刻与「进行中」，以前各局按开始时刻认、不按 `latest` 标记：开局后列表重读回来之前，标着 `latest` 的还是上一局，它照样列在以前各局里；列表里开始时刻不早于这一局（前端在调 `launch_game` 之前记下开始时刻，后端建会话日志时取的不会更早，接回的局两者相同）的就是这一局，不再列。不在跑时只有 `latest` 为 true 的那一项映射成默认项，列表里没有它、也没有在跑的这一局时没有默认项，下拉框显示占位、只列以前各局。游戏运行中选了仍标着 `latest` 的上一局（开局时它没能归档，或启动在建这一局的日志之前就失败了），这一局结束后它成了默认项、不再列在以前各局里，选择同样回到默认。最近一次启动的日志不在时的空状态同样带着它：以前各局还在时写「未找到最近一次启动的日志」并提示到下拉框里选，一局都没有时才写「暂无启动记录」；所以这时加载占位要等列表第一次读回来才撤，不先写后者再换成前者。搜索只在前端做：在当前筛选下显示的行的正文里找，不分大小写，不筛行。

### 诊断包与分享前脱敏

`export_diagnostic_bundle(versionId, dest)` 把排查要用的日志与本机信息脱敏后打成一个 zip，只写到 `dest`（系统保存对话框选定的 `.zip`，已存在则覆盖，覆盖由对话框问过），不上传、不生成分享链接，数据目录与游戏目录里不留副本。`versionId` 为 null 时只收落樱自身的日志与环境。它不是长任务：不带 `task_id`、不报进度、不可取消，体积有上限，一次导出在秒级；只读，不占实例锁，与 `last_crash`、`last_launch_log` 一样。出参 `{ path, size_bytes, skipped }`，`skipped` 是没能收进包的项，每条「条目或节名：原因」，已脱敏，全部收齐时为空数组。命令行没有对应的子命令。

前端有两个入口，共用 `pages/shared/useExportDiagnosticBundle.ts`：实例的「崩溃诊断」页（摘要卡上「完整日志」旁，以及从没崩溃过的空状态里「查看日志」旁，启动失败、没有崩溃报告时也导得出），收这个实例加落樱自身；「设置 · 关于」的支持卡，只收落樱自身。流程是先弹保存对话框（默认文件名 `<APP_NAME_EN>-diagnostics-<实例 id>-<YYYYMMDD-HHmmss>.zip`，不选实例时没有实例段，取本地时间），取消就什么都不做；导出期间按钮显示忙碌，成功通知带「打开所在文件夹」，有未收入项时正文改说有几项未能收入、原因见包内的 `summary.txt`；失败报「无法导出诊断包」加后端原文。

命令层（`commands/diagnostics.rs`）先过导出存档用的同一道校验 `check_export_dest`（绝对路径、扩展名 `.zip`，不合格报 `invalid_argument`，`detail` 为 `{ field: "dest", reason: "not_absolute" | "not_zip" }`），再采只有外壳拿得到的环境（`HostFacts`）：应用版本号、`tauri::webview_version()` 给的 WebView2 版本、`gpu.rs` 经 DXGI 列出的显卡（每块一行「名称 · 显存 N MB」，Windows 按高性能、省电偏好挑中的另行标出）；后两项拿不到时放错误原文，不让整次导出失败。启动器日志目录 `<数据目录>/logs`（`logging.rs` 的 `LOGS_DIR`）也由命令层传给门面。写成的路径记进 `ExportedFiles`，通知上的「打开所在文件夹」才放行。

门面（`petalfall-core` 的 `diag_bundle`，`Petalfall::export_diagnostic_bundle`）先按此刻的账户构造脱敏器（见下文），选了实例时确认实例目录在；再由两个收集器把原文、`summary.txt` 的节与没能收入的项记进 `BundleBuilder`：`diag_bundle/launcher.rs` 收落樱自身与环境，`diag_bundle/instance.rs` 收选定的实例；最后在阻塞线程里一次做完：逐个文件、summary 各节与未收入的各项脱敏并合计处数，写 summary 头部与 `manifest.json`，在内存里压 zip（Deflated），再经 `petalfall_base::fs::atomic_write` 写到 `dest`（同目录临时文件、落盘后改名覆盖）。收集器只交原文、不各自脱敏，所以头部的计数覆盖整个包，以后加的收集器也不会漏掉脱敏。磁盘上的原文件（会话日志、启动器日志、游戏自己的 `logs/` 与 `crash-reports/`、`hs_err_pid*.log`）原样不动，脱敏只发生在写进包的那一刻；日志控制台与崩溃页上的复制仍只遮访问令牌，复制的是玩家自己屏幕上看到的文字。

包内条目名全是 ASCII，以 `/` 分隔，Windows 自带的压缩文件夹能直接打开。日志取末尾 4 MiB（`LOG_TAIL_BYTES`），丢掉被截断的半行，第一行写「[诊断包：此前的 N 字节已省略]」；崩溃文件取开头 4 MiB（`CRASH_FILE_HEAD_BYTES`），最后一行写「[诊断包：此后的 N 字节已省略]」；都按有损 UTF-8 解码。最坏约 40 MiB 原文，压缩后通常几 MiB。正在追加的文件（本次运行的启动器日志、游戏运行中的 `latest.log`）读到的是某一刻的快照，Rust 在 Windows 上默认共享读写打开，不因占用失败。

| 条目 | 来源 | 何时有 |
| --- | --- | --- |
| `summary.txt` | 给人看的摘要，见下 | 总有 |
| `manifest.json` | 机读清单，见下 | 总有 |
| `launcher/logs/<unix 秒>.log` | `<数据目录>/logs/` 里按文件名最新的 3 份（`RECENT_LOGS`，含本次运行正在写的这份） | 总有；目录不在时记进未收入 |
| `instance/session-logs/<文件名>` | `<实例>/.petalfall/logs/` 里最新的 3 份（`latest.log` 最新，其余按文件名里的毫秒数从新到旧），再并上最近一次崩溃报告的 `log_path` 那一份（已在其中的不重复） | 选了实例 |
| `instance/last-crash.json` | `last_crash(id)` 的报告，pretty JSON | 选了实例且崩溃过 |
| `instance/crash-files/<文件名>` | 上面报告的 `scanned_files` 里 `crash_report` 与 `hs_err` 两类文件 | 同上，且文件还在 |
| `instance/settings.json` | `instance_settings(id)`，pretty JSON | 选了实例 |
| `instance/mods.txt` | `list_mods(id)`，每行一个文件：启用或停用、文件名、mod id、版本、来源平台；没有 Mod 时一行「无 Mod」 | 选了实例 |

不收：`credentials.bin`、`config.json` 原文、`offline_accounts.json`、`running-game.json`、存档、`options.txt`、`servers.dat`、截图、Mod 文件本身，以及工作目录里游戏自己写的 `logs/latest.log` 与 `debug.log`（会话日志已含游戏的全部标准输出）。

`summary.txt` 开头是固定头部：标题（`APP_NAME` 加「诊断包」）、生成时刻（本地时间带时区）、实例（不选实例时写「未选择实例」）、「已隐藏」（各类的处数以「 · 」连接，全为 0 时写「无」）、一段脱敏说明（换成了哪些标记；路径里的其他文字、服务器域名、实例与存档名称未做处理，分享前请检查）。之后各节以「【节名】」起头，按写入顺序：「落樱」（版本、通道、数据目录与是否便携、游戏目录；版本号认不出通道时写「未知（<版本号>）」），「系统」（系统名称、系统版本、内核版本、架构、物理内存总量与可用量、系统语言、WebView2 版本、显卡逐行，拿不到的项写「无法获取：<原因>」），「设置」（只写白名单里的字段，取值照 `config.json` 的写法：字符串原样，其余为紧凑 JSON（如 `memory` 写成 `{"auto":true,"max_mb":4096,"min_mb":null}`，键按字母序），值为 null 或键不在时写「未设置」；代理只写模式，不写主机与端口；缓存目录只写是否设置，额外游戏目录只写个数），「账户」（各类型的个数，当前账户的类型与状态，不写名字、UUID 与服务器地址），「Java」（探测到的每一项），「实例概况」（每个实例一行）；选了实例时再有「本实例」（游戏版本、加载器与版本、版本类型、需要的 Java 主版本、隔离生效值、整合包来源、未完成标记、版本 JSON 损坏原因、最近崩溃时刻，以及启动前命令与退出后命令设没设、环境变量的名字；命令原文与变量的值不收）；最后是「未收入」与「包内文件」（逐行条目名）。新机器上第一次导出、还没有 Java 探测缓存时，收「Java」一节要逐个拉起 `java -version`，会慢一些。

`manifest.json` 给以后读包的工具（崩溃分析、维护者的脚本）用，已发出的程序不读它：

```json
{
  "format": 1,
  "redaction_rules": 1,
  "created_at": 1798000000123,
  "app_version": "1.0.0",
  "instance": "1.20.1-fabric",
  "files": ["summary.txt", "launcher/logs/1798000000.log", "instance/session-logs/latest.log"],
  "skipped": [],
  "redactions": { "access_token": 2, "player_name": 15, "os_user": 40 }
}
```

`format` 是清单的格式号（`MANIFEST_FORMAT`），改包的布局时加一；`redaction_rules` 是脱敏规则的版本（见下文）；`created_at` 是 Unix 毫秒；`instance` 不选实例时为 null；`files` 不含 `manifest.json` 自己；`skipped` 与 summary 的「未收入」相同；`redactions` 只列大于 0 的类别，键是 `RedactionKind` 的 serde 名。实例 id 是玩家起的名字，可能带着玩家名，头部与清单里写的是脱敏后的 id。

失败口径：`dest` 不合法（`invalid_argument`）、实例不存在（`version_not_installed`）、账户库读不出（拿不到玩家名就不导出）、写盘失败、内部序列化失败时整次失败，不写出半个包，`dest` 上原有的文件不动。单个文件读不出或已不在、目录不在、崩溃报告读不懂、实例列表或 Mod 列表被数据格式关卡挡下或读盘失败、Java 探测失败时照常导出，逐条记进「未收入」与出参的 `skipped`，同时记一条 warn 日志；显卡或 WebView2 版本拿不到时，「系统」一节写「无法获取：<原因>」，同时各记一条未收入（项名为「WebView2 版本」「显卡」）。

**分享前脱敏。** 规则只在 `petalfall-launch` 的 `redact.rs` 实现一份。原有的 `redact_access_tokens` 不变：游戏输出写进会话日志前、读会话日志尾部、崩溃诊断读 hs_err 与崩溃报告时都只用它遮访问令牌。`Redactor` 是文字离开本机之前用的全套规则：诊断包用它，以后崩溃分析等要把文字送出本机的功能也一样，先经门面 `Petalfall::redactor()`（`petalfall-core` 的 `redact.rs`）拿到它，再逐段 `redact`，不另写规则。`redactor()` 按此刻本机的账户与环境变量取已知值，账户库读不出时报错：

| 已知值 | 来源 |
| --- | --- |
| 玩家名 | 每个账户（微软、外置、离线）的 `name` |
| 玩家 UUID | 每个账户的 `uuid` |
| 登录名 | 外置账户登录时填的用户名或邮箱 |
| 密钥 | 微软的 refresh token 与 Minecraft 令牌，外置的 access token 与 client token，账户的 xuid |
| Windows 用户名 | `%USERNAME%`，以及 `%USERPROFILE%` 的最后一段（域账户等情况下两者可能不同，路径里出现的是后者） |
| 计算机名 | `%COMPUTERNAME%` |

规则按下表的顺序执行：

| 序 | 类别（`RedactionKind`） | 规则 | 换成 |
| --- | --- | --- | --- |
| 1 | `AccessToken` | 访问令牌的两种形状：`--accessToken` 后的值、会话 id `token:<令牌>:<uuid>` 里的令牌；与 `redact_access_tokens` 同一条 | `<已隐藏>` |
| 2 | `Secret` | 已知密钥按值 | `<已隐藏>` |
| 3 | `Chat` | `[CHAT] ` 之后到行尾 | `[CHAT] <聊天内容>` |
| 4 | `PlayerName`、`PlayerUuid`、`Secret` | `--username`、`--uuid`、`--xuid` 后的值（分隔与值的写法同访问令牌；值以 `-` 开头时不算，那是空值后紧跟的下一个参数名）；`Setting user: <名字>`；会话 id 里的 uuid | `<玩家名>`、`<玩家UUID>`、`<已隐藏>` |
| 5 | `LoginName` | 已知登录名按值 | `<登录名>` |
| 6 | `Email` | 邮箱的形状：域名部分要有点和至少两个字母的顶级域（`java.lang.Object@1b2c3d`、`mixin@Inject` 不算），左边界前一个字符不能是邮箱本地部分可用的字符 | `<邮箱>` |
| 7 | `OsUser` | Windows 用户名按值 | `<用户名>` |
| 8 | `OsUser` | 用户目录段，见下 | 前缀加 `<用户名>` |
| 9 | `ComputerName` | 计算机名按值 | `<计算机名>` |
| 10 | `PlayerUuid` | 已知 UUID 按值，32 位无连字符与 8-4-4-4-12 两种写法都认 | `<玩家UUID>` |
| 11 | `PlayerName` | 已知玩家名按值 | `<玩家名>` |
| 12 | `IpAddress` | IPv4 与 IPv6，见下 | `<IP>` |

按值认的规则：

- 名字类（玩家名、登录名、Windows 用户名、计算机名）少于 3 个字符的不按值认，只靠形状规则（`--username ab` 照换，正文里的 `ab` 不换）；空白值丢弃、去重，每类按长度从长到短排进一条交替正则（逐个转义），不分大小写。
- 通用名单不按值认：Windows 用户名 `administrator`、`admin`、`user`、`users`、`owner`、`guest`、`default`、`public`，玩家名 `player`、`steve`、`alex`。它们不指向个人，按值认会把日志里同样的单词全换掉；形状规则照常处理它们。
- 命中处前后各一个字符都不能是 ASCII 的字母、数字或 `_`（`Steve` 不命中 `Steven`、`Steve_2`）。regex crate 不支持环视，在替换回调里检查，边界不符的命中原样跳过。
- 密钥少于 8 个字符的丢弃，区分大小写；UUID 不分大小写。
- 计数只算真改动：换出来与原文相同（已经是标记）的不计，所以同一段过两遍，第二遍文本不变、计数为 0。
- 登录名、Windows 用户名或计算机名与某个玩家名相同（不分大小写）时，按值只按玩家名认（规则 11），不进规则 5、7、9 的名单：路径里的那一段仍由规则 8 先换、计入 Windows 用户名，正文里出现的多半是游戏里的玩家，计入玩家名。

用户目录段（规则 8）：前缀是盘符、一个或多个 `\` 或 `/`、`Users` 或 `Documents and Settings`、再一个或多个分隔符，不分大小写，所以 JSON 里转义成 `\\` 的路径与 Java 打印的 `file:/C:/Users/...` 都认得。前缀之后的那一段（到 `\`、`/`、引号、`<`、`>`、`:`、`|`、`*`、`?` 或换行为止）换成 `<用户名>`，前缀保留；段后面紧跟分隔符时整段都是目录名，可以带空格（Windows 用户名可以带空格），否则路径到此为止、后面可能是正文，只取到第一个空白为止。本机账户的用户名在这之前已由规则 7 按值整段换掉，换成的标记以 `<` 开头、不再算作这一段，所以 hs_err 环境变量段的 `USERPROFILE=C:\Users\Shinobu Test` 整段换成 `<用户名>`；只有别的账户带空格的用户名出现在以引号或行尾收尾的路径里时（如 `"C:\Users\Bob Smith"`），空白之后的那半截（`Smith`）不换。`Public`、`Default`、`Default User`、`All Users` 不换；8.3 短名（`ALICE~1`）同样是这一段，照换。

IP 地址（规则 12）：四段式的版本号（Java 的 `17.0.8.1`、Forge 崩溃报告 Mod 表里的 `15.2.0.27`、`jei-15.2.0.27.jar`）与 IPv4 长得一样，所以 IPv4 按上下文认。地址本体是四段 0 到 255 的十进制数，前一个字符不能是字母、数字、`_`、`.`、`-`，后面不能紧跟数字或「`.` 加数字」；满足下列任一才换：紧跟 `:` 加 1 到 5 位数字（端口）；紧跟 `, ` 加 1 到 5 位数字（原版的 `Connecting to <地址>, <端口>`）；紧前是 `/`、`@`、`[`；同一行里紧前（中间只隔 `=`、`:`、空白或引号）的那个词（由字母、数字、`_`、`.`、`-` 连成）里含有 `host`、`address`、`addr`、`ip`、`server`、`proxy` 之一，按「含有」比、不分大小写，所以 `serverAddress`、`proxy_host`、`server_address` 都算。`127.` 开头的与 `0.0.0.0` 不换，本机回环对排查有用。IPv6 认两种，都以能否解析成 IPv6 地址（`std::net::Ipv6Addr`）判断，回环与全零不换：方括号里只由十六进制数字与冒号组成的串（可带 `%` 区号），能解析时整个方括号的内容换掉，所以 `[::1]`、`[::]`、`[0:0:0:0:0:0:0:1]` 不换，日志的时间戳 `[19:04:12]` 解析不了，也不换；Java 打印 `InetAddress` 时 `/` 后的完整八段同样按解析结果换，`/0:0:0:0:0:0:0:1` 与全零不换。

不覆盖的：路径里用户名之外的文字（如用真名起的文件夹）、别的账户带空格的用户名在路径收尾处空白之后的那半截（见上）、服务器域名、聊天以外出现的别的玩家的名字、Mod 配置里的内容、实例名与存档名；IPv4 只在有上述上下文时才换，正文里裸写的地址会漏。漏掉的个人信息被转发出去就收不回，所以规则宁可多遮，多遮只影响阅读；summary 头部与关于页的说明都写明分享前请检查。

`REDACTION_RULES_VERSION`（现为 1）在规则表有改动时加一：加删规则，改形状、阈值、通用名单或标记都算。它写进 `manifest.json` 的 `redaction_rules`，读包的一方据此知道包按哪一版规则处理过。诊断包不进数据目录与游戏目录，这两个号都与数据格式号无关。

### 事件

| 事件 | 负载 |
| --- | --- |
| `petalfall://core-event` | `{ task_id, step?, kind: "stage" \| "warning" \| "download" \| "phase" \| "source" \| "publish", ... }`：阶段、告警、下载进度快照、多步任务的步骤、自更新换用的下载源、发布签名整合包的进度；`step` 只出现在作为组合任务一项调用的命令上。`download` 快照的 `bytes` 是有效字节，含跳过的完整文件，用来画进度；`transferred` 是网络上实际读到的字节，含重传，跳过的文件与复用的分片不算，本地任务（打包、备份）恒为 0，下载类任务完成后报的是这个量（一个字节都没传写「文件已就绪」），不能拿它画进度。两者都每批从 0 计起。快照另带 `batch`，标这是同一个任务里的第几批：转发器（`events.rs`）按同一批文件数与声明大小不变、已结束数与字节只增不减来认，接不上就记成新的一批，换备用地址整轮重下的那一轮因此是新的一批；前端的阶段条、总进度与传输量按它分批，不带 `batch` 的快照照总量判。`phase` 是多步任务进到了哪一步：`{ plan, index }`，`plan` 是整份步骤表（各步的键，与 `InstallPhase::key` 一致），`index` 是这一步的下标，见「长任务」。`source` 只出现在 `download_update` 上，每个下载源开始前一条，第一个源也有：`{ index, count, name }`，`index` 是这个源在本次候选表里的下标（从 0 计），`count` 是候选总数，`name` 是源名（`cn`、`hk`、`global`、`github`，清单没给候选表时为 `default`），只供日志，界面不显示；换源后从头下，之后的 `download` 快照从 0 报起，见「自更新的清单与下载源」。`publish` 只出现在 `publish_pack` 上：`{ stage }`，`stage` 是种类加参数（`PublishStage`），`state/queries/pack-publish.ts` 写成当前语言的一句后以 `stage` 事件的样子交给发布弹窗 |
| `petalfall://launch-phase` | 启动阶段与阶段内的下载进度；`task_id` 即这一局的会话 id |
| `petalfall://game-log` | 启动器日志与游戏进程的 stdout / stderr，成批推送：`{ session_id, version_id, lines }`。`session_id` 标明是哪一局（启动的是那次的 `task_id`，接回的是后端给的 `reattach-<pid>-<进程创建时刻>`），前端按它把行落进那一局，对不上任何一局的丢弃；`launch_game` 返回之前推来的行落进加载中的那一局 |
| `petalfall://game-exit` | 游戏退出（收尾记账已写完）：`session_id`、退出码、是否崩溃、是否由启动器结束；前端按 `session_id` 只把那一局转成结束态，别的局不受影响 |
| `petalfall://world-backup` | 游戏退出后的自动备份做完了：`{ session_id, instance_id, backed_up, failed }`，`failed` 的元素为 `{ world, error }`；开着自动备份时每局都推 |
| `petalfall://crash-bisect` | 崩溃排查的进度快照与结局，以 `state` 区分 `running`、`finished`、`failed`、`cancelled`，负载见「崩溃排查（Mod 二分）」 |
| `petalfall://device-code` | 微软设备码登录的 user_code 与验证网址 |
| `petalfall://account-changed` | 后台改写了账户记录（后台提前续期、启动前的验证与续期、启动时顺带同步的外置档案）：`{ uuid }`，前端重读账户列表并让这个账户的皮肤查询失效；通知积压时 `uuid` 为 null，前端整份重读、全部皮肤查询失效；界面自己发起的账户操作不推，见「账户续期」 |
| `petalfall://art-changed` | 原版材质源、方块目录或全景的可用性变化，前端据此重取从材质源读的图与失败过的结果，其余已取到的位图（皮肤、披风、草稿等）保留 |
| `petalfall://external-launch` | 有从桌面快捷方式来的启动请求等着取，无负载；前端收到后调 `take_external_launches`。请求放在后端，前端还没准备好时不丢 |
| `petalfall://window-drop` | 拖进、拖出、松开在主窗口上：`{ type: "enter" \| "drop", content }` 或 `{ type: "leave" }`，`content` 为 `{ kind: "files", paths }`、`{ kind: "auth_server", url }` 或 `{ kind: "pack_link", url }` |
| `petalfall://plugin` | 插件系统的事件（`PluginEvent`），按 `kind` 分：`notify`（`{ plugin_id, plugin_name, tone, text, screened }`，限流与文字过滤已在后端做完，`screened` 为 `device_code` 时前端不显示原文）、`panel_changed`（`{ plugin_id, panel_id, instance_id }`；安装、接受更新、自动更新与回退换了版本后，按新版本清单给每个面板推一条 `instance_id` 为空的，前端让这张面板在所有实例上失效）、`registry_changed`（登记表改过，前端让插件概览与索引失效：索引条目带已安装版本；面板不跟着失效，渲染时的崩溃也会改登记表）、`disabled`（`{ plugin_id, plugin_name, reason }`，`reason` 取 `crashed`、`revoked_malicious`、`revoked_defect` 或 `runtime_off`；关掉开发者模式只把停用原因写进登记表、推 `registry_changed`，不推这一条） |

事件名前缀 `petalfall` 在前后端各写一份字面量，不引用品牌常量：事件不落盘，两边在同一份构建里对得上即可。

### 窗口拖放

Tauri 自带的原生拖放只认文件，开着时它占住 WebView2 的放置目标，拖链接进来什么都收不到；网页里的 drop 事件又拿不到文件的完整路径。所以主窗口在 `tauri.conf.json` 里关掉它（`dragDropEnabled: false`），由 `drop.rs` 在 setup 时经 `with_webview` 回到 UI 线程，关掉 WebView2 的外部拖入，并在父窗口下的每个子窗口上换上自己的放置目标。WebView2 的渲染、GPU 等子进程重启后网页区域的子窗口会被新建，所以先订阅页面加载完成（`NavigationCompleted`）再挂第一遍，之后每次加载完成都按当时的子窗口重挂一遍，开头一个子窗口都没挂上也能在加载完成时补挂；浏览器进程退出时 WebView 已关闭，只记 error，要重启应用才能恢复。渲染进程退出或无响应后由 `renderer.rs` 自动重载页面，拖放随重载后的 `NavigationCompleted` 重挂。

- 文件读 `CF_HDROP`，推送系统给出的完整路径。
- 文字读 `CF_UNICODETEXT`，只认两种：authlib-injector 启动器规范约定的 `authlib-injector:yggdrasil-server:` 加 URL 编码的 API 地址，解码后推送；整合包链接（规则见「平台链接订阅、包哈希校验与窗口拖放」），原样推送。别的文字不认，鼠标显示不可放置，也不推送任何事件。
- 拖动经过时不逐次推送，只有拖进、拖出与松开。

前端只在外壳接这个事件（`shell/file-drop.ts`），规则见下文「装配与状态」。

拖进窗口的 `.zip`（以及导入整合包时选到的 `.zip`）先经只读命令 `identify_local_file(path)` 认出装的是什么（`petalfall-core` 的 `local_file.rs`），出参 `{ kind, folder }`：

- `kind` 依次判定：整合包清单认得出（与导入整合包同一套识别，根上或下一层）为 `modpack`；任意一层有 `level.dat`（不分大小写）为 `world`；根上按资源标签的同一套规则认出的为 `resource_pack`、`shader`、`data_pack`，名字区分大小写（游戏按原样的名字取）；都不是时看下一层的各个文件夹（不分大小写），认出包时同样给种类，并在 `folder` 写上那个文件夹名，游戏不认这样的包，前端据此说明要解压；还认不出为 `unknown`，不是 zip 或已损坏为 `unreadable`，其余读不了的情况报错。
- 路径要是绝对路径，否则报 `invalid_argument`。

### 内容安全策略与能力

内嵌前端的 `index.html` 带内容安全策略（`tauri.conf.json` 的 `app.security.csp`，按指令写的对象）：`default-src 'none'`；`script-src 'self'`（Tauri 构建时给打包的脚本补上 sha256），不放 `'unsafe-inline'` 与 `'unsafe-eval'`；`style-src 'self' 'unsafe-inline'`；`img-src` 与 `font-src` 只认 `'self'`；`connect-src` 只放 IPC 与材质协议（`ipc:`、`http://ipc.localhost`、`petalfall-tex:`、`http://petalfall-tex.localhost`，两种写法分别对应其他平台与 Windows）和 `data:`；`base-uri`、`form-action`、`frame-ancestors` 为 `'none'`。

- 页面没有 `<img>`，远程图片一律由后端下载进缓存，前端经 `petalfall-tex` 的 `/thumb/`、`/skin/`、`/cape/` 路径 fetch 字节再画进 canvas，实例截图同样经 `/shot/`、`/shot-thumb/` 取。介绍与更新日志里的配图主机不限，也是这样：`body_image_register` 由后端下载进缩略图缓存（名单外的主机只走 https，落点与逐跳跳转经 `petalfall-core` 的 `art::body_image` 核对，不连局域网与本机地址，同时下载的张数由前端限在 `BODY_IMAGE_SLOTS`），页面同样经 `/thumb/` 取，策略不为图床放开；资源包与光影自带的 `pack.png` 由后端读出、登记进内存（按字节的 SHA-1，最近使用淘汰），页面经 `/pack/` 路径取回；服务器图标是 `data:` 地址，同样走 fetch，所以 `connect-src` 放 `data:`。换皮肤或披风时玩家选的本机图片也不由页面读：后端读入、重新编码后登记成草稿，页面经同一个协议的 `/draft/` 路径取回，策略与能力文件都不用为它改。之后新增任何运行期来源（新的自定义协议、页面直连的远端主机、`<img>` / `<video>` / `<iframe>`、Worker、内联脚本或内联事件处理器、`eval` 或字符串定时器）都要同步改策略，否则会被拦下并触发 `securitypolicyviolation`。
- `style-src` 保留 `'unsafe-inline'`：framer-motion 的 `AnimatePresence mode="popLayout"` 会插入一个空 `<style>` 再 `insertRule`，严格策略下退出中的元素不再脱离文档流。React 与 framer-motion 改行内样式走 CSSOM，不受 `style-src` 约束。
- 桌面端 `pnpm tauri dev` 直接加载开发服务器，不注入策略；涉及策略的改动要用 `pnpm tauri build --debug --no-bundle` 产出的构建验证。
- 插件不进 WebView：插件代码只在后端的沙箱里跑，界面由页面按插件交来的界面描述代绘，插件图标经 `plugin_icon` 命令回 PNG 字节再画进 canvas。插件系统没有新增 WebView、自定义协议与能力项，策略与能力文件都不为它改。

主窗口的能力文件（`capabilities/default.json`）不用 `core:default`，只逐条授予前端实际调用的命令：事件的 listen、unlisten；窗口的 is_maximized、is_minimized、is_focused、minimize、toggle_maximize、internal_toggle_maximize（拖动区双击）、close、destroy、start_dragging、show、request_user_attention；webview 的 internal_toggle_devtools（只编译进调试构建）；opener 与 dialog 见下文。其余命令都会被拒（`<plugin>.<cmd> not allowed`）：新调用 `@tauri-apps/api` 的其他接口（例如 setTitle、emit、path、app.getVersion）时要在能力文件里加上对应的 allow 项，并同步 `window.rs` 的能力测试：它把能力文件的全集与期望清单（现为 18 条）比对，多一条少一条都挂。`window.rs` 另有一条策略回归测试，删掉策略或误放开时必挂。

真机验证时不碰本机的真实数据：把 `LOCALAPPDATA`（数据目录，默认游戏目录 `<数据目录>\.minecraft` 也在它下面）、`APPDATA`（官方启动器的 `%APPDATA%\.minecraft` 与别的启动器的 Java 在它下面，启动器只读不写：探测其他游戏文件夹的 `discover_game_directories`、找原版材质源的 `art_candidates`、探测 Java 的 `default_search_roots` 读它）与 `WEBVIEW2_USER_DATA_FOLDER`（WebView2 用户数据目录；Tauri 定位它用的是已知文件夹 API，不认 `LOCALAPPDATA`）都指到系统临时目录；需要远程调试时经 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<端口>` 追加参数。

### 首次启动的提交

探测其他启动器的目录（`discover_game_directories`）时，官方启动器的那一条按此刻的界面语言取名；登记时名字随路径写进 `config.json`，之后换语言不改。数据目录下的默认游戏目录显示成产品名，始终跟着界面语言：切走时它的名字同样写进 `config.json`，读出来是任一种语言的产品名就换成此刻界面语言的那个，用户另起的名字照原样显示（`folders.rs` 的 `directory_name`）。目录列表、切换游戏目录的提示与移动实例的目标都用这个名字。

首次启动向导离开第一步就调用 `complete_first_run`，用户回到第一步改了再离开会再调一次。命令层在第一次提交、建目录之前取一份基线（`FirstRunBaseline`：当时的目录记录，以及当时的当前目录在盘上是否存在），之后每次提交都先回到基线再套用本次的选择，结果与只提交最后一次相同：上一次选的目录不会被当成原来的当前目录收进额外目录，取消勾选的文件夹也不留着。基线记着上一次提交生效后的额外目录，提交时配置里多出来的（向导之外记进来的，例如启动时补完中断的实例移动记下的目标）并进基线、照样留着，只撤销向导自己上一次的选择；落盘成功才更新基线。基线只在进程内存里。

游戏退出后，输出读取器最多再等 2 秒（`petalfall_launch::OUTPUT_DRAIN_DEADLINE`）读完管道：游戏拉起的辅助进程会继承输出管道，等它关闭可能永远等不到。超时就结束还没收回的读取器（已交出结果的不再动），`petalfall://game-exit` 照常发出，会话日志与启动器日志各记一条警告。等待游戏进程本身失败、或读取任务异常结束时，`petalfall-launch` 照样等输出读完或到限时，写下原因行与结局行（玩家点过结束记 killed，拿不到退出码按崩溃判定的规则记）并落盘，退出报告连同那次失败一并交出（`SessionEnd::failure`），不单独报错。门面照常收尾：记游玩时长，按崩溃判定从已落盘的会话日志诊断并存下这一局的崩溃报告；`petalfall://game-exit` 的 `killed` 照玩家有没有点过结束给出，那次失败排在收尾问题的第一项，只写进启动器日志。

### 使用须知的确认

须知正文与版本号只在随产物分发的 `usage-notice.md` 文首（`lib/legal-notice` 拆出版本号），后端不知道当前是第几版，只在 `config.json` 的 `usage_notice` 里记下用户同意的那一版与时刻（`usage_notice_acceptance` 读、`accept_usage_notice` 写，版本号 0 报 `invalid_argument`）。前端启动时与外观偏好一起读须知文件与这条记录，两者有一样读不出来（文件不在、文首不合约定、命令失败）就进启动失败页，不当成这次不用展示。记下的版本不等于文件里的版本（从没确认过、须知改版、装回旧版本）时，`shell/UsageNoticeGate` 在首次启动向导与主界面之前整窗展示须知全文：同意后落盘再放行，不同意先写一次任务记录、再销毁窗口退出，什么都不记。关口挂在状态容器之内、外壳核心之外：须知展示期间状态容器照常读本机的切片，外壳核心（全局快捷键、文件拖放）、启动器更新检查、主页的资讯与服务器状态都不挂；同意时首次启动与否还没读到就先留着须知，读到再放行，向导或主界面一次就挂对。同意之后须知整页淡出，外壳已经挂在它底下。外壳的通知容器这时还没挂，须知页自己的失败写在底栏上方。

### 启动提示

`config.json` 解析失败时，启动不中断：坏文件改名为 `config.json.broken-<本地时间>`（重名时追加 `-2`、`-3`）留作现场，按默认配置启动，首次启动向导会重新出现。只有枚举设置（文件下载源、版本列表源、版本隔离、外观明暗、强调色与界面缩放、游戏启动后、界面语言）的取值这个版本不认识时（例如降级后读到新版本写的值），不算损坏：这几项按默认值启动（界面语言按没选过、跟随系统），其余设置照常读入。之后整份落盘时，这一项只要还是暂用的默认值就写回原值，用户改成别的取值才按新值写；改过并落过盘后再改回默认，就按默认写。类型对不上（例如枚举写成数字）仍按损坏处理。例外是界面形状缓存 `ui_shape`（见「数据目录」）：这一段读不懂（类型对不上、取值越界、更新的版本换了写法）时只这一段退回默认、记一条警告，不算损坏，不改名留存，也不报启动提示，之后落盘写出的是默认形状。这个版本不认识的顶层设置（例如新版本才有的项）与外观、内存、存档备份这类嵌套段里不认识的键，读入时原样收下，落盘时原样写回，不算启动处置。顶层的收在 `PetalfallConfig.unrecognized`（flatten），嵌套段的连同退回默认的枚举原值收在 `carried_over`（不进 IPC 出参，也不被整份替换的设置冲掉）。`set_world_backup` 整段替换存档备份设置时，段里不认识的键同样留着。落盘先序列化成 JSON 树再写出，`config.json` 的键按字母序排列。

`credentials.bin` 读到了却还原不出账户库时（数据目录搬到了另一台机器或另一个 Windows 用户下，或文件被改坏：只认 DPAPI 解密失败与 JSON 解析失败），账户相关命令不报错：原文件原样改名为 `credentials.bin.broken-<本地时间>`（重名时追加 `-2`、`-3`，不覆盖先前的留存），按空凭据库继续，离线账户照常可用；当前账户原本在凭据库里时留存后就没有当前账户，不自动改选离线账户。读文件本身失败、改名失败仍照实报错。

这些处置记进 `StartupNotices`，前端启动后调用一次 `startup_notices`，按 `kind` 显示通知：`data_dir_unwritable`（见「数据目录」）带写不进去的原因，排在所有提示之前，通知说明数据还在原处、带上原因并给出「打开目录」；`config_reset` 带留存路径与解析错误，通知给出「打开目录」；`config_fields_reset` 带逐项的 `field` 与原值 `value`，合成一条通知列出设置名与原值；`credentials_reset` 带留存路径与含原因链的错误，排在配置的两种之后，头一次查询时开一次凭据库并缓存结果，之后每次查询都返回同一份。坏文件的完整路径与错误、退回的字段与原值同时写进启动器日志。

### 浏览器与测试里的模拟后端

`ipc/bridge.ts` 是全项目唯一引入 `@tauri-apps/api/core` 和 `@tauri-apps/api/event` 的文件。它在每次调用时判断运行环境：在 Tauri 窗口里走真实命令；在纯浏览器（`pnpm dev`）和 vitest 里，动态加载 `ipc/mock`。模拟后端尽量复刻真实后端的参数校验、错误码和状态变化，方便调界面和测试前端，但不能替代 Rust 侧的测试。真机运行时不会加载这个分块。

插件命令（如 `plugin:opener|open_url`）同样经 `bridge.ts` 调用，模拟后端有同名的处理。`bridge.test.ts` 检查模拟后端的命令与 `generate_handler!` 注册的命令一一对应，插件命令则必须在 `capabilities/default.json` 里有对应的权限。opener 插件只授予 `opener:allow-open-url` 与 `opener:allow-default-urls`（http、https、mailto、tel），不用 `opener:default`：它连带授予不受路径范围约束的 `reveal_item_in_dir`。打开文件夹走后端的 `open_folder`；在文件管理器里定位并选中走后端的 `reveal_in_folder`，只放行启动器自己产出的路径（当前游戏目录的存档备份区，这次运行里导出的存档、整合包与诊断包），别的路径报 `invalid_argument`；截图与会话日志各有按实例 id 在后端算出路径的 `reveal_screenshot`、`reveal_launch_log`，前端不传路径。dialog 插件只授予 `dialog:allow-open` 与 `dialog:allow-save`（`shell/platform.ts` 的选择文件、选择文件夹与保存文件对话框；选择文件夹与选择文件同属 `dialog:allow-open`，页面经外壳的 `useShell().pickFolder` 拿到它）。保存对话框只有 `pickSaveFile` 一份实现，页面一律经外壳的 `useShell().saveFile` 拿到它（导出整合包、导出存档、导出诊断包）。

开发构建在纯浏览器里运行时，`main.tsx` 在第一条命令之前调用 `enableMockPersistence(localStorage, APP_SLUG)`：首次启动是否完成、配置、外观、账户、实例、Mod 与 Java 探测结果的状态存进键 `<slug>.mock.<领域>`，刷新页面后接着上次的状态。存下的数据读不出或快照版本不符时启动直接报错，在控制台执行 `__sk.resetMockData()` 恢复种子数据并刷新。vitest 不启用持久化。

## 前端（app/src）

### 目录与依赖方向

| 目录 | 内容 | 允许引入 |
| --- | --- | --- |
| `pages/` | 八个页面：home、library、resources、instance、discover、accounts、tasks、settings | pages、ui、art、launch、shell（仅 `useShell`、`useNav`、`useRunner`）、state、domain、copy、lib |
| `flows/` | 跨页面的流程：登录、新建实例、首次启动向导 | flows、ui、art、launch、shell（仅 `useShell`、`useNav`、`useRunner`）、state、domain、copy、lib、`pages/shared`。不能引入各页面自己的目录：两边共用的规则放进 `domain/`，共用的部件放进 `pages/shared/`（例如「下载原版材质」，账户页、外观页与向导的账户步、设备码登录的成功区是同一个） |
| `shell/` | 外壳：标题栏、侧栏、命令面板、通知、下载速览、错误边界、浮层机制、窗口行为 | shell、ui、art、launch、state、ipc、mc、domain、copy、lib、dev、styles |
| `launch/` | 启动胶囊与启动视图 | launch、state、ui、art、domain、copy、lib |
| `state/` | 状态容器、查询缓存、任务表、通知、路由 | state、ipc、domain、copy、lib |
| `ipc/` | 后端命令与事件的类型化封装、模拟后端 | ipc、`domain/types`（仅 `import type`） |
| `ui/` | 通用组件 | ui、art、lib、`domain/format`、`shell/overlay` |
| `art/` | 图标、插画、徽记、原版材质渲染 | art、lib；`art/iso`、`art/skin`、`art/panorama` 还可以引入 mc |
| `domain/` | DTO 到界面模型的适配、格式化、业务规则 | 不受目录约束 |
| `copy/` | 跨页面共用的文案 | 不受目录约束 |
| `mc/` | 原版材质的读取与绑定 | 不受目录约束 |
| `lib/` | 品牌常量、界面语言运行期、动效参数、状态岛的动效内核（`lib/island`）、小工具 | 不受目录约束 |
| `styles/` | 设计令牌、主题与基础样式 | 不受目录约束 |

这张表由 `pnpm lint:tokens` 的依赖方向规则检查。其他与 Tauri 有关的约束：`@tauri-apps/api/window` 只允许在 `shell/` 和 `main.tsx` 里引入；`pages/` 和 `flows/` 不允许引入任何 `@tauri-apps/*`。

### 装配与状态

- `main.tsx`：入口只做一件事，定下本次运行的界面语言：向后端读生效的语言（`get_ui_language`，只读内存），没有译文的落回简体中文，经 `lib/i18n` 的 `setActiveLanguage` 定下来、写到 `<html lang>`，再动态加载 `boot.tsx`。文案模块求值时就按语言选表，所以 `main.tsx` 与它能静态引到的模块（`ipc/bridge`、`ipc/config`、`domain/ui-language`、`lib/app-info`、`lib/i18n`）都不引文案表，提前求值会直接抛错。语言读不出来时按简体中文画启动失败页，带上读取时的错误。安装引导程序的入口 `setup/main.tsx` 同样先按系统语言定下语言，再加载它的 `App`。
- `boot.tsx`：首帧流程。主窗口以不可见状态创建。前端先检查 WebView2 能力、加载字体，并行读取外观偏好、界面形状（`state/ui-shape`，首帧占位用，见「动效与布局稳定」）、使用须知（`state/usage-notice`，见「使用须知的确认」）与实例名能用的字符（`get_name_charset`，见「安装、补全与启动的约定」），把明暗模式与强调色写到 `<html>`，画完第一帧后才显示窗口。明暗选了跟随系统时按 `prefers-color-scheme` 写日樱或夜樱，系统切换浅色、深色时当场跟着换：WebView2 里这个媒体查询跟着 Tauri 窗口的主题走，窗口不指定主题时 tao 按系统的应用模式定主题、设置变化后重判，tauri-runtime-wry 再把它写进 WebView2 的 `PreferredColorScheme`。界面缩放不在这里处理：后端在 setup 里、前端加载之前已设到 WebView（见外壳的 `ui_scale.rs`），首帧前前端什么都不用做。任何一步失败都渲染错误页并照常显示窗口；后端另有 3 秒的兜底显示。
- `App.tsx`：按 `AppearanceProvider -> UiShapeProvider -> LauncherProvider -> UsageNoticeGate -> ShellProvider -> AppShell` 的顺序装配。页面和流程模块在这里按目录约定收集后传给外壳，外壳本身不引用 `pages/` 和 `flows/`。主页模块在渲染前预载，首帧就有内容；其余页面由外壳在首屏画完之后的第一个空闲时段预载：等「是否首次启动」读回、首屏画完、显示窗口的命令应答（`useRevealWindow` 的返回值，显示失败也算落定）再登记空闲回调，回调带 500 ms 超时兜底（`PAGE_PRELOAD_IDLE_TIMEOUT_MS`）。不更早，是因为页面块与命令都经宿主的 UI 线程应答，页面块的请求排在显示窗口前面时，窗口要等这一批都应答完才显示；不更晚，是因为点进还没加载的页面时，内容区至少要空过 React 对 Suspense 占位的 300 ms 节流。
- `state/store.ts`：启动器的状态容器，与 React 解耦，测试里可以直接实例化。事件订阅在 `start()` 时建立；动作返回 Promise，失败时原样抛出。
- 组件按片订阅状态：`useLauncherSelector(selector, isEqual)` 只在选出的值变了时重渲染，`useLauncherActions()` 只取动作、不订阅。整份订阅的 `useLauncher()` 会随每 100 ms 的下载进度与每批游戏日志重渲染：外壳根与常驻部件（含窗口行为与启动提示的钩子）、`useRunner`、主页、实例库与发现页（含资源详情）都不用它。发现页的结果卡包着 `memo`。`pages/subscriptions.test.tsx` 与 `shell/shell-renders.test.tsx` 数着渲染次数守住这一点。
- 窗口拖放：外壳经窗口端口的 `onDrop` 订阅 `petalfall://window-drop`。页面或弹窗登记了接收方（`registerFileDrop`，例如本地整合包导入的投放区）时，最后登记的那个独占文件拖放，服务器链接不处理；没有接收方时，拖进 `.mrpack` 与 `.zip` 显示不预设种类的放置提示（「松开以导入」），松开后外壳按内容分流（`domain/local-files.ts` 的 `planLocalFiles`）：`.mrpack` 直接当整合包，`.zip` 逐个经 `identify_local_file` 认出种类；整合包导航到发现页并带上 `importFile`，存档、资源包与光影、数据包经 `placeLocalFiles` 带着实例路由的 `place` 到实例页（资源包与光影到「资源」标签，存档与数据包到概览），由页面打开「放进哪个实例」的弹窗（`pages/instance/PlaceFilesModal.tsx`，默认停着的实例，其次主页大卡上显示的实例，再其次当前选中的实例，最后是第一个不在安装中的实例；停在安装中的实例页时留在原处、说明原因，不改选别的实例；可改放进别的实例），分别交给导入存档、本地添加资源包与光影、往存档里添加数据包（还要选存档，默认最近游玩的）；整合包与存档一次只读一个，同类的几个只取第一个并提示其余没有导入；种类分属不止一处时一个都不处理，提示各是哪种、请分别拖入；认不出、读不了或包在下一层文件夹里的逐个说明原因，不影响同批能用的；没有能放的实例时提示先新建实例。导入整合包弹窗里选到、拖入或输入的 `.zip` 同样先认种类，存档与包关上弹窗走同一条路（默认发现页的适配实例），不能导入的在原位写明原因。拖进服务器链接显示放置提示、松开经 `openAuthlibServer` 打开外置登录弹窗，弹窗填好地址并自动执行一次「下一步」。首次启动向导期间与有浮层打开时外壳不处理也不提示。页面还可以登记 .jar 接收方（`registerJarDrop`，实例的 Mod 页这么做；实例收不了 Mod 时，即原版、版本信息读不出来或安装中，停在哪个标签都登记，只用来说明原因，免得外壳另选一个实例把页面带走）：它不独占，只拿走拖进来的 .jar，整合包、别的文件和服务器链接仍按上面的规则走，也和外壳一样受首次启动向导与浮层的限制；它排在 `registerFileDrop` 的独占接收方之后，有独占接收方时 .jar 也归那一个。.jar 与 `.mrpack`、`.zip` 同时拖到收 .jar 的页面时，.jar 交给页面，`.mrpack` 与 `.zip` 照样按内容分流。收 .jar 的页面此刻改不了 Mod（与页面上 Mod 文件操作的禁用原因同一条，原版实例也算）时不为 .jar 显示放置提示，一起拖进来的 `.mrpack` 与 `.zip` 照样按它们提示（「松开以导入」）；松开后 .jar 只说明这条原因。没有页面收 .jar 时，松开后带着 `place` 到实例的 Mod 标签，打开同一个「放进哪个实例」的弹窗，只列能添加 Mod 的实例，默认停着的实例，其次当前选中的实例，再其次第一个能添加 Mod 的；这时 .jar 与 `.mrpack`、`.zip` 一起拖进来，只分流后两种，并通知有几个 .jar 未添加。实例的资源页同样登记资源包与光影的接收方（`registerPackDrop`）：拖进来的 `.mrpack` 与 `.zip` 照样按内容分流，分流的结果是资源包与光影时直接交给它添加到这一页的实例，不再打开「放进哪个实例」的弹窗；存档、数据包、整合包与种类分属不止一处的，和别的页面一样处理。种类要松开后才认得出，拖动经过时有 `.zip` 就提示「松开以添加资源包或光影」；此刻不能添加（实例被别的任务占着）时与收 .jar 的页面一样，不提示添加，按 `.mrpack` 与 `.zip` 提示「松开以导入」，松开后整合包、存档与数据包照常分流，认出的资源包与光影只说明原因。
- 窗口可见性：WebView2 窗口最小化时 `document.visibilityState` 仍是 `visible`，判断窗口此刻看不看得见要同时看 `WindowPort.isMinimized`。最小化与还原都会让窗口尺寸变化，外壳在尺寸变化时读一次，`shown = visible && !minimized`；通知暂停计时、运行呼吸窗口与花瓣暂停都按 `shown`，最小化期间到点的通知不消失，还原后按剩余时长继续走完。浏览器里的端口（`browserWindowPort`）用 `visibilityState` 代答；读不出窗口状态经外层统一错误处理报告。
- 联网状态：`state/online.ts` 的 `NetworkMonitor` 全应用一份。浏览器报告断网，或某个请求以 `detail.network` 标明的连接类错误失败、随后 `probe_network` 也探测不通时判为离线；离线期间定时探测，通了即恢复。`probe_network` 按当前下载源的候选地址并行发 HEAD，任一地址有响应即算连通，量的是后端实际下载用的网络路径。
- 启动器更新：状态机与控制器在 `state/updater/`，更新面板是外壳级浮层（`shell/UpdatePanel.tsx`），任何页面与通知经 `openUpdatePanel` 打开。首次启动向导走完、配置开着自动检查、当前构建支持更新时，启动后延迟一次、之后定时自动检查；查到的新版本每个版本只提示一次。去哪取清单由更新通道的偏好决定：没选过时按安装包自己的通道（由版本号判出），问偏好通道与比它慢的通道；预览版的清单先问香港机，再问 GitHub 滚动预发布 `dev-build` 上的同一份 `latest.json`，测试版、正式版的只问香港机；版本号的预发布标识认不出通道（`rc`、`alpha` 等）时判为不支持自更新（`unknown_channel`，见下文），一个清单都不问。更新卡（「设置 · 关于」）上可以选更新通道（`set_update_channel`），卡片按 `updater_info` 的 `relation`、`channel_heads` 与 `refused` 说明在等哪条线追上来、哪条线还没有发布或更新源还没跟上、哪一版因为什么没有装。等待中另有一行「立即切换到{通道}」，按 `updater_info.switch` 的判定说明能不能不等偏好的通道追上来、直接装上它此刻的版本（见「自更新的清单与下载源」的立即切换）。清单端点顺序固定、不探测，「文件下载源」策略只给更新包的几个下载源排先后；通道与公钥、清单头核验、清单位置、扩展字段、选源、换源与发布链路见「Tauri 外壳」下的「自更新的清单与下载源」。`check_update` 在每个通道内逐个端点问清单，前一个没给出可用的清单头才问下一个。一个通道没有一个端点给出清单时，回了非 2xx 的端点（插件报 `ReleaseNotFound`，不带状态码，503、403 这类服务器故障也是这个样子）再各 GET 一次读状态码：所有端点都答 404 才算这个通道还没有发布。偏好通道还没有发布、更慢的通道里也挑不出候选时不算失败，不改写本次会话记着的版本、已下载的包和退出时安装，有记着的版本时返回它，否则返回 null，并打 warn 日志；偏好通道的其余情形（有端点回了 204 或 404 以外的状态、连不上、超时、正文读不出或不成形、清单头核验不过，再 GET 一次时失败也算）都报 `update_check_failed`，`detail` 的形状（`channel`、`attempts`、只有一个端点时的 `detail.status`、全败在网络层时的 `detail.network`）见「自更新的清单与下载源」的检查清单；偏好通道给出的清单头全都低于本机记录时报 `update_source_stale`。`check_failed` 阶段带 `network`（后端标在 `detail.network` 里的种类，其余失败为 null），更新卡按它写中文主句（`connect` 写「无法连接更新服务器」，`timeout` 写「更新服务器无响应」，其余仍是「检查更新失败」），后端原文放在可选中的次句。`updater_error` 的 `message` 只放原因，不带动作前缀：哪个动作失败由界面的主句或通知标题说。`download_failed` 阶段同样带 `network`（来源与 `check_failed` 相同，读 `detail.network`）：更新卡的次句与更新面板的说明块写「下载失败：无法连接更新服务器」「下载失败：更新服务器无响应」，其余写「下载失败」，后端原文另放一行可选中；说法集中在 `downloadFailureCopy`，卡片与面板共用。试过不止一个下载源、又不是签名不符时（个数取 `detail.sources` 的条数，经 `sourceFailuresOf` 读：没有这一项按 1 个源算；有却不成形，包括空数组，是后端违约，先落进失败阶段再抛出）主句改写「下载失败：所有下载源均无法连接或无响应」（`connect`：后端只要有一个源连不上就报它，别的源可能是连上过的超时）「下载失败：所有下载源均无响应」（`timeout`），不全败在网络层时写「下载失败：N 个下载源均未能完成下载」，另放的原文逐行是各源的原文。下载中收到 `source` 事件时进度清零、总量等新源的第一条进度；换到第二个及以后的源时更新卡的次句与更新面板的进度下方多写一句「已切换到备用下载源（第几个/共几个）」（`sourceSwitchedCopy`），不写源名与地址，不然进度从 0 重来看着像倒退。面板上这一句放在下载阶段一直挂着的 `role="status"` 节点里，没换源时节点是空的，换源时只换里面的文字：读屏对已有 live 区域换文字念得可靠，对新插进来的节点常常不念。签名不符写固定原因，包已丢弃，原文对用户没有用，不另放。清单本身不签名，签名只盖住更新包：伪造的清单可以给旧版本的合法包配上更高的版本号诱导降级（CVE-2026-95625），所以签名要带版本号。CI 签名时用 `tauri signer sign --app-version` 把版本写进 minisign 的可信注释（受全局签名保护），打包时给 `plugins.updater` 注入 `requireSignedVersion: true`；插件下载完验签后核对签名里的版本与清单版本，对不上或签名没带版本都按签名不符报 `update_signature_invalid`。发行构建有公钥、却没把 `requireSignedVersion` 设为 true（缺这一项、值不是 true，或驼峰与短横线两种键名同时出现）时判为不支持自更新，原因是 `signed_version_not_required`，插件不注册，各命令报 `updater_unsupported`；打开了 `allowDowngrades`（插件见到它就只要求清单版本与当前不同，伪造清单可以直接指向旧版本的合法包）时同样判为不支持，原因是 `downgrades_allowed`；版本号的预发布标识认不出通道时同样判为不支持，原因是 `unknown_channel`：认不出就关掉，不再默认去问 stable 清单；注入的公钥与编进去的钥表给本包通道的那一把对不上时同样判为不支持，原因是 `pubkey_mismatch`（见「自更新的清单与下载源」）；debug 构建与没有公钥照旧是 `debug_build`、`missing_pubkey`。给插件建的客户端（检查清单与下载更新包共用，经插件的 `configure_client`）套上连接与读取超时（复用 `petalfall_base::http::HttpConfig` 的默认值）并只走 https（`https_only`，见「自更新的清单与下载源」），下载不设总时限，慢网下的正常下载不会被掐断；另有卡死检测（`commands/update_stall.rs`，每个源各起一份）：从收到第一块正文起看满一个观察窗口后，窗口内收到的字节低于下限就中止这个源的下载，记作 `timeout` 换下一个源；源都试完仍没下成时按「自更新的清单与下载源」的汇总规则报错，试过的源全是卡死或超时时报 `update_download_failed`，`detail.network` 为 `timeout`，界面照网络超时提示。Windows 上的更新包是首装引导程序（`app/src-tauri-setup`，NSIS 包作为载荷拼在它尾部），不是 NSIS 包：插件把下载到的任何 PE 都当 NSIS 包，以 `/P /UPDATE /R /ARGS <逐个转义的启动器参数>` 拉起后立即退出（插件 2.12.0 的拼法：`plugins.updater` 没配 `windows.installMode`，取默认的 passive，即 `/P`；装完重开（`restart_after_install`，默认开着）时才在 `/UPDATE` 之后接 `/R /ARGS` 和启动器参数，关掉时到 `/UPDATE` 为止）。插件解包成功之后、拉起之前调退出前钩子，外壳换上的钩子（`before_installer_launch`）先放走等这个进程退出的后来者（见「Tauri 外壳」下 `single_instance.rs` 一行），再跑插件原本就跑的 tauri `cleanup_before_exit`，窗口都已藏起；安装程序没拉起来（`ShellExecuteW` 失败）时进程接着跑，「立即安装」先把主窗口重新显示出来再报错，退出时安装的那条路上进程本来就在退出，不重新显示。安装引导程序这一侧：
  - 命令行（`app/src-tauri-setup/src/cli.rs`）。引导程序在 `/ARGS` 之前见到 `/UPDATE`（不分大小写）才进更新模式，否则照常走交互向导；`/ARGS` 之前的开关不看顺序，还在用插件 2.10.1 的旧启动器拼的 `/P /R /UPDATE /ARGS` 同样认得。`/ARGS` 之前另认一个开关 `/CHANNELSWITCH`（不分大小写、不带值，整个记号相等才算），表示这次是启动器替用户发起、换到更慢通道的安装。它只在带 `/UPDATE` 时生效：交互安装的同意只来自页面上的按钮，带着这个开关的快捷方式绕不过页面。解析结果把开关与启动方式分开记，`commands.rs` 再把两者折成判定看的发起方式（`install_policy` 的 `Initiation`）。插件把检查器配的 `installer_args` 原样接在整串最后：关掉装完重开（`restart_after_install`）时整串到 `/UPDATE` 为止，追加的开关紧跟其后、仍在 `/ARGS` 之前（如 `/P /UPDATE /R /CHANNELSWITCH`），引导程序认得出；开着时追加的参数排在启动器参数之后，只会被当成启动器参数带回去。启动器里只有立即切换用的 `switch_checker`（`commands/update_switch.rs`）这样配：关掉装完重开、追加 `/R /CHANNELSWITCH`，拉起的是 `/P /UPDATE /R /CHANNELSWITCH`，引导程序无人值守装完照 `/R` 重开落樱，没有 `/ARGS` 就不带回启动器参数；自动更新用的检查器两样都不设，普通更新拉起的引导程序不带这个开关（`commands/updater.rs` 与 `commands/update_switch.rs` 的单测按源码钉住）。插件会把配置里的 `plugins.updater.windows.installerArgs` 抄进每一个检查器，所以 `app/src-tauri/tauri.conf.json` 与三条流水线的公钥注入行都不能出现 `installerArgs`，否则普通更新也会带着这个开关（`.github/scripts/release-heads.test.mjs` 钉住这一条）。开关只表示「用户同意了」，不是身份凭证：能从磁盘核实的条件（两边的通道、安装包严格更慢、已装的确实更新、数据格式兼容）每次都重查。原生回退拼参数时不转发它，NSIS 不认它。
  - 判定分三步，先后不能换，规则是 `petalfall-release` 的 `install_policy`（`judge_kind`、`judge_modes`）：Rust 算好种类、允许的模式、更新模式下无人值守装的模式与要不要写交接记录，前端只照着显示。第一步是数据格式关（见「磁盘布局」下的「数据格式号」）：数据目录的记号高于安装包认得的号、或记号读不懂时，三种发起方式都不装，允许的模式为空，看起来是升级也一样；首装时在最终的目标目录上判同一件事，问题记为 `data_incompatible`，界面退回选目录页。第二步比两边的版本与通道：已装的版本取卸载项的 DisplayVersion，按 semver 比，构建元数据不参与，一侧解析不了时能解析的那一侧更大，两侧都解析不了算相等；两边的通道用与启动器同一份规则认出。第三步看发起方式：用户双击（交互）、启动器自动更新（`/UPDATE`）、启动器带 `/UPDATE` 与 `/CHANNELSWITCH` 拉起。数据关放行时：
    - 已装的更旧：交互时升级，更新模式下无人值守升级。安装包的通道比已装的快时（例如已装测试版、双击预览版的包），已安装页用「切换到{通道}」的说法，用户确认时写交接记录；比已装的慢时（例如测试版用户装同号的正式版），这类版本多半是启动器跟随本来就会送来的，是普通升级，不写交接记录。更新模式一律不写。
    - 版本相同、程序文件不完好（缺失、读不懂 PE 头或短于节表声明的末端）或卸载项没有版本：交互时给修复（重新安装），更新模式退回交互。没有安装：首装，更新模式同样退回交互。
    - 已装的更新：装回较早的版本只有一格，安装包的通道严格比已装的慢，并且由用户在「切换到{通道}」页上亲手确认（写交接记录），或由启动器带 `/CHANNELSWITCH` 拉起（无人值守装，不写交接记录）。其余一律判 newer，只能打开落樱，原因给界面挑说明：同一个通道（`same_channel`）、安装包的通道更快（`faster_channel`）、更慢通道的旧包却由不带开关的自动更新拉起（`slower_channel`）、任一侧通道认不出（`unknown_channel`）。更快通道的旧包在任何发起方式下都没有正当用途：想换到更快的通道，装它最新的包就是升级。自动更新只收严格新于当前版本的包，不带开关的自动路径上不会合法地出现更旧的包，不能让一次没人发起的安装去讨换通道的同意。
  - 更新模式下判为无人值守装时不显示欢迎页与已安装页，直接装回登记目录，桌面快捷方式保持原状；落樱还没退出时先等一会儿，等不到停在「请先关闭落樱」页，关掉后自动继续；装完带 `/R` 且不是提权运行时重开启动器，`/ARGS` 之后的参数原样带回，否则停在完成页；失败走失败页。其余情形退回交互向导。半装恢复（上次没装完）只会把种类改成修复或首装，换到更慢的通道与 newer 保持原判，否则「重新安装」就绕过了不让装旧包的判定与换通道的确认。界面送来的安装计划在真正开装之前由后端再复核一次：模式必须在探测时允许的集合里，数据格式关按要装进去的目录重读一遍；不过时整个命令以字符串拒绝，不写半装记录、不写交接记录、不启动载荷。失败页的「改用标准安装程序」不经这道复核、直接交给 NSIS，所以先拒两种：探测允许的模式里没有首装、升级或修复；按磁盘现状照下面原生回退的判定再判一次，结论不让交给 NSIS（例如探测之后数据被更新的版本用过）。装完核对卸载项的 DisplayVersion 等于载荷头里的版本，NSIS 不肯往低版本覆盖时这里报失败，不会谎称换好了。
  - 交接记录（格式与启动器怎么读见「自更新的清单与下载源」）只在交互安装、用户在「切换到{通道}」页上点了主按钮时写，写在半装记录之前：先写临时文件、刷盘、再改名，写不成按读写失败报给失败页，载荷不启动，安装目录还没动。首装不写（卸载时保留下来的偏好是用户选过的，不能被冲掉），普通升级、修复与更新模式都不写。
  - 主程序被占用：NSIS 覆盖文件时以写权限打开、只让别人读，静默模式下打不开就以 2 退出，目标目录不动、不留原因；启动器刚退出、别的进程还读着主程序时就会这样。所以载荷启动之前（载荷很快以 2 退出、目标目录没动时会重试一次，重试之前也一样），引导程序先照同样的方式试开目标目录里的主程序（`inuse.rs`，不截断，开了就关）。遇到共享冲突时按解包、启动、核验共用的退避表等它放开，日志里记下重启管理器查到的占用者；等到了照常安装，等不到以 `exe_in_use` 报给失败页并带上占用者，这时交接记录与半装记录都还没写、载荷没有启动。共享冲突之外的打不开（只读属性、权限）不在这里拦，交给载荷。
  - 载荷头（`petalfall-setup-payload`，放在引导程序可执行文件的节末端之后，其后是 NSIS 包的原样字节）现在是 144 字节的 `PFSETUP2`：在 `PFSETUP1` 的 136 字节（magic、两个长度、两个 SHA-256、48 字节的版本号）之后追加 `data_format`（偏移 136，u32 小端，不小于 1：这个安装包认得的数据格式号）与 `caps`（偏移 140，u32 小端，能力位；第 0 位 `CAP_CHANNEL_SWITCH` 表示认得 `/CHANNELSWITCH`、按上面的判定表执行并做数据格式关；未定义的位写 0，读者忽略）。magic 的末位数字兼作格式版本，读的时候先看 magic 再定头长；`PFSETUP1` 的旧包只读，按「数据格式号 0、没有任何能力」算，`PFSETUP2` 头里的号为 0 按头损坏处理。号由 `pack-setup` 取自 `DATA_FORMAT`、能力位取 `SHIPPED_CAPS`，都不走参数，CI 传不进别的值。整个文件都在更新签名的覆盖范围里，启动器下载验签之后读它（见「自更新的清单与下载源」）；引导程序启动时核对自己的头：magic 是 `PFSETUP2`、号等于编进壳的 `DATA_FORMAT`、能力位等于 `SHIPPED_CAPS`，任一项不对只能是打包出错，按安装包不完整处理。
  - WebView2 不可用或建窗失败时，引导程序先用同一套判定算出结论（`commands.rs` 的 `fall_back`），不做半装恢复；没有登记安装时，数据格式关读卸载留下的目录，没有就读默认目录，用户在 NSIS 向导里另选的目录由启动器启动时那一关兜底。只有首装、升级与修复交给内嵌的 NSIS 包：交互启动时是无参的原生向导，更新模式下带上插件默认会带的开关和照样转义的启动器参数（`/P[ /R] /UPDATE /ARGS <…>`，开关顺序与 2.12.0 不同，NSIS 模板逐个找开关、不看顺序）走它的被动模式。其余不拉起 NSIS，用三种系统对话框之一说明后退出：被数据格式关拦下；newer，按原因挑说明；换到更慢的通道，这要用安装程序的窗口，请先装好或修复 WebView2。引导程序的系统对话框（`boot.rs` 的 `Notice`，含开窗之前的几种）有简体、英文、繁体三种文案，按系统显示语言选，规则与启动器同一条（`UiLanguage::from_system_tag`）。安装失败的详情在后端是种类加参数（`failure.rs` 的 `Detail`），日志里始终写成简体中文，交给失败页与系统对话框时按系统显示语言写成句子（`Failure::to_contract`、`Failure::text`），所以界面拿到的 `detail` 已经是成句的文字；载荷的退出码例外，各语言都只给数字，由界面拼进说明。更新模式下点完按原参数重开登记目录里的启动器，只在程序文件完好时重开。
  - 内嵌的 NSIS 包与它写出的卸载程序带英文、繁体、简体三种语言（`tauri.conf.json` 的 `bundle.windows.nsis.languages`），译文用 Tauri 与 NSIS 自带的，钩子里没有给用户看的句子。向导按系统显示语言选，规则是 NSIS 自己的：先找完全对上的，再找主语言相同、在列表里排在最前的，都没有就用第一个，所以英文放第一、繁体排在简体前面，其余语言的系统落到英文，`zh-HK`、`zh-MO` 落到繁体；与启动器只差 `zh-SG`，它也落到繁体，Windows 没有这一种显示语言。卸载程序不看当时的系统语言，用安装时记在 `Software\Shinoyuki_Miyako\Petalfall` 的 `Installer Language` 里的那一种，读不到就先弹一个选语言的框；模板只在安装进度页结束时写它，静默安装不经过那一页，由 `installer-hooks.nsh` 的安装后钩子每次补写，首装、升级、修复与静默更新都如此，从只带简体的旧版本更新过来也不弹框。
- 实例 id 就是目录名，改名、删除后同一个 id 可能落到另一个实例上：状态容器在 id 换到新实例时丢掉旧 id 下没人订阅的按需缓存（Mod、内容、设置、历史、崩溃、日志、可更新项、安装计划、内存建议），游玩统计失效重取。侧栏固定的读改写（切换固定、整组写入、新实例落地自动固定）排成一条链串行执行，并发切换不互相覆盖。同一实例（键不分大小写）的设置读改写也排成一条链（连着改两项、Java 落地固定、新实例落地写封面），后写的不会把先写的那一项冲回去；前一次失败照常交给它自己的调用方，不挡后面排着的。通知动作里的实例引用同样跟着 id 走：改名时就地迁到新 id，路由是数据，直接改写，闭包经 `instanceAction` 用新 id 重造，不保留旧名到新名的映射；实例删除时只摘掉通知的动作、留下正文，之后有实例用上这个名字，点它不会落到新实例上。
- 重叠的读取：实例重扫、账户读取、全局设置与侧栏固定的读取都可能被几处同时发起，先发出的那次可能后回来，只采纳比已采纳的那次更晚发出的结果（实例重扫晚到的旧结果仍把它的收尾动作套在新列表上）。写入同样要防读取：`writePins` 采纳后端返回的整份固定列表，并把写入发出之前已在路上的读取一并作废（已采纳序号推到写入发出时的 `pinsIssued`），写入之后才发出的读取照常按序号采纳。`selectInstance` 的写入不返回整份配置，晚到的旧读取里可能有改设置之后读到的别的字段，不能整份丢掉，所以记下 `selectionWrite`（写入的实例 id，与写入发出时设置读取已发出到第几次）：发出序号不晚于它的读取照常采纳，只把当前实例按写入改正。账户列表与当前账户分两条命令读，中间夹着另一路的增删时可能对不上，对不上就重读，连读 3 次仍对不上才报错。
- 启动会话（`state/session.ts`，状态容器的 `sessions`）：会话是一张按开局先后排的列表，同一实例最多一条（加载中、运行中，或已结束还停着的结束态）。会话 id 就是这一局的 `taskId`：点启动的是本次启动的取消句柄，接回的是后端经 `running_game` 给的 `session_id`。阶段、游戏日志与退出事件都按会话 id 投递到那一局，对不上的（迟到的旧事件）原样丢弃，`lastExitSeq`、内容失效与重扫照旧按实例。同一实例再开一局时只换掉它自己那条结束态，别的实例停着的崩溃卡、失败卡不被顶掉。已结束的会话各自计停留时长，到点只拿掉那一条；崩溃与失败的结束态留到玩家收起或同一实例再开一局。读会话一律经 `state/selectors.ts` 的选择器（`sessionOf`、`activeSession`、`activeSessions`、`anyGameActive`、`loadingSession`、`focusSession`、`sessionById`），返回的是列表里的原对象；结束、收起与修复的动作（`stop`、`dismissSession`、`failureFix`）都带会话 id。状态岛收起时显示什么由它的定级引擎决定（见下一条），不按 `focusSession` 选局；`focusSession` 在状态岛里只决定详情里进度环推满那一拍与列表里加载那一行的百分数跟着哪一局。点开后面板只有一局时直接是这一局的详情；多于一行时先列各局与下载任务，行尾是这一局的取消、结束或收起，点一局的行进入那一局的详情。
- 标题栏页名（`shell/TitleBar.tsx` 的 `PageTitle`）：页头（`ui/PageHeader`）经 `ui/page-heading.ts` 把自己的大标题报给外壳，大标题在视口里时标题栏不再写一遍页名，滚出视口后淡入；隐去时仍占着位置，状态岛不随滚动挪动。实例页写的是面包屑，一直显示。
- 状态岛（`shell/StatusIsland.tsx`，标题栏中列的入口）：收起态是一条逐帧算出的 SVG 轮廓，点开后的内容（会话与下载任务的列表、单局详情、阶段清单、最近几行日志、动作行）仍由这个文件用 React 画。代码分两层。`lib/island/` 是纯 DOM 的动效内核，只引同目录的模块与 `lib/motion` 的弹簧参数，不引 React：`clock.ts` 是时钟与动画值（弹簧取解析解、补间按缓动曲线求值，结果与出帧的步长无关，测试用手动模式逐步推进），`digits.ts` 是滚动数字，`path.ts` 算轮廓路径（两枚胶囊加中间的液桥），`renderer.ts` 的 `createOutlineIsland` 是渲染器，视图模型与接口在 `types.ts`；渲染器拿前后两份视图演出其间的变化，逐帧写 DOM，不经 React 重渲染。`shell/island/` 是产品接线：`sources.ts` 从会话与任务读出引擎的输入快照（`activity.ts` 的 `Activities`），`engine.ts` 是定级引擎，吃快照、产出主岛、副岛与面板的视图；`useIslandEngine.ts` 把时钟与引擎接进 React，视图只在结构变化时换成新对象，进度、速度、时长不触发重渲染，由渲染器逐帧现读；`IslandOutline.tsx` 承载渲染器，方块槽位与面板正文经 portal 画进渲染器建好的容器。
  - 显示规则全在引擎里。警报（崩溃、启动失败）出现时盖住主岛，原来的内容垫在下面，保持 `ALERT_HOLD_MS`（5 秒）后降为「刚刚」。进行中的启动与下载任务按开始先后排，最新的在前；下载任务合成一面，运行中的各局也合成一面、排在主动操作之后（没有运行中的局时是停着的结束态），另有几项时带「+N」。排第一的一组占主岛，第二组画成缩小的副岛，所以下载任务与别的活动同时在时分成一大一小两座岛；最多两座岛，其余只进面板。「刚刚」只在面板里列出、自成一组排在最后，面板关着时存活 `RECENT_TTL_MS`（20 秒），开着时不倒计时；什么都没有时最新的一条「刚刚」占主岛，免得岛整个消失、面板打不开。
  - 动效：内容换面时上下翻页，计时、百分比与速度逐位上下滚动；分岛时轮廓拉长、收颈、断开，合并时搭桥并拢；点开后面板从岛的轮廓里连续长出来，关上时收回岛里。轮廓是逐帧改写的 SVG 路径，不受下文「只动 `transform` 与 `opacity`」的约束。所有会动的量挂在同一个时钟上，全部停稳就挂起帧循环，空闲时不出帧；游戏时长只在整秒请一帧。
  - 交互：点击区是渲染器建的按钮（`aria-haspopup="dialog"`），面板是 `role="dialog"` 的容器，不经 `ui/Popover`。打开时焦点落在面板容器上，与 `ui/Popover` 的 dialog 面板同一条规矩（正文自己定了落点的除外）；按 Esc、在岛与面板之外按下、焦点移出面板时关上（浮层根里从面板点出的确认框、下拉与气泡不算外部），关上时焦点还在面板里就先还给点击区。
- 启动准入（见「实例互斥」的准入规则）：前端先判一遍，后端的 `busy` 兜底。`state/selectors.ts` 的 `launchAdmission` 按后端同一口径给出这个实例此刻被哪条规则挡住：它自己有活动会话时为 null（启动视图先按会话画）；另一局正在加载时为 `loading`；它不隔离、而实例列表里另一个也不隔离的实例正在加载或运行时为 `working_dir`（两者的工作目录都是游戏目录）。隔离读不出（`isolated` 为 null）时不判工作目录；接回的局的实例不在当前列表里（来自别的游戏目录）时跳过它，它的工作目录不会是这个游戏目录。实例列表要到第一条阶段事件之后才重扫，前端的判断有一拍不同步，漏过的由后端报 `busy`，以错误通知出现。启动视图的 `ready` 带着这个结果（`launch/launchView.ts`），启动入口（`launch/useLaunch.ts`）的禁用原因依次为存档正忙、移到其他游戏目录、被别的实例当作基底、依赖的实例正忙、准入规则，失败或已结束的会话视图下的「重新启动」同样受准入挡。损坏实例的「修复并启动」（`repairBlocked`，实例库卡片底栏也读它）与已重扫成损坏的会话视图下的「启动」「重新启动」依次为修不好的原因、挡住补全的锁、准入规则：`requestLaunch` 先判准入再转修复，被挡时点下去只会报准入那句、排不上补全。存档行的「进入」（`pages/instance/model.ts` 的 `enterWorldBlock`）与固定服务器的「加入」及其实例选择（`pages/home/servers.ts` 的 `joinBlock`，准入按 `admissionBlocks` 一次算出全部实例、按值订阅）也看依赖的实例正忙与准入，排在各自原有的原因之后，与启动入口说同一句。`requestLaunch` 被准入挡住时抛同一句文案（`LAUNCH_COPY.admission`），不建会话，不再弹替换确认；以离线方式进单人同样如此，别的局只是在跑时照常启动。修复后自动启动只在这个实例没有活动会话、准入也不挡时才启动，否则只发通知。开机接回不受准入约束，几局都接回、各占一条。
- 同号确认：要用的微软或外置账户正被另一个实例的活动会话用着时，启动前确认一次（`LaunchPrompt` 的 `sharedWith` 是用着这个账户、最早开的那一局），确认后其余检查照做、只跳过这一步。离线账户不确认，以离线方式进单人也不确认（离线令牌只能进单人）；后端不挡。
- 窗口行为按会话（`shell/window-behavior.ts`）：关闭确认写活动会话的局数；「游戏启动后」选了最小化时，每一局（接回的除外）进入运行时各执行一次，记下因哪几局最小化过，局退出就拿掉，都退出了、窗口还最小化着才还原；后台提醒按局，每局进入崩溃或失败各提醒一次。
- 游戏退出与启动失败后的重读：游戏退出时除日志、内容外还失效 `mods:<id>`。退出的实例不隔离时，别的不隔离实例的 `content:` 一起失效：游戏退出时按内存里的状态写回了共用的 `options.txt` 与光影设置，资源页拿旧列表整份写回启用列表会盖掉这一局在游戏里的改动。玩家常常在资源管理器里往 mods 目录放了文件就直接启动，诊断页要拿日志点名的 Mod 对列表，旧列表里没有它，开关与「停用」就出不来；不隔离的实例共用同一个 mods 目录，所以退出的实例不隔离时，别的不隔离实例的 `mods:` 与内存建议（`memory-advice:`）也一起失效。启动报 `version_not_installed`（版本 JSON 在启动器之外被删掉）时重扫实例列表，入口随之换成「修复并启动」，不然列表还当它完好，玩家只能对着通知一遍遍点启动。
- Mod 页的重读：玩家常在启动器开着时往 mods 目录里放 jar 或删文件。实例的 Mod 页按标签挂载，切过来就对 `mods:<id>` 走 `ResourceCache.refresh` 重读一次；窗口回到前台由状态容器的 `onWindowFocus` 使 `mods` 查询失效重读，页面不再挂第二个监听。标签角标与库卡片读的是实例摘要，而摘要的重扫有 30 秒节流（`INSTANCE_RESCAN_MIN_MS`）：列表读回来的数量变了、且与摘要里的数量不符时，补扫一次实例列表，不受节流限制。只在列表数字变化时比对，整合包实例的列表可以少于摘要，常年对不上也不能每重读一次就扫一次。`mods` 查询读回的内容与手上那份相同时沿用旧数组，不换成新数组：Mod 页的乐观开关与改名记录绑在列表的身份上，盘上没变的重读落在启停途中，开关不能闪回，启停回来后也不会按旧文件名调后端。重读失败时列表整个读不出来，不算这些行没了，已选中的行不剪枝，重试成功后还在。
- 外观确认值（`state/appearance.tsx`）：`setAppearance` 先乐观显示，每次写入带一个递增序号。确认值只取序号最新的那次成功：较早的请求晚回来时带回的是更早的后端状态，不盖掉更新的确认（`confirmedSeq`）。成功时只有不再有更新的请求在途，界面才换成确认值，还有在途的由它决定，不提前换掉它的乐观值；更新的请求都已失败时，这次确认就是后端的最新状态，界面要跟上。只有最后发出的那次失败才把界面回滚到确认值，较早的失败不动界面，错误都照样交给调用方。
- 改名：后端改名成功（含带 `renamed_to` 的 `play_records_failed` 与 `world_backups_not_moved`）就在同一次状态更新里迁走全部引用（`migrateRenamed`：会话列表里这个实例的那一条、任务（含任务行详情里的实例名与补全任务的标题）、任务元数据、留着的通知动作、启动的同号确认、登录弹窗里等登录后继续的启动（`login`，意图是启动的那种：弹窗开着时落盘的改名，登录后要启动的是新名字）、`lastRename`），并就地把实例列表、侧栏固定与当前实例里的旧 id 换成新 id，作废改名之前发出的重扫与读取，固定服务器的查询一并失效；之后再读固定、设置与实例列表，这三项读取失败不算改名失败，改名照常返回新 id，另以「无法刷新实例列表」通知。
- 任务的附带记录（入队上下文 `taskMeta`、未读失败）随任务离开任务表或落地交接而清掉，在状态写入的一处收口。
- 资源缓存（`state/resource.ts`）：出错的条目手里还有上一次成功的数据时，重试期间转成 ready 加 refreshing 照常给出它，再失败时 error 里仍带着它；从没成功过的重试时回到 loading。出错的条目没人订阅了（包括订阅者在加载期间就离开、命令式读取失败），延后一个宏任务后丢掉，再有人要时从头请求；同一轮内退订再订阅（组件交接）不重取。`refresh(key)` 是不作废在途请求的后台重读：已有请求在路上时不再发，没有才发。`reload` 会作废在途的那次，初次加载的骨架要从头等，回到前台与切页撞在一起时也多读一遍，所以不是玩家点的重读（切回页面看看盘上变了没有）走 `refresh`，「重试」这类玩家点的走 `reload`。
- 按钮的三种不可用：只传 `disabled` 是原生禁用（离开 Tab 序列）；`disabledReason` 保持可聚焦、悬停与聚焦显示原因；按下后会在聚焦着时变成不可用的（动作进行中、挡住重复触发）用 `disabled` 加 `focusableWhenDisabled`，或 `loading`，以 `aria-disabled` 代替原生禁用，焦点不随原生禁用丢回 body。`Button` 与 `IconButton` 都支持，拦截统一经 `ui/Button.tsx` 的 `softDisabledProps`。`Button` 接受 `ref`（随其余属性落到 `button` 元素上，穿过常驻的提示包裹层）：相邻的控件消失时，调用方靠它把焦点交给这个按钮。`IconButton` 另认调用方自己传的 `aria-disabled`：外观同禁用（变淡、不铺悬停叠层、按下不缩），点击照常交给调用方，用在点了要给说明的入口（侧栏固定满时的图钉，点了弹上限提示）。
- 焦点归还（`ui/focus-return.tsx`）：浮层（弹窗、浮层面板）关闭时把焦点还给打开前的焦点元素。它已不在文档中时（打开它的按钮被关闭这一步换掉了），从最近的、还在文档里的祖先里取第一个可 Tab 的控件；到弹窗或内容区滚动容器这一层就停，落到容器本身，不进浮层根。祖先链要在打开时记下，元素被移除后从它身上走不回文档。叠着的弹窗里不能越过底层弹窗退到内容区滚动容器：它在底层弹窗的圈定之外，焦点会被圈定拉到底层弹窗的第一个控件，也就是头部的「关闭」，再按一下回车就把整个流程关了。
- 浮层面板的初始聚焦（`ui/Popover.tsx`）：面板定位之前是 `visibility: hidden`，浏览器不让隐藏的元素获得焦点，而内容的 layout effect 先于面板自己的定位执行，挂载时就聚焦会落空，焦点留在触发器上，键盘打开的菜单按键全落在触发器上。`autoFocus` 与内容打开时的聚焦（菜单容器、下拉的过滤框、账户切换菜单的当前账户）都在面板变为可见的那次提交里执行；`Popover` 的内容要在打开时聚焦，用 `usePopoverInitialFocus`，不在挂载的 effect 里直接 `focus()`，也不用元素的 `autoFocus`。面板 portal 在浮层根里、排在文档末尾，打开时焦点不进面板的话，Tab 从触发器走到它在文档里的下一个元素，面板一直开着，键盘到不了面板里的控件：内容自带 menu / listbox 的（菜单、下拉、账户切换）按内容自己的键盘模式处理（不带过滤框的下拉焦点留在触发器上，经 `aria-activedescendant` 指向高亮项），其余 dialog 面板（下载快览、筛选条件、换封面、选择加入实例）一律开 `autoFocus`，落在面板容器上：`role` 为 dialog 时 `autoFocus` 不传即为开，新加的面板不会漏掉；内容经 `usePopoverInitialFocus` 已把焦点放进面板时，面板不再把它拽回容器。不落在第一个控件上：第一个控件随内容而变，下载快览有任务时是首行的「取消任务」，一个回车就可能把下载取消了；落在容器上读屏也先念出面板的名称，再按 Tab 才进第一个控件。
- 单选选项块（`RadioTile`）守 2 到 6 个选项的上限；选项来自本机扫描这类运行时数据（默认 Java 列表）时开 `openEnded`，只查下限。
- 通知栈：指针或焦点在栈内时全部暂停计时；指针下方那条被关掉、收不到 pointerleave 时，在卸载后的微任务里按指针最后的位置做命中测试，已不在栈上就恢复计时。文档里存在弹窗层（`data-sk-modal-layer`，含退场中的）或首次启动向导外框（`data-sk-onboarding`）时，通知容器经 `:root:has()` 挪到标题栏下方的左上角（距左 16、距上 120），让过底栏右侧的主按钮、头部的关闭、新建向导的步骤条和资源详情的返回，节点卸载后回右下角；落点只看节点是否在文档里，不走状态容器，所以弹窗要等退场播完才回位。滑入滑出的方向跟着落点：样式表经 `--toast-enter-side` 给方向，通知容器读出后缓存，只在浮层根或外壳根的直接子项增删、弹窗层的 `data-exiting` 变化之后重读（渲染时同步取走观察者已排队的变动记录，不等它的回调），再传给 `Toast`；退场的通知已摘出列表、收不到新属性，方向由 `AnimatePresence` 的 `custom` 给，取的是关闭那一刻的落点。
- 更新控制器（`state/updater/controller.ts`）在检查、下载、安装进行中再发起同一步时按阶段不对报错，不重复调后端。
- 加载态：页面与卡片共用 `lib/loading-gate.ts` 的加载门（延迟出现、至少停留、超过 10 秒追加慢提示）。第二个参数 `round` 标识一轮加载：发现页以请求参数为一轮，加载中换了条件时慢提示与接在它后面的超时按新请求从头计时，骨架不因换请求重新等出现延迟。
- 界面语言：一次运行只用一种语言，入口定下之后不变（`lib/i18n` 的 `activeLanguage`，再定成别的语言会抛错），`<html lang>`、绝对日期的区域与名称排序（`compareText`）都按它。后端给的是生效的语言：用户选过的，或没选过时按 Windows 显示语言推出的（`UiLanguage::from_system_tag`：`zh-TW`、`zh-HK`、`zh-MO` 与带 Hant 的标签为繁体，其余中文为简体，非中文为英文，读不到为简体）。只有已有译文的语言（`domain/ui-language.ts` 的 `TRANSLATED`）才照用，其余由 `textLanguage` 落回简体中文；界面上可选的语言是 `OFFERED_LANGUAGES`，只有一种时不显示语言选项。现在简体中文、英文、繁体中文都已放开。能改语言的地方有两处：「设置 · 常规」的「界面」卡，以及首次启动向导第一步的下拉。语言行的说明按所显示的语言标 `lang`。
- 文案模块按语言分表：`X.zh-CN.ts` 是源表，`X.en-US.ts`、`X.zh-TW.ts` 是译表，只放字符串与只做插值的函数；`X.ts` 经 `lib/i18n` 的 `selectCopy` 选出本次语言的那一份，导出名与源表相同，并放按错误码、状态挑句子的函数。译表用 `satisfies Copy<typeof zh.表名>` 约束成与源表同形。译表的顶层常量不取别的文案模块选出来的字符串：覆盖测试在简体环境里加载英文表，取到的会是中文，这类取值放在选择器或函数里。`lib/bundled-file-copy` 是 `lib/` 里唯一的文案表，造错误时才选表，所以入口提前引到它也不会抛错。
- 不随界面语言变的文字：使用须知与隐私说明的正文只有简体中文，别的语言在页头注明，正文标 `lang="zh-CN"`，繁体界面下照简体的字体显示；游戏日志里落樱写的行、诊断包的 `summary.txt` 与「复制错误信息」复制出的原文是简体；任务的标题、详情与失败原因按写下时的语言存进任务日志，换语言之后旧任务不变。
- 换界面语言：写配置后重新加载整个界面才生效（`state/ui-reload` 的 `reloadUi`），不做运行中切换：文案表在模块求值时就按语言定下了。有下载任务排队或进行中、游戏在加载或运行、启动器更新在下载或安装时不能重新加载（`useUiReloadBlocker`）：任务列表从任务日志恢复，还在进行的会被记成关闭时中断，后端其实还在跑；更新的下载进度与取消按钮只在前端内存里，重新加载后接不回来。
- 原位显示一条错误用 `state/errors` 的 `errorText`，命令返回值里内嵌的错误记录用 `errorRecordText`：简体中文界面是后端原文，其他语言按错误码从 `copy/backend-errors` 的译表取句，`detail` 里的路径、状态码等写进句子；通知正文照旧经 `describeError`。任务失败记录不带 `detail`，所以 `errorRecord` 在记下时就按界面语言写好正文。
- 菜单：写明原因（`disabledReason`）的禁用项键盘也能高亮到，高亮时提示气泡写出原因并经 `aria-describedby` 关联，Enter / Space 不执行；没写原因的禁用项照旧跳过。
- 错误只在最外层统一处理：动作的失败由 `shell/useRunner.ts` 转成通知，渲染错误由外壳和各页面的错误边界接住。

### 动效与布局稳定

界面的原则是数据到达不引起布局位移：位置能预留就预留，预留不了的由让位或形变接住，不出现一帧跳过去的变化。动画只动 `transform` 与 `opacity`，不过渡、不逐帧改 `width`、`height`、`margin`、`padding`、`box-shadow`、`filter`。

**参数只有一份。** 弹簧、补间与成组的进出场参数都在 `lib/motion.ts`，时长与曲线的令牌在 `styles/tokens.css`；`pages/`、`flows/`、`ui/`、`shell/`、`launch/`、`setup/` 里不写字面的时长、弹簧与曲线（守卫 T8）。成组的预设直接展开到 `motion` 元素上：

| 预设 | 用途 |
| --- | --- |
| `pageItem` | 页面一级区块的错开入场（由 `ui/Page` 分配序号，不直接用） |
| `tabPanel` | 标签面板与分区面板的新内容，从导航的那一侧进来 |
| `stepPane` / `stepPaneFade` | 向导换步 |
| `insertItem` / `insertItemFade` | 流内块的增删 |
| `popMark`（`dot` / `glyph` / `tag` / `check` / `reduced`） | 角标、提醒点、计数、标签这类小标记的出没；`check` 是一组互斥格子里选中那一格的勾标，退场缩回 0.6，换格时看得出勾从哪一格收走 |
| `successMark` | 成功的大勾（登录成功、安装完成） |
| `faceSwap`、`lineSwap` / `lineSwapFade` | 同一格里换一枚小控件、同一行换一句文字 |
| `shake`、`nudge` | 否定抖动、原位弹一下 |

**减少动画。** 外观偏好里的「减少动画」经根部的 `MotionConfig` 生效，它只会把位移与缩放改成一步到位，带位移或缩放的退场会先跳一下再淡出。所以凡是带位移或缩放的进出场，组件自己读 `useReducedMotionConfig()`，减少动画时换成只动透明度的那一份（上表里带 `Fade`、`reduced` 的，或 `lib/useInsertItem` 按生效值给出的增删参数）。让位在减少动画时一步到位，抽出布局淡出的退场项会压在当场顶上来的内容上，所以 `ui/Appear` 在减少动画时只撤不进的那一次把撤掉的子项留在布局里淡完再拿掉（见下表）。

减少动画的生效值是三个来源任一开着：「减少动画」、「性能模式」与系统的减少动态效果（`state/appearance.tsx` 的 `effectiveReducedMotion`）。性能模式另经 `<html data-sk-lite>` 由 `styles/tokens.css` 的同名块把卡片与浮层的阴影令牌换成透明的零偏移阴影、把半透明的卡片底换成不透明的表面色，明暗与强调色照常。它与「减少动画」各自保存，开关性能模式不改后者的取值。切换性能模式那一刻同样先挂 `data-sk-instant`，卡片底色不做过渡。

**共用件**（页面与流程直接用，不在各处再写一份）：

| 共用件 | 解决什么 |
| --- | --- |
| `lib/reflow` 的 `useReflow(spring?)` / `observeReflow` | 兄弟让位：容器的直接子项里有一个变高变矮、增删或换序时，其余子项从旧位置沿弹簧滑到新位置。它观察 DOM 尺寸与子节点增删，不依赖哪个组件重渲染，数据在子组件内部晚到也接得住。`ui/Page`、`ui/Bento` 与 `ui/RadioTile` 的 `openEnded` 组已经自带，调用方不要再挂 |
| `ui/Card` 的 `reflowEdge` | 卡片外框跟着卡内的让位走：卡片高度变了，底色、描边与阴影所在的外框层以上沿为原点，从旧高度沿 `settle` 弹簧缩放到新高度，与卡内 `useReflow` 的让位同一帧起步，四角的圆角逐帧按缩放反向校正；宽度变化与减少动画时一步到位。不开时外框一步到位，卡片变矮时末行先画到卡片外面。只给最下面一块只会被挤开、自己不变高的卡片开（设置页卡头下面的 `RowFlow`），不与 `onClick`、`selected`、`clip` 同用 |
| `ui/Loadable` | 加载门（`lib/loading-gate`）三种状态的画法：等待期骨架不可见地占位，超过才淡入；内容到达时交叉淡化。可选的 `busyLabel` 在加载期间向读屏播报。放进段落这类只收短语内容的地方时传 `as="span"`，根与骨架、内容两层都换成 span，交叉淡化照旧；这时要由 `className` 把根排成网格这类让两层成为块级盒子的布局（实例库页头的副标题用网格把两层叠在同一格）：根只排成块的话两层仍在行内，`popLayout` 量到的宽高是 `auto`，退场的那一层抽不出布局，与进来的那一层并排挤在一行里 |
| `ui/Appear` | 条件出现的块：出现时淡入并落到位，消失时抽出布局原地淡出（减少动画时只撤不进的那一次留在布局里淡完，见下）。`enterDelay` 让入场晚起步：还没开始入场的子项画出第一帧之后再等这么多秒，透明度与缩放一起晚，它出现的地方还有内容正在让开时，等让开了再淡入，不半透明地叠在上面。`exitTransition` 让这一次撤掉的子项改用别的退场过渡：同一次变化里后面的内容已经整批换上、排到了它的位置上时传 `fade.none`，不在新内容上原地淡出；撤掉的子项还按撤掉之前那次渲染的属性画，这条过渡经 `AnimatePresence` 的 `custom` 递给它。`exitInLayout` 让撤掉的子项留在布局里淡完再拿掉，不按 `popLayout` 抽出布局：要穿过这一格的兄弟让位等它拿掉那一刻才起步，不从淡出中的它上面压过去；减少动画时同样留在布局里，只淡出、不缩放，淡完即拿掉；退场途中被拉回时这一格一直没让出去，入场不再带 `enterDelay`，从当前的值直接回到位。抽不抽出布局在开始退场那一刻定下，中途改它只管之后撤掉的子项。减少动画时不开 `exitInLayout` 也这样退场，只要撤掉的那次渲染里没有新子项进来：让位在那里一步到位，抽出布局的话下方内容同一帧顶上来，退场项从接近不透明开始压在上面淡完；留在布局里时下方内容等它拿掉那一刻一步到位。同一次有子项进来（换一块内容、提示换成错误）照常抽出布局，新旧在原处交叉淡化，不上下叠着占两份高度。有子项进来的渲染一律按 `popLayout`：`AnimatePresence` 只在 `popLayout` 下把量尺寸的 `ref` 递给子项，`motion.div` 的 ref 回调只在挂上时调一次，在 `sync` 下挂上的子项之后抽不出布局；只撤不进的渲染里没有子项挂上。这次退场按哪种方式走，与 `exitTransition` 一起经 `custom` 递给撤掉的子项，被拉回时带不带 `enterDelay` 只认开始退场那次的决定。`enterStart` 定入场（连同 `enterDelay`）从哪一刻起算：默认 `painted` 是画出第一帧之后；`commit` 是插进来的那次提交，与传 `morph` 的让位同一个时钟，要等这种让位让开、按它的弹簧算延迟时用（新建实例底栏的「上一步」同时开着这两项），代价是不带够长的延迟时长提交会吃掉淡入的开头 |
| `ui/LabelSlot` | 会换的文案按最宽的候选定宽，换字不改宽度 |
| `lib/useMounted` | 区分「挂载时就在」（跟着所在页面入场，自己不播）与「之后才出现」（播入场） |
| `lib/usePaintedOnce` | 自己播入场的内容先停在起点，画出第一帧之后才换成目标：入场在挂载那次提交里就建的话，framer-motion 从建的那一刻计时，一整块新内容挂上的那一帧又可能很长，第一帧画出来时入场已走掉一截。自己播入场时在用的有：`Loadable` 的内容层、`Appear` 的子项（条件出现的块，`Field` 的提示与错误也经它出没）、列表行（`ListRow`，逐行入场的与整批换上的都是）、下载快览的行与从空态换上来的列表层（同一刻挂上的行跟着整层，不再各播一遍）、状态岛面板里的行、首次启动向导的换步窗格与接回的文件夹行；`TabPanel` 只在不归页面管、自己播入场的第一次挂载时用。换标签不等画：旧面板按 `key` 硬换、同一帧撤下，没有退场，新面板停在起点等一帧的话，那一帧画出来的是空白的内容区。`Loadable` 的骨架层也用它，淡出等这一帧画出来再起步，与内容层的淡入同一刻开始 |
| `lib/progress-display`、`ui/SmoothPercent` | 下载类进度的统一节拍：速度文字与累计量按固定间隔刷新，百分数与进度条走同一条平滑，任务完成后先推满、停一拍再退场 |
| `lib/slide` | 不经 framer-motion 的弹簧位移与一次性进出场，由 Web Animations 在合成线程上播 |
| `lib/scroll-hold` | 外壳在换标签、换分区之后托住页面高度，新内容较短时滚动不被夹回 |

两件事只有一种写法：视觉隐藏（只给读屏、不占位）只用全局类 `sk-sr-only`，不在模块样式里各写一份；加载说明的读屏播报只用 `Loadable` 的 `busyLabel`，不在旁边另挂 `role="status"` 节点。

按候选文案留宽：按钮文案、状态词这类单行短文案用 `LabelSlot`，不垫隐形的整颗按钮。换文案时图标也跟着换的按钮（新建实例的主按钮）让前置图标位常驻，在样式表里按图标位的 `data-glyph` 控制显隐，宽度由图标位加 LabelSlot 撑出。LabelSlot 的候选是不可见的真实文字，按最宽的一条撑开、不收缩，只收字符串，换文案时只切显隐；用不上它的几处各自叠了不可见的占宽层：`Select` 的 `reserveWidth` 把候选画在伪元素上，因为触发器给了宽度时当前文字要能缩短出省略号，候选也不该进触发器的文字内容；实例设置页补全、重装加载器按钮的文案（`SwapLabel`）同样画在伪元素上，不进按钮的文字内容；启动胶囊换行时新旧两行要上下交接，下载浮窗的状态列带着逐帧走的百分数，这几处把候选文字叠在同一格。首次启动向导（`flows/onboarding`）的主按钮同样不垫：「下一步」与「开始使用」差一枚后置箭头，宽度差在图标上，LabelSlot 只管文字，所以「开始使用」与箭头在按钮的文字位里排成一行撑出宽度，箭头常驻、在样式表里按按钮的 `data-face` 控制显隐，两条文案各一层交叉淡化。

让位的几条边界：

- 能预留就不要靠让位。让位只接「被挤开的兄弟」，变高的那一块自己是瞬间变高的，新出现的内容要自己淡入。
- 从静止起步的让位先停在起点，等新排布画出来再计时：增删引起的隔两帧、尺寸变化引起的隔一帧再播。提交发生在某一帧的动画帧回调里时，新排布就在这一帧画出，增删引起的让位也只等一帧：挂上等待时容器的尺寸观察撤下重挂，在这一帧的渲染步骤里报到，把还没经过回调的等待改成一帧（容器没有尺寸时报不出来，仍等两帧）。一次提交要画一整片新内容时那一帧很长，从提交就计时的话弹簧开头一截没上屏就过去了，第一步跳一大截。途中再被挤的让位（被顶替的那段已在播，刚开播、速度还是 0 的也算）分两截：旧轨迹不停，停下等就是在动的东西顿一下，接着走的这一截起步时刻钉在文档时间轴上读旧轨迹的那一刻（`document.timeline.currentTime`：旧轨迹走了多久就是相对它读的，它在帧与帧之间停在上一帧的帧时间上，比 `performance.now()` 早）；这一趟的新位移原样留着、不先走，与从静止起步的一样等新排布画出来（等几帧、少等一帧的校正同上），到期时与同一批从静止起步的在同一个回调里，按那一刻的位置与速度换成整段。有要换成整段的那一批整批钉同一个起步时刻（这一帧的时间轴时间）：换上的整段不能等引擎定，定在下一帧的话接着走的旧轨迹在那一帧停住；只钉它又不行，同一批里没钉的（只在主线程上播的叠加模式）要晚一帧才定，里外两层错开一帧。只有从静止起步的一批照常交给引擎定。各容器的等待挂在 `lib/reflow` 的同一个等待队列上，同一帧到期的在同一个回调里开播（`tick`），别的模块要与让位同一帧起步的动画也挂进来。卡片外框（`ui/Card` 的 `reflowEdge`）只在尺寸观察里起步：从静止起步时用 `holdUntilPainted` 挂进去，与卡内从静止起步的让位在同一个回调里开播；途中再变时照上面分两截，`playContinuing` 让旧轨迹接着走（起步时刻钉在文档时间轴此刻，这次的高度差原样留着），`startWhenPainted` 挂进队列，到期在同一个回调里拿到这一批钉的时刻、换成整段，与卡内的行同一刻起步。`holdUntilPainted` 与 `startWhenPainted` 照传入的帧数等，没有上面少等一帧的校正。任务页换组行的飞行用 `followReflow` 跟着新行所在分组这一趟的让位起步：分组这一趟的新位移还在队列里等（从静止起步，或途中再被挤、留着位移的那一截在走），飞行就当场暂停、挂进它的那一项等待，到期在同一个回调里开播（那一项改成只等一帧时一起少等，那一批钉了起步时刻时也钉同一刻）；分组刚在这一帧的回调里开播或换成整段、时钟还没走，飞行建好就播，那一批钉了时刻的钉同一刻；分组没有让位、或它的让位早已在走（这一趟没挪动它），飞行按从静止起步排队。传 `morph` 的（与 framer-motion 的布局形变同拍：浮层与弹窗的外框、启动胶囊）不等，起步时刻钉在让位建好的那一刻（这一趟读到的 `performance.now()`，同一趟的几段钉同一刻）：增删引起的让位报在提交后的微任务里，当场钉下，与形变同拍；尺寸变化引起的让位要到提交之后那一帧的渲染步骤才报，要在形变起步时当场补跑才同拍：调 `useReflow` 返回值的 `sync(startedAt)`（或 `syncReflow(容器, startedAt)`），形变节点交来自己的起步时刻，这一趟就钉在它上面。启动胶囊的 `onMorphStart` 在它的 `onLayoutAnimationStart` 里调，交的是 framer-motion 冲刷布局时写下的帧时间 `frameData.timestamp`（形变的 `startTime` 就取它），所在动作行把 `sync` 直接交给它；不交时刻时钉在补跑这一刻的 `performance.now()`，比形变晚零点几到几毫秒，整段跟着落后这么多。没接补跑的仍比形变晚一帧以上。传 `morph` 还有一种用法是借它的时钟：新建实例底栏传 `morph`，是因为增删引起的让位把起步时刻钉在提交后的微任务里，framer-motion 的入场也从提交后建动画的那一刻计时（`Appear` 的 `enterStart="commit"`，不等首帧画出；建好到解析隔了 40 ms 以上时改从解析那一帧起，只会更晚），可以用入场的 `delay` 在同一个时钟上排先后（「上一步」等「取消」让开它那一格再淡入；退场途中被拉回时不带这段延迟，从当前值直接回到 1：这一格一直留在布局里，「取消」没动过，没有要等的）；`settle` 要等新排布画出来才起步，落后量随提交长度变。
- 「新出现的内容要自己淡入」的例外：传 `morph` 的容器长高 Δh、新插入的项开了新的一行（顶边低于原有各项）时，它们沿 `morph` 跟着外框下沿下来，不先在终点被还没跟上的下沿裁掉半截；起点不高于原有最低一项的下沿，补的位移也不超过 Δh，不从上一行的位置出发压在上一行上。紧贴着上一项的（列表末尾追加一行）就地淡入，由长高的外框下沿逐步露出，所以外框要裁切内容（浮层的外框与主体都裁切）。`settle` 的容器（页面、没开 `reflowEdge` 的卡片）下沿一步到位；开了 `reflowEdge` 的卡片外框下沿跟着让位走，从旧高度沿 `settle` 弹簧缩放到新高度，与卡内的让位同一帧起步。两种容器里新的一行照旧就地淡入，不跟着下沿下来，所以 `reflowEdge` 只给最下面一块只会被挤开、自己不变高的卡片开。
- 子项不超过 40 个时被挤动的都滑；超过 40 个时只有起点或终点落在可见范围附近的才滑，每趟至多 40 个，其余直接到位；超过 400 个整趟不读位置。一批变化不该滑时（键入过滤、整批换数据），在同一次渲染里给容器打上 `data-reflow-paused`（`REFLOW_PAUSED_ATTR`），之后任何时刻去掉。
- 容器的直接子项是 `display: contents` 的包裹层（每个带提示的按钮外面都有一层）时，让位越过它移动里面的元素。
- 容器宽度或窗口尺寸变化、减少动画时不动。容器自己按内容定宽并整体右对齐、或靠外边距贴底与居中的，不要挂让位；一组元素跟着其中一个伸缩一起平移用 `LayoutGroup` 加 `layout="position"`（标题栏右侧一组是这样做的）。

退场中的节点还在 DOM 里。`Appear` 的包裹层、列表行、`Loadable` 退回加载时的旧内容层在退场期间带 `inert`：按选择器找行、找块的代码与测试写 `:not([inert])`。`ui/Modal` 的弹窗层退场一开始整层带 `inert`（随父级退场时也一样），指针、键盘与读屏都到不了退场中的面板，焦点当场归还；叠着的确认框与底层弹窗一起关掉时，确认框的归还点不再往外落，留给底层弹窗自己的归还（`ui/focus-return.tsx`）。入场还停在起点、等着第一帧画出来时就被撤掉的，退场目标就是它停着的起点时不播退场，马上移除：framer-motion 认出值已在目标上、又没有动画在走，不建退场，它本来也看不见。`Appear` 子项、`Loadable` 内容层、逐行入场的列表行、下载快览的行与列表层、首次启动向导接回的文件夹行都是这样；停着的起点与退场目标差在缩放或位移上的照建一段退场，透明地播完才移除：整批换上只淡入的列表行（之后不是整批换掉时被撤，退场要缩一点）、向导往同一个方向接着换步时还停着的那一步（退场在另一侧）。减少动画时这几处的退场只剩透明度，同样马上移除。`AnimatePresence mode="popLayout"` 的直接子项是函数组件时，要把 `ref` 接住并挂到根元素上，否则退场项不会被抽出布局。包住一片子树的 `AnimatePresence` 不要写 `initial={false}`：它会让子树里之后才挂载的元素也永远跳过入场，要跳过首屏的入场就在那个元素自己身上判断（`useMounted`）。

**首帧按记下的形状。** 有几处形状要等异步数据才知道，首帧又没法照真实尺寸预留（如实例库有没有修复横幅）。上次读完时的形状记在配置的顶层键 `ui_shape`（`repair_banner`；另保留 `recent_cards` 字段兼容既有配置格式与界面形状命令），启动时与外观偏好并行读出，经 `state/ui-shape` 的 `UiShapeProvider` 往下发，首帧照它占位，读完后的出入由 `Appear` 与让位接住；占位与真实内容用同一个 key、同一个外框，数据到了只换里面。页面只在数据落定（读完、没出错）时 `report`：与已写下的相同不写，变化攒 1 秒合并成一次写入，写不进去只记诊断日志、不弹通知，下次形状变化再写。它是丢了能再记一次的缓存，不加数据格式号，旧版本把它当未知顶层键原样保留。

**弹窗与浮层。** `ui/Modal` 与 `ui/Popover` 的外框可以随内容形变，由调用方传 `layoutKey` 打开：只有它变了才量布局、才形变，进度回调、倒计时、逐字输入这类高频重渲染不会触发测量。同一个弹窗开着时换成另一件事，换 `requestKey`，不要换组件的 `key`。确认框还是同一件事、只是内容晚到（点了马上开框，要等的数据到了再填）时，用外壳 `openConfirm` 交回的句柄 `update` 原地换内容，不要再发一次 `confirm`：那会按顶替处理，重做聚焦、标题与正文淡入。`ConfirmDialog` 自带 `LayoutGroup`，正文里自己换外形的块（数据在子组件里晚到、确认框这一层不重渲染）挂 `layout`，以自己的外形作 `layoutDependency`，经布局组带着面板一起形变（删除实例的正文是这样做的）。作用于整个弹窗内容的动作（截图窗口的「选择」）经 `ui/Modal` 的 `headActions` 放在标题行右侧、关闭按钮左边，用 `sm` 档按钮。

**页面入场。** `ui/Page` 给一级区块分配入场序号并错开入场；`EntranceBoundary` 让一棵子树不参加编号；空的 `Appear` 与空的横幅槽不占序号。等过加载才挂上的内容由 `Loadable` 整层淡入，里面的区块不再各自入场。带导航锚点（`NAV_ANCHOR_ATTR`）的页面在 `replace` 时由外壳把锚点滚回视口并托住页面高度。

### 整合包就地更新

记着平台（Modrinth、CurseForge）来源的整合包实例，在实例概览的整合包卡上检查新版本、看差异摘要后更新、看更新记录、回到上一版；本地文件导入、认不出平台来源的整合包实例只显示来源与「不检查更新」那一行。前端的 IPC 封装在 `ipc/modpack-sync.ts`，枚举取值在那里校验，认不出就抛错，后端把这一版不认识的落盘取值报成 `unknown`，`unknown` 是合法取值。

- 查询（`state/queries/modpack.ts`，页面从这里引入类型）：`modpack-sync-status:<id>`（跟随级别、整合包记录、备份占用、未完成的操作、整合包带来的 Mod）、`modpack-versions:<id>`（版本表，打开版本下拉或点「检查更新」时才订阅）、`modpack-plan:<id>:<版本 id>:<选择>`（更新计划，每次挂上先丢掉旧结果；计划命令占着实例的「改动中」，换了 key、重取或卸载时还在算就取消）、`modpack-history:<id>`（更新记录）、`modpack-adoptable:<id>`（可改用整合包版本的配置，更新记录弹窗开着时订阅，任务落地时与更新记录一起失效）。新版本检查沿用 `modpack-update:<id>`（`queries/modpack-follow.ts`），它要先读到状态：跟随级别为「不跟随」时打开页面不发，卡上点「检查更新」照查；每次检查取完都让状态失效，卡才读得到检查顺带记下的撤下与内容被改的信号。回到上一版的预览不另设命令，由状态、版本表与更新记录推出（`rollbackPreview`）。这些前缀与别的按实例划分的数据一样，在 id 落到新实例上、换游戏目录时丢掉（`store.ts` 的 `INSTANCE_SCOPED_RESOURCES`、`GAME_DIR_SCOPED_RESOURCES`）；Mod 页改动 Mod 后（`modsChanged`）状态跟着失效。
- 任务：更新、回到上一版、处理上次中断的操作与改用整合包的配置是四条任务命令（`update_modpack`、`rollback_modpack`、`finish_modpack_update`、`adopt_modpack_files`），复用 `modpack` 类别，不加任务类别。入队上下文另立一种（`TaskMeta` 的 `modpack_update`），不当成新建：不生占位实例，实例页也不换成安装视图；它的 `op` 与界面的说法同一个方向（`modpackTaskOp`，改用配置另记 `adopt`），完成通知据此选标题，重启后从任务日志恢复的按命令与参数（`mode`、`pendingKind`）推出（`metaFromSpec`），改名时随实例迁移。界面上算更新、回滚、恢复配置还是只说在处理只经 `state/tasks.ts` 的 `modpackTaskOp` 判断（改用配置算更新；收尾按参数 `pendingKind` 记下的中断种类定方向，见 `finishModpackOp`：中断的是更新时 `complete` 算更新、`revert` 算回滚，中断的是回滚时反过来，中断的是改用配置时 `complete` 算更新、`revert` 算恢复配置 `adopt_revert`，种类为 `unknown` 时两个方向都算 `resolve`，界面写「正在处理整合包」一类、不分方向），启动入口、侧栏、主页最近卡、实例页头图、资源库卡片与取消确认都按它换说法；取消确认的取消键另看任务会不会下载（`modpackTaskDownloads`）：只有就地更新与改用配置写「继续下载」，回滚与收尾的两个方向只放回或挪动本机文件，写「不取消」；改用配置只在 `TaskMeta` 里另记 `op: "adopt"`，落地通知据此换标题；处理一次中断的改用配置（整合包卡把 `pending.kind` 交给 `finishModpackUpdate`，它随 `mode` 一起记进任务参数 `pendingKind`，重启后恢复的任务据此认出）时，继续完成同样记 `adopt`，回到中断前的版本记 `adopt_revert`，任务行都用改用配置的说法与只写一版的详情，通知不说成更新或回滚；较早写入任务日志、参数里没有 `pendingKind` 的按 `mode` 推。同一实例同时只排一个（去重键 `modpack_sync|<实例名小写>`）。四条都在 `INSTANCE_TASK_COMMANDS` 里：期间实例借「安装中」的占用，与这个实例上的别的任务互斥，连同基底一起占住（`BASE_HOLDING_COMMANDS`），基底的占用在第一条步骤事件到时重扫；成功后与补全一样留在 landing 里，落地重扫回来之前照旧按安装中派生。更新、回滚、继续完成与回到中断前的版本的按钮共用 `pages/instance/ops.tsx` 的 `modpackUpdateReason`（锁与补全相同，损坏的实例先修复）。
- 落地：完成通知标题固定（「整合包已更新」「整合包已回滚」「已改用整合包的配置」「已回到改用整合包的配置之前」，不知道中断种类的收尾为「已处理中断的整合包操作」），正文的版本号先过滤，有没处理的文件时接一句；「查看」带路由的 `open: "modpack-history"` 跳到整合包卡的更新记录，页面接手后 `replace` 去掉它。失败与取消走通用路径，另让状态与更新记录失效（中途停下会留下未完成的状态）。计划已变、补账取不到、有未完成的操作这类码原样重试必然同样失败，在 `REPEATS_ON_RETRY_CODES` 里，重试置灰。状态层要写的「版本未知」等几句在 `copy/modpack-sync.ts`，整合包卡与弹窗的文案表引用其中的「版本未知」。
- 界面：概览在统计卡与下方网格之间插入 `pages/instance/modpack/ModpackSection`。平台整合包（Modrinth、CurseForge）由它持有选中的目标版本与差异摘要、更新记录、回到上一版三个弹窗的开关，卡与弹窗只经属性往来（`modpack/types.ts`）；弹窗一直挂着、只切 `open`，退场画完才收起，差异摘要每次打开从头挂载、卸载时取消还在算的计划。记录里点「回到上一版」先关记录再开回滚确认，两层弹窗不叠着；「改用整合包的配置」同样先关记录，再开 `AdoptModal`：列出可改用的配置，默认一个不勾，勾了的以 `paths` 入队，确认键与「回到上一版」用同一个原因。差异摘要里玩家改过、要保留的配置（计划的 `soft_kept`）单列成可勾选的一节，勾了的进 `adopt_pack`，确认时按新选择重算计划；重算后这些落点进了 `player_replaced`，仍留在这一节里显示为勾着，不挪到「换回整合包版本的文件」。卡上、记录里的「回到上一版」与回滚确认用同一个原因（`card-model.ts` 的 `updateBlockReason`：实例的锁、上次的操作未完成、关了版本隔离），回滚确认自己再等状态读到。本地文件导入的只画不检查更新的卡，不取状态、不挂弹窗；区块挂上时（实例此刻能写设置，即 `settingsReason` 为空时）调一次 `identify_modpack_origin`，认出来后重读实例列表，区块随之换成平台整合包的那张卡，出错按动作失败通知。路由带 `open: "modpack-history"` 时实例页不论路由里的标签先按概览画，区块打开记录后交回，页面 `replace` 成不带它的概览路由；实例已不是 Modrinth 整合包时概览直接去掉它。概览上 Mod 预览卡的「全部更新」与 Mod 页一样按整合包记录先标好行，预览里写其中几个来自整合包。
- 第三方文字：整合包名、版本号、版本名、文件名、路径、Mod 标题都是作者写的，显示前一律经 `domain/third-party-text.ts`：先规整（NFKC，遮字用的全角「＊」不折，后端已遮的字样照原样显示；常用的中文全角标点（逗号、冒号、分号、叹号、问号与括号）除文件名、路径与版本号外也不折，后端整段隐藏掉的换成当前语言的说法；去掉控制、零宽与双向控制字符），微软登录地址与带登录上下文的登录代码整段隐藏，冒充本产品、微软、Mojang 与官方渠道的字样逐字隐去并标「作者写的名称」（说明与更新日志标「作者写的说明」），后端先遮好的（自托管整合包的文字）按连续两个以上的「＊」认出，同样标上，提到系统命令的加警告标记，最后按码点限长。判定用的中文词简体、繁体各列一份，与后端 `pack_signed/subscribe.rs` 的词表保持一致。只要纯文字的地方（任务标题、通知正文、下拉选项）用 `thirdPartyPlain`，界面上用 `pages/shared/ThirdPartyText`，不提供复制。
- 文案守卫：整合包卡与弹窗的文案、第三方文字的说法不写「已过审」「已验证」「安全」「审核通过」（`copy/copy-lint.test.ts` 里限定这几处文件的一条用例）；「安全」在设置、账户与更新器里有正当用法，不进全站的禁用词表。

## 磁盘布局

### 数据目录

可执行文件所在目录可写时使用该目录（便携模式），否则使用 `%LOCALAPPDATA%\Petalfall`。debug 构建一律不走便携模式。

写入探针失败不等于数据不在这里：杀软锁文件、受控文件夹、磁盘写满、外接盘只读都只说明这一次写不进去，这时换目录，用户看到的是全新的启动器和首次向导，下次探针通过又翻回来。所以探针失败时看目录里有没有读得进来的 `config.json`：有就短暂重试（总等待 600 ms），写通了照常便携，仍写不进去也不换数据根，原因记进 `DataDirResolution::write_failure`，经启动提示 `data_dir_unwritable` 告诉用户；没有就和以前一样立刻回落。`config.json` 读不进来（读取失败、不是合法 JSON）时不算有，走回落，两个原因一起记进 `fallback_reason`：坏配置要先改名留存才能按默认配置启动，这个目录改不了名，留下来启动就终止了，没有窗口，日志也写不进去。类型对不上的合法 JSON 这里认不出来，它要核心的配置结构才认得，撞上目录写不进去时仍然终止。

建得了文件、删不掉的目录，启动器与安装引导程序的结论不同，这是有意留下的。启动器的 `probe_writable`（`crates/petalfall-base/src/fs.rs`）写进探针就判可写，删探针失败只记一条 debug 日志，留下的空文件下次探针照样覆盖再删；引导程序的数据关探针（`app/src-tauri-setup/src/datamark.rs` 的 `probe_data_root`）照它的判据写，结论相同。引导程序选目录、发起安装前的复核与安装失败后的诊断更严（`app/src-tauri-setup/src/target.rs` 的 `probe_file` 与 `probe_write`）：先在最近的已存在目录里建一层临时子目录、往里写文件再整个删掉，目标目录已在时还要在这一层建一个临时文件再删掉，建不了或删不掉都判写不进，拒绝安装。安装要把 exe 写在这一层，卸载要把这一层的文件删干净，删不掉的目录装上了也卸不干净，所以在装之前就拦下。启动器若也改严：这种目录里已有读得进来的 `config.json` 时数据根不变，但每次启动都报 `data_dir_unwritable`，而这个目录其实写得进；还没有 `config.json` 时落到 `%LOCALAPPDATA%\Petalfall`，用户看到的是全新的启动器；数据关探针也得一起改。所以两边不统一。差别只落在不经安装程序、手动拷进这种目录的便携副本上，它仍被选作便携数据根；更早的安装包只在下面建子目录试写，拦不住只有这一层删不掉的目录，用它装进这种目录的安装也一样。

| 路径 | 内容 |
| --- | --- |
| `config.json` | 全局配置 |
| `config.json.broken-<本地时间>` | 解析失败的配置原样留存（见「启动提示」） |
| `data-format.json` | 数据格式号的记号：打开过这份数据的落樱里最大的号（见下文「数据格式号」）。号为 1 的版本不写它，只有号更高的版本打开过这里才会出现；启动器读配置之前先核对它。卸载时勾了「删除应用程序数据」，它与 `config.json` 一起删 |
| `credentials.bin` | 账户令牌，DPAPI 加密 |
| `credentials.bin.broken-<本地时间>` | 解不开的凭据库原样留存（见「启动提示」）；回到原来的机器与 Windows 用户下改回 `credentials.bin` 即可恢复 |
| `offline_accounts.json` | 离线账户 |
| `tasks.json` | 前端任务表 |
| `playtime.json` | 游玩时长，按游戏目录分开记（格式版本 2，旧版读到时归到第一次读到它时的当前游戏目录，没改写成也不随之后切换的游戏目录走）；实例改名、删除时只改当前游戏目录下的记录。记录没跟上时命令报 `play_records_failed`，改动留在进程内待补，之后读写时补上；启动器正常退出时、立即安装更新拉起安装程序之前也各补写一次。文件读得出、替换不了时，只读调用（实例列表、游玩统计）照常给出补上改动后的结果，落盘留到下一次；写入调用照实报错。文件读不懂（解析失败、格式版本比本版本新）时，实例列表照常返回：每个实例带 `play_error`，`playtime_min` 为 null，上次游玩同样为 null；`play_stats` 与写入调用照实报错。新建实例、导入整合包与从其他启动器导入在实例目录建成后清掉当前游戏目录下同名的残留记录（属于在启动器之外被删掉的旧实例），撞名时不动现有实例的记录 |
| `java-probe-cache.json` | Java 识别缓存，按可执行文件指纹记录识别结果与识别失败的原因（`exec` / `timeout` / `parse`）。全量探测时，指纹没变、失败不到 10 分钟的候选不再拉起 JVM；单个识别（启动取 Java、添加 Java）不看失败记录。运行时文件是否齐全不进缓存，每次现查 |
| `window-state.json` | 主窗口记下的大小、位置与是否最大化（自带格式版本 1）。只有外壳的 `window_state.rs` 读写：窗口停止变化 1 秒后写一次、退出时再补一次，启动时在窗口显示之前读它摆回去；读不出或内容不对按首次启动处理，不拦启动 |
| `running-game.json` | 接回游戏的记录（格式版本 `RECORD_FORMAT`，现为 1），装其中一局，只开一局时只写这里，内容与只认这一个文件的版本逐字节相同：认进程用的 pid、创建时刻与映像路径，以及接着记账要用的实例、启动时的游戏目录、会话日志与账户。图形界面在游戏进程起来后原子写下（`commands/launch.rs`），写这里还是 `running-games/` 在会话表的锁里定（`claim_record_slot`）：这里没被别的局占着、也没被钉住时写这里，否则写 `running-games/`；每局收尾记账做完再删它自己那一份（凭写入时交回的 `RecordFile`）。启动器启动时在后台读这里与 `running-games/` 的全部记录（`reattach_in_background`，`load_running_records`），逐份处理：进程对得上就接回，已不在或对不上就删掉那一份；对得上却没接回的（实例占不住、接回出错）留着下次再试；这里那份留在原处时（没接回，读不了，或读不出又没能改名留存）钉住旧位置（`pin_legacy_record`），本次运行期间的新局一律写 `running-games/`，不把它盖掉。命令行不读也不写 |
| `running-game.broken.json` | `running-game.json` 读不出（坏 JSON、缺字段、认不得的格式版本）时改名留下的现场，不删也不重试，再有读不出的就覆盖这一份；这次启动经 `running_game` 交给前端提示 |
| `running-games/` | 多出来的接回记录：旧位置被别的局占着或被钉住时才写，每局一份 `<pid>-<created>.json`（进程的 pid 与创建时刻，十进制），与 `running-game.json` 同一个类型、同一个格式版本；平常只开一局时没有这个目录。开机时与旧位置一起读：只认名字形如 `<数字>-<数字>.json` 的文件，原子写留下的临时文件与改过名的坏记录都不读；同一进程（pid 与创建时刻都相同）的记录只留先读到的一份，旧位置在前、目录里按文件名升序，后到的那份删掉。读不出的就地改名成 `<pid>-<created>.broken.json`，按修改时间只留最近 5 份（`BROKEN_RECORDS_KEPT`），其余删掉，这次启动同样经 `running_game` 交给前端提示；目录列不出来时原样留着，下次再试。目录名 `running-games` 与这两种文件名是跨版本的约定，发出后每一版都照读，不改。只认旧位置的早期版本不看这个目录，读写旧位置的规则又没变，所以不加数据格式号 |
| `runtime/<主版本>/` | 托管 Java 运行时 |
| `runtime-update/` | 托管 Java 运行时换新版本时的暂存：`<主版本>/` 是下载中或等着替换的新版本，`<主版本>.old-<Unix 毫秒>/` 是换下来、还没删掉的旧版本，当时没删成的在下次更新同一主版本时删掉。不放在 `runtime/` 下：那里被当作运行时来源扫描，这里的不能被启动挑中 |
| `authlib-injector/authlib-injector-<构建号>.jar` | 第三方验证服务器账户启动时注入的 javaagent。每次用这类账户启动都先查最新构建，本地没有这个构建或校验不过就下到这里；每个构建一个文件、不覆盖旧的，另一局游戏可能正占着旧的那份；查不到最新构建、新版下载不了或校验不过时，沿用本地最新的一份并在启动日志里记一条提醒，一份都没有才启动失败。本地已有时，查最新构建的每个地址只等 5 秒 |
| `logs/<unix 秒>.log` | 启动器日志，每次启动一个文件，只保留最近 10 份（含本次，`logging.rs` 的 `KEEP_SESSIONS`）：开新的一份之前按文件名删掉最老的，删不掉不拦启动 |
| `cache/` | 缓存。`modpacks/<平台>-<版本 id>-<8 位十六进制随机后缀>/` 是平台整合包的下载缓存，每次导入一个（同一版本同时导入两次时，先结束的一路不能删掉另一路手里的包），导入结束或下载失败即删。导入没成（准备或落盘哪一步失败、取消、调用方放弃）时，下好的包先挪进 `modpacks/<平台>-<版本 id>-retry/` 再删目录；下一次导入同一个版本时原子地挪回新目录，下载引擎按平台给的大小与哈希核对，对得上就不再下载（链接带的哈希前缀对不上的不留；到下载这一步时已经取消就不取，取回后下载被取消就放回去）。整合包导入（平台与本地文件）与首次订阅服务器整合包走到下载远程文件之后没成（失败、取消，或 future 被丢弃后由命令层清理）时，删实例目录之前先把已经下好、清单声明了校验值的文件挪进 `modpacks/files-<8 位十六进制随机后缀>-retry/`，按校验值起名（`sha1-<十六进制>` 或 `sha256-<十六进制>`；没声明校验值的不留，落点被覆盖文件盖住的导入时本来就不下载）；下一次导入或订阅时，清单里声明了同一个校验值的文件先从各个这类重试位挪回落点，不论是不是同一个整合包、同一个版本，再照常交给下载一步按声明的大小与校验值核对，对得上的不再下载，对不上的重下（`pack_retry.rs`）。缓存与游戏目录不在同一个卷上时这类重试位改放游戏目录的元数据区（见下文游戏目录一节）。进程被杀或取消宽限期满留下的目录与没人来取的重试位按七天清掉（修改时间比七天老的算残留，认领暂存位不动），不另设占用上限：落樱启动时在后台清一次（`Petalfall::sweep_pack_caches`，外壳的 `sweep_pack_caches_in_background` 调，连同当前与设置里登记的其他游戏目录元数据区里的那一处，清不掉只记日志），每次下载平台整合包时也清一次（只清缓存与当前游戏目录的那一处）。`modpacks/claims/curseforge-<文件 id>/<文件名>` 是认领到的受限文件，导入后不删，清理缓存时也留着。`meta/` 是版本清单与加载器列表的元数据缓存，拉取失败时新建实例页退回它。这两项在设了 `cache_directory` 时改在那里；其余几项始终在数据目录下：`vanilla-art/` 是从原版客户端 jar 抽出的材质（其中 `.download-cache/` 是手动下载来的，清理缓存时留着），`skins/` 与 `thumbs/` 是下载来的远程皮肤与缩略图（缩略图含介绍与更新日志里的配图），`capes/` 是下载来的远程披风（含正版账户拥有、没在穿的那几件的预览，启动时只留各账户此刻的披风），`shots/` 是实例截图的缩略图（见「实例截图」），`signed-preview/` 是预览自托管整合包的订阅链接时取清单的暂存，读进内存后就删，`news.json` 是主页资讯，`server-history.json` 是固定服务器最近一次连通的时刻与在线人数，`launch-requests/` 是落樱已开着时新进程交过来的桌面快捷方式启动请求，读完即删，60 秒没人取的作废（见外壳的 `external_launch.rs`） |
| `templates/default/` | 新实例的默认设置：白名单里的文件加元数据 `template.json`（来源实例、保存时刻） |
| `moves/<token>.json` | 移实例的日志（`move_journal.rs`），token 形如 `<unix 毫秒>-<序号>`：这次移动走到了哪一步，以及两边游戏目录里暂存与旧目录的位置。`move_instance` 开工时写下、每过一步改写，调用方改好配置确认之后、残留也清完才删；启动时后台的 `recover_instance_moves` 按它与盘面把中断的移动回滚或补完，移动的预检见到同一实例、涉及同一游戏目录的未收尾日志就拦下。启动收尾读不懂的日志改名为 `<token>.json.broken` 留着、不删：里面可能有人工收尾要用的路径 |
| `plugins/plugins.json` | 插件登记表（自带格式版本 `registry_version`，恒为 1）：插件系统与开发者模式的开关、装了哪些插件、来源、发布者公钥、授权、停用原因、设置取值与待确认的更新，见「插件系统」。只有带插件系统的构建读写它 |
| `plugins/plugins.json.broken-<本地时间>` | 读不懂的插件登记表原样留存 |
| `plugins/packages/<插件 id>/<版本>/` | 解开的插件包，只留当前、上一版与待确认更新的那一版；文件夹来源的插件不在这里 |
| `plugins/packages/<插件 id>/<版本>.sha256` | 那一版包的 sha256（十六进制小写），回退时换回登记表 |
| `plugins/icons/<插件 id>/<版本>.png` | 安装时重新编码的插件图标 |
| `plugins/data/<插件 id>/storage.json` | 插件的全局键值（自带格式版本 `kv_version`，恒为 1），卸载时删 |
| `plugins/logs/<插件 id>.log` | 插件日志，单份写到 512 KiB 改名为 `<插件 id>.log.1`（替换上一份）再写新的，两份合计不超过 1 MiB |
| `plugins/cache/` | `index.json` 与 `index.json.minisig` 是验过签的插件索引缓存，读时重验；`shapes.json` 是面板形状缓存（派生数据，`{ shapes_version: 1, rows: { "<插件 id>/<面板 id>": 行数 } }`） |
| `plugins/staging/` | 安装预览的暂存，启动时与每次新预览前清掉超过 10 分钟的 |
| `revocations/` | 维护者吊销列表的缓存，验过签才写，读时重验，验不过当作没有。整合包用的（`revocation.rs`）是三份：`list.json` 与 `list.json.sig` 是见过的编号最高的正文与签名的原样字节，`fetched.json` 记上次取得的时刻，见「整合包启动前自动对齐、平台链接与吊销列表」。插件用的（`plugin_revocation.rs`）也写 `list.json`，签名写 `list.json.minisig`，取得时刻看 `list.json` 的修改时刻；它的公钥 `REVOCATION_PUBLIC_KEYS` 现在是空的，所以还不联网、不读写这里 |
| `sync-publisher/<整合包标识>/` | 「发布为服务器整合包」的发布状态 `state.json` 与用口令加密的主签名私钥 `signer.key`，见「整合包订阅进阶档：自托管签名清单」。旁边的 `sync-publisher/.incoming/` 是从备份文件恢复发布密钥时取清单的暂存，读进内存后就删。卸载时勾了「删除应用程序数据」也不删：没留备份的服主删掉私钥就不能接着发布原来的整合包，玩家都要换新链接重新订阅 |
| `publish-grants/<整合包标识>.bin` | 命令行免密发版的授权：解开后的主签名私钥，用 DPAPI(CurrentUser) 加密，见「整合包订阅进阶档：自托管签名清单」。`petalfall-cli pack authorize` 写，`petalfall-cli pack revoke`、换钥与从备份文件恢复时删。不放进 `sync-publisher/`：重做一次只要再输一遍口令，卸载时跟着其他数据一起删 |
| `.minecraft/` | 默认游戏目录（`default_game_dir`）：配置没设 `game_directory` 时用它，首次启动向导也把它作为默认位置给出，布局见「游戏目录」。卸载时勾了「删除应用程序数据」也不删 |
| `.<文件名>.<16 位十六进制>.tmp`、`.petalfall-write-probe` | 原子写入的临时文件（写完改名成目标）与判数据目录可不可写的探针（写进就删）。只有进程在两步之间被结束、或探针删不掉时才留下；卸载时勾了「删除应用程序数据」一并删 |

卸载时勾了「删除应用程序数据」，`installer-hooks.nsh` 的 `PETALFALL_DELETE_DATA` 按名删掉上表里的文件与目录，只留 `.minecraft/` 与 `sync-publisher/`。往数据目录新加文件或目录时，要定下卸载时删还是留，一起改这份名单与 `app/scripts/installer-hooks.test.ts`；`docs/privacy.md` 里写数据目录与卸载的几条也要对得上。

`config.json` 里新增的字段都带默认值，旧文件照常读入：

| 字段 | 默认 | 说明 |
| --- | --- | --- |
| `extra_java_paths` | 空 | 手动添加的 Java，一律存成规范化后的 java.exe 路径，只经 `add_java_path` / `remove_java_path` 改 |
| `prefer_dedicated_gpu` | `false` | 启动前把这次用的 Java 设为 Windows 图形设置里的高性能 |
| `skip_accessibility_onboarding` | `true` | 启动前在缺 `onboardAccessibility:` 这一行的 `options.txt` 里补 `onboardAccessibility:false`，跳过 Minecraft 第一次进游戏时的讲述人与无障碍引导（做法见上文启动前补全 `options.txt` 的一段）；关掉时不写，也不改已有的值。只对还没有这一行的 `options.txt` 起作用：不隔离的实例共用游戏目录里的一份，这一行写过之后，关掉开关再新建的不隔离实例也不会出现引导。老配置缺这个键按 `true` 读入。经 `get_config` / `update_config` 读写，设置页「常规」分区「启动」卡里的开关叫「跳过首次无障碍引导」 |
| `follow_system_game_language` | `true` | 游戏语言是否跟随系统显示语言：启动前给缺 `lang:` 的 `options.txt`（或等着模组铺过去的默认设置）补上语言，导入整合包时去掉包里写着游戏默认语言的那一行（做法见上文启动前补全 `options.txt` 的一段）。关掉后两处都不做，已经写进文件的语言不跟着改。老配置缺这个键按 `true` 读入：加这个开关之前启动前就一直在补语言。经 `get_config` / `update_config` 读写（`followSystemGameLanguage`），设置页「常规」分区「启动」卡里的开关叫「游戏语言跟随系统语言」 |
| `new_instance_template` | `true` | 新实例是否沿用默认设置。经 `get_config` / `update_config` 读写（`newInstanceTemplate`），`template_info.enabled` 给出的是同一项；设置页「游戏」分区「新实例」卡里的开关叫「沿用默认设置」，改了以后前端让默认设置的查询失效，实例页与新建确认步跟着换说法 |
| `world_backup` | `{ auto: true, keep_per_world: 5, max_total_gb: 20 }` | 存档备份。段里不认识的键读入时保留、落盘时写回 |
| `pinned_servers[].instance` | 无 | 「加入」时记住的实例 id。条目层不认识的键不保留 |
| `parked_directories` | 空 | 非当前游戏目录留下的侧栏固定与当前选中，按游戏目录各存一份（`path`、`sidebar_pins`、`selected_version`）。它们是实例名，只在所在目录里有意义，`sidebar_pins` 与 `selected_version` 只属于当前目录。切换游戏目录时把当前目录的收起、把目标目录上次留下的放回，两样都为空的不留记录，切回来的目录不留第二份；不收起的话，在新目录里固定一个实例（新建实例也会自动固定）就把原目录的固定整份冲掉了 |
| `language` | 无，不写出 | 用户选过的界面语言：`zh-CN`、`en-US` 或 `zh-TW`。不存在（写成 `null` 同义）表示没选过，每次启动按系统显示语言推出；早先的版本每次落盘都写出它，用过那些版本的配置都算选过。登记在 `ENUM_FIELDS`，认不出的值按没选过处理、落盘时写回原值。经 `get_config` / `update_config` 读写，读到的是生效的语言；`get_ui_language` 单独给出同一个值，供前端在加载文案之前读 |
| `update_channel` | 无，不写出 | 用户选的启动器更新通道，取值 `dev`、`beta`、`stable`；不存在表示按安装包自带的通道。按原样的 JSON 值收下、不登记 `ENUM_FIELDS`，值认不出只影响这一项。只经 `set_update_channel`、检查时的跟随与安装引导程序的交接记录写，不进 `ConfigDto`、不经 `update_config`，见「自更新的清单与下载源」 |
| `seen_update_versions` | 无，不写出 | 各通道见过的最高版本，形如 `{通道: {version, signature}}`，读时逐项按公钥重验，坏了只废那一项，见「自更新的清单与下载源」 |
| `proxy_mode` | `system` | 联网代理：`system` 跟随系统、`none` 直连、`http` 与 `socks5` 指定代理，见「联网代理」。登记在 `ENUM_FIELDS`，认不出的值退回 `system`。经 `get_config` / `update_config` 读写（`proxyMode`、`proxyHost`、`proxyPort`）。三项可以分开改，补丁带了其中任何一项时按改完的组合检查。设置页「下载」分区的「代理」卡 |
| `proxy_host`、`proxy_port` | 无 | 指定代理的主机（去掉首尾空白与 IPv6 的方括号后存）与端口（1 到 65535）。主机只收主机名或 IP，带协议、端口、路径、账号的报 `invalid_argument`。档位不是指定代理时也留着，切回来不用重填。`ConfigDto` 里没填的主机是空串 |
| `ui_shape` | `{ recent_cards: 0, repair_banner: false }` | 界面形状缓存，前端首帧按它占位，见「动效与布局稳定」。`recent_cards` 取 0 到 6。只经 `get_ui_shape` / `set_ui_shape` 读写，不进 `ConfigDto`；`set_ui_shape` 只收要改的字段，未知键、`null`、类型不对或越界报 `invalid_argument`。段里不认识的键不保留；读不懂时只这一段退回默认，见「启动提示」 |
| `usage_notice` | 无，不写出 | 用户同意过的使用须知，`{ version, accepted_at }`（版本从 1 起，时刻为 Unix 毫秒），见「使用须知的确认」。只经 `usage_notice_acceptance` / `accept_usage_notice` 读写，不进 `ConfigDto`。旧配置没有这一项按没确认过读入；读不懂（类型对不上、版本号是 0、缺了时刻）时同样按没确认过、记一条警告，不算配置损坏，下次启动重新展示须知。记录里不认识的键不保留。旧版本把它当未知顶层键原样保留，不加数据格式号 |
| `download_restricted_curseforge_files` | `false` | 作者关掉了第三方分发、download-url 端点也不给地址的 CurseForge 文件，是否拼出 CDN 地址、探测能下就直接下载（见「下载源与下载引擎」的拼出的 CurseForge 地址）。默认关：作者没有允许经第三方取这个文件，要不要这样取由用户自己决定；关着时不拼地址、不发探测请求，照旧请用户到网页手动下载。老配置缺这个键按 `false` 读入。经 `get_config` / `update_config` 读写（出参字段同名，更新参数 `downloadRestrictedCurseforgeFiles`），门面上是 `set_download_restricted_curseforge_files`，读取用 `config().download_restricted_curseforge_files`。设置页「下载」分区的开关「自动下载受限的 CurseForge 文件」与首次启动向导的「下载」一步是同一项（向导共五步：游戏目录、Java、账户、下载、外观），切换它时前端让平台整合包摘要的缓存（`modpack-summary`）失效。发现页装单个 Mod 或资源的面板遇到作者关掉第三方分发的工程（`distribution_allowed` 为 false）：开关关着时照旧拦住安装、提示到网页下载；开着时不拦，提示会先尝试直接下载。手动下载清单的弹窗（`pages/discover/BlockedFilesModal.tsx`）按这一项的开关状态给出一条提示；从失败的任务打开且开关开着时，底栏有「重新安装」，不用先认领全部文件 |
| `watch_downloads_for_curseforge_files` | `false` | 手动下载清单的弹窗（`pages/discover/BlockedFilesModal.tsx`）打开期间，是否定期检查系统的下载文件夹、自动认领清单上的文件。只在弹窗开着时、每 2 秒（`DOWNLOADS_POLL_MS`）查一次，只看系统下载文件夹的顶层，只认清单上的文件名（含浏览器给重名下载加的编号）与哈希，做法见「导入与导出整合包」的受限文件一段。默认关：要读用户的下载文件夹，由用户自己决定。老配置缺这个键按 `false` 读入；旧版本把它当未知顶层键原样保留，不加数据格式号。经 `get_config` / `update_config` 读写（出参字段同名，更新参数 `watchDownloadsForCurseforgeFiles`），门面上是 `set_watch_downloads_for_curseforge_files`。设置页「下载」分区 CurseForge 卡里的开关「自动识别下载文件夹中的 CurseForge 文件」，排在「自动下载受限的 CurseForge 文件」下面，两项互不联动；首次启动向导不含这一项。开着时清单的说明与脚注换成自动识别的说法 |
| `default_resolution` | 无 | 实例窗口跟随全局时的尺寸 `{ width, height }`，没设时用 1280×720，见「全局启动默认值」。经 `get_config` / `update_config` 读写，更新参数 `defaultResolution`；改回不指定另传 `clearDefaultResolution: true`，Tauri 的可选入参分不出 `null` 与省略 |
| `default_fullscreen` | `false` | 实例窗口跟随全局时是否全屏启动 |
| `global_jvm_args` | 空 | 排在实例参数前面的 JVM 参数，存的是已经分好的数组 |
| `global_env_vars` | 空 | 传给游戏进程的环境变量，`{ name, value }` 的数组，实例里的同名变量优先 |
| `shared_screenshots` | `false` | 隔离的实例是否把截图写进 `<游戏目录>\screenshots`，见「资源库」。改了之后每个实例下次启动时生效 |

### 游戏目录

游戏目录沿用标准的 `.minecraft` 布局：`libraries/`、`assets/` 共享，每个实例对应 `versions/<实例名>/` 下的一个目录，目录名就是实例 id。

```
versions/<实例名>/
├── <实例名>.json          自洽的版本 JSON（原版与加载器合并后的结果，或只 inheritsFrom 原版）
├── <实例名>.jar           客户端 jar（按实例安装时落在这里）
├── mods/ saves/ ...       开启隔离时的工作目录内容（resourcepacks/、shaderpacks/ 里的包可能是指向共享池的硬链接，见「资源库」）
├── screenshots/           隔离实例的截图；开着共用截图启动过的，是指向 <游戏目录>\screenshots 的目录联接（见「资源库」）
└── .petalfall/            启动器元数据（目录名即 PETALFALL_META_DIR）
    ├── settings.json      实例设置
    ├── launch-hooks.json  启动前命令、退出后命令与传给游戏的环境变量（只由玩家在实例设置里填，复制实例时不随复制，什么都没设时没有这个文件）
    ├── incomplete.json    未完成标记：新建、补全、整合包导入或从其他启动器导入没有完成时存在
    ├── install-record.json 装好时记下的 InstallSpec（实际装上的游戏版本与加载器版本，不记 use_template）：版本 JSON 不可用时修复照它重装
    ├── logs/              每局的会话日志，只保留最近 5 份（含本局的 latest.log，`logfile.rs` 的 `KEEP_SESSIONS`；日志页与崩溃报告读它；游戏自己写的 logs 在工作目录下）
    ├── ledger.json        Mod 卷宗：mods 目录里每个 jar 的平台来源与版本；前置另记随哪个工程带入（installed_as_dependency_of；检查更新时给库类前置回填，规则见「实例互斥」）
    ├── history.json       Mod 变更历史，只追加，作为回滚的凭据
    ├── modpack.json       从整合包导入的实例记录的整合包信息
    ├── subscription.json  整合包的跟随级别、暂停、下架信号与发布后被改过的版本（没有时平台实例按「提示」）
    ├── sync-state.json    归属账本：包记录与整合包里每个文件落盘后的样子，导入整合包时建立
    ├── sync-journal.json  就地更新的应用日志，只在应用中途存在，在就拒绝启动
    ├── sync-history.json  整合包的更新记录，只留最近 50 条
    ├── sync-backups/      就地更新换下来的文件：<备份 id>/backup.json 加 blobs/<序号>.bak
    ├── sync-staging/      就地更新的暂存区：<版本 id>-<包 sha512 前 8 位>/，7 天没动过的清掉
    ├── filled-options.json 启动前补进模组默认设置的行，导出整合包时据此去掉（不隔离的实例这份在游戏目录下的 .petalfall/filled-options.json）
    ├── settings-backup/   把别的实例的游戏设置应用过来之前的 options.txt、servers.dat 与记录 backup.json，只留最近一次（不隔离的实例在游戏目录下的 .petalfall/settings-backup/）
    ├── last-crash.json    最近一次崩溃报告
    ├── upgrade.json       最近一次升级游戏版本的记录（整次回滚升级的凭据，见「复制实例与升级游戏版本」；复制实例时不随复制）
    ├── upgrade/           升级前的 version.json、client.jar、install-record.json 三份快照，留到下次升级或回滚为止
    ├── plugins/<插件 id>.json 插件在这个实例上的私有键值（格式同插件的全局键值）：随实例改名、移动、删除，导出整合包时随元数据目录一起跳过，卸载插件不删
    └── staging/           装 Mod 时的暂存区（不隔离的实例改用游戏目录下的 .petalfall/staging）
```

卷宗与历史始终跟着实例目录走，不随隔离设置变化。否则关掉隔离之后，几个实例会共用同一份记录。

隔离实例的工作目录下还可能有 `resources/`：pre-1.6 的资源（`map_to_resources` 布局）铺在工作目录的 `resources/` 下，游戏只读这一份。隔离实例的工作目录是实例自己，共享根目录那份它读不到；不隔离的实例这份在游戏根目录下。

存档备份放在游戏目录根下的元数据区，与实例目录分开：

```
.petalfall/backups/
├── instances/<实例 id>/<存档文件夹名>/   隔离实例的存档
│   ├── index.json                        备份清单（格式版本 1，经原子写入）
│   └── <unix 毫秒>-<auto|manual>.zip
└── shared/<存档文件夹名>/                不隔离的实例共用 saves 的存档
```

名叫 shared 的实例也撞不上共用作用域。清单里不记实例 id，实例改名只挪目录。

资源库的共享池也在这个元数据区，与上面 `backups/` 里的 `shared/` 不是一回事：

```
.petalfall/shared/
├── resourcepacks/<文件名>.zip            共享池里资源包的主文件
└── shaderpacks/<文件名>.zip              共享池里光影的主文件
```

这里不另记清单，哪些实例挂载了哪个包按文件编号与内容现查。主文件与实例里挂载的包是同一份数据的几个硬链接，不能就地改写，做法见「资源库」。共享池跟着游戏目录走，换一个游戏目录就是另一个池；卸载时随游戏目录留着。

复制实例的暂存在同一个元数据区的 `.petalfall/cloning/<token>/instance`，只在复制进行中存在：成功时换位成 `versions/<新名字>`，失败或取消时删掉，进程被硬杀留下的在下一次复制开工时清掉。

游戏目录根下的元数据区里另有 `.petalfall/base-versions.json`，内容是 `{"versions": [...]}`：整合包导入与从其他启动器导入新落下的原版与加载器版本目录、移动实例带进这个游戏目录的基底版本目录的 id（依赖版本记录），实例库据此不把这些目录当实例列出，见 `hide_base_versions`；改名、删除、移动与导入查继承者时也据此不让没人用的这类目录拦路，见 `blocking_dependents`；设置页的依赖版本卡把记录里、没有实例在用的目录移至回收站并去掉名字，见 `delete_hidden_version`。它跟着游戏目录走，换一个游戏目录就是另一批版本。

同一个元数据区里还可能有 `.petalfall/data-format.json`，即 `<游戏目录>\.petalfall\data-format.json`：这个游戏目录的数据格式号记号，用到这个目录之前先核对它（见下文「数据格式号」）。实例不单独记，跟着所在的游戏目录算。卸载时游戏目录不在删除范围内，记号随目录留着。

排查崩溃时元数据区里另有临时目录 `.petalfall/bisect/`：`work/` 是实例的副本（不含存档），排查结束即删；`trials/<n>/` 是各轮试跑的会话日志，下次排查开始或落樱下次打开时删。详见「崩溃排查（Mod 二分）」。

缓存目录与游戏目录不在同一个卷上时，整合包导入与首次订阅没成时留下的文件放在元数据区的 `.petalfall/modpacks/files-<8 位十六进制>-retry/`，规则同数据目录 `cache/` 一行里的整合包文件重试位：取消后要在宽限期内把几 GB 的文件挪走，只有同卷改名来得及。按七天清的是当前游戏目录与设置里登记的其他游戏目录里的这一处，玩家切走之后原目录里的照样清，目录移出列表后不再清；其他游戏目录只在启动时的后台清理里清，下载平台整合包时只清当前游戏目录的：那些目录可能在断开的网络盘上，读一次要等系统超时，导入不跟着等。卸载时随游戏目录留着。

- **未完成标记**：新建实例、补全和整合包导入都使用同一种格式（`kind` 为 `install`、`repair` 或 `modpack`，另有 `outcome`、`started_at`、`error`）。从其他启动器导入沿用 `modpack`，不新加取值：号为 1 的版本读到不认识的 `kind` 就读不了标记。列表据此显示「安装未完成」之类的原因。补全据此决定怎么处理：`install` 按记下的内容重装，`repair` 补齐文件，`modpack` 报不可补全并提示重新导入。标记不存在时的方案、版本 JSON 不可用时的退路与重新安装加载器见「实例补全」。
- **Mod 备份与回滚**：更新 Mod 时，旧文件改名为 `<文件名>.old` 保留在 mods 目录。同名备份已存在时取 `<文件名>.2.old`、`.3.old`，依次类推。实际的备份名记在历史事件的 `backup_file` 里。一个 Mod 连续更新形成一条链，只能从最近的一次往回滚。启用状态跟着 Mod 走：回滚时新文件是停用的，旧文件也恢复成 `<文件名>.disabled`。

### 数据格式号

落樱维护一个整数，叫数据格式号：常量 `DATA_FORMAT`，在 `crates/petalfall-release/src/data_format.rs` 里。只有「较早的版本读不了新数据」的改动才给它加一。每个安装包把自己的号写进载荷头（见「装配与状态」的启动器更新一条），数据目录与每个游戏目录各放一个记号文件，记着打开过这份数据的落樱里最大的号。程序或安装包的号比数据记着的号小，就不打开、不安装，说明原因，绝不重置数据。

这道关与版本号、通道完全分开，自动更新、跟随、手动装包一视同仁。按版本号算是升级，不说明数据读得了：同一基础号下正式版 `1.0.0` 大于所有 `1.0.0-dev.N`，共用的游戏目录也可能被别处更新的落樱打开过。号只来自签过名的安装包与本机文件，清单里没有它。

**登记表。** 每个号一行，与 `FORMAT_HISTORY` 一一对应，三列逐字照抄它的 `format`、`change`、`reason`（`crates/petalfall-release/tests/format_history_docs.rs` 逐行对拍）：

| 号 | 改了什么 | 为什么要加号 |
| --- | --- | --- |
| 1 | 基线：第一个带数据格式号的版本写出的数据形态。 | 基线，没有更低的号可比。 |

**记号文件。** 文件名是 `data-format.json`（`STAMP_FILE`），两处同名、同格式：

- 数据目录：`<数据目录>\data-format.json`。
- 游戏目录：`<游戏目录>\.petalfall\data-format.json`。数据目录只属于一个启动器，游戏目录却可能被共用（两份便携版共用一个游戏目录，游戏目录放在移动硬盘或网络盘上给几台电脑用，卸载时也不删它），所以两处各记一份。实例不单独记，跟着所在的游戏目录算。

内容形如：

```json
{ "data_format": 2, "written_by": "1.1.0-dev.57" }
```

- `data_format`：打开过这份数据的落樱里最大的号，1 到 u32 上限之间的 JSON 整数。
- `written_by`：把号抬到这个值的那个落樱的版本号，只用来提示用户该装哪一版。可以没有：门面没有应用版本时（调试命令行）写出的记号不带它。游戏目录可能在共用盘上，这段文字可能出自别人的机器，拿给人看之前经 `trusted_written_by`：形状恰好是 `X.Y.Z`、`X.Y.Z-dev.N`、`X.Y.Z-beta.N` 之一，数字段不带前导零、不带构建元数据，不超过 48 字节，才交回版本与它所属的通道；否则界面改说「更高版本的落樱」，原文只转义后进日志。
- 读的一方忽略不认识的键，以后的版本可以加键。

读法（`parse_stamp`）：文件不存在算 1，号为 1 的版本一个记号都不写，没有记号的数据就是 1 号的形态。读文件出错（不存在以外的错误）、不是 JSON、不是对象、缺 `data_format`、`data_format` 不是 1 到 u32 上限之间的整数，都算「记号读不懂」，一律拦下，不当作缺失，也不当作 1：无从知道数据是哪一版写的。写法：只在读到的号小于程序自己的号时写，把整个文件原子写成程序的号与版本（`stamp_contents`），所以号只升不降。号为 1 的版本在哪里都不写记号；号升到 2 以后，被打开过的数据目录与游戏目录才会出现记号。

**四处把关**，比的都是同一件事（`judge_stamp`）：

- 启动器启动时，读配置之前，核对数据目录：`data_gate.rs` 调 core 的 `check_data_root`，排在单实例的等待之后。读配置可能把坏配置改名，那已经是一次写入，所以这道关必须在它之前；排在等待之后，同一数据目录上就不会有两个进程同时抬号。号比本版大、或记号读不懂时，一个数据文件都不动，在建窗口之前弹系统对话框说明，点完退出：这时还没有窗口，setup 里报错只会变成一个看不见的 panic。对话框有简体、英文、繁体三种文案，按系统显示语言选，不看用户选过的界面语言：它写在 `config.json` 里，这时还不能读。记号读不懂的原因也写成同一种语言（`petalfall-release` 的 `StampProblem::text`，安装引导程序的对话框共用）。不给「仍然打开」，也不自动重置；对话框里写出的版本与下载页地址只取经过 `trusted_written_by` 认可的版本与编译进来的常量。号比本版小时把记号抬上去，写不进去按 100、200、300 毫秒的间隔重试三次（`PROBE_RETRY_DELAYS`），仍不成同样拒绝：这次启动接下来会写出新形态的数据，记号没记上，号更低的版本以后会读错它。数据目录整个写不进去（启动提示 `data_dir_unwritable` 那种情形）时不抬号，照常启动：这次什么都写不下，数据仍是记号所记的形态。门面的 `Petalfall::load` 与 `load_recovering` 读配置之前也过这道关，不放行时报 `CoreError::DataRootRefused`，调试命令行同样绕不过去。
- 启动器用到游戏目录时：门面的 `guard_game_dir`（当前游戏目录）与 `guard_game_dir_at`（别的目录）在一个阻塞任务里先看目录在不在、再读记号，两步共用 2 秒的时限（`DIR_PROBE_TIMEOUT`）。时限内没有结论时按暂时连不上报 `invalid_game_directory`（`problem` 为 `unavailable`），不扫描、不读写这个目录，用户重试即可；目录本身不存在时放行，不建目录、不写记号。「使用」方式（`GuardMode::Use`）下号更低就抬号，写不进去照实报读写错误；号更高报 `game_dir_data_too_new`，读不懂报 `data_format_unreadable`。「只判断」方式（`GuardMode::Inspect`）什么都不写，把结论交回调用方。列实例、启动、新建实例、导入整合包、从其他启动器导入、读取 PCL、HMCL 的版本设置、切换当前游戏目录、首次启动向导选定目录都先以「使用」方式核对。启动的这一关在外壳的 `launch_game` 里，占住实例自己之后（`reserve_launch`）、读继承链上的版本文件与实例数据之前：这些读取没有时限，排在关卡前面的话，游戏目录在断开的网络共享上时会先卡在读取上，记号比这一版新或读不懂时也先读了这个目录；core 的 `launch` 在写游戏目录之前再核对一次。新建实例、导入整合包与从其他启动器导入遇到原本不存在的游戏目录，在目录建出来之后再核对一次。移动实例的预检以「只判断」方式看目标目录，太新、读不懂分别列为拦截项 `data_too_new`、`data_format_unreadable`；执行时在建好目标的 `versions/` 之后、写任何实例数据之前再以「使用」方式核对。每次都重新核对、不缓存：两台电脑共用一个目录时，另一台随时可能把号抬上去。Mod、实例设置、存档备份、改名、删除都只能从实例列表进入，列实例那一关已经核对过。
- 安装引导程序安装之前，核对数据目录：`app/src-tauri-setup/src/datamark.rs` 照启动器选数据目录的规则（`petalfall-base` 的 `choose_data_root`）另写一份，两边要一起改。已有安装时，登记目录写得进（与启动器的 `probe_writable` 同一判据：直接在这一层写 `.petalfall-write-probe` 再删掉；不用选目录时先建子目录的那个探针，`C:\` 根这类许建子目录、不许建文件的目录上两者结论相反，测试按七类目录钉住两边应得的结论），或写不进但里面有读得进来的 `config.json`，只读登记目录；两样都不成时，启动器会落到 `%LOCALAPPDATA%\Petalfall`，而一次探针失败证明不了数据不在登记目录，所以两处都读，取较大的号，任一个读不懂就拦。首装只读最终的目标目录。引导程序从不写记号，号低于安装包认得的号与相等一样放行；它也不读游戏目录，游戏目录由启动器在用到时把关。拦下之后的处理见「装配与状态」的启动器更新一条。
- 启动器下载验签之后，核对更新包：载荷头里的号比本版的 `DATA_FORMAT` 小就丢掉，报 `update_data_too_new`，见「自更新的清单与下载源」。

**什么改动要加一。** 设现在的号是 N。改动之后新版本可能写出的任何数据，号为 N 的旧版本读到时，只要出现下面任一情况，就必须加一：

1. 报错、拒绝，或者把文件当作损坏而改名留存、删除；
2. 读成别的意思，并据此行事；
3. 写坏或丢掉用户找不回来的信息。

旧版本读到不认识的字段会忽略，但保存时多数文件会把它丢掉。例外只有 `config.json`：顶层，以及外观、内存、存档备份三段，都原样保留不认识的键（见「启动提示」）；实例设置等别的文件不保留。所以新字段是一项用户能再设一次的设置时，丢了等于回到默认值，不加一；新字段承载用户找不回来的内容（记录、历史、来源信息、凭据）时，放到会被原样保留的位置，做不到就加一。拿不准时按「要加」处理，并在 `FORMAT_HISTORY` 里写明理由。

**启动提醒的另存约定。** 崩溃记录 `last-crash.json` 与接回记录 `running-game.json`（连同 `running-games/` 里同类型的各份）都带这一局的启动提醒（`warnings`）。号为 1 的版本按封闭的枚举读它，碰上不认识的取值就把整份记录当作读不懂：崩溃页打不开，接回记录被改名留存。所以两份记录的 `warnings` 里只写号为 1 的版本认得的八个取值（`LaunchWarning::known_to_format_1`），之后新增的取值按落盘拼写写进同一层的 `added_warnings`（字符串数组，没有这类取值时不写出）。号为 1 的版本忽略这个键，照常读整份记录，只是不显示这几条。读的时候（`WithAddedWarnings::restore`）把它们并回 `warnings`，按查出它的启动阶段归位，同一阶段里排在 `warnings` 已有的取值之后；这一版也认不得的取值（更新的版本写的）跳过，只记一条 info 日志；`added_warnings` 不是字符串数组时仍按记录读不懂处理。界面经 `last_crash` 拿到的是并回之后的 `warnings`，没有 `added_warnings`。以后新增提醒取值都照此办理：`known_to_format_1` 对它答 false，不加数据格式号；号以后加上去了，`known_to_format_1` 也不改，新增的取值不挪回 `warnings`。`data_format_snapshot.rs` 按号为 1 的版本的结构反序列化这两份样本（提醒是封闭的八个取值，没有 `added_warnings`），读不了就挂。

| 改动 | 加一 | 为什么 |
| --- | --- | --- |
| 新增可选的设置项：带 `#[serde(default)]`，取默认值时不写出 | 否 | 旧版本忽略它，保存时丢掉也只是回到默认 |
| 新增承载找不回内容的可选字段，所在文件不保留未知字段 | 是 | 旧版本保存一次，内容就永久丢失 |
| 新增能从远端重新取回的可选字段：带 `#[serde(default)]`，取默认值时不写出（如账户记录的 `cape`） | 否 | 旧版本保存一次会丢掉它，新版本下次读档案时补回 |
| `config.json` 新增顶层键 | 否 | 原样写回 |
| `config.json` 里已登记在 `ENUM_FIELDS` 的枚举新增取值 | 否 | 有字段级的容忍：认不出的取值按默认值启动，原值写回 |
| 实例卡面的背景新增取值 | 否 | 认不出的取值被丢掉（`drop_unknown_background`），回到默认 |
| 崩溃记录与接回记录的启动提醒（`LaunchWarning`）新增取值 | 否 | 照上面的另存约定写进 `added_warnings`，旧版本忽略这个键 |
| Mod 卷宗的平台（`Platform`）新增取值 | 是 | 没有容忍，旧版本读 `ledger.json` 整份失败 |
| 账户类型、账户状态、凭据种类新增取值 | 是 | 凭据库整份读失败，被改名留存 |
| 未完成标记、Mod 历史、整合包信息里的枚举新增取值 | 是 | 整份读失败 |
| 前端任务日志 `tasks.json` 的任务类别（`TASK_KINDS`）新增取值 | 是 | 号为 1 的版本按封闭的取值读，读到不认识的类别整份任务日志读不出 |
| 已知字段改类型或改含义 | 是 | `config.json` 整份被改名重置，其他文件读失败或读错 |
| 自带格式版本的文件升版本 | 是 | 旧版本报错、覆盖或改名留存 |
| 文件改名、搬位置、把信息挪到新文件 | 是 | 旧版本看不到，像数据丢了 |
| 新增一个与旧文件无关的新文件 | 否 | 旧版本不读它 |
| 整合包就地更新的五种文件（`subscription.json`、`sync-state.json`、`sync-journal.json`、`sync-history.json`、`backup.json`）新增键或枚举取值 | 否 | 顶层与逐条记录原样保留不认识的键，枚举认不出的取值原样写回（`Lenient`）；要做旧版本读不了的改动时换文件名 |
| 派生缓存或 `window-state.json` 改格式 | 否 | 旧版本当作过期重建，或按首次启动处理 |
| 只让新版本读得更宽松 | 否 | 写出的数据没有变 |

**加号的步骤：**

1. 对照上面的规则判断；能改成不加号的写法就改：能加可选字段就不改类型；新枚举取值能登记容忍就登记（登记进 `ENUM_FIELDS`，或照 `drop_unknown_background` 的做法；启动提醒照另存约定写进 `added_warnings`）；同一个发版周期里有几处破坏性改动，合成一次加号。每加一次，较慢的通道晋级到同一个号之前，用户就换不回那个通道（安装引导程序的数据格式关会拦下），所以加号要克制。
2. 给 `DATA_FORMAT` 加一，在 `FORMAT_HISTORY` 末尾追加一行，写明这个号改了什么、号更低的版本为什么读不了。
3. 把每个有快照的位置（见下面的防忘守卫）的 `testdata/data-format/current/` 复制成 `testdata/data-format/<旧号>/` 冻结，再更新 `current/`。
4. 确保新代码读得了所有冻结的快照，需要时写读时迁移，照 `playtime.json` 从格式版本 1 升到 2 的做法。
5. 在上面的登记表末尾加一行，三列逐字照抄 `FORMAT_HISTORY` 新加的那一行；`cargo test -p petalfall-release` 会跑 `format_history_docs.rs`，两处对不上就挂。
6. 加号的提交只能随 dev 整体晋级进入测试版，不能单独摘进 beta：测试版流水线的 `data-format beta` 会挡下（见「自更新的清单与下载源」的发布链路）。这次改动晋级到测试版或正式版时，更新说明里写一句「装上之后不能再换回更早的版本」。

**防忘守卫：**

- 快照绊线：每种落盘类型都有一份完整的样本（每个字段都填上非默认值，每个持久化枚举的每个取值都出现），按生产代码的写法序列化，与所在包根下 `testdata/data-format/current/` 里的样本逐字节比对。落盘形状一变测试就挂，失败信息里写着上面的判断规则与新内容：不需要加号就把新内容存进样本，需要就按上面的步骤做。很多落盘类型是私有的，所以快照都写在各自包内的测试模块里，共五处：
  - `crates/petalfall-core/src/data_format_snapshot.rs`：`config.json`、`playtime.json`、`running-game.json`、模板元数据 `template.json`、移动日志、`.petalfall/base-versions.json`，实例元数据里的 `last-crash.json`、`modpack.json`、`ledger.json`、`history.json`、`upgrade.json`，整合包就地更新的 `subscription.json`、`sync-state.json`、`sync-journal.json`、`sync-history.json` 与备份记录 `backup.json`（样本名 `sync-backup.json`），以及工作目录 `.petalfall/` 下的补行记账 `filled-options.json` 与应用游戏设置前的备份记录 `settings-backup/backup.json`（样本名 `settings-backup.json`）；
  - `crates/petalfall-auth/src/data_format_snapshot.rs`：凭据库（比对的是 DPAPI 加密之前的明文）与 `offline_accounts.json`；
  - `crates/petalfall-instance/src/data_format_snapshot.rs`：实例设置、启动前后命令 `launch-hooks.json`、未完成标记、安装记录与存档备份清单 `index.json`；
  - `app/src-tauri/src/tasks.rs` 测试模块里的 `data_format_snapshot`：`tasks.json`；
  - `crates/petalfall-plugin/src/data_format_snapshot.rs`：插件登记表 `plugins/plugins.json` 与插件键值文件（全局的与实例里的同一形状）。两者都是旧版本不读的新文件，自带格式版本且永不升，没有加号，也没有冻结目录。
- 枚举穷举：样本里用不带通配分支的 match 列出每个持久化枚举的全部取值，新增取值时先编译不过；补上分支、把新取值加进样本，再按上面的规则判断。
- 自带格式版本的常量登记：`PLAYTIME_FORMAT`、`RECORD_FORMAT`（`running-game.json` 与 `running-games/` 里的记录）、`CRASH_REPORT_FORMAT`、`MODPACK_INFO_SCHEMA`、`UPGRADE_RECORD_VERSION`（`upgrade.json`）、`SUBSCRIPTION_FORMAT`、`SYNC_STATE_FORMAT`、`SYNC_JOURNAL_FORMAT`、`SYNC_HISTORY_FORMAT`、`SYNC_BACKUP_FORMAT`、`BACKUP_INDEX_VERSION`、`TASK_JOURNAL_VERSION`、插件的 `REGISTRY_VERSION` 与 `KV_VERSION` 各自要等于快照模块里的登记值。就地更新的五个常量永远是 1：这五种文件要做旧版本读不了的改动时换文件名，不升常量。改了常量就是升了文件自带的版本，旧版本会拒读，按上面的步骤加号之后再改登记值。
- 号连续：`petalfall-release` 断言 `FORMAT_HISTORY` 的号恰好是 1 到 `DATA_FORMAT` 的连续整数，`format_history_docs.rs` 断言上面的登记表与它逐行相同；四处快照各自断言 `testdata/data-format/` 下的冻结目录恰好是 1 到 `DATA_FORMAT - 1`。号不能悄悄变小，也不能跳号。
- 载荷头两端一致：`pack-setup` 的测试断言写出的号等于 `DATA_FORMAT`，流水线的「核对载荷头」从产物读回再比一次（见「自更新的清单与下载源」的发布链路）。

新增一种落盘文件却忘了给它做样本时，快照绊线抓不到，只能靠上文的磁盘布局表与代码评审。

## 测试与守卫

- **Rust**：`cargo test --workspace`。涉及网络的流程用 wiremock 在本地模拟端点；命令层测试经过参数校验、实例互斥和任务登记，断言错误码、文件系统副作用和事件里的 `task_id`。CurseForge 的 key 生产只认环境变量与构建时内嵌的值，门面级测试经仅测试用的 `Petalfall::with_curseforge_key` 注入。同样仅测试用的还有 `with_curseforge_base`（API 根地址）、`with_curseforge_cdn_scope`（下载凭据的作用域指到某一个 wiremock 服务器）与 `with_curseforge_cdn_base`（按文件编号拼出的 CDN 地址与它的探测都指到本地 wiremock，只在同时用了 `with_curseforge_key` 时生效）；平台层直接构造客户端的测试用 `CurseForgeClient::with_cdn_base_url` 换 CDN 根地址，探测的用例断言 mock 收到的每个请求都是 HEAD、不带 `x-api-key` 与 Range。
- **前端**：`pnpm test`（vitest + jsdom）。测试覆盖 DTO 适配、状态容器、页面与外壳组件、模拟后端，并有一个整应用冒烟测试：紧凑、常规、宽三档窗口宽度各配日樱、夜樱两种外观，逐个页面与主要弹窗渲染一遍，任何组合抛错即失败。
  - 按界面语言分三个项目（`vitest.config.ts` 的 `projects`）：文件名带语言标签的（`X.en-US.test.ts`、`X.zh-TW.test.ts`）只在那种语言下跑，其余都在 `zh-CN` 里跑。语言由排在第一位的 `test/language.ts` 在任何文案模块求值之前定下；用例自己 `vi.resetModules()` 之后重新加载的 `lib/i18n` 是另一份，要自己再定一次。
  - 译表覆盖（`lib/i18n-coverage.test.ts`）：简体中文源表叫 `X.zh-CN.ts`，译表是同名的 `X.en-US.ts`、`X.zh-TW.ts`。译表与源表逐层同形（键、函数的参数个数、数组长度），英文译表里没有中文字符；加进 `TRANSLATED` 的语言，每个源表都要有译表。
  - 进程数取逻辑处理器的一半（`vitest.config.ts` 的 `maxWorkers`）：一核一进程会和负责模块转换的主进程抢同一批物理核，满载时用例慢到超时。各语言项目不自带进程数（写成 0），统一用根配置的值：项目里的值优先于命令行，带上的话 CI 给的 `--maxWorkers` 会被忽略。
  - 挂载 `LauncherProvider` 渲染整页、流程弹窗或外壳的测试文件在 `// @vitest-environment jsdom` 的下一行写 `// @module-tag heavy-page`，单例超时放到 30 秒（`HEAVY_PAGE_TEST_TIMEOUT_MS`）；标签名写错时 vitest 直接报错。一次超时的用例不会停下，它余下的异步步骤会落进同一文件的下一个用例，把后面整串带挂。
  - 等 framer-motion 的动画用 `test/dom.ts` 的 `waitForFrames(assertion)`：按条件等真实帧（3 秒上限），不睡固定时长，在假定时器下调用直接抛错。假定时器下要逐帧采样一段动画用 `stepFrames(count)`（假定时器必须连 `setInterval` 一起假掉）。换计时器之前旧计时器上可能还排着一帧，会把同文件后面的用例带歪，所以换之前要先卸载，再 `drainFrames()`。用例结束时这件事由 `test/setup.ts`（`vitest.config.ts` 的 `setupFiles`）统一做：先卸载经 `render` 挂上、还没卸载的组件，停在假定时器上的再 `drainFrames()`，等测试文件自己的收尾都跑完再换回真实计时器；`sequence.hooks` 设成 `list`，它的 `afterEach` 才排在测试文件顶层的 `afterEach` 之前。测试文件自己的收尾不用再写卸载、排空与换回真实计时器。关掉了 act 环境、按真实时间自行调度的整页测试（`App.test.tsx`、`setup/App.test.tsx`）用 `renderWithoutAct` 挂载，同样登记进这份收尾。用例中途换计时器、`beforeEach` 里由真实计时器换成假时钟、在 `describe` 里的 `afterEach` 换回真实计时器（它先于全局收尾跑）的，仍要自己先卸载、再 `drainFrames()`。全局收尾不在真实计时器上排空，同一文件里前面的用例在真实计时器上等动画、后面的用例一开头就换上假时钟的，在文件自己的 `afterEach` 里再 `drainFrames()`（`test/dom.test.tsx`、`ui/Toast.test.tsx`）。
  - 断言「退场播完、节点移除」的用例走真实计时器；同一文件里取退场途中某一刻值的用例可以走假时钟逐帧推进，换上假时钟之前按上一条先排空（`test/dom.ts` 的 `startFrameClock()` 先排空再装假时钟，用例见 `ui/ConfirmDialog.test.tsx`、`ui/Loadable.exit.test.tsx`）。其余用例断言挂载那一刻的初始样式与 `inert`、`data-*` 标记。不要先等一轮宏任务再去断言一个 120 ms 就结束的过渡状态：`act` 里的事件是同步提交的，在提交那一刻断言。
  - jsdom 没有 Web Animations。按钮的图标位在这种环境下换内容时直接到位；要断言换图标的交接过程，在用例里装 `stubSpanAnimations()`（只装在 `span` 上，不能装到 `Element.prototype`：framer-motion 按它决定走不走 Web Animations）。让位在 jsdom 里是空操作，测它要像 `lib/reflow.test.ts` 那样桩上布局与动画。
  - 只需要记下 `animate` 的调用、元素又可能碰上让位时（让位只在容器有 `animate`、环境有 `ResizeObserver` 时启动），用 `test/dom.ts` 的 `fakeAnimate(record?)`：作为 `Object.defineProperty` 的 `value` 装到某类元素的原型或单个元素上，每次调用先把元素、关键帧与时间参数交给 `record`，再返回一个停在起点、正在播、时间不自己走的 Animation，`currentTime`、`playState`、`onfinish`、`oncancel` 与 `cancel`、`finish`、`pause`、`play` 都在。让位从静止起步时先 `pause`、隔几帧再 `play`，被顶替时 `cancel`，接续时读 `currentTime`，缺哪一样一起步就抛 `TypeError`，所以不要再手写只有一两样的返回值。它不触发 `onfinish`，要由用例决定何时播完、断言交接过程的仍用 `stubSpanAnimations()`；同样不要装到 `Element.prototype` 上。
  - 外观偏好的 `AppearanceProvider` 自己包着根部的 `MotionConfig`：整页或外壳级的用例要测减少动画，用初始外观打开它，在外面再包一层 `MotionConfig` 会被内层盖掉。
  - jsdom 在焦点上缺「聚焦着的元素被禁用时焦点落回 body」：元素被移除时 `activeElement` 本来就回到 body，不用补。测焦点留在禁用按钮上的用例用 `test/focus-fixup.ts` 的 `emulateFocusFixup()` 补上禁用这一种，并以原生禁用作对照确认替身生效。jsdom 也不实现 `inert`：inert 子树里聚焦着的元素不会被挪回 body，聚焦的按钮收到回车或空格也不会触发点击；测退场中的弹窗挡住键盘的用例（`ui/Modal.test.tsx`、`flows/login/LoginFlow.test.tsx`）在用例里补上这两件事，并先在弹窗开着时按一次，确认替身确实会触发按钮。jsdom 还不算可见性：藏在 `visibility: hidden` 里的元素照样拿得到焦点。测浮层打开时初始聚焦的用例用 `test/focus-fixup.ts` 的 `refuseHiddenFocus()`，按浏览器的规则让这种聚焦落空，并断言每次聚焦调用时元素都已可见。
  - 对比度：组件级的守卫在各自的 `*-contrast.test.ts`，按令牌解色、合成半透明的底再算对比度（`test/contrast.ts`）。令牌级的总矩阵在 `styles/contrast-matrix.test.ts`：六种明暗与强调色组合，各在普通令牌与叠上 `:root[data-sk-lite]` 的性能模式令牌下，核对正文、强调色、实心底上的字与状态色不低于 4.5，强描边不低于 3。
  - 对比度主题（forced colors）：系统接管颜色时去掉 `box-shadow` 与非图片的背景渐变，画布里的颜色不改。`styles/base.css` 的 `@media (forced-colors: active)` 块给选中态（`aria-checked`、`aria-selected`、`aria-pressed` 为真与 `aria-current="page"`）补内描、给 `:focus-visible` 补聚焦环，都用系统色 `Highlight` 的 outline，带 `!important` 压过组件基础规则里的 `outline: none`；选中态写在前面，既选中又有键盘焦点时显示聚焦环。进度条的填充在 `ui/ProgressBar.module.css` 退出强制配色、改用 `Highlight`；花瓣画布与樱花林全景在各自的模块样式里整层不显示。`styles/base.test.ts` 读这几份样式表的文本守住这些规则。
- **守卫**：`pnpm lint:tokens` 运行 `app/scripts/check-tokens.mjs`，规则 T0 到 T13 依次检查：豁免缺少理由、字面色值、写死样式（pages、flows、setup 查间距、圆角、阴影、颜色、字号与字重，launch、ui、shell、art 只查字号）、Tailwind 任意值与数字间距、颜色透明度修饰、视口断点、依赖方向、原版材质、动效参数、Emoji、产品名字面量、富文本注入、令牌覆盖、阴影令牌（`tokens.css` 里值是阴影列表的令牌，如 `--sk-focus`、`--sk-shadow-*`，只能写进 `box-shadow`，`text-shadow` 只收每层都不带扩展与内阴影的；写进 `outline` 等属性时整条声明作废，浏览器不报错）。确有必要豁免时，在违规行或它的上一行写 `sk-guard-allow <规则>: <理由>`，理由必须填写。每条规则在 `app/scripts/guard-fixtures/` 下都有正反例，由 `check-tokens.test.ts` 验证。
- **品牌一致性**：`petalfall-tauri` 的测试检查 `tauri.conf.json`、`index.html`、`app/src/lib/app-info.ts` 三处的产品名与 `petalfall-base::brand` 是否一致；`identifier` 发布后就成为兼容契约，测试里单独写死。
- **版本规则与发布流水线的契约**：几处测试读别处的文件，改了被读的那一侧，就要跑读它的那一侧。
  - 共用版本向量 `crates/petalfall-release/testdata/version-order.json`：版本先后（`order`，含 `1.0.0-beta.999 < 1.0.0-dev.1 < 1.0.0` 与 2^53 附近的序号）与认通道（`channel`）的标准例子。四处各自的比较与认通道都按它对拍：`petalfall-release` 的 `order` 单元测试、`.github/scripts/release-heads.test.mjs`、`.github/scripts/dev-distribution.test.mjs`、`app/scripts/build-info.test.ts`。改了这份向量或任何一处的版本规则，四处都跑：`cargo test -p petalfall-release`，在 Git Bash 里于仓库根目录跑 `node --test .github/scripts/*.test.mjs`，在 `app/` 下跑 `pnpm exec vitest run scripts/build-info.test.ts`。
  - `.github/scripts` 下的 node 测试读 Rust 源码与工作流。`release-heads.test.mjs` 读 `app/src-tauri/src/commands/update_channels.rs` 钥表里的两行 `include_str!`（编进的正是两个 `.pub`，且与三条流水线注入、`release-heads.mjs` 验清单用的公钥文件一致），`app/src-tauri/src/commands/updater.rs` 的三个清单地址常量与 `DEV_RELEASE_TAG`，`crates/petalfall-release/src/data_format.rs` 里 `DATA_FORMAT` 那一行（流水线的正则必须恰好命中一行），`app/src-tauri/tauri.conf.json` 与三条流水线的公钥注入行（不含 `installerArgs`），以及 `app/src-tauri/src/commands/update_switch.rs` 里读出厂底线的 `option_env!("PETALFALL_RELEASE_FLOORS")`（外壳非测试代码里恰好一处，变量名与三条流水线写进构建的一致、各写一次）。`dev-build-contract.test.mjs` 读 dev 的工作流，`beta-release-contract.test.mjs` 读 beta 与 stable 的两条，核对作业与步骤的先后、`release-heads` 作业只读不挂环境、beta、stable 的质量门作业 `gate` 各步与 `sign` 对它的依赖、构建后的两步核对无条件执行、Rust 测试带 `-p petalfall-release`、签名用的 CLI 经 `locked-cli.mjs` 按锁文件取、出厂底线只从一处写进构建（dev 在 `build` 的作业级环境、取自 `release-heads`；beta、stable 只在读出已发布版本那一步写进 `$GITHUB_ENV`、恰好一次）且构建后的核对含底线（stable 恒为 `{}`，不核对）；后一份还读 `updater.rs` 的 `BETA_ENDPOINT`，并用 bash 真跑 `stable-release.yml` 里确定版本号与写 Release 正文的两段脚本。改了这几处 Rust 源码、`tauri.conf.json`、`app/pnpm-lock.yaml` 里的 Tauri CLI 或三条工作流，都要在 Git Bash 里跑 `node --test .github/scripts/*.test.mjs`。dev 在编译之前跑这组测试，beta 与 stable 在与构建并行的 `gate` 作业里跑，签名要等它通过；流水线上的 Rust 测试只跑 `-p petalfall-setup-payload -p petalfall-release`，跨启动器与流水线两侧的约定因此都写成 node 测试，才能每次发版都跑到。
- **数据格式号的守卫**（规则与挂了怎么办见「磁盘布局」下的「数据格式号」）：
  - 改了写进数据目录或游戏目录的类型、持久化枚举的取值，或文件自带的格式版本常量：跑 `cargo test -p petalfall-core data_format_snapshot`、`cargo test -p petalfall-auth data_format_snapshot`、`cargo test -p petalfall-instance data_format_snapshot` 与 `cargo test -p petalfall-tauri --lib data_format_snapshot`。快照比对挂了不要直接把新内容存进样本，先按规则判断要不要加号。
  - 改了 `FORMAT_HISTORY` 或「数据格式号」里的登记表：跑 `cargo test -p petalfall-release`，其中 `tests/format_history_docs.rs` 读 `docs/architecture.md`，两处要逐行相同。这组测试随三条流水线的 Rust 测试跑。
  - 改了 `STAMP_FILE`：`app/scripts/installer-hooks.test.ts` 读它，核对卸载时勾了「删除应用程序数据」会连记号一起删，在 `app/` 下跑 `pnpm exec vitest run scripts/installer-hooks.test.ts`。
- **插件运行时**（见「插件运行时」）：
  - `crates/petalfall-plugin` 的测试要用构建好的模块：先在仓库根跑 `bash plugin-runtime/build.sh`（Windows 上在 Git Bash 里），再跑 `cargo test -p petalfall-plugin`；`cargo test --workspace` 同样会编到它。`plugin-runtime/` 有变动（包括拉取代码带来的）就先重跑构建脚本；模块只由这个目录里的文件编出来，只改 `crates/petalfall-plugin` 不用重跑。
  - 契约对拍：`capability.rs` 的 `contract_declares_exactly_the_capability_table` 读 `contract/petalfall.d.ts`，核对其中 `@capability` 标出的名字与能力表逐项相同、各出现一次；`tests/gates.rs` 的 `js_surface_matches_capability_table` 用 `surface` 探针枚举 JS 里 `petalfall` 的全部可枚举路径，与能力表相等，`has()` 的结果与能力表一致、对表外的名字为假，稳定接口面下没有 `experimental`；`eval_is_disabled` 核对 `eval`、`Function` 与各类函数构造器都以 `TypeError` 或 `EvalError` 拒绝。改契约要在同一提交里改 `capability.rs`、`petalfall.d.ts` 与 `testdata/` 下的样本。清单与界面描述的合法、非法样本在 `testdata/manifests/`、`testdata/views/`，非法样本按错误变体命名，测试断言具体变体。
  - 门槛（`tests/gates.rs`）：平时跑的一组界限放宽，机器忙时也不偶发失败：`g1_module_imports_only_the_host_abi`（导入恰好 4 个，独立写字面量，不引用 `abi` 的常量）、`g7_cancel_frees_the_instance`、`g8_runaway_probes_are_stopped_in_isolation`。带 `#[ignore]` 的严格版界限就是目标值，用 release 构建单线程跑：`cargo test --release -p petalfall-plugin --test gates -- --ignored --test-threads=1`，测得的数字写到标准错误。目标值：读 50 条的登记表 p95 小于 5 毫秒，从模块字节起首次激活不超过 150 毫秒，面板事件往返（含校验 200 个节点的界面）p95 不超过 30 毫秒，每个活跃插件的线性内存与平均常驻增量都不超过 16 MiB，取消到返回不超过 1000 毫秒且 200 轮后常驻增长不超过 32 MiB，失控的探针 2500 毫秒内超时、同时渲染的另一个插件不超过 100 毫秒。
  - 在别的机器上跑门槛（例如 Windows 参考机）：在主机上用 `cargo xwin test --release --locked --no-run --target x86_64-pc-windows-msvc -p petalfall-plugin` 编出 `gates` 测试程序，连同 `plugin-runtime/out/petalfall-js.wasm` 与 `crates/petalfall-plugin/tests/probes/` 一起拷过去；测试程序里编进去的是主机上的源码路径，所以要设 `PETALFALL_JS_RUNTIME` 指向拷过去的模块文件、`PETALFALL_PLUGIN_PROBES` 指向拷过去的探针目录，再跑 `<gates 程序> --ignored --test-threads=1`。
  - `.github/workflows/plugin-runtime.yml`：推送改动 `plugin-runtime/`、`crates/petalfall-plugin/`、根目录的 `Cargo.toml` 或它自身时运行，也可手动触发。`module` 作业检出到两个目录各构建一遍、逐字节比对并打印 sha256（与 Windows 上 Git Bash 构建出的比对）；`test` 作业跑 `cargo test --locked -p petalfall-plugin` 与严格版门槛；`size` 作业交叉编译 `size_probe`（激活并渲染一次，把引擎、运行时与校验全链进来）与 `size_floor`（同样的清单解析、界面校验与 tokio 运行时，不碰引擎）两个示例，按 `xz -9e` 后的字节数估安装包的体积增量（探针减下界加模块），超过 4 MiB 即失败。只读权限，不碰机密与发布，不在 PR 上触发。

## 品牌常量

| 名称 | 值 | 前端 | Rust |
| --- | --- | --- | --- |
| 中文名 | 落樱 | `APP_NAME` | `app_name!()` / `APP_NAME` |
| 英文名 | Petalfall | `APP_NAME_EN` | `app_name_en!()` / `APP_NAME_EN` |
| 繁体中文名 | 落櫻 | `APP_NAME_ZH_TW` | `APP_NAME_ZH_TW` |
| slug | petalfall | `APP_SLUG` | `app_slug!()` / `APP_SLUG` |
| 仓库地址 | https://github.com/ShinoyukiMiyako/Petalfall | `REPO_URL` | `REPO_URL` |

前端常量定义在 `app/src/lib/app-info.ts`，Rust 常量定义在 `petalfall-base` 的 `brand` 模块。繁体中文名用在繁体界面的文案里，Rust 侧用在繁体界面下由后端写给用户的文字里：数据目录关卡的对话框、整合包的发布说明、默认游戏目录的名字。Rust 用宏的形式提供，是为了能放进 `concat!`：User-Agent、元数据目录名、崩溃规则表都是编译期拼接的 `&'static str`。两边的取值由上面的品牌一致性测试保证相同；仓库地址另由 `petalfall-tauri` 资讯命令的测试 `repo_url_matches_frontend` 钉住（启动器资讯读这个仓库的 GitHub Releases）。自更新也从它推出两样：开发版在 GitHub 上的清单地址（`dev_endpoint()`），与 `github.com` 下载源必须落在的 Releases 附件前缀（见「自更新的清单与下载源」）；CI 生成清单时按工作流的 `$GITHUB_REPOSITORY` 拼地址，香港机的 `put-manifest` 却写死了同一个前缀，换仓库时它要一起改。

crate 名、Rust 类型名、IPC 事件名前缀 `petalfall://`、自定义协议 `petalfall-tex` 和环境变量名 `PETALFALL_*` 直接写成字面量，不引用品牌常量。前四者只在同一份构建内部使用；环境变量名是对外接口，改名后机器上设着的旧名不再生效。
