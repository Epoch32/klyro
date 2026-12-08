import { Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import { observatoryApi, type ObservatoryOverview } from "../api/observatory";
import { createUrlTab } from "../utils/urlTab";
import { HistoryTab } from "./observatory/HistoryTab";
import { SensorsPowerTab } from "./observatory/SensorsPowerTab";
import { SyslogTab } from "./observatory/SyslogTab";
import { UpsTab } from "./observatory/UpsTab";

export function ObservatoryPage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("sensors", [
    "sensors",
    "history",
    "ups",
    "syslog"
  ]);
  const overview = signal<ObservatoryOverview | null>(null);
  const loading = signal(true);

  async function refreshOverview() {
    loading.set(true);
    try {
      overview.set(await observatoryApi.overview());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load observatory telemetry");
    } finally {
      loading.set(false);
    }
  }

  void refreshOverview();

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Observatory</h1>
          <p class="panel-sub">
            Hardware sensors, power &amp; tariff tracking, optional UPS shutdown, 30-day metrics, and LAN syslog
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
            value: "sensors",
            label: "Sensors & Power",
            content: () => (
              <Show when={() => activeTab() === "sensors"}>
                {() => (
                  <SensorsPowerTab
                    overview={overview}
                    loading={loading}
                    onRefresh={() => void refreshOverview()}
                  />
                )}
              </Show>
            )
          },
          {
            value: "history",
            label: "Metrics History",
            content: () => (
              <Show when={() => activeTab() === "history"}>{() => <HistoryTab />}</Show>
            )
          },
          {
            value: "ups",
            label: "UPS & Shutdown",
            content: () => (
              <Show when={() => activeTab() === "ups"}>
                {() => (
                  <UpsTab overview={overview} onRefresh={() => void refreshOverview()} />
                )}
              </Show>
            )
          },
          {
            value: "syslog",
            label: "LAN Syslog",
            content: () => (
              <Show when={() => activeTab() === "syslog"}>{() => <SyslogTab />}</Show>
            )
          }
        ]}
      />
    </>
  );
}
