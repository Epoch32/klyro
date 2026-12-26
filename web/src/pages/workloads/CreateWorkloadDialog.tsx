import { computed, effect, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Modal } from "../../components/Modal";
import { Download } from "lucide-react";
import { api, type ClusterNode } from "../../api";
import { refreshRouter, routerSnap, vlanSdnName } from "../../api/router";
import {
  buildCloudInitPayload,
  type CloudInitDraft,
  CloudInitFields
} from "../../components/CloudInitForm";
import {
  host,
  installHostComponent,
  isAdmin,
  networks,
  nodes,
  refreshCore,
  storage
} from "../../store";
import { bindSelectValue } from "../../utils/selectSync";
import { ExtraNetworksPicker } from "./ExtraNetworksPicker";

function parseMemoryGiB(raw: string): number | null {
  const m = /^\s*(\d+(?:\.\d+)?)\s*([a-zA-Z]*)\s*$/.exec(raw);
  if (!m) return null;
  const val = Number(m[1]);
  if (!Number.isFinite(val)) return null;
  const unit = m[2].toLowerCase();
  if (!unit || unit === "g" || unit === "gb" || unit === "gib") return val;
  if (unit === "m" || unit === "mb" || unit === "mib") return val / 1024;
  if (unit === "t" || unit === "tb" || unit === "tib") return val * 1024;
  return null;
}

export function CreateWorkloadDialog(props: { open: WritableSignal<boolean> }) {
  const navigate = useNavigate();
  // Create Workload modal state
  const newKind = signal<"vm" | "lxc" | "oci">("vm");
  const newId = signal("");
  const newVmm = signal("cloud_hypervisor");
  const newImage = signal("");
  const newTemplate = signal("");
  const newVcpus = signal("2");
  const newMemory = signal("2GiB");
  const newNetwork = signal("sdn.default");
  const extraNetworks = signal<string[]>([]);
  const newDns = signal("");
  const targetNode = signal("");
  const submitting = signal(false);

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


  const imageSuggestions = computed<string[]>(() => {
    const kind = newKind();
    const out = new Set<string>();
    for (const img of storage().local_images) {
      if (kind === "vm" && (img.kind === "vm-image" || img.kind === "iso")) out.add(img.name);
      if (kind === "lxc" && img.kind === "lxc-template") out.add(img.name);
    }
    for (const cat of storage().catalog) {
      if (cat.kind === kind) out.add(cat.id);
    }
    return Array.from(out);
  });

  // Keep router snapshot & selected image/template synchronized whenever modal opens
  effect(() => {
    if (props.open()) {
      void refreshRouter();
    }
    const kind = newKind();
    const list = imageSuggestions();
    if (kind === "vm" && list.length > 0 && !list.includes(newImage())) {
      newImage.set(list[0]);
    } else if (kind === "lxc" && list.length > 0 && !list.includes(newTemplate())) {
      newTemplate.set(list[0]);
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

  const chInstalled = computed(
    () => (host()?.services ?? []).find((s) => s.name === "cloud-hypervisor")?.state === "available"
  );
  const qemuInstalled = computed(
    () => (host()?.services ?? []).find((s) => s.name === "qemu")?.state === "available"
  );

  const networkNames = computed<string[]>(() => {
    const list = networks().networks.map((n) => n.name);
    return list.length > 0 ? list : ["sdn.default"];
  });


  async function handleCreate(e: Event) {
    e.preventDefault();
    const id = newId().trim();
    if (!id) {
      toast.error("Workload ID is required (lowercase letters, digits, underscores)");
      return;
    }
    submitting.set(true);
    try {
      const kind = newKind();
      const suggestions = imageSuggestions();
      const resolvedImage =
        kind === "vm"
          ? newImage().trim() || suggestions[0] || "debian-12-cloud"
          : newImage().trim() || "nginx:alpine";
      const resolvedTemplate = newTemplate().trim() || suggestions[0] || "debian-12";
      const created = await api.createWorkload({
        id,
        kind,
        vmm: newVmm(),
        image: resolvedImage,
        template: resolvedTemplate,
        unprivileged: true,
        vcpus: Math.max(1, Number(newVcpus()) || 2),
        memory: newMemory().trim() || "2GiB",
        network: newNetwork().trim() || "sdn.default",
        extra_networks: kind !== "oci" ? extraNetworks() : undefined,
        dns_name: newDns().trim(),
        target_node: targetNode() ? Number(targetNode()) : undefined,
        cloud_init: kind === "vm" && createCi.enabled() ? buildCloudInitPayload(createCi) : undefined
      });
      props.open.set(false);
      newId.set("");
      newDns.set("");
      targetNode.set("");
      extraNetworks.set([]);
      await refreshCore();
      toast.success(`Created ${created.kind} '${created.id}'`);
      navigate(`/workloads/${encodeURIComponent(created.id)}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create workload");
    } finally {
      submitting.set(false);
    }
  }


  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)} size="wide">
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreate(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create Workload</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.open.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">Runtime</label>
              <div class="pills">
                <button
                  type="button"
                  class={() => (newKind() === "vm" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("vm");
                    newImage.set("");
                  }}
                >
                  Virtual Machine
                </button>
                <button
                  type="button"
                  class={() => (newKind() === "lxc" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("lxc");
                    newTemplate.set("");
                  }}
                >
                  LXC Container
                </button>
                <button
                  type="button"
                  class={() => (newKind() === "oci" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("oci");
                    newImage.set("nginx:alpine");
                  }}
                >
                  OCI Container
                </button>
              </div>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Workload ID</label>
                <input
                  class="input mono"
                  placeholder="media_server"
                  value={newId}
                  onInput={(e: Event) => newId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Primary SDN / VLAN Network</label>
                <select
                  class="input mono"
                  ref={bindSelectValue(newNetwork, networkNames)}
                  value={newNetwork}
                  onChange={(e: Event) => {
                    const nextNet = (e.target as HTMLSelectElement).value;
                    newNetwork.set(nextNet);
                    extraNetworks.update((cur) => cur.filter((n) => n !== nextNet));
                    createCi.useDhcp.set(isDhcpNetwork(nextNet));
                  }}
                >
                  <For<string> each={networkNames} by={(n) => n}>
                    {(n) => <option value={n}>{n}</option>}
                  </For>
                </select>
              </div>
            </div>

            <Show when={() => newKind() !== "oci"}>
              {() => (
                <ExtraNetworksPicker
                  primaryNetwork={newNetwork}
                  extraNetworks={extraNetworks}
                  choices={networkNames}
                />
              )}
            </Show>

            <Show when={() => newKind() === "vm"}>
              {() => (
                <>
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Hypervisor VMM</label>
                      <select
                        class="input"
                        value={newVmm}
                        onChange={(e: Event) => newVmm.set((e.target as HTMLSelectElement).value)}
                      >
                        <option value="cloud_hypervisor">
                          {() =>
                            chInstalled()
                              ? "Cloud Hypervisor (ready)"
                              : "Cloud Hypervisor (not installed)"
                          }
                        </option>
                        <option value="qemu">
                          {() =>
                            qemuInstalled()
                              ? "QEMU / KVM (ready)"
                              : "QEMU / KVM (not installed)"
                          }
                        </option>
                      </select>
                    </div>
                    <div class="field">
                      <label class="field-label">Base Image / ISO</label>
                      <select
                        class="input mono"
                        ref={bindSelectValue(newImage, imageSuggestions)}
                        value={newImage}
                        onChange={(e: Event) => {
                          const val = (e.target as HTMLSelectElement).value;
                          newImage.set(val);
                          if (val.toLowerCase().endsWith(".iso")) {
                            newVmm.set("qemu");
                          }
                        }}
                      >
                        <For<string>
                          each={imageSuggestions}
                          by={(img) => img}
                        >
                          {(img) => <option value={img}>{img}</option>}
                        </For>
                      </select>
                    </div>
                  </div>
                  <Show
                    when={() =>
                      (newVmm() === "cloud_hypervisor" && !chInstalled()) ||
                      (newVmm() === "qemu" && !qemuInstalled())
                    }
                  >
                    {() => (
                      <div
                        class="kv-item"
                        style="flex-direction: row; align-items: center; justify-content: space-between; border-color: var(--accent-border)"
                      >
                        <span class="panel-sub">
                          {() =>
                            newVmm() === "cloud_hypervisor"
                              ? "cloud-hypervisor is not installed on this host yet."
                              : "qemu-system-x86_64 is not installed on this host yet."
                          }
                        </span>
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-sm"
                              onClick={() =>
                                void installHostComponent(
                                  newVmm() === "cloud_hypervisor" ? "cloud-hypervisor" : "qemu"
                                )
                              }
                            >
                              <Download size={12} />
                              <span>Install Now</span>
                            </button>
                          )}
                        </Show>
                      </div>
                    )}
                  </Show>
                  <div style="border-top: 1px solid var(--border); padding-top: 12px">
                    <CloudInitFields draft={createCi} />
                  </div>
                </>
              )}
            </Show>

            <Show when={() => newKind() === "lxc"}>
              {() => (
                <div class="field">
                  <label class="field-label">LXC Template</label>
                  <input
                    class="input mono"
                    placeholder="debian-12"
                    value={newTemplate}
                    onInput={(e: Event) => newTemplate.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              )}
            </Show>

            <Show when={() => newKind() === "oci"}>
              {() => (
                <div class="field">
                  <label class="field-label">OCI Image (or pick preset)</label>
                  <input
                    class="input mono"
                    placeholder="nginx:alpine"
                    value={newImage}
                    onInput={(e: Event) => newImage.set((e.target as HTMLInputElement).value)}
                  />
                  <div class="pills" style="margin-top: 6px">
                    <For<string> each={imageSuggestions} by={(img) => img}>
                      {(img) => (
                        <button
                          type="button"
                          class={() => (newImage() === img ? "pill active" : "pill")}
                          onClick={() => newImage.set(img)}
                        >
                          {img}
                        </button>
                      )}
                    </For>
                  </div>
                </div>
              )}
            </Show>

            <div class="field-row">
              <div class="field">
                <label class="field-label">vCPUs</label>
                <input
                  class="input mono"
                  type="number"
                  min={1}
                  max={128}
                  value={newVcpus}
                  onInput={(e: Event) => newVcpus.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Memory</label>
                <input
                  class="input mono"
                  placeholder="2GiB"
                  value={newMemory}
                  onInput={(e: Event) => newMemory.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Split-DNS (optional)</label>
                <input
                  class="input mono"
                  placeholder="app.local.klyro"
                  value={newDns}
                  onInput={(e: Event) => newDns.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <Show when={() => newKind() === "vm"}>
              {() => {
                const memGib = parseMemoryGiB(newMemory());
                const overThreshold = memGib !== null && memGib > 8;
                const isQemu = newVmm() === "qemu";
                if (isQemu) {
                  return (
                    <div class="panel-sub" style="margin-top: -4px">
                      Sleep note: QEMU VMs use disk-only sleep (cold boot on wake-on-ping). Use
                      Cloud Hypervisor (&le; 8 GiB active RAM) for sub-second RAM restore.
                    </div>
                  );
                }
                if (overThreshold) {
                  return (
                    <div class="warn-banner" style="padding: 8px 10px; font-size: 12px">
                      Sleep &amp; wake-on-ping are disabled for VMs over 8 GiB RAM (fast RAM
                      snapshotting and instant wake are supported up to 8 GiB).
                    </div>
                  );
                }
                return (
                  <div class="panel-sub" style="margin-top: -4px">
                    Sleep note: Sleep &amp; sub-second wake-on-ping are supported for VMs up to 8
                    GiB RAM.
                  </div>
                );
              }}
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

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.open.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={submitting}>
                {() => (submitting() ? "Creating…" : "Create Workload")}
              </button>
            </div>
          </form>
        )}
      </Modal>

  );
}
