// 拼出测试版与正式版 GitHub Release 的正文。两个通道共用一份，免得安装、核对与 SmartScreen 的说法各改各的；
// 核对与 SmartScreen 两段与 SECURITY.md「安装包」一节一致，改的时候两边一起改。
// 正文以更新说明开头：启动器资讯的摘要取正文第一行。
// 用法：node release-body.mjs <beta|stable> <更新说明> <SHA256SUMS> <引导程序文件名> <NSIS 包文件名> <输出文件>
import { readFileSync, writeFileSync } from "node:fs";

const USAGE = "用法：release-body.mjs <beta|stable> <更新说明> <SHA256SUMS> <引导程序文件名> <NSIS 包文件名> <输出文件>";

// installed：哪些人不用下载、检查更新就能收到这一版。装着正式版的人默认收不到测试版。
const CHANNELS = {
  beta: { branch: "beta", installed: "已经安装测试版的" },
  stable: { branch: "main", installed: "已经安装落樱的" },
};

function requiredEnv(name) {
  const value = process.env[name];
  if (value === undefined || value === "") throw new Error(`缺环境变量 ${name}`);
  return value;
}

const args = process.argv.slice(2);
if (args.length !== 6 || args.includes("") || !Object.hasOwn(CHANNELS, args[0])) throw new Error(USAGE);
const [channel, notesPath, sumsPath, bootstrapName, installerName, outPath] = args;
const { branch, installed } = CHANNELS[channel];
const repo = `${requiredEnv("GITHUB_SERVER_URL")}/${requiredEnv("GITHUB_REPOSITORY")}`;
const commit = requiredEnv("GITHUB_SHA").slice(0, 8);
const run = `${repo}/actions/runs/${requiredEnv("GITHUB_RUN_ID")}`;

const body = `${readFileSync(notesPath, "utf8")}

---

### 安装

首次安装请下载 \`${bootstrapName}\`；它被安全软件拦下时，改用原生 NSIS 包 \`${installerName}\`。${installed}，在「设置 · 关于」里检查更新即可。支持 Windows 10 与 Windows 11。

### 核对安装包

两个安装包的 SHA-256（与附件 SHA256SUMS 相同）：

\`\`\`
${readFileSync(sumsPath, "utf8").trimEnd()}
\`\`\`

在 PowerShell 里算出安装包的值，与上面同名文件的那一行比对，大小写不论：

\`\`\`powershell
(Get-FileHash .\\${bootstrapName} -Algorithm SHA256).Hash
\`\`\`

对不上时请不要安装，按 [SECURITY.md](${repo}/blob/${branch}/SECURITY.md) 的「报告漏洞」报告。

### Windows 的安全提示

安装包没有代码签名（Authenticode），Windows SmartScreen 可能提示「Windows 已保护你的电脑」。请先确认文件来自本页或官网 <https://petalfall.org>，再点「更多信息」，然后点「仍要运行」。

---

${branch} 分支 ${commit} 的构建，构建记录见 ${run}，提交与工具链版本见附件 build-info.json。
`;
writeFileSync(outPath, body, "utf8");
