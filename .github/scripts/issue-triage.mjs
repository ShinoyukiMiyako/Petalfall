// 由 .github/workflows/issue-triage.yml 与 issue-triage-reply.yml 加载。工作流只从默认分支取这个文件。

import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { hasWriteAccess } from './pr-intake.mjs';
import { syncLabels } from './pr-labels.mjs';

export const TRIAGE_COMMAND = '/triage';

export const TRIAGE_LABEL = {
  triaged: '已预诊',
  needsInfo: '待补充信息',
  duplicate: '疑似重复',
};

// 仓库里的标签照这张表建：接口给 issue 加一个不存在的标签时会当场建一个没有颜色和说明的。
export const TRIAGE_LABEL_DEFINITIONS = [
  { name: TRIAGE_LABEL.triaged, color: '0e8a16', description: 'Claude 已经做过预诊' },
  { name: TRIAGE_LABEL.needsInfo, color: 'fbca04', description: '预诊认为还缺排查要用的信息' },
  { name: TRIAGE_LABEL.duplicate, color: 'cfd3d7', description: '预诊认为与已有的 issue 重复' },
];

// 自动预诊花的是维护者自己的 Claude 额度，而 issue 谁都能开。从这个 issue 的创建时间往前数 24 小时，
// 外人新开的 issue 已经有这么多个时，后面的不再自动预诊，维护者仍可以逐个发 /triage。
// 数的是开出来的 issue，不是预诊成功的：还在跑的、中途失败的都占名额，同时涌进来的一批也互相看得见。
export const DAILY_LIMIT = 20;
// 同一个人的上限，免得一个账号占满当天的名额。
export const AUTHOR_DAILY_LIMIT = 3;
const DAY_MS = 24 * 60 * 60 * 1000;
const MAINTAINER_ASSOCIATIONS = new Set(['OWNER', 'MEMBER', 'COLLABORATOR']);

// 预诊交回的结构化结果，工作流经 --json-schema 交给 Claude。预诊作业里的 Claude 没有任何能写的工具：
// 评论与标签都由另一份工作流照这份结果发出，标签只按这里的布尔值和编号来加。
export const TRIAGE_SCHEMA = {
  type: 'object',
  properties: {
    needs_info: { type: 'boolean' },
    duplicate_of: { type: 'array', items: { type: 'integer', minimum: 1 }, maxItems: 3 },
    comment: { type: 'string' },
  },
  required: ['needs_info', 'duplicate_of', 'comment'],
  additionalProperties: false,
};

// 这个 issue 之前 24 小时里外人开的 issue。
async function earlierOutsideIssues(github, repository, issue) {
  const since = new Date(Date.parse(issue.created_at) - DAY_MS).toISOString();
  // since 按更新时间筛，早先开的 issue 最近有动静也会进来，再按创建时间滤一遍。接口把 PR 也当 issue 给。
  const issues = await github.paginate(github.rest.issues.listForRepo, {
    ...repository,
    state: 'all',
    since,
    per_page: 100,
  });
  return issues.filter(
    (other) =>
      other.pull_request === undefined &&
      other.number < issue.number &&
      Date.parse(other.created_at) >= Date.parse(since) &&
      other.user?.type !== 'Bot' &&
      !MAINTAINER_ASSOCIATIONS.has(other.author_association),
  );
}

// 两种触发：没有写权限的人新开 issue 时自动预诊；有写权限的人在 issue 下评论 /triage 时再预诊一次。
export async function runTriageGate({ github, context, core }) {
  const repository = context.repo;
  const { issue } = context.payload;
  core.setOutput('proceed', 'false');

  if (issue.pull_request !== undefined) {
    return { state: 'ignored' };
  }

  if (context.eventName === 'issue_comment') {
    const { comment } = context.payload;
    if (comment.body.trim() !== TRIAGE_COMMAND) {
      return { state: 'ignored' };
    }
    // 没有写权限的人发这条指令不回应：回一句，就等于谁都能让机器人在 issue 下发评论。
    if (!(await hasWriteAccess(github, repository, comment.user.login))) {
      core.info(`${TRIAGE_COMMAND} 的发出者没有写权限，不回应`);
      return { state: 'ignored' };
    }
    if (issue.state !== 'open') {
      const reason = '这个 issue 已经关闭，不再预诊。';
      await github.rest.issues.createComment({ ...repository, issue_number: issue.number, body: reason });
      core.info(`issue #${issue.number} 不预诊：${reason}`);
      return { state: 'refused', reason };
    }
  } else if (context.eventName === 'issues' && context.payload.action === 'opened') {
    // 维护者自己开的 issue（路线图、待办这类）不是来求助的，不自动预诊；要预诊时发指令。
    if (issue.user.type === 'Bot' || (await hasWriteAccess(github, repository, issue.user.login))) {
      return { state: 'ignored' };
    }
    const earlier = await earlierOutsideIssues(github, repository, issue);
    const total = earlier.length;
    const byAuthor = earlier.filter((other) => other.user?.login === issue.user.login).length;
    if (total >= DAILY_LIMIT || byAuthor >= AUTHOR_DAILY_LIMIT) {
      core.warning(
        `issue #${issue.number} 不自动预诊：此前 24 小时外人已新开 ${total} 个 issue（上限 ${DAILY_LIMIT}），` +
          `其中同一作者 ${byAuthor} 个（上限 ${AUTHOR_DAILY_LIMIT}）`,
      );
      return { state: 'limited', total, byAuthor };
    }
  } else {
    return { state: 'ignored' };
  }

  core.setOutput('proceed', 'true');
  core.setOutput('number', String(issue.number));
  core.setOutput('schema', JSON.stringify(TRIAGE_SCHEMA));
  return { state: 'proceed', number: issue.number };
}

// 评论的标题与说明由这里加，不出自模型。说明放在正文前面：正文里即使有没闭合的代码块，也吞不掉它。
export const TRIAGE_HEADING = '## 预诊';
export const TRIAGE_NOTICE =
  '> 以下是 Claude 根据 issue 的内容、附带的诊断包和仓库代码自动给出的初步分析，可能有误，以维护者的回复为准。';
// 预诊规范要求正文不超过 3000 字。超出这个数的不发：多半是把日志整段抄了进来。
export const COMMENT_LIMIT = 8000;

// 评论里可以点开的地址只有本仓库与官网。
const OFFICIAL_SITE = 'petalfall.org';
const ZERO_WIDTH_SPACE = '\u200b';

// 正文出自模型，模型读的是谁都能写的 issue。发出之前，把能打扰到别人、能冒充别人、能把读者引到别处的写法都拆掉，
// 做法是在关键字符旁边垫一个零宽空格，文字照样读得到，只是不再生效：
// @某人不再通知到人；HTML 标签与注释按字面显示；图片退成普通文字；别的仓库的 issue 引用不再在对方那里留下记录；
// 本仓库与官网之外的地址点不开。
// 不去分辨哪一段是代码：看起来像代码的写法与 GitHub 实际当成代码的并不总是一致（行中间的围栏、转义的反引号、
// HTML 块里的围栏），分辨错一处就漏出一处。零宽空格在代码块里同样不显示，日志摘录读起来不受影响。
export function sanitizeComment(markdown, repository) {
  const own = `github.com/${repository.owner}/${repository.repo}`.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const ours = new RegExp(`^(?:${own}|${OFFICIAL_SITE.replace('.', '\\.')})(?:[/?#]|$)`, 'i');
  // rest 是 :// 之后直到空白为止的文字，GitHub 实际当成链接的那一段可能比它短（停在右括号、尖括号或句末标点上）。
  // 所以只放行怎么截都还落在本仓库或官网里的写法：开头就是它，后面没有以 .. 开头的路径段。
  // %2e 是点的另一种写法，浏览器还把反斜杠当成斜杠，都算。
  const stays = (rest) => ours.test(rest) && !/[/\\](?:\.|%2e){2}/i.test(rest);
  const mine = `${repository.owner}/${repository.repo}`.toLowerCase();
  return (
    markdown
      // 字符实体先拆：&#64; 这类写法渲染时会还原成 @、#，不拆的话下面几条都能被它绕过去。
      .replace(/&(?=#?[A-Za-z0-9]+;)/g, `&${ZERO_WIDTH_SPACE}`)
      .replace(/@(?=[A-Za-z0-9])/g, `@${ZERO_WIDTH_SPACE}`)
      .replace(/<(?=[A-Za-z/!?])/g, `<${ZERO_WIDTH_SPACE}`)
      .replace(/!(?=\[)/g, `!${ZERO_WIDTH_SPACE}`)
      .replace(/([A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+)(?=#\d)/g, `$1${ZERO_WIDTH_SPACE}`)
      // [文字](目标)：目标不是本仓库或官网的完整地址就拆掉。/别人/仓库、../.. 这类相对地址在 GitHub 上会落到别的仓库里。
      .replace(/\]\((?=\s*(\S*))/g, (match, target) => {
        const url = /^https?:\/\/(.*)$/is.exec(target);
        return url !== null && stays(url[1]) ? match : `]${ZERO_WIDTH_SPACE}(`;
      })
      // [文字][名字] 的目标写在别处的「[名字]: 目标」里，同样可以是相对地址，一律拆掉。
      .replace(/\]:/g, `]${ZERO_WIDTH_SPACE}:`)
      // 别的仓库的 issue、PR 与讨论的地址：GitHub 按「所有者/仓库/issues/编号」这段路径认引用，协议名与域名拆开了照样认，
      // 所以垫在编号前面。本仓库的不动。
      .replace(/([A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+)(\/(?:issues|pull|discussions)\/)(?=\d)/gi, (match, name, kind) =>
        name.toLowerCase() === mine ? match : `${name}${kind}${ZERO_WIDTH_SPACE}`,
      )
      // 垫在点的前面：垫在后面的话零宽空格落进主机名，浏览器解析时会把它丢掉，链接照样点得开。
      // 不看前面是什么字符：_www. 这样紧跟在下划线后面的，GitHub 照样当成链接。
      .replace(/www(?=\.[A-Za-z0-9])/gi, (match) => `${match}${ZERO_WIDTH_SPACE}`)
      // 垫在冒号前面。GitHub 从冒号往回数字母认协议名，垫在协议名的头一个字母后面时，前面再多写一个字母
      // （xhttps://）反而会让垫开之后的 https:// 成为链接；垫在主机名前面也不行，浏览器解析主机名时会把零宽空格丢掉。
      .replace(/([A-Za-z0-9+.-]*)(:\/\/)(?=(\S*))/g, (match, scheme, slashes, rest) =>
        /^https?$/i.test(scheme) && stays(rest) ? match : `${scheme}${ZERO_WIDTH_SPACE}${slashes}`,
      )
      // 不写协议、以 // 开头的地址同样会跳到别的主机。
      .replace(/(?<![:/])\/\/(?=[A-Za-z0-9])/g, `/${ZERO_WIDTH_SPACE}/`)
  );
}

// 评论由另一份工作流发出：读过 issue 的那次运行手里没有能写的令牌，Claude 应用的令牌只交给一次不读 issue 的运行。
export const REPLY_WORKFLOW = 'issue-triage-reply.yml';
// 评论正文写进运行机临时目录下的这个文件，发评论的那一步把它原样交给 gh。
export const REPLY_FILE = 'triage-reply.md';
// Claude 的 GitHub 应用发评论时的身份。用户名不能带方括号，这个名字伪造不了。
const REPLIER = 'claude[bot]';

function parseTriageResult(output, number) {
  if (output === '') {
    throw new Error('预诊没有交回结果，评论没有发出；原因见预诊作业的日志');
  }
  const result = JSON.parse(output);
  const duplicates = result.duplicate_of;
  if (
    typeof result.needs_info !== 'boolean' ||
    !Array.isArray(duplicates) ||
    duplicates.length > 3 ||
    !duplicates.every((other) => Number.isInteger(other) && other > 0 && other !== number) ||
    typeof result.comment !== 'string' ||
    result.comment.trim() === '' ||
    result.comment.length > COMMENT_LIMIT
  ) {
    throw new Error(`预诊交回的结果不合约定：${output.slice(0, 500)}`);
  }
  return result;
}

// 预诊工作流的最后一步：结果合约定才交出去，不合约定时这次预诊的运行自己报错。
export async function dispatchTriageReply({ github, context, core, number, output }) {
  parseTriageResult(output, number);
  await github.rest.actions.createWorkflowDispatch({
    ...context.repo,
    workflow_id: REPLY_WORKFLOW,
    ref: context.payload.repository.default_branch,
    inputs: { number: String(number), result: output },
  });
  core.info(`issue #${number} 的预诊结果已交给 ${REPLY_WORKFLOW}`);
}

// 发评论的工作流有写权限的人也能手动启动，输入不一定出自预诊：编号与结果在这里重新核对，正文在这里处理。
export async function prepareTriageReply({ github, context, core, number, output, directory }) {
  if (!/^[1-9]\d{0,9}$/.test(number)) {
    throw new Error(`issue 编号不合约定：${number.slice(0, 50)}`);
  }
  const issueNumber = Number(number);
  const result = parseTriageResult(output, issueNumber);
  const repository = context.repo;

  // 记下此刻最后一条评论的编号：发完之后凭它认出这次新发的那一条。
  const comments = await github.paginate(github.rest.issues.listComments, {
    ...repository,
    issue_number: issueNumber,
    per_page: 100,
  });
  const after = comments.reduce((latest, comment) => Math.max(latest, comment.id), 0);

  const body = [TRIAGE_HEADING, TRIAGE_NOTICE, sanitizeComment(result.comment.trim(), repository)].join('\n\n');
  await writeFile(join(directory, REPLY_FILE), body);

  core.setOutput('number', String(issueNumber));
  core.setOutput('after', String(after));
  return { number: issueNumber, after, body };
}

// 评论发出之后才动标签：没发出去时 issue 上不该留下「已预诊」。
export async function applyTriageLabels({ github, context, core, number, output, after }) {
  const result = parseTriageResult(output, number);
  const repository = context.repo;

  const comments = await github.paginate(github.rest.issues.listComments, {
    ...repository,
    issue_number: number,
    per_page: 100,
  });
  const posted = comments.some(
    (comment) => comment.id > after && comment.user?.login === REPLIER && comment.body.startsWith(TRIAGE_HEADING),
  );
  if (!posted) {
    throw new Error('预诊的评论没有以 Claude 的身份发出，标签没有更新；原因见发评论那一步的日志');
  }

  const want = new Set([TRIAGE_LABEL.triaged]);
  if (result.needs_info) {
    want.add(TRIAGE_LABEL.needsInfo);
  }
  if (result.duplicate_of.length > 0) {
    want.add(TRIAGE_LABEL.duplicate);
  }
  const labels = await github.paginate(github.rest.issues.listLabelsOnIssue, {
    ...repository,
    issue_number: number,
    per_page: 100,
  });
  const current = new Set(labels.map((label) => label.name));
  await syncLabels(github, repository, number, current, want, new Set(Object.values(TRIAGE_LABEL)));
  core.info(`issue #${number}：${[...want].join('、')}`);
  return { labels: [...want] };
}
