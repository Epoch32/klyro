import { computed, For, Show, type WritableSignal } from "@epoch32/visage";
import { Box, Check, Cpu, Download, Layers, Server } from "lucide-react";
import { fmtMem, host, installHostComponent, isAdmin, storage } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

export type WorkloadKindChoice = "vm" | "lxc" | "oci";

const ID_RE = /^[a-z][a-z0-9_-]{0,62}$/;

export function sanitizeWorkloadId(raw: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^[^a-z]+/, "")
    .slice(0, 63);
  return cleaned === "new" ? "app-new" : cleaned;
}

export function validateWorkloadId(raw: string): string | null {
  const id = raw.trim();
  if (!id) return "Enter a workload ID (e.g. media_server).";
  if (id === "new") return "'new' is reserved by the /workloads/new route.";
  if (!ID_RE.test(id)) {
    return "Must start with a lowercase letter and use only a-z, 0-9, _ or - (max 63 chars).";
  }
  return null;
}

export function CreateRuntimeSection(props: {
  kind: WritableSignal<WorkloadKindChoice>;
  id: WritableSignal<string>;
  vmm: WritableSignal<string>;
  image: WritableSignal<string>;
  template: WritableSignal<string>;
  unprivileged: WritableSignal<boolean>;
  vmLocalChoices: () => { name: string; label: string }[];
  vmCatalogChoices: () => { id: string; label: string }[];
  vmAllChoices: () => string[];
  lxcLocalChoices: () => { name: string; label: string }[];
  lxcCatalogChoices: () => { id: string; label: string }[];
  lxcAllChoices: () => string[];
  ociSuggestions: () => string[];
}) {
  const chInstalled = computed(
    () => (host()?.services ?? []).find((s) => s.name === "cloud-hypervisor")?.state === "available"
  );
  const qemuInstalled = computed(
    () => (host()?.services ?? []).find((s) => s.name === "qemu")?.state === "available"
  );
  const idError = computed(() => {
    const raw = props.id();
    return raw.trim() ? validateWorkloadId(raw) : null;
  });
  const idSuggestion = computed(() => {
    const raw = props.id();
    if (!raw.trim() || !validateWorkloadId(raw)) return "";
    const s = sanitizeWorkloadId(raw);
    return s && !validateWorkloadId(s) && s !== raw.trim() ? s : "";
  });
  const isIsoSelected = computed(
    () => props.kind() === "vm" && props.image().trim().toLowerCase().endsWith(".iso")
  );

  function selectKind(next: WorkloadKindChoice) {
    props.kind.set(next);
    if (next === "oci") {
      if (!props.image().trim() || props.image().toLowerCase().endsWith(".iso")) {
        props.image.set("nginx:alpine");
      }
    } else if (next === "vm") {
      props.image.set(props.vmAllChoices()[0] || "");
    } else {
      props.template.set(props.lxcAllChoices()[0] || "");
    }
  }

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 16px">
      <div class="create-section-head">
        <span class="step-badge">1</span>
        <div>
          <div class="panel-title">Runtime &amp; Image</div>
          <div class="panel-sub">Choose a virtualization runtime, ID, and boot image.</div>
        </div>
      </div>

      <div class="runtime-cards">
        <button
          type="button"
          class={() => (props.kind() === "vm" ? "runtime-card active" : "runtime-card")}
          onClick={() => selectKind("vm")}
        >
          <span class="runtime-card-title">
            <Server size={15} color="#8b7cf6" />
            <span>Virtual Machine</span>
          </span>
          <span class="runtime-card-desc">Full KVM guest with cloud-init, snapshots &amp; PCI passthrough.</span>
        </button>
        <button
          type="button"
          class={() => (props.kind() === "lxc" ? "runtime-card active" : "runtime-card")}
          onClick={() => selectKind("lxc")}
        >
          <span class="runtime-card-title">
            <Box size={15} color="#34d399" />
            <span>LXC Container</span>
          </span>
          <span class="runtime-card-desc">Lightweight Linux system container sharing the host kernel.</span>
        </button>
        <button
          type="button"
          class={() => (props.kind() === "oci" ? "runtime-card active" : "runtime-card")}
          onClick={() => selectKind("oci")}
        >
          <span class="runtime-card-title">
            <Layers size={15} color="#7dd3fc" />
            <span>OCI Container</span>
          </span>
          <span class="runtime-card-desc">Run Docker / OCI application images via containerd.</span>
        </button>
      </div>

      <div class="field">
        <div class="row" style="justify-content: space-between; align-items: center; gap: 8px">
          <label class="field-label">Workload ID</label>
          <Show when={() => Boolean(idSuggestion())}>
            {() => (
              <button
                type="button"
                class="preset-chip"
                style="padding: 2px 9px; font-size: 11px"
                onClick={() => props.id.set(idSuggestion())}
              >
                {() => `Use "${idSuggestion()}"`}
              </button>
            )}
          </Show>
        </div>
        <input
          class="input mono"
          placeholder="media_server"
          value={props.id}
          onInput={(e: Event) => props.id.set((e.target as HTMLInputElement).value)}
        />
        <Show
          when={() => Boolean(idError())}
          fallback={
            <Show when={() => Boolean(props.id().trim())}>
              {() => (
                <span class="panel-sub" style="color: var(--sage); display: inline-flex; align-items: center; gap: 5px">
                  <Check size={12} />
                  <span class="mono">{() => `${props.id().trim()} is valid`}</span>
                </span>
              )}
            </Show>
          }
        >
          {() => (
            <span class="panel-sub" style="color: var(--rose)">
              {idError}
            </span>
          )}
        </Show>
      </div>

      <Show when={() => props.kind() === "vm"}>
        {() => (
          <>
            <div class="field" style="gap: 8px">
              <label class="field-label">Hypervisor Engine</label>
              <div class="runtime-cards-2">
                <button
                  type="button"
                  class={() =>
                    props.vmm() === "cloud_hypervisor" ? "runtime-card active" : "runtime-card"
                  }
                  onClick={() => props.vmm.set("cloud_hypervisor")}
                >
                  <span class="runtime-card-title" style="justify-content: space-between; width: 100%">
                    <span class="row" style="gap: 7px">
                      <Cpu size={14} color="#8b7cf6" />
                      <span>Cloud Hypervisor</span>
                    </span>
                    <span class={() => (chInstalled() ? "badge badge-sage" : "badge badge-muted")}>
                      {() => (chInstalled() ? "Ready" : "Missing")}
                    </span>
                  </span>
                  <span class="runtime-card-desc">Fast · Headless · Instant RAM sleep (&le; 8 GiB).</span>
                </button>
                <button
                  type="button"
                  class={() => (props.vmm() === "qemu" ? "runtime-card active" : "runtime-card")}
                  onClick={() => props.vmm.set("qemu")}
                >
                  <span class="runtime-card-title" style="justify-content: space-between; width: 100%">
                    <span class="row" style="gap: 7px">
                      <Server size={14} color="#fbbf24" />
                      <span>QEMU / KVM</span>
                    </span>
                    <span class={() => (qemuInstalled() ? "badge badge-sage" : "badge badge-muted")}>
                      {() => (qemuInstalled() ? "Ready" : "Missing")}
                    </span>
                  </span>
                  <span class="runtime-card-desc">GUI / VNC display · ISO installers · Live disk grow.</span>
                </button>
              </div>
            </div>

            <Show
              when={() =>
                (props.vmm() === "cloud_hypervisor" && !chInstalled()) ||
                (props.vmm() === "qemu" && !qemuInstalled())
              }
            >
              {() => (
                <div
                  class="kv-item"
                  style="flex-direction: row; align-items: center; justify-content: space-between; border-color: var(--accent-border)"
                >
                  <span class="panel-sub">
                    {() =>
                      props.vmm() === "cloud_hypervisor"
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
                            props.vmm() === "cloud_hypervisor" ? "cloud-hypervisor" : "qemu"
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

            <div class="field">
              <div class="row" style="justify-content: space-between; align-items: center; gap: 8px">
                <label class="field-label">Base Image / ISO</label>
                <Show when={isIsoSelected}>
                  {() => <span class="badge badge-accent">ISO installer — auto-switched to QEMU / KVM</span>}
                </Show>
              </div>
              <select
                class="input mono"
                ref={bindSelectValue(props.image, props.vmAllChoices)}
                value={props.image}
                onChange={(e: Event) => {
                  const val = (e.target as HTMLSelectElement).value;
                  props.image.set(val);
                  if (val.toLowerCase().endsWith(".iso")) {
                    props.vmm.set("qemu");
                  }
                }}
              >
                <Show when={() => props.vmLocalChoices().length > 0}>
                  {() => (
                    <optgroup label="Ready Locally">
                      <For<{ name: string; label: string }>
                        each={props.vmLocalChoices}
                        by={(item) => item.name}
                      >
                        {(item) => <option value={item.name}>{item.label}</option>}
                      </For>
                    </optgroup>
                  )}
                </Show>
                <Show when={() => props.vmCatalogChoices().length > 0}>
                  {() => (
                    <optgroup label="Catalog (pull in Storage if missing)">
                      <For<{ id: string; label: string }>
                        each={props.vmCatalogChoices}
                        by={(item) => item.id}
                      >
                        {(item) => <option value={item.id}>{item.label}</option>}
                      </For>
                    </optgroup>
                  )}
                </Show>
              </select>
            </div>
          </>
        )}
      </Show>

      <Show when={() => props.kind() === "lxc"}>
        {() => (
          <>
            <div class="field-row" style="align-items: flex-end">
              <div class="field">
                <label class="field-label">LXC Template</label>
                <Show
                  when={() => props.lxcAllChoices().length > 0}
                  fallback={
                    <input
                      class="input mono"
                      placeholder="debian-12"
                      value={props.template}
                      onInput={(e: Event) => props.template.set((e.target as HTMLInputElement).value)}
                    />
                  }
                >
                  {() => (
                    <select
                      class="input mono"
                      ref={bindSelectValue(props.template, props.lxcAllChoices)}
                      value={props.template}
                      onChange={(e: Event) =>
                        props.template.set((e.target as HTMLSelectElement).value)
                      }
                    >
                      <Show when={() => props.lxcLocalChoices().length > 0}>
                        {() => (
                          <optgroup label="Ready Locally">
                            <For<{ name: string; label: string }>
                              each={props.lxcLocalChoices}
                              by={(item) => item.name}
                            >
                              {(item) => <option value={item.name}>{item.label}</option>}
                            </For>
                          </optgroup>
                        )}
                      </Show>
                      <Show when={() => props.lxcCatalogChoices().length > 0}>
                        {() => (
                          <optgroup label="Catalog (pull in Storage if missing)">
                            <For<{ id: string; label: string }>
                              each={props.lxcCatalogChoices}
                              by={(item) => item.id}
                            >
                              {(item) => <option value={item.id}>{item.label}</option>}
                            </For>
                          </optgroup>
                        )}
                      </Show>
                    </select>
                  )}
                </Show>
              </div>
              <div class="field" style="max-width: 240px">
                <label class="field-label">Custom Template Name (optional)</label>
                <input
                  class="input mono"
                  placeholder="debian-12"
                  value={props.template}
                  onInput={(e: Event) => props.template.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                class="row-check"
                checked={props.unprivileged}
                onChange={(e: Event) =>
                  props.unprivileged.set((e.target as HTMLInputElement).checked)
                }
              />
              <span>Unprivileged container (recommended)</span>
            </label>
          </>
        )}
      </Show>

      <Show when={() => props.kind() === "oci"}>
        {() => (
          <div class="field" style="gap: 8px">
            <label class="field-label">OCI Image</label>
            <input
              class="input mono"
              placeholder="nginx:alpine"
              value={props.image}
              onInput={(e: Event) => props.image.set((e.target as HTMLInputElement).value)}
            />
            <Show when={() => props.ociSuggestions().length > 0}>
              {() => (
                <div class="preset-chips">
                  <For<string> each={props.ociSuggestions} by={(img) => img}>
                    {(img) => (
                      <button
                        type="button"
                        class={() => (props.image() === img ? "preset-chip active" : "preset-chip")}
                        onClick={() => props.image.set(img)}
                      >
                        {img}
                      </button>
                    )}
                  </For>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
}

export function buildImageGroups(kind: "vm" | "lxc") {
  const local = storage().local_images.filter((img) =>
    kind === "vm" ? img.kind === "vm-image" || img.kind === "iso" : img.kind === "lxc-template"
  );
  const localNames = new Set(local.map((i) => i.name));
  const localChoices = local.map((img) => ({
    name: img.name,
    label: `${img.name} (${fmtMem(img.size_bytes)})`
  }));
  const catalogChoices = storage()
    .catalog.filter((c) => c.kind === kind && !localNames.has(c.id))
    .map((c) => ({ id: c.id, label: c.label && c.label !== c.id ? `${c.id} — ${c.label}` : c.id }));
  const allChoices = [...localChoices.map((l) => l.name), ...catalogChoices.map((c) => c.id)];
  return { localChoices, catalogChoices, allChoices };
}
