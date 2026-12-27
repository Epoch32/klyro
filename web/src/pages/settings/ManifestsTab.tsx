import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  CheckCircle2,
  Copy,
  Download,
  FileCode2,
  Plus,
  Sparkles,
  Trash2,
  Upload
} from "lucide-react";
import { api, type WorkloadItem } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { isAdmin, refreshCore, workloads } from "../../store";
import { downloadBlob } from "../../utils/format";

interface ManifestFile {
  id: string;
  path: string;
  content: string;
}

interface DiagnosticRow {
  severity: string;
  file: string;
  subject: string;
  message: string;
}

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
template = "debian-12.tar.xz"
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
vmm = "cloud_hypervisor"
image = "debian-12-cloud.qcow2"
network = "sdn.default"

[workload.app_vm.resources]
vcpus = 2
memory = "2GiB"
`
  }
};

function sanitizeTomlKey(name: string): string {
  return name.toLowerCase().replace(/[^a-z0-9_]/g, "_");
}

function normalizeWorkloadKind(raw: string): { kind: "vm" | "lxc" | "oci"; vmm?: string } {
  const lower = raw.toLowerCase();
  if (lower.startsWith("vm")) {
    if (lower.includes("cloud-hypervisor") || lower.includes("cloud_hypervisor")) {
      return { kind: "vm", vmm: "cloud_hypervisor" };
    }
    if (lower.includes("qemu")) {
      return { kind: "vm", vmm: "qemu" };
    }
    return { kind: "vm" };
  }
  if (lower.startsWith("lxc")) return { kind: "lxc" };
  return { kind: "oci" };
}

function extractImageFromCommandLine(cmd: string, kind: "vm" | "lxc" | "oci"): string | null {
  if (!cmd) return null;
  if (kind === "vm") {
    const ch = cmd.match(/--disk\s+[^\s]*path=([^\s,]+)/);
    if (ch?.[1]) {
      const full = ch[1];
      return full.includes("/") ? full.split("/").pop() ?? full : full;
    }
    const qemu = cmd.match(/-drive\s+[^\s]*file=([^\s,]+)/);
    if (qemu?.[1]) {
      const full = qemu[1];
      return full.includes("/") ? full.split("/").pop() ?? full : full;
    }
  }
  return null;
}

function exportLiveClusterToml(items: WorkloadItem[]): string {
  const lines: string[] = ['schema_version = "v1"', ""];
  for (const w of items) {
    const key = sanitizeTomlKey(w.id);
    const { kind, vmm } = normalizeWorkloadKind(w.kind);
    const imageOrTemplate = w.image || extractImageFromCommandLine(w.command_line, kind) || "";
    const network = w.network || "sdn.default";
    const memMib = Math.max(64, Math.round((w.memory_bytes || 0) / (1024 * 1024)) || 512);
    lines.push(`[workload.${key}]`);
    lines.push(`kind = "${kind}"`);
    if (vmm) lines.push(`vmm = "${vmm}"`);
    if (kind === "lxc") {
      lines.push(`template = "${imageOrTemplate}"`);
    } else {
      lines.push(`image = "${imageOrTemplate}"`);
    }
    if (w.dns_name) lines.push(`dns_name = "${w.dns_name}"`);
    lines.push(`network = "${network}"`);
    lines.push("");
    lines.push(`[workload.${key}.resources]`);
    lines.push(`vcpus = ${w.vcpus || 1}`);
    lines.push(`memory = "${memMib}MiB"`);
    lines.push("");
  }
  return lines.join("\n");
}

let nextId = 1;
function makeFile(path: string, content: string): ManifestFile {
  return { id: `mf-${nextId++}`, path, content };
}

export function ManifestsTab() {
  const files = signal<ManifestFile[]>([makeFile(TEMPLATES.oci.file, TEMPLATES.oci.toml)]);
  const activeId = signal<string>(files()[0].id);
  const manifestBusy = signal(false);
  const lastValidated = signal(false);
  const diagnostics = signal<DiagnosticRow[]>([]);

  const activeFile = computed<ManifestFile | null>(
    () => files().find((f) => f.id === activeId()) ?? files()[0] ?? null
  );
  const lineCount = computed(() => {
    const c = activeFile()?.content ?? "";
    return c ? c.split("\n").length : 0;
  });

  function updateActive(patch: Partial<Pick<ManifestFile, "path" | "content">>) {
    const id = activeFile()?.id;
    if (!id) return;
    files.update((list) => list.map((f) => (f.id === id ? { ...f, ...patch } : f)));
    lastValidated.set(false);
  }

  function addTemplate(key: string) {
    const tpl = TEMPLATES[key];
    if (!tpl) return;
    const f = makeFile(tpl.file, tpl.toml);
    files.update((list) => [...list, f]);
    activeId.set(f.id);
    diagnostics.set([]);
    lastValidated.set(false);
  }

  function addBlankFile() {
    const f = makeFile(`manifest-${files().length + 1}.toml`, 'schema_version = "v1"\n');
    files.update((list) => [...list, f]);
    activeId.set(f.id);
    lastValidated.set(false);
  }

  function removeFile(id: string) {
    if (files().length <= 1) return;
    files.update((list) => list.filter((f) => f.id !== id));
    if (activeId() === id) {
      activeId.set(files()[0]?.id ?? "");
    }
    lastValidated.set(false);
  }

  function handleExportLive() {
    const items = workloads();
    if (items.length === 0) {
      toast.info("No active workloads found to export");
      return;
    }
    const f = makeFile("cluster-live.toml", exportLiveClusterToml(items));
    files.update((list) => [...list, f]);
    activeId.set(f.id);
    lastValidated.set(false);
    toast.success(`Exported ${items.length} workloads into cluster-live.toml`);
  }

  async function handleImportFiles(e: Event) {
    const picked = Array.from((e.target as HTMLInputElement).files ?? []);
    if (picked.length === 0) return;
    const added: ManifestFile[] = [];
    for (const file of picked) {
      added.push(makeFile(file.name, await file.text()));
    }
    files.update((list) => [...list, ...added]);
    activeId.set(added[added.length - 1].id);
    lastValidated.set(false);
    toast.success(`Imported ${added.length} manifest file${added.length === 1 ? "" : "s"}`);
    (e.target as HTMLInputElement).value = "";
  }

  async function handleCopy() {
    const cur = activeFile();
    if (!cur) return;
    try {
      await navigator.clipboard.writeText(cur.content);
      toast.success(`Copied ${cur.path}`);
    } catch {
      toast.error("Clipboard write failed");
    }
  }

  function handleDownload() {
    const cur = activeFile();
    if (!cur) return;
    downloadBlob(cur.path || "manifest.toml", cur.content, "application/toml");
  }

  async function handleManifestApply(dryRun: boolean) {
    const bundle = files().map((f) => ({
      path: f.path.trim() || "manifest.toml",
      toml_content: f.content
    }));
    if (!dryRun) {
      const ok = await askConfirm({
        title: `Apply ${bundle.length} manifest${bundle.length === 1 ? "" : "s"} to cluster?`,
        description:
          "Validates and commits all open TOML manifests atomically into Raft state.",
        confirmLabel: "Apply to Cluster"
      });
      if (!ok) return;
    }
    manifestBusy.set(true);
    lastValidated.set(false);
    diagnostics.set([]);
    try {
      const res = await api.applyManifests(bundle, dryRun);
      diagnostics.set(res.diagnostics || []);
      if (!res.ok) {
        toast.error("Validation failed — inspect diagnostics below");
      } else if (dryRun) {
        lastValidated.set(true);
        toast.success(
          `Validated ${bundle.length} file${bundle.length === 1 ? "" : "s"} with 0 issues`
        );
      } else {
        lastValidated.set(true);
        await refreshCore();
        toast.success(`Applied ${bundle.length} manifest(s) at Raft index #${res.raft_index ?? 0}`);
      }
    } catch (err: unknown) {
      toast.error(err instanceof Error ? err.message : "Manifest apply failed");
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
          <section class="panel" style="gap: 14px">
            <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
              <div class="row" style="gap: 8px">
                <FileCode2 size={15} color="#b4a7e8" />
                <div class="panel-title">Declarative TOML Manifests</div>
                <span class="badge badge-muted mono">{() => `${files().length} file(s)`}</span>
              </div>
              <div class="row" style="gap: 6px; flex-wrap: wrap">
                <button type="button" class="btn btn-sm" onClick={handleExportLive}>
                  <Sparkles size={12} />
                  <span>Snapshot Live Cluster</span>
                </button>
                <label class="btn btn-sm" style="cursor: pointer">
                  <Upload size={12} />
                  <span>Import .toml</span>
                  <input
                    type="file"
                    accept=".toml,text/plain"
                    multiple
                    style="display: none"
                    onChange={(e: Event) => void handleImportFiles(e)}
                  />
                </label>
                <For<[string, { file: string; label: string; toml: string }]>
                  each={() => Object.entries(TEMPLATES)}
                  by={([k]) => k}
                >
                  {([key, tpl]) => (
                    <button
                      type="button"
                      class="btn btn-ghost btn-sm"
                      onClick={() => addTemplate(key)}
                    >
                      {`+ ${tpl.label}`}
                    </button>
                  )}
                </For>
              </div>
            </div>

            <div class="row" style="gap: 6px; flex-wrap: wrap; border-bottom: 1px solid var(--border); padding-bottom: 8px">
              <For<ManifestFile> each={files} by={(f) => f.id}>
                {(f) => (
                  <div class="row" style="gap: 2px">
                    <button
                      type="button"
                      class={() => (activeId() === f.id ? "btn btn-sm btn-primary" : "btn btn-sm btn-ghost")}
                      onClick={() => activeId.set(f.id)}
                    >
                      <span class="mono">{f.path}</span>
                    </button>
                    <Show when={() => files().length > 1}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          title={`Close ${f.path}`}
                          onClick={() => removeFile(f.id)}
                        >
                          <Trash2 size={11} />
                        </button>
                      )}
                    </Show>
                  </div>
                )}
              </For>
              <button type="button" class="btn btn-ghost btn-sm" onClick={addBlankFile}>
                <Plus size={12} />
                <span>New</span>
              </button>
            </div>

            <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
              <div class="row" style="gap: 8px">
                <label class="field-label">Filename</label>
                <input
                  class="input mono"
                  style="width: 220px"
                  value={() => activeFile()?.path ?? ""}
                  onInput={(e: Event) => updateActive({ path: (e.target as HTMLInputElement).value })}
                />
                <span class="badge badge-muted mono">{() => `${lineCount()} lines`}</span>
              </div>
              <div class="row" style="gap: 6px; flex-wrap: wrap">
                <button type="button" class="btn btn-ghost btn-sm" onClick={() => void handleCopy()}>
                  <Copy size={12} />
                  <span>Copy</span>
                </button>
                <button type="button" class="btn btn-ghost btn-sm" onClick={handleDownload}>
                  <Download size={12} />
                  <span>Download</span>
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={manifestBusy}
                  onClick={() => void handleManifestApply(true)}
                >
                  Validate All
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
              style="min-height: 300px"
              value={() => activeFile()?.content ?? ""}
              onInput={(e: Event) => updateActive({ content: (e.target as HTMLTextAreaElement).value })}
            />

            <Show when={() => lastValidated() && diagnostics().length === 0}>
              {() => (
                <div
                  class="row"
                  style="gap: 8px; padding: 10px 14px; border-radius: 10px; background: var(--sage-soft); border: 1px solid rgba(158, 209, 178, 0.35); color: var(--sage); font-size: 13px; font-weight: 600"
                >
                  <CheckCircle2 size={15} />
                  <span>{() => `Cross-file validation passed for ${files().length} manifest(s) with 0 issues.`}</span>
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
