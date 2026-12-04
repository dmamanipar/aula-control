// Control remoto (F-004): convierte el ratón y el teclado del docente en las
// órdenes que entiende el equipo del alumno.

export type RemoteEvent =
  | { type: "move"; x: number; y: number }
  | { type: "button"; button: Button; pressed: boolean; x: number; y: number }
  | { type: "wheel"; dx: number; dy: number }
  | { type: "key"; usage: number; text: string; pressed: boolean };

type Button = "left" | "middle" | "right";

const BUTTONS: Button[] = ["left", "middle", "right"];

// Uso USB HID de cada tecla física (`KeyboardEvent.code`).
const USAGES: Record<string, number> = {
  Enter: 0x28, Escape: 0x29, Backspace: 0x2a, Tab: 0x2b, Space: 0x2c, Minus: 0x2d,
  Equal: 0x2e, BracketLeft: 0x2f, BracketRight: 0x30, Backslash: 0x31, Semicolon: 0x33,
  Quote: 0x34, Backquote: 0x35, Comma: 0x36, Period: 0x37, Slash: 0x38, CapsLock: 0x39,
  Insert: 0x49, Home: 0x4a, PageUp: 0x4b, Delete: 0x4c, End: 0x4d, PageDown: 0x4e,
  ArrowRight: 0x4f, ArrowLeft: 0x50, ArrowDown: 0x51, ArrowUp: 0x52, NumLock: 0x53,
  NumpadDivide: 0x54, NumpadMultiply: 0x55, NumpadSubtract: 0x56, NumpadAdd: 0x57,
  NumpadEnter: 0x58, Numpad0: 0x62, NumpadDecimal: 0x63, IntlBackslash: 0x64,
  ContextMenu: 0x65, ControlLeft: 0xe0, ShiftLeft: 0xe1, AltLeft: 0xe2, MetaLeft: 0xe3,
  ControlRight: 0xe4, ShiftRight: 0xe5, AltRight: 0xe6, MetaRight: 0xe7,
};
for (let i = 0; i < 26; i++) USAGES[`Key${String.fromCharCode(65 + i)}`] = 0x04 + i;
for (let i = 1; i <= 9; i++) {
  USAGES[`Digit${i}`] = 0x1d + i;
  USAGES[`Numpad${i}`] = 0x58 + i;
}
USAGES.Digit0 = 0x27;
for (let i = 1; i <= 12; i++) USAGES[`F${i}`] = 0x39 + i;

/** Punto del puntero sobre la imagen, de 0 a 1, descontando las bandas negras. */
function point(image: HTMLImageElement, event: MouseEvent) {
  const box = image.getBoundingClientRect();
  const scale = Math.min(box.width / image.naturalWidth, box.height / image.naturalHeight);
  const width = image.naturalWidth * scale;
  const height = image.naturalHeight * scale;
  const x = (event.clientX - box.left - (box.width - width) / 2) / width;
  const y = (event.clientY - box.top - (box.height - height) / 2) / height;
  const clamp = (v: number) => Math.min(1, Math.max(0, v));
  return { x: clamp(x), y: clamp(y), inside: x >= 0 && x <= 1 && y >= 0 && y <= 1 };
}

const FLUSH_MS = 40;
const HOLD_MS = 1000;
const BATCH = 32;

export class Remote {
  private queue: RemoteEvent[] = [];
  private keys = new Set<number>();
  private buttons = new Map<Button, { x: number; y: number }>();
  private wheel = { x: 0, y: 0 };
  private sending = false;
  private sentAt = 0;
  private timer: ReturnType<typeof setInterval>;

  constructor(private send: (events: RemoteEvent[]) => Promise<void>) {
    this.timer = setInterval(() => this.flush(), FLUSH_MS);
    // La primera señal muestra el aviso en el equipo del alumno.
    this.flush();
  }

  private push(event: RemoteEvent) {
    // De varios movimientos seguidos solo importa el último.
    if (event.type === "move" && this.queue.at(-1)?.type === "move") this.queue.pop();
    this.queue.push(event);
  }

  private async flush() {
    if (this.sending) return;
    if (this.queue.length === 0 && Date.now() - this.sentAt < HOLD_MS) return;
    this.sending = true;
    this.sentAt = Date.now();
    try {
      await this.send(this.queue.splice(0, BATCH));
    } finally {
      this.sending = false;
    }
  }

  move(image: HTMLImageElement, event: MouseEvent) {
    const { x, y, inside } = point(image, event);
    if (inside || this.buttons.size > 0) this.push({ type: "move", x, y });
  }

  button(image: HTMLImageElement, event: MouseEvent, pressed: boolean) {
    const button = BUTTONS[event.button];
    const { x, y, inside } = point(image, event);
    if (!button) return;
    if (pressed ? !inside : !this.buttons.has(button)) return;
    if (pressed) this.buttons.set(button, { x, y });
    else this.buttons.delete(button);
    this.push({ type: "button", button, pressed, x, y });
  }

  scroll(event: WheelEvent) {
    // Se acumula hasta completar una muesca.
    this.wheel.x += event.deltaX / 100;
    this.wheel.y += event.deltaY / 100;
    const dx = Math.trunc(this.wheel.x);
    const dy = Math.trunc(this.wheel.y);
    this.wheel.x -= dx;
    this.wheel.y -= dy;
    if (dx || dy) this.push({ type: "wheel", dx, dy });
  }

  key(event: KeyboardEvent, pressed: boolean) {
    // El acento muerto llega ya compuesto en la tecla siguiente.
    if (event.key === "Dead") return;
    const altGraph = event.getModifierState("AltGraph");
    const printable =
      event.key.length === 1 && !event.metaKey && (altGraph || !(event.ctrlKey || event.altKey));
    const usage = USAGES[event.code];
    // Un carácter se envía como texto, así no depende del teclado del alumno.
    if (printable && !(usage !== undefined && this.keys.has(usage))) {
      if (!pressed) return;
      if (altGraph) [0xe0, 0xe6].forEach((u) => this.lift(u));
      this.push({ type: "key", usage: 0, text: event.key, pressed: true });
      return;
    }
    if (usage === undefined) return;
    if (!pressed) return this.lift(usage);
    this.keys.add(usage);
    this.push({ type: "key", usage, text: "", pressed: true });
  }

  private lift(usage: number) {
    if (this.keys.delete(usage)) this.push({ type: "key", usage, text: "", pressed: false });
  }

  /** Suelta todo lo pulsado, por ejemplo al cambiar de ventana. */
  releaseAll() {
    [...this.keys].forEach((usage) => this.lift(usage));
    for (const [button, at] of this.buttons) {
      this.push({ type: "button", button, pressed: false, ...at });
    }
    this.buttons.clear();
    this.flush();
  }

  stop() {
    this.releaseAll();
    clearInterval(this.timer);
    // Lo que quedara sin enviar lo suelta el propio equipo al vencer el control.
    if (!this.sending) this.flush();
  }
}
