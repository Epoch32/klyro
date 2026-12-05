import { Dialog, DialogContent, DialogOverlay } from "@epoch32/visage/ui";

export function Modal(props: {
  open: () => boolean;
  onOpenChange: (open: boolean) => void;
  size?: "sm" | "md" | "wide";
  children: () => any;
}) {
  const contentClass =
    props.size === "wide"
      ? "v-dialog v-dialog-wide"
      : props.size === "sm"
        ? "v-dialog v-dialog-sm"
        : "v-dialog";

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      {() => (
        <>
          <DialogOverlay class="v-dialog-overlay" />
          <DialogContent class={contentClass}>{() => props.children()}</DialogContent>
        </>
      )}
    </Dialog>
  );
}
