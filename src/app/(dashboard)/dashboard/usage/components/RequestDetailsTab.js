"use client";
import Icon from "@/shared/components/Icon";

import { useState, useEffect, useCallback, useRef } from "react";
import { ArrowUpRight, ArrowDownLeft } from "lucide-react";
import Button from "@/shared/components/Button";
import Drawer from "@/shared/components/Drawer";
import Pagination from "@/shared/components/Pagination";
import Input from "@/shared/components/Input";
import StatusBadge from "@/shared/components/StatusBadge";
import UsageMenu from "./UsageMenu";
import { cn } from "@/shared/utils/cn";
import { fmtTokens } from "../../components/KpiBentoGrid";
import dash from "../../components/LatestRequestsTable.module.css";
import { AI_PROVIDERS, getProviderByAlias, ANTHROPIC_COMPATIBLE_PREFIX, CUSTOM_EMBEDDING_PREFIX, OPENAI_COMPATIBLE_PREFIX } from "@/shared/constants/providers";
import styles from "../usage.module.css";

let providerNameCache = null;
let providerNodesCache = null;

async function fetchProviderNames() {
  if (providerNameCache && providerNodesCache) {
    return { providerNameCache, providerNodesCache };
  }

  const nodesRes = await fetch("/api/provider-nodes");
  const nodesData = await nodesRes.json();
  const nodes = nodesData.nodes || [];
  providerNodesCache = {};

  for (const node of nodes) {
    providerNodesCache[node.id] = node.name;
  }

  providerNameCache = {
    ...AI_PROVIDERS,
    ...providerNodesCache
  };

  return { providerNameCache, providerNodesCache };
}

function getProviderName(providerId, cache) {
  if (!providerId) return providerId;
  if (!cache) return providerId;

  const cached = cache[providerId];

  if (typeof cached === 'string') {
    return cached;
  }

  if (cached?.name) {
    return cached.name;
  }

  const providerConfig = getProviderByAlias(providerId) || AI_PROVIDERS[providerId];
  if (providerConfig?.name) return providerConfig.name;
  // A compatible node that was deleted keeps its generated id in historical rows;
  // never show that uuid as a provider name.
  if ([OPENAI_COMPATIBLE_PREFIX, ANTHROPIC_COMPATIBLE_PREFIX, CUSTOM_EMBEDDING_PREFIX].some((prefix) => providerId.startsWith(prefix))) {
    return "Custom provider";
  }
  return providerId;
}

function CollapsibleSection({ title, children, defaultOpen = false, icon = null }) {
  const [isOpen, setIsOpen] = useState(defaultOpen);

  return (
    <div className={styles.collapsible}>
      <button
        type="button"
        onClick={() => setIsOpen(!isOpen)}
        aria-expanded={isOpen}
        className={styles.collapsibleToggle}
      >
        <span className="flex min-w-0 items-center gap-2">
          {icon && <Icon className="shrink-0 text-[16px] text-[var(--text-2)]">{icon}</Icon>}
          <span className={`${styles.collapsibleLabel} truncate`}>{title}</span>
        </span>
        <Icon
          className={cn(
            styles.collapsibleChevron,
            "text-[18px]",
            isOpen && styles.collapsibleChevronOpen
          )}
        >
          chevron_right
        </Icon>
      </button>

      {isOpen && <div className={styles.collapsibleBody}>{children}</div>}
    </div>
  );
}

function getCachedTokens(tokens) {
  return tokens?.cached_tokens || tokens?.cache_read_input_tokens || 0;
}
function getCacheCreationTokens(tokens) {
  return tokens?.cache_creation_input_tokens || 0;
}

function getInputTokens(tokens) {
  const prompt = tokens?.prompt_tokens || tokens?.input_tokens || 0;
  // Canonical storage keeps prompt cache-inclusive. Legacy Claude rows may have
  // stored prompt cache-exclusive; fall back to cache when it's larger so old
  // rows don't under-report input.
  const cache = getCachedTokens(tokens);
  return prompt < cache ? cache : prompt;
}

function isSuccessStatus(status) {
  const s = String(status || "").toLowerCase();
  return s === "success" || s === "ok" || s === "200";
}

// Status text as the dashboard table shows it (OK / Partial / error code).
function statusLabel(status) {
  const s = String(status || "").toLowerCase();
  if (s === "ok" || s === "success" || s === "200") return "OK";
  if (s === "partial" || s.startsWith("3") || s.includes("stream")) return "Partial";
  return s.startsWith("4") || s.startsWith("5") ? s : "Error";
}

// Same presentation helpers as the dashboard's Latest requests panel
// (components/LatestRequestsTable.js) so both tables read identically.
function timeAgo(timestamp) {
  if (!timestamp) return "just now";
  const diff = Math.floor((Date.now() - new Date(timestamp)) / 1000);
  if (diff < 10) return "just now";
  if (diff < 60) return `${diff}s ago`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

function formatDuration(ms) {
  return ms >= 1000 ? `${(ms / 1000).toFixed(2)}s` : `${Math.round(ms)}ms`;
}

function renderStatusBadge(status) {
  const s = String(status || "ok").toLowerCase();
  if (s === "ok" || s === "success" || s === "200") {
    return (
      <StatusBadge variant="success" className={cn(dash.statusBadge, dash.success)}>
        OK
      </StatusBadge>
    );
  }
  if (s === "partial" || s.startsWith("3") || s.includes("stream")) {
    return (
      <StatusBadge variant="warning" className={cn(dash.statusBadge, dash.warning)}>
        Partial
      </StatusBadge>
    );
  }
  return (
    <StatusBadge variant="error" className={dash.statusBadge}>
      {s.startsWith("4") || s.startsWith("5") ? s : "Error"}
    </StatusBadge>
  );
}

// Detail rows carry metadata only; payload fields exist only when the request
// was recorded with observability on, and the API redacts them for the UI.
function payloadText(value) {
  if (value === undefined || value === null) return "[Not recorded]";
  if (typeof value === "object" && value.redacted === true) return "[Redacted]";
  return typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

export default function RequestDetailsTab() {
  const [details, setDetails] = useState([]);
  const [pagination, setPagination] = useState({
    page: 1,
    pageSize: 20,
    totalItems: 0,
    totalPages: 0
  });
  const [loading, setLoading] = useState(false);
  const [selectedDetail, setSelectedDetail] = useState(null);
  const [isDrawerOpen, setIsDrawerOpen] = useState(false);
  const [providers, setProviders] = useState([]);
  const [providerNameCache, setProviderNameCache] = useState(null);
  const requestSeq = useRef(0);
  const [filters, setFilters] = useState({
    provider: "",
    startDate: "",
    endDate: ""
  });

  const fetchProviders = useCallback(async () => {
    try {
      const res = await fetch("/api/usage/providers");
      const data = await res.json();
      setProviders(data.providers || []);

      const cache = await fetchProviderNames();
      setProviderNameCache(cache.providerNameCache);
    } catch (error) {
      console.error("Failed to fetch providers:", error);
    }
  }, []);

  const fetchDetails = useCallback(async () => {
    const seq = ++requestSeq.current;
    setLoading(true);
    try {
      const params = new URLSearchParams({
        page: pagination.page.toString(),
        pageSize: pagination.pageSize.toString()
      });
      if (filters.provider) params.append("provider", filters.provider);
      if (filters.startDate) params.append("startDate", filters.startDate);
      if (filters.endDate) params.append("endDate", filters.endDate);

      const res = await fetch(`/api/usage/request-details?${params}`);
      const data = await res.json();
      // Fast filter typing fires overlapping requests; only the newest answer
      // may write the table, or stale rows land under the current filters.
      if (seq !== requestSeq.current) return;

      setDetails(data.details || []);
      setPagination(prev => ({ ...prev, ...data.pagination }));
    } catch (error) {
      console.error("Failed to fetch request details:", error);
    } finally {
      if (seq === requestSeq.current) setLoading(false);
    }
  }, [pagination.page, pagination.pageSize, filters]);

  useEffect(() => {
    fetchProviders();
  }, [fetchProviders]);

  useEffect(() => {
    fetchDetails();
  }, [fetchDetails]);

  const handleViewDetail = (detail) => {
    setSelectedDetail(detail);
    setIsDrawerOpen(true);
  };

  const handlePageChange = (newPage) => {
    setPagination(prev => ({ ...prev, page: newPage }));
  };

  const handlePageSizeChange = (newPageSize) => {
    setPagination(prev => ({ ...prev, pageSize: newPageSize, page: 1 }));
  };

  const handleClearFilters = () => {
    setFilters({ provider: "", startDate: "", endDate: "" });
    setPagination(prev => ({ ...prev, page: 1 }));
  };

  // A filter change must go back to page 1: keeping the old page number while
  // the result set shrinks lands past the last page and renders an empty table.
  const updateFilters = (patch) => {
    setFilters(prev => ({ ...prev, ...patch }));
    setPagination(prev => ({ ...prev, page: 1 }));
  };

  const formatLatency = (value) => (value === null || value === undefined ? "—" : `${value}ms`);

  const hasFilters = !!(filters.provider || filters.startDate || filters.endDate);

  // TTFT bar scale, same rule as the dashboard panel: relative to the longest
  // TTFT in the rows currently shown.
  const maxTtft = Math.max(1, ...details.map((d) => d.latency?.ttft || 0));

  const providerOptions = [
    { value: "", label: "All Providers" },
    ...providers.map((provider) => ({ value: provider.id, label: provider.name })),
  ];

  return (
    <div className={styles.page}>
      <section className={`${styles.section}`} aria-labelledby="usage-filters-heading">
        <div className={styles.sectionHeader}>
          <h2 id="usage-filters-heading" className={styles.sectionTitle}>
            <Icon className={styles.sectionIcon}>search</Icon>
            Filters
          </h2>
          <Button
            variant="ghost"
            onClick={handleClearFilters}
            disabled={!hasFilters}
          >
            Clear filters
          </Button>
        </div>
        <div className="grid min-w-0 grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
          <div className="flex min-w-0 flex-col gap-1.5">
            <span className="text-sm font-medium text-[var(--text)]">Provider</span>
            <UsageMenu
              options={providerOptions}
              value={filters.provider}
              onChange={(value) => updateFilters({ provider: value })}
              ariaLabel="Filter by provider"
            />
          </div>

          <Input
            id="start-date-filter"
            type="datetime-local"
            label="Start Date"
            value={filters.startDate}
            onChange={(e) => updateFilters({ startDate: e.target.value })}
          />

          <Input
            id="end-date-filter"
            type="datetime-local"
            label="End Date"
            value={filters.endDate}
            onChange={(e) => updateFilters({ endDate: e.target.value })}
          />
        </div>
      </section>

      <section className={`${styles.section}`} aria-labelledby="usage-history-heading">
        <div className={styles.sectionHeader}>
          <div className="min-w-0">
            <h2 id="usage-history-heading" className={styles.sectionTitle}>
              <Icon className={styles.sectionIcon}>history</Icon>
              Request history
              <small>
                {pagination.totalItems
                  ? `${pagination.totalItems.toLocaleString()} recorded`
                  : "No requests"}
              </small>
            </h2>
            <p className={styles.sectionDescription}>
              Per-request tokens, latency and payloads · select a row for details
            </p>
          </div>
        </div>

        <div className={dash.tableScroll} role="region" aria-label="Request history table" tabIndex={0}>
          <table className={dash.table} aria-labelledby="usage-history-heading">
            <thead>
              <tr>
                <th scope="col" className="py-2.5 px-3 font-medium">Status</th>
                <th scope="col" className="py-2.5 px-3 font-medium">Model</th>
                <th scope="col" className="py-2.5 px-3 font-medium">Provider</th>
                <th scope="col" className="py-2.5 px-3 font-medium text-right">Tokens In / Out</th>
                <th scope="col" className="py-2.5 px-3 font-medium text-right">TTFT (ms)</th>
                <th scope="col" className="py-2.5 px-3 font-medium text-right">Latency (ms)</th>
                <th scope="col" className="py-2.5 px-3 font-medium text-right">Timestamp</th>
              </tr>
            </thead>
            <tbody>
              {loading ? (
                <tr>
                  <td colSpan={7} className={dash.empty}>Loading request details…</td>
                </tr>
              ) : details.length === 0 ? (
                <tr>
                  <td colSpan={7} className={dash.empty}>No request details found</td>
                </tr>
              ) : (
                details.map((detail, index) => {
                  const inputTokens = getInputTokens(detail.tokens);
                  const outputTokens = detail.tokens?.completion_tokens || 0;
                  const ttft = detail.latency?.ttft || 0;
                  const total = detail.latency?.total || 0;

                  return (
                    <tr
                      key={`${detail.id}-${index}`}
                      data-clickable="true"
                      tabIndex={0}
                      title="Open request details"
                      onClick={() => handleViewDetail(detail)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          handleViewDetail(detail);
                        }
                      }}
                    >
                      {/* Status */}
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        {renderStatusBadge(detail.status)}
                      </td>

                      {/* Model */}
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        <span className={dash.model} title={detail.model}>
                          {detail.model || "default"}
                        </span>
                      </td>

                      {/* Provider */}
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        <span className={dash.providerBadge}>
                          {getProviderName(detail.provider, providerNameCache) || "gateway"}
                        </span>
                      </td>

                      {/* Tokens */}
                      <td className="py-2.5 px-3 whitespace-nowrap text-right">
                        <div className="inline-flex items-center gap-2 text-[var(--text-2)]">
                          <span className="text-[var(--text-3)] flex items-center u-tnum">
                            <ArrowUpRight className="size-3 text-[var(--text-3)]" />
                            {fmtTokens(inputTokens)}
                          </span>
                          <span className="text-[var(--text-3)]">·</span>
                          <span className="text-[var(--pos)] flex items-center u-tnum">
                            <ArrowDownLeft className="size-3 text-[var(--pos)]" />
                            {fmtTokens(outputTokens)}
                          </span>
                        </div>
                      </td>

                      {/* TTFT */}
                      <td className="py-2.5 px-3 whitespace-nowrap text-right">
                        {ttft > 0 ? (
                          <div className={dash.timing} title="Bar scaled to the longest TTFT in this view">
                            <span className={dash.ttftTrack} aria-hidden="true">
                              <i className={dash.ttftFill} style={{ width: `${(ttft / maxTtft) * 100}%` }} />
                            </span>
                            <span className="text-[var(--text-3)] u-tnum">{Math.round(ttft)}ms</span>
                          </div>
                        ) : (
                          <span className="text-[var(--text-3)] u-tnum">—</span>
                        )}
                      </td>

                      {/* Latency */}
                      <td className="py-2.5 px-3 whitespace-nowrap text-right text-[var(--text)] font-medium u-tnum">
                        {total > 0 ? formatDuration(total) : "—"}
                      </td>

                      {/* Timestamp */}
                      <td className="py-2.5 px-3 whitespace-nowrap text-right text-[var(--text-3)] text-[11px] u-tnum">
                        <span title={new Date(detail.timestamp).toLocaleString()}>
                          {timeAgo(detail.timestamp)}
                        </span>
                      </td>
                    </tr>
                  );
                })
              )}
            </tbody>
          </table>
        </div>

        {!loading && details.length > 0 && (
          <Pagination
            currentPage={pagination.page}
            pageSize={pagination.pageSize}
            totalItems={pagination.totalItems}
            onPageChange={handlePageChange}
            onPageSizeChange={handlePageSizeChange}
          />
        )}
      </section>

      <Drawer
        isOpen={isDrawerOpen}
        onClose={() => setIsDrawerOpen(false)}
        title="Request Details"
        width="lg"
      >
        {selectedDetail && (
          <div className="flex flex-col gap-5">
            <dl className={styles.detailGrid}>
              <div>
                <dt>ID</dt>
                <dd className="font-mono">{selectedDetail.id}</dd>
              </div>
              <div>
                <dt>Timestamp</dt>
                <dd>{new Date(selectedDetail.timestamp).toLocaleString()}</dd>
              </div>
              <div>
                <dt>Provider</dt>
                <dd>{getProviderName(selectedDetail.provider, providerNameCache)}</dd>
              </div>
              <div>
                <dt>Model</dt>
                <dd className="font-mono">{selectedDetail.model}</dd>
              </div>
              <div>
                <dt>Status</dt>
                <dd>
                  <StatusBadge variant={isSuccessStatus(selectedDetail.status) ? "success" : "error"}>
                    {statusLabel(selectedDetail.status)}
                  </StatusBadge>
                </dd>
              </div>
              <div>
                <dt>Latency</dt>
                <dd className="font-mono">
                  TTFT {formatLatency(selectedDetail.latency?.ttft)} · Total {formatLatency(selectedDetail.latency?.total)}
                </dd>
              </div>
              <div>
                <dt>Input Tokens</dt>
                <dd className="font-mono u-tnum">{getInputTokens(selectedDetail.tokens).toLocaleString()}</dd>
              </div>
              <div>
                <dt>Output Tokens</dt>
                <dd className="font-mono u-tnum">
                  {selectedDetail.tokens?.completion_tokens?.toLocaleString() || 0}
                </dd>
              </div>
              {getCachedTokens(selectedDetail.tokens) > 0 && (
                <div>
                  <dt>Cached Tokens</dt>
                  <dd className="font-mono u-tnum">
                    {getCachedTokens(selectedDetail.tokens).toLocaleString()}
                  </dd>
                </div>
              )}
              {getCacheCreationTokens(selectedDetail.tokens) > 0 && (
                <div>
                  <dt>Cache Creation</dt>
                  <dd className="font-mono u-tnum">
                    {getCacheCreationTokens(selectedDetail.tokens).toLocaleString()}
                  </dd>
                </div>
              )}
            </dl>

            {selectedDetail.pxpipe && (
              <div className={`${styles.section}`}>
                <div className={styles.sectionHeader}>
                  <h3 className={styles.sectionTitle}>
                    <Icon className={styles.sectionIcon}>image</Icon>
                    PXPIPE
                  </h3>
                  <StatusBadge variant={selectedDetail.pxpipe.applied ? "success" : "warning"}>
                    {selectedDetail.pxpipe.applied ? "Activated" : "Skipped"}
                  </StatusBadge>
                </div>
                {selectedDetail.pxpipe.applied ? (
                  <div className="grid min-w-0 grid-cols-2 gap-3 sm:grid-cols-4">
                    <div>
                      <span className={`${styles.fieldLabel} block`}>Original (est.)</span>
                      <span className="font-mono u-tnum">{(selectedDetail.pxpipe.tokensBeforeEst || 0).toLocaleString()}</span>
                    </div>
                    <div>
                      <span className={`${styles.fieldLabel} block`}>Compressed (est.)</span>
                      <span className="font-mono u-tnum">{(selectedDetail.pxpipe.tokensAfterEst || 0).toLocaleString()}</span>
                    </div>
                    <div>
                      <span className={`${styles.fieldLabel} block`}>Saved</span>
                      <span className="font-mono u-tnum text-[var(--pos)]">{selectedDetail.pxpipe.savedPct || 0}%</span>
                    </div>
                    <div>
                      <span className={`${styles.fieldLabel} block`}>Images</span>
                      <span className="font-mono u-tnum">
                        {selectedDetail.pxpipe.imageCount || 0} ({selectedDetail.pxpipe.durationMs || 0}ms)
                      </span>
                    </div>
                  </div>
                ) : (
                  <p className={styles.description}>
                    Reason: <span className="font-mono">{selectedDetail.pxpipe.reason}</span>
                    {selectedDetail.pxpipe.detail ? ` — ${selectedDetail.pxpipe.detail}` : ""}
                  </p>
                )}
              </div>
            )}

            <div className="flex flex-col gap-3">
              <CollapsibleSection title="1. Client Request (Input)" defaultOpen={true} icon="input">
                <pre className={styles.codeBlock}>
                  {payloadText(selectedDetail.request)}
                </pre>
              </CollapsibleSection>

              {selectedDetail.providerRequest && (
                <CollapsibleSection title="2. Provider Request (Translated)" icon="translate">
                  <pre className={styles.codeBlock}>
                    {payloadText(selectedDetail.providerRequest)}
                  </pre>
                </CollapsibleSection>
              )}

              {selectedDetail.providerResponse && (
                <CollapsibleSection title="3. Provider Response (Raw)" icon="data_object">
                  <pre className={styles.codeBlock}>
                    {payloadText(selectedDetail.providerResponse)}
                  </pre>
                </CollapsibleSection>
              )}

              <CollapsibleSection title="4. Client Response (Final)" defaultOpen={true} icon="output">
                {selectedDetail.response?.thinking && (
                  <div className="mb-4">
                    <h4 className={styles.fieldLabel}>Thinking Process</h4>
                    <pre className={styles.codeBlock}>{selectedDetail.response.thinking}</pre>
                  </div>
                )}

                <h4 className={styles.fieldLabel}>Content</h4>
                <pre className={styles.codeBlock}>
                  {selectedDetail.response === undefined
                    ? "[Not recorded]"
                    : selectedDetail.response?.redacted
                      ? "[Redacted]"
                      : selectedDetail.response?.content || "[No content]"}
                </pre>
              </CollapsibleSection>
            </div>
          </div>
        )}
      </Drawer>
    </div>
  );
}
