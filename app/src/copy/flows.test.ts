import { describe, expect, it } from "vitest";
import { FAILURE_CODES, type FailureCode } from "../domain/types";
import { APP_NAME } from "../lib/app-info";
import { CREATE_COPY } from "../flows/create-instance/copy";
import { FOOTER_COPY } from "../flows/onboarding/copy";
import { INSTALL_COPY, SEARCH_COPY } from "../pages/discover/copy";
import { HERO_COPY, OVERVIEW_COPY } from "../pages/instance/copy";
import type { BaseConflictDto, MoveBlockerDto } from "../ipc/instances";
import { GPU_COPY } from "../pages/settings/copy";
import { TASKS_COPY } from "../pages/tasks/copy";
import { ACTION_ERROR, CONFIRM_COPY, DELETE_INSTANCE_COPY, failureCopy, failureToastLabel, INSTALL_PHASE_LABEL, LAUNCH_COPY, lockReason, microsoftLoginFailure, moveBlockerReason, sentence, TASK_TEXT, TASK_TOAST, taskFailureReason, taskPhaseText, taskStatusLabel, TOAST_COPY, withoutSettingsAction, type FailureContext } from "./flows";
import { PEEK_COPY } from "./shell";

/** 文案禁用词：语气词、客套、空泛的结果与按钮、归因措辞、占位说法、错别字与旧称，以及账户相关术语的禁用叫法。 */
const BANNED = [
  "您",
  "请稍候",
  "请耐心等待",
  "操作成功",
  "操作失败",
  "未知错误",
  "发生错误",
  "确定",
  "OK",
  "好的",
  "导致",
  "引起",
  "造成",
  "元凶",
  "罪魁祸首",
  "问题出在",
  "崩溃原因是",
  "一键修复",
  "敬请期待",
  "即将推出",
  "Coming soon",
  "MOD",
  "mod",
  "Mojang 账户",
  "MSA",
  "盗版",
  "本地账户",
  "离线模式账户",
  "第三方登录",
  "验证码",
  "授权码",
  "抱歉",
  "对不起",
  "哎呀",
  "糟糕",
  "啦",
  "哦",
  "呢",
  "～",
  "！",
  "帐户",
  "帐号",
  "账号",
  "登陆",
  "模组",
  "本启动器",
  "我们",
  "点击这里",
  "点此",
];

function bannedIn(texts: readonly (string | null)[]): string[] {
  return texts.flatMap((text) => (text === null ? [] : BANNED.filter((word) => text.includes(word)).map((word) => `${word}：${text}`)));
}

/** 每个失败码文案需要的插值参数；漏配一个码类型检查就不过。 */
const PARAMS: Readonly<Record<FailureCode, Record<string, string | number>>> = {
  java_missing: { major: 21, mc_version: "1.21.1" },
  java_pinned_missing: { path: "C:/jdk/bin/java.exe", pinned_by: "instance" },
  java_too_old: { current: 17, major: 21, mc_version: "1.21.1", pinned_by: "instance" },
  account_relogin: { account: "Steve" },
  account_refresh_network: { account: "Steve" },
  account_service_down: { account: "Steve", status: 503 },
  account_app_not_approved: { account: "Steve" },
  account_client_id_missing: { account: "Steve" },
  files_offline: { count: 3 },
  files_failed: { count: 2, reason: "连接超时" },
  disk_full: { drive: "D:", needed_bytes: 1024 },
  version_broken: { reason: "missing_main_class" },
  loader_library_missing: { path: "D:/mc/libraries/forge-1.20.1-47.2.0-universal.jar" },
  path_unsupported: { char: "한", path: "D:/Games/versions/한글/한글.jar" },
  spawn_failed: { message: "CreateProcess error=2" },
  natives_in_use: { instance: "生存", dir: "D:/mc/versions/1.21/1.21-natives" },
  pre_launch_failed: { exit_code: 1 },
};

const ctx = (accountName: string): FailureContext => ({ accountName, accountKind: "microsoft", javaPinned: false });

// 账户名的边界：1 个字符、16 个字符（离线用户名上限）、带下划线与数字，再加一个随机名
const randomName = `Player_${Math.floor(Math.random() * 1_000_000)}`;
const NAMES = ["A", "Abcdefghijklmnop", "Hanami_Walker", randomName];

describe("禁用词扫描本身", () => {
  it("能扫出语气词、客套与旧称，干净的句子扫不出东西", () => {
    expect(bannedIn(["请稍候，操作成功！", null, "已登录 Steve"])).toEqual(["请稍候：请稍候，操作成功！", "操作成功：请稍候，操作成功！", "！：请稍候，操作成功！"]);
    expect(bannedIn(["账号登陆失败"])).toEqual(["账号：账号登陆失败", "登陆：账号登陆失败"]);
    expect(bannedIn(["一键修复 MOD 导致的问题", "Mod 已装好"])).toEqual(["导致：一键修复 MOD 导致的问题", "一键修复：一键修复 MOD 导致的问题", "MOD：一键修复 MOD 导致的问题"]);
  });
});

describe("通知正文", () => {
  it("补全开始的通知与其他入队通知同一句式，句末不加句号", () => {
    expect(OVERVIEW_COPY.repairStartedBody).toBe("进度见下载任务");
    expect(TASK_TOAST.exportStarted("x").body).toBe(OVERVIEW_COPY.repairStartedBody);
  });

  it("升级完成：「Mod」只跟着第一项出现，更新失败的数单列，不写成停用数的一部分", () => {
    const body = (migrated: number, disabled: number, failed: number) => TASK_TOAST.upgraded("生存", "1.21.1", migrated, disabled, failed).body;
    expect(body(2, 2, 1)).toBe("已更新 2 个 Mod，已停用 2 个，1 个更新失败");
    expect(body(0, 3, 0)).toBe("已停用 3 个 Mod");
    expect(body(0, 0, 1)).toBe("1 个 Mod 更新失败");
    expect(body(0, 0, 0)).toBe("Mod 无需改动");
  });
});

describe("拼句时的句末标点", () => {
  it("没有句末标点才补句号；已带中西文句末标点的原样返回，不出现两个句号", () => {
    expect(sentence("缺少版本 JSON，且未记录原先安装的内容")).toBe("缺少版本 JSON，且未记录原先安装的内容。");
    for (const ended of ["已补全。", "已补全！", "已补全？", "Version JSON is missing.", "Missing!", "Missing?"]) expect(sentence(ended)).toBe(ended);
  });

  it("只看末尾：句中带句号、后面跟着一句没收尾的提示时照样补上", () => {
    expect(sentence("缺少版本 JSON。目录里有一份叫 1.20.1.json 的版本文件")).toBe("缺少版本 JSON。目录里有一份叫 1.20.1.json 的版本文件。");
  });
});

describe("进行中的状态", () => {
  it.each([
    ["概览崩溃横幅读报告时", OVERVIEW_COPY.crashBodyPending],
    ["头图的备份标签", HERO_COPY.backingUp],
    ["读取显卡信息时", GPU_COPY.descLoading],
    ["新建实例的按钮", CREATE_COPY.creating],
    ["确认步查询开局 Mod", CREATE_COPY.confirm.starter.loading],
    ["确认步读取默认设置", CREATE_COPY.confirm.starter.templateBlocked.loading],
    ["首次启动向导的按钮", FOOTER_COPY.preparing],
    ["安装面板页脚", INSTALL_COPY.footCounting(2)],
  ])("%s以「正在」开头、以省略号结尾", (_where, text) => {
    expect(text).toMatch(/正在[^…]+…$/);
    expect(text).not.toContain("...");
  });
});

describe("分步任务的步骤", () => {
  const VANILLA = ["metadata", "libraries", "assets", "natives"] as const;
  const FORGE = ["metadata", "libraries", "assets", "natives", "loader_queue", "java", "loader_installer", "loader_libraries", "loader_processors", "verify"] as const;

  it("横幅写整句，胶囊与任务行这类窄处写短的；首末两步与长表一样", () => {
    expect(taskPhaseText({ plan: VANILLA, index: 2 }, "long")).toBe("第 3 步，共 4 步：下载资源文件");
    expect(taskPhaseText({ plan: VANILLA, index: 2 }, "short")).toBe("下载资源文件 · 第 3/4 步");
    expect(taskPhaseText({ plan: VANILLA, index: 0 }, "short")).toBe("获取版本信息 · 第 1/4 步");
    expect(taskPhaseText({ plan: VANILLA, index: 3 }, "long")).toBe("第 4 步，共 4 步：解压本地库");
    expect(taskPhaseText({ plan: FORGE, index: 9 }, "long")).toBe("第 10 步，共 10 步：校验游戏文件");
    expect(taskPhaseText({ plan: FORGE, index: 5 }, "short")).toBe("准备 Java · 第 6/10 步");
    // 等别的 Forge / NeoForge 安装时停在排队这一步，不停在准备 Java 上
    expect(taskPhaseText({ plan: FORGE, index: 4 }, "long")).toBe("第 5 步，共 10 步：等待前一个 Forge / NeoForge 安装完成");
  });

  it("下标越出步骤表是调用方的错，不写出一句缺了步骤名的话", () => {
    expect(() => taskPhaseText({ plan: VANILLA, index: 4 }, "long")).toThrow("超出步骤表");
    expect(() => taskPhaseText({ plan: VANILLA, index: -1 }, "short")).toThrow("超出步骤表");
  });

  it("各步的文案不含禁用词", () => {
    expect(bannedIn(Object.values(INSTALL_PHASE_LABEL))).toEqual([]);
  });

  it("整合包文件这一步也放入认领过的手动下载文件，全认领时不下载任何东西：步骤名不说下载", () => {
    const PACK = ["modpack_read", "metadata", "libraries", "assets", "natives", "modpack_files", "modpack_overrides"] as const;
    expect(taskPhaseText({ plan: PACK, index: 5 }, "long")).toBe("第 6 步，共 7 步：获取 Mod 与其他文件");
    expect(INSTALL_PHASE_LABEL.modpack_files).not.toContain("下载");
  });
});

describe("插值贴着中文时的混排", () => {
  it("一键尝试改设置：项目是英文时两侧补空格，中文项目不加", () => {
    expect(TOAST_COPY.settingChanged("生存", "Java", "Java 21").title).toBe("「生存」的 Java 已更改为 Java 21");
    expect(TOAST_COPY.settingChanged("生存", "内存", "6 GB").title).toBe("「生存」的内存已更改为 6 GB");
  });

  it("概览资源包卡的脚注：加载器与版本号之间空一格，英文加载器与原版都一样", () => {
    expect(OVERVIEW_COPY.packsFoot("fabric", "1.21.1")).toBe("Fabric 1.21.1 的资源可在发现页按版本筛选。");
    expect(OVERVIEW_COPY.packsFoot("vanilla", "1.21.1")).toBe("原版 1.21.1 的资源可在发现页按版本筛选。");
  });

  it("发现页空状态：类型名是 Mod 时补空格，中文类型名不加", () => {
    expect(SEARCH_COPY.emptyWithQuery("钠", "mod")).toBe("未找到与「钠」相关的 Mod");
    expect(SEARCH_COPY.emptyWithQuery("钠", "all")).toBe("未找到与「钠」相关的资源");
    expect(SEARCH_COPY.emptyNoQuery("mod")).toBe("暂无符合条件的 Mod");
    expect(SEARCH_COPY.emptyNoQuery("modpack")).toBe("暂无符合条件的整合包");
  });

  it("接在任务标题后面的句子：标题以版本号或英文结尾时补空格，以中文或引号结尾时不加", () => {
    expect(ACTION_ERROR.landTask("安装 1.21.1")).toBe("安装 1.21.1 已完成，后续设置未写入");
    expect(ACTION_ERROR.landTask("补全「生存」的游戏文件")).toBe("补全「生存」的游戏文件已完成，后续设置未写入");
    expect(PEEK_COPY.rowProgress("安装 Sodium")).toBe("安装 Sodium 的进度");
    expect(PEEK_COPY.rowProgress("补全「生存」的游戏文件")).toBe("补全「生存」的游戏文件的进度");
    expect(TASKS_COPY.row.progressLabel("安装 Sodium")).toBe("安装 Sodium 的进度");
    expect(TASKS_COPY.row.progressLabel("补全「生存」的游戏文件")).toBe("补全「生存」的游戏文件的进度");
    expect(TASKS_COPY.lanes.progressLabel("补全「生存」的游戏文件")).toBe("补全「生存」的游戏文件的进度");
  });
});

describe("移动的拦截项：目标游戏目录的数据格式", () => {
  const TARGET = "D:\\HMCL\\.minecraft";

  it("目标被更新的版本用过：写出用过它的那一版，格式号与路径不出现", () => {
    expect(moveBlockerReason({ kind: "data_too_new", path: TARGET, found: 3, supported: 1, written_by: "1.1.0-dev.57", written_by_channel: "dev" })).toBe(
      "目标游戏目录已被预览版 1.1.0-dev.57 使用过，此版本无法移入",
    );
    expect(moveBlockerReason({ kind: "data_too_new", path: TARGET, found: 3, supported: 1, written_by: "1.2.0-beta.4", written_by_channel: "beta" })).toBe(
      "目标游戏目录已被测试版 1.2.0-beta.4 使用过，此版本无法移入",
    );
  });

  it("用过它的版本为空：写更高版本的产品名，不从别处推一个版本", () => {
    expect(moveBlockerReason({ kind: "data_too_new", path: TARGET, found: 2, supported: 1, written_by: null, written_by_channel: null })).toBe(`目标游戏目录已被更高版本的${APP_NAME}使用过，此版本无法移入`);
  });

  it("目标的记号读不懂：原因原文放进括号", () => {
    expect(moveBlockerReason({ kind: "data_format_unreadable", path: TARGET, reason: "expected `,` or `}` at line 1 column 14" })).toBe(
      "目标游戏目录中的格式记录无法解析（expected `,` or `}` at line 1 column 14）。为避免损坏目录中的实例，不移入该目录",
    );
  });

  it("执行时被拦下的失败原因用同一句", () => {
    const move_blocker = { kind: "data_too_new", path: TARGET, found: 2, supported: 1, written_by: "1.1.0", written_by_channel: "stable" } as const;
    expect(taskFailureReason({ code: "instance_move_blocked", message: "后端原文", move_blocker })).toBe("目标游戏目录已被正式版 1.1.0 使用过，此版本无法移入");
  });

  it("不含禁用词", () => {
    expect(
      bannedIn([
        moveBlockerReason({ kind: "data_too_new", path: TARGET, found: 2, supported: 1, written_by: null, written_by_channel: null }),
        moveBlockerReason({ kind: "data_format_unreadable", path: TARGET, reason: "x" }),
      ]),
    ).toEqual([]);
  });
});

describe("移动的拦截项：目标里同名的基底版本目录挡路", () => {
  const DIR = "D:\\新家\\.minecraft\\versions\\1.20.1";
  const conflict: BaseConflictDto = { id: "1.20.1", path: DIR, reason: "differs", listed: false, dependents: [] };
  const reasonOf = (...conflicts: BaseConflictDto[]) => moveBlockerReason({ kind: "base_conflict", bases: conflicts.map((c) => c.id), conflicts });

  it("早先落下、没人用、实例库里看不到的依赖版本：说出是哪个文件夹，让玩家手动删掉或改名", () => {
    expect(reasonOf(conflict)).toBe(
      `目标游戏目录中的文件夹 ${DIR} 与此实例依赖的版本「1.20.1」同名，但内容不同，无法放入。该文件夹是${APP_NAME}早先留下的依赖版本，未被任何实例使用，也不显示在实例库中。请手动删除或重命名该文件夹后再移动`,
    );
  });

  it("为什么挡：缺版本 JSON、版本 JSON 读不懂各有说法", () => {
    expect(reasonOf({ ...conflict, reason: "missing_json" })).toContain("同名，但缺少版本 JSON，无法放入");
    expect(reasonOf({ ...conflict, reason: "unreadable_json" })).toContain("同名，但版本 JSON 无法解析，无法放入");
  });

  it("实例库列着的：切过去在界面里改名或删掉；有实例靠它运行时动不得，改移别处", () => {
    expect(reasonOf({ ...conflict, listed: true })).toBe(`目标游戏目录中的文件夹 ${DIR} 与此实例依赖的版本「1.20.1」同名，但内容不同，无法放入。该版本显示在目标游戏目录的实例库中，请切换过去重命名或删除后再移动`);
    expect(reasonOf({ ...conflict, listed: true, dependents: ["老存档", "空岛", "周末"] })).toBe(
      `目标游戏目录中的文件夹 ${DIR} 与此实例依赖的版本「1.20.1」同名，但内容不同，无法放入。目标游戏目录中的实例「老存档」「空岛」等 3 个依赖该文件夹运行，无法替换。可改为移至其他游戏目录`,
    );
    expect(reasonOf({ ...conflict, dependents: ["老存档"] })).toContain("目标游戏目录中的实例「老存档」依赖该文件夹运行");
  });

  it("几处一起挡路时逐个说明；较早的任务日志只有 id，照旧说法", () => {
    const forge: BaseConflictDto = { id: "1.20.1-forge-47.3.0", path: "D:\\新家\\.minecraft\\versions\\1.20.1-forge-47.3.0", reason: "missing_json", listed: true, dependents: [] };
    // 第一处的处理办法本身是两句，第二处一句：共四个句号
    expect(reasonOf(conflict, forge).split("。").length).toBe(5);
    expect(reasonOf(conflict, forge)).toContain(`。目标游戏目录中的文件夹 ${forge.path} 与此实例依赖的版本「1.20.1-forge-47.3.0」同名`);
    expect(moveBlockerReason({ kind: "base_conflict", bases: ["1.20.1", "1.19.4"] })).toBe("目标游戏目录中已存在同名但内容不同的版本：1.20.1、1.19.4。此实例依赖的版本无法放入");
  });

  it("执行时被拦下的失败原因用同一句，不含禁用词", () => {
    const move_blocker: MoveBlockerDto = { kind: "base_conflict", bases: ["1.20.1"], conflicts: [conflict] };
    expect(taskFailureReason({ code: "instance_move_blocked", message: "后端原文", move_blocker })).toBe(reasonOf(conflict));
    expect(bannedIn([reasonOf(conflict), reasonOf({ ...conflict, listed: true }), reasonOf({ ...conflict, dependents: ["老存档"] })])).toEqual([]);
  });
});

describe("取消实例级任务的确认", () => {
  it("标题里的任务标题带直角引号时换成『』，外层仍是「」", () => {
    const copy = CONFIRM_COPY.cancelRepair(TASK_TEXT.repairTitle("生存"), "生存");
    expect(copy.title).toBe("取消「补全『生存』的游戏文件」？");
    expect(copy.body).toBe("「生存」的文件将保持不完整。之后可再次点击「修复实例」。");
    expect(CONFIRM_COPY.cancelCreate(TASK_TEXT.createTitle("1.21.1", "vanilla", null, null), "周末生存").title).toBe("取消「安装 1.21.1」？");
    expect(CONFIRM_COPY.cancelCreate(TASK_TEXT.modpackTitle("RLCraft"), "RLCraft").title).toBe("取消「导入整合包 RLCraft」？");
  });
});

describe("删除被别的实例依赖的实例", () => {
  const body = (dependents: readonly string[]) => DELETE_INSTANCE_COPY.hasDependents("1.21.1", dependents).body;

  it("标题说不能删，正文点名依赖它的实例；超过两个时只点两个、写明总数", () => {
    expect(DELETE_INSTANCE_COPY.hasDependents("1.21.1", ["甲"]).title).toBe("无法删除「1.21.1」");
    expect(body(["甲"])).toBe("实例「甲」依赖它。请先删除依赖它的实例");
    expect(body(["甲", "乙"])).toBe("实例「甲」「乙」依赖它。请先删除依赖它的实例");
    expect(body(["甲", "乙", "丙"])).toBe("实例「甲」「乙」等 3 个依赖它。请先删除依赖它的实例");
  });

  it("没有依赖却走到这句是调用方的错：不写出一句没有主语的话", () => {
    expect(() => body([])).toThrow("没有实例依赖「1.21.1」");
  });
});

describe("任务状态标签", () => {
  it("运行中的本地任务按实际在做的事写，不说成下载；其余状态与下载类任务照状态表", () => {
    expect(taskStatusLabel({ kind: "world_backup", status: "running" })).toBe("打包中");
    expect(taskStatusLabel({ kind: "modpack_export", status: "running" })).toBe("打包中");
    expect(taskStatusLabel({ kind: "world_restore", status: "running" })).toBe("恢复中");
    expect(taskStatusLabel({ kind: "game", status: "running" })).toBe("下载中");
    expect(taskStatusLabel({ kind: "repair", status: "running" })).toBe("下载中");
    expect(taskStatusLabel({ kind: "world_backup", status: "queued" })).toBe("排队中");
    expect(taskStatusLabel({ kind: "world_restore", status: "failed" })).toBe("失败");
  });
});

describe("任务失败原因：要装的 Mod 文件不是 .jar", () => {
  it("给统一说法，说明这一版只支持 .jar；不含禁用词", () => {
    const reason = taskFailureReason({ code: "mod_file_unsupported", message: "Modrinth 给出的文件 lib-1.0.zip 不是 .jar，这一版只支持 .jar 格式的 Mod，已拒绝安装" });
    expect(reason).toBe("要安装的文件不是 .jar，当前版本只支持 .jar 格式的 Mod");
    expect(bannedIn([reason])).toEqual([]);
  });
});

describe("启动失败：账户验证暂时不可用", () => {
  it.each(NAMES)("account_service_down（账户 %s）：标题、正文、重试与以离线方式进单人", (name) => {
    const copy = failureCopy("account_service_down", PARAMS.account_service_down, ctx(name));
    expect(copy).toEqual({
      title: "微软登录服务暂时不可用",
      body: `微软登录服务出现故障，与账户 ${name} 无关。请稍后重试。`,
      fix: { kind: "retry", label: "重试" },
      secondary: { kind: "launch_offline_once", label: "以离线方式进单人" },
    });
    expect(copy.title.length).toBeLessThanOrEqual(16);
  });

  it.each(NAMES)("外置登录账户（%s）遇到服务故障：不写微软，重试与以离线方式进单人照旧", (name) => {
    const copy = failureCopy("account_service_down", PARAMS.account_service_down, { ...ctx(name), accountKind: "authlib" });
    expect(copy).toEqual({
      title: "登录服务暂时不可用",
      body: `登录服务出现故障，与账户 ${name} 无关。请稍后重试。`,
      fix: { kind: "retry", label: "重试" },
      secondary: { kind: "launch_offline_once", label: "以离线方式进单人" },
    });
  });

  it("account_service_down 不读插值参数：缺 account 与 status 也给出同样的文案", () => {
    expect(failureCopy("account_service_down", {}, ctx("Steve"))).toEqual(failureCopy("account_service_down", PARAMS.account_service_down, ctx("Steve")));
  });

  it("account_refresh_network：正文指向以离线方式进入，第二按钮为以离线方式进单人", () => {
    expect(failureCopy("account_refresh_network", {}, ctx("Steve"))).toEqual({
      title: "无法验证账户",
      body: "网络连接失败，暂时无法刷新登录。请联网后重试。",
      fix: { kind: "retry", label: "重试" },
      secondary: { kind: "launch_offline_once", label: "以离线方式进单人" },
    });
  });

  it.each(NAMES)("account_refresh_network（账户 %s）：外置登录也会走到这里，标题与正文都不写账户类型", (name) => {
    const copy = failureCopy("account_refresh_network", { server: "https://littleskin.cn/api/yggdrasil" }, ctx(name));
    expect(copy.title).not.toContain("微软");
    expect(copy.body).not.toContain("微软");
    expect(copy.title.length).toBeLessThanOrEqual(16);
  });

  it("只有这两个失败码给出以离线方式进单人；登录失效仍是「重新登录」", () => {
    const offering = FAILURE_CODES.filter((code) => {
      const copy = failureCopy(code, PARAMS[code], ctx("Steve"));
      return copy.fix.kind === "launch_offline_once" || copy.secondary?.kind === "launch_offline_once";
    });
    expect(offering).toEqual(["account_refresh_network", "account_service_down"]);
    expect(failureCopy("account_relogin", PARAMS.account_relogin, ctx("Steve"))).toMatchObject({ fix: { kind: "relogin", label: "重新登录" }, secondary: null });
  });

  it("加载器文件缺失：失败卡的修复动作是重新安装加载器，正文与任务失败原因同一句", () => {
    const copy = failureCopy("loader_library_missing", PARAMS.loader_library_missing, ctx("Steve"));
    expect(copy).toEqual({
      title: "加载器文件缺失",
      body: "加载器自带的文件缺失或已损坏，只能由加载器安装器生成，需要重新安装加载器。",
      fix: { kind: "reinstall_loader", label: "重新安装加载器" },
      secondary: null,
    });
    expect(copy.title.length).toBeLessThanOrEqual(16);
    expect(copy.body).toBe(`${taskFailureReason({ code: "loader_library_missing", message: "后端原文" })}。`);
    expect(bannedIn([copy.title, copy.body, copy.fix.label, TASK_TEXT.reinstallLoaderTitle("生存"), TASK_TOAST.loaderReinstalled("生存").title, ACTION_ERROR.reinstallLoader])).toEqual([]);
  });

  it("重新安装加载器的禁用原因：占用矩阵与补全一样，说的是这件事", () => {
    const reason = (lock: Parameters<typeof lockReason>[0]) => lockReason(lock, "reinstallLoader");
    expect(reason(null)).toBeUndefined();
    expect(reason("running")).toBe("游戏正在运行，请先结束游戏");
    expect(reason("installing")).toBe("进行中");
    expect(reason("modifying")).toBe("正在改动此实例的 Mod、资源或设置，完成后才能重新安装加载器");
    expect(reason("backing_up")).toBe("正在备份或恢复此实例的存档，完成后才能重新安装加载器");
    expect(reason({ kind: "inherited", usedBy: "整合包" })).toBe("实例「整合包」正在使用它，结束后才能重新安装加载器");
    expect(reason({ kind: "base_busy", base: "1.21.1", activity: "running" })).toBe("它依赖的实例「1.21.1」正在运行，结束后才能重新安装加载器");
  });

  it("更新整合包的禁用原因：占用矩阵与补全一样，说的是这件事", () => {
    const reason = (lock: Parameters<typeof lockReason>[0]) => lockReason(lock, "modpackUpdate");
    expect(reason(null)).toBeUndefined();
    expect(reason("running")).toBe("游戏正在运行，请先结束游戏");
    expect(reason("installing")).toBe("进行中");
    expect(reason("modifying")).toBe("正在改动此实例的 Mod、资源或设置，完成后才能更新整合包");
    expect(reason("backing_up")).toBe("正在备份或恢复此实例的存档，完成后才能更新整合包");
    expect(reason("moving")).toBe("实例正在移动到其他游戏目录，完成后才能更新整合包");
    expect(reason({ kind: "inherited", usedBy: "整合包" })).toBe("实例「整合包」正在使用它，结束后才能更新整合包");
    expect(reason({ kind: "base_busy", base: "1.21.1", activity: "running" })).toBe("它依赖的实例「1.21.1」正在运行，结束后才能更新整合包");
  });

  it("依赖的实例正忙：说清是哪个实例、在做什么；这把锁只挡补全类操作", () => {
    expect(lockReason({ kind: "base_busy", base: "1.21.1", activity: "running" }, "repair")).toBe("它依赖的实例「1.21.1」正在运行，结束后才能补全");
    expect(lockReason({ kind: "base_busy", base: "1.21.1", activity: "launching" }, "repair")).toBe("它依赖的实例「1.21.1」正在启动，结束后才能补全");
    expect(lockReason({ kind: "base_busy", base: "1.21.1", activity: "repairing" }, "repair")).toBe("它依赖的实例「1.21.1」正在补全文件，结束后才能补全");
    expect(() => lockReason({ kind: "base_busy", base: "1.21.1", activity: "running" }, "rename")).toThrow("只挡补全");
  });

  it("以离线方式启动的通知：标题带实例名，正文说明只能玩单人", () => {
    expect(TOAST_COPY.offlineLaunched("周末生存")).toEqual({ title: "「周末生存」以离线方式启动", body: "本次游戏只能进入单人游戏，多人服务器与 Realms 不可用" });
    expect(TOAST_COPY.offlineLaunched("周末生存").body.length).toBeLessThanOrEqual(40);
  });

  it("资源文件没补全而波及整局的通知：写明会看到什么、什么时候再补", () => {
    expect(TOAST_COPY.assetsMissingInGame("周末生存", ["glyphs", "language", "sound"])).toEqual({
      title: "「周末生存」的部分资源文件未下载完",
      body: "本次游戏可能中文显示为方块、界面变为英文、没有声音。下次启动前将再次补全",
    });
    expect(TOAST_COPY.assetsMissingInGame("周末生存", ["sound"]).body).toBe("本次游戏可能没有声音。下次启动前将再次补全");
  });

  it("新增与改动的文案不含禁用词", () => {
    const texts = NAMES.flatMap((name) =>
      (["account_service_down", "account_refresh_network"] as const).flatMap((code) => {
        const copy = failureCopy(code, PARAMS[code], ctx(name));
        return [copy.title, copy.body, copy.fix.label, copy.secondary === null ? null : copy.secondary.label];
      }),
    );
    const toast = TOAST_COPY.offlineLaunched("生存");
    expect(bannedIn([...texts, toast.title, toast.body])).toEqual([]);
  });
});

describe("启动失败：登录应用未获批准", () => {
  it("说明是应用的审批问题，修复动作打开设置，不给重试也不给以离线方式进单人", () => {
    const copy = failureCopy("account_app_not_approved", PARAMS.account_app_not_approved, ctx("Steve"));
    expect(copy).toEqual({
      title: "登录应用未获批准",
      body: `${APP_NAME}使用的微软应用（client_id）尚未获准访问 Minecraft 服务，与账户或网络无关。可在「设置 · 常规 · 高级」中更换为已获批准的 client_id。`,
      fix: { kind: "open_client_id_settings", label: "打开设置" },
      secondary: null,
    });
    expect(copy.title.length).toBeLessThanOrEqual(16);
    expect(bannedIn([copy.title, copy.body, copy.fix.label])).toEqual([]);
  });

  it("与登录弹窗上的同一条错误说的是同一句话", () => {
    const launch = failureCopy("account_app_not_approved", {}, ctx("Steve"));
    const login = microsoftLoginFailure("AppNotApproved", "x", undefined);
    expect([launch.title, launch.body]).toEqual([login.title, login.body]);
    expect(launch.fix.label).toBe(login.primary?.label);
  });
});

describe("启动失败：这个版本没有微软登录 client_id", () => {
  it("修复动作打开设置，不给重试也不给以离线方式进单人；与登录弹窗上的同一条错误说的是同一句话", () => {
    const launch = failureCopy("account_client_id_missing", PARAMS.account_client_id_missing, ctx("Steve"));
    expect(launch).toEqual({
      title: "此版本未内置微软登录",
      body: `此版本的${APP_NAME}未内置微软应用的 client_id，自行构建与 fork 的版本都是这样。如需登录，请在「设置 · 常规 · 高级」中填入自行注册并获准的 client_id。`,
      fix: { kind: "open_client_id_settings", label: "打开设置" },
      secondary: null,
    });
    const login = microsoftLoginFailure("MsaClientIdMissing", "x", undefined);
    expect([launch.title, launch.body, launch.fix.label]).toEqual([login.title, login.body, login.primary?.label]);
    expect(launch.title.length).toBeLessThanOrEqual(16);
    expect(bannedIn([launch.title, launch.body, launch.fix.label])).toEqual([]);
  });
});

/** 按钮字数：英文单词、版本号各按 1 个字计。 */
function buttonLength(label: string): number {
  return [...label.matchAll(/[A-Za-z0-9.]+|[^\sA-Za-z0-9.]/g)].length;
}

describe("启动失败的修复动作", () => {
  const copies = [
    ...FAILURE_CODES.map((code) => failureCopy(code, PARAMS[code], { ...ctx("Steve"), javaPinned: true })),
    failureCopy("java_pinned_missing", { ...PARAMS.java_pinned_missing, pinned_by: "global" }, ctx("Steve")),
    failureCopy("java_too_old", { ...PARAMS.java_too_old, pinned_by: "global" }, ctx("Steve")),
  ];

  it("字数的算法：英文单词与版本号各算 1 个字", () => {
    expect(buttonLength("切换到 Java 21")).toBe(5);
    expect(buttonLength("默认 Java 改回自动选择")).toBe(9);
  });

  it("按钮文案都在 2 到 8 个字之间", () => {
    const labels = copies.flatMap((c) => (c.secondary === null ? [c.fix.label] : [c.fix.label, c.secondary.label]));
    expect(labels.filter((label) => buttonLength(label) < 2 || buttonLength(label) > 8)).toEqual([]);
  });

  it("通知的操作都在 2 到 4 个字之间", () => {
    const labels = copies.map((c) => failureToastLabel(c.fix));
    expect(labels.filter((label) => buttonLength(label) < 2 || buttonLength(label) > 4)).toEqual([]);
  });

  it("改默认 Java 与改实例的 Java 在按钮和通知里都分得开，放得下的动作通知沿用按钮文案", () => {
    const global = failureCopy("java_too_old", { ...PARAMS.java_too_old, pinned_by: "global" }, ctx("Steve")).fix;
    const instance = failureCopy("java_too_old", PARAMS.java_too_old, ctx("Steve")).fix;
    expect(global.label).toBe("默认 Java 改回自动");
    expect(failureToastLabel(global)).toBe("改回自动");
    expect(instance.label).toBe("改为自动选择");
    expect(failureToastLabel(instance)).toBe("改为自动");
    expect(failureToastLabel({ kind: "download_java", label: "下载 Java 21" })).toBe("下载 Java 21");
    expect(failureToastLabel({ kind: "reinstall_loader", label: "重新安装加载器" })).toBe("重新安装");
  });
});

describe("启动失败：版本文件有问题", () => {
  it("缺主类才说找不到启动入口；JSON 写坏时 reason 是解析器的原话，不能说成 mainClass", () => {
    const missing = failureCopy("version_broken", { reason: "missing_main_class" }, ctx("Steve"));
    expect(missing.body).toContain("mainClass");
    const unreadable = failureCopy("version_broken", { reason: "expected value at line 1 column 3" }, ctx("Steve"));
    expect(unreadable.title).toBe("版本文件不完整");
    expect(unreadable.body).not.toContain("mainClass");
    expect(unreadable.body).toContain("无法解析版本 JSON");
  });
});

describe("启动失败：同时运行的游戏", () => {
  it("本地库正被另一局使用：点名在用的那一局，修复动作是重试；标题不超过 16 字", () => {
    const copy = failureCopy("natives_in_use", PARAMS.natives_in_use, ctx("Steve"));
    expect(copy).toEqual({
      title: "本地库正被另一个游戏使用",
      body: "「生存」正在运行，与此实例共用同一份本地库，此次启动需要更新其中的文件。请先结束「生存」再启动。",
      fix: { kind: "retry", label: "重试" },
      secondary: null,
    });
    expect(copy.title.length).toBeLessThanOrEqual(16);
    expect(() => failureCopy("natives_in_use", { dir: "D:/mc" }, ctx("Steve"))).toThrow("缺少插值参数 instance");
  });

  it("下载失败：带 other_games 时正文末尾补一句文件可能被占用，不带时与原来相同", () => {
    const plain = failureCopy("files_failed", PARAMS.files_failed, ctx("Steve"));
    expect(plain.body).toBe("已在所有下载源上重试过。连接超时。");
    const busy = failureCopy("files_failed", { ...PARAMS.files_failed, reason: "另一个程序正在使用此文件，进程无法访问。", other_games: 1 }, ctx("Steve"));
    expect(busy.body).toBe("已在所有下载源上重试过。另一个程序正在使用此文件，进程无法访问。文件可能正被同时运行的游戏占用，请先结束其他游戏再重试。");
    expect(busy.title).toBe(plain.title);
  });
});

describe("多局同时运行的提示与确认", () => {
  it("准入：加载中与工作目录相同各一句，点名挡路的那一局", () => {
    expect(LAUNCH_COPY.admission({ kind: "loading", by: "生存" })).toBe("「生存」正在启动，完成后才能启动其他实例");
    expect(LAUNCH_COPY.admission({ kind: "working_dir", by: "生存" })).toBe("「生存」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行");
  });

  it("基底在忙：与实例锁的说法同一句式", () => {
    expect(LAUNCH_COPY.baseBusy("原版 1.21", "running")).toBe("它依赖的实例「原版 1.21」正在运行，结束后才能启动");
    expect(LAUNCH_COPY.baseBusy("原版 1.21", "moving")).toBe("它依赖的实例「原版 1.21」正在移动到其他游戏目录，结束后才能启动");
  });

  it("同号确认：标题点名要启动的实例，正文点名正用着账户的那一局与账户名", () => {
    expect(CONFIRM_COPY.sameAccount("创造", "生存", "Steve")).toEqual({
      title: "用同一账户启动「创造」？",
      body: "「生存」正在使用账户 Steve。两个游戏进入同一服务器时，后进入的将使先进入的断开连接。请勿让两个游戏同时加入服务器。好友看到的在线状态以最后加入的为准。",
      confirmLabel: "启动",
    });
  });

  it("关闭确认：一局时不写局数，多局写局数；零局是调用方的错", () => {
    expect(CONFIRM_COPY.closeWithSessions(1)).toBe(`游戏将继续运行。游戏结束前重新打开${APP_NAME}可重新连接本次游戏，否则本次游戏的游玩时长与崩溃诊断将不会记录。`);
    expect(CONFIRM_COPY.closeWithSessions(3)).toBe(`3 个游戏将继续运行。游戏结束前重新打开${APP_NAME}可重新连接这些游戏，否则它们的游玩时长与崩溃诊断将不会记录。`);
    expect(() => CONFIRM_COPY.closeWithSessions(0)).toThrow("局数为 0");
  });

  it("新文案不含禁用词", () => {
    const texts = [
      LAUNCH_COPY.admission({ kind: "loading", by: "生存" }),
      LAUNCH_COPY.admission({ kind: "working_dir", by: "生存" }),
      LAUNCH_COPY.baseBusy("原版", "launching"),
      ...Object.values(CONFIRM_COPY.sameAccount("创造", "生存", "Steve")),
      CONFIRM_COPY.closeWithSessions(2),
    ];
    expect(bannedIn(texts)).toEqual([]);
  });
});

describe("启动失败：路径含 Java 无法读取的字符", () => {
  it("点名字符与路径，告诉玩家怎么避开；标题不超过 16 字", () => {
    const copy = failureCopy("path_unsupported", { char: "한", path: "D:/Games/versions/한글/한글.jar" }, ctx("Steve"));
    expect(copy.title.length).toBeLessThanOrEqual(16);
    expect(copy.body).toContain("「한」");
    expect(copy.body).toContain("D:/Games/versions/한글/한글.jar");
    expect(copy.body).toContain("更改实例名称");
    expect(bannedIn([copy.title, copy.body])).toEqual([]);
  });

  const RENAME = { kind: "rename_instance", label: "重命名实例" };
  const CHANGE_DIR = { kind: "change_game_dir", label: "更换游戏目录" };
  const fixes = (path: string) => {
    const { fix, secondary } = failureCopy("path_unsupported", { char: "한", path }, ctx("Steve"));
    return [fix, secondary];
  };

  it("字符在实例名里时先给重命名实例，在游戏目录里时先给更换游戏目录，另一个放第二个按钮", () => {
    expect(fixes("D:/Games/versions/한글/한글.jar")).toEqual([RENAME, CHANGE_DIR]);
    expect(fixes("D:\\Games\\versions\\한글")).toEqual([RENAME, CHANGE_DIR]);
    expect(fixes("D:\\한글\\.minecraft\\versions\\1.21\\1.21.jar")).toEqual([CHANGE_DIR, RENAME]);
    // 两段都有：只改实例名消不掉，先换游戏目录
    expect(fixes("D:\\한글\\versions\\한글\\한글.jar")).toEqual([CHANGE_DIR, RENAME]);
  });

  it("没有隔离的实例以游戏目录为工作目录，路径里没有 versions 那一段：给更换游戏目录", () => {
    expect(fixes("D:\\한글\\.minecraft")).toEqual([CHANGE_DIR, RENAME]);
  });
});

describe("微软登录失败：服务故障与应用未获批准", () => {
  it("ServiceUnavailable：说明是微软一侧的故障，主按钮重试", () => {
    expect(microsoftLoginFailure("ServiceUnavailable", "微软登录服务暂时不可用（XSTS 授权：HTTP 503）", { step: "XSTS 授权", status: 503 })).toEqual({
      title: "微软登录服务暂时不可用",
      body: "微软服务出现故障，并非账户或网络问题。请稍后重试。",
      primary: { kind: "retry", label: "重试" },
      secondary: null,
      page: null,
      closeOnly: false,
    });
  });

  it("ServiceUnavailable 的文案不随 detail 变：429 或缺 detail 时相同", () => {
    const base = microsoftLoginFailure("ServiceUnavailable", "x", { step: "Minecraft 登录", status: 503 });
    expect(microsoftLoginFailure("ServiceUnavailable", "y", { step: "刷新令牌", status: 429 })).toEqual(base);
    expect(microsoftLoginFailure("ServiceUnavailable", "z", undefined)).toEqual(base);
  });

  it("AppNotApproved：说明是应用的审批问题，主按钮打开设置、次按钮复制错误信息，不给重试", () => {
    const copy = microsoftLoginFailure("AppNotApproved", "使用的微软应用未获准访问 Minecraft 服务（Invalid app registration）", undefined);
    expect(copy).toEqual({
      title: "登录应用未获批准",
      body: `${APP_NAME}使用的微软应用（client_id）尚未获准访问 Minecraft 服务，与账户或网络无关。可在「设置 · 常规 · 高级」中更换为已获批准的 client_id。`,
      primary: { kind: "open_client_id_settings", label: "打开设置" },
      secondary: { kind: "copy_error", label: "复制错误信息" },
      page: null,
      closeOnly: false,
    });
    expect([copy.primary?.kind, copy.secondary?.kind]).not.toContain("retry");
  });

  it("MsaClientIdMissing：说明是这个构建没有内置 client_id，只给打开设置，不给重试也不给复制", () => {
    const copy = microsoftLoginFailure("MsaClientIdMissing", "此版本未内置微软登录 client_id", undefined);
    expect(copy).toEqual({
      title: "此版本未内置微软登录",
      body: `此版本的${APP_NAME}未内置微软应用的 client_id，自行构建与 fork 的版本都是这样。如需登录，请在「设置 · 常规 · 高级」中填入自行注册并获准的 client_id。`,
      primary: { kind: "open_client_id_settings", label: "打开设置" },
      secondary: null,
      page: null,
      closeOnly: false,
    });
  });

  it("向导期间去掉「打开设置」：只给关闭，正文补一句先走完向导，复制错误信息留着；别的失败原样不动", () => {
    const unapproved = withoutSettingsAction(microsoftLoginFailure("AppNotApproved", "x", undefined));
    expect(unapproved).toMatchObject({ primary: null, secondary: { kind: "copy_error" }, closeOnly: true });
    expect(unapproved.body).toBe(`${APP_NAME}使用的微软应用（client_id）尚未获准访问 Minecraft 服务，与账户或网络无关。可在「设置 · 常规 · 高级」中更换为已获批准的 client_id。请先完成向导，再到设置中填写或更换。`);
    const missing = withoutSettingsAction(microsoftLoginFailure("MsaClientIdMissing", "x", undefined));
    expect(missing).toMatchObject({ primary: null, secondary: null, closeOnly: true });
    expect(missing.body?.endsWith("请先完成向导，再到设置中填写或更换。")).toBe(true);
    const network = microsoftLoginFailure("Http", "x", undefined);
    expect(withoutSettingsAction(network)).toBe(network);
    expect(bannedIn([unapproved.body, missing.body])).toEqual([]);
  });

  it("向导期间去掉「打开设置」：放在次按钮上的也去掉，主按钮留着时不改初始焦点", () => {
    const copy = withoutSettingsAction({
      title: "t",
      body: "b。",
      primary: { kind: "retry", label: "重试" },
      secondary: { kind: "open_client_id_settings", label: "打开设置" },
      page: null,
      closeOnly: false,
    });
    expect(copy).toEqual({ title: "t", body: "b。请先完成向导，再到设置中填写或更换。", primary: { kind: "retry", label: "重试" }, secondary: null, page: null, closeOnly: false });
  });

  it("新增的登录失败文案不含禁用词", () => {
    const codes = ["ServiceUnavailable", "AppNotApproved", "MsaClientIdMissing", "XstsChildAccount", "XstsAdultVerificationRequired", "MinecraftProfileNotFound"] as const;
    const texts = codes.flatMap((code) => {
      const copy = microsoftLoginFailure(code, "x", undefined);
      return [copy.title, copy.body, copy.primary === null ? null : copy.primary.label, copy.secondary === null ? null : copy.secondary.label, copy.page === null ? null : copy.page.label];
    });
    expect(texts).toHaveLength(30);
    expect(bannedIn(texts)).toEqual([]);
  });
});
