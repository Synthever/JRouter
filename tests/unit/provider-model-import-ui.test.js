import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";

// Source contract for the "fetch models, then enable" flow on the provider
// detail page. The page is a client component; these assertions pin the pieces
// that must stay wired together (settings key, import endpoint, hidden catalogue).
const read = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
const page = read("src/app/(dashboard)/dashboard/providers/[id]/page.js");
const modelRow = read("src/app/(dashboard)/dashboard/providers/[id]/ModelRow.js");

describe("provider model import contract", () => {
  it("hides the built-in catalogue and its suggestions together", () => {
    expect(page).toContain('useState("upstream")');
    expect(page).toContain('override.modelListSource === "catalog"');
    expect(page).toContain('modelListSource !== "upstream"');
    expect(page).toContain('existing.modelListSource = "catalog"');
    expect(page).toContain("showCatalog && suggestedModels.length > 0");
  });

  it("fetches the live list with the active connection and imports it disabled", () => {
    expect(page).toContain("const handleFetchModels");
    expect(page).toContain("/api/providers/${activeConnection.id}/models");
    expect(page).toContain("/api/models/custom/import");
    expect(page).toContain("fetchCustomModels(), fetchDisabledModels()");
  });

  it("keeps imported rows disabled until the operator enables them", () => {
    expect(page).toContain("const activeCustomRows = customModelRows.filter");
    expect(page).toContain("disabledCustomRows.map((m) => m.id)");
    expect(page).toContain("onDisable={model.source === \"custom\"");
  });

  it("separates disable from delete in the row actions", () => {
    expect(modelRow).toContain("{onDisable && (");
    expect(modelRow).toContain("Disable this model");
    expect(modelRow).toContain("Remove custom model");
  });
});
