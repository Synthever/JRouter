import { NextResponse } from "next/server";
import { getProviderConnectionById } from "@/models";
import { formatClaudeAuthJson } from "@/lib/oauth/claudeAuthImport";

// GET /api/providers/[id]/connections/[connectionId]/auth — export one Claude
// Code connection as its credentials JSON so it can be moved to another
// router/instance or dropped into ~/.claude/.credentials.json. `id` is the
// provider id ("claude"); the list endpoint strips tokens, this one exists to
// return them (dashboard-authenticated through the API guard).
export async function GET(request, { params }) {
  try {
    const { id: providerId, connectionId } = await params;
    if (providerId !== "claude") {
      return NextResponse.json({ error: "Auth export is only supported for claude" }, { status: 400 });
    }

    const connection = await getProviderConnectionById(connectionId);
    if (!connection || connection.provider !== "claude") {
      return NextResponse.json({ error: "Connection not found" }, { status: 404 });
    }
    if ((connection.authType || "apikey") !== "oauth") {
      return NextResponse.json({ error: "Connection is not an OAuth connection" }, { status: 400 });
    }

    let auth;
    try {
      auth = formatClaudeAuthJson(connection);
    } catch (err) {
      return NextResponse.json({ error: err.message }, { status: 400 });
    }

    return NextResponse.json(
      {
        provider: "claude",
        connection: {
          id: connection.id,
          name: connection.name || null,
          email: connection.email || null,
          displayName: connection.displayName || null,
        },
        auth,
      },
      // Plaintext credentials must never land in a proxy/browser cache.
      { headers: { "Cache-Control": "no-store" } },
    );
  } catch (error) {
    console.error("[claude-auth-export] failed:", error);
    return NextResponse.json({ error: "Failed to export auth" }, { status: 500 });
  }
}
