import { KEYSYM_ALT_L, KEYSYM_CTRL_L, KEYSYM_DELETE } from "./rfbKeys";

export type RfbState = "connecting" | "connected" | "disconnected" | "error";

export interface RfbCallbacks {
  onState: (state: RfbState, detail?: string) => void;
  onResize: (width: number, height: number, desktopName: string) => void;
}

class ByteQueue {
  private chunks: Uint8Array[] = [];
  private offset = 0;
  public length = 0;

  push(data: Uint8Array) {
    if (data.length === 0) return;
    this.chunks.push(data);
    this.length += data.length;
  }

  read(n: number): Uint8Array | null {
    if (this.length < n) return null;
    const out = new Uint8Array(n);
    let written = 0;
    while (written < n) {
      const head = this.chunks[0];
      const avail = head.length - this.offset;
      const take = Math.min(avail, n - written);
      out.set(head.subarray(this.offset, this.offset + take), written);
      written += take;
      this.offset += take;
      this.length -= take;
      if (this.offset >= head.length) {
        this.chunks.shift();
        this.offset = 0;
      }
    }
    return out;
  }
}

type ParsePhase =
  | "version"
  | "sec_count"
  | "sec_types"
  | "sec_result"
  | "sec_err_len"
  | "sec_err_msg"
  | "server_init"
  | "server_name"
  | "msg_type"
  | "fbu_hdr"
  | "rect_hdr"
  | "rect_raw"
  | "rect_copy"
  | "rect_cursor"
  | "cmap_hdr"
  | "cmap_body"
  | "cut_hdr"
  | "cut_body";

export class RfbClient {
  private ws: WebSocket;
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private cb: RfbCallbacks;
  private q = new ByteQueue();
  private phase: ParsePhase = "version";
  private closed = false;

  public width = 0;
  public height = 0;
  public desktopName = "";

  // Parser scratch state
  private pendingCount = 0;
  private pendingBytes = 0;
  private rectX = 0;
  private rectY = 0;
  private rectW = 0;
  private rectH = 0;
  private rectsRemaining = 0;
  private protoMinor = 8;

  constructor(wsUrl: string, canvas: HTMLCanvasElement, cb: RfbCallbacks) {
    this.canvas = canvas;
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("Canvas 2D context unavailable");
    this.ctx = ctx;
    this.cb = cb;

    this.cb.onState("connecting");
    this.ws = new WebSocket(wsUrl);
    this.ws.binaryType = "arraybuffer";
    this.ws.onmessage = (ev) => {
      if (ev.data instanceof ArrayBuffer) {
        this.q.push(new Uint8Array(ev.data));
        this.pump();
      }
    };
    this.ws.onerror = () => {
      if (!this.closed) this.cb.onState("error", "WebSocket connection error");
    };
    this.ws.onclose = () => {
      if (!this.closed) this.cb.onState("disconnected");
    };
  }

  disconnect() {
    this.closed = true;
    try {
      this.ws.close();
    } catch {
      // ignore
    }
  }

  private send(bytes: Uint8Array) {
    if (!this.closed && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(bytes);
    }
  }

  sendKey(keysym: number, down: boolean) {
    const buf = new Uint8Array(8);
    const dv = new DataView(buf.buffer);
    buf[0] = 4;
    buf[1] = down ? 1 : 0;
    dv.setUint32(4, keysym >>> 0, false);
    this.send(buf);
  }

  sendPointer(x: number, y: number, mask: number) {
    if (this.width <= 0 || this.height <= 0) return;
    const cx = Math.max(0, Math.min(this.width - 1, Math.round(x)));
    const cy = Math.max(0, Math.min(this.height - 1, Math.round(y)));
    const buf = new Uint8Array(6);
    const dv = new DataView(buf.buffer);
    buf[0] = 5;
    buf[1] = mask & 0xff;
    dv.setUint16(2, cx, false);
    dv.setUint16(4, cy, false);
    this.send(buf);
  }

  sendCtrlAltDel() {
    this.sendKey(KEYSYM_CTRL_L, true);
    this.sendKey(KEYSYM_ALT_L, true);
    this.sendKey(KEYSYM_DELETE, true);
    this.sendKey(KEYSYM_DELETE, false);
    this.sendKey(KEYSYM_ALT_L, false);
    this.sendKey(KEYSYM_CTRL_L, false);
  }

  tapKey(keysym: number) {
    this.sendKey(keysym, true);
    this.sendKey(keysym, false);
  }

  private requestFrame(incremental: boolean) {
    const buf = new Uint8Array(10);
    const dv = new DataView(buf.buffer);
    buf[0] = 3;
    buf[1] = incremental ? 1 : 0;
    dv.setUint16(2, 0, false);
    dv.setUint16(4, 0, false);
    dv.setUint16(6, this.width, false);
    dv.setUint16(8, this.height, false);
    this.send(buf);
  }

  private sendClientSetup() {
    // SetPixelFormat: 32bpp RGBA little-endian (R@0, G@8, B@16)
    const pf = new Uint8Array(20);
    const dv = new DataView(pf.buffer);
    pf[0] = 0;
    pf[4] = 32; // bpp
    pf[5] = 24; // depth
    pf[6] = 0; // big-endian = false (little-endian)
    pf[7] = 1; // true-colour = true
    dv.setUint16(8, 255, false); // red-max
    dv.setUint16(10, 255, false); // green-max
    dv.setUint16(12, 255, false); // blue-max
    pf[14] = 0; // red-shift
    pf[15] = 8; // green-shift
    pf[16] = 16; // blue-shift
    this.send(pf);

    // SetEncodings: Raw (0), CopyRect (1), DesktopSize (-223), Cursor (-239)
    const encs = [0, 1, -223, -239];
    const enc = new Uint8Array(4 + encs.length * 4);
    const edv = new DataView(enc.buffer);
    enc[0] = 2;
    edv.setUint16(2, encs.length, false);
    encs.forEach((code, idx) => edv.setInt32(4 + idx * 4, code, false));
    this.send(enc);

    this.requestFrame(false);
  }

  private fail(msg: string) {
    this.cb.onState("error", msg);
    this.disconnect();
  }

  private pump() {
    while (!this.closed) {
      switch (this.phase) {
        case "version": {
          const b = this.q.read(12);
          if (!b) return;
          const ver = new TextDecoder().decode(b);
          if (!ver.startsWith("RFB ")) {
            this.fail(`Unexpected VNC greeting: ${ver.trim()}`);
            return;
          }
          this.protoMinor = Number(ver.slice(8, 11)) || 8;
          const reply = this.protoMinor >= 8 ? "RFB 003.008\n" : "RFB 003.003\n";
          this.send(new TextEncoder().encode(reply));
          this.phase = this.protoMinor >= 7 ? "sec_count" : "sec_result";
          break;
        }
        case "sec_count": {
          const b = this.q.read(1);
          if (!b) return;
          if (b[0] === 0) {
            this.phase = "sec_err_len";
          } else {
            this.pendingCount = b[0];
            this.phase = "sec_types";
          }
          break;
        }
        case "sec_types": {
          const b = this.q.read(this.pendingCount);
          if (!b) return;
          if (b.includes(1)) {
            this.send(new Uint8Array([1]));
            this.phase = this.protoMinor >= 8 ? "sec_result" : "server_init";
            if (this.protoMinor < 8) this.send(new Uint8Array([1]));
          } else {
            this.fail("VNC server requires authentication — configure SecurityTypes=None on the private SDN");
            return;
          }
          break;
        }
        case "sec_result": {
          const b = this.q.read(4);
          if (!b) return;
          const code = new DataView(b.buffer).getUint32(0, false);
          if (this.protoMinor < 7) {
            // RFB 3.3 returns security type directly (1 = None)
            if (code !== 1) {
              this.fail(`Unsupported RFB 3.3 security type ${code}`);
              return;
            }
            this.send(new Uint8Array([1]));
            this.phase = "server_init";
          } else if (code === 0) {
            this.send(new Uint8Array([1])); // ClientInit shared=1
            this.phase = "server_init";
          } else {
            this.phase = "sec_err_len";
          }
          break;
        }
        case "sec_err_len": {
          const b = this.q.read(4);
          if (!b) return;
          this.pendingBytes = new DataView(b.buffer).getUint32(0, false);
          this.phase = "sec_err_msg";
          break;
        }
        case "sec_err_msg": {
          const b = this.q.read(this.pendingBytes);
          if (!b) return;
          this.fail(new TextDecoder().decode(b) || "VNC handshake rejected");
          return;
        }
        case "server_init": {
          const b = this.q.read(24);
          if (!b) return;
          const dv = new DataView(b.buffer);
          this.width = dv.getUint16(0, false);
          this.height = dv.getUint16(2, false);
          this.pendingBytes = dv.getUint32(20, false);
          this.phase = "server_name";
          break;
        }
        case "server_name": {
          const b = this.q.read(this.pendingBytes);
          if (!b) return;
          this.desktopName = new TextDecoder().decode(b);
          this.canvas.width = Math.max(1, this.width);
          this.canvas.height = Math.max(1, this.height);
          this.cb.onResize(this.width, this.height, this.desktopName);
          this.cb.onState("connected");
          this.sendClientSetup();
          this.phase = "msg_type";
          break;
        }
        case "msg_type": {
          const b = this.q.read(1);
          if (!b) return;
          if (b[0] === 0) this.phase = "fbu_hdr";
          else if (b[0] === 1) this.phase = "cmap_hdr";
          else if (b[0] === 2) this.phase = "msg_type"; // Bell
          else if (b[0] === 3) this.phase = "cut_hdr";
          else {
            this.fail(`Unsupported RFB server message type ${b[0]}`);
            return;
          }
          break;
        }
        case "fbu_hdr": {
          const b = this.q.read(3);
          if (!b) return;
          this.rectsRemaining = (b[1] << 8) | b[2];
          if (this.rectsRemaining === 0) {
            this.phase = "msg_type";
            this.requestFrame(true);
          } else {
            this.phase = "rect_hdr";
          }
          break;
        }
        case "rect_hdr": {
          const b = this.q.read(12);
          if (!b) return;
          const dv = new DataView(b.buffer);
          this.rectX = dv.getUint16(0, false);
          this.rectY = dv.getUint16(2, false);
          this.rectW = dv.getUint16(4, false);
          this.rectH = dv.getUint16(6, false);
          const enc = dv.getInt32(8, false);
          if (enc === 0) {
            this.pendingBytes = this.rectW * this.rectH * 4;
            this.phase = "rect_raw";
          } else if (enc === 1) {
            this.phase = "rect_copy";
          } else if (enc === -223) {
            this.width = Math.max(1, this.rectW);
            this.height = Math.max(1, this.rectH);
            this.canvas.width = this.width;
            this.canvas.height = this.height;
            this.cb.onResize(this.width, this.height, this.desktopName);
            this.finishRect(false);
          } else if (enc === -239) {
            this.pendingBytes =
              this.rectW * this.rectH * 4 + Math.floor((this.rectW + 7) / 8) * this.rectH;
            this.phase = "rect_cursor";
          } else {
            this.fail(`Unsupported RFB rectangle encoding ${enc}`);
            return;
          }
          break;
        }
        case "rect_raw": {
          const b = this.q.read(this.pendingBytes);
          if (!b) return;
          if (this.rectW > 0 && this.rectH > 0) {
            for (let i = 3; i < b.length; i += 4) b[i] = 255;
            const img = new ImageData(
              new Uint8ClampedArray(b.buffer as ArrayBuffer, b.byteOffset, b.byteLength),
              this.rectW,
              this.rectH
            );
            this.ctx.putImageData(img, this.rectX, this.rectY);
          }
          this.finishRect(true);
          break;
        }
        case "rect_copy": {
          const b = this.q.read(4);
          if (!b) return;
          const dv = new DataView(b.buffer);
          const sx = dv.getUint16(0, false);
          const sy = dv.getUint16(2, false);
          if (this.rectW > 0 && this.rectH > 0) {
            this.ctx.drawImage(
              this.canvas,
              sx,
              sy,
              this.rectW,
              this.rectH,
              this.rectX,
              this.rectY,
              this.rectW,
              this.rectH
            );
          }
          this.finishRect(true);
          break;
        }
        case "rect_cursor": {
          const b = this.q.read(this.pendingBytes);
          if (!b) return;
          this.finishRect(true);
          break;
        }
        case "cmap_hdr": {
          const b = this.q.read(5);
          if (!b) return;
          const count = (b[3] << 8) | b[4];
          this.pendingBytes = count * 6;
          this.phase = "cmap_body";
          break;
        }
        case "cmap_body": {
          const b = this.q.read(this.pendingBytes);
          if (!b) return;
          this.phase = "msg_type";
          break;
        }
        case "cut_hdr": {
          const b = this.q.read(7);
          if (!b) return;
          this.pendingBytes = new DataView(b.buffer).getUint32(3, false);
          this.phase = "cut_body";
          break;
        }
        case "cut_body": {
          const b = this.q.read(this.pendingBytes);
          if (!b) return;
          this.phase = "msg_type";
          break;
        }
      }
    }
  }

  private finishRect(incremental: boolean) {
    this.rectsRemaining -= 1;
    if (this.rectsRemaining <= 0) {
      this.phase = "msg_type";
      this.requestFrame(incremental);
    } else {
      this.phase = "rect_hdr";
    }
  }
}
