import type { GalleryEntry } from "../dev/gallery-types";
import { GalleryRow } from "../dev/GalleryKit";
import { ExternalLinkProvider } from "./external-link";
import { RemoteImageProvider } from "./remote-image";
import { parseBody, parseHtml, parseMarkdown } from "./richtext-parse";
import { RichText } from "./RichText";

const NOTES = parseMarkdown(`## 0.2.1

- 发现页支持按实例筛选
- 修复 \`config.json\` 损坏时无法启动的问题
- 下载任务页的总进度环在没有任务时显示「--」

详见 [发布页](https://example.com/releases)。

\`\`\`
-XX:+UseZGC -XX:+ZGenerational
\`\`\``);

const DESCRIPTION = parseHtml(`<h1>Sodium</h1><p>一款<strong>现代化</strong>的渲染引擎，<em>大幅</em>提升帧率。</p><ol><li>兼容 Fabric</li><li>开箱即用</li></ol><p><a href="https://modrinth.com/mod/sodium">项目主页</a></p>`);

// 图片取不到：第一个链接里只有图，留下替代文字；第二个没写替代文字，留下网址
const PAGE = parseBody(
  `<center>

<a href="https://discord.gg/example"><img src="https://example.com/discord.png" alt="Discord"></a> <a href="https://github.com/example/repo"><img src="https://example.com/github.png"></a>

居中的一段，见 <a href="https://example.com/wiki">文档</a>

</center>

| 版本 | 加载器 | 状态 | 命令 |
|:----:|--------|------|-----:|
| 1.21 及以上 | Fabric、NeoForge、Quilt | **支持** | \`/example settings reload --all-dimensions\` |
| 1.12.2 | Forge | 不再更新 | \`/example\` |`,
  "markdown",
);

// 写了宽高、过了一阵才取不到的横幅与配图：一直摆在视口里，留着位置，空位中央写出替代文字
const SLOW = parseHtml(
  `<p><a href="https://example.com/server"><img src="https://example.com/banner.png" alt="加入服务器" width="1000" height="200"></a></p><p><img src="https://example.com/map.png" alt="出生点地图预览" width="800" height="300"></p>`,
);

// 陈列里没有外壳登记取图的通道：配图一律当取不到，不显示
const noImages = () => Promise.reject(new Error("陈列不取远程图"));
const slowNoImages = () => new Promise<string>((_, reject) => setTimeout(() => reject(new Error("陈列不取远程图")), 1500));

// 陈列跑在开发服务器的浏览器页里，链接直接开新标签页即可
const openInTab = (url: string) => {
  window.open(url, "_blank", "noopener,noreferrer");
};

export const gallery: GalleryEntry = {
  title: "RichText",
  group: "数据展示",
  order: 20,
  render: () => (
    <RemoteImageProvider resolve={noImages}>
      <ExternalLinkProvider open={openInTab}>
        <GalleryRow label="更新说明">
          <div style={{ width: 480 }}>
            <RichText blocks={NOTES} />
          </div>
        </GalleryRow>
        <GalleryRow label="介绍正文">
          <div style={{ width: 480 }}>
            <RichText blocks={DESCRIPTION} />
          </div>
        </GalleryRow>
        <GalleryRow label="夹带 HTML 的介绍正文，表格横向滚动">
          <div style={{ width: 360 }}>
            <RichText blocks={PAGE} />
          </div>
        </GalleryRow>
        <RemoteImageProvider resolve={slowNoImages}>
          <GalleryRow label="过了一阵才取不到的配图">
            <div style={{ width: 480 }}>
              <RichText blocks={SLOW} imageScope="body" />
            </div>
          </GalleryRow>
        </RemoteImageProvider>
      </ExternalLinkProvider>
    </RemoteImageProvider>
  ),
};
