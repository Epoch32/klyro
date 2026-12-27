function b64urlToBytes(b64: string): ArrayBuffer {
  const norm = b64.replace(/-/g, "+").replace(/_/g, "/");
  const pad = norm.length % 4 === 0 ? "" : "=".repeat(4 - (norm.length % 4));
  const raw = atob(norm + pad);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out.buffer;
}

function bytesToB64url(buf: ArrayBuffer | null): string {
  if (!buf) return "";
  const bytes = new Uint8Array(buf);
  let bin = "";
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

export function passkeysSupported(): boolean {
  return typeof window !== "undefined" && Boolean(window.PublicKeyCredential);
}

export async function loginWithPasskey(username: string): Promise<boolean> {
  const startRes = await fetch("/auth/passkey/login/start", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "same-origin",
    body: JSON.stringify({ username: username.trim() })
  });
  if (!startRes.ok) {
    throw new Error("No passkey found for that user.");
  }
  const { challenge_id, options } = (await startRes.json()) as {
    challenge_id: string;
    options: { publicKey: Record<string, unknown> };
  };
  const pk = options.publicKey as unknown as PublicKeyCredentialRequestOptions & {
    challenge: unknown;
    allowCredentials?: Array<Record<string, unknown>>;
  };
  pk.challenge = b64urlToBytes(String(pk.challenge));
  if (Array.isArray(pk.allowCredentials)) {
    pk.allowCredentials = pk.allowCredentials.map((c) => ({
      ...c,
      id: b64urlToBytes(String(c.id))
    }));
  }

  const cred = (await navigator.credentials.get({ publicKey: pk })) as PublicKeyCredential | null;
  if (!cred) throw new Error("Passkey sign-in cancelled.");
  const resp = cred.response as AuthenticatorAssertionResponse;

  const finishRes = await fetch("/auth/passkey/login/finish", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "same-origin",
    body: JSON.stringify({
      challenge_id,
      credential: {
        id: cred.id,
        rawId: bytesToB64url(cred.rawId),
        type: cred.type,
        response: {
          authenticatorData: bytesToB64url(resp.authenticatorData),
          clientDataJSON: bytesToB64url(resp.clientDataJSON),
          signature: bytesToB64url(resp.signature),
          userHandle: resp.userHandle ? bytesToB64url(resp.userHandle) : null
        }
      }
    })
  });
  if (!finishRes.ok) {
    throw new Error("Passkey verification failed.");
  }
  return true;
}

export async function registerPasskey(): Promise<number> {
  const startRes = await fetch("/auth/passkey/register/start", {
    method: "POST",
    credentials: "same-origin"
  });
  if (!startRes.ok) {
    throw new Error("Failed to start passkey registration.");
  }
  const { challenge_id, options } = (await startRes.json()) as {
    challenge_id: string;
    options: { publicKey: Record<string, unknown> };
  };
  const pk = options.publicKey as unknown as PublicKeyCredentialCreationOptions & {
    challenge: unknown;
    user: { id: unknown; name: string; displayName: string };
    excludeCredentials?: Array<Record<string, unknown>>;
  };
  pk.challenge = b64urlToBytes(String(pk.challenge));
  pk.user = { ...pk.user, id: b64urlToBytes(String(pk.user.id)) };
  if (Array.isArray(pk.excludeCredentials)) {
    pk.excludeCredentials = pk.excludeCredentials.map((c) => ({
      ...c,
      id: b64urlToBytes(String(c.id))
    }));
  }

  const cred = (await navigator.credentials.create({ publicKey: pk })) as PublicKeyCredential | null;
  if (!cred) throw new Error("Passkey registration cancelled.");
  const resp = cred.response as AuthenticatorAttestationResponse;

  const finishRes = await fetch("/auth/passkey/register/finish", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "same-origin",
    body: JSON.stringify({
      challenge_id,
      credential: {
        id: cred.id,
        rawId: bytesToB64url(cred.rawId),
        type: cred.type,
        response: {
          attestationObject: bytesToB64url(resp.attestationObject),
          clientDataJSON: bytesToB64url(resp.clientDataJSON)
        }
      }
    })
  });
  if (!finishRes.ok) {
    throw new Error("Passkey registration verification failed.");
  }
  const data = (await finishRes.json()) as { count: number };
  return data.count;
}
