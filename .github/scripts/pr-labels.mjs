// PR 流程用到的全部标签。.github/scripts/pr-intake.mjs 与 .github/scripts/pr-review.mjs 只引用这里的名字，
// 仓库里的标签照 LABEL_DEFINITIONS 建：接口给 PR 加一个不存在的标签时会当场建一个没有颜色和说明的。

// 流程状态，由准入检查维护。
export const LABEL = {
  external: '外部贡献',
  awaitingReview: '待审查',
  reviewed: '已审查',
  missingIssue: '缺少关联 Issue',
  tooLarge: '改动过大',
};

// 改动落在哪一块，由准入检查按文件路径判定。
export const SCOPE_LABEL = {
  frontend: '范围：前端',
  backend: '范围：后端',
  workflow: '范围：工作流',
  docs: '范围：文档',
};

// 改动的类型，由审查判定。键与 Conventional Commits 的类型对应，也是审查结果里 type 字段的取值。
export const TYPE_LABEL = {
  feat: '类型：功能',
  fix: '类型：修复',
  refactor: '类型：重构',
  docs: '类型：文档',
  test: '类型：测试',
  chore: '类型：杂项',
};

// 审查查出了哪一类问题。
export const FINDING_LABEL = {
  behavior: '审查：改变现有行为',
  implementation: '审查：实现方式',
  clean: '审查：未发现问题',
};

export const LABEL_DEFINITIONS = [
  { name: LABEL.external, color: 'c5def5', description: '来自没有写权限的贡献者' },
  { name: LABEL.awaitingReview, color: 'fbca04', description: '等维护者发 /review 触发审查' },
  { name: LABEL.reviewed, color: '0e8a16', description: '当前的 head 提交已经审查过' },
  { name: LABEL.missingIssue, color: 'd93f0b', description: '没有关联本仓库里打开着的 issue' },
  { name: LABEL.tooLarge, color: 'd93f0b', description: '改动规模超过 PR 的上限' },
  { name: SCOPE_LABEL.frontend, color: 'bfd4f2', description: '改了 app/ 下的前端' },
  { name: SCOPE_LABEL.backend, color: 'bfd4f2', description: '改了 crates/ 或 Tauri 外壳' },
  { name: SCOPE_LABEL.workflow, color: 'bfd4f2', description: '改了 .github/ 下的工作流或脚本' },
  { name: SCOPE_LABEL.docs, color: 'bfd4f2', description: '改了文档' },
  { name: TYPE_LABEL.feat, color: 'd4c5f9', description: '新功能' },
  { name: TYPE_LABEL.fix, color: 'd4c5f9', description: '修复错误行为' },
  { name: TYPE_LABEL.refactor, color: 'd4c5f9', description: '不改行为的重构或性能改动' },
  { name: TYPE_LABEL.docs, color: 'd4c5f9', description: '只改文档' },
  { name: TYPE_LABEL.test, color: 'd4c5f9', description: '只改测试' },
  { name: TYPE_LABEL.chore, color: 'd4c5f9', description: '构建、工作流与其他杂项' },
  { name: FINDING_LABEL.behavior, color: 'b60205', description: '审查认为这个 PR 改变了现有行为' },
  { name: FINDING_LABEL.implementation, color: 'e99695', description: '审查指出了实现方式上的问题' },
  { name: FINDING_LABEL.clean, color: 'c2e0c6', description: '审查没有查出问题' },
];

// 把 PR 上归本次调用管的标签改成 want：managed 里有、want 里没有的摘掉，其余标签（维护者手动加的）不动。
export async function syncLabels(github, repository, number, current, want, managed) {
  const missing = [...want].filter((name) => !current.has(name));
  if (missing.length > 0) {
    await github.rest.issues.addLabels({ ...repository, issue_number: number, labels: missing });
  }
  for (const name of current) {
    if (managed.has(name) && !want.has(name)) {
      await github.rest.issues.removeLabel({ ...repository, issue_number: number, name });
    }
  }
}
