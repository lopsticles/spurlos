import type { Clip, MedienInfo } from "./typen";

/** Standarddauer eines Standbilds auf der Timeline. */
export const BILD_DAUER = 5;
/** Kuerzester Clip. */
export const MIN_DAUER = 0.1;
const BILD_MAX = 3600;
const UNDO_MAX = 200;

const r3 = (x: number) => Math.round(x * 1000) / 1000;

/**
 * Magnetische Hauptspur: Clips liegen lueckenlos hintereinander, die Position
 * ergibt sich aus der Reihenfolge. Jede Aenderung laeuft ueber `merken()`,
 * damit Rueckgaengig/Wiederholen funktioniert.
 */
export class Projekt {
  clips: Clip[] = [];
  private undo: string[] = [];
  private redo: string[] = [];
  private naechsteId = 1;
  /** Wird nach jeder Aenderung aufgerufen. */
  beiAenderung: () => void = () => {};

  constructor(readonly medien: Map<number, MedienInfo>) {}

  // ------------------------------------------------------------ Abfragen

  dauerVon(c: Clip): number {
    return c.aus - c.ein;
  }

  dauer(): number {
    return this.clips.reduce((s, c) => s + this.dauerVon(c), 0);
  }

  start(index: number): number {
    let s = 0;
    for (let i = 0; i < index; i++) s += this.dauerVon(this.clips[i]);
    return s;
  }

  index(id: number): number {
    return this.clips.findIndex((c) => c.id === id);
  }

  /** Clip unter der Zeit t (am Ende: der letzte Clip). */
  clipBei(t: number): { index: number; clip: Clip; start: number } | null {
    let s = 0;
    for (let i = 0; i < this.clips.length; i++) {
      const d = this.dauerVon(this.clips[i]);
      if (t < s + d - 1e-6) return { index: i, clip: this.clips[i], start: s };
      s += d;
    }
    const n = this.clips.length;
    return n ? { index: n - 1, clip: this.clips[n - 1], start: s - this.dauerVon(this.clips[n - 1]) } : null;
  }

  /** Hoechstes `aus` fuer einen Clip (Laenge der Quelle). */
  maxAus(c: Clip): number {
    const m = this.medien.get(c.medienId);
    return !m || m.art === "bild" ? BILD_MAX : m.dauer;
  }

  /** Projekt-Bildrate: vom ersten Video; Android-VFR auf die naechste uebliche Rate. */
  fps(): number {
    for (const c of this.clips) {
      const v = this.medien.get(c.medienId)?.video;
      if (!v || this.medien.get(c.medienId)?.art !== "video") continue;
      const naechste = (liste: number[], x: number) => liste.reduce((a, b) => (Math.abs(b - x) < Math.abs(a - x) ? b : a));
      if (v.vfr) {
        // Handys nehmen mit ganzzahligen Zielraten auf (nie 29,97): Mittel 29,87 -> 30
        return naechste([24, 25, 30, 48, 50, 60, 120], v.fps);
      }
      const roh = v.fpsNominal || v.fps;
      const n = naechste([23.976, 24, 25, 29.97, 30, 48, 50, 59.94, 60, 120], roh);
      return Math.abs(n - roh) < 0.05 ? n : Math.round(roh * 1000) / 1000;
    }
    return 30;
  }

  /** Projekt-Aufloesung: vom ersten Video (angezeigte Groesse, gerade Zahlen). */
  aufloesung(): { breite: number; hoehe: number } {
    for (const c of this.clips) {
      const m = this.medien.get(c.medienId);
      if (m?.video) {
        return { breite: m.video.anzeigeBreite & ~1, hoehe: m.video.anzeigeHoehe & ~1 };
      }
    }
    return { breite: 1920, hoehe: 1080 };
  }

  // ------------------------------------------------------------ Rueckgaengig

  /** Zustand VOR einer Aenderung sichern. */
  merken() {
    this.undo.push(JSON.stringify(this.clips));
    if (this.undo.length > UNDO_MAX) this.undo.shift();
    this.redo = [];
  }

  /** Nach einer Ziehaktion ohne Wirkung: den ueberfluessigen Undo-Schritt entfernen. */
  merkenOhneWirkungVerwerfen() {
    if (this.undo[this.undo.length - 1] === JSON.stringify(this.clips)) this.undo.pop();
  }

  kannRueckgaengig() {
    return this.undo.length > 0;
  }
  kannWiederholen() {
    return this.redo.length > 0;
  }

  rueckgaengig() {
    const z = this.undo.pop();
    if (z === undefined) return;
    this.redo.push(JSON.stringify(this.clips));
    this.clips = JSON.parse(z);
    this.beiAenderung();
  }

  wiederholen() {
    const z = this.redo.pop();
    if (z === undefined) return;
    this.undo.push(JSON.stringify(this.clips));
    this.clips = JSON.parse(z);
    this.beiAenderung();
  }

  // ------------------------------------------------------------ Aenderungen

  einfuegen(medienId: number, index = this.clips.length): Clip | null {
    const m = this.medien.get(medienId);
    if (!m || m.art === "audio") return null; // Ton-Spuren kommen mit Stufe 3
    this.merken();
    const c: Clip = {
      id: this.naechsteId++,
      medienId,
      ein: 0,
      aus: m.art === "bild" ? BILD_DAUER : r3(m.dauer),
    };
    this.clips.splice(Math.max(0, Math.min(index, this.clips.length)), 0, c);
    this.beiAenderung();
    return c;
  }

  verschieben(id: number, nachIndex: number) {
    const von = this.index(id);
    if (von < 0) return;
    const ziel = nachIndex > von ? nachIndex - 1 : nachIndex;
    if (ziel === von) return;
    this.merken();
    const [c] = this.clips.splice(von, 1);
    this.clips.splice(ziel, 0, c);
    this.beiAenderung();
  }

  /** Teilt den Clip unter t. Liefert die ID des rechten Teils. */
  teilen(t: number): number | null {
    const treffer = this.clipBei(t);
    if (!treffer) return null;
    const { index, clip, start } = treffer;
    const schnitt = r3(clip.ein + (t - start));
    if (schnitt - clip.ein < MIN_DAUER || clip.aus - schnitt < MIN_DAUER) return null;
    this.merken();
    const rechts: Clip = { id: this.naechsteId++, medienId: clip.medienId, ein: schnitt, aus: clip.aus };
    clip.aus = schnitt;
    this.clips.splice(index + 1, 0, rechts);
    this.beiAenderung();
    return rechts.id;
  }

  loeschen(id: number) {
    const i = this.index(id);
    if (i < 0) return;
    this.merken();
    this.clips.splice(i, 1);
    this.beiAenderung();
  }

  /** Trimmen ohne `merken()` – der Aufrufer merkt einmal zu Beginn des Ziehens. */
  trimmen(id: number, ein: number, aus: number) {
    const c = this.clips[this.index(id)];
    if (!c) return;
    const max = this.maxAus(c);
    ein = Math.max(0, Math.min(ein, aus - MIN_DAUER));
    aus = Math.min(max, Math.max(aus, ein + MIN_DAUER));
    c.ein = r3(ein);
    c.aus = r3(aus);
    this.beiAenderung();
  }
}
