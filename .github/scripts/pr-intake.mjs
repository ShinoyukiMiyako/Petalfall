// 由 .github/workflows/pr-intake.yml 加载。工作流只从默认分支取这个文件，PR 改不到运行中的版本。

import { FINDING_LABEL, LABEL, SCOPE_LABEL, syncLabels } from './pr-labels.mjs';

// 上限按 2026-12 的体量定：仓库约 2000 个文件，维护者自己的合并中位数是 13 个文件、约 300 行。
// 超过其一就算过大。改这两个数时 CONTRIBUTING.md「提交 PR 之前」要一起改。
export const MAX_FILES = 30;
export const MAX_LINES = 1500;
// 锁文件随依赖变动整段重写，不是人写的，不算进规模。
const UNCOUNTED_FILES = new Set(['Cargo.lock', 'app/pnpm-lock.yaml']);

export const COMMENT_MARKER = '<!-- pr-intake-bot -->';
// GITHUB_TOKEN 发评论时的身份。用户名不能带方括号，这个名字伪造不了。
const COMMENT_AUTHOR = 'github-actions[bot]';

export function measure(files) {
  const counted = files.filter((file) => !UNCOUNTED_FILES.has(file.filename));
  return {
    files: counted.length,
    lines: counted.reduce((sum, file) => sum + file.additions + file.deletions, 0),
  };
}

export function isTooLarge(size) {
  return size.files > MAX_FILES || size.lines > MAX_LINES;
}

const BACKEND_PREFIXES = ['crates/', 'app/src-tauri/', 'app/src-tauri-setup/', '.cargo/'];
const BACKEND_FILES = new Set(['Cargo.toml', 'Cargo.lock']);

export function scopeLabels(files) {
  const scopes = new Set();
  for (const { filename } of files) {
    if (filename.startsWith('.github/')) {
      scopes.add(SCOPE_LABEL.workflow);
    } else if (filename.endsWith('.md')) {
      scopes.add(SCOPE_LABEL.docs);
    } else if (BACKEND_FILES.has(filename) || BACKEND_PREFIXES.some((prefix) => filename.startsWith(prefix))) {
      scopes.add(SCOPE_LABEL.backend);
    } else if (filename.startsWith('app/')) {
      scopes.add(SCOPE_LABEL.frontend);
    }
  }
  return scopes;
}

// GitHub 认的关闭关键词，后面跟 #编号 或本仓库 issue 的完整地址。
const CLOSING_REFERENCE =
  /\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\b\s*:?\s+(?:#|https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/issues\/)(\d+)/gi;

// 正文里用关闭关键词引用的本仓库 issue 编号。模板里的 HTML 注释不算正文。
export function referencedIssues(body, fullName) {
  const text = (body ?? '').replace(/<!--[\s\S]*?-->/g, '');
  const numbers = new Set();
  for (const [, repo, number] of text.matchAll(CLOSING_REFERENCE)) {
    if (repo === undefined || repo.toLowerCase() === fullName.toLowerCase()) {
      numbers.add(Number(number));
    }
  }
  return numbers;
}

// 关联的 issue 取两处的并集：GitHub 自己算出的关联（含在侧栏手动关联的），和正文里的关闭关键词。
// 只查前者不够：作者刚改完正文时，GitHub 那份还没算出来，紧跟着的 edited 事件里查到的仍是空的。
async function linkedOpenIssues(github, repository, pr) {
  const fullName = `${repository.owner}/${repository.repo}`;
  const candidates = referencedIssues(pr.body, fullName);
  const data = await github.graphql(
    `query ($owner: String!, $repo: String!, $number: Int!) {
      repository(owner: $owner, name: $repo) {
        pullRequest(number: $number) {
          closingIssuesReferences(first: 20) {
            nodes { number repository { nameWithOwner } }
          }
        }
      }
    }`,
    { ...repository, number: pr.number },
  );
  for (const node of data.repository.pullRequest.closingIssuesReferences.nodes) {
    if (node.repository.nameWithOwner.toLowerCase() === fullName.toLowerCase()) {
      candidates.add(node.number);
    }
  }

  const open = [];
  for (const number of candidates) {
    let issue;
    try {
      ({ data: issue } = await github.rest.issues.get({ ...repository, issue_number: number }));
    } catch (error) {
      // 正文里写了一个不存在的编号：不算关联，别的错误照常冒泡。
      if (error.status === 404 || error.status === 410) {
        continue;
      }
      throw error;
    }
    // 这个接口对 PR 的编号也有返回，带 pull_request 字段的不是 issue。
    if (issue.pull_request === undefined && issue.state === 'open') {
      open.push(number);
    }
  }
  return open.sort((a, b) => a - b);
}

export async function hasWriteAccess(github, repository, login) {
  const { data } = await github.rest.repos.getCollaboratorPermissionLevel({ ...repository, username: login });
  return data.permission === 'admin' || data.permission === 'write';
}

// PR 的接口不给关闭者，issue 的接口给。
async function closedByThisCheck(github, repository, number) {
  const { data } = await github.rest.issues.get({ ...repository, issue_number: number });
  return data.closed_by?.login === COMMENT_AUTHOR;
}

function closedCommentBody({ missingIssue, tooLarge, size, contributingUrl }) {
  const sections = [COMMENT_MARKER, '**这个 PR 已被自动关闭**'];
  if (missingIssue) {
    sections.push(
      '它没有关联本仓库里打开着的 issue。请先开一个 issue 说明要解决的问题，再在 PR 说明里写上 `Closes #编号`。' +
        (tooLarge ? '' : '补上之后保存 PR 说明，这个 PR 会自动重新打开。'),
    );
  }
  if (tooLarge) {
    sections.push(
      `它的改动是 ${size.files} 个文件、${size.lines} 行（增删合计，不含锁文件），超过了 ${MAX_FILES} 个文件或 ${MAX_LINES} 行的上限。请在 issue 里商量怎么拆成几个小的 PR，再分别提交。`,
    );
  }
  sections.push(`规则见 [CONTRIBUTING.md](${contributingUrl})「提交 PR 之前」。`);
  return sections.join('\n\n');
}

function reopenedCommentBody(linked) {
  return [
    COMMENT_MARKER,
    '**这个 PR 已重新打开**',
    `已关联 ${linked.map((number) => `#${number}`).join('、')}。`,
  ].join('\n\n');
}

async function syncBotComment(github, repository, number, body) {
  const comments = await github.paginate(github.rest.issues.listComments, {
    ...repository,
    issue_number: number,
    per_page: 100,
  });
  const existing = comments.find(
    (comment) => comment.user?.login === COMMENT_AUTHOR && comment.body.startsWith(COMMENT_MARKER),
  );
  if (existing === undefined) {
    await github.rest.issues.createComment({ ...repository, issue_number: number, body });
  } else if (existing.body !== body) {
    await github.rest.issues.updateComment({ ...repository, comment_id: existing.id, body });
  }
}

export async function runIntake({ github, context, core }) {
  const repository = context.repo;
  const { action, changes, sender } = context.payload;
  const number = context.payload.pull_request.number;
  // 载荷是事件发生那一刻的，标签与状态以现在的为准：排队的运行可能晚于后一次事件才开始。
  const { data: pr } = await github.rest.pulls.get({ ...repository, pull_number: number });

  // 维护者与机器人的 PR 不走外部贡献的流程，晋级 PR 也在此列。
  if (pr.user.type === 'Bot' || (await hasWriteAccess(github, repository, pr.user.login))) {
    core.info(`PR #${number} 的开启者有写权限或是机器人，不检查`);
    return { state: 'exempt' };
  }
  if (pr.merged) {
    return { state: 'skipped' };
  }

  const files = await github.paginate(github.rest.pulls.listFiles, {
    ...repository,
    pull_number: number,
    per_page: 100,
  });
  const size = measure(files);
  const tooLarge = isTooLarge(size);
  const linked = await linkedOpenIssues(github, repository, pr);
  const missingIssue = linked.length === 0;
  const current = new Set(pr.labels.map((label) => label.name));
  const scopes = scopeLabels(files);
  const contributingUrl = `https://github.com/${repository.owner}/${repository.repo}/blob/${context.payload.repository.default_branch}/CONTRIBUTING.md`;

  if (pr.state === 'closed') {
    // 关了的 PR 只接一种情况：被本检查关掉，作者改了说明补上关联。维护者手动关掉的不能替他重新打开，
    // 而「缺少关联 Issue」的标签在打开着的 PR 上也会有，认不出是谁关的，所以按关闭者认。
    if (action !== 'edited' || missingIssue || tooLarge || !(await closedByThisCheck(github, repository, number))) {
      return { state: 'skipped' };
    }
    await github.rest.pulls.update({ ...repository, pull_number: number, state: 'open' });
    await syncBotComment(github, repository, number, reopenedCommentBody(linked));
  } else {
    // 只在打开、作者自己重开、作者自己改目标分支时把关。之后的推送只更新标签：PR 已经在讨论中，
    // 半路自动关掉比留一个标签更碍事。维护者重开或改目标分支就是放行，不再关回去。
    const gated = action === 'opened' || action === 'reopened' || (action === 'edited' && changes?.base !== undefined);
    const enforce = gated && (action === 'opened' || !(await hasWriteAccess(github, repository, sender.login)));
    if (enforce && (missingIssue || tooLarge)) {
      const want = new Set([LABEL.external, ...scopes]);
      if (missingIssue) {
        want.add(LABEL.missingIssue);
      }
      if (tooLarge) {
        want.add(LABEL.tooLarge);
      }
      const managed = new Set([...Object.values(LABEL), ...Object.values(SCOPE_LABEL)]);
      await syncLabels(github, repository, number, current, want, managed);
      await syncBotComment(
        github,
        repository,
        number,
        closedCommentBody({ missingIssue, tooLarge, size, contributingUrl }),
      );
      await github.rest.pulls.update({ ...repository, pull_number: number, state: 'closed' });
      core.info(`PR #${number} 已关闭：${missingIssue ? '没有关联 issue ' : ''}${tooLarge ? '改动过大' : ''}`);
      return { state: 'closed', missingIssue, tooLarge, size };
    }
  }

  const want = new Set([LABEL.external, ...scopes]);
  if (missingIssue) {
    want.add(LABEL.missingIssue);
  }
  if (tooLarge) {
    want.add(LABEL.tooLarge);
  }
  // 新的推送让上一次审查过期：改回待审查，并摘掉那次审查给的结论。类型标签留着，推送很少改变它。
  const stale = action === 'synchronize';
  want.add(current.has(LABEL.reviewed) && !stale ? LABEL.reviewed : LABEL.awaitingReview);
  const managed = new Set([
    ...Object.values(LABEL),
    ...Object.values(SCOPE_LABEL),
    ...(stale ? Object.values(FINDING_LABEL) : []),
  ]);
  await syncLabels(github, repository, number, current, want, managed);
  core.info(`PR #${number}：${size.files} 个文件、${size.lines} 行，关联 issue ${linked.length} 个`);
  return { state: 'open', missingIssue, tooLarge, size, linked };
}
