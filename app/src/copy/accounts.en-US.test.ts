// 英文界面上的账户类型与微软登录失败卡：错误码到句子、按钮的对应。
import { expect, it } from "vitest";
import { accountKindLabel, DEVICE_CODE_TIMEOUT_CODE, microsoftLoginFailure, withoutSettingsAction } from "./accounts";

it("账户类型：外置登录带上服务器名", () => {
  expect([accountKindLabel("microsoft", null), accountKindLabel("offline", null), accountKindLabel("authlib", "LittleSkin")]).toEqual(["Microsoft account", "Offline account", "authlib-injector · LittleSkin"]);
  expect(() => accountKindLabel("authlib", null)).toThrow("缺少服务器名");
});

it("按错误码挑标题、正文与按钮；XErr 有就附在句末", () => {
  expect(microsoftLoginFailure(DEVICE_CODE_TIMEOUT_CODE, "x", null)).toEqual({
    title: "Couldn't reach the Microsoft sign-in service",
    body: null,
    primary: { kind: "retry", label: "Retry" },
    secondary: null,
    page: null,
    closeOnly: false,
  });
  expect(microsoftLoginFailure("MinecraftProfileNotFound", "x", null)).toMatchObject({
    title: "This account doesn't have Minecraft",
    primary: { kind: "retry", label: "Retry" },
    secondary: { kind: "use_offline", label: "Use an offline account" },
    page: { url: "https://www.minecraft.net/msaprofile/mygames/editprofile", label: "Open Minecraft website" },
  });
  expect(microsoftLoginFailure("XstsChildAccount", "x", null).page).toEqual({ url: "https://account.microsoft.com/family", label: "Open Microsoft Family Safety" });
  expect(microsoftLoginFailure("XstsAdultVerificationRequired", "x", { xerr: 2148916236 }).body).toBe("Complete the verification on the Xbox website, then try again (XErr 2148916236).");
  expect(microsoftLoginFailure("XstsAdultVerificationRequired", "x", null).body).toBe("Complete the verification on the Xbox website, then try again.");
  expect(microsoftLoginFailure("XstsBanned", "x", null)).toMatchObject({ title: "This Xbox account is banned", primary: null, secondary: null, closeOnly: true });
});

it("没有专门说法的失败：正文加半角括号的错误码，另给复制", () => {
  expect(microsoftLoginFailure("Dpapi", "Couldn't encrypt the credentials", null)).toEqual({
    title: "Microsoft sign-in failed",
    body: "Couldn't encrypt the credentials (Dpapi)",
    primary: { kind: "retry", label: "Retry" },
    secondary: { kind: "copy_error", label: "Copy error details" },
    page: null,
    closeOnly: false,
  });
});

it("向导期间补的一句与正文之间空一格；没有正文时只有这一句", () => {
  const settings = { kind: "open_client_id_settings", label: "Open Settings" } as const;
  const card = { title: "t", body: "Not approved.", primary: settings, secondary: null, page: null, closeOnly: false };
  expect(withoutSettingsAction(card)).toEqual({
    title: "t",
    body: "Not approved. Finish the setup wizard first, then enter or change the client_id in Settings.",
    primary: null,
    secondary: null,
    page: null,
    closeOnly: true,
  });
  expect(withoutSettingsAction({ ...card, body: null }).body).toBe("Finish the setup wizard first, then enter or change the client_id in Settings.");
});
