const SPECIAL_KEYS: Record<string, number> = {
  Backspace: 0xff08,
  Tab: 0xff09,
  Enter: 0xff0d,
  Escape: 0xff1b,
  Insert: 0xff63,
  Delete: 0xffff,
  Home: 0xff50,
  End: 0xff57,
  PageUp: 0xff55,
  PageDown: 0xff56,
  ArrowLeft: 0xff51,
  ArrowUp: 0xff52,
  ArrowRight: 0xff53,
  ArrowDown: 0xff54,
  F1: 0xffbe,
  F2: 0xffbf,
  F3: 0xffc0,
  F4: 0xffc1,
  F5: 0xffc2,
  F6: 0xffc3,
  F7: 0xffc4,
  F8: 0xffc5,
  F9: 0xffc6,
  F10: 0xffc7,
  F11: 0xffc8,
  F12: 0xffc9,
  Shift: 0xffe1,
  Control: 0xffe3,
  Alt: 0xffe9,
  Meta: 0xffeb,
  CapsLock: 0xffe5,
  NumLock: 0xff7f,
  ScrollLock: 0xff14,
  Pause: 0xff13,
  PrintScreen: 0xff61
};

export const KEYSYM_CTRL_L = 0xffe3;
export const KEYSYM_ALT_L = 0xffe9;
export const KEYSYM_DELETE = 0xffff;
export const KEYSYM_ESCAPE = 0xff1b;
export const KEYSYM_F2 = 0xffbf;
export const KEYSYM_F12 = 0xffc9;

export function domKeyToX11Keysym(e: KeyboardEvent): number | null {
  if (e.key === "Shift") return e.location === 2 ? 0xffe2 : 0xffe1;
  if (e.key === "Control") return e.location === 2 ? 0xffe4 : 0xffe3;
  if (e.key === "Alt") return e.location === 2 ? 0xffea : 0xffe9;
  if (e.key === "Meta") return e.location === 2 ? 0xffec : 0xffeb;
  if (e.key in SPECIAL_KEYS) return SPECIAL_KEYS[e.key];
  if (e.key.length === 1) {
    const cp = e.key.codePointAt(0);
    if (cp === undefined) return null;
    if (cp >= 0x20 && cp <= 0x7e) return cp;
    if (cp >= 0xa0 && cp <= 0xff) return cp;
    return 0x01000000 | cp;
  }
  return null;
}
