import type { MedienInfo } from "./typen";

/**
 * Vorschaubilder fuer die Timeline – ausschliesslich im RAM (ImageBitmap),
 * bei jedem Programmstart neu berechnet. Ein einziger versteckter Dekoder
 * arbeitet die Medien nacheinander ab.
 */

export const STREIFEN_HOEHE = 56;

interface Streifen {
  dauer: number;
  bilder: (ImageBitmap | null)[];
  breite: number;
}

const streifen = new Map<number, Streifen>();
const schlange: MedienInfo[] = [];
let laeuft = false;
const zuhoerer: Array<() => void> = [];
const neuZeichnen = () => zuhoerer.forEach((f) => f());

export function beiNeuemBild(f: () => void) {
  zuhoerer.push(f);
}

export function anfordern(m: MedienInfo) {
  if (streifen.has(m.id) || m.art === "audio") return;
  const breite = m.video ? Math.round((STREIFEN_HOEHE * m.video.anzeigeBreite) / Math.max(1, m.video.anzeigeHoehe)) : 100;
  const n = m.art === "bild" ? 1 : Math.max(1, Math.min(40, Math.ceil(m.dauer / 3)));
  streifen.set(m.id, { dauer: m.dauer, bilder: new Array(n).fill(null), breite: Math.max(24, Math.min(200, breite)) });
  schlange.push(m);
  if (!laeuft) void abarbeiten();
}

/** Breite eines Vorschaubilds in Pixeln. */
export function bildBreite(medienId: number): number {
  return streifen.get(medienId)?.breite ?? 100;
}

/** Naechstes vorhandenes Vorschaubild fuer Quellzeit t. */
export function bildFuer(medienId: number, t: number): ImageBitmap | null {
  const s = streifen.get(medienId);
  if (!s) return null;
  const n = s.bilder.length;
  const i = Math.max(0, Math.min(n - 1, Math.floor((t / Math.max(s.dauer, 1e-3)) * n)));
  if (s.bilder[i]) return s.bilder[i];
  // Noch nicht fertig: naechstgelegenes nehmen
  for (let d = 1; d < n; d++) {
    if (s.bilder[i - d]) return s.bilder[i - d];
    if (s.bilder[i + d]) return s.bilder[i + d];
  }
  return null;
}

async function abarbeiten() {
  laeuft = true;
  while (schlange.length) {
    const m = schlange.shift()!;
    try {
      if (m.art === "bild") await bildLaden(m);
      else await videoAbtasten(m);
    } catch {
      /* Vorschau ist nur Komfort */
    }
  }
  laeuft = false;
}

async function bildLaden(m: MedienInfo) {
  const img = new Image();
  img.crossOrigin = "anonymous";
  img.src = m.url;
  await img.decode();
  const s = streifen.get(m.id)!;
  s.bilder[0] = await createImageBitmap(img, { resizeHeight: STREIFEN_HOEHE, resizeWidth: s.breite, resizeQuality: "medium" });
  neuZeichnen();
}

function videoAbtasten(m: MedienInfo): Promise<void> {
  const s = streifen.get(m.id)!;
  const n = s.bilder.length;
  const v = document.createElement("video");
  v.muted = true;
  v.preload = "auto";
  v.crossOrigin = "anonymous";

  return new Promise<void>((fertig) => {
    let i = 0;
    let zeitlimit = 0;
    const ende = () => {
      clearTimeout(zeitlimit);
      v.removeAttribute("src");
      v.load();
      fertig();
    };
    const wachhund = () => {
      clearTimeout(zeitlimit);
      zeitlimit = window.setTimeout(ende, 10000);
    };
    const naechstes = () => {
      if (i >= n) return ende();
      wachhund();
      v.currentTime = ((i + 0.5) / n) * m.dauer;
    };
    v.addEventListener("loadeddata", naechstes, { once: true });
    v.addEventListener("seeked", async () => {
      try {
        s.bilder[i] = await createImageBitmap(v, { resizeHeight: STREIFEN_HOEHE, resizeWidth: s.breite, resizeQuality: "medium" });
      } catch {
        /* einzelnes Bild auslassen */
      }
      i++;
      if (i % 4 === 0 || i === n) neuZeichnen();
      naechstes();
    });
    v.addEventListener("error", ende, { once: true });
    wachhund();
    v.src = m.url;
  });
}
