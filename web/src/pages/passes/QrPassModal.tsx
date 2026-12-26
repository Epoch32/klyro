import { computed, Show } from "@epoch32/visage";
import { type GuestPassSummary, passShareUrl } from "../../api/passes";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";

export function QrPassModal(props: {
  pass: () => GuestPassSummary | null;
  qrSvg: () => { viewBox: string; path: string } | null;
  onClose: () => void;
}) {
  const open = computed(() => Boolean(props.pass()));

  return (
    <Modal open={open} onOpenChange={(v) => !v && props.onClose()} size="sm">
      {() => (
        <div class="col" style="gap: 12px; align-items: center; text-align: center">
          <div class="v-dialog-title">{() => props.pass()?.label}</div>
          <Show when={() => Boolean(props.qrSvg())}>
            {() => (
              <div style="background: #fff; padding: 12px; border-radius: 12px; width: 220px; height: 220px; margin: 0 auto">
                <svg
                  viewBox={props.qrSvg()!.viewBox}
                  shape-rendering="crispEdges"
                  style="width: 100%; height: 100%; display: block"
                >
                  <path d={props.qrSvg()!.path} fill="#0b0f17" />
                </svg>
              </div>
            )}
          </Show>
          <Show when={() => Boolean(props.pass())}>
            {() => <CopyChip value={passShareUrl(props.pass()!)} label="Copy Link" />}
          </Show>
        </div>
      )}
    </Modal>
  );
}
