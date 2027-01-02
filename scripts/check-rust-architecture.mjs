import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const sourceRoot = path.join(root, "src-tauri", "src");
const NEW_FILE_LIMIT = 800;

// 既有超大文件实行只减不增；拆出职责后同步下调预算，禁止回调。
const legacyBudgets = new Map([
  ["agent_sessions.rs", 1322],
  ["codebuddy_ide.rs", 825],
  ["cross_migrate.rs", 2039],
  ["oauth2.rs", 1132],
  ["platform_models.rs", 1611],
  ["sessions.rs", 819],
  ["spaces.rs", 2147],
  ["tool_accounts.rs", 1252],
  ["tool_spaces.rs", 1245],
  ["workbuddy_models.rs", 1164],
]);

function productionLines(text) {
  const lines = text.split(/\r?\n/);
  while (lines.length > 0 && lines[lines.length - 1].trim() === "") lines.pop();
  for (let i = 0; i < lines.length - 1; i += 1) {
    if (lines[i].trim() === "#[cfg(test)]" && lines[i + 1].trim() === "mod tests {") {
      return i;
    }
  }
  return lines.length;
}

function productionText(text) {
  return text.split(/\r?\n/).slice(0, productionLines(text)).join("\n");
}

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full));
    else if (entry.isFile() && entry.name.endsWith(".rs")) out.push(full);
  }
  return out;
}

const failures = [];
const oversized = [];
for (const file of walk(sourceRoot)) {
  const relative = path.relative(sourceRoot, file).split(path.sep).join("/");
  const text = fs.readFileSync(file, "utf8");
  const count = productionLines(text);
  const budget = legacyBudgets.get(relative);
  if (budget !== undefined) {
    oversized.push({ relative, count, budget });
    if (count > budget) {
      failures.push(`${relative}: 生产代码 ${count} 行，超过只减不增预算 ${budget} 行`);
    }
  } else if (count > NEW_FILE_LIMIT) {
    failures.push(`${relative}: 生产代码 ${count} 行，超过新模块上限 ${NEW_FILE_LIMIT} 行`);
  }
}

const architectureRules = [
  {
    file: "providers.rs",
    forbidden: ["crate::agent_sessions", "crate::app_detect", "crate::cross_migrate"],
    reason: "平台元数据门面不得反向依赖应用查询或具体会话实现",
  },
  {
    file: "platforms/registry.rs",
    forbidden: ["crate::agent_sessions", "crate::app_detect", "crate::cross_migrate", "crate::application"],
    reason: "静态平台注册表不得反向依赖应用查询或具体会话实现",
  },
  {
    file: "agent_sessions.rs",
    forbidden: ["crate::providers"],
    reason: "会话引擎不得反向依赖平台元数据门面",
  },
  {
    file: "cross_migrate.rs",
    forbidden: ["crate::providers", "crate::agent_sessions", "crate::tool_sessions"],
    reason: "迁移用例必须经会话网关或端口访问引擎",
  },
  {
    file: "tool_spaces.rs",
    forbidden: ["crate::agent_sessions", "crate::tool_sessions"],
    reason: "空间级联必须经会话网关访问引擎",
  },
  {
    file: "session_dedup.rs",
    forbidden: ["crate::agent_sessions", "crate::tool_sessions"],
    reason: "去重用例必须经会话网关访问引擎",
  },
  {
    file: "domain/mod.rs",
    forbidden: ["crate::platforms", "crate::agent_sessions", "crate::tool_sessions", "crate::commands"],
    reason: "领域层不得依赖平台实现或传输层",
  },
  {
    file: "ports/mod.rs",
    forbidden: ["crate::platforms", "crate::agent_sessions", "crate::tool_sessions", "crate::commands"],
    reason: "端口层不得依赖平台实现或传输层",
  },
  {
    file: "platforms/agents/claude_code.rs",
    forbidden: ["crate::agent_sessions"],
    reason: "平台切片不得反向依赖旧会话门面",
  },
  {
    file: "platforms/agents/codex/rollout.rs",
    forbidden: ["crate::agent_sessions"],
    reason: "平台切片不得反向依赖旧会话门面",
  },
  {
    file: "platforms/agents/codex/index.rs",
    forbidden: ["crate::agent_sessions"],
    reason: "平台切片不得反向依赖旧会话门面",
  },
  {
    file: "platforms/agents/zcode.rs",
    forbidden: ["crate::agent_sessions"],
    reason: "平台切片不得反向依赖旧会话门面",
  },
  {
    file: "infrastructure/fs_store.rs",
    forbidden: ["crate::platforms", "crate::agent_sessions", "crate::tool_sessions", "crate::commands"],
    reason: "通用基础设施不得依赖平台实现或传输层",
  },
];

for (const rule of architectureRules) {
  const file = path.join(sourceRoot, rule.file);
  if (!fs.existsSync(file)) continue;
  const text = productionText(fs.readFileSync(file, "utf8"));
  for (const token of rule.forbidden) {
    if (text.includes(token)) failures.push(`${rule.file}: 发现禁止依赖 ${token}（${rule.reason}）`);
  }
}

if (failures.length > 0) {
  console.error("Rust 架构检查失败：");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

oversized.sort((a, b) => b.count - a.count);
console.log(`Rust 架构检查通过：新模块上限 ${NEW_FILE_LIMIT} 行，${oversized.length} 个既有超大文件未增长。`);
for (const item of oversized.slice(0, 5)) {
  console.log(`  ${item.relative}: ${item.count}/${item.budget}`);
}
