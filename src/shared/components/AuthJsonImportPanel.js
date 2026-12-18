"use client";
import Icon from "@/shared/components/Icon";

import { useRef, useState } from "react";
import PropTypes from "prop-types";
import { Button } from "@/shared/components";
import { parseProviderAuthJson } from "@/lib/oauth/providerAuthJson";

// Copy shown above the import form. Claude accepts its Claude Code credentials
// file; every other provider accepts auth JSON exported from the Export button.
const CLAUDE_AUTH_JSON = {
  instructions:
    "Select one or more ~/.claude/.credentials.json files, or paste the JSON contents. The file holds a claudeAiOauth block with accessToken and refreshToken; on macOS that same block lives in the Keychain item \"Claude Code-credentials\".",
  placeholder:
    '{\n  "claudeAiOauth": {\n    "accessToken": "***",\n    "refreshToken": "***",\n    "expiresAt": 1797634335626,\n    "scopes": ["user:inference"]\n  }\n}',
};
const GENERIC_AUTH_JSON_PLACEHOLDER =
  '{\n  "provider": "codex",\n  "name": "Account 1",\n  "accessToken": "***",\n  "refreshToken": "***",\n  "expiresAt": "2026-12-31T00:00:00.000Z"\n}';

export function getAuthJsonImportConfig(provider, providerName) {
  if (provider === "claude") return CLAUDE_AUTH_JSON;
  return {
    instructions: `Select one or more auth JSON files exported from ${providerName || provider} connections (via the Export auth button), or paste the JSON contents.`,
    placeholder: GENERIC_AUTH_JSON_PLACEHOLDER,
  };
}

/**
 * Import-audit form shared by the OAuth modal and the provider page:
 * select/drop one or more auth JSON files, or paste the JSON. Each file is
 * validated before import; every valid entry is POSTed to
 * /api/oauth/<provider>/import-auth as its own connection.
 */
export default function AuthJsonImportPanel({ provider, config, onResult, onCancel }) {
  const [authFiles, setAuthFiles] = useState([]); // [{ key, name, text, error }]
  const [authJson, setAuthJson] = useState("");
  const [dragActive, setDragActive] = useState(false);
  const [importing, setImporting] = useState(false);
  const [progress, setProgress] = useState(null); // { current, total }
  const [error, setError] = useState(null);
  const fileInputRef = useRef(null);

  const openFilePicker = () => fileInputRef.current?.click();

  // Parse each chosen file immediately so bad files are flagged before import.
  const readFiles = async (fileList) => {
    const files = Array.from(fileList || []);
    if (files.length === 0) return;
    setError(null);
    const entries = await Promise.all(
      files.map(async (file) => {
        const key = `${file.name}-${file.size}-${Math.random().toString(36).slice(2, 8)}`;
        try {
          const text = await file.text();
          parseProviderAuthJson(text);
          return { key, name: file.name, text, error: null };
        } catch (err) {
          return { key, name: file.name, text: "", error: err.message || "Invalid auth JSON" };
        }
      })
    );
    setAuthFiles((prev) => {
      const merged = [...prev];
      for (const entry of entries) {
        const exists = merged.some(
          (f) => f.name === entry.name && f.text === entry.text && f.error === entry.error
        );
        if (!exists) merged.push(entry);
      }
      return merged;
    });
    setAuthJson("");
  };

  const handleFileInputChange = (event) => {
    readFiles(event.target.files);
    event.target.value = "";
  };

  const handleDrop = (event) => {
    event.preventDefault();
    setDragActive(false);
    readFiles(event.dataTransfer?.files);
  };

  const removeFile = (key) => {
    setAuthFiles((prev) => prev.filter((file) => file.key !== key));
    setError(null);
  };

  const handleImport = async () => {
    setError(null);
    const validFiles = authFiles.filter((file) => !file.error);
    let sources;
    if (authFiles.length > 0) {
      if (validFiles.length === 0) {
        setError("No valid auth file selected");
        return;
      }
      sources = validFiles.map((file) => {
        const base = file.name.replace(/\.json$/i, "").trim();
        return { label: file.name, name: base && !base.startsWith(".") ? base : null, json: file.text };
      });
    } else {
      const text = authJson.trim();
      if (!text) return;
      try {
        parseProviderAuthJson(text);
      } catch (err) {
        setError(err.message);
        return;
      }
      sources = [{ label: "Pasted JSON", name: null, json: text }];
    }

    setImporting(true);
    const failures = [];
    const failedLabels = new Set();
    let imported = 0;
    try {
      for (let i = 0; i < sources.length; i += 1) {
        const source = sources[i];
        setProgress(sources.length > 1 ? { current: i + 1, total: sources.length } : null);
        try {
          const res = await fetch(`/api/oauth/${provider}/import-auth`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ json: source.json, ...(source.name ? { name: source.name } : {}) }),
          });
          const data = await res.json().catch(() => ({}));
          if (!res.ok) throw new Error(data.error || "Import failed");
          imported += 1;
        } catch (err) {
          failures.push(`${source.label}: ${err.message}`);
          failedLabels.add(source.label);
        }
      }

      if (imported > 0) {
        // Keep only the files that failed, so a retry imports just those.
        setAuthFiles((prev) => prev.filter((file) => failedLabels.has(file.name)));
        if (failedLabels.size === 0) setAuthJson("");
      }
      if (failures.length > 0) setError(failures.join(" · "));
      onResult?.({ imported, failed: failures.length });
    } finally {
      setImporting(false);
      setProgress(null);
    }
  };

  const validCount = authFiles.filter((file) => !file.error).length;

  return (
    <div className="flex flex-col gap-3">
      <p className="text-sm text-text-muted">{config.instructions}</p>

      <input
        ref={fileInputRef}
        type="file"
        accept=".json,application/json"
        multiple
        className="hidden"
        onChange={handleFileInputChange}
      />

      {authFiles.length === 0 ? (
        <>
          <div
            onDragOver={(e) => { e.preventDefault(); setDragActive(true); }}
            onDragLeave={() => setDragActive(false)}
            onDrop={handleDrop}
            className={`flex flex-col items-center gap-2 rounded-xl border border-dashed px-4 py-5 text-center transition-colors ${dragActive ? "border-primary bg-primary/10" : "border-border bg-sidebar/40"}`}
          >
            <Icon className="text-2xl text-text-muted">upload_file</Icon>
            <p className="text-sm text-text-muted">Drop auth JSON files here (one or more)</p>
            <Button type="button" size="sm" variant="secondary" icon="folder_open" onClick={openFilePicker}>
              Choose files
            </Button>
          </div>

          <div className="flex items-center gap-3">
            <div className="flex-1 h-px bg-border" />
            <span className="text-xs text-text-muted uppercase tracking-wider">or paste JSON</span>
            <div className="flex-1 h-px bg-border" />
          </div>

          <textarea
            value={authJson}
            onChange={(e) => setAuthJson(e.target.value)}
            placeholder={config.placeholder}
            spellCheck={false}
            aria-label="Provider auth JSON"
            className="h-36 w-full shrink-0 resize-y rounded-lg border border-border bg-transparent p-3 font-mono text-xs focus:border-primary focus:outline-none"
          />
        </>
      ) : (
        <div className="flex flex-col gap-2">
          {authFiles.map((file) => (
            <div
              key={file.key}
              className="flex items-start gap-2 rounded-lg border border-border bg-sidebar/40 px-3 py-2"
            >
              <Icon size={16} className={`mt-0.5 ${file.error ? "text-red-600" : "text-green-600"}`}>
                {file.error ? "error" : "check_circle"}
              </Icon>
              <div className="min-w-0 flex-1">
                <p className="truncate font-mono text-xs">{file.name}</p>
                {file.error && <p className="text-xs text-red-600">{file.error}</p>}
              </div>
              <button
                type="button"
                onClick={() => removeFile(file.key)}
                aria-label={`Remove ${file.name}`}
                className="text-text-muted transition-colors hover:text-text"
              >
                <Icon size={16}>close</Icon>
              </button>
            </div>
          ))}
          <div className="flex gap-2">
            <Button type="button" size="sm" variant="secondary" icon="add" onClick={openFilePicker}>
              Add more files
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={() => { setAuthFiles([]); setError(null); }}
            >
              Clear
            </Button>
          </div>
        </div>
      )}

      {error && <p className="text-sm text-red-600" role="alert">{error}</p>}

      <div className="flex gap-2">
        <Button
          type="button"
          onClick={handleImport}
          fullWidth
          disabled={
            importing
            || (authFiles.length === 0 && !authJson.trim())
            || (authFiles.length > 0 && validCount === 0)
          }
        >
          {importing
            ? progress
              ? `Importing ${progress.current}/${progress.total}…`
              : "Importing…"
            : validCount > 1
              ? `Import ${validCount} files`
              : "Import"}
        </Button>
        <Button type="button" onClick={onCancel} variant="ghost" fullWidth>Cancel</Button>
      </div>
    </div>
  );
}

AuthJsonImportPanel.propTypes = {
  provider: PropTypes.string.isRequired,
  config: PropTypes.shape({
    instructions: PropTypes.string.isRequired,
    placeholder: PropTypes.string.isRequired,
  }).isRequired,
  onResult: PropTypes.func,
  onCancel: PropTypes.func.isRequired,
};
