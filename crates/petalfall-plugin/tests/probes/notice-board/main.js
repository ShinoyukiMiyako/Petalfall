// 公告板探针。界面恰好 200 个节点（列表项、键值项各算一个，列表项尾部的徽标另算一个），
// 门槛测试拿它量渲染、事件往返与内存；reload 事件联网取一次公告并存起来。

const NOTICE_URL = "https://api.example.net/notice";
// 列容器 1、标题行 5、键值 4、分隔线 1、列表 1，加上每条公告 2 个节点：12 + 94 × 2 = 200。
const LIST_SIZE = 94;

function defaultNotices() {
  const notices = [];
  for (let i = 1; i <= LIST_SIZE; i++) {
    notices.push({
      id: "n" + i,
      title: "第 " + i + " 条公告",
      date: "2026-11-" + String((i % 28) + 1).padStart(2, "0"),
      pinned: i <= 3,
    });
  }
  return notices;
}

export function activate(ctx) {
  ctx.panels.on("board", {
    render: async (view) => board(view, await latest()),
    event: async (view, e) => (e.action === "reload" ? board(view, await refresh()) : null),
  });
  ctx.commands.on("refresh", async () => {
    await refresh();
    await petalfall.notify("info", "公告已刷新");
  });
}

async function latest() {
  const saved = await petalfall.storage.get("latest");
  return saved === undefined ? defaultNotices() : saved;
}

async function refresh() {
  const res = await petalfall.net.fetch({ url: NOTICE_URL, timeoutMs: 8000 });
  if (res.status !== 200) throw new Error("公告接口返回 " + res.status);
  const notices = res.json().items;
  await petalfall.storage.set("latest", notices);
  return notices;
}

function board(view, notices) {
  const shown = notices.slice(0, LIST_SIZE);
  return {
    type: "column",
    children: [
      {
        type: "row",
        align: "between",
        children: [
          { type: "text", role: "heading", text: "服务器公告" },
          { type: "badge", tone: "info", text: shown.length + " 条" },
          { type: "button", variant: "primary", label: "刷新", action: "reload" },
          { type: "button", variant: "quiet", label: "官网", openUrl: "https://example.net/" },
        ],
      },
      {
        type: "kv",
        items: [
          { label: "实例", value: view.instanceId },
          { label: "公告", value: String(shown.length) },
          { label: "置顶", value: String(shown.filter((n) => n.pinned).length) },
        ],
      },
      { type: "divider" },
      {
        type: "list",
        items: shown.map((n) => ({
          key: n.id,
          title: n.title,
          subtitle: n.date,
          trailing: { type: "badge", tone: n.pinned ? "caution" : "neutral", text: n.pinned ? "置顶" : "公告" },
        })),
      },
    ],
  };
}
