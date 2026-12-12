// 签名整合包启动前通知的繁体译表，与 signed-notices.zh-CN.ts 同名同形。

import type { Copy } from "../lib/i18n";
import type * as zh from "./signed-notices.zh-CN";

export const SIGNED_NOTICE_COPY = {
  unreachable: (serial) => ({ title: "無法連線到整合包伺服器", body: serial === null ? "已使用目前版本啟動" : `已使用本機已同步的第 ${serial} 版啟動` }),
  expired: { title: "整合包清單已過期", body: "服主很久未重新簽署，本次使用目前版本啟動" },
  retired: { title: "此整合包已停止服務", body: "已停止同步更新，本次使用目前版本啟動" },
  moved: { title: "整合包已遷移到新網址", body: "請確認新網址後再同步更新，本次使用目前版本啟動" },
  signerRotated: (fingerprint) => ({ title: "整合包簽署者已更換", body: `新簽署者的指紋：${fingerprint}` }),
  newGroups: { title: "整合包新增了選用群組", body: "可在整合包卡片中調整選取的選用群組" },
  unsubscribed: { title: "已取消訂閱", body: "已停用整合包管理的模組，現有檔案已保留" },
} satisfies Copy<typeof zh.SIGNED_NOTICE_COPY>;
