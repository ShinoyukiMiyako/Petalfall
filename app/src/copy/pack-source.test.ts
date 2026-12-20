import { describe, expect, it } from "vitest";
import { APP_NAME } from "../lib/app-info";
import { fileUnavailableText, PACK_SOURCE_COPY, PACK_UPDATE_BLOCKED_COPY, platformMalwareText, unreachableText } from "./pack-source";

describe("整合包平台来源文案", () => {
  it("unreachableText 按平台与原因给出对应说法，密钥缺失与被拒提示更新产品后可能恢复", () => {
    expect(unreachableText("curseforge", "key_missing")).toBe(`无法连接 CurseForge，更新${APP_NAME}后可能恢复`);
    expect(unreachableText("curseforge", "key_rejected")).toBe(`无法连接 CurseForge，更新${APP_NAME}后可能恢复`);
    expect(unreachableText("curseforge", "rate_limited")).toBe("CurseForge 请求过于频繁，请稍后重试");
    expect(unreachableText("curseforge", "server_error")).toBe("CurseForge 服务暂时不可用，请稍后重试");
    expect(unreachableText("curseforge", "incomplete")).toBe("无法完整读取 CurseForge 的版本信息，请稍后重试");
    expect(unreachableText("curseforge", "network")).toBe("无法连接 CurseForge");
    expect(unreachableText("modrinth", "network")).toBe("无法连接 Modrinth");
  });

  it("fileUnavailableText 按引用文件状态说明原因，未知状态走通用不可用说法", () => {
    expect(fileUnavailableText("malware")).toContain("恶意代码");
    expect(fileUnavailableText("withdrawn")).toContain("已撤下或归档");
    expect(fileUnavailableText("missing")).toContain("已不存在");
    expect(fileUnavailableText("unusable")).toBe("此版本引用了平台上已不可用的文件，无法更新");
    expect(fileUnavailableText("future_state")).toBe("此版本引用了平台上已不可用的文件，无法更新");
  });

  it("platformMalwareText 提醒停用当前版本，PACK_SOURCE_COPY 按平台名格式化", () => {
    expect(platformMalwareText).toContain("恶意代码");
    expect(platformMalwareText).toContain("停用");
    expect(PACK_SOURCE_COPY.viewOnPlatform("curseforge")).toBe("在 CurseForge 上查看");
    expect(PACK_SOURCE_COPY.currentMissing("curseforge")).toBe("在 CurseForge 上未找到当前版本");
    expect(PACK_SOURCE_COPY.takenDownTitle("curseforge")).toBe("当前版本已从 CurseForge 撤下");
    expect(PACK_SOURCE_COPY.unlisted("modrinth")).toBe("当前版本已不在 Modrinth 的版本列表中");
  });

  it("更新任务手动下载清单的文案写明「重新更新」", () => {
    expect(PACK_UPDATE_BLOCKED_COPY.reupdate).toBe("重新更新");
    expect(PACK_UPDATE_BLOCKED_COPY.restrictedOn).toContain("重新更新");
    expect(PACK_UPDATE_BLOCKED_COPY.restrictedOff).toContain("重新更新");
  });
});
