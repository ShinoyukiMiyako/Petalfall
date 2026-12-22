import { describe, expect, it } from "vitest";
import { hasGraphicsApi, memoryCapMb, memoryLowerTarget, memoryTarget, javaMajorFromDetail, isHeapReserveFailure, requiresLoaderVersion } from "../domain/rules";
import type { ExitCodeNoteDto } from "../ipc/diagnostics";
import { APP_NAME } from "../lib/app-info";
import { CRASH_PAGE_COPY, OVERVIEW_COPY } from "../pages/instance/copy";
import {
  CRASH_CATEGORIES,
  CRASH_CATEGORY,
  CRASH_COPY,
  CRASH_SOURCE_LABEL,
  crashCategoryLabel,
  crashClueLine,
  EXIT_CODE_COPY,
  isForgeBuiltinProvider,
  isJvmWarning,
  joinCrashLabels,
  jvmWarningCopy,
  LAUNCH_WARNING,
  LAUNCH_WARNING_CODES,
  launchWarningCopy,
  SESSION_COPY,
  type CrashExplainContext,
} from "./flows";

const BLANK: CrashExplainContext = { detail: null, currentJava: null, requiredJava: null, maxMemoryMb: null, exitCode: null, exitNote: null, graphicsApi: false };

const ACCESS_VIOLATION: ExitCodeNoteDto = { code: -1073741819, hex: "0xC0000005", kind: "access_violation", summary: "访问冲突" };
const STACK_OVERRUN: ExitCodeNoteDto = { code: -1073740791, hex: "0xC0000409", kind: "stack_buffer_overrun", summary: "紧急中止" };

describe("崩溃诊断文案", () => {
  it("17 类诊断按后端规则优先级排好，各有标签与标题", () => {
    expect(CRASH_CATEGORIES).toHaveLength(17);
    expect(new Set(CRASH_CATEGORIES).size).toBe(17);
    expect(CRASH_CATEGORIES.map((c) => crashCategoryLabel(c))).toEqual([
      "手动触发",
      "Java 版本不匹配",
      "内存不足",
      "JVM 参数有误",
      "缺少语言支持",
      "版本不符",
      "前置版本不匹配",
      "缺少前置",
      "OptiFine 不兼容",
      "Mixin 注入失败",
      "重复的 Mod",
      "本地库缺失",
      "Intel 显卡驱动",
      "显卡驱动",
      "文件损坏",
      "本机连接失败",
      "进程异常退出",
    ]);
    expect(CRASH_CATEGORY.out_of_memory.title).toBe("游戏内存不足");
    expect(CRASH_CATEGORY.graphics_driver.title).toBe("显卡驱动或图形 API 不可用");
    expect(CRASH_CATEGORY.missing_language_provider.title).toBe("Mod 需要的语言支持库未安装");
    expect(CRASH_CATEGORY.game_version_mismatch.title).toBe("Mod 要求其他游戏或加载器版本");
    expect(CRASH_CATEGORY.optifine_incompatible.title).toBe("OptiFine 与当前加载器不兼容");
    expect(CRASH_CATEGORY.intel_graphics_driver.title).toBe("Intel 集成显卡驱动出错");
    expect(CRASH_CATEGORY.native_crash.title).toBe("游戏进程异常退出");
  });

  it("本机连接失败：指向启动方式，不再让玩家去查 TEMP 存不存在", () => {
    expect(CRASH_CATEGORY.loopback_unavailable.explain(BLANK)).toBe(
      `使用网络的 Mod 无法启动。从 AI 工具、打包版终端等打包应用中启动${APP_NAME}时，写入临时目录的文件将被系统重定向，Java 无法连接自身。请从开始菜单直接打开${APP_NAME}后重试，或将环境变量 TEMP 更改到 AppData 之外。安全软件拦截时也会出现此问题。`,
    );
  });

  it("JVM 自己接住原生异常时按错误头里的异常码解释，不拿退出码 1 说事", () => {
    const generic: ExitCodeNoteDto = { code: 1, hex: "0x00000001", kind: "generic_failure", summary: "报错退出" };
    const fromHeader = CRASH_CATEGORY.native_crash.explain({ ...BLANK, detail: "0xC0000005", exitCode: 1, exitNote: generic });
    expect(fromHeader).toContain("JVM 记录了异常 0xC0000005（访问冲突）");
    expect(fromHeader).not.toContain("退出码");
    expect(CRASH_CATEGORY.native_crash.explain({ ...BLANK, detail: "0xC000001D", exitCode: 1, exitNote: generic })).toContain("JVM 记录了异常 0xC000001D，");
    // 退出码本身就是这个异常码：沿用退出码的写法
    expect(CRASH_CATEGORY.native_crash.explain({ ...BLANK, detail: "0xC0000005", exitCode: ACCESS_VIOLATION.code, exitNote: ACCESS_VIOLATION })).toMatch(/^退出码 0xC0000005（访问冲突）/);
  });

  it("JVM 参数被拒：点名那个参数；写在哪一处由一键尝试说，这里不提实例设置", () => {
    expect(CRASH_CATEGORY.jvm_args_invalid.explain({ ...BLANK, detail: "NotARealFlag" })).toBe("日志指向 JVM 参数 NotARealFlag。Java 无法识别该参数，未能启动。请更正或删除该参数后重试。");
    expect(CRASH_CATEGORY.jvm_args_invalid.explain(BLANK)).toBe("日志指向自定义的 JVM 参数，Java 未能启动。请更正或删除有误的参数后重试。");
  });

  it("未知类别直接抛错，不回落成「未知原因」", () => {
    expect(() => crashCategoryLabel("cosmic_ray")).toThrow("未知的崩溃诊断类别：cosmic_ray");
  });

  it("解释缺少必要插值时抛错，给了就写进句子", () => {
    expect(() => CRASH_CATEGORY.out_of_memory.explain(BLANK)).toThrow("需要 最大内存");
    expect(CRASH_CATEGORY.java_version_mismatch.explain({ ...BLANK, currentJava: 17, requiredJava: 21 })).toBe("本次使用的是 Java 17，日志中有内容需要 Java 21。");
  });

  it("缺少语言支持：Forge 自带的 javafml / lowcodefml 说的是 Forge 版本不对，其余是缺一个 Mod", () => {
    const explain = CRASH_CATEGORY.missing_language_provider.explain;
    expect(explain({ ...BLANK, detail: "javafml" })).toBe("日志指向有 Mod 是为另一个版本的 Forge 制作的，该 Mod 需要 javafml。");
    expect(explain({ ...BLANK, detail: "lowcodefml" })).toBe("日志指向有 Mod 是为另一个版本的 Forge 制作的，该 Mod 需要 lowcodefml。");
    expect(explain({ ...BLANK, detail: "kotlinforforge" })).toBe("日志指向缺少语言支持库 kotlinforforge。该库本身也是一个 Mod。");
    expect(explain(BLANK)).toBe("日志指向有 Mod 缺少语言支持库。");
    // 只认完全相等（不分大小写）：名字里带 fml 的第三方语言支持不算自带
    expect(isForgeBuiltinProvider("JavaFML")).toBe(true);
    expect(isForgeBuiltinProvider("scorge_fml")).toBe(false);
    expect(isForgeBuiltinProvider("javafml2")).toBe(false);
  });

  it("版本不符、OptiFine、Intel 显卡驱动：有 detail 插进句子，没有时用通用句", () => {
    expect(CRASH_CATEGORY.game_version_mismatch.explain({ ...BLANK, detail: "sodium" })).toBe("日志指向 sodium 需要另一个版本的 Minecraft 或加载器。");
    expect(CRASH_CATEGORY.game_version_mismatch.explain(BLANK)).toBe("日志中有 Mod 不支持当前的游戏版本或加载器版本。");
    expect(CRASH_CATEGORY.dependency_version_mismatch.title).toBe("前置 Mod 版本不匹配");
    expect(CRASH_CATEGORY.dependency_version_mismatch.explain({ ...BLANK, detail: "fabric-api" })).toBe("日志指向 fabric-api 已安装，但版本不匹配。");
    expect(CRASH_CATEGORY.dependency_version_mismatch.explain(BLANK)).toBe("日志中有前置 Mod 已安装，但版本不匹配。");
    expect(CRASH_CATEGORY.optifine_incompatible.explain({ ...BLANK, detail: "OptiFine_1.20.1_HD_U_I6" })).toBe(
      "日志指向 OptiFine 与此实例的加载器版本不匹配。OptiFine 只支持特定版本的 Forge 与 NeoForge，在 Fabric 与 Quilt 上还需额外安装转接 Mod。",
    );
    expect(CRASH_CATEGORY.intel_graphics_driver.explain({ ...BLANK, detail: "ig9icd64.dll" })).toBe(
      "日志指向 Intel 集成显卡的驱动文件 ig9icd64.dll。请先更新驱动，再尝试让游戏改用独立显卡。",
    );
    expect(CRASH_CATEGORY.intel_graphics_driver.explain(BLANK)).toBe("日志指向 Intel 集成显卡的驱动。请先更新驱动，再尝试让游戏改用独立显卡。");
  });

  it("显卡类线索：能选图形 API 的版本改为建议换成 OpenGL 并写明位置，更早的版本照旧先更新驱动", () => {
    const OPENGL = "请将图形 API 改为 OpenGL 后重试，该设置位于游戏内的「选项 → 视频设置 → 图形 API」。仍然崩溃时，请更新显卡驱动。";
    const intel = CRASH_CATEGORY.intel_graphics_driver.explain;
    expect(intel({ ...BLANK, detail: "igvk64.dll", graphicsApi: true })).toBe(`日志指向 Intel 集成显卡的驱动文件 igvk64.dll。${OPENGL}`);
    expect(intel({ ...BLANK, graphicsApi: true })).toBe(`日志指向 Intel 集成显卡的驱动。${OPENGL}`);
    const graphics = CRASH_CATEGORY.graphics_driver.explain;
    expect(graphics({ ...BLANK, detail: "amdvlk64.dll", graphicsApi: true })).toBe(`日志指向显卡的驱动文件 amdvlk64.dll。${OPENGL}`);
    expect(graphics({ ...BLANK, graphicsApi: true })).toBe(`游戏未能创建窗口，多见于显卡驱动过旧，或游戏运行在集成显卡上。${OPENGL}`);
    expect(graphics({ ...BLANK, detail: "amdvlk64.dll" })).toBe("日志指向显卡的驱动文件 amdvlk64.dll。请先更新驱动，再尝试让游戏改用独立显卡。");
    expect(graphics(BLANK)).toBe("游戏未能创建窗口，多见于显卡驱动过旧，或游戏运行在集成显卡上。");
  });

  it("崩在只实现 OpenGL 的驱动里时不建议改用 OpenGL；崩在 NVIDIA 驱动里时不建议改用独立显卡", () => {
    const intel = CRASH_CATEGORY.intel_graphics_driver.explain;
    const graphics = CRASH_CATEGORY.graphics_driver.explain;
    for (const graphicsApi of [true, false]) {
      expect(intel({ ...BLANK, detail: "igxelpicd64.dll", graphicsApi })).toBe("日志指向 Intel 集成显卡的驱动文件 igxelpicd64.dll。请先更新驱动，再尝试让游戏改用独立显卡。");
      expect(graphics({ ...BLANK, detail: "atio6axx.dll", graphicsApi })).toBe("日志指向显卡的驱动文件 atio6axx.dll。请先更新驱动，再尝试让游戏改用独立显卡。");
    }
    expect(graphics({ ...BLANK, detail: "nvoglv64.dll" })).toBe("日志指向 NVIDIA 显卡的驱动文件 nvoglv64.dll。请更新显卡驱动后重试。");
    expect(graphics({ ...BLANK, detail: "nvoglv64.dll", graphicsApi: true })).toContain("请将图形 API 改为 OpenGL 后重试");
  });

  it("26.2 起才能选图形 API，含它的快照与预发布版；读不出版本或认不出的版本号不算", () => {
    for (const version of ["26.2", "26.2-snapshot-1", "26.2-rc1", "26.2.1", "26.3", "26.4", "26.10", "27.1"]) expect(hasGraphicsApi(version), version).toBe(true);
    for (const version of ["26.1", "26.1.2", "25w41a", "1.21.11", "1.26.2", "b1.7.3", null]) expect(hasGraphicsApi(version), String(version)).toBe(false);
  });

  it("进程异常退出：按退出码说明写出十六进制与短语；缺说明或与退出码对不上时抛错", () => {
    const explain = CRASH_CATEGORY.native_crash.explain;
    expect(explain({ ...BLANK, detail: "0xC0000005", exitCode: -1073741819, exitNote: ACCESS_VIOLATION })).toBe(
      "退出码 0xC0000005（访问冲突），日志中未匹配到已知原因。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。",
    );
    expect(explain({ ...BLANK, exitCode: -1073740791, exitNote: STACK_OVERRUN })).toContain("退出码 0xC0000409（进程紧急中止）");
    expect(() => explain({ ...BLANK, exitCode: -1073741819 })).toThrow("需要 退出码说明");
    expect(() => explain({ ...BLANK, exitNote: ACCESS_VIOLATION })).toThrow("需要 退出码");
    expect(() => explain({ ...BLANK, exitCode: -1073740791, exitNote: ACCESS_VIOLATION })).toThrow("退出码说明 -1073741819 与退出码 -1073740791 对不上");
  });

  it("标签拼接：一类、两类、三类、四类以上", () => {
    expect(joinCrashLabels(["内存不足"])).toBe("内存不足");
    expect(joinCrashLabels(["内存不足", "缺少前置"])).toBe("内存不足与缺少前置");
    expect(joinCrashLabels(["A", "B", "C"])).toBe("A、B 与 C");
    expect(joinCrashLabels(["A", "B", "C", "D"])).toBe("A、B 等 4 类问题");
    expect(() => joinCrashLabels([])).toThrow("类别列表为空");
  });

  it("会话副行", () => {
    expect(SESSION_COPY.crashClue(crashCategoryLabel("java_version_mismatch"))).toBe("日志指向 Java 版本不匹配");
  });

  it("手动触发的崩溃写彩蛋，不说日志指向，其余类别照旧", () => {
    expect(crashClueLine("manual_debug_crash")).toBe("你认真的吗...?");
    expect(CRASH_COPY.manualNote).toBe("此崩溃由按住 F3+C 十秒手动触发，游戏本身没有问题。");
    expect(CRASH_CATEGORY.manual_debug_crash.explain(BLANK)).toBe(CRASH_COPY.manualNote);
    expect(crashClueLine("out_of_memory")).toBe("日志指向内存不足");
  });

  it("只有退出码兜底这一条线索时写「退出码指向」，三处通用句式一致", () => {
    const label = crashCategoryLabel("native_crash");
    expect(SESSION_COPY.crashClue(label)).toBe("退出码指向进程异常退出");
    expect(OVERVIEW_COPY.crashBody(label)).toBe("退出码指向进程异常退出，诊断中有可一键尝试的处理办法。");
    expect(CRASH_PAGE_COPY.clueTail([label])).toBe("，退出码指向进程异常退出");
  });

  it("线索里有命中日志的类别时仍写「日志指向」，混排空格照旧", () => {
    const labels = [crashCategoryLabel("mixin_failure"), crashCategoryLabel("native_crash")];
    expect(CRASH_PAGE_COPY.clueTail(labels)).toBe("，日志指向 Mixin 注入失败与进程异常退出");
    expect(OVERVIEW_COPY.crashBody(crashCategoryLabel("mixin_failure"))).toBe("日志指向 Mixin 注入失败，诊断中有可一键尝试的处理办法。");
    expect(() => CRASH_PAGE_COPY.clueTail([])).toThrow("类别列表为空");
  });
});

describe("显卡驱动的处理办法", () => {
  it("游戏由 java.exe 拉起，步骤与复制按钮都写 java.exe，不写 javaw.exe", () => {
    expect(CRASH_PAGE_COPY.driverStep2).toContain("将 java.exe 设为「高性能」");
    expect(CRASH_PAGE_COPY.copyJava).toBe("复制 java.exe 路径");
  });
});

describe("退出码说明", () => {
  it("页头小字：认得的退出码追加十六进制与短语，退出码 1 只给通用短语，不认得的与拿不到的照旧", () => {
    expect(CRASH_COPY.exitLine("3 分钟前", -1073741819, ACCESS_VIOLATION)).toBe("3 分钟前崩溃 · 退出码 -1073741819（0xC0000005 访问冲突）");
    expect(CRASH_COPY.exitLine("刚刚", -1073740791, STACK_OVERRUN)).toBe("刚刚崩溃 · 退出码 -1073740791（0xC0000409 进程紧急中止）");
    expect(CRASH_COPY.exitLine("1 天前", 1, { code: 1, hex: "0x00000001", kind: "generic_failure", summary: "" })).toBe("1 天前崩溃 · 退出码 1（0x00000001 报错退出）");
    expect(CRASH_COPY.exitLine("1 天前", -1, null)).toBe("1 天前崩溃 · 退出码 -1");
    expect(CRASH_COPY.exitLine("1 天前", null, null)).toBe("1 天前崩溃 · 退出码未知");
    expect(() => CRASH_COPY.exitLine("1 天前", 1, ACCESS_VIOLATION)).toThrow("退出码说明 -1073741819 与退出码 1 对不上");
  });

  it("三种退出码各有短语与悬停说明", () => {
    expect(EXIT_CODE_COPY.access_violation.explain).toBe("游戏进程读写了不允许访问的内存，多见于显卡驱动、Java 本体或带本地库的 Mod。");
    expect(EXIT_CODE_COPY.stack_buffer_overrun.explain).toBe("进程自行触发了紧急中止，Java 遇到致命错误后常以此退出码退出。JVM 错误日志中通常有更多线索。");
    expect(EXIT_CODE_COPY.generic_failure.explain).toBe("退出码 1 只表示进程报错退出，具体原因请查看日志。");
    expect(CRASH_SOURCE_LABEL).toEqual({ session_log: "会话日志", crash_report: "崩溃报告", hs_err: "JVM 错误日志", exit_code: "退出码" });
  });
});

describe("启动提醒", () => {
  it("每种提醒都有标题、正文与动作", () => {
    expect([...LAUNCH_WARNING_CODES].sort()).toEqual(Object.keys(LAUNCH_WARNING).sort());
    expect(LAUNCH_WARNING.onedrive_folder).toEqual({
      title: "游戏目录位于 OneDrive 中",
      body: "OneDrive 同步时会占用或替换正在读写的文件，存档与 Mod 可能无法完整读取。请更换为不在 OneDrive 中的游戏目录。",
      action: { kind: "change_game_dir", label: "更换游戏目录" },
    });
    expect(LAUNCH_WARNING.long_player_name.action).toEqual({ kind: "manage_accounts", label: "管理账户" });
    expect(LAUNCH_WARNING.player_name_chars).toEqual({
      title: "角色名含空格或非 ASCII 字符",
      body: "Minecraft 1.20.2 与 1.20.3 无法进入存档与服务器。请更换为只含英文字母、数字与下划线的角色名：离线账户需新建账户，外置登录账户需到皮肤站更改。",
      action: { kind: "manage_accounts", label: "管理账户" },
    });
    expect(LAUNCH_WARNING.jvm_min_over_max.body).toBe("JVM 参数中 -Xms 大于 -Xmx，Java 将拒绝启动。");
    // 单位与后端的判定一致：HotSpot 认 k、m、g、t 四种。
    expect(LAUNCH_WARNING.jvm_memory_unit.body).toBe("-Xmx、-Xms 的数字后只能接 k、m、g、t，例如 -Xmx4g。");
    const byAction = (kind: string) => LAUNCH_WARNING_CODES.filter((c) => LAUNCH_WARNING[c].action.kind === kind);
    expect(byAction("change_game_dir")).toEqual(["game_path", "onedrive_folder", "icloud_folder"]);
    expect(byAction("rename_instance")).toEqual(["instance_name"]);
    expect(byAction("manage_accounts")).toEqual(["long_player_name", "player_name_chars"]);
    expect(byAction("instance_settings")).toEqual(["jvm_memory_unit", "jvm_min_over_max", "jvm_max_too_low", "auto_memory_short"]);
    expect(byAction("repair_instance")).toEqual(["assets_incomplete"]);
    expect(LAUNCH_WARNING.assets_incomplete).toEqual({
      title: "资源文件未下载完",
      body: "少量资源文件未能下载，游戏中可能缺少部分声音或语言。下次启动前将再次补全，也可立即补全。",
      action: { kind: "repair_instance", label: "补全游戏文件" },
    });
    expect(LAUNCH_WARNING.jvm_max_too_low.action.label).toBe("打开实例设置");
    // 封顶与空闲不足共用一条：两种去处都要说到，32 位 Java 的出路也在
    expect(LAUNCH_WARNING.auto_memory_short).toEqual({
      title: "自动分配的内存可能不足",
      body: "此实例预计所需的内存超过本机可分配的上限，或启动时空闲内存少于分配量。内存紧张时可能出现卡顿或崩溃。请关闭部分程序或减少 Mod。如使用 32 位 Java，请更换为 64 位。",
      action: { kind: "instance_settings", label: "打开实例设置" },
    });
  });

  it("JVM 参数的提醒按参数写在哪补位置、换动作；写在实例里照旧", () => {
    expect(LAUNCH_WARNING_CODES.filter(isJvmWarning)).toEqual(["jvm_memory_unit", "jvm_min_over_max", "jvm_max_too_low"]);
    const instance = { kind: "instance_settings", label: "打开实例设置" };
    const global = { kind: "global_settings", label: "全局设置" };
    expect(jvmWarningCopy("jvm_min_over_max", "instance")).toEqual({ body: "JVM 参数中 -Xms 大于 -Xmx，Java 将拒绝启动。", actions: [instance] });
    expect(jvmWarningCopy("jvm_min_over_max", "global")).toEqual({
      body: "JVM 参数中 -Xms 大于 -Xmx，Java 将拒绝启动。有误的参数位于「设置 · 游戏」的全局 JVM 参数中。",
      actions: [global],
    });
    expect(jvmWarningCopy("jvm_min_over_max", "both")).toEqual({
      body: "JVM 参数中 -Xms 大于 -Xmx，Java 将拒绝启动。请检查实例设置与「设置 · 游戏」中的 JVM 参数。",
      actions: [instance, global],
    });
  });

  it("路径提醒分开说：游戏目录指向换目录，实例名指向重命名，都不点名加载器", () => {
    expect(LAUNCH_WARNING.game_path).toEqual({
      title: "游戏目录含中文或特殊字符",
      body: "此版本在这类路径下可能无法读取文件。请更换为纯英文路径后重试。",
      action: { kind: "change_game_dir", label: "更换游戏目录" },
    });
    expect(LAUNCH_WARNING.instance_name).toEqual({
      title: "实例名含中文或特殊字符",
      body: "实例目录与实例同名。此版本在这类路径下可能无法读取文件。请更改为纯英文名称后重试。",
      action: { kind: "rename_instance", label: "重命名实例" },
    });
  });

  it("未知的提醒直接抛错，不回落成空白", () => {
    expect(launchWarningCopy("icloud_folder").title).toBe("游戏目录位于 iCloud 中");
    expect(() => launchWarningCopy("dropbox_folder")).toThrow("未知的启动提醒：dropbox_folder");
  });
});

describe("一键尝试：内存目标", () => {
  it("当前 4096、本机 16384：加 2 GB 到 6144，上限 16384", () => {
    expect(memoryTarget(4096, 16384)).toEqual({ kind: "raise", targetMb: 6144, capMb: 16384 });
    expect(CRASH_COPY.raiseMemory(6144)).toBe("调到 6 GB");
  });

  it("当前 4096、本机 8192：可以调到 6144，上限是物理内存总量 8192", () => {
    expect(memoryTarget(4096, 8192)).toEqual({ kind: "raise", targetMb: 6144, capMb: 8192 });
  });

  it("当前已等于本机 8192：上限就是 8192，不给调整按钮，提示里写物理内存总量", () => {
    expect(memoryTarget(8192, 8192)).toEqual({ kind: "at_cap", capMb: 8192 });
    expect(CRASH_COPY.memoryAtCap(8192)).toBe("已达本机可分配的上限（物理内存共 8 GB）。请关闭其他程序，或减少 Mod 与高清资源包");
  });

  it("目标被上限截住但仍高于当前值时照常给出", () => {
    expect(memoryTarget(7000, 8192)).toEqual({ kind: "raise", targetMb: 8192, capMb: 8192 });
    // 物理内存不是整 GB 时截在向下取整到 512 MB 的上限
    expect(memoryTarget(15000, 16000)).toEqual({ kind: "raise", targetMb: 15872, capMb: 15872 });
    // 非整 GB 的当前值先加 2 GB 再向上取整
    expect(memoryTarget(3000, 32768)).toEqual({ kind: "raise", targetMb: 5120, capMb: 32768 });
  });

  it("上限取物理内存总量并向下取整到 512 MB", () => {
    expect(memoryCapMb(16384)).toBe(16384);
    expect(memoryCapMb(15000)).toBe(14848);
    expect(memoryCapMb(1500)).toBe(1024);
    expect(memoryCapMb(500)).toBe(0);
  });

  it("堆分配不到时往下调 2 GB，不低于 2 GB", () => {
    expect(memoryLowerTarget(6144)).toBe(4096);
    expect(memoryLowerTarget(3072)).toBe(2048);
    expect(isHeapReserveFailure("Error occurred during initialization of VM: Could not reserve enough space for object heap")).toBe(true);
    expect(isHeapReserveFailure("java.lang.OutOfMemoryError: Java heap space")).toBe(false);
  });

  it.each([
    "\t - Mod 'Fabric API' (fabric-api) 0.92.2+1.20.1 requires version 0.15.0 or later of 'Fabric Loader' (fabricloader), but only the wrong version is present: 0.14.21!",
    "\t - 模组 'Fabric API' (fabric-api) 0.92.2+1.20.1 需要 'Fabric Loader' (fabricloader) 的 0.15.0 及以上版本，但已经安装了的版本 0.14.21 不对！",
    "[main/INFO]: Immediate reason: [HARD_DEP_INCOMPATIBLE_PRESELECTED fabric-api 0.92.2+1.20.1 {depends fabricloader @ [>=0.15.0]}]",
    "36 mods requires version [0.25.0, ∞) of quilt_loader, which is missing!",
    "\tMod ID: 'neoforge', Requested by: 'jei', Expected range: '[21.1.200,)', Actual version: '21.1.72'",
    "\tMod ID: 'forge', Requested by: 'create', Expected range: '[47.1.3,)', Actual version: '47.0.1'",
    "\tMod ID: 'fml', Requested by: 'create', Expected range: '[47,)', Actual version: '[MISSING]'",
  ])("命中行要求的是加载器版本：%s", (line) => {
    expect(requiresLoaderVersion(line)).toBe(true);
  });

  it.each([
    "\t - Mod 'Sodium' (sodium) 0.5.3 requires version 1.20.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.20.4!",
    "\tMod ID: 'minecraft', Requested by: 'create', Expected range: '[1.20.1]', Actual version: '1.19.2'",
    // 同一行里另有要求别的游戏版本的
    "Immediate reason: [HARD_DEP_INCOMPATIBLE_PRESELECTED a 1 {depends fabricloader @ [>=0.15.0]}, HARD_DEP_INCOMPATIBLE_PRESELECTED b 1 {depends minecraft @ [1.21]}]",
    // Forge 的 Mod 装进了 NeoForge：缺的是另一种加载器
    "\tMod ID: 'forge', Requested by: 'create', Expected range: '[49,)', Actual version: '[MISSING]'",
    // 只写了加载器一条，要的却是别的游戏版本的加载器：1.21.4 的 NeoForge 装不进 1.21.1，1.20.2 的 Forge 装不进 1.20.1
    "\tMod ID: 'neoforge', Requested by: 'jei', Expected range: '[21.4.0-beta,)', Actual version: '21.1.72'",
    "\tMod ID: 'neoforge', Requested by: 'jei', Expected range: '[21,)', Actual version: '20.4.237'",
    "\tMod ID: 'forge', Requested by: 'create', Expected range: '[48,)', Actual version: '47.2.0'",
  ])("命中行要求的不是加载器版本，或只换加载器不够：%s", (line) => {
    expect(requiresLoaderVersion(line)).toBe(false);
  });

  it("class file version 推出 Java 主版本", () => {
    expect(javaMajorFromDetail("java 21")).toBe(21);
    expect(javaMajorFromDetail("Java 8")).toBe(8);
    expect(javaMajorFromDetail("sodium java 21")).toBeNull();
    expect(javaMajorFromDetail("has been compiled by a more recent version (class file version 65.0)")).toBe(21);
    expect(javaMajorFromDetail("class file version 52")).toBe(8);
    expect(javaMajorFromDetail("no version here")).toBeNull();
    expect(javaMajorFromDetail(null)).toBeNull();
  });
});
