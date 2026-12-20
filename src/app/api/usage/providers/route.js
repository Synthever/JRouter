import { NextResponse } from "next/server";
import { getDistinctUsageProviders } from "@/lib/usageDb";
import { getProviderNodes } from "@/lib/localDb";
import { providerDisplayLabel } from "@/lib/db/helpers/providerLabel.js";

/**
 * GET /api/usage/providers
 * Provider filter options for the Details tab — same table as the rows, so every
 * option matches at least one row and the filter keys stay in sync.
 */
export async function GET() {
  try {
    // Query DISTINCT provider column directly — avoids parsing every row's
    // full JSON blob (can be hundreds of MB), which previously caused OOM.
    const providerIds = await getDistinctUsageProviders();

    const providerNodes = await getProviderNodes();
    const nodeMap = {};
    for (const node of providerNodes) {
      nodeMap[node.id] = node.name;
    }

    const providers = providerIds.map(providerId => {
      // `id` stays the raw stored value (filters key on it); `name` is the display
      // label, so deleted custom nodes read "Custom provider" instead of a uuid.
      return { id: providerId, name: providerDisplayLabel(providerId, nodeMap) };
    });

    return NextResponse.json({ providers });
  } catch (error) {
    console.error("[API] Failed to get providers:", error);
    return NextResponse.json(
      { error: "Failed to fetch providers" },
      { status: 500 }
    );
  }
}
