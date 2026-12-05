import { Keyboard } from "lucide-react";
import { shortcutsOpen } from "../store";
import { Modal } from "./Modal";

const SHORTCUTS: [string, string][] = [
  ["⌘K / Ctrl+K", "Open Command Palette"],
  ["?", "Toggle Keyboard Shortcuts"],
  ["g then o", "Go to Overview"],
  ["g then w", "Go to Workloads"],
  ["g then m", "Go to Machines"],
  ["g then n", "Go to Networking"],
  ["g then s", "Go to Storage & Images"],
  ["g then l", "Go to Cloud Offload"],
  ["g then c", "Go to Console"],
  ["g then ,", "Go to Settings"],
  ["Esc", "Close dialog / drawer / fullscreen"]
];

export function ShortcutHelpDialog() {
  return (
    <Modal open={shortcutsOpen} onOpenChange={(v) => shortcutsOpen.set(v)}>
      {() => (
        <div class="dialog-form">
          <div class="dialog-head">
            <div class="row" style="gap: 9px">
              <Keyboard size={16} color="#b4a7e8" />
              <div>
                <h2 class="panel-title">Keyboard Shortcuts</h2>
                <p class="panel-sub">Navigate Nexus without leaving the keyboard.</p>
              </div>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => shortcutsOpen.set(false)}
            >
              ✕
            </button>
          </div>

          <div class="shortcut-grid">
            {SHORTCUTS.map(([keys, desc]) => (
              <div class="shortcut-row">
                <span>{desc}</span>
                <span class="kbd">{keys}</span>
              </div>
            ))}
          </div>

          <div class="dialog-foot">
            <button
              type="button"
              class="btn btn-primary btn-sm"
              onClick={() => shortcutsOpen.set(false)}
            >
              Done
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}
