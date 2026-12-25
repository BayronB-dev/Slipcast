<script lang="ts">
  import type { AppRequest } from "../lib/contract";
  import Icon from "./Icon.svelte";

  /** El informe para contar un problema. Si no se pudo guardar, lo dice el aviso de siempre. */
  let { saved, request }: { saved: boolean; request: (request: AppRequest) => void } = $props();
</script>

<button class="accion" onclick={() => request({ t: "save_report" })}>
  <Icon name={saved ? "done" : "save"} /><span role="status">{saved ? "Guardado" : "Guardar informe"}</span></button>
