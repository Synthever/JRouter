"use client";

import { useState } from "react";
import Icon from "@/shared/components/Icon";
import ModelPickerList from "@/shared/components/ModelPickerList";
import { Toggle } from "@/shared/components";
import { useModelCatalog } from "@/shared/hooks/useModelCatalog";
import { API_KEY_ENDPOINTS, QUOTA_CYCLES } from "@/shared/constants/apiKeyPolicy.js";
import styles from "../endpoint.module.css";

// Section order and labels drive both the jump nav and the rendered sections, so
// the two can never drift apart.
export const CONFIGURE_SECTIONS = [
  { id: "general", label: "General" },
  { id: "quota", label: "Quota" },
  { id: "requests", label: "Requests" },
  { id: "limits", label: "Limits" },
  { id: "role", label: "Role" },
  { id: "models", label: "Models" },
  { id: "endpoints", label: "Endpoints" },
];

// Icon tile for each section card, keyed by section id.
export const SECTION_META = {
  general: { icon: "vpn_key", tone: "var(--brand-lavender)" },
  quota: { icon: "settings", tone: "var(--brand-peach)" },
  requests: { icon: "monitoring", tone: "var(--brand-ochre)" },
  limits: { icon: "lock", tone: "var(--brand-mint)" },
  role: { icon: "shield", tone: "var(--brand-pink)" },
  models: { icon: "layers", tone: "var(--brand-lavender)" },
  endpoints: { icon: "api", tone: "var(--brand-peach)" },
};

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function shortDate(value) {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "—";
  return `${MONTHS[date.getUTCMonth()]} ${date.getUTCDate()}`;
}

function compactNumber(value) {
  const n = Number(value || 0);
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e3) return `${(n / 1e3).toFixed(1)}K`;
  return n.toLocaleString("en-US");
}

function costLabel(value) {
  const n = Number(value || 0);
  const options = n >= 1000 ? { maximumFractionDigits: 0 } : { minimumFractionDigits: 2, maximumFractionDigits: 2 };
  return `$${n.toLocaleString("en-US", options)}`;
}

export function SettingsSection({ id, title, hint, children }) {
  const meta = SECTION_META[id] || {};
  return (
    <section id={id} className={styles.dialogSection}>
      <header className={styles.sectionHead}>
        <span className={styles.sectionTile} style={{ background: meta.tone }} aria-hidden="true">
          <Icon className="text-[18px]">{meta.icon}</Icon>
        </span>
        <div className={styles.sectionCopy}>
          <h3 className={styles.sectionTitle}>{title}</h3>
          {hint && <p className={styles.sectionHint}>{hint}</p>}
        </div>
      </header>
      {children}
    </section>
  );
}

function Field({ id, label, hint, required, group = false, children }) {
  const hintId = hint ? `${id}-hint` : undefined;
  const labelText = (
    <>
      {label}
      {required && <i className={styles.fieldRequired}>*</i>}
    </>
  );
  return (
    <div className={styles.fieldGroup}>
      {group ? (
        <span className={styles.fieldLabel}>{labelText}</span>
      ) : (
        <label className={styles.fieldLabel} htmlFor={id}>{labelText}</label>
      )}
      {children(hintId)}
      {hint && <p id={hintId} className={styles.fieldHint}>{hint}</p>}
    </div>
  );
}

function TextField({ id, label, hint, required, type = "text", value, onChange, ...props }) {
  return (
    <Field id={id} label={label} hint={hint} required={required}>
      {(hintId) => (
        <input
          id={id}
          type={type}
          className={styles.fieldInput}
          value={value}
          onChange={onChange}
          aria-describedby={hintId}
          {...props}
        />
      )}
    </Field>
  );
}

export function GeneralSection({ form, onChange, keyInfo }) {
  return (
    <SettingsSection id="general" title="General information">
      <TextField id="key-name" label="Key name" required value={form.name} onChange={(event) => onChange("name", event.target.value)} maxLength={120} autoComplete="off" />
      <TextField id="key-description" label="Description" value={form.description} onChange={(event) => onChange("description", event.target.value)} placeholder="Internal description (optional)" maxLength={500} autoComplete="off" />
      <div className={styles.mini}>
        <div className={styles.miniCard} style={{ background: "var(--brand-lavender)" }}>
          <span>Tokens this period</span>
          <b>{compactNumber(keyInfo?.quotaTokens)}</b>
        </div>
        <div className={styles.miniCard} style={{ background: "var(--brand-peach)" }}>
          <span>Cost this period</span>
          <b>{costLabel(keyInfo?.quotaCost)}</b>
        </div>
        <div className={`${styles.miniCard} ${styles.miniCardPlain}`}>
          <span>Created</span>
          <b>{shortDate(keyInfo?.createdAt)}</b>
          <small>{keyInfo?.lastUsedAt ? `Last used ${shortDate(keyInfo.lastUsedAt)}` : "Never used"}</small>
        </div>
      </div>
    </SettingsSection>
  );
}

const KEY_ROLE_OPTIONS = [
  { value: "owner", label: "Owner", hint: "Everything: combos, provider models and custom model-ids." },
  { value: "user", label: "User", hint: "Only published Custom Model-IDs. Provider models and private combos are refused." },
];

export function KeyRoleSection({ value, onChange }) {
  return (
    <SettingsSection id="role" title="Key role" hint="Owner keys keep full access. User keys can call published Custom Model-IDs only.">
      <div className={styles.choiceGrid} role="radiogroup" aria-label="Key role">
        {KEY_ROLE_OPTIONS.map((option) => (
          <label key={option.value} className={styles.optionCard}>
            <input
              type="radio"
              name="key-role"
              value={option.value}
              checked={value === option.value}
              onChange={() => onChange(option.value)}
            />
            <span>
              <span className={styles.optionTitle}>{option.label}</span>
              <span className={styles.optionHint}>{option.hint}</span>
            </span>
          </label>
        ))}
      </div>
    </SettingsSection>
  );
}

export function QuotaSettings({ form, onChange }) {
  return (
    <SettingsSection id="quota" title="Quota & limits" hint="Counters reset at UTC calendar boundaries. Lifetime usage never resets automatically.">
      <div className={styles.fieldGrid}>
        <TextField id="key-max-tokens" label="Max tokens quota" value={form.maxTokensQuota} onChange={(event) => onChange("maxTokensQuota", event.target.value)} inputMode="numeric" placeholder="Unlimited" hint="Leave empty for unlimited tokens." autoComplete="off" />
        <TextField id="key-max-cost" label="Max cost (USD)" value={form.maxCostUsd} onChange={(event) => onChange("maxCostUsd", event.target.value)} inputMode="decimal" placeholder="Unlimited" hint="Leave empty for unlimited cost. Cost quotas require model pricing." autoComplete="off" />
      </div>
      <Field id="key-quota-cycle" label="Quota reset cycle" group>
        {() => (
          <div className={`${styles.filterGroup} ${styles.seg}`} role="group" aria-label="Quota reset cycle">
            {QUOTA_CYCLES.map((cycle) => (
              <button
                key={cycle}
                type="button"
                className={styles.filterPill}
                aria-pressed={form.quotaResetCycle === cycle}
                onClick={() => onChange("quotaResetCycle", cycle)}
              >
                {cycle === "lifetime" ? "Lifetime" : cycle[0].toUpperCase() + cycle.slice(1)}
              </button>
            ))}
          </div>
        )}
      </Field>
    </SettingsSection>
  );
}

export function RequestSettings({ form, onChange }) {
  return (
    <SettingsSection id="requests" title="Request & multiplier controls">
      <div className={styles.fieldGrid}>
        <TextField id="key-token-multiplier" label="Token / billing multiplier" required value={form.tokenMultiplier} onChange={(event) => onChange("tokenMultiplier", event.target.value)} inputMode="decimal" placeholder="1" hint="1.5 records 1.5x token and cost usage. Provider token counts stay unchanged." autoComplete="off" />
        <TextField id="key-max-output" label="Max output tokens / request" value={form.maxOutputTokens} onChange={(event) => onChange("maxOutputTokens", event.target.value)} inputMode="numeric" placeholder="e.g. 4096" hint="Caps output tokens. Requests above this maximum are rejected." autoComplete="off" />
      </div>
    </SettingsSection>
  );
}

export function RateLimitSettings({ form, onChange }) {
  return (
    <SettingsSection id="limits" title="Rate limiting & expiration">
      <div className={styles.fieldGrid}>
        <TextField id="key-rpm" label="Rate limit (RPM)" value={form.rateLimitRpm} onChange={(event) => onChange("rateLimitRpm", event.target.value)} inputMode="numeric" placeholder="Unlimited" hint="Maximum requests per rolling minute. Empty means unlimited." autoComplete="off" />
        <TextField id="key-tpm" label="Rate limit (TPM)" value={form.rateLimitTpm} onChange={(event) => onChange("rateLimitTpm", event.target.value)} inputMode="numeric" placeholder="Unlimited" hint="Maximum raw tokens per rolling minute. Empty means unlimited." autoComplete="off" />
      </div>
      <TextField id="key-expiration" label="Expiration date" type="datetime-local" value={form.expiresAt} onChange={(event) => onChange("expiresAt", event.target.value)} hint="Your local timezone. Leave empty for no expiration." />
    </SettingsSection>
  );
}

function ModelRestrictionPicker({ title, values, onChange, activeProviders, modelAliases, hint }) {
  const [open, setOpen] = useState(false);
  const { visibleGroups, filteredCombos, searchQuery, setSearchQuery } = useModelCatalog({ isOpen: open, activeProviders, modelAliases, addedModelValues: values });
  function toggle(value) { onChange(values.includes(value) ? values.filter((item) => item !== value) : [...values, value]); }
  return (
    <div className={styles.modelsBlock}>
      <div className={styles.modelsHead}>
        <div>
          <span className={styles.modelsTitle}>{title}</span>
          <p className={styles.fieldHint}>{hint}</p>
        </div>
        <button type="button" className={styles.pickerToggle} onClick={() => setOpen(!open)} aria-expanded={open}>
          <Icon className="text-[16px]">{open ? "close" : "add"}</Icon>
          {open ? "Close picker" : "Choose models"}
        </button>
      </div>
      {values.length > 0 && <div className={styles.modelsTags}>
        {values.map((value) => (
          <button key={value} type="button" className={styles.modelTag} onClick={() => toggle(value)} aria-label={`Remove ${value} from ${title.toLowerCase()}`}>
            <span className={styles.modelTagLabel}>{value}</span>
            <span className={styles.modelTagIcon}><Icon className="text-[13px]">close</Icon></span>
          </button>
        ))}
      </div>}
      {open && <div className={styles.pickerPanel}>
        <ModelPickerList
          variant="rail"
          searchQuery={searchQuery}
          onSearchChange={setSearchQuery}
          combos={filteredCombos}
          groups={visibleGroups}
          addedModelValues={values}
          onSelect={(model) => { if (!model.isPlaceholder) toggle(model.value || model.name); }}
        />
      </div>}
    </div>
  );
}

export function ModelRestrictions({ form, onChange, activeProviders, modelAliases }) {
  return (
    <SettingsSection id="models" title="Model restrictions" hint="Blocked models override allowed models, including resolved aliases and combo members.">
      <ModelRestrictionPicker title="Allowed models" values={form.allowedModels} onChange={(values) => onChange("allowedModels", values)} activeProviders={activeProviders} modelAliases={modelAliases} hint="Leave empty to allow all models." />
      <ModelRestrictionPicker title="Blocked models" values={form.blockedModels} onChange={(values) => onChange("blockedModels", values)} activeProviders={activeProviders} modelAliases={modelAliases} hint="Leave empty to block no models." />
    </SettingsSection>
  );
}

export function EndpointPermissions({ values, onChange }) {
  const noneSelected = values.length === 0;
  return (
    <SettingsSection id="endpoints" title="Allowed endpoints / modalities" hint="Only endpoint families supported by JRouter are listed. Clearing every permission denies all inference requests.">
      <div className={styles.epList}>
        {API_KEY_ENDPOINTS.map(({ value, label, hint }) => (
          <div key={value} className={styles.epRow}>
            <div className={styles.epCopy}>
              <b>{label}</b>
              <span className={styles.epHint}>{hint}</span>
            </div>
            <Toggle
              size="sm"
              aria-label={`Allow ${label}`}
              checked={values.includes(value)}
              onChange={(checked) => onChange(checked ? [...values, value] : values.filter((item) => item !== value))}
            />
          </div>
        ))}
      </div>
      <p className={styles.endpointWarning} role="status">{noneSelected ? "No endpoint is allowed. This key will reject every inference request." : ""}</p>
    </SettingsSection>
  );
}
