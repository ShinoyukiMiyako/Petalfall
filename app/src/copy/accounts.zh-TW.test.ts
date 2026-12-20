// 繁体界面上的账户类型与微软登录失败卡：错误码到句子、按钮的对应。
import { expect, it } from "vitest";
import { accountKindLabel, microsoftLoginFailure, withoutSettingsAction } from "./accounts";

it("账户类型：外置登录带上服务器名", () => {
  expect([accountKindLabel("microsoft", null), accountKindLabel("offline", null), accountKindLabel("authlib", "LittleSkin")]).toEqual(["Microsoft 帳號", "離線帳號", "外置登入 · LittleSkin"]);
});

it("按错误码挑标题、正文与按钮；没有专门说法的附上错误码", () => {
  expect(microsoftLoginFailure("DeviceCodeExpired", "x", null)).toEqual({
    title: "代碼已過期",
    body: "請重新取得代碼後重試。",
    primary: { kind: "retry", label: "重新取得代碼" },
    secondary: null,
    page: null,
    closeOnly: false,
  });
  expect(microsoftLoginFailure("XstsAdultVerificationRequired", "x", { xerr: 2148916236 }).body).toBe("請先在 Xbox 官方網站完成身分驗證，然後重試（XErr 2148916236）。");
  expect(microsoftLoginFailure("XstsAdultVerificationRequired", "x", null).page).toEqual({ url: "https://aka.ms/XboxAgeVerification", label: "開啟 Xbox 官方網站" });
  expect(microsoftLoginFailure("Dpapi", "無法加密登入資訊", null)).toMatchObject({ title: "Microsoft 登入失敗", body: "無法加密登入資訊（Dpapi）", secondary: { kind: "copy_error", label: "複製錯誤訊息" } });
});

it("向导期间补的一句直接接在正文后面", () => {
  const card = { title: "t", body: "尚未核准。", primary: { kind: "open_client_id_settings", label: "開啟設定" } as const, secondary: null, page: null, closeOnly: false };
  expect(withoutSettingsAction(card)).toMatchObject({ body: "尚未核准。請先完成首次啟動精靈，再到設定中填寫或更換。", primary: null, closeOnly: true });
});
