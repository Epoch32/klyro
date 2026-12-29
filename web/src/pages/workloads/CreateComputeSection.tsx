import { computed, For, Show, type WritableSignal } from "@epoch32/visage";
import type { WorkloadKindChoice } from "./CreateRuntimeSection";

const VCPU_PRESETS = ["1", "2", "4", "8", "16"];
const MEMORY_PRESETS = ["512MiB", "1GiB", "2GiB", "4GiB", "8GiB", "16GiB"];

export function parseMemoryGiB(raw: string): number | null {
  const m = /^\s*(\d+(?:\.\d+)?)\s*([a-zA-Z]*)\s*$/.exec(raw);
  if (!m) return null;
  const val = Number(m[1]);
  if (!Number.isFinite(val) || val <= 0) return null;
  const unit = m[2].toLowerCase();
  if (!unit || unit === "g" || unit === "gb" || unit === "gib") return val;
  if (unit === "m" || unit === "mb" || unit === "mib") return val / 1024;
  if (unit === "t" || unit === "tb" || unit === "tib") return val * 1024;
  return null;
}

export function CreateComputeSection(props: {
  kind: () => WorkloadKindChoice;
  vmm: () => string;
  vcpus: WritableSignal<string>;
  memory: WritableSignal<string>;
}) {
  const memError = computed(() => {
    const raw = props.memory().trim();
    if (!raw) return "Memory size is required (e.g. 2GiB, 512MiB).";
    return parseMemoryGiB(raw) === null ? "Use units like 512MiB, 2GiB, or 8GiB." : null;
  });

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 16px">
      <div class="create-section-head">
        <span class="step-badge">2</span>
        <div>
          <div class="panel-title">Compute Sizing</div>
          <div class="panel-sub">Pick a preset or enter custom vCPU and memory limits.</div>
        </div>
      </div>

      <div class="field" style="gap: 8px">
        <label class="field-label">vCPUs</label>
        <div class="row" style="gap: 10px; align-items: center; flex-wrap: wrap">
          <div class="preset-chips">
            <For<string> each={() => VCPU_PRESETS} by={(v) => v}>
              {(v) => (
                <button
                  type="button"
                  class={() => (props.vcpus().trim() === v ? "preset-chip active" : "preset-chip")}
                  onClick={() => props.vcpus.set(v)}
                >
                  {`${v} vCPU`}
                </button>
              )}
            </For>
          </div>
          <input
            class="input mono"
            type="number"
            min={1}
            max={128}
            style="width: 96px"
            aria-label="Custom vCPUs"
            value={props.vcpus}
            onInput={(e: Event) => props.vcpus.set((e.target as HTMLInputElement).value)}
          />
        </div>
      </div>

      <div class="field" style="gap: 8px">
        <label class="field-label">Memory</label>
        <div class="row" style="gap: 10px; align-items: center; flex-wrap: wrap">
          <div class="preset-chips">
            <For<string> each={() => MEMORY_PRESETS} by={(m) => m}>
              {(m) => (
                <button
                  type="button"
                  class={() =>
                    props.memory().trim().toLowerCase() === m.toLowerCase()
                      ? "preset-chip active"
                      : "preset-chip"
                  }
                  onClick={() => props.memory.set(m)}
                >
                  {m}
                </button>
              )}
            </For>
          </div>
          <input
            class="input mono"
            style="width: 120px"
            placeholder="2GiB"
            aria-label="Custom Memory"
            value={props.memory}
            onInput={(e: Event) => props.memory.set((e.target as HTMLInputElement).value)}
          />
        </div>
        <Show when={() => Boolean(memError())}>
          {() => (
            <span class="panel-sub" style="color: var(--rose)">
              {memError}
            </span>
          )}
        </Show>
      </div>

      <Show when={() => props.kind() === "vm"}>
        {() => {
          const memGib = parseMemoryGiB(props.memory());
          const overThreshold = memGib !== null && memGib > 8;
          if (props.vmm() === "qemu") {
            return (
              <div class="panel-sub">
                Sleep note: QEMU VMs use disk-only sleep (cold boot on wake-on-ping). Switch to
                Cloud Hypervisor (&le; 8 GiB RAM) for sub-second RAM restore.
              </div>
            );
          }
          if (overThreshold) {
            return (
              <div class="warn-banner" style="padding: 9px 12px; font-size: 12.5px">
                Sleep &amp; wake-on-ping are disabled for VMs over 8 GiB RAM (fast RAM snapshotting
                and instant wake are supported up to 8 GiB).
              </div>
            );
          }
          return (
            <div class="panel-sub">
              Sleep note: Instant sleep &amp; sub-second wake-on-ping are enabled up to 8 GiB RAM.
            </div>
          );
        }}
      </Show>
    </section>
  );
}
