import { effect } from "@epoch32/visage";

/**
 * Keeps an HTMLSelectElement's `.value` synchronized with a reactive getter even when
 * its `<option>` children are rendered dynamically via `<For>` or inside eagerly-mounted modals.
 */
export function bindSelectValue(
  value: () => string,
  ...deps: Array<() => unknown>
): (el: HTMLSelectElement) => void {
  return (el: HTMLSelectElement) => {
    effect(() => {
      const target = value();
      for (const dep of deps) dep();
      queueMicrotask(() => {
        if (el.value !== target) {
          el.value = target;
        }
      });
    });
  };
}
