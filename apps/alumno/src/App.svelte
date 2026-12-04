<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";

  type SharedFile = {
    id: string;
    name: string;
    size: number;
    state: "available" | "downloading" | "done" | "failed";
    received: number;
    detail: string;
  };

  type Status = {
    error: string | null;
    connected: boolean;
    form: { error: string; sending: boolean } | null;
    participant: { code: string; fullName: string } | null;
    remainingMs: number | null;
    files: SharedFile[];
    panel: boolean;
    lock: string | null;
    messages: { id: number; text: string }[];
    collect: { instructions: string; extensions: string[]; maxTotalBytes: number } | null;
    uploads: {
      id: string;
      name: string;
      size: number;
      state: "sending" | "done" | "failed";
      sent: number;
      detail: string;
    }[];
    watched: boolean;
    controlled: boolean;
  };

  let status = $state<Status | null>(null);
  let code = $state("");
  let fullName = $state("");
  let formWasOpen = false;
  let finished = $state(false);

  const recording = $derived(status?.remainingMs != null);
  const pending = $derived(
    (status?.files.some((f) => f.state !== "done") ?? false) ||
      (status?.messages.length ?? 0) > 0 ||
      (status?.collect != null &&
        (status.uploads.some((u) => u.state === "sending") ||
          !status.uploads.some((u) => u.state === "done"))),
  );

  function megabytes(bytes: number): string {
    return bytes < 1024 * 1024
      ? `${Math.ceil(bytes / 1024)} KB`
      : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }

  async function download(fileId: string) {
    await invoke("download", { fileId });
    await refresh();
  }

  async function dismiss(messageId: number) {
    await invoke("dismiss", { messageId });
    await refresh();
    // Sin nada más que leer, la franja vuelve a su tamaño.
    if (status?.panel && status.messages.length === 0 && status.files.length === 0 && !status.collect) {
      await togglePanel();
    }
  }

  async function togglePanel() {
    await invoke("set_panel", { open: !status?.panel });
    await refresh();
  }

  function clock(ms: number): string {
    const total = Math.ceil(ms / 1000);
    const two = (n: number) => String(n).padStart(2, "0");
    const hours = Math.floor(total / 3600);
    const rest = `${two(Math.floor(total / 60) % 60)}:${two(total % 60)}`;
    return hours > 0 ? `${hours}:${rest}` : rest;
  }

  async function refresh() {
    const next = await invoke<Status>("get_status");
    // Cada vez que el docente pide el formulario, empieza vacío.
    if (next.form && !formWasOpen) {
      code = "";
      fullName = "";
    }
    formWasOpen = next.form !== null;
    if (next.remainingMs != null || next.form) finished = false;
    else if (status?.remainingMs != null) finished = true;
    status = next;
  }

  async function send(event: SubmitEvent) {
    event.preventDefault();
    await invoke("submit", { code, fullName });
    await refresh();
  }

  function startDrag(event: MouseEvent) {
    if (event.button === 0) invoke("drag");
  }

  function focus(node: HTMLInputElement) {
    node.focus();
  }

  onMount(() => {
    const timer = setInterval(refresh, 400);
    refresh();
    return () => clearInterval(timer);
  });
</script>

{#snippet messageList()}
  {#if status && status.messages.length > 0}
    <section role="alert">
      <h2>Mensaje del docente</h2>
      <ul>
        {#each status.messages as m (m.id)}
          <li>
            <span class="name message">{m.text}</span>
            <button type="button" onclick={() => dismiss(m.id)}>Entendido</button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}
{/snippet}

{#snippet delivery()}
  {#if status?.collect}
    <section>
      <h2>Entrega solicitada</h2>
      <p class="message">{status.collect.instructions}</p>
      <small>
        {status.collect.extensions.length > 0
          ? `Tipos permitidos: ${status.collect.extensions.join(", ")}. `
          : ""}
        Máximo {megabytes(status.collect.maxTotalBytes)} en total.
      </small>
      <ul>
        {#each status.uploads as u (u.id)}
          <li>
            <span class="name">{u.name} <small>{megabytes(u.size)}</small></span>
            {#if u.state === "sending"}
              <small>Enviando… {Math.floor((u.sent / Math.max(u.size, 1)) * 100)} %</small>
            {:else if u.state === "done"}
              <small>✓ Entregado</small>
            {:else}
              <small class="error">{u.detail}</small>
            {/if}
          </li>
        {/each}
      </ul>
      <button type="button" disabled={!status.connected} onclick={() => invoke("deliver")}>
        Elegir archivos y entregar
      </button>
    </section>
  {/if}
{/snippet}

{#snippet fileList()}
  {#if status && status.files.length > 0}
    <section>
      <h2>Archivos del docente</h2>
      <ul>
        {#each status.files as f (f.id)}
          <li>
            <span class="name">{f.name} <small>{megabytes(f.size)}</small></span>
            {#if f.state === "downloading"}
              <small>Descargando… {Math.floor((f.received / Math.max(f.size, 1)) * 100)} %</small>
            {:else if f.state === "done"}
              <small>✓ Guardado{f.detail === f.name ? "" : ` como ${f.detail}`}</small>
            {:else}
              <button type="button" disabled={!status.connected} onclick={() => download(f.id)}>
                Descargar
              </button>
            {/if}
            {#if f.state === "failed"}<small class="error">{f.detail}</small>{/if}
          </li>
        {/each}
      </ul>
      <button type="button" class="plain" onclick={() => invoke("open_downloads")}>
        Abrir carpeta de descargas
      </button>
    </section>
  {/if}
{/snippet}

{#if !status}
  <main><p>Iniciando…</p></main>
{:else if status.error}
  <main>
    <h1>No se pudo iniciar</h1>
    <p class="error">{status.error}</p>
  </main>
{:else if status.lock !== null}
  <main class="locked">
    <h1>Pantalla bloqueada</h1>
    <p class="message">{status.lock}</p>
    {#if status.controlled}<p class="live">● El docente está controlando su equipo</p>{/if}
    {#if status.watched}<p class="live">● El docente está viendo su pantalla</p>{/if}
    {#if recording}<p class="live">● Su pantalla se está grabando</p>{/if}
    {#if !status.connected}<p>Sin conexión. Se desbloqueará sola en unos minutos.</p>{/if}
    {@render messageList()}
  </main>
{:else if status.form}
  <main>
    {@render messageList()}
    <form onsubmit={send}>
      <h1>Identificación del participante</h1>
      <p>El docente solicita sus datos para continuar.</p>
      {#if status.controlled}<p class="live">● El docente está controlando su equipo</p>{/if}
      {#if recording}<p class="live">● Su pantalla se está grabando</p>{/if}
      {#if status.watched}<p class="live">● El docente está viendo su pantalla</p>{/if}
      <label>
        Código universitario
        <input bind:value={code} use:focus maxlength="40" required autocomplete="off" />
      </label>
      <label>
        Nombres y apellidos completos
        <input bind:value={fullName} maxlength="120" required autocomplete="off" />
      </label>
      {#if status.form.error}<p class="error" role="alert">{status.form.error}</p>{/if}
      <button type="submit" disabled={status.form.sending || !status.connected}>
        {status.form.sending ? "Enviando…" : "Enviar"}
      </button>
      {#if !status.connected}<p class="error">Sin conexión. Reintentando…</p>{/if}
    </form>
  </main>
{:else if status.remainingMs != null || status.watched || status.controlled}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <header
    class:ending={status.remainingMs != null && status.remainingMs < 5 * 60_000}
    onmousedown={startDrag}
    title="Arrastre para mover"
  >
    <span class="grip" aria-hidden="true">⠿</span>
    {#if status.remainingMs != null}
      <strong>● GRABANDO</strong>
      <span class="time">{clock(status.remainingMs)}</span>
      {#if status.controlled}
        <strong title="El docente está controlando su equipo">● CONTROLADO</strong>
      {:else if status.watched}
        <strong title="El docente está viendo su pantalla">● EN VIVO</strong>
      {/if}
    {:else if status.controlled}
      <strong>● EL DOCENTE ESTÁ CONTROLANDO SU EQUIPO</strong>
    {:else}
      <strong>● EL DOCENTE ESTÁ VIENDO SU PANTALLA</strong>
    {/if}
    <span class="who">
      {status.participant ? `${status.participant.code} · ${status.participant.fullName}` : ""}
      {status.connected ? "" : " (sin conexión)"}
    </span>
    {#if status.files.length > 0 || status.messages.length > 0 || status.collect}
      <button
        type="button"
        class="toggle"
        onmousedown={(e) => e.stopPropagation()}
        onclick={togglePanel}
      >
        {status.collect
          ? "Entrega"
          : status.files.length > 0
            ? `Archivos (${status.files.length})`
            : "Mensajes"}
        {status.panel ? "▲" : "▼"}
      </button>
    {/if}
  </header>
  {#if status.panel}
    {@render messageList()}
    {@render delivery()}
    {@render fileList()}
  {/if}
{:else if finished}
  <main>
    <h1>La sesión ha terminado</h1>
    <p>Ya no se está grabando su pantalla.</p>
    {#if !pending}<p>Esta ventana se cerrará sola.</p>{/if}
    {@render messageList()}
    {@render delivery()}
    {@render fileList()}
  </main>
{:else}
  <main>
    <h1>Aula Control</h1>
    <p>{status.connected ? "Conectado. Esperando al docente." : "Conectando con el servidor…"}</p>
    {#if status.participant}
      <p>{status.participant.code} · {status.participant.fullName}</p>
    {/if}
    <p>No se está grabando su pantalla.</p>
    {@render messageList()}
    {@render delivery()}
    {@render fileList()}
  </main>
{/if}

<style>
  :global(body) {
    margin: 0;
    font-family: "Segoe UI", system-ui, sans-serif;
    background: #10202e;
    color: #f2f5f8;
    user-select: none;
  }
  main {
    min-height: 100vh;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    padding: 0 1rem;
  }
  h1 {
    font-size: 1.4rem;
    margin: 0 0 0.5rem;
  }
  p {
    margin: 0.3rem 0;
  }
  form {
    width: min(30rem, 100%);
    display: flex;
    flex-direction: column;
    gap: 0.8rem;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    text-align: left;
  }
  input {
    font: inherit;
    font-size: 1.1rem;
    padding: 0.6rem;
    border-radius: 6px;
    border: 1px solid #7f95a8;
    user-select: text;
  }
  button {
    font: inherit;
    font-size: 1.1rem;
    padding: 0.7rem;
    border: 0;
    border-radius: 6px;
    background: #1f7ae0;
    color: white;
    cursor: pointer;
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .error {
    color: #ffb4a8;
  }
  .live {
    color: #ff6b5e;
    font-weight: 600;
  }
  header {
    height: 56px;
    display: flex;
    align-items: center;
    gap: 1rem;
    padding: 0 1rem;
    white-space: nowrap;
    overflow: hidden;
    cursor: move;
  }
  section {
    width: min(34rem, 100%);
    box-sizing: border-box;
    padding: 0.5rem 0.8rem;
    text-align: left;
  }
  h2 {
    font-size: 1rem;
    margin: 0.3rem 0;
  }
  ul {
    list-style: none;
    margin: 0 0 0.5rem;
    padding: 0;
    max-height: 11rem;
    overflow-y: auto;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    padding: 0.3rem 0;
    border-bottom: 1px solid #2c465c;
  }
  .name {
    flex: 1;
    min-width: 10rem;
    overflow-wrap: anywhere;
  }
  section button,
  .toggle {
    font-size: 0.9rem;
    padding: 0.3rem 0.7rem;
  }
  .plain {
    background: #2c465c;
  }
  .message {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: 1.1rem;
  }
  .locked h1 {
    font-size: 2rem;
  }
  .grip {
    opacity: 0.6;
    font-size: 1.2rem;
  }
  header strong {
    color: #ff6b5e;
  }
  header.ending {
    background: #7a1c14;
  }
  header.ending strong {
    color: white;
  }
  .time {
    font-size: 1.5rem;
    font-variant-numeric: tabular-nums;
  }
  .who {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
