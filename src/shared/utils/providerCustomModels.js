function modelType(model) {
  return model?.kind || model?.type || "llm";
}

export function getProviderCustomModelRows({
  customModels = [],
  modelAliases = {},
  providerAlias,
  builtInModels = [],
  type = "llm",
  includeLegacyAliases = true,
}) {
  const builtInIds = new Set(builtInModels.map((model) => model.id));
  const seenFullModels = new Set();
  const rows = [];

  for (const model of customModels) {
    if (!model?.id || model.providerAlias !== providerAlias) continue;
    const rowType = modelType(model);
    if (type && rowType !== type) continue;
    if (builtInIds.has(model.id)) continue;

    const fullModel = `${providerAlias}/${model.id}`;
    if (seenFullModels.has(fullModel)) continue;
    seenFullModels.add(fullModel);
    rows.push({
      id: model.id,
      name: model.name || model.id,
      fullModel,
      source: "custom",
      type: rowType,
    });
  }

  if (!includeLegacyAliases) return rows;

  const prefix = `${providerAlias}/`;
  for (const [alias, fullModel] of Object.entries(modelAliases || {})) {
    if (typeof fullModel !== "string" || !fullModel.startsWith(prefix)) continue;
    const id = fullModel.slice(prefix.length);
    if (!id || builtInIds.has(id) || seenFullModels.has(fullModel)) continue;

    seenFullModels.add(fullModel);
    rows.push({
      id,
      alias,
      fullModel,
      source: "legacyAlias",
      type: type || "llm",
    });
  }

  return rows;
}

/**
 * Model ids the provider page currently offers, for the bulk "Active all" /
 * "Disable all" actions. Imported and hand-added rows belong to that set:
 * leaving them out made "Disable all" disable only the built-in catalogue and
 * miss every model the operator had fetched.
 * @param {{catalogModels?: Array<{id: string}>, customModelRows?: Array<{id: string}>, showCatalog?: boolean}} input
 * @returns {string[]}
 */
export function collectVisibleModelIds({ catalogModels = [], customModelRows = [], showCatalog = true } = {}) {
  const rows = showCatalog ? [...catalogModels, ...customModelRows] : [...customModelRows];
  return [...new Set(rows.map((model) => model?.id).filter(Boolean))];
}
