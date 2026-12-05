export function stateBadge(state: string): string {
  if (state === "running") return "badge badge-sage";
  if (state === "failed") return "badge badge-rose";
  return "badge badge-muted";
}

export function stateDot(state: string): string {
  if (state === "running") return "dot dot-sage";
  if (state === "failed") return "dot dot-rose";
  return "dot dot-dim";
}
