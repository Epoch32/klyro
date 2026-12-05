import { signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Check, Copy } from "lucide-react";

export function CopyChip(props: { value: string; label?: string; quiet?: boolean }) {
  const copied = signal(false);

  async function onCopy(e: MouseEvent) {
    e.stopPropagation();
    e.preventDefault();
    if (!props.value) return;
    try {
      await navigator.clipboard.writeText(props.value);
      copied.set(true);
      if (!props.quiet) {
        toast.info(`Copied ${props.value}`);
      }
      setTimeout(() => copied.set(false), 1600);
    } catch {
      toast.error("Clipboard copy unavailable");
    }
  }

  return (
    <button
      type="button"
      class={() => (copied() ? "copy-chip copied" : "copy-chip")}
      title={`Copy ${props.value}`}
      onClick={(e: MouseEvent) => void onCopy(e)}
    >
      <span>{props.label ?? props.value}</span>
      <span class="copy-chip-icon">
        {() => (copied() ? <Check size={12} /> : <Copy size={12} />)}
      </span>
    </button>
  );
}
