import { describe, expect, it } from "vitest";
import { collectVisibleModelIds, getProviderCustomModelRows } from "../../src/shared/utils/providerCustomModels.js";

const customModels = [
  { providerAlias: "openai", id: "gpt-4o", type: "llm" },
  { providerAlias: "openai", id: "vendor-only-model", type: "llm" },
];
const builtInModels = [{ id: "gpt-4o" }];

describe("getProviderCustomModelRows with a hidden catalogue", () => {
  it("hides a custom row that shadows a visible built-in entry", () => {
    const rows = getProviderCustomModelRows({
      customModels,
      providerAlias: "openai",
      builtInModels,
      type: "llm",
      includeLegacyAliases: false,
    });
    expect(rows.map((row) => row.id)).toEqual(["vendor-only-model"]);
  });

  it("shows every imported row when the built-in catalogue is hidden", () => {
    const rows = getProviderCustomModelRows({
      customModels,
      providerAlias: "openai",
      builtInModels: [],
      type: "llm",
      includeLegacyAliases: false,
    });
    expect(rows.map((row) => row.id)).toEqual(["gpt-4o", "vendor-only-model"]);
  });
});

describe("collectVisibleModelIds (bulk Active all / Disable all)", () => {
  const catalogModels = [{ id: "gpt-4o" }, { id: "gpt-5" }];
  const customModelRows = [{ id: "vendor-only-model" }, { id: "gpt-5" }];

  it("includes imported rows when the catalogue is visible, without duplicates", () => {
    expect(collectVisibleModelIds({ catalogModels, customModelRows, showCatalog: true }))
      .toEqual(["gpt-4o", "gpt-5", "vendor-only-model"]);
  });

  it("covers only the fetched rows when the catalogue is hidden", () => {
    // Hiding the catalogue used to leave the operator's fetched models out of
    // the bulk list, so "Disable all" disabled nothing they could see.
    expect(collectVisibleModelIds({ catalogModels, customModelRows, showCatalog: false }))
      .toEqual(["vendor-only-model", "gpt-5"]);
  });

  it("drops empty ids", () => {
    expect(collectVisibleModelIds({ catalogModels: [{ id: "" }, {}], customModelRows: [{ id: "x" }], showCatalog: true }))
      .toEqual(["x"]);
  });
});
