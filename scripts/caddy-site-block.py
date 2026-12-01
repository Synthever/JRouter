#!/usr/bin/env python3
"""Emit the Caddy site block for a gateway target.

Two shapes exist:

  all_v1       the whole /v1 and /v1beta surface goes to the gateway (test
               instance, where the gateway proxies what it cannot serve)
  served_paths only the paths the gateway answers natively go to it; everything
               else keeps going straight to the app (production)

Usage: caddy-site-block.py <all_v1|served_paths> <domain> <gateway_port> <app_port>
"""
import sys

T = "\t"


def proxy(port):
    return [f"{T}{T}reverse_proxy 127.0.0.1:{port} {{", f"{T}{T}{T}flush_interval -1", f"{T}{T}}}"]


def block(style, domain, gateway_port, app_port):
    lines = [f"{domain} {{"]
    if style == "all_v1":
        lines += [
            f"{T}encode zstd gzip",
            f"{T}header {{",
            f'{T}{T}Strict-Transport-Security "max-age=31536000"',
            f'{T}{T}X-Content-Type-Options "nosniff"',
            f'{T}{T}Referrer-Policy "strict-origin-when-cross-origin"',
            f"{T}{T}-Server",
            f"{T}}}",
        ]
        for path in ("/v1/*", "/v1beta/*"):
            lines += [f"{T}handle {path} {{"] + proxy(gateway_port) + [f"{T}}}"]
    elif style == "served_paths":
        lines += [
            f"{T}# Served natively by the Rust gateway (read-only DB). Everything else stays",
            f"{T}# on the Next.js app, which owns rotation, token refresh and every write.",
        ]
        for path in ("/v1/models*", "/v1/chat/completions"):
            lines += [f"{T}handle {path} {{"] + proxy(gateway_port) + [f"{T}}}"]
    else:
        sys.exit(f"unknown style: {style}")
    lines += [f"{T}handle {{"] + proxy(app_port) + [f"{T}}}", "}"]
    return "\n".join(lines)


if __name__ == "__main__":
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    print(block(*sys.argv[1:5]))
