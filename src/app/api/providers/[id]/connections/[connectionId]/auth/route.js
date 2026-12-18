import { NextResponse } from "next/server";
import { getProviderConnectionById } from "@/models";
import { formatProviderAuthJson } from "@/lib/oauth/providerAuthJson";

// GET /api/providers/[id]/connections/[connectionId]/auth — export one
// connection as a portable auth JSON (OAuth tokens, or the credential for
// key/cookie connections) so a single key can be moved to another router or
// re-imported here. `id` is the provider id. The list endpoint strips
// credentials, this one exists to return them (dashboard-authenticated through
// the API guard).
export async function GET(request, { params }) {
  try {
    const { id: providerId, connectionId } = await params;

    const connection = await getProviderConnectionById(connectionId);
    if (!connection || connection.provider !== providerId) {
      return NextResponse.json({ error: "Connection not found" }, { status: 404 });
    }

    let auth;
    try {
      auth = formatProviderAuthJson(connection);
    } catch (err) {
      return NextResponse.json({ error: err.message }, { status: 400 });
    }

    return NextResponse.json(
      {
        provider: providerId,
        authType: connection.authType || (connection.accessToken ? "oauth" : "apikey"),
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
    console.error("[auth-export] failed:", error);
    return NextResponse.json({ error: "Failed to export auth" }, { status: 500 });
  }
}
