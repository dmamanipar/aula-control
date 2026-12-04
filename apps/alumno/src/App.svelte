<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";

  type Status = {
    error: string | null;
    connected: boolean;
    form: { error: string; sending: boolean } | null;
    participant: { code: string; fullName: string } | null;
    remainingMs: number | null;
  };

  let status = $state<Status | null>(null);
  let code = $state("");
  let fullName = $state("");
  let formWasOpen = false;
  let finished = $state(false);

  const recording = $derived(status?.remainingMs != null);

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

{#if !status}
  <main><p>Iniciando…</p></main>
{:else if status.error}
  <main>
    <h1>No se pudo iniciar</h1>
    <p class="error">{status.error}</p>
  </main>
{:else if status.form}
  <main>
    <form onsubmit={send}>
      <h1>Identificación del participante</h1>
      <p>El docente solicita sus datos para continuar.</p>
      {#if recording}<p class="live">● Su pantalla se está grabando</p>{/if}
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
{:else if status.remainingMs != null}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <header
    class:ending={status.remainingMs < 5 * 60_000}
    onmousedown={startDrag}
    title="Arrastre para mover"
  >
    <span class="grip" aria-hidden="true">⠿</span>
    <strong>● GRABANDO</strong>
    <span class="time">{clock(status.remainingMs)}</span>
    <span class="who">
      {status.participant ? `${status.participant.code} · ${status.participant.fullName}` : ""}
      {status.connected ? "" : " (sin conexión)"}
    </span>
  </header>
{:else if finished}
  <main>
    <h1>La sesión ha terminado</h1>
    <p>Ya no se está grabando su pantalla.</p>
    <p>Esta ventana se cerrará sola.</p>
  </main>
{:else}
  <main>
    <h1>Aula Control</h1>
    <p>{status.connected ? "Conectado. Esperando al docente." : "Conectando con el servidor…"}</p>
    {#if status.participant}
      <p>{status.participant.code} · {status.participant.fullName}</p>
    {/if}
    <p>No se está grabando su pantalla.</p>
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
    height: 100vh;
    display: flex;
    align-items: center;
    gap: 1rem;
    padding: 0 1rem;
    white-space: nowrap;
    overflow: hidden;
    cursor: move;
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
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
