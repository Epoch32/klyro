export function stateBadge(state: string): string {
  if (state === "running") return "badge badge-sage";
  if (state === "sleeping") return "badge badge-accent";
  if (state === "failed") return "badge badge-rose";
  return "badge badge-muted";
}

export function stateDot(state: string): string {
  if (state === "running") return "dot dot-sage";
  if (state === "sleeping") return "dot dot-accent";
  if (state === "failed") return "dot dot-rose";
  return "dot dot-dim";
}
