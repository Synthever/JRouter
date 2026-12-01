// Compare two Vitest JSON reports and print the tests that regressed.
//
// `known-fails.txt` goes stale whenever the checkout, the environment or the
// upstream test set changes, which turns the baseline gate into noise. Comparing
// two runs taken on the same machine — one at the pre-change commit, one at the
// working tree — answers the real question: did *this* change break anything?
//
// Usage: node tests/__baseline__/compare-runs.mjs <base.json> <current.json>
import { readFileSync } from "node:fs";

const [basePath, currentPath] = process.argv.slice(2);
if (!basePath || !currentPath) {
  console.error("Usage: node tests/__baseline__/compare-runs.mjs <base.json> <current.json>");
  process.exit(2);
}

function failures(reportPath) {
  const report = JSON.parse(readFileSync(reportPath, "utf8"));
  const out = new Set();
  let total = 0;
  for (const file of report.testResults) {
    // Reports are run from different checkouts (working tree, worktree), so the
    // only stable key is the path from the repo root: everything from "tests/".
    const marker = file.name.lastIndexOf("/tests/");
    const path = marker >= 0 ? file.name.slice(marker + 1) : file.name;
    for (const assertion of file.assertionResults) {
      total += 1;
      if (assertion.status === "failed") out.add(`${path} :: ${assertion.fullName}`);
    }
  }
  return { failures: out, total };
}

const base = failures(basePath);
const current = failures(currentPath);

const regressions = [...current.failures].filter((name) => !base.failures.has(name));
const fixed = [...base.failures].filter((name) => !current.failures.has(name));

console.log(
  `base: ${base.failures.size} failing / ${base.total} assertions | ` +
    `current: ${current.failures.size} failing / ${current.total} assertions`
);

if (regressions.length) {
  console.error(`\n❌ ${regressions.length} test(s) regressed:\n`);
  for (const name of regressions) console.error("  - " + name);
  process.exit(1);
}

console.log(`\n✅ No regression. ${fixed.length} previously failing test(s) now pass.`);
if (fixed.length) {
  for (const name of fixed.slice(0, 10)) console.log("  + " + name);
}
