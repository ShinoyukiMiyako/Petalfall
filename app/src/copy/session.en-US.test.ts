// 启动会话文案的英文界面：挑句子的逻辑选到英文，句末标点与单复数各按英文处理。
import { describe, expect, it } from "vitest";
import { AVATAR_LINE, failureCopy, failureToastLabel, LAUNCH_COPY, launchWarningCopy, phaseLabel, sentence, SESSION_COPY, type FailureContext } from "./session";

const STEVE: FailureContext = { accountName: "Steve", accountKind: "microsoft", javaPinned: false };

describe("阶段与会话副行", () => {
  it("结束的会话按原因取说法", () => {
    expect(phaseLabel("running", null)).toBe("Playing");
    expect(phaseLabel("stopped", "cancelled")).toBe("Launch canceled");
    expect(phaseLabel("stopped", "exited")).toBe("Game ended");
  });

  it("文件数、分钟数与提醒数分单复数", () => {
    expect(SESSION_COPY.downloadProgress(0, 1, 1024 * 1024)).toBe("0/1 file · 1.0 MB/s");
    expect(SESSION_COPY.downloadProgress(0, 24, 1024 * 1024)).toBe("0/24 files · 1.0 MB/s");
    expect([0.4, 1.9, 2].map(SESSION_COPY.played)).toEqual(["Played for less than a minute", "Played for 1 minute", "Played for 2 minutes"]);
    expect([0, 1, 2].map(SESSION_COPY.stageWarnings)).toEqual(["0 warnings", "1 warning", "2 warnings"]);
  });

  it("加载中的头像副行写当前阶段", () => {
    expect(AVATAR_LINE.loading("launching", "99%")).toBe("Starting · 99%");
  });
});

describe("启动入口的禁用原因", () => {
  it("准入按种类各一句，点名挡路的那一局", () => {
    expect(LAUNCH_COPY.admission({ kind: "loading", by: "Survival" })).toBe("Can't launch another instance while “Survival” is starting");
    expect(LAUNCH_COPY.admission({ kind: "working_dir", by: "Survival" })).toBe(
      "“Survival” is running and shares a game directory with this instance. Turn on version isolation for one of them to run both at the same time",
    );
  });

  it("基底在忙：写明它在做什么", () => {
    expect(LAUNCH_COPY.baseBusy("Vanilla 1.21", "running")).toBe("Can't launch while “Vanilla 1.21”, which this instance depends on, is running");
    expect(LAUNCH_COPY.baseBusy("Vanilla 1.21", "moving")).toBe("Can't launch while “Vanilla 1.21”, which this instance depends on, is being moved to another game directory");
  });
});

describe("拼句时的句末标点", () => {
  it("没有句末标点才补英文句点", () => {
    expect(sentence("Connection timed out")).toBe("Connection timed out.");
    expect(sentence("Connection timed out.")).toBe("Connection timed out.");
  });
});

describe("启动失败", () => {
  it("固定的 Java 太旧：默认 Java 与实例指定的 Java 说法与修复动作不同，通知上用短写法", () => {
    const params = { current: 17, major: 21, mc_version: "1.21.1" };
    const global = failureCopy("java_too_old", { ...params, pinned_by: "global" }, STEVE);
    expect(global).toEqual({
      title: "Java 17 can't run 1.21.1",
      body: "Minecraft 1.21.1 requires Java 21 or later. The default Java in Settings is set to Java 17.",
      fix: { kind: "auto_default_java", label: "Set default Java to automatic" },
      secondary: { kind: "pick_java", label: "Choose Java" },
    });
    expect(failureToastLabel(global.fix)).toBe("Reset to automatic");
    const instance = failureCopy("java_too_old", { ...params, pinned_by: "instance" }, STEVE);
    expect(instance.body).toBe("Minecraft 1.21.1 requires Java 21 or later.");
    expect(failureToastLabel(instance.fix)).toBe("Set to automatic");
    expect(failureToastLabel({ kind: "download_java", label: "Download Java 21" })).toBe("Download Java 21");
  });

  it("登录服务故障：微软账户写微软，外置登录账户不写", () => {
    expect(failureCopy("account_service_down", {}, STEVE).title).toBe("Microsoft sign-in is temporarily unavailable");
    expect(failureCopy("account_service_down", {}, { ...STEVE, accountKind: "authlib" })).toMatchObject({
      title: "Sign-in is temporarily unavailable",
      body: "The sign-in service is having problems. This has nothing to do with the account Steve. Try again later.",
    });
  });

  it("缺文件按个数分单复数", () => {
    expect(failureCopy("files_offline", { count: 1 }, STEVE).body).toBe("1 file is still missing, and there is no internet connection.");
    expect(failureCopy("files_offline", { count: 3 }, STEVE).body).toBe("3 files are still missing, and there is no internet connection.");
  });

  it("下载与起进程失败：原因接在正文里、补上句点；文件可能被占用时多一句提示", () => {
    const params = { count: 1, reason: "Couldn't read or write D:/mc/a.jar" };
    const alone = failureCopy("files_failed", params, STEVE);
    expect(alone.title).toBe("1 file failed to download");
    expect(alone.body).toBe("All download sources have been tried. Couldn't read or write D:/mc/a.jar.");
    expect(failureCopy("files_failed", { ...params, other_games: 1 }, STEVE).body).toBe(
      "All download sources have been tried. Couldn't read or write D:/mc/a.jar. Another running game may be using the files. Stop the other games, then try again.",
    );
    expect(failureCopy("spawn_failed", { message: "Couldn't start C:/jdk/bin/java.exe: Access is denied. (os error 5)" }, { ...STEVE, javaPinned: true })).toEqual({
      title: "Couldn't start the game process",
      body: "Couldn't start C:/jdk/bin/java.exe: Access is denied. (os error 5).",
      fix: { kind: "open_logs", label: "Full log" },
      secondary: { kind: "auto_java", label: "Select Java automatically" },
    });
  });

  it("缺主类与读不懂版本 JSON 各一句", () => {
    expect(failureCopy("version_broken", { reason: "missing_main_class" }, STEVE).body).toBe("The launch entry point (mainClass) wasn't found. The version JSON may not have been merged correctly.");
    expect(failureCopy("version_broken", { reason: "expected value at line 1" }, STEVE).body).toBe("The version JSON can't be parsed. The file may be damaged or modified.");
  });
});

describe("启动提醒", () => {
  it("按码取标题、正文与动作", () => {
    expect(launchWarningCopy("mod_duplicate")).toEqual({
      title: "Duplicate mods",
      body: "The same mod is installed more than once, so the game may fail to start. Remove the extra files on the Mods tab.",
      action: { kind: "open_mods", label: "View mods" },
    });
    expect(launchWarningCopy("assets_incomplete").action).toEqual({ kind: "repair_instance", label: "Download missing files" });
  });
});
