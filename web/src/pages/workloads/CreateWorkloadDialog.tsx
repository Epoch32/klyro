import { computed, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { Dialog, toast } from "@epoch32/visage/ui";
import { Download } from "lucide-react";
import { api } from "../../api";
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
  refreshCore,
  storage
} from "../../store";

export function CreateWorkloadDialog(props: { open: WritableSignal<boolean> }) {
  const navigate = useNavigate();
  // Create Workload modal state
  const newKind = signal<"vm" | "lxc" | "oci">("vm");
  const newId = signal("");
  const newVmm = signal("cloud_hypervisor");
  const newImage = signal("debian-12-cloud");
  const newTemplate = signal("debian-12");
  const newVcpus = signal("2");
  const newMemory = signal("2GiB");
  const newNetwork = signal("sdn.default");
  const newDns = signal("");
  const submitting = signal(false);

  const createCi: CloudInitDraft = {
    enabled: signal(true),
    hostname: signal(""),
    username: signal("nexus"),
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
      const created = await api.createWorkload({
        id,
        kind: newKind(),
        vmm: newVmm(),
        image: newImage(),
        template: newTemplate(),
        unprivileged: true,
        vcpus: Math.max(1, Number(newVcpus()) || 2),
        memory: newMemory().trim() || "2GiB",
        network: newNetwork().trim() || "sdn.default",
        dns_name: newDns().trim(),
        cloud_init: newKind() === "vm" && createCi.enabled() ? buildCloudInitPayload(createCi) : undefined
      });
      props.open.set(false);
      newId.set("");
      newDns.set("");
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
    <Dialog
        open={props.open}
        onOpenChange={(v) => props.open.set(v)}
        overlayClass="v-dialog-overlay"
        contentClass="v-dialog v-dialog-wide"
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreate(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Create Workload</h2>
                <p class="panel-sub">
                  Pick a runtime, image from your library, and SDN network — committed via Raft.
                </p>
              </div>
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
                    newImage.set("debian-12-cloud");
                  }}
                >
                  Virtual Machine
                </button>
                <button
                  type="button"
                  class={() => (newKind() === "lxc" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("lxc");
                    newTemplate.set("debian-12");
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
                <label class="field-label">SDN Network</label>
                <select
                  class="input mono"
                  value={newNetwork}
                  onChange={(e: Event) => newNetwork.set((e.target as HTMLSelectElement).value)}
                >
                  <For<string> each={networkNames} by={(n) => n}>
                    {(n) => <option value={n}>{n}</option>}
                  </For>
                </select>
              </div>
            </div>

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
                        value={newImage}
                        onChange={(e: Event) => newImage.set((e.target as HTMLSelectElement).value)}
                      >
                        <For<string> each={imageSuggestions} by={(img) => img}>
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
                  placeholder="app.local.nexus"
                  value={newDns}
                  onInput={(e: Event) => newDns.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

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
      </Dialog>

  );
}
