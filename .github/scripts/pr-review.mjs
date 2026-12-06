// 由 .github/workflows/pr-review.yml 加载。工作流只从默认分支取这个文件，PR 改不到运行中的版本。

import { STATUS_CONTEXT } from './cla-check.mjs';
import { hasWriteAccess } from './pr-intake.mjs';
import { FINDING_LABEL, LABEL, TYPE_LABEL, syncLabels } from './pr-labels.mjs';

export const REVIEW_COMMAND = '/review';

// 审查交回的结构化结果，工作流经 --json-schema 交给 Claude。标签只按这份结果里的枚举值和计数来加，
// 不给模型改标签的工具：PR 里的文字再怎么诱导，它也加不出这张表之外的标签。
export const REVIEW_SCHEMA = {
  type: 'object',
  properties: {
    type: { type: 'string', enum: Object.keys(TYPE_LABEL) },
    behavior_changes: { type: 'integer', minimum: 0 },
    implementation_issues: { type: 'integer', minimum: 0 },
  },
  required: ['type', 'behavior_changes', 'implementation_issues'],
  additionalProperties: false,
};

// 审查作业拿着 Claude 的密钥，放行前把该核对的都核对完：发指令的人有写权限、PR 开着、head 提交的 CLA 检查已通过。
export async function runReviewGate({ github, context, core }) {
  const repository = context.repo;
  const { issue, comment } = context.payload;
  core.setOutput('proceed', 'false');

  if (issue.pull_request === undefined || comment.body.trim() !== REVIEW_COMMAND) {
    return { state: 'ignored' };
  }
  // 没有写权限的人发这条指令不回应：回一句，就等于谁都能让机器人在 PR 下发评论。
  if (!(await hasWriteAccess(github, repository, comment.user.login))) {
    core.info(`${REVIEW_COMMAND} 的发出者没有写权限，不回应`);
    return { state: 'ignored' };
  }

  const number = issue.number;
  const refuse = async (reason) => {
    await github.rest.issues.createComment({ ...repository, issue_number: number, body: reason });
    core.info(`PR #${number} 不审查：${reason}`);
    return { state: 'refused', reason };
  };

  const { data: pr } = await github.rest.pulls.get({ ...repository, pull_number: number });
  if (pr.state !== 'open') {
    return refuse('这个 PR 已经关闭，不再审查。');
  }
  // 接口按时间从新到旧给，同一个 context 的第一条就是最新的结论。
  const { data: statuses } = await github.rest.repos.listCommitStatusesForRef({
    ...repository,
    ref: pr.head.sha,
    per_page: 100,
  });
  const cla = statuses.find((status) => status.context === STATUS_CONTEXT);
  if (cla?.state !== 'success') {
    return refuse(
      `head 提交 \`${pr.head.sha.slice(0, 8)}\` 上的 CLA 检查还没有通过，签署完成后再发 \`${REVIEW_COMMAND}\`。`,
    );
  }

  core.setOutput('proceed', 'true');
  core.setOutput('number', String(number));
  // 审查与行内评论都钉在这个提交上：之后再有推送，评的仍是发指令时的那一版。
  core.setOutput('head_sha', pr.head.sha);
  core.setOutput('schema', JSON.stringify(REVIEW_SCHEMA));
  return { state: 'proceed', number, headSha: pr.head.sha };
}

// Claude 的 GitHub 应用发评论时的身份。用户名不能带方括号，这个名字伪造不了。
const REVIEWER = 'claude[bot]';
// 审查规范要求汇总评论以这个标题开头，见 .github/pr-review-prompt.md。
export const SUMMARY_HEADING = '## 审查结论';

// 这次指令之后有没有发出汇总评论。结构化结果是模型必须交回的，它什么都没审成时照样会交一份全零的：
// 第一次真跑就是这样，读不到 PR 的 Claude 交回了「没有问题」，PR 被标成了「审查：未发现问题」。
async function summaryPosted(github, repository, number, since) {
  const comments = await github.paginate(github.rest.issues.listComments, {
    ...repository,
    issue_number: number,
    since,
    per_page: 100,
  });
  return comments.some(
    (comment) =>
      comment.user?.login === REVIEWER &&
      Date.parse(comment.created_at) >= Date.parse(since) &&
      comment.body.startsWith(SUMMARY_HEADING),
  );
}

export async function applyReviewOutcome({ github, context, core, number, output }) {
  if (output === '') {
    throw new Error('审查没有交回结构化结果，标签没有更新；审查评论发没发出，见审查作业的日志');
  }
  if (!(await summaryPosted(github, context.repo, number, context.payload.comment.created_at))) {
    throw new Error('审查没有发出汇总评论，交回的结果不可信，标签没有更新；原因见审查作业的日志');
  }
  const result = JSON.parse(output);
  if (
    // 按自有属性认：constructor 这类名字在原型上取得到值，不能当成表里有。
    !Object.hasOwn(TYPE_LABEL, result.type) ||
    !Number.isInteger(result.behavior_changes) ||
    !Number.isInteger(result.implementation_issues)
  ) {
    throw new Error(`审查交回的结果不合约定：${output}`);
  }

  const want = new Set([TYPE_LABEL[result.type], LABEL.reviewed]);
  if (result.behavior_changes > 0) {
    want.add(FINDING_LABEL.behavior);
  }
  if (result.implementation_issues > 0) {
    want.add(FINDING_LABEL.implementation);
  }
  if (result.behavior_changes === 0 && result.implementation_issues === 0) {
    want.add(FINDING_LABEL.clean);
  }

  const repository = context.repo;
  const labels = await github.paginate(github.rest.issues.listLabelsOnIssue, {
    ...repository,
    issue_number: number,
    per_page: 100,
  });
  const current = new Set(labels.map((label) => label.name));
  const managed = new Set([
    ...Object.values(TYPE_LABEL),
    ...Object.values(FINDING_LABEL),
    LABEL.awaitingReview,
    LABEL.reviewed,
  ]);
  await syncLabels(github, repository, number, current, want, managed);
  core.info(`PR #${number}：${[...want].join('、')}`);
  return { labels: [...want] };
}
