<script lang="ts" module>
  /** Nadie está mirando esta ventana: lo que se mueve sin parar se detiene. */
  export const calm = $state({ on: false });
</script>

<script lang="ts">
  /** `when`: además de sin el foco o tras un rato sin que nadie la toque. */
  let { when = false }: { when?: boolean } = $props();

  // Un PC en reposo no debe notar que Slipcast existe, aunque se quede delante.
  const REST_MS = 60_000;
  let focused = $state(document.hasFocus());
  let resting = $state(false);
  let touched = performance.now();

  function touch() {
    touched = performance.now();
    resting = false;
  }

  $effect(() => {
    calm.on = when || !focused || resting;
    document.documentElement.classList.toggle("calma", calm.on);
  });

  $effect(() => {
    if (calm.on) return;
    const watch = setInterval(() => (resting = performance.now() - touched > REST_MS), REST_MS / 6);
    return () => clearInterval(watch);
  });
</script>

<svelte:window onfocus={() => { focused = true; touch(); }} onblur={() => (focused = false)} onpointermove={touch} onkeydown={touch} />
