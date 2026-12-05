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
 * Checks whether a target hostname (or custom base domain) falls outside the Nexus
 * panel's DNS zone or active Authelia SSO cookie domains, and returns concrete
 * setup instructions when extra DNS / Caddy / Authelia configuration is needed.
 */
export function analyzeDomainSetup(
  rawHost: string,
  protectSso: boolean,
  status: CaddyRoutesStatus
): DomainSetupWarning | null {
  const host = cleanHost(rawHost);
  if (!host || !host.includes(".")) return null;

  const nexusHost = status.nexus_domain ? cleanHost(status.nexus_domain) : null;
  const nexusRoot = nexusHost ? rootZoneOf(nexusHost) : null;
  const targetRoot = rootZoneOf(host);
  const cookieDomains =
    status.cookie_domains && status.cookie_domains.length > 0
      ? status.cookie_domains
      : status.cookie_domain
        ? [status.cookie_domain]
        : [];

  const inNexusZone = nexusRoot ? isCoveredByDomain(host, nexusRoot) : true;
  const inCookieZone =
    cookieDomains.length > 0 ? isCoveredByAnyCookie(host, cookieDomains) : inNexusZone;

  // Case 1: Authelia SSO enabled, same root zone as Nexus, but Authelia cookie is narrowed to nexus.<root>
  if (protectSso && inNexusZone && !inCookieZone && nexusRoot) {
    return {
      severity: "sso-mismatch",
      title: `Authelia SSO cookie is scoped to ${cookieDomains.join(", ")}`,
      summary: `Browsers will not send your Authelia login cookie to ${host} until the cookie domain covers *.${nexusRoot}.`,
      steps: [
        `Re-run Settings → Appliance Stack → Configure & Start HTTPS + SSO (which widens the cookie domain to ${nexusRoot}), OR`,
        `Edit /etc/authelia/configuration.yml → session.cookies[0].domain: '${nexusRoot}' and restart authelia.`
      ]
    };
  }

  // Case 2: Authelia SSO enabled on a completely different root domain than Nexus
  if (protectSso && !inCookieZone) {
    const authPortal = `auth.${targetRoot}`;
    const dnsTarget = nexusHost || "this Nexus server's public IP";
    const snippet = `# 1. /etc/caddy/conf.d/auth-${targetRoot}.caddy
${authPortal} {
    handle /authelia* {
        reverse_proxy 127.0.0.1:9091
    }
}

# 2. /etc/authelia/configuration.yml -> session.cookies:
    - domain: '${targetRoot}'
      authelia_url: 'https://${authPortal}/authelia'
      default_redirection_url: 'https://${host}'`;

    return {
      severity: "sso-mismatch",
      title: `${host} is outside Nexus's domain zone (${nexusRoot ?? "local"})`,
      summary:
        "Browsers never share session cookies across different root domains. To use Authelia SSO here, set up DNS plus a portal & cookie entry for this domain:",
      steps: [
        `In your DNS provider for ${targetRoot}, create A/CNAME records for ${host} and ${authPortal} pointing to ${dnsTarget}.`,
        `Add the Caddy portal block for ${authPortal} and the second session.cookies entry below, then reload Caddy and restart Authelia (or disable Authelia SSO on this route for public/app-native auth).`
      ],
      snippet
    };
  }

  // Case 3: Public route (no SSO) on an external domain outside Nexus's zone
  if (!inNexusZone && !isLocalHost(host) && nexusRoot) {
    const dnsTarget = nexusHost || "this Nexus server's public IP";
    return {
      severity: "external-zone",
      title: `${host} is outside Nexus's zone (${nexusRoot})`,
      summary:
        "Caddy will automatically issue a Let's Encrypt certificate and route traffic as soon as public DNS points here:",
      steps: [
        `In your DNS provider for ${targetRoot}, create an A record (or CNAME to ${dnsTarget}) for ${host}.`,
        "Ensure ports 80 and 443 reach this Nexus host (or proxy via Cloudflare with SSL/TLS set to Full)."
      ]
    };
  }

  return null;
}
