import { Projekt } from "./projekt";
import * as film from "./filmstreifen";

const X0 = 16; // linker Rand in px
const LINEAL_H = 26;
const SPUR_Y = 34;
const SPUR_H = film.STREIFEN_HOEHE + 8;
const FANG_PX = 8;
const PPS_MIN = 0.5;
const PPS_MAX = 400;

type Ziehen =
  | { art: "kopf" }
  | { art: "trim"; id: number; seite: "l" | "r"; ein0: number; aus0: number; x0: number }
  | { art: "clip"; id: number; x0: number; bewegt: boolean; el: HTMLElement };

/**
 * Timeline-Ansicht der magnetischen Hauptspur: Lineal, Clips mit Filmstreifen,
 * Abspielkopf. Bedienung mit Zeiger (Ziehen, Trimmen, Scrubben) und Rad (Zoom).
 */
export class Zeitleiste {
  pps = 40;
  auswahl: number | null = null;
  kopf = 0;

  /** Nutzer hat den Kopf bewegt. `schnell` = waehrend des Ziehens. */
  beiKopf: (t: number, schnell: boolean) => void = () => {};
  /** Beim Trimmen das Bild an der Schnittkante zeigen. */
  beiTrimVorschau: (t: number) => void = () => {};
  beiAuswahl: () => void = () => {};
  beiZoom: () => void = () => {};

  private inhalt: HTMLDivElement;
  private lineal: HTMLCanvasElement;
  private bilder: HTMLCanvasElement;
  private ebene: HTMLDivElement;
  private kopfEl: HTMLDivElement;
  private einfuegeEl: HTMLDivElement;
  private leerEl: HTMLDivElement;
  private clipEls = new Map<number, HTMLDivElement>();
  private ziehen: Ziehen | null = null;
  private zeichnenAngefordert = false;

  constructor(private projekt: Projekt, private scroll: HTMLElement) {
    this.inhalt = div("zl-inhalt");
    this.lineal = document.createElement("canvas");
    this.lineal.className = "zl-lineal";
    this.bilder = document.createElement("canvas");
    this.bilder.className = "zl-bilder";
    this.ebene = div("zl-ebene");
    this.kopfEl = div("zl-kopf");
    this.einfuegeEl = div("zl-einfuege");
    this.einfuegeEl.hidden = true;
    this.leerEl = div("zl-leer");
    this.leerEl.textContent = "Clips hierher ziehen oder im Medienbereich doppelklicken";
    this.inhalt.append(this.lineal, this.bilder, this.ebene, this.leerEl, this.einfuegeEl, this.kopfEl);
    scroll.append(this.inhalt);

    scroll.addEventListener("pointerdown", (e) => this.zeigerRunter(e));
    scroll.addEventListener("pointermove", (e) => this.zeigerBewegt(e));
    scroll.addEventListener("pointerup", (e) => this.zeigerHoch(e));
    scroll.addEventListener("pointercancel", (e) => this.zeigerHoch(e));
    scroll.addEventListener("wheel", (e) => this.rad(e), { passive: false });
    scroll.addEventListener("scroll", () => this.zeichnenAnfordern());
    new ResizeObserver(() => this.render()).observe(scroll);
    film.beiNeuemBild(() => this.zeichnenAnfordern());
  }

  /** Wird gerade getrimmt? (Dann zeigt der Player die Schnittkante statt des Kopfes.) */
  get trimmt(): boolean {
    return this.ziehen?.art === "trim";
  }

  // ------------------------------------------------------------ Darstellung

  render() {
    const dauer = this.projekt.dauer();
    const breite = Math.max(this.scroll.clientWidth, X0 + dauer * this.pps + 400);
    this.inhalt.style.width = `${breite}px`;
    this.leerEl.hidden = this.projekt.clips.length > 0;

    const gesehen = new Set<number>();
    let start = 0;
    for (const c of this.projekt.clips) {
      gesehen.add(c.id);
      const m = this.projekt.medien.get(c.medienId);
      let el = this.clipEls.get(c.id);
      if (!el) {
        el = div("zl-clip");
        el.dataset.id = String(c.id);
        const name = div("zl-name");
        el.append(name, div("zl-griff l"), div("zl-griff r"));
        this.ebene.append(el);
        this.clipEls.set(c.id, el);
      }
      const d = c.aus - c.ein;
      el.style.left = `${X0 + start * this.pps}px`;
      el.style.width = `${Math.max(3, d * this.pps)}px`;
      el.style.top = `${SPUR_Y}px`;
      el.style.height = `${SPUR_H}px`;
      el.classList.toggle("aktiv", c.id === this.auswahl);
      el.classList.toggle("schmal", d * this.pps < 40);
      (el.firstChild as HTMLElement).textContent = `${m?.name ?? "?"} · ${dauerText(d)}`;
      el.title = `${m?.name}\n${dauerText(d)} (Quelle ${dauerText(c.ein)} – ${dauerText(c.aus)})`;
      start += d;
    }
    for (const [id, el] of this.clipEls) {
      if (!gesehen.has(id)) {
        el.remove();
        this.clipEls.delete(id);
      }
    }
    if (this.auswahl !== null && !gesehen.has(this.auswahl)) this.auswahl = null;
    this.kopfSetzen(this.kopf);
    this.zeichnenAnfordern();
  }

  kopfSetzen(t: number) {
    this.kopf = Math.max(0, t);
    this.kopfEl.style.transform = `translateX(${X0 + this.kopf * this.pps}px)`;
  }

  /** Beim Abspielen den Kopf im Blick behalten. */
  kopfFolgen() {
    const x = X0 + this.kopf * this.pps;
    const links = this.scroll.scrollLeft;
    const w = this.scroll.clientWidth;
    if (x > links + w - 40 || x < links) this.scroll.scrollLeft = Math.max(0, x - w * 0.2);
  }

  zoomen(pps: number, ankerClientX?: number) {
    pps = Math.max(PPS_MIN, Math.min(PPS_MAX, pps));
    const r = this.scroll.getBoundingClientRect();
    const ax = ankerClientX ?? r.left + Math.min(r.width / 2, X0 + this.kopf * this.pps - this.scroll.scrollLeft);
    const tAnker = (ax - r.left + this.scroll.scrollLeft - X0) / this.pps;
    this.pps = pps;
    this.render();
    this.scroll.scrollLeft = Math.max(0, X0 + tAnker * pps - (ax - r.left));
    this.beiZoom();
  }

  anpassen() {
    const d = Math.max(1, this.projekt.dauer());
    this.zoomen((this.scroll.clientWidth - X0 - 40) / d);
    this.scroll.scrollLeft = 0;
  }

  /** Zoom-Regler 0..100 (logarithmisch). */
  get zoomWert(): number {
    return (Math.log(this.pps / PPS_MIN) / Math.log(PPS_MAX / PPS_MIN)) * 100;
  }
  set zoomWert(v: number) {
    this.zoomen(PPS_MIN * Math.pow(PPS_MAX / PPS_MIN, v / 100));
  }

  // ------------------------------------------------------------ Einfuegen von aussen

  /** Liegt der Zeiger ueber der Timeline? */
  ueber(clientX: number, clientY: number): boolean {
    const r = this.scroll.getBoundingClientRect();
    return clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom;
  }

  /** Einfuegemarke zeigen (null = verstecken). Liefert den Einfuegeindex. */
  einfuegeMarke(clientX: number | null): number {
    if (clientX === null) {
      this.einfuegeEl.hidden = true;
      return -1;
    }
    const x = this.xVon(clientX);
    const i = this.einfuegeIndex(x);
    this.einfuegeEl.hidden = false;
    this.einfuegeEl.style.transform = `translateX(${X0 + this.projekt.start(i) * this.pps}px)`;
    return i;
  }

  // ------------------------------------------------------------ Zeiger

  private xVon(clientX: number): number {
    return clientX - this.scroll.getBoundingClientRect().left + this.scroll.scrollLeft;
  }

  private tVon(clientX: number): number {
    return Math.max(0, (this.xVon(clientX) - X0) / this.pps);
  }

  private einfuegeIndex(x: number): number {
    let s = 0;
    for (let i = 0; i < this.projekt.clips.length; i++) {
      const d = this.projekt.dauerVon(this.projekt.clips[i]);
      if (x < X0 + (s + d / 2) * this.pps) return i;
      s += d;
    }
    return this.projekt.clips.length;
  }

  private zeigerRunter(e: PointerEvent) {
    if (e.button !== 0) return;
    const ziel = e.target as HTMLElement;
    const griff = ziel.closest(".zl-griff") as HTMLElement | null;
    const clipEl = ziel.closest(".zl-clip") as HTMLElement | null;
    this.scroll.setPointerCapture(e.pointerId);

    if (griff && clipEl) {
      const id = Number(clipEl.dataset.id);
      const c = this.projekt.clips[this.projekt.index(id)];
      this.projekt.merken();
      this.auswahl = id;
      this.ziehen = { art: "trim", id, seite: griff.classList.contains("l") ? "l" : "r", ein0: c.ein, aus0: c.aus, x0: this.xVon(e.clientX) };
      this.beiAuswahl();
      this.render();
    } else if (clipEl) {
      const id = Number(clipEl.dataset.id);
      this.auswahl = id;
      this.ziehen = { art: "clip", id, x0: this.xVon(e.clientX), bewegt: false, el: clipEl };
      this.beiAuswahl();
      this.render();
    } else {
      this.ziehen = { art: "kopf" };
      this.kopfSetzen(this.tVon(e.clientX));
      this.beiKopf(this.kopf, true);
    }
    e.preventDefault();
  }

  private zeigerBewegt(e: PointerEvent) {
    const z = this.ziehen;
    if (!z) return;
    const x = this.xVon(e.clientX);

    if (z.art === "kopf") {
      this.kopfSetzen(this.tVon(e.clientX));
      this.beiKopf(this.kopf, true);
    } else if (z.art === "trim") {
      const i = this.projekt.index(z.id);
      const start = this.projekt.start(i);
      const dt = (x - z.x0) / this.pps;
      if (z.seite === "l") {
        this.projekt.trimmen(z.id, z.ein0 + dt, z.aus0);
        this.beiTrimVorschau(start);
      } else {
        let aus = z.aus0 + dt;
        const kante = start + (aus - z.ein0);
        if (Math.abs(kante - this.kopf) * this.pps < FANG_PX) aus = this.kopf - start + z.ein0;
        this.projekt.trimmen(z.id, z.ein0, aus);
        const c = this.projekt.clips[i];
        this.beiTrimVorschau(start + (c.aus - c.ein) - 0.001);
      }
    } else if (z.art === "clip") {
      const dx = x - z.x0;
      if (!z.bewegt && Math.abs(dx) < 5) return;
      z.bewegt = true;
      z.el.classList.add("zieht");
      z.el.style.transform = `translateX(${dx}px)`;
      const i = this.einfuegeIndex(x);
      this.einfuegeEl.hidden = false;
      this.einfuegeEl.style.transform = `translateX(${X0 + this.projekt.start(i) * this.pps}px)`;
      this.randScrollen(e.clientX);
    }
  }

  private zeigerHoch(e: PointerEvent) {
    const z = this.ziehen;
    this.ziehen = null;
    if (this.scroll.hasPointerCapture(e.pointerId)) this.scroll.releasePointerCapture(e.pointerId);
    if (!z) return;
    if (z.art === "kopf") {
      this.beiKopf(this.kopf, false);
    } else if (z.art === "trim") {
      this.projekt.merkenOhneWirkungVerwerfen();
      this.beiKopf(this.kopf, false);
    } else if (z.art === "clip") {
      z.el.classList.remove("zieht");
      z.el.style.transform = "";
      this.einfuegeEl.hidden = true;
      if (z.bewegt) this.projekt.verschieben(z.id, this.einfuegeIndex(this.xVon(e.clientX)));
    }
  }

  private randScrollen(clientX: number) {
    const r = this.scroll.getBoundingClientRect();
    if (clientX > r.right - 30) this.scroll.scrollLeft += 20;
    else if (clientX < r.left + 30) this.scroll.scrollLeft -= 20;
  }

  private rad(e: WheelEvent) {
    e.preventDefault();
    if (e.ctrlKey || e.metaKey) {
      this.zoomen(this.pps * Math.pow(1.0015, -e.deltaY), e.clientX);
    } else {
      this.scroll.scrollLeft += e.deltaY + e.deltaX;
    }
  }

  // ------------------------------------------------------------ Canvas

  private zeichnenAnfordern() {
    if (this.zeichnenAngefordert) return;
    this.zeichnenAngefordert = true;
    requestAnimationFrame(() => {
      this.zeichnenAngefordert = false;
      this.linealZeichnen();
      this.bilderZeichnen();
    });
  }

  private leinwand(c: HTMLCanvasElement, h: number): CanvasRenderingContext2D {
    const w = this.scroll.clientWidth;
    const dpr = window.devicePixelRatio || 1;
    c.style.left = `${this.scroll.scrollLeft}px`;
    c.style.width = `${w}px`;
    c.style.height = `${h}px`;
    if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
      c.width = Math.round(w * dpr);
      c.height = Math.round(h * dpr);
    }
    const ctx = c.getContext("2d")!;
    ctx.setTransform(dpr, 0, 0, dpr, -this.scroll.scrollLeft * dpr, 0);
    ctx.clearRect(this.scroll.scrollLeft, 0, w, h);
    return ctx;
  }

  private linealZeichnen() {
    const ctx = this.leinwand(this.lineal, LINEAL_H);
    const links = this.scroll.scrollLeft;
    const rechts = links + this.scroll.clientWidth;
    const schritte = [1 / 30, 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];
    const gross = schritte.find((s) => s * this.pps >= 90) ?? 3600;
    const klein = gross / (gross >= 1 && gross % 5 === 0 ? 5 : 2);

    ctx.strokeStyle = "#3a3f49";
    ctx.fillStyle = "#8b919c";
    ctx.font = "10px Consolas, monospace";
    ctx.lineWidth = 1;
    const t0 = Math.max(0, Math.floor((links - X0) / this.pps / klein) * klein);
    ctx.beginPath();
    for (let t = t0; X0 + t * this.pps < rechts; t += klein) {
      const x = Math.round(X0 + t * this.pps) + 0.5;
      const istGross = Math.abs(t / gross - Math.round(t / gross)) < 1e-6;
      ctx.moveTo(x, istGross ? 12 : 19);
      ctx.lineTo(x, LINEAL_H);
      if (istGross) ctx.fillText(linealText(t, gross), x + 3, 10);
    }
    ctx.stroke();
  }

  private bilderZeichnen() {
    const h = SPUR_Y + SPUR_H + 4;
    const ctx = this.leinwand(this.bilder, h);
    const links = this.scroll.scrollLeft;
    const rechts = links + this.scroll.clientWidth;
    let start = 0;
    for (const c of this.projekt.clips) {
      const d = c.aus - c.ein;
      const cx = X0 + start * this.pps;
      const cw = d * this.pps;
      start += d;
      if (cx + cw < links || cx > rechts) continue;

      const y = SPUR_Y + 4;
      const bh = film.STREIFEN_HOEHE;
      ctx.save();
      ctx.beginPath();
      ctx.roundRect(cx, SPUR_Y, cw, SPUR_H, 6);
      ctx.clip();
      ctx.fillStyle = "#1f3b3a";
      ctx.fillRect(cx, SPUR_Y, cw, SPUR_H);
      const tw = film.bildBreite(c.medienId);
      const ab = Math.max(cx, Math.floor((links - cx) / tw) * tw + cx);
      for (let x = ab; x < Math.min(cx + cw, rechts); x += tw) {
        const tq = Math.min(c.aus, c.ein + (x - cx + tw / 2) / this.pps);
        const b = film.bildFuer(c.medienId, tq);
        if (b) ctx.drawImage(b, x, y, tw, bh);
      }
      ctx.restore();
    }
  }
}

function div(klasse: string): HTMLDivElement {
  const d = document.createElement("div");
  d.className = klasse;
  return d;
}

function dauerText(s: number): string {
  const m = Math.floor(s / 60);
  const r = s - m * 60;
  return m ? `${m}:${r.toFixed(1).padStart(4, "0")}` : `${r.toFixed(1)}s`;
}

function linealText(t: number, schritt: number): string {
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = t % 60;
  const ss = schritt < 1 ? s.toFixed(schritt < 0.1 ? 2 : 1).padStart(schritt < 0.1 ? 5 : 4, "0") : String(Math.round(s)).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}
