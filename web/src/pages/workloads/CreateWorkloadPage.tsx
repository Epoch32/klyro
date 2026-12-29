import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Loader2, Play, Plus } from "lucide-react";
import { api, type ClusterNode } from "../../api";
import { refreshRouter, routerSnap, vlanSdnName } from "../../api/router";
import {
  buildCloudInitPayload,
  type CloudInitDraft,
  CloudInitFields
} from "../../components/CloudInitForm";
import { networks, nodes, refreshCore, storage } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";
import { CreateComputeSection, parseMemoryGiB } from "./CreateComputeSection";
import {
  buildImageGroups,
  CreateRuntimeSection,
  validateWorkloadId,
  type WorkloadKindChoice
} from "./CreateRuntimeSection";
import { ExtraNetworksPicker } from "./ExtraNetworksPicker";

export function CreateWorkloadPage() {
  const navigate = useNavigate();
  const kind = signal<WorkloadKindChoice>("vm");
  const id = signal("");
  const vmm = signal("cloud_hypervisor");
  const image = signal("");
  const template = signal("");
  const unprivileged = signal(true);
  const vcpus = signal("2");
  const memory = signal("2GiB");
  const network = signal("sdn.default");
  const extraNetworks = signal<string[]>([]);
  const dnsName = signal("");
  const targetNode = signal("");
  const startOnBoot = signal(false);
  const submitting = signal<"start" | "stopped" | null>(null);

  const createCi: CloudInitDraft = {
    enabled: signal(true),
    hostname: signal(""),
    username: signal("klyro"),
    password: signal(""),
    sshPwauth: signal(true),
    sshKeysText: signal(""),
    timezone: signal("UTC"),
    useDhcp: signal(false),
    nameserversText: signal(""),
    packagesText: signal(""),
    runcmdText: signal(""),
    customUserData: signal("")
  };

  void refreshRouter();

  const vmGroups = computed(() => buildImageGroups("vm"));
  const lxcGroups = computed(() => buildImageGroups("lxc"));
  const vmLocalChoices = computed(() => vmGroups().localChoices);
  const vmCatalogChoices = computed(() => vmGroups().catalogChoices);
  const vmAllChoices = computed(() => vmGroups().allChoices);
  const lxcLocalChoices = computed(() => lxcGroups().localChoices);
  const lxcCatalogChoices = computed(() => lxcGroups().catalogChoices);
  const lxcAllChoices = computed(() => lxcGroups().allChoices);

  const ociSuggestions = computed<string[]>(() => {
    const out = new Set<string>(["nginx:alpine", "postgres:16-alpine", "redis:7-alpine"]);
    for (const cat of storage().catalog) {
      if (cat.kind === "oci") out.add(cat.id);
    }
    return Array.from(out);
  });

  const networkNames = computed<string[]>(() => {
    const list = networks().networks.map((n) => n.name);
    return list.length > 0 ? list : ["sdn.default"];
  });

  const isIsoVm = computed(
    () => kind() === "vm" && image().trim().toLowerCase().endsWith(".iso")
  );

  effect(() => {
    const k = kind();
    if (k === "vm") {
      const list = vmAllChoices();
      if (list.length > 0 && !list.includes(image())) image.set(list[0]);
    } else if (k === "lxc") {
      const list = lxcAllChoices();
      if (list.length > 0 && !template().trim()) template.set(list[0]);
    }
  });

  function isDhcpNetwork(netName: string): boolean {
    if (netName === "sdn.default") {
      return Boolean(networks().dnsmasq?.running && networks().dnsmasq?.dhcp_enabled);
    }
    const vlan = (routerSnap()?.vlans ?? []).find(
      (v) => v.enabled && vlanSdnName(v.bridge_name) === netName
    );
    return Boolean(vlan?.dhcp_enabled);
  }

  const submitError = computed<string | null>(() => {
    const idErr = validateWorkloadId(id());
    if (idErr) return idErr;
    if (parseMemoryGiB(memory()) === null) {
      return "Enter a valid memory size (e.g. 512MiB, 2GiB, 8GiB).";
    }
    if (kind() === "oci" && !image().trim()) {
      return "Enter an OCI image reference (e.g. nginx:alpine).";
    }
    return null;
  });

  const summaryImage = computed(() => {
    const k = kind();
    if (k === "vm") return image().trim() || vmAllChoices()[0] || "debian-12-cloud";
    if (k === "lxc") return template().trim() || lxcAllChoices()[0] || "debian-12";
    return image().trim() || "nginx:alpine";
  });

  const summaryRuntime = computed(() => {
    const k = kind();
    if (k === "vm") return vmm() === "qemu" ? "VM · QEMU / KVM" : "VM · Cloud Hypervisor";
    if (k === "lxc") return unprivileged() ? "LXC (unprivileged)" : "LXC (privileged)";
    return "OCI Container";
  });

  async function handleSubmit(startNow: boolean) {
    const err = submitError();
    if (err) {
      toast.error(err);
      return;
    }
    const workloadId = id().trim();
    submitting.set(startNow ? "start" : "stopped");
    try {
      const k = kind();
      const created = await api.createWorkload({
        id: workloadId,
        kind: k,
        vmm: vmm(),
        image: k === "vm" ? summaryImage() : image().trim() || "nginx:alpine",
        template: template().trim() || lxcAllChoices()[0] || "debian-12",
        unprivileged: unprivileged(),
        vcpus: Math.max(1, Number(vcpus()) || 2),
        memory: memory().trim() || "2GiB",
        network: network().trim() || "sdn.default",
        extra_networks: k !== "oci" && extraNetworks().length > 0 ? extraNetworks() : undefined,
        dns_name: dnsName().trim(),
        start_on_boot: startOnBoot(),
        target_node: targetNode() ? Number(targetNode()) : undefined,
        cloud_init:
          k === "vm" && !isIsoVm() && createCi.enabled()
            ? buildCloudInitPayload(createCi)
            : undefined
      });
      if (startNow) {
        try {
          await api.startWorkload(created.id);
          await refreshCore();
          toast.success(`Created & started ${created.kind} '${created.id}'`);
        } catch (startErr: any) {
          await refreshCore();
          toast.warning(
            `Created '${created.id}', but start failed: ${startErr?.message || "check logs"}`
          );
        }
      } else {
        await refreshCore();
        toast.success(`Created ${created.kind} '${created.id}'`);
      }
      navigate(`/workloads/${encodeURIComponent(created.id)}`);
    } catch (e: any) {
      toast.error(e?.message || "Failed to create workload");
    } finally {
      submitting.set(null);
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <div class="breadcrumb">
            <Link href="/workloads" class="crumb-link">
              Workloads
            </Link>
            <span>/</span>
            <span>New Workload</span>
          </div>
          <h1 class="page-title">Deploy New Workload</h1>
        </div>
        <Link href="/workloads" class="btn btn-sm">
          Cancel
        </Link>
      </header>

      <div class="create-workload-layout">
        <div class="create-workload-main">
          <CreateRuntimeSection
            kind={kind}
            id={id}
            vmm={vmm}
            image={image}
            template={template}
            unprivileged={unprivileged}
            vmLocalChoices={vmLocalChoices}
            vmCatalogChoices={vmCatalogChoices}
            vmAllChoices={vmAllChoices}
            lxcLocalChoices={lxcLocalChoices}
            lxcCatalogChoices={lxcCatalogChoices}
            lxcAllChoices={lxcAllChoices}
            ociSuggestions={ociSuggestions}
          />

          <CreateComputeSection kind={kind} vmm={vmm} vcpus={vcpus} memory={memory} />

          <Show when={() => kind() === "vm"}>
            {() => (
              <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
                <div
                  class="row"
                  style="justify-content: space-between; align-items: flex-start; gap: 12px; flex-wrap: wrap"
                >
                  <div class="create-section-head">
                    <span class="step-badge">3</span>
                    <div>
                      <div class="panel-title">Guest Access &amp; Cloud-Init</div>
                      <div class="panel-sub">
                        Configure login credentials, SSH keys, and optional first-boot automation.
                      </div>
                    </div>
                  </div>
                  <Show when={() => !isIsoVm()}>
                    {() => (
                      <label class="row" style="gap: 8px; cursor: pointer; padding-top: 2px">
                        <input
                          type="checkbox"
                          class="row-check"
                          checked={createCi.enabled}
                          onChange={(e: Event) =>
                            createCi.enabled.set((e.target as HTMLInputElement).checked)
                          }
                        />
                        <span style="font-size: 13px; font-weight: 600">Enable Cloud-Init</span>
                      </label>
                    )}
                  </Show>
                </div>

                <Show
                  when={() => !isIsoVm()}
                  fallback={
                    <div class="panel-sub">
                      Cloud-Init is skipped for ISO installers — configure user accounts inside the
                      OS installer.
                    </div>
                  }
                >
                  {() => (
                    <Show
                      when={createCi.enabled}
                      fallback={
                        <div class="panel-sub">
                          Cloud-Init disabled. You can still configure it later from the VM detail
                          page.
                        </div>
                      }
                    >
                      {() => <CloudInitFields draft={createCi} hideToggle />}
                    </Show>
                  )}
                </Show>
              </section>
            )}
          </Show>

          <section class="panel" style="display: flex; flex-direction: column; gap: 16px">
            <div class="create-section-head">
              <span class="step-badge">{() => (kind() === "vm" ? "4" : "3")}</span>
              <div>
                <div class="panel-title">Networking &amp; Placement</div>
                <div class="panel-sub">
                  Attach SDN/VLAN interfaces, set a Split-DNS hostname, and choose boot behavior.
                </div>
              </div>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Primary SDN / VLAN Network</label>
                <select
                  class="input mono"
                  ref={bindSelectValue(network, networkNames)}
                  value={network}
                  onChange={(e: Event) => {
                    const nextNet = (e.target as HTMLSelectElement).value;
                    network.set(nextNet);
                    extraNetworks.update((cur) => cur.filter((n) => n !== nextNet));
                    createCi.useDhcp.set(isDhcpNetwork(nextNet));
                  }}
                >
                  <For<string> each={networkNames} by={(n) => n}>
                    {(n) => <option value={n}>{n}</option>}
                  </For>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Split-DNS Hostname (optional)</label>
                <input
                  class="input mono"
                  placeholder={() => (id().trim() ? `${id().trim()}.klyro` : "app.local.klyro")}
                  value={dnsName}
                  onInput={(e: Event) => dnsName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <Show when={() => kind() !== "oci"}>
              {() => (
                <Show
                  when={() => networkNames().length > 1}
                  fallback={
                    <div class="panel-sub">
                      Only <span class="mono">sdn.default</span> is configured — add VLANs or SDNs
                      in <Link href="/networking" style="color: var(--accent)">Networking</Link> to
                      attach extra NICs.
                    </div>
                  }
                >
                  {() => (
                    <ExtraNetworksPicker
                      primaryNetwork={network}
                      extraNetworks={extraNetworks}
                      choices={networkNames}
                    />
                  )}
                </Show>
              )}
            </Show>

            <Show when={() => nodes().length > 1}>
              {() => (
                <div class="field">
                  <label class="field-label">Target Cluster Node (optional)</label>
                  <select
                    class="input mono"
                    ref={bindSelectValue(targetNode, nodes)}
                    value={targetNode}
                    onChange={(e: Event) => targetNode.set((e.target as HTMLSelectElement).value)}
                  >
                    <option value="">Auto (any node)</option>
                    <For<ClusterNode>
                      each={nodes}
                      by={(n) => `${n.node_id}:${n.addr}:${n.is_leader}`}
                    >
                      {(n) => (
                        <option value={String(n.node_id)}>
                          {`node-${n.node_id} (${n.addr})${n.is_leader ? " · Leader" : ""}`}
                        </option>
                      )}
                    </For>
                  </select>
                </div>
              )}
            </Show>

            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                class="row-check"
                checked={startOnBoot}
                onChange={(e: Event) => startOnBoot.set((e.target as HTMLInputElement).checked)}
              />
              <span>Auto-start workload on host boot</span>
            </label>
          </section>
        </div>

        <aside class="panel create-summary-card">
          <div>
            <div class="panel-title">Launch Summary</div>
            <div class="panel-sub">Review your configuration before deploying.</div>
          </div>

          <div class="summary-rows">
            <div class="summary-row">
              <span class="summary-row-key">Runtime</span>
              <span class="summary-row-val">{summaryRuntime}</span>
            </div>
            <div class="summary-row">
              <span class="summary-row-key">ID</span>
              <span class="summary-row-val mono">{() => id().trim() || "—"}</span>
            </div>
            <div class="summary-row">
              <span class="summary-row-key">Image</span>
              <span class="summary-row-val mono">{summaryImage}</span>
            </div>
            <div class="summary-row">
              <span class="summary-row-key">Compute</span>
              <span class="summary-row-val mono">
                {() => `${Math.max(1, Number(vcpus()) || 1)} vCPU · ${memory().trim() || "—"}`}
              </span>
            </div>
            <div class="summary-row">
              <span class="summary-row-key">Network</span>
              <span class="summary-row-val mono">
                {() => {
                  const extra = extraNetworks().length;
                  return extra > 0 ? `${network()} (+${extra})` : network();
                }}
              </span>
            </div>
            <Show when={() => Boolean(dnsName().trim())}>
              {() => (
                <div class="summary-row">
                  <span class="summary-row-key">Split-DNS</span>
                  <span class="summary-row-val mono">{() => dnsName().trim()}</span>
                </div>
              )}
            </Show>
            <Show when={() => kind() === "vm"}>
              {() => (
                <div class="summary-row">
                  <span class="summary-row-key">Cloud-Init</span>
                  <span class="summary-row-val">
                    {() => (isIsoVm() ? "Skipped (ISO)" : createCi.enabled() ? "Enabled" : "Off")}
                  </span>
                </div>
              )}
            </Show>
            <div class="summary-row">
              <span class="summary-row-key">Boot Policy</span>
              <span class="summary-row-val">{() => (startOnBoot() ? "Auto-start" : "Manual")}</span>
            </div>
            <Show when={() => nodes().length > 1}>
              {() => (
                <div class="summary-row">
                  <span class="summary-row-key">Placement</span>
                  <span class="summary-row-val mono">
                    {() => (targetNode() ? `node-${targetNode()}` : "Auto")}
                  </span>
                </div>
              )}
            </Show>
          </div>

          <Show when={() => Boolean(submitError()) && Boolean(id().trim())}>
            {() => (
              <div class="panel-sub" style="color: var(--rose)">
                {submitError}
              </div>
            )}
          </Show>

          <div style="display: flex; flex-direction: column; gap: 8px; padding-top: 6px">
            <button
              type="button"
              class="btn btn-primary"
              style="width: 100%"
              disabled={() => Boolean(submitting())}
              onClick={() => void handleSubmit(true)}
            >
              {() =>
                submitting() === "start" ? (
                  <Loader2 size={14} class="spin" />
                ) : (
                  <Play size={14} />
                )
              }
              <span>{() => (submitting() === "start" ? "Creating & Starting…" : "Create & Start")}</span>
            </button>
            <button
              type="button"
              class="btn"
              style="width: 100%"
              disabled={() => Boolean(submitting())}
              onClick={() => void handleSubmit(false)}
            >
              {() =>
                submitting() === "stopped" ? (
                  <Loader2 size={14} class="spin" />
                ) : (
                  <Plus size={14} />
                )
              }
              <span>{() => (submitting() === "stopped" ? "Creating…" : "Create Stopped")}</span>
            </button>
          </div>
        </aside>
      </div>
    </>
  );
}
