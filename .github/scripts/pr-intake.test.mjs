import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { describe, it } from 'node:test';

import {
  COMMENT_MARKER,
  MAX_FILES,
  MAX_LINES,
  isTooLarge,
  measure,
  referencedIssues,
  runIntake,
  scopeLabels,
} from './pr-intake.mjs';
import { FINDING_LABEL, LABEL, LABEL_DEFINITIONS, SCOPE_LABEL, TYPE_LABEL } from './pr-labels.mjs';

const OWNER = 'ShinoyukiMiyako';
const REPO = 'Petalfall';
const FULL_NAME = `${OWNER}/${REPO}`;
const NUMBER = 42;
const CONTRIBUTING_URL = `https://github.com/${OWNER}/${REPO}/blob/dev/CONTRIBUTING.md`;

const alice = { login: 'alice', type: 'User' };
const mallory = { login: 'mallory', type: 'User' };
const bob = { login: 'bob', type: 'User' };
const maintainer = { login: OWNER, type: 'User' };
const renovate = { login: 'renovate[bot]', type: 'Bot' };
const actionsBot = { login: 'github-actions[bot]', type: 'Bot' };

// 没列出的人查权限时测试直接失败，免得漏写的人被默认成某种权限。
const PERMISSIONS = { alice: 'read', mallory: 'read', bob: 'write', [OWNER]: 'admin' };

// 本仓库里的编号：12、15 是打开着的 issue，13 已关闭，14 其实是个 PR。没列出的编号接口回 404。
const ISSUES = {
  12: { number: 12, state: 'open' },
  13: { number: 13, state: 'closed' },
  14: { number: 14, state: 'open', pull_request: { url: `https://api.github.com/repos/${FULL_NAME}/pulls/14` } },
  15: { number: 15, state: 'open' },
};

const WRITE_METHODS = new Set([
  'issues.addLabels',
  'issues.removeLabel',
  'issues.createComment',
  'issues.updateComment',
  'pulls.update',
]);

let nextCommentId = 1000;

function file(filename, additions = 10, deletions = 0) {
  return { filename, additions, deletions };
}

function filesUnder(prefix, count, additions = 10) {
  return Array.from({ length: count }, (_, index) => file(`${prefix}f${index}.ts`, additions));
}

function httpError(status) {
  return Object.assign(new Error(`HTTP ${status}`), { status });
}

function commentBy(user, body) {
  nextCommentId += 1;
  return { id: nextCommentId, user, body };
}

function createGitHub({
  opener = alice,
  state = 'open',
  merged = false,
  body = 'Closes #12',
  labels = [],
  files = [file('app/src/App.tsx')],
  closing = [],
  closedBy = null,
  comments = [],
} = {}) {
  const pr = { number: NUMBER, state, merged, user: opener, body, labels: labels.map((name) => ({ name })) };
  const calls = [];
  const record = (method, params) => {
    assert.equal(params.owner, OWNER);
    assert.equal(params.repo, REPO);
    calls.push({ method, params });
  };
  const pageOf = (items, { page = 1, per_page: perPage = 30 }) => items.slice((page - 1) * perPage, page * perPage);

  return {
    pr,
    calls,
    comments,
    async paginate(method, params) {
      const items = [];
      for (let page = 1; ; page += 1) {
        const { data } = await method({ ...params, page });
        items.push(...data);
        if (data.length < params.per_page) {
          return items;
        }
      }
    },
    async graphql(query, variables) {
      record('graphql', variables);
      assert.match(query, /closingIssuesReferences/);
      assert.equal(variables.number, NUMBER);
      return { repository: { pullRequest: { closingIssuesReferences: { nodes: closing } } } };
    },
    rest: {
      pulls: {
        async get(params) {
          record('pulls.get', params);
          assert.equal(params.pull_number, NUMBER);
          return { data: structuredClone(pr) };
        },
        async listFiles(params) {
          record('pulls.listFiles', params);
          assert.equal(params.pull_number, NUMBER);
          return { data: pageOf(files, params) };
        },
        async update(params) {
          record('pulls.update', params);
          assert.equal(params.pull_number, NUMBER);
          pr.state = params.state;
          return { data: {} };
        },
      },
      repos: {
        async getCollaboratorPermissionLevel(params) {
          record('repos.getCollaboratorPermissionLevel', params);
          assert.ok(Object.hasOwn(PERMISSIONS, params.username), `测试没给 ${params.username} 的权限`);
          return { data: { permission: PERMISSIONS[params.username] } };
        },
      },
      issues: {
        // PR 自己的编号查的是关闭者，其余编号是正文或侧栏里关联的 issue。
        async get(params) {
          record('issues.get', params);
          if (params.issue_number === NUMBER) {
            return {
              data: {
                number: NUMBER,
                state: pr.state,
                pull_request: { url: `https://api.github.com/repos/${FULL_NAME}/pulls/${NUMBER}` },
                closed_by: closedBy,
              },
            };
          }
          if (!Object.hasOwn(ISSUES, params.issue_number)) {
            throw httpError(404);
          }
          return { data: structuredClone(ISSUES[params.issue_number]) };
        },
        async addLabels(params) {
          record('issues.addLabels', params);
          assert.equal(params.issue_number, NUMBER);
          pr.labels.push(...params.labels.map((name) => ({ name })));
          return { data: pr.labels };
        },
        async removeLabel(params) {
          record('issues.removeLabel', params);
          assert.equal(params.issue_number, NUMBER);
          assert.ok(
            pr.labels.some((label) => label.name === params.name),
            `PR 上没有 ${params.name}，接口会回 404`,
          );
          pr.labels = pr.labels.filter((label) => label.name !== params.name);
          return { data: pr.labels };
        },
        async listComments(params) {
          record('issues.listComments', params);
          assert.equal(params.issue_number, NUMBER);
          return { data: pageOf(comments, params) };
        },
        async createComment(params) {
          record('issues.createComment', params);
          assert.equal(params.issue_number, NUMBER);
          const created = commentBy(actionsBot, params.body);
          comments.push(created);
          return { data: created };
        },
        async updateComment(params) {
          record('issues.updateComment', params);
          comments.find((comment) => comment.id === params.comment_id).body = params.body;
          return { data: {} };
        },
      },
    },
  };
}

const core = { info() {} };

function contextFor(action, { sender = alice, changes } = {}) {
  return {
    repo: { owner: OWNER, repo: REPO },
    payload: {
      action,
      ...(changes === undefined ? {} : { changes }),
      sender,
      pull_request: { number: NUMBER },
      repository: { default_branch: 'dev' },
    },
  };
}

function run(github, action, options) {
  return runIntake({ github, context: contextFor(action, options), core });
}

const BODY_CHANGE = { body: { from: '' } };
const BASE_CHANGE = { base: { ref: { from: 'main' }, sha: { from: 'a'.repeat(40) } } };

function methods(github) {
  return github.calls.map((call) => call.method);
}

function writes(github) {
  return github.calls.filter((call) => WRITE_METHODS.has(call.method)).map((call) => call.method);
}

function callsOf(github, method) {
  return github.calls.filter((call) => call.method === method).map((call) => call.params);
}

function added(github) {
  return new Set(callsOf(github, 'issues.addLabels').flatMap((params) => params.labels));
}

function removed(github) {
  return new Set(callsOf(github, 'issues.removeLabel').map((params) => params.name));
}

function labelsOf(github) {
  return new Set(github.pr.labels.map((label) => label.name));
}

function createdBodies(github) {
  return callsOf(github, 'issues.createComment').map((params) => params.body);
}

describe('LABEL_DEFINITIONS', () => {
  it('覆盖 LABEL、SCOPE_LABEL、TYPE_LABEL、FINDING_LABEL 的每一个名字，没有重名', () => {
    const names = LABEL_DEFINITIONS.map((definition) => definition.name);
    const expected = [LABEL, SCOPE_LABEL, TYPE_LABEL, FINDING_LABEL].flatMap((table) => Object.values(table));
    assert.equal(new Set(names).size, names.length);
    assert.equal(new Set(expected).size, expected.length);
    assert.deepEqual([...names].sort(), [...expected].sort());
  });
});

describe('measure', () => {
  it('不计 Cargo.lock 与 app/pnpm-lock.yaml', () => {
    const size = measure([
      file('Cargo.lock', 3000, 2000),
      file('app/pnpm-lock.yaml', 800, 200),
      file('crates/core/src/lib.rs', 12, 3),
      file('app/src/App.tsx', 4, 1),
    ]);
    assert.deepEqual(size, { files: 2, lines: 20 });
  });
});

describe('isTooLarge', () => {
  it(`${MAX_FILES} 个文件、${MAX_LINES} 行不算过大`, () => {
    assert.equal(isTooLarge({ files: 30, lines: 1500 }), false);
  });

  it('31 个文件算过大', () => {
    assert.equal(isTooLarge({ files: 31, lines: 0 }), true);
  });

  it('1501 行算过大', () => {
    assert.equal(isTooLarge({ files: 1, lines: 1501 }), true);
  });
});

describe('scopeLabels', () => {
  for (const [filename, label] of [
    ['.github/workflows/pr-intake.yml', SCOPE_LABEL.workflow],
    ['.github/pr-review-prompt.md', SCOPE_LABEL.workflow],
    ['CONTRIBUTING.md', SCOPE_LABEL.docs],
    ['crates/core/README.md', SCOPE_LABEL.docs],
    ['crates/core/src/lib.rs', SCOPE_LABEL.backend],
    ['app/src-tauri/src/main.rs', SCOPE_LABEL.backend],
    ['Cargo.toml', SCOPE_LABEL.backend],
    ['app/src/App.tsx', SCOPE_LABEL.frontend],
    ['app/package.json', SCOPE_LABEL.frontend],
  ]) {
    it(`${filename} 归到 ${label}`, () => {
      assert.deepEqual(scopeLabels([file(filename)]), new Set([label]));
    });
  }

  it('不属于任何一块的文件不给范围标签', () => {
    assert.deepEqual(scopeLabels([file('LICENSE')]), new Set());
  });

  it('多个文件取并集', () => {
    assert.deepEqual(
      scopeLabels([file('app/src/App.tsx'), file('crates/core/src/lib.rs'), file('app/src/main.ts')]),
      new Set([SCOPE_LABEL.frontend, SCOPE_LABEL.backend]),
    );
  });
});

describe('referencedIssues', () => {
  for (const [body, expected] of [
    ['Closes #12', [12]],
    ['fixes: #3', [3]],
    [`Resolves https://github.com/${FULL_NAME}/issues/7`, [7]],
    [`closed https://github.com/${FULL_NAME.toLowerCase()}/issues/8`, [8]],
    ['Fixes #3\nCloses #12', [3, 12]],
    ['Closes https://github.com/someone/fork/issues/9', []],
    ['<!-- Closes #5 -->', []],
    ['<!--\n模板说明：写上 Closes #5\n-->\n正文', []],
    ['#12', []],
    ['See #12', []],
    [null, []],
  ]) {
    it(`${JSON.stringify(body)} 认出 ${JSON.stringify(expected)}`, () => {
      assert.deepEqual(referencedIssues(body, FULL_NAME), new Set(expected));
    });
  }
});

describe('runIntake', () => {
  describe('不检查的 PR', () => {
    for (const opener of [bob, maintainer]) {
      it(`开启者 ${opener.login} 有写权限：不检查，不调用任何写接口`, async () => {
        const github = createGitHub({ opener, body: '', files: filesUnder('app/src/', 40) });

        assert.deepEqual(await run(github, 'opened', { sender: opener }), { state: 'exempt' });
        assert.deepEqual(methods(github), ['pulls.get', 'repos.getCollaboratorPermissionLevel']);
        assert.equal(github.pr.state, 'open');
      });
    }

    it('开启者是 Bot：不查权限，不检查，不调用任何写接口', async () => {
      const github = createGitHub({ opener: renovate, body: '', files: filesUnder('app/src/', 40) });

      assert.deepEqual(await run(github, 'opened', { sender: renovate }), { state: 'exempt' });
      assert.deepEqual(methods(github), ['pulls.get']);
    });
  });

  describe('opened', () => {
    it('没有关联 issue：加标签、发带标记的评论、关闭', async () => {
      const github = createGitHub({
        body: 'See #12 for context',
        files: [file('app/src/App.tsx'), file('crates/core/src/lib.rs')],
      });

      const result = await run(github, 'opened');

      assert.equal(result.state, 'closed');
      assert.equal(result.missingIssue, true);
      assert.equal(result.tooLarge, false);
      assert.deepEqual(writes(github), ['issues.addLabels', 'issues.createComment', 'pulls.update']);
      assert.deepEqual(
        added(github),
        new Set([LABEL.external, LABEL.missingIssue, SCOPE_LABEL.frontend, SCOPE_LABEL.backend]),
      );
      assert.equal(callsOf(github, 'pulls.update')[0].state, 'closed');
      assert.equal(github.pr.state, 'closed');

      const [body] = createdBodies(github);
      assert.ok(body.startsWith(`${COMMENT_MARKER}\n\n**这个 PR 已被自动关闭**`));
      assert.match(body, /没有关联本仓库里打开着的 issue/);
      assert.match(body, /补上之后保存 PR 说明，这个 PR 会自动重新打开。/);
      assert.ok(body.includes(`(${CONTRIBUTING_URL})`));
      assert.doesNotMatch(body, /个文件、/);
    });

    for (const [why, body, looked] of [
      ['关联的 issue 已关闭', 'Closes #13', 13],
      ['编号其实是个 PR', 'Closes #14', 14],
      ['编号不存在', 'Closes #99', 99],
    ]) {
      it(`${why}：算没有关联，关闭`, async () => {
        const github = createGitHub({ body });

        const result = await run(github, 'opened');

        assert.equal(result.state, 'closed');
        assert.equal(result.missingIssue, true);
        assert.deepEqual(
          callsOf(github, 'issues.get').map((params) => params.issue_number),
          [looked],
        );
        assert.ok(added(github).has(LABEL.missingIssue));
        assert.equal(github.pr.state, 'closed');
      });
    }

    it('文件数过大：关闭，评论写出实际的文件数与行数，锁文件不计', async () => {
      const github = createGitHub({
        files: [...filesUnder('app/src/', 31), file('Cargo.lock', 4000, 4000), file('app/pnpm-lock.yaml', 900, 100)],
      });

      const result = await run(github, 'opened');

      assert.equal(result.state, 'closed');
      assert.equal(result.tooLarge, true);
      assert.equal(result.missingIssue, false);
      assert.deepEqual(result.size, { files: 31, lines: 310 });
      assert.deepEqual(
        added(github),
        new Set([LABEL.external, LABEL.tooLarge, SCOPE_LABEL.frontend, SCOPE_LABEL.backend]),
      );
      const [body] = createdBodies(github);
      assert.ok(body.includes('它的改动是 31 个文件、310 行'));
      assert.ok(body.includes(`超过了 ${MAX_FILES} 个文件或 ${MAX_LINES} 行的上限`));
      assert.doesNotMatch(body, /没有关联本仓库/);
      assert.equal(github.pr.state, 'closed');
    });

    it('行数过大：关闭，评论写出实际的行数', async () => {
      const github = createGitHub({ files: [file('crates/core/src/lib.rs', 1000, 501)] });

      const result = await run(github, 'opened');

      assert.equal(result.state, 'closed');
      assert.ok(createdBodies(github)[0].includes('它的改动是 1 个文件、1501 行'));
      assert.equal(github.pr.state, 'closed');
    });

    it('两项都不满足：评论两段都写，不承诺自动重新打开', async () => {
      const github = createGitHub({ body: '', files: filesUnder('app/src/', 31) });

      await run(github, 'opened');

      assert.deepEqual(added(github), new Set([LABEL.external, LABEL.missingIssue, LABEL.tooLarge, SCOPE_LABEL.frontend]));
      const [body] = createdBodies(github);
      assert.match(body, /没有关联本仓库里打开着的 issue/);
      assert.ok(body.includes('它的改动是 31 个文件、310 行'));
      assert.doesNotMatch(body, /自动重新打开/);
      assert.equal(github.pr.state, 'closed');
    });

    it('两项都满足：不关闭，加外部贡献、待审查与范围标签', async () => {
      // 正好卡在上限：30 个文件、1500 行。
      const github = createGitHub({ files: [...filesUnder('app/src/', 29, 50), file('README.md', 30, 20)] });

      const result = await run(github, 'opened');

      assert.equal(result.state, 'open');
      assert.deepEqual(result.size, { files: 30, lines: 1500 });
      assert.deepEqual(result.linked, [12]);
      assert.deepEqual(writes(github), ['issues.addLabels']);
      assert.deepEqual(
        added(github),
        new Set([LABEL.external, LABEL.awaitingReview, SCOPE_LABEL.frontend, SCOPE_LABEL.docs]),
      );
      assert.equal(github.pr.state, 'open');
    });

    it('只在 GraphQL 的 closingIssuesReferences 里有关联也算关联', async () => {
      const github = createGitHub({
        body: '',
        closing: [{ number: 15, repository: { nameWithOwner: FULL_NAME.toLowerCase() } }],
      });

      const result = await run(github, 'opened');

      assert.equal(result.state, 'open');
      assert.deepEqual(result.linked, [15]);
      assert.equal(callsOf(github, 'pulls.update').length, 0);
      assert.ok(added(github).has(LABEL.awaitingReview));
      assert.ok(!added(github).has(LABEL.missingIssue));
    });

    it('closingIssuesReferences 里别的仓库的 issue 不算关联', async () => {
      const github = createGitHub({
        body: '',
        closing: [{ number: 12, repository: { nameWithOwner: 'someone/else' } }],
      });

      const result = await run(github, 'opened');

      assert.equal(result.state, 'closed');
      assert.deepEqual(callsOf(github, 'issues.get'), []);
      assert.equal(github.pr.state, 'closed');
    });
  });

  describe('reopened', () => {
    it('作者自己重新打开：仍然把关，关回去，不重复发评论', async () => {
      const github = createGitHub({ body: '' });
      await run(github, 'opened');
      github.pr.state = 'open';
      github.calls.length = 0;

      const result = await run(github, 'reopened', { sender: alice });

      assert.equal(result.state, 'closed');
      assert.deepEqual(callsOf(github, 'repos.getCollaboratorPermissionLevel').map((params) => params.username), [
        'alice',
        'alice',
      ]);
      assert.deepEqual(writes(github), ['pulls.update']);
      assert.equal(github.pr.state, 'closed');
      assert.equal(github.comments.length, 1);
    });

    it('有写权限的人重新打开：不把关，只更新标签', async () => {
      const github = createGitHub({
        body: '',
        labels: [LABEL.external, LABEL.missingIssue, SCOPE_LABEL.frontend],
      });

      const result = await run(github, 'reopened', { sender: maintainer });

      assert.equal(result.state, 'open');
      assert.equal(result.missingIssue, true);
      assert.deepEqual(writes(github), ['issues.addLabels']);
      assert.deepEqual(added(github), new Set([LABEL.awaitingReview]));
      assert.deepEqual(
        labelsOf(github),
        new Set([LABEL.external, LABEL.missingIssue, SCOPE_LABEL.frontend, LABEL.awaitingReview]),
      );
      assert.equal(github.pr.state, 'open');
    });
  });

  describe('edited', () => {
    it('带 changes.base：作者改目标分支照样把关', async () => {
      const github = createGitHub({ body: '' });

      const result = await run(github, 'edited', { sender: alice, changes: BASE_CHANGE });

      assert.equal(result.state, 'closed');
      assert.deepEqual(callsOf(github, 'pulls.update').map((params) => params.state), ['closed']);
      assert.equal(github.pr.state, 'closed');
    });

    it('不带 changes.base：不把关，只更新标签', async () => {
      const github = createGitHub({ body: '' });

      const result = await run(github, 'edited', { sender: alice, changes: BODY_CHANGE });

      assert.equal(result.state, 'open');
      assert.deepEqual(writes(github), ['issues.addLabels']);
      assert.deepEqual(
        added(github),
        new Set([LABEL.external, LABEL.missingIssue, SCOPE_LABEL.frontend, LABEL.awaitingReview]),
      );
      assert.equal(github.pr.state, 'open');
    });
  });

  describe('已关闭的 PR', () => {
    it('本检查关掉的 PR 补上关联：重新打开、摘掉缺少关联 Issue、把原来的机器人评论改成已重新打开', async () => {
      const forged = commentBy(mallory, `${COMMENT_MARKER}\n\n伪造的机器人评论`);
      const original = commentBy(actionsBot, `${COMMENT_MARKER}\n\n**这个 PR 已被自动关闭**\n\n旧的说明`);
      const github = createGitHub({
        state: 'closed',
        closedBy: actionsBot,
        labels: [LABEL.external, LABEL.missingIssue, SCOPE_LABEL.frontend],
        body: 'Closes #12',
        comments: [forged, original],
      });

      const result = await run(github, 'edited', { sender: alice, changes: BODY_CHANGE });

      assert.equal(result.state, 'open');
      assert.deepEqual(result.linked, [12]);
      assert.ok(callsOf(github, 'issues.get').some((params) => params.issue_number === NUMBER));
      assert.deepEqual(writes(github), [
        'pulls.update',
        'issues.updateComment',
        'issues.addLabels',
        'issues.removeLabel',
      ]);
      assert.deepEqual(callsOf(github, 'pulls.update').map((params) => params.state), ['open']);
      assert.equal(github.pr.state, 'open');
      assert.deepEqual(callsOf(github, 'issues.updateComment'), [
        {
          owner: OWNER,
          repo: REPO,
          comment_id: original.id,
          body: `${COMMENT_MARKER}\n\n**这个 PR 已重新打开**\n\n已关联 #12。`,
        },
      ]);
      assert.equal(forged.body, `${COMMENT_MARKER}\n\n伪造的机器人评论`);
      assert.deepEqual(removed(github), new Set([LABEL.missingIssue]));
      assert.deepEqual(added(github), new Set([LABEL.awaitingReview]));
      assert.deepEqual(labelsOf(github), new Set([LABEL.external, SCOPE_LABEL.frontend, LABEL.awaitingReview]));
    });

    it('本检查关掉的 PR 不带缺少关联 Issue 标签，补上关联后也重新打开', async () => {
      const github = createGitHub({
        state: 'closed',
        closedBy: actionsBot,
        labels: [LABEL.external, SCOPE_LABEL.frontend],
        body: 'Closes #12',
      });

      const result = await run(github, 'edited', { sender: alice, changes: BODY_CHANGE });

      assert.equal(result.state, 'open');
      assert.equal(github.pr.state, 'open');
      assert.deepEqual(createdBodies(github), [`${COMMENT_MARKER}\n\n**这个 PR 已重新打开**\n\n已关联 #12。`]);
    });

    for (const [why, options, action] of [
      ['补的关联是已关闭的 issue', { body: 'Closes #13' }, 'edited'],
      ['仍然过大', { files: filesUnder('app/src/', 31) }, 'edited'],
      ['事件不是 edited', {}, 'synchronize'],
    ]) {
      it(`本检查关掉的 PR，${why}：保持关闭，什么都不做`, async () => {
        const github = createGitHub({
          state: 'closed',
          closedBy: actionsBot,
          labels: [LABEL.external, LABEL.missingIssue],
          ...options,
        });

        const result = await run(github, action, { sender: alice, changes: action === 'edited' ? BODY_CHANGE : undefined });

        assert.deepEqual(result, { state: 'skipped' });
        assert.deepEqual(writes(github), []);
        assert.equal(github.pr.state, 'closed');
      });
    }

    for (const [who, closedBy] of [
      ['维护者', maintainer],
      ['null', null],
    ]) {
      it(`关闭者是 ${who}：edited 后即使已关联也什么都不做`, async () => {
        const github = createGitHub({
          state: 'closed',
          closedBy,
          labels: [LABEL.external, LABEL.missingIssue, 'bug'],
          body: 'Closes #12',
        });

        const result = await run(github, 'edited', { sender: alice, changes: BODY_CHANGE });

        assert.deepEqual(result, { state: 'skipped' });
        assert.ok(callsOf(github, 'issues.get').some((params) => params.issue_number === NUMBER));
        assert.deepEqual(writes(github), []);
        assert.equal(github.pr.state, 'closed');
      });
    }
  });

  describe('synchronize', () => {
    it('已审查换回待审查，摘掉三个审查标签，类型标签不动', async () => {
      const github = createGitHub({
        labels: [
          LABEL.external,
          LABEL.reviewed,
          FINDING_LABEL.behavior,
          FINDING_LABEL.implementation,
          FINDING_LABEL.clean,
          TYPE_LABEL.feat,
          SCOPE_LABEL.frontend,
          'bug',
        ],
      });

      const result = await run(github, 'synchronize');

      assert.equal(result.state, 'open');
      assert.deepEqual(added(github), new Set([LABEL.awaitingReview]));
      assert.deepEqual(
        removed(github),
        new Set([LABEL.reviewed, FINDING_LABEL.behavior, FINDING_LABEL.implementation, FINDING_LABEL.clean]),
      );
      assert.deepEqual(
        labelsOf(github),
        new Set([LABEL.external, LABEL.awaitingReview, TYPE_LABEL.feat, SCOPE_LABEL.frontend, 'bug']),
      );
    });

    it('没有关联、改动过大也只更新标签，不关闭', async () => {
      const github = createGitHub({
        body: '',
        files: filesUnder('app/src/', 31),
        labels: [LABEL.external, LABEL.awaitingReview, SCOPE_LABEL.frontend],
      });

      const result = await run(github, 'synchronize');

      assert.equal(result.state, 'open');
      assert.deepEqual(writes(github), ['issues.addLabels']);
      assert.deepEqual(added(github), new Set([LABEL.missingIssue, LABEL.tooLarge]));
      assert.equal(github.pr.state, 'open');
    });
  });

  it('不是新推送时保留已审查与审查结论', async () => {
    const github = createGitHub({
      labels: [LABEL.external, LABEL.reviewed, FINDING_LABEL.clean, SCOPE_LABEL.frontend],
    });

    const result = await run(github, 'edited', { sender: alice, changes: BODY_CHANGE });

    assert.equal(result.state, 'open');
    assert.deepEqual(writes(github), []);
  });

  describe('维护者手动加的标签', () => {
    for (const { name, options, action, sender = alice, changes } of [
      { name: 'opened 时没有关联被关闭', options: { body: '' }, action: 'opened' },
      { name: 'opened 时两项都满足', options: {}, action: 'opened' },
      { name: '维护者重新打开', options: { body: '' }, action: 'reopened', sender: maintainer },
      { name: '作者改目标分支被关闭', options: { body: '' }, action: 'edited', changes: BASE_CHANGE },
      {
        name: '补上关联后重新打开',
        options: { state: 'closed', closedBy: actionsBot },
        action: 'edited',
        changes: BODY_CHANGE,
      },
      { name: '新的推送', options: {}, action: 'synchronize' },
    ]) {
      it(`${name}：bug 不被摘掉`, async () => {
        // 范围：文档 和这次的文件对不上，每种情况下都该被摘掉，证明标签同步确实跑过。
        const github = createGitHub({ ...options, labels: ['bug', SCOPE_LABEL.docs] });

        await run(github, action, { sender, changes });

        assert.ok(removed(github).has(SCOPE_LABEL.docs));
        assert.ok(!removed(github).has('bug'));
        assert.ok(labelsOf(github).has('bug'));
      });
    }
  });
});

describe('工作流', () => {
  const workflow = readFileSync(new URL('../workflows/pr-intake.yml', import.meta.url), 'utf8').replace(
    /\r\n/g,
    '\n',
  );
  const script = workflow.match(/script: \|\n((?: {12}.*\n)+)/)[1];

  it('顶层不给权限，作业只给读内容、读 issue、写 PR', () => {
    assert.match(workflow, /^permissions: \{\}$/m);
    assert.match(
      workflow,
      /^ {4}permissions:\n {6}contents: read\n {6}issues: read\n {6}pull-requests: write\n {4}steps:$/m,
    );
  });

  it('所有作业都跑在 GitHub 托管机上', () => {
    const runners = [...workflow.matchAll(/^\s*runs-on:\s*(.+)$/gm)].map((match) => match[1]);
    assert.deepEqual(runners, ['ubuntu-latest']);
  });

  it('所有 uses 都钉了 40 位提交哈希', () => {
    const uses = [...workflow.matchAll(/^\s*(?:- )?uses:\s*(\S+)/gm)].map((match) => match[1]);
    assert.ok(uses.length > 0);
    for (const action of uses) {
      assert.match(action, /^[\w.-]+\/[\w./-]+@[0-9a-f]{40}$/);
    }
  });

  it('只有一个 checkout，取默认分支，不留凭据，不取 PR 的代码', () => {
    assert.equal([...workflow.matchAll(/uses: actions\/checkout@/g)].length, 1);
    assert.match(
      workflow,
      /uses: actions\/checkout@[0-9a-f]{40} # v[\d.]+\n {8}with:\n {10}ref: \$\{\{ github\.event\.repository\.default_branch \}\}\n {10}persist-credentials: false\n/,
    );
    assert.doesNotMatch(workflow, /pull_request\.head|head_ref|refs\/pull/);
  });

  it('脚本里没有表达式插值', () => {
    assert.doesNotMatch(script, /\$\{\{/);
  });

  it('按 github-script 的调用方式跑得通', async () => {
    const AsyncFunction = Object.getPrototypeOf(async () => {}).constructor;
    const execute = new AsyncFunction('github', 'context', 'core', 'getOctokit', script);
    const github = createGitHub({ body: '' });
    const workspace = process.env.GITHUB_WORKSPACE;
    process.env.GITHUB_WORKSPACE = new URL('../..', import.meta.url).href.replace(/\/$/, '');

    try {
      await execute(github, contextFor('opened'), core, () => assert.fail('不应使用 getOctokit'));
    } finally {
      if (workspace === undefined) {
        delete process.env.GITHUB_WORKSPACE;
      } else {
        process.env.GITHUB_WORKSPACE = workspace;
      }
    }

    assert.equal(github.pr.state, 'closed');
    assert.ok(labelsOf(github).has(LABEL.missingIssue));
  });
});
