// 引导程序界面文案的简体中文源表。只放文字：字符串，或只做插值与按有无换写法的函数；各条在哪里用见 copy.ts 的 SetupCopy。

import { APP_LICENSE, APP_NAME, APP_NAME_EN, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../lib/app-info";
import type { SetupCopy } from "./copy";

// 只说代码按 AGPL 开源：美术素材另按素材许可授权，说成整个程序都按 AGPL 就成了对素材的默示许可
const LEGAL_NOTE = `${APP_NAME}的代码按 ${APP_LICENSE} 及其附加条款开源，美术素材按 ${ASSET_LICENSE} 授权。不提供任何担保，可按协议转发。`;
const DATA_UNTOUCHED = "设置、账户与游戏文件保持不变。";
/** 换到更慢通道装上的是更早的版本：「换到」页确认之前与完成页说同一句。 */
const SWITCH_KEPT = (ci: string, cp: string) => `账户与游戏文件保持不变。${ci}中新增的设置项，在${cp}中更改设置后可能重置为默认值。`;
/** 覆盖安装换位置等于搬数据目录，这时不能叫人换文件夹。 */
const LOCKED_LOCATION = "已有安装的位置无法更改。";

export const SETUP_COPY: SetupCopy = {
  channel: { dev: "预览版", beta: "测试版", stable: "正式版" },
  frame: {
    minimize: "最小化",
    close: "关闭",
    closeBlocked: "安装过程中无法关闭",
    versionLine: (version) => `版本 ${version}`,
    legalLink: "协议与源代码",
  },
  welcome: {
    title: `将${APP_NAME}安装到此电脑`,
    lead: "下载、管理并启动 Minecraft: Java 版。Mod、存档与账户集中在一处。",
    interrupted: "上次安装未完成。",
    locationLabel: "安装位置",
    change: "更改",
    legalNote: LEGAL_NOTE,
    install: "安装",
  },
  location: {
    title: "选择安装位置",
    lead: "程序、设置、账户与默认游戏目录将存放在此位置。",
    inputLabel: "安装位置",
    browse: "浏览",
    shortcut: "创建桌面快捷方式",
    useDefault: "使用默认位置",
    back: "返回",
    installHere: "安装到此处",
    issue: {
      empty: "安装位置不能为空",
      relative: "请输入从盘符开始的完整路径",
      bang: "路径中不能包含「!」，否则 Java 无法读取该位置的游戏文件",
      forbidden: "此位置不适合存放程序与游戏文件，请选择其他文件夹",
      minecraft: `此处是游戏文件夹，不能用作安装位置。安装完成后，请在${APP_NAME}中将此文件夹添加为游戏目录`,
      network: "无法安装到网络位置，请选择本机磁盘",
      unwritable: "无法写入此位置，请选择有写入权限的文件夹",
      no_space: "此磁盘空间不足",
    },
    dataIncompatible: {
      named: (channel, writtenBy) => `此处的数据已由更高版本的${APP_NAME}使用，此安装包无法读取。请选择其他位置，或安装${channel} ${writtenBy} 或更高版本`,
      unnamed: `此处的数据已由更高版本的${APP_NAME}使用，此安装包无法读取。请选择其他位置，或安装更高版本`,
      unreadable: "无法解析此处的数据格式记录，请选择其他位置",
    },
    resume: "此处有之前的设置与游戏文件，安装后将继续使用。",
    nested: `此文件夹中已有其他文件，将新建 ${APP_NAME_EN} 子文件夹用于安装`,
    notEmpty: "此文件夹中已有其他文件，建议使用空文件夹",
    finalPath: (path) => `实际将安装到 ${path}`,
    space: (needed, free) => `需要约 ${needed}，此磁盘可用 ${free}`,
  },
  blocked: {
    title: `${APP_NAME}正在运行`,
    lead: `继续安装将直接结束${APP_NAME}，正在进行的下载与未保存的更改将丢失。请先关闭${APP_NAME}，关闭后将自动继续安装。`,
    checkAgain: "重新检查",
    back: "返回",
  },
  installing: {
    title: {
      fresh: () => `正在安装${APP_NAME}`,
      upgrade: (version) => `正在升级到 ${version}`,
      repair: () => `正在重新安装${APP_NAME}`,
      switch: (channel, version) => `正在切换到${channel} ${version}`,
    },
    phase: {
      unpack: "解压安装包",
      write: "写入文件",
      verify: "检查结果",
    },
    slow: "耗时比平时长。杀毒软件扫描时安装速度较慢",
    progressLabel: "安装进度",
  },
  done: {
    title: {
      fresh: () => "安装完成",
      upgrade: (version) => `已升级到 ${version}`,
      repair: () => "重新安装完成",
      switch: (channel, version) => `已切换到${channel} ${version}`,
    },
    firstRun: `首次打开时，${APP_NAME}将引导设置游戏目录、Java 与账户。`,
    kept: "设置、账户与游戏文件均已保留。",
    switchKept: SWITCH_KEPT,
    elevated: `安装程序以管理员身份运行，因此不会直接打开${APP_NAME}。请从开始菜单打开。`,
    open: `打开${APP_NAME}`,
    close: "关闭",
  },
  failed: {
    reason: {
      dir_unwritable: { title: "无法写入此位置", body: (_, recovery) => (recovery === "retry" ? `${LOCKED_LOCATION}请确认对此文件夹有写入权限后重试。` : "请选择有写入权限的文件夹后重试。") },
      disk_full: { title: "磁盘空间不足", body: (_, recovery) => (recovery === "retry" ? `${LOCKED_LOCATION}请释放磁盘空间后重试。` : "请释放磁盘空间或选择其他磁盘后重试。") },
      exe_in_use: { title: "程序文件被占用", body: () => `另一个程序正在使用${APP_NAME}的程序文件，无法覆盖。请关闭该程序后重试，占用情况见下方。` },
      extract_failed: { title: "无法解压安装包", body: () => "安装包可能已被杀毒软件拦截。请在杀毒软件中放行后重试，或重新下载安装包。" },
      payload_exit: { title: "安装未完成", body: (detail) => `安装程序提前退出，返回码 ${detail}。` },
      verify_failed: { title: "安装未完成", body: () => "安装程序报告成功，但安装后检查未通过。未通过的项目见下方。" },
    },
    channelRevert: (body) => `${body}如需留在原来的通道，请在${APP_NAME}的「设置 · 关于」中将更新通道改回。`,
    retry: "重试",
    changeLocation: "更换位置",
    openLog: "打开日志",
    report: "问题反馈",
    standardInstaller: "改用标准安装程序",
    back: "返回",
  },
  installed: {
    kind: {
      upgrade: {
        title: (installed) => `发现${APP_NAME} ${installed}`,
        lead: (_, payload) => `可升级到 ${payload}。${DATA_UNTOUCHED}`,
        cross: (cp, payload) => `可升级到${cp} ${payload}。${DATA_UNTOUCHED}升级后，${APP_NAME}将按设置中选择的更新通道检查更新。如未选择，则按${cp}检查。`,
        switching: (ci, installed, cp, payload) => `此电脑已安装${ci} ${installed}，可切换到${cp} ${payload}。切换后，${APP_NAME}将按${cp}检查更新。${DATA_UNTOUCHED}`,
      },
      same: {
        title: (installed) => `${APP_NAME} ${installed} 已安装`,
        lead: () => `重新安装可修复损坏的文件。${DATA_UNTOUCHED}`,
      },
      newer: {
        title: () => `此电脑上已安装更高版本的${APP_NAME}`,
        lead: {
          same_channel: (installed, payload) => `已安装 ${installed}，此安装包为版本更早的 ${payload}，无法安装。`,
          slower_channel: (ci, installed, cp, payload) =>
            `已安装${ci} ${installed}，此安装包为版本更早的${cp} ${payload}。自动更新不会以此方式切换通道，因此未安装。如需切换到${cp}，请直接运行${cp}的安装包。`,
          faster_channel: (ci, installed, cp, payload) =>
            `已安装${ci} ${installed}，此安装包为版本更早的${cp} ${payload}，无法以此方式切换。如需切换到${cp}，请在${APP_NAME}的「设置 · 关于」中将更新通道设为${cp}。${cp}发布比 ${installed} 更新的版本后，可在${APP_NAME}中检查更新并安装。`,
          unknown_channel: (installed, payload) => `已安装 ${installed}，此安装包为 ${payload}，无法安装更早的版本。`,
        },
      },
      broken: {
        title: () => "上次安装不完整",
        lead: () => `重新安装可补全缺失的文件。${DATA_UNTOUCHED}`,
      },
      switch: {
        title: (cp) => `切换到${cp}`,
        lead: (ci, installed, cp, payload) =>
          `此电脑已安装${ci} ${installed}，此安装包为版本更早的${cp} ${payload}。切换后，${APP_NAME}将按${cp}检查更新。${SWITCH_KEPT(ci, cp)}`,
      },
    },
    dataTooNew: {
      title: "此安装包无法读取当前数据",
      named: (channel, writtenBy, payload) =>
        `此电脑上的数据已由${channel} ${writtenBy} 使用，此安装包（${payload}）无法读取，因此未安装。${APP_NAME}的程序与数据均未改动。如需继续使用这些数据，请安装${channel} ${writtenBy} 或更高版本。`,
      unnamed: (payload) => `此电脑上的数据已由更高版本的${APP_NAME}使用，此安装包（${payload}）无法读取，因此未安装。${APP_NAME}的程序与数据均未改动。如需继续使用这些数据，请安装更高版本。`,
    },
    dataUnreadable: {
      title: "无法解析此电脑上的数据格式记录",
      lead: (path, reason) => `${path}：${reason}。无法判断此处的数据是否适用于此安装包，因此未安装。${APP_NAME}的程序与数据均未改动。反馈问题时，请附上此路径与原因。`,
      reason: {
        read_failed: (error) => `读文件出错：${error}`,
        not_json: (error) => `不是 JSON：${error}`,
        not_object: (found) => `不是 JSON 对象，而是${found}`,
        no_number: "缺 data_format",
        not_integer: (found) => `data_format 是${found}，不是整数`,
        out_of_range: (found) => `data_format 不是 1 到 4294967295 之间的整数：${found}`,
      },
      jsonKind: { null: "null", bool: "布尔值", number: "数字", string: "字符串", array: "数组", object: "对象" },
    },
    closedForUpdate: (lead) => `${lead}${APP_NAME}已为此次更新关闭，可在此处重新打开。`,
    locationLabel: "安装位置",
    update: "升级",
    switchTo: (cp) => `切换到${cp}`,
    reinstall: "重新安装",
    open: `打开${APP_NAME}`,
    legalNote: LEGAL_NOTE,
  },
  legal: {
    title: "协议与源代码",
    freeSoftware: `${APP_NAME}的程序代码是自由软件，可按 ${APP_LICENSE} 及附加条款转发与修改。程序代码按现状提供，不提供任何担保。`,
    documents: "协议原文",
    licenseHeading: "协议全文",
    englishOnly: "协议全文只有英文版",
    licenseFailed: "无法读取协议全文",
    termsHeading: "附加条款",
    termsFailed: "无法读取附加条款",
    assetsHeading: "素材许可",
    assetsFailed: "无法读取素材许可",
    chinesePrevails: "中文为准，附英文对照",
    sourceLink: "查看源代码",
    thirdPartyHeading: "第三方许可",
    thirdPartyLoading: "正在读取许可清单…",
    thirdPartyFailed: "无法读取第三方许可清单",
    // 版权符号写成转义：它在 Unicode 里属于 Extended_Pictographic，令牌守卫的 Emoji 规则按码位判断会把它算进去
    copyright: `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`,
    assets: `应用图标、像素花瓣徽记等列于素材许可中的美术素材另按 ${ASSET_LICENSE} 授权：可非商业地原样转发并署名，不可商用，也不可改作后发布。`,
    trademark: `Minecraft 是 Mojang Studios 的商标。${APP_NAME}是社区开源项目，与 Mojang Studios 和 Microsoft 无关联。`,
    back: "返回",
  },
  fatal: {
    title: "安装程序无法继续",
    lead: "请重新打开安装程序。错误原文见下方，反馈问题时请附上。",
    close: "关闭",
  },
};
