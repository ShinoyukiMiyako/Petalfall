// 各处共用的基础文案：启动失败页、拼接文案的混排规则、页面与标签名、通道与加载器的叫法、实例名与用户名的校验提示。
// 这一份在最底层，不引用 copy/ 下的其他模块；两个以上主题要用的短语放在这里，免得主题之间互相引用绕成环。
// 文字在 common.<语言>.ts，这里按界面语言选表，另放挑句子的函数与不翻译的专名。

import type { ExtraLoaderKind } from "../domain/adapt";
import type { LoaderKind } from "../domain/types";
import type { ForeignLauncher } from "../ipc/foreign";
import type { UpdateChannel } from "../ipc/system";
import type { ReleaseChannel } from "../lib/app-info";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./common.en-US";
import * as zhCN from "./common.zh-CN";
import * as zhTW from "./common.zh-TW";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const {
  BOOT_FAILURE_COPY,
  SLOW_LOADING_HINT,
  ERROR_SCREEN_ACTIONS,
  PAGE_LABEL,
  INSTANCE_TAB_LABEL,
  SETTINGS_SECTION_LABEL,
  RELEASE_CHANNEL_LABEL,
  UNKNOWN_MOD_VERSION,
  FOREIGN_SETTING_FIELD_LABEL,
  INSTANCE_NAME_ERROR,
  INSTANCE_NAME_UNREADABLE,
  OFFLINE_NAME_COPY,
  REINSTALL_LOADER_LABEL,
  LOADER_LIBRARY_MISSING_REASON,
} = copy;

/** 旧文件查不到来源时后端写进历史文件的值：落了盘，不随界面语言变。 */
export const RECORDED_UNKNOWN_MOD_VERSION = zhCN.UNKNOWN_MOD_VERSION;

// ---------------------------------------------------------------- 中西文混排

const LATIN_EDGE = /[A-Za-z0-9]/;
const CJK_EDGE = /[㐀-鿿]/;

/**
 * 拼接文案片段：汉字与英文、数字相邻处补一个半角空格，全角标点两侧不加空格。只给简体与繁体的表用，英文的条目写成完整的句子。
 * 「日志指向」+「Mixin 注入失败」得到「日志指向 Mixin 注入失败」，「内存不足」+「与」+「Mixin…」得到「内存不足与 Mixin…」。
 */
export function joinMixed(...parts: string[]): string {
  let out = "";
  for (const part of parts) {
    if (part === "") continue;
    const last = out.slice(-1);
    const first = part.charAt(0);
    const needsSpace = (CJK_EDGE.test(last) && LATIN_EDGE.test(first)) || (LATIN_EDGE.test(last) && CJK_EDGE.test(first));
    out += needsSpace ? ` ${part}` : part;
  }
  return out;
}

// ---------------------------------------------------------------- 通道、加载器与其他启动器

// 后端通道名的映射与叫法放在这里而不放进 copy/updater：data-format 也要用，若从 updater 引，updater 引 notices、notices 引 tasks、
// tasks 引 data-format、data-format 又引 updater，绕成一圈。这几份有的在模块顶层就读别份的导出，成环时总有一种加载顺序读到未初始化的值。

/** 后端的通道名到界面的发布通道：dev 在界面上叫预览版。 */
export const RELEASE_CHANNEL_OF: Readonly<Record<UpdateChannel, ReleaseChannel>> = { dev: "preview", beta: "beta", stable: "stable" };

/** 后端通道名在界面上的叫法，与关于页的通道标同一套（RELEASE_CHANNEL_LABEL）。 */
export function updateChannelLabel(channel: UpdateChannel): string {
  return RELEASE_CHANNEL_LABEL[RELEASE_CHANNEL_OF[channel]];
}

/** 加载器的官方写法（英文专名保持官方大小写）。 */
export const LOADER_NAME: Readonly<Record<LoaderKind, string>> = {
  vanilla: copy.VANILLA_NAME,
  fabric: "Fabric",
  quilt: "Quilt",
  forge: "Forge",
  neoforge: "NeoForge",
};

/** 外部安装器写进版本的附加加载器，写法同上。 */
export const EXTRA_LOADER_NAME: Readonly<Record<ExtraLoaderKind, string>> = {
  optifine: "OptiFine",
  liteloader: "LiteLoader",
};

/** 其他启动器的产品名，原样显示；官方启动器按界面语言称呼。 */
export const FOREIGN_LAUNCHER_LABEL: Readonly<Record<ForeignLauncher, string>> = {
  prism: "Prism Launcher",
  multimc: "MultiMC",
  modrinth_app: "Modrinth App",
  curseforge: "CurseForge",
  official: copy.OFFICIAL_LAUNCHER_NAME,
};

// ---------------------------------------------------------------- 封面预设

/** 封面预设的名称，新建实例、整合包导入与实例设置换封面共用。漏配时直接抛，免得界面上出现 id 原文。 */
export function coverLabel(block: string): string {
  if (!Object.hasOwn(copy.COVER_LABEL, block)) throw new Error(`封面 ${block} 没有配中文名`);
  return copy.COVER_LABEL[block];
}
