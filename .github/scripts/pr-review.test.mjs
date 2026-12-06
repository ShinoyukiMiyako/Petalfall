import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { describe, it } from 'node:test';

import { STATUS_CONTEXT } from './cla-check.mjs';
import { FINDING_LABEL, LABEL, LABEL_DEFINITIONS, SCOPE_LABEL, TYPE_LABEL } from './pr-labels.mjs';
import { REVIEW_COMMAND, REVIEW_SCHEMA, SUMMARY_HEADING, applyReviewOutcome, runReviewGate } from './pr-review.mjs';

const OWNER = 'ShinoyukiMiyako';
const REPO = 'Petalfall';
const NUMBER = 13;
const HEAD_SHA = 'c'.repeat(40);
// 维护者发 /review 的时刻；审查的汇总评论在它之后。
const TRIGGERED_AT = '2026-12-06T11:09:54Z';
const REVIEWED_AT = '2026-12-06T11:14:30Z';

// 记下每一次写调用；读调用按传进来的仓库状态作答。
function createGitHub({ permissions = {}, prState = 'open', statuses = [], labels = [], comments = [] } = {}) {
  const writes = [];
  // 调用名记在 call 上：摘标签的参数里本身就有 name。
  const record = (name) => async (params) => {
    writes.push({ call: name, ...params });
    return { data: {} };
  };
  const listLabelsOnIssue = async () => ({ data: labels.map((name) => ({ name })) });
  const github = {
    rest: {
      repos: {
        getCollaboratorPermissionLevel: async ({ username }) => ({
          data: { permission: permissions[username] ?? 'read' },
        }),
        listCommitStatusesForRef: async ({ ref }) => {
          assert.equal(ref, HEAD_SHA);
          return { data: statuses };
        },
      },
      pulls: {
        get: async ({ pull_number }) => {
          assert.equal(pull_number, NUMBER);
          return { data: { number: NUMBER, state: prState, head: { sha: HEAD_SHA } } };
        },
      },
      issues: {
        listLabelsOnIssue,
        listComments: async ({ issue_number, since }) => {
          assert.equal(issue_number, NUMBER);
          assert.equal(since, TRIGGERED_AT);
          return { data: comments };
        },
        createComment: record('createComment'),
        addLabels: record('addLabels'),
        removeLabel: record('removeLabel'),
      },
    },
    paginate: async (method, params) => (await method(params)).data,
  };
  return { github, writes };
}

function createCore() {
  const outputs = {};
  return { outputs, info: () => {}, setOutput: (key, value) => (outputs[key] = value) };
}

function commentEvent({ body = REVIEW_COMMAND, login = OWNER, onPull = true } = {}) {
  return {
    repo: { owner: OWNER, repo: REPO },
    payload: {
      issue: { number: NUMBER, ...(onPull ? { pull_request: {} } : {}) },
      comment: { body, user: { login } },
    },
  };
}

const status = (state, context = STATUS_CONTEXT) => ({ context, state });
const MAINTAINER = { [OWNER]: 'admin' };

describe('审查指令的放行', () => {
  it('维护者在开着、CLA 已通过的 PR 下发 /review：放行，并交出编号、head 提交与结果格式', async () => {
    const { github, writes } = createGitHub({ permissions: MAINTAINER, statuses: [status('success')] });
    const core = createCore();
    const result = await runReviewGate({ github, context: commentEvent(), core });

    assert.deepEqual(result, { state: 'proceed', number: NUMBER, headSha: HEAD_SHA });
    assert.deepEqual(core.outputs, {
      proceed: 'true',
      number: String(NUMBER),
      head_sha: HEAD_SHA,
      schema: JSON.stringify(REVIEW_SCHEMA),
    });
    assert.deepEqual(writes, []);
  });

  it('有写权限的协作者同样放行，前后的空白不影响', async () => {
    const { github } = createGitHub({ permissions: { bob: 'write' }, statuses: [status('success')] });
    const core = createCore();
    await runReviewGate({ github, context: commentEvent({ login: 'bob', body: '  /review\n' }), core });
    assert.equal(core.outputs.proceed, 'true');
  });

  for (const body of ['/review please', '/reviewer', '请 /review', 'LGTM']) {
    it(`正文是「${body}」：不算指令，不回应`, async () => {
      const { github, writes } = createGitHub({ permissions: MAINTAINER, statuses: [status('success')] });
      const core = createCore();
      const result = await runReviewGate({ github, context: commentEvent({ body }), core });
      assert.deepEqual(result, { state: 'ignored' });
      assert.deepEqual(core.outputs, { proceed: 'false' });
      assert.deepEqual(writes, []);
    });
  }

  it('评论在 issue 上而不是 PR 上：不回应', async () => {
    const { github, writes } = createGitHub({ permissions: MAINTAINER, statuses: [status('success')] });
    const core = createCore();
    const result = await runReviewGate({ github, context: commentEvent({ onPull: false }), core });
    assert.deepEqual(result, { state: 'ignored' });
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, []);
  });

  for (const permission of ['read', 'none']) {
    it(`发指令的人权限是 ${permission}：不放行，也不发任何评论`, async () => {
      const { github, writes } = createGitHub({ permissions: { mallory: permission }, statuses: [status('success')] });
      const core = createCore();
      const result = await runReviewGate({ github, context: commentEvent({ login: 'mallory' }), core });
      assert.deepEqual(result, { state: 'ignored' });
      assert.deepEqual(core.outputs, { proceed: 'false' });
      assert.deepEqual(writes, []);
    });
  }

  it('PR 已关闭：回一句不再审查，不放行', async () => {
    const { github, writes } = createGitHub({ permissions: MAINTAINER, prState: 'closed', statuses: [status('success')] });
    const core = createCore();
    const result = await runReviewGate({ github, context: commentEvent(), core });
    assert.equal(result.state, 'refused');
    assert.deepEqual(core.outputs, { proceed: 'false' });
    assert.deepEqual(writes, [
      { call: 'createComment', owner: OWNER, repo: REPO, issue_number: NUMBER, body: '这个 PR 已经关闭，不再审查。' },
    ]);
  });

  const notSigned = [
    ['head 提交上没有 cla 状态', [status('success', 'ci')]],
    ['最新一条 cla 状态是 failure，更早的一条是 success', [status('failure'), status('success')]],
    ['cla 状态是 error', [status('error')]],
  ];
  for (const [title, statuses] of notSigned) {
    it(`${title}：回一句等签署完成，不放行`, async () => {
      const { github, writes } = createGitHub({ permissions: MAINTAINER, statuses });
      const core = createCore();
      const result = await runReviewGate({ github, context: commentEvent(), core });
      assert.equal(result.state, 'refused');
      assert.deepEqual(core.outputs, { proceed: 'false' });
      assert.equal(writes.length, 1);
      assert.equal(writes[0].call, 'createComment');
      assert.equal(
        writes[0].body,
        `head 提交 \`${HEAD_SHA.slice(0, 8)}\` 上的 CLA 检查还没有通过，签署完成后再发 \`/review\`。`,
      );
    });
  }

  it('最新一条 cla 状态是 success，更早的一条是 failure：放行', async () => {
    const { github } = createGitHub({ permissions: MAINTAINER, statuses: [status('success'), status('failure')] });
    const core = createCore();
    await runReviewGate({ github, context: commentEvent(), core });
    assert.equal(core.outputs.proceed, 'true');
  });
});

describe('按审查结果加标签', () => {
  const context = { repo: { owner: OWNER, repo: REPO }, payload: { comment: { created_at: TRIGGERED_AT } } };
  const summary = (overrides = {}) => ({
    user: { login: 'claude[bot]' },
    created_at: REVIEWED_AT,
    body: `${SUMMARY_HEADING}\n\n这个 PR 给安装预览加了可选前置的勾选。`,
    ...overrides,
  });
  const apply = (github, output) =>
    applyReviewOutcome({ github, context, core: createCore(), number: NUMBER, output: JSON.stringify(output) });
  const added = (writes) => writes.filter((write) => write.call === 'addLabels').flatMap((write) => write.labels).sort();
  const removed = (writes) => writes.filter((write) => write.call === 'removeLabel').map((write) => write.name).sort();

  it('两类问题都有：加类型、两个审查标签与「已审查」，摘掉「待审查」', async () => {
    const { github, writes } = createGitHub({ comments: [summary()], labels: [LABEL.external, LABEL.awaitingReview, 'bug'] });
    await apply(github, { type: 'feat', behavior_changes: 3, implementation_issues: 5 });

    assert.deepEqual(
      added(writes),
      [TYPE_LABEL.feat, FINDING_LABEL.behavior, FINDING_LABEL.implementation, LABEL.reviewed].sort(),
    );
    assert.deepEqual(removed(writes), [LABEL.awaitingReview]);
  });

  it('只有实现方式上的问题：不加「改变现有行为」', async () => {
    const { github, writes } = createGitHub({ comments: [summary()], labels: [LABEL.awaitingReview] });
    await apply(github, { type: 'fix', behavior_changes: 0, implementation_issues: 1 });
    assert.deepEqual(added(writes), [TYPE_LABEL.fix, FINDING_LABEL.implementation, LABEL.reviewed].sort());
  });

  it('两个计数都是 0：加「未发现问题」', async () => {
    const { github, writes } = createGitHub({ comments: [summary()], labels: [LABEL.awaitingReview] });
    await apply(github, { type: 'docs', behavior_changes: 0, implementation_issues: 0 });
    assert.deepEqual(added(writes), [TYPE_LABEL.docs, FINDING_LABEL.clean, LABEL.reviewed].sort());
  });

  it('再审一次：上一次的类型与结论换成这一次的，维护者手动加的标签不动', async () => {
    const { github, writes } = createGitHub({
      comments: [summary()],
      labels: [LABEL.external, LABEL.reviewed, TYPE_LABEL.feat, FINDING_LABEL.behavior, FINDING_LABEL.implementation, 'bug'],
    });
    await apply(github, { type: 'refactor', behavior_changes: 0, implementation_issues: 0 });

    assert.deepEqual(added(writes), [TYPE_LABEL.refactor, FINDING_LABEL.clean].sort());
    assert.deepEqual(removed(writes), [TYPE_LABEL.feat, FINDING_LABEL.behavior, FINDING_LABEL.implementation].sort());
  });

  const noSummary = [
    ['一条评论都没发', []],
    ['只有别人发的同标题评论', [summary({ user: { login: 'mallory' } })]],
    ['只有上一次审查留下的汇总', [summary({ created_at: '2026-12-05T08:00:00Z' })]],
    ['Claude 发的评论不是汇总', [summary({ body: '我读不到这个 PR。' })]],
  ];
  for (const [title, comments] of noSummary) {
    it(`这次指令之后${title}：交回的结果不采信，报错，不动标签`, async () => {
      const { github, writes } = createGitHub({ comments, labels: [LABEL.awaitingReview] });
      await assert.rejects(
        apply(github, { type: 'chore', behavior_changes: 0, implementation_issues: 0 }),
        /审查没有发出汇总评论/,
      );
      assert.deepEqual(writes, []);
    });
  }

  it('没有交回结果：报错，不动标签', async () => {
    const { github, writes } = createGitHub({ labels: [LABEL.awaitingReview] });
    await assert.rejects(
      applyReviewOutcome({ github, context, core: createCore(), number: NUMBER, output: '' }),
      /审查没有交回结构化结果/,
    );
    assert.deepEqual(writes, []);
  });

  const malformed = [
    ['type 不在表里', { type: 'security', behavior_changes: 0, implementation_issues: 0 }],
    ['type 是对象原型上的名字', { type: 'constructor', behavior_changes: 0, implementation_issues: 0 }],
    ['计数是字符串', { type: 'feat', behavior_changes: '2', implementation_issues: 0 }],
    ['缺一个计数', { type: 'feat', behavior_changes: 1 }],
  ];
  for (const [title, output] of malformed) {
    it(`${title}：报错，不动标签`, async () => {
      const { github, writes } = createGitHub({ comments: [summary()], labels: [LABEL.awaitingReview] });
      await assert.rejects(apply(github, output), /审查交回的结果不合约定/);
      assert.deepEqual(writes, []);
    });
  }
});

describe('结果格式', () => {
  it('type 的取值就是类型标签表的键，多余的字段不收', () => {
    assert.deepEqual(REVIEW_SCHEMA.properties.type.enum, Object.keys(TYPE_LABEL));
    assert.deepEqual(REVIEW_SCHEMA.required, ['type', 'behavior_changes', 'implementation_issues']);
    assert.equal(REVIEW_SCHEMA.additionalProperties, false);
  });

  it('序列化后不含单引号：工作流把它放在单引号里交给命令行', () => {
    assert.equal(JSON.stringify(REVIEW_SCHEMA).includes("'"), false);
  });
});

describe('标签表', () => {
  it('流程里用到的每个标签都有定义，没有重名，颜色是六位十六进制', () => {
    const used = [LABEL, SCOPE_LABEL, TYPE_LABEL, FINDING_LABEL].flatMap((group) => Object.values(group));
    const defined = LABEL_DEFINITIONS.map((label) => label.name);
    assert.deepEqual([...defined].sort(), [...used].sort());
    assert.equal(new Set(defined).size, defined.length);
    for (const { color, description } of LABEL_DEFINITIONS) {
      assert.match(color, /^[0-9a-f]{6}$/);
      assert.notEqual(description, '');
    }
  });
});

describe('工作流', () => {
  const workflow = readFileSync(new URL('../workflows/pr-review.yml', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
  const job = (name) => {
    const start = workflow.indexOf(`\n  ${name}:\n`);
    assert.notEqual(start, -1, `没有作业 ${name}`);
    const next = workflow.slice(start + 1).search(/\n  [\w-]+:\n/);
    return next === -1 ? workflow.slice(start) : workflow.slice(start, start + 1 + next);
  };

  it('只由评论触发，默认不给任何权限', () => {
    assert.match(workflow, /^on:\n  issue_comment:\n    types: \[created\]\n\npermissions: \{\}$/m);
  });

  it('所有作业都跑在 GitHub 托管机上', () => {
    const runners = [...workflow.matchAll(/^\s*runs-on:\s*(.+)$/gm)].map((match) => match[1]);
    assert.deepEqual(runners, ['ubuntu-latest', 'ubuntu-latest', 'ubuntu-latest']);
  });

  it('用到的 Action 都钉在完整的提交哈希上', () => {
    const uses = [...workflow.matchAll(/^\s*(?:- )?uses:\s*(\S+)/gm)].map((match) => match[1]);
    assert.equal(uses.length, 7);
    for (const reference of uses) {
      assert.match(reference, /^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
    }
  });

  it('工作区根只检出默认分支，PR 的版本只进 pr-head，都不留凭据', () => {
    const checkouts = workflow.split(/uses: actions\/checkout@[0-9a-f]{40} # v[\d.]+\n/).slice(1);
    assert.equal(checkouts.length, 4);
    const inputs = checkouts.map((text) => text.match(/^ {8}with:\n((?: {10}.+\n)+)/)[1]);
    const atRoot = '          ref: ${{ github.event.repository.default_branch }}\n          persist-credentials: false\n';
    assert.deepEqual(inputs, [
      atRoot,
      atRoot,
      '          ref: ${{ needs.gate.outputs.head_sha }}\n          path: pr-head\n          persist-credentials: false\n',
      atRoot,
    ]);
  });

  it('没有别的途径把 PR 的代码取进工作区', () => {
    for (const forbidden of ['gh pr checkout', 'git fetch', 'git checkout', 'pull/', 'head.ref', 'head.repo']) {
      assert.equal(workflow.includes(forbidden), false, `出现了 ${forbidden}`);
    }
  });

  it('审查作业的令牌只读，只有它能换 Claude 应用的令牌', () => {
    assert.match(
      job('review'),
      /^ {4}permissions:\n {6}contents: read\n {6}pull-requests: read\n {6}id-token: write\n {4}env:$/m,
    );
    assert.equal(workflow.match(/id-token/g).length, 2);
    assert.equal(job('gate').includes('id-token'), false);
    assert.equal(job('label').includes('id-token'), false);
  });

  it('机密只出现在审查那一步', () => {
    const secrets = [...workflow.matchAll(/secrets\.(\w+)/g)].map((match) => match[1]);
    assert.deepEqual(secrets, ['ANTHROPIC_API_KEY', 'CLAUDE_CODE_OAUTH_TOKEN']);
    assert.equal(job('gate').includes('secrets.'), false);
    assert.equal(job('label').includes('secrets.'), false);
  });

  it('Claude 能用的工具是一张死清单，里面没有能执行文件或改 PR 的命令', () => {
    const review = job('review');
    assert.match(review, /^ {12}--permission-mode default$/m);
    const tools = review.match(/^ {12}--allowedTools "([^"]+)"$/m)[1].split(',');
    assert.deepEqual(tools, [
      'mcp__github_inline_comment__create_inline_comment',
      'Bash(gh pr view:*)',
      'Bash(gh pr diff:*)',
      'Bash(gh pr comment:*)',
      'Bash(gh issue view:*)',
    ]);
    assert.match(review, /^ {6}CLAUDE_CODE_SUBPROCESS_ENV_SCRUB: '1'$/m);
  });

  it('开着环境清理就先装好沙箱要用的工具：缺了它们 Claude 一条命令都跑不成', () => {
    const review = job('review');
    const install = review.indexOf('sudo apt-get install -y --no-install-recommends bubblewrap socat');
    const action = review.indexOf('uses: anthropics/claude-code-action@');
    assert.notEqual(install, -1);
    assert.notEqual(action, -1);
    assert.equal(install < action, true);
  });

  it('差异在审查之前写进工作区的 pr.diff，用的是作业自己的只读令牌，审查规范让 Claude 读这个文件', () => {
    const review = job('review');
    assert.match(
      review,
      /^ {8}env:\n {10}GH_TOKEN: \$\{\{ github\.token \}\}\n {10}PR_NUMBER: \$\{\{ needs\.gate\.outputs\.number \}\}\n {8}run: gh pr diff "\$PR_NUMBER" > pr\.diff$/m,
    );
    assert.equal(review.indexOf('> pr.diff') < review.indexOf('uses: anthropics/claude-code-action@'), true);
    const prompt = readFileSync(new URL('../pr-review-prompt.md', import.meta.url), 'utf8');
    assert.equal(prompt.includes('`pr.diff`'), true);
  });

  it('放行与加标签执行的都是默认分支上的脚本，加标签不与审查共用作业', () => {
    assert.match(job('gate'), /import\(`\$\{process\.env\.GITHUB_WORKSPACE\}\/\.github\/scripts\/pr-review\.mjs`\)/);
    assert.match(job('label'), /import\(`\$\{process\.env\.GITHUB_WORKSPACE\}\/\.github\/scripts\/pr-review\.mjs`\)/);
    assert.equal(job('review').includes('github-script'), false);
    assert.match(job('label'), /^ {4}needs: \[gate, review\]$/m);
    assert.match(job('review'), /^ {4}if: needs\.gate\.outputs\.proceed == 'true'$/m);
  });

  it('审查规范里写的指令、工具与分类和脚本一致', () => {
    const prompt = readFileSync(new URL('../pr-review-prompt.md', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
    assert.equal(prompt.includes('mcp__github_inline_comment__create_inline_comment'), true);
    for (const key of Object.keys(TYPE_LABEL)) {
      assert.equal(prompt.includes(`\`${key}\``), true, `审查规范没有说明 type 的取值 ${key}`);
    }
    for (const field of ['behavior_changes', 'implementation_issues']) {
      assert.equal(prompt.includes(`\`${field}\``), true);
    }
    // 加标签的作业按这个标题认汇总评论，规范里的模板要以它开头。
    assert.equal(prompt.includes(`\`\`\`markdown\n${SUMMARY_HEADING}\n`), true);
    assert.equal(prompt.includes('改变现有行为的问题'), true);
    assert.equal(prompt.includes('实现方式上的问题'), true);
  });
});
