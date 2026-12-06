import { Tabs } from "@epoch32/visage/ui";
import { createUrlTab } from "../utils/urlTab";
import { AccessTokensTab } from "./settings/AccessTokensTab";
import { ApplianceStackTab } from "./settings/ApplianceStackTab";
import { AutheliaTab } from "./settings/AutheliaTab";
import { ManifestsTab } from "./settings/ManifestsTab";
import { VaultSecretsTab } from "./settings/VaultSecretsTab";

export function SettingsPage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("appliance", [
    "appliance",
    "sso",
    "access",
    "vault",
    "manifests"
  ]);

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Settings</h1>
          <p class="page-subtitle">
            Appliance stack, identity and SSO, API access tokens, encrypted Vault secrets, and
            declarative manifests.
          </p>
        </div>
      </header>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "appliance",
            label: "Appliance Stack",
            content: () => <ApplianceStackTab onOpenSso={() => setActiveTab("sso")} />
          },
          {
            value: "sso",
            label: "Identity & SSO",
            content: () => <AutheliaTab />
          },
          {
            value: "access",
            label: "Access & Tokens",
            content: () => <AccessTokensTab />
          },
          {
            value: "vault",
            label: "Vault Secrets",
            content: () => <VaultSecretsTab />
          },
          {
            value: "manifests",
            label: "Manifests",
            content: () => <ManifestsTab />
          }
        ]}
      />
    </>
  );
}
