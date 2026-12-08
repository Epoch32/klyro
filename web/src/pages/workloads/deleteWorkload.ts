import { toast } from "@epoch32/visage/ui";
import { api } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { refreshCore } from "../../store";

/** Prompts for confirmation and deletes a workload, refreshing core cluster state on success. */
export async function confirmAndDeleteWorkload(
  id: string,
  hooks?: {
    onStart?: () => void;
    onDeleted?: () => void;
    onFinally?: () => void;
  }
): Promise<boolean> {
  const ok = await askConfirm({
    title: `Delete workload '${id}'?`,
    description:
      "This stops the workload, removes it from Raft cluster state, and releases its SDN IP lease.",
    confirmLabel: "Delete Workload",
    danger: true,
    requireText: id
  });
  if (!ok) return false;
  hooks?.onStart?.();
  try {
    await api.deleteWorkload(id);
    hooks?.onDeleted?.();
    await refreshCore();
    toast.info(`Deleted workload '${id}'`);
    return true;
  } catch (err: any) {
    toast.error(err?.message || `Failed to delete '${id}'`);
    return false;
  } finally {
    hooks?.onFinally?.();
  }
}
