import { PublicReachabilitySection } from "./PublicReachabilitySection";
import { PublishedRoutesTab } from "./PublishedRoutesTab";

/** Unified Apps & Domains tab: published HTTPS routes, TLS certificates, Tunnel, and Dynamic DNS. */
export function AppsDomainsTab() {
  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <PublishedRoutesTab />
      <PublicReachabilitySection />
    </div>
  );
}
