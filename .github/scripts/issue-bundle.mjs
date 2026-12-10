// 由 .github/workflows/issue-triage.yml 在预诊之前执行：把 Claude 要读的材料备进工作区的 triage 目录。
// 三样：这个 issue 里作者与维护者写的内容、仓库里其他 issue 的标题列表、issue 附带的诊断包里的文本。
// 诊断包是 issue 的作者传的，内容不可信。所以只认落樱导出的那几种条目名，写出去的文件名由这里重新拼；
// 解压在内存里做，每个条目都有大小上限，不调用外部的解压程序。

import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { inflateRawSync } from 'node:zlib';

// 只认 GitHub 自己的附件地址。issue 里别的链接一律不取。
// 文件名必须在 .zip 处结束：bundle.zip.txt、bundle.zipx 不能被截成一个 issue 里并不存在的地址。句末紧跟的句号不算文件名。
const ATTACHMENT_URL =
  /https:\/\/github\.com\/user-attachments\/files\/\d+\/[A-Za-z0-9._%-]+\.zip(?![A-Za-z0-9_%-]|\.[A-Za-z0-9])/g;

// GitHub 的附件上限是 25 MB。
export const MAX_ARCHIVE_BYTES = 30 * 1024 * 1024;
// 落樱导出时每份日志至多取 4 MiB，另加一行省略说明。
export const MAX_ENTRY_BYTES = 5 * 1024 * 1024;
// 诊断包的布局里至多十几个文件。
export const MAX_ENTRIES = 24;

// 诊断包的条目名，见 docs/architecture.md「诊断包与分享前脱敏」。
const ENTRY_NAME =
  /^(?:summary\.txt|manifest\.json|launcher\/logs\/[0-9]+\.log|instance\/session-logs\/[A-Za-z0-9._-]+|instance\/last-crash\.json|instance\/crash-files\/[A-Za-z0-9._-]+|instance\/settings\.json|instance\/mods\.txt)$/;

const END_OF_CENTRAL_DIRECTORY = 0x06054b50;
const CENTRAL_DIRECTORY_ENTRY = 0x02014b50;
const LOCAL_FILE_HEADER = 0x04034b50;

const MAINTAINER_ASSOCIATIONS = new Set(['OWNER', 'MEMBER', 'COLLABORATOR']);

// 预诊只看 issue 作者本人和维护者写的东西。评论谁都能发：留着别人的，任何人都能往另一个人的预诊里塞文字，
// 或者传一个压缩包顶掉作者的诊断包。评论只留预诊用得着的几项。
export function trustedIssue(issue) {
  const author = issue.author?.login;
  const comments = issue.comments
    .filter(
      (comment) =>
        (author !== undefined && comment.author?.login === author) ||
        MAINTAINER_ASSOCIATIONS.has(comment.authorAssociation),
    )
    .map((comment) => ({
      author: comment.author?.login,
      association: comment.authorAssociation,
      createdAt: comment.createdAt,
      body: comment.body,
    }));
  return { ...issue, comments };
}

// 仓库里其他 issue 的列表，一行一个：编号、状态、标签、标题，查重复用。
// 不带正文：别的 issue 的正文谁都能写，带进来就等于让它的作者往每一次预诊里塞文字。
// 写成一行一个而不是一整段 JSON：读文件与搜索的工具都按行工作，一行几十 KB 的文件读不全也搜不出内容。
export function issueIndex(issues, current) {
  return issues
    .filter((issue) => issue.number !== current)
    .map((issue) => {
      const state = issue.state === 'CLOSED' ? `已关闭（${issue.stateReason}）` : '打开';
      const labels = issue.labels.map((label) => label.name).join('、');
      return `#${issue.number}\t${state}\t${labels}\t${issue.title.replace(/\s+/g, ' ')}`;
    })
    .join('\n');
}

// 这个 issue 里最后出现的那个 zip 附件：正文在前，评论按时间在后，后传的是作者补的新包。
export function bundleUrl(issue) {
  const text = [issue.body, ...issue.comments.map((comment) => comment.body)].join('\n');
  const urls = text.match(ATTACHMENT_URL);
  return urls === null ? null : urls[urls.length - 1];
}

// 读中央目录。压缩包读不懂时抛出带原因的错误。
function centralDirectory(archive) {
  // 记录末尾可以带至多 65535 字节的注释，从后往前找签名。
  const lowest = Math.max(0, archive.length - 22 - 0xffff);
  let end = -1;
  for (let offset = archive.length - 22; offset >= lowest; offset -= 1) {
    if (archive.readUInt32LE(offset) === END_OF_CENTRAL_DIRECTORY) {
      end = offset;
      break;
    }
  }
  if (end === -1) {
    throw new Error('不是 zip 文件');
  }
  const count = archive.readUInt16LE(end + 10);
  const size = archive.readUInt32LE(end + 12);
  const start = archive.readUInt32LE(end + 16);
  if (count === 0xffff || size === 0xffffffff || start === 0xffffffff) {
    throw new Error('是 zip64 格式');
  }
  if (start + size > end) {
    throw new Error('中央目录的位置不对');
  }

  const entries = [];
  let offset = start;
  for (let index = 0; index < count; index += 1) {
    if (offset + 46 > end || archive.readUInt32LE(offset) !== CENTRAL_DIRECTORY_ENTRY) {
      throw new Error('中央目录不完整');
    }
    const nameLength = archive.readUInt16LE(offset + 28);
    const next = offset + 46 + nameLength + archive.readUInt16LE(offset + 30) + archive.readUInt16LE(offset + 32);
    if (next > end) {
      throw new Error('中央目录不完整');
    }
    entries.push({
      name: archive.toString('utf8', offset + 46, offset + 46 + nameLength),
      encrypted: (archive.readUInt16LE(offset + 8) & 1) === 1,
      method: archive.readUInt16LE(offset + 10),
      compressedSize: archive.readUInt32LE(offset + 20),
      localHeader: archive.readUInt32LE(offset + 42),
    });
    offset = next;
  }
  return entries;
}

// 取一个条目的内容。取不了（加密、压缩方式不认、位置不对、解开后超过上限）时返回 null。
function entryData(archive, entry) {
  if (entry.encrypted || (entry.method !== 0 && entry.method !== 8)) {
    return null;
  }
  const header = entry.localHeader;
  if (header + 30 > archive.length || archive.readUInt32LE(header) !== LOCAL_FILE_HEADER) {
    return null;
  }
  const start = header + 30 + archive.readUInt16LE(header + 26) + archive.readUInt16LE(header + 28);
  const end = start + entry.compressedSize;
  if (end > archive.length) {
    return null;
  }
  const raw = archive.subarray(start, end);
  if (entry.method === 0) {
    return raw.length > MAX_ENTRY_BYTES ? null : raw;
  }
  try {
    return inflateRawSync(raw, { maxOutputLength: MAX_ENTRY_BYTES });
  } catch (error) {
    // 解开后超过上限，或压缩数据本身是坏的：都是这个条目的问题，别的条目照常取。
    if (error.code === 'ERR_BUFFER_TOO_LARGE' || error.code?.startsWith('Z_')) {
      return null;
    }
    throw error;
  }
}

// 拆出诊断包里认得的文本。files 里的 name 是写进工作区的文件名：条目路径里的 / 换成 __，
// 这样包里即使有叫 CLAUDE.md 的条目，落到磁盘上也不是 Claude Code 会当成指令加载的文件名。
export function extractBundle(archive) {
  const files = [];
  // 试着取过的条目名。上限按试过的个数算，不按取成的个数算：中央目录可以有几万个条目都指向同一段
  // 解到上限才失败的数据，只数取成的就会一个个解下去。同名的条目只取第一个，后面的会覆盖同一个文件。
  const tried = new Set();
  let skipped = 0;
  for (const entry of centralDirectory(archive)) {
    let data = null;
    if (ENTRY_NAME.test(entry.name) && !tried.has(entry.name) && tried.size < MAX_ENTRIES) {
      tried.add(entry.name);
      data = entryData(archive, entry);
    }
    if (data === null) {
      skipped += 1;
    } else {
      files.push({ name: entry.name.replaceAll('/', '__'), data });
    }
  }
  return { files, skipped };
}

// 把结果写进 out：STATUS.txt 说明取没取到，取到的文件在 out/files 下。
// 附件已经被删、不是诊断包、读不懂，都是 issue 自身的状况，写进 STATUS.txt 由预诊如实转述；网络故障照常抛出。
export async function fetchBundle({ issue, out, fetchImpl = fetch }) {
  mkdirSync(out, { recursive: true });
  const status = (text) => {
    writeFileSync(join(out, 'STATUS.txt'), `${text}\n`);
    return text;
  };

  const url = bundleUrl(issue);
  if (url === null) {
    return status('issue 里没有附带诊断包。');
  }
  const response = await fetchImpl(url, { redirect: 'follow' });
  if (!response.ok) {
    return status(`issue 里附带了诊断包，但没有取到：HTTP ${response.status}。`);
  }
  const archive = Buffer.from(await response.arrayBuffer());
  if (archive.length > MAX_ARCHIVE_BYTES) {
    return status('issue 里附带的压缩包超过了大小上限，没有读取。');
  }

  let bundle;
  try {
    bundle = extractBundle(archive);
  } catch (error) {
    return status(`issue 里附带的压缩包读不了：${error.message}。`);
  }
  if (bundle.files.length === 0) {
    return status('issue 里附带的压缩包不是落樱导出的诊断包，没有读取。');
  }
  mkdirSync(join(out, 'files'), { recursive: true });
  for (const file of bundle.files) {
    writeFileSync(join(out, 'files', file.name), file.data);
  }
  const names = bundle.files.map((file) => file.name).join('、');
  const rest = bundle.skipped === 0 ? '' : `另有 ${bundle.skipped} 个条目没有取（不在诊断包的布局里、加密或超过大小上限）。`;
  return status(`已取出诊断包里的 ${bundle.files.length} 个文件，在 files 目录下：${names}。${rest}`);
}

// 备齐三样材料：out/issue.json、out/issues.txt、out/bundle。issuePath 与 issuesPath 是 gh 取回的原始 JSON。
export async function prepareMaterials({ issuePath, issuesPath, out, fetchImpl = fetch }) {
  const issue = trustedIssue(JSON.parse(readFileSync(issuePath, 'utf8')));
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, 'issue.json'), `${JSON.stringify(issue, null, 2)}\n`);
  writeFileSync(join(out, 'issues.txt'), `${issueIndex(JSON.parse(readFileSync(issuesPath, 'utf8')), issue.number)}\n`);
  return fetchBundle({ issue, out: join(out, 'bundle'), fetchImpl });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const [issuePath, issuesPath, out] = process.argv.slice(2);
  if (issuePath === undefined || issuesPath === undefined || out === undefined) {
    throw new Error('用法：node issue-bundle.mjs <issue.json> <issues.json> <输出目录>');
  }
  console.log(await prepareMaterials({ issuePath, issuesPath, out }));
}
