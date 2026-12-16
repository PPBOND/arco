export interface Card {
  id: string;
  target: string;
  key: Uint8Array<ArrayBuffer>;
  device?: string;
  name?: string;
  remember: boolean;
}

interface Sealed {
  id: string;
  wrapping: CryptoKey;
  iv: Uint8Array<ArrayBuffer>;
  ciphertext: ArrayBuffer;
}

async function store<T>(write: boolean, run: (s: IDBObjectStore) => IDBRequest<T>) {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("arco-relay", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("cards", { keyPath: "id" });
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject();
  });
  try {
    return await new Promise<T>((resolve, reject) => {
      const tx = db.transaction("cards", write ? "readwrite" : "readonly");
      const result = run(tx.objectStore("cards"));
      tx.oncomplete = () => resolve(result.result);
      tx.onabort = () => reject();
    });
  } finally { db.close(); }
}

const aad = (id: string) => new TextEncoder().encode("arco/v1/" + id);
export async function save(card: Card) {
  if (!card.remember) return;
  const wrapping = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const bytes = new TextEncoder().encode(JSON.stringify({ ...card, key: [...card.key] }));
  try {
    const ciphertext = await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: aad(card.id) }, wrapping, bytes);
    await store(true, s => s.put({ id: card.id, wrapping, iv, ciphertext }));
  } finally { bytes.fill(0); }
}

export async function saved() {
  const entries: Sealed[] = await store(false, s => s.getAll(undefined, 128));
  return Promise.all(entries.map(async ({ id, wrapping, iv, ciphertext }) => {
    try {
      const bytes = await crypto.subtle.decrypt({ name: "AES-GCM", iv, additionalData: aad(id) }, wrapping, ciphertext);
      const card = JSON.parse(new TextDecoder().decode(bytes));
      new Uint8Array(bytes).fill(0);
      return { ...card, key: new Uint8Array(card.key) } as Card;
    } catch { return { id, locked: true } as const; }
  }));
}
export const forget = (id: string) => store(true, s => s.delete(id));
