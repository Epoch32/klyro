import type { CaddyRoutesStatus } from "../../api";

export interface DomainSetupWarning {
  severity: "sso-mismatch" | "external-zone";
  title: string;
  summary: string;
  steps: string[];
  snippet?: string;
}

function cleanHost(raw: string): string {
  return raw
    .trim()
    .replace(/^https?:\/\//i, "")
    .replace(/\/.*$/, "")
    .replace(/\.$/, "")
    .toLowerCase();
}

function isLocalHost(host: string): boolean {
  return (
    !host.includes(".") ||
    host.endsWith(".local") ||
    host.endsWith(".lan") ||
    host.endsWith(".internal") ||
    host.endsWith(".home.arpa") ||
    host.endsWith(".localhost")
  );
}

/** Extracts the registrable 2-label root zone (e.g. `app.other.com` -> `other.com`). */
export function rootZoneOf(host: string): string {
  const clean = cleanHost(host);
  const parts = clean.split(".").filter(Boolean);
  if (parts.length >= 2) {
    return parts.slice(-2).join(".");
  }
  return clean;
}

export function isCoveredByDomain(host: string, zone: string): boolean {
  const h = cleanHost(host);
  const z = cleanHost(zone);
  if (!h || !z) return false;
  return h === z || h.endsWith(`.${z}`);
}

export function isCoveredByAnyCookie(host: string, cookieDomains: string[]): boolean {
  return cookieDomains.some((z) => isCoveredByDomain(host, z));
}

/**
 * Checks whether a target hostname (or custom base domain) falls outside the Klyro
 * panel's DNS zone or active session cookie domains, and returns concise DNS/auth guidance.
 */
export function analyzeDomainSetup(
  rawHost: string,
  protectSso: boolean,
  status: CaddyRoutesStatus
): DomainSetupWarning | null {
  const host = cleanHost(rawHost);
  if (!host || !host.includes(".")) return null;

  const klyroHost = status.klyro_domain ? cleanHost(status.klyro_domain) : null;
  const klyroRoot = klyroHost ? rootZoneOf(klyroHost) : null;
  const targetRoot = rootZoneOf(host);
  const cookieDomains =
    status.cookie_domains && status.cookie_domains.length > 0
      ? status.cookie_domains
      : status.cookie_domain
        ? [status.cookie_domain]
        : [];

  const inKlyroZone = klyroRoot ? isCoveredByDomain(host, klyroRoot) : true;
  const inCookieZone =
    cookieDomains.length > 0 ? isCoveredByAnyCookie(host, cookieDomains) : inKlyroZone;

  if (protectSso && !inCookieZone) {
    const dnsTarget = klyroHost || "this Klyro server's public IP";
    return {
      severity: "sso-mismatch",
      title: `${host} is outside Klyro's domain zone (${klyroRoot ?? "local"})`,
      summary:
        "Browsers do not share Klyro Native Auth session cookies across different root domains.",
      steps: [
        `Keep protected routes under *.${klyroRoot ?? targetRoot} to share your Klyro session cookie automatically, OR`,
        `Point DNS for ${host} to ${dnsTarget} and disable Klyro Auth on this route if the app handles its own login.`
      ]
    };
  }

  if (!inKlyroZone && !isLocalHost(host) && klyroRoot) {
    const dnsTarget = klyroHost || "this Klyro server's public IP";
    return {
      severity: "external-zone",
      title: `${host} is outside Klyro's zone (${klyroRoot})`,
      summary:
        "Caddy will automatically issue a Let's Encrypt certificate and route traffic as soon as public DNS points here:",
      steps: [
        `In your DNS provider for ${targetRoot}, create an A record (or CNAME to ${dnsTarget}) for ${host}.`,
        "Make sure TCP ports 80 and 443 are forwarded to this host (or enable Cloudflare DNS-01 wildcard certs above)."
      ]
    };
  }

  return null;
}
