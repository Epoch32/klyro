import { signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Check, Copy } from "lucide-react";

export function CopyChip(props: {
  value: string | (() => string);
  label?: string | (() => string);
  quiet?: boolean;
}) {
  const copied = signal(false);

  function resolveValue(): string {
    return typeof props.value === "function" ? props.value() : props.value;
  }

  function resolveLabel(): string {
    if (props.label === undefined) return resolveValue();
    return typeof props.label === "function" ? props.label() : props.label;
  }

  async function onCopy(e: MouseEvent) {
    e.stopPropagation();
    e.preventDefault();
    const val = resolveValue();
    if (!val) return;
    try {
      await navigator.clipboard.writeText(val);
      copied.set(true);
      if (!props.quiet) {
        toast.info(`Copied ${val}`);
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
      title={() => `Copy ${resolveValue()}`}
      onClick={(e: MouseEvent) => void onCopy(e)}
    >
      <span>{() => resolveLabel()}</span>
      <span class="copy-chip-icon">
        {() => (copied() ? <Check size={12} /> : <Copy size={12} />)}
      </span>
    </button>
  );
}
