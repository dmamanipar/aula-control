<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import { Remote, type RemoteEvent } from "./remote";

  type Host = {
    host: string;
    connected: boolean;
    pendingForm: boolean;
    code: string | null;
    fullName: string | null;
    remainingMs: number | null;
    captures: number | null;
    locked: boolean;
    delivered: number | null;
  };
  type Outcome = { host: string; error: string | null };
  type SentFile = {
    id: string;
    name: string;
    size: number;
    delivered: number;
    failed: number;
    total: number;
  };

  let hosts = $state<Host[]>([]);
  let files = $state<SentFile[]>([]);
  let port = $state(0);
  let fatal = $state("");
  let chosen = $state<string[]>([]);
  let minutes = $state(60);
  let interval = $state(10);
  let extra = $state(10);
  let message = $state("");
  let instructions = $state("Entreguen su trabajo.");
  let extensions = $state("");
  let maxMegabytes = $state(100);
  let lockText = $state("Atiendan al docente.");
  let url = $state("");
  let programs = $state<string[]>([]);
  let program = $state("");
  // Orden de energía pendiente del segundo clic.
  let confirming = $state<string | null>(null);
  let powerTimer: ReturnType<typeof setTimeout> | undefined;
  let notice = $state("");
  let problems = $state<string[]>([]);
  let busy = $state(false);
  let confirmingStop = $state(false);
  let confirmTimer: ReturnType<typeof setTimeout> | undefined;

  // Sin selección, las órdenes van a todos.
  const selected = $derived(hosts.filter((h) => chosen.includes(h.host)));
  const targets = $derived(selected.length > 0 ? selected : hosts);
  const scope = $derived(
    selected.length > 0 ? `${selected.length} seleccionado(s)` : "todos",
  );
  const live = $derived(hosts.filter((h) => h.remainingMs != null).length);

  // Vista de pantallas.
  let watching = $state(false);
  let tiles = $state<Record<string, string>>({});
  let enlarged = $state<string | null>(null);
  let large = $state<string | null>(null);
  const shown = $derived(targets.filter((h) => h.connected));
  let polling = false;

  async function look() {
    if (!watching || polling) return;
    polling = true;
    try {
      // Con una pantalla ampliada solo se mira esa.
      const list = enlarged ? [enlarged] : shown.map((h) => h.host);
      const maxWidth = enlarged ? 1600 : 360;
      const result = await invoke<{ host: string; image: string | null }[]>("view", {
        hosts: list,
        maxWidth,
      });
      for (const tile of result) {
        if (!tile.image) continue;
        if (enlarged === tile.host) large = tile.image;
        else tiles[tile.host] = tile.image;
      }
    } catch (e) {
      notice = String(e);
    } finally {
      polling = false;
    }
  }

  // Control remoto de la pantalla ampliada.
  let remote = $state.raw<Remote | null>(null);
  let screen = $state<HTMLImageElement>();

  function takeControl(host: string) {
    notice = "";
    (document.activeElement as HTMLElement | null)?.blur();
    remote = new Remote(async (events: RemoteEvent[]) => {
      try {
        await invoke("control", { host, events });
      } catch (e) {
        notice = String(e);
        releaseControl();
      }
    });
  }

  function releaseControl() {
    const current = remote;
    remote = null;
    current?.stop();
  }

  function keyboard(event: KeyboardEvent, pressed: boolean) {
    if (!remote) return;
    event.preventDefault();
    remote.key(event, pressed);
  }

  function mouse(event: MouseEvent, pressed: boolean) {
    if (!remote || !screen) return;
    event.preventDefault();
    remote.button(screen, event, pressed);
  }

  function toggleWatching() {
    releaseControl();
    watching = !watching;
    tiles = {};
    enlarged = null;
    large = null;
    look();
  }

  function enlarge(host: string | null) {
    releaseControl();
    enlarged = host;
    large = host ? (tiles[host] ?? null) : null;
    look();
  }

  function clock(ms: number): string {
    const total = Math.ceil(ms / 1000);
    const two = (n: number) => String(n).padStart(2, "0");
    return `${two(Math.floor(total / 3600))}:${two(Math.floor(total / 60) % 60)}:${two(total % 60)}`;
  }

  function describe(h: Host): string {
    if (h.pendingForm) return "Llenando formulario";
    if (h.remainingMs != null) return "Grabando";
    return h.code ? "Registrado" : "Sin registro";
  }

  async function refresh() {
    try {
      const view = await invoke<{ port: number; hosts: Host[]; files: SentFile[] }>("overview");
      port = view.port;
      hosts = view.hosts;
      files = view.files;
      fatal = "";
    } catch (e) {
      fatal = String(e);
    }
  }

  async function order(command: string, args: object, done: string, list: Host[]) {
    problems = [];
    if (list.length === 0) {
      notice = "No hay equipos a los que aplicar la orden.";
      return;
    }
    busy = true;
    try {
      const results = await invoke<Outcome[] | null>(command, {
        hosts: list.map((h) => h.host),
        ...args,
      });
      // El docente canceló la elección del archivo.
      if (results === null) {
        notice = "";
        return;
      }
      const failed = results.filter((r) => r.error);
      notice = `${done}: ${results.length - failed.length} de ${results.length} equipo(s).`;
      problems = failed.map((r) => `${r.host}: ${r.error}`);
    } catch (e) {
      notice = String(e);
    } finally {
      busy = false;
      await refresh();
    }
  }

  const requestForm = () =>
    order(
      "request_form",
      {},
      "Formulario enviado",
      targets.filter((h) => h.connected && h.remainingMs == null),
    );

  const start = () =>
    order(
      "start_sessions",
      { minutes, intervalSeconds: interval },
      "Sesión iniciada",
      targets.filter((h) => h.connected && h.remainingMs == null),
    );

  const extend = () =>
    order(
      "extend_sessions",
      { minutes: extra },
      `Ampliado ${extra} min`,
      targets.filter((h) => h.remainingMs != null),
    );

  const sendFile = () =>
    order(
      "send_file",
      {},
      "Archivo enviado",
      targets.filter((h) => h.connected),
    );

  const lock = () =>
    order(
      "set_lock",
      { text: lockText },
      "Pantalla bloqueada",
      targets.filter((h) => h.connected),
    );

  const unlock = () =>
    order(
      "set_lock",
      { text: null },
      "Pantalla desbloqueada",
      targets.filter((h) => h.locked),
    );

  async function sendMessage(event: SubmitEvent) {
    event.preventDefault();
    await order(
      "send_message",
      { text: message },
      "Mensaje enviado",
      targets.filter((h) => h.connected),
    );
    if (problems.length === 0) message = "";
  }

  async function requestDelivery(event: SubmitEvent) {
    event.preventDefault();
    await order(
      "request_delivery",
      { instructions, extensions, maxMegabytes },
      "Entrega pedida",
      targets.filter((h) => h.connected),
    );
  }

  const closeDelivery = () =>
    order(
      "close_delivery",
      {},
      "Entrega cerrada",
      targets.filter((h) => h.delivered != null),
    );

  async function openDeliveries() {
    try {
      await invoke("open_deliveries");
    } catch (e) {
      notice = String(e);
    }
  }

  const powerOrders = [
    { action: "reboot", label: "Reiniciar" },
    { action: "shutdown", label: "Apagar" },
    { action: "logoff", label: "Cerrar sesión de Windows" },
  ];

  function power(action: string, label: string) {
    clearTimeout(powerTimer);
    if (confirming !== action) {
      confirming = action;
      powerTimer = setTimeout(() => (confirming = null), 4000);
      return;
    }
    confirming = null;
    order(
      "power",
      { action },
      `${label}: aviso de 30 s enviado`,
      targets.filter((h) => h.connected),
    );
  }

  const cancelPower = () =>
    order(
      "power",
      { action: "cancel" },
      "Cancelación enviada",
      targets.filter((h) => h.connected),
    );

  const wake = () =>
    order(
      "wake",
      {},
      "Encendido enviado",
      targets.filter((h) => !h.connected),
    );

  async function openUrl(event: SubmitEvent) {
    event.preventDefault();
    await order(
      "open_url",
      { url },
      "Página enviada",
      targets.filter((h) => h.connected),
    );
  }

  const launch = () =>
    order(
      "launch",
      { name: program },
      `Orden de abrir ${program} enviada`,
      targets.filter((h) => h.connected),
    );

  // Se relee al desplegar: el docente puede editar la lista en cualquier momento.
  async function loadPrograms() {
    try {
      programs = await invoke<string[]>("programs");
      if (!programs.includes(program)) program = programs[0] ?? "";
    } catch (e) {
      notice = String(e);
    }
  }

  function megabytes(bytes: number): string {
    return bytes < 1024 * 1024
      ? `${Math.ceil(bytes / 1024)} KB`
      : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }

  // Finalizar pide un segundo clic.
  function stop() {
    clearTimeout(confirmTimer);
    if (!confirmingStop) {
      confirmingStop = true;
      confirmTimer = setTimeout(() => (confirmingStop = false), 4000);
      return;
    }
    confirmingStop = false;
    order(
      "stop_sessions",
      {},
      "Sesión finalizada",
      targets.filter((h) => h.remainingMs != null),
    );
  }

  async function openRecordings() {
    try {
      await invoke("open_recordings");
    } catch (e) {
      notice = String(e);
    }
  }

  function toggleAll(event: Event) {
    const checked = (event.currentTarget as HTMLInputElement).checked;
    chosen = checked ? hosts.map((h) => h.host) : [];
  }

  onMount(() => {
    const timer = setInterval(refresh, 1000);
    const viewer = setInterval(look, 1500);
    // Con el control tomado, la imagen se pide más seguido.
    const follower = setInterval(() => remote && look(), 300);
    refresh();
    loadPrograms();
    return () => {
      clearInterval(timer);
      clearInterval(viewer);
      clearInterval(follower);
      releaseControl();
    };
  });
</script>

<svelte:window
  onkeydown={(e) => keyboard(e, true)}
  onkeyup={(e) => keyboard(e, false)}
  onmouseup={(e) => mouse(e, false)}
  onblur={() => remote?.releaseAll()}
/>

<header>
  <h1>Aula Control · Docente</h1>
  <span>
    {hosts.filter((h) => h.connected).length} conectado(s) · {live} grabando
    {port ? ` · puerto UDP ${port}` : ""}
  </span>
  <button class="plain" onclick={openRecordings}>Abrir grabaciones</button>
</header>

{#if fatal}
  <p class="banner error" role="alert">No se pudo iniciar el servidor: {fatal}</p>
{:else}
  <section class="actions">
    <div class="card">
      <h2>1. Identificación</h2>
      <button disabled={busy} onclick={requestForm}>Pedir formulario a {scope}</button>
    </div>
    <div class="card">
      <h2>2. Sesión</h2>
      <label>Minutos <input type="number" min="1" max="1440" bind:value={minutes} /></label>
      <label>Captura cada (s) <input type="number" min="1" max="3600" bind:value={interval} /></label>
      <button disabled={busy} onclick={start}>Iniciar a {scope}</button>
    </div>
    <div class="card">
      <h2>3. Durante la sesión</h2>
      <label>Minutos <input type="number" min="1" max="1440" bind:value={extra} /></label>
      <button disabled={busy || live === 0} onclick={extend}>Ampliar a {scope}</button>
      <button class="danger" disabled={busy || live === 0} onclick={stop}>
        {confirmingStop ? "Confirmar: finalizar" : `Finalizar a ${scope}`}
      </button>
    </div>
    <div class="card">
      <h2>4. Archivos</h2>
      <button disabled={busy} onclick={sendFile}>Enviar archivo a {scope}</button>
    </div>
    <div class="card">
      <h2>5. Pantallas</h2>
      <input class="text" aria-label="Texto de bloqueo" maxlength="500" bind:value={lockText} />
      <button disabled={busy} onclick={lock}>Bloquear a {scope}</button>
      <button class="plain" disabled={busy || !hosts.some((h) => h.locked)} onclick={unlock}>
        Desbloquear a {scope}
      </button>
    </div>
    <form class="card" onsubmit={sendMessage}>
      <h2>6. Mensaje</h2>
      <input
        class="text"
        aria-label="Mensaje"
        placeholder="Escriba el mensaje…"
        maxlength="500"
        required
        bind:value={message}
      />
      <button type="submit" disabled={busy}>Enviar a {scope}</button>
    </form>
    <form class="card" onsubmit={requestDelivery}>
      <h2>7. Entregas</h2>
      <input class="text" aria-label="Indicaciones" maxlength="500" required bind:value={instructions} />
      <input
        class="text"
        aria-label="Tipos permitidos"
        placeholder="Tipos: pdf, docx (vacío = todos menos programas)"
        bind:value={extensions}
      />
      <label>Máx. MB por alumno <input type="number" min="1" max="2048" bind:value={maxMegabytes} /></label>
      <button type="submit" disabled={busy}>Pedir entrega a {scope}</button>
      <button
        type="button"
        class="plain"
        disabled={busy || !hosts.some((h) => h.delivered != null)}
        onclick={closeDelivery}
      >
        Cerrar entrega
      </button>
      <button type="button" class="plain" onclick={openDeliveries}>Abrir entregas</button>
    </form>
    <form class="card" onsubmit={openUrl}>
      <h2>8. Abrir en los equipos</h2>
      <input class="text" aria-label="Dirección web" placeholder="Dirección web" required bind:value={url} />
      <button type="submit" disabled={busy}>Abrir web en {scope}</button>
      <select aria-label="Programa" bind:value={program} onfocus={loadPrograms}>
        {#each programs as name}<option>{name}</option>{/each}
      </select>
      <button type="button" disabled={busy || !program} onclick={launch}>Abrir programa en {scope}</button>
    </form>
    <div class="card">
      <h2>9. Energía</h2>
      <button disabled={busy || !targets.some((h) => !h.connected)} onclick={wake}>
        Encender a {scope}
      </button>
      {#each powerOrders as p (p.action)}
        <button
          class="danger"
          disabled={busy || !targets.some((h) => h.connected)}
          onclick={() => power(p.action, p.label)}
        >
          {confirming === p.action ? `Confirmar: ${p.label} a ${scope}` : p.label}
        </button>
      {/each}
      <button class="plain" disabled={busy} onclick={cancelPower}>Cancelar la orden</button>
    </div>
  </section>

  {#if notice}
    <div class="banner" role="status">
      <p>{notice}</p>
      {#each problems as problem}<p class="error">{problem}</p>{/each}
    </div>
  {/if}

  <div class="viewbar">
    <button class:danger={watching} onclick={toggleWatching}>
      {watching ? "Dejar de ver pantallas" : `Ver pantallas de ${scope}`}
    </button>
    {#if watching}<span>Los alumnos ven un aviso mientras usted mira.</span>{/if}
  </div>

  {#if watching}
    <div class="mosaic">
      {#each shown as h (h.host)}
        <button class="tile" onclick={() => enlarge(h.host)}>
          {#if tiles[h.host]}
            <img src={tiles[h.host]} alt="Pantalla de {h.host}" />
          {:else}
            <span class="waiting">Esperando imagen…</span>
          {/if}
          <span>{h.host}{h.fullName ? ` · ${h.fullName}` : ""}</span>
        </button>
      {:else}
        <p>No hay equipos conectados.</p>
      {/each}
    </div>
  {/if}

  {#if enlarged}
    <div class="overlay" role="dialog" aria-label="Pantalla ampliada">
      <header>
        <h1>{enlarged}</h1>
        <span>
          {remote
            ? "Su ratón y su teclado actúan en el equipo del alumno, que ve un aviso."
            : ""}
        </span>
        <!-- Sin foco: así Intro o Espacio llegan al alumno y no pulsan el botón. -->
        <button
          class:danger={remote !== null}
          tabindex="-1"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => (remote ? releaseControl() : takeControl(enlarged!))}
        >
          {remote ? "Soltar el control" : "Tomar el control"}
        </button>
        <button
          class="plain"
          tabindex="-1"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => enlarge(null)}
        >
          Cerrar
        </button>
      </header>
      {#if large}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <img
          bind:this={screen}
          class:controlled={remote !== null}
          src={large}
          alt="Pantalla de {enlarged}"
          draggable="false"
          onmousemove={(e) => remote && screen && remote.move(screen, e)}
          onmousedown={(e) => mouse(e, true)}
          oncontextmenu={(e) => e.preventDefault()}
          onwheel={(e) => remote?.scroll(e)}
        />
      {/if}
    </div>
  {/if}

  <table>
    <thead>
      <tr>
        <th>
          <input
            type="checkbox"
            aria-label="Seleccionar todos"
            checked={hosts.length > 0 && selected.length === hosts.length}
            onchange={toggleAll}
          />
        </th>
        <th>Equipo</th>
        <th>Código</th>
        <th>Nombres y apellidos</th>
        <th>Estado</th>
        <th>Tiempo</th>
        <th>Capturas</th>
        <th>Entregas</th>
      </tr>
    </thead>
    <tbody>
      {#each hosts as h (h.host)}
        <tr class:offline={!h.connected}>
          <td><input type="checkbox" aria-label={h.host} value={h.host} bind:group={chosen} /></td>
          <td>
            <span class="dot" class:on={h.connected}></span>
            {h.host}{h.connected ? "" : " (sin conexión)"}
          </td>
          <td>{h.code ?? "—"}</td>
          <td>{h.fullName ?? "—"}</td>
          <td class:recording={h.remainingMs != null}>
            {describe(h)}{h.locked ? " · Bloqueado" : ""}
          </td>
          <td class="number">{h.remainingMs != null ? clock(h.remainingMs) : "—"}</td>
          <td class="number">{h.captures ?? "—"}</td>
          <td class="number">{h.delivered ?? "—"}</td>
        </tr>
      {:else}
        <tr><td colspan="8" class="empty">Esperando a que se conecten los equipos…</td></tr>
      {/each}
    </tbody>
  </table>
{/if}

{#if files.length > 0}
  <table>
    <thead>
      <tr><th>Archivo enviado</th><th>Tamaño</th><th>Descargado por</th></tr>
    </thead>
    <tbody>
      {#each files as f (f.id)}
        <tr>
          <td>{f.name}</td>
          <td class="number">{megabytes(f.size)}</td>
          <td class="number">
            {f.delivered} de {f.total}
            {#if f.failed > 0}<span class="error">({f.failed} con error)</span>{/if}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}

{#if live > 0}
  <p class="foot">Hay sesiones en curso: al cerrar la ventana solo se minimiza.</p>
{/if}

<style>
  :global(body) {
    margin: 0;
    padding: 0 1rem 1rem;
    font-family: "Segoe UI", system-ui, sans-serif;
    background: #10202e;
    color: #f2f5f8;
  }
  header {
    display: flex;
    align-items: center;
    gap: 1rem;
    padding: 0.8rem 0;
  }
  header span {
    flex: 1;
    opacity: 0.75;
  }
  h1 {
    font-size: 1.2rem;
    margin: 0;
  }
  h2 {
    font-size: 0.95rem;
    margin: 0;
    width: 100%;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.8rem;
  }
  .card {
    flex: 1 1 15rem;
    display: flex;
    flex-wrap: wrap;
    align-content: flex-start;
    gap: 0.6rem;
    padding: 0.8rem;
    border-radius: 8px;
    background: #1a3043;
  }
  label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
  input.text {
    width: 100%;
    box-sizing: border-box;
    font: inherit;
    padding: 0.35rem;
    border-radius: 6px;
    border: 1px solid #7f95a8;
  }
  select {
    flex: 1;
    font: inherit;
    padding: 0.35rem;
    border-radius: 6px;
    border: 1px solid #7f95a8;
  }
  input[type="number"] {
    width: 4.5rem;
    font: inherit;
    padding: 0.25rem;
    border-radius: 6px;
    border: 1px solid #7f95a8;
  }
  button {
    font: inherit;
    padding: 0.55rem 0.9rem;
    border: 0;
    border-radius: 6px;
    background: #1f7ae0;
    color: white;
    cursor: pointer;
  }
  button.plain {
    background: #2c465c;
  }
  button.danger {
    background: #b3362a;
  }
  button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .banner {
    margin: 0.8rem 0 0;
    padding: 0.5rem 0.8rem;
    border-radius: 6px;
    background: #1a3043;
  }
  .banner p {
    margin: 0.15rem 0;
  }
  .error {
    color: #ffb4a8;
  }
  table {
    width: 100%;
    margin-top: 0.8rem;
    border-collapse: collapse;
  }
  th,
  td {
    padding: 0.45rem 0.6rem;
    text-align: left;
    border-bottom: 1px solid #2c465c;
  }
  tr.offline {
    opacity: 0.55;
  }
  .dot {
    display: inline-block;
    width: 0.6rem;
    height: 0.6rem;
    border-radius: 50%;
    background: #7f95a8;
  }
  .dot.on {
    background: #46c46a;
  }
  .recording {
    color: #ff6b5e;
    font-weight: 600;
  }
  .number {
    font-variant-numeric: tabular-nums;
  }
  .viewbar {
    display: flex;
    align-items: center;
    gap: 0.8rem;
    margin-top: 0.8rem;
  }
  .mosaic {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(16rem, 1fr));
    gap: 0.6rem;
    margin-top: 0.6rem;
  }
  button.tile {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    padding: 0.4rem;
    background: #1a3043;
  }
  .tile img {
    width: 100%;
    aspect-ratio: 16 / 9;
    object-fit: contain;
    background: black;
  }
  .waiting {
    display: grid;
    place-items: center;
    aspect-ratio: 16 / 9;
    opacity: 0.6;
  }
  .overlay {
    position: fixed;
    inset: 0;
    display: flex;
    flex-direction: column;
    padding: 0 1rem 1rem;
    background: #10202e;
  }
  .overlay img {
    flex: 1;
    min-height: 0;
    object-fit: contain;
  }
  .overlay img.controlled {
    cursor: crosshair;
    outline: 3px solid #b3362a;
    outline-offset: -3px;
  }
  .empty {
    text-align: center;
    opacity: 0.7;
    padding: 2rem;
  }
  .foot {
    opacity: 0.7;
    font-size: 0.85rem;
  }
</style>
