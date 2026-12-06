import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { CheckCircle2, FileCode2 } from "lucide-react";
import { api } from "../../api";
import { isAdmin, refreshCore } from "../../store";

const TEMPLATES: Record<string, { file: string; label: string; toml: string }> = {
  oci: {
    file: "workloads.toml",
    label: "OCI Container",
    toml: `schema_version = "v1"

[workload.demo_app]
kind = "oci"
image = "nginx:alpine"
network = "sdn.default"
dns_name = "demo.app.klyro"

[workload.demo_app.resources]
vcpus = 1
memory = "512MiB"
`
  },
  lxc: {
    file: "lxc-service.toml",
    label: "LXC Container",
    toml: `schema_version = "v1"

[workload.debian_ct]
kind = "lxc"
image = "debian-12.tar.xz"
network = "sdn.default"
dns_name = "debian.ct.klyro"

[workload.debian_ct.resources]
vcpus = 2
memory = "1GiB"
`
  },
  vm: {
    file: "vm-node.toml",
    label: "VM Workload",
    toml: `schema_version = "v1"

[workload.app_vm]
kind = "vm"
vmm = "cloud-hypervisor"
image = "debian-12-cloud.qcow2"
network = "sdn.default"

[workload.app_vm.resources]
vcpus = 2
memory = "2GiB"
`
  }
};

interface DiagnosticRow {
  severity: string;
  file: string;
  subject: string;
  message: string;
}

export function ManifestsTab() {
  const manifestName = signal(TEMPLATES.oci.file);
  const manifestToml = signal(TEMPLATES.oci.toml);
  const manifestBusy = signal(false);
  const lastValidated = signal(false);
  const diagnostics = signal<DiagnosticRow[]>([]);

  function loadTemplate(key: string) {
    const tpl = TEMPLATES[key];
    if (!tpl) return;
    manifestName.set(tpl.file);
    manifestToml.set(tpl.toml);
    diagnostics.set([]);
    lastValidated.set(false);
  }

  async function handleManifestApply(dryRun: boolean) {
    manifestBusy.set(true);
    lastValidated.set(false);
    try {
      const res = await api.applyManifests(
        [{ path: manifestName().trim() || "manifest.toml", toml_content: manifestToml() }],
        dryRun
      );
      diagnostics.set(res.diagnostics || []);
      if (!res.ok) {
        toast.error("Validation failed — inspect diagnostics below");
      } else if (dryRun) {
        lastValidated.set(true);
        toast.success("Schema & cross-file validation passed");
      } else {
        lastValidated.set(true);
        await refreshCore();
        toast.success(`Applied manifest atomically at Raft index #${res.raft_index ?? 0}`);
      }
    } catch (err: any) {
      toast.error(err?.message || "Manifest apply failed");
    } finally {
      manifestBusy.set(false);
    }
  }

  return (
    <Show
      when={isAdmin}
      fallback={
        <section class="panel">
          <div class="panel-title">Declarative TOML Manifests</div>
          <p class="panel-sub">
            Administrator permissions are required to validate or apply cluster manifests.
          </p>
        </section>
      }
    >
      {() => (
        <div style="display: flex; flex-direction: column; gap: 18px">
          <section class="panel">
            <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
              <div class="row" style="gap: 8px">
                <FileCode2 size={15} color="#b4a7e8" />
                <div>
                  <div class="panel-title">Declarative TOML Manifests</div>
                  <div class="panel-sub">
                    Schema-validated before committing atomically to the Raft control plane.
                  </div>
                </div>
              </div>
              <div class="row" style="gap: 6px">
                <span class="panel-sub">Example:</span>
                {Object.entries(TEMPLATES).map(([key, tpl]) => (
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onClick={() => loadTemplate(key)}
                  >
                    {tpl.label}
                  </button>
                ))}
              </div>
            </div>

            <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
              <div class="row" style="gap: 8px">
                <label class="field-label">Filename</label>
                <input
                  class="input mono"
                  style="width: 210px"
                  value={manifestName}
                  onInput={(e: Event) => manifestName.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="row" style="gap: 8px">
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={manifestBusy}
                  onClick={() => void handleManifestApply(true)}
                >
                  Validate (Dry Run)
                </button>
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={manifestBusy}
                  onClick={() => void handleManifestApply(false)}
                >
                  {() => (manifestBusy() ? "Applying…" : "Apply to Cluster")}
                </button>
              </div>
            </div>

            <textarea
              class="textarea mono"
              style="min-height: 280px"
              value={manifestToml}
              onInput={(e: Event) => {
                manifestToml.set((e.target as HTMLTextAreaElement).value);
                lastValidated.set(false);
              }}
            />

            <Show when={() => lastValidated() && diagnostics().length === 0}>
              {() => (
                <div
                  class="row"
                  style="gap: 8px; padding: 10px 14px; border-radius: 10px; background: var(--sage-soft); border: 1px solid rgba(158, 209, 178, 0.35); color: var(--sage); font-size: 13px; font-weight: 600"
                >
                  <CheckCircle2 size={15} />
                  <span>Schema and cross-file validation passed with 0 issues.</span>
                </div>
              )}
            </Show>

            <Show when={() => diagnostics().length > 0}>
              {() => (
                <div class="table-shell">
                  <table>
                    <thead>
                      <tr>
                        <th style="width: 100px">Severity</th>
                        <th style="width: 180px">Subject</th>
                        <th>Message</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For<DiagnosticRow>
                        each={diagnostics}
                        by={(d) => `${d.severity}:${d.file}:${d.subject}:${d.message}`}
                      >
                        {(d) => (
                          <tr>
                            <td>
                              <span
                                class={
                                  d.severity.toLowerCase() === "error"
                                    ? "badge badge-rose"
                                    : "badge badge-peach"
                                }
                              >
                                {d.severity}
                              </span>
                            </td>
                            <td class="mono panel-sub">{d.subject || d.file}</td>
                            <td class="mono">{d.message}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              )}
            </Show>
          </section>
        </div>
      )}
    </Show>
  );
}
