import { describe, expect, it } from "vitest";
import type { BlockedFileDto } from "../ipc/modpack";
import { APP_NAME } from "../lib/app-info";
import { taskFailureReason } from "./flows";

function blocked(n: number): BlockedFileDto[] {
  return Array.from({ length: n }, (_, i) => ({
    project_id: 900_000 + i,
    file_id: 5_000_000 + i,
    file_name: `blocked-${i}.jar`,
    web_url: `https://www.curseforge.com/minecraft/mc-mods/blocked-${i}/files/${5_000_000 + i}`,
    destination: `mods/blocked-${i}.jar`,
    sha1: null,
    fingerprint: 0,
    size: null,
  }));
}

describe("taskFailureReason", () => {
  it("CurseForge 拒绝下载密钥：提示更新后可能恢复，不让玩家去设环境变量，也不露后端的地址与状态码", () => {
    expect(taskFailureReason({ code: "curseforge_key_rejected", message: "CurseForge 拒绝了下载密钥（HTTP 401）：https://edge.forgecdn.net/files/1/2/a.jar" })).toBe(
      `无法连接 CurseForge，更新${APP_NAME}后可能恢复`,
    );
  });

  it("包里有文件只能从 CurseForge 下载又没配密钥：说明要设置哪个环境变量，不露「该源已禁用」这样的排查原文", () => {
    expect(taskFailureReason({ code: "curseforge_key_missing", message: "CurseForge API key 未配置（环境变量 PETALFALL_CURSEFORGE_API_KEY 缺失），该源已禁用" })).toBe(
      "部分文件只能从 CurseForge 下载。请先设置环境变量 PETALFALL_CURSEFORGE_API_KEY",
    );
  });

  it("需要手动下载的文件：按清单写出个数，一个与多个同一句式", () => {
    const message = "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：a.jar";
    expect(taskFailureReason({ code: "distribution_blocked", message, blocked_files: blocked(1) })).toBe("有 1 个文件需要到 CurseForge 网页手动下载");
    expect(taskFailureReason({ code: "distribution_blocked", message, blocked_files: blocked(37) })).toBe("有 37 个文件需要到 CurseForge 网页手动下载");
  });

  it("较早的任务日志没有清单：照后端原文（原文里列着文件名）", () => {
    const message = "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：a.jar、b.jar";
    expect(taskFailureReason({ code: "distribution_blocked", message })).toBe(message);
  });

  it("不支持的压缩方式：给统一说法", () => {
    expect(taskFailureReason({ code: "modpack_unsupported_compression", message: "整合包用了不支持的压缩方式（方法编号 93）：overrides/a.txt" })).toBe(
      "整合包使用了不支持的压缩方式。请使用整合包作者发布的原始文件重试",
    );
  });

  it("整合包里的文件撞上实例自己的版本文件：照后端原文，出路（换一个实例名）写在原文里", () => {
    const message = "整合包里的 overrides/周末包.json 落在实例「周末包」自己的版本文件（版本 JSON、主 jar 或 natives 目录）上，换一个实例名再导入";
    expect(taskFailureReason({ code: "modpack_unsafe_path", message })).toBe(message);
  });

  it("整合包要用的版本目录名下已有别的版本：照后端原文，是哪个版本、该怎么办都写在原文里", () => {
    const message = "游戏目录里已有一个叫「1.20.1」的版本，它装着 Forge，不是这个整合包要用的原版 1.20.1。导入会把它的版本文件换掉，先给它改个名字再导入";
    expect(taskFailureReason({ code: "modpack_base_occupied", message })).toBe(message);
  });

  it("其余照后端原文", () => {
    expect(taskFailureReason({ code: "download_failed", message: "跳转次数过多：https://x/a.jar" })).toBe("跳转次数过多：https://x/a.jar");
  });
});
