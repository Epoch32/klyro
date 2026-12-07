declare module "lucide-react" {
  import type { IconProps } from "@epoch32/visage/ui";
  type LucideIcon = (props?: IconProps) => any;
  const icons: Record<keyof typeof import("lucide"), LucideIcon>;
  export = icons;
}
