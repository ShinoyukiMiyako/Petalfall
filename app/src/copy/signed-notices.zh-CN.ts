// 订阅的签名整合包在启动前同步时发的通知、与启动前确认里取消订阅后的通知：简体中文源表。
// 发出它们的是状态容器，状态层不能引入页面目录，所以放在公共文案里。

export const SIGNED_NOTICE_COPY = {
  /** serial 是本地已同步的那一版；没有同步记录时为 null。 */
  unreachable: (serial: number | null) => ({ title: "无法连接整合包服务器", body: serial === null ? "已按当前版本启动" : `已按已同步的第 ${serial} 版启动` }),
  expired: { title: "整合包清单已过期", body: "服主很久未重新签发，本次按当前版本启动" },
  retired: { title: "此整合包已停服", body: "已停止同步更新，本次按当前版本启动" },
  moved: { title: "整合包已迁址", body: "请确认新地址后再同步更新，本次按当前版本启动" },
  signerRotated: (fingerprint: string) => ({ title: "整合包签名者已更换", body: `新签名者指纹：${fingerprint}` }),
  newGroups: { title: "整合包新增可选组", body: "可在整合包卡中调整选中的可选组" },
  unsubscribed: { title: "已取消订阅", body: "已停用整合包管理的 Mod，现有文件已保留" },
} as const;
