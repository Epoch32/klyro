import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { FileText, RefreshCw, Save, Search } from "lucide-react";
import { gamesApi, type EditableFileEntry } from "../../api/games";
import { canOperate } from "../../store";
import {
  applyConfigFieldEdit,
  parseConfigContent,
  type ParsedConfigField
} from "./configParser";

export function GameFilesTab(props: {
  serverId: string;
  files: () => EditableFileEntry[];
  onRefresh: () => Promise<void>;
}) {
  const selectedPath = signal<string | null>(null);
  const content = signal("");
  const loading = signal(false);
  const saving = signal(false);
  const dirty = signal(false);
  const viewMode = signal<"form" | "raw">("form");
  const filter = signal("");

  const parsedFields = computed<ParsedConfigField[]>(() => {
    const p = selectedPath();
    if (!p) return [];
    return parseConfigContent(p, content());
  });

  const filteredFields = computed<ParsedConfigField[]>(() => {
    const q = filter().trim().toLowerCase();
    const all = parsedFields();
    if (!q) return all;
    return all.filter(
      (f) =>
        f.key.toLowerCase().includes(q) ||
        f.section.toLowerCase().includes(q) ||
        f.value.toLowerCase().includes(q)
    );
  });

  async function openFile(path: string) {
    loading.set(true);
    try {
      const res = await gamesApi.readFile(props.serverId, path);
      selectedPath.set(res.path);
      content.set(res.content);
      dirty.set(false);
      filter.set("");
      const parsed = parseConfigContent(res.path, res.content);
      viewMode.set(parsed.length > 0 ? "form" : "raw");
    } catch (err: any) {
      toast.error(err?.message || "Failed to open config file");
    } finally {
      loading.set(false);
    }
  }

  const hasParsedFields = computed(() => parsedFields().length > 0);
  const showFormMode = computed(() => viewMode() === "form" && parsedFields().length > 0);
  const fieldValueById = (id: string, fallback: string) =>
    parsedFields().find((x) => x.id === id)?.value ?? fallback;

  function updateField(field: ParsedConfigField, nextValue: string) {
    const live = parsedFields().find((x) => x.id === field.id) ?? field;
    const updated = applyConfigFieldEdit(content(), live, nextValue);
    content.set(updated);
    dirty.set(true);
  }

  async function saveFile() {
    const p = selectedPath();
    if (!p) return;
    saving.set(true);
    try {
      await gamesApi.writeFile(props.serverId, p, content());
      dirty.set(false);
      await props.onRefresh();
      toast.success(`Saved ${p} (restart server to apply changes)`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save file");
    } finally {
      saving.set(false);
    }
  }

  return (
    <div style="display: grid; grid-template-columns: 270px minmax(0, 1fr); gap: 16px; align-items: start">
      <section class="table-shell">
        <div class="table-bar">
          <div class="panel-title">Config Files</div>
          <button
            type="button"
            class="btn btn-ghost btn-icon"
            title="Refresh file list"
            onClick={() => void props.onRefresh()}
          >
            <RefreshCw size={13} />
          </button>
        </div>
        <div style="display: flex; flex-direction: column; padding: 8px; gap: 3px; max-height: 500px; overflow-y: auto">
          <For<EditableFileEntry>
            each={props.files}
            by={(f) => `${f.rel_path}:${f.size_bytes}`}
            fallback={
              <div class="empty" style="padding: 18px 10px">
                Start the server once to generate game config files (.ini, .cfg, .xml, .json, .txt).
              </div>
            }
          >
            {(f) => (
              <button
                type="button"
                class={() =>
                  selectedPath() === f.rel_path ? "nav-link active" : "nav-link"
                }
                style="border: none; text-align: left; cursor: pointer; padding: 7px 10px"
                onClick={() => void openFile(f.rel_path)}
              >
                <span class="row" style="gap: 7px; min-width: 0">
                  <FileText size={13} />
                  <span class="mono truncate" title={f.rel_path}>
                    {f.rel_path}
                  </span>
                </span>
              </button>
            )}
          </For>
        </div>
      </section>

      <section class="panel">
        <Show
          when={() => selectedPath() !== null}
          fallback={<div class="empty">Select a config file on the left.</div>}
        >
          {() => (
            <>
              <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
                <div>
                  <div class="panel-title mono">{() => selectedPath() ?? ""}</div>
                  <div class="panel-sub">
                    {() =>
                      dirty()
                        ? "Unsaved changes — click Save to write to disk."
                        : parsedFields().length > 0
                          ? `Detected ${parsedFields().length} configurable options.`
                          : "Raw text file."
                    }
                  </div>
                </div>
                <div class="row" style="gap: 8px">
                  <Show when={hasParsedFields}>
                    {() => (
                      <div class="row" style="gap: 4px">
                        <button
                          type="button"
                          class="v-tab-trigger"
                          data-state={() => (viewMode() === "form" ? "active" : "inactive")}
                          onClick={() => viewMode.set("form")}
                        >
                          Form
                        </button>
                        <button
                          type="button"
                          class="v-tab-trigger"
                          data-state={() => (viewMode() === "raw" ? "active" : "inactive")}
                          onClick={() => viewMode.set("raw")}
                        >
                          Raw
                        </button>
                      </div>
                    )}
                  </Show>
                  <Show when={canOperate}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        disabled={() => saving() || !dirty()}
                        onClick={() => void saveFile()}
                      >
                        <Save size={12} />
                        <span>{() => (saving() ? "Saving…" : "Save File")}</span>
                      </button>
                    )}
                  </Show>
                </div>
              </div>

              <Show when={loading}>
                {() => <div class="panel-sub">Loading file…</div>}
              </Show>

              <Show
                when={showFormMode}
                fallback={
                  <textarea
                    class="textarea mono"
                    style="min-height: 420px"
                    value={content}
                    onInput={(e: Event) => {
                      content.set((e.target as HTMLTextAreaElement).value);
                      dirty.set(true);
                    }}
                  />
                }
              >
                {() => (
                  <div style="display: flex; flex-direction: column; gap: 12px">
                    <div class="row" style="position: relative">
                      <Search
                        size={13}
                        color="#848494"
                        style="position: absolute; left: 10px; pointer-events: none"
                      />
                      <input
                        class="input"
                        style="width: 100%; padding-left: 30px"
                        placeholder="Filter settings by name, section, or value…"
                        value={filter}
                        onInput={(e: Event) => filter.set((e.target as HTMLInputElement).value)}
                      />
                    </div>

                    <div class="form-grid" style="max-height: 440px; overflow-y: auto; padding-right: 4px">
                      <For<ParsedConfigField>
                        each={filteredFields}
                        by={(f) => `${selectedPath() ?? ""}:${f.id}:${f.kind}`}
                        fallback={
                          <div class="empty" style="grid-column: 1 / -1">
                            No settings match your filter.
                          </div>
                        }
                      >
                        {(f) => (
                          <div class="field">
                            <label class="field-label">
                              <span>{f.key}</span>
                              {f.section !== "General" && f.section !== "PalWorldSettings" ? (
                                <span class="panel-sub mono" style="margin-left: 6px; font-weight: 500">
                                  {f.section}
                                </span>
                              ) : null}
                            </label>
                            {f.kind === "bool" ? (
                              <label class="row" style="gap: 8px; padding: 6px 0; cursor: pointer">
                                <input
                                  type="checkbox"
                                  checked={() => fieldValueById(f.id, f.value).toLowerCase() === "true"}
                                  onChange={(e: Event) =>
                                    updateField(
                                      f,
                                      (e.target as HTMLInputElement).checked ? "true" : "false"
                                    )
                                  }
                                />
                                <span class="mono" style="font-size: 12.5px">
                                  {() =>
                                    fieldValueById(f.id, f.value).toLowerCase() === "true"
                                      ? "Enabled"
                                      : "Disabled"
                                  }
                                </span>
                              </label>
                            ) : (
                              <input
                                class="input mono"
                                type={f.kind === "number" ? "number" : "text"}
                                step={f.kind === "number" ? "any" : undefined}
                                value={() => fieldValueById(f.id, f.value)}
                                onInput={(e: Event) =>
                                  updateField(f, (e.target as HTMLInputElement).value)
                                }
                              />
                            )}
                          </div>
                        )}
                      </For>
                    </div>
                  </div>
                )}
              </Show>
            </>
          )}
        </Show>
      </section>
    </div>
  );
}
