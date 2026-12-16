import { NextResponse } from "next/server";
import { getCustomModels, addCustomModel } from "@/models";
import { disableModels } from "@/lib/disabledModelsDb";

export const dynamic = "force-dynamic";

// POST /api/models/custom/import - Import a fetched model list for one provider.
// Rows land disabled on purpose: the provider then serves exactly the models the
// operator enables, which is the "fetch, then enable" flow of the provider page.
export async function POST(request) {
  try {
    const { providerAlias, ids, type = "llm", enable = false } = await request.json();
    if (!providerAlias || typeof providerAlias !== "string") {
      return NextResponse.json({ error: "providerAlias required" }, { status: 400 });
    }
    if (!Array.isArray(ids) || ids.length === 0) {
      return NextResponse.json({ error: "ids required" }, { status: 400 });
    }

    const kind = type || "llm";
    const existing = new Set(
      (await getCustomModels())
        .filter((m) => m.providerAlias === providerAlias && (m.kind || m.type || "llm") === kind)
        .map((m) => m.id)
    );
    const wanted = [...new Set(ids.map((id) => String(id ?? "").trim()).filter(Boolean))];
    const added = [];
    for (const id of wanted) {
      if (existing.has(id)) continue;
      if (await addCustomModel({ providerAlias, id, type: kind })) added.push(id);
    }

    if (enable === false && added.length > 0) await disableModels(providerAlias, added);

    return NextResponse.json({
      success: true,
      added: added.length,
      skipped: wanted.length - added.length,
      ids: added,
    });
  } catch (error) {
    console.log("Error importing custom models:", error);
    return NextResponse.json({ error: "Failed to import custom models" }, { status: 500 });
  }
}
