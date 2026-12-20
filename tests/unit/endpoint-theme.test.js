// Contract for the Endpoint & key surface. The page follows the Claude reference
// layout (docs/templates/endpoint/main.html): page intro, a wide API-keys column
// and a sticky endpoint rail. These assertions lock the structure and the
// behaviours that must survive the redesign.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
const endpointPath = "src/app/(dashboard)/dashboard/endpoint";
const pageSource = () => read(`${endpointPath}/EndpointPageClient.js`);
const pageCss = () => read(`${endpointPath}/endpoint.module.css`);

describe("endpoint dashboard surface", () => {
  it("shares the overview background with endpoint, providers, combos, and usage only", () => {
    const layout = read("src/shared/components/layouts/DashboardLayout.js");
    const pages = new Function(`return ${layout.match(/const GRID_BACKGROUND_PAGES = (\[[\s\S]*?\]);/)[1]};`)();
    const predicate = layout.match(/const hasGridBackground = (.+);/)?.[1];
    expect(predicate).toBeDefined();
    const backgroundClass = new Function(
      "pathname",
      "GRID_BACKGROUND_PAGES",
      `return (${predicate}) ? "dashboard-grid-bg" : "";`
    );

    for (const pathname of ["/dashboard", "/dashboard/endpoint", "/dashboard/providers", "/dashboard/combos", "/dashboard/usage"]) {
      expect(backgroundClass(pathname, pages)).toBe("dashboard-grid-bg");
    }
    for (const pathname of ["/dashboard/providers/kiro", "/dashboard/combos/detail", "/dashboard/usage/detail", "/dashboard/basic-chat"]) {
      expect(backgroundClass(pathname, pages)).toBe("");
    }
  });

  it("renders the reference layout: intro, keys column and endpoint rail", () => {
    const source = pageSource();
    expect(source).toContain("dashboard-surface ${styles.page}");
    expect(source).toContain("<h1 className={styles.title}>Endpoint &amp; key</h1>");
    expect(source).not.toContain("EndpointStats");
    expect(source).toContain("<div className={styles.layout}>");
    expect(source).toContain("${styles.keysPanel}");
    expect(source).toContain("${styles.endpointRail}");
    expect(source).not.toContain("ui-card");
    expect(source).not.toContain("styles.header");
  });

  it("keeps the require-key switch, name filter and copyable endpoints", () => {
    const source = pageSource();
    expect(source).toContain('aria-label="Require API key"');
    expect(source).toContain('placeholder="Filter keys by name"');
    expect(source).toContain('aria-label="Copy curl command"');
    expect(source).toContain('onClick={() => copy(curlSnippet, "curl")}');
  });

  it("filters keys by status and role alongside the name search", () => {
    const source = pageSource();
    expect(source).toContain('aria-label="Filter keys by status"');
    expect(source).toContain('aria-label="Filter keys by role"');
    expect(source).toContain('{ value: "active", label: "Active" }');
    expect(source).toContain('{ value: "disabled", label: "Disabled" }');
    expect(source).toContain('{ value: "owner", label: "Owner" }');
    expect(source).toContain('{ value: "user", label: "User" }');
    expect(source).toContain('if (keyStatusFilter === "active" && paused) return false;');
    expect(source).toContain('if (keyStatusFilter === "disabled" && !paused) return false;');
    expect(source).toContain('if (keyRoleFilter === "owner" && key.role !== "owner") return false;');
    expect(source).toContain('if (keyRoleFilter === "user" && key.role === "owner") return false;');
  });

  it("renders server-masked keys and fetches credentials only for Copy", () => {
    const source = pageSource();
    expect(source).toContain("/api/keys?view=settings");
    expect(source).toContain("{key.keyPrefix}");
    expect(source).toContain("/api/keys/${keyId}/secret");
    expect(source).not.toContain("visibleKeys");
  });

  it("matches the reference scale and two-column layout in CSS", () => {
    const css = pageCss();
    expect(css).toMatch(/\.title\s*\{[^}]*font-size: clamp\(26px, 3vw, 34px\);/s);
    expect(css).toMatch(/\.sub\s*\{[^}]*color: var\(--text-3\);[^}]*font-size: 13px;/s);
    expect(css).toMatch(/\.layout\s*\{[^}]*grid-template-columns: 400px minmax\(0, 1fr\);[^}]*grid-template-areas: "endpoint keys";/s);
    expect(css).toMatch(/\.panel\s*\{[^}]*padding: 22px;[^}]*border-radius: 16px;/s);
    expect(css).toMatch(/\.endpointRail\s*\{[^}]*position: sticky;[^}]*top: -16px;/s);
    expect(css).not.toMatch(/backdrop-filter|#131315|linear-gradient/);
  });

  it("uses the redesigned pill surface language", () => {
    const css = pageCss();
    expect(css).toMatch(/\.page \.cta\s*\{[^}]*height: 40px;[^}]*border-radius: 999px;/s);
    expect(css).toMatch(/\.page \.ctaSm\s*\{[^}]*height: 32px;[^}]*border-radius: 999px;/s);
    expect(css).toMatch(/\.filter\s*\{[^}]*height: 38px;[^}]*border-radius: 999px;[^}]*background: var\(--surface-card\);/s);
    expect(css).toMatch(/\.filterPill\s*\{[^}]*min-height: 30px;[^}]*font-size: 12px;/s);
    expect(css).toMatch(/\.filterPill\[aria-pressed="true"\]\s*\{[^}]*background: var\(--text\);[^}]*color: var\(--bg\);[^}]*font-weight: 600;/s);
    expect(css).toMatch(/\.requireRow\s*\{[^}]*padding: 14px 16px;[^}]*border-radius: 12px;[^}]*background: var\(--bg\);/s);
    expect(css).toMatch(/\.badge\s*\{[^}]*height: 22px;[^}]*font-size: 11px;/s);
    expect(css).toMatch(/:global\(\.dark\) \.badgeOn\s*\{[^}]*background: #1b2d21;[^}]*color: #4abc49;/s);
    expect(css).toMatch(/\.keyValue\s*\{[^}]*border-radius: 999px;[^}]*padding: 2px 10px;[^}]*font-size: 12px;/s);
    expect(css).toMatch(/\.codeBlock\s*\{[^}]*border-radius: 12px;/s);
    expect(css).toMatch(/\.tile\s*\{[^}]*border-radius: 12px;/s);
  });

  it("draws a quota progress bar beside the quota label", () => {
    const source = pageSource();
    const css = pageCss();
    expect(source).toContain("function quotaUsagePercent(key)");
    expect(source).toContain("const quotaPct = quotaUsagePercent(key);");
    expect(source).toContain("styles.qwrap");
    expect(source).toContain("styles.qbar");
    expect(css).toMatch(/\.qwrap\s*\{[^}]*display: inline-flex;/s);
    expect(css).toMatch(/\.qbar\s*\{[^}]*width: 56px;[^}]*height: 4px;/s);
    expect(css).toMatch(/\.qbar i\s*\{[^}]*background: var\(--pos\);/s);
  });

  it("stacks the keys column under the endpoint rail when the surface narrows", () => {
    const css = pageCss();
    const wide = css.slice(css.indexOf("@container (max-width: 1099px)"));
    expect(wide).toMatch(/\.layout\s*\{[^}]*grid-template-areas:\s*"endpoint"\s*"keys";/s);
    expect(wide).toMatch(/\.endpointRail\s*\{[^}]*position: static;/s);
    expect(css).toContain("container-type: inline-size;");
  });

  it("keeps the switch knob inside its track and hides the terminal scrollbar", () => {
    const css = pageCss();
    expect(css).toMatch(/\[role="switch"\] > span\s*\{[^}]*translate: 3px 0;/s);
    expect(css).toMatch(/\[role="switch"\]\[aria-checked="true"\] > span\s*\{[^}]*translate: 21px 0;/s);
    expect(css).not.toMatch(/transform: translateX\(/);
    expect(css).toMatch(/\.codeBlock\s*\{[^}]*overflow-x: auto;[^}]*scrollbar-width: none;/s);
    expect(css).toMatch(/\.codeBlock::-webkit-scrollbar\s*\{[^}]*display: none;/s);
  });

  it("keeps key rows on a fixed identity grid with mobile touch targets", () => {
    const css = pageCss();
    expect(css).toMatch(/\.keyRow\s*\{[^}]*grid-template-columns: 44px minmax\(0, 1fr\) auto;/s);
    expect(css).toMatch(/\.keyRow\s*\{[^}]*padding: 16px 0;/s);
    const mobile = css.slice(css.indexOf("@container (max-width: 640px)"));
    expect(mobile).toMatch(/\.keyRow\s*\{[^}]*grid-template-columns: 36px minmax\(0, 1fr\);[^}]*grid-template-areas:\s*"avatar body"\s*"actions actions";/s);
    expect(mobile).toMatch(/\.keyActions\s*\{[^}]*justify-content: space-between;/s);
    expect(mobile).toMatch(/min-height: 44px;/);
    expect(mobile).toMatch(/\.filter\s*\{[^}]*width: 100%;/s);
  });

  it("uses theme tokens for endpoint fields and keeps long values readable", () => {
    const css = pageCss();
    const row = read(`${endpointPath}/components/EndpointRow.js`);
    expect(row).toContain('aria-label={`${label} endpoint`}');
    expect(row).toContain('aria-label={`Copy ${label} endpoint`}');
    expect(row).toContain("<output");
    expect(row).toContain("styles.endpointValue");
    expect(css).toMatch(/\.endpointValue\s*\{[^}]*color: var\(--text\);[^}]*white-space: nowrap;[^}]*overflow-x: auto;/s);
    expect(css).toMatch(/\.urlBox\s*\{[^}]*border: 1px solid var\(--line\);[^}]*border-radius: 12px;[^}]*background: var\(--bg\);/s);
    expect(css).toMatch(/\.keyValue\s*\{[^}]*overflow-wrap: anywhere;/s);
  });

  it("gives the configure dialog an identity header, left jump nav and section cards", () => {
    const dialog = read(`${endpointPath}/components/ConfigureApiKeyDialog.js`);
    const css = pageCss();
    expect(dialog).toContain("styles.configureLayout");
    expect(dialog).toContain("styles.configureAvatar");
    expect(dialog).toContain("styles.configureTitleBox");
    expect(dialog).toContain("styles.configureSub");
    expect(dialog).toContain("styles.configureTabOn");
    expect(dialog).toContain("aria-current={activeSection === section.id ? \"true\" : undefined}");
    expect(dialog).toContain("function syncActiveSection()");
    expect(dialog).toContain("styles.configureError");
    expect(dialog).toContain("avatarTone");
    expect(css).toMatch(/\.configureDialog\s*\{[^}]*max-width: 980px;[^}]*border-radius: 20px;/s);
    expect(css).toMatch(/\.configureHeader\s*\{[^}]*align-items: center;[^}]*border-bottom: 1px solid var\(--line\);/s);
    expect(css).toMatch(/\.configureAvatar\s*\{[^}]*width: 48px;[^}]*height: 48px;/s);
    expect(css).toMatch(/\.configureLayout\s*\{[^}]*display: flex;[^}]*min-height: 0;/s);
    expect(css).toMatch(/\.configureNav\s*\{[^}]*flex-direction: column;[^}]*width: 200px;/s);
    expect(css).toMatch(/\.configureTabOn\s*\{[^}]*background: var\(--text\);[^}]*color: var\(--bg\);/s);
    expect(css).toMatch(/\.dialogSection\s*\{[^}]*padding: 20px;[^}]*border: 1px solid var\(--line\);[^}]*border-radius: 16px;[^}]*background: var\(--surface-card\);/s);
    expect(css).toMatch(/\.primaryButton,\s*\.ghostButton\s*\{[^}]*height: 40px;[^}]*border-radius: 999px;/s);
  });

  it("renders section tiles, KPI cards, cycle pills and endpoint switch rows", () => {
    const sections = read(`${endpointPath}/components/ApiKeySettingsSections.js`);
    const css = pageCss();
    expect(sections).toContain("export const SECTION_META");
    for (const id of ["general", "quota", "requests", "limits", "role", "models", "endpoints"]) {
      expect(sections).toMatch(new RegExp(`${id}: \\{ icon: "[a-z_]+", tone: "var\\(--brand-[a-z]+\\)" \\}`));
    }
    expect(sections).toContain("styles.sectionHead");
    expect(sections).toContain("styles.sectionTile");
    expect(sections).toContain("styles.mini");
    expect(sections).toContain("styles.miniCardPlain");
    expect(sections).toContain("function compactNumber(value)");
    expect(sections).toContain("QUOTA_CYCLES.map((cycle)");
    expect(sections).not.toContain("styles.usageLine");
    expect(sections).toContain("styles.epList");
    expect(sections).toContain("styles.epRow");
    expect(sections).toContain("<Toggle");
    expect(css).toMatch(/\.sectionHead\s*\{[^}]*display: flex;[^}]*gap: 14px;/s);
    expect(css).toMatch(/\.sectionTile\s*\{[^}]*width: 40px;[^}]*height: 40px;[^}]*border-radius: 12px;/s);
    expect(css).toMatch(/\.mini\s*\{[^}]*grid-template-columns: repeat\(3, 1fr\);[^}]*gap: 10px;[^}]*margin-top: 18px;/s);
    expect(css).toMatch(/\.miniCard b\s*\{[^}]*font-size: 28px;/s);
    expect(css).toMatch(/\.epRow\s*\{[^}]*display: flex;[^}]*align-items: center;[^}]*justify-content: space-between;/s);
    expect(css).toMatch(/@media \(max-width: 760px\)[\s\S]*\.configureLayout\s*\{[^}]*flex-direction: column;/);
  });

  it("keeps primary actions and switches neutral in both themes", () => {
    const source = pageSource();
    const css = pageCss();
    expect(source).not.toMatch(/text-primary|bg-primary|from-indigo|to-purple|bg-input/);
    expect(source).toContain('variant="contrast"');
    const button = read("src/shared/components/Button.js");
    expect(button).toMatch(/contrast: "bg-\[var\(--text\)\].*text-\[var\(--bg\)\]/);
    expect(css).toMatch(/\[role="switch"\]\[aria-checked="true"\][\s\S]*background: var\(--text\);/);
    expect(css).toMatch(/\[role="switch"\]\[aria-checked="true"\] > span\s*\{[^}]*background: var\(--bg\);/s);
    expect(css).toContain(":focus-visible");
  });

  it("keeps the API key delete button transparent, including on hover", () => {
    const css = pageCss();
    expect(css).toMatch(/\.keyRow \.dangerButton,\s*\.keyRow \.dangerButton:hover:not\(:disabled\)\s*\{[^}]*background: transparent;/);
    expect(css).toMatch(/\.dangerButton\s*\{[^}]*color: var\(--danger\);/);
  });

  it("uses semantic colors for security warnings and status alerts", () => {
    const warning = read(`${endpointPath}/components/SecurityWarning.js`);
    const status = read(`${endpointPath}/components/StatusAlert.js`);
    expect(warning).toContain("styles.warning");
    expect(status).toContain("styles.success");
    expect(status).toContain("styles.error");
    expect(warning + status).not.toMatch(/amber-\d|green-\d|yellow-\d|red-\d/);
    const css = pageCss();
    expect(css).toMatch(/\.warning\s*\{[^}]*background: var\(--brand-peach\);/s);
    expect(css).toMatch(/\.error\s*\{[^}]*var\(--danger\) 6%, var\(--surface\)/);
    expect(css).toMatch(/\.tooltip\s*\{[^}]*bottom: calc\(100% \+ 8px\);/);
  });
});
