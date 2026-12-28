<p align="center">
  <img src="app/src-tauri/icons/icon.png" alt="落樱的应用图标：一片像素风格的樱花花瓣" width="128" height="128">
</p>

<h1 align="center">落樱 Petalfall</h1>

<p align="center">面向中文玩家的开源 Minecraft: Java 版启动器，照顾国内网络下的下载体验。</p>

<p align="center">
  <a href="https://github.com/ShinoyukiMiyako/Petalfall/releases"><img alt="正式版的最新版本号" src="https://img.shields.io/github/v/release/ShinoyukiMiyako/Petalfall?label=%E6%AD%A3%E5%BC%8F%E7%89%88&amp;color=CF3080&amp;style=flat-square"></a>
  <a href="https://github.com/ShinoyukiMiyako/Petalfall/actions/workflows/dev-build.yml"><img alt="dev 分支的构建状态" src="https://img.shields.io/github/actions/workflow/status/ShinoyukiMiyako/Petalfall/dev-build.yml?branch=dev&amp;label=%E6%9E%84%E5%BB%BA&amp;style=flat-square"></a>
  <a href="#下载与更新通道"><img alt="平台：Windows 10 / 11 x64" src="https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-Windows%2010%20%7C%2011%20x64-CF3080?style=flat-square"></a>
  <a href="#许可"><img alt="许可：AGPL-3.0 与素材独立许可" src="https://img.shields.io/badge/%E8%AE%B8%E5%8F%AF-AGPL--3.0%20%2B%20%E7%B4%A0%E6%9D%90%E7%8B%AC%E7%AB%8B%E8%AE%B8%E5%8F%AF-CF3080?style=flat-square"></a>
  <a href="https://github.com/ShinoyukiMiyako/Petalfall"><img alt="星标数" src="https://img.shields.io/github/stars/ShinoyukiMiyako/Petalfall?label=%E6%98%9F%E6%A0%87&amp;color=CF3080&amp;style=flat-square"></a>
</p>

<p align="center">
  <a href="#下载与更新通道"><b>下载</b></a>
  &nbsp;·&nbsp;
  <a href="https://petalfall.org"><b>官网</b></a>
  &nbsp;·&nbsp;
  <a href="https://petalfall.org/docs/"><b>使用文档</b></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/ShinoyukiMiyako/Petalfall/issues"><b>问题反馈</b></a>
  &nbsp;·&nbsp;
  <a href="CONTRIBUTING.md"><b>参与贡献</b></a>
</p>

<p align="center">
  <a href="https://petalfall.org"><img src="https://petalfall.org/readme/home.webp" alt="落樱的主页：问候卡、继续游玩、最近实例与游玩日历，背景有飘落的花瓣" width="840"></a>
</p>

落樱（Petalfall）是一款开源的 Minecraft: Java 版启动器，目前支持 Windows 10 / 11，界面提供简体中文、英文与繁体中文（台湾用语）。

> Petalfall is an open-source launcher for Minecraft: Java Edition, built with Tauri 2, a Rust backend and a React front end. Players sign in with their own Microsoft account through the standard OAuth 2.0 device code flow. The launcher downloads and installs the game, Java runtimes, mod loaders, mods and modpacks, and launches the game. It does not bypass, weaken or disable any authentication, licensing or security check, and it follows the Minecraft EULA.

## 功能

<table>
<tr>
<td width="50%" valign="top">

**账户**

- 微软正版、离线、外置登录三类账户
- 令牌用 Windows DPAPI 加密存在本机
- 账户页可更换皮肤，微软账户可切换披风
- 断网或登录服务故障时可离线进单人

</td>
<td width="50%" valign="top">

**实例与 Java**

- 原版与 Fabric、Quilt、Forge、NeoForge 实例
- 新建原版、Forge 或 NeoForge 实例可同时安装 OptiFine
- 导入 Prism、MultiMC 等启动器的实例
- 自动探测并按版本挑选 Java，缺少时下载
- 可设全局默认的窗口、JVM 参数与环境变量

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Mod 与资源**

- 同时搜索 Modrinth 与 CurseForge，支持中文名搜索，地图来自 CurseForge
- 安装前判定兼容，自动装上必需前置
- 检查更新、逐项看更新日志、可回滚
- 「资源」标签管理资源包与光影，可更新
- 「资源库」让实例共用资源包与光影，并汇总截图

</td>
<td width="50%" valign="top">

**整合包**

- 导入 Modrinth、CurseForge、MCBBS、HMCL、MultiMC 格式
- 平台整合包可就地更新，可回到上一版
- 实例可导出成 `.mrpack`
- 服主发布[服务器整合包](https://petalfall.org/docs/subscriptions/)，玩家订阅后自动同步；也可以授权一次，让 AI 助手用安装目录里的 `petalfall-cli.exe` 发布新版

</td>
</tr>
<tr>
<td width="50%" valign="top">

**存档**

- 游戏退出后自动备份存档
- 可手动备份、恢复、导出成 zip
- 「从备份恢复」可找回已删除的存档
- 存档行「数据包…」可启停、更新数据包

</td>
<td width="50%" valign="top">

**下载**

- 分块并发、断点续传，校验 sha1
- 官方源与 BMCLAPI 镜像先测速，快的在前
- 中途慢到几乎不动时换节点续传
- 可限制下载速度，任务可暂停与继续

</td>
</tr>
<tr>
<td width="50%" valign="top">

**启动与排查**

- 启动时显示分阶段进度与实时游戏日志
- 从存档行进入世界，从主页固定服务器直接加入
- 崩溃后分析日志与崩溃报告，给出修复建议
- 导出的诊断包里令牌、玩家名与 IP 换成标记

</td>
<td width="50%" valign="top">

**界面与其他**

- 游戏语言跟随 Windows 显示语言
- 主页显示资讯与服务器状态，可自定义背景外观
- 可管理多个游戏目录
- 启动器可自我更新，可选更新通道

</td>
</tr>
</table>

## 界面一览

<table>
<tr>
<td align="center" width="33%"><img src="https://petalfall.org/readme/library.webp" alt="实例库：按加载器筛选的实例卡片网格" width="240"><br><sub>实例库</sub></td>
<td align="center" width="33%"><img src="https://petalfall.org/readme/mods.webp" alt="Mod 管理：来源、版本、启用开关与可更新提示" width="240"><br><sub>Mod 管理</sub></td>
<td align="center" width="33%"><img src="https://petalfall.org/readme/pack-follow.webp" alt="实例概览的整合包卡片：Modrinth 来源、跟随更新与新版本提示" width="240"><br><sub>整合包跟随更新</sub></td>
</tr>
<tr>
<td align="center" width="33%"><img src="https://petalfall.org/readme/accounts.webp" alt="账户页：微软账户卡片，以及离线与外置登录入口" width="240"><br><sub>账户</sub></td>
<td align="center" width="33%"><img src="https://petalfall.org/readme/crash.webp" alt="崩溃分析：日志命中行与调高内存的建议" width="240"><br><sub>崩溃分析</sub></td>
<td align="center" width="33%"><img src="https://petalfall.org/readme/settings.webp" alt="外观设置：明暗模式、强调色与界面缩放" width="240"><br><sub>外观设置</sub></td>
</tr>
</table>

## 下载与更新通道

- **官网**：<https://petalfall.org>，首页的下载按钮直接提供最新的正式版安装程序。
- **GitHub Releases**：打开 [GitHub Releases](https://github.com/ShinoyukiMiyako/Petalfall/releases)，选择标有 `Latest`（标题为「正式版 <版本>」）的最新正式版，下载并运行 `Petalfall-Installer-<版本>-x64.exe`。它被安全软件拦下时，改用同一个 Release 里的 NSIS 安装包 `Petalfall_<版本>_x64-setup.exe`。

> [!IMPORTANT]
> 安装包没有代码签名，Windows 可能提示「Windows 已保护你的电脑」：确认文件来自官网或本仓库的 Releases 页后，点「更多信息」，再点「仍要运行」。核对 SHA-256 的步骤见 [SECURITY.md](SECURITY.md)。

**一台机器只装一个通道。** 几个通道是同一个应用：同一个安装位置、同一个卸载项、同一份数据（账户、设置、托管的 Java 等）。装另一个通道的包，就是把现在装的换掉，不会并排多出一个。

<details>
<summary><b>三个通道的区别、更新通道与换通道</b></summary>

落樱分通道发布，「设置 · 关于」里的标签写着装的是哪个通道。日常使用建议安装正式版。

**预览版**

- 出自：dev 分支，每合入一次就自动发一版，改动最先到，也最可能有问题
- 版本号：`X.Y.0-dev.N`
- 自更新：默认按预览版检查更新，可在「设置 · 关于」里改
- 安装包：官网 <https://petalfall.org>，或 GitHub 上滚动更新的预发布 `dev-build`（只留最新一版）

**测试版**

- 出自：beta 分支，从 dev 上已经作为预览版发过、验过的提交晋级而来，发得比预览版少
- 版本号：`X.Y.0-beta.N`，从 `1.0.0-beta.1` 开始
- 自更新：默认按测试版检查更新，可在「设置 · 关于」里改
- 安装包：官网 <https://petalfall.org>，或 [GitHub Releases](https://github.com/ShinoyukiMiyako/Petalfall/releases) 上每版一个预发布 `v<版本>`（标题为「测试版 <版本>」），永久保留，附有 `SHA256SUMS`

**正式版**

- 出自：main 分支，同一基础号的最后一个测试版从 beta 晋级而来，源码与它相同
- 版本号：`X.Y.Z`，从 `1.0.0` 开始；补丁版本只发正式版
- 自更新：默认按正式版检查更新，可在「设置 · 关于」里改
- 安装包：官网 <https://petalfall.org>，或 GitHub Releases 上每版一个 `v<版本>`（不是预发布，标为 Latest，标题为「正式版 <版本>」），永久保留，附有 `SHA256SUMS`

**更新通道。** 落樱按「设置 · 关于」里选的「更新通道」检查更新，没选过时按装的那个通道。选了哪条线，就收那条线和比它更稳的线上更新的版本：比如测试版用户在正式版发布时会收到同号的正式版，装上之后仍按测试版检查更新。比所选更快的线上的版本不会自己找上门来。

**换通道。** 在落樱「设置 · 关于」的「更新通道」里选：

- 换到更快的通道（测试版换预览版）：下次检查就收到那条线的新版本，和普通更新一样装上。
- 换到更稳的通道（预览版换测试版）：现在的版本先留着，等那条线追上来再换过去，在那之前收不到更新。卡片上写着要等到哪个正式版。
- 想马上换到更稳的通道：运行那个通道的安装包（测试版要用 1.0.0-beta.3 或更新的），已安装页会给出「切换到测试版」，账户和游戏文件都留着。这台电脑上的数据被更新的版本用过、这个安装包读不了时，安装程序会拦下并说明该装哪一版。也可以在「更新通道」下面「立即切换到测试版」那一行点「切换到测试版…」，在落樱里直接切换。

比它更早的测试版安装包（包括 1.0.0-beta.1、1.0.0-beta.2）不认这套检查，不要拿它们覆盖安装。

</details>

## 文档与反馈

- **使用文档**：<https://petalfall.org/docs/>，其中有[整合包订阅](https://petalfall.org/docs/subscriptions/)与[插件](https://petalfall.org/docs/plugins/)两个分区。
- **问题反馈**：<https://github.com/ShinoyukiMiyako/Petalfall/issues>。安全漏洞请不要公开提交，按 [SECURITY.md](SECURITY.md) 私密报告。

落樱的「设置 · 关于」里同样有「使用文档」与「问题反馈」两个入口。

### 使用须知、隐私与安全

- [使用须知](docs/usage-notice.md)：落樱做什么、不做什么，下载来源、账户与免责的说明。官方发布的程序第一次启动时会先请你确认它。
- [隐私说明](docs/privacy.md)：落樱联网访问哪些地址、在你的电脑上存了什么，以及怎样删除这些数据。
- [SECURITY.md](SECURITY.md)：怎样私密报告安全漏洞，以及怎样核对安装包。

使用须知与隐私说明也可以在应用的「设置 · 关于」里查看。

## 参与贡献

落樱的桌面端基于 Tauri 2，后端逻辑用 Rust 编写，界面用 React。提交 Pull Request 之前请先读 [CONTRIBUTING.md](CONTRIBUTING.md)，其中写明了关联 issue、目标分支与改动大小的要求；向本项目提交贡献前要先签署[贡献者许可协议（CLA）](CLA.md)。分层、IPC 约定与磁盘布局见 [docs/architecture.md](docs/architecture.md)。

<details>
<summary><b>从源码构建</b></summary>

**技术栈**

| 层 | 选型 |
| --- | --- |
| 桌面外壳 | Tauri 2（Windows 上使用 WebView2） |
| 前端 | React 19、TypeScript 5.8、Vite 7、Tailwind CSS 4、framer-motion 12 |
| 后端 | Rust（edition 2024 / 2021）、tokio、reqwest + rustls、serde、thiserror |
| 测试 | cargo test、wiremock；vitest + jsdom |

**开发环境**

- Windows 10 / 11，系统装有 WebView2 运行时
- Rust 稳定版，需要 1.95 及以上（workspace 使用 edition 2024）
- Node.js 与 pnpm（本工程用 Node.js 24、pnpm 10 验证）
- Tauri 2 的系统依赖，见 Tauri 官方文档中 Windows 一节的「Prerequisites」

**快速开始**

```bash
git clone <仓库地址>
cd <仓库目录>/app
pnpm install

# 只看界面：浏览器打开 http://localhost:1420，IPC 走内置的模拟后端
pnpm dev

# 完整应用：编译 Rust 后端并打开桌面窗口
pnpm tauri dev

# 打包安装程序
pnpm tauri build
```

`pnpm dev` 不需要编译 Rust。前端发现自己不在 Tauri 窗口里运行时，所有命令都改走 `app/src/ipc/mock` 里的模拟实现，调界面和跑前端测试都用这条路径。

`pnpm tauri dev` 直接加载开发服务器，不注入内容安全策略；涉及策略或能力文件的改动用 `pnpm tauri build --debug --no-bundle` 的构建验证。在真机上验证时，把 `LOCALAPPDATA`、`APPDATA` 与 `WEBVIEW2_USER_DATA_FOLDER` 指到临时目录，免得改动本机的真实配置、账户与实例（见 `docs/architecture.md` 的「内容安全策略与能力」）。

**常用命令**

在仓库根目录执行（Rust）：

| 命令 | 作用 |
| --- | --- |
| `bash plugin-runtime/build.sh` | 编出插件运行时的 WASM 模块，跑 Rust 测试之前要先有它（Windows 上在 Git Bash 里运行，首次会下载 wasi-sdk） |
| `cargo test --workspace` | 全部 Rust 单元测试与集成测试 |
| `cargo clippy --workspace --all-targets` | 静态检查 |
| `cargo run -p petalfall-cli -- --help` | 命令行：版本清单、安装、登录、离线启动、资源搜索，以及给脚本与 AI 助手发布服务器整合包的 `pack` 命令（步骤见 `pack --help`） |

在 `app/` 下执行（前端）：

| 命令 | 作用 |
| --- | --- |
| `pnpm typecheck` | TypeScript 类型检查 |
| `pnpm test` | vitest 单元测试与组件测试 |
| `pnpm lint:tokens` | 设计令牌与依赖方向守卫（见下文） |
| `pnpm build` | 构建前端产物到 `app/dist`，不做类型检查（类型检查用 `pnpm typecheck`） |
| `pnpm check` | 依次执行 typecheck、test、lint:tokens |

**目录结构、测试与守卫**

后端按依赖方向分成 `crates/` 下的各层 crate；桌面应用在 `app/`，其中 React 前端在 `app/src/`，Tauri 外壳在 `app/src-tauri/`，安装引导程序在 `app/src-tauri-setup/`；插件运行时 WASM 模块的源码与构建脚本在 `plugin-runtime/`。

Rust 侧各 crate 自带单元测试，涉及网络的流程用 wiremock 在本地模拟；前端用 vitest。`pnpm lint:tokens` 用纯文本扫描检查字面色值、目录间的依赖方向、Emoji、产品名字面量等问题，每条规则都有正反例。细则见 [docs/architecture.md](docs/architecture.md) 的「测试与守卫」。

</details>

<details>
<summary><b>配置与数据目录</b></summary>

| 来源 | 说明 |
| --- | --- |
| `PETALFALL_MSA_CLIENT_ID` | 微软登录 client_id。构建时设置会内嵌进二进制，运行期设置会覆盖内嵌的值，`config.json` 里的 `msa_client_id`（「设置 · 常规 · 高级」）又优先于两者。三处都没有时微软登录显示为不可用，登录报 `MsaClientIdMissing`。仓库里不放这个值，见下文「微软登录与 fork」 |
| `PETALFALL_OFFICIAL_BUILD` | 构建时环境变量，标明这是落樱官方发布的构建，取值不论，设了就算。设了它，`PETALFALL_MSA_CLIENT_ID` 或 `PETALFALL_CURSEFORGE_API_KEY` 没设或只有空白时编译直接失败，不会打出微软登录或 CurseForge 不可用的包；dev 分支的 CI 三个都设。fork 与本机构建不用设，没设时「设置 · 关于」的通道标写「本机构建」，不按版本号推 |
| `PETALFALL_CURSEFORGE_API_KEY` | CurseForge API key，优先读运行期环境变量，其次读构建时嵌入的值，API 请求与 CDN 下载都用它（打开「自动下载受限的 CurseForge 文件」后按文件编号拼出地址的下载除外，这类请求不带 key）。两处都没有时 CurseForge 源会被明确禁用；Modrinth 的搜索与安装不受影响，但 `.mrpack` 里有文件只有 forgecdn 地址时，导入会在准备阶段报 `curseforge_key_missing`（每个文件都另有别的地址时照常导入，forgecdn 那个地址失败后换备用地址）。CDN 拒绝这个 key 时下载任务直接失败（`curseforge_key_rejected`），不换源重试。dev 构建由 CI 从仓库 secret `PETALFALL_CURSEFORGE_API_KEY` 注入；fork 与自行构建请用自己在 CurseForge for Studios 控制台申请的 key |
| `tauri.conf.json` 的 `plugins.updater` | 自更新需要在发布构建里配置签名公钥，并打开 `requireSignedVersion`，仓库里的配置两项都不带，由 CI 打包时按通道写入。没有公钥、没打开 `requireSignedVersion` 时，或在 debug 构建里，自更新显示为不可用。签名、清单地址、下载源与 CI 的发布链路见 [docs/architecture.md](docs/architecture.md) 的「自更新的清单与下载源」 |

数据目录存放配置、加密凭据、任务日志、托管 Java、新实例的默认设置（`templates/default/`）与日志。可执行文件所在目录可写时使用该目录（便携模式），否则使用 `%LOCALAPPDATA%\Petalfall`。目录里已有读得进来的 `config.json` 时数据就在这里，即使这次写不进去也不换地方，启动后提示原因。debug 构建一律不走便携模式。存档备份不在数据目录里，放在游戏目录的 `.petalfall/backups/` 下。

</details>

<details>
<summary><b>微软登录与 fork</b></summary>

源码里不再写死落樱的微软登录 client_id，dev 构建由 CI 从仓库变量 `PETALFALL_MSA_CLIENT_ID` 注入（更早的提交和已发布的包里仍能看到它）。Minecraft 服务按 client_id 审批启动器，审批记在注册者名下，这个应用被滥用时可能整个被停用，所有落樱用户都会登不了。所以修改过代码的 fork 和自行构建的版本，请使用自己的应用：

1. 在 Azure 门户注册应用，受支持的账户类型选「仅个人 Microsoft 帐户」，在「身份验证」里打开「允许公共客户端流」，不需要客户端密码。
2. 用 Mojang 的表单 <https://aka.ms/mce-reviewappid> 申请 Minecraft 服务的访问审批。没通过时登录走到最后一步会报 `AppNotApproved`。
3. 构建时设置 `PETALFALL_MSA_CLIENT_ID`，或者在「设置 · 常规 · 高级」里填入。

数据落在 `%LOCALAPPDATA%` 下时（不是便携模式，或者是 debug 构建），目录名取自 `petalfall-base` 的 `brand::APP_NAME_EN`。fork 改了品牌名，数据目录随之分开，不会和落樱官方发布的版本共用配置与账户；没改的话，设置里填的 client_id 存在同一个 `config.json` 里，同机落樱官方发布的版本也会用它，可以在同一处清除。

请不要在这些版本里使用落樱的 client_id，包括从落樱发行包里取出的值。原样转发落樱官方发布的安装包不在此列。

向他人提供修改过代码的构建时，附加条款还要求改用不会与落樱混淆的名称与图标，见下文「品牌」与「许可」两节。

</details>

<details>
<summary><b>品牌</b></summary>

产品名只在两处定义，代码里其余地方都引用它们，不写字面量：

- 前端：`app/src/lib/app-info.ts` 中的 `APP_NAME`（落樱）、`APP_NAME_ZH_TW`（落櫻）、`APP_NAME_EN`（Petalfall）、`APP_SLUG`（petalfall）
- Rust：`petalfall-base` 的 `brand` 模块，提供宏 `app_name!`、`app_name_en!`、`app_slug!` 和同名常量。宏的形式可以放进 `concat!` 做编译期拼接

游戏目录里的元数据目录名由 `petalfall_instance::PETALFALL_META_DIR` 给出（`.petalfall`）。crate 名、Rust 类型名、IPC 事件名前缀 `petalfall://`、材质协议 `petalfall-tex` 与环境变量名 `PETALFALL_*` 直接写成字面量，不引用品牌常量。前四者只在同一份构建内部使用；环境变量名是对外接口，改名后机器上设着的旧名不再生效。

向他人提供修改版的构建产物时，附加条款要求改用不会混淆的名称，并换掉像素花瓣徽记与应用图标（[LICENSE-ADDITIONAL-TERMS.md](LICENSE-ADDITIONAL-TERMS.md) 第 3 节），上面这些内部标识符不在此列。改名从上面两处常量入手，两份 `tauri.conf.json` 与 `index.html`、`setup.html` 里的产品名各写一份，也要跟着改；徽记的母版是 `app/src/art/petal-mark.json`，换掉后运行 `pnpm build:icons` 重新生成 `app/src-tauri/icons/` 与安装向导的页眉图 `app/src-tauri/installer-header.bmp`。

</details>

## 许可

- **代码**：落樱的程序代码以 GNU Affero General Public License v3.0 授权，只授权第 3 版（SPDX：`AGPL-3.0-only`），全文见 [LICENSE](LICENSE)。
- **附加条款**：依 AGPL 第 7 条，代码另附三项条款：保留版权与署名声明；向他人提供修改版的构建产物时，须改用不会与「落樱」「Petalfall」混淆的名称与图标，并写明它不出自原作者；不授予名称与徽记的商标权。全文见 [LICENSE-ADDITIONAL-TERMS.md](LICENSE-ADDITIONAL-TERMS.md)。
- **素材**：应用图标、像素花瓣徽记等列在 [LICENSE-ASSETS.md](LICENSE-ASSETS.md) 里的原创美术与品牌素材不按 AGPL 授权，另以 [CC BY-NC-ND 4.0](https://creativecommons.org/licenses/by-nc-nd/4.0/deed.zh-hans) 授权：可以非商业地原样转发并署名，不得商用，不得分享改作后的版本（例外：[LICENSE-ASSETS.md](LICENSE-ASSETS.md) 第 10 节第二段所列的机械改动可以非商业地原样分享；只为向本仓库提出贡献，可以在 GitHub 上本仓库的 fork、分支与 PR 中公开其他修改，徽记母版与应用图标除外，期限与其他限制见该节）；安装包里的素材同样如此。适用的文件与署名方式见 [LICENSE-ASSETS.md](LICENSE-ASSETS.md)，协议法律文本见 [LICENSES/CC-BY-NC-ND-4.0.txt](LICENSES/CC-BY-NC-ND-4.0.txt)。
- **适用时间**：附加条款与素材许可按出处判断：从 https://github.com/ShinoyukiMiyako/Petalfall 加入这两个文件的那次提交及以它为祖先的提交取得的代码与素材，以及用它们构建的程序，都适用，复制进别的仓库、改写历史或删掉这两个文件也一样。从那次提交之前已经存在的提交或 dev.18 及之前的发行版取得的内容，仍按当时随附的许可，不受影响。
- **第三方**：依赖与字体按各自的许可，清单由 `app/scripts/third-party-licenses.mjs` 在构建时从依赖树生成，可以在应用的「设置 · 关于 · 第三方许可」里查看。官方发行版在构建时注入并内嵌的模组与整合包中文名对照表整理自 MC 百科（`mcmod.cn`），按 [CC BY-NC-SA 3.0 CN](https://creativecommons.org/licenses/by-nc-sa/3.0/cn/) 署名并共享（公开仓库仅保留摘要文件 `crates/petalfall-modplatform/data/mcmod-names.sha256`，自行克隆构建默认以空表编译；商用构建不得注入该表）。
- **贡献**：向本项目提交贡献前要先签署[贡献者许可协议（CLA）](CLA.md)，流程见 [CONTRIBUTING.md](CONTRIBUTING.md)。素材文件的贡献只经 CLA 授权维护者，被维护者合并进本仓库（定义见 LICENSE-ASSETS.md 第 2.1 节）后由维护者按 CC BY-NC-ND 4.0 发布，见 CONTRIBUTING.md 的「素材」一节。
- **Minecraft**：Minecraft 是 Mojang Studios 的商标。本项目与 Mojang、Microsoft 无关，也未获得它们的认可。
