import { describe, expect, it } from "vitest";
import { APP_LICENSE, APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../lib/app-info";
import type { Channel, DataBlock, StampProblem } from "./contract";
import { COPY, dataWriter, formatBytes, modeTitle, pickLang, stampProblemText, type SetupCopy } from "./copy";

/** 把文案表里的全部字符串展开：函数代入样例参数后取结果，跨通道的说明最多要四个参数。 */
function strings(node: unknown): string[] {
  if (typeof node === "string") return [node];
  if (typeof node === "function") return [(node as (...args: string[]) => string)("1.2.3", "4.5.6", "7.8.9", "0.1.2")];
  if (node === null) return [];
  if (typeof node === "object") return Object.values(node).flatMap(strings);
  throw new Error(`文案表里有意外的值：${String(node)}`);
}

const LANGS = ["zh", "zh-TW", "en"] as const;

/** 没有占位的值不算空；每个键都要有内容。 */
const BLANK = (text: string) => text.trim() === "";

describe("pickLang", () => {
  it.each([
    ["zh", "zh"],
    ["zh-CN", "zh"],
    ["zh-SG", "zh"],
    ["ZH-cn", "zh"],
    ["zh_CN", "zh"],
    ["zh-TW", "zh-TW"],
    ["zh-HK", "zh-TW"],
    ["zh_MO", "zh-TW"],
    ["zh-Hant", "zh-TW"],
    ["zh-Hant-CN", "zh-TW"],
    // 写明了文字就不看地区
    ["zh-Hans-HK", "zh"],
    ["en-US", "en"],
    ["en", "en"],
    ["ja-JP", "en"],
    ["fr", "en"],
    ["zu", "en"],
  ] as const)("%s 走 %s", (language, lang) => {
    expect(pickLang(language)).toBe(lang);
  });

  it("空串抛错", () => {
    expect(() => pickLang("")).toThrow("系统语言是空串");
  });
});

describe("文案表", () => {
  it("英文表不含 CJK", () => {
    const leaks = strings(COPY.en).filter((text) => /[㐀-鿿　-〿＀-￯]/.test(text));
    expect(leaks).toEqual([]);
  });

  it.each(LANGS)("%s 表每个键都有内容", (lang) => {
    expect(strings(COPY[lang]).filter(BLANK)).toEqual([]);
  });

  it("产品名走常量，各语言的表用各自的名字", () => {
    expect(COPY["zh-TW"].welcome.title).toBe(`將${APP_NAME_ZH_TW}安裝到此電腦`);
    expect(strings(COPY["zh-TW"]).filter((text) => text.includes(APP_NAME))).toEqual([]);
    expect(COPY.zh.welcome.title).toBe(`将${APP_NAME}安装到此电脑`);
    expect(COPY.en.welcome.title).toBe(`Install ${APP_NAME_EN}`);
    expect(COPY.zh.done.open).toBe(`打开${APP_NAME}`);
    expect(COPY.en.done.open).toBe(`Open ${APP_NAME_EN}`);
  });

  it("提权时的提示只说不直接打开，不说从开始菜单打开就是普通权限", () => {
    // UAC 关着的电脑上所有进程都带管理员权限，从开始菜单打开也一样
    expect(COPY.zh.done.elevated).toBe(`安装程序以管理员身份运行，因此不会直接打开${APP_NAME}。请从开始菜单打开。`);
    expect(COPY.en.done.elevated).toBe(`Setup is running as administrator, so it won't open ${APP_NAME_EN} for you. Open it from the Start menu.`);
  });

  it("法律声明写明代码与素材各自的协议、无担保和可转发", () => {
    expect(COPY.zh.welcome.legalNote).toBe(`${APP_NAME}的代码按 ${APP_LICENSE} 及其附加条款开源，美术素材按 ${ASSET_LICENSE} 授权。不提供任何担保，可按协议转发。`);
    expect(COPY.en.welcome.legalNote).toBe(
      `${APP_NAME_EN}'s code is open source under ${APP_LICENSE} with additional terms, and its art assets are licensed under ${ASSET_LICENSE}. It comes with no warranty. You may redistribute it under those licenses.`,
    );
    expect(COPY.zh.installed.legalNote).toBe(COPY.zh.welcome.legalNote);
    expect(COPY.en.installed.legalNote).toBe(COPY.en.welcome.legalNote);
  });

  it.each(LANGS)("%s 表的版本号落进标题和说明", (lang) => {
    const copy: SetupCopy = COPY[lang];
    // 左栏只写版本号：代码与素材许可不同，单写一个许可名会被读成整个程序都按它授权
    expect(copy.frame.versionLine("0.2.0")).toBe(lang === "en" ? "Version 0.2.0" : "版本 0.2.0");
    expect(copy.installing.title.upgrade("0.2.0")).toContain("0.2.0");
    expect(copy.done.title.upgrade("0.2.0")).toContain("0.2.0");
    expect(copy.installed.kind.upgrade.title("0.1.0")).toContain("0.1.0");
    expect(copy.installed.kind.upgrade.lead("0.1.0", "0.2.0")).toContain("0.2.0");
    expect(copy.installed.kind.same.title("0.1.0")).toContain("0.1.0");
    const newer = copy.installed.kind.newer.lead.same_channel("0.3.0", "0.2.0");
    expect(newer).toContain("0.3.0");
    expect(newer).toContain("0.2.0");
  });

  it.each(LANGS)("%s 表的退出码落进说明", (lang) => {
    expect(COPY[lang].failed.reason.payload_exit.body("2", "retry")).toContain("2");
  });

  it("英文表的写不进和盘满也按退路说话", () => {
    const { dir_unwritable, disk_full } = COPY.en.failed.reason;
    expect(dir_unwritable.body("x", "change_location")).toBe("Choose a folder you can write to, then try again.");
    expect(dir_unwritable.body("x", "retry")).toBe("The existing install can't move. Make sure you can write to this folder, then try again.");
    expect(disk_full.body("x", "change_location")).toBe("Free up some space or choose another drive, then try again.");
    expect(disk_full.body("x", "retry")).toBe("The existing install can't move. Free up some space, then try again.");
  });

  it.each(LANGS)("%s 表说另建文件夹时写出它的名字", (lang) => {
    expect(COPY[lang].location.nested).toContain(APP_NAME_EN);
  });

  it("空间提示带上两个数", () => {
    expect(COPY.zh.location.space("40 MB", "12.0 GB")).toBe("需要约 40 MB，此磁盘可用 12.0 GB");
    expect(COPY.en.location.space("40 MB", "12.0 GB")).toBe("Needs about 40 MB, 12.0 GB free on this drive");
  });

  // 附加条款第 2 节把协议页算作引导程序的适当法律声明，版权行只在这一处，各语言同一行，与关于页的写法相同
  it("版权行只出现在协议页，各语言都是同一个持有人与年份", () => {
    const line = `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`;
    expect(line).toBe("Copyright \u00A9 2026 Shinoyuki_Miyako");
    for (const lang of LANGS) {
      expect(COPY[lang].legal.copyright).toBe(line);
      expect(strings(COPY[lang]).filter((text) => /copyright|版权|版權|\(C\)/i.test(text))).toEqual([line]);
    }
  });

  // 换通道用不着卸载，往更早的版本装也不叫降级、回退：「降级」在启动器里另有所指，这些话冻结在发出去的安装包里改不了
  it("各语言的表都不教人卸载，也不说降级、回退", () => {
    expect(strings(COPY.zh).filter((text) => /卸载|降级|回退/.test(text))).toEqual([]);
    expect(strings(COPY["zh-TW"]).filter((text) => /解除安裝|移除|降級|降版|回復/.test(text))).toEqual([]);
    expect(strings(COPY.en).filter((text) => /uninstall|downgrade|roll ?back/i.test(text))).toEqual([]);
  });
});

// 下面的版本与通道取自换通道的几种典型情形：测试版双击预览版、测试版双击同号正式版、预览版双击更早的测试版等
describe("换通道与数据拦截的文案", () => {
  const PATH = `E:\\${APP_NAME_EN}\\data-format.json`;

  it("通道名另放一份，每种语言三个", () => {
    expect(COPY.zh.channel).toEqual({ dev: "预览版", beta: "测试版", stable: "正式版" });
    expect(COPY["zh-TW"].channel).toEqual({ dev: "預覽版", beta: "測試版", stable: "正式版" });
    expect(COPY.en.channel).toEqual({ dev: "Preview", beta: "Beta", stable: "Stable" });
  });

  it("繁体：换到更慢通道、四种不能装的原因里跨通道的一种、数据拦截与失败页的补句", () => {
    const { installed, failed, installing } = COPY["zh-TW"];
    expect(installed.kind.switch.lead("預覽版", "1.1.0-dev.61", "測試版", "1.0.0-beta.5")).toBe(
      `此電腦已安裝預覽版 1.1.0-dev.61，此安裝檔為較舊的測試版 1.0.0-beta.5。切換後，${APP_NAME_ZH_TW}將依測試版檢查更新。帳號與遊戲檔案保持不變。預覽版中新增的設定項目，在測試版中變更設定後可能重設為預設值。`,
    );
    expect(installed.kind.newer.lead.faster_channel("正式版", "1.0.0", "測試版", "1.0.0-beta.4")).toBe(
      `已安裝正式版 1.0.0，此安裝檔為較舊的測試版 1.0.0-beta.4，無法以此方式切換。如需切換至測試版，請在${APP_NAME_ZH_TW}的「設定 > 關於」中將更新通道設為測試版。測試版發布比 1.0.0 新的版本後，可在${APP_NAME_ZH_TW}中檢查更新並安裝。`,
    );
    expect(installed.dataTooNew.named("預覽版", "1.1.0-dev.61", "1.0.0-beta.5")).toBe(
      `此電腦上的資料已由預覽版 1.1.0-dev.61 使用，此安裝檔（1.0.0-beta.5）無法讀取，因此未安裝。${APP_NAME_ZH_TW}的程式與資料均未變動。如需繼續使用這些資料，請安裝預覽版 1.1.0-dev.61 或更新的版本。`,
    );
    expect(failed.channelRevert(failed.reason.payload_exit.body("2", "retry"))).toBe(`安裝程式提前結束，結束代碼 2。如需留在原本的通道，請在${APP_NAME_ZH_TW}的「設定 > 關於」中將更新通道改回。`);
    expect(modeTitle(COPY["zh-TW"], installing.title, "switch", "beta", "1.0.0-beta.5")).toBe("正在切換至測試版 1.0.0-beta.5");
  });

  it("中文：已安装页的跨通道升级、换到某通道与四种不能装的原因", () => {
    const { kind, switchTo } = COPY.zh.installed;
    expect(kind.upgrade.switching("测试版", "1.0.0-beta.3", "预览版", "1.0.0-dev.60")).toBe(
      `此电脑已安装测试版 1.0.0-beta.3，可切换到预览版 1.0.0-dev.60。切换后，${APP_NAME}将按预览版检查更新。设置、账户与游戏文件保持不变。`,
    );
    expect(kind.upgrade.cross("正式版", "1.0.0")).toBe(`可升级到正式版 1.0.0。设置、账户与游戏文件保持不变。升级后，${APP_NAME}将按设置中选择的更新通道检查更新。如未选择，则按正式版检查。`);
    expect(kind.switch.title("测试版")).toBe("切换到测试版");
    expect(switchTo("测试版")).toBe("切换到测试版");
    expect(kind.switch.lead("预览版", "1.1.0-dev.61", "测试版", "1.0.0-beta.5")).toBe(
      `此电脑已安装预览版 1.1.0-dev.61，此安装包为版本更早的测试版 1.0.0-beta.5。切换后，${APP_NAME}将按测试版检查更新。账户与游戏文件保持不变。预览版中新增的设置项，在测试版中更改设置后可能重置为默认值。`,
    );
    expect(kind.newer.title("1.0.0-dev.60")).toBe(`此电脑上已安装更高版本的${APP_NAME}`);
    expect(kind.newer.lead.same_channel("1.0.0-dev.60", "1.0.0-dev.55")).toBe("已安装 1.0.0-dev.60，此安装包为版本更早的 1.0.0-dev.55，无法安装。");
    expect(kind.newer.lead.slower_channel("预览版", "1.1.0-dev.61", "测试版", "1.0.0-beta.5")).toBe(
      "已安装预览版 1.1.0-dev.61，此安装包为版本更早的测试版 1.0.0-beta.5。自动更新不会以此方式切换通道，因此未安装。如需切换到测试版，请直接运行测试版的安装包。",
    );
    expect(kind.newer.lead.faster_channel("正式版", "1.0.0", "测试版", "1.0.0-beta.4")).toBe(
      `已安装正式版 1.0.0，此安装包为版本更早的测试版 1.0.0-beta.4，无法以此方式切换。如需切换到测试版，请在${APP_NAME}的「设置 · 关于」中将更新通道设为测试版。测试版发布比 1.0.0 更新的版本后，可在${APP_NAME}中检查更新并安装。`,
    );
    expect(kind.newer.lead.unknown_channel("0.3.0-rc.1", "0.2.0")).toBe("已安装 0.3.0-rc.1，此安装包为 0.2.0，无法安装更早的版本。");
  });

  it("英文：已安装页的跨通道升级、换到某通道与四种不能装的原因", () => {
    const { kind, switchTo } = COPY.en.installed;
    expect(kind.upgrade.switching("Beta", "1.0.0-beta.3", "Preview", "1.0.0-dev.60")).toBe(
      `Beta 1.0.0-beta.3 is installed. You can switch to Preview 1.0.0-dev.60, and ${APP_NAME_EN} will then check for Preview updates. Your settings, accounts, and game files are kept.`,
    );
    expect(kind.upgrade.cross("Stable", "1.0.0")).toBe(
      `You can update to Stable 1.0.0. Your settings, accounts, and game files are kept. Afterwards ${APP_NAME_EN} checks for updates on the update channel chosen in its settings, or on Stable if none was chosen.`,
    );
    expect(kind.switch.title("Beta")).toBe("Switch to Beta");
    expect(switchTo("Beta")).toBe("Switch to Beta");
    expect(kind.switch.lead("Preview", "1.1.0-dev.61", "Beta", "1.0.0-beta.5")).toBe(
      `Preview 1.1.0-dev.61 is installed, and this installer is for the earlier Beta 1.0.0-beta.5. After switching, ${APP_NAME_EN} checks for Beta updates. Your accounts, and game files are kept. Settings added in Preview may return to their defaults once you change settings in Beta.`,
    );
    expect(kind.newer.lead.same_channel("1.0.0-dev.60", "1.0.0-dev.55")).toBe("1.0.0-dev.60 is installed. This installer is for the earlier 1.0.0-dev.55, which can't be installed over it.");
    expect(kind.newer.lead.slower_channel("Preview", "1.1.0-dev.61", "Beta", "1.0.0-beta.5")).toBe(
      "Preview 1.1.0-dev.61 is installed, and this installer is for the earlier Beta 1.0.0-beta.5. Automatic updates don't switch channels this way, so nothing was installed. To move to Beta, run a Beta installer directly.",
    );
    expect(kind.newer.lead.faster_channel("Stable", "1.0.0", "Beta", "1.0.0-beta.4")).toBe(
      `Stable 1.0.0 is installed, and this installer is for the earlier Beta 1.0.0-beta.4. You can't switch this way. To move to Beta, choose Beta as the update channel in ${APP_NAME_EN} under Settings > About. Once Beta has a version newer than 1.0.0, you can check for updates in ${APP_NAME_EN} to install it.`,
    );
    expect(kind.newer.lead.unknown_channel("0.3.0-rc.1", "0.2.0")).toBe("0.3.0-rc.1 is installed. This installer is for 0.2.0, and an earlier version can't be installed over it.");
  });

  it("中文：数据拦截、读不懂与更新模式的补句", () => {
    const { dataTooNew, dataUnreadable, closedForUpdate } = COPY.zh.installed;
    expect(dataTooNew.title).toBe("此安装包无法读取当前数据");
    expect(dataTooNew.named("预览版", "1.1.0-dev.61", "1.0.0-beta.5")).toBe(
      `此电脑上的数据已由预览版 1.1.0-dev.61 使用，此安装包（1.0.0-beta.5）无法读取，因此未安装。${APP_NAME}的程序与数据均未改动。如需继续使用这些数据，请安装预览版 1.1.0-dev.61 或更高版本。`,
    );
    expect(dataTooNew.unnamed("1.0.0-beta.5")).toBe(
      `此电脑上的数据已由更高版本的${APP_NAME}使用，此安装包（1.0.0-beta.5）无法读取，因此未安装。${APP_NAME}的程序与数据均未改动。如需继续使用这些数据，请安装更高版本。`,
    );
    expect(dataUnreadable.title).toBe("无法解析此电脑上的数据格式记录");
    expect(dataUnreadable.lead(PATH, "缺 data_format")).toBe(
      `${PATH}：缺 data_format。无法判断此处的数据是否适用于此安装包，因此未安装。${APP_NAME}的程序与数据均未改动。反馈问题时，请附上此路径与原因。`,
    );
    expect(closedForUpdate("已安装 0.3.0，此安装包为 0.2.0，无法安装更早的版本。")).toBe(`已安装 0.3.0，此安装包为 0.2.0，无法安装更早的版本。${APP_NAME}已为此次更新关闭，可在此处重新打开。`);
  });

  it("英文：数据拦截、读不懂与更新模式的补句", () => {
    const { dataTooNew, dataUnreadable, closedForUpdate } = COPY.en.installed;
    expect(dataTooNew.title).toBe("This installer can't read your current data");
    expect(dataTooNew.named("Preview", "1.1.0-dev.61", "1.0.0-beta.5")).toBe(
      `The data on this computer has been used by Preview 1.1.0-dev.61, and this installer (1.0.0-beta.5) can't read it. Nothing was installed, and ${APP_NAME_EN}'s program files and data were left unchanged. To keep using this data, install Preview 1.1.0-dev.61 or later.`,
    );
    expect(dataTooNew.unnamed("1.0.0-beta.5")).toBe(
      `The data on this computer has been used by a newer version of ${APP_NAME_EN}, and this installer (1.0.0-beta.5) can't read it. Nothing was installed, and ${APP_NAME_EN}'s program files and data were left unchanged. To keep using this data, install a newer version.`,
    );
    expect(dataUnreadable.title).toBe("Can't read the data format record on this computer");
    expect(dataUnreadable.lead(PATH, "missing data_format")).toBe(
      `${PATH}: missing data_format. It's unclear whether this installer can use the data here, so nothing was installed and ${APP_NAME_EN}'s program files and data were left unchanged. Include this path and reason if you report the problem.`,
    );
    expect(closedForUpdate("0.3.0 is installed. This installer is for 0.2.0, and an earlier version can't be installed over it.")).toBe(
      `0.3.0 is installed. This installer is for 0.2.0, and an earlier version can't be installed over it. ${APP_NAME_EN} closed for the update. You can reopen it here.`,
    );
  });

  // 换到更慢的通道装上的是更早的版本，完成页不能照别的安装说设置均已保留
  it("完成页换到更慢通道的说明与「换到」页说的是同一句", () => {
    expect(COPY.zh.done.switchKept("预览版", "测试版")).toBe("账户与游戏文件保持不变。预览版中新增的设置项，在测试版中更改设置后可能重置为默认值。");
    expect(COPY.en.done.switchKept("Preview", "Beta")).toBe("Your accounts, and game files are kept. Settings added in Preview may return to their defaults once you change settings in Beta.");
    for (const lang of LANGS) {
      const copy = COPY[lang];
      const [ci, cp] = [copy.channel.dev, copy.channel.beta];
      expect(copy.installed.kind.switch.lead(ci, "1.1.0-dev.61", cp, "1.0.0-beta.5").endsWith(copy.done.switchKept(ci, cp))).toBe(true);
    }
  });

  it("中文：安装中、完成页换通道的标题与失败页的补句", () => {
    const { installing, done, failed } = COPY.zh;
    expect(installing.title.switch("测试版", "1.0.0-beta.5")).toBe("正在切换到测试版 1.0.0-beta.5");
    expect(done.title.switch("测试版", "1.0.0-beta.5")).toBe("已切换到测试版 1.0.0-beta.5");
    expect(failed.channelRevert("安装程序提前退出，返回码 2。")).toBe(`安装程序提前退出，返回码 2。如需留在原来的通道，请在${APP_NAME}的「设置 · 关于」中将更新通道改回。`);
  });

  it("英文：安装中、完成页换通道的标题与失败页的补句", () => {
    const { installing, done, failed } = COPY.en;
    expect(installing.title.switch("Beta", "1.0.0-beta.5")).toBe("Switching to Beta 1.0.0-beta.5");
    expect(done.title.switch("Beta", "1.0.0-beta.5")).toBe("Switched to Beta 1.0.0-beta.5");
    expect(failed.channelRevert("The installer quit early with code 2.")).toBe(
      `The installer quit early with code 2. To stay on your previous channel, change the update channel back in ${APP_NAME_EN} under Settings > About.`,
    );
  });

  it("选目录页被数据关拦下的三种说法", () => {
    const zh = COPY.zh.location.dataIncompatible;
    expect(zh.named("预览版", "1.1.0-dev.61")).toBe(`此处的数据已由更高版本的${APP_NAME}使用，此安装包无法读取。请选择其他位置，或安装预览版 1.1.0-dev.61 或更高版本`);
    expect(zh.unnamed).toBe(`此处的数据已由更高版本的${APP_NAME}使用，此安装包无法读取。请选择其他位置，或安装更高版本`);
    expect(zh.unreadable).toBe("无法解析此处的数据格式记录，请选择其他位置");
    const en = COPY.en.location.dataIncompatible;
    expect(en.named("Preview", "1.1.0-dev.61")).toBe(`The data here has been used by a newer version of ${APP_NAME_EN}, and this installer can't read it. Choose another location, or install Preview 1.1.0-dev.61 or later`);
    expect(en.unnamed).toBe(`The data here has been used by a newer version of ${APP_NAME_EN}, and this installer can't read it. Choose another location, or install a newer version`);
    expect(en.unreadable).toBe("The data format record here can't be read. Choose another location");
  });
});

describe("modeTitle", () => {
  const { installing, done } = COPY.zh;

  it("换到某个通道时说切换到，不看模式", () => {
    expect(modeTitle(COPY.zh, installing.title, "switch", "beta", "1.0.0-beta.5")).toBe("正在切换到测试版 1.0.0-beta.5");
    // 在「切换到」页上确认的升级，计划是 upgrade
    expect(modeTitle(COPY.zh, done.title, "upgrade", "dev", "1.0.0-dev.60")).toBe("已切换到预览版 1.0.0-dev.60");
  });

  it.each([
    ["fresh", `正在安装${APP_NAME}`],
    ["upgrade", "正在升级到 1.0.0"],
    ["repair", `正在重新安装${APP_NAME}`],
  ] as const)("不换通道时 %s 按模式说", (mode, title) => {
    expect(modeTitle(COPY.zh, installing.title, mode, null, "1.0.0")).toBe(title);
  });

  it("换通道安装却不知道换到哪个通道时抛错", () => {
    expect(() => modeTitle(COPY.zh, installing.title, "switch", null, "1.0.0-beta.5")).toThrow("换通道安装却没给出换到的通道");
  });
});

describe("dataWriter", () => {
  const block = (writtenBy: string | null, writtenByChannel: Channel | null): DataBlock => ({ problem: "too_new", path: "E:\\x\\data-format.json", recorded: 3, supported: 2, reason: null, writtenBy, writtenByChannel });

  it("版本与通道都给了时连同通道一起交出", () => {
    expect(dataWriter(block("1.1.0-dev.61", "dev"))).toEqual({ channel: "dev", version: "1.1.0-dev.61" });
  });

  it("没给版本时为 null，说明改用笼统的说法", () => {
    expect(dataWriter(block(null, null))).toBeNull();
  });

  it("给了版本却没给通道时抛错，不猜通道", () => {
    expect(() => dataWriter(block("1.1.0-dev.61", null))).toThrow("没给它的通道");
  });
});

// 同一句在后端的对话框里也有一份（petalfall-release 的 StampProblem::text），两边逐字相同
describe("stampProblemText", () => {
  it.each<[StampProblem, string, string, string]>([
    [{ kind: "read_failed", error: "os error 5" }, "读文件出错：os error 5", "the file couldn't be read: os error 5", "讀取檔案時發生錯誤：os error 5"],
    [{ kind: "not_json", error: "EOF" }, "不是 JSON：EOF", "not valid JSON: EOF", "不是 JSON：EOF"],
    [{ kind: "not_object", found: "array" }, "不是 JSON 对象，而是数组", "found an array instead of a JSON object", "不是 JSON 物件，而是陣列"],
    [{ kind: "no_number" }, "缺 data_format", "data_format is missing", "缺少 data_format"],
    [{ kind: "not_integer", found: "null" }, "data_format 是null，不是整数", "data_format is null, not an integer", "data_format 是 null，不是整數"],
    [
      { kind: "out_of_range", found: "0" },
      "data_format 不是 1 到 4294967295 之间的整数：0",
      "data_format isn't an integer from 1 to 4294967295: 0",
      "data_format 不是 1 到 4294967295 之間的整數：0",
    ],
  ])("%o", (problem, simplified, english, traditional) => {
    expect(stampProblemText(COPY.zh, problem)).toBe(simplified);
    expect(stampProblemText(COPY.en, problem)).toBe(english);
    expect(stampProblemText(COPY["zh-TW"], problem)).toBe(traditional);
  });
});

describe("formatBytes", () => {
  it.each([
    [1, "1 MB"],
    [1024 * 1024, "1 MB"],
    [1024 * 1024 + 1, "2 MB"],
    [40 * 1024 * 1024, "40 MB"],
    [1024 * 1024 * 1024 - 1, "1024 MB"],
    [1024 * 1024 * 1024, "1.0 GB"],
    [1.5 * 1024 * 1024 * 1024, "1.5 GB"],
  ])("%d 字节写成 %s", (bytes, text) => {
    expect(formatBytes(bytes)).toBe(text);
  });
});
